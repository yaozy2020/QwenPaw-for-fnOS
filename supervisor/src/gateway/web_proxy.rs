use std::{collections::HashSet, time::Duration};

use axum::{
    body::Body,
    http::{header, HeaderMap, HeaderName, HeaderValue, Method, Request, StatusCode, Uri},
    response::{IntoResponse, Response},
};
use http_body_util::{BodyExt, Limited};
use tokio_stream::StreamExt;

use super::GatewayState;
use crate::runtime::WEB_PREFIX;

#[derive(Clone, Copy)]
pub(super) struct NativeVisitor;

const WEB_PATH: &str = "/web";

pub(super) fn mount_path(path: &str) -> Result<Option<&str>, StatusCode> {
    let Some(tail) = path.strip_prefix(WEB_PATH) else {
        return Ok(None);
    };
    if !tail.is_empty() && !tail.starts_with('/') {
        return Ok(None);
    }
    let tail = if tail.is_empty() { "/" } else { tail };
    validate_path(tail)?;
    Ok(Some(tail))
}

pub(super) fn upgrade_requested(headers: &HeaderMap) -> bool {
    headers.contains_key(header::UPGRADE)
        || headers
            .get_all(header::CONNECTION)
            .iter()
            .filter_map(|value| value.to_str().ok())
            .flat_map(|value| value.split(','))
            .any(|token| token.trim().eq_ignore_ascii_case("upgrade"))
}

pub(super) async fn forward(
    state: &GatewayState,
    request: Request<Body>,
    path: &str,
    secure: bool,
) -> Response {
    // Mounted HTML/JS/CSS is fetched as identity for path rewriting. Compress the
    // resulting representation for the browser, just as the TCP entry does.
    // Keep this around the Console only: management API/static handling is separate.
    let service = tower::service_fn(|request| async move {
        Ok::<_, std::convert::Infallible>(forward_impl(state, request, path, secure, true).await)
    });
    let compressed = tower_http::compression::Compression::new(service)
        .compress_when(super::dynamic_compression_predicate());
    match tower::ServiceExt::oneshot(compressed, request).await {
        Ok(response) => response.map(Body::new),
        Err(never) => match never {},
    }
}

pub(crate) async fn forward_root(
    state: &GatewayState,
    request: Request<Body>,
    path: &str,
) -> Response {
    forward_impl(state, request, path, false, false).await
}

