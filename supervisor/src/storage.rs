use std::{
    ffi::CString,
    fs::{self, OpenOptions},
    io::{self, Read, Write},
    os::unix::{
        ffi::OsStrExt,
        fs::{FileExt, MetadataExt, OpenOptionsExt},
    },
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const MIB: u64 = 1024 * 1024;

pub(crate) fn available(dir: &Path) -> io::Result<u64> {
    let name = CString::new(dir.as_os_str().as_bytes())?;
    let mut stat = std::mem::MaybeUninit::uninit();
    if unsafe { libc::statvfs(name.as_ptr(), stat.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let stat = unsafe { stat.assume_init() };
    Ok(stat.f_bavail.saturating_mul(stat.f_frsize) / MIB)
}

fn require_free(label: &str, path: &Path, min: u64) -> Result<(), String> {
    let dir = path
        .parent()
        .ok_or_else(|| format!("{label}路径缺少父目录"))?;
    let free = available(dir).map_err(|e| format!("无法检查{label}可用空间: {e}"))?;
    if free < min {
        return Err(format!(
            "{label}卷可用空间仅 {free} MiB，至少需要 {min} MiB。请释放空间后手动重试"
        ));
    }
    Ok(())
}

pub(crate) fn check_space(runtime: &Path, log: &Path, min: u64) -> Result<(), String> {
    require_free("运行环境", runtime, min)?;
    require_free("应用数据", log, min)
}

fn footprint(root: &Path) -> io::Result<u64> {
    let meta = match root.symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(0),
        result => result?,
    };
    if !meta.is_dir() {
        return Err(io::Error::other("运行环境目录异常"));
    }
    let mut pending = vec![root.to_owned()];
    let mut bytes = 0u64;
    let mut count = 0;
    while let Some(dir) = pending.pop() {
        let entries = match fs::read_dir(&dir) {
            Err(e) if e.kind() == io::ErrorKind::NotFound && dir != root => continue,
            result => result?,
        };
        for entry in entries {
            let entry = entry?;
            count += 1;
            if count > 500_000 {
                return Err(io::Error::other("运行环境文件数超过检查上限"));
            }
            let item = match entry.metadata() {
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                result => result?,
            };
            if item.dev() != meta.dev() {
                return Err(io::Error::other("运行环境内存在其他挂载卷"));
            }
            if item.is_dir() {
                pending.push(entry.path());
            }
            bytes = bytes.saturating_add(item.blocks().saturating_mul(512).max(item.len()));
        }
    }
    Ok(bytes.div_ceil(MIB))
}

pub(crate) fn check_installer_caches(var: &Path) -> Result<(), String> {
    const LIMIT_MIB: u64 = 16 * 1024;
    let uid = unsafe { libc::geteuid() };
    let mut total = 0u64;
    for name in ["pip-cache", "uv-cache-v2"] {
        for path in [var.join(name), var.join(format!("{name}-uid-{uid}"))] {
            match path.symlink_metadata() {
                Ok(meta) if !meta.is_dir() || meta.uid() != uid => continue,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(format!("无法检查安装缓存: {e}")),
                Ok(_) => {}
            }
            let size = footprint(&path).map_err(|e| format!("无法估算安装缓存空间: {e}"))?;
            total = total.saturating_add(size);
            if total >= LIMIT_MIB {
                return Err(format!("安装缓存估算已达 {total} MiB，达到 16 GiB 上限。请检查 pip 和 uv 缓存后手动重试"));
            }
        }
    }
    Ok(())
}

pub(crate) fn install_space(runtime: &Path, log: &Path) -> Result<(), String> {
    require_free("应用数据", log, 1024)?;
    check_installer_caches(log.parent().ok_or("安装日志路径缺少父目录")?)?;
    let size = footprint(runtime).map_err(|e| format!("无法估算运行环境空间: {e}"))?;
    require_free("运行环境", runtime, 6144.max(size.saturating_add(1024)))
}

pub(crate) enum Automatic {
    Start,
    Repair,
}
impl Automatic {
    // Only serve writes these separate histories, under the instance/operation locks.
    pub(crate) fn reserve(&self, var: &str) -> Result<(), String> {
        let (file, limit, window, label) = match self {
            Self::Start => ("autostart-attempts.json", 3, 120, "自动启动"),
            Self::Repair => ("repair-attempts.json", 2, 600, "自动修复"),
        };
        let path = Path::new(var).join(file);
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|e| e.to_string())?
            .as_secs();
        let load = || -> io::Result<Vec<u64>> {
            let file = match OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .open(&path)
            {
                Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
                result => result?,
            };
            let meta = file.metadata()?;
            if !meta.is_file()
                || meta.len() > 256
                || meta.nlink() != 1
                || meta.uid() != unsafe { libc::geteuid() }
            {
                return Err(io::Error::other("记录文件异常"));
            }
            Ok(serde_json::from_reader(file.take(257))?)
        };
        let mut history = load().map_err(|e| format!("无法核验{label}记录: {e}"))?;
        if history.len() > limit || history.iter().any(|t| *t > now) {
            return Err(format!("{label}记录或系统时间异常"));
        }
        history.retain(|t| now - *t < window);
        if history.len() >= limit {
            return Err(format!(
                "{window} 秒内已尝试{label} {limit} 次，已暂停。请检查日志与磁盘空间后手动处理"
            ));
        }
        history.push(now);
        crate::install::atomic_write_0600(
            &path.to_string_lossy(),
            &serde_json::to_string(&history).map_err(|e| e.to_string())?,
        )
        .map_err(|e| format!("无法记录{label}: {e}"))
    }
}

// Keep the inode: adopted children still hold O_APPEND descriptors across supervisor exits.
pub(crate) fn trim_log(path: &Path) -> io::Result<()> {
    const LIMIT: u64 = 10 * MIB;
    const KEEP: usize = 128 * 1024;
    match path.symlink_metadata() {
        Ok(meta) if !meta.is_file() || meta.len() <= LIMIT => return Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
        _ => {}
    }
    let mut file = OpenOptions::new()
        .read(true)
        .append(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file()
        || meta.nlink() != 1
        || meta.uid() != unsafe { libc::geteuid() }
        || meta.len() <= LIMIT
    {
        return Ok(());
    }
    let mut tail = vec![0; KEEP];
    file.read_exact_at(&mut tail, meta.len() - KEEP as u64)?;
    if file.metadata()?.len() <= LIMIT {
        return Ok(());
    }
    file.set_len(0)?;
    file.write_all(b"[Supervisor] log exceeded 10 MiB; retained recent output\n")?;
    file.write_all(&tail)
}

pub(crate) fn watch_logs(paths: [String; 2]) -> io::Result<()> {
    let mut reported = [false; 2];
    let mut sweep = move || {
        for (path, warned) in paths.iter().zip(&mut reported) {
            match trim_log(Path::new(path)) {
                Err(error) if !*warned => {
                    *warned = true;
                    eprintln!("[Supervisor] log trim failed: {path}: {error}");
                }
                Ok(()) => *warned = false,
                _ => {}
            }
        }
    };
    sweep();
    std::thread::Builder::new()
        .name("log-guard".into())
        .spawn(move || loop {
            std::thread::sleep(Duration::from_millis(500));
            sweep();
        })?;
    Ok(())
}
