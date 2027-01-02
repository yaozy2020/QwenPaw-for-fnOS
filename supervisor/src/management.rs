use std::{fmt, net::TcpStream, path::Path, sync::Arc, time::Duration};

use crate::{
    events::Events,
    install::{InstallChannel, InstallSnapshot, InstallState},
    kernel::KernelManager,
    runtime::RuntimeAdapter,
};

pub type OperationGuard = tokio::sync::OwnedMutexGuard<()>;

#[derive(Debug, PartialEq, Eq)]
pub enum ManagementError {
    OperationInProgress,
    StaleRevision,
    RecoveryPending(String),
    InstallBusy,
    InvalidSettings(String),
    OperationFailed(String),
}

impl fmt::Display for ManagementError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OperationInProgress => write!(formatter, "另一个运维操作正在进行中,请稍后重试"),
            Self::StaleRevision => write!(formatter, "对话前端偏好已变化，请刷新后重试"),
            Self::RecoveryPending(reason) => write!(formatter, "恢复尚未完成: {reason}"),
            Self::InstallBusy => write!(formatter, "内核安装正在进行中,当前操作已被拒绝"),
            Self::InvalidSettings(message) | Self::OperationFailed(message) => {
                formatter.write_str(message)
            }
        }
    }
}

impl std::error::Error for ManagementError {}

#[derive(Clone)]
pub struct ManagementCore {
    pub kernel: Arc<KernelManager>,
    pub install: InstallState,
    pub events: Events,
    pub var_dir: String,
    pub home_dir: String,
    pub share_dir: String,
    pub etc_dir: String,
    pub ui_config_file: String,
    pub kernel_log: String,
    pub operations: Arc<tokio::sync::Mutex<()>>,
    pub supervisor_port: u16,
}

pub enum InstallOrigin {
    Manual { backup: bool },
    Platform { start: bool },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InstallAcceptance {
    Started { seq: u64 },
    Busy { seq: u64 },
}

impl ManagementCore {
    pub fn try_operation(&self) -> Result<OperationGuard, ManagementError> {
        Self::try_operation_lock(&self.operations)
    }

    pub fn try_operation_lock(
        operations: &Arc<tokio::sync::Mutex<()>>,
    ) -> Result<OperationGuard, ManagementError> {
        operations
            .clone()
            .try_lock_owned()
            .map_err(|_| ManagementError::OperationInProgress)
    }

    pub fn ensure_recovery_ready(&self) -> Result<(), ManagementError> {
        if let Some(reason) = self.install.recovery_error() {
            return Err(ManagementError::RecoveryPending(reason));
        }
        Ok(())
    }

    pub fn set_mirror(&self, value: &str) -> Result<(), ManagementError> {
        let _operation = self.begin_operation()?;
        crate::mirror::write(&self.var_dir, value).map_err(|error| match error {
            crate::mirror::MirrorError::Invalid(message) => {
                ManagementError::InvalidSettings(message)
            }
            crate::mirror::MirrorError::Io(error) => {
                ManagementError::OperationFailed(format!("写入 pip-mirror 失败: {error}"))
            }
        })
    }

    pub fn install_snapshot(&self) -> InstallSnapshot {
        self.install.snapshot()
    }

    pub fn resolve_install_request(
        &self,
        version: &str,
        mirror: Option<&str>,
    ) -> Result<(InstallChannel, String), ManagementError> {
        let channel = InstallChannel::parse(version).ok_or_else(|| {
            ManagementError::InvalidSettings(
                "版本号非法:仅接受 latest、beta 或合法的精确版本号".into(),
            )
        })?;
        let saved;
        let mirror = match mirror {
            Some(value) => value,
            None => {
                saved = crate::mirror::read(&self.var_dir).map_err(|error| {
                    ManagementError::OperationFailed(format!("下载源读取失败: {error}"))
                })?;
                &saved
            }
        };
        let mirror = crate::install::resolve_secure_mirror(mirror)
            .map_err(ManagementError::InvalidSettings)?;
        Ok((channel, mirror))
    }

