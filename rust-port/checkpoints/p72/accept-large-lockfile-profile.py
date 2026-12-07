#!/usr/bin/env python3
"""Tagged Profile metadata for an exact granted large package lock, without byte-cap changes."""
import argparse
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
CASES = {"package-lock.json": b"P72-NOT-OUTPUT\x00" + b"\0" * (2 * 1024 * 1024)}
MARKER = "P72-NOT-OUTPUT"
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


def observe(root, service, is_stock, helper, label, payload, prior=False):
    check, frame, snapshot = (helper[key] for key in ("check", "frame", "snapshot"))
    root.mkdir(mode=0o700)
    for folder in ("home", "tmp", "project"):
        (root / folder).mkdir(mode=0o700)
    project = root / "project"
    (project / "nested").mkdir(mode=0o700)
    nested = f"nested/{label}"
    positive_names = [label, nested]
    negative_names = [".env.synthetic", "pnpm-lock.yaml"]
    # Stock workspace whole-tree inference must not see the Rust-only controls.
    for name in positive_names + ([] if is_stock else negative_names):
        leaf = project / name
        leaf.write_bytes(payload)
        leaf.chmod(0o600)  # The synthetic wrapper is never executable.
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
        env.update(REL_AI_MCP_READ_WORKSPACE=ALIAS,
                   REL_AI_MCP_READ_PATHS=json.dumps([label, nested, ".env.synthetic"]))
        argv = [service, "--stdio", "--config", config]
    before = snapshot(root)
    with subprocess.Popen(argv, cwd=root, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                          stderr=subprocess.PIPE) as proc:
        pending = bytearray()
        count = 0
        output_size = 0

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
            line = bytes(pending[:offset])
            del pending[:offset + 1]
            assert MARKER.encode() not in line
            reply = json.loads(line)
            check(reply.get("jsonrpc") == "2.0" and reply.get("id") == count,
                  "no matching resource reply")
            return reply

        try:
            discover = request("server/discover", {})["result"]
            check(helper["PROTOCOL"] in discover.get("supportedVersions", []), "protocol drift")
            listing = request("resources/list", {})["result"]
            rows = {row["name"].rsplit(" ", 1)[1]: row for row in listing["resources"]
                    if row.get("uri", "").startswith(f"relai://workspace/{ALIAS}/")}
            check(sorted(rows) == ["Inspect", "Profile", "Tree"], f"catalog drift: {sorted(rows)}")
            established = is_stock or not prior
            for name in ("Profile", "Inspect", "Tree"):
                row = rows[name]
                uri = f"relai://workspace/{ALIAS}/{name.lower()}"
                assert row["uri"] == uri and row["mimeType"] == MIME
                reply = request("resources/read", {"uri": row["uri"]})
                if not established and name in ("Profile", "Inspect"):
                    expected = ("Selected workspace manifest metadata unavailable." if name == "Profile"
                                else "Selected workspace navigation metadata unavailable.")
                    assert reply["error"] == {"code": -32602, "message": expected}
                    continue
                [item] = reply["result"]["contents"]
                assert item["uri"] == uri and item["mimeType"] == MIME
                obj = json.loads(item["text"])
                if name in ("Profile", "Inspect"):
                    profile = obj if name == "Profile" else obj["profile"]
                    assert profile["manifests"] == [label] and profile["hints"] == ["Likely package manager: npm"]
                    assert "manifestContents" not in profile
                    if not is_stock:
                        assert profile["completeWorkspaceProfile"] is False
                        assert profile["coverage"] == "explicitFixedManifestGrant"
                        assert "discoveredCommands" not in profile and "root" not in profile
                if name in ("Inspect", "Tree"):
                    tree = obj if name == "Tree" else obj["tree"]
                    if not is_stock:
                        assert tree["files"] == []
                        assert tree["unavailableFiles"] == 2 and tree["complete"] is False
            if not is_stock:
                for method, args in (
                    ("relai_read", {"workspace": ALIAS, "paths": [label], "guidanceMode": "none"}),
                    ("relai_snapshot", {"workspace": ALIAS, "includeFiles": True}),
                ):
                    reply = request("tools/call", {"name": method, "arguments": args})
                    if method == "relai_snapshot":
                        body = reply["result"]["structuredContent"]
                        assert body["files"] == [] and body["manifests"] == []
                    else:
                        payload = reply.get("result", {}).get("structuredContent", {})
                        assert "error" in reply or payload.get("returnedCount") == 0
            proc.stdin.close()
            assert proc.wait(timeout=TIMEOUT) == 0
            assert not pending and not proc.stdout.read(1) and not proc.stderr.read(1)
        finally:
            if proc.poll() is None:
                proc.kill()
                proc.wait(timeout=TIMEOUT)
    after = snapshot(root)
    if is_stock:
        for key,value in before.items():
            if key == "config.json" or key.startswith("project"):
                assert after.get(key) == value
    else:
        assert before == after
    return {"affirmativeProfileMetadata": established, "manifest": label,
            "direct_and_nested_profile": established, "project_unchanged": True}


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
              "src/tools/status.js", "src/server.js", "src/safety.js", "package-lock.json"):
        check(git_read("show", f"{TAG}:{p}") == (stock / p).read_bytes(), f"prepared stock file changed: {p}")
    check((stock / "node_modules").is_dir(), "the prepared stock checkout lacks local dependencies")
    return node, stock / "bin/rel-ai-mcp.js"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("service", type=Path, help="path to the compiled Linux relai-service")
    parser.add_argument("--prior", action="store_true", help="assert the known linked P71 mismatch")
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
        results = {}
        with tempfile.TemporaryDirectory(prefix="relai-p72-large-lockfile-") as directory:
            root = Path(directory)
            for i, (label, data) in enumerate(CASES.items()):
                t = observe(root / f"tagged-{i}", installed, True, helper, label, data)
                candidate = observe(root / f"port-{i}", service, False, helper, label, data, args.prior)
                if args.prior:
                    assert t["affirmativeProfileMetadata"] and not candidate["affirmativeProfileMetadata"]
                else:
                    assert t == candidate
                results[label] = candidate
        assert digest(service) == service_sha and digest(node) == NODE_SHA
        print(json.dumps({"status": "pass", "serviceSha256": service_sha, "tag": TAG,
                          "priorMetadataRefusalReproduced": args.prior,
                          "scopeControls": ["nested same name", "higher-priority ungranted lockfile", "protected", "Read and Snapshot cap", "Tree limit"],
                          "metadataOnly": True, "fixtures": results}, sort_keys=True))
    except (ValueError, OSError, subprocess.SubprocessError, KeyError, TypeError, AttributeError) as exc:
        print(f"Linux backend navigation resources smoke failed: {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
