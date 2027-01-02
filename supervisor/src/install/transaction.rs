#[cfg(test)]
use super::run_with_timeout;
use super::{atomic_write_0600, io::relocate_console_script_shebangs, InstallState};
use std::{io::Write, path::Path};

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TxPhase {
    /// 暂存环境已就绪,活动环境未动
    Prepared,
    /// 旧环境已改名为 backup,新环境尚未就位(活动路径此刻可能不存在)
    BackedUp,
    /// 新环境已激活到活动路径
    Activated,
    /// 新环境通过健康检查,版本钉尚未改写
    HealthChecked,
    /// 提交决定已持久化,版本钉与备份清理由提交或启动恢复完成
    Committed,
    /// 已回滚
    RolledBack,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct VenvTxRecord {
    pub schema_version: u32,
    pub tx_id: String,
    pub phase: TxPhase,
    pub active: std::path::PathBuf,
    pub staged: std::path::PathBuf,
    pub backup: std::path::PathBuf,
    #[serde(rename = "had_environment", alias = "had_active")]
    pub had_active: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub was_running: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desired_running: Option<bool>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub platform_start: bool,
    pub target_version: String,
    pub pin_path: std::path::PathBuf,
    /// 健康检查通过时快照的旧版本钉原文。回滚时据此把钉写回,
    /// 消除“新钉已写、环境已回滚”的不一致窗口。
    #[serde(default)]
    pub previous_pin: Option<String>,
    /// 旧事务的浮动渠道可缺少 target_version，恢复时优先使用实装版本。
    #[serde(default)]
    pub resolved_version: Option<String>,
}

impl VenvTxRecord {
    pub(super) fn valid_schema(&self) -> bool {
        match (self.schema_version, self.was_running, self.desired_running) {
            (1, None, None) => !self.platform_start,
            (2, Some(was_running), Some(desired_running)) => {
                (!was_running || self.had_active)
                    && (!self.platform_start || (self.had_active && !was_running))
                    && (!desired_running || !self.had_active || was_running || self.platform_start)
                    && crate::version::exact_version(&self.target_version).as_ref()
                        == Some(&self.target_version)
                    && self
                        .resolved_version
                        .as_ref()
                        .is_none_or(|v| v == &self.target_version)
            }
            _ => false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// 故障注入中断点(仅用于测试与故障演练,不参与生产逻辑)
#[allow(clippy::enum_variant_names)]
pub enum CrashPoint {
    AfterPrepare,
    AfterActiveRenamedToBackup,
    AfterStagedActivated,
    AfterHealthChecked,
    AfterPinWritten,
    AfterCommit,
    /// 新内核已拉起，监督者还没有发起健康探测。
    AfterSpawnBeforeCommit,
}

#[cfg(any(test, feature = "test-hooks"))]
pub(super) fn check_crash_point(point: CrashPoint) {
    let env_name = match point {
        CrashPoint::AfterPrepare => "after_prepare",
        CrashPoint::AfterActiveRenamedToBackup => "after_rename_backup",
        CrashPoint::AfterStagedActivated => "after_activate",
        CrashPoint::AfterHealthChecked => "after_health_checked",
        CrashPoint::AfterPinWritten => "after_pin_written",
        CrashPoint::AfterCommit => "after_commit",
        CrashPoint::AfterSpawnBeforeCommit => "after_spawn_before_commit",
    };
    // 故障注入只编译进 cfg(test) 或独立 test-hooks 构建。
    // 普通 Release 不包含环境变量分支，FPK 审计同时检查对应二进制标记。
    let crash_env_allowed = cfg!(debug_assertions)
        || std::env::var("QWENPAW_ENABLE_CRASH_POINT")
            .map(|v| v == "1")
            .unwrap_or(false);
    let matches_env = crash_env_allowed
        && std::env::var("QWENPAW_CRASH_POINT")
            .map(|v| v.eq_ignore_ascii_case(env_name))
            .unwrap_or(false);

    if matches_env {
        #[cfg(unix)]
        unsafe {
            libc::kill(libc::getpid(), libc::SIGKILL);
        }
        #[cfg(not(unix))]
        std::process::exit(137);
    }
}

#[cfg(not(any(test, feature = "test-hooks")))]
pub(super) fn check_crash_point(_point: CrashPoint) {}

pub fn sync_dir(dir: &Path) -> std::io::Result<()> {
    std::fs::File::open(dir)?.sync_all()
}

/// 由记录反推它所属的事务文件路径。
/// tx_id 即文件名的 pid.seq 部分,保证恢复阶段不必额外保存路径字段。
pub(super) fn record_tx_path(record: &VenvTxRecord, parent: &Path) -> std::path::PathBuf {
    parent.join(format!(".venv.transaction.{}.json", record.tx_id))
}

#[cfg(test)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum TxRecordFailurePoint {
    BeforeRename,
    DirectorySyncAfterRename,
    ConfirmationRead,
}

#[cfg(test)]
static TX_RECORD_FAILURES: std::sync::Mutex<Vec<(std::path::PathBuf, TxRecordFailurePoint)>> =
    std::sync::Mutex::new(Vec::new());

#[cfg(test)]
pub(super) fn inject_tx_record_failure(tx_file: &Path, point: TxRecordFailurePoint) {
    TX_RECORD_FAILURES
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .push((tx_file.to_path_buf(), point));
}

#[cfg(test)]
fn take_tx_record_failure(tx_file: &Path, point: TxRecordFailurePoint) -> bool {
    let mut failures = TX_RECORD_FAILURES
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let Some(index) = failures
        .iter()
        .position(|(path, failure_point)| path == tx_file && *failure_point == point)
    else {
        return false;
    };
    failures.remove(index);
    true
}

pub(super) fn write_tx_record(tx_file: &Path, record: &VenvTxRecord) -> std::io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let tmp = tx_file.with_extension("tmp");
    match std::fs::symlink_metadata(&tmp) {
        Ok(metadata) if metadata.file_type().is_file() || metadata.file_type().is_symlink() => {
            std::fs::remove_file(&tmp)?;
        }
        Ok(_) => {
            return Err(std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                "transaction temporary path is not a file",
            ));
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let json_str = serde_json::to_string_pretty(record)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    {
        let mut f = std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&tmp)?;
        f.write_all(json_str.as_bytes())?;
        f.write_all(b"\n")?;
        f.sync_all()?;
    }
    #[cfg(test)]
    if take_tx_record_failure(tx_file, TxRecordFailurePoint::BeforeRename) {
        return Err(std::io::Error::other(
            "injected transaction record failure before rename",
        ));
    }
    std::fs::rename(&tmp, tx_file)?;
    if let Some(p) = tx_file.parent() {
        sync_tx_record_parent(tx_file, p)?;
    }
    Ok(())
}

fn sync_tx_record_parent(_tx_file: &Path, parent: &Path) -> std::io::Result<()> {
    #[cfg(test)]
    if take_tx_record_failure(_tx_file, TxRecordFailurePoint::DirectorySyncAfterRename) {
        return Err(std::io::Error::other(
            "injected transaction directory sync failure after rename",
        ));
    }
    sync_dir(parent)
}

fn read_tx_record_for_confirmation(tx_file: &Path) -> std::io::Result<VenvTxRecord> {
    #[cfg(test)]
    if take_tx_record_failure(tx_file, TxRecordFailurePoint::ConfirmationRead) {
        return Err(std::io::Error::other(
            "injected transaction confirmation read failure",
        ));
    }
    let content = std::fs::read_to_string(tx_file)?;
    serde_json::from_str(&content)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))
}

