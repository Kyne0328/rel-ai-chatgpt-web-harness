import assert from 'node:assert/strict';
import { once } from 'node:events';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { randomUUID } from 'node:crypto';

const root = fs.mkdtempSync(path.join(os.homedir(), '.rel-ai-mcp', 'device-dashboard-test-'));
const configPath = path.join(root, 'config.json');
const token = 'test-' + randomUUID();
process.env.REL_AI_MCP_CONFIG = configPath;
process.env.REL_AI_MCP_STATE_DIR = root;
process.env.REL_AI_MCP_TOKEN = token;

let server;
try {
  const { makeDefaultConfig, invalidateConfigCache } = await import('../src/config.js');
  const { createDashboardBootstrap } = await import('../src/http/dashboardSessions.ts');
  const { startHttpServer } = await import('../src/httpServer.ts');
  const { closeNativeDeviceConnections } = await import('../src/deviceNativeBridge.js');

  const config = { ...makeDefaultConfig(), stateDir: root, workspaces: {} };
  fs.writeFileSync(configPath, JSON.stringify(config));
  invalidateConfigCache();
  server = startHttpServer({ host:'127.0.0.1', port:0, token, exitOnError:false });
  await once(server, 'listening');
  const base = 'http://127.0.0.1:' + server.address().port;
  const response = await fetch(base + '/api/devices', { headers: {connection:'close'} });
  assert.ok([401,403].includes(response.status), 'unauthenticated requests cannot read device permission settings');
  await response.arrayBuffer();

  const bootstrap = await fetch(base + '/dashboard?bootstrap=' + encodeURIComponent(createDashboardBootstrap(token)), {
    headers:{connection:'close'}
  });
  assert.equal(bootstrap.status,200);
  const cookie = String(bootstrap.headers.get('set-cookie') || '').split(';')[0];
  assert.ok(cookie.startsWith('relai_dashboard_session='), 'authenticated HttpOnly session cookie');
  await bootstrap.arrayBuffer();

  const request = async (url, body) => {
    const res = await fetch(base+url, {
      method:body===undefined?'GET':'POST',
      headers:{cookie,connection:'close',...(body===undefined?{}:{'content-type':'application/json'})},
      ...(body===undefined?{}:{body:JSON.stringify(body)})
    });
    return {status:res.status,body:await res.json()};
  };
  const initial = await request('/api/devices');
  assert.equal(initial.status,200);
  assert.equal(initial.body.machineAccess.enabled,false);
  assert.equal(initial.body.deviceAccess.serial.enabled,false);
  const saved = await request('/api/devices/settings',{
    machineAccess:{enabled:true},
    serial:{enabled:true,allowWrite:false,approvedPorts:[]},
    ssh:{enabled:true,allowInput:false,approvedHosts:[],executable:''}
  });
  assert.equal(saved.status,200,JSON.stringify(saved));
  assert.equal(saved.body.deviceAccess.ssh.enabled,true);
  assert.equal(saved.body.machineAccess.enabled,true);
  assert.deepEqual(JSON.parse(fs.readFileSync(configPath,'utf8')).workspaces,{});

  const listed = await request('/api/devices/action',{kind:'serial',action:'list'});
  assert.equal(listed.status,200,JSON.stringify(listed));
  assert.ok(Array.isArray(listed.body.ports));

  const blocked = await request('/api/devices/action',{kind:'ssh',action:'open',host:'router.local',user:'admin'});
  assert.equal(blocked.status,400,JSON.stringify(blocked));
  assert.match(blocked.body.error,/SSH_ACCESS_DENIED/);

  const malformed = await request('/api/devices/settings',{
    ssh:{enabled:'true',approvedHosts:['router.local']}
  });
  assert.equal(malformed.status,400);
  assert.equal(JSON.parse(fs.readFileSync(configPath,'utf8')).deviceAccess.ssh.enabled,true);

  const disabled = await request('/api/devices/settings',{
    machineAccess:{enabled:false},
    serial:{enabled:false,allowWrite:false,approvedPorts:[]},
    ssh:{enabled:false,allowInput:false,approvedHosts:[],executable:''}
  });
  assert.equal(disabled.status,200,JSON.stringify(disabled));
  const refused = await request('/api/devices/action',{kind:'serial',action:'list'});
  assert.equal(refused.status,400);
  assert.match(refused.body.error,/not enabled/i);
  closeNativeDeviceConnections();
  console.log('Authenticated projectless device dashboard, native serial and SSH denial, configuration revocation: passed.');
} finally {
  if (server) {
    server.closeAllConnections?.();
    await new Promise(resolve => server.close(resolve));
  }
  delete process.env.REL_AI_MCP_CONFIG;
  delete process.env.REL_AI_MCP_STATE_DIR;
  delete process.env.REL_AI_MCP_TOKEN;
  try { fs.rmSync(root,{recursive:true,force:true,maxRetries:8,retryDelay:100}); }
  catch (error) {
    if (!['EPERM','EBUSY'].includes(error.code)) { process.exitCode=1; console.error(error); }
  }
}
