pub(crate) mod base_path_patch;
mod budget;
mod channel;
mod data_backup;
mod io;
mod pip;
mod process;
pub(crate) mod removal;
mod transaction;

pub use channel::*;
pub(crate) use io::{atomic_write_0600, sweep_stale_tmp_files};
use pip::{PipSpawner, RealSpawner};
#[cfg(test)]
use process::version_matches;
pub(crate) use process::wait_for_version_deadline_at;
pub(crate) use process::{
    process_exit_monitor, run_cancellable_probe, run_with_output_limit, run_with_timeout,
    wait_for_version_deadline_monitored,
};
use process::{signal_process_group, ExecutableIdentity, ProcessIdentity};
use std::{
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};
pub use transaction::*;
use transaction::{check_crash_point, pending_transactions};

#[cfg(test)]
use process::wait_for_version;
#[cfg(test)]
pub(crate) use process::{wait_for_version_cancellable, wait_for_version_cancellable_at};
#[cfg(test)]
use std::sync::atomic::{AtomicU64, Ordering};
#[cfg(test)]
use transaction::{copy_tree, write_tx_record};

pub(crate) const INSTALL_HEALTH_TIMEOUT: Duration = crate::kernel::READY_TIMEOUT;

pub fn truncate_utf8(raw: &str, max_bytes: usize) -> String {
    if raw.len() <= max_bytes {
        return raw.to_string();
    }
    let end = raw
        .char_indices()
        .map(|(idx, _)| idx)
        .take_while(|&idx| idx <= max_bytes)
        .last()
        .unwrap_or(0);
    format!("{}…", &raw[..end])
}

#[derive(Clone, Debug)]
pub struct InstallSnapshot {
    pub phase: Phase,
    pub request_id: Option<String>,
    pub expected: Option<String>,
    pub resolved_version: Option<String>,
    pub fetched: u64,
    pub message: String,
    pub error: String,
    pub seq: u64,
    pub running: bool,
    pub starting_secs: Option<u64>,
    pub recovery_required: bool,
    pub recovery_error: Option<String>,
    pub(crate) budget: Option<budget::Budget>,
    pub(crate) peak_tree_rss_kb: u64,
    pub(crate) timings: Vec<(&'static str, u128)>,
}

#[derive(Clone)]
struct Inner {
    phase: Phase,
    request_id: Option<String>,
    expected: Option<String>,
    resolved_version: Option<String>,
    fetched: u64,
    message: String,
    error: String,
    seq: u64,
    running: bool,
    starting_at: Option<std::time::Instant>,
    pid: u32,
    pgid: i32,
    session: i32,
    starttime: u64,
    executable: Option<ExecutableIdentity>,
    cancelled: bool,
    journal: Option<std::path::PathBuf>,
    shutdown: bool,
    worker_active: bool,
    recovery_error: Option<String>,
    budget: Option<budget::Budget>,
    peak_tree_rss_kb: u64,
    timings: Vec<(&'static str, u128)>,
}

type InstallInitializer = dyn Fn(&InstallState, &Path) -> Result<(), String> + Send + Sync;
const SHUTDOWN_RECOVERY_LATCH: &str = "监督者正在关闭";

#[derive(Clone)]
pub struct InstallState {
    preinstall: Option<std::path::PathBuf>,
    request_id: Option<String>,
    was_running: bool,
    platform_start: bool,
    inner: Arc<Mutex<Inner>>,
    settled: Arc<std::sync::Condvar>,
    on_change: Arc<dyn Fn(InstallSnapshot) + Send + Sync>,
    on_success: Arc<dyn Fn() -> Result<i32, String> + Send + Sync>,
    on_stop: Arc<dyn Fn() -> Result<(), String> + Send + Sync>,
    on_restore: Arc<dyn Fn() -> Result<i32, String> + Send + Sync>,
    on_initialize: Arc<InstallInitializer>,
    on_probe: Arc<dyn Fn(i32, bool, bool) + Send + Sync>,
    spawner: Arc<dyn PipSpawner>,
    base_python: Arc<Mutex<Option<std::path::PathBuf>>>,
}

impl InstallState {
    #[cfg(test)]
    pub fn new(
        on_change: Arc<dyn Fn(InstallSnapshot) + Send + Sync>,
        on_success: Arc<dyn Fn() -> Result<i32, String> + Send + Sync>,
    ) -> Self {
        Self::with_spawner(Arc::new(RealSpawner), on_change, on_success)
    }

