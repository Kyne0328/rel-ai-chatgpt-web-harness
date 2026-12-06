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
const temp=fs.mkdtempSync(path.join(os.tmpdir(),'relai-p61-validation-'));
const [home,project,stockState,state]=['home','project','stock','rust'].map(d=>path.join(temp,d));
const workspace='large-continuation-fixture';
const label='notes/one.md', other='notes/two.md', grant=[label,other], file=path.join(project,label), file2=path.join(project,other);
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
const envelope=reply=>{
 const result=reply.result;
 if(!result?.structuredContent)return result ? {content:result.content,isError:result.isError} : reply.error;
 const {timeline,executed,deadlineKind,terminationCertainty,...structuredContent}=result.structuredContent;
 return {content:result.content,isError:result.isError,structuredContent};
};
const rootArgs={workspace,paths:grant,guidanceMode:'none',maxBytes:1000};
const range=(path,startLine,endLine)=>({path,startLine,endLine});
const focus=[
 {...rootArgs,startLine:0},
 {...rootArgs,endLine:10000001},
 {...rootArgs,ranges:[range(label,1,0),range(other,10000001,10000000)]},
 {...rootArgs,ranges:[range(label,1.25,0)]},
 {...rootArgs,ranges:Array.from({length:100},()=>range(label,0,10000001))},
];
const stable=[
 {...rootArgs,startLine:1.25},
 {...rootArgs,startLine:2,endLine:1},
 {...rootArgs,startLine:'1',ranges:[range(label,1,'2')]},
 {...rootArgs,startLine:1,endLine:1},
 {...rootArgs,startLine:10000001,endLine:-1,ranges:[range(label,null,10000001),range(other,0,'1')]},
];
let stock,i=0;
try {
 for(const d of [home,project,stockState,state])fs.mkdirSync(d,{mode:0o700});
 fs.mkdirSync(path.dirname(file),{mode:0o700});
 fs.writeFileSync(file,'alpha CANARY\r\nreserved A\r\n',{mode:0o600});
 fs.writeFileSync(file2,'beta CANARY\r\nreserved B\r\n',{mode:0o600});
 fs.writeFileSync(stockConfig,jsonConfig(stockState),{mode:0o600});fs.writeFileSync(config,jsonConfig(state),{mode:0o600});
 const pinned=[file,file2,stockConfig,config],before=pinned.map(sha);
 stock=startMcpClient({root:prepared,configPath:stockConfig,env:{...clear,...clean,REL_AI_MCP_STATE_DIR:stockState},timeoutMs:20000});
 stock.initialize(++i);await stock.waitFor(i);
 const fields=['asResource','endLine','guidanceMode','maxBytes','paths','ranges','startLine','workspace'];
 const referenceStockFields=['asResource','byteOffset','endLine','guidanceMode','independent','maxBytes','maxEntries','outputRef','paths','ranges','root','skill','startLine','taskProgress','work_id','workspace'];
 for(const [j,q] of [...focus,...stable].entries()){
   stock.call(++i,'relai_read',q);const old=envelope(await stock.waitFor(i));
   const actual=envelope(run(q,grant));
   if(j<focus.length){
     assert.equal(old.structuredContent.errorCode,'INVALID_TOOL_ARGUMENTS');
     assert.deepEqual(old.structuredContent.validation.allowedFields,referenceStockFields);
     old.structuredContent.validation.allowedFields=fields;
     assert(actual.isError);assert(!JSON.stringify(actual).includes('CANARY'));
     if(mode==='control'){
       assert.notDeepEqual(actual,old);
       assert.match(actual.structuredContent.error,/must be a positive integer/);
       assert.equal(actual.structuredContent.validation,undefined);
       continue;
     }
     if(j===4){
       assert(old.structuredContent.error.length>2400);
       assert(old.content[0].text.endsWith('\n[truncated]'));
     }
   }
   assert.deepEqual(actual,old,JSON.stringify(q).slice(0,700));
 }
 const outside='notes/not-granted.txt';
 const denied=[
   [{...focus[0],paths:[label,outside]},grant],[{...focus[0],ranges:[range(outside,0,2)]},grant],
   [{...focus[0],workspace:'other'},grant],[focus[0],null],
   [{...focus[0],root:project},grant],[{...focus[0],asResource:true},grant],
 ];
 for(const [q,g] of denied){
   const result=run(q,g);
   assert(result.error||result.result?.isError);
   assert(!result.result?.structuredContent?.validation);
   assert(!JSON.stringify(result).includes('CANARY'));
 }
 assert.deepEqual(pinned.map(sha),before);assert.equal(sha(bin),binHash);
 console.log(JSON.stringify({mode,tag:tagSha,serviceSha256:binHash,stockCalls:focus.length+stable.length,
  newMatches:mode==='control'?0:focus.length,priorGeneric:mode==='control'?focus.length:0,
  retainedOperations:stable.length,unchangedRefusals:denied.length,boundedAsciiSummary:true,
  scopedOnlyFields:fields,unchangedWantedLineBounds:[1,10000000]}));
}finally{await stock?.close();fs.rmSync(temp,{recursive:true,force:true});}
