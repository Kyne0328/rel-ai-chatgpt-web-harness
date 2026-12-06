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
const temp=fs.mkdtempSync(path.join(os.tmpdir(),'relai-p43-range-advice-'));
const [home,project,stockState,state]=['home','project','stock','rust'].map(d=>path.join(temp,d));
const workspace='mixed-range-fixture';
const one='src/template.ts', two='docs/note.md', grant=[one,two];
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




const note='Queue notes\nSeen: café\r\nLast: 雪';
const hints=['render {{piece}}','render {{card}}','render {{list}}','render {{note}}'];
const lines=['header','small source row','short alpha λ',...hints,...Array.from({length:175},(_,i)=>'padding '+i),'final Ω'];
const source=lines.join('\r\n');
const end=lines.length;
const ordered={workspace,ranges:[
 {path:two,startLine:2,endLine:2},
 {path:one,startLine:3,endLine:3},
 {path:one,startLine:end+7,endLine:end+10}
 ],maxBytes:1000};
const repeated={workspace,paths:[one,two,one],startLine:2,endLine:2,
 ranges:[{path:one,startLine:4,endLine:4},{path:one,startLine:end,endLine:end}],maxBytes:1000};
const q=(shape,guidanceMode)=>({...shape,guidanceMode});
const cases=[q(ordered,'full'),q(ordered,'compact'),q(ordered,'none'),q(repeated,'full'),q(repeated,'none')];
let stock,i=0;
try{
 for(const d of [home,project,stockState,state])fs.mkdirSync(d,{mode:0o700});
 for(const [p,content] of [[one,source],[two,note]]){
  const f=path.join(project,p);fs.mkdirSync(path.dirname(f),{recursive:true,mode:0o700});
  fs.writeFileSync(f,content,{mode:0o600});
 }
 fs.writeFileSync(stockConfig,jsonConfig(stockState),{mode:0o600});fs.writeFileSync(config,jsonConfig(state),{mode:0o600});
 const untouched=path.join(project,'outside.txt');fs.writeFileSync(untouched,'UNRELATED_BYTES_CANARY\n');
 const pinned=[stockConfig,config,untouched,...grant.map(p=>path.join(project,p))], before=pinned.map(sha);
 stock=startMcpClient({root:prepared,configPath:stockConfig,env:{...clear,...clean,REL_AI_MCP_STATE_DIR:stockState},timeoutMs:20000});
 stock.initialize(++i);await stock.waitFor(i);
 let matched=0;
 const seen=[];
 for(const args of cases){
  stock.call(++i,'relai_read',args);
  const expected=view((await stock.waitFor(i)).result);
  const actual=view(run(args,grant).result);
  assert.deepEqual(actual,expected,JSON.stringify(args));
  seen.push(actual.structuredContent.items);matched++;
 }
 const [full,compact,none,rfull,rnone]=seen;
 assert.deepEqual(full.map(x=>x.content),['Seen: café\r\n','short alpha λ\r\n','']);
 assert.deepEqual(full.map(r=>r.writeGuidance.recommendedMode),['direct-write','exact-replace','exact-replace']);
 assert.deepEqual(full[1].writeGuidance.fileShape,{bytes:Buffer.byteLength(source),lineCount:end,extension:'.ts',interpolationMarkers:4});
 assert.deepEqual(full[1].writeGuidance,full[2].writeGuidance);
 assert.equal(full[2].lineRange.endLine,end+6);
 const drop=x=>x.map(({writeGuidance,writeHint,...row})=>row);
 assert.deepEqual(drop(full),drop(compact));assert.deepEqual(drop(full),drop(none));
 assert.equal(compact[0].writeHint,undefined);assert.equal(compact[1].writeHint,compact[2].writeHint);
 assert.equal(typeof compact[1].writeHint,'string');
 assert.deepEqual(rfull.map(x=>x.content),['final Ω','Seen: café\r\n','final Ω']);
 assert.deepEqual(rfull[0],rfull[2]);assert.deepEqual(drop(rfull),rnone);
 await stock.close();stock=null;
 const denied=[
  [{...ordered,ranges:[...ordered.ranges,{path:'outside.txt',startLine:1,endLine:1}]},grant],
  [repeated,[one]],[ordered,null],
 ];
 for(const [args,g] of denied)assert(run(args,g).error);
 assert.deepEqual(pinned.map(sha),before);assert.equal(sha(bin),binHash);
 console.log(JSON.stringify({tagSha,sha256:binHash,matched,scope:'existing exact-granted range advice uses whole-file metadata for short/empty selections; request order and last override retained',
  refusalControls:denied.length,fixtureUnchanged:true,timingFieldsExcluded:['timeline','executed','deadlineKind','terminationCertainty']}));
}finally{await stock?.close();fs.rmSync(temp,{recursive:true,force:true});}
