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
                for _ in range(50):
                    probe = subprocess.run(["wmctrl", "-m"], env=env, capture_output=True, timeout=5)
                    if probe.returncode == 0 and b"Name: Openbox" in probe.stdout:
                        break
                    time.sleep(0.1)
                else:
                    raise RuntimeError("Openbox did not start.")
                app = subprocess.Popen([image.resolve()], env=env, cwd=home, stdin=subprocess.DEVNULL,
                                       stdout=log, stderr=log)
                pidfd = os.pidfd_open(app.pid)
                deadline = time.monotonic() + 60
                while time.monotonic() < deadline:
                    require(app.poll() is None, "AppImage exited before the mounted GUI could be verified.")
                    windows = smoke["managed_windows"](env)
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
                deadline = time.monotonic() + 15
                while True:
                    require(app.poll() is None, "Mounted app exited before its local service was ready.")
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
                windows = smoke["managed_windows"](env)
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
