#!/usr/bin/env python3
"""Inspect the native DEB or prove its fresh/upgrade lifecycle on hosted CI.

The upgrade installs one pinned, owned stock Electron release without launching
it, then upgrades the same package identity to the exact supplied native DEB.
Neither lifecycle proof uses a production profile or connector.
"""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import runpy
import select
import signal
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
NATIVE_ACTION_RECEIPT = NATIVE_MCP.with_name("installed-actions.json")
NATIVE_DESKTOP = Path("/usr/bin/rel-ai-mcp")
NATIVE_DOCTOR = Path("/usr/bin/relai-mcp-config")
OLD_ELECTRON_ROOT = Path("/opt/Rel.AI MCP")
OLD_CANDIDATE_PACKAGE = "relai-mcp-native-cutover"
BACKEND_SMOKE = ROOT / "rust-port/backend/tests/backend-smoke.py"
GRANTED_READ_SMOKE = ROOT / "rust-port/backend/tests/backend-granted-read-smoke.py"
INSTALLED_DESKTOP_SMOKE = ROOT / "scripts/smoke-installed-native-desktop-linux.py"
DOCTOR_SMOKE = ROOT / "scripts/check-config-doctor-platform.py"
DEB_PACKAGER = ROOT / "scripts/package-native-desktop-linux.py"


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
    require(
        os.environ.get("GITHUB_REPOSITORY") == EXPECTED_REPOSITORY,
        "The proof is restricted to the first-party repository",
    )
    ref = os.environ.get("GITHUB_REF", "")
    manual_release = (
        ref.startswith("refs/heads/")
        and os.environ.get("GITHUB_EVENT_NAME") == "workflow_dispatch"
        and os.environ.get("GITHUB_WORKFLOW_REF")
        == f"{EXPECTED_REPOSITORY}/.github/workflows/release.yml@{ref}"
    )
    require(ref == "refs/heads/rust-port" or manual_release,
            "The proof requires the rust-port candidate or the manually dispatched release workflow")
    require(os.geteuid() != 0, "Run the proof as the hosted runner user, not root")
    runner_temp_value = os.environ.get("RUNNER_TEMP", "")
    require(runner_temp_value, "RUNNER_TEMP is unavailable")
    runner_temp = Path(runner_temp_value)
    require(runner_temp.is_dir() and not runner_temp.is_symlink(), "RUNNER_TEMP is unavailable")
    require(not os.path.lexists(NATIVE_DOCTOR), "Config Doctor is already installed; refusing a non-disposable proof")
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
        (NATIVE_DOCTOR.relative_to("/").as_posix(), True),
        (NATIVE_MCP.relative_to("/").as_posix(), True),
        (NATIVE_ACTION_RECEIPT.relative_to("/").as_posix(), False),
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
    canonical = extracted / NATIVE_MCP.relative_to("/")
    receipt = extracted / NATIVE_ACTION_RECEIPT.relative_to("/")
    require(receipt.stat().st_size <= 2048, "Native action custody receipt is too large")
    record = json.loads(receipt.read_text(encoding="utf-8"))
    require(isinstance(record, dict)
            and all(type(record.get(key)) is int for key in ("schemaVersion", "protocol", "size"))
            and record == {
        "schemaVersion": 1, "platform": "linux", "arch": "x64",
        "binary": "relai-mcp", "protocol": 2,
        "sha256": manifest[NATIVE_MCP.relative_to("/").as_posix()][0],
        "size": canonical.stat().st_size,
    }, "Native action custody seal is not bound to the canonical DEB executable")
    forbidden_files = {
        "electron", "electron.exe", "chrome", "chromium", "chrome-sandbox",
        "license.electron.txt", "licenses.chromium.html", "resources.pak", "chrome_crashpad_handler",
    }
    require(not (extracted / OLD_ELECTRON_ROOT.relative_to("/")).exists(), "Stock Electron install root in native DEB")
    for path in extracted.rglob("*"):
        require(not path.is_symlink(), f"Unexpected archive symlink: {path}")
        name = path.name.casefold()
        if name in {"@electron", "app.asar.unpacked"} or (
            path.is_file() and (name in forbidden_files or name.endswith(".asar"))
        ) or (path.is_dir() and name == "electron"):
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
    measured = sha256(native_deb)
    require(fields[0] == measured, "The downloaded native DEB failed its build hash receipt")
    return measured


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

    doctor_path = NATIVE_DOCTOR.relative_to("/").as_posix()
    doctor_sha, doctor_mode = manifest[doctor_path]
    require(doctor_mode == 0o755 and NATIVE_DOCTOR.stat().st_uid == 0,
            "The installed Config Doctor is not a root-owned ordinary executable")
    package_files = command("dpkg-query", "-L", PACKAGE).splitlines()
    require(str(NATIVE_DOCTOR) in package_files, "The release DEB does not own the installed Config Doctor path")
    require(str(NATIVE_ACTION_RECEIPT) in package_files and str(NATIVE_MCP) in package_files
            and NATIVE_ACTION_RECEIPT.stat().st_uid == NATIVE_MCP.stat().st_uid == 0,
            "The installed canonical action executable and seal are not root-owned by the DEB")
    receipt = command(sys.executable, DOCTOR_SMOKE, "--expect", "linux",
                      "--binary", NATIVE_DOCTOR, "--sha256", doctor_sha)
    print(f"RELAI_INSTALLED_DEB_CONFIG_DOCTOR={receipt.strip()}", flush=True)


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


