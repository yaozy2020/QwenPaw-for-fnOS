//! 路径解析:TRIM_* 注入优先(官方规范),否则回退 fnOS 应用目录约定。
//! 运行时自产文件统一挂 var_dir 之下;生命周期锁也置于其中,确保应用用户可创建并持有互斥锁。

use std::{
    env,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug)]
pub struct Config {
    pub var_dir: String,
    pub etc_dir: String,
    pub home_dir: String,
    pub share_dir: String,
    pub ui_config_file: String,
    pub supervisor_binary: PathBuf,
    pub kernel_venv: String,
    pub kernel_pid_file: String,
    pub kernel_log: String,
    pub kernel_port: u16,
    pub web_proxy_port: Option<u16>,
    pub kernel_log_level: String,
    pub token_file: String,
    pub supervisor_pid_file: String,
    pub supervisor_log: String,
    pub listen_port: u16,
    pub auto_start: bool,
    pub gateway_socket: Option<PathBuf>,
}

#[derive(Default)]
struct ConfigValues {
    var_dir: Option<String>,
    etc_dir: Option<String>,
    home_dir: Option<String>,
    data_share_paths: Option<String>,
    service_port_file: Option<String>,
    service_port_mode: Option<String>,
    web_proxy_port: Option<String>,
    kernel_log_level_file: Option<String>,
    supervisor_port: Option<String>,
    auto_start: Option<String>,
    app_dest: Option<String>,
    gateway_socket: Option<PathBuf>,
}

fn value_or(value: Option<&str>, fallback: &str) -> String {
    match value {
        Some(value) if !value.trim().is_empty() => value.to_string(),
        _ => fallback.to_string(),
    }
}

const LEGACY_DEFAULT_PORT: u16 = 18091;

pub fn supervisor_port_path(var_dir: &str) -> PathBuf {
    Path::new(var_dir).join("supervisor-port")
}

fn read_valid_port(path: &Path) -> Option<u16> {
    std::fs::read_to_string(path)
        .ok()?
        .trim()
        .parse::<u16>()
        .ok()
        .filter(|port| (1024..=65535).contains(port))
}

pub fn current_listen_port(cfg: &Config) -> u16 {
    read_valid_port(&supervisor_port_path(&cfg.var_dir)).unwrap_or(cfg.listen_port)
}

pub fn service_port_path(var_dir: &str) -> PathBuf {
    Path::new(var_dir).join("service_port")
}

pub fn service_port_mode_path(var_dir: &str) -> PathBuf {
    Path::new(var_dir).join("service_port_mode")
}

pub fn kernel_port_actual_path(var_dir: &str) -> PathBuf {
    Path::new(var_dir).join("kernel_port_actual")
}

fn first_line_compact(value: &str) -> String {
    value
        .lines()
        .next()
        .unwrap_or("")
        .chars()
        .filter(|character| !character.is_ascii_whitespace())
        .collect()
}

fn raw_service_port_value(raw_port: Option<&str>) -> Option<u16> {
    raw_port
        .map(first_line_compact)
        .and_then(|value| value.parse::<u16>().ok())
        .filter(|port| *port == 0 || (1024..=65535).contains(port))
}

pub fn kernel_port_preference_from(raw_port: Option<&str>, raw_mode: Option<&str>) -> u16 {
    let port = raw_service_port_value(raw_port).unwrap_or(0);
    if port == LEGACY_DEFAULT_PORT {
        let proven_fixed = raw_mode
            .and_then(|mode| mode.trim().strip_prefix("fixed:"))
            .and_then(|value| value.parse::<u16>().ok())
            == Some(LEGACY_DEFAULT_PORT);
        if !proven_fixed {
            return 0;
        }
    }
    port
}

pub fn kernel_port_preference(var_dir: &str) -> u16 {
    let raw_port = std::fs::read_to_string(service_port_path(var_dir)).ok();
    let raw_mode = std::fs::read_to_string(service_port_mode_path(var_dir)).ok();
    kernel_port_preference_from(raw_port.as_deref(), raw_mode.as_deref())
}

