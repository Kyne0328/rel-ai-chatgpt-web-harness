#!/usr/bin/env python3
"""Redeem an ordinary exact-grant document bundle without exposing links in public catalogs."""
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
ALIAS = "Resource Bundle"
TEMPLATES = "resources/templates/list"
ARTIFACT = "relai://artifact/{token}"
LABELS = tuple(f"notes/review-{index}.md" for index in range(1, 10))
HIDDEN = "notes/not-requested.md"
PRIOR = "36a22cde296d0d4e5e8ede42f8deb20471c28c210556da923212acac970d498a"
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
              "src/artifactResources.js", "src/tools/status.js", "src/server.js", "src/safety.js", "src/localRepoBridge.ts", "package-lock.json"):
        check(git_read("show", f"{TAG}:{p}") == (stock / p).read_bytes(), f"prepared stock file changed: {p}")
    check((stock / "node_modules").is_dir(), "the prepared stock checkout lacks local dependencies")
    return node, stock / "bin/rel-ai-mcp.js"


def observe(root, service, stock, helper):
    check, frame, snapshot = (helper[key] for key in ("check", "frame", "snapshot"))
    root.mkdir(mode=0o700)
    for name in ("project/notes", "home", "tmp"):
        (root / name).mkdir(parents=True, mode=0o700)
    project = root / "project"
    entries = {label: f"# synthetic bundle entry {i}\r\n".encode("ascii")
               for i, label in enumerate(LABELS + (HIDDEN,), 1)}
    for label, data in entries.items():
        path = project / label
        path.write_bytes(data)
        path.chmod(0o600)
    config = root / "config.json"
    config.write_text(json.dumps({"version": 7, "stateDir": str(root / "state"),
        "workspaces": {ALIAS: {"path": str(project)}},
        "telemetry": {"usageReportingEnabled": False, "diagnosticsEnabled": False, "endpoint": ""}}))
    config.chmod(0o600)
    env = {"HOME": str(root / "home"), "TMPDIR": str(root / "tmp"), "PATH": "",
           "XDG_CONFIG_HOME": str(root / "home"), "XDG_STATE_HOME": str(root / "home"),
           "LC_ALL": "C.UTF-8", "REL_AI_MCP_DISABLE_UPDATE_CHECK": "1",
           "REL_AI_MCP_ISOLATED": "1", "REL_AI_REDUCED_BACKGROUND_WORK": "1"}
    if stock:
        node, entry = service
        guard = root / "fixture-only.mjs"
        guard.write_text(NODE_GUARD)
        env.update(REL_AI_MCP_CONFIG=str(config), NODE_NO_WARNINGS="1")
        argv = [node, "--import", guard, entry]
    else:
        env.update(REL_AI_MCP_READ_WORKSPACE=ALIAS, REL_AI_MCP_READ_PATHS=json.dumps(LABELS))
        argv = [service, "--stdio", "--config", config]
    before = snapshot(root)
    with subprocess.Popen(argv, cwd=root, env=env, stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE, stderr=subprocess.PIPE) as process:
        calls, seen, pending = 0, 0, bytearray()
        try:
            def request(method, params, expect_refusal=False):
                nonlocal calls, seen
                calls += 1
                process.stdin.write(frame(calls, method, params))
                process.stdin.flush()
                deadline = time.monotonic() + TIMEOUT
                while b"\n" not in pending:
                    remaining = deadline - time.monotonic()
                    check(remaining > 0 and select.select([process.stdout], [], [], remaining)[0],
                          f"{method} timed out")
                    part = os.read(process.stdout.fileno(), 8192)
                    seen += len(part)
                    check(part and seen <= LIMIT, f"{method} reply closed early or exceeded the wire bound")
                    pending.extend(part)
                index = pending.index(b"\n")
                reply = json.loads(pending[:index])
                del pending[:index + 1]
                check(reply["jsonrpc"] == "2.0" and type(reply["id"]) is int and reply["id"] == calls,
                      f"{method} returned inconsistent reply identity")
                if expect_refusal:
                    check(reply.get("error") == {"code": -32602, "message": "File resource unavailable."}
                          and "result" not in reply, "candidate did not preserve the local receipt budget")
                    return None
                body = reply["result"]
                check("error" not in reply and HIDDEN not in json.dumps(body),
                      f"{method} failed or disclosed a label outside the bundle")
                if not stock or method != "tools/call":
                    check(body.get("resultType") == "complete" and body.get("cacheScope") == "private"
                          and (stock or body.get("ttlMs") == 0), f"{method} changed its private result envelope")
                return body

            def catalogs(issued=()):
                resources = request("resources/list", {})["resources"]
                templates = request(TEMPLATES, {})["resourceTemplates"]
                data = json.dumps([resources, templates])
                check(any(row["uri"] == "relai://server/workspaces" for row in resources)
                      and sum(row["uriTemplate"] == ARTIFACT for row in templates) == 1,
                      "resource catalog or eligible template disappeared")
                check("synthetic bundle entry" not in data and all(uri not in data for uri in issued),
                      "passive catalog disclosed a live private receipt or content")
                return resources, templates

            def tool(label, resource=False, expect_refusal=False):
                args = {"workspace": ALIAS, "paths": [label], "guidanceMode": "none"}
                if resource:
                    args["asResource"] = True
                value = request("tools/call", {"name": "relai_read", "arguments": args}, expect_refusal)
                if expect_refusal:
                    return None
                out = value["structuredContent"]
                check(value["isError"] is False and out["ok"] is True and out["workspace"] == ALIAS
                      and out["requestedCount"] == out["returnedCount"] == 1 and not out.get("skipped"),
                      "ordinary exact bundle read did not return one item")
                [item] = out["items"]
                check(item["path"] == label and item["bytes"] == len(entries[label])
                      and item["sha256"] == hashlib.sha256(entries[label]).hexdigest(),
                      "receipt did not identify the selected exact file and bytes")
                if not resource:
                    check(item["type"] == "file" and item["content"].encode("utf-8") == entries[label]
                          and "resourceUri" not in item, "inline fallback did not return the exact ninth document")
                    return None
                [link] = [part for part in value["content"] if part.get("type") == "resource_link"]
                uri = link["uri"]
                check(out["resourceLink"] == link and item["resourceUri"] == uri
                      and re.fullmatch(r"relai://artifact/[A-Za-z0-9_-]{40,4096}" if stock
                                       else r"relai://artifact/[A-Za-z0-9_-]{43}", uri) is not None,
                      "resource reference and receipt link were inconsistent")
                check(item["type"] == "artifact" and item["mimeType"] == link["mimeType"] == "text/markdown"
                      and item["bytes"] == link["size"] and Path(label).name == item["name"] == link["name"]
                      and "synthetic bundle entry" not in json.dumps(value), "receipt exposed its body or mislabeled it")
                return uri

            baseline_catalog = catalogs()
            produced = {label: tool(label, resource=True) for label in LABELS[:8]}
            check(len(set(produced.values())) == 8, "visible links did not identify eight independent receipts")
            ninth = tool(LABELS[8], resource=True, expect_refusal=not stock)
            if stock:
                check(ninth not in produced.values(), "tagged ninth receipt was not independent")
            tool(LABELS[8])
            check(catalogs(tuple(produced.values()) + ((ninth,) if stock else ())) == baseline_catalog,
                  "catalog changed when the local receipt budget filled")
            projections = []
            for label, uri in reversed(tuple(produced.items())):
                [content] = request("resources/read", {"uri": uri})["contents"]
                check(content["uri"] == uri and content["mimeType"] == "text/markdown"
                      and base64.b64decode(content["blob"], validate=True) == entries[label],
                      "a retained receipt no longer returned its own original document")
                projections.append((label, hashlib.sha256(entries[label]).hexdigest(), content["mimeType"]))
            check(catalogs(tuple(produced.values())) == baseline_catalog
                  and calls == 24, "full discovery, document reads and relisting were not exercised")
            process.stdin.close()
            check(process.wait(timeout=TIMEOUT) == 0 and not pending
                  and not process.stdout.read(1) and not process.stderr.read(1), "service did not close cleanly")
        finally:
            if process.poll() is None:
                process.kill()
                process.wait(timeout=TIMEOUT)
    after = snapshot(root)
    if stock:
        check(all(after.get(k) == value for k, value in before.items() if k.startswith("project") or k == "config.json"),
              "tagged reference changed fixture project or config")
    else:
        check(after == before, "scoped service changed its disposable local filesystem")
    return projections

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("service", type=Path)
    parser.add_argument("--sha256", required=True)
    for name in ("tag", "stock", "node"):
        parser.add_argument("--" + name, type=Path)
    args = parser.parse_args()
    here = Path(__file__).resolve()
    path = here.with_name("backend-smoke.py")
    if not path.is_file():
        path = here.parents[2] / "backend" / "tests" / "backend-smoke.py"
    if hashlib.sha256(path.read_bytes()).hexdigest() != HELPER_SHA:
        raise ValueError("pinned smoke helper mismatch")
    helper = runpy.run_path(str(path))
    check, digest = helper["check"], helper["digest"]
    service = args.service.resolve(strict=True)
    check(sys.platform.startswith("linux") and digest(service) == args.sha256, "wrong service platform or SHA-256")
    with tempfile.TemporaryDirectory(prefix="relai-resource-bundle-") as d:
        root = Path(d)
        check(not any((args.tag, args.stock, args.node)) or all((args.tag, args.stock, args.node)),
              "provide all three pinned tag arguments together")
        scoped = observe(root / "scoped", service, False, helper)
        if args.tag:
            tagged = tag_entry(args.tag.resolve(), args.stock.resolve(), args.node.resolve(), helper)
            reference = observe(root / "reference", tagged, True, helper)
            check(scoped == reference, "tagged and scoped round-trip label/digest/MIME projections disagreed")
            check(digest(args.node.resolve()) == NODE_SHA, "reference executable changed during comparison")
    check(digest(service) == args.sha256, "service changed while running")
    print(json.dumps({"status": "pass", "service_sha256": args.sha256, "p83_verified_binary": args.sha256 == PRIOR,
        "tagged_replies": 24 if args.tag else 0, "scoped_replies": 24, "exact_document_receipts_opened": 8,
        "reverse_order_roundtrip": True, "ninth_receipt_refused_only_by_scoped_budget": bool(args.tag),
        "ninth_document_remained_inline": True, "public_catalogs_unchanged": True, "source_changed": False},
        sort_keys=True))

if __name__ == "__main__":
    main()
