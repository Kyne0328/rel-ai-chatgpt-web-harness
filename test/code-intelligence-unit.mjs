import assert from 'node:assert/strict';
import { ChildProcess } from 'node:child_process';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import { mock } from 'node:test';
import os from 'node:os';
import path from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';

import { relaiCodeInspect, isTestPath } from "../src/bridge/codeIntelligence.js";
import { planEdit } from '../src/executionPlanner.js';
import { repositoryIntelligence } from '../src/repository/intelligence/service.js';
import { rebuildZoektIndex } from '../src/repository/intelligence/zoekt.js';

const root = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-code-intel-'));
const workspace = {
  alias: 'fixture',
  path: root,
  testCommands: { test: 'npm test', typecheck: 'npm run typecheck' },
  context: {}
};

function write(relativePath, content) {
  const target = path.join(root, relativePath);
  fs.mkdirSync(path.dirname(target), { recursive: true });
  fs.writeFileSync(target, content, 'utf8');
}

// An absent optional Linux package binary is not an Inspect subprocess.
// Only the implicit ENOENT is skipped. Explicit preferences, healthy defaults
// and an already-current index keep the normal process and cache semantics.
async function checkOptionalIndex() {
  const cwd = process.cwd(), override = process.env.REL_AI_ZOEKT_INDEX;
  const project = fs.mkdtempSync(path.join(root, 'optional-'));
  const binary = path.join(project, 'vendor', 'zoekt', 'linux', 'zoekt-index');
  const database = path.join(project, 'state', 'index.sqlite');
  const build = (fingerprint, settings = {}) => rebuildZoektIndex({path:project}, database, settings, {fingerprint}, []);
  const spawn = mock.method(ChildProcess.prototype, 'spawn');
  const attempted = () => spawn.mock.calls.filter(call => call.arguments[0].file === binary).length;
  try {
    process.chdir(project);
    delete process.env.REL_AI_ZOEKT_INDEX;
    const unavailable = {available:false, current:false, reason:'spawn ' + binary + ' ENOENT'};
    assert.deepEqual(await build('implicit-missing'), unavailable);
    assert.equal(attempted(), 0);
    assert.deepEqual(await build('configured-missing', {zoektIndexExecutable:binary}), unavailable);
    assert.equal(attempted(), 1);
    process.env.REL_AI_ZOEKT_INDEX = binary;
    assert.deepEqual(await build('environment-missing'), unavailable);
    assert.equal(attempted(), 2);
    delete process.env.REL_AI_ZOEKT_INDEX;
    fs.mkdirSync(path.dirname(binary), {recursive:true});
    fs.writeFileSync(binary, '#!/bin/sh\nexit 0\n', {mode:0o700, flag:'wx'});
    const healthy = await build('present');
    assert.equal(healthy.current, true);
    assert.equal(attempted(), 3);
    const explicit = await build('configured-present', {zoektIndexExecutable:binary});
    assert.equal(explicit.current, true);
    assert.equal(attempted(), 4);
    fs.chmodSync(binary, 0o600);
    assert.equal((await build('denied')).available, false);
    assert.equal(attempted(), 5);
    fs.unlinkSync(binary);
    assert.deepEqual(await build('configured-present'), explicit);
    assert.equal(attempted(), 5);
  } finally {
    spawn.mock.restore();
    process.chdir(cwd);
    if (override === undefined) delete process.env.REL_AI_ZOEKT_INDEX;
    else process.env.REL_AI_ZOEKT_INDEX = override;
    fs.rmSync(project, {recursive:true, force:true});
  }
}

