#!/usr/bin/env python3
"""Asset-free Linux smoke for ordinary syntax-only Rust declaration lookup."""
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

PATH_LABEL = "src/parcel.rs"
SYMBOL = "ParcelLabel"
SOURCE_MARKER = "SYNTHETIC_BODY_MARKER_NOT_A_RESPONSE_FIELD"
SOURCE = f"// {SOURCE_MARKER}\n\npub struct {SYMBOL} {{\n    tag: u32,\n}}\n".encode("utf-8")


def run(service, expected_sha, helper):
    check, digest, exchange, snapshot = (helper[key] for key in ("check", "digest", "exchange", "snapshot"))
    service_sha = digest(service)
    check(expected_sha is None or expected_sha == service_sha, "service SHA-256 mismatch")
    source_sha = hashlib.sha256(SOURCE).hexdigest()
    alias = "inspect-smoke"

    with tempfile.TemporaryDirectory(prefix="relai-backend-inspect-") as directory:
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
        source.write_bytes(SOURCE)
        source.chmod(0o600)
        config = root / "config.json"
        config.write_text(json.dumps({
            "version": 7, "stateDir": str(root / "private-service-state"),
            "telemetry": {"usageReportingEnabled": False, "diagnosticsEnabled": False, "endpoint": ""},
            "workspaces": {alias: {"path": str(project), "repoSlug": "fixtures/ordinary-inspect"}},
        }) + "\n", encoding="utf-8")
        config.chmod(0o600)
        env.update(REL_AI_MCP_READ_WORKSPACE=alias, REL_AI_MCP_READ_PATHS=json.dumps([PATH_LABEL]))
        before = snapshot(root)
        messages = exchange(service, config, root, env, [
            ("server/discover", {}),
            ("tools/list", {}),
            ("tools/call", {"name": "relai_inspect", "arguments": {
                "workspace": alias, "action": "symbol", "symbol": SYMBOL, "maxResults": 1,
            }}),
        ])
        check(helper["PROTOCOL"] in messages["server/discover"].get("supportedVersions", []),
              "ordinary protocol changed")
        tools = messages["tools/list"].get("tools", [])
        inspect = [tool for tool in tools if tool.get("name") == "relai_inspect"]
        check(len(inspect) == 1 and inspect[0].get("annotations", {}).get("readOnlyHint") is True,
              "ordinary Inspect is missing from the catalog")
        wrapper = messages["tools/call"]
        body = wrapper.get("structuredContent", {})
        expected_location = {
            "name": SYMBOL, "qualifiedName": SYMBOL, "kind": "struct", "language": "rust",
            "path": PATH_LABEL, "test": False, "line": 3, "column": 1, "endLine": 5, "endColumn": 2,
            "sourceSha256": source_sha,
        }
        check(wrapper.get("isError") is False and body.get("ok") is True
              and body.get("workspace") == alias and body.get("action") == "symbol"
              and body.get("symbol") == SYMBOL and body.get("definitionCount") == 1,
              "ordinary symbol lookup did not complete")
        check(body.get("definitions") == [expected_location], "ordinary Rust declaration metadata changed")
        check(body.get("coverage") == "explicitSingleRustFileGrant" and body.get("syntaxOnly") is True
              and body.get("completeRepositoryEvidence") is False
              and {"repositoryIndex", "references", "sourceExcerpts", "otherFiles"}
                  .issubset(body.get("notInspected", [])),
              "ordinary Inspect returned a different evidence scope")
        output = json.dumps(wrapper)
        check(SOURCE_MARKER not in output and "tag: u32" not in output and str(root) not in output,
              "result unexpectedly contained source content or a fixture root")
        check(snapshot(root) == before, "the disposable workspace or config changed")

    check(digest(service) == service_sha, "service changed during the smoke")
    return {
        "status": "pass", "service_sha256": service_sha, "protocol": helper["PROTOCOL"],
        "granted_regular_files": 1, "definition_count": 1, "kind": "struct",
        "declaration_span": {"line": 3, "column": 1, "endLine": 5, "endColumn": 2},
        "coverage": "explicitSingleRustFileGrant", "source_hash_matched": True, "syntax_only": True,
        "replies_before_stdin_close": 3, "clean_eof": True, "fixture_unchanged": True,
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
        print(f"Linux backend Inspect smoke failed: {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
