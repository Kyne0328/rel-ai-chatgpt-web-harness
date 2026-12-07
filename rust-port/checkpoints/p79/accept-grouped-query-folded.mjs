// Differential application stdio replay against pinned Rel.AI 1.3.0, offline and disposable.
import assert from 'node:assert/strict';
import fs from 'node:fs';import os from 'node:os';import path from 'node:path';
import {createHash} from 'node:crypto';import {spawnSync} from 'node:child_process';import {pathToFileURL} from 'node:url';
const [tag,prepared,bin,binHash,mode,...remaining]=process.argv.slice(2);
assert.equal(remaining.length,0);
assert(['control','candidate'].includes(mode)&&[tag,prepared,bin].every(path.isAbsolute));
const hash=x=>createHash('sha256').update(x).digest('hex');
const sha=f=>hash(fs.readFileSync(f));
const tagSha='d3fe775b8f61d858c6e205fba970bc4a21f43376';
const gEnv={PATH:'/usr/bin:/bin',LC_ALL:'C',GIT_CONFIG_NOSYSTEM:'1',GIT_CONFIG_GLOBAL:'/dev/null',GIT_OPTIONAL_LOCKS:'0'};
const git=(args)=>spawnSync('/usr/bin/git',args,{env:gEnv,maxBuffer:20*1024*1024});
assert.equal(sha(process.execPath),'8a22a371fd85aecf5411636574309f6380fbc42694aaf0651a089a8ef9c44e52');
assert.equal(sha(bin),binHash);assert.match(binHash,/^[a-f0-9]{64}$/);
assert.equal(git(['-C',tag,'rev-parse','HEAD']).stdout.toString().trim(),tagSha);
assert.equal(git(['-C',tag,'status','--porcelain','--untracked-files=all']).stdout.toString().trim(),'');
for(const p of ['bin/rel-ai-mcp.js','package-lock.json','src/bridge/search.js','src/bridge/queryBatch.js',
 'src/bridge/searchPlanner.js','src/tools/actionRegistry.js','src/mcp/results.js','test/helpers/mcp-client.mjs','test/helpers/http-mcp.mjs']){
 const b=git(['-C',tag,'show',tagSha+':'+p]);assert.equal(b.status,0,p);assert.equal(hash(b.stdout),sha(path.join(prepared,p)),p);
}
const {startMcpClient}=await import(pathToFileURL(path.join(prepared,'test/helpers/mcp-client.mjs')));
const {mcpBody}=await import(pathToFileURL(path.join(prepared,'test/helpers/http-mcp.mjs')));
const {default:Ajv}=await import(pathToFileURL(path.join(prepared,'node_modules/ajv/lib/ajv.js')));
const temp=fs.mkdtempSync(path.join(os.tmpdir(),'relai-p75-grouped-query-folded-'));
const [home,project,oldState,newState]=['home','project','old','new'].map(p=>path.join(temp,p));
const workspace='batch-compact-navigation',labels=['docs/alpha.tsv','docs0/beta.tsv'];
const releaseOnly=path.join(temp,'release.json'),cfg=path.join(temp,'config.json');
const appEnv={...gEnv,HOME:home,TMPDIR:temp,XDG_CONFIG_HOME:home,XDG_STATE_HOME:home,REL_AI_MCP_DISABLE_UPDATE_CHECK:'1',
 REL_AI_MCP_ISOLATED:'1',REL_AI_REDUCED_BACKGROUND_WORK:'1'};
