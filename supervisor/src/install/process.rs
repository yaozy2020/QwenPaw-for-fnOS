use super::{atomic_write_0600, InstallState};
use std::{
    io::Read,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::{Child, Command, Output, Stdio},
    time::Duration,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ExecutableIdentity {
    pub(crate) dev: u64,
    pub(crate) ino: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ProcessIdentity {
    pub(crate) pid: u32,
    pub(crate) starttime: u64,
    pub(crate) pgid: i32,
    pub(crate) session: i32,
    pub(crate) executable: Option<ExecutableIdentity>,
}

#[cfg(test)]
pub(super) fn wait_for_version(port: u16, target_version: &str, attempts: usize) -> bool {
    wait_for_version_cancellable(port, target_version, attempts, &|| false)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum HealthFailureKind {
    Cancelled,
    Deadline,
    Exited,
    AttemptsExhausted,
}

#[derive(Debug)]
pub(crate) struct HealthCheckError {
    pub(crate) kind: HealthFailureKind,
    reason: &'static str,
    endpoint: String,
    attempts: usize,
    elapsed: Duration,
    last_failure: String,
}

impl std::fmt::Display for HealthCheckError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let label = match self.kind {
            HealthFailureKind::Exited => "退出详情",
            _ => "最后失败",
        };
        write!(
            f,
            "{}；检查地址 {}；已尝试 {} 轮，耗时 {:.1} 秒；{}：{}",
            self.reason,
            self.endpoint,
            self.attempts,
            self.elapsed.as_secs_f64(),
            label,
            self.last_failure
        )
    }
}

fn health_check_error(
    kind: HealthFailureKind,
    reason: &'static str,
    endpoint: &str,
    attempts: usize,
    started: std::time::Instant,
    last_failure: String,
) -> HealthCheckError {
    HealthCheckError {
        kind,
        reason,
        endpoint: endpoint.to_string(),
        attempts,
        elapsed: started.elapsed(),
        last_failure,
    }
}

fn diagnostic_text(raw: &str) -> String {
    raw.chars()
        .map(|character| {
            if character.is_control() {
                ' '
            } else {
                character
            }
        })
        .take(160)
        .collect::<String>()
        .trim()
        .to_string()
}

/// 基于 PID + starttime 的退出监测；只有确认退出、僵尸或 PID 复用才判定退出，
/// `/proc` 读取失败返回 None，不误判存活进程，HTTP 精确版本探测与截止时间仍兜底。
pub(crate) fn process_exit_monitor(pid: i32) -> impl Fn() -> Option<String> {
    enum Watch {
        Disabled,
        AlreadyExited(i32),
        Track(crate::procfs::ProcessIdentity),
    }
    let watch = if pid <= 0 {
        Watch::Disabled
    } else {
        match crate::procfs::process_identity(pid) {
            Ok(Some(identity)) => Watch::Track(identity),
            Ok(None) => Watch::AlreadyExited(pid),
            Err(_) => Watch::Disabled,
        }
    };
    move || match &watch {
        Watch::Disabled => None,
        Watch::AlreadyExited(pid) => Some(format!("内核进程 {pid} 在健康检查开始前已退出或不可见")),
        Watch::Track(identity) => match crate::procfs::identity_status(*identity) {
            crate::procfs::IdentityStatus::Alive | crate::procfs::IdentityStatus::Unknown(_) => {
                None
            }
            crate::procfs::IdentityStatus::Gone => Some(format!(
                "内核进程 {} 已退出（含僵尸状态确认）",
                identity.pid
            )),
            crate::procfs::IdentityStatus::Reused => {
                Some(format!("内核进程 {} 已退出且 PID 已被复用", identity.pid))
            }
        },
    }
}

enum ProbeWindow {
    Running(std::time::Instant),
    Starting(std::time::Instant),
    #[cfg(test)]
    Attempts(usize),
}

pub(crate) fn wait_for_version_deadline_at(
    port: u16,
    target_version: &str,
    deadline: std::time::Instant,
    base_path: &str,
) -> Result<(), String> {
    probe_version(
        port,
        target_version,
        ProbeWindow::Running(deadline),
        &|| false,
        &|| None,
        base_path,
        &|_| {},
    )
    .map_err(|error| error.to_string())
}

pub(crate) fn wait_for_version_deadline_monitored(
    port: u16,
    target_version: &str,
    deadline: std::time::Instant,
    cancelled: &dyn Fn() -> bool,
    exited: &dyn Fn() -> Option<String>,
    base_path: &str,
    protocol: &dyn Fn(bool),
) -> Result<(), HealthCheckError> {
    probe_version(
        port,
        target_version,
        ProbeWindow::Starting(deadline),
        cancelled,
        exited,
        base_path,
        protocol,
    )
}

#[cfg(test)]
pub(crate) fn wait_for_version_cancellable(
    port: u16,
    target_version: &str,
    attempts: usize,
    cancelled: &dyn Fn() -> bool,
) -> bool {
    wait_for_version_cancellable_at(port, target_version, attempts, cancelled, "").is_ok()
}

#[cfg(test)]
pub(crate) fn wait_for_version_cancellable_at(
    port: u16,
    target_version: &str,
    attempts: usize,
    cancelled: &dyn Fn() -> bool,
    base_path: &str,
) -> Result<(), String> {
    probe_version(
        port,
        target_version,
        ProbeWindow::Attempts(attempts),
        cancelled,
        &|| None,
        base_path,
        &|_| {},
    )
    .map_err(|error| error.to_string())
}

fn probe_version(
    port: u16,
    target_version: &str,
    window: ProbeWindow,
    cancelled: &dyn Fn() -> bool,
    exited: &dyn Fn() -> Option<String>,
    base_path: &str,
    protocol: &dyn Fn(bool),
) -> Result<(), HealthCheckError> {
    use std::time::Instant;
    let (attempts, overall_deadline, immediate) = match window {
        ProbeWindow::Running(deadline) => (usize::MAX, Some(deadline), true),
        ProbeWindow::Starting(deadline) => (usize::MAX, Some(deadline), false),
        #[cfg(test)]
        ProbeWindow::Attempts(count) => (count, None, false),
    };
    let endpoint = format!("http://127.0.0.1:{port}{base_path}/api/version");
    let started = Instant::now();
    let mut attempted = 0;
    let mut last_failure = "尚未发起版本请求".to_string();

    // Cancellation and the hard deadline are independent of the costlier /proc reads.
    let mut next_identity_check = started;
    let mut check_stop =
        |attempted: usize, last_failure: &str, force_identity: bool| -> Option<HealthCheckError> {
            if cancelled() {
                return Some(health_check_error(
                    HealthFailureKind::Cancelled,
                    "健康检查已取消",
                    &endpoint,
                    attempted,
                    started,
                    last_failure.to_string(),
                ));
            }
            if overall_deadline.is_some_and(|limit| Instant::now() >= limit) {
                return Some(health_check_error(
                    HealthFailureKind::Deadline,
                    "健康检查已超过截止时间",
                    &endpoint,
                    attempted,
                    started,
                    last_failure.to_string(),
                ));
            }
            let now = Instant::now();
            if !force_identity && now < next_identity_check {
                return None;
            }
            next_identity_check = now + Duration::from_millis(250);
            if let Some(detail) = exited() {
                return Some(health_check_error(
                    HealthFailureKind::Exited,
                    "内核进程在健康检查完成前退出",
                    &endpoint,
                    attempted,
                    started,
                    detail,
                ));
            }
            None
        };

    let capped_timeout = |cap: Duration| -> Duration {
        overall_deadline
            .map(|limit| limit.saturating_duration_since(Instant::now()).min(cap))
            .unwrap_or(cap)
            .max(Duration::from_millis(1))
    };

    'round: for _ in 0..attempts {
        // Poll less often on long starts, keeping the original cadence near the deadline.
        let slow = started.elapsed() >= Duration::from_secs(20)
            && overall_deadline.is_some_and(|limit| {
                limit.saturating_duration_since(Instant::now()) > Duration::from_secs(2)
            });
        let slices = match (immediate && attempted == 0, slow) {
            (true, _) => 0,
            (_, true) => 20,
            _ => 10,
        };
        for _ in 0..slices {
            if let Some(error) = check_stop(attempted, &last_failure, false) {
                return Err(error);
            }
            let mut slice = Duration::from_millis(50);
            if let Some(limit) = overall_deadline {
                let remaining = limit.saturating_duration_since(Instant::now());
                if remaining < slice {
                    slice = remaining;
                }
            }
            if !slice.is_zero() {
                std::thread::sleep(slice);
            }
        }
        if let Some(error) = check_stop(attempted, &last_failure, false) {
            return Err(error);
        }
        attempted += 1;
        let mut request = |path: &str,
                           label: &str|
         -> Result<Result<serde_json::Value, String>, HealthCheckError> {
            use std::io::Write;
            let mut stopped = || check_stop(attempted, &last_failure, false);
            let request = format!("GET {base_path}/api/{path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nX-Fnos-Readiness: 1\r\nConnection: close\r\n\r\n");
            let mut stream = match std::net::TcpStream::connect_timeout(
                &std::net::SocketAddr::from(([127, 0, 0, 1], port)),
                capped_timeout(Duration::from_millis(500)),
            ) {
                Ok(stream) => stream,
                Err(error) => {
                    return Ok(Err(format!("连接内核失败: {error}")));
                }
            };
            let _ = stream.set_read_timeout(Some(capped_timeout(Duration::from_millis(100))));
            let _ = stream.set_write_timeout(Some(capped_timeout(Duration::from_millis(100))));
            if let Err(error) = stream.write_all(request.as_bytes()) {
                return Ok(Err(format!("发送{label}请求失败: {error}")));
            }
            let response_budget = capped_timeout(Duration::from_millis(500));
            let response_deadline = Instant::now() + response_budget;
            let mut buf = Vec::new();
            let mut chunk = [0; 4096];
            let mut complete = false;
            let mut read_error = None;
            while Instant::now() < response_deadline && buf.len() <= 64 * 1024 {
                if let Some(error) = stopped() {
                    return Err(error);
                }
                match stream.read(&mut chunk) {
                    Ok(0) => {
                        complete = true;
                        break;
                    }
                    Ok(n) => buf.extend_from_slice(&chunk[..n]),
                    Err(error)
                        if matches!(
                            error.kind(),
                            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                        ) => {}
                    Err(error) => {
                        read_error = Some(error);
                        break;
                    }
                }
            }
            if let Some(error) = stopped() {
                return Err(error);
            }
            if buf.len() > 64 * 1024 {
                return Ok(Err(format!("{label}响应超过 64 KiB 上限")));
            }
            if let Some(error) = read_error {
                return Ok(Err(format!("读取{label}响应失败: {error}")));
            }
            if !complete {
                return Ok(Err(format!(
                    "{label}响应在 {} ms 内未完整返回",
                    response_budget.as_millis()
                )));
            }
            let response = String::from_utf8_lossy(&buf);
            let mut fields = response
                .lines()
                .next()
                .unwrap_or_default()
                .split_whitespace();
            let http = fields.next();
            let status = fields.next().unwrap_or("未知");
            if !matches!(http, Some("HTTP/1.1" | "HTTP/1.0")) || status != "200" {
                return Ok(Err(format!("内核返回 HTTP {}", diagnostic_text(status))));
            }
            let Some(body_idx) = response.find("\r\n\r\n") else {
                return Ok(Err(format!("{label}响应缺少 HTTP 头结束标记")));
            };
            let payload = match serde_json::from_str::<serde_json::Value>(&response[body_idx + 4..])
            {
                Ok(payload) => payload,
                Err(error) => {
                    return Ok(Err(format!("{label}响应 JSON 无效: {error}")));
                }
            };
            Ok(Ok(payload))
        };
        let payload = match request("version", "版本")? {
            Ok(value) => value,
            Err(detail) => {
                protocol(false);
                last_failure = detail;
                continue;
            }
        };
        let Some(actual_version) = payload.get("version").and_then(|value| value.as_str()) else {
            protocol(false);
            last_failure = "版本响应缺少字符串字段 version".into();
            continue;
        };
        if !version_matches(actual_version, target_version) {
            protocol(false);
            last_failure = format!(
                "内核版本不一致：期望 {}，实际 {}",
                diagnostic_text(target_version),
                diagnostic_text(actual_version)
            );
            continue;
        }
        protocol(true);
        let ready = match payload.get("fnos_core_ready") {
            Some(value) => value.as_bool() == Some(true),
            None => match request("healthz", "就绪")? {
                Ok(health) => {
                    health["status"] == "ok"
                        && health["agents_loaded"]
                            .as_array()
                            .is_some_and(|ids| ids.iter().any(|id| id == "default"))
                }
                Err(detail) => {
                    last_failure = format!("默认 Agent /api/healthz 检查失败: {detail}");
                    continue 'round;
                }
            },
        };
        if !ready {
            last_failure = "版本已匹配，默认 Agent 尚未就绪".into();
            continue;
        }
        if let Some(error) = check_stop(attempted, &last_failure, true) {
            return Err(error);
        }
        return Ok(());
    }
    Err(health_check_error(
        HealthFailureKind::AttemptsExhausted,
        "健康检查未通过",
        &endpoint,
        attempted,
        started,
        last_failure,
    ))
}

