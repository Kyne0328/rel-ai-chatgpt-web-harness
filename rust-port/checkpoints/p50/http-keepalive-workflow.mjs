/** Live HTTP/1.1 Snapshot, Read, Search on one ordered keep-alive socket per role. */
import assert from 'node:assert/strict';
import {createHash,randomBytes} from 'node:crypto';
import {once} from 'node:events';
import {spawn,spawnSync} from 'node:child_process';
import {mkdtempSync,mkdirSync,readFileSync,realpathSync,rmSync,writeFileSync} from 'node:fs';
import {Agent,request} from 'node:http';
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
const service=resolve(cli.service||join(p,'p49-linked/relai-service'));
const assets=resolve(cli.assets||join(p,'witness-p27/payload/usr/share/rel-ai-mcp/public'));
const expected=cli.sha256||readFileSync(join(p,'p49-linked/SERVICE.sha256'),'utf8').trim();
if(cli.node)assert.equal(realpathSync(cli.node),realpathSync(process.execPath));
assert.equal(process.version,'v26.8.2');
const commit='d3fe775b8f61d858c6e205fba970bc4a21f43376';
const bytesSha=bytes=>createHash('sha256').update(bytes).digest('hex');
const sha=p=>bytesSha(readFileSync(p));
assert.equal(sha(service),expected);
assert.equal(spawnSync('/usr/bin/git',['-C',tag,'rev-parse','HEAD'],{encoding:'utf8'}).stdout.trim(),commit);
for(const f of ['bin/rel-ai-mcp-http.js','src/http/routes.ts','src/http/io.ts','src/http/mcpTransport.ts','src/httpServer.ts','src/mcpServer.ts',
 'src/mcp/toolInvocation.js','src/tools/schema.ts','src/tools/connector.js','src/tools/connectorHelpers.js',
 'src/tools/compactResult.js','src/localRepoBridge.ts','src/bridge/search.js',
 'src/bridge/filesystemSearchCollectorWorker.js','src/safety.js','package-lock.json','test/helpers/http-test-server.mjs']){
 const original=spawnSync('/usr/bin/git',['-C',tag,'show','HEAD:'+f]);
 assert.equal(original.status,0,f);
 assert.deepEqual(original.stdout,readFileSync(join(stock,f)),f);
}
const {startHttpTestServer,stopHttpTestServer}=await import(pathToFileURL(join(stock,'test/helpers/http-test-server.mjs')));
const dir=mkdtempSync(join(tmpdir(),'relai-p50-http-keepalive-'));
let rust=null, released=null;
const token=()=>randomBytes(32).toString('hex');
const proto='2026-07-28';
const alias='keepalive-workflow-fixture';
const selected='notes/guide.txt';
const peer='notes/other.txt';
const observedLine='review café 雪 [literal]';
const granted={[selected]:'guide introduction\r\n'+observedLine+'\r\nguide ending\r\n',
 [peer]:'other granted preface\n'+observedLine+'\n'};
