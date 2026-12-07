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
const temp=fs.mkdtempSync(path.join(os.tmpdir(),'relai-p37-large-compact-'));
const [home,project,stockState,state]=['home','project','stock','rust'].map(d=>path.join(temp,d));
const workspace='range-ledger',label='ledger.txt',smallLabel='small.txt',leaf=path.join(project,label),small=path.join(project,smallLabel);
const stockConfig=path.join(temp,'stock.json'),config=path.join(temp,'rust.json');
const clean={...gitEnv,HOME:home,TMPDIR:temp,PATH:'/usr/bin:/bin',REL_AI_MCP_DISABLE_UPDATE_CHECK:'1',
 REL_AI_MCP_ISOLATED:'1',REL_AI_REDUCED_BACKGROUND_WORK:'1'};
const clear=Object.fromEntries(Object.keys(process.env).map(k=>[k,undefined]));
const jsonConfig=stateDir=>JSON.stringify({version:7,stateDir,telemetry:{diagnosticsEnabled:false,usageReportingEnabled:false,endpoint:''},
 workspaces:{[workspace]:{path:project,commands:{},testCommands:{}}}});
const body='x'.repeat(7*16384-1)+'🧾\r\nsecond ledger line\r\n'+'a'.repeat(999)+'雪🦀\r\nlast line no LF �';
function run(args,grant=[label],connector=false){
 const focus=mode==='focused';
 const message=focus?JSON.stringify({args,grant,connector,workspace,project}):mcpBody(1,'tools/call',{name:'relai_read',arguments:args});
 const env={...clean,REL_AI_MCP_STATE_DIR:state};if(grant)Object.assign(env,{REL_AI_MCP_READ_WORKSPACE:workspace,REL_AI_MCP_READ_PATHS:JSON.stringify(grant)});
 const r=spawnSync(bin,focus?[]:['--stdio','--config',config],{cwd:project,env,input:message+'\n',timeout:12500,encoding:'utf8',maxBuffer:2*1024*1024});
 assert.equal(r.status,0,r.error?.message||r.stderr);assert(!r.stdout.includes('UNRELATED_BYTES_CANARY'));return JSON.parse(r.stdout.trim());
}
const isOk=r=>r.result?.structuredContent?.ok===true;
const view=r=>{assert.equal(r?.isError,false,JSON.stringify(r));const {timeline,executed,deadlineKind,terminationCertainty,...v}=r.structuredContent;return {content:r.content,structuredContent:v,isError:r.isError};};

