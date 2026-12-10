#!/usr/bin/env python3
"""Observe the installed production binary using X11 and AT-SPI, not app test hooks."""
import argparse
import ctypes
import errno
import hashlib
from http.client import HTTPConnection
import json
import os
from pathlib import Path
import re
import select
import secrets
import socket
import subprocess
import sys
import tempfile
import time

BINARY = Path("/usr/bin/relai-desktop")
LAUNCHER = Path("/usr/share/applications/com.relai.mcp.Native.desktop")
PACKAGE = "relai-mcp-native-cutover"
RELEASE_INPUT = False
SERVICE_ROOT = Path("/usr/libexec") / PACKAGE / "resources"
SERVICE_NODE = SERVICE_ROOT / "node-runtime/node"
SERVICE_ENTRY = SERVICE_ROOT / "bin/rel-ai-mcp-http.js"
LOOPBACK = "127.0.0.1"
SERVICE_PORT = 3333
DRAIN_TIMEOUT_S = 8
CLOSE_TIMEOUT_S = 15
PR_SET_CHILD_SUBREAPER = 36
PROJECT_ALIAS = "RelaiLinuxProjectsProof"
EXPECTED_TEXT = {"Configuration is healthy.", "1 configured project", PROJECT_ALIAS, "Access outside projects: On"}


def use_release_input_layout():
    global BINARY, LAUNCHER, PACKAGE, SERVICE_ROOT, SERVICE_NODE, SERVICE_ENTRY, RELEASE_INPUT
    RELEASE_INPUT = True
    BINARY = Path("/usr/bin/rel-ai-mcp")
    LAUNCHER = Path("/usr/share/applications/com.relai.mcp.desktop")
    PACKAGE = "rel-ai-mcp-launcher"
    SERVICE_ROOT = Path("/usr/libexec") / PACKAGE / "resources"
    SERVICE_NODE = SERVICE_ROOT / "node-runtime/node"
    SERVICE_ENTRY = SERVICE_ROOT / "bin/rel-ai-mcp-http.js"


def supervisor_command():
    command = [sys.executable, "-I", str(Path(__file__).resolve()), "--supervise-owned-desktop"]
    if RELEASE_INPUT:
        command.append("--release-input")
    return command


def match_ui(content, expected=EXPECTED_TEXT):
    # Accessible text may include siblings, but "11 configured projects"
    # must never satisfy the single configured project assertion.
    return {term for term in expected
            if re.search(r"(?<![A-Za-z0-9])" + re.escape(term) + r"(?![A-Za-z0-9])", content)}


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def require_disposable_ci():
    require(os.environ.get("GITHUB_ACTIONS") == "true"
            and os.environ.get("RUNNER_ENVIRONMENT") == "github-hosted" and os.geteuid() != 0
            and os.environ.get("DISPLAY") and os.environ.get("DBUS_SESSION_BUS_ADDRESS")
            and os.environ.get("GSETTINGS_BACKEND") == "memory",
            "This gate requires the disposable unprivileged hosted CI display and D-Bus session.")


def become_subreaper():
    # Linux PR_SET_CHILD_SUBREAPER, scoped to the one test supervisor.
    # Its only original child is the packaged app, not X11, D-Bus or a shell.
    libc = ctypes.CDLL(None, use_errno=True)
    if libc.prctl(PR_SET_CHILD_SUBREAPER, ctypes.c_ulong(1), 0, 0, 0) != 0:
        errno = ctypes.get_errno()
        raise OSError(errno, os.strerror(errno))


def drain_adopted_children(timeout):
    began = time.monotonic()
    count = 0
    # waitpid can only reap an exited child owned by this supervisor.
    # Even descendants in another session are adopted here as they detach.
    while True:
        try:
            pid, _ = os.waitpid(-1, os.WNOHANG)
        except ChildProcessError:  # ECHILD: no still-running or exited descendants left
            return count, round((time.monotonic() - began) * 1000)
        if pid:
            count += 1
        if time.monotonic() - began >= timeout:
            raise RuntimeError(f"Installed app still has owned subprocesses after {timeout}s; no signals sent.")
        if not pid:
            time.sleep(0.025)


