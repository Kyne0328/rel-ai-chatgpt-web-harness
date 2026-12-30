#!/usr/bin/env python3
"""Run asset-free stdio smokes and optionally verify the local public HTTP transport."""
import argparse
import http.client
import json
import os
from pathlib import Path
import queue
import runpy
import select
import shutil
import socket
import subprocess
import sys
import tempfile
import threading
import time

TIMEOUT = 8
READY_LIMIT = 512
DISCOVERY_STDERR_LIMIT = 4096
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
    version = helper["expected_release_version"]()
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
                              and data.get("version") == version and data.get("transports") == []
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


class DiscoveryReadinessError(ValueError):
    pass


def windows_discovery_ready(ready):
    if ready is None:
        raise DiscoveryReadinessError("timeout")
    if not ready:
        raise DiscoveryReadinessError("empty")
    if len(ready) > READY_LIMIT:
        raise DiscoveryReadinessError("oversize")
    if not ready.endswith(b"\n"):
        raise DiscoveryReadinessError("incomplete")
    try:
        frame = json.loads(ready)
    except ValueError:
        raise DiscoveryReadinessError("invalid-json") from None
    port = frame.get("port") if isinstance(frame, dict) else None
    if type(port) is not int or not 1 <= port <= 65535:
        raise DiscoveryReadinessError("invalid-port")
    return port


def windows_discovery_stderr(stream):
    stream.seek(0)
    observed = stream.read(DISCOVERY_STDERR_LIMIT + 1)
    if len(observed) > DISCOVERY_STDERR_LIMIT:
        return "over-limit"
    if not observed:
        return "empty"
    # Only label the fixed startup errors owned by the staged service.
    # Never print stderr, including the suffix of an asset error.
    categories = (
        (b'Error: "Verified Windows MCP configuration is unavailable."', "owned-profile"),
        (b'Error: "Local MCP requires an owner-provided REL_AI_MCP_TOKEN."', "missing-bearer"),
        (b'Error: "The normal local MCP listener requires a strong visible ASCII bearer token.', "invalid-bearer"),
        (b'Error: "Unexpected service arguments.', "arguments"),
        (b'Error: "Unsupported release asset manifest', "asset-manifest"),
        (b'Error: "Invalid release asset manifest', "asset-manifest"),
        (b'Error: "Invalid release asset path', "asset-path"),
        (b'Error: "Unexpected release asset bytes:', "asset-content"),
        (b'Error: Os { code:', "os-error"),
    )
    lines = observed.splitlines()
    matched = {label for prefix, label in categories
               if any(line.startswith(prefix) for line in lines)}
    profile_stages = (
        "absolute-path", "home-context", "cwd-context", "location",
        "primary-missing", "primary-path", "primary-denied", "primary-read", "version",
    )
    matched.update(
        f"owned-profile-{stage}" for stage in profile_stages
        if f'Error: "Windows discovery profile refused: {stage}."'.encode("ascii") in lines
    )
    return next(iter(matched)) if len(matched) == 1 else "other"