    pub async fn submit_install(
        &self,
        version: &str,
        mirror: Option<&str>,
        start: bool,
        request_id: Option<String>,
    ) -> Result<InstallAcceptance, ManagementError> {
        let operation = self.try_operation()?;
        let (channel, mirror) = self.resolve_install_request(version, mirror)?;
        self.submit_install_prepared(
            channel,
            mirror,
            operation,
            InstallOrigin::Platform { start },
            request_id,
        )
        .await
    }

    pub async fn submit_install_prepared(
        &self,
        channel: InstallChannel,
        mirror: String,
        _operation: OperationGuard,
        origin: InstallOrigin,
        request_id: Option<String>,
    ) -> Result<InstallAcceptance, ManagementError> {
        if request_id
            .as_ref()
            .is_some_and(|id| id.len() != 32 || !id.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            return Err(ManagementError::InvalidSettings("安装请求标识无效".into()));
        }
        self.ensure_recovery_ready()?;
        let snapshot = self.install_snapshot();
        if self.install.is_busy() {
            return Ok(InstallAcceptance::Busy { seq: snapshot.seq });
        }

        let runtime = Path::new(&self.home_dir).join("venv");
        let log = self.kernel_log.clone();
        let kernel = Arc::clone(&self.kernel);
        let was_running = tokio::task::spawn_blocking(move || {
            crate::storage::install_space(&runtime, Path::new(&log))?;
            kernel.running_before_install()
        })
        .await
        .map_err(|err| ManagementError::OperationFailed(err.to_string()))?
        .map_err(ManagementError::OperationFailed)?;
        let worker = match origin {
            InstallOrigin::Manual { backup } => self.install.clone().with_install_context(
                was_running,
                backup.then(|| Path::new(&self.share_dir).to_owned()),
            ),
            InstallOrigin::Platform { start } => {
                crate::storage::Automatic::Repair
                    .reserve(&self.var_dir)
                    .map_err(ManagementError::OperationFailed)?;
                self.install
                    .clone()
                    .with_install_context(was_running, None)
                    .with_platform_start(start)
            }
        }
        .with_request_id(request_id);
        let kernel = Arc::clone(&self.kernel);
        let started = worker.try_start(
            self.runtime_adapter(),
            move || kernel.port(),
            channel,
            mirror,
            format!("{}/qwenpaw-upgrade.log.pip", self.var_dir),
            format!("{}/qwenpaw-version", self.var_dir),
        );
        if started {
            Ok(InstallAcceptance::Started {
                seq: self.install_snapshot().seq,
            })
        } else if self.install.is_busy() {
            Ok(InstallAcceptance::Busy {
                seq: self.install_snapshot().seq,
            })
        } else if let Some(reason) = self.install.recovery_error() {
            Err(ManagementError::RecoveryPending(reason))
        } else {
            Err(ManagementError::OperationFailed("无法受理内核安装".into()))
        }
    }

    pub(crate) fn runtime_adapter(&self) -> RuntimeAdapter {
        RuntimeAdapter::new(
            Path::new(&self.home_dir).join("venv"),
            &self.share_dir,
            &self.etc_dir,
            self.kernel.log_level(),
        )
    }

    pub(crate) async fn preflight_runtime(&self) -> Result<crate::runtime::RuntimePlan, String> {
        let adapter = self.runtime_adapter();
        let record = self.kernel.entry_record();
        tokio::task::spawn_blocking(move || {
            crate::entry_login::check_required(&record, adapter.venv_dir())?;
            adapter.preflight()
        })
        .await
        .map_err(|e| e.to_string())?
    }

    pub fn runtime_health(&self) -> serde_json::Value {
        self.health_snapshot(false)
    }

