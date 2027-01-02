#!/usr/bin/env python3
import base64
import hashlib
import json
import os
from pathlib import Path
import shutil
import signal
import socket
import ssl
import subprocess
import sys
import tempfile
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.error import HTTPError, URLError
from urllib.parse import quote, urlsplit
import urllib.request
import zipfile

from fixture_env import fixture_env

ROOT = Path(__file__).resolve().parent.parent
BIN = Path(os.environ.get("QWENPAW_TEST_SUP_BIN", ROOT / "supervisor/target/release/qwenpaw-supervisor")).resolve()
TOKEN = "runtime_contract_test_token_12345678901234567890"
VERSIONS = ("1.0.0", "2.0.0", "3.0.0", "4.0.0")
PIP_WHEEL_NAME = "pip-26.2.2-py3-none-any.whl"
PIP_WHEEL_URL = (
    "https://files.pythonhosted.org/packages/3f/06/"
    "3e4420302363fbb71be3c7f35ce042f54bfca330e3e66b3a2e3c4cca579f/"
    + PIP_WHEEL_NAME
)
PIP_WHEEL_SHA256 = "fd7f4dfa8190e014013b9f08f3e973f4e4c26ffd179a204895533a7254813a70"
FAILURES = []


def check(condition, message):
    if condition:
        print(f"[PASS] {message}", flush=True)
    else:
        print(f"[FAIL] {message}", flush=True)
        FAILURES.append(message)


def test_environment(root):
    env = fixture_env()
    for key in list(env):
        lower = key.lower()
        if key.startswith("PIP_") or key.startswith("PYTHON") or lower.endswith("_proxy"):
            env.pop(key, None)
    env.update(
        {
            "HOME": str(root / "runner-home"),
            "TMPDIR": str(root / "tmp"),
            "XDG_CACHE_HOME": str(root / "cache"),
            "PIP_CONFIG_FILE": os.devnull,
            "PIP_DISABLE_PIP_VERSION_CHECK": "1",
            "PIP_NO_CACHE_DIR": "1",
            "PIP_NO_INPUT": "1",
            "PYTHONNOUSERSITE": "1",
            "NO_PROXY": "*",
            "no_proxy": "*",
        }
    )
    ca_bundle = root / "tls-ca-bundle.pem"
    if ca_bundle.is_file():
        env["SSL_CERT_FILE"] = str(ca_bundle)
        env["PIP_CERT"] = str(ca_bundle)
    for name in ("HOME", "TMPDIR", "XDG_CACHE_HOME"):
        Path(env[name]).mkdir(parents=True, exist_ok=True)
    return env


def run_process(argv, *, env, cwd, timeout=30, stdin_text=None):
    input_options = {"stdin": subprocess.DEVNULL} if stdin_text is None else {"input": stdin_text}
    return subprocess.run(
        [str(part) for part in argv],
        cwd=cwd,
        env=env,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        timeout=timeout,
        check=False,
        **input_options,
    )


def create_wheel(wheel_dir, distribution, version, files, entry_points=None):
    normalized = distribution.replace("-", "_")
    dist_info = f"{normalized}-{version}.dist-info"
    contents = dict(files)
    contents[f"{dist_info}/METADATA"] = (
        "Metadata-Version: 2.1\n"
        f"Name: {distribution}\n"
        f"Version: {version}\n"
        "Requires-Python: >=3.8\n\n"
    ).encode()
    contents[f"{dist_info}/WHEEL"] = (
        "Wheel-Version: 1.0\n"
        "Generator: qwenpaw-runtime-venv-contract\n"
        "Root-Is-Purelib: true\n"
        "Tag: py3-none-any\n\n"
    ).encode()
    if entry_points:
        contents[f"{dist_info}/entry_points.txt"] = entry_points.encode()

    record_name = f"{dist_info}/RECORD"
    record = []
    for name, data in sorted(contents.items()):
        digest = base64.urlsafe_b64encode(hashlib.sha256(data).digest()).decode().rstrip("=")
        record.append(f"{name},sha256={digest},{len(data)}\n")
    record.append(f"{record_name},,\n")
    contents[record_name] = "".join(record).encode()

    filename = f"{normalized}-{version}-py3-none-any.whl"
    wheel_path = wheel_dir / filename
    with zipfile.ZipFile(wheel_path, "w", compression=zipfile.ZIP_DEFLATED) as archive:
        for name, data in sorted(contents.items()):
            member = zipfile.ZipInfo(name, date_time=(1980, 1, 1, 0, 0, 0))
            member.compress_type = zipfile.ZIP_DEFLATED
            member.external_attr = 0o644 << 16
            archive.writestr(member, data)
    return wheel_path


def make_qwenpaw_wheels(wheel_dir):
    built = {}
    for version in VERSIONS:
        package = {
            "qwenpaw/__init__.py": f"__version__ = {version!r}\n".encode(),
            "qwenpaw/cli.py": (
                "import json\n"
                "import sys\n"
                "import qwenpaw\n"
                "\n"
                "def main():\n"
                "    if sys.argv[1:] != ['--contract-probe']:\n"
                "        return 2\n"
                "    print(json.dumps({'version': qwenpaw.__version__, 'prefix': sys.prefix, 'module': qwenpaw.__file__}))\n"
                "    return 0\n"
            ).encode(),
            "qwenpaw/__main__.py": (
                "import argparse\n"
                "import json\n"
                "import os\n"
                "import sys\n"
                "from pathlib import Path\n"
                "from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer\n"
                "import qwenpaw\n"
                "\n"
                "if any(k.startswith(('TRIM_', 'wizard_')) for k in os.environ):\n"
                "    raise SystemExit('fnOS callback environment reached qwenpaw CLI')\n"
                "if any(k in os.environ for k in ('VIRTUAL_ENV', 'PYTHONHOME', 'PYTHONPATH')):\n"
                "    raise SystemExit('outer Python environment reached qwenpaw CLI')\n"
                "if sys.argv[1:] == ['init', '--defaults']:\n"
                "    if sys.stdin.read().strip() != 'Yes':\n"
                "        raise SystemExit(24)\n"
                "    working_dir = Path(os.environ['QWENPAW_WORKING_DIR'])\n"
                "    working_dir.mkdir(parents=True, exist_ok=True)\n"
                "    count_path = working_dir / '.runtime-contract-init-count'\n"
                "    count = int(count_path.read_text()) if count_path.exists() else 0\n"
                "    count_path.write_text(f'{count + 1}\\n')\n"
                "    config_path = working_dir / 'config.json'\n"
                "    workspaces_path = working_dir / 'workspaces'\n"
                "    if os.path.lexists(config_path) or os.path.lexists(workspaces_path):\n"
                "        raise SystemExit(25)\n"
                "    with config_path.open('x') as config:\n"
                "        config.write(json.dumps({'initialized': True}) + '\\n')\n"
                "    raise SystemExit(0)\n"
                "\n"
                "parser = argparse.ArgumentParser()\n"
                "subparsers = parser.add_subparsers(dest='command', required=True)\n"
                "app = subparsers.add_parser('app')\n"
                "app.add_argument('--host', required=True)\n"
                "app.add_argument('--port', required=True, type=int)\n"
                "app.add_argument('--log-level', required=True)\n"
                "args = parser.parse_args()\n"
                "if qwenpaw.__version__ == '3.0.0':\n"
                "    print('contract: qwenpaw 3.0.0 app startup failure', file=sys.stderr)\n"
                "    raise SystemExit(23)\n"
                "if qwenpaw.__version__ == '4.0.0':\n"
                "    import time\n"
                "    print('contract: qwenpaw 4.0.0 app stays alive without serving http', file=sys.stderr, flush=True)\n"
                "    time.sleep(3600)\n"
                "\n"
                "class Handler(BaseHTTPRequestHandler):\n"
                "    def do_GET(self):\n"
                "        if self.path not in ('/api/version', '/app/qwenpaw/web/api/version'):\n"
                "            self.send_error(404)\n"
                "            return\n"
                "        payload = json.dumps({'version': qwenpaw.__version__, 'fnos_core_ready': True, 'prefix': sys.prefix, 'module': qwenpaw.__file__}).encode()\n"
                "        self.send_response(200)\n"
                "        self.send_header('Content-Type', 'application/json')\n"
                "        self.send_header('Content-Length', str(len(payload)))\n"
                "        self.end_headers()\n"
                "        self.wfile.write(payload)\n"
                "    def log_message(self, *_args):\n"
                "        pass\n"
                "\n"
                "ThreadingHTTPServer((args.host, args.port), Handler).serve_forever()\n"
            ).encode(),
        }
        package["qwenpaw/console/index.html"] = b"official-console\n"
        wheel = create_wheel(
            wheel_dir,
            "qwenpaw",
            version,
            package,
            "[console_scripts]\nqwenpaw-contract = qwenpaw.cli:main\n",
        )
        built[version] = wheel
    return built


