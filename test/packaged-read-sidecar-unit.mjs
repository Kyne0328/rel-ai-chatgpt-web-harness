import './packaged-read-ownership-unit.mjs';
import assert from 'node:assert/strict';
import crypto from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { list } from 'tar';
import { packPlugin } from '../scripts/pack-plugin.mjs';
import { verifyPackedReadSidecar } from '../scripts/packaged-read-sidecar.mjs';

const temp = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-package-native-read-unit-'));
const source = path.join(temp, 'source');
const toolchainBin = process.argv[2];
const archivedPath = 'bin/relai-native/linux-x64';
const name = 'relai-mcp-read';

function put(relative, body) {
  const file = path.join(source, relative);
  fs.mkdirSync(path.dirname(file), { recursive: true });
  fs.writeFileSync(file, body);
}

try {
  put('package.json', JSON.stringify({ name: 'relai-package-native-read-unit', version: '0.0.0',
    private: true, bin: { 'rel-ai-mcp': 'bin/rel-ai-mcp.js' }, files: ['bin/'], bundleDependencies: [] }));
  put('package-lock.json', JSON.stringify({ lockfileVersion: 3, packages: {} }));
  put('bin/rel-ai-mcp.js', '#!/usr/bin/env node\nthrow Error("test never runs the installed CLI");\n');
  fs.mkdirSync(path.join(source, 'node_modules'));
  // Even this synthetic package must compile the real, dependency-closed WASM modules.
  for (const crate of ['relai-work-history', 'relai-work-history-wasm', 'relai-work-summary',
    'relai-review-presentation', 'relai-review-presentation-wasm', 'relai-review-replay', 'relai-review-replay-wasm',
    'relai-diagnostics-presentation', 'relai-diagnostics-presentation-wasm',
    'relai-exact-replace', 'relai-exact-replace-wasm', 'relai-config-domain', 'relai-ordinary-read', 'relai-read-action', 'relai-read-selection-wasm', 'relai-snapshot', 'relai-process-records', 'relai-process-records-wasm', 'relai-search-ranking-wasm', 'relai-git-status-receipt']) {
    const inputs = ['Cargo.toml', 'Cargo.lock', 'src', ...(crate.endsWith('-wasm') || ['relai-snapshot', 'relai-git-status-receipt'].includes(crate) ? ['build.rs'] : [])];
    for (const input of inputs) fs.cpSync(new URL(`../crates/${crate}/${input}`, import.meta.url),
      path.join(source, 'crates', crate, input), { recursive: true });
  }
  // A stale checkout artifact must be ignored; the archive must contain only the rebuilt bytes.
  put('bin/relai-native/work-history/project.wasm', 'not the compiled module');
  put('bin/relai-native/git-review/project.wasm', 'not the compiled review module');
  put('bin/relai-native/diagnostics/project.wasm', 'not the compiled diagnostics module');
  put('bin/relai-native/exact-replace/project.wasm', 'not the compiled replace module');
  put('bin/relai-native/dashboard-placement/project.wasm', 'desktop only');
  put('bin/relai-native/tunnel-recovery/project.wasm', 'desktop only');
  put('bin/relai-native/desktop-backend/relai-mcp', 'desktop only');
  put('bin/relai-native/unowned-fixture/stale.bin', 'not owned by any active builder');
  put('bin/relai-native/read-selection/project.wasm', 'not the compiled selection module');
  put('bin/relai-native/snapshot/project.wasm', 'not the compiled snapshot module');
  put('bin/relai-native/process-list/project.wasm', 'not the compiled process list module');
  put('bin/relai-native/search-ranking/project.wasm', 'not the compiled search ranking module');
  const ordinary = packPlugin({ rootDir: source, destination: path.join(temp, 'ordinary') });
  assert.equal(ordinary.nativeRead, undefined);
  assert.equal(ordinary.nativeAction, undefined);
  for (const receipt of [ordinary.workHistoryWasm, ordinary.reviewPresentationWasm, ordinary.diagnosticsPresentationWasm,
    ordinary.exactReplaceWasm, ordinary.readSelectionWasm, ordinary.snapshotWasm, ordinary.processListWasm, ordinary.searchRankingWasm, ordinary.reviewReplayWasm, ordinary.gitStatusWasm]) {
    assert.equal(receipt.abiVersion, receipt === ordinary.diagnosticsPresentationWasm ? 2 : 1);
    assert.match(receipt.sha256, /^[a-f0-9]{64}$/);
    assert.equal(ordinary.files.filter(f => f.path === receipt.assetPath && f.size === receipt.size).length, 1);
  }
  assert.equal(ordinary.files.filter(entry => entry.path.startsWith(archivedPath)).length, 0);
  assert.equal(ordinary.files.some(entry => /^bin\/relai-native\/(?:dashboard-placement|tunnel-recovery|desktop-backend)\//u.test(entry.path)), false);
  assert.equal(ordinary.files.some(entry => entry.path.startsWith('bin/relai-native/unowned-fixture/')), false);
  verifyPackedReadSidecar(ordinary.artifactPath, null);

  fs.unlinkSync(path.join(source, 'bin/relai-native/work-history/project.wasm'));
  fs.unlinkSync(path.join(source, 'bin/relai-native/git-review/project.wasm'));
  fs.unlinkSync(path.join(source, 'bin/relai-native/diagnostics/project.wasm'));
  fs.unlinkSync(path.join(source, 'bin/relai-native/exact-replace/project.wasm'));
  const manifest = fs.readFileSync(path.join(source, 'package.json'), 'utf8');
  put('package.json', JSON.stringify({ ...JSON.parse(manifest), files: ['bin/rel-ai-mcp.js'] }));
  assert.throws(() => packPlugin({ rootDir: source, destination: path.join(temp, 'missing-work-history') }),
    /Required Work History module missing from npm archive/);
  assert.equal(fs.existsSync(path.join(temp, 'missing-work-history')), false);
  put('package.json', JSON.stringify({ ...JSON.parse(manifest),
    files: ['bin/rel-ai-mcp.js', 'bin/relai-native/work-history/project.wasm'] }));
  assert.throws(() => packPlugin({ rootDir: source, destination: path.join(temp, 'missing-git-review') }),
    /Required Git Review module missing from npm archive/);
  assert.equal(fs.existsSync(path.join(temp, 'missing-git-review')), false);
  put('package.json', JSON.stringify({ ...JSON.parse(manifest),
    files: ['bin/rel-ai-mcp.js', 'bin/relai-native/work-history/project.wasm', 'bin/relai-native/git-review/project.wasm'] }));
  assert.throws(() => packPlugin({ rootDir: source, destination: path.join(temp, 'missing-diagnostics') }),
    /Required Diagnostics module missing from npm archive/);
  assert.equal(fs.existsSync(path.join(temp, 'missing-diagnostics')), false);
  put('package.json', JSON.stringify({ ...JSON.parse(manifest),
    files: ['bin/rel-ai-mcp.js', 'bin/relai-native/work-history/project.wasm', 'bin/relai-native/git-review/project.wasm',
      'bin/relai-native/diagnostics/project.wasm'] }));
  assert.throws(() => packPlugin({ rootDir: source, destination: path.join(temp, 'missing-exact-replace') }),
    /Required Exact Replace module missing from npm archive/);
  assert.equal(fs.existsSync(path.join(temp, 'missing-exact-replace')), false);
  put('package.json', JSON.stringify({ ...JSON.parse(manifest),
    files: ['bin/rel-ai-mcp.js', ...[ordinary.workHistoryWasm, ordinary.reviewPresentationWasm,
      ordinary.diagnosticsPresentationWasm, ordinary.exactReplaceWasm].map(item => item.assetPath)] }));
  assert.throws(() => packPlugin({ rootDir: source, destination: path.join(temp, 'missing-selection') }),
    /Required Read Selection module missing from npm archive/);
  assert.equal(fs.existsSync(path.join(temp, 'missing-selection')), false);
  put('package.json', JSON.stringify({ ...JSON.parse(manifest),
    files: ['bin/rel-ai-mcp.js', ...[ordinary.workHistoryWasm, ordinary.reviewPresentationWasm,
      ordinary.diagnosticsPresentationWasm, ordinary.exactReplaceWasm, ordinary.readSelectionWasm].map(item => item.assetPath)] }));
  assert.throws(() => packPlugin({ rootDir: source, destination: path.join(temp, 'missing-snapshot') }),
    /Required Snapshot module missing from npm archive/);
  assert.equal(fs.existsSync(path.join(temp, 'missing-snapshot')), false);
  put('package.json', JSON.stringify({ ...JSON.parse(manifest),
    files: ['bin/rel-ai-mcp.js', ...[ordinary.workHistoryWasm, ordinary.reviewPresentationWasm,
      ordinary.diagnosticsPresentationWasm, ordinary.exactReplaceWasm, ordinary.readSelectionWasm,
      ordinary.snapshotWasm].map(item => item.assetPath)] }));
  assert.throws(() => packPlugin({ rootDir: source, destination: path.join(temp, 'missing-process-list') }),
    /Required Process List module missing from npm archive/);
  assert.equal(fs.existsSync(path.join(temp, 'missing-process-list')), false);
  put('package.json', manifest);

  put(`${archivedPath}/${name}`, 'not a trusted built native artifact');
  assert.throws(() => packPlugin({ rootDir: source, destination: path.join(temp, 'rogue') }),
    /refusing a sidecar copied from the source tree/);
  assert.equal(fs.existsSync(path.join(temp, 'rogue')), false);
  fs.rmSync(path.join(source, 'bin', 'relai-native'), { recursive: true });

  if (toolchainBin) {
    // The packaging layer is checked with an inert synthetic crate; this test
    // never executes the binary or claims it is the product Read sidecar.
    for (const binary of [name, 'relai-mcp']) {
      put(`crates/${binary}/Cargo.toml`, `[package]\nname = "${binary}"\nversion = "0.0.0"\nedition = "2024"\n`);
      put(`crates/${binary}/Cargo.lock`, `version = 4\n\n[[package]]\nname = "${binary}"\nversion = "0.0.0"\n`);
      put(`crates/${binary}/src/main.rs`, 'fn main() {}\n');
    }
    // Native staging always selects Exec. The presence of src/ also brings
    // the Snapshot, History, Process List, Process Read and Replay selectors. Supply the exact
    // checked-in inputs without executing anything from this inert package.
    const effects = ['src/mcp/installedWorkHistoryOwnership.js', 'src/tools/legacyHistoryProjection.js',
      'src/mcp/installedGoalStatusOwnership.js', 'src/tools/legacyGoalStatus.js',
      'src/mcp/installedGoalPauseOwnership.js', 'src/tools/legacyGoalPause.js',
      'src/mcp/installedGoalStopOwnership.js', 'src/tools/legacyGoalStop.js',
      'src/mcp/installedGoalResumeOwnership.js', 'src/tools/legacyGoalResume.js',
      'src/mcp/installedGoalUpdateOwnership.js', 'src/tools/legacyGoalUpdate.js',
      'src/mcp/installedWorkResultOwnership.js', 'src/tools/legacyOperationResult.js',
      'src/mcp/installedWorkStatusOwnership.js', 'src/tools/legacyWorkStatus.js',
      'src/nativeOrdinaryRead.js', 'src/contracts/mcp.ts', 'src/mcp/principal.ts', 'src/mcp/contracts.ts',
      'src/mcp/installedWorkBeginOwnership.js', 'src/tools/legacyWorkBegin.js',
      'src/mcp/installedWorkPlanOwnership.js', 'src/tools/legacyWorkPlan.js',
      'src/mcp/installedWorkContextOwnership.js', 'src/tools/legacyWorkContext.js',
      'src/mcp/installedWorkStopOwnership.js', 'src/tools/legacyWorkStop.js',
      'src/mcp/installedWorkCancelOwnership.js', 'src/tools/legacyWorkCancel.js',
      'src/mcp/installedWorkFinishOwnership.js', 'src/tools/legacyWorkFinish.js',
      'src/bridge/execOwner.js', 'src/isolatedExecution.js', 'src/tools/workHistoryProjection.js',
      'src/mcp/installedSnapshotOwnership.js', 'src/bridge/snapshot.js', 'src/bridge/snapshotManifests.js',
      'src/mcp/installedProcessListOwnership.js', 'src/bridge/legacyProcessList.js',
      'src/mcp/installedProcessReadOwnership.js', 'src/bridge/legacyProcessRead.js',
      'src/mcp/installedProcessWriteOwnership.js', 'src/bridge/legacyProcessWrite.js',
      'src/mcp/installedProcessStartOwnership.js', 'src/bridge/legacyProcessStart.js',
      'src/mcp/installedProcessStopOwnership.js', 'src/bridge/legacyProcessStop.js',
      'src/durableState.ts', 'src/mcp/installedReplayOwnership.js', 'src/reviewCheckpointIssuer.js', 'src/legacyReviewReplay.js',
      'src/bridge/legacyNativeReplay.js', 'src/bridge/legacyPublicDiff.js', 'src/bridge/legacyTidyRun.js', 'src/bridge/legacyTidyPlan.js',
      'src/bridge/reviewReplayChecksum.js'];
    for (const file of effects) put(file, fs.readFileSync(new URL('../' + file, import.meta.url)));
    put('src/tools/history.ts', 'export function workspaceHistory() { throw Error("synthetic history must not run"); }\n');
    put('src/mcp/installedRustActions.ts', 'export function invokeInstalledGoalStatus() { throw Error("synthetic owner must not run"); }\nexport function invokeInstalledWorkHistory() { throw Error("synthetic owner must not run"); }\n'
      + 'export function invokeInstalledGoalPause() { throw Error("synthetic owner must not run"); }\n'
      + 'export function invokeInstalledGoalStop() { throw Error("synthetic owner must not run"); }\n'
      + 'export function invokeInstalledGoalResume() { throw Error("synthetic owner must not run"); }\n'
      + 'export function invokeInstalledGoalUpdate() { throw Error("synthetic owner must not run"); }\n'
      + 'export function invokeInstalledWorkStatus() { throw Error("synthetic owner must not run"); }\n'
      + 'export function invokeInstalledWorkBegin() { throw Error("synthetic owner must not run"); }\n'
      + 'export function invokeInstalledWorkPlan() { throw Error("synthetic owner must not run"); }\n'
      + 'export function invokeInstalledWorkContext() { throw Error("synthetic owner must not run"); }\n'
      + 'export function invokeInstalledProcessWrite() { throw Error("synthetic owner must not run"); }\n'
      + 'export function invokeInstalledProcessStart() { throw Error("synthetic owner must not run"); }\n'
      + 'export function invokeInstalledProcessStop() { throw Error("synthetic owner must not run"); }\n'
      + 'export function invokeInstalledWorkStop() { throw Error("synthetic owner must not run"); }\n'
      + 'export function invokeInstalledWorkCancel() { throw Error("synthetic owner must not run"); }\n'
      + 'export function invokeInstalledWorkFinish() { throw Error("synthetic owner must not run"); }\n'
      + 'export function invokeInstalledWorkResult() { throw Error("synthetic owner must not run"); }\n');
    put('package.json', JSON.stringify({ ...JSON.parse(manifest), files: ['bin/', 'src/'] }));
    const candidate = packPlugin({ rootDir: source, destination: path.join(temp, 'native'), nativeReadToolchainBin: toolchainBin });
    assert.deepEqual(Object.keys(candidate.nativeRead).sort(),
      ['arch', 'binary', 'platform', 'protocol', 'schemaVersion', 'sha256', 'size']);
    assert.equal(candidate.nativeRead.binary, name);
    assert.equal(candidate.nativeRead.schemaVersion, 1);
    assert.equal(candidate.nativeRead.protocol, 6);
    assert.match(candidate.nativeRead.sha256, /^[0-9a-f]{64}$/);
    assert.equal(candidate.nativeAction.binary, 'relai-mcp');
    assert.equal(candidate.nativeAction.protocol, 2);
    assert.match(candidate.nativeAction.sha256, /^[a-f0-9]{64}$/);
    assert.equal(candidate.installedExecOwnership.selected, true);
    assert.equal(candidate.installedSnapshotOwnership.selected, true);
    assert.equal(candidate.installedGoalStatusOwnership.selected, true);
    assert.equal(candidate.installedGoalPauseOwnership.selected, true);
    assert.equal(candidate.installedGoalStopOwnership.selected, true);
    assert.equal(candidate.installedGoalResumeOwnership.selected, true);
    assert.equal(candidate.installedGoalUpdateOwnership.selected, true);
    assert(!candidate.files.some(entry => entry.path === 'src/tools/legacyGoalStatus.js'));
    assert(!candidate.files.some(entry => entry.path === 'src/tools/legacyGoalPause.js'));
    assert(!candidate.files.some(entry => entry.path === 'src/tools/legacyGoalStop.js'));
    assert(!candidate.files.some(entry => entry.path === 'src/tools/legacyGoalResume.js'));
    assert(!candidate.files.some(entry => entry.path === 'src/tools/legacyGoalUpdate.js'));
    assert.equal(candidate.installedWorkResultOwnership.selected, true);
    assert.equal(candidate.installedWorkStatusOwnership.selected, true);
    assert.equal(candidate.installedWorkBeginOwnership.selected, true);
    assert.equal(candidate.installedWorkPlanOwnership.selected, true);
    assert.equal(candidate.installedWorkContextOwnership.selected, true);
    assert.equal(candidate.installedWorkStopOwnership.selected, true);
    assert.equal(candidate.installedWorkCancelOwnership.selected, true);
    assert.equal(candidate.installedWorkFinishOwnership.selected, true);
    assert.equal(candidate.files.some(({path}) => path === 'src/tools/legacyOperationResult.js'),false);
    assert.equal(candidate.files.some(({path}) => path === 'src/tools/legacyWorkStatus.js'),false);
    const summaryAdapter = [];
    list({file:candidate.artifactPath,sync:true,strict:true,
      filter:entry => entry === 'package/src/nativeOrdinaryRead.js',
      onReadEntry(entry) { entry.on('data',chunk => summaryAdapter.push(chunk)); }});
    const sharedHelper = Buffer.concat(summaryAdapter).toString('utf8');
    assert.match(sharedHelper,/function withPinnedRetainedSource\b/);
    assert.match(sharedHelper,/\bfunction readAdmittedNativeProjectSkill\b/,'an unselected Read keeps its stock named-skill effect');
    assert.doesNotMatch(sharedHelper,/\b(?:nativeWorkSummaryAvailable|projectNativeWorkSummary|workSummary)\b/);
    assert.equal(candidate.files.some(({path}) => path === 'src/tools/legacyWorkBegin.js'),false);
    assert.equal(candidate.files.some(({path}) => path === 'src/tools/legacyWorkPlan.js'),false);
    assert.equal(candidate.files.some(({path}) => path === 'src/tools/legacyWorkContext.js'),false);
    assert.equal(candidate.files.some(({path}) => path === 'src/tools/legacyWorkStop.js'),false);
    assert.equal(candidate.files.some(({path}) => path === 'src/tools/legacyWorkCancel.js'),false);
    assert.equal(candidate.files.some(({path}) => path === 'src/tools/legacyWorkFinish.js'),false);
    assert.equal(candidate.installedWorkHistoryOwnership.selected, true);
    assert.equal(candidate.installedProcessListOwnership.selected, true);
    assert.equal(candidate.installedProcessReadOwnership.selected, true);
    assert.equal(candidate.installedProcessWriteOwnership.selected, true);
    assert.equal(candidate.installedProcessStartOwnership.selected, true);
    assert.equal(candidate.installedProcessStopOwnership.selected, true);
    assert(!candidate.files.some(entry => entry.path === 'src/bridge/legacyProcessWrite.js'));
    assert(!candidate.files.some(entry => entry.path === 'src/bridge/legacyProcessStart.js'));
    assert(!candidate.files.some(entry => entry.path === 'src/bridge/legacyProcessStop.js'));
    assert.equal(candidate.installedReplayOwnership.selected, true);
    assert.equal(candidate.reviewReplayWasm, undefined);
    assert(!candidate.files.some(({path}) => path === 'src/bridge/reviewReplayChecksum.js' ||
      path.startsWith('bin/relai-native/review-replay/')));
    const receipts = { nativeRead: candidate.nativeRead, nativeAction: candidate.nativeAction,
      installedExecOwnership: candidate.installedExecOwnership, installedSnapshotOwnership: candidate.installedSnapshotOwnership,
      installedGoalStatusOwnership: candidate.installedGoalStatusOwnership,
      installedGoalPauseOwnership: candidate.installedGoalPauseOwnership,
      installedGoalStopOwnership: candidate.installedGoalStopOwnership,
      installedGoalResumeOwnership: candidate.installedGoalResumeOwnership,
      installedGoalUpdateOwnership: candidate.installedGoalUpdateOwnership,
      installedWorkHistoryOwnership: candidate.installedWorkHistoryOwnership,
      installedWorkResultOwnership: candidate.installedWorkResultOwnership,
      installedWorkStatusOwnership: candidate.installedWorkStatusOwnership,
      installedWorkBeginOwnership: candidate.installedWorkBeginOwnership,
      installedWorkPlanOwnership: candidate.installedWorkPlanOwnership,
      installedWorkContextOwnership: candidate.installedWorkContextOwnership,
      installedWorkStopOwnership: candidate.installedWorkStopOwnership,
      installedWorkCancelOwnership: candidate.installedWorkCancelOwnership,
      installedWorkFinishOwnership: candidate.installedWorkFinishOwnership,
      installedProcessListOwnership: candidate.installedProcessListOwnership,
      installedProcessReadOwnership: candidate.installedProcessReadOwnership,
      installedProcessWriteOwnership: candidate.installedProcessWriteOwnership,
      installedProcessStartOwnership: candidate.installedProcessStartOwnership,
      installedProcessStopOwnership: candidate.installedProcessStopOwnership,
      installedReplayOwnership: candidate.installedReplayOwnership };
    assert.deepEqual(candidate.files.filter(entry => entry.path.startsWith(archivedPath)).map(entry => entry.path).sort(),
      ['installed-actions.json', 'manifest.json', 'relai-mcp', name].map(entry => `${archivedPath}/${entry}`));
    assert.equal(candidate.files.some(entry => entry.path.includes('.native-read-target')), false);
    verifyPackedReadSidecar(candidate.artifactPath, receipts);
    assert.throws(() => verifyPackedReadSidecar(candidate.artifactPath, null), /unexpected native Read/);
    assert.throws(() => verifyPackedReadSidecar(candidate.artifactPath,
      { ...receipts, nativeAction: { ...candidate.nativeAction, sha256: '0'.repeat(64) } }), /executable.*SHA-256 mismatch/);
    assert.throws(() => verifyPackedReadSidecar(candidate.artifactPath,
      { ...receipts, nativeRead: { ...candidate.nativeRead, protocol: 5 } }), /manifest.*SHA-256 mismatch/);
    console.log(JSON.stringify({ nativePack: true, ordinaryPack: true, rejectedSourceArtifact: true,
      tamperRejected: true, wrongProtocolRejected: true, archivedSidecar: candidate.nativeRead, archivedCanonicalOwner: candidate.nativeAction,
      artifactSha256: crypto.createHash('sha256').update(fs.readFileSync(candidate.artifactPath)).digest('hex'),
      installed: false, executedSidecar: false }));
  } else {
    console.log(JSON.stringify({ nativePack: false, ordinaryPack: true, rejectedSourceArtifact: true, installed: false }));
  }
} finally {
  fs.rmSync(temp, { recursive: true, force: true });
}
