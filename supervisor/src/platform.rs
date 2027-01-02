use std::{
    env,
    ffi::CString,
    fs::{self, OpenOptions},
    io::{self, Write},
    os::unix::{
        ffi::OsStrExt,
        fs::{OpenOptionsExt, PermissionsExt},
    },
    path::{Path, PathBuf},
};

use crate::{
    cli::{PlatformAction, ServiceAction},
    config::Config,
    control,
    runtime_settings::SettingsPatch,
    service,
};

pub fn run(action: PlatformAction, cfg: &Config) -> i32 {
    match action {
        PlatformAction::Configure => configure_from_environment(cfg),
        PlatformAction::ConfigInit => {
            let (output, diagnostics) = config_init(&cfg.var_dir);
            for diagnostic in diagnostics {
                eprintln!("{diagnostic}");
            }
            print!("{output}");
            0
        }
        PlatformAction::UpgradeInit => {
            if preflight_var(cfg, Lifecycle::Upgrade).is_ok() {
                if let Err(error) = service::prepare_legacy_stop(cfg) {
                    eprintln!("保留原监督者登记: {error}");
                }
            }
            print!("{}", upgrade_init(&cfg.var_dir));
            0
        }
        PlatformAction::Install => finish_operation(cfg, Lifecycle::Install),
        PlatformAction::Upgrade => finish_operation(cfg, Lifecycle::Upgrade),
        PlatformAction::Uninstall => crate::uninstall::run(cfg),
        PlatformAction::MirrorGet => {
            let (status, response) = crate::mirror::get_json(&cfg.var_dir);
            println!("{response}");
            status
        }
        PlatformAction::MirrorSet(value) => {
            let (status, response) = mirror_set(value.as_deref(), cfg);
            println!("{response}");
            status
        }
    }
}

fn finish_operation(cfg: &Config, lifecycle: Lifecycle) -> i32 {
    let label = if lifecycle == Lifecycle::Upgrade {
        "升级"
    } else {
        "安装"
    };
    let existing = match preflight_var(cfg, lifecycle) {
        Ok(existing) => existing,
        Err(error) => {
            let message = format!("QwenPaw {label}未开始：{error}");
            eprintln!("{message}");
            write_temp_error(&message, true);
            return 1;
        }
    };
    let result = match lifecycle {
        Lifecycle::Install => install_callback(cfg, existing),
        Lifecycle::Upgrade => upgrade_callback(cfg),
    };
    match result {
        Ok(()) => {
            log_message(cfg, &format!("QwenPaw {label}完成"), false);
            0
        }
        Err(error) => {
            log_message(cfg, &format!("ERROR: QwenPaw {label}失败: {error}"), true);
            1
        }
    }
}

#[derive(Clone, Copy)]
struct PlatformOwner {
    uid: libc::uid_t,
    gid: libc::gid_t,
}

#[derive(Debug, PartialEq, Eq)]
enum PinState {
    Missing,
    Exact(String),
    Invalid(String),
}

