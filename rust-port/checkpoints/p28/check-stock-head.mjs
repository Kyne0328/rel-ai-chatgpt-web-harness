import assert from 'node:assert/strict';
import {randomBytes, createHash} from 'node:crypto';
import {once} from 'node:events';
import {spawn, spawnSync} from 'node:child_process';
import {mkdtempSync,mkdirSync,rmSync,readFileSync,writeFileSync} from 'node:fs';
import {createInterface} from 'node:readline';
import {tmpdir} from 'node:os';
import {join,resolve} from 'node:path';
import {pathToFileURL} from 'node:url';
const [tag, stock, old, candidate, assets]=process.argv.slice(2).map(v=>resolve(v));
const commit='d3fe775b8f61d858c6e205fba970bc4a21f43376';
assert.equal(spawnSync('/usr/bin/git',['-C',tag,'rev-parse','HEAD'],{encoding:'utf8'}).stdout.trim(),commit);
for (const f of ['bin/rel-ai-mcp-http.js','src/http/routes.ts','src/http/health.ts','src/http/dashboardShell.ts','src/httpServer.ts','package-lock.json','test/helpers/http-test-server.mjs']) {
 assert.deepEqual(readFileSync(join(tag,f)),readFileSync(join(stock,f)),f);
}
const {startHttpTestServer,localHttpFetch,stopHttpTestServer}=await import(pathToFileURL(join(stock,'test/helpers/http-test-server.mjs')));
const dir=mkdtempSync(join(tmpdir(),'relai-recovered-head-')),home=join(dir,'home'),state=join(dir,'state');
for (const x of [home,state])mkdirSync(x,{mode:0o700});
const configPath=join(dir,'config.json');
writeFileSync(configPath,JSON.stringify({version:7,stateDir:state,workspaces:{},telemetry:{diagnosticsEnabled:false,usageReportingEnabled:false,endpoint:''}}),{mode:0o600});
const env={HOME:home,TMPDIR:dir,PATH:'/usr/bin:/bin',LC_ALL:'C',REL_AI_MCP_DISABLE_UPDATE_CHECK:'1',REL_AI_MCP_ISOLATED:'1',REL_AI_REDUCED_BACKGROUND_WORK:'1'};
const clean={...Object.fromEntries(Object.keys(process.env).map(k=>[k,undefined])),...env};
const children=[];
let baseline;
async function rust(binary){
 const p=spawn(binary,['--public',assets,'--port','0','--managed'],{env,cwd:dir,stdio:['pipe','pipe','pipe']});
 children.push(p);const reader=createInterface({input:p.stdout});
 const [line]=await Promise.race([once(reader,'line'),once(p,'exit').then(()=>{throw Error('Rust process exited before readiness')}),new Promise((_,reject)=>setTimeout(()=>reject(Error('Readiness timeout')),10000).unref())]);reader.close();
 const ready=JSON.parse(line);
 return {base:'http://127.0.0.1:'+ready.port,ready,p};
}
try {
 baseline=await startHttpTestServer({root:stock,configPath,stateDir:state,token:randomBytes(24).toString('hex'),env:clean});
 const before=await rust(old);const after=await rust(candidate);
 const results=[];
 for(const path of ['/health','/favicon.ico','/public/dashboard-app.js','/assets/relai-logo-192.png']){
  const check=async(base,method)=>{
   const r=await localHttpFetch(base+path,{method});return {status:r.status,type:r.headers.get('content-type'),bytes:(await r.arrayBuffer()).byteLength};
  };
  const s=await check(baseline.base,'HEAD'),b=await check(before.base,'HEAD'),a=await check(after.base,'HEAD'),g=await check(after.base,'GET');
  assert.equal(s.status,200,path);assert.equal(b.status,405,path);assert.equal(a.status,200,path);assert.equal(g.status,200,path);assert.equal(a.type,g.type,path);assert.equal(a.bytes,0,path);
  results.push({path,stock:s.status,old:b.status,candidate:a.status,bodyBytes:a.bytes});
 }
 for (const target of [before,after]) {
  const own=target.base+'/dashboard?bootstrap='+encodeURIComponent(target.ready.bootstrap);
  assert.equal((await localHttpFetch(own,{method:'HEAD'})).status,405);
  assert.equal((await localHttpFetch(own,{method:'GET'})).status,200);
  target.p.stdin.end();assert.equal((await once(target.p,'exit'))[0],0);
 }
 const sha=p=>createHash('sha256').update(readFileSync(p)).digest('hex');
 console.log(JSON.stringify({commit,candidate:sha(candidate),prior:sha(old),results,ordinaryDashboardGetUnchanged:true,managedShutdown:true}));
} finally {
 for (const p of children) if (p.exitCode===null && p.signalCode===null) {const done=once(p,'exit');p.kill('SIGTERM');await Promise.race([done,new Promise(r=>setTimeout(r,1500))]);}
 if(baseline)await stopHttpTestServer(baseline.child);
 rmSync(dir,{recursive:true,force:true});
}