def create_probe_wheel(wheel_dir):
    return create_wheel(
        wheel_dir,
        "runtime-contract-probe",
        "1.0.0",
        {"runtime_contract_probe/__init__.py": b"VALUE = 'local-pip-operation-ok'\n"},
    )


def create_uv_test_adapter_wheel(wheel_dir):
    adapter = (
        "import os\n"
        "from pathlib import Path\n"
        "import subprocess\n"
        "import sys\n"
        "from urllib.parse import urlsplit\n"
        "\n"
        "def reject(reason):\n"
        "    print(f'local uv test adapter rejected invocation: {reason}', file=sys.stderr)\n"
        "    return 2\n"
        "\n"
        "def main():\n"
        "    if any(k.startswith(('TRIM_', 'wizard_')) for k in os.environ):\n"
        "        raise SystemExit('fnOS callback environment reached uv')\n"
        "    if any(k in os.environ for k in ('VIRTUAL_ENV', 'PYTHONHOME', 'PYTHONPATH')):\n"
        "        raise SystemExit('outer Python environment reached uv')\n"
        "    args = sys.argv[1:]\n"
        "    locked = len(args) == 8 and args[3:5] == ['--require-hashes', '--requirement'] and args[6] == '--python'\n"
        "    unlocked = len(args) == 6 and args[4] == '--python'\n"
        "    if args[:3] != ['pip', 'install', '--upgrade'] or not (locked or unlocked):\n"
        "        return reject(f'unexpected argv {args!r}')\n"
        "    if locked and not Path(args[5]).is_file():\n"
        "        return reject('requirements lock is not a readable file')\n"
        "    requirement = Path(args[5]).read_text().split()[0] if locked else args[3]\n"
        "    prefix = 'qwenpaw=='\n"
        f"    if not requirement.startswith(prefix) or requirement[len(prefix):] not in {VERSIONS!r}:\n"
        "        return reject(f'unexpected requirement {requirement!r}')\n"
        "    python = str(Path(sys.prefix) / 'bin' / 'python3')\n"
        "    if args[7 if locked else 5] != python or not Path(python).is_file():\n"
        "        return reject(f'--python must target this venv: {python!r}')\n"
        "    if str(Path(sys.argv[0]).absolute()) != str(Path(sys.prefix) / 'bin' / 'uv'):\n"
        "        return reject('uv executable is not installed in this venv')\n"
        "    index = os.environ.get('UV_DEFAULT_INDEX', '')\n"
        "    try:\n"
        "        parsed = urlsplit(index)\n"
        "        local_index = (parsed.scheme == 'https' and parsed.hostname == 'localhost'\n"
        "                       and parsed.port is not None and parsed.path == '/simple'\n"
        "                       and not parsed.username and not parsed.password\n"
        "                       and not parsed.query and not parsed.fragment)\n"
        "    except ValueError:\n"
        "        local_index = False\n"
        "    if not local_index or index != os.environ.get('QWENPAW_CONTRACT_INDEX'):\n"
        "        return reject(f'UV_DEFAULT_INDEX must be the localhost test index, got {index!r}')\n"
        "    print('local uv test adapter: installing via venv pip and localhost index', flush=True)\n"
        "    command = [\n"
        "        python, '-m', 'pip', 'install', '--upgrade',\n"
        "        '--disable-pip-version-check', '--no-cache-dir', '--no-input',\n"
        "        '--no-deps', '--only-binary=:all:', '--index-url', index,\n"
        "    ]\n"
        "    if locked:\n"
        "        command.extend(['--require-hashes', '--requirement', args[5]])\n"
        "    else:\n"
        "        command.append(requirement)\n"
        "    return subprocess.run(command, check=False).returncode\n"
    )
    return create_wheel(
        wheel_dir,
        "uv",
        "0.0.0",
        {"runtime_contract_uv_adapter.py": adapter.encode()},
        "[console_scripts]\nuv = runtime_contract_uv_adapter:main\n",
    )


def prepare_pip_wheel(wheel_dir):
    supplied = os.environ.get("QWENPAW_TEST_PIP_WHEEL")
    if supplied:
        source = Path(supplied).resolve()
        payload = source.read_bytes()
        origin = str(source)
    else:
        with urllib.request.urlopen(PIP_WHEEL_URL, timeout=60) as response:
            payload = response.read()
        origin = PIP_WHEEL_URL
    digest = hashlib.sha256(payload).hexdigest()
    if digest != PIP_WHEEL_SHA256:
        raise RuntimeError(
            f"pip wheel SHA256 mismatch from {origin}: expected {PIP_WHEEL_SHA256}, got {digest}"
        )
    wheel = wheel_dir / PIP_WHEEL_NAME
    wheel.write_bytes(payload)
    print(f"REAL_PIP_WHEEL_SOURCE={origin}", flush=True)
    print(f"REAL_PIP_WHEEL_SHA256={digest} {wheel.name}", flush=True)
    return wheel


def create_bootstrap_patch(root, uv_wheel, pip_wheel):
    version = (ROOT / "patches/verified-version").read_text(encoding="ascii").strip()
    patch = root / "bootstrap-patch"
    app = patch / "payload/app"
    app.mkdir(parents=True)
    bootstrap = app / "bootstrap.lock"
    bootstrap.write_text(
        f"pip==26.2.2 \\\n    --hash=sha256:{hashlib.sha256(pip_wheel.read_bytes()).hexdigest()}\n"
        f"uv==0.0.0 \\\n    --hash=sha256:{hashlib.sha256(uv_wheel.read_bytes()).hexdigest()}\n"
    )
    requirements = app / "requirements.lock"
    shutil.copy2(ROOT / "patches" / f"qwenpaw-{version}-base-path/payload/app/requirements.lock", requirements)
    manifest = {
        "schema_version": 1,
        "base_version": version,
        "console_complete": False,
        "files": [
            {"path": "app/bootstrap.lock", "original_sha256": None, "sha256": hashlib.sha256(bootstrap.read_bytes()).hexdigest()},
            {"path": "app/requirements.lock", "original_sha256": None, "sha256": hashlib.sha256(requirements.read_bytes()).hexdigest()},
        ],
        "delete_files": [],
    }
    (patch / "manifest.json").write_text(json.dumps(manifest))
    return patch


