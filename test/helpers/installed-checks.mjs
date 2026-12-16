// Exercise the public installed action and the real Edit -> Checks call on
// disposable test-owned projects. Never call a private launcher directly.
import assert from 'node:assert/strict';
import { createHash, randomUUID } from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { createServer } from 'node:http';
import { once } from 'node:events';
import { inspect } from 'node:util';
import { waitForInstalledStage2Dispatch } from './http-test-server.mjs';

// Identify the one ordinary TypeScript transport by both executable and
// complete argv. It can never satisfy a Rust owner/descriptor observation.
// Retain only a match counter, not Node's environment diagnostics.
export function observeInstalledTypeScript(packageRoot) {
  const argv = [process.execPath,path.join(packageRoot,'node_modules','typescript','bin','tsc'),'--lsp','--stdio'];
  return observeExactCommand(argv);
}

// The installed fixture has no Zoekt index. Verify only its exact read-only
// lexical lookup; arbitrary Git invocations must still fail the stdio gate.
export function observeInstalledRelatedGit(state,pid) {
  // runProcess adds the existing hardening prefix. Only its per-process
  // 12-byte random suffix varies; the state root and PID must be exact.
  const hooks = 'core.hooksPath=' + path.join(state,'.disabled-git-hooks-' + pid + '-');
  const fixed = hooks + '0'.repeat(24);
  const match = observeExactCommand(['/usr/bin/git','-c',fixed,'-c','core.fsmonitor=false',
    '-c','commit.gpgSign=false','-c','tag.gpgSign=false','-c','push.gpgSign=false',
    'grep','-l','-I','--untracked','--no-color','-i','-F','-e','relaiinstalledsymbol']);
  return line => {
    const value = line.trim();
    const nonce = value.slice(-26,-2);
    return match(/^[0-9a-f]{24}$/.test(nonce) && value === inspect(hooks+nonce) + ','
      ? inspect(fixed) + ',' : value);
  };
}

function observeExactCommand(argv) {
  const fields = argv.map((arg,i) => inspect(arg) + (i === argv.length-1 ? '' : ','));
  const lines = ['args: [',...fields,'],'];
  const flat = 'args: [ ' + argv.map(arg => inspect(arg)).join(', ') + ' ],';
  let matched = 0;
  return line => {
    const value = line.trim();
    if (value.startsWith('file: ')) {
      const provider = matched === lines.length && value === 'file: ' + inspect(argv[0]) + ',';
      matched = 0;
      return provider;
    }
    if (value === flat) matched = lines.length;
    else if (value === lines[0]) matched = 1;
    else if (matched > 0 && matched < lines.length) matched = value === lines[matched] ? matched + 1 : 0;
    return false;
  };
}

// Give the external observer time to open the live unit descriptor; only
// its exact SHA, inode and command result (never elapsed time) are evidence.
const check = "/usr/bin/sleep 0.25 && printf '%s\\n' 'InstalledChecksFixture'";
const workspace = 'diagnostics-fixture';
const checksArgs = {action:'checks',check,fullOutput:true,timeoutMs:11000};
// Bind the original dispatch before requesting any separate retained result.
async function witnessed(peer,transport,invoke,params,receipt,alias = workspace) {
  const semantic = params.name === 'relai_search' && params.arguments.action === 'semantic';
  const inspect = params.name === 'relai_inspect';
  if (inspect) assert(['diagnostics','symbol','trace','hover','references','definition','implementation','impact','related','architecture','audit'].includes(params.arguments.action));
  const label = semantic ? 'Semantic search' : inspect ? 'Inspect ' + params.arguments.action : 'Checks';
  const {stage2Frames,stage2Correlations:correlations} = peer;
  const owners = before => peer.launches.slice(before).filter(owner => owner !== 'git-observation');
  const frames = stage2Frames.length, before = peer.launches.length;
  const reply = await invoke(params);
  assert.equal(reply?.isError,false,reply?.structuredContent?.error || label + ' operation failed');
  const value = reply.structuredContent;
  const edit = params.name === 'relai_edit';
  if (edit) {
    // The outer Edit acknowledgement follows its nested validation. Each
    // must have an independent per-request receipt, not just a visible child.
    const until = Date.now() + 5_000;
    while (stage2Frames.length < frames + 2 && Date.now() < until) {
      await new Promise(resolve => setTimeout(resolve, 5));
    }
    assert.equal(stage2Frames.length,frames + 2);
    receipt.dispatches.push(...await waitForInstalledStage2Dispatch(stage2Frames.slice(frames,frames+1),0,{
      transport,label:'post-Edit Checks',routedBinding:'relai_validate:checks',correlations
    }));
    receipt.editDispatches = await waitForInstalledStage2Dispatch(stage2Frames,frames+1,{
      transport,label:'outer Edit',routedBinding:'relai_edit:default',correlations
    });
  } else receipt.dispatches.push(...await waitForInstalledStage2Dispatch(stage2Frames,frames,{
    transport,label:'public ' + label,routedBinding:semantic ? 'relai_search:semantic' : inspect ? 'relai_inspect:' + params.arguments.action : 'relai_validate:checks',correlations
  }));
  // Only the initial Hover starts the installed provider. Stdio tracks
  // non-owner executables separately and asserts the same unique launch.
  const firstHover = inspect && params.arguments.action === 'hover' && receipt.dispatches.length === 1;
  assert.deepEqual(owners(before),firstHover && transport === 'streamable-http'
    ? ['canonical','typescript-observation'] : (inspect || semantic) ? ['canonical'] : Array(edit ? 3 : 2).fill('canonical'));
  if (value.status !== 'running') return value;

  // Work.status omits retained bodies. Retrieve this operationId exactly once
  // through Work.result, never re-submit the check or an already-applied Edit.
  const {operationId} = value, workId = params.arguments.work_id;
  assert.match(operationId,/^fallback_[A-Za-z0-9_-]{20,160}$/);
  const resultStart = stage2Frames.length, resultBefore = peer.launches.length;
  const result = await invoke({name:'relai_work',arguments:{
    action:'result',workspace:alias,operationId,waitMs:5000,maxResponseBytes:524288,
    ...(workId ? {work_id:workId} : {})
  }});
  assert.equal(result?.isError,false,result?.structuredContent?.error || 'Retained ' + label + ' result unavailable');
  receipt.resultDispatches.push(...await waitForInstalledStage2Dispatch(stage2Frames,resultStart,{
    transport,label:'retained ' + label + ' result',routedBinding:'relai_work:result',correlations
  }));
  assert.deepEqual(owners(resultBefore),['canonical']);
  const row = result.structuredContent.backgroundOperation;
  assert.deepEqual([row?.workspace,row?.tool,row?.operationId,row?.work_id],[alias,params.name,operationId,workId]);
  assert.deepEqual([row.status,row.resultAvailable,row.result?.ok],['completed',true,true]);
  return row.result;
}

// Inspect only *new direct children of this disposable service*, never
// ambient browsers. Neither the PID, the temporary path nor browser argv
// enters the public result or the release evidence.
export function directUiChildren(parent) {
  const tasks = '/proc/' + parent + '/task/';
  const children = new Set();
  for (const tid of fs.readdirSync(tasks)) {
    try {
      for (const pid of fs.readFileSync(tasks + tid + '/children','ascii').trim().split(/\s+/)) {
        if (pid) children.add(pid);
      }
    } catch (error) { if (error.code !== 'ENOENT') throw error; }
  }
  return children;
}

export function disposableChrome(parent,previous,tmp,{headless = true,seenProfiles} = {}) {
  const matches = [];
  const executable = '/opt/google/chrome/chrome';
  const pin = fs.statSync(executable,{bigint:true});
  const same = (a,b) => a.dev === b.dev && a.ino === b.ino;
  for (const pid of directUiChildren(parent)) {
    if (previous.has(pid)) continue;
    const proc = '/proc/' + pid;
    try {
      if (fs.realpathSync(proc + '/exe') !== executable) continue;
      assert(same(fs.statSync(proc + '/exe',{bigint:true}),pin));
      const args = fs.readFileSync(proc + '/cmdline','utf8').split('\0');
      const profiles = args.filter(arg => arg.startsWith('--user-data-dir='));
      assert((headless ? args.includes('--headless') : !args.some(arg => /^--headless(?:=|$)/.test(arg)))
        && args.includes('--remote-debugging-pipe') && profiles.length === 1);
      const profile = profiles[0].slice('--user-data-dir='.length);
      if (seenProfiles) {
        assert(!seenProfiles.has(profile),'A disposable browser reused an earlier fixture profile.');
        seenProfiles.add(profile);
      }
      assert(path.dirname(profile) === tmp && /^playwright_chromiumdev_profile-[A-Za-z0-9]+$/.test(path.basename(profile)));
      const leaf = fs.lstatSync(profile,{bigint:true});
      assert(leaf.isDirectory() && fs.realpathSync(profile) === profile);
      if (!headless) assert(leaf.uid === BigInt(process.getuid()) && !(leaf.mode & 0o077n));
      const identity = () => {
        const stat = fs.readFileSync(proc + '/stat','utf8');
        const columns = stat.slice(stat.lastIndexOf(') ') + 2).split(' ');
        assert.equal(Number(columns[1]),parent);
        return columns[19];
      };
      const startTime = identity();
      matches.push({
        present() {
          assert.equal(identity(),startTime);
          assert(same(fs.lstatSync(profile,{bigint:true}),leaf)
            && fs.realpathSync(profile) === profile && same(fs.statSync(proc + '/exe',{bigint:true}),pin));
        },
        async drained() {
          const deadline = Date.now() + 5000;
          while ((fs.existsSync(proc) || fs.existsSync(profile)) && Date.now() < deadline)
            await new Promise(resolve => setTimeout(resolve,10));
          assert(!fs.existsSync(proc) && !fs.existsSync(profile),'The owned browser or temporary profile did not drain');
        }
      });
    } catch (error) { if (!['ENOENT','ESRCH'].includes(error.code)) throw error; }
  }
  assert.equal(matches.length,1,'Expected one new owned disposable Playwright Chromium');
  return matches[0];
}

