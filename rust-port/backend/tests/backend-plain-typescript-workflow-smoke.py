#!/usr/bin/env python3
"""Asset-free ordinary .ts interface/type Symbol → two exact Read windows."""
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

WORKSPACE = "plain-typescript-workflow-smoke"
LABEL = "src/workflow.ts"
NEIGHBOR = "src/unselected.ts"
INTERFACE = "WorkflowReceipt"
ALIAS = "WorkflowState"
PREFIX_INTERFACE = "/* α 🐝 */ export "
PREFIX_ALIAS = "/* β 🧭🐙 */ export "
INTERFACE_HEAD = f"interface {INTERFACE}<T> {{"
ALIAS_HEAD = f"type {ALIAS}<T> ="
ALIAS_END = "    T | 'fixture-café-🦉';"
MEMBER = "syntheticSelectedField"
OUTSIDE = ("SYNTHETIC_BEFORE", "SYNTHETIC_BETWEEN", "SYNTHETIC_AFTER", NEIGHBOR, "SyntheticNeighborAlias")
LINES = (
    f"// {OUTSIDE[0]}",
    PREFIX_INTERFACE + INTERFACE_HEAD,
    f"    readonly {MEMBER}?: T | null;",
    "}",
    f"// {OUTSIDE[1]}",
    PREFIX_ALIAS + ALIAS_HEAD,
    ALIAS_END,
    f"// {OUTSIDE[2]}",
)
SOURCE = ("\r\n".join(LINES) + "\r\n").encode()


def utf16_units(value):
    return len(value.encode("utf-16-le")) // 2


