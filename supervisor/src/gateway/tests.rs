use super::*;
use crate::api::test_support::{free_port, TestDir};
use std::io::Write;
use std::os::unix::{
    fs::{symlink, PermissionsExt},
    net::{UnixListener as StdUnixListener, UnixStream},
};

#[test]
fn gateway_peer_trust_uses_root_uid_and_only_allows_test_fallback_for_nonroot() {
    let helper = Path::new("/tmp/gateway-helper");
    assert!(trusted_gateway_peer(0, None, None));
    assert!(trusted_gateway_peer(
        0,
        Some(Path::new("/tmp/unrelated")),
        Some(helper)
    ));
    assert!(!trusted_gateway_peer(1000, None, None));
    assert!(!trusted_gateway_peer(1000, None, Some(helper)));
    assert!(trusted_gateway_peer(1000, Some(helper), Some(helper)));
    assert!(!trusted_gateway_peer(
        1000,
        Some(Path::new("/tmp/unrelated")),
        Some(helper)
    ));
}

#[test]
fn path_requires_the_observed_full_prefix_and_never_double_strips() {
    assert_eq!(normalize_path(PREFIX).unwrap(), "/");
    assert_eq!(normalize_path(&format!("{PREFIX}/")).unwrap(), "/");
    assert_eq!(
        normalize_path(&format!("{PREFIX}/api/status")).unwrap(),
        "/api/status"
    );
    for path in ["/status", "/", "/app/qwenpaw-other/api/status"] {
        assert_eq!(normalize_path(path), Err(StatusCode::NOT_FOUND));
    }
    for (path, tail) in [
        ("/app/qwenpaw/../var", "/../var"),
        ("/app/qwenpaw//api/status", "//api/status"),
    ] {
        assert_eq!(normalize_path(path).unwrap(), tail);
    }
    for path in ["/app/qwenpaw/api/%73tatus", "/app/qwenpaw/api/a//b"] {
        assert_eq!(normalize_path(path), Err(StatusCode::BAD_REQUEST));
    }
    assert_eq!(
        normalize_path("/app/qwenpaw/app/qwenpaw").unwrap(),
        "/app/qwenpaw"
    );
}

fn admin_headers() -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert("x-trim-userid", HeaderValue::from_static("1000"));
    headers.insert("x-trim-username", HeaderValue::from_static("test-admin"));
    headers.insert("x-trim-isadmin", HeaderValue::from_static("true"));
    headers
}

fn peer() -> Peer {
    let pid = std::process::id() as i32;
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).unwrap();
    Peer {
        uid: 0,
        pid,
        starttime: crate::service::parse_starttime(&stat).unwrap(),
    }
}

fn stale_peer(uid: u32) -> Peer {
    Peer {
        uid,
        pid: i32::MAX,
        starttime: 0,
    }
}

fn request(
    method: &str,
    path: &str,
    headers: HeaderMap,
    body: impl Into<Body>,
    accepted: Option<Peer>,
) -> Request<Body> {
    let mut request = Request::builder()
        .method(method)
        .uri(path)
        .body(body.into())
        .unwrap();
    *request.headers_mut() = headers;
    request.extensions_mut().insert(accepted);
    request
}

fn chown_fixture_to_package(root: &Path) {
    if unsafe { libc::geteuid() } != 0 {
        return;
    }
    fn visit(path: &Path) {
        let metadata = fs::symlink_metadata(path).unwrap();
        if !metadata.file_type().is_symlink() {
            let native = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()).unwrap();
            assert_eq!(unsafe { libc::chown(native.as_ptr(), 1000, 1000) }, 0);
        }
        if metadata.is_dir() {
            for entry in fs::read_dir(path).unwrap() {
                visit(&entry.unwrap().path());
            }
        }
    }
    visit(root);
}

fn fixture(label: &str) -> (TestDir, AppState, Router) {
    let dir = TestDir::new(label);
    let mut state = dir.state(free_port());
    state.token = "server-internal-token-not-for-browsers".into();
    let www = dir.0.join("www");
    fs::create_dir(&www).unwrap();
    fs::write(www.join("index.html"), b"<html>gateway fixture</html>").unwrap();
    fs::create_dir(www.join("assets")).unwrap();
    fs::write(www.join("assets/test.js"), b"/* fixture */").unwrap();
    let router = build_router(state.clone(), www, None);
    (dir, state, router)
}

#[tokio::test]
async fn stale_root_peer_can_read_admin_page_but_stale_nonroot_peer_cannot() {
    let (_dir, _state, router) = fixture("gateway-stale-peer");
    for (uid, expected) in [(0, StatusCode::OK), (1000, StatusCode::FORBIDDEN)] {
        let stale = stale_peer(uid);
        assert!(stale.executable().is_err());
        let response = router
            .clone()
            .oneshot(request(
                "GET",
                PREFIX,
                admin_headers(),
                Body::empty(),
                Some(stale),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), expected, "stale peer uid={uid}");
    }
}

#[tokio::test]
async fn nonroot_peer_requires_matching_explicit_test_fallback() {
    let (dir, state, _) = fixture("gateway-test-fallback");
    let mut live = peer();
    live.uid = 1000;
    let executable = std::env::current_exe().unwrap();
    for (test_exe, accepted, expected) in [
        (None, live, StatusCode::FORBIDDEN),
        (Some(dir.0.join("other")), live, StatusCode::FORBIDDEN),
        (Some(executable.clone()), live, StatusCode::OK),
        (Some(executable), stale_peer(1000), StatusCode::FORBIDDEN),
    ] {
        let response = build_router(state.clone(), dir.0.join("www"), test_exe)
            .oneshot(request(
                "GET",
                PREFIX,
                admin_headers(),
                Body::empty(),
                Some(accepted),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), expected);
    }
}