export async function installedUiStop({workspace:alias,work_id,transport,peer,invoke,parent,tmp}) {
  const {stage2Frames,stage2Correlations:correlations} = peer;
  const scope = {workspace:alias,...(work_id ? {work_id} : {})};
  const request = args => invoke({name:'relai_ui',arguments:args});
  const stop = sessionId => ({...scope,action:'stop',sessionId});
  const fullPage = transport === 'streamable-http';
  const screenshot = sessionId => ({...scope,action:'screenshot',sessionId,...(fullPage ? {fullPage:true} : {})});
  const snapshot = sessionId => ({...scope,action:'snapshot',sessionId,timeoutMs:2500});
  const reload = sessionId => ({...scope,action:'reload',sessionId,timeoutMs:2500});
  const network = (sessionId,clear) => ({...scope,action:'network',sessionId,maxEntries:1.75,clear});
  const consoleRead = (sessionId,clear) => ({...scope,action:'console',sessionId,maxEntries:2.75,clear});
  const interact = (sessionId,denial = false) => ({...scope,action:'interact',sessionId,interaction:'click',
    target:{by:'text',value:denial ? 'Refusal witness' : 'Reveal fixture',exact:true},timeoutMs:2500});
  const navigate = sessionId => ({...scope,action:'navigate',sessionId,route:'/?navigate=begin'});
  const viewport = sessionId => ({...scope,action:'viewport',sessionId,width:901.875,height:733.25});
  assert(fs.realpathSync('/usr/bin/google-chrome') === '/opt/google/chrome/google-chrome'
    && fs.statSync('/opt/google/chrome/chrome').isFile(),
  'The existing runner Google Chrome installation is required; do not install another browser');
  let visits = 0;
  const navigationVisits = [];
  const missingScript = '/owned-network.js?synthetic-network-private';
  let networkVisits = 0;
  // A synchronous same-origin 404 precedes the bounded Console tail and DOMContentLoaded.
  const networkScript = "const req=new XMLHttpRequest();req.open('GET','" + missingScript + "',false);req.send();";
  const networkHash = createHash('sha256').update(networkScript).digest('base64');
  const consoleScript = "for(let i=1;i<=301;i++) console.log('relai-owned-console-'+i);";
  const consoleHash = createHash('sha256').update(consoleScript).digest('base64');
  const consoleMarkup = '<link rel="icon" href="data:,"><script>' + consoleScript + '</script>';
  const page = createServer((req,res) => {
    if (req.socket.remoteAddress !== '127.0.0.1' || req.method !== 'GET'
      || req.headers.host !== '127.0.0.1:' + page.address().port
      || !['/','/?navigate=begin','/?navigate=end',missingScript].includes(req.url)) return res.writeHead(404).end();
    if (req.url === missingScript) {
      networkVisits++;
      return res.writeHead(404,{'Content-Type':'text/plain','X-Content-Type-Options':'nosniff',
        'Cache-Control':'no-store',Connection:'close'}).end();
    }
    const seedConsole = req.url === '/?navigate=end' || req.url === '/' && visits >= 2;
    const destination = req.url === '/?navigate=end';
    const csp = "default-src 'none'; base-uri 'none'" + (seedConsole ? "; script-src 'sha256-" + consoleHash + "'"
      + (destination ? " 'sha256-" + networkHash + "'; connect-src 'self'" : '') + "; img-src data:" : '');
    const headers = {'Content-Type':'text/html; charset=utf-8','Content-Security-Policy':csp,
      'Cache-Control':'no-store',Connection:'close'};
    if (req.url === '/?navigate=begin') {
      navigationVisits.push('redirect');
      return res.writeHead(302,{...headers,Location:'/?navigate=end'}).end();
    }
    if (destination) {
      navigationVisits.push('document');
      return res.writeHead(200,headers).end('<!doctype html><title>Owned navigation fixture</title><main>Private fixture</main>'
        + '<script>' + networkScript + '</script>' + consoleMarkup);
    }
    visits++;
    res.writeHead(200,headers).end('<!doctype html><title>Owned UI fixture</title><main><h1>Owned accessibility Ω</h1><details><summary>Reveal fixture</summary><h2>Interaction confirmed</h2></details><a href="/?navigate=begin">Refusal witness</a><svg aria-hidden="true" width="1" height="860"></svg></main>' + (seedConsole ? consoleMarkup : ''));
  });
  let retained = false, port, closing;
  const closePage = () => closing ??= new Promise(resolve => {
    page.close(resolve);
    page.closeAllConnections();
  });
  const baseline = () => [peer.launches.length,peer.otherLaunches?.length,stage2Frames.length];
  const start = async () => {
    const children = directUiChildren(parent);
    const prior = visits, [launch,other,frame] = baseline();
    const reply = await request({...scope,action:'start',host:'127.0.0.1',port,route:'/',headless:true});
    assert.equal(reply?.isError,false,reply?.structuredContent?.errorCode);
    const body = reply.structuredContent;
    assert.deepEqual([body.ok,body.action,body.workspace,body.browserEngine,body.browserProduct,
      body.statusCode,body.url,body.title,visits],[true,'start',alias,'chromium','Google Chrome',
      200,'http://127.0.0.1:' + port + '/','Owned UI fixture',prior + 1]);
    assert.match(body.sessionId,/^ui_[a-zA-Z0-9_-]{32}$/);
    const dispatches = await waitForInstalledStage2Dispatch(stage2Frames,frame,{
      transport,label:'public UI Start',routedBinding:'relai_ui:start',correlations
    });
    const launches = peer.launches.slice(launch);
    assert.equal(launches.filter(name => name === 'canonical').length,1);
    const programs = peer.otherLaunches ? peer.otherLaunches.slice(other) : launches.filter(name => name !== 'canonical');
    if (peer.otherLaunches) assert.deepEqual(launches,['canonical']);
    // Discovery uses six synchronous which calls. Only async spawn is
    // reported by some Node versions; always require the real Chrome launch.
    assert(programs.filter(name => name === '/usr/bin/google-chrome').length === 1
      && programs.filter(name => name === 'which').length <= 6
      && programs.every(name => ['which','/usr/bin/google-chrome'].includes(name)),
    'The UI fixture launched an unexpected program');
    return {id:body.sessionId,chrome:disposableChrome(parent,children,tmp),dispatches};
  };
  const denied = async (args,code,chrome) => {
    const before = baseline();
    const response = await request(args);
    const value = response?.structuredContent;
    assert.deepEqual([response?.isError,value?.ok,value?.errorCode],[true,false,code]);
    for (const key of ['sessionId','status','ordinal','closeFailed','browserEngine','url','viewport','width','height','title','snapshot','truncated','units','suffix','statusCode'])
      assert(!Object.hasOwn(value,key));
    if (args.action === 'start') {
      for (const key of ['origin','allowedPorts','browserProduct','createdAt','image']) assert(!Object.hasOwn(value,key));
      assert(response.content?.every(part => part.type === 'text'));
    }
    if (args.action === 'console' || args.action === 'network') {
      assert(!['consoleEntries','networkEntries','count','cleared','limit','maxEntries','clear'].some(key => Object.hasOwn(value,key)));
      assert(response.content?.every(part => part.type === 'text'));
    }
    if (args.action === 'interact') {
      assert(!['interaction','interactionFacts','target','timeoutMs','input','key','selectValue','state'].some(key => Object.hasOwn(value,key)));
      assert(response.content?.every(part => part.type === 'text'));
    }
    if (args.action === 'screenshot' || args.action === 'navigate') {
      assert(!Object.hasOwn(value,'image') && response.content?.every(part => part.type === 'text'));
      if (args.action === 'navigate') assert(!['route','routeFacts','timeoutMs'].some(key => Object.hasOwn(value,key)));
    }
    assert.deepEqual(baseline(),before);
    chrome?.present();
  };
  try {
    page.listen(0,'127.0.0.1');
    await once(page,'listening');
    port = page.address().port;
    const first = await start();
    await denied({workspace:'process-other',action:'stop',sessionId:first.id},
      'UI_SESSION_WORKSPACE_MISMATCH',first.chrome);
    await denied({workspace:'process-other',action:'viewport',sessionId:first.id,width:901.875,height:733.25},
      'UI_SESSION_WORKSPACE_MISMATCH',first.chrome);
    const [resizeLaunch,resizeOther,resizeFrames] = baseline();
    const resized = await request(viewport(first.id));
    assert.equal(resized?.isError,false,resized?.structuredContent?.errorCode);
    const view = resized.structuredContent;
    assert.deepEqual([view.ok,view.action,view.workspace,view.sessionId,view.viewport,view.url,visits],
      [true,'viewport',alias,first.id,{width:901,height:733},'http://127.0.0.1:' + port + '/',1]);
    for (const key of ['width','height','ordinal','profile','closeFailed','browserEngine']) assert(!Object.hasOwn(view,key));
    const resizeDispatches = await waitForInstalledStage2Dispatch(stage2Frames,resizeFrames,{
      transport,label:'public UI Viewport',routedBinding:'relai_ui:viewport',correlations
    });
    assert.deepEqual(peer.launches.slice(resizeLaunch),['canonical']);
    assert.equal(peer.otherLaunches?.length,resizeOther);
    first.chrome.present();
    await denied({...interact(first.id,true),workspace:'process-other',work_id:undefined},
      'UI_SESSION_WORKSPACE_MISMATCH',first.chrome);
    assert.deepEqual(navigationVisits,[]);
    const [interactLaunch,interactOther,interactFrames] = baseline();
    const clicked = await request(interact(first.id));
    assert.equal(clicked?.isError,false,clicked?.structuredContent?.errorCode);
    const effect = clicked.structuredContent;
    assert.deepEqual([effect.ok,effect.action,effect.workspace,effect.sessionId,effect.url,effect.title,visits,navigationVisits],
      [true,'interact',alias,first.id,view.url,'Owned UI fixture',1,[]]);
    if (transport === 'streamable-http') {
      // The compact connector omits identical input echoes on both stock
      // and Rust. The retained session's Snapshot below proves the effect.
      assert(!Object.hasOwn(effect,'interaction') && !Object.hasOwn(effect,'target'));
    } else {
      assert.deepEqual([effect.interaction,effect.target],['click',interact(first.id).target]);
    }
    for (const key of ['ordinal','input','key','selectValue','interactionFacts','state','timeoutMs']) assert(!Object.hasOwn(effect,key));
    const interactDispatches = await waitForInstalledStage2Dispatch(stage2Frames,interactFrames,{
      transport,label:'public UI Interact',routedBinding:'relai_ui:interact',correlations
    });
    assert.deepEqual(peer.launches.slice(interactLaunch),['canonical']);
    assert.equal(peer.otherLaunches?.length,interactOther);
    first.chrome.present();
    await denied({...snapshot(first.id),workspace:'process-other',work_id:undefined},
      'UI_SESSION_WORKSPACE_MISMATCH',first.chrome);
    const [snapshotLaunch,snapshotOther,snapshotFrames] = baseline();
    const snapshotReply = await request(snapshot(first.id));
    assert.equal(snapshotReply?.isError,false,snapshotReply?.structuredContent?.errorCode);
    const data = snapshotReply.structuredContent;
    assert.deepEqual([data.ok,data.action,data.workspace,data.sessionId,data.url,data.title,data.truncated,visits],
      [true,'snapshot',alias,first.id,'http://127.0.0.1:' + port + '/','Owned UI fixture',false,1]);
    assert.match(data.snapshot,/heading "Interaction confirmed" \[level=2\]/u);
    assert.match(data.snapshot,/heading "Owned accessibility Ω" \[level=1\]/u);
    for (const key of ['units','maxUnits','suffix','profile','ordinal','browserEngine']) assert(!Object.hasOwn(data,key));
    const snapshotDispatches = await waitForInstalledStage2Dispatch(stage2Frames,snapshotFrames,{
      transport,label:'public UI Snapshot',routedBinding:'relai_ui:snapshot',correlations
    });
    assert.deepEqual(peer.launches.slice(snapshotLaunch),['canonical']);
    assert.equal(peer.otherLaunches?.length,snapshotOther);
    first.chrome.present();
    await denied({...reload(first.id),workspace:'process-other',work_id:undefined},
      'UI_SESSION_WORKSPACE_MISMATCH',first.chrome);
    assert.equal(visits,1,'Wrong-workspace reload reached the page');
    const [reloadLaunch,reloadOther,reloadFrames] = baseline();
    const reloadReply = await request(reload(first.id));
    assert.equal(reloadReply?.isError,false,reloadReply?.structuredContent?.errorCode);
    const refreshed = reloadReply.structuredContent;
    assert.deepEqual([refreshed.ok,refreshed.action,refreshed.workspace,refreshed.sessionId,
      refreshed.url,refreshed.title,refreshed.statusCode,visits],
    [true,'reload',alias,first.id,data.url,data.title,200,2]);
    for (const key of ['ordinal','profile','browserEngine','timeoutMs','snapshot']) assert(!Object.hasOwn(refreshed,key));
    const reloadDispatches = await waitForInstalledStage2Dispatch(stage2Frames,reloadFrames,{
      transport,label:'public UI Reload',routedBinding:'relai_ui:reload',correlations
    });
    assert.deepEqual(peer.launches.slice(reloadLaunch),['canonical']);
    assert.equal(peer.otherLaunches?.length,reloadOther);
    first.chrome.present();
    await denied({...screenshot(first.id),workspace:'process-other',work_id:undefined},
      'UI_SESSION_WORKSPACE_MISMATCH',first.chrome);
    assert.equal(visits,2,'Wrong-workspace screenshot reached the page');
    const [shotLaunch,shotOther,shotFrames] = baseline();
    const shot = await request(screenshot(first.id));
    assert.equal(shot?.isError,false,shot?.structuredContent?.errorCode);
    const picture = shot.structuredContent;
    const parts = shot.content?.filter(part => part.type === 'image');
    assert.deepEqual([picture.ok,picture.action,picture.workspace,picture.sessionId,picture.url,picture.title,picture.viewport,visits],
      [true,'screenshot',alias,first.id,data.url,data.title,{width:901,height:733},2]);
    assert(parts?.length === 1 && parts[0].mimeType === 'image/png' && typeof parts[0].data === 'string'
      && parts[0].data.length <= 128 * 1024 && picture.image?.mimeType === 'image/png'
      && picture.image.fullPage === fullPage && !Object.hasOwn(picture.image,'data')
      && !['ordinal','profile','browserEngine'].some(key => Object.hasOwn(picture,key)),
    'Expected one private-fixture PNG in MCP image content and metadata only in structured content');
    const png = Buffer.from(parts[0].data,'base64');
    assert(png.length >= 24 && png.length === picture.image.bytes
      && png.subarray(0,8).toString('hex') === '89504e470d0a1a0a'
      && png.readUInt32BE(8) === 13 && png.toString('ascii',12,16) === 'IHDR'
      && png.readUInt32BE(16) === 901 && picture.image.width === 901
      && png.readUInt32BE(20) === picture.image.height
      && (fullPage ? picture.image.height >= 860 : picture.image.height === 733),
    'The actual returned PNG does not match the owned page and requested capture dimensions');
    const shotDispatches = await waitForInstalledStage2Dispatch(stage2Frames,shotFrames,{
      transport,label:'public UI Screenshot',routedBinding:'relai_ui:screenshot',correlations
    });
    assert.deepEqual(peer.launches.slice(shotLaunch),['canonical']);
    assert.equal(peer.otherLaunches?.length,shotOther);
    first.chrome.present();
    await denied({...navigate(first.id),workspace:'process-other',work_id:undefined},
      'UI_SESSION_WORKSPACE_MISMATCH',first.chrome);
    assert.equal(navigationVisits.length,0,'Wrong-workspace navigation reached the page');
    const [navigateLaunch,navigateOther,navigateFrames] = baseline();
    const navigated = await request(navigate(first.id));
    assert.equal(navigated?.isError,false,navigated?.structuredContent?.errorCode);
    const navigatedPage = navigated.structuredContent;
    assert.deepEqual([navigatedPage.ok,navigatedPage.action,navigatedPage.workspace,navigatedPage.sessionId,
      navigatedPage.url,navigatedPage.title,navigatedPage.statusCode,visits,navigationVisits],
    [true,'navigate',alias,first.id,data.url + '?[redacted]','Owned navigation fixture',200,2,['redirect','document']]);
    for (const key of ['ordinal','route','routeFacts','timeoutMs','profile','browserEngine','image'])
      assert(!Object.hasOwn(navigatedPage,key));
    const navigateDispatches = await waitForInstalledStage2Dispatch(stage2Frames,navigateFrames,{
      transport,label:'public UI Navigate',routedBinding:'relai_ui:navigate',correlations
    });
    assert.deepEqual(peer.launches.slice(navigateLaunch),['canonical']);
    assert.equal(peer.otherLaunches?.length,navigateOther);
    first.chrome.present();
    await denied({...consoleRead(first.id,true),workspace:'process-other',work_id:undefined},
      'UI_SESSION_WORKSPACE_MISMATCH',first.chrome);
    const consoleDispatches = [];
    for (const clear of [true,false]) {
      const [consoleLaunch,consoleOther,consoleFrames] = baseline();
      const reply = await request(consoleRead(first.id,clear));
      assert.equal(reply?.isError,false,reply?.structuredContent?.errorCode);
      const output = reply.structuredContent;
      const texts = clear ? ['relai-owned-console-300','relai-owned-console-301'] : [];
      assert.deepEqual([output.ok,output.action,output.workspace,output.sessionId,output.url,output.count,output.cleared],
        [true,'console',alias,first.id,navigatedPage.url,texts.length,clear]);
      if (!clear && transport === 'streamable-http') {
        assert(!Object.hasOwn(output,'consoleEntries'));
      } else {
        assert.deepEqual(output.consoleEntries.map(entry => [entry.type,entry.text,entry.url]),
          texts.map(value => ['log',value,navigatedPage.url]));
        assert(output.consoleEntries.every(entry => typeof entry.at === 'string' && entry.at.endsWith('Z')));
      }
      assert(!['ordinal','limit','maxEntries','profile','browserEngine'].some(key => Object.hasOwn(output,key)));
      consoleDispatches.push(...await waitForInstalledStage2Dispatch(stage2Frames,consoleFrames,{
        transport,label:'public UI Console',routedBinding:'relai_ui:console',correlations
      }));
      assert.deepEqual(peer.launches.slice(consoleLaunch),['canonical']);
      assert.equal(peer.otherLaunches?.length,consoleOther);
      assert.deepEqual([visits,navigationVisits],[2,['redirect','document']]);
      first.chrome.present();
    }
    await denied({...network(first.id,true),workspace:'process-other',work_id:undefined},
      'UI_SESSION_WORKSPACE_MISMATCH',first.chrome);
    assert.equal(networkVisits,1,'The recorded 404 must occur once before the buffer read');
    const networkDispatches = [];
    for (const clear of [true,false]) {
      const [networkLaunch,networkOther,networkFrames] = baseline();
      const reply = await request(network(first.id,clear));
      assert.equal(reply?.isError,false,reply?.structuredContent?.errorCode);
      const body = reply.structuredContent;
      assert(!JSON.stringify(reply).includes('synthetic-network-private'));
      assert.deepEqual([body.ok,body.action,body.workspace,body.sessionId,body.url,body.count,body.cleared],
        [true,'network',alias,first.id,navigatedPage.url,clear ? 1 : 0,clear]);
      if (clear) {
        assert(Array.isArray(body.networkEntries) && body.networkEntries.length === 1);
        const [{at,...entry}] = body.networkEntries;
        assert.match(at,/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}\.\d{3}Z$/);
        assert.deepEqual(entry,{type:'http_error',method:'GET',statusCode:404,
          url:'http://127.0.0.1:' + port + '/owned-network.js?[redacted]'});
      } else if (transport === 'stdio') {
        assert.deepEqual(body.networkEntries,[]);
      } else {
        assert(!Object.hasOwn(body,'networkEntries'),'Compact HTTP must omit the empty diagnostics array');
      }
      assert(!['consoleEntries','ordinal','clear','maxEntries'].some(key => Object.hasOwn(body,key)));
      networkDispatches.push(...await waitForInstalledStage2Dispatch(stage2Frames,networkFrames,{
        transport,label:'public UI Network',routedBinding:'relai_ui:network',correlations
      }));
      assert.deepEqual(peer.launches.slice(networkLaunch),['canonical']);
      assert.equal(peer.otherLaunches?.length,networkOther);
      assert.deepEqual([visits,navigationVisits],[2,['redirect','document']]);
      assert.equal(networkVisits,1,'Reading the captured buffer cannot make a browser request');
      first.chrome.present();
    }
    const [launch,other,frames] = baseline();
    const response = await request(stop(first.id));
    assert.equal(response?.isError,false,response?.structuredContent?.errorCode);
    const body = response.structuredContent;
    assert.deepEqual([body.ok,body.action,body.workspace,body.sessionId,body.status],[true,'stop',alias,first.id,'stopped']);
    for (const key of ['ordinal','closeFailed','profile','browserEngine','url']) assert(!Object.hasOwn(body,key));
    const dispatches = await waitForInstalledStage2Dispatch(stage2Frames,frames,{
      transport,label:'public UI Stop',routedBinding:'relai_ui:stop',correlations
    });
    assert.deepEqual(peer.launches.slice(launch),['canonical']);
    assert.equal(peer.otherLaunches?.length,other);
    await first.chrome.drained();
    await denied(stop(first.id),'UI_SESSION_NOT_FOUND');
    // Inode withholding invalidates the owner for this service lifetime.
    // Use a fresh live session and require ordinary shutdown to reap it.
    const second = await start();
    assert.notEqual(first.id,second.id);
    retained = true;
    return {dispatches,workAfterRestart:Boolean(work_id),wrongWorkspaceDenied:true,closedAndReaped:true,
      uiStart:{dispatches:[...first.dispatches,...second.dispatches],workAfterRestart:Boolean(work_id),
        verifiedOwnedStarts:2,withheldProspectiveScope:true},closePage,uiScreenshot:{dispatches:shotDispatches,workAfterRestart:Boolean(work_id),wrongWorkspaceDenied:true,fullPage,confirmedPng:true},
      uiNetwork:{dispatches:networkDispatches,workAfterRestart:Boolean(work_id),wrongWorkspaceDenied:true,
        redactedLocalError:true,clearedWholeBuffer:true},
      uiConsole:{dispatches:consoleDispatches,workAfterRestart:Boolean(work_id),wrongWorkspaceDenied:true,
        exactBoundedTail:true,clearedWholeBuffer:true},
      uiInteract:{dispatches:interactDispatches,workAfterRestart:Boolean(work_id),wrongWorkspaceDenied:true,confirmedDisclosure:true},
      uiNavigate:{dispatches:navigateDispatches,workAfterRestart:Boolean(work_id),wrongWorkspaceDenied:true,confirmedRedirect:true,redactedQuery:true},
      uiReload:{dispatches:reloadDispatches,workAfterRestart:Boolean(work_id),wrongWorkspaceDenied:true,samePageRefreshed:true},
      uiSnapshot:{dispatches:snapshotDispatches,workAfterRestart:Boolean(work_id),wrongWorkspaceDenied:true,retainedAccessibility:true},
      uiViewport:{dispatches:resizeDispatches,workAfterRestart:Boolean(work_id),wrongWorkspaceDenied:true,confirmedDimensions:true},
      verifiedAbsent:true,verifyLoss:async () => {
        try {
          const startVisits = visits;
          const beforeChildren = [...directUiChildren(parent)].sort();
          const getProfiles = () => fs.readdirSync(tmp).filter(name => /^playwright_chromiumdev_profile-[A-Za-z0-9]+$/.test(name)).sort();
          const beforeProfiles = getProfiles();
          // No Work id: the retained live Work-scoped browser cannot make
          // this otherwise admissible request fail for a duplicate session.
          // A distinct valid width avoids matching a completed replay.
          await denied({workspace:alias,independent:true,action:'start',host:'127.0.0.1',port,route:'/',headless:true,width:1441},
            'NATIVE_ACTION_UNAVAILABLE',second.chrome);
          assert.deepEqual([visits,[...directUiChildren(parent)].sort(),getProfiles()],
            [startVisits,beforeChildren,beforeProfiles],'Missing Start owner launched a prospective browser');
          await denied(snapshot(second.id),'NATIVE_ACTION_UNAVAILABLE',second.chrome);
          await denied(viewport(second.id),'NATIVE_ACTION_UNAVAILABLE',second.chrome);
          const prior = visits;
          await denied(reload(second.id),'NATIVE_ACTION_UNAVAILABLE',second.chrome);
          assert.equal(visits,prior,'Withheld reload reached the original live page');
          await denied(screenshot(second.id),'NATIVE_ACTION_UNAVAILABLE',second.chrome);
          assert.equal(visits,prior,'Withheld screenshot must not change the page');
          await denied(interact(second.id,true),'NATIVE_ACTION_UNAVAILABLE',second.chrome);
          assert.deepEqual(navigationVisits,['redirect','document'],'Withheld interaction reached the link');
          assert.equal(visits,prior);
          await denied(navigate(second.id),'NATIVE_ACTION_UNAVAILABLE',second.chrome);
          assert.deepEqual(navigationVisits,['redirect','document'],'Withheld navigation reached the same live listener');
          assert.equal(visits,prior,'Withheld navigation unexpectedly loaded the root page');
          await denied(consoleRead(second.id,true),'NATIVE_ACTION_UNAVAILABLE',second.chrome);
          await denied(network(second.id,true),'NATIVE_ACTION_UNAVAILABLE',second.chrome);
          assert.equal(networkVisits,1,'Withheld Network initiated a browser request');
          await denied(stop(second.id),'NATIVE_ACTION_UNAVAILABLE',second.chrome);
        } finally { await closePage(); }
      },
      verifyShutdown:second.chrome.drained};
  } finally {
    if (!retained) await closePage();
  }
}

