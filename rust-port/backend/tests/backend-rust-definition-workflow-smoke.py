#!/usr/bin/env python3
"""Asset-free Linux smoke for a spaced Rust Definition to an exact Read."""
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

WORKSPACE = "rust-definition-workflow-smoke"
ROOT_FILE = "src/lib.rs"
TARGET_FILE = "src/pricing.rs"
NEIGHBOR = "src/untouched.rs"
SYMBOL = "quote"
QUALIFIED = "crate\t::\tpricing :: \tquote"
ANCHOR_PREFIX = "fn caller() -> u8 { /* 🐝 SYNTHETIC_CALLER_ONLY */ " + QUALIFIED.rsplit(SYMBOL, 1)[0]
ANCHOR_LINE = ANCHOR_PREFIX + SYMBOL + "() }"
ROOT_BYTES = ("mod pricing;\r\n" + ANCHOR_LINE + "\r\n").encode()
TARGET_HEADER = "pub fn " + SYMBOL + "() -> u8 {"
TARGET_LINES = ("// SYNTHETIC_TARGET_COMMENT", TARGET_HEADER, "    42 // SYNTHETIC_TARGET_BODY", "}")
TARGET_BYTES = ("\r\n".join(TARGET_LINES) + "\r\n").encode()
NEIGHBOR_BYTES = b"const SYNTHETIC_UNSELECTED_NEIGHBOR: u8 = 7;\r\n"


def utf16_units(text):
    return len(text.encode("utf-16-le")) // 2


