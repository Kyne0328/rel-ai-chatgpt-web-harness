import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import { spawn, spawnSync } from 'node:child_process';
import { once } from 'node:events';
import http from 'node:http';
import path from 'node:path';
import { createInterface } from 'node:readline';

const DEFAULT_HOST = '127.0.0.1';
const LISTEN_TIMEOUT_MS = 30_000;
const HEALTH_TIMEOUT_MS = 10_000;

async function reserveHttpTestPort() {
  const server = http.createServer();
  server.listen(0, DEFAULT_HOST);
  await once(server, 'listening');
  const port = server.address().port;
  const closed = once(server, 'close');
  server.close();
  await closed;
  return port;
}

async function startHttpTestServer({ root, configPath, token, stateDir, env = {}, port: requestedPort = 0, onStderrLine }) {
  const host = DEFAULT_HOST;
  const child = spawn(process.execPath, [
    path.join(root, 'bin', 'rel-ai-mcp-http.js'),
    '--host', host,
    '--port', String(requestedPort),
    '--no-profile-write'
  ], {
    cwd: root,
    stdio: ['ignore', 'ignore', 'pipe'],
    env: {
      ...process.env,
      ...env,
      REL_AI_MCP_CONFIG: configPath,
      REL_AI_MCP_TOKEN: token,
      REL_AI_MCP_STATE_DIR: stateDir
    }
  });

  let stderr = '';
  child.stderr.on('data', chunk => { stderr += chunk.toString('utf8'); });
  if (onStderrLine) createInterface({ input:child.stderr }).on('line', line => onStderrLine(line, child.pid));
  const getStderr = () => stderr;

  try {
    const port = await waitForListeningPort(child, getStderr, host);
    const base = `http://${host}:${port}`;
    await waitForHealth(child, base, getStderr);
    return { child, base, port, getStderr };
  } catch (error) {
    await stopHttpTestServer(child);
    throw error;
  }
}

async function waitForListeningPort(child, getStderr, host) {
  const deadline = Date.now() + LISTEN_TIMEOUT_MS;
  const pattern = new RegExp(`HTTP server listening on http:\\/\\/${escapeRegExp(host)}:(\\d+)`);
  while (Date.now() < deadline) {
    const match = getStderr().match(pattern);
    if (match) {
      const port = Number(match[1]);
      if (Number.isInteger(port) && port > 0) return port;
      throw new Error(`HTTP test server reported an invalid listening port: ${match[1]}`);
    }
    if (child.exitCode != null) {
      throw new Error(`HTTP test server exited before listening (code ${child.exitCode}).\n${getStderr()}`);
    }
    await delay(25);
  }
  throw new Error(`HTTP test server did not report a listening port within ${LISTEN_TIMEOUT_MS}ms.\n${getStderr()}`);
}

async function waitForHealth(child, base, getStderr) {
  const deadline = Date.now() + HEALTH_TIMEOUT_MS;
  while (Date.now() < deadline) {
    if (child.exitCode != null) {
      throw new Error(`HTTP test server exited before becoming healthy (code ${child.exitCode}).\n${getStderr()}`);
    }
    try {
      const response = await localHttpFetch(`${base}/health`);
      if (response.ok) return;
    } catch {}
    await delay(50);
  }
  throw new Error(`HTTP test server did not become healthy within ${HEALTH_TIMEOUT_MS}ms.\n${getStderr()}`);
}

function localHttpFetch(input, init = {}) {
  const target = new URL(input);
  if (target.protocol !== 'http:') throw new Error(`Local HTTP test client only accepts http: URLs, got ${target.protocol}`);
  const method = String(init.method || 'GET').toUpperCase();
  const headers = new Headers(init.headers || {});
  headers.set('connection', 'close');
  headers.set('accept-encoding', 'identity');
  const body = requestBody(init.body);
  if (body && !headers.has('content-length')) headers.set('content-length', String(body.length));

  return new Promise((resolve, reject) => {
    const request = http.request(target, {
      method,
      headers: Object.fromEntries(headers.entries()),
      agent: false
    }, response => {
      const chunks = [];
      response.on('data', chunk => chunks.push(chunk));
      response.on('error', reject);
      response.on('end', () => {
        const responseBody = Buffer.concat(chunks);
        const responseHeaders = new Headers();
        for (const [name, value] of Object.entries(response.headers)) {
          if (Array.isArray(value)) {
            for (const item of value) responseHeaders.append(name, item);
          } else if (value != null) {
            responseHeaders.set(name, String(value));
          }
        }
        const status = Number(response.statusCode || 0);
        resolve({
          status,
          ok: status >= 200 && status < 300,
          headers: responseHeaders,
          text: async () => responseBody.toString('utf8'),
          json: async () => JSON.parse(responseBody.toString('utf8')),
          arrayBuffer: async () => responseBody.buffer.slice(responseBody.byteOffset, responseBody.byteOffset + responseBody.byteLength)
        });
      });
    });
    request.on('error', error => {
      const code = String(error?.code || '').trim();
      const wrapped = new Error(
        `Local HTTP request ${method} ${target.pathname} failed${code ? ` (${code})` : ''}: ${error instanceof Error ? error.message : String(error)}`,
        { cause: error }
      );
      if (code) wrapped.code = code;
      reject(wrapped);
    });
    if (body) request.write(body);
    request.end();
  });
}

