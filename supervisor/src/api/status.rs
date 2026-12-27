use std::convert::Infallible;

use axum::{
    extract::State,
    http::{Request, StatusCode},
    response::{
        sse::{Event, KeepAlive, Sse},
        IntoResponse,
    },
};
use serde_json::json;
use tokio_stream::{wrappers::WatchStream, Stream, StreamExt};

use super::{check_token, err_json, AppState};
use crate::install::phase_wire;

/// Only the console display may reuse these results. Public access always probes live.
#[derive(Default)]
pub struct AuthCache {
    state: std::sync::Mutex<DisplayState>,
    changed: std::sync::Condvar,
}

#[derive(Default)]
pub(super) struct DisplayState {
    pub(super) at: Option<std::time::Instant>,
    pub(super) status: String,
    pub(super) generation: u64,
    in_flight: bool,
}

impl DisplayState {
    fn fresh_status(&self) -> Option<String> {
        self.at
            .filter(|at| at.elapsed() < std::time::Duration::from_secs(5))
            .map(|_| self.status.clone())
    }
}

impl AuthCache {
    pub(super) fn lock(&self) -> std::sync::MutexGuard<'_, DisplayState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn invalidate(&self) {
        let mut cache = self.lock();
        *cache = DisplayState {
            generation: cache.generation.wrapping_add(1),
            ..DisplayState::default()
        };
        drop(cache);
        self.changed.notify_all();
    }

    fn display(
        &self,
        generation: u64,
        timeout: std::time::Duration,
        probe: impl FnOnce() -> &'static str,
    ) -> String {
        let mut cache = self.lock();
        if let Some(status) = cache.fresh_status() {
            return status;
        }
        // The caller's running/port snapshot belongs to this generation only.
        // An invalidated reader must never retry the old port in the new generation.
        if cache.generation != generation {
            return "unknown".into();
        }
        if cache.in_flight {
            let (cache, _) = self
                .changed
                .wait_timeout_while(cache, timeout, |current| {
                    current.generation == generation && current.in_flight
                })
                .unwrap_or_else(|error| error.into_inner());
            return cache.fresh_status().unwrap_or_else(|| "unknown".into());
        }
        cache.in_flight = true;
        drop(cache);

        let status = probe();
        let mut cache = self.lock();
        if cache.generation != generation {
            return cache.fresh_status().unwrap_or_else(|| "unknown".into());
        }
        cache.at = Some(std::time::Instant::now());
        cache.status = status.into();
        cache.in_flight = false;
        drop(cache);
        self.changed.notify_all();
        status.into()
    }
}

fn auth_probe_path(state: &AppState) -> &'static str {
    if state.kernel.base_path().is_empty() {
        "/api/auth/status"
    } else {
        "/app/qwenpaw/web/api/auth/status"
    }
}

const AUTH_DISPLAY_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(300);
const AUTH_GATE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);
const MAX_AUTH_BODY_BYTES: u64 = 8 * 1024;

fn parse_auth_body(body: &[u8]) -> Option<&'static str> {
    let value: serde_json::Value = serde_json::from_slice(body).ok()?;
    let enabled = value.get("enabled")?.as_bool()?;
    let has_users = value.get("has_users")?.as_bool()?;
    Some(match (enabled, has_users) {
        (true, false) => "uninitialized",
        (true, true) => "protected",
        (false, _) => "disabled",
    })
}

fn auth_status(
    state: &AppState,
    generation: u64,
    running: bool,
    port: u16,
    timeout: std::time::Duration,
) -> String {
    state.auth_cache.display(generation, timeout, || {
        if running {
            probe_display_status(state, port, timeout)
        } else {
            "unknown"
        }
    })
}

fn auth_client() -> reqwest::Result<reqwest::Client> {
    reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(AUTH_DISPLAY_TIMEOUT)
        .build()
}

async fn read_auth_status(
    client: &reqwest::Client,
    state: &AppState,
    port: u16,
) -> Option<&'static str> {
    if port == 0 {
        return None;
    }
    let url = format!("http://127.0.0.1:{port}{}", auth_probe_path(state));
    let mut response = client.get(url).send().await.ok()?;
    if !response.status().is_success() {
        return None;
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if (body.len() + chunk.len()) as u64 > MAX_AUTH_BODY_BYTES {
            return None;
        }
        body.extend_from_slice(&chunk);
    }
    parse_auth_body(&body)
}

