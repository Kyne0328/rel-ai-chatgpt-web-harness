import assert from 'node:assert/strict';
import fs from 'node:fs';
import { registerHooks } from 'node:module';
import os from 'node:os';
import path from 'node:path';
import { BROWSER_HANDOFF_TTL_MS } from '../src/browser/browserHandoffPolicy.ts';
import { createBrowserRuntime, normalizeBrowserUrl } from '../src/browser/browserRuntime.ts';
import { serializeConnectorResult } from '../src/tools/connector.js';
import { serializeToolError } from '../src/tools/errors.js';
import { validateToolOutput } from '../src/tools/outputValidation.js';
import { toolResult } from '../src/mcp/results.js';

const temp = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-browser-runtime-unit-'));
const stateDir = path.join(temp, 'state');
const workspace = { alias: 'repo' };
const context = { taskId: 'work_browser_unit' };
const fake = createFakeBrowserHarness();
const runtime = createBrowserRuntime({ launch: fake.launch, getProfileConfig: () => ({ stateDir }) });

// The selected Interact registration retains real runtime scope and a
// single Playwright turn. This inert transport controls Ready/Go timing.
{
  const {createStdioPrincipal} = await import('../src/mcp/principal.ts');
  const {bindInstalledStdioPrincipal} = await import('../src/mcp/installedActionProtocol.ts');
  const runtimeUrl = new URL('../src/browser/browserRuntime.ts?installed-browser-interact',import.meta.url).href;
  const ownerUrl = new URL('../src/mcp/installedBrowserInteract.js?installed-browser-interact',import.meta.url).href;
  const stub = 'data:text/javascript,' + encodeURIComponent(
    'export const invokeInstalledBrowserInteract = (...args) => globalThis.__relaiBrowserInteractTurn(...args);');
  const hooks = registerHooks({resolve(specifier,context,next) {
    if (context.parentURL === runtimeUrl && specifier === './interactOwner.js') return {url:ownerUrl,shortCircuit:true};
    if (context.parentURL === ownerUrl && specifier === '../browser/interactOwner.js') return {url:ownerUrl,shortCircuit:true};
    if (context.parentURL === ownerUrl && specifier === './installedRustActions.ts') return {url:stub,shortCircuit:true};
    return next(specifier,context);
  }});
  let registry;
  try {
    const {createBrowserRuntime: selectedRuntime} = await import(runtimeUrl);
    const principal = createStdioPrincipal();
    bindInstalledStdioPrincipal(principal);
    const caller = {principal,authorizedWorkspaces:[workspace.alias]};
    const owned = createFakeBrowserHarness();
    registry = selectedRuntime({launch:owned.launch,getProfileConfig:() => ({stateDir})});
    const {sessionId,tabId} = await registry.start(workspace,{profile:'ephemeral',url:'http://127.0.0.1:3000/'},caller);
    const driver = owned.state.drivers[0], first = driver.pages[0];
    const target = {by:'css',value:'#fixture-click'};
    let effects = 0, beforeGo, afterGo, withheld = false;
    first.interact = async (args,timeout) => {
      assert.deepEqual({interaction:args.interaction,target:args.target,timeout},{interaction:'click',target,timeout:2500});
      effects++;
      return {...await first.describe(),interaction:'click',target};
    };
    globalThis.__relaiBrowserInteractTurn = async (_config,request,_context,host) => {
      assert.deepEqual(request,{action:'interact',workspace:workspace.alias,work_id:null,clearRevision:null,
        interaction:'click',by:'css',frame:null,state:null,operandPresent:null,timeoutMs:2500});
      host.checkBrowserInteract();
      if (withheld) throw Object.assign(new Error('No owner'),{code:'NATIVE_ACTION_UNAVAILABLE'});
      await beforeGo?.();
      const order = {ordinal:0,interaction:'click',by:'css',frame:null,state:null,operandPresent:null,timeoutMs:2500};
      await host.exchange(order,new AbortController().signal);
      await afterGo?.();
      return host.finish({ok:true,workspace:workspace.alias,action:'interact',interaction:'click'});
    };
    const click = (extra = {}) => registry.interact(workspace,
      {sessionId,action:'interact',interaction:'click',target,timeoutMs:2500,...extra},caller);
    const switchControl = async () => {
      await registry.handoff(workspace,{sessionId,reason:'user_input'},caller);
      await registry.resume(workspace,{sessionId},caller);
    };
    withheld = true;
    await assert.rejects(click(),{code:'NATIVE_ACTION_UNAVAILABLE'});
    assert.equal(effects,0);
    withheld = false;

    let popup;
    beforeGo = async () => { popup = await driver.createPage(); };
    await assert.rejects(click(),{code:'BROWSER_TAB_NOT_FOUND'});
    assert.equal(effects,0,'an implicit stale active slot cannot click either tab');
    await popup.close();

    await click({tabId});
    assert.equal(effects,1,'an explicitly named, still-owned tab survives an unrelated active-tab change');
    await popup.close();
    beforeGo = switchControl;
    await assert.rejects(click({tabId}),{code:'BROWSER_INTERACT_SCOPE_CHANGED',retryable:false});
    assert.equal(effects,1,'releasing a newer user gate cannot grant an older prepared turn');

    beforeGo = undefined;
    afterGo = switchControl;
    await assert.rejects(click({tabId}),{code:'BROWSER_INTERACT_OUTCOME_UNKNOWN',retryable:false});
    assert.equal(effects,2,'after effect the changed scope is uncertain and must not retry');
  } finally {
    await registry?.shutdown();
    delete globalThis.__relaiBrowserInteractTurn;
    hooks.deregister();
  }
}

