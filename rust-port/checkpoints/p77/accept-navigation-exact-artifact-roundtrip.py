#!/usr/bin/env python3
"""Live exact workspace navigation yields a scoped inline Read and a matching private artifact."""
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
ALIAS = "Release Reports"
MIME = "application/json"
PACKAGE = "package.json"
NOTES = "docs/guide.txt"
REPORT = "reports/release.json"
PROTECTED = "docs/.env.synthetic"
UNGRANTED = "reports/ungranted.json"
LABELS = [NOTES, PACKAGE, REPORT]
SELECTED = '  "notes": "Résumé café — release review",'
SOURCE = {
    NOTES: b"synthetic-guide-marker\n",
    PACKAGE: b'{"name":"synthetic-package-marker","version":"1.0.0"}\n',
    REPORT: ("{\r\n" + SELECTED + '\r\n  "version": 2\r\n}\r\n').encode("utf-8"),
    PROTECTED: b"synthetic-protected-marker\n",
    UNGRANTED: b'{"note":"synthetic-ungranted-marker"}\n',
}
MARKERS = ("synthetic-guide-marker", "synthetic-package-marker",
           "synthetic-protected-marker", "synthetic-ungranted-marker")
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
        file.write_bytes(SOURCE[name])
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

        def request(method, params, stock_ttl=None):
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
            if stock_ttl is not None:
                check(result.get("resultType") == "complete" and result.get("cacheScope") == "private"
                      and result.get("ttlMs") == (stock_ttl if stock else 0),
                      f"{method} returned different private result metadata")
            else:
                check(result.get("isError") is False and result.get("structuredContent", {}).get("ok") is True,
                      "ordinary Read did not succeed")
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
            nav = {}
            for name in ("Inspect", "Tree"):
                uri = f"relai://workspace/Release%20Reports/{name.lower()}"
                rows = [row for row in ours if row.get("name") == f"Workspace {ALIAS} {name}"]
                check(len(rows) == 1 and rows[0].get("uri") == uri and rows[0].get("mimeType") == MIME,
                      "normal encoded catalog URI or descriptor changed")
                shared[name] = {key: rows[0][key] for key in ("uri", "name", "mimeType")}
                [value] = request("resources/read", {"uri": rows[0]["uri"]}, 5000)["contents"]
                check(value.get("uri") == uri and value.get("mimeType") == MIME,
                      "ordinary metadata reply did not echo actual URI/MIME")
                check("release review" not in value.get("text", "") and UNGRANTED not in value.get("text", ""),
                      "navigation included source body or hidden label")
                nav[name] = json.loads(value["text"])
            check(len(ours) == 3, "workspace navigation catalog changed")
            tree = nav["Tree"]
            inspect = nav["Inspect"]
            check(tree.get("workspace") == inspect.get("workspace") == ALIAS and inspect.get("ok") is True,
                  "resource workspace identity changed")
            check(tree.get("files") == inspect["tree"].get("files") == LABELS and tree.get("fileCount") == 3,
                  "direct and nested resource projections disagree on exact labels")
            check(inspect["profile"]["manifests"] == [PACKAGE], "nested profile lost the exact package label")
            if not stock:
                check(tree.get("coverage") == "explicitFileGrantMetadata" and tree.get("complete") is False,
                      "resource recharacterized explicit-grant metadata as a whole workspace")
                check(str(project) not in json.dumps(nav), "scoped resource disclosed a root location")

            selected = next(label for label in tree["files"] if label == REPORT)
            exact = request("tools/call", {"name": "relai_read", "arguments": {
                "workspace": tree["workspace"], "paths": [selected], "startLine": 2, "endLine": 2,
                "maxBytes": 1000, "guidanceMode": "none",
            }})
            [row] = exact["structuredContent"]["items"]
            data = SOURCE[selected]
            digest = hashlib.sha256(data).hexdigest()
            check(row.get("path") == selected and row.get("sha256") == digest and row.get("bytes") == len(data),
                  "resource-selected inline file identity did not match")
            check(row.get("content") == SELECTED + "\r\n" and row.get("returnedBytes") == len(row["content"].encode()),
                  "inline range is not the exact selected line")
            check(row.get("lineRange") == {"startLine": 2, "endLine": 2, "totalLines": 5},
                  "ordinary inline line boundaries changed")
            check(row.get("truncated") is False, "small exact inline line was clipped")

            # A separate explicit Read requests the same granted full artifact.
            issued = request("tools/call", {"name": "relai_read", "arguments": {
                "workspace": tree["workspace"], "paths": [row["path"]], "asResource": True, "guidanceMode": "none",
            }})
            artifacts = issued["structuredContent"]
            [receipt] = artifacts["items"]
            link = artifacts["resourceLink"]
            uri = link.get("uri")
            check(isinstance(uri, str) and uri.startswith("relai://artifact/") and receipt.get("resourceUri") == uri,
                  "ordinary file-artifact receipt omitted its private URI")
            check(receipt.get("path") == selected and receipt.get("sha256") == digest
                  and receipt.get("bytes") == link.get("size") == len(data)
                  and receipt.get("mimeType") == link.get("mimeType") == MIME,
                  "inline file and local artifact metadata disagree")
            [file] = request("resources/read", {"uri": uri}, 0)["contents"]
            check(file.get("uri") == uri and file.get("mimeType") == MIME, "response did not preserve the issued artifact identity")
            full = base64.b64decode(file["blob"], validate=True)
            check(full == data and hashlib.sha256(full).hexdigest() == row["sha256"],
                  "resource-selected artifact did not return canonical source bytes")
            check(full.splitlines(keepends=True)[1] == row["content"].encode(),
                  "inline selected line could not be derived from actual artifact bytes")
            check(index == 7, "resource workflow did not complete all seven ordinary requests")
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
    return {"descriptors": shared, "labels": LABELS, "selected": selected, "inlineBytes": row["returnedBytes"],
            "artifactBytes": len(full), "sha256": digest, "mimeType": MIME}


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
              "src/tools/status.js", "src/server.js", "src/safety.js", "src/artifactResources.js",
              "src/localRepoBridge.ts", "package-lock.json"):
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
            "positive_replies_per_process": 7, "catalog_derived_navigation_reads": 2,
            "navigation_remained_metadata_only": True, "issued_uri_used_once_within_same_process": True,
            "computed_inline_line_is_exact_slice_of_redeemed_artifact": True,
            "protected_and_ungranted_names_excluded": True, "exact_artifact_sha256": port["sha256"],
            "selected_artifact_mime_type": port["mimeType"], "inline_bytes": port["inlineBytes"],
            "artifact_bytes": port["artifactBytes"], "product_source_change": False,
        }, sort_keys=True))
    except (ValueError, OSError, subprocess.SubprocessError, KeyError, TypeError, AttributeError) as exc:
        print(f"Linux backend navigation resources smoke failed: {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
