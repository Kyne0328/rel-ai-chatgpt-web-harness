#!/usr/bin/env python3
"""Compare existing configured workspace presentation order on ordinary stdio."""
import copy,hashlib,json,pathlib,subprocess,sys,tempfile
D=pathlib.Path(__file__).resolve().parent
P=D.parent
M=P.parent/'relai-rust-migration'
B=M/'baseline-run'
TAG=M/'baseline-1.3.0'
N=M/'.toolchain/node-v26.8.2-linux-x64/bin/node'
OLD=P/'p32-linked/relai-service'
PIN=(P/'p32-linked/SERVICE.sha256').read_text().strip()
TAG_SHA='d3fe775b8f61d858c6e205fba970bc4a21f43376'
assert subprocess.check_output(['/usr/bin/git','-C',TAG,'rev-parse','HEAD'],text=True).strip()==TAG_SHA
for f in ['bin/rel-ai-mcp.js','src/server.ts','src/core/mcp-runtime.ts','src/mcpServer.ts','src/resources.js','src/config.js','src/tools/status.js','package-lock.json']:
    assert subprocess.check_output(['/usr/bin/git','-C',TAG,'show','HEAD:'+f])==(B/f).read_bytes(),f
SCOPED='alpha_demo'
WORKSPACES=['a10','Alpha.z','alpha-z','Alpha.Z','alpha9','alpha10','alpha-z9','alpha.z-','z','Z','a2','ALPHA','alpha','alpha.1','alpha-z2','Alpha-Z',SCOPED,'alpha.Z','_prefix','-prefix','.prefix']
BASE='relai://server/workspaces'
VERSION='2026-07-28'
meta={'io.modelcontextprotocol/protocolVersion':VERSION,'io.modelcontextprotocol/clientInfo':{'name':'ordering-fixture','version':'1'},'io.modelcontextprotocol/clientCapabilities':{}}
FIELDS=[('resources/read',{'uri':BASE}),('resources/list',{}),('server/discover',{})]
REQUESTS=[{'jsonrpc':'2.0','id':i,'method':m,'params':{'_meta':meta,**data}} for i,(m,data) in enumerate(FIELDS,1)]
def sha(p):
    with p.open('rb') as f:return hashlib.file_digest(f,'sha256').hexdigest()
assert sha(OLD)==PIN
if len(sys.argv)>1:
    CAND=pathlib.Path(sys.argv[1]).resolve(strict=True); EXPECTED=sys.argv[2]
    assert sha(CAND)==EXPECTED
else:CAND=None
def run(binary,stock,selected):
    with tempfile.TemporaryDirectory(prefix='relai-p33-workspaces-') as td:
        h=pathlib.Path(td);cfg=h/'config.json'; rows={}
        for i,alias in enumerate(WORKSPACES):
            root=h/'projects'/f'workspace-{i:02d}'
            root.mkdir(mode=0o700,parents=True)
            (root/'README.md').write_text(f'fixture for {alias}\n')
            rows[alias]={'path':str(root)}
        env=dict(PATH='/usr/bin:/bin',HOME=td,XDG_CONFIG_HOME=td,XDG_DATA_HOME=td,XDG_STATE_HOME=td,
            REL_AI_MCP_STATE_DIR=str(h/'state'),REL_AI_MCP_CONFIG=str(cfg),
            REL_AI_OFFICIAL_BUILD='0',REL_AI_MCP_ISOLATED='1',REL_AI_MCP_DISABLE_UPDATE_CHECK='1',LANG='C.UTF-8')
        cfg.write_text(json.dumps({'stateDir':str(h/'state'),'telemetry':{'diagnosticsEnabled':False,
          'usageReportingEnabled':False,'endpoint':''},'workspaces':rows})+'\n')
        cfg.chmod(0o600)
        before={paths.relative_to(h):sha(paths) for paths in (h/'projects').rglob('*.md')}
        if selected:env.update(REL_AI_MCP_READ_WORKSPACE=SCOPED,REL_AI_MCP_READ_PATHS='["README.md"]')
        args=[N,B/'bin/rel-ai-mcp.js'] if stock else [binary,'--stdio','--config',cfg]
        input=''.join(json.dumps(r)+'\n' for r in REQUESTS)
        text=subprocess.run(args,input=input,capture_output=True,text=True,cwd=h,env=env,timeout=40,check=True).stdout
        replies=sorted([json.loads(x) for x in text.splitlines()],key=lambda r:r['id'])
        assert list(x['id'] for x in replies)==[1,2,3]
        content=replies[0]['result']['contents'][0]
        assert content['uri']==BASE and content['mimeType']=='application/json'
        document=json.loads(content['text'])
        assert document['ok'] is True
        assert document['count']==len(document['workspaces'])
        for item in document['workspaces']:
            actual=pathlib.Path(item['path'])
            assert actual.is_relative_to(h/'projects')
            item['path']=str(actual.relative_to(h))
        # Ignore only the stock config-derived cache revision, which is not part
        # of this alias order change and depends on each isolated temporary root.
        if stock:document.pop('cache')
        for fixture,digest in before.items():assert sha(h/fixture)==digest
        content['text']=document
        return replies
def aliases(replies):
    return [x['alias'] for x in replies[0]['result']['contents'][0]['text']['workspaces']]
stock=run(N,True,False)
ordinary=run(OLD,False,False)
selected=run(OLD,False,True)
assert sorted(aliases(stock))==sorted(aliases(ordinary))==sorted(WORKSPACES)
assert aliases(selected)==[SCOPED]
out={'tag':TAG_SHA,'priorSha256':PIN,'aliases':{'tag':aliases(stock),'p32':aliases(ordinary),'p32Selected':aliases(selected)}}
def normalize(replies):
    normalized=copy.deepcopy(replies)
    rows=normalized[0]['result']['contents'][0]['text']['workspaces']
    rows.sort(key=lambda x:x['alias'])
    return normalized
if CAND:
    new=run(CAND,False,False);new_selected=run(CAND,False,True)
    assert aliases(new)==aliases(stock),(aliases(new),aliases(stock))
    def remove_verified_discovery_revision(replies,*,no_grant=False):
        normalized=copy.deepcopy(replies)
        expected={'relai':{'targetProtocolVersion':VERSION,'supportedProtocolVersions':[VERSION],
            'compatibilityMode':'modern'}}
        revision=normalized[2]['result']['capabilities'].pop('experimental')
        if no_grant:
            assert revision['relai'].pop('statelessRequestModel') is True
        assert revision==expected
        return normalized
    assert normalize(remove_verified_discovery_revision(new,no_grant=True))==normalize(ordinary),'nonorder data or response changed'
    assert remove_verified_discovery_revision(new_selected)==selected,'explicit grant metadata changed'
    assert sha(CAND)==EXPECTED
    out.update(candidateSha256=EXPECTED,matchedRows=len(WORKSPACES),candidateOrder=aliases(new),unchangedScopedRows=len(aliases(new_selected)))
assert sha(OLD)==PIN
print(json.dumps(out,indent=2))
