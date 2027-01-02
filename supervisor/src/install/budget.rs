use super::InstallState;
use crate::{procfs, storage};
use std::{
    fs,
    path::{Component, Path},
    process::Command,
    sync::mpsc,
    time::{Duration, Instant},
};

const MIB: u64 = 1024 * 1024;

#[derive(Clone, Copy, Debug, serde::Serialize)]
pub(crate) struct Budget {
    cpus: u64,
    memory_mib: u64,
    swap_mib: u64,
    disk_mib: u64,
    downloads: u64,
    builds: u64,
    installs: u64,
    rollback_secs: u64,
    #[serde(skip)]
    pub(super) deadline: Instant,
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_default()
}

fn amount(dir: &Path, file: &str) -> Option<u64> {
    read(&dir.join(file)).trim().parse().ok()
}

fn remaining(dir: &Path, limit: &str, used: &str) -> Option<u64> {
    let max = amount(dir, limit)?;
    Some(max.saturating_sub(amount(dir, used).unwrap_or(max)) / MIB)
}

#[derive(Debug)]
struct Resources {
    cpus: u64,
    memory: u64,
    swap: u64,
}

impl Resources {
    fn detect() -> Self {
        let meminfo = read(Path::new("/proc/meminfo"));
        let mib = |key: &str| {
            meminfo
                .lines()
                .find_map(|line| {
                    line.strip_prefix(key)?
                        .split_whitespace()
                        .next()?
                        .parse::<u64>()
                        .ok()
                })
                .unwrap_or(0)
                / 1024
        };
        let mut resources = Self {
            cpus: std::thread::available_parallelism().map_or(1, |n| n.get() as u64),
            memory: mib("MemAvailable:"),
            swap: mib("SwapFree:"),
        };
        resources.restrict(
            &read(Path::new("/proc/self/cgroup")),
            &read(Path::new("/proc/self/mountinfo")),
        );
        resources
    }

    fn restrict(&mut self, groups: &str, mounts: &str) {
        let mut found = false;
        for mount in mounts.lines() {
            let Some((paths, fs)) = mount.split_once(" - ") else {
                continue;
            };
            let mut fields = fs.split_whitespace();
            let v2 = match fields.next() {
                Some("cgroup2") => true,
                Some("cgroup") => false,
                _ => continue,
            };
            let options = fields.nth(1).unwrap_or_default();
            let mut paths = paths.split_whitespace().skip(3);
            let (Some(root), Some(point)) = (paths.next(), paths.next()) else {
                continue;
            };
            let point = Path::new(point);
            for group in groups.lines() {
                let mut parts = group.splitn(3, ':').skip(1);
                let (Some(controllers), Some(path)) = (parts.next(), parts.next()) else {
                    continue;
                };
                if v2 != controllers.is_empty()
                    || (!v2
                        && !controllers.split(',').any(|c| {
                            matches!(c, "cpu" | "memory") && options.split(',').any(|o| o == c)
                        }))
                {
                    continue;
                }
                let path = Path::new(path);
                if !path.is_absolute() || path.components().any(|c| c == Component::ParentDir) {
                    continue;
                }
                let Ok(relative) = path.strip_prefix(root).or_else(|_| path.strip_prefix("/"))
                else {
                    continue;
                };
                let leaf = point.join(relative);
                if !leaf.is_dir() {
                    continue;
                }
                found = true;
                for dir in leaf.ancestors().take_while(|p| p.starts_with(point)) {
                    self.limit(dir, v2);
                }
            }
        }
        if !found {
            self.cpus = 1;
        }
    }

    fn limit(&mut self, dir: &Path, v2: bool) {
        let (quota, period, memory, swap) = if v2 {
            let cpu = read(&dir.join("cpu.max"));
            let mut fields = cpu.split_whitespace().map(|n| n.parse::<u64>().ok());
            (
                fields.next().flatten(),
                fields.next().flatten(),
                remaining(dir, "memory.max", "memory.current"),
                remaining(dir, "memory.swap.max", "memory.swap.current"),
            )
        } else {
            (
                amount(dir, "cpu.cfs_quota_us"),
                amount(dir, "cpu.cfs_period_us"),
                remaining(dir, "memory.limit_in_bytes", "memory.usage_in_bytes"),
                remaining(
                    dir,
                    "memory.memsw.limit_in_bytes",
                    "memory.memsw.usage_in_bytes",
                ),
            )
        };
        if let (Some(quota), Some(period)) = (quota, period) {
            self.cpus = self.cpus.min(quota.checked_div(period).unwrap_or(1).max(1));
        }
        if let Some(mib) = memory {
            self.memory = self.memory.min(mib);
        }
        if let Some(mib) = swap {
            self.swap = self.swap.min(if v2 {
                mib
            } else {
                mib.saturating_sub(self.memory)
            });
            if !v2 {
                self.memory = self.memory.min(mib);
            }
        }
    }