class SimpleIndexHandler(BaseHTTPRequestHandler):
    wheel_dir = None
    versions = ()
    uv_wheel = None
    pip_wheel = None
    requests = []
    requests_lock = threading.Lock()

    def _record_request(self):
        with self.requests_lock:
            self.requests.append((self.client_address[0], self.command, self.path, self.headers.get("Host", "")))

    def _respond(self, send_body):
        self._record_request()
        path = urlsplit(self.path).path
        if not self.path.startswith("/"):
            self.send_error(403)
            return

        if path == "/simple/qwenpaw/":
            filenames = [f"qwenpaw-{version}-py3-none-any.whl" for version in self.versions]
        elif path == "/simple/uv/":
            filenames = [self.uv_wheel.name]
        elif path == "/simple/pip/":
            filenames = [self.pip_wheel.name]
        elif path.startswith("/packages/"):
            filename = path.removeprefix("/packages/")
            if Path(filename).name != filename:
                self.send_error(400)
                return
            wheel_path = self.wheel_dir / filename
            if not wheel_path.is_file():
                self.send_error(404)
                return
            body = wheel_path.read_bytes()
            content_type = "application/octet-stream"
        else:
            self.send_error(404)
            return

        if path.startswith("/simple/"):
            port = self.server.server_address[1]
            links = "".join(
                f'<a href="https://localhost:{port}/packages/{quote(filename)}">'
                f"{filename}</a><br>\n"
                for filename in filenames
            )
            body = f"<!doctype html><html><body>{links}</body></html>".encode()
            content_type = "text/html; charset=utf-8"

        self.send_response(200)
        self.send_header("Content-Type", content_type)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        if send_body:
            self.wfile.write(body)

    def do_GET(self):
        self._respond(True)

    def do_HEAD(self):
        self._respond(False)

    def do_CONNECT(self):
        self._record_request()
        self.send_error(403)

    def log_message(self, *_args):
        pass


def prepare_tls_material(root):
    certificate = root / "tls-cert.pem"
    private_key = root / "tls-key.pem"
    result = subprocess.run(
        [
            "openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes",
            "-days", "1", "-subj", "/CN=localhost",
            "-addext", "subjectAltName=DNS:localhost,IP:127.0.0.1",
            "-addext", "basicConstraints=critical,CA:FALSE",
            "-keyout", private_key, "-out", certificate,
        ],
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        timeout=30,
        check=False,
    )
    if result.returncode != 0:
        raise RuntimeError(f"cannot create local TLS fixture: {result.stderr}")
    bundle = root / "tls-ca-bundle.pem"
    bundle.write_bytes(Path("/etc/ssl/certs/ca-certificates.crt").read_bytes() + certificate.read_bytes())
    return certificate, private_key, bundle


def start_simple_index(wheel_dir, versions, uv_wheel, pip_wheel, certificate, private_key):
    handler = type(
        "LocalSimpleIndexHandler",
        (SimpleIndexHandler,),
        {
            "wheel_dir": wheel_dir,
            "versions": versions,
            "uv_wheel": uv_wheel,
            "pip_wheel": pip_wheel,
            "requests": [],
            "requests_lock": threading.Lock(),
        },
    )
    server = ThreadingHTTPServer(("127.0.0.1", 0), handler)
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.load_cert_chain(certificate, private_key)
    server.socket = context.wrap_socket(server.socket, server_side=True)
    server.daemon_threads = True
    thread = threading.Thread(target=server.serve_forever, name="local-simple-index", daemon=True)
    thread.start()
    return server, thread, f"https://localhost:{server.server_address[1]}/simple"


def free_port(excluded=()):
    for _ in range(100):
        with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as sock:
            sock.bind(("127.0.0.1", 0))
            port = sock.getsockname()[1]
        if port not in excluded and port not in (19090, 19091):
            return port
    raise RuntimeError("unable to allocate a loopback test port")


def http_json(url, *, token, method="GET", body=None, timeout=5):
    data = None if body is None else json.dumps(body).encode()
    headers = {"X-Supervisor-Token": token}
    if data is not None:
        headers["Content-Type"] = "application/json"
    request = urllib.request.Request(url, data=data, headers=headers, method=method)
    try:
        response = urllib.request.urlopen(request, timeout=timeout)
    except HTTPError as error:
        response = error
    with response:
        payload = response.read()
        try:
            parsed = json.loads(payload) if payload else None
        except (json.JSONDecodeError, UnicodeDecodeError):
            parsed = None
        return response.status, parsed, payload.decode("utf-8", "replace")


def read_process_identity(pid):
    try:
        stat_text = Path(f"/proc/{pid}/stat").read_text()
        fields = stat_text[stat_text.rfind(")") + 2 :].split()
        if len(fields) < 20:
            return None
        executable = os.stat(f"/proc/{pid}/exe")
        cmdline = Path(f"/proc/{pid}/cmdline").read_bytes().split(b"\0")
        environ = Path(f"/proc/{pid}/environ").read_bytes().split(b"\0")
        return {
            "pid": pid,
            "starttime": int(fields[19]),
            "state": fields[0],
            "device": executable.st_dev,
            "inode": executable.st_ino,
            "cmdline": cmdline,
            "environ": set(environ),
        }
    except (OSError, ValueError, IndexError):
        return None


def process_identity_matches(process, identity):
    current = read_process_identity(process.pid)
    return bool(
        current
        and current["state"] not in ("Z", "X")
        and current["starttime"] == identity["starttime"]
        and (current["device"], current["inode"]) == (identity["device"], identity["inode"])
        and current["cmdline"]
        and process.args[-1] == str(BIN)
        and current["cmdline"] == [os.fsencode(arg) for arg in process.args] + [b""]
    )


def supervisor_identity_matches(process, identity, env):
    current = read_process_identity(process.pid)
    return bool(
        process_identity_matches(process, identity)
        and current
        and f"TRIM_PKGHOME={env['TRIM_PKGHOME']}".encode() in current["environ"]
        and f"TRIM_PKGVAR={env['TRIM_PKGVAR']}".encode() in current["environ"]
    )


def signal_owned_supervisor(process, identity, env, signum):
    if process.poll() is not None:
        return False
    if not process_identity_matches(process, identity):
        raise RuntimeError(f"supervisor PID {process.pid} identity changed; refusing to signal")
    if hasattr(os, "pidfd_open") and hasattr(signal, "pidfd_send_signal"):
        pidfd = os.pidfd_open(process.pid)
        try:
            if not process_identity_matches(process, identity):
                raise RuntimeError(f"supervisor PID {process.pid} identity changed before pidfd signal")
            signal.pidfd_send_signal(pidfd, signum)
        finally:
            os.close(pidfd)
    elif signum == signal.SIGTERM:
        process.terminate()
    else:
        process.kill()
    return True


