//! /proc 基元(同步,无状态)—— 模式照搬 dsh backend(MIT)。
//! 血泪:僵尸判定看 stat 最后一个 ')' 之后的状态字符,不看目录存在;
//! comm 可含空格/括号,必须从最后一个 ')' 之后切字段。

use std::{fs, io};

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ProcessIdentity {
    pub pid: i32,
    pub starttime: u64,
    pub pgrp: i32,
    pub session: i32,
    state: char,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum IdentityStatus {
    Alive,
    Gone,
    Reused,
    Unknown(String),
}

fn parse_process_identity(pid: i32, stat: &str) -> Result<(ProcessIdentity, i32), String> {
    let i = stat
        .rfind(')')
        .ok_or_else(|| format!("invalid /proc/{pid}/stat"))?;
    let fields: Vec<&str> = stat[i + 2..].split_whitespace().collect();
    if fields.len() < 20 {
        return Err(format!("incomplete /proc/{pid}/stat"));
    }
    let state = fields[0]
        .chars()
        .next()
        .ok_or_else(|| format!("missing state in /proc/{pid}/stat"))?;
    let ppid = fields[1]
        .parse()
        .map_err(|_| format!("invalid ppid in /proc/{pid}/stat"))?;
    let pgrp = fields[2]
        .parse()
        .map_err(|_| format!("invalid pgrp in /proc/{pid}/stat"))?;
    let session = fields[3]
        .parse()
        .map_err(|_| format!("invalid session in /proc/{pid}/stat"))?;
    let starttime = fields[19]
        .parse()
        .map_err(|_| format!("invalid starttime in /proc/{pid}/stat"))?;
    Ok((
        ProcessIdentity {
            pid,
            starttime,
            pgrp,
            session,
            state,
        },
        ppid,
    ))
}

pub(crate) fn process_entry<T>(read: io::Result<T>) -> io::Result<Option<T>> {
    match read {
        Ok(value) => Ok(Some(value)),
        // procfs may return ESRCH on read if the task vanished after open.
        Err(error) if matches!(error.raw_os_error(), Some(libc::ENOENT | libc::ESRCH)) => Ok(None),
        Err(error) => Err(error),
    }
}

fn read_stat(pid: i32) -> Result<Option<(ProcessIdentity, i32)>, String> {
    process_entry(fs::read_to_string(format!("/proc/{pid}/stat")))
        .map_err(|error| format!("read /proc/{pid}/stat: {error}"))?
        .map(|stat| parse_process_identity(pid, &stat))
        .transpose()
}

pub fn process_identity(pid: i32) -> Result<Option<ProcessIdentity>, String> {
    Ok(read_stat(pid)?.map(|(identity, _)| identity))
}

pub fn identity_status(identity: ProcessIdentity) -> IdentityStatus {
    match process_identity(identity.pid) {
        Ok(None) => IdentityStatus::Gone,
        Ok(Some(current)) if current.starttime != identity.starttime => IdentityStatus::Reused,
        Ok(Some(current)) if matches!(current.state, 'Z' | 'X') => IdentityStatus::Gone,
        Ok(Some(_)) => IdentityStatus::Alive,
        Err(error) => IdentityStatus::Unknown(error),
    }
}

pub(crate) fn scan_processes() -> Result<Vec<(ProcessIdentity, i32)>, String> {
    let entries = fs::read_dir("/proc").map_err(|error| format!("scan /proc: {error}"))?;
    let mut processes = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| format!("read /proc entry: {error}"))?;
        let Ok(pid) = entry.file_name().to_string_lossy().parse::<i32>() else {
            continue;
        };
        if let Some(entry) = read_stat(pid)? {
            processes.push(entry);
        }
    }
    Ok(processes)
}

pub fn processes_in_group(pgrp: i32, session: i32) -> Result<Vec<ProcessIdentity>, String> {
    if pgrp <= 1 || session <= 1 {
        return Err(format!("invalid process group/session {pgrp}/{session}"));
    }
    Ok(scan_processes()?
        .into_iter()
        .filter_map(|(identity, _)| {
            (identity.pgrp == pgrp
                && identity.session == session
                && !matches!(identity.state, 'Z' | 'X'))
            .then_some(identity)
        })
        .collect())
}

pub fn process_alive(pid: i32) -> bool {
    if pid <= 0 {
        return false;
    }
    match fs::read_to_string(format!("/proc/{pid}/stat")) {
        Ok(s) => {
            let Some(i) = s.rfind(')') else { return false };
            let rest = &s[i + 2..];
            matches!(
                rest.chars().next(),
                Some('R') | Some('S') | Some('D') | Some('T') | Some('t')
            )
        }
        Err(_) => false,
    }
}

