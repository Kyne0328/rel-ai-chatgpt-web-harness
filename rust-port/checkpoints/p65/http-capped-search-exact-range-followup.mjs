/** Live capped Search → exact per-file follow-up → independently ordered disjoint Read windows. */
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
const service=resolve(cli.service||join(p,'p64-linked/relai-service'));
const assets=resolve(cli.assets||join(p,'witness-p27/payload/usr/share/rel-ai-mcp/public'));
const expected=cli.sha256||readFileSync(join(p,'p64-linked/SERVICE.sha256'),'utf8').trim();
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
const dir=mkdtempSync(join(tmpdir(),'relai-p47-http-limit-'));
let rust=null, released=null;
const token=()=>randomBytes(32).toString('hex');
const proto='2026-07-28';
const alias='two-file-search-limit-fixture';
const early='notes/alpha.txt';
const late='notes/zeta.txt';
const pattern='review café [*]';
const first='alpha '+pattern+' after two lines';
const second='zeta '+pattern+' at start';
const third='zeta '+pattern+' at end';
// Create and supply the grant in reverse order; the earliest file's hit has the later line number.
const granted={[late]:second+'\nintro\ncontinued\n'+third+'\n',
 [early]:'intro\r\ncontinued\r\n'+first+'\r\n'};
const allRows=[{path:early,line:3,text:first},{path:late,line:1,text:second},{path:late,line:4,text:third}];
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
const hidden='notes/hidden.txt';
async function chain(base,bearer,role){
 const snapshot=checks(await call(base,bearer,'relai_snapshot',{includeFiles:true},role+'-inventory'));
 assert.deepEqual(snapshot.files,[early,late]);assert.equal(snapshot.truncated,false);
 const args={action:'text',fixed:true,mode:'compact',pattern};
 const limited=await call(base,bearer,'relai_search',{...args,maxResults:1},role+'-limited');
 const prefix=checks(limited);
 assert.deepEqual(prefix.matches,[allRows[0]]);
 assert.equal(prefix.matchCount,2);assert.equal(prefix.truncated,true);assert.equal(typeof prefix.next,'string');
 const exact=[];
 for(const label of snapshot.files){
  const selected=checks(await call(base,bearer,'relai_search',{...args,glob:label,maxResults:5},role+'-selected-'+exact.length));
  assert.deepEqual(selected.matches,allRows.filter(row=>row.path===label));
  assert.equal(selected.truncated,false);assert.equal(selected.matchCount,selected.matches.length);
  if(role==='candidate'){assert.equal(selected.coverage,'explicitFileGrant');assert.equal(selected.scannedFiles,1);}
  exact.push(...selected.matches);
 }
 assert.deepEqual(exact,allRows);
 const picks=[...exact].reverse();
 const ranges=picks.map(({path,line})=>({path,startLine:line,endLine:line}));
 const tool=await call(base,bearer,'relai_read',{ranges,maxBytes:1000,guidanceMode:'none'},role+'-read');
 const read=checks(tool);
 assert.equal(read.returnedCount,3);assert.equal(read.requestedCount,3);
 assert.deepEqual(read.skipped??[],[]);
 for(let i=0;i<picks.length;i++){
   const hit=picks[i],item=read.items[i];
   assert.equal(item.path,hit.path);assert.equal(item.lineRange.startLine,hit.line);assert.equal(item.lineRange.endLine,hit.line);
   assert.equal(item.content,hit.text+(hit.path===early?'\r\n':'\n'));
   assert.equal(item.sha256,bytesSha(Buffer.from(granted[hit.path])));
   assert.equal(item.bytes,Buffer.byteLength(granted[hit.path]));assert.equal(item.returnedBytes,Buffer.byteLength(item.content));
   assert.equal(item.truncated,false);
 }
 assert.equal(read.items[0].sha256,read.items[1].sha256);
 assert.notEqual(read.items[0].content,read.items[1].content);
 assert(!JSON.stringify([snapshot,limited,exact,read]).includes(hidden));
 return {exact,prefix:prefix.matches,guidance:prefix.next,searchText:limited.content,items:read.items};
}
try{
 const tagged=fixture('tagged',granted),taggedBearer=token();
 const clean={...Object.fromEntries(Object.keys(process.env).map(key=>[key,undefined])),...tagged.env};
 released=await startHttpTestServer({root:stock,configPath:tagged.config,stateDir:tagged.state,token:taggedBearer,env:clean});
 const scoped=fixture('candidate',{...granted,[hidden]:'ungranted '+pattern+'\n'}),scopedBearer=token();
 const profiles=[tagged,scoped], configs=profiles.map(p=>sha(p.config));
 const base=await launch(scoped,scopedBearer,Object.keys(granted));
 const ref=await chain(released.base,taggedBearer,'tagged'),actual=await chain(base,scopedBearer,'candidate');
 for(const field of ['exact','prefix','guidance','searchText'])assert.deepEqual(actual[field],ref[field]);
 for(let i=0;i<actual.items.length;i++)for(const field of ['path','content','bytes','sha256','returnedBytes','lineRange','truncated'])
  assert.deepEqual(actual.items[i][field],ref.items[i][field],field);
 for(const profile of profiles)for(const [f,before] of Object.entries(profile.files))assert.equal(sha(f),before);
 assert.deepEqual(profiles.map(p=>sha(p.config)),configs);
 const closed=once(rust,'exit');rust.stdin.end();assert.deepEqual(await closed,[0,null]);assert.equal(sha(service),expected);
 console.log(JSON.stringify({tag:commit,serviceSha256:expected,positiveAuthenticatedModernHttpCalls:10,
   cappedReturnedHits:1,cappedMatchCount:2,completeMatchesAfterExactPerFileFollowUp:actual.exact.length,
   reverseRangeOrder:actual.items.map(row=>[row.path,row.lineRange.startLine]),returnedByteCounts:actual.items.map(row=>row.returnedBytes),
   sameFileDisjointRangesPreserved:true,mixedCrLfAndLfBytesAndFullDigestsMatch:true,ungrantedSiblingExcluded:true,sourceChange:false},null,2));
}finally{
 if(rust&&rust.exitCode===null&&rust.signalCode===null){
  const done=once(rust,'exit');rust.kill('SIGTERM');await Promise.race([done,new Promise(r=>setTimeout(r,1500))]);
 }
 if(released)await stopHttpTestServer(released.child);
 rmSync(dir,{recursive:true,force:true});
}
