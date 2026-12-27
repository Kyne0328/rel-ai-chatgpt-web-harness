#!/usr/bin/env python3
"""Launch the exact native AppImage via its ordinary FUSE entry point on hosted CI."""
import hashlib
import json
import os
from contextlib import contextmanager
from pathlib import Path
import re
import runpy
import secrets
import select
import shutil
import signal
import stat
import struct
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
smoke = runpy.run_path(str(ROOT / "scripts/smoke-installed-native-desktop-linux.py"))
require = smoke["require"]
RESOURCE_PATH = "usr/libexec/rel-ai-mcp-launcher/resources"
DESKTOP_PATH = "usr/bin/rel-ai-mcp"
MCP_PATH = "usr/libexec/rel-ai-mcp-launcher/relai-mcp"
BACKEND_TESTS = ROOT / "rust-port/backend/tests"
REPO = "Kyne0328/rel-ai-chatgpt-web-harness"
WORKFLOW = ".github/workflows/rust-native-appimage.yml"
REF = "refs/heads/rust-port"
CANDIDATE_RECEIPT = "native-appimage-release-input.candidate.json"
MAX_IMAGE = 1024 ** 3
MAX_FEED = 16 * 1024
EWMH_CLIENT_LIST_ERROR = "cannot get client list properties."
APP_LOG_LIMIT = 16 * 1024
APPIMAGE_STARTUP_STAGE_PREFIX = b"RELAI_APPIMAGE_STARTUP_FAILURE_STAGE="
APPIMAGE_STARTUP_STAGE_RE = re.compile(
    rb"(?m)^RELAI_APPIMAGE_STARTUP_FAILURE_STAGE="
    rb"(resource-root|package-verification|owned-service-start|window-build)\n"
)
LISTING_PREFIX = b"RELAI_APPIMAGE_LISTING="
LISTING_RESULT = re.compile(
    rb"(?m)^RELAI_APPIMAGE_LISTING=(checked|busy|timeout|dns|tls|transport|transport-io|transport-data|"
    rb"http-403|http-429|http-4xx|http-5xx|http-status|content-type|body-read|body-limit|"
    rb"metadata-json|metadata-contract)\n"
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


def original_mount_present(mount_id, *, device=None):
    # Kernel mount IDs avoid mistaking a path change for release of this mount.
    with open("/proc/self/mountinfo", "rb") as source:
        rows = source.read(4 * 1024 * 1024 + 1)
    require(len(rows) <= 4 * 1024 * 1024 and rows.endswith(b"\n"),
            "Cannot prove the original AppImage mount drained.")
    matches = [row.split() for row in rows.splitlines() if row.startswith(mount_id + b" ")]
    require(len(matches) <= 1, "The original AppImage mount ID is ambiguous.")
    if not matches:
        return False
    if device is not None:
        bound_device = f"{os.major(device)}:{os.minor(device)}".encode("ascii")
        require(len(matches[0]) > 5 and matches[0][2] == bound_device,
                "The mounted AppImage root is on a different device.")
    return True


def cleanup_without_masking(action, note):
    failure = sys.exception()
    try:
        action()
    except Exception:
        if failure is None:
            raise
        failure.add_note(note)


@contextmanager
def private_mount_parent():
    # Keep the FUSE subtree outside the recursively cleaned profile. The
    # pinned runtime unmounts and removes its own mountpoint. Never traverse
    # that subtree, even before the launched mount can be authenticated.
    parent = Path(tempfile.mkdtemp(prefix="relai-appimage-mounts-")).resolve()
    try:
        yield parent
    finally:
        cleanup_without_masking(parent.rmdir, "The private AppImage mount directory did not empty.")


def wait_for_owned_mount_drain(mount, mount_id, departed):
    deadline = time.monotonic() + 10
    death = departed.poll(10_000)
    require(len(death) == 1 and death[0][1] & select.POLLIN,
            "The original AppImage daemon did not exit.")
    while (original_mount_present(mount_id) or os.path.ismount(mount)) and time.monotonic() < deadline:
        time.sleep(0.1)
    require(not original_mount_present(mount_id) and not os.path.ismount(mount),
            "The original AppImage mount did not drain.")


def drain_failed_launch(app, pidfd, env, window, owned_mount):
    if app is None:
        return
    if app.poll() is None and window is not None and pidfd is not None:
        try:
            smoke["request_normal_close"](app.pid, pidfd, env, window)
            app.wait(timeout=23)
        except (OSError, RuntimeError, subprocess.SubprocessError):
            pass  # proceed to bounded failed-launch cleanup, never a passing proof
    smoke["terminate"](app)
    if owned_mount is not None:
        mount, mount_id, mounted_device, daemon_fd, departed = owned_mount
        # The pinned Type 2 runtime normally notices the dead launcher through
        # its keepalive pipe and exits its FUSE loop. If needed, send it the
        # same graceful signal, only via the already verified daemon pidfd.
        if not departed.poll(1_000) and original_mount_present(mount_id, device=mounted_device):
            try:
                signal.pidfd_send_signal(daemon_fd, signal.SIGTERM)
            except ProcessLookupError:
                pass
        wait_for_owned_mount_drain(mount, mount_id, departed)


def prepare_update_accessibility(env):
    # Observe only the disposable hosted session. Use the same external
    # AT-SPI controls as the installed Debian gate, not WebView IPC hooks.
    import gi
    gi.require_version("Atspi", "2.0")
    from gi.repository import Atspi, GLib
    observer_globals = smoke["wait_for_ui"].__globals__
    observer_globals.update(Atspi=Atspi, GLib=GLib)
    env.update(GTK_A11Y="1", NO_AT_BRIDGE="0")
    subprocess.run([
        "gdbus", "call", "--session", "--dest", "org.a11y.Bus", "--object-path",
        "/org/a11y/bus", "--method", "org.freedesktop.DBus.Properties.Set",
        "org.a11y.Status", "IsEnabled", "<true>",
    ], check=True, env=env, timeout=5, stdout=subprocess.DEVNULL)
    Atspi.set_timeout(1500, 15000)
    require(Atspi.init() in (0, 1), "Could not connect to the private AppImage accessibility bus.")
    return Atspi


def listing_readback(log):
    """Read only one fixed outcome. Never advance the live writers' shared offset."""
    try:
        data = os.pread(log.fileno(), APP_LOG_LIMIT + 1, 0)
    except (OSError, ValueError):
        return "not-observed"
    if len(data) > APP_LOG_LIMIT or data.count(LISTING_PREFIX) != 1:
        return "not-observed"
    match = LISTING_RESULT.search(data)
    return match[1].decode("ascii") if match else "not-observed"


def prove_appimage_update_check(pid, pidfd, atspi, log):
    for name in ("Settings", "Application"):
        link = smoke["wait_for_accessible_control"](pid, pidfd, name, 15, role=atspi.Role.LINK)
        smoke["click_accessible_control"](link)
    button = smoke["wait_for_accessible_control"](pid, pidfd, "Check for updates", 15)
    idle = "Check the official stable release channel for a native AppImage listing"
    smoke["wait_for_ui"](pid, pidfd, {idle}, 10)
    smoke["click_accessible_control"](button)
    # A failed transport is NOT a passing smoke. A future official native
    # role can be listed without ever making it verified or installable.
    release_results = {
        "Native AppImage updates are not available through this channel.",
        "No newer native AppImage is listed on this channel.",
        "its release proof has not been verified. No download is available here.",
    }
    try:
        smoke["wait_for_ui"](pid, pidfd, release_results, 25, match_any=True, timeout_readback={
            idle: "idle",
            "Checking official release listings…": "checking",
            "The official release channel could not be checked. Try again later.": "unavailable",
        })
    except RuntimeError as error:
        error.add_note(f"Mounted Settings native lookup: {listing_readback(log)}.")
        raise
    action_roles = (atspi.Role.PUSH_BUTTON, atspi.Role.LINK, atspi.Role.CHECK_BOX, atspi.Role.TOGGLE_BUTTON)
    for label in ("Download", "Install", "Restart and install"):
        require(not any(smoke["find_accessible_control"](pid, label, role, prefix=True)
                        for role in action_roles),
                "The read-only native update check exposed a download or install control.")


def verify(image, expected_sha, mcp_sha, *, substitute=None, check_updates=False):
    smoke["require_disposable_ci"]()
    require(not check_updates or substitute is None,
            "Only the canonical mounted input can prove Settings update checks.")
    require(all(re.fullmatch(r"[0-9a-f]{64}", value) for value in (expected_sha, mcp_sha)),
            "Supply the exact desktop and stdio SHA-256 values.")
    require(not image.is_symlink() and image.is_file() and os.access(image, os.X_OK),
            "Supply the exact executable AppImage.")
    require(stat.S_ISCHR(Path("/dev/fuse").stat().st_mode) and os.access("/dev/fuse", os.R_OK | os.W_OK),
            "Hosted runner has no usable FUSE device; extraction is not a substitute.")
    smoke["require_service_port_closed"]()
    with private_mount_parent() as mount_parent, tempfile.TemporaryDirectory(prefix="relai-mounted-ci-") as tmp:
        home = Path(tmp).resolve()
        for leaf in ("config", "data", "run", "state", "cache", ".rel-ai-mcp"):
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
        env.update(HOME=str(home), TMPDIR=str(mount_parent), XDG_RUNTIME_DIR=str(home / "run"),
                   XDG_CONFIG_HOME=str(home / "config"), XDG_DATA_HOME=str(home / "data"),
                   XDG_STATE_HOME=str(home / "state"), XDG_CACHE_HOME=str(home / "cache"),
                   GDK_BACKEND="x11", LC_ALL="C.UTF-8", REL_AI_MCP_LOCAL_ONLY="1")
        atspi = prepare_update_accessibility(env) if check_updates else None
        with tempfile.TemporaryFile() as log:
            wm = subprocess.Popen(["openbox"], env=env, cwd=home, stdout=log, stderr=log)
            app = pidfd = daemon_fd = window = owned_mount = None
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
                        mount = mounted_executable(app.pid, expected_sha, mount_parent)
                        if mount:
                            window = windows[0][0]
                            break
                    time.sleep(0.25)
                else:
                    raise RuntimeError("The ordinary AppImage entry did not create the mounted native window.")
                # Bind the live desktop's inherited file to this exact
                # image, including when the identical bytes have another name.
                held = Path(f"/proc/{app.pid}/fd/1022")
                require(held.samefile(image) and smoke["digest"](held) == smoke["digest"](image),
                        "Desktop does not hold the launched outer AppImage.")
                fdinfo = Path(f"/proc/{app.pid}/fdinfo/1022").read_text()
                flags = next((int(line.split()[1], 8) for line in fdinfo.splitlines()
                              if line.startswith("flags:")), None)
                require(flags is not None and flags & os.O_ACCMODE == os.O_RDONLY
                        and flags & os.O_CLOEXEC and not flags & os.O_PATH,
                        "AppImage file is not private and read-only.")
                mount_fd = Path(f"/proc/{app.pid}/fd/1023")
                require(mount_fd.samefile(mount), "The desktop mount descriptor names a different root.")
                record = os.getxattr(mount_fd, "user.relai.running-image-v1")
                require(len(record) == 32, "The mount did not identify its original daemon.")
                launcher, daemon, device, inode = struct.unpack("<4Q", record)
                outer = image.stat()
                require(launcher == app.pid and 1 < daemon <= 2**31 - 1 and daemon != launcher
                        and (device, inode) == (outer.st_dev, outer.st_ino),
                        "The FUSE daemon is not bound to the launched AppImage.")
                daemon_fd = os.pidfd_open(daemon)
                require(Path(f"/proc/{daemon}/exe").samefile(image),
                        "The actual daemon is not executing the original image.")
                departed = select.poll()
                departed.register(daemon_fd, select.POLLIN)
                require(not departed.poll(0), "The original daemon is already gone.")
                fdinfo = Path(f"/proc/{app.pid}/fdinfo/1023").read_bytes()
                mount_ids = re.findall(rb"(?m)^mnt_id:\t([1-9][0-9]*)$", fdinfo)
                mounted_device = mount_fd.stat().st_dev
                require(mounted_device == mount.stat().st_dev == (mount / DESKTOP_PATH).stat().st_dev
                        and mounted_device != outer.st_dev and len(mount_ids) == 1
                        and original_mount_present(mount_ids[0], device=mounted_device),
                        "Cannot identify the exact AppImage mount in this namespace.")
                owned_mount = (mount, mount_ids[0], mounted_device, daemon_fd, departed)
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
                if atspi is not None:
                    prove_appimage_update_check(app.pid, pidfd, atspi, log)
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
                if substitute is not None:
                    # Separate disposable copies only. Neither of the two
                    # receipt inputs can be the target of the negative test.
                    require(image.name == "stale-slot.AppImage" and substitute.parent == image.parent
                            and substitute.name == "same-bytes.AppImage"
                            and stat.S_IMODE(image.parent.stat().st_mode) == 0o700,
                            "The replacement probe requires its own private scratch files.")
                    require(not held.samefile(substitute)
                            and smoke["digest"](held) == smoke["digest"](substitute),
                            "The replacement probe requires the same bytes on a distinct inode.")
                    os.replace(substitute, image)
                    require(not held.samefile(image)
                            and smoke["digest"](held) == smoke["digest"](image),
                            "The live AppImage did not retain the original inode.")
                smoke["request_normal_close"](app.pid, pidfd, env, windows[0][0])
                require(app.wait(timeout=23) == 0, "Mounted app did not close normally.")
                log.flush()
                log.seek(0)
                report = log.read(APP_LOG_LIMIT + 1)
                required = 1 if substitute is None else 0
                lines = report.splitlines()
                require(len(report) <= APP_LOG_LIMIT
                        and lines.count(b"RELAI_NATIVE_APPIMAGE_SOURCE=held-at-start") == 1
                        and lines.count(b"RELAI_NATIVE_APPIMAGE_SOURCE=held-bytes-after-clean-drain") == required,
                        "Native AppImage custody did not match the ordinary or replaced slot.")
                smoke["require_service_port_closed"]()
                require(all(path.read_bytes() == data for path, data in fixtures.items()),
                        "Mounted app changed the saved synthetic profile.")
                wait_for_owned_mount_drain(mount, mount_ids[0], departed)
            except BaseException:
                cleanup_without_masking(lambda: drain_failed_launch(app, pidfd, env, window, owned_mount),
                                        "Failed-launch AppImage drain could not be verified.")
                raise
            finally:
                if daemon_fd is not None:
                    os.close(daemon_fd)
                if pidfd is not None:
                    os.close(pidfd)
                cleanup_without_masking(lambda: smoke["terminate"](wm), "The private window manager did not stop.")
                if atspi is not None:
                    cleanup_without_masking(atspi.exit, "The private accessibility observer did not stop.")
    if check_updates:
        print("RELAI_NATIVE_APPIMAGE_UPDATE_CHECK=mounted-settings explicit official-metadata-only", flush=True)
    if substitute is None:
        print("RELAI_NATIVE_APPIMAGE_MOUNTED=desktop-sha256 gui bundled-service bearer-required stdio-metadata authorized-read normal-close unmounted",
              flush=True)
    else:
        print("RELAI_NATIVE_APPIMAGE_SOURCE_REJECTED=same-bytes-different-inode", flush=True)


def file_identity(info):
    return (info.st_dev, info.st_ino, info.st_size, info.st_mtime_ns, info.st_ctime_ns)


@contextmanager
def hold_candidate_file(path, limit, *, executable=False):
    with os.fdopen(os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK), "rb") as held:
        info = os.fstat(held.fileno())
        require(stat.S_ISREG(info.st_mode) and info.st_nlink == 1 and info.st_uid == os.geteuid()
                and not info.st_mode & 0o7022 and 0 < info.st_size <= limit
                and (not executable or info.st_mode & 0o100),
                "The candidate input is not a bounded, owned regular file.")
        identity = file_identity(info)

        def unchanged():
            require(file_identity(os.fstat(held.fileno())) == identity
                    and file_identity(path.stat(follow_symlinks=False)) == identity,
                    "The candidate input changed during the release-input check.")

        digest = hashlib.sha256()
        remaining = info.st_size
        while remaining:
            chunk = held.read(min(remaining, 1024 * 1024))
            require(chunk, "The candidate input was truncated while measuring it.")
            digest.update(chunk)
            remaining -= len(chunk)
        descriptor = {"file": path.name, "size": info.st_size, "sha256": digest.hexdigest()}
        unchanged()
        held.seek(0)
        yield held, descriptor, unchanged
        unchanged()