def wait_for(predicate, *, timeout, description, process=None, log_path=None):
    deadline = time.monotonic() + timeout
    last_error = None
    while time.monotonic() < deadline:
        if process is not None and process.poll() is not None:
            detail = log_path.read_text(errors="replace") if log_path and log_path.exists() else ""
            raise RuntimeError(f"supervisor exited with {process.returncode} while {description}\n{detail}")
        try:
            result = predicate()
            if result:
                return result
        except (OSError, URLError, TimeoutError) as error:
            last_error = error
        time.sleep(0.1)
    detail = log_path.read_text(errors="replace") if log_path and log_path.exists() else ""
    suffix = f"; last request error: {last_error}" if last_error else ""
    raise TimeoutError(f"timed out {description}{suffix}\n{detail}")


def create_trim_fixture(root, system_python, index_url, supervisor_port, kernel_port):
    trim = root / "trim"
    paths = {
        "home": trim / "home",
        "var": trim / "var",
        "etc": trim / "etc",
        "appdest": trim / "appdest",
        "share": trim / "share",
    }
    for path in paths.values():
        path.mkdir(parents=True, exist_ok=True)
    (paths["var"] / "supervisor-token").write_text(TOKEN)
    (paths["var"] / "service_port").write_text(f"{kernel_port}\n")
    (paths["var"] / "qwenpaw-log-level").write_text("info\n")
    ui = paths["appdest"] / "ui"
    ui.mkdir()
    (ui / "config").write_text(
        json.dumps(
            {
                ".url": {
                    "qwenpaw.main": {"port": str(kernel_port), "noDisplay": True},
                    "qwenpaw.console": {"type": "iframe", "port": "15666"},
                }
            }
        )
        + "\n"
    )
    (paths["share"] / ".qwenpaw").mkdir()

    env = test_environment(root)
    proxy_url = f"http://{urlsplit(index_url).netloc}"
    env.update(
        {
            "PIP_RETRIES": "0",
            "PATH": "/usr/local/bin:/usr/bin:/bin",
            "HTTP_PROXY": proxy_url,
            "http_proxy": proxy_url,
            "HTTPS_PROXY": proxy_url,
            "https_proxy": proxy_url,
            "NO_PROXY": "localhost,127.0.0.1",
            "no_proxy": "localhost,127.0.0.1",
            "TRIM_PKGHOME": str(paths["home"]),
            "TRIM_PKGVAR": str(paths["var"]),
            "TRIM_PKGETC": str(paths["etc"]),
            "TRIM_APPDEST": str(paths["appdest"]),
            "TRIM_DATA_SHARE_PATHS": str(paths["share"]),
            "TRIM_SERVICE_PORT": str(kernel_port),
            "SUPERVISOR_PORT": str(supervisor_port),
            "SUPERVISOR_AUTOSTART": "0",
            "QWENPAW_WEB_PROXY_PORT": "off",
            "QWENPAW_PYTHON_BIN": str(system_python),
            "QWENPAW_CONTRACT_ROOT": str(root),
            "QWENPAW_CONTRACT_INDEX": index_url,
            "QWENPAW_BASE_PATH_PATCH": str(ROOT / "patches" / f"qwenpaw-{(ROOT / 'patches/verified-version').read_text(encoding='ascii').strip()}-base-path"),
        }
    )
    return paths, env


def start_supervisor(root, env, *, runner=None):
    log_path = root / "supervisor.stdout.log"
    log_file = log_path.open("wb")
    argv = [str(BIN)] if runner is None else [str(runner.resolve(strict=True)), str(BIN)]
    process = subprocess.Popen(
        argv,
        cwd=root,
        env=env,
        stdin=subprocess.DEVNULL,
        stdout=log_file,
        stderr=subprocess.STDOUT,
        start_new_session=True,
    )
    identity = None
    try:
        deadline = time.monotonic() + 5
        while time.monotonic() < deadline:
            candidate = read_process_identity(process.pid)
            if process.poll() is not None:
                break
            if candidate and candidate["state"] not in ("Z", "X"):
                identity = candidate
                if supervisor_identity_matches(process, identity, env):
                    break
            time.sleep(0.02)
        if identity is None or not supervisor_identity_matches(process, identity, env):
            raise RuntimeError(f"could not verify isolated release supervisor identity (exit={process.poll()})")

        base = f"http://127.0.0.1:{env['SUPERVISOR_PORT']}"
        wait_for(
            lambda: (lambda result: result if result[0] == 200 and result[1] else None)(
                http_json(base + "/status", token=TOKEN)
            ),
            timeout=10,
            description="waiting for release supervisor HTTP /status",
            process=process,
            log_path=log_path,
        )
        return process, identity, log_file, log_path, base
    except Exception as error:
        cleanup_error = None
        try:
            if process.poll() is None:
                candidate = identity or read_process_identity(process.pid)
                if candidate and process_identity_matches(process, candidate):
                    signal_owned_supervisor(process, candidate, env, signal.SIGTERM)
                    try:
                        process.wait(timeout=15)
                    except subprocess.TimeoutExpired:
                        signal_owned_supervisor(process, candidate, env, signal.SIGKILL)
                        process.wait(timeout=5)
                else:
                    cleanup_error = "supervisor identity could not be verified; refusing to signal"
        except Exception as cleanup:
            cleanup_error = str(cleanup)
        finally:
            log_file.close()
        detail = log_path.read_text(errors="replace") if log_path.exists() else ""
        suffix = f"; cleanup error: {cleanup_error}" if cleanup_error else ""
        raise RuntimeError(f"{error}{suffix}\n{detail}") from error


def wait_install_terminal(base, process, log_path, receipt):
    def poll():
        status, payload, _ = http_json(base + "/kernel/install-status", token=TOKEN)
        if status != 200 or not isinstance(payload, dict):
            return None
        phase = payload.get("phase")
        if not payload.get("upgrading") and phase in ("done", "failed"):
            check(all(payload.get(k) == v for k, v in receipt.items()), "terminal belongs to accepted task")
            check(payload["code"] == f"install_{phase}", "terminal task code matches phase")
            check(payload["actual"] == (payload["resolved_version"] if phase == "done" else None), "only verified installs report an actual version")
            _, overview, _ = http_json(base + "/status", token=TOKEN)
            check(overview["install"] == payload, "overview and install status agree after completion")
            return payload
        return None

    return wait_for(
        poll,
        timeout=180,
        description="waiting for real HTTP install transaction terminal state",
        process=process,
        log_path=log_path,
    )


def submit_install(base, version, index_url):
    before_status, before, _ = http_json(base + "/kernel/install-status", token=TOKEN)
    check(before_status == 200 and before["upgrading"] is False, "idle install baseline before write")
    task = {"instance": before["instance"], "seq": before["seq"], "request_id": os.urandom(16).hex()}
    status, payload, raw = http_json(
        base + "/kernel/install",
        token=TOKEN,
        method="POST",
        body={"version": version, "mirror": index_url, "task": task},
        timeout=20,
    )
    check(
        status == 200 and isinstance(payload, dict) and payload.get("success") is True,
        f"real HTTP POST /kernel/install accepted qwenpaw=={version} (HTTP {status}; {raw[:200]})",
    )
    receipt = {**task, "seq": task["seq"] + 1}
    check(all(payload.get(key) == value for key, value in receipt.items()), "acceptance matches request and baseline")
    return receipt


