use crate::{
    install::base_path_patch::{installed_version, python_package, read_regular},
    management::{ManagementCore, ManagementError},
};
use ring::digest::{digest, SHA256};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs, io, os::unix::fs::MetadataExt, path::Path};

const MANIFEST: &[u8] = include_bytes!("../../vendor/dsh-web/manifest.json");
const PREFERENCE: &str = "console-preference.json";
const LEGACY: &str = "console-addon.json";
const PACKAGE_LIMIT: usize = 2 * 1024 * 1024;

#[derive(Deserialize)]
struct Component {
    version: String,
    kernels: Vec<String>,
    package_sha256: String,
    files: BTreeMap<String, Asset>,
}

#[derive(Deserialize)]
struct Asset {
    bytes: usize,
    sha256: String,
}

fn component() -> Component {
    serde_json::from_slice(MANIFEST).expect("reviewed dsh-web manifest")
}

fn hash(data: &[u8]) -> String {
    digest(&SHA256, data)
        .as_ref()
        .iter()
        .map(|v| format!("{v:02x}"))
        .collect()
}

fn directory(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|m| m.is_dir())
}

fn verify(root: &Path, component: &Component) -> Option<()> {
    if !root.is_absolute() || !directory(root.parent()?) {
        return None;
    }
    let mut found = 0;
    for dir in [root.to_owned(), root.join("assets")] {
        if !directory(&dir) {
            return None;
        }
        for entry in fs::read_dir(&dir).ok()? {
            let path = entry.ok()?.path();
            let name = path.strip_prefix(root).ok()?.to_str()?;
            if name == "assets" {
                continue;
            }
            let meta = path.symlink_metadata().ok()?;
            if !meta.is_file() || meta.mode() & 0o7333 != 0 || meta.nlink() != 1 {
                return None;
            }
            if name == "manifest.json" {
                if read_regular(&path, MANIFEST.len()).ok()? != MANIFEST {
                    return None;
                }
            } else {
                let asset = component.files.get(name)?;
                let data = read_regular(&path, asset.bytes).ok()?;
                if data.len() != asset.bytes || hash(&data) != asset.sha256 {
                    return None;
                }
            }
            found += 1;
        }
    }
    (found == component.files.len() + 1).then_some(())
}

pub(crate) fn fingerprint() -> String {
    hash(MANIFEST)
}

pub(crate) fn official_root(venv: &Path) -> Option<std::path::PathBuf> {
    let console = python_package(venv).ok()?.join("console");
    valid_index(&console).then_some(console)
}

pub(crate) fn valid_index(console: &Path) -> bool {
    check_index(console).is_some()
}

fn check_index(console: &Path) -> Option<()> {
    if !directory(console) {
        return None;
    }
    let index = read_regular(&console.join("index.html"), PACKAGE_LIMIT).ok()?;
    let html = std::str::from_utf8(&index).ok()?;
    if html.trim().is_empty() {
        return None;
    }
    for reference in html.split("=\"./assets/").skip(1) {
        let (file, _) = reference.split_once('"')?;
        if file.contains('/') || file.contains('\\') || file.starts_with('.') {
            return None;
        }
        let assets = console.join("assets");
        if !directory(&assets) {
            return None;
        }
        let meta = assets.join(file).symlink_metadata().ok()?;
        if !meta.is_file() || meta.len() == 0 {
            return None;
        }
    }
    Some(())
}

fn compatible(venv: &Path, component: &Component) -> Option<()> {
    let package = python_package(venv).ok()?;
    let version = installed_version(&package)?;
    let app = package.join("app");
    if !component.kernels.contains(&version)
        || !crate::version::has_bundled_patch(&version)
        || crate::runtime::web_base_path(venv).is_empty()
        || !directory(&app)
    {
        return None;
    }
    let protocol = [
        (
            "fnos_entry.py",
            include_bytes!("../../patches/qwenpaw-2.3.1.post1-base-path/payload/app/fnos_entry.py")
                .as_slice(),
        ),
        (
            "_app.py",
            include_bytes!("../../patches/qwenpaw-2.3.1.post1-base-path/payload/app/_app.py")
                .as_slice(),
        ),
        (
            "console_static.py",
            include_bytes!(
                "../../patches/qwenpaw-2.3.1.post1-base-path/payload/app/console_static.py"
            )
            .as_slice(),
        ),
        (
            "auth.py",
            include_bytes!("../../patches/qwenpaw-2.3.1.post1-base-path/payload/app/auth.py")
                .as_slice(),
        ),
    ];
    for (name, expected) in protocol {
        if read_regular(&app.join(name), expected.len()).ok()? != expected {
            return None;
        }
    }
    let renderer = read_regular(&app.join("base_path.py"), 64 * 1024).ok()?;
    (hash(&renderer) == "829cdd3ee746bc14f5648da9b2b2ca3e3a2e6593bb2236d0912bd38fa8737b4b")
        .then_some(())
}

