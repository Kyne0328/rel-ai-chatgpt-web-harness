// Differential application stdio replay against pinned Rel.AI 1.3.0, offline and disposable.
import assert from 'node:assert/strict';
import fs from 'node:fs';import os from 'node:os';import path from 'node:path';
import {createHash} from 'node:crypto';import {spawnSync} from 'node:child_process';import {pathToFileURL} from 'node:url';
const [tag,prepared,bin,binHash,mode,...remaining]=process.argv.slice(2);
assert.equal(remaining.length,0);
assert(['control','candidate'].includes(mode)&&[tag,prepared,bin].every(path.isAbsolute));
const hash=x=>createHash('sha256').update(x).digest('hex');
const sha=f=>hash(fs.readFileSync(f));
const tagSha='d3fe775b8f61d858c6e205fba970bc4a21f43376';
const gEnv={PATH:'/usr/bin:/bin',LC_ALL:'C',GIT_CONFIG_NOSYSTEM:'1',GIT_CONFIG_GLOBAL:'/dev/null',GIT_OPTIONAL_LOCKS:'0'};
const git=(args)=>spawnSync('/usr/bin/git',args,{env:gEnv,maxBuffer:20*1024*1024});
assert.equal(sha(process.execPath),'8a22a371fd85aecf5411636574309f6380fbc42694aaf0651a089a8ef9c44e52');
assert.equal(sha(bin),binHash);assert.match(binHash,/^[a-f0-9]{64}$/);
assert.equal(git(['-C',tag,'rev-parse','HEAD']).stdout.toString().trim(),tagSha);
assert.equal(git(['-C',tag,'status','--porcelain','--untracked-files=all']).stdout.toString().trim(),'');
for(const p of ['bin/rel-ai-mcp.js','package-lock.json','src/bridge/search.js','src/bridge/queryBatch.js',
 'src/bridge/searchPlanner.js','src/tools/actionRegistry.js','src/mcp/results.js','test/helpers/mcp-client.mjs','test/helpers/http-mcp.mjs']){
 const b=git(['-C',tag,'show',tagSha+':'+p]);assert.equal(b.status,0,p);assert.equal(hash(b.stdout),sha(path.join(prepared,p)),p);
}
const {startMcpClient}=await import(pathToFileURL(path.join(prepared,'test/helpers/mcp-client.mjs')));
const {mcpBody}=await import(pathToFileURL(path.join(prepared,'test/helpers/http-mcp.mjs')));
const {default:Ajv}=await import(pathToFileURL(path.join(prepared,'node_modules/ajv/lib/ajv.js')));
const temp=fs.mkdtempSync(path.join(os.tmpdir(),'relai-selected-search-'));
const [home,project,oldState,newState]=['home','project','old','new'].map(p=>path.join(temp,p));
const workspace='selected-member',labels=['src/notes.txt','docs/reference.txt'];
const releaseOnly=path.join(temp,'release.json'),cfg=path.join(temp,'config.json');
const appEnv={...gEnv,HOME:home,TMPDIR:temp,XDG_CONFIG_HOME:home,XDG_STATE_HOME:home,REL_AI_MCP_DISABLE_UPDATE_CHECK:'1',
 REL_AI_MCP_ISOLATED:'1',REL_AI_REDUCED_BACKGROUND_WORK:'1'};
const clear=Object.fromEntries(Object.keys(process.env).map(k=>[k,undefined]));
const contents=['SHARED Alpha\r\nleft only\r\nBeta first\r\n'+Array.from({length:20},(_,i)=>'Row '+i).join('\r\n')+'\r\nSHARED end\r\n',
 'right only\nSHARED Beta\nAlpha\nSHARED end\n'];
const base={workspace,action:'text',glob:labels[0],fixed:true,queries:['SHARED','Alpha']};
const cases=[base,{...base,glob:labels[1]},{...base,queries:['left only','right only','left only','Row'],maxResults:6,maxBytes:2001},
 {...base,glob:labels[1],queries:['missing','right only','Alpha'],contextBefore:0,contextAfter:1,mergeOverlaps:false},
 {...base,glob:labels[1],queries:['missing','absent']},{...base,queries:['Alpha','absent','Beta','SHARED','Row','unknown','none','empty']}];
const controls=[{...base,mode:'context'},{...base,glob:labels[1],mode:'compact'}];
const profile=stateDir=>JSON.stringify({version:7,stateDir,telemetry:{diagnosticsEnabled:false,usageReportingEnabled:false,endpoint:''},
 workspaces:{[workspace]:{path:project,commands:{},testCommands:{}}}});
const req=a=>['tools/call',{name:'relai_search',arguments:a}];
const stable=r=>{assert.equal(r?.isError,false,JSON.stringify(r));const {execution,timeline,executed,deadlineKind,terminationCertainty,...structuredContent}=r.structuredContent;
 return {isError:r.isError,content:r.content,structuredContent}};
