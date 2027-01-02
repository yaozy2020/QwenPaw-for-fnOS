mod components;
pub(crate) mod official;
mod verified;
pub(crate) use components::{capabilities, check_entry, installed_version};
use verified::{Pass, VerifiedPayload};

use super::{InstallChannel, TxPhase, VenvTxRecord};
use crate::version::has_bundled_patch;
use ring::digest::{digest, SHA256};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{Read, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
    path::{Component, Path, PathBuf},
};

const MARKER_FILE: &str = ".qwenpaw-base-path-patch";
const MAX_MANIFEST_BYTES: usize = 4 * 1024 * 1024;
const MAX_MANIFEST_FILES: usize = 4096;
const MAX_MANIFEST_DELETE_FILES: usize = 12_288;
const MAX_PAYLOAD_FILE_BYTES: usize = 16 * 1024 * 1024;
const MAX_PAYLOAD_BYTES: usize = 128 * 1024 * 1024;

#[cfg(test)]
thread_local! {
    static INFLATIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[derive(Deserialize)]
struct Manifest {
    schema_version: u32,
    base_version: String,
    files: Vec<ManifestFile>,
    #[serde(default)]
    console_complete: bool,
    #[serde(default)]
    delete_files: Vec<ManifestDelete>,
    #[serde(default)]
    equivalent_runtime_fingerprints: Vec<String>,
}

#[derive(Deserialize)]
struct ManifestFile {
    path: String,
    original_sha256: Option<String>,
    sha256: String,
    #[serde(default)]
    previous_sha256: Vec<String>,
}

#[derive(Deserialize)]
struct ManifestDelete {
    path: String,
    original_sha256: String,
    #[serde(default)]
    previous_sha256: Vec<String>,
}

pub(crate) struct BasePathPatch {
    root: PathBuf,
    verified: Option<VerifiedPayload>,
    fingerprint: String,
    console_complete: bool,
    equivalent_runtime_fingerprints: Vec<String>,
    base_version: String,
    files: Vec<ManifestFile>,
    delete_files: Vec<ManifestDelete>,
}

fn channel_base_version(channel: &InstallChannel) -> Option<&str> {
    match channel {
        InstallChannel::Exact(version) if version == "2.3.0" || has_bundled_patch(version) => {
            Some(version)
        }
        _ => None,
    }
}

pub(crate) fn for_channel(channel: &InstallChannel) -> Result<Option<BasePathPatch>, String> {
    load_channel(channel, &mut Pass::Stored)
}

fn load_channel(
    channel: &InstallChannel,
    pass: &mut Pass<'_>,
) -> Result<Option<BasePathPatch>, String> {
    let Some(base_version) = channel_base_version(channel) else {
        return Ok(None);
    };
    let explicit = std::env::var_os("QWENPAW_BASE_PATH_PATCH").map(PathBuf::from);
    let root = explicit.clone().unwrap_or_else(|| {
        let appdest = std::env::var_os("TRIM_APPDEST")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/var/apps/qwenpaw/target"));
        appdest.join(format!("www/patches/qwenpaw-{base_version}-base-path"))
    });
    if explicit.is_none() && !root.exists() {
        return Ok(None);
    }
    BasePathPatch::load(&root, channel, pass)
}

pub(super) struct InstallPlan<'a> {
    pub(super) version: &'a str,
    pub(super) patch: Option<BasePathPatch>,
}

impl<'a> InstallPlan<'a> {
    fn inspect(channel: &'a InstallChannel) -> Result<Self, String> {
        Self::load(channel, &mut Pass::Stored)
    }

    pub(super) fn prepare(channel: &'a InstallChannel, var: &Path) -> Result<Self, String> {
        let mut verified = VerifiedPayload::new(var);
        let mut plan = Self::load(channel, &mut Pass::Verify(&mut verified))?;
        if let Some(patch) = &mut plan.patch {
            verified.seal()?;
            patch.verified = Some(verified);
        }
        Ok(plan)
    }

    fn load(channel: &'a InstallChannel, pass: &mut Pass<'_>) -> Result<Self, String> {
        let InstallChannel::Exact(version) = channel else {
            return Err("安装计划需要已解析的精确版本".into());
        };
        if crate::version::exact_version(version).as_ref() != Some(version) {
            return Err("安装计划版本未规范化".into());
        }
        let patch = load_channel(channel, pass)?;
        if has_bundled_patch(version) && patch.is_none() {
            return Err("已适配内核缺少补丁目录，拒绝未锁定安装".into());
        }
        if let Some(patch) = &patch {
            if !patch.includes_console() || (patch.external_console() && !patch.console_complete) {
                return Err("base-path 补丁缺少配套的预构建 Console".into());
            }
            if patch.external_console() {
                patch.walk_payload(true, pass, |_, _| Ok(()))?;
            }
        }
        let plan = Self { version, patch };
        plan.requirements_lock()?;
        plan.bootstrap_lock()?;
        Ok(plan)
    }

    pub(super) fn requirements_lock(&self) -> Result<Option<PathBuf>, String> {
        self.patch
            .as_ref()
            .map(BasePathPatch::requirements_lock)
            .transpose()
    }

    pub(super) fn bootstrap_lock(&self) -> Result<PathBuf, String> {
        if let Some(patch) = self
            .patch
            .as_ref()
            .filter(|p| has_bundled_patch(&p.base_version))
        {
            return patch.bootstrap_lock();
        }
        // Unadapted kernels still use the bundled installer's hash lock only.
        bootstrap_lock()
    }
}

pub(crate) fn bootstrap_lock() -> Result<PathBuf, String> {
    let version = crate::version::verified_kernel_version();
    bootstrap_lock_for(version)
}

fn bootstrap_lock_for(version: &str) -> Result<PathBuf, String> {
    let channel = InstallChannel::Exact(version.into());
    #[cfg(test)]
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crate root")
        .join(format!("patches/qwenpaw-{version}-base-path"));
    #[cfg(not(test))]
    let packaged_root = std::env::var_os("TRIM_APPDEST")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/var/apps/qwenpaw/target"))
        .join(format!("www/patches/qwenpaw-{version}-base-path"));
    #[cfg(test)]
    let packaged_root = root;
    let root = std::env::var_os("QWENPAW_BASE_PATH_PATCH")
        .map(PathBuf::from)
        .unwrap_or(packaged_root);
    let patch = BasePathPatch::from_root(&root, &channel)?
        .ok_or_else(|| "安装器哈希锁缺少适配载荷".to_string())?;
    patch.requirements_lock()?;
    patch.bootstrap_lock()
}

impl BasePathPatch {
    fn checked_lock(&self, name: &str) -> Result<(PathBuf, Vec<u8>), String> {
        let file = self
            .files
            .iter()
            .find(|f| f.path == name)
            .ok_or_else(|| format!("适配清单缺少依赖锁: {name}"))?;
        let path = existing_target(&self.root, &Path::new("payload").join(name))?
            .ok_or_else(|| format!("已适配内核缺少依赖锁: {name}"))?;
        let bytes = read_regular(&path, MAX_PAYLOAD_FILE_BYTES)?;
        if sha256(&bytes) != file.sha256 {
            return Err(format!("依赖锁哈希不匹配: {name}"));
        }
        Ok((path, bytes))
    }

    fn requirements_lock(&self) -> Result<PathBuf, String> {
        let (path, bytes) = self.checked_lock("app/requirements.lock")?;
        validate_requirements(&bytes, &self.base_version)?;
        Ok(path)
    }

    fn bootstrap_lock(&self) -> Result<PathBuf, String> {
        let (path, raw) = self.checked_lock("app/bootstrap.lock")?;
        let text = std::str::from_utf8(&raw).map_err(|_| "安装器依赖锁不是 UTF-8".to_string())?;
        validate_target(text, &self.base_version)?;
        for package in ["pip", "uv"] {
            let prefix = format!("{package}==");
            let pins = text
                .lines()
                .filter(|line| line.starts_with(&prefix))
                .count();
            if pins != 1 {
                return Err(format!("依赖锁缺少 {package} 的唯一精确版本"));
            }
        }
        Ok(path)
    }
}

fn validate_target(text: &str, version: &str) -> Result<(), String> {
    let target = crate::target_profile::CURRENT;
    let header = format!(
        "# fnOS {} {} qwenpaw=={version}",
        target.arch, target.python_abi
    );
    if text.starts_with("# fnOS ") && text.lines().next() != Some(header.as_str()) {
        return Err(format!("依赖锁平台不匹配，请安装 {} 版外壳", target.arch));
    }
    Ok(())
}

fn validate_requirements(raw: &[u8], version: &str) -> Result<(), String> {
    let text = std::str::from_utf8(raw).map_err(|_| "依赖锁不是 UTF-8".to_string())?;
    validate_target(text, version)?;
    let mut pins = text
        .lines()
        .map(str::trim)
        .filter(|line| line.starts_with("qwenpaw=="));
    let expected = format!("qwenpaw=={version}");
    if pins
        .next()
        .and_then(|line| line.split_ascii_whitespace().next())
        != Some(expected.as_str())
        || pins.next().is_some()
    {
        return Err("依赖锁未精确匹配目标版本".into());
    }
    Ok(())
}

pub(crate) fn active(venv: &Path) -> bool {
    fs::symlink_metadata(venv.join(MARKER_FILE))
        .map(|metadata| metadata.file_type().is_file())
        .unwrap_or(false)
}

impl BasePathPatch {
    pub(crate) fn from_root(root: &Path, channel: &InstallChannel) -> Result<Option<Self>, String> {
        Self::load(root, channel, &mut Pass::Full)
    }

