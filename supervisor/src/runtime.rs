use std::{
    io,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

#[cfg(test)]
use std::{io::Write, process::Stdio, time::Instant};

pub(crate) const WEB_PREFIX: &str = "/app/qwenpaw/web";

/// 启动、健康检查和网关必须使用同一挂载点；随包适配通过标记启用并向上游传入 QWENPAW_BASE_PATH。
pub(crate) fn web_base_path(venv: &Path) -> &'static str {
    if crate::install::base_path_patch::active(venv) {
        WEB_PREFIX
    } else {
        ""
    }
}

const METADATA_TIMEOUT: Duration = Duration::from_secs(15);
const INITIALIZE_TIMEOUT: Duration = Duration::from_secs(60);
const VERSION_PROBE: &str =
    "import importlib.metadata as metadata; print(metadata.version('qwenpaw'))";
const INIT_PROBE: &str =
    "import importlib.metadata as metadata; import qwenpaw; print(metadata.version('qwenpaw'))";
mod environment;
pub(crate) use environment::RuntimePlan;

#[derive(Debug)]
pub(crate) struct MetadataError {
    pub(crate) message: String,
    pub(crate) repairable: bool,
}

#[derive(Clone)]
pub(crate) struct RuntimeAdapter {
    venv_dir: PathBuf,
    share_dir: PathBuf,
    etc_dir: PathBuf,
    log_level: String,
}

impl RuntimeAdapter {
    pub(crate) fn new(
        venv_dir: impl Into<PathBuf>,
        share_dir: impl Into<PathBuf>,
        etc_dir: impl Into<PathBuf>,
        log_level: impl Into<String>,
    ) -> Self {
        Self {
            venv_dir: venv_dir.into(),
            share_dir: share_dir.into(),
            etc_dir: etc_dir.into(),
            log_level: log_level.into(),
        }
    }

    fn python(&self) -> PathBuf {
        self.venv_dir.join("bin/python3")
    }

    pub(crate) fn venv_dir(&self) -> &Path {
        &self.venv_dir
    }

    pub(crate) fn resolve(&self) -> Result<RuntimePlan, String> {
        environment::RuntimeResolver::new(Path::new("/")).discover(&self.venv_dir)
    }

    pub(crate) fn preflight(&self) -> Result<RuntimePlan, String> {
        let plan = self.resolve()?;
        plan.preflight()?;
        Ok(plan)
    }

    pub(crate) fn qwenpaw_command(&self) -> Result<Command, String> {
        Ok(self.command_with(&self.preflight()?))
    }

    pub(crate) fn command_with(&self, plan: &RuntimePlan) -> Command {
        let mut command = crate::child_process::runtime(&self.python());
        plan.apply(&mut command);
        command
            .args(["-m", "qwenpaw"])
            .current_dir(&self.share_dir)
            .env("HOME", &self.etc_dir)
            .env("QWENPAW_WORKING_DIR", &self.share_dir)
            .env("QWENPAW_LOG_LEVEL", &self.log_level)
            .env("QWENPAW_AUTH_ENABLED", "true")
            .env(
                "QWENPAW_DEPENDENCY_STATE_DIR",
                self.share_dir.join("dependency-environments"),
            );
        command
    }

    pub(crate) fn metadata_command_for(&self, python: &Path, plan: &RuntimePlan) -> Command {
        self.probe_command(python, INIT_PROBE, plan)
    }

    pub(crate) fn version_command(&self) -> Result<Command, String> {
        Ok(self.probe_command(&self.python(), VERSION_PROBE, &self.resolve()?))
    }

    fn probe_command(&self, python: &Path, probe: &str, plan: &RuntimePlan) -> Command {
        let mut command = crate::child_process::runtime(python);
        plan.apply(&mut command);
        command
            .args(["-c", probe])
            .current_dir(&self.share_dir)
            .env("HOME", &self.etc_dir)
            .env("QWENPAW_WORKING_DIR", &self.share_dir)
            .env(
                "QWENPAW_DEPENDENCY_STATE_DIR",
                self.share_dir.join("dependency-environments"),
            );
        command
    }

