#!/usr/bin/env bash
# audit-fpk.sh — 验证候选 FPK 的白名单、入口边界、执行位、架构和摘要。
# 用法: bash scripts/audit-fpk.sh /path/to/output.fpk
set -u

FPK="${1:-}"
if [[ $FPK == --check-supervisor ]]; then
    [[ $# == 3 && ( $2 == x86_64 || $2 == aarch64 ) && -f $3 && -x $3 ]] || {
        echo 'audit: 用法 audit-fpk.sh --check-supervisor {x86_64|aarch64} <可执行文件>' >&2
        exit 1
    }
elif [[ $# != 1 || ( $FPK != --self-test && ! -f $FPK ) ]]; then
    echo "audit: 用法 audit-fpk.sh <fpk路径> | --self-test | --check-supervisor <架构> <可执行文件>" >&2
    exit 1
fi

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
exec python3 - "$FPK" "$ROOT" "${@:2}" <<'PY'
import base64
import datetime
import hashlib
import io
import json
import os
import re
import shutil
import struct
import subprocess
import sys
import tarfile
import tempfile
import zlib

fpk_path, root, *check_args = sys.argv[1:]
sys.path.insert(0, os.path.join(root, 'scripts'))
from fnos_platform import BY_ARCH, check_lock
check_lock()
failures = []
MAX_EXPANDED = 128 * 1024 * 1024


def valid_supervisor(binary, arch):
    if len(binary) < 64 or binary[:7] != b"\x7fELF\x02\x01\x01":
        return False
    kind, machine = struct.unpack_from("<HH", binary, 16)
    if kind not in (2, 3) or arch not in BY_ARCH or machine != BY_ARCH[arch].elf_machine:
        return False
    phoff = struct.unpack_from("<Q", binary, 32)[0]
    phentsize, phnum = struct.unpack_from("<HH", binary, 54)
    if phoff < 64 or phentsize != 56 or not 0 < phnum <= 128 or phoff + phentsize * phnum > len(binary):
        return False
    entry = struct.unpack_from("<Q", binary, 24)[0]
    executable = False
    for index in range(phnum):
        segment, flags, offset, address, _, size, memory = struct.unpack_from(
            "<IIQQQQQ", binary, phoff + index * phentsize)
        if segment == 3 or (segment == 1 and (size > memory or offset + size > len(binary))):
            return False
        if segment == 1 and flags & 1 and entry and address <= entry < address + size:
            executable = True
    return executable


if fpk_path == "--check-supervisor":
    arch, path = check_args
    with open(path, 'rb') as stream:
        binary = stream.read(MAX_EXPANDED + 1)
    if len(binary) > MAX_EXPANDED or not valid_supervisor(binary, arch):
        raise SystemExit(f"audit: 非预期的 {arch} 静态 ELF 程序: {path}")
    print(f"arch={arch} sha256={hashlib.sha256(binary).hexdigest()}")
    raise SystemExit(0)


def report(condition, success, failure):
    if condition:
        print(f"    [ OK ] {success}")
    else:
        print(f"    [FAIL] {failure}")
        failures.append(failure)


def validate_patch_counts(files, delete_files):
    if not isinstance(files, list) or not files or len(files) > 2048:
        raise ValueError("base-path patch file count exceeds the allowed payload limit")
    if not isinstance(delete_files, list) or len(delete_files) > 12_288:
        raise ValueError("base-path patch delete list is invalid")


PATCH_PAYLOAD_ROOTS = {"app", "browser", "cli", "console", "pawapp"}
PATCH_EXTRA_FILES = {
    "agents/tools/agent_management.py", "utils/startup_display.py",
    "agents/memory/proactive/proactive_responder.py", "envs/store.py",
    "tauri/entry.py", "utils/runtime_api.py", "channel_protocol/models.py",
    "official_channels/voice-0.1.0.zip", "official_channels/voice-0.1.2.zip",
    "official_channels/voice-0.1.4.zip", "config/config.py", "config/utils.py",
    "envs/registry.py", "plugins/_channel_ingress.py", "plugins/channel_ingress.py",
    "remote_access/enrollment.py", "remote_access/operation_dispatcher.py",
    "providers/anthropic_provider.py", "providers/gemini_provider.py",
    "providers/adapters/anthropic.py", "providers/model_error_policy.py",
}


def validate_patch_payload_path(relative):
    if not isinstance(relative, str):
        raise ValueError(f"base-path patch payload path is invalid: {relative!r}")
    parts = relative.split("/")
    if ((parts[0] not in PATCH_PAYLOAD_ROOTS and relative not in PATCH_EXTRA_FILES)
            or len(parts) < 2 or len(relative) > 4096
            or any(part in {"", ".", ".."} for part in parts)
            or "\\" in relative or ":" in relative
            or any(ord(char) < 32 or 127 <= ord(char) <= 159 for char in relative)):
        raise ValueError(f"base-path patch payload path is invalid: {relative!r}")
    return relative


outer_files = {
    "app.tgz", "LICENSE", "ICON.PNG", "ICON_256.PNG", "manifest",
    "config/privilege", "config/resource",
    "wizard/config", "wizard/install", "wizard/uninstall", "wizard/upgrade",
    "cmd/main", "cmd/install_init", "cmd/install_callback",
    "cmd/upgrade_init", "cmd/upgrade_callback", "cmd/uninstall_init",
    "cmd/uninstall_callback", "cmd/config_init", "cmd/config_callback",
    "cmd/qwenpaw-supervisor",
}
outer_dirs = {"config", "wizard", "cmd"}
app_files = {
    "fnos-inventory.json", "bin/qwenpaw-supervisor", "config/privilege", "config/resource",
    "ui/config",
    "ui/images/console_64.png", "ui/images/console_256.png",
    "ui/images/icon_64.png", "ui/images/icon_256.png",
    "www/index.html", "www/index.html.gz", "www/index.html.br", "www/auth-callback.html",
}
app_dirs = {"bin", "config", "ui", "ui/images", "www"}
from shipping_patch import CONSOLE_STORAGE, TARGETS, gzip_originals, shipping_payloads
from shipping_console import payloads as builtin_payloads
builtin = {f'www/dsh-web/{path}': data for path, data in builtin_payloads().items()}
app_files.update(builtin)
app_dirs.update({'www/dsh-web', 'www/dsh-web/assets'})
expected_platform = os.environ.get('FPK_PLATFORM', 'x86')
if expected_platform not in TARGETS:
    raise SystemExit('audit: FPK_PLATFORM 只接受 x86 或 arm')
expected_arch, minimum = TARGETS[expected_platform]
patches = []
for base_version, directory, patch_manifest_bytes, source_files in shipping_payloads(platform=expected_platform):
    del source_files
    patch_root = f"www/patches/{directory.name}"
    patch_manifest = json.loads(patch_manifest_bytes)
    patches.append((base_version, patch_root, patch_manifest_bytes, patch_manifest))
    if patch_manifest.get("schema_version") != 1 or patch_manifest.get("base_version") != base_version:
        raise ValueError("unsupported base-path patch manifest")
    validate_patch_counts(patch_manifest.get("files"), patch_manifest.get("delete_files", []))
    app_files.add(f"{patch_root}/manifest.json")
    app_files.add(f"{patch_root}/console-storage")
    compressed = gzip_originals(patch_manifest)
    for entry in patch_manifest["files"]:
        relative = validate_patch_payload_path(entry["path"])
        if not re.fullmatch(r"[0-9a-f]{64}", entry["sha256"]):
            raise ValueError(f"invalid base-path patch digest: {relative!r}")
        if entry["original_sha256"] is not None and not re.fullmatch(
                r"[0-9a-f]{64}", entry["original_sha256"]):
            raise ValueError(f"invalid base-path original digest: {relative!r}")
        previous = entry.get("previous_sha256", [])
        if not isinstance(previous, list) or any(
                not isinstance(value, str) or not re.fullmatch(r"[0-9a-f]{64}", value)
                for value in previous):
            raise ValueError(f"invalid base-path previous digest: {relative!r}")
        payload_name = f"{patch_root}/payload/{relative}"
        if relative.startswith('console/'):
            if relative not in compressed:
                app_files.add(f"www/patches/console-sha256/{entry['sha256']}")
                app_dirs.add('www/patches/console-sha256')
            continue
        app_files.add(payload_name)
        parent = os.path.dirname(payload_name)
        while parent != patch_root:
            app_dirs.add(parent)
            parent = os.path.dirname(parent)
    delete_files = patch_manifest.get("delete_files", [])
    manifest_paths = {entry["path"] for entry in patch_manifest["files"]}
    for entry in delete_files:
        relative = entry["path"]
        parts = relative.split("/")
        if (parts[0] != "console" or len(parts) < 2
                or any(part in {"", ".", ".."} for part in parts) or "\\" in relative):
            raise ValueError(f"base-path delete path is invalid: {relative!r}")
        if relative in manifest_paths or not re.fullmatch(
                r"[0-9a-f]{64}", entry["original_sha256"]):
            raise ValueError(f"invalid base-path delete entry: {relative!r}")
    app_dirs.update({patch_root, os.path.dirname(patch_root)})


def safe_members(archive, expected_files, expected_dirs, label, executable_files=(), generated_files=()):
    files = {}
    dirs = set()
    seen = set()
    expanded = 0
    members = archive.getmembers()
    if len(members) > 4096:
        raise ValueError(f"{label}: excessive archive member count ({len(members)})")
    for member in members:
        raw_name = member.name
        if raw_name.endswith("/"):
            if not member.isdir():
                raise ValueError(f"{label}: non-directory path has trailing slash: {raw_name!r}")
            name = raw_name[:-1]
        else:
            name = raw_name
        parts = name.split("/")
        if (not name or name.startswith("/") or "\\" in name
                or any(part in ("", ".", "..") for part in parts)):
            raise ValueError(f"{label}: unsafe archive path {raw_name!r}")
        if name in seen:
            raise ValueError(f"{label}: duplicate archive member {name!r}")
        seen.add(name)
        mode = member.mode
        if mode & 0o7000:
            raise ValueError(f"{label}: setuid/setgid/sticky mode bits are not allowed: {name!r} ({mode:04o})")
        if mode & 0o022:
            raise ValueError(f"{label}: group/other writable mode is not allowed: {name!r} ({mode:04o})")
        if member.isdir():
            if mode not in (0o700, 0o755):
                raise ValueError(f"{label}: directory mode must be 0700 or 0755: {name!r} ({mode:04o})")
            dirs.add(name)
            continue
        if not member.isfile():
            raise ValueError(f"{label}: special/link member is not allowed: {name!r}")
        if name in executable_files:
            if mode != 0o755:
                raise ValueError(f"{label}: executable entry must be mode 0755: {name!r} ({mode:04o})")
        elif name in builtin:
            if mode != 0o444:
                raise ValueError(f'{label}: dsh-web file must be read-only: {name!r} ({mode:04o})')
        elif name in generated_files and mode in {0o600, 0o644, 0o700}:
            pass
        elif mode & 0o111:
            raise ValueError(f"{label}: ordinary file must not have execute bits: {name!r} ({mode:04o})")
        elif mode not in (0o600, 0o644):
            raise ValueError(f"{label}: ordinary file mode must be 0600 or 0644: {name!r} ({mode:04o})")
        if member.size < 0 or expanded + member.size > MAX_EXPANDED:
            raise ValueError(f"{label}: invalid or excessive expanded size")
        expanded += member.size
        files[name] = member
    if set(files) != expected_files:
        raise ValueError(
            f"{label}: file inventory differs; missing={sorted(expected_files - set(files))}, "
            f"unexpected={sorted(set(files) - expected_files)}"
        )
    if dirs != expected_dirs:
        raise ValueError(
            f"{label}: directory inventory differs; missing={sorted(expected_dirs - set(dirs))}, "
            f"unexpected={sorted(dirs - expected_dirs)}"
        )
    return files


def test_safe_members_modes():
    import tempfile

    cases = [
        ("accepts 0700 directories, 0755 entries, and 0600 data", {}, None),
        ("accepts 0755 directories and 0644 data", {"dir": 0o755, "data": 0o644}, None),
        ("rejects setuid", {"entry": 0o4755}, "setuid/setgid/sticky"),
        ("rejects setgid", {"dir": 0o2700}, "setuid/setgid/sticky"),
        ("rejects sticky", {"dir": 0o1700}, "setuid/setgid/sticky"),
        ("rejects group-write", {"data": 0o0664}, "group/other writable"),
        ("rejects other-write", {"data": 0o0646}, "group/other writable"),
        ("requires entries to be exactly 0755", {"entry": 0o0744}, "must be mode 0755"),
        ("accepts owner-only generated files", {"data": 0o700}, None, "data"),
        ("rejects executable ordinary files", {"data": 0o0744}, "must not have execute bits"),
        ("rejects unreasonable directory permissions", {"dir": 0o0500}, "directory mode must be 0700 or 0755"),
    ]
    failed = 0
    for label, overrides, expected_error, *generated in cases:
        modes = {"dir": 0o700, "entry": 0o755, "data": 0o600}
        modes.update(overrides)
        error_text = ""
        try:
            with tempfile.TemporaryDirectory() as tempdir:
                archive_path = os.path.join(tempdir, "members.tar.gz")
                with tarfile.open(archive_path, "w:gz") as test_archive:
                    for name, mode in modes.items():
                        member = tarfile.TarInfo(name)
                        member.mode = mode
                        if name == "dir":
                            member.type = tarfile.DIRTYPE
                            test_archive.addfile(member)
                        else:
                            member.size = 1
                            test_archive.addfile(member, io.BytesIO(b"x"))
                with tarfile.open(archive_path, "r:gz") as test_archive:
                    safe_members(
                        test_archive, {"entry", "data"}, {"dir"},
                        "self-test", executable_files={"entry"}, generated_files=set(generated),
                    )
        except Exception as error:
            error_text = str(error)
        accepted = not error_text
        passed = accepted if expected_error is None else (
            not accepted and expected_error in error_text
        )
        if passed:
            print(f"    [ OK ] mode self-test: {label}")
        else:
            detail = error_text or "archive was accepted"
            print(f"    [FAIL] mode self-test: {label}: {detail}")
            failed += 1
    if failed:
        print(f"audit: SELF-TEST FAILED ({failed} case(s))", file=sys.stderr)
        raise SystemExit(1)
    print(f"audit: SELF-TEST PASSED ({len(cases)} mode cases)")


def desktop_entry_checks(contents):
    try:
        desktop = json.loads(contents.decode("utf-8"))
        urls = desktop[".url"]
        console = urls["qwenpaw.console"]
        main_entry = urls["qwenpaw.main"]
        gateway_config_valid = (
            console.get("url") == "/app/qwenpaw/"
            and console.get("gatewayPrefix") == "/app/qwenpaw"
            and console.get("gatewaySocket") == "app.sock"
            and console.get("type") == "iframe"
            and console.get("allUsers") is False
            and console.get("control") == {"accessPerm": "editable"}
        )
        main_entry_valid = main_entry == {
            "title": "QwenPaw",
            "icon": "images/icon_{0}.png",
            "type": "iframe",
            "protocol": "",
            "url": "/app/qwenpaw/web/",
            "gatewayPrefix": "/app/qwenpaw",
            "gatewaySocket": "app.sock",
            "allUsers": False,
            "noDisplay": False,
            "control": {"accessPerm": "editable"},
        }
    except (UnicodeDecodeError, json.JSONDecodeError, KeyError, AttributeError, TypeError):
        return False, False
    return gateway_config_valid, main_entry_valid


def test_desktop_entries():
    with open(os.path.join(root, "app/ui/config"), "rb") as source:
        contents = source.read()
    assert desktop_entry_checks(contents) == (True, True), "source desktop gateway configuration must pass"
    cases = (
        ("url", "/cgi/ThirdParty/qwenpaw/index.cgi/"),
        ("gatewayPrefix", "/app/other"),
        ("gatewaySocket", "supervisor-control.sock"),
        ("type", "url"),
        ("allUsers", True),
        ("control", {"accessPerm": "readonly"}),
    )
    for field, value in cases:
        config = json.loads(contents)
        config[".url"]["qwenpaw.console"][field] = value
        assert desktop_entry_checks(json.dumps(config).encode()) == (False, True), field
        print(f"    [ OK ] desktop self-test: rejects console {field} drift")
    config = json.loads(contents)
    config[".url"]["qwenpaw.main"]["port"] = "18089"
    assert desktop_entry_checks(json.dumps(config).encode()) == (True, False), "main entry drift"
    for malformed in (b"not-json", b"null", b'[]', b'{".url": []}'):
        assert desktop_entry_checks(malformed) == (False, False), "malformed desktop configuration"
    print("audit: desktop SELF-TEST PASSED (source positive, 7 drift negatives, 4 malformed negatives)")


def test_static_elf_checks():
    header = bytearray(64)
    header[:7] = b"\x7fELF\x02\x01\x01"
    struct.pack_into("<Q", header, 32, 64)
    struct.pack_into("<HH", header, 54, 56, 1)
    assert not valid_supervisor(b"not an ELF", "x86_64")
    for arch, machine in (("x86_64", 62), ("aarch64", 183)):
        binary = header + bytes(56)
        struct.pack_into("<HH", binary, 16, 2, machine)
        struct.pack_into("<Q", binary, 24, 120)
        struct.pack_into("<IIQQQQQ", binary, 64, 1, 5, 0, 0, 0, 121, 121)
        binary.append(0)
        assert valid_supervisor(binary, arch)
        assert not valid_supervisor(binary, "x86_64" if arch == "aarch64" else "aarch64")
        assert not valid_supervisor(binary, "unknown")
        assert not valid_supervisor(binary[:-1], arch)
        for offset, value in ((16, 1), (24, 0), (24, 121), (32, 0), (56, 0), (64, 3), (68, 4), (96, 0)):
            bad = binary.copy()
            bad[offset] = value
            assert not valid_supervisor(bad, arch), (arch, offset)
    print("audit: static ELF SELF-TEST PASSED (x86_64/aarch64, wrong target, interpreter and malformed input)")


def payload(archive, members, name):
    source = archive.extractfile(members[name])
    if source is None:
        raise ValueError(f"cannot read archive member {name}")
    return source.read()


def active_lines(contents, label):
    try:
        text = contents.decode("utf-8")
    except UnicodeDecodeError as error:
        raise ValueError(f"{label} is not UTF-8: {error}") from error
    if not text.startswith("#!"):
        raise ValueError(f"{label} is missing a shebang")
    return [line.strip() for line in text.splitlines()
            if line.strip() and not line.lstrip().startswith("#")]


def located_wrapper(action, require_owner=False):
    slash = chr(92)
    owner_check = ' && { [ -O "$candidate" ] || [ "$(stat -Lc %u "$candidate")" = 0 ]; }' if require_owner else ""
    return [
        'APPDEST="${TRIM_APPDEST:-/var/apps/qwenpaw/target}"',
        "for candidate in " + slash,
        '"${APPDEST}/app/bin/qwenpaw-supervisor" ' + slash,
        '"${APPDEST}/bin/qwenpaw-supervisor" ' + slash,
        '"/var/apps/qwenpaw/target/bin/qwenpaw-supervisor" ' + slash,
        '"/var/apps/qwenpaw/app/bin/qwenpaw-supervisor"',
        "do",
        f'if [ -x "$candidate" ]{owner_check}; then',
        f'exec "$candidate" {action}',
        "fi",
        "done",
        'printf \'%s\\n\' "supervisor binary not found" >&2',
        "exit 127",
    ]


def upgrade_init_wrapper():
    return [
        'if [ -x "${0%/*}/qwenpaw-supervisor" ] && { [ -O "${0%/*}/qwenpaw-supervisor" ] || [ "$(stat -Lc %u "${0%/*}/qwenpaw-supervisor")" = 0 ]; }; then',
        'exec "${0%/*}/qwenpaw-supervisor" platform upgrade-init',
        "fi",
        *located_wrapper("platform upgrade-init", require_owner=True),
    ]


def platform_callback(action):
    if action in {"upgrade", "uninstall"}:
        return [
            'if [ -x "${0%/*}/qwenpaw-supervisor" ] && { [ -O "${0%/*}/qwenpaw-supervisor" ] || [ "$(stat -Lc %u "${0%/*}/qwenpaw-supervisor")" = 0 ]; }; then',
            f'exec "${{0%/*}}/qwenpaw-supervisor" platform {action}',
            "fi",
            "exit 127",
        ]
    lines = [
        'candidate=""',
        'if [ -n "${TRIM_APPDEST:-}" ]; then',
        'for candidate_path in "$TRIM_APPDEST/app/bin/qwenpaw-supervisor" "$TRIM_APPDEST/bin/qwenpaw-supervisor"; do',
        'if [ -x "$candidate_path" ]; then',
        'candidate=$candidate_path',
        "break",
        "fi",
        "done",
        "fi",
        'if [ -z "$candidate" ]; then',
        'for candidate_path in "/var/apps/qwenpaw/target/bin/qwenpaw-supervisor" "/var/apps/qwenpaw/app/bin/qwenpaw-supervisor"; do',
        'if [ -x "$candidate_path" ]; then',
        'candidate=$candidate_path',
        "break",
        "fi",
        "done",
        "fi",
        'if [ -z "$candidate" ]; then',
        "exit 127",
        "fi",
        'exec "$candidate" platform install',
    ]
    return lines


def test_lifecycle_wrappers():
    expected = {
        "main": located_wrapper('service "$@"'),
        "config_callback": located_wrapper("platform configure"),
        "config_init": located_wrapper("platform config-init"),
        "upgrade_init": upgrade_init_wrapper(),
        **{f"{action}_callback": platform_callback(action)
           for action in ("install", "upgrade", "uninstall")},
        "install_init": ["exit 0"],
        "uninstall_init": ["exit 0"],
    }
    expected["main"].insert(1, 'export QWENPAW_GATEWAY_SOCKET="${APPDEST}/app.sock"')
    for name, lines in expected.items():
        with open(os.path.join(root, "cmd", name), "rb") as source:
            contents = source.read()
        assert active_lines(contents, name) == lines, f"cmd/{name}: source must pass"
        for changed in (
            contents + b'\nprintf "unexpected operation"\n',
            contents.replace(b"exit 127", b"exit 1"),
            contents.replace(b'[ -O "${0%/*}/qwenpaw-supervisor" ]', b'true'),
            contents.replace(b'[ -O "$candidate" ]', b'true'),
            contents.replace(b'stat -Lc %u', b'printf 0'),
            contents.replace(b"platform ", b"platform unexpected-"),
            contents.replace(b'exec "$candidate"', b'exec "/tmp/qwenpaw-supervisor"'),
        ):
            if changed != contents:
                assert active_lines(changed, name) != lines, f"cmd/{name}: drift must fail"
        print(f"    [ OK ] lifecycle self-test: cmd/{name} accepted, unsafe drift rejected")


def bounded_gzip_decompress(data, label):
    decoder = zlib.decompressobj(16 + zlib.MAX_WBITS)
    decoded = decoder.decompress(data, MAX_EXPANDED + 1)
    if len(decoded) > MAX_EXPANDED or decoder.unconsumed_tail:
        raise ValueError(f"{label} expands beyond the {MAX_EXPANDED}-byte limit")
    decoded += decoder.flush()
    if len(decoded) > MAX_EXPANDED:
        raise ValueError(f"{label} expands beyond the {MAX_EXPANDED}-byte limit")
    if not decoder.eof or decoder.unused_data:
        raise ValueError(f"{label} is truncated or has trailing data")
    return decoded


def brotli_errors(pairs):
    node = shutil.which("node")
    fallback = "/var/apps/nodejs_v24/target/bin/node"
    if node is None and os.access(fallback, os.X_OK):
        node = fallback
    if node is None:
        raise RuntimeError("Brotli verification requires Node.js (node) or the fnOS nodejs_v24 runtime")
    script = (
        'const fs=require("node:fs"),z=require("node:zlib");'
        f'const limit={MAX_EXPANDED},errors=[];'
        'for(const [name,compressed,original] of JSON.parse(fs.readFileSync(0,"utf8"))){'
        'try{const decoded=z.brotliDecompressSync(Buffer.from(compressed,"base64"),'
        '{maxOutputLength:limit+1});'
        'if(decoded.length>limit)throw new Error("expands beyond the size limit");'
        'if(!decoded.equals(Buffer.from(original,"base64")))'
        'throw new Error("decompressed bytes differ from original sibling");'
        '}catch(error){errors.push(name+": "+error.message);}}'
        'process.stdout.write(JSON.stringify(errors));'
    )
    encoded_pairs = [
        [name, base64.b64encode(compressed).decode("ascii"),
         base64.b64encode(original).decode("ascii")]
        for name, compressed, original in pairs
    ]
    result = subprocess.run(
        [node, "-e", script], input=json.dumps(encoded_pairs).encode("ascii"),
        stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=30, check=False,
    )
    if result.returncode != 0:
        detail = result.stderr.decode("utf-8", errors="replace").strip()
        raise ValueError(f"Brotli verification failed: {detail}")
    return json.loads(result.stdout)


def patch_console_compression_errors(payloads, patch_root, manifest_paths):
    errors = []
    brotli_pairs = []
    for relative in manifest_paths:
        if not relative.startswith("console/") or not relative.endswith((".gz", ".br")):
            continue
        name = f"{patch_root}/payload/{relative}"
        original_name = name.rsplit(".", 1)[0]
        if original_name not in payloads:
            errors.append(f"{name}: original sibling is missing")
            continue
        if name.endswith(".br"):
            brotli_pairs.append((name, payloads[name], payloads[original_name]))
            continue
        try:
            if bounded_gzip_decompress(payloads[name], name) != payloads[original_name]:
                raise ValueError("decompressed bytes differ from original sibling")
        except (OSError, ValueError, zlib.error) as error:
            errors.append(f"{name}: {error}")
    if brotli_pairs:
        try:
            errors.extend(brotli_errors(brotli_pairs))
        except (OSError, RuntimeError, ValueError, subprocess.SubprocessError) as error:
            errors.append(f"base-path Console Brotli: {error}")
    return errors


def test_patch_console_compression():
    import gzip
    from unittest.mock import patch

    patch_root = "www/patches/test"
    relative = "console/assets/app.js"
    name = f"{patch_root}/payload/{relative}"
    original = b"console fixture\n\x00\xff"
    payloads = {
        name: original,
        name + ".gz": gzip.compress(original, mtime=0),
        name + ".br": bytes.fromhex("8b0880636f6e736f6c6520666978747572650a00ff03"),
    }
    paths = [relative, relative + ".gz", relative + ".br"]
    assert not patch_console_compression_errors(payloads, patch_root, paths), "valid binary sidecars"
    print("    [ OK ] compression self-test: accepts matching gzip and Brotli binary sidecars")
    for suffix in (".gz", ".br"):
        sidecar = name + suffix
        cases = (
            ("content mismatch", {**payloads, name: b"different bytes"}),
            ("corrupt stream", {**payloads, sidecar: b"invalid compression"}),
            ("truncated stream", {**payloads, sidecar: payloads[sidecar][:-1]}),
            ("missing original", {sidecar: payloads[sidecar]}),
        )
        for label, contents in cases:
            errors = patch_console_compression_errors(contents, patch_root, [relative + suffix])
            assert any(sidecar in error for error in errors), f"{suffix} {label}: {errors}"
            print(f"    [ OK ] compression self-test: rejects {suffix} {label}")
    errors = patch_console_compression_errors({**payloads, name: b"different bytes"}, patch_root, paths)
    assert len(errors) == 2 and all(
        any(name + suffix in error for error in errors) for suffix in (".gz", ".br")
    ), f"gzip and Brotli failures must aggregate: {errors}"
    print("    [ OK ] compression self-test: aggregates gzip and Brotli failures")
    with patch.object(shutil, "which", return_value=None), patch.object(os, "access", return_value=False):
        errors = patch_console_compression_errors(payloads, patch_root, [relative + ".br"])
    assert any("requires Node.js" in error for error in errors), "missing Node must fail closed"
    print("    [ OK ] compression self-test: missing Node fails closed")
    print("audit: compression SELF-TEST PASSED (binary positive, 8 sidecar negatives, aggregation, missing Node)")


def test_patch_payload_paths():
    expected_extra = {
        "agents/tools/agent_management.py", "utils/startup_display.py",
        "agents/memory/proactive/proactive_responder.py", "envs/store.py",
        "tauri/entry.py", "utils/runtime_api.py", "channel_protocol/models.py",
        "official_channels/voice-0.1.0.zip", "official_channels/voice-0.1.2.zip",
        "official_channels/voice-0.1.4.zip", "config/config.py", "config/utils.py",
        "envs/registry.py", "plugins/_channel_ingress.py", "plugins/channel_ingress.py",
        "remote_access/enrollment.py", "remote_access/operation_dispatcher.py",
        "providers/anthropic_provider.py", "providers/gemini_provider.py",
        "providers/adapters/anthropic.py", "providers/model_error_policy.py",
    }
    assert PATCH_EXTRA_FILES == expected_extra, "patch extra-client allowlist drifted"
    positives = sorted(expected_extra) + [
        "app/_app.py",
        "browser/control_link/chrome/ws_handler.py",
        "browser/control_link/playwright/adapter.py",
        "cli/http.py",
        "console/index.html",
    ]
    for relative in positives:
        assert validate_patch_payload_path(relative) == relative, relative
    negatives = [
        "providers/other.py",
        "providers/adapters/gemini.py",
        "providers/adapters/openai.py",
        "providers/anthropic_provider.py.bak",
        "providers/gemini_provider.py.orig",
        "providers/model_error_policy.py.pyc",
        "providers/anthropic_provider.py/child.py",
        "providers/sub/anthropic_provider.py",
        "providers//anthropic_provider.py",
        "providers/./anthropic_provider.py",
        "providers/../providers/anthropic_provider.py",
        "providers/adapters/../../escape.py",
        "../providers/anthropic_provider.py",
        "/providers/anthropic_provider.py",
        "providers\\anthropic_provider.py",
        "providers/adapters/..\\anthropic.py",
        "providers/anthropic_provider.py:evil",
        "providers/adapters/anthropic.py\n",
        "providers/",
        "providers",
        "",
        "app/" + "a" * 4096,
        None,
        123,
    ]
    for relative in negatives:
        try:
            validate_patch_payload_path(relative)
        except ValueError:
            continue
        raise AssertionError(f"unsafe patch payload path accepted: {relative!r}")
    for _version, _patch_root, _manifest_bytes, manifest in patches:
        for entry in manifest["files"]:
            validate_patch_payload_path(entry["path"])
    print(
        f"audit: patch path SELF-TEST PASSED ({len(positives)} positive, "
        f"{len(negatives)} negative, {len(patches)} shipping manifests)"
    )


SIGNATURE_FILES = {
    "META-INF/checksums.json",
    "META-INF/developer.crt",
    "META-INF/signature.json",
}


def verify_signature_metadata(payloads):
    present = set(payloads) & SIGNATURE_FILES
    if not present:
        return False, None
    if present != SIGNATURE_FILES:
        raise ValueError(f"incomplete META-INF signature files: {sorted(present)!r}")
    try:
        checksums = json.loads(payloads["META-INF/checksums.json"])
        signature = json.loads(payloads["META-INF/signature.json"])
    except (UnicodeDecodeError, json.JSONDecodeError) as error:
        raise ValueError(f"invalid signature metadata JSON: {error}") from error
    if (not isinstance(checksums, dict) or set(checksums) != {"version", "hash", "files"}
            or checksums.get("version") != 1 or checksums.get("hash") != "sha256"
            or not isinstance(checksums.get("files"), list)):
        raise ValueError("unsupported checksums.json schema")
    if (not isinstance(signature, dict)
            or set(signature) != {"version", "algorithm", "certificate_sha256", "signature"}
            or signature.get("version") != 1 or signature.get("algorithm") != "RSA-SHA256"
            or not isinstance(signature.get("certificate_sha256"), str)
            or not re.fullmatch(r"[0-9a-f]{64}", signature["certificate_sha256"])
            or not isinstance(signature.get("signature"), str)):
        raise ValueError("unsupported signature.json schema")
    entries = checksums["files"]
    paths = []
    for entry in entries:
        if (not isinstance(entry, dict) or set(entry) != {"path", "sha256"}
                or not isinstance(entry.get("path"), str)
                or not isinstance(entry.get("sha256"), str)
                or not re.fullmatch(r"[0-9a-f]{64}", entry["sha256"])):
            raise ValueError("invalid checksums.json file entry")
        path = entry["path"]
        parts = path.split("/")
        if (not path or path.startswith("/") or "\\" in path
                or any(part in {"", ".", ".."} for part in parts)):
            raise ValueError(f"unsafe signed path: {path!r}")
        paths.append(path)
    expected_paths = set(payloads) - SIGNATURE_FILES
    if len(paths) != len(entries) or set(paths) != expected_paths or len(paths) != len(expected_paths):
        raise ValueError("checksums.json must cover every non-META-INF file exactly once")
    for entry in entries:
        actual = hashlib.sha256(payloads[entry["path"]]).hexdigest()
        if actual != entry["sha256"]:
            raise ValueError(f"signed file SHA256 mismatch: {entry['path']}")
    try:
        signature_bytes = base64.b64decode(signature["signature"], validate=True)
    except ValueError as error:
        raise ValueError("invalid signature base64") from error
    openssl = shutil.which("openssl")
    if openssl is None:
        raise ValueError("signed FPK verification requires openssl")
    with tempfile.TemporaryDirectory(prefix="qwenpaw-fpk-signature-") as tempdir:
        certificate = os.path.join(tempdir, "developer.crt")
        signing_input_file = os.path.join(tempdir, "signing-input.bin")
        signature_file = os.path.join(tempdir, "signature.bin")
        with open(certificate, "wb") as target:
            target.write(payloads["META-INF/developer.crt"])
        with open(signing_input_file, "wb") as target:
            target.write(
                b"FNPACK-SIGNATURE-V1\n"
                + signature["certificate_sha256"].encode("ascii")
                + b"\n"
                + payloads["META-INF/checksums.json"]
            )
        with open(signature_file, "wb") as target:
            target.write(signature_bytes)
        try:
            certificate_der = subprocess.check_output(
                [openssl, "x509", "-in", certificate, "-outform", "DER"],
                stderr=subprocess.PIPE, timeout=10,
            )
            issuer = subprocess.check_output(
                [openssl, "x509", "-in", certificate, "-noout", "-issuer", "-nameopt", "RFC2253"],
                text=True, stderr=subprocess.PIPE, timeout=10,
            ).strip()
            dates = subprocess.check_output(
                [openssl, "x509", "-in", certificate, "-noout", "-startdate", "-enddate", "-dateopt", "iso_8601"],
                text=True, stderr=subprocess.PIPE, timeout=10,
            )
            public_key = subprocess.check_output(
                [openssl, "x509", "-in", certificate, "-pubkey", "-noout"],
                stderr=subprocess.PIPE, timeout=10,
            )
        except subprocess.SubprocessError as error:
            raise ValueError("invalid developer certificate") from error
        if issuer != "issuer=CN=fnOS App Center CA,O=fnOS":
            raise ValueError(f"unexpected developer certificate issuer: {issuer}")
        try:
            date_values = dict(line.split("=", 1) for line in dates.splitlines())
            not_before = datetime.datetime.fromisoformat(date_values["notBefore"])
            not_after = datetime.datetime.fromisoformat(date_values["notAfter"])
        except (KeyError, TypeError, ValueError) as error:
            raise ValueError("invalid developer certificate dates") from error
        now = datetime.datetime.now(datetime.timezone.utc)
        if not_before > now or not_after < now:
            raise ValueError("developer certificate is not currently valid")
        certificate_digest = hashlib.sha256(certificate_der).hexdigest()
        if certificate_digest != signature["certificate_sha256"]:
            raise ValueError("signature certificate_sha256 does not match META-INF/developer.crt")
        public_key_file = os.path.join(tempdir, "public.pem")
        with open(public_key_file, "wb") as target:
            target.write(public_key)
        verified = subprocess.run(
            [openssl, "dgst", "-sha256", "-verify", public_key_file,
             "-signature", signature_file, signing_input_file],
            stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=10, check=False,
        )
        if verified.returncode != 0:
            raise ValueError("RSA-SHA256 signature verification failed")
    return True, certificate_digest


def test_signature_metadata():
    import tempfile

    openssl = shutil.which("openssl")
    if openssl is None:
        raise RuntimeError("signature self-test requires openssl")
    with tempfile.TemporaryDirectory() as tempdir:
        key = os.path.join(tempdir, "test.key")
        certificate = os.path.join(tempdir, "test.crt")
        checksums = os.path.join(tempdir, "checksums.json")
        signature = os.path.join(tempdir, "signature.bin")
        signing_input = os.path.join(tempdir, "signing-input.bin")
        subprocess.run(
            [openssl, "genpkey", "-algorithm", "RSA", "-pkeyopt", "rsa_keygen_bits:2048", "-out", key],
            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=True,
        )
        subprocess.run(
            [openssl, "req", "-new", "-x509", "-key", key, "-out", certificate,
             "-subj", "/O=fnOS/CN=fnOS App Center CA", "-days", "1"],
            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=True,
        )
        certificate_bytes = open(certificate, "rb").read()
        certificate_der = subprocess.check_output(
            [openssl, "x509", "-in", certificate, "-outform", "DER"],
            stderr=subprocess.DEVNULL,
        )
        certificate_digest = hashlib.sha256(certificate_der).hexdigest()
        checksum_bytes = json.dumps({
            "version": 1,
            "hash": "sha256",
            "files": [
                {"path": "app.tgz", "sha256": hashlib.sha256(b"app").hexdigest()},
                {"path": "manifest", "sha256": hashlib.sha256(b"manifest").hexdigest()},
            ],
        }).encode()
        with open(signing_input, "wb") as target:
            target.write(
                b"FNPACK-SIGNATURE-V1\n" + certificate_digest.encode("ascii") + b"\n" + checksum_bytes
            )
        subprocess.run(
            [openssl, "dgst", "-sha256", "-sign", key, "-out", signature, signing_input],
            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=True,
        )
        signature_bytes = open(signature, "rb").read()
        signature_json = json.dumps({
            "version": 1,
            "algorithm": "RSA-SHA256",
            "certificate_sha256": certificate_digest,
            "signature": base64.b64encode(signature_bytes).decode("ascii"),
        }).encode()
        payloads = {
            "app.tgz": b"app",
            "manifest": b"manifest",
            "META-INF/checksums.json": checksum_bytes,
            "META-INF/developer.crt": certificate_bytes,
            "META-INF/signature.json": signature_json,
        }
        assert verify_signature_metadata(payloads) == (True, certificate_digest)
        print("    [ OK ] signature self-test: valid RSA-SHA256 metadata and file hashes accepted")
        cases = []
        changed = dict(payloads)
        changed["app.tgz"] = b"tampered"
        cases.append(("file hash", changed, "SHA256"))
        changed = dict(payloads)
        changed["META-INF/signature.json"] = json.dumps({
            "version": 1,
            "algorithm": "RSA-SHA256",
            "certificate_sha256": certificate_digest,
            "signature": base64.b64encode(signature_bytes[:-1] + bytes([signature_bytes[-1] ^ 1])).decode("ascii"),
        }).encode()
        cases.append(("signature", changed, "signature"))
        changed = dict(payloads)
        del changed["META-INF/developer.crt"]
        cases.append(("incomplete metadata", changed, "META-INF"))
        for label, changed, expected_error in cases:
            try:
                verify_signature_metadata(changed)
            except ValueError as error:
                assert expected_error in str(error), (label, error)
            else:
                raise AssertionError(f"invalid signature metadata accepted: {label}")
            print(f"    [ OK ] signature self-test: rejects {label}")
        print("audit: signature SELF-TEST PASSED (valid metadata, tampered file/signature, incomplete metadata)")


if fpk_path == "--self-test":
    test_signature_metadata()
    validate_patch_counts([None] * 2048, [None] * 12_288)
    for files, deletes in (([], []), ([None] * 2049, []), ([None], [None] * 12_289), ([None], None)):
        try:
            validate_patch_counts(files, deletes)
        except ValueError:
            continue
        raise AssertionError("invalid patch counts must fail closed")
    print("    [ OK ] patch count self-test: independent limits and invalid counts")
    test_patch_payload_paths()
    test_lifecycle_wrappers()
    test_safe_members_modes()
    test_desktop_entries()
    test_static_elf_checks()
    test_patch_console_compression()
    raise SystemExit(0)


try:
    with tarfile.open(fpk_path, "r:gz") as outer:
        has_signature_metadata = any(
            name == "META-INF" or name.startswith("META-INF/") for name in outer.getnames()
        )
        expected_outer_files = outer_files | SIGNATURE_FILES if has_signature_metadata else outer_files
        expected_outer_dirs = outer_dirs | {"META-INF"} if has_signature_metadata else outer_dirs
        outer_members = safe_members(
            outer, expected_outer_files, expected_outer_dirs, "FPK",
            generated_files={"app.tgz", "manifest"} | SIGNATURE_FILES,
            executable_files={
                "cmd/main", "cmd/install_init", "cmd/install_callback",
                "cmd/upgrade_init", "cmd/upgrade_callback", "cmd/uninstall_init",
                "cmd/uninstall_callback", "cmd/config_init", "cmd/config_callback",
                "cmd/qwenpaw-supervisor",
            },
        )
        outer_payloads = {
            name: payload(outer, outer_members, name) for name in expected_outer_files
        }
    app_data = outer_payloads["app.tgz"]
    with tarfile.open(fileobj=io.BytesIO(app_data), mode="r:gz") as app:
        app_members = safe_members(
            app, app_files, app_dirs, "app.tgz",
            executable_files={"bin/qwenpaw-supervisor"},
        )
        app_payloads = {name: payload(app, app_members, name) for name in app_files}
except Exception as error:
    print(f"audit: FPK archive validation failed: {error}", file=sys.stderr)
    raise SystemExit(1)

print("audit: FPK archive and inventory")
report(True, "外层与 app.tgz 成员、类型、权限和路径均符合白名单", "")

print("audit: fnpack signature metadata")
signature_error = None
try:
    signed, certificate_digest = verify_signature_metadata(outer_payloads)
except ValueError as error:
    signed = has_signature_metadata
    certificate_digest = None
    signature_error = str(error)
report(signature_error is None, "签名元数据、文件清单和 RSA-SHA256 验签通过" if signed else "无签名包按调试格式审计",
       f"签名元数据或验签失败: {signature_error}")
fpk_mode = os.environ.get("FPK_MODE")
if fpk_mode == "signed":
    report(signed, "正式构建包含签名", "正式构建缺少 META-INF 签名")
elif fpk_mode == "debug":
    report(not signed, "调试构建未包含签名", "调试构建不应包含签名")
if signed and signature_error is None:
    print(f"    [ OK ] developer certificate SHA256 {certificate_digest}")
    print("    [ OK ] 本地验签不代替平台对证书注销状态、账号和应用归属的联网校验")

try:
    manifest = outer_payloads["manifest"].decode("utf-8")
except UnicodeDecodeError as error:
    manifest = ""
    report(False, "manifest 是 UTF-8 文本", f"manifest 不是 UTF-8: {error}")


def manifest_value(key):
    matches = re.findall(rf"(?m)^{re.escape(key)}\s*=\s*([^\s#]+)", manifest)
    return matches[0] if len(matches) == 1 else None


platform = manifest_value("platform")
report(platform == expected_platform, f"manifest platform={expected_platform}", "manifest 平台与构建目标不符")
report(manifest_value('os_min_version') == minimum, f"最低系统版本 {minimum}", "最低系统版本与目标不符")
version = manifest_value("version")
report(bool(version and re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+(?:-[0-9]+)?", version)),
       f"manifest version={version}" if version else "manifest 含有效版本号",
       "manifest 缺少唯一且有效的 version")
checksum = manifest_value("checksum")
actual_checksum = hashlib.md5(app_data).hexdigest()
report(bool(checksum and checksum.lower() == actual_checksum),
       f"manifest app.tgz MD5 匹配 ({actual_checksum})",
       f"manifest app.tgz MD5 不匹配 (manifest={checksum or 'missing'}, actual={actual_checksum})")

cmd_paths = (
    "cmd/main", "cmd/install_init", "cmd/install_callback", "cmd/upgrade_init",
    "cmd/upgrade_callback", "cmd/uninstall_init", "cmd/uninstall_callback",
    "cmd/config_init", "cmd/config_callback", "cmd/qwenpaw-supervisor",
)
print("audit: lifecycle entries, Gateway static resources, and retired CGI absence")
for name in cmd_paths:
    report(bool(outer_members[name].mode & 0o111), f"{name} 执行位存在", f"{name} 缺少执行位")
for name in ("app/ui/api.cgi", "app/ui/index.cgi"):
    report(not os.path.lexists(os.path.join(root, name)), f"源码旧入口 {name} 已移除",
           f"源码仍存在已退役入口 {name}")
for name in ("ui/api.cgi", "ui/index.cgi"):
    report(name not in app_members, f"FPK 未打包 app/{name}", f"FPK 不得包含已退役 app/{name}")

gateway_config_valid, main_entry_valid = desktop_entry_checks(app_payloads["ui/config"])
report(gateway_config_valid, "qwenpaw.console 使用固定网关 URL/Prefix/Socket 并保留 iframe 权限属性",
       "qwenpaw.console 网关配置或保留属性不符合契约")
report(main_entry_valid, "qwenpaw.main 保持 fnOS iframe 会话链与网关配置",
       "qwenpaw.main 桌面入口配置发生漂移")

expected_wrappers = {
    "cmd/main": "service \"$@\"",
    "cmd/config_callback": "platform configure",
    "cmd/config_init": "platform config-init",
    "cmd/upgrade_init": "platform upgrade-init",
}
for name, command in expected_wrappers.items():
    try:
        actual = active_lines(outer_payloads[name], name)
        expected = upgrade_init_wrapper() if name == "cmd/upgrade_init" else located_wrapper(command)
        if name == "cmd/main":
            expected.insert(1, 'export QWENPAW_GATEWAY_SOCKET="${APPDEST}/app.sock"')
        matches = actual == expected
    except ValueError:
        matches = False
    report(matches, f"{name} 仅定位 supervisor 并固定 exec {command}",
           f"{name} 不符合薄入口白名单")

for name, action in (("cmd/install_callback", "install"),
                     ("cmd/upgrade_callback", "upgrade"),
                     ("cmd/uninstall_callback", "uninstall")):
    try:
        actual = active_lines(outer_payloads[name], name)
        matches = actual == platform_callback(action)
    except ValueError:
        matches = False
    report(matches, f"{name} 仅固定 exec platform {action}",
           f"{name} 含平台业务逻辑或不是固定 exec platform {action}")
for name in ("cmd/install_init", "cmd/uninstall_init"):
    try:
        actual = active_lines(outer_payloads[name], name)
        matches = actual == ["exit 0"]
    except ValueError:
        matches = False
    report(matches, f"{name} 是显式 no-op", f"{name} 不是显式 no-op")

print("audit: executable architecture and binary identity")
packaged_binaries = {
    "app/bin/qwenpaw-supervisor": (app_payloads["bin/qwenpaw-supervisor"], app_members["bin/qwenpaw-supervisor"].mode),
    "cmd/qwenpaw-supervisor": (outer_payloads["cmd/qwenpaw-supervisor"], outer_members["cmd/qwenpaw-supervisor"].mode),
}
source_binary = os.path.join(
    root, "supervisor", "target", f"{expected_arch}-unknown-linux-musl", "release", "qwenpaw-supervisor"
)
source_sha256 = None
if os.path.isfile(source_binary):
    with open(source_binary, "rb") as source:
        source_sha256 = hashlib.sha256(source.read()).hexdigest()
else:
    report(False, "release supervisor exists", f"release supervisor 不存在: {source_binary}")
packaged_hashes = {}
for name, (binary, mode) in packaged_binaries.items():
    report(valid_supervisor(binary, expected_arch),
           f"{name} 是 ELF64 little-endian {expected_arch}，无 PT_INTERP",
           f"{name} 不是有效的 {expected_arch} 静态程序，或含动态加载器 PT_INTERP")
    report(mode == 0o755, f"{name} 模式为 0755", f"{name} 模式不是 0755: {mode:04o}")
    for marker in (
        b"QWENPAW_ENABLE_CRASH_POINT",
        b"QWENPAW_CRASH_POINT",
        b"QWENPAW_TEST_GATEWAY_PEER_EXE",
        b"QWENPAW_TEST_REINSTALL_PID",
    ):
        report(marker not in binary,
               f"{name} 不包含测试开关 {marker.decode()}",
               f"{name} 包含生产禁用的测试开关 {marker.decode()}")
    packaged_hashes[name] = hashlib.sha256(binary).hexdigest()
    if source_sha256 is not None:
        report(packaged_hashes[name] == source_sha256,
               f"{name} SHA256 与 release 源一致 ({source_sha256})",
               f"{name} SHA256 与 release 源不一致 (包内={packaged_hashes[name]}, 源={source_sha256})")
report(len(set(packaged_hashes.values())) == 1,
       "cmd 与 target supervisor SHA256 一致", "cmd 与 target supervisor SHA256 不一致")
report("bin/qwenpaw-test-runtime" not in app_files,
       "包内白名单未包含测试辅助 runtime", "包内不应包含测试辅助 runtime")

print("audit: generated console compression")
report(all(app_payloads[path] == data for path, data in builtin.items()),
       '内置 dsh-web 的只读静态资源、兼容清单、许可证及第三方声明逐字节匹配',
       '内置 dsh-web 文件与审核锁不一致')
html = app_payloads["www/index.html"]
html_source = os.path.join(root, "web", "dist", "index.html")
if os.path.isfile(html_source):
    with open(html_source, "rb") as source:
        expected_html = source.read()
    report(html == expected_html, "包内 index.html 与 web/dist/index.html 字节一致",
           "包内 index.html 与 web/dist/index.html 不一致")
else:
    report(False, "包内 index.html 与 web/dist/index.html 字节一致",
           f"控制台构建源不存在: {html_source}")
try:
    decoded_gzip = bounded_gzip_decompress(app_payloads["www/index.html.gz"], "index.html.gz")
    gzip_valid = decoded_gzip == html
except (OSError, ValueError, zlib.error) as error:
    gzip_valid = False
    gzip_detail = str(error)
else:
    gzip_detail = "decompressed bytes differ from index.html"
report(gzip_valid, "index.html.gz 解压后与 index.html 字节一致",
       f"index.html.gz 无效: {gzip_detail}")
try:
    brotli_details = brotli_errors([("index.html.br", app_payloads["www/index.html.br"], html)])
    brotli_valid = not brotli_details
    brotli_detail = "; ".join(brotli_details)
except (OSError, RuntimeError, ValueError, subprocess.SubprocessError) as error:
    brotli_valid = False
    brotli_detail = str(error)
report(brotli_valid, "index.html.br 解压后与 index.html 字节一致",
       f"index.html.br 无效: {brotli_detail}")

for version, patch_root, manifest_bytes, manifest in patches:
    print(f"audit: {version} base-path backend and prebuilt Console payload")
    report(app_payloads[f"{patch_root}/manifest.json"] == manifest_bytes,
           "包内 base-path 补丁清单与构建源一致", f"{version} 包内补丁清单发生漂移")
    paths = {entry["path"] for entry in manifest["files"]}
    required = {"app/_app.py", "app/fnos_entry.py", "app/auth.py", "console/index.html",
                "app/requirements.lock", "app/bootstrap.lock", "app/requirements.in", "app/constraints.txt"}
    report(required <= paths, "补丁包含网关后端、预构建 Console 与锁文件",
           f"{version} 缺少必需载荷: {sorted(required - paths)}")
    if app_payloads[f"{patch_root}/console-storage"] != CONSOLE_STORAGE:
        raise ValueError(f"{version} 未知 Console 存储格式")
    patch_bytes = 0
    mismatches = []
    omitted = gzip_originals(manifest)
    # Materialize logical names before checking any siblings, regardless of manifest order.
    for entry in manifest["files"]:
        relative = entry['path']
        if relative.startswith('console/') and relative not in omitted:
            app_payloads[f"{patch_root}/payload/{relative}"] = app_payloads[f"www/patches/console-sha256/{entry['sha256']}"]
    for entry in manifest["files"]:
        name = f"{patch_root}/payload/{entry['path']}"
        if entry['path'] in omitted:
            app_payloads[name] = bounded_gzip_decompress(app_payloads[name + '.gz'], name)
        patch_bytes += len(app_payloads[name])
        if len(app_payloads[name]) > 16 * 1024 * 1024 or patch_bytes > 64 * 1024 * 1024:
            raise ValueError(f"{version} 解压载荷超过限制: {name}")
        if hashlib.sha256(app_payloads[name]).hexdigest() != entry["sha256"]:
            mismatches.append(entry['path'])
    report(not mismatches, f"全部 {len(paths)} 个补丁文件 SHA256 与清单一致",
           f"{version} base-path 补丁哈希不匹配: {mismatches}")
    report(patch_bytes <= 64 * 1024 * 1024,
           f"完整补丁载荷不超过 64 MiB（实际 {patch_bytes} 字节）",
           f"{version} 完整补丁载荷超过 64 MiB: {patch_bytes}")
    compression_errors = patch_console_compression_errors(app_payloads, patch_root, sorted(paths))
    report(not compression_errors,
           "补丁 Console 清单中的 .gz/.br 解压后均与原始兄弟文件字节一致",
           f"{version} 补丁 Console 压缩载荷校验失败: {'; '.join(compression_errors)}")

with open(fpk_path, "rb") as fpk_file:
    fpk_sha256 = hashlib.sha256(fpk_file.read()).hexdigest()
if failures:
    print(f"audit: FAILED ({len(failures)} check(s))", file=sys.stderr)
    raise SystemExit(1)
print(f"audit: ALL CHECKS PASSED (FPK SHA256 {fpk_sha256})")
PY
