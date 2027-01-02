use std::sync::Arc;

use axum::{
    extract::{Query, State},
    http::{Request, StatusCode},
    response::IntoResponse,
    Json,
};
use serde_json::json;

use super::{begin_operation, check_token, err_json, sync_main_entry, try_operation, AppState};
use crate::{
    install::{phase_wire, InstallSnapshot, Phase},
    management::InstallAcceptance,
};

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct TaskGuard {
    seq: u64,
    instance: String,
    request_id: String,
}

fn provided_task<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<TaskGuard>, D::Error> {
    <TaskGuard as serde::Deserialize>::deserialize(d).map(Some)
}

#[derive(serde::Deserialize)]
struct InstallReq {
    #[serde(default)]
    backup: bool,
    version: String,
    #[serde(default, deserialize_with = "provided_task")]
    task: Option<TaskGuard>,
    #[serde(default, deserialize_with = "crate::mirror::explicit")]
    mirror: Option<String>,
}

pub(super) async fn kernel_install(
    State(state): State<AppState>,
    req: Request<axum::body::Body>,
) -> axum::response::Response {
    if !check_token(&state.token, &req) {
        return err_json(StatusCode::UNAUTHORIZED, "invalid token");
    }
    let body = match axum::body::to_bytes(req.into_body(), 64 * 1024).await {
        Ok(b) => b,
        Err(e) => return err_json(StatusCode::BAD_REQUEST, &e.to_string()),
    };
    let req: InstallReq = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(e) => return err_json(StatusCode::BAD_REQUEST, &e.to_string()),
    };
    let operation = match try_operation(&state.operations) {
        Ok(operation) => operation,
        Err(response) => return *response,
    };
    if let Some(task) = &req.task {
        let current = state.core.install_snapshot();
        if task.instance != super::instance_id()
            || task.seq != current.seq
            || current.running
            || current.request_id.as_ref() == Some(&task.request_id)
        {
            let reason = "安装任务已变化，请刷新后重新确认";
            return (
                StatusCode::CONFLICT,
                Json(json!({
                    "ok": false, "success": false, "code": "stale_task", "action": "refresh",
                    "reason": reason, "message": reason, "error": reason,
                    "seq": current.seq, "instance": super::instance_id(),
                })),
            )
                .into_response();
        }
    }
    let request_id = req.task.map(|task| task.request_id);
    let (channel, mirror) = match state
        .core
        .resolve_install_request(&req.version, req.mirror.as_deref())
    {
        Ok(request) => request,
        Err(error) => return super::management_error_response(error),
    };
    let acceptance = match state
        .core
        .submit_install_prepared(
            channel,
            mirror,
            operation,
            crate::management::InstallOrigin::Manual { backup: req.backup },
            request_id.clone(),
        )
        .await
    {
        Ok(acceptance) => acceptance,
        Err(error) => return super::management_error_response(error),
    };
    match acceptance {
        InstallAcceptance::Started { seq } => {
            state.events.invalidate();
            Json(json!({"ok": true, "success": true, "code": "install_started", "message": "安装已开始", "action": "refresh", "reason": null, "request_id": request_id, "seq": seq, "instance": super::instance_id()}))
                .into_response()
        }
        InstallAcceptance::Busy { seq } => Json(json!({
            "ok": true,
            "success": false,
            "code": "install_busy",
            "reason": "安装正在进行中,请等待完成后再试",
            "action": "refresh",
            "message": "安装正在进行中,请等待完成后再试",
            "seq": seq,
            "instance": super::instance_id(),
            "running": true,
        }))
        .into_response(),
    }
}

pub(super) async fn environment(
    State(state): State<AppState>,
    req: Request<axum::body::Body>,
) -> axum::response::Response {
    if !check_token(&state.token, &req) {
        return err_json(StatusCode::UNAUTHORIZED, "invalid token");
    }
    // Do not queue checks or take the lifecycle lock. Keep the permit through client disconnects.
    static PROBE: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
    if state.install.is_busy() {
        return err_json(StatusCode::CONFLICT, "安装期间暂不检测工具");
    }
    let Ok(permit) = PROBE.try_acquire() else {
        return err_json(StatusCode::TOO_MANY_REQUESTS, "环境检测正在进行");
    };
    let runtime = state.core.runtime_adapter();
    match tokio::task::spawn_blocking(move || {
        let _permit = permit;
        runtime.check_tools()
    })
    .await
    {
        Ok(Ok(report)) => Json(report).into_response(),
        _ => err_json(StatusCode::INTERNAL_SERVER_ERROR, "环境检测失败"),
    }
}

fn version_index_url(mirror: &str) -> Result<reqwest::Url, crate::version_index::IndexError> {
    crate::version_index::index_url(mirror)
}

#[derive(serde::Deserialize)]
pub(super) struct ReleaseNotesQuery {
    version: String,
}

