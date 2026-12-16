"""Keep host fnOS callbacks out of subprocess fixtures. Tests supply their own overrides."""
import os


def fixture_env(source=None):
    source = os.environ if source is None else source
    return {key: value for key, value in source.items()
            if not key.startswith(("TRIM_", "wizard_"))}


def supervisor_env(home):
    return {
        "PATH": os.environ.get("PATH", os.defpath),
        "HOME": str(home),
        "TMPDIR": os.environ.get("TMPDIR", "/tmp"),
        "LC_ALL": "C.UTF-8",
    }
