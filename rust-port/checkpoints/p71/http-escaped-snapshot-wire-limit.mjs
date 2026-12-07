/** Live Snapshot counts JSON escapes and UTF-8 at its 4 KiB limit, then preserves both exact path identities. */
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
const service=resolve(cli.service||join(p,'p70-linked/relai-service'));
const assets=resolve(cli.assets||join(p,'witness-p27/payload/usr/share/rel-ai-mcp/public'));
const expected=cli.sha256||readFileSync(join(p,'p70-linked/SERVICE.sha256'),'utf8').trim();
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
const dir=mkdtempSync(join(tmpdir(),'relai-http-escaped-snapshot-wire-cap-'));
let rust=null, released=null;
const token=()=>randomBytes(32).toString('hex');
const proto='2026-07-28';
const alias='search-read-crlf-fixture';
function labelAt(index,wireLen){
 const prefix=`inventory/${String(index).padStart(2,'0')}-`,suffix='.txt',special='"雪🧭"';
 const escapedBytes=Buffer.byteLength(JSON.stringify(special))-2;
 return prefix+special+'x'.repeat(wireLen-prefix.length-suffix.length-escapedBytes)+suffix;
}
const labels=Array.from({length:20},(_,i)=>labelAt(i,i===17?216:i>=18?28:225));
assert.equal(Buffer.byteLength(JSON.stringify(labels.slice(0,18))),4096);
const firstOmittedWireBytes=Buffer.byteLength(JSON.stringify(labels.slice(0,19)));
const falselyCountedWithoutInnerEscapes=firstOmittedWireBytes-2*19;
assert(firstOmittedWireBytes>4096&&falselyCountedWithoutInnerEscapes<=4096);
assert(JSON.stringify(labels.slice(0,19)).length<4096);
const label=labels[18];
const marker='inventory/00-not-granted.txt';
const targetLine=4;
const pattern='café 雪 🧪 [literal]';
const targetText='review '+pattern+' confirmation';
const priorLine='preceding-only sentinel';
const laterLine='following-only sentinel';
const lines=Array.from({length:8},(_,i)=>{
 const n=i+1;
 return n===targetLine?targetText:n===targetLine-1?priorLine:n===targetLine+1?laterLine:`fixture line ${n}`;
});
const fileBytes=Buffer.from(lines.join('\r\n')+'\r\n','utf8');
const expectedRangeBytes=Buffer.from(targetText+'\r\n','utf8');
const expectedSourceSha=bytesSha(fileBytes);
const granted=Object.fromEntries(labels.map((name,i)=>[name,name===label?fileBytes:`generated file ${i}\n`]));
const candidateWithUnlisted={...granted,[marker]:`UNGRANTED_MARKER ${pattern}\n`};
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
async function compose(base,bearer,role){
 const snap=checks(await call(base,bearer,'relai_snapshot',{includeFiles:true},role+'-snapshot'));
 assert.deepEqual(snap.files,labels.slice(0,18));
 assert.equal(snap.fileCount,20);assert.equal(snap.returnedFileCount,18);assert.equal(snap.omittedFiles,2);
 assert.equal(snap.skippedCount,0);assert.equal(snap.truncated,true);
 assert.match(snap.next,/Use relai_search.*relai_read.*omitted repository paths/);
 assert(!snap.files.includes(label));assert(!JSON.stringify(snap).includes(marker));
 const emittedPath=snap.files.at(-1);
 const fromList=checks(await call(base,bearer,'relai_read',{paths:[emittedPath],maxBytes:1000,guidanceMode:'none'},role+'-read-emitted'));
 assert.equal(fromList.returnedCount,1);
 const [emitted]=fromList.items;
 assert.equal(emitted.path,labels[17]);assert.equal(emitted.content,granted[emitted.path]);
 assert.equal(emitted.sha256,bytesSha(Buffer.from(granted[emitted.path])));
 assert.equal(emitted.returnedBytes,Buffer.byteLength(emitted.content));
 const noList=checks(await call(base,bearer,'relai_snapshot',{includeFiles:false},role+'-no-list'));
 assert.equal(noList.fileCount,20);assert.equal(noList.omittedFiles,0);assert.equal(noList.truncated,false);
 for(const key of ['files','returnedFileCount','next'])assert(!Object.hasOwn(noList,key),key);
 const limited=checks(await call(base,bearer,'relai_snapshot',{includeFiles:true,maxEntries:17},role+'-observation-cap'));
 assert.deepEqual(limited.files,labels.slice(0,17));
 assert.equal(limited.fileCount,17);assert.equal(limited.returnedFileCount,17);assert.equal(limited.omittedFiles,0);
 assert.equal(limited.truncated,true);assert(!Object.hasOwn(limited,'next'));
 // The Snapshot continuation said Search is necessary, but omitted this
 // exact label. Ask for a real known fixture literal without preselecting a path.
 const search=await call(base,bearer,'relai_search',{
  action:'text',fixed:true,mode:'compact',pattern,maxResults:8
 },role+'-search');
 const searchBody=checks(search);
 assert.deepEqual(searchBody.matches,[{path:label,line:targetLine,text:targetText}]);
 assert.equal(searchBody.matchCount,1);
 assert.equal(searchBody.truncated,false);
 const [hit]=searchBody.matches;
 // Use the actual result of this role, never the hardcoded expected path or line for Read.
 const read=await call(base,bearer,'relai_read',{
  paths:[hit.path],startLine:hit.line,endLine:hit.line,maxBytes:1000,guidanceMode:'compact'
 },role+'-read');
 const readBody=checks(read);
 assert.equal(readBody.requestedCount,1);
 assert.equal(readBody.returnedCount,1);
 assert(!Object.hasOwn(readBody,'skipped'));
 assert.equal(readBody.items.length,1);
 const [item]=readBody.items;
 assert.equal(item.type,'file');
 assert.equal(item.path,hit.path);
 assert.equal(item.lineCount,lines.length+1);
 assert.deepEqual(item.lineRange,{startLine:hit.line,endLine:hit.line,totalLines:lines.length+1});
 assert.deepEqual(Buffer.from(item.content,'utf8'),expectedRangeBytes);
 assert.equal(item.content.slice(0,-2),hit.text);
 assert.equal(item.returnedBytes,expectedRangeBytes.length);
 assert.equal(item.bytes,fileBytes.length);
 assert.equal(item.sha256,expectedSourceSha);
 assert.equal(item.truncated,false);
 assert(!Object.hasOwn(item,'writeHint'));
 assert(!Object.hasOwn(item,'writeGuidance'));
 const readWire=JSON.stringify(read);
 assert(!readWire.includes(priorLine)&&!readWire.includes(laterLine));
 return {snap,noList,limited,search,searchBody,read,readBody,item,emitted};
}
try{
 const tagged=fixture('tagged',granted);const taggedBearer=token();const taggedConfig=sha(tagged.config);
 const clean={...Object.fromEntries(Object.keys(process.env).map(key=>[key,undefined])),...tagged.env};
 released=await startHttpTestServer({root:stock,configPath:tagged.config,stateDir:tagged.state,token:taggedBearer,env:clean});
 const scoped=fixture('rust',candidateWithUnlisted);const scopedBearer=token();const scopedConfig=sha(scoped.config);
 const base=await launch(scoped,scopedBearer,Object.keys(granted));
 const stockResult=await compose(released.base,taggedBearer,'tagged');
 const actual=await compose(base,scopedBearer,'rust');
 for(const key of ['ok','workspace','matches','matchCount','truncated','next'])
  assert.deepEqual(actual.searchBody[key],stockResult.searchBody[key],key);
 assert.equal(actual.searchBody.coverage,'explicitFileGrant');
 assert.equal(actual.searchBody.scannedFiles,20);
 assert.equal(actual.snap.checkedFiles,20);assert.equal(actual.snap.effectiveMaxEntries,3000);
 assert.equal(actual.limited.checkedFiles,17);assert.equal(actual.limited.effectiveMaxEntries,17);
 assert.equal(actual.snap.coverage,'explicitFileGrant');
 for(const key of ['files','fileCount','returnedFileCount','omittedFiles','skippedCount','truncated','next'])
  assert.deepEqual(actual.snap[key],stockResult.snap[key],key);
 for(const k of ['unavailableFiles','omittedGrantedPaths','unsearchedGrantedFiles'])assert.equal(actual.searchBody[k],0);
 assert.deepEqual(actual.search.content,stockResult.search.content);
 assert.deepEqual(actual.read.content,stockResult.read.content);
 for(const key of ['path','content','sha256','returnedBytes'])assert.deepEqual(actual.emitted[key],stockResult.emitted[key]);
 // Stock job timing and identity describe its different runtime; do not synthesize them in Rust.
 const {timeline,operationId,...stockStable}=stockResult.readBody;
 assert.equal(typeof operationId,'string');
 assert(timeline&&typeof timeline==='object');
 assert.deepEqual(actual.readBody,stockStable);
 for(const hidden of [marker,'UNGRANTED_MARKER',scoped.data])assert(!JSON.stringify([actual.search,actual.read]).includes(hidden));
 for(const profile of [tagged,scoped]){
  for(const [file,original] of Object.entries(profile.files))assert.equal(sha(file),original);
  assert.equal(sha(join(profile.data,label)),expectedSourceSha);
 }
 assert.equal(sha(tagged.config),taggedConfig);
 assert.equal(sha(scoped.config),scopedConfig);
 const closed=once(rust,'exit');rust.stdin.end();assert.deepEqual(await closed,[0,null]);
 assert.equal(sha(service),expected);
 console.log(JSON.stringify({tag:commit,serviceSha256:expected,transport:'ordinary local HTTP',
  stockAndRustChains:2,successfulToolCalls:12,exactGrantCount:20,searchScannedGrantedFiles:20,
  snapshotLabelWireBytes:4096,snapshotReturnedLabels:18,snapshotWireOmittedLabels:2,
  firstOmittedCandidateWireBytes:firstOmittedWireBytes,withoutCountingQuoteEscapes:falselyCountedWithoutInnerEscapes,
  escapedReturnedLabelReadViaExactIdentity:true,
  omittedLabelRecoveredViaLiteralSearch:true,observationCapDistinguishedFromWireOmission:true,
  responseDerivedReadPathAndLine:true,selectedLine:targetLine,exactReturnedCrlfBytes:actual.item.returnedBytes,
  exactFullSourceBytes:actual.item.bytes,syntheticFullSourceSha256:expectedSourceSha,unselectedNeighborLinesExcluded:true,
  stableStructuredBodiesAndHumanTextMatched:true,fixtureUnchanged:true,emptySkippedOmitted:true,
  responseBodiesDrainedAndTcpClosed:12,managedCleanEof:true,sourceChange:false},null,2));
}finally{
 if(rust&&rust.exitCode===null&&rust.signalCode===null){
  const done=once(rust,'exit');rust.kill('SIGTERM');await Promise.race([done,new Promise(r=>setTimeout(r,1500))]);
 }
 if(released)await stopHttpTestServer(released.child);
 rmSync(dir,{recursive:true,force:true});
}
