// Run once against the already-installed combined package, never a source
// checkout. A selected package uses public tools/call with test-only close
// observers; selector-off keeps the private diagnostic. Neither changes the
// installed selector or independently awards Stage 2.
import assert from 'node:assert/strict';
import { createHash, randomBytes } from 'node:crypto';
import { once } from 'node:events';
import childProcess from 'node:child_process';
import { syncBuiltinESMExports } from 'node:module';
import fs from 'node:fs';
import { createServer } from 'node:net';
import os from 'node:os';
import path from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { pathToFileURL } from 'node:url';
import { createHttpMcpSession } from './http-mcp.mjs';

const marker = 'task_history_read_settlement_v1';
const rawSealKey = id => 'task_history_read_authority_v1:' + id;
const digest = bytes => createHash('sha256').update(bytes).digest('hex');
function inspected(db, id) {
  const row = db.prepare('SELECT updated_at_ms, payload FROM task_history WHERE id=?').get(id);
  const summary = db.prepare('SELECT updated_at_ms, workspace, payload FROM task_history_summaries WHERE id=?').get(id);
  assert(row && summary, 'the actual Work writer must settle the original and summary');
  assert.equal(row.updated_at_ms, summary.updated_at_ms);
  const before = JSON.parse(row.payload), projected = JSON.parse(summary.payload);
  assert.equal(before.id, id);
  assert.equal(before.workspace, summary.workspace);
  assert.deepEqual(before.plan, projected.plan);
  assert.equal(db.prepare('SELECT value FROM state_meta WHERE key=?').get(rawSealKey(id))?.value,
    `v1:${row.updated_at_ms}:${digest(row.payload)}`);
  assert.equal(db.prepare('SELECT value FROM state_meta WHERE key=?').get('task_history_read_pending_v1:' + id),
    undefined, 'the matched publication must not leave a dangling pending token');
  return { stamp:row.updated_at_ms, original:before };
}

async function freeLoopbackPort() {
  const reserved = createServer();
  reserved.listen(0,'127.0.0.1');
  await once(reserved,'listening');
  const port = reserved.address().port;
  await new Promise((resolve,reject) => reserved.close(error => error ? reject(error) : resolve()));
  return port;
}

