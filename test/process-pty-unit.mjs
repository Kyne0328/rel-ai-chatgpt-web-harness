import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

import { readManagedProcess, startManagedProcess, stopManagedProcess, wrappedCmdStartupIsAtPrompt, writeManagedProcess } from '../src/processManager.js';
import { hostResourceStats } from '../src/hostResourceScheduler.js';
import { WindowsProcessJob } from '../src/windowsProcessJob.ts';
import { readWindowsProcessJobArtifacts } from '../src/windowsProcessJobArtifacts.js';

const root = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-process-pty-'));
const repo = path.join(root, 'repo');
const config = { stateDir: path.join(root, 'state') };
const workspace = { alias: 'app', path: repo };
const context = { taskId: 'pty-work', principal: { clientId: 'pty-client', authMode: 'oauth' }, workspace: 'app' };
fs.mkdirSync(repo, { recursive: true });
const script = path.join(repo, 'pty-child.cjs');
const observationFile = path.join(repo, 'observed-startup.json');
const literalArgs = ['', 'two words', 'quote" and trailing\\', 'snowman \u2603'];
const sentinel = 'exact PTY environment \u2603';
fs.writeFileSync(script, `
const fs = require('node:fs');
const readline = require('node:readline');
fs.writeFileSync(process.argv[2], JSON.stringify({
  args: process.argv.slice(3), cwd: process.cwd(), sentinel: process.env.REL_AI_PTY_SENTINEL,
  stdinTty: Boolean(process.stdin.isTTY), stdoutTty: Boolean(process.stdout.isTTY)
}));
process.stdout.write('TTY:' + Boolean(process.stdout.isTTY) + '\\n');
let lastSize = '';
function reportSize() {
  const size = process.stdout.getWindowSize().join(':');
  if (size !== lastSize) { lastSize = size; process.stdout.write('SIZE:' + size + '\\n'); }
}
reportSize();
setInterval(reportSize, 25);
let interruptObserved = false;
readline.createInterface({ input: process.stdin, terminal: false })
  .on('line', value => {
    if (interruptObserved && value === 'RELAI_SIGINT_ACK') return process.exit(31);
    process.stdout.write('ECHO:' + value + '\\n');
  });
process.on('SIGINT', () => {
  interruptObserved = true;
  process.stdout.write('TARGET_SIGINT\\n');
});
// A failed assertion cannot leave this synthetic target running indefinitely.
setTimeout(() => process.exit(97), 20000);
`, 'utf8');

let processId = '';
let selectedJob;
const resourceBaseline = hostResourceStats().persistent.active;
let verifiedCompanion;

// Elevated Windows runners can prepend an OSC title to the exact CMD banner.
const titleFixtureCwd = String.raw`C:\Users\RUNNER~1\AppData\Local\Temp\relai-process-pty-fixture\repo`;
const titleFixture = '\x1b]0;Administrator:  \x07\x1b[0mMicrosoft Windows [Version 10.0.26100.33438]\x1b[0K\x1b[?25l\r\n'
  + '(c) Microsoft Corporation. All rights reserved.\x1b[0K\r\n\x1b[0K\r\n'
  + `${titleFixtureCwd}>\x1b[0K\x1b[?25h`;
