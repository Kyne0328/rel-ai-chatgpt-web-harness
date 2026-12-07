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
 'src/tools/actionRegistry.js','src/mcp/transportFallback.ts','src/mcpServer.ts','bin/rel-ai-mcp.js','package-lock.json','test/helpers/mcp-client.mjs','test/helpers/http-mcp.mjs']){
 const ref=git(['-C',tag,'show',tagSha+':'+p]);assert.equal(ref.status,0,p);assert.equal(hash(ref.stdout),sha(path.join(prepared,p)),p);
}
const {startMcpClient}=await import(pathToFileURL(path.join(prepared,'test/helpers/mcp-client.mjs')));
const {mcpBody}=await import(pathToFileURL(path.join(prepared,'test/helpers/http-mcp.mjs')));
const temp=fs.mkdtempSync(path.join(os.tmpdir(),'relai-p44-schema-'));
const [home,project,stockState,state]=['home','project','stock','rust'].map(d=>path.join(temp,d));
const workspace='range-ledger',label='ledger.txt',smallLabel='small.txt',leaf=path.join(project,label),small=path.join(project,smallLabel);
const stockConfig=path.join(temp,'stock.json'),config=path.join(temp,'rust.json');
const clean={...gitEnv,HOME:home,TMPDIR:temp,PATH:'/usr/bin:/bin',REL_AI_MCP_DISABLE_UPDATE_CHECK:'1',
 REL_AI_MCP_ISOLATED:'1',REL_AI_REDUCED_BACKGROUND_WORK:'1'};
const clear=Object.fromEntries(Object.keys(process.env).map(k=>[k,undefined]));
const jsonConfig=stateDir=>JSON.stringify({version:7,stateDir,telemetry:{diagnosticsEnabled:false,usageReportingEnabled:false,endpoint:''},
 workspaces:{[workspace]:{path:project,commands:{},testCommands:{}}}});
function run(args,grant=[label],connector=false){
 const focus=mode==='focused';
 const message=focus?JSON.stringify({args,grant,connector,workspace,project}):mcpBody(1,'tools/call',{name:'relai_read',arguments:args});
 const env={...clean,REL_AI_MCP_STATE_DIR:state};if(grant)Object.assign(env,{REL_AI_MCP_READ_WORKSPACE:workspace,REL_AI_MCP_READ_PATHS:JSON.stringify(grant)});
 const r=spawnSync(bin,focus?[]:['--stdio','--config',config],{cwd:project,env,input:message+'\n',timeout:12500,encoding:'utf8',maxBuffer:2*1024*1024});
 assert.equal(r.status,0,r.error?.message||r.stderr);assert(!r.stdout.includes('UNRELATED_BYTES_CANARY'));return JSON.parse(r.stdout.trim());
}


const second='folder/note.txt', grant=[label,second];
const ask=props=>({workspace,guidanceMode:'none',...props});
const rg=(p,startLine,endLine)=>({path:p,startLine,endLine});

