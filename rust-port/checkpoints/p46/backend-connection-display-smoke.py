#!/usr/bin/env python3
"""Verify the local-only connection display on an ordinary Dashboard.

Runs disposable dashboard-only and mounted no-grant listener fixtures.
No MCP client requests, live accounts, settings, tunnels or external services.
"""
import argparse
import hashlib
from http.client import HTTPConnection
from http.cookies import SimpleCookie
import json
import os
from pathlib import Path
import re
import secrets
import select
import stat
import subprocess
import tempfile
import time
from urllib.parse import quote

SHARED_EMPTY = ("publicBaseUrl", "bearerMcpUrl", "chatgptMcpUrl", "chatgptHealthUrl", "oauthMetadataUrl", "tunnelId")
SHARED = ("ok", "localBaseUrl", "dashboardUrl", "dashboardDataUrl", "localBearerMcpUrl", "localMcpUrl",
          *SHARED_EMPTY, "chatgptAuthMode", "authHeader", "token", "tokenFile", "profileFile",
          "permanentUrlConfigured", "tunnelProvider", "tunnelMode", "nextSteps")
MAX_WIRE = 1024 * 1024
TIMEOUT = 10


def require(condition, message):
    if not condition:
        raise ValueError(message)


def sha(path):
    digest = hashlib.sha256()
    with path.open("rb") as data:
        for block in iter(lambda: data.read(MAX_WIRE), b""):
            digest.update(block)
    return digest.hexdigest()


def snapshot(root):
    result = {}
    for p in (root, *sorted(root.rglob("*"))):
        st = p.lstat()
        result[p.relative_to(root)] = (
            st.st_dev, st.st_ino, st.st_mode, st.st_mtime_ns, st.st_ctime_ns,
            sha(p) if stat.S_ISREG(st.st_mode) else None,
        )
    return result


def request(port, route, cookie=None):
    headers = {"Connection": "close", "Accept-Encoding": "identity"}
    if cookie is not None:
        headers["Cookie"] = cookie
    conn = HTTPConnection("127.0.0.1", port, timeout=TIMEOUT)
    try:
        conn.request("GET", route, headers=headers)
        response = conn.getresponse()
        body = response.read(MAX_WIRE + 1)
        require(len(body) <= MAX_WIRE, "response exceeded the fixed smoke bound")
        return response.status, response.getheader("set-cookie"), body
    finally:
        conn.close()


def readiness(pipe):
    frame = bytearray()
    deadline = time.monotonic() + TIMEOUT
    while b"\n" not in frame:
        remaining = deadline - time.monotonic()
        require(remaining > 0 and select.select([pipe], [], [], remaining)[0], "local service readiness timeout")
        block = os.read(pipe.fileno(), 513 - len(frame))
        require(block and len(frame) + len(block) <= 512, "invalid readiness frame")
        frame.extend(block)
    require(frame.count(b"\n") == 1, "unexpected readiness frames")
    obj = json.loads(frame)
    port, bootstrap = obj.get("port"), obj.get("bootstrap")
    require(type(port) is int and 1 <= port <= 65535 and isinstance(bootstrap, str), "invalid readiness fields")
    return port, bootstrap