// Supplemental test instrumentation only. The ordinary external launcher
// first-bind gate remains separate. Forward every real spawn and protocol
// byte unchanged; observe the installed parent's actual OS-close boundary.
async function observeSelectedWorkRead({packageRoot, state, workId, onToolActivity, run, onRunning}) {
  const canonical = path.join(packageRoot,'bin','relai-native','linux-x64','relai-mcp');
  const expected = fs.lstatSync(canonical,{bigint:true});
  assert(expected.isFile() && !expected.isSymbolicLink());
  const expectedSha = digest(fs.readFileSync(canonical));
  const events = [], children = [];
  let observationError;
  const observe = check => {
    try { check(); } catch (error) { observationError ??= error; }
  };
  const leaseToken = () => {
    const db = new DatabaseSync(path.join(state,'durable-state.sqlite'),{readOnly:true});
    try { return db.prepare('SELECT token FROM work_read_handoff_leases_v1 WHERE work_id=?').get(workId)?.token; }
    finally { db.close(); }
  };
  const originalSpawn = childProcess.spawn;
  childProcess.spawn = function (command, args, options) {
    const child = originalSpawn.call(this,command,args,options);
    if (args?.[0] !== '--installed-mcp-action') return child;
    const observed = {requestId:null,go:false,closed:false};
    children.push(observed);
    observe(() => {
      assert.equal(args[1],'authenticated-http');
      const actual = fs.statSync(command,{bigint:true});
      assert.deepEqual([actual.dev,actual.ino,actual.size],[expected.dev,expected.ino,expected.size]);
      assert.equal(digest(fs.readFileSync(command)),expectedSha);
    });
    const inspectInput = chunk => observe(() => {
      if (chunk === undefined || chunk === null) return;
      const frame = JSON.parse(Buffer.isBuffer(chunk) ? chunk.toString('utf8') : String(chunk));
      if (frame.request) {
        assert.equal(frame.request.tool,'relai_read');
        assert.equal(frame.request.arguments.work_id,workId);
        assert.match(frame.requestId,/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/);
        observed.requestId = frame.requestId;
      } else if (frame.runAdmitted === true) {
        assert.equal(frame.requestId,observed.requestId);
        assert.equal(observed.go,false);
        assert.equal(leaseToken() === observed.requestId,true,'Go must retain its exact Work claim');
        observed.go = true;
        events.push('go-with-claim');
      }
    });
    for (const method of ['write','end']) {
      const original = child.stdin[method];
      child.stdin[method] = function (...values) {
        inspectInput(values[0]);
        return original.apply(this,values);
      };
    }
    // Registered before spawn returns to installedRustActions, hence before
    // its close listener can release the row. No timer approximates close.
    child.once('close',(status,signal) => observe(() => {
      observed.closed = true;
      assert.deepEqual([status,signal],[0,null]);
      assert.equal(observed.go,true);
      assert.equal(leaseToken() === observed.requestId,true,'the parent must hold its exact claim through OS close');
      events.push('closed-with-claim');
    }));
    return child;
  };
  syncBuiltinESMExports();
  let running = false, persisting = false;
  const unlisten = onToolActivity(event => {
    const timeline = event?.activityEvent?.metadata?.timeline;
    if (event.taskId !== workId || !timeline?.executed) return;
    if (timeline.phase === 'running' && !running) observe(() => {
      running = true;
      assert.equal(children.length,1);
      assert.equal(leaseToken() === children[0].requestId,true);
      events.push('running-with-claim');
      onRunning?.();
    });
    if (timeline.phase === 'persisting' && !persisting) observe(() => {
      persisting = true;
      assert.equal(children.length,1);
      assert.equal(children[0].closed,true,'Work audit must follow actual child close');
      assert.equal(leaseToken(),undefined,'Work audit must follow exact claim release');
      events.push('audit-after-release');
    });
  });
  try {
    const result = await run();
    if (observationError) throw observationError;
    assert.equal(children.length,1,'one public Work Read must use one canonical child');
    assert.deepEqual(events,['go-with-claim','running-with-claim','closed-with-claim','audit-after-release']);
    return {result,ordering:{testInstrumentation:true,unchangedProtocol:true,
      exactInstalledExecutable:true,correlatedGoClaim:true,claimHeldThroughChildClose:true,
      claimReleasedBeforeWorkAudit:true}};
  } finally {
    unlisten();
    childProcess.spawn = originalSpawn;
    syncBuiltinESMExports();
  }
}

