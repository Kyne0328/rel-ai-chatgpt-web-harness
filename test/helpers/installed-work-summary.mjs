// Public Begin creates the fixture; Status must use that work_id on the same stdio principal.
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { DatabaseSync } from 'node:sqlite';

export async function installedWorkSummary({ rpc, foreignStatus, state, native, launches, otherLaunches }) {
  const workspace = 'work-fixture', goal = 'Review the fixture checklist.', context = 'Synthetic checklist only.';
  const steps = [{ id:'inspect', title:'Inspect the checklist', status:'in_progress' },
    { id:'verify', title:'Review the outcome', status:'pending', detail:'Record the result.' }];
  const call = (send, id, args) => send(id, 'tools/call', { name:'relai_work', arguments:args });
  const n = launches.length, g = otherLaunches.length;
  const begin = await call(rpc,111,{ action:'begin', workspace, mode:'normal', bootstrap:'none',
    title:'Fixture work', objective:goal, contextSummary:context, steps });
  assert.equal(begin.result?.isError, false);
  const work_id = begin.result.structuredContent.work_id;
  assert.match(work_id, /^[a-f0-9-]{36}$/);
  assert.deepEqual(launches.slice(n), native ? [true] : []);
  assert.deepEqual(otherLaunches.slice(g), []);
  // Read only the issuer's synthetic task row, through the private fixture database.
  const file = path.join(state, 'durable-state.sqlite'), st = fs.lstatSync(file);
  assert(st.isFile() && st.nlink === 1 && st.uid === process.getuid() && (st.mode & 0o077) === 0);
  const db = new DatabaseSync(file, { readOnly:true });
  try {
    const row = db.prepare('SELECT payload FROM task_history WHERE id=?').get(work_id);
    assert(row, 'Begin did not persist its work_id');
    const persisted = JSON.parse(row.payload);
    assert.equal(persisted.id, work_id);
    assert.equal(persisted.workspace, workspace);
    assert.equal(persisted.objective, goal);
    assert(persisted.principalFingerprint, 'no owner on the producer record');
  } finally { db.close(); }
  const args = { action:'status', workspace, work_id, detail:'compact' };
  const pass = await call(rpc,112,{ ...args, maxResponseBytes:262144 });
  assert.equal(pass.result?.isError, false);
  const result = pass.result.structuredContent;
  assert.equal(result.ok, true);
  assert.equal(result.work_id, work_id);
  // Tagged v1.3.0 compact contract, not a loose ok or a truncated status.
  assert.deepEqual(result.task, { goal, plan:{ revision:1, steps }, validation:'not_run',
    hostContextSummary:context, current:{ stage:'Following task plan', activity:'Step 1 of 2: Inspect the checklist',
      tool:'relai_work', outcome:'succeeded' }, status:'planning' });
  assert.deepEqual(launches.slice(n), native ? [true,true] : []);
  assert.deepEqual(otherLaunches.slice(g), ['/usr/bin/git']); // Existing stdio workspace observation.
  function denial(reply, errorCode) {
    assert.equal(reply.result?.isError, true);
    assert.equal(reply.result.structuredContent.errorCode, errorCode);
    assert.equal(reply.result.structuredContent.task, undefined);
    for (const field of [goal, context, steps[0].title]) assert(!JSON.stringify(reply).includes(field));
  }
  denial(await call(rpc,113,{ ...args, workspace:'process-other' }), 'TASK_OWNERSHIP_MISMATCH');
  await foreignStatus(async send => {
    assert((await send(1, 'server/discover')).result?.capabilities?.tools);
    denial(await call(send,2,args), 'TASK_NOT_FOUND');
  });
  assert.deepEqual(launches.slice(n), native ? [true,true] : []);
  assert.deepEqual(otherLaunches.slice(g), ['/usr/bin/git']);
  return { work_id, cases:4, verifiedHelperDispatches:launches.length-n, persistedBegin:true, exactCompactTask:true,
    wrongWorkspaceDenied:true, wrongPrincipalDenied:true };
}
