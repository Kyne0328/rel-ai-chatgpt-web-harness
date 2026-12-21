// Supplemental case for the existing local npm-installed stdio acceptance runner.
// A legacy v1 record is a Replay compatibility input, never modern issuance proof.
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { withInstalledReadFixture } from './installed-stdio-read-fixture.mjs';
import { verifyInstalledPublishPush } from './installed-publish-push.mjs';
import { assertExactNativeLaunchSlice } from './installed-push-spawn-witness.mjs';
import { readInstalledWorkStatus, waitForInstalledStage2Dispatch } from './http-test-server.mjs';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { pathToFileURL } from 'node:url';

const sha256 = value => createHash('sha256').update(value).digest('hex');

export async function installedReviewReplay({ packageRoot, project, state, rpc, native, launches, canonical = false }) {
  // getStateDir prefers this environment variable over config.stateDir. Never touch an ambient profile.
  assert(!process.env.REL_AI_MCP_STATE_DIR || process.env.REL_AI_MCP_STATE_DIR === state);
  const { createReviewCheckpoint } = await import(pathToFileURL(path.join(packageRoot, 'src/reviewCheckpoints.js')).href);
  const workspace = { alias:'acceptance', path:project };
  const config = { stateDir:state };
  const file = 'replay-notes.txt', currentText = 'working file changed after the checkpoint\n';
  const review = { ok:true, workspace:workspace.alias, reviewScope:'workspace', reviewedFiles:[file],
    diff:'diff --git a/replay-notes.txt b/replay-notes.txt\n+quoted "café 雪"\n',
    diffTruncated:true, untrackedReadOmitted:false };
  fs.writeFileSync(path.join(project, file), 'quoted "café 雪"\n', {flag:'wx', mode:0o600});
  let issued;
  if (canonical) {
    // The actual legacy writer must be absent, even in the Replay fixture.
    assert.throws(() => createReviewCheckpoint(workspace,config,review),{code:'LEGACY_CHECKPOINT_OWNER_REMOVED'});
    const workspaceKey = sha256(fs.realpathSync(project)).slice(0,32);
    const directory = path.join(state,'review-checkpoints',workspaceKey);
    const historical = {schemaVersion:1,checkpointId:'review_'+'v'.repeat(32),workspaceKey,workspace:workspace.alias,
      createdAt:'2026-01-01T00:00:00.000Z',payloadSha256:sha256(JSON.stringify(review)),payload:review};
    fs.mkdirSync(directory,{recursive:true,mode:0o700});
    fs.writeFileSync(path.join(directory,historical.checkpointId+'.json'),JSON.stringify(historical,null,2)+'\n',
      {flag:'wx',mode:0o600});
    issued = {...historical,replayed:false};
  } else issued = createReviewCheckpoint(workspace, config, review);
  assert.equal(issued.replayed, false);
  assert.match(issued.checkpointId, /^review_[A-Za-z0-9_-]{32}$/);
  assert.equal(issued.payloadSha256, sha256(JSON.stringify(review)));
  const bucket = path.join(state, 'review-checkpoints', sha256(fs.realpathSync(project)).slice(0,32));
  const record = path.join(bucket, issued.checkpointId + '.json');
  for (const item of [state, bucket, record]) {
    const st = fs.lstatSync(item);
    assert.equal(st.uid, process.getuid());
    assert.equal(st.mode & 0o077, 0, 'private producer-owned state required');
    assert(item === record ? st.isFile() && st.nlink === 1 : st.isDirectory());
  }
  const before = fs.readFileSync(record), files = fs.readdirSync(bucket);
  fs.writeFileSync(path.join(project, file), currentText);
  const call = (id, alias, checkpointId) => rpc(id, 'tools/call', { name:'relai_changes',
    arguments:{ workspace:alias, checkpointId, action:'replay' } });
  const count = launches().length;
  const pass = await call(81, workspace.alias, issued.checkpointId);
  assert.equal(pass.result?.isError, false, 'public replay did not succeed');
  // Stock v1.3.0 default stdio returns the full review, not the HTTP connector's slim projection.
  const { timeline, ...result } = pass.result.structuredContent;
  const { phases, phaseStartedAt, lastProgressAt, queueWaitMs, ...semantic } = timeline;
  assert.deepEqual(semantic, { phase:'result-ready', deadlineKind:'admission', executed:true, terminationCertainty:'unknown' });
  assert([phaseStartedAt, lastProgressAt].every(value => Number.isFinite(Date.parse(value))));
  assert(Number.isFinite(queueWaitMs) && queueWaitMs >= 0);
  assert.deepEqual(phases.map(({ startedAt, endedAt, durationMs, ...row }) => {
    assert(Number.isFinite(Date.parse(startedAt)) && Date.parse(endedAt) >= Date.parse(startedAt));
    assert(Number.isFinite(durationMs) && durationMs >= 0);
    return row;
  }), ['accepted','queued','admitted','preparing','running','persisting','result-ready'].map(phase => ({phase})));
  assert.deepEqual(result, { ...review, checkpointId:issued.checkpointId,
    payloadSha256:issued.payloadSha256, createdAt:issued.createdAt, replayed:true });
  assert.deepEqual(launches().slice(count), native ? [true] : []);
  assert.deepEqual(fs.readFileSync(record), before, 'replay rewrote the checkpoint');
  assert.deepEqual(fs.readdirSync(bucket), files);
  for (const [id, alias, checkpointId] of [[82, 'not-configured', issued.checkpointId], [83, workspace.alias, 'invalid']]) {
    const rejected = await call(id, alias, checkpointId);
    assert(rejected.error || rejected.result?.isError === true, 'ungranted workspace or invalid id admitted');
    assert(!JSON.stringify(rejected).includes('café 雪'), 'denial leaked saved content');
  }
  // The Rust owner now checks the unknown alias during private preflight.
  // The invalid id still fails public schema validation before dispatch.
  assert.deepEqual(launches().slice(count), canonical ? [true,true] : native ? [true] : []);
  // Modify only this test's own file; a modified payload with an unchanged issuer hash must never replay.
  const invalid = JSON.parse(before);
  invalid.payload.diff = 'changed fixture diff';
  const tampered = Buffer.from(JSON.stringify(invalid));
  fs.writeFileSync(record, tampered);
  const denied = await call(84, workspace.alias, issued.checkpointId);
  assert.equal(denied.result?.isError, true);
  assert.match(denied.result?.structuredContent?.error || '', /integrity check/i);
  assert.deepEqual(launches().slice(count), canonical ? [true,true,true] : native ? [true,true] : []);
  assert.deepEqual(fs.readFileSync(record), tampered);
  assert.deepEqual(fs.readdirSync(bucket), files);
  assert.equal(fs.readFileSync(path.join(project, file), 'utf8'), currentText);
  return { cases:4, verifiedHelperDispatches:launches().length-count };
}