function requestBody(value) {
  if (value == null) return null;
  if (Buffer.isBuffer(value)) return value;
  if (value instanceof ArrayBuffer) return Buffer.from(value);
  if (ArrayBuffer.isView(value)) return Buffer.from(value.buffer, value.byteOffset, value.byteLength);
  return Buffer.from(String(value), 'utf8');
}

async function stopHttpTestServer(child) {
  if (!child || child.exitCode != null) return;
  child.kill('SIGKILL');
  await Promise.race([
    once(child, 'close'),
    delay(2_000)
  ]).catch(() => {});
}

function delay(ms) {
  return new Promise(resolve => setTimeout(resolve, ms));
}

function escapeRegExp(value) {
  return String(value).replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
}

// Dormant Stage-2 evidence mode. It never selects a Rust route: it only
// validates that the normal installed entrypoint already selected the exact
// canonical binary and that the canonical process emitted private dispatch
// evidence on stderr. The evidence is never placed in a client response.
const STAGE2_DISPATCH_PREFIX = 'REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH=';
function assertInstalledStage2Artifact({ packageRoot, archive, archiveSha256 }) {
  assert(/^[a-f0-9]{64}$/.test(archiveSha256), 'Stage-2 evidence requires the exact release archive digest');
  const relative = 'bin/relai-native/linux-x64/relai-mcp';
  const binaryPath = path.join(packageRoot, relative);
  const receiptPath = path.join(packageRoot, 'bin', 'relai-native', 'linux-x64', 'installed-actions.json');
  const binaryStat = fs.lstatSync(binaryPath, { bigint:true });
  assert(binaryStat.isFile() && (binaryStat.mode & 0o111n) !== 0n && (binaryStat.mode & 0o022n) === 0n
    && !binaryStat.isSymbolicLink(), 'Stage-2 installed service must be a regular executable file');
  const binaryBytes = fs.readFileSync(binaryPath);
  const serviceSha256 = createHash('sha256').update(binaryBytes).digest('hex');
  const receipt = JSON.parse(fs.readFileSync(receiptPath, 'utf8'));
  assert.deepEqual(receipt, { schemaVersion:1, platform:'linux', arch:'x64', binary:'relai-mcp',
    protocol:2, sha256:serviceSha256, size:binaryBytes.length });
  const packed = spawnSync('/usr/bin/tar', ['-xOzf', archive, `package/${relative}`], {
    env:{ PATH:'/usr/bin:/bin', LC_ALL:'C' }, maxBuffer:128*1024*1024, timeout:30000
  });
  assert.equal(packed.status, 0, 'Stage-2 canonical service is missing from the exact release archive');
  assert.deepEqual(packed.stdout, binaryBytes, 'installed canonical service differs from the exact release archive');
  // The generic Node launcher and a shared sidecar may remain for bindings
  // not yet switched. The public dispatch and canonical-loss negative below
  // prove that relai_read itself does not use either as a fallback.
  return Object.freeze({ binaryPath, serviceSha256, archiveSha256 });
}

// Do not use a controller flag or sidecar absence to choose the Rust route.
// The real installed binding table is only an activation hint; the canonical
// receipt, public dispatch and fail-closed negative below remain mandatory.
export function detectInstalledStage2Artifact({ packageRoot, archive, archiveSha256, readBindingEnabled = false,
  bindingEnabled = false }) {
  if (!readBindingEnabled && !bindingEnabled) return null;
  const canonical = path.join(packageRoot, 'bin', 'relai-native', 'linux-x64', 'relai-mcp');
  assert(fs.lstatSync(canonical, { throwIfNoEntry:false }),
    'an installed selector is enabled without shipping canonical relai-mcp');
  return assertInstalledStage2Artifact({ packageRoot, archive, archiveSha256 });
}

