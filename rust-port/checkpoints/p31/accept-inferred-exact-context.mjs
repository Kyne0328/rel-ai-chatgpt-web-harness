// Rel.AI 1.3.0 actual stdio comparison with only synthetic project data and local processes.
import assert from 'node:assert/strict';
import fs from 'node:fs';import os from 'node:os';import path from 'node:path';
import {createHash} from 'node:crypto';import {spawnSync} from 'node:child_process';import {pathToFileURL} from 'node:url';
const [tag,prepared,bin,binHash,mode,...tail]=process.argv.slice(2);
assert.equal(tail.length,0);assert(['control','focused','candidate'].includes(mode));assert([tag,prepared,bin].every(path.isAbsolute));
const hash=b=>createHash('sha256').update(b).digest('hex');
const sha=f=>hash(fs.readFileSync(f));
const commit='d3fe775b8f61d858c6e205fba970bc4a21f43376';
const gEnv={PATH:'/usr/bin:/bin',LC_ALL:'C',GIT_CONFIG_NOSYSTEM:'1',GIT_CONFIG_GLOBAL:'/dev/null',GIT_OPTIONAL_LOCKS:'0'};
const git=args=>spawnSync('/usr/bin/git',args,{env:gEnv,maxBuffer:20*1024*1024});
assert.equal(sha(process.execPath),'8a22a371fd85aecf5411636574309f6380fbc42694aaf0651a089a8ef9c44e52');
assert.equal(sha(bin),binHash);assert.match(binHash,/^[a-f0-9]{64}$/);
assert.equal(git(['-C',tag,'rev-parse','HEAD']).stdout.toString().trim(),commit);
assert.equal(git(['-C',tag,'status','--porcelain','--untracked-files=all']).stdout.toString().trim(),'');
for(const rel of ['bin/rel-ai-mcp.js','package-lock.json','src/bridge/search.js','src/bridge/searchContext.js','src/bridge/searchPlanner.js',
 'src/tools/actionRegistry.js','src/tools/outputSchemas.js','src/mcp/results.js','test/helpers/mcp-client.mjs','test/helpers/http-mcp.mjs']){
 const get=git(['-C',tag,'show',commit+':'+rel]);assert.equal(get.status,0,rel);assert.equal(hash(get.stdout),sha(path.join(prepared,rel)),rel);
}
const {startMcpClient}=await import(pathToFileURL(path.join(prepared,'test/helpers/mcp-client.mjs')));
const {mcpBody}=await import(pathToFileURL(path.join(prepared,'test/helpers/http-mcp.mjs')));
const {default:Ajv}=await import(pathToFileURL(path.join(prepared,'node_modules/ajv/lib/ajv.js')));
const temp=fs.mkdtempSync(path.join(os.tmpdir(),'relai-p31-inferred-context-'));
const [home,project,stockState,state]=['home','repo','stock','rust'].map(d=>path.join(temp,d));
const a='layout-fixture',file='docs/evidence.txt',f=path.join(project,file);
const cfg=path.join(temp,'rust.json'),stockCfg=path.join(temp,'stock.json');
const clean={...gEnv,HOME:home,TMPDIR:temp,XDG_CONFIG_HOME:home,XDG_STATE_HOME:home,REL_AI_MCP_DISABLE_UPDATE_CHECK:'1',
 REL_AI_MCP_ISOLATED:'1',REL_AI_REDUCED_BACKGROUND_WORK:'1'};
const clear=Object.fromEntries(Object.keys(process.env).map(k=>[k,undefined]));
const sample=['begin','sample report','between 🦀','sample summary','after','gap','budget '+ 'b'.repeat(993)+'雪 editorial '+ 'v'.repeat(1100),
 'sample last','incoming','trailing marker no LF'].join('\r\n');
const base={workspace:a,action:'text',pattern:'sample',fixed:true,glob:file,contextAfter:3};
const positives=[
 base,{...base,mergeOverlaps:false,contextBefore:0,contextAfter:0},
 {...base,maxRangesPerFile:2,mergeOverlaps:false,contextBefore:0,contextAfter:0},
 {...base,pattern:'not-found'},
 {...base,pattern:'budget',maxBytes:1000,contextBefore:2,contextAfter:2},
 {...base,maxResults:1,contextAfter:1,contextBefore:1},
];
const old=positives.map(args=>({...args,mode:'context'}));
const request=args=>['tools/call',{name:'relai_search',arguments:args}];
function strip(r){assert.equal(r?.isError,false,JSON.stringify(r));const {executed,execution,timeline,deadlineKind,terminationCertainty,...structuredContent}=r.structuredContent;
 return {content:r.content,structuredContent,isError:r.isError};}
