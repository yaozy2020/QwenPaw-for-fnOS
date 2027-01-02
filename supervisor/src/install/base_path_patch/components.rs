use super::{
    existing_target, python_package, read_regular, relative_payload_path, sha256, BasePathPatch,
    MAX_MANIFEST_BYTES, MAX_PAYLOAD_FILE_BYTES,
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs, os::unix::fs::PermissionsExt, path::Path};

pub(crate) fn check_entry(patch: Option<&BasePathPatch>, record: &Path) -> Result<(), String> {
    let selected =
        crate::entry_login::selected(record).map_err(|e| format!("无法确认入口鉴权状态: {e}"))?;
    let declared = patch.is_some_and(|p| p.files.iter().any(|f| f.path == "app/fnos_entry.py"));
    if (selected || declared) && !patch.is_some_and(BasePathPatch::supports_entry) {
        return Err("目标内核缺少受信的入口鉴权能力，请先迁移至支持该协议的适配版本".into());
    }
    Ok(())
}

const RECEIPT: &str = ".qwenpaw-components.json";
const LOCKS: [&str; 2] = ["app/requirements.lock", "app/bootstrap.lock"];

#[derive(Serialize)]
pub(crate) struct Capabilities {
    pub(crate) runnable: bool,
    rebuildable: bool,
    migration_required: bool,
    entry_auth: bool,
    entry_required: bool,
}

pub(crate) fn capabilities(
    venv: &Path,
    var_dir: &str,
    installed: bool,
    version: &str,
) -> Capabilities {
    let record = Path::new(var_dir).join(crate::entry_login::RECORD);
    let binding = crate::entry_login::selected(&record);
    let entry_required = binding.as_ref().copied().unwrap_or(true);
    let entry_auth = installed && crate::entry_login::compatible(venv);
    let actual = crate::version::exact_version(version);
    let target = actual
        .clone()
        .or_else(|| crate::platform::pinned_kernel_version(var_dir));
    let rebuildable = target.as_ref().is_some_and(|v| {
        if !crate::version::has_bundled_patch(v) {
            return false;
        }
        let channel = super::InstallChannel::Exact(v.clone());
        super::InstallPlan::inspect(&channel)
            .is_ok_and(|plan| check_entry(plan.patch.as_ref(), &record).is_ok())
    });
    let runnable =
        installed && actual.is_some() && binding.is_ok() && (!entry_required || entry_auth);
    Capabilities {
        runnable,
        rebuildable,
        migration_required: !runnable
            && !rebuildable
            && (installed || entry_required || target.is_some()),
        entry_auth,
        entry_required,
    }
}

pub(crate) fn installed_version(package: &Path) -> Option<String> {
    let mut version = None;
    for entry in fs::read_dir(package.parent()?).ok()? {
        let entry = entry.ok()?;
        let name = entry.file_name();
        let lower = name.to_str()?.to_ascii_lowercase();
        let Some(v) = lower
            .strip_prefix("qwenpaw-")
            .and_then(|n| n.strip_suffix(".dist-info"))
        else {
            continue;
        };
        if version.is_some() || !entry.file_type().ok()?.is_dir() {
            return None;
        }
        let data = read_regular(&entry.path().join("METADATA"), 1024 * 1024).ok()?;
        let data = std::str::from_utf8(&data).ok()?;
        let mut names = Vec::new();
        let mut versions = Vec::new();
        for line in data.lines().take_while(|line| !line.is_empty()) {
            if let Some(value) = line.strip_prefix("Name:") {
                names.push(value.trim().to_ascii_lowercase());
            }
            if let Some(value) = line.strip_prefix("Version:") {
                versions.push(value.trim());
            }
        }
        if names != ["qwenpaw"] || versions != [v] {
            return None;
        }
        version = Some(v.to_owned());
    }
    version
}

#[derive(Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Components {
    dependencies: String,
    backend: String,
    entry_auth: String,
    official_console: String,
    dsh_web: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    schema: u32,
    version: String,
    manifest: String,
    components: Components,
    files: BTreeMap<String, String>,
}