fn unavailable(html_entry: bool) -> Response {
    if !html_entry {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    (
        StatusCode::SERVICE_UNAVAILABLE,
        [
            (header::CACHE_CONTROL, "no-store"),
            (header::RETRY_AFTER, "5"),
        ],
        axum::response::Html(include_str!("web_waiting.html")),
    )
        .into_response()
}

async fn forward_impl(
    state: &GatewayState,
    request: Request<Body>,
    path: &str,
    secure: bool,
    mounted: bool,
) -> Response {
    let native_base_path = !state.app.core.kernel.base_path().is_empty();
    let rewrite_paths = mounted && !native_base_path;
    let method = request.method().clone();
    let head_request = method == Method::HEAD;
    let path = if matches!(method, Method::GET | Method::HEAD) {
        path.strip_suffix('/')
            .filter(|p| is_console_page(p.strip_prefix(WEB_PREFIX).unwrap_or(p)))
            .unwrap_or(path)
    } else {
        path
    };
    let relative = path
        .strip_prefix(WEB_PREFIX)
        .filter(|p| p.is_empty() || p.starts_with('/'))
        .unwrap_or(path);
    let preview = relative.starts_with("/api/files/preview/");
    let html_entry = method == Method::GET
        && matches!(path, "/" | WEB_PREFIX | "/app/qwenpaw/web/")
        && request.headers().get_all(header::ACCEPT).iter().any(|v| {
            v.to_str().is_ok_and(|s| {
                s.split(',')
                    .any(|t| t.trim().eq_ignore_ascii_case("text/html"))
            })
        });
    if !matches!(
        method,
        Method::GET
            | Method::HEAD
            | Method::POST
            | Method::PUT
            | Method::PATCH
            | Method::DELETE
            | Method::OPTIONS
    ) {
        let mut response = StatusCode::METHOD_NOT_ALLOWED.into_response();
        response.headers_mut().insert(
            header::ALLOW,
            HeaderValue::from_static("GET, HEAD, POST, PUT, PATCH, DELETE, OPTIONS"),
        );
        return response;
    }

    let forwarded_host = match forwarded_host(request.headers(), secure) {
        Ok(host) => host,
        Err(status) => return status.into_response(),
    };
    let client_ip = request
        .extensions()
        .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
        .map(|address| address.ip().to_string());
    let mut headers = match request_headers(
        request.headers(),
        secure,
        &forwarded_host,
        if rewrite_paths || native_base_path {
            WEB_PREFIX
        } else {
            "/"
        },
        client_ip.as_deref(),
    ) {
        Ok(headers) => headers,
        Err(status) => return status.into_response(),
    };
    let console_document = is_console_document(relative);
    let needs_identity = !preview
        && (console_document
            || (!native_base_path && path.ends_with(".html"))
            || (rewrite_paths && is_rewritable_path(path)));
    let rewrite_head = head_request && needs_identity;
    if matches!(method, Method::GET | Method::HEAD) && needs_identity {
        headers.insert(
            header::ACCEPT_ENCODING,
            HeaderValue::from_static("identity"),
        );
        headers.remove(header::RANGE);
        headers.remove(header::IF_RANGE);
    }

    let port = state.app.core.kernel.port();
    let entry_bound = match crate::entry_login::selected(&state.app.kernel.entry_record()) {
        Ok(selected) => selected,
        Err(_) => return unavailable(html_entry),
    };
    let guest = request.extensions().get::<NativeVisitor>().is_some();
    let supports_native_proxy = state.app.kernel.supports_native_proxy();
    let managed_client_ip = supports_native_proxy
        .then(|| client_ip.as_deref().and_then(normalize_client_ip))
        .flatten();
    if let Some(value) = managed_client_ip {
        headers.insert("x-fnos-managed-client-ip", value);
    }
    // The Console still uses its pre-login auth status during the first navigation.
    // Let the native listener validate the new bearer for that preview cookie.
    let preview_session =
        mounted && entry_bound && method == Method::POST && relative == "/api/auth/preview-session";
    let native_transport = (guest || preview_session) && supports_native_proxy;
    if guest && entry_bound && !native_transport {
        return unavailable(html_entry);
    }
    let owner_transport = entry_bound && !native_transport;
    if native_transport {
        headers.insert("x-fnos-entry-command", HeaderValue::from_static("native"));
    } else if owner_transport {
        headers.remove(header::AUTHORIZATION);
    }
    let entry_auth = mounted && !guest && !entry_bound && method == Method::POST;
    let bind_entry = entry_auth
        && supports_native_proxy
        && matches!(relative, "/api/auth/register" | "/api/auth/login");
    if bind_entry {
        headers.insert(
            header::ACCEPT_ENCODING,
            HeaderValue::from_static("identity"),
        );
    }
    if entry_auth && relative == "/api/auth/register" {
        let token =
            match crate::entry_login::existing_init_token(std::path::Path::new(&state.app.var_dir))
            {
                Ok(token) => token,
                Err(_) => return StatusCode::SERVICE_UNAVAILABLE.into_response(),
            };
        let Ok(token) = HeaderValue::from_str(&token) else {
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        };
        headers.insert("x-fnos-entry-init-token", token);
    }
    if !native_transport
        && !owner_transport
        && !rewrite_paths
        && !(method == Method::GET && relative == "/api/config/theme")
        && (is_config_path(relative)
            || ((guest || state.public_access) && requires_upstream_auth(relative, &method)))
    {
        if let Err(status) = verify_upstream_session(state, port, &headers, native_base_path).await
        {
            return status.into_response();
        }
    }
    let already_prefixed = path == WEB_PREFIX || path.starts_with(&format!("{WEB_PREFIX}/"));
    let upstream_path = if native_base_path && !already_prefixed {
        format!("{WEB_PREFIX}{path}")
    } else {
        path.to_owned()
    };
    let mut target = format!("http://127.0.0.1:{port}{upstream_path}");
    if let Some(query) = request.uri().query() {
        target.push('?');
        target.push_str(query);
    }
    let uri = match target.parse::<Uri>() {
        Ok(uri) => uri,
        Err(_) => return StatusCode::BAD_REQUEST.into_response(),
    };
    // The private listener sees HTTP even on HTTPS sites. For POSTs the
    // dispatcher already verified Origin; use it only to strengthen the cookie.
    let secure_preview = secure
        || (method == Method::POST
            && super::unique_header(request.headers(), "origin")
                .ok()
                .flatten()
                .and_then(super::parse_origin)
                .is_some_and(|origin| origin.scheme == super::OriginScheme::Https));
    let (mut parts, body) = request.into_parts();
    let legacy_cleanup = (rewrite_paths
        && !entry_bound
        && method == Method::DELETE
        && path == "/api/hub/pawapps/sessions")
        .then(|| headers.get(header::COOKIE).cloned());
    parts.uri = uri;
    parts.headers = headers;
    if rewrite_head {
        parts.method = Method::GET;
    }
    let request = Request::from_parts(parts, body);

    let upstream = if native_transport || owner_transport {
        match crate::entry_login::send(&state.app.kernel, request).await {
            Ok(response) => response,
            Err(StatusCode::SERVICE_UNAVAILABLE) => return unavailable(html_entry),
            Err(status) => return status.into_response(),
        }
    } else {
        match state.web_client.request(request).await {
            Ok(response) => response,
            Err(error) if error.is_connect() => return unavailable(html_entry),
            Err(_) => return StatusCode::BAD_GATEWAY.into_response(),
        }
    };

    let status = upstream.status();
    if let Some(cookie) = legacy_cleanup.filter(|_| status == StatusCode::METHOD_NOT_ALLOWED) {
        if is_legacy_session_kernel(state) {
            return clear_mounted_pawapp_cookies(cookie.as_ref(), secure);
        }
    }
    let mut response_headers = response_headers(upstream.headers(), rewrite_paths, secure_preview);
    let content_type = response_headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok());
    let rewrite_kind = content_type.and_then(rewrite_kind).filter(|kind| {
        !preview
            && (rewrite_paths
                || (matches!(kind, RewriteKind::Html) && (!native_base_path || console_document)))
    });
    let is_sse = content_type
        .is_some_and(|value| value.to_ascii_lowercase().starts_with("text/event-stream"));
    let login_response = bind_entry
        && status == StatusCode::OK
        && content_type.is_some_and(|value| {
            value
                .split(';')
                .next()
                .is_some_and(|mime| mime.trim().eq_ignore_ascii_case("application/json"))
        })
        && response_headers
            .get(header::CONTENT_ENCODING)
            .is_none_or(|v| v == "identity");
    let upstream_body = upstream.into_body();
    let body = if login_response {
        let bytes = match tokio::time::timeout(
            VERIFY_TIMEOUT,
            axum::body::to_bytes(Body::new(upstream_body), MAX_VERIFY_BYTES),
        )
        .await
        {
            Ok(Ok(bytes)) => bytes,
            Ok(Err(_)) => return StatusCode::BAD_GATEWAY.into_response(),
            Err(_) => return StatusCode::GATEWAY_TIMEOUT.into_response(),
        };
        if let Err(reason) = crate::entry_login::bind_after_login(&state.app.core, &bytes).await {
            eprintln!("[Gateway] 飞牛入口自动绑定未完成：{reason}");
        }
        state.app.invalidate_auth_cache();
        state.app.events.invalidate();
        Body::from(bytes)
    } else if is_sse {
        if head_request {
            Body::empty()
        } else {
            let permit = match state.upstream_sse_connections.clone().try_acquire_owned() {
                Ok(permit) => permit,
                Err(_) => return super::retryable_overload(),
            };
            let (sender, receiver) = tokio::sync::mpsc::channel(1);
            tokio::spawn(async move {
                let _permit = permit;
                let mut stream = upstream_body.into_data_stream();
                loop {
                    tokio::select! {
                        biased;
                        _ = sender.closed() => break,
                        chunk = stream.next() => {
                            let Some(chunk) = chunk else { break; };
                            if sender.send(chunk).await.is_err() {
                                break;
                            }
                        }
                    }
                }
            });
            Body::from_stream(tokio_stream::wrappers::ReceiverStream::new(receiver))
        }
    } else if (method == Method::GET || rewrite_head) && status == StatusCode::OK {
        if let Some(kind) = rewrite_kind {
            if response_headers
                .get(header::CONTENT_ENCODING)
                .is_some_and(|value| value != "identity")
            {
                return StatusCode::BAD_GATEWAY.into_response();
            }
            let bytes = match Limited::new(upstream_body, MAX_REWRITE_BYTES)
                .collect()
                .await
            {
                Ok(bytes) => bytes.to_bytes(),
                Err(_) => return StatusCode::BAD_GATEWAY.into_response(),
            };
            let text = match std::str::from_utf8(&bytes) {
                Ok(text) => text,
                Err(_) => return StatusCode::BAD_GATEWAY.into_response(),
            };
            let rewritten = if rewrite_paths {
                rewrite_text(text, kind)
            } else {
                inject_language(text)
            };
            remove_rewrite_entity_headers(&mut response_headers);
            let Ok(content_length) = HeaderValue::from_str(&rewritten.len().to_string()) else {
                return StatusCode::BAD_GATEWAY.into_response();
            };
            response_headers.insert(header::CONTENT_LENGTH, content_length);
            if head_request {
                Body::empty()
            } else {
                Body::from(rewritten)
            }
        } else if head_request {
            Body::empty()
        } else {
            Body::new(upstream_body)
        }
    } else if head_request {
        Body::empty()
    } else {
        Body::new(upstream_body)
    };

    if (rewrite_paths || native_base_path) && status == StatusCode::OK && is_hashed_asset(path) {
        response_headers.insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("public, max-age=31536000, immutable"),
        );
        response_headers.remove(header::LAST_MODIFIED);
    }

    let mut response = Response::builder()
        .status(status)
        .body(body)
        .expect("upstream response status");
    *response.headers_mut() = response_headers;
    response
}

