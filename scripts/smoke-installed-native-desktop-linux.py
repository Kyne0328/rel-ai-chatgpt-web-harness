#!/usr/bin/env python3
"""Observe the installed production binary using X11 and AT-SPI, not app test hooks."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
import time

import gi
gi.require_version("Atspi", "2.0")
from gi.repository import Atspi, GLib

BINARY = Path("/usr/bin/relai-desktop")
LAUNCHER = Path("/usr/share/applications/com.relai.mcp.Native.desktop")
PACKAGE = "relai-mcp-native-cutover"
EXPECTED_TEXT = {"Configuration is healthy.", "1 configured project"}


def match_ui(content):
    # Accessible text may include siblings, but "11 configured projects"
    # must never satisfy the single configured project assertion.
    return {term for term in EXPECTED_TEXT
            if re.search(r"(?<![A-Za-z0-9])" + re.escape(term) + r"(?![A-Za-z0-9])", content)}


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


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


def wait_for_ui(process):
    deadline = time.monotonic() + 45
    while time.monotonic() < deadline:
        require(process.poll() is None, f"Installed desktop exited before the dashboard rendered: {process.returncode}.")
        try:
            desktop = Atspi.get_desktop(0)
            if desktop is None:
                time.sleep(0.25)
                continue
            for i in range(desktop.get_child_count()):
                app = desktop.get_child_at_index(i)
                if app and app.get_process_id() == process.pid and visible_texts(app) == EXPECTED_TEXT:
                    return
        except GLib.Error:
            pass  # a widget may have changed during a refresh; retry within the deadline
        time.sleep(0.25)
    raise RuntimeError("The installed WebView did not show the expected native configuration and project count.")


def verify_normal_close(process, env):
    # The X11 window manager delivers its normal WM_DELETE_WINDOW path.
    # A forced kill or disconnected X server cannot satisfy the test.
    windows = subprocess.check_output(["wmctrl", "-lp"], env=env, text=True, timeout=5).splitlines()
    ids = [parts[0] for row in windows if (parts := row.split(maxsplit=4))
           and len(parts) == 5 and parts[2] == str(process.pid)]
    require(len(ids) == 1 and re.fullmatch(r"0x[0-9a-fA-F]+", ids[0]),
            "Expected one managed window owned by the installed executable.")
    subprocess.run(["wmctrl", "-ic", ids[0]], env=env, check=True, timeout=5)
    require(process.wait(timeout=15) == 0, "Installed app did not close normally.")


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("expected_sha256", help="sha256 of the pure production Rust executable")
    args = cli.parse_args()
    require(os.environ.get("GITHUB_ACTIONS") == "true" and os.geteuid() != 0
            and os.environ.get("DISPLAY") and os.environ.get("DBUS_SESSION_BUS_ADDRESS")
            and os.environ.get("GSETTINGS_BACKEND") == "memory",
            "This gate requires the disposable unprivileged CI display and D-Bus session.")
    require(re.fullmatch(r"[0-9a-f]{64}", args.expected_sha256), "Expected an exact binary SHA-256.")
    installed = subprocess.check_output(
        ["dpkg-query", "-W", "-f=${db:Status-Status}", PACKAGE], text=True
    )
    require(installed == "installed", "No installed Rust Debian candidate.")
    require(f"Exec={BINARY}" in LAUNCHER.read_text().splitlines(), "Installed desktop entry points elsewhere.")
    require(digest(BINARY) == args.expected_sha256, "Installed executable differs from the production build.")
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
                process = subprocess.Popen([BINARY], env=env, stdout=log, stderr=log, cwd=home)
                try:
                    wait_for_ui(process)
                    verify_normal_close(process, env)
                finally:
                    terminate(process)
            finally:
                terminate(wm)
        require(config.read_text() == fixture, "The installed app modified the synthetic configuration.")
    Atspi.exit()
    print("RELAI_INSTALLED_DEB_NATIVE_UI=healthy projects=1 exit=0")


if __name__ == "__main__":
    main()
