// Linux x64, from the repository root:
//   npm install --offline --ignore-scripts --prefix "$THROWAWAY_PREFIX" "$TARBALL" [audited local dependencies]
//   node test/installed-read-acceptance.mjs "$THROWAWAY_PREFIX" "$TARBALL" "$TARBALL_SHA256" "$HELPER_SHA256"
// For the ordinary package built without a native helper, use --no-native in place of HELPER_SHA256.
// This test only reads the installed package; it creates and owns its separate fixture profile.
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import readline from 'node:readline';
import { createHash } from 'node:crypto';
import { spawn } from 'node:child_process';
import { mcpBody } from './helpers/http-mcp.mjs';
import { installedReadSelection } from './helpers/installed-read-selection.mjs';
import { installedExactReplace } from './helpers/installed-exact-replace.mjs';
import { installedDiagnostics } from './helpers/installed-diagnostics.mjs';
import { installedGitReview } from './helpers/installed-git-review.mjs';
import { installedWorkHistory } from './helpers/installed-work-history.mjs';
import { installedWorkSummary } from './helpers/installed-work-summary.mjs';
import { installedHttpHealthProbe } from './helpers/installed-http-health-probe.mjs';
import { installedProcessList, seedInstalledProcessList } from './helpers/installed-process-list.mjs';
import { installedReviewReplay, assertReplayVerifierCalls } from './helpers/installed-review-replay.mjs';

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
for await (const bytes of fs.createReadStream(archive)) { sha256.update(bytes); sha512.update(bytes); }
assert.equal(sha256.digest('hex'), packageSha256, 'candidate tar digest mismatch');
const lock = JSON.parse(fs.readFileSync(path.join(modules, '.package-lock.json')));
const installed = lock.packages['node_modules/rel-ai-mcp'];
assert(installed?.resolved?.startsWith('file:') && !installed.link, 'not a local archive npm install');
assert.equal(installed.integrity, 'sha512-' + sha512.digest('base64'), 'npm installed archive integrity mismatch');
assert(fs.lstatSync(entry).isSymbolicLink(), 'use the default npm launcher');
assert.equal(fs.realpathSync(entry), path.join(packageRoot, 'bin', 'rel-ai-mcp.js'));
const helper = path.join(packageRoot, 'bin', 'relai-native', 'linux-x64', 'relai-mcp-read');
const manifestPath = path.join(path.dirname(helper), 'manifest.json');
assert(fs.lstatSync(path.join(packageRoot, 'src', 'server.runtime.js')).isFile(), 'installed JavaScript server entry missing');
assert(!fs.lstatSync(path.join(packageRoot, 'src', 'server.ts'), { throwIfNoEntry:false }), 'raw server.ts was packaged');
const helperStat = fs.lstatSync(helper, { bigint:true, throwIfNoEntry:false });
if (noNative) {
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
let child, timer, closed;
try {
  const home = path.join(fixture, 'home'), project = path.join(fixture, 'project');
  const config = path.join(fixture, 'config.json'), state = path.join(fixture, 'state');
  const workspaces = { acceptance:project, 'process-other':path.join(fixture, 'process-other'),
    'process-empty':path.join(fixture, 'process-empty'), 'edit-fixture':path.join(fixture, 'edit-fixture'), 'diagnostics-fixture':path.join(fixture, 'diagnostics-fixture'), 'review-fixture':path.join(fixture, 'review-fixture'), 'history-fixture':path.join(fixture, 'history-fixture'), 'work-fixture':path.join(fixture, 'work-fixture') };
  for (const dir of [home, state, ...Object.values(workspaces)]) fs.mkdirSync(dir, { mode:0o700 });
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
    HOME:home, TMPDIR:fixture, LC_ALL:'C', PATH:path.dirname(process.execPath) + ':/usr/bin:/bin',
    REL_AI_MCP_CONFIG:config, REL_AI_MCP_STATE_DIR:state, REL_AI_MCP_ISOLATED:'1',
    REL_AI_MCP_DISABLE_UPDATE_CHECK:'1', REL_AI_REDUCED_BACKGROUND_WORK:'1', NODE_DEBUG:'child_process',
  } };
  child = spawn(entry, [], options);
  timer = setTimeout(() => child.kill('SIGKILL'), 40000);
  closed = new Promise(resolve => {
    child.once('error', error => resolve(error.code));
    child.once('close', status => resolve(status));
  });
  child.stdin.on('error', () => {});
  const observations = [], otherLaunches = [];
  const launch = new RegExp(`^\\s*file: '(/proc/${child.pid}/fd/[0-9]+)',?$`);
  const diagnostics = readline.createInterface({ input:child.stderr });
  diagnostics.on('line', line => {
    const match = launch.exec(line);
    if (!match) {
      const other = /^\s*file: '([^']+)',?$/.exec(line);
      if (other) otherLaunches.push(other[1]);
      return;
    }
    if (noNative) { observations.push(false); return; }
    let fd;
    try {
      // Inspect only the held executable descriptor of our own installed child.
      fd = fs.openSync(match[1], fs.constants.O_RDONLY | fs.constants.O_NONBLOCK);
      const st = fs.fstatSync(fd, { bigint:true });
      observations.push(st.isFile() && st.ino === helperStat.ino && st.dev === helperStat.dev
        && st.size === helperStat.size && digest(fs.readFileSync(fd)) === helperSha256);
    } catch { observations.push(false); }
    finally { if (fd !== undefined) fs.closeSync(fd); }
  });
  function clientRpc(server) {
    const lines = readline.createInterface({ input:server.stdout })[Symbol.asyncIterator]();
    return async function rpc(id, method, params = {}) {
      server.stdin.write(mcpBody(id, method, params) + '\n');
      for (;;) {
        const { value, done } = await lines.next();
        assert(!done, `installed stdio closed before ${method}`);
        if (!value.trim()) continue;
        assert(value.length <= 2*1024*1024,'oversized installed STDIO frame');
        const message = JSON.parse(value);
        if (message.id === id) return message;
      }
    };
  }
  const rpc = clientRpc(child);
  assert((await rpc(1, 'server/discover')).result?.capabilities?.tools);
  for (const [index, expected] of cases.entries()) {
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
    assert.deepEqual(observations, noNative ? [] : Array(index + 1).fill(true), 'exact installed Rust helper was not observed once for this call');
  }
  const beforeSelection = [observations.length,otherLaunches.length];
  const readSelection = await installedReadSelection({rpc,project});
  assert.deepEqual([observations.length,otherLaunches.length],beforeSelection,'portable Read selection spawned a subprocess');
  const otherBeforeReplay = otherLaunches.length;
  const replay = await installedReviewReplay({ packageRoot, project, state, rpc, native:!noNative,
    launches:() => observations });
  assert.equal(otherLaunches.length, otherBeforeReplay, 'replay spawned a non-helper executable');
  const beforeProcessList = otherLaunches.length;
  const processList = await installedProcessList({ rpc, native:!noNative, launches:() => observations,
    records:processRecords });
  assert.equal(otherLaunches.length, beforeProcessList, 'Process List spawned a non-helper executable');
  const foreignStatus = async run => {
    // A separate default launcher on the same private state creates a distinct stdio principal.
    const peer = spawn(entry, [], options);
    const exited = new Promise((resolve, reject) => { peer.once('error', reject); peer.once('close', resolve); });
    const limit = setTimeout(() => peer.kill('SIGKILL'), 12000);
    const spawns = [];
    readline.createInterface({ input:peer.stderr }).on('line', line => { if (/^\s*file: '/.test(line)) spawns.push(line); });
    peer.stdin.on('error', () => {});
    try {
      await run(clientRpc(peer));
      peer.stdin.end();
      assert.equal(await exited, 0);
      assert.deepEqual(spawns, [], 'foreign-principal discovery or denial spawned a subprocess');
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
  const executed = await rpc(810, 'tools/call', { name:'relai_exec', arguments:{
    ...scoped, executable:'/usr/bin/cat', argv:[spillName], maxOutputBytes:1000,
  } });
  const execBody = executed.result?.structuredContent;
  assert.equal(executed.result?.isError, false, execBody?.error);
  assert.equal(execBody?.executed, true);
  assert.equal(execBody.commandSucceeded, true);
  assert.equal(execBody.exitCode, 0);
  assert.equal(execBody.stdoutBytes, spillBytes.length);
  assert.equal(execBody.stdoutTruncated, true);
  const outputRef = execBody.stdoutOutputRef;
  assert.match(outputRef, /^spill_[A-Za-z0-9_-]{20,80}$/);
  assert.deepEqual(otherLaunches.slice(execBefore), ['/usr/bin/cat'], 'unexpected subprocess during read-only spill producer');
  assert.equal(observations.length, nativeBefore);
  const readSpill = (send, id, args) => send(id, 'tools/call', { name:'relai_read', arguments:{
    workspace:scoped.workspace, outputRef, maxBytes:1000, ...args,
  } });
  const otherBeforeSpill = otherLaunches.length;
  await foreignStatus(async send => {
    assert((await send(1, 'server/discover')).result?.capabilities?.tools);
    const denied = await readSpill(send, 2, { byteOffset:0 });
    assert.equal(denied.result?.isError, true);
    assert.match(JSON.stringify(denied.result), /not found for this authorized execution scope/i);
    assert.equal(denied.result.structuredContent?.items, undefined);
  }); // foreignStatus also asserts this peer launched no subprocess.
  const perReadLaunches = [];
  const readItem = async (id, args) => {
    const before = observations.length;
    const reply = await readSpill(rpc, id, args);
    const data = reply.result?.structuredContent;
    assert.equal(reply.result?.isError, false, data?.error);
    assert.equal(data.ok, true);
    assert.deepEqual([data.workspace, data.requestedCount, data.returnedCount, data.skipped, data.items.length],
      ['acceptance', 1, 1, [], 1]);
    perReadLaunches.push(observations.slice(before));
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
  assert.deepEqual(perReadLaunches, noNative ? [[], [], []] : [[], [], [true]],
    'byte cursors are in-process; only an eligible line receipt launches the pinned helper');
  assert.equal(otherLaunches.length, otherBeforeSpill, 'retained reads spawned a non-helper executable');
  assert.deepEqual(fs.readFileSync(path.join(project, spillName)), spillBytes);
  const retainedOutput = { actualExec:true, inProcessByteCursor:true, splitAndInvalidUtf8:true, exactByteReconstruction:true,
    lineRange:true, foreignPrincipalDeniedBeforeSpawn:true, verifiedHelperDispatches:observations.length-nativeBefore };
  const workSummary = await installedWorkSummary({ rpc, foreignStatus, state, native:!noNative,
    launches:observations, otherLaunches });
  const beforeHistory = [observations.length, otherLaunches.length];
  const workHistory = await installedWorkHistory({ rpc, foreignStatus, packageRoot, archive });
  assert.deepEqual([observations.length, otherLaunches.length],beforeHistory,'Work History spawned a subprocess');
  const gitReview = await installedGitReview({ rpc, repo:workspaces['review-fixture'], home,
    otherLaunches, nativeLaunches:observations });
  const diagnosticsAggregation = await installedDiagnostics({ rpc, repo:workspaces['diagnostics-fixture'], home,
    otherLaunches, nativeLaunches:observations });
  const exactReplace = await installedExactReplace({ rpc, repo:workspaces['edit-fixture'], other:workspaces['process-other'], home,
    otherLaunches, nativeLaunches:observations });
  const beforeProbe = otherLaunches.length;
  const invalidateNative = noNative ? undefined : async run => {
    // This prefix belongs to the disposable npm-install test. Alter only
    // its own manifest, after startup selected the originally pinned bytes.
    const original = fs.readFileSync(manifestPath);
    try {
      fs.writeFileSync(manifestPath, JSON.stringify({ ...JSON.parse(original), sha256:'0'.repeat(64) }));
      return await run();
    } finally { fs.writeFileSync(manifestPath, original); }
  };
  const httpHealthProbe = await installedHttpHealthProbe({ state, rpc, native:!noNative,
    launches:() => observations, invalidateNative });
  assert.equal(otherLaunches.length, beforeProbe, 'HTTP probe spawned a non-helper executable');
  child.stdin.end();
  assert.equal(await closed, 0, 'installed default did not shut down cleanly');
  assert.deepEqual(observations, noNative ? [] : Array(cases.length + 9).fill(true), 'unexpected native spawn before EOF');
  if (coverage) assertReplayVerifierCalls(coverage, child.pid, packageRoot, noNative ? 2 : 0);
  for (const { file, text } of cases) assert.equal(fs.readFileSync(path.join(project, file), 'utf8'), text);
  console.log(JSON.stringify({ status:'pass', scope:'local npm-installed bounded Read, workspace review replay, local HTTP health projection, scoped Process List, owned Work status, Work history, Git review, diagnostics, and exact Edit', packageSha256,
    helperSha256, compiledJavaScriptEntrypoint:true, nativeHelperPresent:!noNative,
    paths:cases.map(row => row.file), sameDefaultStdioProcess:true, liveRustDispatches:observations.length,
    implicitWholeDefaultChecked:!noNative, retainedOutput, readSelection, reviewReplay:replay, httpHealthProbe, processList, workSummary, workHistory, gitReview, diagnosticsAggregation, exactReplace, legacyVerifierCallsChecked:Boolean(coverage) }));
} finally {
  clearTimeout(timer);
  if (child && child.exitCode === null && child.signalCode === null) {
    child.kill('SIGKILL');
    await closed;
  }
  fs.rmSync(fixture, { recursive:true, force:true });
}
