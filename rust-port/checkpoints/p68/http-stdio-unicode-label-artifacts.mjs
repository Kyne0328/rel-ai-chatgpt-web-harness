/** Canonically equivalent filename labels keep separate bytes from HTTP inventory through local artifacts. */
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
const service=resolve(cli.service||join(p,'p67-linked/relai-service'));
const assets=resolve(cli.assets||join(p,'witness-p27/payload/usr/share/rel-ai-mcp/public'));
const expected=cli.sha256||readFileSync(join(p,'p67-linked/SERVICE.sha256'),'utf8').trim();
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
const dir=mkdtempSync(join(tmpdir(),'relai-http-unicode-label-artifacts-'));
let rust=null, released=null,local=null;
const token=()=>randomBytes(32).toString('hex');
const proto='2026-07-28';
const alias='unicode-label-artifact-fixture';
const nfc='Release Notes/résumé.txt', nfd=nfc.normalize('NFD');
const hidden='Release Notes/RÉSUMÉ.txt';
assert.notEqual(nfc,nfd);assert.equal(nfc.normalize('NFC'),nfd.normalize('NFC'));
const first=Buffer.from('Composed file name\r\nReady: café 雪 🧭\r\n');
const second=Buffer.from('Decomposed file name\nSeparate: naïve résumé 🧪\n');
assert.notEqual(bytesSha(first),bytesSha(second));
const granted={[nfc]:first,[nfd]:second};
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
const meta={'io.modelcontextprotocol/protocolVersion':proto,
 'io.modelcontextprotocol/clientInfo':{name:'isolated-artifact-fixture',version:'1'},
 'io.modelcontextprotocol/clientCapabilities':{}};