// Read only the attributed, initially empty session inventory. No browser,
// driver, external page or reusable user profile is opened by this proof.
export async function installedBrowserStatus({workspace:alias,work_id,transport,peer,invoke}) {
  const {stage2Frames,stage2Correlations:correlations} = peer;
  const frames = stage2Frames.length, before = peer.launches.length;
  const scope = work_id ? {work_id} : {workspace:alias};
  const reply = await invoke({name:'relai_browser',arguments:{action:'status',...scope}});
  assert.equal(reply?.isError,false,'Installed Browser metadata failed');
  const body = reply.structuredContent;
  const dispatches = await waitForInstalledStage2Dispatch(stage2Frames,frames,{
    transport,label:'public Browser status',routedBinding:'relai_browser:status',correlations
  });
  assert.deepEqual(peer.launches.slice(before),['canonical']);
  assert.deepEqual([body.ok,body.action,body.workspace,body.activeSessionCount],[true,'status',alias,0]);
  if (transport === 'stdio' || Object.hasOwn(body,'sessions')) assert.deepEqual(body.sessions,[]);
  for (const key of ['sessionId','tabs','handoff','profile','slot','ordinal']) assert(!Object.hasOwn(body,key));
  return {dispatches,workAfterRestart:Boolean(work_id),emptyInventory:true,verifyLoss:async () => {
    const prior = [peer.launches.length,stage2Frames.length];
    const denied = await invoke({name:'relai_browser',arguments:{workspace:'process-other',action:'status'}});
    assert.equal(denied?.isError,true);
    assert.equal(denied.structuredContent?.errorCode,'NATIVE_ACTION_UNAVAILABLE');
    for (const key of ['activeSessionCount','sessions','sessionId','tabs','handoff','profile','slot','ordinal'])
      assert(!Object.hasOwn(denied.structuredContent,key));
    assert(!JSON.stringify(denied).includes('chromium'));
    assert.deepEqual([peer.launches.length,stage2Frames.length],prior);
  }};
}

