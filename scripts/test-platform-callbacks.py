#!/usr/bin/env python3
import argparse
import contextlib
from contextlib import contextmanager
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import signal
import socket
import stat
import subprocess
import tempfile
import time
import urllib.request
from unittest.mock import patch

from fixture_env import supervisor_env

ROOT = Path(__file__).resolve().parent.parent
SUPERVISOR_SOURCE = Path(os.environ.get(
    "QWENPAW_TEST_SUP_BIN", ROOT / "supervisor/target/release/qwenpaw-supervisor"
)).resolve()
RUNTIME_SOURCE = Path(os.environ.get(
    "QWENPAW_TEST_RUNTIME_BIN", ROOT / "supervisor/target/release/qwenpaw-test-runtime"
)).resolve()
CALLBACKS = {
    "install": (ROOT / "cmd/install_callback", "install"),
    "upgrade": (ROOT / "cmd/upgrade_callback", "upgrade"),
    "uninstall": (ROOT / "cmd/uninstall_callback", "uninstall"),
}
TERMINAL_PHASES = {"done", "failed"}
TENCENT_MIRROR = "https://mirrors.cloud.tencent.com/pypi/simple"
SAVED_ALIYUN_MIRROR = "https://mirrors.aliyun.com/pypi/simple/"
SHELL_VERSION = next(
    line.split("=", 1)[1].strip().split("-", 1)[0]
    for line in (ROOT / "manifest").read_text(encoding="utf-8").splitlines()
    if line.strip().startswith("version")
)
ONE_TIME_TENCENT_MIGRATION = SHELL_VERSION == "1.8.0"
CASE_FILTER = ""
CASE_COUNT = 0


def install_bootstrap_fixture(app, version=None):
    version = version or (ROOT / "patches/verified-version").read_text(encoding="ascii").strip()
    source = ROOT / "patches" / f"qwenpaw-{version}-base-path"
    target = app / "www/patches" / source.name
    appdir = target / "payload/app"
    appdir.mkdir(parents=True)
    entries = []
    for name in ("requirements.lock", "bootstrap.lock"):
        shutil.copy2(source / "payload/app" / name, appdir / name)
        entries.append({"path": f"app/{name}", "original_sha256": None, "sha256": sha256(appdir / name)})
    console = target / "payload/console/index.html"
    console.parent.mkdir(parents=True)
    console.write_bytes(b"isolated bootstrap console\n")
    entries.append({"path": "console/index.html", "original_sha256": None, "sha256": sha256(console)})
    target.joinpath("manifest.json").write_text(json.dumps({
        "schema_version": 1, "base_version": version, "console_complete": True,
        "files": entries, "delete_files": [],
    }))


def require(condition, message):
    if not condition:
        raise AssertionError(message)


