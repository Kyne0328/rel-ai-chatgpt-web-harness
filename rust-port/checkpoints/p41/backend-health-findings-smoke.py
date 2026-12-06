#!/usr/bin/env python3
"""Compare public configuration health findings in two local Dashboard backends.

Uses only the standard library. Launches both exact binaries with disposable
synthetic fixture profiles; no external network or configured user data.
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

# Input names, exact expected unavailable-issue orders before and after the fix.
MATRIX=(
 ("numbered", ["project-10","project-2","project-100","project-9","zzother"],
  ["project-10","project-100","project-2","project-9","zzother"],
  ["project-2","project-9","project-10","project-100","zzother"]),
 ("separators", ["project_10","project_2","project.10","project.2","project-1000","project-4"],
  ["project-1000","project-4","project.10","project.2","project_10","project_2"],
  ["project_2","project_10","project-4","project-1000","project.2","project.10"]),
 ("plain", ["gamma","alpha","beta"], ["alpha","beta","gamma"], ["alpha","beta","gamma"]),
 ("legacy-leading-zero", ["project-10","project-02","project-2"],
  ["project-02","project-10","project-2"], ["project-02","project-10","project-2"]),
 ("legacy-uppercase", ["project-10","Project-2","project-2"],
  ["project-10","Project-2","project-2"], ["project-10","Project-2","project-2"]),
)


def sha(path):
    digest=hashlib.sha256()
    with path.open("rb") as source:
        for block in iter(lambda: source.read(1024*1024), b""):
            digest.update(block)
    return digest.hexdigest()


def executable(path,digest):
    assert re.fullmatch("[0-9a-f]{64}",digest),"expected lowercase SHA-256"
    path=path.resolve(strict=True)
    assert path.is_file() and os.access(path,os.X_OK) and sha(path)==digest,"binary digest mismatch"
    return path

def stamp(root):
    result={}
    for p in (root,*sorted(root.rglob("*"))):
        s=p.lstat()
        result[str(p.relative_to(root))]=(s.st_ino,s.st_mtime_ns,s.st_ctime_ns,s.st_mode,
                                      sha(p) if stat.S_ISREG(s.st_mode) else None)
    return result


def get(port,uri,cookie=None):
    h={"Connection":"close"}
    if cookie is not None: h["Cookie"]=cookie
    conn=HTTPConnection("127.0.0.1",port,timeout=8)
    try:
        conn.request("GET",uri,headers=h)
        r=conn.getresponse()
        body=r.read(1024*1024+1)
        assert len(body)<=1024*1024
        return r.status,r.getheader("set-cookie"),body
    finally:
        conn.close()


def ready(stdout):
    frame=bytearray()
    end=time.monotonic()+10
    while b"\n" not in frame:
        delay=end-time.monotonic()
        assert delay>0 and select.select([stdout],[],[],delay)[0]
        part=os.read(stdout.fileno(),513-len(frame))
        assert part
        frame.extend(part)
        assert len(frame)<=512
    assert frame.count(b"\n")==1
    obj=json.loads(frame)
    assert type(obj["port"]) is int and 1<=obj["port"]<=65535 and isinstance(obj["bootstrap"],str)
    return obj["port"],obj["bootstrap"]


def observe(binary,assets,root,aliases):
    root.mkdir(mode=0o700)
    home=root/"home";home.mkdir(mode=0o700)
    actual=root/"present";actual.mkdir(mode=0o700)
    state=root/"state";state.mkdir(mode=0o700)
    cfg=root/"config.json"
    paths={alias:{"path":str(root/f"absent-{ix}")} for ix,alias in enumerate(aliases)}
    paths["normal"]={"path":str(actual)}
    cfg.write_text(json.dumps({"version":7,"stateDir":str(state),"workspaces":paths,
                   "telemetry":{"diagnosticsEnabled":False,"usageReportingEnabled":False,"endpoint":""}})+"\n")
    cfg.chmod(0o600)
    env={"HOME":str(home),"TMPDIR":str(root),"PATH":"","LC_ALL":"C.UTF-8","REL_AI_MCP_CONFIG":str(cfg)}
    original=stamp(root)
    with subprocess.Popen([str(binary),"--public",str(assets),"--port","0","--managed"],cwd=root,env=env,
                         stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=subprocess.PIPE) as p:
        try:
            port,bootstrap=ready(p.stdout)
            status,header,_=get(port,"/dashboard?bootstrap="+quote(bootstrap,safe=""))
            assert status==200 and header
            jar=SimpleCookie();jar.load(header)
            (name,)=jar.keys()
            status,_,blob=get(port,"/api/dashboard/v10?limit=100&requireHttpToken=0",f"{name}={jar[name].value}")
            assert status==200
            payload=json.loads(blob)
            p.stdin.close()
            assert p.wait(timeout=8)==0 and p.stdout.read(1)==p.stderr.read(1)==b""
        finally:
            if p.poll() is None:
                p.kill();p.wait(timeout=8)
    assert stamp(root)==original
    health=payload["health"]
    config=payload["config"]
    assert health["ok"] is False and health["counts"]["workspaces"]==len(paths)
    assert health["counts"]["findings"]==2*len(aliases)==len(health["findings"])
    assert len(health["workspaces"])==len(config["workspaces"])==len(paths)
    assert {p["alias"] for p in config["workspaces"]}==set(paths)
    assert all(type(w["ok"]) is bool and (w["alias"]=="normal")==w["ok"] for w in health["workspaces"])
    findings=[(f["workspace"],f["code"],f["severity"]) for f in health["findings"]]
    assert set(findings)=={(a,c,"error") for a in aliases for c in ("workspace_unavailable","workspace_mutation_blocked")}
    # Only normalize own temporary paths; do not strip fields from the rows.
    base=str(root)
    def normalized(x):
        if isinstance(x,str):return x.replace(base,"<fixture>")
        if isinstance(x,list):return [normalized(v) for v in x]
        if isinstance(x,dict):return {k:normalized(v) for k,v in x.items()}
        return x
    return normalized({"findings":health["findings"],"counts":health["counts"],
        "healthRows":health["workspaces"],"cardRows":config["workspaces"],"workspaceStates":payload["workspaceStates"]})


def unavailable(findings):
    return [f["workspace"] for f in findings if f["code"]=="workspace_unavailable"]


def main():
    opts=argparse.ArgumentParser(description=__doc__)
    opts.add_argument("--prior",type=Path,required=True)
    opts.add_argument("--prior-sha256",required=True)
    opts.add_argument("--service",type=Path,required=True)
    opts.add_argument("--sha256",required=True)
    opts.add_argument("--assets",type=Path,required=True)
    args=opts.parse_args()
    prior=executable(args.prior,args.prior_sha256)
    candidate=executable(args.service,args.sha256)
    assets=args.assets.resolve(strict=True)
    assert assets.is_dir(),"expected shared exact public assets directory"
    results=[]
    with tempfile.TemporaryDirectory(prefix="relai-health-finding-order-") as tmp:
        d=Path(tmp)
        for label,aliases,old_expected,new_expected in MATRIX:
            old=observe(prior,assets,d/f"prior-{label}",aliases)
            new=observe(candidate,assets,d/f"candidate-{label}",aliases)
            flow={"priorUnavailable":unavailable(old["findings"]),"candidateUnavailable":unavailable(new["findings"])}
            assert flow["priorUnavailable"]==old_expected,f"unknown preimage order: {label}"
            assert flow["candidateUnavailable"]==new_expected,f"unexpected candidate order: {label}"
            assert sorted(json.dumps(v,sort_keys=True) for v in old.pop("findings"))==sorted(
                json.dumps(v,sort_keys=True) for v in new.pop("findings")
            ),f"finding facts changed: {label}"
            assert old==new,f"other Dashboard workspace projection changed: {label}"
            results.append({"label":label,**flow,"unchangedFacts":True,"fixtureUnchanged":True})
    executable(prior,args.prior_sha256)
    executable(candidate,args.sha256)
    print(json.dumps({"status":"pass","prior_sha256":args.prior_sha256,"service_sha256":args.sha256,
                      "cases":results},sort_keys=True))


if __name__=="__main__":
    try:
        main()
    except (OSError, AssertionError, TypeError, ValueError, KeyError, subprocess.SubprocessError) as exc:
        raise SystemExit(f"Dashboard health findings smoke failed: {exc}")