// Temporary smoke profiles only. The only app label ever exercised below
// is freshly generated and inert. No installed app or adapter is targeted.
async function withDisposableStopPolicy(file,state,body) {
  const directory = path.dirname(file);
  const relative = path.relative(fs.realpathSync(os.tmpdir()),fs.realpathSync(directory));
  assert.match(relative,/^(?:relai-installed-read-[A-Za-z0-9]{6}|relai-linux-stdio-release-[A-Za-z0-9]{6}\/live-profile-[A-Za-z0-9]{6})$/u);
  assert.equal(fs.realpathSync(file),path.join(fs.realpathSync(directory),'config.json'));
  assert.equal(state,path.join(directory,'state'));
  assert.notEqual(file,process.env.REL_AI_MCP_CONFIG);
  const stat = fs.lstatSync(file);
  assert.deepEqual([stat.isFile(),stat.uid,stat.nlink,stat.mode & 0o777],[true,process.getuid(),1,0o600]);
  const original = fs.readFileSync(file), config = JSON.parse(original);
  assert.deepEqual([config.version,config.stateDir,config.workspaces?.['process-other']?.path,
    config.telemetry?.diagnosticsEnabled,config.telemetry?.usageReportingEnabled,config.computerControl],
  [7,state,path.join(directory,'process-other'),false,false,undefined]);
  const replace = async bytes => {
    const temp = path.join(directory,'stop-policy.tmp');
    fs.writeFileSync(temp,bytes,{flag:'wx',mode:0o600});
    fs.renameSync(temp,file);
    // One complete readConfig cache interval. Never repeat a mutation.
    await new Promise(resolve => setTimeout(resolve,300));
  };
  try {
    await replace(JSON.stringify({...config,computerControl:{enabled:true,approvedApps:[]}}));
    return await body();
  } finally {
    await replace(original);
    assert.deepEqual(fs.readFileSync(file),original);
  }
}

export async function installedComputerStop({workspace:alias,work_id,transport,peer,invoke,fixtureConfig,fixtureState}) {
  const {stage2Frames,stage2Correlations:correlations} = peer;
  const call = scope => invoke({name:'relai_computer',arguments:{action:'stop',...scope}});
  const before = peer.launches.length, frames = stage2Frames.length;
  const disabled = await call({workspace:alias});
  assert.equal(disabled?.isError,true);
  assert.equal(disabled.structuredContent?.errorCode,'COMPUTER_CONTROL_DISABLED');
  assert.deepEqual([peer.launches.length,stage2Frames.length],[before,frames]);
  const reply = await withDisposableStopPolicy(fixtureConfig,fixtureState,() =>
    call(work_id ? {work_id} : {workspace:alias}));
  assert.equal(reply?.isError,false,'Installed Computer Stop failed');
  const output = reply.structuredContent;
  assert.deepEqual([output.ok,output.action,output.workspace,output.platform,output.executed,output.released,output.controlling],
    [true,'stop',alias,'linux',true,false,false]);
  for (const key of ['message','lockedBy','lockSince','image','observationId','approvedApps','cancel','clear','active'])
    assert(!Object.hasOwn(output,key));
  const dispatches = await waitForInstalledStage2Dispatch(stage2Frames,frames,{
    transport,label:'public Computer Stop',routedBinding:'relai_computer:stop',correlations
  });
  assert.deepEqual(peer.launches.slice(before),['canonical']);
  return {dispatches,workAfterRestart:Boolean(work_id),disabledRefused:true,absentSession:true,verifyLoss:async () => {
    const prior = [peer.launches.length,stage2Frames.length];
    const denied = await withDisposableStopPolicy(fixtureConfig,fixtureState,() => call({workspace:'process-other'}));
    assertComputerOwnerUnavailable(denied);
    assert.deepEqual([peer.launches.length,stage2Frames.length],prior);
  }};
}

function assertComputerOwnerUnavailable(denied,expectedTaskId) {
  assert.equal(denied?.isError,true);
  // Non-Exec handlers enter "running" before checking policy/availability.
  // This is the queue timeline, not an acknowledgement of a session mutation.
  const {timeline} = denied.structuredContent;
  const errorCode = 'NATIVE_ACTION_UNAVAILABLE';
  const facts = {executed:true,deadlineKind:'admission',terminationCertainty:'unknown',timeline};
  assert.deepEqual([timeline.phase,timeline.errorCode,timeline.executed,
    timeline.deadlineKind,timeline.terminationCertainty],['running',errorCode,true,'admission','unknown']);
  assert.deepEqual(denied.structuredContent,{
    ok:false,errorCode,error:'The installed native action could not complete this request.',retryable:false,...facts,
    errorDetails:{code:errorCode,source:'rel-ai-mcp',operation:'write',retryable:false,
      requiresUserConfirmation:false,allowedAlternatives:[],...facts,
      ...(expectedTaskId === undefined ? {} : {taskId:expectedTaskId})}
  });
}

