#!/usr/bin/env python3
"""Reconnect using a previously cataloged public Tree URI while observing fresh bounded metadata."""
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
ALIAS = "Release Notes"
MIME = "application/json"
FIRST = "notes/guide.txt"
READY = "ready.md"
PACKAGE = "package.json"
LABELS = [FIRST, PACKAGE, READY]
MARKERS = ("synthetic-current-note", "synthetic-created-note", "synthetic-package-body")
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


def observe(root, service, stock, helper):
    check, frame, snapshot = (helper[key] for key in ("check", "frame", "snapshot"))
    root.mkdir(mode=0o700)
    for name in ("home", "tmp"):
        (root / name).mkdir(mode=0o700)
    project = root / "project"
    (project / "notes").mkdir(parents=True, mode=0o700)
    (project / FIRST).write_text("# synthetic-current-note\n", encoding="utf-8")
    (project / PACKAGE).write_text('{"name":"synthetic-package-body","version":"1.0.0"}\n', encoding="utf-8")
    for path in (FIRST, PACKAGE):
        (project / path).chmod(0o600)
    config = root / "config.json"
    config.write_text(json.dumps({
        "version": 7, "stateDir": str(root / "state"), "workspaces": {ALIAS: {"path": str(project)}},
        "telemetry": {"usageReportingEnabled": False, "diagnosticsEnabled": False, "endpoint": ""},
    }), encoding="utf-8")
    config.chmod(0o600)
    env = {"HOME": str(root / "home"), "TMPDIR": str(root / "tmp"),
           "XDG_CONFIG_HOME": str(root / "home"), "XDG_STATE_HOME": str(root / "home"),
           "PATH": "", "LC_ALL": "C.UTF-8", "REL_AI_MCP_DISABLE_UPDATE_CHECK": "1",
           "REL_AI_MCP_ISOLATED": "1", "REL_AI_REDUCED_BACKGROUND_WORK": "1"}
    if stock:
        node, entry = service
        guard = root / "local-fixture-only.mjs"
        guard.write_text(NODE_GUARD, encoding="utf-8")
        env.update(REL_AI_MCP_CONFIG=str(config), NODE_NO_WARNINGS="1")
        argv = [node, "--import", guard, entry]
    else:
        env.update(REL_AI_MCP_READ_WORKSPACE=ALIAS, REL_AI_MCP_READ_PATHS=json.dumps(LABELS))
        argv = [service, "--stdio", "--config", config]
    config_snapshot = (config.read_bytes(), config.stat().st_ino, config.stat().st_mode)

    def run(cached=None):
        before = snapshot(root)
        with subprocess.Popen(argv, cwd=root, env=env, stdin=subprocess.PIPE,
                              stdout=subprocess.PIPE, stderr=subprocess.PIPE) as p:
            index, seen = 0, 0
            pending = bytearray()

            def request(method, params, stock_ttl):
                nonlocal index, seen
                index += 1
                p.stdin.write(frame(index, method, params))
                p.stdin.flush()
                deadline = time.monotonic() + TIMEOUT
                while b"\n" not in pending:
                    remaining = deadline - time.monotonic()
                    check(remaining > 0 and select.select([p.stdout], [], [], remaining)[0], f"{method} timed out")
                    chunk = os.read(p.stdout.fileno(), 8192)
                    seen += len(chunk)
                    check(chunk and seen <= LIMIT, "ordinary metadata reply exceeded the fixture limit")
                    pending.extend(chunk)
                offset = pending.index(b"\n")
                response = json.loads(pending[:offset])
                del pending[:offset + 1]
                check(response.get("jsonrpc") == "2.0" and response.get("id") == index and "error" not in response,
                      "normal catalog-derived request did not succeed")
                result = response["result"]
                check(result.get("resultType") == "complete" and result.get("cacheScope") == "private"
                      and result.get("ttlMs") == (stock_ttl if stock else 0), "ordinary resource cache metadata changed")
                check(all(marker not in json.dumps(result) for marker in MARKERS),
                      "passive resource response included source content")
                return result

            def catalog():
                entries = request("resources/list", {}, 15000)["resources"]
                [entry] = [item for item in entries if item["name"] == f"Workspace {ALIAS} Tree"]
                check(entry["uri"] == "relai://workspace/Release%20Notes/tree" and entry["mimeType"] == MIME,
                      "normal catalog lost the encoded Tree URI or MIME type")
                return {key: entry[key] for key in ("uri", "name", "mimeType")}

            def read(entry):
                [content] = request("resources/read", {"uri": entry["uri"]}, 5000)["contents"]
                check(content["uri"] == entry["uri"] and content["mimeType"] == MIME, "actual resource identity changed")
                if not stock:
                    check(str(root) not in content["text"], "bounded metadata leaked root location")
                return json.loads(content["text"])

            try:
                discover = request("server/discover", {}, 30000)
                check(helper["PROTOCOL"] in discover["supportedVersions"]
                      and isinstance(discover["capabilities"]["resources"], dict),
                      "ordinary protocol capability discovery changed")
                if cached is None:
                    item = catalog()
                    body = read(item)
                else:
                    # Use the still valid public catalog URI before any relisted entry.
                    body = read(cached)
                    item = catalog()
                    check(item == cached, "workspace resource catalog identity changed over reconnect")
                    check(read(item) == body, "a fresh catalog produced different content from the cached public URI")
                check(index == (3 if cached is None else 4), "did not exercise all ordinary reconnect requests")
                p.stdin.close()
                check(p.wait(timeout=TIMEOUT) == 0, "local service did not exit normally")
                check(not pending and not p.stdout.read(1) and not p.stderr.read(1), "unexpected trailing output")
            finally:
                if p.poll() is None:
                    p.kill()
                    p.wait(timeout=TIMEOUT)
        after = snapshot(root)
        if stock:
            for key, value in before.items():
                if key == "config.json" or key.startswith("project"):
                    check(after.get(key) == value, "tagged service modified fixture sources or config")
        else:
            check(after == before, "scoped resource service modified sources/config")
        return item, body

    card, first = run()
    mtime_before = project.stat().st_mtime_ns
    check(not (project / READY).exists(), "future fixture label already exists")
    (project / READY).write_text("# synthetic-created-note\n", encoding="utf-8")
    (project / READY).chmod(0o600)
    check(project.stat().st_mtime_ns != mtime_before, "the offline addition did not change root metadata")
    same_card, second = run(card)
    check(same_card == card, "cached public URI changed")
    for body, expected in ((first, LABELS[:-1]), (second, LABELS)):
        check(body["workspace"] == ALIAS and body["files"] == expected and body["fileCount"] == len(expected)
              and body["skipped"] == [] and body["truncated"] is False, "Tree returned stale or wrong labels after reconnect")
        check(body["cache"]["cacheScope"] == "private", "workspace metadata lost its private cache scope")
    if stock:
        old = first["cache"]["revision"]
        new = second["cache"]["revision"]
        check(all(re.fullmatch("[A-Za-z0-9_-]{24}", v) for v in (old, new)) and old != new,
              "tagged normal resource revision did not change on offline addition")
    else:
        check([body["unavailableFiles"] for body in (first, second)] == [1, 0],
              "pregranted unavailable label did not become observable")
        for body in (first, second):
            check(body["cache"] == {"ttlMs": 0, "cacheScope": "private"}
                  and body["coverage"] == "explicitFileGrantMetadata" and body["complete"] is False,
                  "scoped uncached Tree claimed wider evidence or a stock revision")
    check((config.read_bytes(), config.stat().st_ino, config.stat().st_mode) == config_snapshot,
          "reconnect altered the generated config")
    return {"descriptor": card, "before": first["files"], "after": second["files"]}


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
              "src/tools/status.js", "src/server.js", "src/safety.js", "src/localRepoBridge.ts", "package-lock.json"):
        check(git_read("show", f"{TAG}:{p}") == (stock / p).read_bytes(), f"prepared stock file changed: {p}")
    check((stock / "node_modules").is_dir(), "the prepared stock checkout lacks local dependencies")
    return node, stock / "bin/rel-ai-mcp.js"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("service", type=Path, help="path to the compiled Linux relai-service")
    parser.add_argument("--prior", action="store_true", help="assert the known linked P74s mismatch")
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
        with tempfile.TemporaryDirectory(prefix="relai-navigation-resources-") as directory:
            root = Path(directory).resolve()
            port = observe(root / "port", service, False, helper)
            if check_stock:
                node = args.node.resolve(strict=True)
                installed = tag_entry(args.tag.resolve(strict=True), args.stock.resolve(strict=True), node, helper)
                tagged = observe(root / "tagged", installed, True, helper)
                check(tagged == port, "the shared tagged reconnect descriptors or label observations differed")
                check(digest(node) == NODE_SHA, "pinned Node changed during comparison")
        check(digest(service) == service_sha, "service changed during the smoke")
        print(json.dumps({
            "status": "pass", "service_sha256": service_sha, "protocol": helper["PROTOCOL"],
            "tag": TAG if check_stock else None, "tagged_replies": 7 if check_stock else None, "scoped_replies": 7,
            "same_public_catalog_uri_used_before_relist": True, "clean_stdio_reconnects_per_implementation": 1,
            "exact_label_grant_unchanged": True, "pregranted_offline_addition_became_visible": True,
            "scoped_unavailable_counts": [1, 0], "stock_private_revision_updated": check_stock,
            "scoped_private_ttl_remained_zero": True, "no_product_source_change": True,
        }, sort_keys=True))
    except (ValueError, OSError, subprocess.SubprocessError, KeyError, TypeError, AttributeError) as exc:
        print(f"Linux backend navigation resources smoke failed: {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