// Use the real selected owner and registry with an inert transport/driver.
// Actual packaged browser identity and private dispatch are separate gates.
{
  const {createStdioPrincipal} = await import('../src/mcp/principal.ts');
  const {bindInstalledStdioPrincipal} = await import('../src/mcp/installedActionProtocol.ts');
  const runtimeUrl = new URL('../src/browser/browserRuntime.ts?installed-browser-stop',import.meta.url).href;
  const ownerUrl = new URL('../src/mcp/installedBrowserStop.js?installed-browser-stop',import.meta.url).href;
  const shotUrl = new URL('../src/mcp/installedBrowserScreenshot.js?installed-browser-screenshot',import.meta.url).href;
  const downloadUrl = new URL('../src/mcp/installedBrowserDownload.js?installed-browser-download',import.meta.url).href;
  const downloadStub = 'data:text/javascript,' + encodeURIComponent(
    'export const invokeInstalledBrowserDownload = (...args) => globalThis.__relaiBrowserDownloadTurn(...args);');
  const shotStub = 'data:text/javascript,' + encodeURIComponent(
    'export const invokeInstalledBrowserScreenshot = (...args) => globalThis.__relaiBrowserShotTurn(...args);');
  const stub = 'data:text/javascript,' + encodeURIComponent(
    'export const invokeInstalledBrowserStop = (...args) => globalThis.__relaiBrowserStopTurn(...args);');
  const hooks = registerHooks({resolve(specifier,context,next) {
    if (context.parentURL === runtimeUrl && specifier === './downloadOwner.js') return {url:downloadUrl,shortCircuit:true};
    if (context.parentURL === downloadUrl && specifier === '../browser/downloadOwner.js') return {url:downloadUrl,shortCircuit:true};
    if (context.parentURL === downloadUrl && specifier === './installedRustActions.ts') return {url:downloadStub,shortCircuit:true};
    if (context.parentURL === runtimeUrl && specifier === './screenshotOwner.js') return {url:shotUrl,shortCircuit:true};
    if (context.parentURL === shotUrl && specifier === '../browser/screenshotOwner.js') return {url:shotUrl,shortCircuit:true};
    if (context.parentURL === shotUrl && specifier === './installedRustActions.ts') return {url:shotStub,shortCircuit:true};
    if (context.parentURL === runtimeUrl && specifier === './stopOwner.js') return {url:ownerUrl,shortCircuit:true};
    if (context.parentURL === ownerUrl && specifier === '../browser/stopOwner.js') return {url:ownerUrl,shortCircuit:true};
    if (context.parentURL === ownerUrl && specifier === './installedRustActions.ts') return {url:stub,shortCircuit:true};
    return next(specifier,context);
  }});
  const deferred = () => {
    let resolve;
    const promise = new Promise(done => { resolve = done; });
    return {promise,resolve};
  };
  try {
    const {createBrowserRuntime: selectedRuntime} = await import(runtimeUrl);
    const principal = createStdioPrincipal();
    bindInstalledStdioPrincipal(principal);
    const caller = {principal,authorizedWorkspaces:[workspace.alias,'other']};
    const owned = createFakeBrowserHarness();
    const registry = selectedRuntime({launch:owned.launch,getProfileConfig:() => ({stateDir})});
    const start = async (target = registry) => (await target.start(workspace,{profile:'ephemeral',url:'http://127.0.0.1:3000/'},caller)).sessionId;
    const stop = (sessionId,overrides = caller,target = registry) => target.stop(workspace,{action:'stop',sessionId},overrides,{});
    let turns = 0, withheld = false, beforeEffect;
    globalThis.__relaiBrowserStopTurn = async (_config,request,context,host) => {
      turns++;
      assert.deepEqual(request,{action:'stop',workspace:workspace.alias,work_id:null,clearRevision:null});
      if (withheld) throw Object.assign(new Error('No owner'),{code:'NATIVE_ACTION_UNAVAILABLE'});
      const signal = context.signal ?? new AbortController().signal;
      host.checkBrowserStop();
      const sampled = await host.exchange({ordinal:0,kind:'observe'},signal);
      if (beforeEffect) await beforeEffect();
      const receipt = await host.exchange({ordinal:1,kind:sampled.kind === 'closing' ? 'join' : 'close'},signal);
      host.checkBrowserStop();
      return host.finish({ok:receipt.kind === 'closed',workspace:request.workspace,action:'stop',
        ...(receipt.kind === 'closed' ? {status:'stopped'} : {closeFailed:true})});
    };
    const sessionId = await start();
    {
      // The driver can change the implicit active slot while Rust is
      // admitting a capture. A later handoff and release must never
      // authorize pixels captured by a previous control generation.
      const driver = owned.state.drivers.at(-1), first = driver.pages[0];
      const tabId = (await registry.listTabs(workspace,{sessionId},caller)).activeTabId;
      let captures = 0, beforeShot, afterShot, afterFinish;
      const data = 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAACklEQVR42mNgAAIAAAUAAXpeqz8AAAAASUVORK5CYII=';
      const image = {mimeType:'image/png',bytes:Buffer.from(data,'base64').length,width:1,height:1,fullPage:false};
      const viewport = {width:1,height:1};
      first.screenshot = async () => {
        captures++;
        return {...await first.describe(),viewport,image:{...image,data}};
      };
      globalThis.__relaiBrowserShotTurn = async (_config,request,_context,host) => {
        await beforeShot?.();
        await host.exchange({ordinal:0,fullPage:false},new AbortController().signal);
        await afterShot?.();
        const projected = await host.finish({ok:true,workspace:request.workspace,action:'screenshot',viewport,image});
        await afterFinish?.();
        return projected;
      };
      const shoot = (extra = {}) => registry.screenshot(workspace,{sessionId,action:'screenshot',...extra},caller);
      let activePopup;
      beforeShot = async () => { activePopup = await driver.createPage(); };
      await assert.rejects(shoot(),{code:'BROWSER_TAB_NOT_FOUND'});
      assert.equal(captures,0);
      assert.notEqual((await registry.listTabs(workspace,{sessionId},caller)).activeTabId,tabId);
      beforeShot = undefined;
      assert.equal((await shoot({tabId})).image.data,data);
      assert.equal(captures,1);
      await activePopup.close();
      afterShot = async () => {
        await registry.handoff(workspace,{sessionId,reason:'user_input'},caller);
        await registry.resume(workspace,{sessionId},caller);
      };
      await assert.rejects(shoot({tabId}),{code:'BROWSER_HANDOFF_SCOPE_CHANGED',retryable:false});
      assert.equal(captures,2);
      afterFinish = afterShot;
      afterShot = undefined;
      await assert.rejects(shoot({tabId}),{code:'BROWSER_HANDOFF_SCOPE_CHANGED',retryable:false});
      assert.equal(captures,3);
      afterFinish = undefined;
      assert.equal((await shoot()).image.data,data);
      assert.equal(captures,4);
    }


    {
      // The Download proof's owner-loss check still needs an independent
      // AI gate and exact active-tab witness after Screenshot is selected.
      const {performStructuredInteraction} = await import('../src/browser/playwrightPrimitives.ts');
      const fixture = createFakeBrowserHarness();
      const heldRuntime = selectedRuntime({launch:fixture.launch,getProfileConfig:() => ({stateDir})});
      const project = {...workspace,path:fs.mkdtempSync(path.join(temp,'download-oracle-'))};
      const actor = {...caller,taskId:'work_download_oracle'};
      const config = {stateDir};
      const targetUrl = 'http://127.0.0.1:3000/navigate-target';
      const start = await heldRuntime.start(project,{profile:'ephemeral',url:targetUrl},actor);
      const live = fixture.state.drivers.at(-1).pages[0];
      const reportDir = path.join(project.path,'reports');
      fs.mkdirSync(reportDir,{mode:0o700});
      const report = path.join(reportDir,'already-downloaded.txt');
      const generated = Buffer.from('Inert local browser download.\n');
      fs.writeFileSync(report,generated,{mode:0o600});
      live.beginDownload = async () => { throw new Error('Denied Download sent input or fetched bytes'); };
      const target = {by:'role',value:'heading',name:'Inert redirected fixture',exact:true};
      let waitCalls = 0, attempts = 0;
      live.interact = async (args,timeout) => ({
        ...await live.describe(),
        ...await performStructuredInteraction({getByRole(value,opts) {
          assert.deepEqual([value,opts],['heading',{name:target.name,exact:true}]);
          return {async waitFor(options) {
            assert.deepEqual(options,{state:'visible',timeout:2500});
            waitCalls++;
          }};
        }},args,timeout)
      });
      globalThis.__relaiBrowserDownloadTurn = async (_config,request) => {
        attempts++;
        assert.equal(request.workspace,project.alias);
        assert.equal(request.work_id,actor.taskId);
        throw Object.assign(new Error('No owner'),{code:'NATIVE_ACTION_UNAVAILABLE'});
      };
      const navigateCount = fixture.state.navigateCount;
      const wait = () => heldRuntime.interact(project,{action:'interact',sessionId:start.sessionId,work_id:actor.taskId,
        interaction:'wait',target,state:'visible',timeoutMs:2500},actor);
      try {
        await assert.rejects(heldRuntime.download(project,{action:'download',sessionId:start.sessionId,tabId:start.tabId,
          work_id:actor.taskId,path:'reports/withheld.txt',interaction:'click',
          target:{by:'css',value:'#fixture-download'}},actor,{},config),{code:'NATIVE_ACTION_UNAVAILABLE'});
        const observed = await wait();
        assert.deepEqual([observed.action,observed.workspace,observed.sessionId,observed.tabId,observed.activeTabId,
          observed.url,observed.title,observed.interaction,observed.target,observed.handoff],
        ['interact',project.alias,start.sessionId,start.tabId,start.tabId,targetUrl,'Tab 1','wait',target,null]);
        assert.deepEqual([attempts,waitCalls,fixture.state.navigateCount],[1,1,navigateCount]);
        await heldRuntime.handoff(project,{sessionId:start.sessionId,reason:'user_input'},actor);
        await assert.rejects(wait(),{code:'BROWSER_USER_CONTROL_ACTIVE'});
        assert.equal(waitCalls,1);
        const info = fs.lstatSync(report);
        assert.equal(info.mode & 0o777,0o600);
        assert.equal(info.nlink,1);
        assert.deepEqual(fs.readFileSync(report),generated);
        assert.deepEqual(fs.readdirSync(reportDir),['already-downloaded.txt']);
      } finally {
        await heldRuntime.shutdown();
        delete globalThis.__relaiBrowserDownloadTurn;
      }
      assert.equal(fixture.state.closeCount,1);
    }

    await assert.rejects(registry.stop({alias:'other'},{action:'stop',sessionId},caller,{}),
      {code:'BROWSER_SESSION_WORKSPACE_MISMATCH'});
    assert.equal(turns,0);
    withheld = true;
    await assert.rejects(stop(sessionId),{code:'NATIVE_ACTION_UNAVAILABLE'});
    assert.equal(owned.state.closeCount,0);
    assert.equal(registry.activeSessionCount(),1);
    withheld = false;

    const before = deferred(), admission = deferred(), controller = new AbortController();
    beforeEffect = async () => {before.resolve(); await admission.promise;};
    const pending = assert.rejects(stop(sessionId,{...caller,signal:controller.signal}),{name:'AbortError'});
    await before.promise;
    await assert.rejects(registry.listTabs(workspace,{sessionId},caller),{code:'BROWSER_SESSION_CLOSING'});
    const popup = await owned.state.drivers.at(-1).createPage();
    assert.equal(popup.isClosed,false,'preparing a Stop must not close a newly created browser tab');
    controller.abort();
    admission.resolve();
    await pending;
    assert.equal(owned.state.closeCount,0);
    assert.equal((await registry.listTabs(workspace,{sessionId},caller)).count,2);
    assert.equal(popup.isClosed,false);

    beforeEffect = undefined;
    owned.state.failNextClose = true;
    const failed = await stop(sessionId);
    assert.deepEqual(failed,{ok:false,workspace:workspace.alias,action:'stop',sessionId,error:'simulated close failure'});
    assert.equal(registry.activeSessionCount(),1);
    await assert.rejects(registry.listTabs(workspace,{sessionId},caller),{code:'BROWSER_SESSION_CLOSING'});

    const joined = deferred();
    owned.state.closeBarrier = joined.promise;
    const entries = deferred();
    beforeEffect = () => { entries.resolve(); };
    let drained = false;
    const first = stop(sessionId).then(result => { drained = true; return result; });
    await entries.promise;
    await Promise.resolve();
    const duplicate = stop(sessionId);
    const shutdown = registry.shutdown();
    await Promise.resolve();
    assert.equal(drained,false);
    joined.resolve();
    const outcome = {ok:true,workspace:workspace.alias,action:'stop',sessionId,status:'stopped'};
    assert.deepEqual(await first,outcome);
    assert.deepEqual(await duplicate,outcome);
    await shutdown;
    assert.equal(owned.state.closeCount,2,'a genuine failure may be retried explicitly, never within a turn');
    assert.equal(registry.activeSessionCount(),0);
    await assert.rejects(stop(sessionId),{code:'BROWSER_SESSION_NOT_FOUND'});

    // Whole-service shutdown must leave its original registry stopped.
    const lateRegistry = selectedRuntime({launch:owned.launch,getProfileConfig:() => ({stateDir})});
    const abortedSession = await start(lateRegistry), afterEffect = new AbortController(), close = deferred();
    owned.state.closeBarrier = close.promise;
    let afterSettled = false;
    const after = assert.rejects(stop(abortedSession,{...caller,signal:afterEffect.signal},lateRegistry),
      {code:'BROWSER_STOP_OUTCOME_UNKNOWN',retryable:false}).then(() => {afterSettled = true;});
    while (owned.state.closeCount < 3) await new Promise(resolve => setImmediate(resolve));
    afterEffect.abort();
    await Promise.resolve();
    assert.equal(afterSettled,false);
    close.resolve();
    await after;
    assert.equal(owned.state.closeCount,3);
    assert.equal(lateRegistry.activeSessionCount(),0);
  } finally {
    delete globalThis.__relaiBrowserShotTurn;
    delete globalThis.__relaiBrowserStopTurn;
    hooks.deregister();
  }
}

