import assert from 'node:assert/strict';
import { EventEmitter } from 'node:events';
import { createPlaywrightBrowserDriver } from '../src/browser/playwrightBrowserDriver.ts';

import {
  configureBrowserNativeBridge,
  dispatchBrowserNativeEvent,
  launchBrowserDriver
} from '../src/browser/browserDriver.ts';

const calls = [];
const bridge = async payload => {
  calls.push(payload);
  switch (payload.action) {
    case 'start':
      return { nativeSessionId: 'embedded_browser_abcdefghijklmnop', browserProduct: 'Embedded Test Chromium' };
    case 'open_page':
      return { nativePageId: 'embedded_page_abcdefghijklmnop' };
    case 'describe':
      return { ok: true, nativeSessionId: 'embedded_browser_abcdefghijklmnop', nativePageId: 'embedded_page_abcdefghijklmnop', url: 'https://example.test/', title: 'Example', loading: false };
    case 'navigate':
      return { ok: true, nativeSessionId: 'embedded_browser_abcdefghijklmnop', nativePageId: 'embedded_page_abcdefghijklmnop', url: payload.url, title: 'Navigated', loading: true };
    case 'close_page':
    case 'close_session':
      return { ok: true };
    default:
      return { url: 'https://example.test/' };
  }
};

configureBrowserNativeBridge(bridge);
try {
  const controller = new AbortController();
  const driver = await launchBrowserDriver({
    viewport: { width: 1280, height: 720 },
    ignoreHTTPSErrors: true,
    profileDirectory: 'C:/profiles/test',
    signal: controller.signal
  });
  assert.equal(driver.browserProduct, 'Embedded Test Chromium');
  assert.deepEqual(calls[0], {
    action: 'start',
    viewport: { width: 1280, height: 720 },
    ignoreHTTPSErrors: true,
    profileDirectory: 'C:/profiles/test'
  });

  const page = await driver.createPage(controller.signal);
  const described = await page.describe(controller.signal);
  assert.equal(described.url, 'https://example.test/');
  assert.equal(Object.hasOwn(described, 'loading'), false, 'native loading state must not leak into the public browser result');
  assert.equal(Object.hasOwn(described, 'nativeSessionId'), false, 'native session identifiers must not leak into the public browser result');
  const navigated = await page.navigate('https://example.test/next', 5000, controller.signal);
  assert.equal(navigated.url, 'https://example.test/next');
  assert.equal(Object.hasOwn(navigated, 'loading'), false);

  let websitePage = null;
  let websitePageActive = null;
  driver.onPageCreated?.((created, active) => {
    websitePage = created;
    websitePageActive = active;
  });
  dispatchBrowserNativeEvent({
    resource: 'browser',
    type: 'page_opened',
    nativeSessionId: 'embedded_browser_abcdefghijklmnop',
    nativePageId: 'embedded_page_websitecreated1234',
    active: false
  });
  assert.ok(websitePage, 'website-created native pages must become service-side browser page proxies');
  assert.equal(websitePageActive, false);
  await websitePage.describe(controller.signal);
  assert.ok(calls.some(call => call.action === 'describe' && call.nativePageId === 'embedded_page_websitecreated1234'), 'website-created page proxies must target the originating native page');

  let crashed = 0;
  page.onCrashed(() => { crashed += 1; });
  dispatchBrowserNativeEvent({
    resource: 'browser',
    type: 'page_crashed',
    nativeSessionId: 'embedded_browser_abcdefghijklmnop',
    nativePageId: 'embedded_page_abcdefghijklmnop'
  });
  assert.equal(crashed, 1, 'native page crashes must invalidate the service-side page proxy');

  let disconnected = 0;
  driver.onDisconnected(() => { disconnected += 1; });
  dispatchBrowserNativeEvent({
    resource: 'browser',
    type: 'session_disconnected',
    nativeSessionId: 'embedded_browser_abcdefghijklmnop'
  });
  assert.equal(disconnected, 1, 'native session disconnects must invalidate the service-side browser proxy');

  await driver.close();
  assert.ok(calls.some(call => call.action === 'close_session'), 'closing the proxy must close the native session');
} finally {
  configureBrowserNativeBridge(null);
}