fn probe_display_status(state: &AppState, port: u16, timeout: std::time::Duration) -> &'static str {
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return "unknown";
    };
    runtime.block_on(async {
        tokio::time::timeout(timeout, async {
            read_auth_status(&auth_client().ok()?, state, port).await
        })
        .await
        .ok()
        .flatten()
        .unwrap_or("unknown")
    })
}

pub(crate) async fn current_auth_status(state: &AppState) -> &'static str {
    // Share only the transport on the supervisor runtime, never the display
    // cache or an in-flight decision. Cancellation drops the probe with its caller.
    tokio::time::timeout(AUTH_GATE_TIMEOUT, async {
        let client = state
            .auth_gate_client
            .get_or_try_init(|| async { auth_client() })
            .await
            .ok()?;
        read_auth_status(client, state, state.kernel.port()).await
    })
    .await
    .ok()
    .flatten()
    .unwrap_or("unknown")
}

/// 全量快照由 HTTP 处理器放入 spawn_blocking;/proc 和探测不占用 Tokio 工作线程。
/// 快照形状供桌面控制台和 Gateway API 使用。
pub fn render_snapshot(state: &AppState) -> String {
    render_snapshot_with_auth_timeout(state, AUTH_DISPLAY_TIMEOUT)
}

pub(super) fn render_snapshot_with_auth_timeout(
    state: &AppState,
    timeout: std::time::Duration,
) -> String {
    let auth_generation = state.auth_cache.lock().generation;
    let st = state.kernel.status_now();
    let installed = state.kernel.installed();
    let version = if installed {
        let events = state.events.clone();
        state.kernel.display_version(move || events.invalidate())
    } else {
        String::new()
    };
    let inst = state.install.snapshot();
    let auth_state = auth_status(state, auth_generation, st.running, st.port, timeout);
    let auth = auth_state == "protected";
    let start_epoch = st
        .started_at
        .map(|t| {
            t.duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0)
        })
        .unwrap_or(0);
    json!({
        "success": true,
        "running": st.running,
        "startup": state.kernel.startup_for(st.pid),
        "pid": st.pid.to_string(),
        "startAt": start_epoch,
        "version": version,
        "installed": installed,
        "autostartPaused": installed && !st.running && state.kernel.autostart_paused(),
        // 内核由 /proc 重新收养(监督者曾被 SIGKILL)时为 true,排障用
        "adopted": st.adopted,
        "authEnabled": auth,
        "authStatus": auth_state,
        "port": st.port,
        "cpu": st.cpu_percent,
        "memKB": st.rss_kb,
        "install": {
            // phase_wire:取消(Cancelled)在线上归入 failed,控制台协议不扩新终态
            "phase": phase_wire(&inst.phase),
            "fetched": inst.fetched,
            "message": inst.message,
            "error": inst.error,
            "seq": inst.seq,
            "instance": super::instance_id(),
            "running": inst.running,
            "recovery_required": inst.recovery_required,
            "recovery_error": inst.recovery_error,
        },
    })
    .to_string()
}

async fn render_snapshot_blocking(state: AppState) -> String {
    tokio::task::spawn_blocking(move || render_snapshot(&state))
        .await
        .unwrap_or_else(|_| json!({"ok": false}).to_string())
}

pub(super) async fn status(
    State(state): State<AppState>,
    req: Request<axum::body::Body>,
) -> axum::response::Response {
    if !check_token(&state.token, &req) {
        return err_json(StatusCode::UNAUTHORIZED, "invalid token");
    }
    let snapshot = render_snapshot_blocking(state).await;
    // 快照已是合法 JSON 字符串:直返,不再反序列化转一遍(纯浪费)
    (
        [(axum::http::header::CONTENT_TYPE, "application/json")],
        snapshot,
    )
        .into_response()
}

