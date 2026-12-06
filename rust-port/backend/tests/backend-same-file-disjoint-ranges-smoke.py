#!/usr/bin/env python3
"""Asset-free read smoke for disjoint ranges of one exact granted file."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import runpy
import subprocess
import tempfile

LABEL = "notes/ledger.md"
CAP = 4096
DATA = [
    "Peach café\r\n", "NEVER_INCLUDED row two\r\n", "Read row three 雪\r\n", "\r\n",
    "NEVER_INCLUDED row five\r\n", "Read row six Î\r\n", "NEVER_INCLUDED row seven\r\n",
    "Read row eight Ω 🧭\r\n", "Last résumé",
]
CASES = [
    ("reordered-end-clamps", DATA, [(8, 20), (1, 1), (3, 4), (20, 22)],
     [(8, 9), (1, 1), (3, 4), (20, 19)]),
    ("terminal-empty-line", [*DATA[:-1], DATA[-1] + "\r\n", ""],
     [(10, 60), (6, 6), (3, 4), (14, 18)], [(10, 10), (6, 6), (3, 4), (14, 13)]),
    ("omitted-start-and-end", DATA, [(8, None), (None, 1), (3, 4), (30, 45)],
     [(8, 9), (1, 1), (3, 4), (30, 29)]),
    ("max-line-number", DATA, [(10_000_000, 10_000_000), (8, 10_000_000), (3, 3)],
     [(10_000_000, 9_999_999), (8, 9), (3, 3)]),
    ("empty-file", [], [(6, 12), (1, 1), (2, 5)], [(6, 5), (1, 0), (2, 1)]),
    ("lone-crlf", ["\r\n", ""], [(2, 8), (1, 1), (10, 12)], [(2, 2), (1, 1), (10, 9)]),
]


def run(service, expected_sha, helper):
    check, digest, snapshot = (helper[k] for k in ("check", "digest", "snapshot"))
    sha = digest(service)
    check(expected_sha is None or sha == expected_sha, "service SHA-256 mismatch")
    alias = helper["ALIAS"]
    with tempfile.TemporaryDirectory(prefix="relai-backend-same-file-ranges-") as directory:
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
        count = 0
        for name, lines, requested, expected in CASES:
            exact = "".join(lines).encode("utf-8")
            source.write_bytes(exact)
            source.chmod(0o600)
            before = snapshot(root)
            ranges = []
            for start, stop in requested:
                request = {"path": LABEL}
                if start is not None:
                    request["startLine"] = start
                if stop is not None:
                    request["endLine"] = stop
                ranges.append(request)
            r = helper["exchange"](service, config, root, env, [
                ("tools/call", {"name": "relai_read", "arguments": {
                    "workspace": alias, "ranges": ranges, "maxBytes": CAP, "guidanceMode": "none",
                }}),
            ])["tools/call"]
            body = r.get("structuredContent", {})
            rows = body.get("items", [])
            check(r.get("isError") is False and body.get("ok") is True and body.get("workspace") == alias
                  and body.get("requestedCount") == body.get("returnedCount") == len(rows) == len(ranges)
                  and body.get("skipped") == [] and "partial" not in body and "truncated" not in body,
                  f"{name}: expected an ordinary ordered success for every range")
            expected_hash = hashlib.sha256(exact).hexdigest()
            for row, (start, stop) in zip(rows, expected, strict=True):
                selected = "".join(lines[start - 1:stop])
                check(row.get("type") == "file" and row.get("path") == LABEL and row.get("content") == selected
                      and row.get("bytes") == len(exact) and row.get("returnedBytes") == len(selected.encode("utf-8"))
                      and row.get("lineCount") == len(lines) and row.get("sha256") == expected_hash
                      and row.get("lineRange") == {"startLine": start, "endLine": stop, "totalLines": len(lines)}
                      and row.get("truncated") is False and "hint" not in row,
                      f"{name}: range order, EOF clamping or exact selected bytes changed")
            check("NEVER_INCLUDED" not in json.dumps(r) and snapshot(root) == before,
                  f"{name}: intervening content returned or fixture changed")
            count += len(rows)
            results.append({"case": name, "returned_ranges": len(rows)})
    check(digest(service) == sha, "service changed during the smoke")
    return {"status": "pass", "service_sha256": sha, "maxBytes": CAP, "returned_ranges": count,
            "outcomes": results, "intervening_lines_not_returned": True, "clean_eof": True, "fixture_unchanged": True}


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
        p.exit(1, f"Linux disjoint range smoke failed: {exc}\n")


if __name__ == "__main__":
    main()
