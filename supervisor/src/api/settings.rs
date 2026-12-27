#[cfg(test)]
use std::sync::Arc;

use axum::{
    extract::State,
    http::{Request, StatusCode},
    response::IntoResponse,
    Json,
};
use serde_json::json;

use super::{
    begin_operation, check_token, err_json, err_json_code, management_error_response, AppState,
};

pub(super) async fn kernel_reset_auth(
    State(state): State<AppState>,
    req: Request<axum::body::Body>,
) -> axum::response::Response {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Input {
        password: String,
    }
    if !check_token(&state.token, &req) {
        return err_json(StatusCode::UNAUTHORIZED, "invalid token");
    }
    let Ok(bytes) = axum::body::to_bytes(req.into_body(), 8192).await else {
        return err_json(StatusCode::BAD_REQUEST, "密码请求过大或无效");
    };
    if !serde_json::from_slice::<Input>(&bytes).is_ok_and(|v| !v.password.trim().is_empty()) {
        return err_json(StatusCode::BAD_REQUEST, "请提供非空的新密码");
    }
    let _operation = match begin_operation(&state) {
        Ok(guard) => guard,
        Err(response) => return *response,
    };
    let unavailable = || {
        err_json(
            StatusCode::SERVICE_UNAVAILABLE,
            "请确认已启动带本版密码恢复适配的 QwenPaw 内核",
        )
    };
    if !state.kernel.supports_native_proxy() {
        if state.kernel.native_proxy_restart_required() {
            return err_json_code(
                StatusCode::SERVICE_UNAVAILABLE,
                "native_auth_adopted_restart_required",
                "当前内核由管理服务重启后接管，请先在概览重启 QwenPaw 服务，再重置密码",
            );
        }
        return unavailable();
    }
    let Ok(request) = Request::post(format!(
        "{}/api/auth/fnos-admin-password",
        state.kernel.base_path()
    ))
    .header("x-fnos-entry-command", "admin-password")
    .header("content-type", "application/json")
    .body(axum::body::Body::from(bytes)) else {
        return unavailable();
    };
    match tokio::time::timeout(
        std::time::Duration::from_secs(6),
        crate::entry_login::send(&state.kernel, request),
    )
    .await
    {
        Ok(Ok(reply)) => match reply.status() {
            StatusCode::NO_CONTENT => Json(json!({"success":true})).into_response(),
            StatusCode::CONFLICT => err_json_code(
                StatusCode::CONFLICT,
                "native_auth_uninitialized",
                "未启用原生鉴权或尚无已注册账号",
            ),
            StatusCode::PRECONDITION_FAILED => err_json_code(
                StatusCode::CONFLICT,
                "native_auth_mismatch",
                "原生账号与飞牛入口绑定不一致，未更改",
            ),
            StatusCode::SERVICE_UNAVAILABLE => err_json_code(
                StatusCode::SERVICE_UNAVAILABLE,
                "native_auth_unconfirmed",
                "无法确认账号记录或写入结果，请核对内核状态",
            ),
            _ => unavailable(),
        },
        _ => err_json_code(
            StatusCode::SERVICE_UNAVAILABLE,
            "native_auth_no_ack",
            "未收到内核确认，请先用新密码尝试登录",
        ),
    }
}

#[derive(serde::Deserialize)]
struct PortReq {
    port: serde_json::Value,
    public: Option<bool>,
}

#[derive(serde::Deserialize)]
struct MirrorReq {
    mirror: String,
}

pub(super) async fn mirror_get(
    State(state): State<AppState>,
    req: Request<axum::body::Body>,
) -> axum::response::Response {
    if !check_token(&state.token, &req) {
        return err_json(StatusCode::UNAUTHORIZED, "invalid token");
    }
    match crate::mirror::read(&state.var_dir) {
        Ok(mirror) => Json(json!({"success": true, "mirror": mirror})).into_response(),
        Err(error) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({
                "success": false,
                "mirror": "",
                "message": format!("下载源读取失败: {error}")
            })),
        )
            .into_response(),
    }
}

pub(super) async fn mirror_set(
    State(state): State<AppState>,
    req: Request<axum::body::Body>,
) -> axum::response::Response {
    if !check_token(&state.token, &req) {
        return err_json(StatusCode::UNAUTHORIZED, "invalid token");
    }
    let body = match axum::body::to_bytes(req.into_body(), 4 * 1024).await {
        Ok(body) => body,
        Err(error) => return err_json(StatusCode::BAD_REQUEST, &error.to_string()),
    };
    let request = match serde_json::from_slice::<MirrorReq>(&body) {
        Ok(request) => request,
        Err(error) => return err_json(StatusCode::BAD_REQUEST, &error.to_string()),
    };
    match state.core.set_mirror(&request.mirror) {
        Ok(()) => Json(json!({"success": true, "code": "mirror_saved", "message": "下载源已保存"}))
            .into_response(),
        Err(error) => management_error_response(error),
    }
}

