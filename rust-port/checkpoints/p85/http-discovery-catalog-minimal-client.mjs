// An authorized ordinary HTTP MCP client can discover the service and invoke a
// listed exact Read tool without sending optional client implementation metadata.
import assert from 'node:assert/strict';
import {createHash,randomBytes} from 'node:crypto';
import {once} from 'node:events';
import {spawn,spawnSync} from 'node:child_process';
import {mkdtempSync,mkdirSync,readFileSync,realpathSync,rmSync,writeFileSync} from 'node:fs';
import {Agent,request} from 'node:http';
import {tmpdir} from 'node:os';
import {dirname,join,resolve} from 'node:path';
import {createInterface} from 'node:readline';
import {fileURLToPath} from 'node:url';
import {parseArgs} from 'node:util';
const root=resolve(dirname(fileURLToPath(import.meta.url)),'..');
const migration=resolve(root,'../relai-rust-migration');
const cli=parseArgs({options:Object.fromEntries(['node','service','sha256','stock','tag','assets'].map(k=>[k,{type:'string'}]))}).values;
const service=resolve(cli.service||join(root,'p84-linked/relai-service'));
const expected=cli.sha256||'cbb2ec0fd0bdb0247e5f256c964b27da1b3ca6998ddba4e5180aeeee3cb77848';
const stock=resolve(cli.stock||join(migration,'baseline-run')),tag=resolve(cli.tag||join(migration,'baseline-1.3.0'));
const assets=resolve(cli.assets||join(root,'witness-p27/payload/usr/share/rel-ai-mcp/public'));
const commit='d3fe775b8f61d858c6e205fba970bc4a21f43376',proto='2026-07-28';
const hash=bytes=>createHash('sha256').update(bytes).digest('hex');
assert.equal(hash(readFileSync(service)),expected);
assert.equal(process.version,'v26.8.2');if(cli.node)assert.equal(realpathSync(cli.node),realpathSync(process.execPath));
function git(...args){const r=spawnSync('/usr/bin/git',['-C',tag,...args]);assert.equal(r.status,0);return r.stdout;}
assert.equal(git('rev-parse','HEAD').toString().trim(),commit);
for(const file of ['bin/rel-ai-mcp-http.js','src/http/routes.ts','src/http/mcpTransport.ts','src/httpServer.ts',
 'src/mcpServer.ts','src/mcp/toolInvocation.js','src/tools/schema.ts','src/tools/connector.js','src/tools/connectorHelpers.js',
 'src/tools/compactResult.js','src/localRepoBridge.ts','src/safety.js','package-lock.json'])
 assert.deepEqual(readFileSync(join(stock,file)),git('show','HEAD:'+file),file);
