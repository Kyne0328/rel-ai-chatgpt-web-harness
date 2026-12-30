import assert from 'node:assert/strict';
import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';
import { spawn, spawnSync } from 'node:child_process';
import { once } from 'node:events';
import { fileURLToPath, pathToFileURL } from 'node:url';
import {
  CLIENT_CAPABILITIES_META_KEY,
  CLIENT_INFO_META_KEY,
  PROTOCOL_VERSION_META_KEY
} from '@modelcontextprotocol/server';
import { resolveCurrentUnpacked } from './current-unpacked.mjs';
import { electronPlatformSpec, normalizeElectronArch, normalizeElectronPlatform } from './electron-platform.mjs';
import { verifyPackagedPublicToolCatalog } from './packaged-public-tool-catalog.mjs';
import { verifyLinuxDesktopLocalMcpBearer, verifyPackagedWindowsLocalMcpBearer } from './packaged-local-mcp-bearer.mjs';
import { verifyLinuxRuntimeBuildStatus, verifyWindowsRuntimeBuildStatus } from './packaged-windows-runtime-build-status.mjs';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const releaseManifest = JSON.parse(fs.readFileSync(path.join(root, 'release-manifest.json'), 'utf8'));
const { applicationVersion, protocolVersion: mcpProtocolVersion, toolSurfaceVersion, toolCount } = releaseManifest;
const mcpToolCount = toolCount;
const platform = normalizeElectronPlatform(process.env.REL_AI_TARGET_PLATFORM || process.platform);
const targetArch = normalizeElectronArch(process.env.REL_AI_TARGET_ARCH || process.arch);
const platformSpec = electronPlatformSpec(platform, targetArch);
const directoryArgument = process.argv.indexOf('--dir');
const packageDirectory = directoryArgument >= 0
  ? path.resolve(root, String(process.argv[directoryArgument + 1] || ''))
  : resolveCurrentUnpacked(root, { allowBuildCheck: true, platform });
const resources = path.join(packageDirectory, platformSpec.resourcesDirectory || 'resources');
const packagedServer = path.join(resources, 'bin', 'rel-ai-mcp-http.js');
assert.equal(fs.existsSync(packagedServer), true, `Packaged backend is missing from ${packageDirectory}. Build the unpacked app before connector acceptance.`);
const linuxBearer = platform === 'linux' ? verifyLinuxDesktopLocalMcpBearer(resources, root) : null;
const publicCatalog = platform === 'win32' || platform === 'linux'
  ? verifyPackagedPublicToolCatalog(resources, root) : null;
if (platform === 'win32') {
  verifyPackagedWindowsLocalMcpBearer(resources, root);
  verifyWindowsRuntimeBuildStatus(resources, root);
} else if (platform === 'linux') {
  verifyLinuxRuntimeBuildStatus(resources, root);
}

const sandbox = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-packaged-connector-'));
const workspace = path.join(sandbox, 'workspace');
const stateDir = path.join(sandbox, 'state');
const configPath = path.join(sandbox, 'config.json');
const localBearerToken = 'packaged-connector-local-bearer-token';
let port = 0;
let base = '';
let child;
let primarySession = null;
let reconnectSession = null;
let dashboardCookie = '';
let stderr = '';

fs.mkdirSync(workspace, { recursive: true });
fs.writeFileSync(path.join(workspace, 'acceptance.txt'), 'packaged connector acceptance\n');
fs.writeFileSync(path.join(workspace, 'acceptance.mjs'), "import assert from 'node:assert/strict';\nimport fs from 'node:fs';\nassert.equal(fs.readFileSync(new URL('./acceptance.txt', import.meta.url), 'utf8'), 'packaged connector acceptance verified\\n');\n");
fs.writeFileSync(path.join(workspace, 'package.json'), `${JSON.stringify({
  name: 'relai-packaged-acceptance',
  private: true,
  type: 'module',
  scripts: { check: 'node acceptance.mjs' }
}, null, 2)}\n`);
runGit('init');
runGit('config', 'user.name', 'Rel.AI Acceptance');
runGit('config', 'user.email', 'relai-acceptance@example.invalid');
runGit('add', '.');
runGit('commit', '-m', 'Initialize packaged acceptance workspace');
fs.writeFileSync(configPath, JSON.stringify({
  version: 2,
  stateDir,
  auditLogPath: path.join(stateDir, 'audit.jsonl'),
  workspaces: {
    acceptance: {
      path: workspace,
      commands: {},
      testCommands: {},
      context: { snapshotMaxFiles: 100, includeRoots: [], excludePaths: ['.git', 'node_modules'] }
    }
  }
}, null, 2));