const expectedBytes=Buffer.from(observedLine+'\r\n','utf8');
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
function call(base,bearer,trace,name,args,identifier,final=false){
 const body=Buffer.from(JSON.stringify({jsonrpc:'2.0',id:identifier,method:'tools/call',params:{
  name,arguments:{workspace:alias,...args},_meta:{
   'io.modelcontextprotocol/protocolVersion':proto,
   'io.modelcontextprotocol/clientInfo':{name:'isolated-ordered-workflow',version:'1'},
   'io.modelcontextprotocol/clientCapabilities':{}
  }
 }}));
 const dest=new URL(base+'/mcp');assert.equal(dest.hostname,'127.0.0.1');
 return new Promise((resolve,reject)=>{
  const chunks=[];
  let bytes=0,socket;
  const req=request(dest,{method:'POST',agent:trace.agent,headers:{
    Authorization:'Bearer '+bearer,'content-type':'application/json',accept:'application/json, text/event-stream',
    'mcp-protocol-version':proto,'mcp-method':'tools/call','mcp-name':name,
    connection:final?'close':'keep-alive','accept-encoding':'identity','content-length':String(body.length)
  }},res=>{
   res.once('error',fail);
   res.on('data',chunk=>{
    bytes+=chunk.length;
    if(bytes>128*1024){req.destroy(Error('fixture reply over limit'));return;}
    chunks.push(chunk);
   });
   res.once('end',()=>{
    clearTimeout(timer);
    try{
     assert(socket&&socket===trace.socket,'request did not use the original socket');
     assert.equal(req.reusedSocket,trace.frames.length!==0);
     assert.equal(res.httpVersion,'1.1');
     assert.equal(res.statusCode,200);
     assert.equal(res.complete,true);
     assert.match(res.headers['content-type'],/^application\/json(?:;|$)/);
     assert.equal(res.headers['set-cookie'],undefined);
     const length=res.headers['content-length'];
     if(length!==undefined){
      assert.match(length,/^(0|[1-9][0-9]*)$/);
      assert.equal(Number(length),bytes);
      assert.equal(res.headers['transfer-encoding'],undefined);
     }else assert.equal(res.headers['transfer-encoding'],'chunked');
     const wire=Buffer.concat(chunks);
     const payload=JSON.parse(new TextDecoder('utf-8',{fatal:true}).decode(wire));
     assert.equal(payload.jsonrpc,'2.0');
     assert.equal(payload.id,identifier);
     assert.equal(payload.result.isError,false);
     trace.frames.push({method:name,reused:req.reusedSocket,framing:length===undefined?'complete-chunked':'exact-content-length'});
     resolve(payload.result);
    }catch(error){reject(error);}
   });
  });
  const timer=setTimeout(()=>req.destroy(Error('fixture transport timeout')),8000);
  function fail(error){clearTimeout(timer);reject(error);}
  req.once('error',fail);
  req.once('socket',s=>{
   socket=s;
   if(!trace.socket){
    trace.socket=s;
    trace.closed=new Promise(done=>s.once('close',done));
   }
  });
  req.end(body);
 });
}
function checks(result){
 const out=result.structuredContent;
 assert.equal(out.ok,true);
 assert.equal(out.workspace,alias);
 return out;
}
const optionalShape=(out,keys)=>Object.fromEntries(keys.filter(k=>Object.hasOwn(out,k)).map(k=>[k,out[k]]));
async function compose(base,bearer,role){
 const trace={agent:new Agent({keepAlive:true,maxSockets:1,maxFreeSockets:1}),frames:[]};
 try{
  const snapshot=await call(base,bearer,trace,'relai_snapshot',{includeFiles:true},role+'-snapshot');
  const snap=checks(snapshot);
  assert.deepEqual(snap.files,[selected,peer]);
  assert.equal(snap.fileCount,2);
  assert.equal(snap.returnedFileCount,2);
  const label=snap.files.find(x=>x.endsWith('/guide.txt'));
  assert.equal(typeof label,'string');
  const read=await call(base,bearer,trace,'relai_read',{
   paths:[label],startLine:2,endLine:2,maxBytes:1000,guidanceMode:'compact'
  },role+'-read');
  const readBody=checks(read);
  assert.equal(readBody.requestedCount,1);
  assert.equal(readBody.returnedCount,1);
  assert(!Object.hasOwn(readBody,'skipped'));
  assert.equal(readBody.items.length,1);
  const [item]=readBody.items;
  assert.equal(item.type,'file');
  assert.equal(item.path,label);
  assert.equal(item.sha256,bytesSha(granted[label]));
  assert.equal(item.bytes,Buffer.byteLength(granted[label]));
  assert.deepEqual(item.lineRange,{startLine:2,endLine:2,totalLines:4});
  assert.deepEqual(Buffer.from(item.content),expectedBytes);
  assert.equal(item.returnedBytes,expectedBytes.length);
  assert.equal(item.truncated,false);
  const literal=item.content.slice(0,-2);
  const search=await call(base,bearer,trace,'relai_search',{
   action:'text',fixed:true,mode:'compact',pattern:literal,glob:item.path,maxResults:8
  },role+'-search',true);
  const searchBody=checks(search);
  assert.deepEqual(searchBody.matches,[{path:label,line:2,text:observedLine}]);
  assert.equal(searchBody.matchCount,1);
  assert.equal(searchBody.truncated,false);
  const alarm=new Promise((_,reject)=>setTimeout(()=>reject(Error('socket did not close after final reply')),4000).unref());
  assert.equal(await Promise.race([trace.closed,alarm]),false);
  assert.deepEqual(trace.frames.map(x=>x.reused),[false,true,true]);
  return {snapshot,snap,read,readBody,item,search,searchBody,frames:trace.frames};
 }finally{trace.agent.destroy();}
}
try{
 const tagged=fixture('tagged',granted);const taggedBearer=token();const taggedConfig=sha(tagged.config);
 const clean={...Object.fromEntries(Object.keys(process.env).map(key=>[key,undefined])),...tagged.env};
 released=await startHttpTestServer({root:stock,configPath:tagged.config,stateDir:tagged.state,token:taggedBearer,env:clean});
 const scoped=fixture('rust',granted);const scopedBearer=token();const scopedConfig=sha(scoped.config);
 const base=await launch(scoped,scopedBearer,Object.keys(granted));
 const reference=await compose(released.base,taggedBearer,'tagged');
 const actual=await compose(base,scopedBearer,'rust');
 const stableSnapshot=['ok','workspace','files','fileCount','returnedFileCount','omittedFiles','skippedCount','truncated','next','hints','manifests'];
 assert.deepEqual(optionalShape(actual.snap,stableSnapshot),optionalShape(reference.snap,stableSnapshot));
 assert.equal(actual.snap.coverage,'explicitFileGrant');
 assert.equal(actual.snap.grantedFiles,2);
 assert.deepEqual(actual.snapshot.content,[{type:'text',text:'Found 2 readable candidates in the explicit file grant. This is not a full workspace inventory.'}]);
 const {timeline,operationId,...stockRead}=reference.readBody;
 assert.equal(typeof operationId,'string');
 assert(timeline&&typeof timeline==='object');
 assert.deepEqual(actual.readBody,stockRead);
 assert.deepEqual(actual.read.content,reference.read.content);
 const stableSearch=['ok','workspace','matches','matchCount','truncated','next'];
 assert.deepEqual(optionalShape(actual.searchBody,stableSearch),optionalShape(reference.searchBody,stableSearch));
 assert.deepEqual(actual.search.content,reference.search.content);
 assert.equal(actual.searchBody.coverage,'explicitFileGrant');
 assert.equal(actual.searchBody.glob,actual.item.path);
 assert.equal(actual.searchBody.scannedFiles,1);
 assert(!JSON.stringify([actual.read,actual.search]).includes(peer));
 assert(!JSON.stringify([actual.snapshot,actual.read,actual.search]).includes(scoped.data));
 for(const profile of [tagged,scoped])
  for(const [file,original] of Object.entries(profile.files))assert.equal(sha(file),original);
 assert.equal(sha(tagged.config),taggedConfig);
 assert.equal(sha(scoped.config),scopedConfig);
 const closed=once(rust,'exit');rust.stdin.end();assert.deepEqual(await closed,[0,null]);
 assert.equal(sha(service),expected);
 console.log(JSON.stringify({tag:commit,serviceSha256:expected,transport:'ordinary loopback HTTP/1.1',
  orderedChains:2,socketsPerChain:1,successfulToolCalls:6,exactGrantCount:2,snapshotReturnedLabels:2,
  snapshotLabelAndReadContentUsedVerbatim:true,returnedCrlfBytes:actual.item.returnedBytes,
  searchScannedGrantedFiles:1,stableStructuredDataMatched:true,scopeQualifiedSnapshotText:true,
  exactReadAndSearchHumanTextMatched:true,cleanFinalSocketClose:true,fixtureUnchanged:true,managedCleanEof:true,
  stockFrames:reference.frames,rustFrames:actual.frames,sourceChange:false},null,2));
}finally{
 if(rust&&rust.exitCode===null&&rust.signalCode===null){
  const done=once(rust,'exit');rust.kill('SIGTERM');await Promise.race([done,new Promise(r=>setTimeout(r,1500))]);
 }
 if(released)await stopHttpTestServer(released.child);
 rmSync(dir,{recursive:true,force:true});
}
