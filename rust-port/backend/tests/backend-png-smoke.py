#!/usr/bin/env python3
"""Asset-free Linux smoke for one ordinary granted static PNG file resource."""
import argparse
import base64
import hashlib
import json
import os
from pathlib import Path
import re
import runpy
import stat
import struct
import subprocess
import sys
import tempfile
import zlib

ALIAS = "png-smoke"
FILE = "docs/pixel.png"
MIME = "image/png"


def fixture_png():
    """One benign, noninterlaced 8-bit RGB pixel, no metadata or trailer."""
    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

    # A one-row image: filter None, then one RGB pixel. A single stored
    # deflate block makes the generated fixture deterministic.
    row = bytes((0, 42, 93, 173))
    stored = b"\x78\x01\x01" + struct.pack("<HH", len(row), len(row) ^ 0xFFFF) + row
    compressed = stored + struct.pack(">I", zlib.adler32(row))
    header = struct.pack(">IIBBBBB", 1, 1, 8, 2, 0, 0, 0)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header) + chunk(b"IDAT", compressed) + chunk(b"IEND", b"")


def run(service, expected_sha, helper, artifact):
    check, digest, snapshot = (helper[k] for k in ("check", "digest", "snapshot"))
    service_sha = digest(service)
    check(expected_sha is None or expected_sha == service_sha, "service SHA-256 mismatch")
    expected = fixture_png()
    file_sha = hashlib.sha256(expected).hexdigest()

    with tempfile.TemporaryDirectory(prefix="relai-backend-png-") as directory:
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
        source.write_bytes(expected)
        source.chmod(0o600)
        config = root / "config.json"
        config.write_text(json.dumps({
            "version": 7, "stateDir": str(root / "private-service-state"),
            "telemetry": {"usageReportingEnabled": False, "diagnosticsEnabled": False, "endpoint": ""},
            "workspaces": {ALIAS: {"path": str(project), "repoSlug": "fixtures/png-resource"}},
        }) + "\n", encoding="utf-8")
        config.chmod(0o600)
        env.update(REL_AI_MCP_READ_WORKSPACE=ALIAS, REL_AI_MCP_READ_PATHS=json.dumps([FILE]))
        before = snapshot(root)
        file_stat = source.lstat()
        check(stat.S_ISREG(file_stat.st_mode) and file_stat.st_nlink == 1 and digest(source) == file_sha,
              "synthetic PNG fixture identity changed")

        with subprocess.Popen([service, "--stdio", "--config", config], cwd=root, env=env,
                              stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE) as process:
            try:
                rpc = artifact["Client"](process, helper["frame"])
                discovery = rpc.request("server/discover", {})
                check(helper["PROTOCOL"] in discovery.get("supportedVersions", []), "ordinary protocol changed")
                tools = rpc.request("tools/list", {}).get("tools", [])
                readers = [tool for tool in tools if tool.get("name") == "relai_read"]
                png_option = None if len(readers) != 1 else (
                    readers[0].get("inputSchema", {}).get("properties", {}).get("asResource", {})
                )
                png_advertised = (isinstance(png_option, dict) and png_option.get("type") == "boolean"
                                  and "checked-png" in png_option.get("description", "").lower())
                if png_advertised:
                    templates = rpc.request("resources/templates/list", {}).get("resourceTemplates", [])
                    check(any(row.get("uriTemplate") == artifact["TEMPLATE"] for row in templates),
                          "the advertised PNG branch did not list the ordinary artifact template")
                    issued = rpc.request("tools/call", {"name": "relai_read", "arguments": {
                        "workspace": ALIAS, "paths": [FILE], "asResource": True,
                    }})
                    body = issued.get("structuredContent", {})
                    items = body.get("items", [])
                    links = [row for row in issued.get("content", []) if row.get("type") == "resource_link"]
                    check(issued.get("isError") is False and body.get("ok") is True
                          and body.get("workspace") == ALIAS and body.get("skipped") == []
                          and body.get("requestedCount") == body.get("returnedCount") == len(items) == len(links) == 1,
                          "the ordinary PNG resource was not issued")
                    row, link = items[0], links[0]
                    uri = link.get("uri")
                    check(isinstance(uri, str) and artifact["URI_PATTERN"].fullmatch(uri)
                          and row.get("resourceUri") == uri and body.get("resourceLink") == link,
                          "PNG resource link metadata changed")
                    check(row.get("type") == "artifact" and row.get("path") == FILE
                          and row.get("name") == link.get("name") == source.name
                          and row.get("bytes") == link.get("size") == len(expected)
                          and row.get("mimeType") == link.get("mimeType") == MIME
                          and row.get("sha256") == file_sha,
                          "issued PNG metadata did not match the exact granted file")
                    response = rpc.request("resources/read", {"uri": uri}).get("contents", [])
                    check(len(response) == 1 and response[0].get("uri") == uri
                          and response[0].get("mimeType") == MIME and isinstance(response[0].get("blob"), str),
                          "the ordinary PNG resource read did not return its bytes")
                    try:
                        received = base64.b64decode(response[0]["blob"], validate=True)
                    except ValueError:
                        raise ValueError("the ordinary PNG resource was not base64") from None
                    check(received == expected and hashlib.sha256(received).hexdigest() == file_sha,
                          "redeemed bytes did not match the generated PNG")
                replies = rpc.index
                rpc.finish()
            finally:
                if process.poll() is None:
                    process.kill()
                    process.wait(timeout=8)
        check(snapshot(root) == before and source.lstat().st_ino == file_stat.st_ino,
              "the disposable fixture or ordinary PNG identity changed")

    check(digest(service) == service_sha, "service changed during the smoke")
    result = {
        "status": "pass" if png_advertised else "not_advertised", "service_sha256": service_sha,
        "protocol": helper["PROTOCOL"], "png_catalog_advertised": png_advertised,
        "replies_before_stdin_close": replies, "clean_eof": True, "fixture_unchanged": True,
    }
    if png_advertised:
        result.update(mime_type=MIME, exact_png_bytes=len(expected), fixture_file_sha256=file_sha,
                      same_stdio_process=True, fixture_size_pixels=[1, 1], fixture_color_mode="8-bit RGB")
    return result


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
        result = run(service, args.sha256, helper, artifact)
        print(json.dumps(result, sort_keys=True))
        return 0 if result["status"] == "pass" else 2
    except (ValueError, OSError, subprocess.SubprocessError, TypeError, AttributeError, KeyError) as exc:
        print(f"Linux backend PNG smoke failed: {exc}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
