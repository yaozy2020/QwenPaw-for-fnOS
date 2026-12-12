#!/usr/bin/env python3
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import shutil
import tempfile
import urllib.request
import zipfile

ROOT = Path(__file__).resolve().parents[1]
SOURCE = ROOT / "scripts/test-runtime-venv-contract.py"
SPEC = importlib.util.spec_from_file_location("runtime_contract", SOURCE)
contract = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(contract)
from shipping_patch import shipping_patches, stage_patch

UV_VERSION = "0.13.12"
UV_WHEEL_NAME = f"uv-{UV_VERSION}-py3-none-manylinux2014_x86_64.manylinux_2_17_x86_64.whl"
UV_WHEEL_URL = (
    "https://files.pythonhosted.org/packages/a7/96/"
    "b45e5b4fe983d24d331b0466184ac7047d2498e666731606322408f5cf09/"
    + UV_WHEEL_NAME
)
UV_WHEEL_SHA256 = "b474962e22ab0a1ee00921698763df427e944c166e27b0699c7f87db4dc80f7a"


def prepare_uv_wheel(wheel_dir):
    supplied = os.environ.get("QWENPAW_TEST_UV_WHEEL")
    if supplied:
        payload = Path(supplied).read_bytes()
    else:
        with urllib.request.urlopen(UV_WHEEL_URL, timeout=60) as response:
            payload = response.read()
    assert hashlib.sha256(payload).hexdigest() == UV_WHEEL_SHA256, "uv wheel SHA256 mismatch"
    wheel = wheel_dir / UV_WHEEL_NAME
    wheel.write_bytes(payload)
    return wheel


def poison_legacy_cache(root, paths, env, lock, uv_wheel):
    uv = root / "seed-uv"
    with zipfile.ZipFile(uv_wheel) as archive:
        uv.write_bytes(archive.read(f"uv-{UV_VERSION}.data/scripts/uv"))
    uv.chmod(0o755)
    seed = root / "seed-venv"
    result = contract.run_process(
        [uv, "venv", "--python", contract.sys.executable, seed], env=env, cwd=root
    )
    assert result.returncode == 0, result.stderr
    legacy_cache = paths["var"] / "uv-cache"
    seed_env = dict(env, UV_CACHE_DIR=str(legacy_cache), UV_LINK_MODE="hardlink")
    result = contract.run_process(
        [uv, "pip", "install", "--require-hashes", "--requirement", lock,
         "--python", seed / "bin/python", "--default-index", env["QWENPAW_CONTRACT_INDEX"]],
        env=seed_env, cwd=root,
    )
    assert result.returncode == 0, result.stderr
    installed = next(seed.glob("lib/python*/site-packages/qwenpaw/console/index.html"))
    cached = next(legacy_cache.glob("archive-v0/*/qwenpaw/console/index.html"))
    assert installed.samefile(cached), "fixture must reproduce uv's hardlinked cache"
    installed.write_bytes(b"legacy-patched-console\n")
    assert cached.read_bytes() == b"legacy-patched-console\n"
    return cached