pub(super) async fn kernel_release_notes(
    State(state): State<AppState>,
    Query(query): Query<ReleaseNotesQuery>,
    req: Request<axum::body::Body>,
) -> axum::response::Response {
    if !check_token(&state.token, &req) {
        return err_json(StatusCode::UNAUTHORIZED, "invalid token");
    }
    let version = query
        .version
        .trim()
        .trim_start_matches(['v', 'V'])
        .to_string();
    if crate::version::Pep440Version::parse(&version).is_none()
        || !crate::install::is_safe_exact_version(&version)
    {
        return err_json(StatusCode::BAD_REQUEST, "版本号无效");
    }
    let lookup_version = version.clone();
    let notes = tokio::task::spawn_blocking(move || crate::release_notes::lookup(&lookup_version))
        .await
        .unwrap_or_else(|error| crate::release_notes::NotesResponse {
            available: false,
            note: String::new(),
            note_zh: String::new(),
            source: "unavailable".into(),
            error: format!("更新日志查询失败: {error}"),
        });
    Json(json!({
        "success": true,
        "version": version,
        "available": notes.available,
        "note": notes.note,
        "note_zh": notes.note_zh,
        "source": notes.source,
        "error": notes.error,
    }))
    .into_response()
}

pub(super) async fn kernel_versions(
    State(state): State<AppState>,
    req: Request<axum::body::Body>,
) -> axum::response::Response {
    if !check_token(&state.token, &req) {
        return err_json(StatusCode::UNAUTHORIZED, "invalid token");
    }
    let mirror = match crate::mirror::read(&state.var_dir) {
        Ok(mirror) => mirror,
        Err(error) => {
            return err_json(
                StatusCode::BAD_GATEWAY,
                &format!("读取 PyPI 镜像配置失败: {error}"),
            )
        }
    };
    let url = match version_index_url(&mirror) {
        Ok(url) => url,
        Err(error) => return err_json(StatusCode::BAD_GATEWAY, &error.to_string()),
    };
    let raw_versions =
        match tokio::task::spawn_blocking(move || crate::version_index::fetch_versions(&url)).await
        {
            Ok(Ok(versions)) => versions,
            Ok(Err(error)) => return err_json(StatusCode::BAD_GATEWAY, &error.to_string()),
            Err(error) => {
                return err_json(
                    StatusCode::BAD_GATEWAY,
                    &format!("查询 PyPI Simple Index 失败: {error}"),
                )
            }
        };
    let k_state = state.kernel.clone();
    let cur_ver = tokio::task::spawn_blocking(move || k_state.kernel_version())
        .await
        .unwrap_or_default();
    Json(crate::version::build_version_list(&raw_versions, &cur_ver)).into_response()
}

/// 安装快照(桥的 upgrade_status 透传,替代每 800ms 一次的 python3 解析)
pub(super) async fn install_status(
    State(state): State<AppState>,
    req: Request<axum::body::Body>,
) -> axum::response::Response {
    if !check_token(&state.token, &req) {
        return err_json(StatusCode::UNAUTHORIZED, "invalid token");
    }
    Json(task_status(&state.core.install_snapshot())).into_response()
}

pub(crate) fn task_status(s: &InstallSnapshot) -> serde_json::Value {
    let (code, action) = if s.recovery_required {
        ("recovery_pending", "recover")
    } else if s.running {
        ("install_running", "refresh")
    } else {
        match s.phase {
            Phase::Idle => ("install_idle", "none"),
            Phase::Done => ("install_done", "none"),
            Phase::Failed => ("install_failed", "check_logs"),
            Phase::Cancelled => ("install_cancelled", "none"),
            _ => ("install_running", "refresh"),
        }
    };
    let reason = s
        .recovery_error
        .as_deref()
        .or_else(|| (!s.error.is_empty()).then_some(s.error.as_str()));
    let actual = if s.phase == Phase::Done && !s.running {
        s.resolved_version.as_deref()
    } else {
        None
    };
    json!({
        "code": code, "reason": reason, "action": action,
        "request_id": s.request_id, "expected": s.expected, "actual": actual,
        "running": s.running, "success": true,
        "upgrading": s.running,
        "starting_secs": s.starting_secs,
        "phase": phase_wire(&s.phase),
        "seq": s.seq,
        "instance": super::instance_id(),
        "budget": s.budget,
        "peak_tree_rss_kb": s.peak_tree_rss_kb,
        "recovery_required": s.recovery_required,
        "recovery_error": s.recovery_error,
        "fetched": s.fetched,
        "resolved_version": s.resolved_version,
        "message": s.message,
        "error": s.error,
    })
}

use crate::install::removal::{
    remove as remove_kernel_files, RemovalError as RemoveKernelFilesError,
};