const hint='Large or interpolation-heavy file — prefer relai_edit with oldText/newText over a full rewrite.';
const upperLabel='exact-limit.txt', ordinaryLabel='ordinary-ceiling.txt', aboveLabel='above-ordinary-ceiling.txt';
const padded=(bytes)=>'café fixed first row\r\n'+'a'.repeat(bytes-Buffer.byteLength('café fixed first row\r\n'));
const range=(startLine,endLine,p=label)=>({path:p,startLine,endLine});
const prefix=(endLine,p=label)=>({path:p,endLine});
const q=(ranges,maxBytes=1000,guidanceMode='compact')=>({workspace,ranges,maxBytes,guidanceMode});
const fromPath=(endLine,p=label)=>({workspace,paths:[p],endLine,maxBytes:1000,guidanceMode:'compact'});
const changed=[
 [fromPath(1),label],[q([prefix(2)]),label],[q([range(4,4),prefix(1),range(2,2)],2000),label],
 [q([range(30,40),range(2,3),range(4,4)],1500),label],
 [q(Array.from({length:8},(_,i)=>range(8-i,8-i)),2048),label],
 [q([prefix(256)],8000),label],[fromPath(2,upperLabel),upperLabel],[fromPath(1,aboveLabel),aboveLabel],
];
const old=[
 [{...fromPath(1),guidanceMode:'none'},label],
 [q([range(4,4),prefix(1)],1000,'none'),label],
 [q([prefix(2,smallLabel)]),smallLabel],
 [fromPath(1,ordinaryLabel),ordinaryLabel],
 [{...fromPath(1,smallLabel),guidanceMode:'full'},smallLabel],
 // P70: matching zero-ambiguity prefix echo, formerly refused here.
 [{...fromPath(1),ranges:[prefix(1)]},label],
];
const withoutHint=r=>{
 const comparable=structuredClone(r);
 for(const item of comparable.structuredContent.items) delete item.writeHint;
 return comparable;
};
let stock,i=0;
try{
 for(const d of [home,project,stockState,state])fs.mkdirSync(d,{mode:0o700});
 fs.writeFileSync(leaf,body,{mode:0o600});fs.writeFileSync(small,'short café\r\nfinal line',{mode:0o600});
 for(const [p,n] of [[upperLabel,256*1024],[ordinaryLabel,96*1024],[aboveLabel,96*1024+1]])
  fs.writeFileSync(path.join(project,p),padded(n),{mode:0o600});
 fs.writeFileSync(stockConfig,jsonConfig(stockState),{mode:0o600});fs.writeFileSync(config,jsonConfig(state),{mode:0o600});
 stock=startMcpClient({root:prepared,configPath:stockConfig,env:{...clear,...clean,REL_AI_MCP_STATE_DIR:stockState},timeoutMs:20000});
 stock.initialize(++i);await stock.waitFor(i);
 const tagged=[];
 for(const [args] of [...changed,...old]){
  stock.call(++i,'relai_read',args);tagged.push(view((await stock.waitFor(i)).result));
 }
 await stock.close();stock=null;
 const unrelated=path.join(project,'not-granted.txt');fs.writeFileSync(unrelated,'UNRELATED_BYTES_CANARY\n');
 const saved=[leaf,small,stockConfig,config,unrelated,...[upperLabel,ordinaryLabel,aboveLabel].map(p=>path.join(project,p))];
 const before=saved.map(sha);
 for(const [j,[args,p]] of changed.entries()){
  const expected=tagged[j], out=run(args,[p]), noHint=run({...args,guidanceMode:'none'},[p]);
  for(const row of expected.structuredContent.items){
   assert.equal(row.writeHint,hint);assert.equal(row.writeGuidance,undefined);
  }
  assert.deepEqual(withoutHint(expected),view(noHint.result),'none must preserve selected bytes and range projection');
  if(mode==='control'){assert(!isOk(out));assert.equal(out.result.structuredContent.skipped.length,(args.ranges||args.paths).length);}
  else assert.deepEqual(view(out.result),expected);
 }
 for(const [j,[args,p]] of old.entries())assert.deepEqual(view(run(args,[p]).result),tagged[changed.length+j]);
 assert.equal(tagged[3].structuredContent.items[0].content,'');
 assert.equal(tagged[4].structuredContent.items.length,8);
 assert.equal(tagged[6].structuredContent.items[0].bytes,256*1024);
 assert.equal(tagged[7].structuredContent.items[0].bytes,96*1024+1);
 const good=changed[0][0];
 const negative=[
  [q([range(2,2),range(2,2)],8193)],[q([range(2,2),range(2,3)],8193)],
  [q([range(2,2),prefix(256)])],[q([prefix(257)])],[q([prefix(0)])],
  [q(Array.from({length:9},(_,i)=>range(i+1,i+1)))],[q([{path:label,startLine:4}])],
  [q([range(1,129),prefix(129)])],[q([range(4,1)])],
  [{...q([prefix(1)]),startLine:1}],
  [{...good,endLine:undefined}],[{...good,maxBytes:undefined}],[{...good,maxBytes:999}],
  [{...good,guidanceMode:'full'}],[{...good,guidanceMode:undefined}],[{...good,workspace:'outside'}],
  [q([range(2,2),range(4,4,'not-granted.txt')])],[good,[label,smallLabel]],[good,['not-granted.txt']],
  [fromPath(1,'huge.txt'),['huge.txt']],[fromPath(1,'invalid.txt'),['invalid.txt']],
  [fromPath(1,'symlink.txt'),['symlink.txt']],
 ];
 fs.writeFileSync(path.join(project,'huge.txt'),padded(256*1024+1));
 fs.writeFileSync(path.join(project,'invalid.txt'),Buffer.alloc(96*1024+1));
 fs.symlinkSync(label,path.join(project,'symlink.txt'));
 for(const [a,g] of negative)assert(!isOk(run(a,g)),JSON.stringify(a));
 const mixed=run(q([range(2,2),range(2,2,smallLabel)]),[label,smallLabel]).result.structuredContent;
 assert.equal(mixed.partial,true);assert.equal(mixed.requestedCount,2);assert.equal(mixed.returnedCount,1);
 assert.deepEqual(mixed.items.map(i=>i.path),[smallLabel]);assert.deepEqual(mixed.skipped,[{path:label,reason:'unavailable'}]);
 if(mode==='focused')assert(!isOk(run(good,[label],true)));
 else assert(!isOk(run(good,null)));
 assert.deepEqual(saved.map(sha),before);assert.equal(sha(bin),binHash);
 console.log(JSON.stringify({mode,tagSha,sha256:binHash,taggedStdioCases:tagged.length,
  matchingLargeCompact:mode==='control'?0:changed.length,priorCompactRefusals:mode==='control'?changed.length:0,
  noneVariantsWithIdenticalSelectedBytes:changed.length,retainedTaggedControls:old.length,failClosedCases:negative.length+1,
  unchangedFixture:true,mixedGrantPartialUnchanged:true,admittedBand:'96 KiB + 1 through 256 KiB inclusive',
  scopedTo:'existing sole-file local finite window fallback; 8 windows, 16 KiB/256 lines aggregate ceiling; compact static hint only',
  timingFieldsExcluded:['timeline','executed','deadlineKind','terminationCertainty']}));
}finally{await stock?.close();fs.rmSync(temp,{recursive:true,force:true});}
