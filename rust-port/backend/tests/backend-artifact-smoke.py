#!/usr/bin/env python3
"""Asset-free smoke for one granted ordinary file's metadata and bytes over stdio."""
import argparse
import base64
import hashlib
import json
import os
from pathlib import Path
import re
import runpy
import select
import subprocess
import sys
import tempfile
import time

LABEL = "docs/checklist.md"
MIME = "text/markdown"
FILE_BYTES = "# Fixture\r\nCafé ✓\r\n\r\n".encode("utf-8")
URI_PATTERN = re.compile(r"relai://artifact/[A-Za-z0-9_-]{43}")
TEMPLATE = "relai://artifact/{token}"
LIMIT = 64 * 1024
TIMEOUT = 8


def check(condition, message):
    if not condition:
        raise ValueError(message)


class Client:
    """A bounded request/reply pair for four positive requests in one process."""

    def __init__(self, process, frame):
        self.p = process
        self.frame = frame
        self.pending = bytearray()
        self.index = 0
        self.bytes_seen = 0

    def request(self, method, params):
        self.index += 1
        self.p.stdin.write(self.frame(self.index, method, params))
        self.p.stdin.flush()
        deadline = time.monotonic() + TIMEOUT
        while b"\n" not in self.pending:
            time_left = deadline - time.monotonic()
            check(time_left > 0 and select.select([self.p.stdout], [], [], time_left)[0],
                  f"{method} timed out")
            chunk = os.read(self.p.stdout.fileno(), 8192)
            check(chunk, f"{method} closed before replying")
            self.bytes_seen += len(chunk)
            check(self.bytes_seen <= LIMIT, "stdio replies exceeded smoke limit")
            self.pending.extend(chunk)
        end = self.pending.index(b"\n")
        try:
            reply = json.loads(self.pending[:end])
        except (UnicodeError, ValueError):
            raise ValueError(f"{method} returned an invalid JSON response") from None
        del self.pending[:end + 1]
        check(isinstance(reply, dict) and reply.get("jsonrpc") == "2.0"
              and type(reply.get("id")) is int and reply["id"] == self.index and "error" not in reply
              and isinstance(reply.get("result"), dict), f"{method} did not return a matching success reply")
        result = reply["result"]
        check(result.get("resultType") == "complete" and result.get("cacheScope") == "private"
              and result.get("ttlMs") == 0, f"{method} returned unexpected result metadata")
        return result

    def finish(self):
        self.p.stdin.close()
        check(self.p.wait(timeout=TIMEOUT) == 0, "service did not exit successfully on stdin EOF")
        check(not self.pending and not self.p.stdout.read(1), "unexpected extra stdout after replies")
        check(not self.p.stderr.read(1), "unexpected service stderr")


