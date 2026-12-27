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
LAZY = runpy.run_path(str(Path(__file__).with_name('test-lazy-sdk.py')))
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


class LazySdkGateTests(unittest.TestCase):
    def setUp(self):
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.lazy = LAZY
        self.defaults = {
            'providers/anthropic_provider.py': b'def client():\n    import anthropic\n    return anthropic\n',
            'providers/gemini_provider.py': b'async def client():\n    from google import genai\n    return genai\n',
            'providers/adapters/anthropic.py': b'def client():\n    import anthropic\n    return anthropic\n',
            'providers/model_error_policy.py': b'import httpx\n\nVALUE = 1\n',
            'browser/control_link/playwright/adapter.py': (
                b'from typing import TYPE_CHECKING\n'
                b'if TYPE_CHECKING:\n    from playwright.async_api import Page\n'
                b'async def start():\n    from playwright.async_api import async_playwright\n'
                b'    return async_playwright\n'
            ),
        }

    def write_payload(self, files=None, version='2.3.1.post1', omit=(), equal_original=(), extra_files=None):
        files = dict(self.defaults if files is None else files)
        for relative in omit:
            files.pop(relative, None)
        if extra_files:
            files.update(extra_files)
        entries = []
        for relative, data in files.items():
            target = self.root / 'payload' / relative
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_bytes(data)
            digest = hashlib.sha256(data).hexdigest()
            original = digest if relative in equal_original else hashlib.sha256(b'upstream:' + data).hexdigest()
            entries.append({'path': relative, 'sha256': digest, 'original_sha256': original})
        import json

        (self.root / 'manifest.json').write_text(
            json.dumps({'base_version': version, 'files': entries}), encoding='utf-8',
        )
        return self.root

    def test_embedded_error_utils_source_matches_pinned_upstream_digest(self):
        digest = hashlib.sha256(self.lazy['ERROR_UTILS_SOURCE'].encode('utf-8')).hexdigest()
        self.assertEqual(digest, self.lazy['ERROR_UTILS_SHA256'])

    def test_valid_post1_payload_passes_structural_gate(self):
        patch_root = self.write_payload()
        checked = self.lazy['check_post1_payload'](patch_root)
        self.assertEqual(set(checked), set(self.lazy['LAZY_SDK_FILES']))
        for relative, data in checked.items():
            self.assertEqual(data, self.defaults[relative])

    def test_missing_lazy_entry_tampered_hash_and_unmodified_original_are_rejected(self):
        for omit in self.lazy['LAZY_SDK_FILES']:
            with self.subTest(omit=omit):
                patch_root = self.write_payload(omit=(omit,))
                with self.assertRaisesRegex(ValueError, 'missing deferred SDK file'):
                    self.lazy['check_post1_payload'](patch_root)
        patch_root = self.write_payload()
        target = patch_root / 'payload' / self.lazy['LAZY_SDK_FILES'][0]
        target.write_bytes(target.read_bytes() + b'\n# tampered\n')
        with self.assertRaisesRegex(ValueError, 'SHA256 mismatch'):
            self.lazy['check_post1_payload'](patch_root)
        patch_root = self.write_payload(equal_original=(self.lazy['LAZY_SDK_FILES'][1],))
        with self.assertRaisesRegex(ValueError, 'original_sha256'):
            self.lazy['check_post1_payload'](patch_root)

    def test_ast_gate_detects_mutations_even_when_manifest_hash_updated(self):
        mutations = [
            ('providers/anthropic_provider.py', b'import anthropic\n', 'anthropic'),
            ('providers/model_error_policy.py', b'try:\n    import anthropic\nexcept Exception:\n    pass\n', 'anthropic'),
            ('providers/gemini_provider.py', b'from google import genai\n', 'google.genai'),
            ('providers/gemini_provider.py', b'import google.genai.types\n', 'google.genai'),
            ('browser/control_link/playwright/adapter.py',
             b'from playwright.async_api import async_playwright\n', 'playwright.async_api'),
            ('browser/control_link/playwright/adapter.py',
             b'from typing import TYPE_CHECKING\nif TYPE_CHECKING:\n    pass\nelse:\n    import playwright.async_api\n',
             'playwright.async_api'),
        ]
        for relative, source, expected in mutations:
            with self.subTest(relative=relative, source=source):
                files = dict(self.defaults, **{relative: source})
                patch_root = self.write_payload(files)
                with self.assertRaisesRegex(ValueError, 'top-level eager SDK imports'):
                    self.lazy['check_post1_payload'](patch_root)

    def test_ast_detector_allows_function_and_type_checking_imports(self):
        source = b'''from typing import TYPE_CHECKING
if TYPE_CHECKING:
    import anthropic
    from google import genai
    from playwright.async_api import Page

async def run():
    import anthropic
    from google.genai import types
'''
        self.assertEqual(self.lazy['forbidden_top_level_sdk_imports'](source), [])

    def test_retained_payload_runs_hash_checks_and_conditionally_skips_post1_assertions(self):
        lazy_file = self.lazy['LAZY_SDK_FILES'][0]
        patch_root = self.write_payload(
            {'app/_app.py': b'print("legacy")\n', lazy_file: self.defaults[lazy_file]}, version='2.3.1',
        )
        with self.assertRaisesRegex(ValueError, 'non-post1 payload'):
            self.lazy['check_post1_payload'](patch_root)
        self.assertEqual(self.lazy['run_gate'](patch_root, self.root / 'unused-work'), 0)
        app_file = patch_root / 'payload/app/_app.py'
        app_file.write_bytes(b'changed without manifest update\n')
        with self.assertRaisesRegex(ValueError, 'SHA256 mismatch'):
            self.lazy['run_gate'](patch_root, self.root / 'unused-work')

    def test_manifest_rejects_duplicate_or_traversal_paths(self):
        patch_root = self.write_payload()
        import json

        manifest_path = patch_root / 'manifest.json'
        manifest = json.loads(manifest_path.read_text(encoding='utf-8'))
        manifest['files'].append(dict(manifest['files'][0]))
        manifest_path.write_text(json.dumps(manifest), encoding='utf-8')
        with self.assertRaisesRegex(ValueError, 'duplicate manifest path'):
            self.lazy['load_payload_manifest'](patch_root)


if __name__ == '__main__':
    unittest.main()
