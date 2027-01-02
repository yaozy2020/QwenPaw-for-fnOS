use crate::kernel::KernelManager;
use axum::{
    body::Body,
    http::{Request, Response, StatusCode},
};
use hyper::body::Incoming;
use hyper_util::rt::TokioIo;
use std::{
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    time::Duration,
};

pub const RECORD: &str = "entry-login-default.v1";
const INIT_TOKEN_FILE: &str = "fnos-init-token";

fn read_init_token(var_dir: &Path) -> std::io::Result<String> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let path = var_dir.join(INIT_TOKEN_FILE);
    let contents = std::fs::read_to_string(&path)?;
    let metadata = std::fs::symlink_metadata(&path)?;
    let token = contents.trim();
    if metadata.is_file()
        && !metadata.file_type().is_symlink()
        && metadata.uid() == unsafe { libc::geteuid() }
        && metadata.permissions().mode() & 0o777 == 0o600
        && token.len() == 64
        && token.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return Ok(token.to_owned());
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::InvalidData,
        "初始化密钥文件无效",
    ))
}

pub fn existing_init_token(var_dir: &Path) -> Result<String, String> {
    read_init_token(var_dir).map_err(|error| error.to_string())
}

pub fn ensure_init_token(var_dir: &Path) -> Result<String, String> {
    use ring::rand::SecureRandom;
    match read_init_token(var_dir) {
        Ok(token) => return Ok(token),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.to_string()),
    }
    let mut random = [0u8; 32];
    ring::rand::SystemRandom::new()
        .fill(&mut random)
        .map_err(|_| "无法生成初始化密钥".to_string())?;
    let token: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
    let path = var_dir.join(INIT_TOKEN_FILE);
    crate::install::atomic_write_0600(&path.to_string_lossy(), &token)
        .map_err(|error| error.to_string())?;
    Ok(token)
}

pub fn path(pid_file: &Path) -> PathBuf {
    pid_file.with_file_name(RECORD)
}

pub fn selected(path: &Path) -> std::io::Result<bool> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

pub async fn send(
    kernel: &KernelManager,
    mut req: Request<Body>,
) -> Result<Response<Incoming>, StatusCode> {
    let unavailable = StatusCode::SERVICE_UNAVAILABLE;
    let identity = kernel.entry_identity().ok_or(unavailable)?;
    let uid = unsafe { libc::geteuid() };
    let name = format!("\0qwenpaw.entry.v2.{uid}.{}", identity.pid);
    let stream = tokio::time::timeout(
        Duration::from_secs(2),
        tokio::net::UnixStream::connect(Path::new(std::ffi::OsStr::from_bytes(name.as_bytes()))),
    )
    .await
    .map_err(|_| unavailable)?
    .map_err(|_| unavailable)?;
    let peer = stream.peer_cred().map_err(|_| unavailable)?;
    if peer.pid() != Some(identity.pid)
        || peer.uid() != uid
        || !matches!(
            crate::procfs::identity_status(identity),
            crate::procfs::IdentityStatus::Alive
        )
    {
        return Err(unavailable);
    }
    let target = req
        .uri()
        .path_and_query()
        .ok_or(StatusCode::BAD_REQUEST)?
        .as_str()
        .parse()
        .map_err(|_| StatusCode::BAD_REQUEST)?;
    *req.uri_mut() = target;
    req.headers_mut().insert(
        axum::http::header::HOST,
        axum::http::HeaderValue::from_static("localhost"),
    );
    let (mut client, conn) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
        .await
        .map_err(|_| unavailable)?;
    tokio::spawn(async move {
        let _ = conn.await;
    });
    client
        .send_request(req)
        .await
        .map_err(|_| StatusCode::BAD_GATEWAY)
}

