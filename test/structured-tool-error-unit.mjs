import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { flushLocalAnalytics } from '../src/localAnalytics.ts';
const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-structured-error-'));
const workspaceRoot = path.join(tmp, 'repo');
const stateDir = path.join(tmp, 'state');
const configPath = path.join(tmp, 'config.json');
fs.mkdirSync(workspaceRoot, { recursive: true });
fs.writeFileSync(path.join(workspaceRoot, '.env'), 'API_KEY=not-returned\n');
fs.writeFileSync(configPath, JSON.stringify({
  version: 2,
  stateDir,
  auditLogPath: path.join(stateDir, 'audit.jsonl'),
  workspaces: { repo: { path: workspaceRoot, testCommands: {}, commands: {} } }
}, null, 2));
process.env.REL_AI_MCP_CONFIG = configPath;
process.env.REL_AI_MCP_MAX_TOOL_RESULT_BYTES = '1200';

const { callTool: rawCallTool } = await import('../src/tools.js');
const { serializeToolError } = await import('../src/tools/errors.js');
const { toolResult } = await import('../src/mcpServer.js');
const { onToolActivity } = await import('../src/toolActivity.js');
const { flushTaskHistoryPersistence } = await import('../src/taskHistoryStore.ts');
const callTool = (name, args, context = {}) => rawCallTool(name, args, { principal: 'local:trusted', ...context });

let requestId = 0;
async function invoke(name, args, context = {}) {
  requestId += 1;
  try {
    const output = await callTool(name, args, { requestId, transportType: 'test', ...context });
    return toolResult(output, output?.ok === false);
  } catch (error) {
    return toolResult(serializeToolError(name, error), true);
  }
}

// Reproduce a brief WAL write collision without relying on which timer the
// runner schedules first. Only release the peer after a real SQLITE_BUSY.
async function projectlessBeginDuringContention({ abort = false } = {}) {
  // Drain earlier Work writes and prunes before the peer takes the lock.
  // Only the new reservation below is supposed to encounter SQLITE_BUSY.
  assert.deepEqual(await flushTaskHistoryPersistence(), { ok: true, failed: 0, pending: 0 });
  const peer = new DatabaseSync(path.join(stateDir, 'durable-state.sqlite'));
  const original = DatabaseSync.prototype.exec;
  const controller = new AbortController();
  const starts = [];
  const unsubscribe = onToolActivity(event => {
    if (event.phase === 'started' && event.tool === 'relai_work') starts.push(event.taskId);
  });
  let startsAtBusy;
  try {
    peer.exec('BEGIN IMMEDIATE');
    DatabaseSync.prototype.exec = function(sql, ...args) {
      try { return original.call(this, sql, ...args); }
      catch (error) {
        if (this !== peer && sql === 'BEGIN IMMEDIATE' && startsAtBusy === undefined
          && (Number(error.errcode) & 0xff) === 5) {
          startsAtBusy = starts.slice();
          original.call(peer, 'ROLLBACK');
          if (abort) controller.abort();
        }
        throw error;
      }
    };
    const reply = await invoke('relai_work', {
      mode: 'normal', action: 'begin', title: 'Projectless structured error probe'
    }, { publicHttpOnly: true, signal: controller.signal });
    const code = reply.structuredContent.errorCode;
    assert.equal(reply.isError, abort,
      `Unexpected projectless Begin outcome: ${/^[A-Z][A-Z0-9_]{1,63}$/.test(code) ? code : 'unclassified'}`);
    assert.deepEqual(startsAtBusy, [], 'the busy reservation must precede every new Work activity');
    assert.deepEqual(starts, abort ? [] : [reply.structuredContent.work_id],
      'an interrupted reservation starts no task; a recovered reservation starts exactly one');
    return reply;
  } finally {
    DatabaseSync.prototype.exec = original;
    unsubscribe();
    if (peer.isTransaction) peer.exec('ROLLBACK');
    peer.close();
  }
}

