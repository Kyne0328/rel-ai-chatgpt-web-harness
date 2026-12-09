#!/usr/bin/env python3
"""Prove one isolated upgrade from the owned stock Linux DEB to native.

This is deliberately CI-only.  It downloads one immutable, older official
release, proves that its payload is the real Electron application, installs it
without launching it, upgrades the same Debian package name to the supplied
native input, and runs the existing local MCP smoke against the installed
native service.  No production profile or connector is ever selected.
"""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import runpy
import select
import stat
import subprocess
import sys
import tempfile
import time
from urllib.request import Request, urlopen


ROOT = Path(__file__).resolve().parents[1]
PACKAGE = "rel-ai-mcp-launcher"
STOCK_VERSION = "1.2.0"
STOCK_TAG_COMMIT = "9166987bd5b134e7218217d8f5df1a598e914ef5"
STOCK_DEB_SIZE = 159068516
STOCK_DEB_SHA256 = "b563105382aed632704a379e6496044a53845487ea02898f99baf0b546b1d538"
STOCK_DEB_URL = (
    "https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/releases/download/"
    f"{STOCK_VERSION}/Rel.AI-MCP-{STOCK_VERSION}-linux-x64.deb"
)
EXPECTED_REPOSITORY = "Kyne0328/rel-ai-chatgpt-web-harness"
NATIVE_MCP = Path("/usr/libexec/rel-ai-mcp-launcher/relai-mcp")
NATIVE_DESKTOP = Path("/usr/bin/rel-ai-mcp")
OLD_ELECTRON_ROOT = Path("/opt/Rel.AI MCP")
OLD_CANDIDATE_PACKAGE = "relai-mcp-native-cutover"
BACKEND_SMOKE = ROOT / "rust-port/backend/tests/backend-smoke.py"
GRANTED_READ_SMOKE = ROOT / "rust-port/backend/tests/backend-granted-read-smoke.py"
INSTALLED_DESKTOP_SMOKE = ROOT / "scripts/smoke-installed-native-desktop-linux.py"


class UpgradeFailure(RuntimeError):
    pass


def require(value, message):
    if not value:
        raise UpgradeFailure(message)


def command(*args, env=None, timeout=120):
    merged = {
        **os.environ,
        "LC_ALL": "C",
        "DEBIAN_FRONTEND": "noninteractive",
    }
    if env:
        merged.update(env)
    result = subprocess.run(
        [str(arg) for arg in args],
        check=False,
        capture_output=True,
        text=True,
        env=merged,
        timeout=timeout,
    )
    if result.returncode:
        detail = (result.stderr or result.stdout or "").strip()
        raise UpgradeFailure(
            f"{args[0]} failed with exit {result.returncode}: {detail[-2000:]}"
        )
    return result.stdout


def optional_command(*args, env=None):
    merged = {**os.environ, "LC_ALL": "C"}
    if env:
        merged.update(env)
    return subprocess.run(
        [str(arg) for arg in args],
        check=False,
        capture_output=True,
        text=True,
        env=merged,
    )


def sha256(file):
    digest = hashlib.sha256()
    with file.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def require_regular(file, executable=False):
    require(file.is_file() and not file.is_symlink(), f"Expected a regular file: {file}")
    if executable:
        require(os.access(file, os.X_OK), f"Expected an executable file: {file}")


def verify_digest(file, expected_size, expected_sha256):
    require_regular(file)
    require(file.stat().st_size == expected_size, f"Unexpected byte count for {file}")
    require(sha256(file) == expected_sha256, f"SHA-256 mismatch for {file}")


def release_version():
    manifest = json.loads((ROOT / "release-manifest.json").read_text(encoding="utf-8"))
    version = manifest.get("applicationVersion")
    require(
        isinstance(version, str) and re.fullmatch(r"\d+\.\d+\.\d+", version),
        "release-manifest.json does not declare a stable applicationVersion",
    )
    current = tuple(int(part) for part in version.split("."))
    stock = tuple(int(part) for part in STOCK_VERSION.split("."))
    require(current > stock, "The native input is not newer than the pinned stock DEB")
    return version


