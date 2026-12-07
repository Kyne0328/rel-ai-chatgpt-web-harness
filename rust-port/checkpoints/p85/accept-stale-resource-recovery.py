#!/usr/bin/env python3
"""Verify a fresh exact-file resource link is recommended after ordinary granted content changes."""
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
import struct
import subprocess
import sys
import tempfile
import time
import zlib

TAG = "d3fe775b8f61d858c6e205fba970bc4a21f43376"
HELPER_SHA = "7cda1d674805d687f61ad02ebb6b56e73d43504a853a879e5657aa57e130389f"
NODE_SHA = "8a22a371fd85aecf5411636574309f6380fbc42694aaf0651a089a8ef9c44e52"
ALIAS = "Recovery Notes"
LABEL = "notes/approved-review.md"
HIDDEN = "notes/untouched.md"
IMAGE = "notes/pixel.png"
FIRST = b"# original synthetic note\r\n"
SECOND = b"# updated! synthetic note\r\n"
HIDDEN_DATA = b"# unrelated synthetic note\r\n"
PRIOR = "cbb2ec0fd0bdb0247e5f256c964b27da1b3ca6998ddba4e5180aeeee3cb77848"
GENERIC = "File resource unavailable."
RECOVERY = "File resource changed. Request a fresh relai_read asResource link."
STOCK_RECOVERY = f"Rel.AI artifact changed after the resource link was created: {LABEL}. Request a fresh relai_read asResource link."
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


def fixture_png(red):
    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

    header = struct.pack(">IIBBBBB", 1, 1, 8, 2, 0, 0, 0)
    pixels = zlib.compress(bytes([0, red, 90, 150]))
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header) + chunk(b"IDAT", pixels) + chunk(b"IEND", b"")