try {
  // The copy uses its own profile. Finish its listener checks before starting
  // the main CLI so two independent service owners need not run concurrently.
  if (platform === 'linux') verifyLinuxPackagedOwners();
  child = spawn(process.execPath, [packagedServer, '--host', '127.0.0.1', '--port', '0', '--no-profile-write'], {
    cwd: resources,
    stdio: ['ignore', 'pipe', 'pipe'],
    env: {
      ...process.env,
      REL_AI_MCP_CONFIG: configPath,
      REL_AI_MCP_STATE_DIR: stateDir,
      REL_AI_MCP_TOKEN: localBearerToken
    }
  });
  child.stderr.on('data', chunk => { stderr += String(chunk || ''); });
  await waitForHealth();

  const challenge = await freshFetch(`${base}/mcp`, {
    method: 'POST',
    headers: mcpHeaders(),
    body: JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'tools/list', params: {} })
  });
  assert.equal(challenge.status, 401);
  assert.match(challenge.headers.get('www-authenticate') || '', /^Bearer\s+realm="rel-ai-local"$/i);
  assert.match(await challenge.text(), /private Rel\.AI bearer token/i);

  const dashboardBearerChallenge = await freshFetch(`${base}/api/dashboard/v10`, {
    headers: { authorization: `Bearer ${localBearerToken}` }
  });
  assert.equal(dashboardBearerChallenge.status, 401, 'dashboard APIs must not accept the MCP bearer token directly');

  primarySession = await initializeMcp(localBearerToken, '1.0.0');
  const discovered = primarySession.discovery;
  assert.ok(discovered.result?.supportedVersions?.includes(mcpProtocolVersion));
  assert.ok(discovered.result?.capabilities?.tools);
  assert.ok(discovered.result?.capabilities?.resources);
  assert.deepEqual(discovered.result?.capabilities?.events, {}, 'packaged modern HTTP connector must advertise MCP Events');
  assert.equal(discovered.result?.capabilities?.experimental?.relai?.toolSurfaceVersion, toolSurfaceVersion);
  assert.equal(discovered.result?.capabilities?.experimental?.relai?.toolCount, toolCount);
  assert.equal(Object.hasOwn(discovered.result?.capabilities?.experimental?.relai || {}, 'appToolCount'), false,
    'packaged native status presentation must not advertise app-only helpers');
  assert.equal(discovered.result?.capabilities?.experimental?.relai?.deploymentMode, 'local_developer');

  const tools = await mcp(primarySession, 11, 'tools/list', {});
  assert.equal(tools.result?.tools?.length, mcpToolCount);
  if (publicCatalog) {
    assert.deepEqual(tools.result.tools, publicCatalog.tools,
      'Packaged HTTP tools/list must match the exact sealed Rust catalog and stock SDK schema.');
  }
  if (platform === 'linux') {
    const invalid = await mcp(primarySession, 'catalog-invalid', 'tools/call', {
      name:'relai_process', arguments:{ action:'read', workspace:'acceptance', processId:[false] }
    });
    assert.equal(invalid.result?.isError, true);
    assert.equal(invalid.result.structuredContent, undefined, 'SDK validation must precede the tool body.');
    assert.match(invalid.result.content[0].text, /processId/i);
    const invalidToken = await freshFetch(base + '/mcp', { headers:{ authorization:'Bearer ' + localBearerToken + 'x' } });
    assert.equal(invalidToken.status, 401);
    console.log('RELAI_LINUX_HTTP_LOCAL_BEARER=rust-wasm sha256=' + linuxBearer.artifact.sha256
      + ' cli desktop-listener live-tunnel-revocation tokenless-loopback node-comparator-absent withheld-and-changed-refused');
    console.log(`RELAI_LINUX_HTTP_PUBLIC_TOOL_CATALOG=rust-wasm sha256=${publicCatalog.artifact.sha256} tools=${publicCatalog.tools.length} stock-schema-parity sdk-validation node-compactor-absent withheld-and-changed-refused`);
  }
  const toolNames = new Set(tools.result.tools.map(tool => tool.name));
  for (const requiredTool of ['relai_work', 'relai_read', 'relai_validate']) {
    assert.equal(toolNames.has(requiredTool), true, `Packaged tool surface is missing ${requiredTool}.`);
  }
  assert.equal(toolNames.has('relai_native_tasks_probe'), false);
  assert.deepEqual(tools.result.tools.filter(tool => tool.name.startsWith('relai_app_')).map(tool => tool.name), [], 'packaged connector must not expose MCP Apps helper tools');
  const toolByName = new Map(tools.result.tools.map(tool => [tool.name, tool]));
  for (const tool of tools.result.tools) {
    assert.equal(tool._meta?.ui, undefined, `${tool.name} must stay model-facing and UI-free in the packaged connector`);
    assert.equal(tool._meta?.['openai/outputTemplate'], undefined, `${tool.name} must not auto-mount an MCP App`);
    assert.equal(tool.annotations?.readOnlyHint, ['relai_snapshot', 'relai_read', 'relai_search', 'relai_inspect'].includes(tool.name), `${tool.name} read-only hint must reflect all exposed actions`);
    assert.equal(tool.annotations?.destructiveHint, !['relai_snapshot', 'relai_read', 'relai_search', 'relai_inspect', 'relai_publish'].includes(tool.name), `${tool.name} destructive hint must cover potentially destructive actions`);
  }
  assert.deepEqual(toolByName.get('relai_publish')?.annotations, { readOnlyHint: false, destructiveHint: false, idempotentHint: false, openWorldHint: true });
  assert.equal(toolNames.has('relai_approval'), false);
  assert.equal(toolByName.get('relai_validate')?.execution, undefined);
  assert.equal(toolByName.get('relai_exec')?.execution, undefined);
  assert.equal(toolByName.get('relai_process')?.execution, undefined);
  const resourcesList = await mcp(primarySession, 12, 'resources/list', {});
  assert.ok(resourcesList.result?.resources?.some(item => item.uri === 'relai://server/tool-surface'));
  assert.ok(resourcesList.result?.resources?.some(item => item.uri === 'relai://server/workspaces'));
  assert.equal(resourcesList.result?.resources?.some(item => item.uri === 'relai://server/live-status'), false, 'packaged connector must not expose panel-only live status');
  assert.equal(resourcesList.result?.resources?.some(item => String(item.uri || '').startsWith('ui://relai/')), false, 'packaged connector must not expose MCP Apps resources');
  const surface = await readResource(primarySession, 13, 'relai://server/tool-surface');
  assert.equal(surface.toolSurfaceVersion, toolSurfaceVersion);
  assert.equal(surface.toolCount, toolCount);
  const surfaceByName = new Map(surface.tools.map(tool => [tool.name, tool]));
  assert.equal(surfaceByName.get('relai_exec').executionClass, 'background_fallback_eligible');
  assert.equal(surfaceByName.get('relai_process').executionClass, 'persistent_process');
  assert.equal(Object.hasOwn(surface, 'compatibilityAliases'), false);
  const help = await readResourceText(primarySession, 14, 'relai://server/help');
  assert.ok(help.includes(`version: ${applicationVersion}`));

  const started = await callTool(primarySession, 15, 'relai_work', { mode: 'normal',
    action: 'begin',
    workspace: 'acceptance',
    title: 'Packaged connector acceptance',
    objective: 'Verify packaged ESM runtime, guarded mutation, validation, observability, completion, and reconnect behavior.'
  });
  const taskId = started.work_id;
  assert.ok(taskId);
  await callTool(primarySession, 16, 'relai_snapshot', { workspace: 'acceptance', work_id: taskId, maxEntries: 50 });
  const read = await callTool(primarySession, 17, 'relai_read', {
    workspace: 'acceptance', work_id: taskId, paths: ['acceptance.txt'], guidanceMode: 'none'
  });
  assert.equal(read.items?.[0]?.content, 'packaged connector acceptance\n');

  const expectedHead = runGit('rev-parse', '--verify', 'HEAD').trim();
  const exec = await callToolSettled(primarySession, 'read-head', 'relai_exec', {
    workspace: 'acceptance', work_id: taskId,
    executable: 'git', argv: ['rev-parse', '--verify', 'HEAD']
  });
  assert.equal(exec.executed, true);
  assert.equal(exec.commandSucceeded, true);
  assert.equal(exec.exitCode, 0);
  assert.equal(exec.stdout.trim(), expectedHead);
  assert.deepEqual(exec.changedFiles ?? [], []);
  assert.equal(runGit('status', '--porcelain=v1', '--untracked-files=all'), '', 'read-only exec must leave the fixture clean');

  const edited = await callToolSettled(primarySession, 18, 'relai_edit', {
    workspace: 'acceptance',
    work_id: taskId,
    path: 'acceptance.txt',
    oldText: 'packaged connector acceptance\n',
    newText: 'packaged connector acceptance verified\n',
    returnDiff: true
  });
  assert.equal(edited.changed, true);
  assert.ok(edited.changedFiles?.includes('acceptance.txt'));
  assert.equal(fs.readFileSync(path.join(workspace, 'acceptance.txt'), 'utf8'), 'packaged connector acceptance verified\n');

  const status = await callTool(primarySession, 19, 'relai_work', { action: 'status', workspace: 'acceptance', work_id: taskId, detail: 'full' });
  assert.equal(status.version, applicationVersion);
  assert.equal(status.toolSurface?.toolCount, toolCount);
  assert.equal(status.toolSurface?.toolSurfaceVersion, toolSurfaceVersion);
  assert.ok(status.workspace?.repository?.changedFiles?.includes('acceptance.txt'));

  const activeDashboard = await dashboard();
  const packagedProvenance = JSON.parse(fs.readFileSync(path.join(resources, 'build-provenance.json'), 'utf8'));
  const identity = activeDashboard.runtime?.buildIdentity;
  assert.equal(identity?.state, 'recorded', 'the launched package must expose its cached build provenance');
  assert.equal(identity.sourceFingerprint, packagedProvenance.sourceFingerprint);
  assert.equal(identity.sourceRevision, packagedProvenance.sourceRevision);
  assert.equal(identity.dirty, packagedProvenance.dirty);
  assert.equal(identity.buildId, packagedProvenance.sourceFingerprint.slice(0, 12));
  assert.ok(Number.isFinite(Date.parse(identity.startedAt)));
  assert.ok(identity.schemaDigest.length > 0);
  if (platform === 'win32' || platform === 'linux') {
    assert.equal(identity.builtAt, packagedProvenance.builtAt);
    assert.equal(identity.provenanceSchemaVersion, 1);
    assert.deepEqual(status.runtime?.buildIdentity, identity, 'Work status and dashboard must share the packaged Rust build identity.');
  }
  const boundedStatus = await mcp(primarySession, 'bounded-status', 'tools/call', { name: 'relai_work', arguments: {
    action: 'status', workspace: 'acceptance', work_id: taskId, maxResponseBytes: 2048
  } });
  assert.equal(boundedStatus.result?.isError, false);
  assert.ok(Buffer.byteLength(JSON.stringify(boundedStatus.result), 'utf8') <= 2048, 'packaged status must honor its total UTF-8 tool-result budget');
  const history = await callTool(primarySession, 'typed-history', 'relai_work', {
    action: 'history', workspace: 'acceptance', kind: 'tasks', limit: 10
  });
  assert.ok(history.tasks?.some(task => task.work_id === taskId), 'packaged typed history must include the authorized task');


  for (const prefix of ['/ui/', '/public/ui/']) {
    for (const [relativePath, contentType] of [
      ['colorTokens.mjs', 'application/javascript; charset=utf-8'],
      ['status-tone.js', 'application/javascript; charset=utf-8'],
      ['styles/color-tokens.css', 'text/css; charset=utf-8']
    ]) {
      const route = prefix + relativePath;
      const response = await freshFetch(`${base}${route}`, { headers: { cookie: dashboardCookie } });
      assert.equal(response.status, 200, `${route} must serve the packaged raw UI asset`);
      assert.equal(response.headers.get('content-type'), contentType, `${route} must retain a browser-compatible MIME type`);
      assert.equal(await response.text(), fs.readFileSync(path.join(resources, 'src', 'ui', relativePath), 'utf8'),
        `${route} must return the exact packaged asset content`);
    }
  }
  assert.equal(activeDashboard.application?.version, applicationVersion);
  const activeTask = activeDashboard.tasks?.find(item => item.id === taskId || item.taskId === taskId);
  assert.ok(activeTask, 'dashboard task history must contain the active packaged acceptance task');
  assert.ok(activeDashboard.auditTail?.entries?.some(item => item.taskId === taskId && (item.publicTool || item.tool) === 'relai_edit' && item.ok !== false));

  const completed = await callToolSettled(primarySession, 20, 'relai_validate', {
    action: 'checks',
    workspace: 'acceptance',
    work_id: taskId,
    check: 'npm run check',
    complete: true,
    summary: 'Packaged ESM connector accepted after guarded write, validation, activity inspection, and reconnect verification.'
  });
  assert.equal(completed.validationStatus, 'passed');
  assert.equal(completed.completionKnown, true);
  assert.equal(completed.completionSource, 'relai_validate:checks');
  assert.ok(completed.changedFiles?.includes('acceptance.txt'));

  const completedDashboard = await dashboard();
  const persistedTask = completedDashboard.tasks?.find(item => item.id === taskId || item.taskId === taskId);
  assert.ok(persistedTask, 'dashboard history must persist the completed packaged acceptance task');
  assert.equal(persistedTask.completionKnown, true);
  assert.equal(persistedTask.status, 'completed');
  assert.ok(persistedTask.changedFiles?.includes('acceptance.txt'));
  const packagedAuditTools = completedDashboard.auditTail?.entries
    ?.filter(item => item.taskId === taskId)
    .map(item => ({ tool: item.tool, publicTool: item.publicTool, action: item.action })) || [];
  for (const expectedTool of ['relai_snapshot', 'relai_read', 'relai_exec', 'relai_edit', 'relai_work', 'relai_validate']) {
    assert.ok(
      completedDashboard.auditTail?.entries?.some(item => item.taskId === taskId && (item.publicTool || item.tool) === expectedTool),
      `dashboard activity is missing ${expectedTool}: ${JSON.stringify(packagedAuditTools)}`
    );
  }

  reconnectSession = await initializeMcp(localBearerToken, '2.0.0');
  const reconnected = reconnectSession.discovery;
  assert.ok(reconnected.result?.supportedVersions?.includes(mcpProtocolVersion));
  assert.ok(reconnected.result?.capabilities?.tools);
  assert.ok(reconnected.result?.capabilities?.resources);
  const reconnectedDashboard = await dashboard();
  const reconnectedTask = reconnectedDashboard.tasks?.find(item => item.id === taskId || item.taskId === taskId);
  assert.equal(reconnectedTask?.completionKnown, true);
  assert.equal(reconnectedTask?.status, 'completed');

  const recoveredRead = await mcp(reconnectSession, 31, 'tools/call', {
    name: 'relai_read',
    arguments: { workspace: 'acceptance', paths: ['acceptance.txt'], guidanceMode: 'none' }
  });
  assert.equal(recoveredRead.result?.isError, false, JSON.stringify(recoveredRead));
  assert.equal(recoveredRead.result?.structuredContent?.items?.[0]?.content, 'packaged connector acceptance verified\n');

  const chatGptInitializeResponse = await freshFetch(`${base}/mcp`, {
    method: 'POST',
    headers: mcpHeaders('', primarySession),
    body: JSON.stringify({
      jsonrpc: '2.0',
      id: 30,
      method: 'initialize',
      params: {
        protocolVersion: '2025-11-25',
        capabilities: {},
        clientInfo: { name: 'ChatGPT', version: '1.0.0' }
      }
    })
  });
  const chatGptInitialize = await readMcpResponse(chatGptInitializeResponse);
  assert.equal(chatGptInitializeResponse.status, 200, JSON.stringify(chatGptInitialize));
  assert.equal(chatGptInitialize.result?.protocolVersion, '2025-11-25');
  assert.equal(chatGptInitialize.result?.serverInfo?.name, 'rel-ai-mcp');
  assert.equal(chatGptInitialize.result?.serverInfo?.websiteUrl, 'https://kyne0328.github.io/rel-ai-chatgpt-web-harness/');
  assert.equal(chatGptInitializeResponse.headers.get('mcp-session-id'), null);

  const chatGptInitializedResponse = await freshFetch(`${base}/mcp`, {
    method: 'POST',
    headers: {
      ...mcpHeaders('', primarySession),
      'mcp-protocol-version': '2025-11-25'
    },
    body: JSON.stringify({ jsonrpc: '2.0', method: 'notifications/initialized', params: {} })
  });
  assert.equal(chatGptInitializedResponse.status, 202);
  assert.equal(await chatGptInitializedResponse.text(), '');

  const chatGptToolsResponse = await freshFetch(`${base}/mcp`, {
    method: 'POST',
    headers: {
      ...mcpHeaders('', primarySession),
      'mcp-protocol-version': '2025-11-25'
    },
    body: JSON.stringify({ jsonrpc: '2.0', id: 33, method: 'tools/list', params: {} })
  });
  const chatGptTools = await readMcpResponse(chatGptToolsResponse);
  assert.equal(chatGptToolsResponse.status, 400, JSON.stringify(chatGptTools));
  assert.equal(chatGptTools.error?.code, -32022);
  assert.deepEqual(chatGptTools.error?.data?.supported, [mcpProtocolVersion]);

  const chatGptStatusResponse = await freshFetch(`${base}/mcp`, {
    method: 'POST',
    headers: {
      ...mcpHeaders('', primarySession),
      'mcp-protocol-version': '2025-11-25'
    },
    body: JSON.stringify({
      jsonrpc: '2.0',
      id: 34,
      method: 'tools/call',
      params: { name: 'relai_work', arguments: { action: 'status', workspace: 'acceptance' } }
    })
  });
  const chatGptStatus = await readMcpResponse(chatGptStatusResponse);
  assert.equal(chatGptStatusResponse.status, 400, JSON.stringify(chatGptStatus));
  assert.equal(chatGptStatus.error?.code, -32022);
  assert.deepEqual(chatGptStatus.error?.data?.supported, [mcpProtocolVersion]);

  const initializeInsideModernEnvelope = await freshFetch(`${base}/mcp`, {
    method: 'POST',
    headers: mcpHeaders('initialize', primarySession),
    body: JSON.stringify({ jsonrpc: '2.0', id: 32, method: 'initialize', params: {
      protocolVersion: '2025-11-25', capabilities: {}, clientInfo: primarySession.clientInfo
    } })
  });
  assert.equal(initializeInsideModernEnvelope.status, 400);
  assert.equal((await readMcpResponse(initializeInsideModernEnvelope)).error?.code, -32601);

  for (const removedPath of ['/register', '/authorize', '/token', '/.well-known/oauth-protected-resource/mcp', '/sse', '/messages']) {
    const response = await freshFetch(`${base}${removedPath}`);
    assert.equal(response.status, 404, `${removedPath} must remain removed`);
  }

  if (platform === 'linux') console.log('RELAI_LINUX_HTTP_RUNTIME_BUILD_IDENTITY=rust dashboard work-status node-provenance-absent');
  console.log('Packaged connector acceptance passed: bearer authentication, strict MCP 2026-07-28 discovery, stateless ChatGPT initialization, adaptive direct/native execution, release/tool versions, guarded write attribution, validation, dashboard history, reconnect persistence, and removed routes verified.');
} finally {
  if (reconnectSession) await closeMcpSession(reconnectSession).catch(() => {});
  if (primarySession && !primarySession.closed) await closeMcpSession(primarySession).catch(() => {});
  if (child && !child.killed) child.kill('SIGKILL');
  if (child) await Promise.race([once(child, 'close'), new Promise(resolve => setTimeout(resolve, 2000))]).catch(() => {});
  fs.rmSync(sandbox, { recursive: true, force: true });
}

