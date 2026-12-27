#!/usr/bin/env python3
"""Real-SDK deferred-import regressions for the 2.3.1.post1 shipping payload.

Unlike scripts/test-lazy-sdk.py (the lightweight CI gate run in the tiny
requirements-console-static.txt venv with controlled stand-ins for absent
packages), this script uses the REAL anthropic, google-genai, playwright,
agentscope, openai and httpx packages installed by the locked QwenPaw
requirements. Each scenario runs in its own fresh `python -I -B` subprocess.

Two ways to supply the tested 2.3.1.post1 package with the shipping payload:

1. Overlay mode (default; never modifies the base environment):
   locate the pristine qwenpaw==2.3.1.post1 package installed in --python, verify
   the base files against manifest original_sha256, build a private symlink-farm
   overlay and write the exact payload bytes (verified against manifest sha256)
   for every manifest file entry, then apply manifest delete_files.

       python3 scripts/test-deferred-sdk.py \
           --python /path/to/full-venv/bin/python \
           --patch-root patches/qwenpaw-2.3.1.post1-base-path

2. Installed / prepared package mode (e.g. after a real installer run):
   --module-root names an existing complete qwenpaw package directory whose 5
   deferred-SDK files must already byte-match the manifest payload entries.

       python3 scripts/test-deferred-sdk.py \
           --python /path/to/venv/bin/python \
           --patch-root patches/qwenpaw-2.3.1.post1-base-path \
           --module-root /path/to/site-packages/qwenpaw

Offline full-dependency environment recipe (no network; uses existing local
materials from compat-231-post1, all outputs placed in an external directory):

    COMP=/path/to/compat-231-post1
    W="$PWD/build/lazy-sdk-bench"
    mkdir -p "$W"/{home,tmp,cache,uv-cache}
    HOME="$W/home" TMPDIR="$W/tmp" XDG_CACHE_HOME="$W/cache" \
        UV_CACHE_DIR="$W/uv-cache" UV_LINK_MODE=copy \
        "$COMP/tools/uv" venv --python python3.12 --offline "$W/venv"
    HOME="$W/home" TMPDIR="$W/tmp" \
        UV_CACHE_DIR="$W/uv-cache" UV_LINK_MODE=copy \
        "$COMP/tools/uv" pip install --offline --no-index \
        --find-links "$COMP/offline-index/files" \
        --python "$W/venv/bin/python" --require-hashes \
        -r patches/qwenpaw-2.3.1.post1-base-path/payload/app/requirements.lock
    python3 -B scripts/test-deferred-sdk.py --python "$W/venv/bin/python" \
        --patch-root patches/qwenpaw-2.3.1.post1-base-path

The script clears TRIM_*, wizard_* and PYTHONPATH, sets HOME/TMPDIR and the three
QwenPaw working/secret/dependency-state directories to isolated per-scenario
folders, and never contacts a real model API, downloads a browser or touches a
real NAS service. Every scenario must print its pass marker and exit 0 within
--timeout; skips or timeouts are failures.
"""

from __future__ import annotations

import argparse
import asyncio
import hashlib
import importlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import threading
from types import SimpleNamespace
from typing import Any
from unittest.mock import AsyncMock, patch

ROOT = Path(__file__).resolve().parents[1]
POST1_VERSION = "2.3.1.post1"
LAZY_SDK_FILES = (
    "providers/anthropic_provider.py",
    "providers/gemini_provider.py",
    "providers/adapters/anthropic.py",
    "providers/model_error_policy.py",
    "browser/control_link/playwright/adapter.py",
)
SDK_TARGETS = ("anthropic", "google.genai", "playwright.async_api")
SCENARIOS = (
    "service-import",
    "anthropic-first-use",
    "anthropic-adapter",
    "gemini-first-use",
    "playwright-first-use",
)
DEFAULT_TIMEOUT = 150


def _has_sdk_modules() -> list[str]:
    loaded = []
    for name in sys.modules:
        if any(name == target or name.startswith(target + ".") for target in SDK_TARGETS):
            loaded.append(name)
    return sorted(loaded)


