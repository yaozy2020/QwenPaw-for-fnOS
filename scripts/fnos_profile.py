"""Freeze Git inputs before compilation and check them again before issuing a receipt."""
import argparse
import hashlib
import os
from pathlib import Path
import platform
import re
import stat
import subprocess

from fnos_platform import PROFILES, check_lock
from fnos_receipt import check_profile, decode, digest, encode, inspect, require, sidecar, write

ROOT = Path(__file__).resolve().parents[1]
INPUTS = {'app', 'cmd', 'config', 'patches', 'scripts', 'supervisor', 'tools', 'vendor', 'web', 'wizard',
          'manifest', 'LICENSE', 'ICON.PNG', 'ICON_256.PNG', 'build.sh', 'rust-toolchain.toml'}


def git(*args):
    return subprocess.check_output(['git', '--no-optional-locks', *args], cwd=ROOT)


def fingerprint():
    commit = git('rev-parse', '--verify', 'HEAD^{commit}').decode().strip()
    tracked = set(git('ls-tree', '--name-only', '-rz', commit).split(b'\0'))
    paths = tracked | set(git('ls-files', '-co', '--exclude-standard', '-z').split(b'\0'))
    changed = set(git('diff', '--no-renames', '--name-only', '-z', commit).split(b'\0')) | (paths - tracked)
    records = {}
    locks = {}
    for raw in sorted(paths - {b''}):
        name = raw.decode()
        if name.split('/')[0] not in INPUTS or name.startswith(('scripts/.build.', 'scripts/out/')):
            continue
        path = ROOT / name
        require(not any(p.startswith('.env') or p in ('.ssh', '.npmrc', '.pypirc') for p in Path(name).parts)
                and path.suffix not in ('.pem', '.key', '.p12', '.csr', '.crt'), '禁止采集敏感输入')
        require(path.resolve() == path, f'源码输入不能使用链接: {name}')
        if not path.exists():
            records[name] = None
            continue
        mode = path.stat().st_mode
        require(stat.S_ISREG(mode), f'非普通源码输入: {name}')
        with path.open('rb') as stream:
            sha = hashlib.file_digest(stream, 'sha256').hexdigest()
        records[name] = [stat.S_IMODE(mode), sha]
        if name.endswith(('.lock', 'package-lock.json', 'cp312-sources.json', 'vendor/dsh-web/receipt.json')):
            locks[name] = sha
    dirty = {name: item for name, item in records.items() if name.encode() in changed}
    require({'web/package-lock.json', 'supervisor/Cargo.lock', 'scripts/fnos-platform.lock'} <= locks.keys(), '缺少构建锁')
    return dict(commit=commit, tree_sha256=digest(encode(records)), diff_sha256=digest(encode(dirty)),
                changed=len(dirty)), locks


def profile(project, target, signed, fnpack):
    check_lock()
    source, locks = fingerprint()
    manifest = ROOT / ('app/manifest' if project == 'kimicode' else 'manifest')
    version, = re.findall(r'(?m)^version[ \t]*=[ \t]*(\S+)[ \t]*$', manifest.read_text())
    tools = {tool: subprocess.check_output([tool, '--version'], cwd=ROOT, text=True).strip()
             for tool in ('cargo', 'rustc', 'node', 'npm')}
    tools.update(python=platform.python_version(), host=platform.machine(), fnpack=decode(fnpack.read_bytes()),
                 source_date_epoch=os.environ.get('SOURCE_DATE_EPOCH', '0'))
    result = dict(project=project, target=PROFILES[target]._asdict(), signed=signed, version=version,
                  tools=tools, locks=locks, source=source)
    check_profile(result)
    return result


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('action', choices=('freeze', 'issue'))
    parser.add_argument('project', choices=('kimicode', 'qwenpaw'))
    parser.add_argument('target', choices=PROFILES)
    parser.add_argument('mode', choices=('signed', 'debug'))
    parser.add_argument('work', type=Path)
    parser.add_argument('package', nargs='?', type=Path)
    args = parser.parse_args()
    path = args.work / 'profile.json'
    data = profile(args.project, args.target, args.mode == 'signed', args.work / 'fnpack.json')
    if args.action == 'freeze':
        print('BuildProfile:', write(path, encode(data)))
        return
    require(args.package and path.read_bytes() == encode(data), '构建期间源码、锁或工具链变化，停止出包')
    receipt, _ = inspect(args.package, data)
    print('BuildReceipt SHA-256:', write(sidecar(args.package), receipt))


if __name__ == '__main__':
    main()