// Run in a fresh process rooted at the package. Use the same listener and
// live ID callback as the utility process, without emulating Electron globals.
async function exerciseDesktopListener() {
  const { default: check } = await import('node:assert/strict');
  const { once: event } = await import('node:events');
  const { startHttpServer } = await import(process.argv[3]);
  const { tunnelLocalToken } = await import(process.argv[4]);
  const mode = process.argv[1];
  const token = process.env.REL_AI_MCP_TOKEN;
  if (mode === 'tokenless') {
    check.throws(() => startHttpServer({ host:'192.0.2.1', port:0, allowNoAuth:true }), /only on a loopback bind/);
    check.throws(() => startHttpServer({ host:'127.0.0.1', port:0 }), /TOKEN is required/);
  }
  const ids = ['tunnel_desktop1234'];
  const start = () => startHttpServer({ host:'127.0.0.1', port:0, token, writeProfile:false,
    getTunnelIds:() => ids, allowNoAuth:mode === 'tokenless' });
  if (mode === 'refuse') {
    check.throws(start, {message:'Installed local MCP bearer owner unavailable.'});
    return;
  }
  const server = start();
  try {
    if (!server.listening) await event(server, 'listening');
    const endpoint = 'http://127.0.0.1:' + server.address().port + '/mcp';
    const probe = async (authorization, expected) => {
      const response = await fetch(endpoint, {headers:{ authorization, connection:'close' }});
      check.equal(response.status, expected);
      if (expected === 405) check.equal(response.headers.get('allow'), 'POST');
      await response.arrayBuffer();
    };
    if (mode === 'tokenless') {
      await probe('', 405);
      return;
    }
    const peer = 'Bearer ' + tunnelLocalToken(token, ids[0]);
    await probe('bearer ' + token, 401);
    await probe('Bearer ' + token, 405);
    const { headers, body } = JSON.parse(process.argv[2]);
    for (const authorization of ['Bearer ' + token, peer]) {
      const response = await fetch(endpoint, { method:'POST', headers:{...headers, authorization, connection:'close'}, body });
      check.equal(response.status, 200);
      check.match(await response.text(), /"supportedVersions"/);
    }
    await probe(peer, 405);
    ids.length = 0;
    await probe(peer, 401);
    await probe('Bearer ' + token, 405);
  } finally {
    await new Promise(resolve => server.close(resolve));
    check.equal((await server.waitForShutdown()).clean, true);
  }
}

