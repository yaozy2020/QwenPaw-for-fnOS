#!/usr/bin/env python3
import argparse
from email.parser import BytesHeaderParser
import hashlib
import io
import json
from pathlib import Path
import shutil
import tarfile
import zipfile

from shipping_patch import SOURCE_COMMITS

BACKEND_FILES = (
    "app/_app.py",
    "app/auth.py",
    "app/rate_limiter.py",
    "app/requirements.lock",
    "app/bootstrap.lock",
    "app/requirements.in",
    "app/constraints.txt",
    "app/base_path.py",
    "app/console_static.py",
    "app/channels/ingress.py",
    "app/routers/auth.py",
    "app/routers/agent_scoped.py",
    "app/routers/providers.py",
    "app/routers/voice.py",
    "browser/control_link/chrome/ws_handler.py",
    "cli/http.py",
    "cli/desktop_cmd.py",
    "cli/env_cmd.py",
    "channel_protocol/models.py",
    "official_channels/voice-0.1.0.zip",
    "pawapp/deps.py",
)
PR8719_RUNTIME_FILES = (
    "app/api_server.py",
    "app/routers/remote_access.py",
    "cli/hub_cmd.py",
    "cli/main.py",
    "cli/providers_cmd.py",
    "cli/update_cmd.py",
    "config/config.py",
    "config/utils.py",
    "envs/registry.py",
    "plugins/_channel_ingress.py",
    "plugins/channel_ingress.py",
    "remote_access/enrollment.py",
    "remote_access/operation_dispatcher.py",
)
EXTRA_CLIENTS = ("agents/tools/agent_management.py", "utils/startup_display.py",
                 "agents/memory/proactive/proactive_responder.py", "envs/store.py",
                 "tauri/entry.py", "utils/runtime_api.py")
POST1_FILES = ("app/fnos_entry.py", "cli/auto.py", "cli/cron_cmd.py", "cli/doctor_checks.py",
               "cli/plugin_commands.py", "cli/process_utils.py", "cli/agents_cmd.py", "cli/app_cmd.py",
               "cli/channels_cmd.py", "cli/chats_cmd.py", "cli/skills_cmd.py", *EXTRA_CLIENTS)
POST1_LAZY_SDK_FILES = (
    "providers/anthropic_provider.py",
    "providers/gemini_provider.py",
    "providers/adapters/anthropic.py",
    "providers/model_error_policy.py",
    "browser/control_link/playwright/adapter.py",
)
PREVIOUS_SHA256 = {
    "app/_app.py": ["38541ce134eb38f7ec64a82125365400cc2f3ca69ea5aef86b6f1ba42500877c"],
    "app/base_path.py": ["d4a4091d8a9832b6cb09ab3985c69b0927c5817570dbf31ba79638e7513687f1"],
}


def sha256(data):
    return hashlib.sha256(data).hexdigest()


def safe_relative(value, console_only=False):
    if not isinstance(value, str):
        raise ValueError("patch path must be a string")
    parts = value.split("/")
    allowed_roots = (
        "app",
        "browser",
        "channel_protocol",
        "cli",
        "console",
        "official_channels",
        "pawapp",
    )
    if (
        len(value) > 4096
        or len(parts) < 2
        or (
            parts[0] not in allowed_roots
            and (console_only or value not in EXTRA_CLIENTS + PR8719_RUNTIME_FILES + POST1_LAZY_SDK_FILES)
        )
        or any(part in ("", ".", "..") for part in parts)
        or any(char in value for char in ("\\", ":"))
        or any(ord(char) < 32 or 127 <= ord(char) <= 159 for char in value)
    ):
        raise ValueError(f"unsafe patch path: {value!r}")
    return value


def valid_digest(value):
    if not isinstance(value, str) or len(value) != 64 or any(
        char not in "0123456789abcdefABCDEF" for char in value
    ):
        raise ValueError("patch manifest contains an invalid SHA256")
    return value.lower()


