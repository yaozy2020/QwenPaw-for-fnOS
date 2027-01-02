//! Per-process tool paths for QwenPaw init and app. Never change the supervisor's
//! environment or the Python interpreter used to build an installation transaction.
use std::{
    collections::BTreeMap,
    env,
    ffi::OsString,
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

use serde_json::{json, Value};

const SYSTEM_PATH: &str = "/usr/local/bin:/usr/bin:/bin";

fn volume(name: &str) -> bool {
    name.strip_prefix("vol").is_some_and(|n| {
        !n.is_empty() && !n.starts_with('0') && n.bytes().all(|c| c.is_ascii_digit())
    })
}

// One suite per tool. Prefer declared dependencies over newer optional versions.
fn suite(name: &str) -> Option<(&'static str, u32)> {
    match name {
        "nodejs_v24" => return Some(("node", u32::MAX)),
        "python312" => return Some(("python3", u32::MAX)),
        "git" => return Some(("git", 0)),
        "go" | "golang" => return Some(("go", 0)),
        "rust" => return Some(("rustc", 0)),
        "java" | "jdk" => return Some(("java", 0)),
        _ => {}
    }
    let split = name.find(|c: char| c.is_ascii_digit())?;
    let (family, digits) = name.split_at(split);
    let tool = match family {
        "nodejs_v" => "node",
        "python" if digits.starts_with('3') => "python3",
        "php" if digits.starts_with('8') => "php",
        "jdk" | "java" => "java",
        _ => return None,
    };
    Some((tool, digits.parse::<u16>().ok()?.into()))
}

fn real_directory(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|m| m.is_dir())
}

fn suites(root: &Path) -> BTreeMap<&'static str, (u32, PathBuf)> {
    let apps = root.join("var/apps");
    let mut centers = Vec::new();
    if let Ok(volumes) = fs::read_dir(root) {
        for entry in volumes.flatten() {
            if entry.file_name().to_str().is_some_and(volume) && real_directory(&entry.path()) {
                let center = entry.path().join("@appcenter");
                if real_directory(&center) {
                    centers.push(center);
                }
            }
        }
    }
    centers.sort();
    let mut selected = BTreeMap::new();
    // Registered targets win ties. A volume may contain an older copy of the same suite.
    for parent in std::iter::once(&apps).chain(&centers) {
        let Ok(entries) = fs::read_dir(parent) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some((tool, priority)) = name.to_str().and_then(suite) else {
                continue;
            };
            // Skip redundant filesystem lookups only after a valid suite has won.
            if selected
                .get(tool)
                .is_some_and(|(previous, _)| *previous >= priority)
            {
                continue;
            }
            let registered = apps.join(&name).join("target");
            let candidate = if parent == &apps {
                registered.clone()
            } else {
                entry.path()
            };
            let Ok(dir) = candidate.canonicalize() else {
                continue;
            };
            if dir != registered && !centers.iter().any(|center| dir == center.join(&name)) {
                continue;
            }
            let bin = dir.join("bin");
            let Ok(executable) = bin.join(tool).canonicalize() else {
                continue;
            };
            if !real_directory(&bin)
                || !executable.starts_with(&dir)
                || !executable
                    .metadata()
                    .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
            {
                continue;
            }
            selected.insert(tool, (priority, dir));
        }
    }
    selected
}

fn system_library_paths() -> Vec<PathBuf> {
    let suffix = crate::target_profile::CURRENT.gnu_triplet;
    vec![
        Path::new("/usr/lib").join(suffix),
        Path::new("/lib").join(suffix),
    ]
}

#[cfg(test)]
pub(super) fn apply(command: &mut Command, venv: &Path, root: &Path) -> Result<(), String> {
    RuntimeResolver::new(root).discover(venv)?.apply(command);
    Ok(())
}

pub(super) struct RuntimeResolver<'a> {
    root: &'a Path,
}

#[derive(Clone)]
pub(crate) struct RuntimePlan {
    venv: PathBuf,
    path: OsString,
    libraries: Option<OsString>,
    base_python: Option<PathBuf>,
    node: Option<PathBuf>,
}

fn is_wrapper(path: &Path) -> bool {
    use std::io::Read;
    let mut magic = [0u8; 2];
    fs::File::open(path)
        .and_then(|mut f| f.read_exact(&mut magic))
        .is_ok()
        && &magic == b"#!"
}

