import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { createHash, randomBytes } from 'node:crypto';
import { createHttpMcpSession, postMcp } from './http-mcp.mjs';
import { startHttpTestServer, stopHttpTestServer } from './http-test-server.mjs';

export async function checkPackagedHttpSpill(packageRoot, {includeBatch = false, includeSingle = false, includeSources = false} = {}) {
  const home = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-retained-http-'));
  const state = path.join(home, 'state'), project = path.join(home, 'project'), secondary = path.join(home, 'secondary');
  const configPath = path.join(home, 'config.json'), token = randomBytes(32).toString('hex');
  let server;
  try {
    for (const dir of [state, project]) fs.mkdirSync(dir, { mode:0o700 });
    const fixture = Buffer.concat([Buffer.alloc(999, 0x61), Buffer.from('😀'), Buffer.from([0xff]), Buffer.from('\r\nfixture tail\r\n')]);
    fs.writeFileSync(path.join(project, 'stdout-fixture.dat'), fixture, {mode:0o600});
    if (includeBatch) {
      fs.writeFileSync(path.join(project, 'one.txt'), 'one\r\ntwo 🐝\r\nthree\n', {mode:0o600});
      fs.writeFileSync(path.join(project, 'two.txt'), 'whole\n', {mode:0o600});
    }
    const malformed = Buffer.concat([Buffer.alloc(7 * 1024, 0xff), Buffer.from('\r\ntail\n')]);
    if (includeSingle) {
      fs.writeFileSync(path.join(project,'malformed.txt'), malformed, {mode:0o600});
      fs.writeFileSync(path.join(project,'binary.txt'), Buffer.from([0x61,0,0x62]), {mode:0o600});
    }
    if (includeSources) {
      fs.mkdirSync(secondary, {mode:0o700});
      fs.writeFileSync(path.join(project,'twin.txt'),'primary twin\n',{mode:0o600});
      fs.writeFileSync(path.join(secondary,'twin.txt'),'secondary twin\r\n',{mode:0o600});
    }
    fs.writeFileSync(configPath, JSON.stringify({version:7, stateDir:state,
      telemetry:{usageReportingEnabled:false, diagnosticsEnabled:false, endpoint:''},
      workspaces:{acceptance:{path:project,commands:{},testCommands:{},
        ...(includeSources ? {sourcePaths:[project,project,secondary]} : {})}}}), {mode:0o600});
    server = await startHttpTestServer({root:packageRoot, configPath, token, stateDir:state,
      env:{HOME:home,TMPDIR:home,REL_AI_MCP_ISOLATED:'1',REL_AI_MCP_DISABLE_UPDATE_CHECK:'1',REL_AI_REDUCED_BACKGROUND_WORK:'1',NODE_DEBUG:'child_process'}});
    const launches = () => server.getStderr().split('\n').filter(x => /^\s*file: '\/proc\/\d+\/fd\/\d+'/.test(x)).length;
    const session = await createHttpMcpSession(server.base, {token});
    const args = {workspace:'acceptance',independent:true};
    const exec = await session.request('tools/call', {name:'relai_exec',arguments:{...args,
      executable:'/usr/bin/cat',argv:['stdout-fixture.dat'],maxOutputBytes:1000}});
    assert.equal(exec.response.status, 200);
    const spill = exec.body.result?.structuredContent;
    assert.equal(exec.body.result?.isError, false, spill?.error);
    assert.match(spill.stdoutOutputRef, /^spill_[A-Za-z0-9_-]{20,80}$/);
    const params={name:'relai_read',arguments:{workspace:'acceptance',outputRef:spill.stdoutOutputRef,maxBytes:1000,byteOffset:0}};
    const before = launches();
    const denied=await postMcp(server.base,{id:2,method:'tools/call',params,name:'relai_read',token:'foreign-synthetic'});
    assert.equal(denied.response.status,401); assert.equal(launches(),before);
    const read=await session.request('tools/call',params);
    assert.equal(read.response.status,200);
    assert.equal(read.body.result?.isError,false,read.body.result?.structuredContent?.error);
    const item=read.body.result?.structuredContent?.items?.[0];
    assert.equal(item.type,'output'); assert.equal(item.invalidUtf8,true);
    assert.equal(item.nextOffset,1000); assert.equal(item.truncated,true);
    assert.deepEqual(Buffer.from(item.base64,'base64'),fixture.subarray(0,1000));
    assert.equal(launches()-before,0,'the canonical cursor must not spawn a helper');
    const receipt = {generatedViaInstalledExec:true,byteCursor:true,exactSplitUtf8:true,badBearerDeniedBeforeHelper:true,inProcessCursor:true,verifiedHelperDispatches:0};
    if (includeBatch) {
      const batchParams = {name:'relai_read',arguments:{workspace:'acceptance',
        paths:['two.txt','one.txt'],ranges:[{path:'one.txt',startLine:2,endLine:2}],
        guidanceMode:'none',maxBytes:1000}};
      const beforeBatch = launches();
      const rejected = await postMcp(server.base,{id:3,method:'tools/call',params:batchParams,token:'foreign-synthetic'});
      assert.equal(rejected.response.status,401);
      assert.equal(launches(),beforeBatch);
      const reply = await session.request('tools/call',batchParams);
      assert.equal(reply.response.status,200);
      const batch = reply.body.result?.structuredContent;
      assert.equal(reply.body.result?.isError,false,batch?.error);
      assert.deepEqual(batch.items.map(row => [row.path,row.content,row.lineRange ?? null]), [
        ['two.txt','whole\n',null],
        ['one.txt','two 🐝\r\n',{startLine:2,endLine:2,totalLines:4}]
      ]);
      assert.deepEqual([batch.requestedCount,batch.returnedCount,batch.skipped],[2,2,undefined]);
      assert.equal(launches()-beforeBatch,1,'one package-pinned helper owns the complete authenticated batch');
      receipt.ordinaryBatch = {orderedMixedSelection:true,badBearerDeniedBeforeHelper:true,verifiedHelperDispatches:1};
    }
    if (includeSingle) {
      const request = label => ({name:'relai_read',arguments:{workspace:'acceptance',paths:[label]}});
      const singleParams = request('malformed.txt');
      const beforeSingle = launches();
      const rejected = await postMcp(server.base,{id:4,method:'tools/call',params:singleParams,token:'foreign-synthetic'});
      assert.equal(rejected.response.status,401);
      assert.equal(launches(),beforeSingle);
      const reply = await session.request('tools/call',singleParams);
      assert.equal(reply.response.status,200);
      const a = reply.body.result;
      assert.equal(a?.isError,false,a?.structuredContent?.error);
      const file = a.structuredContent.items[0];
      assert.equal(file.content,malformed.toString('utf8'));
      assert.equal(file.sha256,createHash('sha256').update(malformed).digest('hex'));
      assert.equal(file.bytes,malformed.length);
      assert.equal(file.returnedBytes,Buffer.byteLength(file.content));
      assert(file.returnedBytes > 16 * 1024); assert.equal(file.truncated,false);
      assert.equal(launches()-beforeSingle,1);
      const binary = await session.request('tools/call',request('binary.txt'));
      const b = binary.body.result;
      assert.equal(binary.response.status,200); assert.equal(b?.isError,true);
      assert.deepEqual(b.structuredContent.skipped,[{path:'binary.txt',reason:'binary-looking file'}]);
      assert.equal(b.structuredContent.returnedCount,0);
      assert.equal(launches()-beforeSingle,2);
      receipt.ordinarySingle = {defaultLossyWholeFile:true,rawDigestCorrect:true,binarySkip:true,
        badBearerDeniedBeforeHelper:true,verifiedHelperDispatches:2};
    }
    if (includeSources) {
      const request = paths => ({name:'relai_read',arguments:{workspace:'acceptance',paths}});
      const params = request(['source:2/twin.txt','twin.txt']);
      const beforeSources = launches();
      const rejected = await postMcp(server.base,{id:5,method:'tools/call',params,token:'foreign-synthetic'});
      assert.equal(rejected.response.status,401);
      assert.equal(launches(),beforeSources);

      const reply = await session.request('tools/call',params);
      assert.equal(reply.response.status,200);
      assert.equal(reply.body.result?.isError,false,reply.body.result?.structuredContent?.error);
      const data = reply.body.result.structuredContent;
      assert.deepEqual(data.items.map(row=>[row.path,row.content,row.writeHint,row.writeGuidance]),[
        ['source:2/twin.txt','secondary twin\r\n','Secondary source folders are read-only context. Edit files in the primary repository only.',undefined],
        ['twin.txt','primary twin\n',undefined,undefined]
      ]);
      assert.equal(data.requestedCount,2);
      assert.equal(data.returnedCount,2);
      assert.equal(launches()-beforeSources,1);
      const unconfigured = await session.request('tools/call',request(['source:3/twin.txt']));
      assert.equal(unconfigured.response.status,200);
      assert.equal(unconfigured.body.result?.isError,true);
      assert.match(unconfigured.body.result?.structuredContent?.skipped?.[0]?.reason ?? '',/Unknown workspace source folder 3/);
      assert.equal(launches()-beforeSources,1);
      receipt.ordinarySources = {separateRootsAndOrderedResults:true,secondaryReadOnlyHint:true,
        badBearerDeniedBeforeHelper:true,unconfiguredBeforeHelper:true,verifiedHelperDispatches:1};
    }
    return receipt;
  } finally {
    if (server) await stopHttpTestServer(server.child);
    fs.rmSync(home,{recursive:true,force:true});
  }
}
