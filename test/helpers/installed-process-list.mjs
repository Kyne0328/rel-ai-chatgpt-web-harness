// Restore inert prior-runtime records with the stock producer. Never start
// a managed process or seed a PID, OS identity, executable, argv or log data.
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { pathToFileURL } from 'node:url';

export async function seedInstalledProcessList({ packageRoot, state, workspaces, sourceReference=false }) {
  assert(!process.env.REL_AI_MCP_STATE_DIR || process.env.REL_AI_MCP_STATE_DIR === state);
  assert.equal(process.platform, 'linux');
  const phase = sourceReference ? '.ts' : '.runtime.js';
  const load = name => import(pathToFileURL(path.join(packageRoot, 'src', name + phase)).href);
  const { initializeManagedProcessRecovery } = await load('processManager');
  const { createStdioPrincipal, principalFingerprint } = await load('mcp/principal');
  const otherOwner = principalFingerprint(createStdioPrincipal());
  const root = path.join(state, 'processes');
  fs.mkdirSync(root, { mode:0o700 });
  const time = Date.now();
  const id = number => 'proc_' + String(number).padStart(24,'0');
  const definitions = [
    ['acceptance', +1, id(30)],
    ['acceptance', +1, id(20)],
    ['acceptance', +2, id(40)],
    ['acceptance', +3, id(50), { principalKey:otherOwner }],
    ['process-other', +3, id(10)],
    ['acceptance', +3, id(60), { lifecycle:'persistent' }],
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
      pid:null, label, ...extra
    }), { mode:0o600, flag:'wx' });
  }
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

export async function installedProcessList({ rpc, native, launches, records }) {
  const call = (id, workspace, extra={}) => rpc(id, 'tools/call', { name:'relai_process',
    arguments:{ workspace, action:'list', ...extra } });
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
  assert.deepEqual(launches().slice(initial), native ? [true,true,true,true] : []);
  const missing = await call(105,'no-process-grant');
  assert(missing.error || missing.result?.isError === true, 'nonconfigured workspace was mistaken for an observed empty list');
  assert(!missing.result?.structuredContent?.processes);
  assert.deepEqual(launches().slice(initial), native ? [true,true,true,true] : []);
  return { cases:5, verifiedHelperDispatches:launches().length-initial, stableStartTie:true,
    capAfterAuthorization:true, wrongPrincipalHidden:true, workspaceIsolation:true, emptyDistinctFromDenied:true };
}
