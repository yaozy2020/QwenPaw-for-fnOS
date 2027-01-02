//! 内核进程管理器 —— 模式裁剪自 dsh backend/dsh.go(MIT)。
//! 血泪清单(每条都有 dsh 线上事故背书,勿删):
//!   - 只按 PID/进程组杀,绝不按进程名杀(误杀持锁进程会留陈旧锁)
//!   - 僵尸判定看 stat 状态字符,不看目录存在(procfs.rs)
//!   - 被管 pid 失效时扫 /proc 重新发现(对账兜底),结果缓存 2s
//!   - 停止三段式:组 TERM(宽限)→ 单 KILL → 组 KILL 清扫
//!   - 不用 Pdeathsig:内核必须在监督者重启(外壳升级)后存活,由 /proc 收养

use std::{
    collections::BTreeMap,
    io::Write as _,
    os::unix::{fs::OpenOptionsExt, process::CommandExt},
    path::Path,
    sync::{
        atomic::{AtomicU16, Ordering},
        Mutex,
    },
    time::{Duration, Instant, SystemTime},
};

use crate::procfs;

/// One cold-start window per process. Stop and rollback have separate budgets.
pub(crate) const READY_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Clone, Debug)]
pub struct KernelConfig {
    pub venv_dir: String,
    pub pid_file: String,
    pub log_file: String,
    pub share_dir: String,
    pub etc_dir: String,
    /// 内核日志级别(向导落盘 → config.rs 白名单校验),spawn 时经 --log-level 下发
    pub log_level: String,
}

fn signal_verified(identity: procfs::ProcessIdentity, signal: i32) -> Result<(), String> {
    use std::os::fd::FromRawFd;

    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, identity.pid, 0) as i32 };
    if fd < 0 {
        let error = std::io::Error::last_os_error();
        if error.raw_os_error() == Some(libc::ESRCH) {
            return Ok(());
        }
        if matches!(
            error.raw_os_error(),
            Some(libc::ENOSYS) | Some(libc::EINVAL)
        ) {
            match procfs::identity_status(identity) {
                procfs::IdentityStatus::Gone => return Ok(()),
                procfs::IdentityStatus::Reused => {
                    return Err(format!(
                        "PID {} identity changed before signal",
                        identity.pid
                    ));
                }
                procfs::IdentityStatus::Unknown(error) => return Err(error),
                procfs::IdentityStatus::Alive => {}
            }
            if unsafe { libc::kill(identity.pid, signal) } == 0 {
                return Ok(());
            }
            let error = std::io::Error::last_os_error();
            return if error.raw_os_error() == Some(libc::ESRCH) {
                Ok(())
            } else {
                Err(format!("signal PID {}: {error}", identity.pid))
            };
        }
        return Err(format!("open pidfd for {}: {error}", identity.pid));
    }
    let pidfd = unsafe { std::os::fd::OwnedFd::from_raw_fd(fd) };
    match procfs::identity_status(identity) {
        procfs::IdentityStatus::Gone => return Ok(()),
        procfs::IdentityStatus::Reused => {
            return Err(format!(
                "PID {} identity changed before signal",
                identity.pid
            ));
        }
        procfs::IdentityStatus::Unknown(error) => return Err(error),
        procfs::IdentityStatus::Alive => {}
    }
    let result = unsafe {
        libc::syscall(
            libc::SYS_pidfd_send_signal,
            std::os::fd::AsRawFd::as_raw_fd(&pidfd),
            signal,
            std::ptr::null::<libc::siginfo_t>(),
            0,
        )
    };
    if result == 0 {
        Ok(())
    } else {
        let error = std::io::Error::last_os_error();
        if error.raw_os_error() == Some(libc::ESRCH) {
            Ok(())
        } else {
            Err(format!("signal PID {}: {error}", identity.pid))
        }
    }
}

fn signal_group_verified(identity: procfs::ProcessIdentity, signal: i32) -> Result<(), String> {
    if identity.pgrp <= 1 || identity.pgrp != identity.pid {
        return Err(format!(
            "refusing to signal unverified process group {}",
            identity.pgrp
        ));
    }
    match procfs::identity_status(identity) {
        procfs::IdentityStatus::Alive => {}
        procfs::IdentityStatus::Gone => {
            if procfs::processes_in_group(identity.pgrp, identity.session)?.is_empty() {
                return Ok(());
            }
        }
        procfs::IdentityStatus::Reused => {
            return Err(format!(
                "process group leader PID {} identity changed",
                identity.pid
            ));
        }
        procfs::IdentityStatus::Unknown(error) => return Err(error),
    }
    if unsafe { libc::kill(-identity.pgrp, signal) } == 0 {
        Ok(())
    } else {
        let error = std::io::Error::last_os_error();
        if error.raw_os_error() == Some(libc::ESRCH) {
            Ok(())
        } else {
            Err(format!("signal process group {}: {error}", identity.pgrp))
        }
    }
}

fn merge_identity(
    processes: &mut BTreeMap<i32, procfs::ProcessIdentity>,
    identity: procfs::ProcessIdentity,
) {
    processes.entry(identity.pid).or_insert(identity);
}

