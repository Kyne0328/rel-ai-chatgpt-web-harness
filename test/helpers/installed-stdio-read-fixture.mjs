// Disposable installed-default stdio profile and exact helper launch observation.
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import readline from 'node:readline';
import { mcpBody } from './http-mcp.mjs';
import { makeInstalledPushLaunchWitness } from './installed-push-spawn-witness.mjs';
import { observeInstalledExecutableDescriptors, waitForInstalledStage2Dispatch } from './http-test-server.mjs';

// A headed Start launches the installed owner's Chrome driver. Keep the
// two allowlisted program identities separate from canonical owner evidence.
export function headedBrowserLaunch(program) {
  return ['which','/usr/bin/google-chrome'].includes(program) ? program : null;
}

const sha = b => createHash('sha256').update(b).digest('hex');
export async function withInstalledReadFixture({install, root, helperSha, stage2Artifact, observeCheckpointGit = false, observePushSpawns = false, browserDisplay}, workspace, run) {
  const modules = path.join(install, 'node_modules'), pkg = path.join(modules, 'rel-ai-mcp');
  const entry = path.join(modules, '.bin', 'rel-ai-mcp');
  assert.equal(fs.realpathSync(entry), path.join(pkg, 'bin', 'rel-ai-mcp.js'));
  const binaryPath = stage2Artifact?.binaryPath ?? path.join(pkg, 'bin', 'relai-native', 'linux-x64', 'relai-mcp-read');
  const sha256 = stage2Artifact?.serviceSha256 ?? helperSha;
  assert.equal(sha(fs.readFileSync(binaryPath)), sha256);
  const expectedOwner = stage2Artifact ? 'canonical' : 'legacy';
  const observe = observeInstalledExecutableDescriptors([{binaryPath,sha256,kind:expectedOwner}]);
  const home = fs.mkdtempSync(path.join(root, workspace + '-'));
  const state = path.join(home, 'state'), project = path.join(home, 'project'), config = path.join(home, 'config.json');
  const wrongWorkspace = browserDisplay ? workspace + '-other' : undefined;
  const other = path.join(home,'other');
  const env = {...(browserDisplay && {DISPLAY:browserDisplay.DISPLAY,XAUTHORITY:browserDisplay.XAUTHORITY}),
    HOME:home, TMPDIR:home, PATH:path.dirname(process.execPath) + ':/usr/bin:/bin', LC_ALL:'C',
    REL_AI_MCP_CONFIG:config, REL_AI_MCP_STATE_DIR:state, REL_AI_MCP_ISOLATED:stage2Artifact ? '0' : '1',
    REL_AI_MCP_DISABLE_UPDATE_CHECK:'1', REL_AI_REDUCED_BACKGROUND_WORK:'1', NODE_DEBUG:'child_process',
    ...(stage2Artifact ? {REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH:'1'} : {})};
  const peers = [], stage2Correlations = new Set();
  function open() {
    const witness = observePushSpawns ? makeInstalledPushLaunchWitness(home,stage2Artifact,'stdio',entry) : null;
    const child = spawn(entry, [], {cwd:home, env:witness ? {...env,...witness.env} : env, stdio:['pipe','pipe','pipe']});
    child.stdin.on('error', () => {});
    const origin = peers.length === 0 ? 'primary' : 'peer';
    let childError = false, timedOut = false, shutdownUnconfirmed = false;
    // Even a spawn error must be joined through close before removing HOME.
    child.once('error', () => { childError = true; });
    const timer = setTimeout(() => { timedOut = true; child.kill('SIGKILL'); }, 45000);
    const closed = new Promise(resolve => child.once('close', code => {
      clearTimeout(timer);
      resolve(code);
    }));
    let draining;
    const drain = () => draining ??= (async () => {
      try { child.stdin.end(); } catch { childError = true; }
      const code = await closed;
      const kind = timedOut ? 'timeout' : childError ? 'child-error'
        : code === null ? 'signal' : shutdownUnconfirmed ? 'shutdown-unconfirmed' : 'exit';
      const message = 'installed stdio did not exit cleanly: ' + origin + '/' + kind;
      assert.equal(code, 0, message);
      assert(!childError && !timedOut, message);
    })();
    peers.push(drain);
    const launches = [], stage2Frames = [];
    readline.createInterface({input:child.stderr}).on('line', line => {
      // Never include child stderr, debug metadata, or profile paths in errors.
      if (line === '[rel-ai-mcp] Shutdown cleanup could not be confirmed.') shutdownUnconfirmed = true;
      if (stage2Artifact && line.startsWith('REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH=')) stage2Frames.push(line);
      const launch = /^\s*file: '([^']+)',?$/u.exec(line);
      if (launch) launches.push(observeCheckpointGit && ['git','/usr/bin/git','/bin/git'].includes(launch[1])
        ? 'git-observation' : (browserDisplay ? headedBrowserLaunch(launch[1]) : null)
          ?? (observe(line,child.pid) === expectedOwner));
    });
    const output = readline.createInterface({input:child.stdout});
    const lines = output[Symbol.asyncIterator]();
    let id = 0;
    const cancelCall = (name, args) => {
      // One write, both SDK frames: cancel the matched request before the
      // native child can finish its asynchronous Ready/Go exchange.
      const requestId = ++id;
      let replied = false;
      const observe = line => {
        if (!line.trim()) return;
        try { if (JSON.parse(line).id === requestId) replied = true; }
        catch { replied = true; }
      };
      output.on('line',observe);
      child.stdin.write(mcpBody(requestId,'tools/call',{name,arguments:args}) + '\n'
        + mcpBody(null,'notifications/cancelled',{requestId}) + '\n');
      return () => {
        output.off('line',observe);
        assert.equal(replied,false,'cancelled SDK request must not return a response');
      };
    };
    const call = async (method, params = {}) => {
      const dispatchStart = stage2Frames.length, launchStart = launches.length;
      child.stdin.write(mcpBody(++id, method, params) + '\n');
      for (;;) {
        const {value,done} = await lines.next();
        assert(!done, 'installed stdio client shut down before reply');
        assert(value.length < 512 * 1024, 'oversized installed stdio response');
        if (!value.trim()) continue;
        const reply = JSON.parse(value);
        if (reply.id === id) {
          // Preserve the public reply and denial behavior. Only successful Read
          // actions/redemptions in a genuinely selected installed archive emit
          // success receipts; child identity is still checked independently.
          const successfulRead = !reply.error && (
            (method === 'tools/call' && params.name === 'relai_read' && reply.result?.isError === false)
            || (method === 'resources/read' && reply.result?.isError !== true && Array.isArray(reply.result?.contents))
          );
          if (stage2Artifact && successfulRead) await waitForInstalledStage2Dispatch(stage2Frames, dispatchStart, {
            transport:'stdio', method, label:`${workspace} ${method} ${id}`, correlations:stage2Correlations
          });
          if (stage2Artifact && method === 'tools/call' && params.name === 'relai_work'
            && params.arguments?.action === 'begin' && reply.result?.isError === false) {
            await waitForInstalledStage2Dispatch(stage2Frames,dispatchStart,{
              transport:'stdio',method,routedBinding:'relai_work:begin',label:workspace+' Begin',correlations:stage2Correlations
            });
            assert.deepEqual(launches.slice(launchStart),[true]);
          }
          return reply;
        }
      }
    };
    return {call, cancelCall, launches, stage2Frames, stage2Correlations, pid:child.pid, drain,
      ...(witness && {pushLaunches:witness.bind(child.pid)})};
  }
  const failures = [];
  let result;
  try {
    for (const dir of [project, state]) fs.mkdirSync(dir, {mode:0o700});
    if (browserDisplay) fs.mkdirSync(other,{mode:0o700});
    fs.writeFileSync(config, JSON.stringify({version:7, stateDir:state, telemetry:{diagnosticsEnabled:false,
      usageReportingEnabled:false, endpoint:''}, workspaces:{[workspace]:{path:project, commands:{}, testCommands:{}},
        ...(wrongWorkspace && {[wrongWorkspace]:{path:other,commands:{},testCommands:{}}})}}), {mode:0o600});
    result = await run({workspace, project, open, wrongWorkspace, home, config, state, canonicalSelected:Boolean(stage2Artifact)});
  } catch (error) { failures.push(error); }
  // Both principals still receive EOF together. A failed drain must neither
  // remove the shared profile out from under a peer nor hide a test failure.
  for (const end of await Promise.allSettled(peers.map(close => close()))) {
    if (end.status === 'rejected') failures.push(end.reason);
  }
  try { fs.rmSync(home, {recursive:true, force:true}); } catch (error) { failures.push(error); }
  if (failures.length === 1) throw failures[0];
  if (failures.length > 1) throw new AggregateError(failures, 'Installed stdio fixture failures');
  return result;
}