/// 全部后代(按 /proc ppid 树广度优先收集;必须在目标存活时调用 ——
/// 死后整棵子树 reparent 到 1,按 ppid 再也找不到)。覆盖 b2 shared_worker
/// 这类双 setsid 自成进程组的直接子进程,以及 worker 再派生的孙进程。
pub fn descendants_of_checked(root: ProcessIdentity) -> Result<Vec<ProcessIdentity>, String> {
    let processes = scan_processes()?;
    if !processes
        .iter()
        .any(|(identity, _)| identity.pid == root.pid && identity.starttime == root.starttime)
    {
        return Err(format!(
            "leader PID {} identity changed during descendant scan",
            root.pid
        ));
    }
    let mut edges: Vec<(ProcessIdentity, i32)> = processes;
    let mut out = Vec::new();
    let mut frontier = vec![root.pid];
    loop {
        let next: Vec<ProcessIdentity> = edges
            .iter()
            .filter(|(_, ppid)| frontier.contains(ppid))
            .map(|(identity, _)| *identity)
            .filter(|identity| {
                !out.iter()
                    .any(|seen: &ProcessIdentity| seen.pid == identity.pid)
            })
            .collect();
        if next.is_empty() {
            break;
        }
        frontier = next.iter().map(|identity| identity.pid).collect();
        out.extend(next);
        edges.retain(|(identity, _)| !out.iter().any(|seen| seen.pid == identity.pid));
    }
    match process_identity(root.pid)? {
        Some(current) if current.starttime == root.starttime => Ok(out),
        _ => Err(format!(
            "leader PID {} identity changed during descendant scan",
            root.pid
        )),
    }
}

pub fn cpu_ticks(id: ProcessIdentity) -> Option<u64> {
    let stat = fs::read_to_string(format!("/proc/{}/stat", id.pid)).ok()?;
    let mut fields = stat.get(stat.rfind(')')? + 2..)?.split_whitespace();
    if matches!(fields.next()?, "Z" | "X") {
        return None;
    }
    let user: u64 = fields.nth(10)?.parse().ok()?;
    let sys: u64 = fields.next()?.parse().ok()?;
    let start: u64 = fields.nth(6)?.parse().ok()?;
    (start == id.starttime).then(|| user.saturating_add(sys))
}

/// 页大小(KB),进程内只探测一次。
///
/// 原先硬编码 4 —— x86_64 上正确,但把"该平台恰好是 4KB"当成了普遍事实。
/// 非 4KB 平台(如 arm64 上的 64KB 页)会让 RSS 显示缩小 16 倍。
fn page_size_kb() -> i64 {
    use std::sync::OnceLock;
    static PAGE_KB: OnceLock<i64> = OnceLock::new();
    *PAGE_KB.get_or_init(|| {
        let v = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
        if v > 0 {
            (v / 1024).max(1)
        } else {
            4
        }
    })
}

pub fn rss_kb(pid: i32) -> i64 {
    let Some(s) = fs::read_to_string(format!("/proc/{pid}/statm")).ok() else {
        return 0;
    };
    let Some(rss_pages) = s.split_whitespace().nth(1) else {
        return 0;
    };
    rss_pages.parse::<i64>().unwrap_or(0) * page_size_kb()
}

#[cfg(test)]
pub fn group_of(pid: i32) -> i32 {
    let Some(s) = fs::read_to_string(format!("/proc/{pid}/stat")).ok() else {
        return 0;
    };
    let Some(i) = s.rfind(')') else { return 0 };
    let fields: Vec<&str> = s[i + 2..].split_whitespace().collect();
    if fields.len() < 4 {
        return 0;
    }
    fields[2].parse().unwrap_or(0) // pgrp
}

/// 进程真实启动时刻(墙钟):stat 的 starttime(分钟级精度够用)。
pub fn started_wall(pid: i32) -> Option<std::time::SystemTime> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let i = stat.rfind(')')?;
    let fields: Vec<&str> = stat[i + 2..].split_whitespace().collect();
    let start_ticks: u64 = fields.get(19)?.parse().ok()?;
    let uptime: f64 = fs::read_to_string("/proc/uptime")
        .ok()?
        .split_whitespace()
        .next()?
        .parse()
        .ok()?;
    let boot =
        std::time::SystemTime::now().checked_sub(std::time::Duration::from_secs_f64(uptime))?;
    Some(boot + std::time::Duration::from_secs_f64(start_ticks as f64 / 100.0))
}

