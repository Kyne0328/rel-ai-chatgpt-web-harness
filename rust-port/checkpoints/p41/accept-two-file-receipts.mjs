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
const temp=fs.mkdtempSync(path.join(os.tmpdir(),'relai-p41-two-file-'));
const [home,project,stockState,state]=['home','project','stock','rust'].map(d=>path.join(temp,d));
const workspace='two-file-fixture';
const one='src/template.TS', two='docs/note.Md', grant=[one,two];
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



const term='${token}', marks=term+' '+term+' '+term;
const padBytes=(start,n)=>start+'x'.repeat(n-Buffer.byteLength(start));
const thresholdCases=[
 {name:'file-bytes', a:padBytes('é data: ',7999), b:padBytes('é data: ',8000), large:['bytes']},
 {name:'line-count', a:'á\n'.repeat(178)+'b', b:'示\r\n'.repeat(179)+'c', large:['lines']},
 {name:'marker-count', a:marks, b:marks+' {{other}}', large:['marker']},
 {name:'marker-density', a:padBytes(term+' ',3999), b:padBytes(term+' ',4000), large:['marker']},
 {name:'empty-and-tails', a:'', b:'😀\r\n終\nlast', large:[]},
];
const rg=(path,startLine,endLine)=>({path,startLine,endLine});
const ask=(props={})=>({workspace,guidanceMode:'none',...props});
const bounded=[
 ask({paths:[one,two],maxBytes:1000}),
 ask({paths:[two,one],maxBytes:1001}),
 ask({ranges:[rg(two,1,1),rg(one,2,2),rg(two,2,3)],maxBytes:1000}),
 ask({ranges:[rg(one,undefined,1),rg(two,undefined,2)],maxBytes:1000}),
 ask({paths:[two,one,two],ranges:[rg(two,1,1),rg(two,2,2)],startLine:1,endLine:2,maxBytes:1000}),
 ask({ranges:[rg(two,6,8),rg(one,8,10)]}),
 ask({ranges:[rg(one,2,undefined),rg(two,2,undefined)]}),
];
const scopeFixture='other.txt', canary='UNRELATED_BYTES_CANARY';
let stock,i=0;
try{
 for(const d of [home,project,stockState,state])fs.mkdirSync(d,{mode:0o700});
 for(const f of grant)fs.mkdirSync(path.dirname(path.join(project,f)),{recursive:true,mode:0o700});
 fs.writeFileSync(stockConfig,jsonConfig(stockState),{mode:0o600});fs.writeFileSync(config,jsonConfig(state),{mode:0o600});
 const scoped=path.join(project,scopeFixture);fs.writeFileSync(scoped,canary+'\n');
 const put=(a,b)=>{for(const [f,content] of [[one,a],[two,b]])fs.writeFileSync(path.join(project,f),content,{mode:0o600});};
 const paths=[...grant.map(f=>path.join(project,f)),stockConfig,config,scoped];
 stock=startMcpClient({root:prepared,configPath:stockConfig,env:{...clear,...clean,REL_AI_MCP_STATE_DIR:stockState},timeoutMs:20000});
 stock.initialize(++i);await stock.waitFor(i);
 const compare=async args=>{
  const before=paths.map(sha);
  stock.call(++i,'relai_read',args);
  const expected=view((await stock.waitFor(i)).result);
  const actual=view(run(args,grant).result);
  assert.deepEqual(actual,expected,JSON.stringify(args));
  assert.deepEqual(paths.map(sha),before);
  return actual.structuredContent;
 };
 let guidance=0, windows=0;
 for(const {a,b,large} of thresholdCases){
  put(a,b);
  for(const mode of ['full','compact','none']){
   const args=ask({paths:grant,guidanceMode:mode});
   const {items}=await compare(args);
   assert.deepEqual(items.map(row=>row.content),[a,b]);
   assert.deepEqual(items.map(row=>row.path),grant);
   if(mode==='full'){
    assert.equal(items[0].writeGuidance.recommendedMode,'direct-write');
    assert.equal(items[1].writeGuidance.recommendedMode,large.length?'exact-replace':'direct-write');
   }else{
    assert(items.every(row=>row.writeGuidance===undefined));
    assert.equal(typeof items[1].writeHint,mode==='compact'&&large.length?'string':'undefined');
    assert.equal(items[0].writeHint,undefined);
   }
   guidance++;
  }
 }
 put('a'.repeat(999)+'雪😀\r\nend for one\n','b'.repeat(997)+'�雪\r\nsecond row\nlast 😀');
 for(const [j,args] of bounded.entries()){
  const {items}=await compare(args);
  if(j===0){assert.deepEqual(items.map(row=>row.returnedBytes),[999,997]);assert(items.every(row=>row.truncated));}
  if(j===4){assert.deepEqual(items.map(row=>row.path),[two,one,two]);assert.deepEqual(items[0],items[2]);}
  if(j===5){assert(items.every(row=>row.content===''));}
  windows++;
 }
 await stock.close();stock=null;
 const refused=[
  [ask({paths:[one,scopeFixture]}),grant],
  [ask({paths:[one],ranges:[rg(scopeFixture,1,1)]}),grant],
  [ask({paths:[one,two]}),[one]],
  [ask({paths:[one]}),null],
 ];
 const before=paths.map(sha);
 for(const [args,g] of refused)assert(run(args,g).error,JSON.stringify(args));
 assert.deepEqual(paths.map(sha),before);assert.equal(sha(bin),binHash);
 console.log(JSON.stringify({tagSha,sha256:binHash,matchedGuidanceCases:guidance,matchedRangeCases:windows,
  totalMatched:guidance+windows,refusalControls:refused.length,twoExactGrants:true,fixtureUnchanged:true,
  timingFieldsExcluded:['timeline','executed','deadlineKind','terminationCertainty']}));
}finally{await stock?.close();fs.rmSync(temp,{recursive:true,force:true});}
