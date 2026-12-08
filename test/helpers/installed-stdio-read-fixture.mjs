// Disposable installed-default stdio profile and exact helper launch observation.
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import readline from 'node:readline';
import { mcpBody } from './http-mcp.mjs';

const sha = b => createHash('sha256').update(b).digest('hex');
export async function withInstalledReadFixture({install, root, helperSha}, workspace, run) {
  const modules = path.join(install, 'node_modules'), pkg = path.join(modules, 'rel-ai-mcp');
  const entry = path.join(modules, '.bin', 'rel-ai-mcp');
  assert.equal(fs.realpathSync(entry), path.join(pkg, 'bin', 'rel-ai-mcp.js'));
  const helper = path.join(pkg, 'bin', 'relai-native', 'linux-x64', 'relai-mcp-read');
  const pinned = fs.statSync(helper, {bigint:true});
  assert.equal(sha(fs.readFileSync(helper)), helperSha);
  const home = fs.mkdtempSync(path.join(root, workspace + '-'));
  const state = path.join(home, 'state'), project = path.join(home, 'project'), config = path.join(home, 'config.json');
  const env = {HOME:home, TMPDIR:home, PATH:path.dirname(process.execPath) + ':/usr/bin:/bin', LC_ALL:'C',
    REL_AI_MCP_CONFIG:config, REL_AI_MCP_STATE_DIR:state, REL_AI_MCP_ISOLATED:'1',
    REL_AI_MCP_DISABLE_UPDATE_CHECK:'1', REL_AI_REDUCED_BACKGROUND_WORK:'1', NODE_DEBUG:'child_process'};
  const peers = [];
  function open() {
    const child = spawn(entry, [], {cwd:home, env, stdio:['pipe','pipe','pipe']});
    child.stdin.on('error', () => {});
    const closed = new Promise(resolve => { child.once('error', () => resolve(-1)); child.once('close', resolve); });
    const timer = setTimeout(() => child.kill('SIGKILL'), 45000);
    peers.push(async () => {
      child.stdin.end();
      try { assert.equal(await closed, 0, 'installed stdio did not exit cleanly'); } finally { clearTimeout(timer); }
    });
    const launches = [];
    readline.createInterface({input:child.stderr}).on('line', line => {
      const match = /^\s*file: '([^']+)',?$/.exec(line);
      if (!match) return;
      const observed = match[1];
      if (!new RegExp('^/proc/' + child.pid + '/fd/[0-9]+$').test(observed)) { launches.push(false); return; }
      let fd;
      try {
        fd = fs.openSync(observed, fs.constants.O_RDONLY | fs.constants.O_NONBLOCK);
        const st = fs.fstatSync(fd, {bigint:true});
        launches.push(st.isFile() && st.dev === pinned.dev && st.ino === pinned.ino && st.size === pinned.size
          && sha(fs.readFileSync(fd)) === helperSha);
      } catch { launches.push(false); } finally { if (fd !== undefined) fs.closeSync(fd); }
    });
    const lines = readline.createInterface({input:child.stdout})[Symbol.asyncIterator]();
    let id = 0;
    const call = async (method, params = {}) => {
      child.stdin.write(mcpBody(++id, method, params) + '\n');
      for (;;) {
        const {value,done} = await lines.next();
        assert(!done, 'installed stdio client shut down before reply');
        assert(value.length < 512 * 1024, 'oversized installed stdio response');
        if (!value.trim()) continue;
        const reply = JSON.parse(value);
        if (reply.id === id) return reply;
      }
    };
    return {call, launches};
  }
  try {
    for (const dir of [project, state]) fs.mkdirSync(dir, {mode:0o700});
    fs.writeFileSync(config, JSON.stringify({version:7, stateDir:state, telemetry:{diagnosticsEnabled:false,
      usageReportingEnabled:false, endpoint:''}, workspaces:{[workspace]:{path:project, commands:{}, testCommands:{}}}}), {mode:0o600});
    return await run({workspace, project, open});
  } finally {
    try { await Promise.all(peers.map(close => close())); } finally { fs.rmSync(home, {recursive:true, force:true}); }
  }
}