#[derive(Debug, PartialEq, Eq)]
enum RuntimePlan {
    FirstInstall,
    Keep,
    Repair(String),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Lifecycle {
    Install,
    Upgrade,
}

fn platform_handoff() -> bool {
    matches!(
        env::var("TRIM_APP_STATUS").as_deref(),
        Ok("INSTALL" | "UPGRADE")
    ) && env::var_os("TRIM_API_TOKEN").is_some_and(|token| !token.is_empty())
}

fn wizard_port_argument(wizard_port: Option<String>, stored_preference: bool) -> String {
    let raw = wizard_port.unwrap_or_default();
    if raw.trim().is_empty() && stored_preference {
        String::new()
    } else if raw.trim().is_empty() {
        "0".into()
    } else {
        raw
    }
}

fn install_wizard_patch(
    upgrading: bool,
    wizard_port: Option<String>,
    wizard_log_level: Option<String>,
    stored_preference: bool,
    supervisor_port: u16,
) -> Result<Option<crate::runtime_settings::SettingsPatch>, String> {
    if upgrading {
        // fnOS injects persisted install-wizard wizard_* values into UPGRADE callbacks even though
        // wizard/upgrade has no port or log-level items. An empty patch keeps the supervisor start
        // and handoff flow unchanged without writing stored port or log-level preferences.
        return Ok(Some(crate::runtime_settings::SettingsPatch::default()));
    }
    let port = wizard_port_argument(wizard_port, stored_preference);
    let log_level = wizard_log_level.unwrap_or_default();
    configure_patch(&port, &log_level, supervisor_port)
}

fn install_callback(cfg: &Config, existing: bool) -> Result<(), String> {
    let upgrading = env::var("TRIM_APP_STATUS").is_ok_and(|status| status == "UPGRADE");
    if upgrading {
        let pin = read_pin_state(&cfg.var_dir)?;
        if matches!(&pin, PinState::Exact(version) if platform_handoff() || crate::version::has_bundled_patch(version))
            || upgrade_patch_pending(cfg, &pin)?
        {
            log_message(cfg, "已识别内核版本钉，延至升级回调检查并启动", false);
            return Ok(());
        }
    }
    let patch = install_wizard_patch(
        upgrading,
        env::var("wizard_port").ok(),
        env::var("wizard_log_level").ok(),
        crate::config::service_port_path(&cfg.var_dir).is_file(),
        crate::config::current_listen_port(cfg),
    )?;
    if !upgrading {
        // A retained selection must never be consumed by the new install's temporary service.
        crate::project_dirs::remove_pending(Path::new(&cfg.var_dir))?;
    }
    // fnOS can call install before upgrade. A repair in either callback must
    // download from the same source, but only the final upgrade commits it.
    let upgrade_mirror = if upgrading {
        pending_upgrade_mirror(&cfg.var_dir, env!("CARGO_PKG_VERSION"))?
    } else {
        None
    };
    if upgrade_mirror.is_none() {
        let mirror_seed =
            env::var("wizard_pypi_mirror").unwrap_or_else(|_| DEFAULT_WIZARD_MIRROR.into());
        mirror_seed_if_needed(cfg, &mirror_seed)?;
    }
    service::stop_for_reinstall(cfg)
        .map_err(|error| format!("安装前停止已登记服务失败: {error}"))?;

    if service::run(ServiceAction::Status, cfg) != 0 {
        apply_platform_permissions(cfg, existing)?;
    }
    let started = configure(cfg, patch)
        .map_err(|()| "平台端口或日志设置未能通过监督者事务应用".to_string())?;
    if let Some(manager) = started.filter(|_| platform_handoff()) {
        // fnOS may renew app authorization between install_callback and main start.
        // Leave the selection for that fresh environment, including on a retained install.
        let result = run_runtime_install_flow(cfg, Lifecycle::Install, upgrade_mirror.as_deref());
        manager.finish_callback(cfg)?;
        result?;
        if !upgrading {
            stage_wizard_directory(cfg)?;
        }
        log_message(cfg, "安装服务已停止，等待飞牛正式启动应用", false);
        return Ok(());
    }
    if !upgrading {
        stage_wizard_directory(cfg)?;
    }
    run_runtime_install_flow(cfg, Lifecycle::Install, upgrade_mirror.as_deref())
}

fn stage_wizard_directory(cfg: &Config) -> Result<(), String> {
    if let Some(warning) = crate::project_dirs::stage_install_directory(
        Path::new(&cfg.var_dir),
        Path::new(&cfg.share_dir),
        env::var_os("wizard_project_dir").unwrap_or_default(),
    )? {
        log_message(cfg, &warning, false);
    }
    Ok(())
}

fn upgrade_callback(cfg: &Config) -> Result<(), String> {
    log_message(cfg, "开始升级回调", false);
    let upgrade_mirror = pending_upgrade_mirror(&cfg.var_dir, env!("CARGO_PKG_VERSION"))?;
    if cfg.auto_start && service::current_manager_ready(cfg) {
        let socket = control::socket_path(&cfg.var_dir);
        let health = control::upgrade_health(&socket)?;
        let runtime = &health["runtime"];
        if runtime["installed"] == true && runtime["running"] == false {
            let mut stopped = cfg.clone();
            stopped.auto_start = false;
            run_runtime_install_flow(&stopped, Lifecycle::Upgrade, upgrade_mirror.as_deref())?;
            return commit_upgrade_mirror(cfg, upgrade_mirror.as_deref());
        }
        if runtime["running"] == true && runtime["initialized"] == true {
            let pin = read_pin_state(&cfg.var_dir)?;
            if matches!(pin, PinState::Exact(_)) && !upgrade_pending(cfg, &pin, true)? {
                control::ensure_initialized(&socket)?;
                verify_upgraded_kernel(cfg, &socket, &health)?;
                return commit_upgrade_mirror(cfg, upgrade_mirror.as_deref());
            }
        }
    }
    if service::run(ServiceAction::Stop, cfg) != 0 {
        log_message(cfg, "ERROR: stop失败", true);
        return Err("升级前停止监督者失败".into());
    }
    log_message(cfg, "stop成功", false);

    apply_platform_permissions(cfg, true)?;
    log_message(cfg, "权限应用完成", false);

    match env::current_exe() {
        Ok(path) => log_message(
            cfg,
            &format!(
                "准备启动: current_exe={} exists={}",
                path.display(),
                path.exists()
            ),
            false,
        ),
        Err(_) => log_message(
            cfg,
            "准备启动: current_exe=<unavailable> exists=false",
            false,
        ),
    }
    let mut start = crate::child_process::service(&cfg.supervisor_binary);
    if upgrade_patch_pending(cfg, &read_pin_state(&cfg.var_dir)?).unwrap_or(true) {
        log_message(cfg, "补丁待更新，先启动管理服务，待安装事务启动内核", false);
        start.env("SUPERVISOR_AUTOSTART", "0");
    }
    let start_status = start
        .args(["service", "start"])
        .status()
        .map_err(|error| format!("升级后启动监督者失败: {error}"))?;
    if !start_status.success() {
        return Err("升级后启动监督者失败".into());
    }
    log_message(cfg, "start成功", false);

    let manager = platform_handoff()
        .then(|| service::StartedManager::after_upgrade_start(cfg))
        .transpose()?;
    log_message(cfg, "runtime flow开始", false);
    let result = run_runtime_install_flow(cfg, Lifecycle::Upgrade, upgrade_mirror.as_deref())
        .and_then(|()| commit_upgrade_mirror(cfg, upgrade_mirror.as_deref()));
    if let Some(manager) = manager {
        manager.finish_callback(cfg)?;
        log_message(cfg, "升级服务已停止，等待飞牛正式启动应用", false);
    }
    result?;
    log_message(cfg, "runtime flow完成", false);
    Ok(())
}

fn upgrade_patch_pending(cfg: &Config, pin: &PinState) -> Result<bool, String> {
    upgrade_pending(cfg, pin, false)
}

fn upgrade_pending(cfg: &Config, pin: &PinState, include_console: bool) -> Result<bool, String> {
    let PinState::Exact(version) = pin else {
        return Ok(false);
    };
    let channel = crate::install::InstallChannel::Exact(version.clone());
    let venv = Path::new(&cfg.kernel_venv);
    let record = Path::new(&cfg.var_dir).join(crate::entry_login::RECORD);
    let patch = crate::install::base_path_patch::for_channel(&channel)?;
    if let Some(patch) = patch {
        if patch.needs_apply(venv)? {
            crate::install::base_path_patch::check_entry(Some(&patch), &record)?;
            return Ok(true);
        }
        if include_console && patch.console_pending(Path::new(&cfg.var_dir), venv) {
            crate::entry_login::check_required(&record, venv)?;
            return Ok(true);
        }
    }
    crate::entry_login::check_required(&record, venv)?;
    Ok(false)
}

fn run_runtime_install_flow(
    cfg: &Config,
    lifecycle: Lifecycle,
    upgrade_mirror: Option<&str>,
) -> Result<(), String> {
    let socket = control::socket_path(&cfg.var_dir);
    let health = if lifecycle == Lifecycle::Upgrade {
        control::upgrade_health(&socket)?
    } else {
        control::runtime_health(&socket)?
    };
    let active_venv = Path::new(&cfg.kernel_venv).exists();
    let installed = runtime_is_installed(&health)?;
    let pin = read_pin_state(&cfg.var_dir)?;
    let plan = if installed {
        if lifecycle == Lifecycle::Install {
            RuntimePlan::Keep
        } else {
            let PinState::Exact(expected) = &pin else {
                return Err("无法核对已安装内核的版本钉，请在控制台确认内核版本".into());
            };
            if health["runtime"]["version"]
                .as_str()
                .and_then(crate::version::exact_version)
                .as_ref()
                != Some(expected)
            {
                return Err("运行环境版本与版本钉不一致，已暂停自动重装".into());
            }
            if upgrade_patch_pending(cfg, &pin)? {
                RuntimePlan::Repair(expected.clone())
            } else {
                RuntimePlan::Keep
            }
        }
    } else {
        let plan = runtime_plan(false, active_venv, pin)?;
        if let RuntimePlan::Repair(version) = &plan {
            if health["runtime"]["running"] == true {
                let live = running_version(&health).ok_or_else(|| {
                    "无法确认运行中内核的版本，已暂停自动重装。请在控制台检查内核状态和磁盘空间"
                        .to_string()
                })?;
                if &live == version {
                    return Ok(());
                }
                if health["runtime"]["metadata_repairable"] != true {
                    return Err("版本探测结果不确定，已暂停自动重装".into());
                }
            }
        }
        plan
    };
    match plan {
        RuntimePlan::Keep => {
            control::ensure_initialized(&socket)?;
            if lifecycle == Lifecycle::Upgrade
                && (cfg.auto_start || health["runtime"]["running"] == true)
            {
                verify_upgraded_kernel(cfg, &socket, &health)?;
            }
            Ok(())
        }
        RuntimePlan::FirstInstall => {
            let message = match lifecycle {
                Lifecycle::Install => {
                    "首次安装未提供合法版本钉；仅安装外壳，不创建 venv 或运行 pip"
                }
                Lifecycle::Upgrade => {
                    "外壳升级未检测到内核且缺少版本钉；仅升级外壳，不创建 venv 或运行 pip"
                }
            };
            log_message(cfg, message, false);
            Ok(())
        }
        RuntimePlan::Repair(version) => {
            let mirror = match upgrade_mirror {
                Some(url) => url.to_owned(),
                None => mirror_for_install(cfg)?,
            };
            let message = if installed {
                format!("保留内核版本 {version}，更新适配补丁")
            } else {
                format!("运行环境缺损，按精确版本钉 {version} 恢复")
            };
            log_message(cfg, &message, false);
            control::install_and_wait(&socket, &version, &mirror, cfg.auto_start)
        }
    }
}

fn verify_upgraded_kernel(
    cfg: &Config,
    socket: &Path,
    health: &serde_json::Value,
) -> Result<(), String> {
    use std::time::Instant;
    // Initialization may have restarted the kernel and changed its loopback port.
    let refreshed;
    let runtime = if health["runtime"]["initialized"] == true {
        &health["runtime"]
    } else {
        refreshed = control::upgrade_health(socket)?;
        &refreshed["runtime"]
    };
    if runtime["autostart_paused"] == true {
        return Err("内核自动启动已暂停，请在控制台检查后手动启动".into());
    }
    if runtime["running"] != true {
        return Err("升级后内核未运行，请检查日志与可用内存".into());
    }
    let port = runtime["port"]
        .as_u64()
        .and_then(|n| u16::try_from(n).ok())
        .filter(|p| *p > 0)
        .ok_or("无法确认升级后的内核端口")?;
    let expected = runtime["version"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or("无法确认升级后的内核版本")?;
    if let PinState::Exact(pin) = read_pin_state(&cfg.var_dir)? {
        if crate::version::exact_version(expected).as_ref() != Some(&pin) {
            return Err("运行环境版本与版本钉不一致，已暂停自动重装".into());
        }
    }
    crate::install::wait_for_version_deadline_at(
        port,
        expected,
        Instant::now() + crate::kernel::READY_TIMEOUT,
        crate::runtime::web_base_path(Path::new(&cfg.kernel_venv)),
    )
    .map_err(|error| format!("升级后内核版本检查未通过或默认 Agent 未就绪: {error}"))?;
    let final_health = control::upgrade_health(socket)?;
    let current = &final_health["runtime"];
    if current["running"] != true
        || current["pid"] != runtime["pid"]
        || current["port"] != runtime["port"]
    {
        return Err("升级检查期间内核已退出或切换".into());
    }
    Ok(())
}

fn runtime_is_installed(response: &serde_json::Value) -> Result<bool, String> {
    let runtime = response
        .get("runtime")
        .and_then(serde_json::Value::as_object)
        .ok_or_else(|| "监督者 runtime-health 响应缺少 runtime 对象".to_string())?;
    let installed = runtime
        .get("installed")
        .and_then(serde_json::Value::as_bool)
        .ok_or_else(|| "监督者 runtime-health 响应缺少 installed 状态".to_string())?;
    let version = runtime
        .get("version")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| "监督者 runtime-health 响应缺少 version".to_string())?;
    if installed && version.trim().is_empty() {
        let running_and_reachable = runtime.get("running").and_then(serde_json::Value::as_bool)
            == Some(true)
            && runtime
                .get("reachable")
                .and_then(serde_json::Value::as_bool)
                == Some(true);
        if runtime
            .get("metadata_repairable")
            .and_then(serde_json::Value::as_bool)
            == Some(true)
            || running_and_reachable
        {
            return Ok(false);
        }
        return Err("监督者报告内核已安装，但版本为空或无法可靠探测".into());
    }
    Ok(installed)
}

fn running_version(response: &serde_json::Value) -> Option<String> {
    use std::io::Read;
    use std::time::Duration;

    let runtime = &response["runtime"];
    if runtime
        .get("installed")
        .and_then(serde_json::Value::as_bool)
        != Some(true)
        || !runtime
            .get("version")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|version| version.trim().is_empty())
        || runtime.get("running").and_then(serde_json::Value::as_bool) != Some(true)
        || runtime
            .get("reachable")
            .and_then(serde_json::Value::as_bool)
            != Some(true)
    {
        return None;
    }
    let port = runtime
        .get("port")?
        .as_u64()
        .and_then(|port| u16::try_from(port).ok())
        .filter(|port| *port != 0)?;
    // 每次回调新建客户端：探针失败会阻断自动重装，不能冒复用陈旧连接的风险。
    let response = reqwest::blocking::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(1))
        .build()
        .ok()?
        .get(format!("http://127.0.0.1:{port}/api/version"))
        .send()
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    let mut body = Vec::new();
    response.take(64 * 1024 + 1).read_to_end(&mut body).ok()?;
    if body.len() > 64 * 1024 {
        return None;
    }
    let payload = serde_json::from_slice::<serde_json::Value>(&body).ok()?;
    let version = payload.get("version")?.as_str()?;
    crate::version::exact_version(version)
}

fn runtime_plan(installed: bool, active_venv: bool, pin: PinState) -> Result<RuntimePlan, String> {
    if installed {
        return Ok(RuntimePlan::Keep);
    }
    match pin {
        PinState::Exact(version) => Ok(RuntimePlan::Repair(version)),
        PinState::Invalid(reason) => Err(format!("版本钉无效，拒绝猜测内核版本: {reason}")),
        PinState::Missing if active_venv => {
            Err("运行环境缺损且没有合法精确版本钉，拒绝重装或升级内核".into())
        }
        PinState::Missing => Ok(RuntimePlan::FirstInstall),
    }
}

