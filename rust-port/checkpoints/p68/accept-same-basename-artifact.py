#!/usr/bin/env python3
"""Verify independent exact artifacts with one shared basename on isolated stdio."""
import argparse
import base64
import hashlib
import json
import os
from pathlib import Path
import re
import runpy
import select
import shutil
import subprocess
import sys
import tempfile
import time

TAG = "d3fe775b8f61d858c6e205fba970bc4a21f43376"
HELPER_SHA = "7cda1d674805d687f61ad02ebb6b56e73d43504a853a879e5657aa57e130389f"
NODE_SHA = "8a22a371fd85aecf5411636574309f6380fbc42694aaf0651a089a8ef9c44e52"
ALIAS = "resource-navigation-smoke"
MIME = "application/json"
FILES = {
    "docs/review.md": "# Fixture A\r\nRésumé ✓\r\n".encode(),
    "guide/review.md": "# Fixture B\r\nRésumé ✓\r\n".encode(),
}
UNGRANTED = "private/review.md"
assert len(set(map(len, FILES.values()))) == 1
TIMEOUT = 10
LIMIT = 65536
NODE_GUARD = """import cp from 'node:child_process';
import net from 'node:net';
import tls from 'node:tls';
import http from 'node:http';
import https from 'node:https';
import dgram from 'node:dgram';
import {syncBuiltinESMExports} from 'node:module';
const deny = () => { throw Object.assign(new Error('external effects disabled in fixture'), {code: 'ENOENT'}); };
for (const id of ['spawn', 'spawnSync', 'exec', 'execSync', 'execFile', 'execFileSync', 'fork']) cp[id] = deny;
net.Socket.prototype.connect = net.createConnection = net.connect = tls.connect =
  http.get = http.request = https.get = https.request = dgram.createSocket = globalThis.fetch = deny;
syncBuiltinESMExports();
"""


