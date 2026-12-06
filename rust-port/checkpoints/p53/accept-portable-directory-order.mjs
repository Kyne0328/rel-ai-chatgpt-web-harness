// Differential ordinary stdio replay vs exact tagged 1.3.0; local synthetic inputs only.
import assert from 'node:assert/strict';
import fs from 'node:fs';import os from 'node:os';import path from 'node:path';
import {pathToFileURL} from 'node:url';import {createHash} from 'node:crypto';import {spawnSync} from 'node:child_process';
const [tag,prepared,bin,binHash,mode,...extra]=process.argv.slice(2);
assert.equal(extra.length,0);assert(['control','focused','candidate'].includes(mode));
assert([tag,prepared,bin].every(path.isAbsolute));
const hash=x=>createHash('sha256').update(x).digest('hex');
const sha=p=>hash(fs.readFileSync(p));
const tagSha='d3fe775b8f61d858c6e205fba970bc4a21f43376';
const gitEnv={PATH:'/usr/bin:/bin',LC_ALL:'C',GIT_CONFIG_NOSYSTEM:'1',GIT_CONFIG_GLOBAL:'/dev/null',GIT_OPTIONAL_LOCKS:'0'};
const git=args=>spawnSync('/usr/bin/git',args,{env:gitEnv,maxBuffer:20*1024*1024});
assert.equal(sha(process.execPath),'8a22a371fd85aecf5411636574309f6380fbc42694aaf0651a089a8ef9c44e52');
assert.equal(sha(bin),binHash);assert.equal(git(['-C',tag,'rev-parse','HEAD']).stdout.toString().trim(),tagSha);
assert.equal(git(['-C',tag,'status','--porcelain','--untracked-files=all']).stdout.toString().trim(),'');
for(const p of ['src/localRepoBridge.ts','src/bridge/writeGuidance.js','src/safety.js','src/mcp/results.js',
 'src/tools/actionRegistry.js','bin/rel-ai-mcp.js','package-lock.json','test/helpers/mcp-client.mjs','test/helpers/http-mcp.mjs']){
 const ref=git(['-C',tag,'show',tagSha+':'+p]);assert.equal(ref.status,0,p);assert.equal(hash(ref.stdout),sha(path.join(prepared,p)),p);
}
const primary=c=>({'_':0,'-':1,'.':2}[c]??c.toLowerCase().charCodeAt(0));
const cmp=(x,y)=>x<y?-1:x>y?1:0;
function byWeights(a,b){
 for(let i=0;i<Math.min(a.length,b.length);i++){
  const n=primary(a[i])-primary(b[i]);if(n)return Math.sign(n);
 }
 return cmp(a.length,b.length)||cmp(b,a);
}
const cases=['a','A','aa','Aa','aA','AA','foo','FOO','0','1','9','x_y','x-Y','x.y','x___y'];
for(const a of 'abAX19._-')for(const b of 'abAX19._-')cases.push('x'+a+b+'a');
const words=[...new Set(cases)];
for(const a of words)for(const b of words)assert.equal(byWeights(a,b),Math.sign(a.localeCompare(b)),a+' / '+b);
const {startMcpClient}=await import(pathToFileURL(path.join(prepared,'test/helpers/mcp-client.mjs')));
const {mcpBody}=await import(pathToFileURL(path.join(prepared,'test/helpers/http-mcp.mjs')));
const temp=fs.mkdtempSync(path.join(os.tmpdir(),'relai-p53-directory-order-'));
const [home,project,stockState,state]=['home','project','stock','rust'].map(d=>path.join(temp,d));
const workspace='directory-display-fixture',label='ledger.txt',smallLabel='small.txt',leaf=path.join(project,label),small=path.join(project,smallLabel);
const stockConfig=path.join(temp,'stock.json'),config=path.join(temp,'rust.json');
const clean={...gitEnv,HOME:home,TMPDIR:temp,PATH:'/usr/bin:/bin',REL_AI_MCP_DISABLE_UPDATE_CHECK:'1',
 REL_AI_MCP_ISOLATED:'1',REL_AI_REDUCED_BACKGROUND_WORK:'1'};
const clear=Object.fromEntries(Object.keys(process.env).map(k=>[k,undefined]));
const jsonConfig=stateDir=>JSON.stringify({version:7,stateDir,telemetry:{diagnosticsEnabled:false,usageReportingEnabled:false,endpoint:''},
 workspaces:{[workspace]:{path:project,commands:{},testCommands:{}}}});
function run(args,grant,connector=false){
 const focus=mode==='focused';
 const message=focus?JSON.stringify({args,grant,connector,workspace,project}):mcpBody(1,'tools/call',{name:'relai_read',arguments:args});
 const env={...clean,REL_AI_MCP_STATE_DIR:state};if(grant)Object.assign(env,{REL_AI_MCP_READ_WORKSPACE:workspace,REL_AI_MCP_READ_PATHS:JSON.stringify(grant)});
 const r=spawnSync(bin,focus?[]:['--stdio','--config',config],{cwd:project,env,input:message+'\n',timeout:12500,encoding:'utf8',maxBuffer:2*1024*1024});
 assert.equal(r.status,0,r.error?.message||r.stderr);assert(!r.stdout.includes('UNRELATED_BYTES_CANARY'));return JSON.parse(r.stdout.trim());
}
const isOk=r=>r.result?.structuredContent?.ok===true;
const view=r=>{assert.equal(r?.isError,false,JSON.stringify(r));const {timeline,executed,deadlineKind,terminationCertainty,...v}=r.structuredContent;return {content:r.content,structuredContent:v,isError:r.isError};};


