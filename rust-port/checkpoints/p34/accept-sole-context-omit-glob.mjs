// Rel.AI 1.3.0 actual stdio comparison with only synthetic project data and local processes.
import assert from 'node:assert/strict';
import fs from 'node:fs';import os from 'node:os';import path from 'node:path';
import {createHash} from 'node:crypto';import {spawnSync} from 'node:child_process';import {pathToFileURL} from 'node:url';
const [tag,prepared,bin,binHash,mode,...tail]=process.argv.slice(2);
assert.equal(tail.length,0);assert(['control','candidate'].includes(mode));assert([tag,prepared,bin].every(path.isAbsolute));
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
const temp=fs.mkdtempSync(path.join(os.tmpdir(),'relai-p34-sole-context-'));
const [home,project,stockState,state]=['home','repo','stock','rust'].map(d=>path.join(temp,d));
const a='layout-fixture',file='docs/evidence.txt',f=path.join(project,file);
const cfg=path.join(temp,'rust.json'),stockCfg=path.join(temp,'stock.json');
const clean={...gEnv,HOME:home,TMPDIR:temp,XDG_CONFIG_HOME:home,XDG_STATE_HOME:home,REL_AI_MCP_DISABLE_UPDATE_CHECK:'1',
 REL_AI_MCP_ISOLATED:'1',REL_AI_REDUCED_BACKGROUND_WORK:'1'};
const clear=Object.fromEntries(Object.keys(process.env).map(k=>[k,undefined]));
const sample=['heading','alpha One','between','alpha 東京','ALPHA other case',
 'Budget '+ 'Z'.repeat(1900), 'closing'].join('\r\n');
const base={workspace:a,action:'text',mode:'context',fixed:true};
const q={...base,pattern:'alpha'};
const positives=[
 q,{...q,pattern:'alpha 東京',contextBefore:0,contextAfter:0,ignoreCase:false},
 {...q,contextBefore:0,contextAfter:0,mergeOverlaps:false},
 {...q,maxResults:1},
 {...q,pattern:'absent'},
 {...q,pattern:'Budget',maxBytes:1000,contextAfter:1,contextBefore:0}
];
const old=positives.map(x=>({...x,glob:file}));
const request=args=>['tools/call',{name:'relai_search',arguments:args}];
function strip(r){assert.equal(r?.isError,false,JSON.stringify(r));const {executed,execution,timeline,deadlineKind,terminationCertainty,...structuredContent}=r.structuredContent;
 return {content:r.content,structuredContent,isError:r.isError};}
function run(frames,grant=[file],connector=false){
 const env={...clean,REL_AI_MCP_STATE_DIR:state};if(grant)Object.assign(env,{REL_AI_MCP_READ_WORKSPACE:a,REL_AI_MCP_READ_PATHS:JSON.stringify(grant)});
 const focused=mode==='focused';
 const input=frames.map(([method,params],i)=>focused?JSON.stringify({method,params,grant,workspace:a,project,connector}):mcpBody(i+1,method,params)).join('\n')+'\n';
 const p=spawnSync(bin,focused?[]:['--stdio','--config',cfg],{cwd:project,env,input,maxBuffer:2*1024*1024,encoding:'utf8',timeout:15000});
 assert.equal(p.status,0,p.error?.message||p.stderr);assert(!p.stdout.includes('OUTSIDE_ASCII_CANARY'));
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
 assert.deepEqual(expected[0].structuredContent.matches.map(r=>r.text),['alpha One','alpha 東京']);
 assert.deepEqual(expected[1].structuredContent.files[0].ranges.map(r=>r.content),['alpha 東京']);
 assert.equal(expected[3].structuredContent.truncated,true);
 assert.deepEqual(expected[4].structuredContent.files,[]);
 assert(expected[5].structuredContent.files[0].ranges[0].contentTruncated);
 const ung='docs/neighbor.txt',other=path.join(project,ung);
 fs.writeFileSync(other,'alpha OUTSIDE_ASCII_CANARY');
 const tracked=[f,cfg,other,stockCfg],pinned=tracked.map(sha);
 let matched=0;
 for(const [i,r] of run(positives.map(request)).entries()){
  if(mode==='control')denied(r);
  else{
   assert.deepEqual(strip(r.result),expected[i]);
   assert.equal(r.result.structuredContent.groupByFile,true);
   assert(!Object.hasOwn(r.result.structuredContent,'glob'));matched++;
  }
 }
 run(old.map(request)).forEach((reply,i)=>assert.deepEqual(strip(reply.result),expected[i+positives.length]));
 const listings=run([['tools/list',{}]])[0].result.tools.find(v=>v.name==='relai_search');
 const valid=new Ajv({strict:false}).compile(listings.inputSchema);
 assert(old.every(c=>valid(c)));assert(positives.every(c=>valid(c)===(mode!=='control')));
 const negative=[
  {...q,ignoreCase:true},{...q,glob:''},{...q,glob:ung},{...q,glob:null},
  {...q,workspace:'other'},{...q,fixed:false},{...q,action:'symbol'},
  {...q,glob:'docs/**'},{...q,groupByFile:false}, {...q,mode:undefined,contextBefore:0}
 ];
 run(negative.map(request)).forEach(denied);
 const hidden='docs/.alternate.txt';
 fs.writeFileSync(path.join(project,hidden),'alpha hidden');
 for(const g of [null,[hidden]])run([request(q)],g).forEach(denied);
 assert.deepEqual(tracked.map(sha),pinned);
 console.log(JSON.stringify({stockCommit:commit,binarySha256:binHash,mode,stockCalls,
  caseSensitiveNoGlobMatched:matched,explicitGlobControls:old.length,refusals:negative.length+2}));
} finally {if(client)await client.close();fs.rmSync(temp,{recursive:true,force:true});}
