#!/usr/bin/env python3
"""Exercise candidate source preparation and wheel pairing without network access."""
import hashlib
import io
from pathlib import Path
import runpy
import subprocess
import tarfile
import tempfile
import unittest
import zipfile

PREPARE = runpy.run_path(str(Path(__file__).with_name('prepare-base-path-source.py')))
BUILD = runpy.run_path(str(Path(__file__).with_name('build-base-path-patch.py')))
APP = 'src/qwenpaw/app/'
PATCH = b'''--- a/src/qwenpaw/app/example.py
+++ b/src/qwenpaw/app/example.py
@@ -1,3 +1,3 @@
 enabled = True
-mode = 'upstream'
+mode = 'local'
 ready = True
--- /dev/null
+++ b/src/qwenpaw/app/requirements.lock
@@ -0,0 +1 @@
+qwenpaw==2.3.1.post1
'''


def archive(contents, *, lock=False):
    files = {APP + 'example.py': contents}
    if lock:
        files[APP + 'requirements.lock'] = b'upstream lock\n'
    data = io.BytesIO()
    with tarfile.open(fileobj=data, mode='w') as tar:
        for name, body in files.items():
            entry = tarfile.TarInfo(name)
            entry.size = len(body)
            tar.addfile(entry, io.BytesIO(body))
    return data.getvalue()


class SourceTests(unittest.TestCase):
    before = b"new_feature = True\nenabled = True\nmode = 'upstream'\nready = True\n"

    def setUp(self):
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory()))

    def prepare(self, data, tree, patch, *, candidate=True):
        manifest = {'files': [{'path': 'app/example.py', 'original_sha256': hashlib.sha256(self.before).hexdigest()}]}
        PREPARE['prepare_source'](data, tree, patch, version='2.3.1.post1',
                                  candidate_manifest=manifest if candidate else None)

    def test_insertions_without_context_require_an_unchanged_input(self):
        patch = b'--- a/src/qwenpaw/app/example.py\n+++ b/src/qwenpaw/app/example.py\n@@ -1,0 +2 @@\n+added = True\n'
        tree = self.root / 'candidate'
        with self.assertRaisesRegex(ValueError, 'context-free'):
            self.prepare(archive(b'new_line = True\n' + self.before), tree, patch)
        self.assertFalse(tree.exists())
        self.prepare(archive(self.before), tree, patch)
        self.assertEqual((tree / APP / 'example.py').read_bytes(),
                         self.before.replace(b'enabled', b'added = True\nenabled'))

    def test_candidate_keeps_upstream_changes_without_reusing_release_lock(self):
        for candidate in (True, False):
            tree = self.root / str(candidate)
            self.prepare(archive(self.before), tree, PATCH, candidate=candidate)
            self.assertEqual((tree / APP / 'example.py').read_bytes(), self.before.replace(b'upstream', b'local'))
            lock = tree / APP / 'requirements.lock'
            if candidate:
                self.assertFalse(lock.exists())
            else:
                self.assertEqual(lock.read_bytes(), b'qwenpaw==2.3.1.post1\n')

    def test_conflicts_do_not_publish_partial_output_or_replace_an_existing_tree(self):
        tree = self.root / 'candidate'
        prepare = self.prepare
        with self.assertRaises(subprocess.CalledProcessError):
            prepare(archive(self.before.replace(b'ready', b'changed')), tree, PATCH, candidate=True)
        with self.assertRaisesRegex(ValueError, 'already contains'):
            prepare(archive(self.before, lock=True), tree, PATCH, candidate=True)
        self.assertEqual(list(self.root.iterdir()), [])
        tree.mkdir()
        sentinel = tree / 'preserve'
        sentinel.write_bytes(b'original')
        with self.assertRaises(FileExistsError):
            prepare(archive(self.before), tree, PATCH, candidate=True)
        self.assertEqual(sentinel.read_bytes(), b'original')

    def test_post1_only_completes_known_inputs_from_the_matching_payload(self):
        base = PREPARE['ROOT'] / 'patches/qwenpaw-2.3.0.post1-base-path'
        patch = base.with_name(base.name + '-source.patch').read_bytes()
        source = self.root / 'src/qwenpaw'
        (source / 'app/routers').mkdir(parents=True)
        for name in ('app/rate_limiter.py', 'app/routers/auth.py'):
            (source / name).write_bytes((base / 'payload' / name).read_bytes())
        complete = PREPARE['complete_post1']
        with self.assertRaisesRegex(ValueError, 'shipping manifest'):
            complete(self.root, patch + b'changed')
        entry = source / 'app/fnos_entry.py'
        entry.write_bytes(b'unknown')
        with self.assertRaisesRegex(ValueError, 'unknown post1 input'):
            complete(self.root, patch)
        self.assertEqual(entry.read_bytes(), b'unknown')
        entry.unlink()
        complete(self.root, patch)
        for name in (*PREPARE['DEPENDENCY_FILES'], 'app/fnos_entry.py'):
            self.assertEqual((source / name).read_bytes(), (base / 'payload' / name).read_bytes())

    def test_release_requires_matching_source_and_wheel_versions(self):
        version = '2.3.1.post1'
        path = 'qwenpaw/__version__.py'
        source = self.root / 'src' / path
        source.parent.mkdir(parents=True)
        with zipfile.ZipFile(io.BytesIO(), 'w') as wheel:
            wheel.writestr('qwenpaw-2.3.1.post1.dist-info/METADATA', f'Name: qwenpaw\nVersion: {version}\n')
            wheel.writestr(path, b'__version__ = "2.3.1.post1"\n')
            source.write_bytes(wheel.read(path))
            BUILD['check_release'](wheel, self.root, version)
            with self.assertRaisesRegex(ValueError, 'wheel'):
                BUILD['check_release'](wheel, self.root, '2.3.1')
            source.write_bytes(b'__version__ = "2.3.1"\n')
            with self.assertRaisesRegex(ValueError, 'source version'):
                BUILD['check_release'](wheel, self.root, version)


if __name__ == '__main__':
    unittest.main()