def observe(root, service, stock, prior, helper):
    check, frame, snapshot = (helper[key] for key in ("check", "frame", "snapshot"))
    root.mkdir(mode=0o700)
    for name in ("project/notes", "home", "tmp"):
        (root / name).mkdir(parents=True, mode=0o700)
    project = root / "project"
    file = project / LABEL
    file.write_bytes(FIRST)
    file.chmod(0o600)
    hidden = project / HIDDEN
    hidden.write_bytes(HIDDEN_DATA)
    hidden.chmod(0o600)
    if not stock:
        image = project / IMAGE
        image.write_bytes(fixture_png(100))
        image.chmod(0o600)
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
        env.update(REL_AI_MCP_READ_WORKSPACE=ALIAS, REL_AI_MCP_READ_PATHS=json.dumps([LABEL, IMAGE]))
        argv = [service, "--stdio", "--config", config]
    before = snapshot(root)
    stat = config.stat()
    first_sha, second_sha = (hashlib.sha256(data).hexdigest() for data in (FIRST, SECOND))
    check(len(FIRST) == len(SECOND) and first_sha != second_sha, "fixture is not an equal-size edit")
    with subprocess.Popen(argv, cwd=root, env=env, stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE, stderr=subprocess.PIPE) as process:
        calls, seen, pending = 0, 0, bytearray()
        try:
            def request(method, params):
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
                text = json.dumps(reply)
                check(HIDDEN not in text and str(project) not in text and "synthetic note" not in text,
                      "resource reply disclosed fixture location or contents in the text envelope")
                return reply

            def issue(size, digest, label=LABEL):
                reply = request("tools/call", {"name": "relai_read", "arguments": {
                    "workspace": ALIAS, "paths": [label], "guidanceMode": "none", "asResource": True}})
                value = reply["result"]
                out = value["structuredContent"]
                [item] = out["items"]
                uri = out["resourceLink"]["uri"]
                check(value["isError"] is False and out["ok"] is True and item["path"] == label
                      and item["sha256"] == digest and item["type"] == "artifact" and item["bytes"] == size
                      and item["resourceUri"] == uri and uri.startswith("relai://artifact/"),
                      "ordinary Read did not issue the file's current receipt")
                return uri

            def redeem(uri, expected, mime="text/markdown"):
                reply = request("resources/read", {"uri": uri})
                [row] = reply["result"]["contents"]
                check(row["uri"] == uri and row["mimeType"] == mime
                      and base64.b64decode(row["blob"], validate=True) == expected
                      and reply["result"].get("ttlMs") == 0
                      and reply["result"].get("cacheScope") == "private", "inaccurate exact-file receipt redemption")

            def error(uri, expected):
                reply = request("resources/read", {"uri": uri})
                actual = reply["error"]
                check("result" not in reply and expected == actual["message"],
                      f"unexpected artifact recovery status: {actual.get('code')}, {actual.get('message')!r}")
                if not stock:
                    check(actual == {"code": -32602, "message": expected} and LABEL not in json.dumps(actual),
                          "a local refusal changed code or included private path, digest or URI")
                return actual["code"]

            old = issue(len(FIRST), first_sha)
            redeem(old, FIRST)
            file.write_bytes(SECOND)  # Simulate an external editor inside this disposable test only.
            stale_message = STOCK_RECOVERY if stock else GENERIC if prior else RECOVERY
            stale_code = error(old, stale_message)
            if stock:
                check(stale_code == -32603, "tagged status changed")
            else:
                error(old + "?", GENERIC)
                unused = "relai://artifact/" + "A" * 43
                check(unused != old, "fixed unissued control collided with the generated receipt")
                error(unused, GENERIC)
                file.unlink()
                error(old, GENERIC)
                file.write_bytes(b"unsafe\0byte")
                file.chmod(0o600)
                error(old, GENERIC)
                file.write_bytes(SECOND)
            fresh = issue(len(SECOND), second_sha)
            check(fresh != old, "explicit refresh reused a previously issued content receipt")
            redeem(fresh, SECOND)
            error(old, stale_message)
            if not stock:
                original_png = fixture_png(100)
                stale_image = issue(len(original_png), hashlib.sha256(original_png).hexdigest(), IMAGE)
                redeem(stale_image, original_png, "image/png")
                image.write_bytes(fixture_png(101))
                error(stale_image, GENERIC)
                check(image.read_bytes() == fixture_png(101), "service modified the synthetic PNG")
            check(calls == (6 if stock else 13), "expected all ordinary recovery path requests")
            process.stdin.close()
            check(process.wait(timeout=TIMEOUT) == 0 and not pending
                  and not process.stdout.read(1) and not process.stderr.read(1), "service did not close cleanly")
        finally:
            if process.poll() is None:
                process.kill()
                process.wait(timeout=TIMEOUT)
    after = snapshot(root)
    del before[f"project/{LABEL}"], after[f"project/{LABEL}"]
    if not stock:
        del before[f"project/{IMAGE}"], after[f"project/{IMAGE}"]
    check(file.read_bytes() == SECOND and config.stat().st_ino == stat.st_ino
          and all(after.get(k) == value for k, value in before.items()
                  if not stock or k.startswith("project") or k == "config.json"),
          "service modified fixture config or an unrelated path")
    check(stock or before == after, "Rust backend created unrelated local state")
    return {"staleCode": stale_code, "staleMessage": stale_message, "freshSha256": second_sha}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("service", type=Path)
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
    check(sys.platform.startswith("linux") and digest(service) == args.sha256
          and (not args.prior or args.sha256 == PRIOR), "wrong service platform or pinned SHA-256")
    with tempfile.TemporaryDirectory(prefix="relai-resource-recovery-") as d:
        root = Path(d)
        check(not any((args.tag, args.stock, args.node)) or all((args.tag, args.stock, args.node)),
              "provide all three pinned tag arguments together")
        scoped = observe(root / "scoped", service, False, args.prior, helper)
        if args.tag:
            tagged = tag_entry(args.tag.resolve(), args.stock.resolve(), args.node.resolve(), helper)
            reference = observe(root / "reference", tagged, True, False, helper)
            check(scoped["freshSha256"] == reference["freshSha256"], "different new document bytes")
            check(digest(args.node.resolve()) == NODE_SHA, "reference executable changed during comparison")
    check(digest(service) == args.sha256, "service changed while running")
    print(json.dumps({"status": "pass", "service_sha256": args.sha256,
        "tagged_replies": 6 if args.tag else 0, "scoped_replies": 13, "prior_generic_reproduced": args.prior,
        "released_tag_recovery_code": reference["staleCode"] if args.tag else None,
        "released_tag_recommends_refresh": bool(args.tag), "local_exact_stale_reply": scoped["staleMessage"],
        "non_live_invalid_or_png_replies_kept_generic": 5, "explicit_fresh_receipt_required": True},
        sort_keys=True))
if __name__ == "__main__":
    main()
