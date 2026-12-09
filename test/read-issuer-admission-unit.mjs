// Synthetic stock action admission. Only this private temporary profile is touched.
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
const root=fs.mkdtempSync(path.join(os.tmpdir(),'relai-issuer-test-'));
const project=path.join(root,'project'),state=path.join(root,'state'),configFile=path.join(root,'config.json');
fs.mkdirSync(project,{mode:0o700});fs.mkdirSync(state,{mode:0o700});fs.writeFileSync(path.join(project,'notes.txt'),'ordinary note');
const config={version:7,stateDir:state,auditLogPath:path.join(root,'audit.jsonl'),telemetry:{usageReportingEnabled:false,diagnosticsEnabled:false,endpoint:''},
  workspaces:{demo:{path:project,commands:{},testCommands:{}}}};
fs.writeFileSync(configFile,JSON.stringify(config),{mode:0o600});
const env={REL_AI_MCP_CONFIG:configFile,REL_AI_MCP_STATE_DIR:state,REL_AI_MCP_ISOLATED:'1',REL_AI_MCP_DISABLE_UPDATE_CHECK:'1',REL_AI_REDUCED_BACKGROUND_WORK:'1'};
const old=new Map(Object.entries(env).map(([k,v])=>[k,process.env[k]]));
Object.assign(process.env,env);
try {
  const {createStdioPrincipal}=await import('../src/mcp/principal.ts');
  const {callTool}=await import('../src/tools.js');
  const {outputSpillOwner,createOutputSpillWriter}=await import('../src/outputSpill.js');
  const {readArtifactResource}=await import('../src/artifactResources.js');
  const {relaiReadAsync}=await import('../src/localRepoBridge.js');
  const issuer={principal:createStdioPrincipal(),transportType:'stdio'}, other={principal:createStdioPrincipal(),transportType:'stdio'};
  const store=createOutputSpillWriter(config,outputSpillOwner({workspace:'demo',principal:issuer.principal}));
  store.start(Buffer.from('issued text'));const {outputRef}=await store.finish();
  const run=(args,ctx=issuer)=>callTool('relai_read',{workspace:'demo',independent:true,guidanceMode:'none',...args},ctx);
  const retained=await run({outputRef,byteOffset:0,maxBytes:1000});assert.equal(retained.items[0].content,'issued text');
  await assert.rejects(()=>run({outputRef},other),/not found for this authorized execution scope/i);
  const artifact=await run({paths:['notes.txt'],asResource:true});assert.equal(artifact.items[0].type,'artifact');
  const uri=artifact.resourceLink.uri;
  assert.equal(Buffer.from((await readArtifactResource(config,uri,issuer)).contents[0].blob,'base64').toString(),'ordinary note');
  await assert.rejects(()=>readArtifactResource(config,uri,other),/unavailable/i);
  // Direct helper callers with merely serializable metadata cannot recover
  // the actual issuer's spill or issue a resource, even for these known fixtures.
  const jsonOnly=JSON.parse(JSON.stringify({...issuer,taskId:'',issuerReadTicket:{}}));
  const ws={...config.workspaces.demo,alias:'demo'};
  for(const args of [{outputRef},{paths:['notes.txt'],asResource:true}])
    await assert.rejects(()=>relaiReadAsync(ws,config,args,jsonOnly),/Read authority is unavailable/);
  // A structurally identical internal object is not a weak-identity ticket.
  let invoked=false;const unrelated={take(){invoked=true;}};
  await assert.rejects(()=>relaiReadAsync(ws,config,{outputRef},{issuerReadTicket:unrelated}),/Read authority is unavailable/);
  assert.equal(invoked,false);
  // No extra context from a parent call can bleed into normal child admission.
  let inherited=false;const checked=await run({outputRef},{...issuer,issuerReadTicket:{take:()=>{inherited=true;throw Error('unused');}}});
  assert.equal(checked.items[0].content,'issued text');assert.equal(inherited,false);
  console.log('Stock Read issuer admission passed: taskless spill, artifact issue/redeem, independent principal refusal and no serializable/inherited authority.');
} finally {
  const {flushAuditWrites}=await import('../src/audit.js');await flushAuditWrites();
  const {repositoryIntelligence}=await import('../src/repository/intelligence/service.js');await repositoryIntelligence.shutdown();
  for(const [k,v] of old)if(v===undefined)delete process.env[k];else process.env[k]=v;
  fs.rmSync(root,{recursive:true,force:true,maxRetries:10,retryDelay:100});
}
