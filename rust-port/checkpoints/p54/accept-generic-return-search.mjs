// Compare exact granted-file results to the immutable tag's parser and tokenizer.
// Do not run its repository indexing, provider, ranking, or discovery paths.
import assert from 'node:assert/strict';
import crypto from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import {spawnSync} from 'node:child_process';
import {pathToFileURL} from 'node:url';
const [tag, prepared, service, expectedSha, mode='candidate'] = process.argv.slice(2);
const revision='d3fe775b8f61d858c6e205fba970bc4a21f43376';
assert.ok(['control','candidate'].includes(mode));
const hash=b=>crypto.createHash('sha256').update(b).digest('hex');
const env={PATH:'/usr/bin:/bin',LC_ALL:'C',GIT_CONFIG_NOSYSTEM:'1',GIT_CONFIG_GLOBAL:'/dev/null',GIT_OPTIONAL_LOCKS:'0'};
const git=(...a)=>{const r=spawnSync('/usr/bin/git',['-C',tag,...a],{env,maxBuffer:16*1024*1024});assert.equal(r.status,0,r.stderr.toString());return r.stdout};
assert.equal(git('rev-parse','HEAD').toString().trim(),revision);
assert.equal(git('status','--porcelain','--untracked-files=all').toString(),'');
assert.equal(hash(fs.readFileSync(service)),expectedSha);
for(const name of ['test/helpers/http-mcp.mjs','package-lock.json','src/repository/intelligence/treeSitter.js','src/repository/intelligence/languages.js','src/repository/intelligence/resolvers/index.js','vendor/tree-sitter/rust/tree-sitter-rust.wasm']) {
 assert.equal(hash(fs.readFileSync(path.join(prepared,name))),hash(git('show',revision+':'+name)));
}
const tagModule=async name=>import(pathToFileURL(path.join(prepared,'src/repository/intelligence',name)).href);
const {parseSourceFile}=await tagModule('treeSitter.js');
const {mcpBody}=await import(pathToFileURL(path.join(prepared,'test/helpers/http-mcp.mjs')).href);
const {queryTerms,isTestPath}=await tagModule('languages.js');
const root=fs.mkdtempSync(path.join(os.tmpdir(),'relai-exact-generic-return-'));
const w='exact-semantic', project=path.join(root,'project'),home=path.join(root,'home'),state=path.join(root,'state'),config=path.join(root,'config.json');
for(const dir of [project,home,state]) fs.mkdirSync(dir,{mode:0o700});
for(const dir of ['src','tests']) fs.mkdirSync(path.join(project,dir));
const configText=JSON.stringify({version:7,stateDir:state,telemetry:{diagnosticsEnabled:false,usageReportingEnabled:false,endpoint:''},workspaces:{[w]:{path:project,commands:{},testCommands:{}}}});
fs.writeFileSync(config,configText,{mode:0o600});
const serviceEnv={HOME:home,XDG_STATE_HOME:home,XDG_CONFIG_HOME:home,PATH:'',TMPDIR:root,LC_ALL:'C',REL_AI_MCP_STATE_DIR:state};
function call(label,src,tool,args,grants=[label]){
 const file=path.join(project,label);
 fs.writeFileSync(file,src,{mode:0o600});
 const grant=grants===null?{}:{REL_AI_MCP_READ_WORKSPACE:w,REL_AI_MCP_READ_PATHS:JSON.stringify(grants)};
 const input=mcpBody(1,'tools/call',{name:tool,arguments:args})+'\n';
 const run=spawnSync(service,['--stdio','--config',config],{input,encoding:'utf8',env:{...serviceEnv,...grant},cwd:project,timeout:10000});
 assert.equal(run.status,0,run.error?.message||run.stderr);assert.equal(hash(fs.readFileSync(file)),hash(src));
 assert(!run.stdout.includes('BODY_CANARY')&&!run.stdout.includes('COMMENT_CANARY'));
 return JSON.parse(run.stdout.trim());
}
const args=(p,q,extra={})=>({workspace:w,action:'semantic',language:'rust',pathPrefix:p,query:q,...extra});
const cases=[
  ['src/load.rs','load','fn load() -> Result<(), Error> {',true],
  ['tests/list.rs','list','  pub fn list<T>(val: T) -> Vec<T> {',true],
  ['src/checked.rs','checked','pub(crate) fn checked() -> std::result::Result<Vec<u8>, std::io::Error> {',true],
  ['src/rows.rs','rows','fn rows() -> Vec<Option<( )>> {',true],
  ['src/plain.rs','value','pub fn value(v: u8) -> u8 {',false],
  ['src/before.rs','before','fn before<T>(val: T) -> T {',false],
];
let confirmed=0,refusedOnOld=0,retained=0,denials=0,parserProjections=0;
function denies(reply){assert(!reply.result&&[-32601,-32602].includes(reply.error?.code),JSON.stringify(reply));}
try {
 for(const [label,q,header,added] of cases){
  const src='// COMMENT_CANARY 🦀\r\n'+header+'\r\n    // BODY_CANARY\r\n    unreachable!()\r\n}\r\n';
  const facts=await parseSourceFile({relativePath:label,source:src});
  assert.equal(facts.parser,'tree-sitter');assert.equal(facts.parseError,false);
  const matches=facts.symbols.filter(s=>s.name===q);assert.equal(matches.length,1);
  const hit=matches[0];assert.equal(hit.kind,'function');assert.equal(hit.startLine,2);
  assert.deepEqual(queryTerms(q),[q]);parserProjections++;
  const symbol=call(label,src,'relai_inspect',{workspace:w,action:'symbol',symbol:q});
  assert.ok(symbol.result,JSON.stringify({label,symbol}));
  const found=symbol.result.structuredContent.definitions[0];
  assert.equal(found.name,hit.name);assert.equal(found.line,hit.startLine);assert.equal(found.column,hit.startColumn);
  for(const opts of [{},{maxResults:1,maxBytes:1000}]){
   const reply=call(label,src,'relai_search',args(label,q,opts));
   if(added&&mode==='control'){denies(reply);refusedOnOld++;continue;}
   const out=reply.result?.structuredContent;assert.equal(out?.ok,true,JSON.stringify(reply));
   assert.equal(out.resultCount,1);assert.equal(out.sourceBodyReturned,false);assert.equal(out.rankingPerformed,false);assert.equal(out.semanticResolution,false);
   const [row]=out.results;assert.equal(row.path,label);assert.equal(row.language,'rust');assert.equal(row.test,isTestPath(label));
   assert.deepEqual(row.snippets,[{line:hit.startLine,text:src.split('\r\n')[hit.startLine-1].trim()}]);
   assert.deepEqual(row.reasons,['exact-symbol:'+q]);assert.equal(row.declaration.name,hit.name);assert.equal(row.declaration.kind,hit.kind);assert.equal(row.declaration.column,hit.startColumn);
   assert.equal(row.declaration.sourceSha256,hash(src));
   if(added)confirmed++;else retained++;
  }
 }
 const label='src/check.rs',q='keep';
 for(const line of [
    'fn keep<T: Copy>(x:T) -> Vec<T> {','fn keep<const N: usize>() -> Vec<u8> {',
    'fn keep() -> impl Iterator<Item = u8> {','fn keep() -> Box<dyn Send> {',
    'fn keep() -> Array<u8, 3> {','fn keep() -> Vec<&T> {',
    'fn keep() -> Vec<Outer<A<B<C<D>>>>> {','fn keep() -> Vec<<T as Trait>::Item> {',
    'fn keep() -> Vec<T> where T: Into<U> {','fn keep() -> Vec<(u8, u8)> {',
    'fn keep() -> Vec<fn() -> u8> {','fn keep() -> A<B,C,D,E,F> {',
    'fn keep() -> Vec<u8> { v }','fn keep() -> Vec<u8> { // BODY_CANARY',
    'fn keep() -> Vec<\r\n u8> {']){
  const src=line+(line.endsWith(' v }')?'\n':'\n}\n');
  denies(call(label,src,'relai_search',args(label,q)));denials++;
 }
 const normal='fn keep<T>(x: T) -> Vec<T> {\n    x // BODY_CANARY\n}\n';
 for(const [src,a,grant] of [[normal+normal,args(label,q),[label]],[normal,args(label,q,{pathPrefix:'src/'}),[label]],
    [normal,args(label,q,{language:'python'}),[label]],[normal,args(label,q,{maxBytes:999}),[label]],
    [normal,args(label,q),null],[normal,args(label,q),[label,'src/keep.rs']],[normal,args(label,'keeper'),[label]]]){
  denies(call(label,src,'relai_search',a,grant));denials++;
 }
 assert.equal(fs.readFileSync(config,'utf8'),configText);
 console.log(JSON.stringify({revision,expectedSha,mode,parserProjections,confirmed,refusedOnOld,retained,denials,ordinary:'exact file Rust stdio',comparison:'tagged parser span and token, not stock indexing or semantic ranking'}));
} finally { fs.rmSync(root,{recursive:true,force:true}); }