def native_candidate_prefix(held, runtime_bytes, runtime_sha):
    runtime = held.read(runtime_bytes)
    require(len(runtime) == runtime_bytes and hashlib.sha256(runtime).hexdigest() == runtime_sha
            and runtime[:11] == b"\x7fELF\x02\x01\x01\x00AI\x02"
            and runtime[18:20] == b"\x3e\x00" and held.read(4) == b"hsqs",
            "The archive is not the pinned native Linux x64 AppImage.")
    held.seek(0)


def candidate_producer(env, commit):
    require(re.fullmatch(r"[0-9a-f]{40}", commit) and env.get("GITHUB_SHA") == commit
            and env.get("GITHUB_WORKFLOW_SHA") == commit and env.get("GITHUB_REPOSITORY") == REPO
            and env.get("GITHUB_WORKFLOW_REF") == f"{REPO}/{WORKFLOW}@{REF}" and env.get("GITHUB_REF") == REF
            and env.get("GITHUB_JOB") == "mounted-appimage"
            and env.get("GITHUB_EVENT_NAME") in ("push", "workflow_dispatch"),
            "The candidate receipt requires the exact checked-out native mounted workflow.")
    return {"repository": REPO, "workflow": WORKFLOW, "ref": REF, "commit": commit}


def candidate_record(producer, version, archive, feed, desktop_sha, mcp_sha, mounts):
    variant = "my-desktop.AppImage"
    expected_name = f"Rel.AI-MCP-{version}-linux-x64.AppImage"
    # Each witness is measured against the same held input bytes. An omitted
    # or repeated mount cannot certify a different layout.
    require(re.fullmatch(r"(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)", version)
            and archive["file"] == expected_name and feed["file"] == "latest-linux.yml"
            and mounts == [(expected_name, archive["sha256"]), (variant, archive["sha256"])]
            and all(re.fullmatch(r"[0-9a-f]{64}", value)
                    for value in (archive["sha256"], feed["sha256"], desktop_sha, mcp_sha)),
            "Native AppImage candidate identity or same-archive mount evidence is invalid.")
    return {
        "schemaVersion": 1,
        "kind": "native-linux-appimage-release-input-candidate",
        # This workflow has only contents:read. Even an exact matching record
        # is not signed authorization to offer, download, install or publish.
        "authorization": "none",
        "producer": producer,
        "platform": "linux",
        "arch": "x64",
        "version": version,
        "archive": archive,
        "feed": feed,
        "desktopSha256": desktop_sha,
        "mcpSha256": mcp_sha,
        "mountedAndClosed": [{"file": name, "sha256": digest} for name, digest in mounts],
    }