def check_local_uv_adapter_guards(active, env, root, expected_version, label):
    uv = active / "bin/uv"
    check(uv.is_file() and os.access(uv, os.X_OK), f"{label}: local uv test adapter is installed in active venv")
    if not uv.is_file() or not os.access(uv, os.X_OK):
        return

    python = str(active / "bin/python3")
    valid_args = ["pip", "install", "--upgrade", f"qwenpaw=={expected_version}", "--python", python]
    local_env = fixture_env(env)
    local_env["UV_DEFAULT_INDEX"] = env["QWENPAW_CONTRACT_INDEX"]
    remote_env = dict(local_env)
    remote_env["UV_DEFAULT_INDEX"] = "https://pypi.org/simple"
    cases = (
        ("rejects the wrong uv subcommand", ["venv", *valid_args[1:]], local_env),
        ("rejects a missing --python", valid_args[:-2], local_env),
        ("rejects extra uv arguments", valid_args + ["--no-deps"], local_env),
        ("rejects an unexpected requirement", [*valid_args[:3], "other-package", *valid_args[4:]], local_env),
        (
            "rejects a --python path outside the active venv",
            valid_args[:-1] + [str(root / "not-the-active-venv/bin/python3")],
            local_env,
        ),
        ("rejects a non-local UV_DEFAULT_INDEX", valid_args, remote_env),
    )
    for description, args, probe_env in cases:
        try:
            result = run_process([uv, *args], env=probe_env, cwd=root, timeout=15)
            check(
                result.returncode == 2 and "local uv test adapter rejected invocation" in result.stderr,
                f"{label}: local uv test adapter {description} (exit={result.returncode})",
            )
        except (OSError, subprocess.SubprocessError) as error:
            check(False, f"{label}: local uv test adapter {description}: {error}")


def check_generation(paths, env, root, expected_version, kernel_port, probe_wheel, base, label):
    active = paths["home"] / "venv"
    python = active / "bin/python3"
    print(f"[CHECK] {label}: active={active}", flush=True)

    check(python.is_file() and os.access(python, os.X_OK), f"{label}: active venv contains an executable real python3")
    if not python.is_file() or not os.access(python, os.X_OK):
        return
    check_local_uv_adapter_guards(active, env, root, expected_version, label)

    inspection_code = (
        "import json, pathlib, sys, qwenpaw; "
        "print(json.dumps({'prefix': sys.prefix, 'executable': sys.executable, "
        "'version': qwenpaw.__version__, 'module': qwenpaw.__file__}))"
    )
    try:
        inspected = run_process([python, "-c", inspection_code], env=env, cwd=root, timeout=15)
        inspected_json = json.loads(inspected.stdout) if inspected.returncode == 0 else None
        check(
            inspected.returncode == 0 and isinstance(inspected_json, dict),
            f"{label}: active venv python imports qwenpaw",
        )
        if inspected_json:
            check(
                Path(inspected_json["prefix"]).resolve() == active.resolve(),
                f"{label}: active venv python sys.prefix resolves to active path",
            )
            check(
                inspected_json.get("version") == expected_version,
                f"{label}: imported qwenpaw version is {expected_version}",
            )
            check(
                Path(inspected_json["module"]).resolve().is_relative_to(active.resolve()),
                f"{label}: imported qwenpaw module is inside active venv",
            )
        elif inspected.returncode != 0:
            check(False, f"{label}: venv import probe stderr={inspected.stderr.strip()!r}")
    except (OSError, subprocess.SubprocessError, json.JSONDecodeError) as error:
        check(False, f"{label}: active venv import/sys.prefix probe ran: {error}")

    console_script = active / "bin/qwenpaw-contract"
    check(console_script.is_file() and os.access(console_script, os.X_OK), f"{label}: pip created executable qwenpaw-contract console script")
    if console_script.is_file():
        try:
            shebang = console_script.read_text(errors="replace").splitlines()[0]
            check(
                shebang == f"#!{python}",
                f"{label}: console-script shebang points at active python3 (found {shebang!r})",
            )
            result = run_process([console_script, "--contract-probe"], env=env, cwd=root, timeout=15)
            try:
                payload = json.loads(result.stdout) if result.returncode == 0 else None
            except json.JSONDecodeError:
                payload = None
            check(
                result.returncode == 0 and isinstance(payload, dict)
                and payload.get("version") == expected_version
                and Path(payload.get("prefix", "/nonexistent")).resolve() == active.resolve(),
                f"{label}: console-script executes with correct version and active sys.prefix"
                f" (exit={result.returncode}, stderr={result.stderr.strip()!r})",
            )
        except (OSError, subprocess.SubprocessError, IndexError) as error:
            check(False, f"{label}: console-script shebang/execution probe ran: {error}")
    else:
        check(False, f"{label}: console-script cannot execute because it was not created")

    try:
        pip_version = run_process([python, "-m", "pip", "--version"], env=env, cwd=root, timeout=20)
        check(
            pip_version.returncode == 0 and str(active) in pip_version.stdout,
            f"{label}: subsequent python -m pip --version uses active venv (exit={pip_version.returncode})",
        )
        if pip_version.returncode != 0:
            check(False, f"{label}: pip --version stderr={pip_version.stderr.strip()!r}")
        check(
            pip_version.stdout.startswith("pip 26.2.2 "),
            f"{label}: bootstrap installed the required real pip 26.2.2"
            f" (found {pip_version.stdout.strip()!r})",
        )

        pip_install = run_process(
            [
                python,
                "-m",
                "pip",
                "install",
                "--disable-pip-version-check",
                "--no-cache-dir",
                "--no-input",
                "--no-index",
                "--no-deps",
                "--force-reinstall",
                probe_wheel,
            ],
            env=env,
            cwd=root,
            timeout=45,
        )
        check(
            pip_install.returncode == 0,
            f"{label}: subsequent real pip install succeeds using a local wheel only"
            f" (exit={pip_install.returncode}; {pip_install.stderr.strip()[-300:]!r})",
        )
        pip_check = run_process([python, "-m", "pip", "check"], env=env, cwd=root, timeout=20)
        check(
            pip_check.returncode == 0 and "No broken requirements found" in pip_check.stdout,
            f"{label}: subsequent real pip check passes (exit={pip_check.returncode})",
        )
        probe = run_process(
            [python, "-c", "import runtime_contract_probe as p; print(p.VALUE)"],
            env=env,
            cwd=root,
            timeout=15,
        )
        check(
            probe.returncode == 0 and probe.stdout.strip() == "local-pip-operation-ok",
            f"{label}: locally installed follow-up package imports from active venv",
        )
    except (OSError, subprocess.SubprocessError) as error:
        check(False, f"{label}: follow-up real pip operation ran: {error}")

    try:
        status, health, raw = http_json(
            f"http://127.0.0.1:{kernel_port}/api/version", token=TOKEN, timeout=5
        )
        check(
            status == 200 and isinstance(health, dict) and health.get("version") == expected_version,
            f"{label}: actual managed kernel health endpoint reports {expected_version} (HTTP {status}; {raw[:200]})",
        )
        if isinstance(health, dict):
            check(
                Path(health.get("prefix", "/nonexistent")).resolve() == active.resolve(),
                f"{label}: actual managed kernel sys.prefix resolves to active venv",
            )
            check(
                Path(health.get("module", "/nonexistent")).resolve().is_relative_to(active.resolve()),
                f"{label}: actual managed kernel imports qwenpaw from active venv",
            )
    except (OSError, URLError, TimeoutError, json.JSONDecodeError) as error:
        check(False, f"{label}: actual managed kernel health request succeeded: {error}")

    def status_matches():
        status, snapshot, _ = http_json(base + "/status", token=TOKEN)
        return (
            status == 200 and isinstance(snapshot, dict)
            and snapshot.get("installed") is True
            and snapshot.get("running") is True
            and snapshot.get("version") == expected_version
        )

    try:
        wait_for(
            status_matches,
            timeout=10,
            description=f"{label}: waiting for supervisor /status version {expected_version}",
        )
        check(
            True,
            f"{label}: supervisor HTTP /status agrees with live kernel version {expected_version}",
        )
    except (OSError, URLError, TimeoutError) as error:
        check(False, f"{label}: supervisor status confirms installed/running version: {error}")

    pin_path = paths["var"] / "qwenpaw-version"
    try:
        pin = pin_path.read_text().strip()
    except OSError:
        pin = None
    check(pin == expected_version, f"{label}: committed version pin is {expected_version}")