// One normal authenticated session. No app launch, input, image or display.
export async function installedComputerAppMembership({workspace:alias,work_id,transport,peer,invoke,
  fixtureConfig,fixtureState,foreign}) {
  const {stage2Frames,stage2Correlations:correlations} = peer;
  const id = randomUUID();
  const name = 'RelAI   Inert ' + id, normalized = 'relai inert ' + id;
  const call = (action,scope) => invoke({name:'relai_computer',arguments:{action,app:name,...scope}});
  const prior = () => [peer.launches.length,stage2Frames.length];
  const hidden = ['session','sessionId','ordinal','member','configured','change','count','evict',
    'approvedCount','warningSlot','targetId','image','displays','warning'];
  const scope = work_id ? {work_id} : {workspace:alias};
  const initial = prior();
  for (const [action,requestScope] of [['approve_app',{workspace:alias}],['revoke_app',scope]]) {
    const disabled = await call(action,requestScope);
    assert.equal(disabled?.isError,true);
    assert.equal(disabled.structuredContent?.errorCode,'COMPUTER_CONTROL_DISABLED');
    assert.equal(disabled.structuredContent?.executed,true);
    for (const key of [...hidden,'approved','approvedApps','tier','app']) assert(!Object.hasOwn(disabled.structuredContent,key));
  }
  assert.deepEqual(prior(),initial);
  const [approved,revoked] = await withDisposableStopPolicy(fixtureConfig,fixtureState,async () => {
    if (foreign) await foreign('approve_app',name);
    const [n,start] = prior();
    const reply = await call('approve_app',scope);
    const body = reply?.structuredContent;
    assert.equal(reply?.isError,false,body?.error);
    assert.deepEqual([body.ok,body.workspace,body.action,body.platform,body.app,body.approved,body.tier,body.approvedApps],
      [true,alias,'approve_app','linux',normalized,true,'full',[normalized]]);
    for (const key of hidden) assert(!Object.hasOwn(body,key));
    const approval = await waitForInstalledStage2Dispatch(stage2Frames,start,{
      transport,label:'public Computer approve_app',routedBinding:'relai_computer:approve_app',correlations
    });
    assert.deepEqual(peer.launches.slice(n),['canonical']);

    // This is the existing same-session cleanup request, now Rust-owned.
    if (foreign) await foreign('revoke_app',name);
    const [beforeCleanup,cleanupStart] = prior();
    const cleanup = await call('revoke_app',scope);
    assert.equal(cleanup?.isError,false,cleanup?.structuredContent?.error);
    const removed = cleanup.structuredContent;
    assert.deepEqual([removed.ok,removed.workspace,removed.action,removed.platform,removed.app,removed.approved],
      [true,alias,'revoke_app','linux',normalized,false]);
    for (const key of [...hidden,'tier']) assert(!Object.hasOwn(removed,key));
    if (transport === 'stdio') assert.deepEqual(removed.approvedApps,[]);
    else assert(!Object.hasOwn(removed,'approvedApps'));
    const revocation = await waitForInstalledStage2Dispatch(stage2Frames,cleanupStart,{
      transport,label:'public Computer revoke_app',routedBinding:'relai_computer:revoke_app',correlations
    });
    assert.deepEqual(peer.launches.slice(beforeCleanup),['canonical']);
    return [approval,revocation];
  });
  const facts = {workAfterRestart:Boolean(work_id),disabledRefused:true,sessionOnly:true,exactList:true,
    ...(foreign ? {foreignPrincipalDenied:true} : {})};
  return {computerApproveApp:{...facts,dispatches:approved,selectedRevokeCleanup:true},
    computerRevokeApp:{...facts,dispatches:revoked,sameInertMember:true},verifyLoss:async () => {
      const before = prior();
      await withDisposableStopPolicy(fixtureConfig,fixtureState,async () => {
        assertComputerOwnerUnavailable(await call('approve_app',{workspace:'process-other'}));
        // An admitted HTTP Work failure carries only that fixture's exact
        // identity. The existing taskless denials must not carry one.
        assertComputerOwnerUnavailable(await call('revoke_app',scope),
          transport === 'streamable-http' ? scope.work_id : undefined);
      });
      assert.deepEqual(prior(),before);
    }};
}

// Only the normal disabled metadata action, on disposable profiles. Do not
// copy environment diagnostics, approval names or lock values to the receipt.
export async function installedComputerStatus({workspace:alias,work_id,transport,peer,invoke}) {
  const {stage2Frames,stage2Correlations:correlations} = peer;
  const frames = stage2Frames.length, before = peer.launches.length;
  const scope = work_id ? {work_id} : {workspace:alias};
  const reply = await invoke({name:'relai_computer',arguments:{action:'status',...scope}});
  assert.equal(reply?.isError,false,'Installed Computer metadata failed');
  const body = reply.structuredContent;
  const dispatches = await waitForInstalledStage2Dispatch(stage2Frames,frames,{
    transport,label:'public Computer status',routedBinding:'relai_computer:status',correlations
  });
  assert.deepEqual(peer.launches.slice(before),['canonical']);
  assert.deepEqual([body.ok,body.action,body.workspace,body.enabled,body.platform,body.engine,body.controlling],
    [true,'status',alias,false,'linux','@midscene/computer',false]);
  assert.deepEqual([body.available,body.displays,body.message],
    [false,0,'Computer control runtime is unavailable: libnut cannot get screen size']);
  if (transport === 'stdio' || Object.hasOwn(body,'approvedApps')) assert.deepEqual(body.approvedApps,[]);
  for (const key of ['lockedBy','lockSince','banner','image','executed','observationId']) assert(!Object.hasOwn(body,key));
  return {dispatches,workAfterRestart:Boolean(work_id),disabledMetadata:true,verifyLoss:async () => {
    const prior = [peer.launches.length,stage2Frames.length];
    const denied = await invoke({name:'relai_computer',arguments:{workspace:'process-other',action:'status'}});
    assert.equal(denied?.isError,true);
    assert.equal(denied.structuredContent?.errorCode,'NATIVE_ACTION_UNAVAILABLE');
    for (const key of ['enabled','available','engine','platform','displays','approvedApps','controlling',
      'lockedBy','lockSince','banner']) assert(!Object.hasOwn(denied.structuredContent,key));
    assert(!JSON.stringify(denied).includes('@midscene/computer'));
    assert.deepEqual([peer.launches.length,stage2Frames.length],prior);
  }};
}

// Only targets, no recipes. Never rerun a producer to test loss: refresh
// makes the withheld request a distinct, previously unused valid signature.
async function installedInspectReadiness({project,workspace:alias,work_id,transport,peer,invoke}) {
  const file = path.join(project,'Makefile'), targets = 'Doctor:\nbuild:\nlint:\n';
  const args = {action:'diagnostics',maxFiles:100,...(work_id ? {work_id} : {workspace:alias})};
  const receipt = {dispatches:[],resultDispatches:[]};
  fs.writeFileSync(file,targets,{flag:'wx',mode:0o600});
  try {
    const body = await witnessed(peer,transport,invoke,{name:'relai_inspect',arguments:args},receipt,alias);
    assert.deepEqual([body.workspace,body.ok,body.action,body.diagnosticsExecuted],[alias,true,'diagnostics',false]);
    assert(Number.isSafeInteger(body.index?.generation) && body.index.generation > 0);
    assert.deepEqual(body.diagnosticCommands,[{key:'make:Doctor',command:'make Doctor'},{key:'make:lint',command:'make lint'}]);
    assert(!Object.hasOwn(body,'facts') && !Object.hasOwn(body,'diagnostics'));
    if (transport === 'stdio') {
      assert.deepEqual(body.validationCommands,{quick:[],standard:[],release:[]});
      assert.deepEqual(body.languageServers,[]);
      assert.equal(body.intelligence.fallbackUsed,false);
    }
    assert.equal(fs.readFileSync(file,'utf8'),targets);
  } finally { fs.unlinkSync(file); }
  return {...receipt,workAfterRestart:Boolean(work_id),orderedReadiness:true,diagnosticsExecuted:false,verifyLoss:async () => {
    const before = [peer.launches.length,peer.stage2Frames.length];
    const reply = await invoke({name:'relai_inspect',arguments:{...args,refresh:true}});
    assert.equal(reply?.isError,true);
    assert.equal(reply.structuredContent?.errorCode,'NATIVE_ACTION_UNAVAILABLE');
    for (const key of ['diagnosticCommands','diagnostics','diagnosticsExecuted','validationCommands',
      'languages','languageServers','facts','index']) assert(!Object.hasOwn(reply.structuredContent,key));
    assert(!JSON.stringify(reply).includes('make:Doctor'));
    assert.deepEqual([peer.launches.length,peer.stage2Frames.length],before);
  }};
}

