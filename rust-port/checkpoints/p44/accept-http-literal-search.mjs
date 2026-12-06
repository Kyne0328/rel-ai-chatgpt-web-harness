/** Ordinary HTTP fixed-literal Search compact projection against the delivered tag. */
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
const service=resolve(cli.service||join(p,'p43-linked/relai-service'));
const assets=resolve(cli.assets||join(p,'witness-p27/payload/usr/share/rel-ai-mcp/public'));
const expected=cli.sha256||readFileSync(join(p,'p43-linked/SERVICE.sha256'),'utf8').trim();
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
const alias='exact-search-fixture';
const label='notes/selected.txt';
const neighbor='notes/unselected.txt';
const literal='lit[*]';
const text=[
 'initial stock fixture',
 'café lit[*] first 🧪',
 'not part of exact fixture match: LIT[*]',
 'lit[*] second',
 'lit[*] third, café',
 'lit[*] fourth',
 'literal neighbors are local test data only',
].join('\n')+'\n';
const permitted={[label]:text};
const portFiles={...permitted,[neighbor]:'lit[*] invisible café shadow\n'};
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
function search(base,bearer,args,identifier){
 const body=Buffer.from(JSON.stringify({jsonrpc:'2.0',id:identifier,method:'tools/call',params:{
  name:'relai_search',
  arguments:{workspace:alias,action:'text',fixed:true,mode:'compact',...args},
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
    'mcp-method':'tools/call','mcp-name':'relai_search',connection:'close',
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
function view(result){
 const body=result.structuredContent;
 assert.equal(body.ok,true);assert.equal(body.workspace,alias);
 assert(Number.isSafeInteger(body.matchCount)&&body.matchCount>=0);
 assert(Array.isArray(body.matches??[]));
 return {body,text:result.content};
}
const cases=[
 {id:'literal',args:{pattern:literal,maxResults:20},lines:[2,4,5,6],count:4,truncated:false},
 {id:'exact-name',args:{pattern:literal,glob:label,maxResults:20},lines:[2,4,5,6],count:4,truncated:false},
 {id:'utf8',args:{pattern:'café',maxResults:20},lines:[2,5],count:2,truncated:false},
 {id:'truncated',args:{pattern:literal,maxResults:2},lines:[2,4],count:3,truncated:true},
 {id:'no-hit',args:{pattern:'absent literal',maxResults:2},lines:[],count:0,truncated:false}
];
try{
 const tagged=fixture('tagged',permitted);const taggedBearer=token();
 const clean={...Object.fromEntries(Object.keys(process.env).map(k=>[k,undefined])),...tagged.env};
 released=await startHttpTestServer({root:stock,configPath:tagged.config,stateDir:tagged.state,token:taggedBearer,env:clean});
 const scoped=fixture('rust',portFiles);const scopedBearer=token();const config=sha(scoped.config);
 const base=await launch(scoped,scopedBearer,[label]);
 const observed=[];
 for(const c of cases){
  const reference=view(await search(released.base,taggedBearer,c.args,c.id));
  const actual=view(await search(base,scopedBearer,c.args,c.id));
  assert.equal(actual.body.coverage,'explicitFileGrant');
  assert.equal(actual.body.scannedFiles,1);
  assert.equal(actual.body.unavailableFiles,0);
  assert.equal(actual.body.omittedGrantedPaths,0);
  assert.equal(actual.body.unsearchedGrantedFiles,0);
  assert(!(JSON.stringify(actual).includes(neighbor)));
  assert(!(JSON.stringify(actual).includes('invisible café shadow')));
  for(const data of [reference.body,actual.body]){
   assert.deepEqual((data.matches??[]).map(h=>h.line),c.lines,c.id);
   assert((data.matches??[]).every(h=>h.path===label),c.id);
   assert.equal(data.matchCount,c.count,c.id);
   assert.equal(data.truncated,c.truncated,c.id);
  }
  assert.deepEqual(actual.body.matches??[],reference.body.matches??[],c.id);
  assert.deepEqual(actual.text,reference.text,c.id);
  if(actual.body.matchCount>0)assert.equal(actual.body.next,reference.body.next,c.id);
  if(Object.hasOwn(actual.body,'pattern'))assert.equal(actual.body.pattern,c.args.pattern,c.id);
  if(Object.hasOwn(actual.body,'glob'))assert.equal(actual.body.glob,c.args.glob,c.id);
  observed.push({id:c.id,exactSharedMatchRows:(actual.body.matches??[]).length,
   reportedMatchCount:actual.body.matchCount,truncated:actual.body.truncated,
   scannedGrantedFiles:actual.body.scannedFiles,stableHumanTextMatched:true,
   patternEchoPresent:Object.hasOwn(actual.body,'pattern'),
   exactLabelEchoPresent:Object.hasOwn(actual.body,'glob'),
   emptyMatchArrayPresent:actual.body.matchCount===0&&Object.hasOwn(actual.body,'matches'),
   responseDrained:true,tcpClosed:true});
 }
 for(const profile of [tagged,scoped])
  for(const [file,original] of Object.entries(profile.files))assert.equal(sha(file),original);
 assert.equal(sha(scoped.config),config);
 const done=once(rust,'exit');rust.stdin.end();assert.deepEqual(await done,[0,null]);
 assert.equal(sha(service),expected);
 console.log(JSON.stringify({tag:commit,serviceSha256:expected,transport:'ordinary local HTTP',
   positiveCalls:cases.length,exactGrantCount:1,unselectedNeighborDisclosed:false,fixtureUnchanged:true,managedCleanEof:true,sourceChange:false,observed},null,2));
}finally{
 if(rust&&rust.exitCode===null&&rust.signalCode===null){
  const done=once(rust,'exit');rust.kill('SIGTERM');await Promise.race([done,new Promise(r=>setTimeout(r,1500))]);
 }
 if(released)await stopHttpTestServer(released.child);
 rmSync(dir,{recursive:true,force:true});
}
