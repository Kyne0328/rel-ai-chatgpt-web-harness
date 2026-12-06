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
const temp=fs.mkdtempSync(path.join(os.tmpdir(),'relai-p38-read-summary-'));
const [home,project,stockState,state]=['home','project','stock','rust'].map(d=>path.join(temp,d));
const workspace='range-ledger',label='ledger.txt',smallLabel='small.txt',leaf=path.join(project,label),small=path.join(project,smallLabel);
const stockConfig=path.join(temp,'stock.json'),config=path.join(temp,'rust.json');
const clean={...gitEnv,HOME:home,TMPDIR:temp,PATH:'/usr/bin:/bin',REL_AI_MCP_DISABLE_UPDATE_CHECK:'1',
 REL_AI_MCP_ISOLATED:'1',REL_AI_REDUCED_BACKGROUND_WORK:'1'};
const clear=Object.fromEntries(Object.keys(process.env).map(k=>[k,undefined]));
const jsonConfig=stateDir=>JSON.stringify({version:7,stateDir,telemetry:{diagnosticsEnabled:false,usageReportingEnabled:false,endpoint:''},
 workspaces:{[workspace]:{path:project,commands:{},testCommands:{}}}});
function run(args,grant,connector=false){
 const focus=mode==='focused';
 const message=focus?JSON.stringify({args,grant,connector,workspace,project}):mcpBody(1,'tools/call',{name:'relai_read',arguments:args});
 const env={...clean,REL_AI_MCP_STATE_DIR:state};if(grant)Object.assign(env,{REL_AI_MCP_READ_WORKSPACE:workspace,REL_AI_MCP_READ_PATHS:JSON.stringify(grant)});
 const r=spawnSync(bin,focus?[]:['--stdio','--config',config],{cwd:project,env,input:message+'\n',timeout:12500,encoding:'utf8',maxBuffer:2*1024*1024});
 assert.equal(r.status,0,r.error?.message||r.stderr);assert(!r.stdout.includes('UNRELATED_BYTES_CANARY'));return JSON.parse(r.stdout.trim());
}
const isOk=r=>r.result?.structuredContent?.ok===true;
const view=r=>{assert.equal(r?.isError,false,JSON.stringify(r));const {timeline,executed,deadlineKind,terminationCertainty,...v}=r.structuredContent;return {content:r.content,structuredContent:v,isError:r.isError};};

const glyph='界', replacement='�';
const tail='\n[rel-ai-mcp text summary truncated]';
const previewCap=8192, innerTail='\n[truncated]';
const leftBody=glyph.repeat(1201);
const fill=n=>glyph.repeat(Math.floor(n/3))+'z'.repeat(n%3);
const longLabel=(id,side)=>[...Array(2).fill(side.repeat(240)),side.repeat(25)+id+'.txt'].join('/');
const changed=[
 {suffixCount:1,partial:0},{suffixCount:2,partial:0},{suffixCount:1,partial:1},
 {suffixCount:2,partial:2}
];
const controls=[{kind:'scalar'},{kind:'internal'},{kind:'exact-cap'},{kind:'unclipped'}];
const cases=[...changed,...controls].map((spec,j)=>{
 const left=longLabel(j,'a'),right=longLabel(j,'b');
 const head=`Rel.AI operation succeeded.\nWorkspace: ${workspace}\nRead ${left}: ${glyph.repeat(1200)}${innerTail}\nRead ${right}: `;
 const cap=previewCap-Buffer.byteLength(tail)-Buffer.byteLength(head);
 assert(cap>1000&&cap<3600);
 let text,want;
 if ('suffixCount' in spec) {
  const before=fill(cap-3*spec.suffixCount-spec.partial);
  text=before+replacement.repeat(spec.suffixCount)+glyph+'q'.repeat(500);
  want=head+before+tail;
 } else if (spec.kind==='scalar') {
  const before=fill(cap-1);
  text=before+glyph+'q'.repeat(500);
  want=head+before+tail;
 } else if (spec.kind==='internal') {
  const before=replacement+fill(cap-3);
  text=before+'q'.repeat(500);
  want=head+before+tail;
 } else if(spec.kind==='exact-cap') {
  text=fill(previewCap-Buffer.byteLength(head)-3)+replacement;
  assert(text.length<=1200);
  want=head+text;
  assert.equal(Buffer.byteLength(want),previewCap);
 } else {
  text='short '+replacement;
  want=head+text;
 }
 return {left,right,text,want,args:{workspace,paths:[left,right],guidanceMode:'none'}};
});
let stock,i=0;
try{
 for(const d of [home,project,stockState,state])fs.mkdirSync(d,{mode:0o700});
 for(const {left,right,text} of cases)for(const [p,body] of [[left,leftBody],[right,text]]){
  const dest=path.join(project,p);
  fs.mkdirSync(path.dirname(dest),{recursive:true,mode:0o700});
  fs.writeFileSync(dest,body,{mode:0o600});
 }
 fs.writeFileSync(stockConfig,jsonConfig(stockState),{mode:0o600});fs.writeFileSync(config,jsonConfig(state),{mode:0o600});
 stock=startMcpClient({root:prepared,configPath:stockConfig,env:{...clear,...clean,REL_AI_MCP_STATE_DIR:stockState},timeoutMs:20000});
 stock.initialize(++i);await stock.waitFor(i);
 const tagged=[];
 for(const {args} of cases){
  stock.call(++i,'relai_read',args);tagged.push(view((await stock.waitFor(i)).result));
 }
 await stock.close();stock=null;
 const canary='unlisted.txt',p=path.join(project,canary);fs.writeFileSync(p,'UNRELATED_BYTES_CANARY\n');
 const saved=[stockConfig,config,p,...cases.flatMap(c=>[path.join(project,c.left),path.join(project,c.right)])];
 const before=saved.map(sha);
 const limitRows=[];
 for(const [j,{args,left,right,text,want}] of cases.entries()){
  const expected=tagged[j],actual=view(run(args,[left,right]).result);
  assert.deepEqual(actual.structuredContent,expected.structuredContent,'body must stay exact');
  assert.deepEqual(expected.structuredContent.items.map(r=>r.content),[leftBody,text]);
  assert.equal(expected.content[0].text,want);
  assert(Buffer.byteLength(actual.content[0].text)<=previewCap);
  if(mode==='control'&&j<changed.length)assert.notDeepEqual(actual.content,expected.content);
  else assert.deepEqual(actual.content,expected.content);
  limitRows.push({tag:Buffer.byteLength(want),observed:Buffer.byteLength(actual.content[0].text)});
 }
 const chosen=cases[0];
 const denied=[
  [{...chosen.args,paths:[chosen.left,canary]},[chosen.left,chosen.right]],
  [chosen.args,[chosen.left]],
  [chosen.args,null],
 ];
 for(const [args,g] of denied) assert(!isOk(run(args,g)));
 assert.deepEqual(saved.map(sha),before);assert.equal(sha(bin),binHash);
 console.log(JSON.stringify({mode,tagSha,sha256:binHash,taggedStdioCases:tagged.length,
  matchingChanged:mode==='control'?0:changed.length,priorDisplayDifferences:mode==='control'?changed.length:0,
  exactStructuredCases:cases.length,retainedDisplayControls:controls.length,refusalControls:denied.length,
  fixtureUnchanged:true,limitRows,timingFieldsExcluded:['timeline','executed','deadlineKind','terminationCertainty']}));
}finally{await stock?.close();fs.rmSync(temp,{recursive:true,force:true});}
