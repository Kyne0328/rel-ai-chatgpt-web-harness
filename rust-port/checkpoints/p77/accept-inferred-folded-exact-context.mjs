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
const temp=fs.mkdtempSync(path.join(os.tmpdir(),'relai-p70-inferred-folded-exact-context-'));
const [home,project,stockState,state]=['home','project','stock','rust'].map(d=>path.join(temp,d));
const alias='cart-layout',cfg=path.join(temp,'rust.json'),stockCfg=path.join(temp,'stock.json');
const clean={...gEnv,HOME:home,TMPDIR:temp,XDG_CONFIG_HOME:home,XDG_STATE_HOME:home,REL_AI_MCP_DISABLE_UPDATE_CHECK:'1',
 REL_AI_MCP_ISOLATED:'1',REL_AI_REDUCED_BACKGROUND_WORK:'1'};
const clear=Object.fromEntries(Object.keys(process.env).map(k=>[k,undefined]));
const a='src/cart/discount.tsv',b='src/cart0/price.tsv';
const labels=[a,b];
const files={
 [a]:['color value','RED blUE 12','blue red as ordinary text','BlUe separator','tail',''].join('\r\n'),
 [b]:['row start','red BLUE 34','red green','bLue separator stays distinct',''].join('\n')
};
const config=s=>JSON.stringify({version:7,stateDir:s,telemetry:{diagnosticsEnabled:false,usageReportingEnabled:false,endpoint:''},
 workspaces:{[alias]:{path:project,commands:{},testCommands:{}}}});
