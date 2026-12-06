// Differential ordinary stdio replay vs exact tagged 1.3.0; local synthetic inputs only.
import assert from 'node:assert/strict';
import fs from 'node:fs';import os from 'node:os';import path from 'node:path';
import {pathToFileURL} from 'node:url';import {createHash} from 'node:crypto';import {spawnSync} from 'node:child_process';
const [tag,prepared,bin,binHash,mode,...extra]=process.argv.slice(2);
assert.equal(extra.length,0);assert(['control','focused','candidate'].includes(mode));
assert([tag,prepared,bin].every(path.isAbsolute));
const hash=x=>createHash('sha256').update(x).digest('hex');
const sha=p=>hash(fs.readFileSync(p));
const tagSha='d3fe775b8f61d858c6e205fba970bc4a21f43376';
const gitEnv={PATH:'/usr/bin:/bin',LC_ALL:'C',GIT_CONFIG_NOSYSTEM:'1',GIT_CONFIG_GLOBAL:'/dev/null',GIT_OPTIONAL_LOCKS:'0'};
const git=args=>spawnSync('/usr/bin/git',args,{env:gitEnv,maxBuffer:20*1024*1024});
assert.equal(sha(process.execPath),'8a22a371fd85aecf5411636574309f6380fbc42694aaf0651a089a8ef9c44e52');
assert.equal(sha(bin),binHash);assert.equal(git(['-C',tag,'rev-parse','HEAD']).stdout.toString().trim(),tagSha);
assert.equal(git(['-C',tag,'status','--porcelain','--untracked-files=all']).stdout.toString().trim(),'');
for(const p of ['src/localRepoBridge.ts','src/bridge/writeGuidance.js','src/safety.js','src/mcp/results.js',
 'src/tools/actionRegistry.js','bin/rel-ai-mcp.js','package-lock.json','test/helpers/mcp-client.mjs','test/helpers/http-mcp.mjs']){
 const ref=git(['-C',tag,'show',tagSha+':'+p]);assert.equal(ref.status,0,p);assert.equal(hash(ref.stdout),sha(path.join(prepared,p)),p);
}
const {startMcpClient}=await import(pathToFileURL(path.join(prepared,'test/helpers/mcp-client.mjs')));
const {mcpBody}=await import(pathToFileURL(path.join(prepared,'test/helpers/http-mcp.mjs')));
const temp=fs.mkdtempSync(path.join(os.tmpdir(),'relai-p57-file-pair-'));
const [home,project,stockState,state]=['home','project','stock','rust'].map(d=>path.join(temp,d));
const workspace='read-pair-fixture';
const one='src/template.TS', two='docs/note.Md', grant=[one,two];
const stockConfig=path.join(temp,'stock.json'),config=path.join(temp,'rust.json');
const clean={...gitEnv,HOME:home,TMPDIR:temp,PATH:'/usr/bin:/bin',REL_AI_MCP_DISABLE_UPDATE_CHECK:'1',
 REL_AI_MCP_ISOLATED:'1',REL_AI_REDUCED_BACKGROUND_WORK:'1'};
const clear=Object.fromEntries(Object.keys(process.env).map(k=>[k,undefined]));
const jsonConfig=stateDir=>JSON.stringify({version:7,stateDir,telemetry:{diagnosticsEnabled:false,usageReportingEnabled:false,endpoint:''},
 workspaces:{[workspace]:{path:project,commands:{},testCommands:{}}}});
