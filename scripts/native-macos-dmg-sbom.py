"""Generate a truthful CycloneDX inventory for one sealed native macOS DMG.

The inventory is deliberately file-oriented.  It includes only files whose
bytes are read from the mounted DMG and whose hashes are checked against the
staged service receipt.  It does not manufacture package identities for the
Cargo, npm, or system frameworks that are not independently shipped metadata.
Those omissions are represented by an incomplete CycloneDX composition.
"""

import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import plistlib
import re
import shutil
import subprocess
import tempfile
from urllib.parse import quote


APP_NAME = "Rel.AI MCP.app"
APP_BINARY = Path("Contents/MacOS/relai-desktop")
MCP_BINARY = Path("Contents/Helpers/relai-mcp")
SERVICE_ROOT = Path("Contents/Resources/relai-service")
SERVICE_RECEIPT = SERVICE_ROOT / "relai-service-runtime.json"
ICON = Path("Contents/Resources/RelAI.icns")
LEGAL = tuple(Path("Contents/Resources") / item for item in ("LICENSE", "NOTICE", "THIRD_PARTY_NOTICES.md"))
ARCHES = {"x86_64": "x64", "arm64": "arm64"}
VERSION_PATTERN = re.compile(r"^[0-9]+\.[0-9]+\.[0-9]+$")
SHA256_PATTERN = re.compile(r"^[a-f0-9]{64}$")


def require(condition, message):
    if not condition:
        raise ValueError(message)


def sha256(path):
    with path.open("rb") as body:
        return hashlib.file_digest(body, "sha256").hexdigest()


def hash_record(digest):
    return {"alg": "SHA-256", "content": digest}


def prop(name, value):
    return {"name": f"rel.ai.{name}", "value": str(value)}


def file_component(app, relative, *, package=None, executable=None):
    path = app / relative
    require(path.is_file() and not path.is_symlink(), f"Missing regular shipped file: {relative}")
    digest = sha256(path)
    properties = [prop("shippedPath", relative.as_posix()), prop("bytes", path.stat().st_size)]
    if package:
        properties.append(prop("package", package))
    if executable is not None:
        properties.append(prop("executable", str(bool(executable)).lower()))
    return {
        "bom-ref": f"rel.ai:file:macos:{relative.as_posix()}",
        "type": "file",
        "name": relative.as_posix(),
        "hashes": [hash_record(digest)],
        "properties": properties,
    }


def _relative_receipt_path(value):
    require(isinstance(value, str) and value and "\\" not in value,
            "The service receipt contains an invalid relative path.")
    path = Path(value)
    require(not path.is_absolute() and ".." not in path.parts and path != Path("."),
            "The service receipt contains an unsafe relative path.")
    return path


def _walk_regular_files(root):
    result = []
    for current, directories, files in os.walk(root, followlinks=False):
        current_path = Path(current)
        for name in sorted(directories + files):
            path = current_path / name
            require(not path.is_symlink(), f"The DMG contains a symlink: {path.relative_to(root)}")
            require(path.is_dir() or path.is_file(), f"The DMG contains a special file: {path.relative_to(root)}")
        for name in sorted(files):
            path = current_path / name
            require(path.is_file() and not path.is_symlink(), f"The DMG file is not regular: {path.relative_to(root)}")
            result.append(path.relative_to(root))
    return sorted(result, key=lambda item: item.as_posix())


def _reject_electron_paths(app):
    for relative in _walk_regular_files(app):
        lowered = relative.as_posix().casefold()
        require("electron" not in lowered and "chromium" not in lowered and "app.asar" not in lowered,
                f"The native DMG contains a prohibited Electron/Chromium path: {relative}")


