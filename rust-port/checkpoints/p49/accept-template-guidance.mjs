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
const temp=fs.mkdtempSync(path.join(os.tmpdir(),'relai-p49-template-advice-'));
const [home,project,stockState,state]=['home','project','stock','rust'].map(d=>path.join(temp,d));
const workspace='template-advice-fixture';
const label='src/card.TS', grant=[label], file=path.join(project,label);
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







const forms=[
 {id:'symbols-not-adjacent',markers:0,rows:['// Literal punctuation in inert fixture.', 'const label = "naïve $ { text";']},
 {id:'overlapping-openers',markers:2,rows:['const cluster = "{{{";', 'const dollar = "${{";', 'const spaced = "$\u200b{";']},
 {id:'unicode-adjacent-openers',markers:3,rows:['const cluster = "α{{{β";','const east = "こんにちは${{中文";','const smile = "🙂${name}";']},
 {id:'dense-runs-and-escaped',markers:5,rows:['const cluster = "{{{{";','const mixed = "${{{";','const escaped = "\\${café}";','const ornaments = "雪🧭";']},
 {id:'contiguous-four',markers:4,rows:['const card = "{{${{{${{";', 'const language = "résumé";']},
];
const modes=[undefined,'full','compact','none'];
const hint='Large or interpolation-heavy file — prefer relai_edit with oldText/newText over a full rewrite.';
let stock,i=0;
try{
 for(const d of [home,project,stockState,state])fs.mkdirSync(d,{mode:0o700});
 fs.mkdirSync(path.dirname(file),{mode:0o700});
 fs.writeFileSync(stockConfig,jsonConfig(stockState),{mode:0o600});fs.writeFileSync(config,jsonConfig(state),{mode:0o600});
 stock=startMcpClient({root:prepared,configPath:stockConfig,env:{...clear,...clean,REL_AI_MCP_STATE_DIR:stockState},timeoutMs:20000});
 stock.initialize(++i);await stock.waitFor(i);
 let matched=0;
 const outcomes=[];
 for(const {id,markers,rows} of forms){
  const text=rows.join('\r\n')+'\r\n';
  const source=Buffer.from(text);
  assert(source.length<1000);
  assert.equal([...text.matchAll(/\$\{|\{\{/g)].length,markers);
  fs.writeFileSync(file,source,{mode:0o600});
  const pinned=[file,stockConfig,config], before=pinned.map(sha);
  let defaults;
  const dense=markers>=4;
  for(const mode of modes){
   const args={workspace,paths:[label],maxBytes:1000,guidanceMode:mode};
   stock.call(++i,'relai_read',args);
   const tagged=view((await stock.waitFor(i)).result), candidate=view(run(args,grant).result);
   assert.deepEqual(candidate,tagged,JSON.stringify({id,mode}));
   const body=candidate.structuredContent;
   assert.equal(body.items.length,1); assert.deepEqual(body.skipped,[]);
   const row=body.items[0];
   assert.equal(row.content,text);assert.equal(row.path,label);assert.equal(row.bytes,source.length);
   assert.equal(row.returnedBytes,source.length);assert.equal(row.sha256,hash(source));assert.equal(row.truncated,false);
   assert.equal(row.lineRange,undefined);
   if(mode===undefined||mode==='full'){
    const guide=row.writeGuidance;
    assert.equal(guide.recommendedMode,dense?'exact-replace':'direct-write');
    assert.deepEqual(guide.fileShape,{bytes:source.length,lineCount:rows.length+1,extension:'.ts',interpolationMarkers:markers});
    assert.deepEqual(guide.reasons,dense?[`source contains dense template/interpolation syntax (${markers} markers)`]:['normal-sized file']);
    assert.equal(row.writeHint,undefined);
    if(mode===undefined)defaults=candidate;else assert.deepEqual(candidate,defaults);
   }else{
    assert.equal(row.writeGuidance,undefined);
    assert.equal(row.writeHint,dense&&mode==='compact'?hint:undefined);
   }
   matched++;
  }
  assert.deepEqual(pinned.map(sha),before);
  outcomes.push({id,markers,dense,bytes:source.length});
 }
 await stock.close();stock=null;
 assert.equal(sha(bin),binHash);
 console.log(JSON.stringify({tagSha,sha256:binHash,matched,outcomes,oneExactGrant:true,fixtureUnchanged:true,
  timingFieldsExcluded:['timeline','executed','deadlineKind','terminationCertainty']}));
}finally{await stock?.close();fs.rmSync(temp,{recursive:true,force:true});}