try {
  if (process.platform === 'linux') await checkOptionalIndex();
  write('package.json', JSON.stringify({
    scripts: {
      test: 'node test/math.test.js',
      typecheck: 'tsc --noEmit',
      lint: 'eslint src test'
    }
  }, null, 2));
  write('src/math.js', "export function add(left, right) {\n  return left + right;\n}\n");
  write('src/service.js', "const { add } = require('./math');\nfunction total(values) {\n  return values.reduce((sum, value) => add(sum, value), 0);\n}\nmodule.exports = { total };\n");
  write('src/index.js', "const { total } = require('./service');\nconsole.log(total([1, 2]));\n");
  write('test/math.test.js', "const { add } = require('../src/math');\nif (add(1, 2) !== 3) process.exit(1);\n");
  write('test/check.mjs', "import { add } from '../src/math.js';\nif (add(2, 3) !== 5) process.exit(1);\n");
  write('src/unrelated.js', 'export const label = \'unrelated\';\n');
  write('src/structural.js', "export function greet(name) {\n  return `hello ${name}`;\n}\n");


  const unicodeEdits = [
    { action: 'replace', symbol: 'unicodeReplace' },
    { action: 'insert_before', symbol: 'unicodeBefore' },
    { action: 'insert_after', symbol: 'unicodeAfter' }
  ].map(({ action, symbol }) => {
    const file = `src/${symbol}.js`;
    const prefix = '// preceding π😀\r\n/* café 😀 */ export ';
    const original = action === 'insert_after'
      ? `function ${symbol}() {\r\n  return '漢字 😀'; }`
      : `function ${symbol}() { return '漢字 😀'; }`;
    const suffix = ' /* untouched 漢字 */\r\n';
    const content = action === 'replace'
      ? `function ${symbol}() { return 'updated'; }`
      : '// inserted 🦊';
    write(file, prefix + original + suffix);
    return { action, symbol, file, prefix, original, suffix, content };
  });

  assert.equal(isTestPath('test/math.test.js'), true);
  assert.equal(isTestPath('test/check.mjs'), true);
  assert.equal(isTestPath('src/math.js'), false);

  const symbol = await relaiCodeInspect(workspace, {}, { action: 'symbol', symbol: 'add' });
  assert.equal(symbol.ok, true);
  assert.equal(symbol.intelligence.primary, 'relai-native');
  assert.equal(symbol.index.mode, 'persistent-tree-sitter-sqlite');
  assert.equal(symbol.index.freshness, 'current');
  assert.equal(symbol.index.cacheHit, false);
  assert.equal(symbol.definitionCount, 1);
  assert.equal(symbol.definitions[0].path, 'src/math.js');
  assert.ok(symbol.referenceCount >= 2);
  assert.ok(symbol.callCount >= 2);
  assert.match(symbol.definitions[0].sourceSha256 || '', /^[a-f0-9]{64}$/);

  const structuralSymbol = await relaiCodeInspect(workspace, {}, { action: 'symbol', symbol: 'greet' });
  assert.equal(structuralSymbol.definitionCount, 1);
  assert.equal(structuralSymbol.definitions[0].provider, 'tree-sitter');
  const structuralEdit = await planEdit(workspace, {}, {
    symbolEdit: {
      action: 'replace',
      symbol: 'greet',
      path: 'src/structural.js',
      content: "function greet(name) {\n  return `hi ${name}`;\n}"
    }
  });
  assert.equal(structuralEdit.ok, true);
  assert.equal(structuralEdit.plannerPath, 'symbol');
  assert.equal(structuralEdit.semanticTarget.action, 'replace');
  assert.equal(structuralEdit.semanticTarget.path, 'src/structural.js');
  assert.match(fs.readFileSync(path.join(root, 'src', 'structural.js'), 'utf8'), /return `hi \$\{name\}`/);


  for (const fixture of unicodeEdits) {
    const edited = await planEdit(workspace, {}, {
      symbolEdit: { action: fixture.action, symbol: fixture.symbol, path: fixture.file, content: fixture.content }
    });
    assert.equal(edited.ok, true);
    const replacement = fixture.action === 'replace' ? fixture.content
      : fixture.action === 'insert_before' ? fixture.content + '\r\n' + fixture.original
        : fixture.original + '\r\n' + fixture.content;
    assert.equal(fs.readFileSync(path.join(root, fixture.file), 'utf8'), fixture.prefix + replacement + fixture.suffix,
      `${fixture.action} must preserve UTF-8 text around UTF-16 symbol columns, including CRLF and non-BMP characters`);
  }

  const references = await relaiCodeInspect(workspace, {}, { action: 'references', symbol: 'add' });
  assert.equal(references.index.cacheHit, false, 'structural edits must invalidate the repository index before the next query');
  assert.equal(references.intelligence.primary, 'relai-native', 'symbol references are graph-owned and must not start an overlapping LSP resolution');
  assert.ok(references.items.some(item => item.path === 'src/service.js' && item.classification === 'call'));
  assert.ok(references.items.some(item => item.path === 'test/math.test.js' && item.test === true));
  assert.ok(references.items.some(item => item.path === 'test/check.mjs' && item.test === true));

  const impact = await relaiCodeInspect(workspace, {}, { action: 'impact', symbol: 'add', maxDepth: 3 });
  assert.deepEqual(impact.seeds, ['src/math.js']);
  assert.equal(impact.intelligence.primary, 'relai-native', 'impact analysis is graph-owned');
  assert.ok(impact.impactedPaths.some(item => item.path === 'src/service.js' && item.reason === 'imports:src/math.js'));
  assert.ok(impact.impactedPaths.some(item => item.path === 'src/index.js' && item.depth === 2));
  assert.ok(impact.affectedTests.includes('test/math.test.js'));
  assert.ok(impact.affectedTests.includes('test/check.mjs'));
  assert.ok(impact.calls.some(item => item.path === 'src/service.js'));

  const pathImpact = await relaiCodeInspect(workspace, {}, { action: 'impact', paths: ['src/service.js'], maxDepth: 2 });
  assert.deepEqual(pathImpact.seeds, ['src/service.js']);
  assert.ok(pathImpact.impactedPaths.some(item => item.path === 'src/index.js' && item.depth === 1));
  assert.equal(Object.hasOwn(pathImpact, 'symbol'), false);

  // Validation is not a public Inspect caller. Its two private graph
  // observations must survive the removal of the selected public renderer.
  const validation = await repositoryIntelligence.validationImpact(workspace, {}, ['src/math.js'], {watch:false});
  assert.deepEqual(validation.affectedTests, impact.affectedTests);
  assert.deepEqual(validation.impactedPaths, impact.impactedPaths);
  for (const key of ['calls','seeds','definitions','references','next','intelligence']) assert(!Object.hasOwn(validation,key));
  const pages = await repositoryIntelligence.impactFacts(workspace, {}, {symbol:'add',maxDepth:3}, {watch:false});
  assert.deepEqual(pages.map(page => page.source),[1]);
  assert.deepEqual(pages[0].result.impactedPaths,impact.impactedPaths);
  assert(!Object.hasOwn(pages[0].result,'calls') && !Object.hasOwn(pages[0].result,'next'));

  const related = await relaiCodeInspect(workspace, {}, { action: 'related', query: 'math add' });
  assert.equal(related.strategy, 'fts5-tree-sitter-graph');
  assert.equal(related.semanticEmbeddings, false);
  assert.equal(related.files[0].path, 'src/math.js');

  const diagnostics = await relaiCodeInspect(workspace, {}, { action: 'diagnostics' });
  assert.equal(diagnostics.diagnosticsExecuted, false);
  assert.ok(diagnostics.languages.javascript >= 4);
  assert.ok(diagnostics.diagnosticCommands.some(item => item.key === 'npm:typecheck'));
  assert.ok(diagnostics.diagnosticCommands.some(item => item.key === 'npm:lint'));
  assert.ok(diagnostics.validationCommands.standard.length > 0);

  const previousFingerprint = diagnostics.index.fingerprint;
  assert.equal(repositoryIntelligence.status(workspace, {}).dirty, false);
  const updatedMath = "export function add(left, right) {\n  return Number(left) + Number(right);\n}\n";
  write('src/math.js', updatedMath);
  const future = new Date(Date.now() + 2000);
  fs.utimesSync(path.join(root, 'src/math.js'), future, future);
  // A direct write is external to the service. Wait for its watcher to mark
  // the previously clean index dirty; a synchronous write cannot acknowledge it.
  const deadline = performance.now() + 5000;
  while (!repositoryIntelligence.status(workspace, {}).dirty && performance.now() < deadline) {
    await delay(5);
  }
  assert.equal(repositoryIntelligence.status(workspace, {}).dirty, true,
    'the external src/math.js write must invalidate the index');
  const refreshed = await relaiCodeInspect(workspace, {}, { action: 'symbol', symbol: 'add' });
  assert.equal(refreshed.index.cacheHit, false);
  assert.notEqual(refreshed.index.fingerprint, previousFingerprint);
  assert.equal(refreshed.definitions[0].sourceSha256, createHash('sha256').update(updatedMath).digest('hex'));

  console.log('Code intelligence symbol, relationship, diagnostics, and freshness tests passed.');
} finally {
  await repositoryIntelligence.shutdown().catch(() => {});
  fs.rmSync(root, { recursive: true, force: true, maxRetries: 5, retryDelay: 100 });
}
