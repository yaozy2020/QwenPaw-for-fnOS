#!/usr/bin/env python3
"""Regression tests for official fnpack discovery and dual-build identity."""

import hashlib
import io
import json
import tempfile
import unittest
from contextlib import redirect_stdout
from importlib.util import module_from_spec, spec_from_file_location
from pathlib import Path
from unittest.mock import patch

spec = spec_from_file_location("fnpack", Path(__file__).resolve().parents[1] / "tools/resolve-fnpack.py")
fnpack = module_from_spec(spec)
spec.loader.exec_module(fnpack)


def linux_url(version):
    return f"https://static2.fnnas.com/fnpack/fnpack-{version}-linux-amd64"


class FnpackTests(unittest.TestCase):
    def test_latest_official_stable_linux_amd64(self):
        links = [linux_url("1.9.9"), linux_url("1.10.0"), linux_url("2.0.0-rc.1"),
                 linux_url("3.0.0").replace("amd64", "arm64"),
                 linux_url("9.0.0").replace("static2.fnnas.com", "example.com")]
        html = "".join(f'<a href="{link}">Download</a>' for link in links)
        self.assertEqual(fnpack.latest_release(html), ("1.10.0", linux_url("1.10.0")))

    def test_unknown_release_is_rejected_before_write_or_execute(self):
        with tempfile.TemporaryDirectory() as tmp, patch.object(fnpack, "build_opener") as opener:
            directory = Path(tmp)
            url = linux_url("1.4.0")
            opener.return_value.open.side_effect = [io.BytesIO(f'<a href="{url}"></a>'.encode()), io.BytesIO(b"fixture")]
            with patch.object(fnpack.subprocess, "check_output") as execute:
                with self.assertRaisesRegex(ValueError, "未记录"):
                    fnpack.resolve(directory)
            execute.assert_not_called()
            self.assertFalse((directory / "fnpack").exists())
            self.assertFalse((directory / "fnpack.json").exists())

    def test_known_release_records_verified_identity(self):
        with tempfile.TemporaryDirectory() as tmp, patch.object(fnpack, "build_opener") as opener:
            directory = Path(tmp)
            url = linux_url("1.4.0")
            binary = b"fixture"
            digest = hashlib.sha256(binary).hexdigest()
            opener.return_value.open.side_effect = [io.BytesIO(f'<a href="{url}"></a>'.encode()), io.BytesIO(binary)]
            with patch.dict(fnpack.KNOWN_DIGESTS, {"1.4.0": digest}, clear=True):
                with redirect_stdout(io.StringIO()), patch.object(fnpack.subprocess, "check_output", return_value="Version 1.4.0\n"):
                    fnpack.resolve(directory)
            self.assertEqual((directory / "fnpack").read_bytes(), binary)
            self.assertEqual(json.loads((directory / "fnpack.json").read_text()), {
                "version": "1.4.0", "url": url, "sha256": digest,
            })

    def test_missing_link(self):
        with self.assertRaisesRegex(ValueError, "缺少"):
            fnpack.latest_release("<html>Temporarily unavailable</html>")

    def test_tool_drift_between_builds(self):
        with tempfile.TemporaryDirectory() as tmp:
            directory = Path(tmp)
            expected = directory / "previous.json"
            for version, digest in [("1.3.3", "any"), ("1.4.0", "changed")]:
                with self.subTest(version=version), patch.object(fnpack, "build_opener") as opener:
                    expected.write_text(json.dumps({"version": version, "url": linux_url(version), "sha256": digest}))
                    opener.return_value.open.side_effect = [
                        io.BytesIO(f'<a href="{linux_url("1.4.0")}"></a>'.encode()),
                        io.BytesIO(b"different bytes"),
                    ]
                    with patch.dict(fnpack.KNOWN_DIGESTS, {"1.4.0": hashlib.sha256(b"different bytes").hexdigest()}, clear=True):
                        with self.assertRaisesRegex(ValueError, "重新构建"):
                            fnpack.resolve(directory, expected)
                    self.assertFalse((directory / "fnpack").exists())

    def test_known_version_digest(self):
        for version in ("1.3.3", "1.3.4"):
            with self.subTest(version=version), tempfile.TemporaryDirectory() as tmp:
                with patch.object(fnpack, "build_opener") as opener, patch.object(fnpack.subprocess, "check_output") as execute:
                    opener.return_value.open.side_effect = [
                        io.BytesIO(f'<a href="{linux_url(version)}"></a>'.encode()), io.BytesIO(b"changed")]
                    with self.assertRaisesRegex(ValueError, "与该版本已记录的 SHA256 不一致"):
                        fnpack.resolve(Path(tmp))
                    execute.assert_not_called()
                self.assertFalse((Path(tmp) / "fnpack").exists())
                self.assertFalse((Path(tmp) / "fnpack.json").exists())


if __name__ == "__main__":
    unittest.main()