for (const failure of ['reject', 'negative-result']) {
  let failingAction = 'close_page';
  const fail = () => {
    if (failure === 'reject') throw new Error('fixture native close refused');
    return { ok: false, error: 'fixture native close refused' };
  };
  configureBrowserNativeBridge(async payload => payload.action === failingAction ? fail() : bridge(payload));
  try {
    const driver = await launchBrowserDriver({ viewport: { width: 1280, height: 720 }, ignoreHTTPSErrors: false });
    let page = await driver.createPage();
    let pageClosed = 0;
    let disconnected = 0;
    let created = 0;
    page.onClosed(() => { pageClosed += 1; });
    driver.onDisconnected(() => { disconnected += 1; });
    driver.onPageCreated(() => { created += 1; });

    await assert.rejects(() => page.close(), /fixture native close refused/);
    dispatchBrowserNativeEvent({ resource: 'browser', type: 'page_closed', nativePageId: 'embedded_page_abcdefghijklmnop' });
    assert.equal(pageClosed, 1, 'a failed page close must preserve its native event listener');
    failingAction = '';
    page = await driver.createPage();
    page.onClosed(() => { pageClosed += 1; });
    await page.close();
    dispatchBrowserNativeEvent({ resource: 'browser', type: 'page_closed', nativePageId: 'embedded_page_abcdefghijklmnop' });
    assert.equal(pageClosed, 1, 'successful page close must release its listener');

    failingAction = 'close_session';
    await assert.rejects(() => driver.close(), /fixture native close refused/);
    dispatchBrowserNativeEvent({ resource: 'browser', type: 'page_opened', nativeSessionId: 'embedded_browser_abcdefghijklmnop', nativePageId: 'embedded_page_retryevent123456' });
    assert.equal(created, 1, 'failed session close must retain page-registration events');
    dispatchBrowserNativeEvent({ resource: 'browser', type: 'session_disconnected', nativeSessionId: 'embedded_browser_abcdefghijklmnop' });
    assert.equal(disconnected, 1, 'failed session close must retain disconnect notification');

    failingAction = '';
    await driver.close();
    const replacement = await launchBrowserDriver({ viewport: { width: 1280, height: 720 }, ignoreHTTPSErrors: false });
    replacement.onDisconnected(() => { disconnected += 1; });
    replacement.onPageCreated(() => { created += 1; });
    await replacement.close();
    dispatchBrowserNativeEvent({ resource: 'browser', type: 'session_disconnected', nativeSessionId: 'embedded_browser_abcdefghijklmnop' });
    dispatchBrowserNativeEvent({ resource: 'browser', type: 'page_opened', nativeSessionId: 'embedded_browser_abcdefghijklmnop', nativePageId: 'embedded_page_retryevent123456' });
    assert.equal(disconnected, 1, 'successful session close must release disconnect notification');
    assert.equal(created, 1, 'successful session close must release page-registration events');
  } finally {
    configureBrowserNativeBridge(null);
  }
}



for (const eventOrder of ['before-result', 'after-result']) {
  const fixture = createPlaywrightFixture(eventOrder);
  const driver = createPlaywrightBrowserDriver(fixture.context, fixture.browser, { persistent: false, browserProduct: 'Fixture Chromium' });
  const observed = [];
  driver.onPageCreated((page, active) => observed.push({ page, active }));
  const explicit = await driver.createPage();
  if (eventOrder === 'after-result') fixture.context.emit('page', fixture.lastPage);
  assert.equal(observed.length, 1);
  assert.equal(observed[0].page, explicit, 'explicit createPage and context events must share exact wrapper identity');
  fixture.context.emit('page', fixture.lastPage);
  assert.equal(observed.length, 1, 'duplicate context events must not re-register a page');

  const popup = fixture.makePage('https://example.test/popup');
  fixture.context.emit('page', popup);
  assert.equal(observed.length, 2, 'Playwright popup events must reach the runtime registration callback');
  assert.equal(observed[1].active, true);
  assert.equal((await observed[1].page.describe()).url, 'https://example.test/popup');
  let closed = 0;
  observed[1].page.onClosed(() => { closed += 1; });
  await popup.close();
  assert.equal(closed, 1, 'popup close events must reach the same registered wrapper');

  fixture.failClose = true;
  await assert.rejects(() => driver.close(), /fixture context close failed/);
  assert.equal(fixture.context.listenerCount('page'), 1, 'failed close must retain registration until cleanup succeeds');
  fixture.context.emit('page', fixture.makePage('https://example.test/retained'));
  assert.equal(observed.length, 3);
  fixture.failClose = false;
  await driver.close();
  assert.equal(fixture.context.listenerCount('page'), 0);
  assert.equal(fixture.context.listenerCount('close'), 0);
  assert.equal(fixture.browser.listenerCount('disconnected'), 0);
  fixture.context.emit('page', fixture.makePage());
  assert.equal(observed.length, 3, 'closed fallback drivers must release popup callbacks');
}