function run(args,grant,connector=false){
 const focused=mode==='focused';
 const message=focused?JSON.stringify({args,grant:grant??null,workspace,project,connector}):mcpBody(1,'tools/call',{name:'relai_read',arguments:args});
 const env={...clean,REL_AI_MCP_STATE_DIR:state};if(grant)Object.assign(env,{REL_AI_MCP_READ_WORKSPACE:workspace,REL_AI_MCP_READ_PATHS:JSON.stringify(grant)});
 const r=spawnSync(bin,focused?[]:['--stdio','--config',config],{cwd:project,env,input:message+'\n',timeout:12500,encoding:'utf8',maxBuffer:2*1024*1024});
 assert.equal(r.status,0,r.error?.message||r.stderr);assert(!r.stdout.includes('UNRELATED_BYTES_CANARY'));return JSON.parse(r.stdout.trim());
}
const view=r=>{assert.equal(r?.isError,false,JSON.stringify(r));const {timeline,executed,deadlineKind,terminationCertainty,...v}=r.structuredContent;return {content:r.content,structuredContent:v,isError:r.isError};};
const outside='docs/ungranted.txt';
const content={
 [one]:'a'.repeat(999)+'🧭\r\nSel café A\r\nLast A\r\n',
 [two]:'Early B\r\nSel 雪 B\r\n'+'x'.repeat(1050)+'🧭\r\n'
};
const rg=(path,startLine,endLine)=>({path,startLine,endLine});
const defaults={workspace,guidanceMode:'none',maxBytes:1000};
const requests=[
 {...defaults,maxEntries:1,paths:[one,two]},
 {...defaults,maxEntries:1.25,paths:[two,one],startLine:2,endLine:2},
 {...defaults,maxEntries:20000,paths:[one,two],ranges:[rg(two,2,2)],startLine:1,endLine:1,guidanceMode:'compact'},
 {...defaults,maxEntries:5,paths:[two,one],ranges:[rg(one,2,3),rg(two,3,3)]},
 {...defaults,maxEntries:1,paths:[one,two],ranges:[rg(one,2,2),rg(two,2,2)],asResource:false},
];
const ok=r=>r.result?.isError===false&&r.result?.structuredContent?.ok===true;
let stock,i=0;
try{
 for(const d of [home,project,stockState,state])fs.mkdirSync(d,{mode:0o700});
 for(const p of grant){const f=path.join(project,p);fs.mkdirSync(path.dirname(f),{recursive:true,mode:0o700});fs.writeFileSync(f,content[p],{mode:0o600});}
 fs.writeFileSync(stockConfig,jsonConfig(stockState),{mode:0o600});fs.writeFileSync(config,jsonConfig(state),{mode:0o600});
 stock=startMcpClient({root:prepared,configPath:stockConfig,env:{...clear,...clean,REL_AI_MCP_STATE_DIR:stockState},timeoutMs:20000});
 stock.initialize(++i);await stock.waitFor(i);
 const readStock=async args=>{stock.call(++i,'relai_read',args);return view((await stock.waitFor(i)).result);};
 const compared=[];
 for(const q of requests){
  const withCap=await readStock(q),{maxEntries,...base}=q;
  assert.deepEqual(withCap,await readStock(base),'limit is inert for tagged exact file items');
  compared.push(withCap);
 }
 await stock.close();stock=null;
 const outsidePath=path.join(project,outside);fs.writeFileSync(outsidePath,'UNRELATED_BYTES_CANARY\r\n');
 const files=[...grant.map(f=>path.join(project,f)),stockConfig,config,outsidePath],before=files.map(sha);
 for(const [j,q] of requests.entries()){
  const {maxEntries,...base}=q,reference=compared[j],old=run(base,grant),actual=run(q,grant);
  assert.deepEqual(view(old.result),reference);
  if(mode==='control')assert(actual.error&&!ok(actual),JSON.stringify(actual));
  else assert.deepEqual(view(actual.result),reference);
  const {items,requestedCount,returnedCount,skipped}=reference.structuredContent;
  assert.equal(requestedCount,2);assert.equal(returnedCount,2);assert.deepEqual(skipped,[]);
  assert.deepEqual(items.map(r=>r.path),q.paths);assert(items.every(r=>r.type==='file'));
  for(const item of items){
   assert.equal(item.bytes,Buffer.byteLength(content[item.path]));
   assert.equal(item.sha256,hash(content[item.path]));
   assert.equal(item.returnedBytes,Buffer.byteLength(item.content));
  }
  if(j===1){assert.deepEqual(items.map(r=>r.content),['Sel 雪 B\r\n','Sel café A\r\n']);}
  if(j===0){assert(items.every(r=>r.truncated));assert.equal(items[0].content,'a'.repeat(999));}
 }
 const q=requests[0],rejected=[
  [{...q,maxEntries:0},grant],[{...q,maxEntries:20001},grant],[{...q,maxEntries:'1'},grant],
  [{...q,maxEntries:null},grant],[{...q,paths:[one,one]},grant],[{...q,paths:[one]},grant],
  [{...q,paths:[one,one,two]},grant],[{...q,paths:undefined,ranges:[rg(one,1,1),rg(two,1,1)]},grant],
  [{...q,paths:[one,outside]},grant],[{...q,ranges:[rg(outside,1,1)]},grant],
  [{...q,workspace:'outside'},grant],[q,[one]],[q,null],[q,[...grant,outside]],
 ];
 for(const [args,g] of rejected)assert(!ok(run(args,g)),JSON.stringify(args));
 if(mode==='focused')assert(!ok(run(q,grant,true)));
 assert.deepEqual(files.map(sha),before);assert.equal(sha(bin),binHash);
 console.log(JSON.stringify({mode,tagSha,serviceSha256:binHash,taggedStdioCalls:2*requests.length,
  matchedNewPairRequests:mode==='control'?0:requests.length,oldPairRefusals:mode==='control'?requests.length:0,
  matchedRetainedReceipts:requests.length,unchangedRefusals:rejected.length,orderAndDigestsExact:true,
  scope:'local stdio, explicit pair of distinct ordinary exact files; maxEntries has no effect and no directory is selected'}));
}finally{await stock?.close();fs.rmSync(temp,{recursive:true,force:true});}
