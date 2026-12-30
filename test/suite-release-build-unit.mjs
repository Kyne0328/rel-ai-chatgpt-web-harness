// Consolidated release build coverage.
// Pure and self-contained checks share one process; tests requiring process/global isolation remain standalone.
// Add related regression checks here instead of creating another one-off test file.

// Recursive Electron runtime parity, including declared vendor additions.
async function case_packaged_runtime_parity_unit() {
  const { default: assert } = await import('node:assert/strict');
  const { default: fs } = await import('node:fs');
  const { default: os } = await import('node:os');
  const { default: path } = await import('node:path');
  const { fileURLToPath } = await import('node:url');
  const { assertRuntimeResourceMappings, assertPackagedRuntimeParity } = await import('../scripts/packaged-runtime-parity.mjs');
  const temp = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-runtime-parity-'));
  const sourceRoot = path.join(temp, 'source');
  const resourcesRoot = path.join(temp, 'resources');
  const rootPackage = { files: ['src/', 'bin/', 'public/', 'skills/', 'examples/', 'types/', 'vendor/tree-sitter/'] };
  const electronPackage = { build: {
    extraResources: ['src', 'bin', 'public', 'skills'].map(relative => ({ from: `../${relative}`, to: relative, filter: ['**/*'] })),
    win: { extraResources: [
      { from: '../vendor/tunnel-client', to: 'bin/tunnel-client', filter: ['manifest.json', 'win32/**'] },
      { from: '../vendor/zoekt', to: 'bin/zoekt', filter: ['manifest.json', 'LICENSE', 'win32/**'] }
    ] }
  } };
  electronPackage.build.extraResources.push({ from: '../vendor/tree-sitter', to: 'vendor/tree-sitter', filter: ['manifest.json', '**/*.wasm'] });
  const files = {
    'src/nested/token.mjs': 'export const color = 1;\n',
    'src/nested/theme.css': 'body { color: red; }\n',
    'src/nested/package.json': '{"type":"module"}\n',
    'src/README.md': 'runtime notes\n',
    'src/nested/.runtime-config': 'hidden runtime fixture\n',
    'bin/entry.js': 'entry\n',
    'public/nested/asset.css': 'asset\n',
    'skills/nested/SKILL.md': 'skill\n',
    'examples/sample.js': 'example\n',
    'types/index.d.ts': 'types\n',
    'vendor/tunnel-client/manifest.json': '{"version":"fixture"}\n',
    'vendor/tunnel-client/win32/tunnel-client.exe': 'tunnel\n',
    'vendor/tunnel-client/linux/tunnel-client': 'other-platform\n',
    'vendor/zoekt/manifest.json': '{"version":"fixture"}\n',
    'vendor/zoekt/LICENSE': 'license\n',
    'vendor/zoekt/win32/zoekt.exe': 'search\n',
    'vendor/zoekt/win32/zoekt-index.exe': 'index\n',
    'vendor/tree-sitter/manifest.json': '{"grammars":{"fixture":{"file":"nested/grammar.wasm"}}}\n',
    'vendor/tree-sitter/nested/grammar.wasm': 'wasm-bytes\n',
    'vendor/tree-sitter/README.md': 'unselected source note\n'
  };
  const write = (base, relative, content) => {
    const file = path.join(base, relative);
    fs.mkdirSync(path.dirname(file), { recursive: true });
    fs.writeFileSync(file, content);
  };
  const options = { sourceRoot, resourcesRoot, rootPackage, electronPackage, platform: 'win32' };
  const verify = () => assertPackagedRuntimeParity(options);
  try {
    for (const [relative, content] of Object.entries(files)) write(sourceRoot, relative, content);
    for (const relative of ['src', 'bin', 'public', 'skills']) {
      fs.cpSync(path.join(sourceRoot, relative), path.join(resourcesRoot, relative), { recursive: true });
    }
    for (const name of ['tunnel-client', 'zoekt']) {
      for (const relative of ['manifest.json', ...(name === 'zoekt' ? ['LICENSE'] : []), 'win32']) {
        fs.cpSync(path.join(sourceRoot, 'vendor', name, relative), path.join(resourcesRoot, 'bin', name, relative), { recursive: true });
      }
    }
    for (const relative of ['manifest.json', 'nested/grammar.wasm']) {
      write(resourcesRoot, `vendor/tree-sitter/${relative}`, files[`vendor/tree-sitter/${relative}`]);
    }
    assert.deepEqual(verify(), [
      { root: 'src', files: 5 }, { root: 'bin', files: 7 }, { root: 'public', files: 1 }, { root: 'skills', files: 1 },
      { root: 'vendor/tree-sitter', files: 2 }
    ]);
    for (const relative of ['src/nested/token.mjs', 'src/nested/theme.css', 'src/nested/package.json']) {
      fs.rmSync(path.join(resourcesRoot, relative));
      assert.throws(verify, /Packaged runtime file set differs: src/, `Missing nested ${relative} must fail.`);
      write(resourcesRoot, relative, files[relative]);
    }
    write(resourcesRoot, 'src/nested/token.mjs', files['src/nested/token.mjs'].replace('1', '2'));
    assert.throws(verify, /SHA-256 differs: src\/nested\/token.mjs/, 'Same-size byte changes must fail.');
    write(resourcesRoot, 'src/nested/token.mjs', files['src/nested/token.mjs']);
    for (const relative of ['src/nested/unexpected.txt', 'bin/unexpected.exe', 'bin/tunnel-client/win32/unexpected.exe', 'bin/tunnel-client/linux/tunnel-client']) {
      write(resourcesRoot, relative, 'unexpected\n');
      assert.throws(verify, /Packaged runtime file set differs/, `Unexpected ${relative} must fail.`);
      fs.rmSync(path.join(resourcesRoot, relative));
    }
    const vendorFile = 'bin/zoekt/win32/zoekt.exe';
    write(resourcesRoot, vendorFile, 'Search\n');
    assert.throws(verify, /SHA-256 differs: bin\/zoekt\/win32\/zoekt.exe/, 'Vendor additions are hashed, not ignored.');
    write(resourcesRoot, vendorFile, files['vendor/zoekt/win32/zoekt.exe']);
    fs.rmSync(path.join(resourcesRoot, 'bin/tunnel-client/manifest.json'));
    assert.throws(verify, /Packaged runtime file set differs: bin/);
    write(resourcesRoot, 'bin/tunnel-client/manifest.json', files['vendor/tunnel-client/manifest.json']);
    for (const relative of ['vendor/tree-sitter/manifest.json', 'vendor/tree-sitter/nested/grammar.wasm']) {
      write(resourcesRoot, relative, files[relative].toUpperCase());
      assert.throws(verify, /SHA-256 differs: vendor\/tree-sitter/);
      write(resourcesRoot, relative, files[relative]);
    }
    write(resourcesRoot, 'vendor/tree-sitter/README.md', files['vendor/tree-sitter/README.md']);
    assert.throws(verify, /Packaged runtime file set differs: vendor\/tree-sitter/);
    fs.rmSync(path.join(resourcesRoot, 'vendor/tree-sitter/README.md'));
    rootPackage.files.push('new-runtime/');
    write(sourceRoot, 'new-runtime/nested/runtime.json', '{}\n');
    assert.throws(verify, /Declared runtime root needs exactly one Electron mapping: new-runtime/);
    electronPackage.build.extraResources.push({ from: '../new-runtime', to: 'new-runtime', filter: ['**/*'] });
    fs.cpSync(path.join(sourceRoot, 'new-runtime'), path.join(resourcesRoot, 'new-runtime'), { recursive: true });
    assert.equal(verify().at(-1).root, 'new-runtime');
    rootPackage.files[rootPackage.files.length - 1] = 'new-runtime';
    assert.equal(verify().at(-1).root, 'new-runtime', 'Directory declarations without a trailing slash are guarded too.');
    const srcResource = electronPackage.build.extraResources[0];
    srcResource.filter = ['**/*.js', '**/*.ts', '**/*.html', '**/*.ps1'];
    assert.throws(verify, /complete-tree contract: src/, 'The former extension allowlist must be rejected.');
    srcResource.filter = ['**/*'];
    const vendorResource = electronPackage.build.win.extraResources[0];
    vendorResource.filter.push('linux/**');
    assert.throws(verify, /Unexpected vendor packaging filter: tunnel-client/);
    vendorResource.filter.pop();
    electronPackage.build.extraResources.push({ from: '../other', to: 'bin/other', filter: ['**/*'] });
    assert.throws(verify, /Unreviewed resource overlaps runtime root bin/);
    electronPackage.build.extraResources.pop();
    electronPackage.build.extraResources.push({ from: '../examples', to: 'examples', filter: ['**/*'] });
    assert.throws(verify, /Non-Electron package root must stay explicitly excluded: examples/);
    electronPackage.build.extraResources.pop();
    rootPackage.files.push('../escape/');
    assert.throws(verify, /literal contained path/);
    rootPackage.files.pop();
    srcResource.to = 'src/../src';
    assert.throws(verify, /literal contained path/);
    srcResource.to = 'src';
    const outside = path.join(temp, 'outside');
    fs.mkdirSync(outside);
    for (const base of [sourceRoot, resourcesRoot]) {
      const link = path.join(base, 'src', 'escape');
      fs.symlinkSync(outside, link, process.platform === 'win32' ? 'junction' : 'dir');
      assert.throws(verify, /must not contain symbolic links/);
      fs.unlinkSync(link);
    }
    for (const key of ['sourceRoot', 'resourcesRoot']) {
      const alias = path.join(temp, `${key}-alias`);
      fs.symlinkSync(options[key], alias, process.platform === 'win32' ? 'junction' : 'dir');
      assert.throws(() => assertPackagedRuntimeParity({ ...options, [key]: alias }), /Runtime root must be a real directory/);
      fs.unlinkSync(alias);
    }
    verify();
    const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
    for (const platform of ['win32', 'linux', 'darwin']) {
      assertRuntimeResourceMappings({
        sourceRoot: root,
        rootPackage: JSON.parse(fs.readFileSync(path.join(root, 'package.json'), 'utf8')),
        electronPackage: JSON.parse(fs.readFileSync(path.join(root, 'electron/package.json'), 'utf8')),
        platform
      });
    }
    console.log('Packaged runtime exact-tree, SHA-256, vendor, containment, and mapping regression tests passed.');
  } finally {
    fs.rmSync(temp, { recursive: true, force: true });
  }
}
await case_packaged_runtime_parity_unit();

// Formerly app-metadata-unit.mjs
async function case_app_metadata_unit() {
  const __m0 = await import("node:assert/strict");
    const assert = __m0.default;
  
    const __m1 = await import("node:fs");
    const fs = __m1.default;
  
    const __m2 = await import("node:path");
    const path = __m2.default;
  
    const __m3 = await import("node:url");
    const { fileURLToPath } = __m3;
  
  const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
    const __m4 = await import("../src/appMetadata.js");
    const { getApplicationMetadata } = __m4;
  
  const rootPackage = JSON.parse(fs.readFileSync(path.join(root, 'package.json'), 'utf8'));
  const electronPackage = JSON.parse(fs.readFileSync(path.join(root, 'electron', 'package.json'), 'utf8'));
  const readme = fs.readFileSync(path.join(root, 'README.md'), 'utf8');
  
  assert.deepEqual(getApplicationMetadata(), {
    name: 'Rel.AI MCP',
    version: rootPackage.version,
    developer: {
      name: 'Kyne',
      username: 'Kyne0328',
      profileUrl: 'https://github.com/Kyne0328'
    },
    repositoryUrl: 'https://github.com/Kyne0328/rel-ai-chatgpt-web-harness',
    license: rootPackage.license
  });
  assert.deepEqual(rootPackage.author, { name: 'Kyne', url: 'https://github.com/Kyne0328' });
  assert.deepEqual(electronPackage.author, {
    name: 'Kyne',
    email: 'Kyne0328@users.noreply.github.com',
    url: 'https://github.com/Kyne0328'
  });
  assert.equal(electronPackage.homepage, 'https://github.com/Kyne0328/rel-ai-chatgpt-web-harness');
  assert.equal(rootPackage.productName, 'Rel.AI MCP');
  assert.match(readme, /Created and maintained by <a href="https:\/\/github\.com\/Kyne0328"><strong>Kyne<\/strong><\/a>\./);
  assert.doesNotMatch(JSON.stringify(electronPackage), /Kyne Anthony/);
  
  console.log('Application metadata unit tests passed.');
}
await case_app_metadata_unit();

