import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import { spawn, spawnSync } from 'node:child_process';
import { once } from 'node:events';
import http from 'node:http';
import path from 'node:path';
import { createInterface } from 'node:readline';
import { makeInstalledPushLaunchWitness } from './installed-push-spawn-witness.mjs';
import { HTTP_SHUTDOWN_OWNER_STEPS, HTTP_SHUTDOWN_PROGRESS, HTTP_SHUTDOWN_RESOURCE_KINDS } from '../../src/http/close-server.js';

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

async function startHttpTestServer({ root, configPath, token, stateDir, env = {}, port: requestedPort = 0, onStderrLine, pushArtifact }) {
  const host = DEFAULT_HOST;
  const entry = path.join(root, 'bin', 'rel-ai-mcp-http.js');
  const witness = pushArtifact ? makeInstalledPushLaunchWitness(path.dirname(configPath),pushArtifact,'authenticated-http',entry) : null;
  const child = spawn(process.execPath, [
    entry,
    '--host', host,
    '--port', String(requestedPort),
    '--no-profile-write'
  ], {
    cwd: root,
    stdio: ['ignore', 'ignore', 'pipe'],
    env: {
      ...process.env,
      ...env,
      ...witness?.env,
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
    return { child, base, port, getStderr, ...(witness && {pushLaunches:witness.bind(child.pid)}) };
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

// A bounded, ordered prefix of the CLI's actual shutdown stages, not a
// success receipt. A forced listener close can finish after its timeout.
export function readInstalledHttpShutdownProgress(stderr) {
  if (typeof stderr !== 'string') return null;
  const tail = stderr.slice(-16_384);
  const firstBreak = tail.indexOf('\n');
  const lines = stderr.length <= tail.length ? tail : firstBreak < 0 ? '' : tail.slice(firstBreak + 1);
  const events = [...lines.matchAll(/^RELAI_HTTP_SHUTDOWN_PROGRESS=([a-z-]{1,24})\n/gm)].map(([,stage]) => stage);
  if (!events.length || events.length !== lines.split('RELAI_HTTP_SHUTDOWN_PROGRESS=').length - 1) return null;
  let next = 0, listenerFailed = false;
  for (const event of events) {
    if (event === 'listener-failed') {
      if (!next || next === HTTP_SHUTDOWN_PROGRESS.length || listenerFailed) return null;
      listenerFailed = true;
    } else if (HTTP_SHUTDOWN_PROGRESS[next++] !== event) return null;
  }
  return {stage:HTTP_SHUTDOWN_PROGRESS[next - 1],listenerFailed};
}

export function readInstalledHttpShutdownResources(stderr) {
  if (readInstalledHttpShutdownProgress(stderr)?.stage !== 'exit-ready') return null;
  const tail = stderr.slice(-16_384);
  if (tail.split('RELAI_HTTP_SHUTDOWN_REFS=').length !== 2) return null;
  const match = /^RELAI_HTTP_SHUTDOWN_PROGRESS=exit-ready\nRELAI_HTTP_SHUTDOWN_REFS=([a-z0-9:|]{1,128})\n/m.exec(tail);
  if (!match) return null;
  if (match[1] === 'none') return 'none';
  let previous = -1;
  for (const row of match[1].split('|')) {
    const [kind,count,...extra] = row.split(':');
    const index = HTTP_SHUTDOWN_RESOURCE_KINDS.indexOf(kind);
    if (index <= previous || extra.length || !['1','2','3plus'].includes(count)) return null;
    previous = index;
  }
  return match[1];
}

const childCloseState = (code, signal) => signal ? 'signal'
  : code === 0 ? 'zero' : Number.isInteger(code) ? 'nonzero' : 'pending';

// Use only the synthetic peer's normal signal, and keep exercise failures
// separate from drain failures. Neither exception contains safe log text.
export async function withHeadedHttpPeerDrain({child,getStderr}, exercise) {
  let fixture = 'discover', request = 'none', outcome = 'pass', proof;
  const noteRequest = params => {
    fixture = 'actions';
    const action = params?.arguments?.action;
    if (params?.name === 'relai_browser' && ['start','open_tab','tabs','close_tab','snapshot','navigate',
      'handoff','resume','screenshot','stop'].includes(action)) request = 'browser:' + action;
    else if (params?.name === 'relai_work' && action === 'begin') request = 'work:begin';
    else if (params?.name === 'relai_computer' && action === 'displays') request = 'computer:displays';
    else request = 'other';
  };
  try {
    proof = await exercise(noteRequest);
  } catch (error) {
    outcome = error instanceof assert.AssertionError ? 'assertion' : 'error';
  }

  let drain = 'early-exit', watchdogExit = 'none', watchdogClose = 'none', watchdogChrome;
  if (child.exitCode === null && child.signalCode === null) {
    const cancel = new AbortController();
    let closeState = 'pending';
    const closed = once(child, 'close', {signal:cancel.signal}).then(status => {
      closeState = childCloseState(...status);
      return status;
    }).catch(() => null);
    let watchdog = false;
    const timer = setTimeout(() => {
      watchdog = true;
      // Snapshot Node's process status separately from its aggregate stdio close.
      watchdogExit = childCloseState(child.exitCode,child.signalCode);
      watchdogClose = closeState;
      try {
        // Reuse the existing first Chrome identity/profile pin: only local
        // metadata reads, no await, no scan and no PID in logs.
        if (typeof proof?.watchdogChromePresent === 'function') {
          proof.watchdogChromePresent();
          watchdogChrome = 'pinned';
        }
      } catch { watchdogChrome = 'unconfirmed'; }
      finally { child.kill('SIGKILL'); }
    }, 10_000);
    try {
      if (!child.kill('SIGTERM')) drain = 'signal-not-sent';
      else {
        const status = await closed;
        drain = watchdog ? 'watchdog' : !status ? 'process-error' : status[1] ? 'signal'
          : status[0] === 0 ? 'normal' : 'nonzero';
      }
    } finally {
      clearTimeout(timer);
      cancel.abort();
    }
  }
  if (outcome !== 'pass' || drain !== 'normal') {
    const stderr = getStderr();
    const detail = readInstalledHttpShutdownFailure(stderr);
    const progress = readInstalledHttpShutdownProgress(stderr);
    const resources = readInstalledHttpShutdownResources(stderr);
    throw new Error('Headed HTTP peer proof failed: exercise=' + outcome + ' stage=' + fixture
      + ' lastRequest=' + request + ' drain=' + drain + ' watchdogExit=' + watchdogExit + ' watchdogClose=' + watchdogClose
      + (progress ? ' shutdownStage=' + progress.stage + ' listenerFailed=' + progress.listenerFailed : '')
      + (resources !== null ? ' exitReadyResources=' + resources : '')
      + (watchdogChrome ? ' watchdogChrome=' + watchdogChrome : '')
      + (detail ? ' http=' + detail.http
        + ' owner=' + detail.owner + ' steps=' + (detail.ownerSteps.join('|') || 'none') : ''));
  }
  return proof;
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
  const archiveServiceSha256 = createHash('sha256').update(packed.stdout).digest('hex');
  return Object.freeze({ binaryPath, serviceSha256:archiveServiceSha256, archiveSha256 });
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
  transport, method = 'tools/call', label, correlations, routedBinding = 'relai_read:default', composeFrames, batchFrames
}) {
  const deadline = Date.now() + 5_000;
  assert(!(composeFrames && batchFrames),'Only one outer coordinator is admitted.');
  if (batchFrames) assert.equal(routedBinding,'relai_computer:displays');
  const outerFrames = composeFrames || batchFrames;
  const coordinator = batchFrames ? 'relai_computer:batch' : 'relai_compose:default';
  const count = outerFrames ? 2 : 1;
  while (evidence.length < start + count && Date.now() < deadline) {
    await new Promise(resolve => setTimeout(resolve, 5));
  }
  const slice = evidence.slice(start);
  const selected = assertInstalledStage2Dispatch(slice, {
    transport, exactCount:count, bindings:[{routedBinding, method}, ...(outerFrames ? [coordinator] : [])]
  });
  if (outerFrames) {
    // Observe the exact pair, not a guessed order or two matching child frames.
    // Only the desktop supervisor gets PID join keys. The npm callers
    // independently require two pinned executable-descriptor launches.
    assert.equal(new Set(selected.map(row => row.correlation)).size,2);
    const index = selected.findIndex(row => row.routedBinding === coordinator);
    assert.notEqual(index,-1);
    if (batchFrames) assert.equal(index,1,'Displays must finish before its Batch coordinator.');
    const [outer] = selected.splice(index,1);
    if (correlations) {
      assert(!correlations.has(outer.correlation),'Coordinator reused an earlier private correlation');
      correlations.add(outer.correlation);
    }
    outerFrames.push(outer);
  }
  assert.equal(selected.length, 1, `${label} must match exactly one canonical ${routedBinding} dispatch`);
  if (correlations) {
    assert(!correlations.has(selected[0].correlation), `${label} reused another request's private correlation`);
    correlations.add(selected[0].correlation);
  }
  return selected;
}

// Bind the real Begin issuer to its own observed executable and dispatch
// before another call (including Status or Close) can contribute a frame.
export async function observeInstalledBegin({launches,stage2Frames,stage2Correlations},transport,dispatches,send) {
  const before = launches.length, start = stage2Frames.length;
  const reply = await send();
  const result = reply?.body?.result ?? reply?.result ?? reply;
  assert.equal(result?.isError,false,result?.structuredContent?.errorCode);
  const data = result.structuredContent;
  assert.equal(data?.ok,true);
  assert.match(data?.work_id ?? '',/^[a-f0-9-]{36}$/);
  assert.doesNotMatch(JSON.stringify(data),/"(?:epoch|seed|reuse|clearRevision|principalFingerprint|dispatchReceipt)":/);
  dispatches.push(...await waitForInstalledStage2Dispatch(stage2Frames,start,{
    transport,routedBinding:'relai_work:begin',label:transport+' Work Begin',correlations:stage2Correlations
  }));
  assert.deepEqual(launches.slice(before),['canonical']);
  return reply;
}

// A serialized plan check must consume its own Status frame before the next
// Search, Snapshot or Changes call starts its independent dispatch slice.
export async function readInstalledWorkStatus(call, work_id, peer, transport, statusSelected) {
  const {stage2Frames, stage2Correlations} = peer;
  const start = stage2Frames.length;
  const result = await call('relai_work',{action:'status',work_id,detail:'compact',maxResponseBytes:262144});
  if (statusSelected) {
    await waitForInstalledStage2Dispatch(stage2Frames,start,{
      transport, label:'observed Work Status', routedBinding:'relai_work:status', correlations:stage2Correlations
    });
  } else {
    assert.equal(stage2Frames.length,start,'unselected Work Status emitted a private dispatch');
  }
  return result;
}

// Exercise the ordinary Work lifecycle on both installed transports. Start
// projectless, then let the real writer bind and settle a single progress
// patch. Each mode is one public Context and never a public Snapshot.
async function assertInstalledWorkContext({
  artifact, project, request, deny, owners, frames, transport, correlations, workspace
}) {
  const params = args => ({name:'relai_work', arguments:args});
  const call = async (id,args) => {
    const reply = await request(id,params(args));
    assert.equal(reply.error,undefined);
    assert.equal(reply.result?.isError,false,reply.result?.structuredContent?.errorCode);
    assert.equal(reply.result?.structuredContent?.ok,true);
    return reply.result.structuredContent;
  };
  const step = {id:'observe',title:'Inspect project guidance',status:'pending'};
  const title = 'Installed Context fixture', summary = 'Retain the scoped handoff.';
  const began = await call(947,{action:'begin',mode:'normal',title,objective:'Inspect scoped context.',
    contextSummary:summary,steps:[step]});
  const {work_id} = began;
  assert.match(work_id,/^[a-f0-9-]{36}$/);
  assert.equal(began.workspace,undefined);
  const dispatches = [];
  const observe = async (id,args) => {
    const start = frames.length, before = owners.length;
    const body = await call(id,{action:'context',work_id,...args});
    assert.deepEqual([body.work_id,body.identity,body.title,body.status],[work_id,'work_session',title,'planning']);
    dispatches.push(...await waitForInstalledStage2Dispatch(frames,start,{
      transport,routedBinding:'relai_work:context',label:'Work Context '+id,correlations
    }));
    assert.deepEqual(owners.slice(before),['canonical']);
    for (const key of ['contextFacts','contextRequest','snapshotProgress','owner','epoch','principalFingerprint'])
      assert(!Object.hasOwn(body,key));
    return body;
  };
  const projectless = await observe(943,{bootstrap:'full'});
  assert.equal(projectless.workspace,undefined);
  assert.equal(projectless.bootstrap,undefined);
  const target = params({action:'context',work_id,workspace,bootstrap:'full'});
  const before = [owners.length,frames.length];
  await deny(target);
  assert.deepEqual([owners.length,frames.length],before);
  const nested = fs.mkdtempSync(path.join(project,'context-scope-'));
  const instructionPath = path.basename(nested);
  try {
    const file = path.join(nested,'AGENTS.md'), text = 'Scoped Context fixture guidance.';
    fs.writeFileSync(file,text,{mode:0o600,flag:'wx'});
    const compact = await observe(944,{workspace,instructionPath,bootstrap:'compact'});
    assert.deepEqual(compact.workspaceBinding,{alias:workspace});
    assert.equal(compact.bootstrap.mode,'compact');
    assert(compact.bootstrap.projectInstructions.content.includes(text));
    for (const key of ['root','manifestContents','files','skills']) assert(!Object.hasOwn(compact.bootstrap,key));
    const guidance = await observe(945,{instructionPath,bootstrap:'none'});
    assert.equal(guidance.workspace,workspace);
    assert.deepEqual(Object.keys(guidance.bootstrap),['projectInstructions']);
    assert(guidance.bootstrap.projectInstructions.content.includes(text));
    const full = await observe(946,{instructionPath,bootstrap:'full'});
    assert.equal(full.workspace,workspace);
    assert.equal(full.bootstrap.mode,'full');
    assert.equal(full.bootstrap.hostContextSummary,summary);
    assert(full.bootstrap.files.includes(instructionPath+'/AGENTS.md'));
    assert(full.bootstrap.projectInstructions.content.includes(text));
    assert(!Object.hasOwn(full.bootstrap,'root'));
    assert.deepEqual(full.bootstrap.recoveredTask.plan,{revision:1,steps:[step]});
    assert.equal(fs.readFileSync(file,'utf8'),text);
  } finally { fs.rmSync(nested,{recursive:true,force:true}); }
  const receipt = {exactArchive:true,serviceSha256:artifact.serviceSha256,releaseArtifactSha256:artifact.archiveSha256,
    canonicalProcess:true,projectless:true,firstBind:true,planPreserved:true,compact:true,guidanceOnly:true,
    full:true,foreignDenied:true,dispatches};
  return {receipt,async withheld() {
    assert(!fs.existsSync(artifact.binaryPath));
    const prior = [owners.length,frames.length];
    const denied = await request(950,target);
    assert.equal(denied.result?.isError,true);
    const data = denied.result.structuredContent;
    assert.equal(data.errorCode,'NATIVE_ACTION_UNAVAILABLE');
    for (const key of ['title','objective','activeRelatedWork','bootstrap']) assert(!Object.hasOwn(data,key));
    assert.deepEqual([owners.length,frames.length],prior);
    receipt.canonicalWithheld = true;
  }};
}

// Use a separate Work so an unknown Plan acknowledgement cannot be confused
// with the concurrently observed or cancelled Exec producer. A durable SQLite
// read below never writes, installs a fixture row or supplies the child proof.
async function assertInstalledWorkPlan({
  artifact, state, request, deny, owners, frames, transport, correlations, workspace
}) {
  const {DatabaseSync} = await import('node:sqlite');
  const params = args => ({name:'relai_work',arguments:{workspace,...args}});
  const body = async (id,call) => {
    const reply = await request(id,call);
    assert.equal(reply.error,undefined);
    assert.equal(reply.result?.isError,false,reply.result?.structuredContent?.errorCode);
    assert.equal(reply.result.structuredContent.ok,true);
    return reply.result.structuredContent;
  };
  const {work_id} = await body(940,params({action:'begin',mode:'normal',bootstrap:'none',
    title:'Installed Work Plan writer', objective:'Check one acknowledged replacement and an idempotent retry.',
    steps:[{id:'initial',title:'Observe original state',status:'pending'}]}));
  assert.match(work_id,/^[a-f0-9-]{36}$/);
  const deniedCancel = params({action:'cancel',work_id,reason:'Forbidden cancellation'});
  const denied = params({action:'plan',work_id,steps:[{title:'Not a published instruction',status:'pending'}]});
  const plan = {revision:2,steps:[
    {id:'step-1',title:'Inspect evidence',status:'completed'},
    {id:'verify',title:'Verify receipt',status:'in_progress',detail:'One writer'}
  ]};
  const dispatches = [];
  const commit = async (id,steps,message) => {
    const before = owners.length, start = frames.length;
    const result = await body(id,params({action:'plan',work_id,steps}));
    assert.deepEqual([result.work_id,result.workspace,result.plan,result.message],[work_id,workspace,plan,message]);
    dispatches.push(...await waitForInstalledStage2Dispatch(frames,start,{
      transport,routedBinding:'relai_work:plan',label:'Work Plan '+id,correlations
    }));
    assert.deepEqual(owners.slice(before),['canonical']);
  };
  await commit(941,[{title:'Inspect   evidence',status:'completed'},
    {...plan.steps[1],detail:' One\twriter '}],'Task plan updated with 2 steps.');
  const peer = [owners.length,frames.length];
  await deny(denied);
  await deny(deniedCancel);
  assert.deepEqual([owners.length,frames.length],peer);
  await commit(942,plan.steps,'Task plan is unchanged.');
  const verifyStored = () => {
    const db = new DatabaseSync(path.join(state,'durable-state.sqlite'),{readOnly:true,timeout:1000});
    try {
      const row = db.prepare('SELECT h.payload,h.updated_at_ms,s.updated_at_ms AS stamp,'
        + "(SELECT value FROM state_meta WHERE key='task_history_read_authority_v1:'||h.id) AS seal,"
        + "(SELECT value FROM state_meta WHERE key='task_history_read_pending_v1:'||h.id) AS pending "
        + 'FROM task_history h JOIN task_history_summaries s ON h.id=s.id WHERE h.id=?').get(work_id);
      assert(row);
      const task = JSON.parse(row.payload);
      assert.deepEqual([task.id,task.workspace,task.plan],[work_id,workspace,plan]);
      assert(['planning','running'].includes(task.status));
      assert(!task.endedAt && !task.cancelledAt && !task.cancellationRequestedAt);
      assert.equal(row.pending,null);
      assert.equal(row.stamp,row.updated_at_ms);
      assert.equal(row.seal,'v1:'+row.updated_at_ms+':'+createHash('sha256').update(row.payload).digest('hex'));
    } finally { db.close(); }
  };
  verifyStored();
  const receipt = {exactArchive:true, serviceSha256:artifact.serviceSha256, releaseArtifactSha256:artifact.archiveSha256,
    canonicalProcess:true, durableReplacement:true, retryUnchanged:true, foreignDenied:true, dispatches};
  return {receipt,async withheld() {
    assert(!fs.existsSync(artifact.binaryPath),'Plan owner must be withheld in the original service');
    const before = [owners.length,frames.length];
    const reply = await request(949,denied);
    assert.equal(reply.result?.isError,true);
    const data = reply.result.structuredContent;
    assert.equal(data.errorCode,'NATIVE_ACTION_UNAVAILABLE');
    assert(!data.task && !data.plan && !data.completionKnown);
    assert.deepEqual([owners.length,frames.length],before);
    verifyStored();
    receipt.canonicalWithheld = true;
    receipt.unchangedAfterLoss = true;
  }, async withheldCancel() {
    // Use this same live, planned Work rather than a terminal retry: no
    // unavailable Cancel may revoke its seal, alter the plan, or close it.
    assert(!fs.existsSync(artifact.binaryPath));
    const before = [owners.length,frames.length];
    const reply = await request(979,deniedCancel);
    assert.equal(reply.result?.isError,true);
    const data = reply.result.structuredContent;
    assert.equal(data.errorCode,'NATIVE_ACTION_UNAVAILABLE');
    for (const key of ['cancelledAt','terminalReason','processCleanup','duplicate']) assert(!Object.hasOwn(data,key));
    assert.deepEqual([owners.length,frames.length],before);
    verifyStored();
  }};
}

// A dedicated finite operation, separate from the synchronous Exec cancellation
// gate. Its one ordinary producer returns an operationId through the public
// transport's normal grace policy. No record or result is injected.
// Stop is a separate finite-operation control, not Work.cancel or
// Process.stop. Prove both selectors against real running Exec children,
// then use the same still-open Work for the duplicate and owner-loss checks.
async function assertInstalledWorkStop({
  artifact, project, request, deny, owners, frames, transport, correlations, workspace
}) {
  const params = args => ({name:'relai_work', arguments:args});
  const call = async (id,tool) => {
    const reply = await request(id,tool);
    assert.equal(reply.error,undefined);
    assert.equal(reply.result?.isError,false,reply.result?.structuredContent?.errorCode);
    assert.equal(reply.result?.structuredContent?.ok,true);
    return reply.result.structuredContent;
  };
  const {work_id} = await call(963,params({action:'begin',mode:'normal',workspace,bootstrap:'none',
    title:'Finite operation Stop',objective:'Control finite commands without closing the Work.'}));
  assert.match(work_id,/^[a-f0-9-]{36}$/);
  const target = params({action:'stop',work_id});
  const beforeDeny = [owners.length,frames.length];
  await deny(target);
  assert.deepEqual([owners.length,frames.length],beforeDeny);
  const dispatches = [], first = owners.length, prior = frames.length;
  const launches = start => owners.slice(start).filter(owner => owner !== 'git-observation');
  const stop = async (id,operationId,expected) => {
    const start = frames.length, before = owners.length;
    const input = operationId ? params({action:'stop',work_id,operationId,reason:'Stop only this finite producer.'}) : target;
    const body = await call(id,input);
    dispatches.push(...await waitForInstalledStage2Dispatch(frames,start,{
      transport,routedBinding:'relai_work:stop',label:'Work Stop '+id,correlations
    }));
    assert.deepEqual(launches(before),['canonical']);
    assert.deepEqual([body.work_id,body.operationId,body.stoppedOperationIds,body.stoppedOperationCount,body.duplicate],
      [work_id,operationId,transport === 'streamable-http' && !expected.length ? undefined : expected,
        expected.length,expected.length===0]);
    assert(['planning','running'].includes(body.status));
    assert.equal(body.message,expected.length ? 'Stop requested for 1 running operation.'
      : 'No matching running task operation needed to be stopped.');
    for (const key of ['owner','epoch','operation','stopReceipt','stopRequest','principalFingerprint','cancelled'])
      assert(!Object.hasOwn(body,key));
  };
  const wait = async (done, label) => {
    const deadline = Date.now()+5000;
    while (!done()) {
      assert(Date.now()<deadline,label);
      await new Promise(resolve => setTimeout(resolve,15));
    }
  };
  let last;
  for (const id of [960,961]) {
    const file = 'stop-drain-'+id+'.json', marker = path.join(project,file);
    const sample = [
      "const fs=require('node:fs');",
      "const file=" + JSON.stringify(file) + ";",
      "fs.writeFileSync(file+'.tmp',JSON.stringify([process.pid,process.ppid]),{mode:0o600,flag:'wx'});",
      "fs.renameSync(file+'.tmp',file);setTimeout(()=>{},8000);"
    ].join('');
    const before = owners.length;
    const live = await call(id+4,{name:'relai_exec',arguments:{workspace,work_id,
      executable:process.execPath,argv:['-e',sample]}});
    assert.equal(live.status,'running');
    assert.match(live.operationId,/^fallback_[A-Za-z0-9_-]{20,160}$/);
    assert.notEqual(live.operationId,last);
    last = live.operationId;
    await wait(() => fs.existsSync(marker),'the finite Stop producer did not publish its PID');
    const [guest,owner] = JSON.parse(fs.readFileSync(marker,'utf8'));
    for (const [pid,binary] of [[guest,process.execPath],[owner,artifact.binaryPath]]) {
      assert(Number.isSafeInteger(pid) && pid>1);
      const actual = fs.statSync('/proc/'+pid+'/exe',{bigint:true});
      const expected = fs.statSync(binary,{bigint:true});
      assert.deepEqual([actual.dev,actual.ino],[expected.dev,expected.ino]);
    }
    assert.equal(Number(/^PPid:\s+(\d+)$/m.exec(fs.readFileSync('/proc/'+guest+'/status','utf8'))?.[1]),owner);
    assert.deepEqual(launches(before),['canonical']);
    // No retry if the stop outcome is ambiguous. The bounded producer also
    // exits of its own accord, after this strict drain deadline.
    await stop(id,id === 960 ? last : undefined,[last]);
    await wait(() => !fs.existsSync('/proc/'+guest) && !fs.existsSync('/proc/'+owner),
      'stopped finite guest and owner were not reaped');
  }
  await stop(962,last,[]);
  assert.deepEqual(launches(first),Array(5).fill('canonical'));
  assert.equal(frames.length,prior+3);
  const receipt = {exactArchive:true,serviceSha256:artifact.serviceSha256,releaseArtifactSha256:artifact.archiveSha256,
    canonicalProcess:true,targeted:true,allFinite:true,duplicate:true,workOpen:true,guestAndOwnerReaped:true,
    foreignDenied:true,dispatches};
  return {receipt,async withheld() {
    assert(!fs.existsSync(artifact.binaryPath));
    const before = [owners.length,frames.length];
    const denied = await request(969,target);
    assert.equal(denied.result?.isError,true);
    const data = denied.result.structuredContent;
    assert.equal(data.errorCode,'NATIVE_ACTION_UNAVAILABLE');
    for (const key of ['operationId','stoppedOperationIds','stoppedOperationCount','duplicate']) assert(!Object.hasOwn(data,key));
    assert.deepEqual([owners.length,frames.length],before);
    receipt.canonicalWithheld = true;
  }};
}

export async function assertInstalledWorkResult({
  artifact, project, state, request, deny, owners, frames, transport, correlations, cancelDispatches,
  workspace = 'acceptance', observeLiveMutation
}) {
  const file = 'result-drain-observation.json', marker = path.join(project,file);
  const params = args => ({name:'relai_work',arguments:{workspace,...args}});
  const body = async (id,call) => {
    const reply = await request(id,call);
    assert.equal(reply.error,undefined);
    assert.equal(reply.result?.isError,false,reply.result?.structuredContent?.errorCode);
    assert.equal(reply.result.structuredContent.ok,true);
    return reply.result.structuredContent;
  };
  const {work_id} = await body(920,params({action:'begin',mode:'normal',bootstrap:'none',
    title:'Result observation',objective:'Observe a bounded operation without executing it twice.',
    steps:[{id:'finite',title:'Observe existing operation',status:'pending'}]}));
  assert.match(work_id,/^[a-f0-9-]{36}$/);
  const observed = owners.length, prior = frames.length;
  const sample = [
    "const fs=require('node:fs');",
    "const file=" + JSON.stringify(file) + ";",
    "fs.writeFileSync(file+'.tmp',JSON.stringify([process.pid,process.ppid]),{mode:0o600,flag:'wx'});",
    "fs.renameSync(file+'.tmp',file);setTimeout(()=>{},8000);"
  ].join('');
  const wait = async (check, message) => {
    const deadline = Date.now()+5000;
    while (!check()) {
      assert(Date.now()<deadline,message);
      await new Promise(resolve => setTimeout(resolve,15));
    }
  };
  const dispatches = [];
  const canonical = start => owners.slice(start).filter(owner => owner !== 'git-observation');
  let guest, owner, operationId, pending;
  const failures = [];
  const observe = async (id,call) => {
    const start = frames.length, before = owners.length;
    const value = await body(id,call);
    dispatches.push(...await waitForInstalledStage2Dispatch(frames,start,{
      transport,routedBinding:'relai_work:result',label:'Work Result ' + id,correlations
    }));
    assert.deepEqual(canonical(before),['canonical']);
    const row = value.backgroundOperation;
    assert.deepEqual([row.operationId,row.work_id,row.workspace,row.tool],[operationId,work_id,workspace,'relai_exec']);
    for (const name of ['noticeScope','signature','controller','executionKey']) assert(!Object.hasOwn(row,name));
    return row;
  };
  try {
    const live = await body(921,{name:'relai_exec',arguments:{workspace,work_id,
      executable:process.execPath,argv:['-e',sample]}});
    assert.equal(live.status,'running');
    operationId = live.operationId;
    assert.match(operationId,/^fallback_[A-Za-z0-9_-]{20,160}$/);
    await wait(() => fs.existsSync(marker),'the sole finite Result producer did not publish its PID');
    [guest,owner] = JSON.parse(fs.readFileSync(marker,'utf8'));
    for (const [pid,binary] of [[guest,process.execPath],[owner,artifact.binaryPath]]) {
      assert(Number.isSafeInteger(pid) && pid>1);
      const actual = fs.statSync('/proc/'+pid+'/exe',{bigint:true});
      const expected = fs.statSync(binary,{bigint:true});
      assert.deepEqual([actual.dev,actual.ino],[expected.dev,expected.ino]);
    }
    assert.equal(Number(/^PPid:\s+(\d+)$/m.exec(fs.readFileSync('/proc/'+guest+'/status','utf8'))?.[1]),owner);
    assert.deepEqual(canonical(observed),['canonical']);
    assert.equal(frames.length,prior);
    pending = await observe(922,params({action:'result',work_id,operationId,waitMs:50,maxResponseBytes:65536}));
    assert.equal(pending.status,'running');
    assert.equal(pending.resultAvailable,false);
    assert.equal(pending.result,undefined);
    assert(pending.pollAfterMs>0);
    await observeLiveMutation?.({workspace,workId:work_id,ownerPid:owner});
    assert(fs.existsSync('/proc/'+guest) && fs.existsSync('/proc/'+owner),
      'retrieval must not cancel or replace the live producer');
  } catch (error) { failures.push(error); }
  // Report the first failed assertion even if cancellation also fails. Still
  // check both PIDs after an error reply, rather than skipping the drain.
  try {
    const before = owners.length, start = frames.length;
    const cancelled = await body(923,params({action:'cancel',work_id,reason:'Finish the finite Result fixture'}));
    assert(['cancelling','cancelled'].includes(cancelled.status));
    assert.equal(cancelled.duplicate,false);
    cancelDispatches.push(...await waitForInstalledStage2Dispatch(frames,start,{
      transport,routedBinding:'relai_work:cancel',label:'Work Cancel fallback',correlations
    }));
    assert.deepEqual(canonical(before),['canonical']);
  } catch (error) { failures.push(error); }
  try {
    if (guest && owner) await wait(() => !fs.existsSync('/proc/'+guest) && !fs.existsSync('/proc/'+owner),
      'Result fixture producer and owner were not reaped');
  } catch (error) { failures.push(error); }
  if (failures.length === 1) throw failures[0];
  if (failures.length) throw new AggregateError(failures,'Result observation and cleanup failed');
  const target = params({action:'result',work_id,operationId,waitMs:5000,maxResponseBytes:65536});
  // Local stdio also carries the full tool surface and may drop inline
  // bodies at 64 KiB. Request its existing public cap only for this reply.
  const terminal = await observe(924,transport === 'stdio'
    ? params({...target.arguments,maxResponseBytes:524288}) : target);
  assert.equal(terminal.status,'cancelled');
  assert(terminal.revision > pending.revision);
  assert.equal(terminal.resultAvailable,true);
  assert.equal(terminal.result?.cancelled,true,'expected the complete cancelled result');
  assert.equal(terminal.result.terminationConfirmed,true);
  assert.equal(terminal.result.commandSucceeded,false);
  await deny(target);
  assert.deepEqual(canonical(observed),Array(4).fill('canonical'),
    'one producer plus two exact Result calls and one Work Cancel');
  assert.equal(frames.length,prior+3,'no other successful effect may cover a Result observation');
  const receipt = {
    exactArchive:true,serviceSha256:artifact.serviceSha256,releaseArtifactSha256:artifact.archiveSha256,
    canonicalProcess:true,singleProducer:true,pendingWait:true,cancelledResult:true,guestAndOwnerReaped:true,
    foreignDenied:true,dispatches
  };
  // Reuse the real producer after its owner is gone. Status is a distinct
  // installed binding: a successful Result frame cannot cover this call.
  const statusFrames = [];
  const checkStatus = async (id,call) => {
    const start = frames.length, before = owners.length;
    const value = await body(id,call);
    statusFrames.push(...await waitForInstalledStage2Dispatch(frames,start,{
      transport,routedBinding:'relai_work:status',label:'Work Status '+id,correlations
    }));
    assert.deepEqual(canonical(before),['canonical']);
    return value;
  };
  const statusTarget = params({action:'status',work_id,operationId,detail:'compact',
    maxResponseBytes:transport === 'stdio' ? 524288 : 65536,operationLimit:1,includeResult:false});
  const first = await checkStatus(930,statusTarget);
  const entry = first.backgroundOperation;
  assert.deepEqual([entry.operationId,entry.work_id,entry.workspace,entry.status,entry.revision],
    [operationId,work_id,workspace,'cancelled',terminal.revision]);
  assert.equal(entry.resultSummary.terminationConfirmed,true);
  assert.equal(entry.result,undefined);
  assert.equal(first.backgroundOperations.length,1);
  const [item] = first.backgroundOperations;
  assert.equal(item.operationId,operationId);
  assert.equal(item.result,undefined);
  assert(first.operationCursor && first.operationCursor === item.cursor);
  const next = await checkStatus(931,params({...statusTarget.arguments,
    operationCursor:first.operationCursor,includeResult:true}));
  assert.deepEqual(next.backgroundOperations ?? [],[]);
  assert(!next.operationsHasMore && !next.operationCursor);
  assert.equal(next.backgroundOperation.operationId,operationId);
  assert.equal(next.backgroundOperation.revision,terminal.revision);
  assert.equal(next.backgroundOperation.result.cancelled,true);
  assert.equal(next.backgroundOperation.result.terminationConfirmed,true);
  for (const row of [entry,item,next.backgroundOperation]) {
    for (const key of ['noticeScope','signature','controller','executionKey']) assert(!Object.hasOwn(row,key));
  }
  const taskless = await checkStatus(932,{name:'relai_work',arguments:{
    action:'status',detail:'full',maxResponseBytes:524288}});
  assert(taskless.workspaceAliases.includes(workspace));
  assert(!taskless.work_id && !taskless.task && !taskless.backgroundOperation && !taskless.backgroundOperations);
  await deny(statusTarget);
  assert.equal(frames.length,prior+6);
  assert.deepEqual(canonical(observed),Array(7).fill('canonical'));
  const statusReceipt = {
    exactArchive:true,serviceSha256:artifact.serviceSha256,releaseArtifactSha256:artifact.archiveSha256,
    canonicalProcess:true,sameProducer:true,bodylessPage:true,cursorConsumed:true,tasklessFull:true,
    foreignDenied:true,dispatches:statusFrames
  };
  const plan = await assertInstalledWorkPlan({
    artifact,state,request,deny,owners,frames,transport,correlations,workspace
  });
  const context = await assertInstalledWorkContext({
    artifact,project,request,deny,owners,frames,transport,correlations,workspace
  });
  const stop = await assertInstalledWorkStop({
    artifact,project,request,deny,owners,frames,transport,correlations,workspace
  });
  assert.equal(cancelDispatches.length,3);
  const cancelReceipt = {exactArchive:true,serviceSha256:artifact.serviceSha256,releaseArtifactSha256:artifact.archiveSha256,
    canonicalProcess:true,directExec:true,fallbackExec:true,terminalDuplicate:true,foreignDenied:true,
    dispatches:cancelDispatches};
  return {receipt,statusReceipt,planReceipt:plan.receipt,contextReceipt:context.receipt,stopReceipt:stop.receipt,
    cancelReceipt,async withheld() {
    assert(!fs.existsSync(artifact.binaryPath),'Result owner must be withheld in the same installed service');
    const before = [owners.length,frames.length];
    const reply = await request(929,target);
    assert.equal(reply.result?.isError,true);
    const data = reply.result.structuredContent;
    assert.equal(data.errorCode,'NATIVE_ACTION_UNAVAILABLE');
    assert(!data.backgroundOperation && !data.backgroundOperations);
    assert.deepEqual([owners.length,frames.length],before);
    receipt.canonicalWithheld = true;
    const denied = await request(939,statusTarget);
    assert.equal(denied.result?.isError,true);
    const deniedStatus = denied.result.structuredContent;
    assert.equal(deniedStatus.errorCode,'NATIVE_ACTION_UNAVAILABLE');
    assert(!deniedStatus.task && !deniedStatus.backgroundOperation && !deniedStatus.backgroundOperations);
    assert.deepEqual([owners.length,frames.length],before);
    statusReceipt.canonicalWithheld = true;
    await plan.withheld();
    await context.withheld();
    await stop.withheld();
    await plan.withheldCancel();
    cancelReceipt.canonicalWithheld = true;
    cancelReceipt.unchangedAfterLoss = true;
  }};
}

// Stop an actual finite command through the same public Work owner. The
// interrupted Exec has no successful final frame; verify the live guest's
// parent directly and check the Work writer after both requests unwind.
export async function assertInstalledExecCancellation({
  artifact, project, state, request, owners, frames, transport, correlations, cancelDispatches, workspace = 'acceptance'
}) {
  const { DatabaseSync } = await import('node:sqlite');
  const file = 'exec-drain-observation.json', marker = path.join(project,file);
  const call = (id,name,args) => request(id,{name,arguments:args});
  const work = async (id, args) => {
    const reply = await call(id,'relai_work',{workspace,...args});
    assert.equal(reply.error,undefined);
    assert.equal(reply.result?.isError,false,reply.result?.structuredContent?.errorCode);
    assert.equal(reply.result.structuredContent.ok,true);
    return reply.result.structuredContent;
  };
  const {work_id} = await work(911,{action:'begin',mode:'normal',bootstrap:'none',
    title:'Finite Exec cancellation',objective:'Observe the installed command and cancellation.',
    steps:[{id:'finite',title:'Stop one finite command',status:'pending'}]});
  assert.match(work_id,/^[a-f0-9-]{36}$/);
  const observed = owners.length, prior = frames.length;
  const sample = [
    "const fs=require('node:fs');",
    "const file=" + JSON.stringify(file) + ";",
    "fs.writeFileSync(file+'.tmp',JSON.stringify([process.pid,process.ppid]),{mode:0o600,flag:'wx'});",
    "fs.renameSync(file+'.tmp',file);setTimeout(()=>{},8000);"
  ].join('');
  const running = call(912,'relai_exec',{workspace,work_id,executable:process.execPath,argv:['-e',sample],timeoutMs:11000});
  // Observe an early transport failure even if the PID marker never appears.
  void running.catch(() => {});
  const wait = async (check, message) => {
    const deadline = Date.now()+5000;
    while (!check()) {
      assert(Date.now()<deadline,message);
      await new Promise(resolve => setTimeout(resolve,15));
    }
  };
  let guest, owner, cancelled, command;
  try {
    await wait(() => fs.existsSync(marker),'the finite Exec did not publish its own PID');
    [guest,owner] = JSON.parse(fs.readFileSync(marker,'utf8'));
    for (const [pid,binary] of [[guest,process.execPath],[owner,artifact.binaryPath]]) {
      assert(Number.isSafeInteger(pid) && pid>1);
      const actual = fs.statSync('/proc/'+pid+'/exe',{bigint:true});
      const expected = fs.statSync(binary,{bigint:true});
      assert.deepEqual([actual.dev,actual.ino],[expected.dev,expected.ino]);
    }
    assert.equal(Number(/^PPid:\s+(\d+)$/m.exec(fs.readFileSync('/proc/'+guest+'/status','utf8'))?.[1]),owner);
    assert.deepEqual(owners.slice(observed).filter(owner => owner !== 'git-observation'),['canonical']);
    assert.equal(frames.length,prior);
    [cancelled,command] = await Promise.all([work(913,{action:'cancel',work_id,reason:'Finish the finite fixture'}),running]);
  } finally {
    // Never leave an outstanding caller or let a probe failure mask its EOF.
    await running.catch(() => {});
  }
  cancelDispatches.push(...await waitForInstalledStage2Dispatch(frames,prior,{
    transport,routedBinding:'relai_work:cancel',label:'Work Cancel direct',correlations
  }));
  assert.equal(cancelled.duplicate,false);
  assert.equal(cancelled.work_id,work_id);
  assert(['cancelling','cancelled'].includes(cancelled.status));
  assert.equal(command.error,undefined);
  assert.equal(command.result?.isError,false);
  const effect = command.result.structuredContent;
  assert.deepEqual([effect.executed,effect.cancelled,effect.timedOut,effect.terminationConfirmed,effect.commandSucceeded],
    [true,true,false,true,false]);
  await wait(() => !fs.existsSync('/proc/'+guest) && !fs.existsSync('/proc/'+owner),
    'cancelled Exec guest and owner must both be reaped');
  let original;
  const db = new DatabaseSync(path.join(state,'durable-state.sqlite'),{readOnly:true,timeout:1000});
  try {
    const query = db.prepare('SELECT h.payload,h.updated_at_ms,s.updated_at_ms AS stamp,'
      + "(SELECT value FROM state_meta WHERE key='task_history_read_authority_v1:'||h.id) AS seal,"
      + "(SELECT value FROM state_meta WHERE key='task_history_read_pending_v1:'||h.id) AS pending,"
      + 'EXISTS(SELECT 1 FROM work_read_handoff_leases_v1 WHERE work_id=h.id) AS leased '
      + 'FROM task_history h JOIN task_history_summaries s ON s.id=h.id WHERE h.id=?');
    await wait(() => {
      const row=query.get(work_id);
      if (!row || row.pending !== null || row.leased !== 0) return false;
      const task = JSON.parse(row.payload);
      // The live controller publishes milliseconds first. The existing
      // deferred commit audit can seal its ISO stamp shortly afterwards.
      // Compare the retry against that exact issuer, never a time window.
      if (task.status !== 'cancelled' || !task.events?.some(event =>
        event.eventType==='task.cancellation.committed' && event.taskId===work_id
        && event.tool==='work.cancel' && event.action==='cancel' && event.ok===true)) return false;
      original = task;
      assert.deepEqual([task.id,task.workspace,task.activeCalls,task.endReason],
        [work_id,workspace,0,'explicit_cancellation']);
      assert.equal(row.stamp,row.updated_at_ms);
      assert.equal(row.seal,'v1:'+row.updated_at_ms+':'+createHash('sha256').update(row.payload).digest('hex'));
      return true;
    },'the original Work writer did not durably commit cancellation and release its reservation');
  } finally { db.close(); }
  const rejected = await call(914,'relai_exec',{workspace,work_id,executable:'/usr/bin/true'});
  assert.equal(rejected.result?.isError,true);
  assert.equal(rejected.result?.structuredContent?.errorCode,'INVALID_TASK_STATE');
  // The marker is a real workspace mutation. The existing host takes Git
  // status observations around it, but must never launch the guest itself.
  assert.deepEqual(owners.slice(observed).filter(owner => owner !== 'git-observation'),['canonical','canonical'],
    'only the producer and Work Cancel, not a denied replay');
  assert.equal(frames.length,prior+1,'interrupted Exec and denied replay cannot emit a successful receipt');
  const before = owners.length, start = frames.length;
  const duplicate = await work(970,{action:'cancel',work_id,reason:'This retry cannot replace prior terminal facts.'});
  assert.deepEqual([duplicate.status,duplicate.duplicate,duplicate.work_id],['cancelled',true,work_id]);
  const after = new DatabaseSync(path.join(state,'durable-state.sqlite'),{readOnly:true,timeout:1000});
  try {
    const {payload}=after.prepare('SELECT payload FROM task_history WHERE id=?').get(work_id);
    const saved=JSON.parse(payload);
    for (const key of ['endedAt','cancelledAt','endReason','terminalReason']) {
      assert(original[key]);
      assert.equal(duplicate[key],original[key]);
      assert.equal(saved[key],original[key]);
    }
    assert.deepEqual(saved.plan,original.plan);
    assert.equal(saved.durationMs,original.durationMs);
  } finally { after.close(); }
  for (const key of ['processCleanup','epoch','owner','stopRequest','stopReceipt']) assert(!Object.hasOwn(duplicate,key));
  cancelDispatches.push(...await waitForInstalledStage2Dispatch(frames,start,{
    transport,routedBinding:'relai_work:cancel',label:'Work Cancel terminal duplicate',correlations
  }));
  assert.deepEqual(owners.slice(before),['canonical']);
  return {guestAndOwnerReaped:true,terminalWorkSealed:true,writerReleased:true,replayDenied:true};
}

// Exercise exactly the same command as the positive spill call. When Read
// is selected this runs inside its existing same-process owner-loss window.
export async function assertInstalledExecUnavailable({ artifact, alreadyWithheld, request, counts }) {
  const before = counts();
  const file = artifact.binaryPath, temporary = file + '.exec-withheld-' + process.pid;
  if (!alreadyWithheld) {
    assert(!fs.existsSync(temporary));
    assert.equal(createHash('sha256').update(fs.readFileSync(file)).digest('hex'), artifact.serviceSha256);
    fs.renameSync(file, temporary);
  }
  try {
    assert(!fs.existsSync(file));
    const reply = await request();
    assert.equal(reply.error, undefined);
    assert.equal(reply.result?.isError, true);
    const data = reply.result?.structuredContent;
    assert.deepEqual([data?.ok,data?.executed,data?.retryable,data?.errorCode],
      [false,false,false,'NATIVE_ACTION_OWNER_UNAVAILABLE']);
    assert(!data.stdout && !data.stdoutOutputRef);
    assert.deepEqual(counts(),before,'missing Exec owner must not launch or report a fallback');
  } finally {
    if (!alreadyWithheld) {
      fs.renameSync(temporary,file);
      assert.equal(createHash('sha256').update(fs.readFileSync(file)).digest('hex'), artifact.serviceSha256);
    }
  }
}

function readInstalledHttpShutdownFailure(stderr) {
  if (typeof stderr !== 'string') return null;
  const tail = stderr.slice(-16_384);
  const firstBreak = tail.indexOf('\n');
  const lines = stderr.length <= tail.length ? tail : firstBreak < 0 ? '' : tail.slice(firstBreak + 1);
  // A complete exact line is required. Duplicate or malformed markers must
  // not make a private stderr buffer look like a confirmed diagnosis.
  if (lines.split('RELAI_HTTP_SHUTDOWN_FAILURE=').length !== 2) return null;
  const match = /^RELAI_HTTP_SHUTDOWN_FAILURE=http:(closed|timeout|close-error),owner:(confirmed|unconfirmed|missing),ownerSteps:([a-zA-Z|]{1,320})\n/m.exec(lines);
  if (!match) return null;
  const [,http,owner,steps] = match;
  if (http === 'closed' && owner !== 'unconfirmed') return null;
  const ownerSteps = steps === 'none' ? [] : steps.split('|');
  if ((owner === 'unconfirmed') !== (ownerSteps.length > 0)
    || ownerSteps.join('|') !== HTTP_SHUTDOWN_OWNER_STEPS.filter(step => ownerSteps.includes(step)).join('|')) return null;
  return {http,owner,ownerSteps};
}

export { localHttpFetch, readInstalledHttpShutdownFailure, reserveHttpTestPort, startHttpTestServer, stopHttpTestServer };