const concurrentFake = createFakeBrowserHarness();
let releaseConcurrentLaunch;
concurrentFake.state.launchBarrier = new Promise(resolve => { releaseConcurrentLaunch = resolve; });
const concurrentRuntime = createBrowserRuntime({ launch: concurrentFake.launch, getProfileConfig: () => ({ stateDir: path.join(temp, 'concurrent-state') }) });
const concurrentContext = { taskId: 'work_browser_concurrent' };
const concurrentStarts = [
  concurrentRuntime.start(workspace, { url: 'http://127.0.0.1:3000/concurrent-a', work_id: concurrentContext.taskId }, concurrentContext),
  concurrentRuntime.start(workspace, { url: 'http://127.0.0.1:3000/concurrent-b', work_id: concurrentContext.taskId }, concurrentContext)
];
releaseConcurrentLaunch();
const concurrentResults = await Promise.allSettled(concurrentStarts);
assert.equal(concurrentResults.filter(result => result.status === 'fulfilled').length, 1, 'concurrent starts for one work session must create exactly one browser session');
assert.equal(concurrentResults.filter(result => result.status === 'rejected' && result.reason?.code === 'BROWSER_SESSION_ALREADY_ACTIVE').length, 1, 'the racing start must be rejected by the one-browser-per-work-session contract');
await concurrentRuntime.shutdown();

assert.equal(runtime.activeSessionCount(), 0);
assert.equal((await runtime.status(workspace, {}, context)).activeSessionCount, 0);
assert.equal(normalizeBrowserUrl('http://127.0.0.1:3000/path'), 'http://127.0.0.1:3000/path');
assert.throws(() => normalizeBrowserUrl('file:///tmp/test'), /http or https/i);
assert.throws(() => normalizeBrowserUrl('/relative'), /absolute http or https/i);

const started = await runtime.start(workspace, { url: 'http://127.0.0.1:3000/start', work_id: context.taskId }, context);
assert.equal(started.ok, true);
assert.equal(started.profile, 'persistent', 'local browser sessions must remember sign-ins by default');
assert.ok(fake.state.launchOptions.at(-1)?.profileDirectory, 'default persistent sessions must launch with a durable profile directory');
const persistentProfileDirectory = fake.state.launchOptions.at(-1).profileDirectory;
assert.deepEqual(JSON.parse(fs.readFileSync(path.join(persistentProfileDirectory, '.relai-sites.json'), 'utf8')), ['http://127.0.0.1:3000'], 'persistent sessions must register visited origins for per-site data management');
assert.match(started.sessionId, /^browser_/);
assert.match(started.tabId, /^tab_/);
assert.equal(runtime.activeSessionCount(), 1);
const sessionId = started.sessionId;
const firstTabId = started.tabId;

