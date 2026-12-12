// Restore inert prior-runtime records with the stock producer. Never start
// a managed process or seed a PID, OS identity, executable, argv or log data.
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { pathToFileURL } from 'node:url';
import { waitForInstalledStage2Dispatch } from './http-test-server.mjs';

export async function seedInstalledProcessList({ packageRoot, state, workspaces, sourceReference=false, httpWorkspace }) {
  assert(!process.env.REL_AI_MCP_STATE_DIR || process.env.REL_AI_MCP_STATE_DIR === state);
  assert.equal(process.platform, 'linux');
  const phase = sourceReference ? '.ts' : '.runtime.js';
  const load = name => import(pathToFileURL(path.join(packageRoot, 'src', name + phase)).href);
  const { createHttpPrincipal, createStdioPrincipal, principalFingerprint } = await load('mcp/principal');
  let principalKey = '';
  if (httpWorkspace) {
    const { createLocalMcpAuthorization } = await load('core/mcp-runtime');
    const { MCP_AUTH_MODE } = await load('contracts/mcp');
    const auth = createLocalMcpAuthorization(MCP_AUTH_MODE.STATIC_BEARER,'secure-tunnel');
    principalKey = principalFingerprint(createHttpPrincipal(auth.authInfo,auth.authMode));
  }
  const otherOwner = principalFingerprint(createStdioPrincipal());
  const root = path.join(state, 'processes');
  fs.mkdirSync(root, { mode:0o700 });
  const time = Date.now();
  const id = number => 'proc_' + String(number).padStart(24,'0');
  const workspace = httpWorkspace || 'acceptance';
  const definitions = [
    [workspace, +1, id(30)],
    [workspace, +1, id(20)],
    [workspace, +2, id(40)],
    [workspace, +3, id(50), { principalKey:otherOwner }],
    ['process-other', +3, id(10)],
    [workspace, +3, id(60), { lifecycle:'persistent' }],
    ...(httpWorkspace ? [[workspace, 0, id(70), { startedAt:'malformed historical timestamp' }]] : [])
  ];
  const files = new Map();
  for (const [workspaceId, ageRank, processId, extra] of definitions) {
    const dir = path.join(root, processId);
    fs.mkdirSync(dir, { mode:0o700 });
    const metadata = path.join(dir, 'metadata.json');
    files.set(processId, metadata);
    const startedAt = new Date(time - (4 - ageRank)*1000).toISOString();
    const label = `restored fixture café ${Number(processId.slice(5))}`;
    fs.writeFileSync(metadata, JSON.stringify({
      schemaVersion:4, runtimeId:'isolated-fixture-prior-runtime', processId, workspaceId,
      workspacePath:workspaces[workspaceId], lifecycle:'task', status:'orphaned', startedAt,
      pid:null, label, principalKey, ...extra
    }), { mode:0o600, flag:'wx' });
  }
  if (httpWorkspace) {
    // Leave normal recovery to the installed server; no direct SQLite opens
    // or readiness seeding on this live profile. The first clean shutdown
    // stops every restored PID-less record. After restart these are history,
    // not live processes. Preserve the stock directory order for malformed
    // timestamps and ties when computing the expected historical selection.
    const expected = fs.readdirSync(root).map(key => JSON.parse(fs.readFileSync(files.get(key))))
      .filter(row => row.workspaceId === workspace && row.principalKey === principalKey)
      .sort((a,b) => Date.parse(b.startedAt) - Date.parse(a.startedAt));
    assert.equal(expected.length,5);
    return {stopped:expected, foreign:{processId:id(50)}};
  }
  const { initializeManagedProcessRecovery } = await load('processManager');
  await initializeManagedProcessRecovery({ stateDir:state });
  const recovered = new Map([...files].map(([key, file]) => {
    const st = fs.lstatSync(file);
    assert(st.isFile() && st.uid === process.getuid() && (st.mode & 0o077) === 0);
    const record = JSON.parse(fs.readFileSync(file));
    assert.equal(record.pid, null);
    assert.equal(record.rootExitConfirmed, true, 'production recovery did not write metadata');
    assert.equal(record.signal, 'unobserved_restart');
    assert.equal(record.commandSummary, '');
    return [key, record];
  }));
  for (const processId of [id(10),id(20),id(30),id(40),id(50)]) assert.equal(recovered.get(processId).status, 'orphaned');
  assert.equal(recovered.get(id(60)).status, 'stopped');
  // Stock discovery inserts the host directory's returned order into a Map;
  // Array.sort is stable on the equal starting instants for 20 and 30.
  const ties = fs.readdirSync(root).filter(value => value === id(20) || value === id(30));
  assert.equal(ties.length, 2);
  return {
    active:[id(40), ...ties].map(key => recovered.get(key)),
    other:recovered.get(id(10)),
    foreign:recovered.get(id(50)),
    terminal:recovered.get(id(60))
  };
}