def _read_service_receipt(app):
    service = app / SERVICE_ROOT
    receipt_path = app / SERVICE_RECEIPT
    require(receipt_path.is_file() and not receipt_path.is_symlink(),
            "The native DMG is missing relai-service-runtime.json.")
    try:
        receipt = json.loads(receipt_path.read_text(encoding="utf-8"))
    except (OSError, ValueError) as error:
        raise ValueError("The native service receipt is not valid JSON.") from error
    require(isinstance(receipt, dict) and receipt.get("schemaVersion") == 1,
            "The native service receipt schema is unsupported.")
    require(receipt.get("platform") == "darwin" and receipt.get("arch") in ("x64", "arm64"),
            "The native service receipt does not identify a macOS target.")
    require(receipt.get("electronImports") == [], "The native service receipt reports Electron imports.")
    service_entry = _relative_receipt_path(receipt.get("serviceEntry"))
    require((service / service_entry).is_file(), "The native service entry is absent from the DMG.")

    records = receipt.get("files")
    require(isinstance(records, list) and records, "The native service receipt has no file inventory.")
    expected = set()
    for record in records:
        require(isinstance(record, dict), "The native service receipt contains a malformed file entry.")
        relative = _relative_receipt_path(record.get("path"))
        require(relative not in expected, f"The native service receipt repeats {relative}.")
        expected.add(relative)
        path = service / relative
        require(path.is_file() and not path.is_symlink(), f"Receipt-owned service file is missing: {relative}")
        require(record.get("bytes") == path.stat().st_size and record.get("sha256") == sha256(path),
                f"Receipt-owned service file changed: {relative}")
        require(record.get("executable") == bool(path.stat().st_mode & 0o111),
                f"Receipt-owned service mode changed: {relative}")

    actual = {path for path in _walk_regular_files(service) if path != Path("relai-service-runtime.json")}
    require(actual == expected, "The DMG service files differ from the receipt-owned inventory.")
    return receipt, sorted(expected, key=lambda item: item.as_posix())


def _inspect_app(app, version, arch, *, signing="unknown"):
    require(app.is_dir() and not app.is_symlink(), "The native DMG is missing its app bundle.")
    _reject_electron_paths(app)
    try:
        info = plistlib.loads((app / "Contents/Info.plist").read_bytes())
    except (OSError, ValueError) as error:
        raise ValueError("The native DMG app manifest is not valid.") from error
    require(info.get("CFBundlePackageType") == "APPL" and
            info.get("CFBundleIdentifier") == "com.relai.mcp" and
            info.get("CFBundleExecutable") == "relai-desktop" and
            info.get("CFBundleShortVersionString") == version,
            "The native DMG app identity or version is not the release identity.")
    require((app / ICON).is_file() and (app / ICON).read_bytes()[:4] == b"icns",
            "The native DMG app icon is missing or invalid.")
    for legal in LEGAL:
        require((app / legal).is_file(), f"The native DMG is missing {legal}.")
    desktop = app / APP_BINARY
    mcp = app / MCP_BINARY
    require(desktop.is_file() and os.access(desktop, os.X_OK), "The native desktop executable is missing or not executable.")
    require(mcp.is_file() and os.access(mcp, os.X_OK), "The native MCP executable is missing or not executable.")
    receipt, service_files = _read_service_receipt(app)
    expected_app_files = {
        APP_BINARY, MCP_BINARY, Path("Contents/Info.plist"), ICON, *LEGAL,
        SERVICE_RECEIPT, *(SERVICE_ROOT / item for item in service_files),
    }
    signature_resources = Path("Contents/_CodeSignature/CodeResources")
    if (app / signature_resources).is_file():
        expected_app_files.add(signature_resources)
    require(set(_walk_regular_files(app)) == expected_app_files,
            "The sealed native DMG contains an unrecorded app file.")
    require(receipt.get("arch") == arch, "The service receipt architecture does not match the DMG architecture.")
    node = receipt.get("node")
    require(isinstance(node, dict) and isinstance(node.get("path"), str) and
            isinstance(node.get("version"), str) and SHA256_PATTERN.fullmatch(str(node.get("archiveSha256", ""))),
            "The native Node receipt is incomplete.")
    node_path = SERVICE_ROOT / _relative_receipt_path(node["path"])
    require(node_path in {SERVICE_ROOT / item for item in service_files},
            "The Node runtime is not covered by the service receipt inventory.")

    # Keep the component set limited to exact files observed in the mounted
    # DMG.  Package-level identities for npm/Cargo/system frameworks are not
    # emitted unless their metadata is independently verifiable here.
    components = []
    for relative in (APP_BINARY, MCP_BINARY, Path("Contents/Info.plist"), ICON, *LEGAL):
        components.append(file_component(app, relative, executable=os.access(app / relative, os.X_OK)))
    components.append(file_component(app, Path("Contents/_CodeSignature/CodeResources"))) if (app / "Contents/_CodeSignature/CodeResources").is_file() else None
    for relative in (Path("relai-service-runtime.json"), *service_files):
        package = None
        for native in receipt.get("nativeDependencies", []):
            if isinstance(native, dict) and native.get("path") == relative.as_posix():
                package = native.get("package") if isinstance(native.get("package"), str) else None
        components.append(file_component(app, SERVICE_ROOT / relative, package=package,
                                         executable=os.access(app / SERVICE_ROOT / relative, os.X_OK)))

    subject_name = f"Rel.AI MCP macOS DMG ({arch})"
    subject_purl = f"pkg:generic/rel.ai-mcp@{quote(version, safe='')}?arch={arch}&os=macos"
    # Keep the UUID stable for a given exact artifact so regenerated receipts
    # cannot silently describe a different DMG.
    uuid_hex = hashlib.sha256(subject_purl.encode("ascii") + b"UNBOUND-DMG-HASH").hexdigest()[:32]
    uuid_hex = uuid_hex[:12] + "4" + uuid_hex[13:16] + "8" + uuid_hex[17:]
    serial = "urn:uuid:" + "-".join((uuid_hex[:8], uuid_hex[8:12], uuid_hex[12:16], uuid_hex[16:20], uuid_hex[20:]))
    digest = sha256(app / APP_BINARY)
    # The DMG hash is supplied by build_sbom_from_dmg after hashing the exact
    # archive, never reconstructed from the app contents.
    return {
        "$schema": "http://cyclonedx.org/schema/bom-1.6.schema.json",
        "bomFormat": "CycloneDX",
        "specVersion": "1.6",
        "serialNumber": serial,
        "version": 1,
        "metadata": {
            "component": {
                "type": "application",
                "bom-ref": subject_purl,
                "name": subject_name,
                "version": version,
                "purl": subject_purl,
                "properties": [
                    prop("platform", "darwin"), prop("arch", arch), prop("file", "UNSET"),
                    prop("inventoryComplete", "false"), prop("signing", signing),
                    prop("inventoryScope", "Exact files observed in the sealed DMG and the receipt-owned native service closure; package dependency and system-framework identities are not claimed."),
                ],
            },
            "properties": [
                prop("inventoryComplete", "false"),
                prop("inventoryScope", "Sealed DMG files plus receipt-owned service files only."),
                prop("omissionReason", "No npm, Cargo, or system-framework component is included without shipped metadata that can be independently verified from this DMG."),
            ],
        },
        "components": sorted(components, key=lambda item: item["bom-ref"]),
        "dependencies": [{"ref": subject_purl, "dependsOn": sorted(item["bom-ref"] for item in components)}],
        "compositions": [{"aggregate": "incomplete", "assemblies": [subject_purl]}],
    }, info, digest