pub(super) fn persist_stop(tx_file: &Path) -> std::io::Result<()> {
    let mut record = read_tx_record_for_confirmation(tx_file)?;
    if record.schema_version != 2 || !record.valid_schema() {
        return Err(std::io::Error::other("安装事务不兼容"));
    }
    record.desired_running = Some(false);
    write_tx_record(tx_file, &record)
}

pub struct VenvTransaction {
    owner: Option<std::sync::Arc<std::sync::Mutex<super::Inner>>>,
    pub(super) record: VenvTxRecord,
    pub(super) tx_file: std::path::PathBuf,
    pub(super) committed_or_rolled_back: bool,
}

impl VenvTransaction {
    #[cfg(test)]
    pub fn prepare_with_python(
        active: &Path,
        seq: u64,
        target_version: &str,
        pin_path: &Path,
        python: &Path,
    ) -> std::io::Result<Self> {
        Self::prepare_using(active, seq, target_version, pin_path, None, |stage| {
            create_venv(python, stage, false, |cmd| {
                run_with_timeout(cmd, std::time::Duration::from_secs(180), "创建 venv")
            })
        })
    }

    pub(super) fn prepare_component_update(
        active: &Path,
        seq: u64,
        version: &str,
        pin: &Path,
        state: &InstallState,
    ) -> std::io::Result<Self> {
        Self::prepare_using(active, seq, version, pin, Some(state), |stage| {
            copy_tree(active, stage, &|| state.cancelled() || state.expired())
        })
    }

