// Disposable installed-default stdio profile and exact helper launch observation.
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import readline from 'node:readline';
import { mcpBody } from './http-mcp.mjs';
import { observeInstalledExecutableDescriptors, waitForInstalledStage2Dispatch } from './http-test-server.mjs';

const sha = b => createHash('sha256').update(b).digest('hex');
export async function withInstalledReadFixture({install, root, helperSha, stage2Artifact, observeCheckpointGit = false}, workspace, run) {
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
  const env = {HOME:home, TMPDIR:home, PATH:path.dirname(process.execPath) + ':/usr/bin:/bin', LC_ALL:'C',
    REL_AI_MCP_CONFIG:config, REL_AI_MCP_STATE_DIR:state, REL_AI_MCP_ISOLATED:stage2Artifact ? '0' : '1',
    REL_AI_MCP_DISABLE_UPDATE_CHECK:'1', REL_AI_REDUCED_BACKGROUND_WORK:'1', NODE_DEBUG:'child_process',
    ...(stage2Artifact ? {REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH:'1'} : {})};
  const peers = [], stage2Correlations = new Set();
  function open() {
    const child = spawn(entry, [], {cwd:home, env, stdio:['pipe','pipe','pipe']});
    child.stdin.on('error', () => {});
    const closed = new Promise(resolve => { child.once('error', () => resolve(-1)); child.once('close', resolve); });
    const timer = setTimeout(() => child.kill('SIGKILL'), 45000);
    peers.push(async () => {
      child.stdin.end();
      try { assert.equal(await closed, 0, 'installed stdio did not exit cleanly'); } finally { clearTimeout(timer); }
    });
    const launches = [], stage2Frames = [];
    readline.createInterface({input:child.stderr}).on('line', line => {
      if (stage2Artifact && line.startsWith('REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH=')) stage2Frames.push(line);
      const launch = /^\s*file: '([^']+)',?$/u.exec(line);
      if (launch) launches.push(observeCheckpointGit && ['git','/usr/bin/git','/bin/git'].includes(launch[1])
        ? 'git-observation' : observe(line,child.pid) === expectedOwner);
    });
    const lines = readline.createInterface({input:child.stdout})[Symbol.asyncIterator]();
    let id = 0;
    const call = async (method, params = {}) => {
      const dispatchStart = stage2Frames.length;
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
          return reply;
        }
      }
    };
    return {call, launches, stage2Frames, stage2Correlations};
  }
  try {
    for (const dir of [project, state]) fs.mkdirSync(dir, {mode:0o700});
    fs.writeFileSync(config, JSON.stringify({version:7, stateDir:state, telemetry:{diagnosticsEnabled:false,
      usageReportingEnabled:false, endpoint:''}, workspaces:{[workspace]:{path:project, commands:{}, testCommands:{}}}}), {mode:0o600});
    return await run({workspace, project, open, canonicalSelected:Boolean(stage2Artifact)});
  } finally {
    try { await Promise.all(peers.map(close => close())); } finally { fs.rmSync(home, {recursive:true, force:true}); }
  }
}
