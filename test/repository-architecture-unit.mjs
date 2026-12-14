import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

import { repositoryIntelligence } from '../src/repository/intelligence/service.js';
import { validateToolOutput } from '../src/tools/outputValidation.js';
import { buildToolManifest } from '../src/mcp/toolManifest.js';
import { TOOL_SURFACE_VERSION, getCatalogAction, getCatalogToolDefinition } from '../src/tools/actionCatalog.js';

const releaseManifest = JSON.parse(fs.readFileSync(new URL('../release-manifest.json', import.meta.url), 'utf8'));
assert.equal(TOOL_SURFACE_VERSION, releaseManifest.toolSurfaceVersion, 'architecture tests must follow the canonical release tool-surface version');
assert.equal(buildToolManifest({}).version, releaseManifest.manifestHash,
  'release-manifest.json must be regenerated whenever the public MCP schema or surface metadata changes');
const inspectDefinition = getCatalogToolDefinition('relai_inspect');
assert.ok(inspectDefinition.inputSchema.properties.action.enum.includes('architecture'));
const architectureAction = getCatalogAction('relai_inspect', { action: 'architecture' });
assert.ok(architectureAction);
assert.ok(architectureAction.fields.includes('maxResults'));
assert.ok(architectureAction.fields.includes('maxFiles'));

const root = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-architecture-'));
const stateDir = path.join(root, '.state');
const workspaceRoot = path.join(root, 'workspace');
fs.mkdirSync(path.join(workspaceRoot, 'src'), { recursive: true });
fs.mkdirSync(path.join(workspaceRoot, 'electron'), { recursive: true });
fs.mkdirSync(path.join(workspaceRoot, 'test'), { recursive: true });
fs.mkdirSync(path.join(workspaceRoot, 'packages', 'a'), { recursive: true });
fs.mkdirSync(path.join(workspaceRoot, 'packages', 'b'), { recursive: true });

fs.writeFileSync(path.join(workspaceRoot, 'src', 'core.js'), `
export function coreValue() { return 1; }
`);
fs.writeFileSync(path.join(workspaceRoot, 'src', 'service.js'), `
import { coreValue } from './core.js';
export function serviceValue() { return coreValue(); }
`);
fs.writeFileSync(path.join(workspaceRoot, 'src', 'routes.js'), `
import { serviceValue } from './service.js';
export function getStatus() { return serviceValue(); }
router.get('/status', getStatus);
`);
fs.writeFileSync(path.join(workspaceRoot, 'electron', 'main.js'), `
import { serviceValue } from '../src/service.js';
export function main() { return serviceValue(); }
main();
`);
fs.writeFileSync(path.join(workspaceRoot, 'test', 'service.test.js'), `
import { serviceValue } from '../src/service.js';
serviceValue();
`);
fs.writeFileSync(path.join(workspaceRoot, 'packages', 'a', 'index.js'), `
import { packageB } from '../b/index.js';
export function packageA() { return packageB(); }
`);
fs.writeFileSync(path.join(workspaceRoot, 'packages', 'b', 'index.js'), `
import { packageA } from '../a/index.js';
export function packageB() { return packageA; }
`);

const workspace = { alias: 'architecture-test', path: workspaceRoot, context: {}, testCommands: {}, commands: {} };
const config = { stateDir };