const titleRecord = {
  ptyWrappedStartupEligible: true, ptyLastInputSeq: 0,
  ptyLaunchCwd: titleFixtureCwd, ptyLaunchColumns: 80, columns: 80
};
const titleRange = {
  text: titleFixture, offset: 0, retainedFromOffset: 0,
  truncatedBefore: false, totalBytes: Buffer.byteLength(titleFixture)
};
assert.equal(wrappedCmdStartupIsAtPrompt(titleRecord, titleRange), true, 'exact elevated CMD startup prompt can retire');
const prefixedTitleFixture = `\x1b[0m\x1b[0K${titleFixture.replace('\x1b[0m', '')}`;
assert.equal(wrappedCmdStartupIsAtPrompt(titleRecord, {
  ...titleRange, text: prefixedTitleFixture, totalBytes: Buffer.byteLength(prefixedTitleFixture)
}), true, 'elevated CMD startup also accepts harmless controls before its OSC title');
assert.equal(wrappedCmdStartupIsAtPrompt(titleRecord, {
  ...titleRange, text: `\x1b[2J${prefixedTitleFixture}`, totalBytes: Buffer.byteLength(prefixedTitleFixture) + 4
}), false, 'other terminal control sequences before the title remain invalid');
assert.equal(wrappedCmdStartupIsAtPrompt({ ...titleRecord, ptyLastInputSeq: 1 }, titleRange), false, 'input invalidates startup-only proof');
assert.equal(wrappedCmdStartupIsAtPrompt(titleRecord, { ...titleRange, text: titleFixture.replace('Administrator:  ', 'Administrator:\x1b[0m  ') }), false,
  'embedded terminal controls cannot be hidden inside the startup title');
assert.equal(wrappedCmdStartupIsAtPrompt(titleRecord, { ...titleRange, text: `unexpected\r\n${titleFixture}` }), false,
  'a later OSC title cannot disguise arbitrary preceding output as startup');

const repositionedBanner = `startup banner\r\nstartup notice\r\x1b[1A\x1b[44G\r\n\r\n${titleFixtureCwd}>`;
const startupRange = text => ({ ...titleRange, text, totalBytes: Buffer.byteLength(text) });
assert.equal(wrappedCmdStartupIsAtPrompt(titleRecord, startupRange(repositionedBanner)), true,
  'a bounded ConPTY banner reposition before the blank separator preserves the exact startup prompt');
for (const text of [
  repositionedBanner.replace('[1A', '[2A'),
  repositionedBanner.replace('[44G', '[81G'),
  repositionedBanner.replace('\r\n\r\n', '\r\n'),
  repositionedBanner.replace(`${titleFixtureCwd}>`, `${titleFixtureCwd}\x1b[1A>`)
]) {
  assert.equal(wrappedCmdStartupIsAtPrompt(titleRecord, startupRange(text)), false,
    'other cursor movements, missing separators and prompt controls cannot authorize retirement');
}
assert.equal(wrappedCmdStartupIsAtPrompt({ ...titleRecord, ptyLastInputSeq: 1 }, startupRange(repositionedBanner)), false,
  'a banner reposition cannot restore startup proof after input');

// Stock Windows job 150930516702: ConPTY sent the elevated title after
// the copyright line. Preserve all 239 bytes, including the blank rows.
const hostedCwd = 'C:\\Users\\runneradmin\\AppData\\Local\\Temp\\relai-process-pty-wlGTbB\\repo';
const hostedRecord = { ...titleRecord, ptyLaunchCwd: hostedCwd };
const hostedPrompt = hostedCwd + '>';
const hostedStartup = '\x1b[?25l\x1b[0mMicrosoft Windows [Version 10.0.26100.33828]\x1b[0K\r\n'
  + '(c) Microsoft Corporation. All rights reserved.\x1b[0K\r\x1b[1A\x1b[?25h'
  + '\x1b]0;Administrator:  \x07\x1b[?25l\r\n\r\n\x1b[0K\r\n' + hostedPrompt + '\x1b[0K\x1b[?25h';
assert.equal(Buffer.byteLength(hostedStartup), 239);
assert.equal(wrappedCmdStartupIsAtPrompt(hostedRecord, startupRange(hostedStartup)), true,
  'the exact owned elevated CMD banner and prompt still prove idle startup when the title arrives late');