def _bind_subject(document, *, dmg_name, dmg_sha, dmg_bytes):
    require(SHA256_PATTERN.fullmatch(dmg_sha), "The DMG SHA-256 is invalid.")
    component = document["metadata"]["component"]
    properties = component["properties"]
    properties[:] = [item for item in properties if item["name"] != "rel.ai.file"]
    properties.extend([
        prop("file", dmg_name), prop("dmgSha256", dmg_sha), prop("dmgBytes", dmg_bytes),
    ])
    component["hashes"] = [hash_record(dmg_sha)]
    subject_purl = component["purl"]
    uuid_hex = hashlib.sha256(subject_purl.encode("ascii") + dmg_sha.encode("ascii")).hexdigest()[:32]
    uuid_hex = uuid_hex[:12] + "4" + uuid_hex[13:16] + "8" + uuid_hex[17:]
    document["serialNumber"] = "urn:uuid:" + "-".join((uuid_hex[:8], uuid_hex[8:12], uuid_hex[12:16], uuid_hex[16:20], uuid_hex[20:]))
    document["metadata"]["properties"].extend([
        prop("archive", dmg_name), prop("dmgSha256", dmg_sha), prop("dmgBytes", dmg_bytes),
    ])
    return document


def build_sbom_from_app(app, *, dmg_name, dmg_sha, dmg_bytes, version, arch, signing="unknown"):
    require(VERSION_PATTERN.fullmatch(version), "The release version is invalid.")
    require(arch in ("x64", "arm64"), "The macOS architecture is invalid.")
    require(dmg_name == f"Rel.AI-MCP-{version}-mac-{arch}.dmg",
            "The DMG name is not the ordinary native architecture artifact.")
    document, _info, _desktop_sha = _inspect_app(Path(app), version, arch, signing=signing)
    return _bind_subject(document, dmg_name=dmg_name, dmg_sha=dmg_sha, dmg_bytes=dmg_bytes)


def _run(*argv, capture=True):
    return subprocess.run(argv, check=True, text=True, capture_output=capture)


