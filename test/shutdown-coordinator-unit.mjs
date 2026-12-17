import assert from 'node:assert/strict';

import { createShutdownCoordinator } from '../electron/shutdown-coordinator.js';
import { classifyHttpShutdownOwnerSteps, closeHttpServer, HTTP_SHUTDOWN_OWNER_STEPS } from '../src/http/close-server.js';

assert.deepEqual(classifyHttpShutdownOwnerSteps(undefined),[]);
assert.deepEqual(classifyHttpShutdownOwnerSteps({clean:true,errors:[{step:'httpRequest'}]}),[]);
assert.deepEqual(classifyHttpShutdownOwnerSteps({clean:false}),['other']);
assert.deepEqual(classifyHttpShutdownOwnerSteps({clean:false,errors:[{step:'httpShutdown',error:'private route'}]}),
  ['httpShutdown']);
assert.deepEqual(classifyHttpShutdownOwnerSteps({clean:false,errors:[
  {step:'taskHistory',error:'private Work'},
  {step:'httpRequest',error:'private request'},
  {step:'taskHistory',error:'private path'},
  {step:'private data from an unknown step'},
],managedProcesses:{complete:false,unresolved:2,orphaned:1},repositoryIntelligence:{closed:false}}),
  ['httpRequest','managedProcesses','repositoryIntelligence','taskHistory','other']);
for (const managedProcesses of [{complete:false}, {complete:true,unresolved:1}, {complete:true,orphaned:1}]) {
  assert.deepEqual(classifyHttpShutdownOwnerSteps({clean:false,managedProcesses}),['managedProcesses']);
}
assert(HTTP_SHUTDOWN_OWNER_STEPS.join('|').length <= 320, 'all safe steps must fit in the observer receipt');

const calls = [];
const coordinator = createShutdownCoordinator({
  stopUpdater: () => calls.push('updater'),
  stopActivity: () => calls.push('activity'),
  closeWindows: () => calls.push('windows'),
  stopService: async () => {
    calls.push('service');
    return { cleanup: { clean: true } };
  },
  shutdownTelemetry: async () => calls.push('telemetry'),
  removeRuntimeMarker: () => calls.push('marker'),
  markCleanShutdown: () => calls.push('clean'),
  flushLogs: async () => calls.push('logs')
});

const first = coordinator.prepare('quit');
const duplicate = coordinator.prepare('duplicate');
assert.equal(first, duplicate, 'shutdown preparation must be idempotent');
const result = await first;
assert.equal(result.clean, true);
assert.equal(coordinator.isPrepared(), true);
assert.deepEqual(calls, ['updater', 'activity', 'windows', 'service', 'telemetry', 'marker', 'clean', 'logs']);

coordinator.reset();
assert.equal(coordinator.isPrepared(), false, 'a reset coordinator must allow a fresh shutdown preparation after a failed update');
const retried = await coordinator.prepare('update-retry');
assert.equal(retried.clean, true);
assert.equal(coordinator.isPrepared(), true);

const failureCalls = [];
const failed = createShutdownCoordinator({
  stopService: async () => ({ cleanup: { clean: false } }),
  removeRuntimeMarker: () => failureCalls.push('marker'),
  markCleanShutdown: () => failureCalls.push('clean')
});
const failedResult = await failed.prepare('quit');
assert.equal(failedResult.clean, false);
assert.deepEqual(failureCalls, ['marker'], 'uncertain cleanup must preserve the unclean-shutdown marker');

const lifecycleMarkerFailure = createShutdownCoordinator({
  stopService: async () => ({ cleanup: { clean: true } }),
  markCleanShutdown: () => { throw new Error('marker write failed'); }
});
const lifecycleMarkerResult = await lifecycleMarkerFailure.prepare('quit');
assert.equal(lifecycleMarkerResult.ok, false);
assert.equal(lifecycleMarkerResult.clean, false, 'a failed clean-shutdown marker must not be reported as a clean exit');
assert.equal(lifecycleMarkerResult.errors[0]?.step, 'lifecycle marker');

const forcedClose = deferred();
const closing = closeHttpServer({
  close() {},
  closeIdleConnections() {},
  closeAllConnections() { forcedClose.resolve(); },
  waitForShutdown() { throw new Error('network close must not wait on runtime cleanup'); }
}, { timeoutMs: 5 });
await forcedClose.promise;
const forcedResult = await closing;
assert.equal(forcedResult.closed, false, 'a forced network close must report that graceful server close was not confirmed');
assert.equal(forcedResult.forced, true);
assert.match(forcedResult.error, /did not close within/i);