def process_identity(pid):
    # Linux /proc/pid/stat fields 4 and 22, after the parenthesized command.
    stat = Path(f"/proc/{pid}/stat").read_bytes().rpartition(b") ")[2].split()
    return int(stat[1]), int(stat[19])


def supervise_owned_desktop():
    require_disposable_ci()
    become_subreaper()
    # The receipt channel belongs to the supervisor, not the application.
    with tempfile.TemporaryFile() as log:
        process = subprocess.Popen([BINARY], stdin=subprocess.DEVNULL, stdout=log, stderr=log)
        _, start_ticks = process_identity(process.pid)
        print(json.dumps({"pid": process.pid, "start_ticks": start_ticks}), flush=True)
        exit_code = process.wait(timeout=115)
        exited_at = time.monotonic()
        log.seek(0)
        owner_marker = b"[relai-desktop] pristine local setup committed by Rust"
        bootstrap_count = log.read(64 * 1024).splitlines().count(owner_marker)
    reaped, drain_ms = drain_adopted_children(DRAIN_TIMEOUT_S)
    print(json.dumps({"code": exit_code, "exited_at": exited_at, "reaped": reaped,
                      "drain_ms": drain_ms, "rust_bootstraps": bootstrap_count},
                     sort_keys=True), flush=True)


def require_service_port_closed():
    with socket.socket() as probe:
        probe.settimeout(1)
        require(probe.connect_ex((LOOPBACK, SERVICE_PORT)) == errno.ECONNREFUSED,
                "The fixed local service port was not closed.")


def local_service_request(method, route, *, token=None, payload=None):
    headers = {"Accept": "application/json, text/event-stream"}
    if token is not None:
        headers["Authorization"] = f"Bearer {token}"
    content = None
    if payload is not None:
        headers.update({"Content-Type": "application/json", "MCP-Method": payload["method"],
                        "MCP-Protocol-Version": "2026-07-28"})
        content = json.dumps(payload).encode()
    connection = HTTPConnection(LOOPBACK, SERVICE_PORT, timeout=5)
    try:
        connection.request(method, route, body=content, headers=headers)
        response = connection.getresponse()
        body = response.read(262145)
        require(len(body) <= 262144, "Unexpected oversized response from local fixture.")
        return response.status, body
    finally:
        connection.close()


def prove_owned_http_service(pid, token):
    require(SERVICE_NODE.is_file() and SERVICE_ENTRY.is_file(),
            "Installed package is missing the local service or its pinned runtime.")
    owned_nodes = []
    # /proc/<pid>/task/<tid>/children is per thread. Initial startup may spawn
    # on the GUI thread; dashboard actions spawn on Tauri's blocking executor.
    # Union all task lists, then independently verify the process parent below.
    children = set()
    for task in Path(f"/proc/{pid}/task").iterdir():
        try:
            children.update((task / "children").read_text().split())
        except FileNotFoundError:
            continue  # An unrelated task thread may have exited mid-snapshot.
    for child in children:
        require(child.isdecimal(), "Invalid child identity in the app process record.")
        proc = Path("/proc") / child
        try:
            if (proc / "exe").resolve(strict=True) != SERVICE_NODE.resolve(strict=True):
                continue
            argv = (proc / "cmdline").read_bytes().rstrip(b"\0").split(b"\0")
            require(len(argv) >= 2 and argv[1] == os.fsencode(SERVICE_ENTRY),
                    "The bundled runtime launched a different service entry.")
            require(process_identity(int(child))[0] == pid,
                    "The installed desktop does not own the bundled service process.")
            owned_nodes.append(child)
        except FileNotFoundError:
            continue  # A transient non-service child may already have exited.
    require(len(owned_nodes) == 1, "The installed desktop did not start exactly one bundled service.")

    prove_local_service_access(token)
    print("RELAI_INSTALLED_DEB_NATIVE_SERVICE=owned-bundled-node bearer-required mcp-discover", flush=True)