def windows_discovery_smoke(service, assets, helper):
    fixed_assets(assets)
    # The installed gate's fixture-owner wrapper supplies a fresh TMPDIR with
    # an inheritable TokenUser ACL. CPython TemporaryDirectory uses mkdir(0700)
    # on Windows, replacing that inheritance with OWNER RIGHTS. Config custody
    # deliberately refuses that writable SID, so use a normal inheriting child.
    fixture_temp = os.environ.get("TMPDIR")
    check(fixture_temp and Path(fixture_temp).is_absolute(),
          "Windows discovery requires the fixture-owner wrapper's temporary directory")
    root = Path(fixture_temp).resolve(strict=True) / "relai-native-windows-discovery"
    root.mkdir()  # Exclusive creation; never use or remove a pre-existing child.
    try:
        home = root / "home"
        profile = home / ".rel-ai-mcp"
        profile.mkdir(parents=True)
        config = profile / "config.json"
        config.write_text('{"version":7,"workspaces":{}}\n', encoding="utf-8")
        token = "inert-windows-discovery-test-only-1234"
        env = {key: os.environ[key] for key in ("SystemRoot", "WINDIR") if key in os.environ}
        env.update(USERPROFILE=str(home), HOME=str(home), TMP=str(root), TEMP=str(root),
                   REL_AI_MCP_TOKEN=token)
        before = helper["snapshot"](root)

        def argv(port, *, candidate=True, selected=config):
            base = [service, "--public", assets, "--port", str(port), "--managed"]
            return [*base, "--mcp-config", selected] if candidate else base

        def refusal(command, fixture_env):
            result = subprocess.run(command, cwd=root, env=fixture_env, input=b"",
                                    stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                                    timeout=TIMEOUT, check=False)
            check(result.returncode != 0 and result.stdout == b"",
                  "invalid Windows discovery launch reached private readiness")

        def rpc(port, method, args, bearer=token, target="/mcp"):
            revision = helper["CLIENT"]["io.modelcontextprotocol/protocolVersion"]
            headers = {"Host": f"127.0.0.1:{port}", "Content-Type": "application/json",
                       "Mcp-Protocol-Version": revision, "Mcp-Method": method}
            if bearer is not None:
                headers["Authorization"] = "Bearer " + bearer
            if method == "tools/call":
                headers["Mcp-Name"] = args["name"]
            conn = http.client.HTTPConnection("127.0.0.1", port, timeout=TIMEOUT)
            try:
                conn.request("POST", target, body=helper["frame"](19, method, args), headers=headers)
                response = conn.getresponse()
                data = response.read(WIRE_LIMIT + 1)
                check(len(data) <= WIRE_LIMIT, "Windows discovery response exceeded smoke limit")
                return response.status, response.getheader("WWW-Authenticate"), json.loads(data)
            finally:
                conn.close()

        def exercise(*, candidate):
            role = "candidate" if candidate else "default"
            # A separate private spool keeps startup stderr out of both the HTTP
            # fixture snapshot and the readable stdout readiness protocol.
            with (tempfile.TemporaryFile(dir=root.parent) as stderr,
                  subprocess.Popen(argv(0, candidate=candidate), cwd=root, env=env,
                                   stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                   stderr=stderr) as process):
                startup_issue = None
                output = queue.Queue(maxsize=1)
                # Windows select() only handles sockets, not subprocess pipes.
                reader = threading.Thread(
                    target=lambda: output.put(process.stdout.readline(READY_LIMIT + 1)), daemon=True)
                reader.start()
                try:
                    try:
                        ready = output.get(timeout=TIMEOUT)
                    except queue.Empty:
                        ready = None
                    port = windows_discovery_ready(ready)
                    status, _, body = rpc(port, "server/discover", {})
                    if not candidate:
                        check(status == 405 and "jsonrpc" not in body,
                              "the default Windows service unexpectedly mounted MCP")
                    else:
                        result = body.get("result", {})
                        check(status == 200 and body.get("id") == 19 and result.get("capabilities") == {}
                              and result.get("supportedVersions") ==
                              [helper["CLIENT"]["io.modelcontextprotocol/protocolVersion"]]
                              and result.get("_meta", {}).get(
                                  "io.modelcontextprotocol/serverInfo", {}).get("name") == "rel-ai-mcp",
                              "Windows discovery advertised an unavailable capability")
                        for denied in (None, "inert-other-discovery-test-only-1234"):
                            status, challenge, body = rpc(port, "server/discover", {}, denied)
                            check(status == 401 and challenge == "Bearer"
                                  and body.get("error", {}).get("code") == -32001,
                                  "Windows discovery accepted a missing or foreign bearer")
                        status, _, body = rpc(port, "server/discover", {}, target="/mcp?extra=1")
                        check(status == 403 and body.get("error", {}).get("code") == -32000,
                              "Windows discovery bypassed normal loopback admission")
                        for tool, action in (("relai_work", "begin"), ("relai_desktop", "clipboard_read")):
                            status, _, body = rpc(port, "tools/call", {"name": tool,
                                                                    "arguments": {"action": action}})
                            check(status == 200 and body.get("error", {}).get("code") == -32601,
                                  "discovery-only Windows owner admitted an effect")
                        refusal(argv(port), env)  # A second owner on this same listener is refused.
                        check(helper["snapshot"](root) == before,
                              "serving discovery created or changed profile files or sidecars")
                    process.stdin.close()
                    check(process.wait(timeout=TIMEOUT) == 0, "Windows discovery did not drain on EOF")
                    with socket.socket() as probe:
                        probe.settimeout(1)
                        check(probe.connect_ex(("127.0.0.1", port)) != 0,
                              "the retired Windows listener is still live")
                except DiscoveryReadinessError as exc:
                    code = process.poll()
                    exit_state = "running" if code is None else "exit-zero" if code == 0 else "exit-nonzero"
                    startup_issue = (str(exc), exit_state)
                finally:
                    if process.poll() is None:
                        process.kill()
                        process.wait(timeout=TIMEOUT)
                    reader.join(timeout=TIMEOUT)
                if startup_issue:
                    frame, exit_state = startup_issue
                    raise ValueError(f"Windows discovery readiness failed: case={role} frame={frame} "
                                     f"child={exit_state} stderr={windows_discovery_stderr(stderr)}")

        refusal(argv(0, selected=profile / "missing.json"), env)
        refusal(argv(0), {key: value for key, value in env.items() if key != "REL_AI_MCP_TOKEN"})
        refusal(argv(0) + ["--work-copy", root / "forbidden"], env)
        exercise(candidate=False)
        exercise(candidate=True)
        check(helper["snapshot"](root) == before, "Windows discovery modified fixture state")
    finally:
        shutil.rmtree(root)
    return {"status": "pass", "loopback_discovery_only": True, "clean_eof": True,
            "authenticated": True, "fixture_unchanged": True, "writer_started": False}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("service", type=Path, help="path to the compiled relai-service")
    parser.add_argument("--assets", type=Path, help="optional matched dashboard public directory")
    parser.add_argument("--sha256", help="optional expected SHA-256 of the service")
    args = parser.parse_args()
    try:
        windows = sys.platform == "win32"
        check(windows or sys.platform.startswith("linux"), "this smoke targets Linux and Windows")
        service = args.service.resolve(strict=True)
        check(service.is_file() and os.access(service, os.X_OK), "service must be an executable file")
        if args.sha256 is not None:
            check(len(args.sha256) == 64 and all(c in "0123456789abcdef" for c in args.sha256),
                  "expected SHA-256 must contain 64 lowercase hexadecimal characters")
        scripts = Path(__file__).resolve().parent
        helper = runpy.run_path(str(scripts / "backend-smoke.py"))
        binary_sha = helper["digest"](service)
        check(args.sha256 is None or args.sha256 == binary_sha, "service SHA-256 mismatch")
        if windows:
            check(args.assets is not None, "Windows discovery needs the matched release assets")
            result = windows_discovery_smoke(service, args.assets.resolve(strict=True), helper)
            check(helper["digest"](service) == binary_sha, "service changed during the smoke")
            print(json.dumps({**result, "service_sha256": binary_sha}, sort_keys=True))
            return 0
        granted = runpy.run_path(str(scripts / "backend-granted-read-smoke.py"))
        result = {
            "status": "pass", "service_sha256": binary_sha,
            "metadata_stdio": helper["run"](service, binary_sha),
            "granted_read_stdio": granted["run"](service, binary_sha, helper),
            "public_http": (http_smoke(service, args.assets.resolve(strict=True), helper)
                            if args.assets is not None else {"status": "not_requested"}),
        }
        check(helper["digest"](service) == binary_sha, "service changed during the smoke")
        print(json.dumps(result, sort_keys=True))
    except (ValueError, OSError, subprocess.SubprocessError, KeyError, TypeError, AttributeError,
            queue.Empty) as exc:
        print(f"Backend transport smoke failed: {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
