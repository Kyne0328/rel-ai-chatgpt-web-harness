#!/usr/bin/env python3
"""Check inert telemetry metadata in the ordinary Dashboard config snapshot.

No telemetry Settings requests, state writes by the service, endpoint,
configured provider, queue observation, or remote reporting is exercised.
"""
import argparse
import hashlib
from http.client import HTTPConnection
from http.cookies import SimpleCookie
import json
import os
from pathlib import Path
import re
import select
import stat
import subprocess
import tempfile
import time
from urllib.parse import quote

FIXTURES = (
    ("defaults", None, 1.0),
    ("no-endpoint-enabled-preference", {"diagnosticsEnabled": True}, 1.0),
    ("no-endpoint-disabled-preference", {"diagnosticsEnabled": False, "sampleRatio": 0.25}, 0.25),
    ("zero-ratio", {"sampleRatio": 0}, 0.0),
    ("full-ratio", {"diagnosticsEnabled": True, "sampleRatio": 1}, 1.0),
    ("upper-clamp", {"sampleRatio": 2.5}, 1.0),
    ("lower-clamp", {"sampleRatio": -0.5}, 0.0),
    ("string-input", {"sampleRatio": "0.375"}, 0.375),
)
OFF = ("enabled", "diagnosticsEnabled", "usageReportingEnabled", "initialized",
       "usageInitialized", "endpointConfigured")
BLANK = ("exporter", "endpoint", "usageLastAttemptAt", "usageLastSuccessAt", "usageLastFailureAt",
         "diagnosticsLastAttemptAt", "diagnosticsLastSuccessAt", "diagnosticsLastFailureAt")
MAX_WIRE = 1024 * 1024
TIMEOUT = 10


def require(condition, message):
    if not condition:
        raise ValueError(message)


def sha(path):
    digest = hashlib.sha256()
    with path.open("rb") as data:
        for block in iter(lambda: data.read(MAX_WIRE), b""):
            digest.update(block)
    return digest.hexdigest()


def snapshot(root):
    result = {}
    for p in (root, *sorted(root.rglob("*"))):
        st = p.lstat()
        result[p.relative_to(root)] = (
            st.st_dev, st.st_ino, st.st_mode, st.st_mtime_ns, st.st_ctime_ns,
            sha(p) if stat.S_ISREG(st.st_mode) else None,
        )
    return result


def request(port, route, cookie=None):
    headers = {"Connection": "close", "Accept-Encoding": "identity"}
    if cookie is not None:
        headers["Cookie"] = cookie
    conn = HTTPConnection("127.0.0.1", port, timeout=TIMEOUT)
    try:
        conn.request("GET", route, headers=headers)
        response = conn.getresponse()
        body = response.read(MAX_WIRE + 1)
        require(len(body) <= MAX_WIRE, "response exceeded the fixed smoke bound")
        return response.status, response.getheader("set-cookie"), body
    finally:
        conn.close()


def readiness(pipe):
    frame = bytearray()
    deadline = time.monotonic() + TIMEOUT
    while b"\n" not in frame:
        remaining = deadline - time.monotonic()
        require(remaining > 0 and select.select([pipe], [], [], remaining)[0], "local service readiness timeout")
        block = os.read(pipe.fileno(), 513 - len(frame))
        require(block and len(frame) + len(block) <= 512, "invalid readiness frame")
        frame.extend(block)
    require(frame.count(b"\n") == 1, "unexpected readiness frames")
    obj = json.loads(frame)
    port, bootstrap = obj.get("port"), obj.get("bootstrap")
    require(type(port) is int and 1 <= port <= 65535 and isinstance(bootstrap, str), "invalid readiness fields")
    return port, bootstrap


def view(telemetry, ratio):
    for key in OFF:
        require(telemetry.get(key) is False, f"inert telemetry unexpectedly reported {key}")
    for key in BLANK:
        require(telemetry.get(key) == "", f"inert telemetry disclosed or claimed {key}")
    value = telemetry.get("sampleRatio")
    require(type(value) in (int, float) and value == ratio, "inert telemetry sample ratio changed")
    # The reporting display is not an audit of delivery or a persisted retry
    # queue. Deliberately do not interpret any of its counters here.
    return {key: telemetry[key] for key in OFF + BLANK + ("sampleRatio",)}


