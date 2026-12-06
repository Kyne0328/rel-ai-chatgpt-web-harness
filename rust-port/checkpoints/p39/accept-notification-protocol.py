#!/usr/bin/env python3
"""Ordinary stdio notification silence and admitted metadata controls."""
import argparse,hashlib,json,os,pathlib,selectors,subprocess,tempfile,time
D=pathlib.Path(__file__).resolve().parent; P=D.parent; M=P.parent/'relai-rust-migration'
p=argparse.ArgumentParser(description=__doc__)
for name in ('tag','stock','node','service'):p.add_argument('--'+name,type=pathlib.Path)
p.add_argument('--sha256')
a=p.parse_args()
tag=(a.tag or M/'baseline-1.3.0').resolve(strict=True)
stock=(a.stock or M/'baseline-run').resolve(strict=True)
node=(a.node or M/'.toolchain/node-v26.8.2-linux-x64/bin/node').resolve(strict=True)
service=(a.service or P/'p38-linked/relai-service').resolve(strict=True)
pin=a.sha256 or (P/'p38-linked/SERVICE.sha256').read_text().strip()
commit='d3fe775b8f61d858c6e205fba970bc4a21f43376'
assert subprocess.check_output(['/usr/bin/git','-C',tag,'rev-parse','HEAD'],text=True).strip()==commit
assert subprocess.check_output([node,'--version'],text=True).strip()=='v26.8.2'
for f in ['bin/rel-ai-mcp.js','src/server.ts','src/core/mcp-runtime.ts','src/mcpServer.ts','src/mcp/transportFallback.ts','src/mcp/protocol.js','package-lock.json']:
    assert subprocess.check_output(['/usr/bin/git','-C',tag,'show','HEAD:'+f])==(stock/f).read_bytes(),f
def sha(path):
    with path.open('rb') as f:return hashlib.file_digest(f,'sha256').hexdigest()
assert sha(service)==pin
VERSION='2026-07-28'
ordinary={'io.modelcontextprotocol/protocolVersion':VERSION,
          'io.modelcontextprotocol/clientInfo':{'name':'metadata-fixture','version':'1'},
          'io.modelcontextprotocol/clientCapabilities':{}}
def req(i,method='server/discover',**extra):
    row={'jsonrpc':'2.0','method':method,'params':{'_meta':ordinary,**extra}}
    if i is not None:row['id']=i
    return row