impl Components {
    fn same_environment(&self, other: &Self) -> bool {
        self.dependencies == other.dependencies
            && self.backend == other.backend
            && self.entry_auth == other.entry_auth
    }
}

impl Receipt {
    fn load(venv: &Path, marker: &str) -> Result<Option<Self>, String> {
        let path = venv.join(RECEIPT);
        match fs::symlink_metadata(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Ok(meta) if meta.is_file() => {}
            _ => return Err("无法确认组件回执，请检查内核环境".into()),
        }
        let receipt: Self = serde_json::from_slice(&read_regular(&path, MAX_MANIFEST_BYTES)?)
            .map_err(|e| format!("组件回执无效: {e}"))?;
        if receipt.schema != 1
            || receipt.manifest != marker
            || receipt.files.len() > super::MAX_MANIFEST_FILES
        {
            return Err("组件回执与实装代次不符，请按原版本修复".into());
        }
        Ok(Some(receipt))
    }

    fn runtime_files(&self) -> impl Iterator<Item = (&String, &String)> {
        let external = crate::version::has_bundled_patch(&self.version);
        self.files
            .iter()
            .filter(move |(name, _)| !external || !name.starts_with("console/"))
    }

    fn intact(&self, package: &Path) -> Result<bool, String> {
        for (name, expected) in self.runtime_files() {
            let Some(path) = existing_target(package, relative_payload_path(name)?)? else {
                return Ok(false);
            };
            if path
                .symlink_metadata()
                .map_err(|e| e.to_string())?
                .permissions()
                .mode()
                & 0o7777
                != 0o644
                || sha256(&read_regular(&path, MAX_PAYLOAD_FILE_BYTES)?) != *expected
            {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

impl BasePathPatch {
    pub(super) fn supports_entry(&self) -> bool {
        ["app/fnos_entry.py", "app/auth.py", "app/_app.py"]
            .iter()
            .all(|path| self.files.iter().any(|f| f.path == *path))
            && crate::entry_login::compatible_package(&self.root.join("payload"))
    }

    fn components(&self) -> Components {
        let mut dependencies = BTreeMap::new();
        let mut backend = BTreeMap::new();
        let mut entry_auth = BTreeMap::new();
        let mut official = BTreeMap::new();
        for file in &self.files {
            let group = match file.path.as_str() {
                "app/requirements.lock" | "app/bootstrap.lock" => &mut dependencies,
                "app/fnos_entry.py"
                | "app/auth.py"
                | "app/_app.py"
                | "app/routers/auth.py"
                | "app/rate_limiter.py" => &mut entry_auth,
                name if name.starts_with("console/") => &mut official,
                _ => &mut backend,
            };
            group.insert(file.path.as_str(), file.sha256.as_str());
        }
        for file in &self.delete_files {
            official.insert(file.path.as_str(), "deleted");
        }
        let target = crate::target_profile::CURRENT;
        dependencies.insert("version", &self.base_version);
        dependencies.insert("platform", target.arch);
        dependencies.insert("abi", target.python_abi);
        let hash = |group| sha256(&serde_json::to_vec(&group).expect("ordered file digests"));
        Components {
            dependencies: hash(dependencies),
            backend: hash(backend),
            entry_auth: hash(entry_auth),
            official_console: hash(official),
            dsh_web: crate::console_addon::fingerprint(),
        }
    }

    fn receipt(&self) -> Receipt {
        Receipt {
            schema: 1,
            version: self.base_version.clone(),
            manifest: self.fingerprint.clone(),
            components: self.components(),
            files: self
                .runtime_files()
                .map(|file| (file.path.clone(), file.sha256.clone()))
                .collect(),
        }
    }

    pub(super) fn legacy_runtime_matches(&self, venv: &Path, marker: &str) -> Result<bool, String> {
        if !self.external_console()
            || marker.len() != 64
            || !marker.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Ok(false);
        }
        let Ok(package) = python_package(venv) else {
            return Ok(false);
        };
        if installed_version(&package).as_ref() != Some(&self.base_version)
            || !self.console_complete
        {
            return Ok(false);
        }
        self.requirements_lock()?;
        self.bootstrap_lock()?;
        self.receipt().intact(&package)
    }

    pub(super) fn record_components(&self, venv: &Path) -> Result<(), String> {
        let data = serde_json::to_string(&self.receipt()).map_err(|e| e.to_string())?;
        if data.len() > MAX_MANIFEST_BYTES {
            return Err("组件回执超过大小限制".into());
        }
        crate::install::atomic_write_0600(&venv.join(RECEIPT).to_string_lossy(), &data)
            .map_err(|e| format!("写入组件回执失败: {e}"))
    }

    pub(super) fn components_current(
        &self,
        venv: &Path,
        marker: &str,
    ) -> Result<Option<bool>, String> {
        let Some(previous) = Receipt::load(venv, marker)? else {
            return Ok(None);
        };
        if !previous.components.same_environment(&self.components())
            || previous.version != self.base_version
        {
            return Ok(Some(false));
        }
        let package = python_package(venv)?;
        for file in self.runtime_deletes() {
            if existing_target(&package, relative_payload_path(&file.path)?)?.is_some() {
                return Ok(Some(false));
            }
        }
        let complete = previous.runtime_files().count() == self.runtime_files().count()
            && self
                .runtime_files()
                .all(|f| previous.files.get(&f.path) == Some(&f.sha256));
        Ok(Some(complete && previous.intact(&package)?))
    }

    pub(in crate::install) fn reuse_dependencies(
        &self,
        venv: &Path,
        pin: &Path,
    ) -> Result<bool, String> {
        if !venv.join("pyvenv.cfg").is_file()
            || !venv.join("bin/python3").is_file()
            || !super::active(venv)
            || !crate::version::has_bundled_patch(&self.base_version)
        {
            return Ok(false);
        }
        let Some(parent) = pin.parent().and_then(Path::to_str) else {
            return Ok(false);
        };
        if crate::platform::pinned_kernel_version(parent).as_ref() != Some(&self.base_version) {
            return Ok(false);
        }
        let marker = read_regular(&venv.join(super::MARKER_FILE), MAX_MANIFEST_BYTES)?;
        let marker = std::str::from_utf8(&marker)
            .map_err(|_| "补丁标记不是 UTF-8")?
            .trim();
        if self.fingerprint == marker {
            // A manual reinstall of the current revision is an explicit request to repair it.
            return Ok(false);
        }
        let Some(old) = Receipt::load(venv, marker)? else {
            return Ok(self.legacy_runtime_matches(venv, marker)?
                && self.console_pending(Path::new(parent), venv));
        };
        let next = self.components();
        if old.version != self.base_version || old.components.dependencies != next.dependencies {
            return Ok(false);
        }
        let package = python_package(venv)?;
        super::require_directory(&venv.join("bin"))?;
        if !venv
            .join("pyvenv.cfg")
            .symlink_metadata()
            .is_ok_and(|meta| meta.is_file())
        {
            return Err("增量更新要求 pyvenv.cfg 为普通文件".into());
        }
        if !LOCKS.iter().all(|&name| {
            self.files
                .iter()
                .any(|f| f.path == name && old.files.get(name) == Some(&f.sha256))
        }) {
            return Err("组件回执缺少匹配的依赖锁，请按原版本修复".into());
        }
        if installed_version(&package).as_ref() != Some(&self.base_version) {
            return Ok(false);
        }
        let paths: std::collections::BTreeSet<_> = self
            .files
            .iter()
            .map(|f| &f.path)
            .chain(self.delete_files.iter().map(|f| &f.path))
            .collect();
        if old.runtime_files().any(|(path, _)| !paths.contains(path)) {
            return Ok(false);
        }
        if !old.intact(&package)? {
            return Err("实装文件与组件回执不符，拒绝增量覆盖，请修复原内核".into());
        }
        Ok(true)
    }
}
