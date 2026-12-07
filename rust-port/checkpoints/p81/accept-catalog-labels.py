#!/usr/bin/env python3
"""Compare human-facing invocation labels for selected ordinary stdio tools."""
import argparse,copy,hashlib,json,pathlib,subprocess,tempfile
D=pathlib.Path(__file__).resolve().parent; P=D.parent; M=P.parent/'relai-rust-migration'
parser=argparse.ArgumentParser(description=__doc__)
for k in ('tag','stock','node','prior','candidate'):parser.add_argument('--'+k,type=pathlib.Path)
parser.add_argument('--prior-sha256')
parser.add_argument('--candidate-sha256')
parser.add_argument('service',nargs='?',type=pathlib.Path,help='candidate (legacy local invocation)')
parser.add_argument('sha256',nargs='?',help='candidate SHA-256 (legacy local invocation)')
a=parser.parse_args()
tag=(a.tag or M/'baseline-1.3.0').resolve(strict=True)
stock=(a.stock or M/'baseline-run').resolve(strict=True)
node=(a.node or M/'.toolchain/node-v26.8.2-linux-x64/bin/node').resolve(strict=True)
prior=(a.prior or P/'p51-linked/relai-service').resolve(strict=True)
assert not ((a.candidate or a.candidate_sha256) and (a.service or a.sha256))
assert a.prior is None or a.prior_sha256
pin=a.prior_sha256 or (P/'p51-linked/SERVICE.sha256').read_text().strip()
selected=a.service or a.candidate
expected=a.sha256 or a.candidate_sha256
assert (selected is None)==(expected is None)
candidate=selected.resolve(strict=True) if selected is not None else None
commit='d3fe775b8f61d858c6e205fba970bc4a21f43376'
assert subprocess.check_output(['/usr/bin/git','-C',tag,'rev-parse','HEAD'],text=True).strip()==commit
assert subprocess.check_output([node,'--version'],text=True).strip()=='v26.8.2'
for f in ['bin/rel-ai-mcp.js','src/server.ts','src/core/mcp-runtime.ts','src/mcpServer.ts','src/tools/schema.ts','src/mcp/transportFallback.ts','package-lock.json']:
    assert subprocess.check_output(['/usr/bin/git','-C',tag,'show','HEAD:'+f])==(stock/f).read_bytes(),f
INVOCATION = {
    "relai_snapshot": ("Scanning repository…", "Repository scanned"),
    "relai_read": ("Reading repository…", "Repository read"),
    "relai_search": ("Searching repository…", "Repository searched"),
    "relai_inspect": ("Inspecting code…", "Code inspected"),
}
def labels(name):
    before,after = INVOCATION[name]
    return {"openai/toolInvocation/invoking":before,"openai/toolInvocation/invoked":after}
meta={'io.modelcontextprotocol/protocolVersion':'2026-07-28',
      'io.modelcontextprotocol/clientInfo':{'name':'ordinary-catalog-labels','version':'1'},
      'io.modelcontextprotocol/clientCapabilities':{}}
requests=[]
def request(id,method,params=None):
    requests.append({'jsonrpc':'2.0','id':id,'method':method,'params':{'_meta':meta,**(params or {})}})
request('catalog','tools/list')
request('cursor','tools/list',{'cursor':'synthetic-cursor'})
request('discovery','server/discover')
request('resources','resources/list')
request('read-control','tools/call',{'name':'relai_read','arguments':{'workspace':'readonly','paths':['not-selected.txt']}})
def sha(p):
    with p.open('rb') as f:return hashlib.file_digest(f,'sha256').hexdigest()