def sha256(path):
    digest = hashlib.sha256()
    with path.open("rb") as source:
        for chunk in iter(lambda: source.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def free_port(excluded=()):
    while True:
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            port = sock.getsockname()[1]
        if port not in excluded:
            return port


def read_process(pid):
    try:
        raw = Path(f"/proc/{pid}/stat").read_text()
        fields = raw[raw.rfind(")") + 2:].split()
        executable = Path(f"/proc/{pid}/exe").resolve(strict=True)
        metadata = executable.stat()
        exe_id = (metadata.st_dev, metadata.st_ino)
        argv = Path(f"/proc/{pid}/cmdline").read_bytes().split(b"\0")
        environ = Path(f"/proc/{pid}/environ").read_bytes().split(b"\0")
        return {
            "pid": int(pid),
            "starttime": int(fields[19]),
            "state": fields[0],
            "ppid": int(fields[1]),
            "exe": executable,
            "exe_id": exe_id,
            "argv": tuple(arg for arg in argv if arg),
            "environ": frozenset(item for item in environ if item),
        }
    except (FileNotFoundError, ProcessLookupError, PermissionError, IndexError, ValueError, OSError):
        return None


def alive(identity):
    current = read_process(identity["pid"])
    if current is None:
        try:
            raw = Path(f"/proc/{identity['pid']}/stat").read_text()
            fields = raw[raw.rfind(")") + 2:].split()
            executable = Path(os.readlink(f"/proc/{identity['pid']}/exe"))
            deleted = str(executable).endswith(" (deleted)")
            return (deleted and int(fields[19]) == identity["starttime"]
                    and executable == Path(str(identity["exe"]) + " (deleted)")
                    and fields[0] not in {"Z", "X"})
        except (FileNotFoundError, ProcessLookupError, PermissionError, IndexError, ValueError, OSError):
            return False
    return identity_matches(current, identity) and current["state"] not in {"Z", "X"}


def identity_matches(current, expected):
    return all(current[key] == expected[key] for key in ("pid", "starttime", "exe_id"))


def env_contains(info, key, value):
    return os.fsencode(f"{key}={value}") in info["environ"]


def wait_for(predicate, timeout, message):
    deadline = time.monotonic() + timeout
    last_error = None
    while time.monotonic() < deadline:
        try:
            value = predicate()
            if value:
                return value
        except (FileNotFoundError, ConnectionError, OSError, ValueError) as error:
            last_error = error
        time.sleep(0.025)
    detail = f": {last_error}" if last_error else ""
    raise AssertionError(f"timed out waiting for {message}{detail}")


def pidfd_signal(identity, signum, fixture):
    require(hasattr(os, "pidfd_open") and hasattr(signal, "pidfd_send_signal"),
            "safe process cleanup requires pidfd_open and pidfd_send_signal")
    current = read_process(identity["pid"])
    if current is None:
        if not alive(identity):
            return False
        current = identity
    elif current["state"] in {"Z", "X"}:
        return False
    require(current is identity or identity_matches(current, identity),
            f"refusing to signal changed process identity pid={identity['pid']}")
    require(fixture.owns_process(current),
            f"refusing to signal process outside the temporary fixture pid={identity['pid']}")
    pidfd = os.pidfd_open(identity["pid"])
    try:
        current = read_process(identity["pid"])
        if current is None:
            if not alive(identity):
                return False
            current = identity
        elif current["state"] in {"Z", "X"}:
            return False
        require(current is identity or identity_matches(current, identity),
                f"process identity changed before pidfd signal pid={identity['pid']}")
        require(fixture.owns_process(current),
                f"process left the temporary fixture before pidfd signal pid={identity['pid']}")
        signal.pidfd_send_signal(pidfd, signum)
        return True
    finally:
        os.close(pidfd)


class Fixture:
    def __init__(self, parent, name, source_hashes, fail_pip=False, fnos_layout=False):
        self.root = parent / name
        if fnos_layout:
            volume = self.root / "vol1"
            self.home = volume / "@apphome/qwenpaw"
            self.etc = volume / "@appconf/qwenpaw"
            self.var = volume / "@appdata/qwenpaw"
        else:
            self.home = self.root / "home"
            self.var = self.root / "var"
            self.etc = self.root / "etc"
        self.share = self.root / "share"
        self.user_data = self.share / ".qwenpaw"
        self.user_secret = self.share / ".qwenpaw.secret"
        self.app = volume / "@appcenter/qwenpaw" if fnos_layout else self.root / "target"
        self.binary = self.app / "bin/qwenpaw-supervisor"
        self.runtime_source = self.root / "qwenpaw-test-runtime"
        for path in (self.home, self.var, self.etc, self.user_data, self.user_secret,
                     self.app / "bin", self.app / "ui"):
            path.mkdir(parents=True, exist_ok=True)
        install_bootstrap_fixture(self.app)
        # Match the package-owned var on an installed fnOS system. Unsafe legacy
        # permissions are exercised explicitly before invoking the callback.
        self.var.chmod(0o750)
        shutil.copy2(SUPERVISOR_SOURCE, self.binary)
        shutil.copy2(RUNTIME_SOURCE, self.runtime_source)
        os.chmod(self.binary, 0o755)
        os.chmod(self.runtime_source, 0o755)
        require(sha256(self.binary) == source_hashes["supervisor"],
                f"copied supervisor SHA256 mismatch in {name}")
        require(sha256(self.runtime_source) == source_hashes["runtime"],
                f"copied test runtime SHA256 mismatch in {name}")
        self.candidate_cmd.mkdir(parents=True, exist_ok=True)
        self.stage_candidate_helper()
        self.supervisor_port = free_port()
        self.service_port = free_port((self.supervisor_port,))
        self.ui_config = self.app / "ui/config"
        self.ui_config.write_text(json.dumps({
            ".url": {"qwenpaw.main": {"title": "QwenPaw", "port": str(self.service_port), "url": "/"}},
            "sentinel": "keep-outside-app-data",
        }))
        (self.var / "service_port").write_text(f"{self.service_port}\n")
        (self.var / "qwenpaw-log-level").write_text("info\n")
        self.control = self.root / "control"
        self.control.mkdir()
        self.sentinel = self.root / "outer-sentinel"
        self.sentinel.write_text("must survive uninstall remove\n")
        self.env = supervisor_env(self.home)
        self.env.update({
            "TRIM_APPDEST": str(self.app),
            "TRIM_PKGVAR": str(self.var),
            "TRIM_PKGHOME": str(self.home),
            "TRIM_PKGETC": str(self.etc),
            "TRIM_DATA_SHARE_PATHS": str(self.share),
            "TRIM_TEMP_LOGFILE": str(self.root / "platform.log"),
            "TRIM_SERVICE_PORT": str(self.service_port),
            "SUPERVISOR_PORT": str(self.supervisor_port),
            "SUPERVISOR_AUTOSTART": "1",
            "QWENPAW_WEB_PROXY_PORT": "off",
            "QWENPAW_PYTHON_BIN": str(self.runtime_source),
            "QWENPAW_TEST_CONTROL": str(self.control),
            "wizard_port": str(self.service_port),
            "wizard_log_level": "info",
            "wizard_pypi_mirror": "official",
        })
        if fail_pip:
            self.env["QWENPAW_TEST_FAIL_PIP"] = "1"
            (self.control / "fail-pip").write_text("yes\n")
        else:
            self.env.pop("QWENPAW_TEST_FAIL_PIP", None)
        self.manager_identities = []
        self.runtime_identities = []
        self.closed = False

    @property
    def venv(self):
        return self.home / "venv"

    @property
    def pin(self):
        return self.var / "qwenpaw-version"

    @property
    def helper(self):
        return self.installed_cmd / "qwenpaw-supervisor-helper"

    @property
    def legacy_var_helper(self):
        return self.var / "qwenpaw-supervisor-helper"

    @property
    def installed_cmd(self):
        return self.root / "cmd"

    @property
    def installed_helper(self):
        return self.installed_cmd / "qwenpaw-supervisor"

    @property
    def candidate_cmd(self):
        return self.root / "candidate/cmd"

    @property
    def candidate_helper(self):
        return self.candidate_cmd / "qwenpaw-supervisor"

    def stage_installed_helper(self):
        self.installed_helper.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(SUPERVISOR_SOURCE, self.installed_helper)
        os.chmod(self.installed_helper, 0o755)
        require(sha256(self.installed_helper) == sha256(SUPERVISOR_SOURCE),
                "installed helper fixture differs from the release supervisor")
        return self.installed_helper

    def stage_candidate_helper(self):
        self.candidate_helper.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(SUPERVISOR_SOURCE, self.candidate_helper)
        os.chmod(self.candidate_helper, 0o755)
        require(sha256(self.candidate_helper) == sha256(SUPERVISOR_SOURCE),
                "candidate helper fixture differs from the release supervisor")
        return self.candidate_helper

    def entry_path(self, name, directory=None):
        source = CALLBACKS[name][0] if name in CALLBACKS else ROOT / "cmd" / name
        path = Path(directory or self.installed_cmd) / f".isolated-{name}"
        path.parent.mkdir(parents=True, exist_ok=True)
        content = source.read_text(encoding="utf-8")
        for index, candidate in enumerate((
            "/var/apps/qwenpaw/target/bin/qwenpaw-supervisor",
            "/var/apps/qwenpaw/app/bin/qwenpaw-supervisor",
        )):
            content = content.replace(
                candidate,
                str(self.root / "unavailable-targets" / str(index) / "qwenpaw-supervisor"),
            )
        path.write_text(content, encoding="utf-8")
        os.chmod(path, 0o755)
        return path

    def manager_executable_ids(self):
        ids = set()
        for candidate in (self.binary, self.helper, self.installed_helper, self.candidate_helper):
            try:
                metadata = candidate.stat()
            except FileNotFoundError:
                continue
            if stat.S_ISREG(metadata.st_mode):
                ids.add((metadata.st_dev, metadata.st_ino))
        return ids

    def create_runtime(self, version, *, bad_import=False, fail_pip=False):
        binary = self.venv / "bin/python3"
        binary.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(self.runtime_source, binary.with_name("python3.real"))
        os.chmod(binary.with_name("python3.real"), 0o755)
        binary.write_text("#!/bin/bash\n"
                          'if [[ "$1 $2 $3" == "-m qwenpaw app" ]]; then echo old >> "$QWENPAW_TEST_CONTROL/app-launches"; fi\n'
                          "if [ \"${1:-}\" = -m ] && [ \"${2:-}\" = pip ]; then\n"
                          "  if [ \"${QWENPAW_TEST_FAIL_PIP:-0}\" = 1 ]; then\n"
                          "    printf 'failed\\n' >> \"$QWENPAW_TEST_CONTROL/pip-attempts\"\n"
                          "    exit 42\n"
                          "  fi\n"
                          "fi\n"
                          "if [ \"${1:-}\" = -c ] && [[ \"${2:-}\" == *'import qwenpaw'* ]] \\\n"
                          "    && [ \"$(stat -Lc '%i' -- \"$0\")\" = \"${QWENPAW_TEST_BAD_PYTHON_INODE:-}\" ]; then\n"
                          "  printf \"ModuleNotFoundError: No module named 'qwenpaw'\\n\" >&2\n"
                          "  exit 1\n"
                          "fi\n"
                          "exec \"$0.real\" \"$@\"\n")
        os.chmod(binary, 0o755)
        (self.venv / "installed").write_text(f"{version}\n")
        if bad_import:
            metadata = binary.stat()
            self.env["QWENPAW_TEST_BAD_PYTHON_INODE"] = str(metadata.st_ino)
        else:
            self.env.pop("QWENPAW_TEST_BAD_PYTHON_INODE", None)
        if fail_pip:
            self.env["QWENPAW_TEST_FAIL_PIP"] = "1"
            (self.control / "fail-pip").write_text("yes\n")
        else:
            self.env.pop("QWENPAW_TEST_FAIL_PIP", None)

    def callback(self, name, output_parent=None, directory=None, **overrides):
        if name in {"upgrade", "uninstall"} and directory is None:
            require(self.installed_helper.is_file(),
                    f"{name} callback requires an explicitly staged cmd supervisor")
        path = self.entry_path(name, directory=directory)
        env = self.env.copy()
        env.update({key: str(value) for key, value in overrides.items()})
        output_path = (output_parent or self.root) / f"callback-{name}-{time.monotonic_ns()}.log"
        with output_path.open("wb") as output:
            process = subprocess.Popen([str(path)], env=env, stdout=output,
                                       stderr=subprocess.STDOUT, start_new_session=True)
            identity = None
            identity_deadline = time.monotonic() + 2
            while process.poll() is None and identity is None and time.monotonic() < identity_deadline:
                identity = self.callback_identity(process.pid, path)
                if identity is None:
                    time.sleep(0.025)
            if process.poll() is None and identity is None:
                raise AssertionError(f"cannot verify {name} callback process identity; refusing unsafe cleanup")

            def signal_callback(signum):
                current = self.callback_identity(process.pid, path)
                if current is None and identity is not None and alive(identity):
                    current = identity
                require(current is not None,
                        f"cannot verify {name} callback identity; refusing to send signal {signum}")
                pidfd_signal(current, signum, self)

            try:
                return_code = process.wait(timeout=90)
            except subprocess.TimeoutExpired:
                signal_callback(signal.SIGTERM)
                try:
                    process.wait(timeout=3)
                except subprocess.TimeoutExpired:
                    signal_callback(signal.SIGKILL)
                    process.wait(timeout=3)
                raise AssertionError(f"{name} callback timed out; output: {output_path.read_text(errors='replace')}")
        output = output_path.read_text(errors="replace")
        self.track_owned_processes()
        return return_code, output

    def upgrade_init(self, directory=None):
        path = self.entry_path("upgrade_init", directory=directory)
        result = subprocess.run([str(path)], env=self.env, stdout=subprocess.PIPE,
                                stderr=subprocess.STDOUT, text=True, timeout=30)
        return result.returncode, result.stdout

    def callback_identity(self, pid, callback):
        info = read_process(pid)
        if info is None or info["state"] in {"Z", "X"}:
            return None
        callback_argv = os.fsencode(str(callback))
        is_callback_shell = info["exe"].name in {"bash", "sh", "dash"} and any(
            callback_argv in arg for arg in info["argv"])
        is_supervisor = info["exe_id"] in self.manager_executable_ids()
        if not is_callback_shell and not is_supervisor:
            return None
        if not env_contains(info, "TRIM_PKGVAR", self.var):
            return None
        return info

    def command(self, args, timeout=45):
        result = subprocess.run(args, env=self.env, stdout=subprocess.PIPE,
                                stderr=subprocess.STDOUT, text=True, timeout=timeout)
        return result.returncode, result.stdout

    def manager_identity(self):
        def current():
            pid = int((self.var / "supervisor.pid").read_text().strip())
            starttime = int((self.var / "supervisor.pid.starttime").read_text().strip())
            info = read_process(pid)
            if info is None or info["state"] in {"Z", "X"}:
                return None
            if info["exe_id"] not in self.manager_executable_ids():
                return None
            expected = {"pid": pid, "starttime": starttime, "exe_id": info["exe_id"]}
            if not identity_matches(info, expected):
                return None
            for key, value in (("TRIM_PKGVAR", self.var), ("TRIM_PKGHOME", self.home),
                               ("TRIM_APPDEST", self.app)):
                if not env_contains(info, key, value):
                    return None
            return info

        info = wait_for(current, 5, "registered supervisor process identity")
        if not any(identity_matches(item, info) for item in self.manager_identities):
            self.manager_identities.append(info)
        return info

    def start_manager(self, expect_kernel=False):
        code, output = self.command(["bash", str(ROOT / "cmd/main"), "start"])
        require(code == 0, f"native manager failed to start (rc={code}): {output}")
        self.manager_identity()
        require((self.var / "supervisor-control.sock").is_socket(),
                "native manager did not create the private control UDS")
        if expect_kernel:
            self.wait_kernel()

    def runtime_env(self):
        return {"HOME": str(self.etc), "QWENPAW_WORKING_DIR": str(self.user_data),
                "QWENPAW_TEST_CONTROL": str(self.control)}

    def owns_runtime(self, info):
        return all(env_contains(info, k, v) for k, v in self.runtime_env().items())

    def owns_process(self, info):
        if any(identity_matches(item, info) for item in self.runtime_identities):
            return self.owns_runtime(info)
        return env_contains(info, "TRIM_PKGVAR", self.var)

    def start_after_stopped_upgrade(self):
        health = self.runtime_health()
        require(not health["running"] and not health["reachable"], "upgrade started a previously stopped kernel")
        require(not (self.control / "app-launches").exists(), "upgrade briefly launched a stopped kernel")
        request = urllib.request.Request(
            f"http://127.0.0.1:{self.supervisor_port}/start", method="POST",
            headers={"X-Supervisor-Token": (self.var / "supervisor-token").read_text().strip()})
        with urllib.request.urlopen(request, timeout=5) as response:
            require(json.load(response)["success"], "manual start failed after stopped upgrade")
        self.wait_kernel()

    def wait_kernel(self):
        pid_path = self.venv / ".qwenpaw-test-runtime.pid"

        def current_runtime():
            fields = pid_path.read_text().split()
            pid, ticks = map(int, fields)
            info = read_process(pid)
            if info is None or info["state"] in {"Z", "X"} or info["starttime"] != ticks:
                return None
            executable = next((candidate for candidate in (
                self.venv / "bin/python3.real", self.venv / "bin/python3"
            ) if candidate.exists()), None)
            if executable is None:
                return None
            metadata = executable.stat()
            expected = {"pid": pid, "starttime": ticks,
                        "exe_id": (metadata.st_dev, metadata.st_ino)}
            if not identity_matches(info, expected):
                return None
            if not self.owns_runtime(info):
                return None
            if not any(identity_matches(item, expected) for item in self.runtime_identities):
                self.runtime_identities.append(info)
            actual_path = self.var / "kernel_port_actual"
            if not actual_path.exists():
                actual_path = self.var / "service_port"
            actual_port = int(actual_path.read_text().strip())
            with urllib.request.urlopen(
                    f"http://127.0.0.1:{actual_port}/api/version", timeout=1) as response:
                payload = json.loads(response.read())
            require(payload.get("version") == (self.venv / "installed").read_text().strip(),
                    f"test runtime health returned an unexpected version: {payload}")
            return info

        return wait_for(current_runtime, 15, "healthy test runtime process identity")

    def control_request(self, operation):
        path = self.var / "supervisor-control.sock"
        request = {"operation": operation} if isinstance(operation, str) else operation
        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as client:
            client.settimeout(2)
            client.connect(str(path))
            client.sendall(json.dumps(request).encode() + b"\n")
            response = bytearray()
            while not response.endswith(b"\n"):
                chunk = client.recv(4096)
                if not chunk:
                    break
                response.extend(chunk)
        require(response.endswith(b"\n"), f"UDS {operation} response was truncated")
        payload = json.loads(response)
        require(payload.get("status") == 200 and payload.get("success") is True,
                f"UDS {operation} failed: {payload}")
        return payload

    def control_status(self):
        return self.control_request("install-status")

    def runtime_health(self):
        return self.control_request("runtime-health")["runtime"]

    def wait_task(self, previous_seq=0):
        def terminal():
            status = self.control_status()
            if status["seq"] <= previous_seq:
                return None
            if status["phase"] in TERMINAL_PHASES and not status["upgrading"]:
                return status
            return None
        return wait_for(terminal, 45, "native install task terminal state")

    def track_owned_processes(self):
        runtime_exe_ids = set()
        for candidate in (self.venv / "bin/python3.real", self.venv / "bin/python3"):
            try:
                info = candidate.stat()
                runtime_exe_ids.add((info.st_dev, info.st_ino))
            except FileNotFoundError:
                pass
        try:
            pids = [int(path.name) for path in Path("/proc").iterdir() if path.name.isdigit()]
        except OSError:
            return
        for pid in pids:
            info = read_process(pid)
            if info is None or info["state"] in {"Z", "X"}:
                continue
            if (info["exe_id"] in self.manager_executable_ids()
                    and env_contains(info, "TRIM_PKGVAR", self.var)
                    and env_contains(info, "TRIM_APPDEST", self.app)):
                if not any(identity_matches(item, info) for item in self.manager_identities):
                    self.manager_identities.append(info)
            elif info["exe_id"] in runtime_exe_ids and self.owns_runtime(info):
                if not any(identity_matches(item, info) for item in self.runtime_identities):
                    self.runtime_identities.append(info)

    def manager_stop_command(self):
        if self.binary.is_file() and os.access(self.binary, os.X_OK):
            return ["bash", str(ROOT / "cmd/main"), "stop"]
        if self.installed_helper.is_file():
            return [str(self.installed_helper), "service", "stop"]
        return None

    def stop_manager(self):
        if not (self.var / "supervisor.pid").exists():
            return
        self.track_owned_processes()
        command = self.manager_stop_command()
        require(command is not None, "cannot stop manager without target or staged helper")
        code, output = self.command(command, timeout=35)
        require(code == 0, f"native manager stop failed (rc={code}): {output}")
        wait_for(lambda: not any(alive(identity) for identity in self.manager_identities), 8,
                 "owned supervisor exit")
        wait_for(lambda: not any(alive(identity) for identity in self.runtime_identities), 8,
                 "owned runtime exit")

    def close(self):
        if self.closed:
            return
        self.closed = True
        try:
            self.track_owned_processes()
            if (self.var / "supervisor.pid").exists():
                command = self.manager_stop_command()
                if command is None:
                    print("cleanup: no target or staged helper available for native stop")
                else:
                    result = subprocess.run(command, env=self.env, stdout=subprocess.PIPE,
                                            stderr=subprocess.STDOUT, text=True, timeout=35)
                    if result.returncode != 0:
                        print(f"cleanup: native stop rc={result.returncode}: {result.stdout}")
        except (OSError, subprocess.SubprocessError) as error:
            print(f"cleanup: native stop failed: {error}")
        self.track_owned_processes()
        for identity in (*self.runtime_identities, *self.manager_identities):
            if alive(identity):
                pidfd_signal(identity, signal.SIGTERM, self)
        deadline = time.monotonic() + 5
        while time.monotonic() < deadline and any(
                alive(identity) for identity in (*self.runtime_identities, *self.manager_identities)):
            time.sleep(0.025)
        for identity in (*self.runtime_identities, *self.manager_identities):
            if alive(identity):
                pidfd_signal(identity, signal.SIGKILL, self)
        for identity in (*self.runtime_identities, *self.manager_identities):
            require(not alive(identity), f"owned process survived cleanup: pid={identity['pid']}")

    def __enter__(self):
        return self

    def __exit__(self, exc_type, exc, traceback):
        self.close()


def validate_inputs():
    for label, path in (("release supervisor", SUPERVISOR_SOURCE),
                        ("release qwenpaw-test-runtime", RUNTIME_SOURCE)):
        require(path.is_file() and os.access(path, os.X_OK),
                f"missing executable {label}: {path}; no fallback binary is allowed")
    hashes = {"supervisor": sha256(SUPERVISOR_SOURCE), "runtime": sha256(RUNTIME_SOURCE)}
    print(f"release supervisor source: {SUPERVISOR_SOURCE}\nSHA256: {hashes['supervisor']}")
    print(f"release test runtime source: {RUNTIME_SOURCE}\nSHA256: {hashes['runtime']}")
    validate_shell_contracts()
    require(hasattr(os, "pidfd_open") and hasattr(signal, "pidfd_send_signal"),
            "safe process cleanup requires pidfd_open and pidfd_send_signal")
    return hashes


def validate_shell_contracts():
    upgrade_init = ROOT / "cmd/upgrade_init"
    upgrade_init_source = upgrade_init.read_text(encoding="utf-8")
    upgrade_init_active = [
        line.strip() for line in upgrade_init_source.splitlines()
        if line.strip() and not line.lstrip().startswith("#")
    ]
    require(upgrade_init_active[:3] == [
        'if [ -x "${0%/*}/qwenpaw-supervisor" ] && { [ -O "${0%/*}/qwenpaw-supervisor" ] || [ "$(stat -Lc %u "${0%/*}/qwenpaw-supervisor")" = 0 ]; }; then',
        'exec "${0%/*}/qwenpaw-supervisor" platform upgrade-init',
        "fi",
    ], "cmd/upgrade_init must prefer the staged sibling supervisor")
    for name, (path, action) in CALLBACKS.items():
        require(path.is_file() and os.access(path, os.X_OK),
                f"missing executable {name} callback: {path}")
        source = path.read_text(encoding="utf-8")
        executable = "\n".join(line.partition("#")[0] for line in source.splitlines())
        active = [line.strip() for line in executable.splitlines() if line.strip()]
        if action in {"upgrade", "uninstall"}:
            expected = [
                'if [ -x "${0%/*}/qwenpaw-supervisor" ] && { [ -O "${0%/*}/qwenpaw-supervisor" ] || [ "$(stat -Lc %u "${0%/*}/qwenpaw-supervisor")" = 0 ]; }; then',
                f'exec "${{0%/*}}/qwenpaw-supervisor" platform {action}',
                "fi",
                "exit 127",
            ]
            require(active == expected,
                    f"{path.relative_to(ROOT)} must use only the packaged cmd supervisor and fail closed")
            require("qwenpaw-supervisor-helper" not in executable,
                    f"{path.relative_to(ROOT)} still contains a persistent helper fallback")
        else:
            require(re.search(rf'exec\s+"\$candidate"\s+platform\s+{re.escape(action)}(?:\s|$)', executable),
                    f"{path.relative_to(ROOT)} is not a thin native platform {action} exec callback")
            require("qwenpaw-supervisor-helper" not in executable,
                    "install callback must not use a persistent helper fallback")
        require("lib.sh" not in executable and "supervisor_ctl.sh" not in executable,
                f"{path.relative_to(ROOT)} still sources retired Shell libraries")
        forbidden = re.compile(r"\b(?:curl|python3?|pip3?|rm|chown|chmod|kill|sed|awk|grep|find|mkdir|mv|sync|sleep)\b")
        require(not forbidden.search(executable),
                f"{path.relative_to(ROOT)} contains lifecycle business or external tooling")


def run_case(name, function, failures):
    global CASE_COUNT
    if CASE_FILTER and CASE_FILTER.casefold() not in name.casefold():
        return
    CASE_COUNT += 1
    try:
        function()
        print(f"[  OK ] {name}")
    except Exception as error:
        failures.append((name, error))
        print(f"[FAIL ] {name}: {error}")


def stage_callback_dispatch_stub(path, marker):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(
        f"#!/bin/sh\nprintf '%s\\n' '{marker}'\nprintf 'arg=%s\\n' \"$@\"\n",
        encoding="utf-8",
    )
    os.chmod(path, 0o755)


def case_legacy_var_helper_is_never_executed(parent, hashes, action):
    with Fixture(parent, f"legacy-var-helper-{action}", hashes) as fixture:
        stage_callback_dispatch_stub(fixture.legacy_var_helper, "unsafe-legacy-var-helper")
        stage_callback_dispatch_stub(fixture.installed_helper, "trusted-sibling")
        code, output = fixture.callback(action)
        require(code == 0, f"{action} trusted sibling stub failed: {output}")
        require("unsafe-legacy-var-helper" not in output,
                f"{action} executed the replaceable legacy var helper")
        require("trusted-sibling" in output,
                f"{action} did not retain the trusted sibling fallback: {output}")


def case_empty_shell(parent, hashes):
    inherited = {"TRIM_APP_STATUS": "UPGRADE", "TRIM_ENV_CANARY": "inherited",
                 "TRIM_TEMP_LOGFILE": str(parent / "foreign.log"),
                 "TRIM_DATA_ACCESSIBLE_PATHS": str(parent / "foreign-project"),
                 "wizard_project_dir": str(parent / "foreign-project"), "wizard_keep_data": "remove",
                 "QWENPAW_GATEWAY_SOCKET": str(parent / "foreign.sock")}
    with patch.dict(os.environ, inherited), Fixture(parent, "empty-shell", hashes) as fixture:
        require(all(fixture.env.get(key) != value for key, value in inherited.items()),
                "callback fixture inherited host settings")
        (fixture.var / 'service_port').unlink()
        (fixture.var / 'qwenpaw-log-level').unlink()
        fixture.var.chmod(0o777)
        fixture.env.pop("wizard_pypi_mirror")
        code, output = fixture.callback("install")
        require((fixture.var / "pip-mirror").read_text() == "https://mirrors.cloud.tencent.com/pypi/simple\n",
                "missing wizard mirror did not initialize Tencent Cloud")
        require(not any((parent / name).exists() for name in ("foreign.log", "foreign-project", "foreign.sock")),
                "install touched a path from the ambient environment")
        require(code == 0, f"install callback failed without a pin (rc={code}): {output}")
        manager = fixture.manager_identity()
        require(env_contains(manager, "TRIM_APPDEST", fixture.app),
                "install callback supervisor lost TRIM_APPDEST")
        require(not any(item.startswith(b"QWENPAW_GATEWAY_SOCKET=") for item in manager["environ"]),
                "install callback unexpectedly injected QWENPAW_GATEWAY_SOCKET")
        gateway = fixture.app / "app.sock"
        private = fixture.var / "supervisor-control.sock"
        require(gateway.is_socket(), "install callback did not create target/app.sock")
        require(private.is_socket(), "install callback did not create the private control UDS")
        require(gateway.stat().st_ino != private.stat().st_ino,
                "gateway and private control sockets must remain distinct")
        require(not fixture.venv.exists(), "empty shell created a venv")
        require(not fixture.pin.exists(), "empty shell created a version pin")
        require(not (fixture.control / "pip-started").exists(), "empty shell invoked pip")
        require(not (fixture.control / "init-count").exists(), "empty shell invoked init")


def case_install_wizard_project_dir(parent, hashes):
    with Fixture(parent, "install-wizard-project-dir", hashes) as fixture:
        fixture.create_runtime("2.4.0")
        fixture.pin.write_text("2.4.0\n")
        existing = fixture.share / "existing"
        selected = fixture.share / "projects"
        existing.mkdir()
        selected.mkdir()
        workspace = fixture.user_data / "workspaces/default"
        workspace.mkdir(parents=True)
        agent = workspace / "agent.json"
        agent.write_text(json.dumps({
            "id": "default",
            "name": "Default Agent",
            "workspace_dir": str(workspace),
            "project_dir": str(existing),
            "project_dirs": [{"path": str(existing), "label": "Existing"}],
            "custom": {"preserve": True},
        }))
        (fixture.user_data / "config.json").write_text(json.dumps({
            "agents": {
                "active_agent": "default",
                "profiles": {"default": {"workspace_dir": str(workspace)}},
            },
        }))

        code, output = fixture.callback("install", wizard_project_dir=str(selected))

        require(code == 0, f"install with a project directory failed: {output}")
        saved = json.loads(agent.read_text())
        require(saved["project_dirs"] == [
            {"path": str(existing), "label": "Existing"},
            {"path": str(selected)},
        ], f"install wizard directory was not merged into project_dirs: {saved}")
        require(saved["project_dir"] == str(existing) and saved["custom"] == {"preserve": True},
                "install wizard directory replaced the existing primary directory or Agent settings")
        require(not (fixture.var / "install-project-dir").exists(),
                "successfully applied install wizard directory remained pending")


def case_install_wizard_handoff(parent, hashes, retained):
    with Fixture(parent, f"wizard-handoff-{retained}", hashes) as fixture:
        selected = fixture.root / "向导复测"
        selected.mkdir()
        (fixture.control / "default-agent").touch()
        pending = fixture.var / "install-project-dir"
        agent = fixture.user_data / "workspaces/default/agent.json"
        if retained:
            fixture.create_runtime("2.4.0")
            fixture.pin.write_text("2.4.0\n")
            agent.parent.mkdir(parents=True)
            agent.write_text(json.dumps({"project_dirs": [], "custom": {"preserve": True}}))
        code, output = fixture.callback("install", TRIM_APP_STATUS="INSTALL", TRIM_API_TOKEN="fixture-install",
                                        wizard_project_dir=str(selected))
        require(code == 0, f"install handoff failed: {output}")
        require(fixture.command(["bash", str(ROOT / "cmd/main"), "status"])[0] == 3,
                "installation manager remained active before main start")
        require(pending.read_text().strip() == str(selected) and not list(selected.iterdir()),
                "install consumed the selection before the startup grant")
        if retained:
            require(not json.loads(agent.read_text())["project_dirs"], "install bound the folder too early")
        fixture.env.update(TRIM_APP_STATUS="START", TRIM_DATA_ACCESSIBLE_PATHS=str(selected))
        fixture.start_manager(expect_kernel=retained)
        if not retained:
            require(pending.exists() and not agent.exists(), "empty shell consumed the selection before deployment")
            fixture.control_request({"operation": "install", "version": "2.8.4", "mirror": "https://pypi.org/simple"})
            require(fixture.wait_task()["phase"] == "done", "first deployment failed after handoff")
            fixture.wait_kernel()
        saved = json.loads(agent.read_text())
        require(not pending.exists() and saved.get("project_dirs") == [{"path": str(selected)}]
                and saved.get("custom") == {"preserve": True}, "startup grant was not applied exactly once")
        manager = fixture.manager_identity()
        code, output = fixture.callback("install", TRIM_APP_STATUS="INSTALL", TRIM_API_TOKEN="fixture-install")
        require(code == 0 and fixture.manager_identity()["pid"] == manager["pid"],
                f"repeat callback stopped a manager it did not create: {output}")


def case_install_wizard_project_dir_first_deploy(parent, hashes):
    with Fixture(parent, "install-wizard-first-deploy", hashes) as fixture:
        selected = fixture.share / "selected"
        selected.mkdir()
        (fixture.control / "default-agent").touch()
        code, output = fixture.callback("install", wizard_project_dir=str(selected))
        require(code == 0, f"shell install with a project directory failed: {output}")
        require((fixture.var / "install-project-dir").is_file(),
                "shell install did not retain the selected directory for the first deployment")

        fixture.control_request({"operation": "install", "version": "2.8.4", "mirror": "https://pypi.org/simple"})
        task = fixture.wait_task()
        require(task["phase"] == "done" and not task["recovery_required"],
                f"first deployment with a selected directory failed: {task}")
        agent = fixture.user_data / "workspaces/default/agent.json"
        saved = json.loads(agent.read_text())
        require(saved["project_dir"] == str(selected)
                and saved["project_dirs"] == [{"path": str(selected)}]
                and saved["custom"] == {"preserve": True},
                f"first deployment did not apply the selected directory: {saved}")
        require(not (fixture.var / "install-project-dir").exists(),
                "first deployment left the applied directory pending")
        fixture.wait_kernel()


def case_install_wizard_during_upgrade(parent, hashes):
    with Fixture(parent, "wizard-upgrade", hashes) as fixture:
        original = fixture.share / "chosen"
        other = fixture.share / "unrelated"
        original.mkdir()
        other.mkdir()
        pending = fixture.var / "install-project-dir"
        pending.write_text(f"{original}\n")
        pending.chmod(0o600)
        code, output = fixture.callback("install", TRIM_APP_STATUS="UPGRADE", wizard_project_dir=str(other))
        require(code == 0, f"upgrade of empty shell failed: {output}")
        require(pending.read_text() == f"{original}\n" and not fixture.venv.exists(),
                "upgrade cleared or replaced the unconsumed install wizard selection")


def case_install_wizard_user_directory(parent, hashes, mode):
    with Fixture(parent, f"wizard-{mode}", hashes) as fixture:
        granted = fixture.root / "个人文件"
        granted.mkdir()
        selected = (fixture.root / "个人文件夹" if mode == "outside" else granted) / "工作区 A"
        selected.mkdir(parents=True)
        sentinel = selected / "untouched"
        sentinel.write_bytes(b"keep")
        if mode in ("readonly", "late-acl"):
            selected.chmod(0o550)
            require(not os.access(selected, os.W_OK), "fixture needs a filesystem enforcing read-only access")
        paths = os.pathsep.join((str(fixture.root / "another"), "", "relative", str(granted)))
        if mode == "absent":
            paths = ""
        pending = fixture.var / "install-project-dir"
        stale = fixture.share / "stale"
        stale.mkdir()
        pending.write_text(f"{stale}\n")
        (fixture.control / "default-agent").touch()
        code, output = fixture.callback("install", TRIM_DATA_ACCESSIBLE_PATHS=paths,
                                        wizard_project_dir=str(selected))
        require(code == 0 and "QwenPaw 安装完成" in output, f"optional directory blocked install: {output}")
        require(not fixture.venv.exists() and not (fixture.root / "platform.log").exists(),
                "shell install started deployment or reported an installation error")
        require(pending.read_text() == f"{selected}\n" and stat.S_IMODE(pending.stat().st_mode) == 0o600,
                "the selected folder must replace stale state without granting access")
        require(env_contains(fixture.manager_identity(), "TRIM_DATA_ACCESSIBLE_PATHS", paths),
                "the manager cannot recheck user grants")
        if mode in ("absent", "outside", "readonly", "late-acl"):
            log = (fixture.var / "qwenpaw-config.log").read_text()
            require("复查飞牛授权" in output and "复查飞牛授权" in log and str(selected) not in log + output,
                    "deferred selection requires a private notice")
        if mode == "revoked":
            selected.chmod(0o550)
            require(not os.access(selected, os.W_OK), "fixture failed to revoke write access")
        if mode == "late-acl":
            selected.chmod(0o750)
            require(os.access(selected, os.W_OK), "fixture failed to grant write access")
        try:
            fixture.control_request({"operation": "install", "version": "2.8.4", "mirror": "https://pypi.org/simple"})
            task = fixture.wait_task()
            require(task["phase"] == "done" and not task["recovery_required"],
                    f"directory selection prevented first deployment: {task}")
            kernel = fixture.wait_kernel()
            require(not any(item.startswith((b"TRIM_", b"wizard_")) for item in kernel["environ"]),
                    "platform environment reached the kernel")
            saved = json.loads((fixture.user_data / "workspaces/default/agent.json").read_text())
            if mode in ("granted", "late-acl"):
                require(saved.get("project_dir") == str(selected) and saved.get("project_dirs") == [{"path": str(selected)}],
                        f"user-authorized folder was not applied: {saved}")
            else:
                require(not saved.get("project_dir") and not saved.get("project_dirs"),
                        f"unavailable or stale directory was bound: {saved}")
            require(not pending.exists() and sentinel.read_bytes() == b"keep" and list(selected.iterdir()) == [sentinel],
                    "pending directory survived or user data was changed")
            if mode in ("readonly", "revoked"):
                require(stat.S_IMODE(selected.stat().st_mode) == 0o550, "permissions were widened")
        finally:
            if mode in ("readonly", "revoked"):
                selected.chmod(0o750)


def case_empty_shell_upgrade(parent, hashes):
    with Fixture(parent, "empty-shell-upgrade", hashes) as fixture:
        config = fixture.user_data / "config.json"
        auth = fixture.user_secret / "auth.json"
        config.write_text("preserve existing shared data\\n")
        auth.write_text("preserve existing auth\\n")
        fixture.stage_installed_helper()
        code, output = fixture.callback("upgrade")
        require(code == 0,
                f"empty-shell upgrade callback failed without a pin (rc={code}): {output}")
        require("外壳升级未检测到内核且缺少版本钉；仅升级外壳，不创建 venv 或运行 pip" in output,
                "empty-shell upgrade did not report the shell-only upgrade plan")
        require("首次安装未提供合法版本钉" not in output,
                "empty-shell upgrade used the first-install diagnostic")
        fixture.manager_identity()
        require(config.read_text() == "preserve existing shared data\\n",
                "empty-shell upgrade changed shared application data")
        require(auth.read_text() == "preserve existing auth\\n",
                "empty-shell upgrade changed authentication data")
        require(not fixture.venv.exists(), "empty-shell upgrade created a venv")
        require(not fixture.pin.exists(), "empty-shell upgrade created a version pin")
        require(not (fixture.control / "pip-started").exists(),
                "empty-shell upgrade invoked pip")
        require(not (fixture.control / "init-count").exists(),
                "empty-shell upgrade invoked init")
        if ONE_TIME_TENCENT_MIGRATION:
            require((fixture.var / "pip-mirror").read_text() == TENCENT_MIRROR + "\n",
                    "1.8.0 shell upgrade did not initialize Tencent Cloud")
        else:
            require(not (fixture.var / "pip-mirror").exists(),
                    "non-1.8.0 shell upgrade wrote a default mirror instead of leaving missing state unwritten")
        require(fixture.control_status()["seq"] == 0,
                "empty-shell upgrade submitted a kernel install task")


def case_lifecycle_lock_with_read_only_parent(parent, hashes):
    require(os.geteuid() != 0, "lifecycle lock permission case requires a non-root test user")
    with Fixture(parent, "lifecycle-lock-read-only-parent", hashes) as fixture:
        original_mode = fixture.root.stat().st_mode & 0o777
        fixture.entry_path("install")
        try:
            os.chmod(fixture.root, 0o555)
            require(os.access(fixture.var, os.W_OK), "application var directory is not writable")
            require(not os.access(fixture.root, os.W_OK),
                    "read-only fixture parent is unexpectedly writable")
            code, output = fixture.callback("install", output_parent=fixture.var)
            require(code == 0,
                    f"install callback failed with a writable var and read-only parent "
                    f"(rc={code}): {output}")
            require((fixture.var / ".qwenpaw-lifecycle.lock").is_file(),
                    "lifecycle lock was not created inside the application var directory")
            require(not (fixture.root / ".qwenpaw-lifecycle.lock").exists(),
                    "lifecycle lock was created in the read-only parent")
        finally:
            os.chmod(fixture.root, original_mode)


def case_removed_target_without_helper_is_127(parent, hashes):
    with Fixture(parent, "removed-target-without-helper", hashes) as fixture:
        fixture.binary.unlink()
        require(not fixture.installed_helper.exists(),
                "installed callback fixture unexpectedly contains a sibling helper")
        require(not fixture.helper.exists(), "baseline fixture unexpectedly contains a callback helper")
        for name in ("upgrade", "uninstall"):
            code, output = fixture.command([str(fixture.entry_path(name))])
            require(code == 127,
                    f"{name} callback did not fail with 127 when both packaged binaries were removed: "
                    f"rc={code}, output={output}")


def stage_candidate_upgrade_helper(fixture):
    old_target_marker = "OLD_TARGET_UPGRADE_INIT_MUST_NOT_RUN"
    fixture.binary.write_text(
        f"#!/bin/sh\nprintf '%s\\n' '{old_target_marker}'\nexit 0\n",
        encoding="utf-8",
    )
    os.chmod(fixture.binary, 0o755)
    (fixture.var / "pip-mirror").write_text("https://pypi.org/simple\n")
    candidate_cmd = fixture.candidate_cmd
    code, output = fixture.upgrade_init(directory=candidate_cmd)
    return code, output, old_target_marker


def case_upgrade_init_prefers_candidate_supervisor(parent, hashes):
    with Fixture(parent, "candidate-upgrade-init", hashes) as fixture:
        code, output, old_target_marker = stage_candidate_upgrade_helper(fixture)
        require(code == 0, f"candidate upgrade_init failed (rc={code}): {output}")
        require(old_target_marker not in output,
                f"upgrade_init executed the old target supervisor instead of the staged candidate: {output}")
        require("wizard_pypi_mirror=official" in output,
                f"candidate upgrade_init did not preserve mirror output: {output}")
        require(not fixture.helper.exists(), "candidate upgrade_init unexpectedly staged a helper")
        require(not fixture.legacy_var_helper.exists(),
                "candidate upgrade_init unexpectedly staged a legacy var helper")
        require(not list(fixture.helper.parent.glob(".qwenpaw-supervisor-helper.*.tmp")),
                "upgrade-init left a helper temporary file")


def case_legacy_upgrade_init_does_not_stage_callback_helper(parent, hashes):
    with Fixture(parent, "legacy-upgrade-init", hashes) as fixture:
        marker = "LEGACY_TARGET_UPGRADE_INIT"
        fixture.binary.write_text(
            f"#!/bin/sh\nprintf '%s\\n' '{marker}'\nexit 0\n",
            encoding="utf-8",
        )
        os.chmod(fixture.binary, 0o755)
        installed_cmd = fixture.root / "installed/cmd"
        code, output = fixture.upgrade_init(directory=None)
        require(code == 0 and marker in output,
                f"upgrade_init did not preserve the legacy target fallback (rc={code}): {output}")
        require(not fixture.helper.exists(),
                "legacy target upgrade_init unexpectedly staged a callback helper")


def prepare_cross_version_fixture(fixture):
    legacy_binary = fixture.root / "legacy-qwenpaw-supervisor"
    legacy_binary.write_text("#!/bin/sh\nexit 0\n", encoding="utf-8")
    os.chmod(legacy_binary, 0o755)
    legacy_upgrade_init = fixture.root / "legacy-upgrade-init"
    legacy_upgrade_init.write_text(
        f'#!/bin/sh\nexec "{legacy_binary}" platform upgrade-init\n', encoding="utf-8"
    )
    os.chmod(legacy_upgrade_init, 0o755)
    result = subprocess.run(
        [str(legacy_upgrade_init)], env=fixture.env, stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT, text=True, timeout=10,
    )
    require(result.returncode == 0, f"legacy upgrade_init simulation failed: {result.stdout}")
    require(not fixture.helper.exists(), "legacy upgrade_init unexpectedly produced a callback helper")
    shutil.copy2(legacy_binary, fixture.binary)
    os.chmod(fixture.binary, 0o644)
    return fixture.stage_installed_helper()


def case_cross_version_upgrade_uses_candidate_helper(parent, hashes):
    with Fixture(parent, "cross-version-upgrade", hashes) as fixture:
        candidate_helper = prepare_cross_version_fixture(fixture)
        require(not os.access(fixture.binary, os.X_OK), "target binary fixture is still executable")
        code, output = fixture.callback("upgrade")
        require(code == 1 and "升级后启动监督者失败" in output,
                f"outer helper did not enter Rust upgrade flow and fail closed on the unavailable target "
                f"(rc={code}): {output}")
        require("开始升级回调" in output,
                f"upgrade callback did not reach the Rust platform workflow: {output}")
        require(not fixture.helper.exists(), "cross-version upgrade relied on a newly staged callback helper")
        require(not (fixture.var / "supervisor.pid").exists(),
                f"unavailable target started a long-lived manager via {candidate_helper}")


def case_cross_version_uninstall_uses_candidate_helper(parent, hashes):
    with Fixture(parent, "cross-version-uninstall", hashes) as fixture:
        prepare_cross_version_fixture(fixture)
        fixture.venv.mkdir()
        (fixture.venv / "legacy-runtime-sentinel").write_text("remove this venv\n")
        code, output = fixture.callback("uninstall", wizard_keep_data="keep")
        require(code == 0 and "卸载清理完成" in output,
                f"outer helper did not enter the real Rust uninstall flow (rc={code}): {output}")
        require(not fixture.venv.exists(), "outer-helper keep uninstall did not remove the venv")
        require(not fixture.helper.exists(), "cross-version uninstall depended on a callback helper")
        require(fixture.user_data.is_dir(), "keep uninstall removed shared user data")
        require(fixture.sentinel.read_text() == "must survive uninstall remove\n",
                "cross-version uninstall changed the outer sentinel")


def case_installed_helper_starts_only_target_manager(parent, hashes):
    with Fixture(parent, "installed-helper-target-manager", hashes) as fixture:
        installed_helper = fixture.stage_installed_helper()
        code, output = fixture.command([str(installed_helper), "service", "start"])
        require(code == 0, f"installed helper could not start the target manager: {output}")
        manager = fixture.manager_identity()
        target_metadata = fixture.binary.stat()
        helper_metadata = installed_helper.stat()
        require(manager["exe_id"] == (target_metadata.st_dev, target_metadata.st_ino),
                f"long-lived manager did not use target/bin binary: {manager['exe']} vs {fixture.binary}")
        require(manager["exe_id"] != (helper_metadata.st_dev, helper_metadata.st_ino),
                "callback helper was started as a second long-lived manager")
        code, output = fixture.command([str(installed_helper), "service", "status"])
        require(code == 0, f"installed helper did not recognize the target manager identity: {output}")
        fixture.stop_manager()


def case_cmd_main_starts_installed_target_manager(parent, hashes):
    with Fixture(parent, "cmd-main-target-bin-manager", hashes) as fixture:
        require(fixture.binary.is_file(), "installed target/bin supervisor binary is missing")
        require(not (fixture.app / "app/bin/qwenpaw-supervisor").exists(),
                "fixture must not provide the FPK-internal app/bin path")
        installed_helper = fixture.stage_installed_helper()
        code, output = fixture.command(["bash", str(ROOT / "cmd/main"), "start"])
        require(code == 0, f"cmd/main could not start the target/bin manager (rc={code}): {output}")
        manager = fixture.manager_identity()
        target_metadata = fixture.binary.stat()
        require(manager["exe_id"] == (target_metadata.st_dev, target_metadata.st_ino),
                f"cmd/main did not start the installed target/bin manager: {manager['exe']}")
        code, output = fixture.command([str(installed_helper), "service", "status"])
        require(code == 0, f"installed helper did not recognize the target/bin manager: {output}")
        fixture.stop_manager()


def case_start_fails_closed_without_executable_target(parent, hashes):
    with Fixture(parent, "target-start-fail-closed", hashes) as fixture:
        installed_helper = fixture.stage_installed_helper()
        os.chmod(fixture.binary, 0o644)
        code, output = fixture.command([str(installed_helper), "service", "start"])
        require(code != 0, f"service start accepted a non-executable target binary: {output}")
        require(not (fixture.var / "supervisor.pid").exists(),
                "service start registered a manager without an executable target")
        require(not fixture.helper.exists(), "service start staged or launched a callback helper")


def case_start_fails_closed_without_target_binary(parent, hashes):
    with Fixture(parent, "target-missing-start-fail-closed", hashes) as fixture:
        installed_helper = fixture.stage_installed_helper()
        fixture.binary.unlink()
        code, output = fixture.command([str(installed_helper), "service", "start"])
        require(code != 0, f"service start accepted a missing target binary: {output}")
        require(not (fixture.var / "supervisor.pid").exists(),
                "service start registered a manager when target/bin was missing")
        require(not fixture.helper.exists(), "service start staged or launched a callback helper")
        code, output = fixture.command([str(installed_helper), "platform", "configure"])
        require(code != 0, f"platform configure accepted a missing target binary: {output}")
        platform_log = (fixture.root / "platform.log").read_text(errors="replace")
        require("target supervisor binary is unavailable" in platform_log,
                f"platform error hid the service start cause: {platform_log}")


def case_early_supervisor_exit_reports_new_log_output(parent, hashes):
    with Fixture(parent, "target-early-exit-diagnostics", hashes) as fixture:
        installed_helper = fixture.stage_installed_helper()
        fixture.binary.write_text("#!/bin/sh\nprintf 'panic: isolated-startup-marker\\n' >&2\nexit 101\n")
        os.chmod(fixture.binary, 0o755)
        (fixture.var / "supervisor.log").write_text("historical-log-must-not-be-reported\n")
        code, _ = fixture.command([str(installed_helper), "platform", "configure"])
        require(code != 0, "platform configure accepted an early supervisor exit")
        platform_log = (fixture.root / "platform.log").read_text(errors="replace")
        require("status exit status: 101" in platform_log,
                f"early exit status missing: {platform_log}")
        require("panic: isolated-startup-marker" in platform_log,
                f"early supervisor output missing: {platform_log}")
        require("historical-log-must-not-be-reported" not in platform_log,
                "early exit diagnostics included pre-existing log content")


def case_stop_running_target_without_execute_bit(parent, hashes):
    with Fixture(parent, "target-stop-without-execute-bit", hashes) as fixture:
        installed_helper = fixture.stage_installed_helper()
        fixture.start_manager()
        manager = fixture.manager_identity()
        os.chmod(fixture.binary, 0o644)
        code, output = fixture.command([str(installed_helper), "service", "stop"], timeout=35)
        require(code == 0, f"outer helper could not stop the verified running target (rc={code}): {output}")
        wait_for(lambda: not alive(manager), 8, "verified target manager exit")
        require(not (fixture.var / "supervisor.pid").exists(), "stop left the manager PID registered")


def case_autostart_budget(parent, hashes):
    with Fixture(parent, "rapid-start", hashes) as fixture:
        fixture.create_runtime("2.4.1")
        for _ in range(3):
            fixture.start_manager(expect_kernel=True)
            fixture.stop_manager()
        fixture.start_manager()
        require(not fixture.runtime_health()["running"], "fourth rapid autostart launched Python")
        require(fixture.control_status()["seq"] == 0, "autostart limit triggered installation")
        request = urllib.request.Request(
            f"http://127.0.0.1:{fixture.supervisor_port}/start", method="POST",
            headers={"X-Supervisor-Token": (fixture.var / "supervisor-token").read_text().strip()})
        with urllib.request.urlopen(request, timeout=5) as response:
            require(json.load(response)["success"], "manual start blocked by autostart limit")
        fixture.wait_kernel()


def case_repair_budget(parent, hashes):
    with Fixture(parent, "rapid-repair", hashes) as fixture:
        fixture.create_runtime("1.4.0", bad_import=True, fail_pip=True)
        fixture.pin.write_text("2.5.0\n")
        fixture.env["SUPERVISOR_AUTOSTART"] = "0"
        fixture.stage_installed_helper()
        attempts = fixture.control / "pip-attempts"
        for _ in range(2):
            code, output = fixture.callback("upgrade")
            require(code != 0 and fixture.control_status()["phase"] == "failed" and attempts.exists(),
                    f"failed repair did not reach pip: {output}")
            attempts.unlink()
        code, output = fixture.callback("upgrade")
        require(code != 0 and "自动修复" in output and fixture.control_status()["seq"] == 0,
                f"third repair was not blocked before admission: {output}")
        require(not attempts.exists() and not list(fixture.home.glob(".venv.*")),
                "repair budget created installer files")
        require(fixture.pin.read_text() == "2.5.0\n", "repair budget changed pin")


def case_runtime_log_pressure(parent, hashes):
    with Fixture(parent, "runtime-log-pressure", hashes) as fixture:
        fixture.create_runtime("2.4.1")
        fixture.start_manager(expect_kernel=True)
        runtime = fixture.runtime_identities[-1]
        log = fixture.var / "qwenpaw.log"
        inode = log.stat().st_ino

        def burst():
            trigger = fixture.venv / ".test-log-burst"
            trigger.touch()
            require(identity_matches(fixture.wait_kernel(), runtime), "log pressure replaced runtime")
            require(not trigger.exists(), "runtime missed the log burst")

        burst()
        wait_for(lambda: log.stat().st_size <= 10 * 1024**2, 4, "live kernel log reclamation")
        require(log.stat().st_ino == inode and b"end of log burst" in log.read_bytes(),
                "lost log tail or detached the live writer")
        manager = fixture.manager_identity()
        pidfd_signal(manager, signal.SIGKILL, fixture)
        wait_for(lambda: not alive(manager), 3, "interrupted manager exit")
        burst()
        require(log.stat().st_size >= 12 * 1024**2, "lost output after manager exit")
        fixture.start_manager(expect_kernel=True)
        wait_for(lambda: log.stat().st_size <= 10 * 1024**2, 4, "startup log reclamation")
        require(log.stat().st_ino == inode, "startup detached the old log writer")


def case_uncertain_live_probe(parent, hashes):
    with Fixture(parent, "uncertain-live-probe", hashes) as fixture:
        fixture.create_runtime("2.4.1", bad_import=True)
        fixture.pin.write_text("2.4.1\n")
        fixture.user_data.joinpath("config.json").write_text("{}\n")
        fixture.start_manager(expect_kernel=True)
        runtime = fixture.runtime_identities[-1]
        fixture.stage_installed_helper()
        trigger = fixture.venv / ".test-empty-version"
        trigger.touch()
        code, output = fixture.callback("install", TRIM_APP_STATUS="UPGRADE")
        require(code != 0 and "版本" in output, f"expected explicit probe failure, got {code}: {output}")
        require(alive(runtime) and fixture.control_status()["seq"] == 0,
                "unknown HTTP result caused automatic replacement")
        require(not (fixture.control / "pip-started").exists(), "uncertain probe invoked pip")
        trigger.unlink()
        require(identity_matches(fixture.wait_kernel(), runtime), "lost original kernel")


def case_interrupted_start(parent, hashes):
    with Fixture(parent, "interrupted-start", hashes) as fixture:
        fixture.create_runtime("2.4.1")
        fixture.pin.write_text("2.4.1\n")
        fixture.start_manager(expect_kernel=True)
        manager = fixture.manager_identity()
        runtime = fixture.runtime_identities[-1]
        pidfd_signal(manager, signal.SIGKILL, fixture)
        wait_for(lambda: not alive(manager), 3, "interrupted manager exit")
        pidfd_signal(runtime, signal.SIGKILL, fixture)
        wait_for(lambda: not alive(runtime), 3, "interrupted kernel exit")
        fixture.start_manager()
        require(not fixture.runtime_health()["running"],
                "unclean restart relaunched the kernel before operator recovery")
        require(fixture.control_status()["seq"] == 0, "recovery submitted an installation")

        def api(path, method="GET"):
            request = urllib.request.Request(
                f"http://127.0.0.1:{fixture.supervisor_port}/{path}", method=method,
                headers={"X-Supervisor-Token": (fixture.var / "supervisor-token").read_text().strip()})
            with urllib.request.urlopen(request, timeout=5) as response:
                return json.load(response)

        require(api("status").get("autostartPaused") is True, "missing manual recovery status")
        require(api("start", "POST")["success"], "manual recovery failed")
        fixture.wait_kernel()
        status = api("status")
        require(status["running"] and status["autostartPaused"] is False,
                "manual start did not clear pause")
        fixture.stop_manager()
        fixture.start_manager(expect_kernel=True)


def case_upgrade_launches(parent, hashes, *, current=False):
    with Fixture(parent, "upgrade-current" if current else "upgrade-launches", hashes) as fixture:
        version = "2.3.1.post1"
        fixture.create_runtime(version)
        fixture.pin.write_text(version + "\n")
        fixture.user_data.joinpath("config.json").write_text("{}\n")
        fixture.stage_installed_helper()
        stage_upgrade_python(fixture)
        fingerprint, _ = stage_upgrade_patch(fixture, version=version)
        marker = fingerprint if current else "0" * 64
        (fixture.venv / BASE_PATH_MARKER).write_text(marker + "\n")
        log = fixture.var / "qwenpaw-config.log"
        with log.open("wb") as stream:
            stream.write(b"old entry\n")
            stream.seek((12 if current else 10) * 1024**2 - len(b"recent entry\n"))
            stream.write(b"recent entry\n")
        inode = log.stat().st_ino
        for action in ("install", "upgrade"):
            overrides = {"TRIM_APP_STATUS": "UPGRADE", "TRIM_ENV_CANARY": "test", "wizard_canary": "test"}
            if action == "install":
                overrides.update(wizard_port="", wizard_log_level="legacy")
            code, output = fixture.callback(action, **overrides)
            require(code == 0, f"{action} failed: {output[-1000:]}")
            info = log.stat()
            require(info.st_ino == inode and info.st_size <= 132 * 1024,
                    f"{action} did not trim config log in place: {info.st_size} bytes")
            tail = log.read_bytes()
            latest = "QwenPaw 安装完成" if action == "install" else "QwenPaw 升级完成"
            require(b"old entry" not in tail and b"recent entry" in tail and latest.encode() in tail,
                    f"{action} lost the recent config log or kept stale output")
            if action == "install":
                require(not (fixture.var / "supervisor.pid").exists(),
                        "install callback launched a service before the upgrade")
        fixture.wait_kernel()
        require(fixture.pin.read_text().strip() == version and
                (fixture.venv / BASE_PATH_MARKER).read_text().strip() == fingerprint,
                "upgrade failed to commit the new payload at the original version")
        launches = (fixture.control / "app-launches").read_text().splitlines()
        expected = ["old"] if current else ["new"]
        require(launches == expected, f"expected kernel launches {expected}, got {launches}")
        if current:
            require(not (fixture.control / "pip-started").exists(), "current patch was reinstalled")
        manager = fixture.manager_identity()
        kernel = fixture.wait_kernel()
        service_keys = {b"TRIM_APPDEST", b"TRIM_PKGVAR", b"TRIM_PKGHOME", b"TRIM_PKGETC",
                        b"TRIM_DATA_SHARE_PATHS"}
        for role, info, expected_keys in (("manager", manager, service_keys), ("kernel", kernel, set())):
            keys = {entry.split(b"=", 1)[0] for entry in info["environ"]
                    if entry.startswith((b"TRIM_", b"wizard_"))}
            require(keys == expected_keys, f"unexpected {role} environment keys: {keys ^ expected_keys}")
        if not current:
            require((fixture.control / "child-env").read_text().strip() == "clean",
                    "upgrade leaked callback settings into a managed child shell")
        for action in ("start", "status"):
            code, output = fixture.command(["bash", str(ROOT / "cmd/main"), action])
            require(code == 0, f"main {action} failed after upgrade: {output}")
        code, output = fixture.callback("upgrade", TRIM_APP_STATUS="UPGRADE")
        require(code == 0 and alive(manager) and alive(kernel),
                f"duplicate upgrade restarted the healthy instance: {output}")
        require((fixture.control / "app-launches").read_text().splitlines() == expected,
                "duplicate upgrade launched another kernel")
        if not current:
            check_static_upgrade(fixture, version, kernel)


def check_static_upgrade(fixture, version, kernel):
    store = fixture.var / "official-console" / version
    [original] = store.glob("*/index.html")
    require(env_contains(kernel, "QWENPAW_CONSOLE_STATIC_DIR", original.parent), "missing initial Console")
    managed = [fixture.venv, fixture.venv / "bin/python3", fixture.pin, fixture.user_data / "config.json",
               fixture.venv / BASE_PATH_MARKER, fixture.venv / ".qwenpaw-components.json",
               fixture.control / "bootstrap-argv", fixture.control / "pip-started"]

    def evidence():
        return [(p.stat().st_ino, p.stat().st_mtime_ns, sha256(p) if p.is_file() else None) for p in managed]

    for flag in ["fail-bootstrap", "fail-pip"]:
        (fixture.control / flag).touch()
    before = evidence()
    patch = fixture.app / f"www/patches/qwenpaw-{version}-base-path"
    manifest_path = patch / "manifest.json"
    manifest = json.loads(manifest_path.read_bytes())
    page = patch / "payload/console/index.html"
    for corrupt in (False, True):
        contents = b"<!doctype html>new release" + bytes([48 + int(corrupt)])
        manifest["files"][0]["sha256"] = hashlib.sha256(contents).hexdigest()
        manifest_path.write_text(json.dumps(manifest))
        page.write_bytes(b"broken" if corrupt else contents)
        code, output = fixture.callback("upgrade", TRIM_APP_STATUS="UPGRADE")
        require(code == 0, f"static upgrade failed: {output[-1000:]}")
        fixture.manager_identity()
        kernel = fixture.wait_kernel()
        if not corrupt:
            [updated] = [p for p in store.glob("*/index.html") if p != original]
            require(updated.read_bytes() == contents, "new official page was not published")
        require(env_contains(kernel, "QWENPAW_CONSOLE_STATIC_DIR", updated.parent), "wrong Console after upgrade")
        require(before == evidence(), "static upgrade changed environment, pin, user data or pip/uv calls")
        require(not any((fixture.control / p).exists() for p in ("bootstrap-attempts", "pip-attempts")),
                "static upgrade attempted to install dependencies")
    receipt = managed[5]
    receipt.unlink()
    managed.remove(receipt)
    before = evidence()
    page.write_bytes(contents)
    code, output = fixture.callback("upgrade", TRIM_APP_STATUS="UPGRADE")
    require(code == 0 and evidence() == before and not receipt.exists(),
            f"marker-only migration replaced the environment: {output[-1000:]}")
    fixture.manager_identity()
    kernel = fixture.wait_kernel()
    [latest] = [p for p in store.glob("*/index.html") if p not in (original, updated)]
    require(latest.read_bytes() == contents and env_contains(kernel, "QWENPAW_CONSOLE_STATIC_DIR", latest.parent),
            "verified marker-only environment did not receive the new Console")
    print("STATIC_UPGRADE_PASS: version, venv, pin, user data preserved; pip=0 uv=0; bad source and legacy marker")


def case_legacy_platform_upgrade_handoff(parent, hashes):
    with legacy_upgrade_fixture(parent, "legacy-handoff", hashes) as fixture:
        sample = LEGACY_UPGRADE_SAMPLES[0]
        seed_legacy_runtime(fixture, sample)
        fixture.env["SUPERVISOR_AUTOSTART"] = "1"
        fixture.user_data.joinpath("config.json").write_text("{}\n")
        fixture.start_manager(expect_kernel=True)
        fixture.stop_manager()
        launches = fixture.control / "app-launches"
        for action, expected in (("install", 1), ("upgrade", 2)):
            code, output = fixture.callback(action, TRIM_APP_STATUS="UPGRADE", TRIM_API_TOKEN="fixture-upgrade")
            require(code == 0, f"legacy {action} callback failed: {output[-1000:]}")
            require(launches.read_text().splitlines() == ["old"] * expected,
                    f"legacy {action} callback: expected {expected} launches, got {launches.read_text()!r}")
        fixture.start_manager(expect_kernel=True)
        require(launches.read_text().splitlines() == ["old"] * 3, "main start did not launch the retained kernel")
        require(fixture.pin.read_bytes() == sample[2] and not (fixture.control / "pip-started").exists(),
                "legacy platform handoff changed the original pin or ran the installer")


def case_platform_upgrade_handoff(parent, hashes):
    with Fixture(parent, "upgrade-handoff", hashes) as fixture:
        version = "2.3.1.post1"
        fixture.create_runtime(version)
        fixture.pin.write_text(version + "\n")
        fixture.user_data.joinpath("config.json").write_text("{}\n")
        fixture.stage_installed_helper()
        stage_upgrade_python(fixture)
        fingerprint, _ = stage_upgrade_patch(fixture, version=version)
        (fixture.venv / BASE_PATH_MARKER).write_text(fingerprint + "\n")
        mirror = fixture.var / 'pip-mirror'
        mirror.write_text('https://mirrors.aliyun.com/pypi/simple/\n')
        for action in ("install", "upgrade"):
            code, output = fixture.callback(action, TRIM_APP_STATUS="UPGRADE", TRIM_API_TOKEN="fixture-upgrade")
            require(code == 0, f"{action} failed during platform upgrade: {output}")
            require(fixture.command(["bash", str(ROOT / "cmd/main"), "status"])[0] == 3,
                    f"{action} left an upgrade manager running")
        launches = fixture.control / "app-launches"
        require(launches.read_text().splitlines() == ["old"], "upgrade skipped the pre-handoff kernel check")
        fixture.env["TRIM_APP_STATUS"] = "START"
        fixture.start_manager(expect_kernel=True)
        require(fixture.pin.read_text().strip() == version and not (fixture.control / "pip-started").exists(),
                "handoff changed the version or reinstalled a healthy runtime")
        expected_handoff_mirror = TENCENT_MIRROR if ONE_TIME_TENCENT_MIGRATION else 'https://mirrors.aliyun.com/pypi/simple/'
        require(mirror.read_text() == expected_handoff_mirror + '\n', 'upgrade did not apply expected mirror for this shell version')
        selected = 'https://pypi.org/simple'
        fixture.control_request({'operation': 'mirror-set', 'value': selected})
        require(mirror.read_text() == selected + '\n', 'mirror choice was locked after upgrade')
        manager = fixture.manager_identity()
        code, output = fixture.callback("upgrade", TRIM_APP_STATUS="UPGRADE", TRIM_API_TOKEN="fixture-upgrade")
        require(mirror.read_text() == selected + '\n', 'duplicate callback overwrote the new selection')
        require(code == 0 and alive(manager) and launches.read_text().splitlines() == ["old", "old"],
                f"duplicate platform upgrade restarted a healthy service: {output}")


def case_healthy_upgrade(parent, hashes):
    with Fixture(parent, "healthy-upgrade", hashes) as fixture:
        fixture.create_runtime("2.4.1")
        fixture.pin.write_text("2.4.1\n")
        fixture.user_data.joinpath("config.json").write_text("existing config\n")
        fixture.stage_installed_helper()
        python = fixture.venv / "bin/python3"
        # Check a real child of the launched app, independent of the test runner's PATH.
        python.write_text(python.read_text().replace("#!/bin/bash\n", """#!/bin/bash
if [[ "$1 $2 $3" == "-m qwenpaw app" ]]; then
    /bin/sh -ec 'command -v python3; printf "%s\n" "${VIRTUAL_ENV-unset}" "${PYTHONHOME-unset}" "${PYTHONPATH-unset}"' > "$QWENPAW_TEST_CONTROL/tool-paths"
fi
"""))
        original_inode = python.stat().st_ino
        code, output = fixture.command(["bash", str(ROOT / "cmd/main"), "start"])
        require(code == 0, f"healthy supervisor failed to start: {output}")
        fixture.manager_identity()
        fixture.wait_kernel()
        prior = fixture.control_status()
        code, output = fixture.callback("upgrade")
        require(code == 0, f"healthy upgrade callback failed (rc={code}): {output}")
        after = fixture.control_status()
        require((fixture.venv / "installed").read_text() == "2.4.1\n",
                "healthy upgrade changed the QwenPaw version")
        require(fixture.pin.read_text() == "2.4.1\n", "healthy upgrade changed the version pin")
        require((fixture.venv / "bin/python3").stat().st_ino == original_inode,
                "healthy upgrade replaced the active runtime")
        paths = (fixture.control / "tool-paths").read_text().splitlines()
        require(paths == [str(python), "unset", "unset", "unset"],
                f"app child uses wrong Python environment: {paths}")
        require(after["seq"] == prior["seq"], "healthy upgrade started an install task")
        require(not (fixture.control / "pip-started").exists(), "healthy upgrade invoked pip")
        require(not (fixture.control / "init-count").exists(), "healthy upgrade invoked init")


def case_upgrade_readiness(parent, hashes, mode):
    with Fixture(parent, f"ready-{mode}", hashes) as fixture:
        fixture.create_runtime("2.4.1")
        fixture.pin.write_text("2.4.1\n")
        fixture.user_data.joinpath("config.json").write_text("{}\n")
        fixture.stage_installed_helper()
        python = fixture.venv / "bin/python3"
        extra = {
            "exit": 'if [[ "$1 $2 $3" == "-m qwenpaw app" ]]; then touch "$QWENPAW_TEST_CONTROL/exited"; exit 9; fi',
            "light": 'if [[ "$1" == -c && "$2" == *"import qwenpaw"* ]]; then touch "$QWENPAW_TEST_CONTROL/imported"; fi',
            "signal": 'if [[ "$1" == -c ]]; then touch "$QWENPAW_TEST_CONTROL/interrupted"; exit 137; fi',
        }[mode]
        python.write_text(python.read_text().replace("#!/bin/bash\n", f"#!/bin/bash\n{extra}\n"))
        if mode == "signal":
            fixture.env["SUPERVISOR_AUTOSTART"] = "0"
        code, output = fixture.callback("upgrade")
        if mode == "exit":
            require((fixture.control / "exited").exists() and code != 0,
                    f"upgrade accepted an exited kernel: {output}")
        elif mode == "light":
            require(code == 0, f"upgrade failed: {output}")
            require((fixture.venv / ".qwenpaw-test-runtime-health").is_file(),
                    "upgrade returned without requesting the live version")
            fixture.wait_kernel()
            require(not (fixture.control / "imported").exists(), "upgrade imported the running package")
        else:
            require((fixture.control / "interrupted").exists() and code != 0,
                    f"interrupted probe did not fail closed: {output}")
        require(fixture.control_status()["seq"] == 0 and not (fixture.control / "pip-started").exists(),
                "probe or readiness failure triggered reinstall")


def case_large_cache(parent, hashes):
    with Fixture(parent, "large-cache", hashes) as fixture:
        fixture.create_runtime("2.4.1", bad_import=True)
        fixture.pin.write_text("2.4.1\n")
        fixture.env["SUPERVISOR_AUTOSTART"] = "0"
        fixture.stage_installed_helper()
        cache = fixture.var / "uv-cache-v2"
        cache.mkdir()
        with (cache / "sparse").open("wb") as stream:
            stream.truncate(17 * 1024 ** 3)
        code, output = fixture.callback("upgrade")
        require(code != 0 and "缓存" in output and fixture.control_status()["seq"] == 0,
                f"oversize cache did not stop admission: {output}")
        require((cache / "sparse").stat().st_size == 17 * 1024 ** 3
                and not (fixture.control / "pip-started").exists(), "cache was deleted or pip started")


def case_upgrade_init_stale_pid(parent, hashes):
    with Fixture(parent, "upgrade-stale", hashes) as fixture:
        fixture.create_runtime("2.4.1")
        fixture.start_manager(expect_kernel=True)
        manager = fixture.manager_identity()
        code, output = fixture.upgrade_init(directory=fixture.candidate_cmd)
        require(code == 0 and alive(manager) and identity_matches(fixture.manager_identity(), manager),
                f"upgrade wizard disturbed a live manager: {output}")
        fixture.stop_manager()
        pid = fixture.var / "supervisor.pid"
        ticks = fixture.var / "supervisor.pid.starttime"
        pid.write_text(f"{os.getpid()}\n")
        ticks.write_text(f"{read_process(os.getpid())['starttime'] - 1}\n")
        code, output = fixture.upgrade_init(directory=fixture.candidate_cmd)
        require(code == 0 and not pid.exists() and not ticks.exists(),
                f"stale registration would block the legacy stop callback: {output}")


def case_reused_manager_pid(parent, hashes):
    with Fixture(parent, "pid-reused", hashes) as fixture:
        fixture.create_runtime("2.4.1")
        pid = os.getpid()
        ticks = read_process(pid)["starttime"]
        (fixture.var / "supervisor.pid").write_text(f"{pid}\n")
        import fcntl
        recorded = fixture.var / "supervisor.pid.starttime"
        recorded.write_text(f"{ticks}\n")
        with (fixture.var / "supervisor.lock").open("a") as lock:
            code, _ = fixture.command([str(fixture.binary), "service", "start"])
            require(code != 0 and recorded.read_text() == f"{ticks}\n", "executable mismatch was ignored")
            recorded.write_text(f"{ticks - 1}\n")
            fcntl.flock(lock, fcntl.LOCK_EX)
            code, _ = fixture.command([str(fixture.binary), "service", "start"])
            require(code != 0 and recorded.read_text() == f"{ticks - 1}\n", "active instance lock was ignored")
        fixture.start_manager(expect_kernel=True)
        require(fixture.manager_identity()["pid"] != pid and read_process(pid)["starttime"] == ticks,
                "unrelated PID was used as the manager")


def case_uncertain_probe_blocks_repair(parent, hashes):
    with Fixture(parent, "probe-failure-pin-repair", hashes) as fixture:
        fixture.create_runtime("2.4.1")
        fixture.venv.joinpath("bin/python3").write_text("#!/bin/sh\nexit 1\n")
        fixture.venv.joinpath("bin/python3").chmod(0o755)
        fixture.pin.write_text("2.4.1\n")
        fixture.user_data.joinpath("config.json").write_text("existing config\n")
        fixture.env["SUPERVISOR_AUTOSTART"] = "0"
        fixture.stage_installed_helper()
        fixture.start_manager(expect_kernel=False)
        runtime = fixture.runtime_health()
        require(runtime["installed"] is True and runtime["version"] == ""
                and runtime["metadata_repairable"] is False,
                f"probe failure precondition not met: {runtime}")
        prior = fixture.control_status()

        code, output = fixture.callback("install", TRIM_APP_STATUS="UPGRADE")
        require(code != 0 and "版本" in output, f"uncertain probe was accepted: {output}")
        require(fixture.control_status()["seq"] == prior["seq"] and not (fixture.control / "pip-started").exists(),
                "unclassified interpreter failure invoked the installer")
        require(fixture.user_data.joinpath("config.json").read_text() == "existing config\n"
                and fixture.pin.read_text() == "2.4.1\n", "probe failure changed user configuration or pin")


def case_upgrade_preserves_runtime(parent, hashes):
    with Fixture(parent, "upgrade-preserves-runtime", hashes) as fixture:
        fixture.create_runtime("2.4.1")
        fixture.pin.write_text("2.4.1\n")
        fixture.user_data.joinpath("config.json").write_text("existing config\n")
        fixture.stage_installed_helper()
        fixture.start_manager(expect_kernel=True)
        original_inode = (fixture.venv / "bin/python3").stat().st_ino
        prior = fixture.control_status()

        code, output = fixture.callback("uninstall", TRIM_APP_STATUS="UPGRADE")
        require(code == 0, f"upgrade keep cleanup failed: {output}")
        require((fixture.venv / "bin/python3").stat().st_ino == original_inode,
                "upgrade keep cleanup removed or replaced the runtime")

        code, output = fixture.callback("install", TRIM_APP_STATUS="UPGRADE")
        require(code == 0, f"install during upgrade failed: {output}")
        require(fixture.control_status()["seq"] == prior["seq"],
                "upgrade submitted an install task")
        require(not (fixture.control / "pip-started").exists(),
                "upgrade invoked the installer")
        require((fixture.venv / "bin/python3").stat().st_ino == original_inode,
                "upgrade replaced the runtime")
        fixture.wait_kernel()


def case_running_bad_import_matching_pin_is_kept(parent, hashes):
    with Fixture(parent, "running-bad-import-matching-pin", hashes) as fixture:
        fixture.create_runtime("2.4.1", bad_import=True)
        fixture.pin.write_text("2.4.1\n")
        fixture.user_data.joinpath("config.json").write_text("existing config\n")
        fixture.start_manager(expect_kernel=True)
        runtime = fixture.runtime_health()
        require(runtime["installed"] is True and runtime["version"] == ""
                and runtime["metadata_repairable"] is True
                and runtime["running"] is True and runtime["reachable"] is True
                and runtime["port"] == fixture.service_port,
                f"running bad-import precondition not met: {runtime}")
        original_process = fixture.runtime_identities[-1]
        original_inode = (fixture.venv / "bin/python3").stat().st_ino
        records = fixture.venv / ".qwenpaw-test-runtime-health"
        prior_records = records.read_text()
        prior = fixture.control_status()
        pip_log = fixture.var / "qwenpaw-upgrade.log.pip"
        require(not pip_log.exists(), "matching-pin fixture already has a pip log")

        code, output = fixture.callback("install")

        require(code == 0, f"install callback failed for running matching pin (rc={code}): {output}")
        require(fixture.control_status()["seq"] == prior["seq"],
                "matching pin unexpectedly submitted a runtime install task")
        require(alive(original_process), "matching pin stopped the running kernel")
        require((fixture.venv / "bin/python3").stat().st_ino == original_inode,
                "matching pin replaced the active runtime")
        require(fixture.pin.read_text() == "2.4.1\n", "matching pin was changed")
        new_records = records.read_text()
        expected_probe = f"pid={original_process['pid']} version=2.4.1\n"
        require(new_records.startswith(prior_records)
                and expected_probe in new_records[len(prior_records):],
                "matching pin did not probe the original runtime over HTTP")
        require(not (fixture.control / "pip-started").exists(), "matching pin invoked pip")
        require(not pip_log.exists(), "matching pin created a pip log")
        require(not list(fixture.home.glob(".venv.staging.*")), "matching pin left staging")
        require(not (fixture.control / "init-count").exists(), "matching pin reran init")
        fixture.wait_kernel()
        require(identity_matches(fixture.runtime_identities[-1], original_process),
                "matching pin changed the runtime process identity")


def case_running_bad_import_wrong_version_repairs(parent, hashes):
    with Fixture(parent, "running-bad-import-wrong-version", hashes) as fixture:
        fixture.create_runtime("2.4.0", bad_import=True)
        fixture.pin.write_text("2.4.1\n")
        fixture.user_data.joinpath("config.json").write_text("existing config\n")
        fixture.start_manager(expect_kernel=True)
        runtime = fixture.runtime_health()
        require(runtime["installed"] is True and runtime["version"] == ""
                and runtime["metadata_repairable"] is True
                and runtime["running"] is True and runtime["reachable"] is True,
                f"running bad-import precondition not met: {runtime}")
        original_process = fixture.runtime_identities[-1]
        original_inode = (fixture.venv / "bin/python3").stat().st_ino
        prior = fixture.control_status()
        records = fixture.venv / ".qwenpaw-test-runtime-health"
        with records.open() as probe_records:
            prior_records = probe_records.read()
            code, output = fixture.callback("install")
            probe_records.seek(0)
            new_records = probe_records.read()

        expected_probe = f"pid={original_process['pid']} version=2.4.0\n"
        require(new_records.startswith(prior_records)
                and expected_probe in new_records[len(prior_records):],
                "wrong-version callback did not probe the original runtime over HTTP")
        require(code == 0, f"wrong-version repair callback failed (rc={code}): {output}")
        task = fixture.wait_task(prior["seq"])
        require(task["phase"] == "done", f"wrong-version repair failed: {task}")
        require(not alive(original_process), "wrong-version runtime was kept running")
        require((fixture.venv / "bin/python3").stat().st_ino != original_inode,
                "wrong-version runtime was not replaced")
        require((fixture.venv / "installed").read_text() == "2.4.1\n",
                "wrong-version repair did not install the exact pin")
        require(fixture.pin.read_text() == "2.4.1\n", "wrong-version repair changed the pin")
        require((fixture.control / "pip-started").exists(), "wrong-version repair did not run pip")
        fixture.wait_kernel()


def case_exact_repair(parent, hashes):
    with Fixture(parent, "exact-repair", hashes) as fixture:
        fixture.create_runtime("1.7.0", bad_import=True)
        fixture.pin.write_text("2.8.4\n")
        fixture.env["SUPERVISOR_AUTOSTART"] = "0"
        fixture.stage_installed_helper()
        before_inode = (fixture.venv / "bin/python3").stat().st_ino
        fixture.start_manager(expect_kernel=False)
        runtime = fixture.runtime_health()
        require(runtime["installed"] is True and runtime["version"] == ""
                and runtime["metadata_repairable"] is True and runtime["running"] is False,
                f"stopped bad-import precondition not met: {runtime}")
        prior = fixture.control_status()
        code, output = fixture.callback("upgrade")
        require(code == 0, f"pinned repair callback failed (rc={code}): {output}")
        task = fixture.wait_task(prior["seq"])
        require(task["phase"] == "done", f"pinned repair task did not succeed: {task}")
        require((fixture.venv / "installed").read_text() == "2.8.4\n",
                "repair did not install the exact pin")
        require(fixture.pin.read_text() == "2.8.4\n", "repair changed the exact version pin")
        require((fixture.venv / "bin/python3").stat().st_ino != before_inode,
                "repair did not activate a fresh staged venv")
        require(not list(fixture.home.glob(".venv.staging.*")), "repair left a staging directory")
        require(not list(fixture.home.glob(".venv.rollback.*")), "repair left a rollback directory")
        require((fixture.control / "pip-started").exists(), "repair task did not invoke pip")
        require((fixture.control / "init-count").read_text().strip() == "1",
                "fresh runtime did not initialize exactly once")
        fixture.start_after_stopped_upgrade()


def case_missing_pin(parent, hashes):
    with Fixture(parent, "missing-pin", hashes) as fixture:
        fixture.create_runtime("1.7.0", bad_import=True)
        fixture.stage_installed_helper()
        fixture.start_manager(expect_kernel=False)
        before = (fixture.venv / "installed").read_bytes()
        code, output = fixture.callback("upgrade")
        require(code != 0, "upgrade without a pin unexpectedly succeeded")
        require(not (fixture.control / "pip-started").exists(),
                f"missing-pin upgrade invoked pip: {output}")
        require((fixture.venv / "installed").read_bytes() == before,
                "missing-pin upgrade modified the active runtime")
        require(not fixture.pin.exists(), "missing-pin upgrade synthesized a pin")
        require(fixture.control_status()["seq"] == 0, "missing-pin upgrade submitted a task")


def case_existing_data_skips_init(parent, hashes, marker):
    with Fixture(parent, f"existing-{marker}", hashes) as fixture:
        if marker == "config":
            fixture.user_data.joinpath("config.json").write_text("existing config\n")
        else:
            fixture.user_data.joinpath("workspaces").mkdir()
        fixture.pin.write_text("2.6.0\n")
        fixture.stage_installed_helper()
        fixture.start_manager(expect_kernel=False)
        prior = fixture.control_status()
        code, output = fixture.callback("upgrade")
        require(code == 0, f"upgrade with existing {marker} failed (rc={code}): {output}")
        task = fixture.wait_task(prior["seq"])
        require(task["phase"] == "done", f"upgrade task failed for existing {marker}: {task}")
        require(not (fixture.control / "init-count").exists(),
                f"existing {marker} unexpectedly ran init")
        require(fixture.venv.joinpath("installed").read_text() == "2.6.0\n",
                "existing-data recovery did not honor the exact pin")


def free_non_ephemeral_port(excluded=()):
    low, high = map(int, Path("/proc/sys/net/ipv4/ip_local_port_range").read_text().split())
    for candidate in range(18000, min(low - 1, 32000)):
        if candidate in excluded or candidate == 18091:
            continue
        try:
            with socket.socket() as probe:
                probe.bind(("127.0.0.1", candidate))
            return candidate
        except OSError:
            continue
    raise AssertionError("no free non-ephemeral loopback port available")


def case_supervisor_port_conflict_uses_actual_dynamic_port(parent, hashes):
    with Fixture(parent, "supervisor-port-conflict", hashes) as fixture:
        fixture.env.pop("SUPERVISOR_PORT", None)
        stale_port = free_non_ephemeral_port((fixture.supervisor_port,))
        (fixture.var / "supervisor-port").write_text(f"{stale_port}\n")
        with contextlib.ExitStack() as stack:
            probe = socket.socket()
            try:
                probe.bind(("127.0.0.1", 18091))
            except OSError:
                probe.close()
            else:
                probe.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
                probe.listen()
                stack.enter_context(probe)
            fixture.start_manager()
            actual = int((fixture.var / "supervisor-port").read_text().strip())
            require(actual not in (18091, stale_port),
                    f"supervisor bound 18091 or stale recorded port {stale_port}: {actual}")
            token = (fixture.var / "supervisor-token").read_text().strip()
            request = urllib.request.Request(
                f"http://127.0.0.1:{actual}/status",
                headers={"X-Supervisor-Token": token})
            with urllib.request.urlopen(request, timeout=3) as response:
                require(json.load(response).get("success") is True,
                        "dynamic management port did not serve authenticated status")
            code, doctor_out = fixture.command([str(fixture.binary), "doctor", "--json"])
            require(code == 0, f"doctor failed on dynamic management port: {doctor_out}")
            doctor = json.loads(doctor_out)
            require(doctor["manager"].get("port") == actual and doctor["manager"]["state"] == "ready",
                    f"doctor did not report the actual management port {actual}: {doctor}")
            fixture.stop_manager()
            mode = stat.S_IMODE((fixture.var / "supervisor-port").stat().st_mode)
            require(mode == 0o600, f"management port file mode is {oct(mode)}, expected 0o600")


def case_explicit_supervisor_port_is_strictly_bound(parent, hashes):
    with Fixture(parent, "supervisor-explicit-port", hashes) as fixture:
        stale_port = free_port((fixture.supervisor_port,))
        (fixture.var / "supervisor-port").write_text(f"{stale_port}\n")
        fixture.start_manager()
        actual = int((fixture.var / "supervisor-port").read_text().strip())
        require(actual == fixture.supervisor_port,
                f"explicit SUPERVISOR_PORT {fixture.supervisor_port} was not bound: {actual}")
        fixture.stop_manager()

        occupied_port = free_port()
        with socket.socket() as occupied:
            occupied.bind(("127.0.0.1", occupied_port))
            occupied.listen()
            env = dict(fixture.env, SUPERVISOR_PORT=str(occupied_port))
            try:
                result = subprocess.run(
                    [str(fixture.binary), "serve"], env=env,
                    stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, timeout=15)
            except subprocess.TimeoutExpired:
                raise AssertionError("explicit occupied SUPERVISOR_PORT unexpectedly kept running")
            require(result.returncode != 0 and f"bind 127.0.0.1:{occupied_port}" in result.stdout,
                    f"explicit occupied SUPERVISOR_PORT did not fail on strict bind: rc={result.returncode} {result.stdout}")


def case_trim_service_port_18091_is_ignored_for_kernel(parent, hashes):
    with Fixture(parent, "trim-service-port-pollution", hashes) as fixture:
        fixture.create_runtime("2.3.1")
        fixture.pin.write_text("2.3.1\n")
        (fixture.var / "service_port").unlink()
        fixture.env["TRIM_SERVICE_PORT"] = "18091"
        fixture.env["wizard_port"] = "0"
        fixture.start_manager(expect_kernel=True)
        actual = int((fixture.var / "kernel_port_actual").read_text().strip())
        require(actual >= 1024 and actual != 18091,
                f"TRIM_SERVICE_PORT=18091 polluted kernel actual port: {actual}")
        require(fixture.runtime_health()["port"] == actual,
                "kernel health did not report the actual non-18091 port")
        pref_path = fixture.var / "service_port"
        require(not pref_path.exists() or pref_path.read_text().strip() == "0",
                "TRIM_SERVICE_PORT=18091 persisted a kernel preference")


def case_legacy_18091_preference_self_heals_and_config_init_clean(parent, hashes):
    with Fixture(parent, "legacy-18091-self-heal", hashes) as fixture:
        fixture.create_runtime("2.3.1")
        fixture.pin.write_text("2.3.1\n")
        (fixture.var / "service_port").write_text("18091\n")
        (fixture.var / "service_port_mode").unlink(missing_ok=True)
        fixture.env["TRIM_SERVICE_PORT"] = "18091"
        fixture.env["wizard_port"] = "18091"
        fixture.start_manager(expect_kernel=True)
        actual = int((fixture.var / "kernel_port_actual").read_text().strip())
        require(actual >= 1024 and actual != 18091,
                f"legacy 18091 preference did not auto-migrate to dynamic kernel port: {actual}")
        require((fixture.var / "service_port").read_text().strip() == "0",
                "legacy 18091 preference file was not migrated to 0")
        require((fixture.var / "service_port_mode").read_text().strip() == "auto:0",
                "migration did not write auto:0 mode record")
        code, out = fixture.command([str(fixture.binary), "platform", "config-init"])
        require(code == 0 and "wizard_port=0\n" in out
                and not any(line.startswith("service_port=") for line in out.splitlines()),
                f"config_init leaked service_port or stale 18091: rc={code} {out}")


def case_explicit_fixed_kernel_port_survives_and_occupied_falls_back(parent, hashes):
    with Fixture(parent, "fixed-pref-upgrade-occupied", hashes) as fixture:
        fixture.create_runtime("2.3.1")
        fixture.pin.write_text("2.3.1\n")
        fixed = free_non_ephemeral_port((fixture.supervisor_port, fixture.service_port))
        (fixture.var / "service_port").write_text(f"{fixed}\n")
        fixture.env["wizard_port"] = str(fixed)
        fixture.start_manager(expect_kernel=True)
        applied = fixture.control_request({"port": fixed})
        require(applied.get("port") == fixed and applied.get("status") == 200,
                f"explicit fixed port UDS settings failed: {applied}")
        require((fixture.var / "service_port_mode").read_text().strip() == f"fixed:{fixed}",
                "explicit fixed setting did not persist fixed mode record")

        # Missing wizard_port during platform configure must preserve stored fixed preference.
        fixture.env.pop("wizard_port", None)
        fixture.env["wizard_log_level"] = "debug"
        code, output = fixture.command([str(fixture.binary), "platform", "configure"])
        require(code == 0, f"platform configure without wizard_port failed: {output}")
        require((fixture.var / "service_port").read_text().strip() == str(fixed)
                and fixture.runtime_health()["port"] == fixed,
                "missing wizard_port overwrote explicit fixed preference")

        busy_fixed = free_non_ephemeral_port((fixed, fixture.supervisor_port))
        with socket.socket() as occupied:
            occupied.bind(("127.0.0.1", busy_fixed))
            occupied.listen()
            applied = fixture.control_request({"port": busy_fixed})
            actual = int(applied.get("port", 0))
            require(applied.get("status") == 200 and actual >= 1024 and actual != busy_fixed,
                    f"occupied fixed kernel setting did not fall back: {applied}")
            require(f"指定端口 {busy_fixed} 已被占用" in applied.get("message", "")
                    and f"已自动回退到空闲端口 {actual}" in applied.get("message", ""),
                    f"settings response did not disclose port fallback reason: {applied}")
            require(fixture.runtime_health()["port"] == actual
                    and int((fixture.var / "kernel_port_actual").read_text()) == actual
                    and int((fixture.var / "service_port").read_text()) == busy_fixed
                    and (fixture.var / "service_port_mode").read_text().strip() == f"fixed:{busy_fixed}",
                    "fallback actual port and retained fixed preference diverged across readers")
            for log_name in ("qwenpaw.log", "supervisor.log"):
                log_path = fixture.var / log_name
                log_text = log_path.read_text(errors="replace") if log_path.exists() else ""
                require(f"指定内核端口 {busy_fixed} 已被占用" in log_text
                        and f"已自动回退到空闲端口 {actual}" in log_text,
                        f"occupied fallback missing in {log_name}: {log_text[-2000:]}")


def case_upgrade_ignores_injected_install_wizard_port_and_log_level(parent, hashes):
    with Fixture(parent, "upgrade-injected-wizard-pref", hashes) as fixture:
        fixture.pin.unlink(missing_ok=True)
        fixed = free_non_ephemeral_port((fixture.supervisor_port, fixture.service_port))
        (fixture.var / "service_port").write_text(f"{fixed}\n")
        (fixture.var / "service_port").chmod(0o600)
        (fixture.var / "service_port_mode").write_text(f"fixed:{fixed}\n")
        (fixture.var / "service_port_mode").chmod(0o600)
        (fixture.var / "qwenpaw-log-level").write_text("trace\n")
        (fixture.var / "qwenpaw-log-level").chmod(0o600)
        tsinghua = "https://pypi.tuna.tsinghua.edu.cn/simple\n"
        (fixture.var / "pip-mirror").write_text(tsinghua)
        fixture.stage_installed_helper()

        # Real fnOS captures on UPGRADE callbacks: platform injects persisted app_env install-wizard values.
        injected = {
            "TRIM_APP_STATUS": "UPGRADE",
            "wizard_port": "0",
            "wizard_log_level": "info",
            "wizard_pypi_mirror": "aliyun",
            "wizard_project_dir": "",
        }
        code, output = fixture.callback("install", **injected)
        require(code == 0, f"UPGRADE install callback failed: {output[-1500:]}")

        def assert_preferences_kept(stage):
            port = (fixture.var / "service_port").read_text()
            mode = (fixture.var / "service_port_mode").read_text()
            level = (fixture.var / "qwenpaw-log-level").read_text()
            require(port == f"{fixed}\n" and mode == f"fixed:{fixed}\n" and level == "trace\n",
                    f"{stage} overwrote stored kernel port/log preference from injected wizard env: "
                    f"port={port!r} mode={mode!r} level={level!r}")
            require((fixture.var / "pip-mirror").read_text() == tsinghua,
                    f"{stage} changed selected download mirror from injected wizard_pypi_mirror")

        assert_preferences_kept("install callback during UPGRADE")
        code, output = fixture.callback("upgrade", **injected)
        require(code == 0, f"upgrade callback failed: {output[-1500:]}")
        assert_preferences_kept("upgrade callback")
        fixture.manager_identity()
        require(not fixture.pin.exists() and not fixture.venv.exists(),
                "empty shell upgrade created a pin or venv while applying settings")

    with Fixture(parent, "fresh-install-explicit-wizard-pref", hashes) as fixture:
        fresh_port = free_non_ephemeral_port((fixture.supervisor_port, fixture.service_port))
        code, output = fixture.callback(
            "install", TRIM_APP_STATUS="INSTALL", wizard_port=str(fresh_port), wizard_log_level="warning"
        )
        require(code == 0, f"fresh INSTALL callback failed: {output[-1500:]}")
        require((fixture.var / "service_port").read_text() == f"{fresh_port}\n"
                and (fixture.var / "qwenpaw-log-level").read_text() == "warning\n",
                "fresh install wizard explicit port/log level was not applied")


def case_invalid_supervisor_port_fails_closed_and_zero_is_dynamic(parent, hashes):
    for bad in ("80", "1023", "abc", "70000", "-5"):
        with Fixture(parent, f"invalid-sup-port-{bad}", hashes) as fixture:
            fixture.env["SUPERVISOR_PORT"] = bad
            result = subprocess.run(
                [str(fixture.binary), "serve"], env=fixture.env,
                stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, timeout=10)
            combined = result.stdout + result.stderr
            require(result.returncode == 2 and "SUPERVISOR_PORT" in combined and bad in combined and "无效" in combined,
                    f"invalid SUPERVISOR_PORT={bad} did not fail closed with clear error: rc={result.returncode} {combined}")
    with Fixture(parent, "zero-sup-port-auto", hashes) as fixture:
        fixture.env["SUPERVISOR_PORT"] = "0"
        (fixture.var / "supervisor-port").unlink(missing_ok=True)
        fixture.start_manager()
        actual = int((fixture.var / "supervisor-port").read_text().strip())
        require(actual >= 1024, f"SUPERVISOR_PORT=0 did not bind dynamic management port: {actual}")
        fixture.stop_manager()

def case_kernel_port_conflict_uses_actual_dynamic_port(parent, hashes):
    with Fixture(parent, "kernel-port-conflict", hashes) as fixture:
        fixture.create_runtime("2.3.1")
        fixture.pin.write_text("2.3.1\n")
        with socket.socket() as occupied:
            occupied.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
            occupied.bind(("127.0.0.1", fixture.service_port))
            occupied.listen()
            fixture.start_manager(expect_kernel=True)
            actual = int((fixture.var / "kernel_port_actual").read_text().strip())
            require(actual != fixture.service_port, "kernel retained an occupied port")
            require(fixture.runtime_health()["port"] == actual,
                    "kernel status did not use the dynamically assigned port")
            require(int((fixture.var / "service_port").read_text()) == fixture.service_port,
                    "occupied fixed port overwrote user preference")


def case_kernel_auto_port_uses_actual_dynamic_port(parent, hashes):
    with Fixture(parent, "kernel-auto-port", hashes) as fixture:
        fixture.create_runtime("2.3.1")
        fixture.pin.write_text("2.3.1\n")
        (fixture.var / "service_port").write_text("0\n")
        fixture.env["TRIM_SERVICE_PORT"] = "18091"
        fixture.env["wizard_port"] = "0"
        fixture.start_manager(expect_kernel=True)
        first = int((fixture.var / "kernel_port_actual").read_text().strip())
        require(first >= 1024 and first != 18091, "automatic kernel port did not persist an actual port")
        require(fixture.runtime_health()["port"] == first,
                "kernel status did not use the automatically assigned port")
        require((fixture.var / "service_port").read_text().strip() == "0",
                "auto preference was overwritten by first actual port")
        with socket.create_connection(("127.0.0.1", first), timeout=1):
            pass
        fixture.stop_manager()
        fixture.start_manager(expect_kernel=True)
        second = int((fixture.var / "kernel_port_actual").read_text().strip())
        require(second >= 1024 and second != 18091, "restarted auto kernel lost dynamic actual port")
        require(fixture.runtime_health()["port"] == second
                and int((fixture.var / "service_port").read_text()) == 0,
                "restart did not propagate actual P2 with auto preference")


def case_kernel_install_uses_actual_port(parent, hashes, occupied):
    with Fixture(parent, f"kernel-install-port-{occupied}", hashes) as fixture:
        requested = fixture.service_port if occupied else 0
        (fixture.var / "service_port").write_text(f"{requested}\n")
        fixture.env["TRIM_SERVICE_PORT"] = str(requested)
        fixture.pin.write_text("2.8.4\n")
        fixture.stage_installed_helper()
        with socket.socket() as sentinel:
            sentinel.bind(("127.0.0.1", fixture.service_port))
            sentinel.listen()
            code, output = fixture.callback("upgrade")
            require(code == 0, f"kernel install with port {requested} failed: {output}")
            task = fixture.wait_task()
            require(task["phase"] == "done", f"kernel install did not commit: {task}")
            actual = int((fixture.var / "kernel_port_actual").read_text().strip())
            require(int((fixture.var / "service_port").read_text()) == requested,
                    "kernel install overwrote requested preference")
            require(actual >= 1024 and actual != fixture.service_port,
                    f"kernel install did not allocate an available port: {actual}")
            require(fixture.runtime_health()["port"] == actual,
                    "install health and active kernel port differ")
            require(fixture.pin.read_text() == "2.8.4\n", "install lost the version pin")
            fixture.wait_kernel()
            with socket.create_connection(("127.0.0.1", fixture.service_port), timeout=1):
                pass


def case_orphaned_supervisor_without_registration(parent, hashes, action):
    with Fixture(parent, f"orphaned-supervisor-{action}", hashes, fnos_layout=True) as fixture:
        fixture.env["SUPERVISOR_AUTOSTART"] = "0"
        fixture.stage_installed_helper()
        fixture.start_manager()
        orphan = fixture.manager_identity()
        (fixture.var / "supervisor.pid").unlink()
        (fixture.var / "supervisor.pid.starttime").unlink()
        (fixture.app / "app.sock").unlink()
        require(not fixture.venv.exists(), "test precondition: no venv history")
        code, output = fixture.callback(action)
        require(code == 0, f"{action} with an unregistered orphan failed: {output}")
        require(not alive(orphan), f"{action} left the old supervisor running")
        if action == "install":
            fixture.manager_identity()


def case_uninstall_reaps_orphaned_kernel_after_manager_sigkill(parent, hashes):
    with Fixture(parent, "uninstall-orphaned-kernel", hashes) as fixture:
        fixture.create_runtime("2.2.0")
        fixture.pin.write_text("2.2.0\n")
        fixture.stage_installed_helper()
        fixture.start_manager(expect_kernel=True)
        manager = fixture.manager_identity()
        runtime = fixture.runtime_identities[-1]
        pidfd_signal(manager, signal.SIGKILL, fixture)
        wait_for(lambda: not alive(manager), 2, "manager SIGKILL")
        require(alive(runtime), "test precondition: kernel did not survive manager SIGKILL")

        code, output = fixture.callback("uninstall", wizard_keep_data="keep")

        require(code == 0, f"orphan uninstall failed (rc={code}): {output}")
        require(not alive(runtime), "orphaned kernel survived uninstall")
        require(not fixture.venv.exists(), "orphan uninstall did not remove the runtime")


def case_uninstall(parent, hashes, choice):
    with Fixture(parent, f"uninstall-{choice}", hashes) as fixture:
        fixture.create_runtime("2.2.0")
        fixture.pin.write_text("2.2.0\n")
        (fixture.home / "workspace-sentinel").write_text("home data\n")
        (fixture.etc / "settings").write_text("etc data\n")
        (fixture.var / "sentinel").write_text("var data\n")
        fixture.user_data.joinpath("memory.db").write_text("memory\n")
        fixture.user_secret.joinpath("auth.json").write_text("auth\n")
        fixture.stage_installed_helper()
        code, output = fixture.callback("uninstall", wizard_keep_data=choice)
        require(code == 0, f"uninstall {choice} failed (rc={code}): {output}")
        require(fixture.sentinel.read_text() == "must survive uninstall remove\n",
                f"uninstall {choice} touched the outer sentinel")
        require(fixture.share.is_dir(), f"uninstall {choice} removed the fnOS shared root")
        if choice == "remove":
            for path in (fixture.home, fixture.etc, fixture.var, fixture.user_data, fixture.user_secret):
                require(not path.exists(), f"remove left deletion target: {path}")
        else:
            require(not fixture.venv.exists(), f"uninstall {choice} removed the preserved venv")
            require((fixture.home / "workspace-sentinel").exists(),
                    f"uninstall {choice} removed home data")
            require((fixture.etc / "settings").exists(), f"uninstall {choice} removed etc data")
            require((fixture.var / "sentinel").exists(), f"uninstall {choice} removed var data")
            require(fixture.user_data.joinpath("memory.db").exists(),
                    f"uninstall {choice} removed user data")
            require(fixture.user_secret.joinpath("auth.json").exists(),
                    f"uninstall {choice} removed authentication data")


def case_fnos_layout_uninstall(parent, hashes, choice):
    with Fixture(parent, f"fnos-uninstall-{choice}", hashes, fnos_layout=True) as fixture:
        fixture.create_runtime("2.4.1")
        fixture.pin.write_text("2.4.1\n")
        fixture.user_data.joinpath("config.json").write_text("shared-data-sentinel\n")
        fixture.user_secret.joinpath("auth.json").write_text("auth-sentinel\n")
        (fixture.home / "workspace-sentinel").write_text("home-sentinel\n")
        (fixture.etc / "settings").write_text("etc-sentinel\n")
        (fixture.var / "var-sentinel").write_text("var-sentinel\n")
        fixture.stage_installed_helper()
        code, output = fixture.callback("uninstall", wizard_keep_data=choice)
        require(code == 0 and "卸载清理完成" in output,
                f"real fnOS layout uninstall {choice} failed (rc={code}): {output}")
        require(fixture.sentinel.read_text() == "must survive uninstall remove\n",
                "real fnOS layout uninstall changed the outer sentinel")
        if choice == "remove":
            for path in (fixture.home, fixture.etc, fixture.var,
                         fixture.user_data, fixture.user_secret):
                require(not path.exists(), f"remove left real fnOS deletion target: {path}")
        else:
            require(not fixture.venv.exists(), "keep uninstall removed home/venv")
            require(fixture.pin.read_text() == "2.4.1\n", "keep uninstall removed the version pin")
            require(not fixture.helper.exists(), "keep uninstall unexpectedly staged a callback helper")
            require((fixture.home / "workspace-sentinel").read_text() == "home-sentinel\n",
                    "keep uninstall removed other home data")
            require((fixture.etc / "settings").read_text() == "etc-sentinel\n",
                    "keep uninstall removed etc data")
            require((fixture.var / "var-sentinel").read_text() == "var-sentinel\n",
                    "keep uninstall removed other var data")
            require(fixture.user_data.joinpath("config.json").read_text()
                    == "shared-data-sentinel\n", "keep uninstall changed shared data")
            require(fixture.user_secret.joinpath("auth.json").read_text() == "auth-sentinel\n",
                    "keep uninstall changed authentication data")


def case_keep_reinstall(parent, hashes):
    with Fixture(parent, "keep-reinstall", hashes, fnos_layout=True) as fixture:
        fixture.create_runtime("2.4.1")
        fixture.stage_installed_helper()
        mirror = fixture.var / "pip-mirror"
        preserved = {
            fixture.pin: b"2.4.1\n",
            mirror: b"https://mirror.example/tsinghua/simple\n",
            fixture.user_data / "config.json": b'{"language":"en"}\n',
            fixture.user_data / "memory.db": b"memory\0\xff",
            fixture.user_secret / "auth.json": b'{"users":["fixture"]}\n',
            fixture.var / "preinstall-data.tar": b"backup\0\xff",
        }
        for path, contents in preserved.items():
            path.write_bytes(contents)
        preserved[fixture.sentinel] = fixture.sentinel.read_bytes()

        def check_preserved(stage):
            for path, contents in preserved.items():
                require(path.read_bytes() == contents, f"{stage} changed {path.name}")

        code, output = fixture.upgrade_init(directory=fixture.candidate_cmd)
        require(code == 0 and output.strip() == "wizard_pypi_mirror=keep",
                f"upgrade wizard exposed or replaced a custom source: {output}")
        check_preserved("upgrade wizard")
        code, output = fixture.callback("upgrade", wizard_pypi_mirror="keep")
        require(code == 0, f"keep upgrade failed: {output}")
        manager = fixture.manager_identity()
        kernel = fixture.wait_kernel()
        require(not (fixture.control / "pip-started").exists(), "upgrade rebuilt a healthy runtime")
        expected_keep_mirror = TENCENT_MIRROR if ONE_TIME_TENCENT_MIGRATION else preserved[mirror].decode().strip()
        require(mirror.read_text() == expected_keep_mirror + '\n', 'upgrade did not apply expected mirror for this shell version')
        fixture.control_request({'operation': 'mirror-set', 'value': preserved[mirror].decode().strip()})
        check_preserved("upgrade and explicit mirror reselection")
        control = fixture.var / "supervisor-control.sock"
        token = fixture.var / "supervisor-token"
        generation = fixture.var / "shutdown-generation.json"
        require(control.is_socket() and token.is_file() and generation.is_file(),
                "running supervisor did not establish its control socket, token and generation")

        code, output = fixture.callback("uninstall", wizard_keep_data="keep")
        require(code == 0, f"keep uninstall failed: {output}")
        require(not alive(manager) and not alive(kernel), "keep uninstall left a managed process alive")
        for path in (fixture.venv, control, token, generation):
            require(not os.path.lexists(path), f"keep uninstall left stale runtime state: {path}")
        check_preserved("keep uninstall")

        code, output = fixture.callback("install", wizard_pypi_mirror="official")
        require(code == 0, f"reinstall failed: {output}")
        fixture.manager_identity()
        task = fixture.wait_task()
        require(task["phase"] == "done" and not task["recovery_required"],
                f"reinstall did not commit cleanly: {task}")
        fixture.wait_kernel()
        require((fixture.control / "pip-started").exists(), "reinstall never invoked the installer")
        require((fixture.venv / "installed").read_bytes() == preserved[fixture.pin],
                "reinstall started a different version from the saved pin")
        check_preserved("reinstall")


def case_fnos_layout_upgrade_callback(parent, hashes):
    with Fixture(parent, "fnos-upgrade-callback", hashes, fnos_layout=True) as fixture:
        fixture.stage_installed_helper()
        code, output = fixture.callback("upgrade")
        supervisor_log = fixture.var / "supervisor.log"
        supervisor_output = supervisor_log.read_text(errors="replace") if supervisor_log.exists() else "<absent>"
        require(code == 0,
                f"formal upgrade callback rejected real fnOS path layout (rc={code}): {output}; "
                f"supervisor log: {supervisor_output}")
        require("开始升级回调" in output,
                f"formal upgrade callback did not enter Rust upgrade workflow: {output}")
        require("卸载路径校验失败" not in output,
                f"upgrade callback reported uninstall-path validation failure: {output}")
        require(fixture.manager_identity()["exe_id"]
                == (fixture.binary.stat().st_dev, fixture.binary.stat().st_ino),
                "real-layout upgrade did not start the packaged target supervisor")


def case_candidate_upgrade_readiness_uses_target_identity(parent, hashes):
    with Fixture(parent, "candidate-upgrade-readiness", hashes) as fixture:
        fixture.create_runtime("2.4.1")
        fixture.pin.write_text("2.4.1\n")
        code, output = fixture.callback("upgrade", directory=fixture.candidate_cmd)
        require(code == 0,
                f"candidate callback was rejected by the running gateway readiness gate "
                f"(rc={code}): {output}")
        require("start成功" in output,
                f"candidate upgrade did not reach a verified target supervisor: {output}")
        require(fixture.venv.joinpath("installed").read_text() == "2.4.1\n",
                "candidate readiness changed the existing runtime")
        require(not (fixture.control / "pip-started").exists(),
                "candidate readiness triggered an unexpected runtime reinstall")
        manager = fixture.manager_identity()
        code, output = fixture.callback("upgrade", directory=fixture.candidate_cmd)
        require(code == 0 and alive(manager), f"candidate restarted a ready target: {output}")


def case_fnos_layout_rejects_wrong_root(parent, hashes):
    with Fixture(parent, "fnos-wrong-root", hashes, fnos_layout=True) as fixture:
        wrong_home = fixture.root / "vol1/@wrong/qwenpaw"
        wrong_home.mkdir(parents=True)
        fixture.env["TRIM_PKGHOME"] = str(wrong_home)
        fixture.stage_installed_helper()
        code, output = fixture.callback("uninstall", wizard_keep_data="remove")
        require(code == 1 and "卸载路径校验失败" in output,
                f"uninstall accepted an incorrect platform root (rc={code}): {output}")
        require(wrong_home.is_dir(), "invalid platform root was deleted")
        require(fixture.home.is_dir(), "configured valid home root was affected")
        require(fixture.etc.is_dir() and fixture.var.is_dir(),
                "invalid platform root allowed other package roots to be deleted")
        require(fixture.user_data.is_dir() and fixture.user_secret.is_dir(),
                "invalid platform root allowed shared data to be deleted")


def case_uds_failure(parent, hashes):
    with Fixture(parent, "uds-failure", hashes) as fixture:
        fixture.create_runtime("2.1.0")
        fixture.pin.write_text("2.1.0\n")
        before = (fixture.venv / "installed").read_bytes()
        (fixture.control / "remove-control-socket").write_text("yes\n")
        fixture.stage_installed_helper()
        code, output = fixture.callback("upgrade")
        require((fixture.control / "control-socket-removed").exists(),
                "test runtime did not remove the temporary supervisor UDS")
        require(code != 0, f"upgrade callback reported success with unavailable UDS: {output}")
        require((fixture.venv / "installed").read_bytes() == before,
                "UDS failure fell back to an offline runtime mutation")
        require(not (fixture.control / "pip-started").exists(),
                f"UDS failure fell back to pip: {output}")


def case_task_failure(parent, hashes):
    with Fixture(parent, "task-failure", hashes) as fixture:
        fixture.create_runtime("1.4.0", bad_import=True, fail_pip=True)
        fixture.pin.write_text("2.5.0\n")
        active_inode = (fixture.venv / "bin/python3").stat().st_ino
        before_pin = fixture.pin.read_bytes()
        fixture.stage_installed_helper()
        fixture.start_manager(expect_kernel=False)
        prior = fixture.control_status()
        code, output = fixture.callback("upgrade")
        require(code != 0 and "版本钉不一致" in output and fixture.control_status()["seq"] == 0,
                f"running version mismatch did not stop upgrade before installation: {output}")
        require(not (fixture.control / "pip-attempts").exists(), "mismatch triggered an install")
        fixture.env["SUPERVISOR_AUTOSTART"] = "0"
        code, output = fixture.callback("upgrade")
        require(code != 0, f"failed install task was reported successful: {output}")
        task = fixture.wait_task(prior["seq"])
        require(task["phase"] == "failed", f"native install task did not report failure: {task}")
        require((fixture.control / "pip-attempts").exists(), "failure injection did not reach pip")
        require((fixture.venv / "installed").read_text() == "1.4.0\n",
                "failed task did not restore the prior runtime")
        require(fixture.pin.read_bytes() == before_pin, "failed task changed the prior pin")
        require((fixture.venv / "bin/python3").stat().st_ino == active_inode,
                "failed task did not restore the original active venv")
        require(not fixture.helper.exists(), "failed upgrade unexpectedly staged a persistent helper")
        require(not list(fixture.home.glob(".venv.staging.*")), "failed task left a staging directory")


# Old shell layout samples, not claims that an old FPK was executed here.
# beta3 stays as a removed-beta pin: keep or rebuild unbundled at its original version, never bundled.
LEGACY_UPGRADE_SAMPLES = (
    ("1.1", "2.2.2.post1", b"Version: 2.2.2.post1\r\n", "config", None),
    ("1.2", "2.3.0", b"2.3.0\n", "workspaces", None),
    ("1.2-marker", "2.3.0", b"version: 2.3.0\n", "config", b"1" * 64 + b"\n"),
    ("post1", "2.3.0.post1", b"2.3.0.post1\n", "workspaces", None),
    ("post231", "2.3.1.post1", b"2.3.1.post1\n", "workspaces", None),
    ("beta3", "2.3.1b3", b"2.3.1b3\n", "workspaces", None),
    ("stable231", "2.3.1", b"2.3.1\n", "workspaces", None),
)
BASE_PATH_MARKER = ".qwenpaw-base-path-patch"
NATIVE_RUNTIME_RECORDS = frozenset({".qwenpaw-test-runtime.pid", ".qwenpaw-test-runtime-health"})
# Explicit supervisor/installer artifacts only: user *.log/*.lock and local files stay checked.
UPGRADE_VAR_RUNTIME = frozenset({
    "supervisor-token", "qwenpaw-version", "supervisor.lock", ".qwenpaw-lifecycle.lock",
    "supervisor-control.sock", "supervisor.pid", "supervisor.pid.starttime", "supervisor-port", "kernel.pid",
    "install.pid", "shutdown-generation.json", "qwenpaw-config.log", "supervisor.log",
    "qwenpaw.log", "qwenpaw-upgrade.log", "qwenpaw-upgrade.log.pip", "pip-cache", "uv-cache", "uv-cache-v2",
    "fnos-init-token", "pip-mirror", "pip-mirror-1.8.0", "settings-transaction.json", "web-proxy-transaction.json",
    "auth-reset.json", "kernel-uninstall.json", "service_port_mode", "kernel_port_actual",
})


def file_set_snapshot(root, excluded=(), include_root=True):
    records = {}

    def visit(path, relative):
        if relative in excluded:
            return
        metadata = path.lstat()
        record = {"mode": stat.S_IMODE(metadata.st_mode),
                  "uid": metadata.st_uid, "gid": metadata.st_gid}
        if stat.S_ISDIR(metadata.st_mode):
            record["type"] = "directory"
            # Directory mtimes change when the explicitly excluded runtime is replaced.
            if relative or include_root:
                records[relative] = record
            for child in sorted(path.iterdir()):
                visit(child, f"{relative}/{child.name}" if relative else child.name)
            return
        record.update({"mtime_ns": metadata.st_mtime_ns, "size": metadata.st_size})
        if stat.S_ISREG(metadata.st_mode):
            record.update({"type": "file", "sha256": sha256(path)})
        elif stat.S_ISLNK(metadata.st_mode):
            record.update({"type": "symlink", "target": os.readlink(path)})
        else:
            raise AssertionError(f"unexpected non-data entry in snapshot: {path}")
        records[relative] = record

    visit(root, "")
    return records


def upgrade_data_snapshot(fixture):
    scopes = {
        "share": file_set_snapshot(fixture.share),
        "etc": file_set_snapshot(fixture.etc),
        "home": file_set_snapshot(fixture.home, {"venv"}),
        "var": file_set_snapshot(fixture.var, UPGRADE_VAR_RUNTIME),
        "authorized": file_set_snapshot(fixture.root / "authorized-local"),
        "outside-sentinel": file_set_snapshot(fixture.sentinel),
    }
    return {f"{scope}/{name}": record for scope, files in scopes.items()
            for name, record in files.items()}


def require_same_file_set(before, after, label):
    removed = sorted(before.keys() - after.keys())
    added = sorted(after.keys() - before.keys())
    changed = sorted(name for name in before.keys() & after.keys() if before[name] != after[name])
    require(not removed and not added and not changed,
            f"{label}: removed={removed[:5]}, added={added[:5]}, changed={changed[:5]}")


def seed_legacy_user_data(fixture, marker):
    authorized = fixture.root / "authorized-local"
    files = {
        fixture.user_data / "memory.db": (b"SQLite format 3\0legacy-memory\xff\0", 0o640),
        fixture.user_data / "auth.json": (b'{"users":["legacy"],"salt":"keep"}\n', 0o600),
        fixture.user_data / "local files/用户笔记.txt": ("用户原始内容\r\n".encode(), 0o644),
        fixture.user_data / "local files/tool.sh": (b"#!/bin/sh\nexit 17\n", 0o751),
        fixture.user_secret / "auth.json": (b'{"password_hash":"fixture-only","sessions":[1]}\n', 0o640),
        fixture.etc / ".qwenpaw/config.json": (b'{"locale":"en","custom":true}\n', 0o600),
        fixture.etc / "local.env": (b"KEEP=legacy\n", 0o640),
        fixture.home / "local files/model.bin": (bytes(range(256)) * 4, 0o640),
        fixture.home / "local files/user.log": (b"user file, not a supervisor log\n", 0o644),
        fixture.var / "local files/private.lock": (b"user-owned lock content\n", 0o640),
        fixture.var / "service_port": (f"{fixture.service_port}\n".encode(), 0o640),
        fixture.var / "qwenpaw-log-level": (b"info\n", 0o644),
        fixture.var / "pip-mirror": (b"http://127.0.0.1:9/simple\n", 0o640),
        authorized / "project/notes.md": (b"authorized directory must survive\n", 0o640),
        authorized / "project/.auth": (b"authorized-local-secret\0", 0o600),
    }
    project_dirs = [{"path": str(authorized / "project"), "label": "legacy authorized"}]
    config = json.dumps({"language": "en", "project_dirs": project_dirs}, ensure_ascii=False).encode() + b"\n"
    if marker == "config":
        files[fixture.user_data / "config.json"] = (config, 0o640)
    else:
        files[fixture.user_data / "workspaces/default/config.json"] = (config, 0o600)
    for index, (path, (data, mode)) in enumerate(files.items()):
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)
        os.chmod(path, mode)
        timestamp = 1_600_000_000_000_000_000 + index * 1_000_000_000
        os.utime(path, ns=(timestamp, timestamp))
    for root in (fixture.share, fixture.etc, fixture.home, authorized):
        for directory, _, _ in os.walk(root):
            path = Path(directory)
            if path == fixture.venv or fixture.venv in path.parents:
                continue
            os.chmod(path, 0o710 if path.name == "local files" else 0o750)
    (fixture.user_data / "authorized-project").symlink_to(authorized / "project", target_is_directory=True)
    fixture.sentinel.write_bytes(b"outside every TRIM data root\0\xff\n")
    os.chmod(fixture.sentinel, 0o640)
    (fixture.var / "supervisor-token").write_text("legacy-test-token\n")
    os.chmod(fixture.var / "supervisor-token", 0o644)


