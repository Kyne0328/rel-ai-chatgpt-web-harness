#!/usr/bin/env python3
"""Tagged Workspace Profile for conventional Rust and Python exact manifests."""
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
CASES = {
    "python": (["pyproject.toml", "requirements.txt", "poetry.lock", "Pipfile", "nested/Cargo.toml"],
               ["pyproject.toml", "requirements.txt", "poetry.lock", "Pipfile"], ["Python project"],
               ["Cargo.toml"]),
    "rust": (["Cargo.toml", "Cargo.lock", "examples/pyproject.toml"],
             ["Cargo.toml"], ["Rust project"], ["pyproject.toml", "requirements.txt"]),
    "mixed": (["pyproject.toml", "requirements.txt", "Cargo.toml", "Cargo.lock", "extras/Pipfile"],
              ["pyproject.toml", "requirements.txt", "Cargo.toml"], ["Python project", "Rust project"], []),
}
MARKER = "P75-MANIFEST-CONTENT-NOT-OUTPUT"
CONTENTS = {
    "pyproject.toml": b'[project]\nname = "profile-fixture"\nversion = "0.1.0"\ndescription = "P75-MANIFEST-CONTENT-NOT-OUTPUT"\n',
    "requirements.txt": b"fixture-dependency==1.0\n",
    "poetry.lock": b"[metadata]\nlock-version = \"2.1\"\n",
    "Pipfile": b"[packages]\n",
    "Cargo.toml": b'[package]\nname = "profile-fixture"\nversion = "0.1.0"\nedition = "2024"\ndescription = "P75-MANIFEST-CONTENT-NOT-OUTPUT"\n',
    "Cargo.lock": b"# generated fixture lock metadata\nversion = 4\n",
}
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


def observe(root, service, is_stock, helper, approved, expected_names, expected_hints, outside_grant):
    check, frame, snapshot = (helper[key] for key in ("check", "frame", "snapshot"))
    root.mkdir(mode=0o700)
    for folder in ("home", "tmp", "project"):
        (root / folder).mkdir(mode=0o700)
    project = root / "project"
    (project / "nested").mkdir(mode=0o700)
    present = approved if is_stock else [*approved, *outside_grant]
    for name in present:
        leaf = project / name
        leaf.parent.mkdir(parents=True, mode=0o700, exist_ok=True)
        leaf.write_bytes(CONTENTS[leaf.name])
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
        env.update(REL_AI_MCP_READ_WORKSPACE=ALIAS,
                   REL_AI_MCP_READ_PATHS=json.dumps(approved))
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
            check(reply.get("jsonrpc") == "2.0" and reply.get("id") == count and "error" not in reply,
                  "no matching resource reply")
            return reply["result"]

        try:
            discover = request("server/discover", {})
            check(helper["PROTOCOL"] in discover.get("supportedVersions", []), "protocol drift")
            listing = request("resources/list", {})
            rows = {row["name"].rsplit(" ", 1)[1]: row for row in listing["resources"]
                    if row.get("uri", "").startswith(f"relai://workspace/{ALIAS}/")}
            check(sorted(rows) == ["Inspect", "Profile", "Tree"], f"unexpected scoped catalog: {sorted(rows)}")
            for name in ("Profile", "Inspect"):
                row = rows[name]
                uri = f"relai://workspace/{ALIAS}/{name.lower()}"
                assert row["uri"] == uri and row["mimeType"] == MIME
                [item] = request("resources/read", {"uri": row["uri"]})["contents"]
                assert item["uri"] == uri and item["mimeType"] == MIME
                obj = json.loads(item["text"])
                profile = obj if name == "Profile" else obj["profile"]
                assert profile["manifests"] == expected_names and profile["hints"] == expected_hints
                assert "manifestContents" not in profile
                if not is_stock:
                    assert profile["completeWorkspaceProfile"] is False
                    assert profile["coverage"] == "explicitFixedManifestGrant"
                    assert "discoveredCommands" not in profile and "root" not in profile
                    assert all(x not in profile["manifests"] for x in [*approved, *outside_grant] if x not in expected_names)
            assert count == 4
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
    return {"manifestNames": expected_names, "projectHints": expected_hints,
            "direct_and_nested_profile": True, "project_unchanged": True}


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
        with tempfile.TemporaryDirectory(prefix="relai-p75-rust-python-") as directory:
            root = Path(directory)
            for case, spec in CASES.items():
                t = observe(root / f"tagged-{case}", installed, True, helper, *spec)
                candidate = observe(root / f"port-{case}", service, False, helper, *spec)
                assert t == candidate
                results[case] = candidate
        assert digest(service) == service_sha and digest(node) == NODE_SHA
        print(json.dumps({"status": "pass", "serviceSha256": service_sha, "tag": TAG,
                          "ungrantedAlternateStackAndNestedManifestDoNotAffectHint": True,
                          "metadataOnly": True, "taggedProfileAndInspectMatched": True, "fixtures": results}, sort_keys=True))
    except (ValueError, OSError, subprocess.SubprocessError, KeyError, TypeError, AttributeError) as exc:
        print(f"Linux backend navigation resources smoke failed: {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
