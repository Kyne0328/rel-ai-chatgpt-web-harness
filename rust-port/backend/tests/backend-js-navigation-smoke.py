#!/usr/bin/env python3
"""Asset-free Linux MCP smoke for ordinary exact-sibling JavaScript navigation."""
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

ALIAS = "js-navigation-smoke"
SYMBOL = "subtotal"
EXPORTER = "src/model.js"
IMPORTER = "src/consumer.test.js"
UNSELECTED = "src/untouched.js"
EXPORT_LINE = f"export function {SYMBOL}(amount) {{"
IMPORT_LINE = f"import {{ {SYMBOL} }} from './model.js';"
EXPORT_BODY_MARK = "synthetic_export_body_not_in_range"
IMPORT_BODY_MARK = "synthetic_import_body_not_in_range"
UNSELECTED_BODY_MARK = "synthetic_unselected_neighbor"
SOURCES = {
    EXPORTER: f'{EXPORT_LINE}\n    const {EXPORT_BODY_MARK} = amount;\n    return {EXPORT_BODY_MARK};\n}}\n',
    IMPORTER: f'{IMPORT_LINE}\nconst {IMPORT_BODY_MARK} = {SYMBOL}(3);\n',
    UNSELECTED: f'const {UNSELECTED_BODY_MARK} = 0;\n',
}