async function witnessedList(peer, transport, request, dispatches) {
  const before = peer.launches.length, start = peer.stage2Frames.length;
  const reply = await request();
  assert.equal(reply?.isError, false, reply?.structuredContent?.error);
  const frames = await waitForInstalledStage2Dispatch(peer.stage2Frames, start, {
    transport, label:'public Process List', routedBinding:'relai_process:list', correlations:peer.stage2Correlations
  });
  assert.deepEqual(peer.launches.slice(before), ['canonical'], 'Process List used another owner');
  dispatches.push(...frames);
  const body = reply.structuredContent;
  for (const row of [body, ...body.processes]) {
    for (const field of ['principal','principalKey','revision','requestId','observedMs','metadataPath',
      'roster','stdoutPath','stderrPath','command','argv','handle','workspacePath'])
      assert(!Object.hasOwn(row,field), 'Process List disclosed '+field);
  }
  return reply;
}

export async function assertListOwnerUnavailable(request, peer) {
  const before = [peer.launches.length,peer.stage2Frames.length];
  const result = await request();
  assert.equal(result?.isError,true);
  assert.equal(result.structuredContent?.errorCode,'NATIVE_ACTION_UNAVAILABLE');
  assert.equal(result.structuredContent?.processes,undefined);
  assert.deepEqual([peer.launches.length,peer.stage2Frames.length],before);
}

export async function checkHttpProcessList({session, workspace, work_id, records, peer}) {
  const dispatches = [];
  const request = async args => {
    const reply = await session.request('tools/call', {name:'relai_process', arguments:{action:'list', ...args}});
    assert.equal(reply.response.status,200);
    return reply.body.result;
  };
  for (const [args,expected] of [
    [{workspace}, []],
    [{workspace,includeTerminal:true}, records.stopped],
    [{work_id,includeTerminal:true,limit:2}, records.stopped.slice(0,2)],
    [{work_id,status:'stopped'}, records.stopped]
  ]) {
    const result = await witnessedList(peer,'streamable-http',()=>request(args),dispatches);
    const data = result.structuredContent;
    assert.equal(data.count,expected.length);
    assert.deepEqual(data.processes.map(row=>row.processId),expected.map(row=>row.processId));
    assert(!JSON.stringify(data).includes(records.foreign.processId));
    for (const row of data.processes) {
      assert.equal(row.workspace,workspace);
      assert.equal(row.status,'stopped');
      for (const field of ['cwd','commandSummary','environmentKeys','stdoutTail','stderrTail'])
        assert(!Object.hasOwn(row,field),'Process List leaked a local detail');
    }
  }
  const forged = await request({workspace, processRoster: [{processId:'forged-sentinel'}]});
  assert.equal(forged?.isError,true);
  assert.equal(forged.structuredContent?.processes,undefined);
  return {dispatches, inferredAfterRestart:true, stoppedHistoryAfterCleanShutdown:true,
    malformedHistory:true, privateObservationDenied:true,
    verifyLoss:()=>assertListOwnerUnavailable(()=>request({workspace}),peer)};
}

export async function installedProcessList({ rpc, native, launches, records, peer }) {
  const dispatches = [];
  const call = async (id, workspace, extra={}, positive=true) => {
    const invoke = () => rpc(id, 'tools/call', { name:'relai_process', arguments:{ workspace, action:'list', ...extra } });
    if (!peer || !positive) return invoke();
    const result = await witnessedList(peer,'stdio',async () => (await invoke()).result,dispatches);
    return {result};
  };
  const initial = launches().length;
  async function verify(reply, expected) {
    assert.equal(reply.result?.isError, false, 'configured workspace list failed');
    const { ok, count, processes } = reply.result.structuredContent;
    assert.equal(ok, true);
    assert.equal(count, expected.length);
    assert.deepEqual(processes.map(row => [row.processId,row.workspace,row.label,row.status,row.startedAt,row.pid]),
      expected.map(row => [row.processId,row.workspaceId,row.label,row.status,row.startedAt,null]));
    assert(!JSON.stringify(reply).includes(records.foreign.processId), 'different principal record disclosed');
  }
  await verify(await call(101,'acceptance'), records.active);
  await verify(await call(102,'acceptance',{limit:2}), records.active.slice(0,2));
  await verify(await call(103,'process-other'), [records.other]);
  await verify(await call(104,'process-empty'), []);
  if (peer) {
    await verify(await call(106,'acceptance',{status:'stopped'}), [records.terminal]);
    await verify(await call(107,'acceptance',{activeOnly:false}), records.active);
    await verify(await call(108,'acceptance',{includeTerminal:true}), [records.terminal,...records.active]);
  }
  const expectedLaunches = native ? Array(peer ? 7 : 4).fill(true) : [];
  assert.deepEqual(launches().slice(initial), expectedLaunches);
  const missing = await call(105,'no-process-grant',{},false);
  assert(missing.error || missing.result?.isError === true, 'nonconfigured workspace was mistaken for an observed empty list');
  assert(!missing.result?.structuredContent?.processes);
  assert.deepEqual(launches().slice(initial), expectedLaunches);
  return { cases:peer ? 8 : 5, ...(peer && {dispatches}), verifiedHelperDispatches:launches().length-initial, stableStartTie:true,
    capAfterAuthorization:true, wrongPrincipalHidden:true, workspaceIsolation:true, emptyDistinctFromDenied:true };
}