const navigated = await runtime.navigate(workspace, {
  sessionId, tabId: firstTabId, url: 'http://192.168.1.20/internal', work_id: context.taskId
}, context);
assert.equal(navigated.url, 'http://192.168.1.20/internal');
assert.ok(JSON.parse(fs.readFileSync(path.join(persistentProfileDirectory, '.relai-sites.json'), 'utf8')).includes('http://192.168.1.20'), 'later persistent navigations must extend the saved-site registry');

const snapshot = await runtime.snapshot(workspace, { sessionId, tabId: firstTabId, work_id: context.taskId }, context);
assert.equal(snapshot.detail, 'semantic');
assert.equal(snapshot.snapshot, 'snapshot:http://192.168.1.20/internal');
const layoutSnapshot = await runtime.snapshot(workspace, { sessionId, tabId: firstTabId, detail: 'layout', work_id: context.taskId }, context);
assert.equal(layoutSnapshot.detail, 'layout');
// The stock projection must preserve a UTF-16 split at the exact tool cap.
fake.state.snapshotPrefix = 's'.repeat(65535) + '😀';
const capped = await runtime.snapshot(workspace,{sessionId,tabId:firstTabId,detail:'layout'},context);
assert.equal(capped.truncated,true);
assert.equal(capped.snapshot.charCodeAt(65535),0xd83d);
assert.equal(capped.snapshot.slice(65536),'\n[truncated]');
assert(JSON.stringify(capped).includes('\\ud83d'));
fake.state.snapshotPrefix = '';

const interaction = await runtime.interact(workspace, {
  sessionId,
  tabId: firstTabId,
  interaction: 'click',
  target: { by: 'role', value: 'button', name: 'Save' },
  work_id: context.taskId
}, context);
assert.equal(interaction.interaction, 'click');

const handoff = await runtime.handoff(workspace, { sessionId, tabId: firstTabId, reason: 'mfa', work_id: context.taskId }, context);
assert.equal(handoff.status, 'user_input_required');
assert.equal(handoff.handoff?.reason, 'mfa');
assert.deepEqual(fake.state.controlChanges.at(-1), { owner: 'user', reason: 'mfa' });
const popup = await fake.state.drivers.at(-1).createPage();
const popupTabs = await runtime.listTabs(workspace, { sessionId, work_id: context.taskId }, context);
assert.equal(popupTabs.count, 2, 'website-created pages must appear while the user owns the browser');
const popupTabId = popupTabs.tabs.find(tab => tab.tabId !== firstTabId).tabId;
await assert.rejects(
  () => runtime.snapshot(workspace, { sessionId, tabId: popupTabId, work_id: context.taskId }, context),
  error => error?.code === 'BROWSER_USER_CONTROL_ACTIVE',
  'new popup tabs must inherit the session handoff boundary'
);
for (const blocked of [
  () => runtime.snapshot(workspace, { sessionId, tabId: firstTabId, work_id: context.taskId }, context),
  () => runtime.screenshot(workspace, { sessionId, tabId: firstTabId, work_id: context.taskId }, context),
  () => runtime.interact(workspace, { sessionId, tabId: firstTabId, interaction: 'click', target: { by: 'text', value: 'Continue' }, work_id: context.taskId }, context)
]) {
  await assert.rejects(blocked, error => error?.code === 'BROWSER_USER_CONTROL_ACTIVE');
}
const handoffVisits = fake.state.navigateCount;
await assert.rejects(
  () => runtime.navigate(workspace,{sessionId,tabId:popupTabId,url:'http://127.0.0.1:3000/denied',work_id:context.taskId},context),
  {code:'BROWSER_USER_CONTROL_ACTIVE'}
);
assert.equal(fake.state.navigateCount,handoffVisits);
const resumed = await runtime.resume(workspace, { sessionId, work_id: context.taskId }, context);
assert.equal(resumed.status, 'ready');
const onActive = await runtime.navigate(workspace,{sessionId,url:'http://127.0.0.1:3000/current',work_id:context.taskId},context);
assert.equal(onActive.tabId,popupTabId);
assert.equal(onActive.activeTabId,popupTabId);
const explicit = await runtime.navigate(workspace,{sessionId,tabId:firstTabId,
  url:'http://127.0.0.1:3000/explicit',work_id:context.taskId},context);
assert.equal(explicit.url,'http://127.0.0.1:3000/explicit');
assert.equal(explicit.tabId,firstTabId);
assert.equal(explicit.activeTabId,firstTabId);
assert.equal(resumed.handoff, null);
assert.deepEqual(fake.state.controlChanges.at(-1), { owner: 'ai', reason: '' });
await runtime.closeTab(workspace, { sessionId, tabId: popupTabId, work_id: context.taskId }, context);
assert.equal(popup.isClosed, true);

const expiringHandoff = await runtime.handoff(workspace, { sessionId, tabId: firstTabId, reason: 'sign_in', work_id: context.taskId }, context);
assert.ok(Date.parse(expiringHandoff.handoff?.expiresAt || '') - Date.parse(expiringHandoff.handoff?.startedAt || '') === BROWSER_HANDOFF_TTL_MS,
  'runtime handoff state must retain its short-lived local expiry');
const realDateNow = Date.now;
Date.now = () => Date.parse(expiringHandoff.handoff.expiresAt) + 1;
try {
  await assert.rejects(
    () => runtime.resume(workspace, { sessionId, work_id: context.taskId }, context),
    error => error?.code === 'BROWSER_HANDOFF_EXPIRED'
  );
  const refreshedHandoff = await runtime.handoff(workspace, { sessionId, tabId: firstTabId, reason: 'sign_in', work_id: context.taskId }, context);
  assert.ok(Date.parse(refreshedHandoff.handoff?.expiresAt || '') > Date.parse(expiringHandoff.handoff?.expiresAt || ''),
    'requesting a new handoff after expiry must create a fresh resumable window');
} finally {
  Date.now = realDateNow;
}
await runtime.resume(workspace, { sessionId, work_id: context.taskId }, context);

const screenshot = await runtime.screenshot(workspace, { sessionId, tabId: firstTabId, work_id: context.taskId }, context);
assert.equal(screenshot.image.mimeType, 'image/png');

const second = await runtime.openTab(workspace, {
  sessionId,
  url: 'https://intranet.example.test/second',
  work_id: context.taskId
}, context);
assert.notEqual(second.tabId, firstTabId);
const tabs = await runtime.listTabs(workspace, { sessionId, work_id: context.taskId }, context);
assert.equal(tabs.count, 2);
assert.deepEqual(tabs.tabs.map(tab => [tab.tabId,tab.active,tab.url]), [
  [firstTabId,false,explicit.url], [second.tabId,true,second.url]
]);
await assert.rejects(() => runtime.listTabs(workspace, {sessionId}, {taskId:'foreign-work'}),
  {code:'BROWSER_SESSION_TASK_MISMATCH'});

await runtime.closeTab(workspace, { sessionId, tabId: second.tabId, work_id: context.taskId }, context);
assert.equal((await runtime.listTabs(workspace, { sessionId, work_id: context.taskId }, context)).count, 1);