type PipeReader = std::thread::JoinHandle<Vec<u8>>;

fn spawn_pipe_reader<R: Read + Send + 'static>(mut stream: R) -> PipeReader {
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = stream.read_to_end(&mut bytes);
        bytes
    })
}

fn wait_with_drained_output(
    child: &mut Child,
    stdout_reader: Option<PipeReader>,
    stderr_reader: Option<PipeReader>,
) -> std::io::Result<Output> {
    let status = child.wait()?;
    let stdout = match stdout_reader {
        Some(reader) => reader
            .join()
            .map_err(|_| std::io::Error::other("stdout reader thread terminated unexpectedly"))?,
        None => Vec::new(),
    };
    let stderr = match stderr_reader {
        Some(reader) => reader
            .join()
            .map_err(|_| std::io::Error::other("stderr reader thread terminated unexpectedly"))?,
        None => Vec::new(),
    };
    Ok(Output {
        status,
        stdout,
        stderr,
    })
}

/// 在独立进程组中运行短命命令；超时后必须回收整个进程组并 wait 子进程。
pub(crate) fn run_with_timeout(
    cmd: Command,
    timeout: Duration,
    label: &str,
) -> std::io::Result<Output> {
    run_with_output_limit(cmd, timeout, label, u64::MAX)
}

