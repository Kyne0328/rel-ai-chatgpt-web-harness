/** Ordinary HTTP Snapshot compact projection against the delivered tag. */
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
const service=resolve(cli.service||join(p,'p42-linked/relai-service'));
const assets=resolve(cli.assets||join(p,'witness-p27/payload/usr/share/rel-ai-mcp/public'));
const expected=cli.sha256||readFileSync(join(p,'p42-linked/SERVICE.sha256'),'utf8').trim();
if(cli.node)assert.equal(realpathSync(cli.node),realpathSync(process.execPath));
assert.equal(process.version,'v26.8.2');
const commit='d3fe775b8f61d858c6e205fba970bc4a21f43376';
const bytesSha=bytes=>createHash('sha256').update(bytes).digest('hex');
const sha=p=>bytesSha(readFileSync(p));
assert.equal(sha(service),expected);
assert.equal(spawnSync('/usr/bin/git',['-C',tag,'rev-parse','HEAD'],{encoding:'utf8'}).stdout.trim(),commit);
for(const f of ['bin/rel-ai-mcp-http.js','src/http/routes.ts','src/http/mcpTransport.ts','src/httpServer.ts','src/mcpServer.ts',
 'src/mcp/toolInvocation.js','src/tools/schema.ts','src/tools/connector.js','src/tools/connectorHelpers.js',
 'src/tools/compactResult.js','src/localRepoBridge.ts','package-lock.json','test/helpers/http-test-server.mjs']){
 const original=spawnSync('/usr/bin/git',['-C',tag,'show','HEAD:'+f]);
 assert.equal(original.status,0,f);
 assert.deepEqual(original.stdout,readFileSync(join(stock,f)),f);
}
const {startHttpTestServer,stopHttpTestServer}=await import(pathToFileURL(join(stock,'test/helpers/http-test-server.mjs')));
const dir=mkdtempSync(join(tmpdir(),'relai-p41-http-read-'));
let rust=null, released=null;
const token=()=>randomBytes(32).toString('hex');
const proto='2026-07-28';
const alias='snapshot-wire-fixture';
const plain={'alpha.txt':'plain synthetic file\n'};
const manifests={'Cargo.toml':'[package]\nname="safe-snapshot-fixture"\nversion="0.1.0"\n',
  'docs/guide.txt':'only a local fixture\n','notes.txt':'review fixture note\n'};
