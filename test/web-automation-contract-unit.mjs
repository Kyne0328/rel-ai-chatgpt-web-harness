import assert from 'node:assert/strict';
import { EventEmitter } from 'node:events';
import { registerHooks } from 'node:module';
import { getToolActionCatalog } from '../src/tools/actionCatalog.js';
import { serializeConnectorResult } from '../src/tools/connector.js';
import { validateToolOutput } from '../src/tools/outputValidation.js';
import { projectUiSnapshot } from '../src/mcp/installedUiStop.js';
import { uiSnapshot as stockUiSnapshot } from '../src/computer/uiStopOwner.js';
import { toolResult } from '../src/mcp/results.js';
import { recordInstalledUiStartPhase, withInstalledUiStartProbe } from '../src/transportTiming.ts';
import {
  isAllowedResourceUrl,
  normalizeUiRoute,
  resolveUiRoute,
  sanitizeUiUrl
} from '../src/webAutomationManager.js';

// Observer framing only: no browser, real socket, or production proof is mocked.
{
  const keys = ['REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH','REL_AI_MCP_PARENT_CONTROL'];
  const saved = keys.map(key => process.env[key]);
  const entry = process.argv[1];
  const write = process.stderr.write;
  const lines = [];
  try {
    process.stderr.write = value => { lines.push(value); return true; };
    process.env[keys[0]] = '1';
    process.env[keys[1]] = '1';
    process.argv[1] = '/usr/libexec/rel-ai-mcp-launcher/resources/bin/rel-ai-mcp-http.js';

    const interrupted = new EventEmitter();
    const missing = new EventEmitter();
    const broken = new EventEmitter();
    const normal = Object.assign(new EventEmitter(), {writableFinished:true});
    await Promise.all([
      withInstalledUiStartProbe(interrupted, async () => {
        recordInstalledUiStartPhase('admitted');
        await new Promise(resolve => setImmediate(resolve));
        recordInstalledUiStartPhase('launch-entered');
        interrupted.emit('close');
        recordInstalledUiStartPhase('launch-resolved');
        interrupted.emit('close');
      }),
      withInstalledUiStartProbe(missing, async () => missing.emit('close')),
      withInstalledUiStartProbe(normal, async () => {
        recordInstalledUiStartPhase('admitted');
        normal.emit('close');
      })
    ]);
    assert.deepEqual(lines,['REL_AI_ACCEPTANCE_UI_START_INTERRUPTED=01\n']);
    withInstalledUiStartProbe(broken, () => {
      recordInstalledUiStartPhase('admitted');
      recordInstalledUiStartPhase('context-created');
      broken.emit('close');
    });
    assert.equal(lines.at(-1),'REL_AI_ACCEPTANCE_UI_START_INTERRUPTED=invalid\n');
    const duplicate = new EventEmitter();
    withInstalledUiStartProbe(duplicate, () => {
      recordInstalledUiStartPhase('admitted');
      recordInstalledUiStartPhase('admitted');
      duplicate.emit('close');
    });
    assert.deepEqual(lines.slice(1),Array(2).fill('REL_AI_ACCEPTANCE_UI_START_INTERRUPTED=invalid\n'));

    const disabled = new EventEmitter();
    process.env[keys[0]] = '0';
    withInstalledUiStartProbe(disabled, () => {
      recordInstalledUiStartPhase('admitted');
      disabled.emit('close');
    });
    process.env[keys[0]] = '1';
    process.argv[1] = '/not-an-installed-service';
    withInstalledUiStartProbe(disabled, () => {
      recordInstalledUiStartPhase('admitted');
      disabled.emit('close');
    });
    assert.equal(lines.length,3);
  } finally {
    process.stderr.write = write;
    process.argv[1] = entry;
    for (const [index,key] of keys.entries()) {
      if (saved[index] === undefined) delete process.env[key];
      else process.env[key] = saved[index];
    }
  }
}

