#!/usr/bin/env python3
"""Positive artifact catalog and exact byte round-trip over two clean local stdio starts."""
import argparse
import base64
import hashlib
import json
import os
from pathlib import Path
import re
import runpy
import stat
import subprocess
import sys
import tempfile

ALIAS = "artifact-restart-smoke"
FILE = "docs/receipt.txt"
MIME = "text/plain"
SOURCE = "Synthetic receipt: crème brûlée ✓\nTwo independent local starts.\n".encode("utf-8")
PREFIX = "relai://artifact/"


def run(service, expected_sha, helper, artifact):
    check, digest, snapshot = (helper[k] for k in ("check", "digest", "snapshot"))
    service_sha = digest(service)
    check(expected_sha is None or expected_sha == service_sha, "service SHA-256 mismatch")
    source_sha = hashlib.sha256(SOURCE).hexdigest()

    with tempfile.TemporaryDirectory(prefix="relai-backend-artifact-restart-") as directory:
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
        source = project / FILE
        source.parent.mkdir(mode=0o700)
        source.write_bytes(SOURCE)
        source.chmod(0o600)
        config = root / "config.json"
        config.write_text(json.dumps({
            "version": 7, "stateDir": str(root / "private-service-state"),
            "telemetry": {"usageReportingEnabled": False, "diagnosticsEnabled": False, "endpoint": ""},
            "workspaces": {ALIAS: {"path": str(project), "repoSlug": "fixtures/artifact-restart"}},
        }) + "\n", encoding="utf-8")
        config.chmod(0o600)
        env.update(REL_AI_MCP_READ_WORKSPACE=ALIAS, REL_AI_MCP_READ_PATHS=json.dumps([FILE]))
        before = snapshot(root)
        info = source.lstat()
        check(stat.S_ISREG(info.st_mode) and info.st_nlink == 1 and info.st_size == len(SOURCE)
              and digest(source) == source_sha, "synthetic artifact is not the expected ordinary file")

        def observe(previous_uri=None):
            with subprocess.Popen([service, "--stdio", "--config", config], cwd=root, env=env,
                                  stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE) as process:
                try:
                    client = artifact["Client"](process, helper["frame"])
                    discovery = client.request("server/discover", {})
                    check(helper["PROTOCOL"] in discovery.get("supportedVersions", []), "ordinary protocol changed")
                    first = client.request("resources/list", {}).get("resources", [])
                    check(any(row.get("uri") == helper["URI"] for row in first),
                          "fresh session did not advertise its ordinary catalog")
                    check(all(not row.get("uri", "").startswith(PREFIX) for row in first),
                          "fresh catalog unexpectedly contains a concrete artifact link")
                    if previous_uri is not None:
                        # Only inspect the fresh ordinary catalog. Never send a
                        # previous process's opaque resource URI to this process.
                        check(previous_uri not in json.dumps(first), "previous link appeared in the fresh catalog")
                    templates = client.request("resources/templates/list", {}).get("resourceTemplates", [])
                    check(any(row.get("uriTemplate") == artifact["TEMPLATE"] for row in templates),
                          "ordinary artifact template disappeared across starts")

                    issued = client.request("tools/call", {"name": "relai_read", "arguments": {
                        "workspace": ALIAS, "paths": [FILE], "asResource": True,
                    }})
                    body = issued.get("structuredContent", {})
                    items = body.get("items", [])
                    links = [block for block in issued.get("content", []) if block.get("type") == "resource_link"]
                    check(issued.get("isError") is False and body.get("ok") is True and body.get("workspace") == ALIAS
                          and body.get("requestedCount") == body.get("returnedCount") == len(items) == len(links) == 1
                          and body.get("skipped") == [], "ordinary file-resource issue did not complete")
                    row, link = items[0], links[0]
                    uri = link.get("uri")
                    check(isinstance(uri, str) and artifact["URI_PATTERN"].fullmatch(uri) and uri != previous_uri
                          and row.get("resourceUri") == uri and body.get("resourceLink") == link,
                          "freshly issued artifact link metadata changed")
                    check(row.get("type") == "artifact" and row.get("path") == FILE
                          and row.get("name") == link.get("name") == source.name
                          and row.get("mimeType") == link.get("mimeType") == MIME
                          and row.get("bytes") == link.get("size") == len(SOURCE)
                          and row.get("sha256") == source_sha,
                          "ordinary file-resource metadata did not match the synthetic file")

                    contents = client.request("resources/read", {"uri": uri}).get("contents", [])
                    check(len(contents) == 1 and contents[0].get("uri") == uri and contents[0].get("mimeType") == MIME
                          and isinstance(contents[0].get("blob"), str), "ordinary file-resource read failed")
                    try:
                        data = base64.b64decode(contents[0]["blob"], validate=True)
                    except ValueError:
                        raise ValueError("ordinary file-resource read was not base64") from None
                    check(data == SOURCE and hashlib.sha256(data).hexdigest() == source_sha,
                          "ordinary file-resource bytes or SHA-256 changed")
                    count = client.index
                    client.finish()
                finally:
                    if process.poll() is None:
                        process.kill()
                        process.wait(timeout=8)
            check(snapshot(root) == before, "the disposable profile, fixture or config changed")
            check(source.lstat().st_ino == info.st_ino and digest(source) == source_sha,
                  "the exact granted file was replaced or altered")
            return uri, first, templates, count

        first_uri, first_catalog, first_templates, first_count = observe()
        _, next_catalog, next_templates, next_count = observe(first_uri)
        check(next_catalog == first_catalog and next_templates == first_templates,
              "ordinary discovery changed across clean stdio starts")

    check(digest(service) == service_sha, "service changed during the smoke")
    return {
        "status": "pass", "service_sha256": service_sha, "protocol": helper["PROTOCOL"],
        "fresh_stdio_starts": 2, "clean_eof_exits": 2, "positive_replies_per_start": [first_count, next_count],
        "fresh_catalogs_contain_no_concrete_links": True, "catalog_and_template_stable": True,
        "distinct_same_session_links_redeemed": 2, "exact_utf8_bytes_per_start": len(SOURCE),
        "fixture_file_sha256": source_sha, "fixture_unchanged": True,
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
        artifact = runpy.run_path(str(folder / "backend-artifact-smoke.py"))
        print(json.dumps(run(service, args.sha256, helper, artifact), sort_keys=True))
    except (ValueError, OSError, subprocess.SubprocessError, TypeError, AttributeError, KeyError) as exc:
        print(f"Linux backend artifact restart smoke failed: {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