pub(super) async fn port(
    State(state): State<AppState>,
    req: Request<axum::body::Body>,
) -> axum::response::Response {
    settings_request(state, req, true).await
}

pub(super) async fn web_proxy_port_get(
    State(state): State<AppState>,
    req: Request<axum::body::Body>,
) -> axum::response::Response {
    if !check_token(&state.token, &req) {
        return err_json(StatusCode::UNAUTHORIZED, "invalid token");
    }
    let Some(manager) = state.web_proxy.clone() else {
        return err_json(StatusCode::NOT_FOUND, "Web 反代未启用");
    };
    let (port, public) = manager.state().await;
    let mut data = json!({"success":true,"port":port,"public":public});
    match crate::entry_login::selected(&state.kernel.entry_record()) {
        Ok(true) => data["entryLogin"] = json!(true),
        Ok(false) => {}
        Err(_) => return err_json(StatusCode::SERVICE_UNAVAILABLE, "无法确认入口登录状态"),
    }
    Json(data).into_response()
}

pub(super) async fn entry_migrate(
    State(state): State<AppState>,
    req: Request<axum::body::Body>,
) -> axum::response::Response {
    if !check_token(&state.token, &req) {
        return err_json(StatusCode::UNAUTHORIZED, "invalid token");
    }
    let _operation = match begin_operation(&state) {
        Ok(g) => g,
        Err(response) => return *response,
    };
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Proof {
        token: String,
    }
    let Ok(bytes) = axum::body::to_bytes(req.into_body(), 8192).await else {
        return err_json(StatusCode::BAD_REQUEST, "请求无效");
    };
    let Ok(proof) = serde_json::from_slice::<Proof>(&bytes) else {
        return err_json(StatusCode::BAD_REQUEST, "旧会话格式无效");
    };
    match crate::entry_login::migrate(&state.kernel, proof.token).await {
        Ok(()) => {
            state.events.invalidate();
            Json(json!({"success":true})).into_response()
        }
        Err((status, msg)) => err_json(status, msg),
    }
}

pub(super) async fn web_proxy_port_set(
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
        Ok(body) => body,
        Err(error) => return err_json(StatusCode::BAD_REQUEST, &error.to_string()),
    };
    let request = match serde_json::from_slice::<PortReq>(&body) {
        Ok(request) => request,
        Err(error) => return err_json(StatusCode::BAD_REQUEST, &error.to_string()),
    };
    let new_port = match port_number(&request.port) {
        Ok(value) => match crate::runtime_settings::validate_port(
            value,
            state.supervisor_port,
            crate::runtime_settings::PortUsage::WebProxy,
            state.kernel.port(),
        ) {
            Ok(port) => port,
            Err(error) => return port_error_response(error),
        },
        Err(error) => return port_error_response(error),
    };
    let Some(manager) = state.web_proxy.clone() else {
        return err_json_code(
            StatusCode::NOT_FOUND,
            "web_proxy_disabled",
            "Web 反代未启用",
        );
    };
    let public = match request.public {
        Some(public) => public,
        None => manager.state().await.1,
    };
    if public {
        match crate::gateway::public_access_auth_status(&state).await {
            "protected" => {}
            "unknown" => {
                return err_json_code(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "web_proxy_auth_unavailable",
                    "暂时无法确认 QwenPaw 鉴权状态，已保留原端口和访问范围；请稍后重试或检查内核运行状态",
                );
            }
            _ => {
                return err_json_code(
                    StatusCode::CONFLICT,
                    "web_proxy_auth_required",
                    "允许其他设备访问前，请先在飞牛桌面入口启用 QwenPaw 鉴权并完成账号注册",
                );
            }
        }
    }
    match manager.reconfigure(new_port, public).await {
        Ok(port) => {
            state.events.invalidate();
            Json(json!({"success": true, "port": port, "code": "web_proxy_port_changed", "message": "Web 反代端口已切换"}))
                .into_response()
        }
        Err(error) => err_json(
            StatusCode::CONFLICT,
            &format!("无法绑定 Web 反代端口，已保留原端口: {error}"),
        ),
    }
}

fn port_error_response(
    error: crate::runtime_settings::PortValidationError,
) -> axum::response::Response {
    let message = error.message();
    (
        StatusCode::BAD_REQUEST,
        Json(json!({
            "ok": false,
            "success": false,
            "code": error.code,
            "port": error.port,
            "error": message,
            "message": message,
        })),
    )
        .into_response()
}