const clear=Object.fromEntries(Object.keys(process.env).map(k=>[k,undefined]));
const contents=[
 'RED '.padEnd(850,'r')+'\r\nRed\tBLUE\t1\r\n\tblUE\r\n'+'border '.padEnd(850,'z')+'\r\n'+'BlUE end\r\n',
 'red\tgreen\t9\nred blue\t2\n\tRED\tblUE\t3\n'
];
const base={workspace,action:'text',mode:'context',glob:labels[0],fixed:true,ignoreCase:true,queries:['red','blue']};
const cases=[
 {...base,maxResults:1},
 {...base,maxResults:3,queries:['red','blue']},
 {...base,maxBytes:1000,queries:['red','blue']},
 {...base,maxBytes:1999,queries:['blue','red']},
 {...base,maxResults:6,maxBytes:3500,queries:['red','absent'],contextAfter:1},
 {...base,maxBytes:3001,queries:['absent','other absent']},
];
const isNew=a=>a.mode==='context'&&a.ignoreCase===true;
const listPromotions=[{...base,queries:['red','red']},{...base,queries:['one','two','three']}];
const request=args=>['tools/call',{name:'relai_search',arguments:args}];
function stable(r){
 assert.equal(r?.isError,false,JSON.stringify(r));assert(r.structuredContent);
 const {execution,timeline,executed,deadlineKind,terminationCertainty,...structuredContent}=r.structuredContent;
 return {isError:r.isError,content:r.content,structuredContent};
}
function rpc(frames,grant=[labels[0]],connector=false){
 const env={...appEnv,REL_AI_MCP_STATE_DIR:newState};if(grant)Object.assign(env,{REL_AI_MCP_READ_WORKSPACE:workspace,REL_AI_MCP_READ_PATHS:JSON.stringify(grant)});
 const focus=mode==='focused';
 const input=frames.map(([method,params],i)=>focus?JSON.stringify({method,params,grant,workspace,connector,project}):mcpBody(i+1,method,params)).join('\n')+'\n';
 const p=spawnSync(bin,focus?[]:['--stdio','--config',cfg],{env,cwd:project,input,timeout:15000,encoding:'utf8',maxBuffer:1024*1024});
 assert.equal(p.status,0,p.error?.message||p.stderr);
 assert(!p.stdout.includes('OUTSIDE_WHOLE_GRANT'));
 const replies=p.stdout.trim().split('\n').map(JSON.parse);
 assert.equal(replies.length,frames.length);if(!focus)replies.forEach((r,i)=>assert.equal(r.id,i+1));
 return replies;
}
const denied=r=>{assert(r.error&&[-32602,-32601].includes(r.error.code)&&!r.result,JSON.stringify(r));};
const config=stateDir=>JSON.stringify({version:7,stateDir,telemetry:{diagnosticsEnabled:false,usageReportingEnabled:false,endpoint:''},
 workspaces:{[workspace]:{path:project,commands:{},testCommands:{}}}});
