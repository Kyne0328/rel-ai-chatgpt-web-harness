// Differential ordinary stdio replay vs exact tagged 1.3.0; local synthetic inputs only.
import assert from 'node:assert/strict';
import fs from 'node:fs';import os from 'node:os';import path from 'node:path';
import {pathToFileURL} from 'node:url';import {createHash} from 'node:crypto';import {spawnSync} from 'node:child_process';
const [tag,prepared,bin,binHash,mode,...extra]=process.argv.slice(2);
assert.equal(extra.length,0);assert(['candidate'].includes(mode));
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
const temp=fs.mkdtempSync(path.join(os.tmpdir(),'relai-p52-large-continuation-'));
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
 const message=mcpBody(1,'tools/call',{name:'relai_read',arguments:args});
 const env={...clean,REL_AI_MCP_STATE_DIR:state};if(grant)Object.assign(env,{REL_AI_MCP_READ_WORKSPACE:workspace,REL_AI_MCP_READ_PATHS:JSON.stringify(grant)});
 const r=spawnSync(bin,['--stdio','--config',config],{cwd:project,env,input:message+'\n',timeout:12500,encoding:'utf8',maxBuffer:2*1024*1024});
 assert.equal(r.status,0,r.error?.message||r.stderr);assert(!r.stdout.includes('UNRELATED_BYTES_CANARY'));return JSON.parse(r.stdout.trim());
}
const view=r=>{assert.equal(r?.isError,false,JSON.stringify(r));const {timeline,executed,deadlineKind,terminationCertainty,...v}=r.structuredContent;return {content:r.content,structuredContent:v,isError:r.isError};};







const cap=16*1024, ordinaryCap=96*1024, endLine=180, target=endLine-1;
const prefix='Synthetic broad prefix: '.padEnd(cap-2,'x');
const narrowText='Late synthetic résumé 雪 🧭';
const hidden='UNRELATED_BYTES_CANARY';
const sourceRows=[prefix+'🧭 synthetic first-row remainder',
 ...Array.from({length:204},(_,i)=>{
  const n=i+2;
  if(n===target)return narrowText;
  return (n===endLine?hidden:'Neutral fixture row '+n).padEnd(650,'y');
 })];
const source=Buffer.from(sourceRows.join('\r\n'));
const unclipped=sourceRows.slice(0,endLine).join('\r\n')+'\r\n';
assert(source.length>ordinaryCap && source.length<256*1024 && Buffer.byteLength(unclipped)>ordinaryCap);
const broad={workspace,paths:[label],endLine,guidanceMode:'none',maxBytes:cap};
const scoped=(start,end)=>({workspace,ranges:[{path:label,startLine:start,endLine:end}],maxBytes:1000,guidanceMode:'none'});
let stock,i=0;
try{
 for(const d of [home,project,stockState,state])fs.mkdirSync(d,{mode:0o700});
 fs.mkdirSync(path.dirname(file),{mode:0o700});fs.writeFileSync(file,source,{mode:0o600});
 fs.writeFileSync(stockConfig,jsonConfig(stockState),{mode:0o600});fs.writeFileSync(config,jsonConfig(state),{mode:0o600});
 const pinned=[file,stockConfig,config], before=pinned.map(sha);
 stock=startMcpClient({root:prepared,configPath:stockConfig,env:{...clear,...clean,REL_AI_MCP_STATE_DIR:stockState},timeoutMs:20000});
 stock.initialize(++i);await stock.waitFor(i);
 const compare=async args=>{
  stock.call(++i,'relai_read',args);
  const tagged=view((await stock.waitFor(i)).result);
  const seen=view(run(args,grant).result);
  assert.deepEqual(seen,tagged);
  const body=seen.structuredContent;
  assert.equal(body.requestedCount,1);assert.equal(body.returnedCount,1);assert.deepEqual(body.skipped,[]);
  const row=body.items[0];
  assert.equal(row.path,label);assert.equal(row.bytes,source.length);assert.equal(row.sha256,hash(source));
  assert.equal(row.returnedBytes,Buffer.byteLength(row.content));
  return {body,row};
 };
 const initial=await compare(broad);
 assert.equal(initial.body.truncated,true);
 assert.equal(initial.row.truncated,true);
 assert.equal(initial.row.content,prefix);
 assert.equal(initial.row.returnedBytes,cap-2);
 assert.deepEqual(initial.row.lineRange,{startLine:1,endLine,totalLines:sourceRows.length});
 assert.equal(initial.row.hint,`Content truncated. Re-call relai_read with startLine/endLine (file has ${sourceRows.length} lines).`);
 const next=initial.row.lineRange.endLine-1;
 assert.equal(next,target);
 const narrow=await compare(scoped(next,next));
 assert.equal(narrow.body.truncated,undefined);assert.equal(narrow.row.truncated,false);
 assert.equal(narrow.row.hint,undefined);assert.equal(narrow.row.content,narrowText+'\r\n');
 assert.deepEqual(narrow.row.lineRange,{startLine:next,endLine:next,totalLines:sourceRows.length});
 const {maxBytes,...withoutBound}=broad;
 stock.call(++i,'relai_read',withoutBound);
 const taggedDefault=view((await stock.waitFor(i)).result);
 assert.equal(taggedDefault.structuredContent.items[0].content,unclipped);
 assert.equal(taggedDefault.structuredContent.items[0].truncated,false);
 const staysClosed=run(withoutBound,grant);
 assert.equal(staysClosed.result.isError,true);assert.equal(staysClosed.result.structuredContent.ok,false);
 assert.deepEqual(staysClosed.result.structuredContent.items,[]);
 assert.deepEqual(staysClosed.result.structuredContent.skipped,[{path:label,reason:'unavailable'}]);
 assert.deepEqual(pinned.map(sha),before);
 await stock.close();stock=null;
 assert.equal(sha(bin),binHash);
 console.log(JSON.stringify({tagSha,sha256:binHash,sourceBytes:source.length,matchedPositiveReads:2,
  explicitBroadCapBytes:cap,clipBytes:initial.row.returnedBytes,hintedTruncation:true,derivedNarrowLine:next,
  narrowBytes:narrow.row.returnedBytes,narrowTruncated:false,taggedDefaultBytes:Buffer.byteLength(unclipped),
  noExplicitBudgetRemainsUnavailable:true,fixtureUnchanged:true,oneExactGrant:true,
  timingFieldsExcluded:['timeline','executed','deadlineKind','terminationCertainty']}));
}finally{await stock?.close();fs.rmSync(temp,{recursive:true,force:true});}
