#!/usr/bin/env python3
"""Asset-free local stdio smoke for exact whole-file text, including zero bytes."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import runpy
import subprocess
import tempfile

LABEL = "notes/whole.md"
CASES = [
    ("empty", "", 0),
    ("crlf-only", "\r\n", 2),
    ("utf8-no-newline", "Single café 雪 🧭 line", 1),
    ("crlf-no-final-newline", "First café\r\nFinal 雪 🧭", 2),
    ("crlf-final-newline", "First café\r\nFinal 雪 🧭\r\n", 3),
    ("bom-and-bare-cr", "\ufeffPlain café\rRetained carriage return", 1),
]


def run(service, expected_sha, helper):
    check, digest, snapshot = (helper[k] for k in ("check", "digest", "snapshot"))
    binary_sha = digest(service)
    check(expected_sha is None or binary_sha == expected_sha, "service SHA-256 mismatch")
    alias = helper["ALIAS"]
    with tempfile.TemporaryDirectory(prefix="relai-backend-whole-file-") as directory:
        root = Path(directory).resolve()
        folders = {"HOME": "home", "TMPDIR": "tmp", "XDG_CONFIG_HOME": "config-dir",
                   "XDG_DATA_HOME": "data-dir", "XDG_CACHE_HOME": "cache-dir",
                   "XDG_STATE_HOME": "state-dir", "XDG_RUNTIME_DIR": "runtime"}
        env = {"PATH": "", "LC_ALL": "C"}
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
        for name, text, lines in CASES:
            exact = text.encode("utf-8")
            source.write_bytes(exact)
            source.chmod(0o600)
            before = snapshot(root)
            r = helper["exchange"](service, config, root, env, [
                ("tools/call", {"name": "relai_read", "arguments": {
                    "workspace": alias, "paths": [LABEL], "maxBytes": 1000, "asResource": False,
                }}),
            ])["tools/call"]
            payload = r.get("structuredContent", {})
            check(r.get("isError") is False and payload.get("ok") is True and payload.get("workspace") == alias
                  and payload.get("requestedCount") == payload.get("returnedCount") == 1
                  and payload.get("skipped") == [] and "partial" not in payload and "truncated" not in payload,
                  f"{name}: expected a whole-file successful item")
            rows = payload.get("items", [])
            check(len(rows) == 1, f"{name}: expected one returned item")
            row = rows[0]
            check(row.get("type") == "file" and row.get("path") == LABEL and row.get("content") == text
                  and row.get("bytes") == row.get("returnedBytes") == len(exact)
                  and row.get("lineCount") == lines and row.get("sha256") == hashlib.sha256(exact).hexdigest()
                  and row.get("truncated") is False and "lineRange" not in row and "hint" not in row,
                  f"{name}: expected exact whole-file bytes, line count and digest")
            shape = row.get("writeGuidance", {}).get("fileShape", {})
            check(shape == {"bytes": len(exact), "lineCount": lines, "extension": ".md", "interpolationMarkers": 0},
                  f"{name}: whole-file shape metadata changed")
            if not exact:
                check(r.get("content") == [{"type": "text", "text": f"Rel.AI operation succeeded.\nWorkspace: {alias}"}],
                      "empty file must not create a fictitious rendered text line")
            check(snapshot(root) == before, f"{name}: scoped config or source changed")
            results.append({"shape": name, "bytes": len(exact), "lines": lines})
    check(digest(service) == binary_sha, "service changed during the smoke")
    return {"status": "pass", "service_sha256": binary_sha, "fixtures": results,
            "one_exact_file_per_call": True, "empty_success": True, "clean_eof": True, "fixture_unchanged": True}


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("service", type=Path, help="compiled Linux relai-service")
    p.add_argument("--sha256", help="optional exact executable digest")
    args = p.parse_args()
    try:
        helper = runpy.run_path(str(Path(__file__).with_name("backend-smoke.py")))
        service = args.service.resolve(strict=True)
        helper["check"](service.is_file() and os.access(service, os.X_OK), "expected built executable Linux service")
        print(json.dumps(run(service, args.sha256, helper), sort_keys=True))
    except (ValueError, OSError, subprocess.SubprocessError, KeyError, TypeError, AttributeError) as exc:
        p.exit(1, f"Linux whole-file read smoke failed: {exc}\n")


if __name__ == "__main__":
    main()
