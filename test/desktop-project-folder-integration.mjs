// Real Linux folder association, disposable app resources/config/home. No
// inherited desktop session, hosted MCP access, real project or real GUI.
import assert from 'node:assert/strict';
import { execFile } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { once } from 'node:events';
import { fileURLToPath } from 'node:url';
import { setTimeout as delay } from 'node:timers/promises';

if (process.platform !== 'linux') throw new Error('Linux directory-handler fixture required.');
const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), 'relai-open-project-')));
const bin = fileURLToPath(new URL('../bin/relai-native/desktop-backend/relai-mcp', import.meta.url));
let server;
const previousResourcesPath = process.resourcesPath;
try {
  const fixture = name => path.join(root,name);
  const dir = name => fs.mkdirSync(fixture(name), { recursive:true });
  for (const name of ['.rel-ai-mcp','launcher/.rel-ai-mcp','state','primary folder','secondary','cfg','data/applications','empty','resources/bin/relai-native/desktop-backend']) dir(name);
  Object.assign(process.env, { HOME:root, XDG_CONFIG_HOME:fixture('cfg'),XDG_CONFIG_DIRS:fixture('empty'),
    XDG_DATA_HOME:fixture('data'),XDG_DATA_DIRS:fixture('empty'), XDG_RUNTIME_DIR:root,
    REL_AI_MCP_CONFIG:fixture('.rel-ai-mcp/config.json'), REL_AI_MCP_STATE_DIR:fixture('state') });
  for (const key of ['DISPLAY','WAYLAND_DISPLAY','DBUS_SESSION_BUS_ADDRESS','XDG_CURRENT_DESKTOP','REL_AI_MCP_TOKEN','REL_AI_MCP_ALLOW_NO_AUTH']) delete process.env[key];
  const saved = JSON.stringify({ version:7,stateDir:fixture('state'),workspaces:{Demo:{path:fixture('primary folder'),sourcePaths:[fixture('primary folder'),fixture('secondary')]}} });
  fs.writeFileSync(process.env.REL_AI_MCP_CONFIG,saved,{ mode:0o600 });
  fs.writeFileSync(fixture('capture.mjs'), "import fs from 'node:fs';fs.appendFileSync(new URL('./opened',import.meta.url),JSON.stringify(process.argv.slice(2))+'\\n');");
  fs.writeFileSync(fixture('data/applications/fixture-folder.desktop'),
    `[Desktop Entry]\nType=Application\nName=Fixture File Manager\nExec="${process.execPath}" "${fixture('capture.mjs')}" %f\nMimeType=inode/directory;\nNoDisplay=true\n`);
  fs.writeFileSync(fixture('cfg/mimeapps.list'),'[Default Applications]\ninode/directory=fixture-folder.desktop;\n');
  fs.writeFileSync(fixture('data/applications/mimeinfo.cache'),'[MIME Cache]\ninode/directory=fixture-folder.desktop;\n');
  const rustBackend = fixture('resources/bin/relai-native/desktop-backend/relai-mcp');
  fs.copyFileSync(process.argv[2] || bin,rustBackend);
  process.resourcesPath = fixture('resources');
  // The utility process receives one absolute config path from its owner. A
  // launcher's later cwd/env changes must not redirect project operations.
  const absoluteConfig = process.env.REL_AI_MCP_CONFIG;
  const runRust = args => new Promise((resolve,reject) => {
    execFile(rustBackend,args,{
      cwd:path.dirname(rustBackend),env:{...process.env,REL_AI_MCP_CONFIG:absoluteConfig},
      shell:false,timeout:8000,maxBuffer:1024,encoding:'utf8',killSignal:'SIGKILL'
    },(error,stdout) => error ? reject(error) : resolve(JSON.parse(stdout)));
  });
  const readFileAccess = async () => {
    try {
      const reply = await runRust(['--desktop-project-file-access']);
      return ['on','off','missing','unavailable','unsupported'].includes(reply?.state) ? {state:reply.state} : {state:'unavailable'};
    } catch { return {state:'unavailable'}; }
  };
  const openProjectFolder = async alias => {
    try {
      const reply = await runRust(['--desktop-open-project',alias]);
      return ['opened','notFound','unavailable','unsupported'].includes(reply?.state) ? {state:reply.state} : {state:'unavailable'};
    } catch { return {state:'unavailable'}; }
  };
  const launcherCwd = process.cwd();
  fs.writeFileSync(fixture('launcher/.rel-ai-mcp/config.json'), JSON.stringify({
    ...JSON.parse(saved), projectAccess:{directFilesystem:true}
  }), { mode:0o600 });
  try {
    process.chdir(fixture('launcher'));
    process.env.REL_AI_MCP_CONFIG = '.rel-ai-mcp/config.json';
    assert.deepEqual(await readFileAccess(), {state:'off'});
  } finally {
    process.env.REL_AI_MCP_CONFIG = absoluteConfig;
    process.chdir(launcherCwd);
  }
  const { startHttpServer } = await import('../src/httpServer.ts');
  server = startHttpServer({ host:'127.0.0.1', port:0, isolated:true, writeProfile:false, token:'fixture-only',
    openProjectFolder, getProjectFileAccess: readFileAccess });
  await once(server,'listening');
  const base = 'http://127.0.0.1:' + server.address().port;
  const post = (workspace,cookie) => fetch(base+'/api/open-folder', { method:'POST', headers:{ 'content-type':'application/json', ...(cookie ? { cookie } : {}) },body:JSON.stringify({workspace}) });
  assert.equal((await post('Demo','')).status,401);
  const access = (cookie, suffix = '') => fetch(base + '/api/workspaces/file-access' + suffix, { headers: cookie ? { cookie } : {} });
  assert.equal((await access('')).status,401);
  const auth = await fetch(base+'/dashboard?token=fixture-only');
  const cookie = auth.headers.get('set-cookie')?.split(';')[0];
  assert.ok(cookie);
  assert.deepEqual(await (await access(cookie)).json(), {state:'off'});
  assert.equal((await access(cookie, '?path=not-allowed')).status, 400);
  // Exercise the real Rust projection, not the broad Node config snapshot.
  const config = process.env.REL_AI_MCP_CONFIG;
  const changed = JSON.stringify({...JSON.parse(saved), projectAccess:{directFilesystem:'TRUE'}, telemetry:{diagnosticsEnabled:true,endpoint:'https://private.invalid/'}});
  fs.writeFileSync(config, changed);
  assert.deepEqual(await (await access(cookie)).json(), {state:'on'});
  assert.equal(fs.readFileSync(config,'utf8'), changed);
  fs.renameSync(config, config+'.bak');
  assert.deepEqual(await (await access(cookie)).json(), {state:'missing'});
  assert.ok(!fs.existsSync(config));
  fs.writeFileSync(config, '{');
  assert.deepEqual(await (await access(cookie)).json(), {state:'unavailable'});
  assert.equal(fs.readFileSync(config,'utf8'), '{');
  fs.writeFileSync(config, saved);
  assert.deepEqual(await (await post('Demo',cookie)).json(),{ok:true,state:'opened'});
  const expected=JSON.stringify([fixture('primary folder')])+'\n';
  for (let i=0;i<80 && !fs.existsSync(fixture('opened'));i++) await delay(50);
  assert.equal(fs.readFileSync(fixture('opened'),'utf8'),expected);
  for (const label of [fixture('secondary'),'source:2','Unknown','demo']) {
    assert.deepEqual(await (await post(label,cookie)).json(),{ok:false,state:'notFound'});
  }
  assert.equal(fs.readFileSync(fixture('opened'),'utf8'),expected);
  assert.equal(fs.readFileSync(process.env.REL_AI_MCP_CONFIG,'utf8'),saved);
  console.log('Dashboard auth → project alias → packaged Rust → isolated directory handler passed; one exact primary opened and no other path.');
} finally {
  if (server) { await new Promise(resolve => server.close(resolve)); await server.waitForShutdown?.(); }
  if (previousResourcesPath === undefined) delete process.resourcesPath;
  else process.resourcesPath = previousResourcesPath;
  fs.rmSync(root,{recursive:true,force:true});
}
