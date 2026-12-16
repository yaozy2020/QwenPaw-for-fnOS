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

pub fn compatible(venv: &Path) -> bool {
    let Ok(dirs) = std::fs::read_dir(venv.join("lib")) else {
        return false;
    };
    let mut apps = dirs
        .flatten()
        .filter(|d| d.file_name().to_string_lossy().starts_with("python3."))
        .map(|d| d.path().join("site-packages/qwenpaw/app"))
        .filter(|d| d.is_dir());
    let Some(app) = apps.next() else { return false };
    if apps.next().is_some() {
        return false;
    }
    let versions = [
        [
            include_bytes!("../../patches/qwenpaw-2.3.0.post1-base-path/payload/app/fnos_entry.py")
                .as_slice(),
            include_bytes!("../../patches/qwenpaw-2.3.0.post1-base-path/payload/app/auth.py")
                .as_slice(),
            include_bytes!("../../patches/qwenpaw-2.3.0.post1-base-path/payload/app/_app.py")
                .as_slice(),
        ],
        [
            include_bytes!("../../patches/qwenpaw-2.3.1b2-base-path/payload/app/fnos_entry.py")
                .as_slice(),
            include_bytes!("../../patches/qwenpaw-2.3.1b2-base-path/payload/app/auth.py")
                .as_slice(),
            include_bytes!("../../patches/qwenpaw-2.3.1b2-base-path/payload/app/_app.py")
                .as_slice(),
        ],
        [
            include_bytes!("../../patches/qwenpaw-2.3.1b3-base-path/payload/app/fnos_entry.py")
                .as_slice(),
            include_bytes!("../../patches/qwenpaw-2.3.1b3-base-path/payload/app/auth.py")
                .as_slice(),
            include_bytes!("../../patches/qwenpaw-2.3.1b3-base-path/payload/app/_app.py")
                .as_slice(),
        ],
        [
            include_bytes!("../../patches/qwenpaw-2.3.1-base-path/payload/app/fnos_entry.py")
                .as_slice(),
            include_bytes!("../../patches/qwenpaw-2.3.1-base-path/payload/app/auth.py").as_slice(),
            include_bytes!("../../patches/qwenpaw-2.3.1-base-path/payload/app/_app.py").as_slice(),
        ],
    ];
    let files = ["fnos_entry.py", "auth.py", "_app.py"].map(|name| std::fs::read(app.join(name)));
    let previous_beta2_entry = files[0].as_ref().is_ok_and(|actual| {
        ring::digest::digest(&ring::digest::SHA256, actual)
            .as_ref()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
            == "d8d710885d84d0f1ed2361285e9ef280c206f72923fd5e338ef2469d378d72f1"
    });
    // Keep already-installed, complete version sets usable until the normal
    // patch transaction updates them. These hashes precede the Console GET fix.
    let previous_auth = [
        "b4f0cd75786a5abeb36597d524b939545f95a81c6bce9f45b523fd6f77bde164",
        "c7a9ada87cd5a0170e805afcad2d1d6d2dd187456a969db3a8e2e792c972bb85",
    ];
    let auth_digest = files[1].as_ref().ok().map(|actual| {
        ring::digest::digest(&ring::digest::SHA256, actual)
            .as_ref()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    });
    versions.iter().enumerate().any(|(version, expected)| {
        files
            .iter()
            .zip(expected)
            .enumerate()
            .all(|(index, (actual, bytes))| {
                actual.as_ref().is_ok_and(|actual| {
                    actual.as_slice() == *bytes
                        || (index == 0 && version == 1 && previous_beta2_entry)
                        || (index == 1
                            && previous_auth
                                .get(version)
                                .is_some_and(|hash| auth_digest.as_deref() == Some(*hash)))
                })
            })
    })
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    v: u8,
    instance: String,
    owner: String,
}

pub async fn migrate(
    kernel: &KernelManager,
    token: String,
) -> Result<(), (StatusCode, &'static str)> {
    let record = kernel.entry_record();
    match selected(&record) {
        Ok(true) => {
            return Err((StatusCode::CONFLICT, "已选择入口登录；不会覆盖迁移记录"));
        }
        Ok(false) => {}
        Err(_) => {
            return Err((StatusCode::INTERNAL_SERVER_ERROR, "无法确认迁移记录状态"));
        }
    }
    let owner = prove_owner(kernel, token).await?;
    let data = serde_json::to_string(&owner)
        .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "记录编码失败"))?;
    crate::install::atomic_write_0600(
        record
            .to_str()
            .ok_or((StatusCode::INTERNAL_SERVER_ERROR, "迁移记录路径无效"))?,
        &data,
    )
    .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "迁移记录保存失败"))
}

