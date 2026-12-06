#!/usr/bin/env python3
"""Asset-free same-session fixed-literal Search context to exact bytes in Read."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import runpy
import subprocess
import sys
import tempfile

WORKSPACE = "search-context-workflow-smoke"
LABEL = "notes/findings.txt"
NEIGHBOR = "notes/unselected.txt"
PATTERN = "finding.[7]"
HIDDEN = ("SYNTHETIC_BEFORE_SELECTED", "SYNTHETIC_AFTER_SELECTED", NEIGHBOR, "SYNTHETIC_NEIGHBOR_DATA")
LINES = (
    HIDDEN[0],
    "Prior selected context.",
    f"🐝 Café: {PATTERN} recorded",
    "Bridging context after the first result.",
    f"🦉🎵 Recheck {PATTERN} confirmed",
    "Following selected context.",
    HIDDEN[1],
)
SOURCE = ("\r\n".join(LINES) + "\r\n").encode()
MATCH_LINES = [index for index, text in enumerate(LINES, 1) if PATTERN in text]


def utf16_units(value):
    return len(value.encode("utf-16-le")) // 2


def run(service, expected_sha, helper, client_type):
    check, digest, snapshot = (helper[key] for key in ("check", "digest", "snapshot"))
    binary_sha = digest(service)
    check(expected_sha is None or binary_sha == expected_sha, "service SHA-256 mismatch")
    file_sha = hashlib.sha256(SOURCE).hexdigest()
    total_lines = len(SOURCE.split(b"\n"))

    with tempfile.TemporaryDirectory(prefix="relai-search-context-workflow-") as folder:
        root = Path(folder).resolve()
        dirs = {"HOME": "home", "TMPDIR": "tmp", "XDG_CONFIG_HOME": "config-dir",
                "XDG_DATA_HOME": "data-dir", "XDG_CACHE_HOME": "cache-dir",
                "XDG_STATE_HOME": "state-dir", "XDG_RUNTIME_DIR": "runtime"}
        env = {"PATH": "", "LC_ALL": "C"}
        for key, dirname in dirs.items():
            target = root / dirname
            target.mkdir(mode=0o700)
            env[key] = str(target)
        project = root / "project"
        (project / "notes").mkdir(parents=True, mode=0o700)
        for path, data in ((LABEL, SOURCE), (NEIGHBOR, (HIDDEN[3] + "\n").encode())):
            target = project / path
            target.write_bytes(data)
            target.chmod(0o600)
        config = root / "config.json"
        config.write_text(json.dumps({
            "version": 7, "stateDir": str(root / "private-service-state"),
            "telemetry": {"usageReportingEnabled": False, "diagnosticsEnabled": False, "endpoint": ""},
            "workspaces": {WORKSPACE: {"path": str(project), "repoSlug": "fixtures/search-context-workflow"}},
        }) + "\n", encoding="utf-8")
        config.chmod(0o600)
        env.update(REL_AI_MCP_READ_WORKSPACE=WORKSPACE, REL_AI_MCP_READ_PATHS=json.dumps([LABEL]))
        before = snapshot(root)

        with subprocess.Popen([service, "--stdio", "--config", config], cwd=root, env=env,
                              stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE) as child:
            try:
                rpc = client_type(child, helper["frame"])
                discover = rpc.request("server/discover", {})
                check(helper["PROTOCOL"] in discover.get("supportedVersions", []), "the ordinary protocol changed")
                tools = rpc.request("tools/list", {}).get("tools", [])
                readonly = {tool.get("name") for tool in tools if tool.get("annotations", {}).get("readOnlyHint") is True}
                check({"relai_search", "relai_read"}.issubset(readonly), "the ordinary read-only tools were not advertised")

                def call(name, arguments):
                    result = rpc.request("tools/call", {"name": name, "arguments": arguments})
                    body = result.get("structuredContent", {})
                    check(result.get("isError") is False and body.get("ok") is True and body.get("workspace") == WORKSPACE,
                          f"{name} did not return local success")
                    wire = json.dumps(result, ensure_ascii=False)
                    check(all(marker not in wire for marker in (*HIDDEN, str(root))),
                          f"{name} revealed unselected content, label or fixture root")
                    return body

                search = call("relai_search", {
                    "workspace": WORKSPACE, "action": "text", "mode": "context", "pattern": PATTERN, "fixed": True,
                    "glob": LABEL, "groupByFile": True, "contextBefore": 1, "contextAfter": 1,
                    "mergeOverlaps": True, "maxRangeLines": 5, "maxResults": 4, "maxBytes": 1000,
                })
                hits = search.get("matches", [])
                check(hits == [{"path": LABEL, "line": n, "text": LINES[n - 1]} for n in MATCH_LINES]
                      and search.get("mode") == "context" and search.get("glob") == LABEL
                      and search.get("pattern") == PATTERN and search.get("groupByFile") is True
                      and search.get("mergeOverlaps") is True
                      and search.get("matchCount") == search.get("contextMatchCount") == len(MATCH_LINES) == 2
                      and search.get("truncated") is False and search.get("contextTruncated") is False
                      and search.get("omittedFiles") == search.get("omittedRanges") == 0,
                      "Search changed the grouped literal hits, selector or truncation status")
                files = search.get("files", [])
                check(len(files) == search.get("returnedFileCount") == 1, "Search did not return one selected file")
                file = files[0]
                check(file.get("path") == LABEL and file.get("sha256") == file_sha
                      and file.get("bytes") == len(SOURCE) and file.get("lineCount") == total_lines
                      and file.get("matchCount") == file.get("returnedMatchCount") == len(MATCH_LINES),
                      "Search changed the selected file identity or match counts")
                windows = file.get("ranges", [])
                check(len(windows) == search.get("returnedRangeCount") == 1, "overlapping Search windows did not merge")
                window = windows[0]
                start, end = window.get("startLine"), window.get("endLine")
                check(start == MATCH_LINES[0] - 1 and end == MATCH_LINES[-1] + 1
                      and window.get("matchLines") == MATCH_LINES and not window.get("contentTruncated", False),
                      "Search returned different merged range geometry")
                expected_lf = "\n".join(LINES[start - 1:end])
                check(window.get("content") == expected_lf
                      and window.get("returnedBytes") == search.get("returnedBytes") == len(expected_lf.encode()),
                      "Search returned different normalized excerpt bytes")

                # No second file or manually selected range: read only the path and
                # emitted window from Search, using the existing ranged Read form.
                read = call("relai_read", {
                    "workspace": search["workspace"], "ranges": [{"path": file["path"], "startLine": start, "endLine": end}],
                    "maxBytes": 1000, "guidanceMode": "none",
                })
                items = read.get("items", [])
                check(len(items) == read.get("requestedCount") == read.get("returnedCount") == 1
                      and read.get("skipped", []) == [], "Read did not return the exact response-derived window")
                selected = items[0]
                expected_crlf = ("\r\n".join(LINES[start - 1:end]) + "\r\n").encode()
                check(selected.get("type") == "file" and selected.get("path") == file["path"]
                      and selected.get("sha256") == file["sha256"] and selected.get("bytes") == file["bytes"]
                      and selected.get("lineCount") == file["lineCount"]
                      and selected.get("lineRange") == {"startLine": start, "endLine": end, "totalLines": total_lines}
                      and selected.get("truncated") is False and selected.get("returnedBytes") == len(expected_crlf)
                      and selected.get("content", "").encode() == expected_crlf,
                      "Read did not preserve the CRLF bytes, range or full source digest")
                lines = selected["content"].split("\r\n")
                check(lines[-1] == "" and "\n".join(lines[:-1]) == window["content"],
                      "the byte-preserving Read does not normalize to the exact Search excerpt")

                # Search's wire rows supply line/text, not columns. Derive the
                # 1-based UTF-16 columns from those live rows, then use them to
                # extract the exact literal from each returned Read line.
                coordinates = []
                for hit in hits:
                    at = hit["text"].index(PATTERN)
                    prefix = hit["text"][:at]
                    units = utf16_units(prefix)
                    finish = units + utf16_units(PATTERN)
                    at_read = lines[hit["line"] - start].encode("utf-16-le")
                    check(units != len(prefix) and units != len(prefix.encode())
                          and at_read[2 * units:2 * finish].decode("utf-16-le") == PATTERN,
                          "UTF-16 literal coordinate did not identify the token in the exact Read line")
                    coordinates.append([hit["line"], units + 1, finish + 1])
                replies = rpc.index
                rpc.finish()
            finally:
                if child.poll() is None:
                    child.kill()
                    child.wait(timeout=8)
        check(snapshot(root) == before, "the disposable profile or fixture changed")

    check(digest(service) == binary_sha, "service changed during the smoke")
    return {
        "status": "pass", "service_sha256": binary_sha, "protocol": helper["PROTOCOL"],
        "workflow": ["relai_search:fixed_literal_grouped_context", "relai_read:search_returned_range"],
        "granted_regular_files": 1, "positive_tool_calls": 2, "same_stdio_process": True,
        "response_derived_read_range": [start, end], "search_lf_excerpt_utf8_bytes": len(expected_lf.encode()),
        "read_raw_crlf_utf8_bytes": len(expected_crlf), "full_file_digest_matched": True,
        "derived_utf16_line_start_end_exclusive": coordinates, "unselected_content_not_returned": True,
        "replies_before_stdin_close": replies, "clean_eof": True, "fixture_unchanged": True,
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
        print(f"Linux backend Search context workflow smoke failed: {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
