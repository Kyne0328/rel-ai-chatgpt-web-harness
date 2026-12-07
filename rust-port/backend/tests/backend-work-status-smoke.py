#!/usr/bin/env python3
"""Live Linux Work status/owner smoke with a disposable closed 1.3.0 SQLite fixture."""
import argparse
from contextlib import contextmanager
import json
import os
from pathlib import Path
import runpy
import selectors
import subprocess
import tempfile
import time

common = runpy.run_path(str(Path(__file__).with_name("backend-smoke.py")))
check, digest, frame = (common[name] for name in ("check", "digest", "frame"))
LIMIT, TIMEOUT = common["OUTPUT_LIMIT"], common["TIMEOUT_S"]


def stamp(path):
    stat = path.stat()
    return digest(path), stat.st_ino, stat.st_mode, stat.st_mtime_ns


@contextmanager
def work(service, config, source, copy, root, env):
    args = [service, "--stdio", "--config", config, "--work-source", source, "--work-copy", copy]
    with subprocess.Popen(args, cwd=root, env=env, stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE, stderr=subprocess.PIPE) as proc:
        with selectors.DefaultSelector() as readable:
            readable.register(proc.stdout, selectors.EVENT_READ)
            reply, index, count = bytearray(), 0, 0

            def request(method, params):
                nonlocal index, count
                index += 1
                proc.stdin.write(frame(index, method, params))
                proc.stdin.flush()
                deadline = time.monotonic() + TIMEOUT
                while b"\n" not in reply:
                    remaining = deadline - time.monotonic()
                    check(remaining > 0 and readable.select(remaining), "Work response timed out")
                    chunk = os.read(proc.stdout.fileno(), 8192)
                    check(bool(chunk), "Work service exited before response")
                    count += len(chunk)
                    check(count <= LIMIT, "Work output exceeded smoke limit")
                    reply.extend(chunk)
                end = reply.index(b"\n")
                message = json.loads(reply[:end])
                del reply[:end + 1]
                check(message.get("jsonrpc") == "2.0" and message.get("id") == index,
                      "Work response did not match the request")
                return message

            try:
                yield request
                out, err = proc.communicate(timeout=TIMEOUT)
                check(proc.returncode == 0 and not reply and not out and not err,
                      "Work stdio did not exit cleanly on EOF")
            finally:
                if proc.poll() is None:
                    proc.kill()
                    proc.wait(timeout=TIMEOUT)


def run(service, source, expected):
    binary = digest(service)
    check(expected is None or binary == expected, "service SHA-256 mismatch")
    original = stamp(source)
    with tempfile.TemporaryDirectory(prefix="relai-work-status-") as directory:
        root = Path(directory).resolve()
        empty = root / "profile"
        empty.mkdir(mode=0o700)
        env = {"PATH": os.defpath, "HOME": str(empty), "TMPDIR": str(empty),
               **{f"XDG_{key}_HOME": str(empty / key.lower())
                  for key in ("CONFIG", "CACHE", "STATE", "DATA")}}
        project = root / "project"
        project.mkdir(mode=0o700)
        (project / "note.txt").write_text("Harmless independently granted fixture.\n")
        config = root / "config.json"
        config.write_text(json.dumps({"version": 7, "stateDir": str(empty),
                                      "workspaces": {"fixture": {"path": str(project)}}}))
        config.chmod(0o600)

        def refused_start(source_path, destination, launch_env, expected_error):
            args = [service, "--stdio", "--config", config, "--work-source", source_path,
                    "--work-copy", destination]
            failed = subprocess.run(args, cwd=root, env=launch_env, stdin=subprocess.DEVNULL,
                                    capture_output=True, timeout=TIMEOUT, check=False)
            check(failed.returncode != 0 and not failed.stdout
                  and expected_error.encode() in failed.stderr and not destination.exists(),
                  "invalid Work startup entered stdio or reserved a destination")

        refused_start(Path("relative-source"), root / "relative-denied", env,
                      "Work paths must be explicit and absolute.")
        refused_start(source, root / "mixed-denied",
                      {**env, "REL_AI_MCP_READ_WORKSPACE": "fixture",
                       "REL_AI_MCP_READ_PATHS": '["note.txt"]'},
                      "Work-only stdio cannot use a file read grant.")
        initial = root / "first"
        initial_db = initial / "durable-state.sqlite"

        def outside_copies():
            return {name: sig for name, sig in common["snapshot"](root).items()
                    if name.split("/", 1)[0] not in {"first", "second"}}

        before_work = outside_copies()
        budget = 8192

        def invoke(send, **args):
            return send("tools/call", {"name": "relai_work", "arguments": args})["result"]

        def rejected(send, work_id):
            body = invoke(send, action="status", work_id=work_id)
            check(body["isError"] and body["structuredContent"] ==
                  {"ok": False, "errorCode": "TASK_NOT_FOUND"}, "foreign work selection was not denied")

        def begin(send, label):
            body = invoke(send, action="begin", title=label)
            check(not body["isError"], "existing authorized fixture Begin failed")
            return body["structuredContent"]["work_id"]

        with work(service, config, source, initial, root, env) as first:
            catalog = first("tools/list", {})["result"]["tools"]
            check([row["name"] for row in catalog] == ["relai_work"], "Work host advertised other tools")
            denied_read = first("tools/call", {"name": "relai_read",
                                               "arguments": {"workspace": "fixture", "paths": ["note.txt"]}})
            check(denied_read.get("error") == {"code": -32602, "message": "Only authorized relai_work is available."},
                  "Work accepted an ordinary file Read call")
            label = "Review inert snapshot"
            first_id = begin(first, label)
            before_status = stamp(initial_db)
            result = invoke(first, action="status", work_id=first_id, detail="compact",
                            maxResponseBytes=budget)
            payload = result["structuredContent"]
            check(not result["isError"] and payload["work_id"] == first_id
                  and payload["task"]["goal"] == label and payload["task"]["status"] == "planning",
                  "owned status did not return the durable planning row")
            receipt = payload["responseBudget"]
            check(result["cacheScope"] == "private" and receipt["complete"]
                  and receipt["returnedBytes"] == len(json.dumps(result, separators=(",", ":"),
                                                                  ensure_ascii=False).encode())
                  <= budget, "Work status budget receipt mismatch")
            rejected(first, "unselected-synthetic-work")
            check(stamp(initial_db) == before_status, "status changed the owned copy")
        with work(service, config, initial_db, root / "second", root, env) as second:
            rejected(second, first_id)  # Known row in this generation is not this session's selection.
            second_id = begin(second, "Review this separate state copy")
            check(first_id != second_id, "distinct attachments reused a Work ID")
            rejected(second, first_id)
            check(not invoke(second, action="status", work_id=second_id)["isError"],
                  "second session lost its own status")
        check(stamp(initial_db) == before_status and stamp(source) == original,
              "a status or second attachment modified a closed source")
        check(outside_copies() == before_work, "Work changed files outside its private copies")
    print(f"Work status, byte budget, immutable copies and two-session isolation passed; SHA256 {binary}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("service", type=Path)
    parser.add_argument("--source", type=Path, required=True, help="disposable closed 1.3.0 SQLite fixture")
    parser.add_argument("--sha256", help="expected service digest")
    args = parser.parse_args()
    run(args.service.resolve(strict=True), args.source.absolute(), args.sha256)