// Write both inert fixtures before the first index observation, without
// depending on file-watch timing or querying any private index API.
export async function installedInspectActions(options) {
  const {project,workspace:alias,work_id,transport,peer,invoke} = options;
  const symbol = 'relaiInstalledSymbol', name = 'installed-symbol.js';
  const source = 'export function relaiInstalledSymbol() { return 42; }\nrelaiInstalledSymbol();\n';
  const file = path.join(project,name);
  const args = {action:'symbol',symbol,maxFiles:100,maxResults:8,...(work_id ? {work_id} : {workspace:alias})};
  const inspectSymbol = {dispatches:[],resultDispatches:[],workAfterRestart:Boolean(work_id)};
  fs.writeFileSync(file,source,{flag:'wx',mode:0o600});
  try {
    const {verifyLoss:readinessLoss,...inspectReadiness} = await installedInspectReadiness(options);
    const body = await witnessed(peer,transport,invoke,{name:'relai_inspect',arguments:args},inspectSymbol,alias);
    assert.deepEqual([body.workspace,body.ok,body.action],[alias,true,'symbol']);
    // The HTTP connector prunes identical argument echoes. The definition,
    // not an echo, must independently identify the requested symbol.
    if (transport === 'stdio') assert.equal(body.symbol,symbol);
    assert(Number.isSafeInteger(body.index?.generation) && body.index.generation > 0);
    assert.deepEqual([body.definitionCount,body.definitions.length,body.callCount,body.truncated],[1,1,1,false]);
    const definition = body.definitions[0];
    assert.deepEqual([definition.name,definition.path,definition.line,definition.sourceSha256],
      [symbol,name,1,createHash('sha256').update(source).digest('hex')]);
    assert.equal(body.referenceCount,body.references.length);
    assert(body.references.some(row => row.path === name && row.line === 2 && row.classification === 'call'));
    for (const key of ['symbolLookup','rootIdentity','secondaryIdentities','principal','observation','ordinal']) {
      assert(!Object.hasOwn(body,key));
    }
    assert(!JSON.stringify(body).includes(project));
    if (transport === 'stdio') assert.equal(body.intelligence.fallbackUsed,false);
    assert.equal(fs.readFileSync(file,'utf8'),source);
    inspectSymbol.definitionAndCall = true;

    const inspectTrace = {dispatches:[],resultDispatches:[],workAfterRestart:Boolean(work_id)};
    const traceArgs = {...args,action:'trace',maxDepth:2};
    const trace = await witnessed(peer,transport,invoke,{name:'relai_inspect',arguments:traceArgs},inspectTrace,alias);
    assert.deepEqual([trace.ok,trace.workspace,trace.action,trace.truncated],[true,alias,'trace',false]);
    assert(Number.isSafeInteger(trace.index?.generation) && trace.index.generation > 0);
    assert.deepEqual(trace.summary,{definitions:1,directCalls:1,imports:0,impactedPaths:1,affectedTests:0});
    assert.deepEqual(trace.definitionPaths,[name]);
    assert.deepEqual(trace.recommendedReadOrder,[name]);
    assert.deepEqual(trace.definitions.map(row => [row.name,row.path,row.line,row.sourceSha256]),
      [[symbol,name,1,createHash('sha256').update(source).digest('hex')]]);
    assert.deepEqual(trace.directCallers.map(row => [row.path,row.line,row.classification]),[[name,2,'call']]);
    assert.deepEqual(trace.indirectImpact.map(row => row.path),[name]);
    for (const key of ['traceLookup','rootIdentity','secondaryIdentities','principal','observation','ordinal']) {
      assert(!Object.hasOwn(trace,key));
    }
    assert(!JSON.stringify(trace).includes(project));
    if (transport === 'stdio') assert.equal(trace.intelligence.fallbackUsed,false);
    assert.equal(fs.readFileSync(file,'utf8'),source);
    inspectTrace.orderedSurfaceProof = true;

    // Reuse this generation for both structural seed modes. Path-only
    // Impact must not gain calls from the previous symbol observation.
    const inspectImpact = {dispatches:[],resultDispatches:[],workAfterRestart:Boolean(work_id)};
    const impact = fields => witnessed(peer,transport,invoke,{name:'relai_inspect',arguments:{
      ...(work_id ? {work_id} : {workspace:alias}),action:'impact',maxFiles:100,maxResults:8,...fields
    }},inspectImpact,alias);
    const connected = await impact({symbol,paths:[name],maxDepth:2});
    const direct = await impact({paths:[name]});
    for (const response of [connected,direct]) {
      assert.deepEqual([response.ok,response.workspace,response.action,response.impactedPathCount,response.truncated],
        [true,alias,'impact',1,false]);
      assert(Number.isSafeInteger(response.index?.generation) && response.index.generation > 0);
      assert.deepEqual(response.seeds,[name]);
      assert.deepEqual(response.impactedPaths,[{path:name,depth:0,reason:'seed'}]);
      assert(!JSON.stringify(response).includes(project));
      for (const key of ['impactLookup','pathCount','validationLookup','learnedCount','observation','ordinal',
        'rootIdentity','secondaryIdentities','principal']) assert(!Object.hasOwn(response,key));
    }
    assert.deepEqual(connected.definitions,body.definitions);
    assert.deepEqual(connected.calls,body.references.filter(item => item.classification === 'call'));
    assert.equal(connected.referenceCount,body.referenceCount);
    assert.deepEqual([direct.referenceCount,direct.maxDepth],[0,3]);
    assert(!Object.hasOwn(direct,'symbol'));
    if (transport === 'stdio') {
      assert.deepEqual([direct.calls,direct.references,direct.definitions],[[],[],[]]);
      assert.deepEqual([connected.maxDepth,connected.intelligence?.primary,connected.intelligence?.fallbackUsed],
        [2,'relai-native',false]);
    }
    inspectImpact.bothSeedModes = true;
    // A language-server result, its symbol-derived anchor, and provider
    // degradation all belong to one installed binding. In particular the
    // structural fallback is never an alternative action implementation.
    const inspectHover = {dispatches:[],resultDispatches:[],workAfterRestart:Boolean(work_id)};
    const hover = fields => witnessed(peer,transport,invoke,{name:'relai_inspect',arguments:{
      ...(work_id ? {work_id} : {workspace:alias}),action:'hover',...fields
    }},inspectHover,alias);
    const position = {path:name,line:2,column:3};
    for (const query of [position,{symbol}]) {
      const hit = await hover(query);
      assert.deepEqual([hit.ok,hit.workspace,hit.action,hit.intelligence?.primary,hit.intelligence?.authority,
        hit.intelligence?.fallbackUsed],[true,alias,'hover','typescript-native','language-server',false]);
      assert.match(hit.hover?.text ?? '',/function relaiInstalledSymbol\(\): number/);
      if (query.symbol) {
        assert.deepEqual(hit.intelligence.supporting,['relai-native']);
        assert.deepEqual([hit.definitions.length,hit.definitions[0].path,hit.definitions[0].line],[1,name,1]);
      } else assert.deepEqual(hit.definitions || [],[]);
      assert(!JSON.stringify(hit).includes(project));
    }
    const degraded = await hover({symbol,path:'Makefile',line:1,column:1});
    assert.deepEqual([degraded.ok,degraded.action,degraded.fallbackResultKind,degraded.intelligence?.primary,
      degraded.intelligence?.fallbackUsed,degraded.intelligence?.fallbackReason,degraded.definitions?.[0]?.path],
    [true,'hover','symbol','relai-native',true,'no-language-server-provider',name]);
    assert(!Object.hasOwn(degraded,'hover'));
    assert.equal(fs.readFileSync(file,'utf8'),source);
    Object.assign(inspectHover,{typedProvider:true,derivedAnchor:true,structuralFallback:true});
    // Reuse the scoped language server and the structural graph for the
    // same inert file. The call site and the definition deliberately differ.
    const inspectDefinition = {dispatches:[],resultDispatches:[],workAfterRestart:Boolean(work_id)};
    const query = {...args,action:'definition',path:name,line:2,column:3};
    const locate = arguments_ => witnessed(peer,transport,invoke,
      {name:'relai_inspect',arguments:arguments_},inspectDefinition,alias);
    const resolved = await locate(query);
    assert.deepEqual([resolved.ok,resolved.workspace,resolved.action,resolved.definitionCount],
      [true,alias,'definition',1]);
    assert.equal(resolved.definitions.length,1);
    const location = resolved.definitions[0];
    assert.deepEqual([location.path,location.line,location.column,location.provider],[name,1,17,'lsp']);
    assert.deepEqual(resolved.nativeDefinitions,body.definitions);
    assert.deepEqual([resolved.intelligence.primary,resolved.intelligence.authority],
      ['typescript-native','language-server']);
    // A provider may be absent for a valid location. This is a deliberate
    // Rust-native structural answer, never a fallback to the Node action.
    const structural = await locate({...query,path:'unsupported.relai-fixture'});
    assert.deepEqual([structural.ok,structural.workspace,structural.action,structural.fallbackResultKind],
      [true,alias,'definition','symbol']);
    assert.deepEqual(structural.definitions,body.definitions);
    assert.deepEqual([structural.intelligence.primary,structural.intelligence.fallbackUsed,
      structural.intelligence.fallbackReason],['relai-native',true,'no-language-server-provider']);
    for (const value of [resolved,structural]) {
      for (const key of ['ordinal','providerFailed','anchor','nativeCount','locations','rootIdentity',
        'secondaryIdentities','indexResult','principal','observation']) assert(!Object.hasOwn(value,key));
      assert(!JSON.stringify(value).includes(project));
    }
    assert.equal(fs.readFileSync(file,'utf8'),source);
    inspectDefinition.languageServerAndStructure = true;
    // References has two genuinely different sources. An explicit symbol wins
    // over the Makefile location; path-only references reuse the same TS host.
    const inspectReferences = {dispatches:[],resultDispatches:[],workAfterRestart:Boolean(work_id)};
    const references = fields => witnessed(peer,transport,invoke,{name:'relai_inspect',arguments:{
      ...(work_id ? {work_id} : {workspace:alias}),action:'references',...fields
    }},inspectReferences,alias);
    const indexed = await references({symbol,path:'Makefile',line:1,column:1,maxFiles:100,maxResults:8});
    assert.deepEqual([indexed.ok,indexed.workspace,indexed.action,indexed.callCount,indexed.truncated,
      indexed.intelligence?.primary,indexed.intelligence?.fallbackUsed],
    [true,alias,'references',1,false,'relai-native',false]);
    assert(Number.isSafeInteger(indexed.index?.generation) && indexed.index.generation > 0);
    assert.deepEqual([indexed.definitions?.length,indexed.definitions?.[0]?.path,indexed.definitions?.[0]?.name,
      indexed.definitions?.[0]?.line],[1,name,symbol,1]);
    assert.deepEqual([indexed.matchCount,indexed.referenceCount],[indexed.items.length,indexed.items.length]);
    assert(indexed.items.some(row => row.path === name && row.line === 2 && row.classification === 'call'));
    for (const key of ['references','definitionCount','next']) assert(!Object.hasOwn(indexed,key));
    // Unlike the indexed result, stock provider locations are not clipped by
    // the structural maxResults argument. Both declaration and use survive.
    const located = await references({...position,maxResults:1});
    assert.deepEqual([located.ok,located.workspace,located.action,located.callCount,located.truncated,
      located.intelligence?.primary,located.intelligence?.authority,located.intelligence?.fallbackUsed],
    [true,alias,'references',0,false,'typescript-native','language-server',false]);
    assert.deepEqual([located.matchCount,located.referenceCount],[2,2]);
    assert.deepEqual(located.items.map(row => [row.path,row.line]),[[name,1],[name,2]]);
    for (const key of ['definitions','index']) assert(!Object.hasOwn(located,key));
    for (const answer of [indexed,located]) {
      for (const key of ['rootIdentity','secondaryIdentities','principal','observation','ordinal','anchor','slot'])
        assert(!Object.hasOwn(answer,key));
      assert(!JSON.stringify(answer).includes(project));
    }
    assert.equal(fs.readFileSync(file,'utf8'),source);
    Object.assign(inspectReferences,{symbolPriority:true,providerLocations:true});

    // Exercise an abstract member, not a second definition lookup. Its two
    // implementations must survive maxResults=1, which limits the index only.
    const inspectImplementation = {dispatches:[],resultDispatches:[],workAfterRestart:Boolean(work_id)};
    const implementation = arguments_ => witnessed(peer,transport,invoke,
      {name:'relai_inspect',arguments:arguments_},inspectImplementation,alias);
    const contract = 'implementation.ts', role = path.join(project,contract);
    const program = 'export interface I { work(): number }\nclass A implements I { work() {return 1} }\n'
      + 'class B implements I { work() {return 2} }\n';
    const explicit = {action:'implementation',path:contract,line:1,column:22,maxResults:1,
      ...(work_id ? {work_id} : {workspace:alias})};
    fs.writeFileSync(role,program,{flag:'wx',mode:0o600});
    try {
      const answer = await implementation(explicit);
      assert.deepEqual([answer.ok,answer.workspace,answer.action,answer.implementationCount],
        [true,alias,'implementation',2]);
      assert.deepEqual(answer.implementations.map(row => [row.path,row.line,row.column,row.provider]),
        [[contract,2,24,'lsp'],[contract,3,24,'lsp']]);
      assert.deepEqual([answer.intelligence.primary,answer.intelligence.authority,answer.intelligence.fallbackUsed],
        ['typescript-native','language-server',false]);
      for (const key of ['nativeDefinitions','definitionCount','definitions','indexResult','locations','anchor',
        'rootIdentity','secondaryIdentities','ordinal','providerFailed','observation','principal']) {
        assert(!Object.hasOwn(answer,key));
      }
      assert(!JSON.stringify(answer).includes(project));
      assert.equal(fs.readFileSync(role,'utf8'),program);
    } finally { fs.unlinkSync(role); }
    const structuralImplementation = await implementation({...query,action:'implementation',path:'unsupported.relai-fixture'});
    assert.deepEqual([structuralImplementation.ok,structuralImplementation.workspace,structuralImplementation.action,
      structuralImplementation.fallbackResultKind],[true,alias,'implementation','symbol']);
    assert.deepEqual(structuralImplementation.definitions,body.definitions);
    assert.deepEqual([structuralImplementation.intelligence.primary,structuralImplementation.intelligence.fallbackUsed,
      structuralImplementation.intelligence.fallbackReason],['relai-native',true,'no-language-server-provider']);
    assert(!Object.hasOwn(structuralImplementation,'implementations'));
    inspectImplementation.languageServerAndStructure = true;
    // The lowercase lookup is an exact symbol term, not an LSP request.
    // The native rank owner must fuse provider evidence, then read snippets
    // only for its selected path. Also exercise the symbol-only alias.
    const inspectRelated = {dispatches:[],resultDispatches:[],workAfterRestart:Boolean(work_id)};
    const relatedScope = {action:'related',maxFiles:100,maxResults:1,...(work_id ? {work_id} : {workspace:alias})};
    const exact = symbol.toLowerCase();
    for (const term of [{query:exact},{symbol:exact}]) {
      const beforeLookup = transport === 'stdio' ? peer.otherLaunches.length : null;
      const found = await witnessed(peer,transport,invoke,
        {name:'relai_inspect',arguments:{...relatedScope,...term}},inspectRelated,alias);
      if (transport === 'stdio') assert.deepEqual(peer.otherLaunches.slice(beforeLookup),['related-git-observation']);
      assert.deepEqual([found.ok,found.workspace,found.action,found.files.length],[true,alias,'related',1]);
      assert(found.index?.generation > 0 && found.matchCount >= 1);
      const selected = found.files[0];
      assert.equal(selected.path,name);
      assert(selected.providers.includes('tree-sitter') && selected.reasons.includes('exact-symbol:'+exact));
      assert(selected.score >= 0.08 && found.strategy.endsWith('fts5-tree-sitter-graph'));
      assert.deepEqual(selected.snippets.map(row => [row.line,row.text]),source.trim().split('\n').map((line,i) => [i+1,line]));
      assert.equal(found.intelligence.primary,'relai-native');
      for (const key of ['ordinal','rootIdentity','secondaryIdentities','principal','lists','slot','source','contributors'])
        assert(!Object.hasOwn(found,key) && !Object.hasOwn(selected,key));
      assert(!JSON.stringify(found).includes(project));
    }
    assert.equal(fs.readFileSync(file,'utf8'),source);
    inspectRelated.rankedSnippets = true;
    const semanticSearch = {dispatches:[],resultDispatches:[],workAfterRestart:Boolean(work_id)};
    const semanticScope = {...relatedScope,action:'semantic',maxBytes:12000};
    for (const term of [{query:exact},{queries:[exact,exact]}]) {
      const beforeLookup = transport === 'stdio' ? peer.otherLaunches.length : null;
      const found = await witnessed(peer,transport,invoke,
        {name:'relai_search',arguments:{...semanticScope,...term}},semanticSearch,alias);
      if (transport === 'stdio') assert.deepEqual(peer.otherLaunches.slice(beforeLookup),['related-git-observation']);
      assert.deepEqual([found.ok,found.workspace],[true,alias]);
      if (term.queries) {
        assert.deepEqual([found.strategy,found.queryCount,found.resultCount,found.uniqueFileCount,found.results.length],
          ['batched-hybrid-read-pool',1,1,1,1]);
        assert(found.returnedBytes > 0 && found.returnedBytes <= semanticScope.maxBytes);
      }
      const row = term.queries ? found.results[0] : found;
      assert.match(row.strategy,/^local-hybrid-.*fts5-tree-sitter-graph-graph-diffusion$/);
      assert.equal(row.neuralEmbeddings,false);
      assert(row.index?.generation > 0 && row.resultCount >= 1 && row.results.length === 1);
      const winner = row.results[0];
      assert.equal(winner.path,name);
      assert(winner.providers.includes('tree-sitter') && winner.reasons.includes('exact-symbol:'+exact));
      assert.deepEqual(winner.snippets.map(snippet => [snippet.line,snippet.text]),source.trim().split('\n').map((line,i) => [i+1,line]));
      for (const key of ['ordinal','rootIdentity','secondaryIdentities','positions','generations','lists','slot','contributors'])
        assert(!Object.hasOwn(row,key) && !Object.hasOwn(winner,key));
      assert(!JSON.stringify(found).includes(project));
    }
    semanticSearch.rankedSingleAndBatch = true;
    const inspectArchitecture = {dispatches:[],resultDispatches:[],workAfterRestart:Boolean(work_id)};
    const architectureScope = {action:'architecture',maxFiles:100,maxResults:100,refresh:true,
      ...(work_id ? {work_id} : {workspace:alias})};
    const layout = await witnessed(peer,transport,invoke,
      {name:'relai_inspect',arguments:architectureScope},inspectArchitecture,alias);
    assert.deepEqual([layout.ok,layout.workspace,layout.action,layout.architecture?.strategy],
      [true,alias,'architecture','bounded-file-graph']);
    assert(layout.index?.generation > 0 && layout.summary.analyzedFiles > 0);
    assert.equal(layout.summary.analyzedFiles,layout.architecture.analyzedFileCount);
    assert.equal(layout.summary.edges,layout.architecture.analyzedEdgeCount);
    const entry = layout.entryPoints.find(row => row.path === name);
    const hot = layout.hotspots.find(row => row.path === name);
    assert(entry?.score >= 3 && entry.reasons.includes('repository-root'));
    assert(hot?.symbolCount >= 1 && hot.score > 0);
    assert(layout.layers.some(row => row.modules.includes('(root)')));
    assert.equal(layout.intelligence.primary,'relai-native');
    assert(!JSON.stringify(layout).includes(project));
    assert.equal(fs.readFileSync(file,'utf8'),source);
    for (const key of ['graph','ordinal','slot','source','labels','rootIdentity','principal'])
      assert(!Object.hasOwn(layout,key) && !Object.hasOwn(entry,key) && !Object.hasOwn(hot,key));
    inspectArchitecture.boundedGraph = true;
    const inspectAudit = {dispatches:[],resultDispatches:[],workAfterRestart:Boolean(work_id)};
    const auditScope = {...architectureScope,action:'audit'};
    const makefile = path.join(project,'Makefile'), targets = 'Doctor:\nbuild:\nlint:\n';
    fs.writeFileSync(makefile,targets,{flag:'wx',mode:0o600});
    try {
      const audit = refresh => witnessed(peer,transport,invoke,
        {name:'relai_inspect',arguments:{...auditScope,refresh}},inspectAudit,alias);
      const current = await audit(true), cached = await audit(false);
      for (const row of [current,cached]) {
        assert.deepEqual([row.ok,row.workspace,row.action,row.architecture?.strategy],
          [true,alias,'audit','audit-fast']);
        assert(row.index?.generation > 0 && row.summary.analyzedFiles > 0);
        assert.equal(row.summary.analyzedFiles,row.architecture.analyzedFileCount);
        assert.equal(row.architecture.stale,Boolean(row.index.stale));
        assert.equal(row.architecture.backgroundRefresh,Boolean(row.index.backgroundRefresh));
        assert.equal(row.readiness?.diagnosticsExecuted,false);
        assert.deepEqual(row.readiness.diagnosticCommands,
          [{key:'make:Doctor',command:'make Doctor'},{key:'make:lint',command:'make lint'}]);
        assert(row.entryPoints.some(entry => entry.path === name));
        assert.equal(row.intelligence.primary,'relai-native');
        assert.match(row.next,/^Audit fast path:/);
        for (const key of ['graph','ordinal','slot','auditSource','principal','languageServers','facts','commands'])
          assert(!Object.hasOwn(row,key) && !Object.hasOwn(row.readiness,key));
        assert(!JSON.stringify(row).includes(project));
      }
      assert.equal(cached.index.cacheHit,true);
      assert.equal(cached.index.generation,current.index.generation);
      assert.equal(fs.readFileSync(makefile,'utf8'),targets);
      assert.equal(fs.readFileSync(file,'utf8'),source);
      inspectAudit.cachedGenerationAndReadiness = true;
    } finally { fs.unlinkSync(makefile); }
    return {inspectReadiness,inspectSymbol,inspectTrace,inspectHover,inspectReferences,inspectDefinition,inspectImplementation,inspectImpact,inspectRelated,inspectArchitecture,inspectAudit,semanticSearch,verifyLoss:async () => {
      await readinessLoss();
      const before = [peer.launches.length,peer.stage2Frames.length];
      const reply = await invoke({name:'relai_inspect',arguments:{...args,refresh:true}});
      assert.equal(reply?.isError,true);
      assert.equal(reply.structuredContent?.errorCode,'NATIVE_ACTION_UNAVAILABLE');
      for (const key of ['symbol','definitionCount','definitions','references','referenceCount',
        'callCount','index','intelligence']) assert(!Object.hasOwn(reply.structuredContent,key));
      assert(!JSON.stringify(reply).includes(name));
      assert.deepEqual([peer.launches.length,peer.stage2Frames.length],before);
      inspectSymbol.canonicalUnavailable = true;
      const missingTrace = await invoke({name:'relai_inspect',arguments:{...traceArgs,refresh:true}});
      assert.equal(missingTrace?.isError,true);
      assert.equal(missingTrace.structuredContent?.errorCode,'NATIVE_ACTION_UNAVAILABLE');
      for (const key of ['definitions','references','indirectImpact','directCallers','recommendedReadOrder',
        'summary','intelligence','index','symbol']) assert(!Object.hasOwn(missingTrace.structuredContent,key));
      assert(!JSON.stringify(missingTrace).includes(name));
      assert(!JSON.stringify(missingTrace).includes(symbol));
      assert.deepEqual([peer.launches.length,peer.stage2Frames.length],before);
      inspectTrace.canonicalUnavailable = true;
      const denied = await invoke({name:'relai_inspect',arguments:{...args,action:'hover',...position,refresh:true}});
      assert.equal(denied?.isError,true);
      assert.equal(denied.structuredContent?.errorCode,'NATIVE_ACTION_UNAVAILABLE');
      for (const key of ['hover','definitions','intelligence','fallbackResultKind','index','symbol']) {
        assert(!Object.hasOwn(denied.structuredContent,key));
      }
      assert(!JSON.stringify(denied).includes('function relaiInstalledSymbol'));
      assert.deepEqual([peer.launches.length,peer.stage2Frames.length],before);
      inspectHover.canonicalUnavailable = true;
      for (const query of [{symbol},position]) {
        const refused = await invoke({name:'relai_inspect',arguments:{
          ...(work_id ? {work_id} : {workspace:alias}),action:'references',...query,refresh:true
        }});
        assert.equal(refused?.isError,true);
        assert.equal(refused.structuredContent?.errorCode,'NATIVE_ACTION_UNAVAILABLE');
        for (const key of ['items','definitions','referenceCount','index','intelligence'])
          assert(!Object.hasOwn(refused.structuredContent,key));
        assert(!JSON.stringify(refused).includes('function relaiInstalledSymbol'));
        assert.deepEqual([peer.launches.length,peer.stage2Frames.length],before);
      }
      inspectReferences.canonicalUnavailable = true;
      const missingOwner = await invoke({name:'relai_inspect',arguments:{...query,refresh:true}});
      assert.equal(missingOwner?.isError,true);
      assert.equal(missingOwner.structuredContent?.errorCode,'NATIVE_ACTION_UNAVAILABLE');
      for (const key of ['symbol','definitionCount','definitions','nativeDefinitions','fallbackResultKind',
        'index','intelligence','references']) assert(!Object.hasOwn(missingOwner.structuredContent,key));
      assert(!JSON.stringify(missingOwner).includes(name));
      assert.deepEqual([peer.launches.length,peer.stage2Frames.length],before);
      inspectDefinition.canonicalUnavailable = true;
      const withheld = await invoke({name:'relai_inspect',arguments:{...query,action:'implementation',refresh:true}});
      assert.equal(withheld?.isError,true);
      assert.equal(withheld.structuredContent?.errorCode,'NATIVE_ACTION_UNAVAILABLE');
      for (const key of ['implementations','implementationCount','symbol','definitions','fallbackResultKind','index',
        'intelligence','references']) assert(!Object.hasOwn(withheld.structuredContent,key));
      assert(!JSON.stringify(withheld).includes(name));
      assert.deepEqual([peer.launches.length,peer.stage2Frames.length],before);
      const lostGraph = await invoke({name:'relai_inspect',arguments:{...args,action:'impact',paths:[name],refresh:true}});
      assert.equal(lostGraph?.isError,true);
      assert.equal(lostGraph.structuredContent?.errorCode,'NATIVE_ACTION_UNAVAILABLE');
      for (const key of ['index','intelligence','calls','references','definitions','seeds','impactedPaths',
        'impactedPathCount','affectedTests','importEdges','validationCommands']) assert(!Object.hasOwn(lostGraph.structuredContent,key));
      assert(!JSON.stringify(lostGraph).includes(name));
      assert.deepEqual([peer.launches.length,peer.stage2Frames.length],before);
      inspectImpact.canonicalUnavailable = true;
      inspectImplementation.canonicalUnavailable = true;
      const noRelated = await invoke({name:'relai_inspect',arguments:{...relatedScope,query:exact,refresh:true}});
      assert.equal(noRelated?.isError,true);
      assert.equal(noRelated.structuredContent?.errorCode,'NATIVE_ACTION_UNAVAILABLE');
      for (const key of ['files','index','retrieval','matchCount','snippets','strategy','intelligence'])
        assert(!Object.hasOwn(noRelated.structuredContent,key));
      assert(!JSON.stringify(noRelated).includes(name));
      assert.deepEqual([peer.launches.length,peer.stage2Frames.length],before);
      inspectRelated.canonicalUnavailable = true;
      // An identical signature may replay the retained successful operation.
      // A fresh valid request must really reach the missing-owner boundary.
      const noArchitecture = await invoke({name:'relai_inspect',arguments:{...architectureScope,maxResults:99}});
      assert.equal(noArchitecture?.isError,true);
      assert.equal(noArchitecture.structuredContent?.errorCode,'NATIVE_ACTION_UNAVAILABLE');
      for (const key of ['modules','index','architecture','entryPoints','summary','hotspots','intelligence'])
        assert(!Object.hasOwn(noArchitecture.structuredContent,key));
      assert(!JSON.stringify(noArchitecture).includes(name));
      assert.deepEqual([peer.launches.length,peer.stage2Frames.length],before);
      inspectArchitecture.canonicalUnavailable = true;
      const noAudit = await invoke({name:'relai_inspect',arguments:{...auditScope,maxResults:7}});
      assert.equal(noAudit?.isError,true);
      assert.equal(noAudit.structuredContent?.errorCode,'NATIVE_ACTION_UNAVAILABLE');
      for (const key of ['modules','index','architecture','entryPoints','summary','hotspots','readiness','intelligence'])
        assert(!Object.hasOwn(noAudit.structuredContent,key));
      assert(!JSON.stringify(noAudit).includes(name) && !JSON.stringify(noAudit).includes('make:Doctor'));
      assert.deepEqual([peer.launches.length,peer.stage2Frames.length],before);
      inspectAudit.canonicalUnavailable = true;
      const deniedSemantic = await invoke({name:'relai_search',arguments:{...semanticScope,query:exact,maxResults:2}});
      assert.equal(deniedSemantic?.isError,true);
      assert.equal(deniedSemantic.structuredContent?.errorCode,'NATIVE_ACTION_UNAVAILABLE');
      for (const key of ['results','strategy','retrieval','fingerprint','index','resultCount'])
        assert(!Object.hasOwn(deniedSemantic.structuredContent,key));
      assert(!JSON.stringify(deniedSemantic).includes(name));
      assert.deepEqual([peer.launches.length,peer.stage2Frames.length],before);
      semanticSearch.canonicalUnavailable = true;
    }};
  } finally { fs.unlinkSync(file); }
}

