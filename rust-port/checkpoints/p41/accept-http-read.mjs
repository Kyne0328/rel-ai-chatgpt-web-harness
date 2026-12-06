/** Genuine local HTTP read: one existing grant, two compact windows, fully drained. */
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
 service:{type:'string'},sha256:{type:'string'},assets:{type:'string'},'expect-skipped-absent':{type:'boolean'}}}).values;
const tag=resolve(cli.tag||join(migration,'baseline-1.3.0'));
const stock=resolve(cli.stock||join(migration,'baseline-run'));
const service=resolve(cli.service||join(p,'p40-linked/relai-service'));
const assets=resolve(cli.assets||join(p,'witness-p27/payload/usr/share/rel-ai-mcp/public'));
const expected=cli.sha256||readFileSync(join(p,'p40-linked/SERVICE.sha256'),'utf8').trim();
if(cli.node)assert.equal(realpathSync(cli.node),realpathSync(process.execPath));
assert.equal(process.version,'v26.8.2');
const commit='d3fe775b8f61d858c6e205fba970bc4a21f43376';
const bytesSha=bytes=>createHash('sha256').update(bytes).digest('hex');
const sha=p=>bytesSha(readFileSync(p));
assert.equal(sha(service),expected);
assert.equal(spawnSync('/usr/bin/git',['-C',tag,'rev-parse','HEAD'],{encoding:'utf8'}).stdout.trim(),commit);
for(const f of ['bin/rel-ai-mcp-http.js','src/http/routes.ts','src/http/mcpTransport.ts','src/httpServer.ts','src/mcpServer.ts',
 'src/mcp/toolInvocation.js','src/tools/schema.ts','package-lock.json','test/helpers/http-test-server.mjs']){
 const original=spawnSync('/usr/bin/git',['-C',tag,'show','HEAD:'+f]);
 assert.equal(original.status,0,f);
 assert.deepEqual(original.stdout,readFileSync(join(stock,f)),f);
}
const {startHttpTestServer,stopHttpTestServer}=await import(pathToFileURL(join(stock,'test/helpers/http-test-server.mjs')));
const dir=mkdtempSync(join(tmpdir(),'relai-p41-http-read-'));
let rust=null, released=null;
const token=()=>randomBytes(32).toString('hex');
const proto='2026-07-28';
const alias='http-read-fixture';
const label='notes/observations.txt';
const expectedLines=new Map([[2,'café 雪 🧪'],[121,'second scoped window: naïve résumé']]);
const lines=Array.from({length:190},(_,i)=>expectedLines.get(i+1)||`fixture line ${i+1}`);
const text=Buffer.from(lines.join('\n')+'\n','utf8');
function fixture(mode){
 const home=join(dir,mode);
 const state=join(home,'state');
 const data=join(home,'workspace');
 for(const x of [home,state,data,join(data,'notes')])mkdirSync(x,{mode:0o700});
 const file=join(data,label);
 writeFileSync(file,text,{mode:0o600});
 const config=join(home,'config.json');
 writeFileSync(config,JSON.stringify({version:7,stateDir:state,workspaces:{[alias]:{path:data}},
    telemetry:{diagnosticsEnabled:false,usageReportingEnabled:false,endpoint:''}})+'\n',{mode:0o600});
 const env={HOME:home,TMPDIR:dir,PATH:'/usr/bin:/bin',LC_ALL:'C',
   REL_AI_MCP_DISABLE_UPDATE_CHECK:'1',REL_AI_MCP_ISOLATED:'1',REL_AI_REDUCED_BACKGROUND_WORK:'1'};
 return {home,state,data,config,file,env};
}
async function launch(profile,bearer){
 const args=['--public',assets,'--port','0','--managed','--mcp-config',profile.config];
 const env={...profile.env,REL_AI_MCP_TOKEN:bearer,REL_AI_MCP_READ_WORKSPACE:alias,
     REL_AI_MCP_READ_PATHS:JSON.stringify([label])};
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
function read(base,bearer,line,identifier){
 const body=Buffer.from(JSON.stringify({jsonrpc:'2.0',id:identifier,method:'tools/call',params:{
  name:'relai_read',
  arguments:{workspace:alias,paths:[label],startLine:line,endLine:line,maxBytes:1000,guidanceMode:'compact'},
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
    'mcp-method':'tools/call','mcp-name':'relai_read',connection:'close',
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
function view(result,line){
 const body=result.structuredContent;
 assert.equal(body.ok,true);assert.equal(body.workspace,alias);
 assert.equal(body.requestedCount,1);assert.equal(body.returnedCount,1);
 assert.deepEqual(body.skipped??[],[]);
 const [item]=body.items;assert.equal(body.items.length,1);
 assert.equal(item.type,'file');assert.equal(item.path,label);
 assert.equal(item.content,expectedLines.get(line)+'\n');
 assert.equal(item.bytes,text.length);
 assert.equal(item.returnedBytes,Buffer.byteLength(item.content));
 assert.equal(item.sha256,bytesSha(text));
 assert.equal(item.truncated,false);
 assert.deepEqual(item.lineRange,{startLine:line,endLine:line,totalLines:lines.length+1});
 assert.equal(item.writeGuidance,undefined);
 // The long synthetic fixture exercises a real compact hint, not a missing-field match.
 assert.equal(typeof item.writeHint,'string');
 assert(item.writeHint.length>0);
 return {body,preview:result.content};
}
try{
 const tagged=fixture('tagged'); const taggedBearer=token();
 const clean={...Object.fromEntries(Object.keys(process.env).map(k=>[k,undefined])),...tagged.env};
 released=await startHttpTestServer({root:stock,configPath:tagged.config,stateDir:tagged.state,token:taggedBearer,env:clean});
 const scoped=fixture('rust');const scopedBearer=token();
 const originalConfig=sha(scoped.config);
 const base=await launch(scoped,scopedBearer);
 const evidence=[];
 for(const line of expectedLines.keys()){
  const id='scoped-line-'+line;
  const reference=view(await read(released.base,taggedBearer,line,id),line);
  const actual=view(await read(base,scopedBearer,line,id),line);
  // Stock-only timing and operation identity describe its full fallback/job
  // runtime, not the bounded Rust read. Do not import or fabricate either.
  assert(!Object.hasOwn(reference.body,'skipped'));
  assert(!Object.hasOwn(actual.body,'timeline'));
  assert(!Object.hasOwn(actual.body,'operationId'));
  const {timeline,operationId,...referenceStable}=reference.body;
  assert.equal(typeof operationId,'string');
  assert.equal(typeof timeline,'object');
  const actualStable={...actual.body};
  const candidateSkipped=Object.hasOwn(actualStable,'skipped');
  if(candidateSkipped){
    assert.deepEqual(actualStable.skipped,[]);
    delete actualStable.skipped;
  }
  if(cli['expect-skipped-absent'])assert(!candidateSkipped,'stock compact payload omits empty skipped');
  assert.deepEqual(actualStable,referenceStable);
  assert.deepEqual(actual.preview,reference.preview);
  evidence.push({line,returnedUtf8Bytes:actual.body.items[0].returnedBytes,compactHintMatched:true,
    stableDataAndTextMatched:true,emptySkippedInCandidate:candidateSkipped,
    responseDrained:true,tcpClosed:true});
 }
 assert.equal(sha(scoped.file),bytesSha(text));
 assert.equal(sha(tagged.file),bytesSha(text));
 assert.equal(sha(scoped.config),originalConfig);
 const end=once(rust,'exit');rust.stdin.end();assert.deepEqual(await end,[0,null]);
 assert.equal(sha(service),expected);
 console.log(JSON.stringify({tag:commit,serviceSha256:expected,transport:'ordinary localhost JSON HTTP',
   positiveExactGrantCount:1,results:evidence,fixtureUnchanged:true,managedCleanEof:true,sourceChange:false},null,2));
}finally{
 if(rust&&rust.exitCode===null&&rust.signalCode===null){
  const done=once(rust,'exit');rust.kill('SIGTERM');await Promise.race([done,new Promise(r=>setTimeout(r,1500))]);
 }
 if(released)await stopHttpTestServer(released.child);
 rmSync(dir,{recursive:true,force:true});
}
