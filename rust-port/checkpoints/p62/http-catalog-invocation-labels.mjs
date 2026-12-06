/** Modern HTTP catalog invocation labels are presentation-only and executable grants stay exact. */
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
 service:{type:'string'},sha256:{type:'string'},assets:{type:'string'},prior:{type:'boolean'}}}).values;
const tag=resolve(cli.tag||join(migration,'baseline-1.3.0'));
const stock=resolve(cli.stock||join(migration,'baseline-run'));
const service=resolve(cli.service||join(p,'p61-linked/relai-service'));
const assets=resolve(cli.assets||join(p,'witness-p27/payload/usr/share/rel-ai-mcp/public'));
const expected=cli.sha256||readFileSync(join(p,'p61-linked/SERVICE.sha256'),'utf8').trim();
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
const dir=mkdtempSync(join(tmpdir(),'relai-http-catalog-labels-'));
let rust=null, released=null;
const token=()=>randomBytes(32).toString('hex');
const proto='2026-07-28';
const alias='http-catalog-fixture';
const target='notes/selected.txt', peer='notes/peer.txt', hidden='notes/not-granted.txt';
const marker='review café [ready]';
const source='opening\r\n'+marker+'\r\nclosing\r\n';
const granted={[target]:source,[peer]:'Another '+marker+'\n'};
const keys=['openai/toolInvocation/invoking','openai/toolInvocation/invoked'];
const expectedLabels={
 relai_snapshot:['Scanning repository…','Repository scanned'],
 relai_read:['Reading repository…','Repository read'],
 relai_search:['Searching repository…','Repository searched'],
};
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
async function chain(base,bearer,role){
 const listing=await call(base,bearer,null,{},role+'-catalog');
 const names=Object.keys(expectedLabels);
 const all=listing.tools.map(t=>t.name);
 const local=role==='candidate';
 if(local)assert.deepEqual(all,['relai_read','relai_snapshot','relai_search']);
 const strings={},selected={};
 for(const name of names){
   const matches=listing.tools.filter(t=>t.name===name);
   assert.equal(matches.length,1);selected[name]=matches[0];
   const metadata=matches[0]._meta??{};
   strings[name]=keys.map(key=>metadata[key]??null);
   assert.deepEqual(strings[name],local&&cli.prior?[null,null]:expectedLabels[name]);
   if(local){
     assert.deepEqual(Object.keys(metadata).sort(),cli.prior?[]:[...keys].sort());
     assert.equal(matches[0].annotations.readOnlyHint,true);
     assert(!Object.hasOwn(matches[0],'securitySchemes'));
   }
 }
 const inventory=checks(await call(base,bearer,selected.relai_snapshot.name,{includeFiles:true},role+'-snapshot'));
 assert.deepEqual(inventory.files,[peer,target]);
 const chosen=inventory.files.find(path=>path===target);
 const read=checks(await call(base,bearer,selected.relai_read.name,{paths:[chosen],startLine:2,endLine:2,maxBytes:1000,guidanceMode:'none'},role+'-read'));
 const [item]=read.items;
 assert.equal(read.returnedCount,1);assert.equal(item.path,chosen);assert.equal(item.sha256,bytesSha(Buffer.from(source)));
 assert.equal(item.content,marker+'\r\n');assert.equal(item.returnedBytes,Buffer.byteLength(item.content));
 const search=await call(base,bearer,selected.relai_search.name,{action:'text',mode:'compact',fixed:true,
   pattern:item.content.slice(0,-2),glob:item.path,maxResults:5},role+'-search');
 const hit=checks(search);
 assert.deepEqual(hit.matches,[{path:chosen,line:2,text:marker}]);assert.equal(hit.truncated,false);
 if(local){assert.equal(inventory.coverage,'explicitFileGrant');assert.equal(inventory.grantedFiles,2);assert.equal(hit.scannedFiles,1);}
 assert(!JSON.stringify([inventory,read,search]).includes(hidden));
 return {strings,all,hit:hit.matches,searchText:search.content,item};
}
try{
 const tagged=fixture('tagged',granted),taggedBearer=token();
 const clean={...Object.fromEntries(Object.keys(process.env).map(key=>[key,undefined])),...tagged.env};
 released=await startHttpTestServer({root:stock,configPath:tagged.config,stateDir:tagged.state,token:taggedBearer,env:clean});
 const scoped=fixture('candidate',{...granted,[hidden]:source}),scopedBearer=token();
 const profiles=[tagged,scoped],configs=profiles.map(p=>sha(p.config));
 const base=await launch(scoped,scopedBearer,Object.keys(granted));
 const ref=await chain(released.base,taggedBearer,'tagged'),actual=await chain(base,scopedBearer,'candidate');
 if(!cli.prior)assert.deepEqual(actual.strings,ref.strings);
 assert.deepEqual(actual.hit,ref.hit);assert.deepEqual(actual.searchText,ref.searchText);
 for(const field of ['path','content','bytes','sha256','returnedBytes','lineRange','truncated'])assert.deepEqual(actual.item[field],ref.item[field],field);
 for(const profile of profiles)for(const [p,before] of Object.entries(profile.files))assert.equal(sha(p),before);
 assert.deepEqual(profiles.map(p=>sha(p.config)),configs);
 const closed=once(rust,'exit');rust.stdin.end();assert.deepEqual(await closed,[0,null]);assert.equal(sha(service),expected);
 console.log(JSON.stringify({tag:commit,serviceSha256:expected,mode:cli.prior?'prior':'candidate',positiveAuthenticatedModernHttpRequests:8,
   stockStatusStrings:ref.strings,candidateStatusStrings:actual.strings,candidateToolNames:actual.all,
   exactReturnedPathAndLineScanned:true,exactReadBytes:actual.item.returnedBytes,matchedLine:actual.hit[0].line,
   ungrantedSiblingExcluded:true,fixturesUnchanged:true},null,2));
}finally{
 if(rust&&rust.exitCode===null&&rust.signalCode===null){
  const done=once(rust,'exit');rust.kill('SIGTERM');await Promise.race([done,new Promise(r=>setTimeout(r,1500))]);
 }
 if(released)await stopHttpTestServer(released.child);
 rmSync(dir,{recursive:true,force:true});
}