def seed_profile(work, *, workspaces=None):
    home = work / "home"
    home.mkdir(mode=0o700)
    state = home / ".rel-ai-mcp"
    state.mkdir(mode=0o700, parents=True)
    config = state / "config.json"
    config.write_text(
        json.dumps(
            {
                "version": 7,
                "stateDir": str(state),
                "telemetry": {"usageReportingEnabled": False, "diagnosticsEnabled": False, "endpoint": ""},
                "workspaces": workspaces or {},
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
    verify_no_node_stdio = runpy.run_path(str(DEB_PACKAGER))["verify_released_node_stdio_payload"]
    verify_no_node_stdio(NATIVE_MCP.parent / "resources")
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
    print(f"RELAI_INSTALLED_DEB_STDIO=rust-canonical sha256={service_sha} legacy-relai-node-stdio=absent", flush=True)


def cleanup_step(label, callback, *args):
    # Cleanup failure is fatal on success. On failure, report it separately
    # without replacing the actual failed assertion (or logging profile data).
    failing = sys.exc_info()[1] is not None
    try:
        callback(*args)
    except Exception as secondary:
        if not failing:
            raise
        detail = type(secondary).__name__
        if isinstance(secondary, OSError):
            detail += f" errno={secondary.errno}"
        print(f"Additional DEB proof cleanup failure ({label}): {detail}", file=sys.stderr)


def drain_failed_upgrade(smoke, supervisor, pid, pidfd, env, closing):
    """Failure only: keep the original subreaper and Openbox until app exit."""
    # The caller verified the installed executable, parent and start ticks
    # after opening this pidfd. Never target a window or PID by name alone.
    if not closing and smoke["app_is_alive"](pidfd):
        try:
            windows = smoke["managed_windows"](env)
            require(len(windows) == 1 and windows[0][1] == pid, "No owned upgrade window available.")
            smoke["request_normal_close"](pid, pidfd, env, windows[0][0])
            closing = True
        except (RuntimeError, OSError, subprocess.SubprocessError):
            # There may not yet be a window. Only the already failed proof
            # can reach this path; no termination can satisfy a close gate.
            closing = False
    if smoke["app_is_alive"](pidfd) and (
            not closing or not select.select([pidfd], [], [], smoke["CLOSE_TIMEOUT_S"])[0]):
        try:
            signal.pidfd_send_signal(pidfd, signal.SIGTERM)
        except ProcessLookupError:
            pass
    require(supervisor.wait(timeout=smoke["DRAIN_TIMEOUT_S"] + 1) == 0
            and not smoke["app_is_alive"](pidfd), "Failed upgrade did not drain its owned desktop.")


def run_saved_profile_desktop_smoke(home, state, before_profile, *, smoke, project, native_extract, native_deb,
                                    withheld_origin=None):
    """Open the installed release executable with the profile saved before apt."""
    smoke["use_release_input_layout"]()
    smoke["require_disposable_ci"]()
    if withheld_origin is not None:
        smoke["enable_withheld_observer"](withheld_origin)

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

    with tempfile.TemporaryDirectory(prefix="retired-bootstrap-", dir=home) as pristine:
        entry_sha, http_sha, profile_sha = smoke["prove_retired_node_local_setup"](Path(pristine), native_extract)
    smoke["install_disposable_browser_xauthority"](home, env)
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
    verified_pid = None
    closing = False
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
            env={**env, "REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH": "1"},
            cwd=home,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=None,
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

        verified_pid = pid
        deadline = time.monotonic() + 45
        while True:
            require(smoke["app_is_alive"](pidfd), "The installed desktop exited before local service proof")
            try:
                # This existing helper checks the exact app-owned bundled
                # node.exe/node path, HTTP bearer refusal, and authorized MCP
                # server/discover response. It never exposes the token.
                node_pid = smoke["prove_owned_http_service"](pid, token)
                break
            except (RuntimeError, OSError, ValueError, json.JSONDecodeError):
                if time.monotonic() >= deadline:
                    raise
                time.sleep(0.25)

        owner = smoke["selected_deb_read_owner"](home, native_extract)
        require(owner is not None, "The ordinary DEB must select canonical Rust Read.")
        # New post-adoption Work only. Never reseal a pre-upgrade Work ID.
        observations, uri_work = smoke["prove_selected_deb_read"](node_pid, token, project, owner, state)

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
        closing = True
        require(
            supervisor.wait(timeout=smoke["CLOSE_TIMEOUT_S"] + smoke["DRAIN_TIMEOUT_S"] + 1) == 0,
            "The installed desktop did not close and drain its owned service",
        )
        receipt = smoke["read_supervisor_receipt"](supervisor.stdout)
        require(
            receipt.get("code") == 0
            and 0 <= receipt.get("exited_at", 0) - requested_at <= smoke["CLOSE_TIMEOUT_S"]
            and 0 <= receipt.get("drain_ms", smoke["DRAIN_TIMEOUT_S"] * 1000 + 1)
            <= smoke["DRAIN_TIMEOUT_S"] * 1000,
            "The installed desktop did not exit normally after the close request",
        )
        smoke["require_service_port_closed"]()
        require(receipt.get("rust_bootstraps") == 0, "The upgraded saved profile unexpectedly ran local bootstrap.")
        require_profile_unchanged(state, before_profile, "Installed native GUI and local service")
        smoke["report_installed_read"](observations, receipt, owner, native_deb, "upgrade")
        smoke["prove_installed_desktop_open_uri"](home, env, token, owner, native_deb, "upgrade", uri_work)
        require_profile_unchanged(state, before_profile, "Installed Desktop Open URI verification")
        smoke["prove_installed_desktop_reveal"](home, env, project, state, token, owner, native_deb, "upgrade", uri_work)
        smoke["prove_installed_desktop_open_path"](home, env, token, owner, native_deb, "upgrade", uri_work)
        require_profile_unchanged(state, before_profile, "Installed Desktop Reveal verification")
        smoke["prove_installed_desktop_application"](home, env, token, owner, native_deb, "upgrade", uri_work)
        require_profile_unchanged(state, before_profile, "Installed Desktop Launch Application verification")
        smoke["prove_installed_workspace_queue"](home, env, project, token, owner, native_extract, native_deb, "upgrade")
        require_profile_unchanged(state, before_profile, "Installed Workspace Queue verification")
        archive_sha = sha256(native_deb)
        print(f"RELAI_INSTALLED_DEB_LOCAL_SETUP_OWNER=upgrade archive={archive_sha} cli={entry_sha} "
              "retired-node-flags-refused no-state-writes rust-bootstrap=0 saved-profile-unchanged", flush=True)
        print(f"RELAI_INSTALLED_DEB_CONNECTOR_PUBLISH=upgrade archive={archive_sha} "
              f"http={http_sha} profile={profile_sha} "
              "rust-owned-launch alternate-port-no-node-publish saved-profile-unchanged", flush=True)
    finally:
        if supervisor is not None and supervisor.poll() is None:
            if verified_pid is not None and sys.exc_info()[1] is not None:
                cleanup_step("desktop drain", drain_failed_upgrade, smoke, supervisor, verified_pid, pidfd, env, closing)
            cleanup_step("supervisor", smoke["terminate"], supervisor)
        if pidfd is not None:
            cleanup_step("pidfd", os.close, pidfd)
        cleanup_step("window manager", smoke["terminate"], wm)


def verify_disposable_install_paths():
    for package in (PACKAGE, OLD_CANDIDATE_PACKAGE):
        require(not package_record_exists(package),
                f"{package} already has a package record; refusing a non-disposable install")
    for path in (NATIVE_DESKTOP, NATIVE_MCP.parent, OLD_ELECTRON_ROOT):
        require(not os.path.lexists(path), f"Install path already exists; refusing a non-disposable install: {path}")


def install_package(deb):
    command("sudo", "apt-get", "install", "--yes", "--no-install-recommends", deb, timeout=600)


def verify_installed_native(manifest, version):
    require(installed_version() == version, "apt did not select the exact native DEB version")
    verify_installed_payload(manifest)
    require(not os.path.lexists(OLD_ELECTRON_ROOT / "rel-ai-mcp"), "Old Electron launcher survived installation")
    require(not os.path.lexists(OLD_ELECTRON_ROOT / "chrome-sandbox"), "Old Chromium sandbox survived installation")
    audit = command("dpkg", "--audit").strip()
    require(not audit, f"dpkg reports an incomplete installation: {audit}")


def prove_fresh_deb(native_deb, manifest, version, work, *, withheld_origin=None):
    install_package(native_deb)
    verify_installed_native(manifest, version)
    # The outside observer uses a disposable HOME and also exercises the
    # previously unconfigured profile through the actual installed dashboard.
    proof_options = (["--withheld-read-proof", "--withheld-observer-origin", withheld_origin]
                     if withheld_origin is not None else [])
    print(command(sys.executable, INSTALLED_DESKTOP_SMOKE, "--release-input", *proof_options,
                  "--archive-extract", work / "native", "--archive", native_deb,
                  manifest[NATIVE_DESKTOP.relative_to("/").as_posix()][0],
                  env={"HOME": str(work), "TMPDIR": str(work)}, timeout=300), end="", flush=True)
    home, state, before_profile = seed_profile(work)
    run_installed_smoke(home, state, version)
    require_profile_unchanged(state, before_profile, "Installed native stdio smoke")
    print(f"RELAI_LINUX_DEB_FRESH=native-{version} package={PACKAGE} launch=normal installed-mcp=authenticated-discovery",
          flush=True)


def prove_deb_upgrade(native_deb, manifest, version, work, *, withheld_origin=None):
    verify_stock_tag_ref()
    stock_deb = work / f"relai-stock-{STOCK_VERSION}.deb"
    download_stock(stock_deb)
    verify_deb_metadata(stock_deb, STOCK_VERSION)
    old_extract = work / "old"
    extract_deb(stock_deb, old_extract)
    old_files = old_electron_payload(old_extract)
    stock_launcher = OLD_ELECTRON_ROOT / "rel-ai-mcp"
    expected_stock_launcher = sha256(old_extract / stock_launcher.relative_to("/"))
    # Create the profile and its legitimate test workspace before either
    # install. The selected proof never rewrites those durable inputs.
    require(INSTALLED_DESKTOP_SMOKE.is_file(), "Installed desktop smoke helper is unavailable")
    smoke = runpy.run_path(str(INSTALLED_DESKTOP_SMOKE))
    project = work / "saved-project"
    project.mkdir(mode=0o700)
    home, state, before_profile = seed_profile(work, workspaces={smoke["PROJECT_ALIAS"]: {"path": str(project)}})

    install_package(stock_deb)
    require(installed_version() == STOCK_VERSION, "Pinned stock DEB did not install at its declared version")
    require_regular(stock_launcher, executable=True)
    require(sha256(stock_launcher) == expected_stock_launcher,
            "Installed stock Electron launcher differs from the verified release archive")

    install_package(native_deb)
    assert_old_files_removed(old_files)
    verify_installed_native(manifest, version)
    require_profile_unchanged(state, before_profile, "Same-package apt upgrade")
    run_saved_profile_desktop_smoke(home, state, before_profile, smoke=smoke,
                                    project=project, native_extract=work / "native", native_deb=native_deb,
                                    withheld_origin=withheld_origin)
    run_installed_smoke(home, state, version)
    require_profile_unchanged(state, before_profile, "Installed native stdio smoke")
    print(f"RELAI_LINUX_DEB_IN_PLACE_UPGRADE=stock-{STOCK_VERSION}-electron-to-native-"
          f"{version} same-package={PACKAGE} installed-mcp=authenticated-discovery", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--inspect", action="store_true", help="verify the archive and receipt without installing")
    mode.add_argument("--fresh-install", action="store_true", help="prove a clean install in hosted CI")
    parser.add_argument("--sbom-out", type=Path, help="write the exact archive inventory during inspection")
    parser.add_argument("native_deb", type=Path, help="the exact native release DEB")
    parser.add_argument("--withheld-read-proof", action="store_true", help="CI-only private-namespace owner-loss proof")
    parser.add_argument("--withheld-observer-origin", help=argparse.SUPPRESS)
    args = parser.parse_args()
    if (args.withheld_read_proof and args.inspect) or (args.withheld_observer_origin and not args.withheld_read_proof):
        parser.error("withheld proof requires an explicit installed lifecycle")
    if args.sbom_out and not args.inspect:
        parser.error("--sbom-out requires --inspect")
    try:
        runner_temp = None if args.inspect else verify_ci_guard()
        if args.withheld_read_proof:
            smoke = runpy.run_path(str(INSTALLED_DESKTOP_SMOKE))
            if args.withheld_observer_origin is None:
                return smoke["isolate_deb_observer"](__file__, sys.argv[1:])
            smoke["verify_withheld_observer"](args.withheld_observer_origin)
        require_regular(args.native_deb)
        native_deb = args.native_deb.resolve(strict=True)
        version = release_version()
        verify_build_artifact(native_deb)
        verify_deb_metadata(native_deb, version)
        if not args.inspect:
            verify_disposable_install_paths()
        temporary = tempfile.TemporaryDirectory(prefix="relai-linux-deb-proof-", dir=runner_temp)
        try:
            work = Path(temporary.name)
            native_extract = work / "native"
            extract_deb(native_deb, native_extract)
            manifest = native_payload(native_extract)
            if args.inspect:
                if args.sbom_out:
                    command("node", ROOT / "scripts/verify-node-service-resources.mjs", "--root",
                            native_extract / NATIVE_MCP.parent.relative_to("/") / "resources",
                            "--platform", "linux", "--arch", "x64", timeout=180)
                    make_sbom = runpy.run_path(str(ROOT / "scripts/native-linux-deb-sbom.py"))["native_deb_sbom"]
                    sbom = make_sbom(native_deb, native_extract, version, deb_field(native_deb, "Depends"))
                    with args.sbom_out.open("x", encoding="utf-8") as output:
                        json.dump(sbom, output, indent=2)
                        output.write("\n")
                print(f"RELAI_LINUX_DEB_NATIVE_ARCHIVE=package={PACKAGE} version={version} sha256={sha256(native_deb)}")
            elif args.fresh_install:
                prove_fresh_deb(native_deb, manifest, version, work, withheld_origin=args.withheld_observer_origin)
            else:
                prove_deb_upgrade(native_deb, manifest, version, work, withheld_origin=args.withheld_observer_origin)
        finally:
            cleanup_step("proof directory", temporary.cleanup)
    except (RuntimeError, OSError, subprocess.SubprocessError, TimeoutError, ValueError) as error:
        print(f"Linux native DEB proof failed: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