    pub fn upgrade_health(&self) -> serde_json::Value {
        self.health_snapshot(true)
    }

    fn health_snapshot(&self, upgrading: bool) -> serde_json::Value {
        let adapter = self.runtime_adapter();
        let (version, metadata_error, metadata_repairable) =
            if upgrading && (self.kernel.status_now().running || self.kernel.autostart_paused()) {
                // A running kernel is verified via its actual HTTP version by the callback.
                (self.kernel.kernel_version(), None, false)
            } else {
                match adapter.metadata_version() {
                    Ok(version) => (version, None, false),
                    Err(error) => (String::new(), Some(error.message), error.repairable),
                }
            };
        let (initialized, data_error) = match adapter.has_initial_data() {
            Ok(initialized) => (initialized, None),
            Err(error) => (false, Some(format!("检查 QwenPaw 数据目录失败: {error}"))),
        };
        let status = self.kernel.status_now();
        let reachable = status.running
            && TcpStream::connect_timeout(
                &([127, 0, 0, 1], self.kernel.port()).into(),
                Duration::from_millis(300),
            )
            .is_ok();
        let installed = self.kernel.installed();
        let capabilities = crate::install::base_path_patch::capabilities(
            adapter.venv_dir(),
            &self.var_dir,
            installed,
            &version,
        );
        let error = metadata_error.or(data_error);
        serde_json::json!({
            "installed": installed,
            "capabilities": capabilities,
            "version": version,
            "initialized": initialized,
            "running": status.running,
            "pid": status.pid,
            "autostart_paused": self.kernel.autostart_paused(),
            "reachable": reachable,
            "readiness": self.kernel.readiness_for(status.pid),
            "healthy": error.is_none() && capabilities.runnable && initialized && reachable && self.kernel.startup_for(status.pid) == Some("ready"),
            "error": error,
            "metadata_repairable": metadata_repairable,
            "port": self.kernel.port(),
        })
    }

    async fn restart_kernel(&self) -> Result<(), String> {
        let kernel = Arc::clone(&self.kernel);
        tokio::task::spawn_blocking(move || kernel.spawn())
            .await
            .map_err(|error| format!("启动内核任务失败: {error}"))??;
        let kernel = Arc::clone(&self.kernel);
        let health =
            tokio::task::spawn_blocking(move || kernel.wait_healthy(crate::kernel::READY_TIMEOUT))
                .await
                .map_err(|error| format!("内核健康检查任务失败: {error}"))?;
        if let Err(error) = health {
            self.kernel.stop().await;
            Err(format!("内核启动后健康检查未通过: {error}"))
        } else {
            Ok(())
        }
    }

    pub async fn ensure_initialized(&self) -> Result<(), ManagementError> {
        let _operation = self.begin_operation()?;
        let adapter = self.runtime_adapter();
        let had_initial_data = adapter.has_initial_data().map_err(|error| {
            ManagementError::OperationFailed(format!("检查 QwenPaw 数据目录失败: {error}"))
        })?;
        let apply_pending = crate::project_dirs::has_pending(Path::new(&self.var_dir));
        let was_running = self.kernel.status_now().running;
        if !had_initial_data || apply_pending {
            if was_running {
                self.preflight_runtime()
                    .await
                    .map_err(ManagementError::OperationFailed)?;
            }
            self.kernel.stop().await;
        }
        let install = self.install.clone();
        let pid_file = Path::new(&self.var_dir).join("install.pid");
        let initialization = match tokio::task::spawn_blocking(move || {
            adapter.ensure_initialized_with_state(&install, &pid_file)
        })
        .await
        {
            Ok(result) => result,
            Err(error) => Err(format!("QwenPaw 初始化任务失败: {error}")),
        };
        if let Err(error) = initialization {
            let restore = if was_running && (!had_initial_data || apply_pending) {
                self.restart_kernel().await.err()
            } else {
                None
            };
            let message = match restore {
                Some(restore_error) => {
                    format!("QwenPaw 初始化失败: {error}；原内核恢复失败: {restore_error}")
                }
                None => format!("QwenPaw 初始化失败: {error}"),
            };
            return Err(ManagementError::OperationFailed(message));
        }
        if was_running && (!had_initial_data || apply_pending) {
            self.restart_kernel()
                .await
                .map_err(ManagementError::OperationFailed)?;
        }
        Ok(())
    }

