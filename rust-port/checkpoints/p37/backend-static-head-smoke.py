#!/usr/bin/env python3
"""Compare ordinary public HTTP responses on two pinned local Rust services.

Supply the known pre-fix service, the candidate service, and the same supported
dashboard public assets directory. Uses only Python's standard library.
All requests go to a disposable loopback listener; no accounts are accessed.
"""
import argparse
from contextlib import contextmanager
from dataclasses import dataclass
import hashlib
from http.client import HTTPConnection
import json
import os
from pathlib import Path
import re
import select
import subprocess
import sys
import tempfile
import time

ASSETS = {
    "/favicon.ico": ("assets/favicon.ico", "image/x-icon", "private, max-age=60"),
    "/assets/relai-logo-192.png": ("assets/relai-logo-192.png", "image/png", "private, max-age=60"),
    "/public/dashboard-app.js": ("dashboard-app.js", "application/javascript; charset=utf-8", "private, max-age=60"),
    "/public/dashboard.css": ("dashboard.css", "text/css; charset=utf-8", "private, max-age=60"),
    "/public/dashboard-assets/activity-filter-worker-DJr3Sfu5.js": (
        "dashboard-assets/activity-filter-worker-DJr3Sfu5.js",
        "application/javascript; charset=utf-8",
        "public, max-age=31536000, immutable",
    ),
}
HEADERS = (
    "accept-ranges", "cache-control", "content-encoding", "content-length",
    "content-range", "content-security-policy", "content-type", "etag",
    "location", "referrer-policy", "set-cookie", "transfer-encoding",
    "vary", "x-content-type-options",
)
CONTROLS = (
    ("GET", "/public/missing-static-head-smoke-fixture.txt", 404),
    ("HEAD", "/public/missing-static-head-smoke-fixture.txt", 404),
    ("GET", "/health", 200),
    ("HEAD", "/health", 200),
    ("GET", "/dashboard", 401),
    ("HEAD", "/dashboard", 405),
)
BLOCK = 1024 * 1024
TIMEOUT = 10


def require(condition, message):
    if not condition:
        raise ValueError(message)


def identity(binary, expected):
    require(
        re.fullmatch(r"[0-9a-f]{64}", expected) is not None,
        "expected a lowercase SHA-256 for each executable",
    )
    require(binary.is_file() and os.access(binary, os.X_OK), "expected a regular executable")
    digest = hashlib.sha256()
    with binary.open("rb") as source:
        for block in iter(lambda: source.read(BLOCK), b""):
            digest.update(block)
    actual = digest.hexdigest()
    require(actual == expected, "executable digest mismatch")
    return actual


def asset_bytes(root):
    result = {}
    for route, (label, _, _) in ASSETS.items():
        path = root / label
        require(
            path.resolve(strict=True) == path and path.is_file(),
            "expected an exact asset from the supported public graph: " + label,
        )
        with path.open("rb") as source:
            content = source.read(BLOCK + 1)
        require(0 < len(content) <= BLOCK, "unexpected asset size: " + label)
        result[route] = content
    return result


def ready_port(pipe):
    deadline = time.monotonic() + TIMEOUT
    line = bytearray()
    while b"\n" not in line:
        left = deadline - time.monotonic()
        require(left > 0 and select.select([pipe], [], [], left)[0], "managed listener was not ready in time")
        chunk = os.read(pipe.fileno(), 513 - len(line))
        require(chunk, "service quit before the local listener was ready")
        line.extend(chunk)
        require(len(line) <= 512 and line.count(b"\n") <= 1, "invalid readiness frame")
    # The other readiness fields are private. Never record or use them.
    port = json.loads(line).get("port")
    require(type(port) is int and 1 <= port <= 65535, "invalid readiness port")
    return port


@contextmanager
def listener(binary, assets, scratch):
    scratch.mkdir(mode=0o700)
    env = {"PATH": "", "LC_ALL": "C"}
    for key in (
        "HOME", "TMPDIR", "XDG_CONFIG_HOME", "XDG_DATA_HOME",
        "XDG_CACHE_HOME", "XDG_STATE_HOME", "XDG_RUNTIME_DIR",
    ):
        directory = scratch / key.lower()
        directory.mkdir(mode=0o700)
        env[key] = str(directory)
    config = scratch / "synthetic-config.json"
    config.write_text(
        json.dumps(
            {
                "version": 7,
                "stateDir": str(scratch / "state"),
                "workspaces": {},
                "telemetry": {"diagnosticsEnabled": False, "usageReportingEnabled": False, "endpoint": ""},
            }
        )
        + "\n",
        encoding="utf-8",
    )
    config.chmod(0o600)
    env["REL_AI_MCP_CONFIG"] = str(config)
    with subprocess.Popen(
        [str(binary), "--public", str(assets), "--port", "0", "--managed"],
        cwd=scratch,
        env=env,
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
    ) as process:
        try:
            yield ready_port(process.stdout)
            process.stdin.close()
            require(process.wait(timeout=TIMEOUT) == 0, "service did not quit cleanly when stdin closed")
            require(process.stdout.read(1) == b"" and process.stderr.read(1) == b"", "unexpected service output")
        finally:
            if process.poll() is None:
                process.kill()
                process.wait(timeout=TIMEOUT)


