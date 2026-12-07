// Real 1.3.0 and linked candidate ordinary MCP on exact, synthetic source files.
import assert from 'node:assert/strict';
import fs from 'node:fs';import os from 'node:os';import path from 'node:path';
import {createHash} from 'node:crypto';import {spawnSync} from 'node:child_process';
import {pathToFileURL} from 'node:url';
const [tag,prepared,bin,binHash,mode,...tail]=process.argv.slice(2);
assert.equal(tail.length,0);assert(['candidate','control'].includes(mode));assert([tag,prepared,bin].every(path.isAbsolute));
const hash=b=>createHash('sha256').update(b).digest('hex');
const sha=f=>hash(fs.readFileSync(f));
const commit='d3fe775b8f61d858c6e205fba970bc4a21f43376';
const gEnv={PATH:'/usr/bin:/bin',LC_ALL:'C',GIT_CONFIG_NOSYSTEM:'1',GIT_CONFIG_GLOBAL:'/dev/null',GIT_OPTIONAL_LOCKS:'0'};
const git=args=>spawnSync('/usr/bin/git',args,{env:gEnv,maxBuffer:20*1024*1024});
assert.equal(sha(process.execPath),'8a22a371fd85aecf5411636574309f6380fbc42694aaf0651a089a8ef9c44e52');
assert.equal(sha(bin),binHash);assert.match(binHash,/^[a-f0-9]{64}$/);
assert.equal(git(['-C',tag,'rev-parse','HEAD']).stdout.toString().trim(),commit);
assert.equal(git(['-C',tag,'status','--porcelain','--untracked-files=all']).stdout.toString().trim(),'');
for(const file of ['bin/rel-ai-mcp.js','package-lock.json','src/bridge/search.js','src/bridge/searchContext.js','src/bridge/searchPlanner.js',
 'src/bridge/filesystemSearchCollectorWorker.js','src/safety.js','src/tools/actionRegistry.js','src/tools/outputSchemas.js','src/mcp/results.js',
 'test/helpers/mcp-client.mjs','test/helpers/http-mcp.mjs']){
 const get=git(['-C',tag,'show',commit+':'+file]);assert.equal(get.status,0,file);assert.equal(hash(get.stdout),sha(path.join(prepared,file)),file);
}
const {startMcpClient}=await import(pathToFileURL(path.join(prepared,'test/helpers/mcp-client.mjs')));
const {mcpBody}=await import(pathToFileURL(path.join(prepared,'test/helpers/http-mcp.mjs')));
const {default:Ajv}=await import(pathToFileURL(path.join(prepared,'node_modules/ajv/lib/ajv.js')));
const temp=fs.mkdtempSync(path.join(os.tmpdir(),'relai-sole-folded-utf8-'));
const [home,project,stockState,state]=['home','project','stock','rust'].map(d=>path.join(temp,d));
const alias='project-notes',cfg=path.join(temp,'rust.json'),stockCfg=path.join(temp,'stock.json');
const clean={...gEnv,HOME:home,TMPDIR:temp,XDG_CONFIG_HOME:home,XDG_STATE_HOME:home,REL_AI_MCP_DISABLE_UPDATE_CHECK:'1',
 REL_AI_MCP_ISOLATED:'1',REL_AI_REDUCED_BACKGROUND_WORK:'1'};
const clear=Object.fromEntries(Object.keys(process.env).map(k=>[k,undefined]));
const labels=['notes/release.txt','notes/translation.txt'],shadow='notes/not-granted.txt',ascii='notes/legacy.txt';
const files={
 [labels[0]]:['mise à jour café','CHECKPOINT équipe 東京','notes without token','Checkpoint 🧭 next','final notes',''].join('\r\n'),
 [labels[1]]:['更新 日本語','checkpoint versão ქართული','end','CHECKPOINT ετικέτα 😀 '+'z'.repeat(1650),'end'].join('\n'),
 [ascii]:'CHECKPOINT should remain a regular ASCII context\n'
};
const config=s=>JSON.stringify({version:7,stateDir:s,telemetry:{diagnosticsEnabled:false,usageReportingEnabled:false,endpoint:''},
 workspaces:{[alias]:{path:project,commands:{},testCommands:{}}}});