// One real registry lease may close only its own exact page. A driver
// refusal retains the same tab; closing the final tab does not stop a session.
{
  const owned = createFakeBrowserHarness();
  const r = createBrowserRuntime({launch:owned.launch,getProfileConfig:() => ({stateDir})});
  const caller = {taskId:'work_tab_close'};
  const first = await r.start(workspace,{profile:'ephemeral',url:'http://127.0.0.1:3000/close-first'},caller);
  const scope = {sessionId:first.sessionId,work_id:caller.taskId};
  const last = await r.openTab(workspace,{...scope,url:'http://127.0.0.1:3000/close-active'},caller);
  await assert.rejects(r.closeTab({alias:'other'},{...scope,tabId:last.tabId},caller),
    {code:'BROWSER_SESSION_WORKSPACE_MISMATCH'});
  await assert.rejects(r.closeTab(workspace,{...scope,work_id:'work_other'},{taskId:'work_other'}),
    {code:'BROWSER_SESSION_TASK_MISMATCH'});
  await r.handoff(workspace,{...scope,tabId:last.tabId,reason:'user_input'},caller);
  await assert.rejects(r.closeTab(workspace,scope,caller),{code:'BROWSER_USER_CONTROL_ACTIVE'});
  await r.resume(workspace,scope,caller);
  assert.equal(owned.state.pageCloseCount,0);
  owned.state.failNextPageClose = true;
  await assert.rejects(r.closeTab(workspace,scope,caller), /simulated page close failure/);
  assert.equal((await r.listTabs(workspace,scope,caller)).count,2);
  const barrier = Promise.withResolvers();
  owned.state.pageCloseBarrier = barrier.promise;
  const pending = r.closeTab(workspace,scope,caller); // implicit active tab
  await assert.rejects(r.closeTab(workspace,{...scope,tabId:last.tabId},caller),{code:'BROWSER_TAB_CLOSING'});
  barrier.resolve();
  assert.deepEqual(await pending,{ok:true,workspace:'repo',action:'close_tab',status:'closed',
    tabId:last.tabId,sessionId:first.sessionId,activeTabId:first.tabId,profile:'ephemeral',handoff:null});
  assert.equal(owned.state.pageCloseCount,2);
  assert.equal(owned.state.drivers[0].pages[0].isClosed,false);
  assert.equal((await r.closeTab(workspace,scope,caller)).activeTabId,'');
  assert.equal((await r.listTabs(workspace,scope,caller)).count,0);
  assert.equal(r.activeSessionCount(),1);
  await assert.rejects(r.closeTab(workspace,scope,caller),{code:'BROWSER_TAB_NOT_FOUND'});
  await r.shutdown();
}

const capacityTabs = [];
for (let index = 0; index < 7; index += 1) {
  capacityTabs.push(await runtime.openTab(workspace, {
    sessionId,
    url: `https://intranet.example.test/capacity-${index}`,
    work_id: context.taskId
  }, context));
}
assert.equal((await runtime.listTabs(workspace, { sessionId, work_id: context.taskId }, context)).count, 8);
const fullDriver = fake.state.drivers.at(-1);
fullDriver.emitPage(fullDriver.pages[0]);
assert.equal(fullDriver.pages[0].isClosed, false, 'duplicate registration at capacity must not close a tracked page');
const overflowPopup = await fullDriver.createPage();
assert.equal(overflowPopup.isClosed, true, 'website popups must obey the same tab limit');
assert.equal((await runtime.listTabs(workspace, { sessionId, work_id: context.taskId }, context)).count, 8);
await assert.rejects(
  () => runtime.openTab(workspace, { sessionId, url: 'https://intranet.example.test/overflow', work_id: context.taskId }, context),
  error => error?.code === 'BROWSER_TAB_LIMIT'
);
await runtime.closeTab(workspace, { sessionId, tabId: capacityTabs[0].tabId, work_id: context.taskId }, context);
const replacementTab = await runtime.openTab(workspace, { sessionId, url: 'https://intranet.example.test/replacement', work_id: context.taskId }, context);
assert.match(replacementTab.tabId, /^tab_/);

await assert.rejects(
  () => runtime.navigate(workspace, { sessionId, url: 'javascript:alert(1)', work_id: context.taskId }, context),
  /http or https/i
);

fake.state.timeoutInteraction = true;
await assert.rejects(
  () => runtime.interact(workspace, {
    sessionId,
    interaction: 'click',
    target: { by: 'text', value: 'Never appears' },
    timeoutMs: 100,
    work_id: context.taskId
  }, context),
  /Timeout/i
);
fake.state.timeoutInteraction = false;

fake.state.pendingSnapshot = true;
const controller = new AbortController();
const cancelledSnapshot = runtime.snapshot(
  workspace,
  { sessionId, work_id: context.taskId },
  context,
  { signal: controller.signal }
);
controller.abort(new Error('cancel unit operation'));
await assert.rejects(cancelledSnapshot, error => error?.code === 'BROWSER_OPERATION_CANCELLED');
fake.state.pendingSnapshot = false;

fake.disconnectLatest();
assert.equal(runtime.activeSessionCount(), 0, 'browser disconnect must invalidate the session');
await assert.rejects(
  () => runtime.snapshot(workspace, { sessionId, work_id: context.taskId }, context),
  error => error?.code === 'BROWSER_SESSION_NOT_FOUND'
);

const recovered = await runtime.start(workspace, { url: 'http://127.0.0.1:3000/recovered', work_id: context.taskId }, context);
assert.equal(recovered.ok, true, 'a new session must be startable after browser failure');
assert.equal(runtime.activeSessionCount(), 1);

const cleaned = await runtime.stopSessionsForTask(context.taskId);
assert.equal(cleaned.stopped, 0, 'task completion releases the persistent browser rather than closing it');
assert.equal(runtime.activeSessionCount(), 1);
await assert.rejects(
  () => runtime.snapshot(workspace, { sessionId: recovered.sessionId, work_id: context.taskId }, context),
  error => error?.code === 'BROWSER_SESSION_REQUIRES_START'
);
const nextTask = { taskId: 'work_browser_followup' };
const reused = await runtime.start(workspace, { work_id: nextTask.taskId }, nextTask);
assert.equal(reused.sessionId, recovered.sessionId, 'the following task must automatically reuse the saved browser');
assert.equal(reused.reused, true);
await assert.rejects(
  () => runtime.start(workspace, { profile: 'ephemeral', work_id: nextTask.taskId }, nextTask),
  error => error?.code === 'BROWSER_SESSION_ALREADY_ACTIVE',
  'an explicit private session must not quietly reuse a persistent session'
);
await assert.rejects(
  () => runtime.start(workspace, { work_id: 'work_browser_busy' }, { taskId: 'work_browser_busy' }),
  error => error?.code === 'BROWSER_SESSION_BUSY',
  'concurrent work cannot claim a leased browser'
);
await assert.rejects(
  () => runtime.start({ alias: 'other' }, { work_id: 'work_browser_foreign' }, { taskId: 'work_browser_foreign' }),
  error => error?.code === 'BROWSER_SESSION_WORKSPACE_MISMATCH',
  'browser profile reuse must not cross workspace boundaries'
);
const reuseStartArgs = { workspace: workspace.alias, action: 'start',
  url: 'http://127.0.0.1:3000/followup', work_id: nextTask.taskId };
const reusedWithNavigation = await runtime.start(workspace, reuseStartArgs, nextTask);
assert.equal(reusedWithNavigation.sessionId, reused.sessionId);
assert.equal(reusedWithNavigation.url, reuseStartArgs.url, 'reused browser start must honor a new requested URL');
const fullReuseStart = toolResult(reusedWithNavigation,false).structuredContent;
const compactReuseStart = toolResult(serializeConnectorResult({publicName:'relai_browser',
  operationName:'browser',action:'start',value:reusedWithNavigation,args:reuseStartArgs,
  workId:nextTask.taskId}),false).structuredContent;