    pub(super) fn prepare_with_python_cancellable<'a>(
        active: &Path,
        seq: u64,
        target_version: &str,
        pin_path: &Path,
        python: &'a Path,
        state: &InstallState,
        pid_file: &Path,
    ) -> std::io::Result<(Self, Option<&'a Path>)> {
        let mut probe = crate::child_process::runtime(python);
        probe.args(["-IB", "-m", "pip", "--help"]);
        let help = state.run_cancellable_command(
            probe,
            std::time::Duration::from_secs(15),
            "检查 pip 引导能力",
            pid_file,
        )?;
        let external = help.status.success()
            && String::from_utf8_lossy(&help.stdout)
                .lines()
                .any(|line| line.split_whitespace().next() == Some("--python"));
        let tx = Self::prepare_using(
            active,
            seq,
            target_version,
            pin_path,
            Some(state),
            |stage| {
                create_venv(python, stage, external, |cmd| {
                    state.run_cancellable_command(
                        cmd,
                        std::time::Duration::from_secs(180),
                        "创建 venv",
                        pid_file,
                    )
                })
            },
        )?;
        Ok((tx, external.then_some(python)))
    }

    fn prepare_using<F>(
        active: &Path,
        seq: u64,
        target_version: &str,
        pin_path: &Path,
        context: Option<&InstallState>,
        prepare: F,
    ) -> std::io::Result<Self>
    where
        F: FnOnce(&Path) -> std::io::Result<()>,
    {
        let pending = pending_transactions(active)?;
        if !pending.is_empty() {
            return Err(std::io::Error::other(format!(
                "存在未决安装事务: {}",
                pending.join("; ")
            )));
        }
        let parent = active.parent().ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "venv 缺少父目录")
        })?;
        let suffix = format!("{}.{}", std::process::id(), seq);
        let staged = parent.join(format!(".venv.staging.{suffix}"));
        let backup = parent.join(format!(".venv.rollback.{suffix}"));
        let tx_file = parent.join(format!(".venv.transaction.{suffix}.json"));
        let had_active = environment_exists(active)?;
        let was_running = context.map(|state| state.was_running);
        let platform_start =
            had_active && context.is_some_and(|state| state.platform_start && !state.was_running);
        if was_running == Some(true) && !had_active {
            return Err(std::io::Error::other("运行中内核缺少环境，保留现场"));
        }
        if environment_exists(&staged)? || environment_exists(&backup)? {
            return Err(std::io::Error::other("本代暂存或备份已存在，保留现场"));
        }
        if let Err(error) = prepare(&staged) {
            let _ = std::fs::remove_dir_all(&staged);
            return Err(error);
        }

        let record = VenvTxRecord {
            schema_version: if context.is_some() { 2 } else { 1 },
            tx_id: suffix,
            phase: TxPhase::Prepared,
            active: active.to_path_buf(),
            staged: staged.clone(),
            backup: backup.clone(),
            had_active,
            was_running,
            desired_running: was_running.map(|running| running || !had_active || platform_start),
            platform_start,
            target_version: target_version.to_string(),
            pin_path: pin_path.to_path_buf(),
            previous_pin: None,
            resolved_version: None,
        };

        let mut tx = Self {
            owner: context.map(|state| state.inner.clone()),
            record,
            tx_file,
            committed_or_rolled_back: false,
        };
        if let Err(error) = tx.persist() {
            let _ = std::fs::remove_dir_all(&staged);
            return Err(error);
        }
        check_crash_point(CrashPoint::AfterPrepare);
        Ok(tx)
    }

    fn persist(&mut self) -> std::io::Result<()> {
        let mut owner = self
            .owner
            .as_ref()
            .map(|m| m.lock().unwrap_or_else(|e| e.into_inner()));
        if owner
            .as_ref()
            .is_some_and(|state| state.cancelled || state.shutdown)
        {
            self.record.desired_running = Some(false);
        }
        write_tx_record(&self.tx_file, &self.record)?;
        if let Some(state) = owner.as_mut() {
            state.journal = Some(self.tx_file.clone());
        }
        Ok(())
    }

    fn remove_journal(&self) -> std::io::Result<()> {
        let mut owner = self
            .owner
            .as_ref()
            .map(|m| m.lock().unwrap_or_else(|e| e.into_inner()));
        remove_file(&self.tx_file)?;
        if let Some(state) = owner.as_mut() {
            state.journal = None;
        }
        Ok(())
    }

    pub fn python(&self) -> std::path::PathBuf {
        self.record.staged.join("bin/python3")
    }

    pub fn activate(&mut self) -> std::io::Result<()> {
        let active = self.record.active.clone();
        let parent = active.parent().ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "venv 缺少父目录")
        })?;
        relocate_console_script_shebangs(&self.record.staged, &self.record.active)?;
        if environment_exists(&active)? != self.record.had_active
            || environment_exists(&self.record.backup)?
        {
            return Err(std::io::Error::other("环境归属发生变化，拒绝切换"));
        }
        if self.record.had_active {
            std::fs::rename(&active, &self.record.backup)?;
            sync_dir(parent)?;
            self.record.phase = TxPhase::BackedUp;
            self.persist()?;
            check_crash_point(CrashPoint::AfterActiveRenamedToBackup);
        }
        std::fs::rename(&self.record.staged, &active)?;
        self.record.phase = TxPhase::Activated;
        sync_dir(parent)?;
        self.persist()?;
        check_crash_point(CrashPoint::AfterStagedActivated);
        Ok(())
    }

    pub fn rollback(&mut self) -> std::io::Result<()> {
        let active = self.record.active.clone();
        let parent = active.parent().ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "venv 缺少父目录")
        })?;
        rollback_record(&self.record, parent)?;
        self.record.phase = TxPhase::RolledBack;
        self.persist()?;
        self.remove_journal()?;
        sync_dir(parent)?;
        self.committed_or_rolled_back = true;
        Ok(())
    }

    pub fn health_checked(&mut self) -> std::io::Result<()> {
        self.record.previous_pin = match std::fs::read_to_string(&self.record.pin_path) {
            Ok(s) => Some(s),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(e),
        };
        self.record.phase = TxPhase::HealthChecked;
        self.persist()?;
        check_crash_point(CrashPoint::AfterHealthChecked);
        Ok(())
    }

    pub fn commit(&mut self, pin_content: Option<&str>) -> std::io::Result<()> {
        let active = self.record.active.clone();
        let parent = active.parent().ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "venv 缺少父目录")
        })?;
        let owner = self
            .owner
            .as_ref()
            .map(|m| m.lock().unwrap_or_else(|e| e.into_inner()));
        if owner.as_ref().is_some_and(|state| {
            state.cancelled || state.shutdown || state.recovery_error.is_some()
        }) {
            return Err(std::io::Error::other("安装已停止，拒绝提交"));
        }
        let previous_record = self.record.clone();
        self.record.phase = TxPhase::Committed;
        if let Err(write_error) = write_tx_record(&self.tx_file, &self.record) {
            let committed_record = self.record.clone();
            match read_tx_record_for_confirmation(&self.tx_file) {
                Ok(persisted) if persisted == previous_record => {
                    self.record = previous_record;
                }
                Ok(persisted) if persisted == committed_record => {}
                Ok(_) => {
                    return Err(std::io::Error::other(format!(
                        "事务记录写入失败且提交状态无法确认,保留阻断状态: {write_error}"
                    )))
                }
                Err(confirmation_error) => {
                    return Err(std::io::Error::other(format!(
                        "事务记录写入失败且无法读取确认提交状态,保留阻断状态: {write_error}; {confirmation_error}"
                    )))
                }
            }
            return Err(write_error);
        }
        drop(owner);
        if let Some(content) = pin_content {
            atomic_write_0600(&self.record.pin_path.to_string_lossy(), content).map_err(
                |error| {
                    std::io::Error::new(
                        error.kind(),
                        format!(
                            "写入版本钉 {} 失败: {error}",
                            self.record.pin_path.display()
                        ),
                    )
                },
            )?;
        }
        check_crash_point(CrashPoint::AfterPinWritten);
        remove_tree(&self.record.staged).map_err(|error| {
            std::io::Error::new(
                error.kind(),
                format!(
                    "清理暂存环境 {} 失败: {error}",
                    self.record.staged.display()
                ),
            )
        })?;
        remove_tree(&self.record.backup).map_err(|error| {
            std::io::Error::new(
                error.kind(),
                format!(
                    "清理旧环境备份 {} 失败: {error}",
                    self.record.backup.display()
                ),
            )
        })?;
        sync_dir(parent).map_err(|error| {
            std::io::Error::new(
                error.kind(),
                format!("同步环境目录 {} 失败: {error}", parent.display()),
            )
        })?;
        check_crash_point(CrashPoint::AfterCommit);
        self.remove_journal().map_err(|error| {
            std::io::Error::new(
                error.kind(),
                format!("清理事务记录 {} 失败: {error}", self.tx_file.display()),
            )
        })?;
        sync_dir(parent).map_err(|error| {
            std::io::Error::new(
                error.kind(),
                format!("同步环境目录 {} 失败: {error}", parent.display()),
            )
        })?;
        self.committed_or_rolled_back = true;
        Ok(())
    }
}