    pub(crate) fn metadata_version(&self) -> Result<String, MetadataError> {
        let plan = self.resolve().map_err(|message| MetadataError {
            message,
            repairable: false,
        })?;
        if self.venv_dir.join("pyvenv.cfg").is_file() && !self.python().is_file() {
            return Err(MetadataError {
                message: "Python 套件路径已失效，请按原版本重建环境".into(),
                repairable: true,
            });
        }
        let command = self.metadata_command_for(&self.python(), &plan);
        let output = crate::install::run_with_timeout(command, METADATA_TIMEOUT, "读取内核版本")
            .map_err(|error| MetadataError {
                message: format!("读取内核版本失败: {error}"),
                repairable: false,
            })?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(MetadataError {
                message: format!("读取内核版本失败: {}", output.status),
                repairable: output.status.code() == Some(1)
                    && stderr.lines().any(|line| {
                        line.starts_with("ModuleNotFoundError: ")
                            || line.starts_with("ImportError: ")
                    }),
            });
        }
        let version = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if version.is_empty() {
            return Err(MetadataError {
                message: "内核 metadata/import 探针未返回版本".into(),
                repairable: false,
            });
        }
        Ok(version)
    }

    #[cfg(test)]
    fn ensure_supported_python(python: &Path) -> Result<(), String> {
        Self::supported_minor(python).map(|_| ())
    }

    fn supported_minor(python: &Path) -> Result<u32, String> {
        let mut command = crate::child_process::runtime(python);
        command.arg("--version");
        let output =
            crate::install::run_with_timeout(command, METADATA_TIMEOUT, "检查 Python 版本")
                .map_err(|error| format!("检查 Python 版本失败: {error}"))?;
        if !output.status.success() {
            return Err(format!("检查 Python 版本失败: {}", output.status));
        }
        let text = if output.stdout.is_empty() {
            String::from_utf8_lossy(&output.stderr)
        } else {
            String::from_utf8_lossy(&output.stdout)
        };
        let version = text.trim().strip_prefix("Python ").unwrap_or_default();
        let mut parts = version.split('.');
        let major = parts.next().and_then(|value| value.parse::<u32>().ok());
        let minor = parts.next().and_then(|value| value.parse::<u32>().ok());
        match (major, minor) {
            (Some(3), Some(minor @ 11..=13)) => Ok(minor),
            _ => Err(format!(
                "QwenPaw 需要 Python >=3.11,<3.14；当前为 {}，请先调整解释器版本",
                text.trim()
            )),
        }
    }

    pub(crate) fn has_initial_data(&self) -> io::Result<bool> {
        let config = self.share_dir.join("config.json");
        let config_exists = match std::fs::symlink_metadata(&config) {
            Ok(_) => true,
            Err(error) if error.kind() == io::ErrorKind::NotFound => false,
            Err(error) => return Err(error),
        };
        let workspaces = self.share_dir.join("workspaces");
        let workspaces_exists = match std::fs::metadata(&workspaces) {
            Ok(metadata) => metadata.is_dir(),
            Err(error) if error.kind() == io::ErrorKind::NotFound => false,
            Err(error) => return Err(error),
        };
        Ok(config_exists || workspaces_exists)
    }

    #[cfg(test)]
    pub(crate) fn ensure_initialized(&self, cancelled: &dyn Fn() -> bool) -> Result<(), String> {
        self.ensure_initialized_with_timeout(INITIALIZE_TIMEOUT, cancelled)
    }

    pub(crate) fn ensure_initialized_with_state(
        &self,
        state: &crate::install::InstallState,
        pid_file: &Path,
    ) -> Result<(), String> {
        let initialized = self
            .has_initial_data()
            .map_err(|error| format!("检查 QwenPaw 数据目录失败: {error}"))?;
        if !initialized {
            let mut command = self.qwenpaw_command()?;
            command.args(["init", "--defaults"]);
            let output = state
                .run_cancellable_command_with_input(
                    command,
                    INITIALIZE_TIMEOUT,
                    "QwenPaw 初始化",
                    pid_file,
                    Some(b"Yes\n"),
                )
                .map_err(|error| format!("QwenPaw 初始化失败: {error}"))?;
            if !output.status.success() {
                return Err(format!("QwenPaw 初始化退出失败: {}", output.status));
            }
        }
        let var_dir = pid_file
            .parent()
            .ok_or_else(|| "无法确定安装目录暂存位置".to_string())?;
        if let Some(warning) =
            crate::project_dirs::apply_pending_install_directory(var_dir, &self.share_dir)
                .map_err(|error| format!("应用安装向导工作目录失败: {error}"))?
        {
            eprintln!("{warning}");
        }
        Ok(())
    }

    #[cfg(test)]
    fn ensure_initialized_with_timeout(
        &self,
        timeout: Duration,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<(), String> {
        if cancelled() {
            return Err("QwenPaw 初始化已取消".into());
        }
        if self
            .has_initial_data()
            .map_err(|error| format!("检查 QwenPaw 数据目录失败: {error}"))?
        {
            return Ok(());
        }

        let mut command = self.qwenpaw_command()?;
        command.args(["init", "--defaults"]);
        run_init_command(command, timeout, cancelled)
    }
}

