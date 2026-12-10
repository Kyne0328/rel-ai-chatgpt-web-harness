#!/usr/bin/env python3
"""Launch the exact native AppImage via its ordinary FUSE entry point on hosted CI."""
import os
from pathlib import Path
import re
import runpy
import secrets
import stat
import subprocess
import sys
import tempfile
import time

smoke = runpy.run_path(str(Path(__file__).with_name("smoke-installed-native-desktop-linux.py")))
require = smoke["require"]
RESOURCE_PATH = "usr/libexec/rel-ai-mcp-launcher/resources"
DESKTOP_PATH = "usr/bin/rel-ai-mcp"
MCP_PATH = "usr/libexec/rel-ai-mcp-launcher/relai-mcp"
BACKEND_TESTS = Path(__file__).resolve().parents[1] / "rust-port/backend/tests"
EWMH_CLIENT_LIST_ERROR = "cannot get client list properties."
APP_LOG_LIMIT = 16 * 1024
APPIMAGE_STARTUP_STAGE_PREFIX = b"RELAI_APPIMAGE_STARTUP_FAILURE_STAGE="
APPIMAGE_STARTUP_STAGE_RE = re.compile(
    rb"(?m)^RELAI_APPIMAGE_STARTUP_FAILURE_STAGE="
    rb"(resource-root|package-verification|owned-service-start|window-build)\n"
)
APP_FAILURE_CATEGORIES = (
    "FUSE helper",
    "FUSE device access",
    "FUSE mount permission",
    "FUSE mount argument",
    "FUSE mount",
    "AppRun exec",
    "Tauri setup",
    "service resources",
    "missing library",
    "WebKit/display",
    "unknown startup failure",
)
APP_FAILURE_MARKERS = (
    ("FUSE helper", (b"no suitable fusermount", b"failed to exec $fusermount_prog")),
    ("FUSE device access", (b"failed to open /dev/fuse", b"cannot open /dev/fuse")),
    ("FUSE mount permission", (b"mount failed: operation not permitted",
                               b"mount failed: permission denied")),
    ("FUSE mount argument", (b"mount failed: invalid argument",)),
    ("FUSE mount", (b"failed to mount", b"cannot mount appimage", b"squashfuse", b"/dev/fuse", b"libfuse.so")),
    ("AppRun exec", (b"execv error", b"cannot run apprun")),
    ("missing library", (b"error while loading shared libraries", b"cannot open shared object file")),
    ("service resources", (b"relai-service-runtime.json", b"node-runtime", b"rel-ai-mcp-http.js",
                           b"native http service resource", b"resource root")),
    ("WebKit/display", (b"cannot open display", b"webkit", b"gtk", b"gdk", b"x11", b"wayland")),
    ("Tauri setup", (b"tauri", b"setup callback", b"failed to build webview")),
)


def _app_failure_category(payload):
    """Map bounded child output to a fixed, non-sensitive failure category."""
    lowered = payload[:APP_LOG_LIMIT].lower()
    for category, markers in APP_FAILURE_MARKERS:
        if any(marker in lowered for marker in markers):
            return category
    return APP_FAILURE_CATEGORIES[-1]


def _appimage_startup_failure_stage(payload):
    bounded = payload[:APP_LOG_LIMIT]
    if bounded.count(APPIMAGE_STARTUP_STAGE_PREFIX) != 1:
        return None
    matches = APPIMAGE_STARTUP_STAGE_RE.findall(bounded)
    if len(matches) != 1:
        return None
    return matches[0].decode("ascii")


def app_exit_diagnostic(log, *, phase, returncode):
    """Return bounded metadata without echoing arbitrary child output."""
    if returncode is None:
        exit_detail = "unknown exit status"
    elif returncode < 0:
        exit_detail = f"signal={-returncode}"
    else:
        exit_detail = f"exit={returncode}"
    log.flush()
    log.seek(0)
    payload = log.read(APP_LOG_LIMIT + 1)
    truncated = len(payload) > APP_LOG_LIMIT
    scanned_bytes = min(len(payload), APP_LOG_LIMIT)
    category = _app_failure_category(payload)
    startup_stage = None if truncated else _appimage_startup_failure_stage(payload)
    stage_detail = f", startup_stage={startup_stage}" if startup_stage else ""
    return (
        "AppImage exited before the mounted GUI could be verified "
        f"(phase={phase}, {exit_detail}, category={category}{stage_detail}, "
        f"scanned_bytes={scanned_bytes}, truncated={'true' if truncated else 'false'})."
    )


