"""Exercise an audited FPK supervisor with the local health runtime in an isolated namespace."""
import argparse
import hashlib
import importlib.util
import io
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import tempfile

from shipping_console import payloads

ROOT = Path(__file__).resolve().parents[1]
SPEC = importlib.util.spec_from_file_location('runtime_contract', ROOT / 'scripts/test-runtime-venv-contract.py')
contract = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(contract)
VERSION = '2.3.1.post1'


def digest(data):
    return hashlib.sha256(data).hexdigest()


def stage(fpk, expected, app, callbacks=None):
    package = fpk.read_bytes()
    assert digest(package) == expected
    with tarfile.open(fileobj=io.BytesIO(package), mode='r:gz') as outer:
        if callbacks is not None:
            callbacks.mkdir()
            for name in ('upgrade_init', 'upgrade_callback', 'qwenpaw-supervisor'):
                member, = (m for m in outer if m.name.removeprefix('./') == 'cmd/' + name)
                assert member.isfile() and member.mode == 0o755
                (callbacks / name).write_bytes(outer.extractfile(member).read())
                (callbacks / name).chmod(member.mode)
        data = outer.extractfile(next(m for m in outer if m.name.removeprefix('./') == 'app.tgz')).read()
    with tarfile.open(fileobj=io.BytesIO(data), mode='r:gz') as archive:
        files = {m.name.removeprefix('./'): m for m in archive if m.isfile()}
        reviewed = {'www/dsh-web/' + path: content for path, content in payloads().items()}
        assert {name for name in files if name.startswith('www/dsh-web/')} == set(reviewed)
        binary = 'bin/qwenpaw-supervisor'
        patches = [name for name in files if name.startswith('www/patches/')]
        assert patches and all('..' not in Path(name).parts for name in patches)
        for name in [binary, *reviewed, *patches]:
            member = files[name]
            content = archive.extractfile(member).read()
            if name not in patches:
                assert member.mode == (0o755 if name == binary else 0o444)
            if name in reviewed:
                assert content == reviewed[name]
            path = app / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(content)
            path.chmod(member.mode)
    print('FPK', expected, 'SUPERVISOR', digest((app / binary).read_bytes()), flush=True)
    return app / binary


def prepare(paths):
    venv = paths['home'] / 'venv'
    (venv / 'bin').mkdir(parents=True)
    shutil.copy2(ROOT / 'supervisor/target/release/qwenpaw-test-runtime', venv / 'bin/python3')
    (venv / 'installed').write_text(VERSION)
    site = venv / 'lib/python3.12/site-packages'
    package = site / 'qwenpaw'
    payload = ROOT / 'patches' / f'qwenpaw-{VERSION}-base-path'
    manifest = paths['appdest'] / 'www/patches' / payload.name / 'manifest.json'
    (venv / '.qwenpaw-base-path-patch').write_text(digest(manifest.read_bytes()))
    (package / 'app').mkdir(parents=True)
    for name in ['auth.py', '_app.py', 'console_static.py', 'fnos_entry.py']:
        shutil.copy2(payload / 'payload/app' / name, package / 'app' / name)
    shutil.copy2(ROOT / 'scripts/testdata/console-static/app/base_path.py', package / 'app/base_path.py')
    shutil.copytree(payload / 'payload/console', package / 'console')
    dist = site / f'qwenpaw-{VERSION}.dist-info'
    dist.mkdir()
    (dist / 'METADATA').write_text(f'Name: qwenpaw\nVersion: {VERSION}\n')
    (paths['var'] / 'qwenpaw-version').write_text(VERSION + '\n')
    return venv, package / 'console'


def fingerprint(venv, pin, builtin):
    files = [pin, *sorted(venv.rglob('*')), *sorted(builtin.rglob('*'))]
    return digest(json.dumps([(p.name, p.stat().st_mode, digest(p.read_bytes())) for p in files
                              if p.is_file() and not p.name.startswith('.qwenpaw-test-runtime')]).encode())


def fixture(root):
    port = contract.free_port()
    paths, env = contract.create_trim_fixture(root, Path(sys.executable).resolve(), 'https://127.0.0.1:1',
                                             port, contract.free_port((port,)))
    control = root / 'control'
    control.mkdir()
    env['QWENPAW_TEST_CONTROL'] = str(control)
    env.pop('QWENPAW_BASE_PATH_PATCH', None)
    return paths, env, control, port


def register(auth):
    auth.parent.mkdir(exist_ok=True)
    auth.write_text(json.dumps({'user': {'username': 'fixture', 'password_salt': 'a' * 32,
                                         'password_hash': 'scrypt$32768$8$1$' + 'b' * 64}}))


