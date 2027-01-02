use super::{truncate_utf8, uv_args, uv_bootstrap_args, InstallState, Phase};
use std::{
    io::{self, Read, Write},
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};

pub(super) trait PipSpawner: Send + Sync {
    fn spawn(&self, cmd: &mut Command) -> std::io::Result<Child>;
}

pub(super) struct RealSpawner;

impl PipSpawner for RealSpawner {
    fn spawn(&self, cmd: &mut Command) -> std::io::Result<Child> {
        cmd.spawn()
    }
}

const LOG_LINE_CAP: usize = 4096;
const LOG_TOTAL_CAP: u64 = 1024 * 1024;
const NO_OUTPUT_TIMEOUT: Duration = Duration::from_secs(15 * 60);

fn installer_exit_fd(child: &Child) -> Option<OwnedFd> {
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, child.id(), 0) as i32 };
    (fd >= 0).then(|| unsafe { OwnedFd::from_raw_fd(fd) })
}

fn wait_for_installer(fd: Option<&OwnedFd>, interval: Duration) {
    let started = Instant::now();
    if let Some(fd) = fd {
        let mut event = libc::pollfd {
            fd: fd.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        let ready = unsafe { libc::poll(&mut event, 1, interval.as_millis() as i32) };
        if ready == 0 || (ready > 0 && event.revents & (libc::POLLIN | libc::POLLHUP) != 0) {
            return;
        }
    }
    std::thread::sleep(interval.saturating_sub(started.elapsed()));
}

fn uv_install_args(version: &str, requirements: Option<&Path>) -> Vec<String> {
    let mut args = uv_args(version);
    if let Some(path) = requirements {
        args.pop();
        args.extend([
            "--require-hashes".into(),
            "--no-build-isolation".into(),
            "--requirement".into(),
            path.to_string_lossy().into_owned(),
        ]);
    }
    args
}

fn installer_cache_dir(path: &Path, uid: libc::uid_t) -> io::Result<PathBuf> {
    if !cache_requires_isolation(path, uid) {
        return Ok(path.to_path_buf());
    }
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::other("安装缓存路径缺少目录名"))?;
    let fallback = path.with_file_name(format!("{}-uid-{uid}", name.to_string_lossy()));
    if cache_requires_isolation(&fallback, uid) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("安装缓存包含其他用户或链接条目: {}", fallback.display()),
        ));
    }
    Ok(fallback)
}

fn cache_requires_isolation(path: &Path, uid: libc::uid_t) -> bool {
    use std::os::unix::fs::MetadataExt;

    let mut pending = vec![path.to_path_buf()];
    let mut visited = 0usize;
    while let Some(current) = pending.pop() {
        let metadata = match std::fs::symlink_metadata(&current) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(_) => return true,
        };
        if (current == path && metadata.file_type().is_symlink()) || metadata.uid() != uid {
            return true;
        }
        if metadata.is_dir() {
            let entries = match std::fs::read_dir(&current) {
                Ok(entries) => entries,
                Err(_) => return true,
            };
            for entry in entries {
                match entry {
                    Ok(entry) => pending.push(entry.path()),
                    Err(_) => return true,
                }
            }
        }
        visited += 1;
        if visited > 200_000 {
            return true;
        }
    }
    false
}

#[derive(Clone, Copy)]
enum InstallerTool<'a> {
    PipBootstrap(Option<&'a Path>),
    Uv,
}

fn append_line(log: &mut Option<std::fs::File>, total: &Arc<Mutex<u64>>, raw: &str) {
    if let Some(f) = log.as_mut() {
        let mut t = total.lock().unwrap_or_else(|e| e.into_inner());
        if *t >= LOG_TOTAL_CAP {
            return;
        }
        let owned = truncate_utf8(raw, LOG_LINE_CAP);
        if f.write_all(owned.as_bytes()).is_ok() && f.write_all(b"\n").is_ok() {
            *t += owned.len() as u64 + 1;
        }
    }
}

fn touch_activity(last: &AtomicU64, start: &Instant) {
    last.store(start.elapsed().as_millis() as u64, Ordering::Relaxed);
}