// Re-enter both packaged HTTP listener paths in a disposable copy. Never
// hide, mutate or replace a file under an installed application.
function verifyLinuxPackagedOwners() {
  const copy = path.join(sandbox, 'owner-refusal');
  for (const part of ['src', 'bin/rel-ai-mcp-http.js', 'bin/relai-native', 'package.json', 'build-provenance.json', 'crates']) {
    fs.cpSync(path.join(resources, part), path.join(copy, part), { recursive:true });
  }
  fs.symlinkSync(path.join(resources, 'node_modules'), path.join(copy, 'node_modules'), 'dir');
  const state = path.join(copy, 'state'), config = path.join(copy, 'config.json');
  fs.writeFileSync(config, JSON.stringify({ version:7, stateDir:state, workspaces:{} }), { flag:'wx', mode:0o600 });
  const options = { cwd:copy, encoding:'utf8', timeout:15_000, killSignal:'SIGKILL',
    env:{ HOME:copy, PATH:process.env.PATH, REL_AI_MCP_CONFIG:config,
      REL_AI_MCP_STATE_DIR:state, REL_AI_MCP_TOKEN:localBearerToken } };
  const discovery = JSON.stringify({ headers:mcpHeaders('server/discover'),
    body:mcpBody({ clientInfo:{name:'packaged-desktop',version:'1.0.0'}, clientCapabilities:{} }, 1, 'server/discover') });
  // Eval has no source file of its own. Pin both imports to the copied package,
  // not the checkout or an implicit module resolution base.
  const copiedRoot = fs.realpathSync.native(copy);
  const stagedModule = relative => {
    const file = path.join(copiedRoot, relative);
    assert.equal(fs.realpathSync.native(file), file);
    assert.deepEqual(fs.readFileSync(file), fs.readFileSync(path.join(resources, relative)));
    return pathToFileURL(file).href;
  };
  const serverUrl = stagedModule('src/httpServer.ts');
  const tunnelUrl = stagedModule('src/mcp/tunnelIdentity.js');
  const desktop = mode => {
    const env = {...options.env};
    if (mode === 'tokenless') delete env.REL_AI_MCP_TOKEN;
    const result = spawnSync(process.execPath, ['--input-type=module', '--eval',
      'await (' + exerciseDesktopListener.toString() + ')();', mode, discovery, serverUrl, tunnelUrl], {...options, env});
    assert.ifError(result.error);
    assert.equal(result.status, 0, 'Packaged desktop listener failed its local bearer or live tunnel checks.');
  };
  desktop('configured');
  desktop('tokenless');
  const refuse = (owner, expected) => {
    const result = spawnSync(process.execPath,
      [path.join(copy, 'bin', 'rel-ai-mcp-http.js'), '--host', '127.0.0.1', '--port', '0', '--no-profile-write'], options);
    assert.ifError(result.error);
    assert.equal(result.status, 1);
    assert.match(result.stderr, expected);
    assert.doesNotMatch(result.stderr, /HTTP server listening/);
    if (owner === linuxBearer) desktop('refuse');
  };
  for (const [owner, expected] of [
    [linuxBearer, /^\[rel-ai-mcp-http\] fatal: Error: Installed local MCP bearer owner unavailable\./m],
    [publicCatalog, /^\[rel-ai-mcp-http\] fatal: Error: Installed public tool catalog unavailable\./m]
  ]) {
    const asset = path.join(copy, owner.artifact.assetPath);
    fs.unlinkSync(asset);
    refuse(owner, expected);
    // A valid WASM custom section preserves behavior but must break the seal.
    const changed = Buffer.concat([owner.bytes, Buffer.from([0, 1, 0])]);
    assert.ok(WebAssembly.validate(changed));
    fs.writeFileSync(asset, changed, { flag:'wx' });
    refuse(owner, expected);
    fs.writeFileSync(asset, owner.bytes);
  }
}