class RealSdkWatch:
    """Meta-path observer: records first imports of the 3 SDKs and delegates to the real loader."""

    def __init__(self, loop: asyncio.AbstractEventLoop) -> None:
        self.loop = loop
        self.seen: list[str] = []
        self.threads: list[str] = []

    def find_spec(self, name, path=None, target=None):
        if name in SDK_TARGETS:
            thread = threading.current_thread()
            if thread is threading.main_thread():
                raise AssertionError(f"{name} imported on main thread instead of worker thread")
            ack = threading.Event()
            self.loop.call_soon_threadsafe(ack.set)
            if not ack.wait(timeout=10):
                raise AssertionError(f"event loop blocked during {name} first import")
            self.seen.append(name)
            self.threads.append(thread.name)
        return None


def _module_sha256(module) -> str:
    path = Path(module.__file__).resolve()
    if path.is_symlink():
        raise AssertionError(f"tested module resolved to symlink: {path}")
    return hashlib.sha256(path.read_bytes()).hexdigest()


def _verify_module_origins(overlay_root: Path, expected_sha: dict[str, str], relatives: list[str]) -> None:
    overlay_resolved = overlay_root.resolve()
    for relative in relatives:
        module_name = "qwenpaw." + relative[:-3].replace("/", ".")
        module = importlib.import_module(module_name)
        module_path = Path(module.__file__).resolve()
        if not module_path.is_relative_to(overlay_resolved) or module_path.is_symlink():
            raise AssertionError(f"{module_name} loaded outside tested overlay: {module_path}")
        if _module_sha256(module) != expected_sha[relative]:
            raise AssertionError(f"{module_name} bytes differ from manifest payload sha256")


def _fake_anthropic_client():
    async def empty():
        if False:
            yield

    client = SimpleNamespace(
        models=SimpleNamespace(list=AsyncMock(return_value=empty())),
        close=AsyncMock(),
        aclose=AsyncMock(),
    )
    client.aio = client
    return client


async def _scenario_service_import() -> None:
    import qwenpaw.cli.app_cmd  # noqa: F401
    import qwenpaw.app._app  # noqa: F401

    loaded = _has_sdk_modules()
    if loaded:
        raise AssertionError(f"service import eagerly loaded SDK modules: {loaded}")

    from qwenpaw.providers.anthropic_provider import AnthropicProvider  # noqa: F401
    from qwenpaw.providers.gemini_provider import GeminiProvider  # noqa: F401
    from qwenpaw.providers.model_error_policy import classify_model_error
    from qwenpaw.providers.adapters.anthropic import AnthropicModel  # noqa: F401
    from qwenpaw.browser.control_link.playwright.adapter import PlaywrightControlLink  # noqa: F401

    loaded = _has_sdk_modules()
    if loaded:
        raise AssertionError(f"provider/control modules eagerly loaded SDKs: {loaded}")

    timeout_decision = classify_model_error(TimeoutError())
    if timeout_decision.kind != "transient" or not timeout_decision.retryable or not timeout_decision.fallback_eligible:
        raise AssertionError(f"TimeoutError decision changed: {timeout_decision}")
    if "anthropic" in sys.modules:
        raise AssertionError("classify_model_error(TimeoutError) imported anthropic")

    import httpx
    import openai

    if classify_model_error(httpx.ReadTimeout("slow")).kind != "transient":
        raise AssertionError("httpx.ReadTimeout must remain transient")
    if classify_model_error(httpx.RemoteProtocolError("cut")).kind != "transient":
        raise AssertionError("httpx.RemoteProtocolError must remain transient")
    request = httpx.Request("GET", "http://127.0.0.1/v1/models")
    openai_cases = [
        (openai.RateLimitError("rate", response=httpx.Response(429, request=request), body=None), "rate_limited"),
        (openai.APIConnectionError(request=request), "transient"),
        (openai.APITimeoutError(request=request), "transient"),
        (openai.InternalServerError("srv", response=httpx.Response(500, request=request), body=None), "transient"),
    ]
    for exc, expected_kind in openai_cases:
        decision = classify_model_error(exc)
        if decision.kind != expected_kind:
            raise AssertionError(f"{type(exc).__name__} classified as {decision.kind}, expected {expected_kind}")
    if _has_sdk_modules():
        raise AssertionError(f"non-anthropic error classification loaded deferred SDKs: {_has_sdk_modules()}")


