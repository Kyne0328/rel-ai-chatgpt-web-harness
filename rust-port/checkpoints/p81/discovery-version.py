#!/usr/bin/env python3
"""Synthetic ordinary stdio server/discover metadata differential."""
import argparse,copy,hashlib,json,pathlib,subprocess,tempfile
D=pathlib.Path(__file__).resolve().parent
P=D.parent
M=P.parent/'relai-rust-migration'
parser=argparse.ArgumentParser(description=__doc__)
parser.add_argument('service',nargs='?',type=pathlib.Path,help='candidate executable (legacy local invocation)')
parser.add_argument('service_sha256',nargs='?',help='candidate SHA-256 (legacy local invocation)')
parser.add_argument('--tag',type=pathlib.Path,help='exact tagged source checkout')
parser.add_argument('--stock',type=pathlib.Path,help='prepared tagged working copy with its pinned local dependencies')
parser.add_argument('--node',type=pathlib.Path,help='pinned Node 26.8.2 executable')
parser.add_argument('--prior',type=pathlib.Path,help='immutable prior P35 executable')
parser.add_argument('--prior-sha256',help='expected immutable P35 SHA-256')
parser.add_argument('--candidate',type=pathlib.Path,help='candidate relai-service executable')
parser.add_argument('--candidate-sha256',help='expected candidate SHA-256')
parser.add_argument('--details',action='store_true',help='include complete synthetic fixtures and raw replies in local output')
args=parser.parse_args()
if (args.candidate or args.candidate_sha256) and (args.service or args.service_sha256):
    parser.error('choose either candidate flags or positional arguments')
service=args.candidate or args.service
expected=args.candidate_sha256 or args.service_sha256
def existing(path):
    try:return path.resolve(strict=True)
    except FileNotFoundError:parser.error(f'required local path does not exist: {path}')
def sha_arg(value):
    if len(value)!=64 or any(c not in '0123456789abcdef' for c in value):
        parser.error('SHA-256 values must be 64 lower-case hexadecimal characters')
    return value
if (service is None)!=(expected is None):
    parser.error('the candidate binary and expected SHA-256 must be supplied together')
if service is not None:
    service=existing(service)
    expected=sha_arg(expected)
TAG=existing(args.tag or M/'baseline-1.3.0')
B=existing(args.stock or M/'baseline-run')
NODE=existing(args.node or M/'.toolchain/node-v26.8.2-linux-x64/bin/node')
OLD=existing(args.prior or P/'p35-linked/relai-service')
if args.prior is not None and args.prior_sha256 is None:
    parser.error('--prior requires --prior-sha256')
PIN=sha_arg(args.prior_sha256 or existing(P/'p35-linked/SERVICE.sha256').read_text().strip())
assert subprocess.check_output([NODE,'--version'],text=True).strip()=='v26.8.2'
TAG_SHA='d3fe775b8f61d858c6e205fba970bc4a21f43376'
assert subprocess.check_output(['/usr/bin/git','-C',TAG,'rev-parse','HEAD'],text=True).strip()==TAG_SHA
for f in ['bin/rel-ai-mcp.js','src/server.ts','src/core/mcp-runtime.ts','src/mcpServer.ts','src/mcp/protocol.js','src/mcp/transportFallback.ts','package-lock.json']:
    assert subprocess.check_output(['/usr/bin/git','-C',TAG,'show','HEAD:'+f])==(B/f).read_bytes(),f
BASE='2026-07-28'
REV='io.modelcontextprotocol/protocolVersion'
CAP='io.modelcontextprotocol/clientCapabilities'
CI='io.modelcontextprotocol/clientInfo'
GOOD={REV:BASE,CAP:{},CI:{'name':'version-fixture','version':'1'}}
OMIT=object()
def req(id,meta=GOOD,method='server/discover'):
    o={'jsonrpc':'2.0','method':method}
    if id is not None:o['id']=id
    if meta is not OMIT:o['params']={'_meta':meta}
    return o
spec={
 'open':[
  req(1,{**GOOD,REV:'2025-11-25'}),
  req(2,{**GOOD,REV:'2099-12-31'}),
  req(3,OMIT),
  req(4,{CAP:{},CI:GOOD[CI]}),
  req(5,{**GOOD,REV:''}),
  req(6,{**GOOD,REV:1}),
  req(7,{**GOOD,REV:'unknown'}),
  req(8,{**GOOD,REV:'2099-12-31',CAP:[]}),
  req(9,{**GOOD,REV:'2099-12-31',CI:''}),
  req(10),
  req(None,{**GOOD,REV:'2099-12-31'}),
 ],
 'after-admit':[
  req(11,method='resources/list'),
  req(12,{**GOOD,REV:'2099-12-31'}),
  req(13),
  req(14,OMIT),
  req(15,{**GOOD,REV:'2099-12-31'},method='resources/list'),
 ],
 'controls':[
  req(21,{**GOOD,REV:'2099-12-31'},method='resources/list'),
  req(22,{**GOOD,REV:'2099-12-31'},method='ping'),
  req(23,GOOD,method='initialize'),
  req(24),
 ]
}
def sha(path):
    with path.open('rb') as f:return hashlib.file_digest(f,'sha256').hexdigest()
