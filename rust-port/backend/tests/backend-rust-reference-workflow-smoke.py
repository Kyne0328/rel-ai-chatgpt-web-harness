#!/usr/bin/env python3
"""Asset-free Linux smoke for ordinary Rust References to Read line windows."""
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

ALIAS = "rust-reference-workflow-smoke"
SYMBOL = "adjust"
FILE = "src/workflow.rs"
NEIGHBOR = "src/unselected.rs"
NEIGHBOR_MARKER = "synthetic_unselected_neighbor"
OUTSIDE_MARKER = "SYNTHETIC_OUTSIDE_SELECTED_WINDOWS"
LINES = (
    f"// {OUTSIDE_MARKER}",
    f"pub fn {SYMBOL}() -> u8 {{ 7 }}",
    f"pub fn calls() -> u8 {{ /* 🐝 */ ({SYMBOL}() + {SYMBOL}()) }}",
    f"pub fn usages() {{ let first = (({SYMBOL})); let second = ({SYMBOL}); }}",
    "pub fn unrelated() {}",
)
SOURCE = ("\n".join(LINES) + "\n").encode("utf-8")


def utf16_units(text):
    return len(text.encode("utf-16-le")) // 2


def token_columns(line):
    matches = re.finditer(rf"\b{re.escape(SYMBOL)}\b", line)
    return [utf16_units(line[:match.start()]) + 1 for match in matches]


def reference_positions():
    positions = []
    for index, line in enumerate(LINES, 1):
        if line.startswith("pub fn calls"):
            classification, columns = "call", token_columns(line)
        elif line.startswith("pub fn usages"):
            classification, columns = "usage", token_columns(line)[::-1]
        else:
            continue
        for column in columns:
            positions.append({
                "path": FILE, "line": index, "column": column,
                "classification": classification, "language": "rust", "test": False,
            })
    return positions


