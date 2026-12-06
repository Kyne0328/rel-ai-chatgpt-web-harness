#!/usr/bin/env python3
"""Asset-free ordinary stdio Symbol → Read of one crate-visible Rust scalar."""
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

WORKSPACE = "rust-crate-scalar-workflow-smoke"
LABEL = "src/marker.rs"
NEIGHBOR = "src/unselected.rs"
SYMBOL = "DEFAULT_GLYPH"
PREFIX = "/* synthetic prefix 🐙 */ "
HEADER = f"pub(crate) const {SYMBOL}: char ="
VALUE = "    '🧭';"
OUTSIDE = ("SYNTHETIC_PRECEDING_COMMENT", "SYNTHETIC_FOLLOWING_COMMENT", NEIGHBOR, "SYNTHETIC_NEIGHBOR_SYMBOL")
LINES = (f"// {OUTSIDE[0]}", "", PREFIX + HEADER, VALUE, "", f"// {OUTSIDE[1]}")
SOURCE = ("\r\n".join(LINES) + "\r\n").encode()


def utf16_units(value):
    return len(value.encode("utf-16-le")) // 2


def run(service, expected_sha, helper, client_type):
    check, digest, snapshot = (helper[key] for key in ("check", "digest", "snapshot"))
    service_sha = digest(service)
    check(expected_sha is None or expected_sha == service_sha, "service SHA-256 mismatch")
    file_sha = hashlib.sha256(SOURCE).hexdigest()
    first = LINES.index(PREFIX + HEADER) + 1
    last = LINES.index(VALUE) + 1
    start_column, end_column = utf16_units(PREFIX) + 1, utf16_units(VALUE) + 1
    check(all(units != len(s) + 1 and units != len(s.encode()) + 1
              for units, s in ((start_column, PREFIX), (end_column, VALUE))),
          "synthetic span endpoints no longer distinguish UTF-16 counting")

    with tempfile.TemporaryDirectory(prefix="relai-crate-scalar-workflow-") as directory:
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
        for label, data in ((LABEL, SOURCE), (NEIGHBOR, f"const {OUTSIDE[3]}: u8 = 3;\n".encode())):
            path = project / label
            path.write_bytes(data)
            path.chmod(0o600)
        config = root / "config.json"
        config.write_text(json.dumps({
            "version": 7, "stateDir": str(root / "private-service-state"),
            "telemetry": {"usageReportingEnabled": False, "diagnosticsEnabled": False, "endpoint": ""},
            "workspaces": {WORKSPACE: {"path": str(project), "repoSlug": "fixtures/rust-crate-scalar-workflow"}},
        }) + "\n", encoding="utf-8")
        config.chmod(0o600)
        env.update(REL_AI_MCP_READ_WORKSPACE=WORKSPACE, REL_AI_MCP_READ_PATHS=json.dumps([LABEL]))
        before = snapshot(root)

        with subprocess.Popen([service, "--stdio", "--config", config], cwd=root, env=env,
                              stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE) as child:
            try:
                rpc = client_type(child, helper["frame"])
                discover = rpc.request("server/discover", {})
                check(helper["PROTOCOL"] in discover.get("supportedVersions", []), "ordinary protocol discovery changed")
                catalog = rpc.request("tools/list", {}).get("tools", [])
                readonly = {t.get("name") for t in catalog if t.get("annotations", {}).get("readOnlyHint") is True}
                check({"relai_inspect", "relai_read"}.issubset(readonly), "ordinary Inspect and Read were not advertised")

                def call(tool, arguments):
                    result = rpc.request("tools/call", {"name": tool, "arguments": arguments})
                    body = result.get("structuredContent", {})
                    check(result.get("isError") is False and body.get("ok") is True and body.get("workspace") == WORKSPACE,
                          f"{tool} did not return ordinary local workspace success")
                    raw = json.dumps(result, ensure_ascii=False)
                    check(all(marker not in raw for marker in (*OUTSIDE, str(root))),
                          f"{tool} included an unselected label, file data or fixture root")
                    return body, raw

                inspect, raw = call("relai_inspect", {
                    "workspace": WORKSPACE, "action": "symbol", "symbol": SYMBOL, "maxResults": 1,
                })
                check(inspect.get("action") == "symbol" and inspect.get("symbol") == SYMBOL
                      and inspect.get("definitionCount") == 1
                      and inspect.get("coverage") == "explicitSingleRustFileGrant"
                      and inspect.get("syntaxOnly") is True and inspect.get("completeRepositoryEvidence") is False
                      and {"sourceExcerpts", "otherFiles", "languageServers"}.issubset(inspect.get("notInspected", []))
                      and all(fragment not in raw for fragment in ("pub(crate)", "synthetic prefix", "'🧭'")),
                      "Inspect changed its ordinary syntax-only scope or returned source content")
                rows = inspect.get("definitions", [])
                check(rows == [{
                    "name": SYMBOL, "qualifiedName": SYMBOL, "kind": "constant", "path": LABEL,
                    "language": "rust", "test": False, "line": first, "column": start_column,
                    "endLine": last, "endColumn": end_column, "sourceSha256": file_sha,
                }], "Inspect changed scalar file identity or exact UTF-16 declaration span")
                declaration = rows[0]
                target = {"path": declaration["path"], "startLine": declaration["line"], "endLine": declaration["endLine"]}

                # Read uses only the path and exact line window returned by Inspect.
                read, _ = call("relai_read", {
                    "workspace": inspect["workspace"], "ranges": [target], "maxBytes": 1000, "guidanceMode": "none",
                })
                items = read.get("items", [])
                check(len(items) == read.get("requestedCount") == read.get("returnedCount") == 1
                      and read.get("skipped", []) == [], "Read did not return the exact selected scalar lines")
                item = items[0]
                expected = ("\r\n".join(LINES[first - 1:last]) + "\r\n").encode()
                count = len(SOURCE.split(b"\n"))
                check(item.get("type") == "file" and item.get("path") == target["path"]
                      and item.get("sha256") == declaration["sourceSha256"] and item.get("bytes") == len(SOURCE)
                      and item.get("lineCount") == count
                      and item.get("lineRange") == {"startLine": first, "endLine": last, "totalLines": count}
                      and item.get("content", "").encode() == expected and item.get("returnedBytes") == len(expected)
                      and item.get("truncated") is False, "Read changed the exact CRLF bytes, range or complete digest")
                heading, ending, final = item["content"].split("\r\n")
                offset = 2 * (declaration["column"] - 1)
                stop = 2 * (declaration["endColumn"] - 1)
                heading_u16, ending_u16 = heading.encode("utf-16-le"), ending.encode("utf-16-le")
                check(heading_u16[offset:].decode("utf-16-le") == HEADER
                      and len(ending_u16) == stop and ending_u16[:stop].decode("utf-16-le") == VALUE
                      and final == "", "Inspect endpoints do not select the scalar text in the exact Read")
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
        "workflow": ["relai_inspect:crate_visible_scalar_symbol", "relai_read:exact_declaration_lines"],
        "granted_regular_files": 1, "positive_tool_calls": 2, "same_stdio_process": True,
        "span_line_and_utf16_column": [first, start_column, last, end_column],
        "derived_read_range": [target["startLine"], target["endLine"]],
        "returned_exact_crlf_bytes": len(expected), "complete_source_digest_matched": True,
        "metadata_only_inspect": True, "hidden_unselected_content": True,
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
        print(f"Linux backend crate-visible Rust scalar workflow smoke failed: {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