def candidate_receipt_bytes(observed):
    return (json.dumps(observed, sort_keys=True, separators=(",", ":")) + "\n").encode("ascii")


def verify_candidate_record(path, observed):
    expected = candidate_receipt_bytes(observed)
    with hold_candidate_file(path, MAX_FEED) as (held, _, _):
        require(held.read(MAX_FEED + 1) == expected,
                "The unsigned candidate receipt differs from this job's observed release input.")
    return expected


def verify_release_input(image, image_sha, desktop_sha, mcp_sha, feed_owner):
    smoke["require_disposable_ci"]()
    producer = candidate_producer(os.environ, subprocess.check_output(
        ["git", "rev-parse", "HEAD"], cwd=ROOT, text=True, timeout=10).strip())
    version = json.loads((ROOT / "release-manifest.json").read_bytes())["applicationVersion"]
    require(image.name == f"Rel.AI-MCP-{version}-linux-x64.AppImage",
            "The native candidate requires the canonical installed AppImage filename.")
    feed_path = image.with_name("latest-linux.yml")
    receipt_path = image.with_name(CANDIDATE_RECEIPT)
    require(image.parent.resolve() == image.parent and image.parent.stat().st_uid == os.geteuid()
            and stat.S_IMODE(image.parent.stat().st_mode) == 0o700 and not os.path.lexists(receipt_path),
            "Use a new private stage for native AppImage release input.")
    pins = runpy.run_path(str(ROOT / "scripts/package-native-desktop-appimage.py"))
    with hold_candidate_file(image, MAX_IMAGE, executable=True) as (held, archive, check_image):
        require(archive["sha256"] == image_sha, "The AppImage is not the exact measured packager output.")
        native_candidate_prefix(held, pins["RUNTIME_BYTES"], pins["RUNTIME_SHA"])
        with hold_candidate_file(feed_path, MAX_FEED) as (_, feed, check_feed):
            subprocess.run([feed_owner, image.parent, version, "--verify-native-appimage-feed"],
                           check=True, timeout=60, cwd=ROOT)
            check_image()
            check_feed()
            verify(image, desktop_sha, mcp_sha, check_updates=True)
            check_image()
            with tempfile.TemporaryDirectory(prefix="renamed-test-", dir=image.parent) as temporary:
                alternate = Path(temporary) / "my-desktop.AppImage"
                with alternate.open("xb") as output:
                    shutil.copyfileobj(held, output)
                alternate.chmod(0o700)
                with hold_candidate_file(alternate, MAX_IMAGE, executable=True) as (_, renamed, check_renamed):
                    require((renamed["size"], renamed["sha256"]) == (archive["size"], archive["sha256"]),
                            "The renamed AppImage is not an identical copy.")
                    verify(alternate, desktop_sha, mcp_sha)
                    check_renamed()
                    check_image()
                    check_feed()
                    mounts = [(archive["file"], archive["sha256"]), (renamed["file"], renamed["sha256"])]
                    observed = candidate_record(producer, version, archive, feed, desktop_sha, mcp_sha, mounts)
            with tempfile.TemporaryDirectory(prefix="replacement-test-", dir=image.parent) as temporary:
                stale = Path(temporary) / "stale-slot.AppImage"
                substitute = Path(temporary) / "same-bytes.AppImage"
                for target in (stale, substitute):
                    held.seek(0)
                    with target.open("xb") as output:
                        shutil.copyfileobj(held, output)
                    target.chmod(0o700)
                verify(stale, desktop_sha, mcp_sha, substitute=substitute)
                check_image()
                check_feed()
            owned_info = None
            try:
                with os.fdopen(os.open(receipt_path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600), "wb") as receipt:
                    owned_info = os.fstat(receipt.fileno())
                    receipt.write(candidate_receipt_bytes(observed))
                verified = verify_candidate_record(receipt_path, observed)
                check_image()
                check_feed()
            except BaseException:
                # Delete only the candidate receipt that this run created.
                if owned_info is not None and receipt_path.exists():
                    present = receipt_path.stat(follow_symlinks=False)
                    if (present.st_dev, present.st_ino) == (owned_info.st_dev, owned_info.st_ino):
                        receipt_path.unlink()
                raise
    print("RELAI_NATIVE_APPIMAGE_RENAMED=identical-bytes mounted normal-close unmounted", flush=True)
    print("RELAI_NATIVE_APPIMAGE_RELEASE_INPUT_CANDIDATE=" + verified.decode("ascii").strip(), flush=True)


if __name__ == "__main__":
    if len(sys.argv) != 6:
        raise SystemExit("Usage: smoke-native-appimage-linux.py APPIMAGE APPIMAGE_SHA256 DESKTOP_SHA256 MCP_SHA256 FEED_OWNER")
    verify_release_input(Path(sys.argv[1]), *sys.argv[2:])