#[tokio::test]
async fn static_page_issues_signed_cookie_and_preserves_head_compression_and_allowlist() {
    let (dir, state, router) = fixture("gateway-static");
    fs::write(dir.0.join("www/index.html.gz"), b"compressed-fixture").unwrap();
    for (method, accept, length, encoding) in [
        ("GET", "gzip;q=0", 28, None),
        ("HEAD", "gzip", 18, Some("gzip")),
    ] {
        let mut headers = admin_headers();
        headers.insert("x-forwarded-proto", HeaderValue::from_static("https"));
        headers.insert("accept-encoding", HeaderValue::from_str(accept).unwrap());
        let response = router
            .clone()
            .oneshot(request(
                method,
                PREFIX,
                headers,
                Body::empty(),
                Some(peer()),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let cookie = response.headers()[header::SET_COOKIE].to_str().unwrap();
        assert!(cookie.starts_with("__Host-qwenpaw_csrf="));
        assert!(cookie.ends_with("; Path=/; SameSite=Lax; Secure"));
        assert!(!cookie.contains(&state.token));
        assert!(!cookie.contains("Domain="));
        assert_eq!(
            response
                .headers()
                .get_all(header::SET_COOKIE)
                .iter()
                .count(),
            1
        );
        let token = cookie.split_once(';').unwrap().0.split_once('=').unwrap().1;
        let identity = platform_identity(&admin_headers()).unwrap();
        let csrf = Csrf {
            secret: &state.token,
            identity: &identity,
            secure: true,
        };
        assert!(csrf.valid(token, now()));
        let other_identity = Identity {
            userid: "1001".into(),
            username: identity.username.clone(),
            admin: true,
        };
        assert!(!Csrf {
            identity: &other_identity,
            ..csrf
        }
        .valid(token, now()));
        assert_eq!(
            response.headers()[header::CONTENT_LENGTH],
            length.to_string()
        );
        assert_eq!(
            response
                .headers()
                .get(header::CONTENT_ENCODING)
                .and_then(|value| value.to_str().ok()),
            encoding
        );
        let bytes = to_bytes(response.into_body(), 4096).await.unwrap();
        assert_eq!(bytes.len(), if method == "HEAD" { 0 } else { length });
    }
    for path in [
        "/app/qwenpaw/var/supervisor-token",
        "/app/qwenpaw/app/qwenpaw",
        "/app/qwenpaw/.hidden",
        "/app/qwenpaw/api.cgi",
    ] {
        let response = router
            .clone()
            .oneshot(request(
                "GET",
                path,
                admin_headers(),
                Body::empty(),
                Some(peer()),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "{path}");
    }
    for path in [
        "/app/qwenpaw/%2e%2e/secret",
        "/app/qwenpaw/%252e%252e/secret",
        "/app/qwenpaw/%2fetc",
        "/app/qwenpaw/%00",
        "/app/qwenpaw/%5cetc",
    ] {
        let response = router
            .clone()
            .oneshot(request(
                "GET",
                path,
                admin_headers(),
                Body::empty(),
                Some(peer()),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{path}");
    }
    fs::remove_file(dir.0.join("www/assets/test.js")).unwrap();
    symlink(&state.token, dir.0.join("www/assets/test.js")).unwrap();
    let response = router
        .oneshot(request(
            "GET",
            "/app/qwenpaw/assets/test.js",
            admin_headers(),
            Body::empty(),
            Some(peer()),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn static_path_errors_keep_shared_representation_length_for_get_and_head() {
    let (_dir, _state, router) = fixture("gateway-static-errors");
    for (path, status, body) in [
        (
            "/app/qwenpaw/assets/../index.html",
            StatusCode::BAD_REQUEST,
            &b"Bad Request\n"[..],
        ),
        (
            "/app/qwenpaw//index.html",
            StatusCode::BAD_REQUEST,
            &b"Bad Request\n"[..],
        ),
        (
            "/app/qwenpaw/%252e%252e/secret",
            StatusCode::BAD_REQUEST,
            &b"Bad Request\n"[..],
        ),
        (
            "/app/qwenpaw/missing.js",
            StatusCode::NOT_FOUND,
            &b"Not Found\n"[..],
        ),
    ] {
        for method in ["GET", "HEAD"] {
            let response = router
                .clone()
                .oneshot(request(
                    method,
                    path,
                    admin_headers(),
                    Body::empty(),
                    Some(peer()),
                ))
                .await
                .unwrap();
            assert_eq!(response.status(), status, "{method} {path}");
            assert_eq!(
                response
                    .headers()
                    .get(header::CONTENT_LENGTH)
                    .and_then(|value| value.to_str().ok()),
                Some(body.len().to_string().as_str()),
                "{method} {path}"
            );
            assert!(!response.headers().contains_key(header::SET_COOKIE));
            let bytes = to_bytes(response.into_body(), 4096).await.unwrap();
            assert_eq!(
                &bytes[..],
                if method == "HEAD" { &[][..] } else { body },
                "{method} {path}"
            );
        }
    }
}

#[tokio::test]
async fn gateway_preserves_api_not_found_and_method_statuses() {
    let (_dir, _state, router) = fixture("gateway-api-errors");
    for (method, path, expected) in [
        ("GET", "/app/qwenpaw/api/unknown", StatusCode::NOT_FOUND),
        (
            "GET",
            "/app/qwenpaw/api/start",
            StatusCode::METHOD_NOT_ALLOWED,
        ),
    ] {
        let response = router
            .clone()
            .oneshot(request(
                method,
                path,
                admin_headers(),
                Body::empty(),
                Some(peer()),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), expected, "{method} {path}");
    }
}

#[tokio::test]
async fn static_gateway_rejects_write_methods_without_issuing_csrf_cookies() {
    let (_dir, _state, router) = fixture("gateway-static-method");
    let response = router
        .oneshot(request(
            "POST",
            PREFIX,
            admin_headers(),
            Body::empty(),
            Some(peer()),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(response.headers()[header::ALLOW], "GET, HEAD");
    assert_eq!(response.headers()[header::CONTENT_LENGTH], "19");
    assert!(!response.headers().contains_key(header::SET_COOKIE));
    assert_eq!(
        &to_bytes(response.into_body(), 4096).await.unwrap()[..],
        b"Method Not Allowed\n"
    );
}

const WRITE_ROUTES: &[&str] = &[
    "start",
    "stop",
    "restart",
    "logs/clear",
    "kernel/install",
    "kernel/uninstall",
    "kernel/pin",
    "kernel/admin-password",
    "port",
    "web-proxy/port",
    "settings",
    "mirror",
    "console-addon",
];
const READ_ROUTES: &[&str] = &[
    "authorized-dirs/available",
    "port/check",
    "settings/status",
    "status",
    "events",
    "logs",
    "web-proxy/port",
    "mirror",
    "console-addon",
    "kernel/install-status",
    "kernel/install-log",
    "kernel/versions",
    "kernel/release-notes",
    "kernel/environment",
];

#[tokio::test]
async fn all_management_routes_reject_missing_normal_forged_and_duplicate_identity_without_side_effects(
) {
    let (dir, state, router) = fixture("gateway-role-matrix");
    let marker = Path::new(&state.kernel_log);
    fs::write(marker, b"must remain").unwrap();
    let auth = dir.0.join(".qwenpaw.secret/auth.json");
    fs::create_dir_all(auth.parent().unwrap()).unwrap();
    fs::write(&auth, b"must remain").unwrap();
    for (method, routes) in [("GET", READ_ROUTES), ("POST", WRITE_ROUTES)] {
        for route in routes {
            for case in 0..6 {
                let mut headers = admin_headers();
                let mut accepted = Some(peer());
                match case {
                    0 => {
                        headers.remove("x-trim-userid");
                    }
                    1 => {
                        headers.insert("x-trim-isadmin", HeaderValue::from_static("false"));
                    }
                    2 => {
                        accepted = None;
                    }
                    3 => {
                        let mut denied = peer();
                        denied.uid = 1000;
                        accepted = Some(denied);
                    }
                    4 => {
                        headers.append("x-trim-isadmin", HeaderValue::from_static("true"));
                    }
                    _ => {
                        headers.remove("x-trim-username");
                    }
                }
                headers.insert(
                    "x-supervisor-token",
                    HeaderValue::from_str(&state.token).unwrap(),
                );
                let response = router
                    .clone()
                    .oneshot(request(
                        method,
                        &format!("{PREFIX}/api/{route}"),
                        headers,
                        r#"{"port":18089,"version":"2.0.0"}"#,
                        accepted,
                    ))
                    .await
                    .unwrap();
                assert_eq!(
                    response.status(),
                    StatusCode::FORBIDDEN,
                    "{route} case {case}"
                );
            }
        }
    }
    assert_eq!(fs::read(marker).unwrap(), b"must remain");
    assert_eq!(fs::read(&auth).unwrap(), b"must remain");
    assert!(!Path::new(&state.var_dir).join("service_port").exists());
    assert!(!state.install.snapshot().running);
    assert!(!state.kernel.status_now().running);
}

fn csrf_headers(state: &AppState, secure: bool) -> (HeaderMap, String) {
    let mut headers = admin_headers();
    let identity = platform_identity(&headers).unwrap();
    let token = Csrf {
        secret: &state.token,
        identity: &identity,
        secure,
    }
    .issue(now())
    .unwrap();
    headers.insert(
        header::COOKIE,
        HeaderValue::from_str(&format!("{}={token}", cookie_name(secure))).unwrap(),
    );
    if secure {
        headers.insert("x-forwarded-proto", HeaderValue::from_static("https"));
    }
    (headers, token)
}

#[tokio::test]
async fn gateway_port_receipt_requires_matching_instance_and_sequence() {
    let (_dir, state, router) = fixture("gateway-port-receipt");
    fs::write(
        &state.ui_config_file,
        r#"{".url":{"qwenpaw.main":{},"qwenpaw.console":{}}}"#,
    )
    .unwrap();
    let (mut headers, token) = csrf_headers(&state, false);
    headers.insert("x-csrf-token", HeaderValue::from_str(&token).unwrap());
    headers.insert("prefer", HeaderValue::from_static("respond-async"));
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    let accepted = router
        .clone()
        .oneshot(request(
            "POST",
            &format!("{PREFIX}/api/port"),
            headers,
            r#"{"port":19360}"#,
            Some(peer()),
        ))
        .await
        .unwrap();
    assert_eq!(accepted.status(), StatusCode::ACCEPTED);
    let receipt: serde_json::Value =
        serde_json::from_slice(&to_bytes(accepted.into_body(), 4096).await.unwrap()).unwrap();
    assert_eq!(receipt["running"], true);
    assert!(receipt.get("success").is_none());
    let id = receipt["instance"].as_str().unwrap();
    let seq = receipt["seq"].as_u64().unwrap();
    let query = format!("seq={seq}&instance={id}");
    for (params, status) in [
        (format!("seq={seq}&instance=older"), StatusCode::NOT_FOUND),
        (format!("seq=0&instance={id}"), StatusCode::NOT_FOUND),
        (format!("{query}&seq={seq}"), StatusCode::BAD_REQUEST),
        (format!("{query}&_t=1"), StatusCode::OK),
    ] {
        for attempt in 0..100 {
            let result = router
                .clone()
                .oneshot(request(
                    "GET",
                    &format!("{PREFIX}/api/settings/status?{params}"),
                    admin_headers(),
                    Body::empty(),
                    Some(peer()),
                ))
                .await
                .unwrap();
            assert_eq!(result.status(), status);
            if status != StatusCode::OK {
                break;
            }
            let data: serde_json::Value =
                serde_json::from_slice(&to_bytes(result.into_body(), 4096).await.unwrap()).unwrap();
            assert_eq!(data["seq"], seq);
            assert_eq!(data["instance"], id);
            if data["running"] == false {
                assert_eq!(data["success"], true, "{data}");
                assert_eq!(data["port"], 19360);
                break;
            }
            assert!(attempt < 99, "{data}");
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    }
}

#[tokio::test]
async fn gateway_forwards_port_check_query_with_admin_gate_and_no_side_effects() {
    let (_dir, state, router) = fixture("gateway-port-precheck");
    for (query, status, code) in [
        (
            format!("port={}&target=kernel", state.supervisor_port),
            StatusCode::BAD_REQUEST,
            Some("supervisor_port_in_use"),
        ),
        (
            "port=80&target=web-proxy".into(),
            StatusCode::BAD_REQUEST,
            Some("invalid_port_range"),
        ),
        ("port=19360&target=kernel".into(), StatusCode::OK, None),
    ] {
        let response = router
            .clone()
            .oneshot(request(
                "GET",
                &format!("{PREFIX}/api/port/check?{query}"),
                admin_headers(),
                Body::empty(),
                Some(peer()),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), status, "{query}");
        let payload: serde_json::Value =
            serde_json::from_slice(&to_bytes(response.into_body(), 4096).await.unwrap()).unwrap();
        if let Some(code) = code {
            assert_eq!(payload["code"], code, "{query} {payload}");
        } else {
            assert_eq!(payload["success"], true, "{payload}");
        }
        assert!(!Path::new(&state.var_dir).join("service_port").exists());
        assert!(!Path::new(&state.var_dir)
            .join("settings-transaction.json")
            .exists());
    }
}

#[tokio::test]
async fn console_addon_requires_admin_csrf_and_rejects_legacy_uploads() {
    let (_dir, state, router) = fixture("gateway-addon");
    let path = format!("{PREFIX}/api/console-addon");
    let send = |method: &str, headers, body: String| {
        router
            .clone()
            .oneshot(request(method, &path, headers, body, Some(peer())))
    };
    let get = send("GET", admin_headers(), String::new()).await.unwrap();
    assert_eq!(get.status(), StatusCode::OK);
    let data: serde_json::Value =
        serde_json::from_slice(&to_bytes(get.into_body(), 4096).await.unwrap()).unwrap();
    assert_eq!(data["selection"], "official");
    assert_eq!(data["revision"], "0");
    let (mut headers, token) = csrf_headers(&state, false);
    let change = json!({"selection":"official", "revision":"0"}).to_string();
    let large = serde_json::json!({"action":"install", "revision":"0", "sha256":"0".repeat(64), "payload":"x".repeat(90_000)}).to_string();
    assert_eq!(
        send("POST", headers.clone(), change.clone())
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    headers.insert("x-csrf-token", HeaderValue::from_str(&token).unwrap());
    let mut guest = headers.clone();
    guest.insert("x-trim-isadmin", HeaderValue::from_static("false"));
    assert_eq!(
        send("POST", guest, change.clone()).await.unwrap().status(),
        StatusCode::FORBIDDEN
    );
    let ordinary = request(
        "POST",
        &format!("{PREFIX}/api/mirror"),
        headers.clone(),
        large.clone(),
        Some(peer()),
    );
    assert_eq!(
        router.clone().oneshot(ordinary).await.unwrap().status(),
        StatusCode::PAYLOAD_TOO_LARGE
    );
    assert_eq!(
        send("POST", headers.clone(), large).await.unwrap().status(),
        StatusCode::PAYLOAD_TOO_LARGE
    );
    for invalid in [
        json!({"revision":"0", "action":"install", "payload":"abc"}),
        json!({"revision":"0", "selection":"official", "payload":"abc"}),
        json!({"revision":"0", "selection":"other"}),
        json!({"revision":"0", "selection":"dsh-web"}),
    ] {
        assert_eq!(
            send("POST", headers.clone(), invalid.to_string())
                .await
                .unwrap()
                .status(),
            StatusCode::BAD_REQUEST
        );
    }
    let _operation = state.core.begin_operation().unwrap();
    assert_eq!(
        send("POST", headers, change).await.unwrap().status(),
        StatusCode::CONFLICT
    );
    assert!(!Path::new(&state.var_dir)
        .join("console-addon.json")
        .exists());
}

#[tokio::test]
async fn console_addon_gateway_changes_only_the_next_kernel() {
    use crate::api::test_support::{install_python, KernelGuard};
    let (dir, state, router) = fixture("gateway-frontend");
    let _guard = KernelGuard(state.kernel.clone());
    let (mut headers, token) = csrf_headers(&state, false);
    headers.insert("x-csrf-token", HeaderValue::from_str(&token).unwrap());
    let send = |selection: &str, revision: &str| {
        let body = json!({"selection":selection,"revision":revision});
        router.clone().oneshot(request(
            "POST",
            &format!("{PREFIX}/api/console-addon"),
            headers.clone(),
            body.to_string(),
            Some(peer()),
        ))
    };
    crate::console_addon::test_install(&dir.0);
    let official = crate::install::base_path_patch::official::test_bundle(&dir.0);
    install_python(
        &dir,
        &state,
        r#"import os, time
assert os.environ['QWENPAW_BASE_PATH'] == '/app/qwenpaw/web'
static = pathlib.Path(os.environ['QWENPAW_CONSOLE_STATIC_DIR'])
assert static == root / 'www/dsh-web' or (static.parent == root / 'var/official-console/2.3.1.post1' and len(static.name) == 64)
(root / 'pending').write_bytes((static / 'index.html').read_bytes())
(root / 'pending').rename(root / 'served')
time.sleep(30)
"#,
    );
    let mut revision = "0".to_string();
    for next in ["dsh-web", "official"] {
        let response = send(next, &revision).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let status: serde_json::Value =
            serde_json::from_slice(&to_bytes(response.into_body(), 4096).await.unwrap()).unwrap();
        assert_eq!(status["next"], next);
        assert_eq!(status["selection"], next);
        assert!(status.get("payload").is_none());
        assert_eq!(
            send(next, &revision).await.unwrap().status(),
            StatusCode::CONFLICT
        );
        revision = status["revision"].as_str().unwrap().to_owned();
        if next == "official" {
            assert_eq!(status["current"], "dsh-web");
            assert_eq!(status["pending_restart"], true);
            state.kernel.stop_verified_sync().unwrap();
            fs::remove_file(dir.0.join("served")).unwrap();
        } else {
            assert_eq!(status["current"], "stopped");
            assert_eq!(status["pending_restart"], false);
        }
        state.kernel.spawn().unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !dir.0.join("served").exists() && std::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let expected = if next == "official" {
            b"official".to_vec()
        } else {
            fs::read(dir.0.join("www/dsh-web/index.html")).unwrap()
        };
        assert_eq!(fs::read(dir.0.join("served")).unwrap(), expected);
        assert!(!dir.0.join("var/console-addon-live").exists());
    }
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(official, fs::Permissions::from_mode(0o700)).unwrap();
}

#[tokio::test]
async fn mirror_api_reads_writes_and_rejects_invalid_or_busy_updates_without_side_effects() {
    let (_dir, state, router) = fixture("gateway-mirror-api");
    let read = router
        .clone()
        .oneshot(request(
            "GET",
            &format!("{PREFIX}/api/mirror"),
            admin_headers(),
            Body::empty(),
            Some(peer()),
        ))
        .await
        .unwrap();
    assert_eq!(read.status(), StatusCode::OK);
    let payload: serde_json::Value =
        serde_json::from_slice(&to_bytes(read.into_body(), 4096).await.unwrap()).unwrap();
    assert_eq!(payload["success"], true);
    assert_eq!(
        payload["mirror"],
        "https://mirrors.cloud.tencent.com/pypi/simple"
    );
    assert!(!Path::new(&state.var_dir).join("pip-mirror").exists());

    let (mut headers, token) = csrf_headers(&state, false);
    headers.insert("x-csrf-token", HeaderValue::from_str(&token).unwrap());
    let path = Path::new(&state.var_dir).join("pip-mirror");
    let mirror_request = request(
        "POST",
        &format!("{PREFIX}/api/mirror"),
        headers.clone(),
        r#"{"mirror":"https://mirror.example/simple"}"#,
        Some(peer()),
    );
    let response = router.clone().oneshot(mirror_request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let payload: serde_json::Value =
        serde_json::from_slice(&to_bytes(response.into_body(), 4096).await.unwrap()).unwrap();
    assert_eq!(payload["success"], true);
    assert_eq!(fs::read(&path).unwrap(), b"https://mirror.example/simple\n");
    let before_bytes = fs::read(&path).unwrap();
    let before_modified = fs::metadata(&path).unwrap().modified().unwrap();

    let response = router
        .clone()
        .oneshot(request(
            "POST",
            &format!("{PREFIX}/api/mirror"),
            headers.clone(),
            r#"{"mirror":"https://mirror.example/simple;touch /tmp/invalid"}"#,
            Some(peer()),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(fs::read(&path).unwrap(), before_bytes);
    assert_eq!(
        fs::metadata(&path).unwrap().modified().unwrap(),
        before_modified
    );

    let _operation = state.core.try_operation().unwrap();
    let response = router
        .oneshot(request(
            "POST",
            &format!("{PREFIX}/api/mirror"),
            headers,
            r#"{"mirror":"https://later.example/simple"}"#,
            Some(peer()),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert_eq!(fs::read(&path).unwrap(), before_bytes);
    assert_eq!(
        fs::metadata(&path).unwrap().modified().unwrap(),
        before_modified
    );
}

#[tokio::test]
async fn csrf_rejections_cover_every_mutation_and_preserve_logs() {
    let (_dir, state, router) = fixture("gateway-csrf-matrix");
    fs::write(&state.kernel_log, b"keep logs").unwrap();
    for route in WRITE_ROUTES {
        for case in 0..8 {
            let (mut headers, token) = csrf_headers(&state, true);
            let mut body = "{}".to_owned();
            match case {
                0 => {}
                1 => {
                    headers.insert("x-csrf-token", HeaderValue::from_static("wrong"));
                }
                2 => {
                    headers.insert("x-csrf-token", HeaderValue::from_str(&token).unwrap());
                    headers.remove(header::COOKIE);
                }
                3 => {
                    headers.insert("x-csrf-token", HeaderValue::from_str(&token).unwrap());
                    headers.append(header::COOKIE, headers[header::COOKIE].clone());
                }
                4 => {
                    headers.insert("x-csrf-token", HeaderValue::from_str(&token).unwrap());
                    headers.append("x-csrf-token", HeaderValue::from_str(&token).unwrap());
                }
                5 => {
                    body = format!(r#"{{"_csrf":"{token}","_csrf":"{token}"}}"#);
                }
                6 => {
                    headers.insert("x-csrf-token", HeaderValue::from_str(&token).unwrap());
                    body = format!(r#"{{"_csrf":"{token}"}}"#);
                }
                _ => {
                    headers.insert("x-csrf-token", HeaderValue::from_str(&token).unwrap());
                    headers.insert("sec-fetch-site", HeaderValue::from_static("cross-site"));
                }
            }
            let response = router
                .clone()
                .oneshot(request(
                    "POST",
                    &format!("{PREFIX}/api/{route}"),
                    headers,
                    body,
                    Some(peer()),
                ))
                .await
                .unwrap();
            assert_eq!(
                response.status(),
                StatusCode::FORBIDDEN,
                "{route}, CSRF case {case}"
            );
            assert!(
                !response.headers().contains_key(header::SET_COOKIE),
                "non-expiry CSRF rejection must not rotate the cookie: {route}, case {case}"
            );
        }
    }
    assert_eq!(fs::read(&state.kernel_log).unwrap(), b"keep logs");
    assert!(!state.install.snapshot().running);
}

#[tokio::test]
async fn csrf_accepts_header_json_and_form_with_host_rewriting_and_overwrites_internal_token() {
    let (_dir, state, router) = fixture("gateway-csrf-positive");
    for secure in [false, true] {
        for source in 0..3 {
            fs::write(&state.kernel_log, b"clear me").unwrap();
            let (mut headers, token) = csrf_headers(&state, secure);
            headers.insert(header::HOST, HeaderValue::from_static("127.0.0.1"));
            headers.insert(
                header::ORIGIN,
                HeaderValue::from_static("https://nas.example.test"),
            );
            headers.insert(
                header::REFERER,
                HeaderValue::from_static("https://nas.example.test/app/qwenpaw/"),
            );
            headers.insert(
                "x-supervisor-token",
                HeaderValue::from_static("attacker-value"),
            );
            let path = format!("{PREFIX}/api/logs/clear");
            let body = match source {
                0 => {
                    headers.insert("x-csrf-token", HeaderValue::from_str(&token).unwrap());
                    "{}".into()
                }
                1 => format!(r#"{{"_csrf":"{token}"}}"#),
                _ => {
                    headers.insert(
                        header::CONTENT_TYPE,
                        HeaderValue::from_static("application/x-www-form-urlencoded"),
                    );
                    format!("_csrf={token}")
                }
            };
            let response = router
                .clone()
                .oneshot(request("POST", &path, headers, body, Some(peer())))
                .await
                .unwrap();
            assert_eq!(
                response.status(),
                StatusCode::OK,
                "source {source}, secure {secure}"
            );
            assert!(!response.headers().contains_key("x-supervisor-token"));
            let bytes = to_bytes(response.into_body(), 4096).await.unwrap();
            assert!(!String::from_utf8_lossy(&bytes).contains(&state.token));
            assert_eq!(fs::read(&state.kernel_log).unwrap(), b"");
        }
    }
}

#[tokio::test]
async fn log_source_query_passes_through_gateway_admin_csrf_and_source_rules() {
    let (_dir, state, router) = fixture("gateway-log-source");
    let supervisor_log = Path::new(&state.var_dir).join("supervisor.log");
    fs::write(&state.kernel_log, b"kernel-gateway\n").unwrap();
    fs::write(&supervisor_log, b"panel-gateway\n").unwrap();

    let read = router
        .clone()
        .oneshot(request(
            "GET",
            &format!("{PREFIX}/api/logs?source=supervisor&tail=10"),
            admin_headers(),
            Body::empty(),
            Some(peer()),
        ))
        .await
        .unwrap();
    assert_eq!(read.status(), StatusCode::OK);
    let body = to_bytes(read.into_body(), 4096).await.unwrap();
    let value: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(value["logs"], serde_json::json!(["panel-gateway"]));

    let mut non_admin = admin_headers();
    non_admin.insert("x-trim-isadmin", HeaderValue::from_static("false"));
    let denied = router
        .clone()
        .oneshot(request(
            "GET",
            &format!("{PREFIX}/api/logs?source=supervisor"),
            non_admin,
            Body::empty(),
            Some(peer()),
        ))
        .await
        .unwrap();
    assert_eq!(denied.status(), StatusCode::FORBIDDEN);

    let (mut no_csrf_headers, _) = csrf_headers(&state, false);
    no_csrf_headers.remove("x-csrf-token");
    no_csrf_headers.insert(header::HOST, HeaderValue::from_static("127.0.0.1"));
    let no_csrf = router
        .clone()
        .oneshot(request(
            "POST",
            &format!("{PREFIX}/api/logs/clear?source=supervisor"),
            no_csrf_headers,
            "{}",
            Some(peer()),
        ))
        .await
        .unwrap();
    assert_eq!(no_csrf.status(), StatusCode::FORBIDDEN);
    assert_eq!(fs::read(&supervisor_log).unwrap(), b"panel-gateway\n");

    for (suffix, expected_status) in [
        ("source=invalid", StatusCode::BAD_REQUEST),
        ("source=supervisor", StatusCode::OK),
    ] {
        let (mut headers, token) = csrf_headers(&state, false);
        headers.insert("x-csrf-token", HeaderValue::from_str(&token).unwrap());
        headers.insert(header::HOST, HeaderValue::from_static("127.0.0.1"));
        headers.insert(header::ORIGIN, HeaderValue::from_static("http://127.0.0.1"));
        headers.insert(
            header::REFERER,
            HeaderValue::from_static("http://127.0.0.1/app/qwenpaw/"),
        );
        let response = router
            .clone()
            .oneshot(request(
                "POST",
                &format!("{PREFIX}/api/logs/clear?{suffix}"),
                headers,
                "{}",
                Some(peer()),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), expected_status, "{suffix}");
    }
    assert_eq!(fs::read(&supervisor_log).unwrap(), b"");
    assert_eq!(fs::read(&state.kernel_log).unwrap(), b"kernel-gateway\n");
}

#[tokio::test]
async fn csrf_query_parameter_alone_cannot_authorize_mutation() {
    let (_dir, state, router) = fixture("gateway-csrf-query");
    for secure in [false, true] {
        fs::write(&state.kernel_log, b"keep logs").unwrap();
        let (headers, token) = csrf_headers(&state, secure);
        let path = format!("{PREFIX}/api/logs/clear?_csrf={token}");
        let response = router
            .clone()
            .oneshot(request("POST", &path, headers, "{}", Some(peer())))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN, "secure {secure}");
        assert_eq!(fs::read(&state.kernel_log).unwrap(), b"keep logs");
    }
}

#[tokio::test]
async fn csrf_origin_policy_rejects_cross_site_and_malformed_forwarded_context() {
    let (_dir, state, router) = fixture("gateway-origin-policy");
    let mirror = Path::new(&state.var_dir).join("pip-mirror");
    fs::write(&mirror, b"baseline\n").unwrap();
    let (mut base, token) = csrf_headers(&state, true);
    base.insert(header::HOST, HeaderValue::from_static("127.0.0.1"));
    base.insert(
        header::ORIGIN,
        HeaderValue::from_static("https://nas.example.test"),
    );
    base.insert("x-csrf-token", HeaderValue::from_str(&token).unwrap());

    let mut same_origin = base.clone();
    same_origin.insert(
        header::REFERER,
        HeaderValue::from_static("https://nas.example.test/app/qwenpaw/"),
    );
    let mut forwarded = base.clone();
    forwarded.insert(
        "x-forwarded-host",
        HeaderValue::from_static("nas.example.test"),
    );
    let mut cross_site = base.clone();
    cross_site.insert(
        header::ORIGIN,
        HeaderValue::from_static("https://attacker.example.test"),
    );
    let mut malicious_forwarded = base.clone();
    malicious_forwarded.insert(
        "x-forwarded-host",
        HeaderValue::from_static("attacker.example.test"),
    );
    let mut duplicate_origin = same_origin.clone();
    duplicate_origin.append(
        header::ORIGIN,
        HeaderValue::from_static("https://nas.example.test"),
    );
    let mut duplicate_referer = same_origin.clone();
    duplicate_referer.append(
        header::REFERER,
        HeaderValue::from_static("https://nas.example.test/app/qwenpaw/"),
    );
    let mut referer_mismatch = base.clone();
    referer_mismatch.insert(
        header::REFERER,
        HeaderValue::from_static("https://attacker.example.test/app/qwenpaw/"),
    );
    let mut malformed_referer = base.clone();
    malformed_referer.insert(header::REFERER, HeaderValue::from_static("not-a-url"));
    let mut different_origin = same_origin.clone();
    different_origin.insert("sec-fetch-site", HeaderValue::from_static("same-site"));
    let mut duplicate_site = same_origin.clone();
    duplicate_site.append("sec-fetch-site", HeaderValue::from_static("same-origin"));
    duplicate_site.append("sec-fetch-site", HeaderValue::from_static("cross-site"));
    let mut cases = vec![
        (
            "same-site mutation",
            different_origin,
            StatusCode::FORBIDDEN,
        ),
        (
            "duplicate fetch metadata",
            duplicate_site,
            StatusCode::FORBIDDEN,
        ),
        (
            "same-origin Origin and Referer with rewritten Host",
            same_origin.clone(),
            StatusCode::OK,
        ),
        (
            "legal forwarded host and proto without Referer",
            forwarded,
            StatusCode::OK,
        ),
        (
            "cross-site Origin without Sec-Fetch-Site or Referer",
            cross_site,
            StatusCode::FORBIDDEN,
        ),
        (
            "missing Referer without forwarded host",
            base.clone(),
            StatusCode::FORBIDDEN,
        ),
        (
            "malicious forwarded host",
            malicious_forwarded,
            StatusCode::FORBIDDEN,
        ),
        ("duplicate Origin", duplicate_origin, StatusCode::FORBIDDEN),
        (
            "duplicate Referer",
            duplicate_referer,
            StatusCode::FORBIDDEN,
        ),
        (
            "mismatched Referer",
            referer_mismatch,
            StatusCode::FORBIDDEN,
        ),
        (
            "malformed Referer",
            malformed_referer,
            StatusCode::FORBIDDEN,
        ),
    ];
    for (label, origin) in [
        ("null Origin", "null"),
        ("malformed Origin", "not-an-origin"),
        ("Origin with path", "https://nas.example.test/path"),
        ("Origin with userinfo", "https://user@nas.example.test"),
        ("non-http Origin", "ftp://nas.example.test"),
    ] {
        let mut headers = same_origin.clone();
        headers.insert(header::ORIGIN, HeaderValue::from_static(origin));
        cases.push((label, headers, StatusCode::FORBIDDEN));
    }

    for (label, headers, expected) in cases {
        let response = router
            .clone()
            .oneshot(request(
                "POST",
                &format!("{PREFIX}/api/mirror"),
                headers,
                r#"{"mirror":"https://mirror.example/simple"}"#,
                Some(peer()),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), expected, "{label}");
        if expected == StatusCode::OK {
            assert_eq!(
                fs::read(&mirror).unwrap(),
                b"https://mirror.example/simple\n",
                "{label}"
            );
            fs::write(&mirror, b"baseline\n").unwrap();
        } else {
            assert_eq!(fs::read(&mirror).unwrap(), b"baseline\n", "{label}");
        }
    }
}

#[tokio::test]
async fn expired_csrf_is_not_accepted_but_issues_a_replacement_for_retry() {
    let (_dir, state, router) = fixture("gateway-csrf-expired-refresh");
    fs::write(&state.kernel_log, b"keep logs").unwrap();
    let identity = platform_identity(&admin_headers()).unwrap();
    let csrf = Csrf {
        secret: &state.token,
        identity: &identity,
        secure: true,
    };
    let expired = csrf.issue(now() - CSRF_LIFETIME - 1).unwrap();
    let mut headers = admin_headers();
    headers.insert("x-forwarded-proto", HeaderValue::from_static("https"));
    headers.insert(
        header::COOKIE,
        HeaderValue::from_str(&format!("{}={expired}", cookie_name(true))).unwrap(),
    );
    headers.insert("x-csrf-token", HeaderValue::from_str(&expired).unwrap());

    let response = router
        .oneshot(request(
            "POST",
            &format!("{PREFIX}/api/logs/clear"),
            headers,
            "{}",
            Some(peer()),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let replacement = response.headers()[header::SET_COOKIE].to_str().unwrap();
    let token = replacement
        .split_once(';')
        .unwrap()
        .0
        .split_once('=')
        .unwrap()
        .1;
    assert_ne!(token, expired);
    assert!(csrf.valid(token, now()));
    let payload: serde_json::Value =
        serde_json::from_slice(&to_bytes(response.into_body(), 4096).await.unwrap()).unwrap();
    assert_eq!(payload["code"], "csrf_refreshed");
    assert_eq!(fs::read(&state.kernel_log).unwrap(), b"keep logs");
}

#[test]
fn csrf_signatures_are_user_scheme_secret_and_time_bound() {
    let identity = platform_identity(&admin_headers()).unwrap();
    let csrf = Csrf {
        secret: "secret-a",
        identity: &identity,
        secure: true,
    };
    let token = csrf.issue(1000).unwrap();
    assert!(csrf.valid(&token, 1000));
    assert!(!csrf.valid(&token, 999));
    assert!(!csrf.valid(&token, 1000 + CSRF_LIFETIME + 1));
    assert!(!Csrf {
        secret: "secret-b",
        identity: &identity,
        secure: true
    }
    .valid(&token, 1000));
    assert!(!Csrf {
        secret: "secret-a",
        identity: &identity,
        secure: false
    }
    .valid(&token, 1000));
    let other = Identity {
        userid: "1001".into(),
        username: identity.username.clone(),
        admin: true,
    };
    assert!(!Csrf {
        secret: "secret-a",
        identity: &other,
        secure: true
    }
    .valid(&token, 1000));
    assert!(!csrf.valid("attacker.attacker.attacker", 1000));
}

#[test]
fn bind_reuses_control_safety_and_only_cleans_its_own_inode() {
    let dir = TestDir::new("gateway-bind");
    let path = dir.0.join("gateway.sock");
    fs::write(&path, b"sentinel").unwrap();
    assert!(bind(&path).is_err());
    assert_eq!(fs::read(&path).unwrap(), b"sentinel");
    fs::remove_file(&path).unwrap();
    symlink(dir.0.join("missing"), &path).unwrap();
    assert!(bind(&path).is_err());
    fs::remove_file(&path).unwrap();
    let bound = bind(&path).unwrap();
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let identity = SocketIdentity::from_path(&path).unwrap();
    assert!(bind(&path).is_err());
    drop(bound);
    let replacement = bind(&path).unwrap();
    let replacement_identity = SocketIdentity::from_path(&path).unwrap();
    identity.remove_if_owned(&path);
    assert!(path.exists());
    drop(replacement);
    replacement_identity.remove_if_owned(&path);
    assert!(!path.exists());
}

#[test]
fn bind_reclaims_an_independently_stale_owned_gateway_socket() {
    let dir = TestDir::new("gateway-independent-stale-socket");
    let path = dir.0.join("gateway.sock");
    let stale = StdUnixListener::bind(&path).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    let old = fs::symlink_metadata(&path).unwrap();
    let old_inode = SocketIdentity::from_path(&path).unwrap();
    drop(stale);

    let bound = bind(&path).unwrap();
    let current = fs::symlink_metadata(&path).unwrap();
    assert!(current.file_type().is_socket());
    assert_eq!(current.uid(), unsafe { libc::geteuid() });
    assert_ne!((old.dev(), old.ino()), (current.dev(), current.ino()));
    drop(bound);
    drop(old_inode);
    assert!(!path.exists());
}

#[test]
fn bind_rejects_an_active_gateway_socket_without_replacing_it() {
    let dir = TestDir::new("gateway-active-socket");
    let path = dir.0.join("gateway.sock");
    let listener = StdUnixListener::bind(&path).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    let original = fs::symlink_metadata(&path).unwrap();

    assert!(matches!(
        bind(&path),
        Err(error) if error.kind() == io::ErrorKind::AddrInUse
    ));
    let current = fs::symlink_metadata(&path).unwrap();
    assert_eq!(
        (original.dev(), original.ino()),
        (current.dev(), current.ino())
    );
    assert!(current.file_type().is_socket());

    let client = UnixStream::connect(&path).unwrap();
    let (accepted, _) = listener.accept().unwrap();
    drop((client, accepted));
    assert_eq!((original.dev(), original.ino()), {
        let current = fs::symlink_metadata(&path).unwrap();
        (current.dev(), current.ino())
    });
}

fn uds_response_headers(stream: &mut UnixStream) -> String {
    use std::io::Read;
    let mut response = Vec::new();
    let mut byte = [0u8; 1];
    while !response.ends_with(b"\r\n\r\n") {
        stream.read_exact(&mut byte).unwrap();
        response.push(byte[0]);
        assert!(
            response.len() <= 16 * 1024,
            "HTTP headers exceeded fixture limit"
        );
    }
    String::from_utf8(response).unwrap()
}

#[tokio::test]
async fn bind_to_start_socket_replacement_is_rejected_and_preserved() {
    let dir = TestDir::new("gateway-bind-start-replacement");
    let path = dir.0.join("gateway.sock");
    let bound = bind(&path).unwrap();
    let original = fs::symlink_metadata(&path).unwrap();
    fs::remove_file(&path).unwrap();
    let replacement = StdUnixListener::bind(&path).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    let replacement_identity = fs::symlink_metadata(&path).unwrap();
    assert_ne!(
        (original.dev(), original.ino()),
        (replacement_identity.dev(), replacement_identity.ino())
    );

    let state = dir.state(free_port());
    let started = match start(
        bound,
        state,
        Path::new("/tmp/target-supervisor"),
        Path::new("/tmp/cmd/qwenpaw-supervisor"),
    ) {
        Ok(gateway) => {
            gateway.shutdown().await;
            false
        }
        Err(_) => true,
    };
    let preserved = fs::symlink_metadata(&path).is_ok_and(|current| {
        current.file_type().is_socket()
            && (current.dev(), current.ino())
                == (replacement_identity.dev(), replacement_identity.ino())
    });
    assert!(
        started && preserved,
        "start must reject the replaced path and preserve the replacement socket"
    );
    drop(replacement);
}

#[test]
fn gateway_path_cannot_alias_private_socket() {
    let dir = TestDir::new("gateway-socket-path");
    let private = dir.0.join("supervisor-control.sock");
    assert!(validate_socket_path(&private, &private).is_err());
    let linked = dir.0.join("alias");
    symlink(&dir.0, &linked).unwrap();
    assert!(validate_socket_path(&linked.join("supervisor-control.sock"), &private).is_err());
    assert!(validate_socket_path(Path::new("relative.sock"), &private).is_err());
    assert!(validate_socket_path(Path::new(""), &private).is_err());
    assert!(validate_socket_path(&dir.0.join("gateway.sock"), &private).is_ok());
}

async fn uds_request(path: PathBuf, request: String) -> String {
    tokio::task::spawn_blocking(move || {
        use std::io::{Read, Write};
        let mut stream = UnixStream::connect(path).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        stream.write_all(request.as_bytes()).unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        response
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn real_uds_peer_trust_and_authenticated_probe_follow_effective_uid() {
    let (dir, state, _) = fixture("gateway-real-uds");
    let path = dir.0.join("gateway.sock");
    let BoundGateway { listener, cleanup } = bind(&path).unwrap();
    let listener = tokio::net::UnixListener::from_std(listener).unwrap();
    let router = build_router(state.clone(), dir.0.join("www"), None);
    let (tx, rx) = watch::channel(false);
    let worker = tokio::spawn(serve(listener, cleanup, router, rx));
    let forged = uds_request(path.clone(), format!("GET {PREFIX}/api/status HTTP/1.1\r\nHost: localhost\r\nX-Trim-Userid: 1000\r\nX-Trim-Username: admin\r\nX-Trim-Isadmin: true\r\nConnection: close\r\n\r\n")).await;
    let expected = if unsafe { libc::geteuid() } == 0 {
        "HTTP/1.1 200"
    } else {
        "HTTP/1.1 403"
    };
    assert!(
        forged.starts_with(expected),
        "unexpected peer response: {forged}"
    );
    let no_token = uds_request(
        path.clone(),
        format!("GET {READY_PATH} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"),
    )
    .await;
    assert!(no_token.starts_with("HTTP/1.1 403"));
    let token_file = dir.0.join("probe-token");
    fs::write(&token_file, &state.token).unwrap();
    let probe_path = path.clone();
    let ready = tokio::task::spawn_blocking(move || {
        readiness(
            &probe_path,
            token_file.to_str().unwrap(),
            std::process::id() as i32,
        )
    })
    .await
    .unwrap();
    assert_eq!(ready, Ok(true));
    tx.send(true).unwrap();
    worker.await.unwrap();
    assert!(!path.exists());
    drop(bind(&path).unwrap());
}

#[test]
fn csrf_duplicates_and_scheme_fallback_are_rejected() {
    for cookie in [
        "qwenpaw_csrf=first; qwenpaw_csrf=second",
        "qwenpaw_csrf; qwenpaw_csrf=second",
        "__Host-qwenpaw_csrf=first; __Host-qwenpaw_csrf=second",
    ] {
        let mut headers = HeaderMap::new();
        headers.insert(header::COOKIE, HeaderValue::from_str(cookie).unwrap());
        assert!(selected_cookie(&headers, true).is_err());
        assert!(selected_cookie(&headers, false).is_err());
    }
    let mut headers = HeaderMap::new();
    headers.insert(
        header::COOKIE,
        HeaderValue::from_static("qwenpaw_csrf=legacy"),
    );
    assert_eq!(selected_cookie(&headers, true), Ok(None));
    headers.insert(
        header::COOKIE,
        HeaderValue::from_static("__Host-qwenpaw_csrf=secure"),
    );
    assert_eq!(selected_cookie(&headers, false), Ok(None));
    for query in ["_csrf=a&_csrf=b", "%5fcsrf=a&_csrf=b"] {
        assert_eq!(
            csrf_input(&HeaderMap::new(), Some(query), &mut b"{}".to_vec()),
            Ok(None)
        );
    }
    assert_eq!(
        csrf_input(
            &HeaderMap::new(),
            Some("_csrf=a"),
            &mut br#"{"_csrf":"b"}"#.to_vec()
        ),
        Ok(Some("b".into()))
    );
    assert!(csrf_input(
        &HeaderMap::new(),
        None,
        &mut br#"{"_csrf":"a","\u005fcsrf":"b"}"#.to_vec()
    )
    .is_err());
    let mut headers = HeaderMap::new();
    headers.insert("x-csrf-token", HeaderValue::from_static("a"));
    assert!(csrf_input(&headers, None, &mut br#"{"_csrf":"b"}"#.to_vec()).is_err());
}

#[test]
fn readiness_never_sends_a_token_to_an_unexpected_socket_peer() {
    use std::io::Read;
    let dir = TestDir::new("gateway-probe-credentials");
    let path = dir.0.join("probe.sock");
    let BoundGateway {
        listener,
        cleanup: _cleanup,
    } = bind(&path).unwrap();
    let token_file = dir.0.join("token");
    fs::write(&token_file, "supervisor-secret-not-for-another-peer").unwrap();
    assert!(readiness(&path, token_file.to_str().unwrap(), i32::MAX).is_err());
    let (mut accepted, _) = listener.accept().unwrap();
    let mut received = Vec::new();
    accepted.read_to_end(&mut received).unwrap();
    assert!(received.is_empty());
    fs::set_permissions(&path, fs::Permissions::from_mode(0o666)).unwrap();
    assert!(readiness(
        &path,
        token_file.to_str().unwrap(),
        std::process::id() as i32
    )
    .is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn real_uds_sse_quota_keeps_status_and_authenticated_readiness_available() {
    use std::io::Write;

    const EXPECTED_SSE_LIMIT: usize = 8;
    assert_eq!(
        unsafe { libc::geteuid() },
        0,
        "real gateway-peer test requires the isolated root test environment"
    );
    let (dir, state, _) = fixture("gateway-sse-quota");
    let path = dir.0.join("gateway-sse.sock");
    let BoundGateway { listener, cleanup } = bind(&path).unwrap();
    let listener = tokio::net::UnixListener::from_std(listener).unwrap();
    let router = build_router(state.clone(), dir.0.join("www"), None);
    let (tx, rx) = watch::channel(false);
    let worker = tokio::spawn(serve(listener, cleanup, router, rx));
    let mut streams = Vec::new();
    let admin = "X-Trim-Userid: 1000\r\nX-Trim-Username: test-admin\r\nX-Trim-Isadmin: true\r\n";
    for index in 0..=EXPECTED_SSE_LIMIT {
        let mut stream = UnixStream::connect(&path).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        stream
            .write_all(format!("GET {PREFIX}/api/events HTTP/1.1\r\nHost: localhost\r\n{admin}Connection: keep-alive\r\n\r\n").as_bytes())
            .unwrap();
        let response = uds_response_headers(&mut stream);
        if index < EXPECTED_SSE_LIMIT {
            assert!(
                response.starts_with("HTTP/1.1 200"),
                "SSE slot {index}: {response}"
            );
            streams.push(stream);
        } else {
            assert!(
                response.starts_with("HTTP/1.1 503"),
                "SSE overflow must be retryable: {response}"
            );
            assert!(
                response.to_ascii_lowercase().contains("retry-after: 1"),
                "missing Retry-After: {response}"
            );
        }
    }

    let status = uds_request(
        path.clone(),
        format!("GET {PREFIX}/api/status HTTP/1.1\r\nHost: localhost\r\n{admin}Connection: close\r\n\r\n"),
    )
    .await;
    assert!(
        status.starts_with("HTTP/1.1 200"),
        "status must retain non-SSE capacity: {status}"
    );

    let token_file = dir.0.join("sse-probe-token");
    fs::write(&token_file, &state.token).unwrap();
    assert_eq!(
        readiness(
            &path,
            token_file.to_str().unwrap(),
            std::process::id() as i32
        ),
        Ok(true)
    );

    drop(streams);
    tx.send(true).unwrap();
    worker.await.unwrap();
    assert!(!path.exists());
}

#[tokio::test]
async fn real_uds_connection_limit_returns_retryable_http_instead_of_reset() {
    let (dir, state, _) = fixture("gateway-connection-quota");
    let path = dir.0.join("gateway-cap.sock");
    let BoundGateway { listener, cleanup } = bind(&path).unwrap();
    let listener = tokio::net::UnixListener::from_std(listener).unwrap();
    let router = build_router(state, dir.0.join("www"), None);
    let (tx, rx) = watch::channel(false);
    let worker = tokio::spawn(serve(listener, cleanup, router, rx));
    let mut pending = Vec::new();
    for _ in 0..MAX_CONNECTIONS {
        let mut stream = UnixStream::connect(&path).unwrap();
        stream
            .write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\n")
            .unwrap();
        pending.push(stream);
    }
    let rejected = tokio::task::spawn_blocking(move || {
        use std::io::Read;
        let mut stream = UnixStream::connect(path).unwrap();
        if let Err(error) =
            stream.write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        {
            assert_eq!(
                error.kind(),
                std::io::ErrorKind::BrokenPipe,
                "overloaded write failed for an unexpected reason: {error}"
            );
        }
        let mut response = String::new();
        let _ = stream.read_to_string(&mut response);
        response
    })
    .await
    .unwrap();
    assert!(
        rejected.starts_with("HTTP/1.1 503"),
        "connection overflow must return HTTP 503 instead of reset: {rejected:?}"
    );
    assert!(
        rejected.to_ascii_lowercase().contains("retry-after: 1"),
        "missing Retry-After: {rejected}"
    );

    drop(pending);
    tx.send(true).unwrap();
    worker.await.unwrap();
}

#[tokio::test]
async fn real_uds_capacity_waits_for_a_slot_instead_of_immediately_rejecting() {
    let (dir, state, _) = fixture("gateway-capacity-wait");
    let path = dir.0.join("gateway-wait.sock");
    let BoundGateway { listener, cleanup } = bind(&path).unwrap();
    let listener = tokio::net::UnixListener::from_std(listener).unwrap();
    let router = build_router(state, dir.0.join("www"), std::env::current_exe().ok());
    let (tx, rx) = watch::channel(false);
    let worker = tokio::spawn(serve(listener, cleanup, router, rx));
    let mut pending = Vec::new();
    for _ in 0..MAX_CONNECTIONS {
        let mut stream = UnixStream::connect(&path).unwrap();
        stream
            .write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\n")
            .unwrap();
        pending.push(stream);
    }
    let waiting_path = path.clone();
    let waiting = tokio::task::spawn_blocking(move || {
        use std::io::Read;
        let mut stream = UnixStream::connect(waiting_path).unwrap();
        stream
            .write_all(b"GET /app/qwenpaw/ HTTP/1.1\r\nHost: localhost\r\nX-Trim-Userid: 1000\r\nX-Trim-Username: test-admin\r\nX-Trim-Isadmin: true\r\nConnection: close\r\n\r\n")
            .unwrap();
        let mut response = String::new();
        let _ = stream.read_to_string(&mut response);
        response
    });
    tokio::time::sleep(Duration::from_millis(100)).await;
    drop(pending.pop());
    let response = tokio::time::timeout(Duration::from_secs(3), waiting)
        .await
        .unwrap()
        .unwrap();
    assert!(
        response.starts_with("HTTP/1.1 200"),
        "a request waiting for a freed slot must succeed: {response:?}"
    );
    drop(pending);
    tx.send(true).unwrap();
    worker.await.unwrap();
}

#[tokio::test]
async fn actual_unix_http_uses_platform_identity_and_signed_double_submit_csrf() {
    let (dir, state, _) = fixture("gateway-http-e2e");
    fs::write(&state.kernel_log, b"do not clear until csrf passes").unwrap();
    let path = dir.0.join("gateway-e2e.sock");
    let BoundGateway { listener, cleanup } = bind(&path).unwrap();
    let listener = tokio::net::UnixListener::from_std(listener).unwrap();
    let router = build_router(state.clone(), dir.0.join("www"), None);
    let (tx, rx) = watch::channel(false);
    let worker = tokio::spawn(serve(listener, cleanup, router, rx));
    let admin = "X-Trim-Userid: 1000\r\nX-Trim-Username: test-admin\r\nX-Trim-Isadmin: true\r\n";
    let page = uds_request(
        path.clone(),
        format!("GET {PREFIX} HTTP/1.1\r\nHost: localhost\r\n{admin}Connection: close\r\n\r\n"),
    )
    .await;
    let status_line = page.lines().next().unwrap();
    if unsafe { libc::geteuid() } == 0 {
        assert!(status_line.starts_with("HTTP/1.1 200"), "{page}");
        let cookie = page
            .lines()
            .find(|line| line.starts_with("set-cookie:") || line.starts_with("Set-Cookie:"))
            .unwrap();
        let cookie = cookie.split_once(':').unwrap().1.trim();
        let (name, token) = cookie.split_once(';').unwrap().0.split_once('=').unwrap();
        assert_eq!(name, CSRF_COOKIE);
        assert!(!token.contains(&state.token));

        let denied = uds_request(path.clone(), format!("GET {PREFIX}/api/status HTTP/1.1\r\nHost: localhost\r\nAccept-Encoding: gzip\r\nX-Trim-Userid: 1001\r\nX-Trim-Username: regular\r\nX-Trim-Isadmin: false\r\nConnection: close\r\n\r\n")).await;
        assert!(denied.starts_with("HTTP/1.1 403"));
        let status = uds_request(path.clone(), format!("GET {PREFIX}/api/status HTTP/1.1\r\nHost: localhost\r\nAccept-Encoding: gzip\r\n{admin}X-Supervisor-Token: forged\r\nConnection: close\r\n\r\n")).await;
        assert!(status.starts_with("HTTP/1.1 200"), "{status}");
        assert!(!status
            .to_ascii_lowercase()
            .contains("\r\ncontent-encoding:"));
        assert!(!status.contains(&state.token));

        let denied_write = uds_request(path.clone(), format!("POST {PREFIX}/api/logs/clear HTTP/1.1\r\nHost: localhost\r\nAccept-Encoding: gzip\r\n{admin}Cookie: {name}={token}\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}" )).await;
        assert!(denied_write.starts_with("HTTP/1.1 403"));
        assert_eq!(
            fs::read(&state.kernel_log).unwrap(),
            b"do not clear until csrf passes"
        );
        let cleared = uds_request(path.clone(), format!("POST {PREFIX}/api/logs/clear HTTP/1.1\r\nHost: localhost\r\nAccept-Encoding: gzip\r\n{admin}Cookie: {name}={token}\r\nX-CSRF-Token: {token}\r\nX-Supervisor-Token: forged\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}" )).await;
        assert!(cleared.starts_with("HTTP/1.1 200"), "{cleared}");
        assert!(!cleared.contains(&state.token));
        assert_eq!(fs::read(&state.kernel_log).unwrap(), b"");
    } else {
        assert!(
            status_line.starts_with("HTTP/1.1 403"),
            "non-root peer must not impersonate fnOS gateway: {page}"
        );
    }
    tx.send(true).unwrap();
    worker.await.unwrap();
    assert!(!path.exists());
}

const COMPRESSED_JS: &[u8] = &[
    31, 139, 8, 0, 0, 0, 0, 0, 2, 3, 75, 206, 207, 43, 206, 207, 73, 213, 203, 201, 79, 215, 80,
    74, 206, 207, 45, 40, 74, 45, 46, 78, 77, 81, 210, 180, 6, 0, 150, 11, 87, 17, 26, 0, 0, 0,
];

#[derive(Debug)]
struct CapturedWebRequest {
    method: Method,
    uri: String,
    headers: HeaderMap,
    body: Vec<u8>,
}

async fn capture_web_upstream(
    axum::extract::State(sender): axum::extract::State<
        tokio::sync::mpsc::UnboundedSender<CapturedWebRequest>,
    >,
    request: Request<Body>,
) -> Response {
    let (parts, body) = request.into_parts();
    let bytes = to_bytes(body, 2 * 1024 * 1024).await.unwrap();
    let uri = parts.uri.path_and_query().map_or_else(
        || parts.uri.path().to_owned(),
        |value| value.as_str().to_owned(),
    );
    let authenticated = parts.headers.get(header::AUTHORIZATION)
        == Some(&HeaderValue::from_static("Bearer upstream-token"));
    let _ = sender.send(CapturedWebRequest {
        method: parts.method.clone(),
        uri: uri.clone(),
        headers: parts.headers,
        body: bytes.to_vec(),
    });

    if matches!(
        uri.as_str(),
        "/api/auth/status" | "/app/qwenpaw/web/api/auth/status"
    ) {
        return Json(json!({"enabled": true, "has_users": true})).into_response();
    }
    if matches!(
        uri.as_str(),
        "/api/auth/verify" | "/app/qwenpaw/web/api/auth/verify"
    ) {
        return if authenticated {
            Json(json!({"valid": true, "username": "fixture"})).into_response()
        } else {
            StatusCode::UNAUTHORIZED.into_response()
        };
    }
    if uri == "/" {
        return upstream_sample(
            include_bytes!("testdata/qwenpaw-2.2.2.post1-index.html"),
            "text/html; charset=utf-8",
        );
    }
    if matches!(
        uri.as_str(),
        "/app/qwenpaw/web/" | "/app/qwenpaw/web/login" | "/app/qwenpaw/web/chat/fixture"
    ) {
        return upstream_sample(
            br#"<head><base href="/app/qwenpaw/web/"><script>window.__qpBase = "/app/qwenpaw/web";</script><script type="module" src="./assets/native.js"></script></head>"#,
            "text/html; charset=utf-8",
        );
    }
    if uri == "/app/qwenpaw/web/assets/native.js" {
        return upstream_sample(
            br#"const asset = "/assets/unmodified.js";"#,
            "text/javascript; charset=utf-8",
        );
    }
    if uri == "/assets/auth-230-fixture.js" {
        return upstream_sample(
            br#"const endpoint = "/api" + "/auth/status";"#,
            "text/javascript; charset=utf-8",
        );
    }
    if matches!(
        uri.as_str(),
        "/assets/compressed-fixture.js" | "/app/qwenpaw/web/assets/compressed-fixture.js"
    ) {
        return Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "text/javascript; charset=utf-8")
            .header(header::CONTENT_ENCODING, "gzip")
            .header(header::CONTENT_LENGTH, COMPRESSED_JS.len())
            .body(Body::from(COMPRESSED_JS))
            .unwrap();
    }
    if uri == "/assets/index-BpFaGbCq.js" {
        return upstream_sample(
            include_bytes!("testdata/qwenpaw-2.2.2.post1-entry.js"),
            "text/javascript; charset=utf-8",
        );
    }
    if uri == "/assets/index-DZrIuh3B.js" {
        return upstream_sample(
            br#"function lP(e){const t="/console".replace(/^\/+|\/+$/g,"");return t?`/${t}`:""}const Ri=lP(),Yl="osPawAppId";function or(e){return Ri&&(e===Ri||e.startsWith(`${Ri}/`))?Ri:void 0}function Md(e){const t=or(e);return t?e.slice(t.length)||"/":e||"/"}function zo(e,t){return`${or(e)??""}${t}`}const openSession=e=>zo(location.pathname,`/chat/${encodeURIComponent(e.id)}`);"#,
            "text/javascript; charset=utf-8",
        );
    }
    if uri == "/assets/index-opcB8AGu.js" {
        return upstream_sample(
            include_bytes!("testdata/qwenpaw-2.3.0-chat.js"),
            "text/javascript; charset=utf-8",
        );
    }
    if uri == "/assets/index-BIY47dPN.js" {
        return upstream_sample(
            include_bytes!("testdata/qwenpaw-2.2.2.post1-login.js"),
            "text/javascript; charset=utf-8",
        );
    }
    if uri == "/assets/chat-vendor-DmgPIszx.css" {
        return upstream_sample(
            include_bytes!("testdata/qwenpaw-2.2.2.post1-chat.css"),
            "text/css; charset=utf-8",
        );
    }
    if uri == "/sse-hold" {
        let (sender, receiver) = tokio::sync::mpsc::channel::<Result<&'static str, io::Error>>(1);
        tokio::spawn(async move {
            sender.closed().await;
        });
        return Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "text/event-stream")
            .body(Body::from_stream(
                tokio_stream::wrappers::ReceiverStream::new(receiver),
            ))
            .unwrap();
    }
    if uri.starts_with("/sse") {
        let (sender, receiver) = tokio::sync::mpsc::channel(2);
        tokio::spawn(async move {
            if sender
                .send(Ok::<_, std::io::Error>("data: first\n\n".to_owned()))
                .await
                .is_ok()
            {
                tokio::time::sleep(Duration::from_secs(1)).await;
                let _ = sender.send(Ok("data: second\n\n".to_owned())).await;
            }
        });
        return Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "text/event-stream")
            .body(Body::from_stream(
                tokio_stream::wrappers::ReceiverStream::new(receiver),
            ))
            .unwrap();
    }
    if uri.starts_with("/api/console/chat") {
        return Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "text/event-stream")
            .body(Body::from(
                "data: {\"type\":\"message\",\"text\":\"hello\"}\n\n",
            ))
            .unwrap();
    }
    if uri == "/api/auth/preview-session" {
        return Response::builder()
            .status(StatusCode::NO_CONTENT)
            .header(
                header::SET_COOKIE,
                "qwenpaw_preview=fixture; Path=/api/files/preview/; HttpOnly; SameSite=Strict",
            )
            .body(Body::empty())
            .unwrap();
    }
    if uri.starts_with("/api/auth/login") {
        return Response::builder()
            .status(StatusCode::UNAUTHORIZED)
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::WWW_AUTHENTICATE, "Bearer realm=\"qwenpaw\"")
            .header(header::SET_COOKIE, "qwenpaw_csrf=internal; Path=/")
            .header(
                header::SET_COOKIE,
                "qwenpaw_session=upstream-session; Path=/; HttpOnly; SameSite=Lax",
            )
            .body(Body::from(r#"{"detail":"upstream unauthorized"}"#))
            .unwrap();
    }

    let status = if uri.starts_with("/not-found") {
        StatusCode::NOT_FOUND
    } else if uri.starts_with("/upstream-unavailable") {
        StatusCode::SERVICE_UNAVAILABLE
    } else if uri.starts_with("/upstream-bad-gateway") {
        StatusCode::BAD_GATEWAY
    } else {
        StatusCode::ACCEPTED
    };
    let body = if parts.method == Method::HEAD {
        ""
    } else {
        "upstream"
    };
    let builder = Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "text/plain")
        .header(header::CONTENT_LENGTH, "8")
        .header("x-supervisor-token", "upstream-secret")
        .header("x-trim-userid", "2000")
        .header("connection", "x-hop")
        .header("x-hop", "must-not-escape")
        .header(header::SET_COOKIE, "qwenpaw_csrf=upstream; Path=/")
        .header(
            header::SET_COOKIE,
            "qwenpaw_session=app-session; Path=/; HttpOnly; SameSite=Lax",
        );
    builder.body(Body::from(body)).unwrap()
}

fn upstream_sample(body: &'static [u8], content_type: &'static str) -> Response {
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, content_type)
        .header(header::CONTENT_LENGTH, body.len())
        .header(header::ETAG, "\"upstream-sample\"")
        .header(header::ACCEPT_RANGES, "bytes")
        .body(Body::from(body))
        .unwrap()
}

async fn start_web_upstream(
    state: &AppState,
) -> (
    tokio::sync::mpsc::UnboundedReceiver<CapturedWebRequest>,
    tokio::task::JoinHandle<()>,
) {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    state
        .core
        .kernel
        .set_port(listener.local_addr().unwrap().port());
    let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
    let app = Router::new()
        .fallback(capture_web_upstream)
        .with_state(sender);
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (receiver, server)
}

#[tokio::test]
async fn legacy_proxy_password_does_not_replace_native_authentication() {
    let (dir, _, _) = fixture("legacy-native-only");
    // Simulate an upgraded instance before constructing its runtime state.
    fs::write(
        dir.0.join("var/proxy-password-default.v1"),
        serde_json::to_vec(&json!({"salt":vec![0;16],"hash":vec![0;32]})).unwrap(),
    )
    .unwrap();
    let state = dir.state(free_port());
    let (mut captured, upstream) = start_web_upstream(&state).await;
    let (addr, server) = start_tcp_web_proxy(state).await;
    let retired = tcp_web_request(
        addr,
        Method::POST,
        "/_qwenpaw_proxy/login",
        HeaderMap::new(),
        Body::from("password=old"),
    )
    .await;
    assert_eq!(retired.status(), StatusCode::NOT_FOUND);
    assert!(!retired.headers().contains_key(header::SET_COOKIE));
    let mut headers = HeaderMap::new();
    headers.insert(
        header::COOKIE,
        HeaderValue::from_static("qwenpaw-proxy-default=old; __Host-qwenpaw-proxy-default=old"),
    );
    let denied = tcp_web_request(
        addr,
        Method::GET,
        "/api/models/active",
        headers.clone(),
        Body::empty(),
    )
    .await;
    assert_eq!(denied.status(), StatusCode::UNAUTHORIZED);
    let verify = captured.recv().await.unwrap();
    assert_eq!(verify.uri, "/api/auth/verify");
    assert!(!verify.headers.contains_key(header::COOKIE));
    assert!(captured.try_recv().is_err());
    headers.insert(
        header::AUTHORIZATION,
        HeaderValue::from_static("Bearer upstream-token"),
    );
    let accepted = tcp_web_request(
        addr,
        Method::GET,
        "/api/models/active",
        headers,
        Body::empty(),
    )
    .await;
    assert_eq!(accepted.status(), StatusCode::ACCEPTED);
    for path in ["/api/auth/verify", "/api/models/active"] {
        let request = captured.recv().await.unwrap();
        assert_eq!(request.uri, path);
        assert!(!request.headers.contains_key(header::COOKIE));
    }
    server.abort();
    upstream.abort();
}

async fn start_tcp_web_proxy(
    state: AppState,
) -> (std::net::SocketAddr, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            web_tcp_router(state).into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await
        .unwrap();
    });
    (addr, server)
}

async fn tcp_web_request(
    addr: std::net::SocketAddr,
    method: Method,
    path: &str,
    headers: HeaderMap,
    body: Body,
) -> hyper::Response<hyper::body::Incoming> {
    let connector = hyper_util::client::legacy::connect::HttpConnector::new();
    let client = hyper_util::client::legacy::Client::builder(hyper_util::rt::TokioExecutor::new())
        .build(connector);
    let mut request = Request::builder()
        .method(method)
        .uri(format!("http://{addr}{path}"))
        .body(body)
        .unwrap();
    *request.headers_mut() = headers;
    tokio::time::timeout(Duration::from_secs(3), client.request(request))
        .await
        .unwrap()
        .unwrap()
}

fn root_proxy_state(app: AppState) -> GatewayState {
    let connector = hyper_util::client::legacy::connect::HttpConnector::new();
    let web_client =
        hyper_util::client::legacy::Client::builder(hyper_util::rt::TokioExecutor::new())
            .build(connector);
    GatewayState {
        api: api::build_router(app.clone()),
        app,
        www_root: PathBuf::new(),
        test_exe: None,
        supervisor_executables: Vec::new(),
        management_sse_connections: Arc::new(Semaphore::new(MAX_SSE_CONNECTIONS)),
        upstream_sse_connections: Arc::new(Semaphore::new(MAX_SSE_CONNECTIONS)),
        public_access: false,
        web_client,
    }
}

fn root_auth_headers() -> HeaderMap {
    let mut headers = admin_headers();
    headers.insert(
        header::AUTHORIZATION,
        HeaderValue::from_static("Bearer upstream-token"),
    );
    headers.insert(
        header::COOKIE,
        HeaderValue::from_static(
            "qwenpaw_csrf=internal; __Host-qwenpaw_csrf=host; supervisor-token=secret; qwenpaw_session=retained",
        ),
    );
    headers.insert("x-supervisor-token", HeaderValue::from_static("secret"));
    headers.insert("x-csrf-token", HeaderValue::from_static("internal"));
    headers
}

async fn start_config_auth_upstream(
    state: &AppState,
) -> (
    tokio::sync::mpsc::UnboundedReceiver<CapturedWebRequest>,
    tokio::task::JoinHandle<()>,
) {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    state
        .core
        .kernel
        .set_port(listener.local_addr().unwrap().port());
    let auth_disabled = Path::new(&state.var_dir)
        .join("fixture-auth-disabled")
        .exists();
    let auth_uninitialized = Path::new(&state.var_dir)
        .join("fixture-auth-uninitialized")
        .exists();
    let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
    let app = Router::new().fallback(move |request: Request<Body>| {
        let sender = sender.clone();
        async move {
            let (parts, body) = request.into_parts();
            let body = to_bytes(body, 2 * 1024 * 1024).await.unwrap();
            let uri = parts.uri.to_string();
            let cookie = parts
                .headers
                .get(header::COOKIE)
                .and_then(|value| value.to_str().ok())
                .unwrap_or_default()
                .to_owned();
            let has_bearer = parts.headers.get(header::AUTHORIZATION)
                == Some(&HeaderValue::from_static("Bearer upstream-token"));
            sender
                .send(CapturedWebRequest {
                    method: parts.method,
                    uri: uri.clone(),
                    headers: parts.headers,
                    body: body.to_vec(),
                })
                .unwrap();
            if uri == "/api/auth/status" {
                return Json(json!({
                    "enabled": !auth_disabled,
                    "has_users": !auth_uninitialized,
                }))
                .into_response();
            }
            if uri != "/api/auth/verify" {
                return (StatusCode::OK, r#"{"channels":"private configuration"}"#).into_response();
            }
            let has_session = |value: &str| {
                cookie
                    .split(';')
                    .any(|cookie| cookie.trim() == format!("qwenpaw_session={value}"))
            };
            if auth_disabled {
                return Json(json!({"valid": true, "username": ""})).into_response();
            }
            if has_session("slow-both") {
                tokio::time::sleep(Duration::from_millis(1300)).await;
                let (sender, receiver) = tokio::sync::mpsc::channel(1);
                tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_millis(1300)).await;
                    let _ = sender.send(Ok::<_, io::Error>("verified")).await;
                });
                return Response::builder()
                    .status(StatusCode::OK)
                    .body(Body::from_stream(
                        tokio_stream::wrappers::ReceiverStream::new(receiver),
                    ))
                    .unwrap();
            }
            for (session, payload) in [
                ("anonymous-principal", r#"{"valid":true,"username":""}"#),
                ("blank-principal", r#"{"valid":true,"username":"  "}"#),
                (
                    "invalid-principal",
                    r#"{"valid":false,"username":"fixture"}"#,
                ),
                ("no-principal", r#"{"valid":true}"#),
                ("not-json", "not a verification response"),
            ] {
                if has_session(session) {
                    return (StatusCode::OK, payload).into_response();
                }
            }
            if has_session("large-response") {
                return Response::builder()
                    .status(StatusCode::OK)
                    .body(Body::from(vec![b'x'; 32 * 1024]))
                    .unwrap();
            }
            if has_session("broken-response") {
                let (sender, receiver) = tokio::sync::mpsc::channel(1);
                sender
                    .send(Err::<&'static str, _>(io::Error::other("broken body")))
                    .await
                    .unwrap();
                return Response::builder()
                    .status(StatusCode::OK)
                    .body(Body::from_stream(
                        tokio_stream::wrappers::ReceiverStream::new(receiver),
                    ))
                    .unwrap();
            }
            if has_session("valid") || (has_bearer && cookie.is_empty()) {
                return Json(json!({"valid": true, "username": "fixture"})).into_response();
            }
            let status = if has_session("valid-201") {
                StatusCode::CREATED
            } else if has_session("valid-204") {
                StatusCode::NO_CONTENT
            } else if has_session("redirect") {
                StatusCode::FOUND
            } else if has_session("unavailable") {
                StatusCode::SERVICE_UNAVAILABLE
            } else if has_session("overloaded") {
                StatusCode::TOO_MANY_REQUESTS
            } else if has_session("forbidden") {
                StatusCode::FORBIDDEN
            } else if has_session("server-error") {
                StatusCode::INTERNAL_SERVER_ERROR
            } else {
                StatusCode::UNAUTHORIZED
            };
            status.into_response()
        }
    });
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (receiver, server)
}

fn config_cookie(value: &str) -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(
        header::COOKIE,
        HeaderValue::from_str(&format!("qwenpaw_session={value}")).unwrap(),
    );
    headers
}

#[tokio::test]
async fn tcp_config_anonymous_and_forged_sessions_never_reach_config() {
    let (_dir, state, _) = fixture("tcp-config-auth-denied");
    let (mut captured, upstream) = start_config_auth_upstream(&state).await;
    let (addr, server) = start_tcp_web_proxy(state).await;
    let mut forged = root_auth_headers();
    forged.insert(
        header::COOKIE,
        HeaderValue::from_static(
            "qwenpaw_session=forged; ost=fnos; supervisor_token=secret; qwenpaw_csrf=internal",
        ),
    );
    let mut internal_only = HeaderMap::new();
    internal_only.insert(
        header::COOKIE,
        HeaderValue::from_static("ost=fnos; supervisor-token=secret; __Host-qwenpaw_csrf=internal"),
    );
    for (label, headers, expected_cookie, expect_verify, expect_bearer) in [
        ("anonymous", HeaderMap::new(), None, true, false),
        (
            "wrong",
            config_cookie("wrong"),
            Some("qwenpaw_session=wrong"),
            true,
            false,
        ),
        ("forged", forged, Some("qwenpaw_session=forged"), true, true),
        ("internal only", internal_only, None, true, false),
    ] {
        let response = tcp_web_request(
            addr,
            Method::GET,
            "/api/config/channels",
            headers,
            Body::empty(),
        )
        .await;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{label}");
        if !expect_verify {
            assert!(captured.try_recv().is_err(), "{label} reached upstream");
            continue;
        }
        let verify = captured.recv().await.unwrap();
        assert_eq!(verify.uri, "/api/auth/verify", "{label}");
        assert_eq!(verify.method, Method::GET, "{label}");
        assert_eq!(
            verify
                .headers
                .get(header::COOKIE)
                .and_then(|v| v.to_str().ok()),
            expected_cookie,
            "{label}"
        );
        assert_eq!(
            verify.headers.contains_key(header::AUTHORIZATION),
            expect_bearer,
            "{label}"
        );
        assert!(
            !verify.headers.contains_key("x-supervisor-token"),
            "{label}"
        );
        assert!(!verify.headers.contains_key("x-csrf-token"), "{label}");
        assert!(
            !verify
                .headers
                .keys()
                .any(|name| name.as_str().starts_with("x-trim-")),
            "{label}"
        );
        assert!(verify.body.is_empty(), "{label}");
        assert!(captured.try_recv().is_err(), "{label} reached config");
    }
    server.abort();
    upstream.abort();
}

#[tokio::test]
async fn tcp_config_denies_before_reading_or_forwarding_a_pending_body() {
    let (_dir, state, _) = fixture("tcp-config-auth-pending-body");
    let (mut captured, upstream) = start_config_auth_upstream(&state).await;
    let (addr, server) = start_tcp_web_proxy(state).await;
    let (sender, receiver) = tokio::sync::mpsc::channel::<Result<&'static str, io::Error>>(1);
    let response = tokio::time::timeout(
        Duration::from_secs(1),
        tcp_web_request(
            addr,
            Method::POST,
            "/api/config/channels",
            config_cookie("wrong"),
            Body::from_stream(tokio_stream::wrappers::ReceiverStream::new(receiver)),
        ),
    )
    .await
    .expect("authentication must not wait for the original request body");
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    let verify = captured.recv().await.unwrap();
    assert_eq!(verify.uri, "/api/auth/verify");
    assert!(verify.body.is_empty());
    assert!(captured.try_recv().is_err(), "denied body reached config");
    drop(sender);
    server.abort();
    upstream.abort();
}

#[tokio::test]
async fn tcp_console_trailing_slash_only_normalizes_known_page_reads() {
    let (_dir, state, _) = fixture("tcp-page-slash");
    let (mut captured, upstream) = start_web_upstream(&state).await;
    let (addr, server) = start_tcp_web_proxy(state).await;
    for (path, expected) in [
        ("/models/?tab=provider", "/models?tab=provider"),
        ("/app/qwenpaw/web/apps/test/", "/app/qwenpaw/web/apps/test"),
        ("/hub/admin/", "/hub/admin"),
    ] {
        let response =
            tcp_web_request(addr, Method::GET, path, HeaderMap::new(), Body::empty()).await;
        assert_eq!(response.status(), StatusCode::ACCEPTED, "{path}");
        assert_eq!(captured.recv().await.unwrap().uri, expected);
    }
    for (method, path) in [
        (Method::POST, "/models/"),
        (Method::GET, "/api/config/theme/"),
        (Method::GET, "/apps/test/private/"),
        (Method::GET, "/unknown/"),
        (Method::GET, "/online.svg/"),
    ] {
        let response = tcp_web_request(addr, method, path, HeaderMap::new(), Body::empty()).await;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{path}");
        assert_eq!(captured.recv().await.unwrap().uri, "/api/auth/verify");
        assert!(captured.try_recv().is_err());
    }
    server.abort();
    upstream.abort();
}

#[tokio::test]
async fn preview_preserves_head_and_range_even_for_console_like_extensions() {
    let (_dir, state, router) = fixture("preview-range");
    let (mut captured, upstream) = start_web_upstream(&state).await;
    for name in ["report.html", "source.js", "theme.css"] {
        let mut headers = root_auth_headers();
        headers.insert(header::RANGE, HeaderValue::from_static("bytes=0-3"));
        headers.insert(header::IF_RANGE, HeaderValue::from_static("\"fixture\""));
        let response = router
            .clone()
            .oneshot(request(
                "HEAD",
                &format!("/app/qwenpaw/web/api/files/preview/{name}"),
                headers,
                Body::empty(),
                Some(peer()),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::ACCEPTED);
        let actual = captured.recv().await.unwrap();
        assert_eq!(actual.method, Method::HEAD, "{name}");
        assert_eq!(actual.headers[header::RANGE], "bytes=0-3");
        assert_eq!(actual.headers[header::IF_RANGE], "\"fixture\"");
    }
    upstream.abort();
}

#[tokio::test]
async fn preview_forwards_encoded_filename_symbols_without_decoding_the_request() {
    let (_dir, state, router) = fixture("preview-symbols");
    let (mut captured, upstream) = start_web_upstream(&state).await;
    for name in ["%E6%8A%A5%E5%91%8A%20%231.txt", "100%25.txt"] {
        let path = format!("/api/files/preview/{name}");
        let response = router
            .clone()
            .oneshot(request(
                "GET",
                &format!("/app/qwenpaw/web{path}"),
                root_auth_headers(),
                Body::empty(),
                Some(peer()),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::ACCEPTED, "{name}");
        assert_eq!(captured.recv().await.unwrap().uri, path);
    }
    for name in [
        "bad%",
        "oops%ZZ",
        "%252e%252e/file",
        "a%255cb",
        "a%2500b",
        "a//b",
    ] {
        let response = router
            .clone()
            .oneshot(request(
                "GET",
                &format!("/app/qwenpaw/web/api/files/preview/{name}"),
                root_auth_headers(),
                Body::empty(),
                Some(peer()),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{name}");
        assert!(captured.try_recv().is_err());
    }
    upstream.abort();
}

#[tokio::test]
async fn tcp_login_theme_get_is_public_but_config_writes_still_require_a_session() {
    let (_dir, state, _) = fixture("tcp-login-theme");
    let (mut captured, upstream) = start_web_upstream(&state).await;
    let (addr, server) = start_tcp_web_proxy(state).await;
    for path in ["/api/config/theme", "/app/qwenpaw/web/api/config/theme"] {
        let read = tcp_web_request(addr, Method::GET, path, HeaderMap::new(), Body::empty()).await;
        assert_eq!(read.status(), StatusCode::ACCEPTED);
        assert_eq!(captured.recv().await.unwrap().uri, path);
        let write = tcp_web_request(addr, Method::PUT, path, HeaderMap::new(), Body::empty()).await;
        assert_eq!(write.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(captured.recv().await.unwrap().uri, "/api/auth/verify");
        assert!(captured.try_recv().is_err());
    }
    server.abort();
    upstream.abort();
}

#[tokio::test]
async fn tcp_preview_cookie_follows_validated_browser_scheme_not_forwarded_headers() {
    let (_dir, state, _) = fixture("tcp-preview-scheme");
    let (_captured, upstream) = start_web_upstream(&state).await;
    let (addr, server) = start_tcp_web_proxy(state).await;
    for (origin, forwarded, secure) in [
        ("https://nas.example:8443", "http", true),
        ("http://nas.example:8443", "https", false),
    ] {
        let mut headers = root_auth_headers();
        headers.insert(header::HOST, HeaderValue::from_static("nas.example:8443"));
        headers.insert(header::ORIGIN, HeaderValue::from_static(origin));
        headers.insert("x-forwarded-proto", HeaderValue::from_static(forwarded));
        let response = tcp_web_request(
            addr,
            Method::POST,
            "/api/auth/preview-session",
            headers,
            Body::empty(),
        )
        .await;
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
        let cookie = response.headers()[header::SET_COOKIE].to_str().unwrap();
        assert!(cookie.starts_with(
            "qwenpaw_preview=fixture; Path=/api/files/preview/; HttpOnly; SameSite=Strict"
        ));
        assert_eq!(
            cookie
                .split(';')
                .any(|attr| attr.trim().eq_ignore_ascii_case("secure")),
            secure
        );
    }
    server.abort();
    upstream.abort();
}

#[tokio::test]
async fn web_proxy_rejects_same_site_mutation_without_forwarded_host() {
    let (_dir, state, router) = fixture("web-mutation-site");
    let (mut captured, upstream) = start_web_upstream(&state).await;
    for (site, expected) in [
        ("same-origin", StatusCode::ACCEPTED),
        ("same-site", StatusCode::FORBIDDEN),
    ] {
        let mut headers = admin_headers();
        headers.insert(
            header::ORIGIN,
            HeaderValue::from_static("https://nas.example.test"),
        );
        headers.insert(
            header::REFERER,
            HeaderValue::from_static("https://nas.example.test/app/qwenpaw/web/"),
        );
        headers.insert("sec-fetch-site", HeaderValue::from_static(site));
        let response = router
            .clone()
            .oneshot(request(
                "POST",
                "/app/qwenpaw/web/api/fixture",
                headers,
                Body::empty(),
                Some(peer()),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), expected);
        if expected.is_success() {
            assert_eq!(captured.recv().await.unwrap().uri, "/api/fixture");
        }
        assert!(captured.try_recv().is_err());
    }
    upstream.abort();
}

#[tokio::test]
async fn tcp_options_preflight_is_forwarded_without_management_csrf() {
    let (_dir, state, _) = fixture("tcp-options-preflight");
    let (mut captured, upstream) = start_web_upstream(&state).await;
    let (addr, server) = start_tcp_web_proxy(state).await;
    let mut headers = root_auth_headers();
    headers.insert(
        header::ORIGIN,
        HeaderValue::from_static("https://nas.example"),
    );
    headers.insert(
        "access-control-request-method",
        HeaderValue::from_static("POST"),
    );
    headers.insert(
        "access-control-request-headers",
        HeaderValue::from_static("authorization,content-type"),
    );
    let response = tcp_web_request(
        addr,
        Method::OPTIONS,
        "/api/models/active",
        headers,
        Body::empty(),
    )
    .await;
    assert!(response.status().is_success());
    let request = captured.recv().await.unwrap();
    assert_eq!(request.method, Method::OPTIONS);
    assert_eq!(request.uri, "/api/models/active");
    assert_eq!(request.headers[header::ORIGIN], "https://nas.example");
    assert_eq!(request.headers["access-control-request-method"], "POST");
    assert_eq!(
        request.headers["access-control-request-headers"],
        "authorization,content-type"
    );
    server.abort();
    upstream.abort();
}

#[tokio::test]
async fn tcp_model_mutation_methods_reach_upstream_with_original_bodies() {
    let (_dir, state, _) = fixture("tcp-model-mutation-methods");
    let (mut captured, upstream) = start_web_upstream(&state).await;
    let (addr, server) = start_tcp_web_proxy(state).await;
    for (method, path, body) in [
        (
            Method::PUT,
            "/api/models/libwrt/config",
            "{\\\"provider\\\":true}",
        ),
        (Method::PATCH, "/api/models/active", "{\\\"model\\\":true}"),
        (Method::DELETE, "/api/models/libwrt/config", ""),
    ] {
        let response = tcp_web_request(
            addr,
            method.clone(),
            path,
            root_auth_headers(),
            Body::from(body),
        )
        .await;
        assert!(response.status().is_success(), "{method} {path}");
        assert_eq!(captured.recv().await.unwrap().uri, "/api/auth/verify");
        let request = captured.recv().await.unwrap();
        assert_eq!(request.method, method);
        assert_eq!(request.uri, path);
        assert_eq!(request.body, body.as_bytes());
    }
    server.abort();
    upstream.abort();
}

#[tokio::test]
async fn public_tcp_proxy_requires_upstream_auth_for_protected_apis() {
    let (_dir, state, _) = fixture("tcp-public-upstream-auth");
    let (mut captured, upstream) = start_web_upstream(&state).await;
    let manager = WebProxyManager::start(state, 0, true).await.unwrap();
    let (port, public) = manager.state().await;
    assert!(public);
    let addr = ([127, 0, 0, 1], port).into();

    let denied = tcp_web_request(
        addr,
        Method::GET,
        "/api/files/preview/etc/passwd",
        HeaderMap::new(),
        Body::empty(),
    )
    .await;
    assert_eq!(denied.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(captured.recv().await.unwrap().uri, "/api/auth/status");
    assert_eq!(captured.recv().await.unwrap().uri, "/api/auth/verify");
    assert!(
        captured.try_recv().is_err(),
        "unauthenticated preview reached upstream content"
    );

    for (method, path) in [
        (Method::POST, "/crons/jobs"),
        (Method::DELETE, "/crons/jobs/job-1"),
    ] {
        let mut headers = HeaderMap::new();
        headers.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        );
        let denied = tcp_web_request(addr, method, path, headers, Body::from("{}")).await;
        assert_eq!(denied.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(captured.recv().await.unwrap().uri, "/api/auth/status");
        assert_eq!(captured.recv().await.unwrap().uri, "/api/auth/verify");
        assert!(
            captured.try_recv().is_err(),
            "unauthenticated cron mutation reached upstream"
        );
    }

    let mut browser_login = HeaderMap::new();
    browser_login.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    browser_login.insert(
        header::COOKIE,
        HeaderValue::from_static("qwenpaw_session=session"),
    );
    let rejected = tcp_web_request(
        addr,
        Method::POST,
        "/api/auth/login",
        browser_login,
        Body::from("{}"),
    )
    .await;
    assert_eq!(rejected.status(), StatusCode::FORBIDDEN);
    assert!(captured.try_recv().is_err());

    let mut api_login = HeaderMap::new();
    api_login.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    let login = tcp_web_request(
        addr,
        Method::POST,
        "/api/auth/login",
        api_login,
        Body::from("{}"),
    )
    .await;
    assert_eq!(login.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(captured.recv().await.unwrap().uri, "/api/auth/status");
    assert_eq!(captured.recv().await.unwrap().uri, "/api/auth/login");

    let accepted = tcp_web_request(
        addr,
        Method::GET,
        "/api/models/active",
        root_auth_headers(),
        Body::empty(),
    )
    .await;
    assert_eq!(accepted.status(), StatusCode::ACCEPTED);
    assert_eq!(captured.recv().await.unwrap().uri, "/api/auth/status");
    let verify = captured.recv().await.unwrap();
    assert_eq!(verify.uri, "/api/auth/verify");
    assert_eq!(
        verify.headers[header::AUTHORIZATION],
        "Bearer upstream-token"
    );
    assert_eq!(captured.recv().await.unwrap().uri, "/api/models/active");
    drop(manager);
    upstream.abort();
}

#[tokio::test]
async fn same_port_public_switch_survives_an_idle_sse_connection() {
    let (_dir, state, _) = fixture("tcp-public-switch-sse");
    let (_captured, upstream) = start_web_upstream(&state).await;
    let manager = WebProxyManager::start(state, 0, false).await.unwrap();
    let (port, _) = manager.state().await;
    let addr = ([127, 0, 0, 1], port).into();
    let response = tcp_web_request(
        addr,
        Method::GET,
        "/sse-hold",
        root_auth_headers(),
        Body::empty(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);

    let switched = tokio::time::timeout(Duration::from_secs(3), manager.reconfigure(port, true))
        .await
        .expect("same-port switch hung behind an idle SSE connection");
    assert!(switched.is_ok(), "same-port switch failed: {switched:?}");
    assert_eq!(manager.state().await, (port, true));
    let mut probe = tokio::net::TcpStream::connect(addr).await.unwrap();
    let error = tokio::time::timeout(
        Duration::from_millis(100),
        tokio::io::AsyncReadExt::read_to_end(&mut probe, &mut Vec::new()),
    )
    .await;
    assert!(
        error.is_err(),
        "old listener did not accept a new connection"
    );
    drop(response);
    drop(manager);
    upstream.abort();
}

#[tokio::test]
async fn tcp_config_rejects_missing_session_after_upstream_verification() {
    let (_dir, state, _) = fixture("tcp-config-auth-no-session");
    let (mut captured, upstream) = start_web_upstream(&state).await;
    let (addr, server) = start_tcp_web_proxy(state).await;
    let response = tcp_web_request(
        addr,
        Method::GET,
        "/api/config/channels",
        HeaderMap::new(),
        Body::empty(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(captured.recv().await.unwrap().uri, "/api/auth/verify");
    assert!(
        captured.try_recv().is_err(),
        "missing session reached config"
    );
    server.abort();
    upstream.abort();
}

#[tokio::test]
async fn tcp_config_failed_verify_connection_never_reaches_config() {
    use tokio::io::AsyncReadExt;

    let (_dir, state, _) = fixture("tcp-config-auth-connection-failure");
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    state
        .core
        .kernel
        .set_port(listener.local_addr().unwrap().port());
    let (observed, request) = tokio::sync::oneshot::channel();
    let upstream = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut bytes = [0; 4096];
        let len = stream.read(&mut bytes).await.unwrap();
        observed.send(bytes[..len].to_vec()).unwrap();
        drop(stream);
        tokio::time::timeout(Duration::from_millis(250), listener.accept())
            .await
            .is_err()
    });
    let (addr, server) = start_tcp_web_proxy(state).await;
    let response = tcp_web_request(
        addr,
        Method::GET,
        "/api/config/channels",
        config_cookie("valid"),
        Body::empty(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
    let request = request.await.unwrap();
    assert!(request.starts_with(b"GET /api/auth/verify HTTP/1.1\r\n"));
    assert!(
        upstream.await.unwrap(),
        "another request reached the upstream"
    );
    server.abort();
}

#[tokio::test]
async fn tcp_config_valid_session_is_verified_before_forwarding_original_request() {
    let (_dir, state, _) = fixture("tcp-config-auth-valid");
    let (mut captured, upstream) = start_config_auth_upstream(&state).await;
    let (addr, server) = start_tcp_web_proxy(state).await;
    for (method, session, path, body) in [
        (
            Method::GET,
            "valid",
            "/api/config/channels?format=json",
            Vec::new(),
        ),
        (Method::HEAD, "valid", "/api/config/channels", Vec::new()),
        (
            Method::POST,
            "valid",
            "/api/config/channels?update=1",
            vec![b'x'; 128 * 1024],
        ),
    ] {
        let mut headers = root_auth_headers();
        headers.insert(
            header::COOKIE,
            HeaderValue::from_str(&format!("ost=fnos; qwenpaw_session={session}; qwenpaw_csrf=internal; supervisor-token=secret; supervisor_token=secret2")).unwrap(),
        );
        let response = tcp_web_request(
            addr,
            method.clone(),
            path,
            headers,
            Body::from(body.clone()),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK, "{method} {path}");
        let verify = captured.recv().await.unwrap();
        assert_eq!(verify.uri, "/api/auth/verify");
        assert_eq!(verify.method, Method::GET);
        assert_eq!(
            verify.headers[header::COOKIE],
            format!("qwenpaw_session={session}")
        );
        assert_eq!(
            verify.headers[header::AUTHORIZATION],
            "Bearer upstream-token"
        );
        assert!(!verify.headers.contains_key("x-supervisor-token"));
        assert!(!verify.headers.contains_key("x-csrf-token"));
        assert!(!verify
            .headers
            .keys()
            .any(|name| name.as_str().starts_with("x-trim-")));
        assert!(verify.body.is_empty());
        let config = captured.recv().await.unwrap();
        assert_eq!(config.uri, path);
        assert_eq!(config.method, method);
        assert_eq!(
            config.headers[header::COOKIE],
            format!("qwenpaw_session={session}")
        );
        assert_eq!(
            config.headers[header::AUTHORIZATION],
            "Bearer upstream-token"
        );
        assert!(!config.headers.contains_key("x-supervisor-token"));
        assert!(!config.headers.contains_key("x-csrf-token"));
        assert!(!config
            .headers
            .keys()
            .any(|name| name.as_str().starts_with("x-trim-")));
        assert_eq!(config.body, body);
        assert!(captured.try_recv().is_err(), "unexpected repeated request");
    }
    server.abort();
    upstream.abort();
}

#[tokio::test]
async fn tcp_config_bearer_session_is_verified_without_requiring_a_cookie() {
    let (_dir, state, _) = fixture("tcp-config-auth-bearer");
    let (mut captured, upstream) = start_config_auth_upstream(&state).await;
    let (addr, server) = start_tcp_web_proxy(state).await;
    let mut headers = root_auth_headers();
    headers.remove(header::COOKIE);
    let response = tcp_web_request(
        addr,
        Method::GET,
        "/api/config/channels",
        headers,
        Body::empty(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let verify = captured.recv().await.unwrap();
    assert_eq!(verify.uri, "/api/auth/verify");
    assert_eq!(
        verify.headers[header::AUTHORIZATION],
        "Bearer upstream-token"
    );
    assert!(!verify.headers.contains_key(header::COOKIE));
    let config = captured.recv().await.unwrap();
    assert_eq!(config.uri, "/api/config/channels");
    assert_eq!(
        config.headers[header::AUTHORIZATION],
        "Bearer upstream-token"
    );
    server.abort();
    upstream.abort();
}

#[tokio::test]
async fn tcp_auth_disabled_blocks_public_config_before_forwarding() {
    let (_dir, state, _) = fixture("tcp-config-auth-disabled");
    fs::write(
        Path::new(&state.var_dir).join("fixture-auth-disabled"),
        "disabled",
    )
    .unwrap();
    let (mut captured, upstream) = start_config_auth_upstream(&state).await;
    let manager = WebProxyManager::start(state, 0, true).await.unwrap();
    let (port, public) = manager.state().await;
    assert!(public);
    let addr = ([127, 0, 0, 1], port).into();

    let response = tcp_web_request(
        addr,
        Method::GET,
        "/api/config/channels",
        HeaderMap::new(),
        Body::empty(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(captured.recv().await.unwrap().uri, "/api/auth/status");
    assert!(captured.try_recv().is_err());
    drop(manager);
    upstream.abort();
}

#[tokio::test]
async fn tcp_public_auth_gate_distinguishes_unknown_and_rechecks_without_cache() {
    let (_dir, state, _) = fixture("tcp-public-auth-probe-states");
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    state.kernel.set_port(listener.local_addr().unwrap().port());
    let mode = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let forwarded = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let probe_mode = mode.clone();
    let forwarded_count = forwarded.clone();
    let app = Router::new()
        .route(
            "/api/auth/status",
            axum::routing::get(move || {
                let mode = probe_mode.load(std::sync::atomic::Ordering::SeqCst);
                async move {
                    match mode {
                        0 => (StatusCode::OK, "not JSON"),
                        1 => (StatusCode::OK, r#"{"enabled":false,"has_users":true}"#),
                        2 => {
                            tokio::time::sleep(Duration::from_millis(500)).await;
                            (StatusCode::OK, r#"{"enabled":true,"has_users":true}"#)
                        }
                        3 => (StatusCode::OK, r#"{"enabled":true,"has_users":false}"#),
                        _ => (StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
                    }
                }
            }),
        )
        .route(
            "/api/version",
            axum::routing::get(move || {
                forwarded_count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                async { "fixture-version" }
            }),
        );
    let upstream = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let manager = WebProxyManager::start(state.clone(), 0, true)
        .await
        .unwrap();
    let (port, _) = manager.state().await;
    // A successful gate result must never permit the next unknown auth state.
    for (value, expected, retry) in [
        (2, None, false),
        (0, Some("web_proxy_auth_unavailable"), true),
        (1, Some("web_proxy_auth_required"), false),
        (3, Some("web_proxy_auth_required"), false),
        (4, Some("web_proxy_auth_unavailable"), true),
        (2, None, false),
    ] {
        mode.store(value, std::sync::atomic::Ordering::SeqCst);
        let before = forwarded.load(std::sync::atomic::Ordering::SeqCst);
        let response = tcp_web_request(
            ([127, 0, 0, 1], port).into(),
            Method::GET,
            "/api/version",
            HeaderMap::new(),
            Body::empty(),
        )
        .await;
        if let Some(code) = expected {
            assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
            assert!(response.headers()[header::CACHE_CONTROL]
                .to_str()
                .unwrap()
                .contains("no-store"));
            assert_eq!(response.headers().get(header::RETRY_AFTER).is_some(), retry);
            let body = axum::body::to_bytes(Body::new(response.into_body()), 4096)
                .await
                .unwrap();
            let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(body["code"], code);
            assert_eq!(forwarded.load(std::sync::atomic::Ordering::SeqCst), before);
        } else {
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(
                forwarded.load(std::sync::atomic::Ordering::SeqCst),
                before + 1
            );
        }
    }
    drop(manager);
    upstream.abort();
}

#[tokio::test]
async fn tcp_uninitialized_auth_blocks_public_registration_before_forwarding() {
    let (_dir, state, _) = fixture("tcp-public-auth-uninitialized");
    fs::write(
        Path::new(&state.var_dir).join("fixture-auth-uninitialized"),
        "uninitialized",
    )
    .unwrap();
    let (mut captured, upstream) = start_config_auth_upstream(&state).await;
    let manager = WebProxyManager::start(state, 0, true).await.unwrap();
    let (port, _) = manager.state().await;
    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );

    let response = tcp_web_request(
        ([127, 0, 0, 1], port).into(),
        Method::POST,
        "/api/auth/register",
        headers,
        Body::from(r#"{"username":"attacker","password":"attacker-secret"}"#),
    )
    .await;
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(captured.recv().await.unwrap().uri, "/api/auth/status");
    assert!(captured.try_recv().is_err());
    drop(manager);
    upstream.abort();
}

#[tokio::test]
async fn tcp_config_rejects_non_success_and_broken_or_oversized_verify_responses() {
    let (_dir, state, _) = fixture("tcp-config-auth-upstream-errors");
    let (mut captured, upstream) = start_config_auth_upstream(&state).await;
    let (addr, server) = start_tcp_web_proxy(state).await;
    for (session, expected) in [
        ("blank-principal", StatusCode::UNAUTHORIZED),
        ("invalid-principal", StatusCode::UNAUTHORIZED),
        ("no-principal", StatusCode::BAD_GATEWAY),
        ("not-json", StatusCode::BAD_GATEWAY),
        ("valid-201", StatusCode::BAD_GATEWAY),
        ("valid-204", StatusCode::BAD_GATEWAY),
        ("redirect", StatusCode::BAD_GATEWAY),
        ("unavailable", StatusCode::SERVICE_UNAVAILABLE),
        ("overloaded", StatusCode::SERVICE_UNAVAILABLE),
        ("forbidden", StatusCode::FORBIDDEN),
        ("server-error", StatusCode::BAD_GATEWAY),
        ("large-response", StatusCode::BAD_GATEWAY),
        ("broken-response", StatusCode::BAD_GATEWAY),
    ] {
        let response = tcp_web_request(
            addr,
            Method::GET,
            "/api/config/channels",
            config_cookie(session),
            Body::empty(),
        )
        .await;
        assert_eq!(response.status(), expected, "{session}");
        assert_eq!(captured.recv().await.unwrap().uri, "/api/auth/verify");
        assert!(captured.try_recv().is_err(), "{session} reached config");
    }
    server.abort();
    upstream.abort();
}

#[tokio::test]
async fn tcp_config_verifier_recovers_with_the_same_bearer_without_forwarding_failures() {
    let (_dir, state, _) = fixture("verify-recovery");
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    state.kernel.set_port(listener.local_addr().unwrap().port());
    let mode = Arc::new(std::sync::atomic::AtomicU16::new(200));
    let verify_mode = mode.clone();
    let forwarded = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let forwarded_count = forwarded.clone();
    let app = Router::new()
        .route(
            "/api/auth/verify",
            axum::routing::get(move |headers: HeaderMap| {
                let code = verify_mode.load(std::sync::atomic::Ordering::SeqCst);
                async move {
                    assert_eq!(headers[header::AUTHORIZATION], "Bearer retained-token");
                    (
                        StatusCode::from_u16(code).unwrap(),
                        Json(json!({"valid": true, "username": "owner"})),
                    )
                }
            }),
        )
        .route(
            "/api/config/channels",
            axum::routing::get(move |headers: HeaderMap| {
                forwarded_count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                async move {
                    assert_eq!(headers[header::AUTHORIZATION], "Bearer retained-token");
                    "private configuration"
                }
            }),
        );
    let upstream = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let (addr, server) = start_tcp_web_proxy(state).await;
    let mut headers = HeaderMap::new();
    headers.insert(
        header::AUTHORIZATION,
        HeaderValue::from_static("Bearer retained-token"),
    );
    for (code, expected) in [
        (200, 200),
        (503, 503),
        (500, 502),
        (429, 503),
        (302, 502),
        (200, 200),
        (401, 401),
        (403, 403),
    ] {
        mode.store(code, std::sync::atomic::Ordering::SeqCst);
        let before = forwarded.load(std::sync::atomic::Ordering::SeqCst);
        let response = tcp_web_request(
            addr,
            Method::GET,
            "/api/config/channels",
            headers.clone(),
            Body::empty(),
        )
        .await;
        assert_eq!(response.status().as_u16(), expected);
        assert!(!response.headers().contains_key(header::SET_COOKIE));
        assert!(response.headers()[header::CACHE_CONTROL]
            .to_str()
            .unwrap()
            .contains("no-store"));
        assert_eq!(
            forwarded.load(std::sync::atomic::Ordering::SeqCst),
            before + usize::from(expected == 200)
        );
    }
    server.abort();
    upstream.abort();
}

#[tokio::test]
async fn tcp_config_verify_timeout_covers_response_headers_and_body_together() {
    let (_dir, state, _) = fixture("tcp-config-auth-timeout");
    let (mut captured, upstream) = start_config_auth_upstream(&state).await;
    let (addr, server) = start_tcp_web_proxy(state).await;
    let start = tokio::time::Instant::now();
    let response = tcp_web_request(
        addr,
        Method::GET,
        "/api/config/channels",
        config_cookie("slow-both"),
        Body::empty(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::GATEWAY_TIMEOUT);
    assert!(
        start.elapsed() < Duration::from_millis(2500),
        "verify did not enforce one total deadline"
    );
    assert_eq!(captured.recv().await.unwrap().uri, "/api/auth/verify");
    assert!(captured.try_recv().is_err(), "timeout reached config");
    server.abort();
    upstream.abort();
}

#[tokio::test]
async fn tcp_config_encoded_paths_cannot_bypass_verify() {
    let (_dir, state, _) = fixture("tcp-config-encoded");
    let (mut captured, upstream) = start_config_auth_upstream(&state).await;
    let (addr, server) = start_tcp_web_proxy(state).await;
    for path in [
        "/api/%63onfig/channels",
        "/%61pi/config/channels",
        "/api%2Fconfig/channels",
        "/api/config%2Fchannels",
        "/api/%2563onfig/channels",
    ] {
        let response =
            tcp_web_request(addr, Method::GET, path, HeaderMap::new(), Body::empty()).await;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{path}");
        assert_eq!(captured.recv().await.unwrap().uri, "/api/auth/verify");
        assert!(captured.try_recv().is_err(), "{path} reached config");
    }
    let other = tcp_web_request(
        addr,
        Method::GET,
        "/api/configuration",
        HeaderMap::new(),
        Body::empty(),
    )
    .await;
    assert_eq!(other.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(captured.recv().await.unwrap().uri, "/api/auth/verify");
    assert!(captured.try_recv().is_err());
    server.abort();
    upstream.abort();
}

#[tokio::test]
async fn gateway_config_keeps_platform_admin_gate_without_app_auth_preflight() {
    let (dir, state, _) = fixture("gateway-config-platform-auth");
    let (mut captured, upstream) = start_config_auth_upstream(&state).await;
    let path = dir.0.join("gateway-config.sock");
    let BoundGateway { listener, cleanup } = bind(&path).unwrap();
    let listener = tokio::net::UnixListener::from_std(listener).unwrap();
    let router = build_router(state, dir.0.join("www"), std::env::current_exe().ok());
    let (tx, rx) = watch::channel(false);
    let worker = tokio::spawn(serve(listener, cleanup, router, rx));
    let denied = uds_request(path.clone(), "GET /app/qwenpaw/web/api/config/channels HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n".into()).await;
    assert!(denied.starts_with("HTTP/1.1 403"), "{denied}");
    assert!(captured.try_recv().is_err(), "non-admin reached upstream");
    let allowed = uds_request(path.clone(), "GET /app/qwenpaw/web/api/config/channels HTTP/1.1\r\nHost: localhost\r\nX-Trim-Userid: 1000\r\nX-Trim-Username: test-admin\r\nX-Trim-Isadmin: true\r\nCookie: ost=fnos; supervisor-token=secret; qwenpaw_csrf=internal\r\nConnection: close\r\n\r\n".into()).await;
    assert!(allowed.starts_with("HTTP/1.1 200"), "{allowed}");
    assert!(allowed.contains("private configuration"));
    let config = captured.recv().await.unwrap();
    assert_eq!(config.uri, "/api/config/channels");
    assert!(!config.headers.contains_key(header::COOKIE));
    assert!(!config
        .headers
        .keys()
        .any(|name| name.as_str().starts_with("x-trim-")));
    assert!(captured.try_recv().is_err(), "unexpected auth preflight");
    tx.send(true).unwrap();
    worker.await.unwrap();
    upstream.abort();
}

#[tokio::test]
async fn tcp_root_serves_html_at_root_with_guarded_chinese_default() {
    let (_dir, state, _) = fixture("tcp-web-root-html");
    let (mut captured, upstream) = start_web_upstream(&state).await;
    let (addr, server) = start_tcp_web_proxy(state).await;
    let response = tcp_web_request(addr, Method::GET, "/", HeaderMap::new(), Body::empty()).await;
    assert_eq!(response.status(), StatusCode::OK);
    let html = to_bytes(Body::new(response.into_body()), 128 * 1024)
        .await
        .unwrap();
    let html = std::str::from_utf8(&html).unwrap();
    assert!(html.contains(
        "if(localStorage.getItem('language')===null)localStorage.setItem('language','zh')"
    ));
    assert!(html.contains("src=\"/assets/index-BpFaGbCq.js\""));
    assert!(!html.contains("/app/qwenpaw/web/assets/"));
    assert_eq!(captured.recv().await.unwrap().uri, "/");
    server.abort();
    upstream.abort();
}

#[tokio::test]
async fn tcp_root_forwards_assets_without_rewriting() {
    let (_dir, state, _) = fixture("tcp-web-root-assets");
    let (mut captured, upstream) = start_web_upstream(&state).await;
    let (addr, server) = start_tcp_web_proxy(state).await;
    let path = "/assets/index-BpFaGbCq.js";
    let response = tcp_web_request(addr, Method::GET, path, HeaderMap::new(), Body::empty()).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert!(!response.headers().contains_key(header::CONTENT_ENCODING));
    let body = to_bytes(Body::new(response.into_body()), 2 * 1024 * 1024)
        .await
        .unwrap();
    assert_eq!(
        &body[..],
        include_bytes!("testdata/qwenpaw-2.2.2.post1-entry.js")
    );
    let received = captured.recv().await.unwrap();
    assert_eq!(received.uri, path);
    assert!(!received.headers.contains_key(header::ACCEPT_ENCODING));
    server.abort();
    upstream.abort();
}

#[tokio::test]
async fn mounted_console_compresses_rewritten_resources_and_honors_encoding_negotiation() {
    let (dir, state, router) = fixture("mounted-console-compression");
    let (mut captured, upstream) = start_web_upstream(&state).await;
    for path in [
        "/",
        "/assets/index-BpFaGbCq.js",
        "/assets/chat-vendor-DmgPIszx.css",
    ] {
        let mounted = format!("{PREFIX}/web{path}");
        let mut identity_body = Vec::new();
        for accept in ["identity", "gzip", "gzip;q=0, identity;q=1"] {
            let mut headers = admin_headers();
            headers.insert(
                header::ACCEPT_ENCODING,
                HeaderValue::from_str(accept).unwrap(),
            );
            let response = router
                .clone()
                .oneshot(request(
                    "GET",
                    &mounted,
                    headers,
                    Body::empty(),
                    Some(peer()),
                ))
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK, "{path} {accept}");
            assert!(!response.headers().contains_key(header::ETAG));
            assert!(!response.headers().contains_key(header::ACCEPT_RANGES));
            let received = captured.recv().await.unwrap();
            assert_eq!(received.uri, path);
            assert_eq!(received.headers[header::ACCEPT_ENCODING], "identity");
            if accept == "gzip" {
                assert_eq!(
                    response.headers()[header::CONTENT_ENCODING],
                    "gzip",
                    "{path}"
                );
                assert!(response.headers()[header::VARY]
                    .to_str()
                    .unwrap()
                    .to_ascii_lowercase()
                    .contains("accept-encoding"));
                assert!(!response.headers().contains_key(header::CONTENT_LENGTH));
                let bytes = to_bytes(response.into_body(), 8 * 1024 * 1024)
                    .await
                    .unwrap();
                assert!(bytes.len() < identity_body.len(), "{path} did not shrink");
                let gzip_file = dir.0.join("mounted-response.gz");
                fs::write(&gzip_file, bytes).unwrap();
                let decoded = std::process::Command::new("gzip")
                    .args(["-d", "-c"])
                    .arg(gzip_file)
                    .output()
                    .unwrap();
                assert!(decoded.status.success());
                assert_eq!(
                    decoded.stdout, identity_body,
                    "{path} rewrite changed during compression"
                );
            } else {
                assert!(!response.headers().contains_key(header::CONTENT_ENCODING));
                let bytes = to_bytes(response.into_body(), 8 * 1024 * 1024)
                    .await
                    .unwrap();
                assert!(std::str::from_utf8(&bytes)
                    .unwrap()
                    .contains("/app/qwenpaw/web/"));
                if accept == "identity" {
                    identity_body = bytes.to_vec();
                } else {
                    assert_eq!(&bytes[..], identity_body);
                }
            }
        }
        let mut headers = admin_headers();
        headers.insert(header::ACCEPT_ENCODING, HeaderValue::from_static("gzip"));
        let head = router
            .clone()
            .oneshot(request(
                "HEAD",
                &mounted,
                headers,
                Body::empty(),
                Some(peer()),
            ))
            .await
            .unwrap();
        assert_eq!(head.status(), StatusCode::OK);
        assert!(!head.headers().contains_key(header::CONTENT_ENCODING));
        assert_eq!(
            head.headers()[header::CONTENT_LENGTH],
            identity_body.len().to_string()
        );
        assert!(to_bytes(head.into_body(), 4096).await.unwrap().is_empty());
        assert_eq!(captured.recv().await.unwrap().method, Method::GET);
    }
    upstream.abort();
}

#[tokio::test]
async fn mounted_console_sse_with_gzip_accepted_delivers_before_upstream_closes() {
    use http_body_util::BodyExt;

    let (_dir, state, router) = fixture("mounted-console-compression-sse");
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    state
        .core
        .kernel
        .set_port(listener.local_addr().unwrap().port());
    let (sender, receiver) = tokio::sync::mpsc::channel::<Result<&'static str, io::Error>>(1);
    sender.send(Ok("data: first\n\n")).await.unwrap();
    let body = Arc::new(Mutex::new(Some(Body::from_stream(
        tokio_stream::wrappers::ReceiverStream::new(receiver),
    ))));
    let app = Router::new().fallback(move || {
        let body = Arc::clone(&body);
        async move {
            Response::builder()
                .header(header::CONTENT_TYPE, "text/event-stream")
                .body(body.lock().await.take().unwrap())
                .unwrap()
        }
    });
    let upstream = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let mut headers = admin_headers();
    headers.insert(header::ACCEPT_ENCODING, HeaderValue::from_static("gzip"));
    let mut response = router
        .oneshot(request(
            "GET",
            "/app/qwenpaw/web/sse",
            headers,
            Body::empty(),
            Some(peer()),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert!(!response.headers().contains_key(header::CONTENT_ENCODING));
    let first = tokio::time::timeout(Duration::from_secs(3), response.body_mut().frame())
        .await
        .expect("first SSE event was buffered")
        .unwrap()
        .unwrap()
        .into_data()
        .unwrap();
    assert_eq!(&first[..], b"data: first\n\n");
    sender.send(Ok("data: second\n\n")).await.unwrap();
    drop(sender);
    let rest = tokio::time::timeout(Duration::from_secs(3), to_bytes(response.into_body(), 4096))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(&rest[..], b"data: second\n\n");
    upstream.abort();
}

#[tokio::test]
async fn tcp_root_compresses_uncompressed_upstream_javascript_as_gzip() {
    let (dir, state, _) = fixture("tcp-web-root-gzip-js");
    let (mut captured, upstream) = start_web_upstream(&state).await;
    let (addr, server) = start_tcp_web_proxy(state).await;
    let path = "/assets/index-BpFaGbCq.js";
    let mut headers = HeaderMap::new();
    headers.insert(header::ACCEPT_ENCODING, HeaderValue::from_static("gzip"));

    let response = tcp_web_request(addr, Method::GET, path, headers, Body::empty()).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[header::CONTENT_ENCODING], "gzip");
    assert_eq!(
        response.headers()[header::CONTENT_TYPE],
        "text/javascript; charset=utf-8"
    );
    let compressed = to_bytes(Body::new(response.into_body()), 2 * 1024 * 1024)
        .await
        .unwrap();
    let received = captured.recv().await.unwrap();
    assert_eq!(received.uri, path);
    assert_eq!(received.headers[header::ACCEPT_ENCODING], "gzip");

    let gzip_file = dir.0.join("proxy-response.js.gz");
    fs::write(&gzip_file, &compressed).unwrap();
    let decoded = std::process::Command::new("gzip")
        .args(["-d", "-c"])
        .arg(gzip_file)
        .output()
        .expect("gzip executable is required to verify the response");
    assert!(
        decoded.status.success(),
        "gzip decode failed: {}",
        String::from_utf8_lossy(&decoded.stderr)
    );
    assert_eq!(
        decoded.stdout,
        include_bytes!("testdata/qwenpaw-2.2.2.post1-entry.js")
    );
    server.abort();
    upstream.abort();
}

#[tokio::test]
async fn tcp_sse_with_gzip_accepted_stays_uncompressed_and_streaming() {
    use http_body_util::BodyExt;

    let (_dir, state, _) = fixture("tcp-web-gzip-sse");
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    state
        .core
        .kernel
        .set_port(listener.local_addr().unwrap().port());
    let (sender, receiver) = tokio::sync::mpsc::channel::<Result<&'static str, std::io::Error>>(1);
    sender.send(Ok("data: first\n\n")).await.unwrap();
    let body = Arc::new(Mutex::new(Some(Body::from_stream(
        tokio_stream::wrappers::ReceiverStream::new(receiver),
    ))));
    let (observed, mut captured) = tokio::sync::mpsc::unbounded_channel();
    let app = Router::new().fallback(move |request: Request<Body>| {
        let body = Arc::clone(&body);
        let observed = observed.clone();
        async move {
            observed
                .send((request.uri().to_string(), request.headers().clone()))
                .unwrap();
            Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "text/event-stream")
                .body(body.lock().await.take().unwrap())
                .unwrap()
        }
    });
    let upstream = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let (addr, server) = start_tcp_web_proxy(state).await;
    let mut headers = HeaderMap::new();
    headers.insert(header::ACCEPT_ENCODING, HeaderValue::from_static("gzip"));
    let mut response = tcp_web_request(
        addr,
        Method::GET,
        "/api/frontend_plugin/sse",
        headers,
        Body::empty(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()[header::CONTENT_TYPE],
        "text/event-stream"
    );
    assert!(!response.headers().contains_key(header::CONTENT_ENCODING));

    let first = tokio::time::timeout(Duration::from_secs(3), async {
        let mut first = Vec::new();
        while !first.ends_with(b"\n\n") {
            let frame = response
                .body_mut()
                .frame()
                .await
                .expect("SSE stream closed before first event")
                .expect("SSE stream failed");
            if let Ok(data) = frame.into_data() {
                first.extend_from_slice(&data);
            }
        }
        first
    })
    .await
    .expect("first SSE event was buffered");
    assert_eq!(first, b"data: first\n\n");

    sender.send(Ok("data: second\n\n")).await.unwrap();
    drop(sender);
    let rest = tokio::time::timeout(
        Duration::from_secs(3),
        to_bytes(Body::new(response.into_body()), 4096),
    )
    .await
    .expect("remaining SSE event was buffered")
    .unwrap();
    assert_eq!(&rest[..], b"data: second\n\n");
    let (path, upstream_headers) = captured.recv().await.unwrap();
    assert_eq!(path, "/api/frontend_plugin/sse");
    assert_eq!(upstream_headers[header::ACCEPT_ENCODING], "gzip");
    server.abort();
    upstream.abort();
}

#[tokio::test]
async fn tcp_root_forwards_upstream_auth_and_scrubs_gateway_credentials() {
    let (_dir, state, _) = fixture("tcp-web-root-auth");
    let (mut captured, upstream) = start_web_upstream(&state).await;
    let (addr, server) = start_tcp_web_proxy(state).await;
    let path = "/api/auth/login?next=chat";
    let response = tcp_web_request(
        addr,
        Method::POST,
        path,
        root_auth_headers(),
        Body::from("{}"),
    )
    .await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        response.headers()[header::WWW_AUTHENTICATE],
        "Bearer realm=\"qwenpaw\""
    );
    let body = to_bytes(Body::new(response.into_body()), 4096)
        .await
        .unwrap();
    assert_eq!(&body[..], br#"{"detail":"upstream unauthorized"}"#);
    let received = captured.recv().await.unwrap();
    assert_eq!(received.method, Method::POST);
    assert_eq!(received.uri, path);
    assert_eq!(
        received.headers[header::AUTHORIZATION],
        "Bearer upstream-token"
    );
    assert_eq!(received.headers[header::COOKIE], "qwenpaw_session=retained");
    assert_eq!(received.headers["x-forwarded-for"], "127.0.0.1");
    assert!(!received
        .headers
        .keys()
        .any(|name| name.as_str().starts_with("x-trim-")));
    assert!(!received.headers.contains_key("x-supervisor-token"));
    assert!(!received.headers.contains_key("x-csrf-token"));
    server.abort();
    upstream.abort();
}

#[tokio::test]
async fn tcp_root_does_not_mount_supervisor_management_api() {
    let (_dir, state, _) = fixture("tcp-web-no-management");
    let (mut captured, upstream) = start_web_upstream(&state).await;
    let (addr, server) = start_tcp_web_proxy(state).await;
    let response = tcp_web_request(
        addr,
        Method::GET,
        "/api/status",
        root_auth_headers(),
        Body::empty(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::ACCEPTED);
    assert_eq!(
        &to_bytes(Body::new(response.into_body()), 4096)
            .await
            .unwrap()[..],
        b"upstream"
    );
    assert_eq!(captured.recv().await.unwrap().uri, "/api/auth/verify");
    assert_eq!(captured.recv().await.unwrap().uri, "/api/status");
    server.abort();
    upstream.abort();
}

#[tokio::test]
async fn tcp_prefixed_management_path_is_proxied_instead_of_mounted() {
    let (_dir, state, _) = fixture("tcp-web-prefixed-no-management");
    let (mut captured, upstream) = start_web_upstream(&state).await;
    let (addr, server) = start_tcp_web_proxy(state).await;
    let mut headers = root_auth_headers();
    headers.insert(header::ACCEPT_ENCODING, HeaderValue::from_static("gzip"));
    let response = tcp_web_request(
        addr,
        Method::GET,
        "/app/qwenpaw/api/status",
        headers,
        Body::empty(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::ACCEPTED);
    assert!(!response.headers().contains_key(header::CONTENT_ENCODING));
    assert_eq!(
        &to_bytes(Body::new(response.into_body()), 4096)
            .await
            .unwrap()[..],
        b"upstream"
    );
    assert_eq!(captured.recv().await.unwrap().uri, "/api/auth/verify");
    let received = captured.recv().await.unwrap();
    assert_eq!(received.uri, "/app/qwenpaw/api/status");
    assert_eq!(received.headers[header::ACCEPT_ENCODING], "gzip");
    assert!(!received.headers.contains_key("x-supervisor-token"));
    assert!(!received
        .headers
        .keys()
        .any(|name| name.as_str().starts_with("x-trim-")));
    server.abort();
    upstream.abort();
}

#[tokio::test]
async fn mounted_legacy_pawapp_session_cleanup_is_scoped_to_known_kernels() {
    let path = "/app/qwenpaw/web/api/hub/pawapps/sessions";
    let grant = format!("qwenpaw_app_{}", "ab".repeat(32));
    for (version, supported) in [
        ("2.3.0", true),
        ("2.2.2.post1", true),
        ("Version: 2.3.0\n", true),
        ("version: 2.2.2.post1\n", true),
        ("Version: 2.3.1\n", false),
        ("Version:: 2.3.0", false),
        ("2.3.0.post1", false),
        ("2.3.1", false),
        ("unknown", false),
    ] {
        let (_dir, state, router) = fixture("legacy-pawapp-cookie");
        fs::write(
            Path::new(&state.core.var_dir).join("qwenpaw-version"),
            version,
        )
        .unwrap();
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        state
            .core
            .kernel
            .set_port(listener.local_addr().unwrap().port());
        let app = Router::new()
            .route(
                "/api/version",
                axum::routing::get(move || async move { Json(json!({"version": version})) }),
            )
            .fallback(|req: Request<Body>| async move {
                if req.uri().path() == "/api/auth/verify" {
                    return Json(json!({"valid": true, "username": "fixture"})).into_response();
                }
                if req.uri().query() == Some("denied") {
                    StatusCode::UNAUTHORIZED.into_response()
                } else {
                    StatusCode::METHOD_NOT_ALLOWED.into_response()
                }
            });
        let upstream = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        for (method, suffix, with_cookie, expected) in [
            ("DELETE", "", true, if supported { 204 } else { 405 }),
            ("DELETE", "", false, if supported { 204 } else { 405 }),
            ("DELETE", "?denied", true, 401),
            ("DELETE", "/other", true, 405),
            ("POST", "", true, 405),
        ] {
            let mut headers = admin_headers();
            headers.insert("x-forwarded-host", HeaderValue::from_static("nas.test"));
            headers.insert("x-forwarded-proto", HeaderValue::from_static("http"));
            headers.insert("sec-fetch-site", HeaderValue::from_static("same-origin"));
            headers.insert(header::ORIGIN, HeaderValue::from_static("http://nas.test"));
            if with_cookie {
                headers.insert(header::COOKIE, HeaderValue::from_str(&format!("{grant}=first; qwenpaw_session=keep; qwenpaw_app_bad=keep; {grant}=duplicate")).unwrap());
            }
            let response = router
                .clone()
                .oneshot(request(
                    method,
                    &format!("{path}{suffix}"),
                    headers,
                    Body::empty(),
                    Some(peer()),
                ))
                .await
                .unwrap();
            assert_eq!(
                response.status().as_u16(),
                expected,
                "{version} {method} {suffix}"
            );
            let cookies: Vec<_> = response
                .headers()
                .get_all(header::SET_COOKIE)
                .iter()
                .collect();
            if expected == 204 {
                assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
            }
            if expected == 204 && with_cookie {
                assert_eq!(cookies.len(), 1);
                assert_eq!(cookies[0].to_str().unwrap(), format!("{grant}=; Max-Age=0; Path=/app/qwenpaw/web/api/; HttpOnly; SameSite=Strict"));
            } else {
                assert!(cookies.is_empty());
            }
        }
        upstream.abort();
    }
}

#[tokio::test]
async fn mounted_javascript_rewrites_concatenated_api_prefix_and_routes_auth_status() {
    let (_dir, state, router) = fixture("gateway-web-230-concatenated-api");
    let (mut captured, upstream) = start_web_upstream(&state).await;
    let response = router
        .clone()
        .oneshot(request(
            "GET",
            "/app/qwenpaw/web/assets/auth-230-fixture.js",
            admin_headers(),
            Body::empty(),
            Some(peer()),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        &to_bytes(response.into_body(), 4096).await.unwrap()[..],
        br#"const endpoint = "/app/qwenpaw/web/api" + "/auth/status";"#
    );
    assert_eq!(
        captured.recv().await.unwrap().uri,
        "/assets/auth-230-fixture.js"
    );

    let response = router
        .oneshot(request(
            "GET",
            "/app/qwenpaw/web/api/auth/status",
            admin_headers(),
            Body::empty(),
            Some(peer()),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(captured.recv().await.unwrap().uri, "/api/auth/status");
    upstream.abort();
}

#[tokio::test]
async fn tcp_root_javascript_preserves_the_client_accept_encoding_header() {
    let (_dir, state, _) = fixture("tcp-web-root-js-encoding");
    let (mut captured, upstream) = start_web_upstream(&state).await;
    let (addr, server) = start_tcp_web_proxy(state).await;
    let path = "/assets/compressed-fixture.js";
    let mut headers = HeaderMap::new();
    headers.insert(
        header::ACCEPT_ENCODING,
        HeaderValue::from_static("gzip, br"),
    );

    let response = tcp_web_request(addr, Method::GET, path, headers, Body::empty()).await;

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[header::CONTENT_ENCODING], "gzip");
    assert_eq!(
        &to_bytes(Body::new(response.into_body()), 4096)
            .await
            .unwrap()[..],
        COMPRESSED_JS
    );
    let received = tokio::time::timeout(Duration::from_secs(2), captured.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(received.headers[header::ACCEPT_ENCODING], "gzip, br");
    server.abort();
    upstream.abort();
}

#[tokio::test]
async fn mounted_console_preserves_precompressed_upstream_assets() {
    let (_dir, state, router) = fixture("mounted-console-precompressed-asset");
    let marker = Path::new(&state.home_dir)
        .join("venv")
        .join(".qwenpaw-base-path-patch");
    fs::create_dir_all(marker.parent().unwrap()).unwrap();
    fs::write(marker, b"test fixture").unwrap();
    let (mut captured, upstream) = start_web_upstream(&state).await;
    let mut headers = admin_headers();
    headers.insert(
        header::ACCEPT_ENCODING,
        HeaderValue::from_static("gzip, br"),
    );

    let response = router
        .oneshot(request(
            "GET",
            "/app/qwenpaw/web/assets/compressed-fixture.js",
            headers,
            Body::empty(),
            Some(peer()),
        ))
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[header::CONTENT_ENCODING], "gzip");
    assert_eq!(
        response.headers()[header::CONTENT_LENGTH],
        HeaderValue::from_str(&COMPRESSED_JS.len().to_string()).unwrap()
    );
    assert_eq!(
        &to_bytes(response.into_body(), 4096).await.unwrap()[..],
        COMPRESSED_JS
    );
    let received = captured.recv().await.unwrap();
    assert_eq!(received.headers[header::ACCEPT_ENCODING], "gzip, br");
    upstream.abort();
}

#[test]
fn kernel_health_requires_a_successful_version_response_for_the_installed_version() {
    use crate::api::test_support::{install_python, KernelGuard};
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::time::Instant;

    let (dir, state, _) = fixture("kernel-health-version");
    install_python(&dir, &state, "import time\ntime.sleep(120)\n");
    let _kernel = KernelGuard(Arc::clone(&state.kernel));
    state.kernel.spawn().unwrap();

    for (label, response, expected) in [
        (
            "matching",
            "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n{\"version\":\"2.3.0\",\"fnos_core_ready\":true}",
            true,
        ),
        (
            "wrong version",
            "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n{\"version\":\"2.3.1\"}",
            false,
        ),
        (
            "unrelated listener",
            "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n{\"enabled\":true}",
            false,
        ),
        (
            "error status",
            "HTTP/1.1 503 Service Unavailable\r\nConnection: close\r\n\r\n{\"version\":\"2.3.0\"}",
            false,
        ),
        ("not HTTP", "unrelated service", false),
    ] {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        state.kernel.set_port(listener.local_addr().unwrap().port());
        let server = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(error)
                        if error.kind() == io::ErrorKind::WouldBlock
                            && Instant::now() < deadline =>
                    {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Err(error) => panic!("health probe did not connect: {error}"),
                }
            };
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut request = [0; 4096];
            let length = stream.read(&mut request).unwrap();
            stream.write_all(response.as_bytes()).unwrap();
            String::from_utf8_lossy(&request[..length]).into_owned()
        });
        let healthy = if expected {
            state.kernel.wait_healthy(Duration::from_secs(2)).is_ok()
        } else {
            crate::install::wait_for_version_cancellable(state.kernel.port(), "2.3.0", 1, &|| false)
        };
        let request = server.join().unwrap();
        assert!(
            request.starts_with("GET /api/version HTTP/1.1\r\n"),
            "{label}: {request:?}"
        );
        assert_eq!(healthy, expected, "{label}");
    }
}

#[test]
fn kernel_health_rejects_a_version_response_after_its_deadline() {
    use crate::api::test_support::{install_python, KernelGuard};
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::time::Instant;

    let (dir, state, _) = fixture("kernel-health-deadline");
    install_python(&dir, &state, "import time\ntime.sleep(120)\n");
    let _kernel = KernelGuard(Arc::clone(&state.kernel));
    state.kernel.spawn().unwrap();
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    state.kernel.set_port(listener.local_addr().unwrap().port());
    listener.set_nonblocking(true).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let wrong_responses = Arc::new(AtomicUsize::new(0));
    let server_stop = Arc::clone(&stop);
    let observed_wrong = Arc::clone(&wrong_responses);
    let started = Instant::now();
    let server = std::thread::spawn(move || {
        while !server_stop.load(Ordering::Acquire) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_read_timeout(Some(Duration::from_millis(300)));
                    let mut request = [0; 1024];
                    if stream.read(&mut request).is_err() {
                        continue;
                    }
                    let version = if started.elapsed() < Duration::from_secs(3) {
                        observed_wrong.fetch_add(1, Ordering::AcqRel);
                        "9.9.9"
                    } else {
                        "2.3.0"
                    };
                    let _ = write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n{{\"version\":\"{version}\"}}"
                    );
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10))
                }
                Err(error) => panic!("health listener: {error}"),
            }
        }
    });
    let healthy = state.kernel.wait_healthy(Duration::from_secs(2));
    stop.store(true, Ordering::Release);
    server.join().unwrap();
    assert!(
        wrong_responses.load(Ordering::Acquire) > 0,
        "unrelated listener was not probed"
    );
    assert!(
        healthy.is_err(),
        "a matching version after the deadline must not report healthy"
    );
}

#[test]
fn kernel_health_rejects_a_probe_that_finishes_after_the_deadline() {
    use crate::api::test_support::{install_python, KernelGuard, TestServer};
    use std::net::TcpListener;
    use std::time::Instant;

    let (dir, state, _) = fixture("kernel-health-probe-after-deadline");
    install_python(&dir, &state, "import time\ntime.sleep(120)\n");
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    state.kernel.set_port(listener.local_addr().unwrap().port());
    let _server = TestServer::from_listener(listener);
    let _kernel = KernelGuard(Arc::clone(&state.kernel));
    state.kernel.spawn().unwrap();
    let started = Instant::now();
    let healthy = state.kernel.wait_healthy(Duration::from_millis(250));
    assert!(
        healthy.is_err(),
        "a version probe after the deadline returned healthy after {:?}",
        started.elapsed()
    );
}

#[test]
fn kernel_health_rejects_success_after_slow_metadata_exceeds_timeout() {
    use crate::api::test_support::{install_python, KernelGuard, TestServer};
    use std::net::TcpListener;
    use std::time::Instant;

    let (dir, state, _) = fixture("kernel-health-slow-metadata");
    let python = install_python(&dir, &state, "");
    fs::write(
        python,
        "#!/usr/bin/python3\nimport sys, time\nif '-c' in sys.argv:\n    time.sleep(3)\n    print('2.3.0')\n    sys.exit(0)\ntime.sleep(120)\n",
    )
    .unwrap();
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    state.kernel.set_port(listener.local_addr().unwrap().port());
    let _server = TestServer::from_listener(listener);
    let _kernel = KernelGuard(Arc::clone(&state.kernel));
    state.kernel.spawn().unwrap();
    let started = Instant::now();
    let healthy = state.kernel.wait_healthy(Duration::from_secs(2));
    assert!(
        healthy.is_err(),
        "metadata exceeded the timeout but health succeeded after {:?}",
        started.elapsed()
    );
}

#[test]
fn kernel_health_does_not_wait_for_metadata_long_after_the_deadline() {
    use crate::api::test_support::{install_python, KernelGuard};
    use std::time::Instant;

    let (dir, state, _) = fixture("kernel-health-metadata-deadline");
    let python = install_python(&dir, &state, "");
    fs::write(
        python,
        "#!/usr/bin/python3\nimport sys, time\nif '-c' in sys.argv:\n    time.sleep(4)\n    print('2.3.0')\n    sys.exit(0)\ntime.sleep(120)\n",
    )
    .unwrap();
    let _kernel = KernelGuard(Arc::clone(&state.kernel));
    state.kernel.spawn().unwrap();
    let started = Instant::now();
    let healthy = state.kernel.wait_healthy(Duration::from_millis(250));
    let elapsed = started.elapsed();
    assert!(healthy.is_err(), "slow metadata must not report healthy");
    assert!(
        elapsed < Duration::from_secs(2),
        "250ms health deadline took {elapsed:?} while reading metadata"
    );
}

#[test]
fn kernel_health_accepts_service_ready_within_the_supplied_timeout() {
    use crate::api::test_support::{install_python, KernelGuard};
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Instant;

    let (dir, state, _) = fixture("kernel-health-ready-before-timeout");
    install_python(&dir, &state, "import time\ntime.sleep(120)\n");
    let _kernel = KernelGuard(Arc::clone(&state.kernel));
    state.kernel.spawn().unwrap();
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    state.kernel.set_port(listener.local_addr().unwrap().port());
    listener.set_nonblocking(true).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let server_stop = Arc::clone(&stop);
    let started = Instant::now();
    let ready_after = Duration::from_secs(7);
    let server = std::thread::spawn(move || {
        while !server_stop.load(Ordering::Acquire) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_read_timeout(Some(Duration::from_millis(300)));
                    let mut request = [0; 1024];
                    if stream.read(&mut request).is_err() {
                        continue;
                    }
                    let response = if started.elapsed() < ready_after {
                        "HTTP/1.1 503 Service Unavailable\r\nConnection: close\r\n\r\n{}"
                    } else {
                        "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n{\"version\":\"2.3.0\",\"fnos_core_ready\":true}"
                    };
                    let _ = stream.write_all(response.as_bytes());
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10))
                }
                Err(error) => panic!("health listener: {error}"),
            }
        }
    });
    let healthy = state.kernel.wait_healthy(Duration::from_secs(10));
    let health_elapsed = started.elapsed();
    std::thread::sleep(ready_after.saturating_sub(started.elapsed()));
    let eventually_ready =
        crate::install::wait_for_version_cancellable(state.kernel.port(), "2.3.0", 1, &|| false);
    stop.store(true, Ordering::Release);
    server.join().unwrap();
    assert!(eventually_ready, "the fixture never became healthy");
    assert!(
        healthy.is_ok(),
        "health returned after {health_elapsed:?}, before the service became ready within the 10 second timeout"
    );
}

#[test]
fn kernel_health_stops_waiting_when_kernel_process_exits_early() {
    use crate::api::test_support::{install_python, KernelGuard};
    use std::time::Instant;

    let (dir, state, _) = fixture("kernel-health-early-exit");
    install_python(&dir, &state, "import time\ntime.sleep(0.4)\n");
    let _kernel = KernelGuard(Arc::clone(&state.kernel));
    state.kernel.spawn().unwrap();
    let started = Instant::now();
    let error = state
        .kernel
        .wait_healthy(Duration::from_secs(15))
        .expect_err("exited kernel must not report healthy");
    let elapsed = started.elapsed();
    assert!(error.contains("退出"), "{error}");
    assert!(
        elapsed < Duration::from_secs(5),
        "kernel exit must stop health wait quickly, took {elapsed:?}: {error}"
    );
}

#[tokio::test]
async fn installed_status_remains_true_when_python_metadata_times_out() {
    use std::os::unix::fs::PermissionsExt;

    let (dir, state, router) = fixture("installed-metadata-timeout");
    let bin = dir.0.join("home/venv/bin");
    fs::create_dir_all(&bin).unwrap();
    let python = bin.join("python3");
    fs::write(&python, "#!/bin/sh\nexec sleep 60\n").unwrap();
    fs::set_permissions(&python, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(state.kernel.installed());
    let started = std::time::Instant::now();
    let response = tokio::time::timeout(
        Duration::from_secs(1),
        router.oneshot(request(
            "GET",
            "/app/qwenpaw/api/status",
            admin_headers(),
            Body::empty(),
            Some(peer()),
        )),
    )
    .await
    .expect("metadata timeout must leave status responsive")
    .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let payload: Value =
        serde_json::from_slice(&to_bytes(response.into_body(), 4096).await.unwrap()).unwrap();
    assert_eq!(payload["installed"], true);
    assert_eq!(payload["version"], "");
    eprintln!(
        "cold Gateway /status with stalled metadata: {:?}",
        started.elapsed()
    );
    // The authoritative probe still times out; do not leave its child running after the fixture.
    assert!(
        tokio::task::spawn_blocking(move || state.kernel.kernel_version())
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn install_log_requires_matching_seq_and_instance() {
    let (_dir, state, router) = fixture("install-log-identity");
    let log = Path::new(&state.core.var_dir).join("qwenpaw-upgrade.log.pip");
    fs::write(log, "private task log\n").unwrap();
    let status = router
        .clone()
        .oneshot(request(
            "GET",
            "/app/qwenpaw/api/kernel/install-status",
            admin_headers(),
            Body::empty(),
            Some(peer()),
        ))
        .await
        .unwrap();
    assert_eq!(status.status(), StatusCode::OK);
    let status: Value =
        serde_json::from_slice(&to_bytes(status.into_body(), 4096).await.unwrap()).unwrap();
    let seq = status["seq"].as_u64().unwrap();
    let instance = status["instance"].as_str().unwrap();
    assert!(!instance.is_empty());

    for query in [
        "tail=40".to_string(),
        format!("tail=40&seq={seq}"),
        format!("tail=40&instance={instance}"),
        format!("tail=40&seq={}&instance={instance}", seq + 1),
        format!("tail=40&seq={seq}&instance=wrong-instance"),
    ] {
        let response = router
            .clone()
            .oneshot(request(
                "GET",
                &format!("/app/qwenpaw/api/kernel/install-log?{query}"),
                admin_headers(),
                Body::empty(),
                Some(peer()),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "{query}");
        let body = to_bytes(response.into_body(), 4096).await.unwrap();
        assert!(
            !String::from_utf8_lossy(&body).contains("private task log"),
            "{query}"
        );
    }
    let response = router
        .oneshot(request(
            "GET",
            &format!("/app/qwenpaw/api/kernel/install-log?tail=40&seq={seq}&instance={instance}"),
            admin_headers(),
            Body::empty(),
            Some(peer()),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let payload: Value =
        serde_json::from_slice(&to_bytes(response.into_body(), 4096).await.unwrap()).unwrap();
    assert_eq!(payload["logs"], serde_json::json!(["private task log"]));
}

#[tokio::test]
async fn gateway_proxy_port_api_requires_admin_and_csrf_and_switches_the_listener() {
    let (dir, mut state, _) = fixture("gateway-web-proxy-port-api");
    let (mut captured, upstream) = start_web_upstream(&state).await;
    let manager = crate::gateway::WebProxyManager::start(state.clone(), 0, false)
        .await
        .unwrap();
    let (initial_port, _) = manager.state().await;
    state.web_proxy = Some(Arc::new(manager.clone()));
    let router = build_router(state.clone(), dir.0.join("www"), None);
    let path = "/app/qwenpaw/api/web-proxy/port";

    let response = router
        .clone()
        .oneshot(request(
            "GET",
            path,
            HeaderMap::new(),
            Body::empty(),
            Some(peer()),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let response = router
        .clone()
        .oneshot(request(
            "POST",
            path,
            admin_headers(),
            r#"{"port":0}"#,
            Some(peer()),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert_eq!(manager.state().await, (initial_port, false));

    let response = router
        .clone()
        .oneshot(request(
            "GET",
            path,
            admin_headers(),
            Body::empty(),
            Some(peer()),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let payload: Value =
        serde_json::from_slice(&to_bytes(response.into_body(), 4096).await.unwrap()).unwrap();
    assert_eq!(payload["port"], initial_port);
    assert_eq!(payload["public"], false);

    let (mut headers, token) = csrf_headers(&state, false);
    headers.insert("x-csrf-token", HeaderValue::from_str(&token).unwrap());
    let response = router
        .oneshot(request(
            "POST",
            path,
            headers,
            r#"{"port":0,"public":true}"#,
            Some(peer()),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let payload: Value =
        serde_json::from_slice(&to_bytes(response.into_body(), 4096).await.unwrap()).unwrap();
    let new_port = payload["port"].as_u64().unwrap() as u16;
    assert_ne!(new_port, initial_port);
    assert_eq!(manager.state().await, (new_port, true));
    assert_eq!(
        fs::read_to_string(Path::new(&state.core.var_dir).join("web_proxy_port")).unwrap(),
        format!("{new_port}\n")
    );
    assert_eq!(
        fs::read_to_string(Path::new(&state.core.var_dir).join("web_proxy_public")).unwrap(),
        "1\n"
    );

    let addr = ([127, 0, 0, 1], new_port).into();
    let response = tcp_web_request(
        addr,
        Method::GET,
        "/api/status",
        root_auth_headers(),
        Body::empty(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::ACCEPTED);
    assert_eq!(captured.recv().await.unwrap().uri, "/api/auth/status");
    assert_eq!(captured.recv().await.unwrap().uri, "/api/auth/status");
    assert_eq!(captured.recv().await.unwrap().uri, "/api/auth/verify");
    assert_eq!(captured.recv().await.unwrap().uri, "/api/status");
    upstream.abort();
}

#[test]
fn shutdown_timeout_stops_kernel_even_while_an_operation_is_unsettled() {
    use crate::procfs::{identity_status, process_identity, IdentityStatus, ProcessIdentity};
    use std::io::Read;
    use std::net::{TcpListener, TcpStream};
    use std::os::unix::ffi::OsStrExt;
    use std::process::{Child, Command, Stdio};
    use std::time::Instant;

    if std::env::var_os("QWENPAW_TEST_SHUTDOWN_TIMEOUT_CHILD").is_some() {
        crate::serve();
        return;
    }

    struct SupervisorGuard {
        child: Child,
        identity: ProcessIdentity,
        script: PathBuf,
        root: PathBuf,
    }
    impl SupervisorGuard {
        fn is_script(&self, identity: ProcessIdentity) -> bool {
            identity.pgrp == identity.pid
                && matches!(identity_status(identity), IdentityStatus::Alive)
                && fs::read(format!("/proc/{}/cmdline", identity.pid)).is_ok_and(|cmd| {
                    cmd.split(|byte| *byte == 0)
                        .any(|arg| arg == self.script.as_os_str().as_bytes())
                })
                && matches!(identity_status(identity), IdentityStatus::Alive)
        }
        fn marker(&self, name: &str) -> Option<ProcessIdentity> {
            let contents = fs::read_to_string(self.root.join(name)).ok()?;
            let (pid, starttime) = contents.trim().split_once(' ')?;
            let identity = process_identity(pid.parse().ok()?).ok()??;
            (identity.starttime == starttime.parse::<u64>().ok()? && self.is_script(identity))
                .then_some(identity)
        }
    }
    impl Drop for SupervisorGuard {
        fn drop(&mut self) {
            let mut candidates = Vec::new();
            if let Ok(descendants) = crate::procfs::descendants_of_checked(self.identity) {
                candidates.extend(descendants);
            }
            if let Some(identity) = self.marker("kernel-process") {
                candidates.push(identity);
            }
            for identity in candidates {
                if self.is_script(identity) {
                    unsafe { libc::kill(identity.pid, libc::SIGKILL) };
                }
            }
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
    let dir = TestDir::new("shutdown-timeout-stop-kernel");
    let var = dir.0.join("var");
    let home = dir.0.join("home");
    let etc = dir.0.join("etc");
    let share = dir.0.join("share");
    let target = dir.0.join("target");
    for path in [&var, &home, &etc, &share, &target] {
        fs::create_dir_all(path).unwrap();
    }
    let secret = share.join(".qwenpaw.secret");
    fs::create_dir_all(&secret).unwrap();
    fs::write(secret.join("auth.json"), "test-auth\n").unwrap();
    let bin = home.join("venv/bin");
    fs::create_dir_all(&bin).unwrap();
    let script = bin.join("python3");
    let root = serde_json::to_string(&dir.0.to_string_lossy()).unwrap();
    fs::write(
        &script,
        format!("#!/usr/bin/python3\nimport os, pathlib, sys, time\nroot = pathlib.Path({root})\nif '-c' in sys.argv:\n    print('2.3.0')\nelse:\n    start = open('/proc/self/stat').read().rsplit(')', 1)[1].split()[19]\n    (root / 'kernel-process').write_text(f'{{os.getpid()}} {{start}}')\n    time.sleep(120)\n"),
    ).unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    let token = "shutdown-test-token-at-least-32-characters";
    fs::write(var.join("supervisor-token"), token).unwrap();
    fs::set_permissions(
        var.join("supervisor-token"),
        fs::Permissions::from_mode(0o600),
    )
    .unwrap();

    let kernel_reservation = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let kernel_port = kernel_reservation.local_addr().unwrap().port();
    let supervisor_reservation = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let supervisor_port = supervisor_reservation.local_addr().unwrap().port();
    let binary = std::env::current_exe().unwrap();
    drop(supervisor_reservation);
    chown_fixture_to_package(&dir.0);
    fs::write(
        Path::new(&var).join("service_port"),
        format!("{kernel_port}\n"),
    )
    .unwrap();
    let mut child_command = if unsafe { libc::geteuid() } == 0 {
        let mut command = Command::new("setpriv");
        command.args([
            "--reuid",
            "1000",
            "--regid",
            "1000",
            "--clear-groups",
            &binary.to_string_lossy(),
        ]);
        command
    } else {
        Command::new(&binary)
    };
    let child = child_command
        .args([
            "--exact",
            "gateway::tests::shutdown_timeout_stops_kernel_even_while_an_operation_is_unsettled",
            "--nocapture",
        ])
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("TRIM_PKGVAR", &var)
        .env("TRIM_PKGHOME", &home)
        .env("TRIM_PKGETC", &etc)
        .env("TRIM_DATA_SHARE_PATHS", &share)
        .env("TRIM_APPDEST", &target)
        .env("SUPERVISOR_PORT", supervisor_port.to_string())
        .env("SUPERVISOR_AUTOSTART", "0")
        .env("QWENPAW_WEB_PROXY_PORT", "off")
        .env("QWENPAW_TEST_SHUTDOWN_TIMEOUT_CHILD", "1")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let identity = process_identity(child.id() as i32).unwrap().unwrap();
    let mut supervisor = SupervisorGuard {
        child,
        identity,
        script,
        root: dir.0.clone(),
    };
    let mut sentinel =
        crate::api::test_support::ChildGuard(Command::new("sleep").arg("120").spawn().unwrap());
    let address = ("127.0.0.1", supervisor_port);
    let deadline = Instant::now() + Duration::from_secs(10);
    while TcpStream::connect(address).is_err() {
        assert!(
            supervisor.child.try_wait().unwrap().is_none(),
            "supervisor exited before readiness"
        );
        assert!(
            Instant::now() < deadline,
            "supervisor listener did not become ready"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    let mut start = TcpStream::connect(address).unwrap();
    start
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    write!(start, "POST /start HTTP/1.1\r\nHost: localhost\r\nX-Supervisor-Token: {token}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
    let mut response = String::new();
    start.read_to_string(&mut response).unwrap();
    assert!(
        response.starts_with("HTTP/1.1 200"),
        "start failed: {response}"
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    let kernel = loop {
        if let Some(kernel) = supervisor.marker("kernel-process") {
            break kernel;
        }
        assert!(
            supervisor.child.try_wait().unwrap().is_none(),
            "supervisor exited during start"
        );
        assert!(Instant::now() < deadline, "start did not launch kernel");
        std::thread::sleep(Duration::from_millis(20));
    };
    // A partial request no longer owns the operation gate. Block an actual
    // settings snapshot on isolated fixture I/O to exercise unsettled shutdown.
    let ui = target.join("ui/config");
    fs::create_dir_all(ui.parent().unwrap()).unwrap();
    if ui.exists() {
        fs::remove_file(&ui).unwrap();
    }
    let fifo = std::ffi::CString::new(ui.as_os_str().as_encoded_bytes()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
    chown_fixture_to_package(&dir.0);
    let operation_pending = |operation: &TcpStream| {
        let mut response = [0; 1024];
        match operation.peek(&mut response) {
            Ok(size) => {
                let response = String::from_utf8_lossy(&response[..size]);
                assert!(
                    response.starts_with("HTTP/1.1 409"),
                    "settings failed: {response}"
                );
                false
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => true,
            Err(error) => panic!("settings connection failed: {error}"),
        }
    };
    let deadline = Instant::now() + Duration::from_secs(10);
    let operation = loop {
        assert!(Instant::now() < deadline, "operation did not hold lock");
        let mut operation = TcpStream::connect(address).unwrap();
        let body = r#"{"log_level":"debug"}"#;
        write!(operation, "POST /settings HTTP/1.1\r\nHost: localhost\r\nX-Supervisor-Token: {token}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        operation.set_nonblocking(true).unwrap();
        std::thread::sleep(Duration::from_millis(100));
        if !operation_pending(&operation) {
            continue;
        }
        let mut conflict = TcpStream::connect(address).unwrap();
        conflict
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        write!(conflict, "POST /start HTTP/1.1\r\nHost: localhost\r\nX-Supervisor-Token: {token}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
        let mut response = String::new();
        conflict.read_to_string(&mut response).unwrap();
        if response.starts_with("HTTP/1.1 409") && operation_pending(&operation) {
            assert!(
                response.contains("另一个运维操作正在进行中"),
                "conflict was not caused by the operation lock: {response}"
            );
            break operation;
        }
        assert!(
            response.starts_with("HTTP/1.1 200") || response.starts_with("HTTP/1.1 409"),
            "unexpected response: {response}"
        );
    };
    assert!(matches!(identity_status(kernel), IdentityStatus::Alive));
    assert!(matches!(
        identity_status(supervisor.identity),
        IdentityStatus::Alive
    ));
    assert_eq!(
        unsafe { libc::kill(supervisor.identity.pid, libc::SIGTERM) },
        0
    );
    let deadline = Instant::now() + Duration::from_secs(25);
    let status = loop {
        if let Some(status) = supervisor.child.try_wait().unwrap() {
            break status;
        }
        assert!(
            Instant::now() < deadline,
            "supervisor did not exit after shutdown timeout"
        );
        std::thread::sleep(Duration::from_millis(50));
    };
    assert!(!status.success(), "unsettled shutdown must fail closed");
    assert!(
        matches!(identity_status(kernel), IdentityStatus::Gone),
        "kernel survived unsettled shutdown"
    );
    assert!(
        sentinel.0.try_wait().unwrap().is_none(),
        "unrelated sentinel was stopped"
    );
    let log = fs::read_to_string(var.join("supervisor.log")).unwrap();
    assert!(
        log.contains("shutdown timeout"),
        "timeout path not reached: {log}"
    );
    let generation: Value =
        serde_json::from_slice(&fs::read(var.join("shutdown-generation.json")).unwrap()).unwrap();
    assert_eq!(generation["state"], "running");
    assert_eq!(generation["pid"], supervisor.identity.pid);
    assert_eq!(generation["starttime"], supervisor.identity.starttime);
    drop(operation);
}

#[test]
fn gateway_api_exposes_web_proxy_port_after_supervisor_startup() {
    if std::env::var_os("QWENPAW_TEST_WEB_PROXY_STARTUP_CHILD").is_some() {
        crate::serve();
        return;
    }

    for (persisted, override_public, expected_public) in [
        (None, None, false),
        (Some("1\n"), None, true),
        (Some("0\n"), None, false),
        (Some("1\n"), Some("0"), false),
        (Some("0\n"), Some("1"), true),
    ] {
        assert_web_proxy_startup(persisted, override_public, expected_public);
    }
}

fn assert_web_proxy_startup(
    persisted: Option<&str>,
    override_public: Option<&str>,
    expected_public: bool,
) {
    use std::io::Read;
    use std::net::{TcpListener, TcpStream};
    use std::process::{Command, Stdio};
    use std::time::Instant;

    let dir = TestDir::new("gateway-web-proxy-startup");
    let var = dir.0.join("var");
    let home = dir.0.join("home");
    let etc = dir.0.join("etc");
    let share = dir.0.join("share");
    let target = dir.0.join("target");
    let gateway = dir.0.join("gateway.sock");
    for path in [&var, &home, &etc, &share, &target] {
        fs::create_dir_all(path).unwrap();
    }
    if let Some(value) = persisted {
        fs::write(var.join("web_proxy_public"), value).unwrap();
    }
    let kernel_reservation = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let kernel_port = kernel_reservation.local_addr().unwrap().port();
    let supervisor_reservation = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let supervisor_port = supervisor_reservation.local_addr().unwrap().port();
    let binary = std::env::current_exe().unwrap();
    chown_fixture_to_package(&dir.0);
    fs::write(var.join("service_port"), format!("{kernel_port}\n")).unwrap();
    let mut command = if unsafe { libc::geteuid() } == 0 {
        let mut command = Command::new("setpriv");
        command.args([
            "--reuid",
            "1000",
            "--regid",
            "1000",
            "--clear-groups",
            &binary.to_string_lossy(),
        ]);
        command
    } else {
        Command::new(&binary)
    };
    command
        .args([
            "--exact",
            "gateway::tests::gateway_api_exposes_web_proxy_port_after_supervisor_startup",
            "--nocapture",
        ])
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("TRIM_PKGVAR", &var)
        .env("TRIM_PKGHOME", &home)
        .env("TRIM_PKGETC", &etc)
        .env("TRIM_DATA_SHARE_PATHS", &share)
        .env("TRIM_APPDEST", &target)
        .env("SUPERVISOR_PORT", supervisor_port.to_string())
        .env("SUPERVISOR_AUTOSTART", "0")
        .env("QWENPAW_GATEWAY_SOCKET", &gateway)
        .env("QWENPAW_WEB_PROXY_PORT", "0")
        .env("QWENPAW_TEST_WEB_PROXY_STARTUP_CHILD", "1")
        .env("QWENPAW_ENABLE_CRASH_POINT", "1")
        .env("QWENPAW_TEST_GATEWAY_PEER_EXE", &binary)
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Some(value) = override_public {
        command.env("QWENPAW_WEB_PROXY_PUBLIC", value);
    }
    drop(supervisor_reservation);
    let mut child = crate::api::test_support::ChildGuard(command.spawn().unwrap());
    let get = |path: &str| -> io::Result<String> {
        let mut stream = UnixStream::connect(&gateway)?;
        stream.set_read_timeout(Some(Duration::from_millis(500)))?;
        write!(
            stream,
            "GET {path} HTTP/1.1\r\nHost: localhost\r\nX-Trim-Userid: 1000\r\nX-Trim-Username: test-admin\r\nX-Trim-Isadmin: true\r\nConnection: close\r\n\r\n"
        )?;
        let mut response = String::new();
        stream.read_to_string(&mut response)?;
        Ok(response)
    };
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if var.join("web_proxy_port").exists()
            && get("/app/qwenpaw/api/status")
                .is_ok_and(|response| response.starts_with("HTTP/1.1 200"))
        {
            break;
        }
        let log = || fs::read_to_string(var.join("supervisor.log")).unwrap_or_default();
        if let Some(status) = child.0.try_wait().unwrap() {
            panic!(
                "supervisor exited before gateway readiness: {status}; {}",
                log()
            );
        }
        assert!(Instant::now() < deadline, "gateway not ready: {}", log());
        std::thread::sleep(Duration::from_millis(20));
    }

    let port = fs::read_to_string(var.join("web_proxy_port"))
        .unwrap()
        .trim()
        .parse::<u16>()
        .unwrap();
    assert_ne!(port, 0);
    assert_eq!(
        fs::read_to_string(var.join("web_proxy_public")).unwrap(),
        if expected_public { "1\n" } else { "0\n" }
    );
    let response = get("/app/qwenpaw/api/web-proxy/port").unwrap();
    assert!(response.starts_with("HTTP/1.1 200"), "{response}");
    let payload: Value = serde_json::from_str(response.split_once("\r\n\r\n").unwrap().1).unwrap();
    assert_eq!(payload["port"], port);
    assert_eq!(payload["public"], expected_public);
    let alternate = std::net::SocketAddr::from(([127, 0, 0, 2], port));
    assert_eq!(
        TcpStream::connect_timeout(&alternate, Duration::from_secs(2)).is_ok(),
        expected_public
    );
}

#[tokio::test]
async fn patched_runtime_seeds_console_language_without_rewriting_native_paths() {
    let (_dir, app, _) = fixture("native-base-path-proxy");
    let venv = Path::new(&app.home_dir).join("venv");
    fs::create_dir_all(&venv).unwrap();
    fs::write(venv.join(".qwenpaw-base-path-patch"), b"fixture\n").unwrap();
    let (mut captured, upstream) = start_web_upstream(&app).await;
    let state = root_proxy_state(app);

    for mounted in [false, true] {
        for route in ["/", "/login", "/chat/fixture"] {
            let uri = format!("/app/qwenpaw/web{route}");
            let path = if mounted { route } else { &uri };
            let mut headers = HeaderMap::new();
            headers.insert(header::ACCEPT_ENCODING, HeaderValue::from_static("gzip"));
            headers.insert(header::RANGE, HeaderValue::from_static("bytes=0-9"));
            let req = request("GET", &uri, headers, Body::empty(), None);
            let response = if mounted {
                web_proxy::forward(&state, req, path, false).await
            } else {
                web_proxy::forward_root(&state, req, path).await
            };
            assert_eq!(response.status(), StatusCode::OK);
            let sent = captured.recv().await.unwrap();
            assert_eq!(sent.uri, uri);
            assert_eq!(sent.headers[header::ACCEPT_ENCODING], "identity");
            assert!(!sent.headers.contains_key(header::RANGE));
            assert!(!response.headers().contains_key(header::ETAG));
            let bytes = to_bytes(response.into_body(), 128 * 1024).await.unwrap();
            let html = std::str::from_utf8(&bytes).unwrap();
            assert_eq!(
                html.matches("localStorage.setItem('language','zh')")
                    .count(),
                1
            );
            assert!(html.starts_with(r#"<head><base href="/app/qwenpaw/web/">"#));
            assert!(
                html.find("localStorage").unwrap() < html.find("<script>window.__qpBase").unwrap()
            );
            assert!(html.contains(r#"src="./assets/native.js""#));
        }

        let script = if mounted {
            web_proxy::forward(
                &state,
                request(
                    "GET",
                    "/app/qwenpaw/web/assets/native.js",
                    HeaderMap::new(),
                    Body::empty(),
                    None,
                ),
                "/assets/native.js",
                false,
            )
            .await
        } else {
            web_proxy::forward_root(
                &state,
                request(
                    "GET",
                    "/assets/native.js",
                    HeaderMap::new(),
                    Body::empty(),
                    None,
                ),
                "/assets/native.js",
            )
            .await
        };
        assert_eq!(script.status(), StatusCode::OK);
        assert_eq!(
            &to_bytes(script.into_body(), 4096).await.unwrap()[..],
            br#"const asset = "/assets/unmodified.js";"#
        );
        assert_eq!(
            captured.recv().await.unwrap().uri,
            "/app/qwenpaw/web/assets/native.js"
        );
    }

    let full_path = "/app/qwenpaw/web/assets/native.js";
    let script = web_proxy::forward_root(
        &state,
        request("GET", full_path, HeaderMap::new(), Body::empty(), None),
        full_path,
    )
    .await;
    assert_eq!(script.status(), StatusCode::OK);
    assert_eq!(
        &to_bytes(script.into_body(), 4096).await.unwrap()[..],
        br#"const asset = "/assets/unmodified.js";"#
    );
    assert_eq!(captured.recv().await.unwrap().uri, full_path);
    upstream.abort();
}

#[tokio::test]
async fn forward_root_keeps_html_and_assets_at_root_and_guards_language_setting() {
    let (_dir, app, _) = fixture("direct-web-root-assets");
    let (mut captured, upstream) = start_web_upstream(&app).await;
    let state = root_proxy_state(app);
    let html = web_proxy::forward_root(
        &state,
        request("GET", "/", HeaderMap::new(), Body::empty(), None),
        "/",
    )
    .await;
    assert_eq!(html.status(), StatusCode::OK);
    let html = to_bytes(html.into_body(), 128 * 1024).await.unwrap();
    let html = std::str::from_utf8(&html).unwrap();
    let source = include_str!("testdata/qwenpaw-2.2.2.post1-index.html");
    let index = source.find("<script").unwrap();
    let expected = format!(
        "{}<script>try{{if(localStorage.getItem('language')===null)localStorage.setItem('language','zh')}}catch{{}}</script>{}",
        &source[..index],
        &source[index..]
    );
    assert_eq!(html, expected);
    assert_eq!(captured.recv().await.unwrap().uri, "/");

    let path = "/assets/index-BpFaGbCq.js";
    let script = web_proxy::forward_root(
        &state,
        request("GET", path, HeaderMap::new(), Body::empty(), None),
        path,
    )
    .await;
    assert_eq!(script.status(), StatusCode::OK);
    assert_eq!(
        &to_bytes(script.into_body(), 2 * 1024 * 1024).await.unwrap()[..],
        include_bytes!("testdata/qwenpaw-2.2.2.post1-entry.js")
    );
    assert_eq!(captured.recv().await.unwrap().uri, path);
    upstream.abort();
}

#[tokio::test]
async fn registration_init_token_is_injected_only_for_the_fnos_admin_gateway() {
    let (_dir, state, router) = fixture("gateway-registration-init-token");
    let token = "a".repeat(64);
    let token_path = Path::new(&state.var_dir).join("fnos-init-token");
    fs::write(&token_path, &token).unwrap();
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&token_path, fs::Permissions::from_mode(0o600)).unwrap();
    let (mut captured, upstream) = start_web_upstream(&state).await;
    let mut headers = admin_headers();
    headers.insert(
        header::ORIGIN,
        HeaderValue::from_static("http://nas.example.test"),
    );
    headers.insert("sec-fetch-site", HeaderValue::from_static("same-origin"));
    headers.insert(
        "x-forwarded-host",
        HeaderValue::from_static("nas.example.test"),
    );
    headers.insert("x-forwarded-proto", HeaderValue::from_static("http"));
    headers.insert(
        "x-fnos-entry-init-token",
        HeaderValue::from_static("forged"),
    );

    let response = router
        .oneshot(request(
            "POST",
            "/app/qwenpaw/web/api/auth/register",
            headers,
            r#"{"username":"owner","password":"secret"}"#,
            Some(peer()),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::ACCEPTED);
    let received = captured.recv().await.unwrap();
    assert_eq!(received.uri, "/api/auth/register");
    assert_eq!(received.headers["x-fnos-entry-init-token"], token);

    let manager = WebProxyManager::start(state, 0, false).await.unwrap();
    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    let response = tcp_web_request(
        ([127, 0, 0, 1], manager.state().await.0).into(),
        Method::POST,
        "/api/auth/register",
        headers,
        Body::from(r#"{"username":"guest","password":"secret"}"#),
    )
    .await;
    assert_eq!(response.status(), StatusCode::ACCEPTED);
    assert!(!captured
        .recv()
        .await
        .unwrap()
        .headers
        .contains_key("x-fnos-entry-init-token"));
    drop(manager);
    upstream.abort();
}

#[tokio::test]
async fn forward_root_preserves_auth_response_and_filters_internal_request_headers() {
    let (_dir, app, _) = fixture("direct-web-root-auth");
    let (mut captured, upstream) = start_web_upstream(&app).await;
    let state = root_proxy_state(app);
    let path = "/api/auth/login?next=chat";
    let response = web_proxy::forward_root(
        &state,
        request("POST", path, root_auth_headers(), "{}", None),
        "/api/auth/login",
    )
    .await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        response.headers()[header::WWW_AUTHENTICATE],
        "Bearer realm=\"qwenpaw\""
    );
    assert_eq!(
        &to_bytes(response.into_body(), 4096).await.unwrap()[..],
        br#"{"detail":"upstream unauthorized"}"#
    );
    let received = captured.recv().await.unwrap();
    assert_eq!(received.uri, path);
    assert_eq!(
        received.headers[header::AUTHORIZATION],
        "Bearer upstream-token"
    );
    assert_eq!(received.headers[header::COOKIE], "qwenpaw_session=retained");
    assert!(!received
        .headers
        .keys()
        .any(|name| name.as_str().starts_with("x-trim-")));
    assert!(!received.headers.contains_key("x-supervisor-token"));
    assert!(!received.headers.contains_key("x-csrf-token"));
    upstream.abort();
}

#[tokio::test]
async fn forward_root_preserves_upstream_auth_cookie_root_path() {
    let (_dir, app, _) = fixture("direct-web-root-cookie");
    let (_captured, upstream) = start_web_upstream(&app).await;
    let state = root_proxy_state(app);
    let response = web_proxy::forward_root(
        &state,
        request("POST", "/api/auth/login", HeaderMap::new(), "{}", None),
        "/api/auth/login",
    )
    .await;
    let cookies: Vec<_> = response
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .collect();
    assert_eq!(cookies.len(), 1);
    assert_eq!(
        cookies[0],
        "qwenpaw_session=upstream-session; Path=/; HttpOnly; SameSite=Lax"
    );
    upstream.abort();
}

#[tokio::test]
async fn web_proxy_forwards_http_and_scrubs_gateway_credentials() {
    let (_dir, state, router) = fixture("gateway-web-proxy-forward");
    let (mut captured, server) = start_web_upstream(&state).await;
    let mut headers = admin_headers();
    headers.insert(header::HOST, HeaderValue::from_static("internal-gateway"));
    headers.insert(
        "x-forwarded-host",
        HeaderValue::from_static("nas.example.test:8443"),
    );
    headers.insert("x-forwarded-proto", HeaderValue::from_static("https"));
    headers.insert(
        "x-forwarded-prefix",
        HeaderValue::from_static("/attacker-prefix"),
    );
    headers.insert("x-forwarded-for", HeaderValue::from_static("192.0.2.12"));
    headers.insert(
        "x-supervisor-token",
        HeaderValue::from_str(&state.token).unwrap(),
    );
    headers.insert("x-csrf-token", HeaderValue::from_static("gateway-csrf"));
    headers.insert("x-private-hop", HeaderValue::from_static("strip-me"));
    headers.insert(
        header::CONNECTION,
        HeaderValue::from_static("x-private-hop, keep-alive"),
    );
    headers.insert(
        header::COOKIE,
        HeaderValue::from_static(
            "qwenpaw_csrf=gateway-csrf; supervisor-token=secret; qwenpaw_session=app-session",
        ),
    );
    headers.insert(
        "authorization",
        HeaderValue::from_static("Bearer qwenpaw-token"),
    );

    let response = router
        .oneshot(request(
            "GET",
            "/app/qwenpaw/web/console/chat?thread=abc&stream=true",
            headers,
            Body::empty(),
            Some(peer()),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::ACCEPTED);
    assert_eq!(response.headers().get("x-supervisor-token"), None);
    assert_eq!(response.headers().get("x-trim-userid"), None);
    assert_eq!(response.headers().get("x-hop"), None);
    let set_cookies: Vec<_> = response
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .collect();
    assert_eq!(set_cookies.len(), 1);
    assert_eq!(
        set_cookies[0],
        "qwenpaw_session=app-session; Path=/app/qwenpaw/web/; HttpOnly; SameSite=Lax"
    );
    assert_eq!(
        &to_bytes(response.into_body(), 4096).await.unwrap()[..],
        b"upstream"
    );

    let received = tokio::time::timeout(Duration::from_secs(2), captured.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(received.method, Method::GET);
    assert_eq!(received.uri, "/console/chat?thread=abc&stream=true");
    assert_eq!(
        received.headers[header::HOST],
        format!("127.0.0.1:{}", state.core.kernel.port())
    );
    assert_eq!(
        received.headers["x-forwarded-host"],
        "nas.example.test:8443"
    );
    assert_eq!(received.headers["x-forwarded-proto"], "https");
    assert_eq!(received.headers["x-forwarded-prefix"], "/app/qwenpaw/web");
    assert!(!received.headers.contains_key("x-forwarded-for"));
    assert!(!received.headers.contains_key("x-trim-userid"));
    assert!(!received.headers.contains_key("x-trim-username"));
    assert!(!received.headers.contains_key("x-trim-isadmin"));
    assert!(!received.headers.contains_key("x-supervisor-token"));
    assert!(!received.headers.contains_key("x-csrf-token"));
    assert!(!received.headers.contains_key("x-private-hop"));
    assert_eq!(
        received.headers[header::COOKIE],
        "qwenpaw_session=app-session"
    );
    assert_eq!(received.headers["authorization"], "Bearer qwenpaw-token");
    assert!(received.body.is_empty());
    server.abort();
}

#[tokio::test]
async fn web_proxy_streams_large_mutation_bodies_with_same_origin_without_gateway_csrf() {
    let (_dir, state, router) = fixture("gateway-web-proxy-post");
    let (mut captured, server) = start_web_upstream(&state).await;
    let body = vec![b'x'; 96 * 1024];
    let mut headers = admin_headers();
    headers.insert(
        header::ORIGIN,
        HeaderValue::from_static("http://nas.example.test"),
    );
    headers.insert("sec-fetch-site", HeaderValue::from_static("same-origin"));
    headers.insert(
        "x-forwarded-host",
        HeaderValue::from_static("nas.example.test"),
    );
    headers.insert("x-forwarded-proto", HeaderValue::from_static("http"));
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );

    let response = router
        .clone()
        .oneshot(request(
            "POST",
            "/app/qwenpaw/web/upload?name=large.bin",
            headers,
            Body::from(body.clone()),
            Some(peer()),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::ACCEPTED);
    let received = tokio::time::timeout(Duration::from_secs(2), captured.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(received.method, Method::POST);
    assert_eq!(received.uri, "/upload?name=large.bin");
    assert_eq!(received.body, body);

    let cases = [
        (
            "invalid origin",
            "http://attacker.example.test",
            "same-origin",
            true,
        ),
        (
            "cross-site fetch",
            "http://nas.example.test",
            "cross-site",
            true,
        ),
        ("non-admin", "http://nas.example.test", "same-origin", false),
    ];
    for (label, origin, fetch_site, admin) in cases {
        let mut headers = admin_headers();
        headers.insert(header::ORIGIN, HeaderValue::from_static(origin));
        headers.insert("sec-fetch-site", HeaderValue::from_static(fetch_site));
        headers.insert(
            "x-forwarded-host",
            HeaderValue::from_static("nas.example.test"),
        );
        if !admin {
            headers.insert("x-trim-isadmin", HeaderValue::from_static("false"));
        }
        let response = router
            .clone()
            .oneshot(request(
                "POST",
                "/app/qwenpaw/web/upload",
                headers,
                Body::from("must-not-reach-kernel"),
                Some(peer()),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN, "{label}");
        assert!(captured.try_recv().is_err(), "{label} reached the upstream");
    }
    server.abort();
}

#[tokio::test]
async fn qwenpaw_230_chat_route_keeps_the_web_mount_prefix() {
    let (_dir, state, router) = fixture("gateway-web-proxy-qwenpaw-230-chat-route");
    let (mut captured, server) = start_web_upstream(&state).await;

    let response = router
        .oneshot(request(
            "GET",
            "/app/qwenpaw/web/assets/index-DZrIuh3B.js",
            admin_headers(),
            Body::empty(),
            Some(peer()),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let script = to_bytes(response.into_body(), 32 * 1024).await.unwrap();
    let script = String::from_utf8(script.to_vec()).unwrap();
    assert!(script.contains(r#"const Ri="/app/qwenpaw/web",Yl="osPawAppId""#));
    assert!(script.contains(r#"zo(location.pathname,`/chat/${encodeURIComponent(e.id)}`)"#));
    assert_eq!(
        captured.recv().await.unwrap().uri,
        "/assets/index-DZrIuh3B.js"
    );
    server.abort();
}

#[tokio::test]
async fn qwenpaw_230_dynamic_chat_module_is_complete_and_loadable_under_the_mount() {
    let (_dir, state, router) = fixture("gateway-web-proxy-qwenpaw-230-dynamic-chat");
    let (mut captured, server) = start_web_upstream(&state).await;

    let response = router
        .oneshot(request(
            "GET",
            "/app/qwenpaw/web/assets/index-opcB8AGu.js",
            admin_headers(),
            Body::empty(),
            Some(peer()),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()[header::CONTENT_TYPE],
        "text/javascript; charset=utf-8"
    );
    assert_eq!(
        response.headers()[header::CACHE_CONTROL],
        "public, max-age=31536000, immutable"
    );
    let expected_len = response.headers()[header::CONTENT_LENGTH]
        .to_str()
        .unwrap()
        .parse::<usize>()
        .unwrap();
    let script = to_bytes(response.into_body(), 2 * 1024 * 1024)
        .await
        .unwrap();
    assert_eq!(script.len(), expected_len);
    let script = String::from_utf8(script.to_vec()).unwrap();
    assert!(script.contains(r#""app/qwenpaw/web/assets/FilesWorkspace-jgsEgDeJ.js""#));
    assert!(!script.contains(r#""assets/FilesWorkspace-jgsEgDeJ.js""#));
    assert!(script.ends_with("export{Zf as i,Te as s};\n"));
    assert_eq!(
        captured.recv().await.unwrap().uri,
        "/assets/index-opcB8AGu.js"
    );
    server.abort();
}

#[tokio::test]
async fn qwenpaw_222_post1_assets_are_rewritten_under_web_mount() {
    let (_dir, state, router) = fixture("gateway-web-proxy-qwenpaw-assets");
    let (mut captured, server) = start_web_upstream(&state).await;

    let html = router
        .clone()
        .oneshot(request(
            "GET",
            "/app/qwenpaw/web/",
            admin_headers(),
            Body::empty(),
            Some(peer()),
        ))
        .await
        .unwrap();
    assert_eq!(html.status(), StatusCode::OK);
    let html_bytes = to_bytes(html.into_body(), 128 * 1024).await.unwrap();
    let html = String::from_utf8(html_bytes.to_vec()).unwrap();
    assert!(html.contains("href=\"/app/qwenpaw/web/online.svg\""));
    assert!(html.contains("src=\"/app/qwenpaw/web/assets/index-BpFaGbCq.js\""));
    assert!(html.contains("href=\"/app/qwenpaw/web/assets/chat-vendor-DmgPIszx.css\""));
    assert!(html.contains("src=\"/app/qwenpaw/web/qwenpaw.png\""));
    let language_setup = html.find("localStorage.setItem('language','zh')").unwrap();
    let module_entry = html
        .find("type=\"module\" crossorigin src=\"/app/qwenpaw/web/assets/index-BpFaGbCq.js\"")
        .unwrap();
    assert!(
        language_setup < module_entry,
        "Chinese locale must be seeded before the app module"
    );
    let html_request = captured.recv().await.unwrap();
    assert_eq!(html_request.uri, "/");
    assert_eq!(html_request.headers[header::ACCEPT_ENCODING], "identity");

    let entry = router
        .clone()
        .oneshot(request(
            "GET",
            "/app/qwenpaw/web/assets/index-BpFaGbCq.js",
            admin_headers(),
            Body::empty(),
            Some(peer()),
        ))
        .await
        .unwrap();
    assert_eq!(entry.status(), StatusCode::OK);
    let entry_len = entry.headers()[header::CONTENT_LENGTH]
        .to_str()
        .unwrap()
        .parse::<usize>()
        .unwrap();
    assert_eq!(entry.headers().get(header::ETAG), None);
    assert_eq!(entry.headers().get(header::ACCEPT_RANGES), None);
    let entry_bytes = to_bytes(entry.into_body(), 2 * 1024 * 1024).await.unwrap();
    assert_eq!(entry_bytes.len(), entry_len);
    let entry = String::from_utf8(entry_bytes.to_vec()).unwrap();
    for expected in [
        "function ce(e){const n=\"/app/qwenpaw/web/api\"",
        "function vE(){return\"/app/qwenpaw/web/api\"}",
        "/app/qwenpaw/web/login",
        "/app/qwenpaw/web/logo-dark.svg",
        "/app/qwenpaw/web/logo-light.svg",
        "/app/qwenpaw/web/qwenpaw-avatar.gif",
        "/app/qwenpaw/web/qwenpaw.png",
        "/app/qwenpaw/web/console",
        "\"app/qwenpaw/web/assets/index-BIY47dPN.js\"",
        "\"app/qwenpaw/web/assets/ui-vendor-UcHCQ9Ai.css\"",
    ] {
        assert!(
            entry.contains(expected),
            "missing rewritten entry value: {expected}"
        );
    }
    for invalid_path in [
        "\"assets/index-BIY47dPN.js\"",
        "\"assets/ui-vendor-UcHCQ9Ai.css\"",
        "\"/app/qwenpaw/web/assets/index-BIY47dPN.js\"",
        "\"/app/qwenpaw/web/assets/ui-vendor-UcHCQ9Ai.css\"",
        "//app/qwenpaw/web/assets/",
    ] {
        assert!(
            !entry.contains(invalid_path),
            "invalid preload path: {invalid_path}"
        );
    }
    let ui_vendor_dependency = "app/qwenpaw/web/assets/ui-vendor-UcHCQ9Ai.css";
    let ui_vendor_url = format!("/{ui_vendor_dependency}");
    assert_eq!(
        ui_vendor_url,
        "/app/qwenpaw/web/assets/ui-vendor-UcHCQ9Ai.css"
    );
    assert!(!ui_vendor_url.starts_with("//app/"));
    let entry_request = captured.recv().await.unwrap();
    assert_eq!(entry_request.uri, "/assets/index-BpFaGbCq.js");
    assert_eq!(entry_request.headers[header::ACCEPT_ENCODING], "identity");

    let login = router
        .clone()
        .oneshot(request(
            "GET",
            "/app/qwenpaw/web/assets/index-BIY47dPN.js",
            admin_headers(),
            Body::empty(),
            Some(peer()),
        ))
        .await
        .unwrap();
    let login_bytes = to_bytes(login.into_body(), 32 * 1024).await.unwrap();
    let login = String::from_utf8(login_bytes.to_vec()).unwrap();
    assert!(login.contains("/app/qwenpaw/web/logo-dark.svg"));
    assert!(login.contains("/app/qwenpaw/web/logo-light.svg"));
    assert_eq!(
        captured.recv().await.unwrap().uri,
        "/assets/index-BIY47dPN.js"
    );

    let css = router
        .clone()
        .oneshot(request(
            "GET",
            "/app/qwenpaw/web/assets/chat-vendor-DmgPIszx.css",
            admin_headers(),
            Body::empty(),
            Some(peer()),
        ))
        .await
        .unwrap();
    let css_bytes = to_bytes(css.into_body(), 64 * 1024).await.unwrap();
    let css = String::from_utf8(css_bytes.to_vec()).unwrap();
    assert!(css.contains("url(/app/qwenpaw/web/assets/KaTeX_AMS-Regular-BQhdFMY1.woff2)"));
    assert!(!css.contains("url(/assets/"));
    assert_eq!(
        captured.recv().await.unwrap().uri,
        "/assets/chat-vendor-DmgPIszx.css"
    );

    for path in ["/assets/index-BpFaGbCq.js", "/api/console/chat"] {
        let response = router
            .clone()
            .oneshot(request(
                "GET",
                path,
                admin_headers(),
                Body::empty(),
                Some(peer()),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "{path}");
        assert!(
            captured.try_recv().is_err(),
            "host route {path} reached app upstream"
        );
    }
    server.abort();
}

#[tokio::test]
async fn qwenpaw_chat_post_streams_sse_with_origin_and_admin_but_without_gateway_csrf() {
    let (_dir, state, router) = fixture("gateway-web-proxy-qwenpaw-chat");
    let (mut captured, server) = start_web_upstream(&state).await;
    let mut headers = admin_headers();
    headers.insert(
        header::ORIGIN,
        HeaderValue::from_static("http://nas.example.test"),
    );
    headers.insert("sec-fetch-site", HeaderValue::from_static("same-origin"));
    headers.insert(
        "x-forwarded-host",
        HeaderValue::from_static("nas.example.test"),
    );
    headers.insert("x-forwarded-proto", HeaderValue::from_static("http"));
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    headers.insert(
        header::AUTHORIZATION,
        HeaderValue::from_static("Bearer qwenpaw-session-token"),
    );
    let response = tokio::time::timeout(
        Duration::from_millis(750),
        router.clone().oneshot(request(
            "POST",
            "/app/qwenpaw/web/api/console/chat?agent_id=default",
            headers,
            r#"{"message":"hello"}"#,
            Some(peer()),
        )),
    )
    .await
    .expect("chat SSE response headers must not wait for the stream to finish")
    .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()[header::CONTENT_TYPE],
        "text/event-stream"
    );
    let received = captured.recv().await.unwrap();
    assert_eq!(received.method, Method::POST);
    assert_eq!(received.uri, "/api/console/chat?agent_id=default");
    assert_eq!(
        received.headers[header::AUTHORIZATION],
        "Bearer qwenpaw-session-token"
    );
    assert!(!received.headers.contains_key("x-csrf-token"));
    assert!(!received.headers.contains_key(header::COOKIE));
    assert_eq!(received.body, br#"{"message":"hello"}"#);
    assert_eq!(
        &to_bytes(response.into_body(), 4096).await.unwrap()[..],
        b"data: {\"type\":\"message\",\"text\":\"hello\"}\n\n"
    );

    let mut missing_origin = admin_headers();
    missing_origin.insert("sec-fetch-site", HeaderValue::from_static("same-origin"));
    missing_origin.insert(
        "x-forwarded-host",
        HeaderValue::from_static("nas.example.test"),
    );
    missing_origin.insert("x-forwarded-proto", HeaderValue::from_static("http"));
    let denied = router
        .clone()
        .oneshot(request(
            "POST",
            "/app/qwenpaw/web/api/console/chat",
            missing_origin,
            r#"{"message":"denied"}"#,
            Some(peer()),
        ))
        .await
        .unwrap();
    assert_eq!(denied.status(), StatusCode::FORBIDDEN);
    assert!(
        tokio::time::timeout(Duration::from_millis(100), captured.recv())
            .await
            .is_err(),
        "chat without Origin reached app upstream"
    );

    let mut cross_site = admin_headers();
    cross_site.insert(
        header::ORIGIN,
        HeaderValue::from_static("http://nas.example.test"),
    );
    cross_site.insert("sec-fetch-site", HeaderValue::from_static("cross-site"));
    cross_site.insert(
        "x-forwarded-host",
        HeaderValue::from_static("nas.example.test"),
    );
    let denied = router
        .oneshot(request(
            "POST",
            "/app/qwenpaw/web/api/console/chat",
            cross_site,
            r#"{"message":"denied"}"#,
            Some(peer()),
        ))
        .await
        .unwrap();
    assert_eq!(denied.status(), StatusCode::FORBIDDEN);
    assert!(
        captured.try_recv().is_err(),
        "cross-site chat reached app upstream"
    );
    server.abort();
}

#[tokio::test]
async fn web_proxy_rejects_missing_or_invalid_identity_before_upstream_access() {
    let (_dir, state, router) = fixture("gateway-web-proxy-auth");
    let (mut captured, server) = start_web_upstream(&state).await;

    let no_identity = HeaderMap::new();
    let mut non_admin = admin_headers();
    non_admin.insert("x-trim-isadmin", HeaderValue::from_static("false"));
    let mut duplicate_identity = admin_headers();
    duplicate_identity.append("x-trim-userid", HeaderValue::from_static("1000"));
    let mut untrusted_peer = peer();
    untrusted_peer.uid = 1000;
    for (label, headers, accepted) in [
        ("missing identity", no_identity, Some(peer())),
        ("non-admin", non_admin, Some(peer())),
        ("duplicate identity", duplicate_identity, Some(peer())),
        ("untrusted peer", admin_headers(), Some(untrusted_peer)),
    ] {
        let response = router
            .clone()
            .oneshot(request(
                "GET",
                "/app/qwenpaw/web/",
                headers,
                Body::empty(),
                accepted,
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN, "{label}");
        assert!(captured.try_recv().is_err(), "{label} reached the upstream");
    }

    let no_peer = Request::builder()
        .uri("/app/qwenpaw/web/")
        .body(Body::empty())
        .unwrap();
    let response = router.oneshot(no_peer).await.unwrap();
    assert_eq!(
        response.status(),
        StatusCode::FORBIDDEN,
        "missing peer extension"
    );
    assert!(
        captured.try_recv().is_err(),
        "missing peer reached the upstream"
    );
    server.abort();
}

#[tokio::test]
async fn web_proxy_rewrites_head_length_to_match_get_representation() {
    let (_dir, state, router) = fixture("gateway-web-proxy-head-rewrite");
    let (mut captured, server) = start_web_upstream(&state).await;

    let get = router
        .clone()
        .oneshot(request(
            "GET",
            "/app/qwenpaw/web/",
            admin_headers(),
            Body::empty(),
            Some(peer()),
        ))
        .await
        .unwrap();
    assert_eq!(get.status(), StatusCode::OK);
    let get_length = get.headers()[header::CONTENT_LENGTH].clone();
    assert!(!to_bytes(get.into_body(), 8 * 1024 * 1024)
        .await
        .unwrap()
        .is_empty());
    assert_eq!(captured.recv().await.unwrap().method, Method::GET);

    let mut headers = admin_headers();
    headers.insert(header::RANGE, HeaderValue::from_static("bytes=0-10"));
    headers.insert(
        header::IF_RANGE,
        HeaderValue::from_static("\"upstream-sample\""),
    );
    let head = router
        .oneshot(request(
            "HEAD",
            "/app/qwenpaw/web/",
            headers,
            Body::empty(),
            Some(peer()),
        ))
        .await
        .unwrap();
    assert_eq!(head.status(), StatusCode::OK);
    assert_eq!(head.headers()[header::CONTENT_LENGTH], get_length);
    assert!(to_bytes(head.into_body(), 4096).await.unwrap().is_empty());

    let received = captured.recv().await.unwrap();
    assert_eq!(received.method, Method::GET);
    assert_eq!(received.headers[header::ACCEPT_ENCODING], "identity");
    assert!(!received.headers.contains_key(header::RANGE));
    assert!(!received.headers.contains_key(header::IF_RANGE));
    server.abort();
}

#[tokio::test]
async fn web_proxy_preserves_mount_boundaries_head_errors_and_dynamic_kernel_port() {
    let (_dir, state, router) = fixture("gateway-web-proxy-boundaries");
    let (mut captured, server) = start_web_upstream(&state).await;
    let response = router
        .clone()
        .oneshot(request(
            "HEAD",
            "/app/qwenpaw/web/?head=yes",
            admin_headers(),
            Body::empty(),
            Some(peer()),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::ACCEPTED);
    assert_eq!(response.headers()[header::CONTENT_LENGTH], "8");
    assert!(to_bytes(response.into_body(), 4096)
        .await
        .unwrap()
        .is_empty());
    let received = captured.recv().await.unwrap();
    assert_eq!(received.method, Method::GET);
    assert_eq!(received.uri, "/?head=yes");

    let encoded_path = router
        .clone()
        .oneshot(request(
            "GET",
            "/app/qwenpaw/web/assets/a%20b?name=x%20y",
            admin_headers(),
            Body::empty(),
            Some(peer()),
        ))
        .await
        .unwrap();
    assert_eq!(encoded_path.status(), StatusCode::ACCEPTED);
    assert_eq!(
        captured.recv().await.unwrap().uri,
        "/assets/a%20b?name=x%20y"
    );

    let encoded_traversal = router
        .clone()
        .oneshot(request(
            "GET",
            "/app/qwenpaw/web/%2e%2e/api/status",
            admin_headers(),
            Body::empty(),
            Some(peer()),
        ))
        .await
        .unwrap();
    assert_eq!(encoded_traversal.status(), StatusCode::BAD_REQUEST);
    assert!(captured.try_recv().is_err());

    let not_found = router
        .clone()
        .oneshot(request(
            "GET",
            "/app/qwenpaw/web/not-found",
            admin_headers(),
            Body::empty(),
            Some(peer()),
        ))
        .await
        .unwrap();
    assert_eq!(not_found.status(), StatusCode::NOT_FOUND);
    assert_eq!(captured.recv().await.unwrap().uri, "/not-found");

    let upstream_unavailable = router
        .clone()
        .oneshot(request(
            "GET",
            "/app/qwenpaw/web/upstream-unavailable",
            admin_headers(),
            Body::empty(),
            Some(peer()),
        ))
        .await
        .unwrap();
    assert_eq!(
        upstream_unavailable.status(),
        StatusCode::SERVICE_UNAVAILABLE
    );
    assert_eq!(captured.recv().await.unwrap().uri, "/upstream-unavailable");

    let upstream_bad_gateway = router
        .clone()
        .oneshot(request(
            "GET",
            "/app/qwenpaw/web/upstream-bad-gateway",
            admin_headers(),
            Body::empty(),
            Some(peer()),
        ))
        .await
        .unwrap();
    assert_eq!(upstream_bad_gateway.status(), StatusCode::BAD_GATEWAY);
    assert_eq!(captured.recv().await.unwrap().uri, "/upstream-bad-gateway");

    let outside_mount = router
        .clone()
        .oneshot(request(
            "GET",
            "/app/qwenpaw/webish",
            admin_headers(),
            Body::empty(),
            Some(peer()),
        ))
        .await
        .unwrap();
    assert_eq!(outside_mount.status(), StatusCode::NOT_FOUND);
    assert!(captured.try_recv().is_err());

    state.core.kernel.set_port(0);
    let unavailable = router
        .oneshot(request(
            "GET",
            "/app/qwenpaw/web/",
            admin_headers(),
            Body::empty(),
            Some(peer()),
        ))
        .await
        .unwrap();
    assert_eq!(unavailable.status(), StatusCode::SERVICE_UNAVAILABLE);
    server.abort();
}

#[tokio::test]
async fn stopped_web_entry_offers_retry_only_for_html_navigation() {
    let (_dir, state, router) = fixture("stopped-web-entry");
    state.core.kernel.set_port(0);
    for (method, path, accept, expect_page) in [
        (
            "GET",
            "/app/qwenpaw/web/",
            "text/html,application/xhtml+xml",
            true,
        ),
        ("GET", "/app/qwenpaw/web/", "application/json", false),
        ("GET", "/app/qwenpaw/web/api/status", "text/html", false),
        ("HEAD", "/app/qwenpaw/web/", "text/html", false),
    ] {
        let mut headers = admin_headers();
        headers.insert(header::ACCEPT, HeaderValue::from_static(accept));
        let response = router
            .clone()
            .oneshot(request(method, path, headers, Body::empty(), Some(peer())))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        if expect_page {
            assert_eq!(
                response.headers().get(header::CACHE_CONTROL).unwrap(),
                "no-store"
            );
            assert_eq!(response.headers().get(header::RETRY_AFTER).unwrap(), "5");
        }
        let bytes = to_bytes(response.into_body(), 4096).await.unwrap();
        if expect_page {
            assert!(std::str::from_utf8(&bytes).unwrap().contains("重新检查"));
        } else {
            assert!(bytes.is_empty());
        }
    }
}

#[tokio::test]
async fn web_proxy_streams_sse_and_rejects_websocket_upgrade_explicitly() {
    let (_dir, state, router) = fixture("gateway-web-proxy-stream");
    let (mut captured, server) = start_web_upstream(&state).await;
    let response = tokio::time::timeout(
        Duration::from_millis(750),
        router.clone().oneshot(request(
            "GET",
            "/app/qwenpaw/web/sse",
            admin_headers(),
            Body::empty(),
            Some(peer()),
        )),
    )
    .await
    .expect("the gateway must not wait for the SSE stream to finish")
    .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()[header::CONTENT_TYPE],
        "text/event-stream"
    );
    assert_eq!(captured.recv().await.unwrap().uri, "/sse");
    let mut stream = response.into_body().into_data_stream();
    let first = tokio::time::timeout(
        Duration::from_millis(500),
        tokio_stream::StreamExt::next(&mut stream),
    )
    .await
    .expect("the first SSE chunk must stream promptly")
    .unwrap()
    .unwrap();
    assert_eq!(&first[..], b"data: first\n\n");

    let mut headers = admin_headers();
    headers.insert(
        header::CONNECTION,
        HeaderValue::from_static("keep-alive, Upgrade"),
    );
    headers.insert(header::UPGRADE, HeaderValue::from_static("websocket"));
    let response = router
        .oneshot(request(
            "GET",
            "/app/qwenpaw/web/socket",
            headers,
            Body::empty(),
            Some(peer()),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_IMPLEMENTED);
    assert!(
        captured.try_recv().is_err(),
        "Upgrade was forwarded to the HTTP upstream"
    );
    server.abort();
}

#[tokio::test]
async fn web_proxy_mutation_methods_forward_and_reject_cross_origin() {
    let (_dir, state, router) = fixture("gateway-web-proxy-mutation-methods");
    let (mut captured, server) = start_web_upstream(&state).await;

    for (method, body) in [
        (Method::PUT, r#"{"model":"same"}"#),
        (Method::PATCH, r#"{"enabled":true}"#),
        (Method::DELETE, ""),
        (Method::OPTIONS, ""),
    ] {
        let mut headers = admin_headers();
        headers.insert(
            header::ORIGIN,
            HeaderValue::from_static("http://nas.example.test"),
        );
        headers.insert("sec-fetch-site", HeaderValue::from_static("same-origin"));
        headers.insert(
            "x-forwarded-host",
            HeaderValue::from_static("nas.example.test"),
        );
        headers.insert("x-forwarded-proto", HeaderValue::from_static("http"));
        let response = router
            .clone()
            .oneshot(request(
                method.as_str(),
                "/app/qwenpaw/web/api/models/active?scope=default",
                headers,
                Body::from(body),
                Some(peer()),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::ACCEPTED, "{method}");
        let received = captured.recv().await.unwrap();
        assert_eq!(received.method, method);
        assert_eq!(received.uri, "/api/models/active?scope=default");
        assert_eq!(received.body, body.as_bytes());
    }

    for method in [Method::POST, Method::PUT, Method::PATCH, Method::DELETE] {
        for (label, origin, fetch_site) in [
            (
                "invalid origin",
                "http://attacker.example.test",
                "same-origin",
            ),
            ("cross-site", "http://nas.example.test", "cross-site"),
        ] {
            let mut headers = admin_headers();
            headers.insert(header::ORIGIN, HeaderValue::from_static(origin));
            headers.insert("sec-fetch-site", HeaderValue::from_static(fetch_site));
            headers.insert(
                "x-forwarded-host",
                HeaderValue::from_static("nas.example.test"),
            );
            let response = router
                .clone()
                .oneshot(request(
                    method.as_str(),
                    "/app/qwenpaw/web/api/models/active",
                    headers,
                    Body::from("must-not-reach-kernel"),
                    Some(peer()),
                ))
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::FORBIDDEN, "{method} {label}");
            assert!(
                captured.try_recv().is_err(),
                "{method} {label} reached upstream"
            );
        }
    }
    server.abort();
}

#[tokio::test]
async fn upstream_sse_remains_available_when_management_events_quota_is_full() {
    let (_dir, app, _) = fixture("gateway-upstream-sse-isolated");
    let (_captured, upstream) = start_web_upstream(&app).await;
    let state = root_proxy_state(app);
    let mut occupied = Vec::new();
    for _ in 0..MAX_SSE_CONNECTIONS {
        occupied.push(
            state
                .management_sse_connections
                .clone()
                .try_acquire_owned()
                .unwrap(),
        );
    }

    let response = web_proxy::forward(
        &state,
        request("GET", "/sse", HeaderMap::new(), Body::empty(), None),
        "/sse",
        false,
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    drop(response);
    drop(occupied);
    upstream.abort();
}

#[tokio::test]
async fn upstream_sse_quota_stays_at_eight_and_releases_after_disconnect() {
    const EXPECTED_SSE_LIMIT: usize = 8;
    assert_eq!(MAX_SSE_CONNECTIONS, EXPECTED_SSE_LIMIT);

    let (_dir, app, _) = fixture("gateway-upstream-sse-quota");
    let (_captured, upstream) = start_web_upstream(&app).await;
    let state = root_proxy_state(app);
    let mut responses = Vec::new();
    for index in 0..EXPECTED_SSE_LIMIT {
        let response = web_proxy::forward(
            &state,
            request("GET", "/sse-hold", HeaderMap::new(), Body::empty(), None),
            "/sse-hold",
            false,
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK, "upstream SSE {index}");
        responses.push(response);
    }
    assert_eq!(state.upstream_sse_connections.available_permits(), 0);

    let overflow = web_proxy::forward(
        &state,
        request("GET", "/sse-hold", HeaderMap::new(), Body::empty(), None),
        "/sse-hold",
        false,
    )
    .await;
    assert_eq!(overflow.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert!(overflow.headers().contains_key(header::RETRY_AFTER));

    drop(responses);
    let released = tokio::time::timeout(Duration::from_millis(500), async {
        while state.upstream_sse_connections.available_permits() != EXPECTED_SSE_LIMIT {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    assert!(
        released.is_ok(),
        "upstream SSE permits leaked after downstream disconnect"
    );
    upstream.abort();
}

#[tokio::test]
async fn management_events_remain_available_when_upstream_sse_quota_is_full() {
    let (_dir, app, _) = fixture("gateway-management-sse-isolated");
    let state = root_proxy_state(app);
    let mut occupied = Vec::new();
    for _ in 0..MAX_SSE_CONNECTIONS {
        occupied.push(
            state
                .upstream_sse_connections
                .clone()
                .try_acquire_owned()
                .unwrap(),
        );
    }
    let mut slots = Vec::new();
    let mut responses = Vec::new();
    for index in 0..MAX_SSE_CONNECTIONS {
        let slot = SseConnectionSlot::default();
        let response = dispatch(
            State(state.clone()),
            Some(Extension(Some(peer()))),
            Some(Extension(slot.clone())),
            request(
                "GET",
                &format!("{PREFIX}/api/events"),
                admin_headers(),
                Body::empty(),
                Some(peer()),
            ),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK, "management SSE {index}");
        assert!(slot.0.lock().await.is_some());
        slots.push(slot);
        responses.push(response);
    }
    assert_eq!(state.management_sse_connections.available_permits(), 0);

    let overflow_slot = SseConnectionSlot::default();
    let overflow = dispatch(
        State(state.clone()),
        Some(Extension(Some(peer()))),
        Some(Extension(overflow_slot.clone())),
        request(
            "GET",
            &format!("{PREFIX}/api/events"),
            admin_headers(),
            Body::empty(),
            Some(peer()),
        ),
    )
    .await;
    assert_eq!(overflow.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert!(overflow.headers().contains_key(header::RETRY_AFTER));

    drop(responses);
    drop(slots);
    let released = tokio::time::timeout(Duration::from_millis(500), async {
        while state.management_sse_connections.available_permits() != MAX_SSE_CONNECTIONS {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    assert!(
        released.is_ok(),
        "management SSE permits leaked after downstream disconnect"
    );
    drop(occupied);
}

#[tokio::test]
async fn web_proxy_releases_sse_permit_when_downstream_disconnects() {
    let (_dir, app, _) = fixture("gateway-web-proxy-sse-disconnect");
    let (_captured, upstream) = start_web_upstream(&app).await;
    let state = root_proxy_state(app);
    let response = web_proxy::forward(
        &state,
        request("GET", "/sse", HeaderMap::new(), Body::empty(), None),
        "/sse",
        false,
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let mut stream = response.into_body().into_data_stream();
    let first = tokio::time::timeout(
        Duration::from_millis(500),
        tokio_stream::StreamExt::next(&mut stream),
    )
    .await
    .unwrap()
    .unwrap()
    .unwrap();
    assert_eq!(&first[..], b"data: first\n\n");
    assert_eq!(
        state.upstream_sse_connections.available_permits(),
        MAX_SSE_CONNECTIONS - 1
    );
    drop(stream);

    let released = tokio::time::timeout(Duration::from_millis(500), async {
        while state.upstream_sse_connections.available_permits() != MAX_SSE_CONNECTIONS {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    assert!(
        released.is_ok(),
        "SSE permit leaked after downstream disconnect"
    );
    upstream.abort();
}

#[tokio::test]
async fn unconfigured_proxy_serves_native_entry_in_both_bind_modes() {
    for public in [false, true] {
        let (_dir, state, _) = fixture("unconfigured-proxy");
        let (mut captured, upstream) = start_web_upstream(&state).await;
        let manager = WebProxyManager::start(state, 0, public).await.unwrap();
        let addr = ([127, 0, 0, 1], manager.state().await.0).into();
        for path in ["/", "/api/version", "/assets/example.js"] {
            let response =
                tcp_web_request(addr, Method::GET, path, HeaderMap::new(), Body::empty()).await;
            assert!(
                response.status().is_success(),
                "{path}: {}",
                response.status()
            );
            if public {
                assert_eq!(captured.try_recv().unwrap().uri, "/api/auth/status");
            }
            assert_eq!(captured.try_recv().unwrap().uri, path);
        }
        upstream.abort();
    }
}