#[cfg(test)]
fn run_init_command(
    mut command: Command,
    timeout: Duration,
    cancelled: &dyn Fn() -> bool,
) -> Result<(), String> {
    use std::os::unix::process::CommandExt;

    command
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0);
    let mut child = command
        .spawn()
        .map_err(|error| format!("启动 QwenPaw 初始化失败: {error}"))?;
    let pid = child.id() as i32;
    let mut input = child
        .stdin
        .take()
        .ok_or_else(|| "无法连接 QwenPaw 初始化输入".to_string())?;
    if let Err(error) = input.write_all(b"Yes\n") {
        terminate_process_group(&mut child, pid);
        return Err(format!("发送 QwenPaw 初始化确认失败: {error}"));
    }
    drop(input);

    let started = Instant::now();
    loop {
        if cancelled() {
            terminate_process_group(&mut child, pid);
            return Err("QwenPaw 初始化已取消".into());
        }
        if started.elapsed() >= timeout {
            terminate_process_group(&mut child, pid);
            return Err(format!(
                "QwenPaw 初始化超时({}s),已终止",
                timeout.as_secs_f64()
            ));
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                unsafe { libc::kill(-pid, libc::SIGKILL) };
                return if status.success() {
                    Ok(())
                } else {
                    Err(format!("QwenPaw 初始化退出失败: {status}"))
                };
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(25)),
            Err(error) => {
                terminate_process_group(&mut child, pid);
                return Err(format!("等待 QwenPaw 初始化失败: {error}"));
            }
        }
    }
}

