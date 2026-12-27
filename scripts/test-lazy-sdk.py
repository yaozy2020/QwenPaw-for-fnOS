#!/usr/bin/env python3
"""Lightweight deferred-SDK gate for a QwenPaw base-path payload directory.

    python3 scripts/test-lazy-sdk.py --patch-root patches/qwenpaw-2.3.1.post1-base-path
    python3 scripts/test-lazy-sdk.py --patch-root /path/to/payload --work-dir /tmp/lazy-gate

This gate adds no packages to requirements-console-static.txt. Inside that
existing isolated environment (fastapi, httpx, pydantic; no anthropic, google-genai
or playwright), it verifies manifest SHA256 entries and rejects top-level eager
imports of anthropic, google.genai or playwright.async_api via AST. It then runs
four fresh python -I -B child processes that execute the real payload modules
through normal import machinery: real httpx and stdlib helpers plus the pinned
upstream error_utils.py. Stand-ins are used only for modules absent from the tiny
environment (sibling/agent-scope helpers, openai/agentscope imports and synthetic
SDK files loaded from a temporary directory). A sys.meta_path Watch observer
(always returns None so normal file loading proceeds) checks that first SDK
imports run off the main thread without blocking an event-loop callback.

Only 2.3.1.post1 is required to ship deferred SDK imports. Retained payloads
(2.3.0.post1, 2.3.1) still have their payload hashes checked here and run their
unchanged Console static regressions via run-console-static-tests.py; their
post1-only lazy checks are reported as a conditional skip.

Real anthropic / google-genai / playwright / agentscope SDK behavior is verified
separately (not with SDK stand-ins) by scripts/test-deferred-sdk.py in a full
locked dependency environment:

    python3 scripts/test-deferred-sdk.py --python /path/to/venv/bin/python \
        --patch-root patches/qwenpaw-2.3.1.post1-base-path
"""

from __future__ import annotations

import argparse
import ast
import asyncio
import contextlib
import hashlib
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import textwrap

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
CHILD_TIMEOUT_SECONDS = 60

