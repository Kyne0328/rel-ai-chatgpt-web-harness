import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { createHttpMcpSession } from './helpers/http-mcp.mjs';
import { startHttpTestServer, stopHttpTestServer } from './helpers/http-test-server.mjs';

const root = fileURLToPath(new URL('../', import.meta.url));
const temp = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-ordinary-search-ranking-'));
let server;
try {
  const project = path.join(temp, 'project');
  const stateDir = path.join(temp, 'state');
  const configPath = path.join(temp, 'config.json');
  fs.mkdirSync(project);
  fs.mkdirSync(stateDir);
  const files = new Map([
    ['a-dense.js', 'alphaThing\n'.repeat(6)],
    ['b-tie.js', 'alphaThing()\n'],
    ['c-tie.js', 'alphaThing()\n'],
    ['z-alpha-Thing.js', 'alphaThing()\n'],
    ['.env', 'alphaThing private fixture label\n']
  ]);
  for (const [name, body] of files) fs.writeFileSync(path.join(project, name), body);
  const git = spawnSync('git', ['init', '--quiet', project], { encoding: 'utf8' });
  assert.equal(git.status, 0, git.stderr);
  fs.writeFileSync(configPath, JSON.stringify({
    version: 7, stateDir, auditLogPath: path.join(stateDir, 'audit.jsonl'),
    telemetry: { diagnosticsEnabled: false, usageReportingEnabled: false, endpoint: '' },
    workspaces: { ranking: { path: project } }
  }), { mode: 0o600 });
  const token = 'isolated-ordinary-search-fixture-token';
  server = await startHttpTestServer({
    root, configPath, token, stateDir,
    env: { HOME: temp, USERPROFILE: temp, REL_AI_MCP_ISOLATED: '1', REL_AI_OTEL_SAMPLE_RATIO: '0' }
  });
  const client = await createHttpMcpSession(server.base, { token });
  const { body } = await client.request('tools/call', {
    name: 'relai_search', arguments: { workspace: 'ranking', pattern: 'alphaThing', fixed: true }
  });
  assert.equal(body.result?.isError, false, JSON.stringify(body));
  const result = body.result.structuredContent;
  assert.equal(result.effectiveMode, 'context');
  assert.equal(result.autoTier, 'focused');
  assert.deepEqual(result.files.map(file => file.path), [
    'z-alpha-Thing.js', 'a-dense.js', 'b-tie.js', 'c-tie.js'
  ], 'default HTTP Search must nominate the exact path first, then density, then original tie order');
  assert.equal(result.matchCount, 9);
  assert.equal(result.matches[0].path, 'a-dense.js', 'ordinary lexical hit order must not change');
  assert.doesNotMatch(JSON.stringify(body), /private fixture label/);
  for (const [name, contents] of files) assert.equal(fs.readFileSync(path.join(project, name), 'utf8'), contents);

  // Test a missing packaged module in a disposable, disconnected adapter copy.
  // No build or source path is changed even if this gate runs in parallel.
  const missing = path.join(temp, 'without-projection');
  const bridge = path.join(missing, 'src', 'bridge');
  fs.mkdirSync(bridge, { recursive: true });
  fs.writeFileSync(path.join(missing, 'package.json'), '{"type":"module"}\n');
  for (const name of ['searchPlanner.js', 'searchRankingProjection.js', 'packagedProjection.js']) {
    fs.copyFileSync(path.join(root, 'src', 'bridge', name), path.join(bridge, name));
  }
  const workflow = path.join(missing, 'src', 'workflow');
  fs.mkdirSync(workflow, { recursive: true });
  fs.copyFileSync(path.join(root, 'src', 'workflow', 'searchEvidence.js'), path.join(workflow, 'searchEvidence.js'));
  const { rankMatchGroups } = await import(pathToFileURL(path.join(bridge, 'searchPlanner.js')).href);
  assert.throws(() => rankMatchGroups([{ path: 'safe.js', matches: [{ line: 1 }] }], 'alphaThing'),
    /Search result ranking is unavailable/, 'a missing Rust module must not fall back to a JS ranking decision');

  console.log('Ordinary bearer-authenticated HTTP Search uses the packaged Rust file ranking.');
} finally {
  await stopHttpTestServer(server?.child);
  fs.rmSync(temp, { recursive: true, force: true });
}
