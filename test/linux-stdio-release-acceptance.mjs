// Install the release archive with lock-verified local dependencies, then test its real npm launcher.
// Usage: node test/linux-stdio-release-acceptance.mjs TARBALL TAR_SHA256 HELPER_SHA256 CANONICAL_SHA256 NPM_CLI NPM_CACHE [--expect-installed-read-owner rust]
import assert from 'node:assert/strict';
import { checkInstalledBrowserTabs } from './helpers/installed-browser-tabs.mjs';
import { installedGoalStatus } from './helpers/installed-goal-status.mjs';
import { spawnSync } from 'node:child_process';
import { once } from 'node:events';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { pathToFileURL } from 'node:url';
import { checkInstalledStdioReplay, verifyPublicReviewReplay } from './helpers/installed-review-replay.mjs';
import { checkInstalledSnapshot, checkHttpSnapshot } from './helpers/installed-snapshot.mjs';
import { installedConfiguredHttp } from './helpers/installed-http-health-probe.mjs';
import { checkHttpChecks, installedUiStop, installedBrowserStatus, installedComputerStatus, installedComputerStop, installedComputerAppMembership, installedInspectActions, observeInstalledTypeScript } from './helpers/installed-checks.mjs';
import { checkHttpDiagnostics } from './helpers/installed-diagnostics.mjs';
import { checkInstalledProcessWrite } from './helpers/installed-process-write.mjs';
import { checkHttpProcessList, checkInstalledProcessRead, seedInstalledProcessList } from './helpers/installed-process-list.mjs';
import { checkInstalledConfiguredSourceRead, checkInstalledStdioTextSearch,
  prepareInstalledTextSearch, verifyInstalledTextSearch } from './helpers/installed-configured-source-read.mjs';
import { checkInstalledProjectSkillRead } from './helpers/installed-project-skill-read.mjs';
import { checkInstalledSingleRead } from './helpers/installed-single-read.mjs';
import { checkInstalledDirectoryRead } from './helpers/installed-directory-read.mjs';
import { checkInstalledBatchRead } from './helpers/installed-batch-read.mjs';
import { checkInstalledArtifactRead } from './helpers/installed-artifact-read.mjs';
import { checkInstalledWorkspaceQueue } from './helpers/installed-workspace-queue.mjs';
import { checkInstalledLocalMcpBearer } from './helpers/installed-local-mcp-bearer.mjs';
import { checkPackagedHttpSpill } from './helpers/installed-retained-output-http.mjs';
import { createHttpMcpSession } from './helpers/http-mcp.mjs';
import { observeInstalledBegin, waitForInstalledStage2Dispatch, detectInstalledStage2Artifact, observeInstalledExecutableDescriptors,
  readInstalledHttpShutdownFailure, reserveHttpTestPort, startHttpTestServer, stopHttpTestServer } from './helpers/http-test-server.mjs';

const [tarball, archiveSha, helperSha, canonicalSha, npmCli, cache, ...extra] = process.argv.slice(2);
const requireRustRead = extra.length === 2 && extra[0] === '--expect-installed-read-owner' && extra[1] === 'rust';
assert((extra.length === 0 || requireRustRead) && [tarball, npmCli, cache].every(v => v && path.isAbsolute(v))
  && [archiveSha, helperSha, canonicalSha].every(v => /^[a-f0-9]{64}$/.test(v)),
'expected absolute archive, all three pinned SHA-256 values, absolute npm CLI and prehydrated npm cache');
assert.equal(process.platform, 'linux'); assert.equal(process.arch, 'x64');
assert.equal(path.basename(npmCli), 'npm-cli.js');
const project = path.resolve(import.meta.dirname, '..');
function verifyInstalledPushProof(proof, stdio, canonicalSha, archiveSha) {
  assert.deepEqual([proof.dispatches.length,proof.composeDispatches.length,proof.composeCoordinatorDispatches.length],
    [2,1,1],'Push must have two direct dispatches and the distinct nested owner and coordinator');
  assert.equal(proof.foreignPrincipalDenied,stdio ? true : undefined);
  for (const key of ['dryRunUnchanged','disposableBranchPublished','exactUpstream','refspecDenied','unknownRemoteDenied','ownerWithheld'])
    assert.equal(proof[key],true,key);
  Object.assign(proof,{serviceSha256:canonicalSha,releaseArtifactSha256:archiveSha});
}

const root = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-linux-stdio-release-'));
const json = f => JSON.parse(fs.readFileSync(f, 'utf8'));
const env = { HOME:root, TMPDIR:root, PATH:path.dirname(process.execPath) + ':/usr/bin:/bin', LC_ALL:'C',
  npm_config_offline:'true', npm_config_update_notifier:'false', npm_config_audit:'false', npm_config_fund:'false',
  npm_config_userconfig:path.join(root,'user.npmrc'), npm_config_globalconfig:path.join(root,'global.npmrc') };
function run(exe, args, cwd, timeout, extraEnv = {}) {
  const r = spawnSync(exe, args, { cwd, env:{ ...env, ...extraEnv }, timeout, encoding:'utf8', maxBuffer:2*1024*1024 });
  if (r.error) throw r.error;
  assert.equal(r.status, 0, r.stderr.slice(-2000) || `child did not finish: ${path.basename(exe)}`);
  return r.stdout;
}
async function digest(file, algorithm, encoding) {
  const hash = createHash(algorithm);
  for await (const bytes of fs.createReadStream(file)) hash.update(bytes);
  return hash.digest(encoding);
}
function archiveManifest(file) {
  return JSON.parse(run('/usr/bin/tar', ['-xOzf', file, 'package/package.json'], root, 30000));
}

function checkInstalledPlainLocalSetup(install, packageRoot) {
  const launcher = path.join(install, 'node_modules', '.bin', 'rel-ai-mcp-http');
  const owner = path.join(packageRoot, 'src', 'localSetupOwner.js');
  assert.equal(fs.realpathSync(launcher),path.join(packageRoot, 'bin', 'rel-ai-mcp-http.js'));
  assert.match(fs.readFileSync(owner,'utf8'), /installedPlainLocalSetup\.js/u);
  assert.doesNotMatch(fs.readFileSync(owner,'utf8'), /prepareSetup|workWriterLifetime/u);
  const profile = () => {
    const home = fs.mkdtempSync(path.join(root,'plain-setup-'));
    return {home, config:path.join(home,'configuration','config.json'), state:path.join(home,'state')};
  };
  const invoke = ({home,config,state}, opts = []) => spawnSync(process.execPath,[launcher,'--initialize-local',...opts],{
    cwd:home,env:{HOME:home,TMPDIR:home,LC_ALL:'C',PATH:'/usr/bin:/bin',
      REL_AI_MCP_CONFIG:config,REL_AI_MCP_STATE_DIR:state},encoding:'utf8',timeout:10000,maxBuffer:8192
  });
  const ordinary = profile(), credential = path.join(ordinary.state,'.env');
  const proof = invoke(ordinary);
  assert(!proof.error && !proof.signal);
  assert.equal(proof.status,0,'installed plain setup did not complete');
  assert.equal(proof.stderr,'');
  const receipt = JSON.parse(proof.stdout);
  const fileIdentity = file => {
    const info = fs.lstatSync(file,{bigint:true});
    assert(info.isFile() && info.nlink === 1n && (info.mode & 0o777n) === 0o600n);
    return {device:String(BigInt.asUintN(64,info.dev)),inode:String(BigInt.asUintN(64,info.ino))};
  };
  assert.deepEqual(receipt,{ok:true,files:{config:fileIdentity(ordinary.config),credentials:fileIdentity(credential)}});
  const beforeConfig = fs.readFileSync(ordinary.config), beforeCredential = fs.readFileSync(credential);
  assert.equal(JSON.parse(beforeConfig).stateDir,ordinary.state);
  assert(/^REL_AI_MCP_TOKEN="[A-Za-z0-9_-]{43}"$/mu.test(beforeCredential.toString('utf8')),
    'the native setup did not seed the expected private local bearer');
  assert(!fs.existsSync(path.join(ordinary.state,'connection.json')));
  assert(!fs.existsSync(path.join(ordinary.state,'work-writer-lifetime-v1.sqlite')));
  assert.equal(invoke(ordinary).status,1);
  assert(fs.readFileSync(ordinary.config).equals(beforeConfig));
  assert(fs.readFileSync(credential).equals(beforeCredential));
  const conflicting = profile();
  assert.equal(invoke(conflicting,['--port','3344']).status,1);
  assert(!fs.existsSync(conflicting.config) && !fs.existsSync(conflicting.state));
  const enrolled = profile();
  fs.mkdirSync(enrolled.state,{mode:0o700});
  const slot = path.join(enrolled.state,'work-writer-lifetime-v1.sqlite');
  fs.writeFileSync(slot,'',{flag:'wx',mode:0o600});
  assert.equal(invoke(enrolled).status,1);
  assert(!fs.existsSync(enrolled.config) && !fs.existsSync(path.join(enrolled.state,'.env')));
  assert.deepEqual(fs.readdirSync(enrolled.state),['work-writer-lifetime-v1.sqlite']);
  const withheld = profile();
  const canonical = path.join(packageRoot,'bin','relai-native','linux-x64','relai-mcp');
  const missing = canonical + '.plain-setup-withheld';
  assert(!fs.existsSync(missing));
  fs.renameSync(canonical,missing);
  try {
    const denied = invoke(withheld);
    assert(!denied.error && !denied.signal);
    assert.equal(denied.status,1);
    assert.equal(denied.stdout,'');
    assert(!fs.existsSync(withheld.config) && !fs.existsSync(withheld.state));
  } finally { fs.renameSync(missing,canonical); }
  // The preloader observes only these two boundaries inside the existing
  // elected npm launcher. It runs ordinary plain npm setup as a separate
  // process, whose pinned canonical Rust child must obey the same claim.
  const observer = path.join(root,'local-setup-race.cjs');
  fs.writeFileSync(observer, String.raw`
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const {spawnSync} = require('node:child_process');
const {syncBuiltinESMExports} = require('node:module');
const {HOME,REL_AI_MCP_STATE_DIR:state,REL_AI_MCP_CONFIG:config,
       RELAI_SETUP_RACE:mode,RELAI_SETUP_WITNESS:witness}=process.env;
const launcher=process.argv[1], marker='.relai-local-setup-claim-v1';
assert.equal(path.dirname(state),HOME);
assert.equal(config,path.join(state,'config.json'));
assert.equal(witness,path.join(HOME,'race-witness'));
assert.equal(path.basename(HOME).startsWith('plain-setup-'),true);
assert(['after-mkdir','after-claim'].includes(mode));
let observed=false;
function plain() {
  if(observed) return;
  observed=true;
  const child=spawnSync(process.execPath,[launcher,'--initialize-local'],{
    cwd:HOME,env:{HOME,TMPDIR:HOME,LC_ALL:'C',PATH:'/usr/bin:/bin',
      REL_AI_MCP_CONFIG:config,REL_AI_MCP_STATE_DIR:state},encoding:'utf8',timeout:10000,maxBuffer:8192
  });
  assert(!child.error && !child.signal);
  if(mode==='after-mkdir'){
    assert.equal(child.status,0);
    assert.equal(JSON.parse(child.stdout).ok,true);
    assert.deepEqual(fs.readdirSync(state).sort(),['.env','config.json']);
  }else{
    assert.equal(child.status,1);
    assert.equal(child.stdout,'');
    assert.deepEqual(fs.readdirSync(state),[marker]);
  }
  fs.writeFileSync(witness,mode,{flag:'wx',mode:0o600});
}
const mkdir=fs.mkdirSync;
fs.mkdirSync=function(directory,options){
  const result=mkdir(directory,options);
  if(mode==='after-mkdir' && directory===state) plain();
  return result;
};
const open=fs.openSync;
fs.openSync=function(name,...args){
  const result=open(name,...args);
  if(mode==='after-claim' && typeof name==='string' && path.basename(name)===marker
    && fs.realpathSync.native(path.dirname(name))===state) plain();
  return result;
};
syncBuiltinESMExports();
`, {flag:'wx',mode:0o600});
  for (const [mode,expectedStatus] of [['after-mkdir',1],['after-claim',0]]) {
    const {home,state} = profile(), config = path.join(state,'config.json'), witness = path.join(home,'race-witness');
    const elected = spawnSync(process.execPath,['--require',observer,launcher,'--initialize-local','--fresh-work-writer'],{
      cwd:home,env:{HOME:home,TMPDIR:home,LC_ALL:'C',PATH:'/usr/bin:/bin',REL_AI_MCP_CONFIG:config,
        REL_AI_MCP_STATE_DIR:state,RELAI_SETUP_RACE:mode,RELAI_SETUP_WITNESS:witness},
      encoding:'utf8',timeout:15000,maxBuffer:8192
    });
    assert(!elected.error && !elected.signal);
    assert.equal(elected.status,expectedStatus,'the paired first-run CLI selected the wrong owner');
    assert.equal(fs.readFileSync(witness,'utf8'),mode,'the nominated publication boundary was not reached');
    const stateNames = fs.readdirSync(state).sort();
    const shape = JSON.parse(fs.readFileSync(config,'utf8'));
    if (mode === 'after-mkdir') {
      assert.equal(elected.stdout,'');
      assert.deepEqual(stateNames,['.env','config.json']);
      assert.equal(shape.requiredWorkWriterEpoch,undefined);
    } else {
      assert.equal(JSON.parse(elected.stdout).ok,true);
      assert.match(shape.requiredWorkWriterEpoch,/^2:/u);
      assert.deepEqual(stateNames,['.env','config.json','durable-state.sqlite','work-writer-lifetime-v1.sqlite']);
    }
  }
  return {normalCli:true,receiptPinned:true,existingUnchanged:true,writerSlotUntouched:true,
    withheldNoFallback:true,crossOwnerFirstRunExclusive:true};
}