ERROR_UTILS_SHA256 = "192b432af7e2fc738b201841985f1d046d4bd6ea7950b337159b6e3bf5dc6f50"
ERROR_UTILS_SOURCE = r'''# -*- coding: utf-8 -*-
"""Shared helpers for normalizing provider SDK exceptions."""

from __future__ import annotations

import re
from collections.abc import Iterator
from typing import Any


_STREAMING_ERROR_STATUS_RE = re.compile(
    r"\bStreaming response failed\s*:\s*\[\s*([1-5]\d{2})\s*\]",
    re.IGNORECASE,
)

# Some OpenAI-compatible gateways report the real failure only inside the
# error text, for example "status_code=502, contact your administrator".
# Only client and server error codes are accepted, so a success code quoted
# in a message ("expected status_code=200") is never mistaken for a failure.
_GATEWAY_STATUS_CODE_RE = re.compile(
    r"\bstatus_code\s*=\s*([45]\d{2})\b",
    re.IGNORECASE,
)


def _as_http_status(value: Any) -> int | None:
    """Return *value* as a valid HTTP status code, if possible."""
    if isinstance(value, bool):
        return None
    try:
        status = int(value)
    except (TypeError, ValueError):
        return None
    return status if 100 <= status <= 599 else None


def _status_from_streaming_error_message(value: Any) -> int | None:
    """Extract a status from the explicit gateway streaming-error format."""
    if not isinstance(value, str):
        return None
    match = _STREAMING_ERROR_STATUS_RE.search(value)
    if match is None:
        return None
    return _as_http_status(match.group(1))


def _status_from_gateway_error_message(value: Any) -> int | None:
    """Extract a status a gateway reported in its own error text."""
    if not isinstance(value, str):
        return None
    match = _GATEWAY_STATUS_CODE_RE.search(value)
    if match is None:
        return None
    return _as_http_status(match.group(1))


def _iter_streaming_error_messages(exc: Exception) -> Iterator[Any]:
    """Yield message fields that may contain an in-stream HTTP status."""
    yield getattr(exc, "message", None)
    yield str(exc)

    for payload in (
        getattr(exc, "body", None),
        getattr(exc, "details", None),
    ):
        if isinstance(payload, str):
            yield payload
            continue
        if not isinstance(payload, dict):
            continue
        for container in (payload, payload.get("error")):
            if isinstance(container, dict):
                yield container.get("message")


def _status_from_error_messages(exc: Exception) -> int | None:
    """Extract a status a provider or gateway reported in an error message."""
    for message in _iter_streaming_error_messages(exc):
        status = _status_from_streaming_error_message(message)
        if status is not None:
            return status
        # A gateway that fails mid-stream may also report the status as
        # "status_code=502, ..." without the streaming-error wording.
        status = _status_from_gateway_error_message(message)
        if status is not None:
            return status
    return None


def extract_status_code(exc: Exception) -> int | None:
    """Best-effort HTTP status extraction across supported provider SDKs."""
    for value in (
        getattr(exc, "status_code", None),
        getattr(exc, "code", None),
    ):
        status = _as_http_status(value)
        if status is not None:
            return status

    response = getattr(exc, "response", None)
    for value in (
        getattr(response, "status_code", None),
        getattr(response, "status", None),
    ):
        status = _as_http_status(value)
        if status is not None:
            return status

    for payload in (
        getattr(exc, "body", None),
        getattr(exc, "details", None),
    ):
        if not isinstance(payload, dict):
            continue
        for container in (payload, payload.get("error")):
            if not isinstance(container, dict):
                continue
            for key in ("status_code", "code"):
                status = _as_http_status(container.get(key))
                if status is not None:
                    return status

    # Some OpenAI-compatible gateways return HTTP 200 and report the real
    # failure inside the SSE stream.  The OpenAI SDK raises a base APIError
    # for that event, with no status_code; certain gateways retain the status
    # only in a message such as "Streaming response failed: [503] ...".
    # Keep these fallbacks deliberately narrow to avoid treating unrelated
    # three-digit numbers in provider messages as HTTP status codes.
    return _status_from_error_messages(exc)


def is_request_body_too_large(exc: Exception) -> bool:
    """Identify body-size rejections without confusing token limits."""
    status = extract_status_code(exc)
    if status == 413:
        return True
    if status is not None and status < 400:
        return False
    message = " ".join(str(exc).lower().split())
    return any(
        marker in message
        for marker in (
            "error code: 413",
            "request entity too large",
            "request body too large",
            "request body is too large",
            "payload too large",
            "failed to buffer the request body: length limit exceeded",
        )
    )
'''


def is_hex_sha256(value) -> bool:
    return isinstance(value, str) and len(value) == 64 and all(c in "0123456789abcdef" for c in value)


def load_payload_manifest(patch_root: Path) -> tuple[dict, dict[str, dict]]:
    manifest_path = patch_root / "manifest.json"
    if manifest_path.is_symlink() or not manifest_path.is_file():
        raise ValueError(f"missing regular manifest.json in {patch_root}")
    import json

    manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
    if not isinstance(manifest, dict) or not isinstance(manifest.get("files"), list):
        raise ValueError(f"invalid manifest files list: {manifest_path}")
    entries: dict[str, dict] = {}
    for entry in manifest["files"]:
        if not isinstance(entry, dict) or not isinstance(entry.get("path"), str):
            raise ValueError(f"invalid manifest entry in {manifest_path}")
        path = entry["path"]
        parts = Path(path).parts
        if path.startswith("/") or ".." in parts or "\\" in path:
            raise ValueError(f"unsafe manifest path: {path!r}")
        if path in entries:
            raise ValueError(f"duplicate manifest path: {path}")
        if not is_hex_sha256(entry.get("sha256")):
            raise ValueError(f"invalid payload sha256 for {path}")
        entries[path] = entry
    return manifest, entries


