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
const temp=fs.mkdtempSync(path.join(os.tmpdir(),'relai-p62-byte-budget-'));
const [home,project,stockState,state]=['home','project','stock','rust'].map(d=>path.join(temp,d));
const workspace='large-continuation-fixture';
const label='notes/one.md', other='notes/two.md', grant=[label,other], file=path.join(project,label), file2=path.join(project,other);
const stockConfig=path.join(temp,'stock.json'),config=path.join(temp,'rust.json');
const clean={...gitEnv,HOME:home,TMPDIR:temp,PATH:'/usr/bin:/bin',REL_AI_MCP_DISABLE_UPDATE_CHECK:'1',
 REL_AI_MCP_ISOLATED:'1',REL_AI_REDUCED_BACKGROUND_WORK:'1'};
const clear=Object.fromEntries(Object.keys(process.env).map(k=>[k,undefined]));
const jsonConfig=stateDir=>JSON.stringify({version:7,stateDir,telemetry:{diagnosticsEnabled:false,usageReportingEnabled:false,endpoint:''},
 workspaces:{[workspace]:{path:project,commands:{},testCommands:{}}}});
function runMany(batch,grant){
 const focused=mode==='focused';
 const message=batch.map((args,i)=>focused?JSON.stringify({args,grant:grant??null,workspace,project,connector:false}):mcpBody(i+1,'tools/call',{name:'relai_read',arguments:args})).join('\n');
 const env={...clean,REL_AI_MCP_STATE_DIR:state};if(grant)Object.assign(env,{REL_AI_MCP_READ_WORKSPACE:workspace,REL_AI_MCP_READ_PATHS:JSON.stringify(grant)});
 const r=spawnSync(bin,focused?[]:['--stdio','--config',config],{cwd:project,env,input:message+'\n',timeout:12500,encoding:'utf8',maxBuffer:2*1024*1024});
 assert.equal(r.status,0,r.error?.message||r.stderr);assert(!r.stdout.includes('UNRELATED_BYTES_CANARY'));return r.stdout.trim().split('\n').map(JSON.parse);
}
const run=(args,grant)=>runMany([args],grant)[0];
const envelope=reply=>{
 const result=reply.result;
 if(!result?.structuredContent)return result ? {content:result.content,isError:result.isError} : reply.error;
 const {timeline,executed,deadlineKind,terminationCertainty,...structuredContent}=result.structuredContent;
 return {content:result.content,isError:result.isError,structuredContent};
};
const rootArgs={workspace,paths:grant,guidanceMode:'none',maxBytes:1000};
const range=(path,startLine,endLine)=>({path,startLine,endLine});
const focus=[
 {...rootArgs,maxBytes:999},
 {...rootArgs,maxBytes:10485761},
 {...rootArgs,maxBytes:0,startLine:0,ranges:[range(other,0,1)]},
 {...rootArgs,maxBytes:'1000'},
 {...rootArgs,maxBytes:null,startLine:'1',ranges:[range(label,1,null)]},
 {...rootArgs,maxBytes:999,startLine:'1'},
 {...rootArgs,maxBytes:{type:'fixture'},ranges:[range(label,1,null)]},
];
const stable=[
 {...rootArgs,maxBytes:1000},
 {...rootArgs,maxBytes:1000.5},
 {...rootArgs,maxBytes:10485760},
 {...rootArgs,maxBytes:undefined,startLine:1,endLine:1},
 {...rootArgs,maxBytes:1000,startLine:0},
];
let stock,i=0;
try {
 for(const d of [home,project,stockState,state])fs.mkdirSync(d,{mode:0o700});
 fs.mkdirSync(path.dirname(file),{mode:0o700});
 fs.writeFileSync(file,'alpha '+ 'a'.repeat(993)+'🧭 CANARY\r\nreserved A\r\n',{mode:0o600});
 fs.writeFileSync(file2,'beta CANARY\r\nreserved B\r\n',{mode:0o600});
 fs.writeFileSync(stockConfig,jsonConfig(stockState),{mode:0o600});fs.writeFileSync(config,jsonConfig(state),{mode:0o600});
 const pinned=[file,file2,stockConfig,config],before=pinned.map(sha);
 stock=startMcpClient({root:prepared,configPath:stockConfig,env:{...clear,...clean,REL_AI_MCP_STATE_DIR:stockState},timeoutMs:20000});
 stock.initialize(++i);await stock.waitFor(i);
 const fields=['asResource','endLine','guidanceMode','maxBytes','paths','ranges','startLine','workspace'];
 const stockFields=['asResource','byteOffset','endLine','guidanceMode','independent','maxBytes','maxEntries','outputRef','paths','ranges','root','skill','startLine','taskProgress','work_id','workspace'];
 const normalize=old=>{
   if(old.structuredContent?.validation){
     assert.deepEqual(old.structuredContent.validation.allowedFields,stockFields);
     old.structuredContent.validation.allowedFields=fields;
   }
   return old;
 };
 const tagged=async args=>{stock.call(++i,'relai_read',args);return envelope(await stock.waitFor(i));};
 let matched=0,prior=0;
 for(const [j,q] of [...focus,...stable].entries()){
   const old=normalize(await tagged(q)),actual=envelope(run(q,grant));
   if(j<focus.length){
     assert(old.isError);assert(!JSON.stringify(actual).includes('CANARY'));
     if(mode==='control'){
       assert.notDeepEqual(actual,old);
       if(j===2)assert.match(actual.structuredContent.error,/must be a positive integer/);
       else assert.equal(actual.code,-32602);
       prior++;continue;
     }
     assert(actual.isError);matched++;
   }
   assert.deepEqual(actual,old,JSON.stringify(q));
 }
 const refused=await tagged(focus[0]);
 const minimum=Number(refused.structuredContent.validation.issues[0].message.match(/maxBytes must be >= ([0-9]+)/)?.[1]);
 assert.equal(minimum,1000);
 const retry={...rootArgs,maxBytes:minimum,ranges:[range(label,1,1),range(other,2,2)]};
 const recovered=await tagged(retry);
 const [failed,written]=runMany([focus[0],retry],grant).map(envelope);
 if(mode==='control')assert.equal(failed.code,-32602);
 else assert.deepEqual(failed,normalize(refused));
 assert.deepEqual(written,recovered);
 const [first,second]=written.structuredContent.items;
 assert.equal(first.path,label);assert.equal(first.sha256,sha(file));
 assert.equal(first.returnedBytes,999);assert(first.truncated);assert(!first.content.endsWith('�'));
 assert.equal(second.path,other);assert.equal(second.sha256,sha(file2));
 assert.equal(second.content,'reserved B\r\n');assert.equal(second.truncated,false);
 const outside='notes/not-granted.txt';
 const denied=[
   [{...focus[0],paths:[label,outside]},grant],[{...focus[0],ranges:[range(outside,0,2)]},grant],
   [{...focus[0],workspace:'other'},grant],[focus[0],null],
   [{...focus[0],root:project},grant],[{...focus[0],asResource:true},grant],
 ];
 for(const [q,g] of denied){
   const result=run(q,g);
   assert(result.error||result.result?.isError);assert(!result.result?.structuredContent?.validation);
   assert(!JSON.stringify(result).includes('CANARY'));
 }
 assert.deepEqual(pinned.map(sha),before);assert.equal(sha(bin),binHash);
 console.log(JSON.stringify({mode,tag:tagSha,serviceSha256:binHash,stockCalls:focus.length+stable.length+2,
  matchedBudgetErrors:matched,priorMismatches:prior,retainedCases:stable.length,
  unchangedRefusals:denied.length,twoFileSameSessionRecovery:true,correctedMin:minimum,
  max:10485760,retryReturnedBytes:[first.returnedBytes,second.returnedBytes],scope:'ordinary exact-grant stdio only'}));
}finally{await stock?.close();fs.rmSync(temp,{recursive:true,force:true});}
