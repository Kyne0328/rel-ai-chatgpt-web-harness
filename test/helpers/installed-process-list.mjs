// Restore inert prior-runtime records with the stock producer. Never start
// a managed process or seed a PID, OS identity, executable or argv. Only the
// stopped record and the two negative controls have disposable log bytes.
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { pathToFileURL } from 'node:url';
import { waitForInstalledStage2Dispatch } from './http-test-server.mjs';

const retainedOut = Buffer.from('a'.repeat(999) + 'étail\n');
const retainedErr = Buffer.from('\ufeffstderr\n');
const privateMarker = 'inaccessible-managed-output';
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
    const retained = processId === id(60);
    if (retained || processId === id(50) || processId === id(10)) {
      fs.writeFileSync(path.join(dir,'stdout.log'),retained ? retainedOut : privateMarker,{mode:0o600,flag:'wx'});
      fs.writeFileSync(path.join(dir,'stderr.log'),retained ? retainedErr : privateMarker,{mode:0o600,flag:'wx'});
    }
    const metadata = path.join(dir, 'metadata.json');
    files.set(processId, metadata);
    const startedAt = new Date(time - (4 - ageRank)*1000).toISOString();
    const label = `restored fixture café ${Number(processId.slice(5))}`;
    fs.writeFileSync(metadata, JSON.stringify({
      schemaVersion:4, runtimeId:'isolated-fixture-prior-runtime', processId, workspaceId,
      workspacePath:workspaces[workspaceId], lifecycle:'task', status:'orphaned', startedAt,
      pid:null, label, principalKey, ...(retained && {stdoutStartOffset:40,stderrStartOffset:17}), ...extra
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
    return {stopped:expected, terminal:{processId:id(60)}, other:{processId:id(10)}, foreign:{processId:id(50)}};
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

// Run after the manager has recovered persisted records. Both real transports
// use the same byte-boundary contract; only HTTP has the bound restart Work.
export async function checkInstalledProcessRead({request,peer,workspace,work_id,records,transport}) {
  const dispatches = [];
  const processId = records.terminal.processId;
  const scope = work_id ? {work_id} : {workspace};
  const args = {action:'read',processId,maxBytes:1000};
  const positive = async extra => {
    const before = peer.launches.length, start = peer.stage2Frames.length;
    const reply = await request({...args,...extra});
    assert.equal(reply?.isError,false,reply?.structuredContent?.error);
    const body = reply.structuredContent;
    assert.equal(body.processId,processId);
    assert.equal(body.status,'stopped');
    for (const key of ['stdoutPath','stderrPath','requestId','principalKey','workspacePath','processRoster','argv','canArchiveRecovery'])
      assert(!Object.hasOwn(body,key),'Process Read disclosed ' + key);
    assert.deepEqual(peer.launches.slice(before),['canonical']);
    const frames = await waitForInstalledStage2Dispatch(peer.stage2Frames,start,{
      transport, label:'public Process Read', routedBinding:'relai_process:read',correlations:peer.stage2Correlations
    });
    dispatches.push(...frames);
    return body;
  };
  const first = await positive({workspace});
  assert.equal(first.workspace,workspace);
  assert.equal(typeof first.metadataRevision,'string');
  assert(first.metadataRevision);
  assert.equal(first.stdout.offset,40);
  assert.equal(first.stdout.nextOffset,1040);
  assert.equal(first.stdout.truncatedBefore,true);
  assert.equal(first.stdout.truncated,true);
  assert.equal(first.stdout.invalidUtf8,true);
  assert.equal(first.stdout.base64,retainedOut.subarray(0,1000).toString('base64'));
  assert.equal(first.stderr.offset,17);
  assert.equal(first.stderr.text,'stderr\n');
  assert.equal(first.stderr.truncated,false);
  const second = await positive({...scope,metadataRevision:first.metadataRevision,stdoutOffset:1040,stderrOffset:20});
  // The HTTP connector drops an unchanged argument echo after completion;
  // local stdio retains the revision even for a compact window.
  if (transport === 'streamable-http') assert(!Object.hasOwn(second,'metadataRevision'));
  else assert.equal(second.metadataRevision,first.metadataRevision);
  assert.equal(second.label,undefined);
  assert.equal(second.stdout.invalidUtf8,true);
  assert.equal(second.stdout.base64,retainedOut.subarray(1000).toString('base64'));
  assert.equal(second.stdout.nextOffset,40+retainedOut.length);
  assert.equal(second.stdout.truncated,false);
  assert.equal(second.stderr.text,'stderr\n');
  const eof = await positive({...scope,stdoutOffset:99999,stderrOffset:99999,includeMetadata:false});
  assert.equal(eof.label,undefined);
  for (const [key,next] of [['stdout',40+retainedOut.length],['stderr',17+retainedErr.length]]) {
    assert.equal(eof[key].text,'');
    assert.equal(eof[key].nextOffset,next);
    assert.equal(eof[key].truncated,false);
  }
  if (work_id) {
    for (const key of ['commandSummary','cwd','workspaceId','environmentKeys']) assert(!Object.hasOwn(first,key));
    for (const denial of [{processId:records.other.processId},{processId:records.foreign.processId},
      {stdoutPath:'/not-a-manager-input'}, {processRoster:[]}]) {
      const start = peer.stage2Frames.length;
      const rejected = await request({...args,...scope,...denial});
      assert.equal(rejected?.isError,true);
      assert(!JSON.stringify(rejected).includes(privateMarker));
      for (const key of ['stdout','stderr','metadataRevision']) assert.equal(rejected.structuredContent?.[key],undefined);
      assert.equal(peer.stage2Frames.length,start,'rejected read emitted a successful dispatch');
    }
  }
  assert.equal(dispatches.length,3);
  return {dispatches,retainedOffsets:true,splitUtf8:true,metadataDelta:true,compactEof:true,
    ...(work_id && {inferredAfterRestart:true,wrongPrincipalDenied:true,workspaceMismatchDenied:true,privateObservationDenied:true}),
    verifyLoss:async () => {
      const before = [peer.launches.length,peer.stage2Frames.length];
      const failed = await request({...args,...scope});
      assert.equal(failed?.isError,true);
      assert.equal(failed.structuredContent?.errorCode,'NATIVE_ACTION_UNAVAILABLE');
      for (const key of ['stdout','stderr','metadataRevision']) assert.equal(failed.structuredContent?.[key],undefined);
      assert.deepEqual([peer.launches.length,peer.stage2Frames.length],before);
    }};
}