pub(crate) fn run_with_output_limit(
    cmd: Command,
    timeout: Duration,
    label: &str,
    limit: u64,
) -> std::io::Result<Output> {
    run_cancellable_probe(cmd, timeout, label, limit, &|| false)
}

pub(crate) fn run_cancellable_probe(
    mut cmd: Command,
    timeout: Duration,
    label: &str,
    limit: u64,
    cancelled: &dyn Fn() -> bool,
) -> std::io::Result<Output> {
    use std::os::unix::process::CommandExt;
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);
    let mut child = cmd.spawn()?;
    let stdout_reader = child
        .stdout
        .take()
        .map(|pipe| spawn_pipe_reader(pipe.take(limit)));
    let stderr_reader = child
        .stderr
        .take()
        .map(|pipe| spawn_pipe_reader(pipe.take(limit)));
    let pid = child.id() as i32;
    let mut identity = capture_process_identity(child.id(), pid).ok();
    let started = std::time::Instant::now();

    loop {
        if identity.is_none() {
            identity = capture_process_identity(child.id(), pid).ok();
        }
        match child.try_wait()? {
            Some(_) => {
                terminate_process_group(&mut child, identity)?;
                return wait_with_drained_output(&mut child, stdout_reader, stderr_reader);
            }
            None if started.elapsed() >= timeout || cancelled() => {
                // A version wrapper can exec another binary. Only refresh the executable
                // of this still-unreaped child with the same process, group and session.
                if let (Some(original), Ok(current)) =
                    (identity, capture_process_identity(child.id(), pid))
                {
                    if current.starttime == original.starttime
                        && current.pgid == original.pgid
                        && current.session == original.session
                        && current.executable.is_some()
                    {
                        identity = Some(current);
                    }
                }
                terminate_process_group(&mut child, identity)?;
                child.wait_with_output()?;
                return Err(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    format!("{label} 超时({}s),已终止", timeout.as_secs_f64()),
                ));
            }
            None => std::thread::sleep(Duration::from_millis(50)),
        }
    }
}