def fixture(root, telemetry):
    root.mkdir(mode=0o700)
    env = {"PATH": "", "LC_ALL": "C.UTF-8"}
    for key in ("HOME", "TMPDIR", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME", "XDG_STATE_HOME", "XDG_RUNTIME_DIR"):
        directory = root / key.lower()
        directory.mkdir(mode=0o700)
        env[key] = str(directory)
    config = root / "fixture-config.json"
    state = root / "state"
    state.mkdir(mode=0o700)
    seed = {"version": 7, "stateDir": str(state), "workspaces": {}}
    if telemetry is not None:
        seed["telemetry"] = telemetry
    config.write_text(json.dumps(seed) + "\n", encoding="utf-8")
    config.chmod(0o600)
    env["REL_AI_MCP_CONFIG"] = str(config)
    return env


def observe(service, assets, root, telemetry, ratio):
    env = fixture(root, telemetry)
    before = snapshot(root)
    with subprocess.Popen(
        [str(service), "--public", str(assets), "--port", "0", "--managed"],
        cwd=root, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
    ) as process:
        try:
            port, bootstrap = readiness(process.stdout)
            status, header, _ = request(port, "/dashboard?bootstrap=" + quote(bootstrap, safe=""))
            require(status == 200 and header, "disposable Dashboard session failed")
            jar = SimpleCookie()
            jar.load(header)
            require(len(jar) == 1, "unexpected disposable Dashboard session cookie")
            (key,) = jar.keys()
            cookie = f"{key}={jar[key].value}"
            status, _, body = request(port, "/api/dashboard/v10?limit=100&requireHttpToken=0", cookie)
            require(status == 200, "ordinary Dashboard snapshot unavailable")
            payload = json.loads(body)
            require(payload["ok"] is True and payload["counts"]["workspaces"] == 0, "wrong fixture")
            projected = view(payload["config"]["telemetry"], ratio)
            process.stdin.close()
            require(process.wait(timeout=TIMEOUT) == 0, "managed service did not quit cleanly")
            require(process.stdout.read(1) == process.stderr.read(1) == b"", "unexpected service output")
        finally:
            if process.poll() is None:
                process.kill()
                process.wait(timeout=TIMEOUT)
    require(snapshot(root) == before, "telemetry view changed its synthetic fixture")
    return projected


def main():
    flags = argparse.ArgumentParser(description=__doc__)
    flags.add_argument("--service", type=Path, required=True)
    flags.add_argument("--sha256", required=True)
    flags.add_argument("--assets", type=Path, required=True)
    args = flags.parse_args()
    try:
        service, assets = (p.resolve(strict=True) for p in (args.service, args.assets))
        require(re.fullmatch("[0-9a-f]{64}", args.sha256) is not None, "expected lowercase SHA-256")
        require(service.is_file() and os.access(service, os.X_OK) and sha(service) == args.sha256, "binary digest mismatch")
        require(assets.is_dir(), "expected existing public asset directory")
        with tempfile.TemporaryDirectory(prefix="relai-telemetry-display-smoke-") as tmp:
            root=Path(tmp)
            rows=[{"case":label,"view":observe(service,assets,root/label,telemetry,ratio),
                   "fixture_unchanged":True} for label,telemetry,ratio in FIXTURES]
        require(sha(service)==args.sha256,"binary changed")
        print(json.dumps({"status":"pass","service_sha256":args.sha256,"cases":rows,
                          "scope":"inert Dashboard view only; no queue audit, preference changes or provider claims"},sort_keys=True))
    except (OSError, ValueError, TypeError, KeyError, subprocess.SubprocessError) as exc:
        raise SystemExit(f"Dashboard telemetry display smoke failed: {exc}")


if __name__ == "__main__":
    main()
