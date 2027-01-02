//! 路由与处理器。鉴权:X-Supervisor-Token 头(vs VAR_DIR/supervisor-token,0600)。
//! loopback HTTP 提供本机 API;Gateway UDS 在 peer/角色/CSRF 门禁后复用这些处理器。
//! 响应形状供桌面控制台和 Gateway API 使用。

use std::sync::Arc;

use axum::{
    http::{Request, StatusCode},
    response::IntoResponse,
    routing::{get, post},
    Json, Router,
};
use serde_json::json;

use crate::{
    management::{ManagementCore, ManagementError, OperationGuard},
    runtime_settings::{self, SettingsPatch},
};

mod authorized_dirs;
mod installation;
pub(crate) use installation::task_status;
mod lifecycle;
mod logs;
mod metrics;
mod settings;
mod status;

pub use crate::desktop::sync_main_entry;
pub(crate) use status::current_auth_status;
#[cfg(test)]
pub use status::render_snapshot;
pub use status::AuthCache;

#[cfg(test)]
use crate::install::InstallState;

use authorized_dirs::{
    check as authorized_dirs_check, publish_result_http as authorized_dirs_result_publish,
    take_result_http as authorized_dirs_result,
};
use installation::{
    install_status, kernel_install, kernel_pin, kernel_release_notes, kernel_uninstall,
    kernel_versions,
};
use lifecycle::{restart, start, stop};
use logs::{install_log, logs, logs_clear};
use settings::{kernel_reset_auth, port, settings};
use status::{events, status};

#[derive(Clone)]
pub struct AppState {
    pub core: ManagementCore,
    pub token: String,
    pub auth_cache: Arc<AuthCache>,
    pub auth_gate_client: Arc<tokio::sync::OnceCell<reqwest::Client>>,
    pub metrics: metrics::MetricsFeed,
    pub settings_job: Arc<std::sync::Mutex<settings::SettingsJob>>,
    pub web_proxy: Option<Arc<crate::gateway::WebProxyManager>>,
}

impl AppState {
    pub(crate) fn invalidate_auth_cache(&self) {
        self.auth_cache.invalidate();
    }

    pub(crate) async fn apply_runtime_settings(
        &self,
        patch: SettingsPatch,
    ) -> Result<String, ManagementError> {
        let outcome = runtime_settings::apply(&self.core, patch).await;
        if outcome.invalidate_auth_cache {
            self.invalidate_auth_cache();
        }
        if outcome.notify_observers {
            self.events.invalidate();
        }
        outcome.result
    }
}

impl std::ops::Deref for AppState {
    type Target = ManagementCore;

    fn deref(&self) -> &Self::Target {
        &self.core
    }
}

impl std::ops::DerefMut for AppState {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.core
    }
}

pub fn build_router(state: AppState) -> Router {
    Router::new()
        .route("/status", get(status))
        .route("/console-addon", get(console_addon).post(console_addon))
        .route("/start", post(start))
        .route("/stop", post(stop))
        .route("/restart", post(restart))
        .route("/events", get(events))
        .route("/logs", get(logs))
        .route("/logs/clear", post(logs_clear))
        .route("/kernel/install", post(kernel_install))
        .route("/kernel/uninstall", post(kernel_uninstall))
        .route("/kernel/install-status", get(install_status))
        .route("/kernel/install-log", get(install_log))
        .route("/kernel/versions", get(kernel_versions))
        .route("/kernel/environment", get(installation::environment))
        .route("/kernel/release-notes", get(kernel_release_notes))
        .route("/kernel/pin", post(kernel_pin))
        .route("/kernel/admin-password", post(kernel_reset_auth))
        .route("/port", post(port))
        .route("/port/check", get(settings::port_check))
        .route(
            "/web-proxy/port",
            get(settings::web_proxy_port_get).post(settings::web_proxy_port_set),
        )
        .route("/settings", post(settings))
        .route("/settings/status", get(settings::settings_status))
        .route(
            "/authorized-dirs/available",
            get(authorized_dirs::available),
        )
        .route("/authorized-dirs/check", post(authorized_dirs_check))
        .route(
            "/authorized-dirs/result",
            post(authorized_dirs_result_publish),
        )
        .route(
            "/authorized-dirs/result/consume",
            post(authorized_dirs_result),
        )
        .route(
            "/mirror",
            get(settings::mirror_get).post(settings::mirror_set),
        )
        .route_layer(axum::middleware::from_fn_with_state(
            state.clone(),
            finish_mutation,
        ))
        .with_state(state)
}

