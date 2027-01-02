use super::{
    active, ensure_parent_directories, existing_target, has_bundled_patch, installed_version,
    python_package, read_regular, require_directory, sha256, BasePathPatch, InstallChannel, Pass,
    VerifiedPayload, MAX_MANIFEST_BYTES, MAX_MANIFEST_FILES, MAX_PAYLOAD_BYTES,
    MAX_PAYLOAD_FILE_BYTES,
};
use crate::install::{atomic_write_0600, sync_dir};
use std::{
    collections::BTreeMap,
    fs,
    io::{self, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
};

const PROTOCOL: [&str; 5] = [
    "app/_app.py",
    "app/console_static.py",
    "app/auth.py",
    "app/fnos_entry.py",
    "app/base_path.py",
];

fn fingerprint(files: &BTreeMap<String, String>) -> String {
    sha256(&serde_json::to_vec(files).expect("ordered file digests"))
}

struct Store {
    root: PathBuf,
    protocol: BTreeMap<String, String>,
}

impl Store {
    fn open(var: &Path, package: &Path, version: &str, create: bool) -> Option<Self> {
        if !var.is_absolute() || !has_bundled_patch(version) {
            return None;
        }
        require_directory(var).ok()?;
        let mut protocol = BTreeMap::new();
        for name in PROTOCOL {
            if let Some(path) = existing_target(package, Path::new(name)).ok()? {
                protocol.insert(
                    name.into(),
                    sha256(&read_regular(&path, MAX_PAYLOAD_FILE_BYTES).ok()?),
                );
            }
        }
        if !PROTOCOL[..2]
            .iter()
            .all(|&name| protocol.contains_key(name))
        {
            return None;
        }
        let owner = var.symlink_metadata().ok()?.uid();
        let mut root = var.to_owned();
        for name in ["official-console", version] {
            root.push(name);
            if create {
                match fs::DirBuilder::new().mode(0o700).create(&root) {
                    Ok(()) => {
                        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).ok()?;
                        sync_dir(root.parent()?).ok()?;
                    }
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
                    Err(_) => return None,
                }
            }
            let meta = root.symlink_metadata().ok()?;
            if !meta.is_dir() || meta.uid() != owner || meta.mode() & 0o7777 != 0o700 {
                return None;
            }
        }
        Some(Self { root, protocol })
    }

    fn compatible(&self, patch: &BasePathPatch) -> bool {
        patch.console_complete
            && patch
                .files
                .iter()
                .filter(|f| PROTOCOL.contains(&f.path.as_str()))
                .all(|f| self.protocol.get(&f.path) == Some(&f.sha256))
            && PROTOCOL[..2]
                .iter()
                .all(|name| patch.files.iter().any(|f| f.path == *name))
    }

    fn record(&self) -> PathBuf {
        self.root
            .join(format!("verified-{}.json", fingerprint(&self.protocol)))
    }

    fn history(&self) -> Vec<String> {
        let path = self.record();
        let read = || {
            let meta = path.symlink_metadata().ok()?;
            if !meta.is_file()
                || meta.nlink() != 1
                || meta.mode() & 0o7777 != 0o600
                || meta.uid() != self.root.symlink_metadata().ok()?.uid()
            {
                return None;
            }
            let ids: Vec<String> = serde_json::from_slice(&read_regular(&path, 256).ok()?).ok()?;
            (ids.len() <= 2
                && ids
                    .iter()
                    .all(|id| id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit())))
            .then_some(ids)
        };
        read().unwrap_or_default()
    }

    fn remember(&self, id: &str) -> Result<(), String> {
        let mut ids = self.history();
        if ids.first().is_some_and(|last| last == id) {
            return Ok(());
        }
        ids.retain(|old| old != id && self.verified(old).is_some());
        ids.insert(0, id.into());
        ids.truncate(2);
        atomic_write_0600(
            self.record().to_str().ok_or("无效的 Console 路径")?,
            &serde_json::to_string(&ids).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())
    }

    fn verified(&self, id: &str) -> Option<PathBuf> {
        let root = self.root.join(id);
        let mut files = BTreeMap::new();
        let mut pending = vec![root.clone()];
        let mut total = 0;
        let mut count = 0;
        while let Some(dir) = pending.pop() {
            let meta = dir.symlink_metadata().ok()?;
            if !meta.is_dir() || meta.mode() & 0o7777 != 0o555 {
                return None;
            }
            let mut empty = true;
            for entry in fs::read_dir(&dir).ok()? {
                empty = false;
                count += 1;
                let path = entry.ok()?.path();
                let name = path.strip_prefix(&root).ok()?;
                if count > MAX_MANIFEST_FILES * 8 || name.components().count() > 64 {
                    return None;
                }
                let meta = path.symlink_metadata().ok()?;
                if meta.is_dir() {
                    pending.push(path);
                } else {
                    if !meta.is_file()
                        || meta.nlink() != 1
                        || meta.mode() & 0o7777 != 0o444
                        || files.len() >= MAX_MANIFEST_FILES
                    {
                        return None;
                    }
                    let data = read_regular(&path, MAX_PAYLOAD_FILE_BYTES).ok()?;
                    total += data.len();
                    if total > MAX_PAYLOAD_BYTES {
                        return None;
                    }
                    files.insert(name.to_str()?.to_owned(), sha256(&data));
                }
            }
            if empty {
                return None;
            }
        }
        (fingerprint(&files) == id && crate::console_addon::valid_index(&root)).then_some(root)
    }

    fn publish(
        &self,
        patch: &BasePathPatch,
        mut launch: Option<&mut VerifiedPayload>,
    ) -> Result<PathBuf, String> {
        if !self.compatible(patch) {
            return Err("官方 Console 与实装入口协议不兼容".into());
        }
        let id = patch.console_id();
        let dest = self.root.join(&id);
        if matches!(dest.symlink_metadata(), Err(e) if e.kind() == io::ErrorKind::NotFound) {
            let mut stage = Stage::new(&self.root).map_err(|e| e.to_string())?;
            let mut pass = match launch.as_deref_mut() {
                Some(inputs) => Pass::publish(inputs, &patch.files),
                None => Pass::Reuse(patch.verified.as_ref().ok_or("缺少已验证的安装计划")?),
            };
            patch.walk_payload(true, &mut pass, |file, bytes| {
                let relative = Path::new(
                    file.path
                        .strip_prefix("console/")
                        .ok_or("非 Console 资源")?,
                );
                ensure_parent_directories(&stage.root, relative)?;
                let path = stage.root.join(relative);
                let mut output = fs::OpenOptions::new()
                    .create_new(true)
                    .write(true)
                    .mode(0o444)
                    .open(&path)
                    .map_err(|e| e.to_string())?;
                output
                    .write_all(bytes)
                    .and_then(|_| output.set_permissions(fs::Permissions::from_mode(0o444)))
                    .and_then(|_| output.sync_all())
                    .map_err(|e| e.to_string())?;
                for parent in path
                    .ancestors()
                    .skip(1)
                    .take_while(|p| p.starts_with(&stage.root))
                {
                    stage.dirs.insert(parent.to_owned());
                }
                Ok(())
            })?;
            if !crate::console_addon::valid_index(&stage.root)
                || sha256(&read_regular(
                    &patch.root.join("manifest.json"),
                    MAX_MANIFEST_BYTES,
                )?) != patch.fingerprint
            {
                return Err("官方 Console 入口无效或清单已变化".into());
            }
            match launch.as_deref_mut() {
                Some(inputs) => inputs.seal()?,
                None => patch.recheck_inputs()?,
            }
            stage.commit(&dest).map_err(|e| e.to_string())?;
        }
        let path = self.verified(&id).ok_or("官方 Console 目录校验失败")?;
        if let Some(inputs) = launch {
            inputs.recheck()?;
            self.remember(&id)?;
        } else {
            patch.recheck_inputs()?;
        }
        Ok(path)
    }
}

