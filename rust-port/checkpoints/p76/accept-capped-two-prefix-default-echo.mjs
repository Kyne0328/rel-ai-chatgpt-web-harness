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
const temp=fs.mkdtempSync(path.join(os.tmpdir(),'relai-p71-two-prefix-echo-'));
const [home,project,stockState,state]=['home','project','stock','rust'].map(d=>path.join(temp,d));
const workspace='large-continuation-fixture';
const label='notes/long.md', grant=[label], file=path.join(project,label);
const stockConfig=path.join(temp,'stock.json'),config=path.join(temp,'rust.json');
const clean={...gitEnv,HOME:home,TMPDIR:temp,PATH:'/usr/bin:/bin',REL_AI_MCP_DISABLE_UPDATE_CHECK:'1',
 REL_AI_MCP_ISOLATED:'1',REL_AI_REDUCED_BACKGROUND_WORK:'1'};
const clear=Object.fromEntries(Object.keys(process.env).map(k=>[k,undefined]));
const jsonConfig=stateDir=>JSON.stringify({version:7,stateDir,telemetry:{diagnosticsEnabled:false,usageReportingEnabled:false,endpoint:''},
 workspaces:{[workspace]:{path:project,commands:{},testCommands:{}}}});
function run(args,grant){
 const focused=mode==='focused';
 const message=focused?JSON.stringify({args,grant:grant??null,workspace,project,connector:false}):mcpBody(1,'tools/call',{name:'relai_read',arguments:args});
 const env={...clean,REL_AI_MCP_STATE_DIR:state};if(grant)Object.assign(env,{REL_AI_MCP_READ_WORKSPACE:workspace,REL_AI_MCP_READ_PATHS:JSON.stringify(grant)});
 const r=spawnSync(bin,focused?[]:['--stdio','--config',config],{cwd:project,env,input:message+'\n',timeout:12500,encoding:'utf8',maxBuffer:2*1024*1024});
 assert.equal(r.status,0,r.error?.message||r.stderr);assert(!r.stdout.includes('UNRELATED_BYTES_CANARY'));return JSON.parse(r.stdout.trim());
}
const view=r=>{assert.equal(r?.isError,false,JSON.stringify(r));const {timeline,executed,deadlineKind,terminationCertainty,...v}=r.structuredContent;return {content:r.content,structuredContent:v,isError:r.isError};};
const rows=Array.from({length:175},(_,i)=>i===12?'Café 雪 🧭':('Synthetic '+i+': ').padEnd(780,'x'));
rows[0]='u'.repeat(999)+'🧭 trailing';
const source=Buffer.from(rows.join('\r\n')),srcHash=hash(source);
const marker='not-granted.txt';
assert(source.length>96*1024 && source.length<256*1024);
const range=(startLine,endLine,p=label)=>({path:p,startLine,endLine});
const two=(first,second,guidanceMode='none',maxBytes=1000)=>({
 workspace,startLine:first.startLine,endLine:first.endLine,ranges:[first,second],guidanceMode,maxBytes
});
const cases=[
 two(range(undefined,13),range(14,14)),
 {...two(range(1,1),range(13,13)),startLine:undefined},
 {...two(range(undefined,11),range(13,14),'compact'),startLine:1},
 two(range(undefined,255),range(256,256),'none',8192),
];
const positive=r=>r.result?.isError===false&&r.result?.structuredContent?.ok===true;
let stock,i=0;
try{
 for(const d of [home,project,stockState,state])fs.mkdirSync(d,{mode:0o700});
 fs.mkdirSync(path.dirname(file),{mode:0o700});fs.writeFileSync(file,source,{mode:0o600});
 fs.writeFileSync(stockConfig,jsonConfig(stockState),{mode:0o600});fs.writeFileSync(config,jsonConfig(state),{mode:0o600});
 stock=startMcpClient({root:prepared,configPath:stockConfig,env:{...clear,...clean,REL_AI_MCP_STATE_DIR:stockState},timeoutMs:20000});
 stock.initialize(++i);await stock.waitFor(i);
 const callStock=async a=>{stock.call(++i,'relai_read',a);return view((await stock.waitFor(i)).result);};
 const broad={workspace,paths:[label],startLine:2,endLine:14,maxBytes:1000,guidanceMode:'none'};
 const rustBroad=view(run(broad,grant).result);assert.deepEqual(rustBroad,await callStock(broad));
 const {path:returned,lineRange,truncated}=rustBroad.structuredContent.items[0];
 assert.equal(returned,label);assert.equal(truncated,true);assert.equal(lineRange.endLine,14);
 const continuationEnd=lineRange.endLine-1;
 cases[0]=two(range(undefined,continuationEnd,returned),range(lineRange.endLine,lineRange.endLine,returned));
 const tagged=[];
 for(const a of cases){
  const echoed=await callStock(a);
  const {startLine,endLine,...plain}=a;
  assert.deepEqual(echoed,await callStock(plain),'tagged receipts depend on the ranges only');
  tagged.push(echoed);
 }
 const formerlyRefused={...cases[0],ranges:[cases[0].ranges[0]]};
 const soleReference=await callStock(formerlyRefused);
 await stock.close();stock=null;
 const outside=path.join(project,marker);
 fs.writeFileSync(outside,'UNRELATED_BYTES_CANARY\r\n');
 const pinned=[file,stockConfig,config,outside],before=pinned.map(sha);
 for(const [j,a] of cases.entries()){
  const {startLine,endLine,...plain}=a;
  assert.deepEqual(view(run(plain,grant).result),tagged[j]);
  const {items,requestedCount,returnedCount,skipped}=tagged[j].structuredContent;
  assert.equal(requestedCount,2);assert.equal(returnedCount,2);assert.deepEqual(skipped,[]);
  for(const [i,row] of items.entries()){
   assert.equal(row.path,label);assert.equal(row.sha256,srcHash);assert.equal(row.bytes,source.length);
   assert.equal(row.returnedBytes,Buffer.byteLength(row.content));assert.equal(row.lineRange.startLine,a.ranges[i].startLine??1);
  }
  if(j===0)assert.deepEqual(items.map(i=>i.lineRange.endLine),[continuationEnd,14]);
  if(j===1)assert.equal(items[0].content,'u'.repeat(999));
  if(j===2){assert.deepEqual(items.map(i=>i.truncated),[true,false]);assert(items.every(i=>i.writeHint));}
  if(j===3)assert.equal(items[1].content,'');
  const candidate=run(a,grant);
  if(mode==='control'){
   assert(!positive(candidate));
   assert.deepEqual(candidate.result?.structuredContent?.skipped,[{path:label,reason:'unavailable'},{path:label,reason:'unavailable'}]);
  }else assert.deepEqual(view(candidate.result),tagged[j],JSON.stringify(a));
 }
 const soleCandidate=run(formerlyRefused,grant);
 if(mode==='control')assert(!positive(soleCandidate));
 else assert.deepEqual(view(soleCandidate.result),soleReference);
 const one=cases[0];
 const denied=[
  [{...one,startLine:2},grant],[{...one,endLine:14},grant],
  [{...one,startLine:1,endLine:undefined},grant],
  [{...one,ranges:[range(2,13),one.ranges[1]]},grant],
  [{...one,startLine:12,endLine:14,ranges:[range(12,13)]},grant],[{...one,ranges:[...one.ranges,range(15,15)]},grant],
  [{...one,ranges:[one.ranges[0],one.ranges[0]]},grant],
  [{...one,paths:[label]},grant],[{...one,ranges:[one.ranges[0],range(14,14,marker)]},grant],
  [two(range(undefined,256),range(257,257)),grant],[{...one,maxBytes:8193},grant],
  [{...one,guidanceMode:'full'},grant],[{...one,maxBytes:undefined},grant],
  [{...one,workspace:'other'},grant],[one,[label,marker]],[one,null],
 ];
 for(const [a,g] of denied){assert(!positive(run(a,g)),JSON.stringify(a));}
 assert.deepEqual(pinned.map(sha),before);assert.equal(sha(bin),binHash);
 console.log(JSON.stringify({mode,tag:tagSha,serviceSha256:binHash,stockStdioComparisons:2+2*cases.length,
  newMatches:mode==='control'?0:cases.length,priorUnavailable:mode==='control'?cases.length:0,
  retainedNoDefault:cases.length,formerSinglePrefixPositive:mode!=='control',unchangedRefusals:denied.length,selectedFromFirstReply:continuationEnd,
  fileBytes:source.length,oneExactGrantOnly:true,
  limits:'two distinct windows, explicit <=16 KiB aggregate, <=256 aggregate lines, <=256 KiB file, no extra descriptor'}));
}finally{await stock?.close();fs.rmSync(temp,{recursive:true,force:true});}