def managed_windows_when_ready(env, *, run=subprocess.run):
    """Read the EWMH client list, distinguishing startup from hard failures.

    Openbox can report its name before it has published _NET_CLIENT_LIST.  In
    that short window wmctrl exits 1 with this specific diagnostic.  Do not
    turn other wmctrl failures into an empty window list: those are real test
    failures and must remain visible to the bounded caller.
    """
    result = run(["wmctrl", "-lp"], env=env, text=True, capture_output=True,
                 timeout=5, check=False)
    if result.returncode:
        diagnostic = f"{result.stdout}\n{result.stderr}".lower()
        if result.returncode == 1 and EWMH_CLIENT_LIST_ERROR in diagnostic:
            return None
        detail = (result.stderr or result.stdout).strip() or f"exit {result.returncode}"
        raise RuntimeError(f"wmctrl -lp failed: {detail}")
    windows = []
    for row in result.stdout.splitlines():
        parts = row.split(maxsplit=4)
        if (len(parts) >= 4 and re.fullmatch(r"0x[0-9a-fA-F]+", parts[0])
                and parts[2].isdigit()):
            windows.append((int(parts[0], 16), int(parts[2])))
    return windows


def wait_for_ewmh(env, *, process=None, run=subprocess.run, sleep=time.sleep,
                  timeout=5):
    """Wait until Openbox and its EWMH client-list property are both usable."""
    deadline = time.monotonic() + timeout
    last_detail = "window manager properties were not ready"
    while time.monotonic() < deadline:
        if process is not None and process.poll() is not None:
            raise RuntimeError("Openbox exited before its EWMH properties were ready.")
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            break
        manager = run(["wmctrl", "-m"], env=env, text=True,
                      capture_output=True, timeout=min(5, max(0.1, remaining)), check=False)
        if manager.returncode == 0 and "Name: Openbox" in manager.stdout:
            windows = managed_windows_when_ready(env, run=run)
            if windows is not None:
                return windows
            last_detail = "Openbox is running but _NET_CLIENT_LIST is not published yet"
        else:
            last_detail = (manager.stderr or manager.stdout).strip() or \
                f"wmctrl -m exit {manager.returncode}"
        sleep(0.1)
    raise RuntimeError(f"Openbox/EWMH readiness timed out: {last_detail}")


def mounted_executable(pid, expected_sha, mount_parent):
    try:
        executable = Path(f"/proc/{pid}/exe").resolve(strict=True)
    except FileNotFoundError:
        return None
    mount = executable.parents[2] if len(executable.parents) > 2 else None
    if (mount is None or mount.parent != mount_parent
            or executable != mount / DESKTOP_PATH):
        return None
    require(os.statvfs(mount).f_flag & os.ST_RDONLY, "AppImage payload is not mounted read-only.")
    require(smoke["digest"](executable) == expected_sha, "AppImage launched a different desktop build.")
    return mount