pub(super) fn remove_tree(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_dir_all(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

pub(super) fn remove_file(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

fn environment_exists(path: &Path) -> std::io::Result<bool> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => Ok(true),
        Ok(_) => Err(std::io::Error::other("环境不是普通目录，保留现场")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

pub(super) fn rollback_record(record: &VenvTxRecord, parent: &Path) -> std::io::Result<()> {
    if record.phase == TxPhase::Committed {
        return Err(std::io::Error::other("已提交事务只能完成恢复清理,不得回滚"));
    }
    let active = environment_exists(&record.active)?;
    let backup = environment_exists(&record.backup)?;
    environment_exists(&record.staged)?;
    if record.phase == TxPhase::Prepared {
        if (active && backup) || (active || backup) != record.had_active {
            return Err(std::io::Error::other("Prepared 事务环境归属不明，保留现场"));
        }
    } else if backup != record.had_active {
        return Err(std::io::Error::other(
            "旧环境备份缺失或归属不明,无法确认活动环境归属",
        ));
    }
    remove_tree(&record.staged)?;
    // The retained pin and the existence of an active venv are independent.
    restore_previous_pin(record)?;
    if backup {
        remove_tree(&record.active)?;
        std::fs::rename(&record.backup, &record.active)?;
    } else if !record.had_active && record.phase != TxPhase::Prepared {
        remove_tree(&record.active)?;
    }
    sync_dir(parent)?;
    if let Some(parent) = record.pin_path.parent() {
        if parent.exists() {
            sync_dir(parent)?;
        }
    }
    Ok(())
}

pub(super) fn restore_previous_pin(record: &VenvTxRecord) -> std::io::Result<()> {
    match record.previous_pin.as_deref() {
        Some(prev) => atomic_write_0600(&record.pin_path.to_string_lossy(), prev),
        None if record.phase == TxPhase::HealthChecked => remove_file(&record.pin_path),
        None => Ok(()),
    }
}

#[derive(Debug, Default)]
pub struct RecoveryReport {
    pub recovered: usize,
    pub desired_running: Option<bool>,
    pub pending: Vec<String>,
}

impl RecoveryReport {
    pub fn is_ready(&self) -> bool {
        self.pending.is_empty()
    }
}

pub(super) fn pending_transactions(venv_dir: &Path) -> std::io::Result<Vec<String>> {
    let Some(parent) = venv_dir.parent() else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "venv 缺少父目录",
        ));
    };
    let entries = match std::fs::read_dir(parent) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut pending = Vec::new();
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with(".venv.transaction.") && name.ends_with(".json") {
            pending.push(entry.path().to_string_lossy().into_owned());
        }
    }
    pending.sort();
    Ok(pending)
}