// Sample the test-owned host's live pinned descriptor, not a claimed path or
// digest in the diagnostic record. Capture the archived identity before spawn.
export function observeInstalledExecutableDescriptors(owners) {
  const pins = owners.map(({ binaryPath, sha256, kind }) => {
    assert(/^[a-f0-9]{64}$/.test(sha256));
    const stat = fs.lstatSync(binaryPath, { bigint:true });
    assert(stat.isFile() && (stat.mode & 0o111n) !== 0n && (stat.mode & 0o022n) === 0n);
    return { stat, sha256, kind };
  });
  return (line, pid) => {
    if (!Number.isSafeInteger(pid) || pid <= 0) return null;
    const match = /^\s*file: '(\/proc\/([0-9]+)\/fd\/[0-9]+)',?$/u.exec(line);
    if (!match || Number(match[2]) !== pid) return null;
    let fd;
    try {
      fd = fs.openSync(match[1], fs.constants.O_RDONLY | fs.constants.O_NONBLOCK);
      const info = fs.fstatSync(fd, { bigint:true });
      if (!info.isFile()) return 'unverified';
      const pin = pins.find(({stat}) => info.dev === stat.dev && info.ino === stat.ino
        && info.size === stat.size && info.mode === stat.mode);
      return pin && createHash('sha256').update(fs.readFileSync(fd)).digest('hex') === pin.sha256
        ? pin.kind : 'unverified';
    } catch { return 'unverified'; }
    finally { if (fd !== undefined) fs.closeSync(fd); }
  };
}

function assertInstalledStage2Dispatch(evidence, { transport, bindings, exactCount }) {
  const lines = Array.isArray(evidence) ? evidence : String(evidence).split(/\r?\n/);
  const frames = lines.filter(line => line.startsWith(STAGE2_DISPATCH_PREFIX)).map(line => {
    let value;
    try { value = JSON.parse(line.slice(STAGE2_DISPATCH_PREFIX.length)); } catch (error) {
      throw new Error('Stage-2 canonical process emitted malformed production dispatch evidence.', { cause:error });
    }
    const frame = value?.productionDispatch ?? value;
    assert(frame && typeof frame === 'object' && !Array.isArray(frame),
      'Stage-2 canonical process emitted an invalid production dispatch frame');
    return frame;
  });
  assert(frames.length > 0, 'Stage-2 canonical process emitted no private productionDispatch evidence');
  if (exactCount !== undefined) assert.equal(frames.length, exactCount,
    'Stage-2 request must emit exactly the expected number of private dispatch frames');
  const expectedBindings = (bindings ?? ['relai_read:default']).map(binding => typeof binding === 'string'
    ? { routedBinding:binding, handler:'rust' }
    : binding);
  const matches = (candidate, expected) => candidate.transport === transport
    && candidate.routedBinding === expected.routedBinding
    && candidate.method === (expected.method ?? 'tools/call')
    && (expected.handler === undefined || candidate.handler === expected.handler);
  const selected = frames.filter(frame => expectedBindings.some(expected => matches(frame,expected)));
  for (const expected of expectedBindings) {
    const frame = selected.find(candidate => matches(candidate,expected));
    assert(frame, `Stage-2 installed route emitted no ${transport} dispatch for ${expected.routedBinding}`);
    assert(typeof frame.correlation === 'string' && frame.correlation.length > 0 && frame.correlation.length <= 128
      && !/[\\/\0\r\n]/.test(frame.correlation),
      'Stage-2 productionDispatch must carry only an opaque private correlation value');
    assert.equal(frame.entrypoint, 'installed-production-default');
    assert.equal(frame.method, expected.method ?? 'tools/call');
    assert.equal(frame.transport, transport);
    assert.equal(frame.routedBinding, expected.routedBinding);
    assert.equal(frame.handler, expected.handler ?? 'rust');
    assert.equal(frame.usedLegacyFallback, false);
    assert.equal(frame.implementationCrate, 'relai-mcp');
    // Executable and release-archive hashes are independently measured by
    // assertInstalledStage2Artifact and assembled into the eventual receipt.
    // They must not be supplied by the child or copied from env/client data.
    assert(!Object.hasOwn(frame, 'serviceSha256') && !Object.hasOwn(frame, 'releaseArtifactSha256'),
      'private productionDispatch must not carry process/archive hashes');
  }
  return selected;
}

// Call only after the serialized public response has completed. The installed
// owner writes its one private frame synchronously after child close and before
// returning that response. Wait for pipe delivery, not an arbitrary quiet time.
// Correlations are opaque native request IDs; this is not an MCP-ID mapping.
export async function waitForInstalledStage2Dispatch(evidence, start, {
  transport, method = 'tools/call', label, correlations, routedBinding = 'relai_read:default'
}) {
  const deadline = Date.now() + 5_000;
  while (evidence.length < start + 1 && Date.now() < deadline) {
    await new Promise(resolve => setTimeout(resolve, 5));
  }
  const selected = assertInstalledStage2Dispatch(evidence.slice(start), {
    transport, exactCount:1, bindings:[{routedBinding, method}]
  });
  assert.equal(selected.length, 1, `${label} must match exactly one canonical ${routedBinding} dispatch`);
  if (correlations) {
    assert(!correlations.has(selected[0].correlation), `${label} reused another request's private correlation`);
    correlations.add(selected[0].correlation);
  }
  return selected;
}

export { localHttpFetch, reserveHttpTestPort, startHttpTestServer, stopHttpTestServer };