type LoginError = (StatusCode, &'static str);

async fn prove_owner(kernel: &KernelManager, token: String) -> Result<Record, LoginError> {
    if token.is_empty() || token.len() > 4096 || !token.is_ascii() {
        return Err((
            StatusCode::UNAUTHORIZED,
            "请先从飞牛桌面用原 QwenPaw 账号登录一次",
        ));
    }
    let path = format!("{}/api/auth/verify", kernel.base_path());
    let req = Request::post(path)
        .header("x-fnos-entry-command", "prove")
        .header("authorization", format!("Bearer {token}"))
        .body(Body::empty())
        .map_err(|_| (StatusCode::BAD_REQUEST, "无效的旧会话"))?;
    tokio::time::timeout(Duration::from_secs(4), async {
        let resp = send(kernel, req).await.map_err(|_| {
            (
                StatusCode::SERVICE_UNAVAILABLE,
                "尚无可用的迁移版内核，请先安装匹配的内核适配并启动服务",
            )
        })?;
        if resp.status() != StatusCode::OK {
            return Err((
                StatusCode::UNAUTHORIZED,
                "旧账号归属无法确认；请重新登录原账号",
            ));
        }
        let body = axum::body::to_bytes(Body::new(resp.into_body()), 2048)
            .await
            .map_err(|_| (StatusCode::BAD_GATEWAY, "内核返回无效"))?;
        let r: Record = serde_json::from_slice(&body)
            .map_err(|_| (StatusCode::BAD_GATEWAY, "内核不支持迁移协议"))?;
        if r.v != 1
            || r.instance != "default"
            || r.owner.trim().is_empty()
            || r.owner.len() > 256
            || r.owner.chars().any(char::is_control)
        {
            return Err((StatusCode::BAD_GATEWAY, "内核身份无效"));
        }
        Ok(r)
    })
    .await
    .map_err(|_| (StatusCode::GATEWAY_TIMEOUT, "旧账号校验超时"))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compatible_accepts_complete_version_sets_but_not_mixed_files() {
        let dir = crate::api::test_support::TestDir::new("entry-login-version-sets");
        let app = dir.0.join("lib/python3.12/site-packages/qwenpaw/app");
        std::fs::create_dir_all(&app).unwrap();
        let patches = Path::new(env!("CARGO_MANIFEST_DIR")).join("../patches");
        for version in ["2.3.0.post1", "2.3.1b2", "2.3.1b3", "2.3.1"] {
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
    }

    #[test]
    fn compatible_accepts_pre_console_fix_auth_only_with_matching_version_files() {
        let dir = crate::api::test_support::TestDir::new("entry-login-before-console-fix");
        let app = dir.0.join("lib/python3.12/site-packages/qwenpaw/app");
        std::fs::create_dir_all(&app).unwrap();
        let patches = Path::new(env!("CARGO_MANIFEST_DIR")).join("../patches");
        for version in ["2.3.0.post1", "2.3.1b2"] {
            let payload = patches.join(format!("qwenpaw-{version}-base-path/payload/app"));
            for name in ["fnos_entry.py", "_app.py"] {
                std::fs::copy(payload.join(name), app.join(name)).unwrap();
            }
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
            std::fs::write(app.join("auth.py"), &previous).unwrap();
            assert!(compatible(&dir.0), "historical {version}");
            std::fs::copy(
                patches.join("qwenpaw-2.3.1b3-base-path/payload/app/_app.py"),
                app.join("_app.py"),
            )
            .unwrap();
            assert!(
                !compatible(&dir.0),
                "beta3 must not accept historical {version} auth"
            );
            std::fs::copy(payload.join("_app.py"), app.join("_app.py")).unwrap();
            std::fs::write(app.join("auth.py"), format!("{previous}\n# unknown edit\n")).unwrap();
            assert!(!compatible(&dir.0), "unknown auth edit");
            std::fs::write(app.join("auth.py"), previous).unwrap();
            let other = if version == "2.3.0.post1" {
                "2.3.1b2"
            } else {
                "2.3.0.post1"
            };
            std::fs::copy(
                patches.join(format!("qwenpaw-{other}-base-path/payload/app/_app.py")),
                app.join("_app.py"),
            )
            .unwrap();
            assert!(!compatible(&dir.0), "mixed version files");
        }
    }

    #[test]
    fn compatible_accepts_beta2_before_managed_client_scope_fix() {
        let dir = crate::api::test_support::TestDir::new("entry-login-beta2-before-scope-fix");
        let app = dir.0.join("lib/python3.12/site-packages/qwenpaw/app");
        std::fs::create_dir_all(&app).unwrap();
        let payload = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../patches/qwenpaw-2.3.1b2-base-path/payload/app");
        for name in ["auth.py", "_app.py"] {
            std::fs::copy(payload.join(name), app.join(name)).unwrap();
        }
        let current = std::fs::read_to_string(payload.join("fnos_entry.py")).unwrap();
        let previous = current
            .replace(
                "def _native_scope(scope):\n    headers = scope.get('headers', ())\n    native = (b'x-fnos-entry-command', b'native') in headers\n    result = dict(scope, fnos_native_proxy=native, fnos_entry=None if native else _PRIVATE)\n    result.pop('fnos_managed_client_ip', None)\n    if native:\n        managed = next((value for name, value in headers if name == b'x-fnos-managed-client-ip'), None)\n        if managed is not None:\n            try:\n                result['fnos_managed_client_ip'] = managed.decode('ascii')\n            except UnicodeDecodeError:\n                pass\n    return result\n\n\n",
                "",
            )
            .replace(
                "        await app(_native_scope(scope), receive, send)",
                "        native = (b'x-fnos-entry-command', b'native') in scope.get('headers', ())\n        await app(dict(scope, fnos_native_proxy=native, fnos_entry=None if native else _PRIVATE), receive, send)",
            );
        let digest = ring::digest::digest(&ring::digest::SHA256, previous.as_bytes());
        let digest = digest
            .as_ref()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        assert_eq!(
            digest,
            "d8d710885d84d0f1ed2361285e9ef280c206f72923fd5e338ef2469d378d72f1"
        );
        std::fs::write(app.join("fnos_entry.py"), previous).unwrap();
        assert!(compatible(&dir.0));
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
