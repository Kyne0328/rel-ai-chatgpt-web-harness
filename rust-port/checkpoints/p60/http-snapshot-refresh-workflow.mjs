/** Managed HTTP Snapshot → Read → Search remains current across natural granted-file changes. */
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
const service=resolve(cli.service||join(p,'p59-linked/relai-service'));
const assets=resolve(cli.assets||join(p,'witness-p27/payload/usr/share/rel-ai-mcp/public'));
const expected=cli.sha256||readFileSync(join(p,'p59-linked/SERVICE.sha256'),'utf8').trim();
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
const dir=mkdtempSync(join(tmpdir(),'relai-http-snapshot-refresh-'));
let rust=null, released=null;
const token=()=>randomBytes(32).toString('hex');
const proto='2026-07-28';
const alias='snapshot-refresh-fixture';
const anchor='notes/anchor.txt', current='notes/changelog.txt', hidden='notes/not-granted.txt';
const oldMarker='old café [release]';
const newMarker='new café [release]';
const anchorSource='title\r\n# review: steady café [release]\r\n';
const oldSource='title\r\n# review: '+oldMarker+'\r\n';
const newSource='title\r\nmore context\r\n# review: '+newMarker+'\r\n';
const granted={[anchor]:anchorSource,[current]:oldSource};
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
async function chain(base,bearer,role,profile){
 const snapshot=async (paths,step)=>{
   const response=await call(base,bearer,'relai_snapshot',{includeFiles:true},role+'-'+step);
   const body=checks(response);
   assert.deepEqual(body.files,paths);assert.equal(body.fileCount,paths.length);
   assert.equal(body.returnedFileCount,paths.length);assert.equal(body.skippedCount,0);
   assert.equal(body.truncated,false);assert(!JSON.stringify(response).includes(hidden));
   if(role==='candidate'){
     assert.equal(body.coverage,'explicitFileGrant');assert.equal(body.grantedFiles,2);
     assert.equal(body.checkedFiles,2);assert.equal(body.unavailableFiles,2-paths.length);
   }
   return body.files;
 };
 const read=async (labels,step)=>{
   const r=checks(await call(base,bearer,'relai_read',{paths:labels,maxBytes:1000,guidanceMode:'none'},role+'-'+step));
   assert.equal(r.requestedCount,labels.length);return r;
 };
 const witness=async (item,expected,number,step)=>{
   assert.equal(item.content,expected);assert.equal(item.bytes,Buffer.byteLength(expected));assert.equal(item.returnedBytes,item.bytes);assert.equal(item.truncated,false);assert.equal(item.sha256,bytesSha(Buffer.from(expected)));
   const pattern=/^# review: ([^\r\n]+)/m.exec(item.content)[1];
   const reply=await call(base,bearer,'relai_search',{action:'text',mode:'compact',fixed:true,pattern,glob:item.path,maxResults:5},role+'-'+step);
   const hit=checks(reply);assert.deepEqual(hit.matches,[{path:item.path,line:number,text:'# review: '+pattern}]);assert.equal(hit.truncated,false);
   if(role==='candidate'){assert.equal(hit.scannedFiles,1);assert.equal(hit.unavailableFiles,0);}
   return {path:item.path,sha:item.sha256,hits:hit.matches,searchText:reply.content};
 };
 const initial=await snapshot([anchor,current],'snapshot-old');
 const before=await read([initial[1]],'read-old');assert.equal(before.returnedCount,1);
 const old=await witness(before.items[0],oldSource,2,'search-old');
 const exactFile=join(profile.data,initial[1]);
 const archived=join(profile.home,'original.txt');
 renameSync(exactFile,archived);assert.equal(sha(archived),old.sha);
 const absent=await snapshot([anchor],'snapshot-absent');
 const during=await read([initial[1],absent[0]],'read-absent');
 assert.equal(during.returnedCount,1);assert.deepEqual(during.items.map(row=>row.path),absent);
 assert.deepEqual(during.skipped.map(row=>row.path),[initial[1]]);
 if(role==='candidate')assert.equal(during.skipped[0].reason,'unavailable');
 const still=await witness(during.items[0],anchorSource,2,'search-survivor');
 // Restore with new ordinary bytes under the identical existing grant.
 writeFileSync(exactFile,newSource,{mode:0o600,flag:'wx'});
 const refreshed=await snapshot([anchor,current],'snapshot-new');
 const after=await read([refreshed[1]],'read-new');assert.equal(after.returnedCount,1);
 const fresh=await witness(after.items[0],newSource,3,'search-new');
 assert.notEqual(old.sha,fresh.sha);assert.equal(sha(exactFile),fresh.sha);
 const previousPattern=old.hits[0].text.slice('# review: '.length);
 const unchangedGrant=checks(await call(base,bearer,'relai_search',{action:'text',mode:'compact',fixed:true,
   pattern:previousPattern,glob:refreshed[1],maxResults:5},role+'-search-obsolete'));
 assert.equal(unchangedGrant.matchCount,0);assert.equal(unchangedGrant.truncated,false);
 assert.deepEqual(unchangedGrant.matches??[],[]);
 if(role==='candidate')assert.equal(unchangedGrant.scannedFiles,1);
 assert.equal(sha(archived),old.sha);assert.equal(sha(join(profile.data,anchor)),profile.files[join(profile.data,anchor)]);
 return {old,still,fresh};
}
try{
 const tagged=fixture('tagged',granted);const taggedBearer=token();const taggedConfig=sha(tagged.config);
 const clean={...Object.fromEntries(Object.keys(process.env).map(key=>[key,undefined])),...tagged.env};
 released=await startHttpTestServer({root:stock,configPath:tagged.config,stateDir:tagged.state,token:taggedBearer,env:clean});
 const scoped=fixture('candidate',{...granted,[hidden]:oldSource+newSource});const scopedBearer=token();const scopedConfig=sha(scoped.config);
 const base=await launch(scoped,scopedBearer,Object.keys(granted));
 const ref=await chain(released.base,taggedBearer,'tagged',tagged), actual=await chain(base,scopedBearer,'candidate',scoped);
 assert.deepEqual(actual,ref);
 assert.equal(sha(join(scoped.data,hidden)),scoped.files[join(scoped.data,hidden)]);
 assert.equal(sha(tagged.config),taggedConfig);assert.equal(sha(scoped.config),scopedConfig);
 const closed=once(rust,'exit');rust.stdin.end();assert.deepEqual(await closed,[0,null]);assert.equal(sha(service),expected);
 console.log(JSON.stringify({tag:commit,serviceSha256:expected,transport:'ordinary authenticated localhost HTTP',successfulToolCalls:20,
  inventoryCounts:[2,1,2],candidateUnavailableCounts:[0,1,0],staleLabelReadSkipVerified:true,
  survivingPathReadAndSearchVerified:true,matchedLines:[actual.old.hits[0].line,actual.still.hits[0].line,actual.fresh.hits[0].line],
  oldLiteralNoLongerFoundAfterRefresh:true,before:actual.old.sha,after:actual.fresh.sha,ungrantedSameLiteralUnchangedAndExcluded:true,
  sameManagedProcessAndGrantThroughout:true,sourceChange:false},null,2));
}finally{
 if(rust&&rust.exitCode===null&&rust.signalCode===null){
  const done=once(rust,'exit');rust.kill('SIGTERM');await Promise.race([done,new Promise(r=>setTimeout(r,1500))]);
 }
 if(released)await stopHttpTestServer(released.child);
 rmSync(dir,{recursive:true,force:true});
}
