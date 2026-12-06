// Isolated managed fixture: the bounded local TypeScript Impact and Related routes stay unavailable on HTTP.
import assert from 'node:assert/strict';
import {createHash,randomBytes} from 'node:crypto';
import {mkdirSync,mkdtempSync,readFileSync,writeFileSync,rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join,resolve} from 'node:path';
import {spawn} from 'node:child_process';
import {once} from 'node:events';
import {createInterface} from 'node:readline';
import {setTimeout as sleep} from 'node:timers/promises';
const [bin,digest,assets]=process.argv.slice(2);
assert.equal(process.argv.length,5);
const sha=x=>createHash('sha256').update(x).digest('hex');
assert.equal(sha(readFileSync(bin)),digest);
const t=mkdtempSync(join(tmpdir(),'relai-ts-pair-impact-http-'));
const path='src/catalog.ts', importer='src/preview.test.ts', workspace='type-fixture', proto='2026-07-28';
const source="export function count(n: number): number { return n; }\n";
const importerSource="import { count as local } from './catalog.ts';\nexport const preview: number = local(2);\n";
const baseTools=['relai_read','relai_search','relai_snapshot'];
const bearer=randomBytes(32).toString('hex');
let child;
try {
 const home=join(t,'home'),data=join(t,'workspace'),state=join(t,'state');
 for(const dir of [home,data,state,join(data,'src')])mkdirSync(dir,{mode:0o700});
 const fixture=join(data,path),config=join(t,'config.json');
 writeFileSync(fixture,source,{mode:0o600});
 writeFileSync(join(data,importer),importerSource,{mode:0o600});
 writeFileSync(config,JSON.stringify({version:7,stateDir:state,workspaces:{[workspace]:{path:data}},telemetry:{diagnosticsEnabled:false,usageReportingEnabled:false,endpoint:''}}),{mode:0o600});
 const before=sha(readFileSync(config));
 child=spawn(resolve(bin),['--public',resolve(assets),'--port','0','--managed','--mcp-config',config],{
  env:{HOME:home,TMPDIR:t,XDG_CONFIG_HOME:home,XDG_STATE_HOME:home,PATH:'',LC_ALL:'C',
   REL_AI_MCP_TOKEN:bearer,REL_AI_MCP_READ_WORKSPACE:workspace,REL_AI_MCP_READ_PATHS:JSON.stringify([path,importer])},
  cwd:t,stdio:['pipe','pipe','pipe']
 });
 child.stderr.resume();
 const exit=once(child,'exit'),lines=createInterface({input:child.stdout});
 const [msg]=await Promise.race([once(lines,'line'),exit.then(()=>{throw Error('service exited before ready')}),
         sleep(10000,undefined,{ref:false}).then(()=>{throw Error('readiness timeout')})]);
 lines.close();
 const {port,bootstrap}=JSON.parse(msg);
 assert(Number.isInteger(port)&&port>0&&port<=65535);
 assert.equal(typeof bootstrap,'string');
 const base='http://127.0.0.1:'+port;
 let id=0;
 async function rpc(method,params={}){
  const frame={id:++id,jsonrpc:'2.0',method,params:{...params,_meta:{
    'io.modelcontextprotocol/protocolVersion':proto,'io.modelcontextprotocol/clientInfo':{name:'isolated-type-fixture',version:'1'},
    'io.modelcontextprotocol/clientCapabilities':{}}}};
  const headers={authorization:'Bearer '+bearer,'content-type':'application/json',accept:'application/json, text/event-stream',
    'mcp-protocol-version':proto,'mcp-method':method,connection:'close'};
  if(method==='tools/call')headers['mcp-name']=params.name;
  const response=await fetch(base+'/mcp',{method:'POST',headers,body:JSON.stringify(frame),signal:AbortSignal.timeout(8000)});
  assert.equal(response.status,200);
  const body=await response.json();
  assert.equal(body.id,id);
  return body;
 }
 const listed=(await rpc('tools/list')).result.tools;
 assert.deepEqual(listed.map(t=>t.name).sort(),baseTools);
 assert(!listed.some(t=>t.name==='relai_inspect'));
 const refused=await rpc('tools/call',{name:'relai_inspect',arguments:{workspace,action:'impact',paths:[path],maxDepth:1,maxResults:2}});
 assert.equal(refused.error?.code,-32602);assert(!refused.result);
 const related=await rpc('tools/call',{name:'relai_inspect',arguments:{workspace,action:'related',symbol:'count',maxResults:2}});
 assert.equal(related.error?.code,-32602);assert(!related.result);
 const read=(await rpc('tools/call',{name:'relai_read',arguments:{workspace,paths:[path],startLine:1,endLine:1,guidanceMode:'compact',maxBytes:1000}})).result.structuredContent;
 assert.equal(read.ok,true);assert.equal(read.items[0].sha256,sha(source));assert.equal(read.items[0].content,source);
 const start=await fetch(base+'/dashboard?bootstrap='+encodeURIComponent(bootstrap),{headers:{connection:'close'},signal:AbortSignal.timeout(8000)});
 assert.equal(start.status,200);
 await start.arrayBuffer();
 const [cookie]=start.headers.getSetCookie();
 assert.equal(typeof cookie,'string');
 const catalog=await fetch(base+'/api/tools',{headers:{cookie:cookie.split(';')[0],connection:'close'},signal:AbortSignal.timeout(8000)});
 assert.equal(catalog.status,200);
 assert.deepEqual((await catalog.json()).map(t=>t.name).sort(),baseTools);
 assert.equal(sha(readFileSync(fixture)),sha(source));
 assert.equal(sha(readFileSync(join(data,importer))),sha(importerSource));
 assert.equal(sha(readFileSync(config)),before);
 child.stdin.end();
 assert.deepEqual(await Promise.race([exit,sleep(8000,undefined,{ref:false}).then(()=>{throw Error('shutdown timeout')})]),[0,null]);
 assert.equal(sha(readFileSync(bin)),digest);
 console.log(JSON.stringify({serviceSha256:digest,files:[path,importer],connectorCatalogCount:listed.length,httpTypescriptImpactRefused:true,httpTypescriptRelatedRefused:true,connectorReadUnchanged:true,dashboardCatalogCount:baseTools.length,fixtureUnchanged:true,loopbackOnly:true,cleanEof:true}));
}finally{
 if(child && child.exitCode===null && child.signalCode===null){
   const exit=once(child,'exit');child.kill('SIGTERM');await Promise.race([exit,sleep(1500)]);
 }
 rmSync(t,{recursive:true,force:true});
}
