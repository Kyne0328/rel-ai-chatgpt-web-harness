#!/usr/bin/env python3
"""Build the private amd64 Type 2 prefix twice, never accepting a stock fallback.

Use an empty output directory. --inputs supplies the archives offline by their
locked names. Without it only the exact HTTPS origins in the lock are read.
The compiler/sysroot is Bootlin's amd64 musl SDK, not the host toolchain.
"""
import argparse
import hashlib
import json
from pathlib import Path
import platform
import re
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
VENDOR = ROOT / "vendor/appimage"
RECIPE = VENDOR / "build-runtime.sh"
PATCH = VENDOR / "relai-type2-runtime-20251108-mount-id.patch"
LOCK = ROOT / "crates/relai-desktop/packaging/linux/runtime-x86_64.json"
LICENSES = ("musl-1.2.6/COPYRIGHT", "fuse-3.15.0/LICENSE", "fuse-3.15.0/LGPL2.txt",
            "squashfuse-0.5.2/LICENSE", "mimalloc-2.2.4/LICENSE", "zstd-1.5.7/LICENSE", "zlib-1.3.2/LICENSE")


def check(path, expected):
    if path.is_symlink() or not path.is_file() or hashlib.sha256(path.read_bytes()).hexdigest() != expected:
        raise SystemExit(f"Type 2 build input or product mismatch: {path.name}")


def build(work, archives, lock, header):
    clean = {"PATH": "/usr/bin:/bin", "LC_ALL": "C", "TZ": "UTC"}
    for name, item in lock["inputs"].items():
        archive = archives / name
        check(archive, item["sha256"])
        subprocess.run(["tar", "--no-same-owner", "-xf", archive], cwd=work, env=clean, check=True)
    upstream = work / ("type2-runtime-" + lock["source"].split("/")[-1])
    check(upstream / "LICENSE", lock["licenseSha256"])
    directory = upstream / "src/runtime"
    (directory / "relai_release_identity.h").write_bytes(header)
    check(directory / "relai_release_identity.h", lock["headerSha256"])
    subprocess.run(["bash", RECIPE, PATCH], cwd=work, env=clean, check=True)
    check(directory / "runtime.c", lock["resultingSourceSha256"])
    prefix = work / "runtime-x86_64"
    check(prefix, lock["sha256"])
    if prefix.stat().st_size != lock["size"]:
        raise SystemExit("Incorrect Type 2 runtime length.")
    # The SDK already supplies musl; keep its exact upstream copyright
    # text locally instead of downloading an unused second libc source.
    musl = VENDOR / "musl-1.2.6-COPYRIGHT"
    check(musl, lock["bundledMuslNotice"]["copyrightSha256"])
    (work / "musl-1.2.6").mkdir()
    shutil.copyfile(musl, work / "musl-1.2.6/COPYRIGHT")
    notices = work / "type2-runtime-NOTICES"
    notices.write_bytes(b"".join(b"\n===== " + f.encode("ascii") + b" =====\n\n" +
                                 (work / f).read_bytes() + b"\n" for f in LICENSES))
    check(notices, lock["noticesSha256"])
    return prefix.read_bytes(), notices.read_bytes()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.add_argument("--inputs", type=Path)
    args = parser.parse_args()
    if platform.system() != "Linux" or platform.machine() != "x86_64":
        raise SystemExit("Use an amd64 Linux host.")
    check(LOCK, "6bae978c78a4c822d973f0fb01b7c15dd8ada2dbb5c56547cf9d258a471aed4d")
    lock = json.loads(LOCK.read_bytes())
    check(PATCH, lock["patchSha256"])
    check(RECIPE, lock["recipeSha256"])
    check(VENDOR / "type2-runtime-LICENSE", lock["licenseSha256"])
    version = json.loads((ROOT / "release-manifest.json").read_bytes())["applicationVersion"]
    if (not isinstance(version, str) or len(version) > 32 or not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", version)
            or lock["mountId"] != f"Rel.AI-MCP-{version}-linux-x64.AppImage"):
        raise SystemExit("Rebuild and independently pin the runtime for this release version.")
    header = f'#define RELAI_RELEASE_MOUNT_ID "{lock["mountId"]}"\n'.encode("ascii")

    args.output.mkdir(mode=0o700, exist_ok=False)
    with tempfile.TemporaryDirectory(dir=args.output) as temp:
        archives = Path(temp).resolve()
        for name, item in lock["inputs"].items():
            target = archives / name
            if args.inputs:
                source = args.inputs / name
                if source.is_symlink() or not source.is_file() or source.stat().st_size > 128 * 1024 * 1024:
                    raise SystemExit("Expected a regular locked offline archive.")
                shutil.copyfile(source, target)
            else:
                subprocess.run(["curl", "-q", "--proto", "=https", "--proto-redir", "=https", "-fsSL",
                                "--retry", "3", "--max-time", "240", "--max-filesize", "134217728",
                                "--output", target, item["url"]], check=True)
            check(target, item["sha256"])
        with tempfile.TemporaryDirectory(dir=archives) as first:
            runtime, notices = build(Path(first), archives, lock, header)
        with tempfile.TemporaryDirectory(dir=archives) as second:
            if (runtime, notices) != build(Path(second), archives, lock, header):
                raise SystemExit("The two clean Type 2 builds did not match.")
    for name, payload in (("runtime-x86_64", runtime), ("type2-runtime-NOTICES", notices)):
        with (args.output / name).open("xb") as output:
            output.write(payload)
    print(f'RELAI_TYPE2_RUNTIME=two-clean-builds sha256={lock["sha256"]} bytes={len(runtime)}')


if __name__ == "__main__":
    main()
