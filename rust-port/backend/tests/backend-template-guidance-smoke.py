#!/usr/bin/env python3
"""Asset-free advisory smoke for one exact granted TypeScript document."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import runpy
import subprocess
import tempfile

LABEL = "src/card.TS"
CASES = [
    ("symbols-not-adjacent", 0, ["// Literal punctuation in inert fixture.", 'const label = "naïve $ { text";']),
    ("overlapping-openers", 2, ['const cluster = "{{{";', 'const dollar = "${{";', 'const spaced = "$\u200b{";']),
    ("unicode-adjacent-openers", 3, ['const cluster = "α{{{β";', 'const east = "こんにちは${{中文";', 'const smile = "🙂${name}";']),
    ("dense-runs-and-escaped", 5, ['const cluster = "{{{{";', 'const mixed = "${{{";', 'const escaped = "\\${café}";', 'const ornaments = "雪🧭";']),
    ("contiguous-four", 4, ['const card = "{{${{{${{";', 'const language = "résumé";']),
]
HINT = "Large or interpolation-heavy file — prefer relai_edit with oldText/newText over a full rewrite."


def run(service, expected_sha, helper):
    check, digest, snapshot = (helper[k] for k in ("check", "digest", "snapshot"))
    binary_sha = digest(service)
    check(expected_sha is None or binary_sha == expected_sha, "service SHA-256 mismatch")
    alias = helper["ALIAS"]
    with tempfile.TemporaryDirectory(prefix="relai-backend-template-advice-") as directory:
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
        count = 0
        for name, markers, lines in CASES:
            text = "\r\n".join(lines) + "\r\n"
            exact = text.encode("utf-8")
            source.write_bytes(exact)
            source.chmod(0o600)
            before = snapshot(root)
            dense = markers >= 4
            implicit = None
            for mode in (None, "full", "compact", "none"):
                arguments = {"workspace": alias, "paths": [LABEL], "maxBytes": 1000}
                if mode is not None:
                    arguments["guidanceMode"] = mode
                r = helper["exchange"](service, config, root, env, [
                    ("tools/call", {"name": "relai_read", "arguments": arguments}),
                ])["tools/call"]
                payload = r.get("structuredContent", {})
                rows = payload.get("items", [])
                check(r.get("isError") is False and payload.get("ok") is True and payload.get("workspace") == alias
                      and payload.get("requestedCount") == payload.get("returnedCount") == len(rows) == 1
                      and payload.get("skipped") == [] and "partial" not in payload and "truncated" not in payload,
                      f"{name}: expected exact authorized whole-file result")
                row = rows[0]
                check(row.get("type") == "file" and row.get("path") == LABEL and row.get("content") == text
                      and row.get("bytes") == row.get("returnedBytes") == len(exact)
                      and row.get("lineCount") == len(lines) + 1
                      and row.get("sha256") == hashlib.sha256(exact).hexdigest()
                      and row.get("truncated") is False and "lineRange" not in row and "hint" not in row,
                      f"{name}: exact authored bytes, shape context or fixture digest changed")
                if mode in (None, "full"):
                    guidance = row.get("writeGuidance", {})
                    check(guidance.get("fileShape") == {
                        "bytes": len(exact), "lineCount": len(lines) + 1, "extension": ".ts",
                        "interpolationMarkers": markers,
                    } and guidance.get("recommendedMode") == ("exact-replace" if dense else "direct-write")
                        and guidance.get("reasons") == (
                            [f"source contains dense template/interpolation syntax ({markers} markers)"]
                            if dense else ["normal-sized file"]
                        ) and "writeHint" not in row, f"{name}: full advice did not match exact lexical markers")
                    if mode is None:
                        implicit = guidance
                    else:
                        check(implicit == guidance, f"{name}: default and explicit full advice diverged")
                else:
                    check("writeGuidance" not in row and row.get("writeHint") == (
                        HINT if mode == "compact" and dense else None
                    ), f"{name}: compact and none advice should stay distinct")
                check(snapshot(root) == before, f"{name}: scoped config or source changed")
                count += 1
            results.append({"shape": name, "markers": markers, "hint_in_compact": dense})
    check(digest(service) == binary_sha, "service changed during the smoke")
    return {"status": "pass", "service_sha256": binary_sha, "receipts": count, "fixtures": results,
            "one_exact_file_per_call": True, "clean_eof": True, "fixture_unchanged": True}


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
        p.exit(1, f"Linux projected advice smoke failed: {exc}\n")


if __name__ == "__main__":
    main()
