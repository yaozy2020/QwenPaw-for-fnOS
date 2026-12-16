use serde_json::{Map, Value};
use std::path::{Path, PathBuf};

pub(crate) const PENDING_FILE: &str = "install-project-dir";
const MAX_PROJECT_DIRS: usize = 10;

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct DirectoryHealth {
    pub(crate) path: PathBuf,
    pub(crate) readable: bool,
    pub(crate) writable: bool,
}

pub(crate) fn directory_health(path: &Path, roots: &[PathBuf]) -> Result<DirectoryHealth, String> {
    use std::os::unix::ffi::OsStrExt;

    const OUTSIDE: &str = "目录不在应用共享或飞牛已授权范围内";
    if !valid_absolute_path(path) {
        return Err(OUTSIDE.into());
    }
    // fnOS 可能提供共享根的软链，暂存文件则保存真实路径。两次检查都必须落在同一根内。
    let mut candidates = roots
        .iter()
        .filter_map(|root| {
            if !valid_absolute_path(root) {
                return None;
            }
            let real = std::fs::canonicalize(root).ok()?;
            (real.parent().is_some() && (path.starts_with(root) || path.starts_with(&real)))
                .then_some(real)
        })
        .peekable();
    if candidates.peek().is_none() {
        return Err(OUTSIDE.into());
    }
    let path =
        std::fs::canonicalize(path).map_err(|error| format!("目录不存在或无法解析: {error}"))?;
    if !candidates.any(|root| path.starts_with(root)) {
        return Err(OUTSIDE.into());
    }
    let metadata =
        std::fs::metadata(&path).map_err(|error| format!("无法读取目录状态: {error}"))?;
    if !metadata.is_dir() {
        return Err("授权目标不是目录".into());
    }
    let native = std::ffi::CString::new(path.as_os_str().as_bytes())
        .map_err(|_| "目录路径包含 NUL".to_string())?;
    let readable = unsafe { libc::access(native.as_ptr(), libc::R_OK | libc::X_OK) } == 0;
    let writable = unsafe { libc::access(native.as_ptr(), libc::W_OK | libc::X_OK) } == 0;
    Ok(DirectoryHealth {
        path,
        readable,
        writable,
    })
}

fn valid_absolute_path(path: &Path) -> bool {
    path.is_absolute()
        && path.parent().is_some()
        && !path
            .components()
            .any(|part| part == std::path::Component::ParentDir)
}

fn platform_paths(name: &str) -> Vec<PathBuf> {
    std::env::split_paths(&std::env::var_os(name).unwrap_or_default())
        .filter(|path| valid_absolute_path(path))
        .collect()
}

fn shared_roots(share_dir: &Path) -> Vec<PathBuf> {
    let mut roots = platform_paths("TRIM_DATA_SHARE_PATHS");
    if roots.is_empty() {
        if let Some(root) = share_dir.parent().filter(|path| valid_absolute_path(path)) {
            roots.push(root.to_path_buf());
        }
    }
    roots
}

pub(crate) const GRANTS_UNAVAILABLE: &str = "暂时无法读取飞牛授权目录，请稍后刷新";