pub(crate) fn pinned_kernel_version(var_dir: &str) -> Option<String> {
    match read_pin_state(var_dir).ok()? {
        PinState::Exact(version) => Some(version),
        PinState::Missing | PinState::Invalid(_) => None,
    }
}

fn read_pin_state(var_dir: &str) -> Result<PinState, String> {
    let path = Path::new(var_dir).join("qwenpaw-version");
    match fs::symlink_metadata(&path) {
        Ok(metadata) if metadata.file_type().is_file() => {}
        Ok(_) => return Ok(PinState::Invalid("版本钉不是普通文件".into())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(PinState::Missing),
        Err(error) => return Err(format!("检查版本钉失败: {error}")),
    }
    let raw = fs::read_to_string(&path).map_err(|error| format!("读取版本钉失败: {error}"))?;
    let compact = raw
        .chars()
        .filter(|character| !character.is_ascii_whitespace())
        .collect::<String>();
    let version = compact
        .strip_prefix("Version:")
        .or_else(|| compact.strip_prefix("version:"))
        .unwrap_or(&compact);
    match crate::install::InstallChannel::parse(version) {
        Some(crate::install::InstallChannel::Exact(version)) => Ok(PinState::Exact(version)),
        _ => Ok(PinState::Invalid(compact)),
    }
}

const DEFAULT_WIZARD_MIRROR: &str = "tencent";
const MIRROR_MIGRATION: &str = "pip-mirror-1.8.0";

// Only this FPK changes the saved preference. A repeated callback after a
// successful upgrade must leave subsequent control-panel choices alone.
fn pending_upgrade_mirror(var_dir: &str, target: &str) -> Result<Option<String>, String> {
    if target != "1.8.0" {
        return Ok(None);
    }
    let var = Path::new(var_dir);
    if regular_record_exists(&var.join(MIRROR_MIGRATION))? {
        return Ok(None);
    }
    regular_record_exists(&var.join("pip-mirror"))?;
    crate::install::resolve_mirror("tencent").map(Some)
}

fn commit_upgrade_mirror(cfg: &Config, mirror: Option<&str>) -> Result<(), String> {
    let Some(mirror) = mirror else { return Ok(()) };
    control::submit_mirror(&control::socket_path(&cfg.var_dir), mirror)?;
    let path = Path::new(&cfg.var_dir).join(MIRROR_MIGRATION);
    crate::install::atomic_write_0600(&path.to_string_lossy(), "done\n")
        .map_err(|error| format!("记录 1.8.0 下载源切换失败: {error}"))?;
    log_message(cfg, "1.8.0 已将下载源切换到腾讯云，可在控制台更换", false);
    Ok(())
}

fn regular_record_exists(path: &Path) -> Result<bool, String> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_file() => Ok(true),
        Ok(_) => Err(format!("{} 不是普通文件，拒绝覆盖", path.display())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(format!("检查 {} 失败: {error}", path.display())),
    }
}

fn wizard_mirror_url(seed: &str) -> Result<String, String> {
    match seed {
        "official" => Ok("https://pypi.org/simple".into()),
        // The upgrade wizard's keep option only needs a default if no record exists.
        "keep" | "" => crate::install::resolve_mirror(DEFAULT_WIZARD_MIRROR),
        _ => crate::install::resolve_mirror(seed),
    }
}

fn mirror_seed_if_needed(cfg: &Config, raw_seed: &str) -> Result<(), String> {
    let path = Path::new(&cfg.var_dir).join("pip-mirror");
    if regular_record_exists(&path)? {
        return Ok(());
    }
    let resolved = wizard_mirror_url(raw_seed)?;
    crate::mirror::write(&cfg.var_dir, &resolved)
        .map_err(|error| format!("初始化 pip-mirror 失败: {error:?}"))
}

fn mirror_for_install(cfg: &Config) -> Result<String, String> {
    prepare_var_directory(cfg)?;
    let raw_seed = env::var("wizard_pypi_mirror").unwrap_or_else(|_| DEFAULT_WIZARD_MIRROR.into());
    mirror_seed_if_needed(cfg, &raw_seed)?;
    let mirror = crate::mirror::read(&cfg.var_dir)
        .map_err(|error| format!("读取 pip-mirror 失败: {error}"))?;
    let mirror = crate::install::resolve_mirror(&mirror)?;
    if let Some(remainder) = mirror.strip_prefix("http://") {
        let migrated = format!("https://{remainder}");
        crate::mirror::write(&cfg.var_dir, &migrated)
            .map_err(|error| format!("迁移历史 HTTP 下载源失败: {error:?}"))?;
        log_message(cfg, "历史 HTTP 下载源已迁移为同地址 HTTPS", false);
        return Ok(migrated);
    }
    Ok(mirror)
}

fn prepare_var_directory(cfg: &Config) -> Result<(), String> {
    let path = Path::new(&cfg.var_dir);
    fs::create_dir_all(path).map_err(|error| format!("创建应用 var 目录失败: {error}"))?;
    let metadata =
        fs::symlink_metadata(path).map_err(|error| format!("检查应用 var 目录失败: {error}"))?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err("应用 var 路径不是实际目录".into());
    }
    Ok(())
}

fn platform_owner() -> Result<Option<PlatformOwner>, String> {
    if unsafe { libc::geteuid() } != 0 {
        return Ok(None);
    }
    let username = env::var("TRIM_USERNAME")
        .ok()
        .filter(|value| !value.is_empty());
    let groupname = env::var("TRIM_GROUPNAME")
        .ok()
        .filter(|value| !value.is_empty());
    let (Some(username), Some(groupname)) = (username, groupname) else {
        return Ok(None);
    };
    let username = CString::new(username).map_err(|_| "TRIM_USERNAME 含 NUL".to_string())?;
    let groupname = CString::new(groupname).map_err(|_| "TRIM_GROUPNAME 含 NUL".to_string())?;
    let user = unsafe { libc::getpwnam(username.as_ptr()) };
    if user.is_null() {
        return Err("TRIM_USERNAME 不存在".into());
    }
    let group = unsafe { libc::getgrnam(groupname.as_ptr()) };
    if group.is_null() {
        return Err("TRIM_GROUPNAME 不存在".into());
    }
    Ok(Some(PlatformOwner {
        uid: unsafe { (*user).pw_uid },
        gid: unsafe { (*group).gr_gid },
    }))
}

fn preflight_var(cfg: &Config, lifecycle: Lifecycle) -> Result<bool, String> {
    let var = Path::new(&cfg.var_dir);
    let owner = platform_owner()?;
    if lifecycle == Lifecycle::Upgrade || env::var("TRIM_APP_STATUS").is_ok_and(|s| s == "UPGRADE")
    {
        validate_existing_var(var, owner).map_err(|error| error.to_string())?;
        return Ok(true);
    }
    let runtime = crate::runtime::RuntimeAdapter::new(
        &cfg.kernel_venv,
        &cfg.share_dir,
        &cfg.etc_dir,
        &cfg.kernel_log_level,
    );
    let retained = Path::new(&cfg.kernel_venv)
        .try_exists()
        .map_err(|e| e.to_string())?
        || runtime
            .has_initial_data()
            .map_err(|e| format!("检查已有用户数据失败: {e}"))?;
    if !retained {
        prepare_var_directory(cfg)?;
        let empty = fs::read_dir(var)
            .and_then(|mut entries| entries.next().transpose())
            .map_err(|e| format!("检查 var 目录失败: {e}"))?
            .is_none();
        if empty {
            // Only an empty, first-install root has no user ACLs to propagate into.
            set_owner(var, owner).map_err(|e| format!("初始化 var 属主失败: {e}"))?;
            fs::set_permissions(var, fs::Permissions::from_mode(0o750))
                .map_err(|e| format!("初始化 var 权限失败: {e}"))?;
            validate_existing_var(var, owner).map_err(|e| e.to_string())?;
            return Ok(false);
        }
    }
    if retained {
        normalize_retained_var(var, owner).map_err(|e| e.to_string())?;
    } else {
        validate_existing_var(var, owner).map_err(|e| e.to_string())?;
    }
    Ok(true)
}

fn normalize_retained_var(var: &Path, owner: Option<PlatformOwner>) -> io::Result<()> {
    use std::os::unix::fs::MetadataExt;

    let original_error = match validate_existing_var(var, owner) {
        Ok(()) => return Ok(()),
        Err(error) => error,
    };
    let metadata = fs::symlink_metadata(var)?;
    let expected = owner.unwrap_or_else(|| PlatformOwner {
        uid: unsafe { libc::geteuid() },
        gid: unsafe { libc::getegid() },
    });
    let platform_group_writable = metadata.is_dir()
        && !metadata.file_type().is_symlink()
        && metadata.uid() == expected.uid
        && metadata.gid() == expected.gid
        && metadata.mode() & 0o777 == 0o770;
    if !platform_group_writable {
        return Err(original_error);
    }
    // fnOS can restore this exact mode on a retained appdata root. Only narrow
    // that root after ownership validation; upgrades and other modes stay closed.
    fs::set_permissions(var, fs::Permissions::from_mode(0o750))?;
    validate_existing_var(var, owner)
}