{
  const fixture = createPlaywrightFixture('before-result');
  const driver = createPlaywrightBrowserDriver(fixture.context, undefined, { persistent: true, browserProduct: 'Persistent Fixture' });
  const early = fixture.makePage('https://example.test/early');
  const alreadyClosed = fixture.makePage('https://example.test/closed');
  fixture.context.emit('page', early);
  fixture.context.emit('page', alreadyClosed);
  await alreadyClosed.close();
  const observed = [];
  driver.onPageCreated(page => observed.push(page));
  assert.equal(observed.length, 1, 'pages opened before callback registration must be delivered unless already closed');
  assert.equal((await observed[0].describe()).url, 'https://example.test/early');
  let disconnected = 0;
  driver.onDisconnected(() => { disconnected += 1; });
  fixture.context.emit('close');
  assert.equal(disconnected, 1, 'persistent contexts must report disconnect even without a Browser object');
  assert.equal(fixture.context.listenerCount('page'), 0);
  driver.onPageCreated(page => observed.push(page));
  fixture.context.emit('page', fixture.makePage());
  assert.equal(observed.length, 1, 'disconnected fallback drivers must not restore registration listeners');
}

function createPlaywrightFixture(eventOrder) {
  const context = new EventEmitter();
  const browser = new EventEmitter();
  const fixture = {
    context,
    browser,
    failClose: false,
    lastPage: null,
    makePage(url = 'about:blank') {
      const page = new EventEmitter();
      let closed = false;
      Object.assign(page, {
        url: () => url,
        title: async () => 'Fixture page',
        frames: () => [],
        mainFrame: () => null,
        isClosed: () => closed,
        close: async () => { closed = true; page.emit('close'); }
      });
      return page;
    }
  };
  context.newPage = async () => {
    fixture.lastPage = fixture.makePage();
    if (eventOrder === 'before-result') context.emit('page', fixture.lastPage);
    return fixture.lastPage;
  };
  context.close = async () => {
    if (fixture.failClose) throw new Error('fixture context close failed');
    context.emit('close');
  };
  browser.close = async () => {};
  return fixture;
}

console.log('Embedded and Playwright browser driver lifecycle events passed.');