/// SSE sends a fresh full snapshot for pending invalidations, not a history of changes.
pub(super) async fn events(
    State(state): State<AppState>,
    req: Request<axum::body::Body>,
) -> axum::response::Response {
    if !check_token(&state.token, &req) {
        // 鉴权失败必须返回 401,不能返 200 + 一条错误事件:
        // 200 会让调用方(含扫描器、探测脚本)认为端点无需鉴权,
        // 且 EventSource 层面无法区分"连上了但被拒"与正常流。
        return err_json(StatusCode::UNAUTHORIZED, "invalid token");
    }
    // Subscribe before the first read so a change during rendering stays pending.
    let rx = state.events.subscribe();
    let first = render_snapshot_blocking(state.clone()).await;
    let log_paths = (req.uri().query() == Some("watch=logs")).then(|| {
        vec![
            std::path::PathBuf::from(&state.kernel_log),
            super::logs::supervisor_log_path(&state),
        ]
    });
    let metrics = (req.uri().query() == Some("watch=metrics")).then(|| {
        let kernel = state.kernel.clone();
        state.metrics.subscribe(move || kernel.metrics_now())
    });
    let updates_state = state;
    let snap_stream = WatchStream::from_changes(rx).then(move |()| {
        let state = updates_state.clone();
        async move {
            let snapshot = render_snapshot_blocking(state).await;
            Ok(Event::default().event("snapshot").data(snapshot))
        }
    });
    let first_stream = tokio_stream::once(Ok(Event::default().event("snapshot").data(first)));
    let updates: std::pin::Pin<Box<dyn Stream<Item = Result<Event, Infallible>> + Send>> =
        if let Some(paths) = log_paths {
            Box::pin(snap_stream.merge(log_changes(paths, std::time::Duration::from_secs(2))))
        } else if let Some(metrics) = metrics {
            let samples = metrics.map(|(pid, start, cpu, mem)| {
                let start = start
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_secs());
                Ok(Event::default()
                    .event("metrics")
                    .data(json!({"pid":pid,"startAt":start,"cpu":cpu,"memKB":mem}).to_string()))
            });
            Box::pin(snap_stream.merge(samples))
        } else {
            Box::pin(snap_stream)
        };
    Sse::new(first_stream.chain(updates))
        .keep_alive(KeepAlive::default())
        .into_response()
}

