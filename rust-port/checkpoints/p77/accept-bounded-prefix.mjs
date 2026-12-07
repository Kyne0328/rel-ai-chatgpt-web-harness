// Differential ordinary stdio replay vs exact tagged 1.3.0; local synthetic inputs only.
import assert from 'node:assert/strict';
import fs from 'node:fs';import os from 'node:os';import path from 'node:path';
import {pathToFileURL} from 'node:url';import {createHash} from 'node:crypto';import {spawnSync} from 'node:child_process';
const [tag,prepared,bin,binHash,mode,...extra]=process.argv.slice(2);
assert.equal(extra.length,0);assert(['control','candidate'].includes(mode));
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
const temp=fs.mkdtempSync(path.join(os.tmpdir(),'relai-p35-large-prefix-'));
const [home,project,stockState,state]=['home','project','stock','rust'].map(d=>path.join(temp,d));
const workspace='range-ledger',label='ledger.txt',smallLabel='small.txt',leaf=path.join(project,label),small=path.join(project,smallLabel);
const stockConfig=path.join(temp,'stock.json'),config=path.join(temp,'rust.json');
const clean={...gitEnv,HOME:home,TMPDIR:temp,PATH:'/usr/bin:/bin',REL_AI_MCP_DISABLE_UPDATE_CHECK:'1',
 REL_AI_MCP_ISOLATED:'1',REL_AI_REDUCED_BACKGROUND_WORK:'1'};
const clear=Object.fromEntries(Object.keys(process.env).map(k=>[k,undefined]));
const jsonConfig=stateDir=>JSON.stringify({version:7,stateDir,telemetry:{diagnosticsEnabled:false,usageReportingEnabled:false,endpoint:''},
 workspaces:{[workspace]:{path:project,commands:{},testCommands:{}}}});