def run(service, expected_sha, helper, client_type):
    check, digest, snapshot = (helper[key] for key in ("check", "digest", "snapshot"))
    service_sha = digest(service)
    check(expected_sha is None or expected_sha == service_sha, "service SHA-256 mismatch")
    target_sha = hashlib.sha256(TARGET_BYTES).hexdigest()
    anchor_line = 2
    anchor_column = utf16_units(ANCHOR_PREFIX) + 1
    check(anchor_column != len(ANCHOR_PREFIX) + 1, "fixture no longer distinguishes UTF-16 from code points")

    with tempfile.TemporaryDirectory(prefix="relai-rust-definition-workflow-") as directory:
        root = Path(directory).resolve()
        dirs = {"HOME": "home", "TMPDIR": "tmp", "XDG_CONFIG_HOME": "config-dir",
                "XDG_DATA_HOME": "data-dir", "XDG_CACHE_HOME": "cache-dir",
                "XDG_STATE_HOME": "state-dir", "XDG_RUNTIME_DIR": "runtime"}
        env = {"PATH": "", "LC_ALL": "C"}
        for name, dirname in dirs.items():
            folder = root / dirname
            folder.mkdir(mode=0o700)
            env[name] = str(folder)
        project = root / "project"
        project.mkdir(mode=0o700)
        (project / "src").mkdir(mode=0o700)
        for path, data in ((ROOT_FILE, ROOT_BYTES), (TARGET_FILE, TARGET_BYTES), (NEIGHBOR, NEIGHBOR_BYTES)):
            fixture = project / path
            fixture.write_bytes(data)
            fixture.chmod(0o600)
        config = root / "config.json"
        config.write_text(json.dumps({
            "version": 7, "stateDir": str(root / "private-service-state"),
            "telemetry": {"usageReportingEnabled": False, "diagnosticsEnabled": False, "endpoint": ""},
            "workspaces": {WORKSPACE: {"path": str(project), "repoSlug": "fixtures/rust-definition-workflow"}},
        }) + "\n", encoding="utf-8")
        config.chmod(0o600)
        env.update(REL_AI_MCP_READ_WORKSPACE=WORKSPACE, REL_AI_MCP_READ_PATHS=json.dumps([ROOT_FILE, TARGET_FILE]))
        before = snapshot(root)

        with subprocess.Popen([service, "--stdio", "--config", config], cwd=root, env=env,
                              stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE) as process:
            try:
                rpc = client_type(process, helper["frame"])
                discovery = rpc.request("server/discover", {})
                check(helper["PROTOCOL"] in discovery.get("supportedVersions", []), "ordinary protocol changed")
                tools = rpc.request("tools/list", {}).get("tools", [])
                inspection = [tool for tool in tools if tool.get("name") == "relai_inspect"]
                check(len(inspection) == 1 and "definition" in inspection[0].get(
                    "inputSchema", {}).get("properties", {}).get("action", {}).get("enum", []),
                    "ordinary Definition is missing from the catalog")

                def call(name, arguments):
                    result = rpc.request("tools/call", {"name": name, "arguments": arguments})
                    body = result.get("structuredContent", {})
                    check(result.get("isError") is False and body.get("ok") is True
                          and body.get("workspace") == WORKSPACE, f"{name} did not return ordinary local success")
                    private = (str(root), "SYNTHETIC_CALLER_ONLY", "SYNTHETIC_TARGET_COMMENT",
                               "SYNTHETIC_TARGET_BODY", NEIGHBOR, "SYNTHETIC_UNSELECTED_NEIGHBOR")
                    output = json.dumps(result, ensure_ascii=False)
                    check(all(value not in output for value in private),
                          f"{name} disclosed an unselected body, file, or fixture root")
                    return body, output

                definition, raw = call("relai_inspect", {
                    "workspace": WORKSPACE, "action": "definition", "symbol": SYMBOL, "path": ROOT_FILE,
                    "line": anchor_line, "column": anchor_column,
                })
                check(definition.get("action") == "definition" and definition.get("symbol") == SYMBOL
                      and definition.get("definitionCount") == 1
                      and definition.get("coverage") == "explicitQualifiedRustSiblingFileGrant"
                      and definition.get("syntaxOnly") is True and definition.get("semanticResolution") is False
                      and definition.get("completeRepositoryEvidence") is False
                      and definition.get("languageServerAttempted") is False,
                      "Definition changed syntactic scope or count")
                check(definition.get("anchor") == {
                    "path": ROOT_FILE, "line": anchor_line, "column": anchor_column, "classification": "usage",
                } and TARGET_HEADER not in raw, "Definition anchor or metadata-only behavior changed")
                defs = definition.get("definitions", [])
                check(len(defs) == 1, "Definition did not return one target")
                target = defs[0]
                check({key: target.get(key) for key in (
                    "path", "name", "qualifiedName", "kind", "language", "test",
                    "line", "column", "endLine", "endColumn", "sourceSha256",
                )} == {
                    "path": TARGET_FILE, "name": SYMBOL, "qualifiedName": SYMBOL, "kind": "function",
                    "language": "rust", "test": False, "line": TARGET_LINES.index(TARGET_HEADER) + 1,
                    "column": 1, "endLine": len(TARGET_LINES), "endColumn": utf16_units(TARGET_LINES[-1]) + 1,
                    "sourceSha256": target_sha,
                }, "Definition target identity, complete digest, or full span changed")

                # Use the returned target, not the caller or the full declaration body.
                line = target["line"]
                read, raw = call("relai_read", {
                    "workspace": definition["workspace"], "paths": [target["path"]], "startLine": line,
                    "endLine": line, "maxBytes": 1000, "guidanceMode": "none",
                })
                rows = read.get("items", [])
                check(len(rows) == read.get("requestedCount") == read.get("returnedCount") == 1
                      and read.get("skipped", []) == [], "Read did not return exactly one response-derived line")
                item = rows[0]
                span = item.get("lineRange", {})
                expected = (TARGET_HEADER + "\r\n").encode()
                check(item.get("type") == "file" and item.get("path") == target["path"]
                      and item.get("sha256") == target["sourceSha256"] and item.get("bytes") == len(TARGET_BYTES)
                      and item.get("lineCount") == span.get("totalLines") == len(TARGET_BYTES.split(b"\n"))
                      and span.get("startLine") == span.get("endLine") == line
                      and item.get("content", "").encode() == expected
                      and item.get("returnedBytes") == len(expected) and item.get("truncated") is False
                      and ROOT_FILE not in raw, "Read changed the target path, exact CRLF bytes, range, or digest")
                replies = rpc.index
                rpc.finish()
            finally:
                if process.poll() is None:
                    process.kill()
                    process.wait(timeout=8)
        check(snapshot(root) == before, "the disposable profile, workspace or config changed")

    check(digest(service) == service_sha, "service changed during the smoke")
    return {
        "status": "pass", "service_sha256": service_sha, "protocol": helper["PROTOCOL"],
        "workflow": ["relai_inspect:spaced_rust_definition", "relai_read:definition_header"],
        "granted_regular_files": 2, "same_stdio_process": True, "positive_tool_calls": 2,
        "utf16_anchor_column": anchor_column, "definition_span_verified": True,
        "response_derived_target_and_range": True, "returned_crlf_header_bytes": len(expected),
        "complete_file_digest_matched": True, "unselected_bodies_not_returned": True,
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
        print(f"Linux backend Rust Definition workflow smoke failed: {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
