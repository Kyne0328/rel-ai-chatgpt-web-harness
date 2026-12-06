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
 'src/skillDiscovery.js','src/skillScan.js','src/tools/actionRegistry.js','bin/rel-ai-mcp.js','package-lock.json','test/helpers/mcp-client.mjs','test/helpers/http-mcp.mjs']){
 const ref=git(['-C',tag,'show',tagSha+':'+p]);assert.equal(ref.status,0,p);assert.equal(hash(ref.stdout),sha(path.join(prepared,p)),p);
}
const {startMcpClient}=await import(pathToFileURL(path.join(prepared,'test/helpers/mcp-client.mjs')));
const {mcpBody}=await import(pathToFileURL(path.join(prepared,'test/helpers/http-mcp.mjs')));
const temp=fs.mkdtempSync(path.join(os.tmpdir(),'relai-p39-skill-description-'));
const [home,project,stockState,state]=['home','project','stock','rust'].map(d=>path.join(temp,d));
const workspace='skill-catalog-fixture',label='ledger.txt',smallLabel='small.txt',leaf=path.join(project,label),small=path.join(project,smallLabel);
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


const bom='\uFEFF', nl='\u0085';
const changed=[
 {value:bom+'Plain catalog sugar'+bom,want:'Plain catalog sugar'},
 {value:bom+'"quoted description"'+bom,want:'quoted description'},
 {value:nl+'Description metadata'+nl,want:nl+'Description metadata'+nl},
 {value:JSON.stringify(bom+' escaped display '+bom),want:'escaped display'},
 {value:JSON.stringify(' '+nl+' metadata value '+nl+' '),want:nl+' metadata value '+nl},
];
const old=[
 {value:' plain value  ',want:'plain value'},
 {value:'" tab \t trim "',want:'tab \t trim'},
 {value:'unmodified '+bom+' mid',want:'unmodified '+bom+' mid'},
 {value:'d'.repeat(498)+'😀surplus',want:'d'.repeat(498)+'😀'},
 {value:undefined,want:''},
];
function fixture(j,value){
 const skill='catalog-sample-'+j;
 const label='.agents/skills/'+skill+'/SKILL.md';
 const body='---\r\nname: '+skill+'\r\n'+(value===undefined?'':'description: '+value+'\r\n')+'---\r\nSynthetic inert catalog text.\r\n';
 return {label,skill,body,args:{workspace,skill,guidanceMode:'none'}};
}
const cases=[...changed,...old].map((spec,j)=>({...fixture(j,spec.value),...spec}));
const oldRefused=fixture('old-refused',bom+'x'.repeat(498)+'😀'), renderFallback=fixture('new-split',nl+'y'.repeat(498)+'😀');
let stock,i=0;
try{
 for(const d of [home,project,stockState,state])fs.mkdirSync(d,{mode:0o700});
 for(const f of [...cases,oldRefused,renderFallback]){
  const dest=path.join(project,f.label);
  fs.mkdirSync(path.dirname(dest),{recursive:true,mode:0o700});
  fs.writeFileSync(dest,f.body,{mode:0o600});
 }
 fs.writeFileSync(stockConfig,jsonConfig(stockState),{mode:0o600});fs.writeFileSync(config,jsonConfig(state),{mode:0o600});
 stock=startMcpClient({root:prepared,configPath:stockConfig,env:{...clear,...clean,REL_AI_MCP_STATE_DIR:stockState},timeoutMs:20000});
 stock.initialize(++i);await stock.waitFor(i);
 const tagged=[];
 for(const {args} of cases){
  stock.call(++i,'relai_read',args);tagged.push(view((await stock.waitFor(i)).result));
 }
 await stock.close();stock=null;
 const saved=[stockConfig,config,...[...cases,oldRefused,renderFallback].map(c=>path.join(project,c.label))];
 const before=saved.map(sha);
 for(const [j,{args,label,skill,body,want}] of cases.entries()){
  const expected=tagged[j],actual=view(run(args,[label]).result);
  const expectedItem=expected.structuredContent.items[0];
  assert.equal(expectedItem.description,want,JSON.stringify({skill,observed:expectedItem.description}));
  assert.equal(expectedItem.content,body);assert.equal(expectedItem.name,skill);assert.equal(expectedItem.path,label);
  assert.equal(expectedItem.bytes,Buffer.byteLength(body));
  if(mode==='control'&&j<changed.length){
   assert.notEqual(actual.structuredContent.items[0].description,expectedItem.description);
   actual.structuredContent.items[0].description=want;
  }
  assert.deepEqual(actual,expected);
 }
 const chosen=cases[0];
 const denied=[
  [chosen.args,null],[chosen.args,[cases[1].label]],
  [{...chosen.args,paths:['notes.txt']},[chosen.label]],[{...chosen.args,asResource:true},[chosen.label]],
  [oldRefused.args,[oldRefused.label]],
 ];
 for(const [args,g] of denied) assert(!isOk(run(args,g)));
 const seen=run(renderFallback.args,[renderFallback.label]).result.structuredContent.items[0];
 assert.equal(seen.description,'y'.repeat(498)+'😀');
 assert.equal(seen.content,renderFallback.body);
 assert.deepEqual(saved.map(sha),before);assert.equal(sha(bin),binHash);
 console.log(JSON.stringify({mode,tagSha,sha256:binHash,taggedStdioCases:tagged.length,
  matchingChanged:mode==='control'?0:changed.length,priorDescriptionDifferences:mode==='control'?changed.length:0,
  identicalTextCases:cases.length,retainedDescriptionControls:old.length,refusalControls:denied.length,
  scalarBoundaryFallbackUnchanged:true,fixtureUnchanged:true,timingFieldsExcluded:['timeline','executed','deadlineKind','terminationCertainty']}));
}finally{await stock?.close();fs.rmSync(temp,{recursive:true,force:true});}