// Optional built-in V8 coverage on a second isolated replay pass. An equivalent error from
// a retried legacy verifier would look identical on the wire; use the ordinary build as a counter control.
export function assertReplayVerifierCalls(coverage, serverPid, packageRoot, expected, legacyName='projectLegacyCheckpoint') {
  const url = pathToFileURL(path.join(packageRoot, 'src/legacyReviewReplay.js')).href;
  assert(Number.isSafeInteger(serverPid) && serverPid > 0);
  // V8 writes coverage-<pid>-<timestamp>-<threadId>.json. Work Begin may
  // start a storage worker under the server PID; do not attribute its hits
  // to the main thread, or hide a legacy replay that ran in that worker.
  const files = fs.readdirSync(coverage).filter(f => f.startsWith('coverage-' + serverPid + '-') && f.endsWith('.json'));
  const pattern = new RegExp('^coverage-' + serverPid + '-[0-9]+-([0-9]+)\\.json$');
  const ids = files.map(file => {
    const id = pattern.exec(file);
    assert(id, 'unrecognized coverage for installed server');
    return id[1];
  });
  assert.equal(ids.filter(id => id === '0').length, 1, 'expected exactly one installed-server main thread');
  for (const [i, file] of files.entries()) {
    const main = ids[i] === '0';
    const script = JSON.parse(fs.readFileSync(path.join(coverage, file))).result.find(row => row.url === url);
    if (!main && !script) continue;
    assert(script, 'installed checkpoint module absent in coverage');
    const matches = script.functions.filter(fn => fn.functionName === legacyName);
    assert.equal(matches.length, 1, 'legacy verifier missing or ambiguous');
    assert.equal(matches[0].ranges[0].count, main ? expected : 0, 'unexpected legacy replay fallback');
  }
}

// Real production checkpoint issuer against our own tracked, disposable file.
// No operation inspects a user's repository or injects private owner fields.
function prepareTrackedReview(project) {
  const file = 'replay-notes.txt', target = path.join(project,file);
  assert.equal(fs.lstatSync(path.join(project,'.git'),{throwIfNoEntry:false}),undefined);
  const git = (...args) => {
    const run = spawnSync('/usr/bin/git', args, {cwd:project,timeout:10000,maxBuffer:65536,
      env:{PATH:'/usr/bin:/bin',HOME:path.dirname(project),LC_ALL:'C',GIT_CONFIG_NOSYSTEM:'1',GIT_CONFIG_GLOBAL:'/dev/null'}});
    assert.equal(run.status,0,'could not prepare disposable replay repository');
    return run.stdout;
  };
  git('init','--initial-branch=main','--template=');
  git('config','--local','user.name','Replay Fixture');
  git('config','--local','user.email','fixture@example.invalid');
  git('-c','user.name=Replay Fixture','-c','user.email=fixture@example.invalid','commit','--no-gpg-sign','--allow-empty','-m','Empty parent');
  fs.writeFileSync(target,'Review baseline.\n',{flag:'wx',mode:0o600});
  git('add','--',file);
  git('-c','user.name=Replay Fixture','-c','user.email=fixture@example.invalid','commit','--no-gpg-sign','-m','Baseline');
  const saved = 'ReplayFixture "café 雪"', current = 'New working tree after issuance.\n';
  fs.writeFileSync(target,saved+'\n');
  return {file,target,saved,current,git,stage:() => git('add','--',file),assertStaged:() => {
    const index = spawnSync('/usr/bin/git',['show',':'+file],{cwd:project,timeout:10000,maxBuffer:65536,
      env:{PATH:'/usr/bin:/bin',HOME:path.dirname(project),LC_ALL:'C',GIT_CONFIG_NOSYSTEM:'1',GIT_CONFIG_GLOBAL:'/dev/null'}});
    assert.equal(index.status,0);
    assert.equal(index.stdout.toString(),saved+'\n');
  }};
}