fn set_nonblocking<R: AsRawFd>(reader: &R) -> io::Result<()> {
    let fd = reader.as_raw_fd();
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 {
        return Err(io::Error::last_os_error());
    }
    if unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn read_pipe_lines<R, F>(mut reader: R, stop: &AtomicBool, mut on_line: F)
where
    R: Read + AsRawFd,
    F: FnMut(&[u8]),
{
    if set_nonblocking(&reader).is_err() {
        return;
    }
    let mut pending = Vec::new();
    let mut discarding = false;
    let mut chunk = [0u8; 8192];
    loop {
        match reader.read(&mut chunk) {
            Ok(0) => break,
            Ok(size) => {
                for part in chunk[..size].split_inclusive(|byte| *byte == b'\n') {
                    let complete = part.ends_with(b"\n");
                    if discarding {
                        if complete {
                            on_line(&pending);
                            pending.clear();
                            discarding = false;
                        }
                        continue;
                    }
                    let remaining = LOG_LINE_CAP.saturating_sub(pending.len());
                    let take = remaining.min(part.len());
                    pending.extend_from_slice(&part[..take]);
                    if part.len() > take && !complete {
                        discarding = true;
                    }
                    if complete {
                        on_line(&pending[..pending.len() - 1]);
                        pending.clear();
                    }
                }
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                if stop.load(Ordering::Acquire) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => break,
        }
    }
    if !pending.is_empty() {
        on_line(&pending);
    }
}

impl InstallState {
    pub(super) fn run_uv(
        &self,
        python: &Path,
        external_pip: Option<&Path>,
        plan: &super::base_path_patch::InstallPlan<'_>,
        mirror: &str,
        pip_log: &str,
    ) -> Result<(), String> {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        let scratch = python
            .parent()
            .and_then(Path::parent)
            .ok_or("安装环境路径异常")?
            .join(".installer-tmp");
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&scratch)
            .and_then(|()| {
                std::fs::set_permissions(&scratch, std::fs::Permissions::from_mode(0o700))
            })
            .map_err(|e| format!("创建私有安装临时目录失败: {e}"))?;
        let result = [InstallerTool::PipBootstrap(external_pip), InstallerTool::Uv]
            .into_iter()
            .try_for_each(|tool| {
                let stage = match tool {
                    InstallerTool::PipBootstrap(_) => "pip",
                    InstallerTool::Uv => "uv",
                };
                self.timed(stage, || {
                    self.run_installer(python, plan, mirror, pip_log, tool, &scratch)
                })
            });
        let cleanup =
            std::fs::remove_dir_all(&scratch).map_err(|e| format!("清理安装临时目录失败: {e}"));
        result.and(cleanup)
    }

    fn run_installer(
        &self,
        python: &Path,
        plan: &super::base_path_patch::InstallPlan<'_>,
        mirror: &str,
        pip_log: &str,
        tool: InstallerTool<'_>,
        scratch: &Path,
    ) -> Result<(), String> {
        let append_log = matches!(tool, InstallerTool::Uv);
        use super::process::{install_pid_file, terminate_process_group};
        use std::os::unix::process::CommandExt;
        let check_space = || crate::storage::check_space(python, Path::new(pip_log), 512);
        check_space()?;
        super::budget::memory_guard()?;
        let var = Path::new(pip_log)
            .parent()
            .ok_or("安装日志路径缺少父目录")?;
        let cache_dir = var.join(match tool {
            InstallerTool::PipBootstrap(_) => "pip-cache",
            // Older installs patched hardlinked cache entries in place.
            InstallerTool::Uv => "uv-cache-v2",
        });
        let cache_dir = installer_cache_dir(&cache_dir, unsafe { libc::geteuid() })
            .map_err(|error| format!("选择安装缓存目录失败: {error}"))?;
        std::fs::create_dir_all(&cache_dir)
            .map_err(|error| format!("创建安装缓存目录失败: {error}"))?;
        if let Some(patch) = &plan.patch {
            patch.recheck_inputs()?;
        }
        let mut cmd = match tool {
            InstallerTool::PipBootstrap(external) => {
                let requirements = plan.bootstrap_lock()?;
                let mut cmd = crate::child_process::runtime(external.unwrap_or(python));
                if external.is_some() {
                    cmd.args(["-IB", "-m", "pip", "--python"])
                        .arg(python)
                        .env("PIP_REQUIRE_VIRTUALENV", "1")
                        .args(uv_bootstrap_args(&requirements))
                        .arg("--no-compile");
                } else {
                    cmd.args(["-m", "pip"])
                        .args(uv_bootstrap_args(&requirements));
                }
                if !mirror.is_empty() {
                    cmd.env("PIP_INDEX_URL", mirror);
                }
                cmd
            }
            InstallerTool::Uv => {
                let uv = python
                    .parent()
                    .ok_or_else(|| "venv Python 路径缺少 bin 目录".to_string())?
                    .join("uv");
                let requirements = plan.requirements_lock()?;
                let mut cmd = crate::child_process::runtime(&uv);
                cmd.args(uv_install_args(plan.version, requirements.as_deref()))
                    .arg("--python")
                    .arg(python)
                    // Patch files must never share an inode with the installer cache.
                    .env("UV_LINK_MODE", "copy")
                    .env("UV_DEFAULT_INDEX", mirror);
                cmd
            }
        };
        let budget = match self.budget() {
            Some(budget) => budget,
            None => super::budget::Budget::detect(Instant::now(), python, Path::new(pip_log))?,
        };
        budget.configure(&mut cmd);
        let deadline = budget.installer_deadline(Instant::now(), !append_log);
        if Instant::now() >= deadline {
            return Err("安装超时 (budget_exhausted)，已预留启动和恢复时间".into());
        }
        cmd.env("TMPDIR", scratch);
        cmd.env(
            match tool {
                InstallerTool::PipBootstrap(_) => "PIP_CACHE_DIR",
                InstallerTool::Uv => "UV_CACHE_DIR",
            },
            cache_dir,
        );
        cmd.stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0);
        let log = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .append(append_log)
            .truncate(!append_log)
            .open(pip_log)
            .map_err(|error| {
                format!("无法创建安装日志 {}: {error}", Path::new(pip_log).display())
            })?;
        let total = Arc::new(Mutex::new(0u64));
        let pid_file = install_pid_file(Path::new(pip_log)).map_err(|error| error.to_string())?;
        self.check_cancelled()?;
        let mut child = self.spawner.spawn(&mut cmd).map_err(|e| e.to_string())?;
        let pid = child.id();
        let pgid = pid as i32;
        let registered_cancel = match self.register_process(pid, pgid, &pid_file) {
            Ok(cancelled) => cancelled,
            Err(error) => {
                let cleanup = terminate_process_group(&mut child, self.registered_identity(pid));
                let recovery_reason = match &cleanup {
                    Ok(()) => format!("无法核实 pip 子进程身份: {error}"),
                    Err(cleanup_error) => {
                        format!("登记 pip 进程失败: {error}; 回收失败: {cleanup_error}")
                    }
                };
                self.block_recovery(recovery_reason);
                return Err(match cleanup {
                    Ok(()) => error.to_string(),
                    Err(cleanup_error) => {
                        format!("登记 pip 进程失败: {error}; 回收失败: {cleanup_error}")
                    }
                });
            }
        };
        if registered_cancel {
            if let Err(error) = terminate_process_group(&mut child, self.registered_identity(pid)) {
                self.block_recovery(format!("回收已取消的 pip 进程失败: {error}"));
                return Err(format!("安装已被停止；进程回收失败: {error}"));
            }
            self.clear_process(pid, &pid_file).map_err(|error| {
                self.block_recovery(format!("清理已取消 pip 进程登记失败: {error}"));
                error.to_string()
            })?;
            return Err("安装已被停止".into());
        }
        let started = Arc::new(Instant::now());
        let last_activity = Arc::new(AtomicU64::new(0));
        let reader_stop = Arc::new(AtomicBool::new(false));
        let mut readers = Vec::new();
        if let Some(err) = child.stderr.take() {
            let stop = Arc::clone(&reader_stop);
            let mut log = log.try_clone().ok();
            let total = Arc::clone(&total);
            let activity = Arc::clone(&last_activity);
            let start = Arc::clone(&started);
            readers.push(std::thread::spawn(move || {
                read_pipe_lines(err, &stop, |bytes| {
                    touch_activity(&activity, &start);
                    append_line(
                        &mut log,
                        &total,
                        String::from_utf8_lossy(bytes).trim_end_matches(['\r']),
                    );
                });
            }));
        }
        if let Some(out) = child.stdout.take() {
            let stop = Arc::clone(&reader_stop);
            let this = self.clone();
            let mut log = log.try_clone().ok();
            let total = Arc::clone(&total);
            let activity = Arc::clone(&last_activity);
            let start = Arc::clone(&started);
            readers.push(std::thread::spawn(move || {
                read_pipe_lines(out, &stop, |bytes| {
                    touch_activity(&activity, &start);
                    let owned = String::from_utf8_lossy(bytes);
                    let line = owned.trim_end();
                    append_line(&mut log, &total, line);
                    if let Some(package) = line.strip_prefix("Collecting ") {
                        let package = package.split(' ').next().unwrap_or("");
                        this.set(|g| {
                            g.fetched += 1;
                            g.message = format!("获取 {package}");
                        });
                    } else if line.starts_with("Downloading ") {
                        this.set(|g| g.message = "下载中".into());
                    } else if line.starts_with("Successfully installed ") {
                        this.set(|g| {
                            g.phase = Phase::Installing;
                            g.message = "安装依赖包".into();
                        });
                    }
                });
            }));
        }
        let mut exit_ok = false;
        let mut wait_err = None;
        let mut timeout_reason = String::new();
        let mut cache_checked = Instant::now();
        let exit_fd = installer_exit_fd(&child);
        loop {
            match child.try_wait() {
                Ok(Some(status)) => {
                    exit_ok = status.success();
                    break;
                }
                Ok(None) => {}
                Err(e) => {
                    wait_err = Some(e.to_string());
                    break;
                }
            }
            if self.cancelled() {
                break;
            }
            if let Err(error) = check_space().and_then(|_| super::budget::memory_guard()) {
                timeout_reason = error;
                break;
            }
            if cache_checked.elapsed() >= Duration::from_secs(30) {
                if let Err(error) = crate::storage::check_installer_caches(var) {
                    timeout_reason = error;
                    break;
                }
                cache_checked = Instant::now();
            }
            let elapsed = started.elapsed();
            let idle_ms =
                (elapsed.as_millis() as u64).saturating_sub(last_activity.load(Ordering::Relaxed));
            if idle_ms > NO_OUTPUT_TIMEOUT.as_millis() as u64 {
                timeout_reason = format!(
                    "安装超时: 无输出超过 {} 分钟,已终止(下载源可能失联,请换源重试)",
                    NO_OUTPUT_TIMEOUT.as_secs() / 60
                );
                break;
            }
            if Instant::now() >= deadline {
                timeout_reason = format!(
                    "安装超时 (budget_exhausted): {} 已达到阶段截止时间",
                    if append_log { "uv" } else { "pip" }
                );
                break;
            }
            wait_for_installer(
                exit_fd.as_ref(),
                deadline
                    .saturating_duration_since(Instant::now())
                    .min(Duration::from_millis(500)),
            );
        }
        let cleanup = terminate_process_group(&mut child, self.registered_identity(pid));
        reader_stop.store(true, Ordering::Release);
        for reader in readers {
            let _ = reader.join();
        }
        if let Err(error) = cleanup {
            self.block_recovery(format!("pip 进程组回收失败: {error}"));
            return Err(format!("pip 进程组回收失败: {error}"));
        }
        self.clear_process(pid, &pid_file).map_err(|error| {
            self.block_recovery(format!("清理 pip 进程登记失败: {error}"));
            format!("清理 pip 进程登记失败: {error}")
        })?;
        self.check_cancelled()?;
        if !timeout_reason.is_empty() {
            return Err(timeout_reason);
        }
        if let Some(e) = wait_err {
            return Err(format!("pip 进程等待异常: {e}"));
        }
        if !exit_ok {
            let mut reason = "pip 安装失败,详见日志".to_string();
            if let Ok(content) = std::fs::read_to_string(pip_log) {
                if let Some(line) = content.lines().rev().find(|line| !line.trim().is_empty()) {
                    reason = format!("pip 安装失败: {}", line.trim());
                }
            }
            return Err(reason);
        }
        crate::storage::check_installer_caches(var)
    }
}

