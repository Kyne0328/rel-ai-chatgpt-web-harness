#!/usr/bin/env python3
"""Verify ordinary Dashboard snapshot metadata and reconnect identity locally.

Only a disposable configured fixture and ordinary Dashboard GETs are used.
No History, Work, global Activity, external network, or real settings are used.
"""
import argparse
from http.client import HTTPConnection
from http.cookies import SimpleCookie
import hashlib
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

MODEL_VERSION = 4
FIELDS = {"streamId", "sequence", "revision", "generatedAt", "modelVersion"}
ISO = re.compile(r"\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}\.\d{3}Z")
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


def fixture(root, with_project):
    root.mkdir(mode=0o700)
    env = {"PATH": "", "LC_ALL": "C.UTF-8"}
    for key in ("HOME", "TMPDIR", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME", "XDG_STATE_HOME", "XDG_RUNTIME_DIR"):
        directory = root / key.lower()
        directory.mkdir(mode=0o700)
        env[key] = str(directory)
    state = root / "state"
    state.mkdir(mode=0o700)
    workspaces = {}
    if with_project:
        configured = root / "plain-directory"
        configured.mkdir(mode=0o700)
        workspaces["example"] = {"path": str(configured)}
    config = root / "fixture-config.json"
    config.write_text(
        json.dumps(
            {"version": 7, "stateDir": str(state), "workspaces": workspaces,
             "telemetry": {"diagnosticsEnabled": False, "usageReportingEnabled": False, "endpoint": ""}}
        ) + "\n",
        encoding="utf-8",
    )
    config.chmod(0o600)
    env["REL_AI_MCP_CONFIG"] = str(config)
    return env


def validate_snapshot(snapshot):
    require(set(snapshot) == FIELDS, "unexpected Dashboard snapshot fields")
    require(snapshot["modelVersion"] == MODEL_VERSION, "unexpected Dashboard model version")
    require(type(snapshot["sequence"]) is int and snapshot["sequence"] > 0, "invalid Dashboard sequence")
    for field in ("streamId", "revision"):
        require(isinstance(snapshot[field], str) and bool(snapshot[field]), f"invalid Dashboard {field}")
    require(ISO.fullmatch(snapshot["generatedAt"]) is not None, "invalid Dashboard snapshot clock")
    return snapshot


def service_reads(service, assets, root, env, with_project):
    with subprocess.Popen(
        [str(service), "--public", str(assets), "--port", "0", "--managed"],
        cwd=root, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
    ) as p:
        try:
            port, bootstrap = readiness(p.stdout)
            status, header, _ = request(port, "/dashboard?bootstrap=" + quote(bootstrap, safe=""))
            require(status == 200 and header, "ordinary fixture Dashboard startup failed")
            jar = SimpleCookie()
            jar.load(header)
            require(len(jar) == 1, "unexpected Dashboard fixture session envelope")
            (key,) = jar.keys()
            cookie = f"{key}={jar[key].value}"
            output = []
            for _ in range(3):
                status, _, body = request(port, "/api/dashboard/v10?limit=100&requireHttpToken=0", cookie)
                require(status == 200, "ordinary Dashboard snapshot unavailable")
                data = json.loads(body)
                require(data["ok"] is True and data["counts"]["workspaces"] == int(with_project), "wrong fixture")
                snap = validate_snapshot(data["snapshot"])
                require(snap["generatedAt"] == data["generatedAt"], "Dashboard envelope clock disagrees")
                output.append(snap)
            require(len({r["streamId"] for r in output}) == 1, "stable service changed Dashboard stream ID")
            require(len({r["revision"] for r in output}) == 1, "unchanged workspace facts changed the revision")
            order = [r["sequence"] for r in output]
            require(all(a < b for a, b in zip(order, order[1:])), "Dashboard sequences do not increase")
            p.stdin.close()
            require(p.wait(timeout=TIMEOUT) == 0, "managed service did not quit at stdin EOF")
            require(p.stdout.read(1) == p.stderr.read(1) == b"", "unexpected managed output")
            return output
        finally:
            if p.poll() is None:
                p.kill()
                p.wait(timeout=TIMEOUT)


def observe(service, assets, root, with_project):
    env = fixture(root, with_project)
    before = snapshot(root)
    first = service_reads(service, assets, root, env, with_project)
    require(snapshot(root) == before, "first process changed the fixture")
    second = service_reads(service, assets, root, env, with_project)
    require(snapshot(root) == before, "restarted process changed the fixture")
    require(first[0]["streamId"] != second[0]["streamId"], "new process reused the prior dashboard stream identity")
    require(first[0]["revision"] == second[0]["revision"], "same facts after clean restart changed revision")
    return {"projects": int(with_project), "processes": 2, "dashboard_reads": len(first) + len(second),
            "ordered_within_each_process": True, "revision_stable": True,
            "stream_identity_replaced_on_restart": True, "fixture_unchanged": True}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--service", type=Path, required=True)
    parser.add_argument("--sha256", required=True)
    parser.add_argument("--assets", type=Path, required=True)
    arg = parser.parse_args()
    try:
        service, assets = (p.resolve(strict=True) for p in (arg.service, arg.assets))
        require(re.fullmatch("[0-9a-f]{64}", arg.sha256) is not None, "expected lowercase SHA-256")
        require(service.is_file() and os.access(service, os.X_OK) and sha(service) == arg.sha256, "service digest mismatch")
        require(assets.is_dir(), "expected existing public assets directory")
        with tempfile.TemporaryDirectory(prefix="relai-dashboard-snapshot-smoke-") as temp:
            root = Path(temp)
            results = [observe(service, assets, root / name, count)
                       for name, count in (("empty-profile", False), ("one-project", True))]
        require(sha(service) == arg.sha256, "service changed")
        print(json.dumps({"status": "pass", "service_sha256": arg.sha256,
                          "dashboard_model_version": MODEL_VERSION, "cases": results}, sort_keys=True))
    except (OSError, ValueError, TypeError, KeyError, subprocess.SubprocessError) as exc:
        raise SystemExit(f"Dashboard snapshot metadata smoke failed: {exc}")


if __name__ == "__main__":
    main()