async def _scenario_anthropic_first_use() -> None:
    loop = asyncio.get_running_loop()
    watch = RealSdkWatch(loop)
    sys.meta_path.insert(0, watch)
    try:
        import httpx

        import qwenpaw.providers.anthropic_provider as provider_module
        from qwenpaw.providers.model_error_policy import classify_model_error

        if "anthropic" in sys.modules:
            raise AssertionError("importing anthropic_provider loaded anthropic")

        provider = provider_module.AnthropicProvider(
            id="anthropic", name="anthropic", api_key="fixture",
            base_url="http://127.0.0.1", chat_model="AnthropicChatModel",
        )
        client = _fake_anthropic_client()
        with patch.object(provider_module.AnthropicProvider, "_client", return_value=client):
            result = await provider.check_connection()
        if not result[0]:
            raise AssertionError(f"Anthropic check_connection failed: {result}")

        if "anthropic" not in sys.modules:
            raise AssertionError("check_connection did not import anthropic")
        if "google.genai" in sys.modules or "playwright.async_api" in sys.modules:
            raise AssertionError(f"unexpected other SDK loaded: {_has_sdk_modules()}")
        if watch.seen != ["anthropic"]:
            raise AssertionError(f"expected one lazy anthropic first-load, saw {watch.seen}")
        import anthropic

        if provider_module.anthropic is not anthropic:
            raise AssertionError("module public attribute .anthropic does not return the anthropic module")
        try:
            getattr(provider_module, "missing_public_sdk_attr")
        except AttributeError:
            pass
        else:
            raise AssertionError("module __getattr__ must raise AttributeError for unknown attributes")

        request = httpx.Request("GET", "http://127.0.0.1/v1/messages")
        error_cases = [
            (anthropic.APIConnectionError(request=request), "transient"),
            (anthropic.APITimeoutError(request=request), "transient"),
            (anthropic.InternalServerError("boom", response=httpx.Response(500, request=request), body=None), "transient"),
            (anthropic.RateLimitError("rate", response=httpx.Response(429, request=request), body=None), "rate_limited"),
        ]
        for exc, expected_kind in error_cases:
            decision = classify_model_error(exc)
            if decision.kind != expected_kind:
                raise AssertionError(f"real {type(exc).__name__} -> {decision.kind}, expected {expected_kind}")

        real_client = await asyncio.to_thread(provider._client)
        if not isinstance(real_client, anthropic.AsyncAnthropic):
            raise AssertionError(f"_client returned unexpected type: {type(real_client)}")
        await real_client.close()
    finally:
        sys.meta_path.remove(watch)


async def _scenario_anthropic_adapter() -> None:
    import qwenpaw.providers.adapters.anthropic as adapter_module

    if "anthropic" in sys.modules:
        raise AssertionError("importing providers.adapters.anthropic eagerly loaded anthropic")

    from agentscope.credential import AnthropicCredential

    model = adapter_module.AnthropicModel(
        credential=AnthropicCredential(api_key="fixture", base_url="http://127.0.0.1/v1"),
        model="claude-sonnet-4-5",
    )
    client = await model._request_client()
    import anthropic

    if not isinstance(client, anthropic.AsyncAnthropic):
        raise AssertionError(f"adapter _request_client returned {type(client)}")
    again = await model._request_client()
    if again is not client:
        raise AssertionError("adapter did not reuse its cached client for unchanged credentials")
    await client.close()
    if not client.is_closed():
        raise AssertionError("adapter client did not close cleanly")