#[derive(Debug)]
pub(crate) enum DirectoryError {
    GrantsUnavailable,
    Path(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GrantError {
    Transport,
    Http(u16),
    Platform(i32),
    Invalid,
}

impl GrantError {
    fn temporary(self) -> bool {
        matches!(
            self,
            Self::Transport | Self::Http(500..=599) | Self::Platform(200006)
        )
    }

    fn code(self) -> String {
        match self {
            Self::Transport => "transport".into(),
            Self::Http(status) => format!("HTTP {status}"),
            Self::Platform(code) => format!("fnOS {code}"),
            Self::Invalid => "response".into(),
        }
    }
}

fn read_grants(
    client: &reqwest::blocking::Client,
    token: &str,
    uid: Option<u64>,
) -> Result<Vec<PathBuf>, GrantError> {
    use std::io::Read;
    #[derive(serde::Deserialize)]
    struct Reply {
        code: i32,
        #[serde(default)]
        data: Value,
    }
    let (method, data) = match uid {
        Some(uid) => (
            "trim.file.getUserAccessibleFolders",
            serde_json::json!({"uid": uid}),
        ),
        None => (
            "trim.file.getSharedAccessibleFolders",
            serde_json::json!({}),
        ),
    };
    let payload = serde_json::json!({
        "reqId": crate::random_token().map_err(|_| GrantError::Invalid)?,
        "req": method, "appName": "qwenpaw", "data": data,
    });
    let response = client
        .post("http://localhost/api/v1/trimapp")
        .bearer_auth(token)
        .header("Content-Type", "application/json")
        .body(payload.to_string())
        .send()
        .map_err(|_| GrantError::Transport)?;
    let status = response.status();
    if !status.is_success() && !status.is_server_error() {
        return Err(GrantError::Http(status.as_u16()));
    }
    let mut body = Vec::new();
    response
        .take(262145)
        .read_to_end(&mut body)
        .map_err(|_| GrantError::Transport)?;
    if body.len() > 262144 {
        return Err(GrantError::Invalid);
    }
    // Error responses may carry an empty data object, even on a 5xx. Preserve an
    // explicit platform refusal instead of treating it as a temporary outage.
    let reply = serde_json::from_slice::<Reply>(&body);
    if let Ok(Reply { code, .. }) = &reply {
        if *code != 0 {
            return Err(GrantError::Platform(*code));
        }
    }
    if !status.is_success() {
        return Err(GrantError::Http(status.as_u16()));
    }
    let reply = reply.map_err(|_| GrantError::Invalid)?;
    let paths: Vec<PathBuf> =
        serde::Deserialize::deserialize(&reply.data["paths"]).map_err(|_| GrantError::Invalid)?;
    Ok(paths
        .into_iter()
        .filter(|path| valid_absolute_path(path))
        .collect())
}

// 两类查询共用一个本机客户端，每类短暂故障最多再读一次，合计留在前端超时预算内。
fn query_grants(socket: &Path, token: &str, uid: Option<u64>) -> Grants {
    let client = reqwest::blocking::Client::builder()
        .unix_socket(socket.to_owned())
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(if uid.is_some() {
            1
        } else {
            2
        }))
        .build();
    let query = |user| {
        let client = client.as_ref().map_err(|_| GrantError::Invalid)?;
        match read_grants(client, token, user) {
            Err(error) if error.temporary() => read_grants(client, token, user),
            result => result,
        }
    };
    let shared = query(None);
    let personal = uid.map(|id| query(Some(id)));
    let mut result = Grants {
        shared_unavailable: shared.is_err(),
        ..Default::default()
    };
    for reply in std::iter::once(shared).chain(personal) {
        match reply {
            Ok(paths) => result.paths.extend(paths),
            Err(error) => result.errors.push(error),
        }
    }
    result
}

#[derive(Default)]
struct Grants {
    paths: Vec<PathBuf>,
    errors: Vec<GrantError>,
    shared_unavailable: bool,
}

fn accessible_roots(uid: Option<u64>) -> Grants {
    let token = std::env::var("TRIM_API_TOKEN").unwrap_or_default();
    if token.is_empty() {
        return Grants {
            paths: platform_paths("TRIM_DATA_ACCESSIBLE_PATHS"),
            ..Default::default()
        };
    }
    query_grants(
        Path::new("/var/run/trim_open_gateway_apiscope.socket"),
        &token,
        uid,
    )
}

// 应用自己的共享目录不依赖飞牛授权查询。用户授权只用于工作目录，不作为应用数据或卸载根。
pub(crate) fn project_directory_health(
    share_dir: &Path,
    path: &Path,
    uid: Option<u64>,
) -> Result<DirectoryHealth, DirectoryError> {
    if let Ok(health) = directory_health(path, &shared_roots(share_dir)) {
        return Ok(health);
    }
    let grants = accessible_roots(uid);
    match directory_health(path, &grants.paths) {
        Err(_) if !grants.errors.is_empty() => Err(DirectoryError::GrantsUnavailable),
        result => result.map_err(DirectoryError::Path),
    }
}

#[derive(serde::Serialize)]
pub(crate) struct AvailableDirectories {
    paths: Vec<PathBuf>,
    startup: Vec<PathBuf>,
    issues: Vec<String>,
    confirm_startup: bool,
}

pub(crate) fn available_directories(share_dir: &Path, uid: Option<u64>) -> AvailableDirectories {
    let grants = accessible_roots(uid);
    directory_listing(share_dir, grants, || {
        platform_paths("TRIM_DATA_ACCESSIBLE_PATHS")
    })
}

fn directory_listing(
    share_dir: &Path,
    grants: Grants,
    startup_roots: impl FnOnce() -> Vec<PathBuf>,
) -> AvailableDirectories {
    // A successful empty list supersedes startup data. Never add fallback entries to the
    // live grants, the installation path or the reauthorization check.
    let paths = writable_directories(share_dir, grants.paths, false);
    let mut startup = if grants.shared_unavailable {
        writable_directories(share_dir, startup_roots(), true)
    } else {
        Vec::new()
    };
    startup.retain(|path| !paths.contains(path));
    let confirm_startup = !startup.is_empty()
        && !grants.errors.is_empty()
        && grants.errors.iter().all(|e| {
            e.temporary() || matches!(e, GrantError::Http(404) | GrantError::Platform(200005))
        });
    AvailableDirectories {
        paths,
        startup,
        issues: grants.errors.into_iter().map(GrantError::code).collect(),
        confirm_startup,
    }
}

fn writable_directories(share_dir: &Path, roots: Vec<PathBuf>, exact: bool) -> Vec<PathBuf> {
    let shares: Vec<_> = shared_roots(share_dir)
        .into_iter()
        .filter_map(|root| root.canonicalize().ok())
        .collect();
    let mut paths = Vec::new();
    for root in roots {
        let Ok(health) = directory_health(&root, std::slice::from_ref(&root)) else {
            continue;
        };
        if health.readable
            && health.writable
            && (!exact || health.path == root)
            && health
                .path
                .to_str()
                .is_some_and(|s| s.trim() == s && !s.contains(['\n', '\r', '\\']))
            && !shares
                .iter()
                .any(|share| health.path.starts_with(share) || share.starts_with(&health.path))
            && !paths.contains(&health.path)
        {
            paths.push(health.path);
        }
    }
    paths
}

fn pending_path(var_dir: &Path) -> PathBuf {
    var_dir.join(PENDING_FILE)
}

pub(crate) fn has_pending(var_dir: &Path) -> bool {
    match std::fs::symlink_metadata(pending_path(var_dir)) {
        Ok(metadata) => metadata.file_type().is_file(),
        Err(_) => false,
    }
}

pub(crate) fn remove_pending(var_dir: &Path) -> Result<(), String> {
    match std::fs::remove_file(pending_path(var_dir)) {
        Ok(()) => crate::install::sync_dir(var_dir)
            .map_err(|error| format!("同步安装目录状态失败: {error}")),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!("清除待应用的安装目录失败: {error}")),
    }
}