try {
  const result = await repositoryIntelligence.codeInspect(workspace, config, { action: 'architecture', maxResults: 20 });
  assert.equal(result.ok, true);
  assert.equal(result.action, 'architecture');
  assert.equal(result.architecture.strategy, 'bounded-file-graph');
  assert.ok(result.modules.some(item => item.name === 'src'));
  assert.ok(result.modules.some(item => item.name === 'electron'));
  assert.ok(result.entryPoints.some(item => item.path === 'electron/main.js'));
  assert.ok(result.entryPoints.some(item => item.path === 'src/routes.js' && item.reasons.includes('routes:1')));
  assert.ok(result.hotspots.some(item => item.path === 'src/service.js'));
  assert.ok(result.layers.some(item => item.depth === 0 && item.modules.includes('src')));
  assert.ok(result.communities.length >= 1);
  assert.ok(result.relationshipTypes.IMPORTS >= 4);
  assert.ok(result.relationshipTypes.HANDLES >= 1);
  assert.ok(result.cycles.some(item => item.modules.includes('packages/a') && item.modules.includes('packages/b')),
    'cyclic module dependencies must be reported as one strongly connected component instead of fake dependency depth');

  const direct = await repositoryIntelligence.architecture(workspace, config, { maxResults: 10 });
  assert.equal(direct.action, 'architecture');
  assert.equal(direct.architecture.strategy, 'bounded-file-graph');

  const composed = await repositoryIntelligence.codeInspect(workspace, config, { action: 'architecture', maxResults: 10 });
  assert.equal(Object.hasOwn(composed, 'languageServers'), false, 'architecture must not inject diagnostics-only language-server state');
  await assert.doesNotReject(() => validateToolOutput({}, 'relai_inspect', {
    action: 'architecture', work_id: 'architecture-output-contract'
  }, { ...composed, work_id: 'architecture-output-contract' }),
  'the composed architecture response must satisfy the public tool output schema');

  const auditScope = {maxResults:10,action:'audit'};
  const audit = (refresh,ws=workspace) => repositoryIntelligence.codeInspect(ws,config,
    {...auditScope,refresh},{watch:false});
  const fresh = await audit(true);
  const cached = await audit(false);
  assert.equal(cached.architecture.strategy,'audit-fast');
  assert.equal(cached.index.cacheHit,true);
  assert.equal(cached.index.generation,fresh.index.generation);
  assert.equal(cached.readiness.diagnosticsExecuted,false);
  assert(!Object.hasOwn(cached.readiness,'languageServers'));
  assert.deepEqual(cached.summary,fresh.summary);
  fs.appendFileSync(path.join(workspaceRoot,'src','core.js'),'\nexport const changed = true;\n');
  repositoryIntelligence.noteMutation(workspace,config,['src/core.js']);
  const dirty = await audit(false);
  assert.deepEqual([dirty.index.generation,dirty.architecture.stale,dirty.architecture.backgroundRefresh],
    [fresh.index.generation,true,true]);
  const updated = await audit(true);
  assert(updated.index.generation > dirty.index.generation);
  assert.equal(updated.architecture.stale,false);
  const other = path.join(root,'other');
  fs.mkdirSync(other,{mode:0o700});
  fs.writeFileSync(path.join(other,'index.js'),'export const second = 1;\n');
  fs.writeFileSync(path.join(other,'Makefile'),'Doctor:\n');
  const multiple = await audit(true,{...workspace,sourcePaths:[workspaceRoot,other]});
  assert.equal(multiple.architecture.strategy,'multi-source-audit-fast');
  assert.deepEqual(multiple.architecture.sources.map(row => row.strategy),['audit-fast','audit-fast']);
  assert(!Object.hasOwn(multiple.architecture,'stale'));
  assert(!multiple.readiness.diagnosticCommands.some(row => row.key === 'make:Doctor'));
  await validateToolOutput({},'relai_inspect',auditScope,multiple);
  const observed = await repositoryIntelligence.auditFacts(workspace,config,{maxResults:10,refresh:false},{watch:false});
  assert.equal(observed.length,1);
  assert.equal(observed[0].result.index.cacheHit,true);
  assert(observed[0].result.graph.files.length && Array.isArray(observed[0].result.readiness.commands));
  for (const key of ['summary','entryPoints','architecture','next','intelligence']) {
    assert(!Object.hasOwn(observed[0].result,key));
  }
} finally {
  await repositoryIntelligence.shutdown();
  fs.rmSync(root, { recursive: true, force: true });
}

console.log('Repository architecture action, bounded graph analysis, and tool-surface schema tests passed.');
