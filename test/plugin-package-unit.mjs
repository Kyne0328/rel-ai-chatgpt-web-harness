import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

import { bundledRuntimeDependencies, packPlugin } from '../scripts/pack-plugin.mjs';
import { retiredGitAdmissionPath, withoutLegacyGitAdmission } from '../scripts/node-runtime-utils.mjs';
import { validatePlugin } from '../scripts/validate-plugin.mjs';
import { getMcpToolSchemas } from '../src/tools/schema.js';
import { startMcpClient, structuredContentOf } from './helpers/mcp-client.mjs';
import { installedReadSelection } from './helpers/installed-read-selection.mjs';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const temp = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-plugin-package-'));
const packDir = path.join(temp, 'pack');
const extractDir = path.join(temp, 'extract');
const installDir = path.join(temp, 'installed', 'rel-ai-mcp');
const expectedSkills = ['rel-ai-debugging', 'rel-ai-dev-process', 'rel-ai-investigation', 'rel-ai-planning', 'rel-ai-verification', 'rel-ai-workflow'];
fs.mkdirSync(packDir, { recursive: true });
fs.mkdirSync(extractDir, { recursive: true });

async function waitForValidationResult(client, id, workId, timeoutMs) {
  const deadline = performance.now() + timeoutMs;
  const first = await client.waitFor(id, timeoutMs);
  const started = first.result?.structuredContent;
  if (first.result?.isError !== false || started?.ok !== true || started.status !== 'running'
    || started.validationStatus !== undefined || started.completedUnits !== undefined) return first;

  assert.equal(started.work_id, workId, 'validation receipt must belong to this Work');
  assert.match(started.operationId ?? '', /^fallback_[A-Za-z0-9_-]{20,160}$/);
  for (let poll = 1; ; poll++) {
    const remaining = Math.ceil(deadline - performance.now());
    assert.ok(remaining > 0, 'Validation did not settle in the fixture budget.');
    const resultId = `package-validation-${id}-result-${poll}`;
    client.call(resultId, 'relai_work', {
      action: 'result', work_id: started.work_id, operationId: started.operationId,
      waitMs: Math.min(5000, remaining), maxResponseBytes: 524288
    });
    const reply = await client.waitFor(resultId, remaining);
    const receipt = structuredContentOf(reply).backgroundOperation;
    assert.equal(receipt?.operationId, started.operationId, 'Operation result must belong to this validation.');
    assert.equal(receipt.work_id, started.work_id);
    assert.equal(receipt.tool, 'relai_validate');
    if (receipt.status === 'running') continue;

    // Retained results store the original structuredContent and record MCP
    // isError as completed/failed. Keep the terminal assertions shared.
    assert.ok(['completed', 'failed'].includes(receipt.status), 'Expected a completed or failed validation operation.');
    assert.ok(receipt.result && typeof receipt.result === 'object', 'Expected the retained validation result.');
    return { result: { isError: receipt.status === 'failed', structuredContent: receipt.result } };
  }
}

