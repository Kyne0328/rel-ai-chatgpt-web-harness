#!/usr/bin/env python3
"""Run asset-free stdio smokes and optionally verify the local public HTTP transport."""
import argparse
import json
import os
from pathlib import Path
import runpy
import select
import socket
import subprocess
import sys
import tempfile
import time

TIMEOUT = 8
READY_LIMIT = 512
WIRE_LIMIT = 1024 * 1024 + 8192
ROUTES = {
    "/health": (None, "application/json", "no-store"),
    "/favicon.ico": ("assets/favicon.ico", "image/x-icon", "private, max-age=60"),
    "/assets/relai-logo-192.png": ("assets/relai-logo-192.png", "image/png", "private, max-age=60"),
    "/public/dashboard-app.js": ("dashboard-app.js", "application/javascript; charset=utf-8", "private, max-age=60"),
}


def check(condition, message):
    if not condition:
        raise ValueError(message)


def ready_port(stdout):
    deadline = time.monotonic() + TIMEOUT
    frame = bytearray()
    while b"\n" not in frame:
        left = deadline - time.monotonic()
        check(left > 0 and select.select([stdout], [], [], left)[0], "HTTP readiness timed out")
        chunk = os.read(stdout.fileno(), READY_LIMIT + 1 - len(frame))
        check(chunk, "the service exited before HTTP readiness; check the matched release assets")
        frame.extend(chunk)
        check(len(frame) <= READY_LIMIT, "HTTP readiness exceeded size limit")
    check(frame.endswith(b"\n") and frame.count(b"\n") == 1, "unexpected HTTP readiness frame count")
    # The private readiness frame also carries a bootstrap. Never use it or
    # write it to diagnostics: this smoke only requests the public surfaces.
    port = json.loads(frame).get("port")
    check(type(port) is int and 1 <= port <= 65535, "invalid local HTTP readiness port")
    return port


def request(port, method, route):
    deadline = time.monotonic() + TIMEOUT
    data = bytearray()
    with socket.create_connection(("127.0.0.1", port), timeout=TIMEOUT) as conn:
        conn.sendall(
            f"{method} {route} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n".encode("ascii")
        )
        while True:
            remaining = deadline - time.monotonic()
            check(remaining > 0, "local HTTP response timed out")
            conn.settimeout(remaining)
            chunk = conn.recv(8192)
            if not chunk:
                break
            data.extend(chunk)
            check(len(data) <= WIRE_LIMIT, "local HTTP response exceeded smoke limit")
    header, separator, body = bytes(data).partition(b"\r\n\r\n")
    lines = header.split(b"\r\n")
    check(bool(separator) and lines[0].split(b" ", 2)[:2] == [b"HTTP/1.1", b"200"],
          f"{method} {route} did not return HTTP 200")
    headers = {}
    for line in lines[1:]:
        name, sep, value = line.partition(b":")
        check(bool(sep), "invalid HTTP response header")
        headers.setdefault(name.decode("ascii").lower(), []).append(value.strip().decode("latin-1"))
    return headers, body


def fixture_env(root):
    folders = {"HOME": "home", "TMPDIR": "tmp", "XDG_CONFIG_HOME": "config",
               "XDG_DATA_HOME": "data", "XDG_CACHE_HOME": "cache",
               "XDG_STATE_HOME": "state", "XDG_RUNTIME_DIR": "runtime"}
    env = {"PATH": "", "LC_ALL": "C"}
    for key, dirname in folders.items():
        folder = root / dirname
        folder.mkdir(mode=0o700)
        env[key] = str(folder)
    config = root / "version-seven.json"
    config.write_text(json.dumps({
        "version": 7, "stateDir": str(root / "private-service-state"), "workspaces": {},
        "telemetry": {"usageReportingEnabled": False, "diagnosticsEnabled": False, "endpoint": ""},
    }) + "\n", encoding="utf-8")
    config.chmod(0o600)
    env["REL_AI_MCP_CONFIG"] = str(config)
    return env


def fixed_assets(assets):
    names = [file for file, _, _ in ROUTES.values() if file is not None] + ["dashboard-generated-manifest.json"]
    known = {}
    for name in names:
        path = assets / name
        check(path.is_file() and path.resolve(strict=True) == path, f"missing matched release asset: {name}")
        with path.open("rb") as src:
            content = src.read(1024 * 1024 + 1)
        check(0 < len(content) <= 1024 * 1024, f"unexpected release asset size: {name}")
        known[name] = content
    return known