const binary={'blob.dat':Buffer.from([0,0,7,9]),'note.txt':'readable synthetic label\n'};
const long=Object.fromEntries(Array.from({length:54},(_,i)=>[
 `${String(i).padStart(2,'0')}/${'a'.repeat(92)}-${'é'.repeat(6)}.txt`,
 'named selected local fixture\n']));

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
function snapshot(base,bearer,args,identifier){
 const body=Buffer.from(JSON.stringify({jsonrpc:'2.0',id:identifier,method:'tools/call',params:{
  name:'relai_snapshot',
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
    'mcp-method':'tools/call','mcp-name':'relai_snapshot',connection:'close',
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
    assert.equal(payload.id,identifier);
    assert.equal(payload.result.isError,false);
    resolve(payload.result);
   }catch(error){reject(error);}
  }
  req.end(body);
 });
}
const fields=['ok','workspace','fileCount','files','returnedFileCount','omittedFiles','skippedCount','truncated','next','manifests','hints'];
function view(result,label){
 const body=result.structuredContent;
 assert.equal(body.ok,true,label);assert.equal(body.workspace,alias,label);
 assert(Number.isSafeInteger(body.fileCount)&&body.fileCount>=0,label);
 // Do not forward stock full-project discovery, absolute paths, task, or runtime facts.
 return Object.fromEntries(fields.filter(key=>Object.hasOwn(body,key)).map(key=>[key,body[key]]));
}
function close(child) {
 const done=once(child,'exit');
 child.stdin.end();
 return done;
}
const evidence=[];
try{
 for(const [index,entry] of [
  {name:'plain',files:plain,args:[{}, {includeFiles:false}, {includeFiles:true}, {includeFiles:true,maxEntries:1}]},
  {name:'manifest',files:manifests,args:[{}, {includeFiles:true}, {includeFiles:true,maxEntries:1}, {includeFiles:true,maxEntries:1.5}]},
  {name:'synthetic-mixed-bytes',files:binary,args:[{includeFiles:false}, {includeFiles:true}]},
  {name:'wire-budget-prefix',files:long,args:[{includeFiles:true}]},
 ].entries()){
  const tagged=fixture(`tagged-${index}`,entry.files);const taggedBearer=token();
  const clean={...Object.fromEntries(Object.keys(process.env).map(k=>[k,undefined])),...tagged.env};
  released=await startHttpTestServer({root:stock,configPath:tagged.config,stateDir:tagged.state,token:taggedBearer,env:clean});
  const scoped=fixture(`rust-${index}`,entry.files);const scopedBearer=token();
  const config=sha(scoped.config);
  const base=await launch(scoped,scopedBearer,Object.keys(entry.files));
  for(const [i,args] of entry.args.entries()){
   const id=`snapshot-${entry.name}-${i}`;
   const reference=view(await snapshot(released.base,taggedBearer,args,id),id);
   const observed=await snapshot(base,scopedBearer,args,id);
   const actual=view(observed,id);
   assert.equal(observed.structuredContent.coverage,'explicitFileGrant');
   for(const key of ['manifestContents','root','git','discoveredCommands','skills','operationId','timeline','skipped'])
    assert(!Object.hasOwn(observed.structuredContent,key),key);
   assert.equal(observed.structuredContent.grantedFiles,Object.keys(entry.files).length);
   for(const path of actual.files??[])assert(Object.hasOwn(entry.files,path));
   assert.deepEqual(actual,reference,id);
   if(entry.name==='wire-budget-prefix'){
    assert.equal(actual.fileCount,54);
    assert.equal(actual.returnedFileCount,35);
    assert.equal(actual.omittedFiles,19);
    assert.equal(actual.truncated,true);
   }
   if(entry.name==='synthetic-mixed-bytes'){
    assert.equal(actual.fileCount,1);
    assert.equal(actual.skippedCount,1);
    assert(!(actual.files??[]).includes('blob.dat'));
   }
   evidence.push({id,requestedIncludeFiles:args.includeFiles??null,requestedMaxEntries:args.maxEntries??null,
    ...Object.fromEntries(['fileCount','returnedFileCount','omittedFiles','skippedCount','truncated']
       .filter(key=>Object.hasOwn(actual,key)).map(key=>[key,actual[key]])),
    optionalManifestsPresent:Object.hasOwn(actual,'manifests'),optionalHintsPresent:Object.hasOwn(actual,'hints'),
    exactProjectedFieldPresenceAndValues:true,filesExact:true,responseDrained:true,tcpClosed:true});
  }
  for(const fixture of [tagged,scoped])
   for(const [file,original] of Object.entries(fixture.files))assert.equal(sha(file),original);
  assert.equal(sha(scoped.config),config);
  assert.deepEqual(await close(rust),[0,null]);
  await stopHttpTestServer(released.child);
  released=null; rust=null;
 }
 assert.equal(sha(service),expected);
 console.log(JSON.stringify({tag:commit,serviceSha256:expected,transport:'ordinary local HTTP',
   snapshotCalls:evidence.length,scopes:4,fixtureUnchanged:true,managedCleanEof:true,sourceChange:false,observations:evidence},null,2));
}finally{
 if(rust&&rust.exitCode===null&&rust.signalCode===null){
  const done=once(rust,'exit');rust.kill('SIGTERM');await Promise.race([done,new Promise(r=>setTimeout(r,1500))]);
 }
 if(released)await stopHttpTestServer(released.child);
 rmSync(dir,{recursive:true,force:true});
}
