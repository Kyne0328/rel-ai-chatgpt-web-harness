#!/usr/bin/env python3
"""Prove the normal stdio/localhost service does not advertise or fake Process List."""
import argparse
import hashlib
from http.client import HTTPConnection
import json
import os
from pathlib import Path
import re
import secrets
import selectors
import stat
import subprocess
import tempfile
import time

PROTOCOL = "2026-07-28"
ALIAS = "process-list-boundary"
LABEL = "owned.txt"
SOURCE = "Synthetic read control: résumé 雪\n"
BASE_TOOLS = ["relai_read", "relai_search", "relai_snapshot"]
LIMIT = 128 * 1024
TIMEOUT = 8


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def snapshot(root):
    result = {}
    for entry in sorted(root.rglob("*")):
        s = entry.lstat()
        assert stat.S_ISREG(s.st_mode) or stat.S_ISDIR(s.st_mode)
        result[str(entry.relative_to(root))] = (
            s.st_mode, s.st_ino, s.st_size, s.st_mtime_ns,
            digest(entry) if stat.S_ISREG(s.st_mode) else None)
    return result


def setup(root):
    env = {"PATH": "", "LC_ALL": "C", "REL_AI_MCP_DISABLE_UPDATE_CHECK": "1"}
    for key in ("HOME", "TMPDIR", "XDG_CONFIG_HOME", "XDG_DATA_HOME",
                "XDG_STATE_HOME", "XDG_CACHE_HOME", "XDG_RUNTIME_DIR"):
        folder = root / key.lower()
        folder.mkdir(mode=0o700)
        env[key] = str(folder)
    project = root / "workspace"
    project.mkdir(mode=0o700)
    leaf = project / LABEL
    leaf.write_bytes(SOURCE.encode())
    leaf.chmod(0o600)
    config = root / "relai-config.json"
    config.write_text(json.dumps({
        "version": 7, "stateDir": str(root / "service-state"),
        "telemetry": {"diagnosticsEnabled": False, "usageReportingEnabled": False, "endpoint": ""},
        "workspaces": {ALIAS: {"path": str(project)}}}), encoding="utf-8")
    config.chmod(0o600)
    env.update(REL_AI_MCP_CONFIG=str(config), REL_AI_MCP_READ_WORKSPACE=ALIAS, REL_AI_MCP_READ_PATHS=json.dumps([LABEL]))
    return env, config


def frames():
    metadata = {
        "io.modelcontextprotocol/protocolVersion": PROTOCOL,
        "io.modelcontextprotocol/clientInfo": {"name": "process-list-boundary-fixture", "version": "1"},
        "io.modelcontextprotocol/clientCapabilities": {},
    }
    commands = [
        ("tools/list", {}),
        ("tools/call", {"name": "relai_process", "arguments": {"workspace": ALIAS, "action": "list"}}),
        ("tools/call", {"name": "relai_process", "arguments": {
            "workspace": ALIAS, "action": "list", "includeTerminal": True, "limit": 1}}),
        ("tools/call", {"name": "relai_read", "arguments": {
            "workspace": ALIAS, "paths": [LABEL], "startLine": 1, "endLine": 1,
            "guidanceMode": "compact", "maxBytes": 1000}}),
        ("tools/list", {}),
    ]
    return [dict(id=id, method=method, jsonrpc="2.0", params={**params, "_meta": metadata})
            for id, (method, params) in enumerate(commands, 1)]


def check_replies(replies, prohibited):
    assert [r.get("id") for r in replies] == list(range(1, 6))
    assert all(r.get("jsonrpc") == "2.0" for r in replies)
    assert all(value not in json.dumps(replies) for value in prohibited)
    for i in (0, 4):
        assert [t["name"] for t in sorted(replies[i]["result"]["tools"], key=lambda t:t["name"])] == BASE_TOOLS
    for i in (1, 2):
        # This is a refusal rather than ok:true,count:0 or a dummy roster.
        assert replies[i]["error"] == {"code": -32602, "message": "Unknown tool."}
        assert "result" not in replies[i]
        assert "processes" not in replies[i]["error"]
    body = replies[3]["result"]["structuredContent"]
    assert body["ok"] is True and body["workspace"] == ALIAS
    [row] = body["items"]
    assert row["path"] == LABEL and row["content"] == SOURCE
    assert row["sha256"] == hashlib.sha256(SOURCE.encode()).hexdigest()