def management(base):
    def api(route='console-addon', data=None, expected=200):
        code, result, _ = contract.http_json(base + '/' + route, token=contract.TOKEN,
                                            method='GET' if data is None else 'POST', body=data, timeout=30)
        assert code == expected, (route, code)
        if expected == 200:
            assert result['success'], route
        return result
    return api


def process(var, role, program, control):
    pid = int((var / f'{role}.pid').read_text())
    info = contract.read_process_identity(pid)
    stat = program.stat()
    assert info and (info['device'], info['inode']) == (stat.st_dev, stat.st_ino)
    assert os.fsencode(f'QWENPAW_TEST_CONTROL={control}') in info['environ']
    if role == 'supervisor':
        assert info['starttime'] == int((var / 'supervisor.pid.starttime').read_text())
        assert os.fsencode(f'TRIM_PKGVAR={var}') in info['environ']
    else:
        assert info['cmdline'][:6] == [os.fsencode(program), b'-m', b'qwenpaw', b'app', b'--host', b'127.0.0.1']
    return info


def run(args, root):
    paths, env, control, _ = fixture(root)
    contract.BIN = stage(args.fpk, args.sha256, paths['appdest'])
    venv, wheel = prepare(paths)
    var = paths['var']
    pin = var / 'qwenpaw-version'
    builtin = paths['appdest'] / 'www/dsh-web'
    launcher = venv / 'bin/python3'
    helper = launcher
    if args.runner:
        helper = launcher.with_name('python3.real')
        launcher.rename(helper)
        launcher.write_text('#!/bin/sh\nexec "${0%/*}/python3.real" "$@"\n')
        launcher.chmod(0o755)
    before = fingerprint(venv, pin, builtin)
    proc, identity, log, log_path, base = contract.start_supervisor(root, env, runner=args.runner)

    api = management(base)

    def active(directory):
        pid = int((var / 'kernel.pid').read_text())
        health = venv / '.qwenpaw-test-runtime-health'
        contract.wait_for(lambda: f'pid={pid} version={VERSION}' in health.read_text().splitlines(),
                          timeout=10, description='waiting for the managed kernel health probe',
                          process=proc, log_path=log_path)
        state = process(var, 'kernel', helper, control)
        assert state['pid'] == pid
        assert os.fsencode(f'QWENPAW_CONSOLE_STATIC_DIR={directory}') in state['environ']
        return pid, state['starttime']

    try:
        initial = api()
        assert initial['current'] == 'stopped' and initial['selection'] == 'official'
        assert initial['unavailable'] == 'register'
        store = var / 'official-console' / VERSION
        assert not store.exists(), 'GET published a Console'
        api('start', {})
        [official] = [p for p in store.iterdir() if p.is_dir()]
        assets = {str(p.relative_to(official)): digest(p.read_bytes()) for p in official.rglob('*') if p.is_file()}
        assert assets == {str(p.relative_to(wheel)): digest(p.read_bytes()) for p in wheel.rglob('*') if p.is_file()}
        assert official.name == digest(json.dumps(assets, sort_keys=True, ensure_ascii=False, separators=(',', ':')).encode())
        assert all(p.stat().st_mode & 0o777 == (0o555 if p.is_dir() else 0o444) for p in [official, *official.rglob('*')])
        first = active(official)
        print('OFFICIAL_VERIFIED', VERSION, official.name, len(assets))
        if args.runner:
            wrapper = launcher.read_bytes()
            launcher.unlink()
            try:
                launcher.symlink_to(helper.name)
                rejected = api('restart', {}, expected=409)
                assert 'aarch64' in rejected['error'] and 'python312' in rejected['error']
                assert active(official) == first
                print('WRONG_ARCH_REJECTED_BEFORE_STOP', first)
            finally:
                launcher.unlink()
                launcher.write_bytes(wrapper)
                launcher.chmod(0o755)
        auth = paths['share'] / '.qwenpaw.secret/auth.json'
        auth.parent.mkdir(exist_ok=True)
        auth.write_text(json.dumps({'jwt_secret': 'test-only'}))
        enable = {'selection': 'dsh-web', 'revision': initial['revision']}
        api(data=enable, expected=400)
        register(auth)
        saved = api(data=enable)
        assert saved['pending_restart'] and saved['current'] == 'official' and active(official) == first
        api(data=enable, expected=409)
        api('restart', {})
        second = active(builtin)
        assert api()['current'] == 'dsh-web'
        saved = api(data={'selection': 'official', 'revision': saved['revision']})
        assert saved['pending_restart'] and active(builtin) == second
        api('restart', {})
        active(official)
        assert api()['current'] == 'official'
        after = fingerprint(venv, pin, builtin)
        assert before == after and (var / 'console-preference.json').stat().st_mode & 0o777 == 0o600
        print('OFFLINE_SWITCH_PASS official -> built-in -> official; environment, pin, assets, modes', after)
        api('stop', {})
        saved = api(data={'selection': 'dsh-web', 'revision': saved['revision']})
        assert saved['current'] == 'stopped' and not saved['pending_restart']
        (builtin / 'index.html').unlink()
        api('start', {})
        active(official)
        status = api()
        assert status['reason'] == 'damaged' and status['current'] == 'official'
        print('DAMAGED_FALLBACK_PASS')
        fallback_fingerprint = fingerprint(venv, pin, builtin)
        patch = paths['appdest'] / 'www/patches' / f'qwenpaw-{VERSION}-base-path'
        manifest_path = patch / 'manifest.json'
        manifest = json.loads(manifest_path.read_bytes())
        entry = next(f for f in manifest['files'] if f['path'] == 'console/index.html')
        replacement = (wheel / 'index.html').read_bytes() + b'\n'
        entry['sha256'] = digest(replacement)
        manifest['files'] = [f for f in manifest['files'] if f['path'] not in
                             {'console/index.html.gz', 'console/index.html.br'}]
        manifest_path.chmod(0o644)
        manifest_path.write_text(json.dumps(manifest))
        api('restart', {})
        active(official)
        assert not api()['official_missing'] and not list(store.glob('.stage-*'))
        obj = patch.parent / 'console-sha256' / entry['sha256']
        [history] = store.glob('verified-*.json')
        previous = history.read_bytes()
        obj.write_bytes(replacement[:-1] + b'!')
        api('restart', {})
        active(official)
        assert api()['current'] == 'official' and history.read_bytes() == previous
        assert [p for p in store.iterdir() if p.is_dir()] == [official]
        print('CORRUPT_OBJECT_FALLBACK_PASS')
        obj.write_bytes(replacement)
        api('restart', {})
        [new] = [p for p in store.iterdir() if p.is_dir() and p != official]
        active(new)
        assert (new / 'index.html').read_bytes() == replacement
        [history] = store.glob('verified-*.json')
        assert history.stat().st_mode & 0o777 == 0o600
        assert json.loads(history.read_bytes()) == [new.name, official.name]
        page = new / 'index.html'
        page.chmod(0o644)
        page.write_bytes(b'broken')
        page.chmod(0o444)
        api('restart', {})
        active(official)
        assert not api()['official_missing']
        protocol = wheel.parent / 'app/console_static.py'
        original = protocol.read_bytes()
        protocol.write_bytes(original + b'\n')
        api('restart', {})
        active(Path('/dev/null'))
        assert api()['official_missing'], 'incompatible history was accepted'
        protocol.write_bytes(original)
        api('restart', {})
        active(official)
        assert fingerprint(venv, pin, builtin) == fallback_fingerprint
        (official / 'index.html').chmod(0o644)
        api('restart', {})
        active(Path('/dev/null'))
        assert api()['official_missing'] and api('status')['running']
        print('OFFICIAL_FALLBACK_PASS missing object -> last good; damaged tree -> previous; both bad -> management')
    finally:
        contract.stop_supervisor(proc, identity, env, log, log_path)
    assert not contract.FAILURES