fn stop_before_recovery(stop: &dyn Fn() -> Result<(), String>) -> std::io::Result<()> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(stop))
        .map_err(|_| std::io::Error::other("停止内核回调异常，保留现场"))?
        .map_err(std::io::Error::other)
}

pub fn recover_pending_transactions(
    venv_dir: &Path,
    pin_path: &Path,
    log: Option<&dyn Fn(&str)>,
    stop_kernel: &dyn Fn() -> Result<(), String>,
) -> std::io::Result<RecoveryReport> {
    let mut report = RecoveryReport::default();
    let tx_files = pending_transactions(venv_dir)?;
    let Some(parent) = venv_dir.parent().filter(|p| p.exists()) else {
        return Ok(report);
    };
    if let Some(var) = pin_path.parent() {
        if super::removal::pending(parent, var)? {
            if !tx_files.is_empty() {
                return Err(std::io::Error::other("安装与卸载记录同时存在，保留待检查"));
            }
            stop_before_recovery(stop_kernel)?;
            super::removal::recover(parent, var)?;
        }
    }
    let mut records = Vec::new();
    for tx_path in &tx_files {
        let parsed = std::fs::read_to_string(tx_path).and_then(|content| {
            serde_json::from_str::<VenvTxRecord>(&content)
                .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
        });
        match parsed {
            Ok(record)
                if record.valid_schema()
                    && !record.tx_id.is_empty()
                    && record
                        .tx_id
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
                    && record.active == venv_dir
                    && record.pin_path == pin_path
                    && record.staged == parent.join(format!(".venv.staging.{}", record.tx_id))
                    && record.backup == parent.join(format!(".venv.rollback.{}", record.tx_id))
                    && record_tx_path(&record, parent) == Path::new(tx_path) =>
            {
                records.push(record)
            }
            _ => {
                report
                    .pending
                    .push(format!("{tx_path}: 事务记录无法读取或不兼容"));
            }
        }
    }
    if tx_files.len() > 1 || !report.is_ready() {
        report.pending.extend(tx_files);
        report.pending.sort();
        report.pending.dedup();
        if let Some(log) = log {
            log(&format!(
                "recovery: 保留未决事务: {}",
                report.pending.join("; ")
            ));
        }
        return Ok(report);
    }

    for record in &records {
        let tx_path = record_tx_path(record, parent);
        let result = (|| -> std::io::Result<()> {
            let active = environment_exists(&record.active)?;
            let backup = environment_exists(&record.backup)?;
            environment_exists(&record.staged)?;
            if !record.had_active && backup || record.phase == TxPhase::Committed && !active {
                return Err(std::io::Error::other("安装事务与现存环境不一致，保留现场"));
            }
            report.desired_running = record.desired_running.map(|desired| {
                desired && (record.phase == TxPhase::Committed || record.was_running == Some(true))
            });
            if report.desired_running == Some(false)
                && matches!(
                    record.phase,
                    TxPhase::Committed | TxPhase::Prepared | TxPhase::RolledBack
                )
            {
                stop_before_recovery(stop_kernel)?;
            }
            match record.phase {
                TxPhase::Prepared => rollback_record(record, parent)?,
                TxPhase::BackedUp | TxPhase::Activated | TxPhase::HealthChecked => {
                    stop_before_recovery(stop_kernel)?;
                    rollback_record(record, parent)?;
                }
                TxPhase::Committed => {
                    if !record.active.join("bin/python3").exists() {
                        return Err(std::io::Error::other("已提交事务的活动环境不可用"));
                    }
                    let target = record
                        .resolved_version
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| record.target_version.trim());
                    let pin_now = match std::fs::read_to_string(&record.pin_path) {
                        Ok(content) => content,
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
                        Err(e) => return Err(e),
                    };
                    let target = crate::version::exact_version(if target.is_empty() {
                        pin_now.trim()
                    } else {
                        target
                    })
                    .ok_or_else(|| std::io::Error::other("无法重建已提交事务的版本钉"))?;
                    if pin_now.trim() != target {
                        atomic_write_0600(
                            &record.pin_path.to_string_lossy(),
                            &format!("{target}\n"),
                        )?;
                    }
                    remove_tree(&record.staged)?;
                    remove_tree(&record.backup)?;
                }
                TxPhase::RolledBack => {
                    if environment_exists(&record.active)? != record.had_active
                        || environment_exists(&record.backup)?
                    {
                        return Err(std::io::Error::other("已回滚事务的环境归属不明，保留现场"));
                    }
                    remove_tree(&record.staged)?;
                }
            }
            sync_dir(parent)?;
            remove_file(&tx_path)?;
            sync_dir(parent)
        })();
        match result {
            Ok(()) if !tx_path.exists() => report.recovered += 1,
            Ok(()) => report
                .pending
                .push(format!("{}: 事务记录清理未完成", tx_path.display())),
            Err(e) => report.pending.push(format!("{}: {e}", tx_path.display())),
        }
    }

    report.pending.extend(pending_transactions(venv_dir)?);
    if report.is_ready() {
        for entry in std::fs::read_dir(parent)? {
            let entry = entry?;
            let name = entry.file_name();
            let name = name.to_string_lossy();
            let cleanup = if name.starts_with(".venv.rollback.") {
                std::fs::remove_dir(entry.path())
            } else if name.starts_with(".venv.staging.") {
                remove_tree(&entry.path())
            } else {
                continue;
            };
            if let Err(e) = cleanup {
                report.pending.push(format!(
                    "{}: 残留环境需人工核对: {e}",
                    entry.path().display()
                ));
            }
        }
        if let Some(var_dir) = pin_path.parent().filter(|p| p.exists()) {
            for entry in std::fs::read_dir(var_dir)? {
                let entry = entry?;
                let name = entry.file_name();
                let name = name.to_string_lossy();
                if name == ".qwenpaw-version.tmp" {
                    if let Err(e) = remove_file(&entry.path()) {
                        report
                            .pending
                            .push(format!("{}: {e}", entry.path().display()));
                    }
                }
            }
            sync_dir(var_dir)?;
        }
        sync_dir(parent)?;
    }
    if let Some(log) = log {
        for pending in &report.pending {
            log(&format!("recovery pending: {pending}"));
        }
    }
    Ok(report)
}

