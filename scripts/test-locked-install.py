#!/usr/bin/env python3
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import shutil
import tempfile
import zipfile

ROOT = Path(__file__).resolve().parents[1]
SOURCE = ROOT / "scripts/test-runtime-venv-contract.py"
SPEC = importlib.util.spec_from_file_location("runtime_contract", SOURCE)
contract = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(contract)
from shipping_patch import shipping_patches, stage_patch
from uv_wheels import UV_VERSION, prepare_uv_wheel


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
        uv_wheel = prepare_uv_wheel(wheel_dir, os.environ.get("QWENPAW_TEST_UV_WHEEL"))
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
        for name in ("_app.py", "console_static.py"):
            protocol = patch / "payload/app" / name
            protocol.write_bytes(b"# fixture\n")
            manifest["files"].insert(-1, {"path": "app/" + name, "original_sha256": None,
                                          "sha256": hashlib.sha256(protocol.read_bytes()).hexdigest()})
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
                    manifest["files"][-1]["previous_sha256"] = [manifest["files"][-1]["sha256"]]
                    manifest["files"][-1]["sha256"] = hashlib.sha256(content).hexdigest()
                    (source / "manifest.json").write_text(json.dumps(manifest))
                    stage_patch(source, destination.parent)
                    assert not (destination / "payload/console/index.html").exists()
                selection = "V" + version.upper() if generation == 0 else snapshot["resolved_version"]
                task = contract.submit_install(base, selection, index_url)
                assert not contract.FAILURES, contract.FAILURES
                snapshot = contract.wait_install_terminal(base, supervisor, log_path, task)
                assert snapshot.get("phase") == "done", snapshot
                assert snapshot.get("resolved_version") == version, snapshot
                installed = next((paths["home"] / "venv/lib").glob(
                    "python*/site-packages/qwenpaw/console/index.html"
                ))
                assert installed.read_bytes() == b"official-console\n", "Console publication modified the wheel"
                def file_identity(path):
                    info = path.stat()
                    return (info.st_ino, info.st_mtime_ns, info.st_mode, path.read_bytes() if path.is_file() else None)
                pin = paths["var"] / "qwenpaw-version"
                venv = paths["home"] / "venv"
                unchanged = [venv, venv / "pyvenv.cfg", venv / "bin/python3", installed,
                             venv / ".qwenpaw-base-path-patch", venv / ".qwenpaw-components.json", pin, retained]
                if generation:
                    assert [file_identity(p) for p in unchanged] == originals, "static-only change replaced environment or pin"
                    status, _, _ = contract.http_json(base + "/restart", token=contract.TOKEN, method="POST", timeout=30)
                    assert status == 200
                else:
                    originals = [file_identity(p) for p in unchanged]
                status, live, _ = contract.http_json(base + "/status", token=contract.TOKEN)
                assert status == 200 and live["running"]
                if not generation:
                    assert live['startup'] == 'ready' and live['readiness']['default_agent'], live['readiness']
                proc = contract.read_process_identity(live["pid"])
                [directory] = [Path(os.fsdecode(x.split(b"=", 1)[1])) for x in proc["environ"]
                               if x.startswith(b"QWENPAW_CONSOLE_STATIC_DIR=")]
                store = paths["var"] / "official-console"
                assert directory.parent == store / version, (directory, store, [(p.name, oct(p.stat().st_mode))
                    for p in (store, store / version) if p.exists()])
                assert (directory / "index.html").read_bytes() == content
                assert directory.stat().st_mode & 0o777 == 0o555
                assert (directory / "index.html").stat().st_mode & 0o777 == 0o444
                cached = next((paths["var"] / "uv-cache-v2").glob(
                    "archive-v0/*/qwenpaw/console/index.html"
                ))
                assert cached.read_bytes() == b"official-console\n"
                assert not installed.samefile(cached), "patched files must be independent of uv cache"
                assert legacy_cached.read_bytes() == b"legacy-patched-console\n"
                assert (paths["var"] / "qwenpaw-version").read_text().strip() == version
                assert retained.read_bytes() == b"retained-user-data\n"
                venv = paths["home"] / "venv"
                pip_log = paths["var"] / "qwenpaw-upgrade.log.pip"
                evidence = ((venv / "pyvenv.cfg").read_bytes(), pip_log.stat().st_mtime_ns)
                receipt = venv / ".qwenpaw-components.json"
                if not generation:
                    initial = evidence
                    first = receipt.read_bytes() if receipt.exists() else None
                else:
                    assert evidence == initial, "a Console-only change recreated the environment or ran pip/uv"
                    before_components = json.loads(first)["components"]
                    after_components = json.loads(receipt.read_bytes())["components"]
                    assert set(after_components) == {"dependencies", "backend", "entry_auth", "official_console", "dsh_web"}
                    assert before_components == after_components
                    assert "console/index.html" not in json.loads(first)["files"]
                    assert receipt.stat().st_mode & 0o777 == 0o600
                    assert all(len(v) == 64 for v in after_components.values())
                print(f"LOCKED_INSTALL_PASS {version} generation {generation}: isolated cache and retained data")

            backend = destination / "payload/app/component_fixture.py"
            backend.write_bytes(b"VERSION = 1\n")
            manifest["files"].append({"path": "app/component_fixture.py", "original_sha256": None,
                                      "sha256": hashlib.sha256(backend.read_bytes()).hexdigest()})
            manifest_path = destination / "manifest.json"
            manifest_path.write_text(json.dumps(manifest))
            valid = receipt.read_bytes()
            broken = json.loads(valid)
            del broken["files"]["app/bootstrap.lock"]
            receipt.write_text(json.dumps(broken))
            try:
                _, before, _ = contract.http_json(base + "/status", token=contract.TOKEN)
                task = contract.submit_install(base, version, index_url)
                denied = contract.wait_install_terminal(base, supervisor, log_path, task)
                assert denied["phase"] == "failed" and "组件回执" in denied["error"], denied
                _, after, _ = contract.http_json(base + "/status", token=contract.TOKEN)
                assert before["pid"] == after["pid"] and after["running"]
            finally:
                receipt.write_bytes(valid)
            task = contract.submit_install(base, version, index_url)
            snapshot = contract.wait_install_terminal(base, supervisor, log_path, task)
            assert snapshot["phase"] == "done", snapshot
            latest = json.loads(receipt.read_bytes())["components"]
            assert {k for k in latest if latest[k] != after_components[k]} == {"backend", "official_console"}
            assert (installed.parents[1] / "app/component_fixture.py").read_bytes() == backend.read_bytes()
            assert pip_log.stat().st_mtime_ns == initial[1] and installed.read_bytes() == b"official-console\n"
            assert (directory / "index.html").read_bytes() == content
            print(f"COMPONENTS_PASS {version}: incomplete receipt refused, backend-only update reused locked environment")

            active_inode = installed.stat().st_ino
            entry = paths["var"] / "entry-login-default.v1"
            entry.write_bytes(b"bound\n")
            try:
                status, before, _ = contract.http_json(base + "/status", token=contract.TOKEN)
                assert status == 200 and before["running"]
                status, rejected, _ = contract.http_json(base + "/restart", token=contract.TOKEN, method="POST")
                assert status == 409 and "入口鉴权" in str(rejected), rejected
                task = contract.submit_install(base, version, index_url)
                denied = contract.wait_install_terminal(base, supervisor, log_path, task)
                assert denied["phase"] == "failed" and "入口鉴权" in denied["error"], denied
                status, after, _ = contract.http_json(base + "/status", token=contract.TOKEN)
                assert status == 200 and before["pid"] == after["pid"] and after["running"]
                assert installed.stat().st_ino == active_inode and pip_log.stat().st_mtime_ns == initial[1]
                print(f"COMPONENTS_PASS {version}: Console-only delta, missing entry protocol rejected before stop")
            finally:
                entry.unlink()
            status, before, _ = contract.http_json(base + "/status", token=contract.TOKEN)
            assert status == 200 and before.get("running") and int(before["pid"]) > 0, before
            missing = root / "missing.lock"
            lock.rename(missing)
            try:
                task = contract.submit_install(base, "v" + version.upper(), index_url)
                assert not contract.FAILURES, contract.FAILURES
                failed = contract.wait_install_terminal(base, supervisor, log_path, task)
                assert failed["seq"] > snapshot["seq"] and failed["phase"] == "failed", failed
                assert failed["resolved_version"] == version and "requirements.lock" in failed["error"], failed
                status, after, _ = contract.http_json(base + "/status", token=contract.TOKEN)
                assert status == 200 and after.get("running") and after["pid"] == before["pid"], after
                assert (paths["var"] / "qwenpaw-version").read_text() == version + "\n"
                assert installed.stat().st_ino == active_inode and retained.read_bytes() == b"retained-user-data\n"
                print(f"LOCKED_INSTALL_PASS {version}: missing lock rejected before stopping pid {before['pid']}")
            finally:
                missing.rename(lock)
            cached.write_bytes(b"unknown-cache-change\n")
            task = contract.submit_install(base, version, index_url)
            snapshot = contract.wait_install_terminal(base, supervisor, log_path, task)
            assert snapshot.get("phase") == "failed", snapshot
            assert "官方内核文件已被修改" in snapshot.get("error", ""), snapshot
            assert not snapshot.get("recovery_required"), snapshot
            status, payload, _ = contract.http_json(base + "/status", token=contract.TOKEN)
            assert status == 200 and payload.get("running"), payload
            assert installed.stat().st_ino == active_inode
            assert installed.read_bytes() == b"official-console\n"
            assert (paths["var"] / "qwenpaw-version").read_text().strip() == version
            assert retained.read_bytes() == b"retained-user-data\n"
            assert not list(paths["home"].glob(".venv.staging.*"))
            assert not list(paths["home"].glob(".venv.transaction.*"))
            print(f"LOCKED_INSTALL_PASS {version}: unknown cache changes rejected and previous environment restored")

            status, stopped, _ = contract.http_json(base + "/stop", token=contract.TOKEN, method="POST", timeout=20)
            assert status == 200 and stopped.get("success"), stopped
            for damaged in (True, False):
                if not damaged:
                    cached.write_bytes(b"official-console\n")
                task = contract.submit_install(base, snapshot["resolved_version"], index_url)
                assert not contract.FAILURES, contract.FAILURES
                previous_seq = snapshot["seq"]
                snapshot = contract.wait_install_terminal(base, supervisor, log_path, task)
                assert snapshot["seq"] > previous_seq, snapshot
                assert snapshot["phase"] == ("failed" if damaged else "done"), snapshot
                assert not snapshot.get("recovery_required"), snapshot
                if damaged:
                    assert "官方内核文件已被修改" in snapshot["error"], snapshot
                    assert installed.stat().st_ino == active_inode
                status, payload, _ = contract.http_json(base + "/status", token=contract.TOKEN)
                assert status == 200 and payload["running"] is False, payload
                assert installed.read_bytes() == b"official-console\n" and retained.read_bytes() == b"retained-user-data\n"
                assert (paths["var"] / "qwenpaw-version").read_text().strip() == version
            print(f"LOCKED_INSTALL_PASS {version}: stopped service stays stopped after rollback and successful retry")
            before = pip_log.stat().st_mtime_ns
            lock.write_bytes(lock.read_bytes() + b"# locked dependency revision\n")
            manifest["files"][0]["sha256"] = hashlib.sha256(lock.read_bytes()).hexdigest()
            manifest_path.write_text(json.dumps(manifest))
            task = contract.submit_install(base, version, index_url)
            rebuilt = contract.wait_install_terminal(base, supervisor, log_path, task)
            assert rebuilt["phase"] == "done" and pip_log.stat().st_mtime_ns != before, rebuilt
            final = json.loads(receipt.read_bytes())["components"]
            assert {k for k in final if final[k] != latest[k]} == {"dependencies"}
            status, payload, _ = contract.http_json(base + "/status", token=contract.TOKEN)
            assert status == 200 and not payload["running"] and retained.read_bytes() == b"retained-user-data\n"
            print(f"COMPONENTS_PASS {version}: changed lock rebuilt dependencies while stopped")
            assert not payload['readiness']['default_agent'] and not payload['readiness']['protocol']
            budget = rebuilt['budget']
            assert 0 < budget['builds'] <= 2 and 0 < budget['downloads'] <= 8 and budget['rollback_secs'] >= 120
            assert rebuilt['peak_tree_rss_kb'] > 0
            status, started, _ = contract.http_json(base + '/start', token=contract.TOKEN, method='POST', timeout=30)
            assert status == 200 and started.get('success'), started
            def ready():
                code, live, _ = contract.http_json(base + '/status', token=contract.TOKEN)
                return live['readiness'] if code == 200 and live['startup'] == 'ready' else None
            layers = contract.wait_for(ready, timeout=15, description='first start after offline validation',
                                       process=supervisor, log_path=log_path)
            assert layers['process'] and layers['protocol'] and layers['default_agent'], layers
            assert not any(layers['optional_sdk_files'].values()), layers
            print(f"READINESS_PASS {version}: offline -> first start, optional SDKs absent; budget={budget}, peak_tree_rss_kb={rebuilt['peak_tree_rss_kb']}")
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
        for directory in (root / "trim/var/official-console").rglob("*"):
            if not directory.is_symlink() and directory.is_dir():
                directory.chmod(0o700)
        shutil.rmtree(root)


if __name__ == "__main__":
    for version, _ in shipping_patches():
        run_version(version)
    assert not contract.FAILURES, contract.FAILURES