def read_verified_payload(patch_root: Path, relative: str, entry: dict) -> bytes:
    target = patch_root / "payload" / relative
    if target.is_symlink() or not target.is_file():
        raise ValueError(f"missing regular payload file: {target}")
    resolved = target.resolve()
    if not resolved.is_relative_to((patch_root / "payload").resolve()):
        raise ValueError(f"payload path escapes root: {relative}")
    data = target.read_bytes()
    digest = hashlib.sha256(data).hexdigest()
    if digest != entry["sha256"]:
        raise ValueError(f"payload SHA256 mismatch for {relative}: {digest} != {entry['sha256']}")
    return data


def _is_type_checking(test: ast.expr) -> bool:
    return (isinstance(test, ast.Name) and test.id == "TYPE_CHECKING") or (
        isinstance(test, ast.Attribute) and test.attr == "TYPE_CHECKING"
    )


def _module_matches(module: str) -> bool:
    for root in ("anthropic", "google.genai", "playwright.async_api"):
        if module == root or module.startswith(root + "."):
            return True
    return False


def _import_in_node(node: ast.stmt) -> list[str]:
    found: list[str] = []
    if isinstance(node, ast.Import):
        for alias in node.names:
            if _module_matches(alias.name):
                found.append(alias.name)
    elif isinstance(node, ast.ImportFrom) and node.level == 0 and node.module:
        if _module_matches(node.module):
            found.append(node.module)
        elif node.module == "google":
            found.extend("google." + a.name for a in node.names if a.name == "genai")
        elif node.module == "playwright":
            found.extend("playwright." + a.name for a in node.names if a.name == "async_api")
    return found


def forbidden_top_level_sdk_imports(source: bytes | str) -> list[str]:
    """Return module-level imports of deferred SDKs, ignoring TYPE_CHECKING blocks and functions."""
    tree = ast.parse(source)
    found: list[str] = []

    def visit_statements(statements) -> None:
        for stmt in statements:
            if isinstance(stmt, (ast.FunctionDef, ast.AsyncFunctionDef, ast.ClassDef)):
                continue
            if isinstance(stmt, ast.If) and _is_type_checking(stmt.test):
                visit_statements(stmt.orelse)
                continue
            found.extend(_import_in_node(stmt))
            for field in ("body", "orelse", "finalbody"):
                block = getattr(stmt, field, None)
                if isinstance(block, list):
                    visit_statements(block)
            for handler in getattr(stmt, "handlers", []):
                visit_statements(handler.body)

    visit_statements(tree.body)
    return sorted(set(found))


def check_post1_payload(patch_root: Path) -> dict[str, bytes]:
    manifest, entries = load_payload_manifest(patch_root)
    version = manifest.get("base_version")
    if version != POST1_VERSION:
        for path, entry in entries.items():
            if path.startswith("app/") or path in LAZY_SDK_FILES:
                read_verified_payload(patch_root, path, entry)
        raise ValueError(f"non-post1 payload: {version}")
    files: dict[str, bytes] = {}
    for relative in LAZY_SDK_FILES:
        entry = entries.get(relative)
        if entry is None:
            raise ValueError(f"{version} payload is missing deferred SDK file: {relative}")
        data = read_verified_payload(patch_root, relative, entry)
        original = entry.get("original_sha256")
        if original is not None and (not is_hex_sha256(original) or original == entry["sha256"]):
            raise ValueError(f"{relative} manifest original_sha256 must differ from lazy payload sha256")
        eager = forbidden_top_level_sdk_imports(data)
        if eager:
            raise ValueError(f"{relative} has top-level eager SDK imports: {', '.join(eager)}")
        files[relative] = data
    return files


def _write(path: Path, content: str | bytes) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    if isinstance(content, str):
        path.write_text(textwrap.dedent(content).lstrip(), encoding="utf-8")
    else:
        path.write_bytes(content)