async def _scenario_gemini_first_use() -> None:
    loop = asyncio.get_running_loop()
    watch = RealSdkWatch(loop)
    sys.meta_path.insert(0, watch)
    try:
        import qwenpaw.providers.gemini_provider as provider_module

        if "google.genai" in sys.modules or "anthropic" in sys.modules:
            raise AssertionError("importing gemini_provider eagerly loaded an SDK")

        provider = provider_module.GeminiProvider(
            id="gemini", name="gemini", api_key="fixture",
            base_url="http://127.0.0.1", chat_model="GeminiChatModel",
        )
        client = _fake_anthropic_client()
        with patch.object(provider_module.GeminiProvider, "_client", return_value=client):
            result = await provider.check_connection()
        if not result[0]:
            raise AssertionError(f"Gemini check_connection failed: {result}")

        import google.genai as genai_module
        import google.genai.errors as genai_errors
        import google.genai.types as genai_types

        if "google.genai" not in sys.modules or "anthropic" in sys.modules or "playwright.async_api" in sys.modules:
            raise AssertionError(f"unexpected SDK state after Gemini first use: {_has_sdk_modules()}")
        if watch.seen != ["google.genai"]:
            raise AssertionError(f"expected one lazy google.genai parent load, saw {watch.seen}")
        if provider_module.genai is not genai_module:
            raise AssertionError("public .genai attribute mismatch")
        if provider_module.genai_errors is not genai_errors:
            raise AssertionError("public .genai_errors attribute mismatch")
        if provider_module.genai_types is not genai_types:
            raise AssertionError("public .genai_types attribute mismatch")

        api_error = genai_errors.APIError(code=503, response_json={"error": {"message": "unavailable"}})
        failing_client = _fake_anthropic_client()
        failing_client.models.list = AsyncMock(side_effect=api_error)
        with patch.object(provider_module.GeminiProvider, "_client", return_value=failing_client):
            failed = await provider.check_connection()
        if failed[0] is not False or "Failed to connect to Google Gemini API" not in failed[1]:
            raise AssertionError(f"genai APIError branch not preserved: {failed}")

        real_client = await asyncio.to_thread(provider._client)
        if real_client is None:
            raise AssertionError("Gemini _client returned None")
        await real_client.aio.aclose()
        real_client.close()
    finally:
        sys.meta_path.remove(watch)


async def _scenario_playwright_first_use() -> None:
    loop = asyncio.get_running_loop()
    watch = RealSdkWatch(loop)
    sys.meta_path.insert(0, watch)
    link = None
    try:
        import qwenpaw.browser.control_link.playwright.adapter as adapter_module

        if "playwright.async_api" in sys.modules:
            raise AssertionError("importing playwright adapter eagerly loaded playwright.async_api")

        link = adapter_module.PlaywrightControlLink()
        try:
            with patch.object(link, "_create_session_context", new=AsyncMock(return_value=object())):
                reply = await link._m_open_session(dict(
                    workspace_id="local", session_id="offline", context="incognito", channel="chrome",
                ))
            if reply.get("session_id") != "offline" or link._pw is None or link._pw.chromium.name != "chromium":
                raise AssertionError(f"unexpected open_session result: {reply}")
            if watch.seen != ["playwright.async_api"]:
                raise AssertionError(f"expected one lazy playwright.async_api load, saw {watch.seen}")
            if "anthropic" in sys.modules or "google.genai" in sys.modules:
                raise AssertionError(f"unrelated SDK loaded during playwright first use: {_has_sdk_modules()}")
        finally:
            if link._pw is not None:
                pw = link._pw
                link._pw = None
                await pw.stop()
            if link in adapter_module._LIVE:
                adapter_module._LIVE.remove(link)
    except Exception:
        if link is not None and link in adapter_module._LIVE:
            adapter_module._LIVE.remove(link)
        raise
    finally:
        sys.meta_path.remove(watch)


SCENARIO_FUNCS = {
    "service-import": _scenario_service_import,
    "anthropic-first-use": _scenario_anthropic_first_use,
    "anthropic-adapter": _scenario_anthropic_adapter,
    "gemini-first-use": _scenario_gemini_first_use,
    "playwright-first-use": _scenario_playwright_first_use,
}


def run_worker(scenario: str, overlay_root: Path, expected_sha: dict[str, str]) -> int:
    sys.path.insert(0, str(overlay_root))
    asyncio.run(SCENARIO_FUNCS[scenario]())
    _verify_module_origins(overlay_root, expected_sha, list(LAZY_SDK_FILES))
    print(f"SDK_DEFERRED_SCENARIO_PASS {scenario}", flush=True)
    return 0


def _find_base_package(python: Path) -> tuple[Path, str]:
    probe = (
        "import importlib.metadata, importlib.util, json; "
        "spec = importlib.util.find_spec('qwenpaw'); "
        "assert spec is not None and spec.submodule_search_locations; "
        "print(json.dumps({'root': spec.submodule_search_locations[0], "
        "'version': importlib.metadata.version('qwenpaw')}))"
    )
    result = subprocess.run([str(python), "-I", "-B", "-c", probe], capture_output=True, text=True, timeout=30)
    if result.returncode != 0:
        raise ValueError(f"--python cannot locate qwenpaw package: {result.stderr.strip()}")
    info = json.loads(result.stdout.strip().splitlines()[-1])
    return Path(info["root"]).resolve(), info["version"]