// Tidy Plan remains read only. Tidy Run is admitted only for its actual
// private plans against the disposable Work file created by this fixture.
async function verifyPublicTidyPlan({workspace,project,state,work_id,request,peer,transport,foreign}) {
  const {launches,stage2Frames,stage2Correlations} = peer;
  const stdio = transport === 'stdio', dispatches = [];
  const mode = 'session_untracked', operation = 'workspaceTidyPlan';
  const dir = path.join(state,'workspace-tidy',workspace);
  const journal = path.join(state,'operation-journal',workspace+'.jsonl');
  const inventory = () => fs.existsSync(dir) ? fs.readdirSync(dir).sort().map(file =>
    [file,sha256(fs.readFileSync(path.join(dir,file)))]) : [];
  const rows = () => fs.existsSync(journal)
    ? fs.readFileSync(journal,'utf8').trimEnd().split('\n').filter(Boolean).map(JSON.parse)
      .filter(entry => entry.type === 'workspace_tidy_plan') : [];
  const before = () => [inventory(),rows()];
  const ambient = path.join(project,'tidy-ambient.txt');
  fs.writeFileSync(ambient,'Unowned ambient document.\n',{flag:'wx',mode:0o600});
  const owned = 'tidy-owned.txt', target = path.join(project,owned), content = 'Synthetic Tidy Plan test file.\n';
  const explicit = {workspace,action:'tidy_plan',work_id,mode}, inferred = {work_id,maxCandidates:1.9};
  if (foreign) {
    const prior = before(), start = foreign.launches.length;
    const denied = await foreign.call('tools/call',{name:'relai_changes',arguments:explicit});
    assert.equal(denied.result?.isError,true);
    assert.equal(denied.result?.structuredContent?.planId,undefined);
    assert.deepEqual(foreign.launches.slice(start),[],'a foreign Work reached Tidy Plan');
    assert.deepEqual(foreign.stage2Frames,[]);
    assert.deepEqual(before(),prior);
  }
  const issue = async (args,candidates) => {
    const [plans,entries] = before(), start = stage2Frames.length, n = launches.length;
    const notBefore = Date.now();
    const response = await request('relai_changes',args);
    const data = response?.structuredContent;
    assert.equal(response?.isError,false,data?.error);
    dispatches.push(...await waitForInstalledStage2Dispatch(stage2Frames,start,{
      transport,label:'public Changes Tidy Plan',routedBinding:'relai_changes:tidy_plan',correlations:stage2Correlations
    }));
    assert.deepEqual(launches.slice(n),[stdio ? true : 'canonical','git-observation',
      ...(candidates.length ? ['git-observation'] : [])]);
    const {planId,expiresAt} = data;
    assert.match(planId,/^tidy_[a-z0-9]+_[a-f0-9]{12}$/);
    assert.deepEqual([data.ok,data.workspace,data.operation,data.ttlSeconds,data.candidateCount,data.skippedCount],
      [true,workspace,operation,900,candidates.length,0]);
    assert.deepEqual(data.candidates,stdio || candidates.length ? candidates : undefined);
    assert.deepEqual(data.skipped,stdio ? [] : undefined);
    assert.equal(data.mode,stdio || !args.mode ? mode : undefined);
    for (const key of ['root','taskId','tidyProbe','journal','principalFingerprint','planJson','changedFiles'])
      assert(!Object.hasOwn(data,key),'Tidy Plan disclosed '+key);
    const file = path.join(dir,planId+'.json'), stat = fs.lstatSync(file);
    assert(stat.isFile() && stat.nlink === 1 && stat.uid === process.getuid() && (stat.mode & 0o777) === 0o600);
    const bytes = fs.readFileSync(file), saved = JSON.parse(bytes), createdAt = saved.createdAt;
    assert(Date.parse(createdAt) >= notBefore && Date.parse(createdAt) <= Date.now());
    assert.equal(Date.parse(expiresAt) - Date.parse(createdAt),900000);
    assert.deepEqual(saved,{id:planId,workspace,root:project,taskId:work_id,mode,createdAt,expiresAt,candidates,skipped:[]});
    assert.deepEqual(inventory(),[...plans,[planId+'.json',sha256(bytes)]].sort());
    const after = rows();
    assert.equal(after.length,entries.length+1);
    assert.deepEqual(after.slice(0,-1),entries);
    const {ts} = after.at(-1);
    assert(Date.parse(ts) >= Date.parse(createdAt) && Date.parse(ts) <= Date.now());
    assert.deepEqual(after.at(-1),{id:planId,ts,workspace,root:project,type:'workspace_tidy_plan',ok:true,paths:[],
      results:[{operation,mode,candidateCount:candidates.length}]});
    assert.equal(fs.readFileSync(ambient,'utf8'),'Unowned ambient document.\n');
    return planId;
  };
  const empty = await issue(explicit,[]);
  const editReceipt = {dispatches:[],canonicalWithheld:false};
  const editArgs = value => ({work_id,path:owned,content:value,runChecks:false});
  const create = async value => {
    const start = stage2Frames.length, n = launches.length;
    const edit = await request('relai_edit',editArgs(value));
    const body = edit?.structuredContent;
    assert.equal(edit?.isError,false,body?.error);
    editReceipt.dispatches.push(...await waitForInstalledStage2Dispatch(stage2Frames,start,{
      transport,label:'public Work Edit',routedBinding:'relai_edit:default',correlations:stage2Correlations
    }));
    assert.deepEqual(launches.slice(n).filter(kind => kind !== 'git-observation'),[stdio ? true : 'canonical']);
    assert.deepEqual([body.ok,body.workspace,body.work_id,body.path,body.plannerPath,body.mutationEffect,body.changedFiles],
      [true,workspace,work_id,owned,'write','applied',[owned]]);
    for (const key of ['root','content','recipes','editOpen','editPrepare','writeId']) assert(!Object.hasOwn(body,key));
    assert.equal(fs.readFileSync(target,'utf8'),value);
  };
  await create(content);
  const expected = content => [{path:owned,action:'tidy_untracked_file',status:'untracked',owner:'session',
    reason:'untracked file owned by the current workspace session',sha256:sha256(content),
    sizeBytes:Buffer.byteLength(content),modifiedAt:fs.statSync(target).mtime.toISOString()}];
  const selected = await issue(inferred,expected(content));
  const runReceipt = {dispatches:[],canonicalWithheld:false,explicit:true,inferredFromWork:true,
    exclusiveWorkFile:true,oneShot:true,exactJournal:true};
  const applies = () => fs.readFileSync(journal,'utf8').trimEnd().split('\n').filter(Boolean).map(JSON.parse)
    .filter(entry => ['workspace_tidy_clear','workspace_tidy_apply'].includes(entry.type));
  const snapshot = () => [before(),applies(),fs.statSync(target).ino,sha256(fs.readFileSync(target)),sha256(fs.readFileSync(ambient))];
  assert.equal(fs.readFileSync(target,'utf8'),content);
  const implicitRun = {work_id,planId:selected};
  if (foreign) {
    const prior = snapshot(), start = foreign.launches.length;
    const denied = await foreign.call('tools/call',{name:'relai_changes',arguments:implicitRun});
    assert.equal(denied.result?.isError,true);
    assert.equal(denied.result?.structuredContent?.appliedCount,undefined);
    assert.deepEqual(foreign.launches.slice(start),[]);
    assert.deepEqual(foreign.stage2Frames,[]);
    assert.deepEqual(snapshot(),prior);
    runReceipt.foreignPrincipalDenied = true;
  }
  for (const [args,paths] of [[{action:'tidy_run',workspace,work_id,planId:empty},[]],[implicitRun,[owned]]]) {
    const [plans,entries] = before(), prior = applies(), start = stage2Frames.length, n = launches.length;
    const reply = await request('relai_changes',args), result = reply?.structuredContent;
    assert.equal(reply?.isError,false,result?.error);
    runReceipt.dispatches.push(...await waitForInstalledStage2Dispatch(stage2Frames,start,{
      transport,label:'public Changes Tidy Run',routedBinding:'relai_changes:tidy_run',correlations:stage2Correlations
    }));
    assert.deepEqual(launches.slice(n).filter(value => value !== 'git-observation'),[stdio ? true : 'canonical']);
    assert.deepEqual([result.ok,result.workspace,result.operation,result.changed,result.appliedCount,
      result.changedFiles ?? [],result.mutationEffect,result.planId,result.work_id],
    [true,workspace,'workspaceTidyApply',Boolean(paths.length),paths.length,paths,paths.length ? 'applied' : 'none',
      stdio ? args.planId : undefined,stdio ? work_id : undefined]);
    assert.deepEqual(result.applied ?? [],paths.map(name => ({path:name,action:'tidied_untracked_file',
      sha256:sha256(content),sizeBytes:Buffer.byteLength(content)})));
    for (const key of ['root','taskId','tidyProbe','journal','principalFingerprint','planJson'])
      assert(!Object.hasOwn(result,key),'Tidy Run disclosed '+key);
    assert.deepEqual(before(),[plans.filter(([name]) => name !== args.planId+'.json'),entries]);
    const journalRows = applies();
    assert.deepEqual(journalRows.slice(0,prior.length),prior);
    const added = journalRows.slice(prior.length);
    assert.deepEqual(added.map(entry => entry.type),[...(paths.length ? ['workspace_tidy_clear'] : []),'workspace_tidy_apply']);
    assert(added.every(entry => entry.workspace === workspace && entry.root === project && entry.ok === true));
    for (const row of added) assert.deepEqual(row.paths,paths);
    assert.equal(added.at(-1).id,args.planId);
    assert.deepEqual(added.at(-1).results,[{operation:'workspaceTidyApply',appliedCount:paths.length}]);
    assert.equal(fs.existsSync(target),!paths.length);
    assert.equal(fs.readFileSync(ambient,'utf8'),'Unowned ambient document.\n');
  }
  const afterRun = [before(),applies()], start = stage2Frames.length;
  const replay = await request('relai_changes',implicitRun);
  assert.equal(replay?.isError,true);
  assert(!fs.existsSync(target));
  assert.deepEqual([before(),applies()],afterRun);
  assert.equal(stage2Frames.length,start);
  // Never test owner loss with an expired or spent plan. The replacement
  // file and new private plan must remain unchanged when Rust is withheld.
  const freshContent = content+'New unspent plan.\n';
  await create(freshContent);
  const pending = await issue({work_id,action:'tidy_plan',maxCandidates:1},expected(freshContent));
  const receipt = {dispatches,exactWorkScope:true,atomicPrivatePlan:true,ttlSeconds:900,
    oneJournalEntryPerPlan:true,ambientExcluded:true,canonicalWithheld:false};
  const assertWithheld = async () => {
    const prior = before(), start = stage2Frames.length, n = launches.length;
    const unchanged = snapshot();
    const deniedEdit = await request('relai_edit',editArgs('Not authorized while owner is absent.\n'));
    assert.equal(deniedEdit?.isError,true);
    assert.equal(deniedEdit.structuredContent?.errorCode,'NATIVE_ACTION_UNAVAILABLE');
    assert.equal(deniedEdit.structuredContent?.mutationEffect ?? 'none','none');
    for (const key of ['content','plannerPath','changedFiles','possibleChangedFiles','writeId','recipes'])
      assert(!Object.hasOwn(deniedEdit.structuredContent,key));
    assert.deepEqual(snapshot(),unchanged);
    assert.equal(stage2Frames.length,start);
    editReceipt.canonicalWithheld = true;
    const deniedRun = await request('relai_changes',{work_id,planId:pending});
    assert.equal(deniedRun?.isError,true);
    assert.equal(deniedRun.structuredContent?.errorCode,'NATIVE_ACTION_UNAVAILABLE');
    assert.equal(deniedRun.structuredContent?.appliedCount,undefined);
    assert.deepEqual(snapshot(),unchanged);
    runReceipt.canonicalWithheld = true;
    for (const args of [explicit,inferred]) {
      const denied = await request('relai_changes',args);
      assert.equal(denied?.isError,true);
      assert.equal(denied.structuredContent?.errorCode,'NATIVE_ACTION_UNAVAILABLE');
      assert.equal(denied.structuredContent?.planId,undefined);
      assert.equal(denied.structuredContent?.candidates,undefined);
    }
    assert.deepEqual(before(),prior);
    assert.equal(fs.readFileSync(target,'utf8'),freshContent);
    assert.equal(fs.readFileSync(ambient,'utf8'),'Unowned ambient document.\n');
    assert.equal(stage2Frames.length,start);
    assert.equal(launches.length,n);
    receipt.canonicalWithheld = true;
  };
  return {receipt,runReceipt,editReceipt,assertWithheld};
}