def merge_previous_manifest(previous, manifest, base_version):
    if manifest.get("schema_version") != 1 or manifest.get("base_version") != base_version:
        raise ValueError(f"previous patch manifest is not schema 1 / QwenPaw {base_version}")
    paths = set()
    for key in ("files", "delete_files"):
        for entry in manifest.get(key, []):
            relative = safe_relative(entry["path"], console_only=key == "delete_files")
            if relative in paths:
                raise ValueError(f"duplicate previous patch path: {relative}")
            paths.add(relative)
            values = previous.setdefault(relative, [])
            primary = entry["sha256"] if key == "files" else entry["original_sha256"]
            for value in [primary, *entry.get("previous_sha256", [])]:
                value = valid_digest(value)
                if value not in values:
                    values.append(value)


def previous_patch_hashes(fpks, manifests=(), base_version="2.3.0"):
    # The original three builds used these legacy digests. A new version has no
    # predecessors unless an earlier manifest for that exact version is supplied.
    previous = {name: list(values) for name, values in PREVIOUS_SHA256.items()} if base_version in {
        "2.3.0", "2.3.0.post1", "2.3.1b2"
    } else {}
    patch_directory = f"qwenpaw-{base_version}-base-path"
    for fpk in fpks:
        with tarfile.open(fpk, "r:gz") as outer:
            app_data = outer.extractfile("app.tgz").read()
        with tarfile.open(fileobj=io.BytesIO(app_data), mode="r:gz") as archive:
            member = next(
                item for item in archive.getmembers()
                if item.name.endswith(f"/patches/{patch_directory}/manifest.json")
            )
            manifest = json.load(archive.extractfile(member))
        merge_previous_manifest(previous, manifest, base_version)
    for path in manifests:
        merge_previous_manifest(previous, json.loads(path.read_text(encoding="utf-8-sig")), base_version)
    return previous


def add_previous_hashes(entry, relative, previous):
    values = {valid_digest(value) for value in previous.get(relative, [])}
    if values:
        entry["previous_sha256"] = sorted(values)


def bundled_voice(source, original):
    # The official wheel, not the plugin marketplace, defines the archive inventory.
    out = io.BytesIO()
    with zipfile.ZipFile(io.BytesIO(original)) as wheel_zip, zipfile.ZipFile(out, "w") as patched:
        for name in sorted(wheel_zip.namelist()):
            parts = name.split("/")
            if parts[0] != "voice" or any(p in ("", ".", "..") for p in parts) or "\\" in name:
                raise ValueError(f"unexpected bundled Voice member: {name!r}")
            info = zipfile.ZipInfo(name)
            info.create_system = 3
            info.external_attr = 0o100644 << 16
            patched.writestr(info, (source / "plugins/channel" / name).read_bytes(),
                             compress_type=zipfile.ZIP_DEFLATED, compresslevel=9)
    return out.getvalue()


def console_sources(console):
    if console.is_symlink() or not console.is_dir():
        raise ValueError("console payload must be a real directory")
    result = {}
    pending = [console]
    while pending:
        directory = pending.pop()
        for path in sorted(directory.iterdir()):
            if path.is_symlink():
                raise ValueError(f"console payload contains a symlink: {path}")
            if path.is_dir():
                pending.append(path)
            elif path.is_file():
                relative = safe_relative(
                    f"console/{path.relative_to(console).as_posix()}", console_only=True
                )
                result[relative] = path
            else:
                raise ValueError(f"console payload contains a special file: {path}")
    if "console/index.html" not in result:
        raise ValueError("console payload is missing index.html")
    return result


def check_release(archive, source, version):
    metadata = [name for name in archive.namelist() if name.endswith(".dist-info/METADATA")]
    if len(metadata) != 1:
        raise ValueError("expected exactly one wheel METADATA file")
    headers = BytesHeaderParser().parsebytes(archive.read(metadata[0]))
    if headers.get_all("Name") != ["qwenpaw"] or headers.get_all("Version") != [version]:
        raise ValueError(f"expected the official qwenpaw {version} wheel")
    version_file = "qwenpaw/__version__.py"
    if (source / "src" / version_file).read_bytes() != archive.read(version_file):
        raise ValueError("source version does not match the official wheel")