for (const reply of [fullReuseStart,compactReuseStart]) {
  assert.equal(reply.reused,true);
  assert.equal(reply.profile,'persistent');
  assert(!Object.hasOwn(reply,'viewport'));
  await validateToolOutput({},'relai_browser',reuseStartArgs,reply);
}
await assert.rejects(() => validateToolOutput({},'relai_browser',reuseStartArgs,
  {...fullReuseStart,reused:'true'}),/Output validation error/);
await assert.rejects(() => validateToolOutput({},'relai_browser',reuseStartArgs,
  {...fullReuseStart,pty:true}),/Unexpected fields: pty/);
await assert.rejects(
  () => runtime.snapshot(workspace, { sessionId: reused.sessionId, work_id: context.taskId }, context),
  error => error?.code === 'BROWSER_SESSION_TASK_MISMATCH'
);
await runtime.handoff(workspace, { sessionId: reused.sessionId, reason: 'mfa', work_id: nextTask.taskId }, nextTask);
const handoffReleased = await runtime.stopSessionsForTask(nextTask.taskId);
assert.equal(handoffReleased.stopped, 0);
assert.equal((await runtime.resume(workspace, { sessionId: reused.sessionId, work_id: nextTask.taskId }, nextTask)).status, 'ready',
  'human input handoff must be releasable after the initiating task has completed');
const finalTask = { taskId: 'work_browser_final' };
const afterHandoff = await runtime.start(workspace, { work_id: finalTask.taskId }, finalTask);
assert.equal(afterHandoff.sessionId, reused.sessionId, 'released handoff must not strand an authenticated profile');
await runtime.stop(workspace, { sessionId: reused.sessionId, work_id: finalTask.taskId }, finalTask);

const ownerPrincipal = { clientId: 'browser-runtime-owner', subject: 'owner', authMode: 'test' };
const ownerContext = { taskId: 'work_browser_owned', principal: ownerPrincipal };
const owned = await runtime.start(workspace, { url: 'http://127.0.0.1:3000/owned', work_id: ownerContext.taskId }, ownerContext);
const navigationsBeforeOwnershipChecks = fake.state.navigateCount;
await assert.rejects(
  () => runtime.navigate({ alias: 'other' }, {
    sessionId: owned.sessionId,
    url: 'https://example.test/cross-workspace',
    work_id: ownerContext.taskId
  }, ownerContext),
  error => error?.code === 'BROWSER_SESSION_WORKSPACE_MISMATCH'
);
await assert.rejects(
  () => runtime.navigate(workspace, {
    sessionId: owned.sessionId,
    url: 'https://example.test/cross-principal',
    work_id: ownerContext.taskId
  }, { ...ownerContext, principal: { clientId: 'browser-runtime-other', subject: 'other', authMode: 'test' } }),
  error => error?.code === 'BROWSER_SESSION_PRINCIPAL_MISMATCH'
);
await assert.rejects(
  () => runtime.navigate(workspace, {
    sessionId: owned.sessionId,
    url: 'https://example.test/cross-task',
    work_id: 'work_browser_other'
  }, { taskId: 'work_browser_other', principal: ownerPrincipal }),
  error => error?.code === 'BROWSER_SESSION_TASK_MISMATCH'
);
assert.equal(fake.state.navigateCount, navigationsBeforeOwnershipChecks, 'ownership failures must occur before browser navigation');
await runtime.stop(workspace, { sessionId: owned.sessionId, work_id: ownerContext.taskId }, ownerContext);
await assert.rejects(
  () => runtime.snapshot(workspace, { sessionId: owned.sessionId, work_id: ownerContext.taskId }, ownerContext),
  error => error?.code === 'BROWSER_SESSION_NOT_FOUND'
);

const privateStart = {workspace:workspace.alias,action:'start',url:'http://127.0.0.1:3000/a?value=%E2%98%83#first',profile:'ephemeral'};
const tasklessA = await runtime.start(workspace, privateStart, {});
const privateSecondUrl = 'http://127.0.0.1:3000/a/deeper?value=%2F#second';
const privateSecond = await runtime.openTab(workspace,{sessionId:tasklessA.sessionId,url:privateSecondUrl},{});
const browserConnector = (action,value,args) => toolResult(serializeConnectorResult({
  publicName:'relai_browser',operationName:'browser',action,value,args
}),false).structuredContent;
assert.equal(toolResult(tasklessA,false).structuredContent.profile,'ephemeral');
const compactStart = browserConnector('start',tasklessA,privateStart);
assert.equal(compactStart.sessionId,tasklessA.sessionId);
assert(!Object.hasOwn(compactStart,'profile') && !Object.hasOwn(compactStart,'url'));
const privateArgs = {workspace:workspace.alias,action:'tabs',sessionId:tasklessA.sessionId};
const fullTabs = toolResult(await runtime.listTabs(workspace,privateArgs,{}),false).structuredContent;
const compactTabs = browserConnector('tabs',fullTabs,privateArgs);
assert.equal(fullTabs.handoff,null);
assert(!Object.hasOwn(compactTabs,'handoff'));
for (const reply of [fullTabs,compactTabs]) {
  assert.deepEqual([reply.workspace,reply.action,reply.sessionId,reply.activeTabId,reply.profile,reply.count],
    [workspace.alias,'tabs',tasklessA.sessionId,privateSecond.tabId,'ephemeral',2]);
  assert.deepEqual(reply.tabs.map(row => [row.tabId,row.active,row.url,row.title]),[
    [tasklessA.tabId,false,privateStart.url,'Tab 2'],[privateSecond.tabId,true,privateSecondUrl,'Tab 2']
  ]);
  await validateToolOutput({},'relai_browser',privateArgs,reply);
}
const confirmArgs = {...privateArgs,action:'resume'};
const handArgs = {...privateArgs,action:'handoff',tabId:privateSecond.tabId,reason:'user_input'};
const fullHandoff = toolResult(await runtime.handoff(workspace,handArgs,{}),false).structuredContent;
for (const reply of [fullHandoff,browserConnector('handoff',fullHandoff,handArgs)]) {
  assert.deepEqual([reply.sessionId,reply.tabId,reply.status,reply.handoff?.active,reply.handoff?.reason],
    [tasklessA.sessionId,privateSecond.tabId,'user_input_required',true,'user_input']);
  await validateToolOutput({},'relai_browser',handArgs,reply);
}
await assert.rejects(runtime.snapshot(workspace,{...handArgs,action:'snapshot'},{}),{code:'BROWSER_USER_CONTROL_ACTIVE'});
const fullResume = toolResult(await runtime.resume(workspace,confirmArgs,{}),false).structuredContent;
const compactResume = browserConnector('resume',fullResume,confirmArgs);
assert.equal(fullResume.handoff,null);
assert(!Object.hasOwn(compactResume,'handoff'));
for (const reply of [fullResume,compactResume]) {
  assert.deepEqual([reply.workspace,reply.action,reply.sessionId,reply.activeTabId,reply.profile,reply.status],
    [workspace.alias,'resume',tasklessA.sessionId,privateSecond.tabId,'ephemeral','ready']);
  await validateToolOutput({},'relai_browser',confirmArgs,reply);
}
const refused = await runtime.listTabs({alias:'other'},{...privateArgs,workspace:'other'},{}).then(
  () => assert.fail('Stock Browser Tabs exposed another workspace'),
  error => toolResult(serializeToolError('relai_browser',error),true));