def verify(image, expected_sha, mcp_sha):
    smoke["require_disposable_ci"]()
    require(all(re.fullmatch(r"[0-9a-f]{64}", value) for value in (expected_sha, mcp_sha)),
            "Supply the exact desktop and stdio SHA-256 values.")
    require(not image.is_symlink() and image.is_file() and os.access(image, os.X_OK),
            "Supply the exact executable AppImage.")
    require(stat.S_ISCHR(Path("/dev/fuse").stat().st_mode) and os.access("/dev/fuse", os.R_OK | os.W_OK),
            "Hosted runner has no usable FUSE device; extraction is not a substitute.")
    smoke["require_service_port_closed"]()
    with tempfile.TemporaryDirectory(prefix="relai-mounted-ci-") as tmp:
        home = Path(tmp).resolve()
        for leaf in ("mounts", "config", "data", "run", "state", "cache", ".rel-ai-mcp"):
            (home / leaf).mkdir(mode=0o700)
        profile = home / ".rel-ai-mcp"
        token = secrets.token_hex(32)
        fixtures = {profile / "config.json": b'{"version":7,"workspaces":{},"projectAccess":{"directFilesystem":true}}\n',
                    profile / ".env": f"REL_AI_MCP_TOKEN={token}\nREL_AI_MCP_LOCAL_ONLY=1\n".encode()}
        for path, data in fixtures.items():
            with os.fdopen(os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600), "wb") as stream:
                stream.write(data)
        env = {k: v for k, v in os.environ.items() if not k.startswith(("REL_AI_", "NODE_", "APPIMAGE", "APPDIR"))
               and k != "TARGET_APPIMAGE"}
        env.update(HOME=str(home), TMPDIR=str(home / "mounts"), XDG_RUNTIME_DIR=str(home / "run"),
                   XDG_CONFIG_HOME=str(home / "config"), XDG_DATA_HOME=str(home / "data"),
                   XDG_STATE_HOME=str(home / "state"), XDG_CACHE_HOME=str(home / "cache"),
                   GDK_BACKEND="x11", LC_ALL="C.UTF-8", REL_AI_MCP_LOCAL_ONLY="1")
        with tempfile.TemporaryFile() as log:
            wm = subprocess.Popen(["openbox"], env=env, cwd=home, stdout=log, stderr=log)
            app = pidfd = None
            try:
                # Openbox can answer `wmctrl -m` before publishing its EWMH
                # client list.  Wait for both properties before launching the
                # AppImage; the same bounded helper handles that race after
                # launch without hiding unrelated wmctrl failures.
                wait_for_ewmh(env, process=wm)
                phase = "mounted GUI startup"
                app = subprocess.Popen([image.resolve()], env=env, cwd=home, stdin=subprocess.DEVNULL,
                                       stdout=log, stderr=log)
                pidfd = os.pidfd_open(app.pid)
                deadline = time.monotonic() + 60
                while time.monotonic() < deadline:
                    returncode = app.poll()
                    if returncode is not None:
                        raise RuntimeError(app_exit_diagnostic(log, phase=phase, returncode=returncode))
                    windows = managed_windows_when_ready(env)
                    if windows is None:
                        time.sleep(0.1)
                        continue
                    if len(windows) == 1 and windows[0][1] == app.pid:
                        mount = mounted_executable(app.pid, expected_sha, home / "mounts")
                        if mount:
                            break
                    time.sleep(0.25)
                else:
                    raise RuntimeError("The ordinary AppImage entry did not create the mounted native window.")
                resources = mount / RESOURCE_PATH
                service_globals = smoke["prove_owned_http_service"].__globals__
                service_globals.update(SERVICE_NODE=resources / "node-runtime/node",
                                       SERVICE_ENTRY=resources / "bin/rel-ai-mcp-http.js")
                phase = "mounted local-service readiness"
                deadline = time.monotonic() + 15
                while True:
                    returncode = app.poll()
                    if returncode is not None:
                        raise RuntimeError(app_exit_diagnostic(log, phase=phase, returncode=returncode))
                    try:
                        smoke["prove_owned_http_service"](app.pid, token)
                        break
                    except (OSError, RuntimeError, ValueError):
                        if time.monotonic() >= deadline:
                            raise
                        time.sleep(0.25)
                canonical_mcp = mount / MCP_PATH
                for script, flags in (("backend-smoke.py", ["--expect-no-read-grant"]),
                                      ("backend-granted-read-smoke.py", [])):
                    subprocess.run([sys.executable, str(BACKEND_TESTS / script), str(canonical_mcp),
                                    "--sha256", mcp_sha, *flags], check=True, timeout=50, env=env, cwd=home)
                deadline = time.monotonic() + 5
                windows = None
                while time.monotonic() < deadline:
                    windows = managed_windows_when_ready(env)
                    if windows is not None:
                        break
                    time.sleep(0.1)
                require(windows is not None,
                        "Openbox lost its EWMH client-list property before the close request.")
                require(len(windows) == 1 and windows[0][1] == app.pid,
                        "Expected exactly one mounted AppImage window before the close request.")
                smoke["request_normal_close"](app.pid, pidfd, env, windows[0][0])
                require(app.wait(timeout=23) == 0, "Mounted app did not close normally.")
                smoke["require_service_port_closed"]()
                require(all(path.read_bytes() == data for path, data in fixtures.items()),
                        "Mounted app changed the saved synthetic profile.")
                deadline = time.monotonic() + 10
                while os.path.ismount(mount) and time.monotonic() < deadline:
                    time.sleep(0.1)
                require(not os.path.ismount(mount), "The AppImage mount did not drain after normal close.")
            finally:
                if pidfd is not None:
                    os.close(pidfd)
                if app is not None and app.poll() is None:
                    smoke["terminate"](app)
                smoke["terminate"](wm)
    print("RELAI_NATIVE_APPIMAGE_MOUNTED=desktop-sha256 gui bundled-service bearer-required stdio-metadata authorized-read normal-close unmounted",
          flush=True)


if __name__ == "__main__":
    if len(sys.argv) != 4:
        raise SystemExit("Usage: smoke-native-appimage-linux.py APPIMAGE DESKTOP_SHA256 MCP_SHA256")
    verify(Path(sys.argv[1]), sys.argv[2], sys.argv[3])