fn check_elf(path: &Path, suite: &str) -> Result<(), String> {
    use std::io::Read;
    let expected = crate::target_profile::CURRENT;
    let mut header = [0u8; 20];
    if fs::File::open(path)
        .and_then(|mut f| f.read_exact(&mut header))
        .is_err()
        || &header[..7] != b"\x7fELF\x02\x01\x01"
        || u16::from_le_bytes([header[18], header[19]]) != expected.elf_machine
    {
        return Err(format!(
            "{suite} 缺失或架构错误，请在应用中心修复 {} 版 {suite}",
            expected.arch
        ));
    }
    Ok(())
}

impl<'a> RuntimeResolver<'a> {
    pub(super) fn new(root: &'a Path) -> Self {
        Self { root }
    }

    pub(super) fn discover(&self, venv: &Path) -> Result<RuntimePlan, String> {
        let mut tools = suites(self.root);
        let declared_tool = |name, binary: &str| {
            tools
                .get(name)
                .filter(|(rank, _)| *rank == u32::MAX)
                .map(|(_, path)| path.join("bin").join(binary))
        };
        let base_python = declared_tool("python3", "python3");
        let node = declared_tool("node", "node");
        let mut bins = vec![venv.join("bin")];
        let mut libs = Vec::new();
        let declared = [tools.remove("node"), tools.remove("python3")];
        for (_, dir) in declared.into_iter().flatten().chain(tools.into_values()) {
            bins.push(dir.join("bin"));
            let lib = dir.join("lib");
            if real_directory(&lib) {
                libs.push(lib);
            }
        }
        bins.extend(env::split_paths(SYSTEM_PATH));
        let path = env::join_paths(bins).map_err(|_| "运行环境目录无法加入 PATH")?;
        let mut libraries = env::var_os("LD_LIBRARY_PATH");
        if !libs.is_empty() {
            // fnOS Python also bundles OpenSSL, zlib, etc. Keep system tools on their
            // system libraries while making otherwise missing suite libraries visible.
            let mut search = system_library_paths();
            search.extend(libs);
            if let Some(inherited) = &libraries {
                for path in env::split_paths(&inherited) {
                    if path.is_absolute() && !search.contains(&path) {
                        search.push(path);
                    }
                }
            }
            libraries = Some(env::join_paths(search).map_err(|_| "无法设置动态库路径")?);
        }
        Ok(RuntimePlan {
            venv: venv.to_owned(),
            path,
            libraries,
            base_python,
            node,
        })
    }
}

impl RuntimePlan {
    fn check_node(&self) -> Result<(), String> {
        let node = self
            .node
            .as_ref()
            .ok_or("请在应用中心安装或修复 nodejs_v24")?;
        check_elf(node, "nodejs_v24")?;
        let mut cmd = crate::child_process::runtime(node);
        self.apply(&mut cmd);
        cmd.current_dir("/")
            .env_remove("NODE_OPTIONS")
            .arg("--version");
        let output =
            crate::install::run_with_output_limit(cmd, Duration::from_secs(5), "检查 Node", 4096);
        if !output.is_ok_and(|out| {
            out.status.success() && tool_version(&out.stdout).is_some_and(|v| v.starts_with("24."))
        }) {
            return Err("Node 24 版本或动态库异常，请在应用中心修复 nodejs_v24".into());
        }
        Ok(())
    }

    fn check_python(&self, python: &Path) -> Result<(), String> {
        check_elf(python, "python312")?;
        let mut cmd = crate::child_process::runtime(python);
        self.apply(&mut cmd);
        cmd.current_dir("/").args([
            "-IB",
            "-c",
            "import ssl,ctypes,sysconfig;print(sysconfig.get_config_var('SOABI'))",
        ]);
        let expected = format!("cpython-312-{}", crate::target_profile::CURRENT.gnu_triplet);
        let output = crate::install::run_with_output_limit(
            cmd,
            Duration::from_secs(10),
            "检查 Python ABI",
            4096,
        );
        if !output.is_ok_and(|out| {
            out.status.success() && String::from_utf8_lossy(&out.stdout).trim() == expected
        }) {
            return Err(format!(
                "需要 {expected}，请在应用中心修复 python312 及动态库，再按原版本重建环境"
            ));
        }
        Ok(())
    }