    pub fn begin_operation(&self) -> Result<OperationGuard, ManagementError> {
        let guard = self.try_operation()?;
        self.ensure_recovery_ready()?;
        if self.install.is_busy() {
            return Err(ManagementError::InstallBusy);
        }
        Ok(guard)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kernel::KernelConfig;

    fn core() -> ManagementCore {
        let root =
            std::env::temp_dir().join(format!("qwenpaw-management-core-{}", std::process::id()));
        let port = crate::api::test_support::free_port();
        ManagementCore {
            kernel: Arc::new(KernelManager::new(
                KernelConfig {
                    venv_dir: root.join("home/venv").to_string_lossy().into_owned(),
                    pid_file: root.join("var/kernel.pid").to_string_lossy().into_owned(),
                    log_file: root.join("var/kernel.log").to_string_lossy().into_owned(),
                    share_dir: root.join("share").to_string_lossy().into_owned(),
                    etc_dir: root.join("etc").to_string_lossy().into_owned(),
                    log_level: "info".into(),
                },
                port,
            )),
            install: InstallState::new(Arc::new(|_| {}), Arc::new(|| Ok(0))),
            events: Events::new(),
            var_dir: root.join("var").to_string_lossy().into_owned(),
            home_dir: root.join("home").to_string_lossy().into_owned(),
            share_dir: root.join("share").to_string_lossy().into_owned(),
            etc_dir: root.join("etc").to_string_lossy().into_owned(),
            ui_config_file: root.join("ui/config").to_string_lossy().into_owned(),
            kernel_log: root.join("var/kernel.log").to_string_lossy().into_owned(),
            operations: Arc::new(tokio::sync::Mutex::new(())),
            supervisor_port: crate::api::test_support::free_port_other_than(port),
        }
    }

    #[test]
    fn cleartext_http_mirror_is_rejected_before_install() {
        assert!(core()
            .resolve_install_request("2.3.0.post1", Some("http://mirror.example/simple"))
            .is_err());
    }

    #[test]
    fn omitted_install_mirror_uses_saved_preference_or_tencent() {
        let mut core = core();
        core.var_dir.push_str("-mirror");
        let var = Path::new(&core.var_dir);
        std::fs::create_dir_all(var).unwrap();
        assert_eq!(
            core.resolve_install_request("latest", None).unwrap().1,
            crate::mirror::TENCENT
        );
        assert!(!var.join("pip-mirror").exists());
        let custom = "https://mirror.example/simple";
        core.set_mirror(custom).unwrap();
        assert_eq!(
            core.resolve_install_request("latest", None).unwrap().1,
            custom
        );
        assert_eq!(
            core.resolve_install_request("latest", Some("")).unwrap().1,
            ""
        );
        core.set_mirror("").unwrap();
        assert_eq!(core.resolve_install_request("latest", None).unwrap().1, "");
        std::fs::remove_file(var.join("pip-mirror")).unwrap();
        std::fs::remove_dir(var).unwrap();
    }

    #[test]
    fn operation_gate_returns_transport_neutral_structured_errors() {
        let core = core();
        let guard = core.begin_operation().unwrap();
        assert_eq!(
            core.begin_operation().err(),
            Some(ManagementError::OperationInProgress)
        );
        drop(guard);

        core.install.block_recovery("unfinished transaction".into());
        assert_eq!(
            core.begin_operation().err(),
            Some(ManagementError::RecoveryPending(
                "unfinished transaction".into()
            ))
        );
    }
}
