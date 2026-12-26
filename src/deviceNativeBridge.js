// A private native Rust MCP sidecar owns serial and SSH handles. One sidecar
// per authenticated principal prevents cross-client device-session adoption.
import { spawn } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { createHash, randomUUID } from 'node:crypto';
import { fileURLToPath } from 'node:url';
import { getConfigPath } from './config.js';
import { principalFingerprint } from './mcp/principal.ts';
import { ensureGeneralMachineDirectory } from './generalMachineScope.js';

const BIN = process.platform === 'win32' ? 'relai-mcp.exe' : 'relai-mcp';
const MAX_FRAME = 1024 * 1024;
const MAX_CAPTURE_BYTES = 16 * 1024 * 1024;
const clients = new Map();
const META = Object.freeze({
  'io.modelcontextprotocol/protocolVersion': '2026-07-28',
  'io.modelcontextprotocol/clientInfo': { name:'relai-local-device', version:'1' },
  'io.modelcontextprotocol/clientCapabilities': {}
});

function fault(code, message) {
  return Object.assign(new Error(message), { code, retryable:false });
}

function nativeBinary() {
  const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
  const candidates = [
    ...(process.resourcesPath ? [path.join(process.resourcesPath, 'bin', 'relai-native', 'desktop-backend', BIN)] : []),
    path.join(root, 'bin', 'relai-native', 'desktop-backend', BIN),
    path.join(root, 'crates', 'relai-mcp', 'target', 'debug', BIN)
  ];
  const binary = candidates.find(candidate => {
    try { return fs.statSync(candidate).isFile(); } catch { return false; }
  });
  if (!binary) throw fault('DEVICE_NATIVE_UNAVAILABLE', 'The native Rust MCP executable is not installed.');
  return binary;
}

function grantHash(config) {
  return createHash('sha256').update(JSON.stringify(config.deviceAccess || {})).digest('hex');
}

function close(client, reason = fault('DEVICE_NATIVE_DISCONNECTED', 'Native device session closed.')) {
  if (client.closed) return;
  client.closed = true;
  clients.delete(client.key);
  client.child.kill();
  for (const waiter of client.pending.values()) waiter.reject(reason);
  client.pending.clear();
}

function spawnClient(key, binary, grant) {
  const child = spawn(binary, ['--stdio', '--config', getConfigPath()], {
    cwd:path.dirname(binary), windowsHide:true, stdio:['pipe','pipe','pipe'], env:process.env
  });
  const client = {
    key, grant, binary, child, closed:false, pending:new Map(),
    pendingBytes:Buffer.alloc(0), lastUsed:Date.now()
  };
  child.stderr.on('data', () => {}); // Discard, never log console or secrets.
  child.stdout.on('data', data => {
    if (client.closed) return;
    client.pendingBytes = Buffer.concat([client.pendingBytes, data]);
    if (client.pendingBytes.length > MAX_FRAME) {
      close(client, fault('DEVICE_NATIVE_PROTOCOL', 'Oversized native device response.'));
      return;
    }
    let boundary;
    while ((boundary = client.pendingBytes.indexOf(10)) !== -1) {
      const line = client.pendingBytes.subarray(0, boundary);
      client.pendingBytes = client.pendingBytes.subarray(boundary + 1);
      let message;
      try { message = JSON.parse(line.toString('utf8')); }
      catch { close(client, fault('DEVICE_NATIVE_PROTOCOL', 'Malformed native device response.')); return; }
      const id = String(message?.id || '');
      const waiter = client.pending.get(id);
      if (!waiter) { close(client, fault('DEVICE_NATIVE_PROTOCOL', 'Unexpected native response ID.')); return; }
      client.pending.delete(id);
      if (message.error) waiter.reject(fault(
        String(message.error.message || 'DEVICE_NATIVE_REJECTED'),
        'Native device refused request: ' + String(message.error.message || 'unknown')
      ));
      else if (message.result?.ok === true) waiter.resolve(message.result);
      else waiter.reject(fault('DEVICE_NATIVE_PROTOCOL', 'Invalid native device result.'));
    }
  });
  child.once('error', () => close(client));
  child.once('exit', () => close(client));
  clients.set(key, client);
  return client;
}

function getClient(config, principal) {
  const key = principalFingerprint(principal);
  const binary = nativeBinary();
  const grant = grantHash(config);
  let client = clients.get(key);
  if (client && !client.closed && client.binary === binary && client.grant === grant) {
    client.lastUsed = Date.now();
    return client;
  }
  if (client) close(client);
  if (clients.size >= 8) {
    const oldest = [...clients.values()].sort((a,b) => a.lastUsed - b.lastUsed)[0];
    close(oldest);
  }
  return spawnClient(key, binary, grant);
}