enum Discovery<'a> {
    Running(u16),
    Uninstall {
        markers: &'a [String; 2],
        verify: bool,
    },
}

pub fn rediscover_all_in_venv(port: u16, venv_dir: &str) -> Result<Vec<ProcessIdentity>, String> {
    discover(venv_dir, Discovery::Running(port))
}

// The persisted port can be stale after a crash or a settings rollback.
pub fn uninstall_processes(
    cfg: &crate::kernel::KernelConfig,
    verify: bool,
) -> Result<Vec<ProcessIdentity>, String> {
    let record = crate::entry_login::path(std::path::Path::new(&cfg.pid_file));
    let markers = [
        format!("QWENPAW_WORKING_DIR={}", cfg.share_dir),
        format!("QWENPAW_FNOS_ENTRY_RECORD={}", record.display()),
    ];
    discover(
        &cfg.venv_dir,
        Discovery::Uninstall {
            markers: &markers,
            verify,
        },
    )
}

fn discover(venv_dir: &str, scope: Discovery<'_>) -> Result<Vec<ProcessIdentity>, String> {
    use std::{os::unix::fs::MetadataExt, path::Path};
    let venv = Path::new(venv_dir);
    let home = venv
        .parent()
        .ok_or_else(|| "kernel venv has no parent directory".to_string())?;
    let owner = match fs::symlink_metadata(venv).or_else(|e| {
        if e.kind() == io::ErrorKind::NotFound {
            fs::symlink_metadata(home)
        } else {
            Err(e)
        }
    }) {
        Ok(meta) if meta.is_dir() => Some(meta.uid()),
        Ok(_) => return Err("kernel venv or home is not a real directory".into()),
        // A partial remove may have deleted both. Never infer authority to signal
        // from the caller's UID. Still check for live users of the missing venv.
        Err(e)
            if matches!(scope, Discovery::Uninstall { .. })
                && e.kind() == io::ErrorKind::NotFound =>
        {
            None
        }
        Err(e) => return Err(format!("inspect kernel venv owner: {e}")),
    };
    let mut out = Vec::new();
    let bin = venv.join("bin");
    for entry in fs::read_dir("/proc").map_err(|e| format!("scan /proc: {e}"))? {
        let entry = entry.map_err(|e| format!("read /proc entry: {e}"))?;
        let Ok(pid) = entry.file_name().to_string_lossy().parse::<i32>() else {
            continue;
        };
        if pid <= 1 || pid == std::process::id() as i32 {
            continue;
        }
        let dir = entry.path();
        let inspect = || -> io::Result<Option<ProcessIdentity>> {
            let Some((identity, _)) = read_stat(pid).map_err(io::Error::other)? else {
                return Ok(None);
            };
            if matches!(identity.state, 'Z' | 'X') {
                return Ok(None);
            }
            let uid = fs::metadata(&dir)?.uid();
            if owner.is_some_and(|expected| uid != expected) {
                return Ok(None);
            }
            let bytes = fs::read(dir.join("cmdline"))?;
            let raw = String::from_utf8_lossy(&bytes);
            let argv: Vec<_> = raw.trim_end_matches('\0').split('\0').collect();
            match scope {
                Discovery::Running(port) => {
                    if !is_kernel_argv_in_venv(&argv, Some(port), venv_dir) {
                        return Ok(None);
                    }
                }
                Discovery::Uninstall { markers, verify } => {
                    let program = Path::new(argv[0]);
                    let in_bin = program.parent() == Some(bin.as_path());
                    if is_kernel_argv_in_venv(&argv, None, venv_dir) {
                        let actual = fs::metadata(dir.join("exe"))?;
                        let expected = fs::metadata(program)
                            .map_err(|e| io::Error::other(format!("无法核验内核解释器: {e}")))?;
                        if (actual.dev(), actual.ino()) != (expected.dev(), expected.ino()) {
                            return Err(io::Error::other("内核解释器身份不匹配"));
                        }
                    } else {
                        // Only inspect the package user's processes. A different command
                        // may be a detached worker or a user's own venv session.
                        let inherited = owner.is_some()
                            && match fs::read(dir.join("environ")) {
                                Ok(env) => markers.iter().all(|m| {
                                    env.split(|b| *b == 0).any(|field| field == m.as_bytes())
                                }),
                                Err(e)
                                    if !in_bin && e.kind() == io::ErrorKind::PermissionDenied =>
                                {
                                    false
                                }
                                Err(e) => return Err(e),
                            };
                        if !inherited {
                            if in_bin && verify {
                                return Err(io::Error::other(
                                    "仍有进程使用内核运行环境，无法确认归属，请先结束该任务",
                                ));
                            }
                            return Ok(None);
                        }
                    }
                    if owner.is_none() {
                        return Err(io::Error::other("无法确认运行环境属主"));
                    }
                }
            }
            match identity_status(identity) {
                IdentityStatus::Alive => Ok(Some(identity)),
                IdentityStatus::Gone => Ok(None),
                _ => Err(io::Error::other(
                    "process identity changed during discovery",
                )),
            }
        };
        if let Some(Some(identity)) =
            process_entry(inspect()).map_err(|e| format!("inspect /proc/{pid}: {e}"))?
        {
            out.push(identity);
        }
    }
    Ok(out)
}

