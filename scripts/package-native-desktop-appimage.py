#!/usr/bin/env python3
"""Build a private Electron-free amd64 AppImage; never install or publish it.

Use the Rust desktop built with custom-protocol,linux-appimage. Linux host
WebKitGTK and other libraries remain runtime prerequisites; this does not
bundle a second operating-system runtime. The build tool runs offline.
"""
import argparse
import base64
import hashlib
import json
import os
from pathlib import Path
import runpy
import shutil
import stat
import struct
import sys
import tempfile
import zlib

ROOT = Path(__file__).resolve().parents[1]
RUNTIME_LOCK = ROOT / "crates/relai-desktop/packaging/linux/runtime-x86_64.json"
RUNTIME_LOCK_SHA = "6bae978c78a4c822d973f0fb01b7c15dd8ada2dbb5c56547cf9d258a471aed4d"
RUNTIME_SHA = "a8ebc23c54e023948ede0f03aaff5aad61a8bde9be4f8f9e454d787b32cb9b0b"
RUNTIME_BYTES = 522720
RUNTIME_LICENSE_SHA = "aa154fc9070614bbe7921f89db11efd1dba7a1f3a41685958110e2230f9c0ca1"
BLOCKMAP_CHUNK = 32 * 1024
MAX_BLOCKMAP = 4 * 1024 * 1024
MAX_BLOCKMAP_JSON = 16 * 1024 * 1024
APP_RUN = """#!/bin/sh
set -eu
case "$0" in
  /*) ;;
  *) exit 64 ;;
esac
exec "${0%/*}/usr/bin/rel-ai-mcp" "$@"
"""


def regular(path):
    return not path.is_symlink() and path.is_file()


def runtime_header(path):
    if not regular(path) or path.stat().st_size != RUNTIME_BYTES:
        raise SystemExit("Use scripts/build-native-appimage-runtime.py for the pinned amd64 prefix.")
    runtime = path.read_bytes()
    if (hashlib.sha256(runtime).hexdigest() != RUNTIME_SHA
            or not runtime.startswith(b"\x7fELF\x02\x01")
            or runtime[8:11] != b"AI\x02"
            or struct.unpack_from("<H", runtime, 18)[0] != 62):
        raise SystemExit("The pinned AppImage Type 2 runtime does not match its receipt.")
    return runtime


def image_files(root):
    files = {}
    for path in root.rglob("*"):
        if path.is_symlink() or not (path.is_dir() or path.is_file()):
            raise SystemExit(f"Unexpected AppImage filesystem member: {path.name}")
        if path.is_file():
            files[path.relative_to(root).as_posix()] = path
    return files


