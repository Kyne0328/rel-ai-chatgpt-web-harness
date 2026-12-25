// No native build or native execution: package declarations and owner custody only.
import assert from 'node:assert/strict';
import crypto from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { spawnSync } from 'node:child_process';
import { registerHooks } from 'node:module';
import { fileURLToPath, pathToFileURL } from 'node:url';

// Only this isolated fixture exercises the Linux x64 package owner. Other
// hosts must not create its staging tree or import its runtime graph.
if (process.platform !== 'linux' || process.arch !== 'x64') {
  console.log('Packaged Rust Read ownership is Linux x64-only; skipped on this host.');
  process.exit(0);
}
const { hasInstalledGoalUpdate, invokeInstalledGoalUpdate, hasInstalledGoalResume, invokeInstalledGoalResume, hasInstalledGoalStop, invokeInstalledGoalStop, hasInstalledGoalPause, invokeInstalledGoalPause, hasInstalledGoalStatus, hasInstalledWorkHistory, invokeInstalledGoalStatus,
  invokeInstalledRustAction, invokeInstalledWorkHistory, invokeInstalledWorkResult, invokeInstalledWorkStatus, invokeInstalledWorkBegin, invokeInstalledWorkPlan, invokeInstalledWorkContext, invokeInstalledWorkStop, invokeInstalledWorkFinish, invokeInstalledWorkCancel } = await import('../src/mcp/installedRustActions.ts');
const { create: createTar } = await import('tar');
const { compilePackagedRuntimeTypeScript } = await import('../scripts/packaged-runtime-ts.mjs');
const { stagePackagedInspectImpactOwnership, stagePackagedDraftPrOwnership, stagePackagedPushOwnership, stagePackagedCommitOwnership, stagePackagedRestoreOwnership, stagePackagedEditOwnership, stagePackagedUiStopOwnership, stagePackagedBrowserStartOwnership, stagePackagedBrowserDownloadOwnership, stagePackagedBrowserUploadOwnership, stagePackagedBrowserScreenshotOwnership, stagePackagedBrowserInteractOwnership, stagePackagedBrowserStatusOwnership, stagePackagedBrowserTabsOwnership, stagePackagedBrowserOpenTabOwnership, stagePackagedBrowserStopOwnership, stagePackagedBrowserCloseTabOwnership, stagePackagedBrowserHandoffOwnership, stagePackagedBrowserResumeOwnership, stagePackagedBrowserNavigateOwnership, stagePackagedBrowserSnapshotOwnership, stagePackagedComputerStatusOwnership, stagePackagedComputerDisplaysOwnership, stagePackagedComputerBatchOwnership, stagePackagedInspectHoverOwnership, stagePackagedInspectReferencesOwnership, stagePackagedInspectDefinitionOwnership, stagePackagedInspectImplementationOwnership, stagePackagedInspectArchitectureOwnership, stagePackagedComposeOwnership, stagePackagedInspectAuditOwnership, stagePackagedSemanticSearchOwnership, stagePackagedInspectRelatedOwnership, stagePackagedInspectSymbolOwnership, stagePackagedInspectTraceOwnership, stagePackagedInspectReadinessOwnership, stagePackagedHttpProbeOwnership, stagePackagedChecksOwnership, stagePackagedDiagnosticsOwnership, stagePackagedProcessReadOwnership, stagePackagedProcessWriteOwnership, stagePackagedProcessStartOwnership, stagePackagedProcessStopOwnership, stagePackagedProcessListOwnership, stagePackagedReplayOwnership, stagePackagedExecOwnership, stagePackagedSnapshotOwnership, stagePackagedReadOwnership, stagePackagedReadSidecar, retirePackagedSkillDiscovery, verifyPackedReadSidecar,
  stagePackagedGoalUpdateOwnership, stagePackagedGoalResumeOwnership, stagePackagedGoalStopOwnership, stagePackagedGoalPauseOwnership, stagePackagedGoalStatusOwnership, stagePackagedHistoryOwnership, stagePackagedResultOwnership, stagePackagedWorkStatusOwnership, stagePackagedWorkBeginOwnership, stagePackagedWorkPlanOwnership, stagePackagedWorkContextOwnership, stagePackagedWorkStopOwnership, stagePackagedWorkFinishOwnership, stagePackagedWorkCancelOwnership, stagePackagedSearchOwnership, SELECTED_SEARCH_REMOVED_BRIDGES } = await import('../scripts/packaged-read-sidecar.mjs');

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const temp = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-read-owner-unit-'));
const stage = path.join(temp, 'package');
const modulePath = 'src/mcp/installedReadOwnership.js';
const moduleFile = path.join(stage, modulePath);
const original = fs.readFileSync(path.join(root, modulePath), 'utf8');
const sha = bytes => crypto.createHash('sha256').update(bytes).digest('hex');
const directory = 'bin/relai-native/linux-x64';
const receipts = {};
const legacyReadSource = 'src/bridge/legacyRead.ts';
const legacyEffects = ['src/bridge/legacyRead.runtime.js', 'src/artifactResources.js'];
const readBudgetSource = 'src/budgetResolver.ts';
const removedModules = ['src/bridge/readCursor.js', 'src/bridge/readSelection.js', 'src/budgetResolver.runtime.js'];
const removedProjection = 'bin/relai-native/read-selection/project.wasm';
const desktopBridges = ['src/core/desktopGitVersionProbe.js', 'src/http/desktop-project-rust-bridge.js'];
const desktopIpcSource = 'src/contracts/desktop.ts';
const desktopIpcRuntime = 'src/contracts/desktop.runtime.js';
const electronOnlyModules = [...desktopBridges, desktopIpcRuntime];
const localSetupModule = 'src/localSetupOwner.js';
const localSetupFile = path.join(stage, localSetupModule);
const archivedFiles = [modulePath, localSetupModule, ...legacyEffects, ...removedModules, ...electronOnlyModules];

// Start must reach the normal installed Rust receiver and its real receipt
// validator. No browser or child is launched in this source contract.
async function checkInstalledUiStartRoute() {
  const receiver = fs.readFileSync(path.join(root,'crates/relai-mcp/src/main.rs'),'utf8')
    .match(/InstalledTool::Ui\b([\s\S]*?)=>\s*profile\.prepare_installed_ui\(/);
  assert(receiver?.[1].includes('"start"'), 'installed UI receiver must admit Start');
  assert(receiver?.[1].includes('"interact"'), 'installed UI receiver must admit Interact');
  const target = new URL('../src/mcp/installedRustActions.ts?ui-start-test',import.meta.url);
  const hook = registerHooks({load(url,context,next) {
    if (url !== target.href) return next(url,context);
    return {format:'module-typescript',shortCircuit:true,source:fs.readFileSync(target,'utf8')
      + '\nexport { readDispatchReceipt };'};
  }});
  const {readDispatchReceipt} = await import(target.href).finally(() => hook.deregister());
  const request = {method:'tools/call',tool:'relai_ui',arguments:{action:'start'}};
  const interact = {...request, arguments:{action:'interact'}};
  for (const [role,transport] of [['stdio','stdio'],['authenticated-http','streamable-http']]) {
    const receipt = {method:request.method,transport,routedBinding:'relai_ui:start'};
    assert.deepEqual(readDispatchReceipt(receipt,request,role),receipt);
    const click = {...receipt,routedBinding:'relai_ui:interact'};
    assert.deepEqual(readDispatchReceipt(click,interact,role),click);
    assert.throws(() => readDispatchReceipt(receipt,interact,role),{code:'NATIVE_ACTION_UNAVAILABLE'});
    assert.throws(() => readDispatchReceipt({...receipt,routedBinding:'relai_ui:stop'},request,role),
      {code:'NATIVE_ACTION_UNAVAILABLE',retryable:false});
  }
}

// Run only inert writer handles in the isolated package ownership test.
// No process, command, PTY allocation, additional store or alternate route.
async function checkProcessWriteTurn() {
  const target = new URL('../src/processManager.ts?write-turn-test',import.meta.url);
  const hook = registerHooks({load(url,context,next) {
    if (url !== target.href) return next(url,context);
    return {format:'module-typescript',shortCircuit:true,source:fs.readFileSync(target,'utf8')
      + '\nexport { observeProcessWrite, observeProcessStop, requireProcess, RUNTIME_ID };'};
  }});
  const manager = await import(target.href).finally(()=>hook.deregister());
  const {createStdioPrincipal,principalFingerprint} = await import('../src/mcp/principal.ts');
  const principal = createStdioPrincipal(), config = {stateDir:path.join(temp,'writer')};
  const processId = 'proc_' + '4'.repeat(24), args = {workspace:'fixture',processId};
  const dir = path.join(config.stateDir,'processes',processId);
  fs.mkdirSync(dir,{recursive:true,mode:0o700});
  fs.writeFileSync(path.join(dir,'metadata.json'),JSON.stringify({
    schemaVersion:4,runtimeId:'old',status:'stopped',terminationConfirmed:true,workspaceId:args.workspace,
    workspacePath:temp,processId,principalKey:principalFingerprint(principal),startedAt:new Date().toISOString()
  }),{mode:0o600});
  const record = manager.requireProcess(config,processId);
  record.status = 'running';
  record.pty = true;
  const effects = [];
  record.ptyProcess = {
    resize:(columns,rows)=>effects.push([columns,rows]),
    write:value=>effects.push(value)
  };
  const attempt = (input,geometry={}) => manager.observeProcessWrite(config,{...args,...geometry},{principal},input);
  const signal = new AbortController().signal;
  const geometry = {columns:119.9,rows:36};
  const resize = attempt(undefined,geometry);
  const plan = {processId,revision:resize.revision,inputBytes:null,resize:[119,36]};
  assert.deepEqual(effects,[]);
  await resize.write.deliver(plan,signal);
  assert.deepEqual(effects,[[119,36]]);
  assert.equal(resize.write.completed({ok:true,processId,status:'running',acceptedBytes:0,resized:true,columns:119,rows:36}),true);
  await assert.rejects(resize.write.deliver(plan,signal),{code:'PROCESS_WRITE_UNAVAILABLE'});
  const text = 'λ\n';
  const write = attempt(text), bytes = Buffer.byteLength(text);
  const input = {processId,revision:write.revision,inputBytes:bytes,resize:null};
  await write.write.deliver(input,signal);
  assert.deepEqual(effects,[[119,36],text]);
  const lost = write.write.failure(new Error('lost'));
  assert.equal(lost.inputDeliveryUnknown,true);
  assert.equal(lost.retryable,false);
  assert.equal(lost.acceptedBytes,undefined);
  await assert.rejects(write.write.deliver(input,signal),{code:'PROCESS_WRITE_UNAVAILABLE'});
  for (const bad of [{processId:'other'},{input:'different'},{inputBytes:1},{revision:-1},{resize:[40,30]}]) {
    const owner = attempt(text);
    await assert.rejects(owner.write.deliver({...input,revision:owner.revision,...bad},signal),{code:'PROCESS_WRITE_UNAVAILABLE'});
  }
  const stale = attempt(text);
  record.ptyProcess = {...record.ptyProcess};
  await assert.rejects(stale.write.deliver({...input,revision:stale.revision},signal),{code:'PROCESS_WRITE_UNAVAILABLE'});
  assert.deepEqual(effects,[[119,36],text]);
  const stopped = attempt(text);
  await assert.rejects(stopped.write.deliver({...input,revision:stopped.revision},AbortSignal.abort()),
    {code:'TASK_CANCELLED',acceptedBytes:0,inputDeliveryUnknown:false,retryable:false});
  record.ptyProcess.write = value => {effects.push(value); throw Error('uncertain');};
  const partial = attempt(text,geometry);
  await assert.rejects(partial.write.deliver({...input,revision:partial.revision,resize:[119,36]},signal),error =>
    error.inputDeliveryUnknown && !error.retryable && /resize was already applied/.test(error.message));
  assert.deepEqual(effects,[[119,36],text,[119,36],text]);
  record.pty = false;
  record.ptyProcess = null;
  let release;
  record.child = {stdin:{write(value,callback) {effects.push(value);release=callback;return false;}}};
  const pending = attempt(text), cancel = new AbortController();
  const inflight = pending.write.deliver({...input,revision:pending.revision},cancel.signal);
  cancel.abort();
  await assert.rejects(inflight,{code:'TASK_CANCELLED',inputDeliveryUnknown:true,inputQueuedBytes:bytes,retryable:false});
  release();
  assert.equal(effects.length,5);

  // Stop may join only this exact live controller's in-flight operation.
  // No OS process or signal is involved in these private channel controls.
  record.runtimeId = manager.RUNTIME_ID;
  record.terminationConfirmed = false;
  record.rootExitConfirmed = false;
  record.status = 'running';
  const closed = Promise.withResolvers();
  let holds = 0;
  const hold = () => {holds++;};
  const observe = () => manager.observeProcessStop(config,args,{principal},closed.promise);
  const intent = owner => ({processId,revision:owner.revision,operation:'terminate',graceMs:3000});
  await assert.rejects(manager.observeProcessStop(config,{...args,workspace:'other'},{principal},closed.promise),
    {code:'PROCESS_WORKSPACE_MISMATCH'});
  for (const bad of [{processId:'other'},{pid:22},{revision:-1},{graceMs:0},{operation:'flush'},{operation:'snapshot'}]) {
    const owner = await observe();
    await assert.rejects(owner.stop.deliver({...intent(owner),...bad},signal,hold),{code:'PROCESS_STOP_UNAVAILABLE'});
    await assert.rejects(owner.stop.deliver(intent(owner),signal,hold),{code:'PROCESS_STOP_UNAVAILABLE'});
  }
  const swapped = await observe();
  record.child = {...record.child};
  await assert.rejects(swapped.stop.deliver(intent(swapped),signal,hold),{code:'PROCESS_STOP_UNAVAILABLE'});
  const cancelled = await observe();
  await assert.rejects(cancelled.stop.deliver(intent(cancelled),AbortSignal.abort(),hold),{name:'AbortError'});
  const before = new Error('no effect');
  assert.equal(cancelled.stop.failure(before),before);
  const stop = await observe(), terminal = Promise.withResolvers();
  record.stopPromise = terminal.promise;
  record.status = 'stopping';
  const drained = stop.stop.deliver(intent(stop),signal,hold);
  await assert.rejects(stop.stop.deliver(intent(stop),signal,hold),{code:'PROCESS_STOP_UNAVAILABLE'});
  assert.equal(holds,0,'the log queues must not be held ahead of the actual controller');
  record.status = 'stopped';
  record.rootExitConfirmed = true;
  record.terminationConfirmed = true;
  terminal.resolve({});
  const after = await drained;
  const body = {status:'stopped',processId,terminationConfirmed:true,rootExitConfirmed:true,
    duplicate:false,metadataRevision:after.rows[0].metadataRevision,stdoutTail:'',stderrTail:''};
  assert.equal(holds,1);
  assert.equal(stop.stop.completed(body),true);
  assert.equal(stop.stop.completed({...body,duplicate:true}),false);
  assert.equal(stop.stop.completed({...body,terminationConfirmed:false}),false);
  const ambiguous = stop.stop.failure(new Error('lost acknowledgment'));
  assert.equal(ambiguous.code,'PROCESS_STOP_OUTCOME_UNKNOWN');
  assert.equal(ambiguous.retryable,false);
  assert.equal(ambiguous.mutationUnknown,true);
  await assert.rejects(stop.stop.deliver(intent(stop),signal,hold),{code:'PROCESS_STOP_UNAVAILABLE'});
  assert.equal(holds,1);
  closed.resolve();
  record.stopPromise = null;
  const confirmed = await observe();
  await assert.rejects(confirmed.stop.deliver(intent(confirmed),signal,hold),{code:'PROCESS_STOP_UNAVAILABLE'});
  assert.equal(holds,1,'a terminal process must never be sent a repeated terminate command');
}

// The existing host writer can receive only one fixed metadata operation.
// Exercise its isolated observation adapter, not a native admission or proof.
async function checkTidyPlanWriter() {
  const url = new URL('../src/mcp/installedTidyObservation.js?one-shot-test',import.meta.url).href;
  const facts = 'data:text/javascript,' + encodeURIComponent([
    "export const test = {journal:[],observed:0,lost:false,claims:{ownedFiles:['owned.txt'],conflictingFiles:[]}};",
    "export const readTidyFacts = async () => {test.observed++;return {ownership:{untrackedSession:['owned.txt']},claims:test.claims,hasTaskIntegrity:!test.absent};};",
    "export function assertTaskWorkspaceRoot() { if(test.moved) throw Object.assign(new Error('moved'),{code:'TASK_WORKSPACE_ROOT_CHANGED'}); return test.absent ? null : true; }",
    'export const taskCommitOwnership = () => test.claims;',
    "export const appendOperation = (_config,_project,entry) => { test.journal.push(entry); if(test.lost) throw new Error('lost'); return entry; };",
    'export const readRecentOperations = () => test.journal;'
  ].join('\n'));
  const {test} = await import(facts);
  const hooks = registerHooks({ resolve(specifier,context,next) {
    if (context.parentURL === url && ['../bridge/tidy.js','../taskIntegrity.ts','../journal.js'].includes(specifier))
      return {url:facts,shortCircuit:true};
    return next(specifier,context);
  }});
  const {tidyObservation} = await import(url).finally(() => hooks.deregister());
  const project = {alias:'p',path:fs.realpathSync(temp)};
  const file = path.join(project.path,'owned.txt');
  fs.writeFileSync(file,'untouched',{flag:'wx',mode:0o600});
  const ask = {workspace:project.alias,root:project.path,workId:'bound'};
  const journal = {...ask,step:'journal',planId:'tidy_fixture_abcdef123456',candidateCount:1};
  const refusal = {code:'TIDY_PLAN_UNAVAILABLE',retryable:false};
  const early = tidyObservation({},project,'bound',() => {});
  test.moved = true;
  await assert.rejects(early.observe({...ask,step:'inventory'},new AbortController().signal),
    {code:'TASK_WORKSPACE_ROOT_CHANGED'});
  assert.equal(test.observed,0);
  test.moved = false;
  test.absent = true;
  const missing = tidyObservation({},project,'bound',() => {});
  const missingSignal = new AbortController().signal;
  assert.equal((await missing.observe({...ask,step:'inventory'},missingSignal)).hasTaskIntegrity,false);
  assert.equal(missing.finishedTidy,true);
  await assert.rejects(missing.observe(journal,missingSignal),refusal);
  assert.deepEqual(test.journal,[]);
  test.absent = false;
  for (const scenario of ['ok','lost','mismatch','stale','cancel','moved']) {
    const turn = tidyObservation({},project,'bound',() => {});
    const abort = new AbortController(), signal = abort.signal;
    test.journal.length = 0;
    test.lost = scenario === 'lost';
    test.moved = false;
    test.claims.conflictingFiles = [];
    await assert.rejects(turn.observe(journal,signal),refusal);
    await assert.rejects(turn.observe({...ask,workId:'foreign',step:'inventory'},signal),refusal);
    await turn.observe({...ask,step:'inventory'},signal);
    await assert.rejects(turn.observe({...ask,step:'labels',indices:[0,0]},signal),refusal);
    assert.deepEqual(await turn.observe({...ask,step:'labels',indices:[0]},signal),{allowed:[true]});
    if (scenario === 'stale') test.claims.conflictingFiles = ['owned.txt'];
    if (scenario === 'moved') test.moved = true;
    if (scenario === 'cancel') abort.abort();
    if (scenario === 'mismatch') {
      await assert.rejects(turn.observe({...journal,candidateCount:2},signal),refusal);
      await assert.rejects(turn.observe({...journal,paths:['other']},signal),refusal);
    } else if (scenario === 'ok') {
      assert.deepEqual(await turn.observe(journal,signal),{planId:journal.planId,candidateCount:1});
    } else {
      await assert.rejects(turn.observe(journal,signal),scenario === 'cancel' ? {name:'AbortError'}
        : scenario === 'moved' ? {code:'TASK_WORKSPACE_ROOT_CHANGED'} : scenario === 'lost' ? /lost/ : refusal);
    }
    if (scenario !== 'mismatch') await assert.rejects(turn.observe(journal,signal));
    assert.equal(turn.finishedTidy,scenario === 'ok');
    assert.deepEqual(test.journal,['ok','lost'].includes(scenario)
      ? [{id:journal.planId,type:'workspace_tidy_plan',ok:true,paths:[],
        results:[{operation:'workspaceTidyPlan',mode:'session_untracked',candidateCount:1}]}] : []);
    assert.equal(fs.readFileSync(file,'utf8'),'untouched');
  }
}

function archive(label) {
  const file = path.join(temp, label + '.tgz');
  createTar({ file, cwd: temp, sync: true, gzip: true }, archivedFiles.map(name => 'package/' + name));
  return file;
}
// The inert package has no runnable binary. Only this separate unit probe
// substitutes a pipe pair for the coordinator; neither commands nor guests
// are executed, and none of this data can become installed dispatch evidence.
async function checkInstalledDrains() {
  const {default:assert} = await import('node:assert/strict');
  const {once} = await import('node:events');
  const {registerHooks} = await import('node:module');
  const {pathToFileURL} = await import('node:url');
  const {statSync} = await import('node:fs');
  // This function is serialized into the disposable probe whose cwd is
  // the generated package. Never resolve its imports against source test/.
  const staged = file => pathToFileURL(process.cwd() + '/src/' + file).href;
  const runtime = staged('mcp/installedRustActions.runtime.js');
  const inert = 'data:text/javascript,' + encodeURIComponent([
    "import {EventEmitter} from 'node:events';",
    "import {PassThrough} from 'node:stream';",
    'export const calls = new EventEmitter();',
    'export function spawn(file,args,options) {',
    '  const child = Object.assign(new EventEmitter(), {stdin:new PassThrough(),stdout:new PassThrough(),kill(){return false;}});',
    "  calls.emit('owner',{args,options,child});",
    '  return child;',
    '}'
  ].join('\n'));
  const {calls} = await import(inert);
  let linked = 0;
  const hooks = registerHooks({resolve(specifier,context,next) {
    if (specifier === 'node:child_process' && context.parentURL === runtime) {
      linked++;
      return {url:inert,shortCircuit:true};
    }
    return next(specifier,context);
  }});
  const {invokeInstalledDiagnostics,invokeInstalledCheckpoint,invokeInstalledChecks} = await import(runtime).finally(() => hooks.deregister());
  assert.equal(linked,1,'must bind the inert pipe pair before entering the unit test');
  const {createStdioPrincipal} = await import(staged('mcp/principal.runtime.js'));
  const {bindInstalledStdioPrincipal} = await import(staged('mcp/installedActionProtocol.runtime.js'));
  const {verifyInstalledActionOwnerAtStartup} = await import(staged('nativeOrdinaryRead.js'));
  const {runDiagnosticPlan} = await import(staged('bridge/diagnosticsPlan.js'));
  const project = {alias:'fixture',path:process.env.HOME};
  const config = {workspaces:{fixture:project}};
  verifyInstalledActionOwnerAtStartup(config);
  const principal = createStdioPrincipal();
  bindInstalledStdioPrincipal(principal);
  const stat = statSync(project.path,{bigint:true});
  const scope = {workspace:project.alias,work_id:null,rootIdentity:[String(stat.dev),String(stat.ino)],
    clearRevision:null,maxResults:2,stopOnFailure:true,action:'diagnostics'};
  const context = {principal,authorizedWorkspaces:[project.alias]};
  const preAborted = AbortSignal.abort(new DOMException('before admission','AbortError'));
  const unexpected = () => assert.fail('already-cancelled work launched an interpreter');
  calls.on('owner',unexpected);
  await assert.rejects(invokeInstalledDiagnostics(config,scope,{...context,signal:preAborted},{}),
    error => error === preAborted.reason);
  calls.off('owner',unexpected);

  // A Stop has at most one irreversible controller handoff. Drive the real
  // selected adapter and Ready/Go protocol; only live local handles and the
  // child pipe are inert. There is no process, fallback lookup, or task write.
  const stopSource = staged('mcp/installedStopSource.js');
  const activity = 'data:text/javascript,' + encodeURIComponent([
    'export const call = {count:0, epoch:"0", current:{id:"bound",workspace:"fixture",status:"running"}};',
    'export const getCurrentToolActivityContext = () => ({taskId:"bound",operationId:"calling-stop"});',
    'export const observeTaskHistoryClearRevision = () => call.epoch;',
    'export const getToolActivity = () => ({tasks:[call.current]});',
    'export const cancelFallbackExecution = () => {throw new Error("tracked target widened");};',
    'export function requestCurrentTaskOperationStop({operationId}) {',
    '  call.count++; return {taskId:"bound", status:"running", stoppedOperationIds:[operationId]};',
    '}'
  ].join('\n'));
  const {call:stopping} = await import(activity);
  const stopHooks = registerHooks({resolve(specifier,context,next) {
    if (context.parentURL === stopSource && ['../toolActivity.js','../taskHistoryStorage.runtime.js',
      './fallbackExecutions.js'].includes(specifier)) return {url:activity,shortCircuit:true};
    return next(specifier,context);
  }});
  await import(stopSource).finally(() => stopHooks.deregister());
  const {principalFingerprint} = await import(staged('mcp/principal.runtime.js'));
  const {installedActionEnvelope} = await import(staged('mcp/installedActionProtocol.runtime.js'));
  const {invokeInstalledWorkStop} = await import(runtime);
  const taskId = 'bound', actor = principalFingerprint(principal);
  // An unrelated Work's queued history write can hold BEGIN IMMEDIATE
  // after Ready/Go. Exercise the real writer and lock via the inert pipe.
  const {invokeInstalledGoalPause} = await import(runtime);
  const {withStateDatabase,stateDatabasePath} = await import(staged('stateDatabase.runtime.js'));
  const {saveGoal,loadGoal} = await import(staged('chatgptGoalState.js'));
  const {createHash} = await import('node:crypto');
  const {DatabaseSync} = await import('node:sqlite');
  for (const phase of ['abort','stale','lost']) {
    const id = 'goal-'+phase;
    const session = {id,workspace:project.alias,status:'running',events:[]};
    const profile = {...config,stateDir:process.env.HOME+'/goal-'+phase};
    const initial = saveGoal(profile,{workId:id,owner:actor,workspace:project.alias,state:'linking',active:true});
    const fence = withStateDatabase(profile,db => {
      db.exec("INSERT OR REPLACE INTO state_meta(key,value) VALUES('task_history_clear_revision_v1','0')");
      db.prepare('INSERT INTO task_history(id,updated_at_ms,payload) VALUES(?,1,?)').run(id,JSON.stringify(session));
      const row = db.prepare('SELECT h.payload AS task,s.payload AS summary FROM task_history h JOIN task_history_summaries s ON h.id=s.id WHERE h.id=?').get(id);
      const hash = createHash('sha256');
      for (const raw of [row.task,row.summary,JSON.stringify(initial),'']) hash.update(raw).update('\0');
      return hash.digest('hex');
    });
    const caller = new AbortController(), owner = once(calls,'owner');
    const result = invokeInstalledGoalPause(profile,{action:'goal_pause',work_id:id},{
      ...context,taskId:id,signal:caller.signal,requestTaskContext:{taskId:id,session}
    }).catch(error => error);
    const [{child}] = await owner;
    const {version,requestId} = JSON.parse(child.stdin.read().toString());
    const send = fields => child.stdout.write(JSON.stringify({version,requestId,...fields})+'\n');
    send({ready:{workspaceAlias:project.alias,workPhase:'host',workId:id,clearRevision:null}});
    await new Promise(resolve => setImmediate(resolve));
    assert.equal(JSON.parse(child.stdin.read().toString()).runAdmitted,true);
    send({running:true});
    const stopped = Promise.withResolvers();
    child.kill = () => {stopped.resolve(null);return true;};
    const outcome = Promise.race([stopped.promise,once(child.stdin,'data')]);
    const db = new DatabaseSync(stateDatabasePath(profile));
    try {
      db.exec('BEGIN IMMEDIATE');
      send({sequence:1,goalMutation:{epoch:'0',revision:initial.revision,fence,
        changes:{active:false,state:'paused',pauseReason:'user',updatedAt:Date.now(),nextAttemptAt:0}}});
      if (phase === 'abort') caller.abort();
      if (phase === 'stale') db.exec("UPDATE state_meta SET value='1' WHERE key='task_history_clear_revision_v1'");
      db.exec('COMMIT');
    } finally { db.close(); }
    const ack = await outcome;
    if (phase === 'lost') {
      assert(ack,'the released writer must acknowledge the original Pause frame');
      const reply = JSON.parse(ack[0].toString());
      assert.deepEqual([reply.sequence,reply.goalMutation.saved],[1,initial.revision+1]);
    } else {
      assert.equal(ack,null);
    }
    child.emit('close',1);
    const error = await result;
    const current = loadGoal(profile,id);
    if (phase === 'lost') {
      assert.deepEqual([error.code,error.retryable],['GOAL_PAUSE_OUTCOME_UNKNOWN',false]);
      assert.deepEqual([current.state,current.revision],['paused',initial.revision+1]);
    } else {
      assert.notEqual(error.code,'GOAL_PAUSE_OUTCOME_UNKNOWN');
      assert.deepEqual(current,initial);
    }
  }

  const stopRequest = {method:'tools/call',tool:'relai_work',arguments:{action:'stop',work_id:taskId}};
  assert.equal(installedActionEnvelope(principal,stopRequest,false,true),null);
  assert.equal(installedActionEnvelope('local:trusted',stopRequest,true,true),null);
  assert.equal(installedActionEnvelope('local:trusted',{...stopRequest,arguments:{action:'cancel'}},false,true),null);
  assert.equal(installedActionEnvelope('local:trusted',stopRequest,false,true).role,'dashboard-work-stop');
  stopping.current.principalFingerprint = actor;
  for (const scenario of ['early','wrong-work','widen','stale','lost','duplicate','abort','cleared','done']) {
    const caller = new AbortController();
    stopping.count = 0;
    stopping.epoch = '0';
    let starts = 0;
    const count = () => { starts++; };
    calls.on('owner',count);
    const owner = once(calls,'owner');
    const settled = invokeInstalledWorkStop(config,{action:'stop',work_id:taskId,operationId:'target'},{
      ...context,taskId,signal:caller.signal,requestTaskContext:{taskId,session:stopping.current}
    }).catch(error => error);
    const [{child}] = await owner;
    const {version,requestId,request} = JSON.parse(child.stdin.read().toString());
    assert.equal(request.arguments.owner,actor);
    const send = body => child.stdout.write(JSON.stringify({version,requestId,...body})+'\n');
    const ask = {stopRequest:{workId:scenario==='wrong-work' ? 'other' : taskId,owner:actor,epoch:'0',
      scope:scenario==='widen' ? 'work' : 'tracked'}};
    send({ready:{workspaceAlias:project.alias,workPhase:'host',workId:taskId,clearRevision:null}});
    await new Promise(resolve=>setImmediate(resolve));
    assert.deepEqual(JSON.parse(child.stdin.read().toString()),{version,requestId,runAdmitted:true});
    assert.equal(stopping.count,0);
    if (scenario!=='early') send({running:true});
    if (scenario==='stale') stopping.epoch='1';
    send(ask);
    await new Promise(resolve=>setImmediate(resolve));
    const observed = !['early','wrong-work','widen','stale'].includes(scenario);
    assert.equal(stopping.count,Number(observed));
    if (observed) {
      assert.equal(child.stdin.writableEnded,true);
      const {stopReceipt} = JSON.parse(child.stdin.read().toString());
      assert.deepEqual(stopReceipt.tracked,['target']);
    }
    if (scenario==='duplicate') send(ask);
    if (scenario==='abort') caller.abort();
    if (scenario==='cleared') stopping.epoch='1';
    const saved = {ok:true,work_id:taskId,status:'running',duplicate:false,
      stoppedOperationIds:['target'],stoppedOperationCount:1,message:'Stop requested for 1 running operation.'};
    if (scenario==='done' || scenario==='cleared') {
      send({ok:true,value:{...saved,operation:request.arguments.operation,epoch:'0'}});
    }
    child.emit('close',scenario==='lost' ? 1 : 0);
    const result = await settled;
    calls.off('owner',count);
    assert.equal(starts,1);
    assert.equal(stopping.count,Number(observed));
    if (scenario==='done') assert.deepEqual(result,{...saved,operationId:'target'});
    else {
      assert(result instanceof Error);
      assert.equal(result.retryable,false);
      if (observed) assert.equal(result.code,'WORK_STOP_OUTCOME_UNKNOWN');
      else assert.notEqual(result.code,'WORK_STOP_OUTCOME_UNKNOWN');
    }
  }


  // A Cancel deliberately aborts its own Work. This must not cancel its
  // receipt. The caller/deadline can still interrupt it, but must not
  // abandon an admitted controller cleanup or cause another write.
  const cancelSource = staged('mcp/installedCancelSource.js');
  const cancelActivity = 'data:text/javascript,' + encodeURIComponent([
    'export const probe = {calls:0,epoch:"0",session:{id:"bound",workspace:"fixture",status:"running"}};',
    'export const getCurrentToolActivityContext = () => ({taskId:"bound",operationId:"cancelling"});',
    'export const observeTaskHistoryClearRevision = () => probe.epoch;',
    'export const readTaskHistorySessionRecord = () => probe.session;',
    'export const readCancellationSession = () => probe.session;',
    'export const getToolActivity = () => ({tasks:[probe.session]});',
    'export async function applyCancellationControls() {',
    '  probe.calls++; probe.task.abort(); await probe.cleanup;',
    '  const status = {taskId:"bound",status:"cancelled",duplicate:false,endReason:"explicit_cancellation",',
    '    terminalReason:"Original",endedAt:123,cancelledAt:123,progress:{complete:false}};',
    '  return {initial:status,settled:status,held:false,processCleanup:{attempted:0}};',
    '}'
  ].join('\n'));
  const {probe:cancelling} = await import(cancelActivity);
  const cancelHooks = registerHooks({resolve(specifier,context,next) {
    if (context.parentURL === cancelSource && ['../toolActivity.js','../taskHistoryStorage.runtime.js',
      '../taskHistoryStore.runtime.js','../tools/cancellation.js'].includes(specifier))
      return {url:cancelActivity,shortCircuit:true};
    return next(specifier,context);
  }});
  await import(cancelSource).finally(() => cancelHooks.deregister());
  const {invokeInstalledWorkCancel} = await import(runtime);
  const cancelRequest = {...stopRequest,arguments:{action:'cancel',work_id:taskId}};
  assert.equal(installedActionEnvelope(principal,cancelRequest,false,'cancel'),null);
  assert.equal(installedActionEnvelope('local:trusted',cancelRequest,true,'cancel'),null);
  assert.equal(installedActionEnvelope('local:trusted',stopRequest,false,'cancel'),null);
  assert.equal(installedActionEnvelope('local:trusted',cancelRequest,false,'cancel').role,'dashboard-work-cancel');
  cancelling.session.principalFingerprint = actor;
  for (const scenario of ['before-go','wrong-scope','cleared','lost','aborted','duplicate','stale','wrong-time','omitted-time','forged-default','done']) {
    const caller = new AbortController(), task = new AbortController();
    let release;
    const cleanup = new Promise(resolve => { release = resolve; });
    Object.assign(cancelling,{calls:0,epoch:'0',cleanup,task});
    let starts=0, ended=false;
    const count = () => { starts++; };
    calls.on('owner',count);
    const childStarted = once(calls,'owner');
    const settled = invokeInstalledWorkCancel(config,cancelRequest.arguments,{
      ...context,taskId,signal:task.signal,cancelControlSignal:caller.signal,
      requestTaskContext:{taskId,session:cancelling.session,cancelWriter:{clearRevision:'0'}}
    }).catch(error=>error).finally(()=>{ ended=true; });
    const [{options,child}] = await childStarted;
    assert.equal(options.signal,caller.signal);
    const {requestId,version,request} = JSON.parse(child.stdin.read().toString());
    assert.equal(request.arguments.owner,actor);
    const send = message => child.stdout.write(JSON.stringify({requestId,version,...message})+'\n');
    const ask = {stopRequest:{workId:taskId,owner:actor,epoch:'0',command:'cancel',
      cleanupWorkspace:scenario==='wrong-scope' ? 'peer' : 'fixture'}};
    if (scenario!=='before-go') {
      send({ready:{workspaceAlias:'fixture',workId:taskId,workPhase:'host',clearRevision:null}});
      await new Promise(resolve=>setImmediate(resolve));
      assert.deepEqual(JSON.parse(child.stdin.read().toString()),{version,requestId,runAdmitted:true});
      send({running:true});
    }
    if (scenario==='cleared') cancelling.epoch='1';
    send(ask);
    await new Promise(resolve=>setImmediate(resolve));
    const active = !['before-go','wrong-scope','cleared'].includes(scenario);
    assert.equal(cancelling.calls,Number(active));
    assert.equal(task.signal.aborted,active);
    assert(!caller.signal.aborted && !child.stdin.writableEnded);
    const lost = scenario==='lost' || scenario==='aborted';
    if (lost) {
      if (scenario==='aborted') caller.abort();
      child.emit('close',1);
      await new Promise(resolve=>setImmediate(resolve));
      assert(!ended,'never release the authenticated writer before the original cleanup');
    }
    release();
    await new Promise(resolve=>setImmediate(resolve));
    if (active && !lost) {
      const {stopReceipt} = JSON.parse(child.stdin.read().toString());
      assert.equal(stopReceipt.status,'cancelled');
      assert.equal(stopReceipt.owner,actor);
      assert(!JSON.stringify(stopReceipt).includes('Original'));
      if (scenario==='duplicate') send(ask);
      if (scenario==='stale') cancelling.epoch='1';
      if (scenario!=='duplicate') send({ok:true,value:{ok:true,work_id:taskId,epoch:'0',status:'cancelled',
        duplicate:false,endReason:'endReason',
        terminalReason:scenario==='forged-default' ? 'Work session cancelled.' : 'terminalReason',
        processCleanup:null,progress:null,endedAt:scenario==='wrong-time' ? 456 : 'endedAt',
        cancelledAt:scenario==='omitted-time' ? null : 'cancelledAt'}});
    }
    if (!lost) child.emit('close',0);
    const result=await settled;
    calls.off('owner',count);
    assert.equal(starts,1);
    assert.equal(cancelling.calls,Number(active));
    if (scenario==='done') {
      assert.deepEqual(result,{ok:true,work_id:taskId,status:'cancelled',duplicate:false,
        endReason:'explicit_cancellation',terminalReason:'Original',endedAt:123,cancelledAt:123,
        processCleanup:{attempted:0},progress:{complete:false}});
    } else {
      assert(result instanceof Error);
      assert.equal(result.retryable,false);
      assert.equal(result.code==='WORK_CANCEL_OUTCOME_UNKNOWN',active);
    }
  }

  // Same staged Restore registration, with inert Git effects. An owner
  // disappearing after the single permit must not be retried or reported
  // as an unexecuted write, even if the process is still draining.
  const restoreSource = staged('mcp/installedRestore.js');
  const git = 'data:text/javascript,' + encodeURIComponent([
    'import assert from "node:assert/strict";',
    'export const audit = {index:0,writes:0,release:Promise.withResolvers()};',
    'const specs = [":(literal)note.txt",":(exclude,literal)note.txt/"];',
    'export async function runReadOnlyProcess(file,args) {',
    '  assert.deepEqual([file,...args],["git","ls-files","--stage","-z","--",...specs]);',
    '  audit.index++; return {executed:true,exitCode:0,stdout:"100644 abcd 0\\tnote.txt\\0"};',
    '}',
    'export async function runProcess(file,args) {',
    '  assert.deepEqual([file,...args],["git","restore","--",...specs]);',
    '  audit.writes++; await audit.release.promise; return {executed:true,exitCode:0};',
    '}',
    'export function summarizeCommand() {return {exitCode:0};}'
  ].join('\n'));
  const {audit:restored} = await import(git);
  const restoreHooks = registerHooks({resolve(specifier,context,next) {
    if (context.parentURL === restoreSource && specifier === '../process.js') return {url:git,shortCircuit:true};
    return next(specifier,context);
  }});
  const {relaiRestorePaths} = await import(staged('bridge/restore.js')).finally(() => restoreHooks.deregister());
  {
    const owner = once(calls,'owner');
    const settled = relaiRestorePaths(project,config,{paths:['note.txt','note.txt']},context).catch(error => error);
    const [{child}] = await Promise.race([owner,settled.then(error => { throw error; })]);
    const {version,requestId,request} = JSON.parse(child.stdin.read().toString());
    assert.deepEqual(request,{method:'tools/call',tool:'relai_changes',
      arguments:{action:'restore',workspace:project.alias}});
    const send = body => child.stdout.write(JSON.stringify({version,requestId,...body})+'\n');
    const tick = () => new Promise(resolve => setImmediate(resolve));
    send({ready:{workspaceAlias:project.alias,workPhase:'independent',workId:null,clearRevision:null}});
    await tick();
    assert.deepEqual(JSON.parse(child.stdin.read().toString()),{version,requestId,runAdmitted:true});
    send({running:true});
    send({sequence:1,diffProbe:{step:'restoreOpen',alias:project.alias,root:project.path,workId:null}});
    await tick();
    assert.deepEqual(JSON.parse(child.stdin.read().toString()).diffFacts,['note.txt']);
    send({sequence:2,diffProbe:{step:'restoreIndex',specs:[':(literal)note.txt',':(exclude,literal)note.txt/']}});
    await tick();
    assert.equal(JSON.parse(child.stdin.read().toString()).diffFacts.outcome.executed,true);
    assert.deepEqual([restored.index,restored.writes],[1,0]);
    send({sequence:3,diffProbe:{step:'summaries',apply:true}});
    await tick();
    assert.equal(restored.writes,1);
    child.emit('close',1);
    assert.equal(await Promise.race([settled,tick().then(() => 'draining')]),'draining');
    restored.release.resolve();
    const lost = await settled;
    assert.equal(lost.code,'RESTORE_OUTCOME_UNKNOWN');
    assert.equal(lost.retryable,false);
    assert.equal(lost.handlerResult.mutationEffect,'unknown');
    assert.deepEqual(lost.handlerResult.possibleChangedFiles,['note.txt']);
    assert.deepEqual([restored.index,restored.writes],[1,1]);
  }

  // The registered Edit owner receives no text. A lost acknowledgement
  // keeps the caller draining the single pending guest write, never retries
  // it and cannot launch a post action. The host here is completely inert.
  const {executeEdit} = await import(staged('bridge/editOwner.js'));
  {
    const owner = once(calls,'owner'), release = Promise.withResolvers();
    const data = {path:'inert-only.txt',content:'private fixture data'};
    let writes = 0, completed = 0;
    const facts = {fields:['content'],stage:null,env:false,rename:false,symbol:false,path:true,old:false,
      dryRun:false,runChecks:false,returnDiff:false};
    const receipt = {ok:true,changedFiles:[data.path]};
    const pending = executeEdit(project,config,data,context,{
      facts,
      async prepare(form,stage) {
        assert.deepEqual([form,stage],['content',null]);
        return {rows:[{bytes:20,lines:1,old:false,scalar:false,replacements:null}],inputBytes:0,payloadPatch:null,patchFormat:null};
      },
      async perform(plan) {
        assert.equal(plan.form,'content');
        writes++;
        await release.promise;
        return {ok:true,mutationEffect:null,changed:true};
      },
      effect:() => receipt,
      async complete() { completed++; return receipt; }
    }).catch(error => error);
    const [{child}] = await Promise.race([owner,pending.then(error => { throw error; })]);
    const {version,requestId,request} = JSON.parse(child.stdin.read().toString());
    assert.deepEqual(request,{method:'tools/call',tool:'relai_edit',arguments:{workspace:project.alias}});
    const send = body => child.stdout.write(JSON.stringify({version,requestId,...body})+'\n');
    const tick = () => new Promise(resolve => setImmediate(resolve));
    send({ready:{workspaceAlias:project.alias,workPhase:'independent',workId:null,clearRevision:null}});
    await tick();
    assert.deepEqual(JSON.parse(child.stdin.read().toString()),{version,requestId,runAdmitted:true});
    send({running:true});
    // Every Edit form receives the same outer request scope, even though
    // this independent content operation needs no private Git worktree unit.
    send({sequence:1,diffProbe:{step:'editOpen',alias:project.alias,root:project.path,workId:null,direct:false,
      coordinator:requestId,clearRevision:null}});
    await tick();
    assert.deepEqual(JSON.parse(child.stdin.read().toString()).diffFacts,facts);
    send({sequence:2,diffProbe:{step:'editPrepare',form:'content',stage:null}});
    await tick();
    assert.deepEqual(JSON.parse(child.stdin.read().toString()).diffFacts,
      {rows:[{bytes:20,lines:1,old:false,scalar:false,replacements:null}],inputBytes:0,payloadPatch:null,patchFormat:null});
    assert.deepEqual([writes,completed],[0,0]);
    send({sequence:3,diffProbe:{step:'summaries',plan:{form:'content',recipes:['write'],stage:null,patch:false,dryRun:false}}});
    await tick();
    assert.equal(writes,1);
    child.emit('close',1);
    assert.equal(await Promise.race([pending,tick().then(() => 'draining')]),'draining');
    release.resolve();
    const lost = await pending;
    assert.equal(lost.code,'EDIT_OUTCOME_UNKNOWN');
    assert.equal(lost.retryable,false);
    assert.deepEqual(lost.handlerResult.changedFiles,[data.path]);
    assert.equal(lost.handlerResult.mutationEffect,'unknown');
    assert.deepEqual([writes,completed],[1,0]);
  }

  // Same registered principal and inert pipe: an ack can be lost after the
  // observation. A transport failure must never reissue, delete, or report
  // definite non-publication, even if the child sent a partial refusal.
  for (const scenario of ['early','wrong-root','lost','partial','top-level','duplicate','abort','declined','done']) {
    const caller = new AbortController();
    let issued = 0, starts = 0;
    const count = () => { starts++; };
    calls.on('owner',count);
    const owner = once(calls,'owner');
    const pending = invokeInstalledCheckpoint(config,project,{scope:'workspace'},
      {...context,signal:caller.signal}, async signal => {
        signal.throwIfAborted();
        issued++;
        return {ok:true,workspace:project.alias};
      });
    const settled = pending.catch(error => error);
    const [{child}] = await owner;
    const {version,requestId,request} = JSON.parse(child.stdin.read().toString());
    assert.deepEqual(request,{method:'tools/call',tool:'relai_changes',
      arguments:{action:'checkpoint',scope:'workspace',workspace:project.alias}});
    const send = body => child.stdout.write(JSON.stringify({version,requestId,...body})+'\n');
    const ask = {checkpointReview:{workspace:project.alias,root:scenario==='wrong-root' ? '/' : project.path,
      workId:null,scope:'workspace'}};
    const declined = {ok:true,value:{ok:false,errorCode:'REVIEW_CHECKPOINT_UNAVAILABLE',error:'Not saved.'}};
    send({ready:{workspaceAlias:project.alias,workPhase:'independent',workId:null,clearRevision:null}});
    await new Promise(resolve=>setImmediate(resolve));
    assert.deepEqual(JSON.parse(child.stdin.read().toString()),{version,requestId,runAdmitted:true});
    assert.equal(issued,0);
    if (scenario !== 'early') send({running:true});
    send(ask);
    await new Promise(resolve=>setImmediate(resolve));
    const observed = !['early','wrong-root'].includes(scenario);
    assert.equal(issued,Number(observed));
    if (observed) {
      assert.equal(child.stdin.writableEnded,true);
      assert.deepEqual(JSON.parse(child.stdin.read().toString()),{version,requestId,checkpointReview:{ok:true,workspace:project.alias}});
    }
    if (scenario === 'duplicate') send(ask);
    if (scenario === 'abort') caller.abort();
    if (scenario === 'top-level') send({ok:false,errorCode:'REVIEW_CHECKPOINT_UNAVAILABLE'});
    if (scenario === 'partial') child.stdout.write(JSON.stringify({version,requestId,...declined}));
    if (scenario === 'declined') send(declined);
    const saved = {ok:true,workspace:project.alias,checkpointId:'review_'+'z'.repeat(32),
      replayed:false,createdAt:'2026-01-01T00:00:00.000Z',payloadSha256:'a'.repeat(64)};
    if (scenario === 'done') send({ok:true,value:{ok:true,checkpointJson:JSON.stringify(saved)}});
    child.emit('close',scenario === 'lost' ? 1 : 0);
    const result = await settled;
    calls.off('owner',count);
    assert.equal(starts,1);
    assert.equal(issued,Number(observed));
    if (scenario === 'done') assert.deepEqual(result,saved);
    else {
      assert(result instanceof Error);
      assert.equal(result.retryable,false);
      if (scenario === 'declined') assert.equal(result.code,'REVIEW_CHECKPOINT_UNAVAILABLE');
      else if (observed) assert.equal(result.code,'REVIEW_CHECKPOINT_OUTCOME_UNKNOWN');
      else assert.notEqual(result.code,'REVIEW_CHECKPOINT_OUTCOME_UNKNOWN');
    }
  }


  // Exercise the actual staged manager with only inert metadata adapters.
  // Neither a device object nor a screenshot/input callback is constructed.
  const {runComputerAction,readComputerStatus} = await import(staged('computerManager.runtime.js'));
  // A missing DISPLAY (including Wayland without XWayland) must not load
  // the X11 provider. Keep this probe isolated from every real desktop.
  const {createMidsceneComputerAdapter} = await import(staged('computer/midsceneAdapter.runtime.js'));
  const rejectNative = registerHooks({resolve(specifier,context,next) {
    assert.notEqual(specifier,'@midscene/computer','headless status attempted to load libnut');
    return next(specifier,context);
  }});
  try {
    assert.equal(process.env.DISPLAY,undefined);
    const adapter = createMidsceneComputerAdapter();
    const unavailable = {available:false,platform:'linux',displays:0,error:'libnut cannot get screen size'};
    assert.deepEqual(await adapter.environment(),unavailable);
    process.env.WAYLAND_DISPLAY = 'inert-no-socket';
    assert.deepEqual(await adapter.environment(),unavailable);
  } finally {
    delete process.env.WAYLAND_DISPLAY;
    rejectNative.deregister();
  }
  // A stale/unauthorized DISPLAY must not reach libnut. Resolve only an
  // inert module: neither branch can contact a desktop or construct a device.
  const providerFixture = 'data:text/javascript,' + encodeURIComponent([
    'export const observations = [];',
    'export class ComputerDevice {',
    "  constructor() { throw Error('unexpected device'); }",
    "  static async listDisplays() { observations.push('list');",
    "    if (observations.length === 1) throw Error('private refusal');",
    "    return [{id:'inert'}]; }",
    '}',
    'export async function checkComputerEnvironment() {',
    "  observations.push('check'); return {available:true,platform:'linux',displays:1};",
    '}'
  ].join('\n'));
  const {observations} = await import(providerFixture);
  const displayHook = registerHooks({resolve(specifier,context,next) {
    if (specifier === '@midscene/computer') return {url:providerFixture,shortCircuit:true};
    return next(specifier,context);
  }});
  try {
    process.env.DISPLAY = 'inert-no-socket';
    const nativeAdapter = createMidsceneComputerAdapter();
    assert.deepEqual(await nativeAdapter.environment(),
      {available:false,platform:'linux',displays:0,error:'libnut cannot get screen size'});
    assert.deepEqual(observations,['list']);
    assert.deepEqual(await nativeAdapter.environment(),{available:true,platform:'linux',displays:1});
    assert.deepEqual(observations,['list','list','check']);
    const injected = createMidsceneComputerAdapter({importMidscene:() => import(providerFixture)});
    assert.deepEqual(await injected.environment(),{available:true,platform:'linux',displays:1});
    assert.deepEqual(observations,['list','list','check','check']);
  } finally {
    delete process.env.DISPLAY;
    displayHook.deregister();
  }
  const unexpectedAdapter = {environment:async () => assert.fail('non-admitted environment access')};
  await assert.rejects(readComputerStatus(config,{computerAdapter:unexpectedAdapter}),
    /LEGACY_COMPUTER_STATUS_OWNER_REMOVED/);
  await assert.rejects(runComputerAction(project,config,{action:'status'},
    {principal:createStdioPrincipal(),authorizedWorkspaces:[project.alias],computerAdapter:unexpectedAdapter}),
  {code:'NATIVE_COMPUTER_STATUS_UNAVAILABLE',retryable:false});
  for (const phase of ['early','wrong-scope','extra','ordinal','duplicate','lost','cancel','stale','bad-slot',
    'failed','disabled','done']) {
    const enabled = phase !== 'disabled';
    const settings = {enabled,approvedApps:['  App B','app b','APP A','Label\ud800']};
    const caller = new AbortController(), latch = Promise.withResolvers(), release = Promise.withResolvers();
    const owner = once(calls,'owner');
    let observed = 0, warmed = 0, closed = false;
    const pending = runComputerAction(project,{...config,computerControl:settings},{action:'status'},{
      ...context,signal:caller.signal,semanticAdapter:{supported:() => true,warmup:async () => { warmed++; }},
      computerAdapter:{engine:'inert',environment:async () => {
        observed++;
        if (phase === 'failed') throw new Error('offline');
        if (phase === 'cancel') { latch.resolve(); await release.promise; }
        return {available:true,platform:'fixture',displays:3};
      }}
    }).catch(error => error).finally(() => { closed = true; });
    const [{child}] = await owner;
    const {version,requestId,request} = JSON.parse(child.stdin.read().toString());
    assert.deepEqual(request,{method:'tools/call',tool:'relai_computer',arguments:{
      workspace:project.alias,work_id:null,clearRevision:null,action:'status',enabled}});
    const emit = fields => child.stdout.write(JSON.stringify({version,requestId,...fields})+'\n');
    const next = async () => {
      if (!child.stdin.readableLength) await once(child.stdin,'readable');
      return JSON.parse(child.stdin.read().toString());
    };
    emit({ready:{workspaceAlias:phase === 'wrong-scope' ? 'wrong' : project.alias,
      workPhase:'host',workId:null,clearRevision:null}});
    if (phase !== 'wrong-scope') {
      assert.equal((await next()).runAdmitted,true);
      assert.deepEqual([observed,warmed],[0,0]);
      if (phase !== 'early') emit({running:true});
      emit({computerStatusRequest:phase === 'extra' ? {ordinal:0,app:'unexpected'} :
        {ordinal:phase === 'ordinal' ? 1 : 0}});
    }
    const touched = !['early','wrong-scope','extra','ordinal'].includes(phase);
    const terminal = ['failed','disabled','done','stale','bad-slot'].includes(phase);
    const status = {ok:true,workspace:project.alias,action:'status',enabled,controlling:false,
      available:phase !== 'failed',engine:'inert',approvedApps:phase === 'bad-slot' ? 4 : 3,
      ...(phase === 'failed' ? {platform:'linux',message:'Computer control runtime is unavailable: offline'}
        : {platform:'fixture',displays:3})};
    if (phase === 'cancel') {
      await latch.promise;
      caller.abort();
    } else if (touched) {
      assert.deepEqual((await next()).computerStatus,{ordinal:0,engine:'inert',lock:null,approvedCount:3,
        environment:phase === 'failed' ? {kind:'failed',reason:'offline'}
          : {kind:'reported',available:true,platform:'fixture',displays:3,error:null}});
      if (phase === 'duplicate') emit({computerStatusRequest:{ordinal:0}});
      if (phase === 'stale') settings.enabled = !enabled;
      if (terminal) emit({ok:true,value:status});
    }
    await new Promise(resolve => setImmediate(resolve));
    child.emit('close',terminal ? 0 : 1);
    if (phase === 'cancel') {
      await new Promise(resolve => setImmediate(resolve));
      assert.equal(closed,false,'cancellation must drain the pending metadata request');
      release.resolve();
    }
    const result = await pending;
    assert.deepEqual([observed,warmed],[Number(touched),Number(touched && enabled)]);
    if (['done','disabled','failed'].includes(phase)) {
      assert.deepEqual(result,{...status,approvedApps:['app a','app b','label\ud800']});
    } else assert(result instanceof Error,'bad scope, cancelled, or lost owner cannot return metadata');
  }

  // The real staged registration and its Ready/Go channel, with inert
  // host slots. No native input is issued. A lost channel cannot authorize
  // another step, erase an unknown result or revive stale private data.
  const {computerBatch} = await import(staged('computer/batchOwner.js'));
  for (const phase of ['cancel','stale','forged']) {
    const caller = new AbortController(), latch = Promise.withResolvers(), release = Promise.withResolvers();
    const owner = once(calls,'owner');
    const steps = [{action:'displays'},{action:'activate'},{action:'activate'}];
    const sent = [];
    let closed = false;
    const pending = computerBatch(project,{...config,computerControl:{enabled:true}},
      {action:'batch',app:'fixture'}, {...context,signal:caller.signal}, {
        app:'fixture',tier:'full',steps,signal:caller.signal,normalize:action => action,
        begin() {},recheck() {},touch() { assert.fail('lost owner cannot renew the session'); },
        recheckReceipt() { if (phase === 'stale') throw Error('stale'); },
        async run(action,args) {
          assert.equal(args.app,'fixture');
          sent.push(action);
          if (action === 'displays') return {ok:true,action,private:'first'};
          latch.resolve();
          await release.promise;
          throw Object.assign(new Error('fixture uncertain input'),{outcomeUnknown:true,terminationConfirmed:true});
        }
      }).catch(error => error).finally(() => { closed = true; });
    const [{child}] = await owner;
    const {version,requestId,request} = JSON.parse(child.stdin.read().toString());
    assert.deepEqual(request,{method:'tools/call',tool:'relai_computer',arguments:{
      workspace:project.alias,work_id:null,clearRevision:null,action:'batch',enabled:true}});
    const emit = fields => child.stdout.write(JSON.stringify({version,requestId,...fields})+'\n');
    const next = async () => {
      if (!child.stdin.readableLength) await once(child.stdin,'readable');
      return JSON.parse(child.stdin.read().toString());
    };
    emit({ready:{workspaceAlias:project.alias,workPhase:'host',workId:null,clearRevision:null}});
    assert.equal((await next()).runAdmitted,true);
    emit({running:true});
    emit({computerBatchRequest:{phase:'plan'}});
    assert.deepEqual((await next()).computerBatch,{parent:1,steps:steps.map(step => ({...step,fields:0}))});
    emit({computerBatchRequest:{phase:'step',ordinal:0,action:'displays',inherit:1}});
    assert.deepEqual((await next()).computerBatch,{kind:'completed',ordinal:0});
    const onUnknown = {ok:false,action:'batch',platform:'linux',failed:true,mutationUnknown:true,count:3,
      error:'Native input may already have taken effect. Inspect the app before retrying. Any remaining batch steps were skipped.',
      results:[0,'unknown',phase === 'forged' ? 1 : 'skipped']};
    emit({computerBatchRequest:{phase:'step',ordinal:1,action:'activate',inherit:1,onUnknown}});
    if (phase !== 'forged') {
      await latch.promise;
      caller.abort();
    }
    await new Promise(resolve => setImmediate(resolve));
    child.emit('close',1);
    if (phase !== 'forged') {
      await new Promise(resolve => setImmediate(resolve));
      assert.equal(closed,false,'an uncertain native call must drain before the queue is released');
    }
    release.resolve();
    const result = await pending;
    if (phase === 'forged') {
      assert(result instanceof Error);
      assert.deepEqual(sent,['displays'],'a forged receipt cannot authorize input');
      continue;
    }
    assert.deepEqual(sent,['displays','activate'],'uncertain input must not run twice');
    assert.equal(result.ok,false);
    assert.equal(result.mutationUnknown,true);
    assert.equal(result.executed,undefined);
    if (phase === 'stale') {
      assert.equal(result.results,undefined);
      assert.equal(result.app,undefined);
      continue;
    }
    assert.deepEqual(result.results,[
      {ok:true,action:'displays',private:'first'},
      {ok:false,workspace:project.alias,platform:'linux',action:'activate',mutationUnknown:true,
        error:'fixture uncertain input',terminationConfirmed:true},
      {ok:false,workspace:project.alias,platform:'linux',action:'activate',executed:false,skipped:true}
    ]);
  }

  // Stop has no adapter: a single-use private session slot is compared and
  // retired synchronously only after the admitted owner's complete response.
  const {computerStop} = await import(staged('computer/statusOwner.js'));
  const noAdapter = { ...context,
    get computerAdapter() { return assert.fail('Stop opened a device'); },
    get semanticAdapter() { return assert.fail('Stop warmed a device'); }
  };
  await assert.rejects(runComputerAction(project,{...config,computerControl:{enabled:false}},
    {action:'stop'},noAdapter),{code:'COMPUTER_CONTROL_DISABLED'});
  for (const phase of ['wrong-scope','early','extra','ordinal','duplicate','cross-binding','stale','lost',
    'wrong-release','wrong-cancel','foreign','foreign-as-success','owned','absent']) {
    const settings = {enabled:true}, owner = once(calls,'owner');
    const options = {...config,computerControl:settings};
    const lock = phase.startsWith('foreign') ? 'foreign' : phase === 'absent' ? 'absent' : 'owned';
    let observed = 0, retired = 0, denied = 0;
    const observe = () => {
      observed++;
      return {lock,active:true,
        deny() {
          denied++;
          throw Object.assign(new Error('foreign'),{code:'COMPUTER_SESSION_LOCKED'});
        },
        retire(release,cancel) {
          assert.deepEqual([release,cancel],[true,true]);
          retired++;
        }};
    };
    const pending = (phase === 'absent' ? runComputerAction(project,options,{action:'stop'},noAdapter)
      : computerStop(project,options,{action:'stop'},context,observe)).catch(error => error);
    const [{child}] = await owner;
    const {version,requestId,request} = JSON.parse(child.stdin.read().toString());
    assert.deepEqual(request,{method:'tools/call',tool:'relai_computer',arguments:{
      workspace:project.alias,work_id:null,clearRevision:null,action:'stop',enabled:true}});
    const emit = fields => child.stdout.write(JSON.stringify({version,requestId,...fields})+'\n');
    const next = async () => {
      if (!child.stdin.readableLength) await once(child.stdin,'readable');
      return JSON.parse(child.stdin.read().toString());
    };
    emit({ready:{workspaceAlias:phase === 'wrong-scope' ? 'wrong' : project.alias,
      workPhase:'host',workId:null,clearRevision:null}});
    if (phase !== 'wrong-scope') {
      assert.equal((await next()).runAdmitted,true);
      if (phase !== 'early') emit({running:true});
      if (phase === 'cross-binding') emit({computerStatusRequest:{ordinal:0}});
      else emit({computerStopRequest:phase === 'extra' ? {ordinal:0,session:'other'} :
        {ordinal:phase === 'ordinal' ? 1 : 0}});
    }
    const touched = !['wrong-scope','early','extra','ordinal','cross-binding'].includes(phase);
    const terminal = touched && !['lost','duplicate'].includes(phase);
    const result = {ok:true,workspace:project.alias,action:'stop',platform:'linux',
      executed:true,released:lock === 'owned' && phase !== 'wrong-release',controlling:false,
      ...(lock !== 'absent' ? {message:'Older queued actions were stopped. Input already sent to an app may still finish; check its state before retrying.'} : {})};
    if (touched) {
      assert.deepEqual((await next()).computerStop,{ordinal:0,lock,active:lock !== 'absent'});
      if (phase === 'duplicate') emit({computerStopRequest:{ordinal:0}});
      if (phase === 'stale') settings.enabled = false;
      if (terminal) emit({ok:true,value:phase === 'foreign' ? {ok:false,errorCode:'COMPUTER_SESSION_LOCKED'} :
        {...result,clear:true,cancel:phase !== 'wrong-cancel' && lock !== 'absent'}});
    }
    await new Promise(resolve => setImmediate(resolve));
    assert.equal(retired,0,'Stop retired before the owner closed');
    child.emit('close',terminal ? 0 : 1);
    const reply = await pending;
    assert.deepEqual([observed,retired,denied],
      [Number(touched && phase !== 'absent'),Number(phase === 'owned'),Number(phase === 'foreign')],phase);
    if (['absent','owned'].includes(phase)) assert.deepEqual(reply,result);
    else if (phase === 'foreign') assert.equal(reply.code,'COMPUTER_SESSION_LOCKED');
    else assert(reply instanceof Error,'failed or stale Stop cannot retire the session');
  }

  // Session-only membership borrows the same owner barrier as Stop. Neither
  // device setup nor application/session text may cross this private exchange.
  const inertApp = 'RelAI   Inert ' + crypto.randomUUID();
  const normalized = inertApp.toLowerCase().replace(/ +/g,' ');
  for (const action of ['approve_app','revoke_app']) {
    await assert.rejects(runComputerAction(project,{...config,computerControl:{enabled:false}},
      {action,app:inertApp},noAdapter),{code:'COMPUTER_CONTROL_DISABLED'});
  }
  const successful = ['approve','repeat','revoke','absent','overlap-add','overlap-keep','overlap-delete','confirm-empty','reset'];
  const launchApp = (action,settings) => {
    const owner = once(calls,'owner');
    const pending = runComputerAction(project,{...config,computerControl:settings},
      {action,app:inertApp},noAdapter).catch(error => error);
    return {owner,pending,settings};
  };
  let member = false, queued;
  for (const phase of ['wrong-scope','early','extra','ordinal','duplicate','cross-binding','stale','lost',
    'bad-change','wrong-evict','bad-count','foreign-field','failed-close','approve','repeat','lost-revoke',
    'wrong-revoke-evict','revoke','absent','overlap-add','overlap-keep','overlap-delete','confirm-empty','reset']) {
    const approve = !['lost-revoke','wrong-revoke-evict','revoke','absent','overlap-delete','reset'].includes(phase);
    const action = approve ? 'approve_app' : 'revoke_app';
    const configured = phase.startsWith('overlap-');
    const {owner,pending,settings} = queued ?? launchApp(action,{enabled:true,approvedApps:configured ? [inertApp] : []});
    queued = undefined;
    const [{child}] = await owner;
    const {version,requestId,request} = JSON.parse(child.stdin.read().toString());
    assert.deepEqual(request,{method:'tools/call',tool:'relai_computer',arguments:{
      workspace:project.alias,work_id:null,clearRevision:null,action,enabled:true}});
    const emit = fields => child.stdout.write(JSON.stringify({version,requestId,...fields})+'\n');
    const next = async () => {
      if (!child.stdin.readableLength) await once(child.stdin,'readable');
      return JSON.parse(child.stdin.read().toString());
    };
    emit({ready:{workspaceAlias:phase === 'wrong-scope' ? 'wrong' : project.alias,
      workPhase:'host',workId:null,clearRevision:null}});
    if (phase !== 'wrong-scope') {
      assert.equal((await next()).runAdmitted,true);
      if (phase !== 'early') emit({running:true});
      if (phase === 'cross-binding') emit({computerStopRequest:{ordinal:0}});
      else emit({computerAppRequest:phase === 'extra' ? {ordinal:0,app:inertApp} :
        {ordinal:phase === 'ordinal' ? 1 : 0}});
    }
    const touched = !['wrong-scope','early','extra','ordinal','cross-binding'].includes(phase);
    const terminal = touched && !['lost','lost-revoke','duplicate'].includes(phase);
    const expected = {ok:true,workspace:project.alias,action,platform:'linux',approved:approve,
      ...(approve ? {tier:'full'} : {})};
    if (touched) {
      assert.deepEqual((await next()).computerApp,{ordinal:0,named:true,member,configured,
        count:Number(member || configured),tier:'full',warning:false},phase);
      if (phase === 'duplicate') emit({computerAppRequest:{ordinal:0}});
      if (phase === 'stale') settings.enabled = false;
      const change = approve === member ? 'keep' : approve ? 'add' : 'delete';
      if (terminal) emit({ok:true,value:{...expected,
        change:phase === 'bad-change' ? 'delete' : change,evict:['wrong-evict','wrong-revoke-evict'].includes(phase) ? approve : !approve,
        approvedCount:phase === 'bad-count' ? 3 : Number(approve || configured),
        ...(approve ? {warningSlot:false} : {}),...(phase === 'foreign-field' ? {app:inertApp} : {})}});
    }
    let released = false;
    if (phase === 'overlap-keep') {
      queued = launchApp('revoke_app',settings);
      void queued.owner.then(() => { released = true; });
    }
    await new Promise(resolve => setImmediate(resolve));
    assert.equal(released,false,'revoke entered before the same-session approval owner closed');
    child.emit('close',terminal && phase !== 'failed-close' ? 0 : 1);
    const reply = await pending;
    if (successful.includes(phase)) {
      member = approve;
      assert.deepEqual(reply,{...expected,app:normalized,approvedApps:member || configured ? [normalized] : []});
    } else assert(reply instanceof Error,'failed or stale owner cannot change session approval: ' + phase);
    assert.deepEqual(settings.approvedApps,configured ? [inertApp] : []);
  }

  // Browser metadata is an ordinal-only private exchange. Inert slots below
  // contain private display text so the wire assertions detect any disclosure.
  const {browserStatus} = await import(staged('browser/statusOwner.js'));
  for (const phase of ['inventory','detail','wrong-scope','early','cross-binding','extra','ordinal',
    'duplicate','lost','cancel','stale','bad-slot','failure']) {
    const owner = once(calls,'owner'), caller = new AbortController();
    const latch = Promise.withResolvers(), release = Promise.withResolvers();
    const detail = phase !== 'inventory';
    const session = {id:'private-session',active:'private-tab',mode:'ephemeral',handoff:{active:true,reason:'private'}};
    const args = {action:'status',...(detail ? {sessionId:session.id} : {})};
    const tabs = [{tabId:'other',active:false,title:'private\ud800'},{tabId:session.active,active:true,title:'hidden'}];
    const denied = Object.assign(new Error('inert session attribution error'),{code:'BROWSER_SESSION_TASK_MISMATCH'});
    let observed = 0, closed = false;
    const pending = browserStatus(project,config,args,{...context,signal:caller.signal},{
      inventory() {
        observed++;
        assert(!detail);
        return [{...session,tabs:2,task:true,product:'inert',created:'private-time'}];
      },
      async detail() {
        observed++;
        assert(detail);
        if (phase === 'failure') throw denied;
        if (phase === 'cancel') { latch.resolve(); await release.promise; }
        return {...session,tabs};
      }
    }).catch(error => error).finally(() => { closed=true; });
    const [{child}] = await owner;
    const {version,requestId,request} = JSON.parse(child.stdin.read().toString());
    assert.deepEqual(request,{method:'tools/call',tool:'relai_browser',arguments:{
      action:'status',workspace:project.alias,work_id:null,clearRevision:null,detail}});
    const emit = fields => child.stdout.write(JSON.stringify({version,requestId,...fields})+'\n');
    const next = async () => {
      if (!child.stdin.readableLength) await once(child.stdin,'readable');
      return JSON.parse(child.stdin.read().toString());
    };
    emit({ready:{workspaceAlias:phase==='wrong-scope' ? 'other' : project.alias,workPhase:'host',workId:null,clearRevision:null}});
    if (phase !== 'wrong-scope') {
      assert.equal((await next()).runAdmitted,true);
      assert.equal(observed,0);
      if (phase !== 'early') emit({running:true});
      if (phase === 'cross-binding') emit({computerStatusRequest:{ordinal:0}});
      else emit({browserStatusRequest:phase === 'extra' ? {ordinal:0,sessionId:session.id} : {ordinal:phase==='ordinal' ? 1 : 0}});
    }
    const touched = !['wrong-scope','early','cross-binding','extra','ordinal'].includes(phase);
    const terminal = ['inventory','detail','failure','stale','bad-slot'].includes(phase);
    const base = {workspace:project.alias,action:'status',ok:true};
    if (phase === 'cancel') {
      await latch.promise;
      caller.abort();
    } else if (touched) {
      const expected = phase === 'failure' ? {ordinal:0,kind:'failed'} : detail
        ? {ordinal:0,kind:'detail',count:2,active:1} : {ordinal:0,kind:'inventory',rows:[{tabs:2,task:true}]};
      assert.deepEqual(await next(),{version,requestId,browserStatus:expected});
      if (phase === 'duplicate') emit({browserStatusRequest:{ordinal:0}});
      if (phase === 'stale') args.sessionId = 'changed';
      if (terminal) emit({ok:true,value:phase==='failure' ? {...base,ok:false,observationFailed:true} : detail
        ? {...base,tabs:[{slot:phase==='bad-slot' ? 1 : 0,active:false},{slot:1,active:true}]}
        : {...base,activeSessionCount:1,sessions:[{slot:0,tabCount:2,browserEngine:'chromium',inUse:true}]}});
    }
    await new Promise(resolve => setImmediate(resolve));
    child.emit('close',terminal ? 0 : 1);
    if (phase === 'cancel') {
      await new Promise(resolve => setImmediate(resolve));
      assert.equal(closed,false,'a cancelled Browser status must drain its pending observation');
      release.resolve();
    }
    const result=await pending;
    assert.equal(observed,Number(touched));
    if (phase === 'detail') assert.deepEqual(result,{...base,sessionId:session.id,activeTabId:session.active,
      profile:session.mode,handoff:session.handoff,tabs});
    else if (phase === 'inventory') assert.deepEqual(result,{...base,activeSessionCount:1,sessions:[
      {sessionId:session.id,activeTabId:session.active,profile:session.mode,handoff:session.handoff,tabCount:2,
        browserProduct:'inert',browserEngine:'chromium',inUse:true,createdAt:'private-time'}
    ]});
    else if (phase === 'failure') assert.equal(result,denied);
    else assert(result instanceof Error,'an unverified Browser owner or stale observation cannot publish metadata');
  }

  // A synthetic PNG is published only after the Browser owner's matching
  // Ready/Go turn. The raw blob and private browser identity are never on the pipe.
  const {browserScreenshot} = await import(staged('browser/screenshotOwner.js'));
  const data = 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAACklEQVR42mNgAAIAAAUAAXpeqz8AAAAASUVORK5CYII=';
  const bytes = Buffer.from(data,'base64').length;
  const image = {mimeType:'image/png',bytes,width:1,height:1,fullPage:false};
  const viewport = {width:1,height:1};
  for (const phase of ['matched','mutated-blob','ui-frame','early','wrong-projection','stale','cancel',
    'invalid-header','wrong-dimensions','oversize']) {
    const owner = once(calls,'owner'), controller = new AbortController();
    const entered = Promise.withResolvers(), release = Promise.withResolvers();
    const args = {action:'screenshot',sessionId:'private fixture',tabId:'private tab'};
    const captured = {url:'http://127.0.0.1:1/inert',title:'private title',viewport,image:{...image,data}};
    if (phase === 'invalid-header') {
      const png = Buffer.from(data,'base64');
      png[12] ^= 0x80; // An ASCII decoder alone would still report IHDR.
      captured.image.data = png.toString('base64');
    }
    if (phase === 'wrong-dimensions') captured.image.width++;
    if (phase === 'oversize') captured.image.bytes = 4 * 1024 * 1024 + 1;
    let captures = 0, closed = false;
    const pending = browserScreenshot(project,config,args,{...context,signal:controller.signal},{
      verify() {},
      async capture(fullPage,signal) {
        assert.equal(fullPage,false);
        assert.equal(signal.aborted,false);
        captures++;
        entered.resolve();
        if (phase === 'cancel') await release.promise;
        return captured;
      }
    }).catch(error => error).finally(() => { closed = true; });
    const [{child}] = await owner;
    const {version,requestId,request} = JSON.parse(child.stdin.read().toString());
    assert.deepEqual(request,{method:'tools/call',tool:'relai_browser',arguments:{
      action:'screenshot',workspace:project.alias,work_id:null,clearRevision:null,fullPage:false}});
    const emit = fields => child.stdout.write(JSON.stringify({version,requestId,...fields})+'\n');
    const next = async () => {
      if (!child.stdin.readableLength) await once(child.stdin,'readable');
      return JSON.parse(child.stdin.read().toString());
    };
    emit({ready:{workspaceAlias:project.alias,workPhase:'host',workId:null,clearRevision:null}});
    assert.equal((await next()).runAdmitted,true);
    assert.equal(captures,0);
    if (phase !== 'early') emit({running:true});
    emit({[phase === 'ui-frame' ? 'uiScreenshotRequest' : 'browserScreenshotRequest']:{ordinal:0,fullPage:false}});
    const terminal = ['matched','mutated-blob','wrong-projection','stale'].includes(phase);
    if (terminal) {
      assert.deepEqual(await next(),{version,requestId,browserScreenshot:{ordinal:0,fullPage:false,
        bytes,width:1,height:1,viewportWidth:1,viewportHeight:1}});
      if (phase === 'stale') args.tabId = 'changed';
      if (phase === 'mutated-blob') captured.image.data = 'not-the-acknowledged-PNG';
      emit({ok:true,value:{ok:true,workspace:project.alias,action:'screenshot',viewport,
        image:{...image,bytes:phase === 'wrong-projection' ? 1 : bytes}}});
    }
    if (phase === 'cancel') { await entered.promise; controller.abort(); }
    await new Promise(resolve => setImmediate(resolve));
    if (['invalid-header','wrong-dimensions','oversize'].includes(phase))
      assert.equal(child.stdin.readableLength,0,'Unverified PNG metadata reached the installed action.');
    child.emit('close',terminal ? 0 : 1);
    if (phase === 'cancel') {
      await new Promise(resolve => setImmediate(resolve));
      assert.equal(closed,false,'cancellation must drain its accepted capture');
      release.resolve();
    }
    const reply = await pending;
    assert.equal(captures,Number(!['ui-frame','early'].includes(phase)));
    if (phase === 'matched' || phase === 'mutated-blob')
      assert.deepEqual(reply,{ok:true,workspace:project.alias,action:'screenshot',...captured,image:{...image,data}});
    else assert(reply instanceof Error,'an unmatched capture must not publish data');
  }

  // Only the actual selected binding can use the pre-authorized, fixed
  // Browser Navigate slot. This inert turn cannot contact a display or host.
  const {browserNavigate} = await import(staged('browser/navigateOwner.js'));
  for (const phase of ['early','cross-binding','plan-extra','cancel','failure','stale','done']) {
    const owner = once(calls,'owner'), caller = new AbortController();
    const latch = Promise.withResolvers(), release = Promise.withResolvers();
    const initial = 'http://127.0.0.1:3000/begin?private-inert-query';
    const redirected = {url:'http://127.0.0.1:3000/end?[redacted]',title:'inert final',statusCode:200};
    const denied = Object.assign(new Error('fixture driver failure'),{code:'BROWSER_NAVIGATION_BLOCKED'});
    let launched = 0, published = 0, settled = false, stale = false;
    const args = {action:'navigate',sessionId:'private-session',tabId:'private-tab',url:initial,timeoutMs:1900.9};
    const pending = browserNavigate(project,config,args,{...context,signal:caller.signal},{
      scheme:'http', signal:caller.signal,
      verify() { if (stale) throw denied; },
      legacy() { assert.fail('installed Navigate must never invoke its legacy owner'); },
      async perform(timeout) {
        assert.equal(timeout,1900);
        launched++;
        if (phase === 'cancel') { latch.resolve(); await release.promise; }
        if (phase === 'failure') throw denied;
        return redirected;
      },
      async publish(value,verify) {
        verify();
        published++;
        assert.equal(value,redirected);
        return {sessionId:args.sessionId,activeTabId:args.tabId,tabId:args.tabId,profile:'ephemeral',handoff:null,...redirected};
      }
    }).catch(error => error).finally(() => { settled = true; });
    const [{child}] = await owner;
    const {version,requestId,request} = JSON.parse(child.stdin.read().toString());
    assert.deepEqual(request,{method:'tools/call',tool:'relai_browser',arguments:{
      action:'navigate',workspace:project.alias,work_id:null,clearRevision:null,scheme:'http',requestedTimeoutMs:1900.9}});
    const emit = fields => child.stdout.write(JSON.stringify({version,requestId,...fields})+'\n');
    const next = async () => {
      if (!child.stdin.readableLength) await once(child.stdin,'readable');
      return JSON.parse(child.stdin.read().toString());
    };
    emit({ready:{workspaceAlias:project.alias,workPhase:'host',workId:null,clearRevision:null}});
    assert.equal((await next()).runAdmitted,true);
    assert.equal(launched,0);
    if (phase !== 'early') emit({running:true});
    if (phase === 'cross-binding') emit({browserStatusRequest:{ordinal:0}});
    else emit({browserNavigateRequest:phase === 'plan-extra' ? {ordinal:0,timeoutMs:1900,url:initial}
      : {ordinal:0,timeoutMs:1900}});
    if (phase === 'cancel') { await latch.promise; caller.abort(); }
    const terminal = ['done','stale','failure'].includes(phase);
    if (terminal) {
      assert.deepEqual(await next(),{version,requestId,
        browserNavigate:{ordinal:0,kind:phase === 'failure' ? 'failed' : 'completed'}});
      if (phase === 'stale') stale = true;
      emit({ok:true,value:{workspace:project.alias,action:'navigate',...(phase === 'failure'
        ? {ok:false,observationFailed:true} : {ok:true,slot:0})}});
    }
    await new Promise(resolve => setImmediate(resolve));
    child.emit('close',terminal ? 0 : 1);
    if (phase === 'cancel') {
      await new Promise(resolve => setImmediate(resolve));
      assert.equal(settled,false,'cancellation must drain any already-issued bounded Navigate');
      release.resolve();
    }
    const body = await pending;
    assert.equal(launched,Number(terminal || phase === 'cancel'));
    assert.equal(published,Number(phase === 'done'));
    if (phase === 'done') assert.deepEqual(body,{ok:true,workspace:project.alias,action:'navigate',
      sessionId:args.sessionId,activeTabId:args.tabId,tabId:args.tabId,profile:'ephemeral',handoff:null,...redirected});
    else if (phase === 'failure' || phase === 'stale') assert.equal(body,denied);
    else assert(body instanceof Error,'a cancelled or non-admitted Navigate may not publish browser state');
  }

  // Test only the installed pipe contract and a fake headed driver lease.
  // No real browser, profile path or fixture session identity crosses it.
  const {browserStart} = await import(staged('browser/startOwner.js'));
  const startArgs = {action:'start',profile:'persistent',url:'http://127.0.0.1:1/private-fixture?cookie=inert',
    width:801.75,height:600,timeoutMs:2500};
  const browserDetails = {sessionId:'private Browser session',activeTabId:'private tab',tabId:'private tab',
    url:'http://127.0.0.1:1/private-fixture?[redacted]',title:'private Browser title',browserProduct:'fixture',
    handoff:null,statusCode:200};
  for (const phase of ['new','reuse','early','ui-frame','bad-order','wrong-projection','lost','cancel','driver-failed']) {
    const owner = once(calls,'owner'), controller = new AbortController();
    const entered = Promise.withResolvers(), release = Promise.withResolvers();
    const reused = phase === 'reuse';
    const known = Object.assign(new Error('inert launch rejection'),{code:'BROWSER_SESSION_BUSY'});
    let acquisitions = 0, rolledBack = 0, closed = false;
    const pending = browserStart(project,config,startArgs,{...context,signal:controller.signal},{
      verify() {},
      scheme:'http',
      async acquire(order,signal,drainLate) {
        assert.deepEqual(order,{profile:'persistent',width:801,height:600,timeoutMs:2500,ignoreHTTPSErrors:false});
        assert.equal(signal.aborted,false);
        assert.equal(drainLate,true);
        acquisitions++;
        entered.resolve();
        if (phase === 'cancel') await release.promise;
        if (phase === 'driver-failed') throw known;
        return {reused,details:browserDetails,verify() {},async rollback() { rolledBack++; }};
      }
    }).catch(error => error).finally(() => { closed = true; });
    const [{child}] = await owner;
    const {version,requestId,request} = JSON.parse(child.stdin.read().toString());
    assert.deepEqual(request,{method:'tools/call',tool:'relai_browser',arguments:{
      action:'start',workspace:project.alias,work_id:null,clearRevision:null,scheme:'http',profile:'persistent',
      width:801.75,height:600,timeoutMs:2500,ignoreHTTPSErrors:false}});
    const emit = fields => child.stdout.write(JSON.stringify({version,requestId,...fields})+'\n');
    const next = async () => {
      if (!child.stdin.readableLength) await once(child.stdin,'readable');
      return JSON.parse(child.stdin.read().toString());
    };
    emit({ready:{workspaceAlias:project.alias,workPhase:'host',workId:null,clearRevision:null}});
    assert.equal((await next()).runAdmitted,true);
    assert.equal(acquisitions,0);
    if (phase !== 'early') emit({running:true});
    const order = {ordinal:0,profile:'persistent',scheme:'http',width:phase==='bad-order' ? 802 : 801,height:600,
      timeoutMs:2500,ignoreHTTPSErrors:false};
    emit({[phase === 'ui-frame' ? 'uiStartRequest' : 'browserStartRequest']:order});
    const terminal = ['new','reuse','wrong-projection'].includes(phase);
    const body = {ok:true,workspace:project.alias,action:'start',browserEngine:'chromium',profile:'persistent',
      ...(reused ? {reused:true} : {viewport:{width:801,height:600}}),statusCode:200};
    if (terminal || phase === 'lost') {
      assert.deepEqual(await next(),{version,requestId,browserStart:{ordinal:0,reused,hasStatus:true,statusCode:200}});
      if (terminal) emit({ok:true,value:phase === 'wrong-projection' ? {...body,profile:'ephemeral'} : body});
    }
    if (phase === 'cancel') { await entered.promise; controller.abort(); }
    await new Promise(resolve => setImmediate(resolve));
    child.emit('close',terminal ? 0 : 1);
    if (phase === 'cancel') {
      await new Promise(resolve => setImmediate(resolve));
      assert.equal(closed,false,'cancelled Browser Start must retain its late-acquisition wait');
      release.resolve();
    }
    const reply = await pending;
    assert.equal(acquisitions,Number(!['early','ui-frame','bad-order'].includes(phase)));
    assert.equal(rolledBack,Number(['wrong-projection','lost','cancel'].includes(phase)));
    if (phase === 'new' || phase === 'reuse') assert.deepEqual(reply,{...body,...browserDetails});
    else if (phase === 'driver-failed') assert.equal(reply,known);
    else assert(reply instanceof Error,'an unconfirmed Browser launch cannot publish a session');
  }

  // Real scoped driver-stream and file primitives, inert Rust pipe. Staging
  // is never sufficient for a publication, even after a successful download.
  {
    const {browserDownload} = await import(staged('browser/downloadOwner.js'));
    const {browserDownloadLease} = await import(staged('browser/browserDownloadLease.runtime.js'));
    const fs = await import('node:fs'), path = await import('node:path');
    const {Readable} = await import('node:stream');
    const {createHash} = await import('node:crypto');
    const digest = (value,encoding) => createHash('sha256').update(value,encoding).digest('hex');
    const content = Buffer.from('inert browser fixture\n'), bytes = content.length, sha256 = digest(content);
    const filenameSha256 = digest('report.txt','utf16le');
    const dir = fs.mkdtempSync(path.join(project.path,'download-lease-'));
    const args = {action:'download',sessionId:'browser_private',interaction:'click',target:{by:'css',value:'#private'}};
    const leaseFor = (options,page,verify,signal) => browserDownloadLease(dir,page,options,signal,verify,() => {});
    fs.mkdirSync(path.join(dir,'.git'));
    fs.symlinkSync('.git',path.join(dir,'metadata'));
    fs.symlinkSync('..',path.join(dir,'external'));
    for (const invalid of ['../outside.txt','source:2/elsewhere','.git/config','.env','/tmp/absolute',
      'external/outside.txt','metadata/config']) {
      assert.throws(() => leaseFor({...args,path:invalid},{},() => {}));
    }
    for (const phase of ['matched','missing-go','wrong-kind','wrong-path','changed-target','duplicate',
      'wrong-digest','wrong-size','cancel','foreign','interloper','stale','retarget','lost','wrong-result']) {
      const controller = new AbortController(), owner = once(calls,'owner');
      const label = 'reports/' + phase + '.txt', dest = path.join(dir,label);
      const options = {...args,path:label,target:{...args.target},timeoutMs:4321.75};
      let starts = 0, deletes = 0, revoked = false;
      const lease = leaseFor(options,{
        async beginDownload(raw,timeout) {
          assert.equal(raw,options);
          assert.equal(timeout,4321);
          starts++;
          return {suggestedFilename:'..\\private\\report.txt',createReadStream:async () => Readable.from([content]),
            async cancel() {},async delete() { deletes++; }};
        }
      },() => { if (revoked) throw new Error('Revoked lease.'); },controller.signal);
      const pending = browserDownload(project,config,options,{...context,signal:controller.signal},lease)
        .catch(error => error).finally(lease.dispose);
      const [{child}] = await owner;
      const {version,requestId,request} = JSON.parse(child.stdin.read().toString());
      assert.deepEqual(request,{method:'tools/call',tool:'relai_browser',arguments:{
        action:'download',workspace:project.alias,work_id:null,clearRevision:null,path:label,interaction:'click',
        timeoutMs:4321.75,rootDev:lease.rootDev,rootIno:lease.rootIno}});
      const emit = fields => child.stdout.write(JSON.stringify({version,requestId,...fields})+'\n');
      const next = async () => {
        if (!child.stdin.readableLength) await once(child.stdin,'readable');
        return JSON.parse(child.stdin.read().toString());
      };
      emit({ready:{workspaceAlias:project.alias,workPhase:'host',workId:null,clearRevision:null}});
      assert.equal((await next()).runAdmitted,true);
      assert.equal(starts,0);
      if (phase !== 'missing-go') emit({running:true});
      if (phase === 'changed-target') options.target.value = '#wrong';
      const pathSha256 = digest(label);
      const first = {ordinal:0,pathSha256:phase === 'wrong-path' ? digest('other') : pathSha256,interaction:'click',timeoutMs:4321};
      emit({[phase === 'wrong-kind' ? 'browserStatusRequest' : 'browserDownloadRequest']:first});
      const stagedFile = !['missing-go','wrong-kind','wrong-path','changed-target'].includes(phase);
      const published = ['matched','lost','wrong-result'].includes(phase);
      if (stagedFile) {
        const stage = {ordinal:0,bytes,sha256,filenameSha256,filenameUnits:10};
        assert.deepEqual(await next(),{version,requestId,browserDownload:stage});
        assert.equal(fs.existsSync(dest),false);
        if (phase === 'wrong-digest') stage.sha256 = '0'.repeat(64);
        if (phase === 'wrong-size') stage.bytes++;
        if (phase === 'foreign') revoked = true;
        if (phase === 'interloper') fs.writeFileSync(dest,'winner',{flag:'wx'});
        if (phase === 'retarget') {
          fs.renameSync(path.join(dir,'reports'),path.join(dir,'held'));
          fs.symlinkSync('..',path.join(dir,'reports'));
        }
        if (phase === 'stale') fs.writeFileSync(path.join(dir,'reports',fs.readdirSync(path.join(dir,'reports'))
          .find(name => name.endsWith('.relai-download'))),'changed');
        if (phase === 'cancel') controller.abort();
        else emit({browserDownloadRequest:phase === 'duplicate' ? first : {ordinal:1,pathSha256,stage}});
        if (published) {
          assert.deepEqual(await next(),{version,requestId,browserDownload:{ordinal:1,bytes,linked:true}});
          if (phase !== 'lost') emit({ok:true,value:{ok:true,workspace:project.alias,action:'download',changed:true,
            path:phase === 'wrong-result' ? 'other' : label,bytes,sha256,filenameSha256}});
        }
      }
      await new Promise(resolve => setImmediate(resolve));
      child.emit('close',published && phase !== 'lost' ? 0 : 1);
      const reply = await pending;
      if (phase === 'retarget') {
        assert(!fs.existsSync(path.join(project.path,'retarget.txt')));
        fs.unlinkSync(path.join(dir,'reports'));
        fs.renameSync(path.join(dir,'held'),path.join(dir,'reports'));
      }
      assert.equal(starts,Number(stagedFile));
      assert.equal(deletes,starts);
      if (phase === 'matched') assert.deepEqual(reply,{ok:true,workspace:project.alias,action:'download',changed:true,
        path:label,bytes,sha256,suggestedFilename:'report.txt'});
      else assert(reply instanceof Error);
      if (published) {
        assert.deepEqual(fs.readFileSync(dest),content);
        assert.equal(fs.statSync(dest).mode & 0o777,0o600);
        if (phase !== 'matched') assert.equal(reply.code,'BROWSER_DOWNLOAD_OUTCOME_UNKNOWN');
      } else if (phase === 'interloper') assert.equal(fs.readFileSync(dest,'utf8'),'winner');
      else assert.equal(fs.existsSync(dest),false);
      assert(!fs.readdirSync(path.join(dir,'reports')).some(name => name.endsWith('.relai-download')));
    }
  }

  // Exercise the real selected owner and staged driver path over an inert
  // coordinator pipe. This proof does not count as an installed dispatch.
  {
    const fs = await import('node:fs');
    const path = await import('node:path');
    const {EventEmitter} = await import('node:events');
    const {browserUpload} = await import(staged('browser/uploadOwner.js'));
    const {createPlaywrightBrowserDriver} = await import(staged('browser/playwrightBrowserDriver.runtime.js'));
    const stateDir = fs.mkdtempSync(path.join(project.path,'upload-state-'));
    const uploadConfig = {...config,stateDir};
    const url = 'http://127.0.0.1:8710/inert', original = Buffer.from('Held upload.');
    const tick = () => new Promise(resolve=>setImmediate(resolve));
    const clean = () => assert.deepEqual(fs.readdirSync(stateDir),[]);
    for (const phase of ['matched','wrong-stamp','no-go','content-denied','stale','lost-ack']) {
      const owner = once(calls,'owner');
      const file = phase==='content-denied' ? '.npmrc' : phase+'.txt';
      const label = path.join(project.path,file);
      fs.writeFileSync(label,phase==='content-denied' ? '_authToken=INERT' : original,{flag:'wx',mode:0o600});
      const stat = fs.statSync(label,{bigint:true});
      let assigned = 0, retained, checked = false;
      const slot = {sessionId:'browser_private',tabId:'tab_private',activeTabId:'tab_private',profile:'ephemeral',handoff:null};
      const page = Object.assign(new EventEmitter(),{
        frames:()=>[], isClosed:()=>false, url:()=>url, title:async ()=>'Inert selected upload',
        locator(selector) {
          assert.equal(selector,'#fixture-upload');
          return {async setInputFiles(value,{timeout}) {
            assigned++;
            retained = value;
            assert.equal(timeout,850);
            assert.notEqual(value,label);
            assert.deepEqual(fs.readFileSync(value),original);
          }};
        }
      });
      const driverContext = Object.assign(new EventEmitter(),{
        async newPage() { return page; },
        async close() { this.emit('close'); }
      });
      const driver = createPlaywrightBrowserDriver(driverContext,undefined,{persistent:true,browserProduct:'inert'});
      const input = await driver.createPage();
      const request = {action:'upload',sessionId:slot.sessionId,tabId:slot.tabId,path:file,timeoutMs:850.5,
        target:{by:'css',value:'#fixture-upload'}};
      let stale = false;
      const pending = browserUpload(project,uploadConfig,request,context,()=>({
        workspace:project,timeoutMs:850,identity:()=>slot,
        check() { checked=true; if (stale) throw new Error('stale owned tab'); },
        assignRetained: (staged,timeout,signal,admit)=>input.uploadRetained(request,staged,timeout,signal,admit)
      })).catch(error=>error);
      const [{child}] = await Promise.race([owner,pending.then(value=>{throw value;})]);
      const refusal = Promise.withResolvers();
      child.kill = () => { refusal.resolve(); return false; };
      const {version,requestId,request:wire} = JSON.parse(child.stdin.read().toString());
      assert.deepEqual(wire,{method:'tools/call',tool:'relai_browser',arguments:{
        action:'upload',workspace:project.alias,work_id:null,clearRevision:null,path:file,timeoutMs:850.5}});
      const emit = fields => child.stdout.write(JSON.stringify({version,requestId,...fields})+'\n');
      const next = async () => {
        if (!child.stdin.readableLength) await once(child.stdin,'readable');
        return JSON.parse(child.stdin.read().toString());
      };
      if (phase==='stale') stale = true;
      if (phase!=='no-go') {
        emit({ready:{workspaceAlias:project.alias,workPhase:'host',workId:null,clearRevision:null}});
        if (!stale) {
          assert.deepEqual(await next(),{version,requestId,runAdmitted:true});
          emit({running:true});
        }
      }
      if (!stale) emit({browserUploadRequest:{ordinal:0,timeoutMs:850,bytes:Number(stat.size),
        dev:String(stat.dev),ino:phase==='wrong-stamp' ? '0' : String(stat.ino),
        mtimeNs:String(stat.mtimeNs),ctimeNs:String(stat.ctimeNs)}});
      const reached = phase==='matched' || phase==='lost-ack';
      if (reached) {
        assert.deepEqual(await next(),{version,requestId,browserUpload:{ordinal:0,assigned:true}});
        if (phase==='matched') emit({ok:true,value:{ok:true,workspace:project.alias,action:'upload',
          interaction:'upload',path:file,bytes:original.length}});
      }
      if (reached) await tick();
      else await refusal.promise;
      child.emit('close',phase==='matched' ? 0 : 1);
      const result = await pending;
      assert(checked);
      assert.equal(assigned,Number(reached));
      if (phase==='matched') assert.deepEqual(result,{ok:true,workspace:project.alias,action:'upload',
        interaction:'upload',path:file,bytes:original.length,...slot,url,title:'Inert selected upload'});
      else {
        assert(result instanceof Error,phase);
        if (phase==='lost-ack') assert.deepEqual([result.code,result.retryable],['BROWSER_UPLOAD_OUTCOME_UNKNOWN',false]);
        if (phase==='content-denied') assert.equal(result.code,'SENSITIVE_PATH_RESTRICTED');
      }
      if (reached) {
        fs.writeFileSync(label,'retargeted synthetic data');
        assert.deepEqual(fs.readFileSync(retained),original,'a later File read still targets the staged object');
      }
      await driver.close();
      clean();
      fs.unlinkSync(label);
    }
  }

  const {browserTabs} = await import(staged('browser/tabsOwner.js'));
  const {serializeConnectorResult} = await import(staged('tools/connector.js'));
  const {serializeToolError} = await import(staged('tools/errors.js'));
  const {validateToolOutput} = await import(staged('tools/outputValidation.js'));
  const {toolResult} = await import(staged('mcp/results.js'));
  for (const phase of ['done','wrong-action','foreign','stale','bad-count','wrong-slot']) {
    const childReady = once(calls,'owner');
    const args = {action:'tabs',sessionId:'browser_private'};
    const tabs = [{tabId:'tab_one',active:false,url:'http://127.0.0.1:3000/one?q=%2F#first',title:'First Ω'},
      {tabId:'tab_two',active:true,url:'http://127.0.0.1:3000/two?q=%E2%98%83#second',title:'Second ⛄'}];
    const denied = Object.assign(new Error('Foreign Browser Work'),{code:'BROWSER_SESSION_TASK_MISMATCH'});
    let observed = 0, stale = false;
    const pending = browserTabs(project,config,args,context,async () => {
      observed++;
      if (phase === 'foreign') throw denied;
      return {id:args.sessionId,active:'tab_two',mode:'ephemeral',handoff:null,tabs,verify() {
        if (stale) throw new Error('Inert browser custody changed');
      }};
    }).catch(error => error);
    const [{child}] = await childReady;
    const {version,requestId,request} = JSON.parse(child.stdin.read().toString());
    assert.deepEqual(request,{method:'tools/call',tool:'relai_browser',arguments:{
      action:'tabs',workspace:project.alias,work_id:null,clearRevision:null,detail:true}});
    const emit = fields => child.stdout.write(JSON.stringify({version,requestId,...fields})+'\n');
    const next = async () => {
      if (!child.stdin.readableLength) await once(child.stdin,'readable');
      return JSON.parse(child.stdin.read().toString());
    };
    emit({ready:{workspaceAlias:project.alias,workPhase:'host',workId:null,clearRevision:null}});
    assert.equal((await next()).runAdmitted,true);
    assert.equal(observed,0);
    emit({running:true});
    emit({browserStatusRequest:{ordinal:0}});
    assert.deepEqual(await next(),{version,requestId,browserStatus:phase === 'foreign'
      ? {ordinal:0,kind:'failed'} : {ordinal:0,kind:'detail',count:2,active:1}});
    stale = phase === 'stale';
    const base = {workspace:project.alias,action:'tabs'};
    emit({ok:true,value:phase === 'foreign' ? {...base,ok:false,observationFailed:true}
      : {...base,ok:true,action:phase === 'wrong-action' ? 'status' : 'tabs',
          count:phase === 'bad-count' ? 1 : 2,
          tabs:[{slot:phase === 'wrong-slot' ? 1 : 0,active:false},{slot:1,active:true}]}});
    await new Promise(resolve => setImmediate(resolve));
    child.emit('close',0);
    const result = await pending;
    assert.equal(observed,1);
    if (phase === 'done') {
      const expected = {...base,ok:true,sessionId:args.sessionId,
        activeTabId:'tab_two',profile:'ephemeral',tabs,count:2};
      const workId = 'work-tabs-fixture';
      const publicArgs = {...args,workspace:project.alias,work_id:workId};
      const compact = serializeConnectorResult({publicName:'relai_browser',action:'tabs',
        operationName:'browser',value:result,args:publicArgs,workId});
      const fullReply = toolResult(result,false).structuredContent;
      const compactReply = toolResult(compact,false).structuredContent;
      assert.deepEqual(fullReply,{...expected,handoff:null});
      assert.deepEqual(compactReply,expected);
      await validateToolOutput({},'relai_browser',publicArgs,fullReply);
      await validateToolOutput({},'relai_browser',publicArgs,compactReply);
    } else {
      assert(result instanceof Error,'wrong Rust Tabs ownership or a changed session must disclose no rows');
      if (phase === 'foreign') assert.equal(result,denied);
      const refusal = toolResult(serializeToolError('relai_browser',result),true);
      const serialized = JSON.stringify(refusal);
      assert.equal(refusal.structuredContent.ok,false);
      assert(!Object.hasOwn(refusal.structuredContent,'tabs') && !serialized.includes(args.sessionId));
      for (const tab of tabs) assert(!serialized.includes(tab.tabId) && !serialized.includes(tab.url)
        && !serialized.includes(tab.title));
    }
  }

  // One reserved browser only, with inert close/join callbacks. Private
  // session attribution never crosses the action protocol.
  const {browserStop} = await import(staged('browser/stopOwner.js'));
  for (const phase of ['close','join','early','ui-frame','bad-order','failed','lost','cancel']) {
    const owner = once(calls,'owner'), controller = new AbortController();
    const entered = Promise.withResolvers(), release = Promise.withResolvers();
    const joining = phase === 'join';
    const sessionId = 'private-browser-slot';
    let closes = 0, done = false;
    const pending = browserStop(project,config,{action:'stop',sessionId},{...context,signal:controller.signal},{
      sessionId,check() {},joining() { return joining; },
      async close() {
        closes++;
        entered.resolve();
        if (phase === 'cancel') await release.promise;
        if (phase === 'failed') throw new Error('inert close failure');
      }
    }).catch(error => error).finally(() => { done = true; });
    const [{child}] = await owner;
    const {version,requestId,request} = JSON.parse(child.stdin.read().toString());
    assert.deepEqual(request,{method:'tools/call',tool:'relai_browser',arguments:{
      action:'stop',workspace:project.alias,work_id:null,clearRevision:null}});
    const emit = fields => child.stdout.write(JSON.stringify({version,requestId,...fields})+'\n');
    const next = async () => {
      if (!child.stdin.readableLength) await once(child.stdin,'readable');
      return JSON.parse(child.stdin.read().toString());
    };
    emit({ready:{workspaceAlias:project.alias,workPhase:'host',workId:null,clearRevision:null}});
    assert.equal((await next()).runAdmitted,true);
    assert.equal(closes,0);
    if (phase !== 'early') emit({running:true});
    emit({[phase === 'ui-frame' ? 'uiStopRequest' : 'browserStopRequest']:{ordinal:0,kind:'observe'}});
    const observed = !['early','ui-frame'].includes(phase);
    const attempted = observed && phase !== 'bad-order';
    const settled = ['close','join','failed'].includes(phase);
    const closed = {ok:true,workspace:project.alias,action:'stop',status:'stopped'};
    if (observed) {
      assert.deepEqual(await next(),{version,requestId,browserStop:{ordinal:0,kind:joining ? 'closing' : 'open'}});
      assert.equal(closes,0);
      emit({browserStopRequest:{ordinal:1,kind:joining || phase === 'bad-order' ? 'join' : 'close'}});
    }
    if (phase === 'cancel') { await entered.promise; controller.abort(); }
    if (attempted && phase !== 'cancel') {
      assert.deepEqual(await next(),{version,requestId,browserStop:{ordinal:1,kind:phase === 'failed' ? 'failed' : 'closed'}});
      if (settled) emit({ok:true,value:phase === 'failed'
        ? {ok:false,workspace:project.alias,action:'stop',closeFailed:true} : closed});
    }
    await new Promise(resolve => setImmediate(resolve));
    child.emit('close',settled ? 0 : 1);
    if (phase === 'cancel') {
      await new Promise(resolve => setImmediate(resolve));
      assert.equal(done,false,'a cancelled Browser Stop still joins its single tracked close');
      release.resolve();
    }
    const reply = await pending;
    assert.equal(closes,Number(attempted));
    if (phase === 'close' || phase === 'join') assert.deepEqual(reply,{...closed,sessionId});
    else if (phase === 'failed') assert.deepEqual(reply,{ok:false,workspace:project.alias,action:'stop',
      sessionId,error:'inert close failure'});
    else {
      assert(reply instanceof Error,phase);
      if (attempted) assert.equal(reply.code,'BROWSER_STOP_OUTCOME_UNKNOWN');
    }
  }

  // Rust must issue exactly one closed-tab intent and confirm the matching result.
  // Exercise the selected registration through the real Browser registry.
  // Its fake driver never starts a browser or connects to any destination.
  const {createBrowserRuntime} = await import(staged('browser/browserRuntime.runtime.js'));
  // Both Open Tab and Handoff must first acquire their inert session through
  // the selected Start protocol, not the removed stock implementation.
  async function startFixtureBrowser(runtime,startContext,checkBeforeRun,profile = 'ephemeral') {
    const startOwner = once(calls,'owner');
    const starting = runtime.start(project,{action:'start',profile},startContext,{},config);
    const [{child:startChild}] = await Promise.race([startOwner,starting.then(value => { throw value; })]);
    const start = JSON.parse(startChild.stdin.read().toString());
    const workId = startContext.taskId ?? null;
    const clearRevision = workId === null ? null : 0;
    assert.deepEqual(start.request,{method:'tools/call',tool:'relai_browser',arguments:{
      action:'start',workspace:project.alias,work_id:workId,clearRevision,scheme:'none',profile,
      width:null,height:null,timeoutMs:null,ignoreHTTPSErrors:false}});
    const emitStart = fields => startChild.stdout.write(JSON.stringify({
      version:start.version,requestId:start.requestId,...fields})+'\n');
    const nextStart = async () => {
      if (!startChild.stdin.readableLength) await once(startChild.stdin,'readable');
      return JSON.parse(startChild.stdin.read().toString());
    };
    emitStart({ready:{workspaceAlias:project.alias,workPhase:'host',workId,clearRevision}});
    assert.deepEqual(await nextStart(),{version:start.version,requestId:start.requestId,runAdmitted:true});
    checkBeforeRun();
    emitStart({running:true});
    emitStart({browserStartRequest:{ordinal:0,profile,scheme:'none',
      width:1440,height:900,timeoutMs:10000,ignoreHTTPSErrors:false}});
    assert.deepEqual(await nextStart(),{version:start.version,requestId:start.requestId,
      browserStart:{ordinal:0,reused:false,hasStatus:false,statusCode:null}});
    emitStart({ok:true,value:{ok:true,workspace:project.alias,action:'start',profile,
      browserEngine:'chromium',viewport:{width:1440,height:900}}});
    await new Promise(resolve => setImmediate(resolve));
    startChild.emit('close',0);
    return starting;
  }
  // Observe the actual selected Tabs registry with one independent owner
  // turn; fixture drivers never need a compatibility stock Interact path.
  async function readFixtureTabs(runtime,sessionId) {
    const readOwner = once(calls,'owner');
    const original = runtime.listTabs(project,{action:'tabs',sessionId},context,config);
    const [{child:readChild}] = await readOwner;
    const read = JSON.parse(readChild.stdin.read().toString());
    assert.deepEqual(read.request,{method:'tools/call',tool:'relai_browser',arguments:{
      action:'tabs',workspace:project.alias,work_id:null,clearRevision:null,detail:true}});
    const respond = fields => readChild.stdout.write(JSON.stringify({version:read.version,requestId:read.requestId,...fields})+'\n');
    const message = async () => {
      if (!readChild.stdin.readableLength) await once(readChild.stdin,'readable');
      return JSON.parse(readChild.stdin.read().toString());
    };
    respond({ready:{workspaceAlias:project.alias,workPhase:'host',workId:null,clearRevision:null}});
    assert.equal((await message()).runAdmitted,true);
    respond({running:true});
    respond({browserStatusRequest:{ordinal:0}});
    assert.deepEqual((await message()).browserStatus,{ordinal:0,kind:'detail',count:1,active:0});
    respond({ok:true,value:{ok:true,workspace:project.alias,action:'tabs',count:1,tabs:[{slot:0,active:true}]}});
    await new Promise(resolve => setImmediate(resolve));
    readChild.emit('close',0);
    return original;
  }

  async function performFixtureWait(runtime,sessionId) {
    const target = {by:'css',value:'body'};
    const ready = once(calls,'owner');
    const waiting = runtime.interact(project,{action:'interact',interaction:'wait',sessionId,target},context,{},config);
    const [{child}] = await ready;
    const {version,requestId,request} = JSON.parse(child.stdin.read().toString());
    assert.deepEqual(request,{method:'tools/call',tool:'relai_browser',arguments:{
      action:'interact',workspace:project.alias,work_id:null,clearRevision:null,
      interaction:'wait',by:'css',frame:null,state:null,operandPresent:null,timeoutMs:null}});
    const emit = fields => child.stdout.write(JSON.stringify({version,requestId,...fields})+'\n');
    const next = async () => {
      if (!child.stdin.readableLength) await once(child.stdin,'readable');
      return JSON.parse(child.stdin.read().toString());
    };
    emit({ready:{workspaceAlias:project.alias,workPhase:'host',workId:null,clearRevision:null}});
    assert.deepEqual(await next(),{version,requestId,runAdmitted:true});
    emit({running:true});
    const turn = {ordinal:0,interaction:'wait',by:'css',frame:null,state:'visible',operandPresent:null,timeoutMs:10000};
    emit({browserInteractRequest:turn});
    assert.deepEqual(await next(),{version,requestId,browserInteract:turn});
    emit({ok:true,value:{ok:true,workspace:project.alias,action:'interact',interaction:'wait'}});
    await new Promise(resolve => setImmediate(resolve));
    child.emit('close',0);
    const result = await waiting;
    assert.deepEqual({action:result.action,interaction:result.interaction,target:result.target,sessionId:result.sessionId},
      {action:'interact',interaction:'wait',target,sessionId});
  }
  const inertTarget = 'http://127.0.0.1:8777/local?fixture=private';
  const inertReported = 'http://127.0.0.1:8777/redirected?[redacted]';
  for (const phase of ['blank','navigate','navigate-direct','wrong-work','early','extra','cross-binding',
    'wrong-operation','owner-unavailable','lost-ack','cancel','driver-error','invalid-url','stale']) {
    const direct = phase === 'navigate-direct';
    const requestedUrl = direct ? 'http://127.0.0.1:8777/local-direct' : inertTarget;
    const reportedUrl = direct ? requestedUrl : inertReported;
    let created = 0, navigation = 0, described = 0, closed = 0, spawns = 0;
    const latch = Promise.withResolvers(), release = Promise.withResolvers();
    const failDriver = new Error('inert browser operation failed');
    const caller = new AbortController();
    const driver = {
      browserProduct:'inert',
      onDisconnected() {},
      async close() {},
      async createPage() {
        created++;
        let listener;
        return {
          onClosed(fn) { listener = fn; },
          onCrashed() {},
          async interact(args) { assert.equal(args.interaction,'wait'); return {url:'about:blank',title:''}; },
          async close() { closed++; listener?.(); },
          async describe() { described++; return {url:'about:blank',title:''}; },
          async navigate(url,timeout) {
            navigation++;
            assert.deepEqual([url,timeout],[requestedUrl,850]);
            if (phase === 'driver-error') throw failDriver;
            if (phase === 'cancel') { latch.resolve(); await release.promise; }
            return {url:reportedUrl,title:'inert opened tab',statusCode:202,
              frames:[{index:0,name:'private frame',url:'about:blank'}]};
          }
        };
      }
    };
    const runtime = createBrowserRuntime({launch:async () => driver});
    const startContext = phase === 'wrong-work' ? {...context,taskId:'work_A'} : context;
    const {sessionId,tabId} = await startFixtureBrowser(runtime,startContext,
      () => assert.deepEqual([created,navigation,described,closed],[0,0,0,0]));
    const args = {action:'open_tab',sessionId, timeoutMs:850,
      ...(phase === 'blank' ? {} : {url:phase === 'invalid-url' ? '/invalid-relative' : requestedUrl})};
    const operationContext = {...context,signal:caller.signal,
      ...(phase === 'wrong-work' ? {taskId:'work_B'} : {})};
    const count = () => { spawns++; };
    calls.on('owner',count);
    if (phase === 'wrong-work') {
      await assert.rejects(runtime.openTab(project,args,operationContext,{signal:caller.signal},config),
        {code:'BROWSER_SESSION_TASK_MISMATCH'});
      assert.deepEqual([created,navigation,described,closed,spawns],[1,0,1,0,0]);
      calls.off('owner',count);
      await runtime.shutdown();
      continue;
    }
    const owner = once(calls,'owner');
    const result = runtime.openTab(project,args,operationContext,{signal:caller.signal},config).catch(error => error);
    const [{child}] = await Promise.race([owner,result.then(value => { throw value; })]);
    const {version,requestId,request} = JSON.parse(child.stdin.read().toString());
    const destination = phase === 'blank' ? 'blank' : phase === 'invalid-url' ? 'malformed' : 'http';
    assert.deepEqual(request,{method:'tools/call',tool:'relai_browser',arguments:{
      action:'open_tab',workspace:project.alias,work_id:null,clearRevision:null,destination,timeoutMs:850}});
    const emit = fields => child.stdout.write(JSON.stringify({version,requestId,...fields})+'\n');
    const next = async () => {
      if (!child.stdin.readableLength) await once(child.stdin,'readable');
      return JSON.parse(child.stdin.read().toString());
    };
    const turn = {ordinal:0,destination,timeoutMs:850};
    if (phase !== 'owner-unavailable') {
      emit({ready:{workspaceAlias:project.alias,workPhase:'host',workId:null,clearRevision:null}});
      assert.deepEqual(await next(),{version,requestId,runAdmitted:true});
      assert.deepEqual([created,navigation,described,closed],[1,0,1,0]);
      if (phase !== 'early') emit({running:true});
      if (phase === 'cross-binding') emit({browserStatusRequest:{ordinal:0}});
      else emit({browserOpenTabRequest:phase === 'extra' ? {...turn,url:inertTarget}
        : phase === 'wrong-operation' ? {...turn,destination:'blank'} : turn});
    }
    const valid = ['blank','navigate','navigate-direct','lost-ack','stale'].includes(phase);
    if (valid) {
      assert.deepEqual(await next(),{version,requestId,browserOpenTab:phase === 'blank'
        ? {ordinal:0,kind:'blank'} : {ordinal:0,kind:'navigated',statusCode:202}});
      if (phase === 'stale') args.sessionId = 'changed';
      if (phase !== 'lost-ack') emit({ok:true,value:{workspace:project.alias,action:'open_tab',ok:true,
        ...(phase === 'blank' ? {} : {statusCode:202})}});
    } else if (phase === 'cancel') {
      await latch.promise;
      caller.abort();
    }
    await new Promise(resolve => setImmediate(resolve));
    child.emit('close',valid && phase !== 'lost-ack' ? 0 : 1);
    release.resolve();
    const reply = await result;
    calls.off('owner',count);
    assert.equal(spawns,1);
    if (phase === 'blank' || phase === 'navigate' || direct) {
      assert.notEqual(reply.tabId,tabId);
      assert.deepEqual(reply,{ok:true,workspace:project.alias,action:'open_tab',sessionId,
        tabId:reply.tabId,activeTabId:reply.tabId,profile:'ephemeral',handoff:null,
        ...(phase==='blank' ? {url:'about:blank',title:''} : {url:reportedUrl,title:'inert opened tab',
          statusCode:202,frames:[{index:0,name:'private frame',url:'about:blank'}]})});
      assert.deepEqual([created,navigation,described,closed],phase==='blank' ? [2,0,2,0] : [2,1,1,0]);
      if (phase !== 'blank') {
        const publicArgs = {workspace:project.alias,...args};
        const compact = serializeConnectorResult({publicName:'relai_browser',action:'open_tab',
          operationName:'browser',value:reply,args:publicArgs});
        const fullReply = toolResult(reply,false).structuredContent;
        const compactReply = toolResult(compact,false).structuredContent;
        assert.equal(fullReply.url,reportedUrl);
        const {url,handoff,...shared} = fullReply;
        assert.equal(handoff,null);
        assert.deepEqual(compactReply,direct ? shared : {...shared,url});
        await validateToolOutput({},'relai_browser',publicArgs,fullReply);
        await validateToolOutput({},'relai_browser',publicArgs,compactReply);
      }
    } else if (['lost-ack','stale','cancel','driver-error','invalid-url'].includes(phase)) {
      assert(reply instanceof Error);
      if (phase === 'driver-error') assert.equal(reply,failDriver);
      else if (phase === 'invalid-url') assert.match(reply.message,/absolute http or https/);
      else assert.deepEqual([reply.code,reply.retryable],['BROWSER_OPEN_TAB_OUTCOME_UNKNOWN',false]);
      assert.deepEqual([created,navigation,described,closed],[2,phase==='invalid-url' ? 0 : 1,1,1]);
      const first = await readFixtureTabs(runtime,sessionId);
      assert.deepEqual([first.sessionId,first.tabs[0]?.tabId,first.activeTabId],[sessionId,tabId,tabId]);
    } else {
      assert(reply instanceof Error);
      assert.deepEqual([created,navigation,described,closed],[1,0,1,0]);
    }
    await runtime.shutdown();
  }

  const {browserCloseTab} = await import(staged('browser/closeTabOwner.js'));
  const privateTab = {sessionId:'private-browser',tabId:'private-tab',activeTabId:'survivor',profile:'ephemeral',handoff:null};
  for (const phase of ['early','wrong-scope','foreign-key','duplicate','lost','failure','closed']) {
    const owner = once(calls,'owner');
    const fault = new Error('owned page rejected its close');
    let count = 0;
    const result = browserCloseTab(project,config,{action:'close_tab',...privateTab},context,{
      check() {}, checkSession() {},
      async close() {
        count++;
        if (phase === 'failure') throw fault;
      },
      facts() { return privateTab; }
    }).catch(error => error);
    const [{child}] = await owner;
    const {version,requestId,request} = JSON.parse(child.stdin.read().toString());
    assert.deepEqual(request,{method:'tools/call',tool:'relai_browser',arguments:{
      action:'close_tab',workspace:project.alias,work_id:null,clearRevision:null}});
    const emit = fields => child.stdout.write(JSON.stringify({version,requestId,...fields})+'\n');
    const next = async () => {
      if (!child.stdin.readableLength) await once(child.stdin,'readable');
      return JSON.parse(child.stdin.read().toString());
    };
    emit({ready:{workspaceAlias:phase === 'wrong-scope' ? 'other' : project.alias,workPhase:'host',
      workId:null,clearRevision:null}});
    if (phase !== 'wrong-scope') {
      assert.equal((await next()).runAdmitted,true);
      if (phase !== 'early') emit({running:true});
      emit({browserCloseTabRequest:phase === 'foreign-key' ? {ordinal:0,tabId:privateTab.tabId} : {ordinal:0}});
    }
    const touched = !['early','wrong-scope','foreign-key'].includes(phase);
    const terminal = phase === 'closed' || phase === 'failure';
    const successfulBody = {ok:true,workspace:project.alias,action:'close_tab',status:'closed'};
    if (touched) {
      assert.deepEqual(await next(),{version,requestId,browserCloseTab:{ordinal:0,closed:phase !== 'failure'}});
      if (phase === 'duplicate') emit({browserCloseTabRequest:{ordinal:0}});
      if (terminal) emit({ok:true,value:phase === 'failure'
        ? {ok:false,workspace:project.alias,action:'close_tab',closeFailed:true}
        : successfulBody});
    }
    await new Promise(resolve => setImmediate(resolve));
    child.emit('close',terminal ? 0 : 1);
    const reply = await result;
    assert.equal(count,Number(touched));
    if (phase === 'closed') assert.deepEqual(reply,{...successfulBody,...privateTab});
    else if (phase === 'failure') assert.equal(reply,fault);
    else if (touched) assert.deepEqual([reply.code,reply.retryable],['BROWSER_CLOSE_TAB_OUTCOME_UNKNOWN',false]);
    else assert(reply instanceof Error, phase);
  }

  // Public Browser Handoff changes only this inert driver's exact control
  // gate, never performs input. Existing Console and Tabs routes still run.
  async function driveFixtureControl(runtime,action,args,scope,turn) {
    const owner = once(calls,'owner');
    const invocation = runtime[action](project,{...args,action},scope,config);
    const [{child}] = await Promise.race([owner,invocation.then(value=>{ throw value; })]);
    const {version,requestId,request} = JSON.parse(child.stdin.read().toString());
    const {workspace,work_id,clearRevision} = request.arguments;
    assert.deepEqual([request.tool,request.arguments.action,workspace,work_id],
      ['relai_browser',action,project.alias,scope.taskId || null]);
    const emit = fields => child.stdout.write(JSON.stringify({version,requestId,...fields})+'\n');
    const next = async () => {
      if (!child.stdin.readableLength) await once(child.stdin,'readable');
      return JSON.parse(child.stdin.read().toString());
    };
    emit({ready:{workspaceAlias:workspace,workPhase:'host',workId:work_id,clearRevision}});
    assert.deepEqual(await next(),{version,requestId,runAdmitted:true});
    emit({running:true});
    const handoff = action === 'handoff';
    const wire = handoff ? 'browserHandoff' : 'browserResume';
    const order = {ordinal:0,turn,...(handoff ? {reason:args.reason} : {})};
    emit({[wire+'Request']:order});
    const acknowledgement = handoff ? {order,control:'user'} : {...order,control:'ai'};
    assert.deepEqual(await next(),{version,requestId,[wire]:acknowledgement});
    emit({ok:true,value:{ok:true,workspace,action,status:handoff ? 'user_input_required' : 'ready'}});
    await new Promise(resolve=>setImmediate(resolve));
    child.emit('close',0);
    return invocation;
  }
  // Exercise the selected Download adapter through the actual tab registry.
  // A popup or handoff is driven by inert local driver events, never a live page.
  for (const phase of ['popup-before-go','popup-before-effect','handoff-before-go',
    'handoff-before-publish','cancel-launch','cancel-stream','explicit-popup']) {
    const {Readable} = await import('node:stream');
    const {createHash} = await import('node:crypto');
    const {existsSync,lstatSync,readdirSync} = await import('node:fs');
    const caller = new AbortController();
    const tick = () => new Promise(resolve => setImmediate(resolve));
    const acquiring = Promise.withResolvers(), release = Promise.withResolvers();
    const content = Buffer.from('Held inert download.'), bytes = content.length;
    const hash = (value, encoding) => createHash('sha256').update(value,encoding).digest('hex');
    const sha256 = hash(content), filenameSha256 = hash('receipt.txt','utf16le');
    let created, starts = 0, streams = 0, cancels = 0, deletes = 0, settled = false;
    const page = {
      onClosed() {}, onCrashed() {}, async close() {},
      async describe() { return {url:'about:blank',title:'Owned tab'}; },
      async beginDownload() {
        starts++;
        if (phase === 'cancel-launch') { acquiring.resolve(); await release.promise; }
        return {suggestedFilename:'receipt.txt',
          async createReadStream() {
            streams++;
            if (phase === 'cancel-stream') { acquiring.resolve(); await release.promise; }
            return Readable.from([content]);
          },
          async cancel() { cancels++; },
          async delete() { deletes++; }};
      }
    };
    const driver = {
      browserProduct:'inert',onDisconnected() {},async close() {},async setControl() {},
      onPageCreated(listener) { created = listener; },
      async createPage() { return page; }
    };
    const runtime = createBrowserRuntime({launch:async () => driver});
    const {sessionId,tabId} = await startFixtureBrowser(runtime,context,
      () => assert.deepEqual([starts,streams,cancels,deletes],[0,0,0,0]));
    const label = 'download-scope/' + phase + '.txt', destination = project.path + '/' + label;
    const owner = once(calls,'owner');
    const pending = runtime.download(project,{action:'download',sessionId,interaction:'click',target:{by:'css',value:'#inert'},
      timeoutMs:1000,path:label,...(phase === 'explicit-popup' ? {tabId} : {})},
      {...context,signal:caller.signal},{signal:caller.signal},config)
      .catch(error => error).finally(() => { settled = true; });
    const [{child}] = await Promise.race([owner,pending.then(value=>{ throw value; })]);
    const {version,requestId} = JSON.parse(child.stdin.read().toString());
    const emit = fields => child.stdout.write(JSON.stringify({version,requestId,...fields})+'\n');
    const next = async () => {
      if (!child.stdin.readableLength) await once(child.stdin,'readable');
      return JSON.parse(child.stdin.read().toString());
    };
    const popup = () => created({...page, beginDownload() { return assert.fail('must not switch to a different download tab'); }},true);
    const handoffResume = async () => {
      const held = await driveFixtureControl(runtime,'handoff',{sessionId,tabId,reason:'user_input'},context,'create');
      assert.equal(held.handoff?.active,true);
      const resumed = await driveFixtureControl(runtime,'resume',{sessionId},context,'activeHandoff');
      assert.equal(resumed.handoff,null);
      assert.equal(resumed.activeTabId,tabId);
    };
    try {
      if (phase === 'popup-before-go' || phase === 'explicit-popup') popup();
      if (phase === 'handoff-before-go') await handoffResume();
      emit({ready:{workspaceAlias:project.alias,workPhase:'host',workId:null,clearRevision:null}});
      if (phase.endsWith('before-go')) {
        await tick();
        const permit = child.stdin.read();
        child.emit('close',1);
        const error = await pending;
        assert.equal(permit,null,'a stale tab/control generation must not reach the real Ready/Go admission: '+phase);
        assert(error instanceof Error);
        assert.equal(error.retryable,false);
        assert.equal(starts,0);
        assert(!existsSync(destination));
        continue;
      }
      assert.deepEqual(await next(),{version,requestId,runAdmitted:true});
      emit({running:true});
      if (phase === 'popup-before-effect') popup();
      const pathSha256 = hash(label);
      emit({browserDownloadRequest:{ordinal:0,pathSha256,interaction:'click',timeoutMs:1000}});
      if (phase.startsWith('cancel-')) {
        await acquiring.promise;
        caller.abort();
        child.emit('close',1);
        await tick();
        const waited = !settled, requestedCancel = cancels;
        release.resolve();
        const error = await pending;
        assert(waited,'the selected download must drain the underlying accepted acquisition: '+phase);
        assert.equal(requestedCancel,phase === 'cancel-stream' ? 1 : 0);
        assert(error instanceof Error);
        assert.equal(error.retryable,false);
        assert.deepEqual([starts,streams,cancels,deletes],[1,phase === 'cancel-stream' ? 1 : 0,1,1]);
        assert(!existsSync(destination));
        continue;
      }
      if (phase === 'popup-before-effect') {
        await tick();
        child.emit('close',1);
        assert((await pending) instanceof Error);
        assert.equal(starts,0,'an implicit download must not click its previous active tab');
        assert(!existsSync(destination));
        continue;
      }
      const stage = {ordinal:0,bytes,sha256,filenameSha256,filenameUnits:11};
      assert.deepEqual(await next(),{version,requestId,browserDownload:stage});
      assert(!existsSync(destination),'staging cannot publish');
      if (phase === 'handoff-before-publish') await handoffResume();
      emit({browserDownloadRequest:{ordinal:1,pathSha256,stage}});
      if (phase === 'handoff-before-publish') {
        await tick();
        child.emit('close',1);
        const error = await pending;
        assert(error instanceof Error);
        assert.equal(error.retryable,false);
        assert(!existsSync(destination),'stale work cannot publish a staged file after control returned');
      } else {
        assert.deepEqual(await next(),{version,requestId,browserDownload:{ordinal:1,bytes,linked:true}});
        emit({ok:true,value:{ok:true,workspace:project.alias,action:'download',changed:true,path:label,bytes,sha256,filenameSha256}});
        await tick();
        child.emit('close',0);
        const reply = await pending;
        assert.deepEqual([reply.ok,reply.tabId,reply.activeTabId,reply.path],[true,tabId,tabId,label]);
        assert.equal(lstatSync(destination).mode & 0o777,0o600);
      }
      assert.deepEqual([starts,streams,cancels,deletes],[1,1,0,1]);
      assert(!readdirSync(project.path + '/download-scope').some(name => name.endsWith('.relai-download')));
    } finally {
      release.resolve();
      await runtime.shutdown();
    }
  }
  for (const phase of ['new','keep','expired','wrong-work','wrong-tab','early','extra','cross-binding',
    'wrong-order','withheld','lost','cancel','released-midflight','driver-error']) {
    let starts = 0, changes = 0, descriptions = 0, settled = false, shouldHold = false;
    const entered = Promise.withResolvers(), release = Promise.withResolvers(), caller = new AbortController();
    const failure = new Error('inert user-control change did not complete');
    const control = [];
    const driver = {
      browserProduct:'inert',onDisconnected() {},async close() {},
      async createPage() { return {
        onClosed() {},onCrashed() {},async close() {},
        async describe() { descriptions++; return {url:'about:blank',title:'inert tab'}; },
        async interact(args) { assert.equal(args.interaction,'wait'); return {url:'about:blank',title:'inert tab'}; }
      }; },
      async setControl(who,reason) {
        control.push([who,reason]);
        if (who !== 'user') return;
        changes++;
        if (phase === 'driver-error') throw failure;
        if (shouldHold) { entered.resolve(); await release.promise; }
      }
    };
    const runtime = createBrowserRuntime({launch:async () => driver});
    const startContext = phase === 'wrong-work' ? {...context,taskId:'work_record'} : context;
    const {sessionId,tabId} = await startFixtureBrowser(runtime,startContext,
      () => assert.deepEqual([starts,changes,descriptions],[0,0,0]));
    const callContext = {...context,signal:caller.signal,
      ...(phase === 'wrong-work' ? {taskId:'work_foreign'} : {})};

    function launch(reason) {
      const owner = once(calls,'owner');
      const result = runtime.handoff(project,{action:'handoff',sessionId,tabId,...(reason ? {reason} : {})},callContext,config)
        .catch(error => error).finally(() => { settled = true; });
      return {owner,result};
    }
    async function handshake({owner,result}, prior, reason, scenario) {
      const [{child}] = await Promise.race([owner,result.then(value => { throw value; })]);
      const {version,requestId,request} = JSON.parse(child.stdin.read().toString());
      assert.deepEqual(request,{method:'tools/call',tool:'relai_browser',arguments:{
        action:'handoff',workspace:project.alias,work_id:null,clearRevision:null,prior,reason}});
      const emit = fields => child.stdout.write(JSON.stringify({version,requestId,...fields})+'\n');
      const next = async () => {
        if (!child.stdin.readableLength) await once(child.stdin,'readable');
        return JSON.parse(child.stdin.read().toString());
      };
      const before = changes;
      const order = {ordinal:0,turn:prior==='active' ? 'keep' : 'create',reason};
      if (scenario !== 'withheld') {
        emit({ready:{workspaceAlias:project.alias,workPhase:'host',workId:null,clearRevision:null}});
        assert.deepEqual(await next(),{version,requestId,runAdmitted:true});
        assert.equal(changes,before,'the original control gate cannot change before Go');
        if (scenario !== 'early') emit({running:true});
        if (scenario === 'cross-binding') emit({browserResumeRequest:{ordinal:0,turn:'alreadyAi'}});
        else emit({browserHandoffRequest:scenario==='extra' ? {...order,tabId}
          : scenario==='wrong-order' ? {...order,turn:'keep'} : order});
      }
      const confirmed = ['new','keep','expired','seed'].includes(scenario);
      if (confirmed || scenario === 'lost') {
        assert.deepEqual(await next(),{version,requestId,browserHandoff:{order,control:'user'}});
        await assert.rejects(runtime.snapshot(project,{action:'snapshot',sessionId,tabId},context,{},config),{code:'BROWSER_USER_CONTROL_ACTIVE'},
          'the local handoff gate closes before the effect is announced');
        if (confirmed) emit({ok:true,value:{ok:true,workspace:project.alias,action:'handoff',status:'user_input_required'}});
      }
      if (scenario === 'cancel' || scenario === 'released-midflight') {
        await entered.promise;
        await assert.rejects(runtime.snapshot(project,{action:'snapshot',sessionId,tabId},context,{},config),{code:'BROWSER_USER_CONTROL_ACTIVE'});
        if (scenario === 'cancel') caller.abort();
        else {
          // This separate canonical Resume explicitly releases the inert
          // handoff. The obsolete Handoff owner must not republish it.
          assert.equal((await driveFixtureControl(runtime,'resume',{sessionId},context,'activeHandoff')).status,'ready');
          release.resolve();
        }
      }
      await new Promise(resolve => setImmediate(resolve));
      child.emit('close',confirmed ? 0 : 1);
      if (scenario === 'cancel') {
        await new Promise(resolve => setImmediate(resolve));
        assert.equal(settled,false,'cancellation drains the original driver turn');
      }
      if (scenario !== 'seed') release.resolve();
      return result;
    }

    let oldHandoff;
    if (phase === 'keep' || phase === 'expired') {
      const now = Date.now;
      if (phase === 'expired') Date.now = () => now() - 600_100;
      try { oldHandoff = (await handshake(launch('user_input'),'none','user_input','seed')).handoff; }
      finally { Date.now = now; }
      assert(oldHandoff?.active);
      settled = false;
    }
    const count = () => { starts++; };
    calls.on('owner',count);
    if (phase === 'wrong-work' || phase === 'wrong-tab') {
      const target = phase==='wrong-tab' ? 'tab_'+'x'.repeat(32) : tabId;
      await assert.rejects(runtime.handoff(project,{action:'handoff',sessionId,tabId:target,reason:'user_input'},
        callContext,config),{code:phase === 'wrong-work' ? 'BROWSER_SESSION_TASK_MISMATCH' : 'BROWSER_TAB_NOT_FOUND'});
      assert.deepEqual([starts,changes,descriptions],[0,0,1]);
    } else {
      shouldHold = phase === 'cancel' || phase === 'released-midflight';
      const desired = phase === 'new' ? undefined : phase==='keep' ? 'mfa' : 'user_input';
      const seeded = Number(Boolean(oldHandoff));
      const reply = await handshake(launch(desired),phase==='keep' ? 'active' : phase==='expired' ? 'expired' : 'none',
        desired ?? 'sign_in',phase);
      assert.equal(starts,phase === 'released-midflight' ? 2 : 1);
      if (['new','keep','expired'].includes(phase)) {
        assert.deepEqual([reply.ok,reply.sessionId,reply.tabId,reply.activeTabId,reply.status,reply.title],
          [true,sessionId,tabId,tabId,'user_input_required','inert tab']);
        assert.equal(reply.handoff.active,true);
        assert.equal(reply.handoff.reason,phase==='keep' ? 'user_input' : desired ?? 'sign_in');
        if (phase==='keep') assert.equal(reply.handoff,oldHandoff,'renewed user control keeps the original active deadline');
        if (phase==='expired') assert.notEqual(reply.handoff.expiresAt,oldHandoff.expiresAt);
        assert.equal(changes,seeded+1);
        assert.deepEqual(control.at(-1),['user',desired ?? 'sign_in']);
      } else {
        assert(reply instanceof Error);
        const attempted = ['driver-error','cancel','lost','released-midflight'].includes(phase);
        assert.equal(changes,Number(attempted));
        if (phase === 'driver-error') assert.equal(reply,failure);
        if (phase === 'cancel' || phase === 'lost')
          assert.deepEqual([reply.code,reply.retryable],['BROWSER_HANDOFF_OUTCOME_UNKNOWN',false]);
        if (phase === 'released-midflight') assert.equal(reply.code,'BROWSER_HANDOFF_SCOPE_CHANGED');
        if (attempted && phase !== 'released-midflight')
          await assert.rejects(runtime.snapshot(project,{action:'snapshot',sessionId,tabId},context,{},config),{code:'BROWSER_USER_CONTROL_ACTIVE'});
        else {
          const beforeWitness = starts;
          const observed = await readFixtureTabs(runtime,sessionId);
          assert.deepEqual([observed.sessionId,observed.activeTabId,observed.tabs[0]?.tabId,observed.tabs[0]?.title],
            [sessionId,tabId,tabId,'inert tab']);
          assert.equal(observed.handoff,null,'The independent Tabs observer must show unchanged AI ownership.');
          assert.equal(starts,beforeWitness + 1,'Only the independent selected Tabs observer may run.');
        }
      }
    }
    calls.off('owner',count);
    await runtime.shutdown();
  }


  // Count the bounded host UTF-16 prefix; never forward any private page fields.
  const {browserSnapshot} = await import(staged('browser/snapshotOwner.js'));
  const privateIdentity = {sessionId:'held-browser',tabId:'held-tab',activeTabId:'held-tab',profile:'ephemeral',handoff:null};
  const privateFrame = [{index:0,name:'inert-frame',url:'http://127.0.0.1:3000/frame'}];
  for (const phase of ['wrong-scope','early','foreign-key','wrong-detail','wrong-result','lost','failure',
    'tab-invalidated','cancel','split','layout','semantic']) {
    const owner = once(calls,'owner'), caller = new AbortController();
    const latch = Promise.withResolvers(), release = Promise.withResolvers();
    const fault = new Error('owned capture failed');
    const stale = Object.assign(new Error('the held page closed'),{code:'BROWSER_TAB_NOT_FOUND'});
    const detail = phase === 'layout' ? 'layout' : 'semantic';
    const prefix = phase === 'split' ? 'x'.repeat(65535) + '😀' : 'inert private markup';
    const args = {action:'snapshot',sessionId:privateIdentity.sessionId,tabId:privateIdentity.tabId,
      ...(phase === 'layout' ? {detail} : {}),timeoutMs:1250.5};
    let count = 0, invalid = false, settled = false;
    const check = () => { if (invalid) throw stale; };
    const pending = browserSnapshot(project,config,args,{...context,signal:caller.signal},() => ({
      check, identity:() => privateIdentity,
      async capture(timeoutMs,kind,maxUnits) {
        count++;
        assert.deepEqual([timeoutMs,kind,maxUnits],[1250,detail,65537]);
        if (phase === 'failure') throw fault;
        if (phase === 'cancel') { latch.resolve(); await release.promise; }
        return {detail:kind,snapshotPrefix:prefix,url:'http://127.0.0.1:3000/owned',title:'Owned fixture',frames:privateFrame};
      }
    })).catch(error => error).finally(() => { settled = true; });
    const [{child}] = await owner;
    const {version,requestId,request} = JSON.parse(child.stdin.read().toString());
    assert.deepEqual(request,{method:'tools/call',tool:'relai_browser',arguments:{
      action:'snapshot',workspace:project.alias,work_id:null,clearRevision:null,detail,timeoutMs:1250.5}});
    const emit = fields => child.stdout.write(JSON.stringify({version,requestId,...fields})+'\n');
    const next = async () => {
      if (!child.stdin.readableLength) await once(child.stdin,'readable');
      return JSON.parse(child.stdin.read().toString());
    };
    emit({ready:{workspaceAlias:phase === 'wrong-scope' ? 'other' : project.alias,
      workPhase:'host',workId:null,clearRevision:null}});
    if (phase !== 'wrong-scope') {
      assert.equal((await next()).runAdmitted,true);
      if (phase !== 'early') emit({running:true});
      emit({browserSnapshotRequest:{ordinal:0,detail:phase === 'wrong-detail' ? 'layout' : detail,timeoutMs:1250,maxUnits:65537,
        ...(phase === 'foreign-key' ? {tabId:privateIdentity.tabId} : {})}});
    }
    const captured = !['wrong-scope','early','foreign-key','wrong-detail'].includes(phase);
    const terminal = captured && !['lost','failure','cancel'].includes(phase);
    const truncated = phase === 'split', suffix = truncated ? '\n[truncated]' : '';
    const units = Math.min(65536,prefix.length);
    if (phase === 'cancel') {
      await latch.promise;
      caller.abort();
    } else if (captured && phase !== 'failure') {
      assert.deepEqual(await next(),{version,requestId,browserSnapshot:{ordinal:0,units:prefix.length}});
      if (phase === 'tab-invalidated') invalid = true;
      if (terminal) emit({ok:true,value:{ok:true,workspace:project.alias,action:'snapshot',detail,units,truncated,
        suffix:phase === 'wrong-result' ? 'unconfirmed' : suffix}});
    }
    await new Promise(resolve => setImmediate(resolve));
    child.emit('close',terminal ? 0 : 1);
    if (phase === 'cancel') {
      await new Promise(resolve => setImmediate(resolve));
      assert.equal(settled,false,'Cancellation must not allow an outstanding fixture capture to disclose late data.');
      release.resolve();
    }
    const reply = await pending;
    assert.equal(count,Number(captured));
    if (['split','layout','semantic'].includes(phase)) {
      assert.deepEqual(reply,{ok:true,workspace:project.alias,action:'snapshot',...privateIdentity,
        detail,snapshot:prefix.slice(0,units) + suffix,truncated,url:'http://127.0.0.1:3000/owned',
        title:'Owned fixture',frames:privateFrame});
      if (truncated) {
        assert.equal(reply.snapshot.charCodeAt(65535),0xd83d);
        assert(JSON.stringify(reply).includes('\\ud83d'));
      }
    } else {
      assert(reply instanceof Error,phase);
      if (phase === 'failure') assert.equal(reply,fault);
      if (phase === 'tab-invalidated') assert.equal(reply,stale);
      assert(!Object.hasOwn(reply,'snapshot') && !Object.hasOwn(reply,'url') && !Object.hasOwn(reply,'frames'));
    }
  }

  // A real registry-controlled handoff over an inert driver. Work release,
  // expiry, parallel re-handoff and owner loss never synthesize consent.
  for (const phase of ['done','already-ai','released-handoff','released-idle','expired','wrong-work',
    'early','before-go','closed-tab','extra','cross-binding','wrong-turn','owner-unavailable','lost-ack','cancel','new-handoff','driver-error']) {
    let starts = 0, changes = 0, used = 0, settled = false, dropTab;
    const hold = Promise.withResolvers(), release = Promise.withResolvers(), caller = new AbortController();
    const failure = new Error('inert control change failed');
    const driver = {
      browserProduct:'inert',recordsPersistentSites:true,onDisconnected() {},async close() {},
      async createPage() { return {
        onClosed(callback) { dropTab = callback; },onCrashed() {},async close() {},
        async describe() { return {url:'about:blank',title:''}; },
        async interact(args) { used++; return {url:'about:blank',title:'',interaction:args.interaction,target:args.target}; }
      }; },
      async setControl(who) {
        if (who === 'user') return;
        assert.equal(who,'ai'); changes++;
        if (phase === 'driver-error') throw failure;
        if (phase === 'cancel' || phase === 'new-handoff') { hold.resolve(); await release.promise; }
      }
    };
    const runtime = createBrowserRuntime({launch:async () => driver,
      getProfileConfig:() => ({stateDir:process.env.HOME})});
    const isReleased = phase.startsWith('released-');
    const startedContext = phase === 'wrong-work' || isReleased ? {...context,taskId:'work_record'} : context;
    const {sessionId,tabId} = await startFixtureBrowser(runtime,startedContext,() => assert.deepEqual([starts,changes,used],[0,0,0]),
      isReleased ? 'persistent' : 'ephemeral');
    const realNow = Date.now;
    if (!['already-ai','released-idle'].includes(phase)) {
      if (phase==='expired' || phase==='released-handoff') Date.now = () => realNow() - 600_100;
      try { await driveFixtureControl(runtime,'handoff',{sessionId,reason:'user_input'},startedContext,'create'); }
      finally { Date.now = realNow; }
      await assert.rejects(runtime.interact(project,{sessionId},startedContext),{code:'BROWSER_USER_CONTROL_ACTIVE'});
    }
    if (isReleased) await runtime.stopSessionsForTask('work_record');
    const args = {action:'resume',sessionId};
    const operationContext = {...context,signal:caller.signal,
      ...(phase === 'wrong-work' ? {taskId:'other_work'} : {})};
    const count = () => { starts++; };
    calls.on('owner',count);
    if (phase === 'wrong-work') {
      await assert.rejects(runtime.resume(project,args,operationContext,config), {code:'BROWSER_SESSION_TASK_MISMATCH'});
      assert.deepEqual([starts,changes,used],[0,0,0]);
      calls.off('owner',count);
      await runtime.shutdown();
      continue;
    }
    const owner = once(calls,'owner');
    const result = runtime.resume(project,args,operationContext,config)
      .catch(error => error).finally(() => { settled = true; });
    const [{child}] = await Promise.race([owner,result.then(value => { throw value; })]);
    const {version,requestId,request} = JSON.parse(child.stdin.read().toString());
    const facts = {released:isReleased,handoff:!['already-ai','released-idle'].includes(phase),expired:phase==='expired'};
    assert.deepEqual(request,{method:'tools/call',tool:'relai_browser',arguments:{
      action:'resume',workspace:project.alias,work_id:null,clearRevision:null,...facts}});
    const emit = fields => child.stdout.write(JSON.stringify({version,requestId,...fields})+'\n');
    const next = async () => {
      if (!child.stdin.readableLength) await once(child.stdin,'readable');
      return JSON.parse(child.stdin.read().toString());
    };
    const phaseCode = phase === 'expired' ? 'BROWSER_HANDOFF_EXPIRED'
      : phase === 'released-idle' ? 'BROWSER_SESSION_REQUIRES_START' : null;
    const turn = phase === 'already-ai' ? 'alreadyAi' : phase === 'released-handoff' ? 'releasedHandoff' : 'activeHandoff';
    if (phase === 'before-go') {
      emit({browserResumeRequest:{ordinal:0,turn}});
    } else if (phase !== 'owner-unavailable') {
      emit({ready:{workspaceAlias:project.alias,workPhase:'host',workId:null,clearRevision:null}});
      assert.deepEqual(await next(),{version,requestId,runAdmitted:true});
      assert.equal(changes,0,'no physical control change before Go');
      if (phaseCode) emit({ok:false,errorCode:phaseCode});
      else {
        if (phase !== 'early') emit({running:true});
        if (phase === 'closed-tab') dropTab();
        if (phase === 'cross-binding') emit({browserStatusRequest:{ordinal:0}});
        else emit({browserResumeRequest:phase==='extra' ? {ordinal:0,turn,sessionId}
          : {ordinal:0,turn:phase==='wrong-turn' ? 'releasedHandoff' : turn}});
      }
    }
    const success = ['done','already-ai','released-handoff'].includes(phase);
    if (success || phase === 'lost-ack') {
      assert.deepEqual(await next(),{version,requestId,browserResume:{ordinal:0,turn,control:'ai'}});
      if (phase !== 'already-ai' && !isReleased) {
        await assert.rejects(runtime.interact(project,{sessionId},context),{code:'BROWSER_USER_CONTROL_ACTIVE'},
          'partial native acknowledgment must not clear the authoritative user handoff');
      }
      if (success) emit({ok:true,value:{ok:true,workspace:project.alias,action:'resume',status:'ready'}});
    } else if (phase === 'cancel' || phase === 'new-handoff') {
      await hold.promise;
      if (phase === 'cancel') caller.abort();
      else await driveFixtureControl(runtime,'handoff',{sessionId,reason:'user_input'},context,'keep');
    }
    // A newer explicit handoff should be caught by the original
    // registry turn first; do not inject an independent child loss until
    // that deterministic revalidation has rejected the stale resume.
    if (phase === 'new-handoff') {
      assert.equal(settled,false);
      release.resolve();
    }
    await new Promise(resolve => setImmediate(resolve));
    child.emit('close',success || phaseCode ? 0 : 1);
    if (phase === 'cancel') {
      await new Promise(resolve => setImmediate(resolve));
      assert.equal(settled,false,'selected Resume drains the original pending control operation');
    }
    release.resolve();
    const reply = await result;
    calls.off('owner',count);
    assert.equal(starts,phase === 'new-handoff' ? 2 : 1);
    if (success) {
      assert.deepEqual(reply,{ok:true,workspace:project.alias,action:'resume',status:'ready',
        sessionId,activeTabId:tabId,profile:isReleased ? 'persistent' : 'ephemeral',handoff:null});
      assert.equal(changes,1);
      if (isReleased) await assert.rejects(runtime.interact(project,{sessionId},context),
        {code:'BROWSER_SESSION_REQUIRES_START'},'released handoff does not reacquire a Work lease');
      else { await performFixtureWait(runtime,sessionId); assert.equal(used,1); }
    } else {
      assert(reply instanceof Error);
      const attempted = ['driver-error','cancel','lost-ack','new-handoff'].includes(phase);
      assert.equal(changes,Number(attempted));
      if (phaseCode) assert.equal(reply.code,phaseCode);
      if (phase === 'driver-error') assert.equal(reply,failure);
      if (['cancel','lost-ack'].includes(phase))
        assert.deepEqual([reply.code,reply.retryable],['BROWSER_RESUME_OUTCOME_UNKNOWN',false]);
      if (phase === 'new-handoff') assert.equal(reply.code,'BROWSER_RESUME_SCOPE_CHANGED');
      if (!isReleased) await assert.rejects(runtime.interact(project,{sessionId},context),{code:'BROWSER_USER_CONTROL_ACTIVE'});
    }
    await runtime.shutdown();
  }

  // A public readiness observation may reach only its fixed indexed-query
  // callback, never a caller-supplied root, command, level or language server.
  const {inspectReadiness} = await import(staged('repository/intelligence/publicReadiness.js'));
  for (const phase of ['before','wrong-scope','extra','ordinal','duplicate','bad-mask',
    'lost','failed','stale','cancel','done']) {
    let observed = 0, launches = 0;
    const caller = new AbortController(), latch = Promise.withResolvers();
    const count = () => { launches++; };
    calls.on('owner',count);
    const owner = once(calls,'owner');
    const label = 'npm:' + 'm'.repeat(8186) + 'lint\ud800';
    const command = 'npm run ' + label.slice(4);
    const source = {ok:true,workspace:project.alias,action:'diagnostics',index:{generation:4,cacheHit:false},
      facts:{languages:[['javascript',2]],commands:[[label,command],['npm:build','npm run build']],
        discoveryWarnings:['warning'],validationCommands:{quick:['quick'],standard:[],release:['release']}},
      languageServers:[{provider:'ts',status:'idle'}]};
    const pending = inspectReadiness(project,config,{action:'diagnostics',maxFiles:3.25,refresh:true},
      {...context,signal:caller.signal}, async signal => {
        observed++;
        if (phase === 'failed') throw Object.assign(new Error('retained failure'),{code:'QUERY_SOURCE_CHANGED'});
        if (phase === 'cancel') {
          latch.resolve();
          await once(signal,'abort');
          signal.throwIfAborted();
        }
        return source;
      }).catch(error => error);
    const [{child}] = await owner;
    const {version,requestId,request} = JSON.parse(child.stdin.read().toString());
    assert.deepEqual(request,{method:'tools/call',tool:'relai_inspect',arguments:{
      workspace:project.alias,work_id:null,clearRevision:null,action:'diagnostics',rootIdentity:scope.rootIdentity,
      maxFiles:3.25,refresh:true}});
    const emit = fields => child.stdout.write(JSON.stringify({version,requestId,...fields})+'\n');
    const next = async () => {
      if (!child.stdin.readableLength) await once(child.stdin,'readable');
      const buf = child.stdin.read();
      assert(buf.length<=24*1024);
      return JSON.parse(buf.toString());
    };
    const ask = (ordinal,selected=[],extra={}) => emit({readinessRequest:{ordinal,selected,...extra}});
    emit({ready:{workspaceAlias:phase === 'wrong-scope' ? 'other' : project.alias,workPhase:'host',workId:null,clearRevision:null}});
    if (phase !== 'wrong-scope') {
      assert.equal((await next()).runAdmitted,true);
      assert.equal(observed,0);
      if (phase !== 'before') emit({running:true});
      ask(phase === 'ordinal' ? 5 : 0,[],phase === 'extra' ? {command:'never',path:'/'} : {});
    }
    const touched = !['before','wrong-scope','extra','ordinal'].includes(phase);
    const terminal = ['done','failed','stale'].includes(phase);
    if (phase === 'cancel') {
      await latch.promise;
      caller.abort();
    } else if (touched) {
      const header = (await next()).readiness;
      if (phase === 'failed') {
        assert.deepEqual(header,{ordinal:0,observation:{kind:'failed'}});
        emit({ok:true,value:{ok:false,workspace:project.alias,failed:true}});
      } else {
        assert.deepEqual(header,{ordinal:0,observation:{kind:'facts',generation:4,languages:[['javascript',2]],
          commandCount:2,warningCount:1,checkCounts:[1,0,1],serverCount:1}});
        if (phase === 'duplicate') ask(0);
        else if (phase === 'bad-mask') ask(1,[true]);
        else if (terminal) {
          const pieces = [];
          let selected = [], ordinal = 1;
          for (let index=0;index<4;index++) {
            ask(ordinal,selected);
            const reply = (await next()).readiness;
            assert.equal(reply.ordinal,ordinal++);
            const part = reply.observation;
            if (part.kind === 'sealed') {
              assert.equal(index,3);
              break;
            }
            assert.equal(part.kind,'labels');
            assert.equal(part.splitLast,index < 2);
            pieces.push(...part.parts.map(b => Buffer.from(b,'base64').toString('utf16le')));
            selected = part.splitLast ? [] : [true,false];
          }
          assert.equal(pieces.slice(0,-1).join(''),label + ' ' + command);
          assert.equal(pieces.at(-1),'npm:build npm run build');
          emit({ok:true,value:{ok:true,workspace:project.alias,action:'diagnostics',
            index:phase === 'stale' ? 5 : 4,languages:{javascript:2},diagnosticCommands:1,
            discoveryWarnings:1,validationCommands:{quick:1,standard:0,release:1},
            languageServers:1,diagnosticsExecuted:false,next:'native next',intelligence:{
              mode:'native',primary:'relai-native',supporting:[],authority:'repository-structural',fallbackUsed:false}}});
        }
      }
    }
    await new Promise(resolve=>setImmediate(resolve));
    child.emit('close',terminal ? 0 : 1);
    const result = await pending;
    calls.off('owner',count);
    assert.equal(launches,1);
    assert.equal(observed,Number(touched));
    if (phase === 'done') {
      assert.deepEqual(result,{ok:true,workspace:project.alias,action:'diagnostics',
        index:source.index,languages:{javascript:2},diagnosticCommands:[{key:label,command}],
        discoveryWarnings:source.facts.discoveryWarnings,validationCommands:source.facts.validationCommands,
        languageServers:source.languageServers,diagnosticsExecuted:false,next:'native next',intelligence:{
          mode:'native',primary:'relai-native',supporting:[],authority:'repository-structural',fallbackUsed:false}});
    } else {
      assert(result instanceof Error,'bad readiness scope or owner cannot produce a public result');
      if (phase === 'failed') assert.equal(result.code,'QUERY_SOURCE_CHANGED');
    }
  }

  // Query authorization and ordinal binding must hold even if a peer
  // asks for a different name/window, changes generation or vanishes.
  const {inspectSymbol} = await import(staged('repository/intelligence/publicSymbol.js'));
  for (const phase of ['before','alter','limit','extra','duplicate','failed','lost','cancel','slot','stale','private','done']) {
    const caller = new AbortController(), latch = Promise.withResolvers();
    let observations = 0;
    const owner = once(calls,'owner');
    const item = {path:'src/display.js',line:1,column:5,text:'private display row'};
    const pending = inspectSymbol(project,config,{action:'symbol',symbol:' Obj.$name ',maxResults:3.5},
      {...context,signal:caller.signal},async (query,signal) => {
        observations++;
        assert.deepEqual(query,{symbol:'Obj.$name',simple:'$name',limit:3,maxFiles:undefined,refresh:undefined});
        if (phase === 'failed') throw Object.assign(new Error('index changed'),{code:'QUERY_SOURCE_CHANGED'});
        if (phase === 'cancel') {
          latch.resolve();
          await once(signal,'abort');
          signal.throwIfAborted();
        }
        return [{ok:true,action:'symbol',workspace:project.alias,index:{generation:4},
          definitions:[item],definitionCount:1,references:[],referenceCount:0,callCount:0}];
      }).catch(error => error);
    const [{child}] = await owner;
    const {version,requestId,request} = JSON.parse(child.stdin.read().toString());
    assert.equal(request.arguments.action,'symbol');
    assert.equal(String.fromCharCode(...request.arguments.symbol),' Obj.$name ');
    assert.deepEqual(request.arguments.secondaryIdentities,[]);
    const emit = fields => child.stdout.write(JSON.stringify({version,requestId,...fields})+'\n');
    const next = async () => {
      if (!child.stdin.readableLength) await once(child.stdin,'readable');
      return JSON.parse(child.stdin.read().toString());
    };
    const ask = (ordinal,extra={}) => emit({readinessRequest:{ordinal,symbol:'Obj.$name',simple:'$name',limit:3,...extra}});
    emit({ready:{workspaceAlias:project.alias,workPhase:'host',workId:null,clearRevision:null}});
    assert.equal((await next()).runAdmitted,true);
    assert.equal(observations,0);
    if (phase !== 'before') emit({running:true});
    ask(0,phase === 'alter' ? {simple:'other'} : phase === 'limit' ? {limit:4} : phase === 'extra' ? {path:'/'} : {});
    const touched = !['before','alter','extra','limit'].includes(phase);
    const terminal = ['done','failed','stale','slot','private'].includes(phase);
    if (phase === 'cancel') {
      await latch.promise;
      caller.abort();
    } else if (touched) {
      const page = (await next()).readiness;
      if (phase === 'failed') {
        assert.deepEqual(page,{ordinal:0,observation:{kind:'failed'}});
        emit({ok:true,value:{ok:false,workspace:project.alias,failed:true}});
      } else {
        assert.deepEqual(page,{ordinal:0,observation:{kind:'source',generation:4,
          definitions:[0],definitionCount:1,references:[],referenceCount:0,callCount:0}});
        if (phase === 'duplicate') ask(0);
        if (terminal) {
          ask(1);
          assert.deepEqual((await next()).readiness,{ordinal:1,observation:{kind:'sealed'}});
          emit({ok:true,value:{ok:true,workspace:project.alias,action:'symbol',index:[phase === 'stale' ? 5 : 4],
            symbol:'Obj.$name',definitions:[[0,phase === 'slot' ? 1 : 0]],references:[],definitionCount:1,
            referenceCount:0,callCount:0,truncated:false,next:'native next',intelligence:{mode:'native',
              primary:'relai-native',supporting:[],authority:'repository-structural',fallbackUsed:false,
              ...(phase === 'private' ? {rootIdentity:['1','2']} : {})}}});
        }
      }
    }
    await new Promise(resolve => setImmediate(resolve));
    child.emit('close',terminal ? 0 : 1);
    const result = await pending;
    assert.equal(observations,Number(touched));
    if (phase === 'done') {
      assert.deepEqual(result.definitions,[item]);
      assert.equal(result.symbol,'Obj.$name');
      assert.equal(result.next,'native next');
    } else {
      assert(result instanceof Error,'invalid query, result or owner must not return source rows');
      if (phase === 'failed') assert.equal(result.code,'QUERY_SOURCE_CHANGED');
    }
  }

  // An Architecture turn carries only current-generation ordinals. The
  // child cannot retarget a source, request a path, or select an unseen row.
  const {inspectArchitecture} = await import(staged('repository/intelligence/publicArchitecture.js'));
  for (const phase of ['before','retarget','extra','limit','offset','failed','cancel','lost','private','stale','slot','done']) {
    const owner = once(calls,'owner'), caller = new AbortController(), latch = Promise.withResolvers();
    let observed = 0;
    const row = {id:901,path:'private-path.js',language:'javascript',test:false,explicit:false,
      incoming:0,outgoing:0,routeCount:0,symbolCount:1,testLinks:0};
    const pending = inspectArchitecture(project,config,{action:'architecture',maxResults:3.5},
      {...context,signal:caller.signal},async (query,signal) => {
        observed++;
        assert.deepEqual(query,{maxResults:3,maxFiles:undefined,refresh:undefined});
        if (phase === 'failed') throw Object.assign(new Error('index changed'),{code:'QUERY_SOURCE_CHANGED'});
        if (phase === 'cancel') {
          latch.resolve();
          await once(signal,'abort');
          signal.throwIfAborted();
        }
        return [{source:1,result:{ok:true,workspace:project.alias,action:'architecture',index:{generation:9},
          graph:{files:[row],edges:[],totalFileCount:1,edgeTruncated:false},crossWorkspace:{relationshipCount:0}}}];
      }).catch(error => error);
    const [{child}] = await owner;
    const {version,requestId,request} = JSON.parse(child.stdin.read().toString());
    assert.equal(request.arguments.action,'architecture');
    assert.deepEqual(request.arguments.secondaryIdentities,[]);
    const emit = fields => child.stdout.write(JSON.stringify({version,requestId,...fields})+'\n');
    const next = async () => {
      if (!child.stdin.readableLength) await once(child.stdin,'readable');
      return JSON.parse(child.stdin.read().toString());
    };
    emit({ready:{workspaceAlias:project.alias,workPhase:'host',workId:null,clearRevision:null}});
    assert.equal((await next()).runAdmitted,true);
    assert.equal(observed,0);
    if (phase !== 'before') emit({running:true});
    emit({readinessRequest:{ordinal:0,kind:'begin',source:phase === 'retarget'?1:0,
      limit:phase === 'limit'?4:3,...(phase === 'extra'?{path:'/'}:{})}});
    const touched = !['before','retarget','extra','limit'].includes(phase);
    const terminal = ['failed','done','private','stale','slot'].includes(phase);
    if (phase === 'cancel') {
      await latch.promise;
      caller.abort();
    } else if (touched) {
      const {observation:page} = (await next()).readiness;
      if (phase === 'failed') {
        assert.deepEqual(page,{kind:'failed'});
        emit({ok:true,value:{ok:false,workspace:project.alias,failed:true}});
      } else {
        assert.deepEqual(page,{kind:'graph',generation:9,nodes:1,total:1,edges:0,truncated:false});
        emit({readinessRequest:{ordinal:1,kind:'files',source:0,offset:phase === 'offset'?1:0}});
        if (terminal) {
          const files = (await next()).readiness;
          assert.equal(files.observation.rows.length,1);
          assert(!JSON.stringify(files).includes(row.path));
          assert(!JSON.stringify(files).includes('901'));
          emit({readinessRequest:{ordinal:2,kind:'labels',source:0,offset:0,labels:[0]}});
          assert.deepEqual((await next()).readiness,{ordinal:2,observation:{kind:'names',classes:[]}});
          emit({readinessRequest:{ordinal:3,kind:'seal'}});
          assert.deepEqual((await next()).readiness,{ordinal:3,observation:{kind:'sealed'}});
          emit({ok:true,value:{ok:true,workspace:project.alias,action:'architecture',index:[phase === 'stale'?8:9],
            architecture:{strategy:'bounded-file-graph',totalFileCount:1,analyzedFileCount:1,analyzedEdgeCount:0,
              maxNodes:5000,maxEdges:20000,truncated:false},
            summary:{files:1,analyzedFiles:1,edges:0,modules:1,entryPoints:1,communities:0,cycles:0,hotspots:0},
            modules:[],layers:[],cycles:[],communities:[],relationshipTypes:{},hotspots:[],truncated:false,next:'native next',
            entryPoints:[{source:0,slot:phase === 'slot'?1:0,score:3,incoming:0,outgoing:0,reasons:['repository-root']}],
            intelligence:{mode:'native',primary:'relai-native',supporting:[],authority:'repository-structural',fallbackUsed:false,
              ...(phase === 'private'?{rootIdentity:['1','2']}:{})}}});
        }
      }
    }
    await new Promise(resolve=>setImmediate(resolve));
    child.emit('close',terminal?0:1);
    const result = await pending;
    assert.equal(observed,Number(touched));
    if (phase === 'done') {
      assert.equal(result.entryPoints[0].path,row.path);
      assert.equal(result.architecture.crossWorkspace.relationshipCount,0);
    } else {
      assert(result instanceof Error,'unowned, unsealed or stale graph cannot become public');
      if (phase === 'failed') assert.equal(result.code,'QUERY_SOURCE_CHANGED');
    }
  }

  // The provider only sees the public anchor after Go. Its display payload
  // must never cross the owner pipe or outlive a denied or cancelled turn.
  const {inspectHover} = await import(staged('repository/intelligence/publicHover.js'));
  const {inspectDefinition} = await import(staged('repository/intelligence/publicDefinition.js'));
  const {inspectImplementation} = await import(staged('repository/intelligence/publicImplementation.js'));
  const hoverPhases = ['before','ordinal','extra','slot','duplicate','lost','cancel','failed','private','done'];
  const vectorPhases = ['empty','cardinality','native-count','other-action','done'];
  for (const [locate,action,phase] of [...hoverPhases.map(phase => [inspectHover,'hover',phase]),
    ...vectorPhases.map(phase => [inspectDefinition,'definition',phase]),
    ...vectorPhases.map(phase => [inspectImplementation,'implementation',phase])]) {
    const caller = new AbortController(), latch = Promise.withResolvers();
    const owner = once(calls,'owner');
    const position = {path:'src/fixture.ts',line:2,column:8};
    const hover = {text:'private provider observation'};
    const row = {path:'src/private-provider-file.ts',line:1,column:4};
    const locations = phase === 'empty' ? [] : [row,row];
    const vector = action !== 'hover';
    let observations = 0;
    const pending = locate(project,config,{action,...position},{...context,signal:caller.signal},{
      options:{},async observe(actual,signal) {
        observations++;
        assert.deepEqual(actual,position);
        if (phase === 'failed') throw Object.assign(new Error('provider changed'),{code:'PROVIDER_CHANGED'});
        if (phase === 'cancel') {
          latch.resolve();
          await once(signal,'abort');
          signal.throwIfAborted();
        }
        return {available:true,provider:'typescript-native',result:vector ? locations : hover,status:{state:'ready'}};
      }
    }).catch(error => error);
    const [{child}] = await owner;
    const {version,requestId,request} = JSON.parse(child.stdin.read().toString());
    assert.equal(request.arguments.action,action);
    assert.equal(request.arguments.location,true);
    assert(!JSON.stringify(request).includes(position.path));
    const emit = fields => child.stdout.write(JSON.stringify({version,requestId,...fields})+'\n');
    const next = async () => {
      if (!child.stdin.readableLength) await once(child.stdin,'readable');
      return JSON.parse(child.stdin.read().toString());
    };
    const ask = () => emit({readinessRequest:{ordinal:phase === 'ordinal' ? 1 : 0,
      anchor:'explicit',slot:phase === 'slot' ? [0,0] : null,...(phase === 'extra' ? {path:'/'} : {})}});
    emit({ready:{workspaceAlias:project.alias,workPhase:'host',workId:null,clearRevision:null}});
    assert.equal((await next()).runAdmitted,true);
    assert.equal(observations,0);
    if (phase !== 'before') emit({running:true});
    ask();
    const touched = !['before','ordinal','extra','slot'].includes(phase);
    const terminal = vector || ['done','private','failed'].includes(phase);
    if (phase === 'cancel') {
      await latch.promise;
      caller.abort();
    } else if (touched) {
      const page = (await next()).readiness;
      if (phase === 'failed') {
        assert.deepEqual(page,{ordinal:0,observation:{kind:'failed'}});
        emit({ok:true,value:{ok:false,workspace:project.alias,providerFailed:true}});
      } else {
        assert.deepEqual(page,{ordinal:0,observation:{kind:'provider',available:true,
          provider:'typescript-native',status:true,detail:false,...(vector ? {locations:locations.length} : {})}});
        if (phase === 'duplicate') ask();
        const count = phase === 'cardinality' ? 1 : locations.length;
        const selection = action === 'implementation' ? {implementationCount:count,
          ...(phase === 'native-count' ? {nativeDefinitions:1} : {})}
          : action === 'definition' ? {definitionCount:count,nativeDefinitions:phase === 'native-count' ? 1 : 0}
            : {hover:true,definitions:0};
        if (terminal) emit({ok:true,value:{ok:true,workspace:project.alias,indexResult:null,result:{
          ok:true,action:phase === 'other-action' ? 'hover' : action,workspace:project.alias,...selection,intelligence:{
            mode:'hybrid',primary:'typescript-native',authority:'language-server',supporting:[],
            fallbackUsed:false,providerStatus:true,...(phase === 'private' ? {rootIdentity:['1','2']} : {})}}}});
      }
    }
    await new Promise(resolve => setImmediate(resolve));
    child.emit('close',terminal ? 0 : 1);
    const result = await pending;
    assert.equal(observations,Number(touched));
    if (phase === 'done' || phase === 'empty') {
      if (action === 'implementation') {
        assert.deepEqual(result.implementations,locations);
        assert.equal(result.implementationCount,locations.length);
        assert(!Object.hasOwn(result,'nativeDefinitions'));
      } else if (action === 'definition') {
        assert.deepEqual(result.definitions,locations);
        assert.equal(result.definitionCount,locations.length);
        assert.deepEqual(result.nativeDefinitions,[]);
      } else assert.deepEqual(result.hover,hover);
      assert.deepEqual(result.intelligence.providerStatus,{state:'ready'});
    } else {
      assert(result instanceof Error,'denied provider request or lost owner cannot publish provider data');
      if (phase === 'failed') assert.equal(result.code,'PROVIDER_CHANGED');
    }
  }

  // This is a private-pipe unit guard, not installed evidence. The only
  // network destination is this test's loopback listener. A lost owner,
  // wrong ordinal or extra URL cannot initiate or repeat a network effect.
  const {createServer} = await import('node:http');
  const {writeFileSync} = await import('node:fs');
  const {relaiHttpProbe} = await import(staged('bridge/httpProbe.js'));
  const fixture = createServer();
  fixture.listen(0,'127.0.0.1');
  await once(fixture,'listening');
  const port = fixture.address().port;
  process.env.REL_AI_MCP_STATE_DIR = project.path;
  writeFileSync(project.path + '/connection.json',JSON.stringify({host:'127.0.0.1',port}),{flag:'wx',mode:0o600});
  try {
    for (const scenario of ['no-go','extra-url','wrong-ordinal','new-timeout','lost','timeout','repeat']) {
      let visits = 0;
      const fetched = Promise.withResolvers();
      const visit = (request,response) => {
        visits++;
        assert.equal(request.method,'GET');
        assert.equal(request.url,'/fixture?row=private');
        assert.equal(request.headers.authorization,undefined);
        assert.equal(request.headers.cookie,undefined);
        fetched.resolve();
        if (scenario === 'repeat') response.writeHead(200,{connection:'close'}).end('ok');
      };
      fixture.on('request',visit);
      const owner = once(calls,'owner');
      const result = relaiHttpProbe(project,config,{route:'/fixture?row=private',timeoutMs:1000},context)
        .catch(error => error);
      const [{child}] = await owner;
      const {version,requestId,request} = JSON.parse(child.stdin.read().toString());
      assert.equal(request.arguments.action,'http');
      assert.doesNotMatch(JSON.stringify(request),/row=private|127\.0\.0\.1|http:\/\//);
      const emit = fields => child.stdout.write(JSON.stringify({version,requestId,...fields})+'\n');
      const next = async () => {
        if (!child.stdin.readableLength) await once(child.stdin,'readable');
        return JSON.parse(child.stdin.read().toString());
      };
      const ask = (phase,ordinal,extra = {}) => emit({httpProbeRequest:{phase,ordinal,hop:0,timeoutMs:1000,...extra}});
      emit({ready:{workspaceAlias:project.alias,workPhase:'host',workId:null,clearRevision:null}});
      assert.equal((await next()).runAdmitted,true);
      if (scenario !== 'no-go') emit({running:true});
      ask('target',0);
      if (scenario !== 'no-go') {
        assert.equal((await next()).httpProbe.observation.same,true);
        ask('get',scenario === 'wrong-ordinal' ? 9 : 1,scenario === 'extra-url'
          ? {url:'http://127.0.0.1:' + port + '/other'} : scenario === 'new-timeout' ? {timeoutMs:2000} : {});
      }
      if (['lost','timeout','repeat'].includes(scenario)) await fetched.promise;
      if (scenario === 'repeat') {
        assert.equal((await next()).httpProbe.observation.status,200);
        ask('get',2);
      }
      if (scenario === 'timeout') {
        assert.equal((await next()).httpProbe.observation.kind,'failed');
        emit({ok:true,value:{ok:false,workspace:project.alias,hop:0,reachable:false,error:'transport'}});
      }
      await new Promise(resolve=>setImmediate(resolve));
      child.emit('close',scenario === 'timeout' ? 0 : 1);
      const reply = await result;
      if (scenario === 'timeout') {
        assert.equal(reply.reachable,false);
        assert.match(reply.error,/aborted/i);
      } else assert(reply instanceof Error,'invalid HTTP ownership must refuse');
      fixture.off('request',visit);
      assert.equal(visits,Number(['lost','timeout','repeat'].includes(scenario)));
    }
  } finally {
    const closed = once(fixture,'close');
    fixture.close();
    fixture.closeAllConnections();
    await closed;
    delete process.env.REL_AI_MCP_STATE_DIR;
  }

  const terminations = [];
  for (const phase of ['before','during','cancel','timeout','success','wrong','missing','after']) {
    const during = phase !== 'before', byCaller = !['before','during'].includes(phase);
    const caller = new AbortController();
    const requested = {...context,signal:caller.signal,deadlineAtMs:Date.now()+90000};
    const state = {cancelled:byCaller && phase !== 'timeout' && phase !== 'after',timedOut:phase === 'timeout'};
    const events = [];
    const started = Promise.withResolvers(), release = Promise.withResolvers();
    let pending, requestOptions;
    const commands = ['pwd','ls'];
    const host = {
      inputs() { events.push('inputs'); return {explicit:true,candidates:commands}; },
      async plan(plan,signal) {
        events.push('plan');
        assert.deepEqual(plan,{positions:[0,1],stopOnFailure:true});
        pending = runDiagnosticPlan(project,config,{timeoutMs:86400000,_transportMaxOutputBytes:4096},
          {...requested,signal},commands,true,async (name,options) => {
            events.push(name);
            requestOptions = options;
            const aborted = () => events.push('abort');
            options.signal.addEventListener('abort',aborted,{once:true});
            started.resolve();
            await release.promise;
            options.signal.removeEventListener('abort',aborted);
            events.push('reaped');
            return {exitCode:-1,executed:true,terminationConfirmed:true,...(byCaller ? state : {cancelled:true})};
          });
        const outcome = await pending;
        if (!byCaller) return [];
        assert.equal(outcome.signal.reason,caller.signal.reason);
        assert.deepEqual(outcome.results.map(row=>[row.command,row.cancelled,row.timedOut]),
          [['pwd',state.cancelled,state.timedOut]]);
        return [{count:1,...state},{index:0,ok:false,...state,stdout:'',stderr:''}];
      },
      rows() { events.push('rows'); },
      finish(value) { events.push('finish'); return value; },
      async drain() { await pending; events.push('drained'); }
    };
    const owner = once(calls,'owner');
    const result = invokeInstalledDiagnostics(config,scope,requested,host).finally(()=>events.push('settled'));
    const settled = byCaller ? result.catch(error=>error.code)
      : assert.rejects(result,{code:'NATIVE_ACTION_UNAVAILABLE',retryable:false});
    const [{child,args,options}] = await owner;
    assert.deepEqual(args,['--installed-mcp-action','stdio']);
    assert.equal(options.timeout,0);
    const {version,requestId} = JSON.parse(child.stdin.read().toString());
    const reply = fields => child.stdout.write(JSON.stringify({version,requestId,...fields})+'\n');
    reply({ready:{workspaceAlias:project.alias,workPhase:'host',workId:null,clearRevision:null}});
    await new Promise(resolve=>setImmediate(resolve));
    assert.deepEqual(JSON.parse(child.stdin.read().toString()),{version,requestId,runAdmitted:true});
    reply({running:true});
    assert.deepEqual(JSON.parse(child.stdin.read().toString()).diagnostics.candidates,commands);
    if (during) {
      reply({diagnosticPlan:{positions:[0,1],stopOnFailure:true}});
      await started.promise;
      assert.equal(requestOptions.maxOutputBytes,4096);
      assert(requestOptions.timeout > 60000 && requestOptions.timeout <= 90000);
    }
    if (phase === 'after') release.resolve();
    else if (byCaller) caller.abort(new DOMException(phase,state.timedOut ? 'TimeoutError' : 'AbortError'));
    else child.emit('close',1);
    if (during && phase !== 'after') {
      await new Promise(resolve=>setImmediate(resolve));
      assert.deepEqual(events,['inputs','plan','pwd','abort']);
      assert(requestOptions.signal.aborted);
      if (byCaller) assert.equal(requestOptions.signal.reason,caller.signal.reason);
      release.resolve();
    }
    if (byCaller) {
      await new Promise(resolve=>setImmediate(resolve));
      assert.equal(options.signal.aborted,false,'coordinator killed before reporting drain');
      const written = (await Array.fromAsync(child.stdin)).join('');
      assert.deepEqual(written.trim().split('\n').map(line=>JSON.parse(line).diagnostics),
        [{count:1,...state},{index:0,ok:false,...state,stdout:'',stderr:''}]);
      if (phase === 'after') {
        caller.abort();
        assert(options.signal.aborted,'coordinator cancellation was not restored after the plan');
        child.emit('close',1);
        assert.equal(await settled,'NATIVE_ACTION_CANCELLED');
        assert.deepEqual(events,['inputs','plan','pwd','reaped','drained','settled']);
        continue;
      }
      reply({diagnosticRows:{ordinal:0,index:0,count:0,rows:[]}});
      const value = {ok:false,...state};
      if (phase === 'success') value.ok = true;
      if (phase === 'wrong') { value.cancelled = false; value.timedOut = true; }
      if (phase === 'missing') delete value.timedOut;
      reply({ok:true,value});
      child.emit('close',0);
      if (['cancel','timeout'].includes(phase)) terminations.push({phase,result:await settled,events});
      else {
        assert.equal(await settled,'NATIVE_DIAGNOSTICS_UNAVAILABLE');
        assert.deepEqual(events,['inputs','plan','pwd','abort','reaped','rows','drained','settled']);
      }
      continue;
    }
    await settled;
    assert.deepEqual(events,during
      ? ['inputs','plan','pwd','abort','reaped','drained','settled']
      : ['inputs','drained','settled']);
  }
  assert.deepEqual(terminations,['cancel','timeout'].map(phase=>({
    phase,result:{ok:false,cancelled:phase==='cancel',timedOut:phase==='timeout'},
    events:['inputs','plan','pwd','abort','reaped','rows','finish','drained','settled']
  })));
  for (const [args,expected] of [[{},180000],[{timeoutMs:1000},1000],[{timeoutMs:86400000},86400000]]) {
    let seen;
    const {results} = await runDiagnosticPlan(project,config,args,context,['pwd'],true,async (_,options) => {
      seen = options;
      return {exitCode:0,executed:true,stdout:'bounded',stdoutOutputRef:'fixture-spill',stdoutTruncated:true};
    });
    assert.equal(seen.timeout,expected);
    assert.equal(seen.maxOutputBytes,8*1024*1024);
    assert.deepEqual(results.map(row=>[row.stdout,row.stdoutOutputRef,row.stdoutTruncated]),[['bounded','fixture-spill',true]]);
  }

  // Checks shares the existing host queue but sends bounded candidate and
  // result facts instead of Diagnostic streams. This pipe probe never runs
  // a command and cannot emit a production dispatch receipt.
  const checks = {action:'checks',workspace:project.alias,work_id:null,clearRevision:null,
    rootIdentity:scope.rootIdentity,stopOnFailure:true,fullOutput:false,complete:false};
  calls.on('owner',unexpected);
  await assert.rejects(invokeInstalledChecks(config,checks,{...context,signal:preAborted},{}),
    error => error === preAborted.reason);
  assert.throws(() => invokeInstalledChecks(config,checks,{...context,authorizedWorkspaces:[]},{}),
    {code:'AUTHORIZATION_DENIED'});
  calls.off('owner',unexpected);
  for (const phase of ['lost','cancel','timeout','false-success','completed']) {
    const caller = new AbortController(), events = [];
    const entered = Promise.withResolvers(), release = Promise.withResolvers();
    let pending, active, request;
    const cancelled = phase === 'cancel' || phase === 'false-success', timedOut = phase === 'timeout';
    const host = {
      async exchange(query,signal,id) {
        assert.equal(id,request);
        events.push(query.phase);
        if (query.phase === 'inputs') return {attempt:0,candidates:[{command:'fixture',cwd:'.',text:false}]};
        assert.equal(query.phase,'plan');
        active = signal;
        pending = release.promise.then(() => events.push('reaped'));
        entered.resolve();
        await pending;
        return {attempt:0,words:[cancelled ? 8 : timedOut ? 16 : 1],interrupted:signal.aborted};
      },
      async drain() { await pending; events.push('drained'); },
      async finish(body) { events.push('finished'); return body; }
    };
    const owner = once(calls,'owner');
    const result = invokeInstalledChecks(config,checks,{...context,signal:caller.signal},host)
      .catch(error => error.code).finally(() => events.push('settled'));
    const [{child,options}] = await owner;
    assert.equal(options.timeout,0);
    const {version,requestId} = JSON.parse(child.stdin.read().toString());
    request = requestId;
    const next = () => new Promise(resolve => setImmediate(resolve));
    const reply = fields => child.stdout.write(JSON.stringify({version,requestId,...fields})+'\n');
    reply({ready:{workspaceAlias:project.alias,workPhase:'host',workId:null,clearRevision:null}});
    await next();
    assert.deepEqual(JSON.parse(child.stdin.read().toString()),{version,requestId,runAdmitted:true});
    reply({running:true});
    reply({checksRequest:{phase:'inputs',attempt:0}});
    await next();
    assert.deepEqual(JSON.parse(child.stdin.read().toString()).checks.candidates,[{command:'fixture',cwd:'.',text:false}]);
    reply({checksRequest:{phase:'plan',attempt:0,positions:[0],stopOnFailure:true,fullOutput:false,tailChars:4000}});
    await entered.promise;
    if (phase === 'lost') child.emit('close',1);
    else if (cancelled || timedOut) caller.abort(new DOMException(phase,timedOut ? 'TimeoutError' : 'AbortError'));
    await next();
    assert.equal(active.aborted,phase !== 'completed');
    assert.deepEqual(events,['inputs','plan']);
    release.resolve();
    if (phase === 'lost') {
      assert.equal(await result,'NATIVE_ACTION_UNAVAILABLE');
      assert.deepEqual(events,['inputs','plan','reaped','drained','settled']);
      continue;
    }
    await next();
    assert.equal(options.signal.aborted,false);
    assert.equal(JSON.parse(child.stdin.read().toString()).checks.interrupted,caller.signal.aborted);
    const value = {ok:phase === 'completed' || phase === 'false-success',cancelled,timedOut};
    reply({ok:true,value});
    child.emit('close',0);
    const rejected = phase === 'false-success';
    assert.deepEqual(await result,rejected ? 'NATIVE_CHECKS_UNAVAILABLE' : value);
    assert.deepEqual(events,['inputs','plan','reaped','drained',...(rejected ? [] : ['finished']),'settled']);
  }
}

function probe(source, expected = 0, viaStdin = false) {
  const home = fs.mkdtempSync(path.join(temp, 'home-'));
  const result = spawnSync(process.execPath, ['--no-warnings', '--input-type=module', ...(viaStdin ? [] : ['-e', source])], {
    ...(viaStdin && {input:source}), cwd: stage, encoding: 'utf8', timeout: 20_000,
    env: { HOME: home, TMPDIR: home, PATH: path.dirname(process.execPath), LC_ALL: 'C' }
  });
  assert.equal(result.status, expected, result.stderr || result.error?.message);
  return result;
}

try {
  await checkInstalledUiStartRoute();
  await checkProcessWriteTurn();
  await checkTidyPlanWriter();
  // The separate installed CLI fixture imports this private export from its
  // compiled package. Exercise the source entry too: missing request authority
  // must be refused before inspecting a profile or launching a native child.
  await assert.rejects(invokeInstalledRustAction({}, {
    method:'tools/call',tool:'relai_read',arguments:{}
  }, {}), {code:'AUTHORIZATION_DENIED',retryable:false});

  // Observe the existing build plan with inert builder receipts only. No
  // compiler, native executable or WASM build runs in this unit fixture.
  const builders = await import('../scripts/build-work-history-wasm.mjs');
  const inertBuilders = 'data:text/javascript,' + encodeURIComponent(Object.entries(builders).map(([name, value]) =>
    typeof value === 'function'
      ? `export const ${name} = options => ({builder:${JSON.stringify(name)}, options});`
      : `export const ${name} = ${JSON.stringify(value)};`).join('\n'));
  const runtimeUrl = new URL('../scripts/build-runtime-wasm.mjs?selected-read-unit', import.meta.url).href;
  const hooks = registerHooks({ resolve(specifier, context, nextResolve) {
    if (context.parentURL === runtimeUrl && specifier === './build-work-history-wasm.mjs') {
      return { url: inertBuilders, shortCircuit: true };
    }
    return nextResolve(specifier, context);
  } });
  try {
    const { buildRuntimeWasm } = await import(runtimeUrl);
    const options = { rootDir: '/inert-source', outputRoot: '/inert-stage', toolchainBin: '/inert-toolchain' };
    const ordinary = buildRuntimeWasm('mcp', options);
    assert.equal(ordinary.readSelectionWasm.builder, 'buildReadSelectionWasm');
    const selected = buildRuntimeWasm('mcp', { ...options, installedReadOwner: 'rust' });
    const { readSelectionWasm, ...unchanged } = ordinary;
    assert(readSelectionWasm);
    assert.equal(ordinary.workspaceQueueWasm, undefined);
    const {workspaceQueueWasm, ...otherSelected} = selected;
    assert.equal(workspaceQueueWasm.builder, 'buildWorkspaceQueueWasm');
    assert.deepEqual(workspaceQueueWasm.options, options);
    assert.deepEqual(otherSelected, unchanged, 'selected npm only adds the sealed queue and omits Read Selection');
    const { searchRankingWasm, ...withoutRanking } = ordinary;
    assert.equal(searchRankingWasm.builder, 'buildSearchRankingWasm');
    assert.deepEqual(buildRuntimeWasm('mcp', { ...options, installedSearchOwner:'rust' }), withoutRanking);
    const both = buildRuntimeWasm('mcp', { ...options, installedReadOwner:'rust', installedSearchOwner:'rust' });
    assert.deepEqual(both.workspaceQueueWasm, workspaceQueueWasm);
    const {workspaceQueueWasm: bothQueue, ...bothBindings} = both;
    assert.equal(bothQueue.label, 'Workspace Queue');
    assert.deepEqual(bothBindings, Object.fromEntries(Object.entries(unchanged).filter(([key]) => key !== 'searchRankingWasm')));
    assert.equal(buildRuntimeWasm('desktop', options).workspaceQueueWasm, undefined);
    assert.equal(buildRuntimeWasm('desktop', options).searchRankingWasm.builder, 'buildSearchRankingWasm');
    assert.throws(() => buildRuntimeWasm('desktop', { ...options, installedSearchOwner:'rust' }), /explicit Linux x64 npm/);
    assert.equal(buildRuntimeWasm('desktop', options).readSelectionWasm.builder, 'buildReadSelectionWasm');
    assert.throws(() => buildRuntimeWasm('desktop', { ...options, installedReadOwner: 'rust' }), /explicit Linux x64 npm/);
    assert.throws(() => buildRuntimeWasm('mcp', { ...options, installedReadOwner: true }), /explicit Linux x64 npm/);
    const arch = Object.getOwnPropertyDescriptor(process, 'arch');
    Object.defineProperty(process, 'arch', { ...arch, value: 'arm64' });
    try {
      assert.throws(() => buildRuntimeWasm('mcp', { ...options, installedReadOwner: 'rust' }), /explicit Linux x64 npm/);
      assert.throws(() => buildRuntimeWasm('mcp', { ...options, installedSearchOwner:'rust' }), /explicit Linux x64 npm/);
      assert.equal(buildRuntimeWasm('mcp', options).readSelectionWasm.builder, 'buildReadSelectionWasm');
    } finally { Object.defineProperty(process, 'arch', arch); }
  } finally { hooks.deregister(); }

  // Materialize the real runtime, then use the same TS compiler as npm pack.
  // The only binaries below are inert ELF-shaped fixture bytes and are never run.
  fs.cpSync(path.join(root, 'src'), path.join(stage, 'src'), { recursive: true });
  const workSchema = 'crates/relai-work/schema';
  fs.cpSync(path.join(root, workSchema), path.join(stage, workSchema), { recursive: true });
  for (const file of ['package.json', 'release-manifest.json']) fs.copyFileSync(path.join(root, file), path.join(stage, file));
  fs.symlinkSync(fs.realpathSync(path.join(root, 'node_modules')), path.join(stage, 'node_modules'), 'dir');
  compilePackagedRuntimeTypeScript(stage);
  const originalEffects = new Map(legacyEffects.map(name => [name, fs.readFileSync(path.join(stage, name))]));
  const originalModules = new Map(removedModules.map(name => [name, fs.readFileSync(path.join(stage, name))]));
  const originalDesktopBridges = new Map(desktopBridges.map(name => [name, fs.readFileSync(path.join(root, name))]));
  originalDesktopBridges.set(desktopIpcRuntime,fs.readFileSync(path.join(stage,desktopIpcRuntime)));
  const originalLocalSetup = fs.readFileSync(localSetupFile);
  const desktopValidation = path.join(stage,'src/contracts/desktopValidation.js');
  const originalDesktopValidation = fs.readFileSync(desktopValidation);
  assert.match(originalEffects.get(legacyEffects[0]).toString(), /budgetResolver\.runtime\.js/);
  assert.equal(fs.existsSync(path.join(stage, legacyReadSource)), false);
  assert.equal(fs.readFileSync(moduleFile, 'utf8'), original, 'compilation must not infer ownership');
  assert.throws(() => stagePackagedReadSidecar({ root, stagingRoot: stage, installedReadOwner: 'rust' }),
    /requires an explicit native build toolchain/);
  assert.throws(() => stagePackagedReadOwnership({ stagingRoot: stage, installedReadOwner: true }),
    /explicit rust release input/);
  assert.throws(() => stagePackagedReadOwnership({ stagingRoot: stage, installedReadOwner: 'rust' }),
    /requires the built Linux x64 canonical owner/);

  fs.mkdirSync(path.join(stage, directory), { recursive: true });
  for (const [key, binary, receipt, protocol] of [
    ['nativeRead', 'relai-mcp-read', 'manifest.json', 6],
    ['nativeAction', 'relai-mcp', 'installed-actions.json', 2]
  ]) {
    const bytes = Buffer.alloc(64);
    bytes.set([0x7f, 0x45, 0x4c, 0x46, 2, 1, 1]);
    bytes.writeUInt16LE(2, 16); bytes.writeUInt16LE(62, 18);
    receipts[key] = { schemaVersion: 1, platform: 'linux', arch: 'x64', binary, protocol,
      sha256: sha(bytes), size: bytes.length };
    fs.writeFileSync(path.join(stage, directory, binary), bytes, { mode: 0o755 });
    fs.writeFileSync(path.join(stage, directory, receipt), JSON.stringify(receipts[key]) + '\n');
    archivedFiles.push(directory + '/' + binary, directory + '/' + receipt);
  }
  const unselected = stagePackagedReadOwnership({ stagingRoot: stage, nativeAction: receipts.nativeAction });
  assert.equal(unselected.selected, false, 'mere canonical binary presence cannot select Rust');
  for (const [name, bytes] of [...originalEffects, ...originalModules, ...originalDesktopBridges]) assert.deepEqual(fs.readFileSync(path.join(stage, name)), bytes,
    'unselected staging must preserve the original legacy effects and modules');
  assert.deepEqual(fs.readFileSync(localSetupFile), originalLocalSetup,
    'unselected staging must keep the original compiled plain setup owner');
  verifyPackedReadSidecar(archive('unselected'), { ...receipts, installedReadOwnership: unselected });
  probe(`import assert from 'node:assert/strict';
    const {isInstalledRustBinding} = await import('./src/mcp/installedRustActions.runtime.js');
    assert.equal(isInstalledRustBinding('relai_read'), false);`);

  for (const {label, handler, action, stageOwner, hasOwner, invoke, installed, declaration} of [
    {label:'Status',handler:'goalStatus',action:'goal_status',stageOwner:stagePackagedGoalStatusOwnership,
      hasOwner:hasInstalledGoalStatus,invoke:invokeInstalledGoalStatus,installed:'hasInstalledGoalStatus',declaration:'installedGoalStatusOwnership'},
    {label:'Pause',handler:'pauseGoal',action:'goal_pause',stageOwner:stagePackagedGoalPauseOwnership,
      hasOwner:hasInstalledGoalPause,invoke:invokeInstalledGoalPause,installed:'hasInstalledGoalPause',declaration:'installedGoalPauseOwnership'},
    {label:'Stop',handler:'stopGoal',action:'goal_stop',stageOwner:stagePackagedGoalStopOwnership,
      hasOwner:hasInstalledGoalStop,invoke:invokeInstalledGoalStop,installed:'hasInstalledGoalStop',declaration:'installedGoalStopOwnership'},
    {label:'Resume',handler:'resumeGoal',action:'goal_resume',stageOwner:stagePackagedGoalResumeOwnership,
      hasOwner:hasInstalledGoalResume,invoke:invokeInstalledGoalResume,installed:'hasInstalledGoalResume',declaration:'installedGoalResumeOwnership'},
    {label:'Update',handler:'updateGoal',action:'goal_update',stageOwner:stagePackagedGoalUpdateOwnership,
      hasOwner:hasInstalledGoalUpdate,invoke:invokeInstalledGoalUpdate,installed:'hasInstalledGoalUpdate',declaration:'installedGoalUpdateOwnership'}
  ]) {
    const goalMarker = 'src/mcp/installedGoal'+label+'Ownership.js';
    const goalLegacy = 'src/tools/legacyGoal'+label+'.js';
    const originalGoal = new Map([goalMarker, goalLegacy].map(name => [name, fs.readFileSync(path.join(stage, name))]));
    const selectGoal = () => stageOwner({stagingRoot:stage, nativeAction:receipts.nativeAction});
    const stockGoal = {...receipts, installedReadOwnership:unselected};
    archivedFiles.push(goalMarker);
    verifyPackedReadSidecar(archive('stock-'+action), stockGoal);
    assert.equal(hasOwner(), false);
    await assert.rejects(invoke({}, {work_id:'w'}, {}), {code:'NATIVE_ACTION_OWNER_UNAVAILABLE'});
    fs.writeFileSync(path.join(stage,goalLegacy), 'tampered');
    assert.throws(selectGoal, /does not match its owner/);
    assert.deepEqual(fs.readFileSync(path.join(stage,goalMarker)),originalGoal.get(goalMarker));
    fs.writeFileSync(path.join(stage,goalLegacy),originalGoal.get(goalLegacy));
    const goalDeclaration = selectGoal();
    assert.equal(goalDeclaration.modulePath,goalMarker);
    assert(!fs.existsSync(path.join(stage,goalLegacy)));
    const goalExpected = {...stockGoal,[declaration]:goalDeclaration};
    const goalOnly = archive('selected-'+action);
    verifyPackedReadSidecar(goalOnly,goalExpected);
    assert.throws(() => verifyPackedReadSidecar(goalOnly,stockGoal), new RegExp('unselected Goal '+label+' ownership declaration'));
    probe(`import assert from 'node:assert/strict';
      const {${installed}:hasOwner,isInstalledRustBinding} = await import('./src/mcp/installedRustActions.runtime.js');
      const {${handler}:control,stopDashboardGoal} = await import('./src/chatgptGoalMode.js');
      assert.equal(hasOwner(), true);
      assert.equal(isInstalledRustBinding('relai_work',{action:'${action}'}),false);
      assert.equal(typeof stopDashboardGoal,'function');
      await assert.rejects(control({}, {work_id:'w'}, {}),{code:'AUTHORIZATION_DENIED'});
      await assert.rejects(control({}, {work_id:'w'}, {taskId:'w',requestTaskContext:{taskId:'other',session:{}}}),
        {code:'AUTHORIZATION_DENIED'});
      await import('./src/tools/handlers.js');`);
    fs.writeFileSync(path.join(stage,goalLegacy),originalGoal.get(goalLegacy));
    archivedFiles.push(goalLegacy);
    assert.throws(() => verifyPackedReadSidecar(archive('legacy-retained-'+action),goalExpected));
    archivedFiles.pop();
    archivedFiles.pop();
    fs.writeFileSync(path.join(stage,goalMarker),originalGoal.get(goalMarker));
  }

  const resultMarker = 'src/mcp/installedWorkResultOwnership.js';
  const resultLegacy = 'src/tools/legacyOperationResult.js';
  const resultLegacyFile = path.join(stage,resultLegacy);
  const legacyBytes = fs.readFileSync(resultLegacyFile);
  const resultInputs = {stagingRoot:stage,nativeAction:receipts.nativeAction};
  await assert.rejects(invokeInstalledWorkResult({}, {}, {}),
    {code:'NATIVE_ACTION_OWNER_UNAVAILABLE',retryable:false});
  fs.writeFileSync(resultLegacyFile,'tampered');
  assert.throws(() => stagePackagedResultOwnership(resultInputs), /does not match its owner/);
  fs.writeFileSync(resultLegacyFile,legacyBytes);
  const resultDeclaration = stagePackagedResultOwnership(resultInputs);
  assert.equal(resultDeclaration.selected,true);
  assert.equal(resultDeclaration.modulePath,resultMarker);
  assert(!fs.existsSync(resultLegacyFile));
  probe(`import assert from 'node:assert/strict';
    const {operationResult} = await import('./src/mcp/installedWorkResultOwnership.js');
    await assert.rejects(operationResult({}, {}, {}), {code:'AUTHORIZATION_DENIED'});
    const {isInstalledRustBinding} = await import('./src/mcp/installedRustActions.runtime.js');
    assert.equal(isInstalledRustBinding('relai_work',{action:'result'}),false,'use authorized Work observation only');
    await import('./src/tools/handlers.js');`);
  const resultExpected = {...receipts, installedReadOwnership:unselected, installedWorkResultOwnership:resultDeclaration};
  archivedFiles.push(resultMarker);
  const resultArchive = archive('result-only');
  verifyPackedReadSidecar(resultArchive,resultExpected);
  assert.throws(() => verifyPackedReadSidecar(resultArchive,{...receipts,installedReadOwnership:unselected}),
    /unselected Work Result ownership declaration/);
  fs.writeFileSync(resultLegacyFile,legacyBytes);
  archivedFiles.push(resultLegacy);
  assert.throws(() => verifyPackedReadSidecar(archive('result-retired'),resultExpected));
  archivedFiles.pop();
  archivedFiles.pop();
  fs.unlinkSync(resultLegacyFile);

  const workStatusMarker = 'src/mcp/installedWorkStatusOwnership.js';
  const workStatusLegacy = 'src/tools/legacyWorkStatus.js';
  const workStatusLegacyFile = path.join(stage,workStatusLegacy);
  const workSummaryAdapter = 'src/nativeOrdinaryRead.js';
  const workSummaryFile = path.join(stage,workSummaryAdapter);
  const statusLegacyBytes = fs.readFileSync(workStatusLegacyFile);
  const originalWorkSummaryBytes = fs.readFileSync(workSummaryFile);
  const legacySummaryNames = ['nativeWorkSummaryAvailable','projectNativeWorkSummary'];
  const legacyReadAdapters = ['readAdmittedNativeProjectSkill','readAdmittedNativeArtifact'];
  const stockStatusDeclaration = fs.readFileSync(path.join(stage,workStatusMarker));
  const unselectedExports = probe(`console.log(JSON.stringify(Object.keys(await import('./${workSummaryAdapter}'))));`);
  assert(legacySummaryNames.every(name => JSON.parse(unselectedExports.stdout).includes(name)));
  assert(legacyReadAdapters.every(name => JSON.parse(unselectedExports.stdout).includes(name)));
  const workStatusInputs = {stagingRoot:stage,nativeAction:receipts.nativeAction};
  assert.throws(() => stagePackagedWorkStatusOwnership({...workStatusInputs,installedReadOwnership:{selected:true}}),
    /requires the selected Read registration/);
  assert.deepEqual(fs.readFileSync(workSummaryFile),originalWorkSummaryBytes);
  await assert.rejects(invokeInstalledWorkStatus({}, {}, {}),
    {code:'NATIVE_ACTION_OWNER_UNAVAILABLE',retryable:false});
  fs.writeFileSync(workStatusLegacyFile,'tampered');
  assert.throws(() => stagePackagedWorkStatusOwnership(workStatusInputs), /does not match its owner/);
  assert.deepEqual(fs.readFileSync(workSummaryFile),originalWorkSummaryBytes);
  fs.writeFileSync(workStatusLegacyFile,statusLegacyBytes);
  fs.appendFileSync(workSummaryFile,'\n// stale shared helper');
  assert.throws(() => stagePackagedWorkStatusOwnership(workStatusInputs), /unexpected staged Work Summary adapter/);
  assert.deepEqual(fs.readFileSync(workStatusLegacyFile),statusLegacyBytes);
  fs.writeFileSync(workSummaryFile,originalWorkSummaryBytes);
  const workStatusDeclaration = stagePackagedWorkStatusOwnership(workStatusInputs);
  assert.equal(workStatusDeclaration.selected,true);
  assert.equal(workStatusDeclaration.modulePath,workStatusMarker);
  assert(!fs.existsSync(workStatusLegacyFile));
  const selectedWorkSummaryBytes = fs.readFileSync(workSummaryFile);
  assert.doesNotMatch(selectedWorkSummaryBytes.toString(),/\bworkSummary\b/);
  const selectedExports = probe(`console.log(JSON.stringify(Object.keys(await import('./${workSummaryAdapter}'))));`);
  assert.deepEqual(JSON.parse(selectedExports.stdout),JSON.parse(unselectedExports.stdout)
    .filter(name => !legacySummaryNames.includes(name)));
  probe(`import assert from 'node:assert/strict';
    const {relaiStatus} = await import('./src/mcp/installedWorkStatusOwnership.js');
    await assert.rejects(relaiStatus({}, {}, {}), {code:'AUTHORIZATION_DENIED'});
    const {isInstalledRustBinding} = await import('./src/mcp/installedRustActions.runtime.js');
    assert.equal(isInstalledRustBinding('relai_work',{action:'status'}),false,'use authorized Work observation only');
    await import('./src/tools/handlers.js');`);
  const workStatusExpected = {...receipts, installedReadOwnership:unselected, installedWorkStatusOwnership:workStatusDeclaration};
  archivedFiles.push(workStatusMarker,workSummaryAdapter);
  const workStatusArchive = archive('workStatus-only');
  verifyPackedReadSidecar(workStatusArchive,workStatusExpected);
  assert.throws(() => verifyPackedReadSidecar(workStatusArchive,{...receipts,installedReadOwnership:unselected}),
    /unselected Work Status ownership declaration/);
  fs.writeFileSync(workSummaryFile,originalWorkSummaryBytes);
  assert.throws(() => verifyPackedReadSidecar(archive('workStatus-finite-summary-restored'),workStatusExpected),
    /installed shared helper without legacy Work Summary.*mismatch/);
  fs.writeFileSync(workSummaryFile,selectedWorkSummaryBytes);
  fs.writeFileSync(workStatusLegacyFile,statusLegacyBytes);
  archivedFiles.push(workStatusLegacy);
  assert.throws(() => verifyPackedReadSidecar(archive('workStatus-retired'),workStatusExpected));
  archivedFiles.pop();
  archivedFiles.pop();
  archivedFiles.pop();
  fs.unlinkSync(workStatusLegacyFile);

  const workBeginMarker = 'src/mcp/installedWorkBeginOwnership.js';
  const workBeginLegacy = 'src/tools/legacyWorkBegin.js';
  const workBeginLegacyFile = path.join(stage,workBeginLegacy);
  const beginLegacyBytes = fs.readFileSync(workBeginLegacyFile);
  const workBeginInputs = {stagingRoot:stage,nativeAction:receipts.nativeAction};
  await assert.rejects(invokeInstalledWorkBegin({}, {}, {}, 'unused', '0'),
    {code:'NATIVE_ACTION_OWNER_UNAVAILABLE',retryable:false});
  fs.writeFileSync(workBeginLegacyFile,'tampered');
  assert.throws(() => stagePackagedWorkBeginOwnership(workBeginInputs), /does not match its owner/);
  fs.writeFileSync(workBeginLegacyFile,beginLegacyBytes);
  const workBeginDeclaration = stagePackagedWorkBeginOwnership(workBeginInputs);
  assert.equal(workBeginDeclaration.selected,true);
  assert.equal(workBeginDeclaration.modulePath,workBeginMarker);
  assert(!fs.existsSync(workBeginLegacyFile));
  probe(`import assert from 'node:assert/strict';
    const {consumeWorkBegin} = await import('./src/mcp/installedWorkBeginOwnership.js');
    assert.throws(() => consumeWorkBegin({}, {}));
    const {isInstalledRustBinding} = await import('./src/mcp/installedRustActions.runtime.js');
    assert.equal(isInstalledRustBinding('relai_work',{action:'begin'}),false,'use authorized Work write only');
    await import('./src/tools/handlers.js');`);
  const workBeginExpected = {...receipts, installedReadOwnership:unselected, installedWorkBeginOwnership:workBeginDeclaration};
  archivedFiles.push(workBeginMarker);
  const workBeginArchive = archive('workBegin-only');
  verifyPackedReadSidecar(workBeginArchive,workBeginExpected);
  assert.throws(() => verifyPackedReadSidecar(workBeginArchive,{...receipts,installedReadOwnership:unselected}),
    /unselected Work Begin ownership declaration/);
  fs.writeFileSync(workBeginLegacyFile,beginLegacyBytes);
  archivedFiles.push(workBeginLegacy);
  assert.throws(() => verifyPackedReadSidecar(archive('workBegin-retired'),workBeginExpected));
  archivedFiles.pop();
  archivedFiles.pop();
  fs.unlinkSync(workBeginLegacyFile);

  const workPlanMarker = 'src/mcp/installedWorkPlanOwnership.js';
  const workPlanLegacy = 'src/tools/legacyWorkPlan.js';
  const workPlanLegacyFile = path.join(stage,workPlanLegacy);
  const planLegacyBytes = fs.readFileSync(workPlanLegacyFile);
  const workPlanInputs = {stagingRoot:stage,nativeAction:receipts.nativeAction};
  await assert.rejects(invokeInstalledWorkPlan({}, {}, {}),
    {code:'NATIVE_ACTION_OWNER_UNAVAILABLE',retryable:false});
  fs.writeFileSync(workPlanLegacyFile,'tampered');
  assert.throws(() => stagePackagedWorkPlanOwnership(workPlanInputs), /does not match its owner/);
  fs.writeFileSync(workPlanLegacyFile,planLegacyBytes);
  const workPlanDeclaration = stagePackagedWorkPlanOwnership(workPlanInputs);
  assert.equal(workPlanDeclaration.selected,true);
  assert.equal(workPlanDeclaration.modulePath,workPlanMarker);
  assert(!fs.existsSync(workPlanLegacyFile));
  probe(`import assert from 'node:assert/strict';
    const {taskPlanHandler} = await import('./src/mcp/installedWorkPlanOwnership.js');
    await assert.rejects(taskPlanHandler({}, {}, {}), {code:'AUTHORIZATION_DENIED'});
    const {isInstalledRustBinding} = await import('./src/mcp/installedRustActions.runtime.js');
    assert.equal(isInstalledRustBinding('relai_work',{action:'plan'}),false,'use authorized Work write only');
    await import('./src/tools/handlers.js');`);
  const workPlanExpected = {...receipts, installedReadOwnership:unselected, installedWorkPlanOwnership:workPlanDeclaration};
  archivedFiles.push(workPlanMarker);
  const workPlanArchive = archive('workPlan-only');
  verifyPackedReadSidecar(workPlanArchive,workPlanExpected);
  assert.throws(() => verifyPackedReadSidecar(workPlanArchive,{...receipts,installedReadOwnership:unselected}),
    /unselected Work Plan ownership declaration/);
  fs.writeFileSync(workPlanLegacyFile,planLegacyBytes);
  archivedFiles.push(workPlanLegacy);
  assert.throws(() => verifyPackedReadSidecar(archive('workPlan-retired'),workPlanExpected));
  archivedFiles.pop();
  archivedFiles.pop();
  fs.unlinkSync(workPlanLegacyFile);

  const workContextMarker = 'src/mcp/installedWorkContextOwnership.js';
  const workContextLegacy = 'src/tools/legacyWorkContext.js';
  const workContextLegacyFile = path.join(stage,workContextLegacy);
  const contextLegacyBytes = fs.readFileSync(workContextLegacyFile);
  const workContextInputs = {stagingRoot:stage,nativeAction:receipts.nativeAction};
  await assert.rejects(invokeInstalledWorkContext({}, {}, {}),
    {code:'NATIVE_ACTION_OWNER_UNAVAILABLE',retryable:false});
  fs.writeFileSync(workContextLegacyFile,'tampered');
  assert.throws(() => stagePackagedWorkContextOwnership(workContextInputs), /does not match its owner/);
  fs.writeFileSync(workContextLegacyFile,contextLegacyBytes);
  const workContextDeclaration = stagePackagedWorkContextOwnership(workContextInputs);
  assert.equal(workContextDeclaration.selected,true);
  assert.equal(workContextDeclaration.modulePath,workContextMarker);
  assert(!fs.existsSync(workContextLegacyFile));
  probe(`import assert from 'node:assert/strict';
    const {taskContextHandler} = await import('./src/mcp/installedWorkContextOwnership.js');
    await assert.rejects(taskContextHandler({}, {}, {}), {code:'AUTHORIZATION_DENIED'});
    const {isInstalledRustBinding} = await import('./src/mcp/installedRustActions.runtime.js');
    assert.equal(isInstalledRustBinding('relai_work',{action:'context'}),false,'use authorized Work context turn only');
    await import('./src/tools/handlers.js');`);
  const workContextExpected = {...receipts, installedReadOwnership:unselected, installedWorkContextOwnership:workContextDeclaration};
  archivedFiles.push(workContextMarker);
  const workContextArchive = archive('workContext-only');
  verifyPackedReadSidecar(workContextArchive,workContextExpected);
  assert.throws(() => verifyPackedReadSidecar(workContextArchive,{...receipts,installedReadOwnership:unselected}),
    /unselected Work Context ownership declaration/);
  fs.writeFileSync(workContextLegacyFile,contextLegacyBytes);
  archivedFiles.push(workContextLegacy);
  assert.throws(() => verifyPackedReadSidecar(archive('workContext-retired'),workContextExpected));
  archivedFiles.pop();
  archivedFiles.pop();
  fs.unlinkSync(workContextLegacyFile);

  const workStopMarker = 'src/mcp/installedWorkStopOwnership.js';
  const workStopLegacy = 'src/tools/legacyWorkStop.js';
  const workStopLegacyFile = path.join(stage,workStopLegacy);
  const stopLegacyBytes = fs.readFileSync(workStopLegacyFile);
  const workStopInputs = {stagingRoot:stage,nativeAction:receipts.nativeAction};
  await assert.rejects(invokeInstalledWorkStop({}, {}, {}),
    {code:'NATIVE_ACTION_OWNER_UNAVAILABLE',retryable:false});
  fs.writeFileSync(workStopLegacyFile,'tampered');
  assert.throws(() => stagePackagedWorkStopOwnership(workStopInputs), /does not match its owner/);
  fs.writeFileSync(workStopLegacyFile,stopLegacyBytes);
  const workStopDeclaration = stagePackagedWorkStopOwnership(workStopInputs);
  assert.equal(workStopDeclaration.selected,true);
  assert.equal(workStopDeclaration.modulePath,workStopMarker);
  assert(!fs.existsSync(workStopLegacyFile));
  probe(`import assert from 'node:assert/strict';
    const {stopTaskOperations} = await import('./src/mcp/installedWorkStopOwnership.js');
    await assert.rejects(stopTaskOperations({}, {}, {}), {code:'AUTHORIZATION_DENIED'});
    const {isInstalledRustBinding} = await import('./src/mcp/installedRustActions.runtime.js');
    assert.equal(isInstalledRustBinding('relai_work',{action:'stop'}),false,'use authorized Work stop turn only');
    await import('./src/tools/handlers.js');`);
  const workStopExpected = {...receipts, installedReadOwnership:unselected, installedWorkStopOwnership:workStopDeclaration};
  archivedFiles.push(workStopMarker);
  const workStopArchive = archive('workStop-only');
  verifyPackedReadSidecar(workStopArchive,workStopExpected);
  assert.throws(() => verifyPackedReadSidecar(workStopArchive,{...receipts,installedReadOwnership:unselected}),
    /unselected Work Stop ownership declaration/);
  fs.writeFileSync(workStopLegacyFile,stopLegacyBytes);
  archivedFiles.push(workStopLegacy);
  assert.throws(() => verifyPackedReadSidecar(archive('workStop-retired'),workStopExpected));
  archivedFiles.pop();
  archivedFiles.pop();
  fs.unlinkSync(workStopLegacyFile);

  const workCancelMarker = 'src/mcp/installedWorkCancelOwnership.js';
  const workCancelLegacy = 'src/tools/legacyWorkCancel.js';
  const workCancelLegacyFile = path.join(stage,workCancelLegacy);
  const cancelLegacyBytes = fs.readFileSync(workCancelLegacyFile);
  const workCancelInputs = {stagingRoot:stage,nativeAction:receipts.nativeAction};
  await assert.rejects(invokeInstalledWorkCancel({}, {}, {}),
    {code:'NATIVE_ACTION_OWNER_UNAVAILABLE',retryable:false});
  fs.writeFileSync(workCancelLegacyFile,'tampered');
  assert.throws(() => stagePackagedWorkCancelOwnership(workCancelInputs), /does not match its owner/);
  fs.writeFileSync(workCancelLegacyFile,cancelLegacyBytes);
  const workCancelDeclaration = stagePackagedWorkCancelOwnership(workCancelInputs);
  assert.equal(workCancelDeclaration.selected,true);
  assert.equal(workCancelDeclaration.modulePath,workCancelMarker);
  assert(!fs.existsSync(workCancelLegacyFile));
  probe(`import assert from 'node:assert/strict';
    const {cancelTask} = await import('./src/mcp/installedWorkCancelOwnership.js');
    await assert.rejects(cancelTask({}, {}, {}), {code:'AUTHORIZATION_DENIED'});
    const {isInstalledRustBinding} = await import('./src/mcp/installedRustActions.runtime.js');
    assert.equal(isInstalledRustBinding('relai_work',{action:'cancel'}),false,'use authorized Work cancel turn only');
    await import('./src/tools/handlers.js');`);
  const workCancelExpected = {...receipts, installedReadOwnership:unselected, installedWorkCancelOwnership:workCancelDeclaration};
  archivedFiles.push(workCancelMarker);
  const workCancelArchive = archive('workCancel-only');
  verifyPackedReadSidecar(workCancelArchive,workCancelExpected);
  assert.throws(() => verifyPackedReadSidecar(workCancelArchive,{...receipts,installedReadOwnership:unselected}),
    /unselected Work Cancel ownership declaration/);
  fs.writeFileSync(workCancelLegacyFile,cancelLegacyBytes);
  archivedFiles.push(workCancelLegacy);
  assert.throws(() => verifyPackedReadSidecar(archive('workCancel-retired'),workCancelExpected));
  archivedFiles.pop();
  archivedFiles.pop();
  fs.unlinkSync(workCancelLegacyFile);

  const workFinishMarker = 'src/mcp/installedWorkFinishOwnership.js';
  const workFinishLegacy = 'src/tools/legacyWorkFinish.js';
  const workFinishLegacyFile = path.join(stage,workFinishLegacy);
  const finishLegacyBytes = fs.readFileSync(workFinishLegacyFile);
  const workFinishInputs = {stagingRoot:stage,nativeAction:receipts.nativeAction};
  await assert.rejects(invokeInstalledWorkFinish({}, {}, {}),
    {code:'NATIVE_ACTION_OWNER_UNAVAILABLE',retryable:false});
  fs.writeFileSync(workFinishLegacyFile,'tampered');
  assert.throws(() => stagePackagedWorkFinishOwnership(workFinishInputs), /does not match its owner/);
  fs.writeFileSync(workFinishLegacyFile,finishLegacyBytes);
  const workFinishDeclaration = stagePackagedWorkFinishOwnership(workFinishInputs);
  assert.equal(workFinishDeclaration.selected,true);
  assert.equal(workFinishDeclaration.modulePath,workFinishMarker);
  assert(!fs.existsSync(workFinishLegacyFile));
  probe(`import assert from 'node:assert/strict';
    const {completeTask} = await import('./src/mcp/installedWorkFinishOwnership.js');
    await assert.rejects(completeTask({}, {}, {}), {code:'AUTHORIZATION_DENIED'});
    const {isInstalledRustBinding} = await import('./src/mcp/installedRustActions.runtime.js');
    assert.equal(isInstalledRustBinding('relai_work',{action:'complete'}),false,'use authorized Work finish turn only');
    assert.equal(isInstalledRustBinding('relai_work',{action:'finish'}),false,'use authorized Work finish turn only');
    await import('./src/tools/handlers.js');`);
  const workFinishExpected = {...receipts, installedReadOwnership:unselected, installedWorkFinishOwnership:workFinishDeclaration};
  archivedFiles.push(workFinishMarker);
  const workFinishArchive = archive('workFinish-only');
  verifyPackedReadSidecar(workFinishArchive,workFinishExpected);
  assert.throws(() => verifyPackedReadSidecar(workFinishArchive,{...receipts,installedReadOwnership:unselected}),
    /unselected Work Finish ownership declaration/);
  fs.writeFileSync(workFinishLegacyFile,finishLegacyBytes);
  archivedFiles.push(workFinishLegacy);
  assert.throws(() => verifyPackedReadSidecar(archive('workFinish-retired'),workFinishExpected));
  archivedFiles.pop();
  archivedFiles.pop();
  fs.unlinkSync(workFinishLegacyFile);

  const historyMarker = 'src/mcp/installedWorkHistoryOwnership.js';
  const historyFiles = [historyMarker, 'src/tools/history.runtime.js', 'src/tools/legacyHistoryProjection.js'];
  const beforeHistory = new Map(historyFiles.map(name => [name,fs.readFileSync(path.join(stage,name))]));
  const selectedHistory = {stagingRoot:stage,nativeAction:receipts.nativeAction};
  const historyAdapter = path.join(stage,historyFiles[2]);
  archivedFiles.push(historyMarker);
  const stockHistory = { ...receipts, installedReadOwnership:unselected };
  verifyPackedReadSidecar(archive('stock-history'),stockHistory);
  archivedFiles.pop();
  const hiddenSource = path.join(stage,'.src-withheld');
  fs.renameSync(path.join(stage,'src'),hiddenSource);
  try {
    assert.throws(() => stagePackagedHistoryOwnership(selectedHistory),/requires regular staged modules/);
  } finally { fs.renameSync(hiddenSource,path.join(stage,'src')); }
  fs.writeFileSync(historyAdapter,'tampered');
  assert.throws(() => stagePackagedHistoryOwnership(selectedHistory),/does not match its owner/);
  fs.writeFileSync(historyAdapter,beforeHistory.get(historyFiles[2]));
  for (const [file,bytes] of beforeHistory) assert.deepEqual(fs.readFileSync(path.join(stage,file)),bytes);
  // The source registration refuses native History, but the generated one
  // reaches the same authenticated queue guard before opening any profile.
  assert.equal(hasInstalledWorkHistory(),false);
  await assert.rejects(invokeInstalledWorkHistory({}, {workspace:'project'}, {}),
    {code:'NATIVE_ACTION_OWNER_UNAVAILABLE',retryable:false});
  const declaration = stagePackagedHistoryOwnership(selectedHistory);
  assert.equal(declaration.selected,true);
  assert.equal(declaration.modulePath,historyMarker);
  for (const name of historyFiles.slice(1)) assert(!fs.existsSync(path.join(stage,name)));
  assert(fs.existsSync(path.join(stage,'src/tools/workHistoryProjection.js')));
  probe(`import assert from 'node:assert/strict';
    const {hasInstalledWorkHistory,isInstalledRustBinding} = await import('./src/mcp/installedRustActions.runtime.js');
    assert.equal(hasInstalledWorkHistory(),true);
    const { workspaceHistory } = await import('./src/mcp/installedWorkHistoryOwnership.js');
    await assert.rejects(workspaceHistory({}, {workspace:'project'}, {}), {code:'AUTHORIZATION_DENIED'});
    assert.equal(isInstalledRustBinding('relai_work',{action:'begin'}),false);
    assert.equal(isInstalledRustBinding('relai_work',{action:'history'}),false,'must use the already authorized Work queue');
    await import('./src/tools/handlers.js');`);
  const historyExpected = {...receipts, installedReadOwnership:unselected, installedWorkHistoryOwnership:declaration};
  archivedFiles.push(historyMarker);
  const historyOnly = archive('history-only');
  verifyPackedReadSidecar(historyOnly,historyExpected);
  assert.throws(() => verifyPackedReadSidecar(historyOnly,stockHistory),
    /unselected Work History ownership declaration/);
  fs.writeFileSync(historyAdapter,beforeHistory.get(historyFiles[2]));
  archivedFiles.push(historyFiles[2]);
  assert.throws(() => verifyPackedReadSidecar(archive('history-retired'),historyExpected));
  archivedFiles.pop();
  archivedFiles.pop();
  for (const [file,bytes] of beforeHistory) fs.writeFileSync(path.join(stage,file),bytes);
  const {OPERATION_ID_VALUES} = await import('../src/tools/operationIds.js');
  const auditList = fs.readFileSync(path.join(root,'crates/relai-mcp/src/live_read/work_history.rs'),'utf8')
    .match(/const OPERATIONS:[^=]*=\s*\[?&\[([\s\S]*?)\];/);
  assert(auditList);
  assert.deepEqual([...auditList[1].matchAll(/"([^"]+)"/g)].map(m => m[1]),OPERATION_ID_VALUES);

  // An independently selected lexical action must leave semantic Search and
  // Read alone, with no retained Node collector, ranking or text owner.
  const textOwner = 'src/mcp/installedSearchOwnership.js';
  const searchFiles = new Map([textOwner, ...SELECTED_SEARCH_REMOVED_BRIDGES].map(name =>
    [name, fs.readFileSync(path.join(stage, name))]));
  const searchInput = {stagingRoot:stage, nativeAction:receipts.nativeAction, installedSearchOwner:'rust'};
  assert.equal(stagePackagedSearchOwnership({...searchInput, installedSearchOwner:undefined}),null);
  assert.throws(() => stagePackagedSearchOwnership({...searchInput, nativeAction:{...receipts.nativeAction,
    sha256:'f'.repeat(64)}}), /canonical executable and receipt do not match/);
  const lastBridge = SELECTED_SEARCH_REMOVED_BRIDGES.at(-1);
  fs.writeFileSync(path.join(stage,lastBridge),'not the staged source');
  assert.throws(() => stagePackagedSearchOwnership(searchInput), /differs from the checked-in owner/);
  fs.writeFileSync(path.join(stage,lastBridge),searchFiles.get(lastBridge));
  for (const [name,bytes] of searchFiles) assert.deepEqual(fs.readFileSync(path.join(stage,name)),bytes);
  const textDeclaration = stagePackagedSearchOwnership(searchInput);
  assert.equal(textDeclaration.selected,true);
  for (const name of SELECTED_SEARCH_REMOVED_BRIDGES) assert(!fs.existsSync(path.join(stage,name)));
  probe(`import assert from 'node:assert/strict';
    const {isInstalledRustBinding} = await import('./src/mcp/installedRustActions.runtime.js');
    assert.equal(isInstalledRustBinding('relai_read'),false);
    assert.equal(isInstalledRustBinding('relai_search',{pattern:'text'}),true);
    assert.equal(isInstalledRustBinding('relai_search',{action:'text',queries:[{pattern:'text'}]}),true);
    assert.equal(isInstalledRustBinding('relai_search',{action:'semantic',query:'other'}),false);
    assert.equal(isInstalledRustBinding('relai_search',{query:'other'}),false);
    const {selectSearchHandler} = await import('./src/mcp/installedSearchOwnership.js');
    assert.throws(selectSearchHandler(), {code:'LEGACY_SEARCH_OWNER_REMOVED',retryable:false});
    await import('./src/tools/handlers.js');`);
  const textExpected = {...receipts, installedReadOwnership:unselected, installedSearchOwnership:textDeclaration};
  archivedFiles.push(textOwner);
  verifyPackedReadSidecar(archive('text-selected'),textExpected);
  for (const [name,bytes] of searchFiles) fs.writeFileSync(path.join(stage,name),bytes);
  fs.writeFileSync(path.join(stage,textOwner),'changed');
  assert.throws(() => verifyPackedReadSidecar(archive('text-changed'),textExpected), /Search ownership declaration/);
  fs.writeFileSync(path.join(stage,textOwner),searchFiles.get(textOwner));
  archivedFiles.push(lastBridge);
  assert.throws(() => verifyPackedReadSidecar(archive('text-retained'),textExpected), /retained a legacy text Search/);
  archivedFiles.splice(-2);

  fs.writeFileSync(moduleFile, "export const INSTALLED_READ_OWNER = 'linux-x64-npm-rust';\n");
  assert.throws(() => stagePackagedReadOwnership({ stagingRoot: stage, installedReadOwner: 'rust', nativeAction: receipts.nativeAction }),
    /source ownership declaration must be regular and unselected/);
  fs.writeFileSync(moduleFile, original);

  const bridge = path.join(stage, desktopBridges[0]);
  fs.appendFileSync(bridge, '\n// unexpected staged bytes\n');
  assert.throws(() => stagePackagedReadOwnership({ stagingRoot: stage, installedReadOwner: 'rust', nativeAction: receipts.nativeAction }),
    /unexpected staged Electron-only desktop bridge/);
  assert.equal(fs.readFileSync(moduleFile,'utf8'),original);
  assert.deepEqual(fs.readFileSync(path.join(stage,desktopBridges[1])),originalDesktopBridges.get(desktopBridges[1]));
  fs.writeFileSync(bridge,originalDesktopBridges.get(desktopBridges[0]));

  const ipcModule = path.join(stage,desktopIpcRuntime);
  fs.appendFileSync(ipcModule,'\n// unexpected staged bytes\n');
  assert.throws(() => stagePackagedReadOwnership({ stagingRoot:stage, installedReadOwner:'rust', nativeAction:receipts.nativeAction }),
    /unexpected staged Electron-only desktop bridge/);
  assert.equal(fs.readFileSync(moduleFile,'utf8'),original);
  assert.deepEqual(fs.readFileSync(bridge),originalDesktopBridges.get(desktopBridges[0]));
  fs.writeFileSync(ipcModule,originalDesktopBridges.get(desktopIpcRuntime));

  fs.appendFileSync(localSetupFile, '\n// unexpected staged bytes\n');
  try {
    assert.throws(() => stagePackagedReadOwnership({stagingRoot:stage, installedReadOwner:'rust', nativeAction:receipts.nativeAction}),
      /selected Linux npm requires the ordinary local setup registration/);
    assert.equal(fs.readFileSync(moduleFile, 'utf8'), original);
    assert.deepEqual(fs.readFileSync(path.join(stage, legacyEffects[0])), originalEffects.get(legacyEffects[0]));
  } finally {
    fs.writeFileSync(localSetupFile, originalLocalSetup);
  }

  const ownership = stagePackagedReadOwnership({ stagingRoot: stage, installedReadOwner: 'rust', nativeAction: receipts.nativeAction });
  assert.equal(ownership.selected, true);
  const selectedLocalSetup = Buffer.from(
    "export { initializePlainLocalHttpSetup } from './mcp/installedPlainLocalSetup.js';\n"
      + "export function publishPlainLocalSetup() { throw new Error('Legacy plain setup owner is absent.'); }\n"
  );
  assert.notDeepEqual(selectedLocalSetup, originalLocalSetup);
  assert.deepEqual(fs.readFileSync(localSetupFile), selectedLocalSetup);
  for (const name of removedModules) {
    assert.equal(fs.existsSync(path.join(stage, name)), false, 'selected staging physically removes unused Read modules');
    archivedFiles.splice(archivedFiles.indexOf(name), 1);
  }
  for (const name of electronOnlyModules) {
    assert.equal(fs.lstatSync(path.join(stage, name),{throwIfNoEntry:false}),undefined);
    archivedFiles.splice(archivedFiles.indexOf(name), 1);
  }
  assert.deepEqual(fs.readFileSync(desktopValidation),originalDesktopValidation);
  assert.equal(ownership.sha256, sha(fs.readFileSync(moduleFile)));
  const execFiles = ['src/bridge/execOwner.js','src/isolatedExecution.js','src/tools/workHistoryProjection.js'];
  const oldExec = execFiles.map(name => fs.readFileSync(path.join(stage,name)));
  assert.throws(() => stagePackagedExecOwnership({stagingRoot:stage,nativeAction:{...receipts.nativeAction,sha256:'0'.repeat(64)}}),
    /selected Exec canonical executable and receipt do not match/);
  const installedExecOwnership = stagePackagedExecOwnership({stagingRoot:stage,nativeAction:receipts.nativeAction});
  // Only the generated registration can reach admission. Neither import may
  // launch a child without authority or infer success from the supervisor.
  const { executeCommand, projectReceipt } = await import('../src/mcp/installedExec.js');
  const registered = await import(pathToFileURL(path.join(stage, execFiles[0])).href);
  assert.deepEqual(Object.keys(registered), ['executeCommand', 'projectReceipt']);
  await assert.rejects(executeCommand({ context: {} }), { code: 'NATIVE_ACTION_OWNER_UNAVAILABLE', retryable: false });
  await assert.rejects(registered.executeCommand({ context: {} }), { code: 'AUTHORIZATION_DENIED', retryable: false });
  for (const project of [projectReceipt, registered.projectReceipt]) {
    assert.equal(project({ exitCode: 0 }), null);
    assert.equal(project({ receiptMissing: true, commandSucceeded: true }), null);
    assert.deepEqual(project({ executed: true, exitCode: 0, commandSucceeded: false }), {
      executed: true, timedOut: false, cancelled: false, queueTimedOut: false, commandSucceeded: false
    });
  }
  archivedFiles.push(...execFiles);
  const selected = { ...receipts, installedReadOwnership: ownership, installedExecOwnership };
  const setupIndex = archivedFiles.indexOf(localSetupModule);
  assert.notEqual(setupIndex, -1);
  archivedFiles.splice(setupIndex, 1);
  try {
    assert.throws(() => verifyPackedReadSidecar(archive('missing-plain-local-setup-owner'), selected),
      /exactly the expected executables and digest manifests/);
  } finally {
    archivedFiles.splice(setupIndex, 0, localSetupModule);
  }
  const tamperedLocalSetup = Buffer.from(selectedLocalSetup);
  tamperedLocalSetup[0] ^= 1;
  try {
    fs.writeFileSync(localSetupFile, tamperedLocalSetup);
    assert.throws(() => verifyPackedReadSidecar(archive('changed-plain-local-setup-owner'), selected),
      /installed plain local setup owner size, mode, or SHA-256 mismatch/);
  } finally {
    fs.writeFileSync(localSetupFile, selectedLocalSetup);
  }

  for (const [index, name] of execFiles.entries()) {
    const file = path.join(stage,name), bytes = fs.readFileSync(file);
    assert.notDeepEqual(bytes,oldExec[index]);
    assert.doesNotMatch(bytes.toString(),/\b(?:runIsolatedCommand|isolatedDockerArguments|projectReadOnlyExecReceipt|existingTrackedExecReceipt)\b/);
    if (index === 0) assert.equal(bytes.toString(),"export { executeCommand, projectReceipt } from '../mcp/installedExec.js';\n");
    fs.writeFileSync(file,oldExec[index]);
    assert.throws(() => verifyPackedReadSidecar(archive('restored-exec-' + index),selected),
      /selected Exec effect.*mismatch|oversized or empty/);
    fs.writeFileSync(file,bytes);
  }
  const selectedEffects = new Map(legacyEffects.map(name => [name, fs.readFileSync(path.join(stage, name))]));
  assert.equal(sha(selectedEffects.get('src/artifactResources.js')),
    'ef4bb96ea53b52df08e086e90745c724ef2beace94a865a13aadb6abbab2519f');
  for (const [name, bytes] of selectedEffects) {
    assert.notDeepEqual(bytes, originalEffects.get(name));
    assert(!/\bimport\s*(?:[('"{*]|[A-Za-z_$])/.test(bytes.toString()), 'selected tripwires must be import-free');
  }
  probe(`import assert from 'node:assert/strict';
    const {relaiReadAsync} = await import('./src/localRepoBridge.js');
    const artifacts = await import('./src/artifactResources.js');
    const refused = error => error.code === 'LEGACY_READ_OWNER_REMOVED' && error.retryable === false;
    for (const args of [{paths:['file']}, {ranges:[{path:'file',startLine:1}]},
      {paths:['directory']}, {skill:'named'}, {outputRef:'output'}, {paths:['file'],asResource:true}])
      await assert.rejects(relaiReadAsync({alias:'fixture',path:'/not-an-input'}, {}, args), refused);
    assert.equal(artifacts.ARTIFACT_RESOURCE_TEMPLATE, 'relai://artifact/{token}');
    assert.equal(artifacts.isArtifactResourceUri('relai://artifact/fixture'), true);
    assert.equal(artifacts.isArtifactResourceUri('relai://server/status'), false);
    await assert.rejects(artifacts.createArtifactResourceLink(), refused);
    await assert.rejects(artifacts.readArtifactResource(), refused);`);
  verifyPackedReadSidecar(archive('selected'), selected);
  for (const [name,bytes] of [...originalDesktopBridges,[desktopIpcSource,fs.readFileSync(path.join(root,desktopIpcSource))]]) {
    const file = path.join(stage,name);
    fs.writeFileSync(file,bytes);
    archivedFiles.push(name);
    try {
      assert.throws(() => verifyPackedReadSidecar(archive('restored-' + path.basename(name)),selected),
        /retained an Electron-only desktop bridge/);
    } finally {
      archivedFiles.pop();
      fs.unlinkSync(file);
    }
  }
  fs.writeFileSync(path.join(stage,workStatusMarker),stockStatusDeclaration);
  fs.writeFileSync(workStatusLegacyFile,statusLegacyBytes);
  fs.writeFileSync(workSummaryFile,originalWorkSummaryBytes);
  const selectedStatus = stagePackagedWorkStatusOwnership({...workStatusInputs,installedReadOwnership:ownership});
  const selectedSkills = {...selected,installedWorkStatusOwnership:selectedStatus};
  const selectedSkillBytes = fs.readFileSync(workSummaryFile);
  assert.doesNotMatch(selectedSkillBytes.toString(),/\b(?:projectSkill|projectSkillResult|readAdmittedNativeProjectSkill)\b/);
  const selectedSkillExports = probe(`console.log(JSON.stringify(Object.keys(await import('./${workSummaryAdapter}'))));`);
  assert.deepEqual(JSON.parse(selectedSkillExports.stdout),JSON.parse(selectedExports.stdout)
    .filter(name => !legacyReadAdapters.includes(name)));
  assert.doesNotMatch(selectedSkillBytes.toString(),/\b(?:MAX_ARTIFACT|withPinnedOrdinarySource|canonicalBlob|readAdmittedNativeArtifact|artifact)\b/);
  const artifactBody = originalWorkSummaryBytes.toString().match(/^async function readAdmittedNativeArtifact\([\s\S]+?^\}/m)?.[0];
  assert(artifactBody,'the stock artifact effect must be present in the original helper');
  const restoredArtifactBytes = Buffer.concat([selectedSkillBytes,Buffer.from('\n' + artifactBody + '\n')]);
  archivedFiles.push(workStatusMarker,workSummaryAdapter);
  try {
    verifyPackedReadSidecar(archive('selected-read-adapters'),selectedSkills);
    for (const [label,bytes] of [['stock',originalWorkSummaryBytes],['partial',selectedWorkSummaryBytes],
      ['artifact-only',restoredArtifactBytes]]) {
      fs.writeFileSync(workSummaryFile,bytes);
      assert.throws(() => verifyPackedReadSidecar(archive('selected-read-adapters-' + label),selectedSkills),
        /installed shared helper without legacy Work Summary or project skill or Read artifact.*mismatch/);
    }
  } finally {
    archivedFiles.splice(-2);
    fs.writeFileSync(workSummaryFile,selectedWorkSummaryBytes);
  }
  for (const [name, bytes] of [...originalModules, [removedProjection, Buffer.from('inert obsolete projection')]]) {
    const file = path.join(stage, name);
    fs.mkdirSync(path.dirname(file), { recursive: true });
    fs.writeFileSync(file, bytes);
    archivedFiles.push(name);
    assert.throws(() => verifyPackedReadSidecar(archive('restored-' + path.basename(name)), selected),
      /retained a legacy Read module or read-selection payload/);
    archivedFiles.pop();
    fs.unlinkSync(file);
  }
  assert.throws(() => verifyPackedReadSidecar(path.join(temp, 'selected.tgz'), receipts), /ownership declaration.*mismatch/,
    'an unselected receipt cannot bless a selected declaration');
  const selectedDeclaration = fs.readFileSync(moduleFile);
  fs.writeFileSync(moduleFile, original);
  assert.throws(() => verifyPackedReadSidecar(archive('unselected-declaration'), selected), /ownership declaration.*mismatch/);
  fs.writeFileSync(moduleFile, selectedDeclaration);
  assert.throws(() => verifyPackedReadSidecar(path.join(temp, 'selected.tgz'), {
    ...selected, installedReadOwnership: { ...ownership, sha256: '0'.repeat(64) }
  }), /invalid Read declaration receipt/);
  const missing = archivedFiles.shift();
  assert.throws(() => verifyPackedReadSidecar(archive('missing-declaration'), selected), /exactly the expected/);
  archivedFiles.unshift(missing);

  // The separate DEB packer uses this same declaration module, not a second
  // selector. This checks selection only, not an installed DEB process proof.
  const npmDeclaration = fs.readFileSync(moduleFile);
  fs.writeFileSync(moduleFile, "export const INSTALLED_READ_OWNER = 'linux-x64-deb-rust';\n");
  probe(`import assert from 'node:assert/strict';
    const {isInstalledRustBinding} = await import('./src/mcp/installedRustActions.runtime.js');
    assert.equal(isInstalledRustBinding('relai_read'), true);
    assert.equal(isInstalledRustBinding('relai_snapshot'), false);`);
  fs.writeFileSync(moduleFile, npmDeclaration);
  for (const [index, name] of legacyEffects.entries()) {
    const file = path.join(stage, name);
    fs.writeFileSync(file, originalEffects.get(name));
    assert.throws(() => verifyPackedReadSidecar(archive('restored-legacy-' + index), selected),
      /oversized or empty native Read archive entry/, 'selected archives cannot retain a legacy effect body');
    const changed = Buffer.from(selectedEffects.get(name)); changed[0] ^= 1;
    fs.writeFileSync(file, changed);
    assert.throws(() => verifyPackedReadSidecar(archive('changed-tripwire-' + index), selected), /tripwire.*mismatch/);
    fs.writeFileSync(file, selectedEffects.get(name));
  }
  for (const source of [legacyReadSource, readBudgetSource]) {
    fs.copyFileSync(path.join(root, source), path.join(stage, source));
    archivedFiles.push(source);
    assert.throws(() => verifyPackedReadSidecar(archive('raw-' + path.basename(source)), selected),
      /retained a legacy Read TypeScript body/);
    archivedFiles.pop();
    fs.unlinkSync(path.join(stage, source));
  }

  const snapshotMarker = 'src/mcp/installedSnapshotOwnership.js';
  const snapshotBridge = 'src/bridge/snapshot.js';
  const snapshotManifests = 'src/bridge/snapshotManifests.js';
  const originalManifest = fs.readFileSync(path.join(stage, snapshotManifests));
  const originalSnapshot = fs.readFileSync(path.join(stage, snapshotBridge));
  assert.throws(() => stagePackagedSnapshotOwnership({stagingRoot:stage, nativeAction:
    {...receipts.nativeAction, sha256:'0'.repeat(64)}}), /canonical/);
  assert.deepEqual(fs.readFileSync(path.join(stage, snapshotBridge)), originalSnapshot);
  const installedSnapshotOwnership = stagePackagedSnapshotOwnership({stagingRoot:stage,nativeAction:receipts.nativeAction});
  const withSnapshot = {...selected, installedSnapshotOwnership};
  assert(!fs.existsSync(path.join(stage, snapshotManifests)));
  assert.match(fs.readFileSync(path.join(stage, snapshotBridge), 'utf8'), /LEGACY_SNAPSHOT_OWNER_REMOVED/);
  archivedFiles.push(snapshotMarker, snapshotBridge);
  verifyPackedReadSidecar(archive('snapshot'), withSnapshot);
  const skillDiscovery = 'src/skillDiscovery.js';
  const skillFile = path.join(stage, skillDiscovery);
  const skillBytes = fs.readFileSync(skillFile);
  const withSkillsRetired = {...withSnapshot, installedWorkContextOwnership:workContextDeclaration};
  for (const role of [withSnapshot, {...withSkillsRetired, installedReadOwnership:unselected},
    {...withSkillsRetired, installedSnapshotOwnership:undefined}]) {
    retirePackagedSkillDiscovery(stage, role);
    assert.deepEqual(fs.readFileSync(skillFile), skillBytes, 'a partial selection must retain the Node dependency');
  }
  archivedFiles.push(workContextMarker, skillDiscovery);
  assert.throws(() => verifyPackedReadSidecar(archive('legacy-skills-retained'), withSkillsRetired),
    /retained legacy skill discovery/);
  fs.writeFileSync(skillFile, 'altered staged bytes');
  assert.throws(() => retirePackagedSkillDiscovery(stage, withSkillsRetired), /unexpected staged legacy skill discovery/);
  fs.writeFileSync(skillFile, skillBytes);
  retirePackagedSkillDiscovery(stage, withSkillsRetired);
  assert.equal(fs.existsSync(skillFile), false, 'the fully selected package physically removes legacy skill discovery');
  archivedFiles.pop();
  verifyPackedReadSidecar(archive('legacy-skills-retired'), withSkillsRetired);
  probe("await import('./src/tools/handlers.js');");
  archivedFiles.pop();
  fs.writeFileSync(path.join(stage, snapshotManifests), originalManifest);
  archivedFiles.push(snapshotManifests);
  assert.throws(() => verifyPackedReadSidecar(archive('snapshot-restored'), withSnapshot), /legacy Snapshot/);
  archivedFiles.pop();
  fs.unlinkSync(path.join(stage, snapshotManifests));
  const tripwire = fs.readFileSync(path.join(stage, snapshotBridge));
  fs.writeFileSync(path.join(stage, snapshotBridge), originalSnapshot);
  assert.throws(() => verifyPackedReadSidecar(archive('snapshot-restored-owner'), withSnapshot), /tripwire|oversized/);
  fs.writeFileSync(path.join(stage, snapshotBridge), tripwire);

  const processMarker = 'src/mcp/installedProcessListOwnership.js';
  const processBridge = 'src/bridge/legacyProcessList.js';
  const originalList = fs.readFileSync(path.join(stage, processBridge));
  assert.throws(() => stagePackagedProcessListOwnership({stagingRoot:stage,
    nativeAction:{...receipts.nativeAction, sha256:'0'.repeat(64)}}), /canonical/);
  assert.deepEqual(fs.readFileSync(path.join(stage, processBridge)), originalList);
  const installedProcessListOwnership = stagePackagedProcessListOwnership({stagingRoot:stage,nativeAction:receipts.nativeAction});
  const withList = {...withSnapshot, installedProcessListOwnership};
  const listTripwire = fs.readFileSync(path.join(stage, processBridge));
  assert.match(listTripwire.toString(), /LEGACY_PROCESS_LIST_OWNER_REMOVED/);
  assert.doesNotMatch(listTripwire.toString(), /projectNativeProcessList|buildProcessList|import /);
  archivedFiles.push(processMarker, processBridge);
  verifyPackedReadSidecar(archive('process-list'), withList);
  fs.writeFileSync(path.join(stage, processBridge), originalList);
  assert.throws(() => verifyPackedReadSidecar(archive('process-list-restored'), withList), /tripwire|oversized/);
  fs.writeFileSync(path.join(stage, processBridge), listTripwire);
  const processReadMarker = 'src/mcp/installedProcessReadOwnership.js';
  const processReadBridge = 'src/bridge/legacyProcessRead.js';
  const originalRead = fs.readFileSync(path.join(stage, processReadBridge));
  assert.throws(() => stagePackagedProcessReadOwnership({stagingRoot:stage,
    nativeAction:{...receipts.nativeAction, sha256:'0'.repeat(64)}}), /canonical/);
  assert.deepEqual(fs.readFileSync(path.join(stage, processReadBridge)), originalRead);
  const installedProcessReadOwnership = stagePackagedProcessReadOwnership({stagingRoot:stage,nativeAction:receipts.nativeAction});
  const withProcessRead = {...withList, installedProcessReadOwnership};
  const readTripwire = fs.readFileSync(path.join(stage, processReadBridge));
  assert.match(readTripwire.toString(), /LEGACY_PROCESS_READ_OWNER_REMOVED/);
  assert.doesNotMatch(readTripwire.toString(), /readLogRange|processSnapshot|import /);
  archivedFiles.push(processReadMarker, processReadBridge);
  verifyPackedReadSidecar(archive('process-read'), withProcessRead);
  fs.writeFileSync(path.join(stage, processReadBridge), originalRead);
  assert.throws(() => verifyPackedReadSidecar(archive('process-read-restored'), withProcessRead), /tripwire|oversized/);
  fs.writeFileSync(path.join(stage, processReadBridge), readTripwire);

  const writeMarker = 'src/mcp/installedProcessWriteOwnership.js';
  const writeLegacy = 'src/bridge/legacyProcessWrite.js';
  const legacyWriter = path.join(stage,writeLegacy);
  const writeLegacyBytes = fs.readFileSync(legacyWriter);
  const writeInputs = {stagingRoot:stage,nativeAction:receipts.nativeAction};
  fs.writeFileSync(legacyWriter,'tampered');
  assert.throws(() => stagePackagedProcessWriteOwnership(writeInputs), /does not match its owner/);
  fs.writeFileSync(legacyWriter,writeLegacyBytes);
  const installedProcessWriteOwnership = stagePackagedProcessWriteOwnership(writeInputs);
  const withProcessWrite = {...withProcessRead,installedProcessWriteOwnership};
  assert.equal(installedProcessWriteOwnership.selected,true);
  assert(!fs.existsSync(legacyWriter));
  archivedFiles.push(writeMarker);
  verifyPackedReadSidecar(archive('process-write'),withProcessWrite);
  fs.writeFileSync(legacyWriter,writeLegacyBytes);
  archivedFiles.push(writeLegacy);
  assert.throws(() => verifyPackedReadSidecar(archive('process-write-restored'),withProcessWrite));
  archivedFiles.pop();
  fs.unlinkSync(legacyWriter);

  const processStartMarker = 'src/mcp/installedProcessStartOwnership.js';
  const processStartLegacy = 'src/bridge/legacyProcessStart.js';
  const legacyStart = path.join(stage,processStartLegacy);
  const processStartLegacyBytes = fs.readFileSync(legacyStart);
  const startInputs = {stagingRoot:stage,nativeAction:receipts.nativeAction};
  fs.writeFileSync(legacyStart,'tampered');
  assert.throws(() => stagePackagedProcessStartOwnership(startInputs), /does not match its owner/);
  fs.writeFileSync(legacyStart,processStartLegacyBytes);
  const installedProcessStartOwnership = stagePackagedProcessStartOwnership(startInputs);
  const withProcessStart = {...withProcessWrite,installedProcessStartOwnership};
  assert.equal(installedProcessStartOwnership.selected,true);
  assert(!fs.existsSync(legacyStart));
  archivedFiles.push(processStartMarker);
  verifyPackedReadSidecar(archive('process-start'),withProcessStart);
  fs.writeFileSync(legacyStart,processStartLegacyBytes);
  archivedFiles.push(processStartLegacy);
  assert.throws(() => verifyPackedReadSidecar(archive('process-start-restored'),withProcessStart));
  archivedFiles.pop();
  fs.unlinkSync(legacyStart);

  const processStopMarker = 'src/mcp/installedProcessStopOwnership.js';
  const processStopLegacy = 'src/bridge/legacyProcessStop.js';
  const legacyController = path.join(stage,processStopLegacy);
  const processStopLegacyBytes = fs.readFileSync(legacyController);
  const stopInputs = {stagingRoot:stage,nativeAction:receipts.nativeAction};
  fs.writeFileSync(legacyController,'tampered');
  assert.throws(() => stagePackagedProcessStopOwnership(stopInputs), /does not match its owner/);
  fs.writeFileSync(legacyController,processStopLegacyBytes);
  const installedProcessStopOwnership = stagePackagedProcessStopOwnership(stopInputs);
  const withProcessStop = {...withProcessStart,installedProcessStopOwnership};
  assert.equal(installedProcessStopOwnership.selected,true);
  assert(!fs.existsSync(legacyController));
  archivedFiles.push(processStopMarker);
  verifyPackedReadSidecar(archive('process-stop'),withProcessStop);
  fs.writeFileSync(legacyController,processStopLegacyBytes);
  archivedFiles.push(processStopLegacy);
  assert.throws(() => verifyPackedReadSidecar(archive('process-stop-restored'),withProcessStop));
  archivedFiles.pop();
  fs.unlinkSync(legacyController);

  const replayMarker = 'src/mcp/installedReplayOwnership.js';
  const replayEffect = 'src/legacyReviewReplay.js';
  const replayHelper = 'src/bridge/legacyNativeReplay.js';
  const checksum = 'src/bridge/reviewReplayChecksum.js';
  const originalChecksum = fs.readFileSync(path.join(stage, checksum));
  const originalReplay = fs.readFileSync(path.join(stage, replayEffect));
  const issuerPath = path.join(stage, 'src/reviewCheckpointIssuer.js');
  const issuerBytes = fs.readFileSync(issuerPath);
  const publicDiffPath = path.join(stage, 'src/bridge/legacyPublicDiff.js');
  const publicDiffBytes = fs.readFileSync(publicDiffPath);
  const runPath = path.join(stage, 'src/bridge/legacyTidyRun.js');
  const runBytes = fs.readFileSync(runPath);
  const tidyPath = path.join(stage, 'src/bridge/legacyTidyPlan.js');
  const tidyBytes = fs.readFileSync(tidyPath);
  assert.throws(() => stagePackagedReplayOwnership({stagingRoot:stage,
    nativeAction:{...receipts.nativeAction,sha256:'0'.repeat(64)}}), /canonical/);
  assert.deepEqual(fs.readFileSync(path.join(stage, replayEffect)), originalReplay);
  const installedReplayOwnership = stagePackagedReplayOwnership({stagingRoot:stage,nativeAction:receipts.nativeAction});
  const withReplay = {...withProcessStop, installedReplayOwnership};
  const issuerStub = fs.readFileSync(issuerPath);
  assert.match(issuerStub.toString(), /LEGACY_CHECKPOINT_OWNER_REMOVED/);
  assert.doesNotMatch(issuerStub.toString(), /import|writeJsonAtomic|randomBytes/);
  assert(!fs.existsSync(path.join(stage, checksum)));
  const publicDiffStub = fs.readFileSync(publicDiffPath);
  assert.match(publicDiffStub.toString(), /LEGACY_PUBLIC_DIFF_OWNER_REMOVED/);
  assert.doesNotMatch(publicDiffStub.toString(), /import|relaiDiff|review\.js/);
  archivedFiles.push(replayMarker, replayEffect, replayHelper, 'src/reviewCheckpointIssuer.js',
    'src/bridge/legacyPublicDiff.js', 'src/bridge/legacyTidyRun.js', 'src/bridge/legacyTidyPlan.js');
  verifyPackedReadSidecar(archive('replay-owned'), withReplay);
  const runStub = fs.readFileSync(runPath);
  assert.match(runStub.toString(), /LEGACY_TIDY_RUN_OWNER_REMOVED/);
  assert.doesNotMatch(runStub.toString(), /import|rmSync|clearTidyFiles|preflightTidyCandidates/);
  fs.writeFileSync(runPath,runBytes);
  assert.throws(() => verifyPackedReadSidecar(archive('legacy-tidy-run'),withReplay), /tripwire|oversized/);
  fs.writeFileSync(runPath,runStub);
  const tidyStub = fs.readFileSync(tidyPath);
  assert.match(tidyStub.toString(), /LEGACY_TIDY_PLAN_OWNER_REMOVED/);
  assert.doesNotMatch(tidyStub.toString(), /import|writeJsonAtomic|randomBytes/);
  fs.writeFileSync(tidyPath, tidyBytes);
  assert.throws(() => verifyPackedReadSidecar(archive('legacy-tidy-plan'),withReplay), /tripwire|oversized/);
  fs.writeFileSync(tidyPath, tidyStub);
  fs.writeFileSync(publicDiffPath, publicDiffBytes);
  assert.throws(() => verifyPackedReadSidecar(archive('legacy-public-diff'),withReplay), /tripwire|oversized/);
  fs.writeFileSync(publicDiffPath, publicDiffStub);
  fs.writeFileSync(issuerPath, issuerBytes);
  assert.throws(() => verifyPackedReadSidecar(archive('legacy-checkpoint'),withReplay), /tripwire|oversized/);
  fs.writeFileSync(issuerPath, issuerStub);
  for (const relative of [replayEffect,replayHelper]) {
    const bytes = fs.readFileSync(path.join(stage,relative),'utf8');
    assert.match(bytes, /LEGACY_REPLAY_OWNER_REMOVED/);
    assert.doesNotMatch(bytes, /import|verifyReviewReplayChecksum|runHelper/);
  }
  for (const name of [checksum, 'bin/relai-native/review-replay/project.wasm']) {
    fs.mkdirSync(path.dirname(path.join(stage,name)), {recursive:true});
    fs.writeFileSync(path.join(stage,name), originalChecksum);
    archivedFiles.push(name);
    assert.throws(() => verifyPackedReadSidecar(archive('restored-replay'), withReplay), /legacy Replay/);
    archivedFiles.pop();
    fs.unlinkSync(path.join(stage,name));
  }
  const replayStub = fs.readFileSync(path.join(stage,replayEffect));
  fs.writeFileSync(path.join(stage,replayEffect), originalReplay);
  assert.throws(() => verifyPackedReadSidecar(archive('legacy-replay'),withReplay), /tripwire|oversized/);
  fs.writeFileSync(path.join(stage,replayEffect), replayStub);

  const diagnosticFile = 'src/bridge/diagnosticsRunner.js';
  const originalDiagnostic = fs.readFileSync(path.join(stage, diagnosticFile));
  assert.throws(() => stagePackagedDiagnosticsOwnership({stagingRoot:stage,
    nativeAction:{...receipts.nativeAction, sha256:'0'.repeat(64)}}), /canonical/);
  assert.deepEqual(fs.readFileSync(path.join(stage, diagnosticFile)), originalDiagnostic);
  const installedDiagnosticsOwnership = stagePackagedDiagnosticsOwnership({stagingRoot:stage,nativeAction:receipts.nativeAction});
  const withDiagnostics = {...withReplay, installedDiagnosticsOwnership};
  const registeredDiagnostic = fs.readFileSync(path.join(stage, diagnosticFile));
  assert.equal(registeredDiagnostic.toString(), "export { relaiDiagnosticsRun } from '../mcp/installedDiagnostics.js';\n");
  archivedFiles.push(diagnosticFile);
  verifyPackedReadSidecar(archive('diagnostics'), withDiagnostics);
  fs.writeFileSync(path.join(stage, diagnosticFile), originalDiagnostic);
  assert.throws(() => verifyPackedReadSidecar(archive('diagnostics-restored'), withDiagnostics), /Diagnostics action|oversized/);
  fs.writeFileSync(path.join(stage, diagnosticFile), registeredDiagnostic);
  probe(`import assert from 'node:assert/strict';
    const bridge = await import('./src/bridge/diagnosticsRunner.js');
    const owner = await import('./src/mcp/installedDiagnostics.js');
    assert.equal(bridge.relaiDiagnosticsRun, owner.relaiDiagnosticsRun);
    await assert.rejects(bridge.relaiDiagnosticsRun({alias:'app'}, {}, {}, {}),
      {code:'NATIVE_DIAGNOSTICS_UNAVAILABLE', retryable:false});`);

  const checksFile = 'src/bridge/validation.js';
  const originalChecks = fs.readFileSync(path.join(stage, checksFile));
  assert.throws(() => stagePackagedChecksOwnership({stagingRoot:stage,
    nativeAction:{...receipts.nativeAction, sha256:'0'.repeat(64)}}), /canonical/);
  assert.deepEqual(fs.readFileSync(path.join(stage, checksFile)), originalChecks);
  const installedChecksOwnership = stagePackagedChecksOwnership({stagingRoot:stage,nativeAction:receipts.nativeAction});
  const withChecks = {...withDiagnostics, installedChecksOwnership};
  const registeredChecks = fs.readFileSync(path.join(stage, checksFile));
  assert.equal(registeredChecks.toString(), "export { relaiVerify } from '../mcp/installedChecks.js';\nexport { hasRequestedChecks } from './validationChecks.js';\n");
  archivedFiles.push(checksFile);
  verifyPackedReadSidecar(archive('checks'), withChecks);
  fs.writeFileSync(path.join(stage, checksFile), originalChecks);
  assert.throws(() => verifyPackedReadSidecar(archive('checks-restored'), withChecks), /Checks action|oversized/);
  fs.writeFileSync(path.join(stage, checksFile), registeredChecks);
  probe(`import assert from 'node:assert/strict';
    const bridge = await import('./src/bridge/validation.js');
    const owner = await import('./src/mcp/installedChecks.js');
    assert.equal(bridge.relaiVerify, owner.relaiVerify);
    assert.equal(bridge.normalizeVerifyChecks, undefined);
    const discovery = await import('./src/bridge/validationChecks.js');
    assert.deepEqual(Object.keys(discovery).sort(), ['discoverVerifyCandidates', 'hasRequestedChecks']);
    await assert.rejects(bridge.relaiVerify({alias:'app'}, {}, {}, {}),
      {code:'NATIVE_CHECKS_UNAVAILABLE', retryable:false});`);

  const httpFile = 'src/bridge/httpProbe.js', finiteHealth = 'src/bridge/legacyHttpHealth.js';
  const httpFiles = [httpFile,finiteHealth];
  const originalHttp = httpFiles.map(file => fs.readFileSync(path.join(stage,file)));
  assert.throws(() => stagePackagedHttpProbeOwnership({stagingRoot:stage,
    nativeAction:{...receipts.nativeAction,sha256:'0'.repeat(64)}}),/canonical/);
  for (const [i,file] of httpFiles.entries()) assert.deepEqual(fs.readFileSync(path.join(stage,file)),originalHttp[i]);
  const installedHttpProbeOwnership = stagePackagedHttpProbeOwnership({stagingRoot:stage,nativeAction:receipts.nativeAction});
  const withHttp = {...withChecks,installedHttpProbeOwnership};
  const registeredHttp = httpFiles.map(file => fs.readFileSync(path.join(stage,file)));
  assert.equal(registeredHttp[0].toString(),"export { relaiHttpProbe } from '../mcp/installedHttpProbe.js';\n");
  assert.match(registeredHttp[1].toString(),/LEGACY_HTTP_PROBE_OWNER_REMOVED/);
  assert.doesNotMatch(registeredHttp[1].toString(),/import|runHelper|probeReceipt|fetch/);
  archivedFiles.push(...httpFiles);
  verifyPackedReadSidecar(archive('http'),withHttp);
  for (const [i,file] of httpFiles.entries()) {
    fs.writeFileSync(path.join(stage,file),originalHttp[i]);
    assert.throws(() => verifyPackedReadSidecar(archive('http-restored-' + i),withHttp),/HTTP probe|oversized/);
    fs.writeFileSync(path.join(stage,file),registeredHttp[i]);
  }
  probe(`import assert from 'node:assert/strict';
    const bridge = await import('./src/bridge/httpProbe.js');
    const owner = await import('./src/mcp/installedHttpProbe.js');
    assert.equal(bridge.relaiHttpProbe,owner.relaiHttpProbe);
    assert.deepEqual(Object.keys(bridge),['relaiHttpProbe']);
    await assert.rejects(bridge.relaiHttpProbe({alias:'app'}, {}, {route:'/health'}, {}),
      {code:'NATIVE_HTTP_PROBE_UNAVAILABLE',retryable:false});`);


  const readinessFile = 'src/repository/intelligence/publicReadiness.js';
  const oldReadiness = fs.readFileSync(path.join(stage,readinessFile));
  assert.throws(() => stagePackagedInspectReadinessOwnership({stagingRoot:stage,
    nativeAction:{...receipts.nativeAction,sha256:'0'.repeat(64)}}),/canonical/);
  assert.deepEqual(fs.readFileSync(path.join(stage,readinessFile)),oldReadiness);
  const installedInspectReadinessOwnership = stagePackagedInspectReadinessOwnership({
    stagingRoot:stage,nativeAction:receipts.nativeAction});
  const withReadiness = {...withHttp, installedInspectReadinessOwnership};
  const registeredReadiness = fs.readFileSync(path.join(stage,readinessFile));
  assert.equal(registeredReadiness.toString(),"export { inspectReadiness } from '../../mcp/installedInspectReadiness.js';\n");
  archivedFiles.push(readinessFile);
  verifyPackedReadSidecar(archive('inspect-readiness'),withReadiness);
  fs.writeFileSync(path.join(stage,readinessFile),oldReadiness);
  assert.throws(() => verifyPackedReadSidecar(archive('inspect-readiness-restored'),withReadiness),/Inspect readiness|oversized/);
  fs.writeFileSync(path.join(stage,readinessFile),registeredReadiness);
  probe("import assert from 'node:assert/strict';"+
    "const reg = await import('./src/repository/intelligence/publicReadiness.js');"+
    "const owner = await import('./src/mcp/installedInspectReadiness.js');"+
    "assert.equal(reg.inspectReadiness,owner.inspectReadiness);"+
    "assert.deepEqual(Object.keys(reg),['inspectReadiness']);"+
    "await assert.rejects(reg.inspectReadiness({alias:'app'}, {}, {action:'diagnostics'}, {},()=>assert.fail('observed')), "+
    "{code:'NATIVE_INSPECT_READINESS_UNAVAILABLE',retryable:false});");

  const warmupOrder = [];
  const stock = await import('../src/computer/statusOwner.js');
  const stockRevoke = await stock.computerApp({alias:'probe'}, {}, {action:'revoke_app'}, {}, () => {
    warmupOrder.push('observe');
    return {app:'inert stock approval',member:true,apply(change,evict) {
      assert.deepEqual([change,evict],['delete',true]);
      warmupOrder.push('apply');
      return [];
    }};
  },() => warmupOrder.push('warmup'));
  assert.deepEqual(warmupOrder,['warmup','observe','apply']);
  assert.deepEqual(stockRevoke.approvedApps,[]);
  const computerFile = 'src/computer/statusOwner.js';
  const oldComputer = fs.readFileSync(path.join(stage,computerFile));
  assert.throws(() => stagePackagedComputerStatusOwnership({stagingRoot:stage,
    nativeAction:{...receipts.nativeAction,sha256:'0'.repeat(64)}}),/canonical/);
  assert.deepEqual(fs.readFileSync(path.join(stage,computerFile)),oldComputer);
  const installedComputerStatusOwnership = stagePackagedComputerStatusOwnership({
    stagingRoot:stage,nativeAction:receipts.nativeAction});
  const withComputer = {...withReadiness, installedComputerStatusOwnership};
  const registeredComputer = fs.readFileSync(path.join(stage,computerFile));
  assert.equal(registeredComputer.toString(),"export { computerStatus, computerStop, computerApp } from '../mcp/installedComputerStatus.js';\nexport async function renderComputerStatus() { throw new Error('LEGACY_COMPUTER_STATUS_OWNER_REMOVED'); }\n");
  archivedFiles.push(computerFile);
  verifyPackedReadSidecar(archive('computer-status'),withComputer);
  fs.writeFileSync(path.join(stage,computerFile),oldComputer);
  assert.throws(() => verifyPackedReadSidecar(archive('computer-status-restored'),withComputer),/Computer status|oversized/);
  fs.writeFileSync(path.join(stage,computerFile),registeredComputer);

  const displaysFile = 'src/computer/displaysOwner.js';
  const oldDisplays = fs.readFileSync(path.join(stage,displaysFile));
  assert.match(oldDisplays.toString(),/adapter\.listDisplays/);
  assert.throws(() => stagePackagedComputerDisplaysOwnership({stagingRoot:stage,
    nativeAction:{...receipts.nativeAction,sha256:'0'.repeat(64)}}),/canonical/);
  assert.deepEqual(fs.readFileSync(path.join(stage,displaysFile)),oldDisplays);
  const installedComputerDisplaysOwnership = stagePackagedComputerDisplaysOwnership({
    stagingRoot:stage,nativeAction:receipts.nativeAction});
  const withDisplays = {...withComputer,installedComputerDisplaysOwnership};
  const registeredDisplays = fs.readFileSync(path.join(stage,displaysFile));
  assert.equal(registeredDisplays.toString(),"export { computerDisplays } from '../mcp/installedComputerDisplays.js';\n");
  archivedFiles.push(displaysFile);
  verifyPackedReadSidecar(archive('computer-displays'),withDisplays);
  fs.writeFileSync(path.join(stage,displaysFile),oldDisplays);
  assert.throws(() => verifyPackedReadSidecar(archive('computer-displays-restored'),withDisplays),/Computer Displays|oversized/);
  fs.writeFileSync(path.join(stage,displaysFile),registeredDisplays);
  probe("import assert from 'node:assert/strict';"+
    "const reg = await import('./src/computer/displaysOwner.js');"+
    "const owner = await import('./src/mcp/installedComputerDisplays.js');"+
    "assert.equal(reg.computerDisplays,owner.computerDisplays);"+
    "assert.deepEqual(Object.keys(reg),['computerDisplays']);"+
    "await assert.rejects(reg.computerDisplays({alias:'app'}, {}, {action:'displays'}, {},{listDisplays:()=>assert.fail('fallback')}), "+
    "{code:'NATIVE_COMPUTER_DISPLAYS_UNAVAILABLE',retryable:false});");

  const batchFile = 'src/computer/batchOwner.js';
  const oldBatch = fs.readFileSync(path.join(stage,batchFile));
  assert.match(oldBatch.toString(),/batch does not support nested/);
  assert.throws(() => stagePackagedComputerBatchOwnership({stagingRoot:stage,
    nativeAction:{...receipts.nativeAction,sha256:'0'.repeat(64)}}),/canonical/);
  assert.deepEqual(fs.readFileSync(path.join(stage,batchFile)),oldBatch);
  const installedComputerBatchOwnership = stagePackagedComputerBatchOwnership({
    stagingRoot:stage,nativeAction:receipts.nativeAction});
  const withBatch = {...withDisplays,installedComputerBatchOwnership};
  const registeredBatch = fs.readFileSync(path.join(stage,batchFile));
  assert.equal(registeredBatch.toString(),"export { computerBatch } from '../mcp/installedComputerBatch.js';\n");
  archivedFiles.push(batchFile);
  verifyPackedReadSidecar(archive('computer-batch'),withBatch);
  fs.writeFileSync(path.join(stage,batchFile),oldBatch);
  assert.throws(() => verifyPackedReadSidecar(archive('computer-batch-restored'),withBatch),/Computer Batch|oversized/);
  fs.writeFileSync(path.join(stage,batchFile),registeredBatch);
  probe("import assert from 'node:assert/strict';"+
    "const reg = await import('./src/computer/batchOwner.js');"+
    "const owner = await import('./src/mcp/installedComputerBatch.js');"+
    "assert.equal(reg.computerBatch,owner.computerBatch);"+
    "assert.deepEqual(Object.keys(reg),['computerBatch']);"+
    "await assert.rejects(reg.computerBatch({alias:'app'}, {}, {action:'batch'}, {},{begin:()=>assert.fail('fallback')}), "+
    "{code:'NATIVE_COMPUTER_BATCH_UNAVAILABLE',retryable:false});");

  const browserFile = 'src/browser/statusOwner.js';
  const oldBrowser = fs.readFileSync(path.join(stage,browserFile));
  assert.throws(() => stagePackagedBrowserStatusOwnership({stagingRoot:stage,
    nativeAction:{...receipts.nativeAction,sha256:'0'.repeat(64)}}),/canonical/);
  assert.deepEqual(fs.readFileSync(path.join(stage,browserFile)),oldBrowser);
  const installedBrowserStatusOwnership = stagePackagedBrowserStatusOwnership({stagingRoot:stage,nativeAction:receipts.nativeAction});
  const withBrowser = {...withBatch,installedBrowserStatusOwnership};
  const registeredBrowser = fs.readFileSync(path.join(stage,browserFile));
  assert.equal(registeredBrowser.toString(),"export { browserStatus } from '../mcp/installedBrowserStatus.js';\n");
  archivedFiles.push(browserFile);
  verifyPackedReadSidecar(archive('browser-status'),withBrowser);
  fs.writeFileSync(path.join(stage,browserFile),oldBrowser);
  assert.throws(() => verifyPackedReadSidecar(archive('browser-status-restored'),withBrowser),/Browser status|oversized/);
  fs.writeFileSync(path.join(stage,browserFile),registeredBrowser);
  probe("import assert from 'node:assert/strict';"+
    "const reg = await import('./src/browser/statusOwner.js');"+
    "const owner = await import('./src/mcp/installedBrowserStatus.js');"+
    "assert.equal(reg.browserStatus,owner.browserStatus);"+
    "assert.deepEqual(Object.keys(reg),['browserStatus']);"+
    "await assert.rejects(reg.browserStatus({alias:'app'}, {}, {action:'status'}, {},{}), "+
    "{code:'NATIVE_BROWSER_STATUS_UNAVAILABLE',retryable:false});");

  const browserTabsFile = 'src/browser/tabsOwner.js';
  const oldTabs = fs.readFileSync(path.join(stage,browserTabsFile));
  assert.throws(() => stagePackagedBrowserTabsOwnership({stagingRoot:stage,
    nativeAction:{...receipts.nativeAction,sha256:'0'.repeat(64)}}),/canonical/);
  const installedBrowserTabsOwnership = stagePackagedBrowserTabsOwnership({stagingRoot:stage,nativeAction:receipts.nativeAction});
  const withTabs = {...withBrowser,installedBrowserTabsOwnership};
  const registeredTabs = fs.readFileSync(path.join(stage,browserTabsFile));
  assert.equal(registeredTabs.toString(),"export { browserTabs } from '../mcp/installedBrowserTabs.js';\n");
  archivedFiles.push(browserTabsFile);
  verifyPackedReadSidecar(archive('browser-tabs'),withTabs);
  fs.writeFileSync(path.join(stage,browserTabsFile),oldTabs);
  assert.throws(() => verifyPackedReadSidecar(archive('browser-tabs-restored'),withTabs),/Browser tabs|oversized/);
  fs.writeFileSync(path.join(stage,browserTabsFile),registeredTabs);

  const browserOpenTabFile = 'src/browser/openTabOwner.js';
  const oldOpenTab = fs.readFileSync(path.join(stage,browserOpenTabFile));
  assert.throws(() => stagePackagedBrowserOpenTabOwnership({stagingRoot:stage,
    nativeAction:{...receipts.nativeAction,sha256:'0'.repeat(64)}}),/canonical/);
  const installedBrowserOpenTabOwnership = stagePackagedBrowserOpenTabOwnership({stagingRoot:stage,nativeAction:receipts.nativeAction});
  const withOpenTab = {...withTabs,installedBrowserOpenTabOwnership};
  const registeredOpenTab = fs.readFileSync(path.join(stage,browserOpenTabFile));
  assert.equal(registeredOpenTab.toString(),"export { browserOpenTab } from '../mcp/installedBrowserOpenTab.js';\n");
  archivedFiles.push(browserOpenTabFile);
  verifyPackedReadSidecar(archive('browser-open-tab'),withOpenTab);
  fs.writeFileSync(path.join(stage,browserOpenTabFile),oldOpenTab);
  assert.throws(() => verifyPackedReadSidecar(archive('browser-open-tab-restored'),withOpenTab),/Browser Open Tab|oversized/);
  fs.writeFileSync(path.join(stage,browserOpenTabFile),registeredOpenTab);

  probe("import assert from 'node:assert/strict';"+
    "const reg = await import('./src/browser/openTabOwner.js');"+
    "const owner = await import('./src/mcp/installedBrowserOpenTab.js');"+
    "assert.equal(reg.browserOpenTab,owner.browserOpenTab);"+
    "assert.deepEqual(Object.keys(reg),['browserOpenTab']);");


  const closeTabFile = 'src/browser/closeTabOwner.js';
  const oldCloseTab = fs.readFileSync(path.join(stage,closeTabFile));
  assert.throws(() => stagePackagedBrowserCloseTabOwnership({stagingRoot:stage,
    nativeAction:{...receipts.nativeAction,sha256:'0'.repeat(64)}}),/canonical/);
  assert.deepEqual(fs.readFileSync(path.join(stage,closeTabFile)),oldCloseTab);
  const installedBrowserCloseTabOwnership = stagePackagedBrowserCloseTabOwnership({stagingRoot:stage,nativeAction:receipts.nativeAction});
  const withCloseTab = {...withOpenTab,installedBrowserCloseTabOwnership};
  const registeredCloseTab = fs.readFileSync(path.join(stage,closeTabFile));
  assert.equal(registeredCloseTab.toString(),"export { browserCloseTab } from '../mcp/installedBrowserCloseTab.js';\n");
  archivedFiles.push(closeTabFile);
  verifyPackedReadSidecar(archive('browser-close-tab'),withCloseTab);
  fs.writeFileSync(path.join(stage,closeTabFile),oldCloseTab);
  assert.throws(() => verifyPackedReadSidecar(archive('browser-close-tab-restored'),withCloseTab),/Browser Close Tab|oversized/);
  fs.writeFileSync(path.join(stage,closeTabFile),registeredCloseTab);
  const browserNavigateFile = 'src/browser/navigateOwner.js';
  const oldNavigate = fs.readFileSync(path.join(stage,browserNavigateFile));
  assert.throws(() => stagePackagedBrowserNavigateOwnership({stagingRoot:stage,
    nativeAction:{...receipts.nativeAction,sha256:'0'.repeat(64)}}),/canonical/);
  const installedBrowserNavigateOwnership = stagePackagedBrowserNavigateOwnership({stagingRoot:stage,nativeAction:receipts.nativeAction});
  const withNavigate = {...withCloseTab,installedBrowserNavigateOwnership};
  const registeredNavigate = fs.readFileSync(path.join(stage,browserNavigateFile));
  assert.equal(registeredNavigate.toString(),"export { browserNavigate } from '../mcp/installedBrowserNavigate.js';\n");
  archivedFiles.push(browserNavigateFile);
  verifyPackedReadSidecar(archive('browser-navigate'),withNavigate);
  fs.writeFileSync(path.join(stage,browserNavigateFile),oldNavigate);
  assert.throws(() => verifyPackedReadSidecar(archive('browser-navigate-restored'),withNavigate),/Browser navigate|oversized/);
  fs.writeFileSync(path.join(stage,browserNavigateFile),registeredNavigate);

  const browserHandoffFile = 'src/browser/handoffOwner.js';
  const oldHandoff = fs.readFileSync(path.join(stage,browserHandoffFile));
  assert.throws(() => stagePackagedBrowserHandoffOwnership({stagingRoot:stage,
    nativeAction:{...receipts.nativeAction,sha256:'0'.repeat(64)}}),/canonical/);
  const installedBrowserHandoffOwnership = stagePackagedBrowserHandoffOwnership({stagingRoot:stage,nativeAction:receipts.nativeAction});
  const withHandoff = {...withNavigate,installedBrowserHandoffOwnership};
  const registeredHandoff = fs.readFileSync(path.join(stage,browserHandoffFile));
  assert.equal(registeredHandoff.toString(),"export { browserHandoff } from '../mcp/installedBrowserHandoff.js';\n");
  archivedFiles.push(browserHandoffFile);
  verifyPackedReadSidecar(archive('browser-handoff'),withHandoff);
  fs.writeFileSync(path.join(stage,browserHandoffFile),oldHandoff);
  assert.throws(() => verifyPackedReadSidecar(archive('browser-handoff-restored'),withHandoff),/Browser handoff|oversized/);
  fs.writeFileSync(path.join(stage,browserHandoffFile),registeredHandoff);

  probe("import assert from 'node:assert/strict';"+
    "const reg = await import('./src/browser/handoffOwner.js');"+
    "const owner = await import('./src/mcp/installedBrowserHandoff.js');"+
    "assert.equal(reg.browserHandoff,owner.browserHandoff);"+
    "assert.deepEqual(Object.keys(reg),['browserHandoff']);"+
    "let attempts = 0;"+
    "await assert.rejects(reg.browserHandoff({alias:'app'}, {}, {action:'handoff'}, {}, "+
    "{check(){}, switchControl(){attempts++;}}), "+
    "{code:'NATIVE_BROWSER_HANDOFF_UNAVAILABLE',retryable:false});"+
    "assert.equal(attempts,0);");

  const browserSnapshotFile = 'src/browser/snapshotOwner.js';
  const oldBrowserSnapshot = fs.readFileSync(path.join(stage,browserSnapshotFile));
  assert.throws(() => stagePackagedBrowserSnapshotOwnership({stagingRoot:stage,
    nativeAction:{...receipts.nativeAction,sha256:'0'.repeat(64)}}),/canonical/);
  assert.deepEqual(fs.readFileSync(path.join(stage,browserSnapshotFile)),oldBrowserSnapshot);
  const installedBrowserSnapshotOwnership = stagePackagedBrowserSnapshotOwnership({stagingRoot:stage,nativeAction:receipts.nativeAction});
  const withBrowserSnapshot = {...withHandoff,installedBrowserSnapshotOwnership};
  const registeredBrowserSnapshot = fs.readFileSync(path.join(stage,browserSnapshotFile));
  assert.equal(registeredBrowserSnapshot.toString(),"export { browserSnapshot } from '../mcp/installedBrowserSnapshot.js';\n");
  archivedFiles.push(browserSnapshotFile);
  verifyPackedReadSidecar(archive('browser-snapshot'),withBrowserSnapshot);
  fs.writeFileSync(path.join(stage,browserSnapshotFile),oldBrowserSnapshot);
  assert.throws(() => verifyPackedReadSidecar(archive('browser-snapshot-restored'),withBrowserSnapshot),/Browser Snapshot|oversized/);
  fs.writeFileSync(path.join(stage,browserSnapshotFile),registeredBrowserSnapshot);

  const browserResumeFile = 'src/browser/resumeOwner.js';
  const oldResume = fs.readFileSync(path.join(stage,browserResumeFile));
  assert.throws(() => stagePackagedBrowserResumeOwnership({stagingRoot:stage,
    nativeAction:{...receipts.nativeAction,sha256:'0'.repeat(64)}}),/canonical/);
  const installedBrowserResumeOwnership = stagePackagedBrowserResumeOwnership({stagingRoot:stage,nativeAction:receipts.nativeAction});
  const withResume = {...withBrowserSnapshot,installedBrowserResumeOwnership};
  const registeredResume = fs.readFileSync(path.join(stage,browserResumeFile));
  assert.equal(registeredResume.toString(),"export { browserResume } from '../mcp/installedBrowserResume.js';\n");
  archivedFiles.push(browserResumeFile);
  verifyPackedReadSidecar(archive('browser-resume'),withResume);
  fs.writeFileSync(path.join(stage,browserResumeFile),oldResume);
  assert.throws(() => verifyPackedReadSidecar(archive('browser-resume-restored'),withResume),/Browser resume|oversized/);
  fs.writeFileSync(path.join(stage,browserResumeFile),registeredResume);

  probe("import assert from 'node:assert/strict';"+
    "const reg = await import('./src/browser/resumeOwner.js');"+
    "const owner = await import('./src/mcp/installedBrowserResume.js');"+
    "assert.equal(reg.browserResume,owner.browserResume);"+
    "assert.deepEqual(Object.keys(reg),['browserResume']);");

  const browserStartFile = 'src/browser/startOwner.js';
  const oldBrowserStart = fs.readFileSync(path.join(stage,browserStartFile));
  assert.throws(() => stagePackagedBrowserStartOwnership({stagingRoot:stage,
    nativeAction:{...receipts.nativeAction,sha256:'0'.repeat(64)}}),/canonical/);
  const startOwner = stagePackagedBrowserStartOwnership({stagingRoot:stage,nativeAction:receipts.nativeAction});
  const selectedBrowserStart = fs.readFileSync(path.join(stage,browserStartFile));
  assert.equal(selectedBrowserStart.toString(),"export { browserStart } from '../mcp/installedBrowserStart.js';\n");
  archivedFiles.push(browserStartFile);
  const withBrowserStart = {...withResume,installedBrowserStartOwnership:startOwner};
  verifyPackedReadSidecar(archive('browser-start'),withBrowserStart);
  fs.writeFileSync(path.join(stage,browserStartFile),oldBrowserStart);
  assert.throws(() => verifyPackedReadSidecar(archive('browser-start-restored'),withBrowserStart),/Browser Start|oversized/);
  fs.writeFileSync(path.join(stage,browserStartFile),selectedBrowserStart);

  const browserDownloadFile = 'src/browser/downloadOwner.js';
  const oldBrowserDownload = fs.readFileSync(path.join(stage,browserDownloadFile));
  assert.throws(() => stagePackagedBrowserDownloadOwnership({stagingRoot:stage,
    nativeAction:{...receipts.nativeAction,sha256:'0'.repeat(64)}}),/canonical/);
  const downloadOwner = stagePackagedBrowserDownloadOwnership({stagingRoot:stage,nativeAction:receipts.nativeAction});
  const selectedBrowserDownload = fs.readFileSync(path.join(stage,browserDownloadFile));
  assert.equal(selectedBrowserDownload.toString(),"export { browserDownload } from '../mcp/installedBrowserDownload.js';\n");
  archivedFiles.push(browserDownloadFile);
  const withBrowserDownload = {...withBrowserStart,installedBrowserDownloadOwnership:downloadOwner};
  verifyPackedReadSidecar(archive('browser-download'),withBrowserDownload);
  fs.writeFileSync(path.join(stage,browserDownloadFile),oldBrowserDownload);
  assert.throws(() => verifyPackedReadSidecar(archive('browser-download-restored'),withBrowserDownload),/Browser download|oversized/);
  fs.writeFileSync(path.join(stage,browserDownloadFile),selectedBrowserDownload);

  const uploadFile = 'src/browser/uploadOwner.js';
  const legacyUpload = fs.readFileSync(path.join(stage,uploadFile));
  assert.throws(() => stagePackagedBrowserUploadOwnership({stagingRoot:stage,
    nativeAction:{...receipts.nativeAction,sha256:'0'.repeat(64)}}),/canonical/);
  const installedBrowserUploadOwnership = stagePackagedBrowserUploadOwnership({stagingRoot:stage,nativeAction:receipts.nativeAction});
  const selectedUpload = fs.readFileSync(path.join(stage,uploadFile));
  assert.equal(selectedUpload.toString(),"export { browserUpload } from '../mcp/installedBrowserUpload.js';\n");
  const withBrowserUpload = {...withBrowserDownload,installedBrowserUploadOwnership};
  archivedFiles.push(uploadFile);
  verifyPackedReadSidecar(archive('browser-upload'),withBrowserUpload);
  fs.writeFileSync(path.join(stage,uploadFile),legacyUpload);
  assert.throws(() => verifyPackedReadSidecar(archive('browser-upload-restored'),withBrowserUpload),/Browser Upload|oversized/);
  fs.writeFileSync(path.join(stage,uploadFile),selectedUpload);

  const uiStopFile = 'src/computer/uiStopOwner.js';
  const oldUiStop = fs.readFileSync(path.join(stage,uiStopFile));
  assert.throws(() => stagePackagedUiStopOwnership({stagingRoot:stage,
    nativeAction:{...receipts.nativeAction,sha256:'0'.repeat(64)}}),/canonical/);
  assert.deepEqual(fs.readFileSync(path.join(stage,uiStopFile)),oldUiStop);
  fs.appendFileSync(path.join(stage,uiStopFile),'// unexpected viewport coordinator');
  assert.throws(() => stagePackagedUiStopOwnership({stagingRoot:stage,
    nativeAction:receipts.nativeAction}),/unexpected staged UI Stop owner/);
  fs.writeFileSync(path.join(stage,uiStopFile),oldUiStop);
  const browserScreenshotFile = 'src/browser/screenshotOwner.js';
  const oldBrowserScreenshot = fs.readFileSync(path.join(stage,browserScreenshotFile));
  assert.throws(() => stagePackagedBrowserScreenshotOwnership({stagingRoot:stage,
    nativeAction:{...receipts.nativeAction,sha256:'0'.repeat(64)}}),/canonical/);
  const screenshotOwner = stagePackagedBrowserScreenshotOwnership({stagingRoot:stage,nativeAction:receipts.nativeAction});
  const selectedBrowserScreenshot = fs.readFileSync(path.join(stage,browserScreenshotFile));
  assert.equal(selectedBrowserScreenshot.toString(),"export { browserScreenshot } from '../mcp/installedBrowserScreenshot.js';\n");
  archivedFiles.push(browserScreenshotFile);
  const withBrowserScreenshot = {...withBrowserUpload,installedBrowserScreenshotOwnership:screenshotOwner};
  verifyPackedReadSidecar(archive('browser-screenshot'),withBrowserScreenshot);
  fs.writeFileSync(path.join(stage,browserScreenshotFile),oldBrowserScreenshot);
  assert.throws(() => verifyPackedReadSidecar(archive('browser-screenshot-restored'),withBrowserScreenshot),/Browser screenshot|oversized/);
  fs.writeFileSync(path.join(stage,browserScreenshotFile),selectedBrowserScreenshot);

  const browserInteractFile = 'src/browser/interactOwner.js';
  const stockBrowserInteract = fs.readFileSync(path.join(stage,browserInteractFile));
  assert.throws(() => stagePackagedBrowserInteractOwnership({stagingRoot:stage,
    nativeAction:{...receipts.nativeAction,sha256:'0'.repeat(64)}}),/canonical/);
  const interactOwner = stagePackagedBrowserInteractOwnership({stagingRoot:stage,nativeAction:receipts.nativeAction});
  const selectedBrowserInteract = fs.readFileSync(path.join(stage,browserInteractFile));
  assert.equal(selectedBrowserInteract.toString(),"export { browserInteract } from '../mcp/installedBrowserInteract.js';\n");
  archivedFiles.push(browserInteractFile);
  const withBrowserInteract = {...withBrowserScreenshot,installedBrowserInteractOwnership:interactOwner};
  verifyPackedReadSidecar(archive('browser-interact'),withBrowserInteract);
  fs.writeFileSync(path.join(stage,browserInteractFile),stockBrowserInteract);
  assert.throws(() => verifyPackedReadSidecar(archive('browser-interact-restored'),withBrowserInteract),/Browser Interact|oversized/);
  fs.writeFileSync(path.join(stage,browserInteractFile),selectedBrowserInteract);

  const installedUiStopOwnership = stagePackagedUiStopOwnership({stagingRoot:stage,nativeAction:receipts.nativeAction});
  const browserStopFile = 'src/browser/stopOwner.js';
  const oldBrowserStop = fs.readFileSync(path.join(stage,browserStopFile));
  assert.throws(() => stagePackagedBrowserStopOwnership({stagingRoot:stage,
    nativeAction:{...receipts.nativeAction,sha256:'0'.repeat(64)}}),/canonical/);
  const stopOwner = stagePackagedBrowserStopOwnership({stagingRoot:stage,nativeAction:receipts.nativeAction});
  const selectedBrowserStop = fs.readFileSync(path.join(stage,browserStopFile));
  assert.equal(selectedBrowserStop.toString(),"export { browserStop } from '../mcp/installedBrowserStop.js';\n");
  archivedFiles.push(browserStopFile);
  const withBrowserStop = {...withBrowserInteract,installedBrowserStopOwnership:stopOwner};
  verifyPackedReadSidecar(archive('browser-stop'),withBrowserStop);
  fs.writeFileSync(path.join(stage,browserStopFile),oldBrowserStop);
  assert.throws(() => verifyPackedReadSidecar(archive('browser-stop-restored'),withBrowserStop),/Browser Stop|oversized/);
  fs.writeFileSync(path.join(stage,browserStopFile),selectedBrowserStop);

  const withUiStop = {...withBrowserStop,installedUiStopOwnership};
  const registeredUiStop = fs.readFileSync(path.join(stage,uiStopFile));
  assert.equal(registeredUiStop.toString(),"export { uiConsole, uiInteract, uiNavigate, uiNetwork, uiReload, uiScreenshot, uiSnapshot, uiStart, uiStop, uiViewport } from '../mcp/installedUiStop.js';\n");
  archivedFiles.push(uiStopFile);
  verifyPackedReadSidecar(archive('ui-stop'),withUiStop);
  fs.writeFileSync(path.join(stage,uiStopFile),oldUiStop);
  assert.throws(() => verifyPackedReadSidecar(archive('ui-stop-restored'),withUiStop),/UI Stop|oversized/);
  fs.writeFileSync(path.join(stage,uiStopFile),registeredUiStop);
  probe("import assert from 'node:assert/strict';"+
    "const reg = await import('./src/computer/uiStopOwner.js');"+
    "const owner = await import('./src/mcp/installedUiStop.js');"+
    "assert.equal(reg.uiStop,owner.uiStop);"+
    "assert.equal(reg.uiViewport,owner.uiViewport);assert.equal(reg.uiSnapshot,owner.uiSnapshot);"+
    "assert.equal(reg.uiReload,owner.uiReload);"+
    "assert.equal(reg.uiScreenshot,owner.uiScreenshot);"+
    "assert.equal(reg.uiConsole,owner.uiConsole);assert.equal(reg.uiNetwork,owner.uiNetwork);assert.equal(reg.uiInteract,owner.uiInteract);assert.equal(reg.uiNavigate,owner.uiNavigate);assert.equal(reg.uiStart,owner.uiStart);"+
    "assert.deepEqual(Object.keys(reg),['uiConsole','uiInteract','uiNavigate','uiNetwork','uiReload','uiScreenshot','uiSnapshot','uiStart','uiStop','uiViewport']);"+
    "let attempts = 0; const sessionId = 'ui_' + 'a'.repeat(32);"+
    "const view = {action:'viewport',sessionId,width:901.875,height:733.25};"+
    "await assert.rejects(reg.uiViewport({alias:'app'}, {}, view, {authorizedWorkspaces:['app']}, "+
    "{sessionId,check(){},resize(){attempts++;}}), {code:'NATIVE_UI_VIEWPORT_UNAVAILABLE',retryable:false});"+
    "await assert.rejects(reg.uiSnapshot({alias:'app'}, {}, {action:'snapshot',sessionId}, {authorizedWorkspaces:['app']}, "+
    "{sessionId,check(){attempts++},capture(){attempts++}}), {code:'NATIVE_UI_SNAPSHOT_UNAVAILABLE',retryable:false});"+
    "await assert.rejects(reg.uiReload({alias:'app'}, {}, {action:'reload',sessionId}, {authorizedWorkspaces:['app']}, "+
    "{sessionId,check(){attempts++},reload(){attempts++}}), {code:'NATIVE_UI_RELOAD_UNAVAILABLE',retryable:false});"+
    "await assert.rejects(reg.uiScreenshot({alias:'app'}, {}, {action:'screenshot',sessionId}, {authorizedWorkspaces:['app']}, "+
    "{sessionId,check(){attempts++},captureImage(){attempts++}}), {code:'NATIVE_UI_SCREENSHOT_UNAVAILABLE',retryable:false});"+
    "await assert.rejects(reg.uiInteract({alias:'app'}, {}, {action:'interact',sessionId,interaction:'click',target:{by:'text',value:'Fixture'}}, {authorizedWorkspaces:['app']}, "+
    "{sessionId,check(){attempts++},checkTarget(){attempts++},interact(){attempts++}}), {code:'NATIVE_UI_INTERACT_UNAVAILABLE',retryable:false});"+
    "await assert.rejects(reg.uiConsole({alias:'app'}, {}, {action:'console',sessionId,clear:true}, {authorizedWorkspaces:['app']}, "+
    "{sessionId,check(){attempts++},take(){attempts++}}), {code:'NATIVE_UI_CONSOLE_UNAVAILABLE',retryable:false});"+
    "await assert.rejects(reg.uiNetwork({alias:'app'}, {}, {action:'network',sessionId,clear:true}, {authorizedWorkspaces:['app']}, "+
    "{sessionId,check(){attempts++},take(){attempts++}}), {code:'NATIVE_UI_NETWORK_UNAVAILABLE',retryable:false});"+
    "await assert.rejects(reg.uiNavigate({alias:'app'}, {}, {action:'navigate',sessionId,route:'/'}, {authorizedWorkspaces:['app']}, "+
    "{sessionId,origin:'http://127.0.0.1:123',check(){attempts++},navigate(){attempts++}}), {code:'NATIVE_UI_NAVIGATE_UNAVAILABLE',retryable:false});"+
    "await assert.rejects(reg.uiStart({alias:'app'}, {}, {action:'start',port:3000}, {authorizedWorkspaces:['app']}, "+
    "{allowedPortCount:1,check(){},launch(){attempts++;}}), {code:'NATIVE_UI_START_UNAVAILABLE',retryable:false});"+
    "assert.equal(attempts,0);"+
    "await assert.rejects(reg.uiStop({alias:'app'}, {}, {action:'stop'}, {},{}), "+
    "{code:'NATIVE_UI_STOP_UNAVAILABLE',retryable:false});");

  const symbolFile = 'src/repository/intelligence/publicSymbol.js';
  const oldSymbol = fs.readFileSync(path.join(stage,symbolFile));
  assert.throws(() => stagePackagedInspectSymbolOwnership({stagingRoot:stage,
    nativeAction:{...receipts.nativeAction,sha256:'0'.repeat(64)}}),/canonical/);
  assert.deepEqual(fs.readFileSync(path.join(stage,symbolFile)),oldSymbol);
  const installedInspectSymbolOwnership = stagePackagedInspectSymbolOwnership({stagingRoot:stage,nativeAction:receipts.nativeAction});
  const withSymbol = {...withUiStop,installedInspectSymbolOwnership};
  const registeredSymbol = fs.readFileSync(path.join(stage,symbolFile));
  assert.equal(registeredSymbol.toString(),"export { inspectSymbol } from '../../mcp/installedInspectSymbol.js';\n");
  archivedFiles.push(symbolFile);
  verifyPackedReadSidecar(archive('inspect-symbol'),withSymbol);
  fs.writeFileSync(path.join(stage,symbolFile),oldSymbol);
  assert.throws(() => verifyPackedReadSidecar(archive('inspect-symbol-restored'),withSymbol),/Inspect symbol|oversized/);
  fs.writeFileSync(path.join(stage,symbolFile),registeredSymbol);
  probe("import assert from 'node:assert/strict';"+
    "const reg = await import('./src/repository/intelligence/publicSymbol.js');"+
    "const owner = await import('./src/mcp/installedInspectSymbol.js');"+
    "assert.equal(reg.inspectSymbol,owner.inspectSymbol);"+
    "assert.deepEqual(Object.keys(reg),['inspectSymbol']);"+
    "await assert.rejects(reg.inspectSymbol({alias:'app'}, {}, {action:'symbol',symbol:'x'}, {},()=>assert.fail('observed')), "+
    "{code:'NATIVE_INSPECT_READINESS_UNAVAILABLE',retryable:false});");

  const traceFile = 'src/repository/intelligence/publicTrace.js';
  const oldTrace = fs.readFileSync(path.join(stage,traceFile));
  assert.throws(() => stagePackagedInspectTraceOwnership({stagingRoot:stage,
    nativeAction:{...receipts.nativeAction,sha256:'0'.repeat(64)}}),/canonical/);
  assert.deepEqual(fs.readFileSync(path.join(stage,traceFile)),oldTrace);
  const installedInspectTraceOwnership = stagePackagedInspectTraceOwnership({stagingRoot:stage,nativeAction:receipts.nativeAction});
  const withTrace = {...withSymbol,installedInspectTraceOwnership};
  const registeredTrace = fs.readFileSync(path.join(stage,traceFile));
  assert.equal(registeredTrace.toString(),"export { inspectTrace } from '../../mcp/installedInspectTrace.js';\n");
  archivedFiles.push(traceFile);
  verifyPackedReadSidecar(archive('inspect-trace'),withTrace);
  fs.writeFileSync(path.join(stage,traceFile),oldTrace);
  assert.throws(() => verifyPackedReadSidecar(archive('inspect-trace-restored'),withTrace),/Inspect trace|oversized/);
  fs.writeFileSync(path.join(stage,traceFile),registeredTrace);
  probe("import assert from 'node:assert/strict';"+
    "const reg = await import('./src/repository/intelligence/publicTrace.js');"+
    "const owner = await import('./src/mcp/installedInspectTrace.js');"+
    "assert.equal(reg.inspectTrace,owner.inspectTrace);"+
    "assert.deepEqual(Object.keys(reg),['inspectTrace']);"+
    "await assert.rejects(reg.inspectTrace({alias:'app'}, {}, {action:'trace',symbol:'x'}, {},()=>assert.fail('observed')), "+
    "{code:'NATIVE_INSPECT_READINESS_UNAVAILABLE',retryable:false});");

  const hoverFile = 'src/repository/intelligence/publicHover.js';
  const oldHover = fs.readFileSync(path.join(stage,hoverFile));
  assert.throws(() => stagePackagedInspectHoverOwnership({stagingRoot:stage,
    nativeAction:{...receipts.nativeAction,sha256:'0'.repeat(64)}}),/canonical/);
  assert.deepEqual(fs.readFileSync(path.join(stage,hoverFile)),oldHover);
  const installedInspectHoverOwnership = stagePackagedInspectHoverOwnership({stagingRoot:stage,nativeAction:receipts.nativeAction});
  const withHover = {...withTrace,installedInspectHoverOwnership};
  const registeredHover = fs.readFileSync(path.join(stage,hoverFile));
  assert.equal(registeredHover.toString(),"export { inspectHover } from '../../mcp/installedInspectHover.js';\n");
  archivedFiles.push(hoverFile);
  verifyPackedReadSidecar(archive('inspect-hover'),withHover);
  fs.writeFileSync(path.join(stage,hoverFile),oldHover);
  assert.throws(() => verifyPackedReadSidecar(archive('inspect-hover-restored'),withHover),/Inspect hover|oversized/);
  fs.writeFileSync(path.join(stage,hoverFile),registeredHover);
  probe("import assert from 'node:assert/strict';"+
    "const reg = await import('./src/repository/intelligence/publicHover.js');"+
    "const owner = await import('./src/mcp/installedInspectHover.js');"+
    "assert.equal(reg.inspectHover,owner.inspectHover);"+
    "assert.deepEqual(Object.keys(reg),['inspectHover']);"+
    "await assert.rejects(reg.inspectHover({alias:'app'}, {}, {action:'hover',path:'file.ts',line:1,column:1}, {},{observe:()=>assert.fail('observed')}), "+
    "{code:'NATIVE_INSPECT_READINESS_UNAVAILABLE',retryable:false});");

  const referencesFile = 'src/repository/intelligence/publicReferences.js';
  const oldReferences = fs.readFileSync(path.join(stage,referencesFile));
  assert.throws(() => stagePackagedInspectReferencesOwnership({stagingRoot:stage,
    nativeAction:{...receipts.nativeAction,sha256:'0'.repeat(64)}}),/canonical/);
  assert.deepEqual(fs.readFileSync(path.join(stage,referencesFile)),oldReferences);
  const installedInspectReferencesOwnership = stagePackagedInspectReferencesOwnership({stagingRoot:stage,nativeAction:receipts.nativeAction});
  const withReferences = {...withHover,installedInspectReferencesOwnership};
  const registeredReferences = fs.readFileSync(path.join(stage,referencesFile));
  assert.equal(registeredReferences.toString(),"export { inspectReferences } from '../../mcp/installedInspectReferences.js';\n");
  archivedFiles.push(referencesFile);
  verifyPackedReadSidecar(archive('inspect-references'),withReferences);
  fs.writeFileSync(path.join(stage,referencesFile),oldReferences);
  assert.throws(() => verifyPackedReadSidecar(archive('inspect-references-restored'),withReferences),/Inspect references|oversized/);
  fs.writeFileSync(path.join(stage,referencesFile),registeredReferences);
  probe("import assert from 'node:assert/strict';"+
    "const reg = await import('./src/repository/intelligence/publicReferences.js');"+
    "const owner = await import('./src/mcp/installedInspectReferences.js');"+
    "assert.equal(reg.inspectReferences,owner.inspectReferences);"+
    "assert.deepEqual(Object.keys(reg),['inspectReferences']);"+
    "assert.equal(reg.projectReferences,undefined);"+
    "await assert.rejects(reg.inspectReferences({alias:'app'}, {}, {action:'references',symbol:'name'}, {},{observe:()=>assert.fail('observed')}), "+
    "{code:'NATIVE_INSPECT_READINESS_UNAVAILABLE',retryable:false});"+
    "await assert.rejects(reg.inspectReferences({alias:'app'}, {}, {action:'references',path:'file.ts',line:1,column:1}, {},{observe:()=>assert.fail('observed')}), "+
    "{code:'NATIVE_INSPECT_READINESS_UNAVAILABLE',retryable:false});");

  const definitionFile = 'src/repository/intelligence/publicDefinition.js';
  const oldDefinition = fs.readFileSync(path.join(stage,definitionFile));
  assert.throws(() => stagePackagedInspectDefinitionOwnership({stagingRoot:stage,
    nativeAction:{...receipts.nativeAction,sha256:'0'.repeat(64)}}),/canonical/);
  assert.deepEqual(fs.readFileSync(path.join(stage,definitionFile)),oldDefinition);
  const installedInspectDefinitionOwnership = stagePackagedInspectDefinitionOwnership({stagingRoot:stage,nativeAction:receipts.nativeAction});
  const withDefinition = {...withHover,installedInspectDefinitionOwnership};
  const registeredDefinition = fs.readFileSync(path.join(stage,definitionFile));
  assert.equal(registeredDefinition.toString(),"export { inspectDefinition } from '../../mcp/installedInspectHover.js';\n");
  archivedFiles.push(definitionFile);
  verifyPackedReadSidecar(archive('inspect-definition'),withDefinition);
  fs.writeFileSync(path.join(stage,definitionFile),oldDefinition);
  assert.throws(() => verifyPackedReadSidecar(archive('inspect-definition-restored'),withDefinition),/Inspect definition|oversized/);
  fs.writeFileSync(path.join(stage,definitionFile),registeredDefinition);
  probe("import assert from 'node:assert/strict';"+
    "const reg = await import('./src/repository/intelligence/publicDefinition.js');"+
    "const owner = await import('./src/mcp/installedInspectHover.js');"+
    "assert.equal(reg.inspectDefinition,owner.inspectDefinition);"+
    "assert.deepEqual(Object.keys(reg),['inspectDefinition']);"+
    "await assert.rejects(reg.inspectDefinition({alias:'app'}, {}, {action:'definition',symbol:'x'}, {},{observe:()=>assert.fail('observed')}), "+
    "{code:'NATIVE_INSPECT_READINESS_UNAVAILABLE',retryable:false});");

  const implementationFile = 'src/repository/intelligence/publicImplementation.js';
  const oldImplementation = fs.readFileSync(path.join(stage,implementationFile));
  assert.throws(() => stagePackagedInspectImplementationOwnership({stagingRoot:stage,
    nativeAction:{...receipts.nativeAction,sha256:'0'.repeat(64)}}),/canonical/);
  assert.deepEqual(fs.readFileSync(path.join(stage,implementationFile)),oldImplementation);
  const installedInspectImplementationOwnership = stagePackagedInspectImplementationOwnership({stagingRoot:stage,nativeAction:receipts.nativeAction});
  const withImplementation = {...withDefinition,installedInspectImplementationOwnership};
  const registeredImplementation = fs.readFileSync(path.join(stage,implementationFile));
  assert.equal(registeredImplementation.toString(),"export { inspectImplementation } from '../../mcp/installedInspectHover.js';\n");
  archivedFiles.push(implementationFile);
  verifyPackedReadSidecar(archive('inspect-implementation'),withImplementation);
  fs.writeFileSync(path.join(stage,implementationFile),oldImplementation);
  assert.throws(() => verifyPackedReadSidecar(archive('inspect-implementation-restored'),withImplementation),/Inspect implementation|oversized/);
  fs.writeFileSync(path.join(stage,implementationFile),registeredImplementation);
  probe("import assert from 'node:assert/strict';"+
    "const reg = await import('./src/repository/intelligence/publicImplementation.js');"+
    "const owner = await import('./src/mcp/installedInspectHover.js');"+
    "assert.equal(reg.inspectImplementation,owner.inspectImplementation);"+
    "assert.deepEqual(Object.keys(reg),['inspectImplementation']);"+
    "await assert.rejects(reg.inspectImplementation({alias:'app'}, {}, {action:'implementation',symbol:'x'}, {},{observe:()=>assert.fail('observed')}), "+
    "{code:'NATIVE_INSPECT_READINESS_UNAVAILABLE',retryable:false});");
  const impactFile = 'src/repository/intelligence/publicImpact.js';
  const oldImpact = fs.readFileSync(path.join(stage,impactFile));
  assert.match(oldImpact.toString(),/projectImpact/);
  assert.throws(() => stagePackagedInspectImpactOwnership({stagingRoot:stage,
    nativeAction:{...receipts.nativeAction,sha256:'0'.repeat(64)}}),/canonical/);
  assert.deepEqual(fs.readFileSync(path.join(stage,impactFile)),oldImpact);
  const installedInspectImpactOwnership = stagePackagedInspectImpactOwnership({stagingRoot:stage,nativeAction:receipts.nativeAction});
  const withImpact = {...withImplementation,installedInspectImpactOwnership};
  const registeredImpact = fs.readFileSync(path.join(stage,impactFile));
  assert.equal(registeredImpact.toString(),"export { inspectImpact } from '../../mcp/installedInspectImpact.js';\n");
  archivedFiles.push(impactFile);
  verifyPackedReadSidecar(archive('inspect-impact'),withImpact);
  fs.writeFileSync(path.join(stage,impactFile),oldImpact);
  assert.throws(() => verifyPackedReadSidecar(archive('inspect-impact-restored'),withImpact),/Inspect impact|oversized/);
  fs.writeFileSync(path.join(stage,impactFile),registeredImpact);
  probe("import assert from 'node:assert/strict';"+
    "const reg = await import('./src/repository/intelligence/publicImpact.js');"+
    "const owner = await import('./src/mcp/installedInspectImpact.js');"+
    "assert.equal(reg.inspectImpact,owner.inspectImpact);"+
    "assert.deepEqual(Object.keys(reg),['inspectImpact']);"+
    "await assert.rejects(reg.inspectImpact({alias:'app'}, {}, {action:'impact',symbol:'x'}, {},()=>assert.fail('observed')), "+
    "{code:'NATIVE_INSPECT_READINESS_UNAVAILABLE',retryable:false});");
  const relatedFile = 'src/repository/intelligence/publicRelated.js';
  const oldRelated = fs.readFileSync(path.join(stage,relatedFile));
  assert.throws(() => stagePackagedInspectRelatedOwnership({stagingRoot:stage,
    nativeAction:{...receipts.nativeAction,sha256:'0'.repeat(64)}}),/canonical/);
  assert.deepEqual(fs.readFileSync(path.join(stage,relatedFile)),oldRelated);
  const installedInspectRelatedOwnership = stagePackagedInspectRelatedOwnership({stagingRoot:stage,nativeAction:receipts.nativeAction});
  const withRelated = {...withImpact,installedInspectRelatedOwnership};
  const registeredRelated = fs.readFileSync(path.join(stage,relatedFile));
  assert.equal(registeredRelated.toString(),"export { inspectRelated } from '../../mcp/installedInspectRelated.js';\n");
  archivedFiles.push(relatedFile);
  verifyPackedReadSidecar(archive('inspect-related'),withRelated);
  fs.writeFileSync(path.join(stage,relatedFile),oldRelated);
  assert.throws(() => verifyPackedReadSidecar(archive('inspect-related-restored'),withRelated),/Inspect related|oversized/);
  fs.writeFileSync(path.join(stage,relatedFile),registeredRelated);
  probe("import assert from 'node:assert/strict';"+
    "const reg = await import('./src/repository/intelligence/publicRelated.js');"+
    "const owner = await import('./src/mcp/installedInspectRelated.js');"+
    "assert.equal(reg.inspectRelated,owner.inspectRelated);"+
    "assert.deepEqual(Object.keys(reg),['inspectRelated']);"+
    "await assert.rejects(reg.inspectRelated({alias:'app'}, {}, {action:'related',query:'x'}, {},()=>assert.fail('observed')), "+
    "{code:'NATIVE_INSPECT_READINESS_UNAVAILABLE',retryable:false});");
  const architectureFile = 'src/repository/intelligence/publicArchitecture.js';
  const oldArchitecture = fs.readFileSync(path.join(stage,architectureFile));
  assert.throws(() => stagePackagedInspectArchitectureOwnership({stagingRoot:stage,
    nativeAction:{...receipts.nativeAction,sha256:'0'.repeat(64)}}),/canonical/);
  assert.deepEqual(fs.readFileSync(path.join(stage,architectureFile)),oldArchitecture);
  const installedInspectArchitectureOwnership = stagePackagedInspectArchitectureOwnership({stagingRoot:stage,nativeAction:receipts.nativeAction});
  const withArchitecture = {...withRelated,installedInspectArchitectureOwnership};
  const registeredArchitecture = fs.readFileSync(path.join(stage,architectureFile));
  assert.equal(registeredArchitecture.toString(),"export { inspectArchitecture } from '../../mcp/installedInspectArchitecture.js';\n");
  archivedFiles.push(architectureFile);
  verifyPackedReadSidecar(archive('inspect-architecture'),withArchitecture);
  fs.writeFileSync(path.join(stage,architectureFile),oldArchitecture);
  assert.throws(() => verifyPackedReadSidecar(archive('inspect-architecture-restored'),withArchitecture),/Inspect architecture|oversized/);
  fs.writeFileSync(path.join(stage,architectureFile),registeredArchitecture);
  probe("import assert from 'node:assert/strict';"+
    "const reg = await import('./src/repository/intelligence/publicArchitecture.js');"+
    "const owner = await import('./src/mcp/installedInspectArchitecture.js');"+
    "assert.equal(reg.inspectArchitecture,owner.inspectArchitecture);"+
    "assert.deepEqual(Object.keys(reg),['inspectArchitecture']);"+
    "await assert.rejects(reg.inspectArchitecture({alias:'app'}, {}, {action:'architecture'}, {},()=>assert.fail('observed')), "+
    "{code:'NATIVE_INSPECT_READINESS_UNAVAILABLE',retryable:false});");
  const auditFile = 'src/repository/intelligence/publicAudit.js';
  const oldAudit = fs.readFileSync(path.join(stage,auditFile));
  assert.match(oldAudit.toString(),/multi-source-audit-fast/);
  assert.match(oldAudit.toString(),/privateDiagnosticReadiness/);
  assert.throws(() => stagePackagedInspectAuditOwnership({stagingRoot:stage,
    nativeAction:{...receipts.nativeAction,sha256:'0'.repeat(64)}}),/canonical/);
  assert.deepEqual(fs.readFileSync(path.join(stage,auditFile)),oldAudit);
  const installedInspectAuditOwnership = stagePackagedInspectAuditOwnership({stagingRoot:stage,nativeAction:receipts.nativeAction});
  const withAudit = {...withArchitecture,installedInspectAuditOwnership};
  const registeredAudit = fs.readFileSync(path.join(stage,auditFile));
  assert.equal(registeredAudit.toString(),"export { inspectAudit } from '../../mcp/installedInspectAudit.js';\n");
  archivedFiles.push(auditFile);
  verifyPackedReadSidecar(archive('inspect-audit'),withAudit);
  fs.writeFileSync(path.join(stage,auditFile),oldAudit);
  assert.throws(() => verifyPackedReadSidecar(archive('inspect-audit-restored'),withAudit),/Inspect audit|oversized/);
  fs.writeFileSync(path.join(stage,auditFile),registeredAudit);
  probe("import assert from 'node:assert/strict';"+
    "const reg = await import('./src/repository/intelligence/publicAudit.js');"+
    "const owner = await import('./src/mcp/installedInspectAudit.js');"+
    "assert.equal(reg.inspectAudit,owner.inspectAudit);"+
    "assert.deepEqual(Object.keys(reg),['inspectAudit']);"+
    "await assert.rejects(reg.inspectAudit({alias:'app'}, {}, {action:'audit'}, {},()=>assert.fail('observed')), "+
    "{code:'NATIVE_INSPECT_READINESS_UNAVAILABLE',retryable:false});");
  const composeFile = 'src/tools/composition.js';
  const oldCompose = fs.readFileSync(path.join(stage,composeFile));
  assert.throws(() => stagePackagedComposeOwnership({stagingRoot:stage,
    nativeAction:{...receipts.nativeAction,sha256:'0'.repeat(64)}}),/canonical/);
  assert.deepEqual(fs.readFileSync(path.join(stage,composeFile)),oldCompose);
  const installedComposeOwnership = stagePackagedComposeOwnership({stagingRoot:stage,nativeAction:receipts.nativeAction});
  const withCompose = {...withAudit,installedComposeOwnership};
  const registeredCompose = fs.readFileSync(path.join(stage,composeFile));
  assert.equal(registeredCompose.toString(),"export { composeTools } from '../mcp/installedCompose.js';\n");
  archivedFiles.push(composeFile);
  verifyPackedReadSidecar(archive('compose'),withCompose);
  fs.writeFileSync(path.join(stage,composeFile),oldCompose);
  assert.throws(() => verifyPackedReadSidecar(archive('compose-restored'),withCompose),/Compose|oversized/);
  fs.writeFileSync(path.join(stage,composeFile),registeredCompose);
  probe("import assert from 'node:assert/strict';"+
    "const reg = await import('./src/tools/composition.js');"+
    "const owner = await import('./src/mcp/installedCompose.js');"+
    "assert.deepEqual(Object.keys(reg),['composeTools']);"+
    "assert.equal(reg.composeTools,owner.composeTools);"+
    "await assert.rejects(reg.composeTools({}, {code:'text(1)'}, {}), {code:'NATIVE_COMPOSE_UNAVAILABLE',retryable:false});");
  const semanticFile = 'src/repository/intelligence/publicSemantic.js';
  const oldSemantic = fs.readFileSync(path.join(stage,semanticFile));
  assert.match(oldSemantic.toString(),/reciprocalRankFusion/);
  assert.match(oldSemantic.toString(),/shouldDiffuseSemanticResults/);
  assert.throws(() => stagePackagedSemanticSearchOwnership({stagingRoot:stage,
    nativeAction:{...receipts.nativeAction,sha256:'0'.repeat(64)}}),/canonical/);
  assert.deepEqual(fs.readFileSync(path.join(stage,semanticFile)),oldSemantic);
  const installedSemanticSearchOwnership = stagePackagedSemanticSearchOwnership({stagingRoot:stage,nativeAction:receipts.nativeAction});
  const withSemantic = {...withCompose,installedSemanticSearchOwnership};
  const registeredSemantic = fs.readFileSync(path.join(stage,semanticFile));
  assert.equal(registeredSemantic.toString(),"export { runSemanticSearch } from '../../mcp/installedSemanticSearch.js';\n");
  archivedFiles.push(semanticFile);
  verifyPackedReadSidecar(archive('search-semantic'),withSemantic);
  fs.writeFileSync(path.join(stage,semanticFile),oldSemantic);
  assert.throws(() => verifyPackedReadSidecar(archive('search-semantic-restored'),withSemantic),/Semantic search|oversized/);
  fs.writeFileSync(path.join(stage,semanticFile),registeredSemantic);
  probe("import assert from 'node:assert/strict';"+
    "const reg = await import('./src/repository/intelligence/publicSemantic.js');"+
    "const owner = await import('./src/mcp/installedSemanticSearch.js');"+
    "assert.equal(reg.runSemanticSearch,owner.runSemanticSearch);"+
    "assert.deepEqual(Object.keys(reg),['runSemanticSearch']);"+
    "await assert.rejects(reg.runSemanticSearch({alias:'app'}, {}, {query:'needle'}, {}), "+
    "{code:'NATIVE_INSPECT_READINESS_UNAVAILABLE',retryable:false});");
  const commitFile = 'src/repo/publicCommit.js';
  const oldCommit = fs.readFileSync(path.join(stage,commitFile));
  assert.match(oldCommit.toString(),/beginGitIndexTransaction/);
  assert.throws(() => stagePackagedCommitOwnership({stagingRoot:stage,
    nativeAction:{...receipts.nativeAction,sha256:'0'.repeat(64)}}),/canonical/);
  assert.deepEqual(fs.readFileSync(path.join(stage,commitFile)),oldCommit);
  const rawCommit = fs.readFileSync(path.join(root,commitFile));
  assert.equal(sha(rawCommit),'01dbb98a6052b27354aba5f01da8eddd2e1f70f1d470e550997e1856c99ef263');
  assert.equal(sha(oldCommit),'1c493d94d732d83b959af9a86ffd8da177589f144a871f3e951190a7f16bba49');
  const changedCommit = Buffer.from(oldCommit.toString().replace('if (!statusBefore.ok)', 'if (statusBefore.ok)'));
  assert.notDeepEqual(changedCommit,oldCommit);
  for (const invalid of [rawCommit,changedCommit]) {
    fs.writeFileSync(path.join(stage,commitFile),invalid);
    assert.throws(() => stagePackagedCommitOwnership({stagingRoot:stage,nativeAction:receipts.nativeAction}),
      /unexpected staged Local commit owner/);
    assert.deepEqual(fs.readFileSync(path.join(stage,commitFile)),invalid);
  }
  fs.writeFileSync(path.join(stage,commitFile),oldCommit);
  const installedCommitOwnership = stagePackagedCommitOwnership({stagingRoot:stage,nativeAction:receipts.nativeAction});
  const withCommit = {...withSemantic,installedCommitOwnership};
  const registeredCommit = fs.readFileSync(path.join(stage,commitFile));
  assert.equal(registeredCommit.toString(),"export { commit } from '../mcp/installedCommit.js';\n");
  archivedFiles.push(commitFile);
  verifyPackedReadSidecar(archive('commit'),withCommit);
  fs.writeFileSync(path.join(stage,commitFile),oldCommit);
  assert.throws(() => verifyPackedReadSidecar(archive('commit-restored'),withCommit),/Local commit|oversized/);
  fs.writeFileSync(path.join(stage,commitFile),registeredCommit);
  probe("import assert from 'node:assert/strict';"+
    "const reg = await import('./src/repo/publicCommit.js');"+
    "const owner = await import('./src/mcp/installedCommit.js');"+
    "assert.equal(reg.commit,owner.commit);"+
    "assert.deepEqual(Object.keys(reg),['commit']);"+
    "await assert.rejects(reg.commit({alias:'app'}, {}, {action:'commit'}, {},{}), {code:'AUTHORIZATION_DENIED'});");

  const draftFile = 'src/repo/publicDraftPr.js';
  const oldDraft = fs.readFileSync(path.join(stage,draftFile));
  assert.match(oldDraft.toString(),/buildPrBodyFromFiles/);
  assert.throws(() => stagePackagedDraftPrOwnership({stagingRoot:stage,
    nativeAction:{...receipts.nativeAction,sha256:'0'.repeat(64)}}),/canonical/);
  assert.deepEqual(fs.readFileSync(path.join(stage,draftFile)),oldDraft);
  const installedDraftPrOwnership = stagePackagedDraftPrOwnership({stagingRoot:stage,nativeAction:receipts.nativeAction});
  const withDraft = {...withCommit,installedDraftPrOwnership};
  const registeredDraft = fs.readFileSync(path.join(stage,draftFile));
  assert.equal(registeredDraft.toString(),"export { draftPr } from '../mcp/installedDraftPr.js';\n");
  archivedFiles.push(draftFile);
  verifyPackedReadSidecar(archive('draft-pr'),withDraft);
  fs.writeFileSync(path.join(stage,draftFile),oldDraft);
  assert.throws(() => verifyPackedReadSidecar(archive('draft-pr-restored'),withDraft),/Local PR draft|oversized/);
  fs.writeFileSync(path.join(stage,draftFile),registeredDraft);
  probe("import assert from 'node:assert/strict';"+
    "const reg = await import('./src/repo/publicDraftPr.js');"+
    "const owner = await import('./src/mcp/installedDraftPr.js');"+
    "assert.equal(reg.draftPr,owner.draftPr);"+
    "assert.deepEqual(Object.keys(reg),['draftPr']);"+
    "await assert.rejects(reg.draftPr({alias:'app'}, {}, {action:'draft_pr'}, {},{}), {code:'AUTHORIZATION_DENIED'});");

  const pushFile = 'src/repo/publicPush.js';
  const oldPush = fs.readFileSync(path.join(stage,pushFile));
  assert.match(oldPush.toString(),/resolveGitPushTarget/);
  assert.throws(() => stagePackagedPushOwnership({stagingRoot:stage,
    nativeAction:{...receipts.nativeAction,sha256:'0'.repeat(64)}}),/canonical/);
  assert.deepEqual(fs.readFileSync(path.join(stage,pushFile)),oldPush);
  const installedPushOwnership = stagePackagedPushOwnership({stagingRoot:stage,nativeAction:receipts.nativeAction});
  const withPush = {...withDraft,installedPushOwnership};
  const registeredPush = fs.readFileSync(path.join(stage,pushFile));
  assert.equal(registeredPush.toString(),"export { pushBranch } from '../mcp/installedPush.js';\n");
  archivedFiles.push(pushFile);
  verifyPackedReadSidecar(archive('push'),withPush);
  fs.writeFileSync(path.join(stage,pushFile),oldPush);
  assert.throws(() => verifyPackedReadSidecar(archive('push-restored'),withPush),/Git Push|oversized/);
  fs.writeFileSync(path.join(stage,pushFile),registeredPush);
  probe("import assert from 'node:assert/strict';"+
    "const reg = await import('./src/repo/publicPush.js');"+
    "const owner = await import('./src/mcp/installedPush.js');"+
    "assert.equal(reg.pushBranch,owner.pushBranch);"+
    "assert.deepEqual(Object.keys(reg),['pushBranch']);"+
    "await assert.rejects(reg.pushBranch({alias:'app'}, {}, {action:'push'}, {},{}), {code:'AUTHORIZATION_DENIED'});");

  const restoreFile = 'src/bridge/restore.js';
  const oldRestore = fs.readFileSync(path.join(stage,restoreFile));
  assert.match(oldRestore.toString(),/normalizePaths/);
  assert.throws(() => stagePackagedRestoreOwnership({stagingRoot:stage,
    nativeAction:{...receipts.nativeAction,sha256:'0'.repeat(64)}}),/canonical/);
  assert.deepEqual(fs.readFileSync(path.join(stage,restoreFile)),oldRestore);
  const installedRestoreOwnership = stagePackagedRestoreOwnership({stagingRoot:stage,nativeAction:receipts.nativeAction});
  const withRestore = {...withPush,installedRestoreOwnership};
  const registeredRestore = fs.readFileSync(path.join(stage,restoreFile));
  assert.equal(registeredRestore.toString(),"export { relaiRestorePaths } from '../mcp/installedRestore.js';\n");
  archivedFiles.push(restoreFile);
  verifyPackedReadSidecar(archive('restore'),withRestore);
  fs.writeFileSync(path.join(stage,restoreFile),oldRestore);
  assert.throws(() => verifyPackedReadSidecar(archive('restore-restored'),withRestore),/Restore|oversized/);
  fs.writeFileSync(path.join(stage,restoreFile),registeredRestore);
  probe("import assert from 'node:assert/strict';"+
    "const reg = await import('./src/bridge/restore.js');"+
    "const owner = await import('./src/mcp/installedRestore.js');"+
    "assert.equal(reg.relaiRestorePaths,owner.relaiRestorePaths);"+
    "assert.deepEqual(Object.keys(reg),['relaiRestorePaths']);"+
    "await assert.rejects(reg.relaiRestorePaths({alias:'app'}, {}, {paths:['x']}, {}), {code:'AUTHORIZATION_DENIED'});");
  const editFile = 'src/bridge/editOwner.js';
  const oldEdit = fs.readFileSync(path.join(stage,editFile));
  assert.match(oldEdit.toString(),/assertSupportedEditForm/);
  assert.throws(() => stagePackagedEditOwnership({stagingRoot:stage,
    nativeAction:{...receipts.nativeAction,sha256:'0'.repeat(64)}}),/canonical/);
  assert.deepEqual(fs.readFileSync(path.join(stage,editFile)),oldEdit);
  const installedEditOwnership = stagePackagedEditOwnership({stagingRoot:stage,nativeAction:receipts.nativeAction});
  const withEdit = {...withRestore,installedEditOwnership};
  const registeredEdit = fs.readFileSync(path.join(stage,editFile));
  assert.equal(registeredEdit.toString(),"export { executeEdit } from '../mcp/installedEdit.js';\n");
  archivedFiles.push(editFile);
  verifyPackedReadSidecar(archive('edit'),withEdit);
  fs.writeFileSync(path.join(stage,editFile),oldEdit);
  assert.throws(() => verifyPackedReadSidecar(archive('edit-restored'),withEdit),/Edit|oversized/);
  fs.writeFileSync(path.join(stage,editFile),registeredEdit);
  probe("import assert from 'node:assert/strict';"+
    "const reg = await import('./src/bridge/editOwner.js');"+
    "const owner = await import('./src/mcp/installedEdit.js');"+
    "assert.equal(reg.executeEdit,owner.executeEdit);"+
    "assert.deepEqual(Object.keys(reg),['executeEdit']);"+
    "await assert.rejects(reg.executeEdit({alias:'app'}, {}, {path:'inert.txt',content:'not written'}, {}), {code:'AUTHORIZATION_DENIED'});");

  stagePackagedGoalPauseOwnership({stagingRoot:stage,nativeAction:receipts.nativeAction});
  // Feed this combined driver suite over stdin, not the platform's bounded argv.
  probe('await (' + checkInstalledDrains.toString() + ')();',0,true);

  // The selected flag survives binary loss after startup. Real production
  // custody and the selected dispatcher refuse before any child can run.
  probe(`import assert from 'node:assert/strict'; import fs from 'node:fs';
    const {registerHooks} = await import('node:module');
    const sentinel = 'data:text/javascript,' + encodeURIComponent(
      "export let starts = 0; export class Worker { constructor(){ starts++; throw new Error('unexpected guest'); } }");
    const guard = await import(sentinel);
    let linked = 0;
    const hooks = registerHooks({resolve(specifier,context,next) {
      if (specifier === 'node:worker_threads' && context.parentURL?.endsWith('/src/mcp/installedCompose.js')) {
        linked++;
        return {url:sentinel, shortCircuit:true};
      }
      return next(specifier,context);
    }});
    const {composeTools} = await import('./src/tools/composition.js').finally(() => hooks.deregister());
    assert.equal(linked,1);
    const actions = await import('./src/mcp/installedRustActions.runtime.js');
    const custody = await import('./src/nativeOrdinaryRead.js');
    const {createStdioPrincipal} = await import('./src/mcp/principal.runtime.js');
    const {bindInstalledStdioPrincipal} = await import('./src/mcp/installedActionProtocol.runtime.js');
    const config = {workspaces:{}};
    for (const args of [{}, {paths:['file']}, {skill:'named'}, {outputRef:'output'}, {asResource:true}])
      assert.equal(actions.isInstalledRustBinding('relai_read', args), true);
    assert.equal(actions.isInstalledRustBinding('relai_search'), false);
    assert.equal(actions.isInstalledRustBinding('relai_snapshot'), true);
    assert.equal(actions.isInstalledRustBinding('relai_process',{action:'list'}), true);
    assert.equal(actions.isInstalledRustBinding('relai_process',{action:'read'}), true);
    assert.equal(actions.isInstalledRustBinding('relai_process',{action:'write'}),true);
    assert.equal(actions.isInstalledRustBinding('relai_process',{action:'stop'}),true);
    assert.equal(actions.isInstalledRustBinding('relai_process',{action:'start'}),true);
    const {legacyProcessRead} = await import('./src/bridge/legacyProcessRead.js');
    assert.throws(() => legacyProcessRead(), error => error.code === 'LEGACY_PROCESS_READ_OWNER_REMOVED');
    const {legacyProcessList} = await import('./src/bridge/legacyProcessList.js');
    await assert.rejects(legacyProcessList(), error => error.code === 'LEGACY_PROCESS_LIST_OWNER_REMOVED');
    const checkpointId = 'review_abcdefghijklmnopqrstuvwx';
    for (const args of [{action:'checkpoint'}, {action:'replay'}, {checkpointId}, {action:'  ',checkpointId}])
      assert.equal(actions.isInstalledRustBinding('relai_changes', args), true);
    for (const args of [{action:'diff'}, {path:'x'}, {staged:true}, {}, {action:' diff '}])
      assert.equal(actions.isInstalledRustBinding('relai_changes', args), true);
    for (const args of [{action:'diff'}, {path:'x'}, {}, {action:' diff '}]) {
      assert.throws(() => actions.invokeInstalledDefaultAction(config,
        {method:'tools/call',tool:'relai_changes',arguments:args},{}),
        {code:'NATIVE_ACTION_OWNER_UNAVAILABLE'});
    }
    const {legacyTidyRun} = await import('./src/bridge/legacyTidyRun.js');
    assert.throws(() => legacyTidyRun(), {code:'LEGACY_TIDY_RUN_OWNER_REMOVED',retryable:false});
    const {legacyTidyPlan} = await import('./src/bridge/legacyTidyPlan.js');
    assert.throws(() => legacyTidyPlan(), {code:'LEGACY_TIDY_PLAN_OWNER_REMOVED',retryable:false});
    const {legacyPublicDiff} = await import('./src/bridge/legacyPublicDiff.js');
    assert.throws(() => legacyPublicDiff(), {code:'LEGACY_PUBLIC_DIFF_OWNER_REMOVED',retryable:false});
    for (const args of [{action:'tidy_run'}, {planId:'x'}, {action:'tidy_plan'}, {mode:'session_untracked'}, {maxCandidates:1.9}, {action:' tidy_plan '}]) {
      assert.equal(actions.isInstalledRustBinding('relai_changes',args),true);
      assert.throws(() => actions.invokeInstalledDefaultAction(config,
        {method:'tools/call',tool:'relai_changes',arguments:args},{}),
        {code:'NATIVE_ACTION_OWNER_UNAVAILABLE'});
      await assert.rejects(actions.invokeInstalledRustAction(config,
        {method:'tools/call',tool:'relai_changes',arguments:args},{}),{code:'NATIVE_ACTION_UNAVAILABLE'});
    }
    for (const args of [{action:'restore',paths:['x']}, {paths:['x']}]) {
      assert.equal(actions.isInstalledRustBinding('relai_changes',args),true);
      assert.throws(() => actions.invokeInstalledDefaultAction(config,
        {method:'tools/call',tool:'relai_changes',arguments:args},{}),{code:'NATIVE_ACTION_OWNER_UNAVAILABLE'});
      await assert.rejects(actions.invokeInstalledRustAction(config,
        {method:'tools/call',tool:'relai_changes',arguments:args},{}),{code:'NATIVE_ACTION_UNAVAILABLE'});
    }
    const legacy = await import('./src/reviewCheckpoints.js');
    assert.throws(() => legacy.createReviewCheckpoint(), {code:'LEGACY_CHECKPOINT_OWNER_REMOVED',retryable:false});
    assert.throws(() => legacy.replayReviewCheckpoint({}, {}, checkpointId), {code:'LEGACY_REPLAY_OWNER_REMOVED'});
    assert.throws(() => actions.invokeInstalledDefaultAction(config,
      {method:'tools/call',tool:'relai_snapshot',snapshotBootstrap:true,arguments:{}}, {}),
      error => error.code === 'NATIVE_ACTION_UNAVAILABLE');
    custody.verifyInstalledActionOwnerAtStartup(config);
    const handle = await custody.openInstalledActionOwner(config); await handle.close();
    fs.unlinkSync('./${directory}/relai-mcp');
    assert.equal(actions.isInstalledRustBinding('relai_read'), true);
    assert.throws(() => custody.verifyInstalledActionOwnerAtStartup(config));
    await assert.rejects(custody.openInstalledActionOwner(config));
    const principal = createStdioPrincipal(); bindInstalledStdioPrincipal(principal);
    const noNested = () => assert.fail('no child without the canonical Compose owner');
    const args = {independent:true,code:"text(await tools.relai_read({paths:['inert.txt']}))"};
    await assert.rejects(composeTools(config, args, {principal:createStdioPrincipal(), invokeTool:noNested}),
      {code:'NATIVE_COMPOSE_UNAVAILABLE',retryable:false});
    await assert.rejects(composeTools(config, args, {principal, invokeTool:noNested}),
      {code:'NATIVE_ACTION_UNAVAILABLE',retryable:false});
    assert.equal(guard.starts,0);
    await assert.rejects(actions.invokeInstalledProcessRead(config, {workspace:'fixture',processId:'proc_' + '3'.repeat(24)}, {principal},
      () => assert.fail('no log barrier before the canonical owner starts')),
    error => error.code === 'NATIVE_ACTION_UNAVAILABLE');
    await assert.rejects(actions.invokeInstalledProcessWrite(config, {workspace:'fixture',processId:'proc_'+'3'.repeat(24),inputBytes:1},
      {principal}, () => assert.fail('no writer until the canonical owner starts')), {code:'NATIVE_ACTION_UNAVAILABLE'});
    await assert.rejects(actions.invokeInstalledProcessStart(config, {workspace:'fixture',kind:'interactive',purposeLength:4},
      {principal}, () => assert.fail('no roster before the canonical owner starts'),
      () => assert.fail('no receipt before the canonical owner starts')), {code:'NATIVE_ACTION_UNAVAILABLE'});
    await assert.rejects(actions.invokeInstalledProcessStop(config, {workspace:'fixture',processId:'proc_'+'3'.repeat(24)},
      {principal}, () => assert.fail('no stop controller until the canonical owner starts')), {code:'NATIVE_ACTION_UNAVAILABLE'});
    await assert.rejects(actions.invokeInstalledProcessList(config, {workspace:'fixture'}, {principal},
      () => assert.fail('no manager effect before the canonical owner starts')),
    error => error.code === 'NATIVE_ACTION_UNAVAILABLE');
    const arch = Object.getOwnPropertyDescriptor(process, 'arch');
    Object.defineProperty(process, 'arch', { ...arch, value: 'arm64' });
    assert.equal(actions.isInstalledRustBinding('relai_read'), true);
    await assert.rejects(actions.invokeInstalledDefaultAction(config,
      {method:'tools/call',tool:'relai_read',arguments:{}}, {principal}),
      error => error.code === 'NATIVE_ACTION_UNAVAILABLE');
    Object.defineProperty(process, 'arch', arch);
    await assert.rejects(actions.invokeInstalledDefaultAction(config,
      {method:'tools/call',tool:'relai_read',arguments:{}}, {principal}),
      error => error.code === 'NATIVE_ACTION_UNAVAILABLE');
    await assert.rejects(actions.invokeInstalledDefaultAction(config,
      {method:'tools/call',tool:'relai_snapshot',arguments:{workspace:'fixture'}}, {principal}),
      error => error.code === 'NATIVE_ACTION_UNAVAILABLE');
    await assert.rejects(actions.invokeInstalledDefaultAction(config,
      {method:'resources/read',uri:'relai://artifact/fixture'}, {principal}),
      error => error.code === 'NATIVE_ACTION_UNAVAILABLE');`);
  assert.equal(fs.readFileSync(path.join(root, modulePath), 'utf8'), original,
    'package selection must not edit the source declaration');
  console.log('Dormant npm Read declaration, legacy-effect removal, archive integrity, selector and post-start owner-loss checks passed.');
} finally {
  fs.rmSync(temp, { recursive: true, force: true });
}
