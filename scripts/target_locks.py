"""Resolve the reviewed source pins against PyPI once, stage offline from the catalog."""
import argparse
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
from pathlib import Path
import re
import urllib.request
import zipfile

from fnos_platform import PROFILES
from uv_wheels import UV_VERSION, wheels_for

CATALOG = Path(__file__).resolve().parent / 'cp312-sources.json'
BUILD = {
    'setuptools==80.9.0': {'062d34222ad13e0cc312a4c02d73f059e86a4acbfbdea8f8f76b28c99f306922'},
    'wheel==0.45.1': {'708e7481cc80179af0e556bbf0cc00b8444c7321e2700b8d8580231d13017248'},
}
SDISTS = {'proxy-tools==0.1.0', 'alibabacloud-tea==0.4.3'}
BASE = 'https://files.pythonhosted.org/packages/'


def pins(data):
    result = {}
    for row in data.decode().replace('\\\n', ' ').splitlines():
        if not row.strip() or row.lstrip().startswith('#'):
            continue
        key, *hashes = row.split()
        if (not re.fullmatch(r'[A-Za-z0-9_.-]+==[A-Za-z0-9_.+-]+', key) or not hashes or key in result
                or any(not re.fullmatch(r'--hash=sha256:[0-9a-f]{64}', h) for h in hashes)):
            raise ValueError(f'invalid or duplicate pin: {key}')
        result[key] = {h.split(':')[-1] for h in hashes}
    return result


def allowed(data, profile, bootstrap):
    locked = pins(data)
    uv = f'uv=={UV_VERSION}'
    if uv in locked:
        if locked[uv] != {w.sha256 for w in wheels_for('x86_64')}:
            raise ValueError(f'{profile.arch}: unexpected source pin for {uv}')
        locked[uv] = {w.sha256 for w in wheels_for(profile.arch)}
    if bootstrap:
        if set(locked) != {uv, 'pip==26.2.2'}:
            raise ValueError('unexpected bootstrap pins')
        locked.update(BUILD)
    return locked


def compatible(key, name, profile):
    if key in SDISTS:
        return name.endswith('.tar.gz')
    if not name.endswith('.whl'):
        return False
    _, py, abi, platform = name[:-4].rsplit('-', 3)
    python = py.split('.')
    if abi == 'abi3':
        if not any(re.fullmatch('cp3(?:[2-9]|1[0-2])', p) for p in python):
            return False
    elif abi not in ('none', profile.python_abi) or not set(python) & {'py3', 'py312', profile.python_abi}:
        return False
    if platform == 'any':
        return abi == 'none'
    for tag in platform.split('.'):
        prefix = tag.removesuffix('_' + profile.arch)
        if prefix == tag:
            continue
        glibc = re.fullmatch(r'manylinux_2_(\d+)', prefix)
        if profile.arch == 'x86_64' and prefix in ('manylinux1', 'manylinux2010'):
            return True
        if prefix == 'manylinux2014' or glibc and 17 <= int(glibc[1]) <= 36:
            return True
    return False


def select(catalog, profile, key, digests):
    choices = []
    for entry in catalog.get(key, []):
        url, sha = entry['url'], entry['sha256']
        name = url.rsplit('/', 1)[-1]
        if not url.startswith(BASE) or not re.fullmatch(r'[a-zA-Z0-9_.+-]+', name):
            raise ValueError(f'{key}: invalid source URL')
        if sha in digests and compatible(key, name, profile):
            choices.append(entry)
    if not choices:
        raise ValueError(f'{profile.arch}/{profile.python_abi}: missing locked distribution: {key}')
    return choices


def target_payload(profile, raw, payload, catalog=None):
    if catalog is None:
        catalog = json.loads(CATALOG.read_bytes())
    manifest = json.loads(raw)
    files = {item['path']: item for item in manifest['files']}
    out = payload.copy()
    version = manifest['base_version']
    for kind in ('bootstrap', 'requirements'):
        path = f'app/{kind}.lock'
        source = allowed(payload[path], profile, kind == 'bootstrap')
        if kind == 'requirements' and f'qwenpaw=={version}' not in source:
            raise ValueError(f'{profile.arch}: missing qwenpaw=={version}')
        rows = [f'# fnOS {profile.arch} {profile.python_abi} qwenpaw=={version}']
        for key, digests in sorted(source.items()):
            hashes = sorted(item['sha256'] for item in select(catalog, profile, key, digests))
            rows.append(' \\\n    '.join([key, *('--hash=sha256:' + sha for sha in hashes)]))
        out[path] = ('\n'.join(rows) + '\n').encode()
        files[path]['sha256'] = hashlib.sha256(out[path]).hexdigest()
    manifest.pop('equivalent_runtime_fingerprints', None)
    return (json.dumps(manifest, ensure_ascii=False, indent=2) + '\n').encode(), out