def http_smoke(service, assets, helper):
    expected = fixed_assets(assets)
    with tempfile.TemporaryDirectory(prefix="relai-backend-public-http-") as directory:
        root = Path(directory).resolve()
        env = fixture_env(root)
        before = helper["snapshot"](root)
        with subprocess.Popen(
            [service, "--public", assets, "--port", "0", "--managed"], cwd=root, env=env,
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
        ) as process:
            try:
                port = ready_port(process.stdout)
                observed = {}
                for route, (asset, content_type, cache_control) in ROUTES.items():
                    get_headers, get_body = request(port, "GET", route)
                    head_headers, head_body = request(port, "HEAD", route)
                    check(head_body == b"", f"HEAD {route} carried wire body bytes")
                    for headers in (get_headers, head_headers):
                        types = headers.get("content-type", [])
                        # The health representation may include an explicit UTF-8
                        # charset. Static asset media types stay anchored.
                        matching_type = (types == [content_type] if asset is not None else
                                         len(types) == 1 and types[0].split(";", 1)[0].strip().lower() == content_type)
                        check(matching_type and headers.get("cache-control") == [cache_control],
                              f"public response metadata changed: {route}")
                        if asset is not None:
                            check(headers.get("x-content-type-options") == ["nosniff"],
                                  f"public asset metadata changed: {route}")
                    if asset is None:
                        data = json.loads(get_body)
                        check(data.get("ok") is True and data.get("serverStatus") == "stopped"
                              and data.get("version") == "1.3.0" and data.get("transports") == []
                              and data.get("activeToolCount") == 0, "ordinary local health metadata changed")
                    else:
                        check(get_body == expected[asset], f"public GET bytes changed: {route}")
                        length = [str(len(get_body))]
                        check(get_headers.get("content-length") == length
                              and head_headers.get("content-length") == length,
                              f"public HEAD representation length disagrees with GET: {route}")
                    observed[route] = {"get": 200, "head": 200, "get_body_bytes": len(get_body), "head_wire_body_bytes": 0}
                    if asset is None:
                        # Treat bytes-on-wire and announced representation
                        # length independently. Compare framing by observation
                        # without freezing the P30 charset or trailing LF.
                        observed[route]["framing_observed"] = {
                            "get_content_type": get_headers["content-type"][0],
                            "get_final_lf": get_body.endswith(b"\n"),
                            "head_content_length": head_headers.get("content-length", []),
                        }
                process.stdin.close()
                check(process.wait(timeout=TIMEOUT) == 0, "managed HTTP service did not quit cleanly at EOF")
                check(not process.stdout.read(1) and not process.stderr.read(1), "unexpected service output after readiness")
            finally:
                if process.poll() is None:
                    process.kill()
                    process.wait(timeout=TIMEOUT)
        check(helper["snapshot"](root) == before, "disposable HTTP fixture changed")
    check(fixed_assets(assets) == expected, "selected manifest or asset bytes changed during the smoke")
    return {
        "status": "pass", "routes": observed, "loopback_only": True, "clean_eof": True,
        "sampled_assets_unchanged": True, "fixture_unchanged": True,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("service", type=Path, help="path to the compiled Linux relai-service")
    parser.add_argument("--assets", type=Path, help="optional matched dashboard public directory")
    parser.add_argument("--sha256", help="optional expected SHA-256 of the service")
    args = parser.parse_args()
    try:
        check(sys.platform.startswith("linux"), "this smoke targets Linux")
        service = args.service.resolve(strict=True)
        check(service.is_file() and os.access(service, os.X_OK), "service must be an executable file")
        if args.sha256 is not None:
            check(len(args.sha256) == 64 and all(c in "0123456789abcdef" for c in args.sha256),
                  "expected SHA-256 must contain 64 lowercase hexadecimal characters")
        scripts = Path(__file__).resolve().parent
        helper = runpy.run_path(str(scripts / "backend-smoke.py"))
        granted = runpy.run_path(str(scripts / "backend-granted-read-smoke.py"))
        binary_sha = helper["digest"](service)
        check(args.sha256 is None or args.sha256 == binary_sha, "service SHA-256 mismatch")
        result = {
            "status": "pass", "service_sha256": binary_sha,
            "metadata_stdio": helper["run"](service, binary_sha),
            "granted_read_stdio": granted["run"](service, binary_sha, helper),
            "public_http": (http_smoke(service, args.assets.resolve(strict=True), helper)
                            if args.assets is not None else {"status": "not_requested"}),
        }
        check(helper["digest"](service) == binary_sha, "service changed during the smoke")
        print(json.dumps(result, sort_keys=True))
    except (ValueError, OSError, subprocess.SubprocessError, KeyError, TypeError, AttributeError) as exc:
        print(f"Linux backend transport smoke failed: {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