fn wizard_path(raw: &str) -> Option<PathBuf> {
    // 单目录控件兼容路径字符串、JSON 字符串和单元素路径数组。拒绝多选和任意相对路径。
    let raw = match raw.as_bytes().first() {
        Some(b'[') => serde_json::from_str::<[String; 1]>(raw)
            .ok()?
            .into_iter()
            .next()?,
        Some(b'"') => serde_json::from_str::<String>(raw).ok()?,
        _ => raw.to_owned(),
    };
    let path = if raw.starts_with('/') {
        PathBuf::from(raw)
    } else {
        let (volume, _) = raw.strip_prefix("vol")?.split_once('/')?;
        if volume.is_empty() || !volume.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        Path::new("/").join(raw)
    };
    let text = path.to_str()?;
    (valid_absolute_path(&path) && text.len() <= 4096 && !text.contains(['\n', '\r', '\0']))
        .then_some(path)
}

fn validated_directory(health: DirectoryHealth) -> Result<PathBuf, String> {
    if !health.readable || !health.writable {
        return Err("QwenPaw 无法读写所选目录".into());
    }
    if health
        .path
        .to_str()
        .is_none_or(|s| s.contains(['\n', '\r']))
    {
        return Err("工作目录路径无法保存".into());
    }
    Ok(health.path)
}

// 只跳过可选目录。清除旧选择失败、暂存写入失败或 Agent 配置异常仍须上报。
fn skip_selection(var_dir: &Path, reason: &str) -> Result<Option<String>, String> {
    remove_pending(var_dir)?;
    Ok(Some(format!(
        "安装向导所选工作目录未绑定。{reason}。内核启动后，请在「授权与备份」刷新并绑定目录。找不到时再点击「选择飞牛目录」。"
    )))
}