fn validate_existing_var(var: &Path, owner: Option<PlatformOwner>) -> io::Result<()> {
    use std::os::unix::fs::MetadataExt;

    let metadata = fs::symlink_metadata(var)
        .map_err(|e| io::Error::new(e.kind(), format!("无法核验 var {}: {e}", var.display())))?;
    let expected = owner.unwrap_or_else(|| PlatformOwner {
        uid: unsafe { libc::geteuid() },
        gid: unsafe { libc::getegid() },
    });
    let mode = metadata.mode() & 0o777;
    if !metadata.is_dir()
        || metadata.uid() != expected.uid
        || metadata.gid() != expected.gid
        || mode & 0o700 != 0o700
        || mode & 0o027 != 0
    {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, format!(
            "拒绝使用 var {}（权限 {mode:04o}，属主 {}:{}）；需为实际目录、应用属主 {}:{}、权限 0700/0710/0740/0750。请管理员核对飞牛 ACL 继承，不要递归更改用户目录权限。",
            var.display(), metadata.uid(), metadata.gid(), expected.uid, expected.gid
        )));
    }
    Ok(())
}

fn apply_platform_permissions(cfg: &Config, existing_install: bool) -> Result<(), String> {
    let owner = platform_owner()?;
    if existing_install {
        return secure_upgrade_permissions(
            Path::new(&cfg.var_dir),
            Path::new(&cfg.home_dir),
            owner,
        )
        .map_err(|error| format!("设置管理文件权限失败: {error}"));
    }
    let roots = [
        (PathBuf::from(&cfg.var_dir), 0o750, 0o640, true),
        (PathBuf::from(&cfg.etc_dir), 0o755, 0o640, false),
        (PathBuf::from(&cfg.home_dir), 0o750, 0o640, false),
        // 数据分享根(TRIM_DATA_SHARE_PATHS 下的 .qwenpaw):初始化以 root
        // 运行内核 init 时会在其中创建 root 属主的 config.json 等文件,而
        // 内核以 package 用户运行 → 打开即 EACCES(真机报错)。属主必须
        // 收敛到应用用户;文件 0600/目录 0o750 与 var/home 的隐私口径一致。
        (PathBuf::from(&cfg.share_dir), 0o750, 0o600, true),
    ];
    for (path, directory_mode, file_mode, private_files) in roots {
        if path == Path::new(&cfg.var_dir) && path.exists() {
            let active_socket = control::socket_path(&cfg.var_dir);
            if active_socket.exists() && service::run(ServiceAction::Status, cfg) == 0 {
                continue;
            }
        }
        secure_tree(&path, directory_mode, file_mode, private_files, owner)
            .map_err(|error| format!("设置应用权限失败 {}: {error}", path.display()))?;
    }
    Ok(())
}

