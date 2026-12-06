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
 'src/skillDiscovery.js','src/skillScan.js','src/tools/actionRegistry.js','bin/rel-ai-mcp.js','package-lock.json','test/helpers/mcp-client.mjs','test/helpers/http-mcp.mjs']){
 const ref=git(['-C',tag,'show',tagSha+':'+p]);assert.equal(ref.status,0,p);assert.equal(hash(ref.stdout),sha(path.join(prepared,p)),p);
}
const {startMcpClient}=await import(pathToFileURL(path.join(prepared,'test/helpers/mcp-client.mjs')));
const {mcpBody}=await import(pathToFileURL(path.join(prepared,'test/helpers/http-mcp.mjs')));
const temp=fs.mkdtempSync(path.join(os.tmpdir(),'relai-p42-skill-byte-'));
const [home,project,stockState,state]=['home','project','stock','rust'].map(d=>path.join(temp,d));
const workspace='skill-byte-fixture', folder='catalog-card', authored='name.for-fixture';
const label='.agents/skills/'+folder+'/SKILL.md', file=path.join(project,label);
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
const isOk=r=>r.result?.structuredContent?.ok===true;
const view=r=>{assert.equal(r?.isError,false,JSON.stringify(r));const {timeline,executed,deadlineKind,terminationCertainty,...v}=r.structuredContent;return {content:r.content,structuredContent:v,isError:r.isError};};



const neutral='Synthetic metadata, not operational instructions.';
const header='---\r\nname: '+authored+'\r\ndescription: "'+neutral+'"\r\n---\r\n';
const tail='\r\nStandalone neutral text line.\n';
const padded=(prefix,offset)=>prefix+'x'.repeat(offset-Buffer.byteLength(prefix));
const scopes=[
 {body:padded(header,1000)+'é'+tail,caps:[1000,1001,1002,3000]},
 {body:padded(header,999)+'雪'+tail,caps:[1000,1001,1001.875,1002]},
 {body:padded(header,998)+'😀'+tail,caps:[1000,1001,1002]},
 {body:padded(header,1198)+'😀'+'x'.repeat(100),caps:[1300,1400],exactPreview:true},
 {body:'A plain synthetic note with no frontmatter.\r\n',caps:[undefined,1000],fallback:true},
];
let stock,i=0;
try{
 for(const d of [home,project,stockState,state])fs.mkdirSync(d,{mode:0o700});
 fs.mkdirSync(path.dirname(file),{recursive:true,mode:0o700});
 fs.writeFileSync(stockConfig,jsonConfig(stockState),{mode:0o600});fs.writeFileSync(config,jsonConfig(state),{mode:0o600});
 stock=startMcpClient({root:prepared,configPath:stockConfig,env:{...clear,...clean,REL_AI_MCP_STATE_DIR:stockState},timeoutMs:20000});
 stock.initialize(++i);await stock.waitFor(i);
 const pinned=[file,stockConfig,config];
 let matched=0,replacementCuts=0,truncatedCases=0;
 for(const fixture of scopes){
  fs.writeFileSync(file,fixture.body,{mode:0o600});
  const bytes=Buffer.from(fixture.body), before=pinned.map(sha);
  for(const cap of fixture.caps){
   const key=fixture.fallback?folder:authored;
   const args={workspace,skill:key,maxBytes:cap};
   const shown=bytes.subarray(0,cap===undefined?bytes.length:Math.floor(cap));
   stock.call(++i,'relai_read',args);
   const known=view((await stock.waitFor(i)).result);
   const actual=view(run(args,[label]).result);
   assert.deepEqual(actual,known,JSON.stringify(args));
   const row=actual.structuredContent.items[0];
   assert.equal(row.description,fixture.fallback?'':neutral);
   assert.equal(row.source,'project');assert.equal(row.path,label);
   assert.equal(row.name,key);assert.equal(row.bytes,bytes.length);
   assert.equal(row.content,shown.toString('utf8'));
   assert.equal(row.truncated,shown.length<bytes.length);
   assert.equal(actual.structuredContent.truncated,row.truncated||undefined);
   if (fixture.exactPreview) assert(actual.content[0].text.endsWith('😀\n[truncated]'));
   if (row.content.endsWith('�')) replacementCuts++;
   if (row.truncated) truncatedCases++;
   matched++;
  }
  assert.deepEqual(pinned.map(sha),before);
 }
 await stock.close();stock=null;
 const request={workspace,skill:folder};
 const refused=[
  [request,null],[request,['other.txt']],
  [{...request,workspace:'outside'},[label]],
  [{...request,skill:folder.toUpperCase()},[label]],
  [{...request,skill:authored},[label]],
  [{...request,asResource:true},[label]],
  [{...request,ranges:[{path:label,endLine:1}]},[label]],
  [{...request,maxBytes:999},[label]],
 ];
 const before=pinned.map(sha);
 for(const [args,g] of refused) assert(!isOk(run(args,g)),JSON.stringify(args));
 assert.deepEqual(pinned.map(sha),before);assert.equal(sha(bin),binHash);
 console.log(JSON.stringify({tagSha,sha256:binHash,matched,fixtureShapes:scopes.length,truncatedCases,replacementCuts,
  refusalControls:refused.length,oneExactGrantedFile:true,fixtureUnchanged:true,
  scope:'existing authored project skill read only; byte-budgeted response and stable metadata; no instruction following',
  timingFieldsExcluded:['timeline','executed','deadlineKind','terminationCertainty']}));
}finally{await stock?.close();fs.rmSync(temp,{recursive:true,force:true});}
