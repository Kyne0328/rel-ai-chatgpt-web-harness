// Only these separate ordinary package peers receive an X11 connection.
import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { createHash, randomBytes } from 'node:crypto';
import { once } from 'node:events';
import fs from 'node:fs';
import http from 'node:http';
import path from 'node:path';
import { createInterface } from 'node:readline';
import { setTimeout as delay } from 'node:timers/promises';
import { createHttpMcpSession } from './http-mcp.mjs';
import {
  observeInstalledExecutableDescriptors, startHttpTestServer, waitForInstalledStage2Dispatch, withHeadedHttpPeerDrain
} from './http-test-server.mjs';
import { headedBrowserLaunch, withInstalledReadFixture } from './installed-stdio-read-fixture.mjs';
import { checkInstalledComputerDisplays, enableFixtureDisplayReads } from './installed-computer-displays.mjs';
import { directUiChildren, disposableChrome } from './installed-checks.mjs';
import { exactPackageIdentity, verifyFiniteReadControl, withLeasedCanonicalOwner } from './installed-native-owner-lease.mjs';

async function withPrivateXvfb(root, body) {
  const home = fs.mkdtempSync(path.join(root, 'browser-x11-'));
  const authority = path.join(home, 'authority');
  const empty = path.join(home, 'uncredentialed');
  fs.writeFileSync(authority, '', { mode:0o600, flag:'wx' });
  fs.writeFileSync(empty, '', { mode:0o600, flag:'wx' });
  const owner = spawn('/usr/bin/xvfb-run', ['--auto-servernum', '--auth-file', authority,
    '--server-args=-screen 0 1280x900x24 -nolisten tcp',
    process.execPath, '-e', "process.stdout.write(process.env.DISPLAY + '\\n'); process.stdin.resume()"],
  { cwd:home, env:{ HOME:home, TMPDIR:home, PATH:'/usr/bin:/bin', LC_ALL:'C' },
    detached:true, stdio:['pipe','pipe','ignore'] });
  let failed = false, timedOut = false, socket, pin;
  owner.on('error', () => { failed = true; });
  owner.stdin.on('error', () => {});
  const closed = new Promise(resolve => owner.once('close', (status, signal) => resolve({status,signal})));
  const kill = signal => {
    if (owner.pid && owner.exitCode === null && owner.signalCode === null) {
      try { process.kill(-owner.pid, signal); } catch (error) { if (error.code !== 'ESRCH') throw error; }
    }
  };
  const reader = createInterface({ input:owner.stdout, crlfDelay:Infinity });
  const timeout = setTimeout(() => { timedOut = true; kill('SIGKILL'); }, 10_000);
  try {
    const {value:display} = await reader[Symbol.asyncIterator]().next();
    clearTimeout(timeout);
    assert(!failed && !timedOut && typeof display === 'string' && /^:[0-9]{1,5}$/.test(display),
      'Private Xvfb did not announce its local display.');
    const cookie = fs.lstatSync(authority);
    assert(cookie.isFile() && cookie.nlink === 1 && (cookie.mode & 0o777) === 0o600
      && cookie.uid === process.getuid() && cookie.size > 0 && cookie.size <= 4096,
    'Private Xvfb authorization was not confined to the fixture.');
    socket = path.join('/tmp/.X11-unix', 'X' + display.slice(1));
    pin = fs.lstatSync(socket,{bigint:true});
    assert(pin.isSocket() && pin.uid === BigInt(process.getuid()), 'Private Xvfb socket custody was invalid.');
    const environment = {DISPLAY:display, XAUTHORITY:authority};
    const probe = XAUTHORITY => spawnSync('/usr/bin/xdpyinfo', ['-display',display], {
      env:{HOME:home, PATH:'/usr/bin:/bin', LC_ALL:'C', DISPLAY:display, XAUTHORITY},
      timeout:3_000, stdio:'ignore'
    });
    const yes = probe(authority), no = probe(empty);
    assert(!yes.error && yes.status === 0 && !no.error && no.status === 1,
      'The private Xvfb display did not require its fixture cookie.');
    return await body(environment);
  } finally {
    clearTimeout(timeout);
    reader.close();
    owner.stdin.end();
    const stop = setTimeout(() => { timedOut = true; kill('SIGKILL'); }, 5_000);
    try {
      const ended = await closed;
      assert(!failed && !timedOut && ended.status === 0 && ended.signal === null,
        'Private Xvfb fixture did not exit cleanly.');
      // xvfb-run sends TERM but may exit before Xvfb removes its socket.
      // Wait only on the pinned inode; another CI display may reuse a name.
      const deadline = Date.now() + 3000;
      const ownsSocket = () => {
        if (!socket || !pin) return false;
        const current = fs.lstatSync(socket,{bigint:true,throwIfNoEntry:false});
        return current?.dev === pin.dev && current.ino === pin.ino;
      };
      while (ownsSocket() && Date.now() < deadline) await delay(10);
      assert(!ownsSocket(), 'Private Xvfb socket remained after shutdown.');
    } finally {
      clearTimeout(stop);
      fs.rmSync(home,{recursive:true,force:true});
    }
  }
}

