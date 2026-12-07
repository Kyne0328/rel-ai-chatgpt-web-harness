#!/usr/bin/env python3
"""Live Linux navigation resources update package-manager hints as already-granted manifests disappear."""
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
PACKAGE = "package.json"
NPM = "package-lock.json"
PNPM = "pnpm-lock.yaml"
NOTES = "docs/guide.txt"
PROTECTED = "docs/.env.synthetic"
UNGRANTED = "docs/000-ungranted.txt"
LABELS = [NOTES, NPM, PACKAGE, PNPM]
SOURCE = {
    NOTES: "synthetic-guide-marker",
    PACKAGE: '{"name":"synthetic-package-marker","version":"1.0.0"}',
    NPM: '{"lockfileVersion":3,"name":"synthetic-npm-marker"}',
    PNPM: "# synthetic-pnpm-marker",
    PROTECTED: "synthetic-protected-marker",
    UNGRANTED: "synthetic-ungranted-marker",
}
MARKERS = ("synthetic-guide-marker", "synthetic-package-marker", "synthetic-npm-marker",
           "synthetic-pnpm-marker", "synthetic-protected-marker", "synthetic-ungranted-marker")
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
    folders = {"HOME": "home", "TMPDIR": "tmp", "XDG_CONFIG_HOME": "config-dir",
               "XDG_DATA_HOME": "data-dir", "XDG_CACHE_HOME": "cache-dir",
               "XDG_STATE_HOME": "state-dir", "XDG_RUNTIME_DIR": "runtime"}
    env = {"PATH": "", "LC_ALL": "C.UTF-8", "REL_AI_MCP_DISABLE_UPDATE_CHECK": "1",
           "REL_AI_MCP_ISOLATED": "1", "REL_AI_REDUCED_BACKGROUND_WORK": "1",
           "REL_AI_MCP_READ_WORKSPACE": ALIAS, "REL_AI_MCP_READ_PATHS": json.dumps(LABELS + ([] if stock else [PROTECTED]))}
    for key, dirname in folders.items():
        p = root / dirname
        p.mkdir(mode=0o700)
        env[key] = str(p)
    project = root / "project"
    (project / "docs").mkdir(parents=True, mode=0o700)
    for name in LABELS + ([] if stock else [PROTECTED, UNGRANTED]):
        file = project / name
        file.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
        file.write_text(SOURCE[name] + "\n", encoding="utf-8")
        file.chmod(0o600)
    config = root / "config.json"
    config.write_text(json.dumps({
        "version": 7, "stateDir": str(root / "private-service-state"),
        "telemetry": {"usageReportingEnabled": False, "diagnosticsEnabled": False, "endpoint": ""},
        "workspaces": {ALIAS: {"path": str(project), "repoSlug": "fixtures/navigation-resources"}},
    }) + "\n", encoding="utf-8")
    config.chmod(0o600)
    if stock:
        node, entry = service
        guard = root / "local-fixture-only.mjs"
        guard.write_text(NODE_GUARD, encoding="utf-8")
        env.update(REL_AI_MCP_CONFIG=str(config), NODE_NO_WARNINGS="1")
        argv = [node, "--import", guard, entry]
    else:
        argv = [service, "--stdio", "--config", config]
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
                data = os.read(p.stdout.fileno(), 8192)
                seen += len(data)
                check(data and seen <= LIMIT, f"{method} closed early or exceeded the output limit")
                pending.extend(data)
            offset = pending.index(b"\n")
            response = json.loads(pending[:offset])
            del pending[:offset + 1]
            check(response.get("jsonrpc") == "2.0" and type(response.get("id")) is int
                  and response["id"] == index and "error" not in response
                  and isinstance(response.get("result"), dict), f"{method} did not return a matching success")
            result = response["result"]
            check(result.get("resultType") == "complete" and result.get("cacheScope") == "private"
                  and result.get("ttlMs") == (stock_ttl if stock else 0),
                  f"{method} returned different private result metadata")
            check(all(marker not in json.dumps(result) for marker in MARKERS), f"{method} included fixture file content")
            return result

        try:
            discover = request("server/discover", {}, 30000)
            check(helper["PROTOCOL"] in discover.get("supportedVersions", [])
                  and isinstance(discover.get("capabilities", {}).get("resources"), dict),
                  "ordinary discovery did not advertise resource support")
            entries = request("resources/list", {}, 15000).get("resources", [])
            ours = [r for r in entries if r.get("uri", "").startswith("relai://workspace/")]
            shared = {}
            for name in ("Inspect", "Profile", "Tree"):
                uri = f"relai://workspace/Release%20Notes/{name.lower()}"
                rows = [row for row in ours if row.get("name") == f"Workspace {ALIAS} {name}"]
                check(len(rows) == 1 and rows[0].get("uri") == uri and rows[0].get("mimeType") == MIME,
                      "normal encoded catalog URI or descriptor changed")
                shared[name] = {key: rows[0][key] for key in ("uri", "name", "mimeType")}
            check(len(ours) == 3, "workspace navigation catalog changed")

            def read(name):
                uri = shared[name]["uri"]
                values = request("resources/read", {"uri": uri}, 5000).get("contents", [])
                check(len(values) == 1 and values[0].get("uri") == uri and values[0].get("mimeType") == MIME,
                      "read did not retain the actual catalog URI or MIME type")
                text = values[0].get("text", "")
                check(isinstance(text, str) and PROTECTED not in text and UNGRANTED not in text,
                      "non-grant name was disclosed")
                if not stock:
                    check(str(project) not in text, "scoped metadata exposed the fixture root")
                return json.loads(text)

            def phase(files, manifests, manager=None):
                tree = read("Tree")
                inspect = read("Inspect")
                expected = {"files": files, "fileCount": len(files), "skipped": [], "truncated": False}
                normalized = {"manifests": manifests, "hints":
                              ["Node/JavaScript/TypeScript project", f"Likely package manager: {manager}"] if manager else []}
                check(inspect.get("ok") is True and inspect.get("workspace") == tree.get("workspace") == ALIAS,
                      "ordinary navigation resource workspace identity changed")
                for view in (tree, inspect.get("tree", {})):
                    check({key: view.get(key) for key in expected} == expected, "Tree returned stale or different exact labels")
                    if not stock:
                        check(view.get("coverage") == "explicitFileGrantMetadata" and view.get("complete") is False
                              and view.get("unavailableFiles") == len(LABELS) - len(files),
                              "absence was misrepresented as a complete scoped view")
                profile = inspect.get("profile", {})
                check({key: profile.get(key) for key in normalized} == normalized,
                      "nested profile package-manager fallback or surviving grants changed")
                if manager:
                    direct = read("Profile")
                    check(direct.get("workspace") == ALIAS and
                          {key: direct.get(key) for key in normalized} == normalized,
                          "positive direct Profile disagreed with nested Inspect")
                if not stock:
                    check(profile.get("coverage") == "explicitFixedManifestGrant"
                          and profile.get("completeWorkspaceProfile") is False,
                          "profile misrepresented scope")
                    if not manager:
                        check(profile.get("availability") == "unavailable",
                              "unobserved manifests were incorrectly reported as known absent")
                return {"tree": expected, "profile": normalized}

            held = root / "held-manifests"
            held.mkdir(mode=0o700)
            initial = phase(LABELS, [PACKAGE, PNPM, NPM], "pnpm")
            os.replace(project / PNPM, held / PNPM)
            fallback = phase([NOTES, NPM, PACKAGE], [PACKAGE, NPM], "npm")
            for name in (NPM, PACKAGE):
                os.replace(project / name, held / name)
            only_tree = phase([NOTES], [])
            for name in (PNPM, NPM, PACKAGE):
                os.replace(held / name, project / name)
            held.rmdir()
            recovered = phase(LABELS, [PACKAGE, PNPM, NPM], "pnpm")
            check(recovered == initial, "same process did not recover restored exact manifest observations")
            check(index == 13, "resource workflow did not complete all thirteen ordinary requests")
            p.stdin.close()
            check(p.wait(timeout=TIMEOUT) == 0, "stdio did not exit normally at EOF")
            check(not pending and not p.stdout.read(1) and not p.stderr.read(1), "extra service output after replies")
        finally:
            if p.poll() is None:
                p.kill()
                p.wait(timeout=TIMEOUT)
    after = snapshot(root)
    if stock:
        check({k: v for k, v in before.items() if k == "config.json" or k.startswith("project")} ==
              {k: v for k, v in after.items() if k == "config.json" or k.startswith("project")},
              "stock mutated its disposable config or workspace")
    else:
        check(after == before, "scoped local service mutated its disposable profile")
    return {"descriptors": shared, "initial": initial, "fallback": fallback, "onlyTree": only_tree, "recovered": recovered}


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
                check(tagged == port, "shared real tagged descriptors or manifest transition projections did not match")
                check(digest(node) == NODE_SHA, "pinned Node changed during the comparison")
        check(digest(service) == service_sha, "service changed during the smoke")
        print(json.dumps({
            "status": "pass", "service_sha256": service_sha, "protocol": helper["PROTOCOL"],
            "tag": TAG if check_stock else None, "shared_tag_projection_matched": check_stock,
            "positive_replies_per_process": 13, "catalog_derived_reads": 11,
            "same_process_profile_transitions": ["pnpm", "npm", "unavailable-scoped/empty-tagged", "pnpm"],
            "tree_stayed_available": True, "encoded_catalog_alias_preserved": True,
            "protected_and_ungranted_names_excluded": True, "profile_manifest_scope_qualified": True,
            "exact_fixture_paths_restored": True, "product_source_change": False,
        }, sort_keys=True))
    except (ValueError, OSError, subprocess.SubprocessError, KeyError, TypeError, AttributeError) as exc:
        print(f"Linux backend navigation resources smoke failed: {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
