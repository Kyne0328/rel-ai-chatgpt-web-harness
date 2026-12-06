#!/usr/bin/env python3
"""Check the full installed release notes HTTP representation, not an updater.

Only a disposable loopback backend is started. No desktop updater, provider,
network check, download, or installation is invoked by the test.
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

STOCK_SHA256 = "155c43bb8a91c8dada88d94f2e6556a20ea3554f52d3a8cbdf7b2eedbc663e8d"
STOCK_LENGTH = 32375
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
        return response.status, {
            "set-cookie":response.getheader("set-cookie"),
            "content-type":response.getheader("content-type"),
            "content-length":response.getheader("content-length"),
            "cache-control":response.getheader("cache-control"),
        }, body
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


def fixture(root):
    root.mkdir(mode=0o700)
    # Only the HTTP backend is launched; it has no desktop updater. Keep
    # update-check and official-build inputs explicitly off in this fixture.
    env={"PATH":"","LC_ALL":"C.UTF-8","REL_AI_MCP_DISABLE_UPDATE_CHECK":"1","REL_AI_OFFICIAL_BUILD":"0"}
    for key in ("HOME","TMPDIR","XDG_CONFIG_HOME","XDG_DATA_HOME","XDG_CACHE_HOME","XDG_STATE_HOME","XDG_RUNTIME_DIR"):
        folder=root/key.lower()
        folder.mkdir(mode=0o700)
        env[key]=str(folder)
    state=root/"state"
    state.mkdir(mode=0o700)
    config=root/"synthetic-config.json"
    config.write_text(json.dumps({"version":7,"stateDir":str(state),"workspaces":{},
                    "telemetry":{"diagnosticsEnabled":False,"usageReportingEnabled":False,"endpoint":""}})
                    + "\n",encoding="utf-8")
    config.chmod(0o600)
    env["REL_AI_MCP_CONFIG"]=str(config)
    return env


def verify_notes(headers, response):
    require(headers["content-type"]=="application/json; charset=utf-8","unexpected installed notes media type")
    require(headers["cache-control"]=="no-store","unexpected installed notes cache policy")
    require(headers["content-length"]==str(STOCK_LENGTH) and len(response)==STOCK_LENGTH,
            "unexpected installed notes representation length")
    require(response.endswith(b"\n") and hashlib.sha256(response).hexdigest()==STOCK_SHA256,
            "installed release notes bytes differ from tagged full representation")
    notes=json.loads(response)
    shape={"version","date","headline","bullets","sections"}
    require(set(notes)==shape|{"releases"},"unexpected installed notes field set")
    require(notes["version"]=="1.3.0" and notes["date"]=="2026-11-01" and notes["headline"]=="Changes",
            "unexpected installed version headline metadata")
    require(len(notes["releases"])==1 and notes["releases"][0]=={k:notes[k] for k in shape},
            "installed notes envelope contains an unexpected release")
    require(len(notes["bullets"])==6 and len(notes["sections"])==1
            and sum(len(s["bullets"]) for s in notes["sections"])==30,"installed release notes structure changed")
    return {"installed_version":notes["version"],"representation_bytes":len(response),
            "response_sha256":STOCK_SHA256,"sections":len(notes["sections"]),"nested_releases":len(notes["releases"])}


def observe(service,assets,root):
    env=fixture(root)
    before=snapshot(root)
    with subprocess.Popen(
        [str(service),"--public",str(assets),"--port","0","--managed"],cwd=root,env=env,
        stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=subprocess.PIPE,
    ) as process:
        try:
            port,bootstrap=readiness(process.stdout)
            status,headers,_=request(port,"/dashboard?bootstrap="+quote(bootstrap,safe=""))
            require(status==200 and headers["set-cookie"],"ordinary synthetic Dashboard startup failed")
            jar=SimpleCookie()
            jar.load(headers["set-cookie"])
            require(len(jar)==1,"unexpected disposable Dashboard cookie")
            (name,)=jar.keys()
            cookie=f"{name}={jar[name].value}"
            outcomes=[]
            for _ in range(2):
                status,headers,body=request(port,"/api/release-notes",cookie)
                require(status==200,"ordinary installed-version release notes unavailable")
                outcomes.append(verify_notes(headers,body))
            require(outcomes[0]==outcomes[1],"installed notes changed across read-only requests")
            process.stdin.close()
            require(process.wait(timeout=TIMEOUT)==0,"managed service did not quit cleanly")
            require(process.stdout.read(1)==process.stderr.read(1)==b"","unexpected process output")
        finally:
            if process.poll() is None:
                process.kill()
                process.wait(timeout=TIMEOUT)
    require(snapshot(root)==before,"read-only version view changed its synthetic fixture")
    return {**outcomes[0],"ordinary_release_notes_gets":len(outcomes),"fixture_unchanged":True}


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
        require(assets.is_dir(),"expected existing public assets")
        with tempfile.TemporaryDirectory(prefix="relai-installed-notes-smoke-") as temp:
            result=observe(service,assets,Path(temp)/"fixture")
        require(sha(service)==args.sha256,"binary changed")
        print(json.dumps({"status":"pass","service_sha256":args.sha256,
                          "scope":"installed release notes only; no update check/provider",**result},sort_keys=True))
    except (OSError,ValueError,TypeError,KeyError,subprocess.SubprocessError) as exc:
        raise SystemExit(f"Installed-version display smoke failed: {exc}")


if __name__=="__main__":
    main()