def run(service, expected_sha, helper, client_type):
    check, digest, snapshot = (helper[k] for k in ("check", "digest", "snapshot"))
    service_sha = digest(service)
    check(expected_sha is None or expected_sha == service_sha, "service SHA-256 mismatch")
    file_sha = hashlib.sha256(SOURCE).hexdigest()
    declaration_line = next(i for i, line in enumerate(LINES, 1) if line.startswith(f"pub fn {SYMBOL}("))
    expected_items = reference_positions()

    with tempfile.TemporaryDirectory(prefix="relai-backend-rust-references-") as directory:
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
        selected, neighbor = project / FILE, project / NEIGHBOR
        selected.write_bytes(SOURCE)
        neighbor.write_bytes(f"pub fn {NEIGHBOR_MARKER}() {{}}\n".encode())
        selected.chmod(0o600)
        neighbor.chmod(0o600)
        config = root / "config.json"
        config.write_text(json.dumps({
            "version": 7, "stateDir": str(root / "private-service-state"),
            "telemetry": {"usageReportingEnabled": False, "diagnosticsEnabled": False, "endpoint": ""},
            "workspaces": {ALIAS: {"path": str(project), "repoSlug": "fixtures/rust-reference-workflow"}},
        }) + "\n", encoding="utf-8")
        config.chmod(0o600)
        env.update(REL_AI_MCP_READ_WORKSPACE=ALIAS, REL_AI_MCP_READ_PATHS=json.dumps([FILE]))
        before = snapshot(root)

        with subprocess.Popen([service, "--stdio", "--config", config], cwd=root, env=env,
                              stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE) as process:
            try:
                rpc = client_type(process, helper["frame"])
                discovery = rpc.request("server/discover", {})
                check(helper["PROTOCOL"] in discovery.get("supportedVersions", []), "ordinary protocol changed")
                tools = rpc.request("tools/list", {}).get("tools", [])
                inspections = [tool for tool in tools if tool.get("name") == "relai_inspect"]
                check(len(inspections) == 1 and "references" in inspections[0].get(
                    "inputSchema", {}).get("properties", {}).get("action", {}).get("enum", []),
                    "ordinary Rust References is missing from the catalog")

                def call(name, args):
                    result = rpc.request("tools/call", {"name": name, "arguments": args})
                    body = result.get("structuredContent", {})
                    check(result.get("isError") is False and body.get("ok") is True
                          and body.get("workspace") == ALIAS, f"{name} did not return ordinary local success")
                    output = json.dumps(result)
                    check(all(marker not in output for marker in (str(root), OUTSIDE_MARKER, NEIGHBOR, NEIGHBOR_MARKER)),
                          f"{name} exposed a different file, nonselected line or fixture root")
                    return body, output

                refs, raw = call("relai_inspect", {
                    "workspace": ALIAS, "action": "references", "symbol": SYMBOL, "maxResults": 8,
                })
                rows = refs.get("items", [])
                call_count = sum(row["classification"] == "call" for row in expected_items)
                check(refs.get("action") == "references" and refs.get("symbol") == SYMBOL
                      and refs.get("coverage") == "explicitSingleRustFileGrant" and refs.get("syntaxOnly") is True
                      and refs.get("semanticResolution") is False and refs.get("completeRepositoryEvidence") is False
                      and {"otherFiles", "repositoryIndex", "sourceExcerpts"}.issubset(refs.get("notInspected", []))
                      and refs.get("truncated") is False and refs.get("referenceCount") == refs.get("matchCount") == len(expected_items)
                      and refs.get("callCount") == call_count,
                      "References returned a different syntactic scope or count")
                check(rows == expected_items, "References positions, labels or order changed")
                check("let first" not in raw and "pub fn calls()" not in raw, "References included source excerpts")
                check(refs.get("definitions") == [{
                    "name": SYMBOL, "qualifiedName": SYMBOL, "kind": "function", "path": FILE, "line": declaration_line,
                    "column": 1, "endLine": declaration_line, "endColumn": utf16_units(LINES[declaration_line - 1]) + 1,
                    "language": "rust", "test": False, "sourceSha256": file_sha,
                }], "References declaration location or file digest changed")
                definition = refs["definitions"][0]

                # Derive and deduplicate exact one-line windows from the
                # earlier validated reference positions, retaining their order.
                targets = list(dict.fromkeys((row["path"], row["line"]) for row in rows))
                ranges = [{"path": path, "startLine": line, "endLine": line} for path, line in targets]
                read, _ = call("relai_read", {
                    "workspace": refs["workspace"], "ranges": ranges, "maxBytes": 1000, "guidanceMode": "none",
                })
                items = read.get("items", [])
                check(len(items) == read.get("requestedCount") == read.get("returnedCount") == len(ranges)
                      and read.get("skipped") == [], "Read did not return exactly the reference-derived windows")
                for item, (path, line) in zip(items, targets):
                    span = item.get("lineRange", {})
                    expected = LINES[line - 1] + "\n"
                    check(item.get("type") == "file" and item.get("path") == path == definition["path"]
                          and item.get("sha256") == definition["sourceSha256"]
                          and span.get("startLine") == span.get("endLine") == line
                          and item.get("content") == expected and item.get("returnedBytes") == len(expected.encode())
                          and item.get("truncated") is False, "a Read preview changed file identity, span or bytes")
                    content = item["content"].encode("utf-16-le")
                    token_bytes = len(SYMBOL.encode("utf-16-le"))
                    for row in (entry for entry in rows if (entry["path"], entry["line"]) == (path, line)):
                        offset = (row["column"] - 1) * 2
                        check(content[offset:offset + token_bytes].decode("utf-16-le") == SYMBOL,
                              "a returned reference column did not name the token in the read preview")
                        next_char = content[offset + token_bytes:offset + token_bytes + 2]
                        check((next_char == b"(\x00") is (row["classification"] == "call"),
                              "a returned syntactic call/usage classification did not match the selected preview")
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
        "workflow": ["relai_inspect:references", "relai_read:exact_reference_line_windows"],
        "granted_regular_files": 1, "same_stdio_process": True, "positive_tool_calls": 2,
        "call_positions": call_count, "usage_positions": len(rows) - call_count,
        "response_derived_line_windows": len(ranges), "utf16_columns_verified_against_read": True,
        "complete_file_digest_matched": True, "unselected_neighbor_not_returned": True,
        "replies_before_stdin_close": replies, "clean_eof": True, "fixture_unchanged": True,
    }


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("service", type=Path, help="path to the compiled Linux relai-service")
    p.add_argument("--sha256", help="optional expected SHA-256 of the service")
    args = p.parse_args()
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
        print(f"Linux backend Rust Reference workflow smoke failed: {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
