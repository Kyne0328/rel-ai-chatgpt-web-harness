/** Genuine local HTTP compact read over two exact grants and end-only windows. */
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
const service=resolve(cli.service||join(p,'p44-linked/relai-service'));
const assets=resolve(cli.assets||join(p,'witness-p27/payload/usr/share/rel-ai-mcp/public'));
const expected=cli.sha256||readFileSync(join(p,'p44-linked/SERVICE.sha256'),'utf8').trim();
if(cli.node)assert.equal(realpathSync(cli.node),realpathSync(process.execPath));
assert.equal(process.version,'v26.8.2');
const commit='d3fe775b8f61d858c6e205fba970bc4a21f43376';
const bytesSha=bytes=>createHash('sha256').update(bytes).digest('hex');
const sha=p=>bytesSha(readFileSync(p));
assert.equal(sha(service),expected);
assert.equal(spawnSync('/usr/bin/git',['-C',tag,'rev-parse','HEAD'],{encoding:'utf8'}).stdout.trim(),commit);
for(const f of ['bin/rel-ai-mcp-http.js','src/http/routes.ts','src/http/mcpTransport.ts','src/httpServer.ts','src/mcpServer.ts',
 'src/mcp/toolInvocation.js','src/localRepoBridge.ts','src/bridge/writeGuidance.js','src/tools/schema.ts','package-lock.json','test/helpers/http-test-server.mjs']){
 const original=spawnSync('/usr/bin/git',['-C',tag,'show','HEAD:'+f]);
 assert.equal(original.status,0,f);
 assert.deepEqual(original.stdout,readFileSync(join(stock,f)),f);
}
const {startHttpTestServer,stopHttpTestServer}=await import(pathToFileURL(join(stock,'test/helpers/http-test-server.mjs')));
const dir=mkdtempSync(join(tmpdir(),'relai-p45-http-compact-'));
let rust=null, released=null;
const token=()=>randomBytes(32).toString('hex');
const proto='2026-07-28';
const alias='two-file-http-fixture';