function run(frames,grant=[file],connector=false){
 const env={...clean,REL_AI_MCP_STATE_DIR:state};if(grant)Object.assign(env,{REL_AI_MCP_READ_WORKSPACE:a,REL_AI_MCP_READ_PATHS:JSON.stringify(grant)});
 const focused=mode==='focused';
 const input=frames.map(([method,params],i)=>focused?JSON.stringify({method,params,grant,workspace:a,project,connector}):mcpBody(i+1,method,params)).join('\n')+'\n';
 const p=spawnSync(bin,focused?[]:['--stdio','--config',cfg],{cwd:project,env,input,maxBuffer:2*1024*1024,encoding:'utf8',timeout:15000});
 assert.equal(p.status,0,p.error?.message||p.stderr);assert(!p.stdout.includes('OUTSIDE_CONTEXT_CANARY'));
 const r=p.stdout.trim().split('\n').map(JSON.parse);assert.equal(frames.length,r.length);
 if(!focused)r.forEach((x,i)=>assert.equal(x.id,i+1));
 return r;
}
const denied=r=>{assert(r.error&&[-32601,-32602].includes(r.error.code)&&!r.result,JSON.stringify(r));};
const config=s=>JSON.stringify({version:7,stateDir:s,telemetry:{diagnosticsEnabled:false,usageReportingEnabled:false,endpoint:''},workspaces:{[a]:{path:project,commands:{},testCommands:{}}}});
let client,stockCalls=0;
try{
 for(const d of [home,project,stockState,state])fs.mkdirSync(d,{mode:0o700});
 fs.mkdirSync(path.dirname(f),{mode:0o700});fs.writeFileSync(f,sample,{mode:0o600});
 fs.writeFileSync(cfg,config(state),{mode:0o600});fs.writeFileSync(stockCfg,config(stockState),{mode:0o600});
 const expected=[];
 for(const gitMode of [false,true]){
  if(gitMode)assert.equal(git(['-C',project,'init','-q']).status,0);
  client=startMcpClient({root:prepared,configPath:stockCfg,env:{...clear,...clean,REL_AI_MCP_STATE_DIR:stockState},timeoutMs:25000});
  let id=1;client.initialize(id);await client.waitFor(id);
  const got=[];
  for(const test of [...positives,...old]){
   client.call(++id,'relai_search',test);got.push(strip((await client.waitFor(id)).result));stockCalls++;
  }
  await client.close();client=null;if(gitMode)assert.deepEqual(got,expected);else expected.push(...got);
 }
 assert.deepEqual(expected[1].structuredContent.files[0].ranges.map(r=>r.matchLines),[[2],[4],[8]]);
 assert.equal(expected[2].structuredContent.contextTruncated,true);
 assert.deepEqual(expected[3].structuredContent.files,[]);
 assert.equal(expected[4].structuredContent.files[0].ranges[0].contentTruncated,true);
 const ung='docs/neighbor.txt',other=path.join(project,ung);fs.writeFileSync(other,'sample OUTSIDE_CONTEXT_CANARY');
 const tracked=[f,cfg,other,stockCfg],pinned=tracked.map(sha);
 let matched=0;
 for(const [i,r] of run(positives.map(request)).entries()){
  if(mode==='control')denied(r);
  else{
   assert.deepEqual(strip(r.result),expected[i]);
   assert.equal(r.result.structuredContent.groupByFile,true);
   assert(!Object.hasOwn(r.result.structuredContent,'contexts'));matched++;
  }
 }
 run(old.map(request)).forEach((r,i)=>{
  assert.deepEqual(strip(r.result),expected[i+positives.length]);assert(!Object.hasOwn(r.result.structuredContent,'contexts'));
 });
 const listings=run([['tools/list',{}]])[0].result.tools.find(v=>v.name==='relai_search');
 const valid=new Ajv({strict:false}).compile(listings.inputSchema);
 assert(positives.every(c=>valid(c)===(mode!=='control')));assert(old.every(c=>valid(c)));
 const negative=[
 {...base,glob:ung},{...base,glob:'docs/**'},{...base,glob:'docs'},{...base,glob:undefined},
 {...base,workspace:'other'},{...base,fixed:false},{...base,ignoreCase:true},{...base,groupByFile:'false'},
 {...base,groupByFile:null},{...base,groupByFile:false},{...base,mode:'compact'},{...base,mode:null},{...base,mode:32},
 {...base,queries:['sample']},{...base,extra:'unrecognized'}
 ];
 run(negative.map(request)).forEach(denied);
 denied(run([request(base)],[file,ung])[0]); // Keep the new inferred path single-grant only.
 if(mode==='focused')denied(run([request(base)],[file],true)[0]);else denied(run([request(base)],null)[0]);
 assert.deepEqual(tracked.map(sha),pinned);assert.equal(sha(bin),binHash);
 console.log(JSON.stringify({mode,commit,binarySha256:binHash,stockCalls,gitAndNonGitAgree:true,
 coveredInferredContexts:matched,controlRefusals:mode==='control'?positives.length:0,groupedControls:old.length,scopeRefusals:negative.length+2,
 fixtureAndExecutableUnchanged:true,focusedConnectorControl:mode==='focused',catalogValidated:true,
 scope:'implicit grouped context with explicit context options and exact sole glob; no connector, auto or multi-grant admission changes',
 exclusions:['executed','execution','timeline','deadlineKind','terminationCertainty']}));
} finally {await client?.close();fs.rmSync(temp,{recursive:true,force:true});}