fn port_number(
    value: &serde_json::Value,
) -> Result<u64, crate::runtime_settings::PortValidationError> {
    if let Some(number) = value.as_u64() {
        return Ok(number);
    }
    Err(crate::runtime_settings::PortValidationError {
        code: crate::runtime_settings::INVALID_PORT_RANGE_CODE,
        port: value
            .as_str()
            .unwrap_or(&value.to_string())
            .chars()
            .take(32)
            .collect(),
    })
}

pub(super) async fn port_check(
    State(state): State<AppState>,
    req: Request<axum::body::Body>,
) -> axum::response::Response {
    if !check_token(&state.token, &req) {
        return err_json(StatusCode::UNAUTHORIZED, "invalid token");
    }
    let mut port_raw: Option<&str> = None;
    let mut usage = crate::runtime_settings::PortUsage::Kernel;
    let mut target_valid = true;
    if let Some(query) = req.uri().query() {
        for pair in query.split('&') {
            let Some((key, value)) = pair.split_once('=') else {
                continue;
            };
            match key {
                "port" => port_raw = Some(value),
                "target" if value == "kernel" => usage = crate::runtime_settings::PortUsage::Kernel,
                "target" if value == "web-proxy" => {
                    usage = crate::runtime_settings::PortUsage::WebProxy
                }
                "target" => target_valid = false,
                _ => {}
            }
        }
    }
    if !target_valid {
        return err_json(
            StatusCode::BAD_REQUEST,
            "预检端口目标无效：target 需为 kernel 或 web-proxy",
        );
    }
    let Some(raw) = port_raw else {
        return port_error_response(crate::runtime_settings::PortValidationError {
            code: crate::runtime_settings::INVALID_PORT_RANGE_CODE,
            port: "缺失".into(),
        });
    };
    match crate::runtime_settings::validate_port_text(
        raw,
        state.supervisor_port,
        usage,
        state.kernel.port(),
    ) {
        Ok(port) => {
            Json(json!({"ok": true, "success": true, "valid": true, "port": port})).into_response()
        }
        Err(error) => port_error_response(error),
    }
}

pub(super) async fn settings(
    State(state): State<AppState>,
    req: Request<axum::body::Body>,
) -> axum::response::Response {
    settings_request(state, req, false).await
}

// Only the latest explicitly asynchronous operation is retained. A receipt is
// scoped to this supervisor and can never confirm a different transaction.
#[derive(Default)]
pub struct SettingsJob {
    seq: u64,
    result: Option<serde_json::Value>,
}

pub(super) async fn settings_status(
    State(state): State<AppState>,
    req: Request<axum::body::Body>,
) -> axum::response::Response {
    if !check_token(&state.token, &req) {
        return err_json(StatusCode::UNAUTHORIZED, "invalid token");
    }
    let job = state.settings_job.lock().unwrap_or_else(|e| e.into_inner());
    let instance = super::instance_id();
    let mut seq = None;
    let mut owner = None;
    for part in req.uri().query().unwrap_or_default().split('&') {
        match part.split_once('=') {
            Some(("seq", value)) if seq.is_none() => seq = Some(value),
            Some(("instance", value)) if owner.is_none() => owner = Some(value),
            Some(("seq" | "instance", _)) => {
                return err_json(StatusCode::BAD_REQUEST, "重复的配置任务标识")
            }
            _ => (),
        }
    }
    if job.seq == 0
        || seq.and_then(|s| s.parse::<u64>().ok()) != Some(job.seq)
        || owner != Some(instance)
    {
        return err_json(StatusCode::NOT_FOUND, "配置任务身份不匹配");
    }
    let mut data = job
        .result
        .clone()
        .unwrap_or_else(|| json!({"running":true}));
    data["seq"] = json!(job.seq);
    data["instance"] = json!(instance);
    Json(data).into_response()
}

fn accept_settings(
    state: AppState,
    patch: crate::runtime_settings::SettingsPatch,
    guard: super::OperationGuard,
) -> axum::response::Response {
    let seq = {
        let mut job = state.settings_job.lock().unwrap_or_else(|e| e.into_inner());
        job.seq += 1;
        job.result = None;
        job.seq
    };
    tokio::spawn(async move {
        // The observer owns the gate even if the browser disconnects or the worker panics.
        let worker = state.clone();
        let result = tokio::spawn(async move { worker.apply_runtime_settings(patch).await }).await;
        let data = match result {
            Ok(Ok(message)) => json!({"running":false,"success":true,"message":message,
                "port":state.kernel.port(),"log_level":state.kernel.log_level()}),
            Ok(Err(error)) => json!({"running":false,"success":false,"message":error.to_string(),
                "code":super::management_error_code(&error)}),
            Err(_) => {
                state.install.block_recovery("配置任务异常退出".into());
                json!({"running":false,"success":false,"message":"配置任务异常退出，请检查恢复状态"})
            }
        };
        let mut job = state.settings_job.lock().unwrap_or_else(|e| e.into_inner());
        job.result = Some(data);
        drop(guard);
    });
    (
        StatusCode::ACCEPTED,
        Json(json!({"seq":seq,"instance":super::instance_id(),"running":true})),
    )
        .into_response()
}