// Only an opted-in management stream watches metadata. Log text stays on the bounded /logs route.
fn log_changes(
    paths: Vec<std::path::PathBuf>,
    period: std::time::Duration,
) -> impl Stream<Item = Result<Event, Infallible>> {
    use std::os::unix::fs::MetadataExt;
    let mut interval = tokio::time::interval(period);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut previous = None;
    tokio_stream::wrappers::IntervalStream::new(interval)
        .then(move |_| {
            let paths = paths.clone();
            async move {
                let mut snapshot = Vec::with_capacity(paths.len());
                for path in paths {
                    snapshot.push(
                        tokio::fs::metadata(path)
                            .await
                            .ok()
                            .map(|m| (m.ino(), m.len(), m.mtime(), m.mtime_nsec())),
                    );
                }
                snapshot
            }
        })
        .filter_map(move |next| {
            let changed = previous.as_ref().is_some_and(|old| *old != next);
            previous = Some(next);
            changed.then(|| Ok(Event::default().event("log-change").data("1")))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::test_support::TestDir;

    #[tokio::test]
    async fn settings_handler_refreshes_auth_display_and_events_only_when_needed() {
        let dir = TestDir::new("settings-observers");
        let state = dir.state(crate::api::test_support::free_port());
        let ui = json!({".url": {"qwenpaw.main": {"port": state.kernel.port().to_string()}}});
        std::fs::write(&state.ui_config_file, ui.to_string()).unwrap();

        for (body, expected_status, refresh, invalidate_auth) in [
            ("{}", StatusCode::OK, false, false),
            (
                r#"{"log_level":"verbose"}"#,
                StatusCode::BAD_REQUEST,
                false,
                false,
            ),
            (r#"{"log_level":"debug"}"#, StatusCode::OK, true, true),
            (r#"{"log_level":"debug"}"#, StatusCode::OK, true, false),
            (
                r#"{"log_level":"warning"}"#,
                StatusCode::INTERNAL_SERVER_ERROR,
                true,
                true,
            ),
        ] {
            if expected_status == StatusCode::INTERNAL_SERVER_ERROR {
                std::fs::write(&state.ui_config_file, "invalid json").unwrap();
            }
            let now = std::time::Instant::now();
            *state.auth_cache.lock() = DisplayState {
                at: Some(now),
                status: "protected".into(),
                ..DisplayState::default()
            };
            let events = state.events.subscribe();
            let request = Request::post("/settings")
                .header("X-Supervisor-Token", &state.token)
                .body(axum::body::Body::from(body))
                .unwrap();

            let response = crate::api::settings::settings(State(state.clone()), request).await;

            assert_eq!(response.status(), expected_status, "{body}");
            assert_eq!(events.has_changed().unwrap(), refresh, "{body}");
            let cache = state.auth_cache.lock();
            assert_eq!(cache.at, (!invalidate_auth).then_some(now), "{body}");
            assert_eq!(
                cache.status,
                if invalidate_auth { "" } else { "protected" },
                "{body}"
            );
        }
        assert_eq!(
            std::fs::read_to_string(dir.0.join("var/qwenpaw-log-level")).unwrap(),
            "debug\n"
        );
    }

    #[tokio::test]
    async fn subscribed_log_file_wakes_on_write_and_removal_but_not_idle_ticks() {
        use std::time::Duration;
        let dir = TestDir::new("log-changes");
        let state = dir.state(crate::api::test_support::free_port());
        let file = state.kernel_log.clone();
        let supervisor_file = std::path::PathBuf::from(&state.var_dir).join("supervisor.log");
        std::fs::write(&supervisor_file, "panel-initial\n").unwrap();
        let changes = log_changes(
            vec![
                std::path::PathBuf::from(file.clone()),
                supervisor_file.clone(),
            ],
            Duration::from_millis(10),
        );
        tokio::pin!(changes);
        let idle = Duration::from_millis(80);
        assert!(tokio::time::timeout(idle, changes.next()).await.is_err());
        {
            use std::io::Write;
            let mut writer = std::fs::OpenOptions::new()
                .append(true)
                .open(&supervisor_file)
                .unwrap();
            writeln!(writer, "supervisor-only append").unwrap();
        }
        let _panel_change = tokio::time::timeout(Duration::from_secs(2), changes.next())
            .await
            .expect("supervisor.log append must emit log-change")
            .unwrap()
            .unwrap();
        assert!(tokio::time::timeout(idle, changes.next()).await.is_err());
        // Publish one metadata transition; create + write can be sampled separately.
        let ready = dir.0.join("sample.log");
        std::fs::write(&ready, "sample\n").unwrap();
        std::fs::rename(ready, &file).unwrap();
        let _change = tokio::time::timeout(Duration::from_secs(2), changes.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert!(tokio::time::timeout(idle, changes.next()).await.is_err());
        std::fs::remove_file(file).unwrap();
        let _change = tokio::time::timeout(Duration::from_secs(2), changes.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
    }

    #[tokio::test]
    async fn watch_logs_stream_notifies_for_both_kernel_and_supervisor_files() {
        use std::time::Duration;

        let dir = TestDir::new("watch-logs-both-files");
        let state = dir.state(crate::api::test_support::free_port());
        let supervisor_log = std::path::PathBuf::from(&state.var_dir).join("supervisor.log");
        std::fs::write(&state.kernel_log, "kernel-start\n").unwrap();
        std::fs::write(&supervisor_log, "panel-start\n").unwrap();
        let kernel_log = std::path::PathBuf::from(&state.kernel_log);

        let request = Request::builder()
            .method("GET")
            .uri("/events?watch=logs")
            .header("X-Supervisor-Token", &state.token)
            .body(axum::body::Body::empty())
            .unwrap();
        let response = events(State(state), request).await;
        assert_eq!(response.status(), StatusCode::OK);
        let mut stream = response.into_body().into_data_stream();
        let first = tokio::time::timeout(Duration::from_secs(2), stream.next())
            .await
            .expect("initial snapshot frame")
            .unwrap()
            .unwrap();
        assert!(std::str::from_utf8(&first)
            .unwrap()
            .contains("event: snapshot"));

        for (path, marker) in [
            (supervisor_log, "panel-sse-append"),
            (kernel_log, "kernel-sse-append"),
        ] {
            let writer = tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(150)).await;
                use std::io::Write;
                let mut file = std::fs::OpenOptions::new().append(true).open(path).unwrap();
                writeln!(file, "{marker}").unwrap();
            });
            let mut saw_change = false;
            while let Ok(Some(Ok(chunk))) =
                tokio::time::timeout(Duration::from_secs(5), stream.next()).await
            {
                let text = std::str::from_utf8(&chunk).unwrap();
                if text.contains("event: log-change") {
                    saw_change = true;
                    break;
                }
            }
            writer.await.unwrap();
            assert!(saw_change, "expected log-change event for {marker}");
        }
    }

    #[test]
    fn render_snapshot_does_not_modify_ui_config() {
        let dir = TestDir::new("snapshot");
        let state = dir.state(crate::api::test_support::free_port());
        let original = r#"{".url":{"qwenpaw.console":{"type":"iframe"},"qwenpaw.main":{"port":"18088","noDisplay":false}},"custom":"keep"}"#;
        std::fs::write(&state.ui_config_file, original).unwrap();
        let modified = std::fs::metadata(&state.ui_config_file)
            .unwrap()
            .modified()
            .unwrap();

        let snapshot: serde_json::Value = serde_json::from_str(&render_snapshot(&state)).unwrap();

        assert_eq!(snapshot["success"], true);
        assert_eq!(snapshot["installed"], false);
        assert_eq!(snapshot["port"], state.kernel.port());
        assert_eq!(
            std::fs::read_to_string(&state.ui_config_file).unwrap(),
            original
        );
        assert_eq!(
            std::fs::metadata(&state.ui_config_file)
                .unwrap()
                .modified()
                .unwrap(),
            modified
        );
    }

    fn event_request(state: &AppState) -> Request<axum::body::Body> {
        Request::builder()
            .method("GET")
            .header("X-Supervisor-Token", &state.token)
            .body(axum::body::Body::empty())
            .unwrap()
    }

    fn snapshot_from_frame(frame: &[u8]) -> serde_json::Value {
        let frame = std::str::from_utf8(frame).unwrap();
        let data = frame
            .lines()
            .find_map(|line| line.strip_prefix("data:"))
            .expect("SSE frame must contain data")
            .trim();
        serde_json::from_str(data).unwrap()
    }

    #[test]
    fn events_subscribes_before_rendering_the_initial_snapshot() {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .max_blocking_threads(1)
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            use std::future::Future;

            let dir = TestDir::new("events-initial-subscribe");
            let state = dir.state(crate::api::test_support::free_port());
            let (started_tx, started_rx) = tokio::sync::oneshot::channel();
            let (release_tx, release_rx) = std::sync::mpsc::channel();
            let blocker = tokio::task::spawn_blocking(move || {
                started_tx.send(()).unwrap();
                release_rx.recv().unwrap();
            });
            started_rx.await.unwrap();

            let mut response_future = Box::pin(events(State(state.clone()), event_request(&state)));
            std::future::poll_fn(|context| match response_future.as_mut().poll(context) {
                std::task::Poll::Pending => std::task::Poll::Ready(()),
                std::task::Poll::Ready(_) => panic!("snapshot should wait for the blocking worker"),
            })
            .await;

            state.install.block_recovery("during first snapshot".into());
            state.events.invalidate();
            release_tx.send(()).unwrap();
            let response = response_future.await;
            assert_eq!(response.status(), StatusCode::OK);
            let mut stream = response.into_body().into_data_stream();
            let first = tokio::time::timeout(std::time::Duration::from_secs(2), stream.next())
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            assert_eq!(snapshot_from_frame(&first)["success"], true);
            let update = tokio::time::timeout(std::time::Duration::from_secs(2), stream.next())
                .await
                .expect("event published during first snapshot was lost")
                .unwrap()
                .unwrap();
            assert_eq!(
                snapshot_from_frame(&update)["install"]["recovery_error"],
                "during first snapshot"
            );
            blocker.await.unwrap();
        });
    }

    #[tokio::test]
    async fn events_coalesce_pending_invalidations_into_one_fresh_snapshot() {
        use std::time::Duration;

        let dir = TestDir::new("events-coalesce");
        let state = dir.state(crate::api::test_support::free_port());
        let response = events(State(state.clone()), event_request(&state)).await;
        assert_eq!(response.status(), StatusCode::OK);
        let mut stream = response.into_body().into_data_stream();
        let deadline = Duration::from_secs(2);
        let first = tokio::time::timeout(deadline, stream.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(
            snapshot_from_frame(&first)["install"]["recovery_required"],
            false
        );

        for index in 0..17 {
            state
                .install
                .block_recovery(format!("recovery change {index}"));
            state.events.invalidate();
        }
        let update = tokio::time::timeout(deadline, stream.next())
            .await
            .expect("pending changes must cause a current full snapshot")
            .unwrap()
            .unwrap();
        assert_eq!(
            snapshot_from_frame(&update)["install"]["recovery_error"],
            "recovery change 16"
        );
        assert!(
            tokio::time::timeout(Duration::from_millis(250), stream.next())
                .await
                .is_err(),
            "pending notifications must not replay redundant snapshots"
        );

        state.install.block_recovery("later change".into());
        state.events.invalidate();
        let next = tokio::time::timeout(deadline, stream.next())
            .await
            .expect("a new change must wake the stream again")
            .unwrap()
            .unwrap();
        assert_eq!(
            snapshot_from_frame(&next)["install"]["recovery_error"],
            "later change"
        );
    }

    fn read_probe_request(stream: &std::net::TcpStream) {
        use std::io::BufRead;
        let mut reader = std::io::BufReader::new(stream.try_clone().unwrap());
        let mut line = String::new();
        assert_ne!(reader.read_line(&mut line).unwrap(), 0);
        assert_eq!(line, "GET /api/auth/status HTTP/1.1\r\n");
        loop {
            line.clear();
            assert_ne!(reader.read_line(&mut line).unwrap(), 0);
            if line == "\r\n" {
                break;
            }
        }
    }

    fn write_probe_response(stream: &mut std::net::TcpStream, body: &str) {
        use std::io::Write;
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
    }

    #[test]
    fn concurrent_cold_display_auth_queries_share_one_probe() {
        let dir = TestDir::new("auth-single-flight");
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let state = dir.state(port);
        let (probe_started_tx, probe_started_rx) = std::sync::mpsc::channel();
        let (release_probe_tx, release_probe_rx) = std::sync::mpsc::channel();
        let server = std::thread::spawn(move || {
            let (mut first, _) = listener.accept().unwrap();
            read_probe_request(&first);
            probe_started_tx.send(()).unwrap();
            release_probe_rx
                .recv_timeout(std::time::Duration::from_secs(3))
                .unwrap();
            write_probe_response(&mut first, r#"{"enabled":true,"has_users":true}"#);
            drop(first);
            listener.set_nonblocking(true).unwrap();
            let deadline = std::time::Instant::now() + std::time::Duration::from_millis(250);
            let mut requests = 1;
            while std::time::Instant::now() < deadline {
                match listener.accept() {
                    Ok((mut second, _)) => {
                        read_probe_request(&second);
                        write_probe_response(&mut second, r#"{"enabled":true,"has_users":true}"#);
                        requests += 1;
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(std::time::Duration::from_millis(5));
                    }
                    Err(error) => panic!("accept display auth probe: {error}"),
                }
            }
            requests
        });

        let first_state = state.clone();
        let first = std::thread::spawn(move || {
            auth_status(
                &first_state,
                0,
                true,
                port,
                std::time::Duration::from_secs(2),
            )
        });
        probe_started_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap();
        let second_state = state.clone();
        let second = std::thread::spawn(move || {
            auth_status(
                &second_state,
                0,
                true,
                port,
                std::time::Duration::from_secs(2),
            )
        });
        std::thread::sleep(std::time::Duration::from_millis(50));
        release_probe_tx.send(()).unwrap();

        assert_eq!(first.join().unwrap(), "protected");
        assert_eq!(second.join().unwrap(), "protected");
        assert_eq!(server.join().unwrap(), 1, "only one HTTP probe should run");
    }

    #[test]
    fn invalidated_reader_never_retries_or_caches_its_old_port() {
        let cache = AuthCache::default();
        let generation = cache.lock().generation;
        let result = cache.display(generation, AUTH_DISPLAY_TIMEOUT, || {
            cache.invalidate();
            "disabled"
        });
        assert_eq!(result, "unknown");
        assert_eq!(
            cache.display(generation, AUTH_DISPLAY_TIMEOUT, || panic!(
                "stale snapshot retried"
            )),
            "unknown"
        );
        let next = cache.lock().generation;
        assert_eq!(
            cache.display(next, AUTH_DISPLAY_TIMEOUT, || "protected"),
            "protected"
        );
    }

    #[test]
    fn waiting_reader_times_out_without_launching_a_second_probe() {
        let cache = AuthCache::default();
        let generation = cache.lock().generation;
        let result = cache.display(generation, AUTH_DISPLAY_TIMEOUT, || {
            let waiting = cache.display(generation, std::time::Duration::ZERO, || {
                panic!("duplicate probe")
            });
            assert_eq!(waiting, "unknown");
            "protected"
        });
        assert_eq!(result, "protected");
    }

    #[test]
    fn invalidated_probe_cannot_overwrite_the_new_generation() {
        let dir = TestDir::new("auth-generation-race");
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let state = dir.state(port);
        let (first_started_tx, first_started_rx) = std::sync::mpsc::channel();
        let (second_started_tx, second_started_rx) = std::sync::mpsc::channel();
        let (release_old_tx, release_old_rx) = std::sync::mpsc::channel();
        let server = std::thread::spawn(move || {
            let (mut old, _) = listener.accept().unwrap();
            read_probe_request(&old);
            first_started_tx.send(()).unwrap();
            let (mut new, _) = listener.accept().unwrap();
            read_probe_request(&new);
            write_probe_response(&mut new, r#"{"enabled":true,"has_users":true}"#);
            second_started_tx.send(()).unwrap();
            release_old_rx
                .recv_timeout(std::time::Duration::from_secs(3))
                .unwrap();
            write_probe_response(&mut old, r#"{"enabled":false,"has_users":false}"#);
        });

        let old_state = state.clone();
        let old_probe = std::thread::spawn(move || {
            auth_status(&old_state, 0, true, port, std::time::Duration::from_secs(2))
        });
        first_started_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap();
        state.invalidate_auth_cache();
        let new_state = state.clone();
        let new_probe = std::thread::spawn(move || {
            auth_status(&new_state, 1, true, port, std::time::Duration::from_secs(2))
        });
        second_started_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap();
        assert_eq!(new_probe.join().unwrap(), "protected");
        release_old_tx.send(()).unwrap();
        assert_eq!(old_probe.join().unwrap(), "protected");
        server.join().unwrap();
        assert_eq!(state.auth_cache.lock().status, "protected");
    }

    fn probe_gate(state: &AppState) -> &'static str {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(current_auth_status(state))
    }

    fn probe_response(response: String, delay: std::time::Duration) -> String {
        probe_response_with_gate(response, delay, false)
    }

    fn probe_response_with_gate(
        response: String,
        delay: std::time::Duration,
        public_gate: bool,
    ) -> String {
        use std::io::{BufRead, Write};

        let dir = TestDir::new("auth-response");
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let state = dir.state(port);
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(std::time::Duration::from_secs(2)))
                .unwrap();
            let mut reader = std::io::BufReader::new(&stream);
            let mut request = String::new();
            reader.read_line(&mut request).unwrap();
            assert_eq!(request, "GET /api/auth/status HTTP/1.1\r\n");
            loop {
                let mut header = String::new();
                assert_ne!(reader.read_line(&mut header).unwrap(), 0);
                if header == "\r\n" {
                    break;
                }
            }
            std::thread::sleep(delay);
            let _ = stream.write_all(response.as_bytes());
        });
        let status = if public_gate {
            probe_gate(&state).to_owned()
        } else {
            auth_status(&state, 0, true, port, AUTH_DISPLAY_TIMEOUT)
        };
        server.join().unwrap();
        status
    }

    fn probe_json(status_line: &str, body: &str) -> String {
        probe_response(
            format!(
                "{status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            ),
            std::time::Duration::ZERO,
        )
    }

    #[test]
    fn auth_probe_rejects_unsuccessful_http_responses() {
        for status in [
            "HTTP/1.1 301 Moved Permanently",
            "HTTP/1.1 401 Unauthorized",
            "HTTP/1.1 403 Forbidden",
            "HTTP/1.1 404 Not Found",
            "HTTP/1.1 405 Method Not Allowed",
            "HTTP/1.1 500 Internal Server Error",
            "INVALID 200 OK",
        ] {
            assert_eq!(
                probe_json(status, r#"{"enabled":false,"has_users":false}"#),
                "unknown",
                "{status}"
            );
        }
    }

    #[test]
    fn auth_probe_requires_both_boolean_fields() {
        for body in [
            "{}",
            r#"{"enabled":false}"#,
            r#"{"has_users":false}"#,
            r#"{"enabled":true}"#,
            r#"{"enabled":"false","has_users":false}"#,
            r#"{"enabled":false,"has_users":0}"#,
            r#"{"enabled":null,"has_users":false}"#,
            r#"{"enabled":true,"has_users":null}"#,
            "[]",
            "not JSON",
        ] {
            assert_eq!(probe_json("HTTP/1.1 200 OK", body), "unknown", "{body}");
        }
    }

    #[test]
    fn auth_probe_preserves_valid_auth_states() {
        for (body, expected) in [
            (r#"{"enabled":false,"has_users":false}"#, "disabled"),
            (r#"{"enabled":false,"has_users":true}"#, "disabled"),
            (r#"{"enabled":true,"has_users":false}"#, "uninitialized"),
            (r#"{"enabled":true,"has_users":true}"#, "protected"),
        ] {
            assert_eq!(probe_json("HTTP/1.1 200 OK", body), expected, "{body}");
        }
    }

    #[test]
    fn auth_probe_timeout_and_unavailable_kernel_are_unknown() {
        assert_eq!(
            probe_response(
                "HTTP/1.1 200 OK\r\n\r\n{\"enabled\":false,\"has_users\":false}".into(),
                std::time::Duration::from_millis(600),
            ),
            "unknown"
        );
        let dir = TestDir::new("auth-unavailable");
        let port = crate::api::test_support::free_port();
        let state = dir.state(port);
        assert_eq!(
            auth_status(&state, 0, true, port, AUTH_DISPLAY_TIMEOUT),
            "unknown"
        );
        state.invalidate_auth_cache();
        assert_eq!(
            auth_status(&state, 1, false, port, AUTH_DISPLAY_TIMEOUT),
            "unknown"
        );
    }

    #[test]
    fn auth_probe_accepts_chunked_http_bodies() {
        let body = r#"{"enabled":true,"has_users":true}"#;
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n{:x}\r\n{body}\r\n0\r\n\r\n",
            body.len()
        );
        assert_eq!(
            probe_response(response, std::time::Duration::ZERO),
            "protected"
        );
    }

    #[test]
    fn auth_probe_public_gate_allows_a_slow_healthy_kernel() {
        let body = r#"{"enabled":true,"has_users":true}"#;
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        assert_eq!(
            probe_response_with_gate(response, std::time::Duration::from_millis(500), true),
            "protected"
        );
    }

    #[tokio::test]
    async fn auth_probe_gate_reuses_transport_but_never_a_previous_decision() {
        use axum::{extract::ConnectInfo, routing::get, Router};
        let dir = TestDir::new("gate-transport");
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let state = dir.state(listener.local_addr().unwrap().port());
        let peers = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let requests = peers.clone();
        let app = Router::new().route(
            "/api/auth/status",
            get(
                move |ConnectInfo(peer): ConnectInfo<std::net::SocketAddr>| {
                    let requests = requests.clone();
                    async move {
                        let mut list = requests.lock().unwrap();
                        list.push(peer);
                        axum::Json(json!({"enabled": list.len() == 1, "has_users": true}))
                    }
                },
            ),
        );
        let server = tokio::spawn(async move {
            axum::serve(
                listener,
                app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
            )
            .await
            .unwrap();
        });
        assert_eq!(
            crate::gateway::public_access_auth_status(&state).await,
            "protected"
        );
        assert_eq!(
            crate::gateway::public_access_auth_status(&state).await,
            "disabled"
        );
        let peers = peers.lock().unwrap();
        assert_eq!(peers.len(), 2);
        assert_eq!(
            peers[0], peers[1],
            "healthy keep-alive connection should be reused"
        );
        server.abort();
    }

    #[test]
    fn auth_probe_rejects_oversized_and_truncated_bodies() {
        let body = format!(
            "{}{}",
            r#"{"enabled":true,"has_users":true}"#,
            " ".repeat(MAX_AUTH_BODY_BYTES as usize)
        );
        assert_eq!(probe_json("HTTP/1.1 200 OK", &body), "unknown");
        assert_eq!(
            probe_response(
                "HTTP/1.1 200 OK\r\nContent-Length: 1000\r\n\r\n{\"enabled\":true,\"has_users\":true}".into(),
                std::time::Duration::ZERO,
            ),
            "unknown"
        );
    }

    #[test]
    fn auth_probe_public_gate_deadline_covers_headers_and_body() {
        use std::io::{Read, Write};
        let dir = TestDir::new("auth-gate-deadline");
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let state = dir.state(listener.local_addr().unwrap().port());
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(std::time::Duration::from_secs(2)))
                .unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                assert_eq!(stream.read(&mut byte).unwrap(), 1);
                request.push(byte[0]);
            }
            let body = r#"{"enabled":true,"has_users":true}"#;
            std::thread::sleep(std::time::Duration::from_millis(1200));
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n",
                body.len()
            );
            std::thread::sleep(std::time::Duration::from_millis(1200));
            let _ = stream.write_all(body.as_bytes());
        });
        let status = probe_gate(&state);
        server.join().unwrap();
        assert_eq!(
            status, "unknown",
            "headers and body must share the gate deadline"
        );
    }

    #[test]
    fn auth_probe_uses_the_native_base_path_when_the_patch_is_active() {
        let dir = TestDir::new("auth-native-base-path");
        let state = dir.state(crate::api::test_support::free_port());
        let venv = dir.0.join("home/venv");
        std::fs::create_dir_all(&venv).unwrap();
        assert_eq!(auth_probe_path(&state), "/api/auth/status");
        std::fs::write(venv.join(".qwenpaw-base-path-patch"), "fixture").unwrap();
        assert_eq!(auth_probe_path(&state), "/app/qwenpaw/web/api/auth/status");
    }
}