// Once a complete, authenticated write request is accepted, its handler owns the
// operation until commit/rollback finishes. Dropping an HTTP connection (or the
// Gateway's response deadline) only drops this waiter, never the operation task.
async fn finish_mutation(
    axum::extract::State(state): axum::extract::State<AppState>,
    request: Request<axum::body::Body>,
    next: axum::middleware::Next,
) -> axum::response::Response {
    if request.method() != axum::http::Method::POST {
        return next.run(request).await;
    }
    if !check_token(&state.token, &request) {
        return err_json(StatusCode::UNAUTHORIZED, "invalid token");
    }
    let (parts, body) = request.into_parts();
    let body = match tokio::time::timeout(
        std::time::Duration::from_secs(5),
        axum::body::to_bytes(body, 64 * 1024),
    )
    .await
    {
        Ok(Ok(body)) => body,
        Ok(Err(_)) => return err_json(StatusCode::PAYLOAD_TOO_LARGE, "request body too large"),
        Err(_) => return err_json(StatusCode::REQUEST_TIMEOUT, "request body timed out"),
    };
    let request = Request::from_parts(parts, axum::body::Body::from(body));
    let (finished, response) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        // The observer also survives disconnect, so a task panic cannot silently
        // release the gate without marking the manager as requiring recovery.
        let result = match tokio::spawn(async move { next.run(request).await }).await {
            Ok(response) => response,
            Err(error) => {
                state
                    .install
                    .block_recovery(format!("管理任务异常退出: {error}"));
                err_json(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "管理任务异常退出，请检查恢复状态",
                )
            }
        };
        let _ = finished.send(result);
    });
    response
        .await
        .unwrap_or_else(|_| err_json(StatusCode::INTERNAL_SERVER_ERROR, "管理任务结果不可用"))
}

async fn console_addon(
    axum::extract::State(state): axum::extract::State<AppState>,
    request: Request<axum::body::Body>,
) -> axum::response::Response {
    if !check_token(&state.token, &request) {
        return err_json(StatusCode::UNAUTHORIZED, "invalid token");
    }
    let body = if request.method() == axum::http::Method::POST {
        match axum::body::to_bytes(request.into_body(), 1024).await {
            Ok(bytes) => Some(bytes),
            Err(_) => return err_json(StatusCode::PAYLOAD_TOO_LARGE, "request body too large"),
        }
    } else {
        None
    };
    match tokio::task::spawn_blocking(move || state.core.console_addon(body.as_deref())).await {
        Ok(Ok(status)) => Json(status).into_response(),
        Ok(Err(error)) => management_error_response(error),
        Err(_) => err_json(
            StatusCode::INTERNAL_SERVER_ERROR,
            "对话前端管理任务异常退出",
        ),
    }
}

fn check_token(token: &str, req: &Request<axum::body::Body>) -> bool {
    match req.headers().get("X-Supervisor-Token") {
        Some(v) => subtle_eq(v.to_str().unwrap_or(""), token),
        None => false,
    }
}

fn subtle_eq(a: &str, b: &str) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.bytes()
        .zip(b.bytes())
        .fold(0u8, |acc, (x, y)| acc | (x ^ y))
        == 0
}

fn err_json(code: StatusCode, msg: &str) -> axum::response::Response {
    (
        code,
        Json(json!({"ok": false, "success": false, "error": msg, "message": msg})),
    )
        .into_response()
}

pub(super) fn err_json_code(status: StatusCode, code: &str, msg: &str) -> axum::response::Response {
    let action = match code {
        "recovery_pending" => "recover",
        "operation_failed" => "check_logs",
        "stale_revision" | "install_busy" | "operation_in_progress" => "refresh",
        _ => "none",
    };
    (
        status,
        Json(json!({"ok": false, "success": false, "code": code, "reason": msg, "action": action, "error": msg, "message": msg})),
    )
        .into_response()
}

pub(crate) fn management_error_code(error: &ManagementError) -> &'static str {
    match error {
        ManagementError::OperationInProgress => "operation_in_progress",
        ManagementError::StaleRevision => "stale_revision",
        ManagementError::RecoveryPending(_) => "recovery_pending",
        ManagementError::InstallBusy => "install_busy",
        ManagementError::InvalidSettings(_) => "invalid_settings",
        ManagementError::OperationFailed(_) => "operation_failed",
    }
}

pub(crate) fn management_error_status(error: &ManagementError) -> StatusCode {
    match error {
        ManagementError::OperationInProgress
        | ManagementError::StaleRevision
        | ManagementError::RecoveryPending(_)
        | ManagementError::InstallBusy => StatusCode::CONFLICT,
        ManagementError::InvalidSettings(_) => StatusCode::BAD_REQUEST,
        ManagementError::OperationFailed(_) => StatusCode::INTERNAL_SERVER_ERROR,
    }
}

pub(super) fn management_error_response(error: ManagementError) -> axum::response::Response {
    err_json_code(
        management_error_status(&error),
        management_error_code(&error),
        &error.to_string(),
    )
}

type OperationResult = Result<OperationGuard, Box<axum::response::Response>>;

