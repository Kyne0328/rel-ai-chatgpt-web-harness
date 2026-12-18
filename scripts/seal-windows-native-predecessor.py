#!/usr/bin/env python3
"""Seal an already verified, disposable Windows predecessor, not a release."""

import hashlib
import json
import os
from pathlib import Path
import re
import stat
import sys
import tempfile
from zipfile import BadZipFile, ZIP_STORED, ZipFile


def digest(stream):
    sha = hashlib.sha256()
    for chunk in iter(lambda: stream.read(1 << 20), b""):
        sha.update(chunk)
    return sha.hexdigest()


def regular(path, limit):
    info = path.lstat()
    if (not stat.S_ISREG(info.st_mode)
            or getattr(info, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT
            or not 0 < info.st_size <= limit):
        raise ValueError("Unsafe fixture member")


def unique_pairs(pairs):
    result = dict(pairs)
    if len(result) != len(pairs):
        raise ValueError("Duplicate fixture receipt field")
    return result


def seal(work):
    receipt_name = "installed-fresh-proof.json"
    inventory_name = "native-migration-inventory.json"
    regular(work / receipt_name, 4096)
    proof_bytes = (work / receipt_name).read_bytes()
    proof = json.loads(proof_bytes, object_pairs_hook=unique_pairs)
    source, run, attempt = (os.environ[key] for key in ("GITHUB_SHA", "GITHUB_RUN_ID", "GITHUB_RUN_ATTEMPT"))
    fixed = {
        "schema": "relai-windows-fresh-proof-v2",
        "sourceSha": source,
        "runId": run,
        "runAttempt": attempt,
        "version": "1.3.65535",
        "installIdentity": "com.relai.mcp",
        "fixtureScope": "disposable-native-predecessor-not-a-release",
        "registration": "hkcu-known-folder-shortcuts-quoted-native-uninstaller-no-quiet",
        "invocation": "/S",
        "profileFixture": "preserved",
        "nativeUninstall": "verified",
    }
    pins = ("installerSha256", "desktopSha256", "mcpSha256", "uninstallerSha256", "inventorySha256")
    if (not re.fullmatch(r"[0-9a-f]{40}", source) or not re.fullmatch(r"[1-9][0-9]*", run)
            or not re.fullmatch(r"[1-9][0-9]*", attempt) or not isinstance(proof, dict)
            or proof.keys() != set(fixed) | set(pins) or any(proof[key] != value for key, value in fixed.items())
            or any(not isinstance(proof[key], str) or not re.fullmatch(r"[0-9a-f]{64}", proof[key]) for key in pins)):
        raise ValueError("Unexpected fixture receipt shape")

    # This is the installed ReleaseInput basename, not the dev-ID candidate.
    installer = f"Rel.AI-MCP-Setup-{proof['version']}.exe"
    members = {
        installer: (proof["installerSha256"], 1 << 30),
        inventory_name: (proof["inventorySha256"], 8 << 20),
        receipt_name: (hashlib.sha256(proof_bytes).hexdigest(), 4096),
    }
    for name, (expected_sha, limit) in members.items():
        regular(work / name, limit)
        with (work / name).open("rb") as stream:
            if digest(stream) != expected_sha:
                raise ValueError("Fixture member changed")

    target = work / f"relai-windows-native-predecessor-fixture-{run}-{attempt}.zip"
    if os.path.lexists(target):
        raise ValueError("Fixture already sealed")
    # Never put a partially written ZIP at the only path upload-artifact uses.
    with tempfile.TemporaryDirectory(dir=work) as scratch:
        partial = Path(scratch) / "fixture.zip"
        with ZipFile(partial, "x", compression=ZIP_STORED) as bundle:
            for name in members:
                bundle.write(work / name, name)
        with ZipFile(partial, "r") as checked:
            if checked.namelist() != list(members):
                raise ValueError("Fixture archive inventory is incomplete")
            for name, (expected_sha, limit) in members.items():
                if not 0 < checked.getinfo(name).file_size <= limit:
                    raise ValueError("Fixture archive member size changed")
                with checked.open(name) as contents:
                    if digest(contents) != expected_sha:
                        raise ValueError("Fixture archive member changed")
        with partial.open("rb") as stream:
            bundle_sha = digest(stream)
        partial.rename(target)
    print(f"RELAI_WINDOWS_PREDECESSOR_BUNDLE=sha256={bundle_sha} members=3")


if __name__ == "__main__":
    try:
        if len(sys.argv) != 2:
            raise ValueError("Expected fixture working directory")
        seal(Path(sys.argv[1]))
    except (OSError, ValueError, KeyError, BadZipFile):
        sys.exit("Windows predecessor fixture could not be sealed; no partial artifact may be uploaded.")
