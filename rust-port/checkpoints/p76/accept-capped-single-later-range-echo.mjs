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
const temp=fs.mkdtempSync(path.join(os.tmpdir(),'relai-p76-single-later-range-echo-'));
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
const explicit=(only,guidanceMode='none',maxBytes=1000)=>({
 workspace,startLine:only.startLine,endLine:only.endLine,ranges:[only],guidanceMode,maxBytes
});
const cases=[
 explicit(range(13,13)),
 explicit(range(12,13)),
 explicit(range(12,15),'compact'),
 explicit(range(174,176),'none',4096),
 explicit(range(2,257),'none',16384),
 explicit(range(199,199),'compact',1500),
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
 const follow=lineRange.endLine-1;
 cases[0]=explicit(range(follow,follow,returned));
 // These are the unchanged request payloads previously denied in the P55,
 // P71 and P75 gate fixtures. P55 and P75 used the identical wire form.
 const formerlyRefused=startLine=>({workspace,startLine,endLine:13,
  ranges:[{path:'notes/long.md',startLine,endLine:13}],guidanceMode:'none',maxBytes:1000});
 assert.deepEqual(cases[0],formerlyRefused(13));
 assert.deepEqual(cases[1],formerlyRefused(12));
 const tagged=[];
 for(const a of cases){
  const echoed=await callStock(a);
  const {startLine,endLine,...plain}=a;
  assert.deepEqual(echoed,await callStock(plain),'tagged receipts depend on the ranges only');
  tagged.push(echoed);
 }
 await stock.close();stock=null;
 const outside=path.join(project,marker);
 fs.writeFileSync(outside,'UNRELATED_BYTES_CANARY\r\n');
 const pinned=[file,stockConfig,config,outside],before=pinned.map(sha);
 for(const [j,a] of cases.entries()){
  const {startLine,endLine,...plain}=a;
  assert.deepEqual(view(run(plain,grant).result),tagged[j]);
  const {items,requestedCount,returnedCount,skipped}=tagged[j].structuredContent;
  assert.equal(requestedCount,1);assert.equal(returnedCount,1);assert.deepEqual(skipped,[]);
  for(const [i,row] of items.entries()){
   assert.equal(row.path,label);assert.equal(row.sha256,srcHash);assert.equal(row.bytes,source.length);
   assert.equal(row.returnedBytes,Buffer.byteLength(row.content));assert.equal(row.lineRange.startLine,a.ranges[i].startLine);
  }
  if(j===0)assert.equal(items[0].content,rows[12]+'\r\n');
  if(j===1){assert(!items[0].truncated);assert.equal(items[0].content,rows[11]+'\r\n'+rows[12]+'\r\n');}
  if(j===2){assert(items[0].truncated);assert(items[0].writeHint);}
  if(j===3)assert.equal(items[0].lineRange.endLine,rows.length);
  if(j===5)assert.equal(items[0].content,'');
  const candidate=run(a,grant);
  if(mode==='control'){
   assert(!positive(candidate));
   assert.deepEqual(candidate.result?.structuredContent?.skipped,[{path:label,reason:'unavailable'}]);
  }else assert.deepEqual(view(candidate.result),tagged[j],JSON.stringify(a));
 }
 const one=cases[0];
 const denied=[
  [{...one,startLine:12},grant],[{...one,endLine:14},grant],
  [{...one,startLine:undefined},grant],[{...one,endLine:undefined},grant],
  [{...one,ranges:[range(12,13)]},grant],[{...one,ranges:[range(13,undefined)]},grant],
  [{...one,ranges:[one.ranges[0],one.ranges[0]]},grant],
  [{...one,ranges:[one.ranges[0],range(14,14),range(15,15)]},grant],
  [{...one,paths:[label,label]},grant],[{...one,ranges:[range(13,13,marker)]},grant],
  [explicit(range(2,258)),grant],[{...one,maxBytes:16385},grant],
  [{...one,guidanceMode:'full'},grant],[{...one,maxBytes:undefined},grant],
  [{...one,workspace:'other'},grant],[one,[label,marker]],[one,null],
 ];
 for(const [a,g] of denied){assert(!positive(run(a,g)),JSON.stringify(a));}
 assert.deepEqual(pinned.map(sha),before);assert.equal(sha(bin),binHash);
 console.log(JSON.stringify({mode,tag:tagSha,serviceSha256:binHash,stockStdioComparisons:1+2*cases.length,
  newMatches:mode==='control'?0:cases.length,priorUnavailable:mode==='control'?cases.length:0,
  retainedNoDefault:cases.length,unchangedRefusals:denied.length,selectedFromFirstReply:follow,
  fileBytes:source.length,oneExactGrantOnly:true,historicalPayloads:["P55","P71","P75"],
  limits:'one effective window, explicit <=16 KiB, <=256 lines, <=256 KiB file, no extra descriptor'}));
}finally{await stock?.close();fs.rmSync(temp,{recursive:true,force:true});}