fn create_venv(
    python: &Path,
    stage: &Path,
    external_pip: bool,
    run: impl FnOnce(std::process::Command) -> std::io::Result<std::process::Output>,
) -> std::io::Result<()> {
    let mut cmd = crate::child_process::runtime(python);
    cmd.args(["-m", "venv"]);
    if external_pip {
        cmd.arg("--without-pip");
    }
    cmd.arg(stage);
    let output = run(cmd)?;
    if !output.status.success() {
        return Err(std::io::Error::other(format!(
            "创建 venv 失败: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(())
}

pub(super) fn copy_tree(
    source: &Path,
    destination: &Path,
    cancelled: &dyn Fn() -> bool,
) -> std::io::Result<()> {
    copy_entry(source, destination, cancelled, 0)
}

fn copy_entry(
    source: &Path,
    destination: &Path,
    cancelled: &dyn Fn() -> bool,
    depth: usize,
) -> std::io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    if depth > 64 {
        return Err(std::io::Error::other("组件暂存源目录层级超过限制"));
    }
    if cancelled() {
        return Err(std::io::Error::other("已取消组件暂存"));
    }
    let metadata = std::fs::symlink_metadata(source)?;
    let ft = metadata.file_type();
    if ft.is_symlink() {
        return std::os::unix::fs::symlink(std::fs::read_link(source)?, destination);
    }
    if ft.is_dir() {
        std::fs::DirBuilder::new().mode(0o700).create(destination)?;
        for entry in std::fs::read_dir(source)? {
            let entry = entry?;
            if entry.file_name() == "__pycache__" && entry.file_type()?.is_dir() {
                continue;
            }
            copy_entry(
                &entry.path(),
                &destination.join(entry.file_name()),
                cancelled,
                depth + 1,
            )?;
        }
    } else if ft.is_file() {
        let mut input = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(source)?;
        if !input.metadata()?.is_file() {
            return Err(std::io::Error::other("组件暂存源类型变化"));
        }
        let mut output = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(destination)?;
        if std::io::copy(&mut input, &mut output)? != metadata.len() {
            return Err(std::io::Error::other("组件暂存期间文件大小变化"));
        }
    } else {
        // FIFO / socket / 设备节点绝不能走 std::fs::copy:
        // 打开 FIFO 会阻塞到有写端为止,一次 venv 里出现 FIFO 就能让安装线程永久挂死,
        // running 恒 true、/kernel/install 永久 busy。直接失败比挂死好。
        return Err(std::io::Error::other(format!(
            "暂存复制遇到非常规文件,拒绝处理: {}",
            source.display()
        )));
    }
    std::fs::set_permissions(destination, metadata.permissions())
}
