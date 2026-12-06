// Differential application stdio replay against pinned Rel.AI 1.3.0, offline and disposable.
import assert from 'node:assert/strict';
import fs from 'node:fs';import os from 'node:os';import path from 'node:path';
import {createHash} from 'node:crypto';import {spawnSync} from 'node:child_process';import {pathToFileURL} from 'node:url';
const [tag,prepared,bin,binHash,mode,...remaining]=process.argv.slice(2);
assert.equal(remaining.length,0);
assert(['control','focused','candidate'].includes(mode)&&[tag,prepared,bin].every(path.isAbsolute));
const hash=x=>createHash('sha256').update(x).digest('hex');
const sha=f=>hash(fs.readFileSync(f));
const tagSha='d3fe775b8f61d858c6e205fba970bc4a21f43376';
const gEnv={PATH:'/usr/bin:/bin',LC_ALL:'C',GIT_CONFIG_NOSYSTEM:'1',GIT_CONFIG_GLOBAL:'/dev/null',GIT_OPTIONAL_LOCKS:'0'};
const git=(args)=>spawnSync('/usr/bin/git',args,{env:gEnv,maxBuffer:20*1024*1024});
assert.equal(sha(process.execPath),'8a22a371fd85aecf5411636574309f6380fbc42694aaf0651a089a8ef9c44e52');
assert.equal(sha(bin),binHash);assert.match(binHash,/^[a-f0-9]{64}$/);
assert.equal(git(['-C',tag,'rev-parse','HEAD']).stdout.toString().trim(),tagSha);
assert.equal(git(['-C',tag,'status','--porcelain','--untracked-files=all']).stdout.toString().trim(),'');
for(const p of ['bin/rel-ai-mcp.js','package-lock.json','src/bridge/search.js','src/bridge/queryBatch.js',
 'src/bridge/searchPlanner.js','src/tools/actionRegistry.js','src/mcp/results.js','test/helpers/mcp-client.mjs','test/helpers/http-mcp.mjs']){
 const b=git(['-C',tag,'show',tagSha+':'+p]);assert.equal(b.status,0,p);assert.equal(hash(b.stdout),sha(path.join(prepared,p)),p);
}
const {startMcpClient}=await import(pathToFileURL(path.join(prepared,'test/helpers/mcp-client.mjs')));
const {mcpBody}=await import(pathToFileURL(path.join(prepared,'test/helpers/http-mcp.mjs')));
const {default:Ajv}=await import(pathToFileURL(path.join(prepared,'node_modules/ajv/lib/ajv.js')));
const temp=fs.mkdtempSync(path.join(os.tmpdir(),'relai-p29-batch-'));
const [home,project,oldState,newState]=['home','project','old','new'].map(p=>path.join(temp,p));
const workspace='inventory-batch',label='docs/stock notes.txt',filename=path.join(project,label);
const releaseOnly=path.join(temp,'release.json'),cfg=path.join(temp,'config.json');
const appEnv={...gEnv,HOME:home,TMPDIR:temp,XDG_CONFIG_HOME:home,XDG_STATE_HOME:home,REL_AI_MCP_DISABLE_UPDATE_CHECK:'1',
 REL_AI_MCP_ISOLATED:'1',REL_AI_REDUCED_BACKGROUND_WORK:'1'};
const clear=Object.fromEntries(Object.keys(process.env).map(k=>[k,undefined]));
const contents='Reserved beta\r\ncommon item\r\nBETA invoice\r\ncommon beta\r\nlot-11 remainder\r\nlast common';
const base={workspace,action:'text',mode:'compact',fixed:true,queries:['common','beta','common','absent']};
const cases=[
 base,{...base,ignoreCase:true,maxResults:3},{...base,queries:['absent','another']},
 {...base,queries:['common','beta','lot-11'],maxResults:2},{...base,queries:['lot-11'],maxResults:1},
 {...base,queries:['BETA','beta'],ignoreCase:false}
];
const request=args=>['tools/call',{name:'relai_search',arguments:args}];
function stable(r){
 assert.equal(r?.isError,false,JSON.stringify(r));assert(r.structuredContent);
 const {execution,timeline,executed,deadlineKind,terminationCertainty,...structuredContent}=r.structuredContent;
 return {isError:r.isError,content:r.content,structuredContent};
}
function rpc(frames,grant=[label],connector=false){
 const env={...appEnv,REL_AI_MCP_STATE_DIR:newState};if(grant)Object.assign(env,{REL_AI_MCP_READ_WORKSPACE:workspace,REL_AI_MCP_READ_PATHS:JSON.stringify(grant)});
 const focus=mode==='focused';
 const input=frames.map(([method,params],i)=>focus?JSON.stringify({method,params,grant,workspace,connector,project}):mcpBody(i+1,method,params)).join('\n')+'\n';
 const p=spawnSync(bin,focus?[]:['--stdio','--config',cfg],{env,cwd:project,input,timeout:15000,encoding:'utf8',maxBuffer:1024*1024});
 assert.equal(p.status,0,p.error?.message||p.stderr);
 assert(!p.stdout.includes('OUTSIDE_SINGLE_GRANT'));
 const replies=p.stdout.trim().split('\n').map(JSON.parse);
 assert.equal(replies.length,frames.length);if(!focus)replies.forEach((r,i)=>assert.equal(r.id,i+1));
 return replies;
}
const denied=r=>{assert(r.error&&[-32602,-32601].includes(r.error.code)&&!r.result,JSON.stringify(r));};
const config=stateDir=>JSON.stringify({version:7,stateDir,telemetry:{diagnosticsEnabled:false,usageReportingEnabled:false,endpoint:''},
 workspaces:{[workspace]:{path:project,commands:{},testCommands:{}}}});
