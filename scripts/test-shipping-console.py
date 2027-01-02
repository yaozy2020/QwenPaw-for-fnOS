#!/usr/bin/env python3
"""Check the actual transport objects and staged manifests, independent of the packer."""
import gzip
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

from shipping_patch import ROOT, SOURCE_COMMITS, gzip_originals, shipping_patch, shipping_payloads, shipping_patches


def digest(data):
    return hashlib.sha256(data).hexdigest()


def files(manifest):
    return {f['path']: f for f in manifest['files']}


class ShippingConsoleTests(unittest.TestCase):
    def test_builtin_is_locked_and_missing_or_modified_inputs_fail_closed(self):
        import shutil
        import shipping_console as console

        payloads = console.payloads()
        manifest = json.loads(payloads['manifest.json'])
        self.assertEqual(manifest['kernels'], ['2.3.1.post1'])
        self.assertIn(b'Apache License', payloads['LICENSE'])
        self.assertIn(b'Cure53', payloads['THIRD_PARTY_NOTICES.md'])
        self.assertEqual(set(payloads) - {'manifest.json'}, set(manifest['files']))
        for path, record in manifest['files'].items():
            self.assertEqual(record['sha256'], digest(payloads[path]))
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp) / 'input'
            shutil.copytree(console.INPUT, root)
            for path in root.iterdir():
                original = path.read_bytes()
                path.unlink()
                with self.assertRaises((ValueError, OSError)):
                    console.payloads(root)
                path.write_bytes(original + b' ')
                with self.assertRaises(ValueError):
                    console.payloads(root)
                path.write_bytes(original)

    def test_shipping_set_excludes_removed_betas_and_has_stable_primary(self):
        primary = shipping_patch()[0]
        self.assertEqual(primary, (ROOT / 'patches/verified-version').read_text().strip())
        self.assertNotRegex(primary, r'b\d')
        versions = [version for version, _ in shipping_patches()]
        self.assertEqual(versions, [primary, '2.3.0.post1', '2.3.1'])
        self.assertEqual(len(set(versions)), len(versions))
        for removed in ('2.3.1b2', '2.3.1b3'):
            self.assertNotIn(removed, versions)
            self.assertNotIn(removed, SOURCE_COMMITS)

    def test_arm_stage_uses_its_own_minimum_and_candidate_manifests(self):
        from shipping_patch import checked_payload, target_manifest
        from fnos_platform import PROFILES
        from target_locks import target_payload

        source = (ROOT / 'manifest').read_bytes()
        self.assertEqual(target_manifest(source, 'x86'), source)
        arm = target_manifest(source, 'arm')
        self.assertRegex(arm, rb'(?m)^platform\s*=\s*arm$')
        self.assertRegex(arm, rb'(?m)^os_min_version\s*=\s*1\.2\.1102$')
        self.assertNotIn(b'1.2.1200', arm)
        with self.assertRaises(ValueError):
            target_manifest(source, 'all')
        with tempfile.TemporaryDirectory() as tmp:
            output = Path(tmp)
            subprocess.run([sys.executable, '-B', ROOT / 'scripts/shipping_patch.py', '--stage', output,
                            '--platform', 'arm'], check=True)
            for _, directory in shipping_patches():
                expected, staged = target_payload(PROFILES['arm'], *checked_payload(directory))
                self.assertEqual((output / directory.name / 'manifest.json').read_bytes(), expected)
                for name in ('app/bootstrap.lock', 'app/requirements.lock'):
                    self.assertEqual((output / directory.name / 'payload' / name).read_bytes(), staged[name])

    def test_target_locks_cover_every_pin_and_only_change_dependency_files(self):
        from fnos_platform import PROFILES
        from shipping_patch import checked_payload
        from target_locks import BUILD, SDISTS, pins
        from uv_wheels import WHEELS, UV_VERSION

        for profile in PROFILES.values():
            for version, directory, updated, staged in shipping_payloads(platform=profile.platform):
                raw, payload = checked_payload(directory)
                expected = json.loads(raw)
                expected.pop('equivalent_runtime_fingerprints', None)
                changed = {'app/bootstrap.lock', 'app/requirements.lock'}
                self.assertEqual({name for name in payload if staged[name] != payload[name]}, changed)
                requirements = pins(staged['app/requirements.lock'])
                self.assertEqual(len(requirements), 194 if version == '2.3.0.post1' else 185)
                self.assertEqual(requirements.keys(), pins(payload['app/requirements.lock']).keys())
                self.assertTrue(SDISTS <= requirements.keys())
                self.assertTrue(BUILD.items() <= pins(staged['app/bootstrap.lock']).items())
                for name in changed:
                    data = staged[name]
                    self.assertTrue(data.startswith(f'# fnOS {profile.arch} cp312 qwenpaw=={version}\n'.encode()))
                    if name.endswith('bootstrap.lock') or version != '2.3.0.post1':
                        self.assertEqual(pins(data)['uv==' + UV_VERSION], {w.sha256 for w in WHEELS[profile.arch]})
                    files(expected)[name]['sha256'] = digest(data)
                self.assertEqual(json.loads(updated), expected)

    def test_unknown_or_ambiguous_inputs_fail_closed(self):
        from fnos_platform import PROFILES
        from shipping_patch import checked_payload
        from target_locks import CATALOG, target_payload
        from uv_wheels import WHEELS, verify_wheel

        _, directory = shipping_patch()
        raw, payload = checked_payload(directory)
        lock = payload['app/bootstrap.lock']
        for invalid in (b'', lock * 2, lock.replace(WHEELS['x86_64'][0].sha256.encode(), b'0' * 64),
                        lock.replace(b'uv==', b'uv==1.')):
            with self.assertRaises(ValueError):
                target_payload(PROFILES['arm'], raw, {**payload, 'app/bootstrap.lock': invalid})
        catalog = json.loads(CATALOG.read_bytes())
        key = 'numpy==2.5.5'
        catalog[key] = [item for item in catalog[key] if 'x86_64' in item['url']]
        with self.assertRaisesRegex(ValueError, 'aarch64/cp312.*numpy==2.5.5'):
            target_payload(PROFILES['arm'], raw, payload, catalog)
        with self.assertRaisesRegex(ValueError, 'SHA256'):
            verify_wheel('aarch64', b'not a locked wheel')

    def test_official_console_has_no_automatic_update_or_cdn_assets(self):
        import re

        for version, _, _, payload in shipping_payloads():
            with self.subTest(version=version):
                assets = [data for path, data in payload.items()
                          if path.startswith('console/') and path.endswith(('.html', '.js', '.css'))]
                self.assertTrue(assets)
                for endpoint in (b'pypi.org/pypi/qwenpaw/json', b'kilo.ai/favicon/',
                                 b'gw.alicdn.com/', b'at.alicdn.com/'):
                    self.assertFalse(any(endpoint in data for data in assets), endpoint)
                # The online community's 40 sticker URLs are also its comment wire format.
                stickers = sorted(url for data in assets for url in re.findall(
                    rb'https://img\.alicdn\.com/imgextra/[\w/!.+-]+', data))
                self.assertEqual(len(stickers), 40)
                self.assertEqual(digest(b'\n'.join(stickers)),
                                 'cc3bbe993d4f05a9357608c53e74c68f6417b735db0cd2203a828c499638c491')

    def test_chat_vendor_does_not_eagerly_load_heavy_code_renderers(self):
        _, patch = shipping_patch()
        console = patch / 'payload/console'
        manifest = json.loads((console / '.vite/manifest.json').read_bytes())
        pending = [key for key, entry in manifest.items() if entry.get('name') == 'chat-vendor']
        self.assertEqual(len(pending), 1)
        visited = set()
        while pending:
            key = pending.pop()
            if key in visited:
                continue
            visited.add(key)
            chunk = manifest[key]
            pending.extend(chunk.get('imports', []))
            file = console / chunk['file']
            if file.suffix == '.js':
                self.assertLess(file.stat().st_size, 2.5 * 1024 * 1024, file.name)

    def test_staged_console_objects_reconstruct_every_shipping_payload(self):
        expected_versions = [version for version, _ in shipping_patches()]
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            output = root / 'stage'
            output.mkdir()
            subprocess.run([sys.executable, '-B', ROOT / 'scripts/shipping_patch.py', '--stage', output], check=True)
            objects = output / 'console-sha256'
            references = set()
            seen = []
            for version, source, raw, payload in shipping_payloads(ROOT):
                seen.append(version)
                with self.subTest(version=version):
                    target = output / source.name
                    self.assertEqual((target / 'manifest.json').read_bytes(), raw)
                    self.assertTrue((target / 'console-storage').is_file())
                    manifest = json.loads(raw)
                    paths = files(manifest)
                    self.assertEqual(set(payload), set(paths))
                    omitted = gzip_originals(manifest)
                    logical = root / 'logical' / version
                    (logical / 'payload').mkdir(parents=True)
                    (logical / 'manifest.json').write_bytes(raw)
                    for name, entry in paths.items():
                        sha = entry['sha256']
                        if name in omitted:
                            self.assertFalse((target / 'payload' / name).exists())
                            gz_sha = paths[name + '.gz']['sha256']
                            references.add(gz_sha)
                            data = gzip.decompress((objects / gz_sha).read_bytes())
                            self.assertEqual(digest(data), sha)
                        elif name.startswith('console/'):
                            self.assertFalse((target / 'payload' / name).exists())
                            references.add(sha)
                            data = (objects / sha).read_bytes()
                            self.assertEqual(digest(data), sha)
                        else:
                            data = (target / 'payload' / name).read_bytes()
                        self.assertEqual(data, payload[name])
                        out_file = logical / 'payload' / name
                        out_file.parent.mkdir(parents=True, exist_ok=True)
                        out_file.write_bytes(data)
                    result = subprocess.run(['node', ROOT / 'scripts/check-console-payload.mjs',
                                             '--patch-root', logical, '--json'], capture_output=True)
                    report = json.loads(result.stdout)
                    self.assertTrue(result.returncode == 0 and report['ok'], report['errors'])
            self.assertEqual(seen, expected_versions)
            self.assertEqual({p.name for p in objects.iterdir()}, references)


if __name__ == '__main__':
    unittest.main()
