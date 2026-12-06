#!/usr/bin/env python3
"""Verify v1.3.0 About identity and version consistency on a local linked service.

No connectors, account data, external network, or workspace operations are used.
The expected identity is from the tagged first-party getApplicationMetadata().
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

EXPECTED = {
    "name": "Rel.AI MCP",
    "version": "1.3.0",
    "developer": {
        "name": "Kyne",
        "username": "Kyne0328",
        "profileUrl": "https://github.com/Kyne0328",
    },
    "repositoryUrl": "https://github.com/Kyne0328/rel-ai-chatgpt-web-harness",
    "license": "Apache-2.0",
}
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


def observe(service, assets, root, with_project, expected):
    env = fixture(root, with_project)
    before = snapshot(root)
    with subprocess.Popen(
        [str(service), "--public", str(assets), "--port", "0", "--managed"],
        cwd=root, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
    ) as p:
        try:
            port, bootstrap = readiness(p.stdout)
            status, header, _ = request(port, "/dashboard?bootstrap=" + quote(bootstrap, safe=""))
            require(status == 200 and header, "ordinary disposable Dashboard session failed")
            cookies = SimpleCookie()
            cookies.load(header)
            require(len(cookies) == 1, "unexpected disposable Dashboard session cookie")
            (cookie_key,) = cookies.keys()
            cookie = f"{cookie_key}={cookies[cookie_key].value}"
            # Only ordinary GET. Do not print bootstrap or cookie fields.
            fields = []
            for _ in range(2):
                status, _, body = request(port, "/api/dashboard/v10?limit=100&requireHttpToken=0", cookie)
                require(status == 200, "Dashboard snapshot unavailable")
                value = json.loads(body)
                require(
                    value.get("ok") is True
                    and value.get("application") == expected
                    and value["runtime"]["applicationVersion"] == expected["version"],
                    "Dashboard application identity does not match tagged application metadata",
                )
                require(value["counts"]["workspaces"] == int(with_project), "synthetic fixture config was not selected")
                fields.append(value["application"])
            require(fields[0] == fields[1], "application identity changed between ordinary reads")
            status, _, body = request(port, "/api/release-notes", cookie)
            require(status == 200, "installed version release-notes read failed")
            notes = json.loads(body)
            require(
                notes["version"] == expected["version"] and len(notes["releases"]) == 1
                and notes["releases"][0]["version"] == expected["version"],
                "installed notes report a different product version",
            )
            status, _, body = request(port, "/health")
            require(status == 200, "public local health read failed")
            health = json.loads(body)
            require(
                health["name"] == expected["name"] and health["version"] == expected["version"],
                "local health reports a different product identity",
            )
            p.stdin.close()
            require(p.wait(timeout=TIMEOUT) == 0, "managed service did not quit cleanly")
            require(p.stdout.read(1) == p.stderr.read(1) == b"", "unexpected managed service output")
        finally:
            if p.poll() is None:
                p.kill()
                p.wait(timeout=TIMEOUT)
    require(snapshot(root) == before, "read-only identity check changed the fixture")
    return {"configured_projects": int(with_project), "dashboard_reads": 2, "notes_and_health_version_match": True,
            "synthetic_profile_unchanged": True}


def main(expected=EXPECTED):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--service", type=Path, required=True)
    parser.add_argument("--sha256", required=True)
    parser.add_argument("--assets", type=Path, required=True)
    args = parser.parse_args()
    try:
        service, assets = (p.resolve(strict=True) for p in (args.service, args.assets))
        require(re.fullmatch("[0-9a-f]{64}", args.sha256) is not None, "expected a lowercase SHA-256")
        require(service.is_file() and os.access(service, os.X_OK) and sha(service) == args.sha256, "service digest mismatch")
        require(assets.is_dir(), "assets must be an existing public graph directory")
        with tempfile.TemporaryDirectory(prefix="relai-application-metadata-") as tmp:
            root = Path(tmp)
            results = [observe(service, assets, root / name, count, expected) for name, count in
                       (("empty-profile", False), ("one-project", True))]
        require(sha(service) == args.sha256, "service changed during verification")
        print(json.dumps({"status": "pass", "service_sha256": args.sha256, "application_fields": sorted(expected),
                          "product_version": expected["version"], "cases": results}, sort_keys=True))
    except (OSError, ValueError, TypeError, KeyError, subprocess.SubprocessError) as exc:
        raise SystemExit(f"Local application metadata smoke failed: {exc}")


if __name__ == "__main__":
    main()