def _load_post1_payload(patch_root: Path) -> tuple[dict, dict[str, dict]]:
    manifest_path = patch_root / "manifest.json"
    if manifest_path.is_symlink() or not manifest_path.is_file():
        raise ValueError(f"missing regular manifest.json in {patch_root}")
    manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
    if manifest.get("base_version") != POST1_VERSION:
        raise ValueError(f"deferred SDK regression targets {POST1_VERSION} payload, got {manifest.get('base_version')}")
    entries = {}
    for entry in manifest["files"]:
        if entry["path"] in entries:
            raise ValueError(f"duplicate manifest path: {entry['path']}")
        entries[entry["path"]] = entry
    for relative in LAZY_SDK_FILES:
        if relative not in entries:
            raise ValueError(f"manifest is missing deferred SDK payload file: {relative}")
    return manifest, entries


def _verified_payload_bytes(patch_root: Path, relative: str, entry: dict) -> bytes:
    target = patch_root / "payload" / relative
    if target.is_symlink() or not target.is_file():
        raise ValueError(f"missing regular payload file: {target}")
    data = target.read_bytes()
    if hashlib.sha256(data).hexdigest() != entry["sha256"]:
        raise ValueError(f"payload sha256 mismatch for {relative}")
    return data


def build_overlay(patch_root: Path, manifest: dict, entries: dict[str, dict], base_root: Path, destination: Path) -> Path:
    overlay_root = destination / "qwenpaw"
    for root, dirs, files in os.walk(base_root):
        dirs[:] = sorted(d for d in dirs if d != "__pycache__")
        rel = Path(root).relative_to(base_root)
        target_dir = overlay_root / rel
        target_dir.mkdir(parents=True, exist_ok=True)
        for name in files:
            if name.endswith((".pyc", ".pyo")):
                continue
            os.symlink(Path(root) / name, target_dir / name)

    for relative in LAZY_SDK_FILES:
        base_file = base_root / relative
        known = {entries[relative].get("original_sha256"), entries[relative]["sha256"]} - {None}
        if not base_file.is_file() or hashlib.sha256(base_file.read_bytes()).hexdigest() not in known:
            raise ValueError(f"base package file for {relative} is neither upstream original nor shipping payload")

    for entry in manifest["files"]:
        relative = entry["path"]
        data = _verified_payload_bytes(patch_root, relative, entry)
        target = overlay_root / relative
        if not target.resolve().is_relative_to(overlay_root.resolve()) and not target.is_symlink():
            raise ValueError(f"overlay target escapes root: {relative}")
        target.parent.mkdir(parents=True, exist_ok=True)
        target.unlink(missing_ok=True)
        target.write_bytes(data)
    for entry in manifest.get("delete_files", []):
        target = overlay_root / entry["path"]
        if target.is_symlink() or target.is_file():
            target.unlink()
    return destination


