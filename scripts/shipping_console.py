"""Admit only the reviewed offline input and stage its public files."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import stat

INPUT = Path(__file__).resolve().parents[1] / 'vendor/dsh-web'
# This review covers the package, distribution terms, source and npm lock in the receipt.
REVIEWED_MANIFEST = 'a805c34ea706fe63f11e15d892c2fc36b8198b7da0ad64cf6e382bc3d475e659'
TOKENS = ('<base href="/" />', '<meta name="qwenpaw-base-path" content="" />', 'window.__qpBase = "";')
ASSET = re.compile(r'assets/[A-Za-z0-9_-]{1,96}-[A-Za-z0-9_-]{8}\.(?:css|js|svg)')


def digest(data):
    return hashlib.sha256(data).hexdigest()


def require(ok, message):
    if not ok:
        raise ValueError('dsh-web: ' + message)


def locked(path, expected, limit):
    meta = path.lstat()
    require(stat.S_ISREG(meta.st_mode) and 0 < meta.st_size <= limit, f'invalid input: {path.name}')
    data = path.read_bytes()
    require(digest(data) == expected, f'unreviewed input: {path.name}')
    return data


def payloads(root=INPUT):
    require(stat.S_ISDIR(root.lstat().st_mode), 'invalid input directory')
    manifest = locked(root / 'manifest.json', REVIEWED_MANIFEST, 64 * 1024)
    spec = json.loads(manifest)
    raw = locked(root / 'dsh-web.qpa', spec['package_sha256'], 2 * 1024 * 1024)
    receipt = json.loads(locked(root / 'receipt.json', spec['receipt_sha256'], 256 * 1024))
    package = json.loads(raw)
    proof = receipt['package']
    require(proof['sha256'] == digest(raw) and proof['bytes'] == len(raw)
            and all(proof[k] == package[k] == spec[k] for k in ('schema', 'version', 'id'))
            and spec['schema'] == 1 and spec['id'] == 'dsh-web'
            and receipt['compatibility']['match'] == 'exact'
            and receipt['compatibility']['kernels'] == package['kernels'] == spec['kernels']
            and receipt['source']['treeDigest'] == spec['source_sha256']
            and receipt['lock']['sha256'] == spec['lock_sha256'], 'receipt mismatch')
    require(spec['license'] == 'Apache-2.0' and 'Apache License' in package['license']
            and package['notices'].strip() and receipt['verified']['bundledLicensesComplete']
            and receipt['verified']['noExternalResourcesOrSourceMapsOrCredentials']
            and all(value is True for value in receipt['verified'].values())
            and receipt['bundled'] and all(item['selectedLicense'] in {'MIT', 'Apache-2.0', 'BSD-3-Clause'}
                                           and item['licenseFiles'] for item in receipt['bundled']),
            'missing redistribution evidence')
    files = {'LICENSE': package['license'].encode(), 'THIRD_PARTY_NOTICES.md': package['notices'].encode()}
    require(1 < len(package['files']) <= 128, 'invalid asset count')
    for item in package['files']:
        name, content = item['path'], item['content']
        require(name not in files and (name == 'index.html' or ASSET.fullmatch(name))
                and content.strip() and 'sourceMappingURL=' not in content, 'invalid asset')
        files[name] = content.encode()
    index = files['index.html'].decode()
    links = re.findall(r'\b(?:src|href)="([^"]+)"', index)
    require(all(index.count(token) == 1 for token in TOKENS)
            and all(link == '/' or (link.startswith('./assets/') and link[2:] in files) for link in links)
            and all(any(link.endswith(ext) for link in links) for ext in ('.js', '.css')), 'invalid entry')
    records = {path: {'bytes': len(data), 'sha256': digest(data)} for path, data in files.items()}
    require(records == spec['files'] and {f['path']: {'bytes': f['bytes'], 'sha256': f['sha256']}
            for f in proof['files']} == {p: records[p] for p in records if p == 'index.html' or p.startswith('assets/')},
            'asset digest mismatch')
    return {**files, 'manifest.json': manifest}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--stage', type=Path)
    args = parser.parse_args()
    public = payloads()
    if args.stage:
        args.stage.mkdir()
        (args.stage / 'assets').mkdir()
        for path, data in public.items():
            target = args.stage / path
            target.write_bytes(data)
            target.chmod(0o444)
    print(f'dsh-web: {len(public)} verified files, manifest {REVIEWED_MANIFEST}')