def run(service, expected_sha, helper):
    source_sha = helper["digest"](service)
    check(expected_sha is None or expected_sha == source_sha, "service SHA-256 mismatch")
    file_sha = hashlib.sha256(FILE_BYTES).hexdigest()
    alias = "artifact-smoke"
    with tempfile.TemporaryDirectory(prefix="relai-backend-artifact-") as directory:
        root = Path(directory).resolve()
        dirs = {"HOME": "home", "TMPDIR": "tmp", "XDG_CONFIG_HOME": "config-dir",
                "XDG_DATA_HOME": "data-dir", "XDG_CACHE_HOME": "cache-dir",
                "XDG_STATE_HOME": "state-dir", "XDG_RUNTIME_DIR": "runtime"}
        env = {"PATH": "", "LC_ALL": "C"}
        for key, name in dirs.items():
            p = root / name
            p.mkdir(mode=0o700)
            env[key] = str(p)
        project = root / "project"
        project.mkdir(mode=0o700)
        fixture = project / LABEL
        fixture.parent.mkdir(mode=0o700)
        fixture.write_bytes(FILE_BYTES)
        fixture.chmod(0o600)
        config = root / "config.json"
        config.write_text(json.dumps({
            "version": 7, "stateDir": str(root / "private-service-state"),
            "telemetry": {"usageReportingEnabled": False, "diagnosticsEnabled": False, "endpoint": ""},
            "workspaces": {alias: {"path": str(project), "repoSlug": "fixtures/ordinary-artifact"}},
        }) + "\n", encoding="utf-8")
        config.chmod(0o600)
        env.update(REL_AI_MCP_READ_WORKSPACE=alias, REL_AI_MCP_READ_PATHS=json.dumps([LABEL]))
        before = helper["snapshot"](root)

        with subprocess.Popen([service, "--stdio", "--config", config], cwd=root, env=env,
                              stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE) as process:
            try:
                local = Client(process, helper["frame"])
                discover = local.request("server/discover", {})
                check(helper["PROTOCOL"] in discover.get("supportedVersions", []), "ordinary protocol changed")
                listed = local.request("resources/templates/list", {}).get("resourceTemplates", [])
                check(any(t.get("uriTemplate") == TEMPLATE and t.get("name") == "Rel.AI Artifact" for t in listed),
                      "ordinary file-resource template is missing")

                read = local.request("tools/call", {"name": "relai_read", "arguments": {
                    "workspace": alias, "paths": [LABEL], "asResource": True,
                }})
                private = read.get("structuredContent", {})
                items = private.get("items", [])
                links = [item for item in read.get("content", []) if item.get("type") == "resource_link"]
                check(read.get("isError") is False and private.get("ok") is True
                      and private.get("workspace") == alias and len(items) == len(links) == 1
                      and private.get("requestedCount") == private.get("returnedCount") == 1
                      and private.get("skipped") == [], "ordinary resource request did not complete")
                row, link = items[0], links[0]
                # Retain the opaque fixture URI only in memory while this child lives.
                uri = link.get("uri")
                check(isinstance(uri, str) and URI_PATTERN.fullmatch(uri)
                      and private.get("resourceLink") == link and row.get("resourceUri") == uri,
                      "ordinary resource link metadata does not agree")
                check(row.get("type") == "artifact" and row.get("path") == LABEL
                      and row.get("sha256") == file_sha and row.get("bytes") == link.get("size") == len(FILE_BYTES)
                      and row.get("mimeType") == link.get("mimeType") == MIME
                      and row.get("name") == link.get("name") == fixture.name,
                      "ordinary file size, MIME type, name or SHA-256 changed")
                check(isinstance(row.get("expiresAt"), str) and row["expiresAt"].endswith("Z"),
                      "ordinary resource expiry metadata changed")

                received = local.request("resources/read", {"uri": uri}).get("contents", [])
                check(len(received) == 1 and received[0].get("uri") == uri
                      and received[0].get("mimeType") == MIME
                      and isinstance(received[0].get("blob"), str),
                      "ordinary resource response metadata changed")
                try:
                    file_bytes = base64.b64decode(received[0]["blob"], validate=True)
                except ValueError:
                    raise ValueError("ordinary resource response was not base64") from None
                check(file_bytes == FILE_BYTES, "ordinary resource did not return exact file bytes")
                local.finish()
            finally:
                if process.poll() is None:
                    process.kill()
                    process.wait(timeout=TIMEOUT)
        check(helper["snapshot"](root) == before, "the disposable config/workspace changed")
    check(helper["digest"](service) == source_sha, "service changed during the smoke")
    return {
        "status": "pass", "service_sha256": source_sha, "protocol": helper["PROTOCOL"],
        "granted_regular_files": 1, "artifact_template_listed": True, "ordinary_file_metadata_matched": True,
        "same_stdio_exact_bytes": len(FILE_BYTES), "mime_type": MIME, "fixture_file_sha256": file_sha,
        "replies_before_stdin_close": 4, "clean_eof": True, "fixture_unchanged": True,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("service", type=Path, help="path to the compiled Linux relai-service")
    parser.add_argument("--sha256", help="optional expected SHA-256 of the service")
    args = parser.parse_args()
    try:
        check(sys.platform.startswith("linux"), "this smoke targets Linux")
        service = args.service.resolve(strict=True)
        check(service.is_file() and os.access(service, os.X_OK), "service must be an executable file")
        if args.sha256 is not None:
            check(re.fullmatch(r"[a-f0-9]{64}", args.sha256) is not None, "expected SHA-256 must be lowercase hex")
        helper = runpy.run_path(str(Path(__file__).resolve().with_name("backend-smoke.py")))
        print(json.dumps(run(service, args.sha256, helper), sort_keys=True))
    except (ValueError, OSError, subprocess.SubprocessError, TypeError, AttributeError, KeyError) as exc:
        print(f"Linux backend file-resource smoke failed: {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