fn try_operation(lock: &Arc<tokio::sync::Mutex<()>>) -> OperationResult {
    ManagementCore::try_operation_lock(lock)
        .map_err(|error| Box::new(management_error_response(error)))
}

fn begin_operation(state: &AppState) -> OperationResult {
    state
        .core
        .begin_operation()
        .map_err(|error| Box::new(management_error_response(error)))
}

#[cfg(test)]
pub(crate) mod test_support;

pub(super) fn instance_id() -> &'static str {
    static INSTANCE: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    INSTANCE.get_or_init(|| crate::random_token().expect("generate supervisor instance identity"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn operation_guard_rejects_concurrent_changes() {
        let lock = Arc::new(tokio::sync::Mutex::new(()));
        let _guard = try_operation(&lock).unwrap();
        let response = try_operation(&lock).unwrap_err();
        assert_eq!(response.status(), StatusCode::CONFLICT);
    }

    #[tokio::test]
    async fn terminal_observer_keeps_mutations_blocked_without_stopping_the_kernel() {
        use std::time::Duration;
        use test_support::{free_port, install_python, serve_reserved_port, KernelGuard, TestDir};

        let dir = TestDir::new("terminal-operation-gate");
        let port = free_port();
        let mut state = dir.state(port);
        let _server = serve_reserved_port(port);
        let _kernel = KernelGuard(Arc::clone(&state.kernel));
        install_python(
            &dir,
            &state,
            r#"if 'pip' in sys.argv:
    sys.exit(1)
import time
time.sleep(3600)
"#,
        );
        let before = state.kernel.spawn().unwrap();
        assert!(state.kernel.wait_healthy(Duration::from_secs(3)).is_ok());
        // Match the HTTP/SSE handlers: snapshot I/O runs outside async workers.
        let snapshot_state = state.clone();
        let snapshot = tokio::task::spawn_blocking(move || render_snapshot(&snapshot_state))
            .await
            .unwrap();
        let snapshot: serde_json::Value = serde_json::from_str(&snapshot).unwrap();
        assert_eq!(snapshot["authStatus"], "protected");
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let release_rx = std::sync::Mutex::new(release_rx);
        state.install = InstallState::new(
            Arc::new(move |snap| {
                if snap.phase == crate::install::Phase::Failed {
                    entered_tx.send(()).unwrap();
                    release_rx
                        .lock()
                        .unwrap()
                        .recv_timeout(Duration::from_secs(20))
                        .unwrap();
                }
            }),
            Arc::new(|| Ok(0)),
        );
        state.install.set_base_python(dir.0.join("base-python"));
        assert!(state.install.try_start(
            crate::runtime::RuntimeAdapter::new(
                format!("{}/venv", state.home_dir),
                &state.share_dir,
                &state.etc_dir,
                state.kernel.log_level(),
            ),
            move || port,
            crate::install::InstallChannel::Exact("2.0.0".into()),
            String::new(),
            format!("{}/pip.log", state.var_dir),
            format!("{}/qwenpaw-version", state.var_dir),
        ));
        entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let operation = begin_operation(&state)
            .err()
            .map(|response| response.status());
        let request = Request::builder()
            .method("POST")
            .header("X-Supervisor-Token", &state.token)
            .body(axum::body::Body::from(r#"{"version":"2.0.0"}"#))
            .unwrap();
        let response = kernel_install(axum::extract::State(state.clone()), request).await;
        let after = state.kernel.status_now().pid;
        release_tx.send(()).unwrap();
        assert!(state.install.shutdown(Duration::from_secs(2)));
        assert_eq!(operation, Some(StatusCode::CONFLICT));
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            before, after,
            "busy installation must not stop the existing kernel"
        );
    }

    #[tokio::test]
    async fn slow_operation_does_not_block_status_and_rejects_concurrent_ops() {
        let lock = Arc::new(tokio::sync::Mutex::new(()));
        let operations = Arc::clone(&lock);

        // 模拟耗时运维操作（持有互斥锁）
        let guard = operations.clone().try_lock_owned().unwrap();
        let slow_task = tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            drop(guard);
        });

        // 1. 并发运维变更立即返回 409 Conflict
        let concurrent_err = try_operation(&operations).unwrap_err();
        assert_eq!(concurrent_err.status(), StatusCode::CONFLICT);

        // 2. 状态查询不被拖住，毫秒级即时响应
        let start = std::time::Instant::now();
        let inst = InstallState::new(Arc::new(|_| {}), Arc::new(|| Ok(0)));
        let snap = inst.snapshot();
        assert!(!snap.running);
        assert!(
            start.elapsed() < std::time::Duration::from_millis(50),
            "status 绝不被耗时运维操作拖住"
        );

        slow_task.await.unwrap();
        // 慢操作结束后锁成功释放
        assert!(try_operation(&operations).is_ok());
    }
}