    pub(crate) fn install_python(
        &self,
        explicit: Option<PathBuf>,
        locked: bool,
    ) -> Result<PathBuf, String> {
        let explicit = explicit.or_else(|| env::var_os("QWENPAW_PYTHON_BIN").map(PathBuf::from));
        if let Some(path) = explicit {
            let minor = super::RuntimeAdapter::supported_minor(&path)?;
            if locked && minor != 12 {
                return Err("随包依赖锁需要 CPython 3.12，请在应用中心修复 python312".into());
            }
            if locked && !is_wrapper(&path) {
                self.check_python(&path)?;
            }
            if self.node.is_some() {
                self.check_node()?;
            }
            return Ok(path);
        }
        let path = self
            .base_python
            .as_ref()
            .ok_or("请在应用中心安装或修复 python312")?;
        self.check_python(path)?;
        self.check_node()?;
        Ok(path.clone())
    }

    pub(super) fn preflight(&self) -> Result<(), String> {
        let python = self.venv.join("bin/python3");
        if !python.is_file() {
            return Err("Python 环境缺失，请修复 python312 并按原版本重建内核".into());
        }
        if self.venv.join("pyvenv.cfg").is_file() {
            self.check_python(&python)?;
            if self.node.is_some() || env::var_os("QWENPAW_PYTHON_BIN").is_none() {
                self.check_node()?;
            }
        } else if !is_wrapper(&python) {
            check_elf(&python, "python312")?;
        }
        Ok(())
    }

    pub(crate) fn apply(&self, command: &mut Command) {
        command
            .env("PATH", &self.path)
            .env_remove("VIRTUAL_ENV")
            .env_remove("PYTHONHOME")
            .env_remove("PYTHONPATH");
        if let Some(libraries) = &self.libraries {
            command.env("LD_LIBRARY_PATH", libraries);
        }
    }

    fn check(&self, name: &str, deadline: Instant) -> Value {
        let Some(dir) = env::split_paths(&self.path).find(|bin| {
            bin.join(name)
                .metadata()
                .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        }) else {
            return json!({"name": name, "status": "missing"});
        };
        let source = if dir == self.venv.join("bin") {
            "venv"
        } else if env::split_paths(SYSTEM_PATH).any(|bin| bin == dir) {
            "system"
        } else {
            "fnos"
        };
        let report = |status: &str, version: Option<&str>| json!({"name": name, "source": source, "status": status, "version": version});
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return report("timeout", None);
        }
        // Keep the same lookup paths, but do not read workspace, user or package-manager settings.
        let mut command = Command::new(dir.join(name));
        command
            .env_clear()
            .current_dir("/")
            .env("HOME", "/")
            .env("PYTHONDONTWRITEBYTECODE", "1")
            .env("npm_config_offline", "true")
            .env("npm_config_logs_max", "0")
            .env("npm_config_update_notifier", "false")
            .env("GOTOOLCHAIN", "local")
            .env("RUSTUP_AUTO_INSTALL", "0");
        self.apply(&mut command);
        command.arg(match name {
            "go" => "version",
            "java" => "-version",
            _ => "--version",
        });
        let budget = if name == "pip" {
            remaining
        } else {
            remaining.min(Duration::from_millis(1200))
        };
        let output = crate::install::run_with_output_limit(command, budget, "工具版本", 4096);
        match output {
            Ok(out) if out.status.success() => {
                let version = tool_version(&out.stdout).or_else(|| tool_version(&out.stderr));
                report("ready", version)
            }
            Err(e) if e.kind() == std::io::ErrorKind::TimedOut => report("timeout", None),
            _ => report("failed", None),
        }
    }
}

// Only return a numeric version, never a raw output line (e.g. pip includes a local path).
fn tool_version(bytes: &[u8]) -> Option<&str> {
    let line = std::str::from_utf8(bytes).ok()?.lines().next()?;
    line.split_ascii_whitespace().find_map(|word| {
        let word = word
            .trim_matches('"')
            .trim_start_matches("go")
            .trim_start_matches('v');
        let version = word.split(['-', '+', '_']).next()?;
        (version.len() <= 32
            && version.contains('.')
            && version
                .split('.')
                .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit())))
        .then_some(version)
    })
}

