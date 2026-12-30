"""Synthetic receipt/hash and macOS command-shape tests for the native DMG SBOM."""

from contextlib import redirect_stdout
from copy import deepcopy
import errno
import hashlib
import io
import importlib.util
import json
import os
from pathlib import Path
import plistlib
import shutil
import subprocess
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


SERVICE_PATH = "Contents/Resources/relai-service/"
PACKAGE_ROOTS = (
    "node_modules/node-pty",
    "node_modules/7zip-bin",
    "node_modules/playwright-core",
    "node_modules/@computer-use/default-clipboard-provider",
    "node_modules/@computer-use/default-clipboard-provider/node_modules/clipboardy",
)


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
    lock = (ROOT / "package-lock.json").read_bytes()
    packages = json.loads(lock)["packages"]
    runtime = json.loads((ROOT / "vendor/node-runtime/manifest.json").read_bytes())
    target = runtime["targets"][f"darwin/{arch}"]
    service_files = {
        "node-runtime/node": (b"node-26.8.2", True),
        "node-runtime/LICENSE": (b"node license", False),
        "bin/rel-ai-mcp-http.js": (b"service entry", False),
        "package-lock.json": (lock, False),
        # A nested export's package.json is data, not an installation.
        "node_modules/7zip-bin/lib/package.json": (b'{"type":"module"}', False),
        f"node_modules/7zip-bin/mac/{arch}/7za": (b"seven-zip", True),
        f"node_modules/node-pty/prebuilds/darwin-{arch}/pty.node": (b"pty", False),
        f"node_modules/node-pty/prebuilds/darwin-{arch}/spawn-helper": (b"helper", True),
    }
    for key in PACKAGE_ROOTS:
        name = key.rsplit("node_modules/", 1)[1]
        service_files[key + "/package.json"] = (
            json.dumps({"name": name, "version": packages[key]["version"]}).encode(), False)
    for relative, (data, executable) in service_files.items():
        write(service / relative, data, executable)
    records = []
    for relative, (_data, executable) in service_files.items():
        path = service / relative
        records.append({"path": relative, "bytes": path.stat().st_size,
                        "sha256": digest(path), "executable": executable})
    receipt = {
        "schemaVersion": 1,
        "packageIdentity": "com.relai.mcp",
        "platform": "darwin",
        "arch": arch,
        "node": {"path": "node-runtime/node", "license": "node-runtime/LICENSE",
                 "version": runtime["nodeVersion"], "archive": target["archive"],
                 "archiveSha256": target["archiveSha256"]},
        "serviceEntry": "bin/rel-ai-mcp-http.js",
        "dependencyLock": {"path": "package-lock.json", "sha256": digest(service / "package-lock.json")},
        "sourceManifestSha256": digest(ROOT / "vendor/node-runtime/service-resources.json"),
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


# Golden digests cover the complete document. The release version in the
# checkout's real lock varies between builds; verify its bytes and those of
# the service receipt independently before normalizing just those fields.
EXPECTED = {
    "arm64": ("abc268bd-7833-4712-802f-ca95a4972902", "12da0dd84615a9e7537472208b5e36a0a08b2ca39f98ddc2c87fefd7d68181f4"),
    "x64": ("8bf82c26-8014-4057-82c9-a7445e8096a5", "7c5535223d241405ec79c84ade1686cf75f4e27ccd455adfd9cde0059e4e222b"),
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
    marker = (f"RELAI_MACOS_NATIVE_SBOM_VERIFIED file={dmg.name} sha256={digest(dmg)} "
              f"arch={arch} inventoryComplete=false sbomSha256={digest(output)}\n")
    flags = ["--dmg", str(dmg), "--output", str(output), "--version", "1.3.0", "--arch", arch]
    printed = io.StringIO()
    with redirect_stdout(printed):
        MODULE.main([*flags, "--verify-receipt-only"])
    assert printed.getvalue() == marker
    document = json.loads(output.read_bytes())
    serial, semantic_sha = EXPECTED[arch]
    assert document["serialNumber"] == f"urn:uuid:{serial}"
    subject = document["metadata"]["component"]
    assert subject["hashes"] == [{"alg": "SHA-256", "content": digest(dmg)}]
    assert subject["properties"][-2]["name"] == "rel.ai.dmgSha256"
    assert subject["purl"] == f"pkg:generic/rel.ai-mcp@1.3.0?arch={arch}&os=macos"
    assert document["compositions"] == [{"aggregate": "incomplete", "assemblies": [subject["purl"]]}]
    actual = sorted(p.relative_to(app).as_posix() for p in app.rglob("*") if p.is_file())
    files = document["components"][:len(actual)]
    node, *npm = document["components"][len(actual):]
    assert [row["name"] for row in files] == actual
    refs = [row["bom-ref"] for row in document["components"]]
    assert len(set(refs)) == len(refs)
    assert document["dependencies"] == [{"ref": subject["purl"], "dependsOn": refs}]
    for item in files:
        assert "electron" not in json.dumps(item).lower()
        path = app / item["name"]
        assert item["hashes"] == [{"alg": "SHA-256", "content": digest(path)}]
        props = {row["name"]: row["value"] for row in item["properties"]}
        assert props["rel.ai.shippedPath"] == item["name"]
        assert props["rel.ai.bytes"] == str(path.stat().st_size)
        assert props["rel.ai.executable"] == str(bool(path.stat().st_mode & 0o111)).lower()
        if item["name"].endswith("/pty.node"):
            assert props["rel.ai.package"] == "node-pty"
    service = app / SERVICE_PATH
    runtime = json.loads((ROOT / "vendor/node-runtime/manifest.json").read_bytes())
    assert node["type"] == "application" and node["name"] == "Node.js"
    assert node["version"] == runtime["nodeVersion"]
    assert node["purl"] == f"pkg:generic/nodejs@{node['version']}?arch={arch}&os=darwin"
    assert node["hashes"] == [{"alg": "SHA-256", "content": digest(service / "node-runtime/node")}]
    assert node["properties"][-1]["value"] == runtime["targets"][f"darwin/{arch}"]["archiveSha256"]
    assert [row["bom-ref"] for row in npm] == ["rel.ai:npm:macos:" + key for key in sorted(PACKAGE_ROOTS)]
    for key, item in zip(sorted(PACKAGE_ROOTS), npm, strict=True):
        manifest = service / key / "package.json"
        package = json.loads(manifest.read_bytes())
        assert item["type"] == "library" and item["name"] == package["name"]
        assert item["version"] == package["version"]
        assert item["purl"] == f"pkg:npm/{package['name'].replace('@', '%40')}@{package['version']}"
        assert item["properties"] == [
            {"name": "rel.ai.shippedPath", "value": manifest.relative_to(app).as_posix()},
            {"name": "rel.ai.npmManifestSha256", "value": digest(manifest)},
            {"name": "rel.ai.npmLockSha256", "value": digest(service / "package-lock.json")},
        ]
    stable = deepcopy(document)
    for row in stable["components"]:
        if row["name"] in (SERVICE_PATH + "package-lock.json", SERVICE_PATH + "relai-service-runtime.json"):
            row["hashes"][0]["content"] = "checked"
            row["properties"][1]["value"] = "checked"
        elif row["type"] == "library":
            row["properties"][-1]["value"] = "checked"
    assert hashlib.sha256(json.dumps(stable, sort_keys=True, separators=(",", ":")).encode()).hexdigest() == semantic_sha
    return document


def exercise_software_inventory(app, dmg, output, arch, document):
    original = output.read_bytes()
    flags = ["--dmg", str(dmg), "--output", str(output), "--version", "1.3.0", "--arch", arch]
    # A byte substitution can still describe exactly the same JSON graph.
    # The value returned from Rust must bind the actual descriptor it read.
    measured = digest(output)
    write(output, original + b" ")
    with patch.object(MODULE, "build_sbom_from_dmg", return_value=measured):
        try:
            MODULE.main(flags)
        except SystemExit as error:
            assert "changed after" in str(error)
        else:
            raise AssertionError("Changed SBOM bytes were accepted after production.")
    for case in ("wrong-name", "wrong-version", "wrong-manifest", "missing", "extra", "runtime"):
        altered = deepcopy(document)
        rows = altered["components"]
        if case == "wrong-name":
            rows[-1]["name"] = "other"
        elif case == "wrong-version":
            rows[-1]["version"] = "0.0.0"
        elif case == "wrong-manifest":
            rows[-1]["properties"][1]["value"] = "f" * 64
        elif case == "missing":
            rows.pop()
        elif case == "extra":
            rows.append(dict(rows[-1], name="unshipped", **{"bom-ref": "rel.ai:npm:macos:unshipped"}))
        else:
            next(row for row in rows if row["type"] == "application")["hashes"][0]["content"] = "0" * 64
        # A self-consistent dependency list alone must not authorize this.
        altered["dependencies"][0]["dependsOn"] = [row["bom-ref"] for row in rows]
        write(output, json.dumps(altered).encode())
        reject(lambda: MODULE.verify_receipt(dmg, output, version="1.3.0", arch=arch), "not bound")
    write(output, original)

    service = app / SERVICE_PATH
    receipt_path = service / "relai-service-runtime.json"
    base = receipt_path.read_bytes()
    rejected = output.parent / "rejected" / output.name
    for case, reason in (("version", "npm identity"), ("name", "npm identity"),
                         ("missing", "npm manifest"), ("lock", "Sealed npm lock"),
                         ("node", "Mac runtime")):
        receipt = json.loads(base)
        relative = "package-lock.json" if case == "lock" else "node_modules/node-pty/package.json"
        path = service / relative
        before = path.read_bytes()
        entry = next(r for r in receipt["files"] if r["path"] == relative)
        if case == "missing":
            path.unlink()
            receipt["files"].remove(entry)
        elif case == "node":
            receipt["node"]["archiveSha256"] = "a" * 64
        else:
            # Also update the entire local receipt so a stale file hash is
            # not the reason the sealed package is refused.
            if case == "lock":
                write(path, before + b" ")
                receipt["dependencyLock"]["sha256"] = digest(path)
            else:
                changed = json.loads(before)
                changed[case] = "0.0.0" if case == "version" else "another-package"
                write(path, json.dumps(changed).encode())
            entry.update(sha256=digest(path), bytes=path.stat().st_size)
        write(receipt_path, json.dumps(receipt).encode())
        reject(lambda: check_producer(app, dmg, rejected, arch), reason)
        assert not rejected.exists()
        write(path, before)
        write(receipt_path, base)


def exercise_playwright_icon(app, dmg, output, arch):
    # The normal Node dependency closure includes Playwright's dock image.
    # Exercise its real bytes, not a made-up PNG or a browser executable.
    relative = "node_modules/playwright-core/lib/server/chromium/appIcon.png"
    source = ROOT / relative
    assert source.is_file() and not source.is_symlink() and not source.stat().st_mode & 0o111
    data = source.read_bytes()
    assert len(data) == 16565 and digest(source) == "6ba994f05c5cf18e22d9b6bef9898fbdec6ad4d4d77f5187d0609cb42d72d01e"
    service = app / "Contents/Resources/relai-service"
    icon = service / relative
    write(icon, data)
    receipt_path = service / "relai-service-runtime.json"
    receipt = json.loads(receipt_path.read_bytes())
    manifest = ROOT / "vendor/node-runtime/service-resources.json"
    target = json.loads((manifest.parent / "manifest.json").read_bytes())["targets"][f"darwin/{arch}"]
    receipt["packageIdentity"] = json.loads(manifest.read_bytes())["packageIdentity"]
    receipt["sourceManifestSha256"] = digest(manifest)
    receipt["node"].update(archive=target["archive"], archiveSha256=target["archiveSha256"])
    record = {"path": relative, "bytes": len(data), "sha256": digest(icon), "executable": False}
    receipt["files"].append(record)

    def save():
        write(receipt_path, (json.dumps(receipt, indent=2) + "\n").encode())

    save()
    check_producer(app, dmg, output, arch)
    MODULE.verify_receipt(dmg, output, version="1.3.0", arch=arch)
    document = json.loads(output.read_bytes())
    item, = [row for row in document["components"] if row["name"] == icon.relative_to(app).as_posix()]
    assert item["hashes"] == [{"alg": "SHA-256", "content": digest(source)}]
    assert item["properties"][-1] == {"name": "rel.ai.executable", "value": "false"}
    item["properties"][-1]["value"] = "true"
    write(output, json.dumps(document).encode())
    reject(lambda: MODULE.verify_receipt(dmg, output, version="1.3.0", arch=arch), "Chromium")

    # A matching service receipt alone must never authorize different bytes,
    # an executable file, a different path, or an unowned icon.
    rejected = output.parent / "rejected" / output.name

    def denied(reason):
        save()
        reject(lambda: check_producer(app, dmg, rejected, arch), reason)
        assert not rejected.exists()

    icon.chmod(0o755)
    record["executable"] = True
    denied("Chromium")
    icon.chmod(0o644)
    record["executable"] = False
    write(icon, data[:-1] + bytes([data[-1] ^ 1]))
    record["sha256"] = digest(icon)
    denied("Chromium")
    write(icon, data)
    record["sha256"] = digest(icon)
    other = icon.with_name("helper.png")
    icon.rename(other)
    record["path"] = other.relative_to(service).as_posix()
    denied("Chromium")
    other.rename(icon)
    receipt["files"].pop()
    denied("unrecorded")


def exercise_owner_health_probe_diagnostic():
    spec = importlib.util.spec_from_file_location(
        "native_macos_driver", ROOT / "scripts/verify-installed-native-desktop-macos.py")
    driver = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(driver)
    setup = b"Failed to setup app: error encountered during setup hook: "
    health = setup + b"HTTP service health check failed\n"
    marker = b"RELAI_MACOS_SERVICE_OWNER_HEALTH_PROBE="
    secret = b"private-fixture-header"
    with tempfile.TemporaryDirectory(prefix="relai-macos-owner-probe-") as name:
        log = Path(name) / "desktop.log"
        for label in ("not-probed", "health", "unauthenticated-mcp", "authenticated-mcp"):
            log.write_bytes(secret + b"\n" + marker + label.encode("ascii") + b"\n" + health)
            assert driver.classify_desktop_setup(log) == ("owner-health-check-failed", label, None)
            try:
                driver.report_service_startup_evidence(
                    SimpleNamespace(poll=lambda: 101), bundled_observed=True,
                    authenticated_ready=False, category="bundled-process-not-health-ready",
                    phase="candidate-saved-profile", last_health="no-http-response", desktop_log=log)
            except SystemExit as error:
                assert str(error).endswith(f"desktop-setup=owner-health-check-failed owner-health-probe={label}")
                assert secret.decode() not in str(error)
            else:
                raise AssertionError("Owner health startup failure did not fail closed.")

        # New owner detail must come from a single exact bounded record.
        for outcome in ("connect-refused", "connect-timeout", "read-timeout", "response-eof",
                        "status-unparsed", "unexpected-status"):
            evidence = marker + b"health last-outcome=" + outcome.encode("ascii") + b"\n"
            log.write_bytes(secret + b"\n" + evidence + health)
            assert driver.classify_desktop_setup(log) == ("owner-health-check-failed", "health", outcome)
            try:
                driver.report_service_startup_evidence(
                    SimpleNamespace(poll=lambda: 101), bundled_observed=True,
                    authenticated_ready=False, category="bundled-process-not-health-ready",
                    phase="candidate-saved-profile", last_health="no-http-response", desktop_log=log)
            except SystemExit as error:
                assert str(error).endswith(f"owner-health-probe=health owner-health-last-outcome={outcome}")
                assert secret.decode() not in str(error)
            else:
                raise AssertionError("Owner HTTP diagnostics did not fail closed.")
        for bad in (evidence + evidence, marker + b"health last-outcome=" + secret + b"\n",
                    marker + b"health last-outcome=read-timeout " + secret + b"\n"):
            log.write_bytes(health + bad)
            assert driver.classify_desktop_setup(log) == ("owner-health-check-failed", None, None)

        valid = marker + b"health\n"
        for log_bytes in (
            health, health + marker + secret + b"\n", health + valid + valid,
            health + b"not-a-line " + valid, health + marker + b"health\r\n",
        ):
            log.write_bytes(log_bytes)
            assert driver.classify_desktop_setup(log) == ("owner-health-check-failed", None, None)
        for log_bytes in (health + valid[:-1], valid + health + health, valid + health + b"x" * (16 * 1024)):
            log.write_bytes(log_bytes)
            assert driver.classify_desktop_setup(log) == ("unknown", None, None)
        log.write_bytes(valid + setup + b"HTTP service exited before becoming ready\n")
        assert driver.classify_desktop_setup(log) == ("child-exited-before-ready", None, None)


def exercise_pristine_start_wait():
    spec = importlib.util.spec_from_file_location(
        "native_macos_driver", ROOT / "scripts/verify-installed-native-desktop-macos.py")
    driver = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(driver)
    supervisor = (ROOT / "crates/relai-mcp/src/desktop_service.rs").read_text()
    assert "const READY_TIMEOUT: Duration = Duration::from_secs(60);" in supervisor
    assert "const HEALTH_TIMEOUT: Duration = Duration::from_secs(3);" in supervisor
    assert driver.PRISTINE_SERVICE_TIMEOUT == 60 + 3 + 1

    def observe(*, profile_at=None, pair=None, child_exit=None, expected=None):
        with tempfile.TemporaryDirectory(prefix="relai-mac-pristine-wait-") as name:
            profile = Path(name) / "connection.json"
            config, credentials = profile.with_name("config.json"), profile.with_name(".env")
            now = 0.0

            def sleep(seconds):
                nonlocal now
                now = round(now + seconds, 6)
                if pair and now == 1:
                    write(config, b"private synthetic data")
                    config.chmod(0o600)
                    if pair == "regular":
                        write(credentials, b"private fixture bearer")
                        credentials.chmod(0o600)
                    elif pair == "linked":
                        credentials.symlink_to(config)
                if now == profile_at:
                    write(profile, b"synthetic profile")

            child = SimpleNamespace(pid=4321, poll=lambda: 11 if child_exit == now else None)
            with patch.object(driver.time, "monotonic", side_effect=lambda: now), \
                    patch.object(driver.time, "sleep", side_effect=sleep), \
                    patch.object(driver, "owned_service_children", return_value=[1234]) as observe_children:
                try:
                    driver.wait_for_pristine_connector_profile(child, config, credentials, profile, None, None)
                except SystemExit as error:
                    assert expected is not None and str(error).endswith(expected)
                    assert name not in str(error) and "private fixture bearer" not in str(error)
                else:
                    assert expected is None
                assert observe_children.call_count == int(bool(expected and "bundled-process-observed" in expected))
                return now

    # The former unconditional 25-second deadline could kill a healthy
    # accepted Start while the Rust supervisor still waits for its child.
    assert observe(pair="regular", profile_at=37) == 37
    assert observe(expected="desktop-alive initial-pair-not-observed bundled-process-not-probed") == 25
    assert observe(pair="partial",
                   expected="desktop-alive initial-pair-not-observed bundled-process-not-probed") == 25
    assert observe(pair="linked",
                   expected="desktop-alive initial-pair-not-observed bundled-process-not-probed") == 25
    assert observe(pair="regular", child_exit=3,
                   expected="desktop-exited initial-pair-observed bundled-process-not-probed") == 3
    assert observe(pair="regular",
                   expected="desktop-alive initial-pair-observed bundled-process-observed") == 65


def exercise_queue_client_failure_diagnostic():
    spec = importlib.util.spec_from_file_location(
        "native_macos_driver", ROOT / "scripts/verify-installed-native-desktop-macos.py")
    driver = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(driver)
    classify = driver.classify_queue_client_failure
    prefix = driver.QUEUE_CLIENT_PREFIX
    exact = prefix + "held-independent:deadline\n"
    assert classify(exact) == "held-independent:deadline"
    assert classify("private fixture output\n" + prefix + "held-diagnostics:assertion\n") == "held-diagnostics:assertion"
    assert classify(prefix + "queue-cancel-drain:other\n") == "queue-cancel-drain:other"
    assert classify(prefix + "independent-ready:deadline\n") == "independent-ready:deadline"
    for bad in (None, b"", "", exact[:-1], exact + exact, " " + exact,
                exact.replace("deadline", "private"), exact.replace("held-independent", "private/path"),
                exact.replace("\n", "\r\n"), exact + "a" * 4096, exact + prefix + "private"):
        assert classify(bad) == "unreported:other"


INVALID_SEALS = (
    "Identifier=com.relai.candidate\nSignature=adhoc\n",
    "Identifier=com.relai.mcp.native.candidate\nSignature=adhoc\n",
    "Identifier=com.relai.mcp\nSignature=adhoc-extra\n",
    "Identifier=com.relai.mcp\nIdentifier=com.relai.other\nSignature=adhoc\n",
    "Identifier=com.relai.mcp\nSignature=adhoc\nSignature=adhoc\n",
    "Identifier=com.relai.mcp\nSignature=adhoc\nAuthority=Other\n",
    "Identifier=com.relai.mcp\nSignature size=123\n",
)


def exercise_release_seal_and_export():
    spec = importlib.util.spec_from_file_location(
        "native_macos_driver", ROOT / "scripts/verify-installed-native-desktop-macos.py")
    driver = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(driver)
    details = SimpleNamespace(stdout="", stderr="Identifier=com.relai.mcp\nSignature=adhoc\nTeamIdentifier=not set\n")
    with patch.object(driver, "run", return_value=details):
        driver.verify_release_seal("fixture.app")
        for seal in INVALID_SEALS:
            details.stderr = seal
            try:
                driver.verify_release_seal("fixture.app")
            except SystemExit as error:
                assert "stock identifier" in str(error)
            else:
                raise AssertionError("An incorrect native macOS seal was accepted.")

    with tempfile.TemporaryDirectory() as root:
        work = Path(root).resolve()
        with driver.release_input_workspace(work, "verified-") as private:
            image = private / "Rel.AI-MCP-1.3.0-mac-arm64.dmg"
            output = work / image.name
            content = b"tested DMG"
            image.write_bytes(content)
            receipt = (image.name, "desktop", "mcp", "binding", digest(image))
            copy = shutil.copyfile

            def changed_copy(source, destination, **options):
                copy(source, destination, **options)
                destination.write_bytes(b"edited DMG")

            def denied(stage):
                try:
                    driver.export_verified_dmg(work, private, receipt, output)
                except SystemExit as error:
                    assert stage in str(error)
                else:
                    raise AssertionError("Changed macOS release bytes were exported.")
                assert not os.path.lexists(output)

            image.write_bytes(b"edited DMG")
            denied("before export")
            image.write_bytes(content)
            with patch.object(shutil, "copyfile", side_effect=changed_copy):
                denied("during export")
            sentinel = work / "existing"
            sentinel.write_bytes(b"unchanged")
            output.symlink_to(sentinel)
            try:
                driver.export_verified_dmg(work, private, receipt, output)
            except FileExistsError:
                assert output.is_symlink() and sentinel.read_bytes() == b"unchanged"
            else:
                raise AssertionError("A pre-existing macOS export was overwritten.")
            output.unlink()
            driver.export_verified_dmg(work, private, receipt, output)
            assert not output.samefile(image) and output.stat().st_nlink == 1
        assert output.read_bytes() == content and digest(output) == receipt[4]


def exercise_release_input_cleanup():
    spec = importlib.util.spec_from_file_location(
        "native_macos_driver", ROOT / "scripts/verify-installed-native-desktop-macos.py")
    driver = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(driver)
    real_rmdir, real_stat = os.rmdir, os.stat

    for case in ("normal", "late-file", "symlink", "directory", "hardlink", "wrong-owner",
                 "wrong-device", "root-swap", "missing-root", "persistent", "too-many", "nested",
                 "different-error", "mount-failed", "body-not-empty"):
        with tempfile.TemporaryDirectory(prefix="relai-mac-cleanup-") as base:
            parent = Path(base).resolve()
            sentinel = parent / "outside"
            sentinel.write_bytes(b"unchanged")
            outer = []
            root = None

            def remove(path, *, dir_fd=None):
                if os.fspath(path) == str(root):
                    outer.append("original")
                    if case in ("late-file", "wrong-owner", "wrong-device", "persistent"):
                        (root / "late").write_bytes(b"fixture")
                    elif case == "symlink":
                        (root / "late").symlink_to(sentinel)
                    elif case == "directory":
                        (root / "late").mkdir()
                    elif case == "hardlink":
                        os.link(sentinel, root / "late")
                    elif case == "root-swap":
                        root.rename(parent / "original-root")
                        root.mkdir(mode=0o700)
                        (root / "late").write_bytes(b"replacement")
                    elif case == "missing-root":
                        real_rmdir(path, dir_fd=dir_fd)
                        raise OSError(errno.ENOTEMPTY, "synthetic missing root", path)
                    elif case == "different-error":
                        raise OSError(errno.EBUSY, "synthetic busy root", path)
                    elif case == "too-many":
                        for i in range(17):
                            (root / ("late-" + str(i))).touch()
                elif dir_fd is not None and path == root.name:
                    outer.append("retry")
                    if case == "persistent":
                        (root / "later").touch()
                elif case == "nested" and os.path.basename(path) == "nested":
                    (root / "nested" / "late").touch()
                return real_rmdir(path, dir_fd=dir_fd)

            def observed_stat(path, *args, **kwargs):
                result = real_stat(path, *args, **kwargs)
                if path == "late" and kwargs.get("dir_fd") is not None and case in ("wrong-owner", "wrong-device"):
                    fields = list(result)
                    fields[4 if case == "wrong-owner" else 2] += 1
                    return os.stat_result(fields)
                return result

            try:
                with patch.object(os, "rmdir", remove), patch.object(os, "stat", observed_stat):
                    with driver.release_input_workspace(parent, "fixture-") as root:
                        (root / "existing").write_bytes(b"ordinary earlier file")
                        if case == "nested":
                            (root / "nested").mkdir()
                        if case == "mount-failed":
                            raise driver.subprocess.CalledProcessError(1, ["/usr/bin/hdiutil", "detach"])
                        if case == "body-not-empty":
                            raise OSError(errno.ENOTEMPTY, "synthetic body failure", root)
            except driver.subprocess.CalledProcessError as error:
                assert case == "mount-failed" and error.cmd[-1] == "detach"
                assert outer == ["original"] and not os.path.lexists(root)
            except OSError as error:
                if case == "nested":
                    assert error.errno == errno.ENOTEMPTY and outer == [] and (root / "nested" / "late").is_file()
                elif case == "different-error":
                    assert error.errno == errno.EBUSY and outer == ["original"]
                else:
                    assert case == "body-not-empty" and error.errno == errno.ENOTEMPTY
                    assert outer == ["original"] and not os.path.lexists(root)
            except SystemExit as error:
                assert case in ("symlink", "directory", "hardlink", "wrong-owner", "wrong-device",
                                "root-swap", "missing-root", "persistent", "too-many")
                assert "private macOS release-input cleanup" in str(error)
                assert os.path.lexists(root) == (case != "missing-root")
                if case == "persistent":
                    assert outer == ["original", "retry"] and (root / "later").is_file()
                else:
                    assert outer == ["original"]
                if case == "root-swap":
                    assert (root / "late").read_bytes() == b"replacement"
                    assert (parent / "original-root").is_dir()
            else:
                assert case in ("normal", "late-file")
                assert outer == (["original"] if case == "normal" else ["original", "retry"])
                assert not os.path.lexists(root)
            assert sentinel.read_bytes() == b"unchanged"


def exercise_hdiutil_failure_diagnostic():
    spec = importlib.util.spec_from_file_location(
        "native_macos_driver", ROOT / "scripts/verify-installed-native-desktop-macos.py")
    driver = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(driver)
    tool = "/usr/bin/hdiutil"
    secret = "/private/tmp/must-not-appear.dmg"
    expected = "macOS candidate tool hdiutil failed (mode=package, phase=create, exit 1, reason={})."
    busy = "hdiutil: create failed - Resource busy\n"
    for message, reason in (
        (busy, "resource-busy"),
        ("hdiutil: create: returning 49168\n" + busy, "resource-busy"),
        ("hdiutil: create failed - No child processes\n", "no-child-processes"),
        ("hdiutil: create failed - No space left on device\n", "no-space"),
        (busy[:-1], "unknown"),
        (busy + "incomplete", "unknown"),
        (busy.replace("\n", "\r\n"), "unknown"),
        (busy + busy, "unknown"),
        (busy + f"hdiutil: create failed - {secret}\n", "unknown"),
        (f"hdiutil: create failed - {secret}\n", "unknown"),
        (f"'{busy[:-1]}'\n", "unknown"),
        (busy + secret + " " * 4096 + "\n", "unknown"),
        ("invalid \N{BLACK STAR}\n" + busy, "unknown"),
        (None, "unknown"),
    ):
        error = driver.subprocess.CalledProcessError(1, [tool, "create", secret], stderr=message)
        assert driver.hdiutil_failure_message(error, "package") == expected.format(reason)
    for arg, phase in (("verify", "verify"), ("attach", "attach"), ("detach", "detach"), (secret, "unknown")):
        error = driver.subprocess.CalledProcessError(1, [tool, arg, secret], stderr=busy + secret + "\n")
        assert driver.hdiutil_failure_message(error, "installed-smoke") == (
            f"macOS candidate tool hdiutil failed (mode=installed-smoke, phase={phase}, exit 1).")


def exercise_service_state_diagnostic():
    spec = importlib.util.spec_from_file_location(
        "native_macos_driver", ROOT / "scripts/verify-installed-native-desktop-macos.py")
    driver = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(driver)
    node_path = Path("/synthetic/private-node")
    entry_path = Path("/synthetic/private-entry")
    node = SimpleNamespace(resolve=lambda **_: node_path)
    entry = SimpleNamespace(resolve=lambda **_: entry_path)
    command = f"{node_path} {entry_path} --no-profile-write"
    token = "synthetic-private-bearer"
    change = "The installed service changed during state verification. "
    evidence = change + "RELAI_MACOS_INSTALLED_SERVICE_STATE_EVIDENCE="
    for pids, images, commands, expected in (
        ([10, 12], {10: node_path, 12: entry_path}, {10: command}, None),
        ([], {}, {}, evidence + "expected-not-enumerated matches-none"),
        ([10], {10: None}, {}, evidence + "expected-image-unavailable matches-none"),
        ([10], {10: entry_path}, {}, evidence + "expected-image-mismatch matches-none"),
        ([10], {10: node_path}, {10: ""}, evidence + "expected-command-unavailable matches-none"),
        ([10], {10: node_path}, {10: token}, evidence + "expected-command-mismatch matches-none"),
        ([11], {11: node_path}, {11: command}, evidence + "expected-not-enumerated matches-different"),
        ([10, 11], {10: node_path, 11: node_path}, {10: command, 11: command},
         evidence + "expected-matched matches-multiple"),
        ([10], {10: node_path}, {10: f"{command} --allow-no-auth"},
         evidence + "expected-command-mismatch matches-none"),
        ([10], {10: node_path}, {10: f"{node_path} {entry_path}"},
         "The installed native service was not started with its existing no-profile-write restriction."),
        ([10], {10: node_path}, {10: f"{node_path} {entry_path} {token} --no-profile-write"},
         "The installed service exposed the synthetic bearer in its command line."),
    ):
        output = io.StringIO()
        with redirect_stdout(output), patch.object(driver, "direct_children", return_value=pids) as enumerate_children, \
                patch.object(driver, "process_image", side_effect=images.__getitem__) as sample_image, \
                patch.object(driver, "process_command", side_effect=commands.__getitem__) as sample_command:
            try:
                assert driver.owned_service_children(2, node, entry, forbidden=token, expected_pid=10) == [10]
            except SystemExit as error:
                assert expected is not None and str(error) == expected
            else:
                assert expected is None
            assert output.getvalue() == ""
            enumerate_children.assert_called_once_with(2)
            assert sample_image.call_count == len(pids)
            assert sample_command.call_count == len(commands)


def exercise_native_inputs(arch):
    # Execute the same pre-seal driver used by both ordinary and candidate
    # packages. These minimal Mach-O headers are data only, never executed.
    spec = importlib.util.spec_from_file_location(
        "native_macos_driver", ROOT / "scripts/verify-installed-native-desktop-macos.py")
    driver = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(driver)
    machine = "arm64" if arch == "arm64" else "x86_64"
    cpu = 0x0100000c if arch == "arm64" else 0x01000007
    header = b"\xcf\xfa\xed\xfe" + cpu.to_bytes(4, "little") + bytes(4) + (2).to_bytes(4, "little") + bytes(16)
    with tempfile.TemporaryDirectory(prefix="relai-mac-inputs-") as temp, \
            patch.object(driver.platform, "machine", return_value=machine):
        root = Path(temp).resolve(strict=True)
        for target in ("package", "release"):
            built = root / f"relai-native-macos-{target}-target" / "release"
            desktop, helper = built / "relai-desktop", built / "relai-mcp"
            write(desktop, header + b"desktop input", executable=True)
            write(helper, header + b"helper input", executable=True)
            hashes = digest(desktop), digest(helper)
            work = root / f"private-{target}"
            work.mkdir(mode=0o700)
            stdout = io.StringIO()
            with redirect_stdout(stdout):
                driver.stage_native_inputs(work, desktop, helper, *hashes)
            assert stdout.getvalue() == (f"RELAI_MACOS_NATIVE_PAYLOAD_STAGED=rust arch={arch} "
                                         f"desktop={hashes[0]} mcp={hashes[1]} notices=3\n")
            app = work / "image" / MODULE.APP_NAME
            expected = {driver.APP_BINARY: desktop, driver.MCP_BINARY: helper}
            expected.update({Path("Contents/Resources") / name: ROOT / name for name in driver.LEGAL})
            assert {p.relative_to(app) for p in app.rglob("*") if p.is_file()} == set(expected)
            for name, original in expected.items():
                path = app / name
                assert not path.is_symlink() and not original.samefile(path)
                assert path.stat().st_mode & 0o777 == original.stat().st_mode & 0o777
                assert digest(path) == digest(original)

            def denied(directory, *, wrong_hash=False):
                marker = io.StringIO()
                try:
                    with redirect_stdout(marker):
                        driver.stage_native_inputs(directory, desktop, helper, hashes[0],
                                                   "0" * 64 if wrong_hash else hashes[1])
                except driver.subprocess.CalledProcessError:
                    assert marker.getvalue() == ""
                    return
                raise AssertionError("Invalid macOS staging inputs were accepted.")

            denied(work)
            assert digest(app / driver.APP_BINARY) == hashes[0]
            assert digest(app / driver.MCP_BINARY) == hashes[1]
            bad_digest = root / f"wrong-digest-{target}"
            bad_digest.mkdir(mode=0o700)
            denied(bad_digest, wrong_hash=True)
            swapped = root / f"linked-{target}"
            swapped.mkdir(mode=0o700)
            (swapped / "image").symlink_to(work / "image", target_is_directory=True)
            denied(swapped)
            assert (digest(desktop), digest(helper)) == hashes
            assert digest(app / driver.MCP_BINARY) == hashes[1]

        wrong_arch = root / "wrong-arch"
        wrong_arch.mkdir(mode=0o700)
        with patch.object(driver.platform, "machine", return_value="x86_64" if arch == "arm64" else "arm64"):
            denied(wrong_arch)
        linked = root / "linked-source"
        linked.mkdir(mode=0o700)
        real_helper = helper.with_suffix(".backup")
        helper.rename(real_helper)
        helper.symlink_to(real_helper)
        denied(linked)
        assert digest(real_helper) == hashes[1]


def exercise_workspace_queue():
    """Mutated bytes must fail even with fresh file rows; this is not a launch witness."""
    spec = importlib.util.spec_from_file_location(
        "native_macos_driver", ROOT / "scripts/verify-installed-native-desktop-macos.py")
    driver = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(driver)
    with tempfile.TemporaryDirectory(prefix="relai-mac-queue-") as name:
        service = Path(name).resolve()
        owner, asset = service / driver.QUEUE_OWNER, service / driver.QUEUE_WASM
        stock = (ROOT / driver.QUEUE_OWNER).read_bytes()
        write(owner, stock)
        for path in ("src/workspaceOperationQueue.js", "src/nativeWorkspaceQueueState.js",
                     "src/bridge/packagedProjection.js"):
            write(service / path, (ROOT / path).read_bytes())

        def verify(release=True, duplicate=False):
            rows = [{"path": path.relative_to(service).as_posix(), "bytes": path.stat().st_size,
                     "sha256": digest(path), "executable": False}
                    for path in service.rglob("*") if path.is_file()]
            if duplicate:
                rows.append(next(row for row in rows if row["path"] == driver.QUEUE_WASM))
            return driver.verify_workspace_queue(service, {"files": rows}, release_input=release)

        def denied(**options):
            try:
                verify(**options)
            except SystemExit:
                return
            raise AssertionError("Mac service accepted the wrong workspace queue owner.")

        assert verify(release=False) is None
        wasm = b"\0asm\1\0\0\0\0\1\0"
        write(asset, wasm)
        denied(release=False)
        denied()
        registration = ("import { createWorkspaceQueueState as native } from './nativeWorkspaceQueueState.js';\n"
                        "export function createWorkspaceQueueState() { return native('" + digest(asset) + "'); }\n")
        write(owner, registration.encode())
        assert verify() == digest(asset)
        denied(duplicate=True)
        write(asset, wasm + b"\0\1\0")
        denied()
        write(asset, wasm)
        write(owner, registration.encode() + stock)
        denied()
        write(owner, registration.encode())
        write(service / "src/nativeWorkspaceQueueState.js", b"export * from './other.js';")
        denied()


def exercise_local_setup_owner():
    spec = importlib.util.spec_from_file_location(
        "native_macos_driver", ROOT / "scripts/verify-installed-native-desktop-macos.py")
    driver = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(driver)
    with tempfile.TemporaryDirectory(prefix="relai-mac-local-setup-") as name:
        service = Path(name).resolve()
        entry = service / driver.HTTP_CLI
        stock_entry = (ROOT / driver.HTTP_CLI).read_bytes()
        owners = {relative: (ROOT / relative).read_bytes() for relative in driver.NODE_LOCAL_SETUP_OWNERS}
        claim = service / driver.NODE_LOCAL_SETUP_CLAIM
        stock_claim = (ROOT / driver.NODE_LOCAL_SETUP_CLAIM).read_bytes()
        write(entry, stock_entry)
        write(claim, stock_claim)
        for relative, data in owners.items():
            write(service / relative, data)

        def receipt():
            return {"files": [{"path": path.relative_to(service).as_posix(), "bytes": path.stat().st_size,
                               "sha256": digest(path), "executable": False}
                              for path in service.rglob("*") if path.is_file()]}

        def denied(inventory, release_input):
            try:
                driver.verify_local_setup_owner(service, inventory, release_input=release_input)
            except SystemExit:
                return
            raise AssertionError("Mac service accepted mismatched local setup ownership.")

        old = receipt()
        driver.verify_local_setup_owner(service, old, release_input=False)
        denied(old, True)

        # Model the three retired spans without the packaging regex. An
        # inventory reissued over a tampered start/drain path must not pass.
        discarded = False
        selected = []
        for line in stock_entry.splitlines(keepends=True):
            marker = line.strip()
            if marker == b"// relai-package: legacy-local-setup begin":
                assert not discarded
                discarded = True
            elif marker == b"// relai-package: legacy-local-setup end":
                assert discarded
                discarded = False
            elif not discarded:
                selected.append(line)
        exact = b"".join(selected)
        assert not discarded and b"initializeLocal" not in exact
        assert b"startStandaloneHttpServer(" in exact and b"closeStandaloneWorkTransport()" in exact
        retired = [row for row in old["files"] if row["path"] in owners]
        assert len(retired) == len(owners)
        for relative in owners:
            (service / relative).unlink()
        write(entry, exact)
        current = receipt()
        driver.verify_local_setup_owner(service, current, release_input=True)
        denied(current, False)
        for owner_row in retired:
            relative = owner_row["path"]
            owner = service / relative
            denied({"files": current["files"] + [owner_row]}, True)
            write(owner, owners[relative])
            denied(receipt(), True)
            owner.unlink()
            owner.symlink_to(service / "missing")
            denied(current, True)
            owner.unlink()
        write(claim, stock_claim + b"\n// altered shared claim")
        denied(receipt(), True)
        write(claim, stock_claim)
        write(entry, exact.replace(b"closeStandaloneWorkTransport()", b"closeNoop()"))
        denied(receipt(), True)
        write(entry, exact)
        driver.verify_local_setup_owner(service, current, release_input=True)


def exercise_connector_publish_owner():
    spec = importlib.util.spec_from_file_location(
        "native_macos_driver", ROOT / "scripts/verify-installed-native-desktop-macos.py")
    driver = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(driver)
    with tempfile.TemporaryDirectory(prefix="relai-mac-connector-publish-") as name:
        service = Path(name).resolve()
        stocks = {filename: (ROOT / filename).read_bytes() for filename in driver.NODE_CONNECTOR_PUBLISH}

        def verify(release_input):
            rows = [{"path": relative, "bytes": (service / relative).stat().st_size,
                     "sha256": digest(service / relative), "executable": False} for relative in stocks]
            driver.verify_connector_publish_owner(service, {"files": rows}, release_input=release_input)

        def denied(release_input):
            try:
                verify(release_input)
            except SystemExit:
                return
            raise AssertionError("Mac inventory accepted incompatible connector publication ownership.")

        for relative, stock in stocks.items():
            write(service / relative, stock)
        verify(False)
        denied(True)
        selected = {}
        for relative, stock in stocks.items():
            # Model only the explicit source spans, not the stage regex.
            discarding = False
            lines = []
            for line in stock.splitlines(keepends=True):
                marker = line.strip()
                if marker == b"// relai-package: legacy-connection-publish begin":
                    assert not discarding
                    discarding = True
                elif marker == b"// relai-package: legacy-connection-publish end":
                    assert discarding
                    discarding = False
                elif not discarding:
                    lines.append(line)
            assert not discarding
            selected[relative] = b"".join(lines)
            assert b"readConnectionProfile" in selected[relative]
            assert b"writeConnectionProfile" not in selected[relative]
            assert b"writeLaunchEnv" not in selected[relative]
            write(service / relative, selected[relative])
        listener = "src/httpServer.ts"
        legacy_listener = selected[listener]
        denied(True)  # Both stock and publication-only trims still carry Electron.
        body = (
            b"function startHttpServer(options: HttpServerOptions = {}): RelaiHttpServer {\n"
            b"  return createHttpServer(options,false);\n"
            b"}\n\n"
        )
        old_export = b"export { resolveHttpRequestTimeoutMs, startHttpServer, startStandaloneHttpServer };\n"
        new_export = b"export { resolveHttpRequestTimeoutMs, startStandaloneHttpServer };\n"
        command = [
            driver.build_node(), "--input-type=module", "--eval",
            "import {readFileSync} from 'node:fs';"
            "import {trimMacElectronHttpEntry} from './scripts/node-runtime-utils.mjs';"
            "process.stdout.write(trimMacElectronHttpEntry(readFileSync(0,'utf8')));"
        ]
        def stage_listener(source):
            return driver.subprocess.run(command, input=source, cwd=ROOT,
                                         capture_output=True, check=False, timeout=10)

        staged = stage_listener(legacy_listener)
        expected_listener = legacy_listener.replace(body, b"", 1).replace(old_export, new_export, 1)
        assert staged.returncode == 0 and staged.stdout == expected_listener
        assert b"startStandaloneHttpServer(" in staged.stdout
        assert b"createHttpServer(options,true)" in staged.stdout
        for malformed in (legacy_listener + body, legacy_listener.replace(old_export, new_export)):
            refused = stage_listener(malformed)
            assert refused.returncode == 1 and not refused.stdout
        selected[listener] = staged.stdout
        write(service / listener, selected[listener])
        verify(True)
        denied(False)
        # The retired alternate entry remains forbidden with an honest receipt.
        write(service / listener, legacy_listener)
        denied(True)
        write(service / listener, selected[listener].replace(b"closeHttpServer(", b"changedClosedServer("))
        denied(True)
        write(service / listener, selected[listener])
        readers = "src/connectionProfile.js"
        assert b"clearConnectionState" not in selected[readers]
        assert b"generateToken" in selected[readers]
        # Reissuing an inventory for a selected module carrying the old
        # logout body still fails, even when its readers are unmodified.
        old_logout = stocks[readers].split(b"export function clearConnectionState()", 1)[1].split(
            b"// relai-package: legacy-connection-publish end", 1)[0]
        write(service / readers, selected[readers] + b"export function clearConnectionState()" + old_logout)
        denied(True)
        writer = next(line for line in stocks[readers].splitlines(keepends=True)
                      if line.startswith(b"export function writeLaunchEnv("))
        write(service / readers, selected[readers] + writer)
        denied(True)
        write(service / readers, selected[readers].replace(b"readLaunchEnv", b"changedLaunchEnv"))
        denied(True)
        write(service / readers, stocks[readers])
        denied(True)


def exercise_dashboard_bootstrap_owner():
    spec = importlib.util.spec_from_file_location(
        "native_macos_driver", ROOT / "scripts/verify-installed-native-desktop-macos.py")
    driver = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(driver)
    with tempfile.TemporaryDirectory(prefix="relai-mac-dashboard-bootstrap-") as name:
        service = Path(name).resolve()
        paths = ("src/http/auth.ts", "src/http/dashboardSessions.ts")
        stock = {relative: (ROOT / relative).read_bytes() for relative in paths}
        for relative in paths:
            write(service / relative, stock[relative])

        def verify(release_input):
            rows = [{"path": relative, "bytes": (service / relative).stat().st_size,
                     "sha256": digest(service / relative), "executable": False} for relative in paths]
            driver.verify_dashboard_bootstrap_owner(service, {"files": rows}, release_input=release_input)

        def denied(release_input):
            try:
                verify(release_input)
            except SystemExit:
                return
            raise AssertionError("Mac inventory accepted incompatible dashboard bootstrap ownership.")

        verify(False)
        denied(True)
        command = [
            driver.build_node(), "--input-type=module", "--eval",
            "import {retireMacElectronDashboardBootstrap} from './scripts/node-runtime-utils.mjs';"
            "await retireMacElectronDashboardBootstrap(process.argv[1],process.argv[2]);", service, ROOT
        ]
        state = service / paths[1]
        state.write_bytes(stock[paths[1]] + b" ")
        refusal = driver.subprocess.run(command, cwd=ROOT, capture_output=True, check=False, timeout=10)
        assert refusal.returncode == 1 and b"expected exact stock dashboard resources" in refusal.stderr
        assert (service / paths[0]).read_bytes() == stock[paths[0]]
        state.write_bytes(stock[paths[1]])
        driver.run(*command, cwd=ROOT, timeout=10)
        verify(True)
        denied(False)
        for relative in paths:
            file = service / relative
            reduced = file.read_bytes()
            file.write_bytes(stock[relative])
            denied(True)  # Correct hashes for a reintroduced Electron file cannot qualify.
            file.write_bytes(reduced)

        (service / "node_modules").symlink_to(ROOT / "node_modules", target_is_directory=True)
        script = r"""
import assert from 'node:assert/strict';
const {isDashboardAuthorized} = await import('./src/http/auth.ts');
const {clearDashboardSessions} = await import('./src/http/dashboardSessions.ts');
const options = {token:'synthetic-local-dashboard-token'};
let cookie;
const response = {setHeader(key, value) {assert.equal(key,'Set-Cookie'); cookie=value;}};
const auth = (path, current) => isDashboardAuthorized({headers:current?{cookie:current}:{}},
  new URL(path,'http://127.0.0.1'),options,response);
assert.equal(auth('/dashboard?token=wrong'),false);
assert.equal(auth('/dashboard?bootstrap=retired&token='+options.token),false);
assert.equal(cookie,undefined);
assert.equal(auth('/api/dashboard/v10?token='+options.token),false);
assert.equal(auth('/dashboard?token='+options.token),true);
assert.match(cookie,/^relai_dashboard_session=[^;]+; HttpOnly; SameSite=Strict; Path=\/; Max-Age=43200$/);
const session = cookie.split(';')[0];
assert.equal(auth('/api/dashboard/v10',session),true);
clearDashboardSessions();
assert.equal(auth('/api/dashboard/v10',session),false);
"""
        driver.run(driver.build_node(), "--input-type=module", "--eval", script, cwd=service, timeout=10)


def exercise_dashboard_tool_catalog():
    spec = importlib.util.spec_from_file_location(
        "native_macos_driver", ROOT / "scripts/verify-installed-native-desktop-macos.py")
    driver = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(driver)
    token = "a" * 64
    cookie = "relai_dashboard_session=" + "b" * 43
    expected = b'[{"name":"one"},{"name":"two"}]'

    class Connection:
        def __init__(self, host, port, timeout):
            assert host == "127.0.0.1" and timeout == 5

        def request(self, method, path, headers):
            assert method == "GET"
            admitted = headers.get("Cookie") == cookie
            self.login = path == "/dashboard?token=" + token
            self.status = 200 if self.login or admitted or (path == "/api/tools" and allow_anonymous) else 401
            if path == "/api/tools" and admitted:
                calls.append(path)

        def getresponse(self):
            return self

        def read(self, limit):
            assert limit == driver.MAX_PUBLIC_CATALOG_JSON + 2
            return body[:limit]

        def getheader(self, key):
            assert key == "Set-Cookie"
            return cookie + "; HttpOnly; SameSite=Strict; Path=/; Max-Age=43200" if self.login else None

        def close(self):
            pass

    with patch.object(driver, "HTTPConnection", Connection):
        for body, allow_anonymous, accepted in [
            (expected + b"\n", False, True), (expected + b"\n", True, False),
            (b'[{"name":"two"},{"name":"one"}]\n', False, False),
            (expected + b"\nx", False, False), (b"[]\n", False, False)
        ]:
            calls = []
            try:
                driver.prove_owned_dashboard_browser_session(token, expected)
            except SystemExit:
                assert not accepted
            else:
                assert accepted and calls == ["/api/tools"]


def exercise_mutation_health():
    """Inventory tamper and one-shot launch controls for the installed health proof."""
    spec = importlib.util.spec_from_file_location(
        "native_macos_driver", ROOT / "scripts/verify-installed-native-desktop-macos.py")
    driver = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(driver)
    with tempfile.TemporaryDirectory(prefix="relai-mac-independent-go-") as name:
        root = Path(name).resolve()
        write(root / "package.json", b'{"type":"module"}')
        write(root / "src/config.js", b"""
import {writeFileSync} from 'node:fs';
export function readConfig() {
  writeFileSync('config-observed','yes',{flag:'wx'});
  return {stateDir:process.argv[2]};
}
""")
        write(root / "src/productUx.js", b"""
export const doctorFix = () => { throw Error('Not an active observation.'); };
export function healthMonitorIndependent() {
  return {ok:false,findings:[{code:'workspace_mutation_blocked',workspace:'MacQueueProof',
    mutationBlock:{code:'WORKSPACE_MUTATION_TERMINATION_UNCERTAIN'}}]};
}
""")
        for go, allowed in (("", False), ("observe\nx", False), ("observe\n", True)):
            result = subprocess.run(
                [driver.build_node(), "--input-type=module", "--eval", driver.MUTATION_HEALTH_INDEPENDENT,
                 "active", root], cwd=root, env={"HOME": str(root)}, input=go,
                capture_output=True, text=True, timeout=10)
            assert result.returncode == (0 if allowed else 1)
            assert result.stdout == "independent-ready\n" + ("independent-recovery" if allowed else "")
            assert (root / "config-observed").exists() == allowed

    with tempfile.TemporaryDirectory(prefix="relai-mac-mutation-health-") as name:
        service = Path(name).resolve()
        owner = service / driver.MUTATION_HEALTH_OWNER
        asset = service / driver.MUTATION_HEALTH_WASM
        stock = (ROOT / driver.MUTATION_HEALTH_OWNER).read_bytes()
        write(owner, stock)
        for relative in driver.MUTATION_HEALTH_HOST:
            write(service / relative, (ROOT / relative).read_bytes())

        def verify(*, release=True, duplicate=False):
            rows = [{"path": path.relative_to(service).as_posix(), "bytes": path.stat().st_size,
                     "sha256": digest(path), "executable": False}
                    for path in service.rglob("*") if path.is_file()]
            if duplicate:
                rows.append(next(row for row in rows if row["path"] == driver.MUTATION_HEALTH_WASM))
            return driver.verify_mutation_health(service, {"files": rows}, release_input=release)

        def denied(operation, reason):
            try:
                operation()
            except SystemExit as error:
                assert reason in str(error)
                return
            raise AssertionError("Mac service accepted the wrong mutation health owner.")

        # Candidate still carries the stock classifier, even though both
        # desktop-runtime roles already build the common diagnostics asset.
        wasm = b"\0asm\1\0\0\0\0\1\0"
        write(asset, wasm)
        assert verify(release=False) is None
        denied(verify, "digest-bound Rust mutation health")
        declaration = driver.mutation_health_declaration(digest(asset))
        write(owner, declaration)
        assert verify() == digest(asset)
        denied(lambda: verify(release=False), "remain unselected")
        denied(lambda: verify(duplicate=True), "sole receipt entry")
        write(owner, declaration + stock)
        denied(verify, "digest-bound Rust mutation health")
        write(owner, declaration)
        write(asset, wasm + b"\0\1\0")
        denied(verify, "digest-bound Rust mutation health")
        write(asset, wasm)
        target = service / driver.MUTATION_HEALTH_HOST[0]
        write(target, b"export const changed = true;")
        denied(verify, "changed the mutation health observation")


def exercise_desktop_bridges():
    spec = importlib.util.spec_from_file_location(
        "native_macos_driver", ROOT / "scripts/verify-installed-native-desktop-macos.py")
    driver = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(driver)
    with tempfile.TemporaryDirectory(prefix="relai-mac-bridges-") as name:
        service = Path(name).resolve()
        bridges = (
            (driver.DESKTOP_GIT_BRIDGE, "Git bridge"),
            (driver.DESKTOP_PROJECT_BRIDGE, "Projects bridge"),
            (driver.ELECTRON_IPC_CONTRACT, "IPC registry"),
            (driver.ELECTRON_DESKTOP_OPERATIONS, "operations adapter"),
            *((relative, "Windows-only Computer helper") for relative in driver.MAC_WINDOWS_COMPUTER_HELPERS),
        )
        stock = {"files": []}
        omitted = {"files": []}
        def row(relative):
            target = service / relative
            return {"path": relative, "bytes": target.stat().st_size, "sha256": digest(target), "executable": False}

        registrations = (driver.CORE_BARREL, driver.CORE_PACKAGE, driver.DESKTOP_DISPATCH)
        for relative in [*(path for path, _ in bridges), *registrations]:
            write(service / relative, (ROOT / relative).read_bytes())
            stock["files"].append(row(relative))
        verify = driver.verify_desktop_bridges

        def denied(receipt, role, *, release_input=True):
            try:
                verify(service, receipt, release_input=release_input)
            except SystemExit as error:
                expected = (f"omit the legacy desktop {role}" if release_input
                            else f"changed the legacy desktop {role}")
                assert expected in str(error)
            else:
                raise AssertionError(f"The Mac package accepted invalid {role} bridge custody.")

        verify(service, stock, release_input=False)
        registry = service / driver.ELECTRON_IPC_CONTRACT
        registry.unlink()
        denied(stock, "IPC registry", release_input=False)
        write(registry, (ROOT / driver.ELECTRON_IPC_CONTRACT).read_bytes())
        denied(stock, "Git bridge")
        denied(omitted, "Git bridge")
        # Exercise the actual package transform on a disposable complete
        # input, without running Cargo, staging Node, or launching a service.
        command = [driver.build_node(), "--input-type=module", "--eval",
                   "import {retireMacElectronDesktopOperations} from './scripts/node-runtime-utils.mjs';"
                   "await retireMacElectronDesktopOperations(process.argv[1],process.argv[2]);", service, ROOT]
        adapter = service / driver.ELECTRON_DESKTOP_OPERATIONS
        barrel = service / driver.CORE_BARREL
        metadata = service / driver.CORE_PACKAGE
        source_adapter, source_barrel, source_metadata = (path.read_bytes() for path in (adapter, barrel, metadata))
        metadata.write_bytes(source_metadata + b" ")
        refusal = driver.subprocess.run(command, cwd=ROOT, capture_output=True, check=False, timeout=10)
        assert refusal.returncode == 1 and b"expected exact Mac desktop adapter and registration inputs" in refusal.stderr
        assert (adapter.read_bytes(), barrel.read_bytes(), metadata.read_bytes()) == (
            source_adapter, source_barrel, source_metadata + b" ")
        metadata.write_bytes(source_metadata)
        dispatcher = service / driver.DESKTOP_DISPATCH
        original = dispatcher.read_bytes()
        dispatcher.write_bytes(original + b" ")
        refusal = driver.subprocess.run(command, cwd=ROOT, capture_output=True, check=False, timeout=10)
        assert refusal.returncode == 1 and b"expected exact Mac desktop adapter and registration inputs" in refusal.stderr
        assert (adapter.read_bytes(), barrel.read_bytes(), metadata.read_bytes()) == (
            source_adapter, source_barrel, source_metadata)
        dispatcher.write_bytes(original)
        driver.run(*command, cwd=ROOT, timeout=10)
        assert not adapter.exists()
        assert (ROOT / driver.DESKTOP_DISPATCH).read_bytes() == original
        native = dispatcher.read_bytes()
        # The stock Windows effect owner must not change the stripped bytes
        # pinned independently by the signed release-input verifier.
        assert digest(dispatcher) == driver.NATIVE_DISPATCH_SHA256
        for marker in (b"configureDesktopNativeBridge", b"nativeDesktopBridge", b"clipboard_read",
                       b"clipboard_write", b"normalizeClipboardText", b"assertDesktopClipboardSize",
                       b"owner?: { workspace:", b"const owner = {"):
            assert marker in original and marker not in native
        assert native.count(b"args, context, null") == 4
        assert (native.index(b"throwIfAborted") < native.index(b"assertComputerControlEnabled(config)")
                < native.index(b"Structured desktop operations require the Rel.AI desktop launcher."))
        write(service / "package.json", (ROOT / "package.json").read_bytes())
        driver.run(driver.build_node(), "--check", dispatcher, cwd=ROOT, timeout=10)
        assert (ROOT / driver.ELECTRON_DESKTOP_OPERATIONS).read_bytes() == source_adapter
        assert (ROOT / driver.CORE_BARREL).read_bytes() == source_barrel
        assert (ROOT / driver.CORE_PACKAGE).read_bytes() == source_metadata
        remove_helpers = [
            driver.build_node(), "--input-type=module", "--eval",
            "import {retireMacWindowsComputerAssets} from './scripts/node-runtime-utils.mjs';"
            "await retireMacWindowsComputerAssets(process.argv[1],process.argv[2]);", service, ROOT
        ]
        helpers = [service / relative for relative in driver.MAC_WINDOWS_COMPUTER_HELPERS]
        # A last-entry mismatch fails the preflight before any unlink.
        last = helpers[-1]
        original_helper = last.read_bytes()
        last.write_bytes(original_helper + b" ")
        refusal = driver.subprocess.run(remove_helpers, cwd=ROOT, capture_output=True, check=False, timeout=10)
        assert refusal.returncode == 1 and b"expected exact Windows-only Computer inputs" in refusal.stderr
        assert all(path.is_file() for path in helpers)
        last.write_bytes(original_helper)
        driver.run(*remove_helpers, cwd=ROOT, timeout=10)
        assert all(not path.exists() for path in helpers)
        for relative, _ in bridges:
            if relative != driver.ELECTRON_DESKTOP_OPERATIONS and relative not in driver.MAC_WINDOWS_COMPUTER_HELPERS:
                (service / relative).unlink()
        # Absence checks must independently reject a restored file with no receipt row.
        last.write_bytes(original_helper)
        try:
            verify(service, {"files": [row(relative) for relative in registrations]}, release_input=True)
        except SystemExit as error:
            assert "omit the legacy desktop Windows-only Computer helper" in str(error)
        else:
            raise AssertionError("Restored Windows helper was accepted without an inventory entry.")
        finally:
            last.unlink()
        for (_, role), old_row in zip(bridges, stock["files"][:len(bridges)], strict=True):
            denied({"files": [old_row]}, role)
        omitted["files"] = [row(relative) for relative in registrations]
        verify(service, omitted, release_input=True)
        # A receipt recomputed over reintroduced stock registrations is not
        # proof of retirement. Each restored registration is refused.
        for relative in registrations:
            target = service / relative
            selected = target.read_bytes()
            target.write_bytes((ROOT / relative).read_bytes())
            try:
                verify(service, {"files": [row(path) for path in registrations]}, release_input=True)
            except SystemExit as error:
                assert "desktop operations" in str(error)
            else:
                raise AssertionError("The Mac release accepted a legacy desktop operations registration.")
            target.write_bytes(selected)
        git_bridge = service / driver.DESKTOP_GIT_BRIDGE
        write(git_bridge, (ROOT / driver.DESKTOP_GIT_BRIDGE).read_bytes())
        denied(stock, "Projects bridge", release_input=False)
        git_bridge.unlink()
        for relative, role in bridges:
            target = service / relative
            write(target, (ROOT / relative).read_bytes())
            denied(omitted, role)
            target.unlink()
            target.symlink_to(service / "not-present")
            denied(omitted, role)
            target.unlink()

        log = service / "app.log"
        marker = driver.PROJECT_FOLDER_ACCEPTED
        log.write_bytes(marker + b"\n")
        assert driver.completed_desktop_actions(log, marker) == 1
        log.write_bytes(marker + b"\n" + marker + b"\n")
        assert driver.completed_desktop_actions(log, marker) == 2
        for bad_log in (marker, b"other " + marker + b"\n", b"x" * (64 * 1024 + 1)):
            log.write_bytes(bad_log)
            try:
                driver.completed_desktop_actions(log, marker)
            except SystemExit:
                pass
            else:
                raise AssertionError("The Mac verifier accepted invalid native action evidence.")

def exercise_service_assembly(arch):
    """Run the normal receipt owner against inert, independently pinned inputs; never launch them."""
    spec = importlib.util.spec_from_file_location(
        "native_macos_driver", ROOT / "scripts/verify-installed-native-desktop-macos.py")
    driver = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(driver)
    cpu = 0x0100000c if arch == "arm64" else 0x01000007
    other = "x64" if arch == "arm64" else "arm64"
    pty = Path("node_modules/node-pty")
    prebuild = pty / f"prebuilds/darwin-{arch}"
    seven = Path("node_modules/7zip-bin")
    binary = seven / "mac" / arch / "7za"
    receipt_name = "relai-service-runtime.json"
    native = Path("vendor/node-runtime")
    with tempfile.TemporaryDirectory(prefix="relai-mac-service-") as name:
        top = Path(name).resolve(strict=True)
        repo = top / "source"
        for relative in (native / "service-resources.json", native / "manifest.json", Path("package-lock.json")):
            write(repo / relative, (ROOT / relative).read_bytes())
        manifest = json.loads((repo / native / "manifest.json").read_bytes())
        target = manifest["targets"][f"darwin/{arch}"]
        lock = json.loads((repo / "package-lock.json").read_bytes())["packages"]["node_modules/node-pty"]
        package = json.dumps({"name": "node-pty", "version": lock["version"]}).encode()
        write(repo / pty / "package.json", package)
        # Use both real pinned npm Mach-O inputs without executing them here.
        write(repo / seven / "package.json", (ROOT / seven / "package.json").read_bytes())
        for selected in (arch, other):
            source = seven / "mac" / selected / "7za"
            write(repo / source, (ROOT / source).read_bytes())
            (repo / source).chmod(0o644)
        for filename, kind in (("pty.node", 8), ("spawn-helper", 2)):
            path = repo / prebuild / filename
            header = b"\xcf\xfa\xed\xfe" + cpu.to_bytes(4, "little") + bytes(4) + kind.to_bytes(4, "little")
            write(path, header + bytes(16) + b"inert fixture")
            path.chmod(0o644)
            target["nodePtySha256" if kind == 8 else "spawnHelperSha256"] = digest(path)
        write(repo / native / "manifest.json", json.dumps(manifest).encode())
        write(repo / pty / f"prebuilds/darwin-{other}/pty.node", b"not selected")

        def prepare(case):
            work = top / case
            work.mkdir(mode=0o700)
            service = work / "image" / MODULE.APP_NAME / driver.SERVICE_ROOT
            service.mkdir(mode=0o700, parents=True)
            write(service / "node-runtime/node", b"synthetic node", executable=True)
            write(service / "node-runtime/LICENSE", b"synthetic license")
            write(service / "bin/rel-ai-mcp-http.js", b"synthetic service")
            write(service / "package-lock.json", (repo / "package-lock.json").read_bytes())
            write(service / pty / "package.json", package)
            write(service / seven / "package.json", (repo / seven / "package.json").read_bytes())
            write(service / "a.file", b"sibling")
            write(service / "a/entry", b"directory first in the Node receipt")
            for name in ("\U00010001", "\ue000"):
                write(service / "b" / name, b"UTF-16 sort order")
            return service

        def invoke(service, *, deny=False):
            result = driver.subprocess.run([
                "cargo", "+1.95.0", "run", "--quiet", "--release", "--locked", "--offline",
                "--manifest-path", ROOT / "crates/relai-appimage-feed/Cargo.toml", "--",
                "--mac-service-stage", service, arch,
            ], cwd=repo, stdin=driver.subprocess.DEVNULL, capture_output=True, text=True)
            if deny:
                assert result.returncode != 0 and not result.stdout
                assert not (service / receipt_name).exists()
                return
            assert result.returncode == 0, result.stderr
            with patch.object(driver, "REPO", repo):
                binding = driver.service_binding(service, arch)
            assert result.stdout == f"RELAI_MACOS_NATIVE_SERVICE_STAGED=rust {binding}\n"

        root = prepare("good")
        # The independent verifier compares the carried browser assets and
        # notices with the exact npm dependency already installed by CI.
        monaco = Path("node_modules/monaco-editor")
        sources = ROOT / monaco
        browser = sources / "min/vs"
        files = [sources / name for name in ("package.json", "LICENSE", "ThirdPartyNotices.txt")]
        files.extend(path for path in browser.rglob("*") if path.is_file()
                     and path.suffix not in (".map", ".ts", ".cts", ".mts")
                     and not {".test", ".tests", "test", "tests", ".bin"}.intersection(path.relative_to(browser).parts))
        for source in files:
            write(root / monaco / source.relative_to(sources), source.read_bytes())
        invoke(root)
        driver.verify_service(root, arch=arch)  # Independent JS verifier, no --smoke.
        artifact, helper = root / prebuild / "pty.node", root / prebuild / "spawn-helper"
        tool = root / binary
        for item, mode in ((artifact, 0o644), (helper, 0o755), (tool, 0o755)):
            source = repo / item.relative_to(root)
            assert digest(item) == digest(source) and not item.samefile(source)
            assert item.stat().st_mode & 0o777 == mode and source.stat().st_mode & 0o777 == 0o644
        assert not (root / pty / f"prebuilds/darwin-{other}").exists()
        assert digest(tool) == target["sevenZipSha256"]
        assert not (root / seven / "mac" / other).exists()

        def records(parent):
            for path in sorted(parent.iterdir(), key=lambda p: p.name.encode("utf-16-be")):
                if path.is_dir():
                    yield from records(path)
                elif path != root / receipt_name:
                    yield {"path": path.relative_to(root).as_posix(), "bytes": path.stat().st_size,
                           "sha256": digest(path), "executable": bool(path.stat().st_mode & 0o111)}

        expected = {
            "schemaVersion": 1, "packageIdentity": "com.relai.mcp", "platform": "darwin", "arch": arch,
            "node": {"path": "node-runtime/node", "license": "node-runtime/LICENSE",
                     "version": manifest["nodeVersion"], "archive": target["archive"],
                     "archiveSha256": target["archiveSha256"]},
            "serviceEntry": "bin/rel-ai-mcp-http.js",
            "dependencyLock": {"path": "package-lock.json", "sha256": digest(repo / "package-lock.json")},
            "sourceManifestSha256": digest(repo / native / "service-resources.json"),
            "electronImports": [],
            "nativeDependencies": [{"package": "node-pty", "path": (prebuild / "pty.node").as_posix(),
                                    "bytes": artifact.stat().st_size, "sha256": digest(artifact)}],
            "files": list(records(root)),
        }
        assert (root / receipt_name).read_bytes() == (json.dumps(expected, indent=2, ensure_ascii=False) + "\n").encode()
        for item in (artifact, helper, tool):
            original = item.read_bytes()
            item.write_bytes(original[:-1] + b"!")
            try:
                with patch.object(driver, "REPO", repo):
                    driver.service_binding(root, arch)
            except SystemExit:
                pass
            else:
                raise AssertionError("Changed installed Mac service bytes were accepted.")
            item.write_bytes(original)

        for item in (helper, tool):
            item.chmod(0o644)
            try:
                with patch.object(driver, "REPO", repo):
                    driver.service_binding(root, arch)
            except SystemExit:
                pass
            else:
                raise AssertionError("A non-executable Mac helper was accepted.")
            item.chmod(0o755)
        occupied = prepare("archive-occupied")
        write(occupied / binary, b"must not replace")
        invoke(occupied, deny=True)
        assert (occupied / binary).read_bytes() == b"must not replace"
        source = repo / binary
        selected = source.read_bytes()
        write(source, selected[:-1] + bytes([selected[-1] ^ 1]))
        invoke(prepare("archive-digest"), deny=True)
        write(source, (repo / seven / "mac" / other / "7za").read_bytes())
        target["sevenZipSha256"] = digest(source)
        write(repo / native / "manifest.json", json.dumps(manifest).encode())
        invoke(prepare("archive-cpu"), deny=True)
        write(source, selected)
        target["sevenZipSha256"] = digest(source)
        write(repo / native / "manifest.json", json.dumps(manifest).encode())
        foreign = prepare("foreign")
        write(foreign / pty / f"prebuilds/darwin-{other}/pty.node", b"must not merge")
        invoke(foreign, deny=True)
        stale = prepare("stale")
        write(stale / "package-lock.json", b"{}")
        invoke(stale, deny=True)
        linked = prepare("linked")
        (linked / "copied-entry").symlink_to(root / "bin/rel-ai-mcp-http.js")
        invoke(linked, deny=True)
        extra = repo / prebuild / "extra.js"
        write(extra, b"must not enter the closure")
        invoke(prepare("unexpected-input"), deny=True)
        extra.unlink()
        addon = repo / prebuild / "pty.node"
        original = addon.read_bytes()
        write(addon, original[:-1] + b"!")
        invoke(prepare("digest"), deny=True)
        write(addon, original[:4] + bytes(4) + original[8:])
        target["nodePtySha256"] = digest(addon)
        write(repo / native / "manifest.json", json.dumps(manifest).encode())
        invoke(prepare("cpu"), deny=True)


def exercise_runtime_build_identity():
    spec = importlib.util.spec_from_file_location(
        "native_macos_driver", ROOT / "scripts/verify-installed-native-desktop-macos.py")
    driver = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(driver)
    identity, legacy = "src/runtimeBuildIdentity.js", "src/buildProvenance.js"
    with tempfile.TemporaryDirectory(prefix="relai-mac-build-identity-") as name:
        service = Path(name).resolve()
        for relative in (identity, legacy):
            write(service / relative, (ROOT / relative).read_bytes())

        def receipt(*paths):
            return {"files": [{"path": relative, "bytes": (service / relative).stat().st_size,
                               "sha256": digest(service / relative), "executable": False}
                              for relative in paths]}

        def denied(reason):
            try:
                driver.verify_runtime_build_identity(service, selected, release_input=True)
            except SystemExit as error:
                assert reason in str(error)
            else:
                raise AssertionError("Signed Mac build identity accepted legacy data.")

        driver.verify_runtime_build_identity(service, receipt(identity, legacy), release_input=False)
        command = [driver.build_node(), "--input-type=module", "--eval",
                   "import {retireNativeNodeBuildProvenance} from './scripts/node-runtime-utils.mjs';"
                   "await retireNativeNodeBuildProvenance(process.argv[1],process.argv[2]);", service, ROOT]
        occupied = service / "build-provenance.json"
        write(occupied, b"{}")
        denial = driver.subprocess.run(command, cwd=ROOT, capture_output=True, check=False, timeout=10)
        assert denial.returncode == 1 and b"unexpected recorded build provenance" in denial.stderr
        assert (service / identity).read_bytes() == (ROOT / identity).read_bytes() and (service / legacy).is_file()
        occupied.unlink()
        driver.run(*command, cwd=ROOT, timeout=10)
        selected = receipt(identity)
        driver.verify_runtime_build_identity(service, selected, release_input=True)
        assert not (service / legacy).exists()
        write(service / "package.json", b'{"type":"module"}\n')
        # Even a later, well-formed stock receipt cannot supply the removed reader.
        write(occupied, json.dumps({"schemaVersion": 1, "version": "1.3.0",
            "sourceFingerprint": "a" * 64, "sourceRevision": "b" * 40, "dirty": False,
            "builtAt": "2026-01-02T03:04:05.000Z"}).encode())
        denied("provenance receipt")
        driver.run(driver.build_node(), "--input-type=module", "--eval",
            "import assert from 'node:assert/strict';"
            "import {runtimeBuildIdentity,assessSourceParity} from './src/runtimeBuildIdentity.js';"
            "const one=runtimeBuildIdentity('schema');"
            "assert.equal(one.state,'unavailable');"
            "for(const key of ['buildId','sourceFingerprint','sourceRevision','builtAt','dirty','provenanceSchemaVersion'])"
            "assert.equal(one[key],null);"
            "assert(Number.isFinite(Date.parse(one.startedAt)));"
            "assert.equal(one.schemaDigest,'schema');"
            "assert.equal(runtimeBuildIdentity('different'),one);"
            "assert.equal(assessSourceParity(one,{sourceFingerprint:'a'.repeat(64)}).status,'unknown');",
            cwd=service, timeout=10)
        occupied.unlink()
        write(service / legacy, (ROOT / legacy).read_bytes())
        denied("legacy build reader")


def exercise_windows_job_artifact_retirement():
    spec = importlib.util.spec_from_file_location(
        "native_macos_driver", ROOT / "scripts/verify-installed-native-desktop-macos.py")
    driver = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(driver)
    omitted = (
        "src/windows-process-job-host.exe",
        "src/windows-process-job.ps1",
        "src/windows-process-job-host.cs",
        "src/windows-process-job-host.csproj",
        "src/windows-process-job-host.manifest.json",
    )
    notices = ("src/windows-process-job-licenses/LICENSE.TXT",
               "src/windows-process-job-licenses/THIRD-PARTY-NOTICES.TXT")
    with tempfile.TemporaryDirectory(prefix="relai-mac-windows-job-") as name:
        service = Path(name).resolve()
        for relative in (*omitted, *notices):
            write(service / relative, (ROOT / relative).read_bytes())

        def record(relative):
            target = service / relative
            return {"path": relative, "bytes": target.stat().st_size,
                    "sha256": digest(target), "executable": False}

        stock = {"files": [record(relative) for relative in (*omitted, *notices)]}
        selected = {"files": [record(relative) for relative in notices]}
        verify = driver.verify_windows_job_artifacts

        def denied(receipt, release_input):
            try:
                verify(service, receipt, release_input=release_input)
            except SystemExit:
                return
            raise AssertionError("Mac Windows job inventory accepted the wrong role.")

        verify(service, stock, release_input=False)
        denied(stock, True)
        command = [driver.build_node(), "--input-type=module", "--eval",
                   "import {retireMacWindowsJobArtifacts} from './scripts/node-runtime-utils.mjs';"
                   "await retireMacWindowsJobArtifacts(process.argv[1],process.argv[2]);", service, ROOT]
        source_path = service / omitted[-1]
        source_path.write_bytes(source_path.read_bytes() + b" ")
        refusal = driver.subprocess.run(command, cwd=ROOT, capture_output=True, check=False, timeout=10)
        assert refusal.returncode == 1 and b"expected exact staged Windows job inputs" in refusal.stderr
        assert all((service / relative).is_file() for relative in omitted)
        source_path.write_bytes((ROOT / omitted[-1]).read_bytes())
        driver.run(*command, cwd=ROOT, timeout=10)
        verify(service, selected, release_input=True)
        denied(stock, True)
        for relative in omitted:
            original = ROOT / relative
            assert digest(original) == next(row["sha256"] for row in stock["files"]
                                            if row["path"] == relative)
            assert not (service / relative).exists()
        for relative in notices:
            assert (service / relative).read_bytes() == (ROOT / relative).read_bytes()
        binary = service / omitted[0]
        binary.symlink_to(ROOT / omitted[0])
        denied(selected, True)
        binary.unlink()

        # A restored foreign Job can still read exact offline completion
        # receipts, without selecting or opening any Windows executable input.
        job = service / "job-fixture"
        nonce = "a" * 64
        write(job / "request.json", json.dumps({"protocol": 1, "nonce": nonce}).encode())
        write(job / "receipt.json", json.dumps({
            "protocol": 1, "nonce": nonce, "helperPid": 4242, "final": True,
            "activeProcesses": 0, "jobComplete": True, "cleanupConfirmed": True,
            "rootExited": True, "rootExitCode": 0, "commandStarted": True,
        }).encode())
        driver.run(driver.build_node(), "--input-type=module", "--eval",
                   "import assert from 'node:assert/strict';"
                   "import fs from 'node:fs';"
                   "import {restoreWindowsProcessJob} from './src/windowsProcessJob.ts';"
                   "if(process.platform!=='win32'){"
                   "const open=fs.openSync, touched=[];"
                   "fs.openSync=(file,...rest)=>{"
                   "if(String(file).includes('/src/windows-process-job'))touched.push(file);"
                   "return open(file,...rest);};"
                   "try{"
                   "const bad=restoreWindowsProcessJob(process.argv[1],4243);"
                   "assert.equal(bad.outcome().exited,false);"
                   "const good=restoreWindowsProcessJob(process.argv[1],4242);"
                   "assert.equal(good.receipt().rootExitCode,0);"
                   "assert.equal(good.outcome().exited,true);"
                   "assert.deepEqual(touched,[]);"
                   "}finally{fs.openSync=open;}}", job, cwd=ROOT, timeout=10)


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
        exercise_software_inventory(app, dmg, output, arch, document)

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

        for seal in INVALID_SEALS:
            denied("expected ad-hoc", seal=seal)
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
        exercise_playwright_icon(app, dmg, root / "playwright" / output.name, arch)
    finally:
        shutil.rmtree(root, ignore_errors=True)


if __name__ == "__main__":
    exercise_release_seal_and_export()
    exercise_release_input_cleanup()
    exercise_hdiutil_failure_diagnostic()
    exercise_owner_health_probe_diagnostic()
    exercise_queue_client_failure_diagnostic()
    exercise_pristine_start_wait()
    exercise_service_state_diagnostic()
    exercise_workspace_queue()
    exercise_local_setup_owner()
    exercise_connector_publish_owner()
    exercise_dashboard_bootstrap_owner()
    exercise_dashboard_tool_catalog()
    exercise_mutation_health()
    exercise_desktop_bridges()
    exercise_runtime_build_identity()
    exercise_windows_job_artifact_retirement()
    for platform_arch in ("arm64", "x64"):
        exercise_native_inputs(platform_arch)
        exercise_service_assembly(platform_arch)
        exercise(platform_arch)
    print("Native macOS DMG SBOM receipt tamper and lipo argv tests passed.")
