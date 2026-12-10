"""Synthetic receipt/hash tests for the native macOS DMG CycloneDX input."""

import hashlib
import importlib.util
import json
from pathlib import Path
import plistlib
import tempfile


ROOT = Path(__file__).resolve().parents[1]
SPEC = importlib.util.spec_from_file_location("native_macos_dmg_sbom", ROOT / "scripts/native-macos-dmg-sbom.py")
MODULE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(MODULE)


def write(path, data, executable=False):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(data)
    if executable:
        path.chmod(0o755)


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def fixture():
    root = Path(tempfile.mkdtemp(prefix="relai-macos-sbom-unit-"))
    app = root / "Rel.AI MCP.app"
    info = {
        "CFBundlePackageType": "APPL",
        "CFBundleIdentifier": "com.relai.mcp",
        "CFBundleExecutable": "relai-desktop",
        "CFBundleShortVersionString": "1.3.0",
    }
    write(app / "Contents/Info.plist", plistlib.dumps(info))
    write(app / "Contents/MacOS/relai-desktop", b"native-desktop", executable=True)
    write(app / "Contents/Helpers/relai-mcp", b"native-mcp", executable=True)
    write(app / "Contents/Resources/RelAI.icns", b"icns synthetic")
    for name in ("LICENSE", "NOTICE", "THIRD_PARTY_NOTICES.md"):
        write(app / "Contents/Resources" / name, name.encode())
    service = app / "Contents/Resources/relai-service"
    service_files = {
        "node-runtime/node": (b"node-26.8.2", True),
        "node-runtime/LICENSE": (b"node license", False),
        "bin/rel-ai-mcp-http.js": (b"service entry", False),
        "package-lock.json": (b"{\"lockfileVersion\":3}\n", False),
        "node_modules/node-pty/prebuilds/darwin-arm64/pty.node": (b"pty", False),
        "node_modules/node-pty/prebuilds/darwin-arm64/spawn-helper": (b"helper", True),
    }
    for relative, (data, executable) in service_files.items():
        write(service / relative, data, executable)
    records = []
    for relative, (_data, executable) in service_files.items():
        path = service / relative
        records.append({"path": relative, "bytes": path.stat().st_size,
                        "sha256": digest(path), "executable": executable})
    receipt = {
        "schemaVersion": 1,
        "packageIdentity": "rel.ai.mcp.service",
        "platform": "darwin",
        "arch": "arm64",
        "node": {"path": "node-runtime/node", "license": "node-runtime/LICENSE",
                 "version": "26.8.2", "archiveSha256": "a" * 64},
        "serviceEntry": "bin/rel-ai-mcp-http.js",
        "dependencyLock": {"path": "package-lock.json", "sha256": digest(service / "package-lock.json")},
        "sourceManifestSha256": "b" * 64,
        "electronImports": [],
        "nativeDependencies": [{
            "package": "node-pty",
            "path": "node_modules/node-pty/prebuilds/darwin-arm64/pty.node",
            "bytes": (service / "node_modules/node-pty/prebuilds/darwin-arm64/pty.node").stat().st_size,
            "sha256": digest(service / "node_modules/node-pty/prebuilds/darwin-arm64/pty.node"),
        }],
        "files": records,
    }
    write(service / "relai-service-runtime.json", (json.dumps(receipt, indent=2) + "\n").encode())
    return root, app


def main():
    root, app = fixture()
    try:
        dmg = b"synthetic sealed arm64 DMG"
        document = MODULE.build_sbom_from_app(
            app, dmg_name="Rel.AI-MCP-1.3.0-mac-arm64.dmg",
            dmg_sha=hashlib.sha256(dmg).hexdigest(), dmg_bytes=len(dmg),
            version="1.3.0", arch="arm64", signing="synthetic"
        )
        subject = document["metadata"]["component"]
        assert subject["hashes"][0]["content"] == hashlib.sha256(dmg).hexdigest()
        assert subject["properties"][-2]["name"] == "rel.ai.dmgSha256"
        assert document["compositions"] == [{"aggregate": "incomplete", "assemblies": [subject["purl"]]}]
        assert all("electron" not in json.dumps(item).lower() for item in document["components"])

        assert document["serialNumber"].startswith("urn:uuid:")
        dmg_path = root / "Rel.AI-MCP-1.3.0-mac-arm64.dmg"
        sbom_path = root / "Rel.AI-MCP-1.3.0-mac-arm64.sbom.cdx.json"
        write(dmg_path, dmg)
        write(sbom_path, json.dumps(document).encode())
        assert MODULE.verify_receipt(dmg_path, sbom_path, version="1.3.0", arch="arm64") == document
        write(dmg_path, dmg + b"x")
        try:
            MODULE.verify_receipt(dmg_path, sbom_path, version="1.3.0", arch="arm64")
        except ValueError:
            pass
        else:
            raise AssertionError("Tampered publication DMG was accepted.")
        entry = app / "Contents/Resources/relai-service/bin/rel-ai-mcp-http.js"
        original = entry.read_bytes()
        entry.write_bytes(b"tampered")
        try:
            try:
                MODULE.build_sbom_from_app(
                    app, dmg_name="Rel.AI-MCP-1.3.0-mac-arm64.dmg",
                    dmg_sha=subject["hashes"][0]["content"], dmg_bytes=len(dmg),
                    version="1.3.0", arch="arm64", signing="synthetic"
                )
            except ValueError as error:
                assert "changed" in str(error) or "unrecorded" in str(error)
            else:
                raise AssertionError("tampered receipt-owned file was accepted")
        finally:
            entry.write_bytes(original)

        write(app / "Contents/Resources/electron-marker", b"must reject")
        try:
            try:
                MODULE.build_sbom_from_app(
                    app, dmg_name="Rel.AI-MCP-1.3.0-mac-arm64.dmg",
                    dmg_sha=subject["hashes"][0]["content"], dmg_bytes=len(dmg),
                    version="1.3.0", arch="arm64", signing="synthetic"
                )
            except ValueError as error:
                assert "Electron" in str(error)
            else:
                raise AssertionError("Electron marker was accepted")
        finally:
            (app / "Contents/Resources/electron-marker").unlink()
    finally:
        import shutil
        shutil.rmtree(root, ignore_errors=True)
    print("Native macOS DMG SBOM receipt tamper tests passed.")


if __name__ == "__main__":
    main()