def build_lightweight_tree(base: Path, files: dict[str, bytes], runtime_dir: Path) -> tuple[Path, Path, Path]:
    """Write verified payload files plus minimal stand-ins for modules absent from the tiny lock."""
    src = base / "src"
    q = src / "qwenpaw"
    package_dirs = (
        "", "providers", "providers/adapters", "utils", "config", "browser",
        "browser/runtime", "browser/sdk", "browser/control_link",
        "browser/control_link/playwright",
    )
    for sub in package_dirs:
        directory = q / sub
        directory.mkdir(parents=True, exist_ok=True)
        (directory / "__init__.py").write_bytes(b"")
    for relative, data in files.items():
        _write(q / relative, data)

    digest = hashlib.sha256(ERROR_UTILS_SOURCE.encode("utf-8")).hexdigest()
    if digest != ERROR_UTILS_SHA256:
        raise ValueError(f"embedded error_utils.py digest mismatch: {digest}")
    _write(q / "providers/error_utils.py", ERROR_UTILS_SOURCE)

    _write(q / "providers/model_info.py", "def release_date(*args, **kwargs):\n    return None\n")
    _write(q / "providers/multimodal_prober.py", '''
        def __getattr__(name):
            if name.isupper():
                return b"" if name.startswith("_PROBE_") else 0
            def _placeholder(*args, **kwargs):
                return None
            return _placeholder
    ''')
    _write(q / "providers/capping_formatter.py", '''
        MAX_INLINE_MEDIA_BYTES = 16 * 1024 * 1024

        class _CappingAnthropicFormatter:
            def __init__(self, *args, **kwargs):
                pass

        class _CappingGeminiFormatter:
            def __init__(self, *args, **kwargs):
                pass
    ''')
    _write(q / "providers/provider.py", '''
        class Provider:
            def __init__(self, **kwargs):
                self.id = kwargs.pop("id", "")
                self.name = kwargs.pop("name", self.id)
                self.api_key = kwargs.pop("api_key", None)
                self.base_url = kwargs.pop("base_url", "")
                self.chat_model = kwargs.pop("chat_model", None)
                self.models = kwargs.pop("models", []) or []
                self.auth_mode = kwargs.pop("auth_mode", None)
                for key, value in kwargs.items():
                    setattr(self, key, value)

            @staticmethod
            def connection_error_message(exc):
                return str(exc)

        class ModelConnectionResult:
            def __init__(self, success=False, message="", **kwargs):
                self.success = success
                self.message = message
                self.__dict__.update(kwargs)

        class ModelInfo:
            def __init__(self, **kwargs):
                self.__dict__.update(kwargs)
    ''')
    _write(q / "utils/io_utils.py", '''
        import asyncio

        async def run_sync_io(operation, /, *args, **kwargs):
            return await asyncio.to_thread(operation, *args, **kwargs)

        async def make_dirs_async(*args, **kwargs):
            return None
    ''')
    _write(q / "utils/logging.py", "def sanitize_log_value(value):\n    return value\n")
    _write(q / "providers/adapters/cache_policy.py",
           "def mark_stable_prefix(value, *args, **kwargs):\n    return value\n")
    _write(q / "providers/adapters/wire_protocol.py",
           "def anthropic_base_url(url):\n    return url\n")
    _write(q / "providers/adapters/request_context.py",
           "def with_session_header(*args, **kwargs):\n    return lambda fn: fn\n")

    _write(q / "constant.py", f"WORKING_DIR = {str(runtime_dir / 'qwenpaw-working')!r}\n")
    _write(q / "config/context.py",
           f"def get_current_workspace_dir(*args, **kwargs):\n    return {str(runtime_dir / 'workspace')!r}\n")
    _write(q / "browser/errors.py", '''
        class BrowserError(Exception):
            def __init__(self, *args, **kwargs):
                super().__init__(str(kwargs.get("reason") or (args[0] if args else "browser error")))

        class ErrorCategory:
            FATAL = "fatal"

        class ErrorCause:
            API_MISUSE = "api_misuse"

        def fatal(*args, **kwargs):
            return BrowserError(*args, **kwargs)
    ''')
    _write(q / "browser/runtime/managed_playwright.py",
           "def ensure_managed_chromium():\n    return (True, '', 0.0)\n")
    _write(q / "browser/sdk/contracts.py", "class LocatorStep:\n    pass\n")
    _write(q / "browser/runtime/links.py", "def register_local(*args, **kwargs):\n    return None\n")
    _write(q / "browser/runtime/ports.py", "class EventSink:\n    pass\n")
    _write(q / "browser/control_link/identity.py", '''
        OwnerKey = tuple

        def require_owner(params):
            workspace = str(params.get("workspace_id") or "")
            session = str(params.get("session_id") or "")
            if not workspace or not session:
                raise ValueError("missing owner identity")
            return workspace, session
    ''')
    for module in ("cdp_tree.py", "cdp_verbs.py"):
        _write(q / "browser/control_link" / module, '''
            def __getattr__(name):
                def _fn(*args, **kwargs):
                    return None
                return _fn
        ''')

    stubs = base / "stubs"
    (stubs / "agentscope").mkdir(parents=True, exist_ok=True)
    (stubs / "agentscope/__init__.py").write_bytes(b"")
    _write(stubs / "agentscope/model.py", '''
        class ChatModelBase:
            def __init__(self, *args, **kwargs):
                self.__dict__.update(kwargs)

        class AnthropicChatModel(ChatModelBase):
            class Parameters:
                def __init__(self, **kwargs):
                    self.max_tokens = kwargs.get("max_tokens")
                    self.thinking_enable = kwargs.get("thinking_enable")
                    self.thinking_budget = kwargs.get("thinking_budget")

            def __init__(self, credential=None, model="", **kwargs):
                super().__init__(credential=credential, model=model, **kwargs)
                self.credential = credential
                self.model = model
                self._qp_cached_client = None
                self._qp_cached_client_key = ()
    ''')
    _write(stubs / "openai/__init__.py", '''
        class OpenAIError(Exception):
            def __init__(self, message="openai error", **kwargs):
                super().__init__(message)
                self.status_code = kwargs.get("status_code")
                self.body = kwargs.get("body")
                self.message = message

        class RateLimitError(OpenAIError):
            pass

        class APIConnectionError(OpenAIError):
            pass

        class APITimeoutError(OpenAIError):
            pass

        class InternalServerError(OpenAIError):
            pass
    ''')

    sdks = base / "sdks"
    _write(sdks / "anthropic.py", '''
        class APIError(Exception):
            pass

        class APIConnectionError(APIError):
            pass

        class APITimeoutError(APIError):
            pass

        class InternalServerError(APIError):
            pass

        class RateLimitError(APIError):
            pass

        class DefaultAsyncHttpxClient:
            def __init__(self, **kwargs):
                pass

        class AsyncAnthropic:
            def __init__(self, **kwargs):
                self.closed = False

            async def close(self):
                self.closed = True
    ''')
    _write(sdks / "google/__init__.py", "")
    _write(sdks / "google/genai/__init__.py", '''
        from . import errors, types

        class Client:
            def __init__(self, **kwargs):
                self.kwargs = kwargs
    ''')
    _write(sdks / "google/genai/errors.py", '''
        class APIError(Exception):
            def __init__(self, code=None, response_json=None, message=None):
                super().__init__(message or "genai api error")
                self.code = code
    ''')
    _write(sdks / "google/genai/types.py", "MARKER = 'genai-types'\n")
    _write(sdks / "playwright/__init__.py", "")
    _write(sdks / "playwright/async_api.py", '''
        from types import SimpleNamespace

        Page = type("Page", (), {})

        class _Playwright:
            def __init__(self):
                self.chromium = SimpleNamespace(name="chromium")
                self.stopped = False

            async def stop(self):
                self.stopped = True

        class _Starter:
            async def start(self):
                return _Playwright()

        def async_playwright():
            return _Starter()
    ''')
    return src, stubs, sdks


