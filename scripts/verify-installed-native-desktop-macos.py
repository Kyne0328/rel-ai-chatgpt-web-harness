"""Build or verify the branch-only, unsigned macOS native desktop candidate."""
import argparse
from contextlib import contextmanager
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import plistlib
import runpy
import shutil
import subprocess
import sys
import tempfile

REPO = Path(__file__).resolve().parents[1]
PACKAGING = REPO / "crates/relai-desktop/packaging/macos"
APP_BINARY = Path("Contents/MacOS/relai-desktop")
MCP_BINARY = Path("Contents/Helpers/relai-mcp")
ICON = Path("Contents/Resources/RelAI.icns")
LEGAL = ("LICENSE", "NOTICE", "THIRD_PARTY_NOTICES.md")
EXPECTED_FILES = {APP_BINARY, MCP_BINARY, ICON, Path("Contents/Info.plist")} | {
    Path("Contents/Resources") / item for item in LEGAL
}
DMG = "RelAI-Native-macOS-Candidate.dmg"
AX_ALLOWED_DIAGNOSTICS = (
    "Hosted osascript process lacks existing Accessibility permission; not requesting it.",
    "Could not request normal close on the installed app’s native Close button.",
    "Installed WKWebView did not expose the expected visible Projects and health labels.",
)


def run(*argv, capture=True, **options):
    return subprocess.run(argv, check=True, text=True, capture_output=capture, **options)


def require(ok, message):
    if not ok:
        raise SystemExit(message)


def sha(path):
    with path.open("rb") as file:
        return hashlib.file_digest(file, "sha256").hexdigest()


def inspect_binary(path, *, desktop=True):
    data = path.read_bytes()
    require(not any(marker in data for marker in (
        b"RELAI_NATIVE_DESKTOP_SMOKE_READY", b"RELAI_NATIVE_SINGLE_INSTANCE_RESTORED",
        b"relai-native-smoke:healthy:", b"REL_AI_DESKTOP_SMOKE_HOME"
    )), "Refusing to package an instrumented desktop binary.")
    require(run("/usr/bin/lipo", "-archs", path, capture=True).stdout.strip() == platform.machine(),
            "Packaged executable is not a Mach-O for this runner's architecture.")
    links = run("/usr/bin/otool", "-L", path, capture=True).stdout.splitlines()[1:]
    paths = [line.strip().partition(" (")[0] for line in links if line.strip()]
    webview = any(dep.startswith("/System/Library/Frameworks/WebKit.framework/") for dep in paths)
    if desktop:
        require(webview, "Packaged application has no system WKWebView linkage.")
    else:
        require(not webview and not any(
            dep.startswith(("/System/Library/Frameworks/AppKit.framework/",
                            "/System/Library/Frameworks/Cocoa.framework/",
                            "/System/Library/Frameworks/SwiftUI.framework/")) for dep in paths
        ), "Packaged stdio MCP is not headless.")
    require(all(dep.startswith(("/usr/lib/", "/System/Library/")) for dep in paths),
            "Packaged application links a non-system dependency.")
    require(not any(any(name in dep.lower() for name in ("electron", "chromium", "libnode")) for dep in paths),
            "Packaged application links a prohibited runtime.")
    for dep in sorted(paths):
        print("Mach-O linked:", dep, flush=True)


def inspect_app(app, expected_sha, expected_plist=None, *, mcp_sha, release_input=False, sealed=False):
    require(app.is_dir() and not app.is_symlink(), "Missing expected app bundle.")
    all_paths = list(app.rglob("*"))
    require(not any(p.is_symlink() or not (p.is_file() or p.is_dir()) for p in all_paths),
            "App contains a symlink or special file.")
    expected_files = EXPECTED_FILES | ({Path("Contents/_CodeSignature/CodeResources")} if sealed else set())
    require({p.relative_to(app) for p in all_paths if p.is_file()} == expected_files,
            "App contains an unexpected runtime or is missing a required file.")
    executable = app / APP_BINARY
    require(os.access(executable, os.X_OK) and sha(executable) == expected_sha,
            "Exact production Mach-O was not preserved.")
    mcp = app / MCP_BINARY
    require(os.access(mcp, os.X_OK) and sha(mcp) == mcp_sha,
            "Exact canonical stdio MCP Mach-O was not preserved.")
    info = plistlib.loads((app / "Contents/Info.plist").read_bytes())
    require(info["CFBundlePackageType"] == "APPL" and
            info["CFBundleExecutable"] == APP_BINARY.name and info["CFBundleIconFile"] == ICON.name and
            info["CFBundleIdentifier"] == ("com.relai.mcp" if release_input else "com.relai.mcp.native.candidate"),
            "App manifest does not describe the expected bundle identity.")
    if expected_plist is not None:
        require(info == expected_plist, "App manifest changed after packaging.")
    require((app / ICON).read_bytes()[:4] == b"icns", "Missing valid macOS app icon container.")
    for item in LEGAL:
        require(sha(app / "Contents/Resources" / item) == sha(REPO / item),
                "A bundled notice does not match the source.")
    return executable