function runGit(...args) {
  const result = spawnSync('git', args, { cwd: workspace, encoding: 'utf8' });
  assert.equal(result.status, 0, `git ${args.join(' ')} failed: ${result.stderr || result.stdout}`);
  return result.stdout;
}

async function dashboard() {
  if (!dashboardCookie) {
    const launch = await freshFetch(`${base}/dashboard?token=${encodeURIComponent(localBearerToken)}`);
    assert.equal(launch.status, 200);
    dashboardCookie = dashboardSessionCookie(launch.headers.get('set-cookie'));
    assert.match(dashboardCookie, /^relai_dashboard_session=/, 'dashboard launch must exchange the local launch token for an HttpOnly session');
  }
  const response = await freshFetch(`${base}/api/dashboard/v10`, {
    headers: { cookie: dashboardCookie }
  });
  assert.equal(response.status, 200);
  const renewedCookie = dashboardSessionCookie(response.headers.get('set-cookie'));
  if (renewedCookie) dashboardCookie = renewedCookie;
  const payload = await response.json();
  assert.equal(payload.ok, true);
  return payload;
}

function dashboardSessionCookie(value) {
  return String(value || '').split(';', 1)[0].trim();
}

async function readResource(session, id, uri) {
  return JSON.parse(await readResourceText(session, id, uri));
}