def seed_legacy_runtime(fixture, sample, *, bad_import=False):
    _, version, pin, _, patch_marker = sample
    fixture.create_runtime(version, bad_import=bad_import)
    fixture.pin.write_bytes(pin)
    os.chmod(fixture.pin, 0o600)
    if patch_marker is not None:
        path = fixture.venv / BASE_PATH_MARKER
        path.write_bytes(patch_marker)
        os.chmod(path, 0o600)
    fixture.env["SUPERVISOR_AUTOSTART"] = "0"
    fixture.stage_installed_helper()


def stage_upgrade_patch(fixture, *, corrupt=False, version="2.3.0"):
    root = fixture.app / f"www/patches/qwenpaw-{version}-base-path"
    payload = root / "payload/console/index.html"
    payload.parent.mkdir(parents=True, exist_ok=True)
    contents = b"<!doctype html><title>isolated 1.3 payload</title>\n"
    payload.write_bytes(contents + (b"corrupted" if corrupt else b""))
    stage_upgrade_lock(fixture, version=version)
    files = [{"path": "console/index.html", "original_sha256": None,
              "sha256": hashlib.sha256(contents).hexdigest()}]
    lock = root / "payload/app/requirements.lock"
    if lock.exists():
        files.append({"path": "app/requirements.lock", "original_sha256": None,
                      "sha256": hashlib.sha256(lock.read_bytes()).hexdigest()})
    bootstrap = root / "payload/app/bootstrap.lock"
    if version in {"2.3.0.post1", "2.3.1", "2.3.1.post1"} and not bootstrap.exists():
        shutil.copyfile(ROOT / f"patches/qwenpaw-{version}-base-path/payload/app/bootstrap.lock", bootstrap)
    if bootstrap.exists():
        files.append({"path": "app/bootstrap.lock", "original_sha256": None,
                      "sha256": hashlib.sha256(bootstrap.read_bytes()).hexdigest()})
    for name in ("_app.py", "console_static.py"):
        protocol = root / "payload/app" / name
        protocol.write_bytes(b"# fixture\n")
        files.append({"path": "app/" + name, "original_sha256": None, "sha256": sha256(protocol)})
    manifest = {"schema_version": 1, "base_version": version, "console_complete": True,
                "files": files}
    raw = (json.dumps(manifest, sort_keys=True) + "\n").encode()
    (root / "manifest.json").write_bytes(raw)
    return hashlib.sha256(raw).hexdigest(), contents