def verify_ci_guard():
    require(sys.platform.startswith("linux"), "The in-place DEB proof targets Linux only")
    require(os.environ.get("GITHUB_ACTIONS") == "true", "This proof is CI-only")
    require(os.environ.get("RUNNER_ENVIRONMENT") == "github-hosted", "The proof requires a hosted runner")
    require(os.environ.get("GITHUB_REF") == "refs/heads/rust-port", "The proof is branch-scoped")
    require(
        os.environ.get("GITHUB_REPOSITORY") == EXPECTED_REPOSITORY,
        "The proof is restricted to the first-party repository",
    )
    require(os.geteuid() != 0, "Run the proof as the hosted runner user, not root")
    runner_temp_value = os.environ.get("RUNNER_TEMP", "")
    require(runner_temp_value, "RUNNER_TEMP is unavailable")
    runner_temp = Path(runner_temp_value)
    require(runner_temp.is_dir() and not runner_temp.is_symlink(), "RUNNER_TEMP is unavailable")
    command("sudo", "-n", "true")
    return runner_temp.resolve()


def verify_stock_tag_ref():
    server = os.environ.get("GITHUB_SERVER_URL", "https://github.com").rstrip("/")
    repository = os.environ["GITHUB_REPOSITORY"]
    remote = f"{server}/{repository}.git"
    output = command("git", "ls-remote", "--refs", remote, f"refs/tags/{STOCK_VERSION}")
    rows = [line.split() for line in output.splitlines() if line.strip()]
    require(
        len(rows) == 1
        and len(rows[0]) >= 2
        and rows[0][0] == STOCK_TAG_COMMIT
        and rows[0][1] == f"refs/tags/{STOCK_VERSION}",
        f"Official stock tag {STOCK_VERSION} did not resolve to the pinned immutable commit",
    )


def download_stock(destination):
    require(not destination.exists() and not destination.is_symlink(), "Stock DEB destination already exists")
    request = Request(STOCK_DEB_URL, headers={"User-Agent": "rel-ai-native-upgrade-proof"})
    try:
        with urlopen(request, timeout=120) as response, destination.open("xb") as output:
            total = 0
            while True:
                chunk = response.read(1024 * 1024)
                if not chunk:
                    break
                total += len(chunk)
                require(total <= STOCK_DEB_SIZE, "Pinned stock DEB exceeded its audited size")
                output.write(chunk)
    except Exception:
        destination.unlink(missing_ok=True)
        raise
    verify_digest(destination, STOCK_DEB_SIZE, STOCK_DEB_SHA256)


def deb_field(deb, field):
    return command("dpkg-deb", "--field", deb, field).strip()


def verify_deb_metadata(deb, expected_version):
    require(deb.suffix == ".deb", f"Expected a Debian archive: {deb}")
    require_regular(deb)
    require(deb_field(deb, "Package") == PACKAGE, f"Unexpected package identity in {deb}")
    require(deb_field(deb, "Version") == expected_version, f"Unexpected package version in {deb}")
    require(deb_field(deb, "Architecture") == "amd64", f"Unexpected package architecture in {deb}")


def extract_deb(deb, destination):
    destination.mkdir(mode=0o700)
    command("dpkg-deb", "--extract", deb, destination)


def old_electron_payload(extracted):
    root = extracted / OLD_ELECTRON_ROOT.relative_to("/")
    binary = root / "rel-ai-mcp"
    for relative in (
        "rel-ai-mcp",
        "chrome-sandbox",
        "resources.pak",
        "LICENSE.electron.txt",
        "LICENSES.chromium.html",
        "resources/app.asar",
        "resources/app.asar.unpacked/node_modules/node-pty/build/Release/pty.node",
    ):
        require_regular(root / relative, executable=relative in {"rel-ai-mcp", "chrome-sandbox"})
    binary_bytes = binary.read_bytes()
    require(binary_bytes[:4] == b"\x7fELF", "Pinned stock launcher is not an ELF application")
    binary_text = binary_bytes.lower()
    require(b"electron" in binary_text, "Pinned stock launcher did not contain Electron runtime evidence")
    require(b"chromium" in binary_text, "Pinned stock launcher did not contain Chromium runtime evidence")
    return [
        path.relative_to(extracted)
        for path in root.rglob("*")
        if path.is_file() or path.is_symlink()
    ]


