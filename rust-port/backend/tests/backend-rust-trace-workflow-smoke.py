#!/usr/bin/env python3
"""Asset-free ordinary Rust Trace → Read of definition and enclosing callers."""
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

WORKSPACE = "rust-trace-workflow-smoke"
LABEL = "src/trace_fixture.rs"
NEIGHBOR = "src/unselected.rs"
SYMBOL = "sample_unit"
CALLERS = ("morning_note", "evening_note")
USAGE_FUNCTION = "keep_label"
HEADER = f"pub fn {SYMBOL}() -> u8 {{"
HIDDEN = ("SYNTHETIC_PRECEDING", "SYNTHETIC_BETWEEN", "SYNTHETIC_TRAILING", NEIGHBOR, "SyntheticNeighbor")
DEFINITION_BODY = "    7"
LINES = (
    f"// {HIDDEN[0]}",
    HEADER,
    DEFINITION_BODY,
    "}",
    "",
    f"fn {CALLERS[0]}() {{",
    f"    /* 🐝 */ {SYMBOL}();",
    "}",
    f"// {HIDDEN[1]}",
    f"fn {CALLERS[1]}() {{",
    f"    /* 🦉🐙 */ {SYMBOL}();",
    "}",
    f"fn {USAGE_FUNCTION}() {{ let pointer = {SYMBOL}; }}",
    f"// {HIDDEN[2]}",
)
SOURCE = ("\r\n".join(LINES) + "\r\n").encode()


def u16_count(value):
    return len(value.encode("utf-16-le")) // 2


