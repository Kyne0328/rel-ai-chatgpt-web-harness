/** Literal search finds hidden suffixes beyond bounded UTF-16 previews; exact reads return original UTF-8. */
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
const service=resolve(cli.service||join(p,'p65-linked/relai-service'));
const assets=resolve(cli.assets||join(p,'witness-p27/payload/usr/share/rel-ai-mcp/public'));
const expected=cli.sha256||readFileSync(join(p,'p65-linked/SERVICE.sha256'),'utf8').trim();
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
const dir=mkdtempSync(join(tmpdir(),'relai-http-preview-utf16-boundary-'));
let rust=null, released=null;
const token=()=>randomBytes(32).toString('hex');
const proto='2026-07-28';
const alias='search-read-crlf-fixture';
const label='notes/observations.txt', hidden='notes/hidden.txt';
const pattern=' review café [literal]';
const fullEmoji='a'.repeat(398)+'🧪', splitEmoji='b'.repeat(399)+'🧭';
const first=fullEmoji+pattern+' first', second=splitEmoji+pattern+' second';
const middle='Middle line should never be returned by targeted range reads.';
const lines=['Heading',first,middle,second];
const fileBytes=Buffer.from(lines.join('\r\n')+'\r\n','utf8'), granted={[label]:fileBytes};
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
 const inv=checks(await call(base,bearer,'relai_snapshot',{includeFiles:true},role+'-inventory'));
 assert.deepEqual(inv.files,[label]);
 const returned=await call(base,bearer,'relai_search',{
   action:'text',fixed:true,mode:'compact',pattern,glob:inv.files[0],maxResults:5,
 },role+'-search');
 const search=checks(returned);
 assert.deepEqual(search.matches.map(({path,line})=>({path,line})),[{path:label,line:2},{path:label,line:4}]);
 assert.equal(search.matchCount,2);assert.equal(search.truncated,false);
 assert.equal(search.matches[0].text,fullEmoji);assert.equal(fullEmoji.length,400);
 const t=search.matches[1].text;
 if(role==='candidate'){
  assert.equal(t,'b'.repeat(399));assert.equal(t.length,399);assert.equal(t.isWellFormed(),true);
  assert.equal(search.coverage,'explicitFileGrant');assert.equal(search.scannedFiles,1);
 }else{
  assert.equal(t,splitEmoji.slice(0,400));assert.equal(t.length,400);assert.equal(t.isWellFormed(),false);
 }
 assert(search.matches.every(row=>!row.text.includes(pattern)));
 const ranges=search.matches.map(({path,line})=>({path,startLine:line,endLine:line}));
 const result=await call(base,bearer,'relai_read',{ranges,maxBytes:2000,guidanceMode:'none'},role+'-read');
 const read=checks(result);assert.equal(read.returnedCount,2);assert.equal(read.requestedCount,2);
 assert.deepEqual(read.skipped??[],[]);
 assert(!JSON.stringify([inv,returned,result]).includes(hidden));assert(!JSON.stringify(result).includes(middle));
 assert.equal(read.items[0].lineRange.startLine,2);assert.equal(read.items[1].lineRange.startLine,4);
 for(let i=0;i<2;i++){
   const item=read.items[i],lineText=[first,second][i];
   assert.equal(item.path,label);assert.equal(item.content,lineText+'\r\n');assert.equal(item.returnedBytes,Buffer.byteLength(item.content));
   assert.equal(item.sha256,bytesSha(fileBytes));assert.equal(item.bytes,fileBytes.length);assert.equal(item.truncated,false);
   assert.equal(item.content.isWellFormed(),true);
 }
 return {search,read};
}
try{
 const tagged=fixture('tagged',granted),taggedBearer=token();
 const clean={...Object.fromEntries(Object.keys(process.env).map(key=>[key,undefined])),...tagged.env};
 released=await startHttpTestServer({root:stock,configPath:tagged.config,stateDir:tagged.state,token:taggedBearer,env:clean});
 const scoped=fixture('candidate',{...granted,[hidden]:pattern+'\n'}),scopedBearer=token();
 const profiles=[tagged,scoped], configs=profiles.map(p=>sha(p.config));
 const base=await launch(scoped,scopedBearer,Object.keys(granted));
 const ref=await chain(released.base,taggedBearer,'tagged'),actual=await chain(base,scopedBearer,'candidate');
 for(let i=0;i<2;i++)for(const field of ['path','content','bytes','sha256','returnedBytes','lineRange','truncated'])
  assert.deepEqual(actual.read.items[i][field],ref.read.items[i][field],field);
 for(const profile of profiles)for(const [f,before] of Object.entries(profile.files))assert.equal(sha(f),before);
 assert.deepEqual(profiles.map(p=>sha(p.config)),configs);
 const closed=once(rust,'exit');rust.stdin.end();assert.deepEqual(await closed,[0,null]);assert.equal(sha(service),expected);
 console.log(JSON.stringify({tag:commit,serviceSha256:expected,positiveAuthenticatedModernHttpCalls:6,literalHitBeyondVisiblePreview:true,
   matchedLines:actual.search.matches.map(row=>row.line),stockPreviewUtf16Lengths:ref.search.matches.map(row=>row.text.length),
   candidatePreviewUtf16Lengths:actual.search.matches.map(row=>row.text.length),splitCodePointPreservedOnlyInExactRead:true,
   taggedSplitPreviewUnpairedSurrogate:true,candidateSplitPreviewScalarSafe:true,returnedReadBytes:actual.read.items.map(row=>row.returnedBytes),
   fullFileSha256:actual.read.items[0].sha256,ungrantedSiblingExcluded:true,sourceChange:false},null,2));
}finally{
 if(rust&&rust.exitCode===null&&rust.signalCode===null){
  const done=once(rust,'exit');rust.kill('SIGTERM');await Promise.race([done,new Promise(r=>setTimeout(r,1500))]);
 }
 if(released)await stopHttpTestServer(released.child);
 rmSync(dir,{recursive:true,force:true});
}
