#!/usr/bin/env python3
"""Asset-free Linux smoke for a real four-step MCP read workflow over one stdio process."""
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

PATH_LABEL = "src/ledger.rs"
SYMBOL = "WorkflowRecord"
DECLARATION = f"pub struct {SYMBOL} {{"
PATTERN = "pub struct"
UNSELECTED_PATH = "src/unselected.rs"
SOURCE_MARKER = "SYNTHETIC_OUTSIDE_READ_RANGE"
UNSELECTED_MARKER = "SyntheticUnselectedNeighbor"
SOURCE = f"// {SOURCE_MARKER}\n\n{DECLARATION}\n    sequence: u32,\n}}\n".encode()
DECLARATION_LINE = 3


def run(service, expected_sha, helper, client_type):
    check, digest, snapshot = (helper[key] for key in ("check", "digest", "snapshot"))
    service_sha = digest(service)
    check(expected_sha is None or expected_sha == service_sha, "service SHA-256 mismatch")
    source_sha = hashlib.sha256(SOURCE).hexdigest()
    alias = "workflow-smoke"

    with tempfile.TemporaryDirectory(prefix="relai-backend-workflow-") as directory:
        root = Path(directory).resolve()
        dirs = {"HOME": "home", "TMPDIR": "tmp", "XDG_CONFIG_HOME": "config-dir",
                "XDG_DATA_HOME": "data-dir", "XDG_CACHE_HOME": "cache-dir",
                "XDG_STATE_HOME": "state-dir", "XDG_RUNTIME_DIR": "runtime"}
        env = {"PATH": "", "LC_ALL": "C"}
        for key, name in dirs.items():
            folder = root / name
            folder.mkdir(mode=0o700)
            env[key] = str(folder)
        project = root / "project"
        project.mkdir(mode=0o700)
        source, other = project / PATH_LABEL, project / UNSELECTED_PATH
        source.parent.mkdir(mode=0o700)
        source.write_bytes(SOURCE)
        other.write_bytes(f"pub struct {UNSELECTED_MARKER} {{}}\n".encode())
        source.chmod(0o600)
        other.chmod(0o600)
        config = root / "config.json"
        config.write_text(json.dumps({
            "version": 7, "stateDir": str(root / "private-service-state"),
            "telemetry": {"usageReportingEnabled": False, "diagnosticsEnabled": False, "endpoint": ""},
            "workspaces": {alias: {"path": str(project), "repoSlug": "fixtures/ordinary-mcp-workflow"}},
        }) + "\n", encoding="utf-8")
        config.chmod(0o600)
        env.update(REL_AI_MCP_READ_WORKSPACE=alias, REL_AI_MCP_READ_PATHS=json.dumps([PATH_LABEL]))
        before = snapshot(root)
        stage = []

        with subprocess.Popen([service, "--stdio", "--config", config], cwd=root, env=env,
                              stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE) as process:
            try:
                rpc = client_type(process, helper["frame"])
                discovery = rpc.request("server/discover", {})
                check(helper["PROTOCOL"] in discovery.get("supportedVersions", []), "ordinary protocol changed")
                tools = rpc.request("tools/list", {}).get("tools", [])
                expected_tools = {"relai_snapshot", "relai_search", "relai_read", "relai_inspect"}
                selected = {tool.get("name") for tool in tools
                            if tool.get("annotations", {}).get("readOnlyHint") is True}
                check(expected_tools.issubset(selected), "ordinary workflow tools are missing from the catalog")

                def call(name, args):
                    result = rpc.request("tools/call", {"name": name, "arguments": args})
                    data = result.get("structuredContent", {})
                    check(result.get("isError") is False and data.get("ok") is True
                          and data.get("workspace") == alias, f"{name} did not return ordinary workspace success")
                    serialized = json.dumps(result)
                    check(all(marker not in serialized for marker in (
                        SOURCE_MARKER, UNSELECTED_MARKER, UNSELECTED_PATH, "sequence: u32", str(root),
                    )), f"{name} disclosed an unselected label, out-of-range bytes or the fixture root")
                    stage.append(name)
                    return data

                inventory = call("relai_snapshot", {"workspace": alias, "includeFiles": True, "maxEntries": 8})
                check(inventory.get("files") == [PATH_LABEL] and inventory.get("fileCount") == 1
                      and inventory.get("grantedFiles") == 1 and inventory.get("checkedFiles") == 1
                      and inventory.get("coverage") == "explicitFileGrant" and inventory.get("truncated") is False,
                      "Snapshot did not return exactly one scoped ordinary file")

                search = call("relai_search", {
                    "workspace": inventory["workspace"], "pattern": PATTERN, "fixed": True,
                    "mode": "compact", "glob": inventory["files"][0], "maxResults": 4,
                })
                hits = search.get("matches", [])
                check(hits == [{"path": inventory["files"][0], "line": DECLARATION_LINE, "text": DECLARATION}]
                      and search.get("pattern") == PATTERN and search.get("matchCount") == 1
                      and search.get("coverage") == "explicitFileGrant" and search.get("scannedFiles") == 1
                      and search.get("truncated") is False,
                      "Search did not locate the exact declaration in the Snapshot file")
                hit = hits[0]

                read = call("relai_read", {
                    "workspace": search["workspace"], "paths": [hit["path"]],
                    "startLine": hit["line"], "endLine": hit["line"], "maxBytes": 1000, "guidanceMode": "none",
                })
                items = read.get("items", [])
                check(len(items) == read.get("requestedCount") == read.get("returnedCount") == 1
                      and read.get("skipped") == [], "Range read did not return one selected item")
                row = items[0]
                check(row.get("path") == hit["path"] and row.get("type") == "file"
                      and row.get("lineRange", {}).get("startLine") == row.get("lineRange", {}).get("endLine") == hit["line"]
                      and row.get("content") == hit["text"] + "\n"
                      and row.get("returnedBytes") == len((hit["text"] + "\n").encode())
                      and row.get("sha256") == source_sha and row.get("truncated") is False,
                      "Range read did not return the exact Search line and source digest")
                symbol_match = re.fullmatch(r"pub struct ([A-Za-z_][A-Za-z0-9_]*) \{\n", row["content"])
                check(symbol_match is not None, "Range read did not contain the expected Rust declaration shape")
                symbol = symbol_match.group(1)

                inspect = call("relai_inspect", {
                    "workspace": read["workspace"], "action": "symbol", "symbol": symbol, "maxResults": 1,
                })
                check(symbol == SYMBOL and inspect.get("symbol") == symbol and inspect.get("action") == "symbol"
                      and inspect.get("definitionCount") == 1
                      and inspect.get("coverage") == "explicitSingleRustFileGrant"
                      and inspect.get("syntaxOnly") is True and inspect.get("completeRepositoryEvidence") is False,
                      "Inspect did not return the derived symbol in syntax-only scope")
                check(inspect.get("definitions") == [{
                    "name": symbol, "qualifiedName": symbol, "kind": "struct", "path": row["path"],
                    "language": "rust", "test": False, "line": row["lineRange"]["startLine"], "column": 1,
                    "endLine": 5, "endColumn": 2, "sourceSha256": row["sha256"],
                }], "Inspect result did not match the file identity and location from the Read")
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
        "workflow": stage, "granted_regular_files": 1, "response_derived_transitions": 3,
        "same_stdio_process": True, "replies_before_stdin_close": replies, "clean_eof": True,
        "source_hash_continuity": True, "unselected_neighbor_not_returned": True, "fixture_unchanged": True,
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
        directory = Path(__file__).resolve().parent
        helper = runpy.run_path(str(directory / "backend-smoke.py"))
        client_type = runpy.run_path(str(directory / "backend-artifact-smoke.py"))["Client"]
        print(json.dumps(run(service, args.sha256, helper, client_type), sort_keys=True))
    except (ValueError, OSError, subprocess.SubprocessError, TypeError, AttributeError, KeyError) as exc:
        print(f"Linux backend workflow smoke failed: {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
