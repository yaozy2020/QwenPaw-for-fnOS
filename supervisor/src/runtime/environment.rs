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

fn system_library_paths(arch: &str) -> Vec<PathBuf> {
    let suffix = match arch {
        "x86_64" => "x86_64-linux-gnu",
        "aarch64" => "aarch64-linux-gnu",
        _ => return Vec::new(),
    };
    vec![
        Path::new("/usr/lib").join(suffix),
        Path::new("/lib").join(suffix),
    ]
}

pub(super) fn apply(command: &mut Command, venv: &Path, root: &Path) -> Result<(), String> {
    ToolEnvironment::discover(venv, root)?.apply(command);
    Ok(())
}

struct ToolEnvironment<'a> {
    venv: &'a Path,
    path: OsString,
    libraries: Option<OsString>,
}

impl<'a> ToolEnvironment<'a> {
    fn discover(venv: &'a Path, root: &Path) -> Result<Self, String> {
        let mut tools = suites(root);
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
            let mut search = system_library_paths(env::consts::ARCH);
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
        Ok(Self {
            venv,
            path,
            libraries,
        })
    }

    fn apply(&self, command: &mut Command) {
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
        let output = crate::install::run_with_output_limit(
            command,
            remaining.min(Duration::from_millis(1200)),
            "工具版本",
            4096,
        );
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
        let environment = ToolEnvironment::discover(self.venv_dir(), Path::new("/"))?;
        let tools = [
            "python3", "pip", "uv", "node", "npm", "npx", "git", "go", "rustc", "java", "php",
        ]
        .map(|name| environment.check(name, deadline));
        Ok(json!({"venv": self.python().is_file(), "tools": tools}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::test_support::TestDir;

    #[test]
    fn system_paths_follow_target_architecture() {
        for arch in ["x86_64", "aarch64"] {
            assert_eq!(
                system_library_paths(arch),
                [
                    PathBuf::from(format!("/usr/lib/{arch}-linux-gnu")),
                    PathBuf::from(format!("/lib/{arch}-linux-gnu"))
                ]
            );
        }
        assert!(system_library_paths("unknown").is_empty());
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
        let env = ToolEnvironment::discover(&venv, &dir.0).unwrap();
        let started = Instant::now();
        let deadline = started + Duration::from_millis(200);
        assert_eq!(
            env.check("missing-tool-fixture", deadline)["status"],
            "missing"
        );
        let result = env.check("node", deadline);
        assert_eq!(result["source"], "fnos");
        assert_eq!(result["status"], "timeout");
        let pid = fs::read_to_string(bin.join("pid")).unwrap();
        assert!(!Path::new("/proc").join(pid.trim()).exists());
        assert!(started.elapsed() < Duration::from_secs(4));
        assert!(!venv.exists());
    }
}