// Reuse the asserted disposable repository. HEAD~1 is its empty parent;
// no credential, external host, push, or publication endpoint is involved.
async function verifyDraftPr({project,workspace,work_id,file,request,peer,transport,foreign}) {
  const stdio = transport === 'stdio';
  const {launches,pushLaunches,stage2Frames,stage2Correlations} = peer;
  assert.equal(typeof pushLaunches,'function','Draft PR requires the installed launcher spawn witness');
  const explicit = {workspace,action:'draft_pr',base:'HEAD~1',head:'HEAD'};
  const inferred = {work_id,base:'HEAD~1',title:'  Local draft  ',body:'  Local text only.  '};
  const inventory = () => ['.git/HEAD','.git/refs/heads/main','.git/config',file]
    .map(name => sha256(fs.readFileSync(path.join(project,name))));
  const before = inventory();
  if (foreign) {
    const n = foreign.launches.length, witnessStart = foreign.pushLaunches().length;
    const denied = await foreign.call('tools/call',{name:'relai_publish',arguments:inferred});
    assert.equal(denied.result?.isError,true);
    assert.equal(denied.result?.structuredContent?.diff,undefined);
    assert.equal(foreign.launches.length,n);
    assertExactNativeLaunchSlice(foreign.pushLaunches(),witnessStart,[],{allowGit:false});
    assert.deepEqual(foreign.stage2Frames,[]);
  }
  const dispatches = [];
  for (const args of [explicit,inferred]) {
    const start = stage2Frames.length, witnessStart = pushLaunches().length;
    const result = await request('relai_publish',args);
    const value = result?.structuredContent;
    assert.equal(result?.isError,false,value?.error);
    dispatches.push(...await waitForInstalledStage2Dispatch(stage2Frames,start,{
      transport,label:'public local PR draft',routedBinding:'relai_publish:draft_pr',correlations:stage2Correlations
    }));
    // The worktree probe is a separate pinned guest, not a public Exec
    // frame or another stock Git process. Remaining Git observations are
    // optional HEAD, resolution, patch and the NUL-delimited name list.
    const seen = pushLaunches();
    assertExactNativeLaunchSlice(seen,witnessStart,['public','private-exec-stdio']);
    assert.equal(seen.slice(witnessStart).filter(row => row.label === 'git-observation').length,
      args === explicit ? 3 : 4);
    assert.deepEqual([value.ok,value.workspace,value.draftOnly,value.remoteChanged,value.emptyDiff,
      value.changedFileCount,value.changedFiles,value.diff?.exitCode],[true,workspace,true,false,false,1,[file],0]);
    assert(value.diff.stdout.includes('+Review baseline.'));
    assert.equal(value.title,args === explicit ? 'Merge HEAD into HEAD~1' : 'Local draft');
    assert.equal(value.body,args === explicit
      ? '## Summary\n\n- Changes prepared from `1` file(s)\n\n## Files\n\n- `' + file + '`' : 'Local text only.');
    assert.equal(value.base,stdio ? 'HEAD~1' : undefined);
    assert.equal(value.head,args === inferred ? 'main' : stdio ? 'HEAD' : undefined);
    assert.equal(value.work_id,stdio ? args.work_id : undefined);
    assert.deepEqual(inventory(),before);
  }
  const receipt = {dispatches,explicit:true,inferredFromWork:true,draftOnly:true,privateWorktreeGuest:true,canonicalWithheld:false,
    ...(foreign ? {foreignPrincipalDenied:true} : {})};
  return {receipt,assertWithheld:async headDigest => {
    const n = launches.length, start = stage2Frames.length, witnessStart = pushLaunches().length;
    const denied = await request('relai_publish',{...explicit,title:'Unused private draft'});
    assert.equal(denied?.isError,true);
    assert.equal(denied.structuredContent?.errorCode,'NATIVE_ACTION_UNAVAILABLE');
    for (const key of ['draftOnly','title','body','diff','changedFiles','revisions','remoteChanged'])
      assert(!Object.hasOwn(denied.structuredContent,key));
    assert(!JSON.stringify(denied).includes('Review baseline.'));
    assert.deepEqual([launches.length,stage2Frames.length],[n,start]);
    assertExactNativeLaunchSlice(pushLaunches(),witnessStart,[],{allowGit:false});
    assert.deepEqual(inventory(),[before[0],headDigest,before[2],before[3]]);
    receipt.canonicalWithheld = true;
  }};
}