// Formerly build-provenance-unit.mjs
async function case_build_provenance_unit() {
  const __m0 = await import("node:assert/strict");
    const assert = __m0.default;
  
    const __m1 = await import("node:fs");
    const fs = __m1.default;
  
    const __m2 = await import("node:os");
    const os = __m2.default;
  
    const __m3 = await import("node:path");
    const path = __m3.default;
  
    const __m4 = await import("node:child_process");
    const { spawnSync } = __m4;
  
    const __m5 = await import("../src/buildProvenance.js");
    const { buildIdFromFingerprint, createBuildProvenance, normalizeBuildProvenance, readRepositoryBuildState } = __m5;
  
    const __m6 = await import("../electron/build-provenance.js");
    const { readBuildStatus } = __m6;
  
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-build-provenance-'));
  const detachedResources = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-build-provenance-detached-'));
  
  try {
    git(['init', '--quiet']);
    git(['config', 'user.email', 'test@example.invalid']);
    git(['config', 'user.name', 'Rel.AI Test']);
    git(['config', 'core.autocrlf', 'false']);
    fs.writeFileSync(path.join(root, '.gitignore'), '/dist\n', 'utf8');
    fs.writeFileSync(path.join(root, 'package.json'), '{"name":"rel-ai-mcp","version":"1.2.3"}\n', 'utf8');
    fs.writeFileSync(path.join(root, 'app.txt'), 'baseline\n', 'utf8');
    git(['add', '.']);
    git(['commit', '--quiet', '-m', 'baseline']);
  
    const baseline = await readRepositoryBuildState(root);
    assert.equal(baseline.dirty, false);
    assert.match(baseline.sourceRevision, /^[a-f0-9]{40,64}$/);
    assert.match(baseline.sourceFingerprint, /^[a-f0-9]{64}$/);
    assert.deepEqual(await readRepositoryBuildState(root), baseline, 'unchanged source must keep the same fingerprint');
  
    const provenance = await createBuildProvenance(root, { version: '1.2.3', builtAt: '2026-09-15T12:00:00.000Z' });
    assert.equal(provenance.sourceFingerprint, baseline.sourceFingerprint);
    assert.equal(buildIdFromFingerprint(provenance.sourceFingerprint), baseline.sourceFingerprint.slice(0, 12));
    assert.equal(provenance.dirty, false);
    assert.deepEqual(normalizeBuildProvenance(provenance), provenance);
    assert.equal(normalizeBuildProvenance({ ...provenance, sourceFingerprint: 'bad' }), null);
  
    fs.writeFileSync(path.join(root, 'app.txt'), 'changed\n', 'utf8');
    const changed = await readRepositoryBuildState(root);
    assert.equal(changed.dirty, true);
    assert.notEqual(changed.sourceFingerprint, baseline.sourceFingerprint, 'tracked edits must invalidate a build');
  
    git(['add', 'app.txt']);
    const staged = await readRepositoryBuildState(root);
    assert.equal(staged.dirty, true);
    assert.notEqual(staged.sourceFingerprint, baseline.sourceFingerprint, 'staged edits must invalidate a build');
    assert.equal(staged.sourceFingerprint, changed.sourceFingerprint, 'staging the same file contents must not change build identity');
  
    git(['commit', '--quiet', '-m', 'same changed source']);
    const committed = await readRepositoryBuildState(root);
    assert.equal(committed.dirty, false);
    assert.equal(committed.sourceFingerprint, changed.sourceFingerprint, 'committing unchanged file contents must not change build identity');
    git(['reset', '--hard', '--quiet', 'HEAD^']);
    fs.writeFileSync(path.join(root, 'new-feature.txt'), 'untracked feature\n', 'utf8');
    const untracked = await readRepositoryBuildState(root);
    assert.equal(untracked.dirty, true);
    assert.notEqual(untracked.sourceFingerprint, baseline.sourceFingerprint, 'untracked source files must invalidate a build');
    fs.rmSync(path.join(root, 'new-feature.txt'));
    assert.equal((await readRepositoryBuildState(root)).sourceFingerprint, baseline.sourceFingerprint, 'restoring source must restore the fingerprint');
  
    const resources = path.join(root, 'dist', 'build-check', 'win-unpacked', 'resources');
    fs.mkdirSync(resources, { recursive: true });
    fs.writeFileSync(path.join(resources, 'build-provenance.json'), `${JSON.stringify(provenance, null, 2)}\n`, 'utf8');
    const app = { isPackaged: true, getVersion: () => '1.2.3' };
    const buildStatus = readBuildStatus({ app, resourcesPath: resources });
    assert.equal(buildStatus.state, 'recorded');
    assert.equal(buildStatus.buildId, provenance.sourceFingerprint.slice(0, 12), 'packaged builds must expose a stable source-derived build ID');
  
    fs.writeFileSync(path.join(root, 'app.txt'), 'changed after build\n', 'utf8');
    assert.equal(readBuildStatus({ app, resourcesPath: resources }).buildId, buildStatus.buildId, 'a package keeps the identity of the source snapshot it was built from');
    git(['reset', '--hard', '--quiet', 'HEAD']);
  
    fs.writeFileSync(path.join(detachedResources, 'build-provenance.json'), `${JSON.stringify(provenance, null, 2)}\n`, 'utf8');
    assert.equal(readBuildStatus({ app, resourcesPath: detachedResources }).buildId, buildStatus.buildId, 'installed builds must expose the same build ID without needing a source checkout');
    assert.equal(readBuildStatus({ app: { isPackaged: false } }).state, 'development');
  
    console.log('Build provenance and package identity tests passed.');
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
    fs.rmSync(detachedResources, { recursive: true, force: true });
  }
  
  function git(args) {
    const result = spawnSync('git', args, { cwd: root, encoding: 'utf8', windowsHide: true });
    if (result.status !== 0) throw new Error(`git ${args.join(' ')} failed: ${result.stderr || result.stdout}`);
    return result.stdout.trim();
  }
}
await case_build_provenance_unit();

// Formerly core-runtime-boundary-unit.mjs
async function case_core_runtime_boundary_unit() {
  const __m0 = await import("node:assert/strict");
    const assert = __m0.default;
  
    const __m1 = await import("node:fs");
    const fs = __m1.default;
  
    const __m2 = await import("node:os");
    const os = __m2.default;
  
    const __m3 = await import("node:path");
    const path = __m3.default;
  
    const __m4 = await import("../src/core/runtime.ts");
    const { createRelaiCoreRuntime } = __m4;
  
  const temp = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-core-runtime-'));
  const stateDir = path.join(temp, 'state');
  const workspacePath = path.join(temp, 'workspace');
  fs.mkdirSync(workspacePath, { recursive: true });
  const config = {
    version: 3,
    stateDir,
    auditLogPath: path.join(stateDir, 'audit.jsonl'),
    workspaces: {
      repo: { path: workspacePath, commands: {}, testCommands: {} }
    }
  };
  
  try {
    const runtime = createRelaiCoreRuntime({ config });
    const firstStart = runtime.start();
    assert.equal(firstStart.config, config);
    assert.equal(firstStart.isolated, false);
    assert.equal(firstStart.state.ok, true);
    assert.equal(runtime.start(), firstStart, 'core runtime startup must be idempotent');
  
    const firstShutdown = runtime.shutdown();
    assert.equal(runtime.shutdown(), firstShutdown, 'core runtime shutdown must be idempotent');
    const cleanup = await firstShutdown;
    assert.equal(cleanup.clean, true, JSON.stringify(cleanup));
    assert.equal(cleanup.managedProcesses.orphaned, 0, JSON.stringify(cleanup));
    assert.equal(cleanup.repositoryIntelligence.closed, true, JSON.stringify(cleanup));
    assert.deepEqual(cleanup.errors, []);
  
    const isolatedRuntime = createRelaiCoreRuntime({ config, isolated: true });
    assert.equal(isolatedRuntime.start().isolated, true);
    const isolatedCleanup = await isolatedRuntime.shutdown();
    assert.equal(isolatedCleanup.clean, true);
    assert.equal(isolatedCleanup.managedProcesses.skipped, true);
    assert.equal(isolatedCleanup.repositoryIntelligence.skipped, true);
  } finally {
    fs.rmSync(temp, { recursive: true, force: true });
  }
  
  console.log('Rel.AI core runtime starts and shuts down without Electron dependencies.');
}
await case_core_runtime_boundary_unit();

// Core shutdown joins background Work publishers before the final flush.
async function case_core_runtime_publisher_drain_unit() {
  const assert = (await import('node:assert/strict')).default;
  const { registerHooks } = await import('node:module');
  const { checkpointSqlite } = await import('../src/sqliteDurability.ts');
  const moduleUrl = new URL('../src/core/runtime.ts?publisher-drain', import.meta.url).href;
  const stateUrl = new URL('../src/stateDatabase.ts?publisher-drain', import.meta.url).href;
  const prefix = 'const f = () => globalThis.__relaiCoreDrain;\n';
  const modules = {
    '../config.js': 'export const readConfig = () => ({}); export const getConfigPath = () => f().configPath;',
    '../stateDatabase.ts': `export * from ${JSON.stringify(stateUrl)};
      export const openStateDatabase = () => null;
      export const initializeStateDatabase = (_config, retain) => {
        retain?.({close:() => {f().viewClosed = true;f().events.push('view-close');}});return {ok:true};
      };
      export const maintainStateDatabase = () => {
        if (!f().viewClosed) throw new Error('journal view outlived drains');
        f().maintain();
      };`,
    // Only package presence is synthetic here; never stub executable verification.
    '../nativeOrdinaryRead.js': `export { verifyInstalledActionOwnerAtStartup } from ${JSON.stringify(new URL('../src/nativeOrdinaryRead.js', import.meta.url).href)};
      export const hasInstalledActionOwner = () => true;`,
    '../knowledgeStore.js': 'export const initializeKnowledgeDatabase = () => ({ok:true}); export const maintainKnowledgeDatabase = () => {};',
    '../telemetry.js': 'export const initializeTelemetry = () => false; export const shutdownTelemetry = async () => {};',
    '../chatgptGoalMode.js': 'export const startGoalMonitor = () => {}; export const stopGoalMonitor = () => f().goal.promise;',
    '../mutationAutoRecovery.js': 'export const startAutomaticMutationRecovery = () => ({initial:Promise.resolve(),stop:() => f().recovery.promise});',
    '../processManager.js': 'export const initializeManagedProcessRecovery = async () => {}; export const stopAllManagedProcesses = async () => ({complete:true});',
    '../mcp/fallbackExecutions.js': 'export const stopFallbackExecutionsForShutdown = async () => {f().entered.resolve();return {pending:0};}; export const verifyFallbackDurabilityForShutdown = () => ({ok:true});',
    '../audit.js': 'export const flushAuditWrites = async () => {f().events.push("audit");return {ok:true};};',
    '../localAnalytics.js': 'export const flushLocalAnalytics = async () => {};',
    '../browser/browserRuntime.ts': 'export const stopAllBrowserSessions = async () => {};',
    '../repository/intelligence/service.js': 'export const repositoryIntelligence = {shutdown:async () => {}};',
    '../taskHistoryStore.ts': 'export const flushTaskHistoryPersistence = async () => {f().events.push("history");return {ok:true,pending:0,failed:0};};',
    '../webAutomationManager.js': 'export const stopAllUiSessions = async () => {};'
  };
  const fs = (await import('node:fs')).default;
  const path = (await import('node:path')).default;
  const scratch = fs.mkdtempSync(path.join((await import('node:os')).tmpdir(),'relai-drain-'));
  const sqliteUrl = new URL('../src/sqliteDurability.ts?publisher-drain', import.meta.url).href;
  const durableUrl = new URL('../src/durableState.ts', import.meta.url).href;
  // Inject deterministic contention at exact calls on a private test connection.
  // The real checkpoint, integrity check, VACUUM and promotion still run.
  const injected = code => ({url:'data:text/javascript,'+encodeURIComponent(prefix+code),shortCircuit:true});
  const hooks = registerHooks({ resolve(specifier, context, next) {
    if (context.parentURL === stateUrl) {
      if (specifier === './stateLayout.js') return injected(`export const statePath = () => ${JSON.stringify(path.join(scratch,'state.sqlite'))};`);
      if (specifier === './sqliteDurability.ts') return {url:sqliteUrl,shortCircuit:true};
      if (specifier === 'node:sqlite') return injected(`
        import {DatabaseSync as Real} from 'node:sqlite';
        export class DatabaseSync extends Real {
          prepare(sql) { f().probe(sql); return super.prepare(sql); }
          exec(sql) { f().probe(sql); return super.exec(sql); }
        }`);
    }
    if (context.parentURL === sqliteUrl && specifier === './durableState.ts') return injected(`
      import {promoteFile as promote} from ${JSON.stringify(durableUrl)};
      export function promoteFile(...args) { promote(...args); f().probe('promoted'); }`);
    return context.parentURL === moduleUrl && Object.hasOwn(modules, specifier)
      ? { url: 'data:text/javascript,' + encodeURIComponent(prefix + modules[specifier]), shortCircuit: true }
      : next(specifier, context);
  } });
  try {
    const state = await import(stateUrl);
    const { createRelaiCoreRuntime } = await import(moduleUrl);
    globalThis.__relaiCoreDrain = {probe:() => {}};
    state.openStateDatabase({}).close();
    const direct = Object.assign(new Error('ordinary open busy'), {code:'ERR_SQLITE_ERROR',errcode:5});
    globalThis.__relaiCoreDrain.probe = sql => { if (sql === 'PRAGMA journal_mode') throw direct; };
    assert.throws(() => state.openStateDatabase({}), error => error === direct && error.code === 'ERR_SQLITE_ERROR',
      'ordinary writable opens must retain the exact SQLite error identity and code');
    const scenarios = {
      'journal-active': ['PRAGMA journal_mode',{errcode:5}],
      'journal-stuck': ['PRAGMA journal_mode',{errcode:5}],
      'journal-locked': ['PRAGMA journal_mode',{errcode:6}],
      'journal-extended': ['PRAGMA journal_mode',{errcode:517}],
      'journal-generic': ['PRAGMA journal_mode',{code:'SQLITE_BUSY'}],
      'journal-wrapped': ['PRAGMA journal_mode',{cause:{errcode:5}}],
      'journal-string': ['PRAGMA journal_mode',{errcode:'5'}],
      'journal-corrupt': ['PRAGMA journal_mode',{errcode:11}],
      'journal-invalid': ['PRAGMA journal_mode',{errcode:26}],
      'after-read': ['PRAGMA synchronous=NORMAL',{errcode:5}],
      'checkpoint-throws': ['PRAGMA wal_checkpoint(TRUNCATE)',{errcode:5}],
      'backup-throws': ['VACUUM INTO ',{errcode:5}],
      'post-promote': ['promoted',{errcode:5}]
    };
    for (const mode of ['clean', 'goal', 'peer-active', 'peer-stuck', 'other-busy', ...Object.keys(scenarios)]) {
      let attempts = 0;
      const failure = mode === 'goal';
      const fixture = { configPath: path.join(scratch, 'config.json'), goal: Promise.withResolvers(), recovery: Promise.withResolvers(), entered: Promise.withResolvers(), events: [], viewClosed: false };
      const scenario = scenarios[mode];
      let injections = 0;
      const fault = Object.assign(new Error('synthetic state database failure'), scenario?.[1]);
      fixture.probe = sql => {
        if (scenario && (sql === scenario[0] || (scenario[0] === 'VACUUM INTO ' && sql.startsWith(scenario[0])))
          && (mode !== 'journal-active' || attempts === 1)) { injections++; throw fault; }
      };
      fixture.maintain = () => {
        attempts++;
        if (scenario) {
          try { state.maintainStateDatabase({}); }
          catch (error) { fixture.lastError = error; throw error; }
          return;
        }
        if (mode === 'other-busy') throw Object.assign(new Error('unclassified busy'), { code:'SQLITE_BUSY' });
        const busy = mode === 'peer-stuck' || (mode === 'peer-active' && attempts === 1);
        checkpointSqlite({prepare:() => ({get:() => ({busy:Number(busy)})})});
      };
      globalThis.__relaiCoreDrain = fixture;
      const runtime = createRelaiCoreRuntime({ config: {} });
      runtime.start();
      const stopping = runtime.shutdown();
      assert.equal(runtime.shutdown(), stopping);
      await fixture.entered.promise;
      assert.deepEqual(fixture.events, [], 'neither audit nor history may flush while a publisher is active');
      if (failure) fixture.goal.reject(new Error('synthetic unsettled goal receipt'));
      else fixture.goal.resolve();
      await new Promise(resolve => setImmediate(resolve));
      assert.deepEqual(fixture.events, [], 'one failed drain must still join the other producer');
      fixture.recovery.resolve();
      const result = await stopping;
      assert.deepEqual(fixture.events, ['audit', 'history', 'view-close']);
      assert.equal(fixture.viewClosed, true, 'the retained query-only view closes only after final persistence');
      const blocked = mode === 'peer-stuck' || mode === 'other-busy' || Boolean(scenario && mode !== 'journal-active');
      assert.equal(result.clean, !failure && !blocked, mode);
      assert.deepEqual(result.errors.map(error => error.step), failure ? ['goalMonitor'] : blocked ? ['stateMaintenance'] : []);
      if (mode === 'peer-stuck' || mode === 'journal-stuck') assert.ok(attempts > 1, 'persistent contention still fails after a bounded retry');
      else assert.equal(attempts, mode === 'peer-active' || mode === 'journal-active' ? 2 : 1, mode);
      if (scenario) {
        assert.equal(injections, mode === 'journal-stuck' ? attempts : 1, mode);
        if (mode === 'journal-active' || mode === 'journal-stuck') assert.equal(fixture.lastError.cause, fault, mode);
        else assert.equal(fixture.lastError, fault, mode);
      }
    }
  } finally {
    hooks.deregister();
    delete globalThis.__relaiCoreDrain;
    fs.rmSync(scratch,{recursive:true,force:true});
  }
  console.log('Core shutdown joins Work publishers before final persistence and fails closed on a rejected drain.');
}
await case_core_runtime_publisher_drain_unit();

