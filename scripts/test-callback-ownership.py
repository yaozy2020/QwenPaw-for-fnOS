#!/usr/bin/env python3
"""Exercise lifecycle dispatch with fnOS root-owned cmd files and package UID.

Run as root only in a disposable container or CI VM with a workspace TMPDIR. The
supervisor is a harmless dispatch stub; no real lifecycle operation runs.
"""
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parent.parent
PACKAGE_UID = 60001
PACKAGE_GID = 60001
FOREIGN_UID = 60002


class CallbackOwnershipTests(unittest.TestCase):
    def check_dispatch(self, action, helper_uid, caller_uid, expected_status, *, legacy=False):
        with tempfile.TemporaryDirectory(prefix="callback-owner-") as temporary:
            base = Path(temporary)
            base.chmod(0o755)
            callback = base / ("upgrade_init" if action == "upgrade-init" else f"{action}_callback")
            shutil.copyfile(ROOT / "cmd" / callback.name, callback)
            callback.chmod(0o755)
            os.chown(callback, 0, 0)
            helper = (base / "target/bin" if legacy else base) / "qwenpaw-supervisor"
            helper.parent.mkdir(parents=True, exist_ok=True)
            if helper_uid is not None:
                helper.write_text("#!/bin/sh\nprintf 'dispatch=%s:%s\\n' \"$1\" \"$2\"\n")
                helper.chmod(0o755)
                os.chown(helper, helper_uid, 0)
            # The package UID can access the fixture but not the runner's home.
            # Use an absolute path through the child's cwd, including for Bash exec.
            app = Path("/proc/self/cwd")
            result = subprocess.run(
                [str(app / callback.name)], cwd=base,
                env={"PATH": "/usr/bin:/bin", "TRIM_PKGVAR": str(app / "var"),
                     "TRIM_APPDEST": str(app / "target")},
                user=caller_uid, group=PACKAGE_GID if caller_uid else 0,
                extra_groups=[], capture_output=True, text=True, check=False,
            )
            self.assertEqual(result.returncode, expected_status,
                             f"{action}, helper UID={helper_uid}, caller UID={caller_uid}: "
                             f"stdout={result.stdout!r}, stderr={result.stderr!r}")
            if expected_status == 0:
                self.assertEqual(result.stdout, f"dispatch=platform:{action}\n")
            else:
                self.assertNotIn("dispatch=", result.stdout)

    def test_upgrade_init_checks_staged_and_legacy_owners(self):
        for legacy in (False, True):
            for owner, caller, expected in (
                (0, PACKAGE_UID, 0), (PACKAGE_UID, PACKAGE_UID, 0),
                (FOREIGN_UID, PACKAGE_UID, 127), (PACKAGE_UID, 0, 127),
                (0, 0, 0), (None, PACKAGE_UID, 127),
            ):
                with self.subTest(legacy=legacy, owner=owner, caller=caller):
                    self.check_dispatch("upgrade-init", owner, caller, expected, legacy=legacy)

    def test_package_user_accepts_root_owned_packaged_supervisor(self):
        for action in ("upgrade", "uninstall"):
            with self.subTest(action=action):
                self.check_dispatch(action, 0, PACKAGE_UID, 0)

    def test_package_user_keeps_same_owner_dispatch(self):
        for action in ("upgrade", "uninstall"):
            with self.subTest(action=action):
                self.check_dispatch(action, PACKAGE_UID, PACKAGE_UID, 0)

    def test_package_user_rejects_foreign_owner(self):
        for action in ("upgrade", "uninstall"):
            with self.subTest(action=action):
                self.check_dispatch(action, FOREIGN_UID, PACKAGE_UID, 127)

    def test_root_callback_rejects_package_owned_supervisor(self):
        for action in ("upgrade", "uninstall"):
            with self.subTest(action=action):
                self.check_dispatch(action, PACKAGE_UID, 0, 127)

    def test_missing_supervisor_fails_closed(self):
        for action in ("upgrade", "uninstall"):
            with self.subTest(action=action):
                self.check_dispatch(action, None, PACKAGE_UID, 127)


if __name__ == "__main__":
    if os.geteuid() != 0:
        raise SystemExit("Run only in a disposable root container with isolated workspace TMPDIR")
    temporary_root = Path(os.environ.get("TMPDIR", "")).resolve()
    if not temporary_root.is_relative_to(ROOT / "build"):
        raise SystemExit("TMPDIR must be inside the workspace build directory")
    unittest.main(verbosity=2)
