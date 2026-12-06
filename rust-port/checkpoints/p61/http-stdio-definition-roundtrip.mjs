/** Live HTTP Search → local structural Definition → response-derived exact HTTP Read. */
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
const service=resolve(cli.service||join(p,'p60-linked/relai-service'));
const assets=resolve(cli.assets||join(p,'witness-p27/payload/usr/share/rel-ai-mcp/public'));
const expected=cli.sha256||readFileSync(join(p,'p60-linked/SERVICE.sha256'),'utf8').trim();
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
 'src/bridge/filesystemSearchCollectorWorker.js','src/safety.js','package-lock.json','test/helpers/http-test-server.mjs',
 'test/helpers/mcp-client.mjs','src/repository/intelligence/treeSitter.js','src/repository/intelligence/queryService.js',
 'src/repository/intelligence/inspection.js','src/codeIntelligence/lspManager.js','vendor/tree-sitter/rust/tree-sitter-rust.wasm']){
 const original=spawnSync('/usr/bin/git',['-C',tag,'show','HEAD:'+f],{maxBuffer:8*1024*1024});
 assert.equal(original.status,0,f);
 assert.deepEqual(original.stdout,readFileSync(join(stock,f)),f);
}
const {startHttpTestServer,stopHttpTestServer}=await import(pathToFileURL(join(stock,'test/helpers/http-test-server.mjs')));
const {startMcpClient}=await import(pathToFileURL(join(stock,'test/helpers/mcp-client.mjs')));
const dir=mkdtempSync(join(tmpdir(),'relai-http-stdio-definition-'));
let rust=null, released=null;
const token=()=>randomBytes(32).toString('hex');
const proto='2026-07-28';
const alias='cross-transport-definition-fixture';
const label='src/pricing.rs', hidden='src/not-granted.rs', symbol='pack_label';
const header='pub fn pack_label() -> u16 { 41 }';
const usage='fn caller() -> u16 { /* 🐝 */ pack_label() }';
const source='// source header\r\n'+header+'\r\n'+usage+'\r\n';
const granted={[label]:source};
const guard=join(dir,'no-external-effects.mjs');
writeFileSync(guard,`import cp from 'node:child_process'; import net from 'node:net'; import tls from 'node:tls';
import http from 'node:http'; import https from 'node:https'; import dgram from 'node:dgram';
import {syncBuiltinESMExports} from 'node:module';
const deny=()=>{throw Object.assign(new Error('external effects disabled in fixture'),{code:'ENOENT'});};
for(const id of ['spawn','spawnSync','exec','execSync','execFile','execFileSync','fork'])cp[id]=deny;
net.Socket.prototype.connect=net.createConnection=net.connect=tls.connect=http.get=http.request=https.get=https.request=dgram.createSocket=globalThis.fetch=deny;
syncBuiltinESMExports();`,{mode:0o600});
let stockStdio=null;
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
function call(base,bearer,name,args,identifier,refused=false){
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
    if(refused){
      assert.equal(payload.error?.code,-32602);
      assert.equal(payload.result,undefined);
      resolve(payload.error);
    }else{
      assert.equal(payload.result.isError,false);resolve(payload.result);
    }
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
const cleared=Object.fromEntries(Object.keys(process.env).map(key=>[key,undefined]));
async function taggedDefinition(args,profile){
 stockStdio=startMcpClient({root:stock,configPath:profile.config,env:{...cleared,...profile.env,
   XDG_CONFIG_HOME:profile.home,XDG_STATE_HOME:profile.home,PATH:'',REL_AI_MCP_STATE_DIR:profile.state,
   NODE_OPTIONS:'--import='+guard},timeoutMs:15000});
 let id=1;stockStdio.initialize(id);await stockStdio.waitFor(id);
 stockStdio.call(++id,'relai_inspect',args);
 let body=(await stockStdio.waitFor(id)).result?.structuredContent;
 if(body?.status==='running'){
   const operationId=body.operationId;assert.match(operationId,/^fallback_[0-9a-f-]+$/);
   for(let attempt=0;attempt<10;attempt++){
     stockStdio.call(++id,'relai_work',{workspace:alias,action:'result',operationId,waitMs:500,maxResponseBytes:262144});
     const record=(await stockStdio.waitFor(id)).result?.structuredContent?.backgroundOperation;
     if(record?.status!=='running'){body=record?.result;break;}
   }
 }
 assert.equal(body?.intelligence?.authority,'repository-structural');
 assert.equal(body?.intelligence?.fallbackUsed,true);
 assert.equal(body?.definitions?.[0]?.provider,'tree-sitter');
 await stockStdio.closeGracefully();stockStdio=null;
 return body;
}
function rustDefinition(args,profile){
 const frame={id:1,jsonrpc:'2.0',method:'tools/call',params:{name:'relai_inspect',arguments:args,_meta:{
   'io.modelcontextprotocol/protocolVersion':proto,
   'io.modelcontextprotocol/clientInfo':{name:'isolated-definition-fixture',version:'1'},
   'io.modelcontextprotocol/clientCapabilities':{}}}};
 const run=spawnSync(service,['--stdio','--config',profile.config],{encoding:'utf8',cwd:profile.home,timeout:10000,maxBuffer:1024*1024,
  env:{...profile.env,PATH:'',REL_AI_MCP_READ_WORKSPACE:alias,REL_AI_MCP_READ_PATHS:JSON.stringify(Object.keys(granted))},
  input:JSON.stringify(frame)+'\n'});
 assert.equal(run.status,0,run.error?.message||run.stderr);
 const packet=JSON.parse(run.stdout.trim());
 assert.equal(packet.result?.isError,false,run.stdout);
 const body=packet.result.structuredContent;
 assert.equal(body.languageServerAttempted,false);assert.equal(body.semanticResolution,false);assert.equal(body.completeRepositoryEvidence,false);
 assert.equal(body.coverage,'explicitSingleRustFileGrant');
 assert.deepEqual(body.anchor,{path:args.path,line:args.line,column:args.column,classification:'call'});
 for(const privateText of [hidden,profile.data,header,usage,'source header'])assert(!run.stdout.includes(privateText));
 return body;
}
async function chain(base,bearer,role,profile){
 const search=checks(await call(base,bearer,'relai_search',{action:'text',mode:'compact',fixed:true,
   pattern:symbol,glob:label,maxResults:5},role+'-search'));
 assert.deepEqual(search.matches,[{path:label,line:2,text:header},{path:label,line:3,text:usage}]);
 const site=search.matches.find(m=>m.text.startsWith('fn caller('));
 const column=site.text.indexOf(symbol)+1;
 assert.equal(column,Buffer.from(site.text.slice(0,column-1),'utf16le').length/2+1);
 assert.notEqual(column,[...site.text.slice(0,column-1)].length+1);
 const args={workspace:search.workspace,action:'definition',symbol,path:site.path,line:site.line,column};
 if(role==='candidate')await call(base,bearer,'relai_inspect',args,role+'-http-definition-refused',true);
 const definition=role==='candidate'?rustDefinition(args,profile):await taggedDefinition(args,profile);
 assert.equal(definition.ok,true);assert.equal(definition.workspace,alias);assert.equal(definition.action,'definition');
 assert.equal(definition.definitionCount,1);assert.equal(definition.fallbackResultKind,'symbol');
 const [row]=definition.definitions;
 const projection=Object.fromEntries(['name','qualifiedName','kind','language','path','test','line','column','endLine','endColumn','sourceSha256'].map(k=>[k,row[k]]));
 assert.deepEqual(projection,{name:symbol,qualifiedName:symbol,kind:'function',language:'rust',path:label,test:false,
  line:2,column:1,endLine:2,endColumn:header.length+1,sourceSha256:bytesSha(Buffer.from(source))});
 const read=checks(await call(base,bearer,'relai_read',{paths:[row.path],startLine:row.line,endLine:row.line,
   maxBytes:1000,guidanceMode:'none'},role+'-read'));
 assert.equal(read.returnedCount,1);
 const [item]=read.items;
 assert.equal(item.path,row.path);assert.equal(item.sha256,row.sourceSha256);assert.equal(item.bytes,Buffer.byteLength(source));
 assert.equal(item.content,header+'\r\n');assert.equal(item.returnedBytes,Buffer.byteLength(header+'\r\n'));
 assert.equal(item.lineRange.startLine,row.line);assert.equal(item.lineRange.endLine,row.line);
 assert(!JSON.stringify(read).includes(usage));
 return {projection,item,anchor:{line:site.line,column}};
}
try{
 const tagged=fixture('tagged',granted),taggedLocal=fixture('tagged-local',granted),taggedBearer=token();
 const clean={...cleared,...tagged.env};
 released=await startHttpTestServer({root:stock,configPath:tagged.config,stateDir:tagged.state,token:taggedBearer,env:clean});
 const scoped=fixture('candidate',{...granted,[hidden]:source}),scopedLocal=fixture('candidate-local',{...granted,[hidden]:source}),scopedBearer=token();
 const profiles=[tagged,taggedLocal,scoped,scopedLocal], configs=profiles.map(p=>sha(p.config));
 const base=await launch(scoped,scopedBearer,Object.keys(granted));
 const ref=await chain(released.base,taggedBearer,'tagged',taggedLocal);
 const actual=await chain(base,scopedBearer,'candidate',scopedLocal);
 assert.deepEqual(actual.projection,ref.projection);assert.deepEqual(actual.anchor,ref.anchor);
 for(const field of ['path','content','bytes','sha256','returnedBytes','lineRange','truncated'])assert.deepEqual(actual.item[field],ref.item[field],field);
 for(const profile of profiles)for(const [p,before] of Object.entries(profile.files))assert.equal(sha(p),before);
 assert.deepEqual(profiles.map(p=>sha(p.config)),configs);
 const closed=once(rust,'exit');rust.stdin.end();assert.deepEqual(await closed,[0,null]);assert.equal(sha(service),expected);
 console.log(JSON.stringify({tag:commit,serviceSha256:expected,ordinaryAuthenticatedHttpPositiveCalls:4,
  localStructuralDefinitionPositiveCalls:2,candidateHttpInspectRefused:true,
  anchor:actual.anchor,selectedDefinition:actual.projection,readReturnedBytes:actual.item.returnedBytes,
  returnedPathAndLineFedBackToHttp:true,utf16AnchorVerified:true,externalEffectsDisabledForTaggedDefinition:true,
  neighboringFileExcluded:true,fixturesUnchanged:true,sourceChange:false},null,2));
}finally{
 await stockStdio?.close();
 if(rust&&rust.exitCode===null&&rust.signalCode===null){
  const done=once(rust,'exit');rust.kill('SIGTERM');await Promise.race([done,new Promise(r=>setTimeout(r,1500))]);
 }
 if(released)await stopHttpTestServer(released.child);
 rmSync(dir,{recursive:true,force:true});
}