def prove_local_service_access(token):
    status, body = local_service_request("GET", "/health")
    require(status == 200 and json.loads(body).get("auth") == "bearer",
            "The app-owned service did not report bearer-authenticated mode.")
    discovery = {"jsonrpc": "2.0", "id": 1, "method": "server/discover", "params": {"_meta": {
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientInfo": {"name": "native-installed-fixture", "version": "1.0.0"},
        "io.modelcontextprotocol/clientCapabilities": {},
    }}}
    denied, _ = local_service_request("POST", "/mcp", payload=discovery)
    require(denied == 401, "The installed service allowed a request without the saved bearer.")
    admitted, body = local_service_request("POST", "/mcp", token=token, payload=discovery)
    if not body.startswith(b"{"):
        data = [line[5:].strip() for line in body.splitlines() if line.startswith(b"data:")]
        require(len(data) == 1, "Expected one MCP discovery response.")
        body = data[0]
    result = json.loads(body)
    require(admitted == 200 and result.get("id") == 1 and
            "tools" in result.get("result", {}).get("capabilities", {}),
            "The installed service did not complete authorized MCP discovery.")


def app_is_alive(pidfd):
    return not select.select([pidfd], [], [], 0)[0]


def digest(file):
    with file.open("rb") as body:
        return hashlib.file_digest(body, "sha256").hexdigest()


def terminate(process):
    if process.poll() is not None:
        return
    process.terminate()
    try:
        process.wait(timeout=5)
    except subprocess.TimeoutExpired:
        process.kill()
        process.wait(timeout=5)


def visible_texts(app, expected=EXPECTED_TEXT):
    seen = set()
    pending = [app]
    for _ in range(400):
        if not pending:
            break
        node = pending.pop()
        if node is None:
            continue
        states = node.get_state_set()
        if states.contains(Atspi.StateType.VISIBLE) and states.contains(Atspi.StateType.SHOWING):
            name = node.get_name() or ""
            seen.update(match_ui(name, expected))
            text = node.get_text_iface()
            if text is not None:
                # PyGI returns an Accessible wrapper here; its get_text() is
                # an interface accessor, not the Text method that reads a range.
                length = Atspi.Text.get_character_count(text)
                if length > 0:
                    content = Atspi.Text.get_text(text, 0, min(length, 4096)) or ""
                    seen.update(match_ui(content, expected))
        if seen == expected:
            break
        pending.extend(node.get_child_at_index(i) for i in range(min(node.get_child_count(), 64)))
    return seen


def wait_for_ui(pid, pidfd, expected=EXPECTED_TEXT, timeout=45):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        require(app_is_alive(pidfd), "Installed desktop exited before the dashboard rendered.")
        try:
            desktop = Atspi.get_desktop(0)
            if desktop is None:
                time.sleep(0.25)
                continue
            for i in range(desktop.get_child_count()):
                app = desktop.get_child_at_index(i)
                if app and app.get_process_id() == pid and visible_texts(app, expected) == expected:
                    return
        except GLib.Error:
            pass  # a widget may have changed during a refresh; retry within the deadline
        time.sleep(0.25)
    raise RuntimeError("The installed WebView did not show the expected native dashboard state.")


def prepare_directory_handler(home, env):
    # An isolated registered OS handler, not an injected app command. Refuse
    # to click until GIO independently confirms that this fixture is selected.
    applications = home / "data" / "applications"
    applications.mkdir()
    name = "relai-fixture-directory.desktop"
    helper = home / "capture_folder.py"
    receipt = home / "opened.json"
    helper.write_text("import json, pathlib, sys\n"
                      "f = pathlib.Path(__file__).with_name('opening.json')\n"
                      "with f.open('x') as writer: json.dump(sys.argv[1:], writer)\n"
                      "f.rename(f.with_name('opened.json'))\n")
    (applications / name).write_text(
        f'[Desktop Entry]\nType=Application\nName=Isolated folder witness\n'
        f'Exec=/usr/bin/python3 -I "{helper}" %f\nMimeType=inode/directory;\nNoDisplay=true\n')
    (applications / "mimeinfo.cache").write_text(f"[MIME Cache]\ninode/directory={name};\n")
    (home / "config" / "mimeapps.list").write_text(f"[Default Applications]\ninode/directory={name};\n")
    subprocess.run(["/usr/bin/python3", "-I", "-c",
                    "from gi.repository import Gio; import sys; "
                    "assert Gio.AppInfo.get_default_for_type('inode/directory', False).get_id() == sys.argv[1]",
                    name], env=env, check=True, timeout=5)
    return receipt