let stock,stockCalls=0;
try {
 for(const dir of [home,project,oldState,newState])fs.mkdirSync(dir,{mode:0o700});
 for(const label of labels)fs.mkdirSync(path.dirname(path.join(project,label)),{mode:0o700});
 for(const [i,label] of labels.entries())fs.writeFileSync(path.join(project,label),contents[i],{mode:0o600});
 fs.writeFileSync(releaseOnly,config(oldState),{mode:0o600});fs.writeFileSync(cfg,config(newState),{mode:0o600});
 const explicit=[{...base,ignoreCase:false},{...base,mode:'compact'}];
 const expected=[];
 for(const gitMode of [false,true]){
   if(gitMode)assert.equal(git(['-C',project,'init','-q']).status,0);
   stock=startMcpClient({root:prepared,configPath:releaseOnly,env:{...clear,...appEnv,REL_AI_MCP_STATE_DIR:oldState},timeoutMs:20000});
   let id=1;stock.initialize(id);await stock.waitFor(id);
   const group=[];
   for(const a of [...cases,...explicit,...listPromotions,base]){
      stock.call(++id,'relai_search',a);group.push(stable((await stock.waitFor(id)).result));stockCalls++;
   }
   await stock.close();stock=null;
   if(gitMode)assert.deepEqual(group,expected);else expected.push(...group);
 }
 assert.equal(expected[0].structuredContent.results[1].files.length,0);
 assert.equal(expected[0].structuredContent.results[1].contextTruncated,true);
 assert.equal(expected[0].structuredContent.results[1].truncated,true);
 assert.equal(expected[2].structuredContent.results[1].contextTruncated,true);
 assert.match(expected[0].structuredContent.results[0].matches[0].text,/^RED /);
 assert.equal(expected[5].structuredContent.resultCount,0);
 const third=path.join(project,'docs/outside.txt');fs.writeFileSync(third,'red\tblue OUTSIDE_WHOLE_GRANT');
 const retained=[...labels.map(p=>path.join(project,p)),third,cfg,releaseOnly];const stamp=retained.map(sha);
 let matched=0,refused=0,continued=0,controls=0; const distinct=new Map();
 [...cases,...explicit].forEach((args,i)=>{
  const wanted=expected[i];
  const [wire]=rpc([request(args)]);
  if(mode==='control'&&isNew(args)){
   denied(wire);refused++;return;
  }
  const got=stable(wire.result);
  assert.deepEqual(got,wanted);
  if(!isNew(args)){controls++;return;}
  matched++;
  if(i!==0)return;
  // Pass both exact labels and their independent lines from the returned
  // first query into a bounded Read. No label or line number is hard-coded.

  for(const item of got.structuredContent.results[0].files){
   if(!distinct.has(item.path))distinct.set(item.path,item.ranges[0].startLine);
  }
  assert.equal(distinct.size,1);
  const ranges=[...distinct].map(([path,line])=>({path,startLine:line,endLine:line})).reverse();
  const [read]=rpc([['tools/call',{name:'relai_read',arguments:{workspace,ranges,maxBytes:1000,guidanceMode:'none'}}]]);
  const sc=read.result?.structuredContent;
  assert.equal(sc?.returnedCount,1,JSON.stringify(read));
  for(const [i,item] of sc.items.entries()){
   const row=ranges[i];
   const bytes=contents[labels.indexOf(row.path)];
   const physical=bytes.match(/[^\n]*\n|[^\n]+$/g)[row.startLine-1];
   assert.equal(item.path,row.path);assert.equal(item.sha256,hash(bytes));
   assert.equal(item.sha256,got.structuredContent.results[0].files[0].sha256);
   assert.equal(item.content,physical);assert.equal(item.lineRange.startLine,row.startLine);
   assert.equal(item.lineRange.endLine,row.endLine);
   assert.equal(item.returnedBytes,Buffer.byteLength(physical));
   continued++;
  }
 });
 const repeated=rpc(listPromotions.map(request));
 for(const [i,w] of repeated.entries()){
  if(mode==='control')denied(w);
  else assert.deepEqual(stable(w.result),expected[cases.length+explicit.length+i]);
 }
 const listing=rpc([['tools/list',{}]])[0].result.tools.find(t=>t.name==='relai_search');
 assert(listing);const valid=new Ajv({strict:false}).compile(listing.inputSchema);
 assert(explicit.every(c=>valid(c)));
 assert(cases.every(c=>valid(c)===(mode==='candidate')));
 const rejects = ['\t',' \t ','red\t\nblue','red\t\rblue','red\0\tblue','red\t\u000bblue',
   'red\t\u007fblue','red\t\u0085blue'].map(q=>({...base,queries:[q]}));
 rejects.push({...base,fixed:false},{...base,groupByFile:false},{...base,glob:'docs/outside.txt'},
   {...base,glob:'docs/alpha.*'},{...base,action:'semantic'},{...base,glob:'other/**'},{...base,glob:'docs/alpha.tsv/**'},{...base,glob:'**/*.tsv'},{...base,glob:'docs/../**'},{...base,mode:'auto'},{...base,glob:undefined},{...base,queries:['RED\tBLUE','blue']},{...base,queries:['réd','blue']},{...base,ignoreCase:'true'},{...base,maxBytes:999},{...base,maxBytes:393217},{...base,maxResults:0},{...base,maxResults:201},{...base,maxResults:3.5});
 rpc(rejects.map(request)).forEach(denied);
 const selectedWithMissingSibling=rpc([request(base)],[labels[0],'docs/not-yet-created.tsv'])[0];
 if(mode==='control')denied(selectedWithMissingSibling);
 else assert.deepEqual(stable(selectedWithMissingSibling.result),expected.at(-1));
 denied(rpc([request({...base,glob:'docs/not-yet-created.tsv'})],[labels[0],'docs/not-yet-created.tsv'])[0]);
 denied(rpc([request(base)],null)[0]);
 const exactPair=rpc([request(cases[0])],labels)[0];
 if(mode==='control')denied(exactPair);
 else assert.deepEqual(stable(exactPair.result),expected[0]);
 denied(rpc([request({...cases[0],glob:undefined})],labels)[0]);
 denied(rpc([request(cases[0])],[...labels,'docs/outside.txt'])[0]);
 const exactWithCanarySibling=rpc([request(cases[0])],[labels[0],'docs/outside.txt'])[0];
 if(mode==='control')denied(exactWithCanarySibling);
 else assert.deepEqual(stable(exactWithCanarySibling.result),expected[0]);
 const primary=path.join(project,labels[0]);fs.writeFileSync(primary,contents[0]+'zé\n');
 denied(rpc([request(cases[0])])[0]);
 fs.writeFileSync(primary,contents[0]);
 assert.deepEqual(stamp,retained.map(sha));assert.equal(sha(bin),binHash);
 console.log(JSON.stringify({mode,tagSha,binarySha256:binHash,stockCalls,gitAndNonGitAgree:true,
   completeExactDtos:matched,previousRefusals:refused,retainedExactMemberControls:controls,
   followupExactReadRanges:continued,failClosedCases:rejects.length+6,schemaChecked:true,
   fixtureAndExecutableUnchanged:true,timingFieldsExcluded:['execution','timeline','executed','deadlineKind','terminationCertainty']}));
} finally {await stock?.close();fs.rmSync(temp,{recursive:true,force:true});}