def run(service, expected_sha, helper, client_type):
    check, digest, snapshot = (helper[key] for key in ("check", "digest", "snapshot"))
    service_sha = digest(service)
    check(expected_sha is None or expected_sha == service_sha, "service SHA-256 mismatch")
    source_sha = hashlib.sha256(SOURCE).hexdigest()
    total_lines = len(SOURCE.split(b"\n"))
    definition_line = LINES.index(HEADER) + 1
    definition_end = definition_line + 2

    def point(index, classification):
        text = LINES[index - 1]
        pos = text.index(SYMBOL)
        return {"path": LABEL, "line": index, "column": u16_count(text[:pos]) + 1,
                "language": "rust", "test": False, "classification": classification}

    expected_calls = [point(i, "call") for i, text in enumerate(LINES, 1)
                      if text.startswith("    /*") and text.endswith(f"{SYMBOL}();")]
    usage_line = next(i for i, text in enumerate(LINES, 1) if text.startswith(f"fn {USAGE_FUNCTION}"))
    expected_group = [
        {"callLine": hit["line"], "callColumn": hit["column"], "function": name,
         "functionLine": LINES.index(f"fn {name}() {{") + 1}
        for hit, name in zip(expected_calls, CALLERS)
    ]

    with tempfile.TemporaryDirectory(prefix="relai-rust-trace-workflow-") as directory:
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
        (project / "src").mkdir(mode=0o700)
        for label, data in ((LABEL, SOURCE), (NEIGHBOR, f"struct {HIDDEN[-1]};\n".encode())):
            path = project / label
            path.write_bytes(data)
            path.chmod(0o600)
        config = root / "config.json"
        config.write_text(json.dumps({
            "version": 7, "stateDir": str(root / "private-service-state"),
            "telemetry": {"usageReportingEnabled": False, "diagnosticsEnabled": False, "endpoint": ""},
            "workspaces": {WORKSPACE: {"path": str(project), "repoSlug": "fixtures/rust-trace-workflow"}},
        }) + "\n", encoding="utf-8")
        config.chmod(0o600)
        env.update(REL_AI_MCP_READ_WORKSPACE=WORKSPACE, REL_AI_MCP_READ_PATHS=json.dumps([LABEL]))
        before = snapshot(root)

        with subprocess.Popen([service, "--stdio", "--config", config], cwd=root, env=env,
                              stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE) as child:
            try:
                rpc = client_type(child, helper["frame"])
                discovery = rpc.request("server/discover", {})
                check(helper["PROTOCOL"] in discovery.get("supportedVersions", []), "ordinary protocol changed")
                tools = rpc.request("tools/list", {}).get("tools", [])
                inspected = [t for t in tools if t.get("name") == "relai_inspect"]
                check(len(inspected) == 1 and "trace" in inspected[0].get("inputSchema", {}).get(
                    "properties", {}).get("action", {}).get("enum", []), "ordinary single-file Trace was not advertised")

                def call(name, arguments):
                    result = rpc.request("tools/call", {"name": name, "arguments": arguments})
                    body = result.get("structuredContent", {})
                    check(result.get("isError") is False and body.get("ok") is True and body.get("workspace") == WORKSPACE,
                          f"{name} did not return ordinary local workspace success")
                    raw = json.dumps(result, ensure_ascii=False)
                    check(all(marker not in raw for marker in (*HIDDEN, "let pointer", str(root))),
                          f"{name} returned unselected fixture source, label or absolute root")
                    return body, raw

                # Symbol selects the observation. Trace returns concrete call
                # anchors and enclosing-function positions, not a path input.
                trace, raw = call("relai_inspect", {"workspace": WORKSPACE, "action": "trace", "symbol": SYMBOL,
                                                    "maxDepth": 1, "maxResults": 8})
                check(trace.get("action") == "trace" and trace.get("symbol") == SYMBOL
                      and trace.get("coverage") == "explicitSingleRustFileGrant"
                      and trace.get("syntaxOnly") is True and trace.get("semanticResolution") is False
                      and trace.get("completeRepositoryEvidence") is False and trace.get("languageServerAttempted") is False
                      and {"otherFiles", "indirectImpact", "affectedTests"}.issubset(trace.get("notInspected", []))
                      and trace.get("truncated") is False and trace.get("relatedSymbolsTruncated") is False
                      and all(t not in raw for t in (HEADER, "/* 🐝 */", "/* 🦉🐙 */")),
                      "Trace changed its direct syntactic coverage or returned source")
                definitions = trace.get("definitions", [])
                check(definitions == [{
                    "name": SYMBOL, "qualifiedName": SYMBOL, "kind": "function", "path": LABEL, "language": "rust", "test": False,
                    "line": definition_line, "column": 1, "endLine": definition_end, "endColumn": 2,
                    "sourceSha256": source_sha,
                }] and trace.get("definitionPaths") == trace.get("recommendedReadOrder") == [LABEL],
                      "Trace changed the definition span or full file identity")
                definition = definitions[0]
                direct = trace.get("directCallers", [])
                enclosing = trace.get("sameFileCallerFunctions", [])
                check(len(expected_calls) == 2 and direct == expected_calls and enclosing == expected_group
                      and trace.get("summary") == {"definitions": 1, "directCalls": 2}
                      and trace.get("references") == expected_calls + [point(usage_line, "usage")],
                      "Trace confused direct foreign/usage locations or their enclosing functions")
                check(trace.get("relatedSymbols") == [{
                    "path": LABEL, "line": next(i for i, text in enumerate(LINES, 1) if text.startswith(f"fn {name}(")),
                    "name": name, "qualifiedName": name, "kind": "function", "reason": "same-definition-file",
                } for name in (*CALLERS, USAGE_FUNCTION)], "Trace changed the returned ordinary same-file peers")

                # Fetch the full definition plus each caller header through its
                # concrete call anchor. The usage-only body remains unread.
                selection = [{"path": definition["path"], "startLine": definition["line"], "endLine": definition["endLine"]}]
                for point_row, owner in zip(direct, enclosing):
                    selection.append({"path": point_row["path"], "startLine": owner["functionLine"],
                                      "endLine": point_row["line"]})
                read, _ = call("relai_read", {"workspace": trace["workspace"], "ranges": selection,
                                              "maxBytes": 1000, "guidanceMode": "none"})
                items = read.get("items", [])
                check(len(items) == read.get("requestedCount") == read.get("returnedCount") == len(selection) == 3
                      and read.get("skipped", []) == [], "Read did not return the exact trace-derived windows")
                lengths = []
                for i, (item, chosen) in enumerate(zip(items, selection)):
                    first, last = chosen["startLine"], chosen["endLine"]
                    exact = ("\r\n".join(LINES[first - 1:last]) + "\r\n").encode()
                    check(item.get("type") == "file" and item.get("path") == chosen["path"]
                          and item.get("sha256") == definition["sourceSha256"] and item.get("bytes") == len(SOURCE)
                          and item.get("lineCount") == total_lines
                          and item.get("lineRange") == {"startLine": first, "endLine": last, "totalLines": total_lines}
                          and item.get("content", "").encode() == exact and item.get("returnedBytes") == len(exact)
                          and item.get("truncated") is False, "Read changed a traced window, raw CRLF bytes or complete digest")
                    lengths.append(len(exact))
                    if i == 0:
                        continue
                    caller, owner = direct[i - 1], enclosing[i - 1]
                    body = item["content"].split("\r\n")
                    column = caller["column"] - 1
                    bytes_at_call = body[caller["line"] - first].encode("utf-16-le")
                    check(body[0] == f"fn {owner['function']}() {{"
                          and bytes_at_call[2 * column:].decode("utf-16-le") == f"{SYMBOL}();"
                          and column != body[caller["line"] - first].index(SYMBOL),
                          "Trace's caller identity or UTF-16 call anchor did not point into the returned window")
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
        "workflow": ["relai_inspect:single_file_rust_trace", "relai_read:definition_and_enclosing_caller_lines"],
        "granted_regular_files": 1, "positive_tool_calls": 2, "same_stdio_process": True,
        "trace_direct_caller_anchors_checked": len(direct), "enclosing_functions_checked": len(enclosing),
        "read_ranges_from_trace": [[item["startLine"], item["endLine"]] for item in selection],
        "returned_exact_crlf_bytes_by_range": lengths, "utf16_call_anchors_verified": True,
        "complete_source_digest_matched": True, "unselected_contents_not_returned": True,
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
        print(f"Linux backend Rust Trace workflow smoke failed: {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