def app_info(*, release_input=False):
    config = json.loads((REPO / "crates/relai-desktop/tauri.conf.json").read_text())
    product = config["productName"]
    require(product == "Rel.AI MCP" and config["identifier"] == "com.relai.mcp",
            "Recheck the candidate's product identity.")
    if release_input:
        stock = json.loads((REPO / "electron/package.json").read_text())
        require(stock["build"]["appId"] == config["identifier"] and stock["build"]["productName"] == product
                and stock["version"] == config["version"] and re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", config["version"]),
                "Native release-input identity or version does not match the stock release contract.")
    return product + ".app", {
        "CFBundleName": product,
        "CFBundleDisplayName": product,
        "CFBundleIdentifier": config["identifier"] if release_input else config["identifier"] + ".native.candidate",
        "CFBundleInfoDictionaryVersion": "6.0",
        "CFBundleVersion": config["version"],
        "CFBundleShortVersionString": config["version"],
        "CFBundlePackageType": "APPL",
        "CFBundleExecutable": APP_BINARY.name,
        "CFBundleIconFile": ICON.name,
        "NSHighResolutionCapable": True,
    }


@contextmanager
def mounted(work, dmg=DMG):
    mount = work / "mount"
    mount.mkdir(exist_ok=False)
    run("/usr/bin/hdiutil", "attach", "-readonly", "-nobrowse", "-noautoopen",
        "-mountpoint", mount, work / dmg)
    try:
        yield mount
    finally:
        run("/usr/bin/hdiutil", "detach", mount)
        mount.rmdir()


def verify_release_seal(app):
    run("/usr/bin/codesign", "--verify", "--deep", "--strict", "--verbose=2", app)
    details = run("/usr/bin/codesign", "--display", "--verbose=4", app)
    fields = (details.stdout + details.stderr).splitlines()
    require("Identifier=com.relai.mcp" in fields and "Signature=adhoc" in fields,
            "The release input is not sealed with the stock identifier and ad-hoc integrity policy.")