fn is_kernel_argv_in_venv(argv: &[&str], port: Option<u16>, venv_dir: &str) -> bool {
    let [program, "-m", "qwenpaw", "app", args @ ..] = argv else {
        return false;
    };
    let program = std::path::Path::new(program);
    let bin = std::path::Path::new(venv_dir).join("bin");
    if program.parent() != Some(bin.as_path())
        || !program
            .file_name()
            .is_some_and(|name| name.to_string_lossy().starts_with("python3"))
    {
        return false;
    }
    let mut ports = args.windows(2).filter(|pair| pair[0] == "--port");
    let Some(actual) = ports.next().and_then(|pair| pair[1].parse::<u16>().ok()) else {
        return false;
    };
    actual != 0 && ports.next().is_none() && port.is_none_or(|p| actual == p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stat_opened_before_child_exit_is_a_vanished_process() {
        use std::process::{Command, Stdio};

        let mut child = Command::new("cat").stdin(Stdio::piped()).spawn().unwrap();
        let pid = child.id() as i32;
        let stat = fs::File::open(format!("/proc/{pid}/stat")).unwrap();
        assert!(child.wait().unwrap().success()); // wait closes the child's stdin first
        let read = io::read_to_string(stat);
        assert_eq!(read.as_ref().unwrap_err().raw_os_error(), Some(libc::ESRCH));
        assert_eq!(process_entry(read).unwrap(), None);
        assert_eq!(process_identity(pid).unwrap(), None);
    }

    #[test]
    fn process_entry_does_not_hide_permission_or_io_errors() {
        for errno in [libc::EACCES, libc::EPERM, libc::EIO] {
            let read = Err::<String, _>(io::Error::from_raw_os_error(errno));
            assert_eq!(process_entry(read).unwrap_err().raw_os_error(), Some(errno));
        }
    }

    #[test]
    fn process_identity_and_group_scans_preserve_starttime_session_and_group() {
        let pid = std::process::id() as i32;
        let identity = process_identity(pid).unwrap().unwrap();
        assert_eq!(identity.pgrp, group_of(pid));
        assert_eq!(identity_status(identity), IdentityStatus::Alive);
        assert!(processes_in_group(identity.pgrp, identity.session)
            .unwrap()
            .iter()
            .any(|member| member.pid == pid && member.starttime == identity.starttime));
        descendants_of_checked(identity).unwrap();

        let mut stale = identity;
        stale.starttime = stale.starttime.saturating_add(1);
        assert_eq!(identity_status(stale), IdentityStatus::Reused);
    }

    #[test]
    fn uninstall_rediscovery_requires_the_configured_venv_interpreter() {
        let valid = [
            "/srv/home/venv/bin/python3.real",
            "-m",
            "qwenpaw",
            "app",
            "--port",
            "18088",
        ];
        assert!(is_kernel_argv_in_venv(
            &valid,
            Some(18088),
            "/srv/home/venv"
        ));
        assert!(!is_kernel_argv_in_venv(
            &valid,
            Some(18088),
            "/srv/other/venv"
        ));
        assert!(!is_kernel_argv_in_venv(
            &valid,
            Some(18089),
            "/srv/home/venv"
        ));
        let external = [
            "/usr/bin/python3",
            "-m",
            "qwenpaw",
            "app",
            "--port",
            "18088",
        ];
        assert!(!is_kernel_argv_in_venv(
            &external,
            Some(18088),
            "/srv/home/venv"
        ));
    }
}