def stage_upgrade_lock(fixture, *, version):
    root = fixture.app / f"www/patches/qwenpaw-{version}-base-path/payload/app"
    root.mkdir(parents=True, exist_ok=True)
    (root / "requirements.lock").write_text(f"qwenpaw=={version}\n")


def stage_upgrade_python(fixture, *, fail_bootstrap=False):
    # Keep the existing shell adapter style: all runtime commands delegate to the
    # native test binary; only package fixture directories / failure injection are added.
    base = fixture.root / "upgrade-python"
    real = base.with_name(base.name + ".real")
    shutil.copy2(fixture.runtime_source, real)
    os.chmod(real, 0o755)
    shim = """#!/bin/bash
set -eu
if [[ "${1:-} ${2:-} ${3:-}" == "-m qwenpaw app" ]]; then
  echo new >> "$QWENPAW_TEST_CONTROL/app-launches"
  /bin/sh -ec 'if env | grep -qE "^(TRIM_|wizard_)"; then echo leaked; else echo clean; fi' > "$QWENPAW_TEST_CONTROL/child-env"
fi
if [ "${1:-}" = -m ] && [ "${2:-}" = venv ]; then
  "$0.real" "$@"
  cp -- "$0" "$3/bin/python3"
  cp -- "$0.real" "$3/bin/python3.real"
  mkdir -p -- "$3/lib/python3.12/site-packages/qwenpaw"
  exit 0
fi
if [ "${1:-}" = -m ] && [ "${2:-}" = pip ]; then
  printf '%s\\n' "$*" >> "$QWENPAW_TEST_CONTROL/bootstrap-argv"
  printf '%s\\n' "${PIP_INDEX_URL:-}" >> "$QWENPAW_TEST_CONTROL/bootstrap-index"
  if [ -f "$QWENPAW_TEST_CONTROL/fail-bootstrap" ]; then
    printf 'attempted\\n' >> "$QWENPAW_TEST_CONTROL/bootstrap-attempts"
    printf 'ERROR: injected offline uv bootstrap failure\\n' >&2
    exit 42
  fi
fi
exec "$0.real" "$@"
"""
    base.write_text(shim, encoding="utf-8")
    os.chmod(base, 0o755)
    fixture.env["QWENPAW_PYTHON_BIN"] = str(base)
    if fail_bootstrap:
        (fixture.control / "fail-bootstrap").write_text("yes\n")