def package(work, exact_binary, exact_mcp, *, release_input=False):
    inspect_binary(exact_binary)
    expected_sha = sha(exact_binary)
    inspect_binary(exact_mcp, desktop=False)
    mcp_sha = sha(exact_mcp)
    name, info = app_info(release_input=release_input)
    staging = work / "image"
    app = staging / name
    (app / APP_BINARY).parent.mkdir(parents=True, exist_ok=False)
    (app / ICON).parent.mkdir()
    shutil.copy2(exact_binary, app / APP_BINARY)
    (app / MCP_BINARY).parent.mkdir()
    shutil.copy2(exact_mcp, app / MCP_BINARY)
    (app / "Contents/Info.plist").write_bytes(plistlib.dumps(info))
    run("/usr/bin/plutil", "-lint", app / "Contents/Info.plist")
    for item in LEGAL:
        shutil.copy2(REPO / item, app / "Contents/Resources" / item)
    iconset = work / "RelAI.iconset"
    iconset.mkdir()
    for size in (16, 32, 128, 256, 512):
        for scale in (1, 2):
            suffix = "@2x" if scale == 2 else ""
            run("/usr/bin/sips", "-z", str(size * scale), str(size * scale),
                REPO / "public/assets/favicon.png", "--out",
                iconset / f"icon_{size}x{size}{suffix}.png", capture=True)
    run("/usr/bin/iconutil", "-c", "icns", iconset, "-o", app / ICON)
    inspect_app(app, expected_sha, info, mcp_sha=mcp_sha, release_input=release_input)
    dmg, volume, sealed_sha = DMG, "Rel.AI MCP Native Candidate", expected_sha
    if release_input:
        # Seal the newly assembled bundle, not the input binaries. The ARM64
        # helper already has a linker signature. Never re-sign that pinned child.
        run("/usr/bin/codesign", "--verify", "--strict", app / MCP_BINARY)
        run("/usr/bin/codesign", "--force", "--sign", "-", "--timestamp=none", app)
        verify_release_seal(app)
        sealed_sha = sha(app / APP_BINARY)
        volume = info["CFBundleName"]
        dmg = f"Rel.AI-MCP-{info['CFBundleShortVersionString']}-mac-arm64.dmg"
        inspect_app(app, sealed_sha, info, mcp_sha=mcp_sha, release_input=True, sealed=True)
    run("/usr/bin/hdiutil", "create", "-srcfolder", staging, "-format", "UDZO",
        "-volname", volume, work / dmg)
    run("/usr/bin/hdiutil", "verify", work / dmg)
    with mounted(work, dmg) as mount:
        inspect_app(mount / name, sealed_sha, info, mcp_sha=mcp_sha, release_input=release_input, sealed=release_input)
        if release_input:
            verify_release_seal(mount / name)
    if release_input:
        require(sha(exact_binary) == expected_sha and sha(exact_mcp) == mcp_sha,
                "Building the release input modified a Cargo output.")
        print(f"RELAI_MACOS_ARM64_RELEASE_INPUT_VERIFIED id={info['CFBundleIdentifier']} signing=adhoc "
              f"sourceDesktop={expected_sha} sealedDesktop={sealed_sha} mcp={mcp_sha} dmg={sha(work / dmg)}", flush=True)
        return
    print(f"RELAI_MACOS_CANDIDATE_PACKAGE_VERIFIED binarySha256={expected_sha} "
          f"dmgSha256={sha(work / DMG)}", flush=True)
    print(f"RELAI_MACOS_CANDIDATE_MCP_PAYLOAD_VERIFIED arch={platform.machine()} sha256={mcp_sha}", flush=True)


def installed_smoke(work, exact_binary, exact_mcp):
    probe = ("/usr/bin/osascript", "-l", "JavaScript", PACKAGING / "installed-dashboard-ax.js")
    # This preflight must not request permission or change settings. Package
    # inspection already succeeded in its own step; do not credit blocked GUI.
    try:
        preflight = run(*probe, "preflight", timeout=10)
        require(preflight.stdout.strip() == "RELAI_MACOS_EXISTING_AX_AUTHORIZED",
                "Installed WKWebView proof blocked: Accessibility preflight produced no receipt.")
    except subprocess.CalledProcessError as error:
        report_ax_error(error)
        raise SystemExit("Installed WKWebView proof blocked: hosted Accessibility preflight failed.") from None
    name, info = app_info()
    expected_sha = sha(exact_binary)
    mcp_sha = sha(exact_mcp)
    home = work / "fixture-profile"
    applications = home / "Applications"
    applications.mkdir(parents=True, exist_ok=False)
    with mounted(work) as mount:
        inspect_app(mount / name, expected_sha, info, mcp_sha=mcp_sha)
        run("/usr/bin/ditto", mount / name, applications / name)
    copied_app = applications / name
    executable = inspect_app(copied_app, expected_sha, info, mcp_sha=mcp_sha)
    state, project, tmp = home / ".rel-ai-mcp", home / "project", home / "tmp"
    for directory in (state, project, tmp):
        directory.mkdir(mode=0o700)
    config = state / "config.json"
    config.write_text(json.dumps({"version": 7, "workspaces": {"MacHostedInstallProof": {"path": str(project)}}}))
    config.chmod(0o600)
    config_sha = sha(config)
    env = {
        "PATH": "/usr/bin:/bin:/usr/sbin:/sbin",
        "HOME": str(home),
        "TMPDIR": str(tmp),
        "REL_AI_MCP_CONFIG": str(config),
        "REL_AI_MCP_STATE_DIR": str(state),
    }
    with (work / "installed-stderr.log").open("w") as app_log:
        child = subprocess.Popen([executable], cwd=home, env=env, stdin=subprocess.DEVNULL,
                                 stdout=app_log, stderr=subprocess.STDOUT)
        try:
            proof = run(*probe, str(child.pid), timeout=55, capture=True)
            require(proof.stdout.strip() == "RELAI_MACOS_INSTALLED_PROJECTS_VERIFIED",
                    "The installed app did not supply the expected AX evidence.")
            require(child.wait(timeout=12) == 0, "The native Close button did not produce a clean exit.")
            require(sha(config) == config_sha, "The installed desktop changed the read-only config fixture.")
            require(sha(executable) == expected_sha, "The installed Mach-O changed while running.")
        except subprocess.CalledProcessError as error:
            report_ax_error(error)
            raise SystemExit(f"Installed WKWebView evidence failed (AX exit {error.returncode}).") from None
        finally:
            if child.poll() is None:
                # Failure cleanup only. This is never the success/close path.
                child.kill()
                child.wait(timeout=5)
    print("RELAI_MACOS_INSTALLED_NATIVE_UI=healthy projects=1 exit=0", flush=True)
    verify_installed_mcp(work, copied_app / MCP_BINARY, mcp_sha)


