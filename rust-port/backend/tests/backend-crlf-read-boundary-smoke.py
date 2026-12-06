#!/usr/bin/env python3
"""Asset-free exact-file CRLF line smoke at one fixed UTF-8 byte cap."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import runpy
import subprocess
import tempfile

LABEL = "notes/ledger.md"
PREVIOUS, LATER = "Outside preceding fixture row", "Outside succeeding fixture row"
CAP = 1000
CASES = [
    ("crlf-complete", "a" * 998, "a" * 998 + "\r\n", False),
    ("inside-crlf", "b" * 999, "b" * 999 + "\r", True),
    ("before-crlf", "c" * 1000, "c" * 1000, True),
    ("two-byte-cut", "d" * 999 + "érem", "d" * 999, True),
    ("two-byte-fit", "e" * 998 + "érem", "e" * 998 + "é", True),
    ("three-byte-cut", "f" * 998 + "雪rem", "f" * 998, True),
    ("three-byte-fit", "g" * 997 + "雪rem", "g" * 997 + "雪", True),
    ("four-byte-cut", "h" * 997 + "🧭rem", "h" * 997, True),
    ("four-byte-fit", "i" * 996 + "🧭rem", "i" * 996 + "🧭", True),
    ("genuine-replacement-at-clip", "j" * 997 + "�雪tail", "j" * 997, True),
    ("genuine-interior-replacement", "k" * 996 + "�z雪tail", "k" * 996 + "�z", True),
    ("exact-crlf-with-replacement", "l" * 995 + "�", "l" * 995 + "�\r\n", False),
]


def run(service, expected_sha, helper):
    check, digest, snapshot = (helper[k] for k in ("check", "digest", "snapshot"))
    sha = digest(service)
    check(expected_sha is None or sha == expected_sha, "service SHA-256 mismatch")
    alias = helper["ALIAS"]
    with tempfile.TemporaryDirectory(prefix="relai-backend-crlf-boundary-") as directory:
        root = Path(directory).resolve()
        env = {"PATH": "", "LC_ALL": "C"}
        folders = {"HOME": "home", "TMPDIR": "tmp", "XDG_CONFIG_HOME": "config-dir",
                   "XDG_DATA_HOME": "data-dir", "XDG_CACHE_HOME": "cache-dir",
                   "XDG_STATE_HOME": "state-dir", "XDG_RUNTIME_DIR": "runtime"}
        for key, name in folders.items():
            folder = root / name
            folder.mkdir(mode=0o700)
            env[key] = str(folder)
        project = root / "project"
        project.mkdir(mode=0o700)
        source = project / LABEL
        source.parent.mkdir(mode=0o700)
        config = root / "config.json"
        config.write_text(json.dumps({
            "version": 7, "stateDir": str(root / "private-service-state"),
            "telemetry": {"usageReportingEnabled": False, "diagnosticsEnabled": False, "endpoint": ""},
            "workspaces": {alias: {"path": str(project), "repoSlug": helper["SLUG"]}},
        }) + "\n", encoding="utf-8")
        config.chmod(0o600)
        env.update(REL_AI_MCP_READ_WORKSPACE=alias, REL_AI_MCP_READ_PATHS=json.dumps([LABEL]))
        results = []
        for name, line, expected, truncated in CASES:
            exact = "\r\n".join((PREVIOUS, line, LATER)).encode("utf-8")
            source.write_bytes(exact)
            source.chmod(0o600)
            before = snapshot(root)
            r = helper["exchange"](service, config, root, env, [
                ("tools/call", {"name": "relai_read", "arguments": {
                    "workspace": alias, "ranges": [{"path": LABEL, "startLine": 2, "endLine": 2}],
                    "maxBytes": CAP, "guidanceMode": "none",
                }}),
            ])["tools/call"]
            body = r.get("structuredContent", {})
            rows = body.get("items", [])
            check(r.get("isError") is False and body.get("ok") is True and body.get("workspace") == alias
                  and body.get("requestedCount") == body.get("returnedCount") == len(rows) == 1
                  and body.get("skipped") == [] and "partial" not in body
                  and body.get("truncated", False) is truncated,
                  f"{name}: expected one successful exact range")
            row = rows[0]
            rb = len(expected.encode("utf-8"))
            check(row.get("type") == "file" and row.get("path") == LABEL and row.get("content") == expected
                  and row.get("bytes") == len(exact) and row.get("returnedBytes") == rb and rb <= CAP
                  and row.get("lineCount") == 3 and row.get("sha256") == hashlib.sha256(exact).hexdigest()
                  and row.get("lineRange") == {"startLine": 2, "endLine": 2, "totalLines": 3}
                  and row.get("truncated") is truncated,
                  f"{name}: returned text, byte cap, line span or full-file digest changed")
            check(row.get("hint") == (
                "Content truncated. Re-call relai_read with startLine/endLine (file has 3 lines)." if truncated else None
            ), f"{name}: truncation advisory changed")
            wire = json.dumps(r, ensure_ascii=False)
            check(PREVIOUS not in wire and LATER not in wire and snapshot(root) == before,
                  f"{name}: adjacent content returned or fixture changed")
            results.append({"case": name, "returnedBytes": rb, "truncated": truncated})
    check(digest(service) == sha, "service changed during the smoke")
    return {"status": "pass", "service_sha256": sha, "capBytes": CAP, "selectedLine": 2,
            "outcomes": results, "adjacent_lines_not_returned": True, "clean_eof": True, "fixture_unchanged": True}


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("service", type=Path, help="compiled Linux service")
    p.add_argument("--sha256", help="optional exact executable digest")
    args = p.parse_args()
    try:
        helper = runpy.run_path(str(Path(__file__).with_name("backend-smoke.py")))
        service = args.service.resolve(strict=True)
        helper["check"](service.is_file() and os.access(service, os.X_OK), "expected executable Linux service")
        print(json.dumps(run(service, args.sha256, helper), sort_keys=True))
    except (ValueError, OSError, subprocess.SubprocessError, KeyError, TypeError, AttributeError) as exc:
        p.exit(1, f"Linux CRLF byte boundary smoke failed: {exc}\n")


if __name__ == "__main__":
    main()