def build_sbom_from_dmg(dmg, *, output, version, arch):
    dmg = Path(dmg).resolve(strict=True)
    output = Path(output).resolve()
    require(dmg.is_file() and not dmg.is_symlink(), "The DMG must be a regular file.")
    require(platform.system() == "Darwin" and ARCHES.get(platform.machine()) == arch,
            "The native macOS SBOM gate must run on the matching hosted macOS runner.")
    expected_name = f"Rel.AI-MCP-{version}-mac-{arch}.dmg"
    require(dmg.name == expected_name, "The DMG filename does not match its architecture.")
    digest, byte_length = sha256(dmg), dmg.stat().st_size
    with tempfile.TemporaryDirectory(prefix="relai-macos-sbom-", dir=str(dmg.parent)) as directory:
        mount = Path(directory) / "mount"
        mount.mkdir()
        _run("/usr/bin/hdiutil", "attach", "-readonly", "-nobrowse", "-noautoopen",
             "-mountpoint", mount, dmg)
        try:
            app = mount / APP_NAME
            require(app.is_dir() and not app.is_symlink(), "The DMG does not contain the expected app bundle.")
            details = _run("/usr/bin/codesign", "--display", "--verbose=4", app)
            text = details.stdout + details.stderr
            require("Identifier=com.relai.mcp" in text and "Signature=adhoc" in text,
                    "The native DMG does not carry the expected ad-hoc same-ID seal.")
            _run("/usr/bin/codesign", "--verify", "--deep", "--strict", "--verbose=2", app)
            # cctools lipo takes everything after -verify_arch as architecture names.
            _run("/usr/bin/lipo", app / APP_BINARY, "-verify_arch", platform.machine())
            _run("/usr/bin/lipo", app / MCP_BINARY, "-verify_arch", platform.machine())
            document = build_sbom_from_app(app, dmg_name=dmg.name, dmg_sha=digest,
                                           dmg_bytes=byte_length, version=version, arch=arch,
                                           signing="adhoc")
        finally:
            _run("/usr/bin/hdiutil", "detach", mount)
        mount.rmdir()
    output.parent.mkdir(parents=True, exist_ok=True)
    output.write_text(json.dumps(document, indent=2, sort_keys=True) + "\n", encoding="utf-8")
    return document


def verify_receipt(dmg, receipt, *, version, arch):
    """Check the exact published bytes against the producer's archive-bound SBOM."""
    require(VERSION_PATTERN.fullmatch(version) and arch in ("x64", "arm64"),
            "Invalid publication version or architecture.")
    expected_stem = f"Rel.AI-MCP-{version}-mac-{arch}"
    require(dmg.name == expected_stem + ".dmg" and receipt.name == expected_stem + ".sbom.cdx.json",
            "Unexpected native Mac publication filename.")
    require(all(item.is_file() and not item.is_symlink() and item.stat().st_size > 0
                for item in (dmg, receipt)) and receipt.stat().st_size <= 32 * 1024 * 1024,
            "Missing or unsupported native Mac publication file.")
    document = json.loads(receipt.read_text(encoding="utf-8"))
    subject = document["metadata"]["component"]
    properties = {entry["name"]: entry["value"] for entry in subject["properties"]}
    digest = sha256(dmg)
    require(document["bomFormat"] == "CycloneDX" and document["specVersion"] == "1.6"
            and subject["version"] == version and subject["hashes"] == [hash_record(digest)]
            and len(properties) == len(subject["properties"])
            and properties["rel.ai.file"] == dmg.name and properties["rel.ai.arch"] == arch
            and properties["rel.ai.dmgSha256"] == digest
            and properties["rel.ai.dmgBytes"] == str(dmg.stat().st_size)
            and properties["rel.ai.inventoryComplete"] == "false"
            and document["compositions"] == [{"aggregate": "incomplete", "assemblies": [subject["bom-ref"]]}],
            "Native Mac SBOM is not bound to this exact archive and architecture.")
    return document


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--dmg", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--version", required=True)
    parser.add_argument("--arch", choices=("x64", "arm64"), required=True)
    parser.add_argument("--verify-receipt-only", action="store_true")
    args = parser.parse_args(argv)
    try:
        if args.verify_receipt_only:
            document = verify_receipt(args.dmg, args.output, version=args.version, arch=args.arch)
        else:
            document = build_sbom_from_dmg(args.dmg, output=args.output,
                                           version=args.version, arch=args.arch)
        properties = {item["name"]: item["value"] for item in document["metadata"]["component"]["properties"]}
        print("RELAI_MACOS_NATIVE_SBOM_VERIFIED "
              f"file={properties['rel.ai.file']} "
              f"sha256={document['metadata']['component']['hashes'][0]['content']} "
              f"arch={args.arch} inventoryComplete=false", flush=True)
    except (KeyError, TypeError, OSError, ValueError, subprocess.CalledProcessError) as error:
        raise SystemExit(str(error)) from None


if __name__ == "__main__":
    main()