const HISTORICAL_ENTRY_SETS: [[&str; 3]; 9] = [
    [
        "d8d710885d84d0f1ed2361285e9ef280c206f72923fd5e338ef2469d378d72f1",
        "7abdfa4401e91c9c71c86210e7ac097c70f4b7e3e849c1ab888a00edbbe924b6",
        "489b2445d8d5478beced6b3d044ee86095c7d0386ea808b5d8bf417c040587c5",
    ],
    [
        "5ed9d389b6188228e5b7f2ed4d35cd695160a626a3c52dddc47c607ef5ab0ca8",
        "d8d3d1e3d81805e75b4adfd2fbc619429b95fc33679d0225d5b5d2885c603fbc",
        "dfda165a95465b7eafaf2812474c58e1ce83f4791f6e2d040e935770642801e3",
    ],
    [
        "5ed9d389b6188228e5b7f2ed4d35cd695160a626a3c52dddc47c607ef5ab0ca8",
        "d8d3d1e3d81805e75b4adfd2fbc619429b95fc33679d0225d5b5d2885c603fbc",
        "b3200febdfa5ba1140afc9bcba4f52c8c221b6bee838b912772e336bbffdcce7",
    ],
    [
        "d8d710885d84d0f1ed2361285e9ef280c206f72923fd5e338ef2469d378d72f1",
        "b4f0cd75786a5abeb36597d524b939545f95a81c6bce9f45b523fd6f77bde164",
        "489b2445d8d5478beced6b3d044ee86095c7d0386ea808b5d8bf417c040587c5",
    ],
    [
        "5ed9d389b6188228e5b7f2ed4d35cd695160a626a3c52dddc47c607ef5ab0ca8",
        "d8d3d1e3d81805e75b4adfd2fbc619429b95fc33679d0225d5b5d2885c603fbc",
        "014b5ae7db41d3226658a1c09705ecb39960574aa95a83eef813b30e85ef05c9",
    ],
    [
        "5ed9d389b6188228e5b7f2ed4d35cd695160a626a3c52dddc47c607ef5ab0ca8",
        "c7a9ada87cd5a0170e805afcad2d1d6d2dd187456a969db3a8e2e792c972bb85",
        "014b5ae7db41d3226658a1c09705ecb39960574aa95a83eef813b30e85ef05c9",
    ],
    [
        "d8d710885d84d0f1ed2361285e9ef280c206f72923fd5e338ef2469d378d72f1",
        "d8d3d1e3d81805e75b4adfd2fbc619429b95fc33679d0225d5b5d2885c603fbc",
        "014b5ae7db41d3226658a1c09705ecb39960574aa95a83eef813b30e85ef05c9",
    ],
    [
        "d8d710885d84d0f1ed2361285e9ef280c206f72923fd5e338ef2469d378d72f1",
        "c7a9ada87cd5a0170e805afcad2d1d6d2dd187456a969db3a8e2e792c972bb85",
        "014b5ae7db41d3226658a1c09705ecb39960574aa95a83eef813b30e85ef05c9",
    ],
    [
        "5ed9d389b6188228e5b7f2ed4d35cd695160a626a3c52dddc47c607ef5ab0ca8",
        "d8d3d1e3d81805e75b4adfd2fbc619429b95fc33679d0225d5b5d2885c603fbc",
        "bab997562a83d0633cdfbe1c49c0a01abadbcc665a2fb390ace6a85c58b9f362",
    ],
];

