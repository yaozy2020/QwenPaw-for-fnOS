"""Compose the two tested 2.3.1 beta payloads without changing the original inputs."""
import gzip
import hashlib
import json
from pathlib import Path
import subprocess

PROVIDER = '2.3.1'
CONSUMERS = frozenset(('2.3.1b2', '2.3.1b3'))
INDEX = 'console/index.html'
META = b'<meta name="qwenpaw-base-path" content="" />'
BRIDGE = b'''\n    <script>window.__qpBase = ""; document.querySelector('meta[name="qwenpaw-base-path"]').content = window.__qpBase;</script>'''


def legacy_index(html):
    if html.count(META) != 1 or b'window.__qpBase' in html or html.count(b'<base href="/" />') != 1:
        raise ValueError('unexpected 2.3.1 Console base path placeholders')
    return html.replace(META, META + BRIDGE)


def sidecars(patches):
    return patches / f'console-{PROVIDER}-legacy'


def shared_assets(patches, provider):
    assets = {p: data for p, data in provider.items() if p.startswith('console/')}
    assets[INDEX] = legacy_index(assets[INDEX])
    # Keep compression library versions out of the installed manifest fingerprint.
    directory = sidecars(patches)
    for ext in ('.gz', '.br'):
        path = directory / ('index.html' + ext)
        if directory.is_symlink() or path.is_symlink() or not path.is_file():
            raise ValueError(f'invalid legacy Console sidecar: {path}')
        assets[INDEX + ext] = path.read_bytes()
    if gzip.decompress(assets[INDEX + '.gz']) != assets[INDEX]:
        raise ValueError('stale legacy Console entry, rebuild with scripts/shared_console.py')
    return assets


def compose_beta(raw, assets):
    """Use only the consumer wheel and earlier consumer builds for migration hashes."""
    manifest = json.loads(raw)
    if manifest['base_version'] not in CONSUMERS:
        raise ValueError('unsupported shared Console consumer')
    backend = [e for e in manifest['files'] if not e['path'].startswith('console/')]
    old = {}
    for entry in manifest['files'] + manifest['delete_files']:
        path = entry['path']
        if path in old:
            raise ValueError(f'duplicate patch path: {path}')
        old[path] = entry
    files = backend.copy()
    for path, data in sorted(assets.items()):
        prior = old.get(path, {})
        current = hashlib.sha256(data).hexdigest()
        entry = dict(path=path, original_sha256=prior.get('original_sha256'), sha256=current)
        history = set(prior.get('previous_sha256', []))
        if 'sha256' in prior:
            history.add(prior['sha256'])
        history.discard(current)
        if history:
            entry['previous_sha256'] = sorted(history)
        files.append(entry)
    deletions = [e for e in manifest['delete_files'] if e['path'] not in assets]
    for entry in manifest['files']:
        path = entry['path']
        if path.startswith('console/') and path not in assets:
            original = entry['original_sha256'] or entry['sha256']
            previous = set(entry.get('previous_sha256', [])) | {entry['sha256']}
            previous.discard(original)
            obsolete = dict(path=path, original_sha256=original)
            if previous:
                obsolete['previous_sha256'] = sorted(previous)
            deletions.append(obsolete)
    manifest.update(files=files, delete_files=sorted(deletions, key=lambda e: e['path']))
    return (json.dumps(manifest, indent=2, ensure_ascii=False) + '\n').encode()


def generate_sidecars():
    patches = Path(__file__).resolve().parents[1] / 'patches'
    source = patches / f'qwenpaw-{PROVIDER}-base-path' / 'payload' / INDEX
    html = legacy_index(source.read_bytes())
    brotli = subprocess.run(['node', '-e', "process.stdout.write(require('zlib').brotliCompressSync(require('fs').readFileSync(0)))"],
                            input=html, capture_output=True, check=True).stdout
    directory = sidecars(patches)
    directory.mkdir(exist_ok=True)
    (directory / 'index.html.gz').write_bytes(gzip.compress(html, mtime=0))
    (directory / 'index.html.br').write_bytes(brotli)


if __name__ == '__main__':
    generate_sidecars()