const body='x'.repeat(7*16384-1)+'🧾\r\nsecond ledger line\r\n'+'a'.repeat(999)+'雪🦀\r\nlast line no LF �';
const w=(startLine,endLine,p=label)=>({path:p,startLine,endLine});
const q=(ranges,maxBytes=1000)=>({workspace,ranges,maxBytes,guidanceMode:'none'});
const priorCases=[
 q([w(4,4),w(2,2)]),q([w(2,4),w(4,4)],4000),q([w(3,3),w(1,1)]),
 q([w(30,40),w(2,3),w(4,4)]),q(Array.from({length:8},(_,i)=>w(8-i,8-i)),2048),
 q([w(200,454),w(2,2)],8192)
];
const prefix=endLine=>({path:label,endLine});
// Exact P35 request payloads, promoted from old guard probes when P77
// added repeat-preserving plain ranges. Keep each original fixture and order.
const promoted=[
 q([w(2,2),w(2,2)]),q([w(1,4),prefix(4)]),q([prefix(1),prefix(1)])
];
const cases=[
 {workspace,paths:[label],endLine:1,maxBytes:1000,guidanceMode:'none'},
 {workspace,paths:[label],endLine:4,maxBytes:8000,guidanceMode:'none'},
 q([prefix(2)]),q([w(4,4),prefix(1),w(2,2)],2000),
 q([prefix(3),w(4,4)],1000),q([prefix(256)],7000),
 q([prefix(2),prefix(1),prefix(3)],1000)
];
const old=[
 ...priorCases,
 {workspace,paths:[label],startLine:2,endLine:2,maxBytes:1000,guidanceMode:'none'},
 q([w(3,3)]),q([w(4,4)]),q([w(10,11)]),
 q([w(2,2,smallLabel),w(1,2,smallLabel)])
];
function run(args,grant=[label],connector=false){
 const focus=mode==='focused';
 const message=focus?JSON.stringify({args,grant,connector,workspace,project}):mcpBody(1,'tools/call',{name:'relai_read',arguments:args});
 const env={...clean,REL_AI_MCP_STATE_DIR:state};if(grant)Object.assign(env,{REL_AI_MCP_READ_WORKSPACE:workspace,REL_AI_MCP_READ_PATHS:JSON.stringify(grant)});
 const r=spawnSync(bin,focus?[]:['--stdio','--config',config],{cwd:project,env,input:message+'\n',timeout:12500,encoding:'utf8',maxBuffer:2*1024*1024});
 assert.equal(r.status,0,r.error?.message||r.stderr);assert(!r.stdout.includes('UNRELATED_BYTES_CANARY'));return JSON.parse(r.stdout.trim());
}
const isOk=r=>r.result?.structuredContent?.ok===true;
const view=r=>{assert.equal(r?.isError,false,JSON.stringify(r));const {timeline,executed,deadlineKind,terminationCertainty,...v}=r.structuredContent;return {content:r.content,structuredContent:v,isError:r.isError};};
let stock,i=0;
try{
 for(const d of [home,project,stockState,state])fs.mkdirSync(d,{mode:0o700});
 fs.writeFileSync(leaf,body,{mode:0o600});fs.writeFileSync(small,'short\r\nalso short\r\nlast no LF',{mode:0o600});
 fs.writeFileSync(stockConfig,jsonConfig(stockState),{mode:0o600});fs.writeFileSync(config,jsonConfig(state),{mode:0o600});
 stock=startMcpClient({root:prepared,configPath:stockConfig,env:{...clear,...clean,REL_AI_MCP_STATE_DIR:stockState},timeoutMs:20000});
 stock.initialize(++i);await stock.waitFor(i);
 const tagged=[];
 for(const args of [...cases,...old,...promoted]){
  stock.call(++i,'relai_read',args);tagged.push(view((await stock.waitFor(i)).result));
 }
 await stock.close();stock=null;
 const unrelated=path.join(project,'not-granted.txt');fs.writeFileSync(unrelated,'UNRELATED_BYTES_CANARY\n');
 const saved=[leaf,small,stockConfig,config,unrelated];const before=saved.map(sha);
 assert.deepEqual(tagged[0].structuredContent.items[0].lineRange,{startLine:1,endLine:1,totalLines:4});
 assert.equal(tagged[0].structuredContent.items[0].returnedBytes,1000);
 assert(tagged[2].structuredContent.truncated);
 assert.deepEqual(tagged[3].structuredContent.items.map(i=>i.lineRange.startLine),[4,1,2]);
 assert.equal(tagged[5].structuredContent.items[0].lineRange.endLine,4);
 let matched=0;
 for(const [index,args] of cases.entries()){
  const r=run(args);
  if(mode==='control'){assert(!isOk(r));assert.equal(r.result.structuredContent.skipped.length,(args.ranges||args.paths).length);}
  else{assert(isOk(r),JSON.stringify(r));assert.deepEqual(view(r.result),tagged[index]);matched++;}
 }
 for(const [index,args] of old.entries()){
  const r=run(args,[index===old.length-1?smallLabel:label]);
  assert.deepEqual(view(r.result),tagged[cases.length+index]);
 }
 for(const [index,args] of promoted.entries()){
  const expected=tagged[cases.length+old.length+index],actual=run(args);
  assert.equal(expected.structuredContent.returnedCount,2);
  assert.deepEqual(expected.structuredContent.items[0],expected.structuredContent.items[1]);
  if(mode==='control')assert(!isOk(actual));
  else assert.deepEqual(view(actual.result),expected);
 }
 const good=priorCases[0];
 const negative=[
  [q([w(2,2),w(2,2)],8193)],[q([w(2,2),w(2,3)],8193)],
  [q([w(1,255),w(256,257)])],[q([w(1,257),w(260,260)])],
  [q(Array.from({length:9},(_,i)=>w(i+1,i+1)))],[q([w(2,2),{path:label,startLine:4}])],
  [q([w(1,129),prefix(129)])],[q([w(2,2),prefix(256)])],[q([prefix(257)])],[q([prefix(0)])],[q(Array.from({length:9},()=>prefix(1)))],[q([w(2,2),w(4,1)])],
  [{...good,paths:[label]}],[{...good,startLine:1}],[{...good,endLine:9}],
  [{...good,maxBytes:999}],[{...good,guidanceMode:'full'}],[{...good,workspace:'outside'}],
  [q([w(2,2),w(4,4,'not-granted.txt')])],
  [good,[label,smallLabel]],[good,['not-granted.txt']],[q([w(2,2,'huge.txt'),w(3,3,'huge.txt')]),['huge.txt']]
 ];
 fs.writeFileSync(path.join(project,'huge.txt'),'b'.repeat(256*1024+1));
 for(const [a,g] of negative)assert(!isOk(run(a,g)),JSON.stringify(a));
 const mixed=run(q([w(2,2),w(2,2,smallLabel)]),[label,smallLabel]).result.structuredContent;
 assert.equal(mixed.partial,true);assert.equal(mixed.requestedCount,2);assert.equal(mixed.returnedCount,1);
 assert.deepEqual(mixed.items.map(i=>i.path),[smallLabel]);assert.deepEqual(mixed.skipped,[{path:label,reason:'unavailable'}]);
 if(mode==='focused')assert(!isOk(run(good,[label],true)));
 else assert(!isOk(run(good,null)));
 assert.deepEqual(saved.map(sha),before);assert.equal(sha(bin),binHash);
 console.log(JSON.stringify({mode,tagSha,sha256:binHash,taggedStdioCases:tagged.length,matchingBoundedPrefixRequests:matched,
  promotedExactP35Payloads:promoted.length,promotedPositiveMatches:mode==='control'?0:promoted.length,controlRefusals:mode==='control'?cases.length:0,olderExplicitAndSmallControls:old.length,failClosedCases:negative.length+1,
  sameBytesAfterReplay:true,existingMixedGrantPartialUnchanged:true,isolatedScope:'single existing granted text file; 8 budgeted explicit windows; 256 KiB input and existing aggregate 16 KiB/256 lines output caps',
  timingFieldsExcluded:['timeline','executed','deadlineKind','terminationCertainty']}));
}finally{await stock?.close();fs.rmSync(temp,{recursive:true,force:true});}
