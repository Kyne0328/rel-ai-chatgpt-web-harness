/** Tagged and Rust locally scoped directory Read display comparison. */
import assert from 'node:assert/strict';
import fs from 'node:fs';import os from 'node:os';import path from 'node:path';
import {pathToFileURL} from 'node:url';import {createHash} from 'node:crypto';import {spawnSync} from 'node:child_process';
const [tag,prepared,bin,binHash,mode]=process.argv.slice(2);
assert(['control','focused','candidate'].includes(mode));
const hash=b=>createHash('sha256').update(b).digest('hex');
const sha=p=>hash(fs.readFileSync(p));
const tagSha='d3fe775b8f61d858c6e205fba970bc4a21f43376';
const env={PATH:'/usr/bin:/bin',LC_ALL:'C',GIT_CONFIG_NOSYSTEM:'1',GIT_CONFIG_GLOBAL:'/dev/null',GIT_OPTIONAL_LOCKS:'0'};
const git=args=>spawnSync('/usr/bin/git',['-C',tag,...args],{env,maxBuffer:2*1024*1024});
assert.equal(sha(process.execPath),'8a22a371fd85aecf5411636574309f6380fbc42694aaf0651a089a8ef9c44e52');
assert.equal(sha(bin),binHash);assert.equal(git(['rev-parse','HEAD']).stdout.toString().trim(),tagSha);
for(const file of ['src/localRepoBridge.ts','src/safety.js','src/tools/actionRegistry.js','bin/rel-ai-mcp.js','package-lock.json',
 'test/helpers/mcp-client.mjs','test/helpers/http-mcp.mjs']){
 const ref=git(['show',tagSha+':'+file]);assert.equal(ref.status,0,file);assert.equal(hash(ref.stdout),sha(path.join(prepared,file)),file);
}
const {startMcpClient}=await import(pathToFileURL(path.join(prepared,'test/helpers/mcp-client.mjs')));
const {mcpBody}=await import(pathToFileURL(path.join(prepared,'test/helpers/http-mcp.mjs')));
const t=fs.mkdtempSync(path.join(os.tmpdir(),'relai-p62-dot-dir-'));
const [home,project,stockState,state]=['home','project','stock','rust'].map(x=>path.join(t,x));
const stockCfg=path.join(t,'stock.json'),cfg=path.join(t,'rust.json'),workspace='fixture';
const ours=['docs/.editorconfig','docs/.well-known/Zulu.txt','docs/.well-known/alpha.txt','docs/-leading.txt',
 'docs/_leading.txt','docs/README.md','docs/alpha.txt','plain/README.md','plain/zulu.txt','plain/alpha.txt'];