async function checkInstalledLiveProfile(packageRoot, stage2Artifact, snapshotArtifact, searchArtifact, statusSelected) {
  const nativeDir = path.join(packageRoot, 'bin', 'relai-native', 'linux-x64');
  const canonical = path.join(nativeDir, 'relai-mcp');
  const binary = fs.lstatSync(canonical);
  assert(binary.isFile() && (binary.mode & 0o111) !== 0 && (binary.mode & 0o022) === 0);
  assert.equal(await digest(canonical, 'sha256', 'hex'), canonicalSha);
  assert.deepEqual(json(path.join(nativeDir, 'installed-actions.json')), {
    schemaVersion:1, platform:'linux', arch:'x64', binary:'relai-mcp', protocol:2,
    sha256:canonicalSha, size:binary.size
  });

  // Run the normal authenticated service (not the fixture's isolated mode).
  // Do not open SQLite or seed readiness; only the installed normal owner
  // can establish a real Work success and retain the live WAL companions.
  const home = fs.mkdtempSync(path.join(root, 'live-profile-'));
  const stateDir = path.join(home, 'state'), projectDir = path.join(home, 'project');
  const configPath = path.join(home, 'config.json'), token = 'installed-live-profile-fixture-credential';
  const workspace = 'profile-lifecycle';
  for (const dir of [stateDir, projectDir]) fs.mkdirSync(dir, {mode:0o700});
  fs.writeFileSync(path.join(projectDir, 'fixture.txt'), 'retained profile\n', {mode:0o600});
  const otherDir = path.join(home,'process-other');
  fs.mkdirSync(otherDir,{mode:0o700});
  const workspaces = {[workspace]:{path:projectDir}, 'process-other':{path:otherDir}};
  const records = await seedInstalledProcessList({packageRoot,state:stateDir,httpWorkspace:workspace,
    workspaces:{[workspace]:projectDir,'process-other':otherDir}});
  if (searchArtifact) {
    const searchDir = path.join(home,'text-search');
    fs.mkdirSync(searchDir,{mode:0o700});
    workspaces['text-search'] = {path:searchDir};
  }
  fs.writeFileSync(configPath, JSON.stringify({version:7, stateDir,
    telemetry:{usageReportingEnabled:false, diagnosticsEnabled:false, endpoint:''},
    workspaces}), {mode:0o600});
  // Snapshot must still observe precisely its original one-file workspace.
  // The same live HTTP profile gives Search its own Git and plain sources.
  const searchFixture = searchArtifact && prepareInstalledTextSearch({
    workspace:'text-search',project:path.join(home,'text-search')
  });
  const launches = [], stage2Frames = [], stage2Correlations = new Set();
  const beginIssuers = [], beginPeer = {launches,stage2Frames,stage2Correlations};
  const typeScript = observeInstalledTypeScript(packageRoot);
  const observe = (stage2Artifact || snapshotArtifact || searchArtifact) && observeInstalledExecutableDescriptors([{
    binaryPath:canonical, sha256:canonicalSha, kind:'canonical'
  }]);
  const start = async () => startHttpTestServer({root:packageRoot, configPath, stateDir, token,
    pushArtifact:stage2Artifact ?? snapshotArtifact ?? searchArtifact, port:await reserveHttpTestPort(),
    onStderrLine:observe ? (line,pid) => {
      if (line.startsWith('REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH=')) stage2Frames.push(line);
      const provider = typeScript(line);
      const launch = /^\s*file: '([^']+)',?$/u.exec(line);
      if (launch) launches.push(observe(line,pid) ??
        (['/usr/bin/cat','/usr/bin/google-chrome','which'].includes(launch[1]) ? launch[1] : ['git','/usr/bin/git','/bin/git'].includes(launch[1]) ? 'git-observation' : provider ? 'typescript-observation' : 'unverified'));
    } : undefined,
    env:{HOME:home, TMPDIR:home, PATH:env.PATH, DISPLAY:'', WAYLAND_DISPLAY:'', REL_AI_UI_CHROMIUM_PATH:'',
      REL_AI_MCP_ISOLATED:'0', REL_AI_MCP_DISABLE_UPDATE_CHECK:'1',
      REL_AI_CHATGPT_WEB_BEARER:'', REL_AI_CHATGPT_WEB_COOKIE:'',
      REL_AI_REDUCED_BACKGROUND_WORK:'1',
      ...(observe ? {NODE_DEBUG:'child_process',REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH:'1'} : {NODE_DEBUG:''})}});
  async function verifyWorkRead(call, args) {
    const before = launches.length, dispatchStart = stage2Frames.length;
    const result = await call('relai_read', args);
    assert.equal(result.workspace, workspace);
    assert.equal(result.items[0].content, 'retained profile\n');
    if (stage2Artifact) {
      assert.deepEqual(launches.slice(before),['canonical'], 'the default Work Read used an unexpected owner');
      await waitForInstalledStage2Dispatch(stage2Frames, dispatchStart, {
        transport:'streamable-http',label:'public Work Read',correlations:stage2Correlations
      });
    }
  }
  async function stopNormally(server) {
    const closed = once(server.child, 'close');
    const timer = setTimeout(() => server.child.kill('SIGKILL'), 10_000);
    try {
      const exitObservedBeforeSignal = server.child.exitCode !== null || server.child.signalCode !== null;
      const signalSent = server.child.kill('SIGTERM');
      const result = await closed;
      let diagnostic = 'installed service did not close cleanly';
      if (result[0] !== 0 || result[1] !== null) {
        // Keep stderr private: NODE_DEBUG includes child environments and paths.
        const stderr = server.getStderr();
        const tail = stderr.slice(-16_384), firstBreak = tail.indexOf('\n');
        const lines = stderr.length <= tail.length ? tail : firstBreak < 0 ? '' : tail.slice(firstBreak + 1);
        const facts = [
          [/^\[rel-ai-mcp-http\] Shutdown cleanup could not be confirmed\.$/m, 'close-or-cleanup-unconfirmed'],
          [/^\[rel-ai-mcp-http\] SIGTERM shutdown failed: /m, 'shutdown-threw'],
          [/^\[rel-ai-mcp-http\] fatal: /m, 'launcher-fatal'],
          [/^\[rel-ai-mcp\] Server error: /m, 'http-listener-error'],
          [/^node:internal\/(?:modules\/run_main|process\/promises):\d+\n[ \t]+triggerUncaughtException\($/m, 'node-uncaught'],
          [/^\[rel-ai-mcp\] Port \d+ is already in use\. Stop the other process or use --port to pick a different port\.$/m,
            'http-port-in-use']
        ].filter(([pattern]) => pattern.test(lines)).map(([,label]) => label);
        const marker = facts.length === 1 ? facts[0] : facts.length ? 'ambiguous' : 'none';
        const shutdown = readInstalledHttpShutdownFailure(stderr);
        const phases = shutdown
          ? `, httpClose=${shutdown.http}, ownerCleanup=${shutdown.owner}, ownerSteps=${shutdown.ownerSteps.join('|') || 'none'}` : '';
        diagnostic += ` (marker=${marker}${phases}, exitObservedBeforeSignal=${exitObservedBeforeSignal}, signalSent=${signalSent})`;
      }
      assert.deepEqual(result, [0, null], diagnostic);
    } finally { clearTimeout(timer); }
  }
  function journalInodes() {
    return ['wal','shm'].map(kind => {
      const st = fs.lstatSync(path.join(stateDir, `durable-state.sqlite-${kind}`), {bigint:true});
      assert(st.isFile() && st.nlink === 1n, 'current private WAL companion required');
      return st.ino;
    });
  }
  let server, closeUiPage;
  try {
    server = await start();
    let session = await createHttpMcpSession(server.base, {token});
    const send = (name,args) => {
      const issue = () => session.request('tools/call',{name,arguments:args});
      return name === 'relai_work' && args.action === 'begin'
        ? observeInstalledBegin(beginPeer,'streamable-http',beginIssuers,issue) : issue();
    };
    const call = async (name, args) => {
      const reply = await send(name,args);
      assert.equal(reply.response.status, 200);
      assert.equal(reply.body.result?.isError, false, reply.body.result?.structuredContent?.error);
      return reply.body.result.structuredContent;
    };
    const pendingStep = {id:'read', title:'Read fixture', status:'pending'};
    const progress = {id:'read', status:'completed', detail:'Read the installed fixture.'};
    const begin = await call('relai_work', {action:'begin', mode:'normal', bootstrap:'none',
      title:'Installed first Read fixture', objective:'Read the fixture file.', steps:[pendingStep]});
    const work_id = begin.work_id;
    assert.match(work_id ?? '', /^[0-9a-f-]{36}$/);
    assert.equal(begin.workspace, undefined, 'normal Work begin must not pre-bind this fixture');
    const statusDispatches = [];
    const status = async () => {
      const before = launches.length, start = stage2Frames.length;
      const value = await call('relai_work', {action:'status', work_id, detail:'compact', maxResponseBytes:262144});
      statusDispatches.push(...await waitForInstalledStage2Dispatch(stage2Frames,start,{
        transport:'streamable-http',routedBinding:'relai_work:status',label:'HTTP first-bind Work Status',
        correlations:stage2Correlations
      }));
      assert.deepEqual(launches.slice(before),['canonical']);
      return value;
    };
    const beforePlan = (await status()).task.plan;
    assert.deepEqual(beforePlan.steps, [pendingStep]);
    const checkSettledPlan = async () => assert.deepEqual((await status()).task.plan, {
      ...beforePlan, revision:beforePlan.revision + 1, steps:[{...pendingStep, ...progress}]
    });
    const before = journalInodes();
    // Wait for an ordinary request with no Work DB handle of its own. Once
    // Begin has returned, its short-lived writer must not be the keeper.
    assert((await session.request('server/discover', {})).body.result);
    await new Promise(resolve => setTimeout(resolve,250));
    const args = {work_id, paths:['fixture.txt'], guidanceMode:'none'};
    // A single public call must commit first workspace binding and inline
    // progress through the real installed owner; the fixture never seeds it.
    await verifyWorkRead(call,{...args, workspace, taskProgress:progress});
    await checkSettledPlan();
    assert.deepEqual(journalInodes(), before);
    // Withholding the selected executable invalidates its pinned ctime for the
    // rest of this service lifetime. Run this denial before the existing normal
    // restart, leaving Snapshot's independent withdrawal last on the new server.
    const textSearch = searchArtifact && await verifyInstalledTextSearch({fixture:searchFixture,statusSelected,
      launches,stage2Frames,stage2Correlations,transport:'streamable-http',stage2Artifact:searchArtifact,
      request:async(name,args) => {
        const reply = await send(name,args);
        assert.equal(reply.response.status,200);
        return reply.body;
      }});
    await stopNormally(server);
    server = await start();
    session = await createHttpMcpSession(server.base, {token});
    journalInodes();
    // No workspace argument after restart: the same Work binding must be
    // recovered from normal persisted state, without applying progress again.
    await verifyWorkRead(call,args);
    await checkSettledPlan();
    let reviewReplay;
    const peer = {launches,stage2Frames,stage2Correlations,pushLaunches:server.pushLaunches};
    const {verifyLoss,...processList} = await checkHttpProcessList({session,workspace,work_id,records,peer});
    const {verifyLoss:verifyReadLoss,...processRead} = await checkInstalledProcessRead({
      peer,workspace,work_id,records,transport:'streamable-http',request:async args => {
        const reply = await session.request('tools/call',{name:'relai_process',arguments:args});
        assert.equal(reply.response.status,200);
        return reply.body.result;
      }
    });
    // Recover the same history from the ordinary installed state after the
    // restart. No fixture opens, edits or seeds the live database.
    const historyArgs = {workspace,action:'history',maxResponseBytes:65536};
    const historyDispatches = [];
    for (const scope of [{kind:'tasks'},{kind:'activity',taskId:work_id}]) {
      const before = launches.length, start = stage2Frames.length;
      const page = await call('relai_work',{...historyArgs,...scope});
      historyDispatches.push(...await waitForInstalledStage2Dispatch(stage2Frames,start,{
        transport:'streamable-http',routedBinding:'relai_work:history',
        label:'HTTP Work History '+scope.kind,correlations:stage2Correlations
      }));
      assert.deepEqual(launches.slice(before),['canonical']);
      assert.equal(page.kind,scope.kind);
      const rows = scope.taskId ? page.entries : page.tasks;
      assert(rows.length > 0 && rows.every(row => row.workspace === workspace && row.work_id === work_id));
      assert.doesNotMatch(JSON.stringify(page),/"(?:historyRevision|principalFingerprint|utf16)":/);
    }
    const goalProof = await installedGoalStatus({
      workspace,peer,transport:'streamable-http',serviceSha256:canonicalSha,releaseArtifactSha256:archiveSha,state:stateDir,
      request:async args => {
        const result = await session.request('tools/call',{name:'relai_work',arguments:args});
        assert.equal(result.response.status,200);
        return result.body.result;
      }
    });
    const {verifyLoss:verifyDiagnosticLoss,...diagnostics} = stage2Artifact
      ? await checkHttpDiagnostics({session,workspace,work_id,peer}) : {};
    const {verifyLoss:verifyChecksLoss,...checks} = stage2Artifact
      ? await checkHttpChecks({session,workspace,work_id,peer}) : {};
    const {verifyLoss:verifyHttpLoss,...httpHealthProbe} = stage2Artifact
      ? await installedConfiguredHttp({state:stateDir,workspace,work_id,transport:'streamable-http',peer,
        invoke:async params => {
          const reply = await session.request('tools/call',params);
          assert.equal(reply.response.status,200);
          return reply.body.result;
        }}) : {};
    let processWriteProof;
    let verifyInspectLoss, inspectReadiness, inspectSymbol, inspectTrace, inspectHover, inspectReferences, inspectDefinition, inspectImplementation, inspectImpact, inspectRelated, inspectArchitecture, inspectAudit, semanticSearch, verifyComputerLoss, verifyComputerStopLoss, computerStatus, computerStop, verifyComputerAppLoss, computerApproveApp, computerRevokeApp, verifyBrowserLoss, browserStatus, verifyUiLoss, verifyUiShutdown, uiConsole, uiNetwork, uiInteract, uiNavigate, uiReload, uiScreenshot, uiSnapshot, uiStart, uiViewport, uiStop;
    const snapshot = await checkHttpSnapshot({session,call,workspace,work_id,canonical,peer,
      checkHistoryUnavailable:async () => {
        await goalProof.checkWithheld();
        const absent = await session.request('tools/call',{name:'relai_work',arguments:{
          action:'status',work_id,detail:'compact',maxResponseBytes:262144}});
        assert.equal(absent.response.status,200);
        assert.equal(absent.body.result?.isError,true);
        const failure = absent.body.result.structuredContent;
        assert.equal(failure.errorCode,'NATIVE_ACTION_UNAVAILABLE');
        assert(!failure.task && !failure.backgroundOperation && !failure.backgroundOperations);
        const denied = await session.request('tools/call',{name:'relai_work',arguments:historyArgs});
        assert.equal(denied.response.status,200);
        assert.equal(denied.body.result?.isError,true);
        const data = denied.body.result.structuredContent;
        assert.equal(data.errorCode,'NATIVE_ACTION_UNAVAILABLE');
        assert(!data.entries && !data.tasks);
      },
      verifyListLoss:async () => {
        await verifyLoss();
        await verifyReadLoss();
        await processWriteProof?.verifyLoss();
        if (verifyDiagnosticLoss) await verifyDiagnosticLoss();
        if (verifyChecksLoss) await verifyChecksLoss();
        if (verifyHttpLoss) await verifyHttpLoss();
        if (verifyInspectLoss) await verifyInspectLoss();
        if (verifyBrowserLoss) await verifyBrowserLoss();
        if (verifyUiLoss) await verifyUiLoss();
        if (verifyComputerLoss) await verifyComputerLoss();
        if (verifyComputerStopLoss) await verifyComputerStopLoss();
        if (verifyComputerAppLoss) await verifyComputerAppLoss();
      },beforeWithdrawal:async () => {
        const request = async (name,args) => {
          const reply = await session.request('tools/call',{name,arguments:args});
          assert.equal(reply.response.status,200);
          return reply.body.result;
        };
        if (stage2Artifact) {
          const computerOptions = {fixtureConfig:configPath,fixtureState:stateDir,
            workspace,work_id,transport:'streamable-http',peer,invoke:({name,arguments:args}) => request(name,args)};
          ({verifyLoss:verifyComputerLoss,...computerStatus} = await installedComputerStatus(computerOptions));
          ({verifyLoss:verifyComputerStopLoss,...computerStop} = await installedComputerStop(computerOptions));
          ({verifyLoss:verifyComputerAppLoss,computerApproveApp,computerRevokeApp} = await installedComputerAppMembership(computerOptions));
          assert.deepEqual([typeof verifyComputerAppLoss,computerApproveApp.dispatches.length,computerRevokeApp.dispatches.length],['function',1,1]);
          ({verifyLoss:verifyBrowserLoss,...browserStatus} = await installedBrowserStatus({
            workspace,work_id,transport:'streamable-http',peer,invoke:({name,arguments:args}) => request(name,args)
          }));
          ({verifyLoss:verifyUiLoss,verifyShutdown:verifyUiShutdown,closePage:closeUiPage,uiConsole,uiNetwork,uiInteract,uiNavigate,uiReload,uiScreenshot,uiSnapshot,uiStart,uiViewport,...uiStop} = await installedUiStop({
            workspace,work_id,transport:'streamable-http',peer,parent:server.child.pid,tmp:home,
            invoke:({name,arguments:args}) => request(name,args)
          }));
          ({verifyLoss:verifyInspectLoss,inspectReadiness,inspectSymbol,inspectTrace,inspectHover,inspectReferences,inspectDefinition,inspectImplementation,inspectImpact,inspectRelated,inspectArchitecture,inspectAudit,semanticSearch} = await installedInspectActions({
            project:projectDir,workspace,work_id,transport:'streamable-http',peer,
            invoke:({name,arguments:args}) => request(name,args)
          }));
        }
        const proof = await verifyPublicReviewReplay({workspace,project:projectDir,state:stateDir,
          work_id,peer,request,transport:'streamable-http',statusSelected});
        reviewReplay = proof.receipt;
        if (stage2Artifact) {
          processWriteProof = await checkInstalledProcessWrite({workspace,work_id,state:stateDir,peer,
            transport:'streamable-http',request:args => request('relai_process',args),
            serviceSha256:canonicalSha,releaseArtifactSha256:archiveSha});
        }
        return proof.assertWithheld;
      }});
    assert.equal(reviewReplay.draftPr.dispatches.length,2);
    assert.equal(reviewReplay.commit.dispatches.length,2);
    assert.equal(reviewReplay.restore.dispatches.length,2);
    assert.equal(reviewReplay.draftPr.canonicalWithheld,true);
    assert.equal(reviewReplay.commit.canonicalWithheld,true);
    assert.equal(reviewReplay.restore.canonicalWithheld,true);
    Object.assign(reviewReplay.draftPr,{serviceSha256:canonicalSha,releaseArtifactSha256:archiveSha});
    Object.assign(reviewReplay.commit,{serviceSha256:canonicalSha,releaseArtifactSha256:archiveSha});
    verifyInstalledPushProof(reviewReplay.push,false,canonicalSha,archiveSha);
    Object.assign(reviewReplay.restore,{serviceSha256:canonicalSha,releaseArtifactSha256:archiveSha});
    assert.equal(reviewReplay.canonicalWithheld,true);
    assert.equal(reviewReplay.checkpointDispatches.length,2);
    assert.equal(reviewReplay.checkpointWithheld,true);
    assert.equal(reviewReplay.diffDispatches.length,4);
    assert.equal(reviewReplay.diffWithheld,true);
    assert.equal(reviewReplay.edit.dispatches.length,2);
    assert.equal(reviewReplay.edit.canonicalWithheld,true);
    Object.assign(reviewReplay.edit,{serviceSha256:canonicalSha,releaseArtifactSha256:archiveSha});
    assert.equal(reviewReplay.tidyRun.dispatches.length,2);
    assert.equal(reviewReplay.tidyRun.canonicalWithheld,true);
    Object.assign(reviewReplay.tidyRun,{serviceSha256:canonicalSha,releaseArtifactSha256:archiveSha});
    assert.equal(reviewReplay.tidyPlan.dispatches.length,3);
    assert.equal(reviewReplay.tidyPlan.canonicalWithheld,true);
    if (stage2Artifact) {
      for (const proof of [computerStatus,computerStop,computerApproveApp,computerRevokeApp]) Object.assign(proof,{canonicalUnavailable:true,serviceSha256:stage2Artifact.serviceSha256,
        releaseArtifactSha256:stage2Artifact.archiveSha256});
      for (const proof of [uiConsole,uiNetwork,uiInteract,uiNavigate,uiReload,uiScreenshot,uiSnapshot,uiStart,uiViewport,uiStop]) Object.assign(proof,{canonicalUnavailable:true,serviceSha256:stage2Artifact.serviceSha256,
        releaseArtifactSha256:stage2Artifact.archiveSha256});
      Object.assign(browserStatus,{canonicalUnavailable:true,serviceSha256:stage2Artifact.serviceSha256,
        releaseArtifactSha256:stage2Artifact.archiveSha256});
      Object.assign(inspectDefinition,{serviceSha256:stage2Artifact.serviceSha256,
        releaseArtifactSha256:stage2Artifact.archiveSha256});
      Object.assign(inspectImpact,{serviceSha256:stage2Artifact.serviceSha256,
        releaseArtifactSha256:stage2Artifact.archiveSha256});
      Object.assign(inspectImplementation,{serviceSha256:stage2Artifact.serviceSha256,
        releaseArtifactSha256:stage2Artifact.archiveSha256});
      Object.assign(inspectRelated,{serviceSha256:stage2Artifact.serviceSha256,
        releaseArtifactSha256:stage2Artifact.archiveSha256});
      Object.assign(inspectArchitecture,{serviceSha256:stage2Artifact.serviceSha256,
        releaseArtifactSha256:stage2Artifact.archiveSha256});
      Object.assign(inspectAudit,{serviceSha256:stage2Artifact.serviceSha256,
        releaseArtifactSha256:stage2Artifact.archiveSha256});
      Object.assign(semanticSearch,{serviceSha256:stage2Artifact.serviceSha256,
        releaseArtifactSha256:stage2Artifact.archiveSha256});
      Object.assign(inspectReferences,{serviceSha256:stage2Artifact.serviceSha256,
        releaseArtifactSha256:stage2Artifact.archiveSha256});
      Object.assign(inspectHover,{serviceSha256:stage2Artifact.serviceSha256,
        releaseArtifactSha256:stage2Artifact.archiveSha256});
      Object.assign(inspectSymbol,{serviceSha256:stage2Artifact.serviceSha256,
        releaseArtifactSha256:stage2Artifact.archiveSha256});
      Object.assign(inspectTrace,{serviceSha256:stage2Artifact.serviceSha256,
        releaseArtifactSha256:stage2Artifact.archiveSha256});
      Object.assign(inspectReadiness,{canonicalUnavailable:true,serviceSha256:stage2Artifact.serviceSha256,
        releaseArtifactSha256:stage2Artifact.archiveSha256});
      Object.assign(httpHealthProbe,{canonicalUnavailable:true,serviceSha256:stage2Artifact.serviceSha256,
        releaseArtifactSha256:stage2Artifact.archiveSha256});
      Object.assign(checks,{canonicalUnavailable:true,serviceSha256:stage2Artifact.serviceSha256,
        releaseArtifactSha256:stage2Artifact.archiveSha256});
      diagnostics.canonicalUnavailable = true;
      diagnostics.serviceSha256 = stage2Artifact.serviceSha256;
      diagnostics.releaseArtifactSha256 = stage2Artifact.archiveSha256;
    }
    processList.canonicalUnavailable = true;
    processRead.canonicalUnavailable = true;
    // The withheld inode changed ctime and is intentionally untrusted in
    // this process. Restart normally before proving the unchanged plan.
    await stopNormally(server);
    await verifyUiShutdown?.();
    processWriteProof?.verifyShutdown();
    server = await start();
    session = await createHttpMcpSession(server.base, {token});
    await checkSettledPlan();
    await goalProof.checkRestored();
    assert.equal(statusDispatches.length,4);
    await stopNormally(server);
    return {...(textSearch ? {textSearch}:{}),
      workBegin:{...goalProof.beginReceipt,supporting:beginIssuers},goalStatus:goalProof.receipt,goalPause:goalProof.pauseReceipt,goalStop:goalProof.stopReceipt,goalResume:goalProof.resumeReceipt,goalUpdate:goalProof.updateReceipt,workFinish:goalProof.finishReceipt,workComplete:goalProof.completeReceipt,
      workHistory:{dispatches:historyDispatches,canonicalWithheld:true,persistedAfterRestart:true},
      workStatus:{dispatches:statusDispatches,canonicalWithheld:true,persistedAfterRestart:true},
      ...(processWriteProof ? {processStart:processWriteProof.startReceipt,processWrite:processWriteProof.receipt,processStop:processWriteProof.stopReceipt} : {}),
      canonicalSha256:canonicalSha, snapshot, processList, processRead, reviewReplay, ...(stage2Artifact ? {diagnostics,checks,httpHealthProbe,inspectReadiness,inspectSymbol,inspectTrace,inspectHover,inspectReferences,inspectDefinition,inspectImplementation,inspectImpact,inspectRelated,inspectArchitecture,inspectAudit,semanticSearch,computerStatus,computerStop,computerApproveApp,computerRevokeApp,browserStatus,uiConsole,uiNetwork,uiInteract,uiNavigate,uiReload,uiScreenshot,uiSnapshot,uiStart,uiViewport,uiStop} : {}), journalRetained:true, sameOwnerAfterRestart:true,
      publicFirstBindAndInlineProgress:true, persistedPlanAfterRestart:true,
      productionRustReadVerified:Boolean(stage2Artifact)};
  } finally {
    await closeUiPage?.();
    if (server) await stopHttpTestServer(server.child);
    fs.rmSync(home, {recursive:true, force:true});
  }
}