const big='notes/long.txt', small='notes/short.txt';
const bigRows=['First café 雪 🧪','Second naïve line',...Array.from({length:185},(_,i)=>'Long unselected synthetic row '+(i+3))];
const smallRows=['Overview: résumé','Fictional leaf Ω','Small unselected synthetic row'];
const dataByLabel=new Map([[big,{rows:bigRows,hasHint:true}],[small,{rows:smallRows,hasHint:false}]]);
const textByLabel=new Map([...dataByLabel].map(([path,{rows}])=>[path,Buffer.from(rows.join('\r\n')+'\r\n','utf8')]));
const cases=[
 {args:{paths:[small,big],endLine:2},wanted:[[small,2],[big,2]]},
 {args:{ranges:[{path:big,endLine:1},{path:small,endLine:2}]},wanted:[[big,1],[small,2]]},
];
function fixture(mode){
 const home=join(dir,mode);
 const state=join(home,'state');
 const data=join(home,'workspace');
 for(const x of [home,state,data,join(data,'notes')])mkdirSync(x,{mode:0o700});
 const files=[];
 for(const [label,content] of textByLabel){
  const file=join(data,label);
  writeFileSync(file,content,{mode:0o600});files.push(file);
 }
 const config=join(home,'config.json');
 writeFileSync(config,JSON.stringify({version:7,stateDir:state,workspaces:{[alias]:{path:data}},
    telemetry:{diagnosticsEnabled:false,usageReportingEnabled:false,endpoint:''}})+'\n',{mode:0o600});
 const env={HOME:home,TMPDIR:dir,PATH:'/usr/bin:/bin',LC_ALL:'C',
   REL_AI_MCP_DISABLE_UPDATE_CHECK:'1',REL_AI_MCP_ISOLATED:'1',REL_AI_REDUCED_BACKGROUND_WORK:'1'};
 return {home,state,data,config,files,env};
}
async function launch(profile,bearer){
 const args=['--public',assets,'--port','0','--managed','--mcp-config',profile.config];
 const env={...profile.env,REL_AI_MCP_TOKEN:bearer,REL_AI_MCP_READ_WORKSPACE:alias,
     REL_AI_MCP_READ_PATHS:JSON.stringify([small,big])};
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
function read(base,bearer,args,identifier){
 const body=Buffer.from(JSON.stringify({jsonrpc:'2.0',id:identifier,method:'tools/call',params:{
  name:'relai_read',
  arguments:{workspace:alias,maxBytes:1000,guidanceMode:'compact',...args},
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

function view(result,wanted){
 const body=result.structuredContent;
 assert.equal(body.ok,true);assert.equal(body.workspace,alias);
 assert.equal(body.requestedCount,2);assert.equal(body.returnedCount,2);
 assert.deepEqual(body.skipped??[],[]);
 assert.equal(body.items.length,2);
 for(const [j,[label,end]] of wanted.entries()){
  const {rows,hasHint}=dataByLabel.get(label), text=textByLabel.get(label);
  const item=body.items[j];
  assert.equal(item.type,'file');assert.equal(item.path,label);
  assert.equal(item.content,rows.slice(0,end).join('\r\n')+'\r\n');
  assert.equal(item.bytes,text.length);
  assert.equal(item.returnedBytes,Buffer.byteLength(item.content));
  assert.equal(item.sha256,bytesSha(text));
  assert.equal(item.truncated,false);
  assert.deepEqual(item.lineRange,{startLine:1,endLine:end,totalLines:rows.length+1});
  assert.equal(item.writeGuidance,undefined);
  if(hasHint)assert.equal(item.writeHint,'Large or interpolation-heavy file — prefer relai_edit with oldText/newText over a full rewrite.');
  else assert.equal(item.writeHint,undefined);
 }
 return {body,preview:result.content};
}
try{
 const tagged=fixture('tagged'); const taggedBearer=token();
 const clean={...Object.fromEntries(Object.keys(process.env).map(k=>[k,undefined])),...tagged.env};
 released=await startHttpTestServer({root:stock,configPath:tagged.config,stateDir:tagged.state,token:taggedBearer,env:clean});
 const scoped=fixture('rust');const scopedBearer=token();
 const originalConfig=sha(scoped.config),files=[...tagged.files,...scoped.files],before=files.map(sha);
 const base=await launch(scoped,scopedBearer);
 const evidence=[];
 for(const [i,{args,wanted}] of cases.entries()){
  const id='two-file-compact-'+i;
  const reference=view(await read(released.base,taggedBearer,args,id),wanted);
  const actual=view(await read(base,scopedBearer,args,id),wanted);
  assert(!Object.hasOwn(actual.body,'timeline'));
  assert(!Object.hasOwn(actual.body,'operationId'));
  const {timeline,operationId,...referenceStable}=reference.body;
  const actualStable={...actual.body};
  const referenceSkipped=Object.hasOwn(referenceStable,'skipped');
  const candidateSkipped=Object.hasOwn(actualStable,'skipped');
  if(referenceSkipped){assert.deepEqual(referenceStable.skipped,[]);delete referenceStable.skipped;}
  if(candidateSkipped){assert.deepEqual(actualStable.skipped,[]);delete actualStable.skipped;}
  if(cli['expect-skipped-absent'])assert(!candidateSkipped&&!referenceSkipped,'both wires must omit the empty field');
  assert.deepEqual(actualStable,referenceStable);
  assert.deepEqual(actual.preview,reference.preview);
  evidence.push({paths:args.paths===undefined?'orderedRanges':'endLineOnPathList',
    returnedUtf8Bytes:actual.body.items.map(item=>item.returnedBytes),compactHintMatched:true,
    stableDataAndTextMatched:true,emptySkippedInTagged:referenceSkipped,emptySkippedInCandidate:candidateSkipped,
    responseDrained:true,tcpClosed:true});
 }
 assert.deepEqual(files.map(sha),before);
 assert.equal(sha(scoped.config),originalConfig);
 const end=once(rust,'exit');rust.stdin.end();assert.deepEqual(await end,[0,null]);
 assert.equal(sha(service),expected);
 console.log(JSON.stringify({tag:commit,serviceSha256:expected,transport:'ordinary localhost JSON HTTP',
   positiveExactGrantCount:2,results:evidence,fixtureUnchanged:true,managedCleanEof:true,sourceChange:false},null,2));
}finally{
 if(rust&&rust.exitCode===null&&rust.signalCode===null){
  const done=once(rust,'exit');rust.kill('SIGTERM');await Promise.race([done,new Promise(r=>setTimeout(r,1500))]);
 }
 if(released)await stopHttpTestServer(released.child);
 rmSync(dir,{recursive:true,force:true});
}