// Formerly generated-assets-check-unit.mjs
async function case_generated_assets_check_unit() {
  const __m0 = await import("node:assert/strict");
    const assert = __m0.default;
  
    const __m1 = await import("node:fs");
    const fs = __m1.default;
  
    const __m2 = await import("node:os");
    const os = __m2.default;
  
    const __m3 = await import("node:path");
    const path = __m3.default;
  
    const __m4 = await import("node:child_process");
    const { spawnSync } = __m4;
  
    const __m5 = await import("node:url");
    const { fileURLToPath } = __m5;
  
  const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
  const checker = path.join(root, 'scripts', 'check-generated.mjs');
  const sourcePublic = path.join(root, 'public');
  const tempRoot = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-generated-assets-check-'));
  const testPublic = path.join(tempRoot, 'public');
  const dashboardCss = path.join(testPublic, 'dashboard.css');
  const dashboardReact = path.join(testPublic, 'dashboard-react.js');
  const dashboardManifest = path.join(testPublic, 'dashboard-generated-manifest.json');
  const dashboardChunks = path.join(testPublic, 'dashboard-chunks');
  const staleChunkProbe = path.join(dashboardChunks, 'intentional-stale-generated-probe.js');
  
  copyGeneratedAssets(sourcePublic, testPublic);
  const originalCss = fs.readFileSync(dashboardCss);
  const originalReact = fs.readFileSync(dashboardReact);
  const originalManifest = fs.readFileSync(dashboardManifest);
  
  function runCheck(publicRoot = '') {
    return spawnSync(process.execPath, [checker], {
      cwd: root,
      encoding: 'utf8',
      windowsHide: true,
      env: publicRoot
        ? { ...process.env, REL_AI_GENERATED_PUBLIC_ROOT: publicRoot }
        : process.env
    });
  }
  
  function copyGeneratedAssets(from, to) {
    fs.mkdirSync(to, { recursive: true });
    for (const name of ['dashboard-app.js', 'dashboard-react.js', 'dashboard.css', 'dashboard-bundle-dependencies.json', 'dashboard-generated-manifest.json']) {
      fs.copyFileSync(path.join(from, name), path.join(to, name));
    }
    for (const name of ['dashboard-chunks', 'dashboard-assets']) {
      const source = path.join(from, name);
      if (fs.existsSync(source)) fs.cpSync(source, path.join(to, name), { recursive: true });
    }
  }
  
  try {
    const fresh = runCheck();
    assert.equal(fresh.status, 0, fresh.stderr || fresh.stdout);
  
    const isolatedFresh = runCheck(testPublic);
    assert.equal(isolatedFresh.status, 0, isolatedFresh.stderr || isolatedFresh.stdout);
    assert.deepEqual(fs.readFileSync(dashboardCss), originalCss, 'verification must not rewrite fresh generated CSS');
    assert.deepEqual(fs.readFileSync(dashboardReact), originalReact, 'verification must not rewrite the fresh React bundle');
  
    const staleManifest = JSON.parse(originalManifest.toString('utf8'));
    staleManifest.sourceHash = '0'.repeat(64);
    fs.writeFileSync(dashboardManifest, `${JSON.stringify(staleManifest, null, 2)}\n`);
    const staleSourceCheck = runCheck(testPublic);
    assert.notEqual(staleSourceCheck.status, 0, 'a source fingerprint mismatch must fail generated-asset verification');
    assert.match(`${staleSourceCheck.stdout}\n${staleSourceCheck.stderr}`, /Generated dashboard assets are stale/i);
    fs.writeFileSync(dashboardManifest, originalManifest);
  
    const staleCss = Buffer.concat([originalCss, Buffer.from('\n/* intentional stale dashboard probe */\n')]);
    fs.writeFileSync(dashboardCss, staleCss);
    const staleCssCheck = runCheck(testPublic);
    assert.notEqual(staleCssCheck.status, 0, 'stale dashboard CSS must fail generated-asset verification');
    assert.match(`${staleCssCheck.stdout}\n${staleCssCheck.stderr}`, /Generated dashboard assets are stale/i);
    assert.deepEqual(fs.readFileSync(dashboardCss), staleCss, 'verification must report stale CSS without repairing it');
    fs.writeFileSync(dashboardCss, originalCss);
  
    const staleReact = Buffer.concat([originalReact, Buffer.from('\n// intentional stale React bundle probe\n')]);
    fs.writeFileSync(dashboardReact, staleReact);
    const staleReactCheck = runCheck(testPublic);
    assert.notEqual(staleReactCheck.status, 0, 'stale dashboard React JS must fail generated-asset verification');
    assert.match(`${staleReactCheck.stdout}\n${staleReactCheck.stderr}`, /Generated dashboard assets are stale/i);
    assert.deepEqual(fs.readFileSync(dashboardReact), staleReact, 'verification must report stale React JS without repairing it');
    fs.writeFileSync(dashboardReact, originalReact);
  
    fs.mkdirSync(dashboardChunks, { recursive: true });
    fs.writeFileSync(staleChunkProbe, 'export const stale = true;\n');
    const staleChunkCheck = runCheck(testPublic);
    assert.notEqual(staleChunkCheck.status, 0, 'unexpected dashboard chunks must fail generated-asset verification');
    assert.match(`${staleChunkCheck.stdout}\n${staleChunkCheck.stderr}`, /Generated dashboard assets are stale/i);
    assert.equal(fs.existsSync(staleChunkProbe), true, 'verification must report stale chunks without repairing them');
  } finally {
    fs.rmSync(tempRoot, { recursive: true, force: true });
  }
  
  console.log('Generated dashboard verification is deterministic and non-destructive.');
}
await case_generated_assets_check_unit();

// Formerly installer-test-safety-unit.mjs
async function case_installer_test_safety_unit() {
  const __m0 = await import("node:assert/strict");
    const assert = __m0.default;
  
    const __m1 = await import("node:fs");
    const fs = __m1.default;
  
    const __m2 = await import("node:os");
    const os = __m2.default;
  
    const __m3 = await import("node:path");
    const path = __m3.default;
  
    const __m4 = await import("../scripts/installer-test-safety.mjs");
    const { PRODUCTION_APP_ID,
    TEST_APP_ID_PREFIX,
    assertOwnedTestRoot,
    assertPathInside,
    assertSafeTestRoot,
    createInstallerTestContext,
    detectProductionInstallation,
    removeOwnedTestRoot } = __m4;
  
  assert.throws(() => createInstallerTestContext({}, { runId: 'abcdef' }), /REL_AI_INSTALLER_TEST_ISOLATED/);
  assert.throws(() => assertSafeTestRoot(''), /empty/);
  assert.throws(() => assertSafeTestRoot(path.parse(process.cwd()).root), /Filesystem roots/);
  assert.throws(() => assertSafeTestRoot(os.homedir()), /home directory/);
  assert.throws(() => assertPathInside(process.cwd(), process.cwd()), /must be a child/);
  assert.throws(() => assertPathInside(path.dirname(process.cwd()), process.cwd()), /must be a child/);
  
  const fakeProfile = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-production-detection-'));
  const fakeLocalAppData = path.join(fakeProfile, 'LocalAppData');
  const fakeProductionInstall = path.join(fakeLocalAppData, 'Programs', 'rel-ai-mcp');
  fs.mkdirSync(fakeProductionInstall, { recursive: true });
  const productionDetection = detectProductionInstallation({ LOCALAPPDATA: fakeLocalAppData });
  assert.equal(productionDetection.installed, true);
  assert.ok(productionDetection.existingPaths.includes(path.resolve(fakeProductionInstall)));
  assert.throws(() => createInstallerTestContext({
    REL_AI_INSTALLER_TEST_ISOLATED: '1',
    LOCALAPPDATA: fakeLocalAppData
  }, { runId: 'prod5678', testRoot: path.join(fakeProfile, 'test-root') }), /Production Rel\.AI MCP installation detected/);
  fs.rmSync(fakeProfile, { recursive: true, force: true });
  
  const parent = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-installer-safety-unit-'));
  const rootA = path.join(parent, 'run-a');
  const rootB = path.join(parent, 'run-b');
  const contextA = createInstallerTestContext({ REL_AI_INSTALLER_TEST_ISOLATED: '1' }, { runId: 'runa1234', testRoot: rootA });
  const contextB = createInstallerTestContext({ REL_AI_INSTALLER_TEST_ISOLATED: '1' }, { runId: 'runb1234', testRoot: rootB });
  
  assert.notEqual(contextA.appId, PRODUCTION_APP_ID);
  assert.ok(contextA.appId.startsWith(TEST_APP_ID_PREFIX));
  assert.notEqual(contextA.appId, contextB.appId);
  assertOwnedTestRoot(rootA, contextA.runId);
  assert.throws(() => assertOwnedTestRoot(rootA, contextB.runId), /another run/);
  assert.throws(() => createInstallerTestContext({
    REL_AI_INSTALLER_TEST_ISOLATED: '1',
    REL_AI_ALLOW_PRODUCTION_INSTALLER_TEST: '1'
  }, { runId: 'prod1234', testRoot: path.join(parent, 'prod') }), /GitHub Actions/);
  
  removeOwnedTestRoot(rootA, contextA.runId);
  assert.equal(fs.existsSync(rootA), false);
  assert.equal(fs.existsSync(rootB), true, 'cleanup from one run must not remove another run');
  removeOwnedTestRoot(rootB, contextB.runId);
  fs.rmSync(parent, { recursive: true, force: true });
  
  console.log('Installer test safety unit tests passed.');
}
await case_installer_test_safety_unit();

// Formerly knip-production-model-unit.mjs
async function case_knip_production_model_unit() {
  const __m0 = await import("node:assert/strict");
    const assert = __m0.default;
  
    const __m1 = await import("node:fs");
    const fs = __m1.default;
  
    const __m2 = await import("node:os");
    const os = __m2.default;
  
    const __m3 = await import("node:path");
    const path = __m3.default;
  
    const __m4 = await import("node:child_process");
    const { spawnSync } = __m4;
  
    const __m5 = await import("node:url");
    const { fileURLToPath } = __m5;
  
  const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
  const config = JSON.parse(fs.readFileSync(path.join(root, 'knip.production.json'), 'utf8'));
  const dependencyModel = fs.readFileSync(path.join(root, 'scripts', 'knip-production-runtime.mjs'), 'utf8');
  const rootEntries = config.workspaces['.'].entry;
  const electronEntries = config.workspaces.electron.entry;
  assert.ok(rootEntries.includes('scripts/knip-production-runtime.mjs!'), 'packaged runtime dependency model must be a production entry');
  assert.ok(rootEntries.includes('bin/**/*.js!'), 'CLI and stdio entry points must be modeled');
  assert.ok(rootEntries.includes('src/httpServer.ts!'), 'Electron dynamic backend imports must be modeled explicitly');
  assert.ok(rootEntries.includes('src/config.js!'), 'Electron dynamic config imports must be modeled explicitly');
  assert.ok(rootEntries.includes('public/dashboard.js!'), 'packaged dashboard runtime must start from its real entry point');
  assert.equal(rootEntries.includes('src/**/*.js!'), false, 'production analysis must not mark every backend module as an entry');
  assert.equal(rootEntries.includes('public/**/*.js!'), false, 'production analysis must not mark every dashboard module as an entry');
  assert.deepEqual(electronEntries, [
    'main.js!',
    'preload.cjs!',
    'service-process.js!',
    'renderer/wizard.js!',
    'renderer/pulse.js!',
    'renderer/splash.js!',
    'build/after-pack.js!',
    'scripts/verify-fuses.js!'
  ], 'Electron production analysis must model concrete runtime and packaging entry points');
  for (const dependency of [
    '@modelcontextprotocol/node',
    '@modelcontextprotocol/server',
    '@opentelemetry/api',
    '@opentelemetry/exporter-trace-otlp-http',
    '@opentelemetry/resources',
    '@opentelemetry/sdk-trace',
    '@opentelemetry/context-async-hooks',
    '@opentelemetry/core',
    '@opentelemetry/semantic-conventions'
  ]) assert.ok(dependencyModel.includes(`'${dependency}'`), `dependency model must include ${dependency}`);
  
  const fixture = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-knip-production-'));
  try {
    fs.writeFileSync(path.join(fixture, 'package.json'), JSON.stringify({
      name: 'unused-production-dependency-fixture',
      private: true,
      type: 'module',
      dependencies: { 'unused-production-fixture': '1.0.0' }
    }, null, 2));
    fs.writeFileSync(path.join(fixture, 'index.js'), 'console.log("fixture");\n');
    fs.writeFileSync(path.join(fixture, 'knip.json'), JSON.stringify({
      entry: ['index.js!'],
      project: ['index.js!']
    }, null, 2));
    const cli = path.join(root, 'node_modules', 'knip', 'bin', 'knip.js');
    const result = spawnSync(process.execPath, [cli, '--directory', fixture, '--production', '--dependencies'], {
      cwd: root,
      encoding: 'utf8',
      shell: false,
      windowsHide: true
    });
    assert.notEqual(result.status, 0, 'an intentionally unused production dependency fixture must fail');
    assert.match(`${result.stdout}\n${result.stderr}`, /unused-production-fixture/);
  } finally {
    fs.rmSync(fixture, { recursive: true, force: true });
  }
  
  console.log('Production Knip models shipped runtimes and rejects an unused production dependency fixture.');
}
await case_knip_production_model_unit();

