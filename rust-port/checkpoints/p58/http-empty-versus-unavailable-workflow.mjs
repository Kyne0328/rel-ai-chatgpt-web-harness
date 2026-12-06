/** Live managed HTTP Read→Snapshot→Search distinguishes empty from unavailable. */
import assert from 'node:assert/strict';
import {createHash,randomBytes} from 'node:crypto';
import {once} from 'node:events';
import {spawn,spawnSync} from 'node:child_process';
import {mkdtempSync,mkdirSync,readFileSync,realpathSync,rmSync,writeFileSync} from 'node:fs';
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
const service=resolve(cli.service||join(p,'p57-linked/relai-service'));
const assets=resolve(cli.assets||join(p,'witness-p27/payload/usr/share/rel-ai-mcp/public'));
const expected=cli.sha256||readFileSync(join(p,'p57-linked/SERVICE.sha256'),'utf8').trim();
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
const dir=mkdtempSync(join(tmpdir(),'relai-p58-http-empty-v-unavailable-'));
let rust=null, released=null;
const token=()=>randomBytes(32).toString('hex');
const proto='2026-07-28';
const alias='mixed-grant-fixture';
const empty='notes/empty.txt',live='notes/live.txt',missing='notes/not-here.txt',hidden='notes/not-granted.txt';
const pattern='review café [literal]';
const text='exact '+pattern+' marker';
const source=Buffer.from('first\r\n'+text+'\r\nlast\r\n','utf8');
const granted={[empty]:Buffer.alloc(0),[live]:source};
const expectedPaths=[empty,missing,live];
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
async function chain(base,bearer,role){
 const read=checks(await call(base,bearer,'relai_read',{
   paths:expectedPaths,maxBytes:1000,guidanceMode:'none'
 },role+'-read'));
 const [zero,item]=read.items;
 assert.equal(read.requestedCount,3);assert.equal(read.returnedCount,2);
 assert.deepEqual(read.items.map(row=>row.path),[empty,live]);
 assert.equal(zero.type,'file');assert.equal(zero.path,empty);assert.equal(zero.content,'');
 assert.equal(zero.bytes,0);assert.equal(zero.returnedBytes,0);assert.equal(zero.truncated,false);
 assert.equal(zero.sha256,bytesSha(Buffer.alloc(0)));
 assert.equal(item.path,live);assert.equal(item.sha256,bytesSha(source));
 assert.deepEqual(Buffer.from(item.content,'utf8'),source);
 assert.deepEqual(read.skipped.map(row=>row.path),[missing]);
 assert.equal(typeof read.skipped[0].reason,'string');
 const inventory=checks(await call(base,bearer,'relai_snapshot',{includeFiles:true},role+'-snapshot'));
 assert.deepEqual(inventory.files,read.items.map(row=>row.path));
 assert.equal(inventory.fileCount,2);assert.equal(inventory.returnedFileCount,2);
 assert.equal(inventory.omittedFiles,0);assert.equal(inventory.skippedCount,0);assert.equal(inventory.truncated,false);
 assert(!JSON.stringify(inventory).includes(missing));assert(!JSON.stringify(inventory).includes(hidden));
 const fromRead=/exact (.*) marker\r\n/.exec(item.content)[1];
 const selected=inventory.files.find(label=>label===item.path);
 assert.equal(fromRead,pattern);assert.equal(selected,live);
 const scoped=await call(base,bearer,'relai_search',{action:'text',mode:'compact',fixed:true,pattern:fromRead,
   glob:selected,maxResults:5},role+'-selected-search');
 const exact=checks(scoped);
 assert.deepEqual(exact.matches,[{path:selected,line:2,text}]);assert.equal(exact.truncated,false);
 const emptySearch=checks(await call(base,bearer,'relai_search',{action:'text',mode:'compact',fixed:true,pattern:fromRead,
   glob:inventory.files.find(label=>label===zero.path),maxResults:5},role+'-empty-search'));
 assert.equal(emptySearch.matchCount,0);assert.equal(emptySearch.truncated,false);
 const broad=checks(await call(base,bearer,'relai_search',{action:'text',mode:'compact',fixed:true,pattern:fromRead,maxResults:5},
   role+'-available-grant-search'));
 assert.deepEqual(broad.matches,exact.matches);
 if(role==='candidate'){
   assert.equal(read.skipped[0].reason,'unavailable');
   assert.equal(inventory.coverage,'explicitFileGrant');assert.equal(inventory.checkedFiles,3);
   assert.equal(inventory.unavailableFiles,1);assert.equal(inventory.omittedGrantedPaths,0);
   assert.equal(exact.scannedFiles,1);assert.equal(exact.unavailableFiles,0);
   assert.equal(emptySearch.scannedFiles,1);assert.equal(emptySearch.unavailableFiles,0);
   assert.deepEqual(emptySearch.matches,[]);
   assert.equal(broad.scannedFiles,2);assert.equal(broad.unavailableFiles,1);
   assert.equal(broad.unsearchedGrantedFiles,0);assert.equal(broad.truncated,true);
 }else{
   assert(!Object.hasOwn(inventory,'unavailableFiles'));
   assert(!Object.hasOwn(emptySearch,'matches'));
   assert.equal(broad.truncated,false);
 }
 return {read,zero,item,inventory,scoped,exact,emptySearch,broad};
}
try{
 const tagged=fixture('tagged',granted);const taggedBearer=token();const taggedConfig=sha(tagged.config);
 const clean={...Object.fromEntries(Object.keys(process.env).map(key=>[key,undefined])),...tagged.env};
 released=await startHttpTestServer({root:stock,configPath:tagged.config,stateDir:tagged.state,token:taggedBearer,env:clean});
 const scoped=fixture('candidate',{...granted,[hidden]:text+'\n'});const scopedBearer=token();const scopedConfig=sha(scoped.config);
 const base=await launch(scoped,scopedBearer,expectedPaths);
 const stockResult=await chain(released.base,taggedBearer,'tagged');
 const actual=await chain(base,scopedBearer,'candidate');
 for(const key of ['type','path','content','bytes','sha256','returnedBytes','truncated']){
   assert.deepEqual(actual.zero[key],stockResult.zero[key],key);
   assert.deepEqual(actual.item[key],stockResult.item[key],key);
 }
 assert.deepEqual(actual.scoped.content,stockResult.scoped.content);
 for(const marker of [scoped.data,hidden])assert(!JSON.stringify(actual).includes(marker));
 for(const profile of [tagged,scoped])for(const [file,original] of Object.entries(profile.files))assert.equal(sha(file),original);
 assert.equal(sha(tagged.config),taggedConfig);assert.equal(sha(scoped.config),scopedConfig);
 const closed=once(rust,'exit');rust.stdin.end();assert.deepEqual(await closed,[0,null]);
 assert.equal(sha(service),expected);
 console.log(JSON.stringify({tag:commit,serviceSha256:expected,transport:'ordinary authenticated localhost HTTP',
   successfulToolCalls:10,explicitGrantCount:3,zeroByteReadAndDigestVerified:true,
   selectedSearchHitUsesReturnedPathAndLiteral:true,emptyFileSearchCompleteNoHits:true,
   candidateSnapshotUnavailableFiles:actual.inventory.unavailableFiles,stockHasUnavailableGrantField:false,
   candidateBroadSearchTruncated:actual.broad.truncated,stockBroadSearchTruncated:stockResult.broad.truncated,
   missingGrantNoFalseEmpty:true,ungrantedSameLiteralExcluded:true,fixturesUnchanged:true,
   sourceChange:false},null,2));
}finally{
 if(rust&&rust.exitCode===null&&rust.signalCode===null){
  const done=once(rust,'exit');rust.kill('SIGTERM');await Promise.race([done,new Promise(r=>setTimeout(r,1500))]);
 }
 if(released)await stopHttpTestServer(released.child);
 rmSync(dir,{recursive:true,force:true});
}