const hungService = deferred();
const boundedShutdown = createShutdownCoordinator({
  stopService: () => hungService.promise,
  serviceTimeoutMs: 10,
  stepTimeoutMs: 10,
  flushTimeoutMs: 10
});
const boundedStartedAt = Date.now();
const boundedResult = await boundedShutdown.prepare('timeout-regression');
assert.ok(Date.now() - boundedStartedAt < 500, 'shutdown preparation must have a terminal deadline even when service cleanup never settles');
assert.equal(boundedResult.clean, false);
assert.equal(boundedResult.errors[0]?.step, 'service');
assert.match(boundedResult.errors[0]?.message || '', /did not finish within/i);


{
  const updaterStopped = deferred();
  const updaterStarted = deferred();
  const sequence = [];
  const guarded = createShutdownCoordinator({
    stopUpdater: async () => { updaterStarted.resolve(); await updaterStopped.promise; sequence.push('updater'); },
    stopService: async () => { sequence.push('service'); return { cleanup: { clean: true } }; }
  });
  const stopping = guarded.prepare('logout-clear');
  await updaterStarted.promise;
  assert.deepEqual(sequence, [], 'shutdown must not pass the updater write barrier early');
  updaterStopped.resolve();
  assert.equal((await stopping).clean, true);
  assert.deepEqual(sequence, ['updater', 'service']);
  const rejected = createShutdownCoordinator({ stopUpdater: async () => { throw new Error('cache write did not settle'); } });
  assert.equal((await rejected.prepare('logout-clear')).clean, false, 'failed updater quiescence must block destructive cleanup');
}

function deferred() {
  let resolve;
  const promise = new Promise(done => { resolve = done; });
  return { promise, resolve };
}