async function readResourceText(session, id, uri) {
  const response = await mcp(session, id, 'resources/read', { uri });
  const text = response.result?.contents?.[0]?.text;
  assert.equal(typeof text, 'string', `resource ${uri} did not return text`);
  return text;
}

async function freshFetch(input, init = {}) {
  const target = new URL(input);
  const method = String(init.method || 'GET').toUpperCase();
  const headers = new Headers(init.headers || {});
  headers.set('connection', 'close');
  headers.set('accept-encoding', 'identity');
  const body = init.body == null ? null : Buffer.from(String(init.body), 'utf8');
  if (body && !headers.has('content-length')) headers.set('content-length', String(body.length));

  // ECONNREFUSED means the TCP connection was never established, so the server
  // cannot have observed the request. Retrying that one connect failure is safe
  // even for POST tool calls; ambiguous failures such as ECONNRESET are never
  // retried because the request may already have reached the server.
  const retryDelaysMs = [0, 40, 120, 240];
  let lastError = null;
  for (let attempt = 0; attempt < retryDelaysMs.length; attempt += 1) {
    if (retryDelaysMs[attempt] > 0) await new Promise(resolve => setTimeout(resolve, retryDelaysMs[attempt]));
    try {
      return await localHttpRequest(target, method, headers, body);
    } catch (error) {
      lastError = error;
      const code = String(error?.code || '').trim();
      if (code !== 'ECONNREFUSED' || packagedServerExited() || attempt === retryDelaysMs.length - 1) {
        throw localHttpFailure(target, method, error, attempt + 1);
      }
    }
  }
  throw localHttpFailure(target, method, lastError, retryDelaysMs.length);
}

