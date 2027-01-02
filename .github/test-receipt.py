"""Run offline acceptance checks against a trusted pair of real candidate FPKs."""
import argparse
from pathlib import Path
import shutil
import tempfile
import unittest
from unittest.mock import patch

import sys

if Path(__file__).parent.name == '.github':
    sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'scripts'))

import fnos_receipt as receipt


def complete_measurements(gate, report):
    checks = report['checks']
    for name, minimum in gate.TARGETS[report['subject']['project']].items():
        checks[name].update(samples=21, baseline_p50=100, candidate_p50=100 - minimum,
                            baseline_p95=110, candidate_p95=103)
    checks['device.resource_samples'].update(peak_rss_kib=32, swap_kib=0, temp_kib=10, cold_ms=100, ready_ms=170)


class ReceiptTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.x86 = receipt.verify(args.x86, args.x86_sha)
        cls.arm = receipt.verify(args.arm, args.arm_sha)

    def test_same_batch_in_either_order(self):
        changed = {'manifest'} | self.x86.supervisors
        if self.x86.project == 'qwenpaw':
            for root in receipt.PATCHES:
                changed.add(root + '/manifest.json')
                changed.update(f'{root}/payload/{lock}' for lock in receipt.LOCKS)
        self.assertEqual(receipt.compare(self.x86, self.arm), sorted(changed))
        self.assertEqual(receipt.compare(self.arm, self.x86), sorted(changed))

    def test_independent_receipt_digest_and_package_required(self):
        with tempfile.TemporaryDirectory() as tmp:
            package = Path(tmp) / args.x86.name
            shutil.copyfile(args.x86, package)
            record = receipt.sidecar(package)
            data = receipt.sidecar(args.x86).read_bytes()
            record.write_bytes(data + b' ')
            with self.assertRaisesRegex(ValueError, '可信回执'):
                receipt.verify(package, args.x86_sha)
            record.write_bytes(data)
            with self.assertRaisesRegex(ValueError, '可信回执'):
                receipt.verify(package, args.arm_sha)
            with package.open('r+b') as stream:
                stamp = stream.read(5)[4]
                stream.seek(4)
                stream.write(bytes([stamp ^ 1]))
            with self.assertRaisesRegex(ValueError, 'BuildReceipt 与成品不匹配'):
                receipt.verify(package, args.x86_sha)

    def test_reject_same_target_or_different_source(self):
        with self.assertRaisesRegex(ValueError, '两个目标'):
            receipt.compare(self.x86, self.x86)
        with patch.dict(self.arm.profile['source'], tree_sha256='0' * 64):
            with self.assertRaisesRegex(ValueError, '不同批'):
                receipt.compare(self.x86, self.arm)

    def test_ci_needs_every_prerequisite(self):
        import fnos_candidate as gate
        project = self.x86.project
        needs = {job: dict(result='success', outputs={key.replace('.', '_'): 'success' for key in keys})
                 for job, keys in gate.JOBS[project].items()}
        results = gate.prerequisites(project, needs)
        self.assertEqual(set(results), {key for keys in gate.JOBS[project].values() for key in keys})
        for job, data in needs.items():
            for state in ('skipped', 'cancelled', 'failure'):
                with patch.dict(data, result=state), self.assertRaises(ValueError):
                    gate.prerequisites(project, needs)
                for step in data['outputs']:
                    with patch.dict(data['outputs'], {step: state}), self.assertRaises(ValueError):
                        gate.prerequisites(project, needs)
            with self.assertRaises(ValueError):
                gate.prerequisites(project, {k: v for k, v in needs.items() if k != job})

    def test_acceptance_is_per_platform_and_fails_closed(self):
        import fnos_candidate as gate
        for arch in ('x86', 'arm'):
            with self.subTest(platform=arch):
                subject = {'project': self.x86.project, 'platform': arch, 'fpk_sha256': '1' * 64}
                report = gate.template(subject)
                checks = report['checks']
                self.assertIn('device.arm_pressure' if arch == 'arm' else 'device.upgrade', checks)
                self.assertEqual(set(gate.blockers(report, subject)), set(checks))
                for item in checks.values():
                    item.update(status='passed', evidence='fixture')
                complete_measurements(gate, report)
                self.assertEqual(gate.blockers(report, subject), {})
                with patch.dict(checks['ci'], fpk_sha256='9' * 64), self.assertRaises(ValueError):
                    gate.blockers(report, subject)
                with patch.dict(checks['device.resource_samples'], swap_kib=-1), self.assertRaises(ValueError):
                    gate.blockers(report, subject)
                for state in ('failed', 'skipped', 'not_run'):
                    with patch.dict(checks['device.upgrade'], status=state):
                        self.assertEqual(gate.blockers(report, subject), {'device.upgrade': state})
                with patch.dict(checks['device.upgrade'], evidence=' '), self.assertRaises(ValueError):
                    gate.blockers(report, subject)
                with patch.dict(checks['device.upgrade'], status='ok'), self.assertRaises(ValueError):
                    gate.blockers(report, subject)
                for key in ('platform', 'fpk_sha256'):
                    with self.assertRaises(ValueError):
                        gate.blockers(report, dict(subject, **{key: 'other'}))
                del checks['device.upgrade']
                with self.assertRaises(ValueError):
                    gate.blockers(report, subject)

    def test_performance_needs_measured_reduction(self):
        import fnos_candidate as gate
        subject = {'project': self.x86.project, 'platform': 'arm', 'fpk_sha256': '2' * 64}
        report = gate.template(subject)
        complete_measurements(gate, report)
        for name, minimum in gate.TARGETS[self.x86.project].items():
            item = report['checks'][name]
            for observed in (101 - minimum, -1, 0, float('nan'), True, None):
                with self.subTest(metric=name, observed=observed), patch.dict(
                    item, status='passed', evidence='fixture', baseline_p50=100, candidate_p50=observed
                ), self.assertRaises(ValueError):
                    gate.blockers(report, subject)

    def test_archive_rejects_wrong_pair_and_stale_records(self):
        import fnos_candidate as gate
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            for platform, source in [('x86', args.x86), ('arm', args.arm)]:
                folder = root / platform
                folder.mkdir()
                for suffix in ('', '.receipt.json', '.sha256', '.fnpack.json'):
                    shutil.copyfile(str(source) + suffix, folder / (source.name + suffix))
            trusted = [args.x86_sha, args.arm_sha]
            with self.assertRaises(ValueError):
                gate.pair(root, trusted[::-1])
            extra = root / 'x86' / 'unlisted.json'
            extra.write_text('{}')
            with self.assertRaises(ValueError):
                gate.pair(root, trusted)
            extra.unlink()
            pair = gate.pair(root, trusted)
            gate.prepare(root, pair)
            with self.assertRaises(ValueError):
                gate.prepare(root, pair)
            for arch in ('x86', 'arm'):
                self.assertIn('device.upgrade', gate.check(root, pair, arch))
            record = root / 'x86/acceptance.json'
            original = record.read_bytes()
            report = receipt.decode(original)
            for item in report['checks'].values():
                item.update(status='passed', evidence='fixture')
            complete_measurements(gate, report)
            record.write_bytes(receipt.encode(report))
            self.assertIn('signed_package', gate.check(root, pair, 'x86'))
            with self.assertRaisesRegex(ValueError, '签名包'):
                gate.check(root, pair, 'x86', (args.x86, args.x86_sha))
            shutil.copyfile(root / 'arm/acceptance.json', record)
            with self.assertRaises(ValueError):
                gate.check(root, pair, 'x86')
            record.write_bytes(original)
            (root / 'x86/differences.json').write_text('{}')
            with self.assertRaises(ValueError):
                gate.check(root, pair, 'x86')
            self.assertIn('device.upgrade', gate.check(root, pair, 'arm'))
            (root / 'x86' / (args.x86.name + '.sha256')).write_text('bad')
            with self.assertRaises(ValueError):
                gate.pair(root, trusted)

    def test_reject_shared_content_changes(self):
        web = {'kimicode': 'app/www/plugins/fnos/projects.js', 'qwenpaw': 'app/www/dsh-web/index.html'}
        for name in ('cmd/main', web[self.arm.project]):
            with self.subTest(name=name), patch.dict(self.arm.files[name], sha256='0' * 64):
                with self.assertRaisesRegex(ValueError, '白名单外差异'):
                    receipt.compare(self.x86, self.arm)
        if self.arm.project == 'qwenpaw':
            for root in receipt.PATCHES:
                name = f'{root}/payload/app/requirements.lock'
                with self.subTest(name=name), patch.dict(self.arm.files[name], sha256='0' * 64):
                    with self.assertRaisesRegex(ValueError, '锁摘要不匹配'):
                        receipt.compare(self.x86, self.arm)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    for target in ('x86', 'arm'):
        parser.add_argument(target, type=Path)
        parser.add_argument(target + '_sha')
    args = parser.parse_args()
    unittest.main(argv=[__file__])
