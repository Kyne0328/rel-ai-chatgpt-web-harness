#!/usr/bin/env python3
"""Compare safe opening discovery refusal DATA, never loosen admission."""
import argparse,copy,hashlib,json,pathlib,subprocess,tempfile
D=pathlib.Path(__file__).resolve().parent
P=D.parent
M=P.parent/'relai-rust-migration'
parser=argparse.ArgumentParser(description=__doc__)
parser.add_argument('service',nargs='?',type=pathlib.Path)
parser.add_argument('service_sha256',nargs='?')
for name in ('tag','stock','node','prior','candidate'):
    parser.add_argument('--'+name,type=pathlib.Path)
parser.add_argument('--prior-sha256')
parser.add_argument('--candidate-sha256')
parser.add_argument('--details',action='store_true')
a=parser.parse_args()
assert not ((a.service or a.service_sha256) and (a.candidate or a.candidate_sha256))
service=a.candidate or a.service
expected=a.candidate_sha256 or a.service_sha256
assert (service is None)==(expected is None)
assert a.prior is None or a.prior_sha256
tag=(a.tag or M/'baseline-1.3.0').resolve(strict=True)
stock=(a.stock or M/'baseline-run').resolve(strict=True)
node=(a.node or M/'.toolchain/node-v26.8.2-linux-x64/bin/node').resolve(strict=True)
old=(a.prior or P/'p36-linked/relai-service').resolve(strict=True)
if service is not None: service=service.resolve(strict=True)
pin=a.prior_sha256 or (P/'p36-linked/SERVICE.sha256').read_text().strip()
commit='d3fe775b8f61d858c6e205fba970bc4a21f43376'
assert subprocess.check_output(['/usr/bin/git','-C',tag,'rev-parse','HEAD'],text=True).strip()==commit
assert subprocess.check_output([node,'--version'],text=True).strip()=='v26.8.2'
for f in ['bin/rel-ai-mcp.js','src/server.ts','src/core/mcp-runtime.ts','src/mcpServer.ts','src/mcp/transportFallback.ts','package-lock.json']:
    assert subprocess.check_output(['/usr/bin/git','-C',tag,'show','HEAD:'+f])==(stock/f).read_bytes(),f
def sha(path):
    with path.open('rb') as f:return hashlib.file_digest(f,'sha256').hexdigest()
assert sha(old)==pin
if service is not None:assert sha(service)==expected
VERSION='2026-07-28'
REV='io.modelcontextprotocol/protocolVersion'
CAP='io.modelcontextprotocol/clientCapabilities'
CI='io.modelcontextprotocol/clientInfo'
INFO={'name':'safe-static-revision','version':'1'}
ABSENT=object()
LEGACY='2025-11-25'
FUTURE='2099-12-31'
def request(id,version=VERSION,method='server/discover',caps=None,info=INFO):
    frame={'jsonrpc':'2.0','method':method}
    if id is not None:frame['id']=id
    if version is not ABSENT:frame['params']={'_meta':{REV:version,CAP:({} if caps is None else caps),CI:info}}
    return frame