def append_blockmap(image):
    """Append the stock reader's embedded v2 map to the private image."""
    # The v2 reader uses each block's declared size and checksum. Use fixed
    # chunks without adding an Electron build dependency or copying its chunker.
    remaining = image.tell()
    if not 20 < remaining <= BLOCKMAP_CHUNK * (MAX_BLOCKMAP_JSON // 24):
        raise SystemExit("AppImage body exceeds the embedded block map bounds.")
    image.seek(0)
    sizes, checksums = [], []
    while remaining:
        chunk = image.read(min(remaining, BLOCKMAP_CHUNK))
        if not chunk:
            raise SystemExit("AppImage body changed while building the embedded block map.")
        remaining -= len(chunk)
        sizes.append(len(chunk))
        checksums.append(base64.b64encode(hashlib.blake2b(chunk, digest_size=18).digest()).decode("ascii"))
    entry = {"name": "file", "offset": 0, "checksums": checksums, "sizes": sizes}
    document = json.dumps({"version": "2", "files": [entry]}, separators=(",", ":")).encode("ascii")
    if len(document) > MAX_BLOCKMAP_JSON:
        raise SystemExit("AppImage embedded block map exceeds the decoded size limit.")
    compressor = zlib.compressobj(level=9, wbits=-zlib.MAX_WBITS)
    encoded = compressor.compress(document) + compressor.flush()
    if not 0 < len(encoded) <= MAX_BLOCKMAP:
        raise SystemExit("AppImage embedded block map exceeds the compressed size limit.")
    image.write(encoded + struct.pack(">I", len(encoded)))


def write_image(stage, candidate, runtime, work, run, sha256, *, epoch):
    squashfs = work / "payload.squashfs"
    run("env", "-u", "SOURCE_DATE_EPOCH", "mksquashfs", stage, squashfs, "-noappend", "-all-root", "-no-xattrs",
        "-mkfs-time", epoch, "-all-time", epoch, "-comp", "zstd", "-processors", "2", "-no-progress")
    with candidate.open("x+b") as out, squashfs.open("rb") as contents:
        out.write(runtime)
        shutil.copyfileobj(contents, out)
        append_blockmap(out)
    candidate.chmod(0o755)
    # Inspect data, not executable callbacks. Extract by the pinned runtime's
    # exact byte length rather than discovering the image offset via execution.
    extracted = work / "verified"
    run("unsquashfs", "-offset", str(len(runtime)), "-no-progress", "-processors", "2",
        "-d", extracted, candidate)
    source, actual = image_files(stage), image_files(extracted)
    if source.keys() != actual.keys():
        raise SystemExit("AppImage does not contain the complete native AppDir.")
    for name, file in source.items():
        packaged = actual[name]
        if sha256(file) != sha256(packaged) or stat.S_IMODE(file.stat().st_mode) != stat.S_IMODE(packaged.stat().st_mode):
            raise SystemExit(f"The AppImage changed staged contents or permissions: {name}")


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("desktop", type=Path)
    cli.add_argument("mcp", type=Path)
    cli.add_argument("runtime", type=Path)
    cli.add_argument("output", type=Path)
    args = cli.parse_args()
    if sys.platform != "linux":
        raise SystemExit("Build the amd64 AppImage on a compatible Linux build host.")
    deb = runpy.run_path(str(ROOT / "scripts/package-native-desktop-linux.py"))
    run, sha256, require = (deb[key] for key in ("run", "sha256", "require"))
    contract = deb["release_contract"]()
    config = json.loads((ROOT / "crates/relai-desktop/tauri.conf.json").read_text())
    version = deb["release_version"](config)
    require(args.output.parent.is_dir() and not os.path.lexists(args.output)
            and args.output.name == f"Rel.AI-MCP-{version}-linux-x64.AppImage",
            "Use an unused output with the published amd64 AppImage filename.")
    require(all(regular(item) for item in (args.desktop, args.mcp))
            and not args.desktop.samefile(args.mcp), "Use the separate desktop and stdio binaries.")
    runtime = runtime_header(args.runtime)
    runtime_license = ROOT / "vendor/appimage/type2-runtime-LICENSE"
    require(regular(runtime_license) and sha256(runtime_license) == RUNTIME_LICENSE_SHA,
            "The pinned AppImage runtime license is missing or changed.")
    require(regular(RUNTIME_LOCK) and sha256(RUNTIME_LOCK) == RUNTIME_LOCK_SHA,
            "The Rel.AI runtime source and build pins changed.")
    receipt = json.loads(RUNTIME_LOCK.read_bytes())
    require(receipt["mountId"] == args.output.name and receipt["size"] == len(runtime)
            and receipt["sha256"] == RUNTIME_SHA and receipt["licenseSha256"] == RUNTIME_LICENSE_SHA,
            "The Rel.AI runtime is not pinned for this release.")
    notices = args.runtime.with_name("type2-runtime-NOTICES")
    require(regular(notices) and sha256(notices) == receipt["noticesSha256"],
            "Build the pinned runtime with its dependency notices.")
    epoch = os.environ.get("SOURCE_DATE_EPOCH") or run("git", "-C", ROOT, "log", "-1", "--format=%ct").strip()
    require(epoch.isascii() and epoch.isdecimal() and 0 <= int(epoch) < 2**32, "Invalid image build timestamp.")
    desktop_sha, mcp_sha = sha256(args.desktop), sha256(args.mcp)
    desktop_glibc, desktop_deps = deb["dependencies"](args.desktop, desktop=True)
    mcp_glibc, mcp_deps = deb["dependencies"](args.mcp, desktop=False)
    with tempfile.TemporaryDirectory(prefix=".relai-appimage-", dir=args.output.parent) as tmp:
        work = Path(tmp)
        stage = work / "appdir"
        stage.mkdir()
        desktop_entry = deb["write_release_desktop"](work, {**contract, "desktop_exec": Path(contract["binary"]).name})
        desktop = stage / contract["binary"]
        mcp = stage / contract["mcp_binary"]
        resources = stage / contract["resource_root"]
        for source, target, mode in (
            (args.desktop, desktop, 0o755),
            (args.mcp, mcp, 0o755),
            (desktop_entry, stage / "com.relai.mcp.desktop", 0o644),
            (ROOT / "public/assets/relai-logo-192.png", stage / "com.relai.mcp.png", 0o644),
        ):
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(source, target)
            target.chmod(mode)
        require(sha256(desktop) == desktop_sha and sha256(mcp) == mcp_sha,
                "A native input changed during AppDir staging.")
        run("desktop-file-validate", stage / "com.relai.mcp.desktop")
        runner = stage / "AppRun"
        runner.write_text(APP_RUN)
        runner.chmod(0o755)
        resource_sources = deb["stage_service_resources"](resources, contract["resource_root"], package_role="appimage")
        resource_glibc, resource_deps = deb["resource_elf_requirements"](resource_sources, contract["resource_root"])
        doc = stage / "usr/share/doc/rel-ai-mcp-launcher"
        doc.mkdir(parents=True)
        for name in ("LICENSE", "NOTICE", "THIRD_PARTY_NOTICES.md"):
            shutil.copyfile(ROOT / name, doc / name)
        shutil.copyfile(runtime_license, doc / "type2-runtime-LICENSE")
        shutil.copyfile(notices, doc / notices.name)
        require(sha256(doc / notices.name) == receipt["noticesSha256"],
                "AppImage runtime notices changed during staging.")
        versions = [desktop_glibc, mcp_glibc] + ([resource_glibc] if resource_glibc else [])
        glibc = max(versions, key=lambda v: tuple(map(int, v.split("."))))
        requirements = doc / "system-runtime.json"
        requirements.write_text(json.dumps({
            "appImageType": 2,
            "appImageRuntime": receipt,
            "distribution": "Ubuntu 24.04 amd64",
            "glibcMinimum": glibc,
            "runtimePackages": sorted(desktop_deps | mcp_deps | resource_deps),
            "launchMode": "mounted AppImage, not extract-and-run",
        }, indent=2) + "\n")
        candidate = work / "native.AppImage"
        write_image(stage, candidate, runtime, work, run, sha256, epoch=epoch)
        os.link(candidate, args.output)
    print(f"RELAI_NATIVE_APPIMAGE_BUILT sha256={sha256(args.output)} "
          f"desktop={desktop_sha} mcp={mcp_sha} runtime={RUNTIME_SHA}", flush=True)


if __name__ == "__main__":
    main()