// Exact pre-exec witness plumbing; synthetic only, no browser or socket.
if (process.platform === 'linux' && process.versions.node === '26.8.2') {
  const hookScope = new URL('../src/transportTiming.ts?ui-launch-witness', import.meta.url);
  const evidence = new URL('../src/installedUiLaunchEvidence.ts?ui-launch-witness', import.meta.url);
  const fixtureModule = 'data:text/javascript,' + encodeURIComponent(
    ['realpathSync','lstatSync','statSync','readFileSync'].map(name =>
      'export const ' + name + ' = (...args) => globalThis.__relaiUiLaunchFs.' + name + '(...args);').join(' '));
  const hooks = registerHooks({resolve(specifier, context, next) {
    if (context.parentURL === hookScope.href && specifier === './installedUiLaunchEvidence.ts')
      return {url:evidence.href,shortCircuit:true};
    if (context.parentURL === evidence.href && specifier === 'node:fs')
      return {url:fixtureModule,shortCircuit:true};
    return next(specifier, context);
  }});
  const opt = process.env.REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH,
    parent = process.env.REL_AI_MCP_PARENT_CONTROL, entry = process.argv[1], oldWrite = process.stderr.write;
  try {
    const [{withInstalledUiStartProbe:probe, recordInstalledUiStartPhase:phase, confirmInstalledUiStartLaunch:confirm,
      beginInstalledBrowserLaunch:beginBrowser},
      {channel}, {createHash}, {tmpdir}, {join}, {AsyncResource}] = await Promise.all([
      import(hookScope.href), import('node:diagnostics_channel'), import('node:crypto'), import('node:os'),
      import('node:path'), import('node:async_hooks')
    ]);
    const events = channel('tracing:child_process.spawn:end');
    const baseline = events.hasSubscribers;
    const root = tmpdir(), wrapper = '/opt/google/chrome/google-chrome', chrome = '/opt/google/chrome/chrome';
    const name = 'playwright_chromiumdev_profile-A5b67c';
    const profile = join(root, name);
    const synthetic = {ppid:process.pid, stamp:'759', inode:88n};
    globalThis.__relaiUiLaunchFs = {
      realpathSync: path => path === '/usr/bin/google-chrome' ? wrapper : path.endsWith('/exe') ? chrome : path,
      lstatSync: path => ({isDirectory: () => true, uid:BigInt(process.getuid()), mode:0o700n,
        dev:4n, ino:path === root ? 77n : synthetic.inode}),
      statSync: () => ({isFile: () => true, dev:9n, ino:41n}),
      readFileSync: () => '54 (chrome) S ' + synthetic.ppid + ' ' + '0 '.repeat(17) + synthetic.stamp,
    };
    process.env.REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH = '1';
    process.env.REL_AI_MCP_PARENT_CONTROL = '1';
    process.argv[1] = '/usr/libexec/rel-ai-mcp-launcher/resources/bin/rel-ai-mcp-http.js';
    process.stderr.write = () => true;
    const nonce = 'a'.repeat(32), sid = 'ui_' + 'b'.repeat(32);
    const proof = createHash('sha256').update(['relai-deb-ui-launch-v1',nonce,sid,process.pid,54,759,
      9,41,4,77,name,4,88].join('\0')).digest('hex');
    const channelChild = (flags = [], file = '/usr/bin/google-chrome') => Object.assign(new EventEmitter(), {
      spawnfile:file, spawnargs:[file,'--headless','--remote-debugging-pipe','--user-data-dir=' + profile,...flags]
    });
    const complete = () => {
      for (const value of ['launch-resolved','context-created','routes-ready','page-created',
        'navigation-entered','navigation-resolved']) phase(value);
      confirm(sid);
    };
    const outside = new AsyncResource('foreign-fixture-scope');
    async function attempt(mode, known = nonce) {
      const headers = [];
      const res = Object.assign(new EventEmitter(), {setHeader:(name,value) => headers.push([name,value])});
      const child = channelChild(mode === 'conflict' ? ['--headless=false'] :
        mode === 'separator' ? ['--'] : []);
      await probe(res, async () => {
        phase('admitted'); phase('launch-entered');
        if (mode === 'other-scope') {
          outside.runInAsyncScope(() => events.publish({process:child}));
        } else if (mode === 'other-file') {
          events.publish({process:channelChild([], '/not-the-wrapper')});
        } else {
          events.publish({process:child});
          if (mode === 'duplicate') events.publish({process:channelChild()});
        }
        if (mode === 'cancelled') res.emit('close');
        child.pid = 54;
        if (mode !== 'late') child.emit('spawn');
        if (mode === 'post-exec-edit') child.spawnargs[1] = '--headless=false';
        if (mode === 'wrong-parent') synthetic.ppid = process.pid + 1;
        if (mode === 'recycled-pid') synthetic.stamp = '760';
        if (mode === 'wrong-profile-inode') synthetic.inode++;
        complete();
        if (mode === 'late') child.emit('spawn');
      }, known);
      synthetic.ppid = process.pid;
      synthetic.inode = 88n;
      synthetic.stamp = '759';
      assert.equal(child.listenerCount('spawn'), 0);
      assert.equal(events.hasSubscribers, baseline);
      return headers;
    }
    assert.deepEqual(await attempt('exact'), [['x-relai-acceptance-ui-launch',proof]]);
    assert.deepEqual(await attempt('post-exec-edit'), [['x-relai-acceptance-ui-launch',proof]]);
    for (const mode of ['other-scope','other-file','duplicate','conflict','separator','late',
      'cancelled','wrong-parent','recycled-pid','wrong-profile-inode']) assert.deepEqual(await attempt(mode), [], mode);
    const browser = 'browser_' + 'b'.repeat(32);
    const browserProof = createHash('sha256').update(['relai-deb-browser-launch-v1',nonce,browser,process.pid,54,759,
      9,41,4,77,name,4,88].join('\0')).digest('hex');
    async function headed(mode, extra = []) {
      const headers = [];
      const res = Object.assign(new EventEmitter(), {setHeader:(name,value) => headers.push([name,value])});
      const child = channelChild(extra);
      child.spawnargs.splice(1,1);
      await probe(res, async () => {
        const finish = mode === 'reuse' ? undefined : beginBrowser(mode === 'wrong-session' ? sid : browser);
        if (mode === 'other-scope') outside.runInAsyncScope(() => events.publish({process:child}));
        else events.publish({process:child});
        if (mode === 'duplicate') events.publish({process:child});
        child.pid = 54;
        child.emit('spawn');
        if (mode === 'cancelled') res.emit('close');
        if (mode === 'wrong-parent') synthetic.ppid++;
        if (mode === 'recycled-pid') synthetic.stamp = '760';
        if (mode === 'wrong-profile-inode') synthetic.inode++;
        if (mode === 'second-start') beginBrowser(browser);
        if (mode !== 'failed-navigation') finish?.();
      }, mode === 'no-nonce' ? undefined : nonce, 'browser');
      synthetic.ppid = process.pid;
      synthetic.inode = 88n;
      synthetic.stamp = '759';
      assert.equal(child.listenerCount('spawn'), 0);
      assert.equal(events.hasSubscribers, baseline);
      return headers;
    }
    assert.deepEqual(await headed('exact'), [['x-relai-acceptance-browser-launch',browserProof]]);
    for (const mode of ['reuse','other-scope','wrong-session','duplicate','cancelled','recycled-pid','wrong-parent',
      'wrong-profile-inode','second-start','failed-navigation','no-nonce']) assert.deepEqual(await headed(mode), [], mode);
    for (const flag of ['--headless','--headless=false','-headless','--disable-headless','--type=renderer',
      '--remote-debugging-pipe','--remote-debugging-port=9222','--user-data-dir=' + profile,'--'])
      assert.deepEqual(await headed('exact',[flag]), [], flag);
    assert.deepEqual(await attempt('exact','not-a-nonce'), []);
    process.env.REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH = '0';
    assert.deepEqual(await attempt('exact'), []);
    assert.deepEqual(await headed('exact'), []);
    outside.emitDestroy();
  } finally {
    process.stderr.write = oldWrite;
    process.argv[1] = entry;
    for (const [key,value] of [['REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH',opt], ['REL_AI_MCP_PARENT_CONTROL',parent]]) {
      if (value === undefined) delete process.env[key];
      else process.env[key] = value;
    }
    delete globalThis.__relaiUiLaunchFs;
    hooks.deregister();
  }
}

assert.equal(normalizeUiRoute('/dashboard#settings'), '/dashboard#settings');
assert.throws(() => normalizeUiRoute('https://example.com'), /local path/);
assert.throws(() => normalizeUiRoute('//example.com/path'), /Protocol-relative/);
assert.throws(() => normalizeUiRoute('/safe\\..\\escape'), /Backslashes/);
assert.equal(resolveUiRoute('http://127.0.0.1:3333', '/dashboard#usage'), 'http://127.0.0.1:3333/dashboard#usage');

const ports = new Set([3000, 3333]);
assert.equal(isAllowedResourceUrl('http://127.0.0.1:3000/app.js', ports), true);
assert.equal(isAllowedResourceUrl('https://localhost:3333/api', ports), true);
assert.equal(isAllowedResourceUrl('http://127.0.0.1:4444/api', ports), false);
assert.equal(isAllowedResourceUrl('https://example.com/', ports), false);
assert.equal(isAllowedResourceUrl('file:///etc/passwd', ports), false);
assert.equal(isAllowedResourceUrl('data:text/plain,ok', ports), true);

