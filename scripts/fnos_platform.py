"""Generated from fnos-platform-spec/targets.json. Target selection never probes the host."""
import argparse
import hashlib
import json
from pathlib import Path
from typing import NamedTuple


class TargetProfile(NamedTuple):
    platform: str
    arch: str
    elf_machine: int
    os_min_version: str
    node_platform: str
    python_abi: str
    rust_target: str
    gnu_triplet: str


PROFILES = {
    'x86': TargetProfile('x86', 'x86_64', 62, '1.2.1200', 'linux-x64', 'cp312', 'x86_64-unknown-linux-musl', 'x86_64-linux-gnu'),
    'arm': TargetProfile('arm', 'aarch64', 183, '1.2.1102', 'linux-arm64', 'cp312', 'aarch64-unknown-linux-musl', 'aarch64-linux-gnu'),
}
BY_ARCH = {p.arch: p for p in PROFILES.values()}
TARGETS = {p.platform: (p.arch, p.os_min_version) for p in PROFILES.values()}


def check_lock():
    root = Path(__file__).resolve().parent.parent
    lock = json.loads((root / 'scripts/fnos-platform.lock').read_bytes())
    files = ('scripts/fnos_platform.py', 'supervisor/src/target_profile.rs')
    actual = {name: hashlib.sha256((root / name).read_bytes()).hexdigest() for name in files}
    if lock != {'schema': 1, 'spec': 'c9b50d72b11975dcb86d35637e0a99143625d5c47d380ba0fb659177cbe985be', 'files': actual}:
        raise ValueError('fnos-platform.lock: 平台快照不匹配，请重新同步 fnos-platform-spec')


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('--arch', action='store_true')
    parser.add_argument('target')
    parser.add_argument('field', choices=TargetProfile._fields)
    args = parser.parse_args()
    profile = (BY_ARCH if args.arch else PROFILES).get(args.target)
    if profile is None:
        parser.error(f'未知目标平台: {args.target!r}')
    check_lock()
    print(getattr(profile, args.field))