def check_migration(root, app, callbacks, name, legacy, selection, reason):
    paths, env, control, port = fixture(root)
    (control / 'fail-pip').touch()
    (app / 'ui').mkdir(exist_ok=True)
    shutil.copy2(paths['appdest'] / 'ui/config', app / 'ui/config')
    paths['appdest'] = app
    env.update(TRIM_APPDEST=str(app), TRIM_APP_STATUS='UPGRADE')
    var = paths['var']
    old, pref = var / 'console-addon.json', var / 'console-preference.json'
    if legacy is not None:
        old.write_bytes(legacy)
    auth = paths['share'] / '.qwenpaw.secret/auth.json'
    if name != 'unregistered':
        register(auth)
    venv, wheel = prepare(paths)
    binary = app / 'bin/qwenpaw-supervisor'
    api = management(f'http://127.0.0.1:{port}')
    pin, builtin = var / 'qwenpaw-version', app / 'www/dsh-web'
    before = fingerprint(venv, pin, builtin)
    saved = None
    if name == 'existing':
        saved = json.dumps({'schema': 1, 'generation': 7, 'selection': selection, 'reason': None}).encode()
        pref.write_bytes(saved)
        pref.chmod(0o600)

    def command(*args):
        subprocess.run(args, cwd=root, env=env, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                       check=True, timeout=90)

    for cycle in range(2):
        supervisor = None
        if cycle and name == 'existing':
            auth.unlink()
            reason = 'register'
        expected = 'official' if reason else selection
        try:
            command(callbacks / 'upgrade_init')
            command(callbacks / 'upgrade_callback')
            supervisor = process(var, 'supervisor', binary, control)
            assert pref.is_file() and not pref.is_symlink() and pref.stat().st_nlink == 1
            assert pref.stat().st_mode & 0o777 == 0o600
            if saved is None:
                saved = pref.read_bytes()
                assert json.loads(saved) == {'schema': 1, 'generation': 0, 'selection': selection, 'reason': reason}
            assert pref.read_bytes() == saved
            status = api()
            assert status['revision'] == digest(saved) and status['reason'] == reason
            assert status['selection'] == selection and status['next'] == expected and status['current'] == 'stopped'
            api('start', {})
            assert api()['current'] == expected
            active = process(var, 'kernel', venv / 'bin/python3', control)
            static = builtin
            if expected == 'official':
                static, = (p for p in (var / 'official-console' / VERSION).iterdir() if p.is_dir())
                assert (static / 'index.html').read_bytes() == (wheel / 'index.html').read_bytes()
            assert os.fsencode(f'QWENPAW_CONSOLE_STATIC_DIR={static}') in active['environ']
        finally:
            if (var / 'supervisor.pid').exists():
                current = process(var, 'supervisor', binary, control)
                assert supervisor is None or all(current[k] == supervisor[k] for k in ('pid', 'starttime'))
                command(binary, 'service', 'stop')
        for tracked in (supervisor, active):
            current = contract.read_process_identity(tracked['pid'])
            assert not current or current['starttime'] != tracked['starttime']
        assert contract.tcp_port_closed(port) and not (app / 'app.sock').exists()
        assert not any((control / flag).exists() for flag in ('pip-started', 'pip-attempts'))
        assert fingerprint(venv, pin, builtin) == before and pref.read_bytes() == saved
        assert (old.read_bytes() if old.exists() else None) == legacy
        if cycle == 0 and name == 'matched':
            legacy = b'{'
            old.write_bytes(legacy)
    print('MIGRATION_PASS', name, selection, reason, 'upgrades=2', digest(saved), before, flush=True)