def verify_installed_mcp(work, mcp, expected_sha):
    require(sha(mcp) == expected_sha, "Installed MCP executable changed before wire verification.")
    # Reuse the bounded, pipe-only JSON-RPC exchange (not the Linux fixture).
    wire = runpy.run_path(str(REPO / "rust-port/backend/tests/backend-smoke.py"))
    exchange, snapshot = wire["exchange"], wire["snapshot"]
    with tempfile.TemporaryDirectory(prefix="installed-mcp-", dir=work) as directory:
        root = Path(directory).resolve(strict=True)
        project, cwd = root / "project", root / "cwd"
        for path in (project / "docs", cwd / "docs"):
            path.mkdir(parents=True)
        owned = project / "docs/owned.txt"
        owned.write_bytes(b"header\r\nexact installed macOS file\r\n")
        (project / "ungranted.txt").write_bytes(b"ungranted-sentinel\n")
        (cwd / "docs/owned.txt").write_bytes(b"cwd-decoy\n")
        config = root / "config.json"
        alias = "installed"
        config.write_text(json.dumps({"version": 7, "workspaces": {alias: {"path": str(project)}}}))
        config.chmod(0o600)
        before = snapshot(root)

        def read(label):
            return ("tools/call", {"name": "relai_read", "arguments": {
                "workspace": alias, "paths": [label], "startLine": 2, "endLine": 2,
                "maxBytes": 1000, "guidanceMode": "none",
            }})

        # Do not inherit any user profile, token, grant, network client or shell.
        env = {"HOME": str(root)}
        lists = [("tools/list", {}), ("resources/list", {})]
        label = "docs/owned.txt"
        scoped_snapshot = ("tools/call", {"name": "relai_snapshot", "arguments": {
            "workspace": alias, "includeFiles": True,
        }})
        try:
            empty = exchange(mcp, config, cwd, env, [*lists, read(label)], {
                "tools/call": {"code": -32602, "message": "No exact file read grant is available."},
            })
            require(empty["tools/list"]["tools"] == [] and empty["resources/list"]["resources"] == [],
                    "Installed no-grant MCP advertised unexpected authority.")
            exchange(mcp, config, cwd, env, [scoped_snapshot], {
                "tools/call": {"code": -32602, "message": "No file read grant is configured."},
            })
            grant = {**env, "REL_AI_MCP_READ_WORKSPACE": alias,
                     "REL_AI_MCP_READ_PATHS": json.dumps([label])}
            result = exchange(mcp, config, cwd, grant, [*lists, read(label)])
            require([row["name"] for row in result["tools/list"]["tools"]] == ["relai_snapshot", "relai_read"]
                    and result["resources/list"]["resources"] == [],
                    "Installed exact grant announced an unexpected tool or resource.")
            reply = result["tools/call"]
            items = reply.get("structuredContent", {}).get("items", [])
            require(reply.get("isError") is False and len(items) == 1
                    and items[0].get("path") == label
                    and items[0].get("content") == "exact installed macOS file\r\n"
                    and items[0].get("sha256") == sha(owned)
                    and items[0].get("lineRange") == {"startLine": 2, "endLine": 2, "totalLines": 3},
                    "Installed MCP did not return the exact owner-granted file line.")
            exchange(mcp, config, cwd, grant, [read("ungranted.txt")], {
                "tools/call": {"code": -32602, "message": "Read denied or file unavailable."},
            })
            observed = exchange(mcp, config, cwd, grant, [scoped_snapshot])["tools/call"]
            inventory = observed.get("structuredContent", {})
            require(observed.get("isError") is False and inventory.get("coverage") == "explicitFileGrant"
                    and inventory.get("files") == [label] and inventory.get("fileCount") == 1
                    and inventory.get("unavailableFiles") == 0 and not inventory.get("manifestContents")
                    and "ungranted" not in json.dumps(observed) and "exact installed macOS file" not in json.dumps(observed),
                    "Installed Snapshot did not project just the owner-granted primary file.")
        except (KeyError, ValueError, TypeError, OSError, subprocess.SubprocessError):
            raise SystemExit("Installed macOS MCP did not verify the scoped pipe exchange.") from None
        require(snapshot(root) == before, "Installed MCP modified the isolated read-only fixture.")
    require(sha(mcp) == expected_sha, "Installed MCP executable changed during wire verification.")
    print("RELAI_MACOS_INSTALLED_MCP_STDIO=metadata:ok no-grant:denied "
          f"exact-file:ok snapshot:exact-primary ungranted:denied arch={platform.machine()} mcpSha256={expected_sha}", flush=True)