def read_init_count(working_dir):
    try:
        return int((working_dir / ".runtime-contract-init-count").read_text().strip())
    except (OSError, ValueError):
        return None


def check_init_count(working_dir, expected, label):
    count = read_init_count(working_dir)
    check(count == expected, f"{label}: initialization count is {expected} (found {count!r})")


def check_user_data(working_dir, expected_files, label):
    for relative_path, expected in expected_files.items():
        try:
            actual = (working_dir / relative_path).read_bytes()
        except OSError:
            actual = None
        check(actual == expected, f"{label}: existing {relative_path} remains byte-for-byte unchanged")


def check_initialization_protocol(paths, env, root):
    python = paths["home"] / "venv/bin/python3"
    probe_root = root / "init-probes"
    cases = (
        ("wrong-confirmation", "wrong", "No\n"),
        ("existing-config", "config", "Yes\n"),
        ("existing-workspaces", "workspaces", "Yes\n"),
    )
    for name, existing_data, confirmation in cases:
        working_dir = probe_root / name
        working_dir.mkdir(parents=True)
        original_config = None
        original_workspace_marker = None
        if existing_data == "config":
            original_config = '{"preserve": "config"}\n'
            (working_dir / "config.json").write_text(original_config)
        elif existing_data == "workspaces":
            workspace = working_dir / "workspaces"
            workspace.mkdir()
            original_workspace_marker = "preserve workspace data\n"
            (workspace / "marker").write_text(original_workspace_marker)

        probe_env = fixture_env(env)
        probe_env["QWENPAW_WORKING_DIR"] = str(working_dir)
        result = run_process(
            [python, "-m", "qwenpaw", "init", "--defaults"],
            env=probe_env,
            cwd=root,
            timeout=15,
            stdin_text=confirmation,
        )
        check(
            result.returncode != 0,
            f"init protocol rejects {name} (exit={result.returncode})",
        )
        if existing_data == "wrong":
            check(
                not (working_dir / "config.json").exists()
                and read_init_count(working_dir) is None,
                "init protocol requires stdin Yes before recording or creating data",
            )
        elif existing_data == "config":
            check(
                (working_dir / "config.json").read_text() == original_config
                and not (working_dir / "workspaces").exists(),
                "init protocol preserves existing config.json without creating workspaces",
            )
            check_init_count(working_dir, 1, "existing-config protection probe")
        else:
            check(
                (working_dir / "workspaces/marker").read_text() == original_workspace_marker
                and not (working_dir / "config.json").exists(),
                "init protocol preserves existing workspaces without creating config.json",
            )
            check_init_count(working_dir, 1, "existing-workspaces protection probe")


def tcp_port_closed(port):
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as sock:
        sock.settimeout(0.5)
        return sock.connect_ex(("127.0.0.1", port)) != 0


def stop_supervisor(process, identity, env, log_file, log_path):
    exit_code = None
    if process is not None:
        if process.poll() is None:
            signal_owned_supervisor(process, identity, env, signal.SIGTERM)
            try:
                exit_code = process.wait(timeout=25)
            except subprocess.TimeoutExpired:
                signal_owned_supervisor(process, identity, env, signal.SIGKILL)
                exit_code = process.wait(timeout=5)
        else:
            exit_code = process.returncode
    if log_file is not None and not log_file.closed:
        log_file.close()
    if process is not None:
        check(exit_code == 0, f"isolated release supervisor shuts down cleanly (exit={exit_code})")
    if log_path and log_path.exists():
        print(f"SUPERVISOR_LOG={log_path}", flush=True)


