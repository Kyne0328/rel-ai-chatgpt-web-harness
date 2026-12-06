#!/usr/bin/env python3
"""Asset-free stdio smoke for ordinary .d.ts Symbol → exact declaration lines."""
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

WORKSPACE = "typescript-declaration-workflow-smoke"
LABEL = "types/receipts.d.ts"
NEIGHBOR = "types/unselected.d.ts"
SYMBOL = "WorkflowReceipt"
PREFIX = "/* 🦉🐝 */ export "
KEYWORD = "interface"
BODY_MARKER = "syntheticSelectedMember"
HIDDEN = ("SyntheticBeforeWindow", "SyntheticAfterWindow", NEIGHBOR, "SyntheticNeighborType")
LINES = (
    f"type {HIDDEN[0]} = string;",
    "",
    f"{PREFIX}{KEYWORD} {SYMBOL}<T> {{",
    f"    readonly {BODY_MARKER}?: T | null;",
    "    version: number;",
    "}",
    "",
    f"type {HIDDEN[1]} = boolean;",
)
SOURCE = ("\r\n".join(LINES) + "\r\n").encode()


def utf16_units(value):
    return len(value.encode("utf-16-le")) // 2


def run(service, expected_sha, helper, client_type):
    check, digest, snapshot = (helper[key] for key in ("check", "digest", "snapshot"))
    service_sha = digest(service)
    check(expected_sha is None or expected_sha == service_sha, "service SHA-256 mismatch")
    file_sha = hashlib.sha256(SOURCE).hexdigest()
    expected_first, expected_last = 3, 6
    first_column = utf16_units(PREFIX) + 1
    last_column = utf16_units(LINES[expected_last - 1]) + 1
    check(first_column != len(PREFIX) + 1 and first_column != len(PREFIX.encode()) + 1,
          "fixture prefix no longer distinguishes UTF-16 from code points and UTF-8")

    with tempfile.TemporaryDirectory(prefix="relai-dts-symbol-workflow-") as directory:
        root = Path(directory).resolve()
        dirs = {"HOME": "home", "TMPDIR": "tmp", "XDG_CONFIG_HOME": "config-dir",
                "XDG_DATA_HOME": "data-dir", "XDG_CACHE_HOME": "cache-dir",
                "XDG_STATE_HOME": "state-dir", "XDG_RUNTIME_DIR": "runtime"}
        env = {"PATH": "", "LC_ALL": "C"}
        for key, dirname in dirs.items():
            folder = root / dirname
            folder.mkdir(mode=0o700)
            env[key] = str(folder)
        project = root / "project"
        project.mkdir(mode=0o700)
        (project / "types").mkdir(mode=0o700)
        for label, data in ((LABEL, SOURCE), (NEIGHBOR, f"type {HIDDEN[3]} = number;\n".encode())):
            fixture = project / label
            fixture.write_bytes(data)
            fixture.chmod(0o600)
        config = root / "config.json"
        config.write_text(json.dumps({
            "version": 7, "stateDir": str(root / "private-service-state"),
            "telemetry": {"usageReportingEnabled": False, "diagnosticsEnabled": False, "endpoint": ""},
            "workspaces": {WORKSPACE: {"path": str(project), "repoSlug": "fixtures/typescript-declaration-workflow"}},
        }) + "\n", encoding="utf-8")
        config.chmod(0o600)
        env.update(REL_AI_MCP_READ_WORKSPACE=WORKSPACE, REL_AI_MCP_READ_PATHS=json.dumps([LABEL]))
        before = snapshot(root)

        with subprocess.Popen([service, "--stdio", "--config", config], cwd=root, env=env,
                              stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE) as child:
            try:
                rpc = client_type(child, helper["frame"])
                discover = rpc.request("server/discover", {})
                check(helper["PROTOCOL"] in discover.get("supportedVersions", []), "ordinary discovery changed")
                tools = rpc.request("tools/list", {}).get("tools", [])
                inspector = [t for t in tools if t.get("name") == "relai_inspect"]
                check(len(inspector) == 1 and inspector[0].get("inputSchema", {}).get("properties", {})
                      .get("action", {}).get("const") == "symbol"
                      and inspector[0].get("annotations", {}).get("readOnlyHint") is True
                      and any(t.get("name") == "relai_read" for t in tools)
                      and not any(t.get("name") == "relai_preview_typescript_declarations" for t in tools),
                      "the live ordinary declaration and Read surface changed")

                def call(name, arguments):
                    result = rpc.request("tools/call", {"name": name, "arguments": arguments})
                    body = result.get("structuredContent", {})
                    check(result.get("isError") is False and body.get("ok") is True and body.get("workspace") == WORKSPACE,
                          f"{name} did not return ordinary workspace success")
                    output = json.dumps(result, ensure_ascii=False)
                    check(all(marker not in output for marker in (*HIDDEN, str(root))),
                          f"{name} exposed unselected declaration data or fixture root")
                    return body, output

                located, raw = call("relai_inspect", {
                    "workspace": WORKSPACE, "action": "symbol", "symbol": SYMBOL, "maxResults": 1,
                })
                check(located.get("action") == "symbol" and located.get("symbol") == SYMBOL
                      and located.get("definitionCount") == 1
                      and located.get("coverage") == "explicitSingleTypeScriptDeclarationFileGrant"
                      and located.get("syntaxOnly") is True and located.get("completeRepositoryEvidence") is False
                      and {"sourceExcerpts", "typeResolution", "languageServers", "otherFiles"}.issubset(
                          located.get("notInspected", []))
                      and BODY_MARKER not in raw and PREFIX not in raw and LINES[expected_first - 1] not in raw,
                      "ordinary .d.ts Symbol changed its metadata-only projection or scope")
                rows = located.get("definitions", [])
                check(rows == [{
                    "name": SYMBOL, "qualifiedName": SYMBOL, "kind": KEYWORD, "path": LABEL,
                    "language": "typescript", "test": False, "line": expected_first, "column": first_column,
                    "endLine": expected_last, "endColumn": last_column, "sourceSha256": file_sha,
                }], "exact declaration span, UTF-16 columns or full source identity changed")
                row = rows[0]

                # Deliberately Read the full line window from the live span.
                # A whole-line read also keeps the prefix preceding the start column.
                read, _ = call("relai_read", {
                    "workspace": located["workspace"],
                    "ranges": [{"path": row["path"], "startLine": row["line"], "endLine": row["endLine"]}],
                    "maxBytes": 1000, "guidanceMode": "none",
                })
                items = read.get("items", [])
                check(len(items) == read.get("requestedCount") == read.get("returnedCount") == 1
                      and read.get("skipped", []) == [], "Read did not return only the selected declaration lines")
                item = items[0]
                expected = ("\r\n".join(LINES[expected_first - 1:expected_last]) + "\r\n").encode()
                count = len(SOURCE.split(b"\n"))
                check(item.get("type") == "file" and item.get("path") == row["path"]
                      and item.get("sha256") == row["sourceSha256"] and item.get("bytes") == len(SOURCE)
                      and item.get("lineCount") == count
                      and item.get("lineRange") == {"startLine": row["line"], "endLine": row["endLine"], "totalLines": count}
                      and item.get("content", "").encode() == expected and item.get("returnedBytes") == len(expected)
                      and item.get("truncated") is False, "Read changed the declaration lines, CRLF bytes or full digest")
                lines = item["content"].split("\r\n")
                start = (row["column"] - 1) * 2
                stop = (row["endColumn"] - 1) * 2
                heading = lines[0].encode("utf-16-le")
                ending = lines[-2].encode("utf-16-le")
                check(heading[start:].decode("utf-16-le") == f"{KEYWORD} {SYMBOL}<T> {{"
                      and len(ending) == stop and ending[:stop].decode("utf-16-le") == "}",
                      "reported UTF-16 span does not select the declaration in the exact returned lines")
                replies = rpc.index
                rpc.finish()
            finally:
                if child.poll() is None:
                    child.kill()
                    child.wait(timeout=8)
        check(snapshot(root) == before, "the disposable profile or fixture changed")

    check(digest(service) == service_sha, "service changed during the smoke")
    return {
        "status": "pass", "service_sha256": service_sha, "protocol": helper["PROTOCOL"],
        "workflow": ["relai_inspect:local_typescript_declaration_symbol", "relai_read:exact_declaration_lines"],
        "granted_regular_files": 1, "positive_tool_calls": 2, "same_stdio_process": True,
        "span_line_and_utf16_column": [row["line"], row["column"], row["endLine"], row["endColumn"]],
        "requested_line_range_from_response": [row["line"], row["endLine"]],
        "returned_exact_crlf_bytes": len(expected), "full_source_digest_matched": True,
        "symbol_metadata_only": True, "unselected_contents_not_returned": True,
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
        print(f"Linux backend TypeScript declaration workflow smoke failed: {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