fn sha256_hex(bytes: &[u8]) -> String {
    ring::digest::digest(&ring::digest::SHA256, bytes)
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn historical_entry_set(digests: &[String; 3]) -> bool {
    HISTORICAL_ENTRY_SETS.iter().any(|expected| {
        digests[0] == expected[0] && digests[1] == expected[1] && digests[2] == expected[2]
    })
}

pub(crate) fn check_required(record: &Path, venv: &Path) -> Result<(), String> {
    if selected(record).map_err(|e| format!("无法确认入口鉴权状态: {e}"))? && !compatible(venv)
    {
        return Err("当前内核不支持已迁移的入口鉴权，请修复适配版本后重试".into());
    }
    Ok(())
}

pub fn compatible(venv: &Path) -> bool {
    let Ok(package) = crate::install::base_path_patch::python_package(venv) else {
        return false;
    };
    compatible_package(&package)
}

pub(crate) fn compatible_package(package: &Path) -> bool {
    let app = package.join("app");
    if !app.symlink_metadata().is_ok_and(|meta| meta.is_dir()) {
        return false;
    }
    let versions = [
        [
            include_bytes!("../../patches/qwenpaw-2.3.1.post1-base-path/payload/app/fnos_entry.py")
                .as_slice(),
            include_bytes!("../../patches/qwenpaw-2.3.1.post1-base-path/payload/app/auth.py")
                .as_slice(),
            include_bytes!("../../patches/qwenpaw-2.3.1.post1-base-path/payload/app/_app.py")
                .as_slice(),
        ],
        [
            include_bytes!("../../patches/qwenpaw-2.3.0.post1-base-path/payload/app/fnos_entry.py")
                .as_slice(),
            include_bytes!("../../patches/qwenpaw-2.3.0.post1-base-path/payload/app/auth.py")
                .as_slice(),
            include_bytes!("../../patches/qwenpaw-2.3.0.post1-base-path/payload/app/_app.py")
                .as_slice(),
        ],
        [
            include_bytes!("../../patches/qwenpaw-2.3.1-base-path/payload/app/fnos_entry.py")
                .as_slice(),
            include_bytes!("../../patches/qwenpaw-2.3.1-base-path/payload/app/auth.py").as_slice(),
            include_bytes!("../../patches/qwenpaw-2.3.1-base-path/payload/app/_app.py").as_slice(),
        ],
    ];
    let files = ["fnos_entry.py", "auth.py", "_app.py"].map(|name| {
        crate::install::base_path_patch::read_regular(&app.join(name), 2 * 1024 * 1024)
    });
    if versions.iter().any(|expected| {
        files.iter().zip(expected).all(|(actual, bytes)| {
            actual
                .as_ref()
                .is_ok_and(|actual| actual.as_slice() == *bytes)
        })
    }) {
        return true;
    }
    // Digests only recognize complete sets already installed by earlier builds
    // (including removed beta payloads); they never select or install a payload.
    let [Ok(entry), Ok(auth), Ok(app)] = &files else {
        return false;
    };
    historical_entry_set(&[sha256_hex(entry), sha256_hex(auth), sha256_hex(app)])
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    v: u8,
    instance: String,
    owner: String,
}

pub async fn bind_after_login(
    core: &crate::management::ManagementCore,
    body: &[u8],
) -> Result<(), &'static str> {
    #[derive(serde::Deserialize)]
    struct LoginResponse {
        token: String,
    }
    let LoginResponse { token } = serde_json::from_slice(body).map_err(|_| "登录响应无效")?;
    if token.is_empty() || token.len() > 4096 || !token.is_ascii() {
        return Err("无效的原生会话");
    }
    let _operation = core.begin_operation().map_err(|_| "管理服务忙或正在恢复")?;
    let kernel = &core.kernel;
    let record = kernel.entry_record();
    if selected(&record).map_err(|_| "无法确认入口绑定状态")? {
        return Ok(());
    }
    if !kernel.supports_native_proxy() {
        return Err("内核私有通道不可用");
    }
    let owner = tokio::time::timeout(Duration::from_secs(4), prove_owner(kernel, &token))
        .await
        .map_err(|_| "账号校验超时")??;
    let data = serde_json::to_string(&owner).map_err(|_| "绑定记录编码失败")?;
    crate::install::atomic_write_0600(record.to_str().ok_or("绑定记录路径无效")?, &data)
        .map_err(|_| "绑定记录保存失败")
}