    fn load(
        root: &Path,
        channel: &InstallChannel,
        pass: &mut Pass<'_>,
    ) -> Result<Option<Self>, String> {
        let Some(base_version) = channel_base_version(channel) else {
            return Ok(None);
        };
        require_directory(root)?;
        pass.track(root)?;
        let manifest_path = root.join("manifest.json");
        pass.track(&manifest_path)?;
        let raw = read_regular(&manifest_path, MAX_MANIFEST_BYTES)?;
        let fingerprint = sha256(&raw);
        let mut manifest: Manifest = serde_json::from_slice(&raw)
            .map_err(|error| format!("base-path 补丁清单不是有效 JSON: {error}"))?;
        if manifest.schema_version != 1 || manifest.base_version != base_version {
            return Err("base-path 补丁清单版本不兼容".into());
        }
        if manifest.files.is_empty()
            || manifest.files.len() > MAX_MANIFEST_FILES
            || manifest.delete_files.len() > MAX_MANIFEST_DELETE_FILES
        {
            return Err("base-path 补丁清单文件数量无效".into());
        }
        if manifest.console_complete
            && !manifest
                .files
                .iter()
                .any(|file| file.path == "console/index.html")
        {
            return Err("完整 Console 补丁清单缺少 console/index.html".into());
        }
        let mut paths = BTreeSet::new();
        for file in &mut manifest.files {
            insert_manifest_path(&mut paths, &file.path)?;
            normalize_digest(&mut file.sha256)?;
            if let Some(original) = &mut file.original_sha256 {
                normalize_digest(original)?;
            }
            for previous in &mut file.previous_sha256 {
                normalize_digest(previous)?;
            }
        }
        for file in &mut manifest.delete_files {
            insert_manifest_path(&mut paths, &file.path)?;
            if !file.path.starts_with("console/") {
                return Err("base-path 删除清单只能包含 Console 文件".into());
            }
            normalize_digest(&mut file.original_sha256)?;
            for previous in &mut file.previous_sha256 {
                normalize_digest(previous)?;
            }
        }
        for path in &paths {
            if Path::new(path)
                .ancestors()
                .skip(1)
                .any(|parent| paths.contains(&parent.to_string_lossy().into_owned()))
            {
                return Err(format!("base-path 补丁清单文件路径相互嵌套: {path}"));
            }
        }
        for fingerprint in &mut manifest.equivalent_runtime_fingerprints {
            normalize_digest(fingerprint)?;
        }
        let patch = Self {
            root: root.to_path_buf(),
            verified: None,
            fingerprint,
            console_complete: manifest.console_complete,
            equivalent_runtime_fingerprints: manifest.equivalent_runtime_fingerprints,
            base_version: base_version.into(),
            files: manifest.files,
            delete_files: manifest.delete_files,
        };
        patch.walk_payload(false, pass, |_, _| Ok(()))?;
        Ok(Some(patch))
    }

    pub(super) fn recheck_inputs(&self) -> Result<(), String> {
        if let Some(verified) = &self.verified {
            verified.recheck()?;
        }
        Ok(())
    }

    fn external_console(&self) -> bool {
        has_bundled_patch(&self.base_version)
    }

    fn runtime_files(&self) -> impl Iterator<Item = &ManifestFile> {
        self.files
            .iter()
            .filter(|file| !self.external_console() || !file.path.starts_with("console/"))
    }

    fn runtime_deletes(&self) -> &[ManifestDelete] {
        if self.external_console() {
            &[]
        } else {
            &self.delete_files
        }
    }

    pub(crate) fn needs_apply(&self, venv: &Path) -> Result<bool, String> {
        let marker = venv.join(MARKER_FILE);
        match fs::symlink_metadata(&marker) {
            Ok(metadata) if metadata.file_type().is_file() => {}
            Ok(_) => return Err("base-path 补丁指纹路径不是普通文件".into()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(true),
            Err(error) => return Err(format!("检查 base-path 补丁指纹失败: {error}")),
        }
        let current = read_regular(&marker, MAX_MANIFEST_BYTES)?;
        let current = std::str::from_utf8(&current)
            .map_err(|error| format!("读取 base-path 补丁指纹失败: {error}"))?;
        let current = current.trim();
        if let Some(matches) = self.components_current(venv, current)? {
            return Ok(!matches);
        }
        if current == self.fingerprint
            || self
                .equivalent_runtime_fingerprints
                .iter()
                .any(|f| f == current)
        {
            return Ok(false);
        }
        Ok(!self.legacy_runtime_matches(venv, current)?)
    }

    pub(crate) fn includes_console(&self) -> bool {
        self.files
            .iter()
            .any(|file| file.path.starts_with("console/"))
    }

    fn walk_payload(
        &self,
        console_only: bool,
        pass: &mut Pass<'_>,
        mut consume: impl FnMut(&ManifestFile, &[u8]) -> Result<(), String>,
    ) -> Result<(), String> {
        require_directory(&self.root)?;
        let payload = self.root.join("payload");
        require_directory(&payload)?;
        let runtime_only = self.external_console() && !console_only;
        let storage = self.root.join("console-storage");
        let packed = !runtime_only
            && match fs::symlink_metadata(&storage) {
                Ok(_) => {
                    pass.track(&storage)?;
                    if read_regular(&storage, 32)? != b"sha256-gzip-v1\n" {
                        return Err("未知 Console 存储格式".into());
                    }
                    true
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
                Err(error) => return Err(format!("无法读取 Console 存储格式: {error}")),
            };
        let objects = self
            .root
            .parent()
            .ok_or("补丁目录缺少父目录")?
            .join("console-sha256");
        if packed {
            require_directory(&objects)?;
            pass.track(&objects)?;
        }
        // A packed Console references only validated SHA256 names in the sibling directory.
        // Each version still validates its own manifest independently of every other version.
        let expected: BTreeMap<_, _> = self
            .files
            .iter()
            .map(|file| (file.path.as_str(), file.sha256.as_str()))
            .collect();
        let mut pending = vec![payload.clone()];
        let mut entries = 0;
        while let Some(directory) = pending.pop() {
            pass.track(&directory)?;
            require_directory(&directory)?;
            for entry in fs::read_dir(&directory)
                .map_err(|error| format!("读取补丁载荷目录失败: {error}"))?
            {
                let entry = entry.map_err(|error| format!("读取补丁载荷条目失败: {error}"))?;
                entries += 1;
                let path = entry.path();
                let relative = path
                    .strip_prefix(&payload)
                    .map_err(|error| format!("补丁载荷路径越界: {error}"))?;
                if runtime_only && relative == Path::new("console") {
                    continue;
                }
                if entries > MAX_MANIFEST_FILES * 8 || relative.components().count() > 64 {
                    return Err("base-path 补丁载荷目录超过限制".into());
                }
                let kind = entry
                    .file_type()
                    .map_err(|error| format!("检查补丁载荷条目失败: {error}"))?;
                if kind.is_dir() {
                    pending.push(path);
                } else if !kind.is_file() {
                    return Err(format!(
                        "补丁载荷不是普通文件或实际目录: {}",
                        path.display()
                    ));
                } else if !relative
                    .to_str()
                    .map(|name| {
                        expected.contains_key(name) && !(packed && name.starts_with("console/"))
                    })
                    .unwrap_or(false)
                {
                    return Err(format!("补丁载荷包含清单外文件: {}", relative.display()));
                }
            }
        }
        let mut total = 0;
        for file in &self.files {
            if self.external_console() && file.path.starts_with("console/") != console_only {
                continue;
            }
            let relative = relative_payload_path(&file.path)?;
            let console = packed && file.path.starts_with("console/");
            let gzip = format!("{}.gz", file.path);
            let gzip_digest = expected
                .get(gzip.as_str())
                .filter(|_| console && !file.path.ends_with(".gz") && !file.path.ends_with(".br"));
            let patched = if let Some(digest) = gzip_digest {
                if matches!(pass, Pass::Stored) {
                    // The paired .gz is a separate manifest entry with its own stored hash.
                    continue;
                }
                pass.decode(&objects, digest, &gzip)?
            } else {
                let source = if console {
                    objects.join(&file.sha256)
                } else {
                    existing_target(&payload, relative)?
                        .ok_or_else(|| format!("base-path 补丁源文件缺失: {}", file.path))?
                };
                pass.track(&source)?;
                read_regular(&source, MAX_PAYLOAD_FILE_BYTES)?
            };
            if sha256(&patched) != file.sha256 {
                return Err(format!("base-path 补丁文件哈希不匹配: {}", file.path));
            }
            total += patched.len();
            if total > MAX_PAYLOAD_BYTES {
                return Err("base-path 补丁载荷总大小超过限制".into());
            }
            consume(file, &patched)?;
        }
        Ok(())
    }

    pub(crate) fn apply(&self, venv: &Path) -> Result<(), String> {
        self.recheck_inputs()?;
        if !self.runtime_deletes().is_empty() {
            require_prepared_staging(venv, &self.base_version)?;
        }
        let package = python_package(venv)?;
        let manifest = read_regular(&self.root.join("manifest.json"), MAX_MANIFEST_BYTES)?;
        if sha256(&manifest) != self.fingerprint {
            return Err("安装期间 base-path 补丁清单发生变化".into());
        }
        drop(manifest);
        // The new venv owns the scratch directory. Stage only verified changes, one file
        // at a time. Never reopen the source or touch the package before full validation.
        let mut changes = PatchChanges::new(venv)?;
        let mut pass = self.verified.as_ref().map_or(Pass::Full, Pass::Reuse);
        self.walk_payload(false, &mut pass, |file, data| {
            let relative = relative_payload_path(&file.path)?;
            match existing_target(&package, relative)? {
                Some(target) => {
                    let current_hash = sha256(&read_regular(&target, MAX_PAYLOAD_FILE_BYTES)?);
                    if current_hash == file.sha256 {
                        let meta = fs::symlink_metadata(&target)
                            .map_err(|e| format!("检查内核补丁权限 {} 失败: {e}", file.path))?;
                        if meta.is_file() && meta.permissions().mode() & 0o7777 == 0o644 {
                            return Ok(());
                        }
                    } else if file.original_sha256.as_ref() != Some(&current_hash)
                        && !file.previous_sha256.contains(&current_hash)
                    {
                        return Err(format!("官方内核文件已被修改，拒绝覆盖: {}", file.path));
                    }
                }
                None if file.original_sha256.is_some() => {
                    return Err(format!("官方内核文件缺失: {}", file.path));
                }
                None => {}
            }
            changes.stage(relative, data)
        })?;
        for file in self.runtime_deletes() {
            check_delete_target(&package, file)?;
        }
        self.recheck_inputs()?;
        changes.apply(&package)?;
        for file in self.runtime_deletes() {
            // Recheck the directory chain and hash immediately before removing this file.
            if let Some(target) = check_delete_target(&package, file)? {
                fs::remove_file(&target)
                    .map_err(|error| format!("删除旧 Console 文件 {} 失败: {error}", file.path))?;
            }
        }
        self.record_components(venv)?;
        let marker = venv.join(MARKER_FILE);
        super::atomic_write_0600(
            &marker.to_string_lossy(),
            &format!("{}\n", self.fingerprint),
        )
        .map_err(|error| format!("写入 base-path 补丁指纹失败: {error}"))?;
        Ok(())
    }
}

// Keep scratch files on the same filesystem as the package so publication is a
// rename, not a second copy. Never reuse or recursively delete a pre-existing path.
struct PatchChanges {
    dir: PathBuf,
    files: Vec<(PathBuf, PathBuf)>,
}

impl PatchChanges {
    fn new(venv: &Path) -> Result<Self, String> {
        let dir = venv.join(".qwenpaw-patch-tmp");
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&dir)
            .map_err(|e| format!("创建补丁暂存目录失败: {e}"))?;
        Ok(Self {
            dir,
            files: Vec::new(),
        })
    }

    fn stage(&mut self, relative: &Path, data: &[u8]) -> Result<(), String> {
        let path = self.dir.join(self.files.len().to_string());
        let mut output = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .map_err(|e| format!("创建内核补丁 {} 失败: {e}", relative.display()))?;
        self.files.push((path, relative.to_path_buf()));
        output
            .write_all(data)
            .and_then(|()| output.set_permissions(fs::Permissions::from_mode(0o644)))
            .map_err(|e| format!("暂存内核补丁 {} 失败: {e}", relative.display()))
    }

    fn apply(mut self, package: &Path) -> Result<(), String> {
        for (path, relative) in &self.files {
            ensure_parent_directories(package, relative)?;
            fs::rename(path, package.join(relative))
                .map_err(|e| format!("写入内核补丁 {} 失败: {e}", relative.display()))?;
        }
        self.files.clear();
        // Never commit a new environment containing leftover scratch entries.
        fs::remove_dir(std::mem::take(&mut self.dir))
            .map_err(|e| format!("清理补丁暂存目录失败: {e}"))
    }
}

impl Drop for PatchChanges {
    fn drop(&mut self) {
        // Best-effort cleanup on error. The outer venv transaction owns rollback.
        if !self.dir.as_os_str().is_empty() {
            for (path, _) in &self.files {
                let _ = fs::remove_file(path);
            }
            let _ = fs::remove_dir(&self.dir);
        }
    }
}

fn normalize_digest(value: &mut str) -> Result<(), String> {
    if value.len() != 64 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("base-path 补丁清单包含无效 SHA256".into());
    }
    value.make_ascii_lowercase();
    Ok(())
}