const base={workspace:alias,action:'text',fixed:true,ignoreCase:true,pattern:'blue',contextAfter:1};
const left={...base,glob:a};
const right={...base,glob:b};
const positive=[
 ['left',left],
 ['right',right],
 ['lf-crlf-case',{...left,pattern:'blue separator',contextBefore:1}],
 ['range-cap',{...left,maxRangesPerFile:1,mergeOverlaps:false}],
 ['contexts-budget',{...right,maxBytes:1000,contextAfter:0}],
 ['empty',{...right,pattern:'outside only',groupByFile:true}],
];
const retained=[
 ['folded-both',{...base,mode:'context'}],
 ['exact-member',{...base,glob:b,ignoreCase:false}],
 ['explicit-shared-prefix',{...base,mode:'context',ignoreCase:false,glob:'src/**'}],
 ['automatic',{workspace:alias,action:'text',fixed:true,pattern:'blue'}],
];
const promotions=[['folded-whole-original',{...left,glob:undefined}],['folded-left-prefix-original',{...left,glob:'src/cart/**'}],['folded-right-prefix-original',{...left,glob:'src/cart0/**'}]];
const foldedAutoOriginal=['folded-exact-auto-original',{...left,mode:'auto'}];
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
 for(const label of labels)fs.mkdirSync(path.dirname(path.join(project,label)),{recursive:true,mode:0o700});
 for(const [p,s] of Object.entries(files))fs.writeFileSync(path.join(project,p),s,{mode:0o600});
 fs.writeFileSync(cfg,config(state),{mode:0o600});fs.writeFileSync(stockCfg,config(stockState),{mode:0o600});
 const stock=new Map();
 for(const provider of ['fallback','git']){
  if(provider==='git')assert.equal(git(['-C',project,'init','-q']).status,0);
  client=startMcpClient({root:prepared,configPath:stockCfg,env:{...clear,...clean,REL_AI_MCP_STATE_DIR:stockState},timeoutMs:25000});
  let id=1;client.initialize(id);await client.waitFor(id);
  const got={};
  for(const [key,args] of [...positive,...retained,foldedAutoOriginal,...promotions,...positive.map(([key,args])=>[key+'-exact',{...args,mode:'context'}])]){
   client.call(++id,'relai_search',args);got[key]=stable((await client.waitFor(id)).result);stockCalls++;
  }
  await client.close();client=null;stock.set(provider,got);
 }
 const stockGit=stock.get('git'),fallback=stock.get('fallback');
 for(const [key] of [...positive,...retained,foldedAutoOriginal,...promotions,...positive.map(([key,args])=>[key+'-exact',{...args,mode:'context'}])])assert.deepEqual(stockGit[key],fallback[key],key+' tagged common receipt');
 for(const [key] of positive){
  const replaceGlob=d=>({...d,structuredContent:{...d.structuredContent,glob:'<normalized>'}});
  assert.deepEqual(replaceGlob(stockGit[key]),replaceGlob(stockGit[key+'-exact']),key+' tagged selector equivalence');
 }
 const outside=path.join(project,'src/cart/ungranted.tsv');fs.writeFileSync(outside,'blue outside only OUTSIDE_SEARCH_CANARY');
 const tracked=[...Object.keys(files).map(f=>path.join(project,f)),outside,cfg,stockCfg],before=tracked.map(sha);
 let matched=0,priorRefusals=0,continued=0;
 const result=rust(positive.map(([,args])=>request(args)));
 for(const [i,[key]] of positive.entries()){
  if(mode==='control'){denied(result[i]);priorRefusals++;continue;}
  assert.deepEqual(stable(result[i].result),stockGit[key],key+' linked receipt');matched++;
 }
 const kept=rust(retained.map(([,args])=>request(args)));
 for(const [i,[key]] of retained.entries())assert.deepEqual(stable(kept[i].result),stockGit[key]);
 const explicit=rust(positive.map(([,args])=>request({...args,mode:'context'})));
 for(const [i,[key]] of positive.entries())assert.deepEqual(stable(explicit[i].result),stockGit[key+'-exact']);
 const groups=(mode==='control'?explicit:result).slice(0,2).flatMap(r=>r.result.structuredContent.files);
 assert.deepEqual(groups.map(x=>x.path),labels);
 const ranges=groups.map(x=>({path:x.path,startLine:x.ranges[0].startLine,endLine:x.ranges[0].endLine})).reverse();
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
 assert(positive.every(([,args])=>validate(args)===(mode==='candidate')));
 for(const [key,args] of promotions){
  const [previouslyDenied]=rust([request(args)]);
  if(mode==='control')denied(previouslyDenied);
  else assert.deepEqual(stable(previouslyDenied.result),stockGit[key],key);
 }
 const [earlierAuto]=rust([request(foldedAutoOriginal[1])]);
 if(mode==='control')denied(earlierAuto);
 else assert.deepEqual(stable(earlierAuto.result),stockGit[foldedAutoOriginal[0]]);
 const tagged=positive[0][1];
 const reject=['src/**','src/other/**','src/cart00/**','src/cart/discount.tsv/**','src/cart/ungranted.tsv',
  'src/cart/*','**/*.tsv','src/cart/../**','src/cart//**','src/cart\\**','/src/cart/**'].map(glob=>({...tagged,glob}));
 reject.push({...tagged,workspace:'other'},{...tagged,groupByFile:false},
  {...tagged,fixed:false},{...tagged,queries:['blue']},{...tagged,extra:'irrelevant'},{...tagged,pattern:'blue\nred'},{...tagged,pattern:'blué'},{...tagged,pattern:'\tblue'});
 rust(reject.map(request)).forEach(denied);
 denied(rust([request(tagged)],null)[0]);
 denied(rust([request(tagged)],[a])[0]);
 denied(rust([request(tagged)],[...labels,'src/cart/ungranted.tsv'])[0]);
 const file=path.join(project,a);fs.writeFileSync(file,files[a]+'blué\n');
 denied(rust([request(tagged)])[0]);
 fs.writeFileSync(file,files[a]);
 assert.deepEqual(tracked.map(sha),before);assert.equal(sha(bin),binHash);
 console.log(JSON.stringify({commit,mode,binarySha256:binHash,stockCalls,matched,priorRefusals,followupExactRanges:continued,
  oldControls:retained.length+explicit.length,refusals:reject.length+4,fixtureAndBinaryUnchanged:true,
  catalogValidated:true,stableFullResponses:true,timingFieldsExcluded:['executed','execution','timeline','deadlineKind','terminationCertainty']}));
}finally{await client?.close();fs.rmSync(temp,{recursive:true,force:true});}