    #[cfg(test)]
    pub fn with_stop(
        on_change: Arc<dyn Fn(InstallSnapshot) + Send + Sync>,
        on_success: Arc<dyn Fn() -> Result<i32, String> + Send + Sync>,
        on_stop: Arc<dyn Fn() -> Result<(), String> + Send + Sync>,
    ) -> Self {
        Self::with_lifecycle(on_change, on_success, on_stop, Arc::new(|| Ok(0)))
    }

    pub fn with_lifecycle(
        on_change: Arc<dyn Fn(InstallSnapshot) + Send + Sync>,
        on_start: Arc<dyn Fn() -> Result<i32, String> + Send + Sync>,
        on_stop: Arc<dyn Fn() -> Result<(), String> + Send + Sync>,
        on_restore: Arc<dyn Fn() -> Result<i32, String> + Send + Sync>,
    ) -> Self {
        let mut me = Self::with_spawner(Arc::new(RealSpawner), on_change, on_start);
        me.on_stop = on_stop;
        me.on_restore = on_restore;
        me
    }

    fn with_spawner(
        spawner: Arc<dyn PipSpawner>,
        on_change: Arc<dyn Fn(InstallSnapshot) + Send + Sync>,
        on_success: Arc<dyn Fn() -> Result<i32, String> + Send + Sync>,
    ) -> Self {
        Self {
            preinstall: None,
            request_id: None,
            was_running: false,
            platform_start: false,
            inner: Arc::new(Mutex::new(Inner {
                phase: Phase::Idle,
                request_id: None,
                expected: None,
                resolved_version: None,
                fetched: 0,
                message: String::new(),
                error: String::new(),
                seq: 0,
                running: false,
                starting_at: None,
                pid: 0,
                pgid: 0,
                session: 0,
                starttime: 0,
                executable: None,
                cancelled: false,
                journal: None,
                shutdown: false,
                worker_active: false,
                recovery_error: None,
                budget: None,
                peak_tree_rss_kb: 0,
                timings: Vec::new(),
            })),
            settled: Arc::new(std::sync::Condvar::new()),
            on_change,
            on_success,
            on_stop: Arc::new(|| Ok(())),
            on_restore: Arc::new(|| Ok(0)),
            on_initialize: Arc::new(|_, _| Ok(())),
            on_probe: Arc::new(|_, _, _| {}),
            spawner,
            base_python: Arc::new(Mutex::new(None)),
        }
    }

    #[cfg(test)]
    pub(crate) fn set_base_python(&self, python: std::path::PathBuf) {
        *self
            .base_python
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = Some(python);
    }

    fn snapshot_inner(g: &Inner) -> InstallSnapshot {
        InstallSnapshot {
            phase: g.phase.clone(),
            request_id: g.request_id.clone(),
            expected: g.expected.clone(),
            resolved_version: g.resolved_version.clone(),
            fetched: g.fetched,
            message: g.message.clone(),
            error: g.error.clone(),
            seq: g.seq,
            running: g.running,
            starting_secs: g
                .starting_at
                .filter(|_| g.running && g.phase == Phase::Starting)
                .map(|at| at.elapsed().as_secs()),
            recovery_required: g.recovery_error.is_some(),
            recovery_error: g.recovery_error.clone(),
            budget: g.budget,
            peak_tree_rss_kb: g.peak_tree_rss_kb,
            timings: if g.running {
                Vec::new()
            } else {
                g.timings.clone()
            },
        }
    }

    fn timed<T>(&self, stage: &'static str, run: impl FnOnce() -> T) -> T {
        let start = std::time::Instant::now();
        let result = run();
        let ms = start.elapsed().as_millis();
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if g.running {
            g.timings.push((stage, ms));
        }
        result
    }

    pub fn snapshot(&self) -> InstallSnapshot {
        Self::snapshot_inner(&self.inner.lock().unwrap_or_else(|e| e.into_inner()))
    }

    pub fn is_busy(&self) -> bool {
        let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.running || g.worker_active
    }

    fn emit(&self, snap: InstallSnapshot) {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| (self.on_change)(snap)));
    }

    fn set(&self, f: impl FnOnce(&mut Inner)) {
        let snap = {
            let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            f(&mut g);
            Self::snapshot_inner(&g)
        };
        self.emit(snap);
    }