async fn settings_request(
    state: AppState,
    req: Request<axum::body::Body>,
    port_only: bool,
) -> axum::response::Response {
    if !check_token(&state.token, &req) {
        return err_json(StatusCode::UNAUTHORIZED, "invalid token");
    }
    let _operation = match begin_operation(&state) {
        Ok(guard) => guard,
        Err(response) => return *response,
    };
    let asynchronous = req
        .headers()
        .get("prefer")
        .is_some_and(|v| v == "respond-async");
    let body = match axum::body::to_bytes(req.into_body(), 4 * 1024).await {
        Ok(body) => body,
        Err(e) => return err_json(StatusCode::BAD_REQUEST, &e.to_string()),
    };
    let value: serde_json::Value = match serde_json::from_slice(&body) {
        Ok(value) => value,
        Err(e) => return err_json(StatusCode::BAD_REQUEST, &e.to_string()),
    };
    if port_only && value.get("port").is_none_or(serde_json::Value::is_null) {
        return err_json(StatusCode::BAD_REQUEST, "缺少 port 字段");
    }
    if let Some(raw_port) = value.get("port").filter(|value| !value.is_null()) {
        let number = match port_number(raw_port) {
            Ok(number) => number,
            Err(error) => return port_error_response(error),
        };
        if let Err(error) = crate::runtime_settings::validate_port(
            number,
            state.supervisor_port,
            crate::runtime_settings::PortUsage::Kernel,
            state.kernel.port(),
        ) {
            return port_error_response(error);
        }
    }
    let patch = if port_only {
        crate::runtime_settings::SettingsPatch {
            port: value
                .get("port")
                .and_then(serde_json::Value::as_u64)
                .map(|v| v as u16),
            log_level: None,
        }
    } else {
        match serde_json::from_value::<crate::runtime_settings::SettingsPatch>(value) {
            Ok(patch) => patch,
            Err(e) => return err_json(StatusCode::BAD_REQUEST, &e.to_string()),
        }
    };
    if asynchronous {
        if let Err(error) = patch.validate(state.supervisor_port) {
            return management_error_response(error);
        }
        return accept_settings(state, patch, _operation);
    }
    match state.apply_runtime_settings(patch).await {
        Ok(message) => Json(json!({"ok": true, "success": true, "message": message,
            "port": state.kernel.port(), "log_level": state.kernel.log_level()}))
        .into_response(),
        Err(error) => management_error_response(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::test_support::{install_python, ChildGuard, KernelGuard, TestDir, TestServer};
    use std::time::Duration;

    struct SlowAuthServer {
        shutdown: Arc<std::sync::atomic::AtomicBool>,
        worker: Option<std::thread::JoinHandle<()>>,
    }

    impl SlowAuthServer {
        fn start(
            listener: std::net::TcpListener,
            auth_started: std::sync::mpsc::Sender<()>,
            release_auth: std::sync::mpsc::Receiver<()>,
        ) -> Self {
            listener.set_nonblocking(true).unwrap();
            let shutdown = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let thread_shutdown = Arc::clone(&shutdown);
            let worker = std::thread::spawn(move || {
                use std::io::{Read, Write};
                let mut auth_probes = 0;
                while !thread_shutdown.load(std::sync::atomic::Ordering::Acquire) {
                    match listener.accept() {
                        Ok((mut stream, _)) => {
                            let _ = stream.set_read_timeout(Some(Duration::from_secs(1)));
                            let mut request = [0; 1024];
                            let size = stream.read(&mut request).unwrap_or_default();
                            let auth_probe = request[..size].starts_with(b"GET /api/auth/status ");
                            if auth_probe {
                                auth_probes += 1;
                                if auth_probes == 1 {
                                    auth_started.send(()).unwrap();
                                    release_auth.recv_timeout(Duration::from_secs(10)).unwrap();
                                }
                            }
                            let body: &[u8] = if request[..size].starts_with(b"GET /api/version ") {
                                br#"{"version":"2.3.0"}"#
                            } else {
                                br#"{"enabled":true,"has_users":true}"#
                            };
                            let _ = write!(
                                stream,
                                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                body.len()
                            );
                            let _ = stream.write_all(body);
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(5));
                        }
                        Err(_) => break,
                    }
                }
            });
            Self {
                shutdown,
                worker: Some(worker),
            }
        }
    }

    impl Drop for SlowAuthServer {
        fn drop(&mut self) {
            self.shutdown
                .store(true, std::sync::atomic::Ordering::Release);
            if let Some(worker) = self.worker.take() {
                let _ = worker.join();
            }
        }
    }

    #[tokio::test]
    async fn mirror_handlers_reject_missing_tokens_without_touching_the_mirror() {
        let dir = TestDir::new("mirror-token");
        let state = dir.state(crate::api::test_support::free_port());
        let path = std::path::Path::new(&state.var_dir).join("pip-mirror");
        let original = b"https://existing.example/simple\n";
        std::fs::write(&path, original).unwrap();

        let get = Request::builder()
            .method("GET")
            .body(axum::body::Body::empty())
            .unwrap();
        assert_eq!(
            mirror_get(State(state.clone()), get).await.status(),
            StatusCode::UNAUTHORIZED
        );

        let post = Request::builder()
            .method("POST")
            .body(axum::body::Body::from(
                r#"{"mirror":"https://attacker.example/simple"}"#,
            ))
            .unwrap();
        assert_eq!(
            mirror_set(State(state), post).await.status(),
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(std::fs::read(path).unwrap(), original);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn settings_response_does_not_wait_for_slow_auth_snapshot() {
        let dir = TestDir::new("settings-slow-auth-snapshot");
        let port = crate::api::test_support::free_port();
        let state = dir.state(port);
        let (auth_started_tx, auth_started_rx) = std::sync::mpsc::channel();
        let (release_auth_tx, release_auth_rx) = std::sync::mpsc::channel();
        let listener = crate::api::test_support::release_port_reservation(port);
        crate::api::test_support::retain_fixture_listener(port, &listener);
        let _server = SlowAuthServer::start(listener, auth_started_tx, release_auth_rx);
        let _kernel = KernelGuard(Arc::clone(&state.kernel));
        install_python(&dir, &state, "import time\ntime.sleep(3600)\n");
        state.kernel.spawn().unwrap();
        assert!(
            tokio::task::spawn_blocking({
                let kernel = Arc::clone(&state.kernel);
                move || kernel.wait_healthy(Duration::from_secs(3))
            })
            .await
            .unwrap()
            .is_ok(),
            "kernel fixture must be healthy before settings mutation"
        );
        assert!(state.kernel.status_now().running);
        std::fs::write(
            &state.ui_config_file,
            json!({".url": {"qwenpaw.main": {"port": port.to_string()}}}).to_string(),
        )
        .unwrap();
        let events = state.events.subscribe();
        let request = Request::builder()
            .method("POST")
            .uri("/settings")
            .header("X-Supervisor-Token", &state.token)
            .body(axum::body::Body::from(
                json!({"log_level": "info"}).to_string(),
            ))
            .unwrap();

        let response = crate::api::test_support::save_during_auth_probe(
            &state,
            auth_started_rx,
            release_auth_tx,
            || tokio::spawn(settings(State(state.clone()), request)),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        assert!(events.has_changed().unwrap());
    }

    // The actual child owns the HTTP listener and stays alive until the supervisor stops it.
    const SLOW_KERNEL: &str = r#"
import time, socket, sys, pathlib
root = pathlib.Path.cwd().parent
port = int(sys.argv[sys.argv.index('--port')+1])
(root/'child').write_text(str(port))
if (root/'fail-new').exists() and 'debug' in sys.argv: sys.exit(3)
time.sleep(float((root/'delay').read_text()))
with socket.socket() as s:
    s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    s.bind(('127.0.0.1', port))
    s.listen()
    while True:
        c,_ = s.accept()
        with c:
            c.settimeout(2)
            if c.recv(4096).startswith(b'GET /api/version '):
                c.sendall(b'HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n{"version":"2.3.0"}')
"#;

    fn cold_fixture(name: &str, delay: &str) -> (TestDir, AppState, KernelGuard) {
        let dir = TestDir::new(name);
        let state = dir.state(0);
        let guard = KernelGuard(state.kernel.clone());
        // Use a real interpreter and -m invocation so /proc rediscovery can verify argv.
        let bin = dir.0.join("home/venv/bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::os::unix::fs::symlink("/usr/bin/python3", bin.join("python3")).unwrap();
        std::fs::write(dir.0.join("share/qwenpaw.py"), SLOW_KERNEL).unwrap();
        let dist = dir.0.join("share/qwenpaw-2.3.0.dist-info");
        std::fs::create_dir(&dist).unwrap();
        std::fs::write(dist.join("METADATA"), "Name: qwenpaw\nVersion: 2.3.0\n").unwrap();
        std::fs::write(dir.0.join("delay"), delay).unwrap();
        std::fs::write(dir.0.join("var/qwenpaw-log-level"), "info\n").unwrap();
        std::fs::write(
            &state.ui_config_file,
            r#"{".url":{"qwenpaw.main":{},"qwenpaw.console":{}}}"#,
        )
        .unwrap();
        (dir, state, guard)
    }

    async fn cold_request(
        router: &axum::Router,
        uri: &str,
        body: Option<&str>,
        token: &str,
    ) -> (StatusCode, serde_json::Value) {
        use tower::ServiceExt;
        let request = Request::builder()
            .method(if body.is_some() { "POST" } else { "GET" })
            .uri(uri)
            .header("X-Supervisor-Token", token)
            .header("Prefer", "respond-async")
            .body(axum::body::Body::from(body.unwrap_or_default().to_owned()))
            .unwrap();
        let response = router.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 65536)
            .await
            .unwrap();
        (status, serde_json::from_slice(&bytes).unwrap())
    }

    async fn cold_transaction(rollback: bool, shutdown: bool) {
        let (dir, state, _guard) =
            cold_fixture("slow-settings", if shutdown { "90" } else { "11" });
        if rollback {
            std::fs::write(dir.0.join("fail-new"), "").unwrap();
        }
        let router = crate::api::build_router(state.clone());
        let body = Some(r#"{"port":0,"log_level":"debug"}"#);
        let now = std::time::Instant::now();
        let (code, receipt) = cold_request(&router, "/settings", body, &state.token).await;
        assert_eq!(code, StatusCode::ACCEPTED, "{receipt}");
        assert!(receipt.get("success").is_none());
        let uri = format!(
            "/settings/status?seq={}&instance={}",
            receipt["seq"],
            receipt["instance"].as_str().unwrap()
        );
        assert_eq!(
            cold_request(&router, &uri, None, "wrong").await.0,
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            cold_request(&router, &format!("{uri}x"), None, &state.token)
                .await
                .0,
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            cold_request(&router, "/settings", body, &state.token)
                .await
                .0,
            StatusCode::CONFLICT
        );
        assert_eq!(
            cold_request(&router, &uri, None, &state.token).await.1["running"],
            true
        );
        if shutdown {
            while !dir.0.join("child").exists() {
                assert!(now.elapsed() < Duration::from_secs(15));
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            state.kernel.prevent_start();
        }
        let wait = std::time::Instant::now();
        loop {
            let (status, data) = cold_request(&router, &uri, None, &state.token).await;
            assert_eq!(status, StatusCode::OK);
            assert_eq!(data["instance"], receipt["instance"]);
            assert_eq!(data["seq"], receipt["seq"]);
            if data["running"] == false {
                assert_eq!(data["success"], !rollback && !shutdown, "{data}");
                if rollback {
                    assert!(
                        data["message"].as_str().unwrap().contains("已恢复原配置"),
                        "{data}"
                    );
                }
                break;
            }
            assert!(wait.elapsed() < Duration::from_secs(if shutdown { 8 } else { 55 }));
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(state.core.begin_operation().is_ok());
        assert!(!dir.0.join("var/settings-transaction.json").exists());
        let level = if shutdown || rollback {
            "info"
        } else {
            "debug"
        };
        assert_eq!(state.kernel.log_level(), level);
        assert_eq!(
            std::fs::read_to_string(dir.0.join("var/qwenpaw-log-level"))
                .unwrap()
                .trim(),
            level
        );
        if shutdown {
            assert!(!state.kernel.status_now().running);
        } else {
            assert!(now.elapsed() >= Duration::from_secs(11));
            assert_eq!(
                std::fs::read_to_string(dir.0.join("child")).unwrap(),
                state.kernel.port().to_string()
            );
            assert!(state.kernel.status_now().running);
        }
    }

    #[tokio::test]
    async fn slow_start_settings_commit() {
        cold_transaction(false, false).await;
    }
    #[tokio::test]
    async fn slow_start_settings_rollback() {
        cold_transaction(true, false).await;
    }
    #[tokio::test]
    async fn slow_start_settings_shutdown() {
        cold_transaction(false, true).await;
    }

    #[tokio::test]
    async fn slow_start_observer_follows_only_current_process() {
        let (dir, state, _guard) = cold_fixture("slow-observed", "90");
        let previous = state.kernel.spawn_observed(state.events.clone()).unwrap();
        assert_eq!(state.kernel.startup_for(previous), Some("starting"));
        state.kernel.stop().await;
        std::fs::write(dir.0.join("delay"), "1").unwrap();
        let current = state.kernel.spawn_observed(state.events.clone()).unwrap();
        let end = std::time::Instant::now() + Duration::from_secs(20);
        while state.kernel.startup_for(current) == Some("starting") {
            assert!(std::time::Instant::now() < end);
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert_eq!(state.kernel.startup_for(current), Some("ready"));
        assert_eq!(state.kernel.startup_for(previous), None);
    }

    #[tokio::test]
    async fn port_precheck_and_writes_return_distinct_codes_without_side_effects() {
        use tower::ServiceExt;

        async fn call(
            router: &axum::Router,
            method: &str,
            uri: &str,
            token: Option<&str>,
            body: Option<serde_json::Value>,
        ) -> (StatusCode, serde_json::Value) {
            let mut builder = Request::builder().method(method).uri(uri);
            if let Some(token) = token {
                builder = builder.header("X-Supervisor-Token", token);
            }
            if body.is_some() {
                builder = builder.header("content-type", "application/json");
            }
            let request = builder
                .body(axum::body::Body::from(
                    body.map(|value| value.to_string()).unwrap_or_default(),
                ))
                .unwrap();
            let response = router.clone().oneshot(request).await.unwrap();
            let status = response.status();
            let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024)
                .await
                .unwrap();
            let value = serde_json::from_slice(&bytes).unwrap_or(json!({}));
            (status, value)
        }

        let dir = TestDir::new("port-precheck");
        let kernel_port = crate::api::test_support::free_port();
        let state = dir.state(kernel_port);
        std::fs::write(
            state.var_dir.clone() + "/service_port",
            format!("{kernel_port}\n"),
        )
        .unwrap();
        let before_pref = std::fs::read(state.var_dir.clone() + "/service_port").unwrap();
        let router = crate::api::build_router(state.clone());
        let supervisor_port = state.supervisor_port;
        let token = state.token.as_str();

        let (status, body) = call(
            &router,
            "GET",
            &format!("/port/check?port={supervisor_port}&target=kernel"),
            Some(token),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(body["code"], "supervisor_port_in_use", "{body}");
        let message = body["message"].as_str().unwrap();
        assert!(message.contains(&format!(
            "端口 {supervisor_port} 已被管理控制台占用，请改用 0 或空闲端口"
        )));
        assert!(
            !message.contains('(') && !message.contains(',') && !message.contains(')'),
            "{message}"
        );

        let (status, body) = call(
            &router,
            "GET",
            "/port/check?port=80&target=kernel",
            Some(token),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body["code"], "invalid_port_range", "{body}");

        let (status, body) = call(
            &router,
            "GET",
            &format!("/port/check?port={kernel_port}&target=web-proxy"),
            Some(token),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body["code"], "kernel_port_in_use", "{body}");

        let (status, _) = call(
            &router,
            "GET",
            &format!("/port/check?port={kernel_port}&target=kernel"),
            Some(token),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);

        assert_eq!(
            call(
                &router,
                "GET",
                "/port/check?port=0&target=kernel",
                None,
                None
            )
            .await
            .0,
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            call(
                &router,
                "POST",
                "/port/check?port=0&target=kernel",
                Some(token),
                Some(json!({"port": 0}))
            )
            .await
            .0,
            StatusCode::METHOD_NOT_ALLOWED
        );

        let free_port = crate::api::test_support::free_port_other_than(supervisor_port);
        let _guard = state.core.begin_operation().unwrap();
        let (status, body) = call(
            &router,
            "GET",
            &format!("/port/check?port={free_port}&target=kernel"),
            Some(token),
            None,
        )
        .await;
        assert_eq!(
            status,
            StatusCode::OK,
            "precheck must not take operation mutex: {body}"
        );
        drop(_guard);

        for (path, payload, expected_code) in [
            (
                "/port",
                json!({"port": supervisor_port}),
                "supervisor_port_in_use",
            ),
            ("/port", json!({"port": 80}), "invalid_port_range"),
            ("/port", json!({"port": 70000}), "invalid_port_range"),
            (
                "/settings",
                json!({"port": supervisor_port}),
                "supervisor_port_in_use",
            ),
            (
                "/web-proxy/port",
                json!({"port": supervisor_port, "public": false}),
                "supervisor_port_in_use",
            ),
            (
                "/web-proxy/port",
                json!({"port": kernel_port, "public": false}),
                "kernel_port_in_use",
            ),
            (
                "/web-proxy/port",
                json!({"port": 1, "public": false}),
                "invalid_port_range",
            ),
        ] {
            let (status, body) = call(&router, "POST", path, Some(token), Some(payload)).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{path} {body}");
            assert_eq!(body["code"], expected_code, "{path} {body}");
        }

        assert_eq!(
            std::fs::read(state.var_dir.clone() + "/service_port").unwrap(),
            before_pref
        );
        assert!(!std::path::Path::new(&state.var_dir)
            .join("settings-transaction.json")
            .exists());
        assert_eq!(state.kernel.port(), kernel_port);
    }

    #[tokio::test]
    async fn port_change_stops_untracked_old_instance_before_changing_port() {
        use std::os::unix::process::CommandExt;
        let dir = TestDir::new("port-adoption");
        let old_listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let new_listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let old_port = old_listener.local_addr().unwrap().port();
        let new_port = new_listener.local_addr().unwrap().port();
        let state = dir.state(old_port);
        let _old_server = TestServer::from_listener(old_listener);
        let _new_server = TestServer::from_listener(new_listener);
        let _kernel = KernelGuard(Arc::clone(&state.kernel));
        std::fs::write(
            &state.ui_config_file,
            json!({".url": {"qwenpaw.main": {"port": old_port.to_string()}}}).to_string(),
        )
        .unwrap();
        let python = install_python(&dir, &state, "import time\ntime.sleep(3600)\n");
        let real_python = python.with_file_name("python3.real");
        std::fs::copy("/usr/bin/python3", &real_python).unwrap();
        let package = dir.0.join("qwenpaw");
        std::fs::create_dir(&package).unwrap();
        std::fs::write(
            package.join("__main__.py"),
            r#"import os, pathlib, sys, time
port = int(sys.argv[sys.argv.index('--port') + 1])
root = pathlib.Path(os.environ['QWENPAW_TEST_ROOT'])
(root / ('ready-' + str(port))).write_text('ready')
time.sleep(3600)
"#,
        )
        .unwrap();
        let old = ChildGuard(
            std::process::Command::new(&real_python)
                .args(["-m", "qwenpaw", "app", "--port", &old_port.to_string()])
                .env("PYTHONPATH", &dir.0)
                .env("QWENPAW_TEST_ROOT", &dir.0)
                .process_group(0)
                .spawn()
                .unwrap(),
        );
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while !dir.0.join(format!("ready-{old_port}")).exists() {
            assert!(
                std::time::Instant::now() < deadline,
                "old instance did not become ready"
            );
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        let candidates = crate::procfs::rediscover_all_in_venv(
            old_port,
            &std::path::Path::new(&state.home_dir)
                .join("venv")
                .to_string_lossy(),
        )
        .unwrap();
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].pid, old.0.id() as i32);
        let old_identity = crate::procfs::process_identity(old.0.id() as i32)
            .unwrap()
            .expect("fixture process identity must be readable before signaling");
        assert_eq!(old_identity.pgrp, old.0.id() as i32);
        assert_eq!(
            crate::procfs::identity_status(old_identity),
            crate::procfs::IdentityStatus::Alive
        );
        let executable = std::fs::read_link(format!("/proc/{}/exe", old.0.id())).unwrap();
        assert_eq!(
            executable.canonicalize().unwrap(),
            std::fs::canonicalize(&real_python).unwrap()
        );
        let cmdline = std::fs::read(format!("/proc/{}/cmdline", old.0.id())).unwrap();
        let argv: Vec<_> = cmdline
            .split(|byte| *byte == 0)
            .filter(|arg| !arg.is_empty())
            .map(String::from_utf8_lossy)
            .collect();
        assert!(argv.iter().any(|arg| arg == &real_python.to_string_lossy()));
        assert!(argv.iter().any(|arg| arg == "-m"));
        assert!(argv.iter().any(|arg| arg == "qwenpaw"));
        assert!(argv.iter().any(|arg| arg == &old_port.to_string()));
        let req = Request::builder()
            .method("POST")
            .uri("/port")
            .header("X-Supervisor-Token", &state.token)
            .body(axum::body::Body::from(
                json!({"port": new_port}).to_string(),
            ))
            .unwrap();

        let response = port(State(state.clone()), req).await;
        let old_running = crate::procfs::process_alive(old.0.id() as i32);
        let old_status = crate::procfs::identity_status(old_identity);
        state.kernel.stop().await;

        assert_eq!(response.status(), StatusCode::OK);
        assert!(
            !old_running,
            "old instance must be stopped using the old port before set_port"
        );
        assert_eq!(old_status, crate::procfs::IdentityStatus::Gone);
        assert_eq!(state.kernel.port(), new_port);
        assert_eq!(
            std::fs::read_to_string(dir.0.join("var/service_port")).unwrap(),
            format!("{new_port}\n")
        );
    }

    #[tokio::test]
    async fn reset_requires_existing_managed_kernel_and_valid_input() {
        let dir = TestDir::new("native-password");
        let state = dir.state(crate::api::test_support::free_port());
        let secret = dir.0.join(".qwenpaw.secret");
        std::fs::create_dir(&secret).unwrap();
        let auth = secret.join("auth.json");
        std::fs::write(&auth, "unchanged").unwrap();
        for (body, status) in [
            ("{}", StatusCode::BAD_REQUEST),
            (r#"{"password":"   "}"#, StatusCode::BAD_REQUEST),
            (r#"{"password":"fixture"}"#, StatusCode::SERVICE_UNAVAILABLE),
        ] {
            let req = Request::post("/kernel/admin-password")
                .header("X-Supervisor-Token", &state.token)
                .body(axum::body::Body::from(body))
                .unwrap();
            assert_eq!(
                kernel_reset_auth(State(state.clone()), req).await.status(),
                status
            );
            assert_eq!(std::fs::read_to_string(&auth).unwrap(), "unchanged");
        }
    }
}
