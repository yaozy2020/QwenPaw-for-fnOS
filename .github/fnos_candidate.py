"""Prepare a verified candidate pair and evaluate one architecture's release evidence."""
import argparse
import json
import math
import os
from pathlib import Path
import subprocess
import sys
import tarfile
import zlib

if Path(__file__).parent.name == '.github':
    sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'scripts'))

from fnos_receipt import compare, decode, digest, encode, require, sidecar, verify, write

PLATFORMS = ('x86', 'arm')
JOBS = {
    'kimicode': {'validate': ('validate',)},
    'qwenpaw': {
        'validate': ('preflight', 'lint', 'audit_report'),
        'web': ('web.tests', 'web.typecheck'),
        'rust': ('rust.tests', 'rust.clippy'),
        'gateway': ('gateway.chromium', 'gateway.webkit'),
        'runtime': ('gateway.uds', 'locked_install', 'lifecycle', 'venv_recovery_7'),
    },
}
REQUIRED = {
    'kimicode': ('reproducible', 'fpk.lifecycle', 'fpk.boundaries', 'fpk.official_engine', 'fpk.upgrade'),
    'qwenpaw': ('dsh.ci', 'dsh.tests', 'dsh.addon', 'fpk.console_content', 'fpk.console_fallback', 'fpk.console_migration',
                'fpk.console_offline_gateway', 'fpk.console_offline_proxy', 'fpk.console_permissions_and_pin'),
}
DEVICE = ('signature', 'install', 'upgrade', 'reinstall_keep', 'start_stop', 'offline', 'disk_full', 'runtime_path',
          'gateway', 'account_isolation', 'revoke', 'recovery', 'rollback', 'power_loss', 'oauth_model', 'resource_samples')
TARGETS = {
    'kimicode': {'perf.adaptation_rss': 30, 'perf.adaptation_time': 40},
    'qwenpaw': {'perf.unchanged_upgrade': 60, 'perf.upgrade_downtime': 30},
}


def pair(root, trusted):
    subjects, inventories = {}, {}
    for arch, sha in zip(PLATFORMS, trusted, strict=True):
        folder = root / arch
        packages = list(folder.glob('*.fpk'))
        require(len(packages) == 1 and not folder.is_symlink(), f'{arch}: 需要唯一候选包')
        package = packages[0]
        checksum = folder / (package.name + '.sha256')
        tools = folder / (package.name + '.fnpack.json')
        required = {package, sidecar(package), checksum, tools}
        allowed = required | {folder / 'differences.json', folder / 'acceptance.json'}
        files = set(folder.iterdir())
        require(required <= files <= allowed, f'{arch}: 候选目录缺件或含额外文件')
        for path in files:
            require(path.is_file() and not path.is_symlink(), f'缺件或链接：{path}')
        inv = verify(package, sha)
        profile = inv.profile
        require(profile['target']['platform'] == arch and not profile['signed'], f'{arch}: 架构或签名状态不符')
        suffix = '-debug' if inv.project == 'qwenpaw' else ''
        require(package.name == f"{inv.project}-{profile['version']}-{arch}{suffix}.fpk", '候选文件名不符')
        actual = decode(sidecar(package).read_bytes())['fpk_sha256']
        require(checksum.read_bytes() == f'{actual}  {package.name}\n'.encode(), f'{arch}: 摘要文件不符')
        require(decode(tools.read_bytes()) == profile['tools']['fnpack'], f'{arch}: fnpack 记录不符')
        inventories[arch] = inv
        subjects[arch] = dict(project=inv.project, version=profile['version'], platform=arch, file=package.name,
                              fpk_sha256=actual, receipt_sha256=sha, source=profile['source'])
    paths = compare(inventories['x86'], inventories['arm'])
    changes = {path: {arch: inv.files[path]['sha256'] for arch, inv in inventories.items()} for path in paths}
    diff = encode(dict(schema=1, packages=subjects, changes=changes))
    return inventories, {arch: dict(subject, differences_sha256=digest(diff)) for arch, subject in subjects.items()}, diff