try {
  const install = path.join(root, 'prefix'), archive = path.join(root, 'release.tgz');
  fs.mkdirSync(install, { mode:0o700 });
  fs.copyFileSync(tarball, archive, fs.constants.COPYFILE_EXCL);
  assert.equal(await digest(archive, 'sha256', 'hex'), archiveSha, 'release archive digest mismatch');
  const packed = archiveManifest(archive), manifest = json(path.join(project, 'package.json'));
  assert.equal(packed.name, 'rel-ai-mcp'); assert.equal(packed.version, manifest.version);
  const lock = json(path.join(project, 'package-lock.json')).packages;
  const bundled = new Set(packed.bundleDependencies);
  const pending = new Set(Object.keys(packed.dependencies).filter(name => !bundled.has(name)));
  const dependencies = { [packed.name]:'file:' + archive };
  let n = 0;
  for (const name of pending) {
    const row = lock['node_modules/' + name];
    assert(row && /^sha512-[A-Za-z0-9+/]{86}==$/.test(row.integrity), `missing SHA-512 lock entry for ${name}`);
    assert.equal(new URL(row.resolved).origin, 'https://registry.npmjs.org');
    const key = Buffer.from(row.integrity.slice(7), 'base64').toString('hex');
    const local = path.join(root, `locked-${++n}.tgz`);
    fs.copyFileSync(path.join(cache, '_cacache', 'content-v2', 'sha512', key.slice(0,2), key.slice(2,4), key.slice(4)), local, fs.constants.COPYFILE_EXCL);
    assert.equal(await digest(local, 'sha512', 'hex'), key, `npm input digest mismatch: ${name}`);
    const member = archiveManifest(local);
    assert.equal(member.name, name); assert.equal(member.version, row.version);
    dependencies[name] = 'file:' + local;
    for (const child of Object.keys({ ...row.dependencies, ...row.peerDependencies })) {
      if (row.optionalDependencies?.[child] || row.peerDependenciesMeta?.[child]?.optional) continue;
      // The current unbundled graph is flat. Never substitute a top-level tarball for a nested lock entry.
      assert(!lock[`node_modules/${name}/node_modules/${child}`], `nested runtime dependency needs explicit fixture support: ${child}`);
      pending.add(child);
    }
  }
  assert(pending.has('dompurify') && manifest.overrides.dompurify === lock['node_modules/dompurify'].version,
    'fixture must preserve production DOMPurify override');
  fs.writeFileSync(path.join(install, 'package.json'), JSON.stringify({
    name:'relai-linux-stdio-gate', private:true, version:'1.0.0', dependencies, overrides:{ dompurify:'$dompurify' }
  }), { mode:0o600, flag:'wx' });
  run(process.execPath, [npmCli, 'install', '--offline', '--ignore-scripts', '--no-audit', '--no-fund',
    '--omit=dev', '--omit=optional', '--prefix', install, '--cache', path.join(root,'npm-cache')], install, 120000);
  const packageRoot = path.join(install, 'node_modules', 'rel-ai-mcp');
  // This supplemental prerequisite owns a separate profile in another process.
  // Selected packages use public calls with close observers, without seeding.
  // Selector-off private imports/markers cannot bleed into public default gates.
  const privatePrerequisite = JSON.parse(run(process.execPath, [
    path.join(import.meta.dirname, 'helpers', 'installed-native-first-read.mjs'), packageRoot
  ], root, 90000));
  assert.equal(privatePrerequisite.productionDispatchProved,false);
  const receipt = JSON.parse(run(process.execPath, [path.join(import.meta.dirname, 'installed-read-acceptance.mjs'),
    install, archive, archiveSha, helperSha], root, 90000, { REL_AI_ACCEPTANCE_REPLAY_COVERAGE:'1' }));
  assert.equal(receipt.status, 'pass'); assert.equal(receipt.packageSha256, archiveSha);
  assert.equal(receipt.helperSha256, helperSha); assert.equal(receipt.legacyVerifierCallsChecked, true);
  assert.equal(privatePrerequisite.installedBindingSelected,receipt.normalReadBinding);
  receipt.canonicalFirstReadPrerequisite = privatePrerequisite;
  const stage2Artifact = detectInstalledStage2Artifact({ packageRoot, archive, archiveSha256:archiveSha,
    readBindingEnabled:receipt.normalReadBinding === true });
  if (stage2Artifact) {
    receipt.installedPlainLocalSetup = checkInstalledPlainLocalSetup(install,packageRoot);
    const {publicToolCatalog, ...queueOwnership} = await checkInstalledWorkspaceQueue({install,root,helperSha,stage2Artifact});
    receipt.workspaceQueueOwnership = queueOwnership;
    receipt.publicToolCatalogOwnership = publicToolCatalog;
    receipt.localMcpBearerOwnership = await checkInstalledLocalMcpBearer({packageRoot,root});
  }
  const execArtifact = stage2Artifact ?? detectInstalledStage2Artifact({packageRoot,archive,archiveSha256:archiveSha,
    bindingEnabled:receipt.execEvidence?.canonicalProcess === true});
  assert(execArtifact);
  assert.equal(execArtifact.serviceSha256,canonicalSha);
  assert.equal(receipt.execEvidence?.serviceSha256,canonicalSha);
  assert.equal(receipt.execEvidence?.releaseArtifactSha256,archiveSha);
  assert.equal(receipt.execEvidence?.canonicalUnavailable,true);
  assert.equal(receipt.workHistory?.serviceSha256,canonicalSha);
  assert.equal(receipt.workHistory?.releaseArtifactSha256,archiveSha);
  assert.equal(receipt.workHistory?.canonicalWithheld,true);
  if (requireRustRead) {
    assert(stage2Artifact && receipt.normalReadBinding === true,
      'a release selected for Rust Read cannot pass by running the unselected baseline');
  }
  assert.equal(fs.readFileSync(path.join(packageRoot,'src/mcp/installedSnapshotOwnership.js'),'utf8'),
    "export const INSTALLED_SNAPSHOT_OWNER = 'linux-x64-npm-rust';\n");
  assert(!fs.existsSync(path.join(packageRoot,'src/bridge/snapshotManifests.js')));
  const {isInstalledRustBinding} = await import(pathToFileURL(path.join(packageRoot,'src/mcp/installedRustActions.runtime.js')).href);
  assert.equal(isInstalledRustBinding('relai_process',{action:'list'}),true);
  assert.equal(isInstalledRustBinding('relai_process',{action:'read'}),true);
  assert.equal(isInstalledRustBinding('relai_process',{action:'write'}),true);
  assert.equal(fs.readFileSync(path.join(packageRoot,'src/mcp/installedProcessWriteOwnership.js'),'utf8'),
    "export const INSTALLED_PROCESS_WRITE_OWNER = 'linux-x64-npm-rust';\nexport const legacyProcessWrite = undefined;\n");
  assert(!fs.existsSync(path.join(packageRoot,'src/bridge/legacyProcessWrite.js')));
  assert.equal(isInstalledRustBinding('relai_process',{action:'start'}),true);
  assert.equal(fs.readFileSync(path.join(packageRoot,'src/mcp/installedProcessStartOwnership.js'),'utf8'),
    "export const INSTALLED_PROCESS_START_OWNER = 'linux-x64-npm-rust';\nexport const legacyProcessStart = undefined;\n");
  assert(!fs.existsSync(path.join(packageRoot,'src/bridge/legacyProcessStart.js')));
  assert.equal(isInstalledRustBinding('relai_process',{action:'stop'}),true);
  assert.equal(fs.readFileSync(path.join(packageRoot,'src/mcp/installedProcessStopOwnership.js'),'utf8'),
    "export const INSTALLED_PROCESS_STOP_OWNER = 'linux-x64-npm-rust';\nexport const legacyProcessStop = undefined;\n");
  assert(!fs.existsSync(path.join(packageRoot,'src/bridge/legacyProcessStop.js')));
  assert.equal(fs.readFileSync(path.join(packageRoot,'src/mcp/installedProcessReadOwnership.js'),'utf8'),
    "export const INSTALLED_PROCESS_READ_OWNER = 'linux-x64-npm-rust';\n");
  const readAdapter = fs.readFileSync(path.join(packageRoot,'src/bridge/legacyProcessRead.js'),'utf8');
  assert.match(readAdapter,/LEGACY_PROCESS_READ_OWNER_REMOVED/);
  assert.doesNotMatch(readAdapter,/readLogRange|processSnapshot|import /);
  assert.equal(receipt.processRead.serviceSha256,canonicalSha);
  assert.equal(receipt.processRead.releaseArtifactSha256,archiveSha);
  assert.equal(receipt.processRead.dispatches.length,3);
  assert.equal(receipt.processRead.canonicalUnavailable,true);
  assert.equal(fs.readFileSync(path.join(packageRoot,'src/mcp/installedProcessListOwnership.js'),'utf8'),
    "export const INSTALLED_PROCESS_LIST_OWNER = 'linux-x64-npm-rust';\n");
  const listAdapter = fs.readFileSync(path.join(packageRoot,'src/bridge/legacyProcessList.js'),'utf8');
  assert.match(listAdapter,/LEGACY_PROCESS_LIST_OWNER_REMOVED/);
  assert.doesNotMatch(listAdapter,/projectNativeProcessList|buildProcessList|import /);
  assert.equal(receipt.processList.serviceSha256,canonicalSha);
  assert.equal(receipt.processList.releaseArtifactSha256,archiveSha);
  assert.equal(receipt.processList.dispatches.length,7);
  assert.equal(receipt.processList.canonicalUnavailable,true);
  assert.equal(receipt.normalReplayBinding,true);
  assert.equal(isInstalledRustBinding('relai_changes',{action:'replay'}),true);
  assert.equal(isInstalledRustBinding('relai_changes',{checkpointId:'review_'+'x'.repeat(32)}),true);
  receipt.normalCheckpointBinding = isInstalledRustBinding('relai_changes',{action:'checkpoint'});
  assert.equal(receipt.normalCheckpointBinding,true);
  const issuer = fs.readFileSync(path.join(packageRoot,'src/reviewCheckpointIssuer.js'),'utf8');
  assert.match(issuer,/LEGACY_CHECKPOINT_OWNER_REMOVED/);
  assert.doesNotMatch(issuer,/import|writeJsonAtomic|randomBytes/);
  receipt.normalDiffBinding = isInstalledRustBinding('relai_changes',{action:'diff'});
  assert.equal(receipt.normalDiffBinding,true);
  assert.equal(isInstalledRustBinding('relai_changes',{}),true);
  assert.equal(isInstalledRustBinding('relai_changes',{path:'file.txt'}),true);
  receipt.normalTidyPlanBinding = isInstalledRustBinding('relai_changes',{action:'tidy_plan'});
  assert.equal(receipt.normalTidyPlanBinding,true);
  assert.equal(isInstalledRustBinding('relai_changes',{mode:'session_untracked'}),true);
  assert.equal(isInstalledRustBinding('relai_changes',{maxCandidates:1.9}),true);
  receipt.normalTidyRunBinding = isInstalledRustBinding('relai_changes',{action:'tidy_run'});
  assert.equal(receipt.normalTidyRunBinding,true);
  assert.equal(isInstalledRustBinding('relai_changes',{planId:'tidy_fixture_0123456789ab'}),true);
  const runOwner = fs.readFileSync(path.join(packageRoot,'src/bridge/legacyTidyRun.js'),'utf8');
  assert.match(runOwner,/LEGACY_TIDY_RUN_OWNER_REMOVED/);
  assert.doesNotMatch(runOwner,/import|rmSync|preflightTidyCandidates|clearTidyFiles/);
  assert.doesNotMatch(fs.readFileSync(path.join(packageRoot,'src/bridge/tidy.js'),'utf8'),
    /rmSync|preflightTidyCandidates|clearTidyFiles|workspace_tidy_apply/);
  const tidyOwner = fs.readFileSync(path.join(packageRoot,'src/bridge/legacyTidyPlan.js'),'utf8');
  assert.match(tidyOwner,/LEGACY_TIDY_PLAN_OWNER_REMOVED/);
  assert.doesNotMatch(tidyOwner,/import|writeJsonAtomic|randomBytes/);
  const diffOwner = fs.readFileSync(path.join(packageRoot,'src/bridge/legacyPublicDiff.js'),'utf8');
  assert.match(diffOwner,/LEGACY_PUBLIC_DIFF_OWNER_REMOVED/);
  assert.doesNotMatch(diffOwner,/import|relaiDiff|review\.js/);
  const replayArtifact = detectInstalledStage2Artifact({packageRoot,archive,archiveSha256:archiveSha,
    bindingEnabled:receipt.normalReplayBinding});
  assert.equal(replayArtifact.serviceSha256,canonicalSha);
  assert.equal(fs.readFileSync(path.join(packageRoot,'src/mcp/installedReplayOwnership.js'),'utf8'),
    "export const INSTALLED_REPLAY_OWNER = 'linux-x64-npm-rust';\n");
  for (const relative of ['src/bridge/reviewReplayChecksum.js','bin/relai-native/review-replay'])
    assert.equal(fs.lstatSync(path.join(packageRoot,relative),{throwIfNoEntry:false}),undefined);
  for (const relative of ['src/legacyReviewReplay.js','src/bridge/legacyNativeReplay.js']) {
    const effect = fs.readFileSync(path.join(packageRoot,relative),'utf8');
    assert.match(effect,/LEGACY_REPLAY_OWNER_REMOVED/);
    assert.doesNotMatch(effect,/import|projectLegacyCheckpoint/);
  }
  const statusSelected = fs.readFileSync(path.join(packageRoot,'src/mcp/installedWorkStatusOwnership.js'),'utf8')
    .startsWith("export const INSTALLED_WORK_STATUS_OWNER = 'linux-x64-npm-rust';\n");
  assert.equal(statusSelected,true);
  receipt.stdioReviewReplay = await checkInstalledStdioReplay({install,root,helperSha,stage2Artifact:replayArtifact,statusSelected});
  assert.equal(fs.readFileSync(path.join(packageRoot,'src/repo/publicDraftPr.js'),'utf8'),
    "export { draftPr } from '../mcp/installedDraftPr.js';\n");
  assert.equal(fs.readFileSync(path.join(packageRoot,'src/repo/publicCommit.js'),'utf8'),
    "export { commit } from '../mcp/installedCommit.js';\n");
  assert.equal(fs.readFileSync(path.join(packageRoot,'src/repo/publicPush.js'),'utf8'),
    "export { pushBranch } from '../mcp/installedPush.js';\n");
  assert.equal(fs.readFileSync(path.join(packageRoot,'src/bridge/restore.js'),'utf8'),
    "export { relaiRestorePaths } from '../mcp/installedRestore.js';\n");
  assert.equal(fs.readFileSync(path.join(packageRoot,'src/bridge/editOwner.js'),'utf8'),
    "export { executeEdit } from '../mcp/installedEdit.js';\n");
  for (const file of ['gitOps.ts','gitOps.runtime.js']) {
    const target = path.join(packageRoot,'src/repo',file);
    if (fs.existsSync(target)) assert.doesNotMatch(fs.readFileSync(target,'utf8'),/buildPrBodyFromFiles|detectDefaultBaseBranch|beginGitIndexTransaction|runIndexMutation|resolveGitPushTarget|assertPlainBranchName/);
  }
  assert.equal(receipt.stdioReviewReplay.draftPr.dispatches.length,2);
  assert.equal(receipt.stdioReviewReplay.commit.dispatches.length,2);
  assert.equal(receipt.stdioReviewReplay.restore.dispatches.length,2);
  assert.equal(receipt.stdioReviewReplay.draftPr.foreignPrincipalDenied,true);
  assert.equal(receipt.stdioReviewReplay.commit.foreignPrincipalDenied,true);
  assert.equal(receipt.stdioReviewReplay.restore.foreignPrincipalDenied,true);
  assert.equal(receipt.stdioReviewReplay.draftPr.canonicalWithheld,true);
  assert.equal(receipt.stdioReviewReplay.commit.canonicalWithheld,true);
  assert.equal(receipt.stdioReviewReplay.restore.canonicalWithheld,true);
  Object.assign(receipt.stdioReviewReplay.draftPr,{serviceSha256:canonicalSha,releaseArtifactSha256:archiveSha});
  Object.assign(receipt.stdioReviewReplay.commit,{serviceSha256:canonicalSha,releaseArtifactSha256:archiveSha});
  verifyInstalledPushProof(receipt.stdioReviewReplay.push,true,canonicalSha,archiveSha);
  Object.assign(receipt.stdioReviewReplay.restore,{serviceSha256:canonicalSha,releaseArtifactSha256:archiveSha});
  assert.equal(receipt.stdioReviewReplay.checkpointDispatches.length,2);
  assert.equal(receipt.stdioReviewReplay.checkpointWithheld,true);
  assert.equal(receipt.stdioReviewReplay.diffDispatches.length,4);
  assert.equal(receipt.stdioReviewReplay.diffWithheld,true);
  assert.equal(receipt.stdioReviewReplay.edit.dispatches.length,2);
  assert.equal(receipt.stdioReviewReplay.edit.canonicalWithheld,true);
  Object.assign(receipt.stdioReviewReplay.edit,{serviceSha256:canonicalSha,releaseArtifactSha256:archiveSha});
  assert.equal(receipt.stdioReviewReplay.tidyRun.dispatches.length,2);
  assert.equal(receipt.stdioReviewReplay.tidyRun.canonicalWithheld,true);
  assert.equal(receipt.stdioReviewReplay.tidyRun.foreignPrincipalDenied,true);
  Object.assign(receipt.stdioReviewReplay.tidyRun,{serviceSha256:canonicalSha,releaseArtifactSha256:archiveSha});
  assert.equal(receipt.stdioReviewReplay.tidyPlan.dispatches.length,3);
  assert.equal(receipt.stdioReviewReplay.tidyPlan.canonicalWithheld,true);
  receipt.normalSnapshotBinding = isInstalledRustBinding('relai_snapshot');
  assert.equal(receipt.normalSnapshotBinding,true);
  const snapshotArtifact = detectInstalledStage2Artifact({packageRoot,archive,archiveSha256:archiveSha,
    bindingEnabled:receipt.normalSnapshotBinding});
  assert.equal(snapshotArtifact.serviceSha256,canonicalSha);
  const selectedText = isInstalledRustBinding('relai_search',{action:'text',pattern:'fixture'});
  assert.equal(selectedText,true,'the normal Linux package must select the canonical text Search binding');
  assert.equal(isInstalledRustBinding('relai_search',{pattern:'fixture'}),selectedText);
  assert.equal(isInstalledRustBinding('relai_search',{action:'text',queries:['one','two']}),selectedText);
  assert.equal(isInstalledRustBinding('relai_search',{action:'semantic',query:'fixture'}),false);
  assert.equal(isInstalledRustBinding('relai_search',{query:'fixture'}),false);
  const searchArtifact = detectInstalledStage2Artifact({packageRoot,archive,archiveSha256:archiveSha,bindingEnabled:selectedText});
  if (searchArtifact) {
    assert.equal(searchArtifact.serviceSha256,canonicalSha);
    assert.equal(fs.lstatSync(path.join(packageRoot,'bin/relai-native/search-ranking'),{throwIfNoEntry:false}),undefined);
    for (const name of ['search','searchPlanner','searchContext','searchRankingProjection','filesystemSearchCollectorWorker']) {
      assert.equal(fs.lstatSync(path.join(packageRoot,'src/bridge',name+'.js'),{throwIfNoEntry:false}),undefined,
        'selected npm archive retained Node text Search: '+name);
    }
    receipt.stdioTextSearch = await checkInstalledStdioTextSearch({install,root,helperSha,stage2Artifact:searchArtifact,statusSelected});
  }
  receipt.canonicalProfilePrerequisite = await checkInstalledLiveProfile(packageRoot,stage2Artifact,snapshotArtifact,searchArtifact,statusSelected);
  for (const [proof,count] of [[receipt.workBegin,12],[receipt.canonicalProfilePrerequisite.workBegin,2]]) {
    assert.equal(proof.serviceSha256,canonicalSha);
    assert.equal(proof.releaseArtifactSha256,archiveSha);
    assert.deepEqual([proof.canonicalProcess,proof.canonicalWithheld,proof.withheldUnchanged],[true,true,true]);
    assert.deepEqual(proof.dispatches.map(row => row.routedBinding),Array(8).fill('relai_work:begin'));
    assert.deepEqual(proof.supporting.map(row => row.routedBinding),Array(count).fill('relai_work:begin'));
    assert.equal(new Set([...proof.dispatches,...proof.supporting].map(row => row.correlation)).size,8+count);
  }
  for (const {workFinish:finish,workComplete:complete} of [receipt,receipt.canonicalProfilePrerequisite]) {
    assert.equal(finish.iterationOnly,true);
    assert.deepEqual([complete.loopClosed,complete.duplicate,complete.evidenceRequired],[true,true,true]);
    for (const [proof,binding,count] of [[finish,'relai_work:finish',2],[complete,'relai_work:complete',3]]) {
      assert.equal(proof.serviceSha256,canonicalSha);
      assert.equal(proof.releaseArtifactSha256,archiveSha);
      assert.deepEqual([proof.canonicalProcess,proof.canonicalWithheld,proof.withheldUnchanged],[true,true,true]);
      assert.deepEqual(proof.dispatches.map(row => row.routedBinding),Array(count).fill(binding));
    }
  }
  const pauses = [receipt.goalPause,receipt.canonicalProfilePrerequisite.goalPause];
  const stops = [receipt.goalStop,receipt.canonicalProfilePrerequisite.goalStop];
  const resumes = [receipt.goalResume,receipt.canonicalProfilePrerequisite.goalResume];
  const updates = [receipt.goalUpdate,receipt.canonicalProfilePrerequisite.goalUpdate];
  assert.deepEqual(updates.map(proof => proof.restored.length),[0,2]);
  for (const proof of [...pauses,...stops,...resumes,...updates]) {
    assert.equal(proof?.committedOnce,true);
    assert.equal(proof.withheldUnchanged,true);
  }
  for (const proof of [receipt.goalStatus,receipt.canonicalProfilePrerequisite.goalStatus,...pauses,...stops,...resumes,...updates]) {
    assert.equal(proof?.canonicalWithheld,true);
    assert.equal(proof.serviceSha256,canonicalSha);
    assert.equal(proof.releaseArtifactSha256,archiveSha);
    assert.equal(proof.dispatches.length,stops.includes(proof) || updates.includes(proof) ? 4 : 2);
  }
  if (stage2Artifact) {
    assert.equal(fs.readFileSync(path.join(packageRoot,'src/bridge/diagnosticsRunner.js'),'utf8'),
      "export { relaiDiagnosticsRun } from '../mcp/installedDiagnostics.js';\n");
    assert.equal(fs.readFileSync(path.join(packageRoot,'src/bridge/validation.js'),'utf8'),
      "export { relaiVerify } from '../mcp/installedChecks.js';\nexport { hasRequestedChecks } from './validationChecks.js';\n");
    assert.equal(fs.readFileSync(path.join(packageRoot,'src/bridge/httpProbe.js'),'utf8'),
      "export { relaiHttpProbe } from '../mcp/installedHttpProbe.js';\n");
    assert.equal(fs.readFileSync(path.join(packageRoot,'src/repository/intelligence/publicReadiness.js'),'utf8'),
      "export { inspectReadiness } from '../../mcp/installedInspectReadiness.js';\n");
    assert.equal(fs.readFileSync(path.join(packageRoot,'src/computer/uiStopOwner.js'),'utf8'),
      "export { uiConsole, uiInteract, uiNavigate, uiNetwork, uiReload, uiScreenshot, uiSnapshot, uiStart, uiStop, uiViewport } from '../mcp/installedUiStop.js';\n");
    for (const proof of [receipt.uiStart,receipt.canonicalProfilePrerequisite.uiStart]) {
      assert.deepEqual([proof.verifiedOwnedStarts,proof.withheldProspectiveScope,proof.canonicalUnavailable,proof.dispatches.length],
        [2,true,true,2]);
      assert.equal(new Set(proof.dispatches.map(frame => frame.correlation)).size,2);
      assert.equal(proof.workAfterRestart,proof !== receipt.uiStart);
      assert.equal(proof.serviceSha256,canonicalSha);
      assert.equal(proof.releaseArtifactSha256,archiveSha);
    }
    for (const proof of [receipt.uiNetwork,receipt.canonicalProfilePrerequisite.uiNetwork]) {
      assert.deepEqual([proof.redactedLocalError,proof.clearedWholeBuffer,proof.wrongWorkspaceDenied,
        proof.canonicalUnavailable,proof.dispatches.length],[true,true,true,true,2]);
      assert.equal(new Set(proof.dispatches.map(frame => frame.correlation)).size,2);
      assert.equal(proof.workAfterRestart,proof !== receipt.uiNetwork);
      assert.deepEqual([proof.releaseArtifactSha256,proof.serviceSha256],[archiveSha,canonicalSha]);
    }
    for (const proof of [receipt.uiConsole,receipt.canonicalProfilePrerequisite.uiConsole]) {
      assert.deepEqual([proof.exactBoundedTail,proof.clearedWholeBuffer,proof.wrongWorkspaceDenied,
        proof.canonicalUnavailable,proof.dispatches.length],[true,true,true,true,2]);
      assert.equal(new Set(proof.dispatches.map(frame => frame.correlation)).size,2);
      assert.equal(proof.workAfterRestart,proof !== receipt.uiConsole);
      assert.deepEqual([proof.releaseArtifactSha256,proof.serviceSha256],[archiveSha,canonicalSha]);
    }
    for (const proof of [receipt.uiInteract,receipt.canonicalProfilePrerequisite.uiInteract]) {
      assert.deepEqual([proof.confirmedDisclosure,proof.wrongWorkspaceDenied,proof.canonicalUnavailable,proof.dispatches.length],
        [true,true,true,1]);
      assert.equal(proof.workAfterRestart,proof !== receipt.uiInteract);
      assert.equal(proof.serviceSha256,canonicalSha);
      assert.equal(proof.releaseArtifactSha256,archiveSha);
    }
    for (const proof of [receipt.uiNavigate,receipt.canonicalProfilePrerequisite.uiNavigate]) {
      assert.deepEqual([proof.confirmedRedirect,proof.redactedQuery,proof.wrongWorkspaceDenied,proof.canonicalUnavailable,proof.dispatches.length],
        [true,true,true,true,1]);
      assert.equal(proof.workAfterRestart,proof !== receipt.uiNavigate);
      assert.equal(proof.serviceSha256,canonicalSha);
      assert.equal(proof.releaseArtifactSha256,archiveSha);
    }
    for (const proof of [receipt.uiScreenshot,receipt.canonicalProfilePrerequisite.uiScreenshot]) {
      assert.deepEqual([proof.confirmedPng,proof.wrongWorkspaceDenied,proof.canonicalUnavailable,proof.dispatches.length],
        [true,true,true,1]);
      assert.equal(proof.workAfterRestart,proof !== receipt.uiScreenshot);
      assert.equal(proof.fullPage,proof !== receipt.uiScreenshot);
      assert.equal(proof.serviceSha256,canonicalSha);
      assert.equal(proof.releaseArtifactSha256,archiveSha);
    }
    for (const proof of [receipt.uiReload,receipt.canonicalProfilePrerequisite.uiReload]) {
      assert.deepEqual([proof.samePageRefreshed,proof.wrongWorkspaceDenied,proof.canonicalUnavailable,proof.dispatches.length],
        [true,true,true,1]);
      assert.equal(proof.workAfterRestart,proof !== receipt.uiReload);
      assert.equal(proof.serviceSha256,canonicalSha);
      assert.equal(proof.releaseArtifactSha256,archiveSha);
    }
    for (const proof of [receipt.uiSnapshot,receipt.canonicalProfilePrerequisite.uiSnapshot]) {
      assert.equal(proof.dispatches.length,1);
      assert.equal(proof.workAfterRestart,proof !== receipt.uiSnapshot);
      assert.equal(proof.wrongWorkspaceDenied,true);
      assert.equal(proof.retainedAccessibility,true);
      assert.equal(proof.canonicalUnavailable,true);
      assert.equal(proof.serviceSha256,canonicalSha);
      assert.equal(proof.releaseArtifactSha256,archiveSha);
    }
    for (const proof of [receipt.uiViewport,receipt.canonicalProfilePrerequisite.uiViewport]) {
      assert.equal(proof.dispatches.length,1);
      assert.equal(proof.workAfterRestart,proof !== receipt.uiViewport);
      assert.equal(proof.wrongWorkspaceDenied,true);
      assert.equal(proof.confirmedDimensions,true);
      assert.equal(proof.canonicalUnavailable,true);
      assert.equal(proof.serviceSha256,canonicalSha);
      assert.equal(proof.releaseArtifactSha256,archiveSha);
    }
    for (const proof of [receipt.uiStop,receipt.canonicalProfilePrerequisite.uiStop]) {
      assert.equal(proof.dispatches.length,1);
      assert.equal(proof.workAfterRestart,proof !== receipt.uiStop);
      assert.equal(proof.wrongWorkspaceDenied,true);
      assert.equal(proof.closedAndReaped,true);
      assert.equal(proof.verifiedAbsent,true);
      assert.equal(proof.canonicalUnavailable,true);
      assert.equal(proof.serviceSha256,canonicalSha);
      assert.equal(proof.releaseArtifactSha256,archiveSha);
    }
    assert.equal(fs.readFileSync(path.join(packageRoot,'src/browser/startOwner.js'),'utf8'),
      "export { browserStart } from '../mcp/installedBrowserStart.js';\n");
    assert.equal(fs.readFileSync(path.join(packageRoot,'src/browser/screenshotOwner.js'),'utf8'),
      "export { browserScreenshot } from '../mcp/installedBrowserScreenshot.js';\n");
    assert.equal(fs.readFileSync(path.join(packageRoot,'src/browser/interactOwner.js'),'utf8'),
      "export { browserInteract } from '../mcp/installedBrowserInteract.js';\n");
    assert.equal(fs.readFileSync(path.join(packageRoot,'src/browser/statusOwner.js'),'utf8'),
      "export { browserStatus } from '../mcp/installedBrowserStatus.js';\n");
    assert.equal(fs.readFileSync(path.join(packageRoot,'src/browser/handoffOwner.js'),'utf8'),
      "export { browserHandoff } from '../mcp/installedBrowserHandoff.js';\n");
    assert.equal(fs.readFileSync(path.join(packageRoot,'src/browser/snapshotOwner.js'),'utf8'),
      "export { browserSnapshot } from '../mcp/installedBrowserSnapshot.js';\n");
    assert.equal(fs.readFileSync(path.join(packageRoot,'src/browser/tabsOwner.js'),'utf8'),
      "export { browserTabs } from '../mcp/installedBrowserTabs.js';\n");
    assert.equal(fs.readFileSync(path.join(packageRoot,'src/browser/downloadOwner.js'),'utf8'),
      "export { browserDownload } from '../mcp/installedBrowserDownload.js';\n");
    assert.equal(fs.readFileSync(path.join(packageRoot,'src/browser/closeTabOwner.js'),'utf8'),
      "export { browserCloseTab } from '../mcp/installedBrowserCloseTab.js';\n");
    assert.equal(fs.readFileSync(path.join(packageRoot,'src/browser/uploadOwner.js'),'utf8'),
      "export { browserUpload } from '../mcp/installedBrowserUpload.js';\n");
    assert.equal(fs.readFileSync(path.join(packageRoot,'src/browser/stopOwner.js'),'utf8'),
      "export { browserStop } from '../mcp/installedBrowserStop.js';\n");
    assert.equal(fs.readFileSync(path.join(packageRoot,'src/browser/navigateOwner.js'),'utf8'),
      "export { browserNavigate } from '../mcp/installedBrowserNavigate.js';\n");
    assert.equal(fs.readFileSync(path.join(packageRoot,'src/browser/resumeOwner.js'),'utf8'),
      "export { browserResume } from '../mcp/installedBrowserResume.js';\n");
    assert.equal(fs.readFileSync(path.join(packageRoot,'src/browser/openTabOwner.js'),'utf8'),
      "export { browserOpenTab } from '../mcp/installedBrowserOpenTab.js';\n");
    const headedBrowser = await checkInstalledBrowserTabs({install,root,helperSha,stage2Artifact,archiveSha});
    receipt.browserStop = headedBrowser.stop;
    receipt.browserStart = {};
    receipt.browserHandoff = {};
    receipt.browserScreenshot = {};
    receipt.browserInteract = {};
    receipt.browserSnapshot = {};
    receipt.browserResume = {};
    receipt.browserTabs = {};
    for (const [role,transport] of [['stdio','stdio'],['authenticatedHttp','streamable-http']]) {
      const {handoff,snapshot,screenshot,resume,interact,browserResumeOwnerLoss:loss,...tabs} = headedBrowser.tabs[role];
      assert(handoff);
      assert.equal(tabs.serviceSha256,canonicalSha);
      assert.equal(tabs.releaseArtifactSha256,archiveSha);
      assert.equal(handoff.dispatches.length,1);
      assert.deepEqual(handoff.dispatches.map(({entrypoint,method,transport,routedBinding,handler,implementationCrate,usedLegacyFallback}) =>
        [entrypoint,method,transport,routedBinding,handler,implementationCrate,usedLegacyFallback]),
      [['installed-production-default','tools/call',transport,'relai_browser:handoff','rust','relai-mcp',false]]);
      for (const key of ['sameTabUserGate','explicitRelease','wrongWorkDenied','canonicalWithheld','noDeniedControlChange'])
        assert.equal(handoff[key],true,key);
      receipt.browserHandoff[role] = {...handoff,serviceSha256:canonicalSha,releaseArtifactSha256:archiveSha};
      assert.equal(snapshot.dispatches.length,2);
      assert.equal(new Set(snapshot.dispatches.map(frame => frame.correlation)).size,2);
      for (const {entrypoint,method,routedBinding,handler,implementationCrate,usedLegacyFallback,transport:observed} of snapshot.dispatches)
        assert.deepEqual([entrypoint,method,observed,routedBinding,handler,implementationCrate,usedLegacyFallback],
          ['installed-production-default','tools/call',transport,'relai_browser:snapshot','rust','relai-mcp',false]);
      for (const key of ['workBound','semanticProjection','layoutUtf16Cap','foreignWorkDenied','canonicalWithheld'])
        assert.equal(snapshot[key],true,key);
      receipt.browserSnapshot[role] = {...snapshot,serviceSha256:canonicalSha,releaseArtifactSha256:archiveSha};
      for (const [evidence,binding] of [[resume.dispatches,'relai_browser:resume'],[loss.handoffDispatches,'relai_browser:handoff']]) {
        assert.equal(evidence.length,1);
        assert.deepEqual(evidence.map(({entrypoint,method,transport,routedBinding,handler,implementationCrate,usedLegacyFallback}) =>
          [entrypoint,method,transport,routedBinding,handler,implementationCrate,usedLegacyFallback]),
        [['installed-production-default','tools/call',transport,binding,'rust','relai-mcp',false]]);
      }
      for (const key of ['sameTabStillOwned','explicitHandoffReleased','wrongWorkDenied'])
        assert.equal(resume[key],true,key);
      for (const key of ['canonicalWithheld','withheldRetainedUserGate','separatePeer','ordinaryShutdownReaped'])
        assert.equal(loss[key],true,key);
      receipt.browserResume[role] = {...resume,ownerLoss:loss,serviceSha256:canonicalSha,releaseArtifactSha256:archiveSha};
      assert.equal(screenshot.dispatches.length,2);
      assert.equal(new Set(screenshot.dispatches.map(frame => frame.correlation)).size,2);
      for (const {entrypoint,method,routedBinding,handler,implementationCrate,usedLegacyFallback,transport:observed} of screenshot.dispatches)
        assert.deepEqual([entrypoint,method,observed,routedBinding,handler,implementationCrate,usedLegacyFallback],
          ['installed-production-default','tools/call',transport,'relai_browser:screenshot','rust','relai-mcp',false]);
      for (const key of ['workBound','viewportPng','fullPagePng','userControlDenied','foreignWorkDenied','canonicalWithheld'])
        assert.equal(screenshot[key],true,key);
      receipt.browserScreenshot[role] = {...screenshot,serviceSha256:canonicalSha,releaseArtifactSha256:archiveSha};
      assert.equal(interact.dispatches.length,3);
      assert.equal(new Set(interact.dispatches.map(frame => frame.correlation)).size,3);
      for (const {entrypoint,method,routedBinding,handler,implementationCrate,usedLegacyFallback,transport:observed} of interact.dispatches)
        assert.deepEqual([entrypoint,method,observed,routedBinding,handler,implementationCrate,usedLegacyFallback],
          ['installed-production-default','tools/call',transport,'relai_browser:interact','rust','relai-mcp',false]);
      for (const key of ['foreignWorkDenied','userControlDenied','canonicalWithheld','exactlyOneClick','sameTab','finiteHelperAvailable','ordinaryShutdownReaped'])
        assert.equal(interact[key],true,key);
      assert.equal(interact.survivalWitness,'same-peer-public-tabs-before-after');
      receipt.browserInteract[role] = {...interact,serviceSha256:canonicalSha,releaseArtifactSha256:archiveSha};
      receipt.browserTabs[role] = tabs;
    }
    for (const role of ['stdio','authenticatedHttp']) {
      const owner = receipt.browserTabs[role], proof = owner.navigate;
      assert.equal(proof.dispatches.length,1);
      for (const key of ['sameTab','redirected','redactedQuery','wrongWorkspaceDenied','canonicalWithheld','noDeniedNavigation'])
        assert.equal(proof[key],true,key);
      assert.equal(owner.serviceSha256,canonicalSha);
      assert.equal(owner.releaseArtifactSha256,archiveSha);
      Object.assign(proof,{serviceSha256:canonicalSha,releaseArtifactSha256:archiveSha});
    }
    assert.equal(fs.readFileSync(path.join(packageRoot,'src/computer/displaysOwner.js'),'utf8'),
      "export { computerDisplays } from '../mcp/installedComputerDisplays.js';\n");
    assert.equal(fs.readFileSync(path.join(packageRoot,'src/computer/batchOwner.js'),'utf8'),
      "export { computerBatch } from '../mcp/installedComputerBatch.js';\n");
    for (const role of ['stdio','authenticatedHttp']) {
      const owner = receipt.browserTabs[role], proof = owner.computerDisplays, start = headedBrowser.start[role];
      assert.equal(proof.stopOnError,true);
      assert.deepEqual(proof.batchFrames.map(row => row.routedBinding),Array(2).fill('relai_computer:batch'));
      owner.computerBatch = {dispatches:proof.batchFrames,stopOnError:true,nestedDisplays:true,
        canonicalWithheld:proof.canonicalWithheld,unapprovedAppDenied:proof.unapprovedAppDenied,
        wrongWorkScopeDenied:proof.wrongWorkScopeDenied,serviceSha256:canonicalSha,releaseArtifactSha256:archiveSha};
      assert.equal(start.dispatches.length,2);
      assert.equal(new Set(start.dispatches.map(frame => frame.correlation)).size,2);
      for (const frame of start.dispatches) {
        assert.equal(frame.transport,role === 'stdio' ? 'stdio' : 'streamable-http');
        assert.equal(frame.routedBinding,'relai_browser:start');
        assert.equal(frame.entrypoint,'installed-production-default');
        assert.equal(frame.method,'tools/call');
        assert.equal(frame.handler,'rust');
        assert.equal(frame.implementationCrate,'relai-mcp');
        assert.equal(frame.usedLegacyFallback,false);
      }
      for (const key of ['workBound','launched','reused','syntheticCookieRetained','canonicalWithheld'])
        assert.equal(start[key],true,key);
      assert.equal(start.serviceSha256,canonicalSha);
      assert.equal(start.releaseArtifactSha256,archiveSha);
      receipt.browserStart[role] = start;
      const open = owner.openTab;
      assert.equal(open.dispatches.length,2);
      assert.equal(new Set(open.dispatches.map(frame => frame.correlation)).size,2);
      for (const frame of open.dispatches) {
        assert.equal(frame.transport,role === 'stdio' ? 'stdio' : 'streamable-http');
        assert.equal(frame.routedBinding,'relai_browser:open_tab');
        assert.equal(frame.entrypoint,'installed-production-default');
        assert.equal(frame.method,'tools/call');
        assert.equal(frame.handler,'rust');
        assert.equal(frame.implementationCrate,'relai-mcp');
        assert.equal(frame.usedLegacyFallback,false);
      }
      for (const key of ['ownedRedirect','protectedPageObserved','wrongWorkDenied','canonicalWithheld','noDeniedNavigation'])
        assert.equal(open[key],true,key);
      Object.assign(open,{serviceSha256:canonicalSha,releaseArtifactSha256:archiveSha});
      const close = owner.closeTab;
      assert.equal(close.survivalWitness,'same-peer-public-tabs-before-after');
      assert.equal(close.dispatches.length,2);
      assert.equal(close.setupDispatches.length,1);
      assert.equal(close.setupDispatches[0].routedBinding,'relai_browser:start');
      assert.equal(close.setupDispatches[0].transport,role === 'stdio' ? 'stdio' : 'streamable-http');
      assert.equal(close.setupDispatches[0].usedLegacyFallback,false);
      assert.equal(new Set(close.dispatches.map(frame => frame.correlation)).size,2);
      for (const frame of close.dispatches) {
        assert.equal(frame.transport,role === 'stdio' ? 'stdio' : 'streamable-http');
        assert.equal(frame.routedBinding,'relai_browser:close_tab');
        assert.equal(frame.usedLegacyFallback,false);
      }
      for (const key of ['wrongWorkspaceDenied','canonicalWithheld','withheldTargetAlive','survivorConfirmed','finalCloseAndNoTabDenial'])
        assert.equal(close[key],true,key);
      Object.assign(close,{serviceSha256:canonicalSha,releaseArtifactSha256:archiveSha});
      const download = owner.download;
      assert.equal(download.dispatches.length,1);
      assert.equal(download.dispatches[0].routedBinding,'relai_browser:download');
      assert.equal(download.dispatches[0].transport,role === 'stdio' ? 'stdio' : 'streamable-http');
      assert.equal(download.dispatches[0].entrypoint,'installed-production-default');
      assert.equal(download.dispatches[0].method,'tools/call');
      assert.equal(download.dispatches[0].handler,'rust');
      assert.equal(download.dispatches[0].implementationCrate,'relai-mcp');
      assert.equal(download.dispatches[0].usedLegacyFallback,false);
      for (const key of ['generatedFile','oneFetch','noStagingFiles','workBound','foreignWorkDenied','canonicalWithheld','withheldSameTabObserved'])
        assert.equal(download[key],true,key);
      Object.assign(download,{serviceSha256:canonicalSha,releaseArtifactSha256:archiveSha});
      const upload = owner.upload;
      assert.equal(upload.dispatches.length,1);
      const {entrypoint,method,transport:observed,routedBinding,handler,implementationCrate,usedLegacyFallback} = upload.dispatches[0];
      assert.deepEqual([entrypoint,method,observed,routedBinding,handler,implementationCrate,usedLegacyFallback],
        ['installed-production-default','tools/call',role === 'stdio' ? 'stdio' : 'streamable-http','relai_browser:upload','rust','relai-mcp',false]);
      for (const key of ['workBound','lateReadStable','foreignWorkDenied','canonicalWithheld','stagingReleasedAfterContext'])
        assert.equal(upload[key],true,key);
      Object.assign(upload,{serviceSha256:canonicalSha,releaseArtifactSha256:archiveSha});
      assert.equal(proof.dispatches.length,2);
      for (const key of ['direct','batch','unapprovedAppDenied','wrongWorkScopeDenied','canonicalWithheld','localDisplayOnly'])
        assert.equal(proof[key],true,key);
      assert.equal(owner.serviceSha256,canonicalSha);
      assert.equal(owner.releaseArtifactSha256,archiveSha);
      Object.assign(proof,{serviceSha256:canonicalSha,releaseArtifactSha256:archiveSha});
    }
    for (const [transport, proof] of [['stdio',receipt.browserStop.stdio],['streamable-http',receipt.browserStop.authenticatedHttp]]) {
      assert.equal(proof.dispatches.length,1);
      assert.equal(proof.dispatches[0].method,'tools/call');
      assert.equal(proof.dispatches[0].transport,transport);
      assert.equal(proof.dispatches[0].routedBinding,'relai_browser:stop');
      assert.equal(proof.dispatches[0].entrypoint,'installed-production-default');
      assert.equal(proof.dispatches[0].implementationCrate,'relai-mcp');
      assert.equal(proof.dispatches[0].handler,'rust');
      assert.equal(proof.dispatches[0].usedLegacyFallback,false);
      assert.equal(proof.ownedProcessReaped,true);
      assert.equal(proof.ordinaryShutdownReaped,true);
      assert.equal(proof.wrongWorkspaceDenied,true);
      assert.equal(proof.foreignWorkDenied,true);
      assert.equal(proof.canonicalWithheld,true);
      assert.equal(proof.serviceSha256,canonicalSha);
      assert.equal(proof.releaseArtifactSha256,archiveSha);
    }
    for (const proof of [receipt.browserStatus,receipt.canonicalProfilePrerequisite.browserStatus]) {
      assert.equal(proof.dispatches.length,1);
      assert.equal(proof.workAfterRestart,proof !== receipt.browserStatus);
      assert.equal(proof.emptyInventory,true);
      assert.equal(proof.canonicalUnavailable,true);
      assert.equal(proof.serviceSha256,canonicalSha);
      assert.equal(proof.releaseArtifactSha256,archiveSha);
    }
    assert.equal(fs.readFileSync(path.join(packageRoot,'src/computer/statusOwner.js'),'utf8'),
      "export { computerStatus, computerStop, computerApp } from '../mcp/installedComputerStatus.js';\nexport async function renderComputerStatus() { throw new Error('LEGACY_COMPUTER_STATUS_OWNER_REMOVED'); }\n");
    for (const proof of [receipt.computerStatus,receipt.canonicalProfilePrerequisite.computerStatus]) {
      assert.equal(proof.dispatches.length,1);
      assert.equal(proof.workAfterRestart,proof !== receipt.computerStatus);
      assert.equal(proof.disabledMetadata,true);
      assert.equal(proof.canonicalUnavailable,true);
      assert.equal(proof.serviceSha256,canonicalSha);
      assert.equal(proof.releaseArtifactSha256,archiveSha);
    }
    for (const [key,action,verified] of [['computerApproveApp','approve_app','selectedRevokeCleanup'],
      ['computerRevokeApp','revoke_app','sameInertMember']]) {
      for (const proof of [receipt[key],receipt.canonicalProfilePrerequisite[key]]) {
        assert.equal(proof.dispatches.length,1);
        assert.equal(proof.dispatches[0].routedBinding,'relai_computer:'+action);
        assert.equal(proof.workAfterRestart,proof !== receipt[key]);
        if (proof === receipt[key]) assert.equal(proof.foreignPrincipalDenied,true);
        for (const field of ['sessionOnly','disabledRefused','exactList',verified,'canonicalUnavailable']) assert.equal(proof[field],true);
        assert.equal(proof.serviceSha256,canonicalSha);
        assert.equal(proof.releaseArtifactSha256,archiveSha);
      }
    }
    for (const proof of [receipt.computerStop,receipt.canonicalProfilePrerequisite.computerStop]) {
      assert.equal(proof.dispatches.length,1);
      assert.equal(proof.workAfterRestart,proof !== receipt.computerStop);
      assert.equal(proof.absentSession,true);
      assert.equal(proof.disabledRefused,true);
      assert.equal(proof.canonicalUnavailable,true);
      assert.equal(proof.serviceSha256,canonicalSha);
      assert.equal(proof.releaseArtifactSha256,archiveSha);
    }
    assert.equal(fs.readFileSync(path.join(packageRoot,'src/repository/intelligence/publicSymbol.js'),'utf8'),
      "export { inspectSymbol } from '../../mcp/installedInspectSymbol.js';\n");
    assert.equal(fs.readFileSync(path.join(packageRoot,'src/repository/intelligence/publicTrace.js'),'utf8'),
      "export { inspectTrace } from '../../mcp/installedInspectTrace.js';\n");
    assert.equal(fs.readFileSync(path.join(packageRoot,'src/repository/intelligence/publicHover.js'),'utf8'),
      "export { inspectHover } from '../../mcp/installedInspectHover.js';\n");
    assert.equal(fs.readFileSync(path.join(packageRoot,'src/repository/intelligence/publicReferences.js'),'utf8'),
      "export { inspectReferences } from '../../mcp/installedInspectReferences.js';\n");
    for (const proof of [receipt.inspectReferences,receipt.canonicalProfilePrerequisite.inspectReferences]) {
      assert.equal(proof.dispatches.length,2);
      assert.equal(proof.workAfterRestart,proof !== receipt.inspectReferences);
      for (const key of ['symbolPriority','providerLocations','canonicalUnavailable']) assert.equal(proof[key],true,key);
      assert.equal(proof.serviceSha256,canonicalSha);
      assert.equal(proof.releaseArtifactSha256,archiveSha);
    }
    for (const proof of [receipt.inspectHover,receipt.canonicalProfilePrerequisite.inspectHover]) {
      assert.equal(proof.dispatches.length,3);
      assert.equal(proof.workAfterRestart,proof !== receipt.inspectHover);
      for (const key of ['typedProvider','derivedAnchor','structuralFallback','canonicalUnavailable'])
        assert.equal(proof[key],true,key);
      assert.equal(proof.serviceSha256,canonicalSha);
      assert.equal(proof.releaseArtifactSha256,archiveSha);
    }
    for (const proof of [receipt.inspectSymbol,receipt.canonicalProfilePrerequisite.inspectSymbol]) {
      assert.equal(proof.dispatches.length,1);
      assert.equal(proof.workAfterRestart,proof !== receipt.inspectSymbol);
      assert.equal(proof.definitionAndCall,true);
      assert.equal(proof.canonicalUnavailable,true);
      assert.equal(proof.serviceSha256,canonicalSha);
      assert.equal(proof.releaseArtifactSha256,archiveSha);
    }
    for (const proof of [receipt.inspectTrace,receipt.canonicalProfilePrerequisite.inspectTrace]) {
      assert.equal(proof.dispatches.length,1);
      assert.equal(proof.workAfterRestart,proof !== receipt.inspectTrace);
      assert.equal(proof.orderedSurfaceProof,true);
      assert.equal(proof.canonicalUnavailable,true);
      assert.equal(proof.serviceSha256,canonicalSha);
      assert.equal(proof.releaseArtifactSha256,archiveSha);
    }
    for (const proof of [receipt.processStart,receipt.canonicalProfilePrerequisite.processStart]) {
      assert.equal(proof.dispatches.length,3);
      assert.equal(proof.exactReuse,true);
      assert.equal(proof.canonicalUnavailable,true);
      assert.equal(proof.liveControlUnchanged,true);
      assert.equal(proof.serviceSha256,canonicalSha);
      assert.equal(proof.releaseArtifactSha256,archiveSha);
    }
    for (const proof of [receipt.processStop,receipt.canonicalProfilePrerequisite.processStop]) {
      assert.equal(proof.dispatches.length,2);
      assert.equal(proof.canonicalUnavailable,true);
      assert.equal(proof.terminalTail,true);
      assert.equal(proof.liveControlUnchanged,true);
      assert.equal(proof.idempotent,true);
      assert.equal(proof.serviceSha256,canonicalSha);
      assert.equal(proof.releaseArtifactSha256,archiveSha);
    }
    for (const proof of [receipt.processWrite,receipt.canonicalProfilePrerequisite.processWrite]) {
      assert.equal(proof.dispatches.length,2);
      assert.equal(proof.readDispatches.length,1);
      assert.equal(proof.canonicalUnavailable,true);
      assert.equal(proof.liveReadback,true);
      assert.equal(proof.onlyAcknowledgedBytes,true);
      assert.equal(proof.serviceSha256,canonicalSha);
      assert.equal(proof.releaseArtifactSha256,archiveSha);
    }
    assert.equal(fs.readFileSync(path.join(packageRoot,'src/repository/intelligence/publicDefinition.js'),'utf8'),
      "export { inspectDefinition } from '../../mcp/installedInspectHover.js';\n");
    for (const proof of [receipt.inspectDefinition,receipt.canonicalProfilePrerequisite.inspectDefinition]) {
      assert.equal(proof.dispatches.length,2);
      assert.equal(proof.workAfterRestart,proof !== receipt.inspectDefinition);
      assert.equal(proof.languageServerAndStructure,true);
      assert.equal(proof.canonicalUnavailable,true);
      assert.equal(proof.serviceSha256,canonicalSha);
      assert.equal(proof.releaseArtifactSha256,archiveSha);
    }
    assert.equal(fs.readFileSync(path.join(packageRoot,'src/repository/intelligence/publicImpact.js'),'utf8'),
      "export { inspectImpact } from '../../mcp/installedInspectImpact.js';\n");
    for (const proof of [receipt.inspectImpact,receipt.canonicalProfilePrerequisite.inspectImpact]) {
      assert.equal(proof.dispatches.length,2);
      assert.equal(proof.workAfterRestart,proof !== receipt.inspectImpact);
      assert.equal(proof.bothSeedModes,true);
      assert.equal(proof.canonicalUnavailable,true);
      assert.equal(proof.serviceSha256,canonicalSha);
      assert.equal(proof.releaseArtifactSha256,archiveSha);
    }
    assert.equal(fs.readFileSync(path.join(packageRoot,'src/repository/intelligence/publicImplementation.js'),'utf8'),
      "export { inspectImplementation } from '../../mcp/installedInspectHover.js';\n");
    for (const proof of [receipt.inspectImplementation,receipt.canonicalProfilePrerequisite.inspectImplementation]) {
      assert.equal(proof.dispatches.length,2);
      assert.equal(proof.workAfterRestart,proof !== receipt.inspectImplementation);
      assert.equal(proof.languageServerAndStructure,true);
      assert.equal(proof.canonicalUnavailable,true);
      assert.equal(proof.serviceSha256,canonicalSha);
      assert.equal(proof.releaseArtifactSha256,archiveSha);
    }
    assert.equal(fs.readFileSync(path.join(packageRoot,'src/repository/intelligence/publicRelated.js'),'utf8'),
      "export { inspectRelated } from '../../mcp/installedInspectRelated.js';\n");
    for (const proof of [receipt.inspectRelated,receipt.canonicalProfilePrerequisite.inspectRelated]) {
      assert.equal(proof.dispatches.length,2);
      assert.equal(proof.workAfterRestart,proof !== receipt.inspectRelated);
      assert.equal(proof.rankedSnippets,true);
      assert.equal(proof.canonicalUnavailable,true);
      assert.equal(proof.serviceSha256,canonicalSha);
      assert.equal(proof.releaseArtifactSha256,archiveSha);
    }
    assert.equal(fs.readFileSync(path.join(packageRoot,'src/repository/intelligence/publicArchitecture.js'),'utf8'),
      "export { inspectArchitecture } from '../../mcp/installedInspectArchitecture.js';\n");
    for (const proof of [receipt.inspectArchitecture,receipt.canonicalProfilePrerequisite.inspectArchitecture]) {
      assert.equal(proof.dispatches.length,1);
      assert.equal(proof.workAfterRestart,proof !== receipt.inspectArchitecture);
      assert.equal(proof.boundedGraph,true);
      assert.equal(proof.canonicalUnavailable,true);
      assert.equal(proof.serviceSha256,canonicalSha);
      assert.equal(proof.releaseArtifactSha256,archiveSha);
    }
    assert.equal(fs.readFileSync(path.join(packageRoot,'src/tools/composition.js'),'utf8'),
      "export { composeTools } from '../mcp/installedCompose.js';\n");
    assert.equal(fs.readFileSync(path.join(packageRoot,'src/repository/intelligence/publicAudit.js'),'utf8'),
      "export { inspectAudit } from '../../mcp/installedInspectAudit.js';\n");
    for (const proof of [receipt.inspectAudit,receipt.canonicalProfilePrerequisite.inspectAudit]) {
      assert.equal(proof.dispatches.length,2);
      assert.equal(proof.workAfterRestart,proof !== receipt.inspectAudit);
      assert.equal(proof.cachedGenerationAndReadiness,true);
      assert.equal(proof.canonicalUnavailable,true);
      assert.equal(proof.serviceSha256,canonicalSha);
      assert.equal(proof.releaseArtifactSha256,archiveSha);
    }
    assert.equal(fs.readFileSync(path.join(packageRoot,'src/repository/intelligence/publicSemantic.js'),'utf8'),
      "export { runSemanticSearch } from '../../mcp/installedSemanticSearch.js';\n");
    for (const proof of [receipt.semanticSearch,receipt.canonicalProfilePrerequisite.semanticSearch]) {
      assert.equal(proof.dispatches.length,2);
      assert.equal(proof.workAfterRestart,proof !== receipt.semanticSearch);
      assert.equal(proof.rankedSingleAndBatch,true);
      assert.equal(proof.canonicalUnavailable,true);
      assert.equal(proof.serviceSha256,canonicalSha);
      assert.equal(proof.releaseArtifactSha256,archiveSha);
    }
    for (const proof of [receipt.inspectReadiness,receipt.canonicalProfilePrerequisite.inspectReadiness]) {
      assert.equal(proof.dispatches.length,1);
      assert.equal(proof.workAfterRestart,proof !== receipt.inspectReadiness);
      assert.equal(proof.orderedReadiness,true);
      assert.equal(proof.diagnosticsExecuted,false);
      assert.equal(proof.canonicalUnavailable,true);
      assert.equal(proof.serviceSha256,canonicalSha);
      assert.equal(proof.releaseArtifactSha256,archiveSha);
    }
    for (const proof of [receipt.httpHealthProbe,receipt.canonicalProfilePrerequisite.httpHealthProbe]) {
      assert.equal(proof.dispatches.length,proof === receipt.httpHealthProbe ? 6 : 7);
      assert.equal(proof.workAfterRestart,proof !== receipt.httpHealthProbe);
      for (const key of ['noOriginEscape','noCredentials','streamedSummary','redirectBound','canonicalUnavailable'])
        assert.equal(proof[key],true,key);
      assert.equal(proof.serviceSha256,canonicalSha);
      assert.equal(proof.releaseArtifactSha256,archiveSha);
    }
    assert.equal(receipt.checks.nestedEdit,true);
    assert.equal(receipt.checks.closedWithoutRerun,true);
    assert.deepEqual(receipt.checks.finishDispatches.map(row => row.routedBinding),['relai_work:finish']);
    for (const proof of [receipt.checks,receipt.canonicalProfilePrerequisite.checks]) {
      assert.equal(proof.dispatches.length,proof === receipt.checks ? 3 : 2);
      assert.equal(proof.canonicalUnavailable,true);
      assert.equal(proof.serviceSha256,canonicalSha);
      assert.equal(proof.releaseArtifactSha256,archiveSha);
    }
    for (const proof of [receipt.diagnosticsAggregation,receipt.canonicalProfilePrerequisite.diagnostics]) {
      assert.equal(proof.dispatches.length,2);
      assert.equal(proof.canonicalUnavailable,true);
      assert.equal(proof.serviceSha256,canonicalSha);
      assert.equal(proof.releaseArtifactSha256,archiveSha);
    }
  }
  receipt.installedSnapshot = await checkInstalledSnapshot({install,root,helperSha,stage2Artifact:snapshotArtifact,statusSelected});
  const readFixtures = {install, root, helperSha, stage2Artifact};
  receipt.artifactRead = await checkInstalledArtifactRead(readFixtures);
  receipt.batchRead = await checkInstalledBatchRead(readFixtures);
  receipt.directoryRead = await checkInstalledDirectoryRead(readFixtures);
  receipt.singleRead = await checkInstalledSingleRead(readFixtures);
  receipt.projectSkillRead = await checkInstalledProjectSkillRead(readFixtures);
  receipt.configuredSourceRead = await checkInstalledConfiguredSourceRead(readFixtures);
  // Exercise the same installed artifact through its authenticated loopback
  // HTTP entry point too. This does not start or simulate a live tunnel.
  receipt.retainedOutputHttp = await checkPackagedHttpSpill(packageRoot, {
    includeBatch:true, includeSingle:true, includeSources:true, includeCompose:true, includeWorkArtifact:true,
    stage2Artifact, execArtifact
  });
  if (stage2Artifact) {
    for (const [proof, transport] of [[receipt.composeRead,'stdio'],[receipt.retainedOutputHttp.composedRead,'streamable-http']]) {
      assert.equal(proof.canonicalUnavailable,true);
      assert.equal(proof.serviceSha256,canonicalSha);
      assert.equal(proof.releaseArtifactSha256,archiveSha);
      assert.equal(proof.dispatches.length,1);
      assert.equal(proof.dispatches[0].routedBinding,'relai_compose:default');
      assert.equal(proof.dispatches[0].transport,transport);
      assert.equal(proof.dispatches[0].usedLegacyFallback,false);
    }
  }
  assert.equal(receipt.retainedOutputHttp.execEvidence?.canonicalUnavailable,true);
  assert.deepEqual(receipt.retainedOutputHttp.beginIssuers.map(row => row.routedBinding),Array(6).fill('relai_work:begin'));
  for (const transport of [receipt,receipt.retainedOutputHttp]) {
    const result = transport.workResult;
    assert.equal(result.serviceSha256,canonicalSha);
    assert.equal(result.releaseArtifactSha256,archiveSha);
    for (const key of ['canonicalProcess','exactArchive','singleProducer','pendingWait','cancelledResult',
      'guestAndOwnerReaped','canonicalWithheld','foreignDenied']) assert.equal(result[key],true,key);
    assert.equal(result.dispatches.length,2);
    for (const frame of result.dispatches) {
      assert.equal(frame.routedBinding,'relai_work:result');
      assert.equal(frame.transport,transport === receipt ? 'stdio' : 'streamable-http');
      assert.equal(frame.usedLegacyFallback,false);
    }
    const status = transport.workStatus;
    assert.equal(status.serviceSha256,canonicalSha);
    assert.equal(status.releaseArtifactSha256,archiveSha);
    for (const key of ['canonicalProcess','exactArchive','sameProducer','bodylessPage',
      'cursorConsumed','tasklessFull','canonicalWithheld','foreignDenied']) assert.equal(status[key],true,key);
    assert.equal(status.dispatches.length,3);
    for (const frame of status.dispatches) {
      assert.equal(frame.routedBinding,'relai_work:status');
      assert.equal(frame.transport,transport === receipt ? 'stdio' : 'streamable-http');
      assert.equal(frame.usedLegacyFallback,false);
    }
    const plan = transport.workPlan;
    assert.equal(plan.serviceSha256,canonicalSha);
    assert.equal(plan.releaseArtifactSha256,archiveSha);
    for (const key of ['canonicalProcess','exactArchive','durableReplacement','retryUnchanged',
      'canonicalWithheld','foreignDenied','unchangedAfterLoss']) assert.equal(plan[key],true,key);
    assert.equal(plan.dispatches.length,2);
    for (const frame of plan.dispatches) {
      assert.equal(frame.routedBinding,'relai_work:plan');
      assert.equal(frame.transport,transport === receipt ? 'stdio' : 'streamable-http');
      assert.equal(frame.usedLegacyFallback,false);
    }
    const context = transport.workContext;
    assert.equal(context.serviceSha256,canonicalSha);
    assert.equal(context.releaseArtifactSha256,archiveSha);
    for (const key of ['canonicalProcess','exactArchive','projectless','firstBind','planPreserved',
      'compact','guidanceOnly','full','canonicalWithheld','foreignDenied']) assert.equal(context[key],true,key);
    assert.equal(context.dispatches.length,4);
    for (const frame of context.dispatches) {
      assert.equal(frame.routedBinding,'relai_work:context');
      assert.equal(frame.transport,transport === receipt ? 'stdio' : 'streamable-http');
      assert.equal(frame.usedLegacyFallback,false);
    }
    const stop = transport.workStop;
    assert.equal(stop.serviceSha256,canonicalSha);
    assert.equal(stop.releaseArtifactSha256,archiveSha);
    for (const key of ['canonicalProcess','exactArchive','targeted','allFinite','duplicate','workOpen',
      'guestAndOwnerReaped','canonicalWithheld','foreignDenied']) assert.equal(stop[key],true,key);
    assert.equal(stop.dispatches.length,3);
    for (const frame of stop.dispatches) {
      assert.equal(frame.routedBinding,'relai_work:stop');
      assert.equal(frame.transport,transport === receipt ? 'stdio' : 'streamable-http');
      assert.equal(frame.usedLegacyFallback,false);
    }
    const cancel = transport.workCancel;
    assert.equal(cancel.serviceSha256,canonicalSha);
    assert.equal(cancel.releaseArtifactSha256,archiveSha);
    for (const key of ['canonicalProcess','exactArchive','directExec','fallbackExec','terminalDuplicate',
      'canonicalWithheld','unchangedAfterLoss','foreignDenied']) assert.equal(cancel[key],true,key);
    assert.equal(cancel.dispatches.length,3);
    assert.equal(new Set(cancel.dispatches.map(frame => frame.correlation)).size,3);
    for (const frame of cancel.dispatches) {
      assert.equal(frame.routedBinding,'relai_work:cancel');
      assert.equal(frame.transport,transport === receipt ? 'stdio' : 'streamable-http');
      assert.equal(frame.usedLegacyFallback,false);
    }
    assert.deepEqual(transport.execEvidence?.cancellation,
      {guestAndOwnerReaped:true,terminalWorkSealed:true,writerReleased:true,replayDenied:true});
  }
  console.log(JSON.stringify(receipt));
} finally {
  fs.rmSync(root, { recursive:true, force:true });
}
