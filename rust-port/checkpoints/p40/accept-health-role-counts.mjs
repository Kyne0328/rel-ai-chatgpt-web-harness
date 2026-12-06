/** Live anonymous health and authorized read-only catalog-count contract. */
import assert from 'node:assert/strict';
import {createHash,randomBytes} from 'node:crypto';
import {once} from 'node:events';
import {spawn,spawnSync} from 'node:child_process';
import {mkdtempSync,mkdirSync,readFileSync,realpathSync,rmSync,writeFileSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {dirname,join,resolve} from 'node:path';
import {createInterface} from 'node:readline';
import {fileURLToPath,pathToFileURL} from 'node:url';
import {parseArgs} from 'node:util';

const d=dirname(fileURLToPath(import.meta.url));
const p=resolve(d,'..');
const migration=resolve(p,'../relai-rust-migration');
const cfg=parseArgs({options:{tag:{type:'string'},stock:{type:'string'},node:{type:'string'},
 service:{type:'string'},sha256:{type:'string'},assets:{type:'string'}}}).values;
const tag=resolve(cfg.tag||join(migration,'baseline-1.3.0'));
const stock=resolve(cfg.stock||join(migration,'baseline-run'));
const service=resolve(cfg.service||join(p,'p39-linked/relai-service'));
const assets=resolve(cfg.assets||join(p,'witness-p27/payload/usr/share/rel-ai-mcp/public'));
const expected=cfg.sha256||readFileSync(join(p,'p39-linked/SERVICE.sha256'),'utf8').trim();
if(cfg.node)assert.equal(realpathSync(cfg.node),realpathSync(process.execPath));
assert.equal(process.version,'v26.8.2');
const commit='d3fe775b8f61d858c6e205fba970bc4a21f43376';
const sha=p=>createHash('sha256').update(readFileSync(p)).digest('hex');
assert.equal(sha(service),expected);
assert.equal(spawnSync('/usr/bin/git',['-C',tag,'rev-parse','HEAD'],{encoding:'utf8'}).stdout.trim(),commit);
for(const f of ['bin/rel-ai-mcp-http.js','src/http/routes.ts','src/http/health.ts','src/core/health.ts','src/http/mcpTransport.ts','src/httpServer.ts','package-lock.json','test/helpers/http-test-server.mjs']){
 const original=spawnSync('/usr/bin/git',['-C',tag,'show','HEAD:'+f]);
 assert.equal(original.status,0,f);
 assert.deepEqual(original.stdout,readFileSync(join(stock,f)),f);
}
const {startHttpTestServer,localHttpFetch,stopHttpTestServer}=await import(pathToFileURL(join(stock,'test/helpers/http-test-server.mjs')));
const dir=mkdtempSync(join(tmpdir(),'relai-p40-health-public-'));
const child=[];
let released;
const token=()=>randomBytes(32).toString('hex');
const proto='2026-07-28';
const keys=['activeToolCount','auth','name','ok','serverStatus','toolManifestVersion','transports','version'];
const fixtureFileNames=['sample.txt','src/lib.rs','src/app.js','src/peer.ts'];
function fixture(mode){
 const home=join(dir,mode);
 const state=join(home,'state');
 const data=join(home,'workspace');
 for(const x of [home,state,data,join(data,'src')])mkdirSync(x,{mode:0o700});
 for(const f of fixtureFileNames)writeFileSync(join(data,f),'// synthetic fixture\n',{mode:0o600});
 const config=join(home,'config.json');
 writeFileSync(config,JSON.stringify({version:7,stateDir:state,workspaces:{fixture:{path:data}},
    telemetry:{diagnosticsEnabled:false,usageReportingEnabled:false,endpoint:''}})+'\n',{mode:0o600});
 const env={HOME:home,TMPDIR:dir,PATH:'/usr/bin:/bin',LC_ALL:'C',
   REL_AI_MCP_DISABLE_UPDATE_CHECK:'1',REL_AI_MCP_ISOLATED:'1',REL_AI_REDUCED_BACKGROUND_WORK:'1'};
 return {home,state,data,config,env,files:Object.fromEntries([config,...fixtureFileNames.map(n=>join(data,n))].map(x=>[x,sha(x)]))};
}
async function launch(profile,bearer,grant){
 const args=['--public',assets,'--port','0','--managed'];
 if(bearer)args.push('--mcp-config',profile.config);
 const env={...profile.env};
 if(bearer)env.REL_AI_MCP_TOKEN=bearer;
 if(grant)Object.assign(env,{REL_AI_MCP_READ_WORKSPACE:'fixture',REL_AI_MCP_READ_PATHS:JSON.stringify(grant)});
 const p=spawn(service,args,{env,cwd:profile.home,stdio:['pipe','pipe','pipe']});
 child.push(p); const reader=createInterface({input:p.stdout});
 const [line]=await Promise.race([once(reader,'line'),once(p,'exit').then(()=>{throw Error('backend exited before readiness')}),
    new Promise((_,reject)=>setTimeout(()=>reject(Error('readiness timeout')),10000).unref())]);
 reader.close();
 const {port}=JSON.parse(line);assert(Number.isInteger(port)&&port>0);
 return {base:'http://127.0.0.1:'+port,p};
}
async function health(base,credential){
 const r=await localHttpFetch(base+'/health',credential?{headers:{Authorization:'Bearer '+credential}}:{});
 assert.equal(r.status,200);
 assert.equal(r.headers.get('set-cookie'),null);
 assert.equal(r.headers.get('content-type'),'application/json; charset=utf-8');
 const body=await r.json();
 assert.deepEqual(Object.keys(body).sort(),keys);
 assert(Number.isSafeInteger(body.activeToolCount)&&body.activeToolCount>=0);
 return body;
}
async function tools(base,bearer){
 const r=await localHttpFetch(base+'/mcp',{method:'POST',headers:{
   Authorization:'Bearer '+bearer,'content-type':'application/json','accept':'application/json, text/event-stream',
   'mcp-protocol-version':proto,'mcp-method':'tools/list'},
   body:JSON.stringify({jsonrpc:'2.0',id:'read-only-mcp-count',method:'tools/list',params:{_meta:{
     'io.modelcontextprotocol/protocolVersion':proto,
     'io.modelcontextprotocol/clientInfo':{name:'isolated-count-fixture',version:'1'},
     'io.modelcontextprotocol/clientCapabilities':{}
   }}})});
 assert.equal(r.status,200);
 const body=await r.json();
 assert.equal(body.id,'read-only-mcp-count');
 assert(Array.isArray(body.result.tools));
 // Tool names from stock are compared only in-memory and not exposed in output.
 const names=body.result.tools.map(r=>r.name);
 assert.equal(new Set(names).size,names.length);
 return names;
}
async function close(p){
 const wait=once(p,'exit');
 p.stdin.end();assert.deepEqual(await wait,[0,null]);
}
try{
 const s=fixture('tag');const bearer=token();
 const clean={...Object.fromEntries(Object.keys(process.env).map(k=>[k,undefined])),...s.env};
 released=await startHttpTestServer({root:stock,configPath:s.config,stateDir:s.state,token:bearer,env:clean});
 const tagged=await health(released.base);
 const declared=await tools(released.base,bearer);
 assert.equal(tagged.activeToolCount,declared.length);
 assert.equal(tagged.auth,'bearer');assert.equal(tagged.serverStatus,'ready');
 assert(tagged.toolManifestVersion.length>0);
 const common=['ok','name','version','serverStatus','transports','auth'];
 const tests=[
   {label:'dashboard-only',mount:false,grant:null,count:0},
   {label:'bearer-no-grant',mount:true,grant:null,count:0},
   {label:'bearer-exact-text',mount:true,grant:['sample.txt'],count:3},
   {label:'bearer-exact-rust',mount:true,grant:['src/lib.rs'],count:4},
   {label:'bearer-mixed-labels',mount:true,grant:['src/app.js','src/peer.ts'],count:3},
 ];
 const scopes=[];
 for(const test of tests){
  const profile=fixture(test.label);
  const owner=test.mount?token():null;
  const target=await launch(profile,owner,test.grant);
  const h=await health(target.base);
  assert.equal(h.activeToolCount,test.count,test.label);
  assert.equal(h.toolManifestVersion,'',test.label);
  assert.equal(h.ok,true);
  assert.equal(h.name,tagged.name);assert.equal(h.version,tagged.version);
  if(test.mount){
   for(const key of common)assert.deepEqual(h[key],tagged[key],test.label+': '+key);
   assert.deepEqual(await health(target.base,owner),h,'public health must not vary by caller credentials');
   const mounted=await tools(target.base,owner);
   assert.equal(h.activeToolCount,mounted.length);
   assert(mounted.every(name=>declared.includes(name)));
  }else{
   assert.equal(h.serverStatus,'stopped');assert.equal(h.auth,'disabled');
   assert.deepEqual(h.transports,[]);
  }
  const again=await health(target.base);
  assert.deepEqual(again,h);
  await close(target.p);
  for(const [f,old] of Object.entries(profile.files))assert.equal(sha(f),old,test.label);
  scopes.push({name:test.label,anonymousStatus:h.serverStatus,activeToolCount:h.activeToolCount,
    matchesMountedCatalog:test.mount?true:null,manifestClaim:'absent'});
 }
 assert.equal(sha(service),expected);
 console.log(JSON.stringify({tag:commit,serviceSha256:expected,taggedMountedCount:tagged.activeToolCount,
  runtimeScopes:scopes,sourceChange:false,loopbackOnly:true,cleanEof:true,fixturesUnchanged:true},null,2));
}finally{
 for(const p of child)if(p.exitCode===null&&p.signalCode===null){const done=once(p,'exit');p.kill('SIGTERM');await Promise.race([done,new Promise(r=>setTimeout(r,1500))]);}
 if(released)await stopHttpTestServer(released.child);
 rmSync(dir,{recursive:true,force:true});
}