assert sha(prior)==pin
if candidate:assert sha(candidate)==expected
def run(binary,is_stock,grant):
    with tempfile.TemporaryDirectory(prefix='relai-ordinary-catalog-labels-') as raw:
        home=pathlib.Path(raw); cfg=home/'config.json'; tree=home/'project'; tree.mkdir(mode=0o700)
        (tree/'sample.txt').write_text('local fixture\n')
        (tree/'lib.rs').write_text('pub fn fixture() {}\n')
        (tree/'Cargo.toml').write_text('[package]\nname="fixture"\nversion="0.1.0"\n')
        cfg.write_text(json.dumps({'stateDir':str(home/'state'),'workspaces':{'readonly':{'path':str(tree)}},
            'telemetry':{'usageReportingEnabled':False,'diagnosticsEnabled':False,'endpoint':''}})+'\n')
        cfg.chmod(0o600)
        env=dict(PATH='/usr/bin:/bin',HOME=raw,XDG_CONFIG_HOME=raw,XDG_DATA_HOME=raw,XDG_STATE_HOME=raw,
            REL_AI_MCP_STATE_DIR=str(home/'state'),REL_AI_MCP_CONFIG=str(cfg),REL_AI_OFFICIAL_BUILD='0',
            REL_AI_MCP_ISOLATED='1',REL_AI_MCP_DISABLE_UPDATE_CHECK='1',LANG='C.UTF-8')
        if not is_stock and grant:
            env.update(REL_AI_MCP_READ_WORKSPACE='readonly',REL_AI_MCP_READ_PATHS=json.dumps(grant))
        args=[node,stock/'bin/rel-ai-mcp.js'] if is_stock else [binary,'--stdio','--config',cfg]
        sent=requests[:2] if is_stock else requests
        before=[(p,p.read_bytes()) for p in (cfg,tree/'sample.txt',tree/'lib.rs',tree/'Cargo.toml')]
        done=subprocess.run(args,input=''.join(json.dumps(x)+'\n' for x in sent),
            capture_output=True,text=True,env=env,cwd=home,timeout=35,check=True)
        envelopes={r['id']:r for r in map(json.loads,done.stdout.splitlines())}
        assert set(envelopes)=={x['id'] for x in sent}
        assert all(p.read_bytes()==data for p,data in before if not (is_stock and p==cfg))
        return envelopes

tagged=run(node,True,None)
projection={}
for request_id in ('catalog','cursor'):
    rows=[r for r in tagged[request_id]['result']['tools'] if r['name'] in INVOCATION]
    assert [r['name'] for r in rows]==list(INVOCATION)
    for row in rows:
        name=row['name']
        both=labels(name)
        assert all(row['_meta'][key]==value for key,value in both.items())
        projection[name]=(row['title'],row['annotations'],both)

modes={'none':None,'text':['sample.txt'],'rust':['lib.rs'],'mixed':['sample.txt','Cargo.toml']}
rows_with_labels=controls=missing=case_count=0
seen=set()
for mode,grants in modes.items():
    old=run(prior,False,grants)
    new=run(candidate,False,grants) if candidate else None
    for rid in ('catalog','cursor'):
        before=old[rid]['result']['tools']
        assert len(set(r['name'] for r in before))==len(before)
        assert (bool(before)==bool(grants))
        for row in before:
            assert row['name'] in INVOCATION and '_meta' not in row
            missing+=1
            seen.add(row['name'])
        if new:
            after=new[rid]['result']['tools']
            assert [r['name'] for r in after]==[r['name'] for r in before]
            for row in after:
                title,ann,display=projection[row['name']]
                assert row['title']==title
                assert row['annotations']==ann
                assert row['_meta']==display, (mode,rid,row['name'],row.get('_meta'))
                assert 'securitySchemes' not in row['_meta']
                rows_with_labels+=1
        case_count+=1
    for rid in ('discovery','resources','read-control'):
        if new:
            actual=new[rid]
            if mode=='none' and rid=='discovery':
                import copy
                actual=copy.deepcopy(actual)
                assert actual['result']['capabilities']['experimental']['relai'].pop('statelessRequestModel') is True
            assert old[rid]==actual,(mode,rid)
        if rid=='read-control':
            assert 'error' in old[rid] or old[rid].get('result',{}).get('isError') is True
        controls+=1
assert seen==set(INVOCATION)
assert missing>0 and rows_with_labels==(missing if candidate else 0)
assert sha(prior)==pin
if candidate: assert sha(candidate)==expected
print(json.dumps({'tag':commit,'taggedCatalogRequests':2,'taggedFamilyCount':len(projection),'ordinaryCatalogReplies':case_count,
    'priorSha256':pin,'priorRowsMissingLabels':missing,'candidateSha256':expected,'candidateRowsWithTaggedLabels':rows_with_labels,
    'unchangedControls':controls if candidate else 0,'priorOnly':not bool(candidate)},indent=2))
