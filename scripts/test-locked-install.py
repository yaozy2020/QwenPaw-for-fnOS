#!/usr/bin/env python3
import hashlib
import importlib.util
import json
from pathlib import Path
import shutil
import tempfile

ROOT = Path(__file__).resolve().parents[1]
SOURCE = ROOT / "scripts/test-runtime-venv-contract.py"
SPEC = importlib.util.spec_from_file_location("runtime_contract", SOURCE)
contract = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(contract)
VERSION = (ROOT / "patches/verified-version").read_text(encoding="ascii").strip()
contract.VERSIONS = (VERSION,)


def main():
    work_parent = ROOT / "build/validation/security-fixes-1.6.1"
    work_parent.mkdir(parents=True, exist_ok=True)
    root = Path(tempfile.mkdtemp(prefix="qp-locked-", dir=work_parent))
    server = None
    supervisor = None
    try:
        certificate, private_key, _ = contract.prepare_tls_material(root)
        wheel_dir = root / "wheelhouse"
        wheel_dir.mkdir()
        wheel = contract.make_qwenpaw_wheels(wheel_dir)[VERSION]
        uv_wheel = contract.create_uv_test_adapter_wheel(wheel_dir)
        pip_wheel = contract.prepare_pip_wheel(wheel_dir)
        server, thread, index_url = contract.start_simple_index(
            wheel_dir, contract.VERSIONS, uv_wheel, pip_wheel, certificate, private_key
        )

        patch = root / "patch"
        lock = patch / "payload/app/requirements.lock"
        lock.parent.mkdir(parents=True)
        lock.write_text(
            f"qwenpaw=={VERSION} \\\n    --hash=sha256:{hashlib.sha256(wheel.read_bytes()).hexdigest()}\n"
        )
        print(f"LOCK_CONTENT={lock.read_text()!r}")
        console = patch / "payload/console/index.html"
        console.parent.mkdir(parents=True)
        console.write_bytes(b"patched-console\n")
        manifest = {
            "schema_version": 1,
            "base_version": VERSION,
            "console_complete": True,
            "files": [
                {
                    "path": "app/requirements.lock",
                    "original_sha256": None,
                    "sha256": hashlib.sha256(lock.read_bytes()).hexdigest(),
                },
                {
                    "path": "console/index.html",
                    "original_sha256": hashlib.sha256(b"official-console\n").hexdigest(),
                    "sha256": hashlib.sha256(console.read_bytes()).hexdigest(),
                },
            ],
            "delete_files": [],
        }
        patch.joinpath("manifest.json").write_text(json.dumps(manifest))

        supervisor_port = contract.free_port()
        kernel_port = contract.free_port((supervisor_port,))
        paths, env = contract.create_trim_fixture(root, Path(contract.sys.executable).resolve(), index_url, supervisor_port, kernel_port)
        env["QWENPAW_BASE_PATH_PATCH"] = str(patch)
        supervisor, identity, log_file, log_path, base = contract.start_supervisor(root, env)
        try:
            contract.submit_install(base, VERSION, index_url)
            snapshot = contract.wait_install_terminal(base, supervisor, log_path)
            assert snapshot.get("phase") == "done", snapshot
            installed = paths["home"] / "venv/lib"
            matches = list(installed.glob("python*/site-packages/qwenpaw/console/index.html"))
            assert len(matches) == 1 and matches[0].read_bytes() == b"patched-console\n"
            assert (paths["var"] / "qwenpaw-version").read_text().strip() == VERSION
            print("LOCKED_INSTALL_PASS: exact version, hashed requirements and payload apply")
        finally:
            contract.stop_supervisor(supervisor, identity, env, log_file, log_path)
            supervisor = None
        server.shutdown()
        server.server_close()
        thread.join(timeout=5)
        server = None
    except Exception:
        for log_path in root.rglob("*.log*"):
            print(f"--- {log_path} ---")
            print(log_path.read_text(errors="replace")[-32768:])
        raise
    finally:
        if server is not None:
            server.shutdown()
            server.server_close()
        shutil.rmtree(root)


if __name__ == "__main__":
    main()
