import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { SERVER_INFO_META_KEY } from '@modelcontextprotocol/server';
import { resolveWorkspace } from '../src/config.js';
import { recordTaskValidationAffinity, learnedValidationChecks } from '../src/knowledgeStore.js';
import { flushLocalAnalytics, readLocalUsageSnapshot, recordLocalTaskCompletion, recordLocalToolOutcome } from '../src/localAnalytics.js';
import { repositoryIndexPath } from '../src/repository/intelligence/database.js';
import { contentTypeForStaticAsset } from '../src/http/io.ts';
import { withStateDatabase } from '../src/stateDatabase.ts';
import { getTaskHistoryDir, writeSession } from '../src/taskHistoryStorage.ts';
import { readTaskHistorySessionRecord } from '../src/taskHistoryStore.ts';
import { createHttpMcpSession, MCP_VERSION } from './helpers/http-mcp.mjs';
import { activeMcpToolCount, activeToolCount, activeToolNames, activeToolSurface } from './helpers/tool-surface.mjs';
import { localHttpFetch as fetch, startHttpTestServer, stopHttpTestServer } from './helpers/http-test-server.mjs';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const expectedVersion = JSON.parse(fs.readFileSync(path.join(root, 'package.json'), 'utf8')).version;
const token = 'http-smoke-token';
const stateDir = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-http-smoke-'));
const profile = path.join(stateDir, 'connection.json');
const originalProfile = `${JSON.stringify({ host: 'sentinel.invalid', port: 65535 }, null, 2)}\n`;
fs.writeFileSync(profile, originalProfile);

async function retrySqliteBusy(operation, timeoutMs = 2000) {
  const deadline = Date.now() + timeoutMs;
  while (true) {
    try {
      const result = operation();
      if (result !== false) return result;
    } catch (error) {
      if (error?.errcode !== 5 && error?.code !== 'SQLITE_BUSY') throw error;
    }
    if (Date.now() >= deadline) return false;
    await new Promise(resolve => setTimeout(resolve, 20));
  }
}

async function waitForTaskCorrelation(taskId, conversationId, timeoutMs = 5000) {
  const deadline = Date.now() + timeoutMs;
  let session = null;
  while (Date.now() < deadline) {
    session = readTaskHistorySessionRecord(config, taskId, { reconcileInactive: false });
    if (session?.correlation?.conversationId === conversationId) return session;
    await new Promise(resolve => setTimeout(resolve, 20));
  }
  return session;
}
const configPath = path.join(stateDir, 'config.json');
const config = JSON.parse(fs.readFileSync(path.join(root, 'examples', 'config.example.json'), 'utf8'));
config.stateDir = stateDir;
config.auditLogPath = path.join(stateDir, 'audit.jsonl');
config.workspaces = { repo: { ...(config.workspaces?.repo || {}), path: root } };
fs.writeFileSync(configPath, `${JSON.stringify(config, null, 2)}\n`);
const { child, base, getStderr } = await startHttpTestServer({
  root,
  configPath,
  token,
  stateDir,
  env: { REL_AI_MCP_MAX_BODY_BYTES: String(12 * 1024 * 1024), REL_AI_MCP_TRANSPORT_TIMING: '1' }
});