assert.equal(refused.structuredContent.errorCode,'BROWSER_SESSION_WORKSPACE_MISMATCH');
assert(!JSON.stringify(refused).includes(tasklessA.sessionId)
  && !JSON.stringify(refused).includes(privateStart.url) && !JSON.stringify(refused).includes(privateSecondUrl));
// Compare the same first/last close and stale ID that the installed
// stdio and compact HTTP probes use against the stock public serializers.
for (const [tabId,activeTabId] of [[privateSecond.tabId,tasklessA.tabId],[tasklessA.tabId,'']]) {
  const args = {...privateArgs,action:'close_tab',tabId};
  const full = toolResult(await runtime.closeTab(workspace,args,{}),false).structuredContent;
  const compact = browserConnector('close_tab',full,args);
  assert.equal(full.handoff,null);
  assert(!Object.hasOwn(compact,'handoff'));
  for (const reply of [full,compact]) {
    assert.deepEqual([reply.workspace,reply.action,reply.sessionId,reply.tabId,reply.activeTabId,reply.profile,reply.status],
      [workspace.alias,'close_tab',tasklessA.sessionId,tabId,activeTabId,'ephemeral','closed']);
    await validateToolOutput({},'relai_browser',args,reply);
  }
}
await assert.rejects(runtime.closeTab(workspace,{...privateArgs,action:'close_tab',tabId:tasklessA.tabId},{}),
  {code:'BROWSER_TAB_NOT_FOUND'});
const reopened = await runtime.openTab(workspace,{...privateArgs,action:'open_tab',url:privateStart.url},{});
assert(reopened.tabId === reopened.activeTabId && ![tasklessA.tabId,privateSecond.tabId].includes(reopened.tabId));
const _tasklessB = await runtime.start(workspace, { url: 'http://127.0.0.1:3000/b', profile: 'ephemeral' }, {});
assert.equal(runtime.activeSessionCount(), 2);
const shutdown = await runtime.shutdown();
assert.equal(shutdown.stopped, 2);
assert.equal(runtime.activeSessionCount(), 0);
assert.ok(fake.state.closeCount >= 3);

fake.state.failNextLaunch = true;
await assert.rejects(() => runtime.start(workspace, { url: 'http://127.0.0.1:3000/fail' }, {}), /simulated launch failure/);
const afterFailure = await runtime.start(workspace, { url: 'http://127.0.0.1:3000/after-failure' }, {});
assert.equal(afterFailure.ok, true);
await runtime.stop(workspace, { sessionId: afterFailure.sessionId }, {});

await assert.rejects(
  () => runtime.status({ alias: 'other' }, { sessionId: tasklessA.sessionId }, {}),
  error => error?.code === 'BROWSER_SESSION_NOT_FOUND'
);

{
  const closingFake = createFakeBrowserHarness();
  const closingRuntime = createBrowserRuntime({ launch: closingFake.launch, getProfileConfig: () => ({ stateDir: path.join(temp, 'closing-state') }) });
  const owner = { taskId: 'work_closing' };
  const session = await closingRuntime.start(workspace, {}, owner);
  const closeBarrier = Promise.withResolvers();
  closingFake.state.closeBarrier = closeBarrier.promise;
  const firstStop = closingRuntime.stop(workspace, { sessionId: session.sessionId }, owner);
  const secondStop = closingRuntime.stop(workspace, { sessionId: session.sessionId }, owner);
  await assert.rejects(() => closingRuntime.start(workspace, {}, { taskId: 'work_other' }), error => ['BROWSER_PROFILE_ALREADY_ACTIVE', 'BROWSER_SESSION_BUSY'].includes(error?.code));
  await assert.rejects(() => closingRuntime.clearProfile(workspace, {}, owner), error => ['BROWSER_PROFILE_ALREADY_ACTIVE', 'BROWSER_SESSION_BUSY'].includes(error?.code));
  await assert.rejects(() => closingRuntime.snapshot(workspace, { sessionId: session.sessionId }, owner), error => error?.code === 'BROWSER_SESSION_CLOSING');
  closeBarrier.resolve();
  assert.equal((await firstStop).ok, true);
  assert.equal((await secondStop).ok, true);
  assert.equal(closingFake.state.closeCount, 1, 'concurrent stops must share one driver teardown');
  assert.equal(closingRuntime.activeSessionCount(), 0);
  closingFake.state.closeBarrier = null;
  const replacement = await closingRuntime.start(workspace, {}, owner);
  closingFake.state.failNextClose = true;
  const failedStop = await closingRuntime.stop(workspace, { sessionId: replacement.sessionId }, owner);
  assert.equal(failedStop.ok, false, 'driver close errors must be reported');
  assert.match(failedStop.error, /simulated close failure/);
  assert.equal(closingRuntime.activeSessionCount(), 1, 'failed close must preserve ownership for retry');
  await assert.rejects(() => closingRuntime.start(workspace, {}, { taskId: 'work_other' }), error => ['BROWSER_PROFILE_ALREADY_ACTIVE', 'BROWSER_SESSION_BUSY'].includes(error?.code));
  assert.equal((await closingRuntime.stop(workspace, { sessionId: replacement.sessionId }, owner)).ok, true);
  const shutdownSession = await closingRuntime.start(workspace, {}, owner);
  closingFake.state.failNextClose = true;
  await assert.rejects(() => closingRuntime.shutdown(), /Local browser cleanup failed/);
  assert.equal((await closingRuntime.status(workspace, { sessionId: shutdownSession.sessionId }, owner)).ok, true);
  await closingRuntime.shutdown();
}

for (const cleanup of ['shutdown', 'task']) {
  const pendingFake = createFakeBrowserHarness();
  const launchBarrier = Promise.withResolvers();
  pendingFake.state.launchBarrier = launchBarrier.promise;
  const pendingRuntime = createBrowserRuntime({ launch: pendingFake.launch, getProfileConfig: () => ({ stateDir: path.join(temp, `pending-${cleanup}`) }) });
  const owner = { taskId: `work_pending_${cleanup}` };
  const starting = assert.rejects(() => pendingRuntime.start(workspace, {}, owner), error => error?.code === 'BROWSER_OPERATION_CANCELLED');
  let cleaned = false;
  const cleaning = (cleanup === 'shutdown' ? pendingRuntime.shutdown() : pendingRuntime.stopSessionsForTask(owner.taskId))
    .then(result => { cleaned = true; return result; });
  await Promise.resolve();
  assert.equal(cleaned, false, 'cleanup must wait for pending startup resources');
  if (cleanup === 'shutdown') {
    await assert.rejects(() => pendingRuntime.start(workspace, {}, owner), error => error?.code === 'BROWSER_RUNTIME_SHUTTING_DOWN');
  } else {
    await assert.rejects(() => pendingRuntime.start(workspace, { profile: 'ephemeral' }, owner), error => error?.code === 'BROWSER_SESSION_CLOSING');
  }
  launchBarrier.resolve();
  await starting;
  await cleaning;
  assert.equal(pendingRuntime.activeSessionCount(), 0, 'a late launch must not resurrect a cleaned-up session');
  assert.equal(pendingFake.state.closeCount, 1, 'the late driver must be closed');
}