def find_accessible_button(pid, target):
    desktop = Atspi.get_desktop(0)
    if desktop is None:
        return None
    for app_index in range(desktop.get_child_count()):
        app = desktop.get_child_at_index(app_index)
        if not app or app.get_process_id() != pid:
            continue
        pending = [app]
        for _ in range(400):
            if not pending:
                break
            node = pending.pop()
            if node is None:
                continue
            if node.get_name() == target and node.get_role() == Atspi.Role.PUSH_BUTTON:
                states = node.get_state_set()
                if states.contains(Atspi.StateType.VISIBLE) and states.contains(Atspi.StateType.SHOWING):
                    return node
            pending.extend(node.get_child_at_index(i) for i in range(min(node.get_child_count(), 64)))
    return None


def wait_for_accessible_button(pid, pidfd, target, timeout):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        require(app_is_alive(pidfd), "The installed desktop exited before an action was available.")
        try:
            button = find_accessible_button(pid, target)
            if button is not None:
                return button
        except GLib.Error:
            pass
        time.sleep(0.2)
    raise RuntimeError(f"The installed dashboard did not offer {target}.")


def click_accessible_button(node):
    action = node.get_action_iface()
    actions = [i for i in range(Atspi.Action.get_n_actions(action))
               if (Atspi.Action.get_action_name(action, i) or "").lower() in ("click", "press", "activate")] if action else []
    require(actions and Atspi.Action.do_action(action, actions[0]), "Could not activate the installed dashboard button.")


def prove_project_folder(pid, pidfd, project, receipt):
    button = find_accessible_button(pid, f"Open project folder for {PROJECT_ALIAS}")
    require(button is not None, "Configured project folder action missing from installed WebView.")
    click_accessible_button(button)
    deadline = time.monotonic() + 8
    while not receipt.is_file():
        require(app_is_alive(pidfd) and time.monotonic() < deadline,
                "No directory handler acknowledged the installed desktop action.")
        time.sleep(0.05)
    require(json.loads(receipt.read_text()) == [str(project)], "File manager received another path.")
    print("RELAI_INSTALLED_DEB_PROJECT_FOLDER=selected-primary-only", flush=True)


def managed_windows(env):
    rows = subprocess.check_output(["wmctrl", "-lp"], env=env, text=True, timeout=5).splitlines()
    return [(int(parts[0], 16), int(parts[2])) for row in rows if (parts := row.split(maxsplit=4))
            and len(parts) >= 4 and re.fullmatch(r"0x[0-9a-fA-F]+", parts[0]) and parts[2].isdigit()]