for (const text of [
  hostedStartup.replace('\r\x1b[1A', ''),
  hostedStartup.replace('\x1b]0;Administrator:  \x07', ''),
  hostedStartup.replace('\x1b[1A', '\x1b[2A'),
  hostedStartup.replace('Administrator:  ', 'Administrator: echo injected'),
  hostedStartup.replace('Administrator:  ', 'Administrator:\x1b[0m  '),
  hostedStartup.replace('33828', '338280'),
  hostedStartup.replace('(c) Microsoft Corporation.', 'arbitrary output'),
  hostedStartup.replace(hostedPrompt, 'echo injected\r\n' + hostedPrompt),
  hostedStartup.replace(hostedPrompt, hostedCwd + '\x1b[0K>'),
  'unexpected\r\n' + hostedStartup,
  hostedStartup + '\x1b[0m'
]) {
  assert.equal(wrappedCmdStartupIsAtPrompt(hostedRecord, startupRange(text)), false,
    'near misses and injected title, commands or controls cannot authorize retirement');
}
for (const change of [
  { ptyWrappedStartupEligible:false }, { ptyLastInputSeq:1 }, { columns:79 }, { ptyLaunchCwd:titleFixtureCwd }
]) {
  assert.equal(wrappedCmdStartupIsAtPrompt({ ...hostedRecord, ...change }, startupRange(hostedStartup)), false,
    'late-title recognition must preserve owner, input, size and cwd checks');
}
assert.equal(wrappedCmdStartupIsAtPrompt(hostedRecord, { ...startupRange(hostedStartup), offset:1 }), false);

// Stock Windows job 150941145860 emitted the title without a cursor
// reposition. The different prefix and blank-row count form a second pair.
const flatCwd = 'C:\\Users\\runneradmin\\AppData\\Local\\Temp\\relai-process-pty-9dMwxZ\\repo';
const flatRecord = { ...titleRecord, ptyLaunchCwd: flatCwd };
const flatStartup = '\x1b[0mMicrosoft Windows [Version 10.0.26100.33828]\x1b[0K\x1b[?25l\r\n'
  + '(c) Microsoft Corporation. All rights reserved.\x1b[0K\x1b[?25h'
  + '\x1b]0;Administrator:  \x07\x1b[?25l\r\n\x1b[0K\r\n' + flatCwd + '>\x1b[0K\x1b[?25h';
assert.equal(Buffer.byteLength(flatStartup), 232);
assert.equal(wrappedCmdStartupIsAtPrompt(flatRecord, startupRange(flatStartup)), true);
for (const text of [
  flatStartup.replace('\x1b[0K\x1b[?25l', '\x1b[0K'),
  flatStartup.replace('\x1b[0K\x1b[?25h\x1b]', '\x1b[0K\r\x1b[1A\x1b[?25h\x1b]'),
  flatStartup.replace('\r\n\x1b[0K\r\n', '\r\n\r\n\x1b[0K\r\n'),
  flatStartup.replace('Administrator:  ', 'Administrator: echo injected'),
  flatStartup.replace(flatCwd, 'echo injected\r\n' + flatCwd),
  flatStartup + '\x1b[0m'
]) {
  assert.equal(wrappedCmdStartupIsAtPrompt(flatRecord, startupRange(text)), false,
    'do not mix the two startup shapes or accept injected commands, titles or controls');
}
assert.equal(wrappedCmdStartupIsAtPrompt({ ...flatRecord, ptyLastInputSeq:1 }, startupRange(flatStartup)), false);
assert.equal(wrappedCmdStartupIsAtPrompt(hostedRecord, startupRange(flatStartup)), false);

// Stock Windows job 155491853935 placed the elevated title between the
// version and copyright lines. Use a synthetic path with the same width.
const beforeCopyrightCwd = 'C:\\Fixtures\\pty-' + 'a'.repeat(48) + '\\repo';
const beforeCopyrightRecord = { ...titleRecord, ptyLaunchCwd: beforeCopyrightCwd };
const beforeCopyrightPrompt = beforeCopyrightCwd + '>';
const beforeCopyrightStartup = '\x1b[0mMicrosoft Windows [Version 10.0.26100.34034]\x1b[0K\x1b[?25l\r\n'
  + '\x1b[0K\x1b[?25h\x1b]0;Administrator:  \x07(c) Microsoft Corporation. All rights reserved.'
  + '\x1b[0K\x1b[?25l\r\n\x1b[0K\r\n' + beforeCopyrightPrompt + '\x1b[0K\x1b[?25h';