const MAX_REWRITE_BYTES: usize = 8 * 1024 * 1024;
const MAX_VERIFY_BYTES: usize = 8 * 1024;
const VERIFY_TIMEOUT: Duration = Duration::from_secs(2);
const LANGUAGE_INIT: &str = "<script>try{if(localStorage.getItem('language')===null)localStorage.setItem('language','zh')}catch{}</script>";

fn is_config_path(path: &str) -> bool {
    let decoded = percent_encoding::percent_decode_str(path).decode_utf8_lossy();
    let decoded_twice = percent_encoding::percent_decode_str(&decoded).decode_utf8_lossy();
    let matched = [path, decoded.as_ref(), decoded_twice.as_ref()]
        .into_iter()
        .map(|path| path.strip_prefix(WEB_PREFIX).unwrap_or(path))
        .any(|path| path == "/api/config" || path.starts_with("/api/config/"));
    matched
}

fn is_console_page(path: &str) -> bool {
    matches!(
        path,
        "/login"
            | "/chat"
            | "/settings"
            | "/backups"
            | "/console"
            | "/files"
            | "/channels"
            | "/sessions"
            | "/inbox"
            | "/cron-jobs"
            | "/heartbeat"
            | "/skills"
            | "/skill-pool"
            | "/tools"
            | "/mcp"
            | "/acp"
            | "/ACP"
            | "/checkpoints"
            | "/agents"
            | "/models"
            | "/environments"
            | "/offload-policy"
            | "/agent-config"
            | "/security"
            | "/token-usage"
            | "/agent-stats"
            | "/community-settings"
            | "/voice-transcription"
            | "/debug"
            | "/market"
            | "/imports"
            | "/hub/admin"
    ) || path
        .strip_prefix("/apps/")
        .is_some_and(|id| !id.is_empty() && !id.contains('/'))
}

fn is_console_document(path: &str) -> bool {
    matches!(path, "" | "/" | "/index.html")
        || is_console_page(path)
        || path.starts_with("/chat/")
        || path.starts_with("/settings/")
        || path.starts_with("/console/")
}

fn requires_upstream_auth(path: &str, method: &Method) -> bool {
    if method == Method::OPTIONS {
        return false;
    }
    let decoded = percent_encoding::percent_decode_str(path).decode_utf8_lossy();
    let decoded_twice = percent_encoding::percent_decode_str(&decoded).decode_utf8_lossy();
    let required = [path, decoded.as_ref(), decoded_twice.as_ref()]
        .into_iter()
        .map(|path| path.strip_prefix(WEB_PREFIX).unwrap_or(path))
        .any(|path| {
            if matches!(
                path,
                "/api/auth/login" | "/api/auth/status" | "/api/auth/register" | "/api/version"
            ) {
                return false;
            }
            let read_only = method == Method::GET || method == Method::HEAD;
            !(read_only
                && (matches!(
                    path,
                    "/qwenpaw-avatar.gif"
                        | "/qwenpawBack.png"
                        | "/creator-logo.png"
                        | "/online.svg"
                        | "/qwenpaw.png"
                        | "/logo-dark.svg"
                        | "/logo-light.svg"
                ) || path.starts_with("/assets/")
                    || is_console_document(path)
                    || path == "/api/config/theme"
                    || path == "/api/settings/language"
                    || path == "/api/settings/upload-limit"
                    || path == "/api/frontend_plugin"
                    || path.starts_with("/api/frontend_plugin/")))
        });
    required
}

fn is_legacy_session_kernel(state: &GatewayState) -> bool {
    matches!(
        crate::platform::pinned_kernel_version(&state.app.core.var_dir).as_deref(),
        Some("2.3.0" | "2.2.2.post1")
    )
}

fn clear_mounted_pawapp_cookies(cookie: Option<&HeaderValue>, secure: bool) -> Response {
    let mut response = (
        StatusCode::NO_CONTENT,
        [(header::CACHE_CONTROL, "no-store")],
    )
        .into_response();
    let mut seen = HashSet::new();
    for pair in cookie
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .split(';')
    {
        let Some((name, _)) = pair.trim().split_once('=') else {
            continue;
        };
        let Some(hash) = name.strip_prefix("qwenpaw_app_") else {
            continue;
        };
        if hash.len() == 64
            && hash
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            && seen.insert(name)
        {
            let secure = if secure { "; Secure" } else { "" };
            let expired = format!(
                "{name}=; Max-Age=0; Path={WEB_PREFIX}/api/; HttpOnly; SameSite=Strict{secure}"
            );
            response.headers_mut().append(
                header::SET_COOKIE,
                HeaderValue::from_str(&expired).expect("validated ASCII cookie name"),
            );
        }
    }
    response
}

async fn verify_upstream_session(
    state: &GatewayState,
    port: u16,
    headers: &HeaderMap,
    native_base_path: bool,
) -> Result<(), StatusCode> {
    let verify_path = if native_base_path {
        format!("{WEB_PREFIX}/api/auth/verify")
    } else {
        "/api/auth/verify".to_owned()
    };
    let mut request = Request::get(format!("http://127.0.0.1:{port}{verify_path}"))
        .body(Body::empty())
        .map_err(|_| StatusCode::BAD_GATEWAY)?;
    let cookie = headers.get(header::COOKIE);
    let authorization = match super::unique_header(headers, header::AUTHORIZATION.as_str()) {
        Ok(Some(value))
            if value
                .strip_prefix("Bearer ")
                .is_some_and(|token| !token.trim().is_empty()) =>
        {
            Some(value)
        }
        Ok(None) => None,
        _ => return Err(StatusCode::UNAUTHORIZED),
    };
    if let Some(cookie) = cookie {
        request.headers_mut().insert(header::COOKIE, cookie.clone());
    }
    if let Some(authorization) = authorization {
        request.headers_mut().insert(
            header::AUTHORIZATION,
            HeaderValue::from_str(authorization).map_err(|_| StatusCode::UNAUTHORIZED)?,
        );
    }
    tokio::time::timeout(VERIFY_TIMEOUT, async {
        let response = state
            .web_client
            .request(request)
            .await
            .map_err(|_| StatusCode::BAD_GATEWAY)?;
        // Only a credential rejection is an authentication failure. Turning a
        // busy/broken verifier into 401 makes Console discard a valid token.
        match response.status() {
            StatusCode::OK => {}
            StatusCode::UNAUTHORIZED => return Err(StatusCode::UNAUTHORIZED),
            StatusCode::FORBIDDEN => return Err(StatusCode::FORBIDDEN),
            StatusCode::TOO_MANY_REQUESTS | StatusCode::SERVICE_UNAVAILABLE => {
                return Err(StatusCode::SERVICE_UNAVAILABLE);
            }
            _ => return Err(StatusCode::BAD_GATEWAY),
        }
        let body = Limited::new(response.into_body(), MAX_VERIFY_BYTES)
            .collect()
            .await
            .map_err(|_| StatusCode::BAD_GATEWAY)?
            .to_bytes();
        #[derive(serde::Deserialize)]
        struct VerifiedSession {
            valid: bool,
            username: String,
        }
        let session: VerifiedSession =
            serde_json::from_slice(&body).map_err(|_| StatusCode::BAD_GATEWAY)?;
        // Standard kernels use an exactly empty username to indicate disabled auth.
        let auth_disabled = session.username.is_empty();
        let named_user = !session.username.trim().is_empty();
        if session.valid && (auth_disabled || named_user) {
            Ok(())
        } else {
            Err(StatusCode::UNAUTHORIZED)
        }
    })
    .await
    .map_err(|_| StatusCode::GATEWAY_TIMEOUT)?
}

