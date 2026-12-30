"""Run the macOS seal and mount tools for the native DMG inventory owner.

The existing locked release producer owns the complete file inventory,
CycloneDX document, archive binding and publication verification. This
driver does not construct or interpret any inventory or receipt fields.
"""

import argparse
import hashlib
import os
from pathlib import Path
import platform
import plistlib
import re
import subprocess
import tempfile


ROOT = Path(__file__).resolve().parents[1]
APP_NAME = "Rel.AI MCP.app"
APP_BINARY = Path("Contents/MacOS/relai-desktop")
MCP_BINARY = Path("Contents/Helpers/relai-mcp")
ARCHES = {"x86_64": "x64", "arm64": "arm64"}
VERSION_PATTERN = re.compile(r"^[0-9]+\.[0-9]+\.[0-9]+$")


def require(condition, message):
    if not condition:
        raise ValueError(message)


def _run(*argv):
    return subprocess.run(argv, check=True, text=True, capture_output=True)


def _native(*argv):
    process = subprocess.run([
        "cargo", "+1.95.0", "run", "--quiet", "--release", "--locked", "--offline",
        "--manifest-path", ROOT / "crates/relai-appimage-feed/Cargo.toml", "--", *argv,
    ], cwd=ROOT, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE, check=False)
    if process.returncode:
        raise ValueError(process.stderr.decode("utf-8", errors="replace").strip() or "Native Mac receipt failed.")
    return process.stdout


def build_sbom_from_dmg(dmg, *, output, version, arch):
    require(VERSION_PATTERN.fullmatch(version) and arch in ("x64", "arm64"),
            "Invalid native DMG version or architecture.")
    stem = f"Rel.AI-MCP-{version}-mac-{arch}"
    require(dmg.name == stem + ".dmg" and output.name == stem + ".sbom.cdx.json",
            "The DMG or receipt filename does not match its architecture.")
    require(dmg.is_file() and not dmg.is_symlink(), "The DMG must be a regular file.")
    require(platform.system() == "Darwin" and ARCHES.get(platform.machine()) == arch,
            "The native macOS SBOM gate must run on the matching hosted macOS runner.")
    dmg = dmg.resolve(strict=True)
    with dmg.open("rb") as archive:
        digest = hashlib.file_digest(archive, "sha256").hexdigest()
    with tempfile.TemporaryDirectory(prefix="relai-macos-sbom-", dir=str(dmg.parent)) as directory:
        mount = Path(directory) / "mount"
        mount.mkdir()
        _run("/usr/bin/hdiutil", "attach", "-readonly", "-nobrowse", "-noautoopen",
             "-mountpoint", mount, dmg)
        try:
            app = mount / APP_NAME
            require(app.is_dir() and not app.is_symlink(), "The DMG does not contain the expected app bundle.")
            details = _run("/usr/bin/codesign", "--display", "--verbose=4", app)
            fields = details.stdout.splitlines() + details.stderr.splitlines()
            seal = sorted(field for field in fields if field.startswith(
                ("Identifier=", "Signature=", "Signature size=", "Authority=")))
            require(seal == ["Identifier=com.relai.mcp", "Signature=adhoc"],
                    "The native DMG does not carry the expected ad-hoc same-ID seal.")
            _run("/usr/bin/codesign", "--verify", "--deep", "--strict", "--verbose=2", app)
            # cctools lipo takes everything after -verify_arch as architecture names.
            _run("/usr/bin/lipo", app / APP_BINARY, "-verify_arch", platform.machine())
            _run("/usr/bin/lipo", app / MCP_BINARY, "-verify_arch", platform.machine())
            require(all(os.access(app / binary, os.X_OK) for binary in (APP_BINARY, MCP_BINARY)),
                    "A required native executable is not runnable.")
            info_path = app / "Contents/Info.plist"
            require(info_path.is_file() and not info_path.is_symlink(), "Invalid native app manifest.")
            plist = info_path.read_bytes()
            info = plistlib.loads(plist)
            require(isinstance(info, dict) and info.get("CFBundlePackageType") == "APPL" and
                    info.get("CFBundleIdentifier") == "com.relai.mcp" and
                    info.get("CFBundleExecutable") == "relai-desktop" and
                    info.get("CFBundleShortVersionString") == version,
                    "The native DMG app identity or version is not the release identity.")
            body = _native("--mac-dmg-sbom", dmg, version, arch, app, digest,
                           hashlib.sha256(plist).hexdigest())
        finally:
            _run("/usr/bin/hdiutil", "detach", mount)
        mount.rmdir()
    output.parent.mkdir(parents=True, exist_ok=True)
    with output.open("xb") as stream:
        stream.write(body)
    return hashlib.sha256(body).hexdigest()


def verify_receipt(dmg, receipt, *, version, arch):
    return _native("--verify-mac-dmg-sbom", dmg.absolute(), version, arch, receipt.absolute())


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--dmg", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--version", required=True)
    parser.add_argument("--arch", choices=("x64", "arm64"), required=True)
    parser.add_argument("--verify-receipt-only", action="store_true")
    args = parser.parse_args(argv)
    try:
        expected = None
        if not args.verify_receipt_only:
            expected = build_sbom_from_dmg(args.dmg, output=args.output, version=args.version, arch=args.arch)
        marker = verify_receipt(args.dmg, args.output, version=args.version, arch=args.arch)
        if expected is not None:
            require(marker.endswith(f" sbomSha256={expected}\n".encode("ascii")),
                    "Native macOS inventory changed after its sealed measurement.")
        print(marker.decode("ascii"), end="", flush=True)
    except (OSError, ValueError, subprocess.CalledProcessError, plistlib.InvalidFileException) as error:
        raise SystemExit(str(error)) from None


if __name__ == "__main__":
    main()