async function checkBrowserTabs({workspace, wrongWorkspace, project, state, invoke, canonical, helperSha, serviceSha256, peer, transport, parent, home}) {
  const compact = transport === 'streamable-http';
  const navigateFrom = '/navigate-redirect?private=fixture', navigateTo = '/navigate-target?private=fixture';
  const route = { '/first': 'Installed tab one', '/second': 'Installed tab two',
    '/denied': 'Browser denied-route canary', '/stop-owned': 'Installed Stop destination',
    [navigateTo]: 'Installed Navigate destination' };
  const visits = [], generated = Buffer.from('Inert local browser download.\n');
  // Full-page capture is the scrollable document, not the headed viewport.
  // Both axes deliberately overflow; the exact hashed style is only on /first.
  const captureViewport = {width:800,height:600}, captureDocument = {width:1536,height:1536};
  const captureStyle = 'html,body,h1{margin:0;padding:0}main{width:' + captureDocument.width
    + 'px;height:' + captureDocument.height + 'px;overflow:hidden}';
  const captureCsp = "; style-src 'sha256-" + createHash('sha256').update(captureStyle).digest('base64') + "'";
  const report = 'reports/browser-download.txt';
  const digest = createHash('sha256').update(generated).digest('hex');
  assert(!fs.existsSync(path.join(project,'reports')));

  const uploadName = 'upload-note.txt', uploadBytes = Buffer.from('inert staged upload\n');
  const source = path.join(project,uploadName);
  const uploadScript = String.raw`const f=document.querySelector('#fixture-upload'),b=document.querySelector('#fixture-late');let held,assignments=0;f.addEventListener('change',()=>{held=f.files[0];document.title=++assignments===1&&held?.name==='upload-note.txt'&&held.size===20?'Assigned inert file':'Unexpected upload assignment';});b.addEventListener('click',async()=>{if(assignments===1&&await held?.text()==='inert staged upload\n'){document.title='Installed Navigate destination';b.id='verified-staged-input';}});`;
  const clickLabel = 'Increment fixture', clickedTitle = route[navigateTo] + ' | Fixture clicks 1';
  const clickScript = "let n=0;document.querySelector('#fixture-interact').addEventListener('click',()=>"
    + "{document.title='Installed Navigate destination | Fixture clicks '+(++n);});";
  const uploadCsp = "; script-src 'sha256-" + createHash('sha256').update(uploadScript).digest('base64')
    + "' 'sha256-" + createHash('sha256').update(clickScript).digest('base64') + "'";
  const uploads = () => fs.readdirSync(state).filter(name=>name.startsWith('browser-upload-'));
  assert.deepEqual(uploads(),[]);
  const page = http.createServer((req,res) => {
    if (req.method !== 'GET' || (!Object.hasOwn(route,req.url) && req.url !== navigateFrom && req.url !== '/go-second' && req.url !== '/fixture.txt')
      || req.socket.remoteAddress !== '127.0.0.1' || req.headers.host !== '127.0.0.1:' + page.address().port) {
      return res.writeHead(404,{Connection:'close'}).end();
    }
    visits.push(req.url);
    if (req.url === '/fixture.txt') {
      return res.writeHead(200,{'Content-Type':'text/plain','Content-Disposition':'attachment; filename="fixture.txt"',
        'Cache-Control':'no-store',Connection:'close'}).end(generated);
    }
    if (req.url === '/go-second') {
      return res.writeHead(302,{Location:'/second','Cache-Control':'no-store',Connection:'close'}).end();
    }
    if (req.url === navigateFrom) {
      return res.writeHead(302,{Location:navigateTo,'Cache-Control':'no-store',Connection:'close'}).end();
    }
    const capturePage = req.url === '/first', uploadPage = req.url === navigateTo;
    const captureMarkup = capturePage ? '<style>' + captureStyle + '</style>' : '';
    const controls = uploadPage ? '<input type="file" id="fixture-upload"><button id="fixture-late">Read inert file</button><script>'
      + uploadScript + '</script><button id="fixture-interact">' + clickLabel + '</button><script>' + clickScript + '</script>' : '';
    res.writeHead(200,{'Content-Type':'text/html; charset=utf-8',
      'Content-Security-Policy':"default-src 'none'; base-uri 'none'; form-action 'none'"
        + (capturePage ? captureCsp : '') + (uploadPage ? uploadCsp : ''),'Cache-Control':'no-store',Connection:'close'});
    const anchor = req.url === navigateTo
      ? '<a id="fixture-download" href="/fixture.txt" download="fixture.txt">Download</a>' : '';
    const heading = req.url === '/first' ? 'Browser semantic fixture Ω 🚀'
      : req.url === navigateTo ? 'Inert redirected fixture' : 'Browser layout fixture';
    const rows = req.url === '/second' ? Array.from({length:390},(_,i) =>
      '<button id="layout-row-' + String(i) + '-' + 'x'.repeat(180) + '" aria-label="Layout marker 🚀">Inert</button>').join('') : '';
    res.end('<!doctype html><title>' + route[req.url] + '</title>' + captureMarkup
      + '<main><h1>' + heading + '</h1>' + rows + anchor + controls + '</main>');
  });
  const seenProfiles = new Set();
  let sessionId, work, base;
  const call = (action,args) => invoke({name:'relai_browser',arguments:{workspace,action,
    ...(args.workspace && args.workspace !== workspace ? {} : {work_id:work}),...args}});
  const clean = reply => {
    assert(reply?.isError === false && reply.structuredContent?.ok === true, 'Installed Browser fixture call failed.');
    return reply.structuredContent;
  };
  const reject = (reply, code, tabId) => {
    const body = reply?.structuredContent;
    assert(reply?.isError === true && body?.ok === false && body.errorCode === code,
      'Installed Browser did not refuse the scoped request.');
    assert(!['tabs','tabId','activeTabId','sessionId','title','url','count','status','closeFailed','handoff','reason','profile','snapshot','frames','ordinal','statusCode','destination','timeoutMs']
      .some(key => Object.hasOwn(body,key))
      && !JSON.stringify(reply).includes(base) && (!tabId || !JSON.stringify(reply).includes(tabId)) && !JSON.stringify(reply).includes(sessionId) && !JSON.stringify(reply).includes(route['/first'])
      && !JSON.stringify(reply).includes(route['/second']), 'A refused Browser call disclosed browser data.');
  };
  const marks = () => [peer.launches.length,peer.stage2Frames.length];
  try {
    page.listen(0,'127.0.0.1');
    await once(page,'listening');
    base = 'http://127.0.0.1:' + page.address().port;
    const begin = async title => {
      const [child,start] = marks();
      const id = clean(await invoke({name:'relai_work',arguments:{
        action:'begin',workspace,mode:'normal',bootstrap:'none',title,
        steps:[{id:'browser',title:'Observe the attributed browser fixture.',status:'in_progress'}]
      }})).work_id;
      assert(typeof id === 'string' && /^[a-f0-9-]{36}$/.test(id),'The Browser fixture requires a planned Work.');
      // The stdio fixture consumes Begin's private frame before returning.
      if (compact) await waitForInstalledStage2Dispatch(peer.stage2Frames,start,{
        transport,routedBinding:'relai_work:begin',label:'Browser Work setup',correlations:peer.stage2Correlations});
      assert.deepEqual(peer.launches.slice(child),[true]);
      return id;
    };
    work = await begin('Headed Browser tab issuer');
    const foreign = await begin('Headed Browser tab negative scope');
    assert(work !== foreign,'Browser Open Tab requires a distinct foreign Work.');
    const firstChildren = directUiChildren(parent);
    const [setupLaunch,setupFrame] = marks();
    const left = clean(await call('start',{profile:'ephemeral',url:base + '/first',...captureViewport}));
    const setupDispatches = await waitForInstalledStage2Dispatch(peer.stage2Frames,setupFrame,{
      transport,routedBinding:'relai_browser:start',label:'Close Tab ephemeral Browser Start',
      correlations:peer.stage2Correlations});
    const setupPrograms = peer.launches.slice(setupLaunch);
    assert(setupPrograms[0] === true && setupPrograms.at(-1) === '/usr/bin/google-chrome'
      && setupPrograms.length <= 8 && setupPrograms.slice(1,-1).every(program => program === 'which'),
    'The Close Tab fixture must launch one pinned Start owner and one disposable Chrome.');
    sessionId = left.sessionId;
    const firstBrowser = disposableChrome(parent,firstChildren,home,{headless:false,seenProfiles});
    assert(typeof sessionId === 'string' && /^browser_[A-Za-z0-9_-]{32}$/.test(sessionId)
      && left.action === 'start' && left.workspace === workspace
      && (compact ? !Object.hasOwn(left,'profile') : left.profile === 'ephemeral'),
    'Browser Start did not produce the expected public session shape.');
    const openDispatches = [];
    const open = async (routeEntry,target) => {
      const [before,frame] = marks();
      const visitStart = visits.length;
      const tab = clean(await call('open_tab',{sessionId,url:base + routeEntry}));
      assert.deepEqual([tab.action,tab.workspace,tab.sessionId,tab.tabId,tab.profile,tab.title,tab.statusCode],
        ['open_tab',workspace,sessionId,tab.activeTabId,'ephemeral',route[target],200]);
      if (compact && routeEntry === target) {
        assert(!Object.hasOwn(tab,'url'),'Compact Browser Open Tab must omit the unchanged request URL.');
      } else {
        assert.equal(tab.url,base + target,'Browser Open Tab did not return the exact final URL.');
      }
      assert.deepEqual(visits.slice(visitStart),routeEntry === target ? [target] : [routeEntry,target],
        'Browser Open Tab did not make exactly the expected inert listener visit(s).');
      assert(/^tab_[A-Za-z0-9_-]{20,160}$/.test(tab.tabId)
        && (compact ? !Object.hasOwn(tab,'handoff') : tab.handoff === null)
        && !['destination','ordinal','browserOpenTabRequest'].some(key => Object.hasOwn(tab,key)),
      'The installed Open Tab did not return exactly the new active page and public metadata.');
      openDispatches.push(...await waitForInstalledStage2Dispatch(peer.stage2Frames,frame,{
        transport,routedBinding:'relai_browser:open_tab',label:'public Browser Open Tab',correlations:peer.stage2Correlations}));
      assert.deepEqual(peer.launches.slice(before),[true],'Browser Open Tab did not launch its one pinned canonical owner.');
      return tab;
    };
    const right = await open('/go-second','/second');
    const wrongOpen = marks();
    reject(await call('open_tab',{work_id:foreign,sessionId,url:base + '/denied'}),'BROWSER_SESSION_TASK_MISMATCH',right.tabId);
    assert.deepEqual(marks(),wrongOpen,'Wrong-work Open Tab acquired an owner or emitted success.');
    const [launch, frame] = marks();
    const tabs = clean(await call('tabs',{sessionId,work_id:work}));
    assert(tabs.sessionId === sessionId && tabs.workspace === workspace && tabs.action === 'tabs'
      && tabs.activeTabId === right.tabId && tabs.profile === 'ephemeral'
      && (compact ? !Object.hasOwn(tabs,'handoff') : tabs.handoff === null)
      && tabs.count === 2 && Array.isArray(tabs.tabs) && tabs.tabs.length === 2,
    'Installed Browser Tabs did not preserve the attributed session and its two tabs.');
    const expected = [[left.tabId,false,base + '/first',route['/first']],
      [right.tabId,true,base + '/second',route['/second']]];
    assert(left.tabId !== right.tabId && tabs.tabs.every((tab,i) => {
      const parts = [tab.tabId,tab.active,tab.url,tab.title];
      return /^tab_[A-Za-z0-9_-]{20,160}$/.test(tab.tabId) && parts.every((v,j) => v === expected[i][j]);
    }), 'Installed Browser Tabs lost real ordered tab metadata or active state.');
    const dispatches = await waitForInstalledStage2Dispatch(peer.stage2Frames,frame,{
      transport, routedBinding:'relai_browser:tabs',label:'public Browser Tabs',correlations:peer.stage2Correlations});
    assert.deepEqual(peer.launches.slice(launch),[true],'Browser Tabs did not launch its one pinned canonical owner.');
    const wrong = marks();
    reject(await call('tabs',{workspace:wrongWorkspace,sessionId}), 'BROWSER_SESSION_WORKSPACE_MISMATCH');
    assert.deepEqual(peer.launches.slice(wrong[0]),[true],'Wrong-workspace Tabs used an unexpected owner.');
    assert.equal(peer.stage2Frames.length,wrong[1],'Wrong-workspace Tabs emitted a successful dispatch.');
    const shot = (extra = {}) => call('screenshot',{sessionId,work_id:work,...extra});
    const screenshotDispatches = [];
    for (const [fullPage,pageId,pathName] of [[false,right.tabId,'/second'],[true,left.tabId,'/first']]) {
      const [first,offset] = marks();
      const reply = await shot(fullPage ? {tabId:pageId,fullPage:true} : {});
      const body = clean(reply), parts = (reply.content || []).filter(part => part.type === 'image');
      assert.deepEqual([body.action,body.workspace,body.sessionId,body.tabId,body.activeTabId,body.url,body.title],
        ['screenshot',workspace,sessionId,pageId,pageId,base + pathName,route[pathName]]);
      assert.deepEqual(body.viewport,captureViewport);
      assert(body.image?.mimeType === 'image/png' && body.image.fullPage === fullPage && !Object.hasOwn(body.image,'data')
        && parts.length === 1 && parts[0].mimeType === 'image/png'
        && typeof parts[0].data === 'string' && parts[0].data.length < 128 * 1024);
      const png = Buffer.from(parts[0].data,'base64');
      const expectedImage = fullPage ? captureDocument : captureViewport;
      const [width,height] = png.length >= 24 ? [png.readUInt32BE(16),png.readUInt32BE(20)] : [0,0];
      const bytes = png.length >= 24 && png.length === body.image.bytes;
      const base64 = png.toString('base64') === parts[0].data;
      const header = png.subarray(0,16).equals(Buffer.from('89504e470d0a1a0a0000000d49484452','hex'));
      const metadata = width === body.image.width && height === body.image.height;
      const geometry = width === expectedImage.width && height === expectedImage.height;
      const stage = fullPage ? 'full-page' : 'viewport';
      assert(bytes && base64 && header && metadata && geometry,
        `Browser Screenshot PNG proof failed (stage=${stage}, bytes=${bytes}, base64=${base64}, header=${header}, `
        + `metadata=${metadata}, geometry=${geometry}, actual=${width}x${height}, expected=${expectedImage.width}x${expectedImage.height}).`);
      screenshotDispatches.push(...await waitForInstalledStage2Dispatch(peer.stage2Frames,offset,{
        transport,routedBinding:'relai_browser:screenshot',label:'public Browser Screenshot',correlations:peer.stage2Correlations
      }));
      assert.deepEqual(peer.launches.slice(first),[true],'Browser Screenshot did not launch one pinned native owner.');
    }
    const rejectShot = (reply,code,tabId) => {
      reject(reply,code,tabId);
      const body = reply?.structuredContent;
      assert(reply?.isError === true && body?.ok === false && body.errorCode === code
        && (reply.content || []).every(part => part.type === 'text')
        && !['image','viewport','activeTabId','tabId','sessionId','title','url','frames'].some(key => Object.hasOwn(body,key))
        && ![base,sessionId,left.tabId,right.tabId,...Object.values(route),'iVBORw0KGgo']
          .some(secret => JSON.stringify(reply).includes(secret)),
      'Refused Browser Screenshot disclosed fixture image or identity.');
    };
    const foreignShot = marks();
    rejectShot(await shot({work_id:foreign}), 'BROWSER_SESSION_TASK_MISMATCH');
    assert.deepEqual(marks(),foreignShot,'Foreign-Work screenshot launched or emitted a canonical receipt.');
    const snapshot = args => call('snapshot',{sessionId,work_id:work,...args});
    const snapshotDispatches = [];
    const proof = async (tab, pathName, detail) => {
      const [first,offset] = marks();
      const reply = await snapshot({tabId:tab,...(detail === 'layout' ? {detail,timeoutMs:2500} : {})});
      const result = clean(reply);
      assert.deepEqual([result.action,result.workspace,result.sessionId,result.tabId,result.activeTabId,result.url,result.title],
        ['snapshot',workspace,sessionId,tab,tab,base + pathName,route[pathName]]);
      assert(typeof result.snapshot === 'string'
        && !['snapshotPrefix','units','suffix','ordinal','maxUnits'].some(key => Object.hasOwn(result,key)));
      if (detail === 'semantic') {
        assert(result.detail === 'semantic' && result.truncated === false
          && result.snapshot.includes('Browser semantic fixture Ω 🚀') && !result.snapshot.includes('layout-row-'));
      } else {
        const suffix = '\n[truncated]';
        assert((compact ? !Object.hasOwn(result,'detail') : result.detail === 'layout')
          && result.truncated === true && result.snapshot.startsWith('viewport ')
          && result.snapshot.includes('button#layout-row-0-') && result.snapshot.includes('Layout marker 🚀')
          && result.snapshot.endsWith(suffix) && result.snapshot.length === 65536 + suffix.length
          && Buffer.byteLength(result.snapshot,'utf8') > result.snapshot.length,
        'Layout snapshot did not use the stock UTF-16 bound and suffix.');
      }
      snapshotDispatches.push(...await waitForInstalledStage2Dispatch(peer.stage2Frames,offset,{
        transport,routedBinding:'relai_browser:snapshot',label:'public Browser Snapshot',correlations:peer.stage2Correlations
      }));
      assert.deepEqual(peer.launches.slice(first),[true],'Browser Snapshot did not use the one pinned canonical owner.');
    };
    await proof(left.tabId,'/first','semantic');
    await proof(right.tabId,'/second','layout');
    const rejectSnapshot = (reply,code) => {
      const body = reply?.structuredContent;
      assert(reply?.isError === true && body?.ok === false && body.errorCode === code
        && (reply.content || []).every(part => part.type === 'text')
        && !['snapshot','snapshotPrefix','title','url','frames','tabId','activeTabId','sessionId',
          'units','suffix','ordinal','maxUnits'].some(key => Object.hasOwn(body,key))
        && ![sessionId,base,...Object.values(route),'Browser semantic fixture','layout-row-','Layout marker']
          .some(secret => JSON.stringify(reply).includes(secret)),
      'Refused Browser Snapshot disclosed the held fixture page or identity.');
    };
    const foreignSnapshot = marks();
    rejectSnapshot(await snapshot({tabId:right.tabId,work_id:foreign}), 'BROWSER_SESSION_TASK_MISMATCH');
    assert.deepEqual(marks(),foreignSnapshot,'A foreign-Work Browser Snapshot launched or emitted an owner.');
    const wrongClose = marks();
    reject(await call('close_tab',{workspace:wrongWorkspace,sessionId,tabId:right.tabId}),
      'BROWSER_SESSION_WORKSPACE_MISMATCH',right.tabId);
    assert.deepEqual(marks(),wrongClose,'Foreign Close Tab launched an owner or closed a page.');

    const closeDispatches = [];
    const close = async (tabId, survivor) => {
      const [start, receipt] = marks();
      const closed = clean(await call('close_tab',{sessionId,work_id:work,tabId}));
      assert.deepEqual([closed.workspace,closed.action,closed.sessionId,closed.tabId,closed.status,
        closed.activeTabId,closed.profile],[workspace,'close_tab',sessionId,tabId,'closed',survivor,'ephemeral']);
      assert(compact ? !Object.hasOwn(closed,'handoff') : closed.handoff === null,
        'Close Tab changed the stock transport shape.');
      closeDispatches.push(...await waitForInstalledStage2Dispatch(peer.stage2Frames,receipt,{
        transport,routedBinding:'relai_browser:close_tab',label:'public Browser Close Tab',
        correlations:peer.stage2Correlations}));
      assert.deepEqual(peer.launches.slice(start),[true]);
    };
    // The unchanged public Tabs route reads the host's exact authoritative
    // active slot and attribution without selecting a tab or releasing handoff.
    const witnessLivePage = async (tabId, url = base + '/first', title = route['/first']) => {
      const [launchAt,frameAt] = marks();
      const value=clean(await call('tabs',{sessionId,work_id:work}));
      assert.deepEqual([value.action,value.workspace,value.sessionId,value.activeTabId,value.profile],
        ['tabs',workspace,sessionId,tabId,'ephemeral']);
      assert((compact ? !Object.hasOwn(value,'handoff') : value.handoff === null)
        && (value.work_id === undefined || value.work_id === work)
        && value.count===value.tabs.length && !JSON.stringify(value).includes('private=fixture'));
      const active=value.tabs.filter(row=>row.active);
      assert.equal(active.length,1);
      assert.deepEqual([active[0].tabId,active[0].url,active[0].title],[tabId,url,title]);
      dispatches.push(...await waitForInstalledStage2Dispatch(peer.stage2Frames,frameAt,{
        transport,routedBinding:'relai_browser:tabs',label:'independent public Browser Tabs',correlations:peer.stage2Correlations}));
      assert.deepEqual(peer.launches.slice(launchAt),[true]);
      firstBrowser.present();
      return value.tabs.map(row=>[row.tabId,row.active,row.url,row.title]);
    };
    // The denied target is still live. Its close must leave the sibling
    // inspectable and the exact closed tab independently unavailable.
    await close(right.tabId,left.tabId);
    await witnessLivePage(left.tabId);
    const closed = marks();
    const gone = await snapshot({tabId:right.tabId,detail:'semantic'});
    assert(gone?.isError === true && gone.structuredContent?.errorCode === 'BROWSER_TAB_NOT_FOUND',
      'The exact closed tab remained available.');
    assert.deepEqual(marks(),closed,'A closed tab reached the selected Snapshot owner.');
    // Stock permits closing the final live tab, but there is no tab to
    // close a second time. This error is distinct from missing authority.
    await close(left.tabId,'');
    const noTab = marks();
    // The public schema requires tabId. A stale-ID error may repeat the
    // caller's own ID in its message, never the session or another tab.
    reject(await call('close_tab',{sessionId,tabId:left.tabId}),'BROWSER_TAB_NOT_FOUND',right.tabId);
    assert.deepEqual(marks(),noTab,'An empty session dispatched a close or disclosed a tab.');
    // Use an actual live target, not a stale ID, for the final isolated owner-loss check.
    const protectedPage = await open('/first','/first');
    assert(protectedPage.sessionId === sessionId && protectedPage.tabId === protectedPage.activeTabId
      && /^tab_[A-Za-z0-9_-]{20,160}$/.test(protectedPage.tabId)
      && ![left.tabId,right.tabId].includes(protectedPage.tabId),
    'The owner-loss proof requires a new attributable active tab.');
    assert.deepEqual(visits,['/first','/go-second','/second','/first'],'Browser Tabs or Close Tab unexpectedly navigated a page.');
    // Both original tabs are closed. Navigate only the newly opened, live
    // tab which the shared final owner-loss mask will deliberately deny.
    const navigate = (scope, url) => call('navigate',{workspace:scope,sessionId,tabId:protectedPage.tabId,url});
    const checkDeniedNavigate = (reply, error) => {
      reject(reply,error);
      const wire = JSON.stringify(reply);
      for (const marker of [protectedPage.tabId,base,route[navigateTo]]) {
        assert(!wire.includes(marker),'A refused Navigate disclosed the held page.');
      }
    };
    const beforeNavigate = marks();
    checkDeniedNavigate(await navigate(wrongWorkspace,base + '/denied'),'BROWSER_SESSION_WORKSPACE_MISMATCH');
    assert.deepEqual(marks(),beforeNavigate,'Wrong-workspace Navigate launched an owner or emitted success.');
    const moved = clean(await navigate(workspace,base + navigateFrom));
    assert(moved.action === 'navigate' && moved.workspace === workspace && moved.sessionId === sessionId
      && moved.tabId === protectedPage.tabId && moved.activeTabId === protectedPage.tabId && moved.profile === 'ephemeral'
      && (compact ? !Object.hasOwn(moved,'handoff') : moved.handoff === null)
      && moved.url === base + '/navigate-target?[redacted]' && moved.title === route[navigateTo]
      && moved.statusCode === 200 && !JSON.stringify(moved).includes('private=fixture'),
    'Browser Navigate did not follow the exact same-listener redirect on the held tab.');
    const navigateDispatches = await waitForInstalledStage2Dispatch(peer.stage2Frames,beforeNavigate[1],{
      transport,routedBinding:'relai_browser:navigate',label:'public Browser Navigate',correlations:peer.stage2Correlations});
    assert.deepEqual(peer.launches.slice(beforeNavigate[0]),[true]);
    const scope = {sessionId,work_id:work}, box = {...scope,tabId:protectedPage.tabId};
    const handoff = {...box,reason:'user_input'};
    const redirectedUrl = base + '/navigate-target?[redacted]';
    const canObserve = (expected = route[navigateTo]) => witnessLivePage(protectedPage.tabId,redirectedUrl,expected);
    const interaction = {...box,interaction:'click',target:{by:'role',value:'button',name:clickLabel,exact:true},timeoutMs:2500};
    const interactDispatches=[];
    const interact = async args => {
      const [launchAt,frameAt] = marks();
      const result=clean(await call('interact',args));
      assert.deepEqual([result.action,result.workspace,result.sessionId,result.tabId,result.activeTabId,result.url],
        ['interact',workspace,sessionId,protectedPage.tabId,protectedPage.tabId,redirectedUrl]);
      assert(!['ordinal','operandPresent','by','input'].some(key=>Object.hasOwn(result,key)));
      if (compact) assert(!Object.hasOwn(result,'interaction') && !Object.hasOwn(result,'target'));
      else {
        assert.equal(result.interaction,args.interaction);
        assert.deepEqual(result.target,args.target);
      }
      interactDispatches.push(...await waitForInstalledStage2Dispatch(peer.stage2Frames,frameAt,{
        transport,routedBinding:'relai_browser:interact',label:'public Browser Interact',correlations:peer.stage2Correlations}));
      assert.deepEqual(peer.launches.slice(launchAt),[true]);
      return result;
    };
    const refuseInteract = async (args,code) => {
      const before=marks(), reply=await call('interact',args);
      reject(reply,code,protectedPage.tabId);
      assert((reply.content || []).every(part=>part.type === 'text')
        && !['interaction','target','input','key','selectValue','state','bytes','url','title','tabId','sessionId','activeTabId','frames']
          .some(key=>Object.hasOwn(reply.structuredContent,key))
        && ![clickLabel,base,sessionId,protectedPage.tabId].some(x=>JSON.stringify(reply).includes(x)));
      assert.deepEqual(marks(),before,'A refused Interact reached an owner or emitted a frame.');
    };
    await refuseInteract({...interaction,work_id:foreign},'BROWSER_SESSION_TASK_MISMATCH');
    await canObserve();
    const [handoffLaunch,handoffFrame] = marks();
    const held = clean(await call('handoff',handoff));
    assert(held.action === 'handoff' && held.workspace === workspace && held.sessionId === sessionId
      && held.tabId === protectedPage.tabId && held.activeTabId === protectedPage.tabId && held.status === 'user_input_required'
      && held.userInputRequired === true && held.nextAction?.includes('action "resume"')
      && held.handoff?.active === true && held.handoff?.reason === 'user_input'
      && held.url === redirectedUrl && held.title === route[navigateTo]);
    const handoffDispatches = await waitForInstalledStage2Dispatch(peer.stage2Frames,handoffFrame,{
      transport,routedBinding:'relai_browser:handoff',label:'public Browser Handoff',correlations:peer.stage2Correlations});
    assert.deepEqual(peer.launches.slice(handoffLaunch),[true],'Browser Handoff must use one pinned canonical owner.');
    const beforeGate = marks();
    reject(await call('snapshot',box),'BROWSER_USER_CONTROL_ACTIVE');
    rejectShot(await shot({tabId:protectedPage.tabId}),'BROWSER_USER_CONTROL_ACTIVE',protectedPage.tabId);
    await refuseInteract(interaction,'BROWSER_USER_CONTROL_ACTIVE');
    assert.deepEqual(marks(),beforeGate,'The user-control gate must reject before dispatch.');
    // Explicit release from the fixture owner; it never answers a login or
    // credential prompt and no browser data is used to infer consent.
    reject(await call('resume',{...scope,work_id:foreign}),'BROWSER_SESSION_TASK_MISMATCH',protectedPage.tabId);
    reject(await call('snapshot',box),'BROWSER_USER_CONTROL_ACTIVE');
    assert.deepEqual(marks(),beforeGate,'Denied Resume must not open the user-control gate or launch an owner.');
    const [resumeLaunch,resumeFrame] = marks();
    const resumed = clean(await call('resume',scope));
    assert(resumed.action === 'resume' && resumed.workspace === workspace && resumed.sessionId === sessionId
      && resumed.activeTabId === protectedPage.tabId && resumed.status === 'ready' && resumed.profile === 'ephemeral'
      && (compact ? !Object.hasOwn(resumed,'handoff') : resumed.handoff === null)
      && !['ordinal','turn','control','cleared','snapshot'].some(key=>Object.hasOwn(resumed,key)));
    const resumeDispatches = await waitForInstalledStage2Dispatch(peer.stage2Frames,resumeFrame,{
      transport,routedBinding:'relai_browser:resume',label:'public Browser Resume',correlations:peer.stage2Correlations});
    assert.deepEqual(peer.launches.slice(resumeLaunch),[true],'Browser Resume did not launch its pinned canonical owner.');
    const foreignHandoff = marks();
    reject(await call('handoff',{...handoff,work_id:foreign}),'BROWSER_SESSION_TASK_MISMATCH');
    assert.deepEqual(marks(),foreignHandoff,'Wrong-work Browser Handoff reached an owner.');
    await canObserve();
    const download = (label,work_id = work) => call('download',{sessionId,work_id,tabId:protectedPage.tabId,
      path:label,interaction:'click',target:{by:'css',value:'#fixture-download'}});
    const [first,offset] = marks();
    const body = clean(await download(report));
    assert.deepEqual([body.action,body.workspace,body.sessionId,body.tabId,body.activeTabId,body.bytes,
      body.sha256,body.suggestedFilename,body.changed],
    ['download',workspace,sessionId,protectedPage.tabId,protectedPage.tabId,generated.length,digest,'fixture.txt',true]);
    assert(compact ? !Object.hasOwn(body,'path') : body.path === report);
    assert(!Object.hasOwn(body,'filenameSha256') && !Object.hasOwn(body,'rootDev'));
    const downloadDispatches = await waitForInstalledStage2Dispatch(peer.stage2Frames,offset,{
      transport,routedBinding:'relai_browser:download',label:'public Browser Download',correlations:peer.stage2Correlations
    });
    assert.deepEqual(peer.launches.slice(first),[true],'Browser Download did not launch one pinned native owner.');
    const rejectDownload = (reply,code) => {
      reject(reply,code,protectedPage.tabId);
      assert((reply.content || []).every(part => part.type === 'text')
        && !JSON.stringify(reply).includes(digest) && !JSON.stringify(reply).includes(generated.toString().trim())
        && !['sha256','suggestedFilename','bytes','changed','filenameSha256'].some(key => Object.hasOwn(reply.structuredContent,key)),
      'A refused Browser Download returned file data.');
    };
    const foreignDownload = marks();
    rejectDownload(await download('reports/foreign.txt',foreign),'BROWSER_SESSION_TASK_MISMATCH');
    assert.deepEqual(marks(),foreignDownload,'Foreign Work launched a Download owner or emitted a success frame.');
    fs.writeFileSync(source,uploadBytes,{flag:'wx',mode:0o600});
    const upload = (work_id = work) => call('upload',{sessionId,work_id,tabId:protectedPage.tabId,path:uploadName,
      target:{by:'css',value:'#fixture-upload'},timeoutMs:5000});
    const [uploadLaunch,uploadFrame] = marks();
    const assigned = clean(await upload());
    assert.deepEqual([assigned.action,assigned.workspace,assigned.sessionId,assigned.tabId,assigned.activeTabId,
      assigned.title,assigned.interaction,assigned.bytes],
      ['upload',workspace,sessionId,protectedPage.tabId,protectedPage.tabId,'Assigned inert file','upload',uploadBytes.length]);
    assert(compact ? !Object.hasOwn(assigned,'path') : assigned.path === uploadName);
    const uploadDispatches = await waitForInstalledStage2Dispatch(peer.stage2Frames,uploadFrame,{
      transport,routedBinding:'relai_browser:upload',label:'public Browser Upload',correlations:peer.stage2Correlations});
    assert.deepEqual(peer.launches.slice(uploadLaunch),[true]);
    const retained = uploads();
    assert.equal(retained.length,1);
    const staged = path.join(state,retained[0],uploadName);
    const stageDir = fs.lstatSync(path.dirname(staged),{bigint:true});
    const stageFile = fs.lstatSync(staged,{bigint:true});
    const sourceFile = fs.lstatSync(source,{bigint:true});
    assert(stageDir.isDirectory() && (stageDir.mode & 0o777n) === 0o700n);
    assert(stageFile.isFile() && stageFile.nlink === 1n && (stageFile.mode & 0o777n) === 0o400n);
    assert.deepEqual([stageDir.uid,stageFile.uid],[sourceFile.uid,sourceFile.uid]);
    assert(stageFile.dev !== sourceFile.dev || stageFile.ino !== sourceFile.ino);
    assert.deepEqual(fs.readFileSync(staged),uploadBytes);
    assert.deepEqual(fs.readFileSync(source),uploadBytes);
    const rejectUpload = (reply,code) => {
      reject(reply,code,protectedPage.tabId);
      assert((reply.content || []).every(part=>part.type === 'text')
        && ![staged,source,uploadName,uploadBytes.toString().trim()].some(secret=>JSON.stringify(reply).includes(secret))
        && !['path','interaction','bytes','dev','ino','target','frames'].some(key=>Object.hasOwn(reply.structuredContent,key)),
      'A refused Browser Upload returned assignment or source data.');
    };
    const refusal = marks();
    rejectUpload(await upload(foreign),'BROWSER_SESSION_TASK_MISMATCH');
    assert.deepEqual(marks(),refusal);
    assert.deepEqual(uploads(),retained);

    // Chromium must read the original inert bytes after the workspace name
    // changes. This input fixture never sends the File to any server.
    const replacement = path.join(project,'replacement-upload-note.txt');
    fs.writeFileSync(replacement,'replaced workspace source',{flag:'wx',mode:0o600});
    fs.renameSync(replacement,source);
    assert.notEqual(fs.lstatSync(source,{bigint:true}).ino,sourceFile.ino);
    const act = (interaction,value) => interact({sessionId,work_id:work,tabId:protectedPage.tabId,
      interaction,target:{by:'css',value},timeoutMs:5000});
    await act('click','#fixture-late');
    assert.equal((await act('wait','#verified-staged-input')).title,route[navigateTo]);
    assert.deepEqual(fs.readFileSync(staged),uploadBytes);
    await canObserve();
    assert.equal((await interact(interaction)).title,clickedTitle,'The admitted canary must click exactly once.');
    // Keep the original same-tab Navigate/Handoff/resume witness live for
    // the terminal mask. Verify the sole successful Stop on a distinct
    // ephemeral Work session that navigates only to its dedicated fixture URL.
    const wrongStop = marks();
    reject(await call('stop',{workspace:wrongWorkspace,sessionId}), 'BROWSER_SESSION_WORKSPACE_MISMATCH');
    assert.deepEqual(marks(),wrongStop,'Wrong-workspace Browser Stop launched or reported success.');
    reject(await call('stop',{sessionId,work_id:foreign}), 'BROWSER_SESSION_TASK_MISMATCH');
    assert.deepEqual(marks(),wrongStop,'Wrong-Work Browser Stop launched or reported success.');
    firstBrowser.present();
    const secondChildren = directUiChildren(parent);
    const startMarks = marks(), startVisits = visits.length;
    const missingUrl = await call('start',{profile:'ephemeral',work_id:foreign});
    assert(missingUrl?.isError === true && missingUrl.structuredContent?.errorCode === 'INVALID_TOOL_ARGUMENTS'
      && missingUrl.structuredContent.validation?.issues?.some(issue => issue.field === 'url'),
    'Browser Start did not reject a missing URL.');
    assert.deepEqual(marks(),startMarks);
    assert.equal(visits.length,startVisits);
    assert.deepEqual([...directUiChildren(parent)].sort(),[...secondChildren].sort());
    const second = clean(await call('start',{profile:'ephemeral',work_id:foreign,url:base + '/stop-owned'}));
    assert(second.action === 'start' && second.workspace === workspace
      && (compact ? !Object.hasOwn(second,'profile') : second.profile === 'ephemeral'),
    'The Stop fixture did not start its own Work browser.');
    assert.deepEqual(visits.slice(startVisits),['/stop-owned']);
    assert.match(second.sessionId,/^browser_[A-Za-z0-9_-]{32}$/);
    assert.notEqual(second.sessionId,sessionId);
    const secondBrowser = disposableChrome(parent,secondChildren,home,{headless:false,seenProfiles});
    const [stopLaunch,stopFrame] = marks();
    const stopped = clean(await call('stop',{sessionId:second.sessionId,work_id:foreign}));
    assert.deepEqual([stopped.workspace,stopped.action,stopped.sessionId,stopped.status],
      [workspace,'stop',second.sessionId,'stopped']);
    for (const key of ['ordinal','tabs','profile','handoff','closeFailed']) assert(!Object.hasOwn(stopped,key));
    const stopDispatches = await waitForInstalledStage2Dispatch(peer.stage2Frames,stopFrame,{
      transport,routedBinding:'relai_browser:stop',label:'public Browser Stop',correlations:peer.stage2Correlations});
    assert.deepEqual(peer.launches.slice(stopLaunch),[true]);
    await secondBrowser.drained();
    firstBrowser.present();
    const observedBeforeMask = await canObserve(clickedTitle);
    const binaryDir=path.dirname(canonical), installed=path.resolve(binaryDir,'../../..');
    const identityFiles=[canonical,...['installed-actions.json','manifest.json','relai-mcp-read']
      .map(file=>path.join(binaryDir,file)), ...[
        'src/browser/interactOwner.js','src/browser/browserRuntime.runtime.js','src/browser/playwrightBrowserDriver.runtime.js',
        'src/browser/playwrightPrimitives.runtime.js','src/mcp/installedBrowserInteract.js'
      ].map(file=>path.join(installed,file))];
    const identities=identityFiles.map(exactPackageIdentity);
    const confirmDependencies = async () => {
      assert.deepEqual(identityFiles.map(exactPackageIdentity),identities);
      await verifyFiniteReadControl(canonical,helperSha);
    };
    await withLeasedCanonicalOwner({canonical,serviceSha256},async () => {
      await confirmDependencies();
      const before = marks();
      reject(await call('tabs',{sessionId}), 'NATIVE_ACTION_UNAVAILABLE');
      rejectDownload(await download('reports/withheld.txt'),'NATIVE_ACTION_UNAVAILABLE');

      assert.deepEqual(marks(),before,'Withheld Browser Download reached an owner or emitted success.');
      rejectUpload(await upload(),'NATIVE_ACTION_UNAVAILABLE');
      assert.deepEqual(uploads(),retained);
      assert.deepEqual(marks(),before,'Withheld Browser Upload reached an owner.');
      reject(await call('close_tab',{sessionId,tabId:protectedPage.tabId}), 'NATIVE_ACTION_UNAVAILABLE',protectedPage.tabId);
      assert.deepEqual(marks(),before, 'Withheld Browser Tabs or Close Tab launched an owner or emitted success.');
      checkDeniedNavigate(await navigate(workspace,base + '/denied'),'NATIVE_ACTION_UNAVAILABLE');
      assert.deepEqual(marks(),before,'Withheld Browser Navigate launched an owner or emitted success.');
      reject(await call('handoff',handoff),
        'NATIVE_ACTION_UNAVAILABLE',protectedPage.tabId);
      assert.deepEqual(marks(),before,'Withheld Browser Handoff reached any owner.');
      reject(await call('open_tab',{sessionId,url:base + '/denied'}),'NATIVE_ACTION_UNAVAILABLE',protectedPage.tabId);
      assert.deepEqual(marks(),before,'Withheld Browser Open Tab reached any owner.');
      rejectSnapshot(await snapshot({tabId:protectedPage.tabId}), 'NATIVE_ACTION_UNAVAILABLE');
      rejectShot(await shot({tabId:protectedPage.tabId,fullPage:true}),'NATIVE_ACTION_UNAVAILABLE',protectedPage.tabId);
      await refuseInteract(interaction,'NATIVE_ACTION_UNAVAILABLE');
      await refuseInteract({...interaction,interaction:'wait',state:'visible'},'NATIVE_ACTION_UNAVAILABLE');
      reject(await call('stop',{sessionId,work_id:work}), 'NATIVE_ACTION_UNAVAILABLE');
      assert.deepEqual(marks(),before,'Withheld Browser Stop launched an owner or emitted success.');
      firstBrowser.present();
      await confirmDependencies();
    });
    assert.deepEqual(await canObserve(clickedTitle),observedBeforeMask,
      'Same-peer public Tabs must prove precisely the same Work, active page and one click after withholding.');
    assert.deepEqual(visits,['/first','/go-second','/second','/first',navigateFrom,navigateTo,'/fixture.txt','/stop-owned'],
      'Only the permitted navigation and single download may reach the local listener.');
    const actual = path.join(project,report), info = fs.lstatSync(actual);
    assert(info.isFile() && info.nlink === 1 && (info.mode & 0o777) === 0o600);
    assert.deepEqual(fs.readFileSync(actual),generated);
    assert.deepEqual(fs.readdirSync(path.dirname(actual)),[path.basename(actual)]);
    fs.unlinkSync(actual);
    fs.rmdirSync(path.dirname(actual));
    const uploadProof = {dispatches:uploadDispatches,workBound:true,lateReadStable:true,foreignWorkDenied:true,canonicalWithheld:true};
    return {dispatches,twoOwnedTabs:true,wrongWorkspaceDenied:true,canonicalWithheld:true,closed:true,
      download:{dispatches:downloadDispatches,generatedFile:true,oneFetch:true,noStagingFiles:true,
        workBound:true,foreignWorkDenied:true,canonicalWithheld:true,withheldSameTabObserved:true},
      openTab:{dispatches:openDispatches,ownedRedirect:true,protectedPageObserved:true,wrongWorkDenied:true,canonicalWithheld:true,noDeniedNavigation:true},
      closeTab:{dispatches:closeDispatches,setupDispatches,wrongWorkspaceDenied:true,canonicalWithheld:true,withheldTargetAlive:true,
        survivorConfirmed:true,finalCloseAndNoTabDenial:true,survivalWitness:'same-peer-public-tabs-before-after'},
      handoff:{dispatches:handoffDispatches,sameTabUserGate:true,explicitRelease:true,
        wrongWorkDenied:true,canonicalWithheld:true,noDeniedControlChange:true},

      interact:{dispatches:interactDispatches,foreignWorkDenied:true,userControlDenied:true,
        canonicalWithheld:true,exactlyOneClick:true,sameTab:true,finiteHelperAvailable:true,
        survivalWitness:'same-peer-public-tabs-before-after'},
      screenshot:{dispatches:screenshotDispatches,viewportPng:true,fullPagePng:true,workBound:true,
        userControlDenied:true,foreignWorkDenied:true,canonicalWithheld:true},
      snapshot:{dispatches:snapshotDispatches,workBound:true,semanticProjection:true,layoutUtf16Cap:true,
        foreignWorkDenied:true,canonicalWithheld:true},
      navigate:{dispatches:navigateDispatches,sameTab:true,redirected:true,redactedQuery:true,
        wrongWorkspaceDenied:true,canonicalWithheld:true,noDeniedNavigation:true},
      resume:{dispatches:resumeDispatches,sameTabStillOwned:true,explicitHandoffReleased:true,wrongWorkDenied:true},
      stop:{dispatches:stopDispatches,wrongWorkspaceDenied:true,foreignWorkDenied:true,canonicalWithheld:true,ownedProcessReaped:true},
      upload:uploadProof,
      verifyShutdown:async () => {
        await firstBrowser.drained();
        assert.deepEqual(uploads(),[],'The closed context must release its staged upload.');
        uploadProof.stagingReleasedAfterContext = true;
        fs.unlinkSync(source);
      },watchdogChromePresent:firstBrowser.present};
  } finally {
    if (page.listening) {
      const drain = once(page,'close');
      page.close();
      page.closeAllConnections();
      await drain;
    }
  }
}