// Exercise the real Node HTTP listener with one admitted asynchronous handler.
// A lost response/socket does not join that handler's final Work publication.
{
  const { registerHooks } = await import('node:module');
  const { once } = await import('node:events');
  const http = await import('node:http');
  const fs = await import('node:fs');
  const os = await import('node:os');
  const path = await import('node:path');
  const moduleUrl = new URL('../src/httpServer.ts?admission-drain', import.meta.url).href;
  const prefix = 'const f = () => globalThis.__relaiHttpDrain;\n';
  const modules = {
    './connectionProfile.js': 'export const readLaunchEnv = () => ({}); export const readConnectionProfile = () => ({}); export const buildConnectionSummary = () => ({});',
    './config.js': 'export const ensureConfig = () => {}; export const getConfigPath = () => "unused";',
    './core/runtime.ts': `export const createRelaiCoreRuntime = options => {
      f().ownsProcessBrowserSessions = options.ownsProcessBrowserSessions;
      return {
        start:() => ({config:f().config}), shutdown:async () => {f().events.push('runtime-flush');return {clean:true,errors:[]};}
      };
    };`,
    './http/routes.ts': `export const createHttpApp = () => ({fetch:async () => {
      const fixture = f(); fixture.entered.resolve(); await fixture.settle.promise;
      fixture.events.push('handler-settled'); return new Response(null, {status:204});
    }}); export const prewarmHttpRoutes = async () => {};
    export const shutdownHttpRoutes = async () => {f().events.push('transport-close');};`,
    './mcp/toolManifest.js': 'export const buildToolManifest = () => ({});',
    './mcp/connectionManager.js': 'export const mcpConnectionManager = {configure(){},markReady(){},markFailed(){},shutdown:async()=>{}};',
    './mcp/context.js': 'export const SERVER_INSTANCE_ID = "fixture";'
  };
  const hooks = registerHooks({ resolve(specifier, context, next) {
    return context.parentURL === moduleUrl && Object.hasOwn(modules, specifier)
      ? { url: 'data:text/javascript,' + encodeURIComponent(prefix + modules[specifier]), shortCircuit: true }
      : next(specifier, context);
  } });
  const stateDir = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-http-key-publication-'));
  const savedKey = process.env.REL_AI_REQUEST_STATE_KEY;
  delete process.env.REL_AI_REQUEST_STATE_KEY;
  const fixture = { entered: Promise.withResolvers(), settle: Promise.withResolvers(), events: [], config:{stateDir} };
  globalThis.__relaiHttpDrain = fixture;
  let server, request;
  try {
    const { startHttpServer } = await import(moduleUrl);
    server = startHttpServer({ port:0, host:'127.0.0.1', token:'synthetic-fixture-token', exitOnError:false });
    assert.equal(fixture.ownsProcessBrowserSessions,false,'embedded HTTP must not acquire process-wide Browser shutdown');
    await once(server, 'listening');
    let drained = false;
    const stopping = server.waitForShutdown();
    void stopping.then(() => { drained = true; });
    request = http.request({ host:'127.0.0.1', port:server.address().port, path:'/mcp', method:'POST' });
    request.on('error', () => {});
    request.end();
    await fixture.entered.promise;
    assert.equal(drained, false, 'an open server cannot supply a resolved clean receipt');
    const closed = once(server, 'close');
    server.close();
    server.closeAllConnections();
    request.destroy();
    await closed;
    await new Promise(resolve => setImmediate(resolve));
    assert.deepEqual(fixture.events, [], 'socket close must not race ahead of admitted Work');
    assert.equal(drained, false);
    fixture.settle.resolve();
    assert.equal((await stopping).clean, true);
    assert.deepEqual(fixture.events, ['handler-settled', 'transport-close', 'runtime-flush']);

    const keyFile = path.join(stateDir, 'request-state.key'), stage = path.join(stateDir, 'publisher-stage');
    const generations = path.join(stateDir, 'connection-generations.json');
    const before = fs.readFileSync(generations);
    fs.linkSync(keyFile, stage);
    const later = { port:0, host:'127.0.0.1', token:'different-synthetic-token', exitOnError:false };
    server = startHttpServer(later);
    assert.equal(server.listening, false, 'do not bind before the contended signing key is confirmed');
    const earlyClose = closeHttpServer(server);
    fs.unlinkSync(stage);
    assert.deepEqual(await earlyClose, { closed:true, forced:false },
      'parent-control shutdown must recognize its own not-yet-bound server');
    assert.equal((await server.waitForShutdown()).clean, true);
    assert.equal(server.address(), null, 'closing during publication must not reopen a listening socket');
    assert.deepEqual(fs.readFileSync(generations), before, 'cancelled start must not advance connection generations');

    fs.linkSync(keyFile, stage);
    server = startHttpServer(later);
    const lateListen = once(server, 'listening');
    setImmediate(() => fs.unlinkSync(stage));
    await lateListen;
    assert.equal(server.listening, true);
    assert.equal(JSON.parse(fs.readFileSync(generations)).credentialGeneration, 2);
    assert.deepEqual(await closeHttpServer(server), { closed:true, forced:false });
    assert.equal((await server.waitForShutdown()).clean, true);
    assert.equal((await closeHttpServer(server)).closed, false,
      'never mask a real NOT_RUNNING after the listener was started');

    fs.linkSync(keyFile, stage);
    server = startHttpServer(later);
    const [error] = await once(server, 'error');
    assert.match(error.message, /Request state key is unavailable/);
    assert.equal((await server.waitForShutdown()).clean, true);
    assert.equal(server.address(), null, 'a persistently linked signing key never opens a listener');
  } finally {
    fixture.settle.resolve();
    request?.destroy();
    if (server?.listening) server.close();
    if (server) await server.waitForShutdown();
    hooks.deregister();
    delete globalThis.__relaiHttpDrain;
    if (savedKey === undefined) delete process.env.REL_AI_REQUEST_STATE_KEY;
    else process.env.REL_AI_REQUEST_STATE_KEY = savedKey;
    fs.rmSync(stateDir, { recursive:true, force:true });
  }
}