const cases=[
 [ask({paths:grant,startLine:'2'}),['data/startLine']],
 [ask({paths:grant,endLine:null,startLine:false}),['data/startLine','data/endLine']],
 [ask({ranges:[rg(label,1,2),rg(second,'3',4)]}),['data/ranges/1/startLine']],
 [ask({ranges:[rg(label,[],{}),rg(second,null,false)],startLine:null,endLine:false}),
  ['data/startLine','data/endLine','data/ranges/0/startLine','data/ranges/0/endLine','data/ranges/1/startLine','data/ranges/1/endLine']],
 [ask({ranges:[rg(label,'2',10000001),rg(second,-1,4)],startLine:0}),['data/ranges/0/startLine']],
 [ask({ranges:[rg(label,3.5,'4')]}),['data/ranges/0/endLine']],
 [ask({ranges:[{path:label},{path:second,startLine:[] }]}),['data/ranges/1/startLine']],
 [ask({paths:grant,ranges:[{path:label,endLine:'8'}]}),['data/ranges/0/endLine']],
 [ask({paths:grant,endLine:true}),['data/endLine']],
 // P62 adds repair receipts, not admission, for these two old refusals.
 [ask({paths:grant,startLine:'2',maxBytes:'1000'}),['data/maxBytes','data/startLine']],
 [ask({paths:grant,startLine:'2',maxBytes:999}),['data/startLine']],
];
const controls=[
 ask({paths:grant,startLine:1,endLine:2}),
 ask({ranges:[rg(second,2,3.5)]}),
 ask({ranges:[rg(second,3,1)]}),
 ask({ranges:[{path:label}]}),
];
const view=r=>{
 if(r?.structuredContent){
  const {timeline,executed,deadlineKind,terminationCertainty,...structuredContent}=r.structuredContent;
  return {content:r.content,structuredContent,isError:r.isError};
 }
 return {content:r?.content,isError:r?.isError};
};
let stock,i=0;
try{
 for(const d of [home,project,stockState,state])fs.mkdirSync(d,{mode:0o700});
 fs.mkdirSync(path.join(project,'folder'),{mode:0o700});
 fs.writeFileSync(leaf,'first row\nsecond row\n');
 fs.writeFileSync(path.join(project,second),'notes\r\nsecond row');
 fs.writeFileSync(stockConfig,jsonConfig(stockState),{mode:0o600});fs.writeFileSync(config,jsonConfig(state),{mode:0o600});
 const other='not-granted.txt';fs.writeFileSync(path.join(project,other),'UNRELATED_BYTES_CANARY\n');
 const pinned=[leaf,path.join(project,second),path.join(project,other),stockConfig,config], before=pinned.map(sha);
 stock=startMcpClient({root:prepared,configPath:stockConfig,env:{...clear,...clean,REL_AI_MCP_STATE_DIR:stockState},timeoutMs:20000});
 stock.initialize(++i);await stock.waitFor(i);
 for(const [args,fields] of cases){
  stock.call(++i,'relai_read',args);
  const expected=view((await stock.waitFor(i)).result);
  const text='Input validation error: Invalid arguments for tool relai_read: '+fields.map(f=>f+' must be number').join(', ');
  assert.deepEqual(expected,{isError:true,content:[{type:'text',text}]});
  const r=run(args,grant);
  if(mode==='control')assert.notDeepEqual(view(r.result),expected);
  else assert.deepEqual(view(r.result),expected);
 }
 // P84 keeps the already-admitted exact-file request invalid, but reports
 // both input issues before reads. The local transport remains private.
 const combined=ask({paths:grant,startLine:'2',guidanceMode:'other'});
 stock.call(++i,'relai_read',combined);
 const taggedCombined=(await stock.waitFor(i)).result;
 const combinedText='Input validation error: Invalid arguments for tool relai_read: data/startLine must be number, data/guidanceMode must be equal to one of the allowed values';
 const combinedExpected={isError:true,content:[{type:'text',text:combinedText}]};
 assert(!Object.hasOwn(taggedCombined,'cacheScope'));assert(!Object.hasOwn(taggedCombined,'ttlMs'));
 assert.deepEqual(view(taggedCombined),combinedExpected);
 const actualCombined=run(combined,grant);
 if(mode==='control'){
  assert(actualCombined.error&&!actualCombined.result,JSON.stringify(actualCombined));
 }else{
  assert.equal(actualCombined.error,undefined);
  assert(!Object.hasOwn(actualCombined.result,'structuredContent'));
  if(mode==='candidate'){
   assert.equal(actualCombined.result.cacheScope,'private');
   assert.equal(actualCombined.result.ttlMs,0);
  }
  assert.deepEqual(view(actualCombined.result),combinedExpected);
 }
 for(const args of controls){
  stock.call(++i,'relai_read',args);
  const expected=view((await stock.waitFor(i)).result);
  assert.deepEqual(view(run(args,grant).result),expected);
 }
 await stock.close();stock=null;
 const refused=[
  [ask({paths:[label,other],startLine:[]} ),grant],
  [ask({ranges:[rg(label,[],1),rg(other,2,3)]}),grant],
  [ask({paths:[label,second],startLine:false}),[label]],
  [ask({paths:grant,startLine:false,anotherKey:true}),grant],
  [ask({paths:grant,startLine:'2',asResource:true}),grant],
  [ask({paths:[label],startLine:[]}),null],
 ];
 for(const [args,g] of refused){
  const out=run(args,g);
  assert(out.error&&!out.result,JSON.stringify(out));
 }
 if(mode==='focused'){
  const out=run(cases[0][0],grant,true);
  assert(out.error&&!out.result);
 }
 assert.deepEqual(pinned.map(sha),before);assert.equal(sha(bin),binHash);
 console.log(JSON.stringify({tagSha,mode,sha256:binHash,taggedCases:cases.length+controls.length+1,
  matchedChanged:mode==='control'?0:cases.length,priorMismatches:mode==='control'?cases.length:0,
  retainedControls:controls.length,refusalControls:refused.length,combinedGuidanceTypeRefusal:mode==='control'?'rpc':'matching field errors',fixtureUnchanged:true,
  scope:'ordinary local exact file admission unchanged; type error receipt after preflight; numeric semantic diagnostics retained'}));
}finally{await stock?.close();fs.rmSync(temp,{recursive:true,force:true});}