// A fresh ordinary peer is required because renaming the canonical owner
// invalidates that peer's original pin even after the inode is restored.
async function checkResumeOwnerLoss({workspace, invoke, canonical, peer, transport, parent, home}) {
  const visits = [];
  const page = http.createServer((req,res) => {
    if (req.method !== 'GET' || req.url !== '/resume-owned' || req.socket.remoteAddress !== '127.0.0.1'
      || req.headers.host !== '127.0.0.1:' + page.address().port) {
      return res.writeHead(404,{Connection:'close'}).end();
    }
    visits.push('/resume-owned');
    res.writeHead(200,{'Content-Type':'text/html; charset=utf-8',
      'Content-Security-Policy':"default-src 'none'; base-uri 'none'",'Cache-Control':'no-store',Connection:'close'});
    res.end('<!doctype html><title>Inert Resume fixture</title><main>Owned fixture</main>');
  });
  let work;
  const call = (action,args={}) => invoke({name:'relai_browser',arguments:{workspace,work_id:work,action,...args}});
  const positive = reply => {
    assert(reply?.isError === false && reply.structuredContent?.ok === true,'The isolated Resume fixture was not admitted.');
    return reply.structuredContent;
  };
  const marks = () => [peer.launches.length,peer.stage2Frames.length];
  try {
    page.listen(0,'127.0.0.1');
    await once(page,'listening');
    const url = 'http://127.0.0.1:' + page.address().port + '/resume-owned';
    const [beginLaunch,beginFrame] = marks();
    const began = positive(await invoke({name:'relai_work',arguments:{
      action:'begin',workspace,mode:'normal',bootstrap:'none',title:'Protect the isolated Resume fixture',
      steps:[{id:'observe',title:'Keep the inert fixture in user control.',status:'in_progress'}]
    }}));
    work = began.work_id;
    assert(typeof work === 'string' && /^[a-f0-9-]{36}$/.test(work));
    if (transport === 'streamable-http') {
      await waitForInstalledStage2Dispatch(peer.stage2Frames,beginFrame,{
        transport,routedBinding:'relai_work:begin',label:'Resume fixture Begin',correlations:peer.stage2Correlations});
      assert.deepEqual(peer.launches.slice(beginLaunch),[true]);
    }
    const previous = directUiChildren(parent);
    const started = positive(await call('start',{profile:'ephemeral',url}));
    const sessionId = started.sessionId;
    const browser = disposableChrome(parent,previous,home,{headless:false});
    const tabId = started.tabId;
    assert(typeof sessionId === 'string' && /^browser_[A-Za-z0-9_-]{32}$/.test(sessionId)
      && typeof tabId === 'string' && /^tab_[A-Za-z0-9_-]{20,160}$/.test(tabId)
      && (transport === 'streamable-http' ? !Object.hasOwn(started,'url') : started.url === url)
      && started.activeTabId === tabId && started.title === 'Inert Resume fixture',
    'Resume fixture must own a live local tab.');
    const [heldLaunch,heldFrame] = marks();
    const held = positive(await call('handoff',{sessionId,tabId,reason:'user_input'}));
    assert(held.sessionId === sessionId && held.activeTabId === tabId && held.tabId === tabId
      && held.handoff?.active === true && held.handoff?.reason === 'user_input'
      && held.url === url && held.title === 'Inert Resume fixture' && held.status === 'user_input_required');
    const handoffDispatches = await waitForInstalledStage2Dispatch(peer.stage2Frames,heldFrame,{
      transport,routedBinding:'relai_browser:handoff',label:'Resume loss fixture Handoff',correlations:peer.stage2Correlations});
    assert.deepEqual(peer.launches.slice(heldLaunch),[true]);
    const denied = (reply,code) => {
      const body = reply?.structuredContent;
      assert(reply?.isError === true && body?.ok === false && body.errorCode === code
        && !['sessionId','tabId','activeTabId','handoff','status','snapshot','url','title','control','turn','ordinal']
          .some(key=>Object.hasOwn(body,key))
        && [sessionId,tabId,url,'Owned fixture'].every(text=>!JSON.stringify(reply).includes(text)),
      'Resume fixture denial changed or disclosed the held browser.');
    };
    const before = marks();
    denied(await call('snapshot',{sessionId,tabId}),'BROWSER_USER_CONTROL_ACTIVE');
    assert.deepEqual(marks(),before);
    const pin = fs.lstatSync(canonical,{bigint:true});
    const withheld = canonical + '.resume-withheld';
    assert(!fs.existsSync(withheld));
    fs.renameSync(canonical,withheld);
    try {
      denied(await call('resume',{sessionId}),'NATIVE_ACTION_UNAVAILABLE');
      denied(await call('snapshot',{sessionId,tabId}),'BROWSER_USER_CONTROL_ACTIVE');
      assert.deepEqual(marks(),before,'Withheld Resume launched an owner or emitted success.');
    } finally { fs.renameSync(withheld,canonical); }
    const restored = fs.lstatSync(canonical,{bigint:true});
    assert(restored.dev === pin.dev && restored.ino === pin.ino,'The Resume owner was not restored.');
    assert.deepEqual(visits,['/resume-owned']);
    browser.present();
    // A selected Stop must not run in this masked peer. Its stale owner
    // pin stays invalid after rename/restore, and this browser remains
    // held until normal runtime shutdown reaps it.
    return {canonicalWithheld:true,withheldRetainedUserGate:true,separatePeer:true,handoffDispatches,
      verifyShutdown:browser.drained};
  } finally {
    if (page.listening) {
      const drain = once(page,'close');
      page.close();
      page.closeAllConnections();
      await drain;
    }
  }
}