struct Stage {
    root: PathBuf,
    dirs: std::collections::BTreeSet<PathBuf>,
}

impl Stage {
    fn new(root: &Path) -> io::Result<Self> {
        let mut nonce = [0; 16];
        ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut nonce)
            .map_err(|_| io::Error::other("无法创建 Console 暂存目录"))?;
        let root = root.join(format!(".stage-{}", sha256(&nonce)));
        fs::DirBuilder::new().mode(0o700).create(&root)?;
        Ok(Self {
            root,
            dirs: Default::default(),
        })
    }

    fn commit(mut self, dest: &Path) -> io::Result<()> {
        for dir in self.dirs.iter().rev() {
            fs::set_permissions(dir, fs::Permissions::from_mode(0o555))?;
            sync_dir(dir)?;
        }
        fs::rename(&self.root, dest)?;
        self.root.clear();
        sync_dir(dest.parent().unwrap())
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        if !self.root.as_os_str().is_empty() {
            for dir in &self.dirs {
                if require_directory(dir).is_ok() {
                    let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
                }
            }
            let _ = fs::remove_dir_all(&self.root);
        }
    }
}

impl BasePathPatch {
    fn console_id(&self) -> String {
        fingerprint(
            &self
                .files
                .iter()
                .filter_map(|file| {
                    Some((
                        file.path.strip_prefix("console/")?.to_owned(),
                        file.sha256.clone(),
                    ))
                })
                .collect(),
        )
    }

