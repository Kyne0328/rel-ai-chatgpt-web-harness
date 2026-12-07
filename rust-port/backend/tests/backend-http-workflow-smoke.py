#!/usr/bin/env python3
"""Ordinary local HTTP Snapshot→Read smoke using a disposable legitimate scoped grant."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import runpy
import secrets
import socket
import subprocess
import sys
import tempfile
import time

ALIAS = "local-http-workflow"
TARGET = "notes/selected.txt"
COMPANION = "notes/companion.txt"
NEIGHBOR = "notes/unselected.txt"
LINE = "Local snapshot-selected résumé 雪 🧭"
LINE_NO = 2
OUTSIDE_MARK = "SYNTHETIC_OUTSIDE_SELECTED_RANGE"
COMPANION_MARK = "SYNTHETIC_OTHER_GRANTED_FILE_BODY"
NEIGHBOR_MARK = "SYNTHETIC_UNGRANTED_NEIGHBOR_BODY"
SOURCE = f"{OUTSIDE_MARK}\n{LINE}\nSynthetic trailer line.\n".encode("utf-8")
TIMEOUT = 8
RESPONSE_LIMIT = 128 * 1024


def local_call(port, bearer, number, tool, arguments, helper, *, expected_error=None, expected_status=200):
    check = helper["check"]
    host = f"127.0.0.1:{port}"
    body = helper["frame"](number, "tools/call", {"name": tool, "arguments": arguments})
    head = (
        f"POST /mcp HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {bearer}\r\n"
        f"Content-Type: application/json\r\nAccept: application/json, text/event-stream\r\n"
        f"MCP-Protocol-Version: {helper['PROTOCOL']}\r\nMCP-Method: tools/call\r\nMCP-Name: {tool}\r\n"
        f"Accept-Encoding: identity\r\nConnection: close\r\nContent-Length: {len(body)}\r\n\r\n"
    ).encode("ascii")
    data = bytearray()
    deadline = time.monotonic() + TIMEOUT
    with socket.create_connection(("127.0.0.1", port), timeout=TIMEOUT) as stream:
        stream.sendall(head + body)
        # Do not infer completion just from a JSON fragment. Fully drain the
        # normal response and observe EOF on this requested-close connection.
        while True:
            left = deadline - time.monotonic()
            check(left > 0, f"{tool} local response did not end")
            stream.settimeout(left)
            chunk = stream.recv(8192)
            if not chunk:
                break
            data.extend(chunk)
            check(len(data) <= RESPONSE_LIMIT, f"{tool} local response exceeded the fixture limit")
    headers, split, payload = bytes(data).partition(b"\r\n\r\n")
    metadata = headers.split(b"\r\n")
    check(bool(split) and metadata[0].split(b" ", 2)[:2] == [b"HTTP/1.1", str(expected_status).encode()],
          f"{tool} did not return HTTP {expected_status}")
    fields = {}
    for row in metadata[1:]:
        key, colon, value = row.partition(b":")
        check(bool(colon), "malformed local response metadata")
        fields.setdefault(key.lower(), []).append(value.strip())
    mime = fields.get(b"content-type", [])
    check(len(mime) == 1 and mime[0].split(b";", 1)[0] == b"application/json"
          and fields.get(b"content-length") == [str(len(payload)).encode()]
          and fields.get(b"cache-control") == [b"no-store"] and b"set-cookie" not in fields,
          "ordinary MCP response did not match the drained private JSON contract")
    try:
        envelope = json.loads(payload)
    except (UnicodeError, ValueError):
        raise ValueError(f"{tool} returned malformed JSON") from None
    if expected_error is not None:
        expected_id = number if expected_status == 200 else None
        check(envelope == {"jsonrpc": "2.0", "id": expected_id,
                           "error": {"code": expected_error[0], "message": expected_error[1]}},
              f"{tool} did not return a private generic authorization failure")
        return envelope
    check(isinstance(envelope, dict) and envelope.get("jsonrpc") == "2.0"
          and type(envelope.get("id")) is int and envelope["id"] == number and "error" not in envelope
          and isinstance(envelope.get("result"), dict), f"{tool} did not return matching JSON-RPC success")
    result = envelope["result"]
    check(result.get("isError") is False and result.get("resultType") == "complete"
          and result.get("cacheScope") == "private" and result.get("ttlMs") == 0,
          f"{tool} did not return a complete private result")
    projection = result.get("structuredContent", {})
    check(projection.get("ok") is True and projection.get("workspace") == ALIAS,
          f"{tool} did not return the selected workspace projection")
    return result, projection


def run(service, assets, expected_sha, helper, transport):
    check, digest, snapshot = (helper[k] for k in ("check", "digest", "snapshot"))
    service_sha = digest(service)
    check(expected_sha is None or expected_sha == service_sha, "service SHA-256 mismatch")
    source_sha = hashlib.sha256(SOURCE).hexdigest()
    check((assets / "dashboard-generated-manifest.json").is_file(), "--assets needs a matched release public graph")

    with tempfile.TemporaryDirectory(prefix="relai-backend-local-http-workflow-") as directory:
        root = Path(directory).resolve()
        env = transport["fixture_env"](root)
        config = Path(env["REL_AI_MCP_CONFIG"])
        project = root / "project"
        project.mkdir(mode=0o700)
        (project / "notes").mkdir(mode=0o700)
        for label, data in ((TARGET, SOURCE), (COMPANION, (COMPANION_MARK + "\n").encode()),
                            (NEIGHBOR, (NEIGHBOR_MARK + "\n").encode())):
            target = project / label
            target.write_bytes(data)
            target.chmod(0o600)
        config.write_text(json.dumps({
            "version": 7, "stateDir": str(root / "private-service-state"),
            "telemetry": {"usageReportingEnabled": False, "diagnosticsEnabled": False, "endpoint": ""},
            "workspaces": {ALIAS: {"path": str(project), "repoSlug": "fixtures/local-http-workflow"}},
        }) + "\n", encoding="utf-8")
        config.chmod(0o600)
        token = secrets.token_hex(32)
        env.update(REL_AI_MCP_TOKEN=token, REL_AI_MCP_READ_WORKSPACE=ALIAS,
                   REL_AI_MCP_READ_PATHS=json.dumps([TARGET, COMPANION]))
        before = snapshot(root)

        def check_no_extra(result, extra=()):
            output = json.dumps(result, ensure_ascii=False)
            check(not any(marker in output for marker in (
                str(root), token, NEIGHBOR, NEIGHBOR_MARK, COMPANION_MARK, OUTSIDE_MARK, *extra,
            )), "local result exposed a fixture secret, unrelated content or out-of-scope location")

        with subprocess.Popen([service, "--public", assets, "--port", "0", "--managed", "--mcp-config", config],
                              cwd=root, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE) as process:
            try:
                port = transport["ready_port"](process.stdout)
                inventory_result, inventory = local_call(port, token, 1, "relai_snapshot", {
                    "workspace": ALIAS, "includeFiles": True, "maxEntries": 8,
                }, helper)
                labels = inventory.get("files", [])
                check(labels == [COMPANION, TARGET] and inventory.get("coverage") == "explicitFileGrant"
                      and inventory.get("grantedFiles") == inventory.get("fileCount") == inventory.get("checkedFiles") == 2
                      and inventory.get("returnedFileCount") == 2 and inventory.get("unavailableFiles") == 0
                      and inventory.get("skippedCount") == inventory.get("omittedFiles") == 0
                      and inventory.get("truncated") is False
                      and {"workspaceTree", "workspaceSources", "git"}.issubset(inventory.get("notInspected", [])),
                      "HTTP Snapshot did not return exactly the two ordinary granted labels")
                check_no_extra(inventory_result, (LINE,))

                # Select the known synthetic target from the first reply.
                # The exact line belongs to the fixture, not to Snapshot metadata.
                chosen = next(label for label in labels if label == TARGET)
                read_result, read = local_call(port, token, 2, "relai_read", {
                    "workspace": inventory["workspace"], "paths": [chosen],
                    "startLine": LINE_NO, "endLine": LINE_NO, "maxBytes": 1000, "guidanceMode": "compact",
                }, helper)
                rows = read.get("items", [])
                check(len(rows) == read.get("requestedCount") == read.get("returnedCount") == 1
                      and read.get("skipped", []) == [], "HTTP Read did not return one selected file range")
                row = rows[0]
                expected = LINE + "\n"
                check(row.get("type") == "file" and row.get("path") == chosen
                      and row.get("content") == expected and row.get("bytes") == len(SOURCE)
                      and row.get("returnedBytes") == len(expected.encode("utf-8"))
                      and row.get("sha256") == source_sha and row.get("truncated") is False
                      and row.get("lineRange") == {"startLine": LINE_NO, "endLine": LINE_NO, "totalLines": 4},
                      "HTTP Read range, exact UTF-8 bytes or SHA-256 changed")
                check_no_extra(read_result, (COMPANION,))
                process.stdin.close()
                check(process.wait(timeout=TIMEOUT) == 0, "managed local MCP service did not exit cleanly at stdin EOF")
                check(not process.stdout.read(1) and not process.stderr.read(1), "unexpected output after the readiness frame")
            finally:
                if process.poll() is None:
                    process.kill()
                    process.wait(timeout=TIMEOUT)
        check(snapshot(root) == before, "the disposable profile, config or granted files changed")

    check(digest(service) == service_sha, "service changed during the smoke")
    return {
        "status": "pass", "service_sha256": service_sha, "protocol": helper["PROTOCOL"],
        "transport": "ordinary localhost MCP JSON HTTP", "workflow": ["relai_snapshot", "relai_read"],
        "positive_authorized_posts": 2, "response_drained_socket_eofs": 2, "granted_regular_files": 2,
        "response_derived_read_paths": 1, "snapshot_coverage": "explicitFileGrant",
        "matched_exact_utf8_range_bytes": len((LINE + "\n").encode("utf-8")),
        "full_file_digest_matched": True, "unselected_neighbor_not_returned": True,
        "fixture_unchanged": True, "managed_clean_eof": True,
    }


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("service", type=Path, help="path to the compiled Linux relai-service")
    p.add_argument("--assets", type=Path, required=True, help="explicit matched release public directory")
    p.add_argument("--sha256", help="optional expected SHA-256 of the service")
    args = p.parse_args()
    try:
        if not sys.platform.startswith("linux"):
            raise ValueError("this smoke targets Linux")
        service = args.service.resolve(strict=True)
        if not service.is_file() or not os.access(service, os.X_OK):
            raise ValueError("service must be an executable file")
        if args.sha256 is not None and re.fullmatch(r"[a-f0-9]{64}", args.sha256) is None:
            raise ValueError("expected SHA-256 must be lowercase hex")
        folder = Path(__file__).resolve().parent
        helper = runpy.run_path(str(folder / "backend-smoke.py"))
        transport = runpy.run_path(str(folder / "backend-transport-smoke.py"))
        print(json.dumps(run(service, args.assets.resolve(strict=True), args.sha256, helper, transport), sort_keys=True))
    except (ValueError, OSError, subprocess.SubprocessError, TypeError, AttributeError, KeyError) as exc:
        print(f"Linux backend local HTTP workflow smoke failed: {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
