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