export async function checkInstalledNativeFirstRead(packageRoot) {
  assert(process.platform === 'linux' && process.arch === 'x64');
  assert.equal(path.basename(packageRoot), 'rel-ai-mcp');
  const prefixLock = path.join(path.dirname(packageRoot), '.package-lock.json');
  const installed = JSON.parse(fs.readFileSync(prefixLock,'utf8')).packages?.['node_modules/rel-ai-mcp'];
  assert(installed?.resolved?.startsWith('file:') && !installed.link, 'use the verified exact-archive install');
  const fixture = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-native-first-read-'));
  const home = path.join(fixture,'home'), state = path.join(fixture,'state');
  const project = path.join(fixture,'project'), configPath = path.join(fixture,'config.json');
  const token = randomBytes(32).toString('hex');
  const previous = {};
  let server, closeServer;
  const env = {
    HOME:home, TMPDIR:fixture, REL_AI_MCP_CONFIG:configPath,
    REL_AI_MCP_STATE_DIR:state, REL_AI_MCP_ISOLATED:'0',
    REL_AI_MCP_DISABLE_UPDATE_CHECK:'1', REL_AI_REDUCED_BACKGROUND_WORK:'1',
    REL_AI_REQUEST_STATE_KEY:undefined
  };
  try {
    for (const dir of [home,state,project]) fs.mkdirSync(dir,{mode:0o700});
    const text = 'Installed private native first Read\r\n';
    fs.writeFileSync(path.join(project,'first.txt'), text,{mode:0o600});
    fs.writeFileSync(configPath, JSON.stringify({version:7,stateDir:state,
      telemetry:{usageReportingEnabled:false,diagnosticsEnabled:false,endpoint:''},
      workspaces:{acceptance:{path:project,commands:{},testCommands:{}}}}),{mode:0o600});
    for (const [key,value] of Object.entries(env)) {
      previous[key] = process.env[key];
      if (value === undefined) delete process.env[key];
      else process.env[key] = value;
    }
    const pkg = relative => import(pathToFileURL(path.join(packageRoot,relative)).href);
    ({closeHttpServer:closeServer} = await pkg('src/http/close-server.js'));
    const {startHttpServer} = await pkg('src/httpServer.runtime.js');
    const {createMcpRequestContext} = await pkg('src/core/mcp-runtime.runtime.js');
    const {mcpAuthorization} = await pkg('src/http/mcpAuth.runtime.js');
    const {getToolActivity,onToolActivity} = await pkg('src/toolActivity.js');
    const {clearTaskHistory: clearStoredTaskHistory} = await pkg('src/taskHistoryStorage.runtime.js');
    const {flushTaskHistoryPersistence} = await pkg('src/taskHistoryStore.runtime.js');
    const {invokeInstalledRustAction,isInstalledRustBinding} = await pkg('src/mcp/installedRustActions.runtime.js');
    const installedBindingSelected = isInstalledRustBinding('relai_read');
    // Port 0 would force isolated mode and intentionally omit the real
    // live WAL keeper. Use the ordinary runtime with only a test profile.
    const port = await freeLoopbackPort();
    server = startHttpServer({host:'127.0.0.1',port,token,writeProfile:false,exitOnError:false});
    if (!server.listening) await once(server,'listening');
    assert.equal(server.address().address,'127.0.0.1');
    const client = await createHttpMcpSession(`http://127.0.0.1:${server.address().port}`,{token});
    const begin = await client.request('tools/call',{name:'relai_work',arguments:{
      action:'begin',mode:'normal',bootstrap:'none',title:'Packaged first Read scope',
      objective:'Bind this Work to the selected fixture through the exact Read owner.',
      steps:[{id:'read-note',title:'Read the selected file',status:'pending'}]
    }});
    assert.equal(begin.response.status,200);
    assert.equal(begin.body.result?.isError,false,begin.body.result?.structuredContent?.error);
    const id = begin.body.result.structuredContent.work_id;
    assert.ok(id && begin.body.result.structuredContent.workspace === undefined);
    if (installedBindingSelected) {
      // The selected package must establish its own readiness at ordinary
      // startup. This branch never writes a marker, claim, seal, or Work row.
      const db = new DatabaseSync(path.join(state,'durable-state.sqlite'),{readOnly:true});
      let before;
      try {
        before = inspected(db,id);
        assert.equal(before.original.workspace,'');
        assert.equal(db.prepare('SELECT value FROM state_meta WHERE key=?').get(marker)?.value,'1');
      } finally { db.close(); }
      const authorization = mcpAuthorization({headers:{authorization:`Bearer ${token}`}},
        {token,allowNoAuth:false});
      const context = createMcpRequestContext(authorization.authInfo,authorization.authMode);
      const args = {workspace:'acceptance',work_id:id,paths:['first.txt'],guidanceMode:'none'};
      const publicRead = async arguments_ => {
        const reply = await client.request('tools/call',{name:'relai_read',arguments:arguments_});
        assert.equal(reply.response.status,200);
        assert.equal(reply.body.result?.isError,false,reply.body.result?.structuredContent?.error);
        return reply.body.result.structuredContent;
      };
      const scope = {packageRoot,state,workId:id,onToolActivity};
      const first = await observeSelectedWorkRead({...scope,run:() => publicRead({...args,
        taskProgress:{id:'read-note',status:'completed',detail:'Read completed under exact scope.'}})});
      assert.equal(first.result.items[0].content,text);
      assert.equal(first.result.items[0].sha256,digest(text));
      const settled = new DatabaseSync(path.join(state,'durable-state.sqlite'),{readOnly:true});
      try {
        const after = inspected(settled,id);
        assert.equal(after.original.workspace,'acceptance');
        assert.equal(after.original.plan.revision,before.original.plan.revision+1);
        assert.equal(after.original.plan.steps[0].status,'completed');
        assert.deepEqual(getToolActivity().tasks.find(task => task.id === id)?.plan,after.original.plan);
      } finally { settled.close(); }
      let clearAttempted = false, clearError;
      const second = await observeSelectedWorkRead({...scope,run:() => publicRead(args),onRunning:() => {
        clearAttempted = true;
        const snapshot = new DatabaseSync(path.join(state,'durable-state.sqlite'),{readOnly:true});
        try {
          const row = () => snapshot.prepare('SELECT updated_at_ms,payload FROM task_history WHERE id=?').get(id);
          const revision = () => snapshot.prepare('SELECT value FROM state_meta WHERE key=?').get('task_history_clear_revision_v1');
          const beforeClear = {row:row(),revision:revision()};
          try { clearStoredTaskHistory(context.config); } catch (error) { clearError = error; }
          assert.deepEqual({row:row(),revision:revision()},beforeClear,'refused clear must leave Work and clear revision unchanged');
        } finally { snapshot.close(); }
      }});
      assert.equal(second.result.items[0].content,text,'refused concurrent clear must not cancel a valid Read');
      assert.equal(clearAttempted,true);
      assert.match(String(clearError?.message),/TASK_HISTORY_READ_IN_PROGRESS/,
        'clear during the child effect must refuse while the claim is retained');
      await flushTaskHistoryPersistence();
      clearStoredTaskHistory(context.config);
      await flushTaskHistoryPersistence();
      const cleared = new DatabaseSync(path.join(state,'durable-state.sqlite'),{readOnly:true});
      try {
        assert.equal(cleared.prepare('SELECT id FROM task_history WHERE id=?').get(id),undefined);
        assert.equal(cleared.prepare('SELECT value FROM state_meta WHERE key=?').get(rawSealKey(id)),undefined);
      } finally { cleared.close(); }
      return {mode:'installed-public-tools-call-with-observers',installedBindingSelected,
        productionDispatchProved:false,disposableMarker:false,testInstrumentation:true,
        stockHttpWorkBegin:true,publicFirstBindAndInlinePlan:true,liveOwnerAdopted:true,
        ordering:first.ordering,repeatOrdering:second.ordering,
        clearRefusedUntilClose:true,authorizedClearAfterClose:true};
    }
    const database = new DatabaseSync(path.join(state,'durable-state.sqlite'));
    let before;
    try {
      before = inspected(database,id);
      assert.equal(before.original.workspace,'');
      assert.equal(before.original.plan.steps[0].status,'pending');
      assert.equal(database.prepare('SELECT value FROM state_meta WHERE key=?').get(marker),undefined);
      // The readiness marker is deliberately not shipped or changed by the
      // normal owner here. Seed only this disposable test profile.
      database.prepare('INSERT INTO state_meta(key,value) VALUES(?,?)').run(marker,'1');
    } finally { database.close(); }
    for (const suffix of ['-wal','-shm']) {
      assert(fs.lstatSync(path.join(state,'durable-state.sqlite' + suffix)).isFile(),
        'the ordinary installed runtime must retain the live SQLite companions');
    }
    const authorization = mcpAuthorization({headers:{authorization:`Bearer ${token}`}},
      {token,allowNoAuth:false});
    assert.ok(authorization);
    const context = createMcpRequestContext(authorization.authInfo,authorization.authMode);
    const request = {method:'tools/call',tool:'relai_read',arguments:{
      workspace:'acceptance',work_id:id,paths:['first.txt'],guidanceMode:'none',
      taskProgress:{id:'read-note',status:'completed',detail:'Read completed under exact scope.'}
    }};
    // A public payload/profile argument cannot mint this authority.
    await assert.rejects(invokeInstalledRustAction(context.config,request,{...context,principal:{...context.principal}}),
      {code:'AUTHORIZATION_DENIED'});
    const read = await invokeInstalledRustAction(context.config,request,context);
    assert.equal(read.ok,true);
    assert.equal(read.workspace,'acceptance');
    assert.equal(read.items[0].content,text);
    assert.equal(read.items[0].sha256,digest(text));
    assert.equal(read.structuredContent,undefined,'the private transport returns the exact action body');
    const afterDb = new DatabaseSync(path.join(state,'durable-state.sqlite'),{readOnly:true});
    try {
      const after = inspected(afterDb,id);
      assert(after.stamp > before.stamp);
      assert.equal(after.original.workspace,'acceptance');
      assert.equal(after.original.plan.revision,before.original.plan.revision+1);
      assert.equal(after.original.plan.steps[0].status,'completed');
      assert.equal(after.original.plan.steps[0].detail,'Read completed under exact scope.');
      const adopted = getToolActivity().tasks.find(task => task.id === id);
      assert.equal(adopted?.workspace,'acceptance','same installed process must adopt the committed Work');
      assert.deepEqual(adopted?.plan,after.original.plan);
    } finally { afterDb.close(); }
    assert.deepEqual(read.timeline.phases.map(phase => phase.phase),
      ['accepted','queued','admitted','preparing','running','persisting','result-ready']);
    assert.equal(read.timeline.executed,true);
    // Clear the actual disposable profile synchronously inside the existing
    // Work progress listener, at the native effect-start receipt—not after
    // the result or a timer. Neither the native bytes nor a late Work
    // history/activity write may complete as a success.
    let cleared = false, clearError;
    const unlisten = onToolActivity(event => {
      const timeline = event?.activityEvent?.metadata?.timeline;
      if (cleared || event.taskId !== id || timeline?.phase !== 'running' || !timeline.executed) return;
      cleared = true;
      try { clearStoredTaskHistory(context.config); } catch (error) { clearError = error; }
    });
    try {
      await assert.rejects(invokeInstalledRustAction(context.config,{
        method:'tools/call',tool:'relai_read',arguments:{workspace:'acceptance',work_id:id,
          paths:['first.txt'],guidanceMode:'none'}
      },context), error => {
        assert.equal(error.executed,true);
        assert(!String(error.message).includes(text),'a late denial must not expose the computed bytes');
        return true;
      });
    } finally { unlisten(); }
    assert.equal(clearError,undefined);
    assert.equal(cleared,true,'clear must run during the actual installed native effect');
    await flushTaskHistoryPersistence();
    const clearedDb = new DatabaseSync(path.join(state,'durable-state.sqlite'),{readOnly:true});
    try {
      assert.equal(clearedDb.prepare('SELECT id FROM task_history WHERE id=?').get(id),undefined);
      assert.equal(clearedDb.prepare('SELECT id FROM task_history_summaries WHERE id=?').get(id),undefined);
      assert.equal(clearedDb.prepare('SELECT value FROM state_meta WHERE key=?').get(rawSealKey(id)),undefined);
    } finally { clearedDb.close(); }
    return {mode:'installed-private-channel',installedBindingSelected,productionDispatchProved:false,disposableMarker:true,
      stockHttpWorkBegin:true,exactNativeRead:true,committedFirstBindAndInlinePlan:true,liveOwnerAdopted:true,
      actualWorkspaceTimeline:true,clearedDuringNativeEffectWithNoBytesOrRow:true};
  } finally {
    if (server && closeServer) {
      await closeServer(server);
      await server.waitForShutdown();
    }
    for (const [key,value] of Object.entries(previous)) {
      if (value === undefined) delete process.env[key];
      else process.env[key] = value;
    }
    fs.rmSync(fixture,{recursive:true,force:true});
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  assert(process.argv.length === 3 && path.isAbsolute(process.argv[2]),'supply the installed package root');
  console.log(JSON.stringify(await checkInstalledNativeFirstRead(process.argv[2])));
}