def run(service, expected_sha, helper, client_type):
    check, digest, snapshot = (helper[key] for key in ("check", "digest", "snapshot"))
    service_sha = digest(service)
    check(expected_sha is None or expected_sha == service_sha, "service SHA-256 mismatch")
    check(LABEL.endswith(".ts") and not LABEL.endswith(".d.ts"), "fixture is not an ordinary .ts source")
    file_sha = hashlib.sha256(SOURCE).hexdigest()
    fixtures = (
        (INTERFACE, "interface", PREFIX_INTERFACE, INTERFACE_HEAD, "}", 2, 4),
        (ALIAS, "type", PREFIX_ALIAS, ALIAS_HEAD, ALIAS_END, 6, 7),
    )

    with tempfile.TemporaryDirectory(prefix="relai-plain-ts-workflow-") as directory:
        root = Path(directory).resolve()
        dirs = {"HOME": "home", "TMPDIR": "tmp", "XDG_CONFIG_HOME": "config-dir",
                "XDG_DATA_HOME": "data-dir", "XDG_CACHE_HOME": "cache-dir",
                "XDG_STATE_HOME": "state-dir", "XDG_RUNTIME_DIR": "runtime"}
        env = {"PATH": "", "LC_ALL": "C"}
        for key, dirname in dirs.items():
            d = root / dirname
            d.mkdir(mode=0o700)
            env[key] = str(d)
        project = root / "project"
        project.mkdir(mode=0o700)
        (project / "src").mkdir(mode=0o700)
        for label, data in ((LABEL, SOURCE), (NEIGHBOR, f"type {OUTSIDE[-1]} = number;\n".encode())):
            p = project / label
            p.write_bytes(data)
            p.chmod(0o600)
        config = root / "config.json"
        config.write_text(json.dumps({
            "version": 7, "stateDir": str(root / "private-service-state"),
            "telemetry": {"usageReportingEnabled": False, "diagnosticsEnabled": False, "endpoint": ""},
            "workspaces": {WORKSPACE: {"path": str(project), "repoSlug": "fixtures/plain-typescript-workflow"}},
        }) + "\n", encoding="utf-8")
        config.chmod(0o600)
        env.update(REL_AI_MCP_READ_WORKSPACE=WORKSPACE, REL_AI_MCP_READ_PATHS=json.dumps([LABEL]))
        before = snapshot(root)

        with subprocess.Popen([service, "--stdio", "--config", config], cwd=root, env=env,
                              stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE) as child:
            try:
                rpc = client_type(child, helper["frame"])
                discovery = rpc.request("server/discover", {})
                check(helper["PROTOCOL"] in discovery.get("supportedVersions", []), "modern stdio discovery changed")
                tools = rpc.request("tools/list", {}).get("tools", [])
                inspect_tools = [t for t in tools if t.get("name") == "relai_inspect"]
                check(len(inspect_tools) == 1 and inspect_tools[0].get("annotations", {}).get("readOnlyHint") is True
                      and inspect_tools[0].get("inputSchema", {}).get("properties", {}).get("action", {}).get("const") == "symbol"
                      and "TypeScript .ts file" in inspect_tools[0].get("description", "")
                      and any(t.get("name") == "relai_read" for t in tools)
                      and not any(t.get("name") == "relai_preview_typescript_declarations" for t in tools),
                      "ordinary plain-TypeScript metadata surface changed")

                def call(name, args):
                    result = rpc.request("tools/call", {"name": name, "arguments": args})
                    body = result.get("structuredContent", {})
                    check(result.get("isError") is False and body.get("ok") is True
                          and body.get("workspace") == WORKSPACE, f"{name} did not return ordinary workspace success")
                    raw = json.dumps(result, ensure_ascii=False)
                    check(all(value not in raw for value in (*OUTSIDE, str(root))),
                          f"{name} disclosed a label, text or location outside the selected lines")
                    return body, raw

                declarations = []
                for symbol, kind, prefix, heading, ending, first, last in fixtures:
                    inspect, raw = call("relai_inspect", {
                        "workspace": WORKSPACE, "action": "symbol", "symbol": symbol, "maxResults": 1,
                    })
                    check(inspect.get("action") == "symbol" and inspect.get("symbol") == symbol
                          and inspect.get("definitionCount") == 1
                          and inspect.get("coverage") == "explicitSingleTypeScriptDeclarationFileGrant"
                          and inspect.get("syntaxOnly") is True and inspect.get("completeRepositoryEvidence") is False
                          and {"sourceExcerpts", "typeResolution", "languageServers", "otherFiles"}.issubset(
                              inspect.get("notInspected", []))
                          and all(s not in raw for s in (PREFIX_INTERFACE, PREFIX_ALIAS, MEMBER, ALIAS_END, heading)),
                          "Inspect changed its metadata-only scope or leaked declaration contents")
                    other = ALIAS if symbol == INTERFACE else INTERFACE
                    check(other not in raw, "Inspect returned a different declaration from the same synthetic file")
                    column, end_column = utf16_units(prefix) + 1, utf16_units(ending) + 1
                    check(column != len(prefix) + 1 and column != len(prefix.encode()) + 1,
                          "the prefix no longer distinguishes UTF-16 coordinates")
                    rows = inspect.get("definitions", [])
                    check(rows == [{
                        "name": symbol, "qualifiedName": symbol, "kind": kind, "path": LABEL, "language": "typescript",
                        "test": False, "line": first, "column": column, "endLine": last, "endColumn": end_column,
                        "sourceSha256": file_sha,
                    }], "ordinary .ts symbol span or source identity changed")
                    declarations.append(rows[0])

                # Request both distinct, response-derived windows in one normal Read.
                selection = [{"path": r["path"], "startLine": r["line"], "endLine": r["endLine"]} for r in declarations]
                read, _ = call("relai_read", {
                    "workspace": inspect["workspace"], "ranges": selection, "maxBytes": 1000, "guidanceMode": "none",
                })
                items = read.get("items", [])
                check(len(items) == read.get("requestedCount") == read.get("returnedCount") == len(declarations)
                      and read.get("skipped", []) == [], "Read did not return both requested declaration windows")
                lengths = []
                total_lines = len(SOURCE.split(b"\n"))
                for item, row, (_, _, _, heading, ending, first, last) in zip(items, declarations, fixtures):
                    expected = ("\r\n".join(LINES[first - 1:last]) + "\r\n").encode()
                    check(item.get("type") == "file" and item.get("path") == row["path"]
                          and item.get("sha256") == row["sourceSha256"] and item.get("bytes") == len(SOURCE)
                          and item.get("lineCount") == total_lines
                          and item.get("lineRange") == {"startLine": first, "endLine": last, "totalLines": total_lines}
                          and item.get("content", "").encode() == expected and item.get("returnedBytes") == len(expected)
                          and item.get("truncated") is False, "Read changed the CRLF bytes, range or full source digest")
                    raw_lines = item["content"].split("\r\n")
                    begin, end = (row["column"] - 1) * 2, (row["endColumn"] - 1) * 2
                    left, right = raw_lines[0].encode("utf-16-le"), raw_lines[-2].encode("utf-16-le")
                    check(left[begin:].decode("utf-16-le") == heading and len(right) == end
                          and right[:end].decode("utf-16-le") == ending and raw_lines[-1] == "",
                          "UTF-16 span did not select the submitted declaration text")
                    lengths.append(len(expected))
                replies = rpc.index
                rpc.finish()
            finally:
                if child.poll() is None:
                    child.kill()
                    child.wait(timeout=8)
        check(snapshot(root) == before, "the fixture or disposable profile changed")

    check(digest(service) == service_sha, "service changed during the smoke")
    return {
        "status": "pass", "service_sha256": service_sha, "protocol": helper["PROTOCOL"],
        "workflow": ["relai_inspect:plain_ts_interface", "relai_inspect:plain_ts_type_alias", "relai_read:exact_windows"],
        "granted_regular_files": 1, "positive_tool_calls": 3, "same_stdio_process": True,
        "syntax_only_metadata": True,
        "spans_line_utf16": [[r["line"], r["column"], r["endLine"], r["endColumn"]] for r in declarations],
        "response_derived_line_ranges": [[r["startLine"], r["endLine"]] for r in selection],
        "returned_exact_crlf_bytes_by_range": lengths, "full_source_digest_matched": True,
        "unselected_content_not_returned": True, "replies_before_stdin_close": replies,
        "clean_eof": True, "fixture_unchanged": True,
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
        print(f"Linux backend plain-TypeScript workflow smoke failed: {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