let client = null;
try {
  const health = await fetch(`${base}/health`).then(response => response.json());
  assert.equal(health.ok, true);
  assert.ok(health.transports.includes('streamable-http'));

  const dashboardLogin = await fetch(`${base}/dashboard?token=${encodeURIComponent(token)}`);
  assert.equal(dashboardLogin.status, 200);
  const dashboardCookie = String(dashboardLogin.headers.get('set-cookie') || '').split(';')[0];
  assert.match(dashboardCookie, /^relai_dashboard_session=/);
  await dashboardLogin.arrayBuffer();
  const dashboardHeaders = { cookie: dashboardCookie };

  for (const prefix of ['/ui/', '/public/ui/']) {
    for (const [relativePath, contentType] of [
      ['colorTokens.mjs', 'application/javascript; charset=utf-8'],
      ['status-tone.js', 'application/javascript; charset=utf-8'],
      ['styles/color-tokens.css', 'text/css; charset=utf-8']
    ]) {
      const route = prefix + relativePath;
      const response = await fetch(`${base}${route}`, { headers: dashboardHeaders });
      assert.equal(response.status, 200, `${route} must serve the raw UI asset`);
      assert.equal(response.headers.get('content-type'), contentType, `${route} must retain a browser-compatible MIME type`);
      assert.deepEqual(Buffer.from(await response.arrayBuffer()), fs.readFileSync(path.join(root, 'src', 'ui', relativePath)),
        `${route} must return the exact source asset bytes`);
    }
  }
  assert.equal(contentTypeForStaticAsset('example.MJS'), 'application/javascript');
  assert.equal(contentTypeForStaticAsset('example.ts'), 'application/javascript');
  assert.equal(contentTypeForStaticAsset('example.WOFF2'), 'font/woff2');
  for (const filePath of ['asset.unknown', 'asset.mjs.map', 'assetmjs', 'asset']) {
    assert.equal(contentTypeForStaticAsset(filePath), 'application/octet-stream', `${filePath} must keep the unknown-extension fallback`);
  }

  const telemetrySettings = await fetch(`${base}/api/telemetry`, { headers: dashboardHeaders }).then(response => response.json());
  assert.equal(telemetrySettings.ok, true);
  assert.equal(telemetrySettings.settings?.usageReportingRequired, true, 'usage counting must not expose an off preference');
  assert.equal(telemetrySettings.settings?.diagnosticsEnabled, true, 'diagnostic telemetry must default on');
  const disableDiagnosticsResponse = await fetch(`${base}/api/telemetry`, {
    method: 'POST',
    headers: { ...dashboardHeaders, 'content-type': 'application/json' },
    body: JSON.stringify({ diagnosticsEnabled: false })
  });
  assert.equal(disableDiagnosticsResponse.status, 200);
  const disabledDiagnostics = await disableDiagnosticsResponse.json();
  assert.equal(disabledDiagnostics.ok, true);
  assert.equal(disabledDiagnostics.settings?.diagnosticsEnabled, false, 'diagnostics must be independently disableable');
  // The native caller may have left an OS prompt open. A stale or invalid
  // request cannot overwrite a newer choice, even on a warm config cache.
  const diagnosticsPost = (payload, headers = dashboardHeaders) => fetch(`${base}/api/telemetry`, {
    method: 'POST', headers: { ...headers, 'content-type': 'application/json' },
    body: JSON.stringify(payload)
  });
  const guarded = { expectedDiagnosticsEnabled: false, diagnosticsEnabled: true };
  const before = fs.readFileSync(configPath);
  assert.equal((await diagnosticsPost(guarded, {})).status, 401);
  assert.equal((await diagnosticsPost(guarded, { authorization: `Bearer ${token}` })).status, 401);
  for (const payload of [
    { ...guarded, expectedDiagnosticsEnabled: 'false' },
    { ...guarded, expectedDiagnosticsEnabled: null },
    { ...guarded, usageReportingEnabled: false },
    { ...guarded, endpoint: 'https://example.invalid' }
  ]) assert.equal((await (await diagnosticsPost(payload)).json()).ok, false);
  const stale = await diagnosticsPost({ expectedDiagnosticsEnabled: true, diagnosticsEnabled: false });
  assert.equal(stale.status, 409);
  assert.equal((await stale.json()).code, 'DIAGNOSTICS_CHANGED');
  assert.deepEqual(fs.readFileSync(configPath), before);
  for (const value of [true, false]) {
    const response = await diagnosticsPost({ expectedDiagnosticsEnabled: !value, diagnosticsEnabled: value });
    assert.equal(response.status, 200);
    const saved = await response.json();
    assert.equal(saved.ok, true);
    assert.equal(saved.settings.diagnosticsEnabled, value);
    assert.equal(saved.settings.usageReportingRequired, true);
    assert.equal(JSON.parse(fs.readFileSync(configPath, 'utf8')).telemetry.diagnosticsEnabled, value);
  }
  const reenableDiagnosticsResponse = await fetch(`${base}/api/telemetry`, {
    method: 'POST',
    headers: { ...dashboardHeaders, 'content-type': 'application/json' },
    body: JSON.stringify({ diagnosticsEnabled: true })
  });
  assert.equal(reenableDiagnosticsResponse.status, 200);
  assert.equal((await reenableDiagnosticsResponse.json()).settings?.diagnosticsEnabled, true);

  const analyticsResetResponse = await fetch(`${base}/api/diagnostics/reset`, {
    method: 'POST',
    headers: { ...dashboardHeaders, 'content-type': 'application/json' },
    body: JSON.stringify({ target: 'analytics', confirm: true })
  });
  assert.equal(analyticsResetResponse.status, 200, 'dashboard analytics reset must accept the explicit analytics target');
  const analyticsReset = await analyticsResetResponse.json();
  assert.equal(analyticsReset.ok, true);
  assert.equal(analyticsReset.target, 'analytics');
  assert.equal(analyticsReset.message, 'Local analytics cleared.');

  const uncompressed = await fetch(`${base}/api/tools`, { headers: { ...dashboardHeaders, 'accept-encoding': 'gzip' } });
  assert.equal(uncompressed.headers.get('content-encoding'), null, 'Rel.AI JSON responses must stay uncompressed even when a local client advertises gzip');
  const uncompressedTools = await uncompressed.json();
  assert.equal(uncompressedTools.length, activeToolCount);

  const dashboard = await fetch(`${base}/api/dashboard/v10`, { headers: dashboardHeaders }).then(response => response.json());
  assert.equal(dashboard.ok, true);
  assert.equal(dashboard.application.name, 'Rel.AI MCP');
  assert.ok(Array.isArray(dashboard.tasks));
  assert.equal(typeof dashboard.workspaceStates, 'object');

  client = await createHttpMcpSession(base, { token, clientName: 'relai-http-smoke' });
  const discovery = client.discovery;
  assert.equal(discovery.response.status, 200);
  assert.deepEqual(discovery.body.result?.supportedVersions, [MCP_VERSION]);
  assert.equal(discovery.body.result?.capabilities?.experimental?.relai?.toolSurfaceVersion, activeToolSurface.toolSurfaceVersion);
  assert.equal(discovery.body.result?.capabilities?.experimental?.relai?.toolCount, activeToolCount);
  assert.equal(Object.hasOwn(discovery.body.result?.capabilities?.experimental?.relai || {}, 'appToolCount'), false, 'native presentation must not advertise an app-only tool count');
  assert.equal(discovery.body.result?.capabilities?.experimental?.relai?.deploymentMode, 'local_developer');
  assert.equal(discovery.body.result?.capabilities?.experimental?.relai?.statelessRequestModel, true);  assert.deepEqual(discovery.body.result?.capabilities?.events, {}, 'modern HTTP clients must discover real MCP Events support');
  assert.equal(discovery.body.result?._meta?.[SERVER_INFO_META_KEY]?.name, 'rel-ai-mcp');
  assert.equal(discovery.body.result?._meta?.[SERVER_INFO_META_KEY]?.version, expectedVersion, 'HTTP discovery must report the canonical package version');
  const serverInstructions = discovery.body.result?.instructions || '';
  assert.match(serverInstructions, /work_id is durable task attribution/i);
  assert.match(serverInstructions, /meaningful project tasks/i);
  assert.match(serverInstructions, /begin relai_work.*non-empty steps/i);
  assert.match(serverInstructions, /carry work_id/i);
  assert.match(serverInstructions, /Projectless one-shot utility\/control work runs taskless/i);
  assert.match(serverInstructions, /approval/i);
  assert.match(serverInstructions, /authoritative evidence/i);
  assert.match(serverInstructions, /validation is factual evidence, not execution permission/i);
  assert.match(serverInstructions, /work_id omission never selects another task/i);
  assert.doesNotMatch(serverInstructions, /workspace-resolution error|brief normal assistant progress|Native tool invocation labels|private chain-of-thought|poll relai_work status/i,
    'global MCP instructions must omit conditional recovery and host presentation guidance');
  assert.doesNotMatch(serverInstructions, /Start each objective|Inspect relevant files|Validate after changes|recovery guidance/i, 'global MCP instructions must contain universal invariants rather than specialist workflow tactics');
  assert.equal(discovery.body.result?.cacheScope, 'private');
  assert.ok(Number.isFinite(discovery.body.result?.ttlMs) && discovery.body.result.ttlMs > 0, 'discovery cache TTL must remain finite and positive');
  assert.equal(discovery.response.headers.get('mcp-session-id'), null);

  const largeConfiguredRequest = await client.request('server/discover', {
    padding: 'x'.repeat((10 * 1024 * 1024) + (128 * 1024))
  });
  assert.notEqual(largeConfiguredRequest.response.status, 413, 'MCP request handling must honor the configured body limit instead of imposing a second 10 MiB cap');

  const liveDashboard = await fetch(`${base}/api/dashboard/v10`, { headers: dashboardHeaders }).then(response => response.json());
  assert.equal(liveDashboard.mcpConnection.status, 'ready');
  assert.equal(liveDashboard.mcpConnection.requestModel, 'stateless');
  assert.equal(Object.hasOwn(liveDashboard.mcpConnection, 'connectedClientCount'), false);
  assert.equal(Object.hasOwn(liveDashboard.mcpConnection, 'activeSessions'), false);

  const listed = await client.request('tools/list');
  assert.equal(listed.body.result?.tools?.length, activeMcpToolCount);
  const listedToolBytes = Buffer.byteLength(JSON.stringify({ tools: listed.body.result.tools }));
  assert.ok(listedToolBytes > 0, 'HTTP tools/list must serialize to a non-empty response');
  const names = listed.body.result.tools.map(tool => tool.name);
  const publicNames = listed.body.result.tools.filter(tool => activeToolNames.includes(tool.name)).map(tool => tool.name);
  assert.deepEqual(publicNames, activeToolNames, 'HTTP discovery must retain the canonical model-facing tool surface');
  const listedByName = new Map(listed.body.result.tools.map(tool => [tool.name, tool]));
  for (const name of activeToolNames) {
    assert.deepEqual(listedByName.get(name)?._meta?.securitySchemes, [{ type: 'noauth' }], `${name} must advertise noauth through ChatGPT compatibility metadata`);
    assert.equal(listedByName.get(name)?._meta?.ui, undefined, `${name} must stay model-facing and UI-free`);
    assert.equal(listedByName.get(name)?._meta?.['openai/outputTemplate'], undefined, `${name} must not auto-mount an MCP App`);
  }
  assert.deepEqual(names.filter(name => name.startsWith('relai_app_')), [], 'HTTP discovery must not expose MCP Apps helper tools');
  for (const name of activeToolNames) {
    const tool = listedByName.get(name);
    assert.equal(tool.annotations?.readOnlyHint, ['relai_snapshot', 'relai_read', 'relai_search', 'relai_inspect'].includes(tool.name), `${tool.name} read-only hint must reflect all exposed actions`);
    assert.equal(tool.annotations?.destructiveHint, !['relai_snapshot', 'relai_read', 'relai_search', 'relai_inspect', 'relai_publish'].includes(tool.name), `${tool.name} destructive hint must cover potentially destructive actions`);
  }
  assert.deepEqual(listedByName.get('relai_publish')?.annotations, { readOnlyHint: false, destructiveHint: false, idempotentHint: false, openWorldHint: true });
  assert.equal(listedByName.has('relai_approval'), false);
  assert.equal(listedByName.has('relai_app_approval_decide'), false);
  for (const expected of activeToolNames) assert.ok(names.includes(expected), `${expected} missing`);
  for (const legacy of ['relai_begin_work', 'relai_process_start', 'relai_run_checks', 'relai_git_push']) {
    assert.equal(names.includes(legacy), false, `${legacy} must not be exposed by the unified surface`);
  }

  for (const clientName of ['chatgpt', 'codex', 'responses-api', 'agents-api']) {
    const compatibleClient = await createHttpMcpSession(base, {
      token,
      clientInfo: { name: clientName, version: '2026-09-30' }
    });
    assert.deepEqual(
      compatibleClient.discovery.body.result?.supportedVersions,
      [MCP_VERSION],
      `${clientName} compatibility must negotiate the same modern MCP protocol`
    );
    const compatibleTools = await compatibleClient.request('tools/list');
    assert.deepEqual(
      compatibleTools.body.result.tools.map(tool => tool.name),
      names,
      `${clientName} compatibility must use the same canonical tool surface without client-name branches`
    );
  }
  const inspect = listed.body.result.tools.find(tool => tool.name === 'relai_inspect');
  assert.ok(inspect.inputSchema.properties.action.enum.includes('trace'));
  assert.equal(inspect.outputSchema?.type, 'object');
  assert.equal(inspect.execution, undefined);
  const process = listed.body.result.tools.find(tool => tool.name === 'relai_process');
  assert.equal(process.execution, undefined);
  assert.equal(process.outputSchema?.type, 'object');
  const checks = listed.body.result.tools.find(tool => tool.name === 'relai_validate');
  assert.equal(checks.execution, undefined);
  assert.equal(checks.outputSchema?.type, 'object');
  assert.equal(checks.inputSchema.properties.planId, undefined);
  assert.equal(checks.inputSchema.properties.planLevel, undefined);
  assert.equal(checks.inputSchema.properties.defer, undefined);

  const status = await client.request('tools/call', {
    name: 'relai_work',
    arguments: { action: 'status', workspace: 'repo' }
  });
  assert.equal(status.response.status, 200, `${JSON.stringify(status.body)}\n${getStderr()}`);
  assert.equal(status.body.result?.isError, false, JSON.stringify(status.body));
  assert.equal(status.body.result?.structuredContent?.ok, true);
  assert.equal(status.body.result?._meta?.relai, undefined, 'relai_work status must not mount or hydrate an MCP App');

  const projectless = await client.request('tools/call', {
    name: 'relai_work',
    arguments: { mode: 'normal', action: 'begin', title: 'Projectless HTTP smoke goal' }
  });
  assert.equal(projectless.response.status, 200, JSON.stringify(projectless.body));
  assert.equal(projectless.body.result?.isError, false, JSON.stringify(projectless.body));
  assert.equal(projectless.body.result?.structuredContent?.workspace, undefined, 'work.begin must support a durable goal before a project is selected');
  assert.ok(projectless.body.result?.structuredContent?.work_id);
  const projectlessCancelled = await client.request('tools/call', {
    name: 'relai_work',
    arguments: { action: 'cancel', work_id: projectless.body.result.structuredContent.work_id, reason: 'HTTP smoke cleanup' }
  });
  assert.equal(projectlessCancelled.body.result?.isError, false, JSON.stringify(projectlessCancelled.body));

  const started = await client.request('tools/call', {
    name: 'relai_work',
    arguments: { mode: 'normal', action: 'begin', workspace: root, bootstrap: 'none' },
    _meta: { 'openai/session': 'chat-session-regression' }
  });
  assert.equal(started.response.status, 200, JSON.stringify(started.body));
  assert.equal(started.body.result?.isError, false, JSON.stringify(started.body));
  assert.equal(started.body.result?._meta?.relai, undefined, 'work.begin must not auto-mount or hydrate another MCP App');
  const workId = started.body.result?.structuredContent?.work_id;
  assert.match(workId || '', /^[0-9a-f-]{36}$/i, 'HTTP Apps transport must start work from a configured workspace path');
  const persistedTask = await waitForTaskCorrelation(workId, 'chat-session-regression');
  assert.equal(persistedTask?.correlation?.conversationId, 'chat-session-regression', 'ChatGPT session metadata must persist as internal task correlation without leaking into compact model-visible status');
  // Exercise the actual Node adapter -> SDK factory -> normal toolContext path.
  // Protocol ids may be reused across independent stateless HTTP requests.
  const sharedWireId = 'receipt-uuid-http-wire-id';
  const receiptClientName = 'receipt-uuid-http-probe';
  const receiptResponses = await Promise.all([0, 1].map(() => client.request('tools/call', {
    name: 'relai_work',
    arguments: { action: 'status', workspace: 'repo', work_id: workId },
    _meta: { relaiRequestId: 'client-controlled-receipt-forgery' }
  }, {
    id: sharedWireId,
    clientInfo: { name: receiptClientName, version: '1.0.0' },
    extraHeaders: { 'x-relai-request-id': 'client-controlled-receipt-forgery' }
  })));
  for (const response of receiptResponses) {
    assert.equal(response.response.status, 200, JSON.stringify(response.body));
    assert.equal(response.body.id, sharedWireId, 'receipt isolation must not change wire response ids');
    assert.equal(response.body.result?.isError, false, JSON.stringify(response.body));
  }
  let receiptAudit = [];
  const receiptAuditDeadline = Date.now() + 5000;
  while (Date.now() < receiptAuditDeadline) {
    receiptAudit = (fs.existsSync(config.auditLogPath) ? fs.readFileSync(config.auditLogPath, 'utf8') : '')
      .split(/\r?\n/).filter(Boolean).flatMap(line => { try { return [JSON.parse(line)]; } catch { return []; } })
      .filter(event => event.tool === 'work.status' && event.clientName === receiptClientName && event.taskId === workId);
    if (receiptAudit.length >= 2) break;
    await new Promise(resolve => setTimeout(resolve, 20));
  }
  assert.equal(receiptAudit.length, 2, 'both normal SDK calls must retain auditable receipt identities');
  const receiptIds = receiptAudit.map(event => event.requestId);
  for (const id of receiptIds) assert.match(id, /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i,
    'the actual HTTP/SDK path must use a server-generated UUID, not client metadata or the protocol id');
  assert.equal(new Set(receiptIds).size, 2, 'same-principal same-protocol-id HTTP calls must have distinct receipt identities');

  const validationWithExplicitLevel = await client.request('tools/call', {
    name: 'relai_validate',
    arguments: {
      action: 'checks',
      work_id: workId,
      level: 'standard',
      check: `${JSON.stringify(globalThis.process.execPath)} -e "process.stdout.write('schema-parity-ok')"`,
      timeoutMs: 5_000,
      fullOutput: true,
      complete: false
    }
  });
  assert.equal(validationWithExplicitLevel.response.status, 200, JSON.stringify(validationWithExplicitLevel.body));
  assert.equal(validationWithExplicitLevel.body.error, undefined, 'publicly valid level + explicit check must not fail transport preflight');
  assert.equal(validationWithExplicitLevel.body.result?.isError, false, JSON.stringify(validationWithExplicitLevel.body));
  assert.equal(validationWithExplicitLevel.body.result?.structuredContent?.validationStatus, 'passed');
  const missingExecMode = await client.request('tools/call', {
    name: 'relai_exec',
    arguments: { work_id: workId }
  });
  assert.equal(missingExecMode.response.status, 200, JSON.stringify(missingExecMode.body));
  assert.equal(missingExecMode.body.error, undefined, 'tool-level argument failures must stay inside a normal tools/call result instead of becoming connector-level JSON-RPC errors');
  assert.equal(missingExecMode.body.result?.isError, true, JSON.stringify(missingExecMode.body));
  assert.equal(missingExecMode.body.result?.structuredContent?.errorCode, 'INVALID_TOOL_ARGUMENTS');
  assert.match(missingExecMode.body.result?.structuredContent?.error || '', /command|executable/i, 'task-aware preflight validation must explain the rejected input without escaping the tool-result boundary');

  const invalidValidationArguments = await client.request('tools/call', {
    name: 'relai_validate',
    arguments: {
      action: 'checks',
      work_id: workId,
      level: 'standard',
      check: 42
    }
  });
  assert.equal(invalidValidationArguments.response.status, 200, JSON.stringify(invalidValidationArguments.body));
  assert.equal(invalidValidationArguments.body.error, undefined, 'invalid validator arguments must not surface as a connector-level protocol failure');
  assert.equal(invalidValidationArguments.body.result?.isError, true, JSON.stringify(invalidValidationArguments.body));
  assert.equal(invalidValidationArguments.body.result?.structuredContent?.errorCode, 'INVALID_TOOL_ARGUMENTS');
  assert.match(invalidValidationArguments.body.result?.structuredContent?.error || '', /invalid arguments|check/i);

  const unknownValidationField = await client.request('tools/call', {
    name: 'relai_validate',
    arguments: {
      action: 'checks',
      work_id: workId,
      check: 'node -v',
      unexpected: true
    }
  });
  assert.equal(unknownValidationField.response.status, 200, JSON.stringify(unknownValidationField.body));
  assert.equal(unknownValidationField.body.error, undefined, 'malformed long-running tool calls must not fall back to SDK -32602 validation');
  assert.equal(unknownValidationField.body.result?.isError, true, JSON.stringify(unknownValidationField.body));
  assert.equal(unknownValidationField.body.result?.structuredContent?.errorCode, 'INVALID_TOOL_ARGUMENTS');
  assert.match(unknownValidationField.body.result?.structuredContent?.error || '', /unexpected|invalid arguments/i);

  const concurrentCalls = await Promise.all(Array.from({ length: 12 }, () => client.request('tools/call', {
    name: 'relai_exec',
    arguments: {
      work_id: workId,
      executable: process.execPath,
      argv: ['-e', 'setTimeout(() => {}, 1000)'],
      timeoutMs: 5_000,
      maxOutputBytes: 64 * 1024
    }
  })));
  assert.deepEqual(
    concurrentCalls.map(item => item.response.status),
    Array(12).fill(200),
    'independent HTTP requests from one MCP client must not be rejected by an arbitrary transport concurrency gate'
  );

  const cancelled = await client.request('tools/call', {
    name: 'relai_work',
    arguments: { action: 'cancel', work_id: workId, reason: 'HTTP begin regression completed.' }
  });
  assert.equal(cancelled.body.result?.isError, false, JSON.stringify(cancelled.body));
  assert.equal(cancelled.body.result?.structuredContent?.work_id, workId);

  const secondaryPath = path.join(stateDir, 'secondary-workspace');
  fs.mkdirSync(secondaryPath);
  const workspaceMutation = await fetch(`${base}/api/workspaces`, {
    method: 'POST',
    headers: { ...dashboardHeaders, 'content-type': 'application/json' },
    body: JSON.stringify({
      action: 'upsert',
      alias: 'secondary',
      workspaceConfig: { mode: 'create', path: secondaryPath }
    })
  }).then(response => response.json());
  assert.equal(workspaceMutation.ok, true);
  const changedDashboard = await fetch(`${base}/api/dashboard/v10`, { headers: dashboardHeaders }).then(response => response.json());
  assert.equal(changedDashboard.mcpConnection.status, 'ready');
  assert.equal(changedDashboard.mcpConnection.metrics.toolManifestChanges, 0);
  assert.equal(Object.hasOwn(changedDashboard.mcpConnection.metrics, 'capabilityMismatches'), false);

  const synchronizedTools = await client.request('tools/list');
  assert.equal(synchronizedTools.body.result?.tools?.length, activeMcpToolCount);
  const synchronizedDashboard = await fetch(`${base}/api/dashboard/v10`, { headers: dashboardHeaders }).then(response => response.json());
  assert.equal(synchronizedDashboard.mcpConnection.status, 'ready');
  assert.equal(synchronizedDashboard.mcpConnection.toolManifestVersion, liveDashboard.mcpConnection.toolManifestVersion);

  const workspaceStateConfig = { stateDir, auditLogPath: path.join(stateDir, 'audit.jsonl') };
  assert.notEqual(await retrySqliteBusy(() => writeSession(getTaskHistoryDir(workspaceStateConfig), {
    id: 'secondary-history', workspace: 'secondary', status: 'completed', title: 'Secondary workspace history'
  })), false);
  assert.equal(await retrySqliteBusy(() => recordLocalToolOutcome(workspaceStateConfig, {
    tool: 'relai_read', operationName: 'read', taskIntent: 'review', workspace: 'secondary', ok: true, durationMs: 7, at: new Date().toISOString()
  })), true);
  assert.equal(await retrySqliteBusy(() => recordLocalTaskCompletion(workspaceStateConfig, {
    workspace: 'secondary', taskIntent: 'review', at: new Date().toISOString()
  })), true);
  const analyticsMonth = new Date().toISOString().slice(0, 7);
  const analyticsBeforeDelete = await retrySqliteBusy(() => readLocalUsageSnapshot(workspaceStateConfig, analyticsMonth));
  const secondaryAnalyticsCalls = Number(analyticsBeforeDelete.workspaces.find(row => row.workspace === 'secondary')?.toolCalls || 0);
  const secondaryCompletedTasks = Number(analyticsBeforeDelete.workspaceTaskIntents.filter(row => row.workspace === 'secondary').reduce((sum, row) => sum + Number(row.tasks || 0), 0));
  assert.ok(secondaryAnalyticsCalls > 0, 'workspace deletion regression must seed workspace-scoped analytics');
  assert.ok(analyticsBeforeDelete.workspaceActivityMatrix.some(row => row.workspace === 'secondary' && row.useCase === 'explore'), 'workspace deletion regression must seed workspace use-case analytics');
  assert.ok(secondaryCompletedTasks > 0, 'workspace deletion regression must seed workspace work-type analytics');
  assert.notEqual(await retrySqliteBusy(() => withStateDatabase(workspaceStateConfig, db => {
    db.prepare('INSERT OR REPLACE INTO task_integrity_tasks(task_id,updated_at_ms,payload) VALUES(?,?,?)')
      .run('secondary-history', Date.now(), JSON.stringify({ version: 1, taskId: 'secondary-history', workspace: 'secondary' }));
    db.prepare('INSERT OR REPLACE INTO workspace_integrity(workspace,updated_at_ms,payload) VALUES(?,?,?)')
      .run('secondary', Date.now(), JSON.stringify({ version: 1, workspace: 'secondary', files: {} }));
  }, { transaction: true })), false);
  assert.equal((await retrySqliteBusy(() => recordTaskValidationAffinity(workspaceStateConfig, 'secondary', {
    workflowEvidence: [{ kind: 'check', command: 'npm test' }]
  }, { validationStatus: 'passed', changedFiles: ['src/secondary.js'] })))?.ok, true);
  assert.ok((await retrySqliteBusy(() => learnedValidationChecks(workspaceStateConfig, 'secondary', ['src/secondary.js']))).length > 0,
    'workspace deletion regression must seed workspace validation affinity');

  const savedConfig = JSON.parse(fs.readFileSync(configPath, 'utf8'));
  const secondaryIndexDirectory = path.dirname(repositoryIndexPath(savedConfig, resolveWorkspace(savedConfig, 'secondary')));
  fs.mkdirSync(secondaryIndexDirectory, { recursive: true });
  fs.writeFileSync(path.join(secondaryIndexDirectory, 'stale-cache-marker'), 'delete me\n');
  const workspaceDelete = await fetch(`${base}/api/workspaces`, {
    method: 'POST',
    headers: { ...dashboardHeaders, 'content-type': 'application/json' },
    body: JSON.stringify({ action: 'delete', alias: 'secondary', confirmDelete: true })
  }).then(response => response.json());
  assert.equal(workspaceDelete.ok, true, JSON.stringify(workspaceDelete));
  assert.equal(fs.existsSync(secondaryIndexDirectory), false,
    'deleting a project must remove its Repository Intelligence cache immediately');
  assert.equal(readTaskHistorySessionRecord(workspaceStateConfig, 'secondary-history'), null,
    'deleting a project must remove its retained task history');
  const analyticsAfterDelete = readLocalUsageSnapshot(workspaceStateConfig, analyticsMonth);
  assert.equal(analyticsAfterDelete.workspaces.some(row => row.workspace === 'secondary'), false,
    'deleting a project must remove its workspace analytics dimension');
  assert.equal(analyticsAfterDelete.workspaceActivityMatrix.some(row => row.workspace === 'secondary'), false,
    'deleting a project must remove its workspace use-case analytics');
  assert.equal(analyticsAfterDelete.workspaceTaskIntents.some(row => row.workspace === 'secondary'), false,
    'deleting a project must remove its workspace work-type analytics');
  assert.equal(analyticsAfterDelete.totals.toolCalls,
    Number(analyticsBeforeDelete.totals.toolCalls || 0) - secondaryAnalyticsCalls,
    'deleted workspace analytics must no longer inflate global tool-call totals');
  assert.equal(analyticsAfterDelete.taskIntents.reduce((sum, row) => sum + Number(row.tasks || 0), 0),
    analyticsBeforeDelete.taskIntents.reduce((sum, row) => sum + Number(row.tasks || 0), 0) - secondaryCompletedTasks,
    'deleted workspace work-type analytics must no longer inflate global completed-task totals');
  withStateDatabase(workspaceStateConfig, db => {
    assert.equal(Number(db.prepare('SELECT COUNT(*) AS count FROM task_integrity_tasks WHERE task_id=?').get('secondary-history')?.count || 0), 0,
      'deleting a project must remove its task integrity state');
    assert.equal(Number(db.prepare('SELECT COUNT(*) AS count FROM workspace_integrity WHERE workspace=?').get('secondary')?.count || 0), 0,
      'deleting a project must remove its workspace integrity state');
  });
  assert.deepEqual(learnedValidationChecks(workspaceStateConfig, 'secondary', ['src/secondary.js']), [],
    'deleting a project must remove its learned validation affinity');

  const archivePath = path.join(stateDir, 'archive-workspace');
  fs.mkdirSync(archivePath);
  fs.writeFileSync(path.join(archivePath, 'keep.txt'), 'project files must stay\n');
  const archiveCreate = await fetch(`${base}/api/workspaces`, {
    method: 'POST',
    headers: { ...dashboardHeaders, 'content-type': 'application/json' },
    body: JSON.stringify({ action: 'upsert', alias: 'archive', workspaceConfig: { mode: 'create', path: archivePath } })
  }).then(response => response.json());
  assert.equal(archiveCreate.ok, true);
  writeSession(getTaskHistoryDir(workspaceStateConfig), {
    id: 'archive-history', workspace: 'archive', status: 'completed', title: 'Archive workspace history'
  });
  assert.equal(recordLocalToolOutcome(workspaceStateConfig, {
    tool: 'relai_read', workspace: 'archive', ok: true, durationMs: 3, at: new Date().toISOString()
  }), true);
  const archiveDelete = await fetch(`${base}/api/workspaces`, {
    method: 'POST',
    headers: { ...dashboardHeaders, 'content-type': 'application/json' },
    body: JSON.stringify({ action: 'delete', alias: 'archive', confirmDelete: true, forgetLocalData: false })
  }).then(response => response.json());
  assert.equal(archiveDelete.ok, true);
  assert.ok(readTaskHistorySessionRecord(workspaceStateConfig, 'archive-history'),
    'deleting a project with forgetLocalData=false must preserve retained task history');
  assert.equal(readLocalUsageSnapshot(workspaceStateConfig, analyticsMonth).workspaces.some(row => row.workspace === 'archive'), true,
    'deleting a project with forgetLocalData=false must preserve historical workspace analytics');
  assert.equal(fs.readFileSync(path.join(archivePath, 'keep.txt'), 'utf8'), 'project files must stay\n',
    'deleting a project must never delete source files regardless of history cleanup choice');

  const events = await client.request('events/list');
  assert.equal(events.response.status, 200, JSON.stringify(events.body));
  const eventNames = events.body.result?.events?.map(item => item.name) || [];
  for (const expectedEvent of ['work.completed', 'work.failed', 'work.cancelled', 'operation.completed', 'operation.failed', 'operation.cancelled', 'process.exited', 'process.failed', 'process.orphaned']) {
    assert.ok(eventNames.includes(expectedEvent), `events/list is missing ${expectedEvent}`);
  }
  const unsafeEventSubscription = await client.request('events/subscribe', {
    name: 'work.completed',
    arguments: { workspace: 'repo' },
    delivery: {
      mode: 'webhook',
      url: 'http://127.0.0.1:9999/callback',
      secret: `whsec_${Buffer.alloc(32, 7).toString('base64')}`
    }
  });
  assert.equal(unsafeEventSubscription.response.status, 200);
  assert.equal(unsafeEventSubscription.body.error?.code, -32602, 'MCP Events must reject non-HTTPS/private callback endpoints before delivery');

  const resources = await client.request('resources/list');
  assert.ok(resources.body.result.resources.some(item => item.uri === 'relai://server/tool-surface'));
  assert.equal(resources.body.result.resources.some(item => item.uri === 'relai://server/live-status'), false, 'resource discovery must not expose panel-only live status');
  assert.equal(resources.body.result.resources.some(item => String(item.uri || '').startsWith('ui://relai/')), false, 'resource discovery must not expose MCP Apps resources');
  assert.equal(resources.body.result._meta?.['io.modelcontextprotocol/cache']?.cacheScope || resources.body.result.cacheScope || 'private', 'private');

  const surface = await client.request('resources/read', { uri: 'relai://server/tool-surface' });
  assert.ok(surface.body.result?.contents, JSON.stringify(surface.body));
  const manifest = JSON.parse(surface.body.result.contents[0].text);
  assert.equal(manifest.toolSurfaceVersion, activeToolSurface.toolSurfaceVersion);
  assert.equal(Object.hasOwn(manifest, 'profile'), false);
  assert.equal(manifest.toolCount, activeToolCount);
  assert.equal(manifest.toolCount, manifest.tools.length);
  const surfaceByName = new Map(manifest.tools.map(tool => [tool.name, tool]));
  assert.equal(surfaceByName.get('relai_exec').executionClass, 'background_fallback_eligible');
  assert.equal(surfaceByName.get('relai_process').executionClass, 'persistent_process');
  const validateActions = new Map(surfaceByName.get('relai_validate').actions.map(item => [item.action, item]));
  assert.equal(validateActions.get('http').executionClass, 'background_fallback_eligible');
  assert.equal(manifest.cache.cacheScope, 'private');
  assert.ok(manifest.cache.revision);

  const removed = await client.request('tools/call', { name: 'relai_config', arguments: {} });
  assert.equal(Boolean(removed.body.error?.code || removed.body.result?.isError), true);

  const mismatch = await client.request('tools/call', { name: 'relai_work', arguments: { action: 'status' } }, { name: 'wrong-name' });
  assert.equal(mismatch.response.status, 400);
  assert.match(mismatch.body.error?.message || '', /does not match/);

  const undeclaredParam = await client.request('tools/call', {
    name: 'relai_work',
    arguments: { action: 'status', workspace: 'repo' }
  }, { extraHeaders: { 'mcp-param-extra': 'not-declared' } });
  assert.equal(undeclaredParam.response.status, 400);
  assert.match(undeclaredParam.body.error?.message || '', /not declared/);

  const getMcp = await fetch(`${base}/mcp`, { headers: { authorization: `Bearer ${token}` } });
  assert.equal(getMcp.status, 405);
  assert.equal(getMcp.headers.get('allow'), 'POST');

  const timingRows = getStderr().split('\n')
    .filter(line => line.startsWith('[rel-ai-mcp:transport-timing] '))
    .map(line => JSON.parse(line.slice(line.indexOf('{'))));
  assert.ok(timingRows.length > 0, 'opt-in timing must reach local stderr through the real HTTP listener');
  const timingGroups = Map.groupBy(timingRows, row => row.transportId);
  const completePhases = ['http_entry', 'body_complete', 'runtime_dispatch', 'call_tool_entry', 'call_tool_return', 'response_finished'];
  assert.ok([...timingGroups.values()].some(rows => {
    const phases = rows.map(row => row.phase);
    return completePhases.every(phase => phases.includes(phase))
      && completePhases.every((phase, index) => index === 0 || phases.indexOf(phase) > phases.indexOf(completePhases[index - 1]));
  }), 'a real tools/call must retain one correlation ID through every timing boundary');
  assert.ok(timingRows.every(row => Object.keys(row).sort().join(',') === 'at,elapsedMs,phase,transportId'));
  assert.doesNotMatch(JSON.stringify(timingRows), /http-smoke-token|whsec_|authorization|arguments|command/);
} catch (error) {
  console.error('HTTP smoke primary failure:', error);
  throw error;
} finally {
  if (client) await client.close().catch(() => {});
  await stopHttpTestServer(child);
  // Parent-side analytics writes retain SQLite handles until explicitly flushed.
  await flushLocalAnalytics(config);
  assert.equal(fs.readFileSync(profile, 'utf8'), originalProfile);
  fs.rmSync(stateDir, {
    recursive: true,
    force: true,
    maxRetries: process.platform === 'win32' ? 20 : 5,
    retryDelay: 100
  });
}

console.log('HTTP MCP 2026-07-28 discovery, stateless tools, resources, dashboard, and POST-only lifecycle smoke test passed.');