# Each intended silent frame precedes an admitted reply on the same pipe,
# which gives a concrete read barrier while stdin stays open.
rounds=[
    ([req('ping-before','ping')],['ping-before']),
    ([req(None,'ping'),req(1)], [1]),
    ([req(None,'notifications/initialized'),req('lifecycle-barrier','resources/list')],['lifecycle-barrier']),
    ([req('ping-after','ping')],['ping-after']),
    ([req(None,'notifications/progress',progressToken='local-only',progress=1),
      req(None,'notifications/cancelled',requestId='never-sent'),
      req('notified-discovery')],['notified-discovery']),
    ([req(None,'sample/unknown-notification'),req(2,'resources/list')],[2]),
    ([req(None,'resources/list'),req(3,'tools/list')],[3]),
]
focus=('ping-before','ping-after')
META_KEY='io.modelcontextprotocol/serverInfo'
URI='relai://server/workspaces'
NEED_ID=('name','version','websiteUrl')
def collect(stock_role,grant):
    with tempfile.TemporaryDirectory(prefix='relai-p39-notification-') as name:
        home=pathlib.Path(name); cfg=home/'config.json'; fixtures={}; data=home/'fixture'
        data.mkdir(mode=0o700); file=data/'ordinary.txt'; file.write_text('synthetic file not read in replay\n')
        if grant:fixtures={'static-fixture':{'path':str(data)}}
        cfg.write_text(json.dumps({'stateDir':str(home/'state'),'telemetry':{'diagnosticsEnabled':False,
           'usageReportingEnabled':False,'endpoint':''},'workspaces':fixtures})+'\n')
        cfg.chmod(0o600)
        cfg_sha=sha(cfg); fixture_sha=sha(file)
        env=dict(PATH='/usr/bin:/bin',HOME=name,XDG_CONFIG_HOME=name,XDG_DATA_HOME=name,XDG_STATE_HOME=name,
                 REL_AI_MCP_CONFIG=str(cfg),REL_AI_MCP_STATE_DIR=str(home/'state'),LANG='C.UTF-8',
                 REL_AI_OFFICIAL_BUILD='0',REL_AI_MCP_ISOLATED='1',REL_AI_MCP_DISABLE_UPDATE_CHECK='1')
        if grant and not stock_role:env.update(REL_AI_MCP_READ_WORKSPACE='static-fixture',
                             REL_AI_MCP_READ_PATHS='["ordinary.txt"]')
        args=[node,stock/'bin/rel-ai-mcp.js'] if stock_role else [service,'--stdio','--config',cfg]
        with tempfile.TemporaryFile() as err:
            proc=subprocess.Popen(args,cwd=home,env=env,stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=err)
            try:
                buffer=b''; replies={}; order=[]
                with selectors.DefaultSelector() as select:
                    select.register(proc.stdout,selectors.EVENT_READ)
                    for rs,ids in rounds:
                        proc.stdin.write(''.join(json.dumps(r)+'\n' for r in rs).encode());proc.stdin.flush()
                        deadline=time.monotonic()+25
                        seen=[]
                        while len(seen)<len(ids):
                            if b'\n' in buffer:
                                line,buffer=buffer.split(b'\n',1)
                                row=json.loads(line)
                                i=row.get('id')
                                assert type(i) in (str,int) and i in ids,(stock_role,grant,ids,i)
                                assert i not in replies
                                if 'result' in row:
                                    result=row['result']
                                    # No unimplemented tool schemas are persisted or reported.
                                    projection={'cacheScope':result['cacheScope'],'resultType':result['resultType'],
                                      'server':{k:result['_meta'][META_KEY][k] for k in NEED_ID}}
                                    if 'supportedVersions' in result:
                                        projection['versions']=result['supportedVersions']
                                        exp=result['capabilities']['experimental']['relai']
                                        projection['revision']={k:exp[k] for k in
                                            ('targetProtocolVersion','supportedProtocolVersions','compatibilityMode')}
                                    if 'resources' in result:
                                        projection['base']=[r for r in result['resources'] if r.get('uri')==URI]
                                    replies[i]=projection
                                else:replies[i]=row['error']
                                seen.append(i);order.append(i)
                                continue
                            remaining=deadline-time.monotonic()
                            assert remaining>0 and select.select(remaining),'deadline waiting for ordinary reply'
                            incoming=os.read(proc.stdout.fileno(),65536)
                            assert incoming,'EOF before the positive output barrier'
                            buffer+=incoming
                            assert len(buffer)<=2*1024*1024,'oversized fixture reply'
                        assert seen==ids
                proc.stdin.close()
                assert proc.wait(timeout=8)==0
                assert not buffer and proc.stdout.read()==b'',('unsolicited reply after last barrier',stock_role,grant)
            finally:
                if proc.poll() is None:proc.kill();proc.wait()
        assert sha(file)==fixture_sha
        if not stock_role:assert sha(cfg)==cfg_sha
        return replies,order
projections={}
for name,grant in [('noGrant',False),('exactGrant',True)]:
    left,ids=collect(True,grant);right,rids=collect(False,grant)
    assert ids==rids and left==right,(name,left,right)
    for key in focus:assert right[key]=={'code':-32601,'message':'Method not found'}
    assert all(right[key]['resultType']=='complete' for key in ids if key not in focus)
    assert right['lifecycle-barrier']['base']==right[2]['base']
    projections[name]={'responseIds':ids,'matchedPingRefusals':len(focus),
        'matchedPositiveBarriers':len(ids)-len(focus),
        'notificationsWithNoReply':sum(1 for rs,_ in rounds for f in rs if 'id' not in f)}
assert sha(service)==pin
print(json.dumps({'tag':commit,'verifiedBackendSha256':pin,'scopes':projections,
    'ackNotRequired':True,'newProtocolPatch':False},indent=2))