// Snapshot every tree before sending the first TERM. Once a leader exits,
// detached workers no longer have a parent edge back to that leader.
fn stop_trees(processes: &mut BTreeMap<i32, procfs::ProcessIdentity>) -> Result<(), String> {
    if processes.is_empty() {
        return Ok(());
    }
    let roots: Vec<_> = processes.values().copied().collect();
    let groups: Vec<_> = roots
        .iter()
        .copied()
        .filter(|id| id.pid == id.pgrp)
        .collect();
    let collect = |processes: &mut BTreeMap<i32, procfs::ProcessIdentity>| -> Result<(), String> {
        for &root in &roots {
            match procfs::identity_status(root) {
                procfs::IdentityStatus::Gone => continue,
                procfs::IdentityStatus::Alive => {}
                _ => return Err(format!("cannot verify PID {} during stop", root.pid)),
            }
            match procfs::descendants_of_checked(root) {
                Ok(children) => {
                    for child in children {
                        merge_identity(processes, child);
                    }
                }
                Err(_) if procfs::identity_status(root) == procfs::IdentityStatus::Gone => {}
                Err(error) => return Err(error),
            }
        }
        for group in &groups {
            for member in procfs::processes_in_group(group.pid, group.session)? {
                merge_identity(processes, member);
            }
        }
        Ok(())
    };
    collect(processes)?;
    let mut diagnostics = Vec::new();
    for &group in &groups {
        if let Err(e) = signal_group_verified(group, libc::SIGTERM) {
            diagnostics.push(e);
        }
    }
    let mut notified = std::collections::BTreeSet::new();
    for _ in 0..10 {
        for &id in processes.values() {
            if notified.insert(id.pid) {
                if let Err(e) = signal_verified(id, libc::SIGTERM) {
                    diagnostics.push(e);
                }
            }
        }
        if roots
            .iter()
            .all(|id| procfs::identity_status(*id) != procfs::IdentityStatus::Alive)
        {
            break;
        }
        std::thread::sleep(Duration::from_secs(1));
        if let Err(e) = collect(processes) {
            diagnostics.push(e);
            break;
        }
    }
    for &id in &roots {
        if let Err(e) = signal_verified(id, libc::SIGKILL) {
            diagnostics.push(e);
        }
    }
    for &group in &groups {
        if let Err(e) = signal_group_verified(group, libc::SIGKILL) {
            diagnostics.push(e);
        }
    }
    let detached: Vec<_> = processes
        .values()
        .copied()
        .filter(|id| {
            !groups.iter().any(|g| g.pid == id.pgrp)
                && procfs::identity_status(*id) == procfs::IdentityStatus::Alive
        })
        .collect();
    if !detached.is_empty() {
        for &id in &detached {
            if let Err(e) = signal_verified(id, libc::SIGTERM) {
                diagnostics.push(e);
            }
        }
        std::thread::sleep(Duration::from_secs(1));
        for id in detached {
            if let Err(e) = signal_verified(id, libc::SIGKILL) {
                diagnostics.push(e);
            }
        }
    }
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let mut unresolved = Vec::new();
        for &id in processes.values() {
            match procfs::identity_status(id) {
                procfs::IdentityStatus::Gone => {}
                status => unresolved.push(format!("PID {} unresolved: {status:?}", id.pid)),
            }
        }
        for group in &groups {
            for member in procfs::processes_in_group(group.pid, group.session)? {
                unresolved.push(format!(
                    "process group {} still contains PID {}",
                    group.pid, member.pid
                ));
            }
        }
        if unresolved.is_empty() || Instant::now() >= deadline {
            diagnostics.extend(unresolved);
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    if diagnostics.is_empty() {
        Ok(())
    } else {
        Err(diagnostics.join("; "))
    }
}

fn available_loopback_port(requested: u16) -> Result<u16, String> {
    #[cfg(test)]
    if crate::api::test_support::is_fixture_port(requested) {
        return Ok(requested);
    }
    let listener = match std::net::TcpListener::bind(("127.0.0.1", requested)) {
        Ok(listener) => listener,
        Err(error) if error.kind() == std::io::ErrorKind::AddrInUse => {
            std::net::TcpListener::bind(("127.0.0.1", 0))
                .map_err(|error| format!("bind dynamic kernel port: {error}"))?
        }
        Err(error) => return Err(format!("check kernel port {requested}: {error}")),
    };
    listener
        .local_addr()
        .map(|address| address.port())
        .map_err(|error| format!("read dynamic kernel port: {error}"))
}

pub struct KernelManager {
    cfg: KernelConfig,
    pub(crate) console_root: std::path::PathBuf,
    port: AtomicU16,
    log_level: Mutex<String>,
    state: Mutex<State>,
    /// Serialize stale status scans without holding the state mutex across /proc enumeration.
    status_discovery: Mutex<()>,
    version_probe: Mutex<()>,
    /// 进程生命周期操作的序列化锁。
    ///
    /// API 侧的运维互斥锁(tokio Mutex)只能串行化 HTTP 处理器之间的操作;
    /// 安装线程直接调用 spawn/stop 且全程不持有那把锁,因此存在这样的交错:
    /// 用户 restart 已 stop 完、正要 spawn,安装线程先一步 spawn 成功,
    /// 随后 restart 再 spawn 撞上"已在运行"并把它报成重启失败 —— 实际留下了
    /// 一个新内核,状态却显示失败。用 std 锁覆盖两条路径,保证 spawn/stop 不交错。
    lifecycle: Mutex<()>,
}

#[derive(Default)]
struct State {
    shutdown: bool,
    tracked: i32,
    tracked_identity: Option<procfs::ProcessIdentity>,
    process_generation: u64,
    // Display only. A previous process must never publish readiness for a new one.
    startup: Option<(u64, &'static str)>,
    protocol_generation: Option<u64>,
    optional_sdks: Option<(u64, serde_json::Value)>,
    native_proxy_identity: Option<procfs::ProcessIdentity>,
    console: Option<(procfs::ProcessIdentity, crate::console_addon::Launch)>,
    pending_stop: Vec<procfs::ProcessIdentity>,
    last_stop_clean: bool,
    stop_diagnostics: Vec<String>,
    started_wall: Option<SystemTime>,
    cache_pid: i32,
    cache_at: Option<Instant>,
    last_ticks: Option<(i32, u64, Instant, u64)>,
    cache_cpu: Option<f64>,
    cache_rss_kb: i64,
    display_probe_pending: bool,
    version_generation: u64,
    autostart_paused: bool,
    version_cache: String,
    version_cache_at: Option<Instant>,
}

impl State {
    fn sample(&mut self, now: Instant) -> bool {
        let Some(id) = self.tracked_identity.filter(|id| id.pid == self.tracked) else {
            return false;
        };
        let Some(ticks) = procfs::cpu_ticks(id) else {
            return false;
        };
        let previous = self
            .last_ticks
            .filter(|(pid, start, _, _)| (*pid, *start) == (id.pid, id.starttime));
        if previous.is_some_and(|(_, _, at, _)| now.duration_since(at) < Duration::from_millis(250))
        {
            return true;
        }
        self.cache_cpu = previous.and_then(|(_, _, at, old)| {
            let hz = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
            let cores = std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(1);
            let delta = ticks.checked_sub(old)? as f64;
            (hz > 0).then(|| {
                (100.0 * delta / hz as f64 / now.duration_since(at).as_secs_f64() / cores as f64)
                    .clamp(0.0, 100.0)
            })
        });
        self.cache_rss_kb = procfs::rss_kb(id.pid);
        self.last_ticks = Some((id.pid, id.starttime, now, ticks));
        true
    }
}

#[derive(Clone, Debug)]
pub struct KernelStatus {
    pub pid: i32,
    pub running: bool,
    pub adopted: bool,
    pub started_at: Option<SystemTime>,
    pub cpu_percent: Option<f64>,
    pub rss_kb: i64,
    pub port: u16,
}

impl KernelManager {
    pub fn new(cfg: KernelConfig, port: u16) -> Self {
        Self {
            log_level: Mutex::new(cfg.log_level.clone()),
            console_root: std::path::PathBuf::new(),
            cfg,
            port: AtomicU16::new(port),
            state: Mutex::new(State::default()),
            lifecycle: Mutex::new(()),
            status_discovery: Mutex::new(()),
            version_probe: Mutex::new(()),
        }
    }

    pub(crate) fn with_console_root(mut self, root: std::path::PathBuf) -> Self {
        self.console_root = root;
        self
    }

    pub(crate) fn console_status(&self) -> (bool, Option<crate::console_addon::Launch>) {
        let status = self.status_now();
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let launch = state.console.filter(|(id, _)| {
            status.running && status.pid == id.pid && Some(*id) == state.tracked_identity
        });
        (status.running, launch.map(|(_, launch)| launch))
    }

    pub fn entry_identity(&self) -> Option<procfs::ProcessIdentity> {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .tracked_identity
    }

    pub fn supports_native_proxy(&self) -> bool {
        let s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        s.native_proxy_identity.is_some() && s.native_proxy_identity == s.tracked_identity
    }

    pub fn native_proxy_restart_required(&self) -> bool {
        !self.supports_native_proxy()
            && self.status_now().running
            && crate::entry_login::compatible(Path::new(&self.cfg.venv_dir))
    }

    pub fn entry_record(&self) -> std::path::PathBuf {
        crate::entry_login::path(Path::new(&self.cfg.pid_file))
    }

    pub fn port(&self) -> u16 {
        self.port.load(Ordering::Relaxed)
    }

    pub fn set_port(&self, port: u16) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if self.port.swap(port, Ordering::Relaxed) != port {
            // Discovery matches the command line against the port it started with.
            state.process_generation = state.process_generation.wrapping_add(1);
            state.cache_at = None;
        }
    }

    pub fn log_level(&self) -> String {
        self.log_level
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn set_log_level(&self, level: &str) -> Result<(), String> {
        if !matches!(
            level,
            "critical" | "error" | "warning" | "info" | "debug" | "trace"
        ) {
            return Err("日志级别无效".into());
        }
        *self.log_level.lock().unwrap_or_else(|e| e.into_inner()) = level.into();
        Ok(())
    }

    pub fn kernel_version(&self) -> String {
        self.kernel_version_with_timeout(Duration::from_secs(15))
    }

    fn kernel_version_with_timeout(&self, timeout: Duration) -> String {
        let deadline = Instant::now() + timeout;
        let _probe = loop {
            if self.shutting_down() || Instant::now() >= deadline {
                return String::new();
            }
            match self.version_probe.try_lock() {
                Ok(guard) => break guard,
                Err(std::sync::TryLockError::Poisoned(e)) => break e.into_inner(),
                Err(std::sync::TryLockError::WouldBlock) => {
                    std::thread::sleep(Duration::from_millis(25))
                }
            }
        };
        let log_level = self.log_level();
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state
            .version_cache_at
            .map(|at| at.elapsed() < Duration::from_secs(60))
            .unwrap_or(false)
        {
            return state.version_cache.clone();
        }
        let generation = state.version_generation;
        drop(state);
        let runtime = crate::runtime::RuntimeAdapter::new(
            &self.cfg.venv_dir,
            &self.cfg.share_dir,
            &self.cfg.etc_dir,
            log_level,
        );
        // Status, startup and the upgrade callback share this probe. Importing the
        // whole application here competes with the kernel for hundreds of MiB.
        let Ok(cmd) = runtime.version_command() else {
            return String::new();
        };
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() || self.shutting_down() {
            return String::new();
        }
        let version = match crate::install::run_cancellable_probe(
            cmd,
            remaining.min(Duration::from_secs(15)),
            "读取内核版本(缓存失效路径)",
            u64::MAX,
            &|| self.shutting_down(),
        ) {
            Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).trim().to_string(),
            _ => String::new(),
        };
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if generation != state.version_generation || state.shutdown || Instant::now() >= deadline {
            return String::new();
        }
        state.version_cache = version.clone();
        state.version_cache_at = Some(Instant::now());
        version
    }

    pub fn display_version(
        self: &std::sync::Arc<Self>,
        updated: impl FnOnce() + Send + 'static,
    ) -> String {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let current = state.version_cache.clone();
        if !state.display_probe_pending
            && !state
                .version_cache_at
                .is_some_and(|at| at.elapsed() < Duration::from_secs(60))
        {
            state.display_probe_pending = true;
            let kernel = self.clone();
            let previous = current.clone();
            let generation = state.version_generation;
            if std::thread::Builder::new()
                .name("status-version".into())
                .spawn(move || {
                    let version = kernel.kernel_version();
                    let mut state = kernel.state.lock().unwrap_or_else(|e| e.into_inner());
                    state.display_probe_pending = false;
                    let invalidated = generation != state.version_generation;
                    drop(state);
                    if invalidated || previous != version {
                        updated();
                    }
                })
                .is_err()
            {
                state.display_probe_pending = false;
            }
        }
        current
    }

    pub fn installed(&self) -> bool {
        Path::new(&self.cfg.venv_dir).join("bin/python3").exists()
    }

    pub fn invalidate_version(&self) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.version_generation = state.version_generation.wrapping_add(1);
        state.version_cache.clear();
        state.version_cache_at = None;
    }

    pub fn pause_autostart(&self) {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .autostart_paused = true;
    }

    pub fn autostart_paused(&self) -> bool {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .autostart_paused
    }

    pub fn shutting_down(&self) -> bool {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .shutdown
    }

    pub fn prevent_start(&self) {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .shutdown = true;
    }

    pub fn last_stop_clean(&self) -> bool {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .last_stop_clean
    }

    pub fn running_before_install(&self) -> Result<bool, String> {
        let instances = procfs::rediscover_all_in_venv(self.port(), &self.cfg.venv_dir)?;
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.shutdown || !state.pending_stop.is_empty() || !state.stop_diagnostics.is_empty() {
            return Err("内核停止状态未确认，已暂停安装".into());
        }
        match instances.as_slice() {
            [] if state.tracked <= 0 => Ok(false),
            [_] if state.tracked <= 0 && state.tracked_identity.is_none() => Ok(true),
            [only]
                if state.tracked == only.pid
                    && state.tracked_identity.is_some_and(|id| {
                        (id.pid, id.starttime, id.pgrp, id.session)
                            == (only.pid, only.starttime, only.pgrp, only.session)
                    }) =>
            {
                Ok(true)
            }
            _ => Err("无法确认原内核运行状态，已暂停安装".into()),
        }
    }

    pub fn stop_verified_sync(&self) -> Result<(), String> {
        self.stop_sync();
        self.stop_verification_error().map_or(Ok(()), Err)
    }

    pub fn stop_verification_error(&self) -> Option<String> {
        let clean = self.last_stop_clean();
        let status = self.status_now();
        if clean && !status.running {
            None
        } else {
            Some(format!(
                "内核停止核验失败: last_stop_clean={clean}, running={}, pid={}",
                status.running, status.pid
            ))
        }
    }

    fn record_stop_failure(
        &self,
        target: i32,
        target_identity: Option<procfs::ProcessIdentity>,
        pending: Vec<procfs::ProcessIdentity>,
        diagnostics: Vec<String>,
    ) {
        if let Ok(mut log) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.cfg.log_file)
        {
            use std::io::Write as _;
            for diagnostic in &diagnostics {
                let _ = writeln!(log, "[kernel] stop verification failed: {diagnostic}");
            }
        }
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.last_stop_clean = false;
        state.stop_diagnostics = diagnostics;
        state.pending_stop = pending;
        state.process_generation = state.process_generation.wrapping_add(1);
        if target > 0 {
            state.tracked = target;
            state.tracked_identity = target_identity;
            state.cache_pid = target;
        }
    }

    /// 同步启动内核(无 await;由 axum 处理器与安装完成回调直接调用)。
    /// 以独立进程组启动(process_group(0) ≈ setsid)。
    pub fn spawn(&self) -> Result<i32, String> {
        self.spawn_with(None)
    }

    pub(crate) fn spawn_with(
        &self,
        plan: Option<&crate::runtime::RuntimePlan>,
    ) -> Result<i32, String> {
        let _lifecycle = self.lifecycle.lock().unwrap_or_else(|e| e.into_inner());
        {
            let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if st.shutdown {
                return Err("supervisor is shutting down".into());
            }
            if st.tracked != 0 && procfs::process_alive(st.tracked) {
                return Err(format!("kernel already running pid={}", st.tracked));
            }
        }
        if !self.installed() {
            return Err("kernel not installed".into());
        }
        crate::storage::check_space(
            Path::new(&self.cfg.venv_dir),
            Path::new(&self.cfg.log_file),
            256,
        )?;
        let requested_port = self.port();
        let port = available_loopback_port(requested_port)?;
        let var_dir = Path::new(&self.cfg.pid_file)
            .parent()
            .ok_or_else(|| "kernel PID path has no var directory".to_string())?;
        self.set_port(port);
        crate::install::atomic_write_0600(
            &var_dir.join("kernel_port_actual").to_string_lossy(),
            &format!("{port}\n"),
        )
        .map_err(|error| format!("write actual kernel port record: {error}"))?;
        if requested_port != 0 && port != requested_port {
            let message = format!(
                "[supervisor] 指定内核端口 {requested_port} 已被占用，本次已自动回退到空闲端口 {port}（偏好保留 {requested_port}）\n"
            );
            let supervisor_log_path = var_dir.join("supervisor.log");
            for log_path in [Path::new(&self.cfg.log_file), supervisor_log_path.as_path()] {
                if let Ok(mut log) = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .mode(0o600)
                    .open(log_path)
                {
                    let _ = log.write_all(message.as_bytes());
                }
            }
        }
        let playwright_host = std::env::var("QWENPAW_PLAYWRIGHT_DOWNLOAD_HOST")
            .ok()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| "https://npmmirror.com/mirrors/playwright".into());
        // std::process::Command:spawn 可从任意线程调用(安装线程的失败自愈/
        // on_success 都在裸线程上,tokio Command 在无 runtime 上下文会 panic ——
        // 审计 B2 实测:panic + 日志锁毒化,一次 pip 失败砖死安装子系统)
        let log_level = self.log_level();
        let runtime = crate::runtime::RuntimeAdapter::new(
            &self.cfg.venv_dir,
            &self.cfg.share_dir,
            &self.cfg.etc_dir,
            &log_level,
        );
        let mut cmd = match plan {
            Some(plan) => runtime.command_with(plan),
            None => runtime.qwenpaw_command()?,
        };
        cmd.args([
            "app",
            "--host",
            "127.0.0.1",
            "--port",
            &port.to_string(),
            "--log-level",
            &log_level,
        ])
        .env("PLAYWRIGHT_DOWNLOAD_HOST", playwright_host)
        .process_group(0); // 独立进程组:停止时组信号可连带浏览器/MCP 子进程
        let log = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.cfg.log_file)
            .map_err(|e| format!("open kernel log: {e}"))?;
        let base_path = self.base_path();
        if base_path.is_empty() {
            cmd.env_remove("QWENPAW_BASE_PATH");
        } else {
            cmd.env("QWENPAW_BASE_PATH", base_path);
        }
        cmd.env("QWENPAW_FNOS_ENTRY_RECORD", self.entry_record());
        cmd.env("QWENPAW_FNOS_ENTRY_PARENT", std::process::id().to_string());
        let console = crate::console_addon::prepare(
            var_dir,
            &self.console_root,
            Path::new(&self.cfg.venv_dir),
            Path::new(&self.cfg.share_dir),
        );
        let official = crate::install::base_path_patch::official::select(
            var_dir,
            Path::new(&self.cfg.venv_dir),
            true,
        );
        let static_dir = match console.selection {
            crate::console_addon::Frontend::DshWeb => self.console_root.clone(),
            // An empty override lets the upstream resolver search the writable working directory.
            crate::console_addon::Frontend::Official => {
                official.unwrap_or_else(|| std::path::PathBuf::from("/dev/null"))
            }
        };
        cmd.env("QWENPAW_CONSOLE_STATIC_DIR", static_dir);
        let _ = writeln!(&log, "[kernel] console: {console:?}");
        let init_token = crate::entry_login::ensure_init_token(var_dir)?;
        cmd.env("QWENPAW_FNOS_INIT_TOKEN", init_token);
        let venv = Path::new(&self.cfg.venv_dir);
        let compatible = crate::entry_login::compatible(venv);
        let sdks = crate::install::base_path_patch::python_package(venv)
            .ok()
            .and_then(|package| {
                let site = package.parent()?;
                let present = |path: &str| {
                    site.join(path)
                        .symlink_metadata()
                        .is_ok_and(|m| m.is_file())
                };
                Some(serde_json::json!({
                    "anthropic": present("anthropic/__init__.py"),
                    "google_genai": present("google/genai/__init__.py"),
                    "playwright": present("playwright/__init__.py"),
                }))
            });
        if crate::entry_login::selected(&self.entry_record())
            .map_err(|error| format!("无法确认入口登录记录: {error}"))?
            && !compatible
        {
            return Err("当前内核不支持已迁移的入口鉴权，拒绝回退启动".into());
        }
        cmd.stdout(std::process::Stdio::from(
            log.try_clone()
                .map_err(|e| format!("clone kernel log: {e}"))?,
        ));
        cmd.stderr(std::process::Stdio::from(log));
        let mut child = cmd.spawn().map_err(|e| format!("spawn kernel: {e}"))?;
        let pid = child.id() as i32;
        // 收尾线程:wait() 回收僵尸并落退出日志;std Child drop 不杀进程,
        // 内核生命周期仍由自身管理(与原 kill_on_drop(false) 语义一致)
        let log_path = self.cfg.log_file.clone();
        std::thread::spawn(move || {
            use std::io::Write as _;
            if let Ok(st) = child.wait() {
                if let Ok(mut f) = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&log_path)
                {
                    let _ = writeln!(f, "[kernel] pid exited: {st}");
                }
            }
        });
        {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.autostart_paused = false;
            st.tracked = pid;
            st.tracked_identity = procfs::process_identity(pid).ok().flatten();
            st.process_generation = st.process_generation.wrapping_add(1);
            st.native_proxy_identity = st.tracked_identity.filter(|_| compatible);
            st.optional_sdks = sdks.map(|value| (st.process_generation, value));
            st.console = st.tracked_identity.map(|id| (id, console));
            st.started_wall = procfs::started_wall(pid);
            st.cache_pid = pid;
            st.cache_at = Some(Instant::now());
            // Serialize the PID hint with tracked-state updates so an older status
            // scan cannot overwrite the file after this spawn has committed.
            let _ = crate::install::atomic_write_0600(&self.cfg.pid_file, &format!("{pid}\n"));
        }
        Ok(pid)
    }

    pub(crate) fn base_path(&self) -> &'static str {
        crate::runtime::web_base_path(Path::new(&self.cfg.venv_dir))
    }

    /// 启动后健康检查:同一进程在总期限内返回当前版本并确认默认 Agent 就绪。
    /// "进程已创建"不等于"服务成功" —— 改端口/重置认证的成功判定以此为准,
    /// 失败路径据此回滚(超时视为失败,由调用方处理)。
    /// 阻塞式:调用方(axum 处理器)须经 spawn_blocking 包裹。
    pub fn wait_healthy(&self, timeout: Duration) -> Result<(), String> {
        let generation = self
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .process_generation;
        let result = self.check_startup(generation, Instant::now() + timeout);
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if s.process_generation == generation && !s.shutdown {
            s.startup = Some((
                generation,
                if result.is_ok() {
                    "ready"
                } else {
                    "unconfirmed"
                },
            ));
        }
        result
    }

    fn check_startup(&self, generation: u64, deadline: Instant) -> Result<(), String> {
        let cancelled = || {
            let s = self.state.lock().unwrap_or_else(|e| e.into_inner());
            s.shutdown || s.process_generation != generation
        };
        if cancelled() {
            return Err("健康检查已取消".into());
        }
        let pid = self.state.lock().unwrap_or_else(|e| e.into_inner()).tracked;
        if pid <= 0 {
            return Err("内核进程未登记".into());
        }
        let exited = crate::install::process_exit_monitor(pid);
        let expected_version =
            self.kernel_version_with_timeout(deadline.saturating_duration_since(Instant::now()));
        let remaining = deadline.saturating_duration_since(Instant::now());
        if !procfs::process_alive(pid) {
            return Err(format!("内核进程 {pid} 已退出"));
        }
        if expected_version.is_empty() {
            return Err("无法读取内核版本元数据或读取超时".into());
        }
        if remaining.is_zero() {
            return Err("读取内核版本元数据后，健康检查期限已耗尽".into());
        }
        let base_path = self.base_path();
        crate::install::wait_for_version_deadline_monitored(
            self.port(),
            &expected_version,
            deadline,
            &cancelled,
            &exited,
            base_path,
            &|matched| {
                let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
                if s.process_generation == generation && s.tracked == pid && !s.shutdown {
                    s.protocol_generation = matched.then_some(generation);
                }
            },
        )
        .map_err(|error| error.to_string())
    }

    pub(crate) fn observe_install(&self, pid: i32, protocol: bool, ready: bool) {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if pid > 0 && s.tracked == pid && !s.shutdown {
            s.protocol_generation = protocol.then_some(s.process_generation);
            s.startup = Some((
                s.process_generation,
                if ready { "ready" } else { "starting" },
            ));
        }
    }

    pub fn readiness_for(&self, pid: i32) -> serde_json::Value {
        let s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let current = pid > 0 && s.tracked == pid && !s.shutdown;
        let protocol = current && s.protocol_generation == Some(s.process_generation);
        let default_agent = protocol && s.startup == Some((s.process_generation, "ready"));
        let sdks = s
            .optional_sdks
            .as_ref()
            .filter(|(generation, _)| current && *generation == s.process_generation)
            .map(|(_, sdk)| sdk);
        serde_json::json!({"process": current, "protocol": protocol, "default_agent": default_agent, "optional_sdk_files": sdks})
    }

    pub fn startup_for(&self, pid: i32) -> Option<&'static str> {
        let s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        s.startup
            .filter(|(generation, _)| {
                *generation == s.process_generation && s.tracked == pid && pid > 0
            })
            .map(|(_, phase)| phase)
    }

    // Interactive and automatic starts are observed without delaying the first
    // status frame or holding the mutation lock. Only transactions stop on failure.
    pub fn spawn_observed(
        self: &std::sync::Arc<Self>,
        events: crate::events::Events,
    ) -> Result<i32, String> {
        self.spawn_observed_with(events, None)
    }

    pub(crate) fn spawn_observed_with(
        self: &std::sync::Arc<Self>,
        events: crate::events::Events,
        plan: Option<&crate::runtime::RuntimePlan>,
    ) -> Result<i32, String> {
        let pid = self.spawn_with(plan)?;
        let deadline = Instant::now() + READY_TIMEOUT;
        let generation = {
            let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let generation = s.process_generation;
            s.startup = Some((generation, "starting"));
            generation
        };
        let kernel = self.clone();
        let observe = move || {
            let result = kernel.check_startup(generation, deadline);
            let mut s = kernel.state.lock().unwrap_or_else(|e| e.into_inner());
            if s.process_generation != generation || s.shutdown {
                return;
            }
            s.startup = Some((
                generation,
                if result.is_ok() {
                    "ready"
                } else {
                    "unconfirmed"
                },
            ));
            drop(s);
            events.invalidate();
        };
        if std::thread::Builder::new()
            .name("kernel-readiness".into())
            .spawn(observe)
            .is_err()
        {
            self.state.lock().unwrap_or_else(|e| e.into_inner()).startup =
                Some((generation, "unconfirmed"));
        }
        Ok(pid)
    }

    /// 三段式停止:组 TERM(宽限 10s)→ 单 KILL → 组 KILL 清扫。
    /// 异步非阻塞接口:将阻塞的睡眠轮询放进 spawn_blocking,不占用 Tokio 工作线程
    pub async fn stop(self: &std::sync::Arc<Self>) {
        let this = std::sync::Arc::clone(self);
        let _ = tokio::task::spawn_blocking(move || this.stop_sync()).await;
    }

    pub fn stop_sync(&self) {
        self.stop_processes(false);
    }

    pub fn stop_for_uninstall(&self) -> Result<(), String> {
        self.stop_processes(true);
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.last_stop_clean {
            Ok(())
        } else {
            Err(state.stop_diagnostics.join("; "))
        }
    }

    fn stop_processes(&self, uninstall: bool) {
        let _lifecycle = self.lifecycle.lock().unwrap_or_else(|e| e.into_inner());
        let (target, tracked, pending) = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.last_stop_clean = false;
            state.stop_diagnostics.clear();
            (
                state.tracked,
                state.tracked_identity,
                state.pending_stop.clone(),
            )
        };
        let mut processes = BTreeMap::new();
        let result = (|| -> Result<(), String> {
            for identity in pending.into_iter().chain(tracked) {
                match procfs::identity_status(identity) {
                    procfs::IdentityStatus::Alive => merge_identity(&mut processes, identity),
                    procfs::IdentityStatus::Gone => {},
                    procfs::IdentityStatus::Reused => return Err(format!("tracked PID {} identity changed: recorded starttime {} no longer matches the current process",identity.pid,identity.starttime)),
                    procfs::IdentityStatus::Unknown(error) => return Err(error),
                }
            }
            let candidates = if uninstall {
                procfs::uninstall_processes(&self.cfg, false)?
            } else {
                procfs::rediscover_all_in_venv(self.port(), &self.cfg.venv_dir)?
            };
            for identity in candidates {
                merge_identity(&mut processes, identity);
            }
            if target > 0
                && tracked.is_none()
                && !processes.contains_key(&target)
                && procfs::process_identity(target)?.is_some()
            {
                return Err(format!("cannot verify tracked PID {target}"));
            }
            stop_trees(&mut processes)?;
            if uninstall {
                let remaining = procfs::uninstall_processes(&self.cfg, true)?;
                if !remaining.is_empty() {
                    return Err(format!("卸载前仍有受管进程存活: {remaining:?}"));
                }
            }
            match std::fs::remove_file(&self.cfg.pid_file) {
                Ok(()) => Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(e) => Err(format!("remove kernel PID file: {e}")),
            }
        })();
        if let Err(error) = result {
            self.record_stop_failure(
                target,
                tracked,
                processes.into_values().collect(),
                vec![error],
            );
            return;
        }
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.process_generation = state.process_generation.wrapping_add(1);
        state.tracked = 0;
        state.tracked_identity = None;
        state.pending_stop.clear();
        state.cache_pid = 0;
        state.cache_at = None;
        state.started_wall = None;
        state.last_stop_clean = true;
    }

    pub fn metrics_now(&self) -> (i32, Option<SystemTime>, Option<f64>, i64) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if st.sample(Instant::now()) {
            (st.tracked, st.started_wall, st.cache_cpu, st.cache_rss_kb)
        } else {
            (0, None, None, 0)
        }
    }

    fn cached_status_locked(&self, state: &mut State, now: Instant) -> Option<KernelStatus> {
        let cache_valid = state
            .cache_at
            .is_some_and(|at| now.duration_since(at) < Duration::from_secs(2))
            && state.cache_pid == state.tracked
            && if state.cache_pid == 0 {
                state.tracked_identity.is_none()
            } else {
                state.sample(now)
            };
        if !cache_valid {
            return None;
        }
        let running = state.cache_pid > 0;
        Some(KernelStatus {
            pid: state.cache_pid,
            running,
            adopted: false,
            started_at: running.then_some(state.started_wall).flatten(),
            cpu_percent: running.then_some(state.cache_cpu).flatten(),
            rss_kb: if running { state.cache_rss_kb } else { 0 },
            port: self.port(),
        })
    }

    fn status_after_discovery_error(&self, state: &mut State, now: Instant) -> KernelStatus {
        let pid = state.tracked;
        let identity = state.tracked_identity.filter(|id| id.pid == pid);
        let running = identity
            .is_some_and(|id| matches!(procfs::identity_status(id), procfs::IdentityStatus::Alive));
        let (cpu_percent, rss_kb) = if running && state.sample(now) {
            (state.cache_cpu, state.cache_rss_kb)
        } else {
            (None, 0)
        };
        KernelStatus {
            pid,
            running,
            adopted: false,
            started_at: running.then_some(state.started_wall).flatten(),
            cpu_percent,
            rss_kb,
            port: self.port(),
        }
    }

    /// 内核状态:受管 pid 失效时 /proc 重新发现并收养(结果缓存 2s)。
    pub fn status_now(&self) -> KernelStatus {
        self.status_now_with_discovery(procfs::rediscover_all_in_venv)
    }

    fn status_now_with_discovery<F>(&self, mut discover: F) -> KernelStatus
    where
        F: FnMut(u16, &str) -> Result<Vec<procfs::ProcessIdentity>, String>,
    {
        loop {
            {
                let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(status) = self.cached_status_locked(&mut state, Instant::now()) {
                    return status;
                }
            }

            // Only one stale scan runs at a time. The shared state lock is held
            // briefly to snapshot and commit, never while enumerating /proc.
            let scan = self
                .status_discovery
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let generation = {
                let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(status) = self.cached_status_locked(&mut state, Instant::now()) {
                    return status;
                }
                state.process_generation
            };

            match discover(self.port(), &self.cfg.venv_dir) {
                Err(error) => {
                    if let Ok(mut log) = std::fs::OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(&self.cfg.log_file)
                    {
                        use std::io::Write as _;
                        let _ = writeln!(log, "[kernel] status rediscovery failed: {error}");
                    }
                    let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                    if state.process_generation != generation {
                        drop(state);
                        drop(scan);
                        continue;
                    }
                    return self.status_after_discovery_error(&mut state, Instant::now());
                }
                Ok(all) => {
                    let identity = all.into_iter().max_by_key(|id| id.pid);
                    let best = identity.map_or(0, |id| id.pid);
                    let started_wall = (best > 0).then(|| procfs::started_wall(best)).flatten();
                    let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                    if state.process_generation != generation {
                        drop(state);
                        drop(scan);
                        continue;
                    }

                    let mut adopted = false;
                    if best != state.tracked
                        || identity.map(|id| id.starttime)
                            != state.tracked_identity.map(|id| id.starttime)
                    {
                        adopted = best > 0;
                        state.tracked = best;
                        state.tracked_identity = identity;
                        state.started_wall = started_wall;
                        state.process_generation = state.process_generation.wrapping_add(1);
                        if best > 0 {
                            let _ = crate::install::atomic_write_0600(
                                &self.cfg.pid_file,
                                &format!("{best}\n"),
                            );
                        }
                    }
                    let pid = state.tracked;
                    state.cache_pid = pid;
                    state.cache_at = Some(Instant::now());
                    let now = Instant::now();
                    let running = pid > 0 && procfs::process_alive(pid);
                    let started_wall = if running { state.started_wall } else { None };
                    let (cpu, rss) = if running && state.sample(now) {
                        (state.cache_cpu, state.cache_rss_kb)
                    } else {
                        (None, 0)
                    };
                    return KernelStatus {
                        pid,
                        running,
                        adopted,
                        started_at: started_wall,
                        cpu_percent: cpu,
                        rss_kb: rss,
                        port: self.port(),
                    };
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn automatic_kernel_port_is_an_actual_free_loopback_port() {
        let actual = available_loopback_port(0).unwrap();
        assert_ne!(actual, 0);
        assert!(actual >= 1024);
        let listener = std::net::TcpListener::bind(("127.0.0.1", actual)).unwrap();
        assert_eq!(listener.local_addr().unwrap().port(), actual);
    }

    #[test]
    fn occupied_kernel_port_uses_an_unreserved_dynamic_port() {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let requested = listener.local_addr().unwrap().port();
        let actual = available_loopback_port(requested).unwrap();
        assert_ne!(actual, requested);
        assert!(actual >= 1024);
    }

    #[test]
    fn valid_status_cache_reuses_the_cpu_sample_without_another_sleep() {
        let dir = std::env::temp_dir().join(format!("qwenpaw-status-cache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let kernel = KernelManager::new(
            KernelConfig {
                venv_dir: dir.join("venv").to_string_lossy().into_owned(),
                pid_file: dir.join("kernel.pid").to_string_lossy().into_owned(),
                log_file: dir.join("kernel.log").to_string_lossy().into_owned(),
                share_dir: dir.to_string_lossy().into_owned(),
                etc_dir: dir.to_string_lossy().into_owned(),
                log_level: "info".into(),
            },
            crate::api::test_support::free_port(),
        );
        let pid = std::process::id() as i32;
        {
            let mut state = kernel.state.lock().unwrap();
            state.cache_pid = pid;
            state.cache_at = Some(Instant::now());
            state.tracked = pid;
            let id = procfs::process_identity(pid).unwrap().unwrap();
            state.tracked_identity = Some(id);
            state.last_ticks = Some((
                pid,
                id.starttime,
                Instant::now(),
                procfs::cpu_ticks(id).unwrap(),
            ));
            state.cache_cpu = Some(42.0);
            state.cache_rss_kb = 1024;
        }

        let started = Instant::now();
        let status = kernel.status_now();

        assert!(started.elapsed() < Duration::from_millis(200));
        assert_eq!(status.pid, pid);
        assert_eq!(status.cpu_percent, Some(42.0));
        assert_eq!(status.rss_kb, 1024);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn changing_the_port_discards_discovery_and_expires_cached_absence() {
        use crate::api::test_support::{free_port, TestDir};

        let dir = TestDir::new("status-port-change");
        let port = free_port();
        let state = dir.state(port);
        let mut scanned = Vec::new();
        let result = state.kernel.status_now_with_discovery(|candidate, _| {
            scanned.push(candidate);
            if candidate == port {
                state.kernel.set_port(0);
                let old = procfs::process_identity(std::process::id() as i32)
                    .unwrap()
                    .unwrap();
                return Ok(vec![old]);
            }
            Ok(vec![])
        });
        assert_eq!(scanned, [port, 0]);
        assert!(!result.running);
        assert!(!Path::new(&state.kernel.cfg.pid_file).exists());

        state.kernel.set_port(0);
        state
            .kernel
            .status_now_with_discovery(|_, _| panic!("unchanged port cleared cache"));
        state.kernel.set_port(port);
        state.kernel.status_now_with_discovery(|candidate, _| {
            scanned.push(candidate);
            Ok(vec![])
        });
        assert_eq!(scanned, [port, 0, port]);
    }

    #[test]
    fn failed_status_discovery_preserves_tracked_identity_without_caching() {
        use crate::api::test_support::TestDir;

        let dir = TestDir::new("failed-status-discovery");
        let state = dir.state(crate::api::test_support::free_port());
        let venv = Path::new(&state.home_dir).join("venv");
        std::fs::write(&venv, "not a directory").unwrap();
        let pid = std::process::id() as i32;
        let identity = procfs::process_identity(pid).unwrap().unwrap();
        {
            let mut cache = state.kernel.state.lock().unwrap();
            cache.tracked = pid;
            cache.tracked_identity = Some(identity);
            cache.cache_pid = pid;
            cache.cache_at = None;
        }

        let status = state.kernel.status_now();
        assert!(status.running);
        assert_eq!(status.pid, pid);
        let cache = state.kernel.state.lock().unwrap();
        assert_eq!(cache.tracked, pid);
        assert_eq!(cache.tracked_identity, Some(identity));
        assert!(
            cache.cache_at.is_none(),
            "failed discovery must not cache an empty result"
        );
    }

    #[test]
    fn display_readers_share_one_probe_and_discard_the_invalidated_environment() {
        use crate::api::test_support::{install_python, TestDir};
        use std::{fs, sync::mpsc, time::Duration};
        let dir = TestDir::new("display-version-change");
        let state = dir.state(crate::api::test_support::free_port());
        assert!(!state.kernel.installed());
        assert!(state
            .kernel
            .state
            .lock()
            .unwrap()
            .version_cache_at
            .is_none());
        let python = install_python(&dir, &state, "");
        fs::write(&python, "#!/bin/sh\nd=$(dirname \"$0\"); v=$(cat \"$d/version\"); echo call >> \"$d/calls\"; while [ ! -f \"$d/release\" ]; do sleep .02; done; echo \"$v\"\n").unwrap();
        let bin = python.parent().unwrap();
        fs::write(bin.join("version"), "old").unwrap();
        let (tx, rx) = mpsc::channel();
        for _ in 0..10 {
            let tx = tx.clone();
            assert_eq!(
                state.kernel.display_version(move || tx.send(()).unwrap()),
                ""
            );
        }
        let start = Instant::now();
        while !bin.join("calls").exists() {
            assert!(start.elapsed() < Duration::from_secs(2));
            std::thread::sleep(Duration::from_millis(10));
        }
        state.kernel.invalidate_version();
        fs::write(bin.join("version"), "new").unwrap();
        fs::write(bin.join("release"), "1").unwrap();
        rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(
            state.kernel.display_version(move || tx.send(()).unwrap()),
            ""
        );
        rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(
            state
                .kernel
                .display_version(|| panic!("unexpected extra probe")),
            "new"
        );
        assert_eq!(
            fs::read_to_string(bin.join("calls")).unwrap(),
            "call\ncall\n"
        );
    }

    #[test]
    fn first_cpu_sample_and_mismatched_process_identity_are_not_reported_as_zero_load() {
        let pid = std::process::id() as i32;
        let id = procfs::process_identity(pid).unwrap().unwrap();
        let now = Instant::now();
        let mut s = State {
            tracked: pid,
            tracked_identity: Some(id),
            ..Default::default()
        };
        assert!(s.sample(now));
        assert!(s.cache_cpu.is_none());
        assert!(s.cache_rss_kb > 0);
        assert!(s.sample(now + Duration::from_secs(1)));
        assert!(s.cache_cpu.is_some_and(|v| (0.0..=100.0).contains(&v)));
        s.tracked_identity.as_mut().unwrap().starttime += 1;
        assert!(!s.sample(now + Duration::from_secs(2)));
    }

    #[test]
    fn kernel_version_is_cached_and_explicitly_invalidated() {
        let dir =
            std::env::temp_dir().join(format!("qwenpaw-version-cache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("venv/bin")).unwrap();
        let python = dir.join("venv/bin/python3");
        std::fs::write(
            &python,
            "#!/bin/bash\nprintf 'call\\n' >> \"$(dirname \"$0\")/calls\"\nsleep 0.1\nprintf '2.3.0\\n'\n",
        )
        .unwrap();
        let mut permissions = std::fs::metadata(&python).unwrap().permissions();
        use std::os::unix::fs::PermissionsExt;
        permissions.set_mode(0o755);
        std::fs::set_permissions(&python, permissions).unwrap();
        let kernel = KernelManager::new(
            KernelConfig {
                venv_dir: dir.join("venv").to_string_lossy().into_owned(),
                pid_file: dir.join("kernel.pid").to_string_lossy().into_owned(),
                log_file: dir.join("kernel.log").to_string_lossy().into_owned(),
                share_dir: dir.to_string_lossy().into_owned(),
                etc_dir: dir.to_string_lossy().into_owned(),
                log_level: "info".into(),
            },
            crate::api::test_support::free_port(),
        );
        assert_eq!(kernel.kernel_version(), "2.3.0");
        assert_eq!(kernel.kernel_version(), "2.3.0");
        assert_eq!(
            std::fs::read_to_string(dir.join("venv/bin/calls"))
                .unwrap()
                .lines()
                .count(),
            1
        );
        kernel.invalidate_version();
        let kernel = std::sync::Arc::new(kernel);
        let workers: Vec<_> = (0..2)
            .map(|_| {
                let kernel = kernel.clone();
                std::thread::spawn(move || kernel.kernel_version())
            })
            .collect();
        for worker in workers {
            assert_eq!(worker.join().unwrap(), "2.3.0");
        }
        assert_eq!(
            std::fs::read_to_string(dir.join("venv/bin/calls"))
                .unwrap()
                .lines()
                .count(),
            2,
            "concurrent cache misses must share one metadata probe"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod lifecycle_tests {
    use super::*;
    use std::{
        path::{Path, PathBuf},
        sync::{
            atomic::{AtomicUsize, Ordering},
            Arc, Barrier,
        },
        time::{Duration, Instant, SystemTime, UNIX_EPOCH},
    };

    static NEXT_TEST_DIR: AtomicUsize = AtomicUsize::new(0);

    struct KernelTestCleanup {
        kernel: Arc<KernelManager>,
        dir: PathBuf,
        helper_pids: Arc<Mutex<Vec<i32>>>,
        helper_script: PathBuf,
        helper_token: String,
    }

    impl Drop for KernelTestCleanup {
        fn drop(&mut self) {
            self.kernel.stop_sync();
            let mut pids = self
                .helper_pids
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            if let Ok(contents) = std::fs::read_to_string(self.dir.join("helper-pids")) {
                pids.extend(contents.lines().filter_map(|line| line.parse::<i32>().ok()));
            }
            pids.sort_unstable();
            pids.dedup();
            for pid in &pids {
                if is_test_helper(*pid, &self.helper_script, &self.helper_token) {
                    unsafe {
                        libc::kill(-pid, libc::SIGKILL);
                        libc::kill(*pid, libc::SIGKILL);
                    }
                }
            }
            let deadline = Instant::now() + Duration::from_secs(2);
            while Instant::now() < deadline
                && pids
                    .iter()
                    .any(|pid| is_test_helper(*pid, &self.helper_script, &self.helper_token))
            {
                std::thread::sleep(Duration::from_millis(10));
            }
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn new_test_dir() -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        loop {
            let serial = NEXT_TEST_DIR.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "qwenpaw-lifecycle-{}-{nonce}-{serial}",
                std::process::id()
            ));
            match std::fs::create_dir(&dir) {
                Ok(()) => return dir,
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("create lifecycle test directory: {error}"),
            }
        }
    }

    fn shell_quote(value: &str) -> String {
        format!("'{}'", value.replace('\'', "'\\''"))
    }

    fn is_test_helper(pid: i32, helper_script: &Path, helper_token: &str) -> bool {
        if !procfs::process_alive(pid) || procfs::group_of(pid) != pid {
            return false;
        }
        let Ok(cmdline) = std::fs::read(format!("/proc/{pid}/cmdline")) else {
            return false;
        };
        let script = helper_script.to_string_lossy();
        cmdline
            .split(|byte| *byte == 0)
            .any(|arg| arg == script.as_bytes() || arg == helper_token.as_bytes())
    }

    fn wait_for_test_helper(pid: i32, helper_script: &Path, helper_token: &str) -> bool {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            if is_test_helper(pid, helper_script, helper_token) {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn wait_for_helper_pids(path: &Path, minimum: usize) -> Vec<i32> {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            if let Ok(contents) = std::fs::read_to_string(path) {
                if contents.lines().count() >= minimum {
                    return contents
                        .lines()
                        .map(|line| line.parse::<i32>().expect("helper must record a valid PID"))
                        .collect();
                }
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for helper PID log at {}",
                path.display()
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    // 工单10 回归:spawn/stop 必须互不交错。
    // 无 lifecycle 锁时,两个线程的 spawn 可以同时通过"是否已在运行"检查,
    // 结果是两份进程或一次假失败。
    #[test]
    fn runtime_log_level_reaches_spawn_and_rejects_invalid_values() {
        let dir =
            std::env::temp_dir().join(format!("qwenpaw-runtime-loglevel-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        let python = dir.join("bin/python3");
        std::fs::write(
            &python,
            r#"#!/bin/bash
printf '%s\n' "$@" > argv
printf '%s' "$QWENPAW_LOG_LEVEL" > level
printf '%s' "$QWENPAW_FNOS_INIT_TOKEN" > init-token
printf '%s' "${QWENPAW_BASE_PATH-unset}" > base-path.tmp
mv base-path.tmp base-path
"#,
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&python, std::fs::Permissions::from_mode(0o755)).unwrap();
        let kernel = KernelManager::new(
            KernelConfig {
                venv_dir: dir.to_string_lossy().into_owned(),
                pid_file: dir.join("kernel.pid").to_string_lossy().into_owned(),
                log_file: dir.join("kernel.log").to_string_lossy().into_owned(),
                share_dir: dir.to_string_lossy().into_owned(),
                etc_dir: dir.to_string_lossy().into_owned(),
                log_level: "info".into(),
            },
            crate::api::test_support::free_port(),
        );
        assert_eq!(kernel.log_level(), "info");
        kernel.set_log_level("debug").unwrap();
        assert!(kernel.set_log_level("verbose").is_err());
        assert_eq!(kernel.log_level(), "debug");
        let check_mount = |expected: &str| {
            let path = dir.join("base-path");
            kernel.spawn().unwrap();
            for _ in 0..100 {
                if path.exists() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            kernel.stop_sync();
            assert_eq!(std::fs::read_to_string(&path).unwrap(), expected);
            std::fs::remove_file(path).unwrap();
        };
        let marker = dir.join(".qwenpaw-base-path-patch");
        check_mount("unset");
        std::fs::write(&marker, "fixture\n").unwrap();
        check_mount("/app/qwenpaw/web");
        std::fs::remove_file(&marker).unwrap();
        std::os::unix::fs::symlink(dir.join("level"), &marker).unwrap();
        check_mount("unset");
        assert_eq!(std::fs::read_to_string(dir.join("level")).unwrap(), "debug");
        assert_eq!(
            std::fs::read_to_string(dir.join("init-token")).unwrap(),
            std::fs::read_to_string(dir.join("fnos-init-token")).unwrap()
        );
        assert_eq!(
            std::fs::metadata(dir.join("fnos-init-token"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        let argv = std::fs::read_to_string(dir.join("argv")).unwrap();
        assert!(argv.contains("--host\n127.0.0.1\n"));
        assert!(argv.ends_with("--log-level\ndebug\n"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn lifecycle_lock_serializes_spawn_and_stop() {
        const SPAWNERS: usize = 12;
        let dir = new_test_dir();
        std::fs::create_dir_all(dir.join("venv/bin")).unwrap();
        let helper_script = dir.join("venv/bin/python3");
        let helper_token = format!(
            "qwenpaw-lifecycle-helper-{}",
            dir.file_name().unwrap().to_string_lossy()
        );
        let helper_pid_log = dir.join("helper-pids");
        let helper_body = format!(
            "#!/bin/bash\nprintf '%s\\n' \"$$\" >> {}\nexec -a {} /bin/sleep 120\n",
            shell_quote(&helper_pid_log.to_string_lossy()),
            shell_quote(&helper_token),
        );
        std::fs::write(&helper_script, helper_body).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&helper_script, std::fs::Permissions::from_mode(0o755)).unwrap();

        let km = Arc::new(KernelManager::new(
            KernelConfig {
                venv_dir: dir.join("venv").to_string_lossy().into_owned(),
                pid_file: dir.join("kernel.pid").to_string_lossy().into_owned(),
                log_file: dir.join("kernel.log").to_string_lossy().into_owned(),
                share_dir: dir.to_string_lossy().into_owned(),
                etc_dir: dir.to_string_lossy().into_owned(),
                log_level: "info".into(),
            },
            crate::api::test_support::free_port(),
        ));
        let spawned_pids = Arc::new(Mutex::new(Vec::new()));
        let _cleanup = KernelTestCleanup {
            kernel: Arc::clone(&km),
            dir: dir.clone(),
            helper_pids: Arc::clone(&spawned_pids),
            helper_script: helper_script.clone(),
            helper_token: helper_token.clone(),
        };

        let start = Arc::new(Barrier::new(SPAWNERS + 1));
        let mut spawn_threads = Vec::with_capacity(SPAWNERS);
        for _ in 0..SPAWNERS {
            let kernel = Arc::clone(&km);
            let gate = Arc::clone(&start);
            let pids = Arc::clone(&spawned_pids);
            spawn_threads.push(std::thread::spawn(move || {
                gate.wait();
                let result = kernel.spawn();
                if let Ok(pid) = result {
                    pids.lock().unwrap_or_else(|e| e.into_inner()).push(pid);
                    Ok(pid)
                } else {
                    result
                }
            }));
        }
        start.wait();
        let first_results: Vec<_> = spawn_threads
            .into_iter()
            .map(|thread| thread.join())
            .collect::<Vec<_>>()
            .into_iter()
            .map(|result| result.expect("spawn worker panicked"))
            .collect();
        let first_successes: Vec<i32> = first_results
            .iter()
            .filter_map(|result| result.as_ref().ok().copied())
            .collect();
        assert_eq!(
            first_successes.len(),
            1,
            "a concurrent spawn wave must create exactly one helper: {first_results:?}"
        );

        let first_helper_pids = wait_for_helper_pids(&helper_pid_log, 1);
        assert_eq!(first_helper_pids, first_successes);
        let pid_file = dir.join("kernel.pid");
        let pid_content = std::fs::read_to_string(&pid_file).expect("spawn must write a PID file");
        assert!(
            pid_content.ends_with('\n'),
            "PID file must end with a newline: {pid_content:?}"
        );
        let pid_file_pid = pid_content
            .trim()
            .parse::<i32>()
            .expect("PID file must contain an integer");
        assert_eq!(pid_file_pid, first_successes[0]);
        let helper_ready = wait_for_test_helper(pid_file_pid, &helper_script, &helper_token);
        let helper_cmdline = std::fs::read(format!("/proc/{pid_file_pid}/cmdline"))
            .map(|bytes| String::from_utf8_lossy(&bytes).replace('\0', " "))
            .unwrap_or_else(|error| format!("<read failed: {error}>"));
        let helper_group = procfs::group_of(pid_file_pid);
        assert!(
            helper_ready,
            "helper identity did not become readable: pid={pid_file_pid}, group={helper_group}, cmdline={helper_cmdline:?}"
        );
        assert_eq!(procfs::group_of(pid_file_pid), pid_file_pid);
        assert_eq!(
            km.state.lock().unwrap_or_else(|e| e.into_inner()).tracked,
            pid_file_pid
        );

        let race = Arc::new(Barrier::new(SPAWNERS + 2));
        let mut race_threads = Vec::with_capacity(SPAWNERS);
        for _ in 0..SPAWNERS {
            let kernel = Arc::clone(&km);
            let gate = Arc::clone(&race);
            let pids = Arc::clone(&spawned_pids);
            race_threads.push(std::thread::spawn(move || {
                gate.wait();
                let result = kernel.spawn();
                if let Ok(pid) = result {
                    pids.lock().unwrap_or_else(|e| e.into_inner()).push(pid);
                    Ok(pid)
                } else {
                    result
                }
            }));
        }
        let stopper = {
            let kernel = Arc::clone(&km);
            let gate = Arc::clone(&race);
            std::thread::spawn(move || {
                gate.wait();
                kernel.stop_sync();
            })
        };
        race.wait();
        let race_results: Vec<_> = race_threads
            .into_iter()
            .map(|thread| thread.join())
            .collect::<Vec<_>>()
            .into_iter()
            .map(|result| result.expect("spawn/stop race worker panicked"))
            .collect();
        stopper.join().expect("stop worker panicked");
        let race_successes: Vec<i32> = race_results
            .iter()
            .filter_map(|result| result.as_ref().ok().copied())
            .collect();
        assert!(
            race_successes.len() <= 1,
            "one concurrent stop/spawn wave must not admit multiple spawns: {race_results:?}"
        );

        let all_spawned = spawned_pids
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let all_helper_pids = wait_for_helper_pids(&helper_pid_log, all_spawned.len());
        assert_eq!(all_helper_pids.len(), all_spawned.len());
        let mut sorted_helper_pids = all_helper_pids.clone();
        let mut sorted_spawned_pids = all_spawned.clone();
        sorted_helper_pids.sort_unstable();
        sorted_spawned_pids.sort_unstable();
        assert_eq!(sorted_helper_pids, sorted_spawned_pids);
        let consistency_deadline = Instant::now() + Duration::from_secs(2);
        let live_helpers: Vec<i32> = loop {
            let live: Vec<i32> = all_helper_pids
                .iter()
                .copied()
                .filter(|pid| is_test_helper(*pid, &helper_script, &helper_token))
                .collect();
            let tracked = km.state.lock().unwrap_or_else(|e| e.into_inner()).tracked;
            let consistent = match live.as_slice() {
                [] => tracked == 0,
                [pid] => tracked == *pid,
                _ => true,
            };
            if consistent || Instant::now() >= consistency_deadline {
                break live;
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        assert!(
            live_helpers.len() <= 1,
            "at most one helper process may be alive after concurrent lifecycle operations: {live_helpers:?}"
        );
        let tracked = km.state.lock().unwrap_or_else(|e| e.into_inner()).tracked;
        if let Some(pid) = live_helpers.first() {
            assert_eq!(
                tracked, *pid,
                "the sole live helper must be the managed PID"
            );
            let content =
                std::fs::read_to_string(&pid_file).expect("live helper must have a PID file");
            assert_eq!(content.trim().parse::<i32>().unwrap(), *pid);
        } else {
            let diagnostics = km
                .state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .stop_diagnostics
                .clone();
            assert_eq!(
                tracked, 0,
                "stopping the only helper must clear tracked state; diagnostics={diagnostics:?}; helpers={all_helper_pids:?}"
            );
            assert!(
                !pid_file.exists(),
                "a stopped helper must not leave a PID file"
            );
        }

        km.stop_sync();
        assert_eq!(
            km.state.lock().unwrap_or_else(|e| e.into_inner()).tracked,
            0
        );
        assert!(km.last_stop_clean(), "a fully verified stop must be clean");
        assert!(!pid_file.exists(), "final stop must remove the PID file");
        assert!(
            all_helper_pids
                .iter()
                .all(|pid| !is_test_helper(*pid, &helper_script, &helper_token)),
            "final stop must terminate every helper started by the test: {all_helper_pids:?}"
        );
    }

    fn install_discoverable_python(
        dir: &crate::api::test_support::TestDir,
        state: &crate::api::AppState,
    ) -> PathBuf {
        let bin = std::path::Path::new(&state.home_dir).join("venv/bin");
        std::fs::create_dir_all(&bin).unwrap();
        let python = bin.join("python3");
        std::fs::copy("/usr/bin/python3", &python).unwrap();
        let package = dir.0.join("qwenpaw");
        std::fs::create_dir(&package).unwrap();
        std::fs::write(
            package.join("__main__.py"),
            r#"import os, pathlib, time
root = pathlib.Path(os.environ['QWENPAW_TEST_ROOT'])
(root / ('ready-' + str(os.getpid()))).write_text('ready')
time.sleep(3600)
"#,
        )
        .unwrap();
        python
    }

    fn spawn_discoverable_kernel(
        dir: &crate::api::test_support::TestDir,
        python: &Path,
        port: u16,
    ) -> crate::api::test_support::ChildGuard {
        use std::os::unix::process::CommandExt;

        let child = std::process::Command::new(python)
            .args(["-m", "qwenpaw", "app", "--port", &port.to_string()])
            .env("PYTHONPATH", &dir.0)
            .env("QWENPAW_TEST_ROOT", &dir.0)
            .process_group(0)
            .spawn()
            .unwrap();
        let pid = child.id() as i32;
        let deadline = Instant::now() + Duration::from_secs(3);
        while !dir.0.join(format!("ready-{pid}")).exists() {
            assert!(
                Instant::now() < deadline,
                "kernel fixture PID {pid} did not become ready"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        crate::api::test_support::ChildGuard(child)
    }

    #[test]
    fn status_scan_releases_state_lock_and_discards_results_after_spawn() {
        use crate::api::test_support::TestDir;
        use std::{
            os::unix::fs::PermissionsExt,
            sync::{atomic::AtomicUsize, mpsc},
        };

        let dir = TestDir::new("status-scan-does-not-block-state");
        let port = crate::api::test_support::free_port();
        let app = dir.state(port);
        let python = Path::new(&app.home_dir).join("venv/bin/python3");
        std::fs::create_dir_all(python.parent().unwrap()).unwrap();
        std::fs::write(&python, "#!/bin/sh\nexec /bin/sleep 30\n").unwrap();
        std::fs::set_permissions(&python, std::fs::Permissions::from_mode(0o755)).unwrap();

        let (scan_started_tx, scan_started_rx) = mpsc::channel();
        let (resume_scan_tx, resume_scan_rx) = mpsc::channel();
        let scan_count = Arc::new(AtomicUsize::new(0));
        let status_kernel = Arc::clone(&app.kernel);
        let scan_count_in_thread = Arc::clone(&scan_count);
        let status_thread = std::thread::spawn(move || {
            status_kernel.status_now_with_discovery(move |_, _| {
                scan_count_in_thread.fetch_add(1, Ordering::SeqCst);
                scan_started_tx.send(()).unwrap();
                resume_scan_rx.recv().unwrap();
                Ok(Vec::new())
            })
        });
        scan_started_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("status discovery should start");

        assert!(
            app.kernel.state.try_lock().is_ok(),
            "full process discovery must not hold the shared state mutex"
        );
        let spawned_pid = app.kernel.spawn().expect("spawn during status scan");
        resume_scan_tx.send(()).unwrap();
        let status = status_thread.join().expect("status worker should complete");

        assert_eq!(scan_count.load(Ordering::SeqCst), 1);
        assert!(status.running);
        assert_eq!(status.pid, spawned_pid);
        assert_eq!(
            app.kernel.state.lock().unwrap().tracked,
            spawned_pid,
            "an older empty scan must not overwrite the committed spawn identity"
        );
        app.kernel.stop_sync();
    }

    #[test]
    fn empty_status_cache_expires_and_rediscovers_a_new_kernel() {
        let dir = crate::api::test_support::TestDir::new("empty-status-cache-expiry");
        let port = crate::api::test_support::free_port();
        let state = dir.state(port);
        let initial = state.kernel.status_now();
        assert!(!initial.running);
        {
            let cache = state.kernel.state.lock().unwrap();
            assert_eq!(cache.cache_pid, 0);
            assert_eq!(cache.tracked, 0);
            assert!(
                cache.cache_at.is_some(),
                "successful empty discovery is cached"
            );
        }

        let python = install_discoverable_python(&dir, &state);
        let child = spawn_discoverable_kernel(&dir, &python, port);
        assert!(
            !state.kernel.status_now().running,
            "empty result remains cached briefly"
        );
        {
            let mut cache = state.kernel.state.lock().unwrap();
            cache.cache_at = Some(Instant::now() - Duration::from_secs(3));
        }

        let rediscovered = state.kernel.status_now();
        assert!(rediscovered.running);
        assert!(rediscovered.adopted);
        assert_eq!(rediscovered.pid, child.0.id() as i32);
        state.kernel.stop_sync();
        drop(child);
    }

    #[test]
    fn adopted_compatible_kernel_requires_restart_for_native_password_recovery() {
        let dir = crate::api::test_support::TestDir::new("adopted-native-password");
        let port = crate::api::test_support::free_port();
        let state = dir.state(port);
        let python = install_discoverable_python(&dir, &state);
        let child = spawn_discoverable_kernel(&dir, &python, port);
        assert!(state.kernel.status_now().running);
        assert!(!state.kernel.native_proxy_restart_required());

        let app = std::path::Path::new(&state.home_dir)
            .join("venv/lib/python3.11/site-packages/qwenpaw/app");
        std::fs::create_dir_all(&app).unwrap();
        for (name, bytes) in [
            (
                "fnos_entry.py",
                include_bytes!(
                    "../../patches/qwenpaw-2.3.0.post1-base-path/payload/app/fnos_entry.py"
                )
                .as_slice(),
            ),
            (
                "auth.py",
                include_bytes!("../../patches/qwenpaw-2.3.0.post1-base-path/payload/app/auth.py")
                    .as_slice(),
            ),
            (
                "_app.py",
                include_bytes!("../../patches/qwenpaw-2.3.0.post1-base-path/payload/app/_app.py")
                    .as_slice(),
            ),
        ] {
            std::fs::write(app.join(name), bytes).unwrap();
        }
        assert!(state.kernel.native_proxy_restart_required());
        assert!(!state.kernel.supports_native_proxy());
        state.kernel.stop_sync();
        drop(child);
    }

    #[test]
    fn ordinary_stop_terminates_every_instance_from_the_configured_venv() {
        let dir = crate::api::test_support::TestDir::new("stop-all-venv-instances");
        let port = crate::api::test_support::free_port();
        let state = dir.state(port);
        let python = install_discoverable_python(&dir, &state);
        std::fs::write(
            dir.0.join("qwenpaw/__main__.py"),
            r#"import os, pathlib, subprocess, time
worker = subprocess.Popen(['/bin/sleep','30'], start_new_session=True)
root = pathlib.Path(os.environ['QWENPAW_TEST_ROOT'])
(root / ('ready-' + str(os.getpid()))).write_text(str(worker.pid))
time.sleep(30)
"#,
        )
        .unwrap();
        let first = spawn_discoverable_kernel(&dir, &python, port);
        let second = spawn_discoverable_kernel(&dir, &python, port);
        let first_identity = procfs::process_identity(first.0.id() as i32)
            .unwrap()
            .expect("first fixture identity");
        let second_identity = procfs::process_identity(second.0.id() as i32)
            .unwrap()
            .expect("second fixture identity");
        let discovered = procfs::rediscover_all_in_venv(
            port,
            &std::path::Path::new(&state.home_dir)
                .join("venv")
                .to_string_lossy(),
        )
        .unwrap();
        let mut discovered: Vec<_> = discovered.into_iter().map(|id| id.pid).collect();
        discovered.sort_unstable();
        let mut expected = vec![first.0.id() as i32, second.0.id() as i32];
        expected.sort_unstable();
        assert_eq!(discovered, expected);
        let workers = [first_identity, second_identity].map(|parent| {
            let children = procfs::descendants_of_checked(parent).unwrap();
            assert_eq!(children.len(), 1);
            assert_eq!(children[0].session, children[0].pid);
            children[0]
        });
        state.kernel.stop_sync();

        assert!(state.kernel.last_stop_clean());
        for worker in workers {
            let status = procfs::identity_status(worker);
            if status == procfs::IdentityStatus::Alive {
                super::signal_verified(worker, libc::SIGKILL).unwrap();
            }
            assert_eq!(status, procfs::IdentityStatus::Gone);
        }
        assert_eq!(
            procfs::identity_status(first_identity),
            procfs::IdentityStatus::Gone
        );
        assert_eq!(
            procfs::identity_status(second_identity),
            procfs::IdentityStatus::Gone
        );
    }

    #[test]
    fn uninstall_handles_changed_port_and_detached_workers_without_guessing() {
        use crate::api::test_support::{ChildGuard, TestDir};
        use std::os::unix::process::CommandExt;
        let dir = TestDir::new("uninstall-workers");
        let state = dir.state(0);
        let python = install_discoverable_python(&dir, &state);
        let port = crate::api::test_support::free_port();
        state.kernel.set_port(0);
        let kernel = spawn_discoverable_kernel(&dir, &python, port);
        let worker = |managed: bool| {
            let mut cmd = std::process::Command::new(&python);
            cmd.args(["-c", "import time; time.sleep(30)"])
                .process_group(0);
            if managed {
                cmd.env("QWENPAW_WORKING_DIR", &state.kernel.cfg.share_dir)
                    .env("QWENPAW_FNOS_ENTRY_RECORD", state.kernel.entry_record());
            }
            ChildGuard(cmd.spawn().unwrap())
        };
        let owned = worker(true);
        let unknown = worker(false);
        let identity = |child: &ChildGuard| {
            procfs::process_identity(child.0.id() as i32)
                .unwrap()
                .unwrap()
        };
        let targets = [identity(&kernel), identity(&owned)];
        let sentinel = identity(&unknown);
        let result = state.kernel.stop_for_uninstall();
        assert!(result.unwrap_err().contains("无法确认归属"));
        for target in targets {
            assert_eq!(
                procfs::identity_status(target),
                procfs::IdentityStatus::Gone
            );
        }
        assert_eq!(
            procfs::identity_status(sentinel),
            procfs::IdentityStatus::Alive
        );
        drop(unknown);
        state.kernel.stop_for_uninstall().unwrap();
    }

    #[test]
    fn same_port_process_outside_venv_is_neither_adopted_nor_stopped() {
        let dir = crate::api::test_support::TestDir::new("ignore-external-kernel");
        let port = crate::api::test_support::free_port();
        let state = dir.state(port);
        let python = install_discoverable_python(&dir, &state);
        let external = dir.0.join("external-python3");
        std::fs::copy(python, &external).unwrap();
        let foreign = spawn_discoverable_kernel(&dir, &external, port);

        let status = state.kernel.status_now();
        state.kernel.stop_sync();

        assert_eq!(status.pid, 0);
        assert!(!status.adopted);
        assert!(procfs::process_alive(foreign.0.id() as i32));
    }

    #[test]
    fn unverifiable_target_retains_pid_and_marks_stop_unclean() {
        let dir = new_test_dir();
        let pid_file = dir.join("kernel.pid");
        let pid = std::process::id() as i32;
        let mut stale_identity = procfs::process_identity(pid).unwrap().unwrap();
        stale_identity.starttime = stale_identity.starttime.saturating_add(1);
        std::fs::write(&pid_file, format!("{pid}\n")).unwrap();
        let kernel = KernelManager::new(
            KernelConfig {
                venv_dir: dir.join("venv").to_string_lossy().into_owned(),
                pid_file: pid_file.to_string_lossy().into_owned(),
                log_file: dir.join("kernel.log").to_string_lossy().into_owned(),
                share_dir: dir.to_string_lossy().into_owned(),
                etc_dir: dir.to_string_lossy().into_owned(),
                log_level: "info".into(),
            },
            crate::api::test_support::free_port(),
        );
        {
            let mut state = kernel
                .state
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            state.tracked = pid;
            state.tracked_identity = Some(stale_identity);
        }

        kernel.stop_sync();

        assert!(!kernel.last_stop_clean());
        assert_eq!(
            kernel
                .state
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .tracked,
            pid
        );
        assert_eq!(
            std::fs::read_to_string(&pid_file).unwrap(),
            format!("{pid}\n")
        );
        assert!(kernel
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .stop_diagnostics
            .iter()
            .any(|diagnostic| diagnostic.contains("identity changed")));
        assert!(std::fs::read_to_string(dir.join("kernel.log"))
            .unwrap()
            .contains("stop verification failed"));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