    pub fn block_recovery(&self, reason: String) {
        self.set(|g| g.recovery_error = Some(reason));
    }

    pub fn recovery_error(&self) -> Option<String> {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .recovery_error
            .clone()
    }

    pub fn cancel(&self) {
        let (pid, identity) = {
            let mut state = self.inner.lock().unwrap_or_else(|error| error.into_inner());
            if !state.running && state.pid == 0 {
                return;
            }
            state.cancelled = true;
            if let Some(path) = &state.journal {
                if let Err(error) = transaction::persist_stop(path) {
                    state.recovery_error = Some(format!("无法持久化停止意图: {error}"));
                }
            }
            let identity = (state.pid != 0).then_some(ProcessIdentity {
                pid: state.pid,
                starttime: state.starttime,
                pgid: state.pgid,
                session: state.session,
                executable: state.executable,
            });
            (state.pid, identity)
        };
        if pid != 0 {
            match identity {
                Some(identity) => {
                    if let Err(error) = signal_process_group(identity, libc::SIGTERM) {
                        self.block_recovery(format!("无法安全取消安装进程组: {error}"));
                    }
                }
                None => self.block_recovery("安装进程身份不完整，拒绝发送进程组信号".into()),
            }
        }
    }

    pub fn shutdown(&self, timeout: Duration) -> bool {
        let deadline = std::time::Instant::now() + timeout;
        {
            let mut state = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            state.shutdown = true;
            if state.recovery_error.as_deref() == Some(SHUTDOWN_RECOVERY_LATCH) {
                state.recovery_error = None;
            }
        }
        self.cancel();
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        while g.worker_active || g.pid != 0 || g.pgid != 0 {
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            if remaining.is_zero() {
                return false;
            }
            let (next, _) = self
                .settled
                .wait_timeout(g, remaining)
                .unwrap_or_else(|e| e.into_inner());
            g = next;
        }
        !g.running && g.pid == 0 && g.pgid == 0
    }

    fn cancelled(&self) -> bool {
        let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.cancelled || g.shutdown
    }

    fn check_cancelled(&self) -> Result<(), String> {
        if self.cancelled() {
            Err("安装已被停止".into())
        } else if self.expired() {
            Err("安装超时 (budget_exhausted)，已进入恢复预留时间".into())
        } else {
            Ok(())
        }
    }

    #[cfg(test)]
    fn finish_cancelled(&self) {
        self.set(|g| {
            g.running = false;
            g.pid = 0;
            g.pgid = 0;
            g.session = 0;
            g.starttime = 0;
            g.executable = None;
            g.phase = Phase::Cancelled;
            g.error = "安装已被停止".into();
        });
    }

    #[cfg(test)]
    fn abort_if_cancelled(&self) -> bool {
        if self.cancelled() {
            self.finish_cancelled();
            true
        } else {
            false
        }
    }

