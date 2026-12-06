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
const temp=fs.mkdtempSync(path.join(os.tmpdir(),'relai-p61-exact-pair-moderate-'));
const [home,project,stockState,state]=['home','project','stock','rust'].map(d=>path.join(temp,d));
const alias='cart-layout',cfg=path.join(temp,'rust.json'),stockCfg=path.join(temp,'stock.json');
const clean={...gEnv,HOME:home,TMPDIR:temp,XDG_CONFIG_HOME:home,XDG_STATE_HOME:home,REL_AI_MCP_DISABLE_UPDATE_CHECK:'1',
 REL_AI_MCP_ISOLATED:'1',REL_AI_REDUCED_BACKGROUND_WORK:'1'};
const clear=Object.fromEntries(Object.keys(process.env).map(k=>[k,undefined]));
const a='src/cart/discount.tsv',b='src/cart/price.tsv';
const labels=[a,b];
function hits(term,count){return Array.from({length:count},(_,i)=>term+' '+(i+1)+' synthetic entry');}
const files={
 [a]:['line before',...hits('lower',10),...hits('price',23),...hits('upper',43),...hits('overbound',50),'focused file line','line after',''].join('\r\n'),
 [b]:['line before',...hits('lower',11),...hits('price',32),...hits('upper',57),...hits('overbound',51),'focused file line','line after',''].join('\n')
};
const config=s=>JSON.stringify({version:7,stateDir:s,telemetry:{diagnosticsEnabled:false,usageReportingEnabled:false,endpoint:''},
 workspaces:{[alias]:{path:project,commands:{},testCommands:{}}}});
const base={workspace:alias,action:'text',fixed:true,mode:'auto',pattern:'lower',maxResults:21};
const positive=[
 ['both',base],
 ['range-cap',{...base,contextBefore:0,contextAfter:0,mergeOverlaps:false,maxRangesPerFile:2}],
 ['rank-density',{...base,pattern:'price',maxResults:55,maxFiles:1}],
 ['byte-budget',{...base,pattern:'price',maxResults:100,maxBytes:1000,contextBefore:3,contextAfter:2}],
 ['upper-bound',{...base,pattern:'upper',maxResults:100}],
 ['sparse-windows',{...base,pattern:'upper',maxResults:100,contextBefore:0,contextAfter:0,mergeOverlaps:false}],
];
const retained=[
 ['explicit-context',{...base,mode:'context'}],
 ['automatic',{...base,pattern:'focused'}],
 ['empty',{...base,pattern:'not in dataset'}],
];
const promoted=['same-moderate-with-broad-cap',{...base,maxResults:101}];
const request=args=>['tools/call',{name:'relai_search',arguments:args}];
function stable(r){assert.equal(r?.isError,false,JSON.stringify(r));assert(r.structuredContent);
 const {executed,execution,timeline,deadlineKind,terminationCertainty,...structuredContent}=r.structuredContent;
 return {content:r.content,structuredContent,isError:r.isError};}
