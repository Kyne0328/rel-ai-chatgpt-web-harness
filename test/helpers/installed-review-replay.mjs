// Supplemental case for the existing local npm-installed stdio acceptance runner.
// The product issuer writes a real record from synthetic review data; this is not a live Git checkpoint test.
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { pathToFileURL } from 'node:url';

const sha256 = value => createHash('sha256').update(value).digest('hex');

export async function installedReviewReplay({ packageRoot, project, state, rpc, native, launches }) {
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
  const issued = createReviewCheckpoint(workspace, config, review);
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
  assert.deepEqual(launches().slice(count), native ? [true] : [], 'rejected argument reached helper');
  // Modify only this test's own file; a modified payload with an unchanged issuer hash must never replay.
  const invalid = JSON.parse(before);
  invalid.payload.diff = 'changed fixture diff';
  const tampered = Buffer.from(JSON.stringify(invalid));
  fs.writeFileSync(record, tampered);
  const denied = await call(84, workspace.alias, issued.checkpointId);
  assert.equal(denied.result?.isError, true);
  assert.match(denied.result?.structuredContent?.error || '', /integrity check/i);
  assert.deepEqual(launches().slice(count), native ? [true,true] : []);
  assert.deepEqual(fs.readFileSync(record), tampered);
  assert.deepEqual(fs.readdirSync(bucket), files);
  assert.equal(fs.readFileSync(path.join(project, file), 'utf8'), currentText);
  return { cases:4, verifiedHelperDispatches:launches().length-count };
}

// Optional built-in V8 coverage on a second isolated replay pass. An equivalent error from
// a retried legacy verifier would look identical on the wire; use the ordinary build as a counter control.
export function assertReplayVerifierCalls(coverage, serverPid, packageRoot, expected, legacyName='projectLegacyCheckpoint') {
  const url = pathToFileURL(path.join(packageRoot, 'src/reviewCheckpoints.js')).href;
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