function localHttpRequest(target, method, headers, body) {
  return new Promise((resolve, reject) => {
    const request = http.request(target, {
      method,
      headers: Object.fromEntries(headers.entries()),
      agent: false
    }, response => {
      const chunks = [];
      response.on('data', chunk => chunks.push(chunk));
      response.on('error', reject);
      response.on('end', () => {
        const responseBody = Buffer.concat(chunks);
        const responseHeaders = new Headers();
        for (const [name, value] of Object.entries(response.headers)) {
          if (Array.isArray(value)) {
            for (const item of value) responseHeaders.append(name, item);
          } else if (value != null) {
            responseHeaders.set(name, String(value));
          }
        }
        const status = Number(response.statusCode || 0);
        resolve({
          status,
          ok: status >= 200 && status < 300,
          headers: responseHeaders,
          text: async () => responseBody.toString('utf8'),
          json: async () => JSON.parse(responseBody.toString('utf8'))
        });
      });
    });
    request.on('error', reject);
    if (body) request.write(body);
    request.end();
  });
}

function packagedServerExited() {
  return Boolean(child && (child.exitCode != null || child.signalCode != null));
}

function localHttpFailure(target, method, error, attempts) {
  const code = String(error?.code || '').trim();
  const lifecycle = child
    ? `server pid=${child.pid || 'unknown'} exitCode=${child.exitCode ?? 'running'} signal=${child.signalCode || 'none'} killed=${child.killed === true}`
    : 'server child unavailable';
  const stderrTail = stderr.trim().slice(-4000);
  return new Error(
    `Local HTTP request ${method} ${target.pathname} failed after ${attempts} attempt${attempts === 1 ? '' : 's'}${code ? ` (${code})` : ''}: ${error instanceof Error ? error.message : String(error)}; ${lifecycle}${stderrTail ? `\nPackaged server stderr:\n${stderrTail}` : ''}`,
    { cause: error }
  );
}

async function waitForHealth() {
  const deadline = Date.now() + 30_000;
  while (Date.now() < deadline) {
    if (child?.exitCode != null) {
      throw new Error(`Packaged server exited before becoming healthy (code ${child.exitCode}). stderr:\n${stderr}`);
    }
    if (!base) {
      const listening = stderr.match(/HTTP server listening on http:\/\/127\.0\.0\.1:(\d+)/);
      if (listening) {
        port = Number(listening[1]);
        assert.ok(Number.isInteger(port) && port > 0, `Packaged server reported an invalid listening port: ${listening[1]}`);
        base = `http://127.0.0.1:${port}`;
      }
    }
    if (base) {
      try {
        const response = await freshFetch(`${base}/health`);
        if (response.ok) return;
      } catch {}
    }
    await new Promise(resolve => setTimeout(resolve, 100));
  }
  throw new Error(`Packaged server did not become healthy within 30 seconds. stderr:\n${stderr}`);
}