def matrix():
    from shipping_patch import shipping_patches
    for version, directory in shipping_patches():
        for profile in PROFILES.values():
            for kind in ('bootstrap', 'requirements'):
                data = (directory / f'payload/app/{kind}.lock').read_bytes()
                yield version, profile, kind, allowed(data, profile, kind == 'bootstrap')


def refresh(cache):
    cache.mkdir(exist_ok=True, parents=True)
    keys = sorted({key for _, _, _, source in matrix() for key in source})

    def query(key):
        path = cache / (key + '.json')
        if not path.exists():
            with urllib.request.urlopen('https://pypi.org/pypi/' + key.replace('==', '/') + '/json', timeout=35) as r:
                data = json.load(r)
            files = [{'url': f['url'], 'sha256': f['digests']['sha256']} for f in data['urls'] if not f['yanked']]
            path.write_text(json.dumps(files))
        return key, json.loads(path.read_bytes())

    with ThreadPoolExecutor(6) as pool:
        metadata = dict(pool.map(query, keys))
    result = {}
    for _, profile, _, source in matrix():
        for key, digests in source.items():
            for item in select(metadata, profile, key, digests):
                if item not in result.setdefault(key, []):
                    result[key].append(item)
    CATALOG.write_text(json.dumps(result, indent=2, sort_keys=True) + '\n')
    CATALOG.chmod(0o644)


def verify(path, entry, profile):
    if path.is_symlink() or not path.is_file():
        raise ValueError(f'{profile.arch}: missing {path.name}')
    with path.open('rb') as f:
        if hashlib.file_digest(f, 'sha256').hexdigest() != entry['sha256']:
            raise ValueError(f'{profile.arch}: SHA256 mismatch {path.name}')
    count = 0
    if path.suffix == '.whl':
        with zipfile.ZipFile(path) as wheel:
            for item in wheel.infolist():
                with wheel.open(item) as stream:
                    header = stream.read(20)
                if header.startswith(b'\x7fELF'):
                    if header[4:7] != b'\x02\x01\x01' or int.from_bytes(header[18:20], 'little') != profile.elf_machine:
                        raise ValueError(f'{profile.arch}: wrong ELF {path.name}/{item.filename}')
                    count += 1
    return count


def check(directory=None, download=False):
    catalog = json.loads(CATALOG.read_bytes())
    seen = {}
    for version, profile, kind, source in matrix():
        files = {item['url']: item for key, digests in source.items() for item in select(catalog, profile, key, digests)}
        if directory is not None:
            for url, entry in files.items():
                seen[url, profile] = entry
        print(version, profile.arch, kind, len(source), 'pins', len(files), 'artifacts')
    if directory is None:
        return
    directory.mkdir(parents=True, exist_ok=True)
    if download:
        def fetch(url):
            path = directory / url.rsplit('/', 1)[-1]
            if not path.exists():
                with urllib.request.urlopen(url, timeout=100) as r:
                    data = r.read()
                if hashlib.sha256(data).hexdigest() != by_url[url]['sha256']:
                    raise ValueError(f'SHA256 mismatch: {path.name}')
                with path.open('xb') as f:
                    f.write(data)
        by_url = {url: entry for (url, _), entry in seen.items()}
        with ThreadPoolExecutor(5) as pool:
            list(pool.map(fetch, by_url))
    total = sum(verify(directory / url.rsplit('/', 1)[-1], item, p) for (url, p), item in seen.items())
    print('ELF checks:', total)


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('--refresh', type=Path, metavar='METADATA_CACHE')
    parser.add_argument('--wheelhouse', type=Path)
    parser.add_argument('--download', action='store_true')
    args = parser.parse_args()
    if args.download and not args.wheelhouse:
        parser.error('--download requires --wheelhouse')
    if args.refresh:
        refresh(args.refresh)
    check(args.wheelhouse, args.download)