#[cfg(test)]
mod reader_tests {
    use super::*;
    use std::{fs::File, sync::mpsc};

    #[test]
    fn reader_stops_while_a_writer_keeps_the_pipe_open() {
        let mut fds = [0; 2];
        assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
        let reader = unsafe { File::from_raw_fd(fds[0]) };
        let mut writer = unsafe { File::from_raw_fd(fds[1]) };
        let stop = Arc::new(AtomicBool::new(false));
        let reader_stop = Arc::clone(&stop);
        let (line_tx, line_rx) = mpsc::channel();
        let reader_thread = std::thread::spawn(move || {
            read_pipe_lines(reader, &reader_stop, |line| {
                let _ = line_tx.send(String::from_utf8_lossy(line).into_owned());
            });
        });

        writer.write_all(b"pip output\n").unwrap();
        assert_eq!(
            line_rx.recv_timeout(Duration::from_secs(1)).unwrap(),
            "pip output"
        );
        let stopped_at = Instant::now();
        stop.store(true, Ordering::Release);
        reader_thread.join().unwrap();
        assert!(stopped_at.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn reader_drains_output_already_queued_when_stop_is_requested() {
        let mut fds = [0; 2];
        assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
        let reader = unsafe { File::from_raw_fd(fds[0]) };
        let mut writer = unsafe { File::from_raw_fd(fds[1]) };
        writer.write_all(b"queued pip output\n").unwrap();
        let stop = AtomicBool::new(true);
        let mut lines = Vec::new();

        read_pipe_lines(reader, &stop, |line| {
            lines.push(String::from_utf8_lossy(line).into_owned());
        });

        assert_eq!(lines, ["queued pip output"]);
    }

    #[test]
    fn reader_bounds_unterminated_output_without_losing_the_next_line() {
        let mut fds = [0; 2];
        assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
        let reader = unsafe { File::from_raw_fd(fds[0]) };
        let mut writer = unsafe { File::from_raw_fd(fds[1]) };
        writer.write_all(&vec![b'x'; LOG_LINE_CAP * 2]).unwrap();
        writer.write_all(b"\nnext line\n").unwrap();
        drop(writer);
        let stop = AtomicBool::new(true);
        let mut lines = Vec::new();
        read_pipe_lines(reader, &stop, |line| lines.push(line.to_vec()));
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].len(), LOG_LINE_CAP);
        assert_eq!(lines[1], b"next line");
    }

