// Linux x64, from the repository root:
//   npm install --offline --ignore-scripts --prefix "$THROWAWAY_PREFIX" "$TARBALL" [audited local dependencies]
//   node test/installed-read-acceptance.mjs "$THROWAWAY_PREFIX" "$TARBALL" "$TARBALL_SHA256" "$HELPER_SHA256"
// For the ordinary package built without a native helper, use --no-native in place of HELPER_SHA256.
// This test only reads the installed package; it creates and owns its separate fixture profile.
import assert from 'node:assert/strict';
import { installedGoalStatus } from './helpers/installed-goal-status.mjs';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import readline from 'node:readline';
import { createHash } from 'node:crypto';
import { spawn } from 'node:child_process';
import { pathToFileURL } from 'node:url';
import { installedStdioRpc } from './helpers/http-mcp.mjs';
import { installedReadSelection } from './helpers/installed-read-selection.mjs';
import { installedExactReplace } from './helpers/installed-exact-replace.mjs';
import { assertChecksOwnerUnavailable, installedChecks, installedUiStop, installedBrowserStatus, installedComputerStatus, installedComputerStop, installedComputerAppMembership, installedInspectActions, observeInstalledTypeScript, observeInstalledRelatedGit } from './helpers/installed-checks.mjs';
import { assertDiagnosticsOwnerUnavailable, installedDiagnostics } from './helpers/installed-diagnostics.mjs';
import { installedGitReview } from './helpers/installed-git-review.mjs';
import { installedWorkHistory } from './helpers/installed-work-history.mjs';
import { installedWorkSummary } from './helpers/installed-work-summary.mjs';
import { installedConfiguredHttp, installedHttpHealthProbe } from './helpers/installed-http-health-probe.mjs';
import { checkInstalledProcessWrite } from './helpers/installed-process-write.mjs';
import { assertListOwnerUnavailable, checkInstalledProcessRead, installedProcessList, seedInstalledProcessList } from './helpers/installed-process-list.mjs';
import { installedReviewReplay, assertReplayVerifierCalls } from './helpers/installed-review-replay.mjs';
import { observeInstalledBegin, waitForInstalledStage2Dispatch, detectInstalledStage2Artifact, assertInstalledExecUnavailable, assertInstalledExecCancellation, assertInstalledWorkResult,
  observeInstalledExecutableDescriptors } from './helpers/http-test-server.mjs';

const [prefixArg, archive, packageSha256, helperProof, ...extra] = process.argv.slice(2);
const noNative = helperProof === '--no-native';
const helperSha256 = noNative ? null : helperProof;
assert(!extra.length && [prefixArg, archive].every(value => value && path.isAbsolute(value)),
  'supply absolute throwaway npm prefix and local tgz, then expected tgz and helper SHA-256');
assert(/^[a-f0-9]{64}$/.test(packageSha256) && (noNative || /^[a-f0-9]{64}$/.test(helperSha256)));
assert(process.platform === 'linux' && process.arch === 'x64', 'this native acceptance targets Linux x64');

const prefix = fs.realpathSync(prefixArg);
const modules = path.join(prefix, 'node_modules');
const packageRoot = path.join(modules, 'rel-ai-mcp');
const entry = path.join(modules, '.bin', 'rel-ai-mcp');
const digest = bytes => createHash('sha256').update(bytes).digest('hex');
const sha256 = createHash('sha256'), sha512 = createHash('sha512');