def native_payload(extracted):
    required = (
        ("usr/bin/rel-ai-mcp", True),
        ("usr/libexec/rel-ai-mcp-launcher/relai-mcp", True),
        ("usr/libexec/rel-ai-mcp-launcher/resources/node-runtime/node", True),
        ("usr/libexec/rel-ai-mcp-launcher/resources/node-runtime/LICENSE", False),
        ("usr/libexec/rel-ai-mcp-launcher/resources/bin/rel-ai-mcp-http.js", False),
        ("usr/libexec/rel-ai-mcp-launcher/resources/relai-service-runtime.json", False),
        ("usr/share/applications/com.relai.mcp.desktop", False),
        ("usr/share/icons/hicolor/192x192/apps/com.relai.mcp.png", False),
    )
    manifest = {}
    for relative, executable in required:
        file = extracted / relative
        require_regular(file, executable=executable)
        manifest[relative] = (sha256(file), stat.S_IMODE(file.stat().st_mode))
    forbidden_names = {
        "electron.asar",
        "chrome-sandbox",
        "LICENSE.electron.txt",
        "LICENSES.chromium.html",
        "resources.pak",
        "chrome_crashpad_handler",
    }
    for path in extracted.rglob("*"):
        if path.name in forbidden_names or path.name in {"electron", "@electron"}:
            raise UpgradeFailure(f"Electron application payload remained in native DEB: {path}")
    return manifest


def verify_build_artifact(native_deb):
    """Verify the exact native DEB against the hash emitted by its build job."""
    sidecar = Path(str(native_deb) + ".sha256")
    require_regular(sidecar)
    fields = sidecar.read_text(encoding="ascii").strip().split()
    require(
        len(fields) == 2
        and re.fullmatch(r"[0-9a-f]{64}", fields[0])
        and Path(fields[1]).name == native_deb.name,
        "The downloaded native DEB hash receipt is malformed",
    )
    require(fields[0] == sha256(native_deb), "The downloaded native DEB failed its build hash receipt")


def verify_installed_payload(manifest):
    """Compare package-owned native files with the extracted build input."""
    for relative, (expected_sha, expected_mode) in manifest.items():
        installed = Path("/") / relative
        require_regular(installed, executable=bool(expected_mode & 0o111))
        require(sha256(installed) == expected_sha, f"Installed payload changed: /{relative}")
        require(
            stat.S_IMODE(installed.stat().st_mode) == expected_mode,
            f"Installed payload mode changed: /{relative}",
        )


def package_record_exists(package):
    result = optional_command("dpkg-query", "-W", "-f=${Status} ${Version}", package)
    return result.returncode == 0


def installed_version():
    return command("dpkg-query", "-W", "-f=${Version}", PACKAGE).strip()


PROFILE_FILES = ("config.json", ".env", "connection.json")


def profile_snapshot(root):
    # The Node service owns transient state beside the profile. Preserve all
    # three durable inputs by identity and bytes, and reject recovery copies
    # (including symlinks), without treating an audit/cache file as migration.
    result = {}
    for name in PROFILE_FILES:
        path = root / name
        require(path.is_file() and not path.is_symlink(), f"Saved profile is missing or indirect: {name}")
        metadata = path.stat()
        mode = stat.S_IMODE(metadata.st_mode)
        require(mode == 0o600, f"Saved profile is not private: {name}")
        require(not os.path.lexists(root / (name + ".bak")),
                f"Unexpected saved profile backup: {name}")
        require(not any(root.glob(name + ".invalid-*")),
                f"Unexpected saved profile recovery file: {name}")
        result[name] = (metadata.st_dev, metadata.st_ino, mode, metadata.st_size, sha256(path))
    return result