def prove_duplicate_activation(pid, pidfd, env, home):
    # Observe only the private Xvfb server already owned by this test. The
    # server's ICCCM iconify and EWMH properties are independent of the app.
    x11 = ctypes.CDLL("libX11.so.6")
    p, u, i = ctypes.c_void_p, ctypes.c_ulong, ctypes.c_int
    for name, result, args in (
        ("XOpenDisplay", p, [ctypes.c_char_p]),
        ("XCloseDisplay", i, [p]),
        ("XDefaultScreen", i, [p]),
        ("XRootWindow", u, [p, i]),
        ("XInternAtom", u, [p, ctypes.c_char_p, i]),
        ("XIconifyWindow", i, [p, u, i]),
        ("XFlush", i, [p]),
        ("XFree", i, [p]),
        ("XGetWindowProperty", i, [p, u, u, ctypes.c_long, ctypes.c_long, i, u,
                                   ctypes.POINTER(u), ctypes.POINTER(i), ctypes.POINTER(u),
                                   ctypes.POINTER(u), ctypes.POINTER(p)]),
    ):
        getattr(x11, name).restype = result
        getattr(x11, name).argtypes = args
    display = x11.XOpenDisplay(os.fsencode(env["DISPLAY"]))
    require(display, "Could not observe the disposable X11 server.")
    try:
        windows = managed_windows(env)
        require(len(windows) == 1 and windows[0][1] == pid and app_is_alive(pidfd),
                "Expected exactly one test-owned window before the duplicate launch.")
        original = windows[0][0]
        screen = x11.XDefaultScreen(display)
        root = x11.XRootWindow(display, screen)

        def atom(name):
            return x11.XInternAtom(display, name, 0)

        active_atom, state_atom, hidden = map(atom, (b"_NET_ACTIVE_WINDOW", b"_NET_WM_STATE",
                                                     b"_NET_WM_STATE_HIDDEN"))

        def property32(window, name, expected_type):
            actual, fmt, count, remaining, data = u(), i(), u(), u(), p()
            status = x11.XGetWindowProperty(display, window, name, 0, 64, 0, expected_type,
                                           ctypes.byref(actual), ctypes.byref(fmt), ctypes.byref(count),
                                           ctypes.byref(remaining), ctypes.byref(data))
            try:
                require(status == 0 and remaining.value == 0
                        and (actual.value == 0 or (actual.value == expected_type and fmt.value == 32)),
                        "Unexpected X11 window-state property.")
                return tuple(ctypes.cast(data, ctypes.POINTER(u))[0:count.value]) if count.value else ()
            finally:
                if data.value:
                    x11.XFree(data)

        def is_hidden():
            return hidden in property32(original, state_atom, 4)  # XA_ATOM

        def is_active():
            return property32(root, active_atom, 33) == (original,)  # XA_WINDOW

        require(not is_hidden() and x11.XIconifyWindow(display, original, screen),
                "Could not request normal minimization on the test window.")
        x11.XFlush(display)
        deadline = time.monotonic() + 3
        while not is_hidden() or is_active():
            require(app_is_alive(pidfd) and time.monotonic() < deadline,
                    "The original window did not minimize and lose native focus.")
            time.sleep(0.05)

        duplicate_profile = home / "unopened-duplicate-profile"
        duplicate_profile.mkdir(mode=0o700)
        duplicate_env = dict(env, HOME=str(duplicate_profile))
        for key in ("CONFIG", "DATA", "STATE", "CACHE"):
            duplicate_env[f"XDG_{key}_HOME"] = str(duplicate_profile / key.lower())
        # Keep the same explicitly scoped D-Bus/display. Different profile
        # roots are only sentinels: they must remain empty on a duplicate.
        duplicate = subprocess.Popen([BINARY], env=duplicate_env, cwd=home,
                                     stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                                     stderr=subprocess.DEVNULL)
        try:
            deadline = time.monotonic() + 8
            while True:
                require(app_is_alive(pidfd) and managed_windows(env) == [(original, pid)],
                        "Duplicate launch replaced or added an installed window.")
                status = duplicate.poll()
                require(status in (None, 0), "Duplicate installed executable did not exit normally.")
                require(not any(duplicate_profile.iterdir()), "Duplicate launch wrote a second profile.")
                if status == 0 and not is_hidden() and is_active():
                    return original
                require(time.monotonic() < deadline,
                        "The duplicate did not exit and focus the same restored installed window.")
                time.sleep(0.05)
        finally:
            terminate(duplicate)
    finally:
        x11.XCloseDisplay(display)


def request_normal_close(pid, pidfd, env, expected_window):
    # The X11 window manager delivers its normal WM_DELETE_WINDOW path.
    # A forced kill or disconnected X server cannot satisfy the test.
    require(managed_windows(env) == [(expected_window, pid)],
            "Expected the original installed window before the close.")
    require(app_is_alive(pidfd), "The observed window lost its owner before the close request.")
    requested_at = time.monotonic()
    subprocess.run(["wmctrl", "-ic", hex(expected_window)], env=env, check=True, timeout=5)
    return requested_at