function passed(body,alias) {
  assert.deepEqual([body.workspace,body.ok,body.validationStatus,body.completedUnits,body.executedUnits,body.totalUnits],
    [alias,true,'passed',1,1,1]);
  assert.deepEqual(body.checks,[check]);
  assert.equal(body.results.length,1);
  assert.equal(body.results[0].exitCode,0);
  assert.equal(body.results[0].stdout.trim(),'InstalledChecksFixture');
}

export async function assertChecksOwnerUnavailable(peer,request,alias = workspace) {
  const before = [peer.launches.length,peer.stage2Frames.length];
  const reply = await request({name:'relai_validate',arguments:{workspace:alias,...checksArgs,timeoutMs:12000}});
  assert.equal(reply?.isError,true);
  assert.equal(reply.structuredContent?.errorCode,'NATIVE_ACTION_UNAVAILABLE');
  assert.equal(reply.structuredContent?.results,undefined);
  assert.equal(reply.structuredContent?.checks,undefined);
  assert.deepEqual([peer.launches.length,peer.stage2Frames.length],before);
}

export async function checkHttpChecks({session, workspace:alias, work_id, peer}) {
  const receipt = {dispatches:[],resultDispatches:[]};
  const invoke = async params => {
    const reply = await session.request('tools/call',params);
    assert.equal(reply.response.status,200);
    return reply.body.result;
  };
  for (const scope of [{workspace:alias},{work_id}]) {
    const result = await witnessed(peer,'streamable-http',
      invoke,{name:'relai_validate',arguments:{...scope,...checksArgs}},receipt,alias);
    passed(result,alias);
  }
  return {...receipt,workAfterRestart:true,verifyLoss:() => assertChecksOwnerUnavailable(peer,invoke,alias)};
}