@contextmanager
def legacy_upgrade_fixture(parent, name, hashes):
    # Keep the fnOS-layout control UDS below sockaddr_un's 108-byte path limit.
    short_name = "lu-" + hashlib.sha256(name.encode()).hexdigest()[:10]
    with Fixture(parent, short_name, hashes, fnos_layout=True) as fixture, \
            Fixture(parent, short_name + "-outside", hashes) as outside:
        print(f"legacy fixture {name}: {fixture.root}")
        # A separate native listener with its own runtime identity catches broad
        # process cleanup; it does not provide health for the tested installation.
        outside.create_runtime("9.9.9")
        with (outside.root / "runtime.log").open("wb") as output:
            process = subprocess.Popen(
                [str(outside.venv / "bin/python3"), "-m", "qwenpaw", "app",
                 "--port", str(outside.service_port)], env={**supervisor_env(outside.home), **outside.runtime_env()},
                stdout=output, stderr=subprocess.STDOUT, start_new_session=True)
            try:
                outside.wait_kernel()
                sentinel = outside.runtime_identities[-1]
                # cargo test rebuilds the debug binary, not the release fixture.
                # Verify the selected native server's prefix contract before the
                # transaction so a stale release binary cannot mimic a health bug.
                for route, expected in (
                        ("/app/qwenpaw/web/api/version", {"version": "9.9.9"}),
                        ("/app/qwenpaw/web/api/auth/status", {"enabled": True, "has_users": True})):
                    try:
                        with urllib.request.urlopen(
                                f"http://127.0.0.1:{outside.service_port}{route}", timeout=2) as response:
                            payload = json.loads(response.read(4096))
                        require(payload == expected, f"unexpected prefix payload: {payload}")
                    except Exception as error:
                        raise AssertionError(
                            f"selected native test runtime lacks the fixed prefix contract ({route}): {error}; "
                            f"source={RUNTIME_SOURCE} sha256={hashes['runtime']}; rebuild with "
                            "cargo build --locked --release --bin qwenpaw-test-runtime") from error
                require(alive(sentinel), "prefix preflight lost the registered native runtime identity")
                yield fixture
                require(alive(sentinel), "upgrade stopped the unrelated registered native sentinel")
            finally:
                outside.close()
                process.wait(timeout=5)