def fixture(root, mounted):
    root.mkdir(mode=0o700)
    env = {"PATH": "", "LC_ALL": "C.UTF-8"}
    for key in ("HOME", "TMPDIR", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME", "XDG_STATE_HOME", "XDG_RUNTIME_DIR"):
        directory = root / key.lower()
        directory.mkdir(mode=0o700)
        env[key] = str(directory)
    state = root / "synthetic-state"
    state.mkdir(mode=0o700)
    path = root / "synthetic-config.json"
    path.write_text(json.dumps({"version": 7, "stateDir": str(state), "workspaces": {},
                     "telemetry": {"diagnosticsEnabled": False, "usageReportingEnabled": False, "endpoint": ""}})
                     + "\n", encoding="utf-8")
    path.chmod(0o600)
    env["REL_AI_MCP_CONFIG"] = str(path)
    if mounted:
        env["REL_AI_MCP_TOKEN"] = secrets.token_hex(32)
    return env,path,state


def expected_shared(base, state, mounted):
    return {
        "ok": True, "localBaseUrl": base, "dashboardUrl": base + "/dashboard",
        "dashboardDataUrl":base + "/api/dashboard/v10?limit=100&requireHttpToken=0",
        "localBearerMcpUrl":base + "/mcp" if mounted else "",
        "localMcpUrl":base + "/mcp" if mounted else "",
        **{key:"" for key in SHARED_EMPTY},
        "chatgptAuthMode":"OpenAI Secure MCP Tunnel; the local hop uses Rel.AI bearer authentication.",
        "authHeader":"Authorization: Bearer <REL_AI_MCP_TOKEN>" if mounted else "not configured",
        "token":"set" if mounted else "missing",
        "tokenFile":str(state/".env"),"profileFile":str(state/"connection.json"),
        "permanentUrlConfigured":False,"tunnelProvider":"openai-secure-mcp","tunnelMode":"not configured","nextSteps":[],
    }


def connection_projection(connection, mounted):
    require(connection.get("status")==("ready" if mounted else "stopped"),"local listener state does not match the managed role")
    require(connection.get("activityStatus")=="stopped","unobserved connection reported live activity")
    require(connection.get("currentActiveToolCount")==0 and connection.get("externallyVisibleToolCount")==0,
            "no-grant listener advertised an unobserved tool set")
    require(connection.get("activeRequestCount")==0 and connection.get("lastRequestAt") is None,
            "unobserved client requests appeared in a fresh local fixture")
    require(connection.get("lastAuthenticatedAt") is None and connection.get("lastPrincipal")=="",
            "fresh display claimed a connected principal")
    require(connection.get("recentEvents")==[] and all(type(v) is int and v==0 for v in connection["metrics"].values()),
            "fresh no-client metrics unexpectedly claimed activity")
    return {key:connection[key] for key in ("status","activityStatus","currentActiveToolCount",
                                           "externallyVisibleToolCount","activeRequestCount",
                                           "lastRequestAt","lastAuthenticatedAt","lastPrincipal","recentEvents","metrics")}


def auth_projection(authentication, mounted):
    require(authentication.get("status")=="awaiting_authentication"
            and authentication.get("staticBearerConfigured") is mounted
            and authentication.get("lastAuthenticatedAt") is None
            and authentication.get("lastAuthenticationFailureAt") is None
            and authentication.get("authMode")=="", "unverified authentication status changed")


def observe(service, assets, root, mounted):
    env,config,state = fixture(root,mounted)
    before=snapshot(root)
    params=[str(service),"--public",str(assets),"--port","0","--managed"]
    if mounted:
        params+=["--mcp-config",str(config)]
    with subprocess.Popen(params,cwd=root,env=env,stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=subprocess.PIPE) as process:
        try:
            port,bootstrap=readiness(process.stdout)
            status,header,_=request(port,"/dashboard?bootstrap="+quote(bootstrap,safe=""))
            require(status==200 and header,"ordinary fixture Dashboard startup failed")
            jar=SimpleCookie()
            jar.load(header)
            require(len(jar)==1,"unexpected disposable Dashboard session")
            (key,)=jar.keys()
            cookie=f"{key}={jar[key].value}"
            for _ in range(2):
                status,_,raw=request(port,"/api/connection",cookie)
                require(status==200,"ordinary local connection view unavailable")
                if mounted:
                    require(env["REL_AI_MCP_TOKEN"].encode() not in raw,"connection response exposed fixture credential")
                direct=json.loads(raw)
                exact=expected_shared(f"http://127.0.0.1:{port}",state,mounted)
                require({key:direct[key] for key in SHARED}==exact,"ordinary direct connection labels changed")
                auth_projection(direct["mcpAuthentication"],mounted)
                direct_status=connection_projection(direct["mcpConnection"],mounted)
                status,_,raw=request(port,"/api/dashboard/v10?limit=100&requireHttpToken=0",cookie)
                require(status==200,"ordinary Dashboard snapshot unavailable")
                if mounted:
                    require(env["REL_AI_MCP_TOKEN"].encode() not in raw,"Dashboard exposed fixture credential")
                dashboard=json.loads(raw)
                context=dashboard["connectionState"]
                require(context["localService"]["status"]==("running" if mounted else "stopped")
                        and context["publicEndpoint"]["status"]=="disabled"
                        and context["chatgptReadiness"]["status"]=="unavailable",
                        "local listener state leaked into remote readiness")
                if mounted:
                    exact["authHeader"]="configured"
                require({key:dashboard["connection"][key] for key in SHARED}==exact,"Dashboard connection labels differ")
                require("localReadVerified" not in direct and "localReadVerified" not in dashboard["connection"],
                        "unobserved no-grant request was reported")
                require(not dashboard["tools"] and dashboard["toolCount"]==0,"fresh no-grant Dashboard reported tools")
                require(direct_status==connection_projection(dashboard["mcpConnection"],mounted),
                        "direct and Dashboard connection state disagree")
                auth_projection(dashboard["mcpAuthentication"],mounted)
            process.stdin.close()
            require(process.wait(timeout=TIMEOUT)==0,"managed service did not quit cleanly")
            require(process.stdout.read(1)==process.stderr.read(1)==b"","unexpected managed output")
        finally:
            if process.poll() is None:
                process.kill()
                process.wait(timeout=TIMEOUT)
    require(snapshot(root)==before,"connection display altered its fixture")
    return {"local_listener_mounted":mounted,"local_listener_status":direct_status["status"],
            "public_endpoint_status":"disabled","chatgpt_readiness":"unavailable","observed_mcp_requests":0,
            "direct_and_snapshot_read_pairs":2,"fixture_unchanged":True}


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--service",type=Path,required=True)
    parser.add_argument("--sha256",required=True)
    parser.add_argument("--assets",type=Path,required=True)
    args=parser.parse_args()
    try:
        service,assets=(p.resolve(strict=True) for p in (args.service,args.assets))
        require(re.fullmatch("[0-9a-f]{64}",args.sha256) is not None,"expected lowercase SHA-256")
        require(service.is_file() and os.access(service,os.X_OK) and sha(service)==args.sha256,"binary digest mismatch")
        require(assets.is_dir(),"expected existing public asset directory")
        with tempfile.TemporaryDirectory(prefix="relai-local-connection-display-smoke-") as temp:
            r=Path(temp)
            views=[observe(service,assets,r/name,mounted) for name,mounted in
                   (("dashboard-only",False),("mounted-discovery-only",True))]
        require(sha(service)==args.sha256,"service changed")
        print(json.dumps({"status":"pass","service_sha256":args.sha256,"cases":views,
                          "scope":"read-only local connection display; no MCP clients or remote initialization"},sort_keys=True))
    except (OSError,ValueError,KeyError,TypeError,subprocess.SubprocessError) as exc:
        raise SystemExit(f"Dashboard connection display smoke failed: {exc}")


if __name__=="__main__":
    main()
