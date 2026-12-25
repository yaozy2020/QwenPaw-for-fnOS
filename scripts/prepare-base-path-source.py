#!/usr/bin/env python3
import argparse
import hashlib
import io
import json
from pathlib import Path
import re
import subprocess
import tarfile
import tempfile

from shipping_patch import ROOT, SOURCE_COMMITS, shipping_patch, shipping_patches


DEPENDENCY_FILES = ("app/bootstrap.lock", "app/requirements.lock", "app/requirements.in", "app/constraints.txt")


def complete_post1(tree, patch):
    # These historical updates shipped separately from the original source patch.
    baseline = ROOT / "patches/qwenpaw-2.3.0.post1-base-path"
    manifest = json.loads((baseline / "manifest.json").read_bytes())
    if (manifest["base_version"] != "2.3.0.post1"
            or manifest["upstream_commit"] != SOURCE_COMMITS["2.3.0.post1"]
            or manifest["source_patch_sha256"] != hashlib.sha256(patch).hexdigest()):
        raise ValueError("post1 source does not match its shipping manifest")
    entries = {entry["path"]: entry for entry in manifest["files"]}
    for name in (*DEPENDENCY_FILES, "app/fnos_entry.py", "app/rate_limiter.py", "app/routers/auth.py"):
        entry = entries[name]
        target = tree / "src/qwenpaw" / name
        digest = hashlib.sha256(target.read_bytes()).hexdigest() if target.exists() else None
        if digest == entry["sha256"]:
            continue
        if digest not in (entry["original_sha256"], *entry.get("previous_sha256", [])):
            raise ValueError(f"unknown post1 input for {name}")
        content = (baseline / "payload" / name).read_bytes()
        if hashlib.sha256(content).hexdigest() != entry["sha256"]:
            raise ValueError(f"post1 payload digest mismatch for {name}")
        target.write_bytes(content)


def check_candidate_inputs(tree, patch, manifest):
    # GNU patch accepts insertions without any context even with --fuzz=0.
    # A line number alone is unsafe on a different upstream file.
    originals = {"src/qwenpaw/" + e["path"]: e["original_sha256"] for e in manifest["files"]}
    for section in re.split(rb"(?m)^--- ", patch)[1:]:
        name = section.splitlines()[0].split(b"\t", 1)[0].decode()
        if name == "/dev/null" or not re.search(rb"(?m)^@@ -\d+,0 ", section):
            continue
        relative = name.removeprefix("a/")
        expected = originals.get(relative)
        if not expected or hashlib.sha256((tree / relative).read_bytes()).hexdigest() != expected:
            raise ValueError(f"context-free insertion requires the original file at {relative}")


def prepare_source(archive, output, patch, *, version, candidate_manifest=None):
    output = output.absolute()
    if output.exists() or output.is_symlink():
        raise FileExistsError(output)
    output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=output.parent) as temp:
        tree = Path(temp).resolve() / "source"
        tree.mkdir()
        with tarfile.open(fileobj=io.BytesIO(archive)) as source:
            for member in source.getmembers():
                if not (tree / member.name).resolve().is_relative_to(tree):
                    raise ValueError("source archive path escapes output")
                if not member.isdir() and not member.isfile():
                    raise ValueError("source archive contains a non-regular member")
            source.extractall(tree)

        # Only discard dependency files added by our patch. Never overwrite upstream locks.
        locks = []
        if candidate_manifest is not None:
            check_candidate_inputs(tree, patch, candidate_manifest)
            for name in DEPENDENCY_FILES:
                path = tree / "src/qwenpaw" / name
                if path.exists():
                    raise ValueError(f"candidate already contains {name}, review dependency changes")
                locks.append(path)
        subprocess.run(
            ["patch", "--batch", "--forward", "--fuzz=0", "--no-backup-if-mismatch", "-p1"],
            input=patch, cwd=tree, check=True,
        )
        for path in locks:
            path.unlink(missing_ok=True)
        if version == "2.3.0.post1" and candidate_manifest is None:
            complete_post1(tree, patch)
        tree.rename(output)


def main():
    parser = argparse.ArgumentParser(description="Prepare version-matched QwenPaw base-path source.")
    parser.add_argument("--repository", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    target = parser.add_mutually_exclusive_group()
    target.add_argument("--version", choices=SOURCE_COMMITS, default="2.3.0")
    target.add_argument(
        "--candidate-commit", metavar="SHA",
        help="Trial the primary shipping patch on an exact upstream commit without carrying dependency locks.",
    )
    parser.add_argument('--from-version', help='Explicit bundled source for a trial port, e.g. a retained version.')
    args = parser.parse_args()
    if args.from_version and not args.candidate_commit:
        parser.error('--from-version requires --candidate-commit')
    output = args.output.absolute()
    manifest = None
    candidate = args.candidate_commit is not None
    if candidate:
        commit = args.candidate_commit
        if not re.fullmatch(r"[0-9a-f]{40}", commit) or subprocess.check_output(
            ["git", "cat-file", "-t", commit], cwd=args.repository
        ).strip() != b"commit":
            parser.error("--candidate-commit requires a full upstream commit SHA")
        if args.from_version:
            version = args.from_version
            baseline = dict(shipping_patches()).get(version)
            if baseline is None:
                parser.error('--from-version must name a bundled patch')
        else:
            version, baseline = shipping_patch()
        manifest = json.loads((baseline / "manifest.json").read_bytes())
    else:
        version = args.version
        commit = SOURCE_COMMITS[version]
    patch = (ROOT / f"patches/qwenpaw-{version}-base-path-source.patch").read_bytes()
    digest = hashlib.sha256(patch).hexdigest()
    if candidate and digest != manifest["source_patch_sha256"]:
        parser.error("source patch differs from the shipping manifest")
    archive = subprocess.check_output(["git", "archive", commit], cwd=args.repository)
    prepare_source(archive, output, patch, version=version, candidate_manifest=manifest)
    if candidate:
        print(f"candidate_only=true baseline={version} dependency_locks=excluded")
    print(f"source_commit={commit}")
    print(f"source_patch_sha256={digest}")
    print(f"source={output}")


if __name__ == "__main__":
    main()