pub(crate) fn install_pid_file(pip_log: &Path) -> std::io::Result<PathBuf> {
    pip_log
        .parent()
        .map(|parent| parent.join("install.pid"))
        .ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "pip log has no parent")
        })
}

fn identity_error(message: impl Into<String>) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::InvalidData, message.into())
}

fn current_process_identity(pid: u32) -> std::io::Result<Option<crate::procfs::ProcessIdentity>> {
    crate::procfs::process_identity(pid as i32).map_err(identity_error)
}

fn executable_identity(pid: u32) -> std::io::Result<ExecutableIdentity> {
    let metadata = std::fs::metadata(format!("/proc/{pid}/exe"))?;
    if !metadata.is_file() {
        return Err(identity_error("process executable is not a regular file"));
    }
    Ok(ExecutableIdentity {
        dev: metadata.dev(),
        ino: metadata.ino(),
    })
}

fn process_is_alive(observed: crate::procfs::ProcessIdentity) -> std::io::Result<bool> {
    match crate::procfs::identity_status(observed) {
        crate::procfs::IdentityStatus::Alive => Ok(true),
        crate::procfs::IdentityStatus::Gone => Ok(false),
        crate::procfs::IdentityStatus::Reused => Err(identity_error(
            "process PID was reused during identity check",
        )),
        crate::procfs::IdentityStatus::Unknown(error) => Err(identity_error(error)),
    }
}