// The real standalone launcher accepts owned Browser work even on an isolated
// ephemeral port. Only the lower browser driver is synthetic: it owns one
// real child that keeps its stdin referenced until the existing close path.
if (process.platform !== 'win32') {
  const { randomBytes } = await import('node:crypto');
  const fs = await import('node:fs');
  const os = await import('node:os');
  const path = await import('node:path');
  const { fileURLToPath, pathToFileURL } = await import('node:url');
  const { createHttpMcpSession } = await import('./helpers/http-mcp.mjs');
  const { startHttpTestServer, withHeadedHttpPeerDrain } = await import('./helpers/http-test-server.mjs');
  const directory = fs.mkdtempSync(path.join(os.tmpdir(),'relai-cli-browser-drain-'));
  try {
    const home = path.join(directory,'home'), state = path.join(directory,'state'), project = path.join(directory,'project');
    const configPath = path.join(directory,'config.json'), preload = path.join(directory,'owned-browser.mjs');
    for (const member of [home,state,project]) fs.mkdirSync(member,{mode:0o700});
    fs.writeFileSync(configPath,JSON.stringify({version:7,stateDir:state,
      telemetry:{usageReportingEnabled:false,diagnosticsEnabled:false,endpoint:''},
      workspaces:{fixture:{path:project,commands:{},testCommands:{}}}}),{mode:0o600});
    const driver = `
      import assert from 'node:assert/strict';
      import { spawn } from 'node:child_process';
      import { once } from 'node:events';
      export async function launchLocalBrowserDriver() {
        const owner = spawn(process.execPath, ['-e', 'process.stdin.resume()'], {
          env:{},stdio:['pipe','ignore','ignore']
        });
        const closed = once(owner,'close');
        await once(owner,'spawn');
        process.stderr.write('RELAI_TEST_BROWSER_OWNER_STARTED\\n');
        return {
          browserProduct:'Inert owned browser driver',
          createPage:async () => ({
            navigate:async url => ({url,title:'Owned inert page',statusCode:200}),
            onClosed(){},onCrashed(){}
          }),
          onDisconnected(){},
          async close() {
            owner.stdin.end();
            assert.deepEqual(await closed,[0,null]);
            process.stderr.write('RELAI_TEST_BROWSER_OWNER_DRAINED\\n');
          }
        };
      }
    `;
    const browserDriverUrl = new URL('../src/browser/browserDriver.ts',import.meta.url).href;
    fs.writeFileSync(preload,`
      import { registerHooks } from 'node:module';
      registerHooks({resolve(specifier,context,next) {
        if (context.parentURL === ${JSON.stringify(browserDriverUrl)} && specifier === './playwrightBrowserDriver.ts') {
          return {url:${JSON.stringify('data:text/javascript,' + encodeURIComponent(driver))},shortCircuit:true};
        }
        return next(specifier,context);
      }});
    `,{mode:0o600});
    const token = randomBytes(32).toString('hex');
    const server = await startHttpTestServer({
      root:fileURLToPath(new URL('../',import.meta.url)),configPath,stateDir:state,token,
      env:{HOME:home,TMPDIR:directory,NODE_OPTIONS:'--import=' + pathToFileURL(preload).href,
        REL_AI_MCP_ISOLATED:'0',REL_AI_MCP_PARENT_CONTROL:'0',REL_AI_REDUCED_BACKGROUND_WORK:'1',
        REL_AI_MCP_DISABLE_UPDATE_CHECK:'1',REL_AI_REQUEST_STATE_KEY:'',REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH:'1'}
    });
    await withHeadedHttpPeerDrain(server,async note => {
      const client = await createHttpMcpSession(server.base,{token});
      const call = async (name,args) => {
        const params = {name,arguments:args};
        note(params);
        const {response,body} = await client.request('tools/call',params);
        assert.equal(response.status,200);
        assert.equal(body.result?.isError,false);
        return body.result.structuredContent;
      };
      const work = await call('relai_work',{workspace:'fixture',action:'begin',mode:'normal',bootstrap:'none',
        title:'Observe owned inert browser shutdown',steps:[{id:'observe',title:'Keep one owned child live',status:'in_progress'}]});
      assert.match(work.work_id,/^[a-f0-9-]{36}$/);
      const browser = await call('relai_browser',{workspace:'fixture',work_id:work.work_id,action:'start',
        profile:'ephemeral',url:server.base + '/inert-browser'});
      assert.equal(browser.title,'Owned inert page');
      assert.equal(server.getStderr().split('RELAI_TEST_BROWSER_OWNER_STARTED\n').length,2);
      assert(!server.getStderr().includes('RELAI_TEST_BROWSER_OWNER_DRAINED'));
    });
    assert.equal(server.getStderr().split('RELAI_TEST_BROWSER_OWNER_DRAINED\n').length,2);
  } finally {
    fs.rmSync(directory,{recursive:true,force:true});
  }
}

console.log('Desktop shutdown coordinator idempotency, clean-exit gating, and forced-close synchronization tests passed.');
