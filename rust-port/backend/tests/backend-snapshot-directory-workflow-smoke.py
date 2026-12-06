#!/usr/bin/env python3
"""Asset-free exact-grant Snapshot, directory-label Read, and exact-file Read."""
import argparse
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import runpy
import select
import subprocess
import tempfile
import time

ALIAS = "snapshot-directory-fixture"
FIRST, NESTED = "docs/quick.txt", "docs/reference/card.txt"
LABELS = [FIRST, NESTED]
HIDDEN_TEXT = "Synthetic body not present in inventory."
TARGET = "Selected résumé 雪 🧭\r\n"
CONTENT = {FIRST: (HIDDEN_TEXT + "\r\n").encode("utf-8"),
           NESTED: (HIDDEN_TEXT + "\r\n" + TARGET + "Synthetic final row").encode("utf-8")}


def run(service, expected_sha, h):
    check, digest, frame = (h[k] for k in ("check", "digest", "frame"))
    sha = digest(service)
    check(expected_sha is None or sha == expected_sha, "service SHA-256 mismatch")
    with tempfile.TemporaryDirectory(prefix="relai-snapshot-directory-") as directory:
        root = Path(directory).resolve()
        env = {"PATH": "", "LC_ALL": "C"}
        for name in ("HOME", "TMPDIR", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME",
                     "XDG_STATE_HOME", "XDG_RUNTIME_DIR"):
            folder = root / name.lower()
            folder.mkdir(mode=0o700)
            env[name] = str(folder)
        project = root / "project"
        project.mkdir(mode=0o700)
        for label, bytes_ in CONTENT.items():
            target = project / label
            target.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
            target.write_bytes(bytes_)
            target.chmod(0o600)
        config = root / "config.json"
        config.write_text(json.dumps({
            "version": 7, "stateDir": str(root / "private-service-state"),
            "telemetry": {"usageReportingEnabled": False, "diagnosticsEnabled": False, "endpoint": ""},
            "workspaces": {ALIAS: {"path": str(project), "repoSlug": "fixtures/snapshot-directory"}},
        }) + "\n", encoding="utf-8")
        config.chmod(0o600)
        env.update(REL_AI_MCP_READ_WORKSPACE=ALIAS, REL_AI_MCP_READ_PATHS=json.dumps(LABELS))
        pinned = [config, *(project / label for label in LABELS)]
        before = [(digest(path), path.stat().st_mode) for path in pinned]
        with subprocess.Popen([service, "--stdio", "--config", config], cwd=root, env=env,
                              stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE) as child:
            buffered = bytearray()
            seen_bytes = 0
            index = 0

            def call(name, arguments):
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
                      and result.get("isError") is False and body.get("workspace") == ALIAS and body.get("ok") is True,
                      f"{name}: expected scoped typed success")
                text = json.dumps(result, ensure_ascii=False)
                check(str(root) not in text and HIDDEN_TEXT not in text,
                      f"{name}: private source bytes or an absolute path escaped")
                return body

            try:
                snapshot = call("relai_snapshot", {"workspace": ALIAS, "includeFiles": True, "maxEntries": 4})
                labels = snapshot.get("files", [])
                check(labels == LABELS and snapshot.get("coverage") == "explicitFileGrant"
                      and snapshot.get("grantedFiles") == snapshot.get("fileCount") == snapshot.get("checkedFiles") == 2
                      and snapshot.get("truncated") is False
                      and {"workspaceTree", "workspaceSources", "git"}.issubset(snapshot.get("notInspected", [])),
                      "Snapshot did not report precisely the two granted labels")
                parent, nested = sorted({PurePosixPath(label).parent.as_posix() for label in labels},
                                        key=lambda p: len(PurePosixPath(p).parts))
                check(parent == "docs" and nested == "docs/reference", "unexpected response-derived directory labels")
                receipts = []
                for cap in (3, 2, 1):
                    body = call("relai_read", {"workspace": ALIAS, "paths": [nested, parent],
                                                "maxEntries": cap, "guidanceMode": "none"})
                    items = body.get("items", [])
                    check(body.get("requestedCount") == body.get("returnedCount") == len(items) == 2
                          and body.get("skipped") == [] and "partial" not in body
                          and body.get("truncated", False) is (cap == 1),
                          "directory reply counts or known grant omissions changed")
                    for row, directory, files in zip(items, (nested, parent),
                                                     ([NESTED], LABELS[:cap]), strict=True):
                        check(row.get("type") == "directory" and row.get("path") == directory
                              and row.get("files") == files and row.get("fileCount") == len(files)
                              and row.get("skipped") == [] and row.get("coverage") == "explicitFileGrantLabels"
                              and row.get("complete") is False and "content" not in row
                              and row.get("truncated") is (directory == parent and cap == 1)
                              and row.get("notInspected") == [
                                  "directoryContents", "fileType", "fileContents", "workspaceCollectionPolicy",
                              ], "directory scope, ordering or no-inspection caveat changed")
                    receipts.append({"maxEntries": cap, "reply": body})
                chosen = receipts[0]["reply"]["items"][0]["files"][0]
                final = call("relai_read", {"workspace": ALIAS,
                                            "ranges": [{"path": chosen, "startLine": 2, "endLine": 2}],
                                            "guidanceMode": "none"})
                rows = final.get("items", [])
                check(final.get("requestedCount") == final.get("returnedCount") == len(rows) == 1
                      and final.get("skipped") == [], "exact file follow-up did not complete")
                row = rows[0]
                check(row.get("path") == chosen == NESTED and row.get("content") == TARGET
                      and row.get("returnedBytes") == len(TARGET.encode("utf-8"))
                      and row.get("sha256") == hashlib.sha256(CONTENT[NESTED]).hexdigest()
                      and row.get("lineRange") == {"startLine": 2, "endLine": 2, "totalLines": 3},
                      "derived exact file read lost selected bytes or identity")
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
    return {"status": "pass", "service_sha256": sha, "snapshot": snapshot, "directory_reads": receipts,
            "followup_exact_file_read": True, "matched_exact_utf8_range_bytes": len(TARGET.encode("utf-8")),
            "five_replies_same_process": True, "clean_eof": True, "fixture_unchanged": True}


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
        p.exit(1, f"Linux Snapshot and directory workflow smoke failed: {exc}\n")


if __name__ == "__main__":
    main()