def template(subject):
    project = subject['project']
    names = ['ci', 'build_audit', 'pair_compare', 'receipt_tests']
    names.extend(name for group in JOBS[project].values() for name in group)
    names.extend(REQUIRED[project])
    names.extend(TARGETS[project])
    names.extend('device.' + name for name in DEVICE)
    if subject['platform'] == 'arm':
        names.append('device.arm_pressure')
    checks = {name: dict(status='not_run', fpk_sha256=subject['fpk_sha256'], evidence='待验') for name in names}
    for name in TARGETS[project]:
        checks[name].update(samples=None, baseline_p50=None, baseline_p95=None, candidate_p50=None, candidate_p95=None)
    checks['device.resource_samples'].update(peak_rss_kib=None, swap_kib=None, temp_kib=None, cold_ms=None, ready_ms=None)
    return dict(schema=1, subject=subject, signed_sha256=None, checks=checks)


def blockers(report, subject):
    expected = template(subject)
    require(set(report) == set(expected) and report['schema'] == 1 and encode(report['subject']) == encode(subject),
            '验收对象、版本或摘要不匹配')
    checks = report['checks']
    require(isinstance(checks, dict) and checks.keys() == expected['checks'].keys(), '必测项缺失或未知')
    pending = {}
    metrics = TARGETS[subject['project']]
    for name, item in checks.items():
        require(isinstance(item, dict) and item.get('status') in ('passed', 'failed', 'skipped', 'not_run'),
                f'{name}: 结论无效')
        require(item.get('fpk_sha256') == subject['fpk_sha256'], f'{name}: 证据与包不符')
        note = item.get('evidence')
        require(isinstance(note, str) and note.strip() and (item['status'] == 'not_run' or note.strip() != '待验'),
                f'{name}: 需要证据或原因')
        if item['status'] != 'passed':
            pending[name] = item['status']
        elif name in metrics:
            count = item.get('samples')
            require(type(count) is int and count > 0, f'{name}: 样本数无效')
            for group in ('baseline', 'candidate'):
                p50, p95 = item.get(group + '_p50'), item.get(group + '_p95')
                require(all(type(v) in (int, float) and math.isfinite(v) for v in (p50, p95))
                        and 0 < p50 <= p95, f'{name}: {group} P50/P95 无效')
            require(item['candidate_p50'] * 100 <= item['baseline_p50'] * (100 - metrics[name]), f'{name}: P50 降幅未达标')
        elif name == 'device.resource_samples':
            for field in ('peak_rss_kib', 'swap_kib', 'temp_kib', 'cold_ms', 'ready_ms'):
                value = item.get(field)
                require(type(value) in (int, float) and math.isfinite(value) and value >= 0
                        and (value > 0 or field in ('swap_kib', 'temp_kib')), f'{name}: {field} 无效')
    return pending


def prerequisites(project, needs):
    require(needs.keys() == set(JOBS[project]), 'CI 前置任务不完整')
    steps = {}
    for job, required in JOBS[project].items():
        result = needs[job]
        require(result['result'] == 'success', f'{job}: {result["result"]}')
        for name in required:
            state = result['outputs'].get(name.replace('.', '_'), 'not_run')
            require(state == 'success', f'{job}/{name}: {state}')
            steps[name] = job
    return steps


