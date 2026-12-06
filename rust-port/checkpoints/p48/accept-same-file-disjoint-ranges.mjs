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
const temp=fs.mkdtempSync(path.join(os.tmpdir(),'relai-p48-disjoint-ranges-'));
const [home,project,stockState,state]=['home','project','stock','rust'].map(d=>path.join(temp,d));
const workspace='disjoint-range-fixture';
const label='notes/ledger.md', grant=[label], file=path.join(project,label);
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






const cap=4096;
const data=[
 'Peach café\r\n','NEVER_INCLUDED row two\r\n','Read row three 雪\r\n','\r\n',
 'NEVER_INCLUDED row five\r\n','Read row six Î\r\n','NEVER_INCLUDED row seven\r\n',
 'Read row eight Ω 🧭\r\n','Last résumé',
];
const trailing=[...data.slice(0,-1),data.at(-1)+'\r\n',''];
const work=[
 {id:'reordered-end-clamps-and-beyond',rows:data,windows:[[8,20],[1,1],[3,4],[20,22]],expected:[[8,9],[1,1],[3,4],[20,19]]},
 {id:'includes-terminal-empty-line',rows:trailing,windows:[[10,60],[6,6],[3,4],[14,18]],expected:[[10,10],[6,6],[3,4],[14,13]]},
 {id:'omitted-start-and-omitted-end',rows:data,windows:[[8,null],[null,1],[3,4],[30,45]],expected:[[8,9],[1,1],[3,4],[30,29]]},
 {id:'max-supported-line-number',rows:data,windows:[[10000000,10000000],[8,10000000],[3,3]],expected:[[10000000,9999999],[8,9],[3,3]]},
 {id:'empty-file-keeps-each-row',rows:[],windows:[[6,12],[1,1],[2,5]],expected:[[6,5],[1,0],[2,1]]},
 {id:'lone-crlf-terminal-blank-and-beyond',rows:['\r\n',''],windows:[[2,8],[1,1],[10,12]],expected:[[2,2],[1,1],[10,9]]},
];
let stock,i=0;
try{
 for(const d of [home,project,stockState,state])fs.mkdirSync(d,{mode:0o700});
 fs.mkdirSync(path.dirname(file),{mode:0o700});
 fs.writeFileSync(stockConfig,jsonConfig(stockState),{mode:0o600});fs.writeFileSync(config,jsonConfig(state),{mode:0o600});
 stock=startMcpClient({root:prepared,configPath:stockConfig,env:{...clear,...clean,REL_AI_MCP_STATE_DIR:stockState},timeoutMs:20000});
 stock.initialize(++i);await stock.waitFor(i);
 const outcomes=[];
 for(const test of work){
  const {id,rows,windows,expected}=test, source=Buffer.from(rows.join(''));
  fs.writeFileSync(file,source,{mode:0o600});
  const pinned=[file,stockConfig,config], before=pinned.map(sha);
  const ranges=windows.map(([s,e])=>({path:label,...(s===null?{}:{startLine:s}),...(e===null?{}:{endLine:e})}));
  const args={workspace,ranges,maxBytes:cap,guidanceMode:'none'};
  stock.call(++i,'relai_read',args);
  const tagged=view((await stock.waitFor(i)).result);
  const actual=view(run(args,grant).result);
  assert.deepEqual(actual,tagged,id);
  const body=actual.structuredContent;
  assert.equal(body.requestedCount,ranges.length);assert.equal(body.returnedCount,ranges.length);
  assert.deepEqual(body.skipped,[]);assert.equal(body.truncated,undefined);assert.equal(body.partial,undefined);
  assert.equal(body.items.length,ranges.length);
  for(const [n,item] of body.items.entries()){
   const [start,end]=expected[n];
   const want=rows.slice(start-1,end).join('');
   assert.equal(item.path,label);assert.equal(item.type,'file');assert.equal(item.content,want);
   assert.equal(item.bytes,source.length);assert.equal(item.sha256,hash(source));assert.equal(item.returnedBytes,Buffer.byteLength(want));
   assert.equal(item.truncated,false);assert.equal(item.hint,undefined);
   assert.deepEqual(item.lineRange,{startLine:start,endLine:end,totalLines:rows.length});
  }
  assert(!JSON.stringify(actual).includes('NEVER_INCLUDED'));
  assert.deepEqual(pinned.map(sha),before);
  outcomes.push({id,returned:body.items.length,total:rows.length,
   lineRanges:body.items.map(r=>[r.lineRange.startLine,r.lineRange.endLine]),bytes:body.items.map(r=>r.returnedBytes)});
 }
 await stock.close();stock=null;
 assert.equal(sha(bin),binHash);
 console.log(JSON.stringify({tagSha,sha256:binHash,matched:outcomes.length,
  matchingItems:outcomes.reduce((n,x)=>n+x.returned,0),outcomes,maxBytes:cap,
  fixtureUnchanged:true,oneExactGrant:true,interveningLinesNotReturned:true,
  timingFieldsExcluded:['timeline','executed','deadlineKind','terminationCertainty']}));
}finally{await stock?.close();fs.rmSync(temp,{recursive:true,force:true});}