// Upgrades may replace the runtime, but must not normalize user data permissions.
// Only these supervisor-owned records (and top-level venv journals) are managed here.
fn secure_upgrade_permissions(
    var: &Path,
    home: &Path,
    owner: Option<PlatformOwner>,
) -> io::Result<()> {
    validate_existing_var(var, owner)?;
    for name in [
        "fnos-init-token",
        "supervisor-token",
        "supervisor-port",
        "service_port_mode",
        "kernel_port_actual",
        "qwenpaw-version",
        "console-addon.json",
        "console-preference.json",
        "supervisor.lock",
        ".qwenpaw-lifecycle.lock",
        "supervisor-control.sock",
        "supervisor.pid",
        "supervisor.pid.starttime",
        "kernel.pid",
        "install.pid",
        "install-project-dir",
        "shutdown-generation.json",
        "settings-transaction.json",
        "web-proxy-transaction.json",
        "auth-reset.json",
        "kernel-uninstall.json",
        "qwenpaw-config.log",
    ] {
        secure_management_file(&var.join(name), owner)?;
    }
    match fs::symlink_metadata(home) {
        Ok(metadata) if metadata.file_type().is_dir() => {
            for entry in fs::read_dir(home)? {
                let entry = entry?;
                let name = entry.file_name();
                let name = name.to_string_lossy();
                if name.starts_with(".venv.transaction.") && name.ends_with(".json") {
                    secure_management_file(&entry.path(), owner)?;
                }
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Ok(_) => return Err(io::Error::other("应用 home 路径不是实际目录")),
        Err(error) => return Err(error),
    }
    Ok(())
}

fn secure_management_file(path: &Path, owner: Option<PlatformOwner>) -> io::Result<()> {
    use std::os::unix::fs::FileTypeExt;

    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    if !metadata.file_type().is_file() && !metadata.file_type().is_socket() {
        return Err(io::Error::other(format!(
            "管理权限目标不是普通文件或 Socket: {}",
            path.display()
        )));
    }
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    set_owner(path, owner)
}

fn secure_tree(
    path: &Path,
    directory_mode: u32,
    file_mode: u32,
    private_files: bool,
    owner: Option<PlatformOwner>,
) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(_) => secure_tree_node(path, directory_mode, file_mode, private_files, owner),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

fn secure_tree_node(
    path: &Path,
    directory_mode: u32,
    file_mode: u32,
    private_files: bool,
    owner: Option<PlatformOwner>,
) -> io::Result<()> {
    secure_tree_node_with_euid(
        path,
        directory_mode,
        file_mode,
        private_files,
        owner,
        unsafe { libc::geteuid() },
    )
}

fn secure_tree_node_with_euid(
    path: &Path,
    directory_mode: u32,
    file_mode: u32,
    private_files: bool,
    owner: Option<PlatformOwner>,
    euid: libc::uid_t,
) -> io::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    if euid != 0 && std::os::unix::fs::MetadataExt::uid(&metadata) != euid {
        // package 回调不能修改其他用户所有的数据；保留原状，由 root 初始化负责权限收敛。
        return Ok(());
    }
    let file_type = metadata.file_type();
    if file_type.is_symlink() {
        return Ok(());
    }
    if file_type.is_dir() {
        let entries = fs::read_dir(path)?.collect::<Result<Vec<_>, _>>()?;
        for entry in entries {
            secure_tree_node_with_euid(
                &entry.path(),
                directory_mode,
                file_mode,
                private_files,
                owner,
                euid,
            )?;
        }
        set_owner(path, owner)?;
        fs::set_permissions(path, fs::Permissions::from_mode(directory_mode)).map_err(|error| {
            io::Error::new(error.kind(), format!("chmod {}: {error}", path.display()))
        })?;
    } else if file_type.is_file() {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        if private_files && is_private_var_file(&name) {
            fs::set_permissions(path, fs::Permissions::from_mode(0o600)).map_err(|error| {
                io::Error::new(error.kind(), format!("chmod {}: {error}", path.display()))
            })?;
        } else {
            let mode = if directory_mode == 0o750 && metadata.permissions().mode() & 0o111 != 0 {
                0o750
            } else {
                file_mode
            };
            fs::set_permissions(path, fs::Permissions::from_mode(mode)).map_err(|error| {
                io::Error::new(error.kind(), format!("chmod {}: {error}", path.display()))
            })?;
        }
        set_owner(path, owner)?;
    }
    Ok(())
}

fn is_private_var_file(name: &str) -> bool {
    name == "fnos-init-token"
        || name == "supervisor-token"
        || name == "supervisor-port"
        || name == "service_port_mode"
        || name == "kernel_port_actual"
        || name == "qwenpaw-version"
        || name == "console-addon.json"
        || name == "console-preference.json"
        || name == "supervisor-control.sock"
        || name.ends_with(".lock")
        || name.ends_with(".sock")
        || name.ends_with(".tmp")
        || name.starts_with(".venv.")
        || name.starts_with(".qwenpaw-version.")
        || name == "settings-transaction.json"
}

fn set_owner(path: &Path, owner: Option<PlatformOwner>) -> io::Result<()> {
    let Some(owner) = owner else {
        return Ok(());
    };
    let path = CString::new(path.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path contains NUL"))?;
    if unsafe { libc::lchown(path.as_ptr(), owner.uid, owner.gid) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

fn mirror_set(value: Option<&str>, cfg: &Config) -> (i32, String) {
    let Some(value) = value else {
        return (
            1,
            serde_json::json!({
                "success": false,
                "message": "下载源参数缺失"
            })
            .to_string(),
        );
    };
    if let Err(message) = crate::install::validate_secure_mirror(value) {
        return (
            1,
            serde_json::json!({"success": false, "message": message}).to_string(),
        );
    }

    let socket = control::socket_path(&cfg.var_dir);
    match control::submit_mirror(&socket, value) {
        Ok(()) => (
            0,
            serde_json::json!({"success": true, "message": "下载源已保存"}).to_string(),
        ),
        Err(error) => (
            1,
            serde_json::json!({
                "success": false,
                "message": "下载源写入失败(权限?)",
                "error": error
            })
            .to_string(),
        ),
    }
}

fn configure_from_environment(cfg: &Config) -> i32 {
    let port = std::env::var("wizard_port").unwrap_or_default();
    let log_level = std::env::var("wizard_log_level").unwrap_or_default();
    match configure_patch(&port, &log_level, crate::config::current_listen_port(cfg)) {
        Ok(patch) => i32::from(configure(cfg, patch).is_err()),
        Err(error) => {
            log_message(cfg, &error, true);
            1
        }
    }
}

fn configure(
    cfg: &Config,
    patch: Option<SettingsPatch>,
) -> Result<Option<service::StartedManager>, ()> {
    let Some(patch) = patch else {
        log_message(cfg, "未提供 wizard_port/wizard_log_level，无需修改", false);
        return Ok(None);
    };
    log_message(cfg, "确保监督者在线...", false);
    let started = service::start_with_diagnostics(cfg).map_err(|error| {
        log_message(
            cfg,
            &format!("ERROR: 监督者启动失败 ({error})，配置未应用"),
            true,
        );
    })?;
    let socket = control::socket_path(&cfg.var_dir);
    control::submit_settings(&socket, &patch).map_err(|error| {
        log_message(
            cfg,
            &format!("ERROR: 私有控制 Socket 提交设置失败: {error}"),
            true,
        );
    })?;
    log_message(cfg, "设置已由监督者通过私有控制 Socket 应用", false);
    Ok(started)
}

fn configure_patch(
    port: &str,
    log_level: &str,
    supervisor_port: u16,
) -> Result<Option<SettingsPatch>, String> {
    let parsed_port = if port.is_empty() {
        None
    } else {
        if port.len() > 5 || !port.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(format!(
                "ERROR: {}",
                crate::runtime_settings::PortValidationError {
                    code: crate::runtime_settings::INVALID_PORT_RANGE_CODE,
                    port: port.chars().take(32).collect(),
                }
                .message()
            ));
        }
        Some(
            crate::runtime_settings::validate_port_text(
                port,
                supervisor_port,
                crate::runtime_settings::PortUsage::Kernel,
                0,
            )
            .map_err(|error| format!("ERROR: {}", error.message()))?,
        )
    };

    if !log_level.is_empty()
        && !matches!(
            log_level,
            "critical" | "error" | "warning" | "info" | "debug" | "trace"
        )
    {
        return Err("ERROR: 日志级别无效（可选 critical/error/warning/info/debug/trace）".into());
    }

    let patch = SettingsPatch {
        port: parsed_port,
        log_level: (!log_level.is_empty()).then(|| log_level.to_string()),
    };
    if patch.port.is_none() && patch.log_level.is_none() {
        return Ok(None);
    }
    patch
        .validate(supervisor_port)
        .map_err(|error| format!("ERROR: {error}"))?;
    Ok(Some(patch))
}

fn first_line_without_ascii_whitespace(path: &Path) -> Option<String> {
    if !path.is_file() {
        return None;
    }
    Some(
        fs::read_to_string(path)
            .unwrap_or_default()
            .split('\n')
            .next()
            .unwrap_or_default()
            .chars()
            .filter(|character| !character.is_ascii_whitespace())
            .collect(),
    )
}

fn config_init(var_dir: &str) -> (String, Vec<String>) {
    let var = Path::new(var_dir);
    let port = crate::config::kernel_port_preference(var_dir).to_string();
    let mut diagnostics = Vec::new();
    let level = match first_line_without_ascii_whitespace(&var.join("qwenpaw-log-level"))
        .unwrap_or_default()
        .as_str()
    {
        "error" => "error",
        "warning" => "warning",
        "info" => "info",
        "debug" => "debug",
        "trace" => "trace",
        "critical" => "critical",
        "" => "info",
        invalid => {
            diagnostics.push(format!(
                "[config_init] 落盘日志级别 '{invalid}' 不在白名单,回显默认值 info"
            ));
            "info"
        }
    };
    (
        format!("wizard_port={port}\nwizard_log_level={level}\n"),
        diagnostics,
    )
}

fn upgrade_init(var_dir: &str) -> String {
    let path = Path::new(var_dir).join("pip-mirror");
    let mirror = match first_line_without_ascii_whitespace(&path) {
        None => DEFAULT_WIZARD_MIRROR,
        Some(value) if value.is_empty() => "official",
        Some(value) => {
            // Match the complete index address, never a provider name inside a custom URL.
            let index = value.replacen("http://", "https://", 1);
            ["aliyun", "tsinghua", "ustc", "tencent", "official"]
                .into_iter()
                .find(|&name| {
                    value == name
                        || wizard_mirror_url(name).is_ok_and(|url| {
                            url.trim_end_matches('/') == index.trim_end_matches('/')
                        })
                })
                .unwrap_or("keep")
        }
    };
    format!("wizard_pypi_mirror={mirror}\n")
}

fn log_message(cfg: &Config, message: &str, is_error: bool) {
    let line = format!("{} - {message}", local_timestamp());
    println!("{line}");

    let log_path = Path::new(&cfg.var_dir).join("qwenpaw-config.log");
    if let Some(parent) = log_path.parent() {
        if let Err(error) = fs::create_dir_all(parent) {
            eprintln!("cannot create platform configuration log directory: {error}");
            return write_temp_error(message, is_error);
        }
    }
    if let Err(error) = append_line(&log_path, &line) {
        eprintln!("cannot append platform configuration log: {error}");
    }
    // Callbacks may run before the supervisor starts, including when the volume is full.
    if let Err(error) = crate::storage::trim_log(&log_path) {
        eprintln!("cannot trim platform configuration log: {error}");
    }
    write_temp_error(message, is_error);
}

fn local_timestamp() -> String {
    let now = unsafe { libc::time(std::ptr::null_mut()) };
    let mut local: libc::tm = unsafe { std::mem::zeroed() };
    if unsafe { libc::localtime_r(&now, &mut local) }.is_null() {
        return now.to_string();
    }
    let mut output = [0u8; 20];
    let length = unsafe {
        libc::strftime(
            output.as_mut_ptr().cast(),
            output.len(),
            c"%Y-%m-%d %H:%M:%S".as_ptr(),
            &local,
        )
    };
    if length == 0 {
        now.to_string()
    } else {
        String::from_utf8_lossy(&output[..length]).into_owned()
    }
}

fn append_line(path: &Path, line: &str) -> io::Result<()> {
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(path)?;
    writeln!(file, "{line}")
}

fn write_temp_error(message: &str, is_error: bool) {
    if !is_error {
        return;
    }
    let Some(path) = std::env::var_os("TRIM_TEMP_LOGFILE").filter(|path| !path.is_empty()) else {
        return;
    };
    if let Err(error) = append_line(Path::new(&path), message) {
        eprintln!("cannot append platform error to TRIM_TEMP_LOGFILE: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_var(label: &str) -> std::path::PathBuf {
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        std::env::temp_dir().join(format!(
            "qwenpaw-platform-{label}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ))
    }

    #[test]
    fn non_root_permission_pass_preserves_foreign_files_and_secures_owned_files() {
        let var = temp_var("foreign-permissions");
        fs::create_dir_all(&var).unwrap();
        let path = var.join("workspace-backup");
        fs::write(&path, "preserve contents").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        let caller = unsafe { libc::geteuid() };

        secure_tree_node_with_euid(&path, 0o750, 0o600, true, None, caller + 1).unwrap();
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o644
        );
        assert_eq!(fs::read(&path).unwrap(), b"preserve contents");

        secure_tree_node_with_euid(&path, 0o750, 0o600, true, None, caller).unwrap();
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(fs::read(&path).unwrap(), b"preserve contents");
        fs::remove_dir_all(var).unwrap();
    }

    #[test]
    fn upgrade_keeps_restrictive_root_and_inherited_user_mode() {
        let var = temp_var("upgrade-inherited");
        fs::create_dir(&var).unwrap();
        fs::set_permissions(&var, fs::Permissions::from_mode(0o700)).unwrap();
        let child = var.join("local files");
        fs::create_dir(&child).unwrap();
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        let before = mode(&child);
        let token = var.join("supervisor-token");
        fs::write(&token, b"fixture").unwrap();
        fs::set_permissions(&token, fs::Permissions::from_mode(0o644)).unwrap();
        secure_upgrade_permissions(&var, &var.join("unused-home"), None).unwrap();
        assert_eq!(mode(&var), 0o700);
        assert_eq!(mode(&child), before);
        assert_eq!(mode(&token), 0o600);
        fs::remove_dir_all(var).unwrap();
    }

    #[test]
    fn upgrade_refuses_untrusted_root_before_touching_records() {
        let var = temp_var("upgrade-untrusted");
        fs::create_dir(&var).unwrap();
        let pin = var.join("qwenpaw-version");
        fs::write(&pin, b"2.3.0\n").unwrap();
        for mode in [0o777, 0o770, 0o755] {
            fs::set_permissions(&var, fs::Permissions::from_mode(mode)).unwrap();
            fs::set_permissions(&pin, fs::Permissions::from_mode(0o644)).unwrap();
            let result = secure_upgrade_permissions(&var, &var.join("unused-home"), None);
            assert!(result.is_err(), "accepted {mode:o}");
            assert_eq!(
                fs::metadata(&var).unwrap().permissions().mode() & 0o777,
                mode
            );
            assert_eq!(
                fs::metadata(&pin).unwrap().permissions().mode() & 0o777,
                0o644
            );
        }
        fs::remove_dir_all(var).unwrap();
    }

    #[test]
    fn upgrade_permissions_preserve_user_trees_and_secure_only_management_records() {
        use std::os::unix::{fs::MetadataExt, net::UnixListener};

        let root = temp_var("upgrade-permissions");
        let var = root.join("var");
        let home = root.join("home");
        fs::create_dir_all(&var).unwrap();
        fs::set_permissions(&var, fs::Permissions::from_mode(0o750)).unwrap();
        let user_files = [
            root.join("share/config.json"),
            root.join("share/workspaces/memory.db"),
            root.join("share/.qwenpaw.secret/auth.json"),
            root.join("etc/local.env"),
            home.join("local files/tool.sh"),
            var.join("local files/private.lock"),
        ];
        for path in &user_files {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, b"legacy bytes\0\xff").unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(0o640)).unwrap();
            fs::set_permissions(path.parent().unwrap(), fs::Permissions::from_mode(0o710)).unwrap();
        }
        let before = user_files.map(|path| {
            let metadata = fs::metadata(&path).unwrap();
            (
                path,
                metadata.mode(),
                metadata.uid(),
                metadata.gid(),
                metadata.mtime_nsec(),
            )
        });
        let private = [
            var.join("supervisor-token"),
            var.join("supervisor-port"),
            var.join("service_port_mode"),
            var.join("kernel_port_actual"),
            var.join("qwenpaw-version"),
            var.join("console-addon.json"),
            var.join("console-preference.json"),
            var.join("settings-transaction.json"),
            var.join("web-proxy-transaction.json"),
            var.join("qwenpaw-config.log"),
            home.join(".venv.transaction.1.2.json"),
        ];
        for path in &private {
            fs::write(path, b"keep management bytes\n").unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(0o644)).unwrap();
        }
        let socket = var.join("supervisor-control.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        fs::set_permissions(&socket, fs::Permissions::from_mode(0o666)).unwrap();

        secure_upgrade_permissions(&var, &home, None).unwrap();

        for (path, mode, uid, gid, mtime_nsec) in before {
            let metadata = fs::metadata(&path).unwrap();
            assert_eq!(fs::read(&path).unwrap(), b"legacy bytes\0\xff");
            assert_eq!(metadata.mode(), mode, "{}", path.display());
            assert_eq!((metadata.uid(), metadata.gid()), (uid, gid));
            assert_eq!(metadata.mtime_nsec(), mtime_nsec);
            assert_eq!(
                fs::metadata(path.parent().unwrap()).unwrap().mode() & 0o777,
                0o710
            );
        }
        for path in private {
            assert_eq!(fs::read(&path).unwrap(), b"keep management bytes\n");
            assert_eq!(fs::metadata(path).unwrap().mode() & 0o777, 0o600);
        }
        assert_eq!(fs::metadata(socket).unwrap().mode() & 0o777, 0o600);
        drop(listener);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn upgrade_permissions_reject_management_symlinks_without_changing_the_target() {
        use std::os::unix::fs::symlink;

        let root = temp_var("upgrade-permission-link");
        let var = root.join("var");
        fs::create_dir_all(&var).unwrap();
        fs::set_permissions(&var, fs::Permissions::from_mode(0o750)).unwrap();
        let outside = root.join("outside-user-data");
        fs::write(&outside, b"keep bytes").unwrap();
        fs::set_permissions(&outside, fs::Permissions::from_mode(0o640)).unwrap();
        symlink(&outside, var.join("supervisor-token")).unwrap();
        let error = secure_upgrade_permissions(&var, &root.join("home"), None).unwrap_err();
        assert!(error.to_string().contains("管理权限目标"));
        assert_eq!(fs::read(&outside).unwrap(), b"keep bytes");
        assert_eq!(
            fs::metadata(outside).unwrap().permissions().mode() & 0o777,
            0o640
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn local_timestamps_match_the_platform_log_format() {
        let timestamp = local_timestamp();
        assert_eq!(timestamp.len(), 19);
        assert_eq!(&timestamp[4..5], "-");
        assert_eq!(&timestamp[7..8], "-");
        assert_eq!(&timestamp[10..11], " ");
        assert_eq!(&timestamp[13..14], ":");
        assert_eq!(&timestamp[16..17], ":");
    }

    #[test]
    fn validates_legacy_configure_input_without_normalizing_values() {
        assert!(configure_patch("", "", 18091).unwrap().is_none());
        assert_eq!(
            configure_patch("0", "", 18091).unwrap().unwrap().port,
            Some(0)
        );
        let patch = configure_patch("01024", "trace", 18091).unwrap().unwrap();
        assert_eq!(patch.port, Some(1024));
        assert_eq!(patch.log_level.as_deref(), Some("trace"));
        assert_eq!(
            configure_patch("65535", "critical", 18091)
                .unwrap()
                .unwrap()
                .port,
            Some(65535)
        );
        for allowed in [19090, 19091] {
            assert_eq!(
                configure_patch(&allowed.to_string(), "", 18091)
                    .unwrap()
                    .unwrap()
                    .port,
                Some(allowed)
            );
        }

        for invalid in [
            "1", "1023", "18091", "65536", "10000x", "+18088", " 18088", "180880",
        ] {
            assert!(
                configure_patch(invalid, "", 18091).is_err(),
                "accepted port {invalid:?}"
            );
        }
        for invalid in ["INFO", "verbose", " info", "debug "] {
            assert!(
                configure_patch("", invalid, 18091).is_err(),
                "accepted level {invalid:?}"
            );
        }
        assert!(configure_patch("19092", "", 19092).is_err());
        let range_err = configure_patch("80", "", 19092)
            .err()
            .expect("range rejected");
        assert!(
            range_err.contains("端口无效") && range_err.contains("80") && !range_err.contains('(')
        );
        let conflict_err = configure_patch("19092", "", 19092)
            .err()
            .expect("conflict rejected");
        assert!(
            conflict_err.contains("端口 19092 已被管理控制台占用，请改用 0 或空闲端口"),
            "{conflict_err}"
        );
    }

    #[test]
    fn install_wizard_patch_preserves_stored_settings_on_upgrade_and_applies_install_wizard() {
        for injected_port in [
            None,
            Some("".into()),
            Some("0".into()),
            Some("19321".into()),
        ] {
            let patch = install_wizard_patch(true, injected_port, Some("info".into()), true, 19090)
                .unwrap()
                .expect("upgrade install callback keeps supervisor start path active");
            assert!(patch.port.is_none() && patch.log_level.is_none());
        }
        assert_eq!(wizard_port_argument(None, false), "0");
        assert_eq!(wizard_port_argument(Some("".into()), true), "");
        assert_eq!(wizard_port_argument(Some("19321".into()), false), "19321");
        let fresh = install_wizard_patch(
            false,
            Some("19321".into()),
            Some("warning".into()),
            false,
            19090,
        )
        .unwrap()
        .unwrap();
        assert_eq!(fresh.port, Some(19321));
        assert_eq!(fresh.log_level.as_deref(), Some("warning"));
        assert!(
            install_wizard_patch(false, Some("".into()), None, true, 19090)
                .unwrap()
                .is_none()
        );
        let patch = configure_patch("", "", 19090).unwrap();
        assert!(
            patch.is_none(),
            "blank port with no other changes must not patch settings"
        );
    }

    #[test]
    fn config_init_preserves_all_supported_log_levels_without_rewriting_files() {
        let var = temp_var("config-init");
        fs::create_dir_all(&var).unwrap();
        fs::write(var.join("service_port"), " 18 088 \nignored\n").unwrap();
        let path = var.join("qwenpaw-log-level");
        for level in ["critical", "error", "warning", "info", "debug", "trace"] {
            let saved = format!("{level}\n");
            fs::write(&path, &saved).unwrap();
            let (output, diagnostics) = config_init(var.to_str().unwrap());
            assert_eq!(
                output,
                format!("wizard_port=18088\nwizard_log_level={level}\n")
            );
            assert!(diagnostics.is_empty());
            assert_eq!(fs::read_to_string(&path).unwrap(), saved);
        }
        assert_eq!(
            fs::read_to_string(var.join("service_port")).unwrap(),
            " 18 088 \nignored\n"
        );
        fs::remove_dir_all(var).unwrap();
    }

    #[test]
    fn wizard_choices_cover_shared_mirrors_and_all_supported_log_levels() {
        use serde_json::Value;

        fn field<'a>(steps: &'a [Value], name: &str) -> &'a Value {
            let mut matches = steps
                .iter()
                .flat_map(|step| step["items"].as_array().unwrap())
                .filter(|item| item["field"] == name);
            let item = matches.next().unwrap_or_else(|| panic!("missing {name}"));
            assert!(matches.next().is_none(), "duplicate {name}");
            item
        }

        let install: Vec<Value> =
            serde_json::from_str(include_str!("../../wizard/install")).unwrap();
        let config: Vec<Value> = serde_json::from_str(include_str!("../../wizard/config")).unwrap();
        let upgrade: Vec<Value> =
            serde_json::from_str(include_str!("../../wizard/upgrade")).unwrap();
        let options = field(&install, "wizard_pypi_mirror")["options"]
            .as_array()
            .unwrap();
        for mirror in ["aliyun", "tsinghua", "ustc", "tencent", "official"] {
            assert!(
                options.iter().any(|option| option["value"] == mirror),
                "missing {mirror}"
            );
            assert!(wizard_mirror_url(mirror).unwrap().starts_with("https://"));
        }

        assert_eq!(
            field(&install, "wizard_pypi_mirror")["initValue"],
            DEFAULT_WIZARD_MIRROR
        );
        assert_eq!(
            wizard_mirror_url("").unwrap(),
            "https://mirrors.cloud.tencent.com/pypi/simple"
        );
        let items = upgrade[0]["items"].as_array().unwrap();
        assert!(items
            .iter()
            .all(|item| item["field"] != "wizard_pypi_mirror"));
        assert_eq!(
            items.iter().any(|item| item["helpText"]
                .as_str()
                .is_some_and(|text| text.contains("腾讯云") && text.contains("更换"))),
            env!("CARGO_PKG_VERSION") == "1.8.0"
        );

        let project_dir = field(&install, "wizard_project_dir");
        assert_eq!(project_dir["type"], "file");
        assert_eq!(project_dir["directory"], true);
        assert_eq!(project_dir["initValue"], "");
        assert!(project_dir["rules"]
            .as_array()
            .is_none_or(|rules| { rules.iter().all(|rule| rule["required"] != true) }));
        let port = field(&install, "wizard_port");
        let log = field(&install, "wizard_log_level");
        assert_eq!(port["rules"], field(&config, "wizard_port")["rules"]);
        assert_eq!(
            log["options"],
            field(&config, "wizard_log_level")["options"]
        );
        for wizard in [&install, &config] {
            assert_eq!(field(wizard, "wizard_port")["initValue"], "0");
            assert_eq!(field(wizard, "wizard_log_level")["initValue"], "info");
        }
        let options = log["options"].as_array().unwrap();
        assert_eq!(options.len(), 6);
        for level in ["critical", "error", "warning", "info", "debug", "trace"] {
            assert!(
                options.iter().any(|option| option["value"] == level),
                "missing {level}"
            );
            let patch = configure_patch("0", level, 18091).unwrap().unwrap();
            assert_eq!(patch.log_level.as_deref(), Some(level));
        }
    }

    #[test]
    fn config_init_uses_auto_port_and_legacy_defaults_for_missing_empty_and_unknown_values() {
        let var = temp_var("config-defaults");
        fs::create_dir_all(&var).unwrap();
        let (output, diagnostics) = config_init(var.to_str().unwrap());
        assert_eq!(output, "wizard_port=0\nwizard_log_level=info\n");
        assert!(diagnostics.is_empty());

        fs::write(var.join("service_port"), "\n19090\n").unwrap();
        fs::write(var.join("qwenpaw-log-level"), "verbose\n").unwrap();
        let (output, diagnostics) = config_init(var.to_str().unwrap());
        assert_eq!(output, "wizard_port=0\nwizard_log_level=info\n");
        assert_eq!(diagnostics.len(), 1);
        assert!(diagnostics[0].contains("verbose"));
        fs::remove_dir_all(var).unwrap();
    }

    #[test]
    fn upgrade_mirror_is_limited_to_180_and_never_changes_the_saved_source_during_planning() {
        let var = temp_var("upgrade-mirror");
        fs::create_dir_all(&var).unwrap();
        let path = var.join("pip-mirror");
        let root = var.to_str().unwrap();
        fs::write(&path, "https://mirrors.aliyun.com/pypi/simple/\n").unwrap();
        for target in ["1.7.3", "1.8.0-1", "1.8.1", "1.8.2", "1.9.0"] {
            assert_eq!(pending_upgrade_mirror(root, target).unwrap(), None);
        }
        assert_eq!(
            pending_upgrade_mirror(root, "1.8.0").unwrap().as_deref(),
            Some("https://mirrors.cloud.tencent.com/pypi/simple")
        );
        assert_eq!(
            crate::mirror::read(root).unwrap(),
            "https://mirrors.aliyun.com/pypi/simple/"
        );
        fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink("missing", &path).unwrap();
        assert!(pending_upgrade_mirror(root, "1.8.0").is_err());
        fs::remove_file(path).unwrap();
        fs::write(var.join(MIRROR_MIGRATION), "done\n").unwrap();
        assert_eq!(pending_upgrade_mirror(root, "1.8.0").unwrap(), None);
        fs::remove_dir_all(var).unwrap();
    }

    #[test]
    fn upgrade_init_selects_a_wizard_option_without_exposing_or_changing_custom_urls() {
        let var = temp_var("upgrade-init");
        fs::create_dir_all(&var).unwrap();
        assert_eq!(
            upgrade_init(var.to_str().unwrap()),
            "wizard_pypi_mirror=tencent\n"
        );
        let cases = [
            ("https://pypi.tuna.tsinghua.edu.cn/simple", "tsinghua"),
            ("https://mirrors.aliyun.com/pypi/simple/", "aliyun"),
            ("https://pypi.mirrors.ustc.edu.cn/simple/", "ustc"),
            ("https://mirrors.cloud.tencent.com/pypi/simple", "tencent"),
            ("https://pypi.org/simple", "official"),
            ("http://mirrors.aliyun.com/pypi/simple", "aliyun"),
            ("https://pypi.org/simple/", "official"),
            ("tsinghua", "tsinghua"),
            ("", "official"),
            ("https://pypi.org/aliyun", "keep"),
            ("https://mirror.example/simple", "keep"),
            ("https://mirror.example/tsinghua/simple", "keep"),
            ("https://pypi.org.example/simple", "keep"),
        ];
        let path = var.join("pip-mirror");
        assert!(!path.exists());
        for (input, expected) in cases {
            let saved = format!("{input}\nignored\n");
            fs::write(&path, &saved).unwrap();
            assert_eq!(
                upgrade_init(var.to_str().unwrap()),
                format!("wizard_pypi_mirror={expected}\n")
            );
            assert_eq!(fs::read_to_string(&path).unwrap(), saved);
        }
        fs::remove_dir_all(var).unwrap();
    }

    #[test]
    fn mirror_set_distinguishes_missing_empty_and_invalid_inputs() {
        let var = temp_var("mirror-set-inputs");
        fs::create_dir_all(&var).unwrap();
        let cfg = Config {
            var_dir: var.to_string_lossy().into_owned(),
            etc_dir: var.join("etc").to_string_lossy().into_owned(),
            home_dir: var.join("home").to_string_lossy().into_owned(),
            share_dir: var.join("share").to_string_lossy().into_owned(),
            ui_config_file: var.join("ui-config").to_string_lossy().into_owned(),
            supervisor_binary: var.join("bin/qwenpaw-supervisor"),
            kernel_venv: var.join("venv").to_string_lossy().into_owned(),
            kernel_pid_file: var.join("kernel.pid").to_string_lossy().into_owned(),
            kernel_log: var.join("kernel.log").to_string_lossy().into_owned(),
            kernel_port: crate::api::test_support::free_port(),
            web_proxy_port: None,
            kernel_log_level: "info".into(),
            token_file: var.join("supervisor-token").to_string_lossy().into_owned(),
            supervisor_pid_file: var.join("supervisor.pid").to_string_lossy().into_owned(),
            supervisor_log: var.join("supervisor.log").to_string_lossy().into_owned(),
            listen_port: crate::api::test_support::free_port(),
            auto_start: false,
            gateway_socket: None,
        };

        let (missing_status, missing_json) = mirror_set(None, &cfg);
        let missing: serde_json::Value = serde_json::from_str(&missing_json).unwrap();
        let (invalid_status, invalid_json) =
            mirror_set(Some("https://mirror.example/simple;rm"), &cfg);
        let invalid: serde_json::Value = serde_json::from_str(&invalid_json).unwrap();
        let (empty_status, empty_json) = mirror_set(Some(""), &cfg);
        let empty: serde_json::Value = serde_json::from_str(&empty_json).unwrap();
        let (http_status, http_json) = mirror_set(Some("http://mirror.example/simple"), &cfg);
        let http: serde_json::Value = serde_json::from_str(&http_json).unwrap();

        assert_eq!(missing_status, 1);
        assert_eq!(missing["message"], "下载源参数缺失");
        assert_eq!(invalid_status, 1);
        assert_eq!(
            invalid["message"],
            "下载源需为 http(s):// 开头且仅含 URL 安全字符的地址"
        );
        assert_eq!(empty_status, 1);
        assert_ne!(empty["message"], invalid["message"]);
        assert!(empty["error"]
            .as_str()
            .unwrap()
            .contains("private control socket"));
        assert_eq!(http_status, 1);
        assert_eq!(http["message"], "新的下载源配置和安装请求仅支持 HTTPS");
        assert!(http.get("error").is_none());
        assert!(!var.join("pip-mirror").exists());
        fs::remove_dir_all(var).unwrap();
    }

    #[test]
    fn healthy_runtime_ignores_missing_or_invalid_version_pins() {
        for pin in [
            PinState::Missing,
            PinState::Invalid("latest".into()),
            PinState::Invalid("malformed".into()),
        ] {
            assert_eq!(runtime_plan(true, true, pin), Ok(RuntimePlan::Keep));
        }
    }

    #[test]
    fn empty_runtime_without_pin_skips_kernel_install() {
        assert_eq!(
            runtime_plan(false, false, PinState::Missing),
            Ok(RuntimePlan::FirstInstall)
        );
    }

    #[test]
    fn broken_runtime_without_pin_fails_closed() {
        assert!(runtime_plan(false, true, PinState::Missing).is_err());
    }

    #[test]
    fn metadata_failure_with_existing_runtime_never_triggers_automatic_repair() {
        use crate::api::test_support::{free_port, install_python, TestDir};

        let dir = TestDir::new("platform-runtime-metadata-failure");
        let state = dir.state(free_port());
        let python = install_python(&dir, &state, "");
        fs::write(python, "#!/bin/sh\nexit 1\n").unwrap();
        assert!(state.kernel.installed());
        let runtime = state.core.runtime_health();
        assert_eq!(runtime["version"], "");
        assert!(!runtime["error"].is_null());
        let response = serde_json::json!({"runtime": runtime});
        let decision = runtime_is_installed(&response)
            .and_then(|installed| runtime_plan(installed, true, PinState::Exact("2.3.0".into())));
        assert!(
            !matches!(decision, Ok(RuntimePlan::Repair(_))),
            "metadata failure must not trigger automatic repair: {decision:?}"
        );
    }

    fn live_version_probe(
        mut runtime: serde_json::Value,
        status: &str,
        body: &[u8],
        delay: std::time::Duration,
    ) -> (bool, Option<String>, std::time::Duration) {
        use std::{
            io::{Read, Write},
            net::TcpListener,
            sync::{atomic::AtomicBool, Arc},
            time::{Duration, Instant},
        };

        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        runtime["port"] = listener.local_addr().unwrap().port().into();
        let stop = Arc::new(AtomicBool::new(false));
        let server_stop = Arc::clone(&stop);
        let body = body.to_vec();
        let status = status.to_string();
        let server = std::thread::spawn(move || loop {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    stream
                        .set_read_timeout(Some(Duration::from_secs(2)))
                        .unwrap();
                    let mut request = Vec::new();
                    let mut buffer = [0; 1024];
                    while !request.windows(4).any(|part| part == b"\r\n\r\n") {
                        let count = stream.read(&mut buffer).unwrap();
                        if count == 0 {
                            break;
                        }
                        request.extend_from_slice(&buffer[..count]);
                    }
                    std::thread::sleep(delay);
                    let _ = write!(
                        stream,
                        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(&body);
                    break Some(String::from_utf8(request).unwrap());
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    if server_stop.load(std::sync::atomic::Ordering::Acquire) {
                        break None;
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(error) => panic!("version fixture accept failed: {error}"),
            }
        });
        let started = Instant::now();
        let kept =
            running_version(&serde_json::json!({"runtime": runtime})).as_deref() == Some("2.4.1");
        let elapsed = started.elapsed();
        stop.store(true, std::sync::atomic::Ordering::Release);
        (kept, server.join().unwrap(), elapsed)
    }

    fn repairable_running_runtime() -> serde_json::Value {
        serde_json::json!({
            "installed": true,
            "version": "",
            "metadata_repairable": true,
            "running": true,
            "reachable": true,
        })
    }

    #[test]
    fn live_import_probe_requires_success_and_exact_version_with_a_short_deadline() {
        use std::time::Duration;

        for (status, body, expected) in [
            ("200 OK", r#"{"version":"2.4.1"}"#, true),
            ("201 Created", r#"{"version":"2.4.1"}"#, true),
            ("500 Internal Server Error", r#"{"version":"2.4.1"}"#, false),
            ("302 Found", r#"{"version":"2.4.1"}"#, false),
            ("200 OK", r#"{"version":"2.4.0"}"#, false),
            ("200 OK", r#"{"version":"2.4.1 "}"#, false),
            ("200 OK", "not json", false),
        ] {
            let (kept, request, _) = live_version_probe(
                repairable_running_runtime(),
                status,
                body.as_bytes(),
                Duration::ZERO,
            );
            assert_eq!(kept, expected, "status={status}, body={body}");
            assert!(request
                .unwrap()
                .starts_with("GET /api/version HTTP/1.1\r\n"));
        }

        let oversized = format!("{{\"version\":\"2.4.1\"}}{}", " ".repeat(64 * 1024));
        let (kept, request, _) = live_version_probe(
            repairable_running_runtime(),
            "200 OK",
            oversized.as_bytes(),
            Duration::ZERO,
        );
        assert!(!kept);
        assert!(request.is_some());

        let (kept, request, elapsed) = live_version_probe(
            repairable_running_runtime(),
            "200 OK",
            br#"{"version":"2.4.1"}"#,
            Duration::from_millis(1300),
        );
        assert!(!kept);
        assert!(request.is_some());
        assert!(elapsed < Duration::from_secs(2), "probe took {elapsed:?}");
    }

    #[test]
    fn live_import_probe_does_not_generalize_to_other_runtime_states() {
        use std::time::Duration;

        for (field, value) in [
            ("installed", serde_json::json!(false)),
            ("version", serde_json::json!("2.4.1")),
            ("running", serde_json::json!(false)),
            ("reachable", serde_json::json!(false)),
            ("running", serde_json::Value::Null),
        ] {
            let mut runtime = repairable_running_runtime();
            runtime[field] = value;
            let (kept, request, _) =
                live_version_probe(runtime, "200 OK", br#"{"version":"2.4.1"}"#, Duration::ZERO);
            assert!(!kept, "field={field}");
            assert!(request.is_none(), "unexpected HTTP request for {field}");
        }
        let mut live_runtime = repairable_running_runtime();
        live_runtime["metadata_repairable"] = serde_json::json!(false);
        assert_eq!(
            runtime_is_installed(&serde_json::json!({"runtime": live_runtime})),
            Ok(false)
        );
    }

    #[test]
    fn running_reachable_runtime_probes_live_version_even_when_metadata_is_repairable() {
        let mut runtime = repairable_running_runtime();
        runtime["metadata_repairable"] = serde_json::json!(false);
        let (kept, request, _) = live_version_probe(
            runtime,
            "200 OK",
            br#"{"version":"2.4.1"}"#,
            std::time::Duration::ZERO,
        );
        assert!(kept);
        assert!(request.is_some());
    }

    #[test]
    fn missing_runtime_is_repaired_only_from_an_exact_pin() {
        assert_eq!(
            runtime_plan(false, false, PinState::Exact("2.4.1".into())),
            Ok(RuntimePlan::Repair("2.4.1".into()))
        );
        assert!(runtime_plan(false, false, PinState::Invalid("latest".into())).is_err());
    }

    #[test]
    fn reads_only_regular_exact_version_pins_and_accepts_legacy_prefix() {
        use std::os::unix::fs::symlink;

        let var = temp_var("pin-state");
        fs::create_dir_all(&var).unwrap();
        let pin = var.join("qwenpaw-version");
        assert_eq!(
            read_pin_state(var.to_str().unwrap()).unwrap(),
            PinState::Missing
        );

        fs::write(&pin, "Version: 2.4.1\n").unwrap();
        assert_eq!(
            read_pin_state(var.to_str().unwrap()).unwrap(),
            PinState::Exact("2.4.1".into())
        );
        fs::write(&pin, "latest\n").unwrap();
        assert_eq!(
            read_pin_state(var.to_str().unwrap()).unwrap(),
            PinState::Invalid("latest".into())
        );
        fs::remove_file(&pin).unwrap();
        fs::write(var.join("pin-target"), "2.4.1\n").unwrap();
        symlink(var.join("pin-target"), &pin).unwrap();
        assert_eq!(
            read_pin_state(var.to_str().unwrap()).unwrap(),
            PinState::Invalid("版本钉不是普通文件".into())
        );
        fs::remove_dir_all(var).unwrap();
    }

    #[test]
    fn retained_install_converges_only_platform_0770_var_root() {
        for mode in [0o770, 0o777, 0o710] {
            let root = temp_var(&format!("retained-install-{mode:o}"));
            let var = root.join("var");
            let share = root.join("share");
            fs::create_dir_all(&var).unwrap();
            fs::create_dir_all(&share).unwrap();
            fs::set_permissions(&var, fs::Permissions::from_mode(mode)).unwrap();
            fs::write(share.join("config.json"), b"retained").unwrap();
            let cfg = Config {
                var_dir: var.to_string_lossy().into_owned(),
                etc_dir: root.join("etc").to_string_lossy().into_owned(),
                home_dir: root.join("home").to_string_lossy().into_owned(),
                share_dir: share.to_string_lossy().into_owned(),
                ui_config_file: root.join("ui-config").to_string_lossy().into_owned(),
                supervisor_binary: root.join("bin/qwenpaw-supervisor"),
                kernel_venv: root.join("home/venv").to_string_lossy().into_owned(),
                kernel_pid_file: var.join("kernel.pid").to_string_lossy().into_owned(),
                kernel_log: var.join("kernel.log").to_string_lossy().into_owned(),
                kernel_port: crate::api::test_support::free_port(),
                web_proxy_port: None,
                kernel_log_level: "info".into(),
                token_file: var.join("supervisor-token").to_string_lossy().into_owned(),
                supervisor_pid_file: var.join("supervisor.pid").to_string_lossy().into_owned(),
                supervisor_log: var.join("supervisor.log").to_string_lossy().into_owned(),
                listen_port: crate::api::test_support::free_port(),
                auto_start: false,
                gateway_socket: None,
            };

            let result = preflight_var(&cfg, Lifecycle::Install);
            let actual = fs::metadata(&var).unwrap().permissions().mode() & 0o777;
            match mode {
                0o770 => {
                    assert_eq!(result, Ok(true));
                    assert_eq!(actual, 0o750);
                }
                0o710 => {
                    assert_eq!(result, Ok(true));
                    assert_eq!(actual, 0o710);
                }
                _ => {
                    assert!(result.is_err());
                    assert_eq!(actual, 0o777);
                }
            }
            fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn mirror_seed_is_written_only_when_missing_and_non_regular_paths_are_rejected() {
        use std::os::unix::fs::symlink;

        let var = temp_var("mirror-seed");
        fs::create_dir_all(&var).unwrap();
        let cfg = Config {
            var_dir: var.to_string_lossy().into_owned(),
            etc_dir: var.join("etc").to_string_lossy().into_owned(),
            home_dir: var.join("home").to_string_lossy().into_owned(),
            share_dir: var.join("share").to_string_lossy().into_owned(),
            ui_config_file: var.join("ui-config").to_string_lossy().into_owned(),
            supervisor_binary: var.join("bin/qwenpaw-supervisor"),
            kernel_venv: var.join("venv").to_string_lossy().into_owned(),
            kernel_pid_file: var.join("kernel.pid").to_string_lossy().into_owned(),
            kernel_log: var.join("kernel.log").to_string_lossy().into_owned(),
            kernel_port: crate::api::test_support::free_port(),
            web_proxy_port: None,
            kernel_log_level: "info".into(),
            token_file: var.join("supervisor-token").to_string_lossy().into_owned(),
            supervisor_pid_file: var.join("supervisor.pid").to_string_lossy().into_owned(),
            supervisor_log: var.join("supervisor.log").to_string_lossy().into_owned(),
            listen_port: crate::api::test_support::free_port(),
            auto_start: false,
            gateway_socket: None,
        };

        let path = var.join("pip-mirror");
        mirror_seed_if_needed(&cfg, "keep").unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "https://mirrors.cloud.tencent.com/pypi/simple\n"
        );
        fs::remove_file(&path).unwrap();
        mirror_seed_if_needed(&cfg, "official").unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "https://pypi.org/simple\n"
        );
        fs::write(&path, "https://custom.example/simple\n").unwrap();
        mirror_seed_if_needed(&cfg, "keep").unwrap();
        mirror_seed_if_needed(&cfg, "aliyun").unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "https://custom.example/simple\n"
        );
        assert_eq!(
            mirror_for_install(&cfg).unwrap(),
            "https://custom.example/simple"
        );
        fs::write(&path, "http://legacy.example/simple\n").unwrap();
        assert_eq!(
            mirror_for_install(&cfg).unwrap(),
            "https://legacy.example/simple"
        );
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "https://legacy.example/simple\n"
        );
        fs::remove_file(path).unwrap();
        let target = var.join("mirror-target");
        fs::write(&target, "https://target.example/simple\n").unwrap();
        symlink(&target, var.join("pip-mirror")).unwrap();
        assert!(mirror_seed_if_needed(&cfg, "aliyun").is_err());
        assert_eq!(
            fs::read_to_string(target).unwrap(),
            "https://target.example/simple\n"
        );
        fs::remove_dir_all(var).unwrap();
    }
}