const base={workspace:alias,action:'text',mode:'context',fixed:true,ignoreCase:true,pattern:'checkpoint'};
const cases=[
 {...base,glob:labels[0]},
 {...base,glob:labels[1],maxBytes:1000,contextBefore:0,contextAfter:0,mergeOverlaps:false},
 {...base,glob:labels[0],maxResults:1},
 {...base,glob:labels[1],pattern:'pending approval'},
 {...base,glob:labels[0],pattern:'Checkpoint ',mergeOverlaps:false,contextAfter:0},
];
const controls=[{...base,glob:ascii},{...base,glob:labels[0],ignoreCase:false,pattern:'CHECKPOINT'}];
const req=args=>['tools/call',{name:'relai_search',arguments:args}];
function stable(r){
 assert.equal(r?.isError,false,JSON.stringify(r));assert(r.structuredContent);
 const {executed,execution,timeline,deadlineKind,terminationCertainty,...structuredContent}=r.structuredContent;
 return {content:r.content,structuredContent,isError:r.isError};
}
const denied=r=>assert(r.error&&[-32601,-32602].includes(r.error.code)&&!r.result,JSON.stringify(r));
function rust(frames,grant){
 const env={...clean,REL_AI_MCP_STATE_DIR:state};
 if(grant)Object.assign(env,{REL_AI_MCP_READ_WORKSPACE:alias,REL_AI_MCP_READ_PATHS:JSON.stringify(grant)});
 const input=frames.map(([method,params],i)=>mcpBody(i+1,method,params)).join('\n')+'\n';
 const p=spawnSync(bin,['--stdio','--config',cfg],{cwd:project,env,input,maxBuffer:2*1024*1024,encoding:'utf8',timeout:15000});
 assert.equal(p.status,0,p.error?.message||p.stderr);assert(!p.stdout.includes('UNGRANTED_FILE_CANARY'));
 const r=p.stdout.trim().split('\n').map(JSON.parse);assert.equal(frames.length,r.length);
 r.forEach((x,i)=>assert.equal(x.id,i+1));return r;
}
let client,stockCalls=0;
try{
 for(const d of [home,project,stockState,state,path.join(project,'notes')])fs.mkdirSync(d,{mode:0o700});
 for(const [p,s] of Object.entries(files))fs.writeFileSync(path.join(project,p),s,{mode:0o600});
 fs.writeFileSync(cfg,config(state),{mode:0o600});fs.writeFileSync(stockCfg,config(stockState),{mode:0o600});
 const expected=[];
 for(const provider of ['fallback','git']){
  if(provider==='git')assert.equal(git(['-C',project,'init','-q']).status,0);
  client=startMcpClient({root:prepared,configPath:stockCfg,env:{...clear,...clean,REL_AI_MCP_STATE_DIR:stockState},timeoutMs:25000});
  let id=1;client.initialize(id);await client.waitFor(id);
  const got=[];
  for(const a of [...cases,...controls]){client.call(++id,'relai_search',a);got.push(stable((await client.waitFor(id)).result));stockCalls++;}
  await client.close();client=null;
  if(provider==='git')assert.deepEqual(expected,got);else expected.push(...got);
 }
 assert.deepEqual(expected[0].structuredContent.matches.map(x=>x.text),['CHECKPOINT équipe 東京','Checkpoint 🧭 next']);
 assert.equal(expected[1].structuredContent.contextTruncated,true);
 assert.equal(expected[1].structuredContent.files[0].ranges[1].contentTruncated,true);
 assert.equal(expected[2].structuredContent.truncated,true);
 assert.equal(expected[3].structuredContent.matchCount,0);
 fs.writeFileSync(path.join(project,shadow),'CHECKPOINT UNGRANTED_FILE_CANARY\n');
 const tracked=[...Object.keys(files).map(f=>path.join(project,f)),path.join(project,shadow),cfg,stockCfg],before=tracked.map(sha);
 let matched=0,refused=0,continued=0;
 for(const [i,a] of [...cases,...controls].entries()){
  const newCase=i<cases.length;const [r]=rust([req(a)],[a.glob]);
  if(mode==='control'&&newCase){denied(r);refused++;continue;}
  const now=stable(r.result);assert.deepEqual(now,expected[i]);
  if(!newCase)continue;matched++;
  if(i>1)continue;
  const file=now.structuredContent.files[0],range=file.ranges[0];
  assert.equal(file.sha256,hash(files[file.path]));
  const bounds={path:file.path,startLine:range.matchLines[0],endLine:range.matchLines[0]};
  const [read]=rust([['tools/call',{name:'relai_read',arguments:{workspace:alias,ranges:[bounds],maxBytes:2000,guidanceMode:'none'}}]],[file.path]);
  const [item]=stable(read.result).structuredContent.items;
  const raw=(files[file.path].match(/[^\n]*\n|[^\n]+$/g)??[])[bounds.startLine-1];
  assert.equal(item.sha256,file.sha256);assert.equal(item.content,raw);assert.equal(item.returnedBytes,Buffer.byteLength(raw));
  assert.equal(item.lineRange.startLine,bounds.startLine);assert.equal(item.lineRange.endLine,bounds.endLine);continued++;
 }
 const [tool]=rust([['tools/list',{}]],[labels[0]]);
 const valid=new Ajv({strict:false}).compile(tool.result.tools.find(t=>t.name==='relai_search').inputSchema);
 assert([...cases,...controls].every(valid));
 const a=cases[0];
 const invalid=[{...a,glob:undefined},{...a,glob:'notes/**'},{...a,glob:shadow},{...a,mode:'auto'},
  {...a,mode:undefined,contextBefore:0},{...a,pattern:undefined,queries:['checkpoint','next']},{...a,pattern:'chÉckpoint'},
  {...a,pattern:'check\tpoint'},{...a,fixed:false},{...a,workspace:'other'},{...a,groupByFile:false}];
 rust(invalid.map(req),[a.glob]).forEach(denied);
 denied(rust([req(a)],null)[0]);denied(rust([req(a)],[...labels,shadow])[0]);
 const original=path.join(project,a.glob);
 const unsupported=['İ','ſ','K','ﬃ','ß','\r',Buffer.from([0xff]),'x'.repeat(17*1024)];
 for(const marker of unsupported){
   fs.writeFileSync(original,Buffer.concat([Buffer.from(files[a.glob]),Buffer.from(marker)]));
   denied(rust([req(a)],[a.glob])[0]);
 }
 fs.writeFileSync(original,files[a.glob]);
 const [compact]=rust([req({...a,mode:'compact'})],[a.glob]);assert(compact.error||compact.result?.isError);assert(!compact.result?.structuredContent?.matches?.length);
 assert.deepEqual(before,tracked.map(sha));assert.equal(sha(bin),binHash);
 console.log(JSON.stringify({commit,mode,binarySha256:binHash,stockCalls,gitAndFilesystemAgree:true,stableExactMatches:matched,
 priorRefusals:refused,retainedControls:controls.length,continuedExactReads:continued,failClosed:invalid.length+unsupported.length+3}));
}finally{await client?.close();fs.rmSync(temp,{recursive:true,force:true});}
