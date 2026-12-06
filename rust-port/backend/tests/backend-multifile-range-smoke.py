#!/usr/bin/env python3
"""Asset-free Linux smoke for ordered ranges over two explicit file grants."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile

SOURCE = "src/template.ts"
NOTE = "docs/note.md"
PATHS = [SOURCE, NOTE]
LINES = [
    "header", "small source row", "short alpha λ",
    "tag {{piece}}", "tag {{card}}", "tag {{list}}", "tag {{note}}",
    *("padding %d" % i for i in range(175)), "final Ω",
]
FIXTURES = {
    SOURCE: "\r\n".join(LINES).encode("utf-8"),
    NOTE: "Queue notes\nSeen: café\r\nLast: 雪".encode("utf-8"),
}


def run(service, expected_sha, helper):
    check = helper["check"]
    digest = helper["digest"]
    binary_sha = digest(service)
    check(expected_sha is None or expected_sha == binary_sha, "service SHA-256 mismatch")
    with tempfile.TemporaryDirectory(prefix="relai-backend-mixed-range-") as directory:
        root = Path(directory).resolve()
        project = root / "project"
        project.mkdir(mode=0o700)
        folders = {
            "HOME": "home", "TMPDIR": "tmp", "XDG_CONFIG_HOME": "config-dir",
            "XDG_DATA_HOME": "data-dir", "XDG_CACHE_HOME": "cache-dir",
            "XDG_STATE_HOME": "state-dir", "XDG_RUNTIME_DIR": "runtime",
        }
        env = {"PATH": "", "LC_ALL": "C"}
        for key, name in folders.items():
            folder = root / name
            folder.mkdir(mode=0o700)
            env[key] = str(folder)
        for label, body in FIXTURES.items():
            file = project / label
            file.parent.mkdir(mode=0o700)
            file.write_bytes(body)
            file.chmod(0o600)
        alias = helper["ALIAS"]
        config = root / "config.json"
        config.write_text(json.dumps({
            "version": 7, "stateDir": str(root / "private-service-state"),
            "telemetry": {"usageReportingEnabled": False, "diagnosticsEnabled": False, "endpoint": ""},
            "workspaces": {alias: {"path": str(project), "repoSlug": helper["SLUG"]}},
        }) + "\n", encoding="utf-8")
        config.chmod(0o600)
        env.update(REL_AI_MCP_READ_WORKSPACE=alias, REL_AI_MCP_READ_PATHS=json.dumps(PATHS))
        before = helper["snapshot"](root)
        end = len(LINES)
        request = {
            "workspace": alias, "guidanceMode": "full", "maxBytes": 1000,
            "ranges": [
                {"path": NOTE, "startLine": 2, "endLine": 2},
                {"path": SOURCE, "startLine": 3, "endLine": 3},
                {"path": SOURCE, "startLine": end + 7, "endLine": end + 10},
            ],
        }
        replies = helper["exchange"](service, config, root, env, [
            ("tools/list", {}),
            ("tools/call", {"name": "relai_read", "arguments": request}),
        ])
        tools = replies["tools/list"]["tools"]
        check(sum(x.get("name") == "relai_read" and x.get("annotations", {}).get("readOnlyHint") is True
                  for x in tools) == 1, "ordinary read-only catalogue changed")
        payload = replies["tools/call"]
        body = payload.get("structuredContent", {})
        check(payload.get("isError") is False and body.get("ok") is True and body.get("workspace") == alias
              and body.get("requestedCount") == body.get("returnedCount") == 3 and body.get("skipped") == [],
              "ordered multi-file read did not complete")
        rows = body.get("items", [])
        expected = [
            (NOTE, 2, 2, 3, "Seen: café\r\n"),
            (SOURCE, 3, 3, end, "short alpha λ\r\n"),
            (SOURCE, end + 7, end + 6, end, ""),
        ]
        check(len(rows) == len(expected), "ordered read item count changed")
        for row, (path, start, stop, total, text) in zip(rows, expected, strict=True):
            fixture = FIXTURES[path]
            check(row.get("type") == "file" and row.get("path") == path and row.get("content") == text
                  and row.get("truncated") is False and row.get("returnedBytes") == len(text.encode("utf-8"))
                  and row.get("bytes") == len(fixture) and row.get("sha256") == hashlib.sha256(fixture).hexdigest()
                  and row.get("lineRange") == {"startLine": start, "endLine": stop, "totalLines": total},
                  "ordered range bytes, line window or whole-file identity did not match")
        shape = {
            "bytes": len(FIXTURES[SOURCE]), "lineCount": end, "extension": ".ts", "interpolationMarkers": 4,
        }
        check(rows[0].get("writeGuidance", {}).get("recommendedMode") == "direct-write"
              and rows[1].get("writeGuidance", {}).get("recommendedMode") == "exact-replace"
              and rows[1]["writeGuidance"].get("fileShape") == shape
              and rows[1]["writeGuidance"] == rows[2].get("writeGuidance"),
              "descriptive file shape must be the same for short and empty ranges")
        check(helper["snapshot"](root) == before, "the disposable workspace or config changed")
    check(digest(service) == binary_sha, "service changed during the smoke")
    return {
        "status": "pass", "service_sha256": binary_sha, "granted_files": 2,
        "ordered_ranges": 3, "whole_file_identity_preserved": True,
        "empty_range_retains_guidance": True, "clean_eof": True, "fixture_unchanged": True,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("service", type=Path, help="built Linux backend service")
    parser.add_argument("--sha256", help="optional exact SHA-256 of the executable")
    args = parser.parse_args()
    try:
        helper = runpy.run_path(str(Path(__file__).with_name("backend-smoke.py")))
        service = args.service.resolve(strict=True)
        helper["check"](sys.platform.startswith("linux") and service.is_file()
                        and os.access(service, os.X_OK), "expected built executable Linux service")
        print(json.dumps(run(service, args.sha256, helper), sort_keys=True))
    except (ValueError, OSError, TimeoutError, subprocess.SubprocessError, KeyError, TypeError, AttributeError) as exc:
        print(f"Linux ordered range smoke failed: {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