def build_evidence(root, subjects, project):
    require(subjects['x86']['project'] == project, '构建项目不符')
    evidence = {'build_audit': 'fnos_receipt.verify: FPK, inventory, ELF, modes, receipt'}
    if os.getenv('GITHUB_ACTIONS') == 'true':
        steps = prerequisites(project, decode(os.environ['CANDIDATE_NEEDS'].encode()))
        source = subjects['x86']['source']
        require(source['commit'] == os.environ['GITHUB_SHA'] and source['changed'] == 0, 'CI 源码与提交不符')
        run = f"GitHub Actions {os.environ['GITHUB_RUN_ID']}/{os.environ['GITHUB_RUN_ATTEMPT']}"
        evidence['ci'] = run
        evidence.update({key: f'{run} {job}/{key}' for key, job in steps.items()})
    args = []
    for arch, subject in subjects.items():
        fpk = root / arch / subject['file']
        args.extend([fpk, subject['receipt_sha256']])
        if project == 'kimicode':
            for path in (fpk, sidecar(fpk)):
                other = root.parent / 'repeat' / arch / path.name
                require(other.is_file() and not other.is_symlink() and not path.samefile(other), '需要独立复建')
                subprocess.run(['cmp', '--', path, other], check=True)
            evidence['reproducible'] = 'cmp FPK + BuildReceipt'
    subprocess.run([sys.executable, '-B', Path(__file__).with_name('test-receipt.py'), *args], check=True)
    evidence['receipt_tests'] = 'test-receipt.py'
    return evidence


def prepare(root, batch, project=None):
    _, subjects, diff = batch
    for arch in PLATFORMS:
        require(len(list((root / arch).iterdir())) == 4, f'{arch}: 保留已有记录')
    evidence = build_evidence(root, subjects, project) if project else {}
    evidence['pair_compare'] = 'differences.json'
    for arch, subject in subjects.items():
        report = template(subject)
        for name, note in evidence.items():
            report['checks'][name].update(status='passed', evidence=note)
        folder = root / arch
        content = (json.dumps(report, ensure_ascii=False, indent=2) + '\n').encode()
        for name, data in [('differences.json', diff), ('acceptance.json', content)]:
            sha = write(folder / name, data)
            if project:
                print(arch, name, sha)
        if project:
            for path in folder.iterdir():
                path.chmod(0o644)
            print(arch, subject['file'], subject['fpk_sha256'], 'BuildReceipt:', subject['receipt_sha256'])


def check(root, batch, arch, signed=None):
    inventories, subjects, diff = batch
    folder = root / arch
    require((folder / 'differences.json').read_bytes() == diff, f'{arch}: 双架构差异记录与成品不符')
    report = decode((folder / 'acceptance.json').read_bytes())
    pending = blockers(report, subjects[arch])
    if not signed:
        pending['signed_package'] = 'not_run'
    else:
        path, sha = Path(signed[0]), signed[1]
        release = verify(path, sha)
        candidate = inventories[arch]
        require(release.profile == dict(candidate.profile, signed=True) and release.files == candidate.files,
                '签名包与同架构候选来源或载荷不符')
        require(report['signed_sha256'] == digest(path.read_bytes()), '真机验收记录与签名包不符')
    return pending


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('action', choices=['prepare', 'gate'])
    parser.add_argument('batch', type=Path)
    parser.add_argument('x86_receipt_sha256')
    parser.add_argument('arm_receipt_sha256')
    parser.add_argument('target', help='project for prepare; x86 or arm for gate')
    parser.add_argument('--signed', nargs=2, metavar=('FPK', 'RECEIPT_SHA256'))
    args = parser.parse_args()
    try:
        batch = pair(args.batch, (args.x86_receipt_sha256, args.arm_receipt_sha256))
        if args.action == 'prepare':
            require(args.target in JOBS and not args.signed, '只接受未签名候选')
            prepare(args.batch, batch, args.target)
            return 0
        require(args.target in PLATFORMS, '需要 x86 或 arm')
        pending = check(args.batch, batch, args.target, args.signed)
        print(json.dumps(dict(subject=batch[1][args.target], blocked=pending, eligible=not pending), ensure_ascii=False))
        return int(bool(pending))
    except (ValueError, TypeError, KeyError, OSError, EOFError, OverflowError, RecursionError,
            subprocess.CalledProcessError, tarfile.TarError, zlib.error) as error:
        parser.exit(2, f'candidate: {error}\n')


if __name__ == '__main__':
    sys.exit(main())
