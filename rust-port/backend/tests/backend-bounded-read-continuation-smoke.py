#!/usr/bin/env python3
"""Asset-free continuation for an already-granted large text file."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import runpy
import select
import subprocess
import tempfile
import time

ALIAS = "large-continuation-fixture"
LABEL = "notes/long.md"
CAP, ORDINARY_LIMIT, END = 16 * 1024, 96 * 1024, 180
PREFIX = "Synthetic broad prefix: ".ljust(CAP - 2, "x")
SELECTED = "Late synthetic résumé 雪 🧭"
OUTSIDE = "Unreturned adjacent row marker"
LINES = [PREFIX + "🧭 synthetic first-row remainder"] + [
    SELECTED if n == END - 1 else (OUTSIDE if n == END else f"Neutral fixture row {n}").ljust(650, "y")
    for n in range(2, 206)
]
SOURCE = "\r\n".join(LINES).encode("utf-8")


def run(service, expected_sha, h):
    check, digest, frame = (h[k] for k in ("check", "digest", "frame"))
    sha = digest(service)
    check(expected_sha is None or sha == expected_sha, "service SHA-256 mismatch")
    with tempfile.TemporaryDirectory(prefix="relai-bounded-continuation-") as directory:
        root = Path(directory).resolve()
        env = {"PATH": "", "LC_ALL": "C"}
        for name in ("HOME", "TMPDIR", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME",
                     "XDG_STATE_HOME", "XDG_RUNTIME_DIR"):
            folder = root / name.lower()
            folder.mkdir(mode=0o700)
            env[name] = str(folder)
        project = root / "project"
        project.mkdir(mode=0o700)
        check(ORDINARY_LIMIT < len(SOURCE) <= 256 * 1024, "expected ordinary cap to be crossed without widening")
        target = project / LABEL
        target.parent.mkdir(mode=0o700)
        target.write_bytes(SOURCE)
        target.chmod(0o600)
        config = root / "config.json"
        config.write_text(json.dumps({
            "version": 7, "stateDir": str(root / "private-service-state"),
            "telemetry": {"usageReportingEnabled": False, "diagnosticsEnabled": False, "endpoint": ""},
            "workspaces": {ALIAS: {"path": str(project), "repoSlug": "fixtures/bounded-continuation"}},
        }) + "\n", encoding="utf-8")
        config.chmod(0o600)
        env.update(REL_AI_MCP_READ_WORKSPACE=ALIAS, REL_AI_MCP_READ_PATHS=json.dumps([LABEL]))
        pinned = [config, target]
        before = [(digest(path), path.stat().st_mode) for path in pinned]
        with subprocess.Popen([service, "--stdio", "--config", config], cwd=root, env=env,
                              stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE) as child:
            buffered = bytearray()
            seen_bytes = 0
            index = 0

            def call(name, arguments, *, ok=True):
                nonlocal index, seen_bytes
                index += 1
                child.stdin.write(frame(index, "tools/call", {"name": name, "arguments": arguments}))
                child.stdin.flush()
                deadline = time.monotonic() + h["TIMEOUT_S"]
                while b"\n" not in buffered:
                    remaining = deadline - time.monotonic()
                    check(remaining > 0 and select.select([child.stdout], [], [], remaining)[0],
                          f"{name}: no ordinary stdio reply")
                    chunk = os.read(child.stdout.fileno(), 8192)
                    seen_bytes += len(chunk)
                    check(chunk and seen_bytes <= h["OUTPUT_LIMIT"], f"{name}: incomplete or over-limit reply")
                    buffered.extend(chunk)
                newline = buffered.index(b"\n")
                envelope = json.loads(buffered[:newline])
                del buffered[:newline + 1]
                result = envelope.get("result", {})
                body = result.get("structuredContent", {})
                check(envelope.get("jsonrpc") == "2.0" and envelope.get("id") == index
                      and "error" not in envelope and result.get("resultType") == "complete"
                      and result.get("cacheScope") == "private" and result.get("ttlMs") == 0
                      and result.get("isError") is (not ok) and body.get("workspace") == ALIAS and body.get("ok") is ok,
                      f"{name}: expected scoped typed success")
                text = json.dumps(result, ensure_ascii=False)
                check(str(root) not in text and OUTSIDE not in text,
                      f"{name}: private source bytes or an absolute path escaped")
                return body

            try:
                base = {"workspace": ALIAS, "paths": [LABEL], "endLine": END, "guidanceMode": "none"}
                broad = call("relai_read", {**base, "maxBytes": CAP})
                rows = broad.get("items", [])
                check(broad.get("requestedCount") == broad.get("returnedCount") == len(rows) == 1
                      and broad.get("skipped") == [] and broad.get("truncated") is True,
                      "broad ordinary range did not report a bounded successful truncation")
                first = rows[0]
                whole_sha = hashlib.sha256(SOURCE).hexdigest()
                check(first.get("path") == LABEL and first.get("bytes") == len(SOURCE)
                      and first.get("sha256") == whole_sha and first.get("content") == PREFIX
                      and first.get("returnedBytes") == CAP - 2 and first.get("truncated") is True
                      and first.get("lineRange") == {"startLine": 1, "endLine": END, "totalLines": len(LINES)}
                      and first.get("hint") == f"Content truncated. Re-call relai_read with startLine/endLine (file has {len(LINES)} lines).",
                      "end-only default, exact clip or continuation hint changed")
                line = first["lineRange"]["endLine"] - 1
                exact = call("relai_read", {"workspace": ALIAS, "maxBytes": 1000, "guidanceMode": "none",
                                            "ranges": [{"path": first["path"], "startLine": line, "endLine": line}]})
                assert line == 179
                rows = exact.get("items", [])
                check(exact.get("requestedCount") == exact.get("returnedCount") == len(rows) == 1
                      and exact.get("skipped") == [] and "truncated" not in exact,
                      "narrow follow-up was not an exact successful read")
                follow = rows[0]
                selected = SELECTED + "\r\n"
                check(follow.get("path") == LABEL and follow.get("content") == selected
                      and follow.get("returnedBytes") == len(selected.encode("utf-8"))
                      and follow.get("sha256") == whole_sha and follow.get("bytes") == len(SOURCE)
                      and follow.get("lineRange") == {"startLine": line, "endLine": line, "totalLines": len(LINES)}
                      and follow.get("truncated") is False and "hint" not in follow,
                      "response-derived narrow read lost exact selected content or full-file identity")
                missing_budget = call("relai_read", base, ok=False)
                check(missing_budget.get("items") == []
                      and missing_budget.get("skipped") == [{"path": LABEL, "reason": "unavailable"}],
                      "ordinary large-range byte budget must still be explicit")
                child.stdin.close()
                check(child.wait(timeout=h["TIMEOUT_S"]) == 0, "ordinary service did not stop at EOF")
                check(not buffered and not child.stdout.read(1) and not child.stderr.read(1),
                      "unexpected extra reply or output")
            finally:
                if child.poll() is None:
                    child.kill()
                    child.wait(timeout=h["TIMEOUT_S"])
        check([(digest(path), path.stat().st_mode) for path in pinned] == before, "exact fixture or config changed")
    check(digest(service) == sha, "service changed during the smoke")
    return {"status": "pass", "service_sha256": sha, "source_bytes": len(SOURCE),
            "broad_cap_bytes": CAP, "broad_returned_bytes": CAP - 2, "followup_line": line,
            "followup_bytes": len((SELECTED + "\r\n").encode("utf-8")),
            "explicit_budget_required": True, "three_replies_same_process": True,
            "clean_eof": True, "fixture_unchanged": True}


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("service", type=Path, help="compiled Linux backend")
    p.add_argument("--sha256", help="optional exact executable digest")
    args = p.parse_args()
    try:
        helper = runpy.run_path(str(Path(__file__).with_name("backend-smoke.py")))
        service = args.service.resolve(strict=True)
        helper["check"](service.is_file() and os.access(service, os.X_OK), "expected executable Linux service")
        print(json.dumps(run(service, args.sha256, helper), sort_keys=True))
    except (ValueError, OSError, subprocess.SubprocessError, KeyError, TypeError, AttributeError) as exc:
        p.exit(1, f"Linux bounded continuation smoke failed: {exc}\n")


if __name__ == "__main__":
    main()