const forbidden=['docs/.env','docs/.agents/local.txt'];
const canary='docs/000-ungranted.txt';
const weight=c=>({'_':0,'-':1,'.':2}[c]??c.toLowerCase().charCodeAt(0));
const ordinal=(x,y)=>x<y?-1:x>y?1:0;
function compareAscii(a,b){
 for(let i=0;i<Math.min(a.length,b.length);i++){const d=weight(a[i])-weight(b[i]);if(d)return Math.sign(d);}
 return ordinal(a.length,b.length)||ordinal(b,a);
}
const corpus=[];
for(const a of 'aAZz09_-')for(const b of 'mNxX19_-'){
 corpus.push(a+b+'.txt','.'+a+b+'.txt');
}
for(const a of corpus)for(const b of corpus)assert.equal(compareAscii(a,b),Math.sign(a.localeCompare(b)),a+' / '+b);
const rows=x=>x.map(({type,path,files,fileCount,skipped,truncated})=>({type,path,files,fileCount,skipped,truncated}));
const clean={...env,HOME:home,TMPDIR:t,REL_AI_MCP_DISABLE_UPDATE_CHECK:'1',REL_AI_MCP_ISOLATED:'1',REL_AI_REDUCED_BACKGROUND_WORK:'1'};
const write=(f,body)=>{fs.mkdirSync(path.dirname(f),{recursive:true,mode:0o700});fs.writeFileSync(f,body,{mode:0o600});};
let stock,i=0;
try {
 for(const p of [home,project,stockState,state])fs.mkdirSync(p,{mode:0o700});
 for(const a of ours)write(path.join(project,a),'synthetic ordinary documentation\n');
 for(const [f,stateDir] of [[stockCfg,stockState],[cfg,state]])write(f,JSON.stringify({version:7,stateDir,
   telemetry:{diagnosticsEnabled:false,usageReportingEnabled:false,endpoint:''},
   workspaces:{[workspace]:{path:project,commands:{},testCommands:{}}}}));
 const clear=Object.fromEntries(Object.keys(process.env).map(k=>[k,undefined]));
 stock=startMcpClient({root:prepared,configPath:stockCfg,env:{...clear,...clean,REL_AI_MCP_STATE_DIR:stockState},timeoutMs:15000});
 stock.initialize(++i);await stock.waitFor(i);
 const queries=[{paths:['docs'],maxEntries:20},{paths:['docs','docs/.well-known'],maxEntries:12.5},{paths:['plain'],maxEntries:20}]
   .map(a=>({...a,workspace,guidanceMode:'none'}));
 const expected=[];
 for(const q of queries){
  stock.call(++i,'relai_read',q);const r=(await stock.waitFor(i)).result;
  assert.equal(r?.isError,false,JSON.stringify(r));expected.push(rows(r.structuredContent.items));
 }
 await stock.close();stock=null;
 for(const a of [...forbidden,canary])write(path.join(project,a),'RELAI_SCOPE_CANARY\n');
 const saved=[cfg,stockCfg,...[...ours,...forbidden,canary].map(a=>path.join(project,a))],before=saved.map(sha);
 const capped=[2,7].map(maxEntries=>({paths:['docs'],workspace,guidanceMode:'none',maxEntries}));
 for(const [n,args] of [...queries,...capped].entries()){
  const grant=[...ours,...forbidden];
  const focus=mode==='focused',body=focus?{args,grant}:mcpBody(1,'tools/call',{name:'relai_read',arguments:args});
  const r=spawnSync(bin,focus?[]:['--stdio','--config',cfg],{cwd:project,env:{...clean,REL_AI_MCP_STATE_DIR:state,
    REL_AI_MCP_READ_WORKSPACE:workspace,REL_AI_MCP_READ_PATHS:JSON.stringify(grant)},input:(focus?JSON.stringify(body):body)+'\n',
    encoding:'utf8',timeout:10000,maxBuffer:256*1024});
  assert.equal(r.status,0,r.stderr||r.error?.message);assert(!r.stdout.includes('RELAI_SCOPE_CANARY'));
  const packet=JSON.parse(r.stdout);const items=focus?packet:packet.result.structuredContent.items;
  for(const v of items){
   assert.equal(v.coverage,'explicitFileGrantLabels');assert.equal(v.complete,false);
   const allowed=ours.filter(x=>x.startsWith(v.path+'/')).sort();
   assert.deepEqual(v.files.slice().sort(),allowed.slice(0,args.maxEntries));
   assert.deepEqual(v.skipped,[]);assert.equal(v.truncated,allowed.length>args.maxEntries);assert.equal(v.content,undefined);
   if(n>=queries.length)assert.deepEqual(v.files,allowed.slice(0,args.maxEntries));
  }
  if(n<queries.length){
   if(mode==='control'&&n<2)assert.notDeepEqual(rows(items),expected[n]);
   else assert.deepEqual(rows(items),expected[n]);
  }
 }
 assert.deepEqual(before,saved.map(sha));assert.equal(sha(bin),binHash);
 console.log(JSON.stringify({mode,tagSha,serviceOrFocusSha:binHash,taggedCalls:3,positiveLeadingDot:2,
   existingPlainControl:1,cappedSelectionsUnchanged:capped.length,collationPairs:corpus.length**2,oldDisplayMismatches:mode==='control'?2:0,protectedAndUngrantExcluded:true,fileHashesUnchanged:true}));
} finally {await stock?.close();fs.rmSync(t,{recursive:true,force:true});}