fn insert_manifest_path(paths: &mut BTreeSet<String>, value: &str) -> Result<(), String> {
    relative_payload_path(value)?;
    if !paths.insert(value.to_string()) {
        return Err(format!("base-path 补丁清单包含重复路径: {value}"));
    }
    Ok(())
}

fn relative_payload_path(value: &str) -> Result<&Path, String> {
    let path = Path::new(value);
    let mut components = path.components();
    let valid_root = matches!(components.next(), Some(Component::Normal(root)) if root == "app" || root == "browser" || root == "cli" || root == "console" || root == "pawapp");
    let extra_client = matches!(
        value,
        "agents/tools/agent_management.py"
            | "utils/startup_display.py"
            | "agents/memory/proactive/proactive_responder.py"
            | "envs/store.py"
            | "tauri/entry.py"
            | "utils/runtime_api.py"
            | "channel_protocol/models.py"
            | "official_channels/voice-0.1.0.zip"
            | "official_channels/voice-0.1.2.zip"
            | "official_channels/voice-0.1.4.zip"
            | "app/api_server.py"
            | "app/routers/remote_access.py"
            | "cli/hub_cmd.py"
            | "cli/main.py"
            | "cli/providers_cmd.py"
            | "cli/update_cmd.py"
            | "config/config.py"
            | "config/utils.py"
            | "envs/registry.py"
            | "plugins/_channel_ingress.py"
            | "plugins/channel_ingress.py"
            | "remote_access/enrollment.py"
            | "remote_access/operation_dispatcher.py"
            | "providers/anthropic_provider.py"
            | "providers/gemini_provider.py"
            | "providers/adapters/anthropic.py"
            | "providers/model_error_policy.py"
    );
    if !(valid_root || extra_client)
        || !value.contains('/')
        || value.len() > 4096
        || value.contains(['\\', ':'])
        || value.chars().any(char::is_control)
        || value.split('/').any(|part| matches!(part, "" | "." | ".."))
        || components.any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err(format!("base-path 补丁路径越界: {value}"));
    }
    Ok(path)
}

fn require_directory(path: &Path) -> Result<(), String> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| format!("无法检查目录 {}: {error}", path.display()))?;
    if !metadata.file_type().is_dir() {
        return Err(format!("不是实际目录: {}", path.display()));
    }
    Ok(())
}

pub(crate) fn read_regular(path: &Path, maximum: usize) -> Result<Vec<u8>, String> {
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|error| format!("无法打开普通文件 {}: {error}", path.display()))?;
    let metadata = file
        .metadata()
        .map_err(|error| format!("无法检查普通文件 {}: {error}", path.display()))?;
    if !metadata.file_type().is_file() {
        return Err(format!("不是普通文件: {}", path.display()));
    }
    if metadata.len() > maximum as u64 {
        return Err(format!("文件超过大小限制: {}", path.display()));
    }
    // Reserve one extra byte for the EOF probe, avoiding a growth allocation for
    // large files. The read remains bounded even if the source changes size.
    let mut data = Vec::with_capacity(metadata.len() as usize + 1);
    file.take(maximum as u64 + 1)
        .read_to_end(&mut data)
        .map_err(|error| format!("读取文件 {} 失败: {error}", path.display()))?;
    if data.len() > maximum {
        return Err(format!("文件超过大小限制: {}", path.display()));
    }
    Ok(data)
}

// None means a missing target or parent, never a symlink or a non-directory parent.
fn existing_target(package: &Path, relative: &Path) -> Result<Option<PathBuf>, String> {
    require_directory(package)?;
    let mut current = package.to_path_buf();
    for component in relative.components() {
        let Component::Normal(name) = component else {
            return Err("内核补丁路径无效".into());
        };
        current.push(name);
        match fs::symlink_metadata(&current) {
            Ok(metadata) if current == package.join(relative) => {
                if !metadata.file_type().is_file() {
                    return Err(format!("内核补丁目标不是普通文件: {}", current.display()));
                }
                return Ok(Some(current));
            }
            Ok(metadata) if metadata.file_type().is_dir() => {}
            Ok(_) => return Err(format!("内核补丁父路径不是实际目录: {}", current.display())),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(format!("检查内核补丁路径失败: {error}")),
        }
    }
    Err("内核补丁路径为空".into())
}

fn check_delete_target(package: &Path, file: &ManifestDelete) -> Result<Option<PathBuf>, String> {
    let relative = relative_payload_path(&file.path)?;
    let Some(target) = existing_target(package, relative)? else {
        return Ok(None);
    };
    let current_hash = sha256(&read_regular(&target, MAX_PAYLOAD_FILE_BYTES)?);
    if current_hash != file.original_sha256 && !file.previous_sha256.contains(&current_hash) {
        return Err(format!("旧 Console 文件已被修改，拒绝删除: {}", file.path));
    }
    Ok(Some(target))
}

fn require_prepared_staging(venv: &Path, base_version: &str) -> Result<(), String> {
    require_directory(venv)?;
    let tx_id = venv
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.strip_prefix(".venv.staging."))
        .filter(|id| {
            !id.is_empty()
                && id.len() <= 128
                && id
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-'))
        })
        .ok_or("删除旧 Console 文件只允许在 venv 事务 staging 中执行")?;
    let parent = venv.parent().ok_or("venv staging 缺少父目录")?;
    let raw = read_regular(
        &parent.join(format!(".venv.transaction.{tx_id}.json")),
        64 * 1024,
    )?;
    let record: VenvTxRecord = serde_json::from_slice(&raw)
        .map_err(|error| format!("无法读取 Console 清理所属的 venv 事务: {error}"))?;
    if !record.valid_schema()
        || record.tx_id != tx_id
        || record.phase != TxPhase::Prepared
        || record.target_version != base_version
        || record.staged != venv
        || record.active.parent() != Some(parent)
        || record.active == record.staged
        || record.active == record.backup
        || record.backup != parent.join(format!(".venv.rollback.{tx_id}"))
    {
        return Err(format!(
            "Console 清理目标不属于已准备的 {base_version} venv 事务"
        ));
    }
    Ok(())
}

pub(crate) fn python_package(venv: &Path) -> Result<PathBuf, String> {
    require_directory(venv)?;
    let lib = venv.join("lib");
    require_directory(&lib)?;
    let mut packages = Vec::new();
    for entry in fs::read_dir(&lib).map_err(|error| format!("读取 venv lib 目录失败: {error}"))?
    {
        let entry = entry.map_err(|error| format!("读取 venv lib 条目失败: {error}"))?;
        let name = entry.file_name();
        if !name.to_string_lossy().starts_with("python3.") {
            continue;
        }
        require_directory(&entry.path())?;
        let site = entry.path().join("site-packages");
        match fs::symlink_metadata(&site) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            _ => require_directory(&site)?,
        }
        let package = site.join("qwenpaw");
        match fs::symlink_metadata(&package) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            _ => require_directory(&package)?,
        }
        packages.push(package);
    }
    if packages.len() == 1 {
        Ok(packages.remove(0))
    } else {
        Err("无法唯一确定 venv 内的 qwenpaw 包目录".into())
    }
}

fn ensure_parent_directories(package: &Path, relative: &Path) -> Result<(), String> {
    require_directory(package)?;
    let mut current = package.to_path_buf();
    for component in relative.parent().into_iter().flat_map(Path::components) {
        let Component::Normal(name) = component else {
            return Err("内核补丁父路径无效".into());
        };
        current.push(name);
        match fs::symlink_metadata(&current) {
            Ok(metadata) if metadata.file_type().is_dir() => {}
            Ok(_) => {
                return Err(format!("内核补丁父路径不是实际目录: {}", current.display()));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                fs::create_dir(&current).map_err(|error| {
                    format!("创建内核补丁父目录失败 {}: {error}", current.display())
                })?;
            }
            Err(error) => {
                return Err(format!(
                    "检查内核补丁父目录失败 {}: {error}",
                    current.display()
                ));
            }
        }
    }
    Ok(())
}