    pub(crate) fn console_pending(&self, var: &Path, venv: &Path) -> bool {
        if !self.external_console() {
            return false;
        }
        let Ok(package) = python_package(venv) else {
            return false;
        };
        if installed_version(&package).as_ref() != Some(&self.base_version) {
            return false;
        }
        let Some(store) = Store::open(var, &package, &self.base_version, false) else {
            return true;
        };
        let id = self.console_id();
        store.history().first() != Some(&id) || store.verified(&id).is_none()
    }

    pub(in crate::install) fn prepare_console(
        &self,
        var: &Path,
        venv: &Path,
    ) -> Result<(), String> {
        if !self.external_console() {
            return Ok(());
        }
        self.recheck_inputs()?;
        Store::open(var, &python_package(venv)?, &self.base_version, true)
            .ok_or("官方 Console 存储或协议不可用")?
            .publish(self, None)
            .map(|_| ())
    }

    pub(in crate::install) fn check_wheel_console(&self, venv: &Path) -> Result<(), String> {
        if !self.external_console() {
            return Ok(());
        }
        let package = python_package(venv)?;
        for file in &self.files {
            if !file.path.starts_with("console/") {
                continue;
            }
            if let Some(path) = existing_target(&package, Path::new(&file.path))? {
                let hash = sha256(&read_regular(&path, MAX_PAYLOAD_FILE_BYTES)?);
                if file.original_sha256.as_ref() != Some(&hash) && hash != file.sha256 {
                    return Err(format!("官方内核文件已被修改: {}", file.path));
                }
            } else if file.original_sha256.is_some() {
                return Err(format!("官方内核文件缺失: {}", file.path));
            }
        }
        for file in &self.delete_files {
            super::check_delete_target(&package, file)?;
        }
        Ok(())
    }
}

#[cfg(test)]
pub(crate) fn test_bundle(dir: &Path) -> PathBuf {
    let package = python_package(&dir.join("home/venv")).unwrap();
    let store = Store::open(&dir.join("var"), &package, "2.3.1.post1", true).unwrap();
    let id = fingerprint(&BTreeMap::from([(
        "index.html".to_string(),
        sha256(b"official"),
    )]));
    let root = store.root.join(&id);
    fs::create_dir(&root).unwrap();
    fs::write(root.join("index.html"), b"official").unwrap();
    fs::set_permissions(root.join("index.html"), fs::Permissions::from_mode(0o444)).unwrap();
    fs::set_permissions(&root, fs::Permissions::from_mode(0o555)).unwrap();
    assert_eq!(store.verified(&id).as_ref(), Some(&root));
    store.remember(&id).unwrap();
    root
}

pub(crate) fn select(var: &Path, venv: &Path, launch: bool) -> Option<PathBuf> {
    let package = python_package(venv).ok()?;
    let version = installed_version(&package);
    if version.as_deref().is_some_and(has_bundled_patch) {
        if !active(venv) {
            return None;
        }
        let version = version?;
        let store = Store::open(var, &package, &version, launch)?;
        if launch {
            let mut inputs = VerifiedPayload::new(var);
            let result = super::load_channel(
                &InstallChannel::Exact(version),
                &mut Pass::Verify(&mut inputs),
            )
            .and_then(|p| store.publish(&p.ok_or("缺少官方 Console 清单")?, Some(&mut inputs)));
            match result {
                Ok(path) => return Some(path),
                Err(error) => eprintln!("[console] {error}，尝试已验证的兼容资源"),
            }
        }
        return store.history().iter().find_map(|id| store.verified(id));
    }
    if active(venv) && version.is_none() {
        return None;
    }
    crate::console_addon::official_root(venv)
}