// Ordinary installed Upload uses the Playwright context's retained path,
// not the original workspace path or a size-limited FilePayload. No browser
// is launched here; these events are supplied by an inert bound driver.
if (process.platform === 'linux') {
  const {default:fs} = await import('node:fs');
  const {default:os} = await import('node:os');
  const {default:path} = await import('node:path');
  const {browserUploadSelector,stageBrowserUpload} = await import('../src/browser/browserUploadSource.js');
  const parent = fs.mkdtempSync(path.join(os.tmpdir(),'relai-browser-owned-upload-'));
  const stateDir = path.join(parent,'owner');
  const project = path.join(parent,'project');
  const secondary = path.join(parent,'secondary');
  for (const dir of [stateDir,project,secondary]) fs.mkdirSync(dir,{mode:0o700});
  const workspace = {alias:'fixture',path:project,sourcePaths:[project,secondary]};
  const signal = new AbortController().signal;
  let leaseChecks = 0, assigned = 0, installedPath, deliberatelyLoseAck = false;
  const driverPage = Object.assign(new EventEmitter(),{
    isClosed() { return false; },
    url() { return 'http://127.0.0.1:9123/inert'; },
    async title() { return 'Inert Upload'; },
    frames() { return []; },
    async close() { this.emit('close'); },
    locator(selector) {
      assert.equal(selector,'#fixture-upload');
      return {async setInputFiles(file,{timeout}) {
        assert.equal(timeout,850);
        assigned++;
        installedPath = file;
        if (deliberatelyLoseAck) throw new Error('inert lost acknowledgment');
      }};
    }
  });
  const executionContext = Object.assign(new EventEmitter(),{
    async newPage() { this.emit('page',driverPage); return driverPage; },
    async close() { this.emit('close'); }
  });
  const driver = createPlaywrightBrowserDriver(executionContext,undefined,{persistent:true,browserProduct:'inert'});
  const page = await driver.createPage();
  const stamp = file => {
    const info = fs.statSync(file,{bigint:true});
    return {bytes:Number(info.size),dev:String(info.dev),ino:String(info.ino),mtimeNs:String(info.mtimeNs),ctimeNs:String(info.ctimeNs)};
  };
  const stage = (label,file,info=stamp(file)) => stageBrowserUpload({stateDir},browserUploadSelector(workspace,label),info,signal,() => {leaseChecks++;});
  const nothing = () => assert.deepEqual(fs.readdirSync(stateDir),[]);
  try {
    const source = path.join(secondary,'large.bin');
    const size = 50 * 1024 * 1024 + 1;
    fs.writeFileSync(source,Buffer.from([71]),{mode:0o600});
    fs.truncateSync(source,size);
    const time = new Date('2025-01-01T00:00:45.123Z');
    fs.utimesSync(source,time,time);
    const alias = path.join(secondary,'selected.bin');
    fs.symlinkSync('large.bin',alias);
    await assert.rejects(stage('source:2/selected.bin',source,{...stamp(source),ino:'0'}),
      {code:'NATIVE_BROWSER_UPLOAD_UNAVAILABLE'});
    nothing();
    const held = await stage('source:2/selected.bin',source);
    assert.equal(path.basename(held.file),'selected.bin');
    assert.notEqual(held.file,alias);
    assert.deepEqual([fs.statSync(held.file).size,Math.trunc(fs.statSync(held.file).mtimeMs),fs.statSync(held.file).mode & 0o777],
      [size,Number(fs.statSync(source,{bigint:true}).mtimeNs / 1_000_000n),0o400]);
    deliberatelyLoseAck = true;
    await assert.rejects(page.uploadRetained({target:{by:'css',value:'#fixture-upload'}},held,850,signal,()=>{}),/inert lost acknowledgment/);
    assert.equal(installedPath,held.file);
    assert(leaseChecks > 0);
    // The context-owned File is unaffected by pathname replacement or a page event.
    fs.renameSync(source,path.join(secondary,'old.bin'));
    fs.writeFileSync(source,Buffer.from([72]),{mode:0o600});
    await page.close();
    const fd = fs.openSync(installedPath,'r');
    try {
      const byte = Buffer.alloc(1);
      assert.equal(fs.readSync(fd,byte,0,1,0),1);
      assert.equal(byte[0],71);
    } finally { fs.closeSync(fd); }
    assert.equal(fs.statSync(installedPath).size,size);
    await driver.close();
    assert(!fs.existsSync(installedPath));
    nothing();

    // The exact stock content predicate sees the checked descriptor, not
    // just its spelling. Hidden contents never reach the input adapter.
    const config = path.join(project,'.npmrc');
    const certificate = path.join(project,'public.pem');
    for (const [name,file,text] of [
      ['.npmrc',config,'color=false\n'],
      ['public.pem',certificate,'-----BEGIN CERTIFICATE-----\nINERT\n-----END CERTIFICATE-----\n']
    ]) {
      fs.writeFileSync(file,text,{mode:0o600});
      const snapshot = await stage(name,file);
      assert.equal(fs.readFileSync(snapshot.file,'utf8'),text);
      snapshot.dispose();
      nothing();
    }
    fs.writeFileSync(config,'_authToken=INERT-REFUSAL\n',{mode:0o600});
    await assert.rejects(stage('.npmrc',config),{code:'SENSITIVE_PATH_RESTRICTED'});
    fs.symlinkSync('.npmrc',path.join(project,'ordinary.txt'));
    await assert.rejects(stage('ordinary.txt',config),{code:'SENSITIVE_PATH_RESTRICTED'});
    assert.equal(assigned,1);
    nothing();
  } finally {
    await driver.close().catch(()=>{});
    fs.rmSync(parent,{recursive:true,force:true});
  }
}
