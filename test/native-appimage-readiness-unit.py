#!/usr/bin/env python3
"""Exercise the AppImage smoke's bounded late-EWMH startup handling."""
import runpy
from io import BytesIO
from pathlib import Path
import subprocess


ROOT = Path(__file__).resolve().parents[1]
smoke = runpy.run_path(str(ROOT / "scripts/smoke-native-appimage-linux.py"))
wait_for_ewmh = smoke["wait_for_ewmh"]
managed_windows_when_ready = smoke["managed_windows_when_ready"]
app_exit_diagnostic = smoke["app_exit_diagnostic"]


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


opaque = b'opaque-child-line'
quoted_secret = b'{"token":"fixture-secret","message":"opaque-child-line"}'
encoded_secret = b"encoded=Zml4dHVyZS1zZWNyZXQ="
diagnostic = app_exit_diagnostic(
    BytesIO(
        b"WebKitWebProcess: cannot open display :99\n"
        + quoted_secret + b"\n"
        + opaque + b"\n"
        + encoded_secret + b"\n"
    ),
    phase="mounted GUI startup",
    returncode=1,
)
assert "phase=mounted GUI startup" in diagnostic
assert "exit=1" in diagnostic
assert "category=WebKit/display" in diagnostic
assert "scanned_bytes=146" in diagnostic
assert "truncated=false" in diagnostic
for secret in (b"fixture-secret", b"opaque-child-line", b"Zml4dHVyZS1zZWNyZXQ="):
    assert secret.decode() not in diagnostic

large = BytesIO(b"known safe WebKit failure\n" + b"quoted-token=fixture-secret\n" + b"x" * 20000)
truncated = app_exit_diagnostic(large, phase="mounted GUI startup", returncode=-6)
assert "category=WebKit/display" in truncated
assert "signal=6" in truncated
assert "scanned_bytes=16384" in truncated
assert "truncated=true" in truncated
assert "fixture-secret" not in truncated

for payload, expected in (
    (b"No suitable fusermount binary found on the $PATH\nexecv error: no entry", "FUSE helper"),
    (b"fuse: failed to open /dev/fuse: Operation not permitted\n", "FUSE device access"),
    (b"fusermount3: mount failed: Operation not permitted\n", "FUSE mount permission"),
    (b"fuse: mount failed: Invalid argument\n", "FUSE mount argument"),
    (b"Cannot mount AppImage, please check your FUSE setup.\nexecv error: no entry", "FUSE mount"),
    (b"execv error: no entry", "AppRun exec"),
    (b"opaque standalone failure", "unknown startup failure"),
):
    result = app_exit_diagnostic(BytesIO(payload), phase="mounted GUI startup", returncode=127)
    assert f"category={expected}," in result
    assert payload.decode() not in result

print("Native AppImage late-EWMH readiness passed.")
