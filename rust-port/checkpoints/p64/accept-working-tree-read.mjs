// Ordinary exact Read must identify the working tree, not the staged index or an ignore rule.
import assert from 'node:assert/strict';
import {createHash} from 'node:crypto';
import {spawn,spawnSync} from 'node:child_process';
import {once} from 'node:events';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import {createInterface} from 'node:readline';
const [tag,prepared,service,pin,mode='candidate']=process.argv.slice(2);
assert.equal(mode,'candidate');
assert.equal(process.version,'v26.8.2');
const digest=x=>createHash('sha256').update(x).digest('hex');
assert.equal(digest(fs.readFileSync(service)),pin);
const tagged='d3fe775b8f61d858c6e205fba970bc4a21f43376';
const git=(...argv)=>spawnSync('/usr/bin/git',['-C',tag,...argv],{env:{PATH:'/usr/bin:/bin',GIT_CONFIG_NOSYSTEM:'1',GIT_CONFIG_GLOBAL:'/dev/null',GIT_OPTIONAL_LOCKS:'0',LC_ALL:'C'},maxBuffer:8*1024*1024});
assert.equal(git('rev-parse','HEAD').stdout.toString().trim(),tagged);
for(const file of ['src/localRepoBridge.ts','src/safety.js','src/bridge/writeGuidance.js','src/mcpServer.ts','src/mcp/toolInvocation.js','src/tools/actionRegistry.js','bin/rel-ai-mcp.js','package-lock.json']){
 const x=git('show',tagged+':'+file);assert.equal(x.status,0,file);assert.deepEqual(x.stdout,fs.readFileSync(path.join(prepared,file)),file);
}
const root=fs.mkdtempSync(path.join(os.tmpdir(),'relai-worktree-read-')),alias='bom-continue-fixture';
const guard=path.join(root,'guard.mjs');
// Use a fixture-only PATH/profile and disable networking in the tagged reference.
fs.writeFileSync(guard,`import net from 'node:net';import tls from 'node:tls';import http from 'node:http';import https from 'node:https';import dgram from 'node:dgram';import {syncBuiltinESMExports} from 'node:module';const deny=()=>{throw Object.assign(new Error('external effects disabled in fixture'),{code:'ENOENT'})};net.Socket.prototype.connect=net.createConnection=net.connect=tls.connect=http.get=http.request=https.get=https.request=dgram.createSocket=globalThis.fetch=deny;syncBuiltinESMExports();`,{mode:0o600});
const labels=['src/alpha.txt','notes/local.txt'];
const [a,b]=labels;
const rows={
 [a]:['working intro','Working café 🧭','working third',''],
 [b]:['ignored intro','Ignored 雪 result','ignored third','']
};
const selected=Object.fromEntries(labels.map(p=>[p,rows[p].join('\r\n')]));
const staged='index intro\nStaged marker not current\nindex third\n';
const shadow='unlisted-project-file.txt';
function makeFixture(kind,more={}){
 const home=fs.mkdtempSync(path.join(root,kind+'-')),work=path.join(home,'project'),state=path.join(home,'state'),config=path.join(home,'config.json');
 for(const p of [work,state])fs.mkdirSync(p,{mode:0o700});
 const inputs=[];
 const gitLocal=(args,wanted=0)=>{
  const command=spawnSync('/usr/bin/git',['-C',work,'-c','core.hooksPath=/dev/null',...args],{
      env:{PATH:'/usr/bin:/bin',HOME:home,XDG_CONFIG_HOME:home,LC_ALL:'C',
          GIT_CONFIG_NOSYSTEM:'1',GIT_CONFIG_GLOBAL:'/dev/null',GIT_OPTIONAL_LOCKS:'0'},
      maxBuffer:2*1024*1024
  });
  assert.equal(command.status,wanted,command.stderr.toString());return command.stdout;
 };
 gitLocal(['init','-q','--template=']);
 for(const [key,body] of Object.entries({...selected,...more,...(kind==='rust'?{[shadow]:'UNGRANTED_SOURCE_MARKER\n'}:{})})){
  const p=path.join(work,key);fs.mkdirSync(path.dirname(p),{recursive:true,mode:0o700});fs.writeFileSync(p,body,{mode:0o600});inputs.push(p);
 }
 const ignores=path.join(work,'.gitignore');fs.writeFileSync(ignores,b+'\n',{mode:0o600});inputs.push(ignores);
 const target=path.join(work,a);
 fs.writeFileSync(target,staged,{mode:0o600});gitLocal(['add','--',a]);
 fs.writeFileSync(target,selected[a],{mode:0o600});
 const index=path.join(work,'.git','index');inputs.push(index);
 const indexText=()=>gitLocal(['show',':'+a]).toString('utf8');
 assert.equal(indexText(),staged);
 assert.equal(gitLocal(['check-ignore','--',b]).toString('utf8'),b+'\n');
 assert.equal(gitLocal(['ls-files','--',b]).length,0);
 fs.writeFileSync(config,JSON.stringify({version:7,stateDir:state,telemetry:{diagnosticsEnabled:false,usageReportingEnabled:false,endpoint:''},workspaces:{[alias]:{path:work,commands:{},testCommands:{}}}}),{mode:0o600});
 inputs.push(config);const sums=inputs.map(p=>digest(fs.readFileSync(p)));
 return {home,work,state,config,unchanged:()=>{
   assert.deepEqual(inputs.map(p=>digest(fs.readFileSync(p))),sums);
   assert.equal(indexText(),staged);
 }};
}
async function run(kind,f,grant,callback){
 const env={HOME:f.home,TMPDIR:root,PATH:'',LC_ALL:'C',XDG_CONFIG_HOME:f.home,XDG_STATE_HOME:f.home,REL_AI_MCP_CONFIG:f.config,
 REL_AI_MCP_STATE_DIR:f.state,REL_AI_MCP_DISABLE_UPDATE_CHECK:'1',REL_AI_MCP_ISOLATED:'1',REL_AI_REDUCED_BACKGROUND_WORK:'1'};
 if(kind==='stock')env.NODE_OPTIONS='--import='+guard;
 else if(grant)Object.assign(env,{REL_AI_MCP_READ_WORKSPACE:alias,REL_AI_MCP_READ_PATHS:JSON.stringify(grant)});
 const child=spawn(kind==='stock'?process.execPath:service,kind==='stock'?[path.join(prepared,'bin/rel-ai-mcp.js')]:['--stdio','--config',f.config],{cwd:f.work,env,stdio:['pipe','pipe','pipe']});
 const lines=createInterface({input:child.stdout}),iterator=lines[Symbol.asyncIterator]();let id=0,errors='',timeout=false;
 child.stderr.on('data',chunk=>errors+=chunk.toString().slice(0,1000));
 const timer=setTimeout(()=>{timeout=true;child.kill();},18000),closed=once(child,'close');
 async function call(name,args={}){
  const method=name?'tools/call':'server/discover',params=name?{name,arguments:args}:{};
  params._meta={'io.modelcontextprotocol/protocolVersion':'2026-07-28','io.modelcontextprotocol/clientInfo':{name:'fixture',version:'1'},'io.modelcontextprotocol/clientCapabilities':{}};
  child.stdin.write(JSON.stringify({jsonrpc:'2.0',id:++id,method,params})+'\n');
  const row=await iterator.next();assert(!row.done,timeout?'stdio timed out':errors);
  const parsed=JSON.parse(row.value);assert.equal(parsed.id,id);
  return parsed;
 }
 try{
  const init=await call();assert(init.result,JSON.stringify(init));
  const result=await callback(call);child.stdin.end();
  const [code]=await closed;assert.equal(code,0,errors);f.unchanged();return result;
 }finally{clearTimeout(timer);if(child.exitCode==null&&!child.killed)child.kill();lines.close();}
}
const body=reply=>{assert(!reply.error&&!reply.result?.isError,JSON.stringify(reply));assert(reply.result.structuredContent?.ok);return reply.result.structuredContent;};
const staticReply=reply=>{
 const {timeline,executed,deadlineKind,terminationCertainty,...structuredContent}=body(reply);
 return {content:reply.result.content,isError:reply.result.isError,structuredContent};
};
const which=(p,line)=>({path:p,startLine:line,endLine:line});
function check(row,p,text){
 assert.equal(row.path,p);assert.equal(row.content,text);
 assert.equal(row.bytes,Buffer.byteLength(selected[p]));assert.equal(row.sha256,digest(selected[p]));
 assert.equal(row.returnedBytes,Buffer.byteLength(text));
 assert.equal(row.truncated,false);assert.equal(row.lineCount,rows[p].length);
 assert.notEqual(row.sha256,digest(staged));
}
async function flow(kind){
 return run(kind,makeFixture(kind),labels,async call=>{
   const base={workspace:alias,guidanceMode:'none',maxBytes:1000};
   const paths=[b,a];
   const initial=staticReply(await call('relai_read',{...base,paths}));
   assert(!JSON.stringify(initial).includes('Staged marker not current'));
   assert.deepEqual(initial.structuredContent.skipped,[]);
   assert.equal(initial.structuredContent.returnedCount,2);
   const ids=initial.structuredContent.items;
   for(const [i,p] of paths.entries())check(ids[i],p,selected[p]);
   // Build the new selector from the receipts, not fixture path constants.
   const ranges=ids.slice().reverse().map(r=>which(r.path,2));
   const follow=staticReply(await call('relai_read',{...base,ranges}));
   assert.deepEqual(follow.structuredContent.skipped,[]);
   assert.equal(follow.structuredContent.returnedCount,2);
   for(const [i,{path:p}] of ranges.entries()){
    const r=follow.structuredContent.items[i];check(r,p,rows[p][1]+'\r\n');
    assert.equal(r.sha256,ids.find(id=>id.path===p).sha256);
    assert.deepEqual(r.lineRange,{startLine:2,endLine:2,totalLines:rows[p].length});
   }
   if(kind==='rust'){
    const denied=await call('relai_read',{...base,ranges:[ranges[0],which(shadow,1)]});
    assert(denied.error||denied.result?.isError);assert(!denied.result?.structuredContent?.items?.length);
    assert(!JSON.stringify(denied).includes('UNGRANTED_SOURCE_MARKER'));
   }
   return [initial,follow];
 });
}
try{
 const reference=await flow('stock'),candidate=await flow('rust');assert.deepEqual(candidate,reference);
 assert.equal(digest(fs.readFileSync(service)),pin);
 console.log(JSON.stringify({tagged,mode,serviceSha256:pin,sameSessionCallsPerTransport:2,exactFileReceipts:4,
  workingTreeHashNotIndex:true,explicitIgnoredFileReadable:true,indexAndFilesUnchanged:true,
  workingTreeCRLFAndUnicodeExact:true,mixedGrantDenied:1}));
}finally{fs.rmSync(root,{recursive:true,force:true});}