// This is assertion mode only. It never selects a Rust route or changes the
// installed launcher. Ordinary Node packages return a deferred record, while
// an actually switched package must fail closed when its canonical binary is
// withheld rather than redeeming through the old JavaScript owner.
async function checkInstalledCanonicalUnavailable({ rpc, project, stage2Artifact, observations, otherLaunches,
  stage2DispatchEvidence = null, witnessedOwners, assertPerRequestStage2Dispatch, checkExecLoss }) {
  const deferred = { status:'deferred', normalReadBinding:false,
    reason:'installed public selector is not switched' };
  if (!stage2Artifact) {
    await checkExecLoss();
    return deferred;
  }
  const canonical = stage2Artifact.binaryPath;
  const withheld = `${canonical}.acceptance-withheld-${process.pid}`;
  const canonicalInfo = fs.lstatSync(canonical, { bigint:true });
  assert(canonicalInfo.isFile() && (canonicalInfo.mode & 0o111n) !== 0n
    && (canonicalInfo.mode & 0o022n) === 0n,
  'canonical executable must be a regular non-writable installed file');
  const canonicalSha256 = digest(fs.readFileSync(canonical));
  assert.equal(canonicalSha256, stage2Artifact.serviceSha256,
    'canonical executable digest must match the independently measured release artifact');
  assert(!fs.existsSync(withheld), 'canonical negative fixture path unexpectedly exists');

  const artifactName = 'rust-issued-artifact.bin';
  const artifactBytes = Buffer.from('Rust-issued private artifact\n', 'utf8');
  const issueDispatchStart = stage2DispatchEvidence?.length ?? 0;
  const artifactLaunchStart = witnessedOwners.length;
  fs.writeFileSync(path.join(project, artifactName), artifactBytes, { mode:0o600, flag:'wx' });
  const issued = await rpc(901, 'tools/call', { name:'relai_read', arguments:{
    workspace:'acceptance', paths:[artifactName], asResource:true, guidanceMode:'none'
  } });
  assert.equal(issued.result?.isError, false,
    'the active Rust Read owner must issue the artifact before the unavailable-owner negative');
  const link = issued.result?.content?.find(item => item?.type === 'resource_link');
  assert.ok(link?.uri, 'the active Rust Read owner did not issue a resource link');
  assert.equal(issued.result?.structuredContent?.items?.[0]?.resourceUri, link.uri);
  const issueDispatchEvidence = await assertPerRequestStage2Dispatch(issueDispatchStart, 'artifact issue');
  const redeemDispatchStart = stage2DispatchEvidence.length;
  const redeemed = await rpc(902, 'resources/read', { uri:link.uri });
  assert.equal(redeemed.error, undefined, JSON.stringify(redeemed));
  assert.deepEqual(Buffer.from(redeemed.result?.contents?.[0]?.blob || '', 'base64'), artifactBytes,
    'the Rust-issued artifact did not redeem before withholding the canonical owner');
  assert.deepEqual(witnessedOwners.slice(artifactLaunchStart),['canonical','canonical'],
    'both artifact issue and redemption must use the measured canonical executable');

  const redeemDispatchEvidence = await assertPerRequestStage2Dispatch(redeemDispatchStart, 'artifact redemption', 'resources/read');
  const observationsBefore = observations.length;
  const otherLaunchesBefore = otherLaunches.length;
  fs.renameSync(canonical, withheld);
  try {
    const moved = fs.lstatSync(withheld, { bigint:true });
    assert.deepEqual([moved.dev,moved.ino], [canonicalInfo.dev,canonicalInfo.ino],
      'the negative must withhold the exact previously measured executable');
    const unavailable = await rpc(903, 'resources/read', { uri:link.uri });
    assert.equal(unavailable.result, undefined,
      'an issued Rust artifact must not be redeemed by the legacy JavaScript resource owner');
    assert.equal(unavailable.error?.message,
      'The installed native action could not complete this request.',
      'canonical artifact loss must map to the installed native refusal');
    const unavailableRead = await rpc(904, 'tools/call', { name:'relai_read', arguments:{
      workspace:'acceptance', paths:[artifactName], asResource:true, guidanceMode:'none'
    } });
    assert(unavailableRead.error || unavailableRead.result?.isError,
      'same-package public Read must deny when its canonical executable is withheld');
    assert.equal(unavailableRead.result?.structuredContent?.resourceLink,undefined);
    assert(!unavailableRead.result?.content?.some(item => item?.type === 'resource_link'));
    const unavailableFile = await rpc(905, 'tools/call', { name:'relai_read', arguments:{
      workspace:'acceptance', paths:[artifactName], guidanceMode:'none'
    } });
    assert(unavailableFile.error || unavailableFile.result?.isError);
    assert.equal(unavailableFile.result?.structuredContent?.items,undefined);
    const deniedCompose = await rpc(986,'tools/call',{name:'relai_compose',arguments:{
      workspace:'acceptance',code:"const read = await tools.relai_read({paths:['rust-issued-artifact.bin']}); text(read);"
    }});
    assert.equal(deniedCompose.result?.isError,true);
    const lost = deniedCompose.result.structuredContent;
    assert.equal(lost.errorCode,'NATIVE_ACTION_UNAVAILABLE');
    for (const key of ['calls','outputs','compositionId','compositionOutputRef']) assert(!Object.hasOwn(lost,key));
    await checkExecLoss();
    assert.equal(observations.length, observationsBefore,
      'Read and artifact redemption after canonical loss must not launch a fallback');
    assert.equal(otherLaunches.length, otherLaunchesBefore,
      'artifact redemption after canonical loss must not launch another legacy owner');
    return { status:'passed', normalReadBinding:true, canonicalUnavailable:true,
      canonicalSha256, usedLegacyFallback:false, rustArtifactIssued:true, readDenied:true,
      rustArtifactRedeemDenied:true, artifactLegacyFallback:false, composeDenied:true,
      artifactDispatchEvidence:{issue:issueDispatchEvidence, redeem:redeemDispatchEvidence} };
  } finally {
    if (fs.existsSync(withheld)) fs.renameSync(withheld, canonical);
    assert.equal(digest(fs.readFileSync(canonical)), canonicalSha256,
      'canonical negative fixture did not restore the measured executable');
  }
}
for await (const bytes of fs.createReadStream(archive)) { sha256.update(bytes); sha512.update(bytes); }
assert.equal(sha256.digest('hex'), packageSha256, 'candidate tar digest mismatch');
const lock = JSON.parse(fs.readFileSync(path.join(modules, '.package-lock.json')));
const installed = lock.packages['node_modules/rel-ai-mcp'];
assert(installed?.resolved?.startsWith('file:') && !installed.link, 'not a local archive npm install');
assert.equal(installed.integrity, 'sha512-' + sha512.digest('base64'), 'npm installed archive integrity mismatch');
assert(fs.lstatSync(entry).isSymbolicLink(), 'use the default npm launcher');
assert.equal(fs.realpathSync(entry), path.join(packageRoot, 'bin', 'rel-ai-mcp.js'));
let normalWorkBegin = false;
let normalGoalStatus = false;
let normalGoalPause = false;
let normalGoalStop = false;
let normalGoalResume = false;
let normalGoalUpdate = false;
let normalReadBinding = false, normalListBinding = false, normalProcessReadBinding = false, normalProcessWriteBinding = false, normalProcessStartBinding = false, normalProcessStopBinding = false, normalReplayBinding = false, normalHistoryBinding = false;
if (!noNative) {
  const bindingModule = path.join(packageRoot, 'src', 'mcp', 'installedRustActions.runtime.js');
  if (fs.lstatSync(bindingModule, { throwIfNoEntry:false })) {
    try {
      const installedBindings = await import(pathToFileURL(bindingModule).href);
      normalReadBinding = installedBindings.isInstalledRustBinding?.('relai_read') === true;
      normalListBinding = installedBindings.isInstalledRustBinding?.('relai_process',{action:'list'}) === true;
      normalProcessReadBinding = installedBindings.isInstalledRustBinding?.('relai_process',{action:'read'}) === true;
      normalProcessWriteBinding = installedBindings.isInstalledRustBinding?.('relai_process',{action:'write'}) === true;
      normalProcessStartBinding = installedBindings.isInstalledRustBinding?.('relai_process',{action:'start'}) === true;
      normalProcessStopBinding = installedBindings.isInstalledRustBinding?.('relai_process',{action:'stop'}) === true;
      normalReplayBinding = installedBindings.isInstalledRustBinding?.('relai_changes',{action:'replay'}) === true;
      normalHistoryBinding = installedBindings.hasInstalledWorkHistory?.() === true;
      normalWorkBegin = installedBindings.hasInstalledWorkBegin?.() === true;
      normalGoalStatus = installedBindings.hasInstalledGoalStatus?.() === true;
      normalGoalPause = installedBindings.hasInstalledGoalPause?.() === true;
      normalGoalStop = installedBindings.hasInstalledGoalStop?.() === true;
      normalGoalResume = installedBindings.hasInstalledGoalResume?.() === true;
      normalGoalUpdate = installedBindings.hasInstalledGoalUpdate?.() === true;
    } catch { normalReadBinding = false; }
  }
}
if (!noNative) assert(normalListBinding, 'the normal Linux archive must select Process List');
if (!noNative) assert(normalProcessReadBinding, 'the normal Linux archive must select Process Read');
if (!noNative) assert(normalProcessWriteBinding, 'the normal Linux archive must select Process Write');
if (!noNative) assert(normalProcessStartBinding, 'the normal Linux archive must select Process Start');
if (!noNative) assert(normalProcessStopBinding, 'the normal Linux archive must select Process Stop');
const stage2Artifact = detectInstalledStage2Artifact({ packageRoot, archive, archiveSha256:packageSha256,
  readBindingEnabled:normalReadBinding });
