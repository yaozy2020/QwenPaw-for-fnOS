"""Exercise complete staged locks using a verified offline wheelhouse and disposable caches."""
import argparse
import hashlib
import importlib.metadata as metadata
import os
from pathlib import Path
import platform
import shutil
import subprocess
import sys
import tempfile
import time

from fnos_platform import BY_ARCH, PROFILES
from shipping_patch import shipping_payloads
from target_locks import check, pins

IMPORTS = '''import importlib.metadata as m, sys
import numpy, cryptography.hazmat.bindings._rust, grpc, PIL._imaging, pydantic_core, onnxruntime
import Tea, proxy_tools, qwenpaw
assert m.version('qwenpaw') == sys.argv[1]
print('imports OK', m.version('qwenpaw'), sys.implementation.cache_tag)
'''


def inspect_site(site, profile, lock):
    import re
    def canonical(name):
        return re.sub(r'[-_.]+', '-', name.lower())
    installed = {canonical(d.name): d.version for d in metadata.distributions(path=[str(site)])}
    for key in pins(lock):
        name, version = key.split('==')
        if installed.get(canonical(name)) != version:
            raise ValueError(f'{profile.arch}: missing {key}')
    count = 0
    for path in site.rglob('*'):
        if not path.is_file() or path.is_symlink():
            continue
        with path.open('rb') as stream:
            header = stream.read(20)
        if header[:4] == b'\x7fELF':
            if int.from_bytes(header[18:20], 'little') != profile.elf_machine:
                raise ValueError(f'{profile.arch}: wrong ELF {path.relative_to(site)}')
            count += 1
    if not count:
        raise ValueError('no native libraries found')
    return count


def exercise(root, wheels, profile, version, payload, cross):
    host = BY_ARCH[platform.machine()]
    bootstrap = root / 'bootstrap.lock'
    if cross:
        host_payload = next(p for v, _, _, p in shipping_payloads(platform=host.platform) if v == version)
        bootstrap.write_bytes(host_payload['app/bootstrap.lock'])
    else:
        bootstrap.write_bytes(payload['app/bootstrap.lock'])
    lock = root / 'requirements.lock'
    lock.write_bytes(payload['app/requirements.lock'])
    cache = root / 'cache'
    env = dict(PATH='/usr/bin:/bin', HOME=str(root), UV_CACHE_DIR=str(cache), UV_LINK_MODE='copy',
               TMPDIR=str(root), OPENBLAS_NUM_THREADS='1', OMP_NUM_THREADS='1', PYTHONDONTWRITEBYTECODE='1',
               PIP_CONFIG_FILE=os.devnull, UV_OFFLINE='1', UV_PYTHON_DOWNLOADS='never')

    def run(*args):
        subprocess.run(args, cwd=root, env=env, check=True, timeout=360)

    for phase in ('cold', 'warm', 'recovered'):
        if phase == 'recovered':
            if hashlib.sha256(cached.read_bytes()).digest() == original:
                raise ValueError('corrupt cache was not detected')
            cache.rename(root / 'quarantine')
        start = time.monotonic()
        venv = root / 'venv'
        if venv.exists():
            shutil.rmtree(venv)
        run(sys.executable, '-IB', '-m', 'venv', '--without-pip', venv)
        py = venv / 'bin/python3'
        uv = venv / 'bin/uv'
        site = venv / 'lib/python3.12/site-packages'
        run(sys.executable, '-IB', '-m', 'pip', '--python', py, 'install', '-q', '--no-index', '--no-deps',
            '--no-compile', '--require-hashes', '--find-links', wheels, '-r', bootstrap)
        extra = []
        if cross:
            site = root / 'cross-site'
            if site.exists():
                shutil.rmtree(site)
            extra = ['--target', site, '--python-platform', profile.arch + '-manylinux_2_36', '--python-version', '3.12']
        run(uv, 'pip', 'install', '-q', '--no-index', '--find-links', wheels, '--python', py,
            '--require-hashes', '--no-build-isolation', '--upgrade', '-r', lock, *extra)
        count = inspect_site(site, profile, lock.read_bytes())
        installed = site / 'qwenpaw/__init__.py'
        digest = hashlib.sha256(installed.read_bytes()).digest()
        if phase == 'cold':
            original = digest
            cached = next(cache.glob('archive-v0/*/qwenpaw/__init__.py'))
        elif digest != original:
            raise ValueError('corrupt cache entered the target environment')
        if not cross:
            run(uv, 'pip', 'check', '--python', py)
            run(py, '-IB', '-c', IMPORTS, version)
        print(profile.arch, version, phase, count, 'ELF', round(time.monotonic() - start, 2), 'seconds', flush=True)
        if phase == 'warm':
            if not cached.is_file() or installed.samefile(cached):
                raise ValueError('cache missing or linked to active environment')
            cached.write_bytes(b'corrupt cache\n')
    if cross:
        print('cross-assembled only; run imports on target CPython:', site, flush=True)


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('wheelhouse', type=Path)
    parser.add_argument('--platform', choices=PROFILES, required=True)
    parser.add_argument('--cross-output', type=Path)
    args = parser.parse_args()
    profile = PROFILES[args.platform]
    if sys.implementation.cache_tag != 'cpython-312' or bool(args.cross_output) != (profile.arch != platform.machine()):
        parser.error('use CPython 3.12; --cross-output is required only for cross assembly')
    wheels = args.wheelhouse.resolve(strict=True)
    check(wheels)
    for version, _, _, payload in shipping_payloads(platform=profile.platform):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            exercise(root, wheels, profile, version, payload, bool(args.cross_output))
            if args.cross_output:
                args.cross_output.mkdir(parents=True, exist_ok=True)
                shutil.move(root / 'cross-site', args.cross_output / version)
