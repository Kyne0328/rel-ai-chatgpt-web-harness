#!/usr/bin/env python3
"""A genuine public roster and catalog steer passive navigation to the intended exact-grant workspace."""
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
ALPHA = "Release Notes"
BETA = "Release Notes Review"
MIME = "application/json"
SHARED = "docs/guide.txt"
PROJECTS = {
    ALPHA: ("alpha-fixture", "fixtures/alpha", "Cargo.toml", "Rust project", "docs/rust-note.md", "alpha-file-body"),
    BETA: ("beta-fixture", "fixtures/beta", "pyproject.toml", "Python project", "docs/python-note.md", "beta-file-body"),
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


def observe(root, service, stock, helper, selected=None):
    check, frame, snapshot = (helper[key] for key in ("check", "frame", "snapshot"))
    root.mkdir(mode=0o700)
    for name in ("home", "tmp"):
        (root / name).mkdir(mode=0o700)
    workspaces, labels = {}, {}
    for alias, (directory, slug, manifest, _, extra, marker) in PROJECTS.items():
        ws = root / directory
        workspaces[alias] = {"path": str(ws), "repoSlug": slug}
        labels[alias] = sorted([manifest, SHARED, extra], key=str.lower)
        for name in labels[alias]:
            file = ws / name
            file.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
            file.write_text(f"# {marker}\n", encoding="utf-8")
            file.chmod(0o600)

    config = root / "config.json"
    config.write_text(json.dumps({
        "version": 7, "stateDir": str(root / "state"), "workspaces": workspaces,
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
        env.update(REL_AI_MCP_READ_WORKSPACE=selected, REL_AI_MCP_READ_PATHS=json.dumps(labels[selected]))
        argv = [service, "--stdio", "--config", config]
    before = snapshot(root)

    view = {}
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
                  and result.get("ttlMs") == (stock_ttl if stock else 0), "resource cache metadata changed")
            packed = json.dumps(result)
            check(all(meta[-1] not in packed for meta in PROJECTS.values()), "passive navigation disclosed file content")
            if not stock:
                other = next(alias for alias in PROJECTS if alias != selected)
                # Quoted equality avoids treating a prefix of the selected name as an exposure.
                check(json.dumps(other) not in packed and workspaces[other]["path"] not in packed,
                      "separate workspace was surfaced in scoped metadata")
            return result

        def read(desc, stock_ttl):
            [value] = request("resources/read", {"uri": desc["uri"]}, stock_ttl)["contents"]
            check(value["uri"] == desc["uri"] and value["mimeType"] == MIME, "catalog resource identity changed")
            return json.loads(value["text"])

        try:
            discover = request("server/discover", {}, 30000)
            check(helper["PROTOCOL"] in discover["supportedVersions"], "discovery revision changed")
            entries = request("resources/list", {}, 15000)["resources"]
            [roster_item] = [entry for entry in entries if entry["name"] == "Rel.AI MCP Workspaces"]
            check(roster_item["uri"] == "relai://server/workspaces" and roster_item["mimeType"] == MIME,
                  "ordinary catalog did not provide its expected roster")
            roster = read(roster_item, 15000)
            expected = list(PROJECTS) if stock else [selected]
            check(roster["ok"] is True and roster["count"] == len(expected)
                  and [row["alias"] for row in roster["workspaces"]] == expected,
                  "roster did not retain the configured or exact-grant scope")
            scoped_rows = [entry for entry in entries if entry["uri"].startswith("relai://workspace/")]
            check(len(scoped_rows) == 3 * len(expected), "resource catalog disagrees with available workspace roster")
            for row in roster["workspaces"]:
                alias = row["alias"]
                ws = workspaces[alias]
                check(row["path"] == ws["path"] and row["repoSlug"] == ws["repoSlug"], "roster alias mixed workspace identity")
                nav = {}
                for name in ("Tree", "Inspect"):
                    [desc] = [entry for entry in scoped_rows if entry["name"] == f"Workspace {alias} {name}"]
                    check(desc["uri"] == f"relai://workspace/{alias.replace(' ', '%20')}/{name.lower()}",
                          "catalog did not encode the roster-derived alias")
                    nav[name] = read(desc, 5000)
                tree, inspect = nav["Tree"], nav["Inspect"]
                check(tree["workspace"] == alias and inspect["workspace"] == alias and inspect["ok"] is True,
                      "navigation returned another workspace alias")
                check(tree["files"] == inspect["tree"]["files"] == labels[alias] and tree["fileCount"] == 3,
                      "shared basename or similar workspace name caused alias mixing")
                check(inspect["profile"]["manifests"] == [PROJECTS[alias][2]]
                      and inspect["profile"]["hints"] == [PROJECTS[alias][3]], "profile facts came from another workspace")
                if not stock:
                    check(tree["coverage"] == "explicitFileGrantMetadata" and tree["complete"] is False,
                          "scoped Tree claimed repository-wide evidence")
                view[alias] = {"files": tree["files"], "slug": row["repoSlug"],
                               "manifest": inspect["profile"]["manifests"][0],
                               "hint": inspect["profile"]["hints"][0]}
            check(index == (7 if stock else 5), "ordinary resource requests were not all exercised")
            p.stdin.close()
            check(p.wait(timeout=TIMEOUT) == 0, "local stdio did not exit normally")
            check(not pending and not p.stdout.read(1) and not p.stderr.read(1), "unexpected trailing output")
        finally:
            if p.poll() is None:
                p.kill()
                p.wait(timeout=TIMEOUT)

    after = snapshot(root)
    if stock:
        for key, value in before.items():
            if key == "config.json" or key.startswith(tuple(meta[0] for meta in PROJECTS.values())):
                check(after.get(key) == value, "tagged server modified an ordinary workspace or config")
    else:
        check(after == before, "scoped resource server modified fixture files or config")
    return view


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
            port = {}
            for index, alias in enumerate(PROJECTS):
                port.update(observe(root / f"port-{index}", service, False, helper, alias))
            if check_stock:
                node = args.node.resolve(strict=True)
                installed = tag_entry(args.tag.resolve(strict=True), args.stock.resolve(strict=True), node, helper)
                tagged = observe(root / "tagged", installed, True, helper)
                check(tagged == port, "the shared positive real tagged navigation projections did not match")
                check(digest(node) == NODE_SHA, "pinned Node changed during the comparison")
        check(digest(service) == service_sha, "service changed during the smoke")
        print(json.dumps({
            "status": "pass", "service_sha256": service_sha, "protocol": helper["PROTOCOL"],
            "tag": TAG if check_stock else None, "tagged_replies": 7 if check_stock else None,
            "scoped_replies": 10, "scoped_processes_distinct": 2,
            "ordinary_catalog_roster_tree_inspect_roundtrip": True,
            "shared_basename_retained_without_workspace_mixing": True,
            "unselected_workspace_not_advertised": True, "same_positive_projections_as_tag": check_stock,
            "manifest_hints": {alias: row["hint"] for alias, row in port.items()},
            "product_source_change": False,
        }, sort_keys=True))
    except (ValueError, OSError, subprocess.SubprocessError, KeyError, TypeError, AttributeError) as exc:
        print(f"Linux backend navigation resources smoke failed: {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