// Formerly package-size-policy-unit.mjs
async function case_package_size_policy_unit() {
  const __m0 = await import("node:assert/strict");
    const assert = __m0.default;
  
    const __m1 = await import("../scripts/electron-package-size.mjs");
    const { compareMetrics, linuxArtifactMetrics, parseArguments } = __m1;
  
  assert.deepEqual(parseArguments(['--dir', 'dist', '--platform', 'linux']), {
    distDir: 'dist',
    platform: 'linux',
    appImageOnly: false,
    baselinePath: '',
    jsonPath: ''
  });
  assert.throws(() => parseArguments(['--strict']), /ordinary package-size drift is advisory/);
  assert.equal(parseArguments(['--platform', 'linux', '--appimage-only']).appImageOnly, true);
  assert.throws(() => parseArguments(['--platform', 'win32', '--appimage-only']), /requires Linux/);
  const { default: fs } = await import('node:fs');
  const { default: os } = await import('node:os');
  const { default: path } = await import('node:path');
  const fixture = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-appimage-artifact-metrics-'));
  try {
    const names = { linuxAppImage: 'relai.AppImage', linuxDeb: 'relai.deb' };
    const appImage = path.join(fixture, names.linuxAppImage);
    const deb = path.join(fixture, names.linuxDeb);
    fs.writeFileSync(appImage, 'legacy-appimage');
    assert.deepEqual(linuxArtifactMetrics([appImage], names, true), { appImageBytes: 15 });
    assert.throws(() => linuxArtifactMetrics([appImage], names), /Linux DEB package is missing/);
    fs.writeFileSync(deb, 'separate-native-deb');
    assert.deepEqual(linuxArtifactMetrics([appImage, deb], names, true), { appImageBytes: 15 });
    assert.deepEqual(linuxArtifactMetrics([appImage, deb], names), { appImageBytes: 15, debBytes: 19 });
  } finally {
    fs.rmSync(fixture, { recursive: true, force: true });
  }

  
  const baseline = {
    policy: 'advisory',
    tolerancePercent: 3,
    blockingGrowthPercent: 25,
    blockingMetrics: ['installerBytes'],
    metrics: { installerBytes: 100 }
  };
  const withinTolerance = compareMetrics({ installerBytes: 102 }, baseline)[0];
  assert.equal(withinTolerance.exceedsTolerance, false);
  assert.equal(withinTolerance.exceedsBlockingGrowth, false);
  
  const ordinaryGrowth = compareMetrics({ installerBytes: 110 }, baseline)[0];
  assert.equal(ordinaryGrowth.exceedsTolerance, true, 'normal package growth should be reported');
  assert.equal(ordinaryGrowth.exceedsBlockingGrowth, false, 'normal package growth must not block a release');
  
  const exceptionalGrowth = compareMetrics({ installerBytes: 130 }, baseline)[0];
  assert.equal(exceptionalGrowth.exceedsTolerance, true);
  assert.equal(exceptionalGrowth.exceedsBlockingGrowth, true, 'an exceptional jump remains a sanity guard for accidental payload growth');
  
  const mixedBaseline = {
    policy: 'advisory',
    tolerancePercent: 5,
    blockingGrowthPercent: 25,
    blockingMetrics: ['appImageBytes', 'unpackedBytes', 'resourcesBytes'],
    metrics: {
      appImageBytes: 1000,
      unpackedBytes: 3000,
      resourcesBytes: 1500,
      appAsarBytes: 100,
      packagedDependencyBytes: 10
    }
  };
  const componentDrift = compareMetrics({
    appImageBytes: 1006,
    unpackedBytes: 3018,
    resourcesBytes: 1519,
    appAsarBytes: 128,
    packagedDependencyBytes: 34
  }, mixedBaseline);
  assert.equal(componentDrift.find(item => item.metric === 'appAsarBytes').deltaPercent.toFixed(2), '28.00');
  assert.equal(componentDrift.find(item => item.metric === 'appAsarBytes').exceedsBlockingGrowth, false,
    'a small ASAR bucket crossing 25% must remain diagnostic when the release footprint is stable');
  assert.equal(componentDrift.find(item => item.metric === 'packagedDependencyBytes').deltaPercent, 240);
  assert.equal(componentDrift.find(item => item.metric === 'packagedDependencyBytes').exceedsBlockingGrowth, false,
    'a small dependency bucket can have a large relative percentage without becoming a release blocker');
  assert.equal(componentDrift.some(item => item.exceedsBlockingGrowth), false,
    'component-only percentage drift must not fail a release whose aggregate footprint is stable');
  
  const aggregateExplosion = compareMetrics({ ...mixedBaseline.metrics, appImageBytes: 1300 }, mixedBaseline)
    .find(item => item.metric === 'appImageBytes');
  assert.equal(aggregateExplosion.blocksRelease, true);
  assert.equal(aggregateExplosion.exceedsBlockingGrowth, true,
    'a 30% jump in an aggregate release artifact must still block release for investigation');
  
  console.log('Package-size policy reports ordinary growth and blocks only exceptional growth or structural packaging errors.');
}
await case_package_size_policy_unit();

