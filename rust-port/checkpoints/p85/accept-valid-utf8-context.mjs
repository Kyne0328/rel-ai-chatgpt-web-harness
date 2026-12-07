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
const temp=fs.mkdtempSync(path.join(os.tmpdir(),'relai-p37-literal-utf8-context-'));
const [home,project,stockState,state]=['home','repo','stock','rust'].map(d=>path.join(temp,d));
const a='layout-fixture',file='docs/evidence.txt',f=path.join(project,file);
const cfg=path.join(temp,'rust.json'),stockCfg=path.join(temp,'stock.json');
const clean={...gEnv,HOME:home,TMPDIR:temp,XDG_CONFIG_HOME:home,XDG_STATE_HOME:home,REL_AI_MCP_DISABLE_UPDATE_CHECK:'1',
 REL_AI_MCP_ISOLATED:'1',REL_AI_REDUCED_BACKGROUND_WORK:'1'};
const clear=Object.fromEntries(Object.keys(process.env).map(k=>[k,undefined]));
const trimPrefix='trim-marker '+'p'.repeat(985);
const sample=['header imported �','retained-unique �','context line: keep �',
 'collapsed evidence �','collapsed '+ 'x'.repeat(1500),trimPrefix+'�outside budget',
 'focus-marker �','tail'].join('\r\n');
const cleanFile='docs/clean.txt';
const base={workspace:a,action:'text',mode:'context',fixed:true,glob:file};
const positives=[
 {...base,pattern:'retained-unique',contextBefore:1,contextAfter:1},
 {...base,pattern:'�',contextBefore:0,contextAfter:0,mergeOverlaps:false},
 {...base,pattern:'collapsed',contextBefore:0,contextAfter:0,maxBytes:1000},
 {...base,pattern:'trim-marker',contextBefore:0,contextAfter:0,maxBytes:1000},
 {...base,pattern:'focus-marker',mode:'auto'},
 {...base,pattern:'retained-unique',glob:undefined,contextBefore:0,contextAfter:0},
 {...base,pattern:'missing pattern'}
];
const old=[
 {...base,glob:cleanFile,pattern:'plain marker'},
 {...base,glob:cleanFile,pattern:'plain marker',mode:'auto'},
 {...base,glob:cleanFile,pattern:'PLAIN MARKER',ignoreCase:true,contextBefore:0,contextAfter:0},
 {...base,glob:cleanFile,pattern:'another plain marker',contextBefore:0,contextAfter:0}
];
const q={...base,pattern:'retained-unique'};
const folded={...q,ignoreCase:true};
const request=args=>['tools/call',{name:'relai_search',arguments:args}];
function strip(r){assert.equal(r?.isError,false,JSON.stringify(r));const {executed,execution,timeline,deadlineKind,terminationCertainty,...structuredContent}=r.structuredContent;
 return {content:r.content,structuredContent,isError:r.isError};}