export async function installedChecks({rpc,repo,otherLaunches,peer}) {
  assert.equal(path.basename(repo),workspace);
  let serial = 12000;
  const receipt = {dispatches:[],resultDispatches:[]};
  const call = async (name,args) => (await rpc(++serial,'tools/call',{name,arguments:{workspace,...args}})).result;
  const request = (name,args) => witnessed(peer,'stdio',
    params => call(params.name,params.arguments),{name,arguments:{workspace,...args}},receipt);
  const before = otherLaunches.length;
  const regular = await request('relai_validate',{...checksArgs,checksText:'# ignored\r\n' + check + '\r\n'});
  passed(regular,workspace);
  assert.deepEqual(regular.skippedChecks,[{command:check,cwd:'.',reason:'duplicate'}]);

  // A single checksText line can legitimately exceed the direct command
  // limit; the direct check must still be rejected without starting a unit.
  const long = check + ' #' + 'a'.repeat(20001);
  const counts = [peer.launches.length,peer.stage2Frames.length];
  const rejected = await call('relai_validate',{action:'checks',check:long});
  assert.equal(rejected?.isError,true);
  assert.equal(rejected.structuredContent?.errorCode,'INVALID_TOOL_ARGUMENTS');
  assert.deepEqual([peer.launches.length,peer.stage2Frames.length],counts);
  const text = await request('relai_validate',{action:'checks',checksText:long,timeoutMs:11000});
  assert.deepEqual([text.ok,text.validationStatus,text.executedUnits],[true,'passed',1]);

  // Work completion must reuse the evidence from the single embedded
  // validation. No extra validation, second edit or second session is allowed.
  fs.writeFileSync(path.join(repo,'package.json'),'{}\n',{flag:'wx',mode:0o600});
  fs.mkdirSync(path.join(repo,'src'),{mode:0o700});
  const started = await call('relai_work',{mode:'normal',action:'begin',bootstrap:'none',
    title:'Post-edit checks',objective:'Verify one task-owned fixture file.'});
  assert.equal(started?.isError,false,started?.structuredContent?.error);
  const {work_id} = started.structuredContent;
  assert.match(work_id,/^[a-f0-9-]{36}$/);
  const content = 'export const taskOwned = true;\n';
  const edited = await request('relai_edit',{work_id,path:'src/tools.js',content,runChecks:true});
  assert.equal(edited.ok,true);
  assert.equal(edited.mutationEffect,'applied');
  assert.equal(fs.readFileSync(path.join(repo,'src/tools.js'),'utf8'),content);
  const settled = [peer.launches.length,peer.stage2Frames.length];
  const done = await call('relai_work',{work_id,action:'finish',summary:'Embedded validation passed.'});
  assert.equal(done?.isError,false,done?.structuredContent?.error);
  assert.equal(done.structuredContent.validationStatus,'passed');
  // Finish now has its own canonical owner. Re-running Checks would emit
  // another child/frame and fail this exact one-Finish assertion.
  receipt.finishDispatches = await waitForInstalledStage2Dispatch(peer.stage2Frames,settled[1],{
    transport:'stdio',routedBinding:'relai_work:finish',label:'Finish after embedded checks',correlations:peer.stage2Correlations
  });
  assert.deepEqual(peer.launches.slice(settled[0]),['canonical']);
  assert.deepEqual([peer.launches.length,peer.stage2Frames.length],[settled[0]+1,settled[1]+1]);
  for (const command of otherLaunches.slice(before)) {
    assert(['git','/bin/git','/usr/bin/git'].includes(command),'only Git observations may accompany native Checks');
  }
  return {...receipt,nestedEdit:true,checksTextAbove20k:true,closedWithoutRerun:true};
}
