#!/usr/bin/env python3
"""Asset-free modern stdio discovery and typed correlation for ordinary Reads."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import runpy
import select
import subprocess
import sys
import tempfile
import time

WORKSPACE = "modern-stdio-session-smoke"
LABEL = "notes/session.txt"
LINES = (b"synthetic session header\r\n", "First ordinary receipt: café\r\n".encode(),
         "Second ordinary receipt: 雪\r\n".encode(), b"synthetic session footer\r\n")
SOURCE = b"".join(LINES)


def run(service, expected_sha, h):
    check, digest, frame, snapshot = (h[key] for key in ("check", "digest", "frame", "snapshot"))
    version = h["expected_release_version"]()
    service_sha = digest(service)
    check(expected_sha is None or service_sha == expected_sha, "service SHA-256 mismatch")
    file_sha = hashlib.sha256(SOURCE).hexdigest()

    with tempfile.TemporaryDirectory(prefix="relai-modern-stdio-session-") as folder:
        root = Path(folder).resolve()
        dirs = {"HOME": "home", "TMPDIR": "temp", "XDG_CONFIG_HOME": "config-dir",
                "XDG_DATA_HOME": "data-dir", "XDG_CACHE_HOME": "cache-dir",
                "XDG_STATE_HOME": "state-dir", "XDG_RUNTIME_DIR": "runtime"}
        env = {"PATH": "", "LC_ALL": "C"}
        for key, dirname in dirs.items():
            target = root / dirname
            target.mkdir(mode=0o700)
            env[key] = str(target)

        project = root / "project"
        (project / "notes").mkdir(parents=True, mode=0o700)
        fixture = project / LABEL
        fixture.write_bytes(SOURCE)
        fixture.chmod(0o600)
        config = root / "config.json"
        config.write_text(json.dumps({
            "version": 7, "stateDir": str(root / "private-service-state"),
            "telemetry": {"usageReportingEnabled": False, "diagnosticsEnabled": False, "endpoint": ""},
            "workspaces": {WORKSPACE: {"path": str(project), "repoSlug": "fixtures/modern-stdio-session"}},
        }) + "\n", encoding="utf-8")
        config.chmod(0o600)
        env.update(REL_AI_MCP_READ_WORKSPACE=WORKSPACE, REL_AI_MCP_READ_PATHS=json.dumps([LABEL]))
        before = snapshot(root)
        with subprocess.Popen([service, "--stdio", "--config", config], cwd=root, env=env,
                              stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE) as child:
            pending = bytearray()
            observed_bytes = 0
            ids = []

            def write(commands):
                child.stdin.write(commands)
                child.stdin.flush()

            def reply(request_id):
                nonlocal observed_bytes
                deadline = time.monotonic() + h["TIMEOUT_S"]
                while b"\n" not in pending:
                    remaining = deadline - time.monotonic()
                    check(remaining > 0 and select.select([child.stdout], [], [], remaining)[0],
                          "timed out awaiting an ordinary stamped reply")
                    chunk = os.read(child.stdout.fileno(), 8192)
                    observed_bytes += len(chunk)
                    check(chunk and observed_bytes <= h["OUTPUT_LIMIT"], "stdio closed early or exceeded its bound")
                    pending.extend(chunk)
                newline = pending.index(b"\n")
                body = json.loads(pending[:newline])
                del pending[:newline + 1]
                identifier = body.get("id")
                check(body.get("jsonrpc") == "2.0" and type(identifier) is type(request_id)
                      and identifier == request_id and "error" not in body and isinstance(body.get("result"), dict),
                      "ordinary response ID type, value, order or completion changed")
                result = body["result"]
                server = result.get("_meta", {}).get(h["SERVER"], {})
                check(result.get("resultType") == "complete" and result.get("cacheScope") == "private"
                      and result.get("ttlMs") == 0 and server.get("name") == "rel-ai-mcp"
                      and server.get("version") == version, "ordinary response metadata changed")
                ids.append(identifier)
                return result

            def read_frame(identifier, line):
                return frame(identifier, "tools/call", {"name": "relai_read", "arguments": {
                    "workspace": WORKSPACE, "paths": [LABEL], "startLine": line, "endLine": line,
                    "maxBytes": 1000, "guidanceMode": "none",
                }})

            try:
                # Tagged modern stdio uses server/discover, not a stateful
                # legacy initialize handshake. Each request carries its own envelope.
                write(frame("discover", "server/discover", {}))
                discover = reply("discover")
                caps = discover.get("capabilities", {})
                revision = caps.get("experimental", {}).get("relai", {})
                check(h["PROTOCOL"] in discover.get("supportedVersions", [])
                      and revision.get("targetProtocolVersion") == h["PROTOCOL"]
                      and revision.get("compatibilityMode") == "modern",
                      "server did not advertise ordinary modern stdio discovery")

                notice = json.loads(frame("unused", "notifications/initialized", {}))
                del notice["id"]
                # Send a notification and two valid requests in one write. The
                # clients' identifiers have equal printed forms but different
                # JSON types, and both are pending before reading either result.
                pair = (("7", 2), (7, 3))
                write((json.dumps(notice, separators=(",", ":")) + "\n").encode()
                      + b"".join(read_frame(identifier, line) for identifier, line in pair))
                for identifier, line in pair:
                    result = reply(identifier)
                    private = result.get("structuredContent", {})
                    rows = private.get("items", [])
                    check(result.get("isError") is False and private.get("ok") is True
                          and private.get("workspace") == WORKSPACE
                          and len(rows) == private.get("requestedCount") == private.get("returnedCount") == 1
                          and private.get("skipped", []) == [], "ordinary pipelined Read did not complete")
                    item = rows[0]
                    expected = LINES[line - 1]
                    check(item.get("type") == "file" and item.get("path") == LABEL and item.get("sha256") == file_sha
                          and item.get("bytes") == len(SOURCE)
                          and item.get("lineRange") == {"startLine": line, "endLine": line, "totalLines": 5}
                          and item.get("content", "").encode() == expected
                          and item.get("returnedBytes") == len(expected) and item.get("truncated") is False,
                          "typed response ID did not correlate to the exact requested bytes and file identity")
                    raw = json.dumps(result, ensure_ascii=False)
                    check(str(root) not in raw and "synthetic session header" not in raw and "synthetic session footer" not in raw,
                          "range reply exposed unselected fixture contents or root")

                child.stdin.close()
                check(child.wait(timeout=h["TIMEOUT_S"]) == 0, "ordinary process did not exit successfully at EOF")
                check(not pending and not child.stdout.read(1) and not child.stderr.read(1),
                      "unexpected notification acknowledgement, extra reply or stderr")
            finally:
                if child.poll() is None:
                    child.kill()
                    child.wait(timeout=h["TIMEOUT_S"])
        check(snapshot(root) == before, "the synthetic fixture or disposable profile changed")

    check(digest(service) == service_sha, "service changed during the smoke")
    return {
        "status": "pass", "service_sha256": service_sha, "protocol": h["PROTOCOL"],
        "modern_server_discover": True, "initialized_notification_reply_count": 0,
        "pipelined_positive_scoped_reads": len(pair), "expected_typed_response_ids": ids,
        "correlated_exact_crlf_bytes_and_full_sha256": True, "single_granted_file": True,
        "clean_eof": True, "fixture_unchanged": True,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("service", type=Path, help="path to the compiled Linux relai-service")
    parser.add_argument("--sha256", help="optional expected SHA-256 of the service")
    args = parser.parse_args()
    try:
        if not sys.platform.startswith("linux"):
            raise ValueError("this smoke targets Linux")
        service = args.service.resolve(strict=True)
        if not service.is_file() or not os.access(service, os.X_OK):
            raise ValueError("service must be an executable file")
        if args.sha256 is not None and re.fullmatch(r"[a-f0-9]{64}", args.sha256) is None:
            raise ValueError("expected SHA-256 must be lowercase hex")
        helper = runpy.run_path(str(Path(__file__).resolve().with_name("backend-smoke.py")))
        print(json.dumps(run(service, args.sha256, helper), sort_keys=True))
    except (ValueError, OSError, subprocess.SubprocessError, TypeError, AttributeError, KeyError) as exc:
        print(f"Linux backend modern stdio session smoke failed: {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