def run_version(version):
    contract.VERSIONS = (version,)
    work_parent = ROOT / "build/q"
    work_parent.mkdir(parents=True, exist_ok=True)
    root = Path(tempfile.mkdtemp(prefix="l-", dir=work_parent))
    server = None
    supervisor = None
    try:
        certificate, private_key, _ = contract.prepare_tls_material(root)
        wheel_dir = root / "wheelhouse"
        wheel_dir.mkdir()
        wheel = contract.make_qwenpaw_wheels(wheel_dir)[version]
        uv_wheel = prepare_uv_wheel(wheel_dir)
        pip_wheel = contract.prepare_pip_wheel(wheel_dir)
        server, thread, index_url = contract.start_simple_index(
            wheel_dir, contract.VERSIONS, uv_wheel, pip_wheel, certificate, private_key
        )

        patch = root / "patch"
        lock = patch / "payload/app/requirements.lock"
        lock.parent.mkdir(parents=True)
        lock.write_text(
            f"qwenpaw=={version} \\\n    --hash=sha256:{hashlib.sha256(wheel.read_bytes()).hexdigest()}\n"
        )
        print(f"LOCK_CONTENT={lock.read_text()!r}")
        bootstrap = patch / "payload/app/bootstrap.lock"
        bootstrap.write_text(
            f"pip==26.2.2 \\\n    --hash=sha256:{hashlib.sha256(pip_wheel.read_bytes()).hexdigest()}\n"
            f"uv=={UV_VERSION} \\\n    --hash=sha256:{hashlib.sha256(uv_wheel.read_bytes()).hexdigest()}\n"
        )
        console = patch / "payload/console/index.html"
        console.parent.mkdir(parents=True)
        console.write_bytes(b"patched-console\n")
        manifest = {
            "schema_version": 1,
            "base_version": version,
            "console_complete": True,
            "files": [
                {
                    "path": "app/requirements.lock",
                    "original_sha256": None,
                    "sha256": hashlib.sha256(lock.read_bytes()).hexdigest(),
                },
                {
                    "path": "app/bootstrap.lock",
                    "original_sha256": None,
                    "sha256": hashlib.sha256(bootstrap.read_bytes()).hexdigest(),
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
        env.pop("QWENPAW_BASE_PATH_PATCH", None)
        env.update(UV_FIND_LINKS=str(wheel_dir), UV_NO_INDEX="true", UV_LINK_MODE="hardlink")
        destination = paths["appdest"] / "www/patches" / f"qwenpaw-{version}-base-path"
        destination.parent.mkdir(parents=True)
        patch.rename(destination)
        lock = destination / "payload/app/requirements.lock"
        legacy_cached = poison_legacy_cache(root, paths, env, lock, uv_wheel)
        retained = paths["share"] / ".qwenpaw/history.marker"
        retained.write_bytes(b"retained-user-data\n")
        supervisor, identity, log_file, log_path, base = contract.start_supervisor(root, env)
        try:
            for generation, content in enumerate([b"patched-console\n", b"updated-console\n"]):
                if generation:
                    # Upgrade from the legacy full layout to the real FPK staging layout.
                    source = root / destination.name
                    destination.rename(source)
                    (source / "payload/console/index.html").write_bytes(content)
                    manifest["files"][-1]["sha256"] = hashlib.sha256(content).hexdigest()
                    (source / "manifest.json").write_text(json.dumps(manifest))
                    stage_patch(source, destination.parent)
                    assert not (destination / "payload/console/index.html").exists()
                contract.submit_install(base, version, index_url)
                snapshot = contract.wait_install_terminal(base, supervisor, log_path)
                assert snapshot.get("phase") == "done", snapshot
                installed = next((paths["home"] / "venv/lib").glob(
                    "python*/site-packages/qwenpaw/console/index.html"
                ))
                assert installed.read_bytes() == content
                cached = next((paths["var"] / "uv-cache-v2").glob(
                    "archive-v0/*/qwenpaw/console/index.html"
                ))
                assert cached.read_bytes() == b"official-console\n"
                assert not installed.samefile(cached), "patched files must be independent of uv cache"
                assert legacy_cached.read_bytes() == b"legacy-patched-console\n"
                assert (paths["var"] / "qwenpaw-version").read_text().strip() == version
                assert retained.read_bytes() == b"retained-user-data\n"
                print(f"LOCKED_INSTALL_PASS {version} generation {generation}: real uv, isolated cache and retained data")

            active_inode = installed.stat().st_ino
            cached.write_bytes(b"unknown-cache-change\n")
            contract.submit_install(base, version, index_url)
            snapshot = contract.wait_install_terminal(base, supervisor, log_path)
            assert snapshot.get("phase") == "failed", snapshot
            assert "官方内核文件已被修改" in snapshot.get("error", ""), snapshot
            assert not snapshot.get("recovery_required"), snapshot
            status, payload, _ = contract.http_json(base + "/status", token=contract.TOKEN)
            assert status == 200 and payload.get("running"), payload
            assert installed.stat().st_ino == active_inode
            assert installed.read_bytes() == b"updated-console\n"
            assert (paths["var"] / "qwenpaw-version").read_text().strip() == version
            assert retained.read_bytes() == b"retained-user-data\n"
            assert not list(paths["home"].glob(".venv.staging.*"))
            assert not list(paths["home"].glob(".venv.transaction.*"))
            print(f"LOCKED_INSTALL_PASS {version}: unknown cache changes rejected and previous environment restored")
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
    for version, _ in shipping_patches():
        run_version(version)
    assert not contract.FAILURES, contract.FAILURES