impl super::RuntimeAdapter {
    pub(crate) fn check_tools(&self) -> Result<Value, String> {
        let deadline = Instant::now() + Duration::from_secs(4);
        let environment = self.resolve()?;
        std::thread::scope(|scope| {
            // Cold pip imports on low-power CPUs can outlast the per-tool budget.
            let pip = std::thread::Builder::new()
                .spawn_scoped(scope, || environment.check("pip", deadline))
                .map_err(|e| format!("启动 pip 探测失败: {e}"))?;
            let mut tools = Vec::with_capacity(11);
            for name in [
                "python3", "uv", "node", "npm", "npx", "git", "go", "rustc", "java", "php",
            ] {
                tools.push(environment.check(name, deadline));
            }
            tools.insert(1, pip.join().map_err(|_| "pip 探测线程异常")?);
            Ok(json!({"venv": self.python().is_file(), "tools": tools}))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::test_support::TestDir;

    #[test]
    fn system_paths_follow_target_architecture() {
        let arch = env::consts::ARCH;
        assert_eq!(
            system_library_paths(),
            [
                PathBuf::from(format!("/usr/lib/{arch}-linux-gnu")),
                PathBuf::from(format!("/lib/{arch}-linux-gnu"))
            ]
        );
    }

    #[test]
    fn python_rebinds_across_volumes_and_rejects_wrong_machine() {
        use std::os::unix::fs::symlink;
        let dir = TestDir::new("rebind-python");
        let registered = dir.0.join("var/apps/python312");
        let target = registered.join("target");
        fs::create_dir_all(&registered).unwrap();
        let venv = dir.0.join("venv");
        let resolver = RuntimeResolver::new(&dir.0);
        for vol in ["vol1", "vol3"] {
            let suite = dir.0.join(vol).join("@appcenter/python312");
            fs::create_dir_all(suite.join("bin")).unwrap();
            let python = suite.join("bin/python3");
            fs::copy("/bin/true", &python).unwrap();
            symlink(&suite, &target).unwrap();
            let plan = resolver.discover(&venv).unwrap();
            assert_eq!(plan.base_python.as_deref(), Some(python.as_path()));
            let mut wrong = fs::read(&python).unwrap();
            wrong[18..20].copy_from_slice(&0u16.to_le_bytes());
            fs::write(&python, wrong).unwrap();
            assert!(check_elf(&python, "python312")
                .unwrap_err()
                .contains("应用中心"));
            fs::remove_file(&target).unwrap();
        }
    }

    #[test]
    fn skip_duplicate_suites_only_after_validating_the_preferred_target() {
        let dir = TestDir::new("duplicate-suites");
        let registered = dir.0.join("var/apps/nodejs_v24/target");
        let fallback = dir.0.join("vol1/@appcenter/nodejs_v24");
        for target in [&registered, &fallback] {
            fs::create_dir_all(target.join("bin")).unwrap();
            let tool = target.join("bin/node");
            fs::write(&tool, b"fixture").unwrap();
            fs::set_permissions(&tool, fs::Permissions::from_mode(0o755)).unwrap();
        }
        assert_eq!(suites(&dir.0)["node"].1, registered);
        fs::remove_file(registered.join("bin/node")).unwrap();
        assert_eq!(suites(&dir.0)["node"].1, fallback);
    }

    #[test]
    fn environment_check_handles_absent_venv_missing_tools_and_hung_commands() {
        let dir = TestDir::new("tool-lookup");
        let bin = dir.0.join("var/apps/nodejs_v24/target/bin");
        fs::create_dir_all(&bin).unwrap();
        let node = bin.join("node");
        fs::write(
            &node,
            "#!/bin/sh\necho $$ > \"${0%/*}/pid\"\nexec /bin/sleep 10\n",
        )
        .unwrap();
        fs::set_permissions(&node, fs::Permissions::from_mode(0o755)).unwrap();
        let venv = dir.0.join("venv");
        let env = RuntimeResolver::new(&dir.0).discover(&venv).unwrap();
        let started = Instant::now();
        assert_eq!(
            env.check("missing-tool-fixture", started)["status"],
            "missing"
        );
        fs::copy(&node, bin.join("pip")).unwrap();
        for name in ["node", "pip"] {
            let deadline = Instant::now() + Duration::from_millis(200);
            let result = env.check(name, deadline);
            assert_eq!(result["source"], "fnos");
            assert_eq!(result["status"], "timeout");
            let pid = fs::read_to_string(bin.join("pid")).unwrap();
            assert!(!Path::new("/proc").join(pid.trim()).exists());
            fs::remove_file(bin.join("pid")).unwrap();
        }
        assert!(started.elapsed() < Duration::from_secs(4));
        assert!(!venv.exists());
    }
}