async function checkBrowserStart({workspace, invoke, canonical, peer, transport}) {
  const compact = transport === 'streamable-http';
  const route = { '/first': 'Installed tab one', '/start-denied': 'Prospective denied Browser' };
  const cookie = 'relai_disposable_start=bound-fixture';
  const cookieSeen = [];
  const visits = [];
  const page = http.createServer((req,res) => {
    if (req.method !== 'GET' || !Object.hasOwn(route,req.url)
      || req.socket.remoteAddress !== '127.0.0.1' || req.headers.host !== '127.0.0.1:' + page.address().port) {
      return res.writeHead(404,{Connection:'close'}).end();
    }
    visits.push(req.url);
    if (req.url === '/first') {
      cookieSeen.push((req.headers.cookie || '') === cookie);
      res.setHeader('Set-Cookie',cookie + '; Path=/; HttpOnly; SameSite=Strict');
    }
    res.writeHead(200,{'Content-Type':'text/html; charset=utf-8',
      'Content-Security-Policy':"default-src 'none'; base-uri 'none'",'Cache-Control':'no-store',Connection:'close'});
    res.end('<!doctype html><title>' + route[req.url] + '</title><main>Private fixture</main>');
  });
  let sessionId, workId;
  const call = (action, args) => invoke({name:'relai_browser',arguments:{workspace,action,...args}});
  const clean = reply => {
    assert(reply?.isError === false && reply.structuredContent?.ok === true, 'Installed Browser fixture call failed.');
    return reply.structuredContent;
  };
  const marks = () => [peer.launches.length,peer.stage2Frames.length];
  try {
    page.listen(0,'127.0.0.1');
    await once(page,'listening');
    const base = 'http://127.0.0.1:' + page.address().port;
    const [workLaunch, workFrame] = marks();
    const work = clean(await invoke({name:'relai_work',arguments:{action:'begin',workspace,mode:'normal',bootstrap:'none',
      title:'Disposable installed Browser Start',objective:'Observe the attributed loopback page.',
      steps:[{id:'browser',title:'Observe the attributed browser fixture.',status:'in_progress'}]}}));
    workId = work.work_id;
    assert(/^[a-f0-9-]{36}$/.test(workId));
    if (compact) {
      await waitForInstalledStage2Dispatch(peer.stage2Frames,workFrame,{transport,routedBinding:'relai_work:begin',
        label:'Browser Start fixture Work',correlations:peer.stage2Correlations});
      assert.deepEqual(peer.launches.slice(workLaunch),[true]);
    }
    const captureStart = async args => {
      const [launch,frame] = marks();
      const body = clean(await call('start',args));
      const dispatches = await waitForInstalledStage2Dispatch(peer.stage2Frames,frame,{
        transport,routedBinding:'relai_browser:start',label:'public Browser Start',correlations:peer.stage2Correlations
      });
      // Only discovery and the real Chrome launch may follow the one
      // pinned owner. Reuse never discovers or launches another driver.
      const launches = peer.launches.slice(launch);
      if (body.reused) assert.deepEqual(launches,[true]);
      else assert(launches[0] === true && launches.at(-1) === '/usr/bin/google-chrome'
        && launches.length <= 8 && launches.slice(1,-1).every(program => program === 'which'),
      'Browser Start did not launch exactly one canonical owner and one disposable Chrome.');
      return {body,dispatches};
    };
    const opened = await captureStart({profile:'persistent',work_id:workId,url:base + '/first',
      width:801.75,height:602.5,timeoutMs:2500});
    const left = opened.body;
    sessionId = left.sessionId;
    assert(typeof sessionId === 'string' && /^browser_[A-Za-z0-9_-]{32}$/.test(sessionId)
      && left.action === 'start' && left.workspace === workspace
      && left.browserEngine === 'chromium' && left.browserProduct === 'Google Chrome'
      && left.statusCode === 200 && left.title === route['/first']
      && (compact ? !Object.hasOwn(left,'url') : left.url === base + '/first')
      && !Object.hasOwn(left,'reused') && left.activeTabId === left.tabId
      && (compact ? !Object.hasOwn(left,'profile') : left.profile === 'persistent'),
    'Browser Start did not produce the expected public session shape.');
    assert.deepEqual(left.viewport,{width:801,height:602});
    const reused = await captureStart({work_id:workId,url:base + '/first',timeoutMs:2500});
    assert(reused.body.reused === true && reused.body.sessionId === sessionId
      && reused.body.activeTabId === left.tabId && reused.body.profile === 'persistent'
      && reused.body.statusCode === 200 && reused.body.title === route['/first']
      && (compact ? !Object.hasOwn(reused.body,'url') : reused.body.url === base + '/first')
      && !Object.hasOwn(reused.body,'viewport'));
    assert.deepEqual(cookieSeen,[false,true],'The disposable saved profile did not keep its synthetic cookie on reuse.');
    // Confirm Stop with the same installed owner before masking its inode.
    // Restoring the name does not restore the peer's original ctime pin.
    const retired = sessionId;
    const [stopLaunch,stopFrame] = marks();
    const stopped = clean(await call('stop',{sessionId,work_id:workId}));
    assert(stopped.status === 'stopped' && stopped.sessionId === retired,'The fixture Browser Stop did not drain.');
    sessionId = undefined;
    await waitForInstalledStage2Dispatch(peer.stage2Frames,stopFrame,{
      transport,routedBinding:'relai_browser:stop',label:'Browser Start fixture Stop',correlations:peer.stage2Correlations});
    assert.deepEqual(peer.launches.slice(stopLaunch),[true]);
    const before = marks(), pin = fs.lstatSync(canonical,{bigint:true});
    const withheld = canonical + '.tabs-withheld';
    assert(!fs.existsSync(withheld));
    fs.renameSync(canonical,withheld);
    try {
      const denied = await call('start',{profile:'ephemeral',url:base + '/start-denied'});
      const value = denied?.structuredContent;
      assert(denied?.isError === true && value?.ok === false && value.errorCode === 'NATIVE_ACTION_UNAVAILABLE'
        && (denied.content || []).every(part => part.type === 'text')
        && !['sessionId','activeTabId','tabId','viewport','url','title','tabs','browserEngine','profile','handoff',
          'browserProduct','reused','statusCode','createdAt','frames','ordinal','scheme','timeoutMs','browserStartRequest']
          .some(key => Object.hasOwn(value,key))
        && ![base,retired,cookie,...Object.values(route)].some(secret => JSON.stringify(denied).includes(secret)),
      'Withheld Browser Start published an unowned launch or prospective session data.');
      assert.deepEqual(marks(),before, 'Withheld Browser Start launched an owner or emitted success.');
    } finally { fs.renameSync(withheld,canonical); }
    const restored = fs.lstatSync(canonical,{bigint:true});
    assert(restored.dev === pin.dev && restored.ino === pin.ino,'The pinned Browser Tabs owner was not restored.');
    assert.deepEqual(visits,['/first','/first'],
      'Browser Start reuse must not visit a withheld or unexpected page.');
    return {dispatches:[...opened.dispatches,...reused.dispatches],workBound:true,launched:true,reused:true,
      syntheticCookieRetained:true,canonicalWithheld:true};
  } finally {
    try {
      if (sessionId) {
        const stopped = clean(await call('stop',{sessionId,work_id:workId}));
        assert(stopped.status === 'stopped' && stopped.sessionId === sessionId,'The fixture Browser Stop did not drain.');
      }
    } finally {
      if (page.listening) {
        const drain = once(page,'close');
        page.close();
        page.closeAllConnections();
        await drain;
      }
    }
  }
}

