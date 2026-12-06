import assert from 'node:assert/strict';
import crypto from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import {pathToFileURL} from 'node:url';
import {spawnSync} from 'node:child_process';

const [tag,prepared,bin,expected,mode='observe']=process.argv.slice(2);
assert(['observe','control','candidate'].includes(mode));
const stock='d3fe775b8f61d858c6e205fba970bc4a21f43376';
const clean={PATH:'/usr/bin:/bin',LC_ALL:'C',GIT_CONFIG_NOSYSTEM:'1',GIT_CONFIG_GLOBAL:'/dev/null',GIT_OPTIONAL_LOCKS:'0'};
const git=(...args)=>spawnSync('/usr/bin/git',['-C',tag,...args],{env:clean,maxBuffer:8*1024*1024});
const sha=x=>crypto.createHash('sha256').update(x).digest('hex');
assert.equal(git('rev-parse','HEAD').stdout.toString().trim(),stock);
assert.equal(git('status','--porcelain','--untracked-files=all').stdout.toString().trim(),'');
assert.equal(sha(fs.readFileSync(bin)),expected);
for(const file of ['package-lock.json','src/repository/intelligence/architecture.js','src/repository/intelligence/queryService.js','src/repository/intelligence/inspection.js','test/helpers/http-mcp.mjs','test/helpers/mcp-client.mjs','src/tools/actionRegistry.js','bin/rel-ai-mcp.js']){
  const tagged=git('show',stock+':'+file);
  assert.equal(tagged.status,0,file);assert.equal(sha(tagged.stdout),sha(fs.readFileSync(path.join(prepared,file))),file);
}
const imp=p=>import(pathToFileURL(path.join(prepared,p)).href);
const {mcpBody}=await imp('test/helpers/http-mcp.mjs');
const {startMcpClient}=await imp('test/helpers/mcp-client.mjs');
const root=fs.mkdtempSync(path.join(os.tmpdir(),'relai-grant-audit-'));
const workspace='audit-fixture';
const names=['Beta.js','alpha.js','z-util.js','z_util.js'];
const sources=['beta','alpha','zDash','zUnder'];
const files=Object.fromEntries(names.map((label,i)=>{
  const next=(i+1)%names.length;
  return ['src/'+label,`import { ${sources[next]} } from './${names[next]}';\nexport function ${sources[i]}() {\n}\n// INERT_COMMENT_CANARY\n`];
}));
const home=path.join(root,'home'),stockHome=path.join(root,'stock'),rustHome=path.join(root,'rust');
const guard=path.join(root,'deny-process-and-network.mjs');
const projection=r=>({
  types:r.relationshipTypes,
  hotspots:r.hotspots.map(h=>({path:h.path,language:h.language,test:h.test,incoming:h.incoming,outgoing:h.outgoing})),
});
const cleared=Object.fromEntries(Object.keys(process.env).map(k=>[k,undefined]));
let client;
function fixture(holder){
  const work=path.join(holder,'workspace'),state=path.join(holder,'state'),config=path.join(holder,'config.json');
  fs.mkdirSync(path.join(work,'src'),{recursive:true,mode:0o700});
  fs.mkdirSync(state,{mode:0o700});
  for(const [name,source] of Object.entries(files))fs.writeFileSync(path.join(work,name),source,{mode:0o600});
  fs.writeFileSync(config,JSON.stringify({version:7,stateDir:state,telemetry:{diagnosticsEnabled:false,usageReportingEnabled:false,endpoint:''},workspaces:{[workspace]:{path:work,commands:{},testCommands:{}}}}),{mode:0o600});
  return {work,state,config};
}
function manifest(fixture){
  const out=Object.fromEntries(Object.keys(files).map(name=>[name,sha(fs.readFileSync(path.join(fixture.work,name)))]));
  return {...out,config:sha(fs.readFileSync(fixture.config))};
}
const q={workspace,action:'audit',refresh:true,maxResults:20};
try{
  fs.mkdirSync(home,{mode:0o700});
  fs.writeFileSync(guard,`import cp from 'node:child_process';import net from 'node:net';import tls from 'node:tls';import http from 'node:http';import https from 'node:https';import dgram from 'node:dgram';import {syncBuiltinESMExports} from 'node:module';const deny=()=>{throw Object.assign(new Error('external effects disabled in fixture'),{code:'ENOENT'})};for(const id of ['spawn','spawnSync','exec','execSync','execFile','execFileSync','fork'])cp[id]=deny;net.Socket.prototype.connect=net.createConnection=net.connect=tls.connect=http.get=http.request=https.get=https.request=dgram.createSocket=globalThis.fetch=deny;syncBuiltinESMExports();`);
  const r=fixture(rustHome),s=fixture(stockHome);
  const priorRust=manifest(r),priorStock=manifest(s);
  const isolated={HOME:home,TMPDIR:root,XDG_CONFIG_HOME:home,XDG_STATE_HOME:home,LC_ALL:'C',PATH:'',REL_AI_MCP_ISOLATED:'1',REL_AI_MCP_DISABLE_UPDATE_CHECK:'1',REL_AI_REDUCED_BACKGROUND_WORK:'1'};
  client=startMcpClient({root:prepared,configPath:s.config,env:{...cleared,...isolated,REL_AI_MCP_STATE_DIR:s.state,NODE_OPTIONS:'--import='+guard},timeoutMs:15000});
  let id=1;client.initialize(id);await client.waitFor(id);
  client.call(++id,'relai_inspect',q);
  const packet=(await client.waitFor(id)).result;
  let body=packet?.structuredContent;
  if(body?.status==='running'){
    const operationId=body.operationId;
    assert.match(operationId,/^fallback_[0-9a-f-]+$/);
    for(let attempt=0;attempt<20;attempt++){
      client.call(++id,'relai_work',{workspace,action:'result',operationId,waitMs:500,maxResponseBytes:262144});
      const observation=(await client.waitFor(id)).result?.structuredContent?.backgroundOperation;
      if(observation?.status!=='running'){body=observation?.result;break;}
    }
  }
  assert.equal(body?.ok,true,JSON.stringify(body));
  await client.closeGracefully();client=null;
  const run=(arguments_,grants=Object.keys(files))=>{
    const env={...isolated,REL_AI_MCP_STATE_DIR:r.state};
    if(grants)Object.assign(env,{REL_AI_MCP_READ_WORKSPACE:workspace,REL_AI_MCP_READ_PATHS:JSON.stringify(grants)});
    const res=spawnSync(bin,['--stdio','--config',r.config],{encoding:'utf8',cwd:r.work,env,timeout:12000,maxBuffer:1024*1024,input:mcpBody(1,'tools/call',{name:'relai_inspect',arguments:arguments_})+'\n'});
    assert.equal(res.status,0,res.error?.message||res.stderr);
    assert(!res.stdout.includes('INERT_COMMENT_CANARY'));
    return JSON.parse(res.stdout.trim());
  }
  const ordinary=run(q).result?.structuredContent;
  assert(ordinary?.ok);
  const expectedPresentation=projection(body),candidate=projection(ordinary);
  const stockScores=body.hotspots.map(h=>[h.path,h.score,h.symbolCount,h.routeCount,h.testLinks]);
  const stockOrder=expectedPresentation.hotspots.map(h=>h.path);
  const selected=candidate.hotspots.map(h=>h.path);
  const preOrder=['src/Beta.js','src/alpha.js','src/z-util.js','src/z_util.js'];
  assert.equal(new Intl.Collator().resolvedOptions().locale,'en-US');
  assert.deepEqual(stockOrder,['src/alpha.js','src/Beta.js','src/z_util.js','src/z-util.js']);
  assert.equal(new Set(stockScores.map(row=>row[1])).size,1,'stock graph hotspot scores should tie');
  assert.deepEqual([...selected].sort(),[...stockOrder].sort(),'same known synthetic file labels');
  for(const label of stockOrder) {
    const stockRow=expectedPresentation.hotspots.find(h=>h.path===label);
    const row=candidate.hotspots.find(h=>h.path===label);
    assert.deepEqual([row.language,row.test],[stockRow.language,stockRow.test]);
    assert.deepEqual([row.incoming,row.outgoing],[1,1]);
    assert.deepEqual([stockRow.incoming,stockRow.outgoing],[2,2]);
  }
  assert.deepEqual(candidate.types,{IMPORTS:4},'keep native distinct-file-edge units');
  assert.deepEqual(expectedPresentation.types,{IMPORTS:8},'tag counts indexed relationships');
  assert.deepEqual(ordinary.summary,{analyzedFiles:4,edges:4,cycles:1,hotspots:4});
  assert.deepEqual(ordinary.cycles,[{modules:preOrder,size:4}]);
  assert.equal(ordinary.completeRepositoryEvidence,false);
  assert.equal(ordinary.sourceReturned,false);
  const short=run({...q,maxResults:2}).result?.structuredContent;
  const shortNames=short.hotspots.map(h=>h.path);
  assert.deepEqual([...shortNames].sort(),preOrder.slice(0,2).sort(),'exact prior capped members');
  const one=run({...q,maxResults:1}).result?.structuredContent;
  assert.deepEqual(one.hotspots.map(h=>h.path),[preOrder[0]]);
  const observedCap=run({...q,maxFiles:2}).result?.structuredContent;
  assert.deepEqual(observedCap.hotspots.map(h=>h.path),['src/alpha.js','src/Beta.js'],'not a collation tie; score still takes priority');
  assert.deepEqual(observedCap.summary,{analyzedFiles:2,edges:1,cycles:0,hotspots:2});
  assert.equal(observedCap.truncated,true);
  for(const [arguments_,grant] of [[{...q,refresh:false}],[{...q,workspace:'outside'}],
        [{...q,paths:['src/alpha.js']}],[q,null],[q,['src/Beta.js']]]){
    const refused=run(arguments_,grant);
    assert([-32601,-32602].includes(refused.error?.code) && !refused.result);
  }
  if(mode==='candidate'){
    assert.deepEqual(selected,stockOrder);assert.deepEqual(shortNames,stockOrder.slice(0,2));
  }else{
    assert.deepEqual(selected,preOrder);assert.deepEqual(shortNames,preOrder.slice(0,2));
  }
  assert.deepEqual(manifest(r),priorRust);assert.deepEqual(manifest(s),priorStock);
  console.log(JSON.stringify({stock,mode,candidateSha256:expected,stockOrder,selected,candidateCapped:shortNames,oneCap:one.hotspots[0].path,nativeEdges:4,tagIndexedEdges:8,ordinaryScopeRefusals:5,sameFixtureBytes:true}));
}finally{await client?.close();fs.rmSync(root,{recursive:true,force:true});}
