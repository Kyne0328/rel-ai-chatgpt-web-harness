import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { pathToFileURL } from 'node:url';
import { observeValidationResults, projectDiagnostics } from '../src/bridge/diagnosticProjection.js';

const item = (path, code, message, source = 'fixture') => ({
  path, line:1, column:2, code, message, severity:'error', source
});
const longPath = 'nested/'.repeat(350) + '\ud800';
const first = item(longPath, 'A:B', 'C', 'first');
const alias = item(longPath, 'A', 'B:C', 'duplicate');
const later = item(longPath.replace(/\ud800$/, '\ufffd'), 'A:B', 'C');
const last = item('short.ts', 'TS1', 'Tail');
const source = [first,alias,later,last];
assert.deepEqual(projectDiagnostics(source,5000), { diagnostics:[first,later,last], truncated:true });
assert.deepEqual(projectDiagnostics(source,2), { diagnostics:[first,later], truncated:true });
assert.deepEqual(projectDiagnostics([later,first],2), { diagnostics:[later,first], truncated:false });
assert.deepEqual(projectDiagnostics([],2), { diagnostics:[], truncated:false });
assert.throws(() => projectDiagnostics(source,0), { code:'DIAGNOSTIC_PROJECTION_UNAVAILABLE' });
console.log('Canonical diagnostic selection: exact Unicode aliases, stable order, caps, and reset passed.');

// Keep the released precedence as a test oracle, not a production fallback.
function expected(row, facts) {
  const queueTimedOut = row.queueTimedOut === true;
  const timedOut = facts.deadlineExpired || queueTimedOut || row.timedOut === true;
  const cancelled = (facts.interrupted && !facts.deadlineExpired) || row.cancelled === true;
  const current = !facts.interrupted && !timedOut && !cancelled && !facts.scopeChanged;
  const ok = current && facts.total === 1 && row.ok;
  const validationStatus = cancelled ? 'cancelled' : facts.scopeChanged ? 'stale' : ok ? 'passed' : 'failed';
  const recovery = ok ? (facts.durable ? 'passed_durable' : 'passed') : cancelled ? 'cancelled'
    : row.terminationConfirmed === false || row.terminationConfirmed === null ? 'unconfirmed'
      : row.executed === false && row.admissionBlocked ? (facts.executed ? 'partially_blocked' : 'blocked')
        : facts.scopeChanged ? 'stale' : 'failed';
  return {validationStatus,recovery,ok,timedOut,queueTimedOut,cancelled,
    shouldRecord:current && facts.durable,validated:facts.executed + facts.reused > 0};
}
for (let mask = 0; mask < 256; mask++) {
  const row = {ok:Boolean(mask&1),executed:!(mask&2),reused:Boolean(mask&4),cancelled:Boolean(mask&8),
    timedOut:Boolean(mask&16),queueTimedOut:Boolean(mask&32),admissionBlocked:Boolean(mask&64),
    terminationConfirmed:mask&128 ? null : true,command:'private fixture text'};
  const receipt = observeValidationResults([row]);
  assert.equal(receipt.completedUnits, Number(!row.cancelled && (row.executed || row.reused)));
  assert.equal(receipt.failedCheck, row.ok ? undefined : row);
  assert.equal(receipt.admissionFailure, !row.executed && row.admissionBlocked ? row : undefined);
  for (let status = 0; status < 16; status++) {
    const facts = {total:1,executed:Number(row.executed),reused:Number(row.reused),interrupted:Boolean(status&1),
      deadlineExpired:Boolean(status&2),scopeChanged:Boolean(status&4),durable:Boolean(status&8)};
    assert.deepEqual(receipt.conclude(facts),expected(row,facts));
  }
}

const failure = {ok:false,executed:true,command:'preserve exact failing row'};
const admission = {ok:false,executed:false,admissionBlocked:true,command:'preserve exact blocked row'};
const multi = observeValidationResults([...Array(2048).fill({ok:true,executed:true}),failure,admission]);
assert.equal(multi.completedUnits,2049);
assert.equal(multi.failedCheck,failure);
assert.equal(multi.admissionFailure,admission);
// An independent projection while an earlier caller awaits a host fingerprint
// must not reset or overwrite that caller's verdict.
const reused = observeValidationResults([{ok:true,reused:true}]);
assert.deepEqual(projectDiagnostics(source,2), {diagnostics:[first,later],truncated:true});
assert.equal(multi.conclude({total:2051,executed:2049,reused:0,durable:true}).recovery,'partially_blocked');
assert.equal(reused.conclude({total:1,executed:0,reused:1,durable:true}).validationStatus,'passed');
assert.equal(reused.conclude({total:1,executed:0,reused:1,durable:true,scopeChanged:true}).validationStatus,'stale');

const absent = fs.mkdtempSync(path.join(os.tmpdir(),'relai-validation-no-module-'));
try {
  const bridge = path.join(absent,'src','bridge');
  fs.mkdirSync(bridge,{recursive:true});
  fs.writeFileSync(path.join(absent,'package.json'),'{"type":"module"}');
  for (const file of ['diagnosticProjection.js','diagnosticKey.js']) {
    fs.copyFileSync(new URL('../src/bridge/'+file,import.meta.url),path.join(bridge,file));
  }
  const withoutModule = await import(pathToFileURL(path.join(bridge,'diagnosticProjection.js')));
  assert.throws(() => withoutModule.observeValidationResults([]),{code:'VALIDATION_PROJECTION_UNAVAILABLE'});
} finally { fs.rmSync(absent,{recursive:true,force:true}); }
console.log('Canonical validation outcomes: released precedence, chunked ordered receipts, isolated snapshots and fail-closed package dependency passed.');
