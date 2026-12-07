#!/usr/bin/env python3
"""Enumerate fixed and templated resources without advertising an unheld capability."""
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
ALIAS = "Template Notes"
MARKER = "do-not-read-or-disclose-fixture-contents"
TEMPLATES = "resources/templates/list"
ARTIFACT = "relai://artifact/{token}"
PRIOR = "d61d5e7b2529b570bf5c02607e6a75d4fb50a1fa6e7d03841c10d645ce63bd49"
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
              "src/tools/status.js", "src/server.js", "src/safety.js", "src/localRepoBridge.ts", "package-lock.json"):
        check(git_read("show", f"{TAG}:{p}") == (stock / p).read_bytes(), f"prepared stock file changed: {p}")
    check((stock / "node_modules").is_dir(), "the prepared stock checkout lacks local dependencies")
    return node, stock / "bin/rel-ai-mcp.js"


def observe(root, service, stock, grant, prior, helper):
    check, frame, snapshot = (helper[key] for key in ("check", "frame", "snapshot"))
    root.mkdir(mode=0o700)
    for name in ("project", "home", "tmp"):
        (root / name).mkdir(mode=0o700)
    project = root / "project"
    for label in ("sample.txt", "sample.rs", "private-not-granted.md"):
        (project / label).write_text(MARKER, encoding="utf-8")
        (project / label).chmod(0o600)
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
        if grant:
            env.update(REL_AI_MCP_READ_WORKSPACE=ALIAS, REL_AI_MCP_READ_PATHS=json.dumps([grant]))
        argv = [service, "--stdio", "--config", config]
    before = snapshot(root)
    calls = [(TEMPLATES, {}), ("resources/list", {}), (TEMPLATES, {"cursor": "previous-page"}),
             ("server/discover", {}), (TEMPLATES, {})]
    if not stock:
        calls += [(TEMPLATES, {"cursor": 42}), ("prompts/list", {}),
                  ("resources/read", {"uri": "relai://artifact/not-issued"})]
    request_bytes = b"".join(frame(i, method, args) for i, (method, args) in enumerate(calls, 1))
    result = subprocess.run(argv, input=request_bytes, capture_output=True, cwd=root, env=env, timeout=15)
    check(result.returncode == 0 and not result.stderr and len(result.stdout) < LIMIT, "fixture did not exit cleanly and bounded")
    rows = [json.loads(line) for line in result.stdout.splitlines()]
    by_id = {r["id"]: r for r in rows}
    check(len(rows) == len(calls) and set(by_id) == set(range(1, len(calls)+1)), "wrong response ids")
    for raw in rows:
        text = json.dumps(raw)
        check(raw["jsonrpc"] == "2.0" and MARKER not in text and "private-not-granted.md" not in text
              and str(project) not in text, "catalog exposed fixture data or paths")
    templates = None
    for i in (1, 3, 5):
        row = by_id[i]
        if prior and grant != "sample.txt":
            check(row.get("error") == {"code": -32601, "message": "Method not found"} and "result" not in row,
                  "known prior missing template method was not reproduced")
            continue
        answer = row["result"]
        check(answer.get("resultType") == "complete" and answer.get("cacheScope") == "private"
              and "nextCursor" not in answer and (stock or answer.get("ttlMs") == 0), "invalid template resource page")
        descriptors = answer["resourceTemplates"]
        check(isinstance(descriptors,list), "template catalog is not an array")
        check(templates in (None, descriptors), "relisting changed the page")
        templates = descriptors
        if stock:
            check(len(descriptors) == 2 and descriptors[0]["uriTemplate"] == ARTIFACT
                  and descriptors[1]["name"] == "Rel.AI Chat Linking Receipt", "tagged registrations changed")
        elif grant == "sample.txt":
            check(len(descriptors) == 1 and descriptors[0]["uriTemplate"] == ARTIFACT, "eligible grant lost its prior template")
        else:
            check(descriptors == [], "noneligible process advertised a template")
    items = by_id[2]["result"]["resources"]
    check(any(row["uri"] == "relai://server/workspaces" for row in items), "fixed resource catalog lost roster")
    if not stock:
        expected = ["relai://server/workspaces"] + (["relai://workspace/Template%20Notes/tree"] if grant else [])
        check([row["uri"] for row in items] == expected, "fixed resource capability set changed")
        for i, code in [(6, -32602 if grant == "sample.txt" else -32601), (7, -32601), (8, -32602)]:
            check(by_id[i].get("error", {}).get("code") == code and "result" not in by_id[i],
                  "previous malformed, unsupported or unissued refusal changed")
    check(isinstance(by_id[4]["result"]["capabilities"]["resources"], dict), "resource discovery was lost")
    after = snapshot(root)
    if stock:
        check(all(after.get(k) == value for k, value in before.items() if k.startswith("project") or k == "config.json"),
              "reference service changed fixture or config")
    else:
        check(after == before, "candidate changed generated filesystem")
    return templates

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--service", type=Path, required=True)
    parser.add_argument("--sha256", required=True)
    parser.add_argument("--prior", action="store_true")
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
    check(not args.prior or args.sha256 == PRIOR, "wrong prior service SHA-256")
    with tempfile.TemporaryDirectory(prefix="relai-template-page-") as d:
        root = Path(d)
        check(not any((args.tag, args.stock, args.node)) or all((args.tag, args.stock, args.node)),
              "provide all three pinned tag arguments together")
        if args.tag:
            tagged = tag_entry(args.tag.resolve(), args.stock.resolve(), args.node.resolve(), helper)
            stock = observe(root / "reference", tagged, True, None, False, helper)
        for ix, grant in enumerate((None, "sample.rs", "sample.txt")):
            result = observe(root / f"service-{ix}", service, False, grant, args.prior, helper)
            if args.tag and grant == "sample.txt":
                check(len(result) == 1 and all(stock[0].get(k) == v for k, v in result[0].items()),
                      "retained selected template disagrees with tagged registration")
    check(digest(service) == args.sha256, "service changed while running")
    print(json.dumps({"status": "pass", "service_sha256": args.sha256, "prior_mode": args.prior,
        "tagged_replies": 5 if args.tag else 0, "scoped_replies": 24, "previous_missing_method_calls": 6 if args.prior else 0,
        "empty_pages_with_no_or_nonartifact_grant": 0 if args.prior else 6, "eligible_template_pages_retained": 3,
        "unsupported_or_unissued_controls": 9, "catalogs_do_not_issue_tokens": True}))

if __name__ == "__main__":
    main()