export async function checkInstalledBrowserTabs(options) {
  const {stage2Artifact, install, root, archiveSha, helperSha} = options;
  assert(stage2Artifact?.binaryPath && /^[a-f0-9]{64}$/.test(archiveSha));
  const packageRoot = path.join(install,'node_modules','rel-ai-mcp');
  const canonical = stage2Artifact.binaryPath;
  const pin = {serviceSha256:stage2Artifact.serviceSha256,releaseArtifactSha256:archiveSha};
  const observe = observeInstalledExecutableDescriptors([{
    binaryPath:canonical,sha256:pin.serviceSha256,kind:'canonical'
  }]);
  return withPrivateXvfb(root,async display => {
    const fixture = {...options, browserDisplay:display};
    const runStdio = (label, verify) => withInstalledReadFixture(fixture,label,async ({workspace,wrongWorkspace,project,state,home,config,open}) => {
      if (verify === checkInstalledComputerDisplays) enableFixtureDisplayReads(config,home);
      const peer = open();
      assert((await peer.call('server/discover')).result?.capabilities?.tools);
      const options = {workspace,wrongWorkspace,project,state,canonical,helperSha,serviceSha256:pin.serviceSha256,peer,transport:'stdio',parent:peer.pid,home,environment:display,
        invoke:async params => (await peer.call('tools/call',params)).result};
      const {verifyShutdown,watchdogChromePresent,...proof} = await verify(options);
      if (verifyShutdown) {
        await peer.drain();
        await verifyShutdown();
        (proof.stop ?? proof).ordinaryShutdownReaped = true;
        if (proof.interact) proof.interact.ordinaryShutdownReaped = true;
      }
      return proof;
    });
    const runHttp = (label, verify) => withInstalledReadFixture(fixture,label,async ({workspace,wrongWorkspace,project,home,config,state}) => {
      if (verify === checkInstalledComputerDisplays) enableFixtureDisplayReads(config,home);
      const token = randomBytes(32).toString('hex');
      const peer = {launches:[],stage2Frames:[],stage2Correlations:new Set()};
      let server;
      try {
        server = await startHttpTestServer({root:packageRoot,configPath:config,stateDir:state,token,
          onStderrLine:(line,pid) => {
            if (line.startsWith('REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH=')) peer.stage2Frames.push(line);
            const launch = /^\s*file: '([^']+)',?$/u.exec(line);
            if (launch) peer.launches.push(headedBrowserLaunch(launch[1]) ?? (observe(line,pid) === 'canonical'));
          }, env:{HOME:home,TMPDIR:home,PATH:path.dirname(process.execPath) + ':/usr/bin:/bin',LC_ALL:'C',
            DISPLAY:display.DISPLAY,XAUTHORITY:display.XAUTHORITY,WAYLAND_DISPLAY:'',
            REL_AI_MCP_DISABLE_UPDATE_CHECK:'1',REL_AI_MCP_ISOLATED:'0',REL_AI_REDUCED_BACKGROUND_WORK:'1',
            REL_AI_BROWSER_CHROMIUM_PATH:'',REL_AI_UI_CHROMIUM_PATH:'',
            REL_AI_CHATGPT_WEB_BEARER:'',REL_AI_CHATGPT_WEB_COOKIE:'',
            NODE_DEBUG:'child_process',REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH:'1'}});
      } catch { throw new Error('The private headed installed HTTP peer could not start.'); }
      const proof = await withHeadedHttpPeerDrain(server,async noteRequest => {
        const session = await createHttpMcpSession(server.base,{token});
        const options = {workspace,wrongWorkspace,project,state,canonical,helperSha,serviceSha256:pin.serviceSha256,peer,transport:'streamable-http',parent:server.child.pid,home,environment:display,
          invoke:async params => {
            noteRequest(params);
            const result = await session.request('tools/call',params);
            assert.equal(result.response.status,200);
            return result.body.result;
          }};
        return verify(options);
      });
      const {verifyShutdown,watchdogChromePresent,...receipt} = proof;
      if (verifyShutdown) {
        await verifyShutdown();
        (receipt.stop ?? receipt).ordinaryShutdownReaped = true;
        if (receipt.interact) receipt.interact.ordinaryShutdownReaped = true;
      }
      return receipt;
    });
    // A rename-and-restore changes canonical ctime even when inode and hash
    // are restored. Start each disposable peer after the prior mask and drain.
    const stdioStart = await runStdio('browser-start-stdio',checkBrowserStart);
    const stdio = await runStdio('browser-tabs-stdio',checkBrowserTabs);
    const stdioDisplays = await runStdio('displays-stdio',checkInstalledComputerDisplays);
    const stdioResumeOwnerLoss = await runStdio('resume-withheld-stdio',checkResumeOwnerLoss);
    const httpStart = await runHttp('browser-start-http',checkBrowserStart);
    const authenticatedHttp = await runHttp('browser-tabs-http',checkBrowserTabs);
    const httpDisplays = await runHttp('displays-http',checkInstalledComputerDisplays);
    const httpResumeOwnerLoss = await runHttp('resume-withheld-http',checkResumeOwnerLoss);
    // No cookie, display, executable path, bearer, or page metadata is
    // copied into artifact evidence; only independently measured pins.
    const {stop:stdioStop,...stdioTabs} = stdio;
    const {stop:httpStop,...httpTabs} = authenticatedHttp;
    return {
      tabs:{stdio:{...stdioTabs,computerDisplays:stdioDisplays,browserResumeOwnerLoss:stdioResumeOwnerLoss,...pin},
        authenticatedHttp:{...httpTabs,computerDisplays:httpDisplays,browserResumeOwnerLoss:httpResumeOwnerLoss,...pin}},
      start:{stdio:{...stdioStart,...pin},authenticatedHttp:{...httpStart,...pin}},
      stop:{stdio:{...stdioStop,...pin},authenticatedHttp:{...httpStop,...pin}}
    };
  });
}
