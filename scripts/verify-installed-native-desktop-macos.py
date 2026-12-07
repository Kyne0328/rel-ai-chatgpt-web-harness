"""Build or verify the branch-only, unsigned macOS native desktop candidate."""
import argparse
from contextlib import contextmanager
import hashlib
import json
import os
from pathlib import Path
import platform
import plistlib
import shutil
import subprocess
import sys

REPO = Path(__file__).resolve().parents[1]
PACKAGING = REPO / "crates/relai-desktop/packaging/macos"
APP_BINARY = Path("Contents/MacOS/relai-desktop")
ICON = Path("Contents/Resources/RelAI.icns")
LEGAL = ("LICENSE", "NOTICE", "THIRD_PARTY_NOTICES.md")
EXPECTED_FILES = {APP_BINARY, ICON, Path("Contents/Info.plist")} | {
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


def inspect_binary(path):
    data = path.read_bytes()
    require(not any(marker in data for marker in (
        b"RELAI_NATIVE_DESKTOP_SMOKE_READY", b"RELAI_NATIVE_SINGLE_INSTANCE_RESTORED",
        b"relai-native-smoke:healthy:", b"REL_AI_DESKTOP_SMOKE_HOME"
    )), "Refusing to package an instrumented desktop binary.")
    require(run("/usr/bin/lipo", "-archs", path, capture=True).stdout.strip() == platform.machine(),
            "Packaged executable is not a Mach-O for this runner's architecture.")
    links = run("/usr/bin/otool", "-L", path, capture=True).stdout.splitlines()[1:]
    paths = [line.strip().partition(" (")[0] for line in links if line.strip()]
    require(any(dep.startswith("/System/Library/Frameworks/WebKit.framework/") for dep in paths),
            "Packaged application has no system WKWebView linkage.")
    require(all(dep.startswith(("/usr/lib/", "/System/Library/")) for dep in paths),
            "Packaged application links a non-system dependency.")
    require(not any(any(name in dep.lower() for name in ("electron", "chromium", "libnode")) for dep in paths),
            "Packaged application links a prohibited runtime.")
    for dep in sorted(paths):
        print("Mach-O linked:", dep, flush=True)


def inspect_app(app, expected_sha, expected_plist=None):
    require(app.is_dir() and not app.is_symlink(), "Missing expected app bundle.")
    all_paths = list(app.rglob("*"))
    require(not any(p.is_symlink() or not (p.is_file() or p.is_dir()) for p in all_paths),
            "App contains a symlink or special file.")
    require({p.relative_to(app) for p in all_paths if p.is_file()} == EXPECTED_FILES,
            "App contains an unexpected runtime or is missing a required file.")
    executable = app / APP_BINARY
    require(os.access(executable, os.X_OK) and sha(executable) == expected_sha,
            "Exact production Mach-O was not preserved.")
    info = plistlib.loads((app / "Contents/Info.plist").read_bytes())
    require(info["CFBundlePackageType"] == "APPL" and
            info["CFBundleExecutable"] == APP_BINARY.name and info["CFBundleIconFile"] == ICON.name and
            info["CFBundleIdentifier"].endswith(".native.candidate"),
            "App manifest does not describe the isolated native candidate.")
    if expected_plist is not None:
        require(info == expected_plist, "App manifest changed after packaging.")
    require((app / ICON).read_bytes()[:4] == b"icns", "Missing valid macOS app icon container.")
    for item in LEGAL:
        require(sha(app / "Contents/Resources" / item) == sha(REPO / item),
                "A bundled notice does not match the source.")
    return executable


def app_info():
    config = json.loads((REPO / "crates/relai-desktop/tauri.conf.json").read_text())
    product = config["productName"]
    require(product == "Rel.AI MCP" and config["identifier"] == "com.relai.mcp",
            "Recheck the candidate's product identity.")
    return product + ".app", {
        "CFBundleName": product,
        "CFBundleDisplayName": product,
        "CFBundleIdentifier": config["identifier"] + ".native.candidate",
        "CFBundleInfoDictionaryVersion": "6.0",
        "CFBundleVersion": config["version"],
        "CFBundleShortVersionString": config["version"],
        "CFBundlePackageType": "APPL",
        "CFBundleExecutable": APP_BINARY.name,
        "CFBundleIconFile": ICON.name,
        "NSHighResolutionCapable": True,
    }


@contextmanager
def mounted(work):
    mount = work / "mount"
    mount.mkdir(exist_ok=False)
    run("/usr/bin/hdiutil", "attach", "-readonly", "-nobrowse", "-noautoopen",
        "-mountpoint", mount, work / DMG)
    try:
        yield mount
    finally:
        run("/usr/bin/hdiutil", "detach", mount)
        mount.rmdir()


def package(work, exact_binary):
    inspect_binary(exact_binary)
    expected_sha = sha(exact_binary)
    name, info = app_info()
    staging = work / "image"
    app = staging / name
    (app / APP_BINARY).parent.mkdir(parents=True, exist_ok=False)
    (app / ICON).parent.mkdir()
    shutil.copy2(exact_binary, app / APP_BINARY)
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
    inspect_app(app, expected_sha, info)
    run("/usr/bin/hdiutil", "create", "-srcfolder", staging, "-format", "UDZO",
        "-volname", "Rel.AI MCP Native Candidate", work / DMG)
    run("/usr/bin/hdiutil", "verify", work / DMG)
    with mounted(work) as mount:
        inspect_app(mount / name, expected_sha, info)
    print(f"RELAI_MACOS_CANDIDATE_PACKAGE_VERIFIED binarySha256={expected_sha} "
          f"dmgSha256={sha(work / DMG)}", flush=True)


def installed_smoke(work, exact_binary):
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
    home = work / "fixture-profile"
    applications = home / "Applications"
    applications.mkdir(parents=True, exist_ok=False)
    with mounted(work) as mount:
        inspect_app(mount / name, expected_sha, info)
        run("/usr/bin/ditto", mount / name, applications / name)
    executable = inspect_app(applications / name, expected_sha, info)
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



def report_ax_error(error):
    # Keep logs to fixed diagnostics; never emit retrieved accessibility text,
    # process credentials, file paths or arbitrary stderr from the application.
    for message in AX_ALLOWED_DIAGNOSTICS:
        if message in (error.stderr or ""):
            print(message, file=sys.stderr)

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=("package", "installed-smoke"))
    parser.add_argument("work", type=Path)
    parser.add_argument("binary", type=Path)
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
    os.umask(0o077)
    try:
        (package if args.mode == "package" else installed_smoke)(work, binary)
    except subprocess.CalledProcessError as error:
        tool = Path(error.cmd[0]).name
        raise SystemExit(f"macOS candidate tool {tool} failed (exit {error.returncode}).") from None
    except subprocess.TimeoutExpired:
        raise SystemExit(f"macOS candidate timed out during {args.mode} (no verified receipt).") from None


if __name__ == "__main__":
    main()