async fn prove_owner(kernel: &KernelManager, token: &str) -> Result<Record, &'static str> {
    let path = format!("{}/api/auth/verify", kernel.base_path());
    let req = Request::post(path)
        .header("x-fnos-entry-command", "prove")
        .header("authorization", format!("Bearer {token}"))
        .body(Body::empty())
        .map_err(|_| "无效的原生会话")?;
    let resp = send(kernel, req).await.map_err(|_| "内核私有通道不可用")?;
    if resp.status() != StatusCode::OK {
        return Err("账号归属无法确认");
    }
    let body = axum::body::to_bytes(Body::new(resp.into_body()), 2048)
        .await
        .map_err(|_| "内核返回无效")?;
    let r: Record = serde_json::from_slice(&body).map_err(|_| "内核身份格式无效")?;
    if r.v != 1
        || r.instance != "default"
        || r.owner.trim().is_empty()
        || r.owner.len() > 256
        || r.owner.chars().any(char::is_control)
    {
        return Err("内核身份无效");
    }
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compatible_accepts_complete_shipping_sets_but_not_mixed_files() {
        let dir = crate::api::test_support::TestDir::new("entry-login-version-sets");
        let app = dir.0.join("lib/python3.12/site-packages/qwenpaw/app");
        std::fs::create_dir_all(&app).unwrap();
        let patches = Path::new(env!("CARGO_MANIFEST_DIR")).join("../patches");
        for version in ["2.3.1.post1", "2.3.0.post1", "2.3.1"] {
            let payload = patches.join(format!("qwenpaw-{version}-base-path/payload/app"));
            for name in ["fnos_entry.py", "auth.py", "_app.py"] {
                std::fs::copy(payload.join(name), app.join(name)).unwrap();
            }
            assert!(compatible(&dir.0), "{version}");
        }
        std::fs::copy(
            patches.join("qwenpaw-2.3.0.post1-base-path/payload/app/_app.py"),
            app.join("_app.py"),
        )
        .unwrap();
        assert!(!compatible(&dir.0));
        for removed in ["2.3.1b2", "2.3.1b3"] {
            assert!(!crate::version::has_bundled_patch(removed), "{removed}");
        }
    }

    #[test]
    fn compatible_accepts_pre_console_fix_auth_for_post1_with_matching_files() {
        let dir = crate::api::test_support::TestDir::new("entry-login-before-console-fix");
        let app = dir.0.join("lib/python3.12/site-packages/qwenpaw/app");
        std::fs::create_dir_all(&app).unwrap();
        let patches = Path::new(env!("CARGO_MANIFEST_DIR")).join("../patches");
        let payload = patches.join("qwenpaw-2.3.0.post1-base-path/payload/app");
        for name in ["fnos_entry.py", "auth.py"] {
            std::fs::copy(payload.join(name), app.join(name)).unwrap();
        }
        let mut old_app = std::fs::read_to_string(payload.join("_app.py")).unwrap();
        let start = old_app.find("async def get_version(").unwrap();
        let end = old_app
            .find("\n\n\n@app.get(\"/api/doctor/runtime\")")
            .unwrap();
        old_app.replace_range(start..end, "def get_version():\n    \"\"\"Return the current application version (public-safe payload).\"\"\"\n    return {\n        \"version\": __version__,\n    }");
        assert_eq!(
            sha256_hex(old_app.as_bytes()),
            "489b2445d8d5478beced6b3d044ee86095c7d0386ea808b5d8bf417c040587c5"
        );
        std::fs::write(app.join("_app.py"), &old_app).unwrap();
        assert!(compatible(&dir.0), "pre-readiness 2.3.0.post1");
        let mut previous = std::fs::read_to_string(payload.join("auth.py")).unwrap();
        let start = previous.find("# These Console routes serve only").unwrap();
        let end = start + previous[start..].find("# ---------------------------------------------------------------------------\n# Helpers").unwrap();
        previous.replace_range(start..end, "");
        let start = previous
            .find("        if request.method in {\"GET\", \"HEAD\"} and (")
            .unwrap();
        let end = start
            + previous[start..]
                .find("        if path == \"/api/config/theme\"")
                .unwrap();
        previous.replace_range(start..end, "");
        assert_eq!(
            sha256_hex(previous.as_bytes()),
            "b4f0cd75786a5abeb36597d524b939545f95a81c6bce9f45b523fd6f77bde164"
        );
        std::fs::write(app.join("auth.py"), &previous).unwrap();
        assert!(compatible(&dir.0), "historical 2.3.0.post1");
        std::fs::copy(
            patches.join("qwenpaw-2.3.1-base-path/payload/app/_app.py"),
            app.join("_app.py"),
        )
        .unwrap();
        assert!(
            !compatible(&dir.0),
            "2.3.1 _app.py must not accept post1 historical auth"
        );
        std::fs::copy(payload.join("_app.py"), app.join("_app.py")).unwrap();
        std::fs::write(app.join("auth.py"), format!("{previous}\n# unknown edit\n")).unwrap();
        assert!(!compatible(&dir.0), "unknown auth edit");
    }

    #[test]
    fn historical_digest_sets_accept_only_the_explicit_triplets() {
        let mut seen = std::collections::HashSet::new();
        for row in &HISTORICAL_ENTRY_SETS {
            for hash in row {
                assert_eq!(hash.len(), 64);
                assert!(hash
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()));
            }
            assert!(seen.insert(*row), "duplicate historical triplet");
            let current = [row[0].to_string(), row[1].to_string(), row[2].to_string()];
            assert!(historical_entry_set(&current), "{row:?}");
            for index in 0..3 {
                let mut mutated = current.clone();
                let first = if mutated[index].starts_with('0') {
                    "1"
                } else {
                    "0"
                };
                mutated[index].replace_range(..1, first);
                assert_ne!(mutated[index], current[index]);
                assert!(
                    !historical_entry_set(&mutated),
                    "mutated index {index} of {row:?}"
                );
            }
        }
    }

    #[test]
    fn registration_token_read_does_not_create_or_replace_files() {
        let dir = crate::api::test_support::TestDir::new("entry-login-existing-token");
        let path = dir.0.join(INIT_TOKEN_FILE);
        assert!(existing_init_token(&dir.0).is_err());
        assert!(!path.exists());

        std::fs::write(&path, "invalid").unwrap();
        let before = std::fs::read(&path).unwrap();
        assert!(existing_init_token(&dir.0).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), before);

        use std::os::unix::fs::PermissionsExt;
        let token = "ab".repeat(32);
        std::fs::write(&path, &token).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(existing_init_token(&dir.0).unwrap(), token);
    }

    #[test]
    fn selected_distinguishes_missing_present_and_io_errors() {
        let dir = crate::api::test_support::TestDir::new("entry-login-selected");
        let record = dir.0.join("entry-login-default.v1");
        assert!(!selected(&record).unwrap());
        std::fs::write(&record, "record").unwrap();
        assert!(selected(&record).unwrap());

        let invalid = std::path::PathBuf::from("x".repeat(5000));
        assert!(selected(&invalid).is_err());
    }
}