if (stage2Artifact) {
  for (const relative of ['src/core/desktopGitVersionProbe.js','src/http/desktop-project-rust-bridge.js',
    'src/contracts/desktop.ts','src/contracts/desktop.runtime.js']) {
    assert.equal(fs.lstatSync(path.join(packageRoot,relative),{throwIfNoEntry:false}),undefined,
      'the ordinary standalone Linux install retained an Electron-only bridge: ' + relative);
  }
}
const execArtifact = noNative ? null : stage2Artifact ?? detectInstalledStage2Artifact({
  packageRoot,archive,archiveSha256:packageSha256,bindingEnabled:!noNative
});
const historyArtifact = normalHistoryBinding ? execArtifact : null;
if (!noNative) {
  assert(normalWorkBegin && execArtifact,'installed Linux Work Begin must select the canonical owner');
  assert(normalGoalStatus && execArtifact,'installed Linux Goal Status must select the canonical owner');
  assert(normalGoalPause && execArtifact,'installed Linux Goal Pause must select the canonical owner');
  assert(normalGoalStop && execArtifact,'installed Linux Goal Stop must select the canonical owner');
  assert(normalGoalResume && execArtifact,'installed Linux Goal Resume must select the canonical owner');
  assert(normalGoalUpdate && execArtifact,'installed Linux Goal Update must select the canonical owner');
  assert(!fs.existsSync(path.join(packageRoot,'src/tools/legacyGoalStatus.js')));
  assert(!fs.existsSync(path.join(packageRoot,'src/tools/legacyGoalPause.js')));
  assert(!fs.existsSync(path.join(packageRoot,'src/tools/legacyGoalStop.js')));
  assert(!fs.existsSync(path.join(packageRoot,'src/tools/legacyGoalResume.js')));
  assert(!fs.existsSync(path.join(packageRoot,'src/tools/legacyGoalUpdate.js')));
  assert(historyArtifact,'installed Linux Work History must select the canonical owner');
  assert.match(fs.readFileSync(path.join(packageRoot,'src/mcp/installedWorkResultOwnership.js'),'utf8'),
    /INSTALLED_WORK_RESULT_OWNER = 'linux-x64-npm-rust'/);
  assert.equal(fs.lstatSync(path.join(packageRoot,'src/tools/legacyOperationResult.js'),{throwIfNoEntry:false}),undefined);
  assert.match(fs.readFileSync(path.join(packageRoot,'src/mcp/installedWorkStatusOwnership.js'),'utf8'),
    /INSTALLED_WORK_STATUS_OWNER = 'linux-x64-npm-rust'/);
  assert.equal(fs.lstatSync(path.join(packageRoot,'src/tools/legacyWorkStatus.js'),{throwIfNoEntry:false}),undefined);
  assert.doesNotMatch(fs.readFileSync(path.join(packageRoot,'src/nativeOrdinaryRead.js'),'utf8'),
    /\b(?:nativeWorkSummaryAvailable|projectNativeWorkSummary|workSummary)\b/);
  assert.match(fs.readFileSync(path.join(packageRoot,'src/mcp/installedWorkBeginOwnership.js'),'utf8'),
    /INSTALLED_WORK_BEGIN_OWNER = 'linux-x64-npm-rust'/);
  assert.equal(fs.lstatSync(path.join(packageRoot,'src/tools/legacyWorkBegin.js'),{throwIfNoEntry:false}),undefined);
  assert.match(fs.readFileSync(path.join(packageRoot,'src/mcp/installedWorkPlanOwnership.js'),'utf8'),
    /INSTALLED_WORK_PLAN_OWNER = 'linux-x64-npm-rust'/);
  assert.equal(fs.lstatSync(path.join(packageRoot,'src/tools/legacyWorkPlan.js'),{throwIfNoEntry:false}),undefined);
  assert.match(fs.readFileSync(path.join(packageRoot,'src/mcp/installedWorkContextOwnership.js'),'utf8'),
    /INSTALLED_WORK_CONTEXT_OWNER = 'linux-x64-npm-rust'/);
  assert.equal(fs.lstatSync(path.join(packageRoot,'src/tools/legacyWorkContext.js'),{throwIfNoEntry:false}),undefined);
  assert.match(fs.readFileSync(path.join(packageRoot,'src/mcp/installedWorkStopOwnership.js'),'utf8'),
    /INSTALLED_WORK_STOP_OWNER = 'linux-x64-npm-rust'/);
  assert.equal(fs.lstatSync(path.join(packageRoot,'src/tools/legacyWorkStop.js'),{throwIfNoEntry:false}),undefined);
  assert.match(fs.readFileSync(path.join(packageRoot,'src/mcp/installedWorkCancelOwnership.js'),'utf8'),
    /INSTALLED_WORK_CANCEL_OWNER = 'linux-x64-npm-rust'/);
  assert.equal(fs.lstatSync(path.join(packageRoot,'src/tools/legacyWorkCancel.js'),{throwIfNoEntry:false}),undefined);
  assert.match(fs.readFileSync(path.join(packageRoot,'src/mcp/installedWorkFinishOwnership.js'),'utf8'),
    /INSTALLED_WORK_FINISH_OWNER = 'linux-x64-npm-rust'/);
  assert.equal(fs.lstatSync(path.join(packageRoot,'src/tools/legacyWorkFinish.js'),{throwIfNoEntry:false}),undefined);
  for (const file of ['history.ts','history.runtime.js','legacyHistoryProjection.js']) {
    assert(!fs.existsSync(path.join(packageRoot,'src/tools',file)),'installed legacy History file: '+file);
  }
  assert.doesNotMatch(fs.readFileSync(path.join(packageRoot,'src/tools/workHistoryProjection.js'),'utf8'),
    /\bhistoryProjector\b/);
}
if (execArtifact) {
  assert.equal(fs.readFileSync(path.join(packageRoot,'src/bridge/execOwner.js'),'utf8'),
    "export { executeCommand, projectReceipt } from '../mcp/installedExec.js';\n");
  assert.doesNotMatch(fs.readFileSync(path.join(packageRoot,'src/isolatedExecution.js'),'utf8'),
    /\b(?:isolatedDockerArguments|runIsolatedCommand)\b/);
  assert.doesNotMatch(fs.readFileSync(path.join(packageRoot,'src/tools/workHistoryProjection.js'),'utf8'),
    /\bprojectReadOnlyExecReceipt\b/);
}
// The generic Node launcher may remain for non-Read actions. Stage-2 is
// proved by the canonical child-process receipt below, never by selecting a
// test-only Rust executable.
const helper = stage2Artifact ? stage2Artifact.binaryPath
  : path.join(packageRoot, 'bin', 'relai-native', 'linux-x64', 'relai-mcp-read');
const manifestPath = stage2Artifact
  ? path.join(path.dirname(helper), 'installed-actions.json')
  : path.join(path.dirname(helper), 'manifest.json');
if (stage2Artifact) {
  // The canonical digest is independently measured by the package/artifact
  // verifier; the ordinary helperProof argument remains the old sidecar pin.
} else {
  assert(fs.lstatSync(path.join(packageRoot, 'src', 'server.runtime.js')).isFile(), 'installed JavaScript server entry missing');
}
assert(!fs.lstatSync(path.join(packageRoot, 'src', 'server.ts'), { throwIfNoEntry:false }), 'raw server.ts was packaged');
const helperStat = fs.lstatSync(helper, { bigint:true, throwIfNoEntry:false });
if (stage2Artifact) {
  assert(helperStat?.isFile() && (helperStat.mode & 0o111n) !== 0n);
  assert.equal(digest(fs.readFileSync(helper)), stage2Artifact.serviceSha256,
    'installed canonical service digest mismatch');
} else if (noNative) {
  assert(!helperStat && !fs.lstatSync(manifestPath, { throwIfNoEntry:false }), 'ordinary build unexpectedly carries a native helper');
} else {
  assert(helperStat?.isFile() && (helperStat.mode & 0o111n) !== 0n);
  assert.equal(digest(fs.readFileSync(helper)), helperSha256, 'installed helper digest mismatch');
  assert.deepEqual(JSON.parse(fs.readFileSync(manifestPath)), {
    schemaVersion:1, platform:'linux', arch:'x64', binary:'relai-mcp-read',
    protocol:6, sha256:helperSha256, size:Number(helperStat.size),
  });
}