def run_contract(root):
    if not BIN.is_file() or not os.access(BIN, os.X_OK):
        raise RuntimeError(f"required release supervisor is missing or not executable: {BIN}")
    supervisor_sha = hashlib.sha256(BIN.read_bytes()).hexdigest()
    print(f"SUPERVISOR_BINARY={BIN}", flush=True)
    print(f"SUPERVISOR_SHA256={supervisor_sha}", flush=True)
    print(f"SYSTEM_PYTHON={Path(sys.executable).resolve()}", flush=True)
    print(f"PYTHON_VERSION={sys.version.splitlines()[0]}", flush=True)
    print(f"TEMP_ROOT={root}", flush=True)
    print("REQUIRED_ASSERTIONS:", flush=True)
    for assertion in (
        "release supervisor is exercised through authenticated real HTTP install/status APIs",
        "real local Python venv has active sys.prefix, qwenpaw import, executable console script, and pip",
        "the local uv test adapter strictly validates uv argv and delegates to the venv's real pip via UV_DEFAULT_INDEX",
        "qwenpaw, genuine pip 26.2.2 and uv bootstrap wheels are fetched only from a localhost PEP 503 Simple Index",
        "the pip fixture is SHA256-pinned; QWENPAW_TEST_PIP_WHEEL can supply the same wheel offline",
        "real uv networking is not exercised by this local test adapter",
        "post-activation pip install/check and package import work without an external index",
        "the live /api/version health and supervisor status match the installed package generation",
        "an installable but non-starting generation triggers rollback and the previous generation remains usable",
        "release SHA256 is recorded and the owned supervisor is safely stopped before temporary-root cleanup",
    ):
        print(f"  - {assertion}", flush=True)
    print(
        "LOCAL_UV_ADAPTER_SCOPE=local test-only uv wheel; real uv network behavior is not covered",
        flush=True,
    )

    certificate, private_key, ca_bundle = prepare_tls_material(root)
    env = test_environment(root)
    system_python = Path(sys.executable).resolve()
    preflight_venv = root / "venv-preflight"
    created = run_process([system_python, "-m", "venv", preflight_venv], env=env, cwd=root, timeout=180)
    if created.returncode != 0:
        raise RuntimeError(
            "system Python cannot create a real venv; this contract test must fail, not skip:\n"
            f"stdout={created.stdout}\nstderr={created.stderr}"
        )
    preflight_python = preflight_venv / "bin/python3"
    if not preflight_python.is_file() or not os.access(preflight_python, os.X_OK):
        raise RuntimeError("system Python venv capability probe produced no executable bin/python3")
    pip_probe = run_process([preflight_python, "-m", "pip", "--version"], env=env, cwd=root, timeout=30)
    if pip_probe.returncode != 0:
        raise RuntimeError(
            "real venv pip is unavailable; this contract test must fail, not skip:\n"
            f"stdout={pip_probe.stdout}\nstderr={pip_probe.stderr}"
        )
    print(f"VENV_PYTHON={preflight_python}", flush=True)
    print(f"VENV_PIP={pip_probe.stdout.strip()}", flush=True)
    check(True, "system Python creates a real venv containing working pip")
    shutil.rmtree(preflight_venv)

    wheel_dir = root / "wheelhouse"
    wheel_dir.mkdir()
    qwenpaw_wheels = make_qwenpaw_wheels(wheel_dir)
    probe_wheel = create_probe_wheel(wheel_dir)
    uv_wheel = create_uv_test_adapter_wheel(wheel_dir)
    pip_wheel = prepare_pip_wheel(wheel_dir)
    for version, wheel in qwenpaw_wheels.items():
        print(f"LOCAL_WHEEL_SHA256_{version}={hashlib.sha256(wheel.read_bytes()).hexdigest()} {wheel.name}", flush=True)
    print(f"LOCAL_UV_ADAPTER_SHA256={hashlib.sha256(uv_wheel.read_bytes()).hexdigest()} {uv_wheel.name}", flush=True)

    index_server = None
    index_thread = None
    supervisor = None
    supervisor_identity = None
    supervisor_log_file = None
    supervisor_log_path = None
    paths = None
    supervisor_env = None
    kernel_port = None
    try:
        index_server, index_thread, index_url = start_simple_index(
            wheel_dir, VERSIONS, uv_wheel, pip_wheel, certificate, private_key
        )
        sup_port = free_port()
        kernel_port = free_port((sup_port,))
        paths, supervisor_env = create_trim_fixture(root, system_python, index_url, sup_port, kernel_port)
        supervisor_env["QWENPAW_BASE_PATH_PATCH"] = str(create_bootstrap_patch(root, uv_wheel, pip_wheel))
        supervisor, supervisor_identity, supervisor_log_file, supervisor_log_path, base = start_supervisor(root, supervisor_env)
        print(f"LOCAL_QWENPAW_INDEX={index_url}/qwenpaw/", flush=True)
        print(f"LOCAL_UV_BOOTSTRAP_INDEX={index_url}/uv/", flush=True)
        print(f"LOCAL_PIP_BOOTSTRAP_INDEX={index_url}/pip/", flush=True)
        print(f"SUPERVISOR_HTTP={base}", flush=True)
        print(f"KERNEL_HTTP=http://127.0.0.1:{kernel_port}", flush=True)
        check(True, "release supervisor started as an identity-verified isolated process with temporary TRIM paths")

        receipt = submit_install(base, "1.0.0", index_url)
        first = wait_install_terminal(base, supervisor, supervisor_log_path, receipt)
        check(first.get("phase") == "done", f"HTTP initial install reaches done (phase={first.get('phase')}; error={first.get('error')!r})")
        if first.get("phase") == "done":
            check_generation(paths, supervisor_env, root, "1.0.0", kernel_port, probe_wheel, base, "generation 1 after staged→active")
        else:
            check_generation(paths, supervisor_env, root, "1.0.0", kernel_port, probe_wheel, base, "generation 1 diagnostic")

        working_dir = paths["share"] / ".qwenpaw"
        try:
            initial_config = json.loads((working_dir / "config.json").read_text())
        except (OSError, json.JSONDecodeError):
            initial_config = None
        check(
            initial_config == {"initialized": True},
            "initial install init creates config.json in QWENPAW_WORKING_DIR",
        )
        check_init_count(working_dir, 1, "initial install")
        config_bytes = (working_dir / "config.json").read_bytes() if (working_dir / "config.json").is_file() else None
        workspace_marker = working_dir / "workspaces/runtime-contract-user-data"
        workspace_marker.parent.mkdir(parents=True, exist_ok=True)
        workspace_marker.write_bytes(b"preserve user workspace data\n")
        user_data = {
            "config.json": config_bytes,
            "workspaces/runtime-contract-user-data": b"preserve user workspace data\n",
        }
        if (paths["home"] / "venv/bin/python3").is_file():
            check_initialization_protocol(paths, supervisor_env, root)
        else:
            check(False, "init protocol probes ran using the active real venv python")

        receipt = submit_install(base, "2.0.0", index_url)
        upgraded = wait_install_terminal(base, supervisor, supervisor_log_path, receipt)
        check(upgraded.get("phase") == "done", f"HTTP upgrade reaches done (phase={upgraded.get('phase')}; error={upgraded.get('error')!r})")
        if upgraded.get("phase") == "done":
            check_generation(paths, supervisor_env, root, "2.0.0", kernel_port, probe_wheel, base, "generation 2 after staged→active upgrade")
        else:
            check_generation(paths, supervisor_env, root, "2.0.0", kernel_port, probe_wheel, base, "generation 2 diagnostic")
        check_init_count(working_dir, 1, "after upgrade to 2.0.0")
        check_user_data(working_dir, user_data, "after upgrade to 2.0.0")

        def health_elapsed_seconds(error):
            try:
                return float(error.split("耗时 ", 1)[1].split(" 秒", 1)[0].strip())
            except (IndexError, ValueError):
                return None

        def health_attempts(error):
            try:
                return int(error.split("已尝试 ", 1)[1].split(" 轮", 1)[0].strip())
            except (IndexError, ValueError):
                return None

        receipt = submit_install(base, "3.0.0", index_url)
        rolled_back = wait_install_terminal(base, supervisor, supervisor_log_path, receipt)
        rollback_error = str(rolled_back.get("error", ""))
        exit_elapsed = health_elapsed_seconds(rollback_error)
        check(
            rolled_back.get("phase") == "failed"
            and all(
                detail in rollback_error
                for detail in ("kernel_exited", "提前退出", "检查地址", "已尝试", "退出详情")
            )
            and "health_timeout" not in rollback_error
            and exit_elapsed is not None
            and exit_elapsed < 10.0,
            f"3.0.0 early app exit stops health polling promptly and rolls back (phase={rolled_back.get('phase')}; health_elapsed={exit_elapsed}; error={rollback_error!r})",
        )
        check_generation(paths, supervisor_env, root, "2.0.0", kernel_port, probe_wheel, base, "generation 2 after rollback from generation 3")
        check_init_count(working_dir, 1, "after rollback from 3.0.0")
        check_user_data(working_dir, user_data, "after rollback from 3.0.0")
        try:
            kernel_log = (paths["var"] / "qwenpaw.log").read_text(errors="replace")
        except OSError:
            kernel_log = ""
        check(
            "contract: qwenpaw 3.0.0 app startup failure" in kernel_log,
            "3.0.0 test wheel remains installable but fails during app startup",
        )

        receipt = submit_install(base, "4.0.0", index_url)
        timed_out = wait_install_terminal(base, supervisor, supervisor_log_path, receipt)
        timeout_error = str(timed_out.get("error", ""))
        timeout_elapsed = health_elapsed_seconds(timeout_error)
        timeout_attempts = health_attempts(timeout_error)
        check(
            timed_out.get("phase") == "failed"
            and all(
                detail in timeout_error
                for detail in (
                    "health_timeout",
                    "60 秒",
                    "健康检查已超过截止时间",
                    "连接内核失败",
                    "检查地址",
                    "已尝试",
                )
            )
            and "kernel_exited" not in timeout_error
            and timeout_elapsed is not None
            and 60.0 <= timeout_elapsed < 70.0
            and timeout_attempts is not None
            and timeout_attempts > 30,
            f"4.0.0 live process without HTTP exhausts 60s health deadline and rolls back (phase={timed_out.get('phase')}; health_elapsed={timeout_elapsed}; attempts={timeout_attempts}; error={timeout_error!r})",
        )
        check_generation(paths, supervisor_env, root, "2.0.0", kernel_port, probe_wheel, base, "generation 2 after rollback from 4.0.0 health timeout")
        check_init_count(working_dir, 1, "after rollback from 4.0.0")
        check_user_data(working_dir, user_data, "after rollback from 4.0.0")
        try:
            kernel_log = (paths["var"] / "qwenpaw.log").read_text(errors="replace")
        except OSError:
            kernel_log = ""
        check(
            "contract: qwenpaw 4.0.0 app stays alive without serving http" in kernel_log,
            "4.0.0 test wheel remains installable and its app process stays alive without serving HTTP",
        )

        try:
            supervisor_log_text = (paths["var"] / "supervisor.log").read_text(errors="replace")
        except OSError:
            supervisor_log_text = ""
        failed_lines = [
            line for line in supervisor_log_text.splitlines()
            if "install seq=" in line and "phase=Failed" in line
        ]
        err_values = [
            line.split(" err=", 1)[1].split(" recovery_error=", 1)[0].strip()
            for line in failed_lines if " err=" in line
        ]
        check(
            len(failed_lines) >= 2
            and len(err_values) == len(failed_lines)
            and all(err_values),
            f"every Failed install line in supervisor.log carries a non-empty sanitized err field (failed_lines={len(failed_lines)})",
        )
        check(
            any("kernel_exited" in err and "提前退出" in err for err in err_values),
            "supervisor.log records sanitized kernel_exited failure detail",
        )
        check(
            any(
                "health_timeout" in err
                and "连接内核失败" in err
                and "健康检查已超过截止时间" in err
                for err in err_values
            ),
            "supervisor.log records sanitized health_timeout diagnostics detail",
        )

        with index_server.RequestHandlerClass.requests_lock:
            requests = tuple(index_server.RequestHandlerClass.requests)
        index_host = f"localhost:{index_server.server_address[1]}"
        allowed_wheels = {wheel.name for wheel in qwenpaw_wheels.values()} | {
            uv_wheel.name,
            pip_wheel.name,
        }
        allowed_targets = {"/simple/qwenpaw/", "/simple/uv/", "/simple/pip/"} | {
            f"/packages/{filename}" for filename in allowed_wheels
        }
        requested_wheels = {
            Path(target).name for _peer, method, target, _host in requests
            if method == "GET" and target.startswith("/packages/")
        }
        unexpected_requests = [
            (peer, method, target, host)
            for peer, method, target, host in requests
            if peer != "127.0.0.1"
            or method not in ("GET", "HEAD")
            or host != index_host
            or target not in allowed_targets
        ]
        check(
            bool(requests) and not unexpected_requests,
            f"Simple Index observed only expected localhost index/wheel requests"
            f" ({len(requests)} requests; unexpected={unexpected_requests!r})",
        )
        uv_index_gets = sum(
            peer == "127.0.0.1" and method == "GET" and target == "/simple/uv/" and host == index_host
            for peer, method, target, host in requests
        )
        uv_wheel_gets = sum(
            peer == "127.0.0.1" and method == "GET" and target == f"/packages/{uv_wheel.name}" and host == index_host
            for peer, method, target, host in requests
        )
        check(
            uv_index_gets >= len(VERSIONS) and uv_wheel_gets >= len(VERSIONS),
            f"all {len(VERSIONS)} uv bootstraps fetched the localhost index and test adapter wheel"
            f" (index GETs={uv_index_gets}, wheel GETs={uv_wheel_gets})",
        )
        check(uv_wheel.name in requested_wheels, "local index served the uv test adapter wheel")
        pip_index_gets = sum(
            peer == "127.0.0.1" and method == "GET" and target == "/simple/pip/" and host == index_host
            for peer, method, target, host in requests
        )
        pip_wheel_gets = sum(
            peer == "127.0.0.1" and method == "GET" and target == f"/packages/{pip_wheel.name}" and host == index_host
            for peer, method, target, host in requests
        )
        check(
            pip_index_gets >= len(VERSIONS) and pip_wheel_gets >= len(VERSIONS),
            f"all {len(VERSIONS)} bootstraps fetched the localhost pip index and genuine pip wheel"
            f" (index GETs={pip_index_gets}, wheel GETs={pip_wheel_gets})",
        )
        check(pip_wheel.name in requested_wheels, "local index served the genuine pip 26.2.2 wheel")
        for version in VERSIONS:
            filename = qwenpaw_wheels[version].name
            check(filename in requested_wheels, f"local index served requested qwenpaw {version} wheel")
        check(
            hashlib.sha256(BIN.read_bytes()).hexdigest() == supervisor_sha,
            "release supervisor SHA256 remained unchanged during test",
        )
    finally:
        try:
            stop_supervisor(supervisor, supervisor_identity, supervisor_env, supervisor_log_file, supervisor_log_path)
        finally:
            if index_server is not None:
                index_server.shutdown()
                index_server.server_close()
            if index_thread is not None:
                index_thread.join(timeout=5)

    if paths is not None:
        root_resolved = root.resolve()
        escaped_paths = [str(path) for path in paths.values() if not path.resolve().is_relative_to(root_resolved)]
        check(not escaped_paths, f"all isolated TRIM paths resolve under the temporary root (escaped={escaped_paths})")
    if supervisor is not None and kernel_port is not None:
        try:
            closed = wait_for(
                lambda: tcp_port_closed(kernel_port),
                timeout=10,
                description="waiting for the managed kernel port to close after supervisor shutdown",
            )
            check(closed, f"managed kernel port {kernel_port} is closed after supervisor shutdown")
        except TimeoutError as error:
            check(False, f"managed kernel port {kernel_port} closes after supervisor shutdown: {error}")
    print(f"TEMP_ROOT_CLEANUP=scheduled by TemporaryDirectory for {root}", flush=True)


