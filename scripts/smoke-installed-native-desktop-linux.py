#!/usr/bin/env python3
"""Observe the installed production binary using X11 and AT-SPI, not app test hooks."""
import argparse
import ctypes
import hashlib
import json
import os
from pathlib import Path
import re
import select
import subprocess
import sys
import tempfile
import time

BINARY = Path("/usr/bin/relai-desktop")
LAUNCHER = Path("/usr/share/applications/com.relai.mcp.Native.desktop")
PACKAGE = "relai-mcp-native-cutover"
DRAIN_TIMEOUT_S = 8
CLOSE_TIMEOUT_S = 15
PR_SET_CHILD_SUBREAPER = 36
EXPECTED_TEXT = {"Configuration is healthy.", "1 configured project"}


def match_ui(content):
    # Accessible text may include siblings, but "11 configured projects"
    # must never satisfy the single configured project assertion.
    return {term for term in EXPECTED_TEXT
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
        exit_code = process.wait(timeout=75)
    exited_at = time.monotonic()
    reaped, drain_ms = drain_adopted_children(DRAIN_TIMEOUT_S)
    print(json.dumps({"code": exit_code, "exited_at": exited_at, "reaped": reaped,
                      "drain_ms": drain_ms}, sort_keys=True), flush=True)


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


def visible_texts(app):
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
            seen.update(match_ui(name))
            text = node.get_text_iface()
            if text is not None:
                # PyGI returns an Accessible wrapper here; its get_text() is
                # an interface accessor, not the Text method that reads a range.
                length = Atspi.Text.get_character_count(text)
                if length > 0:
                    content = Atspi.Text.get_text(text, 0, min(length, 4096)) or ""
                    seen.update(match_ui(content))
        if seen == EXPECTED_TEXT:
            break
        pending.extend(node.get_child_at_index(i) for i in range(min(node.get_child_count(), 64)))
    return seen


def wait_for_ui(pid, pidfd):
    deadline = time.monotonic() + 45
    while time.monotonic() < deadline:
        require(app_is_alive(pidfd), "Installed desktop exited before the dashboard rendered.")
        try:
            desktop = Atspi.get_desktop(0)
            if desktop is None:
                time.sleep(0.25)
                continue
            for i in range(desktop.get_child_count()):
                app = desktop.get_child_at_index(i)
                if app and app.get_process_id() == pid and visible_texts(app) == EXPECTED_TEXT:
                    return
        except GLib.Error:
            pass  # a widget may have changed during a refresh; retry within the deadline
        time.sleep(0.25)
    raise RuntimeError("The installed WebView did not show the expected native configuration and project count.")


def request_normal_close(pid, pidfd, env):
    # The X11 window manager delivers its normal WM_DELETE_WINDOW path.
    # A forced kill or disconnected X server cannot satisfy the test.
    windows = subprocess.check_output(["wmctrl", "-lp"], env=env, text=True, timeout=5).splitlines()
    ids = [parts[0] for row in windows if (parts := row.split(maxsplit=4))
           and len(parts) == 5 and parts[2] == str(pid)]
    require(len(ids) == 1 and re.fullmatch(r"0x[0-9a-fA-F]+", ids[0]),
            "Expected one managed window owned by the installed executable.")
    require(app_is_alive(pidfd), "The observed window lost its owner before the close request.")
    requested_at = time.monotonic()
    subprocess.run(["wmctrl", "-ic", ids[0]], env=env, check=True, timeout=5)
    return requested_at


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("expected_sha256", help="sha256 of the pure production Rust executable")
    args = cli.parse_args()
    require_disposable_ci()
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
        fixture = json.dumps({"version": 7, "workspaces": {"isolated": {"path": str(project)}}})
        config.write_text(fixture)
        config.chmod(0o600)

        env = {k: v for k, v in os.environ.items() if not k.startswith(("REL_AI_", "NODE_"))}
        env.update(HOME=str(home), XDG_RUNTIME_DIR=str(home / "run"),
                   XDG_CONFIG_HOME=str(home / "config"), XDG_DATA_HOME=str(home / "data"),
                   XDG_STATE_HOME=str(home / "state"), XDG_CACHE_HOME=str(home / "cache"),
                   GTK_A11Y="1", NO_AT_BRIDGE="0", GDK_BACKEND="x11", LC_ALL="C.UTF-8")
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
                with subprocess.Popen(
                    [sys.executable, "-I", str(Path(__file__).resolve()), "--supervise-owned-desktop"],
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
                        requested_at = request_normal_close(pid, pidfd, env)
                        result = supervisor.wait(timeout=CLOSE_TIMEOUT_S + DRAIN_TIMEOUT_S + 1)
                        require(result == 0, "Owned process drain failed; see its bounded diagnostic.")
                        receipt = json.loads(supervisor.stdout.read(2048))
                        require(receipt["code"] == 0 and
                                0 <= receipt["exited_at"] - requested_at <= CLOSE_TIMEOUT_S,
                                "The installed executable did not exit normally after the X11 close.")
                        print("RELAI_INSTALLED_DEB_OWNED_DRAIN="
                              f"{receipt['drain_ms']}ms reaped={receipt['reaped']}")
                    finally:
                        if pidfd is not None:
                            os.close(pidfd)
                        terminate(supervisor)
            finally:
                terminate(wm)
        require(config.read_text() == fixture, "The installed app modified the synthetic configuration.")
    Atspi.exit()
    print("RELAI_INSTALLED_DEB_NATIVE_UI=healthy projects=1 exit=0")


if __name__ == "__main__":
    if sys.argv[1:] == ["--supervise-owned-desktop"]:
        supervise_owned_desktop()
    else:
        main()