def require_upgrade_data_preserved(fixture, before):
    after = upgrade_data_snapshot(fixture)
    if "var/official-console" not in before and "var/official-console" in after:
        version = fixture.pin.read_text().strip()
        store = fixture.var / "official-console" / version
        [page] = store.glob("*/index.html")
        [record] = store.glob("verified-*.json")
        digest = hashlib.sha256(json.dumps({"index.html": sha256(page)}, separators=(",", ":")).encode()).hexdigest()
        require(page.parent.name == digest and json.loads(record.read_bytes()) == [digest],
                "legacy upgrade did not save the verified Console digest")
        for path, mode in [(store.parent, 0o700), (store, 0o700), (page.parent, 0o555), (page, 0o444), (record, 0o600)]:
            meta = after.pop("var/" + str(path.relative_to(fixture.var)))
            require(meta["uid"] == os.geteuid() and meta["mode"] == mode and not path.is_symlink(),
                    f"unsafe official Console path: {path}")
    preference = "var/console-preference.json"
    if preference not in before and preference in after:
        record = after.pop(preference)
        require(record["type"] == "file" and record["mode"] == 0o600 and record["uid"] == os.geteuid(),
                "unsafe migrated Console preference")
        require(json.loads((fixture.var / "console-preference.json").read_text()) ==
                {"schema": 1, "generation": 0, "selection": "official", "reason": None},
                "legacy runtime did not default to the official Console")
    for name, limit in (("autostart-attempts.json", 3), ("repair-attempts.json", 2)):
        key = f"var/{name}"
        if key in before or key not in after:
            continue
        record = after[key]
        require(record["type"] == "file" and record["mode"] == 0o600
                and record["uid"] == os.geteuid() and record["size"] <= 256,
                f"invalid supervisor attempt file: {name}")
        history = json.loads((fixture.var / name).read_text())
        require(isinstance(history, list) and 0 < len(history) <= limit
                and all(type(t) is int and 0 < t <= time.time() for t in history),
                f"invalid supervisor attempt history: {name}")
        del after[key]
    require_same_file_set(before, after, "upgrade user data loss or metadata change")
    require(not (fixture.control / "init-count").exists(), "upgrade reran init on legacy user data")
    for path in (fixture.var / "supervisor-token", fixture.var / "supervisor-control.sock", fixture.pin):
        if path.exists():
            require(stat.S_IMODE(path.stat().st_mode) == 0o600,
                    f"upgrade failed to secure management file: {path.name}")
    for pattern in (".venv.staging.*", ".venv.rollback.*", ".venv.transaction.*.json"):
        require(not list(fixture.home.glob(pattern)), f"upgrade left unfinished runtime artifact: {pattern}")