#[cfg(test)]
fn terminate_process_group(child: &mut std::process::Child, pid: i32) {
    unsafe { libc::kill(-pid, libc::SIGTERM) };
    let deadline = Instant::now() + Duration::from_millis(250);
    while Instant::now() < deadline {
        if matches!(child.try_wait(), Ok(Some(_))) {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    unsafe { libc::kill(-pid, libc::SIGKILL) };
    let _ = child.kill();
    let _ = child.wait();
}

#[cfg(test)]
mod tests {
    use super::RuntimeAdapter;
    use std::{
        os::unix::fs::PermissionsExt,
        path::PathBuf,
        sync::{
            atomic::{AtomicBool, Ordering},
            Arc,
        },
        time::{Duration, Instant},
    };

    struct RuntimeFixture {
        root: PathBuf,
        adapter: RuntimeAdapter,
        python: PathBuf,
    }

    impl RuntimeFixture {
        fn new(label: &str) -> Self {
            static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let root = std::env::temp_dir().join(format!(
                "qwenpaw-runtime-{label}-{}-{}",
                std::process::id(),
                SEQ.fetch_add(1, Ordering::Relaxed)
            ));
            let venv = root.join("home/venv");
            let python = venv.join("bin/python3");
            let share = root.join("share");
            std::fs::create_dir_all(python.parent().unwrap()).unwrap();
            std::fs::create_dir_all(&share).unwrap();
            Self {
                adapter: RuntimeAdapter::new(&venv, &share, root.join("etc"), "debug"),
                root,
                python,
            }
        }

        fn write_python(&self, script: &str) {
            std::fs::write(&self.python, script).unwrap();
            std::fs::set_permissions(&self.python, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    impl Drop for RuntimeFixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn supported_python_versions_are_checked_from_stdout_or_stderr() {
        let fixture = RuntimeFixture::new("python-version");
        let write_python = |name: &str, script: &str| {
            let python = fixture.python.with_file_name(format!("python-{name}"));
            std::fs::write(&python, script).unwrap();
            std::fs::set_permissions(&python, std::fs::Permissions::from_mode(0o755)).unwrap();
            python
        };
        for (index, version) in ["3.11.0", "3.12.8", "3.13.1"].iter().enumerate() {
            let python = write_python(
                &format!("supported-{index}"),
                &format!("#!/bin/sh\n[ \"$1\" = \"--version\" ] || exit 2\nprintf 'Python {version}\\n'\n"),
            );
            assert!(
                RuntimeAdapter::ensure_supported_python(&python).is_ok(),
                "{version}"
            );
        }
        let python = write_python("stderr", "#!/bin/sh\nprintf 'Python 3.12.0\\n' >&2\n");
        assert!(RuntimeAdapter::ensure_supported_python(&python).is_ok());
        for (index, version) in ["3.10.9", "3.14.0", "2.7.18"].iter().enumerate() {
            let python = write_python(
                &format!("unsupported-{index}"),
                &format!("#!/bin/sh\nprintf 'Python {version}\\n'\n"),
            );
            let error = RuntimeAdapter::ensure_supported_python(&python).unwrap_err();
            assert!(error.contains(">=3.11,<3.14"), "{version}: {error}");
            assert!(error.contains(version), "{version}: {error}");
        }
        let python = write_python("invalid", "#!/bin/sh\nprintf 'not a version\\n'\n");
        assert!(RuntimeAdapter::ensure_supported_python(&python).is_err());
        let python = write_python("failed", "#!/bin/sh\nexit 7\n");
        assert!(RuntimeAdapter::ensure_supported_python(&python).is_err());
    }

    #[test]
    fn init_uses_fixed_argv_stdin_and_kernel_environment() {
        let fixture = RuntimeFixture::new("init-contract");
        fixture.write_python(&format!(
            "#!/bin/sh\nroot='{}'\nprintf '%s\\n' \"$@\" > \"$root/argv\"\ncat > \"$root/stdin\"\nprintf '%s\\n' \"$QWENPAW_WORKING_DIR\" \"$QWENPAW_LOG_LEVEL\" \"$QWENPAW_AUTH_ENABLED\" \"$QWENPAW_DEPENDENCY_STATE_DIR\" \"$PATH\" > \"$root/env\"\npwd > \"$root/cwd\"\n",
            fixture.root.display()
        ));

        fixture.adapter.ensure_initialized(&|| false).unwrap();

        let share = fixture.root.join("share");
        assert_eq!(
            std::fs::read_to_string(fixture.root.join("argv")).unwrap(),
            "-m\nqwenpaw\ninit\n--defaults\n"
        );
        assert_eq!(
            std::fs::read_to_string(fixture.root.join("stdin")).unwrap(),
            "Yes\n"
        );
        let env: Vec<_> = std::fs::read_to_string(fixture.root.join("env"))
            .unwrap()
            .lines()
            .map(str::to_string)
            .collect();
        assert_eq!(env[0], share.display().to_string());
        assert_eq!(env[1], "debug");
        assert_eq!(env[2], "true");
        assert_eq!(
            env[3],
            share.join("dependency-environments").display().to_string()
        );
        assert_eq!(
            std::env::split_paths(&env[4]).next().unwrap(),
            fixture.python.parent().unwrap()
        );
        assert!(env[4].ends_with(":/usr/local/bin:/usr/bin:/bin"));
        assert_eq!(
            std::fs::read_to_string(fixture.root.join("cwd"))
                .unwrap()
                .trim(),
            share.to_string_lossy()
        );
    }

    #[test]
    fn tools_use_venv_and_registered_fnos_suites_across_volumes() {
        use std::{fs, os::unix::fs::symlink, process::Command};
        let fixture = RuntimeFixture::new("fnos-tools");
        let root = &fixture.root;
        let venv = fixture.adapter.venv_dir();
        let tool = |dir: &std::path::Path, name: &str, result: &str| {
            fs::create_dir_all(dir.join("bin")).unwrap();
            let file = dir.join("bin").join(name);
            fs::write(&file, format!("#!/bin/sh\necho {result}\n")).unwrap();
            fs::set_permissions(file, fs::Permissions::from_mode(0o755)).unwrap();
        };
        for name in ["python", "python3", "pip", "uv"] {
            tool(venv, name, name);
        }
        let node = root.join("vol2/@appcenter/nodejs_v24");
        let registered = root.join("var/apps/nodejs_v24");
        fs::create_dir_all(&registered).unwrap();
        symlink(&node, registered.join("target")).unwrap();
        tool(&node, "node", "node24");
        tool(&node, "npm", "npm24");
        tool(&node, "npx", "npx24");
        tool(&root.join("vol1/@appcenter/nodejs_v24"), "node", "stale");
        tool(&root.join("var/apps/nodejs_v25/target"), "node", "node25");
        let python = root.join("var/apps/python312/target");
        tool(&python, "python3", "base");
        tool(&python, "python3-config", "py312");
        tool(&root.join("vol1/@appcenter/python313"), "python3", "py313");
        fs::create_dir(python.join("lib")).unwrap();
        for (package, binary) in [
            ("git", "git"),
            ("golang", "go"),
            ("rust", "rustc"),
            ("jdk21", "java"),
            ("php83", "php"),
        ] {
            tool(&root.join("vol3/@appcenter").join(package), binary, binary);
        }
        let mut cmd = Command::new("/bin/sh");
        super::environment::apply(&mut cmd, venv, root).unwrap();
        let out = cmd.args(["-ec", "python; python3; pip; uv; node; npm; npx; python3-config; git; go; rustc; java; php; echo \"$VIRTUAL_ENV\"; echo \"$PATH\"; echo \"$LD_LIBRARY_PATH\""]).output().unwrap();
        assert!(out.status.success(), "{out:?}");
        let text = String::from_utf8(out.stdout).unwrap();
        let lines: Vec<_> = text.lines().collect();
        assert_eq!(
            &lines[..13],
            [
                "python", "python3", "pip", "uv", "node24", "npm24", "npx24", "py312", "git", "go",
                "rustc", "java", "php"
            ]
        );
        assert_eq!(lines[13], "");
        assert_eq!(lines[14].matches("nodejs_v").count(), 1);
        assert!(!lines[14].contains("python313"));
        let libs: Vec<_> = std::env::split_paths(lines[15]).collect();
        let arch = std::env::consts::ARCH;
        assert_eq!(libs[0], PathBuf::from(format!("/usr/lib/{arch}-linux-gnu")));
        assert_eq!(libs[1], PathBuf::from(format!("/lib/{arch}-linux-gnu")));
        assert_eq!(libs[2], python.join("lib"));
    }

    #[test]
    fn managed_tools_do_not_inherit_an_outer_python_environment() {
        use std::process::Command;

        let fixture = RuntimeFixture::new("python-context");
        fixture.write_python("#!/bin/sh\nexit 0\n");
        let mut cmd = Command::new("/bin/sh");
        cmd.env("VIRTUAL_ENV", "/outer/venv")
            .env("PYTHONHOME", "/outer/python-home")
            .env("PYTHONPATH", "/outer/python-path");
        super::environment::apply(&mut cmd, fixture.adapter.venv_dir(), &fixture.root).unwrap();

        let out = cmd
            .args([
                "-ec",
                "printf '%s\\n' \"${VIRTUAL_ENV-unset}\" \"${PYTHONHOME-unset}\" \"${PYTHONPATH-unset}\"; command -v python3",
            ])
            .output()
            .unwrap();

        assert!(out.status.success(), "{out:?}");
        assert_eq!(
            String::from_utf8(out.stdout).unwrap(),
            format!("unset\nunset\nunset\n{}\n", fixture.python.display())
        );
    }

    #[test]
    fn tools_ignore_missing_unrelated_or_redirected_suites() {
        use std::{fs, os::unix::fs::symlink, process::Command};
        let fixture = RuntimeFixture::new("ignored-tools");
        let root = &fixture.root;
        let venv = fixture.adapter.venv_dir();
        fixture.write_python("#!/bin/sh\necho managed\n");
        let fake = root.join("vol1/@appcenter/python312-extra");
        fs::create_dir_all(fake.join("bin")).unwrap();
        fs::copy(&fixture.python, fake.join("bin/python3")).unwrap();
        fs::create_dir_all(root.join("var/apps/python312")).unwrap();
        symlink(&fake, root.join("var/apps/python312/target")).unwrap();
        let node = root.join("vol1/@appcenter/nodejs_v24");
        fs::create_dir(&node).unwrap();
        symlink(&fixture.python, fake.join("bin/node")).unwrap();
        symlink(fake.join("bin"), node.join("bin")).unwrap();
        let mut cmd = Command::new("/bin/sh");
        super::environment::apply(&mut cmd, venv, root).unwrap();
        let out = cmd
            .args(["-ec", "python3; echo \"$PATH\""])
            .output()
            .unwrap();
        assert!(out.status.success());
        assert_eq!(
            String::from_utf8(out.stdout).unwrap(),
            format!(
                "managed\n{}/bin:/usr/local/bin:/usr/bin:/bin\n",
                venv.display()
            )
        );
    }

    #[test]
    fn existing_config_or_workspaces_skips_init_without_invoking_python() {
        for marker in ["config.json", "workspaces"] {
            let fixture = RuntimeFixture::new(&format!("existing-{marker}"));
            fixture.write_python(&format!(
                "#!/bin/sh\ntouch '{}/called'\n",
                fixture.root.display()
            ));
            let path = fixture.root.join("share").join(marker);
            if marker == "workspaces" {
                std::fs::create_dir(&path).unwrap();
            } else {
                std::fs::write(&path, "existing user data").unwrap();
            }

            fixture.adapter.ensure_initialized(&|| false).unwrap();
            assert!(!fixture.root.join("called").exists(), "marker={marker}");
        }
    }

    #[test]
    fn metadata_probe_uses_kernel_working_and_dependency_environment() {
        let fixture = RuntimeFixture::new("metadata-probe");
        fixture.write_python(&format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{0}/home/probe-args'\nprintf '%s\\n' \"$HOME\" \"$QWENPAW_WORKING_DIR\" \"$QWENPAW_DEPENDENCY_STATE_DIR\" > '{0}/home/probe-env'\npwd > '{0}/home/probe-cwd'\nprintf '2.3.0\\n'\n",
            fixture.root.display()
        ));

        assert_eq!(fixture.adapter.metadata_version().unwrap(), "2.3.0");
        let args = std::fs::read_to_string(fixture.root.join("home/probe-args")).unwrap();
        assert!(args.starts_with("-c\n"));
        assert!(args.contains("importlib.metadata"));
        assert!(args.contains("import qwenpaw"));
        let share = fixture.root.join("share");
        assert_eq!(
            std::fs::read_to_string(fixture.root.join("home/probe-env")).unwrap(),
            format!(
                "{}\n{}\n{}\n",
                fixture.root.join("etc").display(),
                share.display(),
                share.join("dependency-environments").display()
            )
        );
        assert_eq!(
            std::fs::read_to_string(fixture.root.join("home/probe-cwd")).unwrap(),
            format!("{}\n", share.display())
        );
    }

    #[test]
    fn init_timeout_terminates_the_command_process_group() {
        let fixture = RuntimeFixture::new("init-timeout");
        fixture.write_python(&format!(
            "#!/bin/sh\ntouch '{}/started'\nexec /bin/sleep 30\n",
            fixture.root.display()
        ));
        let started = Instant::now();

        let result = fixture
            .adapter
            .ensure_initialized_with_timeout(Duration::from_millis(150), &|| false);

        assert!(result.is_err());
        assert!(started.elapsed() < Duration::from_secs(3));
        assert!(fixture.root.join("started").exists());
    }

    #[test]
    fn init_cancellation_terminates_the_command_process_group() {
        let fixture = RuntimeFixture::new("init-cancel");
        fixture.write_python(&format!(
            "#!/bin/sh\ntouch '{}/started'\nexec /bin/sleep 30\n",
            fixture.root.display()
        ));
        let cancelled = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&cancelled);
        let adapter = fixture.adapter.clone();
        let worker = std::thread::spawn(move || {
            adapter.ensure_initialized_with_timeout(Duration::from_secs(10), &|| {
                flag.load(Ordering::SeqCst)
            })
        });
        let deadline = Instant::now() + Duration::from_secs(2);
        while !fixture.root.join("started").exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(fixture.root.join("started").exists(), "init did not start");
        cancelled.store(true, Ordering::SeqCst);
        let started = Instant::now();
        assert!(worker.join().unwrap().is_err());
        assert!(started.elapsed() < Duration::from_secs(3));
    }
}