def run_migrations(args, root):
    app, callbacks = root / 'target', root / 'cmd'
    binary = stage(args.fpk, args.sha256, app, callbacks)
    assert binary.read_bytes() == (callbacks / binary.name).read_bytes()
    package = (ROOT / 'vendor/dsh-web/dsh-web.qpa').read_bytes()
    checksum = json.loads((app / 'www/dsh-web/manifest.json').read_bytes())['package_sha256']
    assert digest(package) == checksum

    def stored(payload=package, enabled=True, claimed=None):
        current = {'sha256': claimed or digest(payload), 'payload': payload.decode()}
        return json.dumps({'enabled': enabled, 'current': current}).encode()

    for name, legacy, selection, reason in [
        ('absent', None, 'official', None),
        ('disabled', stored(enabled=False), 'official', None),
        ('corrupt', b'{', 'official', 'invalid'),
        ('matched', stored(), 'dsh-web', None),
        ('foreign', stored(package + b'\n'), 'official', 'legacy'),
        ('tampered', stored(b'foreign', claimed=checksum), 'official', 'legacy'),
        ('unregistered', stored(), 'official', 'legacy'),
        ('existing', stored(enabled=False), 'dsh-web', None),
    ]:
        with tempfile.TemporaryDirectory(dir=root) as case:
            check_migration(Path(case), app, callbacks, name, legacy, selection, reason)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('fpk', type=Path)
    parser.add_argument('sha256')
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument('--runner', type=Path, help='absolute path to qemu-aarch64-static for the ARM64 supervisor')
    mode.add_argument('--migration', action='store_true', help='exercise upgrade callbacks on the target architecture')
    arguments = parser.parse_args()
    if os.geteuid() == 0 or os.getppid() != 1 or not __debug__:
        parser.error('run as an unprivileged child of the isolated PID 1 test driver, with assertions enabled')
    with tempfile.TemporaryDirectory(prefix='qbc-') as directory:
        (run_migrations if arguments.migration else run)(arguments, Path(directory))