def case_unsafe_existing_var(parent, hashes, action):
    with Fixture(parent, 'unsafe-' + action, hashes) as fixture:
        fixture.stage_installed_helper()
        fixture.create_runtime('2.2.2')
        fixture.start_manager(expect_kernel=True)
        manager, kernel = fixture.manager_identity(), fixture.wait_kernel()
        user_tree = fixture.var / 'local files'
        user_tree.mkdir()
        (user_tree / 'notes').write_bytes(b'keep me')
        fixture.var.chmod(0o777)
        before = file_set_snapshot(user_tree)
        names = set(fixture.var.iterdir())
        log = fixture.var / 'qwenpaw-config.log'
        log_before = file_set_snapshot(log) if log.exists() else None
        code, output = fixture.callback(action)
        require(code != 0 and 'var' in output and 'ACL' in output,
                f'unsafe var was not explicitly refused: rc={code} {output[-600:]}')
        require('ACL' in (fixture.root / 'platform.log').read_text(), 'missing wizard diagnostic')
        require(identity_matches(fixture.manager_identity(), manager), 'manager restarted')
        require(identity_matches(fixture.wait_kernel(), kernel), 'kernel restarted')
        require(stat.S_IMODE(fixture.var.stat().st_mode) == 0o777, 'var mode changed')
        require(set(fixture.var.iterdir()) == names, 'callback changed var entries')
        require((file_set_snapshot(log) if log.exists() else None) == log_before, 'config log changed')
        require_same_file_set(before, file_set_snapshot(user_tree), 'callback changed user data')


def case_legacy_upgrade_keep(parent, hashes, sample):
    with legacy_upgrade_fixture(parent, "legacy-upgrade-keep-" + sample[0], hashes) as fixture:
        if sample == LEGACY_UPGRADE_SAMPLES[0]:
            fixture.var.chmod(0o700)
        if sample[1] in {"2.3.0", "2.2.2.post1"}:
            stage_upgrade_patch(fixture, version="2.3.0.post1")
        seed_legacy_runtime(fixture, sample)
        if sample[0] in {"post1", "post231", "stable231"}:
            current_manifest = fixture.app / f"www/patches/qwenpaw-{sample[1]}-base-path/manifest.json"
            if not current_manifest.exists():
                install_bootstrap_fixture(fixture.app, sample[1])
            (fixture.venv / BASE_PATH_MARKER).write_text(sha256(current_manifest) + "\n")
        seed_legacy_user_data(fixture, sample[3])
        before = upgrade_data_snapshot(fixture)
        runtime = file_set_snapshot(fixture.venv)
        pin = fixture.pin.read_bytes()
        code, output = fixture.callback("upgrade")
        require(code == 0, f"legacy keep upgrade failed: {output[-1600:]}")
        fixture.manager_identity()
        require(fixture.control_status()["seq"] == 0, "legacy keep unexpectedly installed a runtime")
        require_same_file_set(runtime, file_set_snapshot(fixture.venv), "legacy keep changed runtime")
        require(fixture.pin.read_bytes() == pin, "legacy keep normalized the old pin unexpectedly")
        require(not (fixture.control / "pip-started").exists(), "legacy keep invoked installer")
        require_upgrade_data_preserved(fixture, before)