// This is the same disposable, staged file reviewed by Diff. Index bytes
// differ from both HEAD and the working tree. Never target another path.
async function verifyRestore({project,workspace,work_id,fixture,request,peer,transport,foreign}) {
  const {file,target,saved,current,assertStaged} = fixture;
  const {launches,stage2Frames,stage2Correlations} = peer;
  const stdio = transport === 'stdio', dispatches = [];
  const explicit = {workspace,action:'restore',independent:true,paths:[file,file]};
  const inferred = {work_id,paths:[file]};
  const ambient = path.join(project,'tidy-ambient.txt');
  const unchanged = () => {
    assert.equal(fs.readFileSync(target,'utf8'),current);
    assert.equal(fs.readFileSync(ambient,'utf8'),'Unowned ambient document.\n');
    assertStaged();
  };
  unchanged();
  if (foreign) {
    const start = foreign.launches.length;
    const denied = await foreign.call('tools/call',{name:'relai_changes',arguments:inferred});
    assert.equal(denied.result?.isError,true);
    assert.equal(foreign.launches.length,start);
    assert.deepEqual(foreign.stage2Frames,[]);
    unchanged();
  }
  for (const other of ['tidy-ambient.txt','*','.env.restore-fixture']) {
    const start = stage2Frames.length;
    const denied = await request('relai_changes',{...explicit,paths:[file,other]});
    assert.equal(denied?.isError,true);
    if (other === 'tidy-ambient.txt') {
      assert.equal(denied.structuredContent?.mutationEffect,'none');
      assert.match(denied.structuredContent?.error || '',/exact tracked file paths/);
    }
    assert.equal(stage2Frames.length,start);
    unchanged();
  }
  for (const args of [explicit,inferred]) {
    const start = stage2Frames.length, n = launches.length;
    const result = await request('relai_changes',args);
    const value = result?.structuredContent;
    assert.equal(result?.isError,false,value?.error);
    dispatches.push(...await waitForInstalledStage2Dispatch(stage2Frames,start,{
      transport,label:'public scoped Git Restore',routedBinding:'relai_changes:restore',correlations:stage2Correlations
    }));
    // Only the pinned action and the host's system Git may have run. The
    // outer mutation queue can also observe repository integrity using Git.
    const seen = launches.slice(n);
    assert.deepEqual(seen.filter(item => item !== 'git-observation'),[stdio ? true : 'canonical']);
    assert(seen.filter(item => item === 'git-observation').length >= 2);
    assert.deepEqual([value.ok,value.workspace,value.exitCode,value.mutationEffect,value.possibleChangedFiles],
      [true,workspace,0,'unknown',[file]]);
    assert.equal(value.work_id,stdio ? args.work_id : undefined);
    assert.equal(fs.readFileSync(target,'utf8'),saved+'\n');
    assertStaged();
    fs.writeFileSync(target,current);
    unchanged();
  }
  const receipt = {dispatches,explicit:true,inferredFromWork:true,indexNotHead:true,
    untrackedPreserved:true,mixedSelectionRefused:true,canonicalWithheld:false,
    ...(foreign ? {foreignPrincipalDenied:true} : {})};
  return {receipt,assertWithheld:async () => {
    const start = stage2Frames.length, n = launches.length;
    const denied = await request('relai_changes',explicit);
    assert.equal(denied?.isError,true);
    assert.equal(denied.structuredContent?.errorCode,'NATIVE_ACTION_UNAVAILABLE');
    assert.deepEqual([launches.length,stage2Frames.length],[n,start]);
    unchanged();
    receipt.canonicalWithheld = true;
  }};
}

// The only repository consumed here was freshly initialized without a
// template or remotes in this fixture. Preserve the unrelated staged blob
// and its different working copy across both the dry run and publication.
async function verifyLocalCommit({project,workspace,work_id,fixture,request,peer,transport,foreign}) {
  const {git,assertStaged,target,current} = fixture;
  const {launches,pushLaunches,stage2Frames,stage2Correlations} = peer;
  assert.equal(typeof pushLaunches,'function','Commit requires the installed launcher spawn witness');
  const stdio = transport === 'stdio', dispatches = [];
  const file = 'commit-owned.txt', text = 'Single local fixture change.\n';
  const owned = path.join(project,file);
  const ref = path.join(project,'.git','refs','heads','main');
  const oldHead = git('rev-parse','HEAD').toString().trim();
  const inventory = () => ['.git/HEAD','.git/refs/heads/main','.git/config','.git/index',file]
    .map(name => sha256(fs.readFileSync(path.join(project,name))));
  const unrelated = () => {
    assertStaged();
    assert.equal(fs.readFileSync(target,'utf8'),current);
    assert.equal(git('remote').length,0);
    assert.equal(fs.existsSync(path.join(project,'.git','index.lock')),false);
  };
  unrelated();
  assert(!fs.existsSync(owned));
  const edit = await request('relai_edit',{work_id,path:file,content:text,runChecks:false});
  assert.equal(edit?.isError,false,edit?.structuredContent?.error);
  assert.equal(fs.readFileSync(owned,'utf8'),text);
  const before = inventory(), message = 'One bounded local change';
  const actual = {work_id,paths:[file,file],message};
  if (foreign) {
    const n = foreign.launches.length, witnessStart = foreign.pushLaunches().length;
    const denied = await foreign.call('tools/call',{name:'relai_publish',arguments:actual});
    assert.equal(denied.result?.isError,true);
    assert.equal(denied.result?.structuredContent?.committed,undefined);
    assert.equal(foreign.launches.length,n);
    assertExactNativeLaunchSlice(foreign.pushLaunches(),witnessStart,[],{allowGit:false});
    assert.deepEqual(foreign.stage2Frames,[]);
    assert.deepEqual(inventory(),before);
  }
  for (const args of [{workspace,action:'commit',...actual,dryRun:true},actual]) {
    const start = stage2Frames.length, n = pushLaunches().length;
    const result = await request('relai_publish',args);
    const value = result?.structuredContent;
    assert.equal(result?.isError,false,value?.error);
    dispatches.push(...await waitForInstalledStage2Dispatch(stage2Frames,start,{
      transport,label:'public local Commit',routedBinding:'relai_publish:commit',correlations:stage2Correlations
    }));
    const seen = pushLaunches();
    assertExactNativeLaunchSlice(seen,n,['public','private-exec-stdio']);
    assert(seen.slice(n).some(row => row.label === 'git-observation'));
    assert.deepEqual([value.ok,value.workspace,value.paths],[true,workspace,[file]]);
    // Successful HTTP results prune matching arguments. Check the actual
    // committed subject in Git below, independently of the public echo.
    if (stdio) assert.equal(value.message,message);
    else for (const key of ['message','dryRun','work_id']) assert(!Object.hasOwn(value,key));
    assert.equal(value.work_id,stdio ? work_id : undefined);
    assert.equal(value.mutationEffect,args.dryRun ? 'none' : 'applied');
    unrelated();
    if (args.dryRun) {
      if (stdio) assert.equal(value.dryRun,true);
      assert.equal(value.commit,undefined);
      assert(!Object.hasOwn(value,'committed'));
      assert(!Object.hasOwn(value,'head'));
      assert.deepEqual(inventory(),before);
    } else {
      const head = git('rev-parse','HEAD').toString().trim();
      assert.notEqual(head,oldHead);
      assert.deepEqual([value.committed,value.indexReconciled,value.head],[true,true,head]);
      assert.equal(git('rev-parse','HEAD^').toString(),oldHead+'\n');
      assert.equal(git('diff-tree','--no-commit-id','--name-only','-r','-z','HEAD').toString(),file+'\0');
      assert.equal(git('show','HEAD:'+file).toString(),text);
      assert.equal(git('show',':'+file).toString(),text);
      assert.equal(git('log','-1','--format=%s').toString(),message+'\n');
      assert.equal(fs.readFileSync(ref,'utf8'),head+'\n');
      assert.equal(fs.readFileSync(owned,'utf8'),text);
      const after = inventory();
      for (const i of [0,2,4]) assert.equal(after[i],before[i]);
    }
  }
  // Use a still-dirty, independently selectable tracked path for owner loss.
  // Do not mistake a no-op against the already committed bytes for denial.
  fs.writeFileSync(owned,text+'Separate unpublished change.\n');
  const pending = inventory();
  const receipt = {dispatches,dryRunUnchanged:true,oneScopedCommit:true,unrelatedIndexPreserved:true,privateWorktreeGuest:true,
    canonicalWithheld:false,...(foreign ? {foreignPrincipalDenied:true} : {})};
  return {receipt,headDigest:pending[1],assertWithheld:async () => {
    const start = stage2Frames.length, n = launches.length, witnessStart = pushLaunches().length;
    const denied = await request('relai_publish',{workspace,action:'commit',independent:true,
      paths:[file],message:'Not authorized without the installed owner'});
    assert.equal(denied?.isError,true);
    assert.equal(denied.structuredContent?.errorCode,'NATIVE_ACTION_UNAVAILABLE');
    for (const key of ['committed','commit','head','statusAfter','indexReconciled'])
      assert.equal(denied.structuredContent?.[key],undefined);
    assert.deepEqual([launches.length,stage2Frames.length],[n,start]);
    assertExactNativeLaunchSlice(pushLaunches(),witnessStart,[],{allowGit:false});
    assert.deepEqual(inventory(),pending);
    unrelated();
    receipt.canonicalWithheld = true;
  }};
}