    fn stop_kernel(&self) -> Result<(), String> {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| (self.on_stop)()))
            .map_err(|_| "停止内核回调异常".to_owned())?
    }

    fn finish_install(
        &self,
        mut transaction: Option<&mut VenvTransaction>,
        active: &Path,
        outcome: Result<String, String>,
    ) {
        if let Ok(actual) = &outcome {
            let snap = {
                let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                if !g.cancelled && !g.shutdown {
                    g.running = false;
                    g.phase = Phase::Done;
                    g.message = if transaction.is_none() {
                        format!("官方 Console 已核验，内核 v{actual} 下次启动时切换")
                    } else if transaction
                        .as_ref()
                        .is_some_and(|tx| tx.record.desired_running == Some(false))
                    {
                        format!("安装完成 v{actual}，服务保持停止，启动时再验证就绪状态")
                    } else {
                        format!("安装完成 v{actual}，服务已就绪")
                    };
                    Some(Self::snapshot_inner(&g))
                } else {
                    None
                }
            };
            if let Some(snap) = snap {
                self.emit(snap);
                return;
            }
        }
        let mut error = outcome.err().unwrap_or_default();
        let mut restored_service = false;
        let must_stop = transaction.as_ref().is_some_and(|tx| {
            matches!(
                tx.record.phase,
                TxPhase::Activated | TxPhase::HealthChecked | TxPhase::Committed
            )
        });
        let stop = if must_stop {
            self.stop_kernel()
        } else {
            Ok(())
        };
        if let Err(e) = stop {
            self.block_recovery(e.clone());
            error = format!("{error}；{e}");
        } else {
            if self.recovery_error().is_some() {
                error = format!("{error}；进程身份无法确认，已保留现场并阻断自动恢复");
            } else {
                let rollback = match transaction.as_mut() {
                    Some(tx)
                        if !tx.committed_or_rolled_back
                            && tx.record.phase == TxPhase::Committed =>
                    {
                        Err(std::io::Error::other("提交已持久化但清理未完成,须恢复检查"))
                    }
                    Some(tx) if !tx.committed_or_rolled_back => tx.rollback(),
                    _ => Ok(()),
                };
                if let Err(e) = rollback {
                    error = format!("{error}；恢复原内核环境失败: {e}");
                    self.block_recovery(error.clone());
                }
                match pending_transactions(active) {
                    Ok(pending) if !pending.is_empty() => {
                        self.block_recovery(format!("未决事务: {}", pending.join("; ")))
                    }
                    Err(e) => self.block_recovery(format!("无法核查事务残留: {e}")),
                    _ => {}
                }
                let restore_service = transaction.as_ref().is_some_and(|tx| {
                    tx.record.had_active
                        && tx.record.was_running == Some(true)
                        && tx.record.desired_running == Some(true)
                });
                if !self.cancelled() && self.recovery_error().is_none() && restore_service {
                    restored_service = true;
                    let restored = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        (self.on_restore)()
                    }))
                    .unwrap_or_else(|_| Err("恢复内核回调异常".into()));
                    if let Err(e) = restored {
                        error = format!("{error}；原内核服务恢复失败: {e}");
                    }
                }
            }
        }
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if (g.cancelled || g.shutdown) && restored_service {
            drop(g);
            if let Err(e) = self.stop_kernel() {
                self.block_recovery(e);
            }
            g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        }
        g.running = false;
        if g.cancelled || g.shutdown {
            g.phase = Phase::Cancelled;
            g.error = if g.recovery_error.is_some() {
                format!("安装已被停止；{error}")
            } else {
                "安装已被停止".into()
            };
        } else {
            g.phase = Phase::Failed;
            g.error = error;
        }
        let snap = Self::snapshot_inner(&g);
        drop(g);
        self.emit(snap);
    }

    /// 运行 pip 安装(独立进程组 + 专用阻塞线程;终态唯一写入者是安装线程)。
    /// 返回是否成功启动(重复触发返回 false,对齐 dsh 的 busy 语义)。
    ///
    /// `pin_path` 是版本钉;成功(且元数据校验通过)后原子写入实际安装版本。
    pub fn with_initializer(mut self, initializer: Arc<InstallInitializer>) -> Self {
        self.on_initialize = initializer;
        self
    }

    pub(crate) fn with_request_id(mut self, request_id: Option<String>) -> Self {
        self.request_id = request_id;
        self
    }

    pub(crate) fn with_platform_start(mut self, start: bool) -> Self {
        self.platform_start = start;
        self
    }

    pub fn with_probe(
        mut self,
        callback: impl Fn(i32, bool, bool) + Send + Sync + 'static,
    ) -> Self {
        self.on_probe = Arc::new(callback);
        self
    }

    pub fn with_install_context(
        mut self,
        was_running: bool,
        backup: Option<std::path::PathBuf>,
    ) -> Self {
        self.was_running = was_running;
        self.preinstall = backup;
        self
    }

    pub fn try_start(
        &self,
        runtime: crate::runtime::RuntimeAdapter,
        kernel_port: impl Fn() -> u16 + Send + 'static,
        channel: InstallChannel,
        mirror: String,
        pip_log: String,
        pin_path: String,
    ) -> bool {
        let venv_dir = runtime.venv_dir().to_string_lossy().into_owned();
        let pid_file = match process::install_pid_file(Path::new(&pip_log)) {
            Ok(path) => path,
            Err(_) => return false,
        };
        let started = std::time::Instant::now();
        let task_seq = {
            let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if g.running
                || g.worker_active
                || g.shutdown
                || g.recovery_error.is_some()
                || g.pid != 0
                || g.pgid != 0
            {
                return false;
            }
            match pending_transactions(Path::new(&venv_dir)) {
                Ok(pending) if pending.is_empty() => {}
                Ok(pending) => {
                    g.recovery_error = Some(format!("未决事务: {}", pending.join("; ")));
                    return false;
                }
                Err(e) => {
                    g.recovery_error = Some(format!("无法扫描安装事务: {e}"));
                    return false;
                }
            }
            g.seq += 1;
            g.request_id.clone_from(&self.request_id);
            g.expected = Some(match &channel {
                InstallChannel::Latest => "latest".into(),
                InstallChannel::Beta => "beta".into(),
                InstallChannel::Exact(version) => version.clone(),
            });
            g.timings.clear();
            g.budget = None;
            g.peak_tree_rss_kb = 0;
            g.resolved_version = None;
            g.running = true;
            g.worker_active = true;
            g.phase = Phase::Downloading;
            g.fetched = 0;
            g.message = "准备独立安装环境".into();
            g.error = String::new();
            g.pid = 0;
            g.pgid = 0;
            g.session = 0;
            g.starttime = 0;
            g.executable = None;
            g.cancelled = false;
            g.seq
        };
        self.emit(self.snapshot());

        let this = self.clone();
        let on_success = std::sync::Arc::clone(&self.on_success);
        let on_initialize = std::sync::Arc::clone(&self.on_initialize);
        let base_python = self
            .base_python
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone();
        std::thread::spawn(move || {
            let sampler = this.sample_tree();
            let mut pending_transaction = None;
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(
                || -> Result<String, String> {
                    this.check_cancelled()?;
                    let budget = budget::Budget::detect(started, Path::new(&venv_dir), &pid_file)?;
                    this.inner.lock().unwrap_or_else(|e| e.into_inner()).budget = Some(budget);
                    let target = channel.resolve(|| {
                        let url =
                            crate::version_index::index_url(&mirror).map_err(|e| e.to_string())?;
                        crate::version_index::fetch_versions(&url).map_err(|e| e.to_string())
                    })?;
                    this.set(|g| {
                        g.resolved_version = Some(target.clone());
                        g.message = format!("正在核验内核 v{target} 的安装计划");
                    });
                    this.check_cancelled()?;
                    let channel = InstallChannel::Exact(target);
                    let pin = Path::new(&pin_path);
                    let var = pin.parent().ok_or("版本钉缺少父目录")?;
                    let plan = this.timed("verify", || {
                        base_path_patch::InstallPlan::prepare(&channel, var)
                    })?;
                    let entry = crate::entry_login::path(pin);
                    base_path_patch::check_entry(plan.patch.as_ref(), &entry)?;
                    let active = Path::new(&venv_dir);
                    let reuse = match &plan.patch {
                        Some(patch) => patch.reuse_dependencies(active, pin)?,
                        None => false,
                    };
                    let tools = if reuse {
                        runtime.preflight()?
                    } else {
                        runtime.resolve()?
                    };
                    if let Some(patch) = &plan.patch {
                        if reuse
                            && !patch.needs_apply(active)?
                            && patch.console_pending(var, active)
                        {
                            crate::entry_login::check_required(&entry, active)?;
                            this.check_cancelled()?;
                            this.timed("console", || patch.prepare_console(var, active))?;
                            this.check_cancelled()?;
                            return Ok(plan.version.to_owned());
                        }
                    }
                    crate::storage::check_space(active, &pid_file, 1024)?;
                    this.check_cancelled()?;
                    budget::memory_guard()?;
                    let python = tools.install_python(base_python, plan.patch.is_some())?;
                    let (transaction, external_pip) = this
                        .timed(if reuse { "reuse" } else { "venv" }, || {
                            if reuse {
                                return VenvTransaction::prepare_component_update(
                                    active,
                                    task_seq,
                                    plan.version,
                                    pin,
                                    &this,
                                )
                                .map(|tx| (tx, None));
                            }
                            VenvTransaction::prepare_with_python_cancellable(
                                active,
                                task_seq,
                                plan.version,
                                pin,
                                &python,
                                &this,
                                &pid_file,
                            )
                        })
                        .map_err(|e| format!("无法准备独立安装环境: {e}"))?;
                    pending_transaction = Some(transaction);
                    let transaction = pending_transaction.as_mut().unwrap();
                    this.check_cancelled()?;
                    crate::storage::check_space(active, &pid_file, 1024)?;
                    if let Some(patch) = &plan.patch {
                        patch.recheck_inputs()?;
                    }
                    if let Err(error) = this.stop_kernel() {
                        this.block_recovery(error.clone());
                        return Err(error);
                    }
                    this.check_cancelled()?;
                    if let Some(data) = &this.preinstall {
                        this.set(|g| g.message = "正在备份并校验已有数据，尚未开始安装".into());
                        this.timed("backup", || data_backup::create(&this, data, &pid_file))
                            .map_err(|e| format!("安装前备份未完成，已停止安装：{e}"))?;
                        this.check_cancelled()?;
                        crate::storage::install_space(Path::new(&venv_dir), &pid_file)?;
                    }
                    let python = transaction.python();
                    if !reuse {
                        this.run_uv(&python, external_pip, &plan, &mirror, &pip_log)?;
                    }
                    let metadata = runtime.metadata_command_for(&python, &tools);
                    let metadata = this
                        .timed("metadata", || {
                            this.run_cancellable_command(
                                metadata,
                                Duration::from_secs(30),
                                "读取内核版本",
                                &pid_file,
                            )
                        })
                        .map_err(|error| format!("读取内核版本失败: {error}"))?;
                    if !metadata.status.success() {
                        return Err(format!(
                            "读取内核版本失败: {}",
                            String::from_utf8_lossy(&metadata.stderr).trim()
                        ));
                    }
                    let reported = String::from_utf8_lossy(&metadata.stdout);
                    let actual = crate::version::exact_version(reported.trim())
                        .ok_or("安装命令成功但无法读取内核元数据版本,视为失败")?;
                    if actual != plan.version {
                        return Err(format!(
                            "安装版本({actual})与请求版本({})不一致,视为失败",
                            plan.version
                        ));
                    }
                    this.check_cancelled()?;
                    if let Some(patch) = &plan.patch {
                        this.timed("patch", || {
                            if !reuse {
                                patch.check_wheel_console(&transaction.record.staged)?;
                            }
                            patch.apply(&transaction.record.staged)
                        })
                        .map_err(|error| format!("应用 base-path 兼容补丁失败: {error}"))?;
                    }
                    crate::entry_login::check_required(&entry, &transaction.record.staged)?;
                    this.check_cancelled()?;
                    if let Some(patch) = plan.patch {
                        this.timed("console", || {
                            patch.prepare_console(var, &transaction.record.staged)
                        })?;
                        this.check_cancelled()?;
                        patch.recheck_inputs()?;
                    }
                    this.timed("activate", || transaction.activate())
                        .map_err(|e| format!("切换内核运行环境失败: {e}"))?;
                    this.check_cancelled()?;
                    this.timed("initialize", || (on_initialize)(&this, &pid_file))
                        .map_err(|error| format!("QwenPaw 初始化失败: {error}"))?;
                    this.check_cancelled()?;
                    if transaction.record.desired_running == Some(true) {
                        this.set(|g| {
                            g.phase = Phase::Starting;
                            g.starting_at = Some(std::time::Instant::now());
                            g.message = format!("内核包已安装 v{actual}，等待服务就绪");
                        });
                        this.check_cancelled()?;
                        let kernel_pid = this
                            .timed("spawn", on_success.as_ref())
                            .map_err(|e| format!("内核启动失败 (spawn_failed): {e}"))?;
                        check_crash_point(CrashPoint::AfterSpawnBeforeCommit);
                        this.check_cancelled()?;
                        let exited = process::process_exit_monitor(kernel_pid);
                        let health_base_path = crate::runtime::web_base_path(Path::new(&venv_dir));
                        let health_deadline = this.stage_deadline(INSTALL_HEALTH_TIMEOUT);
                        let health = this.timed("health", || {
                            process::wait_for_version_deadline_monitored(
                                kernel_port(),
                                &actual,
                                health_deadline,
                                &|| this.cancelled(),
                                &exited,
                                health_base_path,
                                &|protocol| (this.on_probe)(kernel_pid, protocol, false),
                            )
                        });
                        this.check_cancelled()?;
                        if let Err(error) = health {
                            return Err(match error.kind {
                            process::HealthFailureKind::Exited => format!(
                                "内核包已安装，但内核进程启动后提前退出 (kernel_exited): {error}"
                            ),
                            _ => format!(
                                "内核包已安装，但在 {} 秒启动健康检查期限内未就绪 (health_timeout): {error}",
                                INSTALL_HEALTH_TIMEOUT.as_secs()
                            ),
                        });
                        }
                        (this.on_probe)(kernel_pid, true, true);
                    }
                    this.check_cancelled()?;
                    crate::entry_login::check_required(&entry, active)?;
                    transaction.record.resolved_version = Some(actual.clone());
                    transaction
                        .health_checked()
                        .map_err(|e| format!("安装状态落盘失败 (tx_persist_failed): {e}"))?;
                    this.check_cancelled()?;
                    this.timed("commit", || {
                        transaction.commit(Some(&format!("{actual}\n")))
                    })
                    .map_err(|e| format!("安装提交失败 (commit_failed): {e}"))?;
                    Ok(actual)
                },
            ));
            let outcome = outcome.unwrap_or_else(|panic| {
                let detail = panic
                    .downcast_ref::<&str>()
                    .map(|s| s.to_string())
                    .or_else(|| panic.downcast_ref::<String>().cloned())
                    .unwrap_or_else(|| "unknown panic".to_string());
                Err(format!("安装线程异常终止 (panic): {detail}"))
            });
            this.finish_install(pending_transaction.as_mut(), Path::new(&venv_dir), outcome);
            drop(pending_transaction);
            drop(sampler);
            let mut g = this.inner.lock().unwrap_or_else(|e| e.into_inner());
            g.worker_active = false;
            this.settled.notify_all();
        });
        true
    }
}

