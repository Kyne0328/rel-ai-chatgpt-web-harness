// Two ordinary clients of one loopback service: closing A must not disconnect B.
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
const service=resolve(cli.service||join(root,'p82-linked/relai-service'));
const expected=cli.sha256||'d61d5e7b2529b570bf5c02607e6a75d4fb50a1fa6e7d03841c10d645ce63bd49';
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
const base=mkdtempSync(join(tmpdir(),'relai-peer-close-')),alias='peer-close';
const fixtures={'a.txt':'first A\nchosen A\r\nend\n','b.txt':'first B\nchosen B 雪\nend\n'};
const client=()=>({agent:new Agent({keepAlive:true,maxSockets:1,maxFreeSockets:1}),socket:null,frames:[]});
const limit=(promise,ms,label)=>Promise.race([promise,new Promise((_,reject)=>setTimeout(()=>reject(Error(label)),ms).unref())]);
function call(port,token,trace,name,args,id,final=false){
 assert(Number.isInteger(port)&&port>0&&port<=65535);
 const body=Buffer.from(JSON.stringify({jsonrpc:'2.0',id,method:'tools/call',params:{name,arguments:{workspace:alias,...args},
  _meta:{'io.modelcontextprotocol/protocolVersion':proto,'io.modelcontextprotocol/clientInfo':{name:'synthetic-loopback',version:'1'},
   'io.modelcontextprotocol/clientCapabilities':{}}}}));
 return new Promise((resolve,reject)=>{
  const req=request({host:'127.0.0.1',port,path:'/mcp',method:'POST',agent:trace.agent,headers:{
    authorization:'Bearer '+token,'content-type':'application/json',accept:'application/json, text/event-stream',
    'mcp-protocol-version':proto,'mcp-method':'tools/call','mcp-name':name,'accept-encoding':'identity',
    connection:final?'close':'keep-alive','content-length':body.length}},res=>{
   let n=0;const chunks=[];res.on('error',reject);
   res.on('data',b=>{if((n+=b.length)>131072)req.destroy(Error('response bound exceeded'));else chunks.push(b);});
   res.once('end',()=>{try{
    assert.equal(res.httpVersion,'1.1');assert.equal(res.statusCode,200);assert(res.complete);
    assert.match(res.headers['content-type'],/^application\/json(?:;|$)/);
    assert.equal(req.socket,trace.socket);assert.equal(req.reusedSocket,trace.frames.length>0);
    const rpc=JSON.parse(new TextDecoder('utf-8',{fatal:true}).decode(Buffer.concat(chunks)));
    assert.equal(rpc.jsonrpc,'2.0');assert.equal(rpc.id,id);assert.equal(rpc.result.isError,false);
    trace.frames.push(req.reusedSocket);const out=rpc.result.structuredContent;assert.equal(out.ok,true);
    assert.equal(out.workspace,alias);resolve(out);
   }catch(e){reject(e);}});
  });
  req.once('socket',s=>{if(!trace.socket){trace.socket=s;trace.closed=once(s,'close');}});
  req.setTimeout(8000,()=>req.destroy(Error('fixture request timed out')));req.once('error',reject);req.end(body);
 });
}
async function exercise(role){
 const home=join(base,role),workspace=join(home,'workspace'),state=join(home,'state'),config=join(home,'config.json');
 for(const dir of [home,workspace,state])mkdirSync(dir,{mode:0o700});
 for(const [file,bytes] of Object.entries(fixtures))writeFileSync(join(workspace,file),bytes,{mode:0o600});
 const data=JSON.stringify({version:7,stateDir:state,workspaces:{[alias]:{path:workspace}},telemetry:{diagnosticsEnabled:false,usageReportingEnabled:false,endpoint:''}})+'\n';
 writeFileSync(config,data,{mode:0o600});
 const token=randomBytes(32).toString('hex');
 const env={HOME:home,TMPDIR:base,PATH:'/usr/bin:/bin',LC_ALL:'C',REL_AI_MCP_TOKEN:token,REL_AI_MCP_CONFIG:config,REL_AI_MCP_STATE_DIR:state,
  REL_AI_MCP_DISABLE_UPDATE_CHECK:'1',REL_AI_MCP_ISOLATED:'1',REL_AI_REDUCED_BACKGROUND_WORK:'1'};
 const released=role==='tagged';
 const worker=released?spawn(process.execPath,[join(stock,'bin/rel-ai-mcp-http.js'),'--host','127.0.0.1','--port','0','--no-profile-write'],{cwd:stock,env,stdio:['ignore','ignore','pipe']}):
  spawn(service,['--public',assets,'--port','0','--managed','--mcp-config',config],{cwd:home,env:{...env,REL_AI_MCP_READ_WORKSPACE:alias,REL_AI_MCP_READ_PATHS:JSON.stringify(Object.keys(fixtures))},stdio:['pipe','pipe','pipe']});
 const streams=createInterface({input:released?worker.stderr:worker.stdout}),a=client(),b=client();
 const exited=once(worker,'exit');if(!released)worker.stderr.resume();
 try{
  // Rely on the child's normal ready line, not an unrelated dashboard request.
  const port=await limit(Promise.race([new Promise(resolve=>streams.on('line',line=>{
    if(released){const m=line.match(/HTTP server listening on http:\/\/127\.0\.0\.1:(\d+)/);if(m)resolve(Number(m[1]));}
    else {try{const ready=JSON.parse(line);if(Number.isInteger(ready.port))resolve(ready.port);}catch{}}
  })),exited.then(()=>{throw Error('process stopped before readiness');})]),10000,'readiness timeout');
  const first=await call(port,token,a,'relai_read',{paths:['a.txt'],startLine:1,endLine:1,maxBytes:1000,guidanceMode:'none'},1);
  const listing=await call(port,token,b,'relai_snapshot',{includeFiles:true},1);
  assert.notEqual(a.socket,b.socket);assert.equal(first.returnedCount,1);assert.equal(first.items[0].content,'first A\n');
  assert.deepEqual(listing.files,Object.keys(fixtures));if(!released){assert.equal(listing.coverage,'explicitFileGrant');assert.equal(listing.grantedFiles,2);}
  const result=[];
  for(const [client,side] of [[a,0],[b,1]]){
   if(side){assert.equal(a.socket.destroyed,true);assert.equal(b.socket.destroyed,false);}
   const path=side?listing.files[1]:first.items[0].path;
   const out=await call(port,token,client,'relai_read',{paths:[path],startLine:2,endLine:2,maxBytes:1000,guidanceMode:'none'},2,true);
   assert.equal(out.returnedCount,1);const [item]=out.items;
   assert.equal(item.path,path);assert.equal(item.sha256,hash(fixtures[path]));
   assert.equal(item.content,fixtures[path].match(/^[^\n]*\n([^\n]*\n)/)[1]);assert.equal(item.returnedBytes,Buffer.byteLength(item.content));
   assert.deepEqual(item.lineRange,{startLine:2,endLine:2,totalLines:4});assert.equal(item.truncated,false);
   assert.deepEqual(await limit(client.closed,4000,'peer did not close cleanly'),[false]);assert.deepEqual(client.frames,[false,true]);
   result.push([item.path,item.sha256,item.content,item.lineRange,item.returnedBytes]);
  }
  for(const [file,bytes] of Object.entries(fixtures))assert.deepEqual(readFileSync(join(workspace,file)),Buffer.from(bytes));
  assert.equal(readFileSync(config,'utf8'),data);
  if(!released){worker.stdin.end();assert.deepEqual(await limit(exited,4000,'managed exit timeout'),[0,null]);}
  return result;
 }finally{streams.close();a.agent.destroy();b.agent.destroy();if(worker.exitCode===null&&worker.signalCode===null){worker.kill('SIGTERM');await limit(exited,3000,'cleanup timeout');}}
}
try{
 const reference=await exercise('tagged'),actual=await exercise('rust');assert.deepEqual(actual,reference);
 assert.equal(hash(readFileSync(service)),expected);
 console.log(JSON.stringify({gate:'http-peer-close-continuity',tag:commit,serviceSha256:expected,successfulAuthenticatedCalls:8,
  simultaneousClientSocketsPerService:2,independentReadsOnRetainedSockets:true,firstClientClosedBeforeSecondRead:true,
  exactReadReceiptsMatch:true,sameRequestIdsAcrossClients:[1,2],onlyRoute:'POST /mcp',sourceChange:false}));
}finally{rmSync(base,{recursive:true,force:true});}
