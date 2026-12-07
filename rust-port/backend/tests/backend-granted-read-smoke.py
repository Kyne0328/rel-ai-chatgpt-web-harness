#!/usr/bin/env python3
"""Asset-free Linux smoke for an ordinary MCP text read in a single-file fixture."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile

FILE = "notes/sample.txt"
LINE = "smoke data café\n"
FIXTURE = ("first sample line\n" + LINE + "last sample line\n").encode("utf-8")


def run(service, expected_sha, helper):
    # Use the sibling metadata smoke's bounded exchange and EOF checks. The
    # metadata-only test remains independently runnable with no read grant.
    check, digest, exchange, snapshot = (helper[key] for key in ("check", "digest", "exchange", "snapshot"))
    alias, slug, uri = (helper[key] for key in ("ALIAS", "SLUG", "URI"))
    binary_sha = digest(service)
    check(expected_sha is None or binary_sha == expected_sha, "service SHA-256 mismatch")

    with tempfile.TemporaryDirectory(prefix="relai-backend-granted-read-") as directory:
        root = Path(directory).resolve()
        for name in ("home", "tmp", "config-dir", "data-dir", "cache-dir", "state-dir", "runtime", "project"):
            (root / name).mkdir(mode=0o700)
        project = root / "project"
        target = project / FILE
        target.parent.mkdir(mode=0o700)
        target.write_bytes(FIXTURE)
        target.chmod(0o600)
        config = root / "config.json"
        config.write_text(json.dumps({
            "version": 7,
            "stateDir": str(root / "private-service-state"),
            "telemetry": {"usageReportingEnabled": False, "diagnosticsEnabled": False, "endpoint": ""},
            "workspaces": {alias: {"path": str(project), "repoSlug": slug}},
        }) + "\n", encoding="utf-8")
        config.chmod(0o600)
        env = {
            "HOME": str(root / "home"), "TMPDIR": str(root / "tmp"), "PATH": "", "LC_ALL": "C",
            "XDG_CONFIG_HOME": str(root / "config-dir"), "XDG_DATA_HOME": str(root / "data-dir"),
            "XDG_CACHE_HOME": str(root / "cache-dir"), "XDG_STATE_HOME": str(root / "state-dir"),
            "XDG_RUNTIME_DIR": str(root / "runtime"),
            "REL_AI_MCP_READ_WORKSPACE": alias, "REL_AI_MCP_READ_PATHS": json.dumps([FILE]),
        }

        before = snapshot(root)
        results = exchange(service, config, root, env, [
            ("server/discover", {}),
            ("tools/list", {}),
            ("resources/read", {"uri": uri}),
            ("tools/call", {"name": "relai_read", "arguments": {
                "workspace": str(project), "paths": [FILE], "startLine": 2, "endLine": 2,
                "maxBytes": 1000, "guidanceMode": "none",
            }}),
        ])
        capability = results["server/discover"].get("capabilities", {})
        check(capability.get("tools", {}).get("listChanged") is False, "read tool discovery changed")
        tools = results["tools/list"].get("tools", [])
        reads = [tool for tool in tools if tool.get("name") == "relai_read"]
        check(len(reads) == 1 and reads[0].get("inputSchema", {}).get("type") == "object",
              "tool catalog is missing the ordinary read schema")
        resources = results["resources/read"].get("contents", [])
        check(len(resources) == 1 and resources[0].get("uri") == uri
              and resources[0].get("mimeType") == "application/json", "workspace metadata resource changed")
        payload = json.loads(resources[0]["text"])
        workspaces = payload.get("workspaces", [])
        check(payload.get("ok") is True and payload.get("count") == 1 and len(workspaces) == 1
              and workspaces[0].get("alias") == alias and workspaces[0].get("path") == str(project)
              and workspaces[0].get("repoSlug") == slug, "workspace metadata did not match the generated config")

        result = results["tools/call"]
        body = result.get("structuredContent", {})
        items = body.get("items", [])
        check(result.get("isError") is False and body.get("ok") is True and body.get("workspace") == alias
              and body.get("requestedCount") == body.get("returnedCount") == 1 and len(items) == 1
              and body.get("skipped") == [], "ordinary file read did not complete")
        row = items[0]
        check(row.get("type") == "file" and row.get("path") == FILE and row.get("truncated") is False
              and row.get("content") == LINE and row.get("returnedBytes") == len(LINE.encode("utf-8"))
              and row.get("bytes") == len(FIXTURE) and row.get("sha256") == hashlib.sha256(FIXTURE).hexdigest()
              and row.get("lineRange") == {"startLine": 2, "endLine": 2, "totalLines": 4},
              "ordinary text bytes, immutable file identity or line range did not match")
        check(snapshot(root) == before, "the disposable config/workspace changed or new state appeared")
        # Rewrite only our disposable fixture, before starting a fresh process.
        prefix = "first large café line\r\n"
        large = (prefix + "a" * (97 * 1024) + "\r\nthird line").encode("utf-8")
        target.write_bytes(large)
        large_before = snapshot(root)
        response = exchange(service, config, root, env, [
            ("tools/call", {"name": "relai_read", "arguments": {
                "workspace": alias, "ranges": [{"path": FILE, "endLine": 1}],
                "maxBytes": 1000, "guidanceMode": "none",
            }}),
        ])["tools/call"]
        larger = response.get("structuredContent", {}).get("items", [])
        check(response.get("isError") is False and len(larger) == 1
              and larger[0].get("content") == prefix and larger[0].get("path") == FILE
              and larger[0].get("lineRange") == {"startLine": 1, "endLine": 1, "totalLines": 3}
              and larger[0].get("bytes") == len(large)
              and larger[0].get("sha256") == hashlib.sha256(large).hexdigest(),
              "large bounded prefix did not match exact UTF-8 bytes and identity")
        check(snapshot(root) == large_before, "large bounded read changed its disposable fixture")

        # Separate local stdio grant for one authored project skill. No directory
        # discovery, user-skill lookup, execution or live profile is involved.
        skill = ".agents/skills/fixture/SKILL.md"
        note = "---\nname: example\ndescription: Fixture note\n---\nInert text.\n"
        (project / skill).parent.mkdir(parents=True)
        (project / skill).write_text(note, encoding="utf-8")
        skill_before = snapshot(root)
        skill_env = {**env, "REL_AI_MCP_READ_PATHS": json.dumps([skill])}
        observed = exchange(service, config, root, skill_env, [
            ("tools/list", {}),
            ("tools/call", {"name": "relai_read", "arguments": {"workspace": str(project), "skill": "example"}}),
        ])
        read_tool = next(t for t in observed["tools/list"]["tools"] if t["name"] == "relai_read")
        check(read_tool["inputSchema"]["properties"]["skill"]["type"] == "string",
              "named project skill missing from explicit-grant stdio catalog")
        result = observed["tools/call"]
        row = result["structuredContent"]["items"][0]
        check(result["isError"] is False and row.get("type") == "skill" and row.get("name") == "example"
              and row.get("source") == "project" and row.get("path") == skill
              and row.get("content") == note and row.get("bytes") == len(note.encode("utf-8"))
              and row.get("truncated") is False and isinstance(row.get("securityBoundary"), str),
              "named project skill did not return exact inert authored text and source")
        check(snapshot(root) == skill_before, "skill read changed its disposable fixture")

        # Configure a distinct read-only secondary source, with a same-named
        # primary file to prove that the selector resolves to the intended root.
        second = root / "secondary"
        second.mkdir()
        (second / "same.txt").write_text("secondary\n", encoding="utf-8")
        (project / "same.txt").write_text("primary\n", encoding="utf-8")
        profile = json.loads(config.read_text(encoding="utf-8"))
        profile["workspaces"][alias]["sourcePaths"] = [str(project), str(second)]
        config.write_text(json.dumps(profile) + "\n", encoding="utf-8")
        src_before = snapshot(root)
        src_env = {**env, "REL_AI_MCP_READ_PATHS": json.dumps(["source:2/same.txt"])}
        observed = exchange(service, config, root, src_env, [
            ("tools/list", {}),
            ("tools/call", {"name": "relai_read", "arguments": {"workspace": alias, "paths": ["source:2/same.txt"]}}),
        ])
        check([tool["name"] for tool in observed["tools/list"]["tools"]] == ["relai_read"],
              "a secondary-only grant unexpectedly advertised another tool family")
        row = observed["tools/call"]["structuredContent"]["items"][0]
        check(row["path"] == "source:2/same.txt" and row["content"] == "secondary\n"
              and "read-only context" in row["writeHint"], "secondary source was not read through the configured grant")
        check(snapshot(root) == src_before, "secondary read changed its disposable fixture")

        # The live listing requires distinct exact owner startup authority.
        # The nearby legacy file grant on its own still uses label projection.
        docs = project / "docs"
        docs.mkdir()
        for label, text in [
            (".relaiignore", "/ignored.txt\n*.tmp # comment\n"), (".env", "inert fixture"),
            ("ignored.txt", "ignored"), ("junk.tmp", "ignored"), ("excluded.txt", "configured exclusion"),
            ("ä.txt", "unicode"), ("zeta.txt", "ordinary"),
        ]:
            (docs / label).write_text(text, encoding="utf-8")
        (docs / "blob").write_bytes(b"prototype\x00")
        (docs / "node_modules").mkdir()
        (docs / "node_modules" / "item.txt").write_text("generated")
        (docs / "ordinary-link").symlink_to("zeta.txt")
        profile["workspaces"][alias]["context"] = {"excludePaths": ["excluded.txt"]}
        config.write_text(json.dumps(profile) + "\n", encoding="utf-8")
        dir_before = snapshot(root)
        dir_env = {**env, "REL_AI_MCP_READ_DIRECTORIES": json.dumps(["docs"])}
        del dir_env["REL_AI_MCP_READ_PATHS"]
        result = exchange(service, config, root, dir_env, [
            ("tools/list", {}),
            ("tools/call", {"name": "relai_read", "arguments": {"workspace": str(project), "paths": ["docs"], "maxEntries": 3}}),
        ])
        check([tool["name"] for tool in result["tools/list"]["tools"]] == ["relai_read"],
              "directory-only grant unexpectedly advertised a broader tool family")
        listing = result["tools/call"]["structuredContent"]["items"][0]
        check(listing == {
            "type": "directory", "path": "docs", "files": ["docs/.relaiignore", "docs/ä.txt", "docs/zeta.txt"],
            "fileCount": 3, "truncated": True,
            "skipped": [
                {"path": "docs/.env", "reason": "blocked sensitive path"},
                {"path": "docs/blob", "reason": "binary-looking file"},
                {"path": "docs/excluded.txt", "reason": "excluded by context policy"},
                {"path": "docs/ignored.txt", "reason": "excluded by context policy"},
                {"path": "docs/junk.tmp", "reason": "excluded by context policy"},
                {"path": "docs/node_modules", "reason": "excluded generated/cache folder"},
                {"path": "docs/ordinary-link", "reason": "symlink skipped"},
            ],
        }, "live listing did not apply scoped ignores, sensitive/type policy, Unicode order and exact cap")
        check(snapshot(root) == dir_before, "directory listing changed its disposable fixture")

    check(digest(service) == binary_sha, "service changed during the smoke")
    return {
        "status": "pass", "service_sha256": binary_sha, "protocol": helper["PROTOCOL"],
        "grant_workspace_count": 1, "grant_path_count": 1, "ordinary_read": True,
        "matched_line_range": [2, 2], "matched_returned_utf8_bytes": len(LINE.encode("utf-8")),
        "bounded_large_prefix": True, "granted_project_skill": True, "secondary_read_only": True, "exact_directory_grant": True, "authorized_configured_path": True, "replies_before_stdin_close": 5, "clean_eof": True, "fixture_unchanged": True,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("service", type=Path, help="path to the compiled Linux relai-service")
    parser.add_argument("--sha256", help="optional expected SHA-256 of the service")
    args = parser.parse_args()
    try:
        if not sys.platform.startswith("linux"):
            raise ValueError("this smoke targets Linux")
        helper = runpy.run_path(str(Path(__file__).resolve().with_name("backend-smoke.py")))
        check = helper["check"]
        service = args.service.resolve(strict=True)
        check(service.is_file() and os.access(service, os.X_OK), "service must be an executable file")
        if args.sha256 is not None:
            check(len(args.sha256) == 64 and all(c in "0123456789abcdef" for c in args.sha256),
                  "expected SHA-256 must contain 64 lowercase hexadecimal characters")
        print(json.dumps(run(service, args.sha256, helper), sort_keys=True))
    except (ValueError, OSError, TimeoutError, subprocess.SubprocessError, KeyError, TypeError, AttributeError) as exc:
        print(f"Linux granted-read smoke failed: {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
