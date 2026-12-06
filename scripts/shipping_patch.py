"""Locate the exact Console payload shipped by this FPK."""
import json
from pathlib import Path
import re

ROOT = Path(__file__).resolve().parents[1]


def shipping_patch(root=ROOT):
    version = (root / 'patches/verified-version').read_text(encoding='ascii').strip()
    if not re.fullmatch(r'[0-9]+\.[0-9]+\.[0-9]+(?:b[0-9]+|\.post[0-9]+)?', version):
        raise ValueError('invalid patches/verified-version')
    return _patch(root, version)


def _patch(root, version):
    target = root / 'patches' / f'qwenpaw-{version}-base-path'
    manifest = json.loads((target / 'manifest.json').read_bytes())
    if manifest.get('base_version') != version or manifest.get('console_complete') is not True:
        raise ValueError(f'{version}: shipping payload manifest does not match')
    return version, target


def shipping_patches(root=ROOT):
    primary = shipping_patch(root)
    return (primary,) if primary[0] == '2.3.0.post1' else (_patch(root, '2.3.0.post1'), primary)


if __name__ == '__main__':
    for _, directory in shipping_patches():
        print(directory.name)