function run(frames,grant=[file],connector=false){
 const env={...clean,REL_AI_MCP_STATE_DIR:state};if(grant)Object.assign(env,{REL_AI_MCP_READ_WORKSPACE:a,REL_AI_MCP_READ_PATHS:JSON.stringify(grant)});
 const focused=mode==='focused';
 const input=frames.map(([method,params],i)=>focused?JSON.stringify({method,params,grant,workspace:a,project,connector}):mcpBody(i+1,method,params)).join('\n')+'\n';
 const p=spawnSync(bin,focused?[]:['--stdio','--config',cfg],{cwd:project,env,input,maxBuffer:2*1024*1024,encoding:'utf8',timeout:15000});
 assert.equal(p.status,0,p.error?.message||p.stderr);assert(!p.stdout.includes('OUTSIDE_UTF8_CANARY'));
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
 fs.writeFileSync(path.join(project,cleanFile),'header\r\nplain marker\r\nanother plain marker\r\nend',{mode:0o600});
 fs.writeFileSync(cfg,config(state),{mode:0o600});fs.writeFileSync(stockCfg,config(stockState),{mode:0o600});
 const expected=[];
 for(const gitMode of [false,true]){
  if(gitMode)assert.equal(git(['-C',project,'init','-q']).status,0);
  client=startMcpClient({root:prepared,configPath:stockCfg,env:{...clear,...clean,REL_AI_MCP_STATE_DIR:stockState},timeoutMs:25000});
  let id=1;client.initialize(id);await client.waitFor(id);
  const got=[];
  for(const test of [...positives,...old,folded]){
   client.call(++id,'relai_search',test);got.push(strip((await client.waitFor(id)).result));stockCalls++;
  }
  await client.close();client=null;if(gitMode)assert.deepEqual(got,expected);else expected.push(...got);
 }
 assert(expected[0].structuredContent.files[0].ranges[0].content.includes('retained-unique �'));
 assert(expected[1].structuredContent.matches.every(r=>r.text.includes('�')||r.line===6));
 const collapsed=expected[2].structuredContent.files[0].ranges[0];
 assert.equal(collapsed.content,'collapsed evidence �');assert.equal(collapsed.returnedBytes,Buffer.byteLength('collapsed evidence �'));
 assert.equal(collapsed.endLine,4);assert.equal(collapsed.requestedEndLine,5);assert(collapsed.contentTruncated);
 const clipped=expected[3].structuredContent.files[0].ranges[0];
 assert.equal(clipped.content,trimPrefix);assert.equal(clipped.returnedBytes,997);assert(clipped.contentTruncated);
 assert.equal(expected[4].structuredContent.autoTier,'focused');assert.deepEqual(expected[6].structuredContent.files,[]);
 const ung='docs/neighbor.txt',other=path.join(project,ung);fs.writeFileSync(other,'sample OUTSIDE_UTF8_CANARY');
 const tracked=[f,path.join(project,cleanFile),cfg,other,stockCfg],pinned=tracked.map(sha);
 let matched=0;
 for(const [i,r] of run(positives.map(request)).entries()){
  if(mode==='control')denied(r);
  else{
   assert.deepEqual(strip(r.result),expected[i]);
   assert.equal(r.result.structuredContent.groupByFile,true);
   assert(!Object.hasOwn(r.result.structuredContent,'contexts'));matched++;
  }
 }
 run(old.map(request),[cleanFile]).forEach((reply,i)=>assert.deepEqual(strip(reply.result),expected[i+positives.length]));
 const listings=run([['tools/list',{}]])[0].result.tools.find(t=>t.name==='relai_search');
 assert([...positives,...old].every(c=>new Ajv({strict:false}).compile(listings.inputSchema)(
   Object.fromEntries(Object.entries(c).filter(([,v])=>v!==undefined)))));
 // P85 supports the previously refused exact-file scalar fold; prove the whole tagged receipt.
 const [foldedReply]=run([request(folded)]);
 if(mode==='candidate'){
  const taggedFolded=expected.at(-1);
  assert.equal(taggedFolded.structuredContent.matches[0].text,'retained-unique �');
  assert(taggedFolded.structuredContent.files[0].ranges[0].content.includes('retained-unique �'));
  assert.deepEqual(strip(foldedReply.result),taggedFolded);
 }else denied(foldedReply);
 const negative=[
 {...q,glob:ung},{...q,glob:'docs/**'},{...q,glob:'docs'},{...q,workspace:'other'},
 {...q,mode:'auto',ignoreCase:true},{...q,groupByFile:false},
 {...q,fixed:false},{...q,queries:['retained-unique']},{...q,extra:'unused'}
 ];
 run(negative.map(request)).forEach(denied);
 if(mode==='focused')denied(run([request(q)],[file],true)[0]);else denied(run([request(q)],null)[0]);
 const invalid='docs/broken.txt';fs.writeFileSync(path.join(project,invalid),Buffer.concat([Buffer.from('retained-unique\n'),Buffer.of(0xf0,0x9f)]));
 denied(run([request({...q,glob:invalid})],[invalid])[0]);
 const missing='docs/absent.txt';denied(run([request({...q,glob:missing})],[missing])[0]);
 const large='docs/oversize.txt';fs.writeFileSync(path.join(project,large),'retained-unique\n'+'x'.repeat(17000));
 denied(run([request({...q,glob:large})],[large])[0]);
 assert.deepEqual(tracked.map(sha),pinned);assert.equal(sha(bin),binHash);
 console.log(JSON.stringify({mode,commit,binarySha256:binHash,stockCalls,gitAndNonGitAgree:true,
 matchedLiteralUtf8Contexts:matched,controlRefusals:mode==='control'?positives.length:0,priorCleanControls:old.length,promotedSoleFoldedUtf8:mode==='candidate'?1:0,scopeRefusals:negative.length+4,
 fixtureAndExecutableUnchanged:true,focusedConnectorControl:mode==='focused',catalogValidated:true,
 scope:'valid UTF-8 literal replacement glyph; unchanged pinned scope, budgets, modes and strict byte decoder',
 exclusions:['executed','execution','timeline','deadlineKind','terminationCertainty']}));
} finally {await client?.close();fs.rmSync(temp,{recursive:true,force:true});}