const base=mkdtempSync(join(tmpdir(),'relai-http-discovery-')),alias='catalog-receipt';
const path='notes.txt', source='first line\nselected café 雪\r\nlast line\n';
const client=()=>({agent:new Agent({keepAlive:true,maxSockets:1,maxFreeSockets:1}),socket:null,frames:[]});
const limit=(promise,ms,label)=>Promise.race([promise,new Promise((_,reject)=>setTimeout(()=>reject(Error(label)),ms).unref())]);
function call(port,token,trace,method,params,id,final=false){
 assert(Number.isInteger(port)&&port>0&&port<=65535);
 const body=Buffer.from(JSON.stringify({jsonrpc:'2.0',id,method,params:{...params,
  _meta:{'io.modelcontextprotocol/protocolVersion':proto,'io.modelcontextprotocol/clientCapabilities':{}}}}));
 return new Promise((resolve,reject)=>{
  const req=request({host:'127.0.0.1',port,path:'/mcp',method:'POST',agent:trace.agent,headers:{
    authorization:'Bearer '+token,'content-type':'application/json',accept:'application/json, text/event-stream',
    'mcp-protocol-version':proto,'mcp-method':method,...(params.name?{'mcp-name':params.name}:{}),'accept-encoding':'identity',
    connection:final?'close':'keep-alive','content-length':body.length}},res=>{
   let n=0;const chunks=[];res.on('error',reject);
   res.on('data',b=>{if((n+=b.length)>131072)req.destroy(Error('response bound exceeded'));else chunks.push(b);});
   res.once('end',()=>{try{
    assert.equal(res.httpVersion,'1.1');assert.equal(res.statusCode,200);assert(res.complete);
    assert.match(res.headers['content-type'],/^application\/json(?:;|$)/);
    assert.equal(req.socket,trace.socket);assert.equal(req.reusedSocket,trace.frames.length>0);
    const rpc=JSON.parse(new TextDecoder('utf-8',{fatal:true}).decode(Buffer.concat(chunks)));
    assert.deepEqual(Object.keys(rpc).sort(),['id','jsonrpc','result']);
    assert.equal(rpc.jsonrpc,'2.0');assert.equal(rpc.id,id);
    const result=rpc.result;
    if(method!=='tools/call'){
     assert.equal(result.resultType,'complete');assert.equal(result.cacheScope,'private');
    }
    const {name,version}=result._meta['io.modelcontextprotocol/serverInfo'];
    assert.equal(name,'rel-ai-mcp');assert.equal(version,'1.3.0');
    trace.frames.push(req.reusedSocket);resolve(result);
   }catch(e){reject(e);}});
  });
  req.once('socket',s=>{if(!trace.socket){trace.socket=s;trace.closed=once(s,'close');}});
  req.setTimeout(8000,()=>req.destroy(Error('fixture request timed out')));req.once('error',reject);req.end(body);
 });
}
async function exercise(role){
 const home=join(base,role),workspace=join(home,'workspace'),state=join(home,'state'),config=join(home,'config.json');
 for(const dir of [home,workspace,state])mkdirSync(dir,{mode:0o700});
 writeFileSync(join(workspace,path),source,{mode:0o600});
 const data=JSON.stringify({version:7,stateDir:state,workspaces:{[alias]:{path:workspace}},telemetry:{diagnosticsEnabled:false,usageReportingEnabled:false,endpoint:''}})+'\n';
 writeFileSync(config,data,{mode:0o600});
 const token=randomBytes(32).toString('hex');
 const env={HOME:home,TMPDIR:base,PATH:'/usr/bin:/bin',LC_ALL:'C',REL_AI_MCP_TOKEN:token,REL_AI_MCP_CONFIG:config,REL_AI_MCP_STATE_DIR:state,
  REL_AI_MCP_DISABLE_UPDATE_CHECK:'1',REL_AI_MCP_ISOLATED:'1',REL_AI_REDUCED_BACKGROUND_WORK:'1'};
 const released=role==='tagged';
 const worker=released?spawn(process.execPath,[join(stock,'bin/rel-ai-mcp-http.js'),'--host','127.0.0.1','--port','0','--no-profile-write'],{cwd:stock,env,stdio:['ignore','ignore','pipe']}):
  spawn(service,['--public',assets,'--port','0','--managed','--mcp-config',config],{cwd:home,env:{...env,REL_AI_MCP_READ_WORKSPACE:alias,REL_AI_MCP_READ_PATHS:JSON.stringify([path])},stdio:['pipe','pipe','pipe']});
 const streams=createInterface({input:released?worker.stderr:worker.stdout}),trace=client();
 const exited=once(worker,'exit');if(!released)worker.stderr.resume();
 try{
  // Rely on the child's normal ready line, not an unrelated dashboard request.
  const port=await limit(Promise.race([new Promise(resolve=>streams.on('line',line=>{
    if(released){const m=line.match(/HTTP server listening on http:\/\/127\.0\.0\.1:(\d+)/);if(m)resolve(Number(m[1]));}
    else {try{const ready=JSON.parse(line);if(Number.isInteger(ready.port))resolve(ready.port);}catch{}}
  })),exited.then(()=>{throw Error('process stopped before readiness');})]),10000,'readiness timeout');
  const discovery=await call(port,token,trace,'server/discover',{},1);
  assert.deepEqual(discovery.supportedVersions,[proto]);
  assert.equal(discovery.capabilities.tools.listChanged,released);
  assert.equal(typeof discovery.instructions,'string');assert(discovery.instructions.length>0);
  const catalog=await call(port,token,trace,'tools/list',{},2);
  assert(Array.isArray(catalog.tools));
  const readTool=catalog.tools.filter(t=>t.name==='relai_read');
  assert.equal(readTool.length,1);
  const [{name,inputSchema,annotations}]=readTool;
  assert.equal(annotations.readOnlyHint,true);assert.equal(inputSchema.type,'object');
  const args={workspace:alias,paths:[path],startLine:2,endLine:2,maxBytes:1000,guidanceMode:'none'};
  for(const arg of Object.keys(args))assert(Object.hasOwn(inputSchema.properties,arg),arg);
  if(!released)assert.deepEqual(catalog.tools.map(t=>t.name),['relai_read','relai_snapshot','relai_search']);
  const response=await call(port,token,trace,'tools/call',{name,arguments:args},3,true);
  assert.equal(response.isError,false);const out=response.structuredContent;
  assert.equal(out.ok,true);assert.equal(out.workspace,alias);assert.equal(out.requestedCount,1);assert.equal(out.returnedCount,1);
  const [item]=out.items;assert.equal(out.items.length,1);assert.equal(item.path,path);assert.equal(item.sha256,hash(source));
  assert.equal(item.content,'selected café 雪\r\n');assert.equal(item.returnedBytes,Buffer.byteLength(item.content));
  assert.deepEqual(item.lineRange,{startLine:2,endLine:2,totalLines:4});assert.equal(item.truncated,false);
  assert.deepEqual(trace.frames,[false,true,true]);
  assert.deepEqual(await limit(trace.closed,4000,'socket did not close cleanly'),[false]);
  assert.deepEqual(readFileSync(join(workspace,path)),Buffer.from(source));
  assert.equal(readFileSync(config,'utf8'),data);
  if(!released){worker.stdin.end();assert.deepEqual(await limit(exited,4000,'managed exit timeout'),[0,null]);}
  return {tuple:[item.path,item.sha256,item.content,item.lineRange,item.returnedBytes],ttls:[discovery.ttlMs,catalog.ttlMs]};
 }finally{streams.close();trace.agent.destroy();if(worker.exitCode===null&&worker.signalCode===null){worker.kill('SIGTERM');await limit(exited,3000,'cleanup timeout');}}
}
try{
 const reference=await exercise('tagged'),actual=await exercise('rust');
 assert.deepEqual(actual.tuple,reference.tuple);
 // Cache retention is deliberately not required for the scoped port.
 assert.deepEqual(actual.ttls,[0,0]);assert.deepEqual(reference.ttls,[30000,30000]);
 assert.equal(hash(readFileSync(service)),expected);
 console.log(JSON.stringify({gate:'http-discovery-catalog-minimal-client',tag:commit,serviceSha256:expected,
  successfulAuthenticatedCalls:6,orderedMethods:['server/discover','tools/list','tools/call'],
  optionalClientImplementationOmitted:true,protocolAndCapabilitiesPresent:true,sameWireSocketPerRole:true,
  discoveryAdvertisesTools:true,readToolNameTakenFromCatalog:true,readArgumentNamesMatchAdvertisedSchema:true,readOnlyExactBytesMatch:true,
  catalogListChanged:{tagged:true,rust:false},
  privateCacheTtlMs:{tagged:reference.ttls,rust:actual.ttls},fullCatalogParityClaim:false,
  syntheticFilesAndConfigsUnchanged:true,onlyRoute:'POST /mcp',sourceChange:false}));
}finally{rmSync(base,{recursive:true,force:true});}