// Keep the known unified bytes inside the normal authenticated Edit path. A
// stage start only stores bytes; its commit must admit and apply those bytes.
async function verifyInstalledUnifiedEdit({project,work_id,request,peer,transport,foreign}) {
  const {pushLaunches,stage2Frames,stage2Correlations} = peer;
  const stdio = transport === 'stdio';
  assert(stdio || transport === 'streamable-http');
  const file = 'installed-unified-edit.txt', body = 'Local installed unified Edit.';
  const patch = name => `--- /dev/null\n+++ b/${name}\n@@ -0,0 +1 @@\n+${body}\n`;
  const options = {work_id,runChecks:false,returnDiff:false};
  const params = {...options,updateText:patch(file)};
  const target = name => path.join(project,name);
  const dispatches = [];
  assert(!fs.existsSync(target(file)));
  if (foreign) {
    const n = foreign.pushLaunches().length, start = foreign.stage2Frames.length;
    const denied = await foreign.call('tools/call',{name:'relai_edit',arguments:params});
    assert.equal(denied.result?.isError,true);
    assert.equal(denied.result?.structuredContent?.changedFiles,undefined);
    assert.equal(foreign.stage2Frames.length,start);
    assertExactNativeLaunchSlice(foreign.pushLaunches(),n,[],{allowGit:false});
    assert(!fs.existsSync(target(file)));
  }
  const call = async (args,needsGuest) => {
    const n = pushLaunches().length, start = stage2Frames.length;
    const reply = await request('relai_edit',args);
    const value = reply?.structuredContent;
    assert.equal(reply?.isError,false,value?.error);
    dispatches.push(...await waitForInstalledStage2Dispatch(stage2Frames,start,{
      transport,label:'public patch-shaped Edit',routedBinding:'relai_edit:default',correlations:stage2Correlations
    }));
    const guests = needsGuest ? (args.dryRun ? 2 : 3) : 0;
    assertExactNativeLaunchSlice(pushLaunches(),n,['public',...Array(guests).fill('private-exec-stdio')],{allowGit:false});
    assert.equal(value.ok,true);
    return value;
  };
  // Public HTTP returns the ordinary compact connector result, not the
  // internal format, patch details or transport-only staging handles.
  const compact = (value,operation,effect) => {
    assert.deepEqual([value.operation,value.plannerPath,value.mutationEffect],[operation,'apply-update',effect]);
    for (const key of ['sourceFormat','touchedPaths','writeId','check','patchBytes','dryRun'])
      assert.equal(Object.hasOwn(value,key),false,key);
  };
  const dry = await call({...params,dryRun:true},true);
  if (stdio) {
    assert.equal(dry.sourceFormat,'unified-diff');
    assert.equal(dry.mutationEffect,'none');
    assert.deepEqual(dry.touchedPaths,[file]);
  } else {
    compact(dry,'applyPatch:dryRun','none');
    assert.equal(Object.hasOwn(dry,'changedFiles'),false);
  }
  assert(!fs.existsSync(target(file)));
  const structured = await call({...options,dryRun:true,updateText:`*** Begin Patch\n*** Add File: ${file}\n+${body}\n*** End Patch\n`},false);
  if (stdio) assert.equal(structured.sourceFormat,'openai-patch');
  else {
    compact(structured,'applyPatch:dryRun','none');
    assert.deepEqual(structured.plannedChangedFiles,[file]);
    assert.equal(Object.hasOwn(structured,'changedFiles'),false);
  }
  assert(!fs.existsSync(target(file)));
  if (stdio) {
    const start = await call({...params,stage:'start'},false);
    assert.equal(typeof start.writeId,'string');
    assert(!fs.existsSync(target(file)));
    const applied = await call({...options,stage:'commit',writeId:start.writeId},true);
    assert.deepEqual([applied.operation,applied.sourceFormat,applied.mutationEffect,applied.changedFiles],
      ['stagedPatch:commit','unified-diff','applied',[file]]);
  } else {
    const applied = await call(params,true);
    compact(applied,'applyPatch','applied');
    assert.deepEqual(applied.changedFiles,[file]);
  }
  assert.equal(fs.readFileSync(target(file),'utf8'),body+'\n');
  const receipt = {dispatches,unifiedDryRun:true,structuredGuestFree:true,
    ...(stdio ? {stagedUnifiedApplied:true} : {directUnifiedApplied:true}),
    canonicalWithheld:false,...(foreign ? {foreignPrincipalDenied:true} : {})};
  return {receipt,assertWithheld:async () => {
    const withheld = 'installed-unified-edit-withheld.txt';
    assert(!fs.existsSync(target(withheld)));
    const n = pushLaunches().length, block = stage2Frames.length;
    const denied = await request('relai_edit',{...options,updateText:patch(withheld)});
    assert.equal(denied?.isError,true);
    assert.equal(denied.structuredContent?.errorCode,'NATIVE_ACTION_UNAVAILABLE');
    assert.equal(denied.structuredContent?.changedFiles,undefined);
    assert.equal(stage2Frames.length,block);
    assertExactNativeLaunchSlice(pushLaunches(),n,[],{allowGit:false});
    assert(!fs.existsSync(target(withheld)));
    assert.equal(fs.readFileSync(target(file),'utf8'),body+'\n');
    receipt.canonicalWithheld = true;
  }};
}