const denied=r=>{assert(r.error&&[-32601,-32602].includes(r.error.code)&&!r.result,JSON.stringify(r));};
function rust(frames,grant=labels){
 const env={...clean,REL_AI_MCP_STATE_DIR:state};if(grant)Object.assign(env,{REL_AI_MCP_READ_WORKSPACE:alias,REL_AI_MCP_READ_PATHS:JSON.stringify(grant)});
 const input=frames.map(([method,params],i)=>mcpBody(i+1,method,params)).join('\n')+'\n';
 const p=spawnSync(bin,['--stdio','--config',cfg],{cwd:project,env,input,maxBuffer:2*1024*1024,encoding:'utf8',timeout:15000});
 assert.equal(p.status,0,p.error?.message||p.stderr);assert(!p.stdout.includes('OUTSIDE_SEARCH_CANARY'));
 const r=p.stdout.trim().split('\n').map(JSON.parse);assert.equal(frames.length,r.length);
 r.forEach((x,i)=>assert.equal(x.id,i+1));return r;
}
let client,stockCalls=0;
try{
 for(const d of [home,project,stockState,state])fs.mkdirSync(d,{mode:0o700});
 fs.mkdirSync(path.join(project,'src/cart'),{recursive:true,mode:0o700});
 for(const [p,s] of Object.entries(files))fs.writeFileSync(path.join(project,p),s,{mode:0o600});
 fs.writeFileSync(cfg,config(state),{mode:0o600});fs.writeFileSync(stockCfg,config(stockState),{mode:0o600});
 const stock=new Map();
 for(const provider of ['fallback','git']){
  if(provider==='git')assert.equal(git(['-C',project,'init','-q']).status,0);
  client=startMcpClient({root:prepared,configPath:stockCfg,env:{...clear,...clean,REL_AI_MCP_STATE_DIR:stockState},timeoutMs:25000});
  let id=1;client.initialize(id);await client.waitFor(id);
  const got={};
  for(const [key,args] of [...positive,...retained,promoted]){
   client.call(++id,'relai_search',args);got[key]=stable((await client.waitFor(id)).result);stockCalls++;
  }
  await client.close();client=null;stock.set(provider,got);
 }
 const stockGit=stock.get('git'),fallback=stock.get('fallback');
 for(const [key] of [...positive,...retained,promoted])assert.deepEqual(stockGit[key],fallback[key],key+' tagged common receipt');
 const outside=path.join(project,'src/outside.rs');fs.writeFileSync(outside,'price lower upper OUTSIDE_SEARCH_CANARY');
 const tracked=[...Object.keys(files).map(f=>path.join(project,f)),outside,cfg,stockCfg],before=tracked.map(sha);
 let matched=0,priorRefusals=0,continued=0;
 const result=rust(positive.map(([,args])=>request(args)));
 for(const [i,[key]] of positive.entries()){
  if(mode==='control'){denied(result[i]);priorRefusals++;continue;}
  assert.deepEqual(stable(result[i].result),stockGit[key],key+' linked receipt');matched++;
 }
 const kept=rust(retained.map(([,args])=>request(args)));
 for(const [i,[key]] of retained.entries())assert.deepEqual(stable(kept[i].result),stockGit[key]);
 const feed=mode==='control'?kept[0].result:result[0].result;
 const groups=feed.structuredContent.files;
 assert.deepEqual(groups.map(x=>x.path).sort(),labels);
 const ranges=groups.map(x=>({path:x.path,startLine:x.ranges[0].startLine,endLine:Math.min(x.ranges[0].startLine+2,x.ranges[0].endLine)})).reverse();
 const [read]=rust([['tools/call',{name:'relai_read',arguments:{workspace:alias,ranges,maxBytes:1000,guidanceMode:'none'}}]]);
 const receipt=read.result?.structuredContent;
 assert.equal(receipt?.returnedCount,2,JSON.stringify(read));
 for(const [i,item] of receipt.items.entries()){
   const wanted=ranges[i], data=files[wanted.path];
   const wantedBytes=(data.match(/[^\n]*\n|[^\n]+$/g)??[]).slice(wanted.startLine-1,wanted.endLine).join('');
   assert.equal(item.path,wanted.path);
   assert.equal(item.sha256,groups.find(g=>g.path===wanted.path).sha256);
   assert.equal(item.sha256,hash(data));assert.equal(item.content,wantedBytes);
   assert.equal(item.lineRange.startLine,wanted.startLine);assert.equal(item.lineRange.endLine,wanted.endLine);
   assert.equal(item.returnedBytes,Buffer.byteLength(wantedBytes));
   continued++;
 }
 const listing=rust([['tools/list',{}]])[0].result.tools.find(t=>t.name==='relai_search');assert(listing);
 const validate=new Ajv({strict:false}).compile(listing.inputSchema);
 assert(retained.every(([,args])=>validate(args)));
 assert(positive.every(([,args])=>validate(args)));
 assert.deepEqual(positive.map(([key])=>stockGit[key].structuredContent.matchCount),[21,21,55,55,100,100]);
 assert(positive.every(([key])=>stockGit[key].structuredContent.autoTier==='moderate'&&!stockGit[key].structuredContent.truncated));
 assert.equal(stockGit['rank-density'].structuredContent.files[0].path,b);
 assert.equal(stockGit['byte-budget'].structuredContent.contextTruncated,true);
 const [highCap]=rust([request(promoted[1])]);
 if(mode==='control')denied(highCap);
 else {assert.deepEqual(stable(highCap.result),stockGit[promoted[0]]);assert.equal(highCap.result.structuredContent.autoTier,'moderate');}
 const tagged=positive[0][1];
 const {mode:_,...implicit}=tagged;
 const reject=[{...tagged,glob:'src/cart/**'},{...tagged,glob:'src/outside.rs'},{...tagged,glob:'*.tsv'},
  {...tagged,workspace:'other'},{...tagged,groupByFile:false},{...tagged,fixed:false},
  {...tagged,queries:['lower']},{...tagged,ignoreCase:true},{...implicit},{...tagged,extra:'irrelevant'},
  {...tagged,maxResults:20},{...tagged,maxResults:201},{...tagged,maxResults:21.5},
  {...tagged,maxResults:undefined},{...tagged,pattern:'price',maxResults:54},
  {...tagged,pattern:'overbound',maxResults:100},{...tagged,pattern:'lo\twer'}];
 rust(reject.map(request)).forEach(denied);
 denied(rust([request(tagged)],null)[0]);
 denied(rust([request(tagged)],[a,'src/cart/missing.tsv'])[0]);
 denied(rust([request(tagged)],[...labels,'src/outside.rs'])[0]);
 const oneFilePattern={...tagged,pattern:'upper',maxResults:100};
 for(const p of [a,b]) denied(rust([request({...oneFilePattern,glob:p})])[0]);
 assert.deepEqual(tracked.map(sha),before);assert.equal(sha(bin),binHash);
 console.log(JSON.stringify({commit,mode,binarySha256:binHash,stockCalls,matched,priorRefusals,followupExactRanges:continued,
  oldControls:retained.length,refusals:reject.length+5,fixtureAndBinaryUnchanged:true,
  catalogValidated:true,retainedModerateWithBroadCap:mode==='candidate',stableFullResponses:true,timingFieldsExcluded:['executed','execution','timeline','deadlineKind','terminationCertainty']}));
}finally{await client?.close();fs.rmSync(temp,{recursive:true,force:true});}
