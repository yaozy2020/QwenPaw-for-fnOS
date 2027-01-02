#[cfg(test)]
use std::time::Duration;
use std::{path::Path, sync::Arc};

use crate::{
    management::{ManagementCore, ManagementError},
    settings_transaction::SettingsTransaction,
};

#[derive(Default, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct SettingsPatch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log_level: Option<String>,
}

pub const INVALID_PORT_RANGE_CODE: &str = "invalid_port_range";
pub const SUPERVISOR_PORT_IN_USE_CODE: &str = "supervisor_port_in_use";
pub const KERNEL_PORT_IN_USE_CODE: &str = "kernel_port_in_use";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PortUsage {
    Kernel,
    WebProxy,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortValidationError {
    pub code: &'static str,
    pub port: String,
}

impl PortValidationError {
    pub fn message(&self) -> String {
        match self.code {
            INVALID_PORT_RANGE_CODE => format!(
                "端口无效：端口 {} 超出有效范围，请填写 0（自动分配）或 1024–65535 之间的端口",
                self.port
            ),
            SUPERVISOR_PORT_IN_USE_CODE => {
                format!("端口 {} 已被管理控制台占用，请改用 0 或空闲端口", self.port)
            }
            KERNEL_PORT_IN_USE_CODE => format!(
                "端口 {} 已被 QwenPaw 内核占用，请改用 0 或空闲端口",
                self.port
            ),
            _ => format!("端口 {} 不可用，请改用 0 或空闲端口", self.port),
        }
    }
}

pub fn validate_port(
    port: u64,
    supervisor_port: u16,
    usage: PortUsage,
    kernel_port: u16,
) -> Result<u16, PortValidationError> {
    if port != 0 && !(1024..=65535).contains(&port) {
        return Err(PortValidationError {
            code: INVALID_PORT_RANGE_CODE,
            port: port.to_string(),
        });
    }
    if port != 0 && port == u64::from(supervisor_port) {
        return Err(PortValidationError {
            code: SUPERVISOR_PORT_IN_USE_CODE,
            port: port.to_string(),
        });
    }
    if usage == PortUsage::WebProxy && port != 0 && port == u64::from(kernel_port) {
        return Err(PortValidationError {
            code: KERNEL_PORT_IN_USE_CODE,
            port: port.to_string(),
        });
    }
    Ok(port as u16)
}

pub fn validate_port_text(
    raw: &str,
    supervisor_port: u16,
    usage: PortUsage,
    kernel_port: u16,
) -> Result<u16, PortValidationError> {
    if raw.is_empty() || raw.len() > 20 || !raw.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(PortValidationError {
            code: INVALID_PORT_RANGE_CODE,
            port: raw.chars().take(32).collect(),
        });
    }
    match raw.parse::<u64>() {
        Ok(port) => validate_port(port, supervisor_port, usage, kernel_port),
        Err(_) => Err(PortValidationError {
            code: INVALID_PORT_RANGE_CODE,
            port: raw.chars().take(32).collect(),
        }),
    }
}

impl SettingsPatch {
    pub fn validate(&self, supervisor_port: u16) -> Result<(), ManagementError> {
        if let Some(port) = self.port {
            validate_port(u64::from(port), supervisor_port, PortUsage::Kernel, 0)
                .map_err(|error| ManagementError::InvalidSettings(error.message()))?;
        }
        if let Some(level) = &self.log_level {
            if !matches!(
                level.as_str(),
                "critical" | "error" | "warning" | "info" | "debug" | "trace"
            ) {
                return Err(ManagementError::InvalidSettings("日志级别无效".into()));
            }
        }
        Ok(())
    }
}

// A failed change can require two stops and two full startup windows.
// Synchronous private/legacy clients must wait through rollback as well.
pub(crate) const SETTINGS_RESPONSE_TIMEOUT: std::time::Duration =
    std::time::Duration::from_secs(2 * crate::kernel::READY_TIMEOUT.as_secs() + 40);

