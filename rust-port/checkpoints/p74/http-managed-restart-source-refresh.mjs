/** A managed restart keeps exact path scope while Search and Read observe source changed offline. */
import assert from 'node:assert/strict';
import {createHash,randomBytes} from 'node:crypto';
import {once} from 'node:events';
import {spawn,spawnSync} from 'node:child_process';
import {mkdtempSync,mkdirSync,readFileSync,realpathSync,renameSync,rmSync,writeFileSync} from 'node:fs';
import {request} from 'node:http';
import {tmpdir} from 'node:os';
import {dirname,join,resolve} from 'node:path';
import {createInterface} from 'node:readline';
import {fileURLToPath,pathToFileURL} from 'node:url';
import {parseArgs} from 'node:util';

const d=dirname(fileURLToPath(import.meta.url));
const p=resolve(d,'..');
const migration=resolve(p,'../relai-rust-migration');
const cli=parseArgs({options:{tag:{type:'string'},stock:{type:'string'},node:{type:'string'},
 service:{type:'string'},sha256:{type:'string'},assets:{type:'string'}}}).values;
const tag=resolve(cli.tag||join(migration,'baseline-1.3.0'));
const stock=resolve(cli.stock||join(migration,'baseline-run'));
const service=resolve(cli.service||join(p,'p73-linked/relai-service'));
const assets=resolve(cli.assets||join(p,'witness-p27/payload/usr/share/rel-ai-mcp/public'));
const expected=cli.sha256||readFileSync(join(p,'p73-linked/SERVICE.sha256'),'utf8').trim();
if(cli.node)assert.equal(realpathSync(cli.node),realpathSync(process.execPath));
assert.equal(process.version,'v26.8.2');
const commit='d3fe775b8f61d858c6e205fba970bc4a21f43376';
const bytesSha=bytes=>createHash('sha256').update(bytes).digest('hex');
const sha=p=>bytesSha(readFileSync(p));
assert.equal(sha(service),expected);
assert.equal(spawnSync('/usr/bin/git',['-C',tag,'rev-parse','HEAD'],{encoding:'utf8'}).stdout.trim(),commit);
for(const f of ['bin/rel-ai-mcp-http.js','src/http/routes.ts','src/http/mcpTransport.ts','src/httpServer.ts','src/mcpServer.ts',
 'src/mcp/toolInvocation.js','src/tools/schema.ts','src/tools/connector.js','src/tools/connectorHelpers.js',
 'src/tools/compactResult.js','src/localRepoBridge.ts','src/bridge/search.js',
 'src/bridge/filesystemSearchCollectorWorker.js','src/safety.js','package-lock.json','test/helpers/http-test-server.mjs']){
 const original=spawnSync('/usr/bin/git',['-C',tag,'show','HEAD:'+f]);
 assert.equal(original.status,0,f);
 assert.deepEqual(original.stdout,readFileSync(join(stock,f)),f);
}
const {startHttpTestServer,stopHttpTestServer}=await import(pathToFileURL(join(stock,'test/helpers/http-test-server.mjs')));
const dir=mkdtempSync(join(tmpdir(),'relai-http-offline-source-refresh-'));
let rust=null, released=null;
const token=()=>randomBytes(32).toString('hex');
const proto='2026-07-28';
const alias='search-read-crlf-fixture';
const target='notes/plan.txt', stable='notes/stable.txt', hidden='notes/ungranted.txt';
const oldLiteral='Review café [phase one]';
const newLiteral='Review café [phase two]';
const before=Buffer.from('Title\r\n'+oldLiteral+'\r\n');
const after=Buffer.from('Title\r\nMoved down\r\n'+newLiteral+'\r\n');
const granted={[target]:before,[stable]:'A separate ordinary grant.\n'};
assert.notEqual(bytesSha(before),bytesSha(after));
function fixture(mode,entries){
 const home=join(dir,mode);
 const state=join(home,'state');
 const data=join(home,'workspace');
 for(const x of [home,state,data])mkdirSync(x,{mode:0o700});
 const files={};
 for(const [label,bytes] of Object.entries(entries)){
  const file=join(data,label);
  mkdirSync(dirname(file),{recursive:true,mode:0o700});
  writeFileSync(file,bytes,{mode:0o600});
  files[file]=sha(file);
 }
 const config=join(home,'config.json');
 writeFileSync(config,JSON.stringify({version:7,stateDir:state,workspaces:{[alias]:{path:data}},
    telemetry:{diagnosticsEnabled:false,usageReportingEnabled:false,endpoint:''}})+'\n',{mode:0o600});
 const env={HOME:home,TMPDIR:dir,PATH:'/usr/bin:/bin',LC_ALL:'C',
   REL_AI_MCP_DISABLE_UPDATE_CHECK:'1',REL_AI_MCP_ISOLATED:'1',REL_AI_REDUCED_BACKGROUND_WORK:'1'};
 return {home,state,data,config,files,env};
}
async function launch(profile,bearer,grant){
 const args=['--public',assets,'--port','0','--managed','--mcp-config',profile.config];
 const env={...profile.env,REL_AI_MCP_TOKEN:bearer,REL_AI_MCP_READ_WORKSPACE:alias,
     REL_AI_MCP_READ_PATHS:JSON.stringify(grant)};
 const p=spawn(service,args,{env,cwd:profile.home,stdio:['pipe','pipe','pipe']});
 rust=p;
 const reader=createInterface({input:p.stdout});
 const [line]=await Promise.race([once(reader,'line'),once(p,'exit').then(()=>{throw Error('backend exited before ready')}),
    new Promise((_,reject)=>setTimeout(()=>reject(Error('readiness timeout')),10000).unref())]);
 reader.close();
 const parsed=JSON.parse(line);
 assert(Number.isInteger(parsed.port)&&parsed.port>0);
 return 'http://127.0.0.1:'+parsed.port;
}
function call(base,bearer,name,args,identifier){
 const body=Buffer.from(JSON.stringify({jsonrpc:'2.0',id:identifier,method:'tools/call',params:{
  name,
  arguments:{workspace:alias,...args},
  _meta:{
   'io.modelcontextprotocol/protocolVersion':proto,
   'io.modelcontextprotocol/clientInfo':{name:'isolated-read-fixture',version:'1'},
   'io.modelcontextprotocol/clientCapabilities':{}
  }
 }}));
 const dest=new URL(base+'/mcp');assert.equal(dest.hostname,'127.0.0.1');
 return new Promise((resolve,reject)=>{
  const chunks=[];
  let size=0,closed=false,drained=false,response=null;
  const req=request(dest,{method:'POST',agent:false,headers:{
    Authorization:'Bearer '+bearer,'content-type':'application/json',
    accept:'application/json, text/event-stream','mcp-protocol-version':proto,
    'mcp-method':'tools/call','mcp-name':name,connection:'close',
    'accept-encoding':'identity','content-length':String(body.length)}},res=>{
      response=res;
      res.on('error',fail);
      res.on('data',bytes=>{
       size+=bytes.length;
       if(size>128*1024){req.destroy(Error('fixture reply over limit'));return;}
       chunks.push(bytes);
      });
      res.once('end',()=>{drained=true;finish();});
  });
  const expire=setTimeout(()=>req.destroy(Error('fixture transport timeout')),8000);
  req.on('error',fail);
  req.once('socket',s=>s.once('close',(failed)=>{
   if(failed){fail(Error('fixture socket did not close normally'));return;}
   closed=true;finish();
  }));
  function fail(e){clearTimeout(expire);reject(e);}
  function finish(){
   if(!(closed&&drained))return;
   clearTimeout(expire);
   try{
    assert.equal(response.statusCode,200);
    assert.equal(response.complete,true);
    assert.match(response.headers['content-type'],/^application\/json(?:;|$)/);
    assert.equal(response.headers['set-cookie'],undefined);
    const payload=JSON.parse(Buffer.concat(chunks).toString('utf8'));
    assert.equal(payload.jsonrpc,'2.0');
    assert.equal(payload.id,identifier);
    assert.equal(payload.result.isError,false);
    resolve(payload.result);
   }catch(error){reject(error);}
  }
  req.end(body);
 });
}
function checks(result){
 const out=result.structuredContent;
 assert.equal(out.ok,true);
 assert.equal(out.workspace,alias);
 return out;
}
function select(out,previousLabel){
 assert.deepEqual(out.files,[target,stable]);assert.equal(out.fileCount,2);assert.equal(out.truncated,false);
 return out.files.find(label=>label===(previousLabel??target));
}
async function readPhase(base,bearer,role,visited=null){
 const inventory=checks(await call(base,bearer,'relai_snapshot',{includeFiles:true},role+'-inventory'));
 const changed=visited!==null;
 const path=select(inventory,visited?.path);
 if(role.startsWith('candidate')){
   assert.equal(inventory.coverage,'explicitFileGrant');assert.equal(inventory.grantedFiles,2);
 }
 if(changed){
   const noHit=checks(await call(base,bearer,'relai_search',{action:'text',mode:'compact',fixed:true,
     pattern:visited.content.slice(0,-2),glob:path,maxResults:5},role+'-old-literal'));
   assert.equal(noHit.matchCount,0);assert.equal(noHit.truncated,false);assert.deepEqual(noHit.matches??[],[]);
 }
 const literal=changed?newLiteral:oldLiteral,where=changed?3:2,bytes=changed?after:before;
 const found=checks(await call(base,bearer,'relai_search',{action:'text',mode:'compact',fixed:true,pattern:literal,
    glob:path,maxResults:5},role+'-current-search'));
 assert.deepEqual(found.matches,[{path,line:where,text:literal}]);
 assert.equal(found.matchCount,1);assert.equal(found.truncated,false);
 const [hit]=found.matches;
 const read=checks(await call(base,bearer,'relai_read',{paths:[hit.path],startLine:hit.line,endLine:hit.line,
   maxBytes:1000,guidanceMode:'none'},role+'-current-read'));
 assert.equal(read.returnedCount,1);
 const [item]=read.items;
 assert.equal(item.path,path);assert.equal(item.content,literal+'\r\n');assert.equal(item.sha256,bytesSha(bytes));
 assert.equal(item.bytes,bytes.length);assert.equal(item.returnedBytes,Buffer.byteLength(item.content));
 assert.equal(item.lineRange.startLine,where);assert.equal(item.lineRange.endLine,where);
 assert.equal(item.truncated,false);assert(!JSON.stringify([inventory,found,read]).includes(hidden));
 return Object.fromEntries(['path','content','bytes','sha256','returnedBytes','lineRange','truncated'].map(key=>[key,item[key]]));
}
function revise(profile,path){
 const stage=join(profile.home,'replacement.txt');
 writeFileSync(stage,after,{mode:0o600,flag:'wx'});renameSync(stage,join(profile.data,path));
}
async function launchTagged(profile,bearer){
 const clean={...Object.fromEntries(Object.keys(process.env).map(key=>[key,undefined])),...profile.env};
 released=await startHttpTestServer({root:stock,configPath:profile.config,stateDir:profile.state,token:bearer,env:clean});
 return released.base;
}
async function stopRust(){
 const closed=once(rust,'exit');rust.stdin.end();assert.deepEqual(await closed,[0,null]);rust=null;
}
async function stopTagged(){
 await stopHttpTestServer(released.child);released=null;
}
try{
 const tagged=fixture('tagged',granted);
 const scoped=fixture('candidate',{...granted,[hidden]:before});
 const profiles=[tagged,scoped],configs=profiles.map(profile=>sha(profile.config));
 const oldTokens=[token(),token()];
 const oldBases=await Promise.all([launchTagged(tagged,oldTokens[0]),launch(scoped,oldTokens[1],Object.keys(granted))]);
 const oldReads=await Promise.all([readPhase(oldBases[0],oldTokens[0],'tagged-before'),readPhase(oldBases[1],oldTokens[1],'candidate-before')]);
 assert.deepEqual(...oldReads);
 await Promise.all([stopTagged(),stopRust()]);
 for(let i=0;i<profiles.length;i++)revise(profiles[i],oldReads[i].path);
 const newTokens=[token(),token()];
 const newBases=await Promise.all([launchTagged(tagged,newTokens[0]),launch(scoped,newTokens[1],Object.keys(granted))]);
 const newReads=await Promise.all([readPhase(newBases[0],newTokens[0],'tagged-after',oldReads[0]),
   readPhase(newBases[1],newTokens[1],'candidate-after',oldReads[1])]);
 assert.deepEqual(...newReads);assert.notEqual(oldReads[1].sha256,newReads[1].sha256);
 await Promise.all([stopTagged(),stopRust()]);
 assert.deepEqual(profiles.map(profile=>sha(profile.config)),configs);
 for(const profile of profiles){
   assert.equal(sha(join(profile.data,target)),bytesSha(after));assert.equal(sha(join(profile.data,stable)),profile.files[join(profile.data,stable)]);
 }
 assert.equal(sha(join(scoped.data,hidden)),scoped.files[join(scoped.data,hidden)]);
 assert.equal(sha(service),expected);
 console.log(JSON.stringify({tag:commit,serviceSha256:expected,positiveAuthenticatedModernHttpCalls:14,managedRestarts:1,
  sameProfileConfigAndExactGrants:true,sourceEditedOnlyWhileStopped:true,staleLiteralNowHasNoHits:true,
  exactReadPathRetained:true,hitMovedFrom:oldReads[1].lineRange.startLine,hitMovedTo:newReads[1].lineRange.startLine,
  beforeSha256:oldReads[1].sha256,afterSha256:newReads[1].sha256,exactBytesAfterRestart:newReads[1].returnedBytes,
  ungrantedPeerExcluded:true,sourceChange:false},null,2));
}finally{
 if(rust&&rust.exitCode===null&&rust.signalCode===null){
  const done=once(rust,'exit');rust.kill('SIGTERM');await Promise.race([done,new Promise(r=>setTimeout(r,1500))]);
 }
 if(released)await stopHttpTestServer(released.child);
 rmSync(dir,{recursive:true,force:true});
}
