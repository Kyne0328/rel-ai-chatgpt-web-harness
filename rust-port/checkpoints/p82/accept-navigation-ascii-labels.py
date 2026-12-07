#!/usr/bin/env python3
"""Tagged Tree/Inspect order on a complete page of already-visible ASCII documentation and scoped package labels."""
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
MANIFEST = "pyproject.toml"
# Pinned en-US walk visits siblings by component, lowercase first for equal
# primary spellings. The path grant itself is unchanged. These ordinary labels
# include project doc conventions and a scoped package that previously caused
# the *whole page* to use byte order.
ORDINARY = [
    "@demo/ui/API.md", "@demo/UI/reference.md", "Docs/0.md",
    "guides/a b.md", "guides/a_b.md", "guides/a-b.md", "guides/a,b.md",
    "guides/a;b.md", "guides/a!b.md", "guides/a.b.md", "guides/a'b.md",
    "guides/a(b.md", "guides/a)b.md", "guides/a{b.md", "guides/a}b.md",
    "guides/a@b.md", "guides/a&b.md", "guides/a#b.md", "guides/a%b.md",
    "guides/a`b.md", "guides/a^b.md", "guides/a+b.md", "guides/a=b.md",
    "guides/a~b.md", "guides/a$b.md", "guides/a0b.md", "guides/aab.md",
    "guides/aAb.md", "guides/AbB.md", "guides/C# overview.md",
]
PROTECTED = "docs/.env.synthetic"
UNGRANTED = "docs/000-ungranted.md"
LABELS = ORDINARY + [MANIFEST]
PRIOR = sorted(LABELS)
MARKERS = ("synthetic-opaque-manifest", "synthetic-opaque-notes")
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
    (project / MANIFEST).write_text(f'[project]\nname = "{MARKERS[0]}"\nversion = "0.1.0"\n', encoding="utf-8")
    for name in ORDINARY + ([] if stock else [PROTECTED, UNGRANTED]):
        file = project / name
        file.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
        file.write_text(f"# {MARKERS[1]}\n", encoding="utf-8")
    for name in LABELS + ([] if stock else [PROTECTED, UNGRANTED]):
        (project / name).chmod(0o600)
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
            views = {}
            for name in ("Inspect", "Tree"):
                uri = f"relai://workspace/{ALIAS}/{name.lower()}"
                rows = [r for r in ours if r.get("name") == f"Workspace {ALIAS} {name}"]
                check(len(rows) == 1 and rows[0].get("uri") == uri and rows[0].get("mimeType") == MIME,
                      "the catalog did not unambiguously describe the expected resource")
                row = rows[0]
                shared[name] = {k: row[k] for k in ("uri", "name", "mimeType")}
                # Use the actual positive catalog URI from this process, not a guessed route.
                values = request("resources/read", {"uri": row["uri"]}, 5000).get("contents", [])
                check(len(values) == 1 and values[0].get("uri") == row["uri"] and values[0].get("mimeType") == MIME
                      and isinstance(values[0].get("text"), str), f"{name} changed content URI or media type")
                if not stock:
                    check(str(project) not in values[0]["text"], "scoped metadata exposed the fixture root")
                views[name] = json.loads(values[0]["text"])
            check(sorted(r["uri"].rsplit("/", 1)[1] for r in ours) == ["inspect", "profile", "tree"],
                  "workspace navigation resource catalog changed")

            inspect, tree = views["Inspect"], views["Tree"]
            check(inspect.get("ok") is True and inspect.get("workspace") == tree.get("workspace") == ALIAS,
                  "workspace navigation returned different fixture identity")
            keys = ("files", "fileCount", "skipped", "truncated")
            expected = {"files": PRIOR if prior and not stock else LABELS, "fileCount": len(LABELS), "skipped": [], "truncated": False}
            for obj in (tree, inspect.get("tree", {})):
                check({key: obj.get(key) for key in keys} == expected, "Inspect and Tree did not agree on exact fixture labels")
                if not stock:
                    check(obj.get("coverage") == "explicitFileGrantMetadata" and obj.get("complete") is False,
                          "scoped view misrepresented workspace coverage")
            profile = inspect.get("profile", {})
            expected_profile = {"manifests": [MANIFEST], "hints": ["Python project"]}
            check({key: profile.get(key) for key in expected_profile} == expected_profile,
                  "nested Inspect profile no longer identifies the ordinary fixture manifest")
            if not stock:
                check(inspect.get("coverage") == "explicitFileGrantMetadata" and inspect.get("complete") is False
                      and profile.get("coverage") == "explicitFixedManifestGrant"
                      and profile.get("completeWorkspaceProfile") is False,
                      "scoped Inspect misrepresented profile coverage")
            check(index == 4, "resource workflow did not complete all four requests")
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
    return {"descriptors": shared, "tree": expected, "profile": expected_profile}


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
    parser.add_argument("--prior", action="store_true", help="assert the known linked P81 mismatch")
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
                if args.prior:
                    check(tagged != port and tagged["tree"]["files"] == LABELS and port["tree"]["files"] == PRIOR,
                          "P81 did not reproduce the known contrast")
                    check(tagged["descriptors"] == port["descriptors"] and tagged["profile"] == port["profile"],
                          "descriptor/profile drift unrelated to label order")
                else:
                    check(tagged == port, "the shared resource descriptor or fixture projection did not match the tag")
                check(digest(node) == NODE_SHA, "pinned Node changed during the smoke")
        check(digest(service) == service_sha, "service changed during the smoke")
        print(json.dumps({
            "status": "pass", "service_sha256": service_sha, "protocol": helper["PROTOCOL"],
            "tag": TAG if check_stock else None, "shared_tag_projection_matched": check_stock and not args.prior, "priorMismatchReproduced": args.prior and check_stock,
            "eligible_granted_files": len(LABELS), "stockOrder": LABELS, "observedPortOrder": port["tree"]["files"], "protected_and_ungranted_names_excluded": True,
            "catalog_derived_resource_reads": 2,
            "completed_replies_per_process": 4, "nested_tree_matches_listed_tree": True,
            "metadata_only": True, "limited_port_scope_verified": True, "port_fixture_unchanged": True,
            "clean_eof_port": True, "clean_eof_stock": check_stock,
        }, sort_keys=True))
    except (ValueError, OSError, subprocess.SubprocessError, KeyError, TypeError, AttributeError) as exc:
        print(f"Linux backend navigation resources smoke failed: {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