assert.equal(Buffer.byteLength(beforeCopyrightStartup), 236);
assert.equal(wrappedCmdStartupIsAtPrompt(beforeCopyrightRecord, startupRange(beforeCopyrightStartup)), true,
  'the exact owned CMD prompt still proves idle startup when the title precedes copyright');
for (const text of [
  '\x1b[?25l' + beforeCopyrightStartup,
  beforeCopyrightStartup.replace('\x1b[0K\x1b[?25h\x1b]', '\x1b[0K\r\x1b[1A\x1b[?25h\x1b]'),
  beforeCopyrightStartup.replace('\x1b[0K\x1b[?25l\r\n\x1b[0K\r\n', '\x1b[0K\x1b[?25l\r\n\r\n\x1b[0K\r\n'),
  beforeCopyrightStartup.replace('Administrator:  ', 'Administrator: echo injected'),
  beforeCopyrightStartup.replace('Administrator:  ', 'Administrator:\x1b[0m  '),
  beforeCopyrightStartup.replace('(c) Microsoft Corporation.', 'arbitrary output'),
  beforeCopyrightStartup.replace(beforeCopyrightPrompt, 'echo injected\r\n' + beforeCopyrightPrompt),
  beforeCopyrightStartup + '\x1b[0m'
]) {
  assert.equal(wrappedCmdStartupIsAtPrompt(beforeCopyrightRecord, startupRange(text)), false,
    'do not combine the observed title locations or accept added commands, titles or controls');
}
for (const change of [
  { ptyWrappedStartupEligible: false }, { ptyLastInputSeq: 1 },
  { columns: 79 }, { columns: 70, ptyLaunchColumns: 70 }, { ptyLaunchCwd: titleFixtureCwd }
]) {
  assert.equal(wrappedCmdStartupIsAtPrompt({ ...beforeCopyrightRecord, ...change }, startupRange(beforeCopyrightStartup)), false,
    'the before-copyright title still requires original ownership, no input, and the exact single-row prompt');
}

// Replayed with the pinned node-pty 1.1.0 winpty Terminal::sendLine /
// showTerminalCursor. One scrape ends at the blank separator (row 2,
// column 0); the next emits the elevated title and the row 3 prompt.
// This is the same length as flatStartup, not proof by byte count.
const afterSeparatorStartup = '\x1b[0mMicrosoft Windows [Version 10.0.26100.34034]\x1b[0K\x1b[?25l\r\n'
  + '(c) Microsoft Corporation. All rights reserved.\x1b[0K\r\n\x1b[0K\x1b[?25h'
  + '\x1b]0;Administrator:  \x07\x1b[?25l\r\n' + beforeCopyrightPrompt + '\x1b[0K\x1b[?25h';
assert.equal(Buffer.byteLength(afterSeparatorStartup), 232);
assert.equal(wrappedCmdStartupIsAtPrompt(beforeCopyrightRecord, startupRange(afterSeparatorStartup)), true,
  'the pinned terminal can synchronize the elevated title after scraping the blank separator');
for (const text of [
  afterSeparatorStartup.replace('\x1b[0K\r\n\x1b[0K', '\x1b[0K\r\n\r\n\x1b[0K'),
  afterSeparatorStartup.replace('\x1b[0K\x1b[?25h\x1b]', '\x1b[?25h\x1b]'),
  afterSeparatorStartup.replace('\x1b[?25l\r\n', '\r\n'),
  afterSeparatorStartup.replace('Administrator:  ', 'Administrator: x'),
  afterSeparatorStartup.replace('34034', '340340'),
  afterSeparatorStartup.replace(beforeCopyrightPrompt, 'echo injected\r\n' + beforeCopyrightPrompt),
  afterSeparatorStartup.replace(beforeCopyrightPrompt, beforeCopyrightCwd + '\x1b[0K>'),
  afterSeparatorStartup + '\x1b[0m'
]) {
  assert.equal(wrappedCmdStartupIsAtPrompt(beforeCopyrightRecord, startupRange(text)), false,
    'reject altered separators, title, version, controls and unowned output');
}
for (const change of [
  { ptyWrappedStartupEligible: false }, { ptyLastInputSeq: 1 },
  { columns: 79 }, { columns: 70, ptyLaunchColumns: 70 }, { ptyLaunchCwd: titleFixtureCwd }
]) {
  assert.equal(wrappedCmdStartupIsAtPrompt({ ...beforeCopyrightRecord, ...change }, startupRange(afterSeparatorStartup)), false,
    'the separator variant requires an untouched owned single-row prompt at the launch cwd');
}