pub struct ApplyOutcome {
    pub result: Result<String, ManagementError>,
    pub notify_observers: bool,
    pub invalidate_auth_cache: bool,
}

fn outcome(
    result: Result<String, ManagementError>,
    notify_observers: bool,
    invalidate_auth_cache: bool,
) -> ApplyOutcome {
    ApplyOutcome {
        result,
        notify_observers,
        invalidate_auth_cache,
    }
}

fn failed(message: impl Into<String>) -> ManagementError {
    ManagementError::OperationFailed(message.into())
}

async fn spawn_healthy(
    core: &ManagementCore,
    plan: Option<crate::runtime::RuntimePlan>,
) -> Result<(), String> {
    let kernel = Arc::clone(&core.kernel);
    tokio::task::spawn_blocking(move || {
        kernel.spawn_with(plan.as_ref())?;
        kernel
            .wait_healthy(crate::kernel::READY_TIMEOUT)
            .map_err(|error| format!("内核健康检查未通过: {error}"))
    })
    .await
    .map_err(|error| error.to_string())?
}

pub async fn apply(core: &ManagementCore, patch: SettingsPatch) -> ApplyOutcome {
    if let Err(error) = patch.validate(core.supervisor_port) {
        return outcome(Err(error), false, false);
    }
    if patch.port.is_none() && patch.log_level.is_none() {
        return outcome(Ok("配置未更改".into()), false, false);
    }

    let old_port = core.kernel.port();
    let old_pref = crate::config::kernel_port_preference(&core.var_dir);
    let old_level = core.kernel.log_level();
    let new_port = patch.port.unwrap_or(old_pref);
    let new_level = patch.log_level.unwrap_or_else(|| old_level.clone());
    let restart = old_pref != new_port || old_level != new_level;
    let installed = {
        let kernel = Arc::clone(&core.kernel);
        match tokio::task::spawn_blocking(move || kernel.installed()).await {
            Ok(installed) => installed,
            Err(error) => return outcome(Err(failed(error.to_string())), false, false),
        }
    };
    let plan = if installed && restart {
        match core.preflight_runtime().await {
            Ok(plan) => Some(plan),
            Err(error) => return outcome(Err(failed(error)), false, false),
        }
    } else {
        None
    };
    let var = core.var_dir.clone();
    let ui = core.ui_config_file.clone();
    let transaction = match tokio::task::spawn_blocking(move || {
        SettingsTransaction::begin(Path::new(&var), Path::new(&ui))
    })
    .await
    {
        Ok(Ok(transaction)) => Arc::new(transaction),
        Ok(Err(error)) => {
            return outcome(
                Err(failed(format!("无法建立配置事务: {error}"))),
                false,
                false,
            )
        }
        Err(error) => return outcome(Err(failed(error.to_string())), false, false),
    };

    if restart {
        core.kernel.stop().await;
        if let Some(error) = core.kernel.stop_verification_error() {
            let message = match transaction.rollback() {
                Ok(()) => error,
                Err(rollback) => format!("{error}; 配置事务清理失败: {rollback}"),
            };
            return outcome(Err(failed(message)), false, true);
        }
    }
    core.kernel
        .set_port(if restart { new_port } else { old_port });
    if let Err(error) = core.kernel.set_log_level(&new_level) {
        return outcome(Err(failed(error)), false, restart);
    }

    let result = async {
        let var = core.var_dir.clone();
        let level = new_level.clone();
        let write_mode = patch.port.is_some();
        let mode_line = if new_port == 0 {
            format!("auto:{new_port}\n")
        } else {
            format!("fixed:{new_port}\n")
        };
        tokio::task::spawn_blocking(move || {
            crate::install::atomic_write_0600(
                &format!("{var}/service_port"),
                &format!("{new_port}\n"),
            )?;
            if write_mode {
                crate::install::atomic_write_0600(&format!("{var}/service_port_mode"), &mode_line)?;
            }
            crate::install::atomic_write_0600(
                &format!("{var}/qwenpaw-log-level"),
                &format!("{level}\n"),
            )
        })
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| format!("写入配置失败: {error}"))?;
        if installed && restart {
            spawn_healthy(core, plan.clone()).await?;
        }
        let ui = core.ui_config_file.clone();
        tokio::task::spawn_blocking(move || {
            crate::desktop::sync_main_entry(Path::new(&ui), installed)
        })
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| format!("桌面入口同步失败: {error}"))?;
        let transaction = Arc::clone(&transaction);
        tokio::task::spawn_blocking(move || transaction.commit())
            .await
            .map_err(|error| error.to_string())?
            .map_err(|error| format!("提交配置事务失败: {error}"))?;
        Ok::<(), String>(())
    }
    .await;

    let result = match result {
        Ok(()) => {
            let mut message: String = if !restart {
                "配置已同步,无需重启"
            } else if installed {
                "配置已更新,内核健康检查通过"
            } else {
                "配置已保存,内核尚未安装"
            }
            .into();
            if restart && installed && new_port != 0 && core.kernel.port() != new_port {
                let actual = core.kernel.port();
                message = format!(
                    "{message}；指定端口 {new_port} 已被占用，已自动回退到空闲端口 {actual}"
                );
            }
            Ok(message)
        }
        Err(error) => {
            if restart {
                core.kernel.stop().await;
            }
            let rollback = tokio::task::spawn_blocking(move || transaction.rollback())
                .await
                .map_err(|error| error.to_string())
                .and_then(|result| result.map_err(|error| error.to_string()));
            match rollback {
                Err(rollback_error) => {
                    core.kernel.stop().await;
                    let reason = format!("{error}; 配置恢复失败: {rollback_error}");
                    core.install.block_recovery(reason.clone());
                    Err(reason)
                }
                Ok(()) => {
                    core.kernel.set_port(old_port);
                    let _ = core.kernel.set_log_level(&old_level);
                    let restored = if installed && restart && !core.kernel.shutting_down() {
                        spawn_healthy(core, plan.clone()).await
                    } else {
                        Ok(())
                    };
                    match restored {
                        Ok(()) => Err(format!("{error}; 已恢复原配置")),
                        Err(restore_error) => Err(format!(
                            "{error}; 原配置已恢复,但旧内核未就绪: {restore_error}"
                        )),
                    }
                }
            }
        }
    }
    .map_err(failed);
    outcome(result, true, restart)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        events::Events,
        install::InstallState,
        kernel::{KernelConfig, KernelManager},
        management::ManagementCore,
    };
    use std::{path::PathBuf, sync::Arc};

    fn fixture(
        name: &str,
        fail_start: bool,
    ) -> (
        PathBuf,
        ManagementCore,
        crate::api::test_support::TestServer,
    ) {
        let root = std::env::temp_dir().join(format!(
            "qwenpaw-settings-core-{name}-{}",
            std::process::id()
        ));
        let home = root.join("home");
        let var = root.join("var");
        std::fs::create_dir_all(home.join("venv/bin")).unwrap();
        std::fs::create_dir_all(&var).unwrap();
        let script = if fail_start {
            "#!/usr/bin/python3\nimport sys\nif '-c' in sys.argv: print('2.3.0'); sys.exit(0)\nsys.exit(1)\n"
        } else {
            "#!/usr/bin/python3\nimport sys, time\nif '-c' in sys.argv: print('2.3.0'); sys.exit(0)\ntime.sleep(3600)\n"
        };
        let python = home.join("venv/bin/python3");
        std::fs::write(&python, script).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&python, std::fs::Permissions::from_mode(0o755)).unwrap();
        let port = crate::api::test_support::free_port();
        let server = crate::api::test_support::serve_reserved_port(port);
        let ui = root.join("ui-config");
        std::fs::write(&ui, format!(r#"{{".url":{{"qwenpaw.main":{{"port":"{port}","noDisplay":false}},"qwenpaw.console":{{"port":"15666"}}}}}}"#)).unwrap();
        std::fs::write(var.join("service_port"), format!("{port}\n")).unwrap();
        std::fs::write(var.join("qwenpaw-log-level"), "info\n").unwrap();
        let kernel_log = var.join("kernel.log").to_string_lossy().into_owned();
        let core = ManagementCore {
            kernel: Arc::new(KernelManager::new(
                KernelConfig {
                    venv_dir: home.join("venv").to_string_lossy().into_owned(),
                    pid_file: var.join("kernel.pid").to_string_lossy().into_owned(),
                    log_file: kernel_log.clone(),
                    share_dir: root.to_string_lossy().into_owned(),
                    etc_dir: root.to_string_lossy().into_owned(),
                    log_level: "info".into(),
                },
                port,
            )),
            install: InstallState::new(Arc::new(|_| {}), Arc::new(|| Ok(0))),
            events: Events::new(),
            var_dir: var.to_string_lossy().into_owned(),
            home_dir: home.to_string_lossy().into_owned(),
            share_dir: root.to_string_lossy().into_owned(),
            etc_dir: root.to_string_lossy().into_owned(),
            ui_config_file: ui.to_string_lossy().into_owned(),
            kernel_log,
            operations: Arc::new(tokio::sync::Mutex::new(())),
            supervisor_port: crate::api::test_support::free_port_other_than(port),
        };
        (root, core, server)
    }

    #[tokio::test]
    async fn batch_settings_commit_after_real_health_check() {
        let (root, core, _old_server) = fixture("success", false);
        let _kernel = crate::api::test_support::KernelGuard(Arc::clone(&core.kernel));
        let port = crate::api::test_support::free_port();
        let _new_server = crate::api::test_support::serve_reserved_port(port);
        let patch = SettingsPatch {
            port: Some(port),
            log_level: Some("debug".into()),
        };
        patch.validate(core.supervisor_port).unwrap();
        let applied = apply(&core, patch).await;
        assert!(applied.notify_observers);
        applied.result.unwrap();
        assert_eq!(core.kernel.port(), port);
        assert_eq!(core.kernel.log_level(), "debug");
        assert_eq!(
            std::fs::read_to_string(root.join("var/service_port")).unwrap(),
            format!("{port}\n")
        );
        assert_eq!(
            std::fs::read_to_string(root.join("var/qwenpaw-log-level")).unwrap(),
            "debug\n"
        );
        let ui: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&core.ui_config_file).unwrap()).unwrap();
        assert!(ui[".url"]["qwenpaw.main"].get("port").is_none());
        assert_eq!(ui[".url"]["qwenpaw.main"]["url"], "/app/qwenpaw/web/");
        assert_eq!(ui[".url"]["qwenpaw.main"]["gatewaySocket"], "app.sock");
        assert_eq!(ui[".url"]["qwenpaw.console"]["port"], "15666");
        assert!(!root.join("var/settings-transaction.json").exists());
        core.kernel.stop().await;
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn failed_restart_restores_files_and_memory_together() {
        use std::os::unix::fs::PermissionsExt;

        let (root, core, _old_server) = fixture("failure", true);
        let _kernel = crate::api::test_support::KernelGuard(Arc::clone(&core.kernel));
        let old_port = core.kernel.port();
        let old_ui = std::fs::read(&core.ui_config_file).unwrap();
        let files = [
            (root.join("var/service_port"), 0o640),
            (root.join("var/qwenpaw-log-level"), 0o600),
            (PathBuf::from(&core.ui_config_file), 0o644),
        ];
        for (path, mode) in &files {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(*mode)).unwrap();
        }
        let new_port = crate::api::test_support::free_port_other_than(old_port);
        let new_server = crate::api::test_support::serve_reserved_port(new_port);
        drop(new_server);
        let patch = SettingsPatch {
            port: Some(new_port),
            log_level: Some("debug".into()),
        };
        let applied = apply(&core, patch).await;
        assert!(applied.result.is_err());
        assert!(applied.notify_observers);
        assert_eq!(core.kernel.port(), old_port);
        assert_eq!(core.kernel.log_level(), "info");
        assert_eq!(
            std::fs::read_to_string(root.join("var/service_port")).unwrap(),
            format!("{old_port}\n")
        );
        assert_eq!(
            std::fs::read_to_string(root.join("var/qwenpaw-log-level")).unwrap(),
            "info\n"
        );
        assert_eq!(std::fs::read(&core.ui_config_file).unwrap(), old_ui);
        for (path, mode) in files {
            assert_eq!(
                std::fs::metadata(path).unwrap().permissions().mode() & 0o777,
                mode
            );
        }
        assert!(!root.join("var/settings-transaction.json").exists());
        core.kernel.stop().await;
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn unchanged_settings_do_not_restart_a_running_kernel() {
        let (root, core, _server) = fixture("unchanged", false);
        let _kernel = crate::api::test_support::KernelGuard(Arc::clone(&core.kernel));
        let before = core.kernel.spawn().unwrap();
        assert!(core.kernel.wait_healthy(Duration::from_secs(3)).is_ok());
        let outcome = apply(
            &core,
            SettingsPatch {
                port: Some(core.kernel.port()),
                log_level: Some("info".into()),
            },
        )
        .await;
        assert!(outcome.result.is_ok());
        assert!(outcome.notify_observers);
        let after = core.kernel.status_now().pid;
        core.kernel.stop().await;
        std::fs::remove_dir_all(root).unwrap();
        assert_eq!(before, after);
    }

    #[tokio::test]
    async fn empty_patch_does_not_notify_observers() {
        let (root, core, _server) = fixture("empty", false);
        let outcome = apply(&core, SettingsPatch::default()).await;
        assert_eq!(outcome.result.unwrap(), "配置未更改");
        assert!(!outcome.notify_observers);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn failed_restart_after_dynamic_allocation_restores_actual_file_and_memory_port() {
        let (root, core, _old_server) = fixture("dynamic-rollback", true);
        let _kernel = crate::api::test_support::KernelGuard(Arc::clone(&core.kernel));
        core.kernel.set_port(0);
        std::fs::write(root.join("var/service_port"), "0\n").unwrap();
        core.kernel.spawn().unwrap();
        let dynamic_old = core.kernel.port();
        assert!(dynamic_old >= 1024);
        assert_eq!(
            std::fs::read_to_string(root.join("var/service_port")).unwrap(),
            "0\n"
        );
        assert_eq!(
            std::fs::read_to_string(root.join("var/kernel_port_actual")).unwrap(),
            format!("{dynamic_old}\n")
        );

        let target = crate::api::test_support::free_port_other_than(dynamic_old);
        let applied = apply(
            &core,
            SettingsPatch {
                port: Some(target),
                log_level: None,
            },
        )
        .await;
        assert!(applied.result.is_err());
        assert_eq!(core.kernel.port(), dynamic_old);
        assert_eq!(
            std::fs::read_to_string(root.join("var/service_port")).unwrap(),
            "0\n"
        );
        assert_eq!(
            std::fs::read_to_string(root.join("var/kernel_port_actual")).unwrap(),
            format!("{dynamic_old}\n")
        );
        core.kernel.stop().await;
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn auto_preference_stays_zero_and_records_actual_runtime_port() {
        let (root, core, _server) = fixture("auto-pref", false);
        let python = root.join("home/venv/bin/python3");
        std::fs::write(
            &python,
            "#!/usr/bin/python3\nimport sys\nfrom http.server import BaseHTTPRequestHandler, HTTPServer\nif '-c' in sys.argv:\n    print('2.3.0'); sys.exit(0)\nport = int(sys.argv[sys.argv.index('--port') + 1])\nclass H(BaseHTTPRequestHandler):\n    def do_GET(self):\n        body = b'{\"version\":\"2.3.0\",\"fnos_core_ready\":true}'\n        self.send_response(200); self.send_header('Content-Length', str(len(body))); self.end_headers(); self.wfile.write(body)\n    def log_message(self, *a):\n        pass\nHTTPServer(('127.0.0.1', port), H).serve_forever()\n",
        )
        .unwrap();
        let _kernel = crate::api::test_support::KernelGuard(Arc::clone(&core.kernel));
        let applied = apply(
            &core,
            SettingsPatch {
                port: Some(0),
                log_level: None,
            },
        )
        .await;
        applied.result.unwrap();
        let actual = core.kernel.port();
        assert!(
            actual >= 1024,
            "kernel did not pick an actual dynamic port: {actual}"
        );
        assert_eq!(core.kernel.status_now().port, actual);
        assert_eq!(
            std::fs::read_to_string(root.join("var/service_port")).unwrap(),
            "0\n",
            "auto preference must remain 0 rather than being overwritten by runtime port"
        );
        assert_eq!(
            std::fs::read_to_string(root.join("var/kernel_port_actual")).unwrap(),
            format!("{actual}\n")
        );
        assert_eq!(
            std::fs::read_to_string(root.join("var/service_port_mode")).unwrap(),
            "auto:0\n"
        );
        core.kernel.stop().await;
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn shared_port_validation_splits_range_manager_and_kernel_conflicts() {
        let sup = 19301u16;
        let kern = 19302u16;
        let range = validate_port(80, sup, PortUsage::Kernel, kern).unwrap_err();
        assert_eq!(range.code, INVALID_PORT_RANGE_CODE);
        assert!(range.message().contains("端口 80 超出有效范围"));
        assert!(!range.message().contains('('));

        let manager = validate_port(sup.into(), sup, PortUsage::Kernel, kern).unwrap_err();
        assert_eq!(manager.code, SUPERVISOR_PORT_IN_USE_CODE);
        assert_eq!(
            manager.message(),
            format!("端口 {sup} 已被管理控制台占用，请改用 0 或空闲端口")
        );

        let kernel = validate_port(kern.into(), sup, PortUsage::WebProxy, kern).unwrap_err();
        assert_eq!(kernel.code, KERNEL_PORT_IN_USE_CODE);
        assert!(kernel
            .message()
            .contains(&format!("端口 {kern} 已被 QwenPaw 内核占用")));

        assert_eq!(validate_port(0, sup, PortUsage::WebProxy, kern), Ok(0));
        assert_eq!(
            validate_port(kern.into(), sup, PortUsage::Kernel, kern),
            Ok(kern)
        );
        assert!(validate_port_text(" 19303", sup, PortUsage::Kernel, kern).is_err());
        assert!(validate_port_text("+19303", sup, PortUsage::Kernel, kern).is_err());
    }

    #[test]
    fn settings_reject_reserved_ports_and_unknown_log_levels() {
        assert!(SettingsPatch {
            port: Some(0),
            log_level: None
        }
        .validate(18091)
        .is_ok());
        for port in [80, 18091] {
            assert!(SettingsPatch {
                port: Some(port),
                log_level: None
            }
            .validate(18091)
            .is_err());
        }
        assert!(SettingsPatch {
            port: None,
            log_level: Some("verbose".into())
        }
        .validate(18091)
        .is_err());
        for port in [19090, 19091] {
            assert!(SettingsPatch {
                port: Some(port),
                log_level: None
            }
            .validate(18091)
            .is_ok());
        }
    }
}