def observe(root, service, is_stock, helper):
    check, frame, snapshot = (helper[key] for key in ("check", "frame", "snapshot"))
    root.mkdir(mode=0o700)
    for folder in ("home", "tmp", "project"):
        (root / folder).mkdir(mode=0o700)
    project = root / "project"
    for path, data in FILES.items():
        leaf = project / path
        leaf.parent.mkdir(mode=0o700)
        leaf.write_bytes(data)
        leaf.chmod(0o600)
    if not is_stock:
        leaf = project / UNGRANTED
        leaf.parent.mkdir(mode=0o700)
        leaf.write_bytes(b"NOT IN GRANT")
        leaf.chmod(0o600)
    config = root / "config.json"
    config.write_text(json.dumps({
        "version": 7, "stateDir": str(root / "state"),
        "telemetry": {"usageReportingEnabled": False, "diagnosticsEnabled": False, "endpoint": ""},
        "workspaces": {ALIAS: {"path": str(project)}},
    }), encoding="utf-8")
    config.chmod(0o600)
    env = {"HOME": str(root / "home"), "TMPDIR": str(root / "tmp"), "PATH": "",
           "XDG_CONFIG_HOME": str(root / "home"), "XDG_STATE_HOME": str(root / "home"),
           "LC_ALL": "C.UTF-8", "REL_AI_MCP_DISABLE_UPDATE_CHECK": "1",
           "REL_AI_MCP_ISOLATED": "1", "REL_AI_REDUCED_BACKGROUND_WORK": "1"}
    if is_stock:
        node, entry = service
        guard = root / "local-fixture-only.mjs"
        guard.write_text(NODE_GUARD, encoding="utf-8")
        env.update(REL_AI_MCP_CONFIG=str(config), NODE_NO_WARNINGS="1")
        argv = [node, "--import", guard, entry]
    else:
        env.update(REL_AI_MCP_READ_WORKSPACE=ALIAS, REL_AI_MCP_READ_PATHS=json.dumps(list(FILES)))
        argv = [service, "--stdio", "--config", config]
    before = snapshot(root)
    with subprocess.Popen(argv, cwd=root, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                          stderr=subprocess.PIPE) as proc:
        pending = bytearray()
        count, output_size = 0, 0

        def request(method, params):
            nonlocal count, output_size
            count += 1
            proc.stdin.write(frame(count, method, params))
            proc.stdin.flush()
            deadline = time.monotonic() + TIMEOUT
            while b"\n" not in pending:
                left = deadline - time.monotonic()
                check(left > 0 and select.select([proc.stdout], [], [], left)[0], f"{method} timed out")
                data = os.read(proc.stdout.fileno(), 8192)
                output_size += len(data)
                check(data and output_size <= LIMIT, "fixture wire exceeded its bound")
                pending.extend(data)
            offset = pending.index(b"\n")
            reply = json.loads(pending[:offset])
            del pending[:offset + 1]
            check(reply.get("jsonrpc") == "2.0" and reply.get("id") == count, "no matching artifact reply")
            return reply

        def call(args):
            return request("tools/call", {"name": "relai_read", "arguments": args})

        def receipt(path):
            args = {"workspace": ALIAS, "paths": [path], "asResource": True, "guidanceMode": "none"}
            reply = call(args)
            body = reply["result"]["structuredContent"]
            assert body["ok"] is True and body["workspace"] == ALIAS
            [row] = body["items"]
            uri = row["resourceUri"]
            link = body["resourceLink"]
            assert uri == link["uri"] and uri.startswith("relai://artifact/")
            assert row["sha256"] == hashlib.sha256(FILES[path]).hexdigest()
            assert row["bytes"] == link["size"] == len(FILES[path])
            assert row["path"] == path and row["name"] == link["name"] == "review.md"
            assert row["mimeType"] == link["mimeType"] == "text/markdown"
            assert row["expiresAt"].endswith("Z")
            if not is_stock:
                assert str(project) not in json.dumps(body) and UNGRANTED not in json.dumps(body)
            return uri

        def redeem(path, uri):
            response = request("resources/read", {"uri": uri})["result"]
            assert response["ttlMs"] == 0 and response["cacheScope"] == "private"
            [body] = response["contents"]
            assert body["uri"] == uri and body["mimeType"] == "text/markdown"
            assert base64.b64decode(body["blob"], validate=True) == FILES[path]

        try:
            discover = request("server/discover", {})["result"]
            assert helper["PROTOCOL"] in discover.get("supportedVersions", [])
            first, second = FILES
            first_uri = receipt(first)
            second_uri = receipt(second)
            assert first_uri != second_uri
            redeem(second, second_uri)
            redeem(first, first_uri)
            redeem(second, second_uri)
            if not is_stock:
                listing = request("resources/list", {})["result"]
                assert first_uri not in json.dumps(listing) and second_uri not in json.dumps(listing)
                tools = request("tools/list", {})["result"]["tools"]
                assert "relai_changes" not in {entry["name"] for entry in tools}
                rejected = request("tools/call", {"name": "relai_changes", "arguments": {
                    "workspace": ALIAS, "action": "diff", "path": first, "scope": "workspace", "staged": False,
                }})
                assert rejected["error"] == {"code": -32602, "message": "Unknown tool."}
                for target in (UNGRANTED, "review.md"):
                    diff = call({"workspace": ALIAS, "paths": [target],
                                 "asResource": True, "guidanceMode": "none"})
                    assert diff["error"] == {"code": -32602, "message": "File resource unavailable."}
            proc.stdin.close()
            assert proc.wait(timeout=TIMEOUT) == 0
            assert not pending and not proc.stdout.read(1) and not proc.stderr.read(1)
        finally:
            if proc.poll() is None:
                proc.kill()
                proc.wait(timeout=TIMEOUT)
    after = snapshot(root)
    if is_stock:
        for key, value in before.items():
            if key == "config.json" or key.startswith("project"):
                assert after.get(key) == value
    else:
        assert before == after
    return {"distinctEqualLengthArtifacts": 2, "interleavedRedemptions": 3,
            "byteCountEach": len(next(iter(FILES.values()))), "cleanEof": True, "projectUnchanged": True}