pub(super) async fn kernel_uninstall(
    State(state): State<AppState>,
    req: Request<axum::body::Body>,
) -> axum::response::Response {
    if !check_token(&state.token, &req) {
        return err_json(StatusCode::UNAUTHORIZED, "invalid token");
    }
    let _operation = match begin_operation(&state) {
        Ok(guard) => guard,
        Err(response) => return *response,
    };
    let was_running = state.kernel.status_now().running;
    state.kernel.stop().await;
    state.invalidate_auth_cache();
    if let Some(error) = super::lifecycle::stop_verification_error(&state.kernel) {
        state.events.invalidate();
        return err_json(StatusCode::INTERNAL_SERVER_ERROR, &error);
    }
    let home = state.home_dir.clone();
    let var = state.var_dir.clone();
    let res = tokio::task::spawn_blocking(move || {
        remove_kernel_files(std::path::Path::new(&home), std::path::Path::new(&var))
    })
    .await
    .unwrap_or_else(|e| {
        Err(RemoveKernelFilesError::PartialRemoval(format!(
            "卸载文件操作异常退出，文件状态待恢复: {e}"
        )))
    });

    let warnings = match res {
        Ok(warnings) => warnings,
        Err(RemoveKernelFilesError::BeforeRemoval(error)) => {
            if was_running {
                let kernel = Arc::clone(&state.kernel);
                let _ = tokio::task::spawn_blocking(move || kernel.spawn()).await;
            }
            state.invalidate_auth_cache();
            state.events.invalidate();
            return err_json(StatusCode::INTERNAL_SERVER_ERROR, &error);
        }
        Err(RemoveKernelFilesError::PartialRemoval(error)) => {
            state.invalidate_auth_cache();
            state.kernel.invalidate_version();
            state.install.block_recovery(error.clone());
            state.events.invalidate();
            return err_json(StatusCode::INTERNAL_SERVER_ERROR, &error);
        }
    };
    state.invalidate_auth_cache();
    state.kernel.invalidate_version();
    // 读+可能写 ui 配置文件:与全库 async 卫生纪律一致,移入 spawn_blocking
    let ui_cfg = state.ui_config_file.clone();
    let entry_result =
        tokio::task::spawn_blocking(move || sync_main_entry(std::path::Path::new(&ui_cfg), false))
            .await
            .unwrap_or_else(|e| Err(std::io::Error::other(format!("spawn_blocking join: {e}"))));
    state.events.invalidate();
    if let Err(e) = entry_result {
        return err_json(
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("内核运行环境与版本钉已删除且不可回滚；桌面入口更新失败: {e}"),
        );
    }
    let mut message = "内核已卸载，用户配置、记忆与管理员认证已保留".to_string();
    if !warnings.is_empty() {
        message.push_str(&format!("；{}", warnings.join("；")));
        return Json(json!({"ok": true, "success": true, "message": message})).into_response();
    }
    Json(json!({"ok": true, "success": true, "code": "kernel_uninstalled", "message": message}))
        .into_response()
}

