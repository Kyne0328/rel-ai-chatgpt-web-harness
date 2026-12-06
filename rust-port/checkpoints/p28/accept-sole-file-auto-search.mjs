// Actual pinned 1.3.0 stdio comparison. All project bytes and profiles are disposable fixtures.
import assert from 'node:assert/strict';
import {createHash} from 'node:crypto';
import fs from 'node:fs';import os from 'node:os';import path from 'node:path';
import {spawnSync} from 'node:child_process';import {pathToFileURL} from 'node:url';
const [tag,prepared,bin,binHash,mode]=process.argv.slice(2);
assert(['control','focused','candidate'].includes(mode));
assert([tag,prepared,bin].every(path.isAbsolute));
const hash=b=>createHash('sha256').update(b).digest('hex');
const sha=p=>hash(fs.readFileSync(p));
const gitEnv={PATH:'/usr/bin:/bin',LANG:'C.UTF-8',GIT_CONFIG_NOSYSTEM:'1',GIT_CONFIG_GLOBAL:'/dev/null',GIT_OPTIONAL_LOCKS:'0'};
const git=args=>spawnSync('/usr/bin/git',args,{env:gitEnv,maxBuffer:20*1024*1024});
const stockSha='d3fe775b8f61d858c6e205fba970bc4a21f43376';
assert.equal(sha(process.execPath),'8a22a371fd85aecf5411636574309f6380fbc42694aaf0651a089a8ef9c44e52');
assert.equal(sha(bin),binHash);assert.equal(git(['-C',tag,'rev-parse','HEAD']).stdout.toString().trim(),stockSha);
assert.equal(git(['-C',tag,'status','--porcelain','--untracked-files=all']).stdout.toString().trim(),'');
for(const f of ['bin/rel-ai-mcp.js','package-lock.json','src/bridge/search.js','src/bridge/searchPlanner.js','src/bridge/searchContext.js',
 'src/tools/actionRegistry.js','src/mcp/results.js','test/helpers/mcp-client.mjs','test/helpers/http-mcp.mjs']){
 const blob=git(['-C',tag,'show',stockSha+':'+f]);assert.equal(blob.status,0,f);assert.equal(sha(path.join(prepared,f)),hash(blob.stdout),f);
}
const {startMcpClient}=await import(pathToFileURL(path.join(prepared,'test/helpers/mcp-client.mjs')));
const {mcpBody}=await import(pathToFileURL(path.join(prepared,'test/helpers/http-mcp.mjs')));
const {default:Ajv}=await import(pathToFileURL(path.join(prepared,'node_modules/ajv/lib/ajv.js')));
const temp=fs.mkdtempSync(path.join(os.tmpdir(),'relai-p28-sole-auto-'));
const project=path.join(temp,'project'),home=path.join(temp,'home'),stockState=path.join(temp,'stock'),state=path.join(temp,'state');
const cfg=path.join(temp,'config.json'),stockCfg=path.join(temp,'stock.json');
const workspace='invoice-reading',label='docs/invoice.txt',file=path.join(project,label);
const clean={...gitEnv,HOME:home,TMPDIR:temp,XDG_CONFIG_HOME:home,XDG_STATE_HOME:home,REL_AI_MCP_DISABLE_UPDATE_CHECK:'1',
 REL_AI_MCP_ISOLATED:'1',REL_AI_REDUCED_BACKGROUND_WORK:'1'};
const clear=Object.fromEntries(Object.keys(process.env).map(k=>[k,undefined]));
const config=stateDir=>JSON.stringify({version:7,stateDir,telemetry:{diagnosticsEnabled:false,usageReportingEnabled:false,endpoint:''},
 workspaces:{[workspace]:{path:project,commands:{},testCommands:{}}}});