// Bundled POSIX archive tools must work after a root-owned/read-only install.
async function case_packaged_seven_zip_permissions_unit() {
  const { default: assert } = await import('node:assert/strict');
  const { default: fs } = await import('node:fs');
  const { default: os } = await import('node:os');
  const { default: path } = await import('node:path');
  const { spawnSync } = await import('node:child_process');
  const { default: sevenZip } = await import('7zip-bin');
  const { preparePackagedSevenZipExecutable, assertPackagedSevenZipExecutable } = await import('../scripts/packaged-seven-zip.mjs');
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-packaged-seven-zip-'));
  try {
    const absentWindowsRoot = path.join(root, 'windows-not-created');
    preparePackagedSevenZipExecutable(absentWindowsRoot, 'win32', 'x64');
    assertPackagedSevenZipExecutable(absentWindowsRoot, 'win32', 'x64');
    assert.equal(fs.existsSync(absentWindowsRoot), false, 'Windows packaging does not change executable permissions.');
    assert.throws(() => preparePackagedSevenZipExecutable(root, 'other', 'x64'), /Unsupported Electron target platform/);
    assert.throws(() => preparePackagedSevenZipExecutable(root, 'linux', '../x64'), /Unsupported Electron target architecture/);
    assert.throws(() => preparePackagedSevenZipExecutable(root, 'linux'), /Unsupported Electron target architecture/);
    assert.throws(() => preparePackagedSevenZipExecutable(root, 'linux', 'x64'), { code: 'ENOENT' });

    if (process.platform !== 'win32') {
      for (const platform of ['linux', 'darwin']) {
        for (const arch of ['x64', 'arm64']) {
          const resources = path.join(root, `${platform}-${arch}`, 'resources');
          const executable = path.join(resources, 'node_modules', '7zip-bin', platform === 'darwin' ? 'mac' : 'linux', arch, '7za');
          fs.mkdirSync(path.dirname(executable), { recursive: true });
          fs.writeFileSync(executable, 'staged binary fixture\n');
          fs.chmodSync(executable, 0o644);
          const untouched = path.join(path.dirname(executable), 'unrelated-file');
          fs.writeFileSync(untouched, 'unchanged\n');
          fs.chmodSync(untouched, 0o640);
          const original = fs.statSync(executable);
          assert.throws(() => assertPackagedSevenZipExecutable(resources, platform, arch), /owner, group, and other/);
          fs.chmodSync(executable, 0o744);
          assert.throws(() => assertPackagedSevenZipExecutable(resources, platform, arch), /owner, group, and other/,
            'Owner-only execution cannot support root-owned system installs.');
          fs.chmodSync(executable, 0o644);
          preparePackagedSevenZipExecutable(resources, platform, arch);
          assert.equal(fs.statSync(executable).mode & 0o777, 0o755);
          assert.equal(fs.statSync(executable).uid, original.uid, 'Packaging keeps file ownership.');
          assert.equal(fs.statSync(executable).gid, original.gid, 'Packaging keeps file group ownership.');
          assert.equal(fs.readFileSync(executable, 'utf8'), 'staged binary fixture\n');
          assert.equal(fs.statSync(untouched).mode & 0o777, 0o640, 'Only the selected binary is changed.');
          assertPackagedSevenZipExecutable(resources, platform, arch);

          if (platform === process.platform && arch === process.arch && path.isAbsolute(sevenZip.path7za)) {
            fs.copyFileSync(sevenZip.path7za, executable);
            fs.chmodSync(executable, 0o644);
            preparePackagedSevenZipExecutable(resources, platform, arch);
            const result = spawnSync(executable, ['-h'], { encoding: 'utf8', timeout: 15_000 });
            assert.ifError(result.error);
            assert.equal(result.status, 0, result.stderr || result.stdout || 'Staged 7-Zip must execute before runtime repair.');
          }

          fs.rmSync(executable);
          fs.symlinkSync(untouched, executable);
          assert.throws(() => preparePackagedSevenZipExecutable(resources, platform, arch), /must be a regular file/);
          assert.throws(() => assertPackagedSevenZipExecutable(resources, platform, arch), /must be a regular file/);
          assert.equal(fs.statSync(untouched).mode & 0o777, 0o640, 'A link target must not be chmodded.');
          fs.rmSync(executable);
          fs.mkdirSync(executable);
          assert.throws(() => preparePackagedSevenZipExecutable(resources, platform, arch), /must be a regular file/);
          assert.throws(() => assertPackagedSevenZipExecutable(resources, platform, arch), /must be a regular file/);
        }
      }
    }
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
  console.log('Packaged 7-Zip permissions support POSIX system installs without changing Windows or unrelated files.');
}
await case_packaged_seven_zip_permissions_unit();

// Formerly packaged-runtime-dependencies-unit.mjs
async function case_packaged_runtime_dependencies_unit() {
  const __m0 = await import("node:fs");
    const fs = __m0.default;
  
    const __m1 = await import("node:os");
    const os = __m1.default;
  
    const __m2 = await import("node:path");
    const path = __m2.default;
  
    const __m3 = await import("node:url");
    const { fileURLToPath, pathToFileURL } = __m3;
  
  const repo = fileURLToPath(new URL('../', import.meta.url));
  const staging = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-packaged-dependencies-'));
  const manifest = JSON.parse(fs.readFileSync(path.join(repo, 'electron/package.json'), 'utf8'));
  const filters = manifest.build.extraResources.find(resource => resource.to === 'node_modules').filter;
  const copied = new Set();
  
  function copyDependency(name) {
    if (copied.has(name)) return;
    copied.add(name);
    const source = path.join(repo, 'node_modules', name);
    const metadata = JSON.parse(fs.readFileSync(path.join(source, 'package.json'), 'utf8'));
    fs.cpSync(source, path.join(staging, 'node_modules', name), {
      recursive: true,
      filter: candidate => {
        if (fs.statSync(candidate).isDirectory()) return true;
        const relative = path.relative(path.join(repo, 'node_modules'), candidate).replaceAll('\\', '/');
        return filters.some(pattern => !pattern.startsWith('!') && path.matchesGlob(relative, pattern))
          && !filters.some(pattern => pattern.startsWith('!') && path.matchesGlob(relative, pattern.slice(1)));
      }
    });
    for (const dependency of Object.keys(metadata.dependencies || {})) copyDependency(dependency);
  }
  
  try {
    for (const name of ['zod', 'piscina', 'vscode-jsonrpc', '7zip-bin', 'tar', 'yauzl', '@streamparser/json']) copyDependency(name);
    fs.copyFileSync(path.join(repo, 'src/extensions/toolBundle.js'), path.join(staging, 'toolBundle.mjs'));
    await import(pathToFileURL(path.join(staging, 'toolBundle.mjs')).href);
    fs.copyFileSync(path.join(repo, 'src/chatgptConversationReader.js'), path.join(staging, 'chatgptConversationReader.mjs'));
    fs.copyFileSync(path.join(repo, 'src/chatgptChatLink.js'), path.join(staging, 'chatgptChatLink.js'));
    const probe = path.join(staging, 'probe.mjs');
    const worker = path.join(staging, 'worker.mjs');
    fs.writeFileSync(worker, 'export default value => value + 1;');
    fs.writeFileSync(probe, `
    const __m4 = await import("node:assert/strict");
    const assert = __m4.default;
  
    const __m5 = await import("zod");
    const { z } = __m5;
  
    const __m6 = await import("piscina");
    const Piscina = __m6.default;
  
    const __m7 = await import("vscode-jsonrpc/node");
    const { createMessageConnection } = __m7;
  
    const __m8 = await import("node:url");
    const { fileURLToPath } = __m8;
  
  const integerSchema = z.number().int();
  assert.equal(integerSchema.safeParse(1).success, true);
  assert.equal(integerSchema.safeParse('1').success, false);
  assert.equal(typeof createMessageConnection, 'function');
  const { readConversationProjection } = await import('./chatgptConversationReader.mjs');
  const projected = await readConversationProjection(new Response(JSON.stringify({ current_node: 'a',
    mapping: { a: { parent: null, message: { id: 'assistant', author: { role: 'assistant' },
      end_turn: true, status: 'finished_successfully' } } } })));
  assert.equal(projected.current_node, 'a');
  assert.equal(projected.mapping.a.message.id, 'assistant');
  const pool = new Piscina({ filename: fileURLToPath(new URL('./worker.mjs', import.meta.url)), minThreads: 1, maxThreads: 1 });
  try {
    assert.equal(await pool.run(41), 42);
  } finally {
    await pool.destroy();
  }
  `);
    await import(`${pathToFileURL(probe).href}?packagedDependencyProbe=${Date.now()}`);
  } finally {
    fs.rmSync(staging, { recursive: true, force: true });
  }
  
  console.log('Packaged validation, repository worker, and JSON-RPC dependencies passed.');
}
await case_packaged_runtime_dependencies_unit();

// Formerly packaging-audit-policy-unit.mjs
async function case_packaging_audit_policy_unit() {
  const __m0 = await import("node:assert/strict");
    const assert = __m0.default;
  
    const __m1 = await import("../scripts/audit-packaging.mjs");
    const { evaluatePackagingAudit, isTransientPackagingAuditFailure } = __m1;
  
  const cleanReport = {
    metadata: { vulnerabilities: { low: 0, moderate: 0, high: 0, critical: 0, total: 0 } },
    vulnerabilities: {}
  };
  assert.deepEqual(evaluatePackagingAudit({ report: cleanReport }), {
    accepted: true,
    vulnerabilityCount: 0,
    packages: []
  });
  
  const moderateOnly = {
    metadata: { vulnerabilities: { low: 0, moderate: 1, high: 0, critical: 0, total: 1 } },
    vulnerabilities: {
      example: { severity: 'moderate' }
    }
  };
  assert.doesNotThrow(() => evaluatePackagingAudit({ report: moderateOnly }), 'the release gate is explicitly high-severity and above');
  
  const highReport = {
    metadata: { vulnerabilities: { low: 0, moderate: 0, high: 1, critical: 0, total: 1 } },
    vulnerabilities: {
      'build-tool': { severity: 'high' }
    }
  };
  assert.throws(() => evaluatePackagingAudit({ report: highReport }), /1 high.*build-tool/i);
  
  const criticalReport = {
    metadata: { vulnerabilities: { low: 0, moderate: 0, high: 0, critical: 1, total: 1 } },
    vulnerabilities: {
      'critical-build-tool': { severity: 'critical' }
    }
  };
  assert.throws(() => evaluatePackagingAudit({ report: criticalReport }), /1 critical.*critical-build-tool/i);
  assert.equal(isTransientPackagingAuditFailure({ stderr: 'npm warn audit network timeout at: https://registry.npmjs.org/-/npm/v1/security/advisories/bulk' }), true);
  assert.equal(isTransientPackagingAuditFailure({ stdout: JSON.stringify(highReport) }), false, 'real audit findings must not be classified as registry outages');
  
  for (const report of [undefined, {}, { error: { code: 'ENEEDAUTH' } },
    { ...cleanReport, metadata: { vulnerabilities: { ...cleanReport.metadata.vulnerabilities, high: '0' } } },
    { ...cleanReport, metadata: { vulnerabilities: { ...cleanReport.metadata.vulnerabilities, high: -1 } } },
    { ...cleanReport, vulnerabilities: { concealed: { severity: 'high' } } }]) {
    assert.throws(() => evaluatePackagingAudit({ report }), error => error.outcome === 'unavailable',
      'missing or inconsistent evidence must never satisfy a blocking gate');
  }
  const { default: fs } = await import('node:fs');
  const { default: os } = await import('node:os');
  const { default: path } = await import('node:path');
  const { spawnSync } = await import('node:child_process');
  const { fileURLToPath } = await import('node:url');
  const temp = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-advisory-outcomes-'));
  const fixture = path.join(temp, 'npm-fixture.cjs');
  try {
    fs.writeFileSync(fixture, `process.stdout.write(process.env.AUDIT_FIXTURE_REPORT || ''); process.exitCode = Number(process.env.AUDIT_FIXTURE_EXIT || '0');`);
    const cases = [
      [JSON.stringify(cleanReport), 0, 'passed', 0],
      [JSON.stringify(highReport), 1, 'failed', 1],
      [JSON.stringify({ ...highReport, vulnerabilities: { ETIMEDOUT: { severity: 'high' } } }), 1, 'failed', 1],
      [JSON.stringify(highReport), 7, 'unavailable', 2],
      [JSON.stringify(moderateOnly), 0, 'passed', 0],
      [JSON.stringify({ error: { code: 'ENEEDAUTH', summary: 'Authentication required' } }), 1, 'unavailable', 2],
      ['not JSON', 1, 'unavailable', 2],
      [JSON.stringify(cleanReport), 1, 'unavailable', 2],
      [JSON.stringify({ error: { code: 'E429', summary: '429 Too Many Requests' } }), 1, 'unavailable', 2],
      [JSON.stringify({ error: { code: 'ETIMEDOUT', summary: 'network timeout' } }), 1, 'unavailable', 2]
    ];
    for (const script of ['audit-packaging.mjs', 'audit-production.mjs']) {
      for (const [report, status, outcome, expectedExit] of cases) {
        const result = spawnSync(process.execPath, [fileURLToPath(new URL(`../scripts/${script}`, import.meta.url))], {
          env: { ...process.env, npm_execpath: fixture, AUDIT_FIXTURE_REPORT: report, AUDIT_FIXTURE_EXIT: String(status) },
          encoding: 'utf8', timeout: 15_000, windowsHide: true
        });
        assert.equal(result.error, undefined);
        assert.equal(result.status, expectedExit, `${script}: ${result.stdout}\n${result.stderr}`);
        const outcomes = result.stdout.trim().split(/\r?\n/).map(line => JSON.parse(line));
        assert.ok(outcomes.length > 0 && outcomes.every(result => result.outcome === outcome));
      }
    }
  } finally {
    fs.rmSync(temp, { recursive: true, force: true });
  }
  console.log('Packaging and production advisory gates distinguish passed, failed, and unavailable subprocess outcomes.');
}
await case_packaging_audit_policy_unit();

// Formerly release-distribution-unit.mjs
async function case_release_distribution_unit() {
  const __m0 = await import("node:assert/strict");
    const assert = __m0.default;
  
    const __m1 = await import("node:crypto");
    const crypto = __m1.default;
  
    const __m2 = await import("node:fs");
    const fs = __m2.default;
  
    const __m3 = await import("node:os");
    const os = __m3.default;
  
    const __m4 = await import("node:path");
    const path = __m4.default;
  
    const __m5 = await import("node:url");
    const { fileURLToPath } = __m5;
  
    const __m6 = await import("../scripts/electron-package-dependencies.mjs");
    const { assertInstalledElectronDependencies } = __m6;
  
    const __m7 = await import("../scripts/release-artifacts.mjs");
    const { assertPromotableCandidate, platformReleaseArtifactNames, releaseArtifactNames } = __m7;
  
    const __m8 = await import("../scripts/generate-sbom.mjs");
    const { composeShippedSbom } = __m8;
  
    const __m9 = await import("../scripts/validate-installed-release.mjs");
    const { assertDisposableReleaseRunner, findPreviousReleaseAsset, parseStableVersion, verifyDownloadedAssetBytes } = __m9;
  
    const __m10 = await import("../scripts/release-surfaces.mjs");
    const { RELEASE_CHANGE_FILES } = __m10;
  
  const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
  const read = relativePath => fs.readFileSync(path.join(root, relativePath), 'utf8');
  
  verifyDependencyGuard();
  verifyNodePtyNativeGuard();
  verifyReleaseSurfaces();
  verifyReleaseMetadataSynchronization();
  verifyReleaseWorkflowPreflight();
  verifyArtifactResolution();
  // Use the four native packaging plans and combined metadata as the oracle,
  // rather than repeating the preflight's own list.
  const version = '9.8.7';
  const names = releaseArtifactNames(version);
  const assets = [
    ...platformReleaseArtifactNames(version, 'win32'),
    ...platformReleaseArtifactNames(version, 'linux'),
    ...platformReleaseArtifactNames(version, 'darwin', 'x64'),
    ...platformReleaseArtifactNames(version, 'darwin', 'arm64'),
    names.macMetadata, names.checksums
  ].map(name => ({ name, size: 16, state: 'uploaded' }));
  const candidate = { tagName: version, isDraft: false, isPrerelease: true, assets };
  assert.doesNotThrow(() => assertPromotableCandidate(version, candidate));
  for (const asset of assets) {
    for (const changed of [[], [{ ...asset, size: 0 }], [{ ...asset, state: 'starter' }], [asset, asset]]) {
      assert.throws(() => assertPromotableCandidate(version, {
        ...candidate, assets: [...assets.filter(entry => entry !== asset), ...changed]
      }), /requires one non-empty uploaded asset/);
    }
  }
  const native = {
    tunnel: JSON.parse(read('vendor/tunnel-client/manifest.json')),
    zoekt: JSON.parse(read('vendor/zoekt/manifest.json')),
    windows: JSON.parse(read('src/windows-process-job-host.manifest.json'))
  };
  const nativeComponents = verifyNativeSbomCoverage(native);
  // The assembled graph must retain distinct versions and reconnect original
  // npm references to version-qualified identities across independent installs.
  const { assertShippedInventory, assembleShippedSbom } = await import('../scripts/generate-sbom.mjs');
  const npmRoot = { type: 'application', name: 'fixture', version: '1.0.0', 'bom-ref': 'root' };
  const graph = (version, rootRef) => ({
    metadata: { component: { ...npmRoot, 'bom-ref': rootRef } },
    components: [{ name: 'shared', version, purl: `pkg:npm/shared@${version}`, 'bom-ref': 'local-shared' }],
    dependencies: [{ ref: rootRef, dependsOn: ['local-shared'] }, { ref: 'local-shared', dependsOn: [] }]
  });
  const graphs = {
    root: graph('1.0.0', 'root'), desktop: graph('2.0.0', 'desktop'), renderer: { components: [], dependencies: [] },
    native, electronVersion: '1.2.3'
  };
  const { document: merged, bytes } = composeShippedSbom(graphs);
  assert.equal(bytes.toString(), JSON.stringify(merged, null, 2) + '\n');
  assert.deepEqual(merged.components.map(row => row['bom-ref']), [
    'pkg:npm/shared@1.0.0', 'rel.ai:desktop-package', 'pkg:npm/shared@2.0.0', 'rel.ai:dashboard-renderer',
    ...nativeComponents.map(row => row['bom-ref']), 'pkg:generic/electron@1.2.3'
  ]);
  assert.deepEqual(merged.dependencies.find(entry => entry.ref === 'root').dependsOn, [
    'pkg:npm/shared@1.0.0', 'rel.ai:dashboard-renderer', 'rel.ai:desktop-package',
    ...nativeComponents.filter(row => row.type === 'application').map(row => row['bom-ref']), 'pkg:generic/electron@1.2.3'
  ]);
  assert.deepEqual(merged.components.filter(component => component.name === 'shared').map(component => component.version).sort(), ['1.0.0', '2.0.0']);
  assert.ok(merged.dependencies.find(entry => entry.ref === 'rel.ai:desktop-package').dependsOn.includes('pkg:npm/shared@2.0.0'));
  const broken = graph('1.0.0', 'broken');
  broken.dependencies[0].dependsOn.push('not-in-inventory');
  assert.throws(() => composeShippedSbom({ ...graphs, desktop: broken }), /dependency target is absent/);
  const badOwner = graph('2.0.0', 'desktop');
  badOwner.dependencies[0].ref = 'missing';
  assert.throws(() => composeShippedSbom({ ...graphs, desktop: badOwner }), /dependency owner is absent/);
  const unversioned = graph('1.0.0', 'root');
  delete unversioned.components[0].version;
  assert.throws(() => composeShippedSbom({ ...graphs, root: unversioned }), /version-qualified identity/);

  const { BUNDLE_INVENTORY_NAME, dashboardBundleInventory, verifyBundleInventory } = await import('../scripts/dashboard-bundle-inventory.mjs');
  const bundleFixture = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-bundle-inventory-'));
  try {
    const source = 'export const bundled = true;\n';
    fs.writeFileSync(path.join(bundleFixture, 'app.js'), source);
    const inventory = { schemaVersion: 1, components: [{ name: 'fixture' }], dependencies: [],
      outputs: { 'app.js': crypto.createHash('sha256').update(source).digest('hex') } };
    assert.equal(verifyBundleInventory(bundleFixture, inventory), inventory);
    fs.writeFileSync(path.join(bundleFixture, 'app.js'), source.replace('true', 'false'));
    assert.throws(() => verifyBundleInventory(bundleFixture, inventory), /does not match shipped asset/);
    assert.throws(() => verifyBundleInventory(bundleFixture, {}), /missing or malformed/);
    // A late Vite pass rewrites imports and removes empty CSS-only chunks.
    // Final inventory must follow the actual output set and disk bytes.
    inventory.outputs['removed-empty-entry.js'] = '0'.repeat(64);
    const finalBundle = {
      'app.js': { type: 'chunk', fileName: 'app.js' },
      [BUNDLE_INVENTORY_NAME]: { type: 'asset', source: JSON.stringify(inventory) }
    };
    dashboardBundleInventory().writeBundle({ dir: bundleFixture }, finalBundle);
    const finalized = JSON.parse(fs.readFileSync(path.join(bundleFixture, BUNDLE_INVENTORY_NAME), 'utf8'));
    assert.deepEqual(Object.keys(finalized.outputs), ['app.js']);
    assert.doesNotThrow(() => verifyBundleInventory(bundleFixture, finalized));
  } finally { fs.rmSync(bundleFixture, { recursive: true, force: true }); }

  const assembled = assembleShippedSbom();
  const { spawnSync } = await import('node:child_process');
  const noOwner = spawnSync(process.execPath, [path.join(root, 'scripts/generate-sbom.mjs'), '--check'], {
    cwd: root, encoding: 'utf8', env: { ...process.env, PATH: path.join(root, 'missing-sbom-compiler') }, windowsHide: true
  });
  assert.equal(noOwner.error, undefined);
  assert.equal(noOwner.status, 1);
  assert.match(noOwner.stderr, /Rust shipped SBOM assembly failed: spawnSync cargo ENOENT/);
  const rootLock = JSON.parse(read('package-lock.json'));
  const electronLock = JSON.parse(read('electron/package-lock.json'));
  const bundleInventory = JSON.parse(read('public/dashboard-bundle-dependencies.json'));
  const inventoryInputs = { rootLock, electronLock, bundleInventory, native };
  assert.doesNotThrow(() => assertShippedInventory(assembled, inventoryInputs));
  const alteredBinary = structuredClone(assembled);
  alteredBinary.components.find(row => row.name === 'Zoekt index').hashes[0].content = '0'.repeat(64);
  assert.throws(() => assertShippedInventory(alteredBinary, inventoryInputs), /incorrect digest/);
  const detachedRuntime = structuredClone(assembled);
  const helperRef = detachedRuntime.components.find(row => row.name === 'Rel.AI Windows process-job host')['bom-ref'];
  detachedRuntime.dependencies.find(row => row.ref === helperRef).dependsOn = [];
  assert.throws(() => assertShippedInventory(detachedRuntime, inventoryInputs), /runtime bundled/);
  for (const missing of ['electron', 'electron-updater', 'react', 'react-dom']) {
    const incomplete = structuredClone(assembled);
    incomplete.components = incomplete.components.filter(component => component.name !== missing);
    assert.throws(() => assertShippedInventory(incomplete, inventoryInputs), /dangling dependency|missing shipped/);
  }
  assert.ok(!assembled.components.some(component => component.name === 'electron-builder'),
    'build-only tools must not be misrepresented as shipped runtime');

  await verifyInstalledReleaseSafety();
  
  console.log('Release and distribution regression tests passed.');
  
  function verifyDependencyGuard() {
    const temp = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-electron-deps-'));
    try {
      const manifest = {
        dependencies: { 'runtime-package': '^1.0.0' },
        devDependencies: { '@scope/build-package': '~2.0.0' }
      };
      const lockfile = {
        packages: {
          '': {
            dependencies: { 'runtime-package': '^1.0.0' },
            devDependencies: { '@scope/build-package': '~2.0.0' }
          },
          'node_modules/runtime-package': { version: '1.4.2' },
          'node_modules/@scope/build-package': { version: '2.0.5' }
        }
      };
  
      writeInstalledPackage(temp, 'runtime-package', '1.4.2');
      writeInstalledPackage(temp, '@scope/build-package', '2.0.5');
      assert.deepEqual(assertInstalledElectronDependencies({ electronRoot: temp, manifest, lockfile }), { checked: 2 });
  
      writeInstalledPackage(temp, 'runtime-package', '1.4.1');
      assert.throws(
        () => assertInstalledElectronDependencies({ electronRoot: temp, manifest, lockfile }),
        /runtime-package: installed 1\.4\.1, lockfile resolves 1\.4\.2/
      );
  
      writeInstalledPackage(temp, 'runtime-package', '1.4.2');
      lockfile.packages[''].dependencies['runtime-package'] = '^9.0.0';
      assert.throws(
        () => assertInstalledElectronDependencies({ electronRoot: temp, manifest, lockfile }),
        /runtime-package: electron\/package\.json requests \^1\.0\.0, but electron\/package-lock\.json records \^9\.0\.0/
      );
    } finally {
      fs.rmSync(temp, { recursive: true, force: true });
    }
  }
  
  function verifyNodePtyNativeGuard() {
    const temp = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-electron-node-pty-'));
    try {
      const manifest = { dependencies: { 'node-pty': '1.1.0' } };
      const lockfile = {
        packages: {
          '': { dependencies: { 'node-pty': '1.1.0' } },
          'node_modules/node-pty': { version: '1.1.0' }
        }
      };
      writeInstalledPackage(temp, 'node-pty', '1.1.0');
      assert.throws(
        () => assertInstalledElectronDependencies({ electronRoot: temp, manifest, lockfile }),
        /node-pty's native runtime is unavailable/i,
        'packaging must reject a node-pty package whose native addon was never built'
      );
    } finally {
      fs.rmSync(temp, { recursive: true, force: true });
    }
  }
  
  function verifyReleaseSurfaces() {
    assert.ok(RELEASE_CHANGE_FILES.includes('release-manifest.json'), 'release finalization must accept generated release metadata');
    assert.ok(RELEASE_CHANGE_FILES.includes('CHANGELOG.md'), 'release finalization must accept changelog updates');
  }
  
  function verifyReleaseMetadataSynchronization() {
    const bump = read('scripts/release-bump.mjs');
    const check = read('scripts/release-check.mjs');
    const finalize = read('scripts/release-finalize.mjs');
    assert.match(bump, /runtimeMetadata\(\)/, 'release bump must derive compatibility metadata from the current runtime contract');
    assert.match(bump, /manifestHash/, 'release bump must synchronize the public tool-manifest hash');
    assert.match(check, /VERSION_JSON_FILES/, 'release consistency must use the canonical version surface list');
    assert.match(finalize, /isReleaseChangeFile/, 'release finalization must use the canonical release surface list');
  }
  
  function verifyReleaseWorkflowPreflight() {
    const workflow = read('.github/workflows/release.yml');
    const consistencyIndex = workflow.indexOf('npm run release:check');
    const firstPackageIndex = Math.min(
      ...['npm run electron:dist:windows', 'npm run electron:dist:linux', 'npm run electron:dist:mac']
        .map(command => workflow.indexOf(command))
        .filter(index => index >= 0)
    );
    const nativeDebIndex = workflow.indexOf('scripts/package-native-desktop-linux.py --release');
    assert.ok(consistencyIndex >= 0 && nativeDebIndex > consistencyIndex,
      'release consistency must fail before a native Debian release can build');
    assert.ok(consistencyIndex >= 0 && consistencyIndex < firstPackageIndex,
      'release consistency must fail before platform packaging starts');
    assert.match(workflow, /Recovering unpublished release from existing tag/,
      'an interrupted publish must be recoverable when the existing tag points to the same commit');
    assert.match(workflow, /git rev-list -n 1/);
    assert.match(workflow, /Existing tag \$VERSION points to \$tag_commit, not current release commit \$GITHUB_SHA/,
      'tag recovery must fail closed when the tag points at another commit');
  }
  
  function verifyArtifactResolution() {
    const electronPackage = JSON.parse(read('electron/package.json'));
    const customPackage = structuredClone(electronPackage);
    customPackage.build.nsis.artifactName = 'Setup-${version}.${ext}';
    customPackage.build.portable.artifactName = 'Portable-${version}.${ext}';
    customPackage.build.appImage.artifactName = 'Linux-${version}.${ext}';
    customPackage.build.deb.artifactName = 'Debian-${version}.${ext}';
    customPackage.build.dmg.artifactName = 'Mac-${version}-${arch}.${ext}';
  
    const names = releaseArtifactNames('9.8.7', { electronPackage: customPackage });
    assert.equal(names.installer, 'Setup-9.8.7.exe');
    assert.equal(names.portable, 'Portable-9.8.7.exe');
    assert.equal(names.linuxAppImage, 'Linux-9.8.7.AppImage');
    assert.equal(names.linuxDeb, 'Debian-9.8.7.deb');
    assert.equal(names.macDmgArm64, 'Mac-9.8.7-arm64.dmg');
    assert.equal(names.macMetadata, 'latest-mac.yml');
    assert.deepEqual(platformReleaseArtifactNames('9.8.7', 'win32', 'x64', { electronPackage: customPackage }), [
      names.installer, names.portable, names.blockmap, names.metadata, names.sbom
    ]);
    assert.deepEqual(platformReleaseArtifactNames('9.8.7', 'linux', 'x64', { electronPackage: customPackage }), [
      names.linuxAppImage, names.linuxDeb, names.linuxMetadata
    ]);
  }
  
  function verifyNativeSbomCoverage(native) {
    const windowsManifest = native.windows;
    const npmComponent = { type: 'library', name: 'fixture-package', 'bom-ref': 'npm-fixture' };
    const fixture = {
      root: {
        metadata: { component: { 'bom-ref': 'root-fixture' } },
        components: [npmComponent],
        dependencies: [{ ref: 'root-fixture', dependsOn: ['npm-fixture'] }, { ref: 'npm-fixture', dependsOn: [] }]
      },
      desktop: { metadata: { component: { 'bom-ref': 'desktop' } }, components: [], dependencies: [] },
      renderer: { components: [], dependencies: [] }, native, electronVersion: '1.2.3'
    };
    const { document } = composeShippedSbom(fixture);
    // Exclude npm, desktop owner and renderer, then the final Electron row.
    const components = document.components.slice(3, -1);
    const property = (component, name) => component.properties.find(entry => entry.name === name)?.value;
    const platforms = ['win32/x64', 'linux/x64', 'darwin/x64', 'darwin/arm64'];
    assert.deepEqual(components.slice(0, 12).map(row =>
      row.name + ':' + property(row, 'rel.ai.platform') + '/' + property(row, 'rel.ai.arch')), [
      ...platforms.map(target => 'OpenAI tunnel-client:' + target),
      ...platforms.flatMap(target => ['Zoekt search:' + target, 'Zoekt index:' + target])
    ]);
    assert.deepEqual(components.slice(12).map(row => row.name), ['Rel.AI Windows process-job host', '.NET NativeAOT runtime']);
    assert.equal(components.length, 14, 'SBOM must include tunnel-client, Zoekt, the Windows helper, and its bundled NativeAOT runtime');
    assert.equal(new Set(components.map(component => component['bom-ref'])).size, components.length, 'native SBOM references must be unique');
    assert.equal(components.filter(component => component.name === 'OpenAI tunnel-client').length, 4);
    assert.equal(components.filter(component => component.name === 'Zoekt search').length, 4);
    assert.equal(components.filter(component => component.name === 'Zoekt index').length, 4);
    assert.ok(components.filter(component => component.type === 'application').every(component =>
      component.hashes?.[0]?.alg === 'SHA-256' && /^[a-f0-9]{64}$/.test(component.hashes[0].content)),
      'every shipped native executable must carry its manifest SHA-256');

    const helper = components.find(component => component.name === 'Rel.AI Windows process-job host');
    const runtime = components.find(component => component.name === '.NET NativeAOT runtime');
    assert.equal(helper.hashes[0].content, windowsManifest.binarySha256);
    assert.equal(helper.version, undefined, 'the helper has no independently declared release version');
    assert.equal(property(helper, 'rel.ai.file'), 'src/windows-process-job-host.exe');
    assert.equal(property(helper, 'rel.ai.buildSdk'), windowsManifest.provenance.companion.sdk);
    for (const field of ['nativeSourceSha256', 'hostSourceSha256', 'projectSourceSha256']) {
      assert.equal(property(helper, `rel.ai.${field}`), windowsManifest[field]);
    }
    assert.equal(runtime.type, 'library');
    assert.equal(runtime.version, windowsManifest.provenance.companion.runtime);
    assert.equal(runtime.hashes, undefined, 'the whole executable hash must not be misattributed to the embedded runtime');
    assert.deepEqual(runtime.licenses, [{ license: { id: 'MIT' } }]);
    assert.match(read('src/windows-process-job-licenses/LICENSE.TXT'), /The MIT License/);
    assert.equal(property(runtime, 'rel.ai.bundledIn'), helper['bom-ref']);
    assert.equal(property(runtime, 'rel.ai.runtimeIdentifier'), windowsManifest.provenance.companion.runtimeIdentifier);
    assert.equal(components.filter(component => /SDK|mscorlib|System[.]Core/.test(component.name)).length, 0,
      'build tools and fallback framework references are not shipped runtime inventory');

    // A renderer that has already named any of these identities must
    // not duplicate the native rows or their ownership edges.
    const twice = composeShippedSbom({ ...fixture, renderer: { ...fixture.renderer, components } });
    assert.throws(() => composeShippedSbom({ ...fixture, native: components }), /requires raw manifests/);
    const aliases = structuredClone(native);
    const darwin = aliases.zoekt.platforms.darwin.architectures;
    darwin.amd64 = darwin.x64;
    darwin.aarch64 = darwin.arm64;
    assert.deepEqual(composeShippedSbom({ ...fixture, native: aliases }).document, document);
    assert.deepEqual(twice.document, document, 'native inventory merging must be idempotent');
    assert.deepEqual(document.components[0], npmComponent, 'npm inventory must be preserved');
    assert.ok(document.dependencies.find(entry => entry.ref === 'root-fixture').dependsOn.includes(helper['bom-ref']));
    assert.deepEqual(document.dependencies.find(entry => entry.ref === helper['bom-ref']).dependsOn, [runtime['bom-ref']],
      'the dependency graph must identify the runtime embedded in the helper');
    assert.ok(document.dependencies.find(entry => entry.ref === 'root-fixture').dependsOn.includes('npm-fixture'));

    const changed = structuredClone(windowsManifest);
    changed.binarySha256 = '1'.repeat(64);
    changed.provenance.companion.runtime = '99.1.2';
    changed.provenance.companion.sdk = '99.1.300';
    const withWindows = windows => composeShippedSbom({ ...fixture, native: { ...native, windows } }).document.components;
    const updated = withWindows(changed);
    assert.equal(updated.find(component => component.name === helper.name).hashes[0].content, changed.binarySha256);
    assert.equal(property(updated.find(component => component.name === helper.name), 'rel.ai.buildSdk'), '99.1.300');
    assert.equal(updated.find(component => component.name === runtime.name).version, '99.1.2',
      'inventory must follow current provenance rather than a hard-coded runtime version');
    changed.provenance.companion.runtime = '99.1.2+fixture β';
    assert.match(withWindows(changed).find(row => row.name === runtime.name).purl, /@99\.1\.2%2Bfixture%20%CE%B2\?/);
    delete changed.provenance.companion.runtime;
    assert.throws(() => withWindows(changed), /companion runtime provenance/);
    assert.throws(() => withWindows(undefined), /companion provenance/);
    assert.throws(() => withWindows({ ...windowsManifest, nativeSourceSha256: 'bad' }), /valid nativeSourceSha256/);
    return components;
  }
  
  async function verifyInstalledReleaseSafety() {
    assert.deepEqual(parseStableVersion('v1.2.3'), [1, 2, 3]);
    assert.equal(parseStableVersion('1.2.3-beta.1'), null);
    assert.throws(() => assertDisposableReleaseRunner({}), /disposable GitHub Actions runners/);
  
    await assert.rejects(() => findPreviousReleaseAsset({
      repository: 'owner/repo',
      currentVersion: '2.0.0',
      assetNameForVersion: version => `Setup-${version}.exe`,
      fetchImpl: async () => ({
        ok: true,
        status: 200,
        json: async () => [
          { tag_name: '2.0.0', draft: false, prerelease: false, assets: [{ name: 'Setup-2.0.0.exe', browser_download_url: 'current' }] },
          { tag_name: '1.9.0', draft: false, prerelease: false, assets: [{ name: 'wrong.exe', browser_download_url: 'wrong' }] },
          { tag_name: '1.8.0', draft: false, prerelease: false, assets: [{ name: 'Setup-1.8.0.exe', browser_download_url: 'older' }] }
        ]
      })
    }), /Previous release v1\.9\.0 is missing required upgrade artifact Setup-1\.9\.0\.exe/);
  
    const previous = await findPreviousReleaseAsset({
      repository: 'owner/repo',
      currentVersion: '2.0.0',
      assetNameForVersion: version => `Setup-${version}.exe`,
      fetchImpl: async () => ({
        ok: true,
        status: 200,
        json: async () => [
          { tag_name: '1.9.0', draft: false, prerelease: false, assets: [{ name: 'Setup-1.9.0.exe', browser_download_url: 'previous' }] }
        ]
      })
    });
    assert.equal(previous?.version, '1.9.0');
    assert.equal(previous?.asset?.browser_download_url, 'previous');
  
    const preview = { tag_name: '2.0.0-rc.1', draft: false, prerelease: true, assets: [] };
    const release = version => ({ tag_name: version, draft: false, prerelease: false,
      assets: [{ name: `Setup-${version}.exe`, browser_download_url: 'fixture-never-downloaded' }] });
    const checked = [];
    const options = { repository: 'fixture/repo', currentVersion: '2.0.0', apiBase: 'https://api.release.invalid',
      assetNameForVersion: version => `Setup-${version}.exe` };
    const page = (list, next = false) => new Response(JSON.stringify(list), { headers: next
      ? { Link: '<https://other.invalid/untrusted-location>; rel="next"' } : {} });
    const history = await findPreviousReleaseAsset({ ...options, fetchImpl: async value => {
      const url = new URL(value);
      assert.equal(url.origin, options.apiBase);
      assert.equal(url.pathname, '/repos/fixture/repo/releases');
      const number = Number(url.searchParams.get('page'));
      checked.push(number);
      if (number === 1) return page(Array(50).fill(preview), true);
      if (number === 2) return page([release('1.4.0')], true);
      assert.equal(number, 3);
      return page([release('1.9.0'), release('2.0.0'), { ...release('1.9.1'), draft: true }]);
    } });
    assert.deepEqual(checked, [1, 2, 3]);
    assert.equal(history.version, '1.9.0', 'select the greatest eligible stable version across pages');
    assert.equal(await findPreviousReleaseAsset({ ...options, fetchImpl: async () => page([preview]) }), null,
      'a complete preview-only history permits a first stable install');
    let calls = 0;
    await assert.rejects(() => findPreviousReleaseAsset({ ...options, fetchImpl: async () => ++calls === 1
      ? page([release('1.5.0')], true) : new Response('unavailable', { status: 503 }) }), /HTTP 503/);
    await assert.rejects(() => findPreviousReleaseAsset({ ...options, fetchImpl: async () => page({}) }), /malformed/);
    await assert.rejects(() => findPreviousReleaseAsset({ ...options, fetchImpl: async () => page([preview], true) }), /incomplete/);

    const bytes = Buffer.from('release-asset');
    const digest = `sha256:${crypto.createHash('sha256').update(bytes).digest('hex')}`;
    verifyDownloadedAssetBytes(bytes, { name: 'artifact.exe', size: bytes.length, digest });
    assert.throws(() => verifyDownloadedAssetBytes(bytes, { name: 'artifact.exe', size: bytes.length + 1, digest }), /size mismatch/);
    assert.throws(() => verifyDownloadedAssetBytes(bytes, { name: 'artifact.exe', size: bytes.length, digest: `sha256:${'0'.repeat(64)}` }), /SHA-256 mismatch/);
  }
  
  function writeInstalledPackage(electronRoot, name, version) {
    const directory = path.join(electronRoot, 'node_modules', ...name.split('/'));
    fs.mkdirSync(directory, { recursive: true });
    fs.writeFileSync(path.join(directory, 'package.json'), `${JSON.stringify({ name, version })}\n`);
  }
}
await case_release_distribution_unit();

// Formerly update-available-modal-unit.mjs
async function case_update_available_modal_unit() {
  const __m0 = await import("node:assert/strict");
    const assert = __m0.default;
  
    const __m1 = await import("node:fs");
    const fs = __m1.default;
  
    const __m2 = await import("node:path");
    const path = __m2.default;
  
    const __m3 = await import("node:url");
    const { fileURLToPath } = __m3;
  
    const __m4 = await import("../src/ui/update-available-modal.js");
    const { availableUpdateModalView, installingUpdateModalView, supportPolicyModalView } = __m4;
  
  const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
  const source = fs.readFileSync(path.join(root, 'src', 'ui', 'update-available-modal.js'), 'utf8');
  
  const recommendedPolicy = { state: 'recommended', currentVersion: '0.25.0', minimumRecommendedVersion: '0.26.0', minimumSupportedVersion: '0.25.0', canContinue: true };
  const deprecatedPolicy = { state: 'deprecated', currentVersion: '0.24.9', minimumRecommendedVersion: '0.25.0', minimumSupportedVersion: '0.25.0', enforceAfter: '2026-09-01T00:00:00.000Z', canContinue: true };
  const requiredPolicy = { ...deprecatedPolicy, state: 'required', canContinue: false, requiresUpdate: true };
  const emergencyPolicy = { ...requiredPolicy, state: 'emergency_blocked' };
  
  assert.equal(supportPolicyModalView({ state: 'current' }), null);
  assert.equal(supportPolicyModalView({ state: 'unavailable' }), null);
  assert.equal(supportPolicyModalView(recommendedPolicy), null, 'recommended updates should stay passive instead of opening a modal');
  assert.equal(supportPolicyModalView(deprecatedPolicy).allowLater, true);
  assert.match(supportPolicyModalView(deprecatedPolicy).description, /September|2026|before/i);
  assert.equal(supportPolicyModalView(requiredPolicy).blocking, true);
  assert.equal(supportPolicyModalView(requiredPolicy).allowLater, false);
  assert.match(source, /This notice blocks dashboard access/, 'Blocking update copy must describe the enforced dashboard restriction');
  assert.doesNotMatch(source, /You can still use the dashboard/, 'Blocking update copy must not promise unavailable access');
  assert.match(supportPolicyModalView(emergencyPolicy).title, /critical/i);
  
  assert.equal(availableUpdateModalView({ state: 'idle', availableVersion: '0.27.5' }), null);
  assert.equal(availableUpdateModalView({ state: 'available' }), null);
  const available = availableUpdateModalView({ state: 'available', availableVersion: '0.27.5' });
  assert.equal(available.title, 'Update available');
  assert.equal(available.allowLater, true);
  assert.equal(available.blocking, false);
  assert.match(available.description, /v0\.27\.5/);
  assert.match(available.detail, /later launch/i);
  const installing = installingUpdateModalView({ state: 'installing', availableVersion: '0.27.5' });
  assert.equal(installing.blocking, true);
  assert.equal(installing.allowLater, false);
  assert.match(installing.title, /Updating Rel\.AI/i);
  assert.match(installing.detail, /temporarily paused/i);
  
  assert.doesNotMatch(source, /Ignore this version/, 'routine updates must not add permanent per-version ignore state');
  assert.doesNotMatch(source, /getNotificationPreferences|setNotificationPreferences/, 'update modals must not depend on notification preferences');
  assert.match(source, /supportPolicyModalView/, 'required and support-policy update notices must remain available');
  assert.match(source, /shownUpdateKeys\.has\(updateView\.key\)/, 'routine update notices must deduplicate the offered version for the current launch');
  assert.match(source, /shownPolicyKeys[\s\S]*availableUpdateModalView/, 'support-policy notices must retain priority over routine optional update notices');
  const actionsStart = source.indexOf("h('div', { className: 'modal-actions' }");
  const laterAction = source.indexOf("'Later'", actionsStart);
  const primaryAction = source.indexOf('\n      primary', actionsStart);
  assert.ok(actionsStart >= 0 && laterAction > actionsStart && primaryAction > laterAction, 'Later must remain before the primary update action');
  assert.match(source, /keepModalOpen = method === 'installUpdate'/, 'installing must keep the blocking update modal visible while preparation runs');
  assert.match(source, /role: 'status'[\s\S]*'aria-live': 'polite'[\s\S]*'aria-busy': 'true'/, 'install progress must be announced accessibly');
  assert.match(source, /install-failed:/, 'failed update preparation must keep a retryable in-app recovery modal');
  
  console.log('Update available and support-policy modal interaction tests passed.');
}
await case_update_available_modal_unit();

// The exact completion and missing-owner behavior run against the native
// owner in update-install-marker-race-unit.mjs and the Windows packaged gate.
async function case_update_install_marker_unit() {
  const { default:assert } = await import('node:assert/strict');
  const { readFileSync } = await import('node:fs');
  const adapter = readFileSync(new URL('../electron/update-install-marker.js', import.meta.url), 'utf8');
  const host = readFileSync(new URL('../electron/desktop-host.js', import.meta.url), 'utf8');
  assert.match(adapter, /op:'complete', previous:\{ phase, startedAt, events \}/);
  assert.match(host, /const \{ targetVersion, timing \} = await completeUpdateInstallMarker\(app, marker\)/);
  assert.doesNotMatch(adapter, /updateInstallTiming|normalizeEvents|Date\.parse\(|Date\.now\(/);
  assert.doesNotMatch(host, /updateInstallTiming|markUpdateInstallPhase\(app, 'complete'\)/);
}
await case_update_install_marker_unit();

// Detached update-status helper launcher.
async function case_update_status_helper_unit() {
  const __m0 = await import("node:assert/strict");
  const assert = __m0.default;
  const __m1 = await import("node:events");
  const { EventEmitter } = __m1;
  const __m2 = await import("node:fs");
  const fs = __m2.default;
  const __m3 = await import("node:os");
  const os = __m3.default;
  const __m4 = await import("node:path");
  const path = __m4.default;
  const __m5 = await import("../electron/update-status-helper.js");
  const { launchUpdateStatusHelper } = __m5;

  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-update-helper-'));
  const sourcePath = path.join(root, 'source.ps1');
  const targetPath = path.join(root, 'persistent', 'update-status-helper.ps1');
  const markerPath = path.join(root, 'update-installing.json');
  const app = { getPath: name => {
    assert.equal(name, 'userData');
    return root;
  } };
  fs.writeFileSync(sourcePath, 'Write-Output "Rel.AI update helper"\n', 'utf8');

  let spawnCall = null;
  let unrefCalled = false;
  const spawn = (executable, argv, options) => {
    spawnCall = { executable, argv, options };
    const child = new EventEmitter();
    child.pid = 4242;
    child.unref = () => { unrefCalled = true; };
    queueMicrotask(() => child.emit('spawn'));
    return child;
  };

  try {
    const result = await launchUpdateStatusHelper(app, {
      platform: 'win32',
      sourcePath,
      targetPath,
      markerPath,
      executable: 'powershell.exe',
      spawn
    });
    assert.equal(result.ok, true);
    assert.equal(result.pid, 4242);
    assert.equal(fs.readFileSync(targetPath, 'utf8'), fs.readFileSync(sourcePath, 'utf8'));
    assert.equal(spawnCall.executable, 'powershell.exe');
    assert.ok(spawnCall.argv.includes('-STA'));
    assert.ok(spawnCall.argv.includes('-File'));
    assert.ok(spawnCall.argv.includes(targetPath));
    assert.ok(spawnCall.argv.includes(markerPath));
    assert.equal(spawnCall.options.shell, false);
    assert.equal(spawnCall.options.detached, true);
    assert.equal(spawnCall.options.stdio, 'ignore');
    assert.equal(spawnCall.options.windowsHide, true);
    assert.equal(unrefCalled, true);

    const skipped = await launchUpdateStatusHelper(app, { platform: 'linux', spawn: () => assert.fail('non-Windows helper must not spawn') });
    assert.equal(skipped.skipped, true);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }

  console.log('Windows update-status helper launcher tests passed.');
}
await case_update_status_helper_unit();

// Execute the production PowerShell timer callback without creating a window or starting an updater.
async function case_update_status_helper_tick_unit() {
  if (process.platform !== 'win32') return;
  const { default: assert } = await import('node:assert/strict');
  const { default: path } = await import('node:path');
  const { fileURLToPath } = await import('node:url');
  const { spawnSync } = await import('node:child_process');
  const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
  const powershell = path.join(process.env.SystemRoot || process.env.WINDIR || 'C:\\Windows', 'System32', 'WindowsPowerShell', 'v1.0', 'powershell.exe');
  const probe = String.raw`try {
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
Add-Type -AssemblyName System.Windows.Forms
$source = [IO.File]::ReadAllText($env:REL_AI_UPDATE_HELPER_SOURCE)
$tokens = $null
$parseErrors = $null
$ast = [System.Management.Automation.Language.Parser]::ParseInput($source, [ref]$tokens, [ref]$parseErrors)
if ($parseErrors.Count) { throw 'Update helper has PowerShell parse errors.' }
$formatter = @($ast.FindAll({ param($node) $node -is [System.Management.Automation.Language.FunctionDefinitionAst] -and $node.Name -eq 'Format-Elapsed' }, $true))
if ($formatter.Count -ne 1) { throw 'Expected exactly one elapsed formatter.' }
Invoke-Expression $formatter[0].Extent.Text
Write-Output ('Production formatter:119s=' + (Format-Elapsed ([TimeSpan]::FromSeconds(119))) + ';7199s=' + (Format-Elapsed ([TimeSpan]::FromSeconds(7199))))
$tick = @($ast.FindAll({ param($node) $node -is [System.Management.Automation.Language.InvokeMemberExpressionAst] -and $node.Member.Value -eq 'Add_Tick' }, $true))
if ($tick.Count -ne 1) { throw 'Expected exactly one production timer callback.' }
$body = $tick[0].Arguments[0].ScriptBlock.Extent.Text
$body = $body.Substring(1, $body.Length - 2)
if ([regex]::Matches($body, '\[DateTimeOffset\]::UtcNow').Count -ne 1) { throw 'Expected exactly one timer clock boundary.' }
$body = $body.Replace('[DateTimeOffset]::UtcNow', '$simulation.now')
$handler = [System.EventHandler]([ScriptBlock]::Create($body))
$simulation = @{ now = [DateTimeOffset]::Parse('2026-10-04T00:00:00Z'); marker = $null }
$form = [pscustomobject]@{ closeCount = 0 }
$form | Add-Member -MemberType ScriptMethod -Name Close -Value { $this.closeCount++ }
$title = [pscustomobject]@{ Text = '' }
$status = [pscustomobject]@{ Text = '' }
$progress = [pscustomobject]@{ Style = $null; MarqueeAnimationSpeed = 0; Value = 0 }
$elapsed = [pscustomobject]@{ Text = '' }
$hint = [pscustomobject]@{ Text = '' }
function Read-UpdateMarker { return $simulation.marker }
function Reset-Scenario([string]$phase) {
  Set-Variable -Name lastPhase -Scope Script -Value ''
  foreach ($name in @('startedAt', 'completeAt', 'failedAt', 'missingSince')) { Set-Variable -Name $name -Scope Script -Value $null }
  $simulation.now = [DateTimeOffset]::Parse('2026-10-04T00:00:00Z')
  $simulation.marker = if ($phase) { [pscustomobject]@{ phase = $phase; targetVersion = '1.2.3'; startedAt = '2026-10-04T00:00:00Z'; message = 'Fixture failure' } } else { $null }
  $form.closeCount = 0
  $status.Text = ''
}
function Invoke-Tick([int]$seconds) {
  $simulation.now = [DateTimeOffset]::Parse('2026-10-04T00:00:00Z').AddSeconds($seconds)
  $handler.Invoke($null, [System.EventArgs]::Empty)
}
function Assert-Equal($actual, $expected, [string]$label) { if ($actual -ne $expected) { throw "$label expected=$expected actual=$actual" } }

$durations = [ordered]@{ '-1' = '0s'; '0' = '0s'; '59' = '59s'; '60' = '1m 0s'; '119' = '1m 59s'; '3599' = '59m 59s'; '3600' = '1h 0m 0s'; '7199' = '1h 59m 59s' }
foreach ($case in $durations.GetEnumerator()) {
  Assert-Equal (Format-Elapsed ([TimeSpan]::FromSeconds([double]$case.Key))) $case.Value "Elapsed boundary $($case.Key)"
}

Reset-Scenario 'complete'
Invoke-Tick 0
Assert-Equal $form.closeCount 0 'Completion remains visible initially'
Invoke-Tick 3
Assert-Equal $form.closeCount 1 'Completion closes after retained timestamp'

Reset-Scenario 'failed'
Invoke-Tick 0
Assert-Equal $form.closeCount 0 'Failure remains visible initially'
Invoke-Tick 16
Assert-Equal $form.closeCount 1 'Failure closes after retained timestamp'
Assert-Equal $status.Text 'Fixture failure' 'Failure message'

Reset-Scenario 'starting'
Invoke-Tick 0
$simulation.marker = $null
Invoke-Tick 1
Assert-Equal $status.Text 'Update complete. Rel.AI MCP has restarted.' 'Missing marker retains starting phase'
Invoke-Tick 4
Assert-Equal $form.closeCount 1 'Completed handoff closes'

Reset-Scenario 'installing'
Invoke-Tick 0
$simulation.marker = $null
Invoke-Tick 1
Assert-Equal $status.Text 'The update did not finish normally. Open Rel.AI MCP to continue or retry.' 'Missing marker retains incomplete phase'
Invoke-Tick 17
Assert-Equal $form.closeCount 1 'Interrupted handoff closes'

Reset-Scenario ''
Invoke-Tick 0
Invoke-Tick 3
Assert-Equal $form.closeCount 1 'Initially missing marker closes'

foreach ($phase in @('preparing', 'stopping', 'closing', 'installing', 'starting')) {
  Reset-Scenario $phase
  Invoke-Tick 0
  Invoke-Tick 3
  Assert-Equal $form.closeCount 0 "Nonterminal $phase stays open"
  Assert-Equal $lastPhase $phase "Retained $phase"
}
Write-Output 'Production update helper delegate state, terminal phases, and missing-marker regressions passed.'

} catch {
  [Console]::Error.WriteLine($_.Exception.ToString())
  exit 1
}
exit 0
`;
  const result = spawnSync(powershell, ['-NoProfile', '-NonInteractive', '-EncodedCommand', Buffer.from(probe, 'utf16le').toString('base64')], {
    env: { ...process.env, REL_AI_UPDATE_HELPER_SOURCE: path.join(root, 'electron/build/update-status-helper.ps1') },
    encoding: 'utf8',
    timeout: 30_000,
    windowsHide: true
  });
  assert.equal(result.error, undefined, `PowerShell timer probe could not run: ${result.error?.message}`);
  assert.equal(result.status, 0, `PowerShell timer probe failed: ${result.stdout}\n${result.stderr}`);
  assert.match(result.stdout, /Production update helper delegate state, terminal phases, and missing-marker regressions passed/);
}
await case_update_status_helper_tick_unit();

// Formerly updater-artifact-contract-unit.mjs
async function case_updater_artifact_contract_unit() {
  const __m0 = await import("node:assert/strict");
    const assert = __m0.default;
  
    const __m1 = await import("node:crypto");
    const crypto = __m1.default;
  
    const __m2 = await import("node:fs");
    const fs = __m2.default;
  
    const __m3 = await import("node:os");
    const os = __m3.default;
  
    const __m4 = await import("node:path");
    const path = __m4.default;
  
    const __m5 = await import("../scripts/release-artifacts.mjs");
    const { invalidateDerivedReleaseEvidence, parseLatestMetadata, releaseArtifactNames } = __m5;
  
    const __m6 = await import("../scripts/verify-updater-artifacts.mjs");
    const { verifyPlatformUpdaterArtifacts, verifyUpdaterArtifacts } = __m6;
  
  if (process.platform === 'linux') {
    await verifyAppImageReleasePair();
  }

  async function verifyAppImageReleasePair() {
    const { spawnSync } = await import('node:child_process');
    const { deflateRawSync } = await import('node:zlib');
    const { fileURLToPath } = await import('node:url');
    const source = fileURLToPath(new URL('../', import.meta.url));
    const workflow = fs.readFileSync(path.join(source, '.github/workflows/release.yml'), 'utf8');
    const measureStep = 'Verify and measure the Linux AppImage release pair';
    const confirmStep = 'Confirm the exact validated Linux AppImage release pair';
    assert.ok(workflow.indexOf(confirmStep) > workflow.indexOf('      - name: Prepare release assets'));
    assert.ok(workflow.indexOf(confirmStep) < workflow.indexOf('      - name: Attest release artifact provenance'));
    assert.match(workflow, /APPIMAGE_SHA256: .*needs\.linux\.outputs\.appimage_sha256/);
    assert.match(workflow, /FEED_SHA256: .*needs\.linux\.outputs\.feed_sha256/);
    assert.equal(workflow.match(/steps\.linux-appimage-receipts\.outputs\.appimage/g)?.length, 2);
    assert.equal(workflow.match(/steps\.linux-appimage-receipts\.outputs\.feed/g)?.length, 1);
    const script = name => {
      const step = workflow.split('      - name: ' + name + '\n')[1]?.split('\n      - name: ')[0];
      const lines = step?.split('\n        run: |\n')[1]?.split('\n');
      assert.ok(lines?.length, 'missing workflow script: ' + name);
      return lines.map(line => line.slice(10)).join('\n');
    };
    const fixture = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-appimage-transfer-'));
    try {
      for (const name of ['package.json', 'electron/package.json', ...[
        'release-artifacts.mjs', 'electron-platform.mjs', 'verify-updater-artifacts.mjs'
      ].map(name => 'scripts/' + name)]) {
        const dest = path.join(fixture, name);
        fs.mkdirSync(path.dirname(dest), { recursive: true });
        fs.copyFileSync(path.join(source, name), dest);
      }
      fs.symlinkSync(path.join(source, 'crates'), path.join(fixture, 'crates'), 'dir');
      const { version } = JSON.parse(fs.readFileSync(path.join(fixture, 'package.json'), 'utf8'));
      const names = releaseArtifactNames(version);
      const dist = path.join(fixture, 'dist');
      fs.mkdirSync(dist);
      const appimage = path.join(dist, names.linuxAppImage);
      const feed = path.join(dist, names.linuxMetadata);
      const body = Buffer.alloc(256);
      body.write('\x7fELF\x02\x01\x01\x00AI\x02'); body.writeUInt16LE(62, 18);
      const map = deflateRawSync(JSON.stringify({ version: '2', files: [
        // Independent BLAKE2b-144 digest of the inert Type 2 body.
        { name: 'file', offset: 0, sizes: [256], checksums: ['fFLZWWMRPgWSznx2IAIMTjoD'] }
      ] }));
      const size = Buffer.alloc(4); size.writeUInt32BE(map.length);
      const original = Buffer.concat([body, map, size]);
      fs.writeFileSync(appimage, original);
      const generated = spawnSync('cargo', [
        '+1.95.0', 'run', '--quiet', '--release', '--locked', '--offline',
        '--manifest-path', path.join(source, 'crates/relai-appimage-feed/Cargo.toml'),
        '--', dist, version
      ], { encoding: 'utf8' });
      assert.equal(generated.status, 0, generated.error?.message ?? generated.stderr);
      const originalFeed = fs.readFileSync(feed);
      const run = (name, env) => {
        const output = path.join(fixture, 'outputs');
        fs.writeFileSync(output, '');
        const result = spawnSync('bash', ['-c', script(name)], {
          cwd: fixture, encoding: 'utf8', env: { ...process.env, ...env, GITHUB_OUTPUT: output }
        });
        assert.equal(result.error, undefined);
        return { ...result, receipt: fs.readFileSync(output, 'utf8') };
      };
      const measured = run(measureStep, {});
      assert.equal(measured.status, 0, measured.stderr);
      const digest = bytes => crypto.createHash('sha256').update(bytes).digest('hex');
      const hashes = Object.fromEntries(measured.receipt.split('\n').slice(0, 2).map(line => line.split('=')));
      assert.deepEqual(hashes, { appimage_sha256: digest(original), feed_sha256: digest(originalFeed) });
      const env = { VERSION: version, APPIMAGE_SHA256: hashes.appimage_sha256, FEED_SHA256: hashes.feed_sha256 };
      const accepted = run(confirmStep, env);
      assert.equal(accepted.status, 0, accepted.stderr);
      assert.equal(accepted.receipt, 'appimage=dist/' + names.linuxAppImage + '\nfeed=dist/' + names.linuxMetadata + '\n');
      for (const [file, bytes, reason] of [
        [appimage, original, /AppImage archive differs/],
        [feed, originalFeed, /AppImage updater feed differs/]
      ]) {
        const changed = Buffer.from(bytes);
        changed[changed.length >> 1] ^= 1;
        fs.writeFileSync(file, changed);
        const rejected = run(confirmStep, env);
        assert.notEqual(rejected.status, 0, 'changed producer bytes must not be attested');
        assert.match(rejected.stderr, reason);
        assert.equal(rejected.receipt, '');
        fs.writeFileSync(file, bytes);
      }
      assert.equal(run(confirmStep, { ...env, FEED_SHA256: '' }).status, 1);
      assert.equal(run(confirmStep, env).receipt, accepted.receipt);
    } finally {
      fs.rmSync(fixture, { recursive: true, force: true });
    }
  }

  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-updater-contract-'));
  const packageJson = JSON.parse(fs.readFileSync(new URL('../package.json', import.meta.url), 'utf8'));
  const canonicalNames = releaseArtifactNames(packageJson.version);
  const installer = canonicalNames.installer;
  const metadata = 'latest.yml';
  const checksums = 'SHA256SUMS.txt';
  const list = path.join(root, 'release-assets.txt');
  const bytes = Buffer.from('canonical installer bytes');
  
  function writeFixture({ listedInstaller = installer, metadataInstaller = installer, sha512Bytes = bytes, includeBlockmap = true, includeChecksum = true, version = packageJson.version } = {}) {
    fs.rmSync(root, { recursive: true, force: true });
    fs.mkdirSync(root, { recursive: true });
    fs.writeFileSync(path.join(root, listedInstaller), bytes);
    if (includeBlockmap) fs.writeFileSync(path.join(root, `${listedInstaller}.blockmap`), 'blockmap');
    const sha512 = crypto.createHash('sha512').update(sha512Bytes).digest('base64');
    fs.writeFileSync(path.join(root, metadata), `version: ${version}\nfiles:\n  - url: ${metadataInstaller}\n    sha512: ${sha512}\n    size: ${bytes.length}\npath: ${metadataInstaller}\nsha512: ${sha512}\n`);
    const sha256 = crypto.createHash('sha256').update(bytes).digest('hex');
    fs.writeFileSync(path.join(root, checksums), includeChecksum ? `${sha256}  ${listedInstaller}\n` : '');
    fs.writeFileSync(list, [listedInstaller, `${listedInstaller}.blockmap`, metadata, checksums].join('\n'));
  }
  
  const options = { directory: root, assetList: list, metadata, checksums };
  try {
    writeFixture();
    const report = verifyUpdaterArtifacts(options);
    assert.deepEqual(report.referencedArtifacts, [installer]);
  
    writeFixture({ listedInstaller: 'renamed-installer.exe' });
    assert.throws(() => verifyUpdaterArtifacts(options), /exact basename/,
      'same bytes under a different filename must fail');
  
    writeFixture({ sha512Bytes: Buffer.from('different bytes') });
    assert.throws(() => verifyUpdaterArtifacts(options), /SHA-512 mismatch/);
  
    writeFixture({ includeBlockmap: false });
    assert.throws(() => verifyUpdaterArtifacts(options), /blockmap is missing/i);
    assert.deepEqual(verifyUpdaterArtifacts({ ...options, requireBlockmaps: false }).referencedArtifacts, [installer]);
  
    writeFixture({ includeChecksum: false });
    assert.throws(() => verifyUpdaterArtifacts(options), /does not include/);
  
    // A feed with matching bytes and exact payload names can still tell clients
    // that an older version is current. Both the aggregate and platform gates reject it.
    writeFixture({ version: '0.0.0-stale-fixture' });
    assert.throws(() => verifyUpdaterArtifacts(options), /release version matching/);
    const body = fs.readFileSync(path.join(root, metadata), 'utf8').split('\n').slice(1).join('\n');
    const candidate = '9.8.7-rc.1';
    assert.deepEqual(parseLatestMetadata(`version: "${candidate}"\n${body}`, candidate).map(file => file.basename), [installer]);
    for (const header of ['', 'version: 9.8.7\n', `version: ${candidate}\nversion: ${candidate}\n`]) {
      assert.throws(() => parseLatestMetadata(header + body, candidate), /release version matching/);
    }
    const canonicalBytes = Buffer.from('platform-local canonical updater bytes');
    const canonicalSha512 = crypto.createHash('sha512').update(canonicalBytes).digest('base64');
    fs.rmSync(root, { recursive: true, force: true });
    fs.mkdirSync(root, { recursive: true });
    const { writeWindowsInstallerFeed } = await import('./helpers/windows-installer-feed.mjs');
    const { feed, writeMap, checksums: chunks } = writeWindowsInstallerFeed(root, packageJson.version, canonicalNames);
    const preflight = () => verifyPlatformUpdaterArtifacts({ directory: root, platform: 'win32' });
    assert.deepEqual(preflight().referencedArtifacts, [canonicalNames.installer],
      'platform-local Windows verification must validate updater metadata directly without a combined release asset list');
    const yaml = path.join(root, canonicalNames.metadata);
    for (const bad of [
      feed.replace(/^version: .+/m, 'version: 0.0.0-stale-fixture'),
      feed.replace('    size: 512', '    size: 513'),
      feed.replace('\nsha512: ', '\nsha512: changed'),
      feed + 'isAdminRightsRequired: true\n'
    ]) {
      fs.writeFileSync(yaml, bad);
      assert.throws(preflight, /Windows feed does not describe the exact artifact/);
    }
    fs.writeFileSync(yaml, feed.replace(/releaseDate: .+/, "releaseDate: '2026-02-30T00:00:00.000Z'"));
    assert.throws(preflight, /--verify-windows-feed/);
    fs.writeFileSync(yaml, feed);
    for (const bad of [{ offset: 1 }, { sizes: [256, 255] }]) {
      writeMap(bad);
      assert.throws(preflight, /block map does not describe the complete artifact/);
    }
    writeMap({ checksums: chunks.toReversed() });
    assert.throws(preflight, /block map does not describe the final installer/);
    fs.rmSync(path.join(root, canonicalNames.blockmap));
    assert.throws(() => verifyPlatformUpdaterArtifacts({ directory: root, platform: 'win32' }), /blockmap is missing/i);
  
    fs.rmSync(root, { recursive: true, force: true });
    fs.mkdirSync(root, { recursive: true });
    fs.writeFileSync(path.join(root, canonicalNames.linuxAppImage), canonicalBytes);
    fs.writeFileSync(path.join(root, canonicalNames.linuxMetadata), `version: ${packageJson.version}\nfiles:\n  - url: ${canonicalNames.linuxAppImage}\n    sha512: ${canonicalSha512}\n    size: ${canonicalBytes.length}\npath: ${canonicalNames.linuxAppImage}\nsha512: ${canonicalSha512}\n`);
    assert.throws(() => verifyPlatformUpdaterArtifacts({ directory: root, platform: 'linux' }),
      /expected a Linux x64 Type 2 AppImage/, 'a matching digest on arbitrary bytes is not an AppImage');
  
    writeFixture();
    fs.writeFileSync(path.join(root, 'sbom.cdx.json'), '{}\n');
    const invalidated = invalidateDerivedReleaseEvidence(root, '9.8.7').sort();
    assert.deepEqual(invalidated, [
      'SHA256SUMS.txt',
      'release-assets.txt',
      'sbom.cdx.json'
    ]);
    assert.equal(fs.existsSync(path.join(root, installer)), true);
    assert.equal(fs.existsSync(path.join(root, metadata)), true);
    assert.equal(fs.existsSync(path.join(root, checksums)), false);
    assert.equal(fs.existsSync(list), false);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
  
  console.log('Updater artifact exact-name and checksum contract tests passed.');
}
await case_updater_artifact_contract_unit();

// Formerly verify-fuses-arguments-unit.mjs
async function case_verify_fuses_arguments_unit() {
  const __m0 = await import("node:assert/strict");
    const assert = __m0.default;
  
    const __m1 = await import("node:fs");
    const fs = __m1.default;
  
    const __m2 = await import("node:path");
    const path = __m2.default;
  
    const __m3 = await import("node:url");
    const { fileURLToPath } = __m3;
  
  const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
  const source = fs.readFileSync(path.join(root, 'scripts', 'verify-fuses.mjs'), 'utf8');
  
  assert.match(source, /process\.argv\.slice\(2\)/, 'fuse wrapper must preserve explicit release-workflow arguments');
  assert.match(source, /args\[0\]/, 'fuse wrapper must preserve an explicit executable path after platform parsing');
  assert.match(source, /allowBuildCheck: true, platform/, 'local fuse verification must resolve the platform-specific current unpacked or build-check package');
  assert.match(source, /electron[\\', ]+scripts[\\', ]+verify-fuses\.js/, 'wrapper must delegate policy verification to the exact-binary verifier');
  
  console.log('Electron fuse verification wrapper argument and current-build resolution contracts passed.');
}
await case_verify_fuses_arguments_unit();

// Formerly verify-packaged-arguments-unit.mjs
async function case_verify_packaged_arguments_unit() {
  const __m0 = await import("node:assert/strict");
    const assert = __m0.default;
  
    const __m1 = await import("node:path");
    const path = __m1.default;
  
    const __m2 = await import("../scripts/packaged-directory.mjs");
    const { parsePackagedDirectoryArgument, resolvePackagedDirectory } = __m2;
  
  const cases = [
    'C:\\Users\\Kyne\\Rel.AI MCP',
    'C:\\Users\\Kyne\\Rel.AI MCP Ω',
    'D:\\RelAI',
    'C:\\Program Files\\Rel.AI MCP',
    'C:\\RelAI'
  ];
  for (const directory of cases) {
    assert.equal(parsePackagedDirectoryArgument(['--dir', directory]), directory);
    assert.equal(resolvePackagedDirectory('C:\\repo', ['--dir', directory], {
      platform: 'win32',
      cwd: 'C:\\repo'
    }), path.win32.normalize(directory));
  }
  assert.equal(parsePackagedDirectoryArgument([]), '');
  assert.throws(() => parsePackagedDirectoryArgument(['--dir']), /requires/);
  assert.throws(() => parsePackagedDirectoryArgument(['--dir', 'one', '--dir', 'two']), /only once/);
  
  console.log('Packaged verification preserves Windows paths with spaces and Unicode.');
}
await case_verify_packaged_arguments_unit();