#[cfg(test)]
include!("tests.rs");

#[cfg(test)]
mod initializer_regression_tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{Duration, Instant};

    fn fake_install_env() -> std::path::PathBuf {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "qwenpaw-init-rollback-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let bin = dir.join("venv/bin");
        std::fs::create_dir_all(&bin).unwrap();
        let python = bin.join("python3");
        std::fs::write(
            &python,
            r##"#!/bin/bash
if [ "$1" = "-m" ] && [ "$2" = "pip" ]; then cp "$0" "$(dirname "$0")/uv"; exit 0; fi
if [ "$(basename "$0")" = "uv" ] && [ "$1" = "pip" ] && [ "$2" = "install" ]; then printf new > "$(dirname "$0")/../installed"; exit 0; fi
printf '2.0.0\n'
"##,
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&python, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(dir.join("venv/installed"), "old").unwrap();
        super::tests::fake_base_python(&dir);
        dir
    }

    fn wait_for_install_terminal(state: &InstallState) -> InstallSnapshot {
        let deadline = Instant::now() + Duration::from_secs(5);
        while state.snapshot().running && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        state.snapshot()
    }

    #[test]
    fn initialization_runs_after_activation_before_start_and_rolls_back_on_failure() {
        let dir = fake_install_env();
        let active = dir.join("venv");
        let pin = dir.join("pin");
        std::fs::write(&pin, "1.0.0\n").unwrap();
        let starts = Arc::new(AtomicU64::new(0));
        let start_count = Arc::clone(&starts);
        let initializes = Arc::new(AtomicU64::new(0));
        let initialize_count = Arc::clone(&initializes);
        let active_for_init = active.clone();
        let state = InstallState::with_lifecycle(
            Arc::new(|_| {}),
            Arc::new(move || {
                start_count.fetch_add(1, Ordering::SeqCst);
                Ok(1)
            }),
            Arc::new(|| Ok(())),
            Arc::new(|| Ok(0)),
        )
        .with_initializer(Arc::new(move |_, _| {
            initialize_count.fetch_add(1, Ordering::SeqCst);
            assert_eq!(
                std::fs::read_to_string(active_for_init.join("installed")).unwrap(),
                "new",
                "初始化只能在新 venv 激活后执行"
            );
            Err("injected init failure".into())
        }));
        state.set_base_python(dir.join("venv/base-python"));

        assert!(state.try_start(
            crate::runtime::RuntimeAdapter::new(&active, &dir, &dir, "info"),
            crate::api::test_support::free_port,
            InstallChannel::Exact("2.0.0".into()),
            String::new(),
            dir.join("pip.log").to_string_lossy().into_owned(),
            pin.to_string_lossy().into_owned(),
        ));
        let snapshot = wait_for_install_terminal(&state);

        assert_eq!(snapshot.phase, Phase::Failed, "{}", snapshot.error);
        assert!(snapshot.error.contains("injected init failure"));
        assert_eq!(initializes.load(Ordering::SeqCst), 1);
        assert_eq!(starts.load(Ordering::SeqCst), 0);
        assert_eq!(
            std::fs::read_to_string(active.join("installed")).unwrap(),
            "old"
        );
        assert_eq!(std::fs::read_to_string(&pin).unwrap(), "1.0.0\n");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
