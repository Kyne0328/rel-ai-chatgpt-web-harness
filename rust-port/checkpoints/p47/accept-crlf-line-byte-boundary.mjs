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
const temp=fs.mkdtempSync(path.join(os.tmpdir(),'relai-p47-crlf-byte-'));
const [home,project,stockState,state]=['home','project','stock','rust'].map(d=>path.join(temp,d));
const workspace='crlf-byte-fixture';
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





const fixedBytes=1000, selectedLine=2;
const prefix='Outside preceding fixture row', suffix='Outside succeeding fixture row';
const same=(fill,n)=>fill.repeat(n);
const marks=[
 {id:'crlf-complete',middle:same('a',998),expected:same('a',998)+'\r\n',clipped:false},
 {id:'inside-crlf',middle:same('b',999),expected:same('b',999)+'\r',clipped:true},
 {id:'before-crlf',middle:same('c',1000),expected:same('c',1000),clipped:true},
 {id:'two-byte-cut',middle:same('d',999)+'érem',expected:same('d',999),clipped:true},
 {id:'two-byte-fit',middle:same('e',998)+'érem',expected:same('e',998)+'é',clipped:true},
 {id:'three-byte-cut',middle:same('f',998)+'雪rem',expected:same('f',998),clipped:true},
 {id:'three-byte-fit',middle:same('g',997)+'雪rem',expected:same('g',997)+'雪',clipped:true},
 {id:'four-byte-cut',middle:same('h',997)+'🧭rem',expected:same('h',997),clipped:true},
 {id:'four-byte-fit',middle:same('i',996)+'🧭rem',expected:same('i',996)+'🧭',clipped:true},
 {id:'genuine-replacement-at-clip',middle:same('j',997)+'�雪tail',expected:same('j',997),clipped:true},
 {id:'genuine-interior-replacement',middle:same('k',996)+'�z雪tail',expected:same('k',996)+'�z',clipped:true},
 {id:'exact-empty-run-ending-replacement',middle:same('l',995)+'�',expected:same('l',995)+'�\r\n',clipped:false},
];
const args={workspace,ranges:[{path:label,startLine:selectedLine,endLine:selectedLine}],maxBytes:fixedBytes,
 guidanceMode:'none'};
let stock,i=0;
try{
 for(const d of [home,project,stockState,state])fs.mkdirSync(d,{mode:0o700});
 fs.mkdirSync(path.dirname(file),{mode:0o700});
 fs.writeFileSync(stockConfig,jsonConfig(stockState),{mode:0o600});fs.writeFileSync(config,jsonConfig(state),{mode:0o600});
 stock=startMcpClient({root:prepared,configPath:stockConfig,env:{...clear,...clean,REL_AI_MCP_STATE_DIR:stockState},timeoutMs:20000});
 stock.initialize(++i);await stock.waitFor(i);
 const outcomes=[];
 for(const {id,middle,expected,clipped} of marks){
  const source=Buffer.from(prefix+'\r\n'+middle+'\r\n'+suffix);
  fs.writeFileSync(file,source,{mode:0o600});
  const pinned=[file,stockConfig,config], before=pinned.map(sha);
  stock.call(++i,'relai_read',args);
  const stockView=view((await stock.waitFor(i)).result);
  const actual=view(run(args,grant).result);
  assert.deepEqual(actual,stockView,id);
  const body=actual.structuredContent;
  assert.equal(body.requestedCount,1);assert.equal(body.returnedCount,1);
  assert.equal(body.skipped.length,0);
  assert.equal(body.truncated,clipped||undefined);assert.equal(body.partial,undefined);
  assert.equal(body.items.length,1);
  const row=body.items[0];
  assert.equal(row.path,label);assert.equal(row.type,'file');assert.equal(row.content,expected);
  assert.equal(row.bytes,source.length);assert.equal(row.sha256,hash(source));
  assert.equal(row.returnedBytes,Buffer.byteLength(expected));assert(row.returnedBytes<=fixedBytes);
  assert.equal(row.truncated,clipped);assert.deepEqual(row.lineRange,{startLine:2,endLine:2,totalLines:3});
  assert.equal(row.hint,clipped?'Content truncated. Re-call relai_read with startLine/endLine (file has 3 lines).':undefined);
  const encoded=JSON.stringify(actual);
  assert(!encoded.includes(prefix)&&!encoded.includes(suffix));
  assert.deepEqual(pinned.map(sha),before);
  outcomes.push({id,returnedBytes:row.returnedBytes,truncated:clipped});
 }
 await stock.close();stock=null;
 assert.equal(sha(bin),binHash);
 console.log(JSON.stringify({tagSha,sha256:binHash,matched:outcomes.length,maxBytes:fixedBytes,selectedLine,
  outcomes,fixtureUnchanged:true,oneExactGrant:true,adjacentLinesNotReturned:true,
  timingFieldsExcluded:['timeline','executed','deadlineKind','terminationCertainty']}));
}finally{await stock?.close();fs.rmSync(temp,{recursive:true,force:true});}