def require_profile_unchanged(root, expected, operation):
    actual = profile_snapshot(root)
    changed = [name for name in PROFILE_FILES if actual[name] != expected[name]]
    require(not changed, f"{operation} changed the saved synthetic profile: {', '.join(changed)}")


def seed_profile(work):
    home = work / "home"
    state = home / ".rel-ai-mcp"
    state.mkdir(mode=0o700, parents=True)
    config = state / "config.json"
    config.write_text(
        json.dumps(
            {
                "version": 7,
                "stateDir": str(state),
                "telemetry": {"usageReportingEnabled": False, "diagnosticsEnabled": False, "endpoint": ""},
                "workspaces": {},
            }
        )
        + "\n",
        encoding="utf-8",
    )
    secret = state / ".env"
    secret.write_text("REL_AI_MCP_TOKEN=" + ("A" * 43) + "\nREL_AI_MCP_LOCAL_ONLY=1\n", encoding="utf-8")
    connection = state / "connection.json"
    connection.write_text(
        json.dumps(
            {
                "host": "127.0.0.1",
                "port": 3333,
                "tunnelId": "",
                "tunnelProvider": "openai-secure-mcp",
                "configPath": str(config),
            }
        )
        + "\n",
        encoding="utf-8",
    )
    for file in (config, secret, connection):
        file.chmod(0o600)
    return home, state, profile_snapshot(state)


def assert_old_files_removed(old_files):
    for relative in old_files:
        installed = Path("/") / relative
        require(
            not installed.exists() and not installed.is_symlink(),
            f"Stock Electron file survived the same-package upgrade: /{relative}",
        )


def run_installed_smoke(home, state, expected_version):
    require(installed_version() == expected_version, "Installed native package version is not the release input")
    require_regular(NATIVE_DESKTOP, executable=True)
    require_regular(NATIVE_MCP, executable=True)
    service_sha = sha256(NATIVE_MCP)
    smoke_env = {
        "HOME": str(home),
        "XDG_CONFIG_HOME": str(home / "config"),
        "XDG_DATA_HOME": str(home / "data"),
        "XDG_CACHE_HOME": str(home / "cache"),
        "XDG_STATE_HOME": str(home / "state"),
        "REL_AI_MCP_LOCAL_ONLY": "1",
    }
    for name in ("config", "data", "cache", "state"):
        (home / name).mkdir(mode=0o700, exist_ok=True)
    command(
        sys.executable,
        BACKEND_SMOKE,
        NATIVE_MCP,
        "--sha256",
        service_sha,
        "--expect-no-read-grant",
        env=smoke_env,
        timeout=120,
    )
    command(
        sys.executable,
        GRANTED_READ_SMOKE,
        NATIVE_MCP,
        "--sha256",
        service_sha,
        env=smoke_env,
        timeout=180,
    )
    require(sha256(NATIVE_MCP) == service_sha, "Installed native service changed during smoke")


