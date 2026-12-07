import assert from 'node:assert/strict';
import { projectDiagnostics } from '../src/bridge/diagnosticProjection.js';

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