fn sha256(data: &[u8]) -> String {
    digest(&SHA256, data)
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::digest::{digest, SHA256};

    fn sha256(data: &[u8]) -> String {
        hex(digest(&SHA256, data).as_ref())
    }

    fn hex(data: &[u8]) -> String {
        data.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    fn fixture(label: &str) -> (PathBuf, PathBuf, PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "qwenpaw-base-path-patch-{label}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let root = dir.join("patch");
        let venv = dir.join("venv");
        let package = venv.join("lib/python3.12/site-packages/qwenpaw");
        std::fs::create_dir_all(root.join("payload/app")).unwrap();
        std::fs::create_dir_all(package.join("app")).unwrap();
        (root, venv, package)
    }

    fn write_manifest(root: &Path, original: &[u8], patched: &[u8]) {
        std::fs::write(root.join("payload/app/_app.py"), patched).unwrap();
        let manifest = serde_json::json!({
            "schema_version": 1,
            "base_version": "2.3.0",
            "files": [{
                "path": "app/_app.py",
                "original_sha256": sha256(original),
                "sha256": sha256(patched),
            }]
        });
        std::fs::write(
            root.join("manifest.json"),
            serde_json::to_vec_pretty(&manifest).unwrap(),
        )
        .unwrap();
    }

    fn edit_manifest(root: &Path, edit: impl FnOnce(&mut serde_json::Value)) {
        let path = root.join("manifest.json");
        let mut manifest = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        edit(&mut manifest);
        fs::write(path, serde_json::to_vec_pretty(&manifest).unwrap()).unwrap();
    }

    fn load_patch(root: &Path) -> BasePathPatch {
        BasePathPatch::from_root(root, &InstallChannel::Exact("2.3.0".into()))
            .unwrap()
            .unwrap()
    }

    #[test]
    fn shipping_payload_is_accepted_by_the_install_validator() {
        let version = crate::version::verified_kernel_version();
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join(format!("../patches/qwenpaw-{version}-base-path"));
        let patch = BasePathPatch::from_root(&root, &InstallChannel::Exact(version.into()))
            .unwrap()
            .unwrap();
        assert!(patch.includes_console());
        assert!(patch.requirements_lock().unwrap().is_file());
    }

    #[test]
    fn foreign_target_lock_is_rejected_before_install() {
        let data = b"# fnOS foreign cp312 qwenpaw==2.3.1\nqwenpaw==2.3.1\n";
        assert!(validate_requirements(data, "2.3.1")
            .unwrap_err()
            .contains("平台"));
    }

    #[test]
    fn shipping_payloads_have_version_specific_bootstrap_locks() {
        for version in ["2.3.0.post1", "2.3.1", "2.3.1.post1"] {
            let channel = InstallChannel::Exact(version.into());
            let root = Path::new(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .unwrap()
                .join(format!("patches/qwenpaw-{version}-base-path"));
            let plan = InstallPlan {
                version,
                patch: BasePathPatch::from_root(&root, &channel).unwrap(),
            };
            assert!(plan.patch.as_ref().unwrap().supports_entry(), "{version}");
            assert_eq!(
                plan.bootstrap_lock().unwrap(),
                root.join("payload/app/bootstrap.lock")
            );
            assert_eq!(
                plan.requirements_lock().unwrap().unwrap(),
                root.join("payload/app/requirements.lock")
            );
        }
    }

    #[test]
    fn installed_post1_requires_the_console_auth_fix() {
        let (root, venv, _) = fixture("post1-console-auth-fix");
        let source =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../patches/qwenpaw-2.3.0.post1-base-path");
        let patch = BasePathPatch::from_root(&source, &InstallChannel::Exact("2.3.0.post1".into()))
            .unwrap()
            .unwrap();
        let marker = venv.join(MARKER_FILE);
        fs::write(
            &marker,
            "55899edb6e04bb6534642c95bf2dc38b71d9affd9e5f27a299c5a1cf21559daf\n",
        )
        .unwrap();
        assert!(patch.needs_apply(&venv).unwrap());
        fs::write(&marker, format!("{}\n", patch.fingerprint)).unwrap();
        assert!(!patch.needs_apply(&venv).unwrap());
        fs::write(&marker, "unknown-post1\n").unwrap();
        assert!(patch.needs_apply(&venv).unwrap());
        fs::remove_dir_all(root.parent().unwrap()).unwrap();
    }

    #[test]
    fn adapted_patch_root_is_required_for_locked_install() {
        let (root, _, _) = fixture("missing-patch-root");
        std::fs::remove_dir_all(&root).unwrap();
        let appdest = root.parent().unwrap().join("appdest");
        unsafe { std::env::set_var("TRIM_APPDEST", &appdest) };
        for version in ["2.3.0.post1", "2.3.1", "2.3.1.post1"] {
            let channel = InstallChannel::Exact(version.into());
            let error = InstallPlan::prepare(&channel, &std::env::temp_dir())
                .err()
                .unwrap();
            assert!(error.contains("缺少补丁目录"), "{error}");
        }
        for version in ["2.3.0", "2.3.1b2", "2.3.1b3", "2.3.1b4"] {
            let channel = InstallChannel::Exact(version.into());
            let plan = InstallPlan::prepare(&channel, &std::env::temp_dir()).unwrap();
            assert!(plan.patch.is_none());
            assert!(plan.requirements_lock().unwrap().is_none());
        }
        let _ = fs::remove_dir_all(root.parent().unwrap());
    }

    #[test]
    fn unresolved_selection_cannot_become_an_unlocked_plan() {
        for channel in [InstallChannel::Beta, InstallChannel::Latest] {
            assert!(InstallPlan::prepare(&channel, &std::env::temp_dir()).is_err());
        }
    }

    #[test]
    fn adapted_patch_requires_a_regular_requirements_lock() {
        let (root, _, _) = fixture("requirements-lock");
        write_manifest(&root, b"official", b"patched");
        let error = load_patch(&root).requirements_lock().unwrap_err();
        assert!(error.contains("缺少依赖锁"), "{error}");
        let lock = root.join("payload/app/requirements.lock");
        let pin = b"qwenpaw==2.3.0\n";
        fs::write(&lock, pin).unwrap();
        edit_manifest(&root, |manifest| {
            manifest["files"]
                .as_array_mut()
                .unwrap()
                .push(serde_json::json!({"path":"app/requirements.lock", "sha256":sha256(pin)}));
        });
        let patch = load_patch(&root);
        assert_eq!(patch.requirements_lock().unwrap(), lock);
        assert!(validate_requirements(pin, "2.3.1.post1")
            .unwrap_err()
            .contains("目标版本"));
        assert!(
            validate_requirements(b"qwenpaw==2.3.0\nqwenpaw==2.3.0\n", "2.3.0")
                .unwrap_err()
                .contains("目标版本")
        );
        fs::write(&lock, b"qwenpaw==2.3.0\n# changed\n").unwrap();
        assert!(patch.requirements_lock().unwrap_err().contains("哈希"));
        fs::remove_file(&lock).unwrap();
        let target = root.join("requirements.lock");
        fs::write(&target, pin).unwrap();
        std::os::unix::fs::symlink(&target, &lock).unwrap();
        assert!(patch.requirements_lock().is_err());
        let _ = fs::remove_dir_all(root.parent().unwrap());
    }

    #[test]
    fn install_rejects_changed_sources_before_writing_any_target() {
        let (root, venv, package) = fixture("changed-after-preflight");
        write_manifest(&root, b"official", b"patched");
        let target = package.join("app/_app.py");
        fs::write(&target, b"official").unwrap();
        let patch = load_patch(&root);
        fs::write(root.join("payload/app/_app.py"), b"changed").unwrap();
        assert!(patch.apply(&venv).unwrap_err().contains("哈希"));
        write_manifest(&root, b"official", b"changed");
        assert!(patch.apply(&venv).unwrap_err().contains("清单发生变化"));
        assert_eq!(fs::read(target).unwrap(), b"official");
        assert!(!active(&venv));
        fs::remove_dir_all(root.parent().unwrap()).unwrap();
    }

    fn staging_fixture(label: &str) -> (PathBuf, PathBuf, PathBuf) {
        let (root, active, _) = fixture(label);
        let parent = active.parent().unwrap().to_path_buf();
        let tx_id = "123.1";
        let staged = parent.join(format!(".venv.staging.{tx_id}"));
        fs::rename(&active, &staged).unwrap();
        let record = VenvTxRecord {
            schema_version: 1,
            tx_id: tx_id.into(),
            phase: TxPhase::Prepared,
            active,
            staged: staged.clone(),
            backup: parent.join(format!(".venv.rollback.{tx_id}")),
            had_active: false,
            was_running: None,
            desired_running: None,
            platform_start: false,
            target_version: "2.3.0".into(),
            pin_path: parent.join("qwenpaw-version"),
            previous_pin: None,
            resolved_version: None,
        };
        fs::write(
            parent.join(format!(".venv.transaction.{tx_id}.json")),
            serde_json::to_vec(&record).unwrap(),
        )
        .unwrap();
        let package = staged.join("lib/python3.12/site-packages/qwenpaw");
        (root, staged, package)
    }

    fn write_console_manifest(root: &Path) {
        write_manifest(root, b"official", b"patched");
        fs::create_dir_all(root.join("payload/console/assets")).unwrap();
        fs::write(root.join("payload/console/index.html"), b"new-index").unwrap();
        fs::write(root.join("payload/console/assets/new.js"), b"new-js").unwrap();
        edit_manifest(root, |manifest| {
            manifest["files"].as_array_mut().unwrap().extend([
                serde_json::json!({
                    "path": "console/index.html",
                    "original_sha256": sha256(b"official-index"),
                    "sha256": sha256(b"new-index"),
                }),
                serde_json::json!({
                    "path": "console/assets/new.js",
                    "original_sha256": null,
                    "sha256": sha256(b"new-js"),
                }),
            ]);
            manifest["delete_files"] = serde_json::json!([
                {"path": "console/assets/old.js", "original_sha256": sha256(b"old-js")},
                {"path": "console/assets/missing.js", "original_sha256": sha256(b"missing")},
            ]);
        });
    }

    fn write_official_console(package: &Path) {
        fs::create_dir_all(package.join("console/assets")).unwrap();
        fs::write(package.join("app/_app.py"), b"official").unwrap();
        fs::write(package.join("console/index.html"), b"official-index").unwrap();
        fs::write(package.join("console/assets/old.js"), b"old-js").unwrap();
        // A file unchanged from the wheel need not appear in the patch's files list.
        fs::write(package.join("console/assets/shared.js"), b"unchanged-wheel").unwrap();
    }

    #[test]
    fn packed_update_reuses_one_inflation_and_rejects_changed_inputs() {
        const TEST: &str = "install::base_path_patch::tests::packed_update_reuses_one_inflation_and_rejects_changed_inputs";
        let (root, venv, package) = fixture("packed-update");
        let dir = root.parent().unwrap();
        if std::env::var_os("QP_PACKED_TEST_CHILD").is_none() {
            let result = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", TEST, "--nocapture"])
                .env("QP_PACKED_TEST_CHILD", "1")
                .env("TRIM_APPDEST", dir)
                .env_remove("QWENPAW_BASE_PATH_PATCH")
                .status()
                .unwrap();
            fs::remove_dir_all(dir).unwrap();
            assert!(result.success());
            return;
        }
        let version = "2.3.1.post1";
        let channel = InstallChannel::Exact(version.into());
        let var = dir.join("var");
        fs::create_dir(&var).unwrap();
        let root = PathBuf::from(std::env::var_os("TRIM_APPDEST").unwrap())
            .join(format!("www/patches/qwenpaw-{version}-base-path"));
        let app = root.join("payload/app");
        fs::create_dir_all(&app).unwrap();
        let objects = root.parent().unwrap().join("console-sha256");
        fs::create_dir(&objects).unwrap();
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        encoder.write_all(b"official").unwrap();
        let gzip = encoder.finish().unwrap();
        let object = objects.join(sha256(&gzip));
        fs::write(&object, &gzip).unwrap();
        fs::write(root.join("console-storage"), b"sha256-gzip-v1\n").unwrap();
        let mut files = Vec::new();
        for (name, data) in [
            ("_app.py", "app"),
            ("console_static.py", "static"),
            ("bootstrap.lock", "pip==1\nuv==1\n"),
            ("requirements.lock", "qwenpaw==2.3.1.post1\n"),
        ] {
            fs::write(app.join(name), data).unwrap();
            fs::write(package.join("app").join(name), data).unwrap();
            files.push(
                serde_json::json!({"path":format!("app/{name}"),"sha256":sha256(data.as_bytes())}),
            );
        }
        for name in ["index.html", "assets/duplicate.html"] {
            files.push(
                serde_json::json!({"path":format!("console/{name}"),"sha256":sha256(b"official")}),
            );
            files.push(
                serde_json::json!({"path":format!("console/{name}.gz"),"sha256":sha256(&gzip)}),
            );
        }
        let manifest = serde_json::to_vec(
            &serde_json::json!({"schema_version":1,"base_version":version,
            "console_complete":true,"files":files}),
        )
        .unwrap();
        fs::write(root.join("manifest.json"), &manifest).unwrap();
        fs::write(venv.join(MARKER_FILE), sha256(&manifest)).unwrap();
        let dist = package
            .parent()
            .unwrap()
            .join(format!("qwenpaw-{version}.dist-info"));
        fs::create_dir(&dist).unwrap();
        fs::write(
            dist.join("METADATA"),
            format!("Name: qwenpaw\nVersion: {version}\n"),
        )
        .unwrap();
        let health = || {
            serde_json::to_value(capabilities(&venv, var.to_str().unwrap(), true, version)).unwrap()
        };
        let prepare = || InstallPlan::prepare(&channel, &var).unwrap().patch.unwrap();
        let damaged = prepare();
        damaged.verified.as_ref().unwrap().damage_cache();
        assert!(damaged.prepare_console(&var, &venv).is_err());
        assert!(!var.join("official-console").exists());
        assert_eq!(INFLATIONS.replace(0), 1);
        assert_eq!(health()["rebuildable"], true);
        let checks = INFLATIONS.replace(0);
        let patch = prepare();
        patch.prepare_console(&var, &venv).unwrap();
        let path = official::select(&var, &venv, true).unwrap();
        assert_eq!(
            fs::read(path.join("assets/duplicate.html")).unwrap(),
            b"official"
        );
        assert!(!patch.needs_apply(&venv).unwrap());
        assert!(!patch.console_pending(&var, &venv));
        let update = INFLATIONS.replace(0);
        assert_eq!(health()["rebuildable"], true);
        assert_eq!((checks, update, INFLATIONS.get()), (0, 1, 0));
        for input in [
            &object,
            &root.join("manifest.json"),
            &app.join("requirements.lock"),
        ] {
            let patch = prepare();
            let replacement = dir.join("replacement");
            fs::copy(input, &replacement).unwrap();
            fs::rename(replacement, input).unwrap();
            assert!(
                patch.prepare_console(&var, &venv).is_err(),
                "{}",
                input.display()
            );
        }
        let patch = prepare();
        fs::write(&object, b"corrupt").unwrap();
        assert!(patch.prepare_console(&var, &venv).is_err());
        assert_eq!(health()["rebuildable"], false);
        assert_eq!(fs::read(path.join("index.html.gz")).unwrap(), gzip);
        fs::write(&object, &gzip).unwrap();
        let patch = prepare();
        let index = path.join("index.html");
        fs::set_permissions(&index, fs::Permissions::from_mode(0o644)).unwrap();
        fs::write(&index, b"damaged!").unwrap();
        fs::set_permissions(&index, fs::Permissions::from_mode(0o444)).unwrap();
        assert!(patch.prepare_console(&var, &venv).is_err());
        assert!(patch.console_pending(&var, &venv));
        let remove_published = || {
            for sub in [&path, &path.join("assets")] {
                fs::set_permissions(sub, fs::Permissions::from_mode(0o700)).unwrap();
            }
            fs::remove_dir_all(&path).unwrap();
        };
        remove_published();
        INFLATIONS.set(0);
        assert_eq!(official::select(&var, &venv, true).as_ref(), Some(&path));
        assert_eq!(INFLATIONS.get(), 1);
        remove_published();
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn packed_console_requires_matching_gzip_and_original_before_any_writes() {
        let (root, staged, package) = staging_fixture("gzip-console");
        write_console_manifest(&root);
        write_official_console(&package);
        let gzip = |data: &[u8]| {
            let mut encoder =
                flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
            encoder.write_all(data).unwrap();
            encoder.finish().unwrap()
        };
        let expected = gzip(b"new-index");
        let compressed = root.join("payload/console/index.html.gz");
        fs::write(&compressed, &expected).unwrap();
        edit_manifest(&root, |m| {
            m["files"].as_array_mut().unwrap().push(serde_json::json!({
                "path":"console/index.html.gz", "original_sha256":null, "sha256":sha256(&expected)
            }))
        });
        let full = load_patch(&root);
        fs::remove_file(root.join("payload/console/index.html")).unwrap();
        assert!(full.apply(&staged).is_err());
        let pool = root.parent().unwrap().join("console-sha256");
        fs::create_dir(&pool).unwrap();
        let object = pool.join(sha256(&expected));
        fs::rename(&compressed, &object).unwrap();
        let compressed = object;
        let js = root.join("payload/console/assets/new.js");
        let js_object = pool.join(sha256(b"new-js"));
        fs::write(root.join("console-storage"), b"sha256-gzip-v1\n").unwrap();
        assert!(full.apply(&staged).is_err());
        fs::rename(&js, &js_object).unwrap();
        let packed = load_patch(&root);
        fs::rename(&js_object, &js).unwrap();
        fs::rename(&js, root.join("new-js")).unwrap();
        std::os::unix::fs::symlink(root.join("new-js"), &js_object).unwrap();
        assert!(packed.apply(&staged).is_err());
        fs::remove_file(&js_object).unwrap();
        assert!(packed.apply(&staged).is_err());
        fs::write(&js_object, b"wrong-js").unwrap();
        assert!(packed.apply(&staged).is_err());
        fs::write(&js_object, b"new-js").unwrap();
        assert_eq!(full.fingerprint, packed.fingerprint);
        for bad in [
            expected[..expected.len() - 1].to_vec(),
            gzip(b"wrong"),
            [expected.clone(), vec![0]].concat(),
        ] {
            fs::write(&compressed, &bad).unwrap();
            assert!(packed.apply(&staged).is_err());
            assert_eq!(fs::read(package.join("app/_app.py")).unwrap(), b"official");
            assert_eq!(
                fs::read(package.join("console/index.html")).unwrap(),
                b"official-index"
            );
            assert!(package.join("console/assets/old.js").exists());
            assert!(!staged.join(MARKER_FILE).exists());
        }
        fs::write(&compressed, &expected).unwrap();
        packed.apply(&staged).unwrap();
        assert_eq!(
            fs::read(package.join("console/index.html")).unwrap(),
            b"new-index"
        );
        assert_eq!(
            fs::read(package.join("console/index.html.gz")).unwrap(),
            expected
        );
        assert!(!full.needs_apply(&staged).unwrap());
        fs::remove_dir_all(root.parent().unwrap()).unwrap();
    }

    #[test]
    fn scratch_collision_and_late_failure_leave_package_and_foreign_files_untouched() {
        let (root, staged, package) = staging_fixture("scratch-collision");
        write_console_manifest(&root);
        write_official_console(&package);
        let patch = load_patch(&root);
        let scratch = staged.join(".qwenpaw-patch-tmp");
        fs::create_dir(&scratch).unwrap();
        fs::write(scratch.join("0"), b"foreign").unwrap();
        assert!(patch.apply(&staged).unwrap_err().contains("暂存目录"));
        assert_eq!(fs::read(scratch.join("0")).unwrap(), b"foreign");
        fs::rename(&scratch, root.join("foreign")).unwrap();
        std::os::unix::fs::symlink(root.join("foreign"), &scratch).unwrap();
        assert!(patch.apply(&staged).is_err());
        assert_eq!(fs::read(scratch.join("0")).unwrap(), b"foreign");
        fs::remove_file(&scratch).unwrap();

        // The last preflight (deletions) fails after all replacements were staged.
        let old = package.join("console/assets/old.js");
        fs::write(&old, b"unexpected").unwrap();
        assert!(patch.apply(&staged).unwrap_err().contains("拒绝删除"));
        assert!(!scratch.exists());
        assert!(!active(&staged));
        assert_eq!(fs::read(package.join("app/_app.py")).unwrap(), b"official");
        assert!(!package.join("console/assets/new.js").exists());
        fs::write(&old, b"old-js").unwrap();
        patch.apply(&staged).unwrap();
        assert!(!scratch.exists());
        assert!(active(&staged));
        assert_eq!(fs::read(package.join("app/_app.py")).unwrap(), b"patched");
        assert_eq!(fs::read(root.join("foreign/0")).unwrap(), b"foreign");
        fs::remove_dir_all(root.parent().unwrap()).unwrap();
    }

    #[test]
    fn deletes_only_explicit_known_console_files_inside_prepared_staging() {
        let (root, staged, package) = staging_fixture("delete-console");
        write_console_manifest(&root);
        write_official_console(&package);
        fs::write(package.join("console/unlisted.txt"), b"keep-unlisted").unwrap();
        let patch = load_patch(&root);

        patch.apply(&staged).unwrap();

        assert_eq!(
            fs::read(package.join("console/index.html")).unwrap(),
            b"new-index"
        );
        assert_eq!(
            fs::read(package.join("console/assets/new.js")).unwrap(),
            b"new-js"
        );
        assert!(!package.join("console/assets/old.js").exists());
        assert_eq!(
            fs::read(package.join("console/assets/shared.js")).unwrap(),
            b"unchanged-wheel"
        );
        assert_eq!(
            fs::read(package.join("console/unlisted.txt")).unwrap(),
            b"keep-unlisted"
        );
        assert_eq!(fs::read(package.join("app/_app.py")).unwrap(), b"patched");
        assert!(!patch.needs_apply(&staged).unwrap());
        assert_eq!(
            fs::metadata(package.join("console/index.html"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o644
        );
        let _ = fs::remove_dir_all(root.parent().unwrap());
    }

    #[test]
    fn requires_an_index_for_console_complete_but_accepts_legacy_schema_one() {
        let (root, _venv, _package) = fixture("complete-no-index");
        write_manifest(&root, b"official", b"patched");
        assert!(!load_patch(&root).includes_console());
        edit_manifest(&root, |manifest| {
            manifest["console_complete"] = serde_json::json!(true)
        });

        assert!(BasePathPatch::from_root(&root, &InstallChannel::Exact("2.3.0".into())).is_err());

        let _ = fs::remove_dir_all(root.parent().unwrap());
    }

    #[test]
    fn applies_a_complete_console_including_unchanged_wheel_files() {
        let (root, staged, package) = staging_fixture("complete-console");
        write_console_manifest(&root);
        write_official_console(&package);
        fs::write(
            root.join("payload/console/assets/shared.js"),
            b"unchanged-wheel",
        )
        .unwrap();
        edit_manifest(&root, |manifest| {
            manifest["console_complete"] = serde_json::json!(true);
            manifest["files"]
                .as_array_mut()
                .unwrap()
                .push(serde_json::json!({
                    "path": "console/assets/shared.js",
                    "original_sha256": sha256(b"unchanged-wheel"),
                    "sha256": sha256(b"unchanged-wheel"),
                }));
        });
        let patch = load_patch(&root);
        let shared = package.join("console/assets/shared.js");
        let stamp = std::time::UNIX_EPOCH + std::time::Duration::from_secs(10);
        let mark = |path: &Path| {
            fs::File::open(path).unwrap().set_modified(stamp).unwrap();
        };
        fs::set_permissions(&shared, fs::Permissions::from_mode(0o644)).unwrap();
        mark(&shared);
        patch.apply(&staged).unwrap();
        assert_eq!(fs::metadata(&shared).unwrap().modified().unwrap(), stamp);
        let index = package.join("console/index.html");
        mark(&index);
        // A matching target still requires a valid source. No changes on failure.
        let source = root.join("payload/console/assets/shared.js");
        fs::write(&source, b"corrupted").unwrap();
        assert!(patch.apply(&staged).unwrap_err().contains("哈希"));
        fs::write(&source, b"unchanged-wheel").unwrap();
        fs::set_permissions(&shared, fs::Permissions::from_mode(0o600)).unwrap();
        patch.apply(&staged).unwrap();
        assert_eq!(fs::metadata(&index).unwrap().modified().unwrap(), stamp);
        assert_eq!(
            fs::metadata(&shared).unwrap().permissions().mode() & 0o777,
            0o644
        );

        assert_eq!(
            fs::read(package.join("console/assets/shared.js")).unwrap(),
            b"unchanged-wheel"
        );
        assert_eq!(
            fs::read(package.join("console/index.html")).unwrap(),
            b"new-index"
        );
        assert!(!package.join("console/assets/old.js").exists());
        assert!(!patch.needs_apply(&staged).unwrap());
        let _ = fs::remove_dir_all(root.parent().unwrap());
    }

    #[test]
    fn refuses_console_deletion_in_an_active_venv_without_writing_anything() {
        let (root, active, package) = fixture("active-no-delete");
        write_console_manifest(&root);
        write_official_console(&package);
        let patch = load_patch(&root);

        assert!(patch.apply(&active).is_err());

        assert_eq!(fs::read(package.join("app/_app.py")).unwrap(), b"official");
        assert_eq!(
            fs::read(package.join("console/index.html")).unwrap(),
            b"official-index"
        );
        assert_eq!(
            fs::read(package.join("console/assets/old.js")).unwrap(),
            b"old-js"
        );
        assert!(!package.join("console/assets/new.js").exists());
        assert!(!active.join(MARKER_FILE).exists());
        let _ = fs::remove_dir_all(root.parent().unwrap());
    }

    #[test]
    fn requires_a_matching_prepared_exact_version_transaction_for_deletes() {
        for field in [
            "missing",
            "schema_version",
            "phase",
            "staged",
            "target_version",
            "backup",
        ] {
            let (root, staged, package) = staging_fixture(&format!("bad-journal-{field}"));
            write_console_manifest(&root);
            write_official_console(&package);
            let journal = staged
                .parent()
                .unwrap()
                .join(".venv.transaction.123.1.json");
            if field == "missing" {
                fs::remove_file(&journal).unwrap();
            } else {
                let mut record: serde_json::Value =
                    serde_json::from_slice(&fs::read(&journal).unwrap()).unwrap();
                record[field] = match field {
                    "schema_version" => serde_json::json!(2),
                    "phase" => serde_json::json!("activated"),
                    "target_version" => serde_json::json!("2.3.1"),
                    _ => serde_json::json!("/outside"),
                };
                fs::write(journal, serde_json::to_vec(&record).unwrap()).unwrap();
            }

            assert!(load_patch(&root).apply(&staged).is_err(), "{field}");
            assert_eq!(
                fs::read(package.join("console/assets/old.js")).unwrap(),
                b"old-js"
            );
            assert_eq!(fs::read(package.join("app/_app.py")).unwrap(), b"official");
            assert!(!staged.join(MARKER_FILE).exists());
            let _ = fs::remove_dir_all(root.parent().unwrap());
        }
    }

    #[test]
    fn rejects_unknown_console_or_backend_modification_before_any_write_or_delete() {
        for relative in ["console/assets/old.js", "app/_app.py"] {
            let (root, staged, package) =
                staging_fixture(&format!("unknown-{}", relative.replace('/', "-")));
            write_console_manifest(&root);
            write_official_console(&package);
            fs::write(package.join(relative), b"unknown-local-change").unwrap();
            fs::write(staged.join(MARKER_FILE), b"old-marker\n").unwrap();
            let patch = load_patch(&root);

            assert!(patch.apply(&staged).is_err());

            assert_eq!(
                fs::read(package.join(relative)).unwrap(),
                b"unknown-local-change"
            );
            assert_eq!(
                fs::read(package.join("console/index.html")).unwrap(),
                b"official-index"
            );
            assert!(package.join("console/assets/old.js").exists());
            assert!(!package.join("console/assets/new.js").exists());
            assert_eq!(fs::read(staged.join(MARKER_FILE)).unwrap(), b"old-marker\n");
            let _ = fs::remove_dir_all(root.parent().unwrap());
        }
    }

    #[test]
    fn updates_an_old_marker_with_declared_previous_hashes_and_is_idempotent() {
        let (root, staged, package) = staging_fixture("old-marker");
        write_console_manifest(&root);
        write_official_console(&package);
        edit_manifest(&root, |manifest| {
            manifest["files"][0]["previous_sha256"] =
                serde_json::json!([sha256(b"previous-backend")]);
            manifest["delete_files"][0]["previous_sha256"] =
                serde_json::json!([sha256(b"previous-console")]);
        });
        fs::write(package.join("app/_app.py"), b"previous-backend").unwrap();
        fs::write(package.join("console/assets/old.js"), b"previous-console").unwrap();
        fs::write(staged.join(MARKER_FILE), b"old-marker\n").unwrap();
        let patch = load_patch(&root);

        assert!(patch.needs_apply(&staged).unwrap());
        patch.apply(&staged).unwrap();
        assert!(!patch.needs_apply(&staged).unwrap());
        let marker = fs::read(staged.join(MARKER_FILE)).unwrap();
        patch.apply(&staged).unwrap();

        assert_eq!(fs::read(staged.join(MARKER_FILE)).unwrap(), marker);
        assert_eq!(fs::read(package.join("app/_app.py")).unwrap(), b"patched");
        assert!(!package.join("console/assets/old.js").exists());
        let _ = fs::remove_dir_all(root.parent().unwrap());
    }

    #[test]
    fn prevalidates_missing_extra_and_corrupt_sources_and_revalidates_before_apply() {
        for problem in ["missing", "extra", "hash"] {
            let (root, venv, package) = fixture(&format!("source-{problem}"));
            write_manifest(&root, b"official", b"patched");
            fs::write(package.join("app/_app.py"), b"official").unwrap();
            let patch = load_patch(&root);
            match problem {
                "missing" => fs::remove_file(root.join("payload/app/_app.py")).unwrap(),
                "extra" => {
                    fs::write(root.join("payload/app/extra.py"), b"not-in-manifest").unwrap()
                }
                _ => fs::write(root.join("payload/app/_app.py"), b"bad-hash").unwrap(),
            }

            assert!(
                BasePathPatch::from_root(&root, &InstallChannel::Exact("2.3.0".into())).is_err()
            );
            assert!(patch.apply(&venv).is_err());
            assert_eq!(fs::read(package.join("app/_app.py")).unwrap(), b"official");
            assert!(!venv.join(MARKER_FILE).exists());
            let _ = fs::remove_dir_all(root.parent().unwrap());
        }
    }

    #[test]
    fn accepts_browser_and_cli_payloads_without_opening_other_roots() {
        for relative in [
            "app/_app.py",
            "browser/control_link/chrome/ws_handler.py",
            "browser/control_link/playwright/adapter.py",
            "cli/http.py",
            "agents/tools/agent_management.py",
            "utils/startup_display.py",
            "agents/memory/proactive/proactive_responder.py",
            "envs/store.py",
            "tauri/entry.py",
            "utils/runtime_api.py",
            "channel_protocol/models.py",
            "official_channels/voice-0.1.0.zip",
            "official_channels/voice-0.1.4.zip",
            "pawapp/deps.py",
            "console/index.html",
            "app/api_server.py",
            "app/routers/remote_access.py",
            "cli/hub_cmd.py",
            "cli/main.py",
            "cli/providers_cmd.py",
            "cli/update_cmd.py",
            "config/config.py",
            "config/utils.py",
            "envs/registry.py",
            "plugins/_channel_ingress.py",
            "plugins/channel_ingress.py",
            "remote_access/enrollment.py",
            "remote_access/operation_dispatcher.py",
            "providers/anthropic_provider.py",
            "providers/gemini_provider.py",
            "providers/adapters/anthropic.py",
            "providers/model_error_policy.py",
        ] {
            assert_eq!(
                relative_payload_path(relative).unwrap(),
                Path::new(relative)
            );
        }
        for other in [
            "tests/unit/app/test_base_path.py",
            "utils/other.py",
            "agents/tools/other.py",
            "channel_protocol/other.py",
            "official_channels/other.zip",
            "config/other.py",
            "plugins/other.py",
            "remote_access/other.py",
            "providers/other.py",
            "providers/adapters/gemini.py",
            "providers/adapters/openai.py",
            "providers/anthropic_provider.py.bak",
            "providers/gemini_provider.py.orig",
            "providers/model_error_policy.py.pyc",
            "providers/anthropic_provider.py/child.py",
        ] {
            assert!(relative_payload_path(other).is_err(), "{other}");
        }
    }

    const LAZY_SDK_PROVIDER_FILES: [&str; 4] = [
        "providers/anthropic_provider.py",
        "providers/gemini_provider.py",
        "providers/adapters/anthropic.py",
        "providers/model_error_policy.py",
    ];

    fn write_lazy_sdk_fixture(root: &Path, package: &Path, version: &str) {
        let mut files = Vec::new();
        for relative in LAZY_SDK_PROVIDER_FILES.into_iter().chain(std::iter::once(
            "browser/control_link/playwright/adapter.py",
        )) {
            let official = format!("official {relative}\n");
            let patched = format!("patched {relative}\n");
            let payload_path = root.join("payload").join(relative);
            let target_path = package.join(relative);
            fs::create_dir_all(payload_path.parent().unwrap()).unwrap();
            fs::create_dir_all(target_path.parent().unwrap()).unwrap();
            fs::write(&payload_path, patched.as_bytes()).unwrap();
            fs::write(&target_path, official.as_bytes()).unwrap();
            files.push(serde_json::json!({
                "path": relative,
                "original_sha256": sha256(official.as_bytes()),
                "sha256": sha256(patched.as_bytes()),
            }));
        }
        let manifest = serde_json::json!({
            "schema_version": 1,
            "base_version": version,
            "files": files,
        });
        fs::write(
            root.join("manifest.json"),
            serde_json::to_vec_pretty(&manifest).unwrap(),
        )
        .unwrap();
    }

    fn assert_lazy_sdk_targets(package: &Path, content_prefix: &str) {
        for relative in LAZY_SDK_PROVIDER_FILES.into_iter().chain(std::iter::once(
            "browser/control_link/playwright/adapter.py",
        )) {
            assert_eq!(
                fs::read(package.join(relative)).unwrap(),
                format!("{content_prefix} {relative}\n").as_bytes(),
                "{relative}"
            );
        }
    }

    #[test]
    fn applies_lazy_sdk_provider_paths_and_preserves_version_gating() {
        let verified = crate::version::verified_kernel_version();
        for version in [verified, "2.3.0", "2.3.0.post1", "2.3.1"] {
            let (root, venv, package) = fixture(&format!("lazy-sdk-{version}"));
            write_lazy_sdk_fixture(&root, &package, version);
            let patch = BasePathPatch::from_root(&root, &InstallChannel::Exact(version.into()))
                .unwrap()
                .unwrap();
            assert!(patch.apply(&venv).is_ok());
            assert_lazy_sdk_targets(&package, "patched");
            assert!(active(&venv));
            let _ = fs::remove_dir_all(root.parent().unwrap());
        }

        let (root, _venv, package) = fixture("lazy-sdk-version-gate");
        write_lazy_sdk_fixture(&root, &package, verified);
        assert!(BasePathPatch::from_root(&root, &InstallChannel::Latest)
            .unwrap()
            .is_none());
        for version in ["2.3.1b2", "2.3.1b3", "9.9.9"] {
            assert!(
                BasePathPatch::from_root(&root, &InstallChannel::Exact(version.into()))
                    .unwrap()
                    .is_none()
            );
        }
        assert!(
            BasePathPatch::from_root(&root, &InstallChannel::Exact("2.3.1".into())).is_err(),
            "manifest base_version must match the channel"
        );

        for version in ["2.3.0.post1", "2.3.1"] {
            let shipping = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join(format!("../patches/qwenpaw-{version}-base-path"));
            assert!(
                BasePathPatch::from_root(&shipping, &InstallChannel::Exact(version.into()))
                    .unwrap()
                    .is_some()
            );
        }
        let _ = fs::remove_dir_all(root.parent().unwrap());
    }

    #[test]
    fn rejects_provider_near_miss_traversal_and_delete_manifest_paths() {
        for (index, bad) in [
            "providers/other.py",
            "providers/adapters/gemini.py",
            "providers/adapters/openai.py",
            "providers/anthropic_provider.py.bak",
            "providers/gemini_provider.py.orig",
            "providers/model_error_policy.py.pyc",
            "providers/anthropic_provider.py/child.py",
            "providers/sub/anthropic_provider.py",
            "providers//anthropic_provider.py",
            "providers/./anthropic_provider.py",
            "providers/../providers/anthropic_provider.py",
            "providers/adapters/../../escape.py",
            "../providers/anthropic_provider.py",
            "/providers/anthropic_provider.py",
            "providers\\anthropic_provider.py",
            "providers/adapters/..\\anthropic.py",
            "providers/anthropic_provider.py:evil",
            "providers/adapters/anthropic.py\n",
            "providers/",
            "providers",
        ]
        .into_iter()
        .enumerate()
        {
            let (root, venv, package) = fixture(&format!("lazy-bad-path-{index}"));
            write_lazy_sdk_fixture(&root, &package, "2.3.0");
            edit_manifest(&root, |manifest| {
                manifest["files"][0]["path"] = serde_json::json!(bad);
            });
            assert!(
                BasePathPatch::from_root(&root, &InstallChannel::Exact("2.3.0".into())).is_err(),
                "{bad}"
            );
            assert!(!active(&venv));
            let _ = fs::remove_dir_all(root.parent().unwrap());
        }

        let (root, _venv, package) = fixture("lazy-provider-delete");
        write_lazy_sdk_fixture(&root, &package, "2.3.0");
        edit_manifest(&root, |manifest| {
            manifest["delete_files"] = serde_json::json!([{
                "path": "providers/anthropic_provider.py",
                "original_sha256": sha256(b"official providers/anthropic_provider.py\n"),
            }]);
        });
        assert!(BasePathPatch::from_root(&root, &InstallChannel::Exact("2.3.0".into())).is_err());
        let _ = fs::remove_dir_all(root.parent().unwrap());
    }

    #[test]
    fn rejects_unlisted_or_tampered_provider_files_before_touching_package() {
        for problem in ["extra-payload", "tampered-payload", "tampered-target"] {
            let (root, venv, package) = fixture(&format!("lazy-{problem}"));
            write_lazy_sdk_fixture(&root, &package, "2.3.0");
            let patch = load_patch(&root);
            match problem {
                "extra-payload" => fs::write(
                    root.join("payload/providers/unlisted.py"),
                    b"not in manifest",
                )
                .unwrap(),
                "tampered-payload" => fs::write(
                    root.join("payload/providers/gemini_provider.py"),
                    b"tampered payload",
                )
                .unwrap(),
                _ => fs::write(
                    package.join("providers/adapters/anthropic.py"),
                    b"locally modified",
                )
                .unwrap(),
            }

            assert!(patch.apply(&venv).is_err(), "{problem}");
            for relative in LAZY_SDK_PROVIDER_FILES.into_iter().chain(std::iter::once(
                "browser/control_link/playwright/adapter.py",
            )) {
                let expected = if problem == "tampered-target"
                    && relative == "providers/adapters/anthropic.py"
                {
                    "locally modified".to_string()
                } else {
                    format!("official {relative}\n")
                };
                assert_eq!(
                    fs::read(package.join(relative)).unwrap(),
                    expected.as_bytes(),
                    "{problem}: {relative}"
                );
            }
            assert!(!active(&venv));
            let _ = fs::remove_dir_all(root.parent().unwrap());
        }

        let (root, _venv, package) = fixture("lazy-extra-at-preflight");
        write_lazy_sdk_fixture(&root, &package, "2.3.0");
        fs::write(root.join("payload/providers/adapters/extra.py"), b"extra").unwrap();
        assert!(BasePathPatch::from_root(&root, &InstallChannel::Exact("2.3.0".into())).is_err());
        let _ = fs::remove_dir_all(root.parent().unwrap());
    }

    #[test]
    fn rejects_symlinked_provider_target_chain_without_touching_outside_files() {
        use std::os::unix::fs::symlink;
        for relative in [
            "providers",
            "providers/adapters",
            "providers/adapters/anthropic.py",
        ] {
            let (root, venv, package) =
                fixture(&format!("lazy-link-{}", relative.replace('/', "-")));
            write_lazy_sdk_fixture(&root, &package, "2.3.0");
            let patch = load_patch(&root);
            let target = package.join(relative);
            let outside = root
                .parent()
                .unwrap()
                .join(format!("outside-{}", relative.replace('/', "-")));
            fs::rename(&target, &outside).unwrap();
            symlink(&outside, &target).unwrap();

            assert!(patch.apply(&venv).is_err(), "{relative}");
            assert!(fs::symlink_metadata(&target)
                .unwrap()
                .file_type()
                .is_symlink());
            assert_eq!(
                fs::read(package.join("providers/adapters/anthropic.py")).unwrap(),
                b"official providers/adapters/anthropic.py\n"
            );
            assert!(!active(&venv));
            let _ = fs::remove_dir_all(root.parent().unwrap());
        }
    }

    #[test]
    fn rejects_duplicate_overlapping_and_noncanonical_paths_and_invalid_digests() {
        for problem in [
            "duplicate",
            "overlap",
            "nested",
            "digest",
            "delete-digest",
            "delete-backend",
            "delete-root",
            "dot",
            "slash",
            "backslash",
            "nul",
        ] {
            let (root, _, _) = fixture(&format!("manifest-{problem}"));
            write_manifest(&root, b"official", b"patched");
            edit_manifest(&root, |manifest| match problem {
                "duplicate" => {
                    let duplicate = manifest["files"][0].clone();
                    manifest["files"].as_array_mut().unwrap().push(duplicate);
                }
                "overlap" => {
                    manifest["delete_files"] = serde_json::json!([{"path": "app/_app.py", "original_sha256": sha256(b"old")}])
                }
                "nested" => manifest["files"].as_array_mut().unwrap().push(
                    serde_json::json!({"path": "app/_app.py/child", "sha256": sha256(b"old")}),
                ),
                "digest" => manifest["files"][0]["sha256"] = serde_json::json!("g".repeat(64)),
                "delete-digest" => {
                    manifest["delete_files"] =
                        serde_json::json!([{"path": "console/old.js", "original_sha256": "bad"}])
                }
                "delete-backend" => {
                    manifest["delete_files"] = serde_json::json!([{"path": "app/other.py", "original_sha256": sha256(b"old")}])
                }
                "delete-root" => {
                    manifest["delete_files"] =
                        serde_json::json!([{"path": "console", "original_sha256": sha256(b"old")}])
                }
                "dot" => manifest["files"][0]["path"] = serde_json::json!("app/./_app.py"),
                "slash" => manifest["files"][0]["path"] = serde_json::json!("app//_app.py"),
                "backslash" => manifest["files"][0]["path"] = serde_json::json!("app/..\\escape"),
                _ => manifest["files"][0]["path"] = serde_json::json!("app/bad\0.py"),
            });

            assert!(
                BasePathPatch::from_root(&root, &InstallChannel::Exact("2.3.0".into())).is_err(),
                "{problem}"
            );
            let _ = fs::remove_dir_all(root.parent().unwrap());
        }
    }

    #[test]
    fn accepts_uppercase_digest_without_weakening_hash_comparison() {
        let (root, venv, package) = fixture("uppercase-hash");
        fs::write(package.join("app/_app.py"), b"official").unwrap();
        write_manifest(&root, b"official", b"patched");
        edit_manifest(&root, |manifest| {
            for field in ["sha256", "original_sha256"] {
                manifest["files"][0][field] =
                    serde_json::json!(manifest["files"][0][field].as_str().unwrap().to_uppercase());
            }
        });

        load_patch(&root).apply(&venv).unwrap();

        assert_eq!(fs::read(package.join("app/_app.py")).unwrap(), b"patched");
        let _ = fs::remove_dir_all(root.parent().unwrap());
    }

    #[test]
    fn rejects_symlinks_anywhere_in_the_payload_directory_chain() {
        use std::os::unix::fs::symlink;
        for relative in ["payload", "payload/app", "payload/app/_app.py"] {
            let (root, _, _) = fixture(&format!("source-link-{}", relative.replace('/', "-")));
            write_manifest(&root, b"official", b"patched");
            let path = root.join(relative);
            let outside = root.parent().unwrap().join("outside");
            fs::rename(&path, &outside).unwrap();
            symlink(&outside, &path).unwrap();

            assert!(
                BasePathPatch::from_root(&root, &InstallChannel::Exact("2.3.0".into())).is_err(),
                "{relative}"
            );
            let _ = fs::remove_dir_all(root.parent().unwrap());
        }
    }

    #[test]
    fn rejects_symlinked_target_directories_and_files_without_touching_the_destination() {
        use std::os::unix::fs::symlink;
        for relative in [
            "lib",
            "lib/python3.12",
            "lib/python3.12/site-packages",
            "lib/python3.12/site-packages/qwenpaw",
            "lib/python3.12/site-packages/qwenpaw/console",
            "lib/python3.12/site-packages/qwenpaw/console/assets",
            "lib/python3.12/site-packages/qwenpaw/console/assets/old.js",
        ] {
            let (root, staged, package) =
                staging_fixture(&format!("target-link-{}", relative.replace('/', "-")));
            write_console_manifest(&root);
            write_official_console(&package);
            let path = staged.join(relative);
            let outside = staged.parent().unwrap().join("outside");
            fs::rename(&path, &outside).unwrap();
            symlink(&outside, &path).unwrap();

            assert!(load_patch(&root).apply(&staged).is_err(), "{relative}");
            assert_eq!(fs::read(package.join("app/_app.py")).unwrap(), b"official");
            assert_eq!(
                fs::read(package.join("console/assets/old.js")).unwrap(),
                b"old-js"
            );
            assert!(!staged.join(MARKER_FILE).exists());
            let _ = fs::remove_dir_all(root.parent().unwrap());
        }
    }

    #[test]
    fn applies_only_to_exact_2_3_0_and_records_the_manifest_fingerprint() {
        let (root, venv, package) = fixture("apply");
        std::fs::write(package.join("app/_app.py"), b"official").unwrap();
        write_manifest(&root, b"official", b"patched");

        let patch = BasePathPatch::from_root(&root, &InstallChannel::Exact("2.3.0".into()))
            .unwrap()
            .unwrap();
        assert!(BasePathPatch::from_root(&root, &InstallChannel::Latest)
            .unwrap()
            .is_none());
        assert!(patch.needs_apply(&venv).unwrap());
        patch.apply(&venv).unwrap();
        assert_eq!(
            std::fs::read(package.join("app/_app.py")).unwrap(),
            b"patched"
        );
        assert!(!patch.needs_apply(&venv).unwrap());
        assert!(active(&venv));
        let _ = std::fs::remove_dir_all(root.parent().unwrap());
    }

    #[test]
    fn component_identity_ignores_manifest_format_and_detects_installed_drift() {
        let (root, venv, package) = fixture("component-identity");
        let target = package.join("app/_app.py");
        fs::write(&target, b"official").unwrap();
        write_manifest(&root, b"official", b"patched");
        let patch = load_patch(&root);
        patch.apply(&venv).unwrap();
        let manifest = root.join("manifest.json");
        let mut raw = fs::read(&manifest).unwrap();
        raw.push(b'\n');
        fs::write(&manifest, raw).unwrap();
        assert!(!load_patch(&root).needs_apply(&venv).unwrap());
        fs::write(&target, b"unknown").unwrap();
        assert!(patch.needs_apply(&venv).unwrap());
        assert_eq!(fs::read(&target).unwrap(), b"unknown");
        fs::remove_dir_all(root.parent().unwrap()).unwrap();
    }

    #[test]
    fn creates_missing_console_parent_directories() {
        let (root, venv, package) = fixture("new-console-directory");
        std::fs::create_dir_all(root.join("payload/console/.vite")).unwrap();
        std::fs::write(root.join("payload/console/.vite/manifest.json"), b"{}").unwrap();
        let manifest = serde_json::json!({
            "schema_version": 1,
            "base_version": "2.3.0",
            "files": [{
                "path": "console/.vite/manifest.json",
                "original_sha256": null,
                "sha256": sha256(b"{}"),
            }]
        });
        std::fs::write(
            root.join("manifest.json"),
            serde_json::to_vec_pretty(&manifest).unwrap(),
        )
        .unwrap();
        let patch = BasePathPatch::from_root(&root, &InstallChannel::Exact("2.3.0".into()))
            .unwrap()
            .unwrap();

        patch.apply(&venv).unwrap();

        assert_eq!(
            std::fs::read(package.join("console/.vite/manifest.json")).unwrap(),
            b"{}"
        );
        let _ = std::fs::remove_dir_all(root.parent().unwrap());
    }

    #[test]
    fn rejects_a_modified_official_file_before_overwriting_anything() {
        let (root, venv, package) = fixture("modified");
        std::fs::write(package.join("app/_app.py"), b"locally modified").unwrap();
        write_manifest(&root, b"official", b"patched");
        let patch = BasePathPatch::from_root(&root, &InstallChannel::Exact("2.3.0".into()))
            .unwrap()
            .unwrap();

        let result = patch.apply(&venv);
        assert!(result.is_err());
        assert_eq!(
            std::fs::read(package.join("app/_app.py")).unwrap(),
            b"locally modified"
        );
        assert!(!venv.join(MARKER_FILE).exists());
        let _ = std::fs::remove_dir_all(root.parent().unwrap());
    }

    #[test]
    fn accepts_a_real_sized_manifest_beyond_the_legacy_128_kib_limit() {
        let (root, _venv, _package) = fixture("manifest-size");
        write_manifest(&root, b"official", b"patched");
        let path = root.join("manifest.json");
        let mut manifest: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        manifest["padding"] = serde_json::Value::String("x".repeat(256 * 1024));
        std::fs::write(&path, serde_json::to_vec_pretty(&manifest).unwrap()).unwrap();

        assert!(
            BasePathPatch::from_root(&root, &InstallChannel::Exact("2.3.0".into()))
                .unwrap()
                .is_some()
        );
        let _ = std::fs::remove_dir_all(root.parent().unwrap());
    }

    #[test]
    fn rejects_manifest_paths_outside_the_python_package() {
        let (root, venv, _package) = fixture("traversal");
        std::fs::write(root.join("payload/escape"), b"bad").unwrap();
        let manifest = serde_json::json!({
            "schema_version": 1,
            "base_version": "2.3.0",
            "files": [{"path": "../escape", "original_sha256": null, "sha256": sha256(b"bad")}]
        });
        std::fs::write(
            root.join("manifest.json"),
            serde_json::to_vec_pretty(&manifest).unwrap(),
        )
        .unwrap();

        assert!(BasePathPatch::from_root(&root, &InstallChannel::Exact("2.3.0".into())).is_err());
        assert!(!venv.join(MARKER_FILE).exists());
        let _ = std::fs::remove_dir_all(root.parent().unwrap());
    }

    #[test]
    fn accepts_an_explicitly_declared_previous_patch_hash() {
        let (root, venv, package) = fixture("previous-patched");
        std::fs::write(package.join("app/_app.py"), b"previous-patched").unwrap();
        write_manifest(&root, b"official", b"patched");
        let path = root.join("manifest.json");
        let mut manifest: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        manifest["files"][0]["previous_sha256"] = serde_json::json!([sha256(b"previous-patched")]);
        std::fs::write(&path, serde_json::to_vec_pretty(&manifest).unwrap()).unwrap();
        let patch = BasePathPatch::from_root(&root, &InstallChannel::Exact("2.3.0".into()))
            .unwrap()
            .unwrap();

        patch.apply(&venv).unwrap();
        assert_eq!(
            std::fs::read(package.join("app/_app.py")).unwrap(),
            b"patched"
        );
        let _ = std::fs::remove_dir_all(root.parent().unwrap());
    }

    #[test]
    fn identifies_a_complete_prebuilt_console_payload() {
        let (root, _venv, _package) = fixture("prebuilt-console");
        std::fs::create_dir_all(root.join("payload/console")).unwrap();
        std::fs::write(root.join("payload/console/index.html"), b"patched").unwrap();
        write_manifest(&root, b"official", b"patched");
        let path = root.join("manifest.json");
        let mut manifest: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        manifest["files"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!({
                "path": "console/index.html",
                "original_sha256": sha256(b"official"),
                "sha256": sha256(b"patched"),
            }));
        std::fs::write(&path, serde_json::to_vec_pretty(&manifest).unwrap()).unwrap();
        let patch = BasePathPatch::from_root(&root, &InstallChannel::Exact("2.3.0".into()))
            .unwrap()
            .unwrap();

        assert!(patch.includes_console());
        let _ = std::fs::remove_dir_all(root.parent().unwrap());
    }

    #[test]
    fn verified_version_uses_its_own_manifest_and_prepared_transaction() {
        let (root, staged, package) = staging_fixture("post1");
        write_console_manifest(&root);
        write_official_console(&package);
        edit_manifest(&root, |manifest| {
            manifest["base_version"] = serde_json::json!(crate::version::verified_kernel_version());
        });
        let journal = staged
            .parent()
            .unwrap()
            .join(".venv.transaction.123.1.json");
        let mut record: serde_json::Value =
            serde_json::from_slice(&fs::read(&journal).unwrap()).unwrap();
        record["target_version"] = serde_json::json!(crate::version::verified_kernel_version());
        fs::write(journal, serde_json::to_vec(&record).unwrap()).unwrap();

        assert!(BasePathPatch::from_root(&root, &InstallChannel::Exact("2.3.0".into())).is_err());
        let patch = BasePathPatch::from_root(
            &root,
            &InstallChannel::Exact(crate::version::verified_kernel_version().into()),
        )
        .unwrap()
        .unwrap();
        patch.check_wheel_console(&staged).unwrap();
        let before = fs::metadata(package.join("console/index.html")).unwrap();
        patch.apply(&staged).unwrap();
        assert_eq!(
            fs::read(package.join("console/index.html")).unwrap(),
            b"official-index"
        );
        assert_eq!(
            std::os::unix::fs::MetadataExt::ino(&before),
            std::os::unix::fs::MetadataExt::ino(
                &fs::metadata(package.join("console/index.html")).unwrap()
            )
        );
        assert!(!patch.needs_apply(&staged).unwrap());
        let _ = std::fs::remove_dir_all(root.parent().unwrap());
    }
}