    fn plan(self, start: Instant, disk: u64) -> Budget {
        let low = self.cpus <= 2
            || self.memory < 2048
            || disk < 8192
            || (self.swap < 512 && self.memory < 4096);
        let workers = if low {
            1
        } else {
            self.cpus.min(self.memory / 1024).min(4)
        };
        let cap = |name, limit: u64| {
            std::env::var(name)
                .ok()
                .and_then(|s| s.parse::<u64>().ok())
                .filter(|n| *n > 0)
                .map_or(limit, |n| n.min(limit))
        };
        let rollback_secs = if low { 180 } else { 120 };
        Budget {
            cpus: self.cpus,
            memory_mib: self.memory,
            swap_mib: self.swap,
            disk_mib: disk,
            downloads: cap("UV_CONCURRENT_DOWNLOADS", if low { 1 } else { workers * 2 }),
            builds: cap(
                "UV_CONCURRENT_BUILDS",
                if self.memory >= 6144 {
                    workers.min(2)
                } else {
                    1
                },
            ),
            installs: cap("UV_CONCURRENT_INSTALLS", workers),
            rollback_secs,
            deadline: start
                + (crate::control::INSTALL_TIMEOUT - Duration::from_secs(rollback_secs)),
        }
    }
}

pub(super) fn memory_guard() -> Result<(), String> {
    let r = Resources::detect();
    let floor = if r.swap < 256 { 192 } else { 128 };
    if r.memory < floor {
        return Err(format!(
            "有效内存余量 {} MiB，低于恢复预留 {floor} MiB (memory_low)",
            r.memory
        ));
    }
    Ok(())
}

impl Budget {
    pub(super) fn detect(start: Instant, runtime: &Path, log: &Path) -> Result<Self, String> {
        let available = |p: &Path| {
            storage::available(p.parent().ok_or("缺少安装父目录")?)
                .map_err(|e| format!("无法检查安装磁盘余量: {e}"))
        };
        let disk = available(runtime)?.min(available(log)?);
        if disk < 1024 {
            return Err(format!(
                "安装卷可用空间仅 {disk} MiB，无法预留 1024 MiB 恢复空间"
            ));
        }
        Ok(Resources::detect().plan(start, disk))
    }

    pub(super) fn configure(&self, cmd: &mut Command) {
        cmd.env("UV_CONCURRENT_DOWNLOADS", self.downloads.to_string())
            .env("UV_CONCURRENT_INSTALLS", self.installs.to_string())
            .env("UV_CONCURRENT_BUILDS", self.builds.to_string());
        for (name, max) in [
            ("RAYON_NUM_THREADS", self.installs),
            ("CMAKE_BUILD_PARALLEL_LEVEL", self.builds),
            ("MAX_JOBS", self.builds),
            ("CARGO_BUILD_JOBS", self.builds),
        ] {
            let n = std::env::var(name)
                .ok()
                .and_then(|s| s.parse::<u64>().ok())
                .filter(|n| *n > 0)
                .unwrap_or(max);
            cmd.env(name, n.min(max).to_string());
        }
    }

    pub(super) fn installer_deadline(&self, start: Instant, bootstrap: bool) -> Instant {
        let minutes = match (bootstrap, self.installs == 1) {
            (true, true) => 12,
            (true, false) => 8,
            (false, true) => 54,
            (false, false) => 50,
        };
        (start + Duration::from_secs(minutes * 60)).min(self.deadline - Duration::from_secs(120))
    }
}

impl InstallState {
    pub(super) fn budget(&self) -> Option<Budget> {
        let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.budget.filter(|_| g.running)
    }

