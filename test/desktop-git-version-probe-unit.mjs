import assert from 'node:assert/strict';
import { randomBytes } from 'node:crypto';
import { once } from 'node:events';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { pathToFileURL } from 'node:url';
import { localHttpFetch as fetch } from './helpers/http-test-server.mjs';

const root = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-desktop-git-version-test-'));
const stateDir = path.join(root, 'state'), config = path.join(root, 'config.json');
fs.writeFileSync(config, JSON.stringify({ version:7,stateDir,workspaces:{} }), { mode:0o600 });
Object.assign(process.env, {
  HOME:root, USERPROFILE:root, XDG_CONFIG_HOME:root, XDG_DATA_HOME:root, XDG_STATE_HOME:stateDir,
  REL_AI_MCP_CONFIG:config, REL_AI_MCP_STATE_DIR:stateDir, REL_AI_MCP_ISOLATED:'1',
  REL_AI_MCP_DISABLE_UPDATE_CHECK:'1', REL_AI_REDUCED_BACKGROUND_WORK:'1'
});
delete process.env.REL_AI_MCP_GIT;
const { startHttpServer } = await import('../src/httpServer.ts');
const { resolveGitExecutable } = await import('../src/gitExecutable.js');
const token = randomBytes(24).toString('hex');
const selected = resolveGitExecutable();
assert(selected, 'test needs an existing Git resolver result');

async function exercise(probe, expected) {
  let calls = 0;
  const server = startHttpServer({ host:'127.0.0.1',port:0,token,isolated:true,writeProfile:false,
    probeDesktopSystemGitVersion:git => {
      calls++;
      assert.equal(git, selected);
      return probe(git);
    }
  });
  try {
    if (!server.listening) await once(server,'listening');
    const base = 'http://127.0.0.1:' + server.address().port;
    const route = base + '/api/diagnostics';
    assert.equal((await fetch(route)).status,401);
    assert.equal((await fetch(route,{headers:{authorization:'Bearer '+token}})).status,401);
    assert.equal(calls,0);
    const login = await fetch(base + '/dashboard?token=' + encodeURIComponent(token));
    assert.equal(login.status,200);
    const cookie = String(login.headers.get('set-cookie') || '').split(';')[0];
    assert.match(cookie,/^relai_dashboard_session=/);
    for (let i = 0; i < 2; i++) {
      const response = await fetch(route,{headers:{cookie}});
      assert.equal(response.status,200);
      const report=await response.json(), check = report.checks.find(row => row.id === 'git-cli');
      expected(check);
    }
    assert.equal(calls,1,'must share one Git version request for the authorized desktop scope');
  } finally {
    await new Promise(resolve => server.close(resolve));
  }
}

try {
  await exercise(async () => 'git version 0.0.0-fixture', check => {
    assert.equal(check.status,'Passed');
    assert.equal(check.detail,'git version 0.0.0-fixture');
  });
  await exercise(async () => { throw new Error('fixture probe failed'); }, check => {
    assert.equal(check.status,'Unavailable');
    assert.equal(check.detail,'fixture probe failed');
  });
  if (process.argv[2]) {
    const module = path.resolve(process.argv[2]);
    const { createDesktopGitVersionProbe } = await import(pathToFileURL(module));
    const probe = createDesktopGitVersionProbe();
    assert.equal(typeof probe,'function','expected root-owned Linux desktop package resource capability');
    assert.equal(await probe('/opt/fixture/custom-git'),null,'custom Git must not be substituted');
    assert.equal(selected,'/usr/bin/git','CI fixture needs the selected system Git');
    await exercise(probe, check => {
      assert.equal(check.status,'Passed');
      assert.match(check.detail,/^git version [0-9]/);
    });
    console.log('Verified the real installed Rust helper through authenticated loopback desktop diagnostics.');
  }
  console.log('Desktop diagnostics reject unauthorized access, share a sample, and do not retry failed native probes.');
} finally { fs.rmSync(root,{recursive:true,force:true}); }