pub(crate) fn stage_install_directory(
    var_dir: &Path,
    share_dir: &Path,
    raw: impl AsRef<std::ffi::OsStr>,
) -> Result<Option<String>, String> {
    let Some(raw) = raw.as_ref().to_str() else {
        return skip_selection(var_dir, "工作目录路径不是有效的 UTF-8");
    };
    if raw.trim().is_empty() {
        remove_pending(var_dir)?;
        return Ok(None);
    }
    let Some(selected) = wizard_path(raw) else {
        return skip_selection(var_dir, "向导未返回有效的单个目录");
    };
    // 回调可能早于授权生效。这里只保存用户选择，不能据此访问目录或扩展授权根。
    let shares = shared_roots(share_dir);
    let mut roots = shares.clone();
    roots.extend(platform_paths("TRIM_DATA_ACCESSIBLE_PATHS"));
    let (path, notice) = match directory_health(&selected, &roots).and_then(validated_directory) {
        Ok(path) => (path, None),
        // 即使已有授权路径，安装时应用用户的文件权限也可能还未生效。
        Err(_) if !shares.iter().any(|root| selected.starts_with(root)) => (
            selected,
            Some("已记录安装向导所选目录，将在内核初始化时复查飞牛授权。".to_owned()),
        ),
        Err(reason) => return skip_selection(var_dir, &reason),
    };
    crate::install::atomic_write_0600(
        &pending_path(var_dir).to_string_lossy(),
        &format!("{}\n", path.display()),
    )
    .map_err(|error| format!("保存安装向导工作目录失败: {error}"))?;
    Ok(notice)
}

fn default_agent_path(share_dir: &Path) -> Result<PathBuf, String> {
    let config_path = share_dir.join("config.json");
    let config = match std::fs::read_to_string(&config_path) {
        Ok(contents) => serde_json::from_str::<Value>(&contents)
            .map_err(|error| format!("无法解析 QwenPaw config.json: {error}"))?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Value::Null,
        Err(error) => return Err(format!("无法读取 QwenPaw config.json: {error}")),
    };
    let workspace = config
        .pointer("/agents/profiles/default/workspace_dir")
        .and_then(Value::as_str)
        .map(PathBuf::from)
        .unwrap_or_else(|| share_dir.join("workspaces/default"));
    if !workspace.is_absolute() {
        return Err("默认 Agent 工作区不是绝对路径".into());
    }
    let share = std::fs::canonicalize(share_dir)
        .map_err(|error| format!("无法解析 QwenPaw 数据目录: {error}"))?;
    let workspaces = std::fs::canonicalize(share.join("workspaces"))
        .map_err(|error| format!("无法解析 QwenPaw 工作区根目录: {error}"))?;
    let workspace = std::fs::canonicalize(workspace)
        .map_err(|error| format!("默认 Agent 工作区不存在或无法解析: {error}"))?;
    if !workspace.starts_with(workspaces) {
        return Err("默认 Agent 工作区超出 QwenPaw 数据目录".into());
    }
    let agent = workspace.join("agent.json");
    let metadata = std::fs::symlink_metadata(&agent)
        .map_err(|error| format!("默认 Agent 配置不存在或无法读取: {error}"))?;
    if !metadata.file_type().is_file() {
        return Err("默认 Agent 配置不是普通文件".into());
    }
    Ok(agent)
}

fn existing_entries(agent: &Map<String, Value>) -> Result<Vec<Map<String, Value>>, String> {
    let legacy_primary;
    let raw = match agent.get("project_dirs") {
        None | Some(Value::Null) => {
            legacy_primary = match agent.get("project_dir") {
                Some(Value::String(path)) if !path.trim().is_empty() => {
                    Some(vec![Value::String(path.clone())])
                }
                Some(Value::String(_)) | Some(Value::Null) | None => Some(Vec::new()),
                Some(_) => return Err("默认 Agent 的 project_dir 格式无效".into()),
            };
            legacy_primary.as_deref().unwrap_or(&[])
        }
        Some(Value::Array(entries)) => entries,
        Some(_) => return Err("默认 Agent 的 project_dirs 格式无效".into()),
    };
    raw.iter()
        .map(|entry| {
            let object = match entry {
                Value::String(path) => {
                    let mut object = Map::new();
                    object.insert("path".into(), Value::String(path.clone()));
                    object
                }
                Value::Object(object) => object.clone(),
                _ => return Err("默认 Agent 的目录条目格式无效".into()),
            };
            let path = object
                .get("path")
                .and_then(Value::as_str)
                .filter(|path| Path::new(path).is_absolute() && !path.trim().is_empty())
                .ok_or_else(|| "默认 Agent 包含无效目录路径".to_string())?;
            if object
                .get("label")
                .is_some_and(|label| !label.is_string() && !label.is_null())
            {
                return Err("默认 Agent 的目录标签格式无效".into());
            }
            let mut normalized = Map::new();
            normalized.insert("path".into(), Value::String(path.to_owned()));
            if let Some(label) = object.get("label").filter(|label| label.is_string()) {
                normalized.insert("label".into(), label.clone());
            }
            Ok(normalized)
        })
        .collect()
}

fn same_directory(left: &str, right: &Path) -> bool {
    match std::fs::canonicalize(left) {
        Ok(left) => left == right,
        Err(_) => Path::new(left.trim().trim_end_matches('/')) == right,
    }
}

