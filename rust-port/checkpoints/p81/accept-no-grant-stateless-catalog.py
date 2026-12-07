#!/usr/bin/env python3
"""No-grant modern stdio discovery truthfully identifies the same stateless read-only request model as tagged."""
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
ALIAS = "discovery-fixture"
MIME = "application/json"
URI = "relai://server/workspaces"
INFO = "io.modelcontextprotocol/clientInfo"
MARKER = "source-never-granted-to-this-client"
REVISION = "2026-07-28"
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


def observe(root, service, stock, helper, prior=False):
    check, frame, snapshot = (helper[key] for key in ("check", "frame", "snapshot"))
    root.mkdir(mode=0o700)
    for name in ("home", "tmp", "project"):
        (root / name).mkdir(mode=0o700)
    project = root / "project"
    (project / "private-fixture.txt").write_text(MARKER + "\n", encoding="utf-8")
    (project / "private-fixture.txt").chmod(0o600)
    config = root / "config.json"
    config.write_text(json.dumps({
        "version": 7, "stateDir": str(root / "state"),
        "workspaces": {ALIAS: {"path": str(project), "repoSlug": "fixtures/no-grant-discovery"}},
        "telemetry": {"usageReportingEnabled": False, "diagnosticsEnabled": False, "endpoint": ""},
    }), encoding="utf-8")
    config.chmod(0o600)
    env = {"HOME": str(root / "home"), "TMPDIR": str(root / "tmp"),
           "XDG_CONFIG_HOME": str(root / "home"), "XDG_STATE_HOME": str(root / "home"),
           "PATH": "", "LC_ALL": "C.UTF-8", "REL_AI_MCP_DISABLE_UPDATE_CHECK": "1",
           "REL_AI_MCP_ISOLATED": "1", "REL_AI_REDUCED_BACKGROUND_WORK": "1"}
    check(not any(key.startswith("REL_AI_MCP_READ_") for key in env), "fixture is not metadata-only")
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
            call = json.loads(frame(index, method, params))
            call["params"]["_meta"][INFO] = {"name": f"isolated-fixture-client-{index}", "version": "1.0"}
            p.stdin.write((json.dumps(call) + "\n").encode())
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
                  "fully stamped ordinary metadata request did not succeed")
            result = response["result"]
            check(result.get("resultType") == "complete" and result.get("cacheScope") == "private"
                  and result.get("ttlMs") == (stock_ttl if stock else 0), "private result metadata changed")
            check(MARKER not in json.dumps(result) and "private-fixture.txt" not in json.dumps(result),
                  "metadata-only process exposed ungranted source or its label")
            return result

        def catalog():
            rows = request("resources/list", {}, 15000)["resources"]
            [entry] = [item for item in rows if item["uri"] == URI]
            check(entry["name"] == "Rel.AI MCP Workspaces" and entry["mimeType"] == MIME,
                  "existing Workspaces descriptor changed")
            if not stock:
                check(len(rows) == 1, "no-grant process advertises a new resource")
            return {key: entry[key] for key in ("uri", "name", "description", "mimeType")}

        def roster(entry):
            [content] = request("resources/read", {"uri": entry["uri"]}, 15000)["contents"]
            check(content["uri"] == entry["uri"] and content["mimeType"] == MIME, "actual catalog resource identity changed")
            body = json.loads(content["text"])
            check(body["ok"] is True and body["count"] == 1 and len(body["workspaces"]) == 1,
                  "same read-only workspace roster is not available")
            [row] = body["workspaces"]
            check(row["alias"] == ALIAS and row["path"] == str(project) and row["repoSlug"] == "fixtures/no-grant-discovery",
                  "roster lost or confused the fixture workspace")
            return {"alias": row["alias"], "repoSlug": row["repoSlug"]}

        try:
            first = catalog()
            discover = request("server/discover", {}, 30000)
            caps = discover["capabilities"]
            relai = caps["experimental"]["relai"]
            check(discover["supportedVersions"] == [REVISION] and relai["targetProtocolVersion"] == REVISION
                  and relai["supportedProtocolVersions"] == [REVISION] and relai["compatibilityMode"] == "modern",
                  "ordinary discovery protocol facts changed")
            if not stock:
                check(set(caps) == {"resources", "experimental"} and caps["resources"] == {"listChanged": False},
                      "no-grant local discovery improperly advertises another capability")
            if prior and not stock:
                check("statelessRequestModel" not in relai, "no-grant prior did not reproduce missing discovery hint")
            else:
                check(relai.get("statelessRequestModel") is True, "ordinary no-grant discovery omits tagged request model")
            one = roster(first)
            second = catalog()
            check(second == first and roster(second) == one,
                  "independently stamped clients did not observe the same no-grant metadata")
            if not stock:
                check(request("tools/list", {}, 30000)["tools"] == [],
                      "no-grant local transport acquired a tool")
            check(index == (5 if stock else 6), "ordinary metadata workflow reply count changed")
            p.stdin.close()
            check(p.wait(timeout=TIMEOUT) == 0, "ordinary local stdio did not exit normally")
            check(not pending and not p.stdout.read(1) and not p.stderr.read(1), "unexpected trailing output")
        finally:
            if p.poll() is None:
                p.kill()
                p.wait(timeout=TIMEOUT)

    after = snapshot(root)
    if stock:
        for key, value in before.items():
            if key == "config.json" or key.startswith("project"):
                check(value == after.get(key), "tagged service modified generated config or workspace")
    else:
        check(after == before, "no-grant local server modified generated config or workspace")
    return {"descriptor": first, "roster": one, "statelessRequestModel": relai.get("statelessRequestModel")}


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
    parser.add_argument("--prior", action="store_true", help="assert P80 omits only the corroborated static discovery hint")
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
            port = observe(root / "port", service, False, helper, args.prior)
            if check_stock:
                node = args.node.resolve(strict=True)
                installed = tag_entry(args.tag.resolve(strict=True), args.stock.resolve(strict=True), node, helper)
                tagged = observe(root / "tagged", installed, True, helper)
                check(tagged["descriptor"] == port["descriptor"] and tagged["roster"] == port["roster"],
                      "the common ordinary resource projection changed")
                check(tagged["statelessRequestModel"] is True and port["statelessRequestModel"] is
                      (None if args.prior else True), "the known released/prior discovery contrast did not hold")
                check(digest(node) == NODE_SHA, "pinned Node changed during comparison")
        check(digest(service) == service_sha, "service changed during the smoke")
        print(json.dumps({
            "status": "pass", "service_sha256": service_sha, "protocol": helper["PROTOCOL"],
            "tag": TAG if check_stock else None, "tagged_replies": 5 if check_stock else None, "scoped_replies": 6,
            "existing_list_works_before_discover": True, "every_request_carries_distinct_valid_client_information": True,
            "common_catalog_and_roster_projection_unchanged": True, "no_grant_catalog_remains_one_resource_zero_tools": True,
            "tagged_stateless_model": True if check_stock else None, "candidate_stateless_model": port["statelessRequestModel"],
            "prior_missing_static_hint_reproduced": args.prior, "scope_and_admission_unchanged": True,
        }, sort_keys=True))
    except (ValueError, OSError, subprocess.SubprocessError, KeyError, TypeError, AttributeError) as exc:
        print(f"Linux backend navigation resources smoke failed: {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