export async function verifyPublicReviewReplay({workspace,project,state,work_id,request,peer,transport,open,statusSelected}) {
  const fixture = prepareTrackedReview(project);
  const {file,target,saved,current,stage} = fixture;
  const stdio = transport === 'stdio';
  const call = async (name,args) => {
    const result = await request(name,args);
    assert.equal(result?.isError,false,result?.structuredContent?.error);
    return result.structuredContent;
  };
  const {launches,stage2Frames,stage2Correlations} = peer;
  const checkpointDispatches = [], diffDispatches = [];
  const diff = async args => {
    const start = stage2Frames.length, before = launches.length;
    const result = await call('relai_changes',args);
    diffDispatches.push(...await waitForInstalledStage2Dispatch(stage2Frames,start,{
      transport,label:'public Changes Diff',routedBinding:'relai_changes:diff',correlations:stage2Correlations
    }));
    assert.deepEqual(launches.slice(before),[stdio ? true : 'canonical','git-observation',
      ...(args.path && !args.redactSensitive ? ['git-observation'] : [])]);
    assert.equal(result.workspace,workspace);
    assert.equal(result.ok,true);
    assert.equal(result.sensitiveValuesReturned,false);
    for (const key of ['diffJson','checkpointId','principalFingerprint','workspaceKey','diffProbe'])
      assert(!Object.hasOwn(result,key),'Diff disclosed '+key);
    return result;
  };
  const issue = async args => {
    const start = stage2Frames.length, before = launches.length;
    const result = await call('relai_changes',args);
    checkpointDispatches.push(...await waitForInstalledStage2Dispatch(stage2Frames,start,{
      transport,label:'public checkpoint issuance',routedBinding:'relai_changes:checkpoint',correlations:stage2Correlations
    }));
    // Only the separately authorized Diff may invoke known system Git:
    // status plus diff for the tracked file, inventory only for the empty
    // task scope. Neither a second issuer nor an unknown child is allowed.
    assert.deepEqual(launches.slice(before),[stdio ? true : 'canonical','git-observation',
      ...(args.path ? ['git-observation'] : [])]);
    assert.equal(result.ok,true);
    assert.equal(result.workspace,workspace);
    assert.equal(result.replayed,false);
    for (const key of ['workspaceKey','checkpointJson','principalFingerprint','operationJournal'])
      assert(!Object.hasOwn(result,key),'Checkpoint disclosed '+key);
    return result;
  };
  const explicitIssue = {workspace,action:'checkpoint',path:file,scope:'workspace'};
  const issued = await issue(explicitIssue);
  const {checkpointId,payloadSha256,createdAt} = issued;
  assert.match(checkpointId,/^review_[A-Za-z0-9_-]{32}$/);
  assert.equal(issued.replayed,false);
  assert(issued.diff.includes('+'+saved));
  const key = sha256(fs.realpathSync(project)).slice(0,32);
  const record = path.join(state,'review-checkpoints',key,checkpointId+'.json');
  const st = fs.lstatSync(record);
  assert(st.isFile() && st.uid === process.getuid() && st.nlink === 1 && !(st.mode & 0o077));
  const original = fs.readFileSync(record), stored = JSON.parse(original);
  assert.deepEqual(stored,{schemaVersion:1,checkpointId,workspace,workspaceKey:key,createdAt,payloadSha256,payload:stored.payload});
  assert.equal(sha256(JSON.stringify(stored.payload)),payloadSha256);
  assert.equal(issued.diff,stored.payload.diff);
  const explicitDiff = {workspace,action:'diff',path:file};
  const observed = await diff(explicitDiff);
  assert.equal(observed.diff,stored.payload.diff);
  assert.equal(observed.reviewHash,stored.payload.reviewHash);
  assert.deepEqual(observed.reviewedFiles,[file]);
  stage();
  // Distinguish the index from the live working tree on both transports.
  fs.writeFileSync(target,current);
  const staged = await diff({workspace,path:file,staged:true});
  assert.equal(staged.staged,stdio ? true : undefined,'the connector suppresses the echoed staged selector');
  assert.equal(staged.diff,observed.diff);
  assert.equal(staged.reviewHash,observed.reviewHash);
  const masked = '.env.diff-fixture', sensitive = path.join(project,masked);
  fs.writeFileSync(sensitive,'DEMO_KEY=diff-fixture-value\n',{flag:'wx',mode:0o600});
  try {
    const redacted = await diff({workspace,action:'diff',path:masked,redactSensitive:true});
    const expected = [{path:masked,classification:'environment',status:'modified',
      availability:'available',beforeAvailability:'absent',afterAvailability:'available',
      addedKeys:['DEMO_KEY'],removedKeys:[],changedKeys:[],
      malformedLinesBefore:[],malformedLinesAfter:[],valuesReturned:false}];
    assert.deepEqual(redacted.sensitiveReview,expected);
    assert.equal(redacted.diff,'');
    assert.equal(redacted.reviewHash,sha256(JSON.stringify(expected)));
    assert(!JSON.stringify(redacted).includes('diff-fixture-value'));
  } finally {
    fs.unlinkSync(sensitive);
  }
  assert.deepEqual(fs.readFileSync(record),original);

  const dispatches = [];
  const invoke = async args => {
    const start = stage2Frames.length, before = launches.length;
    const result = await call('relai_changes',args);
    dispatches.push(...await waitForInstalledStage2Dispatch(stage2Frames,start,{
      transport,label:'public checkpoint replay',routedBinding:'relai_changes:replay',correlations:stage2Correlations
    }));
    assert.deepEqual(launches.slice(before),[stdio ? true : 'canonical']);
    assert.equal(result.ok,true);
    assert.equal(result.workspace,workspace);
    assert.equal(result.replayed,true);
    assert.equal(result.createdAt,createdAt);
    assert.equal(result.payloadSha256,payloadSha256);
    assert.equal(result.diff,stored.payload.diff);
    assert.equal(result.timeline?.executed,true);
    if (stdio) {
      const {timeline,...body} = result;
      assert.equal(timeline.phase,'result-ready');
      assert.deepEqual(body,{...stored.payload,checkpointId,createdAt,payloadSha256,replayed:true,
        ...(args.work_id ? {work_id:args.work_id} : {})});
    } else {
      assert.equal(result.checkpointId,undefined,'connector must suppress the echoed checkpoint ID');
      assert.equal(result.work_id,undefined);
      for (const key of ['workspaceKey','replayJson','principalFingerprint','operationJournal'])
        assert(!Object.hasOwn(result,key),'connector Replay disclosed '+key);
    }
    assert.deepEqual(fs.readFileSync(record),original);
  };
  const explicit = {workspace,action:'replay',checkpointId};
  await invoke(explicit);
  if (!work_id) {
    const started = await call('relai_work',{action:'begin',workspace,mode:'normal',bootstrap:'none',
      title:'Replay fixture',objective:'Verify the saved review remains immutable.',
      steps:[{id:'verify',title:'Verify review',status:'pending'}]});
    work_id = started.work_id;
  }
  assert.match(work_id,/^[a-f0-9-]{36}$/);
  const status = async () => {
    const result = await readInstalledWorkStatus(call,work_id,peer,transport,statusSelected);
    assert.equal(result.work_id,work_id);
    assert.equal(result.workspace?.alias,workspace);
    assert(Number.isSafeInteger(result.task.plan.revision) && result.task.plan.revision > 0);
    assert(result.task.status);
    return {workspace:result.workspace.alias,plan:result.task.plan,status:result.task.status};
  };
  const initial = await status();
  const bucket = path.dirname(record);
  const inventory = () => fs.readdirSync(bucket).sort().map(name => [name,sha256(fs.readFileSync(path.join(bucket,name)))]);
  const beforeTask = inventory();
  const scoped = await diff({work_id});
  assert.equal(scoped.reviewScope,'task');
  assert.deepEqual(scoped.reviewedFiles,stdio ? [] : undefined);
  assert(scoped.excludedWorkspaceFiles.includes(file));
  assert.equal(scoped.diff,'','unowned ambient changes reached task Diff');
  assert.equal(scoped.reviewHash,sha256('[]'));
  assert.deepEqual(inventory(),beforeTask);
  const taskIssue = await issue({action:'checkpoint',work_id});
  assert.equal(taskIssue.reviewScope,'task');
  assert.match(taskIssue.checkpointId,/^review_[A-Za-z0-9_-]{32}$/);
  assert.notEqual(taskIssue.checkpointId,checkpointId);
  assert.equal(inventory().length,beforeTask.length+1);
  const taskFile = path.join(bucket,taskIssue.checkpointId+'.json');
  assert.equal(fs.lstatSync(taskFile).mode & 0o777,0o600);
  const taskSaved = JSON.parse(fs.readFileSync(taskFile));
  assert.equal(taskSaved.payload.reviewedScope,'task');
  assert(!taskSaved.payload.reviewedFiles.includes(file),'task checkpoint widened to an ambient edit');
  assert(!taskSaved.payload.diff.includes(current.trim()));
  assert.equal(taskSaved.workspaceKey,key);
  assert.equal(taskSaved.payloadSha256,sha256(JSON.stringify(taskSaved.payload)));
  assert.equal(taskIssue.payloadSha256,taskSaved.payloadSha256);
  const immutable = inventory();
  await invoke({work_id,checkpointId});

  const deny = async args => {
    const start = stage2Frames.length;
    const result = await request('relai_changes',args);
    assert.equal(result?.isError,true);
    assert.equal(stage2Frames.length,start,'a refused Replay emitted a success receipt');
    assert.equal(result.structuredContent?.diff,undefined);
    assert(!JSON.stringify(result).includes('ReplayFixture'));
    return result.structuredContent;
  };
  await deny({...explicit,workspace:'not-configured'});
  await deny({...explicitIssue,scope:'task'});
  await deny({...explicitIssue,workspace:'not-configured'});
  assert.deepEqual(inventory(),immutable);
  let foreign;
  if (stdio) {
    // A second normal stdio launcher has a distinct principal even though
    // it can see the same authorized project and held profile.
    foreign = open();
    assert((await foreign.call('server/discover')).result?.capabilities?.tools);
    const denied = await foreign.call('tools/call',{name:'relai_changes',arguments:{work_id,checkpointId}});
    assert.equal(denied.result?.isError,true);
    assert.equal(denied.result?.structuredContent?.errorCode,'TASK_NOT_FOUND');
    assert(!JSON.stringify(denied).includes('ReplayFixture'));
    assert.deepEqual(foreign.launches,[true]);
    const unauthorized = await foreign.call('tools/call',{name:'relai_changes',arguments:{action:'checkpoint',work_id}});
    assert.equal(unauthorized.result?.isError,true);
    assert.equal(unauthorized.result?.structuredContent?.checkpointId,undefined);
    assert.deepEqual(foreign.launches,[true],'the foreign principal reached checkpoint execution');
    const diffDenied = await foreign.call('tools/call',{name:'relai_changes',arguments:{work_id,path:file}});
    assert.equal(diffDenied.result?.isError,true);
    assert.equal(diffDenied.result?.structuredContent?.diff,undefined);
    assert.deepEqual(foreign.launches,[true],'a foreign Work reached Diff');
    assert.deepEqual(foreign.stage2Frames,[]);
    assert.deepEqual(inventory(),immutable);
  }
  const tampered = Buffer.from(JSON.stringify({...stored,payload:{...stored.payload,diff:'ReplayFixture altered'}}));
  fs.writeFileSync(record,tampered);
  try {
    const start = launches.length;
    const body = await deny({work_id,checkpointId});
    assert.match(body?.error ?? '',/integrity check/i);
    assert.deepEqual(launches.slice(start),[stdio ? true : 'canonical']);
    assert.deepEqual(fs.readFileSync(record),tampered);
  } finally { fs.writeFileSync(record,original); }
  const after = await status();
  for (const key of ['workspace','plan','status']) assert.deepEqual(after[key],initial[key]);
  assert.equal(fs.readFileSync(target,'utf8'),current);
  const tidy = await verifyPublicTidyPlan({workspace,project,state,work_id,request,peer,transport,foreign});
  assert.deepEqual(inventory(),immutable);
  assert.equal(fs.readFileSync(target,'utf8'),current);
  const draft = await verifyDraftPr({project,workspace,work_id,file,request,peer,transport,foreign});
  const restore = await verifyRestore({project,workspace,work_id,fixture,request,peer,transport,foreign});
  assert.deepEqual(inventory(),immutable);
  const local = await verifyLocalCommit({project,workspace,work_id,fixture,request,peer,transport,foreign});
  assert.deepEqual(inventory(),immutable);
  const push = await verifyInstalledPublishPush({project,workspace,work_id,request,peer,transport,foreign});
  const unified = await verifyInstalledUnifiedEdit({project,work_id,request,peer,transport,foreign});
  assert.deepEqual(inventory(),immutable);
  const receipt = {dispatches,checkpointDispatches,diffDispatches,commit:local.receipt,push:push.receipt,restore:restore.receipt,draftPr:draft.receipt,tidyPlan:tidy.receipt,tidyRun:tidy.runReceipt,edit:tidy.editReceipt,unifiedEdit:unified.receipt,diffWithheld:false,checkpointWithheld:false,taskScopeBounded:true,publicCheckpoint:true,explicit:true,inferredFromWork:true,unknownWorkspaceDenied:true,
    sameSavedBytes:true,tamperDenied:true,canonicalWithheld:false,...(stdio ? {foreignPrincipalDenied:true} : {})};
  const assertWithheld = async () => {
    const start = launches.length;
    assert.equal((await deny(explicit))?.errorCode,'NATIVE_ACTION_UNAVAILABLE');
    assert.equal((await deny(explicitIssue))?.errorCode,'NATIVE_ACTION_UNAVAILABLE');
    assert.deepEqual(inventory(),immutable);
    receipt.checkpointWithheld = true;
    for (const args of [explicitDiff,{workspace,path:file}]) {
      const unavailable = await deny(args);
      assert.equal(unavailable?.errorCode,'NATIVE_ACTION_UNAVAILABLE');
      assert.equal(unavailable.reviewHash,undefined);
    }
    assert.deepEqual(inventory(),immutable);
    receipt.diffWithheld = true;
    await draft.assertWithheld(local.headDigest);
    await local.assertWithheld();
    await push.assertWithheld();
    await unified.assertWithheld();
    await restore.assertWithheld();
    await tidy.assertWithheld();
    assert.equal(launches.length,start);
    assert.deepEqual(fs.readFileSync(record),original);
    receipt.canonicalWithheld = true;
  };
  return {receipt,assertWithheld};
}

export async function checkInstalledStdioReplay(options) {
  return withInstalledReadFixture({...options,observeCheckpointGit:true,observePushSpawns:true},'review-replay',async ({project,workspace,open}) => {
    const peer = open();
    assert((await peer.call('server/discover')).result?.capabilities?.tools);
    const request = async (name,args) => (await peer.call('tools/call',{name,arguments:args})).result;
    const proof = await verifyPublicReviewReplay({project,workspace,state:path.join(path.dirname(project),'state'),
      peer,request,open,transport:'stdio',statusSelected:options.statusSelected});
    const binary = options.stage2Artifact.binaryPath, held = binary+'.replay-withheld';
    assert(!fs.existsSync(held));
    fs.renameSync(binary,held);
    try { await proof.assertWithheld(); } finally { fs.renameSync(held,binary); }
    return proof.receipt;
  });
}