const redacted = sanitizeUiUrl('http://user:secret@localhost:3333/path?token=super-secret#section');
assert.equal(redacted.includes('super-secret'), false);
assert.equal(redacted.includes('user'), false);
assert.equal(redacted.includes('secret@'), false);
assert.match(redacted, /^http:\/\/localhost:3333\/path\?/);
assert.match(redacted, /#section$/);

const png = Buffer.from('not-a-real-png-for-contract-only').toString('base64');
const screenshotArgs = {
  workspace: 'repo',
  action: 'screenshot',
  work_id: 'work_contract',
  sessionId: 'ui_contract_contract_contract'
};
const connectorScreenshot = serializeConnectorResult({
  publicName: 'relai_ui',
  action: 'screenshot',
  operationName: 'relai_ui',
  value: {
    ok: true,
    workspace: 'repo',
    action: 'screenshot',
    sessionId: screenshotArgs.sessionId,
    image: { mimeType: 'image/png', data: png, bytes: 32, width: 800, height: 600 }
  },
  args: screenshotArgs,
  workId: 'work_contract'
});
await validateToolOutput({}, 'relai_ui', screenshotArgs, connectorScreenshot);
assert.equal(connectorScreenshot.image.data, png);
const result = toolResult(connectorScreenshot, false);
assert.equal(result.content.length, 2);
assert.deepEqual(result.content[1], { type: 'image', data: png, mimeType: 'image/png' });
assert.equal(result.structuredContent.image.data, undefined);
assert.equal(result.structuredContent.image.mimeType, 'image/png');
assert.equal(result.structuredContent.image.bytes, 32);
assert.equal(result.structuredContent.work_id, undefined, 'routine screenshot success must not echo caller-owned task identity');
assert.equal(result.structuredContent.workspace, 'repo', 'routine screenshot success must retain required workspace identity');
assert.equal(result.structuredContent.action, 'screenshot', 'routine success must retain action identity');
assert.equal(result.structuredContent.sessionId, screenshotArgs.sessionId, 'routine success must retain resource identity');

const nestedPng = Buffer.from('nested-image-contract').toString('base64');
const batchResult = toolResult({
  ok: true,
  action: 'batch',
  results: [
    { ok: true, action: 'click', executed: true },
    { ok: true, action: 'screenshot', image: { mimeType: 'image/png', data: png, bytes: 32, width: 800, height: 600 } },
    { ok: true, action: 'screenshot', image: { mimeType: 'image/png', data: nestedPng, bytes: 21, width: 400, height: 300 } }
  ]
}, false);
assert.equal(batchResult.content.length, 3, 'nested batch screenshots must become independent MCP image content items');
assert.deepEqual(batchResult.content[1], { type: 'image', data: png, mimeType: 'image/png' });
assert.deepEqual(batchResult.content[2], { type: 'image', data: nestedPng, mimeType: 'image/png' });
assert.equal(batchResult.structuredContent.results[1].image.data, undefined, 'nested screenshot base64 must not remain in structured content');
assert.equal(batchResult.structuredContent.results[2].image.data, undefined, 'every nested screenshot must be sanitized');

const uiActions = getToolActionCatalog().filter(entry => entry.publicTool === 'relai_ui');
assert.deepEqual(uiActions.map(entry => entry.action), [
  'start', 'navigate', 'snapshot', 'interact', 'screenshot',
  'console', 'network', 'viewport', 'reload', 'stop'
]);
assert.ok(uiActions.every(entry => entry.operationName === 'ui'));
const uiByAction = new Map(uiActions.map(entry => [entry.action, entry]));
for (const action of ['start', 'navigate', 'snapshot', 'interact', 'screenshot', 'console', 'network', 'viewport', 'reload', 'stop']) {
  assert.equal(uiByAction.get(action)?.behavior.taskScope, 'optional', `${action} must use principal/workspace/session authority without requiring a synthetic task`);
}

// Projection unit only: the real installed page observation is separately
// required by both shipping gates. JS UTF-16 may split a surrogate.
{
  const limit = 65536;
  const capture = {url:'http://127.0.0.1:3000/',title:'Owned UI fixture'};
  const sessionId = 'ui_' + 'a'.repeat(32);
  for (const [text,units,truncated,timeoutMs,timeout] of [
    ['',0,false,undefined,10000],
    ['a'.repeat(limit - 1),limit - 1,false,-1,100],
    ['a'.repeat(limit - 2) + '😀',limit,false,625.5,625],
    ['a'.repeat(limit - 1) + '😀',limit,true,'30000.99',30000],
    ['a'.repeat(limit) + '😀',limit,true,'NaN',10000]
  ]) {
    const measured = {...capture,prefix:text.slice(0,limit + 1)};
    const rustDecision = {ok:true,workspace:'app',action:'snapshot',units,truncated,suffix:truncated ? '\n[truncated]' : ''};
    const stock = await stockUiSnapshot({alias:'app'}, {}, {timeoutMs}, {}, {sessionId,capture(ms,budget) {
      assert.deepEqual([ms,budget],[timeout,limit + 1]);
      return measured;
    }});
    assert.deepEqual(projectUiSnapshot(rustDecision,'app',sessionId,measured),stock);
    if (truncated && text.charCodeAt(limit - 1) === 0xD83D) assert.equal(stock.snapshot.charCodeAt(limit - 1),0xD83D);
    for (const bad of [{...rustDecision,units:units + 1},{...rustDecision,truncated:!truncated},
      {...rustDecision,suffix:'...'}, {...rustDecision,snapshot:'leaked'}])
      assert.throws(() => projectUiSnapshot(bad,'app',sessionId,measured), {code:'NATIVE_UI_SNAPSHOT_UNAVAILABLE'});
  }
}

// Exercise the real collector and take primitive against page events.
{
  const url = new URL('../src/computer/webBrowserAdapter.ts?console-fixture',import.meta.url).href;
  const page = new EventEmitter();
  page.url = () => 'http://127.0.0.1:3000/?credential=private';
  globalThis.__relaiConsolePageFixture = page;
  const stub = content => 'data:text/javascript,' + encodeURIComponent(content);
  const hooks = registerHooks({resolve(specifier,context,next) {
    if (context.parentURL === url) {
      if (specifier === 'playwright-core') return {url:stub(
        'export const chromium={async launch(){return {async newContext(){return {async route(){},async routeWebSocket(){},async newPage(){return globalThis.__relaiConsolePageFixture;},async close(){}};},async close(){}};}};'),shortCircuit:true};
      if (specifier === '../browser/playwrightPrimitives.ts') return {url:stub(
        'export const resolveChromiumRuntime=()=>({executablePath:"fixture",product:"fixture"});' +
        'export const performStructuredInteraction=()=>{},safeTitle=()=>{},screenshotPage=()=>{},targetLocator=()=>{};'),shortCircuit:true};
    }
    return next(specifier,context);
  }});
  try {
    const {launchWebBrowserSession} = await import(url);
    const {uiConsole:stock,uiNetwork:stockNetwork} = await import('../src/computer/uiStopOwner.js');
    const browser = await launchWebBrowserSession({headless:true,protocol:'http',
      allowedPorts:new Set([3000]),viewport:{width:320,height:240}});
    try {
      for (let i = 1; i <= 301; i++) page.emit('console',{
        type:()=> 'log', text:()=> 'entry-' + i, location:()=>({url:page.url()})
      });
      const retained = browser.takeConsole(301,false);
      assert.equal(retained.consoleEntries.length,300);
      assert.equal(retained.consoleEntries[0].text,'entry-2');
      assert.equal(retained.consoleEntries.at(-1).text,'entry-301');
      assert(retained.consoleEntries.every(entry => entry.url === 'http://127.0.0.1:3000/?[redacted]'
        && typeof entry.at === 'string' && entry.at.endsWith('Z')));
      const sessionId = 'ui_' + 'c'.repeat(32);
      const lease = {sessionId,take:(limit,clear) => browser.takeConsole(limit,clear)};
      const bounded = await stock({alias:'app'}, {}, {maxEntries:2.75,clear:true}, {}, lease);
      assert.deepEqual([bounded.count,bounded.cleared,bounded.sessionId],[2,true,sessionId]);
      assert.deepEqual(bounded.consoleEntries.map(entry => entry.text),['entry-300','entry-301']);
      assert.deepEqual(browser.takeConsole(300,false).consoleEntries,[]);

      for (let i = 1; i <= 301; i++) page.emit('response',{
        status:()=>404, request:()=>({method:()=> 'GET'}),
        url:()=> 'http://127.0.0.1:3000/error-' + i + '?credential=private'
      });
      const failures = browser.takeNetwork(301,false);
      assert.equal(failures.networkEntries.length,300);
      assert.equal(failures.networkEntries[0].url,'http://127.0.0.1:3000/error-2?[redacted]');
      assert.equal(failures.networkEntries.at(-1).url,'http://127.0.0.1:3000/error-301?[redacted]');
      assert(failures.networkEntries.every(entry => entry.type === 'http_error' && entry.method === 'GET' && entry.statusCode === 404
        && entry.url.endsWith('?[redacted]')
        && typeof entry.at === 'string' && entry.at.endsWith('Z')));
      const networkLease = {sessionId,take:(limit,clear) => browser.takeNetwork(limit,clear)};
      const boundedErrors = await stockNetwork({alias:'app'}, {}, {maxEntries:2.75,clear:true}, {}, networkLease);
      assert.deepEqual([boundedErrors.count,boundedErrors.cleared,boundedErrors.sessionId],[2,true,sessionId]);
      assert.deepEqual(boundedErrors.networkEntries.map(entry => new URL(entry.url).pathname),['/error-300','/error-301']);
      assert.deepEqual(browser.takeNetwork(300,false).networkEntries,[]);
    } finally {
      await browser.close();
    }
  } finally {
    hooks.deregister();
    delete globalThis.__relaiConsolePageFixture;
  }
}

// Console host contract and transport projection, without a browser or binary.
{
  const {createStdioPrincipal} = await import('../src/mcp/principal.ts');
  const {bindInstalledStdioPrincipal} = await import('../src/mcp/installedActionProtocol.ts');
  const principal = createStdioPrincipal();
  bindInstalledStdioPrincipal(principal);
  const url = new URL('../src/mcp/installedUiStop.js?ui-console-owner-fixture',import.meta.url).href;
  const stub = 'data:text/javascript,' + encodeURIComponent(
    'export const invokeInstalledUi = (...args) => globalThis.__relaiConsoleOwnerFixture(...args);');
  const hooks = registerHooks({resolve(specifier,context,next) {
    if (context.parentURL === url) {
      if (specifier === '../computer/uiStopOwner.js') return {url,shortCircuit:true};
      if (specifier === './installedRustActions.ts') return {url:stub,shortCircuit:true};
    }
    return next(specifier,context);
  }});
  try {
    const {uiConsole} = await import(url);
    const sessionId = 'ui_' + 'q'.repeat(32);
    const args = {action:'console',sessionId,clear:true,maxEntries:2.75};
    const signal = new AbortController().signal;
    const context = {principal,authorizedWorkspaces:['app'],signal};
    const entries = [{text:'fixture'}];
    let takes = 0;
    const lease = {sessionId,check(){},take(limit,clear) {
      assert.deepEqual([limit,clear],[2,true]);
      takes++;
      return {url:'http://127.0.0.1:3000/',consoleEntries:entries};
    }};
    const order = {ordinal:0,limit:2,clear:true};
    globalThis.__relaiConsoleOwnerFixture = async (_config,request,_context,host) => {
      assert.deepEqual(request,{action:'console',workspace:'app',work_id:null,clearRevision:null,maxEntries:2.75,clear:true});
      assert.deepEqual(await host.exchange(order,signal),{ordinal:0,count:1,cleared:true});
      await assert.rejects(host.exchange(order,signal),{code:'NATIVE_UI_CONSOLE_UNAVAILABLE'});
      return host.finish({ok:true,action:'console',workspace:'app',count:1,cleared:true});
    };
    const observed = await uiConsole({alias:'app'}, {}, args, context, lease);
    assert.deepEqual(observed,{ok:true,action:'console',workspace:'app',count:1,cleared:true,
      sessionId,url:'http://127.0.0.1:3000/',consoleEntries:entries});
    assert.equal(takes,1);
    globalThis.__relaiConsoleOwnerFixture = async (_config,_request,_context,host) =>
      host.exchange({...order,clear:false},signal);
    await assert.rejects(uiConsole({alias:'app'}, {}, args, context, lease),{code:'NATIVE_UI_CONSOLE_UNAVAILABLE'});
    assert.equal(takes,1);
    globalThis.__relaiConsoleOwnerFixture = async (_config,_request,_context,host) => {
      await host.exchange(order,signal);
      throw new Error('lost owner acknowledgement');
    };
    await assert.rejects(uiConsole({alias:'app'}, {}, args, context, lease),{code:'UI_CONSOLE_OUTCOME_UNKNOWN',retryable:false});
    assert.equal(takes,2,'lost acknowledgement must not retry the take');

    const {uiConsole:stock} = await import('../src/computer/uiStopOwner.js');
    const {withTaskIdentity} = await import('../src/tools/task.js');
    const workId = 'owned-console-work-fixture';
    const workspace = {alias:'app'};
    const outputUrl = 'http://127.0.0.1:3000/';
    for (const clear of [true,false]) {
      const request = {...args,clear};
      const retained = clear ? entries : [];
      const fixture = {sessionId,check(){},take(limit,cleared) {
        assert.deepEqual([limit,cleared],[2,clear]);
        return {url:outputUrl,consoleEntries:retained};
      }};
      globalThis.__relaiConsoleOwnerFixture = async (_config,_request,_context,host) => {
        const ack = await host.exchange({...order,clear},signal);
        return host.finish({ok:true,action:'console',workspace:'app',count:ack.count,cleared:ack.cleared});
      };
      const old = await stock(workspace, {}, request, context, fixture);
      const selected = await uiConsole(workspace, {}, request, context, fixture);
      assert.deepEqual(selected,old);
      const full = toolResult(withTaskIdentity(selected,workId),false).structuredContent;
      assert.deepEqual([full.consoleEntries,full.count,full.cleared,full.work_id],[retained,retained.length,clear,workId]);
      const scopedArgs = {...request,work_id:workId};
      const compact = value => toolResult(serializeConnectorResult({publicName:'relai_ui',action:'console',
        operationName:'ui',value,args:scopedArgs,workId}),false).structuredContent;
      const body = compact(selected);
      assert.deepEqual(body,compact(old));
      assert.deepEqual(body,{ok:true,workspace:'app',action:'console',sessionId,url:outputUrl,
        count:retained.length,cleared:clear,...(clear ? {consoleEntries:retained} : {})});
      await validateToolOutput({},'relai_ui',scopedArgs,body);
    }
  } finally {
    hooks.deregister();
    delete globalThis.__relaiConsoleOwnerFixture;
  }
}

// Network host contract and transport projection, without a browser or binary.
{
  const {createStdioPrincipal} = await import('../src/mcp/principal.ts');
  const {bindInstalledStdioPrincipal} = await import('../src/mcp/installedActionProtocol.ts');
  const principal = createStdioPrincipal();
  bindInstalledStdioPrincipal(principal);
  const url = new URL('../src/mcp/installedUiStop.js?ui-network-owner-fixture',import.meta.url).href;
  const stub = 'data:text/javascript,' + encodeURIComponent(
    'export const invokeInstalledUi = (...args) => globalThis.__relaiNetworkOwnerFixture(...args);');
  const hooks = registerHooks({resolve(specifier,context,next) {
    if (context.parentURL === url) {
      if (specifier === '../computer/uiStopOwner.js') return {url,shortCircuit:true};
      if (specifier === './installedRustActions.ts') return {url:stub,shortCircuit:true};
    }
    return next(specifier,context);
  }});
  try {
    const {uiNetwork} = await import(url);
    const sessionId = 'ui_' + 'q'.repeat(32);
    const args = {action:'network',sessionId,clear:true,maxEntries:2.75};
    const signal = new AbortController().signal;
    const context = {principal,authorizedWorkspaces:['app'],signal};
    const entries = [{at:'2026-12-16T02:10:00.000Z',type:'http_error',method:'GET',statusCode:404,
      url:'http://127.0.0.1:3000/owned-network.js?[redacted]'}];
    let takes = 0;
    const lease = {sessionId,check(){},take(limit,clear) {
      assert.deepEqual([limit,clear],[2,true]);
      takes++;
      return {url:'http://127.0.0.1:3000/',networkEntries:entries};
    }};
    const order = {ordinal:0,limit:2,clear:true};
    globalThis.__relaiNetworkOwnerFixture = async (_config,request,_context,host) => {
      assert.deepEqual(request,{action:'network',workspace:'app',work_id:null,clearRevision:null,maxEntries:2.75,clear:true});
      assert.deepEqual(await host.exchange(order,signal),{ordinal:0,count:1,cleared:true});
      await assert.rejects(host.exchange(order,signal),{code:'NATIVE_UI_NETWORK_UNAVAILABLE'});
      return host.finish({ok:true,action:'network',workspace:'app',count:1,cleared:true});
    };
    const observed = await uiNetwork({alias:'app'}, {}, args, context, lease);
    assert.deepEqual(observed,{ok:true,action:'network',workspace:'app',count:1,cleared:true,
      sessionId,url:'http://127.0.0.1:3000/',networkEntries:entries});
    assert.equal(takes,1);
    globalThis.__relaiNetworkOwnerFixture = async (_config,_request,_context,host) =>
      host.exchange({...order,clear:false},signal);
    await assert.rejects(uiNetwork({alias:'app'}, {}, args, context, lease),{code:'NATIVE_UI_NETWORK_UNAVAILABLE'});
    assert.equal(takes,1);
    globalThis.__relaiNetworkOwnerFixture = async (_config,_request,_context,host) => {
      await host.exchange(order,signal);
      throw new Error('lost owner acknowledgement');
    };
    await assert.rejects(uiNetwork({alias:'app'}, {}, args, context, lease),{code:'UI_NETWORK_OUTCOME_UNKNOWN',retryable:false});
    assert.equal(takes,2,'lost acknowledgement must not retry the take');

    const {uiNetwork:stock} = await import('../src/computer/uiStopOwner.js');
    const {withTaskIdentity} = await import('../src/tools/task.js');
    const workId = 'owned-network-work-fixture';
    const workspace = {alias:'app'};
    const outputUrl = 'http://127.0.0.1:3000/';
    for (const clear of [true,false]) {
      const request = {...args,clear};
      const retained = clear ? entries : [];
      const fixture = {sessionId,check(){},take(limit,cleared) {
        assert.deepEqual([limit,cleared],[2,clear]);
        return {url:outputUrl,networkEntries:retained};
      }};
      globalThis.__relaiNetworkOwnerFixture = async (_config,_request,_context,host) => {
        const ack = await host.exchange({...order,clear},signal);
        return host.finish({ok:true,action:'network',workspace:'app',count:ack.count,cleared:ack.cleared});
      };
      const old = await stock(workspace, {}, request, context, fixture);
      const selected = await uiNetwork(workspace, {}, request, context, fixture);
      assert.deepEqual(selected,old);
      const full = toolResult(withTaskIdentity(selected,workId),false).structuredContent;
      assert.deepEqual([full.networkEntries,full.count,full.cleared,full.work_id],[retained,retained.length,clear,workId]);
      const scopedArgs = {...request,work_id:workId};
      const compact = value => toolResult(serializeConnectorResult({publicName:'relai_ui',action:'network',
        operationName:'ui',value,args:scopedArgs,workId}),false).structuredContent;
      const body = compact(selected);
      assert.deepEqual(body,compact(old));
      assert.deepEqual(body,{ok:true,workspace:'app',action:'network',sessionId,url:outputUrl,
        count:retained.length,cleared:clear,...(clear ? {networkEntries:retained} : {})});
      await validateToolOutput({},'relai_ui',scopedArgs,body);
    }
  } finally {
    hooks.deregister();
    delete globalThis.__relaiNetworkOwnerFixture;
  }
}

// Real locator/interaction primitive, against a page double.
{
  const {performStructuredInteraction,targetLocator} = await import('../src/browser/playwrightPrimitives.ts');
  const {createStdioPrincipal} = await import('../src/mcp/principal.ts');
  const {bindInstalledStdioPrincipal} = await import('../src/mcp/installedActionProtocol.ts');
  const {uiInteract:stock} = await import('../src/computer/uiStopOwner.js');
  const principal = createStdioPrincipal();
  bindInstalledStdioPrincipal(principal);
  const moduleUrl = new URL('../src/mcp/installedUiStop.js?ui-interact-fixture',import.meta.url).href;
  const stub = 'data:text/javascript,' + encodeURIComponent(
    'export const invokeInstalledUi = (...args) => globalThis.__relaiInteractFixture(...args);');
  const hooks = registerHooks({resolve(specifier,context,next) {
    if (context.parentURL === moduleUrl) {
      if (specifier === '../computer/uiStopOwner.js') return {url:moduleUrl,shortCircuit:true};
      if (specifier === './installedRustActions.ts') return {url:stub,shortCircuit:true};
    }
    return next(specifier,context);
  }});
  try {
    const {uiInteract} = await import(moduleUrl);
    const names = {role:'getByRole',text:'getByText',label:'getByLabel',placeholder:'getByPlaceholder',testid:'getByTestId',css:'locator'};
    const verbs = {click:'click',fill:'fill',press:'press',select:'selectOption',hover:'hover',wait:'waitFor'};
    const workspace = {alias:'app'}, sessionId = 'ui_' + 'z'.repeat(32);
    async function exercise(args,mode = '') {
      const controller = new AbortController();
      const context = {principal,authorizedWorkspaces:['app'],signal:controller.signal};
      const calls = [];
      const locator = {nth(index) { calls.push(['nth',index]); return this; }};
      for (const method of Object.values(verbs)) locator[method] = async (...values) => {
        calls.push([method,...values]);
        if (mode === 'cancel') {
          controller.abort();
          await new Promise(resolve => setImmediate(resolve));
          calls.push(['settled']);
        }
        if (mode === 'driver') throw new Error('Known page error');
      };
      const page = Object.fromEntries(Object.values(names).map(name => [name,(...values) => {
        if (mode === 'bad-locator') throw new Error('Invalid locator');
        calls.push([name,...values]);
        return locator;
      }]));
      let revoked = false;
      const lease = {sessionId,
        check() { if (revoked) throw new Error('Session closed'); },
        checkTarget(target) { targetLocator(page,target); },
        async interact(input,timeout) {
          const observed = await performStructuredInteraction(page,input,timeout,'UI');
          return {...observed,title:'Inert',url:'http://127.0.0.1:3000/'};
        }};
      const {interaction,target} = args;
      const timeoutMs = args.timeoutMs === undefined ? 10000 : Math.min(30000,Math.max(100,Math.floor(args.timeoutMs)));
      const state = interaction === 'wait' ? args.state ?? 'visible' : null;
      globalThis.__relaiInteractFixture = async (_config,request,owner,turn) => {
        assert.equal(owner,context);
        const keyPresent = interaction === 'press' && Boolean(args.key?.trim());
        const selectionPresent = interaction === 'select' && args.selectValue != null;
        assert.deepEqual(request,{action:'interact',workspace:'app',work_id:null,clearRevision:null,
          timeoutMs:args.timeoutMs ?? null,interactionFacts:{interaction,by:target.by,keyPresent,selectionPresent,
            state:interaction === 'wait' ? args.state ?? null : null}});
        revoked = mode === 'revoked';
        turn.checkInteraction();
        if (interaction === 'press' && !keyPresent) throw Object.assign(new Error(),{code:'UI_INTERACT_KEY_REQUIRED'});
        if (interaction === 'select' && !selectionPresent) throw Object.assign(new Error(),{code:'UI_INTERACT_SELECT_REQUIRED'});
        const order = {ordinal:0,interaction,by:target.by,state,timeoutMs};
        if (mode === 'malformed') order.input = 'extra';
        if (mode === 'mutated') args.target.value = 'other';
        const pending = turn.exchange(order,context.signal);
        if (mode === 'cancel') {
          await new Promise(resolve => queueMicrotask(resolve));
          pending.catch(() => {});
          throw new Error('Lost channel during cancellation');
        }
        assert.deepEqual(await pending,order);
        if (mode === 'lost') throw new Error('No acknowledgement');
        if (mode === 'duplicate') await turn.exchange(order,context.signal);
        if (mode === 'stale') revoked = true;
        return turn.finish({ok:true,workspace:'app',action:'interact',interaction});
      };
      const call = fn => fn(workspace,{},args,context,lease);
      if (['cancel','lost','duplicate','stale'].includes(mode)) {
        await assert.rejects(call(uiInteract),{code:'UI_INTERACT_OUTCOME_UNKNOWN',retryable:false});
        assert.equal(calls.filter(([name]) => name === verbs[interaction]).length,1);
        if (mode === 'cancel') assert.deepEqual(calls.at(-1),['settled']);
      } else if (['malformed','mutated','revoked','frame'].includes(mode)) {
        await assert.rejects(call(uiInteract),mode === 'revoked' ? /Session closed/ : {code:'NATIVE_UI_INTERACT_UNAVAILABLE'});
        assert.deepEqual(calls,[]);
      } else if (mode) {
        const error = await call(stock).catch(reason => reason);
        assert(error instanceof Error);
        await assert.rejects(call(uiInteract),{message:error.message});
      } else {
        const expected = await call(stock);
        const expectedCalls = calls.splice(0);
        const actual = await call(uiInteract);
        assert.deepEqual(actual,expected);
        if (interaction === 'click' && target.by === 'text') {
          // Check the same public response boundary used by installed
          // stdio and the authenticated compact HTTP connector.
          assert.deepEqual(toolResult(actual,false).structuredContent.interaction,'click');
          assert.deepEqual(toolResult(actual,false).structuredContent.target,target);
          const workId = 'owned-work-fixture';
          const scopedArgs = {...args,work_id:workId};
          const compact = value => serializeConnectorResult({publicName:'relai_ui',action:'interact',
            operationName:'ui',value,args:scopedArgs,workId});
          const publicBody = toolResult(compact(actual),false).structuredContent;
          assert.deepEqual(publicBody,toolResult(compact(expected),false).structuredContent);
          assert.deepEqual(publicBody,{ok:true,workspace:workspace.alias,action:'interact',
            sessionId,title:'Inert',url:'http://127.0.0.1:3000/'});
          await validateToolOutput({},'relai_ui',scopedArgs,publicBody);
        }
        assert.deepEqual(calls,expectedCalls);
        assert.equal(calls[0][0],names[target.by]);
        assert.deepEqual(calls[1],['nth',0]);
        assert.equal(calls[2][0],verbs[interaction]);
        for (const key of ['input','key','selectValue','state','timeoutMs']) assert(!Object.hasOwn(expected,key));
      }
    }
    const base = {action:'interact',sessionId,interaction:'click',target:{by:'text',value:'Fixture',index:0}};
    for (const interaction of Object.keys(verbs)) for (const by of Object.keys(names)) {
      await exercise({...base,interaction,target:{by,value:'Fixture',name:'Label Ω',exact:true,index:0},
        timeoutMs:2500.99,input:'🍎',key:' Enter ',selectValue:''});
    }
    for (const state of ['visible','attached','hidden','detached']) await exercise({...base,interaction:'wait',state});
    for (const input of [undefined,null,'😀'.repeat(524288)]) await exercise({...base,interaction:'fill',input});
    for (const mode of ['cancel','lost','duplicate','stale','malformed','revoked','driver']) await exercise({...base},mode);
    await exercise({...base,target:{...base.target}},'mutated');
    await exercise({...base,target:{...base.target,frame:{by:'name',value:'unexpected'}}},'frame');
    await exercise({...base,interaction:'press',key:'  '},'missing');
    await exercise({...base,interaction:'press'},'bad-locator');
    await exercise({...base,interaction:'select'},'missing');
  } finally {
    delete globalThis.__relaiInteractFixture;
    hooks.deregister();
  }
}

// Exercise both real launch adapters against a deterministic Playwright
// process double. Playwright's competing signal hook is process-global, so
// leaving even one of the HTTP CLI's local launch paths at the default would
// disturb all sessions while the service is still draining admitted work.
{
  const ownedUrls = Object.fromEntries([
    ['host','../src/http/close-server.js'], ['ui','../src/computer/webBrowserAdapter.ts'],
    ['browser','../src/browser/playwrightBrowserDriver.ts']
  ].map(([key,p]) => [key,new URL(p + '?ui-http-signal-ownership',import.meta.url).href]));
  const data = source => 'data:text/javascript,' + encodeURIComponent(source);
  const signalModule = data('export default globalThis.__relaiUiSignalFixture.signals;');
  const driverModule = data('export const chromium = globalThis.__relaiUiSignalFixture.chromium;');
  const signals = new EventEmitter(), launches = [];
  const deferred = () => {
    let resolve;
    const promise = new Promise(done => { resolve = done; });
    return {promise,resolve};
  };
  const protectedSignals = ['SIGTERM','SIGINT'];
  function driver(options,persistent) {
    const launch = {options,persistent,started:deferred(),reap:deferred(),closes:0,reaped:false};
    launches.push(launch);
    const browser = new EventEmitter(), context = new EventEmitter();
    const sdkSignal = () => { for (const active of launches) if (!active.reaped) active.competingClose = true; };
    for (const signal of protectedSignals) if (options['handle' + signal] !== false) signals.on(signal,sdkSignal);
    const reap = async () => {
      launch.closes++;
      if (launch.competingClose) throw new Error('SDK closed the context before the owned drain');
      launch.started.resolve();
      await launch.reap.promise;
      launch.reaped = true;
      for (const signal of protectedSignals) signals.off(signal,sdkSignal);
    };
    context.browser = () => browser;
    context.route = context.routeWebSocket = async () => {};
    context.newPage = async () => new EventEmitter();
    context.close = persistent ? reap : async () => {
      if (launch.competingClose) throw new Error('SDK closed the context before the owned drain');
    };
    browser.newContext = async () => context;
    browser.close = reap;
    return persistent ? context : browser;
  }
  globalThis.__relaiUiSignalFixture = {signals,chromium:{
    launch: async options => driver(options,false),
    launchPersistentContext:async (_path,options) => driver(options,true)
  }};
  const hooks = registerHooks({resolve(specifier,context,next) {
    if (context.parentURL === ownedUrls.host && specifier === 'node:process')
      return {url:signalModule,shortCircuit:true};
    if ([ownedUrls.ui,ownedUrls.browser].includes(context.parentURL)) {
      if (specifier === 'playwright-core') return {url:driverModule,shortCircuit:true};
      if (specifier === '../http/close-server.js') return {url:ownedUrls.host,shortCircuit:true};
    }
    return next(specifier,context);
  }});
  const runtimeKeys = ['REL_AI_BROWSER_CHROMIUM_PATH','REL_AI_UI_CHROMIUM_PATH'];
  const savedRuntime = runtimeKeys.map(key => process.env[key]);
  for (const key of runtimeKeys) process.env[key] = process.execPath;
  try {
    const {registerHttpCliShutdownSignals} = await import(ownedUrls.host);
    const {launchWebBrowserSession} = await import(ownedUrls.ui);
    const {launchLocalBrowserDriver} = await import(ownedUrls.browser);
    const viewport = {width:800,height:600};
    const sessions = () => Promise.all([
      launchWebBrowserSession({protocol:'http',viewport,headless:true,allowedPorts:new Set([3000])}),
      launchLocalBrowserDriver({viewport}),
      launchLocalBrowserDriver({viewport,profileDirectory:'inert-persistent-profile'})
    ]);
    const otherHosts = await sessions();
    for (const launch of launches) {
      for (const signal of protectedSignals) assert(!Object.hasOwn(launch.options,'handle' + signal));
      assert(!Object.hasOwn(launch.options,'handleSIGHUP'));
      launch.reap.resolve();
    }
    await Promise.all(otherHosts.map(session => session.close()));
    assert(protectedSignals.every(signal => signals.listenerCount(signal) === 0));
    launches.length = 0;
    let managed, draining, receipt = false;
    registerHttpCliShutdownSignals(() => {
      draining ??= Promise.all(managed.map(session => session.close())).then(() => { receipt = true; });
    });
    managed = await sessions();
    for (const launch of launches) {
      assert.equal(launch.options.handleSIGTERM,false);
      assert.equal(launch.options.handleSIGINT,false);
      assert(!Object.hasOwn(launch.options,'handleSIGHUP'));
    }
    assert.deepEqual(protectedSignals.map(signal => signals.listenerCount(signal)),[1,1]);
    signals.emit('SIGTERM');
    signals.emit('SIGINT'); // The CLI joins a duplicate signal's existing drain.
    await Promise.all(launches.map(launch => launch.started.promise));
    assert.equal(receipt,false);
    assert(launches.every(launch => launch.closes === 1 && !launch.reaped && !launch.competingClose));
    for (const launch of launches) launch.reap.resolve();
    await draining;
    assert.equal(receipt,true);
    assert(launches.every(launch => launch.closes === 1 && launch.reaped));
  } finally {
    hooks.deregister();
    delete globalThis.__relaiUiSignalFixture;
    for (const [index,key] of runtimeKeys.entries()) {
      if (savedRuntime[index] === undefined) delete process.env[key];
      else process.env[key] = savedRuntime[index];
    }
  }
}

// Load the real registry in an isolated module instance with only its browser
// adapter replaced. No Chromium process or network connection is created.
{
  const state = { launchBarrier: null, closeBarrier: null, failClose: false, closeCount: 0, resizes: [], captures: [],
    launchCount: 0, startHook: null };
  globalThis.__relaiUiLifecycleFixture = {
    async start(stock,workspace,config,args,context,lease) {
      if (state.startHook) await state.startHook('before',lease);
      const result = await stock(workspace,config,args,context,lease);
      if (state.startHook) await state.startHook('after',lease);
      return result;
    },
    async launch() {
      state.launchCount++;
      if (state.launchBarrier) await state.launchBarrier.promise;
      return {
        browserProduct: 'Lifecycle fixture',
        async setViewport(viewport) {
          state.resizes.push(viewport);
          return { viewport, url: 'http://127.0.0.1:3000/' };
        },
        async captureSnapshot(timeoutMs, maxUnits) {
          state.captures.push([timeoutMs, maxUnits]);
          return { url: 'http://127.0.0.1:3000/', title: 'Fixture', prefix: 'heading "Owned unit"' };
        },
        navigate: async url => ({ url, title: 'Fixture' }),
        onDisconnected() {},
        async close() {
          state.closeCount += 1;
          if (state.closeBarrier) await state.closeBarrier.promise;
          if (state.failClose) throw new Error('fixture UI close failure');
        }
      };
    }
  };
  const hooks = registerHooks({
    resolve(specifier, context, nextResolve) {
      if (context.parentURL?.endsWith('/webSessionRegistry.ts?lifecycle-fixture') && specifier === './webBrowserAdapter.ts') {
        return { url: new URL('./webBrowserAdapter.ts?lifecycle-fixture', context.parentURL).href, shortCircuit: true };
      }
      if (context.parentURL?.endsWith('/webSessionRegistry.ts?lifecycle-fixture') && specifier === './uiStopOwner.js') {
        return { url: new URL('./uiStopOwner.js?lifecycle-fixture', context.parentURL).href, shortCircuit: true };
      }
      return nextResolve(specifier, context);
    },
    load(url, context, nextLoad) {
      if (url.endsWith('/webBrowserAdapter.ts?lifecycle-fixture')) {
        return { format: 'module', shortCircuit: true, source: 'export async function launchWebBrowserSession() { return globalThis.__relaiUiLifecycleFixture.launch(); }' };
      }
      if (url.endsWith('/uiStopOwner.js?lifecycle-fixture')) {
        return { format:'module',shortCircuit:true,source:
          "export * from './uiStopOwner.js'; import {uiStart as stock} from './uiStopOwner.js';" +
          "export async function uiStart(...args) { return globalThis.__relaiUiLifecycleFixture.start(stock,...args); }" };
      }
      return nextLoad(url, context);
    }
  });
  const registry = await import('../src/computer/webSessionRegistry.ts?lifecycle-fixture');
  hooks.deregister();
  const workspace = { alias: 'fixture' };
  const owner = { taskId: 'work_ui_lifecycle' };
  try {
    // A selected owner can be delayed before Go without becoming a second
    // registry writer or allowing a duplicate startup to reach the driver.
    for (const cleanup of ['shutdown','task']) {
      const go = Promise.withResolvers();
      const previous = state.launchCount;
      state.startHook = async (phase,lease) => {
        if (phase === 'before') {
          await go.promise;
          lease.check();
        }
      };
      const pending = assert.rejects(registry.startUiSession(workspace,{port:3000},owner),
        {code:'UI_OPERATION_CANCELLED'});
      await assert.rejects(registry.startUiSession(workspace,{port:3000},owner),
        {code:'UI_SESSION_ALREADY_ACTIVE'});
      const done = cleanup === 'task' ? registry.stopUiSessionsForTask(owner.taskId) : registry.stopAllUiSessions();
      go.resolve();
      await pending;
      await done;
      assert.equal(state.launchCount,previous,'Cancelled pre-Go admission must never launch a browser');
    }
    state.startHook = null;
    for (let index = 0; index < 8; index++) await registry.startUiSession(workspace,{port:3000},{taskId:'cap_' + index});
    await assert.rejects(registry.startUiSession(workspace,{port:3000},{taskId:'cap_full'}),
      {code:'UI_SESSION_LIMIT'});
    await registry.stopAllUiSessions();

    let startReceipts = 0;
    const lostAck = Object.assign(new Error('owner completion withheld'),{code:'UI_START_OUTCOME_UNKNOWN',retryable:false});
    for (const failClose of [false,true]) {
      state.startHook = async (phase,lease) => {
        if (phase === 'after') {
          lease.deferDispatch(() => { startReceipts++; });
          throw lostAck;
        }
      };
      state.failClose = failClose;
      const beforeClose = state.closeCount;
      await assert.rejects(registry.startUiSession(workspace,{port:3000},owner),error => error === lostAck);
      assert.equal(state.closeCount,beforeClose + 1,'Unconfirmed browser must be closed once by its existing registry');
      if (failClose) {
        await assert.rejects(registry.startUiSession(workspace,{port:3000},owner),{code:'UI_SESSION_ALREADY_ACTIVE'});
        await assert.rejects(registry.stopAllUiSessions(),/UI browser cleanup failed/);
      }
      state.failClose = false;
      state.startHook = null;
      await registry.stopAllUiSessions();
    }
    assert.equal(startReceipts,0,'An unconfirmed Start must not publish a private success receipt');
    state.startHook = async (phase,lease) => {
      if (phase === 'after') lease.deferDispatch(() => { startReceipts++; });
    };
    await registry.startUiSession(workspace,{port:3000},owner);
    assert.equal(startReceipts,1,'The same registry commit releases only the confirmed Start receipt');
    state.startHook = null;
    await registry.stopAllUiSessions();

    for (const cleanup of ['shutdown', 'task']) {
      state.launchBarrier = Promise.withResolvers();
      const starting = assert.rejects(() => registry.startUiSession(workspace, { port: 3000 }, owner), error => error?.code === 'UI_OPERATION_CANCELLED');
      let finished = false;
      const cleaning = (cleanup === 'shutdown' ? registry.stopAllUiSessions() : registry.stopUiSessionsForTask(owner.taskId))
        .then(() => { finished = true; });
      await Promise.resolve();
      assert.equal(finished, false, 'UI cleanup must wait for its pending launch');
      await assert.rejects(() => registry.startUiSession(workspace, { port: 3000 }, owner),
        error => error?.code === (cleanup === 'shutdown' ? 'UI_RUNTIME_SHUTTING_DOWN' : 'UI_SESSION_CLOSING'));
      state.launchBarrier.resolve();
      await starting;
      await cleaning;
    }
    state.launchBarrier = null;
    for (const cleanup of ['task', 'shutdown']) {
      const cancelledSession = await registry.startUiSession(workspace, { port: 3000 }, owner);
      state.closeBarrier = Promise.withResolvers();
      const cleaning = cleanup === 'task' ? registry.stopUiSessionsForTask(owner.taskId) : registry.stopAllUiSessions();
      let callbackInvoked = false;
      assert.throws(() => registry.withUiSession(workspace, { sessionId: cancelledSession.sessionId }, owner, () => {
        callbackInvoked = true;
        return true;
      }), error => error?.code === 'UI_SESSION_NOT_FOUND', 'logical session removal must precede the first asynchronous cleanup continuation');
      assert.equal(callbackInvoked, false, 'post-cancellation actions must never reach the browser adapter');
      state.closeBarrier.resolve();
      await cleaning;
      state.closeBarrier = null;
    }
    let session = await registry.startUiSession(workspace, { port: 3000 }, owner);
    const closeCount = state.closeCount;
    const resize = { action: 'viewport', sessionId: session.sessionId, width: 901.875, height: 733.25 };
    const capture = { action: 'snapshot', sessionId: session.sessionId, timeoutMs: 625.5 };
    state.closeBarrier = Promise.withResolvers();
    for (const [foreign, code] of [
      [{ ...owner, principal: { clientId: 'other-test-client' } }, 'UI_SESSION_PRINCIPAL_MISMATCH'],
      [{ ...owner, taskId: 'other_test_work' }, 'UI_SESSION_TASK_MISMATCH']
    ]) {
      await assert.rejects(() => registry.viewportUiSession(workspace, {}, resize, foreign),
        error => error?.code === code);
      await assert.rejects(() => registry.snapshotUiSession(workspace, {}, capture, foreign),
        error => error?.code === code);
      await assert.rejects(() => registry.stopUiSession(workspace, { sessionId: session.sessionId }, foreign),
        error => error?.code === code);
    }
    assert.equal(state.closeCount, closeCount, 'denied stops must not submit or reserve a close');
    assert.equal(registry.withUiSession(workspace, { sessionId: session.sessionId }, owner, () => true), true);
    assert.deepEqual(state.resizes, []);
    const resized = await registry.viewportUiSession(workspace, {}, resize, owner);
    assert.deepEqual(resized, { ok: true, action: 'viewport', sessionId: session.sessionId,
      workspace: workspace.alias, url: 'http://127.0.0.1:3000/', viewport: { width: 901, height: 733 } });
    assert.deepEqual(state.resizes, [resized.viewport]);
    assert.deepEqual(state.captures, []);
    const captured = await registry.snapshotUiSession(workspace, {}, capture, owner);
    assert.deepEqual(captured, { ok: true, action: 'snapshot', sessionId: session.sessionId,
      workspace: workspace.alias, url: 'http://127.0.0.1:3000/', title: 'Fixture',
      snapshot: 'heading "Owned unit"', truncated: false });
    assert.deepEqual(state.captures, [[625, 65537]]);
    const stopping = registry.stopUiSession(workspace, { sessionId: session.sessionId }, owner);
    const duplicateStop = registry.stopUiSession(workspace, { sessionId: session.sessionId }, owner);
    await assert.rejects(() => registry.viewportUiSession(workspace, {}, resize, owner),
      error => error?.code === 'UI_SESSION_CLOSING');
    await assert.rejects(() => registry.snapshotUiSession(workspace, {}, capture, owner),
      error => error?.code === 'UI_SESSION_CLOSING');
    assert.deepEqual(state.resizes, [resized.viewport]);
    assert.deepEqual(state.captures, [[625, 65537]]);
    assert.throws(() => registry.withUiSession(workspace, { sessionId: session.sessionId }, owner, () => true), error => error?.code === 'UI_SESSION_CLOSING');
    state.closeBarrier.resolve();
    assert.equal((await stopping).ok, true);
    assert.equal((await duplicateStop).ok, true);
    assert.equal(state.closeCount - closeCount, 1, 'UI stops must coalesce driver cleanup');
    state.closeBarrier = null;

    session = await registry.startUiSession(workspace, { port: 3000 }, owner);
    state.failClose = true;
    assert.equal((await registry.stopUiSession(workspace, { sessionId: session.sessionId }, owner)).ok, false);
    assert.equal(registry.withUiSession(workspace, { sessionId: session.sessionId }, owner, () => true), true, 'failed close must preserve the retryable UI owner');
    await assert.rejects(() => registry.stopAllUiSessions(), /UI browser cleanup failed/);
    state.failClose = false;
    await registry.stopAllUiSessions();
    assert.throws(() => registry.withUiSession(workspace, { sessionId: session.sessionId }, owner, () => true), error => error?.code === 'UI_SESSION_NOT_FOUND');

    state.launchBarrier = Promise.withResolvers();
    state.failClose = true;
    const controller = new AbortController();
    const cancelled = assert.rejects(() => registry.startUiSession(workspace, { port: 3000 }, { ...owner, signal: controller.signal }), error => error?.code === 'UI_OPERATION_CANCELLED');
    controller.abort(new Error('fixture caller cancellation'));
    await cancelled;
    state.launchBarrier.resolve();
    await new Promise(resolve => setImmediate(resolve));
    await assert.rejects(() => registry.startUiSession(workspace, { port: 3000 }, owner), error => error?.code === 'UI_SESSION_ALREADY_ACTIVE');
    await assert.rejects(() => registry.stopAllUiSessions(), /UI browser cleanup failed/, 'failed late-driver cleanup must remain observable');
    state.failClose = false;
    await registry.stopAllUiSessions();
    state.launchBarrier = null;
    await registry.startUiSession(workspace, { port: 3000 }, owner);
    await registry.stopAllUiSessions();
  } finally {
    state.failClose = false;
    state.launchBarrier?.resolve();
    state.closeBarrier?.resolve();
    await registry.stopAllUiSessions().catch(() => {});
    state.startHook = null;
    delete globalThis.__relaiUiLifecycleFixture;
  }
}

// Automatic terminal cleanup starts synchronously, but reports asynchronous
// teardown failure through bounded diagnostics rather than an unhandled promise.
{
  const fixture = { listener: null };
  globalThis.__relaiTerminalCleanupFixture = fixture;
  const hooks = registerHooks({
    resolve(specifier, context, nextResolve) {
      if (context.parentURL?.endsWith('/automationAttribution.ts?cleanup-rejection-fixture') && specifier === '../toolActivity.js') {
        return { url: new URL('../toolActivity.js?cleanup-rejection-fixture', context.parentURL).href, shortCircuit: true };
      }
      return nextResolve(specifier, context);
    },
    load(url, context, nextLoad) {
      if (url.endsWith('/toolActivity.js?cleanup-rejection-fixture')) {
        return {
          format: 'module', shortCircuit: true,
          source: 'export function onToolActivity(listener) { globalThis.__relaiTerminalCleanupFixture.listener = listener; return () => { globalThis.__relaiTerminalCleanupFixture.listener = null; }; } export function taskError(code, message) { return Object.assign(new Error(message), { code }); }'
        };
      }
      return nextLoad(url, context);
    }
  });
  let attribution;
  try { attribution = await import('../src/computer/automationAttribution.ts?cleanup-rejection-fixture'); }
  finally { hooks.deregister(); }
  const diagnostics = [];
  const unhandled = [];
  const originalError = console.error;
  const onUnhandled = error => unhandled.push(error);
  console.error = (...args) => diagnostics.push(args);
  process.on('unhandledRejection', onUnhandled);
  let started = false;
  let synchronous = false;
  const unsubscribe = attribution.registerTerminalTaskCleanup(() => {
    started = true;
    const error = new Error('Authorization: Bearer fixture-secret\n' + 'x'.repeat(2000));
    if (synchronous) throw error;
    return Promise.reject(error);
  });
  try {
    fixture.listener({ phase: 'cancelled', taskId: 'work_cleanup_fixture' });
    assert.equal(started, true, 'terminal cleanup must revoke sessions in the notifying call stack');
    await new Promise(resolve => setImmediate(resolve));
    assert.equal(unhandled.length, 0, 'automatic cleanup rejection must be handled');
    assert.equal(diagnostics.length, 1, 'cleanup failure must remain observable');
    assert.match(String(diagnostics[0][0]), /automatic automation cleanup failed/);
    assert.equal(String(diagnostics[0][1]).includes('fixture-secret'), false, 'cleanup diagnostics must redact credentials');
    assert.ok(String(diagnostics[0][1]).length <= 500, 'cleanup diagnostics must be bounded');
    synchronous = true;
    fixture.listener({ phase: 'completed', taskId: 'work_cleanup_fixture' });
    assert.equal(diagnostics.length, 2, 'synchronous cleanup failure must use the same diagnostic path');
  } finally {
    unsubscribe();
    console.error = originalError;
    process.off('unhandledRejection', onUnhandled);
    delete globalThis.__relaiTerminalCleanupFixture;
  }
}

console.log('Web automation contracts are bounded, local-only, and image-capable.');