    #[test]
    fn mixed_uid_or_linked_cache_uses_a_per_uid_fallback() {
        let dir = std::env::temp_dir().join(format!("qwenpaw-cache-owner-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cache = dir.join("uv-cache");
        std::fs::create_dir_all(&cache).unwrap();
        std::fs::write(cache.join("entry"), b"cache").unwrap();
        let uid = unsafe { libc::geteuid() };

        assert_eq!(installer_cache_dir(&cache, uid).unwrap(), cache);
        std::os::unix::fs::symlink(cache.join("entry"), cache.join("owned-link")).unwrap();
        assert_eq!(
            installer_cache_dir(&cache, uid).unwrap(),
            cache,
            "uv 在当前用户缓存内创建的链接不得触发隔离"
        );
        let fallback = installer_cache_dir(&cache, uid + 1).unwrap();
        assert_eq!(fallback, dir.join(format!("uv-cache-uid-{}", uid + 1)));

        std::os::unix::fs::symlink(&cache, dir.join("linked-cache")).unwrap();
        assert_eq!(
            installer_cache_dir(&dir.join("linked-cache"), uid).unwrap(),
            dir.join(format!("linked-cache-uid-{uid}"))
        );
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[cfg(test)]
mod lock_tests {
    use super::*;

    #[test]
    fn hash_locked_uv_install_uses_only_the_validated_requirements_file() {
        let lock = Path::new("/app/patches/requirements.lock");
        assert_eq!(
            uv_install_args("2.3.0.post1", Some(lock)),
            vec![
                "pip",
                "install",
                "--upgrade",
                "--require-hashes",
                "--no-build-isolation",
                "--requirement",
                "/app/patches/requirements.lock",
            ]
        );
        assert_eq!(
            uv_install_args("2.4.0b2", None),
            vec!["pip", "install", "--upgrade", "qwenpaw==2.4.0b2"]
        );
    }
}