fn registered(share: &Path) -> Option<()> {
    #[derive(Deserialize)]
    struct Auth {
        user: User,
    }
    #[derive(Deserialize)]
    struct User {
        username: String,
        password_hash: String,
        password_salt: String,
    }
    let dir = share.parent()?.join(".qwenpaw.secret");
    if !directory(&dir) {
        return None;
    }
    let bytes = read_regular(&dir.join("auth.json"), 1024 * 1024).ok()?;
    let user = serde_json::from_slice::<Auth>(&bytes).ok()?.user;
    let valid_hex =
        |s: &str, len| s.len() == len && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    let hash = user
        .password_hash
        .strip_prefix("scrypt$32768$8$1$")
        .unwrap_or(&user.password_hash);
    (!user.username.trim().is_empty() && valid_hex(hash, 64) && valid_hex(&user.password_salt, 32))
        .then_some(())
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Frontend {
    #[default]
    Official,
    DshWeb,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Reason {
    Register,
    Incompatible,
    Damaged,
    Legacy,
    Invalid,
}

fn unavailable(root: &Path, venv: &Path, share: &Path, spec: &Component) -> Option<Reason> {
    if registered(share).is_none() {
        Some(Reason::Register)
    } else if compatible(venv, spec).is_none() {
        Some(Reason::Incompatible)
    } else if verify(root, spec).is_none() {
        Some(Reason::Damaged)
    } else {
        None
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Preference {
    schema: u8,
    generation: u64,
    selection: Frontend,
    reason: Option<Reason>,
}

impl Preference {
    fn official(reason: Option<Reason>) -> Self {
        Self {
            schema: 1,
            generation: 0,
            selection: Frontend::Official,
            reason,
        }
    }

    fn save(&self, var: &Path) -> io::Result<String> {
        let json = serde_json::to_string(self)?;
        crate::install::atomic_write_0600(&var.join(PREFERENCE).to_string_lossy(), &json)?;
        Ok(hash(json.as_bytes()))
    }
}

fn missing(path: &Path) -> bool {
    path.symlink_metadata()
        .is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
}

fn load(var: &Path) -> (String, Preference) {
    let path = var.join(PREFERENCE);
    if missing(&path) {
        let reason = (!missing(&var.join(LEGACY))).then_some(Reason::Invalid);
        return ("0".into(), Preference::official(reason));
    }
    let Ok(bytes) = read_regular(&path, 4096) else {
        return (
            "unreadable".into(),
            Preference::official(Some(Reason::Invalid)),
        );
    };
    let preference = serde_json::from_slice::<Preference>(&bytes)
        .ok()
        .filter(|p| p.schema == 1)
        .unwrap_or_else(|| Preference::official(Some(Reason::Invalid)));
    (hash(&bytes), preference)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Stored {
    sha256: String,
    payload: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Legacy {
    enabled: bool,
    current: Option<Stored>,
    #[serde(rename = "previous")]
    _previous: Option<Stored>,
}

pub(crate) fn migrate(var: &Path, root: &Path, venv: &Path, share: &Path) -> io::Result<()> {
    if !missing(&var.join(PREFERENCE)) {
        return Ok(());
    }
    let legacy = var.join(LEGACY);
    let mut preference = Preference::official(None);
    if !missing(&legacy) {
        let old = read_regular(&legacy, 4 * PACKAGE_LIMIT + 2048)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Legacy>(&bytes).ok());
        let spec = component();
        match old {
            Some(Legacy { enabled: false, .. }) => (),
            Some(Legacy {
                current: Some(pkg), ..
            }) => {
                if pkg.payload.len() <= PACKAGE_LIMIT
                    && pkg.sha256.eq_ignore_ascii_case(&spec.package_sha256)
                    && hash(pkg.payload.as_bytes()) == spec.package_sha256
                    && unavailable(root, venv, share, &spec).is_none()
                {
                    preference.selection = Frontend::DshWeb;
                } else {
                    preference.reason = Some(Reason::Legacy);
                }
            }
            _ => preference.reason = Some(Reason::Invalid),
        }
    }
    preference.save(var).map(|_| ())
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Launch {
    pub(crate) selection: Frontend,
    reason: Option<Reason>,
}

fn resolve(preference: &Preference, unavailable: Option<Reason>) -> Launch {
    let reason = match preference.selection {
        Frontend::Official => preference.reason,
        Frontend::DshWeb => unavailable,
    };
    Launch {
        selection: if reason.is_some() {
            Frontend::Official
        } else {
            preference.selection
        },
        reason,
    }
}

pub(crate) fn prepare(var: &Path, root: &Path, venv: &Path, share: &Path) -> Launch {
    let (_, preference) = load(var);
    let problem = if preference.selection == Frontend::DshWeb {
        unavailable(root, venv, share, &component())
    } else {
        None
    };
    resolve(&preference, problem)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
    revision: String,
    selection: Frontend,
}

#[derive(Serialize)]
pub(crate) struct Status {
    success: bool,
    revision: String,
    version: String,
    selection: Frontend,
    current: &'static str,
    next: Frontend,
    pending_restart: bool,
    reason: Option<Reason>,
    unavailable: Option<Reason>,
    official_missing: bool,
}

impl ManagementCore {
    pub(crate) fn console_addon(&self, request: Option<&[u8]>) -> Result<Status, ManagementError> {
        let _guard = request.map(|_| self.begin_operation()).transpose()?;
        let var = Path::new(&self.var_dir);
        let (mut revision, mut preference) = load(var);
        let change = request
            .map(serde_json::from_slice::<Change>)
            .transpose()
            .map_err(|_| ManagementError::InvalidSettings("无效的对话前端选择".into()))?;
        if change.as_ref().is_some_and(|c| c.revision != revision) {
            return Err(ManagementError::StaleRevision);
        }
        let runtime = self.runtime_adapter();
        let venv = runtime.venv_dir();
        let spec = component();
        let problem = unavailable(
            &self.kernel.console_root,
            venv,
            Path::new(&self.share_dir),
            &spec,
        );
        if let Some(change) = change {
            if change.selection == Frontend::DshWeb && problem.is_some() {
                return Err(ManagementError::InvalidSettings(
                    "内置前端不可用，请刷新检查注册、内核和组件状态".into(),
                ));
            }
            preference.selection = change.selection;
            preference.reason = None;
            preference.generation = preference
                .generation
                .checked_add(1)
                .ok_or_else(|| ManagementError::OperationFailed("偏好版本已耗尽".into()))?;
            revision = preference
                .save(var)
                .map_err(|e| ManagementError::OperationFailed(format!("保存前端偏好失败: {e}")))?;
        }
        let next = resolve(&preference, problem);
        let (running, launch) = self.kernel.console_status();
        let current = match launch.map(|l| l.selection) {
            Some(Frontend::Official) => "official",
            Some(Frontend::DshWeb) => "dsh-web",
            None if running => "unknown",
            None => "stopped",
        };
        let official_missing = venv.join("bin/python3").is_file()
            && crate::install::base_path_patch::official::select(var, venv, false).is_none();
        Ok(Status {
            success: true,
            revision,
            version: spec.version,
            selection: preference.selection,
            current,
            next: next.selection,
            pending_restart: running && launch.is_none_or(|l| l.selection != next.selection),
            reason: next.reason.or_else(|| {
                launch
                    .filter(|_| preference.selection == Frontend::DshWeb)
                    .and_then(|l| l.reason)
                    .filter(|reason| !matches!(reason, Reason::Legacy | Reason::Invalid))
            }),
            unavailable: problem,
            official_missing,
        })
    }
}

#[cfg(test)]
const PACKAGE: &str = include_str!("../../vendor/dsh-web/dsh-web.qpa");

#[cfg(test)]
pub(crate) fn test_install(dir: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let venv = dir.join("home/venv");
    let site = venv.join("lib/python3.12/site-packages");
    let app = site.join("qwenpaw/app");
    fs::create_dir_all(&app).unwrap();
    fs::create_dir_all(venv.join("bin")).unwrap();
    fs::write(venv.join("bin/python3"), []).unwrap();
    let patch = Path::new(env!("CARGO_MANIFEST_DIR")).join("../patches");
    for name in [
        "_app.py",
        "auth.py",
        "console_static.py",
        "fnos_entry.py",
        "base_path.py",
    ] {
        let v = if name == "base_path.py" {
            "2.3.1"
        } else {
            "2.3.1.post1"
        };
        fs::copy(
            patch.join(format!("qwenpaw-{v}-base-path/payload/app/{name}")),
            app.join(name),
        )
        .unwrap();
    }
    fs::create_dir(site.join("qwenpaw/console")).unwrap();
    fs::write(site.join("qwenpaw/console/index.html"), "official").unwrap();
    let dist = site.join("qwenpaw-2.3.1.post1.dist-info");
    fs::create_dir(&dist).unwrap();
    fs::write(
        dist.join("METADATA"),
        "Name: qwenpaw\nVersion: 2.3.1.post1\n",
    )
    .unwrap();
    fs::write(venv.join(".qwenpaw-base-path-patch"), "test").unwrap();
    fs::create_dir(dir.join(".qwenpaw.secret")).unwrap();
    let user = serde_json::json!({"user":{"username":"fixture", "password_hash":format!("scrypt$32768$8$1${}", "a".repeat(64)), "password_salt":"b".repeat(32)}});
    fs::write(dir.join(".qwenpaw.secret/auth.json"), user.to_string()).unwrap();
    let root = dir.join("www/dsh-web");
    fs::create_dir_all(root.join("assets")).unwrap();
    let write = |name: &str, data: &[u8]| {
        fs::write(root.join(name), data).unwrap();
        fs::set_permissions(root.join(name), fs::Permissions::from_mode(0o444)).unwrap();
    };
    let pkg: serde_json::Value = serde_json::from_str(PACKAGE).unwrap();
    for f in pkg["files"].as_array().unwrap() {
        write(
            f["path"].as_str().unwrap(),
            f["content"].as_str().unwrap().as_bytes(),
        );
    }
    write("LICENSE", pkg["license"].as_str().unwrap().as_bytes());
    write(
        "THIRD_PARTY_NOTICES.md",
        pkg["notices"].as_str().unwrap().as_bytes(),
    );
    write("manifest.json", MANIFEST);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::test_support::TestDir;
    use serde_json::json;

    #[test]
    fn migrates_once_and_never_loads_external_bytes() {
        let dir = TestDir::new("console-migrate");
        let state = dir.state(0);
        test_install(&dir.0);
        let var = Path::new(&state.var_dir);
        let legacy = var.join(LEGACY);
        let pref = var.join(PREFERENCE);
        let run = || {
            migrate(
                var,
                &state.kernel.console_root,
                &dir.0.join("home/venv"),
                Path::new(&state.share_dir),
            )
            .unwrap()
        };
        let stored = |enabled: bool, payload: &str| {
            json!({"enabled":enabled, "current":{"payload":payload, "sha256":hash(PACKAGE.as_bytes())}}).to_string()
        };
        for (old, selection, reason) in [
            (None, Frontend::Official, None),
            (
                Some("{".to_string()),
                Frontend::Official,
                Some(Reason::Invalid),
            ),
            (Some(stored(false, PACKAGE)), Frontend::Official, None),
            (
                Some(stored(true, "foreign")),
                Frontend::Official,
                Some(Reason::Legacy),
            ),
            (Some(stored(true, PACKAGE)), Frontend::DshWeb, None),
        ] {
            if let Some(raw) = &old {
                fs::write(&legacy, raw).unwrap();
            }
            run();
            let original = fs::read(&pref).unwrap();
            assert_eq!(pref.metadata().unwrap().mode() & 0o777, 0o600);
            assert_eq!(fs::read_to_string(&legacy).ok(), old);
            fs::write(&legacy, "not executable").unwrap();
            run();
            assert_eq!(fs::read(&pref).unwrap(), original);
            let s = state.core.console_addon(None).unwrap();
            assert_eq!(
                (s.selection, s.next, s.reason),
                (selection, selection, reason)
            );
            fs::remove_file(&pref).unwrap();
        }
        fs::write(legacy, stored(true, PACKAGE)).unwrap();
        fs::write(
            dir.0.join(".qwenpaw.secret/auth.json"),
            r#"{"jwt_secret":"fixture"}"#,
        )
        .unwrap();
        run();
        assert_eq!(load(var).1.reason, Some(Reason::Legacy));
    }

    #[test]
    fn selection_and_every_launch_check_the_live_environment() {
        let dir = TestDir::new("console-fallback");
        let state = dir.state(0);
        test_install(&dir.0);
        let var = Path::new(&state.var_dir);
        let venv = dir.0.join("home/venv");
        let site = venv.join("lib/python3.12/site-packages");
        let root = &state.kernel.console_root;
        let start = || prepare(var, root, &venv, Path::new(&state.share_dir));
        assert_eq!(start().selection, Frontend::Official);
        let select = |revision: &str| {
            state.core.console_addon(Some(
                json!({"revision":revision,"selection":"dsh-web"})
                    .to_string()
                    .as_bytes(),
            ))
        };
        let saved = select("0").unwrap();
        assert_eq!(start().selection, Frontend::DshWeb);
        let console = site.join("qwenpaw/console");
        let user_console = dir.0.join("share/console/dist");
        fs::create_dir_all(&user_console).unwrap();
        fs::write(user_console.join("index.html"), "external").unwrap();
        fs::write(
            console.join("index.html"),
            r#"<script src="./assets/app.js"></script>"#,
        )
        .unwrap();
        assert!(official_root(&venv).is_none());
        assert!(state.core.console_addon(None).unwrap().official_missing);
        fs::create_dir(console.join("assets")).unwrap();
        fs::write(console.join("assets/app.js"), "fixture").unwrap();
        assert_eq!(official_root(&venv), Some(console));
        for (path, data, reason) in [
            (
                dir.0.join(".qwenpaw.secret/auth.json"),
                r#"{"jwt_secret":"test"}"#,
                Reason::Register,
            ),
            (
                dir.0.join(".qwenpaw.secret/auth.json"),
                r#"{"user":{"username":"test"}}"#,
                Reason::Register,
            ),
            (
                site.join("qwenpaw-2.3.1.post1.dist-info/METADATA"),
                "Name: qwenpaw\nVersion: 2.3.1\n",
                Reason::Incompatible,
            ),
            (
                site.join("qwenpaw/app/fnos_entry.py"),
                "unknown",
                Reason::Incompatible,
            ),
            (
                site.join("qwenpaw/app/base_path.py"),
                "unknown",
                Reason::Incompatible,
            ),
        ] {
            let old = fs::read(&path).unwrap();
            fs::write(&path, data).unwrap();
            assert!(select(&saved.revision).is_err());
            assert_eq!(start().reason, Some(reason));
            assert_eq!(start().selection, Frontend::Official);
            fs::write(path, old).unwrap();
        }
        let index = root.join("index.html");
        fs::rename(&index, dir.0.join("original")).unwrap();
        std::os::unix::fs::symlink(dir.0.join("original"), &index).unwrap();
        assert_eq!(start().reason, Some(Reason::Damaged));
        fs::remove_file(&index).unwrap();
        fs::write(&index, "damaged").unwrap();
        fs::set_permissions(
            &index,
            <fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o444),
        )
        .unwrap();
        fs::remove_file(site.join("qwenpaw/console/index.html")).unwrap();
        let fallback = state.core.console_addon(None).unwrap();
        assert_eq!(fallback.revision, saved.revision);
        assert!(fallback.official_missing);
        assert_eq!(fallback.next, Frontend::Official);
        assert_eq!(fallback.reason, Some(Reason::Damaged));
        assert!(select(&saved.revision).is_err());
        fs::write(var.join(PREFERENCE), "damaged").unwrap();
        assert_eq!(start().reason, Some(Reason::Invalid));
    }
}
