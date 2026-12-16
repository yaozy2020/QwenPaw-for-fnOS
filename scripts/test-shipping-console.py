#!/usr/bin/env python3
"""Check the actual transport objects and upgrade history, independent of the packer."""
import gzip
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

from shared_console import compose_beta, legacy_index
from shipping_patch import ROOT, shipping_patches, shipping_payloads


def digest(data):
    return hashlib.sha256(data).hexdigest()


def files(manifest):
    return {f['path']: f for f in manifest['files']}


def console(manifest):
    return {p: f['sha256'] for p, f in files(manifest).items() if p.startswith('console/')}


class ShippingConsoleTests(unittest.TestCase):
    def test_beta_requires_bundled_provider(self):
        with tempfile.TemporaryDirectory() as tmp:
            patches = Path(tmp) / 'patches'
            patches.mkdir()
            (patches / 'verified-version').write_text('2.3.0.post1\n')
            (patches / 'retained-versions').write_text('2.3.1b2\n')
            for version in ('2.3.0.post1', '2.3.1b2'):
                target = patches / f'qwenpaw-{version}-base-path'
                target.mkdir()
                (target / 'manifest.json').write_text(json.dumps(dict(base_version=version, console_complete=True)))
            with self.assertRaisesRegex(ValueError, 'Console provider 2.3.1'):
                list(shipping_payloads(Path(tmp)))

    def test_post1_cannot_receive_beta_console(self):
        source = dict(shipping_patches())['2.3.0.post1']
        with self.assertRaisesRegex(ValueError, 'unsupported shared Console consumer'):
            compose_beta((source / 'manifest.json').read_bytes(), {})

    def test_reject_changed_or_already_adapted_entry(self):
        source = dict(shipping_patches())['2.3.1']
        html = (source / 'payload/console/index.html').read_bytes()
        for changed in (html.replace(b'qwenpaw-base-path', b'other-path'),
                        html.replace(b'<base href="/" />', b''), legacy_index(html)):
            with self.assertRaisesRegex(ValueError, 'base path placeholders'):
                legacy_index(changed)

    def test_staged_console_groups_and_upgrade_history(self):
        sources = dict(shipping_patches())
        stable = sources['2.3.1']
        expected = console(json.loads((stable / 'manifest.json').read_bytes()))
        with tempfile.TemporaryDirectory() as tmp:
            output = Path(tmp) / 'stage'
            output.mkdir()
            subprocess.run([sys.executable, '-B', ROOT / 'scripts/shipping_patch.py', '--stage', output], check=True)
            objects = output / 'console-sha256'
            references = set()
            entries = set()
            for version, source in sources.items():
                with self.subTest(version=version):
                    target = output / source.name
                    raw = (source / 'manifest.json').read_bytes()
                    before = json.loads(raw)
                    staged = (target / 'manifest.json').read_bytes()
                    after = json.loads(staged)
                    paths = files(after)
                    for name, item in files(before).items():
                        if not name.startswith('console/'):
                            self.assertEqual(paths[name], item)
                            self.assertEqual((target / 'payload' / name).read_bytes(), (source / 'payload' / name).read_bytes())
                    for name, sha in console(after).items():
                        if not name.endswith(('.br', '.gz')) and name + '.gz' in paths:
                            sha = paths[name + '.gz']['sha256']
                        references.add(sha)
                    if version not in ('2.3.1b2', '2.3.1b3'):
                        self.assertEqual(staged, raw)
                        continue
                    for key, value in before.items():
                        if key not in ('files', 'delete_files'):
                            self.assertEqual(after[key], value)
                    shared = console(after)
                    self.assertTrue(shared.keys() == expected.keys(), 'Beta Console does not match 2.3.1 asset paths')
                    changes = {p for p, h in shared.items() if h != expected[p]}
                    self.assertEqual(changes, {'console/index.html' + ext for ext in ('', '.gz', '.br')})
                    self.check_history(before, after)
                    logical = target
                    for name, sha in shared.items():
                        path = logical / 'payload' / name
                        path.parent.mkdir(exist_ok=True, parents=True)
                        data = (gzip.decompress((objects / shared[name + '.gz']).read_bytes())
                                if name + '.gz' in shared else (objects / sha).read_bytes())
                        self.assertEqual(digest(data), sha)
                        path.write_bytes(data)
                    index = (logical / 'payload/console/index.html').read_bytes()
                    self.assertEqual(index.count(b'window.__qpBase = "";'), 1)
                    self.assertIn(b'.content = window.__qpBase;', index)
                    entries.add(shared['console/index.html'])
                    result = subprocess.run(['node', ROOT / 'scripts/check-console-payload.mjs',
                                             '--patch-root', logical, '--json'], capture_output=True)
                    report = json.loads(result.stdout)
                    self.assertTrue(result.returncode == 0 and report['ok'], report['errors'])
            self.assertEqual(len(entries), 1)
            self.assertEqual({p.name for p in objects.iterdir()}, references)

    def check_history(self, before, after):
        deleted = {f['path']: f for f in after['delete_files']}
        installed = files(after)
        self.assertEqual(len(deleted), len(after['delete_files']))
        self.assertFalse(deleted.keys() & installed.keys())
        previous = files(before) | {f['path']: f for f in before['delete_files']}
        self.assertEqual(deleted.keys(), previous.keys() - installed.keys())
        for path, entry in (installed | deleted).items():
            if not path.startswith('console/'):
                continue
            old = previous.get(path, {})
            history = set(old.get('previous_sha256', [])) | {old.get('sha256'), old.get('original_sha256')}
            actual = set(entry.get('previous_sha256', [])) | {entry.get('original_sha256')}
            self.assertEqual(actual - {None, entry.get('sha256')}, history - {None, entry.get('sha256')}, path)
            if path in installed:
                self.assertEqual(entry['original_sha256'], old.get('original_sha256'), path)


if __name__ == '__main__':
    unittest.main()
