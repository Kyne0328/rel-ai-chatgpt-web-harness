#!/usr/bin/env python3
"""Verify read-only onboarding status on fresh or configured synthetic profiles.

Only normal Dashboard GETs are used. No onboarding/state record is seeded,
persisted or migrated, and no setup action or account is contacted.
"""
import argparse
import hashlib
from http.client import HTTPConnection
from http.cookies import SimpleCookie
import json
import os
from pathlib import Path
import re
import select
import stat
import subprocess
import tempfile
import time
from urllib.parse import quote


def expected(configured):
    return {"completed":configured,"skipped":False,"migrated":configured,"source":"",
            "handoffPending":False,"needsOnboarding":not configured}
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


def fixture(root, configured):
    root.mkdir(mode=0o700)
    env={"PATH":"","LC_ALL":"C.UTF-8"}
    for key in ("HOME", "TMPDIR", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME", "XDG_STATE_HOME", "XDG_RUNTIME_DIR"):
        directory=root/key.lower()
        directory.mkdir(mode=0o700)
        env[key]=str(directory)
    state=root/"setup-config"
    state.mkdir(mode=0o700)
    cfg=state/"config.json"
    projects={}
    if configured:
        folder=root/"empty-configured-folder"
        folder.mkdir(mode=0o700)
        projects["fixture"]={"path":str(folder)}
    cfg.write_text(json.dumps({"version":7,"stateDir":str(state),"workspaces":projects,
                   "telemetry":{"diagnosticsEnabled":False,"usageReportingEnabled":False,"endpoint":""}})
                   + "\n",encoding="utf-8")
    cfg.chmod(0o600)
    env["REL_AI_MCP_CONFIG"]=str(cfg)
    return env,state


def observe(service, assets, root, configured):
    env,state=fixture(root,configured)
    before=snapshot(root)
    require(sorted(p.name for p in state.iterdir())==["config.json"],"unexpected initial onboarding data")
    with subprocess.Popen(
        [str(service),"--public",str(assets),"--port","0","--managed"],cwd=root,env=env,
        stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=subprocess.PIPE,
    ) as process:
        try:
            port,bootstrap=readiness(process.stdout)
            status,header,_=request(port,"/dashboard?bootstrap="+quote(bootstrap,safe=""))
            require(status==200 and header,"normal synthetic Dashboard startup failed")
            jar=SimpleCookie()
            jar.load(header)
            require(len(jar)==1,"unexpected synthetic Dashboard session")
            (key,)=jar.keys()
            cookie=f"{key}={jar[key].value}"
            want=expected(configured)
            for _ in range(2):
                status,_,raw=request(port,"/api/onboarding/status",cookie)
                require(status==200,"ordinary onboarding GET unavailable")
                require(json.loads(raw)=={"ok":True,**want},"ordinary onboarding flags differ from the read-only contract")
                status,_,raw=request(port,"/api/dashboard/v10?limit=100&requireHttpToken=0",cookie)
                require(status==200,"ordinary Dashboard status unavailable")
                value=json.loads(raw)
                require(value["ok"] is True and value["counts"]["workspaces"]==int(configured),"wrong fixture configuration")
                require(value["onboarding"]==want,"Dashboard and direct onboarding status disagree")
            process.stdin.close()
            require(process.wait(timeout=TIMEOUT)==0,"managed service did not quit on stdin EOF")
            require(process.stdout.read(1)==process.stderr.read(1)==b"","unexpected process output")
        finally:
            if process.poll() is None:
                process.kill()
                process.wait(timeout=TIMEOUT)
    require(snapshot(root)==before and sorted(p.name for p in state.iterdir())==["config.json"],
            "read-only onboarding status created or altered fixture data")
    return {"configured":configured,"direct_and_dashboard_get_pairs":2,"status":want,
            "fixture_unchanged":True,"onboarding_store_created":False}


def main():
    flags=argparse.ArgumentParser(description=__doc__)
    flags.add_argument("--service",type=Path,required=True)
    flags.add_argument("--sha256",required=True)
    flags.add_argument("--assets",type=Path,required=True)
    args=flags.parse_args()
    try:
        service,assets=(p.resolve(strict=True) for p in (args.service,args.assets))
        require(re.fullmatch("[0-9a-f]{64}",args.sha256) is not None,"expected lowercase SHA-256")
        require(service.is_file() and os.access(service,os.X_OK) and sha(service)==args.sha256,"service digest mismatch")
        require(assets.is_dir(),"expected public release assets")
        with tempfile.TemporaryDirectory(prefix="relai-readonly-onboarding-smoke-") as tmp:
            root=Path(tmp)
            rows=[observe(service,assets,root/name,configured) for name,configured in
                  (("fresh",False),("configured",True))]
        require(sha(service)==args.sha256,"service changed")
        print(json.dumps({"status":"pass","service_sha256":args.sha256,"cases":rows},sort_keys=True))
    except (OSError,ValueError,TypeError,KeyError,subprocess.SubprocessError) as exc:
        raise SystemExit(f"Read-only onboarding status smoke failed: {exc}")


if __name__=="__main__":
    main()