const portable=[
 'src/Zulu-file.rs','src/Zulu_file.rs','src/Zulu.file.rs','src/alpha.md','src/README-dev.md','src/readme_dev.md','src/Readme.dev.md',
 'lib/sub-dir/Foo.rs','lib/sub_dir/a.txt','lib/Sub_dir/Z.rs','lib/sub.dir/A.txt','lib/a/Alpha.txt','lib/A/z.txt',
 'docs/AA-z.md','docs/AA_z.md','docs/aa.z.md','docs/aa-z.md',
 'src/nest-ed/Z_Foo.txt','src/nest-ed/Z-foo.txt','src/nest-ed/z.foo.txt'
];
const unsupported=['draw/ZZ.txt','draw/aa.txt','draw/Ü.txt','draw/under_score.txt'];
const all=[...portable,...unsupported];
const q=(paths,maxEntries)=>({workspace,paths,maxEntries,guidanceMode:'none'});
const positive=[
 q(['src']),q(['lib'],20),q(['src/nest-ed']),q(['src','lib','docs'],50),
 q(['docs','docs'],4.5),q(['src'],10.5)
];
const known=[
 q(['src'],1),q(['src'],2.5),q(['src'],10),q(['lib'],3),q(['draw']),q(['draw','src'],7),
];
const labelList=(p,cap)=>all.filter(s=>s.startsWith(p+'/')).sort().slice(0,cap);
const sorted=(xs)=>[...xs].sort();
const coreItem=({path,type,files,fileCount,skipped,truncated})=>({path,type,files,fileCount,skipped,truncated});
let stock,i=0;
try{
 for(const d of [home,project,stockState,state])fs.mkdirSync(d,{mode:0o700});
 for(const a of all){
  const f=path.join(project,a);
  fs.mkdirSync(path.dirname(f),{recursive:true,mode:0o700});
  fs.writeFileSync(f,'synthetic directory layout test only\n',{mode:0o600});
 }
 fs.writeFileSync(stockConfig,jsonConfig(stockState),{mode:0o600});fs.writeFileSync(config,jsonConfig(state),{mode:0o600});
 stock=startMcpClient({root:prepared,configPath:stockConfig,env:{...clear,...clean,REL_AI_MCP_STATE_DIR:stockState},timeoutMs:20000});
 stock.initialize(++i);await stock.waitFor(i);
 const tagged=[];
 for(const args of positive){
  stock.call(++i,'relai_read',args);tagged.push(view((await stock.waitFor(i)).result));
 }
 await stock.close();stock=null;
 const canary='src/000-ungranted.txt',p=path.join(project,canary);fs.writeFileSync(p,'UNRELATED_BYTES_CANARY\n');
 const saved=[stockConfig,config,p,...all.map(f=>path.join(project,f))];
 const before=saved.map(sha);
 let changed=0;
 const assertHonesty=(body,check)=> {
  assert.equal(body.coverage,'explicitFileGrantLabels');
  assert.equal(body.complete,false);
  assert.deepEqual(body.notInspected,['directoryContents','fileType','fileContents','workspaceCollectionPolicy']);
  assert.equal(body.content,undefined);
  assert(!body.files.includes(canary));
  assert.equal(body.fileCount,body.files.length);
  assert.equal(body.truncated,check);
 };
 for(const [j,args] of positive.entries()){
  const r=view(run(args,all).result), want=tagged[j].structuredContent.items.map(coreItem);
  const actual=r.structuredContent.items.map(coreItem);
  assert.deepEqual(r.structuredContent.items.map(row=>row.path),args.paths);
  if(mode==='control')assert.notDeepEqual(actual,want);
  else assert.deepEqual(actual,want);
  for(const [k,row] of r.structuredContent.items.entries()){
   assert.deepEqual(sorted(row.files),labelList(row.path), 'membership must be unchanged');
   assertHonesty(row,false);
   assert.equal(Buffer.byteLength(JSON.stringify(want[k].files)),Buffer.byteLength(JSON.stringify(row.files)));
   assert(r.content[0].text.includes('explicitly granted')&&!r.content[0].text.includes(canary));
  }
  changed++;
 }
 for(const [j,args] of known.entries()){
  const body=view(run(args,all).result).structuredContent;
  for(const row of body.items){
   const cap=Math.ceil(args.maxEntries||1000);
   assertHonesty(row,labelList(row.path).length>cap);
   assert.deepEqual(row.files,labelList(row.path,cap), JSON.stringify({j,path:row.path}));
  }
 }
 const denied=[
  [{...positive[0],startLine:1},all],[{...positive[0],asResource:true},all],
  [q(['sr']),all],[q(['src']),unsupported],[q(['src']),null],
 ];
 for(const [args,g] of denied)assert(!isOk(run(args,g)));
 if(mode==='focused')assert(!isOk(run(positive[0],all,true)));
 assert.deepEqual(saved.map(sha),before);assert.equal(sha(bin),binHash);
 console.log(JSON.stringify({mode,tagSha,sha256:binHash,taggedStdioCases:tagged.length,
  collationPairs:words.length**2,matchingChanged:mode==='control'?0:changed,priorOrderDifferences:mode==='control'?changed:0,
  membershipAndSerializedLabelBytesUnchanged:changed,retainedControls:known.length,refusalControls:denied.length,
  scope:'local display-only; all selected portable ASCII labels fit strictly below their original cap',fixtureUnchanged:true,
  timingFieldsExcluded:['timeline','executed','deadlineKind','terminationCertainty']}));
}finally{await stock?.close();fs.rmSync(temp,{recursive:true,force:true});}