pub fn migrate_legacy_kernel_port_preference(var_dir: &str) -> std::io::Result<bool> {
    let raw_port = std::fs::read_to_string(service_port_path(var_dir)).ok();
    let raw_mode = std::fs::read_to_string(service_port_mode_path(var_dir)).ok();
    if raw_service_port_value(raw_port.as_deref()) != Some(LEGACY_DEFAULT_PORT)
        || kernel_port_preference_from(raw_port.as_deref(), raw_mode.as_deref()) != 0
    {
        return Ok(false);
    }
    crate::install::atomic_write_0600(&service_port_path(var_dir).to_string_lossy(), "0\n")?;
    crate::install::atomic_write_0600(
        &service_port_mode_path(var_dir).to_string_lossy(),
        "auto:0\n",
    )?;
    Ok(true)
}

pub fn kernel_runtime_port_hint(cfg: &Config) -> u16 {
    read_valid_port(&kernel_port_actual_path(&cfg.var_dir)).unwrap_or(cfg.kernel_port)
}

pub fn parse_supervisor_port_request(raw: Option<&str>) -> Result<u16, String> {
    let Some(raw) = raw else {
        return Ok(0);
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "0" {
        return Ok(0);
    }
    if trimmed.bytes().all(|byte| byte.is_ascii_digit()) {
        if let Ok(port) = trimmed.parse::<u16>() {
            if (1024..=65535).contains(&port) {
                return Ok(port);
            }
        }
    }
    Err(format!(
        "[Supervisor] 显式 SUPERVISOR_PORT={raw} 无效：仅支持缺省、空或 0（动态自动分配）或 1024–65535（固定端口），拒绝静默回退并失败关闭"
    ))
}

fn parse_port(value: Option<&str>, fallback: u16) -> u16 {
    value
        .and_then(|value| value.trim().parse().ok())
        .filter(|&value| (1024..=65535).contains(&value))
        .unwrap_or(fallback)
}

fn resolve_gateway_socket(explicit: Option<PathBuf>, app_dest: Option<&str>) -> Option<PathBuf> {
    explicit.or_else(|| {
        app_dest
            .filter(|path| !path.is_empty())
            .map(|path| PathBuf::from(path).join("app.sock"))
    })
}

fn target_supervisor_binary(app_dest: &str) -> PathBuf {
    PathBuf::from(app_dest).join("bin/qwenpaw-supervisor")
}

fn parse_kernel_log_level(contents: Option<&str>) -> String {
    const ALLOWED: [&str; 6] = ["critical", "error", "warning", "info", "debug", "trace"];
    contents
        .map(str::trim)
        .map(str::to_lowercase)
        .filter(|value| ALLOWED.contains(&value.as_str()))
        .unwrap_or_else(|| "info".to_string())
}

fn parse_config(values: ConfigValues) -> (Config, Option<String>) {
    let var_dir = value_or(values.var_dir.as_deref(), "/var/apps/qwenpaw/var");
    let etc_dir = value_or(values.etc_dir.as_deref(), "/var/apps/qwenpaw/etc");
    let home_dir = value_or(values.home_dir.as_deref(), "/var/apps/qwenpaw/home");
    let first_share = values
        .data_share_paths
        .as_deref()
        .unwrap_or_default()
        .split(':')
        .find(|path| !path.trim().is_empty());
    let share_dir = first_share.map_or_else(
        || "/var/apps/qwenpaw/shares/qwenpaw/.qwenpaw".to_string(),
        |path| format!("{}/.qwenpaw", path.trim_end_matches('/')),
    );

    let configured_kernel_port = kernel_port_preference_from(
        values.service_port_file.as_deref(),
        values.service_port_mode.as_deref(),
    );
    let listen_port = parse_supervisor_port_request(values.supervisor_port.as_deref()).unwrap_or(0);
    let (kernel_port, warning) = if listen_port != 0 && configured_kernel_port == listen_port {
        (
            0,
            Some(format!(
                "[Supervisor] service_port({configured_kernel_port}) 与监督者监听端口冲突，启动内核时自动分配"
            )),
        )
    } else {
        (configured_kernel_port, None)
    };
    let app_dest = value_or(values.app_dest.as_deref(), "/var/apps/qwenpaw/target");
    let gateway_socket = resolve_gateway_socket(values.gateway_socket, values.app_dest.as_deref());

    (
        Config {
            var_dir: var_dir.clone(),
            etc_dir,
            home_dir: home_dir.clone(),
            share_dir,
            ui_config_file: format!("{app_dest}/ui/config"),
            supervisor_binary: target_supervisor_binary(&app_dest),
            kernel_venv: format!("{home_dir}/venv"),
            kernel_pid_file: format!("{var_dir}/kernel.pid"),
            kernel_log: format!("{var_dir}/qwenpaw.log"),
            kernel_port,
            web_proxy_port: match values.web_proxy_port.as_deref().map(str::trim) {
                Some("off") => None,
                Some(value) => Some(parse_port(Some(value), 0)),
                None => Some(0),
            },
            kernel_log_level: parse_kernel_log_level(values.kernel_log_level_file.as_deref()),
            token_file: format!("{var_dir}/supervisor-token"),
            supervisor_pid_file: format!("{var_dir}/supervisor.pid"),
            supervisor_log: format!("{var_dir}/supervisor.log"),
            listen_port,
            auto_start: values.auto_start.as_deref().unwrap_or_default() != "0",
            gateway_socket,
        },
        warning,
    )
}

impl Config {
    pub fn stable_helper_binary(&self) -> PathBuf {
        let package_root = self
            .supervisor_binary
            .parent()
            .and_then(Path::parent)
            .and_then(Path::parent)
            .unwrap_or_else(|| Path::new("/var/apps/qwenpaw"));
        package_root.join("cmd/qwenpaw-supervisor")
    }

    pub fn load() -> Self {
        let raw_var_dir = env::var("TRIM_PKGVAR").ok();
        let effective_var_dir = value_or(raw_var_dir.as_deref(), "/var/apps/qwenpaw/var");
        let values = ConfigValues {
            var_dir: raw_var_dir,
            etc_dir: env::var("TRIM_PKGETC").ok(),
            home_dir: env::var("TRIM_PKGHOME").ok(),
            data_share_paths: env::var("TRIM_DATA_SHARE_PATHS").ok(),
            service_port_file: std::fs::read_to_string(service_port_path(&effective_var_dir)).ok(),
            service_port_mode: std::fs::read_to_string(service_port_mode_path(&effective_var_dir))
                .ok(),
            web_proxy_port: env::var("QWENPAW_WEB_PROXY_PORT")
                .ok()
                .or_else(|| {
                    std::fs::read_to_string(
                        PathBuf::from(&effective_var_dir).join("web_proxy_port"),
                    )
                    .ok()
                })
                .or_else(|| Some("0".into())),
            kernel_log_level_file: Some(load_kernel_log_level(&effective_var_dir)),
            supervisor_port: env::var("SUPERVISOR_PORT").ok(),
            auto_start: env::var("SUPERVISOR_AUTOSTART").ok(),
            app_dest: env::var("TRIM_APPDEST").ok(),
            gateway_socket: env::var_os("QWENPAW_GATEWAY_SOCKET").map(PathBuf::from),
        };
        if let Err(message) = parse_supervisor_port_request(values.supervisor_port.as_deref()) {
            eprintln!("{message}");
            std::process::exit(2);
        }
        let (config, warning) = parse_config(values);
        if let Some(warning) = warning {
            eprintln!("{warning}");
        }
        config
    }
}

/// 内核日志级别:向导(wizard/install 与 wizard/config 均收集 wizard_log_level)
/// 经生命周期回调落盘到 {var_dir}/qwenpaw-log-level,监督者启动时读取。
/// 白名单与上游 app_cmd.py `--log-level` 的 click.Choice 完全一致 —— 该值会
/// 进入内核 argv,必须收敛取值;非法/缺失一律回退 info(宁缺勿滥,不猜)。
pub fn load_kernel_log_level(var_dir: &str) -> String {
    let contents = std::fs::read_to_string(format!("{var_dir}/qwenpaw-log-level")).ok();
    parse_kernel_log_level(contents.as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gateway_socket_prefers_explicit_then_app_dest_and_stays_disabled() {
        assert_eq!(
            resolve_gateway_socket(
                Some("/run/explicit.sock".into()),
                Some("/srv/qwenpaw/target")
            ),
            Some(PathBuf::from("/run/explicit.sock"))
        );
        assert_eq!(
            resolve_gateway_socket(None, Some("/srv/qwenpaw/target")),
            Some(PathBuf::from("/srv/qwenpaw/target/app.sock"))
        );
        assert_eq!(resolve_gateway_socket(None, None), None);
        assert_eq!(resolve_gateway_socket(None, Some("")), None);
    }

    #[test]
    fn config_parser_is_pure_and_pins_manager_to_installed_target_binary() {
        let (config, warning) = parse_config(ConfigValues {
            var_dir: Some("/tmp/qwenpaw/var".into()),
            etc_dir: Some("/tmp/qwenpaw/etc".into()),
            home_dir: Some("/tmp/qwenpaw/home".into()),
            data_share_paths: Some(":/tmp/qwenpaw/share/:/unused".into()),
            service_port_file: Some("18088\n".into()),
            service_port_mode: None,
            web_proxy_port: None,
            kernel_log_level_file: Some(" DEBUG \n".into()),
            supervisor_port: Some("19090".into()),
            auto_start: Some("0".into()),
            app_dest: Some("/tmp/qwenpaw/target".into()),
            gateway_socket: Some("/run/qwenpaw.sock".into()),
        });

        assert_eq!(
            config.supervisor_binary,
            PathBuf::from("/tmp/qwenpaw/target/bin/qwenpaw-supervisor")
        );
        assert_eq!(
            config.stable_helper_binary(),
            PathBuf::from("/tmp/qwenpaw/cmd/qwenpaw-supervisor")
        );
        assert_eq!(config.kernel_port, 18088);
        assert_eq!(config.kernel_log_level, "debug");
        assert_eq!(config.share_dir, "/tmp/qwenpaw/share/.qwenpaw");
        assert_eq!(
            config.gateway_socket,
            Some(PathBuf::from("/run/qwenpaw.sock"))
        );
        assert!(!config.auto_start);
        assert!(warning.is_none());

        let (conflicting, warning) = parse_config(ConfigValues {
            service_port_file: Some("18088".into()),
            supervisor_port: Some("18088".into()),
            ..ConfigValues::default()
        });
        assert_eq!(conflicting.kernel_port, 0);
        assert!(warning.unwrap().contains("自动分配"));
        assert_eq!(
            conflicting.supervisor_binary,
            PathBuf::from("/var/apps/qwenpaw/target/bin/qwenpaw-supervisor")
        );
    }

    #[test]
    fn kernel_port_defaults_to_auto_and_preserves_fixed_choices() {
        assert_eq!(parse_config(ConfigValues::default()).0.kernel_port, 0);
        for (configured, expected) in [("0", 0), ("18088", 18088), ("19090", 19090)] {
            let (config, _) = parse_config(ConfigValues {
                service_port_file: Some(configured.into()),
                ..ConfigValues::default()
            });
            assert_eq!(config.kernel_port, expected);
        }
    }

    #[test]
    fn previously_retired_ports_are_accepted_by_listener_config() {
        for allowed in [19090, 19091] {
            let (config, _) = parse_config(ConfigValues {
                service_port_file: Some(allowed.to_string()),
                supervisor_port: Some(allowed.to_string()),
                web_proxy_port: Some(allowed.to_string()),
                ..ConfigValues::default()
            });
            assert_eq!(config.listen_port, allowed);
            assert_eq!(config.kernel_port, 0);
            assert_eq!(config.web_proxy_port, Some(allowed));
        }
        assert_eq!(parse_config(ConfigValues::default()).0.listen_port, 0);
    }

    #[test]
    fn supervisor_port_request_distinguishes_auto_fixed_and_invalid() {
        for auto in [None, Some(""), Some("  "), Some("0")] {
            assert_eq!(parse_supervisor_port_request(auto), Ok(0), "{auto:?}");
        }
        assert_eq!(parse_supervisor_port_request(Some("1024")), Ok(1024));
        assert_eq!(parse_supervisor_port_request(Some("65535")), Ok(65535));
        assert_eq!(parse_supervisor_port_request(Some(" 19090 ")), Ok(19090));
        for invalid in ["1", "80", "1023", "65536", "70000", "abc", "-1", "19090x"] {
            let err = parse_supervisor_port_request(Some(invalid)).unwrap_err();
            assert!(
                err.contains(invalid) && err.contains("无效") && err.contains("1024–65535"),
                "{err}"
            );
        }
    }

    #[test]
    fn management_port_defaults_to_dynamic_and_zero_kernel_does_not_false_conflict() {
        let (default_config, default_warning) = parse_config(ConfigValues::default());
        assert_eq!(default_config.listen_port, 0);
        assert_eq!(default_config.kernel_port, 0);
        assert!(default_warning.is_none());

        let (explicit, warning) = parse_config(ConfigValues {
            service_port_file: Some("19092".into()),
            supervisor_port: Some("19092".into()),
            ..ConfigValues::default()
        });
        assert_eq!(explicit.listen_port, 19092);
        assert_eq!(explicit.kernel_port, 0);
        assert!(warning.is_some());
    }

    static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn config_load_ignores_stale_persisted_management_port() {
        let _guard = ENV_LOCK.lock().unwrap_or_else(|error| error.into_inner());
        let root = std::env::temp_dir().join(format!("qwenpaw-config-port-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(supervisor_port_path(root.to_str().unwrap()), "19093\n").unwrap();

        let saved_port = env::var("SUPERVISOR_PORT").ok();
        let saved_var = env::var("TRIM_PKGVAR").ok();
        unsafe {
            env::remove_var("SUPERVISOR_PORT");
            env::set_var("TRIM_PKGVAR", &root);
        }
        let dynamic = Config::load();
        unsafe {
            env::set_var("SUPERVISOR_PORT", "19094");
        }
        let fixed = Config::load();
        unsafe {
            match saved_port {
                Some(value) => env::set_var("SUPERVISOR_PORT", value),
                None => env::remove_var("SUPERVISOR_PORT"),
            }
            match saved_var {
                Some(value) => env::set_var("TRIM_PKGVAR", value),
                None => env::remove_var("TRIM_PKGVAR"),
            }
        }
        assert_eq!(dynamic.listen_port, 0);
        assert_eq!(fixed.listen_port, 19094);
        assert_eq!(
            current_listen_port(&dynamic),
            19093,
            "runtime lookup still reads the recorded actual bound port"
        );
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn config_load_ignores_trim_service_port_and_self_heals_unproven_18091() {
        let _guard = ENV_LOCK.lock().unwrap_or_else(|error| error.into_inner());
        let root = std::env::temp_dir().join(format!("qwenpaw-kernel-pref-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let var = root.to_str().unwrap();
        std::fs::write(service_port_path(var), "18091\n").unwrap();

        let saved_trim = env::var("TRIM_SERVICE_PORT").ok();
        let saved_var = env::var("TRIM_PKGVAR").ok();
        let saved_sup = env::var("SUPERVISOR_PORT").ok();
        unsafe {
            env::set_var("TRIM_PKGVAR", var);
            env::set_var("TRIM_SERVICE_PORT", "18091");
            env::remove_var("SUPERVISOR_PORT");
        }
        let polluted = Config::load();
        let migrated = migrate_legacy_kernel_port_preference(var);
        let file_after_migration = std::fs::read_to_string(service_port_path(var)).unwrap();

        unsafe {
            env::set_var("TRIM_SERVICE_PORT", "18091");
        }
        std::fs::remove_file(service_port_path(var)).ok();
        let env_only = Config::load().kernel_port;

        std::fs::write(service_port_path(var), "18091\n").unwrap();
        std::fs::write(service_port_mode_path(var), "fixed:18091\n").unwrap();
        let explicit_18091 = Config::load().kernel_port;

        unsafe {
            match saved_trim {
                Some(value) => env::set_var("TRIM_SERVICE_PORT", value),
                None => env::remove_var("TRIM_SERVICE_PORT"),
            }
            match saved_var {
                Some(value) => env::set_var("TRIM_PKGVAR", value),
                None => env::remove_var("TRIM_PKGVAR"),
            }
            match saved_sup {
                Some(value) => env::set_var("SUPERVISOR_PORT", value),
                None => env::remove_var("SUPERVISOR_PORT"),
            }
        }
        std::fs::remove_dir_all(&root).ok();

        assert_eq!(
            polluted.kernel_port, 0,
            "unproven legacy 18091 must migrate to auto"
        );
        assert!(migrated.unwrap());
        assert_eq!(file_after_migration, "0\n");
        assert_eq!(
            env_only, 0,
            "TRIM_SERVICE_PORT must not be a kernel port source"
        );
        assert_eq!(
            explicit_18091, 18091,
            "proven explicit fixed 18091 is preserved in config"
        );
    }

    #[test]
    fn web_proxy_port_defaults_to_auto_and_off_disables_it() {
        let parse_web_proxy_port = |value: Option<&str>| {
            parse_config(ConfigValues {
                web_proxy_port: value.map(str::to_owned),
                ..ConfigValues::default()
            })
            .0
            .web_proxy_port
        };

        assert_eq!(parse_web_proxy_port(None), Some(0));
        assert_eq!(parse_web_proxy_port(Some("0")), Some(0));
        assert_eq!(parse_web_proxy_port(Some("off")), None);
        assert_eq!(parse_web_proxy_port(Some("18089")), Some(18089));
        assert_eq!(parse_web_proxy_port(Some("invalid")), Some(0));
    }

    #[test]
    fn production_main_entry_uses_persisted_web_proxy_port_when_not_overridden() {
        if std::env::var_os("QWENPAW_TEST_CONFIG_CHILD").is_some() {
            assert_eq!(Config::load().web_proxy_port, Some(23456));
            return;
        }

        use std::os::unix::fs::PermissionsExt;
        let dir = crate::api::test_support::TestDir::new("config-main-persisted-web-port");
        let var = dir.0.join("var");
        let target = dir.0.join("target");
        let bin = target.join("bin");
        std::fs::create_dir_all(&var).unwrap();
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(var.join("web_proxy_port"), "23456\n").unwrap();
        let fake_supervisor = bin.join("qwenpaw-supervisor");
        std::fs::write(
            &fake_supervisor,
            "#!/bin/sh\nexec \"$QWENPAW_TEST_CONFIG_BINARY\" --exact config::tests::production_main_entry_uses_persisted_web_proxy_port_when_not_overridden --nocapture\n",
        )
        .unwrap();
        std::fs::set_permissions(&fake_supervisor, std::fs::Permissions::from_mode(0o755)).unwrap();
        let binary = std::env::current_exe().unwrap();
        let direct = std::process::Command::new(&binary)
            .args([
                "--exact",
                "config::tests::production_main_entry_uses_persisted_web_proxy_port_when_not_overridden",
                "--nocapture",
            ])
            .env("TRIM_APPDEST", &target)
            .env("TRIM_PKGVAR", &var)
            .env("QWENPAW_TEST_CONFIG_CHILD", "1")
            .env_remove("QWENPAW_WEB_PROXY_PORT")
            .output()
            .unwrap();
        assert!(
            direct.status.success(),
            "direct configuration load did not use the saved port: {}",
            String::from_utf8_lossy(&direct.stderr),
        );

        let main = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("cmd/main");
        let output = std::process::Command::new("bash")
            .arg(main)
            .arg("start")
            .env("TRIM_APPDEST", target)
            .env("TRIM_PKGVAR", var)
            .env("QWENPAW_TEST_CONFIG_CHILD", "1")
            .env("QWENPAW_TEST_CONFIG_BINARY", binary)
            .env_remove("QWENPAW_WEB_PROXY_PORT")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "main entry ignored the saved port:\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
        );
    }

    #[test]
    fn log_level_whitelist_and_fallback() {
        let dir = std::env::temp_dir().join(format!("qwenpaw-loglevel-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let set = |content: &str| std::fs::write(dir.join("qwenpaw-log-level"), content).unwrap();

        set("debug\n");
        assert_eq!(load_kernel_log_level(dir.to_str().unwrap()), "debug");
        set("  WARNING \n");
        assert_eq!(load_kernel_log_level(dir.to_str().unwrap()), "warning");
        set("verbose");
        assert_eq!(load_kernel_log_level(dir.to_str().unwrap()), "info"); // 非白名单回退
        set("");
        assert_eq!(load_kernel_log_level(dir.to_str().unwrap()), "info"); // 空内容回退
        std::fs::remove_dir_all(&dir).ok();

        // 文件不存在 → info
        assert_eq!(load_kernel_log_level("/nonexistent-var-dir"), "info");
    }
}