    pub(super) fn stage_deadline(&self, timeout: Duration) -> Instant {
        let until = Instant::now() + timeout;
        self.budget().map_or(until, |b| until.min(b.deadline))
    }

    pub(super) fn expired(&self) -> bool {
        self.budget().is_some_and(|b| Instant::now() >= b.deadline)
    }

    pub(super) fn sample_tree(&self) -> Sampler {
        let (stop, rx) = mpsc::channel::<()>();
        let inner = self.inner.clone();
        let worker = std::thread::Builder::new()
            .name("install-rss".into())
            .spawn(move || {
                let Ok(Some(root)) = procfs::process_identity(std::process::id() as i32) else {
                    return;
                };
                loop {
                    if let Ok(children) = procfs::descendants_of_checked(root) {
                        let total = std::iter::once(root)
                            .chain(children)
                            .map(|id| {
                                let kb = procfs::rss_kb(id.pid).max(0) as u64;
                                if procfs::identity_status(id) == procfs::IdentityStatus::Alive {
                                    kb
                                } else {
                                    0
                                }
                            })
                            .sum::<u64>();
                        let mut g = inner.lock().unwrap_or_else(|e| e.into_inner());
                        g.peak_tree_rss_kb = g.peak_tree_rss_kb.max(total);
                    }
                    if !matches!(
                        rx.recv_timeout(Duration::from_millis(250)),
                        Err(mpsc::RecvTimeoutError::Timeout)
                    ) {
                        break;
                    }
                }
            })
            .ok();
        Sampler { stop, worker }
    }
}

pub(super) struct Sampler {
    stop: mpsc::Sender<()>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl Drop for Sampler {
    fn drop(&mut self) {
        let _ = self.stop.send(());
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::test_support::TestDir;

    #[test]
    fn nested_cgroups_respect_ancestor_usage_and_child_quota() {
        let root = TestDir::new("budget-hierarchy");
        let child = root.0.join("worker");
        fs::create_dir(&child).unwrap();
        for (file, value) in [
            ("memory.max", 4096),
            ("memory.current", 3600),
            ("memory.swap.max", 0),
        ] {
            fs::write(root.0.join(file), (value as u64 * MIB).to_string()).unwrap();
        }
        fs::write(child.join("cpu.max"), "150000 100000").unwrap();
        fs::write(child.join("memory.max"), "max").unwrap();
        let mut r = Resources {
            cpus: 8,
            memory: 16000,
            swap: 2048,
        };
        r.restrict(
            "0::/service/worker",
            &format!(
                "1 0 0:9 /service {} rw - cgroup2 cgroup rw",
                root.0.display()
            ),
        );
        let b = r.plan(Instant::now(), 32000);
        assert_eq!(
            (
                b.cpus,
                b.memory_mib,
                b.swap_mib,
                b.installs,
                b.downloads,
                b.builds
            ),
            (1, 496, 0, 1, 1, 1)
        );
    }

    #[test]
    fn v1_and_low_disk_or_swap_preserve_recovery_time() {
        let root = TestDir::new("budget-v1");
        let mut r = Resources {
            cpus: 8,
            memory: 16000,
            swap: 2048,
        };
        for (name, value) in [
            ("memory.limit_in_bytes", 4096),
            ("memory.usage_in_bytes", 1024),
            ("memory.memsw.limit_in_bytes", 4096),
            ("memory.memsw.usage_in_bytes", 1024),
        ] {
            fs::write(root.0.join(name), (value as u64 * MIB).to_string()).unwrap();
        }
        r.restrict(
            "1:memory:/",
            &format!(
                "1 0 0:9 / {} rw - cgroup cgroup rw,memory",
                root.0.display()
            ),
        );
        let now = Instant::now();
        let low = r.plan(now, 32000);
        assert_eq!((low.memory_mib, low.swap_mib, low.installs), (3072, 0, 1));
        let disk = Resources {
            cpus: 8,
            memory: 16000,
            swap: 2048,
        }
        .plan(now, 7000);
        assert_eq!(disk.installs, 1);
        assert!(disk.installer_deadline(now, false) < disk.deadline);
        assert!(disk.deadline + Duration::from_secs(180) <= now + crate::control::INSTALL_TIMEOUT);
    }
}