#[derive(Clone, Copy)]
enum RewriteKind {
    Html,
    JavaScript,
    Css,
}

pub(super) fn is_hashed_asset(path: &str) -> bool {
    let path = path.strip_prefix(WEB_PREFIX).unwrap_or(path);
    let Some(filename) = path.strip_prefix("/assets/") else {
        return false;
    };
    let Some((stem, extension)) = filename.rsplit_once('.') else {
        return false;
    };
    let bytes = stem.as_bytes();
    !filename.contains('/')
        && !extension.is_empty()
        && !extension.eq_ignore_ascii_case("html")
        && !extension.eq_ignore_ascii_case("htm")
        && extension.bytes().all(|b| b.is_ascii_alphanumeric())
        && bytes.len() > 9
        && bytes[bytes.len() - 9] == b'-'
        && bytes[bytes.len() - 8..]
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

fn is_rewritable_path(path: &str) -> bool {
    path == "/"
        || path.ends_with(".html")
        || path.ends_with(".js")
        || path.ends_with(".mjs")
        || path.ends_with(".css")
}

fn rewrite_kind(content_type: &str) -> Option<RewriteKind> {
    let mime = content_type
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    match mime.as_str() {
        "text/html" | "application/xhtml+xml" => Some(RewriteKind::Html),
        "text/javascript"
        | "application/javascript"
        | "text/ecmascript"
        | "application/ecmascript" => Some(RewriteKind::JavaScript),
        "text/css" => Some(RewriteKind::Css),
        _ => None,
    }
}

fn remove_rewrite_entity_headers(headers: &mut HeaderMap) {
    for name in [
        header::CONTENT_LENGTH,
        header::CONTENT_ENCODING,
        header::CONTENT_RANGE,
        header::ACCEPT_RANGES,
        header::ETAG,
    ] {
        headers.remove(name);
    }
    for name in ["content-md5", "digest", "content-digest", "repr-digest"] {
        headers.remove(name);
    }
}

fn rewrite_text(text: &str, kind: RewriteKind) -> String {
    match kind {
        RewriteKind::Html => rewrite_html(text),
        RewriteKind::JavaScript => rewrite_javascript(text),
        RewriteKind::Css => rewrite_css(text),
    }
}

fn rewrite_html(text: &str) -> String {
    let mut rewritten = rewrite_html_attributes(text);
    rewritten = rewritten.replace(
        r#""/api/version""#,
        &format!(r#""{WEB_PREFIX}/api/version""#),
    );
    inject_language(&rewritten)
}

fn inject_language(text: &str) -> String {
    let mut rewritten = text.to_owned();
    if !rewritten.contains("localStorage.setItem('language','zh')") {
        if let Some(index) = rewritten.find("<script") {
            rewritten.insert_str(index, LANGUAGE_INIT);
        } else if let Some(index) = rewritten.find("</head>") {
            rewritten.insert_str(index, LANGUAGE_INIT);
        }
    }
    rewritten
}

fn rewrite_html_attributes(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut ranges = Vec::new();
    let mut cursor = 0;
    while cursor < bytes.len() {
        let Some(relative) = bytes[cursor..].iter().position(|byte| *byte == b'<') else {
            break;
        };
        let start = cursor + relative;
        if bytes.get(start..start + 4) == Some(b"<!--") {
            let Some(end) = find_bytes(&bytes[start + 4..], b"-->") else {
                break;
            };
            cursor = start + 4 + end + 3;
            continue;
        }
        let Some(tag_end) = find_html_tag_end(bytes, start + 1) else {
            break;
        };
        let mut index = start + 1;
        let closing = bytes.get(index) == Some(&b'/');
        if closing {
            index += 1;
        }
        let tag_start = index;
        while index < tag_end && !bytes[index].is_ascii_whitespace() && bytes[index] != b'/' {
            index += 1;
        }
        let tag = &text[tag_start..index];
        while index < tag_end {
            while index < tag_end && (bytes[index].is_ascii_whitespace() || bytes[index] == b'/') {
                index += 1;
            }
            let name_start = index;
            while index < tag_end
                && !bytes[index].is_ascii_whitespace()
                && !matches!(bytes[index], b'=' | b'/' | b'>')
            {
                index += 1;
            }
            if name_start == index {
                index += 1;
                continue;
            }
            let name = &text[name_start..index];
            while index < tag_end && bytes[index].is_ascii_whitespace() {
                index += 1;
            }
            if index == tag_end || bytes[index] != b'=' {
                continue;
            }
            index += 1;
            while index < tag_end && bytes[index].is_ascii_whitespace() {
                index += 1;
            }
            let quote = bytes
                .get(index)
                .copied()
                .filter(|byte| matches!(byte, b'\'' | b'"'));
            if quote.is_some() {
                index += 1;
            }
            let value_start = index;
            while index < tag_end
                && if let Some(quote) = quote {
                    bytes[index] != quote
                } else {
                    !bytes[index].is_ascii_whitespace() && bytes[index] != b'>'
                }
            {
                index += 1;
            }
            let value_end = index;
            let value = &text[value_start..value_end];
            if matches!(
                name.to_ascii_lowercase().as_str(),
                "href" | "src" | "action" | "poster" | "data"
            ) && value.starts_with('/')
                && !value.starts_with("//")
                && !value.starts_with(WEB_PREFIX)
            {
                ranges.push((value_start, value_end));
            }
            if quote.is_some() && index < tag_end {
                index += 1;
            }
        }
        cursor = tag_end + 1;
        if !closing && (tag.eq_ignore_ascii_case("script") || tag.eq_ignore_ascii_case("style")) {
            let close = if tag.eq_ignore_ascii_case("script") {
                b"</script".as_slice()
            } else {
                b"</style".as_slice()
            };
            if let Some(relative) = find_ascii_case_insensitive(&bytes[cursor..], close) {
                cursor += relative;
            }
        }
    }

    let mut rewritten = String::with_capacity(text.len() + ranges.len() * WEB_PREFIX.len());
    let mut copied = 0;
    for (start, end) in ranges {
        rewritten.push_str(&text[copied..start]);
        rewritten.push_str(WEB_PREFIX);
        rewritten.push_str(&text[start..end]);
        copied = end;
    }
    rewritten.push_str(&text[copied..]);
    rewritten
}

fn find_html_tag_end(bytes: &[u8], start: usize) -> Option<usize> {
    let mut quote = None;
    for (index, byte) in bytes.iter().copied().enumerate().skip(start) {
        if let Some(active) = quote {
            if byte == active {
                quote = None;
            }
        } else if matches!(byte, b'\'' | b'"') {
            quote = Some(byte);
        } else if byte == b'>' {
            return Some(index);
        }
    }
    None
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn find_ascii_case_insensitive(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window.eq_ignore_ascii_case(needle))
}

fn rewrite_javascript(text: &str) -> String {
    let mut rewritten = text
        .replace(
            r#"function ce(e){const n="/api",o=e.startsWith("/")?e:`/${e}`;return`${n}${o}`}"#,
            r#"function ce(e){const n="/app/qwenpaw/web/api",o=e.startsWith("/")?e:`/${e}`;return`${n}${o}`}"#,
        )
        .replace(
            r#"function vE(){return"/api"}"#,
            r#"function vE(){return"/app/qwenpaw/web/api"}"#,
        )
        .replace(
            r#"const Ri=lP(),Yl="#,
            &format!(r#"const Ri="{WEB_PREFIX}",Yl="#),
        )
        .replace(
            r#"function Wa(e){return/^\/console(?:\/|$)/.test(e)?AA:void 0}"#,
            r#"function Wa(e){return/^\/app\/qwenpaw\/web\/console(?:\/|$)/.test(e)?"/app/qwenpaw/web/console":/^\/app\/qwenpaw\/web(?:\/|$)/.test(e)?"/app/qwenpaw/web":/^\/console(?:\/|$)/.test(e)?AA:void 0}"#,
        )
        .replace(
            r#"function Qa(e){return Ai&&(e===Ai||e.startsWith(`${Ai}/`))?Ai:void 0}"#,
            r#"function Qa(e){return /^\/app\/qwenpaw\/web(?:\/|$)/.test(e)?"/app/qwenpaw/web":Ai&&(e===Ai||e.startsWith(`${Ai}/`))?Ai:void 0}"#,
        )
        .replace(
            r#"window.location.assign("/login")"#,
            &format!(r#"window.location.assign("{WEB_PREFIX}/login")"#),
        )
        .replace(
            r#"window.location.href="/login""#,
            &format!(r#"window.location.href="{WEB_PREFIX}/login""#),
        )
        .replace(r#""/api/version""#, &format!(r#""{WEB_PREFIX}/api/version""#));
    for asset in [
        "logo-dark.svg",
        "logo-light.svg",
        "qwenpaw-avatar.gif",
        "qwenpaw.png",
    ] {
        rewritten = rewritten.replace(
            &format!("\"/{asset}\""),
            &format!("\"{WEB_PREFIX}/{asset}\""),
        );
    }
    for variable in ["i", "w"] {
        rewritten = rewritten.replace(
            &format!("`/${{{variable}?\"logo-dark.svg\":\"logo-light.svg\"}}`"),
            &format!("`{WEB_PREFIX}/${{{variable}?\"logo-dark.svg\":\"logo-light.svg\"}}`"),
        );
    }
    rewritten = rewritten
        .replace(
            r#"`/${H?"logo-dark.svg":"logo-light.svg"}`"#,
            &format!(r#"`{WEB_PREFIX}/${{H?"logo-dark.svg":"logo-light.svg"}}`"#),
        )
        .replace(r#""/api""#, &format!(r#""{WEB_PREFIX}/api""#))
        .replace(r#"'/api'"#, &format!(r#"'{WEB_PREFIX}/api'"#));
    rewritten = rewrite_quoted_asset_prefix(&rewritten, "/api/", &format!("{WEB_PREFIX}/api/"));
    for quote in ["\"", "'"] {
        rewritten = rewritten.replace(
            &format!("startsWith({quote}{WEB_PREFIX}/api/frontend_plugin/{quote})"),
            &format!("startsWith({quote}/api/frontend_plugin/{quote})"),
        );
    }
    rewritten =
        rewrite_quoted_asset_prefix(&rewritten, "/assets/", &format!("{WEB_PREFIX}/assets/"));
    rewrite_vite_dependency_assets(&rewritten)
}

fn rewrite_quoted_asset_prefix(text: &str, prefix: &str, replacement: &str) -> String {
    let mut rewritten = text.to_owned();
    for quote in ["\"", "'", "`"] {
        rewritten = rewritten.replace(
            &format!("{quote}{prefix}"),
            &format!("{quote}{replacement}"),
        );
    }
    rewritten
}

fn rewrite_vite_dependency_assets(text: &str) -> String {
    let marker = "m.f||(m.f=[";
    let Some(dependencies_start) = text.find(marker).map(|index| index + marker.len()) else {
        return text.to_owned();
    };
    let Some(dependencies_end) = text[dependencies_start..]
        .find("])))=>i.map(i=>d[i])")
        .map(|index| dependencies_start + index)
    else {
        return text.to_owned();
    };

    let dependencies = rewrite_quoted_asset_prefix(
        &text[dependencies_start..dependencies_end],
        "assets/",
        &format!("{}/assets/", WEB_PREFIX.trim_start_matches('/')),
    );
    let mut rewritten = String::with_capacity(text.len() + dependencies.len());
    rewritten.push_str(&text[..dependencies_start]);
    rewritten.push_str(&dependencies);
    rewritten.push_str(&text[dependencies_end..]);
    rewritten
}

fn rewrite_css(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut ranges = Vec::new();
    let mut cursor = 0;
    while cursor + 4 <= bytes.len() {
        let Some(relative) = find_ascii_case_insensitive(&bytes[cursor..], b"url(") else {
            break;
        };
        let open = cursor + relative;
        let mut index = open + 4;
        while index < bytes.len() && bytes[index].is_ascii_whitespace() {
            index += 1;
        }
        let quote = bytes
            .get(index)
            .copied()
            .filter(|byte| matches!(byte, b'\'' | b'"'));
        if quote.is_some() {
            index += 1;
        }
        let value_start = index;
        while index < bytes.len()
            && if let Some(quote) = quote {
                bytes[index] != quote
            } else {
                bytes[index] != b')'
            }
        {
            index += 1;
        }
        let value_end = index;
        let value = &text[value_start..value_end];
        if value.starts_with('/') && !value.starts_with("//") && !value.starts_with(WEB_PREFIX) {
            ranges.push((value_start, value_end));
        }
        let Some(close) = bytes[index..].iter().position(|byte| *byte == b')') else {
            break;
        };
        cursor = index + close + 1;
    }

    let mut rewritten = String::with_capacity(text.len() + ranges.len() * WEB_PREFIX.len());
    let mut copied = 0;
    for (start, end) in ranges {
        rewritten.push_str(&text[copied..start]);
        rewritten.push_str(WEB_PREFIX);
        rewritten.push_str(&text[start..end]);
        copied = end;
    }
    rewritten.push_str(&text[copied..]);
    rewritten
}

fn forwarded_host(headers: &HeaderMap, secure: bool) -> Result<String, StatusCode> {
    let proto = if secure { "https" } else { "http" };
    let host = match super::unique_header(headers, "x-forwarded-host")
        .map_err(|_| StatusCode::BAD_REQUEST)?
    {
        Some(host) => host,
        None => super::unique_header(headers, header::HOST.as_str())
            .map_err(|_| StatusCode::BAD_REQUEST)?
            .unwrap_or("localhost"),
    };
    if super::parse_forwarded_origin(proto, host).is_none() {
        return Err(StatusCode::BAD_REQUEST);
    }
    Ok(host.to_owned())
}

fn normalize_client_ip(value: &str) -> Option<HeaderValue> {
    let ip: std::net::IpAddr = value.parse().ok()?;
    HeaderValue::from_str(&ip.to_string()).ok()
}

fn request_headers(
    source: &HeaderMap,
    secure: bool,
    forwarded_host: &str,
    forwarded_prefix: &str,
    client_ip: Option<&str>,
) -> Result<HeaderMap, StatusCode> {
    let mut headers = source.clone();
    let connection_headers = connection_headers(&headers);
    let remove: Vec<_> = headers
        .keys()
        .filter(|name| {
            is_hop_by_hop(name, &connection_headers)
                || name.as_str() == "host"
                || name.as_str() == "content-length"
                || name.as_str() == "expect"
                || name.as_str() == "forwarded"
                || name.as_str() == "x-csrf-token"
                || name.as_str() == "x-supervisor-token"
                || name.as_str().starts_with("x-fnos-entry-")
                || name.as_str() == "x-fnos-managed-client-ip"
                || name.as_str().starts_with("x-trim-")
                || name.as_str().starts_with("x-forwarded-")
        })
        .cloned()
        .collect();
    for name in remove {
        headers.remove(name);
    }
    filter_request_cookies(&mut headers)?;

    headers.insert(
        "x-forwarded-host",
        HeaderValue::from_str(forwarded_host).map_err(|_| StatusCode::BAD_REQUEST)?,
    );
    if let Some(client_ip) = client_ip {
        let value = normalize_client_ip(client_ip).ok_or(StatusCode::BAD_REQUEST)?;
        headers.insert("x-forwarded-for", value);
    }
    headers.insert(
        "x-forwarded-proto",
        HeaderValue::from_static(if secure { "https" } else { "http" }),
    );
    headers.insert(
        "x-forwarded-prefix",
        HeaderValue::from_str(forwarded_prefix).map_err(|_| StatusCode::BAD_REQUEST)?,
    );
    Ok(headers)
}

fn filter_request_cookies(headers: &mut HeaderMap) -> Result<(), StatusCode> {
    let mut cookies = Vec::new();
    for value in headers.get_all(header::COOKIE) {
        let value = value.to_str().map_err(|_| StatusCode::BAD_REQUEST)?;
        cookies.extend(value.split(';').map(|cookie| cookie.trim().to_owned()));
    }
    headers.remove(header::COOKIE);
    let retained: Vec<_> = cookies
        .into_iter()
        .filter(|cookie| {
            let name = cookie
                .split_once('=')
                .map_or(cookie.as_str(), |(name, _)| name.trim());
            !is_internal_cookie(name)
        })
        .collect();
    if !retained.is_empty() {
        headers.insert(
            header::COOKIE,
            HeaderValue::from_str(&retained.join("; ")).map_err(|_| StatusCode::BAD_REQUEST)?,
        );
    }
    Ok(())
}

fn response_headers(source: &HeaderMap, rewrite_paths: bool, secure_preview: bool) -> HeaderMap {
    let connection_headers = connection_headers(source);
    let mut headers = HeaderMap::new();
    for (name, value) in source {
        if is_hop_by_hop(name, &connection_headers)
            || name == "forwarded"
            || name == "x-supervisor-token"
            || name == "x-csrf-token"
            || name.as_str().starts_with("x-fnos-entry-")
            || name.as_str().starts_with("x-trim-")
            || name.as_str().starts_with("x-forwarded-")
        {
            continue;
        }
        if name == header::SET_COOKIE {
            if let Some(value) = rewrite_set_cookie(value, rewrite_paths, secure_preview) {
                headers.append(name.clone(), value);
            }
        } else if name == header::LOCATION {
            headers.append(name.clone(), rewrite_location(value, rewrite_paths));
        } else {
            headers.append(name.clone(), value.clone());
        }
    }
    headers
}

fn rewrite_location(value: &HeaderValue, rewrite_path: bool) -> HeaderValue {
    let Ok(location) = value.to_str() else {
        return value.clone();
    };
    if !rewrite_path
        || !location.starts_with('/')
        || location.starts_with("//")
        || location.strip_prefix(WEB_PREFIX).is_some_and(|tail| {
            tail.is_empty()
                || tail.starts_with('/')
                || tail.starts_with('?')
                || tail.starts_with('#')
        })
    {
        return value.clone();
    }
    HeaderValue::from_str(&format!("{WEB_PREFIX}{location}")).unwrap_or_else(|_| value.clone())
}

fn rewrite_set_cookie(
    value: &HeaderValue,
    rewrite_path: bool,
    secure_preview: bool,
) -> Option<HeaderValue> {
    let input = value.to_str().ok()?;
    let cookie = input.split(';').next()?.trim();
    let name = cookie.split_once('=')?.0.trim();
    if is_internal_cookie(name) {
        return None;
    }

    let mut output = String::new();
    let mut attributes = input.split(';');
    output.push_str(attributes.next()?.trim());
    for attribute in attributes {
        let attribute = attribute.trim();
        if let Some((name, path)) = attribute.split_once('=') {
            if rewrite_path
                && name.trim().eq_ignore_ascii_case("path")
                && path.trim().starts_with('/')
            {
                let path = path.trim();
                output.push_str("; Path=");
                if path == WEB_PREFIX || path.starts_with(&format!("{WEB_PREFIX}/")) {
                    output.push_str(path);
                } else {
                    output.push_str(WEB_PREFIX);
                    output.push_str(path);
                }
                continue;
            }
        }
        output.push_str("; ");
        output.push_str(attribute);
    }
    if secure_preview
        && name == "qwenpaw_preview"
        && !input
            .split(';')
            .skip(1)
            .any(|attr| attr.trim().eq_ignore_ascii_case("secure"))
    {
        output.push_str("; Secure");
    }
    HeaderValue::from_str(&output).ok()
}

fn is_internal_cookie(name: &str) -> bool {
    name.strip_prefix("__Host-")
        .unwrap_or(name)
        .starts_with("qwenpaw-proxy-")
        || matches!(
            name,
            "qwenpaw_csrf"
                | "__Host-qwenpaw_csrf"
                | "supervisor-token"
                | "supervisor_token"
                | "ost"
        )
}

fn connection_headers(headers: &HeaderMap) -> HashSet<HeaderName> {
    headers
        .get_all(header::CONNECTION)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .filter_map(|value| HeaderName::from_bytes(value.trim().as_bytes()).ok())
        .collect()
}

fn is_hop_by_hop(name: &HeaderName, connection_headers: &HashSet<HeaderName>) -> bool {
    connection_headers.contains(name)
        || matches!(
            name.as_str(),
            "connection"
                | "keep-alive"
                | "proxy-authenticate"
                | "proxy-authorization"
                | "proxy-connection"
                | "te"
                | "trailer"
                | "transfer-encoding"
                | "upgrade"
                | "http2-settings"
        )
}

pub(super) fn validate_path(path: &str) -> Result<(), StatusCode> {
    if path.is_empty()
        || !path.starts_with('/')
        || path.len() > 8 * 1024
        || path.contains(['\\', '\0', '#'])
    {
        return Err(StatusCode::BAD_REQUEST);
    }
    let preview = path
        .strip_prefix(WEB_PREFIX)
        .unwrap_or(path)
        .starts_with("/api/files/preview/");
    let mut decoded = path.to_owned();
    for depth in 0..=2 {
        // In a decoded preview filename, '#' and '%' are data, not URL syntax.
        if depth == 0 || !preview {
            let bytes = decoded.as_bytes();
            for (offset, byte) in bytes.iter().enumerate() {
                if *byte == b'%'
                    && !bytes
                        .get(offset + 1..offset + 3)
                        .is_some_and(|digits| digits.iter().all(u8::is_ascii_hexdigit))
                {
                    return Err(StatusCode::BAD_REQUEST);
                }
            }
            if decoded.contains('#') {
                return Err(StatusCode::BAD_REQUEST);
            }
        }
        if decoded.contains(['\\', '\0'])
            || decoded[1..].contains("//")
            || decoded.split('/').any(|part| matches!(part, "." | ".."))
        {
            return Err(StatusCode::BAD_REQUEST);
        }
        decoded = percent_encoding::percent_decode_str(&decoded)
            .decode_utf8_lossy()
            .into_owned();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn managed_client_ip_is_replaced_not_forwarded_from_the_browser() {
        let mut headers = HeaderMap::new();
        headers.insert(
            "x-fnos-managed-client-ip",
            HeaderValue::from_static("192.0.2.1"),
        );
        headers.insert("x-forwarded-for", HeaderValue::from_static("192.0.2.1"));
        let headers = request_headers(
            &headers,
            false,
            "nas.example.test",
            WEB_PREFIX,
            Some("203.0.113.9"),
        )
        .unwrap();
        assert_eq!(headers["x-forwarded-for"], "203.0.113.9");
        assert!(!headers.contains_key("x-fnos-managed-client-ip"));
        assert!(request_headers(
            &HeaderMap::new(),
            false,
            "nas.example.test",
            WEB_PREFIX,
            Some("invalid")
        )
        .is_err());
    }

    #[test]
    fn upstream_auth_is_fail_closed_outside_explicit_public_routes() {
        for (method, path) in [
            (Method::POST, "/crons/jobs"),
            (Method::DELETE, "/crons/jobs/job-1"),
            (Method::GET, "/crons/jobs"),
            (Method::POST, "/app/qwenpaw/web/crons/jobs"),
            (Method::POST, "/%63rons/jobs"),
            (Method::GET, "/api/settings/channels"),
            (Method::GET, "/unknown"),
            (Method::GET, "/settings-not-a-page"),
            (Method::GET, "/qwenpaw.png/private"),
            (Method::GET, "/qwenpaw-avatar.gif.bak"),
            (Method::POST, "/settings/channels"),
            (Method::POST, "/chat/session-1"),
            (Method::POST, "/qwenpaw.png"),
            (Method::GET, "/%2561pi/settings/channels"),
            (Method::GET, "/%73ettings/channels"),
        ] {
            assert!(
                requires_upstream_auth(path, &method),
                "must authenticate {method} {path}"
            );
        }
        for (method, path) in [
            (Method::OPTIONS, "/crons/jobs"),
            (Method::GET, "/"),
            (Method::GET, "/login"),
            (Method::HEAD, "/assets/index.js"),
            (Method::GET, "/online.svg"),
            (Method::GET, "/qwenpaw.png"),
            (Method::GET, "/logo-dark.svg"),
            (Method::GET, "/logo-light.svg"),
            (Method::GET, "/qwenpaw-avatar.gif"),
            (Method::GET, "/qwenpawBack.png"),
            (Method::GET, "/creator-logo.png"),
            (Method::GET, "/index.html"),
            (Method::GET, "/chat/session-1"),
            (Method::GET, "/settings/channels"),
            (Method::HEAD, "/settings/models"),
            (Method::GET, "/backups"),
            (Method::GET, "/app/qwenpaw/web/settings/channels"),
            (Method::POST, "/api/auth/login"),
            (Method::GET, "/api/auth/status"),
            (Method::GET, "/api/config/theme"),
            (Method::GET, "/api/frontend_plugin/plugin-1"),
        ] {
            assert!(
                !requires_upstream_auth(path, &method),
                "must keep {method} {path} public"
            );
        }
    }

    #[test]
    fn console_public_reads_match_all_shipping_auth_payloads() {
        for source in [
            include_str!("../../../patches/qwenpaw-2.3.0.post1-base-path/payload/app/auth.py"),
            include_str!("../../../patches/qwenpaw-2.3.1-base-path/payload/app/auth.py"),
            include_str!("../../../patches/qwenpaw-2.3.1.post1-base-path/payload/app/auth.py"),
        ] {
            let paths = source
                .split("_CONSOLE_PUBLIC_PATHS:")
                .nth(1)
                .unwrap()
                .split("})")
                .next()
                .unwrap();
            for path in paths.split('"').skip(1).step_by(2) {
                for method in [Method::GET, Method::HEAD] {
                    assert!(!requires_upstream_auth(path, &method), "{method} {path}");
                }
                assert!(requires_upstream_auth(path, &Method::POST), "POST {path}");
            }
        }
        for path in [
            "/apps/fixture-app",
            "/console/deep",
            "/chat/session-1",
            "/settings/models",
        ] {
            assert!(!requires_upstream_auth(path, &Method::GET), "{path}");
            assert!(requires_upstream_auth(path, &Method::POST), "{path}");
        }
        for path in [
            "/apps/fixture-app/private",
            "/models/private",
            "/api/hub/admin",
        ] {
            assert!(requires_upstream_auth(path, &Method::GET), "{path}");
        }
    }

    #[test]
    fn javascript_rewrites_root_assets_for_all_quote_forms_without_touching_other_paths() {
        let source = r#"const a="/assets/entry.js",b='/assets/login.js',c=`/assets/ui.css`,d="/app/qwenpaw/web/assets/prefixed.js",e="/login",f=`/${w?"logo-dark.svg":"logo-light.svg"}`,g=`/${i?"logo-dark.svg":"logo-light.svg"}`,h=`/${H?"logo-dark.svg":"logo-light.svg"}`;"#;
        let rewritten = rewrite_javascript(source);

        for expected in [
            r#""/app/qwenpaw/web/assets/entry.js""#,
            "'/app/qwenpaw/web/assets/login.js'",
            "`/app/qwenpaw/web/assets/ui.css`",
            r#""/app/qwenpaw/web/assets/prefixed.js""#,
            r#""/login""#,
            r#"`/app/qwenpaw/web/${w?"logo-dark.svg":"logo-light.svg"}`"#,
            r#"`/app/qwenpaw/web/${i?"logo-dark.svg":"logo-light.svg"}`"#,
            r#"`/app/qwenpaw/web/${H?"logo-dark.svg":"logo-light.svg"}`"#,
        ] {
            assert!(rewritten.contains(expected), "missing {expected}");
        }
        assert!(!rewritten.contains("/app/qwenpaw/web/app/qwenpaw/web/assets/"));
        assert_eq!(rewrite_javascript(&rewritten), rewritten);
    }

    #[test]
    fn javascript_rewrites_qwenpaw_230_login_logo_expression_from_wheel() {
        let source = include_str!("testdata/qwenpaw-2.3.0-login-logo.js").trim_end();
        let rewritten = rewrite_javascript(source);

        assert_eq!(
            rewritten,
            r#"e.jsx("img",{src:`/app/qwenpaw/web/${H?"logo-dark.svg":"logo-light.svg"}`,alt:"QwenPaw",style:{height:48,marginBottom:12}})"#
        );
        let other_identifier = r#"`/${Q?"logo-dark.svg":"logo-light.svg"}`"#;
        assert_eq!(rewrite_javascript(other_identifier), other_identifier);
    }

    #[test]
    fn javascript_preserves_frontend_plugin_icon_url_comparison() {
        let source = r#"const local=t==null?void 0:t.startsWith("/api/frontend_plugin/");"#;
        let rewritten = rewrite_javascript(source);

        assert!(rewritten.contains(r#"t.startsWith("/api/frontend_plugin/")"#));
        assert!(!rewritten.contains(r#"t.startsWith("/app/qwenpaw/web/api/frontend_plugin/")"#));
        assert_eq!(rewrite_javascript(&rewritten), rewritten);
    }

    #[test]
    fn mounted_responses_rewrite_only_upstream_root_locations() {
        for (input, expected) in [
            (
                "/login?next=%2Fconsole#form",
                "/app/qwenpaw/web/login?next=%2Fconsole#form",
            ),
            ("/api/models/", "/app/qwenpaw/web/api/models/"),
            ("/app/qwenpaw/web/login", "/app/qwenpaw/web/login"),
            ("/app/qwenpaw/web?x=1#top", "/app/qwenpaw/web?x=1#top"),
            ("//cdn.example/login", "//cdn.example/login"),
            ("https://example.com/login", "https://example.com/login"),
            ("login", "login"),
        ] {
            let mut source = HeaderMap::new();
            source.insert(header::LOCATION, HeaderValue::from_str(input).unwrap());
            let mounted = response_headers(&source, true, false);
            assert_eq!(mounted[header::LOCATION], expected, "{input}");
            let root = response_headers(&source, false, false);
            assert_eq!(root[header::LOCATION], input, "{input}");
        }
    }

    #[test]
    fn javascript_rewrites_concatenated_api_prefix_for_auth_status() {
        let source = r#"const endpoint = "/api" + "/auth/status";"#;
        let rewritten = rewrite_javascript(source);

        assert_eq!(
            rewritten,
            r#"const endpoint = "/app/qwenpaw/web/api" + "/auth/status";"#
        );
        assert_eq!(rewrite_javascript(&rewritten), rewritten);
    }

    #[test]
    fn javascript_preserves_gateway_basename_for_upstream_router() {
        let source = r#"function Qa(e){return Ai&&(e===Ai||e.startsWith(`${Ai}/`))?Ai:void 0}"#;
        let rewritten = rewrite_javascript(source);
        assert!(rewritten
            .contains(r#"return /^\/app\/qwenpaw\/web(?:\/|$)/.test(e)?"/app/qwenpaw/web":Ai&&"#));
        assert_eq!(rewrite_javascript(&rewritten), rewritten);
    }

    #[test]
    fn javascript_rewrites_qwenpaw_230_router_basename() {
        let source = r#"function lP(e){const t="/console".replace(/^\/+|\/+$/g,"");return t?`/${t}`:""}const Ri=lP(),Yl="osPawAppId";function or(e){return Ri&&(e===Ri||e.startsWith(`${Ri}/`))?Ri:void 0}function zo(e,t){return`${or(e)??""}${t}`}const openSession=e=>zo(location.pathname,`/chat/${encodeURIComponent(e.id)}`);"#;
        let rewritten = rewrite_javascript(source);

        assert!(rewritten.contains(r#"const Ri="/app/qwenpaw/web",Yl="osPawAppId""#));
        assert!(rewritten
            .contains(r#"function or(e){return Ri&&(e===Ri||e.startsWith(`${Ri}/`))?Ri:void 0}"#));
        assert!(rewritten.contains(r#"zo(location.pathname,`/chat/${encodeURIComponent(e.id)}`)"#));
        assert_eq!(rewrite_javascript(&rewritten), rewritten);
    }

    #[test]
    fn immutable_cache_is_limited_to_hashed_asset_files() {
        for path in [
            "/assets/index-opcB8AGu.js",
            "/assets/ui-vendor-UcHCQ9Ai.css",
            "/assets/KaTeX_AMS-Regular-BQhdFMY1.woff2",
        ] {
            assert!(is_hashed_asset(path), "must cache {path}");
        }
        for path in [
            "/",
            "/login",
            "/api/status",
            "/assets/index.js",
            "/assets/nested/index-opcB8AGu.js",
            "/assets/index-opcB8AGu.js/extra",
            "/assets/short-abc.js",
        ] {
            assert!(!is_hashed_asset(path), "must not cache {path}");
        }
    }

    #[test]
    fn vite_dependencies_keep_relative_mount_paths_for_the_preload_loader() {
        let sample = include_str!("testdata/qwenpaw-2.2.2.post1-entry.js").replace(
            r#""assets/ui-vendor-UcHCQ9Ai.css""#,
            r#""assets/ui-vendor-UcHCQ9Ai.css","/assets/root-only.js","/app/qwenpaw/web/assets/already-prefixed.css""#,
        );
        let rewritten = rewrite_javascript(&sample);

        for expected in [
            r#""app/qwenpaw/web/assets/index-BIY47dPN.js""#,
            r#""app/qwenpaw/web/assets/ui-vendor-UcHCQ9Ai.css""#,
            r#""/app/qwenpaw/web/assets/root-only.js""#,
            r#""/app/qwenpaw/web/assets/already-prefixed.css""#,
        ] {
            assert!(rewritten.contains(expected), "missing {expected}");
        }
        for unexpected in [
            r#""assets/index-BIY47dPN.js""#,
            r#""assets/ui-vendor-UcHCQ9Ai.css""#,
            "/app/qwenpaw/web/app/qwenpaw/web/assets/",
            "//app/qwenpaw/web/assets/",
        ] {
            assert!(!rewritten.contains(unexpected), "unexpected {unexpected}");
        }
        let dependency = "app/qwenpaw/web/assets/ui-vendor-UcHCQ9Ai.css";
        let preload_url = format!("/{dependency}");
        assert_eq!(
            preload_url,
            "/app/qwenpaw/web/assets/ui-vendor-UcHCQ9Ai.css"
        );
        assert!(!preload_url.starts_with("//app/"));
        assert_eq!(rewrite_javascript(&rewritten), rewritten);
    }
}