const args={workspace,pattern:'invoice',fixed:true};
const rows=['Opening line','invoice issued 🧾','tax A','tax B','tax C','tax D','summary','separator','separator 2','invoice paid','ledger'];
const base=rows.join('\n')+'\n'+('limit 20\n'.repeat(20))+('too many\n'.repeat(21));
const focusedCases=[
 args,{...args,mode:'auto'},{...args,glob:label},{...args,mode:'auto',glob:label,contextBefore:1,contextAfter:0,mergeOverlaps:false},
 {...args,pattern:'not in the file'},{...args,mode:'auto',glob:label,pattern:'not in the file'},
 {...args,pattern:'limit 20',mode:'auto',contextBefore:0,contextAfter:0,mergeOverlaps:false,maxRangesPerFile:4}
];
const prior=[
 {...args,mode:'compact',glob:label},{...args,mode:'context',glob:label,contextBefore:1,contextAfter:1},
 {workspace,action:'text',fixed:true,mode:'compact',glob:label,queries:['invoice','tax']}
];
function rpc(frames,grant=[label],connector=false){
 const focused=mode==='focused';
 const messages=frames.map(([method,params],idx)=>focused?JSON.stringify({method,params,grant,connector,workspace,project}):mcpBody(idx+1,method,params));
 const env={...clean,REL_AI_MCP_STATE_DIR:state};if(grant)Object.assign(env,{REL_AI_MCP_READ_WORKSPACE:workspace,REL_AI_MCP_READ_PATHS:JSON.stringify(grant)});
 const p=spawnSync(bin,focused?[]:['--stdio','--config',cfg],{cwd:project,env,encoding:'utf8',input:messages.join('\n')+'\n',timeout:14000,maxBuffer:1024*1024});
 assert.equal(p.status,0,p.error?.message||p.stderr);
 const wire=p.stdout.trim().split('\n').map(JSON.parse);assert.equal(wire.length,frames.length);
 if(!focused)wire.forEach((r,i)=>assert.equal(r.id,i+1));
 assert(!JSON.stringify(wire).includes('UNGRANTED_CONTENT_CANARY'));
 return wire;
}
const search=arguments_=>['tools/call',{name:'relai_search',arguments:arguments_}];
function result(r){
 assert.equal(r?.isError,false,JSON.stringify(r));assert(r.structuredContent);
 const {execution,timeline,executed,deadlineKind,terminationCertainty,...structuredContent}=r.structuredContent;
 return {content:r.content,structuredContent,isError:r.isError};
}
const denied=r=>{assert.equal(r.error?.code,-32602,JSON.stringify(r));assert(!r.result);};
let client,stockCount=0;
try {
 for(const d of [project,home,stockState,state])fs.mkdirSync(d,{mode:0o700});
 fs.mkdirSync(path.dirname(file),{mode:0o700});fs.writeFileSync(file,base,{mode:0o600});
 fs.writeFileSync(cfg,config(state),{mode:0o600});fs.writeFileSync(stockCfg,config(stockState),{mode:0o600});
 const output=[];
 for(const gitMode of [false,true]){
  if(gitMode)assert.equal(git(['-C',project,'init','-q']).status,0);
  client=startMcpClient({root:prepared,configPath:stockCfg,env:{...clear,...clean,REL_AI_MCP_STATE_DIR:stockState},timeoutMs:20000});
  let id=1;client.initialize(id);await client.waitFor(id);
  const set=[];
  for(const a of [...focusedCases,...prior]){
   client.call(++id,'relai_search',a);
   set.push(result((await client.waitFor(id)).result));
   stockCount++;
  }
  await client.close();client=null;
  if(gitMode)assert.deepEqual(set,output);else output.push(...set);
 }
 assert.deepEqual(output[0],output[1]);assert.equal(output[0].structuredContent.autoTier,'focused');
 assert.equal(output[0].structuredContent.matchCount,2);assert.equal(output[0].structuredContent.files[0].path,label);
 assert.equal(output[4].structuredContent.autoTier,'empty');assert.equal(output[4].structuredContent.effectiveMode,'compact');
 assert.equal(output[6].structuredContent.matchCount,20);assert.equal(output[6].structuredContent.returnedRangeCount,4);
 const ung=path.join(project,'docs/ungranted.txt');fs.writeFileSync(ung,'invoice UNGRANTED_CONTENT_CANARY\n');
 const tracked=[file,ung,cfg,stockCfg];const old=tracked.map(sha);
 const observations=rpc(focusedCases.map(search));
 let hits=0;
 for(const [idx,w] of observations.entries()){
  if(mode==='control'){denied(w);}else{assert.deepEqual(result(w.result),output[idx]);hits++;}
 }
 const existing=rpc(prior.map(search)).map(w=>result(w.result));
 // Compact responses continue to report restricted-grant coverage, not the unrestricted stock coverage.
 const compactFields=['matches','pattern','glob','matchCount','truncated'];
 compactFields.forEach(f=>assert.deepEqual(existing[0].structuredContent[f],output[7].structuredContent[f]));
 assert.deepEqual(existing[1],output[8]);assert.deepEqual(existing[2],output[9]);
 const listing=rpc([['tools/list',{}]])[0].result.tools.find(t=>t.name==='relai_search');
 const validate=new Ajv({strict:false}).compile(listing.inputSchema);
 assert(prior.every(a=>validate(a)));
 assert(focusedCases.every(a=>validate(a)===(mode!=='control')));
 const wrong=[
  {...args,glob:'docs/ungranted.txt'},{...args,glob:'docs/**'},{...args,glob:'docs'},{...args,glob:'docs/INVOICE.txt'},
  {...args,glob:'./docs/invoice.txt'},{...args,glob:null},{...args,glob:22},{...args,workspace:'other'},{...args,fixed:false},
  {...args,pattern:'雪'},{...args,pattern:'foo\nbar'},{...args,groupByFile:true},{...args,contextBefore:1},
  {...args,mode:'auto',ignoreCase:true},{...args,mode:'auto',groupByFile:false},{...args,root:'.'},
  {...args,mode:'auto',queries:['invoice']},{...args,mode:'auto',pattern:'too many'},{...args,maxResults:1}
 ];
 rpc(wrong.map(search)).forEach(denied);
 let connectorRefusal=false;
 if(mode==='focused'){
  denied(rpc([search(args)],[label],true)[0]);connectorRefusal=true;
  const ctool=rpc([['tools/list',{}]],[label],true)[0].result.tools[0];
  assert.deepEqual(ctool.inputSchema.properties.mode.enum,['compact']);
 }
 assert.deepEqual(tracked.map(sha),old);assert.equal(sha(bin),binHash);
 console.log(JSON.stringify({mode,stockTag:stockSha,candidateSha256:binHash,liveTaggedStdioCases:stockCount,gitAndNonGitAgree:true,
  newlyMatched:hits,oldP27Refusals:mode==='control'?observations.length:0,olderSearchControls:3,explicitInvalidOrOutOfScopeRefusals:wrong.length,
  advertisedSchemaChecked:true,connectorRefusalFocusedSourceOnly:connectorRefusal,fixtureAndBinaryUnchanged:true,
  scope:'sole existing eligible ordinary file; empty or focused 1–20 fully observed ASCII literal matches; no additional grant or HTTP branch',
  excludedFields:'stock runtime/metrics fields execution, timeline, executed, deadlineKind, terminationCertainty; compact prior compared stable match fields'}));
} finally {await client?.close();fs.rmSync(temp,{recursive:true,force:true});}