function request(client, tool, args, signal, duration) {
  if (client.closed) return Promise.reject(fault('DEVICE_NATIVE_DISCONNECTED', 'Native owner closed.'));
  if (signal?.aborted) return Promise.reject(fault('DEVICE_CANCELLED', 'Device operation cancelled.'));
  const id = randomUUID();
  const payload = JSON.stringify({
    jsonrpc:'2.0',id,method:'tools/call',
    params:{name:tool,arguments:args,_meta:META}
  }) + '\n';
  if (Buffer.byteLength(payload) > MAX_FRAME) {
    return Promise.reject(fault('DEVICE_REQUEST_LIMIT', 'Device request too large.'));
  }
  return new Promise((resolve,reject) => {
    const abort = () => close(client, fault('DEVICE_CANCELLED', 'Device operation cancelled; sessions closed.'));
    const done = (result,error) => {
      clearTimeout(timer);
      signal?.removeEventListener('abort',abort);
      if (error) reject(error); else resolve(result);
    };
    const timer = setTimeout(() => close(client,
      fault('DEVICE_TIMEOUT', 'Device operation timed out; session closed. Do not retry writes without verifying device state.')
    ), duration);
    timer.unref?.();
    client.pending.set(id,{resolve:v=>done(v),reject:e=>done(undefined,e)});
    signal?.addEventListener('abort',abort,{once:true});
    client.child.stdin.write(payload, error => {
      if (error) close(client, fault('DEVICE_NATIVE_DISCONNECTED', 'Could not deliver device request.'));
    });
  });
}

function saveTrace(config, workId, tool, args, reply) {
  // Idle polls are not meaningful device activity and must not flood history.
  if (args.action === 'read' && !reply.bytesRead) return null;
  const root = ensureGeneralMachineDirectory(config, workId);
  const identity = String(args.sessionId || reply.sessionId || reply.session?.sessionId || '');
  const activity = {
    at:new Date().toISOString(), tool, action:args.action, sessionId:identity,
    port:args.port || reply.session?.selectedPort || undefined,
    host:args.host || reply.host || undefined,
    bytesRead:reply.bytesRead || 0, bytesWritten:reply.bytesWritten || 0
  };
  fs.appendFileSync(path.join(root,'device-activity.jsonl'),JSON.stringify(activity)+'\n',
    {flag:'a',mode:0o600});
  if (args.action !== 'read' || args.capture !== true || !reply.dataBase64) return null;
  if (!/^(ser|ssh)_[a-f0-9]{32}$/.test(identity)) throw fault('DEVICE_CAPTURE_INVALID','Invalid device session identifier.');
  const captures=path.join(root,'captures');
  fs.mkdirSync(captures,{recursive:true,mode:0o700});
  const output=path.join(captures,identity+'.bin');
  const bytes=Buffer.from(reply.dataBase64,'base64');
  let prior=0;
  try { prior=fs.statSync(output).size; }
  catch (e) { if (e.code !== 'ENOENT') throw e; }
  if (prior+bytes.length > MAX_CAPTURE_BYTES) throw fault('DEVICE_CAPTURE_LIMIT','Device capture reached its size bound.');
  fs.appendFileSync(output,bytes,{flag:'a',mode:0o600});
  return output;
}

export async function callNativeDevice(tool,config,args,context={}) {
  const kind = tool === 'relai_serial' ? 'serial' : tool === 'relai_ssh' ? 'ssh' : '';
  if (!kind || config.deviceAccess?.[kind]?.enabled !== true) {
    throw fault('DEVICE_ACCESS_DISABLED','Local device access is not enabled.');
  }
  // Work attribution and capture remain in the host. The native serial/SSH
  // protocol accepts only device action arguments, never task metadata.
  const {capture:ignored,work_id:attribution,independent:scope,...nativeArgs}=args;
  const client=getClient(config,context.principal);
  const duration=args.action==='open' ? 18000 : args.action==='read'
    ? Math.min(6000,2600+Number(args.waitMs||0)):6000;
  const reply=await request(client,tool,nativeArgs,context.signal,duration);
  // Persistence is best effort *after* physical I/O. A trace-disk failure
  // must not claim a successful device write failed or invite a retry.
  let capturePath;
  let traceWarning;
  try { capturePath=saveTrace(config,context.taskId,tool,args,reply); }
  catch { traceWarning='Device operation completed, but its local activity/capture could not be saved.'; }
  return {...reply,...(capturePath?{capturePath}:{}),...(traceWarning?{traceWarning}:{})};
}

export function closeNativeDeviceConnections() {
  for(const client of [...clients.values()]) close(client);
}
