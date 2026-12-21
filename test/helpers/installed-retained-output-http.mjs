import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { execFile } from 'node:child_process';
import { createHash, randomBytes } from 'node:crypto';
import { createHttpMcpSession, postMcp } from './http-mcp.mjs';
import { observeInstalledBegin, waitForInstalledStage2Dispatch, assertInstalledExecUnavailable, assertInstalledExecCancellation, assertInstalledWorkResult, observeInstalledExecutableDescriptors, reserveHttpTestPort,
  startHttpTestServer, stopHttpTestServer } from './http-test-server.mjs';

export async function checkPackagedHttpSpill(packageRoot, {includeBatch = false, includeSingle = false, includeSources = false,
  includeCompose = false, includeWorkArtifact = false, stage2Artifact = null, execArtifact = null} = {}) {
  const home = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-retained-http-'));
  const state = path.join(home, 'state'), project = path.join(home, 'project'), secondary = path.join(home, 'secondary');
  const configPath = path.join(home, 'config.json'), token = randomBytes(32).toString('hex');
  let server;
  const stage2Frames = [], stage2Correlations = new Set(), stage2Dispatches = {};
  const witnessedOwners = [];
  const service = stage2Artifact ?? execArtifact;
  const watchExecutable = service && observeInstalledExecutableDescriptors([{
    binaryPath:service.binaryPath, sha256:service.serviceSha256, kind:'canonical'
  }]);
  try {
    for (const dir of [state, project]) fs.mkdirSync(dir, { mode:0o700 });
    const fixture = Buffer.concat([Buffer.alloc(999, 0x61), Buffer.from('😀'), Buffer.from([0xff]), Buffer.from('\r\nfixture tail\r\n')]);
    fs.writeFileSync(path.join(project, 'stdout-fixture.dat'), fixture, {mode:0o600});
    if (includeCompose) fs.writeFileSync(path.join(project, 'compose-read.txt'), 'Packaged HTTP Compose Read fixture\n', {mode:0o600});
    const artifactBytes = Buffer.from('Packaged HTTP artifact fixture\n', 'utf8');
    if (includeWorkArtifact) fs.writeFileSync(path.join(project, 'artifact.bin'), artifactBytes, {mode:0o600});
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
      // A zero port would force isolated mode even with the ordinary profile
      // flag. The selected default proof must run the real profile lifecycle.
      port:service ? await reserveHttpTestPort() : 0,
      onStderrLine:watchExecutable ? (line,pid) => {
        if (line.startsWith('REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH=')) stage2Frames.push(line);
        const kind = watchExecutable(line,pid);
        const launch = /^\s*file: '([^']+)',?$/u.exec(line);
        if (launch) witnessedOwners.push(kind ??
          (['git','/usr/bin/git','/bin/git'].includes(launch[1]) ? 'git-observation' : 'unverified'));
      } : undefined,
      env:{HOME:home,TMPDIR:home,REL_AI_MCP_ISOLATED:service ? '0' : '1',
        ...(service ? { REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH:'1' } : {}),
        // Match the stdio fixture's known system Git and Node paths.
        ...(execArtifact ? { PATH:path.dirname(process.execPath) + ':/usr/bin:/bin' } : {}),
        REL_AI_MCP_DISABLE_UPDATE_CHECK:'1',REL_AI_REDUCED_BACKGROUND_WORK:'1',NODE_DEBUG:'child_process'}});
    const launches = () => stage2Artifact ? witnessedOwners.length
      : server.getStderr().split('\n').filter(x => /^\s*file: '\/proc\/\d+\/fd\/\d+'/.test(x)).length;
    const checkReadLaunches = (start, count, message) => {
      assert.equal(launches()-start,count,message);
      if (stage2Artifact) assert.deepEqual(witnessedOwners.slice(start),Array(count).fill('canonical'),message);
    };
    const session = await createHttpMcpSession(server.base, {token});
    const beginIssuers = [];
    const issueWork = (params,options) => {
      const send = () => session.request('tools/call',params,options);
      return execArtifact && params.name === 'relai_work' && params.arguments?.action === 'begin'
        ? observeInstalledBegin({launches:witnessedOwners,stage2Frames,stage2Correlations},
          'streamable-http',beginIssuers,send) : send();
    };
    const requestRead = async (method, params, label, composeFrames) => {
      const start = stage2Frames.length;
      const reply = await session.request(method, params);
      if (stage2Artifact) stage2Dispatches[label] = await waitForInstalledStage2Dispatch(stage2Frames, start, {
        transport:'streamable-http', method, label:`HTTP ${label}`, correlations:stage2Correlations, composeFrames
      });
      return reply;
    };
    const args = {workspace:'acceptance',independent:true};
    const execParams = {name:'relai_exec',arguments:{...args,
      executable:'/usr/bin/cat',argv:['stdout-fixture.dat'],maxOutputBytes:1000}};
    const execCounts = () => [witnessedOwners.length,stage2Frames.length];
    // Withholding the owner changes its startup-pinned ctime even after
    // restoration. Complete cancellation before measuring the spill/Read calls.
    const cancelDispatches = [];
    const cancellation = execArtifact ? await assertInstalledExecCancellation({
      transport:'streamable-http',correlations:stage2Correlations,cancelDispatches,
      artifact:execArtifact,project,state,owners:witnessedOwners,frames:stage2Frames,
      request:async (id,params) => {
        const {body,response}=await issueWork(params,{id});
        assert.equal(response.status,200);
        return body;
      }
    }) : null;
    const doctor = execArtifact ? await prepareInstalledDoctorHealth({packageRoot,home,state,configPath,base:server.base,token}) : null;
    let doctorHealth;
    const workResult = execArtifact ? await assertInstalledWorkResult({
      cancelDispatches,
      observeLiveMutation:doctor ? async turn => {doctorHealth = await doctor.observe(turn);} : undefined,
      artifact:execArtifact,project,state,owners:witnessedOwners,frames:stage2Frames,transport:'streamable-http',
      correlations:stage2Correlations,request:async (id,params) => {
        const {body,response}=await issueWork(params,{id});
        assert.equal(response.status,200);
        return body;
      },
      deny:async params => {
        const before = execCounts();
        const denied = await postMcp(server.base,{id:925,method:'tools/call',params,token:'foreign-synthetic'});
        assert.equal(denied.response.status,401);
        assert.deepEqual(execCounts(),before);
      }
    }) : null;
    const [execStart,frameStart] = execCounts();
    if (execArtifact) {
      const denied = await postMcp(server.base,{id:101,method:'tools/call',params:execParams,token:'foreign-synthetic'});
      assert.equal(denied.response.status,401);
      assert.deepEqual(execCounts(),[execStart,frameStart]);
    }
    const exec = await session.request('tools/call',execParams);
    assert.equal(exec.response.status, 200);
    const spill = exec.body.result?.structuredContent;
    assert.equal(exec.body.result?.isError, false, spill?.error);
    assert.match(spill.stdoutOutputRef, /^spill_[A-Za-z0-9_-]{20,80}$/);
    assert.deepEqual([spill.executed,spill.commandSucceeded,spill.exitCode,spill.stdoutBytes,spill.stdoutTruncated],
      [true,true,0,fixture.length,true]);
    const execDispatches = execArtifact ? await waitForInstalledStage2Dispatch(stage2Frames,frameStart,{
      transport:'streamable-http',routedBinding:'relai_exec:default',label:'HTTP Exec',correlations:stage2Correlations
    }) : [];
    if (execArtifact) assert.deepEqual(witnessedOwners.slice(execStart),['canonical']);
    const checkExecLoss = async alreadyWithheld => {
      if (!execArtifact) return;
      await assertInstalledExecUnavailable({artifact:execArtifact,alreadyWithheld,counts:execCounts,
        request:async () => {
          await workResult.withheld();
          const denied = await session.request('tools/call',execParams);
          assert.equal(denied.response.status,200);
          return denied.body;
        }
      });
    };
    const params={name:'relai_read',arguments:{workspace:'acceptance',outputRef:spill.stdoutOutputRef,maxBytes:1000,byteOffset:0}};
    const before = launches();
    const denied=await postMcp(server.base,{id:2,method:'tools/call',params,name:'relai_read',token:'foreign-synthetic'});
    assert.equal(denied.response.status,401); assert.equal(launches(),before);
    const read=await requestRead('tools/call',params,'directReadDispatches');
    assert.equal(read.response.status,200);
    assert.equal(read.body.result?.isError,false,read.body.result?.structuredContent?.error);
    const item=read.body.result?.structuredContent?.items?.[0];
    assert.equal(item.type,'output'); assert.equal(item.invalidUtf8,true);
    assert.equal(item.nextOffset,1000); assert.equal(item.truncated,true);
    assert.deepEqual(Buffer.from(item.base64,'base64'),fixture.subarray(0,1000));
    const cursorLaunches = stage2Artifact ? 1 : 0;
    checkReadLaunches(before,cursorLaunches,'retained cursor must use only its selected installed owner');
    const receipt = {generatedViaInstalledExec:true,byteCursor:true,exactSplitUtf8:true,badBearerDeniedBeforeHelper:true,
      inProcessCursor:!stage2Artifact,verifiedHelperDispatches:cursorLaunches};
    if (includeBatch) {
      const batchParams = {name:'relai_read',arguments:{workspace:'acceptance',
        paths:['two.txt','one.txt'],ranges:[{path:'one.txt',startLine:2,endLine:2}],
        guidanceMode:'none',maxBytes:1000}};
      const beforeBatch = launches();
      const rejected = await postMcp(server.base,{id:3,method:'tools/call',params:batchParams,token:'foreign-synthetic'});
      assert.equal(rejected.response.status,401);
      assert.equal(launches(),beforeBatch);
      const reply = await requestRead('tools/call',batchParams,'batchReadDispatches');
      assert.equal(reply.response.status,200);
      const batch = reply.body.result?.structuredContent;
      assert.equal(reply.body.result?.isError,false,batch?.error);
      assert.deepEqual(batch.items.map(row => [row.path,row.content,row.lineRange ?? null]), [
        ['two.txt','whole\n',null],
        ['one.txt','two 🐝\r\n',{startLine:2,endLine:2,totalLines:4}]
      ]);
      assert.deepEqual([batch.requestedCount,batch.returnedCount,batch.skipped],[2,2,undefined]);
      checkReadLaunches(beforeBatch,1,'one pinned executable owns the complete authenticated batch');
      receipt.ordinaryBatch = {orderedMixedSelection:true,badBearerDeniedBeforeHelper:true,verifiedHelperDispatches:1};
    }
    if (includeSingle) {
      const request = label => ({name:'relai_read',arguments:{workspace:'acceptance',paths:[label]}});
      const singleParams = request('malformed.txt');
      const beforeSingle = launches();
      const rejected = await postMcp(server.base,{id:4,method:'tools/call',params:singleParams,token:'foreign-synthetic'});
      assert.equal(rejected.response.status,401);
      assert.equal(launches(),beforeSingle);
      const reply = await requestRead('tools/call',singleParams,'singleReadDispatches');
      assert.equal(reply.response.status,200);
      const a = reply.body.result;
      assert.equal(a?.isError,false,a?.structuredContent?.error);
      const file = a.structuredContent.items[0];
      assert.equal(file.content,malformed.toString('utf8'));
      assert.equal(file.sha256,createHash('sha256').update(malformed).digest('hex'));
      assert.equal(file.bytes,malformed.length);
      assert.equal(file.returnedBytes,Buffer.byteLength(file.content));
      assert(file.returnedBytes > 16 * 1024); assert.equal(file.truncated,false);
      checkReadLaunches(beforeSingle,1,'single Read must use the selected installed executable');
      const binary = await session.request('tools/call',request('binary.txt'));
      const b = binary.body.result;
      assert.equal(binary.response.status,200); assert.equal(b?.isError,true);
      assert.deepEqual(b.structuredContent.skipped,[{path:'binary.txt',reason:'binary-looking file'}]);
      assert.equal(b.structuredContent.returnedCount,0);
      checkReadLaunches(beforeSingle,2,'binary refusal must preserve the selected installed boundary');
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

      const reply = await requestRead('tools/call',params,'configuredSourceDispatches');
      assert.equal(reply.response.status,200);
      assert.equal(reply.body.result?.isError,false,reply.body.result?.structuredContent?.error);
      const data = reply.body.result.structuredContent;
      assert.deepEqual(data.items.map(row=>[row.path,row.content,row.writeHint,row.writeGuidance]),[
        ['source:2/twin.txt','secondary twin\r\n','Secondary source folders are read-only context. Edit files in the primary repository only.',undefined],
        ['twin.txt','primary twin\n',undefined,undefined]
      ]);
      assert.equal(data.requestedCount,2);
      assert.equal(data.returnedCount,2);
      checkReadLaunches(beforeSources,1,'configured sources must use the selected installed executable');
      const unconfigured = await session.request('tools/call',request(['source:3/twin.txt']));
      assert.equal(unconfigured.response.status,200);
      assert.equal(unconfigured.body.result?.isError,true);
      assert.match(unconfigured.body.result?.structuredContent?.skipped?.[0]?.reason ?? '',/Unknown workspace source folder 3/);
      const sourceLaunches = stage2Artifact ? 2 : 1;
      checkReadLaunches(beforeSources,sourceLaunches,'unconfigured source must be denied by its owner, not a fallback');
      receipt.ordinarySources = {separateRootsAndOrderedResults:true,secondaryReadOnlyHint:true,
        badBearerDeniedBeforeHelper:true,unconfiguredBeforeHelper:!stage2Artifact,verifiedHelperDispatches:sourceLaunches};
    }
    if (includeCompose) {
      const composeParams = {name:'relai_compose',arguments:{workspace:'acceptance',
        code:"const read = await tools.relai_read({paths:['compose-read.txt'], guidanceMode:'none'}); text(read);"}};
      const beforeCompose = launches();
      const rejected = await postMcp(server.base,{id:6,method:'tools/call',params:composeParams,token:'foreign-synthetic'});
      assert.equal(rejected.response.status,401);
      assert.equal(launches(),beforeCompose,'bad Compose bearer reached the installed service');
      const outerCompose = [];
      const reply = await requestRead('tools/call',composeParams,'composeNestedReadDispatches',outerCompose);
      assert.equal(reply.response.status,200);
      assert.equal(reply.body.result?.isError,false,reply.body.result?.structuredContent?.error);
      const composition = reply.body.result.structuredContent;
      assert.equal(composition.ok,true);
      assert.deepEqual([composition.calls.length,composition.calls[0]?.tool,composition.calls[0]?.status,composition.calls[0]?.ok],
        [1,'relai_read','completed',true]);
      const nestedRead = JSON.parse(composition.outputs[0].text);
      assert.deepEqual([nestedRead.ok,nestedRead.workspace,nestedRead.returnedCount,nestedRead.items[0].path,nestedRead.items[0].content],
        [true,'acceptance',1,'compose-read.txt','Packaged HTTP Compose Read fixture\n']);
      assert.equal(composition.calls[0].dispatched,true);
      assert.equal(composition.unsettledCalls,0);
      assert.match(composition.compositionOutputRef,/^spill_[A-Za-z0-9_-]{20,80}$/);
      checkReadLaunches(beforeCompose,stage2Artifact ? 2 : 1,'packaged HTTP Compose did not dispatch the installed Read route');
      receipt.composedRead = {samePackagedHttpInstall:true,nestedRead:true,nestedTool:'relai_read',
        badBearerDeniedBeforeDispatch:true,verifiedHelperDispatches:stage2Artifact ? 2 : 1,
        ...(stage2Artifact ? {dispatches:outerCompose,serviceSha256:stage2Artifact.serviceSha256,
          releaseArtifactSha256:stage2Artifact.archiveSha256} : {})};
    }
    if (includeWorkArtifact) {
      const workArgs = {action:'begin',workspace:'acceptance',mode:'normal',bootstrap:'none',
        title:'Packaged HTTP Work fixture',objective:'Exercise the installed HTTP Work route.',
        steps:[{id:'read',title:'Read the fixture',status:'pending'}]};
      const beforeWork = launches();
      const workDenied = await postMcp(server.base,{id:7,method:'tools/call',
        params:{name:'relai_work',arguments:workArgs},token:'foreign-synthetic'});
      assert.equal(workDenied.response.status,401);
      assert.equal(launches(),beforeWork,'bad Work bearer reached the installed service');
      const begun = await issueWork({name:'relai_work',arguments:workArgs});
      assert.equal(begun.response.status,200);
      assert.equal(begun.body.result?.isError,false,begun.body.result?.structuredContent?.error);
      const work = begun.body.result.structuredContent;
      assert.equal(work.ok,true);
      assert.match(work.work_id,/^[a-f0-9-]{36}$/);
      const statusArgs = {action:'status',workspace:'acceptance',work_id:work.work_id,detail:'compact'};
      const statusStart = stage2Frames.length, beforeStatus = witnessedOwners.length;
      const status = await session.request('tools/call',{name:'relai_work',arguments:statusArgs});
      assert.equal(status.response.status,200);
      assert.equal(status.body.result?.isError,false,status.body.result?.structuredContent?.error);
      assert.equal(status.body.result.structuredContent.work_id,work.work_id);
      assert.equal(status.body.result.structuredContent.ok,true);
      if (stage2Artifact) {
        await waitForInstalledStage2Dispatch(stage2Frames,statusStart,{
          transport:'streamable-http',routedBinding:'relai_work:status',label:'HTTP artifact Work Status',
          correlations:stage2Correlations
        });
        assert.deepEqual(witnessedOwners.slice(beforeStatus),['canonical']);
      }
      const beforeStatusDenied = launches();
      const statusDenied = await postMcp(server.base,{id:8,method:'tools/call',
        params:{name:'relai_work',arguments:statusArgs},token:'foreign-synthetic'});
      assert.equal(statusDenied.response.status,401);
      assert.equal(launches(),beforeStatusDenied,'bad Work status bearer reached the installed service');

      const artifactParams = {name:'relai_read',arguments:{workspace:'acceptance',paths:['artifact.bin'],asResource:true}};
      const beforeIssue = launches();
      const issueDenied = await postMcp(server.base,{id:9,method:'tools/call',params:artifactParams,token:'foreign-synthetic'});
      assert.equal(issueDenied.response.status,401);
      assert.equal(launches(),beforeIssue,'bad artifact bearer reached the installed service');
      const issued = await requestRead('tools/call',artifactParams,'artifactIssueDispatches');
      assert.equal(issued.response.status,200);
      assert.equal(issued.body.result?.isError,false,issued.body.result?.structuredContent?.error);
      const issuedBody = issued.body.result.structuredContent;
      const link = issued.body.result.content.find(item => item.type === 'resource_link');
      assert.equal(issuedBody.ok,true);
      assert.match(link?.uri ?? '',/^relai:\/\/artifact\/[A-Za-z0-9_-]+$/);
      assert.deepEqual(issuedBody.resourceLink,link);
      assert.deepEqual(issuedBody.items?.map(item => [item.type,item.path,item.bytes,item.resourceUri]),
        [['artifact','artifact.bin',artifactBytes.length,link.uri]]);
      if (stage2Artifact) checkReadLaunches(beforeIssue,1,'artifact issuance must launch only canonical Read');
      const beforeRedeem = launches();
      const redeemed = await requestRead('resources/read',{uri:link.uri},'artifactRedeemDispatches');
      assert.equal(redeemed.response.status,200);
      assert.equal(redeemed.body?.error,undefined,JSON.stringify(redeemed.body));
      assert.equal(redeemed.body.result?.contents?.length,1);
      const content = redeemed.body.result.contents[0];
      assert.deepEqual([content.uri,content.mimeType,content.blob],
        [link.uri,'application/octet-stream',artifactBytes.toString('base64')]);
      if (stage2Artifact) checkReadLaunches(beforeRedeem,1,'artifact redemption must launch only canonical Read');
      const beforeRedeemDenied = launches();
      const redeemDenied = await postMcp(server.base,{id:10,method:'resources/read',
        params:{uri:link.uri},token:'foreign-synthetic'});
      assert.equal(redeemDenied.response.status,401);
      assert.equal(launches(),beforeRedeemDenied,'bad artifact redemption bearer reached the installed service');
      const httpArtifact = {samePackagedHttpInstall:true,privateResourceLink:true,
        binaryRoundTripBytes:artifactBytes.length,badBearerDeniedBeforeIssue:true,
        badBearerDeniedBeforeRedemption:true,resourceUriBound:true,
        canonicalUnavailable:{status:'deferred',normalReadBinding:false,
          reason:'installed public selector is not switched'}};
      if (stage2Artifact) {
        const canonical = stage2Artifact.binaryPath;
        const withheld = `${canonical}.acceptance-withheld-${process.pid}`;
        const canonicalInfo = fs.lstatSync(canonical, {bigint:true});
        assert(canonicalInfo.isFile() && (canonicalInfo.mode & 0o111n) !== 0n
          && (canonicalInfo.mode & 0o022n) === 0n,
        'canonical HTTP executable must be a regular non-writable installed file');
        const canonicalSha256 = createHash('sha256').update(fs.readFileSync(canonical)).digest('hex');
        assert.equal(canonicalSha256, stage2Artifact.serviceSha256,
          'canonical HTTP executable digest must match the release artifact');
        assert(!fs.existsSync(withheld), 'canonical HTTP negative fixture path unexpectedly exists');
        const beforeRedeemUnavailable = launches();
        fs.renameSync(canonical, withheld);
        try {
          const unavailable = await session.request('resources/read',{uri:link.uri});
          assert.ok(unavailable.body?.error, JSON.stringify(unavailable.body));
          assert.equal(unavailable.body?.result,undefined,
            'an issued Rust artifact must not be redeemed by the legacy JavaScript resource owner');
          assert.equal(unavailable.body?.error?.message,
            'The installed native action could not complete this request.',
            'canonical HTTP artifact loss must map to the installed native refusal');
          const issueUnavailable = await session.request('tools/call',artifactParams);
          assert(issueUnavailable.body?.error || issueUnavailable.body?.result?.isError,
            'same-package public Read must deny when its canonical executable is withheld');
          assert.equal(issueUnavailable.body?.result?.structuredContent?.resourceLink,undefined);
          assert(!issueUnavailable.body?.result?.content?.some(item => item?.type === 'resource_link'));
          const readUnavailable = await session.request('tools/call', {name:'relai_read',
            arguments:{...args, paths:['artifact.bin'], guidanceMode:'none'}});
          assert(readUnavailable.body?.error || readUnavailable.body?.result?.isError);
          assert.equal(readUnavailable.body?.result?.structuredContent?.items,undefined);
          if (includeCompose) {
            const deniedCompose = await session.request('tools/call',{name:'relai_compose',arguments:{
              workspace:'acceptance',code:"const read = await tools.relai_read({paths:['compose-read.txt']}); text(read);"
            }});
            assert.equal(deniedCompose.body?.result?.isError,true);
            const lost = deniedCompose.body.result.structuredContent;
            assert.equal(lost.errorCode,'NATIVE_ACTION_UNAVAILABLE');
            for (const key of ['calls','outputs','compositionId','compositionOutputRef']) assert(!Object.hasOwn(lost,key));
            receipt.composedRead.canonicalUnavailable = true;
          }
          await checkExecLoss(true);
          assert.equal(launches(),beforeRedeemUnavailable,
            'HTTP Read and artifact redemption after canonical loss must not launch a fallback');
          httpArtifact.canonicalUnavailable = {status:'passed',normalReadBinding:true,readDenied:true,
            canonicalSha256,usedLegacyFallback:false};
        } finally {
          if (fs.existsSync(withheld)) fs.renameSync(withheld,canonical);
          assert.equal(createHash('sha256').update(fs.readFileSync(canonical)).digest('hex'), canonicalSha256,
            'canonical HTTP negative fixture did not restore the measured executable');
        }
      }
      receipt.httpWork = {samePackagedHttpInstall:true,beginAndStatus:true,
        badBearerDeniedBeforeDispatch:true,workIdBound:true};
      receipt.httpArtifact = httpArtifact;
    }
    if (execArtifact) {
      if (!stage2Artifact || !includeWorkArtifact) await checkExecLoss(false);
      assert.equal(beginIssuers.length,5+Number(includeWorkArtifact));
      receipt.beginIssuers = beginIssuers;
      assert(doctorHealth, 'the ordinary installed command must observe the live HTTP mutation');
      receipt.doctorHealth = {...doctorHealth, ...(stage2Artifact ? await doctor.verifyAssetLoss() : {})};
      receipt.workResult = workResult.receipt;
      receipt.workStatus = workResult.statusReceipt;
      receipt.workPlan = workResult.planReceipt;
      receipt.workContext = workResult.contextReceipt;
      receipt.workStop = workResult.stopReceipt;
      receipt.workCancel = workResult.cancelReceipt;
      receipt.execEvidence = {cancellation,canonicalProcess:true,exactArchive:true,canonicalUnavailable:true,
        badBearerDeniedBeforeDispatch:true,serviceSha256:execArtifact.serviceSha256,
        releaseArtifactSha256:execArtifact.archiveSha256,productionDispatches:execDispatches};
    }
    if (stage2Artifact) {
      assert(stage2Dispatches.directReadDispatches);
      assert(stage2Dispatches.composeNestedReadDispatches,
        'Stage-2 installed HTTP acceptance requires the ordinary Compose call to emit nested Read evidence');
      assert(stage2Dispatches.artifactIssueDispatches && stage2Dispatches.artifactRedeemDispatches,
        'Stage-2 installed HTTP acceptance requires separate artifact issue and redemption evidence');
      receipt.stage2Evidence = {
        canonicalProcess:witnessedOwners.includes('canonical'), exactArchive:true, readFallbackAbsent:true,
        canonicalReadLaunches:witnessedOwners.slice(execStart).filter(owner => owner === 'canonical').length
          - execDispatches.length - 2 * Number(includeWorkArtifact) - Number(includeCompose),
        ...stage2Dispatches
      };
    }
    return receipt;
  } finally {
    if (server) await stopHttpTestServer(server.child);
    fs.rmSync(home,{recursive:true,force:true});
  }
}