const fixture = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-installed-read-'));
let child, closed, closeUiPage;
try {
  const home = path.join(fixture, 'home'), project = path.join(fixture, 'project');
  const config = path.join(fixture, 'config.json'), state = path.join(fixture, 'state');
  const workspaces = { acceptance:project, 'process-other':path.join(fixture, 'process-other'),
    'process-empty':path.join(fixture, 'process-empty'), 'edit-fixture':path.join(fixture, 'edit-fixture'), 'diagnostics-fixture':path.join(fixture, 'diagnostics-fixture'), 'review-fixture':path.join(fixture, 'review-fixture'), 'history-fixture':path.join(fixture, 'history-fixture'), 'work-fixture':path.join(fixture, 'work-fixture') };
  for (const dir of [home, state, ...Object.values(workspaces)]) fs.mkdirSync(dir, { mode:0o700 });
  fs.writeFileSync(path.join(workspaces['work-fixture'], 'compose-read.txt'), 'Installed Compose Read fixture\n', { mode:0o600 });
  const processRecords = await seedInstalledProcessList({ packageRoot, state, workspaces });
  fs.writeFileSync(config, JSON.stringify({ version:7, stateDir:state,
    telemetry:{ usageReportingEnabled:false, diagnosticsEnabled:false, endpoint:'' },
    workspaces:Object.fromEntries(Object.entries(workspaces).map(([alias, root]) =>
      [alias, { path:root, commands:{}, testCommands:{} }])) }), { mode:0o600 });
  const cases = [
    { file:'notes.txt', lines:['first uninterpreted line', 'Installed fixture café 雪', 'last uninterpreted line'] },
    { file:'notes/guides/field/manual/chapter/appendix/examples/section.txt',
      lines:['unselected nested introduction', 'Nested fixture niño 山', 'unselected nested conclusion'] },
    { file:'notes/guides/section.txt', lines:['Whole file café 雪', 'Give this note a second line.'], whole:true },
  ].slice(0,noNative ? 1 : 3).map(({ file, lines, whole }) =>
    ({ file, text:lines.join('\r\n') + '\r\n', line:lines[1] + '\r\n', whole }));
  for (const { file, text } of cases) {
    const dest = path.join(project, file);
    fs.mkdirSync(path.dirname(dest), { mode:0o700, recursive:true });
    fs.writeFileSync(dest, text, { mode:0o600 });
  }
  const coverage = process.env.REL_AI_ACCEPTANCE_REPLAY_COVERAGE === '1' ? path.join(fixture, 'coverage') : '';
  if (coverage) fs.mkdirSync(coverage, { mode:0o700 });
  const options = { cwd:fixture, shell:false, stdio:['pipe','pipe','pipe'], env:{
    ...(coverage ? { NODE_V8_COVERAGE:coverage } : {}),
    ...(execArtifact ? { REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH:'1' } : {}),
    HOME:home, TMPDIR:fixture, LC_ALL:'C', PATH:path.dirname(process.execPath) + ':/usr/bin:/bin',
    REL_AI_MCP_CONFIG:config, REL_AI_MCP_STATE_DIR:state, REL_AI_MCP_ISOLATED:execArtifact ? '0' : '1',
    REL_AI_MCP_DISABLE_UPDATE_CHECK:'1', REL_AI_REDUCED_BACKGROUND_WORK:'1', NODE_DEBUG:'child_process',
  } };
  child = spawn(entry, [], options);
  closed = new Promise(resolve => {
    child.once('error', error => resolve(error.code));
    child.once('close', status => resolve(status));
  });
  child.stdin.on('error', () => {});
  const observations = [], otherLaunches = [], stage2DispatchEvidence = [], witnessedOwners = [];
  const legacyHelper = path.join(packageRoot,'bin','relai-native','linux-x64','relai-mcp-read');
  const legacyManifest = path.join(path.dirname(legacyHelper),'manifest.json');
  // Non-Read actions still own the other sidecar. Measure and distinguish both
  // exact installed executables instead of misattributing those calls to Read.
  const observeExecutable = observeInstalledExecutableDescriptors(noNative ? [] : [
    ...(execArtifact ? [{binaryPath:execArtifact.binaryPath,sha256:execArtifact.serviceSha256,kind:'canonical'}] : []),
    {binaryPath:legacyHelper,sha256:helperSha256,kind:'legacy'},
  ]);
  const typeScript = observeInstalledTypeScript(packageRoot);
  const relatedGit = observeInstalledRelatedGit(state,child.pid);
  const diagnostics = readline.createInterface({ input:child.stderr });
  diagnostics.on('line', line => {
    if (line.startsWith('REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH=')) stage2DispatchEvidence.push(line);
    const provider = typeScript(line), lexical = relatedGit(line);
    const owner = observeExecutable(line,child.pid);
    if (owner === null) {
      const other = /^\s*file: '([^']+)',?$/.exec(line);
      if (other) otherLaunches.push(provider ? 'typescript-observation' : lexical ? 'related-git-observation' : other[1]);
      return;
    }
    witnessedOwners.push(owner);
    observations.push(owner !== 'unverified');
  });
  const rawRpc = installedStdioRpc(child,{watchdog:true,fixture:'primary'});
  const beginIssuers = [];
  const rpc = (id,method,params) => execArtifact && method === 'tools/call' && params?.name === 'relai_work'
    && params.arguments?.action === 'begin'
    ? observeInstalledBegin({launches:witnessedOwners,stage2Frames:stage2DispatchEvidence,stage2Correlations},
      'stdio',beginIssuers,() => rawRpc(id,method,params))
    : rawRpc(id,method,params);
  const stage2Correlations = new Set();
  const assertPerRequestStage2Dispatch = (start, label, method = 'tools/call') => stage2Artifact
    ? waitForInstalledStage2Dispatch(stage2DispatchEvidence, start, {
      transport:'stdio', method, label, correlations:stage2Correlations
    }) : Promise.resolve([]);
  assert((await rpc(1, 'server/discover')).result?.capabilities?.tools);
  const directReadDispatchEvidence = [];
  for (const [index, expected] of cases.entries()) {
    const dispatchStart = stage2Artifact ? stage2DispatchEvidence.length : 0;
    const reply = await rpc(index + 2, 'tools/call', { name:'relai_read', arguments:{
      workspace:'acceptance', paths:[expected.file],
      ...(expected.whole ? {} : { startLine:2, endLine:2, maxBytes:1000, guidanceMode:'none' }),
    } });
    assert(!reply.error && reply.result?.isError === false);
    const result = reply.result.structuredContent;
    assert.equal(result.ok, true);
    assert.deepEqual([result.workspace, result.requestedCount, result.returnedCount, result.skipped], ['acceptance',1,1,[]]);
    const content = expected.whole ? expected.text : expected.line;
    const bytes = Buffer.byteLength(expected.text);
    const wholeReceipt = {
      lineCount:3,
      // Golden output from the ordinary local v1.3.0 small-file read.
      writeGuidance:{
        recommendedMode:'direct-write', tool:'relai_edit', fallbackMode:'exact-replace', fallbackTool:'relai_edit',
        alternatives:['exact-replace','apply-update'], fileShape:{ bytes, lineCount:3, extension:'.txt', interpolationMarkers:0 },
        reasons:['normal-sized file'], useWhen:'Use for complete replacement of this small or normal-sized file.',
        localizedEdit:{ recommendedMode:'exact-replace', tool:'relai_edit',
          reason:'Use oldText/newText or replacements when only a small block changes.' },
        multiFileChange:{ recommendedMode:'apply-update', tool:'relai_edit',
          reason:'Use relai_edit with updateText (or edits: [...]) when the change spans multiple files.' },
        next:'Use relai_edit with content for full-file replacement, or exact replacement fields for localized edits.',
      },
    };
    assert.deepEqual(result.items, [{
      type:'file', path:expected.file, sha256:digest(expected.text), bytes,
      returnedBytes:Buffer.byteLength(content), truncated:false, content,
      ...(expected.whole ? wholeReceipt : { lineCount:4, lineRange:{ startLine:2, endLine:2, totalLines:4 } }),
    }]);
    assert.deepEqual(observations, noNative ? [] : Array(index + 1).fill(true), 'exact installed executable was not observed once for this call');
    if (stage2Artifact) {
      assert.deepEqual(witnessedOwners,Array(index + 1).fill('canonical'));
      assert.deepEqual(otherLaunches,[]);
      directReadDispatchEvidence.push(...await assertPerRequestStage2Dispatch(dispatchStart, `direct Read ${expected.file}`));
    }
  }
  const beforeSelection = [observations.length,otherLaunches.length];
  const readSelectionRpc = async (id, method, params = {}) => {
    const dispatchStart = stage2Artifact ? stage2DispatchEvidence.length : 0;
    const reply = await rpc(id, method, params);
    if (stage2Artifact && method === 'tools/call' && params?.name === 'relai_read'
      && !reply.error && reply.result?.isError === false) {
      directReadDispatchEvidence.push(...await assertPerRequestStage2Dispatch(dispatchStart, `Read selection ${id}`));
    }
    return reply;
  };
  const readSelection = await installedReadSelection({rpc:readSelectionRpc,project});
  if (stage2Artifact) {
    const selected = witnessedOwners.slice(beforeSelection[0]);
    assert.deepEqual(selected,Array(4).fill('canonical'),
      'each raw file, range, or protected-file request must use only the canonical installed executable');
    assert.equal(otherLaunches.length,beforeSelection[1]);
  } else assert.deepEqual([observations.length,otherLaunches.length],beforeSelection,'portable Read selection spawned a subprocess');
  const selectionDispatches = observations.length-beforeSelection[0];
  const otherBeforeReplay = otherLaunches.length;
  const beforeReplay = witnessedOwners.length, beforeReplayFrames = stage2DispatchEvidence.length;
  const replay = await installedReviewReplay({ packageRoot, project, state, rpc, native:!noNative,
    launches:() => observations, canonical:normalReplayBinding });
  if (normalReplayBinding) {
    assert.deepEqual(witnessedOwners.slice(beforeReplay),Array(3).fill('canonical'));
    await waitForInstalledStage2Dispatch(stage2DispatchEvidence,beforeReplayFrames,{
      transport:'stdio',label:'synthetic Replay',routedBinding:'relai_changes:replay',correlations:stage2Correlations
    });
  }
  assert.equal(otherLaunches.length, otherBeforeReplay, 'replay spawned a non-helper executable');
  const beforeProcessList = otherLaunches.length;
  const listPeer = normalListBinding && {launches:witnessedOwners, stage2Frames:stage2DispatchEvidence, stage2Correlations};
  const processList = await installedProcessList({ rpc, native:!noNative, launches:() => observations,
    records:processRecords,peer:listPeer });
  if (listPeer) {
    assert.equal(processList.dispatches.length,7);
    processList.serviceSha256 = execArtifact.serviceSha256;
    processList.releaseArtifactSha256 = packageSha256;
  }
  let processRead, verifyProcessReadLoss;
  if (normalProcessReadBinding) {
    assert(listPeer);
    let readCall = 780;
    const {verifyLoss,...evidence} = await checkInstalledProcessRead({
      peer:listPeer,workspace:'acceptance',records:processRecords,transport:'stdio',
      request:async args => (await rpc(++readCall,'tools/call',{name:'relai_process',arguments:args})).result
    });
    verifyProcessReadLoss = verifyLoss;
    processRead = {...evidence,serviceSha256:execArtifact.serviceSha256,releaseArtifactSha256:packageSha256};
  }
  assert.equal(otherLaunches.length, beforeProcessList, 'Process List or Read spawned a non-helper executable');
  let foreignPeer = 0;
  const foreignStatus = async (run, { nativeReadDenial = false, nativeHistoryDenial = false } = {}) => {
    // A separate default launcher on the same private state creates a distinct stdio principal.
    const peer = spawn(entry, [], options);
    const exited = new Promise((resolve, reject) => { peer.once('error', reject); peer.once('close', resolve); });
    const limit = setTimeout(() => peer.kill('SIGKILL'), 12000);
    const spawns = [], dispatches = [];
    readline.createInterface({ input:peer.stderr }).on('line', line => {
      if (/^\s*file: '/.test(line)) spawns.push(observeExecutable(line,peer.pid));
      if (line.startsWith('REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH=')) dispatches.push(line);
    });
    peer.stdin.on('error', () => {});
    try {
      await run(installedStdioRpc(peer,{fixture:'foreign',peer:++foreignPeer}));
      peer.stdin.end();
      assert.equal(await exited, 0);
      assert.deepEqual(spawns, (stage2Artifact && nativeReadDenial) || (historyArtifact && nativeHistoryDenial)
        ? ['canonical'] : [],
        'foreign-principal denial must not fall back or execute anything outside its selected owner');
      assert.deepEqual(dispatches, [], 'a denied foreign owner was reported as a successful effect');
    } finally {
      clearTimeout(limit);
      if (peer.exitCode === null && peer.signalCode === null) peer.kill('SIGKILL');
      await exited;
    }
  };
  // Capture an actual truncated stdout from the installed Exec, never seed the spill store.
  // /usr/bin/cat reads only this fixture and is classified as read-only by the shipped host.
  const spillName = 'retained-output-fixture.dat';
  const spillBytes = Buffer.concat([Buffer.alloc(999, 0x61), Buffer.from('😀'), Buffer.from([0xff]), Buffer.from('\r\nfixture tail\r\n')]);
  fs.writeFileSync(path.join(project, spillName), spillBytes, { flag:'wx', mode:0o600 });
  const scoped = { workspace:'acceptance', independent:true };
  const execBefore = otherLaunches.length, nativeBefore = observations.length;
  const execStart = stage2DispatchEvidence.length;
  // Give both #810 and #906 the same explicit synchronous budget. Without
  // one, stdio can replay #810's retained result without dispatching #906.
  const execParams = {name:'relai_exec', arguments:{
    ...scoped, executable:'/usr/bin/cat', argv:[spillName], maxOutputBytes:1000, timeoutMs:11000,
  }};
  const executed = await rpc(810, 'tools/call', execParams);
  const execBody = executed.result?.structuredContent;
  assert.equal(executed.result?.isError, false, execBody?.error);
  assert.equal(execBody?.executed, true);
  assert.equal(execBody.commandSucceeded, true);
  assert.equal(execBody.exitCode, 0);
  assert.equal(execBody.stdoutBytes, spillBytes.length);
  assert.equal(execBody.stdoutTruncated, true);
  const outputRef = execBody.stdoutOutputRef;
  assert.match(outputRef, /^spill_[A-Za-z0-9_-]{20,80}$/);
  const execDispatches = execArtifact ? await waitForInstalledStage2Dispatch(stage2DispatchEvidence,execStart,{
    transport:'stdio',routedBinding:'relai_exec:default',label:'stdio Exec',correlations:stage2Correlations
  }) : [];
  assert.deepEqual(otherLaunches.slice(execBefore),execArtifact ? [] : ['/usr/bin/cat'],
    'the native role must never spawn a guest command from JavaScript');
  assert.deepEqual(witnessedOwners.slice(nativeBefore),execArtifact ? ['canonical'] : []);
  const readCursorStart = observations.length;
  const readSpill = (send, id, args) => send(id, 'tools/call', { name:'relai_read', arguments:{
    workspace:scoped.workspace, outputRef, maxBytes:1000, ...args,
  } });
  const otherBeforeSpill = otherLaunches.length;
  await foreignStatus(async send => {
    assert((await send(1, 'server/discover')).result?.capabilities?.tools);
    const denied = await readSpill(send, 2, { byteOffset:0 });
    assert(denied.error || denied.result?.isError, 'a different stdio principal reused retained output');
    if (!stage2Artifact) assert.match(JSON.stringify(denied.result), /not found for this authorized execution scope/i);
    assert.equal(denied.result?.structuredContent?.items, undefined);
  }, { nativeReadDenial:true });
  const perReadLaunches = [];
  const retainedReadDispatchEvidence = [];
  const readItem = async (id, args) => {
    const before = observations.length;
    const dispatchStart = stage2DispatchEvidence.length;
    const reply = await readSpill(rpc, id, args);
    const data = reply.result?.structuredContent;
    assert.equal(reply.result?.isError, false, data?.error);
    assert.equal(data.ok, true);
    assert.deepEqual([data.workspace, data.requestedCount, data.returnedCount, data.skipped, data.items.length],
      ['acceptance', 1, 1, [], 1]);
    perReadLaunches.push(observations.slice(before));
    if (stage2Artifact) assert.deepEqual(witnessedOwners.slice(before),['canonical']);
    retainedReadDispatchEvidence.push(...await assertPerRequestStage2Dispatch(dispatchStart, `retained Read ${id}`));
    return data.items[0];
  };
  const chunks = [];
  for (const [index, offset] of [0, 1000].entries()) {
    const item = await readItem(811 + index, { byteOffset:offset });
    const expected = spillBytes.subarray(offset, offset + 1000);
    assert.deepEqual([item.type, item.outputRef, item.bytes, item.byteOffset, item.returnedBytes, item.nextOffset,
      item.truncated, item.encoding], ['output', outputRef, spillBytes.length, offset, expected.length,
      offset + expected.length, offset + expected.length < spillBytes.length, 'utf8']);
    // First cursor ends inside a valid emoji; next cursor starts mid-emoji and contains a raw FF.
    assert.equal(item.invalidUtf8, true);
    assert.equal(item.content, expected.toString('utf8'));
    assert.equal(item.base64, expected.toString('base64'));
    chunks.push(Buffer.from(item.base64, 'base64'));
  }
  assert.deepEqual(Buffer.concat(chunks), spillBytes);
  const line = await readItem(813, { startLine:2, endLine:2 });
  assert.deepEqual(line, { type:'output', outputRef, bytes:spillBytes.length, returnedBytes:14, lineCount:3,
    truncated:false, lineRange:{ startLine:2, endLine:2, totalLines:3 }, content:'fixture tail\r\n' });
  assert.deepEqual(perReadLaunches, stage2Artifact ? [[true],[true],[true]] : (noNative ? [[],[],[]] : [[],[],[true]]),
    'each cursor or line receipt must use only its selected owner');
  assert.equal(otherLaunches.length, otherBeforeSpill, 'retained reads spawned a non-helper executable');
  assert.deepEqual(fs.readFileSync(path.join(project, spillName)), spillBytes);
  const retainedOutput = { actualExec:true, inProcessByteCursor:!stage2Artifact, splitAndInvalidUtf8:true, exactByteReconstruction:true,
    lineRange:true, foreignPrincipalDenied:true, foreignPrincipalDeniedBeforeSpawn:!stage2Artifact,
    verifiedHelperDispatches:observations.length-readCursorStart };
  let summaryFrame, summaryLaunch;
  const workSummary = await installedWorkSummary({rpc:(id,...args) => {
    if (id === 112) {
      summaryFrame = stage2DispatchEvidence.length;
      summaryLaunch = witnessedOwners.length;
    }
    return rpc(id,...args);
  }, foreignStatus, state, native:!noNative,
    launches:observations, otherLaunches });
  if (execArtifact) {
    await waitForInstalledStage2Dispatch(stage2DispatchEvidence,summaryFrame,{
      transport:'stdio',routedBinding:'relai_work:status',label:'stdio Work summary',correlations:stage2Correlations
    });
    assert.deepEqual(witnessedOwners.slice(summaryLaunch),['canonical']);
  }
  // The coordinator and its child are two separate installed invocations.
  const outerCompose = [];
  const composeBefore = observations.length;
  const composeStage2EvidenceStart = stage2DispatchEvidence.length;
  const composed = await rpc(114, 'tools/call', { name:'relai_compose', arguments:{
    workspace:'work-fixture', work_id:workSummary.work_id,
    code:"const read = await tools.relai_read({paths:['compose-read.txt'], guidanceMode:'none'}); text(read);"
  } });
  assert.equal(composed.result?.isError, false, composed.result?.structuredContent?.error);
  const composeBody = composed.result.structuredContent;
  assert.equal(composeBody.ok, true);
  assert.equal(composeBody.calls.length, 1);
  assert.deepEqual([composeBody.calls[0].tool, composeBody.calls[0].status, composeBody.calls[0].ok],
    ['relai_read','completed',true]);
  const nestedRead = JSON.parse(composeBody.outputs[0].text);
  assert.deepEqual([nestedRead.ok, nestedRead.workspace, nestedRead.returnedCount,
    nestedRead.items[0].path, nestedRead.items[0].content],
    [true,'work-fixture',1,'compose-read.txt','Installed Compose Read fixture\n']);
  assert.deepEqual(observations.slice(composeBefore), noNative ? [] : stage2Artifact ? [true,true] : [true],
    'installed Compose Read did not use the expected production Read dispatch');
  if (stage2Artifact) assert.deepEqual(witnessedOwners.slice(composeBefore),['canonical','canonical']);
  const composeStage2Evidence = stage2Artifact ? await waitForInstalledStage2Dispatch(stage2DispatchEvidence,composeStage2EvidenceStart,{
    transport:'stdio',label:'nested Compose Read',correlations:stage2Correlations,composeFrames:outerCompose
  }) : [];
  assert.equal(composeBody.calls[0].dispatched,true);
  assert.equal(composeBody.unsettledCalls,0);
  assert.match(composeBody.compositionOutputRef,/^spill_[A-Za-z0-9_-]{20,80}$/);
  await foreignStatus(async send => {
    assert((await send(1, 'server/discover')).result?.capabilities?.tools);
    const denied = await send(2, 'tools/call', { name:'relai_compose', arguments:{
      workspace:'work-fixture', work_id:workSummary.work_id,
      code:"const read = await tools.relai_read({paths:['compose-read.txt']}); text(read);"
    } });
    assert.equal(denied.result?.isError, true);
    assert.equal(denied.result.structuredContent?.errorCode, 'TASK_NOT_FOUND');
    assert.equal(denied.result.structuredContent?.outputs, undefined);
  });
  const composeRead = { sameInstalledStdio:true, nestedRead:true, nestedTool:'relai_read',
    workScoped:true, foreignWorkDenied:true, verifiedHelperDispatches:observations.length-composeBefore,
    ...(stage2Artifact ? {dispatches:outerCompose,serviceSha256:stage2Artifact.serviceSha256,
      releaseArtifactSha256:stage2Artifact.archiveSha256} : {}) };
  const beforeHistory = [observations.length, otherLaunches.length];
  const historyDispatches = [];
  const historyRpc = async (id,method,params) => {
    const frames = stage2DispatchEvidence.length, launches = witnessedOwners.length;
    const reply = await rpc(id,method,params);
    if (historyArtifact && method === 'tools/call' && params?.name === 'relai_work'
        && params.arguments?.action === 'history') {
      if (reply.result?.isError === false) {
        historyDispatches.push(...await waitForInstalledStage2Dispatch(stage2DispatchEvidence,frames,{
          transport:'stdio',routedBinding:'relai_work:history',label:'stdio Work History '+id,correlations:stage2Correlations
        }));
      } else {
        assert.equal(stage2DispatchEvidence.length,frames,'a denied History call claimed success');
      }
      assert.deepEqual(witnessedOwners.slice(launches),['canonical']);
      assert.doesNotMatch(JSON.stringify(reply.result),/"(?:historyRevision|principalFingerprint|utf16)":/);
    }
    return reply;
  };
  const workHistory = await installedWorkHistory({rpc:historyRpc,packageRoot,archive,selected:Boolean(historyArtifact),
    foreignStatus:run => foreignStatus(run,{nativeHistoryDenial:Boolean(historyArtifact)})});
  // The one same-process wrong-workspace cursor is refused in the canonical
  // child. The second, foreign-principal denial belongs to its own launcher.
  const historySpawns = historyArtifact ? historyDispatches.length + 1 : 0;
  assert.deepEqual([observations.length,otherLaunches.length],[beforeHistory[0]+historySpawns+(execArtifact ? workHistory.taskRows : 0),beforeHistory[1]]);
  if (historyArtifact) {
    assert.equal(historyDispatches.length,workHistory.boundedPages + 3);
    Object.assign(workHistory,{dispatches:historyDispatches,canonicalProcess:true,exactArchive:true,
      serviceSha256:historyArtifact.serviceSha256,releaseArtifactSha256:historyArtifact.archiveSha256});
  }
  const beforeGoalExternal = otherLaunches.length;
  let goalCallId = 11000;
  const goalProof = normalGoalStatus && await installedGoalStatus({
    workspace:'work-fixture',transport:'stdio',state,
    serviceSha256:execArtifact.serviceSha256,releaseArtifactSha256:execArtifact.archiveSha256,
    peer:{launches:witnessedOwners,stage2Frames:stage2DispatchEvidence,stage2Correlations},
    request:async args => (await rawRpc(++goalCallId,'tools/call',{name:'relai_work',arguments:args})).result
  });
  for (const file of otherLaunches.slice(beforeGoalExternal)) {
    assert(['git','/bin/git','/usr/bin/git'].includes(file),'only Git observations may accompany native Work close');
  }
  const gitReview = await installedGitReview({ rpc, repo:workspaces['review-fixture'], home,
    otherLaunches, nativeLaunches:observations,
    peer:normalReplayBinding && {launches:witnessedOwners,stage2Frames:stage2DispatchEvidence,stage2Correlations} });
  const diagnosticPeer = stage2Artifact && {launches:witnessedOwners,stage2Frames:stage2DispatchEvidence,stage2Correlations,otherLaunches};
  const diagnosticsAggregation = await installedDiagnostics({ rpc, repo:workspaces['diagnostics-fixture'], home,
    otherLaunches, nativeLaunches:observations,peer:diagnosticPeer });
  if (diagnosticPeer) {
    diagnosticsAggregation.serviceSha256 = stage2Artifact.serviceSha256;
    diagnosticsAggregation.releaseArtifactSha256 = packageSha256;
  }
  const checks = diagnosticPeer && await installedChecks({rpc,repo:workspaces['diagnostics-fixture'],
    otherLaunches,peer:diagnosticPeer});
  if (checks) Object.assign(checks,{serviceSha256:stage2Artifact.serviceSha256,releaseArtifactSha256:packageSha256});
  const exactReplace = await installedExactReplace({ rpc, peer:diagnosticPeer, nativeBegin:Boolean(execArtifact), repo:workspaces['edit-fixture'], other:workspaces['process-other'], home,
    otherLaunches, nativeLaunches:observations });
  const beforeProbe = otherLaunches.length;
  const invalidateNative = noNative ? undefined : async run => {
    // This prefix belongs to the disposable npm-install test. Alter only
    // its own manifest, after startup selected the originally pinned bytes.
    const probeManifest = stage2Artifact ? legacyManifest : manifestPath;
    const original = fs.readFileSync(probeManifest);
    try {
      fs.writeFileSync(probeManifest, JSON.stringify({ ...JSON.parse(original), sha256:'0'.repeat(64) }));
      return await run();
    } finally { fs.writeFileSync(probeManifest, original); }
  };
  let httpId = 15000;
  const {verifyLoss:verifyHttpLoss,...httpHealthProbe} = diagnosticPeer
    ? await installedConfiguredHttp({state,workspace:'acceptance',transport:'stdio',peer:diagnosticPeer,
      invoke:async params => (await rpc(++httpId,'tools/call',params)).result})
    : await installedHttpHealthProbe({ state, rpc, native:!noNative,
      launches:() => observations, invalidateNative });
  if (diagnosticPeer) Object.assign(httpHealthProbe,{serviceSha256:stage2Artifact.serviceSha256,
    releaseArtifactSha256:packageSha256});
  assert.equal(otherLaunches.length, beforeProbe, 'HTTP probe spawned a non-helper executable');
  let inspectId = 18000;
  const {verifyLoss:verifyInspectLoss,inspectReadiness,inspectSymbol,inspectTrace,inspectHover,inspectReferences,inspectDefinition,inspectImplementation,inspectImpact,inspectRelated,inspectArchitecture,inspectAudit,semanticSearch} = diagnosticPeer
    ? await installedInspectActions({workspace:'process-empty',project:workspaces['process-empty'],
      transport:'stdio',peer:diagnosticPeer,invoke:async params => (await rpc(++inspectId,'tools/call',params)).result}) : {};
  if (diagnosticPeer) for (const proof of [inspectReadiness,inspectSymbol,inspectTrace,inspectHover,inspectReferences,inspectDefinition,inspectImplementation,inspectImpact,inspectRelated,inspectArchitecture,inspectAudit,semanticSearch]) Object.assign(proof,{serviceSha256:stage2Artifact.serviceSha256,
    releaseArtifactSha256:packageSha256});
  assert.deepEqual(otherLaunches.slice(beforeProbe),diagnosticPeer
    ? ['typescript-observation',...Array(4).fill('related-git-observation')] : [],
    'Inspect and Semantic must launch only their declared TypeScript provider and four exact lexical lookups');
  const beforeComputer = otherLaunches.length;
  let computerId = 20000;
  const computerOptions = {fixtureConfig:config,fixtureState:state,workspace:'process-empty',
    transport:'stdio',peer:diagnosticPeer,invoke:async params => (await rpc(++computerId,'tools/call',params)).result};
  const {verifyLoss:verifyComputerLoss,...computerStatus} = diagnosticPeer ? await installedComputerStatus(computerOptions) : {};
  const {verifyLoss:verifyComputerStopLoss,...computerStop} = diagnosticPeer ? await installedComputerStop(computerOptions) : {};
  const {verifyLoss:verifyComputerAppLoss,computerApproveApp,computerRevokeApp} = diagnosticPeer
    ? await installedComputerAppMembership({...computerOptions,foreign:(action,app) => foreignStatus(async send => {
      assert((await send(1,'server/discover')).result?.capabilities?.tools);
      const reply = await send(2,'tools/call',{name:'relai_computer',arguments:{action,app,
        workspace:'work-fixture',work_id:workSummary.work_id}});
      assert.equal(reply.result?.isError,true);
      assert.equal(reply.result.structuredContent?.errorCode,'TASK_NOT_FOUND');
      assert.equal(reply.result.structuredContent?.approvedApps,undefined);
    })}) : {};
  if (diagnosticPeer) {
    assert.deepEqual([typeof verifyComputerAppLoss,computerApproveApp.dispatches.length,computerRevokeApp.dispatches.length],['function',1,1]);
    for (const proof of [computerStatus,computerStop,computerApproveApp,computerRevokeApp]) Object.assign(proof,{
      serviceSha256:stage2Artifact.serviceSha256,releaseArtifactSha256:packageSha256});
  }
  assert.equal(otherLaunches.length,beforeComputer,'Computer status launched a non-owner executable');
  const beforeBrowser = otherLaunches.length;
  let browserId = 34000;
  const {verifyLoss:verifyBrowserLoss,...browserStatus} = diagnosticPeer
    ? await installedBrowserStatus({workspace:'process-empty',transport:'stdio',peer:diagnosticPeer,
      invoke:async params => (await rpc(++browserId,'tools/call',params)).result}) : {};
  if (diagnosticPeer) Object.assign(browserStatus,{serviceSha256:stage2Artifact.serviceSha256,
    releaseArtifactSha256:packageSha256});
  assert.equal(otherLaunches.length,beforeBrowser,'Browser status launched a non-owner executable');
  let uiId = 52000;
  const {verifyLoss:verifyUiLoss,verifyShutdown:verifyUiShutdown,closePage,uiConsole,uiNetwork,uiInteract,uiNavigate,uiReload,uiScreenshot,uiSnapshot,uiStart,uiViewport,...uiStop} = diagnosticPeer
    ? await installedUiStop({workspace:'process-empty',transport:'stdio',peer:diagnosticPeer,parent:child.pid,tmp:fixture,
      invoke:async params => (await rpc(++uiId,'tools/call',params)).result}) : {};
  closeUiPage = closePage;
  if (diagnosticPeer) for (const proof of [uiConsole,uiNetwork,uiInteract,uiNavigate,uiReload,uiScreenshot,uiSnapshot,uiStart,uiViewport,uiStop]) Object.assign(proof,{serviceSha256:stage2Artifact.serviceSha256,releaseArtifactSha256:packageSha256});
  const beforeCancellation = otherLaunches.length;
  const cancelDispatches = [];
  const cancellation = execArtifact ? await assertInstalledExecCancellation({
    transport:'stdio',correlations:stage2Correlations,cancelDispatches,
    artifact:execArtifact,project,state,owners:witnessedOwners,frames:stage2DispatchEvidence,
    request:(id,params) => rpc(id,'tools/call',params)
  }) : null;
  const workResult = execArtifact ? await assertInstalledWorkResult({
    cancelDispatches,
    artifact:execArtifact,project,state,owners:witnessedOwners,frames:stage2DispatchEvidence,transport:'stdio',
    correlations:stage2Correlations,request:(id,params) => rpc(id,'tools/call',params),
    deny:params => foreignStatus(async send => {
      assert((await send(1,'server/discover')).result?.capabilities?.tools);
      const reply = await send(2,'tools/call',params);
      assert.equal(reply.result?.isError,true);
      assert.equal(reply.result.structuredContent.errorCode,'TASK_NOT_FOUND');
      assert.equal(reply.result.structuredContent.backgroundOperation,undefined);
    })
  }) : null;
  for (const launch of otherLaunches.slice(beforeCancellation)) {
    assert(['git','/usr/bin/git','/bin/git'].includes(launch),'only existing Git observations may accompany the finite guest');
  }
  let processWriteId = 23000;
  const processWriteProof = normalProcessWriteBinding && diagnosticPeer
    ? await checkInstalledProcessWrite({peer:diagnosticPeer,transport:'stdio',workspace:'work-fixture',
      work_id:workSummary.work_id,state,serviceSha256:stage2Artifact.serviceSha256,releaseArtifactSha256:packageSha256,
      request:async args => (await rpc(++processWriteId,'tools/call',{name:'relai_process',arguments:args})).result})
    : null;
  // Keep this last: withholding the canonical binary must not disturb the
  // remaining installed checks, and artifact redemption must fail closed
  // rather than fall through to the legacy JavaScript owner.
  const canonicalUnavailable = await checkInstalledCanonicalUnavailable({
    rpc, project, stage2Artifact, observations, otherLaunches, stage2DispatchEvidence, witnessedOwners,
    assertPerRequestStage2Dispatch,
    checkExecLoss:async () => {
      if (execArtifact) await assertInstalledExecUnavailable({
        artifact:execArtifact,alreadyWithheld:Boolean(stage2Artifact),
        request:async () => {
          // The same exact binary is already withheld for the Exec negative.
          if (listPeer) {
            await assertListOwnerUnavailable(async () => (await rpc(907,'tools/call',{
              name:'relai_process',arguments:{action:'list',workspace:'acceptance'}
            })).result,listPeer);
            processList.canonicalUnavailable = true;
            await processWriteProof?.verifyLoss();
            if (processRead) {
              await verifyProcessReadLoss();
              processRead.canonicalUnavailable = true;
            }
          }
          if (historyArtifact) {
            const denied = await rpc(908,'tools/call',{name:'relai_work',
              arguments:{workspace:'history-fixture',action:'history'}});
            assert.equal(denied.result?.isError,true);
            const data = denied.result.structuredContent;
            assert.equal(data.errorCode,'NATIVE_ACTION_UNAVAILABLE');
            assert(!data.tasks && !data.entries);
            workHistory.canonicalWithheld = true;
          }
          if (goalProof) await goalProof.checkWithheld();
          if (diagnosticPeer) {
            await assertDiagnosticsOwnerUnavailable(diagnosticPeer,async params => (await rpc(909,'tools/call',params)).result);
            diagnosticsAggregation.canonicalUnavailable = true;
            await assertChecksOwnerUnavailable(diagnosticPeer,async params => (await rpc(912,'tools/call',params)).result);
            checks.canonicalUnavailable = true;
            await verifyHttpLoss();
            httpHealthProbe.canonicalUnavailable = true;
            await verifyInspectLoss();
            inspectReadiness.canonicalUnavailable = true;
            await verifyBrowserLoss();
            browserStatus.canonicalUnavailable = true;
            await verifyUiLoss();
            uiStart.canonicalUnavailable = true;
            uiConsole.canonicalUnavailable = true;
            uiNetwork.canonicalUnavailable = true;
            uiInteract.canonicalUnavailable = true;
            uiNavigate.canonicalUnavailable = true;
            uiReload.canonicalUnavailable = true;
            uiScreenshot.canonicalUnavailable = true;
            uiSnapshot.canonicalUnavailable = true;
            uiViewport.canonicalUnavailable = true;
            uiStop.canonicalUnavailable = true;
            await verifyComputerLoss();
            await verifyComputerStopLoss();
            await verifyComputerAppLoss();
            computerApproveApp.canonicalUnavailable = true;
            computerRevokeApp.canonicalUnavailable = true;
            computerStatus.canonicalUnavailable = true;
            computerStop.canonicalUnavailable = true;
          }
          await workResult.withheld();
          return rpc(906,'tools/call',execParams);
        },
        counts:() => [observations.length,otherLaunches.length,stage2DispatchEvidence.length]
      });
    }
  });
  if (stage2Artifact) composeRead.canonicalUnavailable = canonicalUnavailable.composeDenied;
  child.stdin.end();
  assert.equal(await closed, 0, 'installed default did not shut down cleanly');
  await verifyUiShutdown?.();
  processWriteProof?.verifyShutdown();
  if (execArtifact) assert.equal(beginIssuers.length,12);
  // Exact Edit reached three admitted calls (including its context
  // mismatch) plus the one outer Edit whose nested validation was checked.
  const editOwnerSpawns = diagnosticPeer ? 3 + checks.editDispatches.length : 0;
  const expectedNativeSpawns = editOwnerSpawns + beginIssuers.length + (goalProof ? 19 + goalProof.beginReceipt.dispatches.length : 0) + cases.length + 9 + (diagnosticPeer ? 6 + diagnosticsAggregation.resultDispatches.length + httpHealthProbe.canonicalCalls + 2 + inspectReadiness.resultDispatches.length + inspectSymbol.resultDispatches.length + inspectTrace.dispatches.length + inspectTrace.resultDispatches.length + inspectHover.dispatches.length + inspectHover.resultDispatches.length + inspectReferences.dispatches.length + inspectReferences.resultDispatches.length + inspectDefinition.dispatches.length + inspectDefinition.resultDispatches.length + inspectImplementation.dispatches.length + inspectImplementation.resultDispatches.length + inspectImpact.dispatches.length + inspectImpact.resultDispatches.length + inspectRelated.dispatches.length + inspectRelated.resultDispatches.length + inspectArchitecture.dispatches.length + inspectArchitecture.resultDispatches.length + inspectAudit.dispatches.length + inspectAudit.resultDispatches.length + semanticSearch.dispatches.length + semanticSearch.resultDispatches.length + computerStatus.dispatches.length + computerStop.dispatches.length + computerApproveApp.dispatches.length + computerRevokeApp.dispatches.length + browserStatus.dispatches.length + uiStart.dispatches.length + uiConsole.dispatches.length + uiNetwork.dispatches.length + uiInteract.dispatches.length + uiNavigate.dispatches.length + uiReload.dispatches.length + uiScreenshot.dispatches.length + uiSnapshot.dispatches.length + uiViewport.dispatches.length + uiStop.dispatches.length : 1) + (checks ? 7 + checks.resultDispatches.length : 0) + (listPeer ? 3 : 0) + (processRead ? 3 : 0) + (processWriteProof ? 5 + processWriteProof.startReceipt.dispatches.length : 0) + (normalReplayBinding ? 5 : 0) + historySpawns + (workResult ? 6 + workResult.planReceipt.dispatches.length + workResult.contextReceipt.dispatches.length + 2 + workResult.stopReceipt.dispatches.length + workResult.cancelReceipt.dispatches.length : 0) + execDispatches.length + (execArtifact ? 1 : 0) + (stage2Artifact ? 5 + selectionDispatches : 0);
  assert.deepEqual(observations, noNative ? [] : Array(expectedNativeSpawns).fill(true), 'unexpected native spawn before EOF');
  if (coverage) assertReplayVerifierCalls(coverage, child.pid, packageRoot, noNative ? 2 : 0,
    normalReplayBinding ? 'removed' : 'projectLegacyCheckpoint');
  for (const { file, text } of cases) assert.equal(fs.readFileSync(path.join(project, file), 'utf8'), text);
  const artifactDispatchEvidence = stage2Artifact ? canonicalUnavailable.artifactDispatchEvidence : [];
  if (stage2Artifact) delete canonicalUnavailable.artifactDispatchEvidence;
  const stage2Dispatches = stage2Artifact ? {
    directRead:directReadDispatchEvidence,
    retainedRead:retainedReadDispatchEvidence,
    composeNestedRead:composeStage2Evidence,
    artifactIssue:artifactDispatchEvidence.issue,
    artifactRedeem:artifactDispatchEvidence.redeem
  } : null;
  console.log(JSON.stringify({ status:'pass', scope:'local npm-installed bounded Read, installed Compose Read authorization, workspace review replay, configured local HTTP validation, scoped Process List, owned Work status, Work history, Git review, diagnostics, and exact Edit', packageSha256,
    helperSha256, normalReadBinding, normalReplayBinding, ...(stage2Artifact ? {} : { compiledJavaScriptEntrypoint:true }), nativeHelperPresent:!noNative,
    ...(execArtifact ? {workResult:workResult.receipt,workStatus:workResult.statusReceipt,workPlan:workResult.planReceipt,workContext:workResult.contextReceipt,workStop:workResult.stopReceipt,workCancel:workResult.cancelReceipt,execEvidence:{canonicalProcess:true,exactArchive:true,canonicalUnavailable:true,
      serviceSha256:execArtifact.serviceSha256,releaseArtifactSha256:execArtifact.archiveSha256,
      productionDispatches:execDispatches,cancellation}} : {}),
    canonicalUnavailable, ...(stage2Artifact ? { stage2Evidence:{ canonicalProcess:witnessedOwners.includes('canonical') && observations.every(Boolean), exactArchive:true, readFallbackAbsent:true, productionDispatches:stage2Dispatches } } : {}),
    ...(goalProof ? {workBegin:{...goalProof.beginReceipt,supporting:beginIssuers},goalStatus:goalProof.receipt,goalPause:goalProof.pauseReceipt,goalStop:goalProof.stopReceipt,goalResume:goalProof.resumeReceipt,goalUpdate:goalProof.updateReceipt,workFinish:goalProof.finishReceipt,workComplete:goalProof.completeReceipt} : {}),
    ...(processWriteProof ? {processStart:processWriteProof.startReceipt,processWrite:processWriteProof.receipt,processStop:processWriteProof.stopReceipt} : {}),
    paths:cases.map(row => row.file), sameDefaultStdioProcess:true, liveRustDispatches:observations.length,
    implicitWholeDefaultChecked:!noNative, retainedOutput, readSelection, reviewReplay:replay, httpHealthProbe, processList, processRead, workSummary, composeRead, workHistory, gitReview, diagnosticsAggregation, checks, ...(diagnosticPeer ? {inspectReadiness,inspectSymbol,inspectTrace,inspectHover,inspectReferences,inspectDefinition,inspectImplementation,inspectImpact,inspectRelated,inspectArchitecture,inspectAudit,semanticSearch,computerStatus,computerStop,computerApproveApp,computerRevokeApp,browserStatus,uiConsole,uiNetwork,uiInteract,uiNavigate,uiReload,uiScreenshot,uiSnapshot,uiStart,uiViewport,uiStop} : {}), exactReplace, legacyVerifierCallsChecked:Boolean(coverage) }));
} finally {
  await closeUiPage?.();
  if (child && child.exitCode === null && child.signalCode === null) {
    child.kill('SIGKILL');
    await closed;
  }
  fs.rmSync(fixture, { recursive:true, force:true });
}