def run(service, expected_sha, helper, client_type):
    check, digest, snapshot = (helper[k] for k in ("check", "digest", "snapshot"))
    service_sha = digest(service)
    check(expected_sha is None or expected_sha == service_sha, "service SHA-256 mismatch")
    known_hashes = {label: hashlib.sha256(SOURCES[label].encode()).hexdigest() for label in (EXPORTER, IMPORTER)}

    with tempfile.TemporaryDirectory(prefix="relai-backend-js-navigation-") as directory:
        root = Path(directory).resolve()
        dirs = {"HOME": "home", "TMPDIR": "tmp", "XDG_CONFIG_HOME": "config-dir",
                "XDG_DATA_HOME": "data-dir", "XDG_CACHE_HOME": "cache-dir",
                "XDG_STATE_HOME": "state-dir", "XDG_RUNTIME_DIR": "runtime"}
        env = {"PATH": "", "LC_ALL": "C"}
        for key, dirname in dirs.items():
            local = root / dirname
            local.mkdir(mode=0o700)
            env[key] = str(local)
        project = root / "project"
        project.mkdir(mode=0o700)
        (project / "src").mkdir(mode=0o700)
        for label, content in SOURCES.items():
            file = project / label
            file.write_bytes(content.encode())
            file.chmod(0o600)
        config = root / "config.json"
        config.write_text(json.dumps({
            "version": 7, "stateDir": str(root / "private-service-state"),
            "telemetry": {"usageReportingEnabled": False, "diagnosticsEnabled": False, "endpoint": ""},
            "workspaces": {ALIAS: {"path": str(project), "repoSlug": "fixtures/js-navigation"}},
        }) + "\n", encoding="utf-8")
        config.chmod(0o600)
        env.update(REL_AI_MCP_READ_WORKSPACE=ALIAS, REL_AI_MCP_READ_PATHS=json.dumps([IMPORTER, EXPORTER]))
        before = snapshot(root)

        with subprocess.Popen([service, "--stdio", "--config", config], cwd=root, env=env,
                              stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE) as process:
            try:
                rpc = client_type(process, helper["frame"])
                discovered = rpc.request("server/discover", {})
                check(helper["PROTOCOL"] in discovered.get("supportedVersions", []), "ordinary protocol changed")
                tools = rpc.request("tools/list", {}).get("tools", [])
                inspectors = [tool for tool in tools if tool.get("name") == "relai_inspect"]
                actions = inspectors[0].get("inputSchema", {}).get("properties", {}).get("action", {}).get("enum", []) if len(inspectors) == 1 else []
                check("related" in actions and inspectors[0].get("annotations", {}).get("readOnlyHint") is True,
                      "ordinary JavaScript Related action is not in the exact pair's catalog")

                def success(name, args):
                    response = rpc.request("tools/call", {"name": name, "arguments": args})
                    data = response.get("structuredContent", {})
                    check(response.get("isError") is False and data.get("ok") is True
                          and data.get("workspace") == ALIAS, f"{name} did not finish in the ordinary workspace")
                    serialized = json.dumps(response)
                    check(all(marker not in serialized for marker in (
                        UNSELECTED, UNSELECTED_BODY_MARK, EXPORT_BODY_MARK, IMPORT_BODY_MARK, str(root),
                    )), f"{name} exposed an unselected path, source outside the preview, or the fixture root")
                    return data

                related = success("relai_inspect", {
                    "workspace": ALIAS, "action": "related", "symbol": SYMBOL, "maxResults": 2,
                })
                check(related.get("action") == "related" and related.get("query") == SYMBOL
                      and related.get("strategy") == "explicit-named-export-import-headers"
                      and related.get("coverage") == "exactGrantedSiblingPair" and related.get("matchCount") == 2
                      and all(related.get(key) is False for key in (
                          "truncated", "rankingPerformed", "semanticResolution", "completeRepositoryEvidence",
                          "sourceBodyReturned",
                      )), "Related did not report bounded lexical header evidence")
                relation = related.get("relation", {})
                check(relation == {"symbol": SYMBOL, "exportedFrom": EXPORTER, "importedBy": IMPORTER,
                                   "exportLine": 1, "importLine": 1, "observation": "lexicalDeclarationHeaders"},
                      "Related did not expose the exact named export and direct import")
                files = related.get("files", [])
                check(files == [
                    {"path": EXPORTER, "language": "javascript", "test": False,
                     "reasons": [f"exact-symbol:{SYMBOL}"], "snippets": [{"line": 1, "text": EXPORT_LINE}]},
                    {"path": IMPORTER, "language": "javascript", "test": True,
                     "reasons": [f"direct-named-import:{SYMBOL}"], "snippets": [{"line": 1, "text": IMPORT_LINE}]},
                ], "Related's two exact path/line previews changed")

                # Only accept the two checked paths/line numbers from the
                # previous response. No inferred path from the import string.
                ranges = [
                    {"path": file["path"], "startLine": file["snippets"][0]["line"],
                     "endLine": file["snippets"][0]["line"]}
                    for file in files
                ]
                read = success("relai_read", {
                    "workspace": related["workspace"], "ranges": ranges,
                    "maxBytes": 1000, "guidanceMode": "none",
                })
                rows = read.get("items", [])
                check(len(rows) == read.get("requestedCount") == read.get("returnedCount") == 2
                      and read.get("skipped") == [], "Read did not return precisely the two selected header previews")
                for row, requested, file in zip(rows, ranges, files):
                    text = file["snippets"][0]["text"] + "\n"
                    span = row.get("lineRange", {})
                    check(row.get("type") == "file" and row.get("path") == requested["path"]
                          and span.get("startLine") == requested["startLine"] and span.get("endLine") == requested["endLine"]
                          and row.get("content") == text and row.get("returnedBytes") == len(text.encode())
                          and row.get("sha256") == known_hashes[requested["path"]] and row.get("truncated") is False,
                          "a selected Read preview did not match its response-derived location and file digest")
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
        "workflow": ["relai_inspect:related", "relai_read:exact_header_ranges"],
        "granted_regular_files": 2, "coverage": "exactGrantedSiblingPair",
        "response_derived_ranges": 2, "exact_preview_file_hashes_matched": 2, "plain_unaliased_import": True,
        "same_stdio_process": True, "replies_before_stdin_close": replies, "clean_eof": True,
        "unselected_neighbor_not_returned": True, "fixture_unchanged": True,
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
        print(f"Linux backend JavaScript navigation smoke failed: {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