cases={
 'open':[
  request(1,LEGACY),request(2,FUTURE),request(3),request(4,LEGACY),request(5,ABSENT),
  request(6,'unknown'),request(7,'1'*129),request(8,LEGACY,info={'name':'','version':'1'}),
  request(9,LEGACY,caps=[]),request(10,'２０２５-11-25'),request(11,'2025-1-25'),
  request(12,LEGACY+'\n'),request(13,None),request(14,20251125),
  request(15,LEGACY,'resources/list'),request(16,FUTURE,'ping'),
  request(17,VERSION,'initialize'),request(None,LEGACY),
 ],
 'admitted':[
   request(21,VERSION,'resources/list'),request(22,LEGACY),request(23),
   request(24,FUTURE),request(25,ABSENT),request(26,FUTURE,'ping'),
 ],
 'grant':[
   request(31,FUTURE),request(32,VERSION,'resources/list'),request(33,FUTURE)
 ]
}
intended={('open',1):LEGACY,('open',2):FUTURE,('open',4):LEGACY,('grant',31):FUTURE}
def run(binary,tagged,mode):
    with tempfile.TemporaryDirectory(prefix='relai-p37-refused-version-') as raw:
        wt=pathlib.Path(raw);cfg=wt/'config.json'; roots={}
        if mode=='grant':
            path=wt/'owner';path.mkdir(mode=0o700)
            (path/'fixture.txt').write_text('synthetic text; not read by this replay\n')
            roots={'fixture':{'path':str(path)}}
        cfg.write_text(json.dumps({'stateDir':str(wt/'state'),'workspaces':roots,
            'telemetry':{'usageReportingEnabled':False,'diagnosticsEnabled':False,'endpoint':''}})+'\n')
        cfg.chmod(0o600)
        env=dict(PATH='/usr/bin:/bin',HOME=raw,XDG_CONFIG_HOME=raw,XDG_DATA_HOME=raw,XDG_STATE_HOME=raw,
            REL_AI_MCP_STATE_DIR=str(wt/'state'),REL_AI_MCP_CONFIG=str(cfg),REL_AI_OFFICIAL_BUILD='0',
            REL_AI_MCP_ISOLATED='1',REL_AI_MCP_DISABLE_UPDATE_CHECK='1',LANG='C.UTF-8')
        if mode=='grant' and not tagged:
            env.update(REL_AI_MCP_READ_WORKSPACE='fixture',REL_AI_MCP_READ_PATHS='["fixture.txt"]')
        args=[node,stock/'bin/rel-ai-mcp.js'] if tagged else [binary,'--stdio','--config',cfg]
        inp=''.join(json.dumps(r)+'\n' for r in cases[mode])
        result=subprocess.run(args,input=inp,capture_output=True,text=True,env=env,cwd=wt,timeout=35,check=True)
        replies=sorted([json.loads(x) for x in result.stdout.splitlines()],key=lambda r:r['id'])
        assert [r['id'] for r in replies]==[r['id'] for r in cases[mode] if 'id' in r],(mode,tagged)
        return replies
released={k:run(node,True,k) for k in cases}
before={k:run(old,False,k) for k in cases}
assert sha(old)==pin
by_id={k:{x['id']:x for x in rows} for k,rows in released.items()}
before_by_id={k:{x['id']:x for x in rows} for k,rows in before.items()}
for (mode,id),rev in intended.items():
    expect=copy.deepcopy(before_by_id[mode][id])
    assert expect['error']['code']==-32022 and 'result' not in expect
    assert 'requested' not in expect['error']['data']
    expect['error']['data']['requested']=rev
    assert expect==by_id[mode][id],(mode,id,expect,by_id[mode][id])
out={'tag':commit,'priorSha256':pin,'sentSyntheticFrames':sum(map(len,cases.values())),
     'priorReplies':sum(map(len,before.values())),'openingShapeDifferences':len(intended)}
if a.details: out.update(frames=cases,stock=released,p36=before)
if service is not None:
    after={k:run(service,False,k) for k in cases}
    n=0; unchanged=0
    for k,rows in after.items():
        for r in rows:
            i=r['id']; old_response=before_by_id[k][i]; revised=intended.get((k,i))
            counter=copy.deepcopy(r)
            if (k,i) in {('open',3),('admitted',23)}:
                assert by_id[k][i]['result']['capabilities']['experimental']['relai']['statelessRequestModel'] is True
                hint=counter['result']['capabilities']['experimental']['relai'].pop('statelessRequestModel')
                assert hint is True,(k,i)
            if revised is not None:
                assert r==by_id[k][i],(k,i,r)
                assert counter['error']['data'].pop('requested')==revised,(k,i)
                n+=1
            else: unchanged+=1
            assert counter==old_response,(k,i,counter,old_response)
    assert n==len(intended)==4 and unchanged==22,(n,unchanged)
    assert sha(service)==expected
    out.update(candidateSha256=expected,matchedStockOpeningDenials=n,unchangedReplies=unchanged)
    if a.details: out.update(candidate=after)
assert sha(old)==pin
print(json.dumps(out,indent=2))