try {
  const sourceValidation = validatePlugin(root);
  assert.equal(sourceValidation.ok, true);
  assert.deepEqual(sourceValidation.skills, expectedSkills);
  const sourcePackage = JSON.parse(fs.readFileSync(path.join(root, 'package.json'), 'utf8'));
  const sourceLock = JSON.parse(fs.readFileSync(path.join(root, 'package-lock.json'), 'utf8'));
  const selectedManifest = withoutLegacyGitAdmission(sourcePackage, sourceLock);
  assert.equal(selectedManifest.dependencies['simple-git'], undefined);
  assert.equal(selectedManifest.bundleDependencies.includes('simple-git'), false);
  assert.equal(sourcePackage.dependencies['simple-git'], sourceLock.packages[''].dependencies['simple-git']);
  assert.ok(sourcePackage.bundleDependencies.includes('simple-git'));
  for (const name of ['simple-git','@kwsites/file-exists','@kwsites/promise-deferred',
    '@simple-git/args-pathspec','@simple-git/argv-parser']) {
    assert.ok(retiredGitAdmissionPath(`package/node_modules/${name}/package.json`));
    assert.ok(retiredGitAdmissionPath(`node_modules/other/node_modules/${name}/package.json`));
  }
  assert.equal(retiredGitAdmissionPath('package/node_modules/debug/package.json'), false);
  const stockGraph = bundledRuntimeDependencies(root, sourcePackage, sourceLock);
  const selectedGraph = bundledRuntimeDependencies(root, selectedManifest, sourceLock);
  assert.deepEqual([...stockGraph.keys()].filter(name => !selectedGraph.has(name)).sort(),
    ['@kwsites/file-exists','@kwsites/promise-deferred','@simple-git/args-pathspec','@simple-git/argv-parser','simple-git']);
  assert.equal(selectedGraph.get('debug'), stockGraph.get('debug'));
  assert.ok(selectedGraph.has('debug'));
  assert.equal(selectedGraph.get('debug'), sourceLock.packages['node_modules/debug'].version);
  const sharedGitLock = structuredClone(sourceLock);
  sharedGitLock.packages['node_modules/debug'].dependencies['simple-git'] = sourcePackage.dependencies['simple-git'];
  assert.throws(() => withoutLegacyGitAdmission(sourcePackage, sharedGitLock), /another locked package/i);

  const sourceListing = sourcePackage.extensions?.['com.openai']?.interface;
  assert.equal(sourceListing?.developerName, 'Kyne');
  assert.equal(sourceListing?.websiteURL, 'https://kyne0328.github.io/rel-ai-chatgpt-web-harness/');

  const metadata = packPlugin({ rootDir: root, destination: packDir });
  assert.ok(metadata?.filename, 'plugin packer must return artifact metadata');
  assert.ok(Number.isFinite(Number(metadata.size)) && Number(metadata.size) > 0, 'npm pack must report a non-empty compressed artifact');
  assert.ok(Number.isFinite(Number(metadata.unpackedSize)) && Number(metadata.unpackedSize) > 0, 'npm pack must report non-empty unpacked content');
  const artifact = path.join(packDir, metadata.filename);
  assert.ok(fs.existsSync(artifact), 'npm pack artifact must exist');

  const tar = spawnSync('tar', ['-xzf', artifact, '-C', extractDir], { encoding: 'utf8', timeout: 120_000 });
  assert.equal(tar.status, 0, tar.stderr || tar.stdout);
  const builtRoot = path.join(extractDir, 'package');
  const modules = [[metadata.workHistoryWasm, 'bin/relai-native/work-history/project.wasm'],
    [metadata.reviewPresentationWasm, 'bin/relai-native/git-review/project.wasm'],
    [metadata.reviewReplayWasm, 'bin/relai-native/review-replay/project.wasm'],
    [metadata.gitStatusWasm, 'bin/relai-native/git-status/project.wasm'],
    [metadata.diagnosticsPresentationWasm, 'bin/relai-native/diagnostics/project.wasm'],
    [metadata.exactReplaceWasm, 'bin/relai-native/exact-replace/project.wasm'],
    [metadata.readSelectionWasm, 'bin/relai-native/read-selection/project.wasm'],
    [metadata.snapshotWasm, 'bin/relai-native/snapshot/project.wasm'],
    [metadata.processListWasm, 'bin/relai-native/process-list/project.wasm'],
    [metadata.searchRankingWasm, 'bin/relai-native/search-ranking/project.wasm']];
  for (const [receipt, assetPath] of modules) {
    const bytes = fs.readFileSync(path.join(builtRoot, assetPath));
    assert.equal(receipt.assetPath, assetPath);
    assert.equal(receipt.abiVersion, receipt === metadata.diagnosticsPresentationWasm ? 2 : 1);
    assert.equal(bytes.length, receipt.size);
    assert.equal(createHash('sha256').update(bytes).digest('hex'), receipt.sha256);
  }
  const builtValidation = validatePlugin(builtRoot);
  assert.deepEqual(builtValidation.skills, expectedSkills);
  const builtPackage = JSON.parse(fs.readFileSync(path.join(builtRoot, 'package.json'), 'utf8'));
  const lockedGitVersion = sourceLock.packages['node_modules/simple-git'].version;
  assert.equal(builtPackage.dependencies['simple-git'], lockedGitVersion);
  assert.ok(builtPackage.bundleDependencies.includes('simple-git'));
  const bundledGit = JSON.parse(fs.readFileSync(path.join(builtRoot, 'node_modules/simple-git/package.json'), 'utf8'));
  assert.equal(bundledGit.name, 'simple-git');
  assert.equal(bundledGit.version, lockedGitVersion);
  assert.equal(builtPackage.extensions?.['com.openai']?.interface?.developerName, 'Kyne');
  assert.equal(builtPackage.extensions?.['com.openai']?.interface?.websiteURL, 'https://kyne0328.github.io/rel-ai-chatgpt-web-harness/');

  const expected = [
    'skills/PROVENANCE.md',
    ...expectedSkills.flatMap(skill => [`skills/${skill}/SKILL.md`, `skills/${skill}/agents/openai.yaml`]),
    'skills/rel-ai-workflow/references/workflows.md', 'skills/rel-ai-workflow/references/safety.md',
    'src/mcp/localDeveloperMode.js',
    'bin/rel-ai-mcp.js', 'bin/relai-extension.js', 'package.json'
  ];
  const packedFiles = new Set(metadata.files.map(item => item.path.replaceAll('\\', '/')));
  for (const relative of expected) assert.ok(packedFiles.has(relative), `artifact missing ${relative}`);
  for (const dependency of ['@modelcontextprotocol/server', '@opentelemetry/api', '@streamparser/json', 'web-tree-sitter']) {
    assert.ok(
      fs.existsSync(path.join(builtRoot, 'node_modules', dependency, 'package.json')),
      `artifact must bundle runtime dependency ${dependency}`
    );
  }

  fs.mkdirSync(path.dirname(installDir), { recursive: true });
  fs.cpSync(builtRoot, installDir, { recursive: true });
  assert.deepEqual(validatePlugin(installDir).skills, expectedSkills, 'installed package skills must validate');
  const check = spawnSync(process.execPath, ['--check', path.join(installDir, 'bin', 'rel-ai-mcp.js')], { encoding: 'utf8' });
  assert.equal(check.status, 0, check.stderr || check.stdout);

  const project = path.join(temp, 'read-selection-fixtures');
  fs.mkdirSync(project);
  const config = {
    version: 3,
    stateDir: path.join(temp, 'state'),
    workspaces: { repo: { path: root }, acceptance: { path: project } }
  };
  const configPath = path.join(temp, 'config.json');
  fs.writeFileSync(configPath, JSON.stringify(config, null, 2));
  const client = startMcpClient({ root: installDir, configPath, timeoutMs: 30_000 });
  try {
    client.initialize(1);
    const discovery = await client.waitFor(1);
    assert.equal(discovery.result?.capabilities?.tools != null, true, 'installed MCP server must advertise tools');
    client.send(2, 'tools/list');
    const listed = await client.waitFor(2);
    assert.deepEqual(listed.result.tools, getMcpToolSchemas(config), 'source and extracted MCP tools/list must match, including native ChatGPT status metadata');

    // Check the default, helper-free npm distribution, not a source import.
    await installedReadSelection({ project, rpc(id, method, params) {
      client.send(id, method, params);
      return client.waitFor(id);
    } });

    const manifests = { 'pnpm-lock.yaml':'lockfileVersion: "9.0"\n', 'Cargo.toml':'[workspace]\n',
      'go.mod':'module example.invalid/acceptance\n', Makefile:'.PHONY: acceptance\n' };
    for (const [name, body] of Object.entries(manifests)) fs.writeFileSync(path.join(project, name), body);
    client.call(902, 'relai_snapshot', { workspace:'acceptance', includeFiles:true });
    const snapshot = structuredContentOf(await client.waitFor(902));
    assert.deepEqual(snapshot.manifests, Object.keys(manifests));
    assert.deepEqual(snapshot.manifestContents, manifests);
    assert.deepEqual(snapshot.hints, ['Rust project', 'Go project']);

    client.call(3, 'relai_work', { mode: 'normal', action: 'begin', workspace: root, bootstrap: 'none' });
    const started = structuredContentOf(await client.waitFor(3));
    assert.match(started.work_id, /^[0-9a-f-]{36}$/i, 'installed MCP server must start work through relai_work begin');

    client.call(4, 'relai_read', {
      work_id: started.work_id,
      paths: ['package.json'],
      maxBytes: 32768,
      guidanceMode: 'none'
    });
    const read = structuredContentOf(await client.waitFor(4));
    assert.equal(read.items?.[0]?.path, 'package.json', 'installed artifact must execute a low-risk repository read');

    client.call(5, 'relai_validate', {
      action: 'checks',
      work_id: started.work_id,
      check: 'node --check src/mcpServer.js',
      timeoutMs: 30000,
      stopOnFailure: true,
      complete: false
    });
    const validation = structuredContentOf(await waitForValidationResult(client, 5, started.work_id, 45_000));
    assert.equal(validation.ok, true, 'consolidated validation must receive work_id in the extracted artifact');
    assert.equal(validation.validationStatus, 'passed');
    assert.equal(validation.completedUnits, 1);

    const failValidation = 'node -e "process.exit(7)"';
    client.call(42, 'relai_validate', {
      action:'checks',work_id:started.work_id,checks:[failValidation,'node -e "process.exit(0)"'],
      stopOnFailure:true,complete:false
    });
    const failedResponse = await waitForValidationResult(client, 42, started.work_id, 30_000);
    const failedValidation = failedResponse.result?.structuredContent;
    assert.equal(failedResponse.result?.isError, true);
    assert.deepEqual([failedValidation?.ok,failedValidation?.validationStatus,failedValidation?.failedCheck,
      failedValidation?.completedUnits,failedValidation?.totalUnits],[false,'failed',failValidation,1,2]);
    assert.equal(failedValidation.results.length,1);
    assert.equal(failedValidation.results[0].exitCode,7);


    client.call(6, 'relai_process', { action: 'list', work_id: started.work_id });
    const processes = structuredContentOf(await client.waitFor(6));
    assert.equal(processes.ok, true, 'consolidated process listing must receive work_id in the extracted artifact');
    assert.equal(processes.count, 0);

    client.call(7, 'relai_work', { action: 'history', workspace: 'repo', kind: 'tasks', limit: 10 });
    const history = structuredContentOf(await client.waitFor(7));
    assert.equal(history.ok, true);
    assert(history.tasks.some(task => task.work_id === started.work_id && task.workspace === 'repo'),
      'ordinary packaged Work History must return its own persisted Begin');

    client.call(8, 'relai_work', { action: 'cancel', work_id: started.work_id, reason: 'Package runtime parity test completed.' });
    const cancelled = structuredContentOf(await client.waitFor(8));
    assert.equal(cancelled.work_id, started.work_id);
  } finally {
    await client.close();
  }

  fs.rmSync(installDir, { recursive: true, force: true });
  assert.equal(fs.existsSync(installDir), false, 'plugin removal must remove the complete unit');
  console.log(`Package artifact ${path.basename(artifact)} validated, installed, exercised, and removed.`);
} finally {
  fs.rmSync(temp, { recursive: true, force: true });
}