// Use the ordinary installed HTTP listener and its active Work Result guest.
// No test-owned service, mutation authority, or new public tool is introduced.
async function prepareInstalledDoctorHealth({packageRoot,home,state,configPath,base,token}) {
  const boot = await fetch(base + '/dashboard?token=' + encodeURIComponent(token),{
    redirect:'error',signal:AbortSignal.timeout(5000)
  });
  assert.equal(boot.status,200);
  await boot.body?.cancel();
  const cookie = boot.headers.getSetCookie().map(value => value.split(';',1)[0])
    .find(value => /^relai_dashboard_session=[A-Za-z0-9_-]{43}$/u.test(value));
  assert(cookie,'the normal dashboard must issue its authenticated session');
  const overview = '/api/dashboard/v10';
  const diagnostics = '/api/diagnostics?workspace=acceptance';
  const checkHttp = async (route,authenticated = true) => {
    const response = await fetch(base + route,{
      headers:authenticated ? {cookie,connection:'close'} : {connection:'close'},
      redirect:'error',signal:AbortSignal.timeout(4500)
    });
    assert.equal(response.status,authenticated ? 200 : 401);
    return response.json();
  };
  for (const route of [overview,diagnostics]) await checkHttp(route,false);
  // Observe the same genuine route before the owned guest starts, warming
  // normal renderer/Git diagnostics without changing the finite live window.
  await Promise.all([checkHttp(overview),checkHttp(diagnostics)]);
  const cli = path.join(path.dirname(packageRoot),'.bin','relai-mcp-config');
  assert.equal(fs.realpathSync(cli),path.join(packageRoot,'bin','relai-mcp-config.js'));
  const runDoctor = args => new Promise((resolve,reject) => {
    execFile(process.execPath,[cli,'doctor',...args],{
      cwd:packageRoot,timeout:4000,maxBuffer:512*1024,
      env:{PATH:path.dirname(process.execPath) + ':/usr/bin:/bin', HOME:home,TMPDIR:home,
        REL_AI_MCP_CONFIG:configPath,REL_AI_MCP_STATE_DIR:state}
    },(error,stdout,stderr) => {
      if (error && (error.killed || error.signal || !Number.isInteger(error.code))) {
        reject(new Error('The ordinary installed Doctor command could not complete its fixture.'));
      } else resolve({status:error?.code ?? 0,stdout,stderr});
    });
  });
  const observe = async ({workspace,workId,ownerPid}) => {
    assert.equal(workspace,'acceptance');
    const root = path.join(state,'active-mutations-v3');
    const records = [];
    const dirs = fs.readdirSync(root,{withFileTypes:true});
    assert(dirs.length <= 4,'one disposable configured workspace has only bounded recovery slots');
    for (const dir of dirs) {
      assert(dir.isDirectory() && /^[a-f0-9]{64}$/u.test(dir.name));
      const parent = path.join(root,dir.name);
      const entries = fs.readdirSync(parent,{withFileTypes:true});
      assert(entries.length <= 8,'only test-owned mutation markers may remain');
      for (const entry of entries) {
        const file = path.join(parent,entry.name);
        const stat = fs.lstatSync(file);
        assert(entry.isFile() && entry.name.endsWith('.json') && stat.nlink === 1 && stat.size <= 65536);
        const bytes = fs.readFileSync(file);
        const row = JSON.parse(bytes.toString('utf8'));
        if (row.workspace === workspace && row.taskId === workId
            && row.pid === ownerPid && row.phase === 'active') records.push({file,bytes});
      }
    }
    assert.equal(records.length,1,'the exact already-observed producer owns one live durable marker');
    const [{file,bytes}] = records;
    const [dashboard,report,cold] = await Promise.all([checkHttp(overview),checkHttp(diagnostics),runDoctor([])]);
    assert.equal(cold.status,2,'Installed Doctor must return exit 2 for the other process live record.');
    const independent = JSON.parse(cold.stdout);
    assert.equal(dashboard.health?.workspaces?.find(row => row.alias === workspace)?.mutationBlock,null);
    assert.equal(report.scope?.workspace,workspace);
    assert(Array.isArray(report.findings) && !report.findings.some(row => row.code === 'workspace_mutation_blocked'),
      'authenticated service diagnostics must distinguish its own live scope from recovery');
    assert.equal(independent.ok,false);
    const blocked = independent.findings?.filter(row => row.code === 'workspace_mutation_blocked');
    assert.equal(blocked?.length,1);
    assert.equal(blocked[0].workspace,workspace);
    assert.equal(blocked[0].mutationBlock?.code,'WORKSPACE_MUTATION_TERMINATION_UNCERTAIN');
    for (const key of ['pid','file','runtimeId','operationId','authority']) assert(!Object.hasOwn(blocked[0].mutationBlock,key));
    assert.deepEqual(fs.readFileSync(file),bytes,'the three real reads must leave the live record byte-identical');
    return {ordinaryDoctor:true,authenticatedDashboard:true,authenticatedDiagnostics:true,
      unauthorizedDenied:true,independentProcessBlocked:true,ownerServiceUnblocked:true,unchangedRecord:true};
  };
  const verifyAssetLoss = async () => {
    // The acceptance install is disposable. Withhold only the exact verified
    // member, after the live service witnesses, and restore it before return.
    const asset = path.join(packageRoot,'bin','relai-native','diagnostics','project.wasm');
    const owner = path.join(packageRoot,'src','mutationHealthOwner.js');
    for (const file of [asset,owner]) {
      const entry = fs.lstatSync(file);
      assert(entry.isFile() && entry.nlink === 1 && fs.realpathSync(file) === file);
    }
    const original = fs.readFileSync(asset);
    const projectionSha256 = createHash('sha256').update(original).digest('hex');
    const declaration = fs.readFileSync(owner,'utf8');
    assert(declaration.split('\n').includes("const DIAGNOSTICS_SHA256 = '" + projectionSha256 + "';"));
    assert(!declaration.includes('projectWorkspaceMutationHealth'),'selected npm must not carry the stock JS classifier');
    const held = asset + '.doctor-withheld';
    assert(!fs.lstatSync(held,{throwIfNoEntry:false}));
    fs.renameSync(asset,held);
    try {
      const unavailable = await runDoctor([]);
      assert.equal(unavailable.status,1,'missing canonical health owner must be a command error, not a Node fallback');
      assert.equal(unavailable.stdout,'');
      assert(unavailable.stderr.split(/\r?\n/u).includes('Mutation health projection is unavailable.'));
      const fix = await runDoctor(['--fix']);
      assert.equal(fix.status,0,'stock Doctor --fix must not require the read-only health projection');
      assert.deepEqual(JSON.parse(fix.stdout),{ok:true,fixes:[{path:state,action:'ensured stateDir'}],message:'Doctor fixes completed.'});
    } finally {
      fs.renameSync(held,asset);
      assert.deepEqual(fs.readFileSync(asset),original);
    }
    return {projectionSha256,rustMutationClassifier:true,canonicalUnavailable:true,nodeClassifierAbsent:true,fixUnchanged:true};
  };
  return {observe,verifyAssetLoss};
}
