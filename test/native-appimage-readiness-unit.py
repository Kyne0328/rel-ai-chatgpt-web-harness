#!/usr/bin/env python3
"""Exercise the AppImage smoke's bounded late-EWMH startup handling."""
import runpy
from pathlib import Path
import subprocess


ROOT = Path(__file__).resolve().parents[1]
smoke = runpy.run_path(str(ROOT / "scripts/smoke-native-appimage-linux.py"))
wait_for_ewmh = smoke["wait_for_ewmh"]
managed_windows_when_ready = smoke["managed_windows_when_ready"]


class LateClientList:
    def __init__(self):
        self.client_attempts = 0

    def __call__(self, command, **kwargs):
        if command[1] == "-m":
            return subprocess.CompletedProcess(command, 0, "Name: Openbox\n", "")
        self.client_attempts += 1
        if self.client_attempts == 1:
            return subprocess.CompletedProcess(
                command, 1, "", "Cannot get client list properties.\n(_NET_CLIENT_LIST or _WIN_CLIENT_LIST)\n"
            )
        return subprocess.CompletedProcess(command, 0, "", "")


late = LateClientList()
assert wait_for_ewmh({}, run=late, sleep=lambda _delay: None, timeout=0.5) == []
assert late.client_attempts == 2


def fatal(command, **kwargs):
    if command[1] == "-m":
        return subprocess.CompletedProcess(command, 0, "Name: Openbox\n", "")
    return subprocess.CompletedProcess(command, 2, "", "Cannot open display.\n")


try:
    managed_windows_when_ready({}, run=fatal)
except RuntimeError as error:
    assert "Cannot open display." in str(error)
else:
    raise AssertionError("fatal wmctrl failures must not be treated as late EWMH readiness")

print("Native AppImage late-EWMH readiness passed.")