def main(argv=None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--python", type=Path, help="Python 3.12 executable of a full locked QwenPaw environment")
    parser.add_argument("--patch-root", type=Path, default=ROOT / "patches" / f"qwenpaw-{POST1_VERSION}-base-path")
    parser.add_argument("--module-root", type=Path, help="existing complete qwenpaw package dir already carrying the payload")
    parser.add_argument("--work-dir", type=Path, help="existing external directory to hold temporary test roots")
    parser.add_argument("--timeout", type=float, default=DEFAULT_TIMEOUT, help="per-scenario timeout in seconds")
    parser.add_argument("--scenario", help=argparse.SUPPRESS)
    parser.add_argument("--overlay-root", type=Path, help=argparse.SUPPRESS)
    parser.add_argument("--expect-sha", type=Path, help=argparse.SUPPRESS)
    args = parser.parse_args(argv)

    if args.scenario is not None:
        return run_worker(args.scenario, args.overlay_root, json.loads(args.expect_sha.read_text(encoding="utf-8")))

    if sys.version_info[:2] != (3, 12):
        print("test-deferred-sdk.py requires Python 3.12 to match the locked QwenPaw runtime", file=sys.stderr)
        return 1
    python = Path(os.path.abspath(args.python or sys.executable))
    if not python.is_file():
        print(f"--python not found: {python}", file=sys.stderr)
        return 1

    patch_root = args.patch_root.resolve()
    try:
        manifest, entries = _load_post1_payload(patch_root)
        expected_sha = {rel: entries[rel]["sha256"] for rel in LAZY_SDK_FILES}
        if args.work_dir is not None:
            base_work = args.work_dir.resolve()
            if base_work.is_relative_to(ROOT):
                raise ValueError("--work-dir must be outside the repository")
            base_work.mkdir(parents=True, exist_ok=True)
            temp_ctx = tempfile.TemporaryDirectory(prefix="deferred-sdk-", dir=base_work)
        else:
            temp_ctx = tempfile.TemporaryDirectory(prefix="qwenpaw-deferred-sdk-")

        with temp_ctx as temporary:
            work = Path(temporary)
            if args.module_root is not None:
                package_root = args.module_root.resolve()
                overlay_parent = package_root.parent
                if package_root.name != "qwenpaw" or not (package_root / "__init__.py").is_file():
                    raise ValueError(f"invalid --module-root: {package_root}")
                for relative, digest in expected_sha.items():
                    data = _verified_payload_bytes(patch_root, relative, entries[relative])
                    target = package_root / relative
                    if not target.is_file() or target.read_bytes() != data:
                        raise ValueError(f"--module-root file does not match shipping payload: {target}")
                tested_root = package_root
            else:
                base_root, base_version = _find_base_package(python)
                if base_version != POST1_VERSION:
                    raise ValueError(f"--python has qwenpaw=={base_version}, expected {POST1_VERSION}")
                overlay_parent = work / "overlay"
                overlay_parent.mkdir()
                build_overlay(patch_root, manifest, entries, base_root, overlay_parent)
                tested_root = overlay_parent / "qwenpaw"

            expect_path = work / "expected-sha256.json"
            expect_path.write_text(json.dumps(expected_sha), encoding="utf-8")
            failed = False
            for scenario in SCENARIOS:
                scenario_dir = work / f"scenario-{scenario}"
                for sub in ("home", "tmp", "cache", "xdg-config", "work", "secret", "deps"):
                    (scenario_dir / sub).mkdir(parents=True, exist_ok=True)
                env = {
                    "PATH": os.environ.get("PATH", "/usr/bin:/bin"),
                    "HOME": str(scenario_dir / "home"),
                    "TMPDIR": str(scenario_dir / "tmp"),
                    "TMP": str(scenario_dir / "tmp"),
                    "TEMP": str(scenario_dir / "tmp"),
                    "XDG_CACHE_HOME": str(scenario_dir / "cache"),
                    "XDG_CONFIG_HOME": str(scenario_dir / "xdg-config"),
                    "QWENPAW_WORKING_DIR": str(scenario_dir / "work"),
                    "QWENPAW_SECRET_DIR": str(scenario_dir / "secret"),
                    "QWENPAW_DEPENDENCY_STATE_DIR": str(scenario_dir / "deps"),
                    "PYTHONDONTWRITEBYTECODE": "1",
                    "LANG": "C.UTF-8",
                }
                cmd = [
                    str(python), "-I", "-B", str(Path(__file__).resolve()),
                    "--scenario", scenario, "--overlay-root", str(tested_root.parent),
                    "--expect-sha", str(expect_path),
                ]
                try:
                    result = subprocess.run(cmd, cwd=scenario_dir, env=env, capture_output=True, text=True, timeout=args.timeout)
                except subprocess.TimeoutExpired:
                    print(f"FAIL scenario={scenario}: timed out after {args.timeout}s", file=sys.stderr, flush=True)
                    failed = True
                    continue
                if result.returncode != 0 or f"SDK_DEFERRED_SCENARIO_PASS {scenario}" not in result.stdout:
                    print(f"FAIL scenario={scenario} exit={result.returncode}", file=sys.stderr, flush=True)
                    if result.stdout:
                        print(result.stdout[-6000:], file=sys.stderr, flush=True)
                    if result.stderr:
                        print(result.stderr[-6000:], file=sys.stderr, flush=True)
                    failed = True
                else:
                    print(f"PASS scenario={scenario} marker=SDK_DEFERRED_SCENARIO_PASS", flush=True)
            if failed:
                return 1
            print(f"SDK_DEFERRED_ALL_PASS scenarios={len(SCENARIOS)} tested_package={tested_root}", flush=True)
            return 0
    except (OSError, ValueError, subprocess.TimeoutExpired) as error:
        print(f"Deferred SDK regression failed: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
