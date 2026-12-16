"""Select the stable kernel baseline and stage all bundled adaptations."""
import argparse
import hashlib
import json
from pathlib import Path
import re

ROOT = Path(__file__).resolve().parents[1]

# Source preparation and payload generation must agree on the exact upstream revision.
# Historical source revisions do not select which payloads ship.
SOURCE_COMMITS = {
    "2.3.0": "0a21644e90d8ba37e20035b3bfb63880872cc2a2",
    "2.3.0.post1": "ee58cb1a64f2b21e825c525f73dc44bc7941edea",
    "2.3.1b2": "6eea07b32efa766570716ac7dbea8dcb8cd2c182",
    "2.3.1b3": "daf4fbcc6ebaf3936bdf51ccac465cd2aa51932d",
    "2.3.1": "48ed7eb7d51e12642b46d2e293d85363af9b828b",
}


def shipping_patch(root=ROOT):
    version = (root / 'patches/verified-version').read_text(encoding='ascii').strip()
    if version not in SOURCE_COMMITS or not re.fullmatch(r'[0-9]+\.[0-9]+\.[0-9]+(?:\.post[0-9]+)?', version):
        raise ValueError('patches/verified-version must name a known stable release')
    return _patch(root, version)


def _patch(root, version):
    target = root / 'patches' / f'qwenpaw-{version}-base-path'
    manifest = json.loads((target / 'manifest.json').read_bytes())
    if manifest.get('base_version') != version or manifest.get('console_complete') is not True:
        raise ValueError(f'{version}: shipping payload manifest does not match')
    return version, target


def shipping_patches(root=ROOT):
    primary = shipping_patch(root)
    retained = (root / 'patches/retained-versions').read_text(encoding='ascii').splitlines()
    if len(set(retained + [primary[0]])) != len(retained) + 1 or not all(v in SOURCE_COMMITS for v in retained):
        raise ValueError('invalid or duplicate retained patch version')
    return (primary, *(_patch(root, version) for version in retained))


def gzip_originals(manifest):
    paths = {entry['path'] for entry in manifest['files']}
    return {name for name in paths if name.startswith('console/') and not name.endswith(('.gz', '.br'))
            and name + '.gz' in paths}


# Only the transport layout changes. The installed fingerprint uses the full manifest.
CONSOLE_STORAGE = b'sha256-gzip-v1\n'


def checked_payload(directory):
    raw = (directory / 'manifest.json').read_bytes()
    manifest = json.loads(raw)
    files = {f['path']: f['sha256'] for f in manifest['files']}
    if len(files) != len(manifest['files']):
        raise ValueError('duplicate manifest path')
    payload = {}
    source = directory / 'payload'
    if source.is_symlink() or not source.is_dir():
        raise ValueError('invalid payload root')
    for path in source.rglob('*'):
        name = path.relative_to(source).as_posix()
        if path.is_symlink():
            raise ValueError(f'linked payload entry: {name}')
        if path.is_dir():
            continue
        if not path.is_file():
            raise ValueError(f'non-regular payload entry: {name}')
        data = path.read_bytes()
        digest = hashlib.sha256(data).hexdigest()
        if digest != files.pop(name, None):
            raise ValueError(f'unexpected or mismatched payload file: {name}')
        payload[name] = data
    if files:
        raise ValueError(f'missing payload file: {next(iter(files))}')
    return raw, payload


def shipping_payloads(root=ROOT):
    """Yield the exact manifest and logical files consumed by staging and both audits."""
    from shared_console import CONSUMERS, PROVIDER, compose_beta, shared_assets
    patches = dict(shipping_patches(root))
    consumers = CONSUMERS.intersection(patches)
    if consumers and PROVIDER not in patches:
        raise ValueError(f'Console provider {PROVIDER} must ship with {sorted(consumers)}')
    # Verify the provider once, even when a retained beta precedes it in the list.
    if consumers:
        provider = checked_payload(patches[PROVIDER])
        assets = shared_assets(root / 'patches', provider[1])
    for version, directory in patches.items():
        raw, payload = provider if consumers and version == PROVIDER else checked_payload(directory)
        if version in consumers:
            raw = compose_beta(raw, assets)
            payload = {p: data for p, data in payload.items() if not p.startswith('console/')} | assets
        yield version, directory, raw, payload


def stage_patch(directory, output, *, prepared=None):
    raw, payload = prepared if prepared is not None else checked_payload(directory)
    manifest = json.loads(raw)
    omit = gzip_originals(manifest)
    destination = output / directory.name
    destination.mkdir()
    (destination / 'manifest.json').write_bytes(raw)
    (destination / 'console-storage').write_bytes(CONSOLE_STORAGE)
    objects = output / 'console-sha256'
    objects.mkdir(exist_ok=True)
    for entry in manifest['files']:
        name, digest = entry['path'], entry['sha256']
        data = payload[name]
        if name in omit:
            continue
        if name.startswith('console/'):
            target = objects / digest
            if target.exists():
                if target.is_symlink() or not target.is_file() or target.read_bytes() != data:
                    raise ValueError(f'inconsistent Console object for {name}')
                continue
        else:
            target = destination / 'payload' / name
            target.parent.mkdir(parents=True, exist_ok=True)
        with target.open('xb') as stream:
            stream.write(data)


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('--stage', type=Path)
    args = parser.parse_args()
    if args.stage is None:
        for _, directory in shipping_patches():
            print(directory.name)
    else:
        for _, directory, raw, payload in shipping_payloads():
            stage_patch(directory, args.stage, prepared=(raw, payload))
            print(directory.name)