def main():
    parser = argparse.ArgumentParser(
        description="Build a version-matched QwenPaw fnOS base-path compatibility payload."
    )
    parser.add_argument("--source", type=Path, required=True)
    parser.add_argument("--official-wheel", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--console", type=Path, required=True)
    parser.add_argument("--version", choices=SOURCE_COMMITS, default="2.3.0")
    parser.add_argument("--previous-patch", type=Path, action="append", default=[])
    parser.add_argument("--previous-manifest", type=Path, action="append", default=[])
    args = parser.parse_args()
    source = args.source.resolve()
    wheel = args.official_wheel.resolve()
    output = args.output.resolve()
    previous = previous_patch_hashes(args.previous_patch, args.previous_manifest, args.version)
    console_paths = console_sources(args.console.absolute())
    expected_output = f"qwenpaw-{args.version}-base-path"
    if output.name != expected_output:
        raise SystemExit(f"output directory must be named {expected_output}")

    files = []
    delete_files = []
    payload = {}
    with zipfile.ZipFile(wheel) as archive:
        check_release(archive, source, args.version)
        official = {
            name: archive.read(name)
            for name in archive.namelist()
            if not name.endswith("/")
        }
        voice_zips = sorted(
            name.removeprefix("qwenpaw/")
            for name in official
            if name.startswith("qwenpaw/official_channels/voice-") and name.endswith(".zip")
        )
        if len(voice_zips) != 1:
            raise ValueError("expected exactly one bundled voice archive")
        backend_files = tuple(
            voice_zips[0] if name.startswith("official_channels/voice-") else name
            for name in BACKEND_FILES
        )
        for relative in (
            *backend_files,
            *(POST1_FILES if args.version != "2.3.0" else ()),
            *(PR8719_RUNTIME_FILES if args.version in {"2.3.1", "2.3.1.post1"} else ()),
            *(POST1_LAZY_SDK_FILES if args.version == "2.3.1.post1" else ()),
        ):
            patched_path = source / "src/qwenpaw" / relative
            original_name = f"qwenpaw/{relative}"
            original = official.get(original_name)
            if args.version != "2.3.0" and relative.startswith("official_channels/voice-"):
                patched = bundled_voice(source, official[original_name])
            else:
                patched = patched_path.read_bytes()
            if original == patched:
                continue
            payload[relative] = patched
            entry = {
                "path": relative,
                "original_sha256": sha256(original) if original is not None else None,
                "sha256": sha256(patched),
            }
            add_previous_hashes(entry, relative, previous)
            files.append(entry)

        for relative, patched_path in sorted(console_paths.items()):
            patched = patched_path.read_bytes()
            original = official.get(f"qwenpaw/{relative}")
            payload[relative] = patched
            entry = {
                "path": relative,
                "original_sha256": sha256(original) if original is not None else None,
                "sha256": sha256(patched),
            }
            add_previous_hashes(entry, relative, previous)
            files.append(entry)

        # Compare against the complete Console input, including unchanged wheel files.
        # Only this explicit list is removed at runtime.
        obsolete = {
            name.removeprefix("qwenpaw/")
            for name in official
            if name.startswith("qwenpaw/console/")
        }
        obsolete.update(relative for relative in previous if relative.startswith("console/"))
        for relative in sorted(obsolete - console_paths.keys()):
            safe_relative(relative, console_only=True)
            original = official.get(f"qwenpaw/{relative}")
            known = sorted(previous.get(relative, []))
            entry = {
                "path": relative,
                "original_sha256": sha256(original) if original is not None else known[0],
            }
            add_previous_hashes(entry, relative, previous)
            delete_files.append(entry)

    if not files:
        raise SystemExit("no patch differences found")
    if output.exists():
        shutil.rmtree(output)
    for relative, data in payload.items():
        target = output / "payload" / relative
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_bytes(data)
        target.chmod(0o644)
    manifest = {
        "schema_version": 1,
        "base_version": args.version,
        "upstream_pr": 8719,
        "upstream_commit": SOURCE_COMMITS[args.version],
        "source_patch_sha256": sha256((Path(__file__).resolve().parents[1] / f"patches/qwenpaw-{args.version}-base-path-source.patch").read_bytes()),
        "official_wheel_sha256": sha256(wheel.read_bytes()),
        "console_complete": True,
        "files": files,
        "delete_files": delete_files,
    }
    if args.version == "2.3.1.post1":
        manifest.pop("upstream_pr")
    (output / "manifest.json").write_text(
        json.dumps(manifest, ensure_ascii=False, indent=2) + "\n",
        encoding="utf-8",
    )
    print(f"payload={output}")
    print(f"files={len(files)}")
    print(f"bytes={sum(len(data) for data in payload.values())}")


if __name__ == "__main__":
    main()
