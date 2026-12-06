/** Identical authorized HTTP requests to two independent managed profiles preserve exact grant identity. */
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
const service=resolve(cli.service||join(p,'p62-linked/relai-service'));
const assets=resolve(cli.assets||join(p,'witness-p27/payload/usr/share/rel-ai-mcp/public'));
const expected=cli.sha256||readFileSync(join(p,'p62-linked/SERVICE.sha256'),'utf8').trim();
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
const dir=mkdtempSync(join(tmpdir(),'relai-http-parallel-profile-'));
const rust=[],released=[];
const token=()=>randomBytes(32).toString('hex');
const proto='2026-07-28';
const alias='shared-alias-fixture';
const alpha='notes/alpha.txt', beta='notes/beta.txt', hidden='notes/not-granted.txt';
const marker='review café [ready]';
const kinds=[
  [{path:alpha,head:1,text:'North A '+marker,eol:'\r\n'},{path:beta,head:2,text:'North B '+marker,eol:'\n'}],
  [{path:alpha,head:3,text:'South A '+marker,eol:'\n'},{path:beta,head:4,text:'South B '+marker,eol:'\r\n'}],
];
function entries(rows){
 const out={};
 for(const row of rows)out[row.path]=('preamble'+row.eol).repeat(row.head)+row.text+row.eol+'tail'+row.eol;
 return out;
}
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
 rust.push(p);p.stderr.resume();
 const reader=createInterface({input:p.stdout});
 const [line]=await Promise.race([once(reader,'line'),once(p,'exit').then(()=>{throw Error('backend exited before ready')}),
    new Promise((_,reject)=>setTimeout(()=>reject(Error('readiness timeout')),10000).unref())]);
 reader.close();
 const parsed=JSON.parse(line);
 assert(Number.isInteger(parsed.port)&&parsed.port>0);
 return 'http://127.0.0.1:'+parsed.port;
}
function call(base,bearer,name,args,identifier){
 const method=name?'tools/call':'tools/list';
 const body=Buffer.from(JSON.stringify({jsonrpc:'2.0',id:identifier,method,params:{
  ...(name?{name,arguments:{workspace:alias,...args}}:{}),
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
     'mcp-method':method,...(name?{'mcp-name':name}:{}),connection:'close',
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
    if(name)assert.equal(payload.result.isError,false);
    else assert(Array.isArray(payload.result.tools));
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
const cleared=Object.fromEntries(Object.keys(process.env).map(k=>[k,undefined]));
async function stockLaunch(profile,bearer){
 const p=await startHttpTestServer({root:stock,configPath:profile.config,stateDir:profile.state,token:bearer,env:{...cleared,...profile.env}});
 released.push(p);return p.base;
}
async function chain(base,bearer,rows,local){
 const listing=checks(await call(base,bearer,'relai_snapshot',{includeFiles:true},18));
 assert.deepEqual(listing.files,[alpha,beta]);assert.equal(listing.truncated,false);
 if(local){assert.equal(listing.coverage,'explicitFileGrant');assert.equal(listing.grantedFiles,2);}
 const result=await call(base,bearer,'relai_search',{action:'text',mode:'compact',fixed:true,pattern:marker,maxResults:5},19);
 const found=checks(result);
 assert.equal(found.matchCount,2);assert.equal(found.truncated,false);
 assert.deepEqual([...found.matches].sort((l,r)=>l.path.localeCompare(r.path)),
   rows.map(row=>({path:row.path,line:row.head+1,text:row.text})));
 assert(found.matches.every(m=>listing.files.includes(m.path)));
 if(local){assert.equal(found.scannedFiles,2);assert.equal(found.unavailableFiles,0);}
 const ranges=[...found.matches].sort((l,r)=>r.path.localeCompare(l.path))
   .map(({path,line})=>({path,startLine:line,endLine:line}));
 const answer=checks(await call(base,bearer,'relai_read',{ranges,maxBytes:1000,guidanceMode:'none'},20));
 assert.equal(answer.requestedCount,2);assert.equal(answer.returnedCount,2);
 assert.deepEqual(answer.items.map(item=>item.path),[beta,alpha]);
 assert.deepEqual(answer.skipped??[],[]);
 const all=entries(rows);
 const values=answer.items.map(item=>{
   const row=rows.find(row=>row.path===item.path),hit=found.matches.find(m=>m.path===item.path);
   assert.equal(item.content,hit.text+row.eol);
   assert.equal(item.lineRange.startLine,hit.line);assert.equal(item.lineRange.endLine,hit.line);
   assert.equal(item.lineRange.totalLines,row.head+3);
   assert.equal(item.sha256,bytesSha(Buffer.from(all[item.path])));
   assert.equal(item.bytes,Buffer.byteLength(all[item.path]));assert.equal(item.returnedBytes,Buffer.byteLength(item.content));
   assert.equal(item.truncated,false);
   return Object.fromEntries(['path','content','bytes','sha256','returnedBytes','lineRange','truncated'].map(key=>[key,item[key]]));
 });
 assert(!JSON.stringify([listing,found,answer]).includes(hidden));
 return {values,sortedHits:[...found.matches].sort((l,r)=>l.path.localeCompare(r.path)),labels:listing.files};
}
try{
 const tagged=kinds.map((rows,i)=>fixture('tagged-'+i,entries(rows)));
 const scoped=kinds.map((rows,i)=>fixture('candidate-'+i,{...entries(rows),[hidden]:(i?'North hidden ':'South hidden ')+marker+'\n'}));
 const profiles=[...tagged,...scoped],configs=profiles.map(p=>sha(p.config)),bearers=profiles.map(()=>token());
 const scopedBases=await Promise.all(scoped.map((p,i)=>launch(p,bearers[i+2],[alpha,beta])));
 const taggedBases=await Promise.all(tagged.map((p,i)=>stockLaunch(p,bearers[i])));
 assert.equal(new Set([...scopedBases,...taggedBases]).size,4);
 const live=await Promise.all(scopedBases.map((base,i)=>chain(base,bearers[i+2],kinds[i],true)));
 const ref=await Promise.all(taggedBases.map((base,i)=>chain(base,bearers[i],kinds[i],false)));
 assert.deepEqual(live,ref);
 for(let slot=0;slot<2;slot++){
  assert.notEqual(live[0].values[slot].sha256,live[1].values[slot].sha256);
  assert.notEqual(live[0].values[slot].content,live[1].values[slot].content);
  assert.notEqual(live[0].values[slot].lineRange.startLine,live[1].values[slot].lineRange.startLine);
 }
 for(const profile of profiles)for(const [p,before] of Object.entries(profile.files))assert.equal(sha(p),before);
 assert.deepEqual(profiles.map(p=>sha(p.config)),configs);
 const exits=rust.map(p=>{const exit=once(p,'exit');p.stdin.end();return exit;});
 assert.deepEqual(await Promise.all(exits),[[0,null],[0,null]]);assert.equal(sha(service),expected);
 console.log(JSON.stringify({tag:commit,serviceSha256:expected,positiveAuthenticatedModernHttpRequests:12,concurrentManagedProfiles:2,
   sameAliasAndExactLabels:true,identicalRpcIds:[18,19,20],scopedProfilesStayedDistinct:true,
   perProfileReturnedLinePairs:live.map(value=>value.values.map(item=>item.lineRange.startLine)),
   perProfileReturnedBytePairs:live.map(value=>value.values.map(item=>item.returnedBytes)),
   searchedLabelsFedBackAsOrderedExactRanges:true,ungrantedSiblingsExcluded:true,fixturesUnchanged:true,sourceChange:false},null,2));
}finally{
 await Promise.all(rust.filter(p=>p.exitCode===null&&p.signalCode===null).map(async p=>{
   const done=once(p,'exit');p.kill('SIGTERM');await Promise.race([done,new Promise(r=>setTimeout(r,1500))]);
 }));
 await Promise.all(released.map(p=>stopHttpTestServer(p.child)));
 rmSync(dir,{recursive:true,force:true});
}