function localClient(profile){
 const env={...profile.env,PATH:'',REL_AI_MCP_READ_WORKSPACE:alias,REL_AI_MCP_READ_PATHS:JSON.stringify(Object.keys(granted))};
 local=spawn(service,['--stdio','--config',profile.config],{env,cwd:profile.home,stdio:['pipe','pipe','pipe']});
 local.stderr.resume();
 const exit=once(local,'exit'), lines=createInterface({input:local.stdout});
 const queue=lines[Symbol.asyncIterator]();let id=0;
 return {
  async call(method,params){
   const current=++id;
   local.stdin.write(JSON.stringify({jsonrpc:'2.0',id:current,method,params:{...params,_meta:meta}})+'\n');
   let expire;
   try{
    const line=await Promise.race([queue.next(),new Promise((_,reject)=>{expire=setTimeout(()=>reject(Error('local response timeout')),8000);})]);
    assert(!line.done&&line.value.length<=65536);
    const packet=JSON.parse(line.value);assert.equal(packet.jsonrpc,'2.0');assert.equal(packet.id,current);return packet;
   }finally{clearTimeout(expire);}
  },
  async close(){local.stdin.end();assert.deepEqual(await exit,[0,null]);lines.close();},
 };
}
async function issue(client,path,current){
 const reply=await client.call('tools/call',{name:'relai_read',arguments:{workspace:alias,paths:[path],asResource:true}});
 assert.equal(reply.result?.isError,false);
 const out=checks(reply.result),[item]=out.items;
 const link=reply.result.content.find(block=>block.type==='resource_link'), uri=link?.uri;
 assert(typeof uri==='string'&&/^relai:\/\/artifact\/[A-Za-z0-9_-]{43}$/.test(uri),'unexpected private artifact URI shape');
 assert(item.resourceUri===uri&&out.resourceLink.uri===uri,'private artifact URI fields disagree');
 assert.equal(item.type,'artifact');assert.equal(item.path,current.path);assert.equal(item.bytes,current.bytes);
 assert.equal(item.sha256,current.sha256);assert.equal(item.mimeType,'text/plain');assert.equal(link.size,current.bytes);
 return uri;
}
async function download(client,uri,expected){
 const response=await client.call('resources/read',{uri});
 assert.equal(response.result?.contents?.length,1);
 const [item]=response.result.contents;
 assert(item.uri===uri,'private artifact response has another URI');
 assert.equal(item.mimeType,'text/plain');assert.deepEqual(Buffer.from(item.blob,'base64'),expected);
}
async function chain(profile,base,bearer,owner,client=null){
 const response=await call(base,bearer,'relai_snapshot',{includeFiles:true},owner+'-inventory');
 const inv=checks(response);
 assert.equal(inv.fileCount,2);assert.equal(inv.returnedFileCount,2);assert.equal(inv.truncated,false);
 // Compare exact names, not a normalization-sensitive locale tie order.
 assert.equal(inv.files.length,2);
 const paths=[inv.files.find(path=>path===nfc),inv.files.find(path=>path===nfd)];
 assert.deepEqual(paths,[nfc,nfd]);
 if(client){assert.equal(inv.coverage,'explicitFileGrant');assert.equal(inv.grantedFiles,2);}
 assert(!JSON.stringify(response).includes(hidden));assert(!JSON.stringify(response).includes(profile.data));
 const reply=await call(base,bearer,'relai_read',{paths:[paths[1],paths[0]],maxBytes:1000,guidanceMode:'none'},owner+'-batch');
 const read=checks(reply);assert.equal(read.requestedCount,2);assert.equal(read.returnedCount,2);
 assert.deepEqual(read.items.map(item=>item.path),[nfd,nfc]);assert.deepEqual(read.skipped??[],[]);
 assert(!JSON.stringify(reply).includes(hidden));assert(!JSON.stringify(reply).includes(profile.data));
 for(const item of read.items){
  const bytes=granted[item.path];
  assert.equal(item.type,'file');assert.deepEqual(Buffer.from(item.content),bytes);
  assert.equal(item.sha256,bytesSha(bytes));assert.equal(item.bytes,bytes.length);
  assert.equal(item.returnedBytes,bytes.length);assert.equal(item.truncated,false);
 }
 assert.notEqual(read.items[0].sha256,read.items[1].sha256);
 if(client){
  // Both receipts coexist. Redeem in reverse issue order to catch accidental
  // normalization or a last-issued-only association.
  const issued=[];
  for(const item of read.items)issued.push(await issue(client,item.path,item));
  assert(issued[0]!==issued[1],'distinct exact files unexpectedly reused a private artifact URI');
  for(const i of [1,0])await download(client,issued[i],granted[read.items[i].path]);
 }
 return read.items.map(item=>Object.fromEntries(['path','bytes','returnedBytes','sha256','content','truncated'].map(key=>[key,item[key]])));
}
try{
 const tagged=fixture('tagged',granted),taggedBearer=token();
 const clean={...Object.fromEntries(Object.keys(process.env).map(key=>[key,undefined])),...tagged.env};
 released=await startHttpTestServer({root:stock,configPath:tagged.config,stateDir:tagged.state,token:taggedBearer,env:clean});
 const scoped=fixture('candidate',{...granted,[hidden]:'No ungranted content in receipts.\r\n'}),scopedBearer=token();
 const profiles=[tagged,scoped],configs=profiles.map(profile=>sha(profile.config));
 const base=await launch(scoped,scopedBearer,Object.keys(granted));
 const client=localClient(scoped);
 const ref=await chain(tagged,released.base,taggedBearer,'tagged');
 const actual=await chain(scoped,base,scopedBearer,'candidate',client);
 assert.deepEqual(actual,ref);await client.close();
 assert.deepEqual(profiles.map(profile=>sha(profile.config)),configs);
 for(const profile of profiles)for(const [path,before] of Object.entries(profile.files))assert.equal(sha(path),before);
 const closed=once(rust,'exit');rust.stdin.end();assert.deepEqual(await closed,[0,null]);assert.equal(sha(service),expected);
 console.log(JSON.stringify({tag:commit,serviceSha256:expected,positiveAuthenticatedModernHttpCalls:4,
  positiveSameProcessLocalArtifactCalls:4,canonicalEquivalentLabelsStayedDistinct:true,
  requestedOrder:['NFD','NFC'],reverseArtifactRedemptionOrder:['NFC','NFD'],
  returnedBytes:actual.map(item=>item.returnedBytes),exactReadDigests:actual.map(item=>item.sha256),
  localArtifactAndStockHttpReadBytesAgree:true,ungrantedCaseVariantExcluded:true,fixturesUnchanged:true,sourceChange:false},null,2));
}finally{
 for(const child of [local,rust]){
  if(child&&child.exitCode===null&&child.signalCode===null){
   const done=once(child,'exit');child.kill('SIGTERM');await Promise.race([done,new Promise(r=>setTimeout(r,1500))]);
  }
 }
 if(released)await stopHttpTestServer(released.child);
 rmSync(dir,{recursive:true,force:true});
}