/// Return false only for a confirmed exit. Missing /proc/PID/exe alone is
/// insufficient because a live process may also have an unreadable image.
fn confirm_executable(
    observed: crate::procfs::ProcessIdentity,
    expected: ExecutableIdentity,
    read_executable: impl FnOnce(u32) -> std::io::Result<ExecutableIdentity>,
) -> std::io::Result<bool> {
    match read_executable(observed.pid as u32) {
        Ok(actual) if actual == expected => Ok(true),
        Ok(_) => Err(identity_error(format!(
            "process {} executable changed",
            observed.pid
        ))),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            // Linux can drop /proc/PID/exe just before publishing the zombie state.
            for _ in 0..5 {
                if !process_is_alive(observed)? {
                    return Ok(false);
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            if process_is_alive(observed)? {
                Err(error)
            } else {
                Ok(false)
            }
        }
        Err(error) => Err(error),
    }
}

fn capture_process_identity(pid: u32, pgid: i32) -> std::io::Result<ProcessIdentity> {
    if pgid <= 1 {
        return Err(identity_error("invalid process group identity"));
    }
    let first = current_process_identity(pid)?.ok_or_else(|| {
        identity_error(format!("process {pid} exited before identity registration"))
    })?;
    if first.pgrp != pgid || first.starttime == 0 || first.session <= 1 {
        return Err(identity_error(
            "spawned process group identity could not be verified",
        ));
    }
    let first_alive = process_is_alive(first)?;
    let executable = first_alive.then(|| executable_identity(pid).ok()).flatten();
    let Some(second) = current_process_identity(pid)? else {
        return Ok(ProcessIdentity {
            pid,
            starttime: first.starttime,
            pgid,
            session: first.session,
            executable,
        });
    };
    if second.starttime != first.starttime || second.pgrp != pgid || second.session != first.session
    {
        return Err(identity_error(
            "spawned process identity changed during registration",
        ));
    }
    let second_alive = process_is_alive(second)?;
    if let Some(expected) = executable.filter(|_| second_alive) {
        confirm_executable(second, expected, executable_identity)?;
    }
    Ok(ProcessIdentity {
        pid,
        starttime: first.starttime,
        pgid,
        session: first.session,
        executable,
    })
}

fn verify_process_identity(identity: ProcessIdentity) -> std::io::Result<bool> {
    verify_process_identity_with(identity, executable_identity)
}

fn verify_process_identity_with(
    identity: ProcessIdentity,
    mut read_executable: impl FnMut(u32) -> std::io::Result<ExecutableIdentity>,
) -> std::io::Result<bool> {
    let Some(first) = current_process_identity(identity.pid)? else {
        return Ok(false);
    };
    if first.starttime != identity.starttime {
        return Err(identity_error(format!(
            "process {} starttime changed",
            identity.pid
        )));
    }
    if first.pgrp != identity.pgid || first.session != identity.session {
        return Err(identity_error(format!(
            "process {} process group/session changed",
            identity.pid
        )));
    }
    if !process_is_alive(first)? {
        return Ok(false);
    }
    let executable = identity
        .executable
        .ok_or_else(|| identity_error("registered executable identity is unavailable"))?;
    if !confirm_executable(first, executable, &mut read_executable)? {
        return Ok(false);
    }
    let Some(second) = current_process_identity(identity.pid)? else {
        return Ok(false);
    };
    if second.starttime != identity.starttime
        || second.pgrp != identity.pgid
        || second.session != identity.session
    {
        return Err(identity_error(format!(
            "process {} identity changed during verification",
            identity.pid
        )));
    }
    if !process_is_alive(second)? {
        return Ok(false);
    }
    confirm_executable(second, executable, read_executable)
}

fn process_group_empty(pgid: i32, session: i32) -> std::io::Result<bool> {
    crate::procfs::processes_in_group(pgid, session)
        .map(|members| members.is_empty())
        .map_err(identity_error)
}

impl InstallState {
    pub(crate) fn register_process(
        &self,
        pid: u32,
        pgid: i32,
        pid_file: &Path,
    ) -> std::io::Result<bool> {
        let identity = match capture_process_identity(pid, pgid) {
            Ok(identity) => identity,
            Err(error) => {
                {
                    let mut state = self.inner.lock().unwrap_or_else(|error| error.into_inner());
                    state.pid = pid;
                    state.pgid = pgid;
                    state.session = 0;
                    state.starttime = 0;
                    state.executable = None;
                }
                return Err(error);
            }
        };
        let cancelled = {
            let mut state = self.inner.lock().unwrap_or_else(|error| error.into_inner());
            state.pid = pid;
            state.pgid = pgid;
            state.starttime = identity.starttime;
            state.session = identity.session;
            state.executable = identity.executable;
            state.cancelled || state.shutdown
        };
        let record = format!("{pid}\n{}\n{pgid}\n", identity.starttime);
        atomic_write_0600(&pid_file.to_string_lossy(), &record)?;
        if identity.executable.is_none() {
            let still_alive = match current_process_identity(pid)? {
                Some(current)
                    if current.starttime == identity.starttime
                        && current.pgrp == identity.pgid
                        && current.session == identity.session =>
                {
                    process_is_alive(current)?
                }
                Some(_) => {
                    return Err(identity_error(
                        "spawned process identity changed during registration",
                    ))
                }
                None => false,
            };
            if still_alive {
                return Err(identity_error(
                    "spawned process executable identity could not be verified",
                ));
            }
        }
        Ok(cancelled)
    }

    pub(crate) fn registered_identity(&self, pid: u32) -> Option<ProcessIdentity> {
        let state = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        if state.pid != pid {
            return None;
        }
        Some(ProcessIdentity {
            pid,
            starttime: state.starttime,
            pgid: state.pgid,
            session: state.session,
            executable: state.executable,
        })
    }

    pub(crate) fn clear_process(&self, pid: u32, pid_file: &Path) -> std::io::Result<()> {
        let expected = {
            let state = self.inner.lock().unwrap_or_else(|error| error.into_inner());
            (state.pid == pid).then_some((state.starttime, state.pgid))
        };
        match std::fs::read_to_string(pid_file) {
            Ok(record) => {
                let fields: Vec<_> = record.lines().collect();
                let actual = fields
                    .first()
                    .and_then(|value| value.parse::<u32>().ok())
                    .zip(fields.get(1).and_then(|value| value.parse::<u64>().ok()))
                    .zip(fields.get(2).and_then(|value| value.parse::<i32>().ok()))
                    .map(|((pid, starttime), pgid)| (pid, starttime, pgid));
                let expected = expected.map(|(starttime, pgid)| (pid, starttime, pgid));
                if actual != expected {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        "install.pid no longer belongs to the completed process",
                    ));
                }
                std::fs::remove_file(pid_file)?;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        let mut state = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        if state.pid == pid {
            state.pid = 0;
            state.pgid = 0;
            state.starttime = 0;
            state.session = 0;
            state.executable = None;
        }
        drop(state);
        self.settled.notify_all();
        Ok(())
    }

    pub(crate) fn run_cancellable_command(
        &self,
        cmd: Command,
        timeout: Duration,
        label: &str,
        pid_file: &Path,
    ) -> std::io::Result<Output> {
        self.run_cancellable_command_with_input(cmd, timeout, label, pid_file, None)
    }

    pub(crate) fn run_cancellable_command_with_input(
        &self,
        mut cmd: Command,
        timeout: Duration,
        label: &str,
        pid_file: &Path,
        input: Option<&[u8]>,
    ) -> std::io::Result<Output> {
        use std::io::Write;
        use std::os::unix::process::CommandExt;
        if self.cancelled() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::Interrupted,
                format!("{label} 已取消"),
            ));
        }
        let deadline = self.stage_deadline(timeout);
        if deadline <= std::time::Instant::now() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                format!("{label} 安装超时 (budget_exhausted)"),
            ));
        }
        cmd.stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);
        let mut child = cmd.spawn()?;
        let stdout_reader = child.stdout.take().map(spawn_pipe_reader);
        let stderr_reader = child.stderr.take().map(spawn_pipe_reader);
        let pid = child.id();
        let pgid = pid as i32;
        let registration = self.register_process(pid, pgid, pid_file);
        let registered_cancel = match registration {
            Ok(cancelled) => cancelled,
            Err(error) => {
                let cleanup = terminate_process_group(&mut child, self.registered_identity(pid));
                let recovery_reason = match &cleanup {
                    Ok(()) => format!("无法核实 {label} 子进程身份: {error}"),
                    Err(cleanup_error) => {
                        format!("登记 {label} 进程失败: {error}; 回收失败: {cleanup_error}")
                    }
                };
                self.block_recovery(recovery_reason);
                return Err(match cleanup {
                    Ok(()) => error,
                    Err(cleanup_error) => std::io::Error::other(format!(
                        "register {label} process failed: {error}; cleanup failed: {cleanup_error}"
                    )),
                });
            }
        };
        if registered_cancel {
            self.stop_registered_child(child, pid, pid_file, label, None)?;
            return Err(std::io::Error::new(
                std::io::ErrorKind::Interrupted,
                format!("{label} 已取消"),
            ));
        }
        if let Some(input) = input {
            let write_result = match child.stdin.take() {
                Some(mut stdin) => stdin.write_all(input),
                None => Err(std::io::Error::other("child stdin was not piped")),
            };
            if let Err(error) = write_result {
                return self.stop_registered_child(child, pid, pid_file, label, Some(error));
            }
        }

        loop {
            match child.try_wait() {
                Ok(Some(_)) => {
                    let cleanup =
                        terminate_process_group(&mut child, self.registered_identity(pid));
                    match cleanup {
                        Ok(()) => {
                            let output =
                                wait_with_drained_output(&mut child, stdout_reader, stderr_reader)?;
                            self.clear_or_block(pid, pid_file, label)?;
                            return Ok(output);
                        }
                        Err(error) => {
                            self.block_recovery(format!("{label} process cleanup failed: {error}"));
                            return Err(error);
                        }
                    }
                }
                Ok(None) if self.cancelled() => {
                    self.stop_registered_child(child, pid, pid_file, label, None)?;
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::Interrupted,
                        format!("{label} 已取消"),
                    ));
                }
                Ok(None) if std::time::Instant::now() >= deadline => {
                    self.stop_registered_child(child, pid, pid_file, label, None)?;
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::TimedOut,
                        format!("{label} 超时(阶段上限 {}s),已终止", timeout.as_secs_f64()),
                    ));
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(25)),
                Err(error) => {
                    return self.stop_registered_child(child, pid, pid_file, label, Some(error));
                }
            }
        }
    }

    fn stop_registered_child(
        &self,
        mut child: Child,
        pid: u32,
        pid_file: &Path,
        label: &str,
        original_error: Option<std::io::Error>,
    ) -> std::io::Result<Output> {
        let cleanup = terminate_process_group(&mut child, self.registered_identity(pid));
        match cleanup {
            Ok(()) => {
                let output = child.wait_with_output()?;
                self.clear_or_block(pid, pid_file, label)?;
                match original_error {
                    Some(error) => Err(error),
                    None => Ok(output),
                }
            }
            Err(error) => {
                self.block_recovery(format!("{label} process cleanup failed: {error}"));
                Err(error)
            }
        }
    }

    fn clear_or_block(&self, pid: u32, pid_file: &Path, label: &str) -> std::io::Result<()> {
        if let Err(error) = self.clear_process(pid, pid_file) {
            self.block_recovery(format!("清理 {label} 进程登记失败: {error}"));
            return Err(error);
        }
        Ok(())
    }
}