async function startTarget(purpose) {
  const originalBind = WindowsProcessJob.prototype.bind;
  selectedJob = undefined;
  if (process.platform === 'win32') {
    // Observe the actual managed launch without changing selection or signaling.
    WindowsProcessJob.prototype.bind = function(pid) {
      const relative = path.relative(root, this.directory);
      if (relative && !relative.startsWith('..') && !path.isAbsolute(relative)) selectedJob = this;
      return originalBind.call(this, pid);
    };
  }
  try {
    return await startManagedProcess(workspace, config, {
      executable: process.execPath,
      argv: [script, observationFile, ...literalArgs],
      env: { REL_AI_PTY_SENTINEL: sentinel },
      kind: 'interactive', purpose, pty: true, columns: 90, rows: 30, startupWaitMs: 100
    }, context);
  } finally { WindowsProcessJob.prototype.bind = originalBind; }
}

function assertSelectedCompanion() {
  if (process.platform !== 'win32') return;
  assert.ok(selectedJob, 'the actual managed PTY route uses WindowsProcessJob');
  assert.equal(selectedJob.executable, verifiedCompanion.executable, 'managed PTY selects the verified shipped companion');
  assert.equal(selectedJob.args[0], '-RequestPath', 'direct companion launch omits the PowerShell wrapper');
  assert.equal(selectedJob.receipt()?.nativeImplementation, 'executable', 'the running native receipt identifies the companion');
}

function assertNativeCleanup(snapshot, expectedExitCode) {
  assert.equal(hostResourceStats().persistent.active, resourceBaseline, 'terminal PTYs release retained-process capacity');
  if (process.platform !== 'win32') return;
  assert.equal(snapshot.terminationConfirmed, true);
  const receipt = selectedJob.receipt();
  assert.equal(receipt.final, true);
  assert.equal(receipt.commandStarted, true);
  assert.equal(receipt.rootExited, true);
  assert.equal(receipt.jobComplete, true);
  assert.equal(receipt.cleanupConfirmed, true);
  assert.equal(receipt.activeProcesses, 0);
  assert.equal(receipt.nativeImplementation, 'executable');
  if (expectedExitCode !== undefined) assert.equal(receipt.rootExitCode, expectedExitCode);
  assert.equal(fs.existsSync(selectedJob.directory), false, 'native-zero completion removes this owned job directory');
}

