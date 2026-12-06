#!/usr/bin/env python3
"""Asset-free ordinary Rust pub(crate) Hover → exact declaration-line Read."""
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

WORKSPACE = "rust-crate-hover-workflow-smoke"
LABEL = "src/hover_fixture.rs"
NEIGHBOR = "src/unselected.rs"
SYMBOL = "record_note"
PREFIX = "/* SYNTHETIC_DEFINITION_PREFIX 🦉 */ "
RETURN_TYPE = "&'static str"
SIGNATURE = f"pub(crate) fn {SYMBOL}() -> {RETURN_TYPE}"
BODY = "SYNTHETIC_DECLARATION_BODY café 🧭"
DECLARATION = f'pub(crate) fn {SYMBOL} ( ) -> {RETURN_TYPE} {{ "{BODY}" }}'
CALLER = "fn caller() -> &'static str { /* SYNTHETIC_UNSELECTED_CALL 🐙🐝 */ "
OUTSIDE = ("SYNTHETIC_BEFORE", "SYNTHETIC_AFTER", "SYNTHETIC_UNSELECTED_CALL", NEIGHBOR, "SyntheticUnselected")
LINES = (f"// {OUTSIDE[0]}", "", PREFIX + DECLARATION, "", CALLER + SYMBOL + "() }", f"// {OUTSIDE[1]}")
SOURCE = ("\r\n".join(LINES) + "\r\n").encode()


def u16_count(value):
    return len(value.encode("utf-16-le")) // 2


