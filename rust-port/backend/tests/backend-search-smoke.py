#!/usr/bin/env python3
"""Asset-free Linux smoke for compact and grouped fixed-literal search."""
import argparse
import json
import os
from pathlib import Path
import re
import runpy
import subprocess
import sys
import tempfile

PATH_LABEL = "docs/ledger.txt"
PATTERN = "receipt.[42]"
LINES = (
    "Similar plain text: receiptX4",
    "Café: receipt.[42] received once.",
    "Uppercase sample: RECEIPT.[42]",
    "",
    "Rechecked receipt.[42]; receipt.[42] is closed.",
)


def run(service, expected_sha, helper):
    check, digest, exchange, snapshot = (helper[key] for key in ("check", "digest", "exchange", "snapshot"))
    service_sha = digest(service)
    check(expected_sha is None or expected_sha == service_sha, "service SHA-256 mismatch")

    alias = "search-smoke"
    with tempfile.TemporaryDirectory(prefix="relai-backend-search-") as directory:
        root = Path(directory).resolve()
        folders = {"HOME": "home", "TMPDIR": "tmp", "XDG_CONFIG_HOME": "config-dir",
                   "XDG_DATA_HOME": "data-dir", "XDG_CACHE_HOME": "cache-dir",
                   "XDG_STATE_HOME": "state-dir", "XDG_RUNTIME_DIR": "runtime"}
        env = {"PATH": "", "LC_ALL": "C"}
        for key, name in folders.items():
            folder = root / name
            folder.mkdir(mode=0o700)
            env[key] = str(folder)
        project = root / "project"
        project.mkdir(mode=0o700)
        source = project / PATH_LABEL
        source.parent.mkdir(mode=0o700)
        source.write_bytes(("\r\n".join(LINES) + "\r\n").encode("utf-8"))
        source.chmod(0o600)
        neighbor = source.parent / "ungranted.txt"
        neighbor.write_text(f"{PATTERN} must not be searched", encoding="utf-8")
        neighbor.chmod(0o600)
        config = root / "config.json"
        config.write_text(json.dumps({
            "version": 7, "stateDir": str(root / "private-service-state"),
            "telemetry": {"usageReportingEnabled": False, "diagnosticsEnabled": False, "endpoint": ""},
            "workspaces": {alias: {"path": str(project), "repoSlug": "fixtures/ordinary-search"}},
        }) + "\n", encoding="utf-8")
        config.chmod(0o600)
        env.update(REL_AI_MCP_READ_WORKSPACE=alias, REL_AI_MCP_READ_PATHS=json.dumps([PATH_LABEL]))
        before = snapshot(root)
        result = exchange(service, config, root, env, [
            ("server/discover", {}),
            ("tools/list", {}),
            ("tools/call", {"name": "relai_search", "arguments": {
                "workspace": alias, "pattern": PATTERN, "fixed": True, "mode": "compact",
                "glob": PATH_LABEL, "maxResults": 4,
            }}),
        ])
        check(helper["PROTOCOL"] in result["server/discover"].get("supportedVersions", []),
              "ordinary protocol changed")
        tools = result["tools/list"].get("tools", [])
        search = [tool for tool in tools if tool.get("name") == "relai_search"]
        check(len(search) == 1 and search[0].get("annotations", {}).get("readOnlyHint") is True,
              "ordinary read-only search is missing from the catalog")
        wrapper = result["tools/call"]
        body = wrapper.get("structuredContent", {})
        check(wrapper.get("isError") is False and body.get("ok") is True
              and body.get("workspace") == alias and body.get("pattern") == PATTERN,
              "ordinary fixed search did not complete")
        expected = [{"path": PATH_LABEL, "line": line, "text": LINES[line - 1]} for line in (2, 5)]
        check(body.get("matches") == expected and body.get("matchCount") == 2
              and body.get("truncated") is False, "literal match rows, line order, or count changed")
        check(body.get("coverage") == "explicitFileGrant" and body.get("scannedFiles") == 1
              and all(body.get(key) == 0 for key in
                      ("unavailableFiles", "omittedGrantedPaths", "unsearchedGrantedFiles")),
              "ordinary exact-file search coverage changed")
        grouped = exchange(service, config, root, env, [
            ("tools/call", {"name": "relai_search", "arguments": {
                "workspace": alias, "pattern": PATTERN, "fixed": True, "mode": "context",
                "contextBefore": 0, "contextAfter": 0, "mergeOverlaps": False,
            }}),
        ])["tools/call"]
        context = grouped.get("structuredContent", {})
        check(grouped.get("isError") is False and context.get("ok") is True
              and context.get("mode") == "context" and context.get("groupByFile") is True
              and "glob" not in context and context.get("matches") == expected,
              "selector-free context did not match the one exact grant")
        files = context.get("files", [])
        check(len(files) == 1 and files[0].get("path") == PATH_LABEL
              and [row.get("content") for row in files[0].get("ranges", [])] ==
                  [LINES[1], LINES[4]], "grouped Unicode excerpts changed")
        # Use the same real wire with an existing but ungranted label. It
        # must fail before a search or context fallback can inspect that file.
        request = {"name": "relai_search", "arguments": {
            "workspace": alias, "pattern": PATTERN, "fixed": True, "mode": "compact",
            "glob": neighbor.relative_to(project).as_posix(),
        }}
        denied = subprocess.run(
            [service, "--stdio", "--config", config], cwd=root, env=env,
            input=helper["frame"](7, "tools/call", request), capture_output=True, timeout=5,
        )
        check(denied.returncode == 0 and not denied.stderr and json.loads(denied.stdout) == {
            "jsonrpc": "2.0", "id": 7,
            "error": {"code": -32602, "message": "Search denied or fixed compact search arguments are invalid."},
        }, "an existing ungranted file received anything but the fixed scope refusal")
        check(snapshot(root) == before, "the disposable workspace or config changed")

    check(digest(service) == service_sha, "service changed during the smoke")
    return {
        "status": "pass", "service_sha256": service_sha, "protocol": helper["PROTOCOL"],
        "search_case": "exact-file-compact-fixed-literal", "granted_regular_files": 1,
        "scanned_files": 1, "ordered_match_lines": [2, 5], "match_count": 2,
        "utf8_context_exact": True, "existing_ungranted_file_refused": True, "truncated": False,
        "grouped_context_without_selector": True, "replies_before_stdin_close": 4, "clean_eof": True, "fixture_unchanged": True,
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
        helper = runpy.run_path(str(Path(__file__).resolve().with_name("backend-smoke.py")))
        print(json.dumps(run(service, args.sha256, helper), sort_keys=True))
    except (ValueError, OSError, subprocess.SubprocessError, TypeError, AttributeError, KeyError) as exc:
        print(f"Linux backend search smoke failed: {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