def get_port(stdout):
    ready = bytearray()
    deadline = time.monotonic() + TIMEOUT
    with selectors.DefaultSelector() as selector:
        selector.register(stdout, selectors.EVENT_READ)
        while b"\n" not in ready:
            left = deadline - time.monotonic()
            assert left > 0 and selector.select(left), "local fixture readiness timeout"
            more = os.read(stdout.fileno(), 512 - len(ready))
            assert more, "invalid local fixture readiness"
            ready.extend(more)
    assert ready.endswith(b"\n") and ready.count(b"\n") == 1
    port = json.loads(ready)["port"]
    assert isinstance(port, int) and 1 <= port <= 65535
    return port


def http_send(port, token, request):
    headers = {"Authorization": "Bearer " + token, "MCP-Method": request["method"], "MCP-Protocol-Version": PROTOCOL,
               "Content-Type": "application/json", "Accept": "application/json, text/event-stream", "Connection": "close"}
    if request["method"] == "tools/call":
        headers["MCP-Name"] = request["params"]["name"]
    conn = HTTPConnection("127.0.0.1", port, timeout=TIMEOUT)
    try:
        conn.request("POST", "/mcp", json.dumps(request).encode(), headers)
        response = conn.getresponse()
        payload = response.read(LIMIT + 1)
        assert response.status == 200 and len(payload) <= LIMIT
        assert response.getheader("Content-Type").split(";")[0] == "application/json"
        assert response.getheader("Cache-Control") == "no-store"
        return json.loads(payload)
    finally:
        conn.close()


def run(service, sha, assets):
    assert digest(service) == sha
    # Both children see independent temporary configuration and no inherited PATH.
    for transport in ("stdio", "localhost"):
        with tempfile.TemporaryDirectory(prefix="relai-process-list-boundary-") as d:
            root = Path(d).resolve()
            env, config = setup(root)
            before = snapshot(root)
            requests = frames()
            if transport == "stdio":
                wire = "".join(json.dumps(r) + "\n" for r in requests).encode()
                done = subprocess.run([service, "--stdio", "--config", config], cwd=root, env=env,
                                      input=wire, capture_output=True, timeout=TIMEOUT, check=True)
                assert not done.stderr and len(done.stdout) <= LIMIT
                check_replies([json.loads(line) for line in done.stdout.splitlines()], [str(root)])
            else:
                token = secrets.token_hex(32)
                env["REL_AI_MCP_TOKEN"] = token
                args = [service, "--public", assets, "--port", "0", "--managed", "--mcp-config", config]
                with subprocess.Popen(args, cwd=root, env=env, stdin=subprocess.PIPE,
                                      stdout=subprocess.PIPE, stderr=subprocess.PIPE) as proc:
                    try:
                        port = get_port(proc.stdout)
                        check_replies([http_send(port, token, r) for r in requests], [str(root), token])
                        proc.stdin.close()
                        assert proc.wait(timeout=TIMEOUT) == 0
                        assert not proc.stdout.read(1) and not proc.stderr.read(1)
                    finally:
                        if proc.poll() is None:
                            proc.terminate()
                            try:
                                proc.wait(timeout=TIMEOUT)
                            except subprocess.TimeoutExpired:
                                proc.kill()
                                proc.wait(timeout=TIMEOUT)
            after = snapshot(root)
            assert after == before, (transport, [k for k in sorted(before.keys() | after.keys()) if before.get(k) != after.get(k)])
    assert digest(service) == sha
    print(json.dumps({"serviceSha256": sha, "transports": ["stdio", "authorized-localhost-http"],
                      "processListRefusals": 4, "normalReadControls": 2,
                      "catalogsChecked": 4, "dummyListReturned": False,
                      "syntheticFixturesUnchanged": True, "cleanEof": True}))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("service", type=Path)
    parser.add_argument("sha256")
    parser.add_argument("assets", type=Path)
    a = parser.parse_args()
    assert re.fullmatch("[0-9a-f]{64}", a.sha256)
    run(a.service.resolve(strict=True), a.sha256, a.assets.resolve(strict=True))
