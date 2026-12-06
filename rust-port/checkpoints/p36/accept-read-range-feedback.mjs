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
const {startMcpClient}=await import(pathToFileURL(path.join(prepared,'test/helpers/mcp-client.mjs')));
const {mcpBody}=await import(pathToFileURL(path.join(prepared,'test/helpers/http-mcp.mjs')));
const temp=fs.mkdtempSync(path.join(os.tmpdir(),'relai-p36-receipt-'));
const [home,project,stockState,state]=['home','project','stock','rust'].map(d=>path.join(temp,d));
const workspace='range-ledger',label='ledger.txt',smallLabel='small.txt',leaf=path.join(project,label),small=path.join(project,smallLabel);
const stockConfig=path.join(temp,'stock.json'),config=path.join(temp,'rust.json');
const clean={...gitEnv,HOME:home,TMPDIR:temp,PATH:'/usr/bin:/bin',REL_AI_MCP_DISABLE_UPDATE_CHECK:'1',
 REL_AI_MCP_ISOLATED:'1',REL_AI_REDUCED_BACKGROUND_WORK:'1'};
const clear=Object.fromEntries(Object.keys(process.env).map(k=>[k,undefined]));
const jsonConfig=stateDir=>JSON.stringify({version:7,stateDir,telemetry:{diagnosticsEnabled:false,usageReportingEnabled:false,endpoint:''},
 workspaces:{[workspace]:{path:project,commands:{},testCommands:{}}}});
function run(args,grant=[label],connector=false){
 const focus=mode==='focused';
 const message=focus?JSON.stringify({args,grant,connector,workspace,project}):mcpBody(1,'tools/call',{name:'relai_read',arguments:args});
 const env={...clean,REL_AI_MCP_STATE_DIR:state};if(grant)Object.assign(env,{REL_AI_MCP_READ_WORKSPACE:workspace,REL_AI_MCP_READ_PATHS:JSON.stringify(grant)});
 const r=spawnSync(bin,focus?[]:['--stdio','--config',config],{cwd:project,env,input:message+'\n',timeout:12500,encoding:'utf8',maxBuffer:2*1024*1024});
 assert.equal(r.status,0,r.error?.message||r.stderr);assert(!r.stdout.includes('UNRELATED_BYTES_CANARY'));return JSON.parse(r.stdout.trim());
}

const label2='folder/notes B.txt';
const w=p=>({path:p}), ready=p=>({path:p,startLine:1,endLine:2});
const cases=[
 {workspace,ranges:[w(label)]},
 {workspace,ranges:[ready(label),w(label2)]},
 {workspace,ranges:[w(label2),w(label)]},
 {workspace,paths:[label,label2],ranges:[w(label2)]},
 {workspace,ranges:[w(label)],startLine:1,endLine:2},
 {workspace,ranges:[w(label2)],startLine:9,endLine:2},
 {workspace,ranges:[ready(label),{path:label2,startLine:1.5}],startLine:9,endLine:2},
 {workspace,ranges:[{path:label2,startLine:5,endLine:2}],startLine:1.5},

];
const required=p=>`relai_read ranges entry for ${p} requires startLine or endLine.`;
const integer='relai_read startLine must be a positive integer no greater than 10000000.';
const order='relai_read endLine must be greater than or equal to startLine.';
const target=[...[label,label2,label2,label2,label,label2].map(required),integer,order];
const controls=[
 {workspace,ranges:[ready(label2)],guidanceMode:'none'},
 {workspace,paths:[label,label2],guidanceMode:'full'},
 {workspace,ranges:[{path:label2,startLine:4,endLine:2}]},
];
let stock,i=0;
try{
 for(const d of [home,project,stockState,state])fs.mkdirSync(d,{mode:0o700});
 fs.mkdirSync(path.join(project,'folder'),{mode:0o700});
 fs.writeFileSync(leaf,'synthetic apple\nsecond sample\n');
 fs.writeFileSync(path.join(project,label2),'synthetic beta\nother line\n');
 fs.writeFileSync(stockConfig,jsonConfig(stockState),{mode:0o600});fs.writeFileSync(config,jsonConfig(state),{mode:0o600});
 stock=startMcpClient({root:prepared,configPath:stockConfig,env:{...clear,...clean,REL_AI_MCP_STATE_DIR:stockState},timeoutMs:20000});
 stock.initialize(++i);await stock.waitFor(i);
 const expected=[];
 for(const args of [...cases,...controls]){
  stock.call(++i,'relai_read',args);expected.push((await stock.waitFor(i)).result);
 }
 await stock.close();stock=null;
 const grant=[label,label2];

 const view=r=>{
   assert(r, 'expected tool result');
   const {timeline,executed,deadlineKind,terminationCertainty,...structuredContent}=r.structuredContent;
   return {content:r.content,structuredContent,isError:r.isError};
 };
 const pinned=[leaf,path.join(project,label2),stockConfig,config].map(sha);
 const rs=[...cases,...controls].map(args=>run(args,grant).result);
 for(const [j,args] of cases.entries()){
   const want=target[j], msg='Rel.AI operation failed.\nError: '+want;
   assert.deepEqual(view(expected[j]),{content:[{type:'text',text:msg}],structuredContent:{ok:false,error:want},isError:true},JSON.stringify(args));
   if(mode==='control')assert.notDeepEqual(view(rs[j]),view(expected[j]));
   else assert.deepEqual(view(rs[j]),view(expected[j]));
 }
 for(let j=cases.length;j<rs.length;j++)assert.deepEqual(view(rs[j]),view(expected[j]));
 const denied=[
    [{workspace,ranges:[w(label),w('unlisted.txt')]},grant],
    [{workspace,ranges:[w('unlisted.txt')]},grant],
    [{workspace,ranges:[w(label),w('.env')]},[...grant,'.env']],
    [{workspace,paths:['other.md'],ranges:[w(label)]},grant],
    [cases[0],null],
 ];
 for(const [args,g] of denied){
   const rr=run(args,g);
   assert(rr.error && !rr.result,JSON.stringify(rr));assert(!JSON.stringify(rr).includes('unlisted.txt'));
 }
 assert.deepEqual([leaf,path.join(project,label2),stockConfig,config].map(sha),pinned);
 assert.equal(sha(bin),binHash);
 console.log(JSON.stringify({tagSha,mode,sha256:binHash,taggedOrdinaryCases:rs.length,changedValidationCases:cases.length,
    matchedChanged:mode==='control'?0:cases.length,validOrRetainedControls:controls.length,scopeRefusals:denied.length,fixtureUnchanged:true,
    scope:'pre-read ordinary exact-grant range validation and error precedence; receipt only'}));

}finally{await stock?.close();fs.rmSync(temp,{recursive:true,force:true});}