@dataclass(frozen=True)
class Response:
    status: int
    headers: dict
    body: bytes


def request(port, path, method, with_range=False):
    request_headers = {"Connection": "close", "Accept-Encoding": "identity"}
    if with_range:
        request_headers["Range"] = "bytes=1-3"
    conn = HTTPConnection("127.0.0.1", port, timeout=TIMEOUT)
    try:
        conn.request(method, path, headers=request_headers)
        raw = conn.getresponse()
        response = raw.read(BLOCK + 1)
        require(len(response) <= BLOCK, "response exceeded the smoke limit")
        return Response(raw.status, {field: raw.getheader(field) for field in HEADERS}, response)
    finally:
        conn.close()


def compare(previous, candidate, source_bytes):
    rows = []
    for route, body in source_bytes.items():
        _, content_type, cache = ASSETS[route]
        for with_range in (False, True):
            g0 = request(previous, route, "GET", with_range)
            g1 = request(candidate, route, "GET", with_range)
            h0 = request(previous, route, "HEAD", with_range)
            h1 = request(candidate, route, "HEAD", with_range)
            require(g0 == g1 and g1.status == 200 and g1.body == body, f"GET representation changed: {route}")
            require(h0.status == h1.status == 200 and h0.body == h1.body == b"", f"HEAD response changed: {route}")
            require(h0.headers["content-length"] == "0", f"known pre-fix HEAD length not reproduced: {route}")
            expect_length = str(len(body))
            require(
                h1.headers["content-length"] == g1.headers["content-length"] == expect_length,
                f"candidate HEAD length does not equal the GET representation: {route}",
            )
            require(
                {k: v for k, v in h0.headers.items() if k != "content-length"}
                == {k: v for k, v in h1.headers.items() if k != "content-length"},
                f"HEAD metadata other than length changed: {route}",
            )
            require(
                all(
                    r.headers["content-type"] == content_type
                    and r.headers["cache-control"] == cache
                    and r.headers["x-content-type-options"] == "nosniff"
                    and r.headers["content-range"] is None
                    and r.headers["set-cookie"] is None
                    for r in (g0, g1, h0, h1)
                ),
                f"asset type, cache, Range, or cookie behavior changed: {route}",
            )
            rows.append(
                {
                    "path": route,
                    "range_header_sent": with_range,
                    "prior_head_content_length": 0,
                    "candidate_head_content_length": len(body),
                    "get_body_bytes": len(body),
                    "head_body_bytes": 0,
                }
            )
    for method, path, status in CONTROLS:
        old, new = request(previous, path, method), request(candidate, path, method)
        require(old.status == new.status == status and old == new, f"untouched response changed: {method} {path}")
    return {
        "asset_cases": rows,
        "unchanged_controls": [{"method": method, "path": path, "status": status} for method, path, status in CONTROLS],
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--prior", type=Path, required=True, help="executable with the known broken static HEAD length")
    parser.add_argument("--prior-sha256", required=True)
    parser.add_argument("--service", type=Path, required=True, help="candidate executable")
    parser.add_argument("--sha256", required=True, help="candidate SHA-256")
    parser.add_argument("--assets", type=Path, required=True, help="public directory supported by both executables")
    args = parser.parse_args()
    try:
        require(sys.platform.startswith("linux"), "this service smoke targets Linux")
        prior, service, assets = (item.resolve(strict=True) for item in (args.prior, args.service, args.assets))
        require(assets.is_dir(), "assets must be the dashboard public directory")
        identity(prior, args.prior_sha256)
        identity(service, args.sha256)
        before = asset_bytes(assets)
        with tempfile.TemporaryDirectory(prefix="relai-static-head-smoke-") as directory:
            root = Path(directory)
            with listener(prior, assets, root / "prior") as previous, listener(service, assets, root / "candidate") as candidate:
                result = compare(previous, candidate, before)
        identity(prior, args.prior_sha256)
        identity(service, args.sha256)
        require(asset_bytes(assets) == before, "public assets changed during the smoke")
        print(
            json.dumps(
                {
                    "status": "pass",
                    "prior_sha256": args.prior_sha256,
                    "service_sha256": args.sha256,
                    "loopback_only": True,
                    "clean_eof": True,
                    "stock_header_parity_claim": False,
                    **result,
                },
                sort_keys=True,
            )
        )
    except (OSError, ValueError, TypeError, AttributeError, subprocess.SubprocessError) as exc:
        print(f"Linux static HEAD smoke failed: {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