{
  const cancelledFake = createFakeBrowserHarness();
  const launchBarrier = Promise.withResolvers();
  const closeBarrier = Promise.withResolvers();
  cancelledFake.state.launchBarrier = launchBarrier.promise;
  cancelledFake.state.closeBarrier = closeBarrier.promise;
  const cancelledRuntime = createBrowserRuntime({ launch: cancelledFake.launch, getProfileConfig: () => ({ stateDir: path.join(temp, 'cancelled-launch') }) });
  const controller = new AbortController();
  const starting = assert.rejects(() => cancelledRuntime.start(workspace, {}, {}, { signal: controller.signal }), error => error?.code === 'BROWSER_OPERATION_CANCELLED');
  controller.abort(new Error('cancel pending launch'));
  await starting;
  let cleaned = false;
  const cleaning = cancelledRuntime.shutdown().then(() => { cleaned = true; });
  launchBarrier.resolve();
  for (let turn = 0; turn < 4; turn += 1) await Promise.resolve();
  assert.equal(cleaned, false, 'shutdown must await late cleanup after the caller has observed cancellation');
  closeBarrier.resolve();
  await cleaning;
  assert.equal(cancelledFake.state.closeCount, 1);
  assert.equal(cancelledRuntime.activeSessionCount(), 0);
}

for (const cleanup of ['task', 'shutdown']) {
  const immediateFake = createFakeBrowserHarness();
  const immediateRuntime = createBrowserRuntime({ launch: immediateFake.launch, getProfileConfig: () => ({ stateDir: path.join(temp, `immediate-${cleanup}`) }) });
  const owner = { taskId: `work_immediate_${cleanup}` };
  const session = await immediateRuntime.start(workspace, { profile: 'ephemeral' }, owner);
  const closeBarrier = Promise.withResolvers();
  immediateFake.state.closeBarrier = closeBarrier.promise;
  const cleaning = cleanup === 'task' ? immediateRuntime.stopSessionsForTask(owner.taskId) : immediateRuntime.shutdown();
  await assert.rejects(() => immediateRuntime.snapshot(workspace, { sessionId: session.sessionId }, owner),
    error => error?.code === 'BROWSER_SESSION_NOT_FOUND', 'terminal cleanup must revoke public use before its first asynchronous continuation');
  await assert.rejects(() => immediateRuntime.resume(workspace, { sessionId: session.sessionId }, owner),
    error => error?.code === 'BROWSER_RESUME_SCOPE_CHANGED', 'Resume cannot acquire control during browser cleanup');
  closeBarrier.resolve();
  await cleaning;
  assert.equal(immediateRuntime.activeSessionCount(), 0);
}

for (const cancellation of ['caller', 'shutdown']) {
  const lateFake = createFakeBrowserHarness();
  const launchBarrier = Promise.withResolvers();
  lateFake.state.launchBarrier = launchBarrier.promise;
  lateFake.state.failClose = true;
  const lateRuntime = createBrowserRuntime({ launch: lateFake.launch, getProfileConfig: () => ({ stateDir: path.join(temp, `failed-late-${cancellation}`) }) });
  const controller = new AbortController();
  const starting = assert.rejects(() => lateRuntime.start(workspace, {}, {}, { signal: controller.signal }),
    error => cancellation === 'caller' ? error?.code === 'BROWSER_OPERATION_CANCELLED' : /simulated close failure/.test(error.message));
  let cleaning;
  if (cancellation === 'caller') {
    controller.abort(new Error('cancel late failing driver'));
    await starting;
  } else {
    cleaning = assert.rejects(() => lateRuntime.shutdown(), /Local browser cleanup failed/);
  }
  launchBarrier.resolve();
  await starting;
  if (cleaning) await cleaning;
  else await new Promise(resolve => setImmediate(resolve));
  assert.equal(lateRuntime.activeSessionCount(), 1, 'a late driver with failed cleanup must retain a retryable owner');
  await assert.rejects(() => lateRuntime.start(workspace, {}, {}), error => ['BROWSER_PROFILE_ALREADY_ACTIVE', 'BROWSER_SESSION_BUSY'].includes(error?.code));
  await assert.rejects(() => lateRuntime.clearProfile(workspace, {}, {}), error => ['BROWSER_PROFILE_ALREADY_ACTIVE', 'BROWSER_SESSION_BUSY'].includes(error?.code));
  lateFake.state.failClose = false;
  await lateRuntime.shutdown();
  assert.equal(lateRuntime.activeSessionCount(), 0, 'later shutdown must finish retained late-driver cleanup');
}

fs.rmSync(temp, { recursive: true, force: true, maxRetries: 5, retryDelay: 20 });
console.log('Local browser runtime lifecycle, persistent defaults, user handoff, tabs, cancellation, failure recovery, active ownership boundaries, and cleanup passed.');

function createFakeBrowserHarness() {
  const state = {
    closeCount: 0,
    pageCloseCount: 0,
    failNextPageClose: false,
    pageCloseBarrier: null,
    failNextLaunch: false,
    failNextClose: false,
    failClose: false,
    launchBarrier: null,
    closeBarrier: null,
    timeoutInteraction: false,
    pendingSnapshot: false,
    snapshotPrefix: '',
    navigateCount: 0,
    launchOptions: [],
    controlChanges: [],
    drivers: []
  };

  async function launch(options = {}) {
    state.launchOptions.push(options);
    if (state.launchBarrier) await state.launchBarrier;
    if (state.failNextLaunch) {
      state.failNextLaunch = false;
      throw new Error('simulated launch failure');
    }
    let disconnected = null;
    let pageCreated = null;
    let pageCounter = 0;
    const pages = [];
    const driver = {
      browserProduct: 'Fake Local Chromium',
      pages,
      onPageCreated(listener) { pageCreated = listener; },
      emitPage(page, active = true) { pageCreated?.(page, active); },
      async createPage() {
        pageCounter += 1;
        let url = 'about:blank';
        let closed = null;
        let isClosed = false;
        let crashed = null;
        const page = {
          async describe() { return { url, title: `Tab ${pageCounter}` }; },
          async navigate(next) { state.navigateCount += 1; url = next; return { url, title: `Tab ${pageCounter}`, statusCode: 200 }; },
          async snapshot(_timeoutMs, detail = 'semantic', _signal, maxUnits) {
            if (state.pendingSnapshot) return new Promise(() => {});
            return {url,title:`Tab ${pageCounter}`,detail,
              snapshotPrefix:(state.snapshotPrefix || `snapshot:${url}`).slice(0,maxUnits)};
          },
          async interact(args) {
            if (state.timeoutInteraction) throw new Error('Timeout 100ms exceeded.');
            return { url, interaction: args.interaction, target: args.target };
          },
          async screenshot() {
            return { url, image: { mimeType: 'image/png', data: 'ZmFrZQ==', bytes: 4, width: 800, height: 600 } };
          },
          get isClosed() { return isClosed; },
          async close() {
            state.pageCloseCount++;
            if (state.pageCloseBarrier) await state.pageCloseBarrier;
            if (state.failNextPageClose) {
              state.failNextPageClose = false;
              throw new Error('simulated page close failure');
            }
            isClosed = true;
            closed?.();
          },
          onClosed(listener) { closed = listener; },
          onCrashed(listener) { crashed = listener; },
          crash() { crashed?.(); }
        };
        pages.push(page);
        pageCreated?.(page, true);
        return page;
      },
      async close() {
        state.closeCount += 1;
        if (state.closeBarrier) await state.closeBarrier;
        if (state.failClose || state.failNextClose) {
          state.failNextClose = false;
          throw new Error('simulated close failure');
        }
      },
      onDisconnected(listener) { disconnected = listener; },
      async setControl(owner, reason = '') { state.controlChanges.push({ owner, reason }); },
      disconnect() { disconnected?.(); }
    };
    state.drivers.push(driver);
    return driver;
  }

  return {
    state,
    launch,
    disconnectLatest() { state.drivers.at(-1)?.disconnect(); }
  };
}
