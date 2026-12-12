"""Synthetic receipt/hash and macOS command-shape tests for the native DMG SBOM."""

from contextlib import redirect_stdout
import hashlib
import io
import importlib.util
import json
from pathlib import Path
import plistlib
import shutil
import tempfile
from types import SimpleNamespace
from unittest.mock import patch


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


def fixture(arch):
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
        f"node_modules/node-pty/prebuilds/darwin-{arch}/pty.node": (b"pty", False),
        f"node_modules/node-pty/prebuilds/darwin-{arch}/spawn-helper": (b"helper", True),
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
        "arch": arch,
        "node": {"path": "node-runtime/node", "license": "node-runtime/LICENSE",
                 "version": "26.8.2", "archiveSha256": "a" * 64},
        "serviceEntry": "bin/rel-ai-mcp-http.js",
        "dependencyLock": {"path": "package-lock.json", "sha256": digest(service / "package-lock.json")},
        "sourceManifestSha256": "b" * 64,
        "electronImports": [],
        "nativeDependencies": [{
            "package": "node-pty",
            "path": f"node_modules/node-pty/prebuilds/darwin-{arch}/pty.node",
            "bytes": (service / f"node_modules/node-pty/prebuilds/darwin-{arch}/pty.node").stat().st_size,
            "sha256": digest(service / f"node_modules/node-pty/prebuilds/darwin-{arch}/pty.node"),
        }],
        "files": records,
    }
    write(service / "relai-service-runtime.json", (json.dumps(receipt, indent=2) + "\n").encode())
    return root, app


# Frozen semantic digests from the replaced Python producer. These cover all
# fields, not just the asserted subset, without keeping a second graph owner.
EXPECTED = {
    "arm64": ("abc268bd-7833-4712-802f-ca95a4972902", "89c9b22c81e0fa9414163888cc44090118dcd5ea58f64f27b227db4c2e33050a"),
    "x64": ("8bf82c26-8014-4057-82c9-a7445e8096a5", "8490975082048f2d40187d17e912b031464972ada7066139b811bd8ee1a39607"),
}


def check_producer(app, dmg, output, arch, *, seal="Identifier=com.relai.mcp\nSignature=adhoc\n"):
    machine = "arm64" if arch == "arm64" else "x86_64"
    binaries = []
    observed = []

    def run(*argv):
        if argv[:2] == ("/usr/bin/hdiutil", "attach"):
            assert argv[2:6] == ("-readonly", "-nobrowse", "-noautoopen", "-mountpoint")
            assert argv[-1] == dmg.resolve()
            mounted = argv[6] / MODULE.APP_NAME
            shutil.copytree(app, mounted, symlinks=True)
            observed.append(mounted)
        elif argv[:2] == ("/usr/bin/hdiutil", "detach"):
            assert observed[0].parent == argv[-1]
            shutil.rmtree(observed[0])
            observed.append("detached")
        elif argv[:2] == ("/usr/bin/codesign", "--display"):
            assert argv[2:] == ("--verbose=4", observed[0])
            observed.append("display")
            return SimpleNamespace(stdout=seal, stderr="")
        elif argv[:2] == ("/usr/bin/codesign", "--verify"):
            assert argv[2:] == ("--deep", "--strict", "--verbose=2", observed[0])
            observed.append("verified")
        else:
            assert argv[0] == "/usr/bin/lipo"
            assert isinstance(argv[1], Path) and argv[2:] == ("-verify_arch", machine), argv
            binaries.append(argv[1].relative_to(observed[0]))

    with patch.object(MODULE, "_run", side_effect=run), \
            patch.object(MODULE.platform, "system", return_value="Darwin"), \
            patch.object(MODULE.platform, "machine", return_value=machine):
        try:
            MODULE.build_sbom_from_dmg(dmg, output=output, version="1.3.0", arch=arch)
        finally:
            assert observed[-1] == "detached"
    assert observed[1:] == ["display", "verified", "detached"]
    assert binaries == [MODULE.APP_BINARY, MODULE.MCP_BINARY]


def reject(operation, reason):
    try:
        operation()
    except ValueError as error:
        assert reason in str(error), str(error)
        return
    raise AssertionError("Tampered native macOS publication input was accepted.")