def tag_entry(tag, stock, node, helper):
    check, digest = helper["check"], helper["digest"]
    check(digest(node) == NODE_SHA, "pinned stock Node SHA-256 mismatch")
    git = shutil.which("git", path=os.defpath)
    check(git is not None, "local Git is required for tagged comparison")
    env = {"PATH": os.defpath, "LC_ALL": "C", "GIT_OPTIONAL_LOCKS": "0", "GIT_NO_LAZY_FETCH": "1",
           "GIT_CONFIG_NOSYSTEM": "1", "GIT_CONFIG_GLOBAL": os.devnull, "GIT_ALLOW_PROTOCOL": "",
           "GIT_TERMINAL_PROMPT": "0"}

    def git_read(*args):
        output = subprocess.run([git, "-C", tag, *args], env=env, stdin=subprocess.DEVNULL,
                                capture_output=True, timeout=TIMEOUT, check=False)
        check(output.returncode == 0, "local stock Git verification failed")
        return output.stdout

    check(git_read("rev-parse", "HEAD").decode().strip() == TAG, "stock checkout is not exact 1.3.0")
    for p in ("bin/rel-ai-mcp.js", "src/config.js", "src/mcpServer.ts", "src/resources.js",
              "src/tools/status.js", "src/server.js", "src/safety.js", "src/artifactResources.js", "src/localRepoBridge.ts", "package-lock.json"):
        check(git_read("show", f"{TAG}:{p}") == (stock / p).read_bytes(), f"prepared stock file changed: {p}")
    check((stock / "node_modules").is_dir(), "the prepared stock checkout lacks local dependencies")
    return node, stock / "bin/rel-ai-mcp.js"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("service", type=Path, help="path to the compiled Linux relai-service")
    parser.add_argument("--sha256", help="optional expected SHA-256 of the service")
    parser.add_argument("--tag", type=Path, help="optional local exact 1.3.0 Git checkout")
    parser.add_argument("--stock", type=Path, help="optional prepared tagged tree with dependencies")
    parser.add_argument("--node", type=Path, help="optional pinned Linux Node v26.8.2 executable")
    args = parser.parse_args()
    try:
        check_stock = args.tag is not None or args.stock is not None or args.node is not None
        if check_stock and None in (args.tag, args.stock, args.node):
            raise ValueError("provide --tag, --stock and --node together")
        if not sys.platform.startswith("linux"):
            raise ValueError("this smoke targets Linux")
        if args.sha256 is not None and re.fullmatch(r"[a-f0-9]{64}", args.sha256) is None:
            raise ValueError("expected SHA-256 must be lowercase hex")
        service = args.service.resolve(strict=True)
        if not service.is_file() or not os.access(service, os.X_OK):
            raise ValueError("service must be an executable file")
        here = Path(__file__).resolve()
        helper_path = here.with_name("backend-smoke.py")
        if not helper_path.is_file():
            helper_path = here.parents[2] / "backend" / "tests" / "backend-smoke.py"
        if hashlib.sha256(helper_path.read_bytes()).hexdigest() != HELPER_SHA:
            raise ValueError("pinned transport fixture helper SHA-256 mismatch")
        helper = runpy.run_path(str(helper_path))
        check, digest = helper["check"], helper["digest"]
        service_sha = digest(service)
        check(args.sha256 is None or args.sha256 == service_sha, "service SHA-256 mismatch")
        if not check_stock:
            raise ValueError("tag replay requires --tag, --stock and --node")
        node = args.node.resolve(strict=True)
        installed = tag_entry(args.tag.resolve(strict=True), args.stock.resolve(strict=True), node, helper)
        with tempfile.TemporaryDirectory(prefix="relai-p68-artifact-") as directory:
            root = Path(directory)
            stock = observe(root / "stock", installed, True, helper)
            port = observe(root / "rust", service, False, helper)
            assert stock == port
        assert digest(service) == service_sha and digest(node) == NODE_SHA
        print(json.dumps({"status": "pass", "serviceSha256": service_sha, "tag": TAG,
                          "sameBasenameMetadataAndBytesMatchTag": True,
                          "ungrantedAndBasenameOnlyArtifactTargetsDenied": True,
                          "ordinaryGitDiffUnknownAndUnadvertised": True,
                          "noPrivateOwnerReviewInvoked": True,
                          "snapshot": port}, sort_keys=True))
    except (ValueError, OSError, subprocess.SubprocessError, KeyError, TypeError, AttributeError) as exc:
        print(f"Linux backend navigation resources smoke failed: {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