function mcpHeaders(method, session = null, name = '') {
  return {
    'content-type': 'application/json',
    accept: 'application/json, text/event-stream',
    ...(method ? { 'mcp-protocol-version': mcpProtocolVersion, 'mcp-method': method } : {}),
    ...(name ? { 'mcp-name': name } : {}),
    ...(session?.bearerToken ? { authorization: `Bearer ${session.bearerToken}` } : {})
  };
}

async function initializeMcp(bearerToken, clientVersion) {
  const session = {
    bearerToken,
    clientInfo: { name: 'packaged-chatgpt-acceptance', version: clientVersion },
    clientCapabilities: {},
    discovery: null,
    closed: false
  };
  const response = await freshFetch(`${base}/mcp`, {
    method: 'POST',
    headers: mcpHeaders('server/discover', session),
    body: mcpBody(session, 10, 'server/discover', {})
  });
  if (response.status !== 200) {
    const body = await response.text();
    assert.equal(response.status, 200, `server/discover returned HTTP ${response.status}: ${body}`);
  }
  assert.equal(response.headers.get('mcp-session-id'), null);
  session.discovery = await readMcpResponse(response);
  return session;
}

async function closeMcpSession(session) {
  if (!session || session.closed) return;
  session.closed = true;
}

async function mcp(session, id, method, params) {
  const name = method === 'tools/call'
    ? String(params?.name || '')
    : method === 'resources/read'
      ? String(params?.uri || '')
      : '';
  const response = await freshFetch(`${base}/mcp`, {
    method: 'POST',
    headers: mcpHeaders(method, session, name),
    body: mcpBody(session, id, method, params)
  });
  if (response.status !== 200) {
    const body = await response.text();
    assert.equal(response.status, 200, `${method} returned HTTP ${response.status}: ${body}`);
  }
  return readMcpResponse(response);
}

function mcpBody(session, id, method, params = {}) {
  return JSON.stringify({
    jsonrpc: '2.0',
    id,
    method,
    params: {
      ...params,
      _meta: {
        ...(params?._meta || {}),
        [PROTOCOL_VERSION_META_KEY]: mcpProtocolVersion,
        [CLIENT_INFO_META_KEY]: session.clientInfo,
        [CLIENT_CAPABILITIES_META_KEY]: session.clientCapabilities
      }
    }
  });
}

async function callTool(session, id, name, args) {
  const response = await mcp(session, id, 'tools/call', { name, arguments: args });
  assert.equal(response.result?.isError, false, `${name} failed: ${JSON.stringify(response.result?.structuredContent || response.error)}`);
  return response.result?.structuredContent;
}

async function callToolSettled(session, id, name, args, timeoutMs = 120_000) {
  let result = await callTool(session, id, name, args);
  if (result?.status !== 'running' || !result.operationId) return result;
  const operationId = String(result.operationId);
  const deadline = Date.now() + timeoutMs;
  let attempt = 0;
  let pollAfterMs = Math.max(25, Number(result.pollAfterMs || 50));
  while (Date.now() < deadline) {
    await new Promise(resolve => setTimeout(resolve, Math.min(1000, pollAfterMs)));
    attempt += 1;
    const status = await callTool(session, `${id}-status-${attempt}`, 'relai_work', {
      action: 'status',
      workspace: args.workspace,
      operationId,
      detail: 'compact',
      includeResult: false
    });
    const operation = status?.backgroundOperation;
    if (!operation || String(operation.operationId || '') !== operationId) continue;
    if (operation.status === 'running') {
      pollAfterMs = Math.max(25, Number(operation.pollAfterMs || pollAfterMs));
      continue;
    }
    if (operation.status === 'completed') {
      const retrieved = await callTool(session, `${id}-result`, 'relai_work', {
        action: 'result', workspace: args.workspace, operationId, maxResponseBytes: 524288
      });
      assert.equal(retrieved.backgroundOperation?.operationId, operationId);
      assert.ok(retrieved.backgroundOperation?.result, 'completed package operations must remain retrievable without replaying mutations');
      return retrieved.backgroundOperation.result;
    }
    throw new Error(`${name} background operation ${operationId} ended with status ${operation.status}: ${operation.error || operation.result?.error || 'no result'}`);
  }
  throw new Error(`${name} background operation ${operationId} did not finish within ${timeoutMs}ms.`);
}

async function readMcpResponse(response) {
  const text = await response.text();
  if (!(response.headers.get('content-type') || '').includes('text/event-stream')) return JSON.parse(text);
  const frames = text.split(/\n\n+/).map(frame => frame.trim()).filter(Boolean);
  const data = frames.flatMap(frame => frame.split(/\r?\n/))
    .filter(line => line.startsWith('data:'))
    .map(line => line.slice(5).trim())
    .filter(Boolean);
  assert.ok(data.length, `MCP event stream contained no data frame: ${text}`);
  return JSON.parse(data.at(-1));
}
