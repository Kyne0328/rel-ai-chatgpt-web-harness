#!/usr/bin/env python3
"""Asset-free Linux smoke for a built relai-service. Uses only Python's stdlib."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import selectors
import subprocess
import sys
import tempfile
import time

PROTOCOL = "2026-07-28"
URI = "relai://server/workspaces"
ALIAS = "smoke-fixture"
SLUG = "fixtures/local-backend"
SERVER = "io.modelcontextprotocol/serverInfo"
CLIENT = {
    "io.modelcontextprotocol/protocolVersion": PROTOCOL,
    "io.modelcontextprotocol/clientInfo": {"name": "relai-backend-smoke", "version": "1.0.0"},
    "io.modelcontextprotocol/clientCapabilities": {},
}
TIMEOUT_S = 10
OUTPUT_LIMIT = 64 * 1024


def check(ok, message):
    if not ok:
        raise ValueError(message)


def digest(path):
    with path.open("rb") as data:
        sha = hashlib.sha256()
        for chunk in iter(lambda: data.read(1024 * 1024), b""):
            sha.update(chunk)
        return sha.hexdigest()


def snapshot(root):
    return {
        p.relative_to(root).as_posix(): (p.lstat().st_mode, None if p.is_dir() else digest(p))
        for p in root.rglob("*")
    }


def frame(index, method, args):
    return (
        json.dumps({"jsonrpc": "2.0", "id": index, "method": method,
                    "params": {**args, "_meta": CLIENT}}, separators=(",", ":")) + "\n"
    ).encode("utf-8")


def expected_release_version():
    # The compiled MCP reads this same manifest. The clean-host verifier
    # stages an exact copy with its original relative path in /proof.
    manifest = Path(__file__).resolve().parents[3] / "release-manifest.json"
    version = json.loads(manifest.read_bytes()).get("applicationVersion")
    check(isinstance(version, str) and 0 < len(version) <= 256, "invalid release manifest version")
    return version


def exchange(service, config, root, env, calls, expected_errors=None):
    version = expected_release_version()
    process = subprocess.Popen(
        [service, "--stdio", "--config", config], cwd=root, env=env,
        stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
    )
    with process, selectors.DefaultSelector() as selector:
        buffers = {"stdout": bytearray(), "stderr": bytearray()}
        counts = {"stdout": 0, "stderr": 0}
        try:
            for stream in buffers:
                selector.register(getattr(process, stream), selectors.EVENT_READ, stream)
            until = time.monotonic() + TIMEOUT_S

            def pump():
                remaining = until - time.monotonic()
                check(remaining > 0 and selector.get_map(), "stdio closed or timed out")
                events = selector.select(remaining)
                check(events, "stdio timed out")
                for key, _ in events:
                    chunk = os.read(key.fd, 8192)
                    if not chunk:
                        selector.unregister(key.fileobj)
                        continue
                    counts[key.data] += len(chunk)
                    check(counts[key.data] <= OUTPUT_LIMIT, "stdio output exceeded smoke limit")
                    buffers[key.data].extend(chunk)

            results = {}
            for index, (method, params) in enumerate(calls, start=1):
                process.stdin.write(frame(index, method, params))
                process.stdin.flush()
                stdout = buffers["stdout"]
                while b"\n" not in stdout:
                    pump()
                newline = stdout.index(b"\n")
                reply = json.loads(stdout[:newline])
                del stdout[:newline + 1]
                check(isinstance(reply, dict) and reply.get("jsonrpc") == "2.0"
                      and type(reply.get("id")) is int and reply["id"] == index,
                      f"{method} did not return a correlated JSON-RPC reply")
                if expected_errors and method in expected_errors:
                    check(set(reply) == {"id", "jsonrpc", "error"}
                          and reply["error"] == expected_errors[method],
                          f"{method} did not produce the expected private refusal")
                    results[method] = reply["error"]
                    continue
                check("error" not in reply and isinstance(reply.get("result"), dict),
                      f"{method} did not return a successful JSON-RPC result")
                body = reply["result"]
                check(body.get("_meta", {}).get(SERVER) == {
                    "name": "rel-ai-mcp", "version": version,
                    "websiteUrl": "https://kyne0328.github.io/rel-ai-chatgpt-web-harness/",
                }
                      and body.get("resultType") == "complete" and body.get("cacheScope") == "private"
                      and body.get("ttlMs") == 0, f"{method} returned unexpected server metadata")
                results[method] = body
            process.stdin.close()
            until = time.monotonic() + TIMEOUT_S
            while selector.get_map():
                pump()
            check(process.wait(timeout=TIMEOUT_S) == 0, "stdio did not exit successfully at EOF")
            check(not buffers["stdout"], "unexpected data after the expected reply frames")
            check(not buffers["stderr"], "service wrote unexpected stderr")
            return results
        finally:
            if process.poll() is None:
                process.kill()
                process.wait(timeout=TIMEOUT_S)


def run(service, expected_sha, expect_no_read_grant=False):
    binary_sha = digest(service)
    check(expected_sha is None or binary_sha == expected_sha, "service SHA-256 mismatch")
    with tempfile.TemporaryDirectory(prefix="relai-backend-smoke-") as directory:
        root = Path(directory).resolve()
        for name in ("home", "tmp", "config-dir", "data-dir", "cache-dir", "state-dir", "runtime", "project"):
            (root / name).mkdir(mode=0o700)
        project = root / "project"
        (project / "note.txt").write_text("Synthetic workspace for the Linux backend smoke.\n", encoding="utf-8")
        config = root / "config.json"
        config.write_text(
            json.dumps({
                "version": 7, "stateDir": str(root / "private-service-state"),
                "telemetry": {"usageReportingEnabled": False, "diagnosticsEnabled": False, "endpoint": ""},
                "workspaces": {ALIAS: {"path": str(project), "repoSlug": SLUG}},
            }) + "\n", encoding="utf-8",
        )
        config.chmod(0o600)
        env = {
            "HOME": str(root / "home"), "TMPDIR": str(root / "tmp"), "PATH": "", "LC_ALL": "C",
            "XDG_CONFIG_HOME": str(root / "config-dir"), "XDG_DATA_HOME": str(root / "data-dir"),
            "XDG_CACHE_HOME": str(root / "cache-dir"), "XDG_STATE_HOME": str(root / "state-dir"),
            "XDG_RUNTIME_DIR": str(root / "runtime"),
        }
        before = snapshot(root)
        help_result = subprocess.run([service, "--help"], cwd=root, env=env, stdin=subprocess.DEVNULL,
                                     capture_output=True, timeout=TIMEOUT_S, check=False)
        check(help_result.returncode == 0 and not help_result.stderr
              and any(cli + b" --stdio --config <absolute-config>" in help_result.stdout
                      for cli in (b"relai-service", b"relai-mcp")),
              "asset-free --help did not describe ordinary stdio")
        calls = [
            ("server/discover", {}), ("tools/list", {}), ("resources/list", {}),
            ("resources/read", {"uri": URI}),
        ]
        refusals = {}
        if expect_no_read_grant:
            calls.append(("tools/call", {"name": "relai_read", "arguments": {
                "workspace": ALIAS, "paths": ["note.txt"],
            }}))
            refusals["tools/call"] = {"code": -32602, "message": "No file read grant is configured."}
        results = exchange(service, config, root, env, calls, refusals)
        discover = results["server/discover"]
        check(PROTOCOL in discover.get("supportedVersions", [])
              and discover.get("capabilities", {}).get("resources", {}).get("listChanged") is False,
              "stateless discovery did not advertise the supported protocol and resource capability")
        check(results["tools/list"].get("tools") == [], "ordinary metadata-only catalog changed")
        resources = results["resources/list"].get("resources", [])
        check(len(resources) == 1 and resources[0].get("uri") == URI
              and resources[0].get("mimeType") == "application/json", "workspace resource discovery changed")
        resources = results["resources/read"].get("contents", [])
        check(len(resources) == 1 and resources[0].get("uri") == URI
              and resources[0].get("mimeType") == "application/json", "workspace resource content type changed")
        body = json.loads(resources[0]["text"])
        check(body.get("ok") is True and body.get("count") == 1 and len(body.get("workspaces", [])) == 1,
              "workspace resource did not contain the one configured fixture")
        workspace = body["workspaces"][0]
        check(workspace.get("alias") == ALIAS and workspace.get("path") == str(project)
              and workspace.get("repoSlug") == SLUG, "workspace metadata did not match the generated config")
        check(snapshot(root) == before, "the disposable config/workspace changed or new state appeared")
    check(digest(service) == binary_sha, "service changed during the smoke")
    receipt = {
        "status": "pass", "service_sha256": binary_sha, "help_without_assets": True,
        "protocol": PROTOCOL, "discovery": True, "tool_count": 0, "workspace_metadata_count": 1,
        "replies_before_stdin_close": len(calls), "clean_eof": True, "fixture_unchanged": True,
    }
    if expect_no_read_grant:
        receipt["ungranted_read_refused"] = True
    return receipt


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("service", type=Path, help="path to the compiled Linux relai-service")
    parser.add_argument("--sha256", help="optional expected SHA-256 of the service")
    parser.add_argument("--expect-no-read-grant", action="store_true",
                        help="also verify that an explicit Read cannot bypass the empty grant")
    args = parser.parse_args()
    try:
        check(sys.platform.startswith("linux"), "this smoke targets Linux")
        service = args.service.resolve(strict=True)
        check(service.is_file() and os.access(service, os.X_OK), "service must be an executable file")
        if args.sha256 is not None:
            check(len(args.sha256) == 64 and all(c in "0123456789abcdef" for c in args.sha256),
                  "expected SHA-256 must contain 64 lowercase hexadecimal characters")
        print(json.dumps(run(service, args.sha256, args.expect_no_read_grant), sort_keys=True))
    except (ValueError, OSError, TimeoutError, subprocess.SubprocessError, KeyError, TypeError, AttributeError) as exc:
        print(f"Linux backend smoke failed: {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