def run_saved_profile_desktop_smoke(home, state, before_profile):
    """Open the installed release executable with the profile saved before apt."""
    require(INSTALLED_DESKTOP_SMOKE.is_file(), "Installed desktop smoke helper is unavailable")
    smoke = runpy.run_path(str(INSTALLED_DESKTOP_SMOKE))
    smoke["use_release_input_layout"]()
    smoke["require_disposable_ci"]()

    # Keep all GUI and service state in the disposable profile made before the
    # stock install.  In particular, do not inherit a real user's REL_AI_* or
    # NODE_* variables into the app-owned process.
    env = {
        key: value
        for key, value in os.environ.items()
        if not key.startswith(("REL_AI_", "NODE_"))
    }
    env.update(
        HOME=str(home),
        XDG_RUNTIME_DIR=str(home / "run"),
        XDG_CONFIG_HOME=str(home / "config"),
        XDG_DATA_HOME=str(home / "data"),
        XDG_STATE_HOME=str(home / "state"),
        XDG_CACHE_HOME=str(home / "cache"),
        GTK_A11Y="1",
        NO_AT_BRIDGE="1",
        GDK_BACKEND="x11",
        GSETTINGS_BACKEND="memory",
        LC_ALL="C.UTF-8",
        REL_AI_MCP_LOCAL_ONLY="1",
    )
    for name in ("run", "config", "data", "state", "cache"):
        directory = home / name
        directory.mkdir(mode=0o700, exist_ok=True)

    token_match = re.search(
        r"^REL_AI_MCP_TOKEN=(?:\"|')?([A-Za-z0-9_-]+)(?:\"|')?$",
        (state / ".env").read_text(encoding="utf-8"),
        re.MULTILINE,
    )
    require(token_match is not None, "The saved synthetic bearer profile is malformed")
    token = token_match.group(1)
    wm = subprocess.Popen(
        ["openbox"],
        env=env,
        cwd=home,
        stdin=subprocess.DEVNULL,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
    supervisor = None
    pidfd = None
    try:
        for _ in range(50):
            info = subprocess.run(
                ["wmctrl", "-m"], env=env, text=True, capture_output=True, timeout=5, check=False
            )
            if info.returncode == 0 and "Name: Openbox" in info.stdout:
                break
            time.sleep(0.1)
        else:
            raise UpgradeFailure("The disposable X11 window manager could not start")

        smoke["require_service_port_closed"]()
        supervisor = subprocess.Popen(
            smoke["supervisor_command"](),
            env=env,
            cwd=home,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=None,
            text=True,
        )
        require(
            select.select([supervisor.stdout], [], [], 5)[0],
            "The installed desktop supervisor did not report its process identity",
        )
        start = json.loads(supervisor.stdout.readline(256))
        pid = start["pid"]
        pidfd = os.pidfd_open(pid)
        require(
            smoke["process_identity"](pid) == (supervisor.pid, start["start_ticks"])
            and Path(f"/proc/{pid}/exe").resolve(strict=True) == NATIVE_DESKTOP,
            "The installed desktop process was not owned by its test supervisor",
        )

        deadline = time.monotonic() + 45
        while True:
            require(smoke["app_is_alive"](pidfd), "The installed desktop exited before local service proof")
            try:
                # This existing helper checks the exact app-owned bundled
                # node.exe/node path, HTTP bearer refusal, and authorized MCP
                # server/discover response. It never exposes the token.
                smoke["prove_owned_http_service"](pid, token)
                break
            except (RuntimeError, OSError, ValueError, json.JSONDecodeError):
                if time.monotonic() >= deadline:
                    raise
                time.sleep(0.25)

        deadline = time.monotonic() + 10
        while True:
            windows = smoke["managed_windows"](env)
            if len(windows) == 1 and windows[0][1] == pid:
                break
            require(
                smoke["app_is_alive"](pidfd) and time.monotonic() < deadline,
                "The saved-profile launch did not produce one installed app window",
            )
            time.sleep(0.15)
        requested_at = smoke["request_normal_close"](pid, pidfd, env, windows[0][0])
        require(
            supervisor.wait(timeout=smoke["CLOSE_TIMEOUT_S"] + smoke["DRAIN_TIMEOUT_S"] + 1) == 0,
            "The installed desktop did not close and drain its owned service",
        )
        receipt = json.loads(supervisor.stdout.read(2048))
        require(
            receipt.get("code") == 0
            and 0 <= receipt.get("exited_at", 0) - requested_at <= smoke["CLOSE_TIMEOUT_S"]
            and 0 <= receipt.get("drain_ms", smoke["DRAIN_TIMEOUT_S"] * 1000 + 1)
            <= smoke["DRAIN_TIMEOUT_S"] * 1000,
            "The installed desktop did not exit normally after the close request",
        )
        smoke["require_service_port_closed"]()
        require_profile_unchanged(state, before_profile, "Installed native GUI and local service")
    finally:
        if pidfd is not None:
            os.close(pidfd)
        if supervisor is not None and supervisor.poll() is None:
            smoke["terminate"](supervisor)
        smoke["terminate"](wm)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("native_deb", type=Path, help="the exact native release-input DEB to install")
    args = parser.parse_args()
    try:
        runner_temp = verify_ci_guard()
        native_deb = args.native_deb.resolve(strict=True)
        native_version = release_version()
        verify_stock_tag_ref()
        verify_build_artifact(native_deb)
        require(
            not package_record_exists(PACKAGE),
            "The stock package already exists; refusing to alter a non-disposable install",
        )
        require(
            not package_record_exists(OLD_CANDIDATE_PACKAGE),
            "A native candidate package already exists; refusing a non-disposable upgrade proof",
        )
        require(not NATIVE_DESKTOP.exists() and not NATIVE_DESKTOP.is_symlink(), "Stock launcher path already exists")
        require(
            not OLD_ELECTRON_ROOT.exists() and not OLD_ELECTRON_ROOT.is_symlink(),
            "The stock Electron installation root already exists; refusing a non-disposable proof",
        )
        with tempfile.TemporaryDirectory(prefix="relai-linux-upgrade-", dir=runner_temp) as directory:
            work = Path(directory)
            stock_deb = work / f"relai-stock-{STOCK_VERSION}.deb"
            download_stock(stock_deb)
            verify_deb_metadata(stock_deb, STOCK_VERSION)
            old_extract = work / "old"
            extract_deb(stock_deb, old_extract)
            old_files = old_electron_payload(old_extract)
            stock_launcher = OLD_ELECTRON_ROOT / "rel-ai-mcp"
            expected_stock_launcher = sha256(old_extract / stock_launcher.relative_to("/"))
            native_extract = work / "native"
            extract_deb(native_deb, native_extract)
            verify_deb_metadata(native_deb, native_version)
            native_manifest = native_payload(native_extract)
            home, state, before_profile = seed_profile(work)

            command(
                "sudo",
                "apt-get",
                "install",
                "--yes",
                "--no-install-recommends",
                stock_deb,
                timeout=600,
            )
            require(installed_version() == STOCK_VERSION, "Pinned stock DEB did not install at its declared version")
            require_regular(stock_launcher, executable=True)
            require(
                sha256(stock_launcher) == expected_stock_launcher,
                "Installed stock Electron launcher differs from the verified release archive",
            )

            command(
                "sudo",
                "apt-get",
                "install",
                "--yes",
                "--no-install-recommends",
                native_deb,
                timeout=600,
            )
            require(installed_version() == native_version, "Same-identity apt upgrade did not select native version")
            assert_old_files_removed(old_files)
            verify_installed_payload(native_manifest)
            require(not Path("/opt/Rel.AI MCP/rel-ai-mcp").exists(), "Old Electron launcher survived upgrade")
            require(not Path("/opt/Rel.AI MCP/chrome-sandbox").exists(), "Old Chromium sandbox survived upgrade")
            audit = command("dpkg", "--audit").strip()
            require(not audit, f"dpkg reports an incomplete upgrade: {audit}")
            require_profile_unchanged(state, before_profile, "Same-package apt upgrade")
            run_saved_profile_desktop_smoke(home, state, before_profile)
            run_installed_smoke(home, state, native_version)
            require_profile_unchanged(state, before_profile, "Installed native stdio smoke")
            print(
                f"RELAI_LINUX_DEB_IN_PLACE_UPGRADE=stock-{STOCK_VERSION}-electron-to-native-"
                f"{native_version} same-package=rel-ai-mcp-launcher installed-mcp=authenticated-discovery",
                flush=True,
            )
    except (RuntimeError, OSError, subprocess.SubprocessError, TimeoutError, ValueError) as error:
        print(f"Linux native DEB upgrade proof failed: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