def main():
    root = Path(tempfile.mkdtemp(prefix="qp-venv-"))
    try:
        try:
            run_contract(root)
        except Exception as error:
            message = f"runtime venv contract test could not complete: {type(error).__name__}: {error}"
            print(f"[FAIL] {message}", flush=True)
            FAILURES.append(message)
            for log_path in root.rglob("*.log*"):
                print(f"--- {log_path} ---", flush=True)
                try:
                    print(log_path.read_text(errors="replace")[-32768:], flush=True)
                except OSError as log_error:
                    print(f"unable to read fixture log: {log_error}", flush=True)
    finally:
        if FAILURES:
            for log_path in root.rglob("*.log*"):
                print(f"--- {log_path} ---", flush=True)
                try:
                    print(log_path.read_text(errors="replace")[-32768:], flush=True)
                except OSError as log_error:
                    print(f"unable to read fixture log: {log_error}", flush=True)
        try:
            shutil.rmtree(root)
            print(f"TEMP_ROOT_REMOVED={root}", flush=True)
        except OSError as error:
            message = f"failed to remove isolated temporary root {root}: {error}"
            print(f"[FAIL] {message}", flush=True)
            FAILURES.append(message)

    if FAILURES:
        print(f"RUNTIME VENV CONTRACT FAILED: {len(FAILURES)} assertion(s)", flush=True)
        for failure in FAILURES:
            print(f"  - {failure}", flush=True)
        return 1
    print("RUNTIME VENV CONTRACT PASSED", flush=True)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
