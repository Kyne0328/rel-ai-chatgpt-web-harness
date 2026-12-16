// Only these separate ordinary package peers receive an X11 connection.
import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { randomBytes } from 'node:crypto';
import { once } from 'node:events';
import fs from 'node:fs';
import http from 'node:http';
import path from 'node:path';
import { createInterface } from 'node:readline';
import { setTimeout as delay } from 'node:timers/promises';
import { createHttpMcpSession } from './http-mcp.mjs';
import { observeInstalledExecutableDescriptors, startHttpTestServer, waitForInstalledStage2Dispatch } from './http-test-server.mjs';
import { withInstalledReadFixture } from './installed-stdio-read-fixture.mjs';
import { checkInstalledComputerDisplays, enableFixtureDisplayReads } from './installed-computer-displays.mjs';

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

async function checkBrowserTabs({workspace, wrongWorkspace, invoke, canonical, peer, transport}) {
  const compact = transport === 'streamable-http';
  const route = { '/first': 'Installed tab one', '/second': 'Installed tab two' };
  const visits = [];
  const page = http.createServer((req,res) => {
    if (req.method !== 'GET' || !Object.hasOwn(route,req.url)
      || req.socket.remoteAddress !== '127.0.0.1' || req.headers.host !== '127.0.0.1:' + page.address().port) {
      return res.writeHead(404,{Connection:'close'}).end();
    }
    visits.push(req.url);
    res.writeHead(200,{'Content-Type':'text/html; charset=utf-8',
      'Content-Security-Policy':"default-src 'none'; base-uri 'none'",'Cache-Control':'no-store',Connection:'close'});
    res.end('<!doctype html><title>' + route[req.url] + '</title><main>Private fixture</main>');
  });
  let sessionId;
  const call = (action, args) => invoke({name:'relai_browser',arguments:{workspace,action,...args}});
  const clean = reply => {
    assert(reply?.isError === false && reply.structuredContent?.ok === true, 'Installed Browser fixture call failed.');
    return reply.structuredContent;
  };
  const reject = (reply, code) => {
    const body = reply?.structuredContent;
    assert(reply?.isError === true && body?.ok === false && body.errorCode === code,
      'Installed Browser Tabs did not refuse the scoped request.');
    assert(!['tabs','tabId','activeTabId','sessionId','title','url','count'].some(key => Object.hasOwn(body,key))
      && !JSON.stringify(reply).includes(sessionId) && !JSON.stringify(reply).includes(route['/first'])
      && !JSON.stringify(reply).includes(route['/second']), 'A refused Tabs call disclosed the browser inventory.');
  };
  const marks = () => [peer.launches.length,peer.stage2Frames.length];
  try {
    page.listen(0,'127.0.0.1');
    await once(page,'listening');
    const base = 'http://127.0.0.1:' + page.address().port;
    const left = clean(await call('start',{profile:'ephemeral',url:base + '/first'}));
    sessionId = left.sessionId;
    assert(typeof sessionId === 'string' && /^browser_[A-Za-z0-9_-]{32}$/.test(sessionId)
      && left.action === 'start' && left.workspace === workspace
      && (compact ? !Object.hasOwn(left,'profile') : left.profile === 'ephemeral'),
    'Browser Start did not produce the expected public session shape.');
    const right = clean(await call('open_tab',{sessionId,url:base + '/second'}));
    const [launch, frame] = marks();
    const tabs = clean(await call('tabs',{sessionId}));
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
    const before = marks(), pin = fs.lstatSync(canonical,{bigint:true});
    const withheld = canonical + '.tabs-withheld';
    assert(!fs.existsSync(withheld));
    fs.renameSync(canonical,withheld);
    try {
      reject(await call('tabs',{sessionId}), 'NATIVE_ACTION_UNAVAILABLE');
      assert.deepEqual(marks(),before, 'Withheld Browser Tabs launched an owner or emitted success.');
    } finally { fs.renameSync(withheld,canonical); }
    const restored = fs.lstatSync(canonical,{bigint:true});
    assert(restored.dev === pin.dev && restored.ino === pin.ino,'The pinned Browser Tabs owner was not restored.');
    assert.deepEqual(visits,['/first','/second'],'Tabs observed or denied a live session without navigation.');
    return {dispatches,twoOwnedTabs:true,wrongWorkspaceDenied:true,canonicalWithheld:true,closed:true};
  } finally {
    try {
      if (sessionId) {
        const stopped = clean(await call('stop',{sessionId}));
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
  const {stage2Artifact, install, root, archiveSha} = options;
  assert(stage2Artifact?.binaryPath && /^[a-f0-9]{64}$/.test(archiveSha));
  const packageRoot = path.join(install,'node_modules','rel-ai-mcp');
  const canonical = stage2Artifact.binaryPath;
  const pin = {serviceSha256:stage2Artifact.serviceSha256,releaseArtifactSha256:archiveSha};
  const observe = observeInstalledExecutableDescriptors([{
    binaryPath:canonical,sha256:pin.serviceSha256,kind:'canonical'
  }]);
  return withPrivateXvfb(root,async display => {
    const fixture = {...options, browserDisplay:display};
    const runStdio = (label, verify) => withInstalledReadFixture(fixture,label,async ({workspace,wrongWorkspace,home,config,open}) => {
      if (verify === checkInstalledComputerDisplays) enableFixtureDisplayReads(config,home);
      const peer = open();
      assert((await peer.call('server/discover')).result?.capabilities?.tools);
      const options = {workspace,wrongWorkspace,canonical,peer,transport:'stdio',home,environment:display,
        invoke:async params => (await peer.call('tools/call',params)).result};
      return verify(options);
    });
    const runHttp = (label, verify) => withInstalledReadFixture(fixture,label,async ({workspace,wrongWorkspace,home,config,state}) => {
      if (verify === checkInstalledComputerDisplays) enableFixtureDisplayReads(config,home);
      const token = randomBytes(32).toString('hex');
      const peer = {launches:[],stage2Frames:[],stage2Correlations:new Set()};
      let server;
      try {
        server = await startHttpTestServer({root:packageRoot,configPath:config,stateDir:state,token,
          onStderrLine:(line,pid) => {
            if (line.startsWith('REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH=')) peer.stage2Frames.push(line);
            if (/^\s*file: '/.test(line)) peer.launches.push(observe(line,pid) === 'canonical');
          }, env:{HOME:home,TMPDIR:home,PATH:path.dirname(process.execPath) + ':/usr/bin:/bin',LC_ALL:'C',
            DISPLAY:display.DISPLAY,XAUTHORITY:display.XAUTHORITY,WAYLAND_DISPLAY:'',
            REL_AI_MCP_DISABLE_UPDATE_CHECK:'1',REL_AI_MCP_ISOLATED:'0',REL_AI_REDUCED_BACKGROUND_WORK:'1',
            REL_AI_BROWSER_CHROMIUM_PATH:'',REL_AI_UI_CHROMIUM_PATH:'',
            REL_AI_CHATGPT_WEB_BEARER:'',REL_AI_CHATGPT_WEB_COOKIE:'',
            NODE_DEBUG:'child_process',REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH:'1'}});
      } catch { throw new Error('The private headed installed HTTP peer could not start.'); }
      try {
        const session = await createHttpMcpSession(server.base,{token});
        const options = {workspace,wrongWorkspace,canonical,peer,transport:'streamable-http',home,environment:display,
          invoke:async params => {
            const result = await session.request('tools/call',params);
            assert.equal(result.response.status,200);
            return result.body.result;
          }};
        return await verify(options);
      } finally {
        const drain = once(server.child,'close');
        const timer = setTimeout(() => server.child.kill('SIGKILL'),10_000);
        try {
          assert(server.child.kill('SIGTERM'),'The headed HTTP peer exited before normal drain.');
          assert.deepEqual(await drain,[0,null],'The headed HTTP peer did not exit normally.');
        } finally { clearTimeout(timer); }
      }
    });
    // A rename-and-restore changes canonical ctime even when inode and hash
    // are restored. Start each disposable peer after the prior mask and drain.
    const stdio = await runStdio('browser-tabs-stdio',checkBrowserTabs);
    const stdioDisplays = await runStdio('displays-stdio',checkInstalledComputerDisplays);
    const authenticatedHttp = await runHttp('browser-tabs-http',checkBrowserTabs);
    const httpDisplays = await runHttp('displays-http',checkInstalledComputerDisplays);
    // No cookie, display, executable path, bearer, or page metadata is
    // copied into artifact evidence; only independently measured pins.
    return {stdio:{...stdio,computerDisplays:stdioDisplays,...pin},
      authenticatedHttp:{...authenticatedHttp,computerDisplays:httpDisplays,...pin}};
  });
}