def prove_pristine_setup(home, env):
    # Same packaged executable and private display. No pre-seeded config/token,
    # IPC injection, stock launcher, synthetic bridge, or process signals on success.
    home.mkdir(mode=0o700)
    env = dict(env, HOME=str(home))
    for key in ("RUNTIME", "CONFIG", "DATA", "STATE", "CACHE"):
        leaf = home / key.lower()
        leaf.mkdir(mode=0o700)
        env[f"XDG_{key}_DIR" if key == "RUNTIME" else f"XDG_{key}_HOME"] = str(leaf)

    state = home / ".rel-ai-mcp"
    config, secret_file, profile = [state / name for name in ("config.json", ".env", "connection.json")]
    require_service_port_closed()
    command = supervisor_command()
    with subprocess.Popen(command, env=env, cwd=home, stdin=subprocess.DEVNULL,
                          stdout=subprocess.PIPE, text=True) as supervisor:
        pidfd = None
        try:
            require(select.select([supervisor.stdout], [], [], 5)[0],
                    "The pristine desktop did not report its process identity.")
            start = json.loads(supervisor.stdout.readline(256))
            pid = start["pid"]
            pidfd = os.pidfd_open(pid)
            require(process_identity(pid) == (supervisor.pid, start["start_ticks"]),
                    "The pristine desktop process did not match the test supervisor.")
            button = wait_for_accessible_button(pid, pidfd, "Start local service", 35)

            require(not any(os.path.lexists(path) for path in (config, secret_file, profile)),
                    "The pristine app wrote local setup files without a click.")
            require_service_port_closed()
            click_accessible_button(button)
            deadline = time.monotonic() + 20
            while not profile.is_file():
                require(app_is_alive(pidfd) and time.monotonic() < deadline,
                        "Local setup did not publish a connector profile after the click.")
                time.sleep(0.1)
            for path in (config, secret_file, profile):
                require(path.is_file() and not path.is_symlink() and path.stat().st_mode & 0o777 == 0o600,
                        "Local setup did not create private regular files.")
            record = json.loads(profile.read_text())
            require(record.get("host") == LOOPBACK and record.get("port") == SERVICE_PORT
                    and not record.get("tunnelId") and record.get("configPath") == str(config),
                    "Local setup published a different connection than the owned loopback service.")
            credentials = secret_file.read_text()
            match = re.search(r'^REL_AI_MCP_TOKEN="?([A-Za-z0-9_-]{43})"?$', credentials, re.M)
            require(match is not None and "REL_AI_MCP_LOCAL_ONLY=1" in credentials.splitlines(),
                    "Local setup did not save a private bearer and local-only configuration.")
            prove_owned_http_service(pid, match[1])
            wait_for_ui(pid, pidfd, {"Running: The native owner verified the local connection service."}, timeout=8)
            require(find_accessible_button(pid, "Start local service") is None,
                    "The installed dashboard still offered first-run setup while running.")

            # The same installed dashboard must also manage a saved connection,
            # not try the pristine initializer again or replace any setup file.
            saved = {path: digest(path) for path in (config, secret_file, profile)}
            click_accessible_button(wait_for_accessible_button(pid, pidfd, "Stop local service", 8))
            wait_for_ui(pid, pidfd, {"Stopped: The local connection service is stopped."}, timeout=15)
            require_service_port_closed()
            click_accessible_button(wait_for_accessible_button(pid, pidfd, "Start local service", 8))
            wait_for_ui(pid, pidfd, {"Running: The native owner verified the local connection service."}, timeout=20)
            prove_owned_http_service(pid, match[1])
            require(saved == {path: digest(path) for path in saved},
                    "The native stop and start actions rewrote the saved local connection.")
            print("RELAI_INSTALLED_DEB_SAVED_SERVICE=explicit-stop explicit-start unchanged-profile authorized-mcp-discover", flush=True)

            windows = managed_windows(env)
            require(len(windows) == 1 and windows[0][1] == pid,
                    "Expected one pristine installed desktop window.")
            requested_at = request_normal_close(pid, pidfd, env, windows[0][0])
            require(supervisor.wait(timeout=CLOSE_TIMEOUT_S + DRAIN_TIMEOUT_S + 1) == 0,
                    "The pristine installed desktop did not drain its owned children.")
            receipt = json.loads(supervisor.stdout.read(2048))
            require(receipt["code"] == 0 and 0 <= receipt["exited_at"] - requested_at <= CLOSE_TIMEOUT_S,
                    "The pristine installed executable did not exit normally.")
            require(receipt["rust_bootstraps"] == 1,
                    "The installed Debian app did not use its Rust first-run transaction exactly once.")
            require_service_port_closed()
            print("RELAI_INSTALLED_DEB_FIRST_RUN=explicit-click rust-bootstrap private-profile "
                  "authorized-mcp-discover exit0 port-released", flush=True)
        finally:
            if pidfd is not None:
                os.close(pidfd)
            terminate(supervisor)


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("expected_sha256", help="sha256 of the pure production Rust executable")
    cli.add_argument("--release-input", action="store_true", help="verify the historical Debian package identity")
    args = cli.parse_args()
    require_disposable_ci()
    if args.release_input:
        use_release_input_layout()
    require(re.fullmatch(r"[0-9a-f]{64}", args.expected_sha256), "Expected an exact binary SHA-256.")
    installed = subprocess.check_output(
        ["dpkg-query", "-W", "-f=${db:Status-Status}", PACKAGE], text=True
    )
    require(installed == "installed", "No installed Rust Debian candidate.")
    require(f"Exec={BINARY}" in LAUNCHER.read_text().splitlines(), "Installed desktop entry points elsewhere.")
    require(digest(BINARY) == args.expected_sha256, "Installed executable differs from the production build.")
    # Only the outside observer needs the accessibility library or bus.
    global Atspi, GLib
    import gi
    gi.require_version("Atspi", "2.0")
    from gi.repository import Atspi, GLib

    with tempfile.TemporaryDirectory(prefix="relai-ci-installed-") as tmp:
        home = Path(tmp).resolve()
        config_dir = home / ".rel-ai-mcp"
        config_dir.mkdir(mode=0o700)
        project = home / "isolated-project"
        project.mkdir(mode=0o700)
        for leaf in ("run", "config", "data", "state", "cache"):
            (home / leaf).mkdir(mode=0o700)
        config = config_dir / "config.json"
        fixture = json.dumps({"version": 7, "workspaces": {PROJECT_ALIAS: {"path": str(project)}},
                              "projectAccess": {"directFilesystem": True}})
        config.write_text(fixture)
        config.chmod(0o600)
        token = secrets.token_hex(32)
        launch_env = config_dir / ".env"
        launch_env.write_text(f"REL_AI_MCP_TOKEN={token}\n")
        launch_env.chmod(0o600)
        launch_env_sha = digest(launch_env)

        env = {k: v for k, v in os.environ.items() if not k.startswith(("REL_AI_", "NODE_"))}
        env.update(HOME=str(home), XDG_RUNTIME_DIR=str(home / "run"),
                   XDG_CONFIG_HOME=str(home / "config"), XDG_DATA_HOME=str(home / "data"),
                   XDG_STATE_HOME=str(home / "state"), XDG_CACHE_HOME=str(home / "cache"),
                   GTK_A11Y="1", NO_AT_BRIDGE="0", GDK_BACKEND="x11", LC_ALL="C.UTF-8")
        folder_receipt = prepare_directory_handler(home, env)
        Atspi.set_timeout(1500, 15000)
        require(Atspi.init() in (0, 1), "Could not connect to the private accessibility bus.")
        # GTK/WebKit can honor the bus's accessibility switch; enable it only
        # on this throwaway session instead of modifying desktop preferences.
        subprocess.run([
            "gdbus", "call", "--session", "--dest", "org.a11y.Bus", "--object-path",
            "/org/a11y/bus", "--method", "org.freedesktop.DBus.Properties.Set",
            "org.a11y.Status", "IsEnabled", "<true>",
        ], check=True, env=env, timeout=5, stdout=subprocess.DEVNULL)
        with tempfile.TemporaryFile() as log:
            wm = subprocess.Popen(["openbox"], env=env, stdout=log, stderr=log, cwd=home)
            try:
                for _ in range(30):
                    info = subprocess.run(["wmctrl", "-m"], env=env, text=True,
                                          capture_output=True, timeout=5, check=False)
                    if info.returncode == 0 and "Name: Openbox" in info.stdout:
                        break
                    time.sleep(0.1)
                else:
                    raise RuntimeError("The disposable X11 window manager could not start.")
                require_service_port_closed()
                with subprocess.Popen(
                    supervisor_command(),
                    env=env, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=None,
                    text=True, cwd=home,
                ) as supervisor:
                    pidfd = None
                    try:
                        require(select.select([supervisor.stdout], [], [], 5)[0],
                                "The test supervisor did not start the installed executable.")
                        start = json.loads(supervisor.stdout.readline(256))
                        pid, start_ticks = start["pid"], start["start_ticks"]
                        require(type(pid) is int and pid > 0 and type(start_ticks) is int and start_ticks > 0,
                                "The test supervisor did not report the installed process identity.")
                        pidfd = os.pidfd_open(pid)
                        require(process_identity(pid) == (supervisor.pid, start_ticks) and app_is_alive(pidfd),
                                "The installed process identity changed before observation.")
                        wait_for_ui(pid, pidfd)
                        prove_owned_http_service(pid, token)
                        prove_project_folder(pid, pidfd, project, folder_receipt)
                        restored = prove_duplicate_activation(pid, pidfd, env, home)
                        wait_for_ui(pid, pidfd)
                        print("RELAI_INSTALLED_DEB_DUPLICATE=exit0 same-window focused no-second-profile", flush=True)
                        requested_at = request_normal_close(pid, pidfd, env, restored)
                        result = supervisor.wait(timeout=CLOSE_TIMEOUT_S + DRAIN_TIMEOUT_S + 1)
                        require(result == 0, "Owned process drain failed; see its bounded diagnostic.")
                        receipt = json.loads(supervisor.stdout.read(2048))
                        require(receipt["code"] == 0 and
                                0 <= receipt["exited_at"] - requested_at <= CLOSE_TIMEOUT_S,
                                "The installed executable did not exit normally after the X11 close.")
                        require_service_port_closed()
                        require(receipt["rust_bootstraps"] == 0,
                                "A saved Debian launch unexpectedly ran the Rust bootstrap.")
                        require(not (config_dir / "connection.json").exists(),
                                "The proof unexpectedly changed the saved connector profile.")
                        print("RELAI_INSTALLED_DEB_NATIVE_SERVICE_DRAIN=port-released", flush=True)
                        print("RELAI_INSTALLED_DEB_OWNED_DRAIN="
                              f"{receipt['drain_ms']}ms reaped={receipt['reaped']}")
                    finally:
                        if pidfd is not None:
                            os.close(pidfd)
                        terminate(supervisor)
                prove_pristine_setup(home / 'pristine', env)
            finally:
                terminate(wm)
        require(config.read_text() == fixture and digest(launch_env) == launch_env_sha
                and not os.path.lexists(config_dir / "connection.json"),
                "The installed app changed the separately seeded profile during the pristine setup proof.")
    Atspi.exit()
    print("RELAI_INSTALLED_DEB_NATIVE_UI=healthy projects=1 exit=0")
    if args.release_input:
        print("RELAI_INSTALLED_RELEASE_INPUT=native package=rel-ai-mcp-launcher upgrade=unverified")


if __name__ == "__main__":
    if sys.argv[1:] in (["--supervise-owned-desktop"], ["--supervise-owned-desktop", "--release-input"]):
        if len(sys.argv) == 3:
            use_release_input_layout()
        supervise_owned_desktop()
    else:
        main()