def run(service, expected_sha, helper, client_type):
    check, digest, snapshot = (helper[key] for key in ("check", "digest", "snapshot"))
    service_sha = digest(service)
    check(expected_sha is None or expected_sha == service_sha, "service SHA-256 mismatch")
    source_sha = hashlib.sha256(SOURCE).hexdigest()
    definition_line = LINES.index(PREFIX + DECLARATION) + 1
    call_line = next(i for i, text in enumerate(LINES, 1) if text.startswith(CALLER))
    start_column = u16_count(PREFIX) + 1
    end_column = u16_count(PREFIX + DECLARATION) + 1
    call_column = u16_count(CALLER) + 1
    check(all(n != len(s) + 1 and n != len(s.encode()) + 1
              for n, s in ((start_column, PREFIX), (end_column, PREFIX + DECLARATION), (call_column, CALLER))),
          "the fixture no longer distinguishes UTF-16 anchor and span coordinates")

    with tempfile.TemporaryDirectory(prefix="relai-rust-crate-hover-workflow-") as directory:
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
        for label, data in ((LABEL, SOURCE), (NEIGHBOR, f"struct {OUTSIDE[-1]};\n".encode())):
            path = project / label
            path.write_bytes(data)
            path.chmod(0o600)
        config = root / "config.json"
        config.write_text(json.dumps({
            "version": 7, "stateDir": str(root / "private-service-state"),
            "telemetry": {"usageReportingEnabled": False, "diagnosticsEnabled": False, "endpoint": ""},
            "workspaces": {WORKSPACE: {"path": str(project), "repoSlug": "fixtures/rust-crate-hover-workflow"}},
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
                hover_tool = [tool for tool in tools if tool.get("name") == "relai_inspect"]
                check(len(hover_tool) == 1 and "hover" in hover_tool[0].get("inputSchema", {}).get(
                    "properties", {}).get("action", {}).get("enum", []), "ordinary Hover was not advertised")

                def call(name, arguments):
                    result = rpc.request("tools/call", {"name": name, "arguments": arguments})
                    body = result.get("structuredContent", {})
                    check(result.get("isError") is False and body.get("ok") is True
                          and body.get("workspace") == WORKSPACE, f"{name} did not return local workspace success")
                    raw = json.dumps(result, ensure_ascii=False)
                    check(all(marker not in raw for marker in (*OUTSIDE, str(root))),
                          f"{name} exposed an unselected label, source or fixture root")
                    return body, result, raw

                hover, wire, raw = call("relai_inspect", {
                    "workspace": WORKSPACE, "action": "hover", "symbol": SYMBOL, "path": LABEL,
                    "line": call_line, "column": call_column,
                })
                check(hover.get("action") == "hover" and hover.get("symbol") == SYMBOL
                      and hover.get("definitionCount") == 1 and hover.get("fallbackResultKind") == "symbol"
                      and hover.get("coverage") == "explicitSingleRustFileGrant"
                      and hover.get("syntaxOnly") is True and hover.get("semanticResolution") is False
                      and hover.get("completeRepositoryEvidence") is False and hover.get("languageServerAttempted") is False
                      and hover.get("anchor") == {"path": LABEL, "line": call_line, "column": call_column,
                                                  "classification": "call"},
                      "Hover changed the ordinary anchor or syntax-only scope")
                check(hover.get("structuralHover") == {
                    "signature": SIGNATURE, "visibility": "crate", "explicitReturnType": RETURN_TYPE, "parameterCount": 0,
                } and wire.get("content", [{}])[0].get("text", "").startswith(SIGNATURE + "\n")
                    and "hover" not in hover and all(text not in raw for text in (PREFIX, DECLARATION, BODY)),
                      "Hover did not retain the normalized signature without a source preview")
                definitions = hover.get("definitions", [])
                check(definitions == [{
                    "name": SYMBOL, "qualifiedName": SYMBOL, "kind": "function", "path": LABEL,
                    "language": "rust", "test": False, "line": definition_line, "column": start_column,
                    "endLine": definition_line, "endColumn": end_column, "sourceSha256": source_sha,
                }], "reported Hover definition span or complete digest changed")
                target = definitions[0]

                # Read only the declaration's physical line, not the caller or
                # surrounding context. Raw spacing is intentional and differs from Hover.
                read, _, _ = call("relai_read", {
                    "workspace": hover["workspace"], "ranges": [{"path": target["path"], "startLine": target["line"],
                                                                "endLine": target["endLine"]}],
                    "maxBytes": 1000, "guidanceMode": "none",
                })
                items = read.get("items", [])
                check(len(items) == read.get("requestedCount") == read.get("returnedCount") == 1
                      and read.get("skipped", []) == [], "Read did not return only the Hover-derived line")
                item = items[0]
                expected = (PREFIX + DECLARATION + "\r\n").encode()
                count = len(SOURCE.split(b"\n"))
                check(item.get("type") == "file" and item.get("path") == target["path"]
                      and item.get("sha256") == target["sourceSha256"] and item.get("bytes") == len(SOURCE)
                      and item.get("lineCount") == count and item.get("truncated") is False
                      and item.get("lineRange") == {"startLine": target["line"], "endLine": target["endLine"],
                                                    "totalLines": count}
                      and item.get("content", "").encode() == expected and item.get("returnedBytes") == len(expected),
                      "Read changed the exact CRLF declaration bytes, selected line or complete digest")
                encoded = item["content"].encode("utf-16-le")
                begin, end = 2 * (target["column"] - 1), 2 * (target["endColumn"] - 1)
                check(encoded[begin:end].decode("utf-16-le") == DECLARATION
                      and encoded[end:].decode("utf-16-le") == "\r\n",
                      "Hover UTF-16 endpoints do not select the entire declaration in the exact Read")
                replies = rpc.index
                rpc.finish()
            finally:
                if child.poll() is None:
                    child.kill()
                    child.wait(timeout=8)
        check(snapshot(root) == before, "the disposable fixture or profile changed")

    check(digest(service) == service_sha, "service changed during the smoke")
    return {
        "status": "pass", "service_sha256": service_sha, "protocol": helper["PROTOCOL"],
        "workflow": ["relai_inspect:crate_visible_structural_hover", "relai_read:exact_definition_line"],
        "granted_regular_files": 1, "positive_tool_calls": 2, "same_stdio_process": True,
        "call_anchor_line_and_utf16_column": [call_line, call_column],
        "response_span_line_and_utf16_columns": [target["line"], target["column"], target["endLine"], target["endColumn"]],
        "normalized_signature_no_source": True, "returned_exact_crlf_bytes": len(expected),
        "complete_source_digest_matched": True, "unselected_content_not_returned": True,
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
        print(f"Linux backend crate-visible Rust Hover workflow smoke failed: {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