def report_ax_error(error):
    # Keep logs to fixed diagnostics; never emit retrieved accessibility text,
    # process credentials, file paths or arbitrary stderr from the application.
    for message in AX_ALLOWED_DIAGNOSTICS:
        if message in (error.stderr or ""):
            print(message, file=sys.stderr)

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=("package", "installed-smoke", "release-input"))
    parser.add_argument("work", type=Path)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--mcp-binary", type=Path, required=True)
    args = parser.parse_args()
    require(sys.platform == "darwin" and os.environ.get("GITHUB_ACTIONS") == "true" and
            os.environ.get("RUNNER_ENVIRONMENT") == "github-hosted" and
            os.environ.get("GITHUB_REF") == "refs/heads/rust-port",
            "Use this candidate gate only on the disposable hosted macOS rust-port job.")
    temp = Path(os.environ["RUNNER_TEMP"]).resolve(strict=True)
    work, binary = args.work.resolve(strict=True), args.binary.resolve(strict=True)
    require(work != temp and work.is_relative_to(temp) and binary.is_relative_to(temp),
            "Candidate work and binaries must stay inside the hosted runner's temporary directory.")
    require(work.is_dir() and work.stat().st_uid == os.getuid() and work.stat().st_mode & 0o077 == 0,
            "Candidate work directory must be private and owned by the runner.")
    require(binary.is_file(), "Missing the Cargo-built production binary.")
    mcp = args.mcp_binary.resolve(strict=True)
    require(platform.machine() in ("arm64", "x86_64") and mcp.is_relative_to(temp) and mcp.is_file()
            and mcp.name == "relai-mcp" and not mcp.samefile(binary),
            "Use the separate native Cargo MCP binary inside the hosted temporary directory.")
    os.umask(0o077)
    try:
        if args.mode == "release-input":
            built = temp / "relai-native-macos-package-target" / "release"
            require(os.environ.get("GITHUB_EVENT_NAME") == "push"
                    and os.environ.get("GITHUB_WORKFLOW_REF") ==
                    "Kyne0328/rel-ai-chatgpt-web-harness/.github/workflows/rust-native-desktop-macos-package.yml@refs/heads/rust-port"
                    and re.fullmatch(r"[a-f0-9]{40}", os.environ.get("GITHUB_SHA", ""))
                    and os.environ.get("GITHUB_WORKFLOW_SHA") == os.environ["GITHUB_SHA"]
                    and os.environ.get("RELAI_BUILD_MACOS_RELEASE_INPUT") == "1" and platform.machine() == "arm64"
                    and binary == built / "relai-desktop" and mcp == built / "relai-mcp",
                    "Release-input mode requires the exact path-gated ARM64 hosted push and its direct Cargo outputs.")
            # This same-ID bundle must not be installed, exposed as an artifact, or reused by the candidate smoke.
            with tempfile.TemporaryDirectory(prefix="arm64-release-input-", dir=work) as isolated:
                package(Path(isolated), binary, mcp, release_input=True)
        else:
            (package if args.mode == "package" else installed_smoke)(work, binary, mcp)
    except subprocess.CalledProcessError as error:
        tool = Path(error.cmd[0]).name
        raise SystemExit(f"macOS candidate tool {tool} failed (exit {error.returncode}).") from None
    except subprocess.TimeoutExpired:
        raise SystemExit(f"macOS candidate timed out during {args.mode} (no verified receipt).") from None


if __name__ == "__main__":
    main()