def case_legacy_upgrade_exact(parent, hashes, sample):
    with legacy_upgrade_fixture(parent, "legacy-upgrade-exact-" + sample[0], hashes) as fixture:
        patched = sample[1] in {"2.3.0", "2.3.0.post1", "2.3.1", "2.3.1.post1"}
        seed_legacy_runtime(fixture, sample, bad_import=not patched)
        seed_legacy_user_data(fixture, sample[3])
        expected_mirror = TENCENT_MIRROR
        if not ONE_TIME_TENCENT_MIGRATION:
            expected_mirror = SAVED_ALIYUN_MIRROR
            (fixture.var / "pip-mirror").write_bytes((expected_mirror + "\n").encode())
        before = upgrade_data_snapshot(fixture)
        expected_patch = None
        if patched:
            expected_patch = stage_upgrade_patch(fixture, version=sample[1])
            stage_upgrade_python(fixture)
        (fixture.control / "record-install-index").touch()
        old_inode = (fixture.venv / "bin/python3").stat().st_ino
        code, output = fixture.callback("upgrade")
        require(code == 0, f"legacy exact rebuild failed: {output[-1600:]}")
        if patched:
            require("更新适配补丁" in output and "运行环境缺损" not in output,
                    f"healthy patch update reported a damaged runtime: {output[-800:]}")
        else:
            require("运行环境缺损" in output, f"missing repair diagnosis: {output[-800:]}")
        fixture.manager_identity()
        task = fixture.wait_task()
        require(task["seq"] == 1 and task["phase"] == "done" and not task["recovery_required"],
                f"legacy exact rebuild did not commit cleanly: {task}")
        require((fixture.venv / "installed").read_text().strip() == sample[1],
                "legacy exact rebuild guessed another version")
        require(fixture.pin.read_text() == sample[1] + "\n", "legacy exact rebuild changed pinned version")
        require((fixture.venv / "bin/python3").stat().st_ino != old_inode, "legacy runtime was not rebuilt")
        require((fixture.control / "pip-started").exists(), "exact rebuild never reached native installer")
        require((fixture.control / "uv-index").read_text() == expected_mirror,
                "uv did not use the expected mirror during upgrade")
        require((fixture.var / "pip-mirror").read_text() == expected_mirror + "\n",
                "completed upgrade did not keep expected saved mirror")
        if ONE_TIME_TENCENT_MIGRATION:
            require((fixture.var / "pip-mirror-1.8.0").read_text() == "done\n",
                    "completed upgrade did not record the one-time migration")
        else:
            require(not (fixture.var / "pip-mirror-1.8.0").exists(),
                    "post-1.8.0 upgrade unexpectedly recorded the one-time migration")
        capabilities = fixture.runtime_health()["capabilities"]
        require(capabilities["runnable"] and not capabilities["migration_required"],
                f"wrong legacy runtime classification: {capabilities}")
        require(capabilities["rebuildable"] == (sample[1] in {"2.3.0.post1", "2.3.1", "2.3.1.post1"}),
                f"untrusted legacy rebuild classification: {capabilities}")
        fixture.start_after_stopped_upgrade()
        if expected_patch is not None:
            require((fixture.control / "bootstrap-index").read_text().splitlines() == [expected_mirror],
                    "pip did not use the expected mirror during bootstrap")
            fingerprint, contents = expected_patch
            require((fixture.venv / BASE_PATH_MARKER).read_text() == fingerprint + "\n",
                    "old or missing marker did not commit the new payload fingerprint")
            wheel = fixture.venv / "lib/python3.12/site-packages/qwenpaw/console/index.html"
            if sample[1] == "2.3.0":
                page = wheel
            else:
                [page] = (fixture.var / "official-console" / sample[1]).glob("*/index.html")
                require(not wheel.exists(), "standalone Console was written into the venv")
                require(os.fsencode(f"QWENPAW_CONSOLE_STATIC_DIR={page.parent}") in fixture.wait_kernel()["environ"],
                        "managed kernel did not select the verified directory")
            require(page.read_bytes() == contents, "new staged payload was not activated")
            with urllib.request.urlopen(
                    f"http://127.0.0.1:{fixture.service_port}/app/qwenpaw/web/api/version", timeout=2) as response:
                require(json.loads(response.read())["version"] == sample[1], "prefix health version mismatch")
        require_upgrade_data_preserved(fixture, before)
        fixture.stop_manager()
        with socket.socket() as client:
            require(client.connect_ex(("127.0.0.1", fixture.service_port)) != 0,
                    "stopped native runtime still owns its health listener")
        require_upgrade_data_preserved(fixture, before)


def case_legacy_upgrade_failure(parent, hashes, failure):
    sample = next(sample for sample in LEGACY_UPGRADE_SAMPLES if sample[0] == "1.2-marker")
    with legacy_upgrade_fixture(parent, "legacy-upgrade-failure-" + failure, hashes) as fixture:
        seed_legacy_runtime(fixture, sample)
        seed_legacy_user_data(fixture, sample[3])
        initial_mirror = "http://127.0.0.1:9/simple"
        if not ONE_TIME_TENCENT_MIGRATION:
            initial_mirror = SAVED_ALIYUN_MIRROR
            (fixture.var / "pip-mirror").write_bytes((initial_mirror + "\n").encode())
        stage_upgrade_patch(fixture, corrupt=failure == "preflight")
        stage_upgrade_python(fixture, fail_bootstrap=failure == "bootstrap")
        if failure == "network":
            (fixture.control / "fail-pip").write_text("offline installer failure\n")
        before = upgrade_data_snapshot(fixture)
        old_runtime = file_set_snapshot(fixture.venv, NATIVE_RUNTIME_RECORDS)
        old_pin = file_set_snapshot(fixture.pin)
        code, output = fixture.callback("upgrade")
        require(code != 0, f"injected {failure} failure was reported successful: {output[-1600:]}")
        require((fixture.var / "pip-mirror").read_bytes() == (initial_mirror + "\n").encode(),
                f"{failure} failure replaced the original mirror")
        require(not (fixture.var / "pip-mirror-1.8.0").exists(),
                f"{failure} failure prematurely completed the migration")
        fixture.manager_identity()
        if failure == "preflight":
            require("哈希不匹配" in output, f"payload preflight failure was not reached: {output[-1600:]}")
            require(fixture.control_status()["seq"] == 0, "preflight failure submitted a runtime install")
            require(not (fixture.control / "bootstrap-argv").exists(), "preflight failure ran bootstrap")
        else:
            task = fixture.wait_task()
            require(task["seq"] == 1 and task["phase"] == "failed" and not task["recovery_required"],
                    f"{failure} failure did not safely roll back: {task}")
            witness = "bootstrap-attempts" if failure == "bootstrap" else "pip-attempts"
            require((fixture.control / witness).is_file(), f"{failure} injection was not reached")
            if failure == "bootstrap":
                require(not (fixture.control / "pip-started").exists(), "failed bootstrap reached package install")
        require_same_file_set(old_runtime, file_set_snapshot(fixture.venv, NATIVE_RUNTIME_RECORDS),
                              f"{failure} changed old runtime")
        require_same_file_set(old_pin, file_set_snapshot(fixture.pin), f"{failure} changed old pin")
        if failure != "preflight":
            fixture.start_after_stopped_upgrade()
        require_upgrade_data_preserved(fixture, before)
        # Rollback must leave the original native runtime usable, not just a marker.
        code, output = fixture.command([str(fixture.binary), "service", "stop"])
        require(code == 0, f"post-failure stop failed: {output[-800:]}")
        fixture.env["SUPERVISOR_AUTOSTART"] = "1"
        fixture.start_manager(expect_kernel=True)
        require_upgrade_data_preserved(fixture, before)


def case_legacy_upgrade_without_exact_pin(parent, hashes, raw_pin):
    label = "missing" if raw_pin is None else raw_pin.decode().strip().replace(":", "-")
    with legacy_upgrade_fixture(parent, "legacy-upgrade-no-exact-" + label, hashes) as fixture:
        sample = LEGACY_UPGRADE_SAMPLES[0]
        seed_legacy_runtime(fixture, sample, bad_import=True)
        seed_legacy_user_data(fixture, sample[3])
        if raw_pin is None:
            fixture.pin.unlink()
        else:
            fixture.pin.write_bytes(raw_pin)
        before = upgrade_data_snapshot(fixture)
        old_runtime = file_set_snapshot(fixture.venv, NATIVE_RUNTIME_RECORDS)
        code, output = fixture.callback("upgrade")
        require(code != 0 and "拒绝" in output, f"invalid pin did not fail closed: {output[-1600:]}")
        fixture.manager_identity()
        require(fixture.control_status()["seq"] == 0, "invalid pin submitted a guessed install")
        require(not (fixture.control / "pip-started").exists(), "invalid pin invoked package installer")
        require(not list(fixture.home.glob(".venv.staging.*")), "invalid pin prepared a guessed runtime")
        require(fixture.pin.read_bytes() == raw_pin if raw_pin is not None else not fixture.pin.exists(),
                "invalid pin was replaced with a guessed version")
        require_same_file_set(old_runtime, file_set_snapshot(fixture.venv, NATIVE_RUNTIME_RECORDS),
                              "invalid pin changed runtime")
        require_upgrade_data_preserved(fixture, before)


def main():
    global CASE_FILTER, CASE_COUNT
    parser = argparse.ArgumentParser(description="Isolated native platform callback regression")
    parser.add_argument("--filter", default="", help="run cases whose name contains this text")
    parser.add_argument("--shell-contract-only", action="store_true",
                        help="check thin callbacks without starting or requiring native binaries")
    args = parser.parse_args()
    CASE_FILTER, CASE_COUNT = args.filter, 0
    try:
        if args.shell_contract_only:
            require(not args.filter, "--filter cannot be combined with --shell-contract-only")
            validate_shell_contracts()
            print("test-platform-callbacks: shell contracts passed (native scenarios not run)")
            return 0
        hashes = validate_inputs()
    except Exception as error:
        print(f"[FAIL ] platform callback input validation: {error}")
        return 1
    with tempfile.TemporaryDirectory(prefix="qpc-") as temporary:
        parent = Path(temporary)
        manifest = parent / "binary-sources.sha256"
        manifest.write_text(f"{hashes['supervisor']}  {SUPERVISOR_SOURCE}\n"
                            f"{hashes['runtime']}  {RUNTIME_SOURCE}\n")
        failures = []
        for action in ('upgrade', 'install'):
            run_case(f'{action} refuses unsafe existing var before stopping or writing',
                     lambda action=action: case_unsafe_existing_var(parent, hashes, action), failures)
        for sample in LEGACY_UPGRADE_SAMPLES:
            run_case(f"legacy-upgrade {sample[0]} healthy keep preserves all user data and modes",
                     lambda sample=sample: case_legacy_upgrade_keep(parent, hashes, sample), failures)
            run_case(f"legacy-upgrade {sample[0]} exact {sample[1]} rebuild preserves all user data and modes",
                     lambda sample=sample: case_legacy_upgrade_exact(parent, hashes, sample), failures)
        for failure in ("preflight", "bootstrap", "network"):
            run_case(f"legacy-upgrade {failure} failure rolls back runtime with zero data loss",
                     lambda failure=failure: case_legacy_upgrade_failure(parent, hashes, failure), failures)
        for raw_pin in (None, b"latest\n", b"beta\n", b"Version: >=2.2\n"):
            run_case(f"legacy-upgrade rejects non-exact pin {raw_pin!r} without guessing latest",
                     lambda raw_pin=raw_pin: case_legacy_upgrade_without_exact_pin(parent, hashes, raw_pin), failures)
        for action in ("upgrade", "uninstall"):
            run_case(f"{action} callback never executes the legacy var helper",
                     lambda action=action: case_legacy_var_helper_is_never_executed(
                         parent, hashes, action), failures)
        run_case("empty shell install does not create a venv or run pip",
                 lambda: case_empty_shell(parent, hashes), failures)
        for retained in (False, True):
            run_case(f"install wizard hands service over to main start (retained={retained})",
                     lambda retained=retained: case_install_wizard_handoff(parent, hashes, retained), failures)
        run_case("install wizard project directory is merged into the default Agent",
                 lambda: case_install_wizard_project_dir(parent, hashes), failures)
        run_case("install wizard project directory is applied by the first kernel deployment",
                 lambda: case_install_wizard_project_dir_first_deploy(parent, hashes), failures)
        run_case("install wizard selection survives an empty shell upgrade",
                 lambda: case_install_wizard_during_upgrade(parent, hashes), failures)
        for mode in ("granted", "outside", "absent", "readonly", "revoked", "late-acl"):
            run_case(f"install wizard user folder {mode} through first deployment",
                     lambda mode=mode: case_install_wizard_user_directory(parent, hashes, mode), failures)
        run_case("legacy platform upgrade preserves a rapid restart for main start",
                 lambda: case_legacy_platform_upgrade_handoff(parent, hashes), failures)
        run_case("platform upgrade hands the verified runtime over to main start",
                 lambda: case_platform_upgrade_handoff(parent, hashes), failures)
        run_case("empty shell upgrade keeps the shell usable without installing a kernel",
                 lambda: case_empty_shell_upgrade(parent, hashes), failures)
        run_case("lifecycle lock uses writable var when its parent is read-only",
                 lambda: case_lifecycle_lock_with_read_only_parent(parent, hashes), failures)
        run_case("removed target and absent cmd supervisor return 127",
                 lambda: case_removed_target_without_helper_is_127(parent, hashes), failures)
        run_case("upgrade-init runs the candidate supervisor without staging a helper",
                 lambda: case_upgrade_init_prefers_candidate_supervisor(parent, hashes), failures)
        run_case("legacy target upgrade-init does not stage a callback helper",
                 lambda: case_legacy_upgrade_init_does_not_stage_callback_helper(parent, hashes), failures)
        run_case("cross-version upgrade without callback helper enters Rust and fails closed on unavailable target",
                 lambda: case_cross_version_upgrade_uses_candidate_helper(parent, hashes), failures)
        run_case("cross-version uninstall without callback helper uses sibling Rust helper",
                 lambda: case_cross_version_uninstall_uses_candidate_helper(parent, hashes), failures)
        run_case("installed helper starts only the packaged target supervisor",
                 lambda: case_installed_helper_starts_only_target_manager(parent, hashes), failures)
        run_case("cmd/main starts only target/bin and outer helper recognizes that manager",
                 lambda: case_cmd_main_starts_installed_target_manager(parent, hashes), failures)
        run_case("outer helper refuses to start a non-executable target",
                 lambda: case_start_fails_closed_without_executable_target(parent, hashes), failures)
        run_case("outer helper refuses to start when target/bin is missing",
                 lambda: case_start_fails_closed_without_target_binary(parent, hashes), failures)
        run_case("platform configure reports output from a supervisor that exits before readiness",
                 lambda: case_early_supervisor_exit_reports_new_log_output(parent, hashes), failures)
        run_case("unpinned supervisor port ignores stale file and binds a dynamic loopback port",
                 lambda: case_supervisor_port_conflict_uses_actual_dynamic_port(parent, hashes), failures)
        run_case("explicit SUPERVISOR_PORT binds strictly and never falls back",
                 lambda: case_explicit_supervisor_port_is_strictly_bound(parent, hashes), failures)
        run_case("invalid SUPERVISOR_PORT fails closed and SUPERVISOR_PORT=0 binds dynamically",
                 lambda: case_invalid_supervisor_port_fails_closed_and_zero_is_dynamic(parent, hashes), failures)
        run_case("TRIM_SERVICE_PORT=18091 is ignored for kernel loopback port",
                 lambda: case_trim_service_port_18091_is_ignored_for_kernel(parent, hashes), failures)
        run_case("legacy unproven 18091 kernel preference self-heals and config_init stays clean",
                 lambda: case_legacy_18091_preference_self_heals_and_config_init_clean(parent, hashes), failures)
        run_case("explicit fixed kernel preference survives missing wizard_port and occupied fallback is disclosed",
                 lambda: case_explicit_fixed_kernel_port_survives_and_occupied_falls_back(parent, hashes), failures)
        run_case("upgrade ignores injected install-wizard port/log level while fresh install wizard applies them",
                 lambda: case_upgrade_ignores_injected_install_wizard_port_and_log_level(parent, hashes), failures)
        run_case("occupied kernel port uses and reports a dynamic loopback port",
                 lambda: case_kernel_port_conflict_uses_actual_dynamic_port(parent, hashes), failures)
        run_case("automatic kernel port uses and reports an actual loopback port",
                 lambda: case_kernel_auto_port_uses_actual_dynamic_port(parent, hashes), failures)
        for occupied in (False, True):
            run_case(f"kernel install health follows allocated port (occupied={occupied})",
                     lambda occupied=occupied: case_kernel_install_uses_actual_port(parent, hashes, occupied), failures)
        run_case("outer helper stops a verified running target after its execute bit is removed",
                 lambda: case_stop_running_target_without_execute_bit(parent, hashes), failures)
        run_case("persistent budget for rapid platform starts",
                 lambda: case_autostart_budget(parent, hashes), failures)
        run_case("persistent budget for repeated automatic repairs",
                 lambda: case_repair_budget(parent, hashes), failures)
        run_case("pressure guard reclaims live logs across manager interruption",
                 lambda: case_runtime_log_pressure(parent, hashes), failures)
        run_case("pressure guard preserves running kernel on uncertain version probe",
                 lambda: case_uncertain_live_probe(parent, hashes), failures)
        run_case("startup protection after interruption",
                 lambda: case_interrupted_start(parent, hashes), failures)
        run_case("startup protection across matching patch upgrade callbacks",
                 lambda: case_upgrade_launches(parent, hashes, current=True), failures)
        run_case("startup protection across both upgrade callbacks",
                 lambda: case_upgrade_launches(parent, hashes), failures)
        run_case("healthy upgrade preserves version, init count and pip count",
                 lambda: case_healthy_upgrade(parent, hashes), failures)
        run_case("upgrade safety uncertain probe prevents reinstall",
                 lambda: case_uncertain_probe_blocks_repair(parent, hashes), failures)
        for mode in ("exit", "light", "signal"):
            run_case(f"upgrade safety readiness {mode}",
                     lambda mode=mode: case_upgrade_readiness(parent, hashes, mode), failures)
        run_case("upgrade safety oversize cache blocks install",
                 lambda: case_large_cache(parent, hashes), failures)
        run_case("upgrade safety wizard clears stale registration before legacy stop",
                 lambda: case_upgrade_init_stale_pid(parent, hashes), failures)
        run_case("upgrade safety stale PID reused by an unrelated process",
                 lambda: case_reused_manager_pid(parent, hashes), failures)
        run_case("upgrade keep preserves the exact runtime without installing",
                 lambda: case_upgrade_preserves_runtime(parent, hashes), failures)
        run_case("running bad-import runtime matching the pin survives install callback",
                 lambda: case_running_bad_import_matching_pin_is_kept(parent, hashes), failures)
        run_case("running bad-import runtime with wrong version is repaired",
                 lambda: case_running_bad_import_wrong_version_repairs(parent, hashes), failures)
        run_case("stopped bad-import repair honors exact pin and commits fresh staging",
                 lambda: case_exact_repair(parent, hashes), failures)
        run_case("upgrade without a pin fails without invoking pip",
                 lambda: case_missing_pin(parent, hashes), failures)
        for marker in ("config", "workspaces"):
            run_case(f"existing {marker} prevents reinitialization",
                     lambda marker=marker: case_existing_data_skips_init(parent, hashes, marker), failures)
        for action in ("install", "uninstall"):
            run_case(f"{action} stops a matching supervisor after registration and runtime history are absent",
                     lambda action=action: case_orphaned_supervisor_without_registration(parent, hashes, action), failures)
        run_case("uninstall after manager SIGKILL reaps the orphaned kernel before deletion",
                 lambda: case_uninstall_reaps_orphaned_kernel_after_manager_sigkill(parent, hashes), failures)
        for choice in ("keep", "remove", "unknown"):
            run_case(f"uninstall {choice} preserves only its permitted deletion scope",
                     lambda choice=choice: case_uninstall(parent, hashes, choice), failures)
        for choice in ("keep", "remove"):
            run_case(f"real fnOS roots uninstall {choice} with the exact deletion scope",
                     lambda choice=choice: case_fnos_layout_uninstall(parent, hashes, choice), failures)
        run_case("keep-reinstall restores the pinned runtime, custom source and user data after upgrade",
                 lambda: case_keep_reinstall(parent, hashes), failures)
        run_case("real fnOS roots pass the formal upgrade callback",
                 lambda: case_fnos_layout_upgrade_callback(parent, hashes), failures)
        run_case("candidate upgrade readiness verifies the target instead of the download executable",
                 lambda: case_candidate_upgrade_readiness_uses_target_identity(parent, hashes), failures)
        run_case("wrong fnOS package root is rejected before deletion",
                 lambda: case_fnos_layout_rejects_wrong_root(parent, hashes), failures)
        run_case("unavailable private UDS fails without offline fallback",
                 lambda: case_uds_failure(parent, hashes), failures)
        run_case("failed native install task returns nonzero and rolls back",
                 lambda: case_task_failure(parent, hashes), failures)
        if CASE_COUNT == 0:
            print(f"[FAIL ] no platform callback scenarios match --filter {CASE_FILTER!r}")
            return 1
        if failures:
            print(f"test-platform-callbacks: {len(failures)} of {CASE_COUNT} scenario(s) failed")
            return 1
    print(f"test-platform-callbacks: {CASE_COUNT} scenario(s) passed")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