let stock,stockCalls=0;
try {
 for(const dir of [home,project,oldState,newState])fs.mkdirSync(dir,{mode:0o700});
 fs.mkdirSync(path.dirname(filename),{mode:0o700});fs.writeFileSync(filename,contents,{mode:0o600});
 fs.writeFileSync(releaseOnly,config(oldState),{mode:0o600});fs.writeFileSync(cfg,config(newState),{mode:0o600});
 const explicit=cases.map(a=>({...a,glob:label}));
 const expected=[];
 for(const gitMode of [false,true]){
   if(gitMode)assert.equal(git(['-C',project,'init','-q']).status,0);
   stock=startMcpClient({root:prepared,configPath:releaseOnly,env:{...clear,...appEnv,REL_AI_MCP_STATE_DIR:oldState},timeoutMs:20000});
   let id=1;stock.initialize(id);await stock.waitFor(id);
   const group=[];
   for(const a of [...cases,...explicit]){
      stock.call(++id,'relai_search',a);group.push(stable((await stock.waitFor(id)).result));stockCalls++;
   }
   await stock.close();stock=null;
   if(gitMode)assert.deepEqual(group,expected);else expected.push(...group);
 }
 const third=path.join(project,'docs/outside.txt');fs.writeFileSync(third,'common beta OUTSIDE_SINGLE_GRANT');
 const retained=[filename,third,cfg,releaseOnly];const stamp=retained.map(sha);
 const outputs=rpc(cases.map(request));let matched=0;
 for(const [i,r] of outputs.entries()){
  if(mode==='control')denied(r);
  else{
    assert.deepEqual(stable(r.result),expected[i]);
    assert(r.result.structuredContent.results.every(v=>!Object.hasOwn(v,'glob')&&v.matches.every(m=>m.path===label)));
    assert.equal(r.result.structuredContent.returnedBytes,0);matched++;
  }
 }
 for(const [i,r] of rpc(explicit.map(request)).entries())assert.deepEqual(stable(r.result),expected[cases.length+i]);
 const listing=rpc([['tools/list',{}]])[0].result.tools.find(t=>t.name==='relai_search');
 assert(listing);const valid=new Ajv({strict:false}).compile(listing.inputSchema);
 assert(cases.every(c=>valid(c)===(mode!=='control')));assert(explicit.every(c=>valid(c)));
 const rejects=[
  {...base,glob:'docs/outside.txt'},{...base,glob:'docs'},{...base,glob:'docs/**'},{...base,glob:'*.txt'},
  {...base,glob:'docs/Stock notes.txt'},{...base,glob:null},{...base,glob:0},{...base,action:'semantic'},
  {...base,mode:'auto'},{...base,workspace:'other'},{...base,fixed:false},{...base,pattern:'common'},
  {...base,queries:[]},{...base,queries:[' ']},{...base,queries:'common'},{...base,queries:['ß'],ignoreCase:true}
 ];
 rpc(rejects.map(request)).forEach(denied);
 for(const grant of [['docs/NUL.txt'],['docs/otherwise-ordinary.txt.'],['docs/not-yet-created.txt'],['.env']]){
  denied(rpc([request(base)],grant)[0]);
 }
 if(mode==='focused') {denied(rpc([request(base)],[label],true)[0]);denied(rpc([request(base)],[],false)[0]);}
 else denied(rpc([request(base)],null)[0]);
 assert.deepEqual(stamp,retained.map(sha));assert.equal(sha(bin),binHash);
 console.log(JSON.stringify({mode,tagSha,binarySha256:binHash,stockCalls,gitAndNonGitAgree:true,untargetedExactMatches:matched,
  baselineGapRefusals:mode==='control'?outputs.length:0,previousExactGlobMatches:explicit.length,
  failClosedCases:rejects.length+5+(mode==='focused'?1:0),schemaChecked:true,fixtureAndExecutableUnchanged:true,
  focusedConnectorNoBatch:mode==='focused',scope:'one explicitly granted ordinary portable label; compact local stdio only; no project scan',
  timingFieldsExcluded:['execution','timeline','executed','deadlineKind','terminationCertainty']}));
} finally {await stock?.close();fs.rmSync(temp,{recursive:true,force:true});}