assert sha(OLD)==PIN
def run(binary,stock,cases,grant=False):
    with tempfile.TemporaryDirectory(prefix='relai-p36-discovery-') as td:
        home=pathlib.Path(td); path=home/'config.json'
        workspaces={}
        if grant:
            workspace=home/'fixture'
            workspace.mkdir(mode=0o700)
            (workspace/'sample.txt').write_text('only local synthetic text\n')
            workspaces={'meta-fixture':{'path':str(workspace)}}
        path.write_text(json.dumps({'stateDir':str(home/'state'),'workspaces':workspaces,
            'telemetry':{'usageReportingEnabled':False,'diagnosticsEnabled':False,'endpoint':''}})+'\n')
        path.chmod(0o600)
        env=dict(PATH='/usr/bin:/bin',HOME=td,XDG_CONFIG_HOME=td,XDG_DATA_HOME=td,XDG_STATE_HOME=td,
            REL_AI_MCP_STATE_DIR=str(home/'state'),REL_AI_MCP_CONFIG=str(path),
            REL_AI_OFFICIAL_BUILD='0',REL_AI_MCP_ISOLATED='1',REL_AI_MCP_DISABLE_UPDATE_CHECK='1',LANG='C.UTF-8')
        if grant and not stock:
            env.update(REL_AI_MCP_READ_WORKSPACE='meta-fixture',REL_AI_MCP_READ_PATHS='["sample.txt"]')
        args=[NODE,B/'bin/rel-ai-mcp.js'] if stock else [binary,'--stdio','--config',path]
        result=subprocess.run(args,input=''.join(json.dumps(x)+'\n' for x in cases),text=True,
            capture_output=True,env=env,cwd=home,timeout=35,check=True)
        return sorted([json.loads(line) for line in result.stdout.splitlines() if line],key=lambda x:x.get('id') or 0)
spec['grant']=[req(31),req(32,method='resources/templates/list')]
def all_modes(binary,stock):
    return {k:run(binary,stock,v,k=='grant') for k,v in spec.items()}
stock=all_modes(NODE,True)
prior=all_modes(OLD,False)
out={'tag':TAG_SHA,'priorSha256':PIN,'frames':spec,'stock':stock,'p35':prior}
assert sha(OLD)==PIN
if service is not None:
    assert sha(service)==expected
    after=all_modes(service,False)
    matched=0; untouched=0
    for mode,replies in after.items():
        by_id={r['id']:r for r in stock[mode]}
        assert [r['id'] for r in replies]==[r['id'] for r in prior[mode]]
        for r,old in zip(replies,prior[mode],strict=True):
            fresh=copy.deepcopy(r)
            if mode=='open' and r['id'] in (1,2):
                expected_revision=spec[mode][r['id']-1]['params']['_meta'][REV]
                assert fresh['error']['data'].pop('requested')==expected_revision
            if r['id'] in (10,13,24,31):
                src=by_id[r['id']]['result']['capabilities']['experimental']['relai']
                want={k:src[k] for k in ('targetProtocolVersion','supportedProtocolVersions','compatibilityMode')}
                assert want=={'targetProtocolVersion':BASE,'supportedProtocolVersions':[BASE],'compatibilityMode':'modern'}
                revision=fresh['result']['capabilities'].pop('experimental',None)
                if (mode,r['id']) in {('open',10),('after-admit',13),('controls',24)}:
                    assert src['statelessRequestModel'] is True,(mode,r['id'])
                    assert revision['relai'].pop('statelessRequestModel') is True,(mode,r['id'])
                assert revision=={'relai':want},(mode,r['id'])
                matched+=1
            else:
                untouched+=1
            assert fresh==old,(mode,r['id'],fresh,old)
    assert matched==4 and untouched==17,(matched,untouched)
    assert sha(service)==expected
    out.update(candidate=after,candidateSha256=expected,matchedStaticVersionReplies=matched,unchangedReplies=untouched)
if not args.details and not args.service and any([args.tag,args.stock,args.node,args.prior,args.candidate]):
    out={k:v for k,v in out.items() if k not in {'frames','stock','p35','candidate'}}
    out.update({'sentSyntheticFrames':sum(map(len,spec.values())),'priorReplies':sum(map(len,prior.values()))})
print(json.dumps(out,indent=2))