WATCH_HELPER_SOURCE = r'''
class SdkWatch:
    def __init__(self, loop):
        import threading
        self.threading = threading
        self.loop = loop
        self.seen = []
        self.threads = []
        self.events = threading.Event()

    def find_spec(self, name, path=None, target=None):
        if name in ("anthropic", "google.genai", "playwright.async_api"):
            thread = self.threading.current_thread()
            assert thread is not self.threading.main_thread(), f"{name} imported on main thread"
            ack = self.threading.Event()
            self.loop.call_soon_threadsafe(ack.set)
            assert ack.wait(timeout=5), f"event loop unresponsive during {name} import"
            self.seen.append(name)
            self.threads.append(thread.name)
        return None
'''


def run_child(case: str, package_src: Path, stubs: Path, sdks: Path) -> int:
    """Runs inside a fresh `python -I -B` child process."""
    import threading
    from types import SimpleNamespace
    from unittest.mock import AsyncMock, patch

    sys.path.insert(0, str(sdks))
    sys.path.insert(1, str(stubs))
    sys.path.insert(2, str(package_src))
    for name in list(sys.modules):
        assert not (name == "anthropic" or name.startswith("anthropic.")
                    or name == "google.genai" or name.startswith("google.genai.")
                    or name == "playwright.async_api" or name.startswith("playwright.async_api.")), name

    loop = asyncio.new_event_loop()
    asyncio.set_event_loop(loop)
    watch = None
    if case != "model-policy":
        watch_ns: dict = {}
        exec(compile(WATCH_HELPER_SOURCE, "<sdk-watch>", "exec"), watch_ns)
        watch = watch_ns["SdkWatch"](loop)
        sys.meta_path.insert(0, watch)

    async def empty():
        if False:
            yield

    try:
        if case == "model-policy":
            import httpx
            import openai

            from qwenpaw.providers.model_error_policy import classify_model_error

            assert classify_model_error(TimeoutError()).kind == "transient"
            assert classify_model_error(httpx.ReadTimeout("slow")).kind == "transient"
            rate = classify_model_error(openai.RateLimitError("rate"))
            assert rate.kind == "rate_limited" and rate.retryable and rate.fallback_eligible
            assert classify_model_error(openai.APIConnectionError("conn")).kind == "transient"
            assert classify_model_error(ValueError("plain")).kind == "unknown"
            assert "anthropic" not in sys.modules, "classify_model_error imported anthropic"

            import anthropic as loaded_anthropic

            assert classify_model_error(loaded_anthropic.APIConnectionError()).kind == "transient"
            assert classify_model_error(loaded_anthropic.APITimeoutError()).kind == "transient"
            assert classify_model_error(loaded_anthropic.InternalServerError()).kind == "transient"
            assert classify_model_error(loaded_anthropic.RateLimitError()).kind == "rate_limited"
        elif case == "anthropic":
            import qwenpaw.providers.anthropic_provider as module

            assert "anthropic" not in sys.modules
            try:
                module.__getattr__("definitely_missing_attribute")
            except AttributeError:
                pass
            else:
                raise AssertionError("module __getattr__ must raise AttributeError for unknown names")

            from qwenpaw.providers.model_error_policy import classify_model_error

            provider = module.AnthropicProvider(
                id="anthropic", name="anthropic", api_key="fixture",
                base_url="http://127.0.0.1", chat_model="AnthropicChatModel",
            )
            client = SimpleNamespace(
                models=SimpleNamespace(list=AsyncMock(return_value=empty())),
                close=AsyncMock(), aclose=AsyncMock(),
            )

            async def check():
                with patch.object(module.AnthropicProvider, "_client", return_value=client):
                    result = await provider.check_connection()
                assert result[0], result

            loop.run_until_complete(check())
            assert "anthropic" in sys.modules
            assert "google.genai" not in sys.modules and "playwright.async_api" not in sys.modules
            import anthropic as real_anthropic

            assert module.anthropic is real_anthropic
            assert watch.seen == ["anthropic"], watch.seen
            assert classify_model_error(real_anthropic.APIConnectionError()).kind == "transient"
            assert classify_model_error(real_anthropic.RateLimitError()).kind == "rate_limited"
        elif case == "gemini":
            import qwenpaw.providers.gemini_provider as module

            assert "google.genai" not in sys.modules and "anthropic" not in sys.modules
            provider = module.GeminiProvider(
                id="gemini", name="gemini", api_key="fixture",
                base_url="http://127.0.0.1", chat_model="GeminiChatModel",
            )
            client = SimpleNamespace(
                models=SimpleNamespace(list=AsyncMock(return_value=empty())),
                close=AsyncMock(), aclose=AsyncMock(),
            )
            client.aio = client

            async def check():
                with patch.object(module.GeminiProvider, "_client", return_value=client):
                    result = await provider.check_connection()
                assert result[0], result

            loop.run_until_complete(check())
            import google.genai as genai_mod
            import google.genai.errors as errors_mod
            import google.genai.types as types_mod

            assert "google.genai" in sys.modules and "anthropic" not in sys.modules
            assert "playwright.async_api" not in sys.modules
            assert module.genai is genai_mod
            assert module.genai_errors is errors_mod
            assert module.genai_types is types_mod
            assert watch.seen == ["google.genai"], watch.seen
        elif case == "playwright":
            import qwenpaw.browser.control_link.playwright.adapter as module

            assert "playwright.async_api" not in sys.modules and "anthropic" not in sys.modules
            link = module.PlaywrightControlLink()

            async def check():
                try:
                    with patch.object(link, "_create_session_context", new=AsyncMock(return_value=object())):
                        reply = await link._m_open_session(dict(
                            workspace_id="local", session_id="offline",
                            context="incognito", channel="chrome",
                        ))
                    assert reply["session_id"] == "offline", reply
                    assert link._pw.chromium.name == "chromium"
                    assert watch.seen == ["playwright.async_api"], watch.seen
                    pw = link._pw
                    await pw.stop()
                    assert pw.stopped
                finally:
                    if link in module._LIVE:
                        module._LIVE.remove(link)

            loop.run_until_complete(check())
            assert "playwright.async_api" in sys.modules
            assert "anthropic" not in sys.modules and "google.genai" not in sys.modules
        else:
            raise ValueError(f"unknown lightweight child case: {case}")
        if watch is not None:
            assert watch.threads and all(t != threading.main_thread().name for t in watch.threads)
    finally:
        if watch is not None:
            sys.meta_path.remove(watch)
        loop.close()
    print(f"LAZY_SDK_CHILD_PASS {case}", flush=True)
    return 0