const denied=r=>assert(r.error&&[-32601,-32602].includes(r.error.code)&&!r.result,JSON.stringify(r));
const monitor=`import ctypes,os,struct,subprocess,sys
lib=ctypes.CDLL(None,use_errno=True)
fd=lib.inotify_init1(os.O_NONBLOCK|os.O_CLOEXEC)
assert fd>=0
labels=sys.argv[3:]
wd={lib.inotify_add_watch(fd,label.encode(),0x20|0x10):i for i,label in enumerate(labels)}
assert len(wd)==len(labels) and -1 not in wd
p=subprocess.run([sys.argv[1],'--stdio','--config',sys.argv[2]],input=sys.stdin.buffer.read(),stdout=subprocess.PIPE,stderr=subprocess.PIPE)
sys.stderr.buffer.write(p.stderr); sys.stdout.buffer.write(p.stdout)
counts=[0]*len(labels)
while True:
 try: buf=os.read(fd,65536)
 except BlockingIOError: break
 i=0
 while i<len(buf):
  w,m,c,n=struct.unpack_from('iIII',buf,i); i+=16+n
  assert not (m&0x4000)
  if m&0x20: counts[wd[w]]+=1
print('opens='+','.join(map(str,counts)),file=sys.stderr)
sys.exit(p.returncode)`;
const outside='ungranted.txt';
function rpc(frames,grant=labels,watch=false){
 const input=frames.map(([meth,params],i)=>mcpBody(i+1,meth,params)).join('\n')+'\n',env={...appEnv,REL_AI_MCP_STATE_DIR:newState};
 if(grant) Object.assign(env,{REL_AI_MCP_READ_WORKSPACE:workspace,REL_AI_MCP_READ_PATHS:JSON.stringify(grant)});
 const p=spawnSync(watch?'/usr/bin/python3':bin,watch?['-c',monitor,bin,cfg,...labels,outside]:['--stdio','--config',cfg],{env,cwd:project,input,encoding:'utf8',timeout:18000,maxBuffer:2*1024*1024});
 assert.equal(p.status,0,p.error?.message||p.stderr);assert(!p.stdout.includes('EXCLUDED_MARKER'));
 const reply=p.stdout.trim().split('\n').map(JSON.parse);assert.equal(reply.length,frames.length);
 reply.forEach((r,i)=>assert.equal(r.id,i+1));return [reply,watch?p.stderr.match(/^opens=(\d+,\d+,\d+)$/m)[1].split(',').map(Number):null];
}
let stock,stockCalls=0;
try{
 for(const d of [home,project,oldState,newState])fs.mkdirSync(d,{mode:0o700});
 for(const [i,label] of labels.entries()){fs.mkdirSync(path.dirname(path.join(project,label)));fs.writeFileSync(path.join(project,label),contents[i],{mode:0o600});}
 fs.writeFileSync(path.join(project,outside),'SHARED Alpha Beta EXCLUDED_MARKER\n');
 fs.writeFileSync(releaseOnly,profile(oldState),{mode:0o600});fs.writeFileSync(cfg,profile(newState),{mode:0o600});
 const retained=[...labels,outside].map(p=>path.join(project,p)).concat([cfg,releaseOnly]);const pre=retained.map(sha);
 const expected=[];
 for(const gitMode of [false,true]){
  if(gitMode)assert.equal(git(['-C',project,'init','-q']).status,0);
  stock=startMcpClient({root:prepared,configPath:releaseOnly,env:{...clear,...appEnv,REL_AI_MCP_STATE_DIR:oldState},timeoutMs:20000});
  let id=1;stock.initialize(id);await stock.waitFor(id);const group=[];
  for(const a of [...cases,...controls]){stock.call(++id,'relai_search',a);group.push(stable((await stock.waitFor(id)).result));stockCalls++;}
  await stock.close();stock=null;
  if(gitMode)assert.deepEqual(group,expected);else expected.push(...group);
 }
 assert.deepEqual(expected[2].structuredContent.queries,['left only','right only','Row']);
 assert.equal(expected[4].structuredContent.resultCount,0);
 let matched=0,refused=0;const opens=[];
 for(const [i,a] of [...cases,...controls].entries()){
  const isNew=i<cases.length;const [[r],counts]=rpc([req(a)],labels,isNew);
  if(isNew){const permitted=isNew&&mode==='candidate'?1:0;const wi=labels.indexOf(a.glob);
   assert.deepEqual(counts,[Number(wi===0)*permitted,Number(wi===1)*permitted,0], 'one open only on the chosen member');opens.push(counts);}
  if(mode==='control'&&isNew){denied(r);refused++;continue;}
  assert.deepEqual(stable(r.result),expected[i]);
  if(isNew){matched++;for(const child of r.result.structuredContent.results){assert.equal(child.mode,'context');assert.equal(child.glob,a.glob);
   for(const file of child.files){assert.equal(file.path,a.glob);assert.equal(file.sha256,hash(contents[labels.indexOf(a.glob)]));}}}
 }
 const listing=rpc([['tools/list',{}]])[0][0].result.tools.find(t=>t.name==='relai_search');
 const valid=new Ajv({strict:false}).compile(listing.inputSchema);assert(controls.every(a=>valid(a)));
 assert(cases.every(a=>valid(a)===(mode==='candidate')));
 const rejects=[{...base,glob:undefined},{...base,glob:'src/**'},{...base,glob:outside},{...base,glob:'src/../src/notes.txt'},
 {...base,mode:'auto'},{...base,mode:null},{...base,fixed:false},{...base,ignoreCase:true},{...base,action:undefined},
 {...base,queries:['\tAlpha']},{...base,queries:['Álpha']},{...base,queries:[]},{...base,queries:Array(9).fill('Beta')},{...base,maxResults:201}];
 rpc(rejects.map(req))[0].forEach(denied);
 denied(rpc([req(base)],[...labels,outside])[0][0]);denied(rpc([req(base)],null)[0][0]);
 denied(rpc([req(base)],[labels[0],'src/NOTES.txt'])[0][0]);
 assert.deepEqual(pre,retained.map(sha));assert.equal(sha(bin),binHash);
 console.log(JSON.stringify({mode,tagSha,binarySha256:binHash,stockCalls,completeExactDtos:matched,priorRefusals:refused,unchangedControls:controls.length,
  failClosed:rejects.length+3,kernelOpensSelectedSiblingOutside:opens,caseSelections:cases.map(a=>a.glob),gitAndNonGitAgree:true}));
}finally{await stock?.close();fs.rmSync(temp,{recursive:true,force:true});}