pub(super) async fn kernel_pin(
    State(state): State<AppState>,
    req: Request<axum::body::Body>,
) -> axum::response::Response {
    if !check_token(&state.token, &req) {
        return err_json(StatusCode::UNAUTHORIZED, "invalid token");
    }
    let _operation = match begin_operation(&state) {
        Ok(guard) => guard,
        Err(response) => return *response,
    };
    let body = match axum::body::to_bytes(req.into_body(), 4 * 1024).await {
        Ok(b) => b,
        Err(e) => return err_json(StatusCode::BAD_REQUEST, &e.to_string()),
    };
    let req: InstallReq = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(e) => return err_json(StatusCode::BAD_REQUEST, &e.to_string()),
    };
    if req.version.is_empty() {
        return err_json(StatusCode::BAD_REQUEST, "缺少 version");
    }
    // 版本钉会被安装脚本拼回 `qwenpaw=={pin}`,必须与安装入口同一白名单;
    // 且钉语义是"精确恢复",latest/beta 不是合法钉值(venv 重建会还原成
    // `qwenpaw==latest` 这类坏规格)
    let Some(version) = crate::version::exact_version(&req.version) else {
        return err_json(StatusCode::BAD_REQUEST, "版本钉仅接受合法的精确版本号");
    };
    let pin_path = format!("{}/qwenpaw-version", state.var_dir);
    let pin_content = format!("{version}\n");
    let wrote = tokio::task::spawn_blocking(move || {
        crate::install::atomic_write_0600(&pin_path, &pin_content)
    })
    .await
    .unwrap_or_else(|e| Err(std::io::Error::other(e)));
    match wrote {
        Ok(_) => {
            state.events.invalidate();
            Json(json!({"ok": true, "message": format!("版本钉已更新: {version}")})).into_response()
        }
        Err(e) => err_json(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::test_support::{install_python, TestDir};

    #[tokio::test]
    async fn install_precondition_rejects_stale_tabs_and_previous_instances_before_work() {
        let dir = TestDir::new("install-precondition");
        let state = dir.state(crate::api::test_support::free_port());
        for (seq, instance) in [(1, super::super::instance_id()), (0, "previous")] {
            let mut req = install_request(&state, "");
            *req.body_mut() = axum::body::Body::from(
                json!({"version":"2.0.0", "task":{
                    "seq":seq,"instance":instance,"request_id":"abcdef0123456789abcdef0123456789"
                }})
                .to_string(),
            );
            let result = kernel_install(State(state.clone()), req).await;
            assert_eq!(result.status(), StatusCode::CONFLICT);
            let bytes = axum::body::to_bytes(result.into_body(), 4096)
                .await
                .unwrap();
            let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(body["code"], "stale_task");
            assert_eq!(body["action"], "refresh");
            assert_eq!(state.install.snapshot().seq, 0);
        }
    }

    #[tokio::test]
    async fn guarded_install_consumes_its_baseline_once_even_after_worker_exit() {
        let dir = TestDir::new("install-guard");
        let state = dir.state(crate::api::test_support::free_port());
        install_python_with_installer_recorder(&dir, &state);
        let id = "abcdef0123456789abcdef0123456789";
        let request = |id: &str| {
            let mut req = install_request(&state, "");
            *req.body_mut() = axum::body::Body::from(
                json!({"version":"V2.0.0", "mirror":"", "task":{
                    "seq":0,"instance":super::super::instance_id(),"request_id":id
                }})
                .to_string(),
            );
            req
        };
        let mut denied = request(id);
        denied.headers_mut().clear();
        assert_eq!(
            kernel_install(State(state.clone()), denied).await.status(),
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            kernel_install(State(state.clone()), request("invalid"))
                .await
                .status(),
            StatusCode::BAD_REQUEST
        );
        assert_eq!(state.install.snapshot().seq, 0);
        let (a, b) = tokio::join!(
            kernel_install(State(state.clone()), request(id)),
            kernel_install(
                State(state.clone()),
                request("123456789abcdef0123456789abcdef0")
            )
        );
        let (winner, loser) = if a.status() == StatusCode::OK {
            (a, b)
        } else {
            (b, a)
        };
        assert!(wait_for_install(&state).await);
        assert_eq!(winner.status(), StatusCode::OK);
        assert_eq!(loser.status(), StatusCode::CONFLICT);
        let receipt: serde_json::Value = serde_json::from_slice(
            &axum::body::to_bytes(winner.into_body(), 4096)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(receipt["seq"], 1);
        assert_eq!(
            kernel_install(State(state.clone()), request(id))
                .await
                .status(),
            StatusCode::CONFLICT
        );
        let status = task_status(&state.install.snapshot());
        assert_eq!(status["seq"], 1);
        assert_eq!(status["request_id"], receipt["request_id"]);
        assert!(status["request_id"].is_string());
        assert_eq!(status["expected"], "2.0.0");
        assert_eq!(status["code"], "install_failed", "{status}");
        assert_eq!(status["action"], "check_logs");
        assert!(status["actual"].is_null());
        assert!(status["reason"].is_string());
    }

    #[test]
    fn install_mirror_distinguishes_omitted_from_official_and_invalid() {
        let parse = |body: &str| serde_json::from_str::<InstallReq>(body).map(|req| req.mirror);
        assert_eq!(parse(r#"{"version":"latest"}"#).unwrap(), None);
        assert_eq!(
            parse(r#"{"version":"latest","mirror":""}"#).unwrap(),
            Some(String::new())
        );
        assert!(parse(r#"{"version":"latest","mirror":null}"#).is_err());
        assert!(parse(r#"{"version":"latest","task":null}"#).is_err());
    }

    fn install_request(state: &AppState, mirror: &str) -> Request<axum::body::Body> {
        Request::builder()
            .method("POST")
            .header("X-Supervisor-Token", &state.token)
            .body(axum::body::Body::from(
                json!({"version": "V2.0.0", "mirror": mirror}).to_string(),
            ))
            .unwrap()
    }

    fn install_python_with_installer_recorder(dir: &TestDir, state: &AppState) {
        install_python(
            dir,
            state,
            r#"
import json, os, shutil, time
if sys.argv[1:3] == ['-m', 'pip']:
    (root / 'bootstrap.json').write_text(json.dumps({
        'argv': sys.argv[1:], 'python': sys.argv[0],
        'cache': os.environ.get('PIP_CACHE_DIR'),
        'custom_index': os.environ.get('PIP_INDEX_URL') == 'https://mirror.example/custom/simple/',
    }))
    (root / 'bootstrap-started').touch()
    while (root / 'block-bootstrap').exists() and not (root / 'release-bootstrap').exists():
        time.sleep(0.01)
    shutil.copy2(sys.argv[0], pathlib.Path(sys.argv[0]).with_name('uv'))
    sys.exit(0)
if pathlib.Path(sys.argv[0]).name == 'uv' and sys.argv[1:3] == ['pip', 'install']:
    if not (root / 'bootstrap-started').exists():
        sys.exit(2)
    (root / 'uv.json').write_text(json.dumps({
        'argv': sys.argv[1:], 'program': sys.argv[0],
        'cache': os.environ.get('UV_CACHE_DIR'), 'index': os.environ.get('UV_DEFAULT_INDEX'),
    }))
    sys.exit(1)
"#,
        );
    }

    fn assert_installer_calls(dir: &TestDir, state: &AppState, index: &str) {
        let record = |name: &str| -> serde_json::Value {
            let bytes = std::fs::read(dir.0.join(name)).unwrap_or_else(|err| {
                panic!(
                    "read {name}: {err}; installer error: {}",
                    state.install.snapshot().error
                )
            });
            serde_json::from_slice(&bytes).unwrap()
        };
        let bootstrap = record("bootstrap.json");
        let uv = record("uv.json");
        let lock = crate::install::base_path_patch::bootstrap_lock().unwrap();
        assert_eq!(
            bootstrap["argv"],
            json!([
                "-m",
                "pip",
                "install",
                "--upgrade",
                "--disable-pip-version-check",
                "--require-hashes",
                "--no-deps",
                "--requirement",
                lock.to_str().unwrap()
            ])
        );
        let python = bootstrap["python"].as_str().unwrap();
        assert!(python.starts_with(&format!("{}/.venv.staging.", state.home_dir)));
        assert!(python.ends_with("/bin/python3"));
        assert_eq!(
            uv["program"],
            std::path::Path::new(python)
                .with_file_name("uv")
                .to_str()
                .unwrap()
        );
        assert_eq!(
            uv["argv"],
            json!([
                "pip",
                "install",
                "--upgrade",
                "qwenpaw==2.0.0",
                "--python",
                python
            ])
        );
        assert_eq!(bootstrap["cache"], format!("{}/pip-cache", state.var_dir));
        assert_eq!(uv["cache"], format!("{}/uv-cache-v2", state.var_dir));
        assert_eq!(uv["index"], index);
        assert!(std::path::Path::new(&state.var_dir)
            .join("pip-cache")
            .is_dir());
        assert!(std::path::Path::new(&state.var_dir)
            .join("uv-cache-v2")
            .is_dir());
        if !index.is_empty() {
            assert_eq!(bootstrap["custom_index"], true);
        }
    }

    async fn wait_for_path(path: &std::path::Path) -> bool {
        // 受理返回后 worker 仍需调度并创建子进程；高负载 CI 中 3 秒不足以覆盖该窗口。
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
        while !path.exists() && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        path.exists()
    }

    async fn wait_for_install(state: &AppState) -> bool {
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(3);
        while state.install.is_busy() && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        !state.install.is_busy()
    }

    #[tokio::test]
    async fn invalid_mirror_is_rejected_without_install_or_config_side_effects() {
        let dir = TestDir::new("invalid-install-mirror");
        let state = dir.state(crate::api::test_support::free_port());
        install_python_with_installer_recorder(&dir, &state);
        let mirror_file = std::path::Path::new(&state.var_dir).join("pip-mirror");
        let bootstrap_started = dir.0.join("bootstrap-started");
        std::fs::write(dir.0.join("block-bootstrap"), "block").unwrap();

        let response = kernel_install(
            axum::extract::State(state.clone()),
            install_request(&state, "https://mirror.example/simple;bad"),
        )
        .await;
        let status = response.status();
        let snapshot = state.install.snapshot();
        if snapshot.seq != 0 {
            let _ = wait_for_path(&bootstrap_started).await;
        }
        let _ = std::fs::write(dir.0.join("release-bootstrap"), "release");
        let settled = wait_for_install(&state).await;
        if !settled {
            let _ = state.install.shutdown(std::time::Duration::from_secs(3));
        }

        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(
            snapshot.seq, 0,
            "invalid input must not create an install task"
        );
        assert!(!snapshot.running);
        assert!(
            !bootstrap_started.exists(),
            "invalid input must not invoke bootstrap"
        );
        assert!(
            !dir.0.join("uv.json").exists(),
            "invalid input must not invoke uv"
        );
        assert!(!std::path::Path::new(&state.var_dir)
            .join("qwenpaw-upgrade.log.pip")
            .exists());
        assert!(
            !mirror_file.exists(),
            "invalid input must not write mirror config"
        );
        assert!(settled, "no installation worker should need cleanup");
    }

    #[tokio::test]
    async fn accepted_mirror_is_snapshotted_before_a_later_mirror_change() {
        let dir = TestDir::new("install-mirror-snapshot");
        let state = dir.state(crate::api::test_support::free_port());
        let events = state.events.subscribe();
        install_python_with_installer_recorder(&dir, &state);
        let bootstrap_started = dir.0.join("bootstrap-started");
        std::fs::write(dir.0.join("block-bootstrap"), "block").unwrap();

        let response = kernel_install(
            axum::extract::State(state.clone()),
            install_request(&state, "https://mirror.example/custom/simple/"),
        )
        .await;
        let status = response.status();
        let started = wait_for_path(&bootstrap_started).await;
        let setter_rejected = state
            .core
            .set_mirror("https://later.example/other/simple")
            .is_err();
        let mirror_store_updated =
            crate::mirror::write(&state.var_dir, "https://later.example/other/simple").is_ok();
        let _ = std::fs::write(dir.0.join("release-bootstrap"), "release");
        let settled = wait_for_install(&state).await;
        if !settled {
            let _ = state.install.shutdown(std::time::Duration::from_secs(3));
        }

        assert_eq!(status, StatusCode::OK);
        assert!(events.has_changed().unwrap());
        assert!(
            started,
            "accepted install should invoke bootstrap: {}",
            state.install.snapshot().error
        );
        assert!(
            setter_rejected,
            "the management setter rejects concurrent changes"
        );
        assert!(
            mirror_store_updated,
            "the persisted mirror can change independently"
        );
        assert!(settled, "installer should finish after release");
        assert_installer_calls(&dir, &state, "https://mirror.example/custom/simple/");
    }

    #[tokio::test]
    async fn protected_install_leaves_a_recoverable_archive_after_installer_failure() {
        use std::{
            fs,
            os::unix::fs::{symlink, PermissionsExt},
            path::Path,
        };
        let dir = TestDir::new("protected-install");
        let mut state = dir.state(crate::api::test_support::free_port());
        let data = Path::new(&state.share_dir).join(".qwenpaw");
        let secret = data.with_file_name(".qwenpaw.secret");
        fs::create_dir(&data).unwrap();
        fs::create_dir(&secret).unwrap();
        state.core.share_dir = data.to_string_lossy().into_owned();
        fs::write(data.join("memory"), b"before-install").unwrap();
        fs::write(secret.join("test-marker"), b"synthetic").unwrap();
        symlink(dir.0.join("not-in-snapshot"), data.join("external")).unwrap();
        install_python_with_installer_recorder(&dir, &state);
        let request = || {
            Request::builder()
                .method("POST")
                .header("X-Supervisor-Token", &state.token)
                .body(axum::body::Body::from(
                    r#"{"version":"2.0.0","backup":true}"#,
                ))
                .unwrap()
        };
        let submit = || kernel_install(State(state.clone()), request());
        assert_eq!(submit().await.status(), StatusCode::OK);
        assert!(wait_for_install(&state).await);
        assert!(
            dir.0.join("uv.json").is_file(),
            "{}",
            state.install.snapshot().error
        );
        assert_eq!(phase_wire(&state.install.snapshot().phase), "failed");
        let archive = Path::new(&state.var_dir).join("preinstall-data.tar");
        assert_eq!(
            fs::metadata(&archive).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let original = fs::read(&archive).unwrap();
        fs::write(data.join("memory"), b"changed").unwrap();
        fs::remove_file(dir.0.join("uv.json")).unwrap();
        assert_eq!(submit().await.status(), StatusCode::OK);
        assert!(wait_for_install(&state).await);
        assert!(!dir.0.join("uv.json").exists());
        assert!(state.install.snapshot().error.contains("已有"));
        assert_eq!(fs::read(&archive).unwrap(), original);
        let restore = dir.0.join("restore-private");
        fs::create_dir(&restore).unwrap();
        assert!(std::process::Command::new("/usr/bin/tar")
            .args(["-xf"])
            .arg(&archive)
            .arg("-C")
            .arg(&restore)
            .status()
            .unwrap()
            .success());
        assert_eq!(
            fs::read(restore.join(".qwenpaw/memory")).unwrap(),
            b"before-install"
        );
        assert_eq!(
            fs::read(restore.join(".qwenpaw.secret/test-marker")).unwrap(),
            b"synthetic"
        );
        assert!(restore.join(".qwenpaw/external").is_symlink());
    }

    #[tokio::test]
    async fn empty_mirror_keeps_the_official_pip_index_semantics() {
        let dir = TestDir::new("install-empty-mirror");
        let state = dir.state(crate::api::test_support::free_port());
        install_python_with_installer_recorder(&dir, &state);
        let bootstrap_started = dir.0.join("bootstrap-started");

        let response = kernel_install(
            axum::extract::State(state.clone()),
            install_request(&state, ""),
        )
        .await;
        let status = response.status();
        let started = wait_for_path(&bootstrap_started).await;
        let settled = wait_for_install(&state).await;
        if !settled {
            let _ = state.install.shutdown(std::time::Duration::from_secs(3));
        }

        assert_eq!(status, StatusCode::OK);
        assert!(started, "accepted install should invoke bootstrap");
        assert!(settled, "installer should finish");
        assert_installer_calls(&dir, &state, "");
    }

    #[test]
    fn version_index_uses_the_selected_mirror_and_rejects_invalid_values() {
        assert_eq!(
            version_index_url("").unwrap().as_str(),
            "https://pypi.org/simple/qwenpaw/"
        );
        assert_eq!(
            version_index_url("https://pypi.tuna.tsinghua.edu.cn/simple")
                .unwrap()
                .as_str(),
            "https://pypi.tuna.tsinghua.edu.cn/simple/qwenpaw/"
        );
        assert_eq!(
            version_index_url("https://mirrors.aliyun.com/pypi/simple/")
                .unwrap()
                .as_str(),
            "https://mirrors.aliyun.com/pypi/simple/qwenpaw/"
        );
        assert!(version_index_url("https://mirrors.aliyun.com/pypi/simple/;bad").is_err());
    }

    #[tokio::test]
    async fn kernel_versions_queries_a_local_simple_index() {
        use std::{
            io::{Read, Write},
            net::TcpListener,
            thread,
        };

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0u8; 2048];
            let read = stream.read(&mut request).unwrap();
            let request = String::from_utf8_lossy(&request[..read]);
            assert!(request.starts_with("GET /simple/qwenpaw/ HTTP/1.1"));
            let mut releases: Vec<String> = (0..11)
                .map(|n| format!("<a href='qwenpaw-3.{n}.0-py3-none-any.whl'>stable</a>"))
                .collect();
            releases.push("<a href='qwenpaw-4.0.0b1.zip'>beta</a>".into());
            let body = releases.join("");
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(response.as_bytes()).unwrap();
        });
        let dir = TestDir::new("local-version-index");
        let state = dir.state(crate::api::test_support::free_port());
        std::fs::write(
            std::path::Path::new(&state.var_dir).join("pip-mirror"),
            format!("http://{address}/simple\n"),
        )
        .unwrap();
        let request = Request::builder()
            .method("GET")
            .header("X-Supervisor-Token", &state.token)
            .body(axum::body::Body::empty())
            .unwrap();

        let response = kernel_versions(axum::extract::State(state), request).await;
        server.join().unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), 4096)
            .await
            .unwrap();
        let value: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(value["latest_stable"], "3.10.0");
        assert_eq!(value["latest_beta"], "4.0.0b1");
        let versions = value["versions"].as_array().unwrap();
        assert_eq!(versions.len(), 10);
        assert_eq!(versions.first().unwrap()["version"], "4.0.0b1");
        assert_eq!(versions.last().unwrap()["version"], "3.2.0");
    }

    #[tokio::test]
    async fn environment_check_is_authenticated_and_only_returns_tool_facts() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TestDir::new("tool-environment");
        let state = dir.state(crate::api::test_support::free_port());
        let request = |token: &str| {
            Request::builder()
                .uri("/kernel/environment")
                .header("X-Supervisor-Token", token)
                .body(axum::body::Body::empty())
                .unwrap()
        };
        assert_eq!(
            environment(State(state.clone()), request(""))
                .await
                .status(),
            StatusCode::UNAUTHORIZED
        );
        let bin = dir.0.join("home/venv/bin");
        std::fs::create_dir_all(&bin).unwrap();
        for name in [
            "python3", "pip", "uv", "node", "npm", "npx", "git", "go", "rustc", "java", "php",
        ] {
            let path = bin.join(name);
            std::fs::write(
                &path,
                r#"#!/bin/sh
[ -z "${VIRTUAL_ENV+x}" ] && [ "$#" = 1 ] || exit 1
case "${0##*/} $1" in
 'python3 --version') echo Python 3.12.4;;
 'pip --version')
    sleep 1.5
    [ -f "${0%/*}/uv-checked" ] || exit 1
    echo "pip 26.2.2 from /private/path";;
 'uv --version') touch "${0%/*}/uv-checked"; echo 'uv 0.13.12';;
 'node --version') echo v24.0.1;;
 'go version') echo 'go version go1.22.0 linux/amd64';;
 'java -version') echo 'openjdk version "21.0.4"' >&2;;
 *) echo private-error >&2; exit 1;;
esac
"#,
            )
            .unwrap();
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let response = environment(State(state.clone()), request(&state.token)).await;
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(response.into_body(), 4096)
            .await
            .unwrap();
        let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert!(!body.to_string().contains("private"));
        assert_eq!(body["venv"], true);
        let tools = body["tools"].as_array().unwrap();
        let tool = |name: &str| tools.iter().find(|t| t["name"] == name).unwrap();
        assert_eq!(tool("python3")["source"], "venv");
        assert_eq!(tool("python3")["version"], "3.12.4");
        assert_eq!(tools[1]["name"], "pip");
        assert_eq!(tool("pip")["status"], "ready");
        assert_eq!(tool("pip")["version"], "26.2.2");
        assert_eq!(tool("uv")["version"], "0.13.12");
        assert_eq!(tool("node")["version"], "24.0.1");
        assert_eq!(tool("go")["version"], "1.22.0");
        assert_eq!(tool("java")["version"], "21.0.4");
        assert_eq!(tool("git")["status"], "failed");
        assert!(!state.install.is_busy());
    }

    #[tokio::test]
    async fn release_notes_reject_invalid_versions_before_fetching() {
        let dir = TestDir::new("release-notes-invalid-version");
        for version in ["latest", "2.3.0/../../x", "1.0?a=b", "1.0#f"] {
            let state = dir.state(crate::api::test_support::free_port());
            let request = Request::builder()
                .method("GET")
                .uri("/kernel/release-notes")
                .header("X-Supervisor-Token", &state.token)
                .body(axum::body::Body::empty())
                .unwrap();

            let response = kernel_release_notes(
                axum::extract::State(state),
                axum::extract::Query(ReleaseNotesQuery {
                    version: version.into(),
                }),
                request,
            )
            .await;
            assert_eq!(
                response.status(),
                StatusCode::BAD_REQUEST,
                "accepted {version:?}"
            );
        }
    }

    #[tokio::test]
    async fn invalid_persisted_version_mirror_returns_bad_gateway_without_fallback() {
        let dir = TestDir::new("invalid-version-mirror");
        let state = dir.state(crate::api::test_support::free_port());
        std::fs::write(
            std::path::Path::new(&state.var_dir).join("pip-mirror"),
            "https://mirror.example/simple;bad\n",
        )
        .unwrap();
        let request = Request::builder()
            .method("GET")
            .header("X-Supervisor-Token", &state.token)
            .body(axum::body::Body::empty())
            .unwrap();

        let response = kernel_versions(axum::extract::State(state), request).await;
        assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
        let body = axum::body::to_bytes(response.into_body(), 4096)
            .await
            .unwrap();
        let value: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert!(value["message"].as_str().unwrap().contains("镜像地址无效"));
    }

    #[test]
    fn kernel_uninstall_removes_only_runtime_and_pin() {
        let dir = std::env::temp_dir().join(format!("qwenpaw-uninstall-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let home = dir.join("home");
        let var = dir.join("var");
        let share = dir.join("share");
        std::fs::create_dir_all(home.join("venv/bin")).unwrap();
        std::fs::create_dir_all(&var).unwrap();
        std::fs::create_dir_all(&share).unwrap();
        std::fs::write(home.join("venv/bin/python3"), "runtime").unwrap();
        std::fs::write(var.join("qwenpaw-version"), "2.3.0b2\n").unwrap();
        std::fs::write(share.join("config.json"), "keep").unwrap();
        let warnings = remove_kernel_files(&home, &var).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        assert!(!home.join("venv").exists());
        assert!(!var.join("qwenpaw-version").exists());
        assert_eq!(
            std::fs::read_to_string(share.join("config.json")).unwrap(),
            "keep"
        );
        assert!(remove_kernel_files(&home, &var).unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn uninstall_request(state: &AppState) -> Request<axum::body::Body> {
        Request::builder()
            .method("POST")
            .header("X-Supervisor-Token", &state.token)
            .body(axum::body::Body::empty())
            .unwrap()
    }

    fn pin_request(state: &AppState, version: &str) -> Request<axum::body::Body> {
        Request::builder()
            .method("POST")
            .header("X-Supervisor-Token", &state.token)
            .body(axum::body::Body::from(
                json!({"version": version}).to_string(),
            ))
            .unwrap()
    }

    async fn response_json(response: axum::response::Response) -> serde_json::Value {
        let body = axum::body::to_bytes(response.into_body(), 4096)
            .await
            .unwrap();
        serde_json::from_slice(&body).unwrap()
    }

    fn seed_auth_display_cache(state: &AppState) -> u64 {
        let mut cache = state.auth_cache.lock();
        cache.at = Some(std::time::Instant::now());
        cache.status = "protected".into();
        cache.generation
    }

    fn assert_auth_display_cache_invalidated(state: &AppState, previous_generation: u64) {
        let cache = state.auth_cache.lock();
        assert!(cache.at.is_none());
        assert!(cache.status.is_empty());
        assert!(cache.generation > previous_generation);
    }

    #[tokio::test]
    async fn kernel_pin_publishes_after_persisting_the_new_pin() {
        let dir = TestDir::new("kernel-pin-notification");
        let state = dir.state(crate::api::test_support::free_port());
        let events = state.events.subscribe();

        let response = kernel_pin(State(state.clone()), pin_request(&state, "V2.3.0")).await;

        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            std::fs::read_to_string(std::path::Path::new(&state.var_dir).join("qwenpaw-version"))
                .unwrap(),
            "2.3.0\n"
        );
        assert!(events.has_changed().unwrap());
    }

    #[tokio::test]
    async fn kernel_uninstall_publishes_recovery_state_for_pending_removal() {
        let dir = TestDir::new("uninstall-pending-journal-notification");
        let state = dir.state(crate::api::test_support::free_port());
        let journal = std::path::Path::new(&state.var_dir).join("kernel-uninstall.json");
        std::fs::write(&journal, "pending").unwrap();
        let events = state.events.subscribe();
        let auth_generation = seed_auth_display_cache(&state);

        let response = kernel_uninstall(State(state.clone()), uninstall_request(&state)).await;

        assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
        assert_auth_display_cache_invalidated(&state, auth_generation);
        assert!(events.has_changed().unwrap());
        let snapshot: serde_json::Value =
            serde_json::from_str(&crate::api::render_snapshot(&state)).unwrap();
        assert_eq!(snapshot["install"]["recovery_required"], true);
    }

    #[tokio::test]
    async fn kernel_uninstall_does_not_touch_files_after_unclean_stop() {
        let dir = TestDir::new("uninstall-unclean-stop");
        let state = dir.state(crate::api::test_support::free_port());
        let home = std::path::Path::new(&state.home_dir);
        let var = std::path::Path::new(&state.var_dir);
        std::fs::create_dir_all(home.join("venv")).unwrap();
        std::fs::write(home.join("venv/runtime"), "keep").unwrap();
        std::fs::write(var.join("qwenpaw-version"), "2.3.0\n").unwrap();
        std::fs::create_dir(var.join("kernel.pid")).unwrap();
        let auth_generation = seed_auth_display_cache(&state);

        let response = kernel_uninstall(State(state.clone()), uninstall_request(&state)).await;
        assert_auth_display_cache_invalidated(&state, auth_generation);
        let status = response.status();
        let value = response_json(response).await;

        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(value["success"], false);
        assert_eq!(
            std::fs::read_to_string(home.join("venv/runtime")).unwrap(),
            "keep"
        );
        assert_eq!(
            std::fs::read_to_string(var.join("qwenpaw-version")).unwrap(),
            "2.3.0\n"
        );
    }

    #[tokio::test]
    async fn kernel_uninstall_rejects_non_directory_runtime_before_moving_pin() {
        let dir = TestDir::new("uninstall-runtime-residue");
        let state = dir.state(crate::api::test_support::free_port());
        let home = std::path::Path::new(&state.home_dir);
        let var = std::path::Path::new(&state.var_dir);
        std::fs::write(home.join("venv"), "not-a-directory").unwrap();
        std::fs::write(var.join("qwenpaw-version"), "2.3.0\n").unwrap();
        let response = kernel_uninstall(State(state.clone()), uninstall_request(&state)).await;
        assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(response_json(response).await["success"], false);
        assert_eq!(
            std::fs::read_to_string(home.join("venv")).unwrap(),
            "not-a-directory"
        );
        assert_eq!(
            std::fs::read_to_string(var.join("qwenpaw-version")).unwrap(),
            "2.3.0\n"
        );
        assert!(!var.join("kernel-uninstall.json").exists());
    }

    #[tokio::test]
    async fn kernel_uninstall_reports_desktop_sync_failure_after_removal() {
        let dir = TestDir::new("uninstall-desktop-sync");
        let state = dir.state(crate::api::test_support::free_port());
        let home = std::path::Path::new(&state.home_dir);
        let var = std::path::Path::new(&state.var_dir);
        std::fs::create_dir_all(home.join("venv/bin")).unwrap();
        std::fs::write(home.join("venv/bin/python3"), "runtime").unwrap();
        std::fs::write(var.join("qwenpaw-version"), "2.3.0\n").unwrap();
        let events = state.events.subscribe();
        let auth_generation = seed_auth_display_cache(&state);

        let response = kernel_uninstall(State(state.clone()), uninstall_request(&state)).await;
        assert_auth_display_cache_invalidated(&state, auth_generation);
        let status = response.status();
        let value = response_json(response).await;
        let message = value["message"].as_str().unwrap_or_default();

        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(value["success"], false);
        assert!(events.has_changed().unwrap());
        assert!(!home.join("venv").exists());
        assert!(!var.join("qwenpaw-version").exists());
        assert!(message.contains("桌面入口更新失败"), "{message}");
        assert!(message.contains("不可回滚"), "{message}");
    }
}