def check_external_work_dir(path: Path) -> Path:
    resolved = path.resolve()
    if resolved.is_relative_to(ROOT):
        raise ValueError(f"work directory must be outside the repository: {resolved}")
    resolved.mkdir(parents=True, exist_ok=True)
    return resolved


@contextlib.contextmanager
def external_work_directory(requested: Path | None):
    candidates: list[Path] = []
    if requested is not None:
        directory = check_external_work_dir(requested)
        with tempfile.TemporaryDirectory(prefix="run-", dir=directory) as temporary:
            yield Path(temporary)
        return
    for value in (os.environ.get("TMPDIR"), os.environ.get("TEMP"), os.environ.get("TMP"), "/tmp", "/var/tmp"):
        if not value:
            continue
        candidate = Path(value).resolve()
        if candidate.is_dir() and not candidate.is_relative_to(ROOT):
            try:
                with tempfile.TemporaryDirectory(prefix="qwenpaw-lazy-sdk-gate-", dir=candidate) as temporary:
                    yield Path(temporary)
                return
            except PermissionError:
                continue
    raise ValueError("no writable temporary directory outside the repository")


CHILD_CASES = ("model-policy", "anthropic", "gemini", "playwright")


def run_gate(patch_root: Path, work: Path) -> int:
    patch_root = patch_root.resolve()
    manifest, entries = load_payload_manifest(patch_root)
    version = manifest.get("base_version")
    if version != POST1_VERSION:
        for path, entry in entries.items():
            if path.startswith("app/") or path in LAZY_SDK_FILES:
                read_verified_payload(patch_root, path, entry)
        print(f"LAZY_SDK_GATE_CONDITIONAL_SKIP version={version} reason=deferred-sdk-only-in-{POST1_VERSION}", flush=True)
        return 0

    files = check_post1_payload(patch_root)
    print(f"LAZY_SDK_PAYLOAD_VERIFIED version={version} files={len(files)} manifest_sha256_verified=1", flush=True)
    run_dir = Path(tempfile.mkdtemp(prefix="tree-", dir=work))
    runtime_dir = run_dir / "runtime"
    for sub in ("home", "tmp", "workspace"):
        (runtime_dir / sub).mkdir(parents=True, exist_ok=True)
    src, stubs, sdks = build_lightweight_tree(run_dir, files, runtime_dir)

    failed = False
    for case in CHILD_CASES:
        env = {
            "PATH": os.environ.get("PATH", "/usr/bin:/bin"),
            "HOME": str(runtime_dir / "home"),
            "TMPDIR": str(runtime_dir / "tmp"),
            "TEMP": str(runtime_dir / "tmp"),
            "TMP": str(runtime_dir / "tmp"),
            "PYTHONDONTWRITEBYTECODE": "1",
            "LANG": "C.UTF-8",
        }
        cmd = [
            sys.executable, "-I", "-B", str(Path(__file__).resolve()), "--_child", case,
            "--package-src", str(src), "--stubs", str(stubs), "--sdks", str(sdks),
        ]
        try:
            result = subprocess.run(cmd, cwd=work, env=env, capture_output=True, text=True, timeout=CHILD_TIMEOUT_SECONDS)
        except subprocess.TimeoutExpired:
            print(f"LAZY_SDK_CHILD_TIMEOUT {case} after {CHILD_TIMEOUT_SECONDS}s", file=sys.stderr, flush=True)
            failed = True
            continue
        if result.returncode != 0 or f"LAZY_SDK_CHILD_PASS {case}" not in result.stdout:
            print(f"LAZY_SDK_CHILD_FAIL {case} exit={result.returncode}", file=sys.stderr, flush=True)
            if result.stdout:
                print(result.stdout[-4000:], file=sys.stderr, flush=True)
            if result.stderr:
                print(result.stderr[-4000:], file=sys.stderr, flush=True)
            failed = True
        else:
            print(f"LAZY_SDK_CHILD_PASS {case} (fresh process)", flush=True)
    if failed:
        return 1
    print("LAZY_SDK_GATE_PASS", flush=True)
    return 0


def main(argv=None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--patch-root", type=Path, help="payload directory containing manifest.json and payload/")
    parser.add_argument("--work-dir", type=Path, help="external base directory for temporary test files")
    parser.add_argument("--_child", help=argparse.SUPPRESS)
    parser.add_argument("--package-src", type=Path, help=argparse.SUPPRESS)
    parser.add_argument("--stubs", type=Path, help=argparse.SUPPRESS)
    parser.add_argument("--sdks", type=Path, help=argparse.SUPPRESS)
    args = parser.parse_args(argv)
    if args._child is not None:
        return run_child(args._child, args.package_src, args.stubs, args.sdks)
    if args.patch_root is None:
        parser.error("--patch-root is required")
    try:
        with external_work_directory(args.work_dir) as work:
            return run_gate(args.patch_root, work)
    except (OSError, ValueError, SyntaxError) as error:
        print(f"Lazy SDK gate failed: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
