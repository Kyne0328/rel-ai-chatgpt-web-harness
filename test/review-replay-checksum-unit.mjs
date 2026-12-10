import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { pathToFileURL } from 'node:url';
import { verifyReviewReplayChecksum } from '../src/bridge/reviewReplayChecksum.js';
import { createReviewCheckpoint } from '../src/reviewCheckpoints.js';
import { startMcpClient, structuredContentOf } from './helpers/mcp-client.mjs';
import { createHttpMcpSession } from './helpers/http-mcp.mjs';
import { startHttpTestServer, stopHttpTestServer } from './helpers/http-test-server.mjs';

const sha = bytes => createHash('sha256').update(bytes).digest('hex');
const bytes = length => Buffer.alloc(length, 0xff);
for (const length of [0, 1, 63, 64, 65, 16383, 16384, 16385, 290000]) {
  const input = bytes(length), expected = sha(input);
  assert.equal(verifyReviewReplayChecksum(input, expected), true);
  assert.equal(verifyReviewReplayChecksum(input, sha(Buffer.concat([input, Buffer.of(0x42)]))), false);
  assert.equal(verifyReviewReplayChecksum(input, expected.toUpperCase()), false);
  assert.equal(verifyReviewReplayChecksum(input, expected), true);
}
assert.equal(verifyReviewReplayChecksum(Buffer.from('{"b":1,"a":2}'), sha('{"a":2,"b":1}')), false);

const root = path.resolve(import.meta.dirname, '..');
const fixture = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-ordinary-replay-'));
const configPath = path.join(fixture, 'config.json'), stateDir = path.join(fixture, 'state');
const workspace = { alias: 'fixture', path: path.join(fixture, 'project') };
const other = { alias: 'other', path: path.join(fixture, 'other') };
const config = {
  version: 7, stateDir, workspaces: { fixture: workspace, other },
  telemetry: { usageReportingEnabled: false, diagnosticsEnabled: false, endpoint: '' }
};
let client, server;
try {
  fs.mkdirSync(workspace.path);
  fs.mkdirSync(other.path);
  fs.writeFileSync(configPath, JSON.stringify(config));
  assert(!process.env.REL_AI_MCP_STATE_DIR || process.env.REL_AI_MCP_STATE_DIR === stateDir);
  const diff = 'diff --git a/fixture.txt b/fixture.txt\n+quoted "\\ café 雪 \ud800"\n';
  const payload = { ok: true, workspace: workspace.alias, reviewScope: 'workspace', reviewedFiles: ['fixture.txt'], diff };
  const issued = createReviewCheckpoint(workspace, config, payload);
  const oversized = createReviewCheckpoint(workspace, config, {
    ...payload, validationMutationEvidence: { detail: 'synthetic private review state '.repeat(11000) }
  });
  const leaf = id => path.join(stateDir, 'review-checkpoints',
    sha(process.platform === 'win32' ? fs.realpathSync(workspace.path).toLowerCase() : fs.realpathSync(workspace.path)).slice(0, 32),
    id + '.json');
  const original = fs.readFileSync(leaf(issued.checkpointId));
  const largeOriginal = fs.readFileSync(leaf(oversized.checkpointId));
  assert(largeOriginal.length > 256 * 1024);
  assert.equal(issued.payloadSha256, sha(JSON.stringify(payload)), 'old issuer digest unchanged');

  // Only a disposable app root is missing the file; the production test
  // below uses the freshly built asset and unchanged tool registration.
  const adapterRoot = path.join(fixture, 'adapter');
  const adapter = path.join(adapterRoot, 'src', 'bridge');
  fs.mkdirSync(adapter, { recursive: true });
  fs.writeFileSync(path.join(adapterRoot, 'package.json'), '{"type":"module"}');
  for (const name of ['reviewReplayChecksum.js', 'packagedProjection.js']) {
    fs.copyFileSync(path.join(root, 'src', 'bridge', name), path.join(adapter, name));
  }
  const absent = await import(pathToFileURL(path.join(adapter, 'reviewReplayChecksum.js')));
  assert.throws(() => absent.verifyReviewReplayChecksum(Buffer.from('{}'), sha('{}')), /Native review checkpoint replay unavailable/);

  const launchEnv = { HOME: fixture, USERPROFILE: fixture, REL_AI_MCP_STATE_DIR: stateDir };
  client = startMcpClient({ root, configPath, timeoutMs: 20_000, env: launchEnv });
  client.initialize(1); await client.waitFor(1);
  const callArgs = { action: 'replay', checkpointId: issued.checkpointId, workspace: workspace.alias };
  client.call(2, 'relai_changes', callArgs);
  const result = await client.waitFor(2);
  assert.equal(result.result?.isError, false, JSON.stringify(result));
  const stdio = structuredContentOf(result);
  for (const key of ['workspace', 'reviewScope', 'diff']) assert.equal(stdio[key], payload[key]);
  assert.equal(stdio.checkpointId, issued.checkpointId);
  assert.equal(stdio.payloadSha256, issued.payloadSha256);
  assert.equal(stdio.replayed, true);
  assert.deepEqual(fs.readFileSync(leaf(issued.checkpointId)), original);

  const token = 'synthetic-review-replay-bearer';
  server = await startHttpTestServer({ root, configPath, stateDir, token, env: launchEnv });
  const http = await createHttpMcpSession(server.base, { token });
  const call = args => http.request('tools/call', { name: 'relai_changes', arguments: { ...callArgs, ...args } });
  const response = await call({ checkpointId: oversized.checkpointId });
  assert.equal(response.response.status, 200);
  assert.equal(response.body.result?.isError, false, JSON.stringify(response.body));
  const replayed = structuredContentOf(response.body);
  assert.equal(replayed.diff, diff);
  assert.equal(replayed.payloadSha256, oversized.payloadSha256);
  assert.equal(replayed.replayed, true);
  assert.equal(replayed.validationMutationEvidence, undefined);
  assert.deepEqual(fs.readFileSync(leaf(oversized.checkpointId)), largeOriginal);

  const wrong = (await call({ workspace: other.alias })).body;
  assert(wrong.error || wrong.result?.isError === true);
  assert(!JSON.stringify(wrong).includes('café 雪'));
  const changed = JSON.parse(largeOriginal.toString('utf8'));
  changed.payload.validationMutationEvidence.detail += '!';
  const tampered = Buffer.from(JSON.stringify(changed));
  fs.writeFileSync(leaf(oversized.checkpointId), tampered);
  const failed = (await call({ checkpointId: oversized.checkpointId })).body;
  assert.equal(failed.result?.isError, true);
  assert.match(failed.result?.structuredContent?.error, /integrity check/i);
  assert(!JSON.stringify(failed).includes('café 雪'));
  assert.deepEqual(fs.readFileSync(leaf(oversized.checkpointId)), tampered, 'failed replay never repaired the test record');
} finally {
  await stopHttpTestServer(server?.child);
  await client?.closeGracefully();
  fs.rmSync(fixture, { recursive: true, force: true });
}
console.log('Ordinary Changes replay verifies exact JSON bytes in Rust, including legacy payloads, without rewriting checkpoints.');