try {
  const initialTaskResponse = await invoke('relai_work', { mode: 'normal', action: 'begin', workspace: 'repo', bootstrap: 'none' });
  const initialTaskId = initialTaskResponse.structuredContent.work_id;
  const response = await invoke('relai_read', { work_id: initialTaskId, paths: ['.env'], guidanceMode: 'none' });

  assert.equal(response.isError, true, 'explicit reads of secret-bearing paths must fail at the safety boundary');
  const readPayload = response.structuredContent;
  assert.equal(readPayload.ok, false);
  assert.deepEqual(readPayload.items, []);
  assert.equal(readPayload.skipped[0].path, '.env');
  assert.match(readPayload.skipped[0].reason, /blocked sensitive path/);
  assert.match(readPayload.error, /None of the requested paths could be read/);
  assert.doesNotMatch(JSON.stringify(readPayload), /not-returned/);

  const dotWorkspaceResponse = await invoke('relai_work', { mode: 'normal', action: 'begin', workspace: '.' }, { publicHttpOnly: true });
  assert.equal(dotWorkspaceResponse.isError, true);
  const dotWorkspace = dotWorkspaceResponse.structuredContent;
  assert.equal(dotWorkspace.errorCode, 'WORKSPACE_AMBIGUOUS_RELATIVE_INPUT');
  assert.equal(dotWorkspace.errorDetails.workspaceInput, '.');
  assert.equal(dotWorkspace.errorDetails.workspaceMatchStatus, 'rejected_ambiguous_input');
  assert.equal(dotWorkspace.errorDetails.workspaceResolutionFailure, 'explicit_dot_has_no_authoritative_client_base');
  assert.deepEqual(dotWorkspace.errorDetails.configuredWorkspaceAliases, ['repo']);
  assert.match(dotWorkspace.error, /configured workspace alias/);

  const directPathResponse = await invoke('relai_work', { mode: 'normal', action: 'begin', workspace: workspaceRoot, bootstrap: 'none' }, { publicHttpOnly: true });
  assert.equal(directPathResponse.isError, false);
  assert.equal(directPathResponse.structuredContent.workspace, 'repo');
  const taskId = directPathResponse.structuredContent.work_id;

  const unknownPath = path.join(tmp, 'unknown-repo');
  fs.mkdirSync(unknownPath);
  const unknownPathResponse = await invoke('relai_work', { mode: 'normal', action: 'begin', workspace: unknownPath }, { publicHttpOnly: true });
  assert.equal(unknownPathResponse.isError, true);
  assert.equal(unknownPathResponse.structuredContent.errorCode, 'WORKSPACE_PATH_NOT_CONFIGURED');

  const cancelledReservation = await projectlessBeginDuringContention({ abort: true });
  assert.equal(cancelledReservation.isError, true);
  assert.equal(cancelledReservation.structuredContent.work_id, undefined);
  const omittedWorkspaceResponse = await projectlessBeginDuringContention();
  assert.equal(omittedWorkspaceResponse.isError, false);
  assert.equal(omittedWorkspaceResponse.structuredContent.workspace, undefined, 'logical work may begin before a project is selected');
  assert.ok(omittedWorkspaceResponse.structuredContent.work_id);
  const omittedWorkspaceCancelled = await invoke('relai_work', {
    action: 'cancel',
    work_id: omittedWorkspaceResponse.structuredContent.work_id,
    reason: 'structured error probe cleanup'
  }, { publicHttpOnly: true });
  assert.equal(omittedWorkspaceCancelled.isError, false);

  const writeResponse = await invoke('relai_edit', { workspace: 'repo', work_id: taskId, path: '.env', content: 'API_KEY=replacement\n' }, { publicHttpOnly: true });

  assert.equal(writeResponse.isError, true);
  const payload = writeResponse.structuredContent;
  assert.equal(payload.ok, false);
  assert.equal(payload.errorCode, 'SENSITIVE_PATH_RESTRICTED');
  assert.equal(payload.errorDetails.source, 'rel-ai-mcp-policy');
  assert.equal(payload.errorDetails.operation, 'write');
  assert.equal(payload.errorDetails.path, '.env');
  assert.equal(payload.errorDetails.fileClass, 'environment_secret');
  assert.equal(payload.errorDetails.retryable, false);
  assert.equal(payload.errorDetails.requiresUserConfirmation, false);
  assert.ok(payload.errorDetails.allowedAlternatives.some((item) => item.includes('.env.example')));
  assert.doesNotMatch(JSON.stringify(payload), /replacement|not-returned/);

  const largeFailureResponse = await invoke('relai_validate', { action: 'checks',
    workspace: 'repo',
    work_id: taskId,
    check: `node -e "process.stderr.write('failure-detail-'.repeat(800));process.exit(1)"`
  }, { publicHttpOnly: true });

  assert.equal(largeFailureResponse.isError, true);
  const largeFailure = largeFailureResponse.structuredContent;
  assert.equal(largeFailure.ok, false);
  assert.equal(largeFailure.truncated, true);
  assert.ok(largeFailure.originalBytes > 1200);
  assert.equal(largeFailure.validationStatus, 'failed');
  assert.ok(Buffer.byteLength(JSON.stringify(largeFailure), 'utf8') <= 1200, 'actionable diagnostics must fit the configured byte cap');
  assert.equal(largeFailure.results[0].exitCode, 1);
  assert.match(largeFailure.results[0].stderr, /failure-detail-/);
  assert.match(largeFailure.nextAction, /failing (?:check|validation)/i);
  assert.match(largeFailure.nextAction, /rerun/i);

  const escapedFailure = toolResult({
    ok: false,
    validationStatus: 'failed',
    results: [{
      command: 'fixture-check', ok: false, exitCode: 1, executed: true,
      timedOut: false, cancelled: false, terminationConfirmed: false,
      mutationUnknown: true, cleanupPending: true,
      stdout: '\0\\"😀\n'.repeat(3000), stderr: '\0\\"😀\n'.repeat(3000),
      stdoutOutputRef: 'spill_fixture_stdout', stderrOutputRef: 'spill_fixture_stderr'
    }]
  }, true).structuredContent;
  assert.ok(Buffer.byteLength(JSON.stringify(escapedFailure), 'utf8') <= 1200, 'escaped UTF8 diagnostic output must honor the same byte cap');
  assert.equal(escapedFailure.results.length, 1, 'a sole diagnostic must retain its outcome and safety facts');
  assert.equal(escapedFailure.results[0].exitCode, 1);
  assert.equal(escapedFailure.results[0].executed, true);
  assert.equal(escapedFailure.results[0].timedOut, false);
  assert.equal(escapedFailure.results[0].cancelled, false);
  assert.equal(escapedFailure.results[0].terminationConfirmed, false);
  assert.equal(escapedFailure.results[0].mutationUnknown, true);
  assert.equal(escapedFailure.results[0].cleanupPending, true);
  assert.equal(escapedFailure.results[0].stdoutOutputRef, 'spill_fixture_stdout');
  assert.equal(escapedFailure.results[0].stderrOutputRef, 'spill_fixture_stderr');
  assert.equal(escapedFailure.results[0].stdoutTruncated, true);
  assert.equal(escapedFailure.results[0].stderrTruncated, true);

  console.log('Structured tool errors preserve actionable diagnostics, including truncated failures.');
} finally {
  await flushLocalAnalytics();
  delete process.env.REL_AI_MCP_CONFIG;
  delete process.env.REL_AI_MCP_MAX_TOOL_RESULT_BYTES;
  fs.rmSync(tmp, { recursive: true, force: true });
}