pub(crate) fn apply_pending_install_directory(
    var_dir: &Path,
    share_dir: &Path,
) -> Result<Option<String>, String> {
    let raw = match std::fs::read_to_string(pending_path(var_dir)) {
        Ok(raw) => raw,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("读取待应用的安装目录失败: {error}")),
    };
    let raw = raw.strip_suffix('\n').unwrap_or(&raw);
    let health = match project_directory_health(share_dir, Path::new(raw), None) {
        Ok(health) => health,
        Err(DirectoryError::GrantsUnavailable) => {
            return skip_selection(var_dir, GRANTS_UNAVAILABLE)
        }
        Err(DirectoryError::Path(reason)) => return skip_selection(var_dir, &reason),
    };
    let selected = match validated_directory(health) {
        Ok(path) if path == Path::new(raw) => path,
        Ok(_) => return skip_selection(var_dir, "所选目录的实际路径已改变"),
        Err(reason) => return skip_selection(var_dir, &reason),
    };
    let agent_path = default_agent_path(share_dir)?;
    let mut agent = serde_json::from_str::<Value>(
        &std::fs::read_to_string(&agent_path)
            .map_err(|error| format!("读取默认 Agent 配置失败: {error}"))?,
    )
    .map_err(|error| format!("解析默认 Agent 配置失败: {error}"))?;
    let agent = agent
        .as_object_mut()
        .ok_or_else(|| "默认 Agent 配置不是 JSON 对象".to_string())?;
    let mut entries = existing_entries(agent)?;
    if !entries
        .iter()
        .any(|entry| same_directory(entry["path"].as_str().unwrap_or_default(), &selected))
    {
        if entries.len() >= MAX_PROJECT_DIRS {
            return skip_selection(var_dir, "工作目录已达 10 个上限，请先解绑不需要的目录");
        }
        entries.push(Map::from_iter([(
            "path".into(),
            Value::String(selected.to_string_lossy().into_owned()),
        )]));
    }
    let primary = entries
        .first()
        .and_then(|entry| entry["path"].as_str())
        .ok_or_else(|| "默认 Agent 没有可用的主工作目录".to_string())?
        .to_owned();
    agent.insert(
        "project_dirs".into(),
        Value::Array(entries.into_iter().map(Value::Object).collect()),
    );
    agent.insert("project_dir".into(), Value::String(primary));
    let contents = serde_json::to_string_pretty(&agent)
        .map_err(|error| format!("序列化默认 Agent 配置失败: {error}"))?
        + "\n";
    crate::install::atomic_write_0600(&agent_path.to_string_lossy(), &contents)
        .map_err(|error| format!("保存默认 Agent 工作目录失败: {error}"))?;
    remove_pending(var_dir)?;
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::os::unix::fs::PermissionsExt;

    struct Fixture {
        root: PathBuf,
        var: PathBuf,
        share: PathBuf,
        agent: PathBuf,
    }

    impl Fixture {
        fn new(label: &str) -> Self {
            static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let root = std::env::temp_dir().join(format!(
                "qwenpaw-project-dirs-{label}-{}-{}",
                std::process::id(),
                SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            ));
            let var = root.join("var");
            let share = root.join("share/.qwenpaw");
            let workspace = share.join("workspaces/default");
            std::fs::create_dir_all(&var).unwrap();
            std::fs::create_dir_all(&workspace).unwrap();
            let agent = workspace.join("agent.json");
            std::fs::write(
                &agent,
                serde_json::to_string(&json!({
                    "id": "default",
                    "name": "Default Agent",
                    "custom": {"preserve": true},
                }))
                .unwrap(),
            )
            .unwrap();
            std::fs::write(share.join("config.json"), "{}\n").unwrap();
            Self {
                root,
                var,
                share,
                agent,
            }
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn install_directory_is_validated_merged_and_consumed_idempotently() {
        let fixture = Fixture::new("merge");
        let existing = fixture.root.join("share/existing");
        let selected = fixture.root.join("share/selected");
        std::fs::create_dir(&existing).unwrap();
        std::fs::create_dir(&selected).unwrap();
        std::fs::write(
            &fixture.agent,
            serde_json::to_string(&json!({
                "id": "default",
                "project_dir": existing,
                "project_dirs": [{"path": existing, "label": "Existing"}],
                "custom": {"preserve": true},
            }))
            .unwrap(),
        )
        .unwrap();

        stage_install_directory(&fixture.var, &fixture.share, selected.to_str().unwrap()).unwrap();
        let pending = fixture.var.join(PENDING_FILE);
        assert_eq!(
            std::fs::read_to_string(&pending).unwrap(),
            format!("{}\n", selected.display())
        );
        assert_eq!(
            std::fs::metadata(&pending).unwrap().permissions().mode() & 0o777,
            0o600
        );
        apply_pending_install_directory(&fixture.var, &fixture.share).unwrap();
        let saved: Value =
            serde_json::from_str(&std::fs::read_to_string(&fixture.agent).unwrap()).unwrap();
        assert_eq!(
            saved["project_dirs"],
            json!([{"path": existing, "label": "Existing"}, {"path": selected}])
        );
        assert_eq!(saved["project_dir"], json!(existing));
        assert_eq!(saved["custom"], json!({"preserve": true}));
        assert!(!pending.exists());

        let before = std::fs::read_to_string(&fixture.agent).unwrap();
        apply_pending_install_directory(&fixture.var, &fixture.share).unwrap();
        assert_eq!(std::fs::read_to_string(&fixture.agent).unwrap(), before);
        stage_install_directory(&fixture.var, &fixture.share, "  ").unwrap();
        assert!(!pending.exists());
    }

    #[test]
    fn legacy_primary_is_preserved_when_adding_the_first_directory_list() {
        let fixture = Fixture::new("legacy-primary");
        let existing = fixture.root.join("share/existing");
        let selected = fixture.root.join("share/selected");
        std::fs::create_dir(&existing).unwrap();
        std::fs::create_dir(&selected).unwrap();
        std::fs::write(
            &fixture.agent,
            serde_json::to_string(&json!({"id": "default", "project_dir": existing})).unwrap(),
        )
        .unwrap();
        stage_install_directory(&fixture.var, &fixture.share, selected.to_str().unwrap()).unwrap();
        apply_pending_install_directory(&fixture.var, &fixture.share).unwrap();
        let saved: Value =
            serde_json::from_str(&std::fs::read_to_string(&fixture.agent).unwrap()).unwrap();
        assert_eq!(saved["project_dir"], json!(existing));
        assert_eq!(
            saved["project_dirs"],
            json!([{"path": existing}, {"path": selected}])
        );
    }

    #[test]
    fn single_wizard_path_handles_volume_paths_and_rejects_ambiguous_input() {
        for raw in [
            "vol1/1000/工作区",
            "/vol1/1000/工作区",
            r#"["/vol1/1000/工作区"]"#,
            r#""/vol1/1000/工作区""#,
        ] {
            assert_eq!(wizard_path(raw), Some(PathBuf::from("/vol1/1000/工作区")));
        }
        for invalid in [
            "vol/1000/work",
            "vol1/../private",
            "/",
            "home/x",
            "[]",
            r#"["/one","/two"]"#,
            "/one\n/two",
        ] {
            assert_eq!(wizard_path(invalid), None);
        }
    }

    #[test]
    fn grant_query_uses_local_app_api_and_distinguishes_revocation_from_failure() {
        use std::io::{BufRead, BufReader, Read, Write};
        use std::os::unix::net::UnixListener;
        // Keep the fixture socket short enough for sockaddr_un even in nested CI directories.
        let socket = std::env::temp_dir().join(format!("grant-{}.sock", std::process::id()));
        let listener = UnixListener::bind(&socket).unwrap();
        let server = std::thread::spawn(move || {
            for (status, reply) in [
                (503, "temporarily unavailable"),
                (
                    200,
                    r#"{"code":0,"data":{"paths":["/vol1/1000/蜡笔小新"]}}"#,
                ),
                (200, r#"{"code":0,"data":{"paths":[]}}"#),
                (403, r#"{"code":200003}"#),
                (200, r#"{"code":1,"data":{"paths":["/ignored"]}}"#),
                (503, r#"{"code":1003103,"data":{}}"#),
                (200, r#"{"code":0,"data":{}}"#),
                (200, r#"{"code":200006}"#),
                (503, "still unavailable"),
                (200, r#"{"code":0,"data":{"paths":["/fresh"]}}"#),
                (200, r#"{"code":0,"data":{"paths":["/personal"]}}"#),
                (403, r#"{"code":200003}"#),
                (200, r#"{"code":0,"data":{"paths":["/personal"]}}"#),
            ] {
                let (mut stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(&stream);
                let mut headers = String::new();
                while !headers.ends_with("\r\n\r\n") {
                    assert!(reader.read_line(&mut headers).unwrap() > 0);
                }
                assert!(headers.starts_with("POST /api/v1/trimapp HTTP/1.1\r\n"));
                let headers = headers.to_ascii_lowercase();
                assert!(headers.contains("authorization: bearer fixture-only\r\n"));
                let length = headers
                    .lines()
                    .find_map(|s| s.strip_prefix("content-length: "))
                    .unwrap()
                    .parse::<usize>()
                    .unwrap();
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap();
                let mut request = serde_json::from_slice::<Value>(&body).unwrap();
                let req_id = request.as_object_mut().unwrap().remove("reqId").unwrap();
                assert!(!req_id.as_str().unwrap().is_empty());
                let expected = if reply.contains("/personal") {
                    json!({"req":"trim.file.getUserAccessibleFolders", "appName":"qwenpaw", "data":{"uid":1029}})
                } else {
                    json!({"req":"trim.file.getSharedAccessibleFolders", "appName":"qwenpaw", "data":{}})
                };
                assert_eq!(request, expected);
                write!(
                    stream,
                    "HTTP/1.1 {status} Response\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    reply.len(),
                    reply
                )
                .unwrap();
            }
        });
        let query = |uid| query_grants(&socket, "fixture-only", uid);
        assert_eq!(query(None).paths, [PathBuf::from("/vol1/1000/蜡笔小新")]);
        let revoked = query(None);
        assert!(
            revoked.paths.is_empty() && revoked.errors.is_empty() && !revoked.shared_unavailable
        );
        assert_eq!(query(None).errors, [GrantError::Http(403)]);
        assert_eq!(query(None).errors, [GrantError::Platform(1)]);
        assert_eq!(query(None).errors, [GrantError::Platform(1003103)]);
        assert_eq!(query(None).errors, [GrantError::Invalid]);
        assert_eq!(query(None).errors, [GrantError::Http(503)]);
        assert_eq!(
            query(Some(1029)).paths,
            [PathBuf::from("/fresh"), PathBuf::from("/personal")]
        );
        let personal = query(Some(1029));
        assert_eq!(personal.paths, [PathBuf::from("/personal")]);
        assert!(personal.shared_unavailable);
        assert_eq!(personal.errors, [GrantError::Http(403)]);
        server.join().unwrap();
        std::fs::remove_file(socket).unwrap();
    }

    #[test]
    fn startup_records_never_replace_a_live_answer_or_an_explicit_refusal() {
        let fixture = Fixture::new("startup");
        let root = fixture.root.canonicalize().unwrap();
        let selected = root.join("蜡笔小新");
        let personal = root.join("personal");
        let alias = root.join("alias");
        std::fs::create_dir(&selected).unwrap();
        std::fs::create_dir(&personal).unwrap();
        std::os::unix::fs::symlink(&selected, &alias).unwrap();
        let live = directory_listing(&fixture.share, Grants::default(), || panic!("stale roots"));
        assert!(live.paths.is_empty() && live.startup.is_empty() && !live.confirm_startup);
        for (error, confirm) in [
            (GrantError::Http(503), true),
            (GrantError::Http(403), false),
            (GrantError::Platform(1003103), false),
            (GrantError::Invalid, false),
        ] {
            let grants = Grants {
                shared_unavailable: true,
                errors: vec![GrantError::Transport, error],
                paths: vec![personal.clone()],
            };
            let result = directory_listing(&fixture.share, grants, || {
                vec![
                    personal.clone(),
                    selected.clone(),
                    fixture.share.clone(),
                    root.clone(),
                    alias.clone(),
                    root.join("missing"),
                    selected.clone(),
                ]
            });
            assert_eq!(result.paths, std::slice::from_ref(&personal));
            assert_eq!(result.startup, std::slice::from_ref(&selected));
            assert_eq!(result.confirm_startup, confirm);
        }
    }

    #[test]
    fn skipped_selections_clear_stale_pending_without_modifying_the_agent() {
        let fixture = Fixture::new("reject");
        let selected = fixture.root.join("share/selected");
        let outside = fixture.root.join("outside");
        std::fs::create_dir(&selected).unwrap();
        std::fs::create_dir(&outside).unwrap();
        let file = fixture.root.join("share/file");
        std::fs::write(&file, "not a directory").unwrap();
        std::os::unix::fs::symlink(&outside, fixture.root.join("share/escape")).unwrap();
        let before = std::fs::read(&fixture.agent).unwrap();
        let notice = stage_install_directory(&fixture.var, &fixture.share, &outside)
            .unwrap()
            .unwrap();
        assert!(notice.contains("复查"));
        assert!(has_pending(&fixture.var));
        let skipped = apply_pending_install_directory(&fixture.var, &fixture.share)
            .unwrap()
            .unwrap();
        assert!(skipped.contains("未绑定"));
        assert!(!has_pending(&fixture.var));
        assert_eq!(std::fs::read(&fixture.agent).unwrap(), before);
        for path in [
            fixture.root.join("share/missing"),
            file,
            fixture.root.join("share/escape"),
            fixture.root.join("share/../share/selected"),
            fixture.root.join("share/selected\n"),
            PathBuf::from("relative"),
        ] {
            stage_install_directory(&fixture.var, &fixture.share, &selected).unwrap();
            assert!(fixture.var.join(PENDING_FILE).is_file());
            let warning = stage_install_directory(&fixture.var, &fixture.share, &path)
                .unwrap()
                .expect("invalid selection must report that binding was skipped");
            assert!(warning.contains("授权与备份"));
            assert!(!warning.contains(path.to_str().unwrap()));
            assert!(!fixture.var.join(PENDING_FILE).exists());
            apply_pending_install_directory(&fixture.var, &fixture.share).unwrap();
            assert_eq!(std::fs::read(&fixture.agent).unwrap(), before);
        }
    }

    #[test]
    fn recheck_does_not_follow_a_replaced_directory_or_change_an_existing_agent() {
        let fixture = Fixture::new("replaced");
        let selected = fixture.root.join("share/selected");
        std::fs::create_dir(&selected).unwrap();
        let before = std::fs::read(&fixture.agent).unwrap();
        stage_install_directory(&fixture.var, &fixture.share, &selected).unwrap();
        std::fs::remove_dir(&selected).unwrap();
        std::os::unix::fs::symlink(&fixture.share, &selected).unwrap();
        let warning = apply_pending_install_directory(&fixture.var, &fixture.share)
            .unwrap()
            .unwrap();
        assert!(warning.contains("实际路径已改变"));
        assert_eq!(std::fs::read(&fixture.agent).unwrap(), before);
        assert!(!fixture.var.join(PENDING_FILE).exists());
    }

    #[test]
    fn shared_root_alias_accepts_canonical_pending_path_but_never_the_filesystem_root() {
        let fixture = Fixture::new("alias");
        let alias = fixture.root.join("alias");
        std::os::unix::fs::symlink(fixture.root.join("share"), &alias).unwrap();
        let roots = [alias.clone()];
        let selected = directory_health(&alias.join(".qwenpaw"), &roots).unwrap();
        assert_eq!(selected.path, fixture.share);
        assert_eq!(directory_health(&selected.path, &roots).unwrap(), selected);
        assert!(directory_health(&fixture.share, &[PathBuf::from("/")]).is_err());
    }

    #[test]
    fn cannot_silently_skip_pending_storage_failures_or_overwrite_full_lists() {
        let fixture = Fixture::new("storage");
        let selected = fixture.root.join("share/selected");
        std::fs::create_dir(&selected).unwrap();
        let original = json!({"project_dirs": (0..MAX_PROJECT_DIRS)
            .map(|i| fixture.root.join(format!("share/{i}"))).collect::<Vec<_>>()})
        .to_string();
        std::fs::write(&fixture.agent, &original).unwrap();
        stage_install_directory(&fixture.var, &fixture.share, &selected).unwrap();
        let warning = apply_pending_install_directory(&fixture.var, &fixture.share)
            .unwrap()
            .unwrap();
        assert!(warning.contains("上限"));
        assert_eq!(std::fs::read_to_string(&fixture.agent).unwrap(), original);
        let pending = fixture.var.join(PENDING_FILE);
        std::fs::create_dir(&pending).unwrap();
        assert!(stage_install_directory(&fixture.var, &fixture.share, &selected).is_err());
        assert!(stage_install_directory(&fixture.var, &fixture.share, &fixture.root).is_err());
        assert!(apply_pending_install_directory(&fixture.var, &fixture.share).is_err());
        assert!(pending.is_dir());
    }

    #[test]
    fn malformed_agent_config_fails_closed_and_retains_pending_value() {
        let fixture = Fixture::new("malformed");
        let selected = fixture.root.join("share/selected");
        std::fs::create_dir(&selected).unwrap();
        let original = b"{\"id\":\"default\",\"project_dirs\":{}}";
        std::fs::write(&fixture.agent, original).unwrap();
        stage_install_directory(&fixture.var, &fixture.share, selected.to_str().unwrap()).unwrap();
        assert!(apply_pending_install_directory(&fixture.var, &fixture.share).is_err());
        assert_eq!(std::fs::read(&fixture.agent).unwrap(), original);
        assert!(fixture.var.join(PENDING_FILE).is_file());
    }
}
