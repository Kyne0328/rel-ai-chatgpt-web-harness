#!/usr/bin/env python3
"""Asset-free Linux smoke for simultaneous, independent MCP stdio sessions."""
import argparse
from contextlib import contextmanager
import hashlib
import json
import os
from pathlib import Path
import re
import runpy
import subprocess
import sys
import tempfile

WORKSPACE = "parallel-stdio-smoke"
LABEL = "notes/sample.txt"
VALUES = (("first", "synthetic first café", "\r\n"), ("second", "synthetic second 雪", "\n"))


def make_fixture(root, value, newline):
    root.mkdir(mode=0o700)
    dirs = {"HOME": "home", "TMPDIR": "tmp", "XDG_CONFIG_HOME": "config-dir",
            "XDG_DATA_HOME": "data-dir", "XDG_CACHE_HOME": "cache-dir",
            "XDG_STATE_HOME": "state-dir", "XDG_RUNTIME_DIR": "runtime"}
    env = {"PATH": "", "LC_ALL": "C", "REL_AI_MCP_READ_WORKSPACE": WORKSPACE,
           "REL_AI_MCP_READ_PATHS": json.dumps([LABEL])}
    for name, dirname in dirs.items():
        folder = root / dirname
        folder.mkdir(mode=0o700)
        env[name] = str(folder)

    workspace = root / "project"
    workspace.mkdir(mode=0o700)
    target = workspace / LABEL
    target.parent.mkdir(mode=0o700)
    selected = (value + newline).encode()
    contents = (newline.join(("synthetic header", value, "synthetic footer")) + newline).encode()
    target.write_bytes(contents)
    target.chmod(0o600)
    config = root / "config.json"
    config.write_text(json.dumps({
        "version": 7, "stateDir": str(root / "private-service-state"),
        "telemetry": {"usageReportingEnabled": False, "diagnosticsEnabled": False, "endpoint": ""},
        "workspaces": {WORKSPACE: {"path": str(workspace), "repoSlug": "fixtures/parallel-stdio"}},
    }) + "\n", encoding="utf-8")
    config.chmod(0o600)
    return config, env, selected, contents


@contextmanager
def launch(service, config, root, env, client_type, frame):
    with subprocess.Popen([service, "--stdio", "--config", config], cwd=root, env=env,
                          stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE) as child:
        try:
            yield child, client_type(child, frame)
        finally:
            if child.poll() is None:
                child.kill()
                child.wait(timeout=8)


def read_own(client, selected, contents, check):
    result = client.request("tools/call", {"name": "relai_read", "arguments": {
        "workspace": WORKSPACE, "paths": [LABEL], "startLine": 2, "endLine": 2,
        "maxBytes": 1000, "guidanceMode": "none",
    }})
    body = result.get("structuredContent", {})
    rows = body.get("items", [])
    check(result.get("isError") is False and body.get("ok") is True and body.get("workspace") == WORKSPACE
          and body.get("requestedCount") == body.get("returnedCount") == len(rows) == 1
          and body.get("skipped", []) == [], "ordinary same-label Read did not return exactly one item")
    row = rows[0]
    check(row.get("type") == "file" and row.get("path") == LABEL and row.get("truncated") is False
          and row.get("content", "").encode() == selected and row.get("returnedBytes") == len(selected)
          and row.get("bytes") == len(contents) and row.get("sha256") == hashlib.sha256(contents).hexdigest()
          and row.get("lineRange") == {"startLine": 2, "endLine": 2, "totalLines": 4},
          "Read returned different local bytes, full digest or scope")
    return row, json.dumps(result, ensure_ascii=False)


def run(service, expected_sha, helper, client_type):
    check, digest, snapshot = (helper[key] for key in ("check", "digest", "snapshot"))
    service_sha = digest(service)
    check(expected_sha is None or expected_sha == service_sha, "service SHA-256 mismatch")

    with tempfile.TemporaryDirectory(prefix="relai-parallel-stdio-") as folder:
        parent = Path(folder).resolve()
        one, two = (parent / value[0] for value in VALUES)
        c1, e1, selected1, full1 = make_fixture(one, *VALUES[0][1:])
        c2, e2, selected2, full2 = make_fixture(two, *VALUES[1][1:])
        baseline = snapshot(one), snapshot(two)

        def check_unchanged():
            check((snapshot(one), snapshot(two)) == baseline, "a disposable profile, config or fixture changed")

        # Keep both ordinary children running before any file request. The
        # workspace alias, path label and Read arguments are intentionally identical.
        with launch(service, c1, one, e1, client_type, helper["frame"]) as (child1, rpc1), \
             launch(service, c2, two, e2, client_type, helper["frame"]) as (child2, rpc2):
            for rpc in (rpc1, rpc2):
                discovery = rpc.request("server/discover", {})
                check(helper["PROTOCOL"] in discovery.get("supportedVersions", []),
                      "ordinary stdio discovery did not advertise the supported protocol")
            check(child1.poll() is None and child2.poll() is None, "ordinary stdio lifetimes did not overlap")
            row1, out1 = read_own(rpc1, selected1, full1, check)
            row2, out2 = read_own(rpc2, selected2, full2, check)
            check(child1.poll() is None and child2.poll() is None, "one session quit before both reads finished")
            check(row1["sha256"] != row2["sha256"] and row1["content"] != row2["content"]
                  and VALUES[1][1] not in out1 and VALUES[0][1] not in out2
                  and str(parent) not in out1 and str(parent) not in out2,
                  "ordinary Read response contained a different fixture or did not distinguish digests")
            check_unchanged()

            rpc1.finish()
            check(child2.poll() is None, "second session did not remain live after the first EOF")
            check_unchanged()
            peer, out_after = read_own(rpc2, selected2, full2, check)
            check(peer == row2 and out_after == out2, "the surviving session's own read changed")
            replies = [rpc1.index, rpc2.index]
            rpc2.finish()
            check_unchanged()

    check(digest(service) == service_sha, "service changed during the smoke")
    return {
        "status": "pass", "service_sha256": service_sha, "protocol": helper["PROTOCOL"],
        "ordinary_stdio_sessions": 2, "overlapping_stdio_lifetimes": True,
        "same_workspace_alias_and_granted_file_label": True, "positive_local_reads": 3,
        "distinct_complete_digests": True, "peer_read_unchanged_after_first_eof": True,
        "returned_utf8_bytes_by_session": [len(selected1), len(selected2)],
        "replies_by_session": replies, "clean_eof_count": 2, "both_fixtures_unchanged": True,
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
        folder = Path(__file__).resolve().parent
        helper = runpy.run_path(str(folder / "backend-smoke.py"))
        client_type = runpy.run_path(str(folder / "backend-artifact-smoke.py"))["Client"]
        print(json.dumps(run(service, args.sha256, helper, client_type), sort_keys=True))
    except (ValueError, OSError, subprocess.SubprocessError, TypeError, AttributeError, KeyError) as exc:
        print(f"Linux backend parallel stdio smoke failed: {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