try {
  if (process.platform === 'win32') verifiedCompanion = readWindowsProcessJobArtifacts(fileURLToPath(new URL('../src/', import.meta.url)));
  const started = await startTarget('Exercise pseudo-terminal input and resize behavior.');
  processId = started.processId;
  assert.equal(started.pty, true);
  assert.equal(started.columns, 90);
  assert.equal(started.rows, 30);
  assert.equal(started.status, 'running');
  assertSelectedCompanion();

  const initial = await waitFor(snapshot => snapshot.stdout.text.includes('TTY:true') && snapshot.stdout.text.includes('SIZE:90:30'));
  assert.match(initial.stdout.text, /TTY:true/);
  assert.deepEqual(JSON.parse(fs.readFileSync(observationFile, 'utf8')), {
    args: literalArgs, cwd: fs.realpathSync.native(repo), sentinel, stdinTty: true, stdoutTty: true
  }, 'the managed PTY target sees exact arguments, environment, cwd, and terminal handles');

  const resized = await writeManagedProcess(config, {
    processId,
    input: 'hello-pty\r',
    columns: 100,
    rows: 40
  }, context);
  assert.equal(resized.acceptedBytes, 10);
  assert.equal(resized.resized, true);
  assert.equal(resized.columns, 100);
  assert.equal(resized.rows, 40);

  const echoed = await waitFor(snapshot => snapshot.stdout.text.includes('ECHO:hello-pty') && snapshot.stdout.text.includes('SIZE:100:40'));
  assert.match(echoed.stdout.text, /ECHO:hello-pty/);
  assert.match(echoed.stdout.text, /SIZE:100:40/, 'the target itself observes the resized terminal');
  assert.equal(echoed.pty, true);
  assert.equal(echoed.columns, 100);
  assert.equal(echoed.rows, 40);

  const stopped = await stopManagedProcess(config, { processId, graceMs: 500 }, context);
  assert.equal(stopped.status, 'stopped');
  assert.equal(stopped.pty, true);
  assertNativeCleanup(stopped);
  processId = '';

  const interruptible = await startTarget('Verify Ctrl+C reaches the managed PTY target and completes its native job.');
  processId = interruptible.processId;
  assertSelectedCompanion();
  await waitFor(snapshot => snapshot.stdout.text.includes('TTY:true') && snapshot.stdout.text.includes('SIZE:90:30'));
  const interrupted = await writeManagedProcess(config, { processId, input: '\x03' }, context);
  assert.equal(interrupted.acceptedBytes, 1);
  await waitFor(snapshot => snapshot.stdout.text.includes('TARGET_SIGINT'), 10000);
  const acknowledgement = 'RELAI_SIGINT_ACK\r';
  const acknowledged = await writeManagedProcess(config, { processId, input: acknowledgement }, context);
  assert.equal(acknowledged.acceptedBytes, Buffer.byteLength(acknowledgement));
  const exited = await waitFor(snapshot => snapshot.status === 'failed' && snapshot.exitCode === 31, 10000);
  assert.equal(exited.rootExitConfirmed, true);
  // Terminal status can precede asynchronous metadata persistence and job-directory cleanup.
  // The idempotent stop below waits for those durable cleanup steps before asserting them.
  const repeatedStop = await stopManagedProcess(config, { processId, graceMs: 0 }, context);
  assert.equal(repeatedStop.duplicate, true, 'terminal Ctrl+C completion remains confirmed on repeated stop');
  assert.equal(repeatedStop.exitCode, 31);
  assertNativeCleanup(repeatedStop, 31);
  processId = '';

  await assert.rejects(
    () => startManagedProcess(workspace, config, {
      executable: process.execPath,
      argv: [script],
      kind: 'service',
      purpose: 'Invalid PTY mode.',
      pty: true
    }, context),
    /only available for kind: interactive/i
  );

  if (process.platform === 'win32') {
    const systemCmd = fs.realpathSync(path.join(process.env.SystemRoot || process.env.windir || 'C:\\Windows', 'System32', 'cmd.exe'));
    // Probe actual shell behavior. Windows may render startup banners, prompts,
    // cursor controls and 8.3 paths differently without breaking the PTY.
    const waitForCmdReady = async () => {
      const token = `RELAI_CMD_READY_${processId}`;
      const input = `echo ${token}\r`;
      const written = await writeManagedProcess(config, { processId, input }, context);
      assert.equal(written.acceptedBytes, Buffer.byteLength(input));
      return waitFor(snapshot => snapshot.status === 'running' && snapshot.pty === true
        && snapshot.columns === 80 && snapshot.stdout?.text?.includes(token));
    };
    const previousIdleTimeout = process.env.REL_AI_MCP_INTERACTIVE_PTY_IDLE_RETIRE_MS;
    process.env.REL_AI_MCP_INTERACTIVE_PTY_IDLE_RETIRE_MS = '1000';
    const baseline = hostResourceStats();
    try {
      const idleShell = await startManagedProcess(workspace, config, {
        executable: systemCmd,
        argv: ['/D', '/Q'],
        kind: 'interactive',
        purpose: 'Verify disposable task shell prompts retire automatically.',
        lifecycle: 'task',
        pty: true, columns: 80,
        startupWaitMs: 100
      }, { ...context, requestTaskContext: { taskId: context.taskId, session: { workspace: workspace.alias } } });
      processId = idleShell.processId;
      // Do not send input to the idle-shell fixture: input changes its idle lifecycle.
      await waitFor(snapshot => snapshot.status === 'running' && snapshot.pty === true
        && snapshot.columns === 80 && snapshot.stdout?.text?.includes('>'));
      const retired = await waitFor(snapshot => snapshot.status === 'stopped', 6000);
      assert.equal(retired.status, 'stopped', 'a disposable task cmd prompt retires after the configured grace period');
      assert.equal(retired.terminationConfirmed, true);
      assert.equal(hostResourceStats().persistent.active, baseline.persistent.active, 'retired task shells return retained-process capacity');
      processId = '';

      for (const lifecycle of [undefined, 'persistent']) {
        const persistedValue = lifecycle || 'default';
        const persistentShell = await startManagedProcess(workspace, config, {
          executable: systemCmd, argv: ['/D', '/Q'],
          kind: 'interactive', purpose: `Preserve ${persistedValue} persistent shell state.`,
          ...(lifecycle ? { lifecycle } : {}), pty: true, columns: 80, startupWaitMs: 100
        }, context);
        processId = persistentShell.processId;
        await waitForCmdReady();
        await writeManagedProcess(config, { processId, input: `set RELAI_PTY_STATE=${persistedValue}\r` }, context);
        await new Promise(resolve => setTimeout(resolve, 1300));
        const idle = readManagedProcess(config, { processId }, context);
        assert.equal(idle.status, 'running', `${persistedValue} persistence must survive the idle threshold`);
        assert.equal(hostResourceStats().heavy.active, baseline.heavy.active, 'idle persistent shells hold no active-work/startup token');
        assert.equal(hostResourceStats().persistent.active, baseline.persistent.active + 1, 'live persistent shells remain counted in the bounded retained-process quota');
        await writeManagedProcess(config, { processId, input: 'echo PERSISTED:%RELAI_PTY_STATE%\r' }, context);
        await waitFor(snapshot => snapshot.stdout.text.includes(`PERSISTED:${persistedValue}`));
        const stoppedPersistent = await stopManagedProcess(config, { processId, graceMs: 500 }, context);
        assert.equal(stoppedPersistent.status, 'stopped');
        assert.equal(stoppedPersistent.terminationConfirmed, true);
        assert.equal(hostResourceStats().persistent.active, baseline.persistent.active);
        processId = '';
      }
    } finally {
      if (previousIdleTimeout === undefined) delete process.env.REL_AI_MCP_INTERACTIVE_PTY_IDLE_RETIRE_MS;
      else process.env.REL_AI_MCP_INTERACTIVE_PTY_IDLE_RETIRE_MS = previousIdleTimeout;
    }
  }

  console.log('Managed PTY verified companion selection, exact target arguments/environment, observed input/resize, Ctrl+C, terminal/native cleanup, idle retirement, and persistent quota tests passed.');
} finally {
  if (processId) await stopManagedProcess(config, { processId, graceMs: 0 }, context).catch(() => {});
  fs.rmSync(root, { recursive: true, force: true, maxRetries: 10, retryDelay: 50 });
}

async function waitFor(predicate, timeoutMs = 5000) {
  const deadline = Date.now() + timeoutMs;
  let snapshot;
  while (Date.now() < deadline) {
    snapshot = readManagedProcess(config, { processId, maxBytes: 65536 }, context);
    if (predicate(snapshot)) return snapshot;
    await new Promise(resolve => setTimeout(resolve, 25));
  }
  // The PTY stream can contain commands, window titles and local paths.
  assert.fail(`Timed out waiting for PTY process output: ${JSON.stringify(snapshot && {
    status: snapshot.status, pty: snapshot.pty, columns: snapshot.columns, rows: snapshot.rows,
    stdoutBytes: snapshot.stdoutBytes, stderrBytes: snapshot.stderrBytes
  })}`);
}