def verify_document(app, dmg, output, arch):
    marker = f"RELAI_MACOS_NATIVE_SBOM_VERIFIED file={dmg.name} sha256={digest(dmg)} arch={arch} inventoryComplete=false\n"
    flags = ["--dmg", str(dmg), "--output", str(output), "--version", "1.3.0", "--arch", arch]
    printed = io.StringIO()
    with redirect_stdout(printed):
        MODULE.main([*flags, "--verify-receipt-only"])
    assert printed.getvalue() == marker
    document = json.loads(output.read_bytes())
    serial, semantic_sha = EXPECTED[arch]
    assert document["serialNumber"] == f"urn:uuid:{serial}"
    assert hashlib.sha256(json.dumps(document, sort_keys=True, separators=(",", ":")).encode()).hexdigest() == semantic_sha
    subject = document["metadata"]["component"]
    assert subject["hashes"] == [{"alg": "SHA-256", "content": digest(dmg)}]
    assert subject["properties"][-2]["name"] == "rel.ai.dmgSha256"
    assert subject["purl"] == f"pkg:generic/rel.ai-mcp@1.3.0?arch={arch}&os=macos"
    assert document["compositions"] == [{"aggregate": "incomplete", "assemblies": [subject["purl"]]}]
    actual = sorted(p.relative_to(app).as_posix() for p in app.rglob("*") if p.is_file())
    assert [row["name"] for row in document["components"]] == actual
    assert document["dependencies"] == [{"ref": subject["purl"], "dependsOn": ["rel.ai:file:macos:" + p for p in actual]}]
    for item in document["components"]:
        assert "electron" not in json.dumps(item).lower()
        path = app / item["name"]
        assert item["hashes"] == [{"alg": "SHA-256", "content": digest(path)}]
        props = {row["name"]: row["value"] for row in item["properties"]}
        assert props["rel.ai.shippedPath"] == item["name"]
        assert props["rel.ai.bytes"] == str(path.stat().st_size)
        assert props["rel.ai.executable"] == str(bool(path.stat().st_mode & 0o111)).lower()
        if item["name"].endswith("/pty.node"):
            assert props["rel.ai.package"] == "node-pty"
    return document


def exercise(arch):
    root, app = fixture(arch)
    try:
        stem = f"Rel.AI-MCP-1.3.0-mac-{arch}"
        dmg = root / (stem + ".dmg")
        output = root / (stem + ".sbom.cdx.json")
        image = f"synthetic sealed {arch} DMG".encode()
        write(dmg, image)
        check_producer(app, dmg, output, arch)
        document = verify_document(app, dmg, output, arch)

        def verify():
            MODULE.verify_receipt(dmg, output, version="1.3.0", arch=arch)

        write(dmg, image + b"x")
        reject(verify, "not bound")
        write(dmg, image)
        document["metadata"]["component"]["properties"].append({"name": "rel.ai.file", "value": dmg.name})
        write(output, json.dumps(document).encode())
        reject(verify, "not bound")
        refused = root / "rejected" / output.name

        def denied(reason, **kwargs):
            reject(lambda: check_producer(app, dmg, refused, arch, **kwargs), reason)
            assert not refused.exists()

        denied("expected ad-hoc", seal="Identifier=com.relai.candidate\nSignature=adhoc\n")
        entry = app / "Contents/Resources/relai-service/bin/rel-ai-mcp-http.js"
        original = entry.read_bytes()
        write(entry, b"tampered")
        denied("changed")
        write(entry, original)
        entry.chmod(0o755)
        denied("changed")
        entry.chmod(0o644)
        for name in ("unrecorded", "electron-marker"):
            extra = app / "Contents/Resources" / name
            write(extra, b"must reject")
            denied("Electron" if name == "electron-marker" else "unrecorded")
            extra.unlink()
    finally:
        shutil.rmtree(root, ignore_errors=True)


if __name__ == "__main__":
    for platform_arch in ("arm64", "x64"):
        exercise(platform_arch)
    print("Native macOS DMG SBOM receipt tamper and lipo argv tests passed.")