pub(crate) fn signal_process_group(identity: ProcessIdentity, signal: i32) -> std::io::Result<()> {
    if !matches!(signal, libc::SIGTERM | libc::SIGKILL) {
        return Err(identity_error("unsupported process group signal"));
    }
    if !verify_process_identity(identity)? && process_group_empty(identity.pgid, identity.session)?
    {
        return Ok(());
    }
    if process_group_empty(identity.pgid, identity.session)? {
        return Ok(());
    }
    if unsafe { libc::kill(-identity.pgid, signal) } == 0 {
        return Ok(());
    }
    let error = std::io::Error::last_os_error();
    if error.raw_os_error() == Some(libc::ESRCH)
        && process_group_empty(identity.pgid, identity.session)?
    {
        Ok(())
    } else {
        Err(error)
    }
}

pub(crate) fn terminate_process_group(
    child: &mut Child,
    identity: Option<ProcessIdentity>,
) -> std::io::Result<()> {
    let identity = identity.ok_or_else(|| {
        identity_error("process group cleanup requires a captured leader identity")
    })?;
    let pgid = identity.pgid;
    let session = identity.session;
    if pgid <= 1 || session <= 1 {
        return Err(identity_error("invalid process group/session for cleanup"));
    }
    if !verify_process_identity(identity)? && process_group_empty(pgid, session)? {
        child.wait()?;
        return Ok(());
    }
    if process_group_empty(pgid, session)? {
        child.wait()?;
        return Ok(());
    }
    signal_process_group(identity, libc::SIGTERM)?;

    let term_deadline = std::time::Instant::now() + Duration::from_secs(2);
    loop {
        if process_group_empty(pgid, session)? {
            child.wait()?;
            return Ok(());
        }
        if std::time::Instant::now() >= term_deadline {
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }

    signal_process_group(identity, libc::SIGKILL)?;
    child.wait()?;
    let kill_deadline = std::time::Instant::now() + Duration::from_secs(2);
    loop {
        if process_group_empty(pgid, session)? {
            return Ok(());
        }
        if std::time::Instant::now() >= kill_deadline {
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                format!("process group {pgid} survived SIGKILL"),
            ));
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

/// 实际版本 vs 请求版本:PEP 440 允许前导 v 且大小写不敏感,其余按字面比较。
/// 不相等即失败 —— 宁可报错也不静默装错版本。
pub(super) fn version_matches(actual: &str, want: &str) -> bool {
    crate::version::exact_version(actual.trim())
        .is_some_and(|actual| crate::version::exact_version(want.trim()).as_ref() == Some(&actual))
}

#[cfg(test)]
mod identity_registration_tests {
    use super::*;
    use std::{
        os::unix::process::CommandExt,
        sync::atomic::{AtomicU64, Ordering},
    };

    #[test]
    fn identity_capture_failure_does_not_write_zero_starttime_record() {
        let pid_file = std::env::temp_dir().join(format!(
            "qwenpaw-unverified-process-{}.pid",
            std::process::id()
        ));
        let state = InstallState::new(std::sync::Arc::new(|_| {}), std::sync::Arc::new(|| Ok(0)));
        let result = state.register_process(std::process::id(), 0, &pid_file);
        assert!(result.is_err());
        assert!(
            !pid_file.exists(),
            "unverified identity must not leave a recovery-blocking record"
        );
    }

    #[test]
    fn short_lived_child_gone_before_executable_check_is_registered() {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let pid_file = std::env::temp_dir().join(format!(
            "qwenpaw-short-lived-process-{}-{}.pid",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let mut child = Command::new("/bin/true").process_group(0).spawn().unwrap();
        let pid = child.id();
        let pgid = pid as i32;
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        loop {
            let current = current_process_identity(pid).unwrap();
            if current.is_some_and(|identity| !process_is_alive(identity).unwrap()) {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "short-lived child did not exit before identity registration"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(current_process_identity(pid).unwrap().is_some());
        assert!(
            executable_identity(pid).is_err(),
            "exited child's /proc executable must be unavailable during registration"
        );

        let state = InstallState::new(std::sync::Arc::new(|_| {}), std::sync::Arc::new(|| Ok(0)));
        let registration = state.register_process(pid, pgid, &pid_file);
        let identity = state.registered_identity(pid);
        let record = std::fs::read_to_string(&pid_file).ok();
        child.wait().unwrap();
        let _ = std::fs::remove_file(&pid_file);

        assert!(
            registration.is_ok(),
            "a child that exited before identity registration must not block registration: {registration:?}"
        );
        let identity = identity.expect("the exited child identity must remain registered");
        assert_eq!(identity.executable, None);
        assert!(!verify_process_identity(identity).unwrap());
        assert!(process_group_empty(identity.pgid, identity.session).unwrap());
        assert!(record.is_some_and(|record| record.starts_with(&format!("{pid}\n"))));
    }

    #[test]
    fn second_executable_read_distinguishes_a_changed_image_from_an_exited_child() {
        let mut child = Command::new("/bin/cat")
            .stdin(Stdio::piped())
            .process_group(0)
            .spawn()
            .unwrap();
        let observed = current_process_identity(child.id()).unwrap().unwrap();
        let expected = executable_identity(child.id()).unwrap();
        let different = ExecutableIdentity {
            ino: expected.ino ^ 1,
            ..expected
        };
        assert!(confirm_executable(observed, expected, executable_identity).unwrap());
        assert!(confirm_executable(observed, different, executable_identity).is_err());
        drop(child.stdin.take());
        child.wait().unwrap();
        assert!(!confirm_executable(observed, expected, executable_identity).unwrap());
    }

    #[test]
    fn cleanup_confirms_exit_during_either_executable_read() {
        for exit_on in [1, 2] {
            let mut child = Command::new("/bin/cat")
                .stdin(Stdio::piped())
                .process_group(0)
                .spawn()
                .unwrap();
            let identity = capture_process_identity(child.id(), child.id() as i32).unwrap();
            let mut reads = 0;
            let result = verify_process_identity_with(identity, |pid| {
                reads += 1;
                if reads == exit_on {
                    drop(child.stdin.take());
                    child.wait().unwrap();
                }
                executable_identity(pid)
            });
            assert_eq!(reads, exit_on);
            assert!(!result.unwrap(), "exited process must not be signalled");
            terminate_process_group(&mut child, Some(identity)).unwrap();
        }
    }

    #[test]
    fn cleanup_rejects_a_missing_executable_while_the_leader_is_alive() {
        let mut child = Command::new("/bin/cat")
            .stdin(Stdio::piped())
            .process_group(0)
            .spawn()
            .unwrap();
        let identity = capture_process_identity(child.id(), child.id() as i32).unwrap();
        let result =
            verify_process_identity_with(identity, |_| Err(std::io::ErrorKind::NotFound.into()));
        assert!(child.try_wait().unwrap().is_none());
        drop(child.stdin.take());
        child.wait().unwrap();
        assert_eq!(result.unwrap_err().kind(), std::io::ErrorKind::NotFound);
    }

    #[test]
    fn cleans_a_registered_group_after_its_leader_has_exited() {
        let mut leader = Command::new("/bin/sh")
            .args(["-c", "sleep 30 & printf started >/dev/null; read _"])
            .stdin(Stdio::piped())
            .process_group(0)
            .spawn()
            .unwrap();
        let pid = leader.id();
        let pgid = pid as i32;
        let identity = capture_process_identity(pid, pgid).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while crate::procfs::processes_in_group(pgid, identity.session)
            .unwrap()
            .len()
            < 2
        {
            assert!(
                std::time::Instant::now() < deadline,
                "descendant did not start"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        drop(leader.stdin.take());
        leader.wait().unwrap();
        assert!(!verify_process_identity(identity).unwrap());
        assert!(!process_group_empty(pgid, identity.session).unwrap());

        let result = terminate_process_group(&mut leader, Some(identity));
        if result.is_err() {
            unsafe { libc::kill(-pgid, libc::SIGKILL) };
        }
        leader.wait().unwrap();
        assert!(
            result.is_ok(),
            "leader exit left the registered group unrecoverable: {result:?}"
        );
        assert!(process_group_empty(pgid, identity.session).unwrap());
    }
}
