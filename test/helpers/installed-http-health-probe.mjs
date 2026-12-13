// Exercise the installed default stdio route against two private loopback fixture origins only.
import assert from 'node:assert/strict';
import { once } from 'node:events';
import fs from 'node:fs';
import http from 'node:http';
import path from 'node:path';
import { waitForInstalledStage2Dispatch } from './http-test-server.mjs';

const HOST = '127.0.0.1';
const title = '  café &amp; 雪  ';
const json = JSON.stringify({ ok:false, detail:`<title data-fixture="yes">${title}</title>` }) + '\n';
const html = '<!DOCTYPE html><TITLE>Legacy résumé</TITLE>\n';
const headers = { connection:'close', 'content-type':'application/json; charset=utf-8' };

async function start(server) {
  const ready = once(server, 'listening');
  server.listen(0, HOST);
  await ready;
  const address = server.address();
  assert(address && address.address === HOST && Number.isInteger(address.port) && address.port > 0);
  return address.port;
}

async function stop(server) {
  if (!server.listening) return;
  const closed = once(server, 'close');
  server.close();
  server.closeAllConnections();
  await closed;
}

export async function installedHttpHealthProbe({ state, rpc, native, launches, invalidateNative }) {
  let mode = 'native', requests = [], outsideRequests = 0;
  const outside = http.createServer((_req, res) => {
    outsideRequests++;
    res.writeHead(200, headers).end(json);
  });
  let outsidePort;
  const server = http.createServer((req, res) => {
    requests.push([req.method, req.url]);
    if (mode === 'redirect' && requests.length < 3) {
      res.writeHead(302, { connection:'close', location:requests.length === 1 ? '/redirect-back' : '/health' }).end();
    } else if (mode === 'cross-origin') {
      res.writeHead(302, { connection:'close', location:`http://${HOST}:${outsidePort}/health` }).end();
    } else if (mode === 'html') {
      res.writeHead(200, { ...headers, 'content-type':'text/html; charset=utf-8' }).end(html);
    } else {
      res.writeHead(200, headers).end(json);
    }
  });
  try {
    outsidePort = await start(outside);
    const port = await start(server);
    const profile = path.join(state, 'connection.json');
    const profileBytes = JSON.stringify({ host:HOST, port });
    fs.writeFileSync(profile, profileBytes, {flag:'wx', mode:0o600});
    const base = `http://${HOST}:${port}`;
    // Distinct deadline inputs avoid the ordinary async operation cache reusing an earlier /health receipt.
    const call = (id, route='/health') => rpc(id, 'tools/call', { name:'relai_validate',
      arguments:{ workspace:'acceptance', action:'http', route, timeoutMs:4000 + id } });
    const baseline = launches().length;
    const oneGet = [['GET','/health']];
    function receipt(reply, expectedTitle, body) {
      assert.equal(reply.result?.isError, false, 'local health probe failed');
      // Preserve the exact dynamically issued final URL. Compare all payload
      // fields; validate the operation identity shape and timeline separately.
      const { timeline, operationId, ...result } = reply.result.structuredContent;
      assert.match(operationId, /^fallback_[0-9a-f-]{36}$/);
      assert.equal(timeline?.phase, 'result-ready');
      assert.equal(timeline?.executed, true);
      assert.deepEqual(result, { ok:true, workspace:'acceptance', route:'/health', reachable:true,
        statusCode:200, finalUrl:`${base}/health`, responseBytes:Buffer.byteLength(body), title:expectedTitle });
    }

    receipt(await call(91), title, json);
    assert.deepEqual(requests, oneGet);
    assert.deepEqual(launches().slice(baseline), native ? [true] : []);

    // Native eligibility depends on no hop, not merely status and final URL.
    requests = [];
    mode = 'redirect';
    receipt(await call(92), title, json);
    assert.deepEqual(requests, [['GET','/health'],['GET','/redirect-back'],['GET','/health']]);

    requests = [];
    mode = 'html';
    receipt(await call(93), 'Legacy résumé', html);
    assert.deepEqual(requests, oneGet);

    requests = [];
    const alien = await call(94, `/\\${HOST}:${outsidePort}/health`);
    assert.equal(alien.result?.isError, true);
    assert.match(alien.result?.structuredContent?.error || '', /configured local Rel\.AI origin/i);
    assert.deepEqual(requests, []);

    mode = 'cross-origin';
    const redirected = await call(95);
    assert.equal(redirected.result?.isError, true);
    assert.equal(redirected.result.structuredContent.reachable, false);
    assert.match(redirected.result.structuredContent.error, /redirect outside the configured local Rel\.AI origin/i);
    assert.deepEqual(requests, oneGet);
    assert.equal(outsideRequests, 0);
    assert.deepEqual(launches().slice(baseline), native ? [true] : [], 'legacy or refused call reached the helper');

    if (native && invalidateNative) {
      mode = 'native';
      requests = [];
      const failed = await invalidateNative(() => call(96));
      assert.equal(failed.result?.isError, true, 'native failure retried via the legacy receipt');
      assert.equal(failed.result.structuredContent.reachable, false);
      assert.match(failed.result.structuredContent.error, /native local health response unavailable\./i);
      assert.deepEqual(requests, oneGet, 'native failure retried the approved fetch');
      assert.deepEqual(launches().slice(baseline), [true], 'altered helper reached execution');
    }
    assert.equal(outsideRequests, 0);
    assert.equal(fs.readFileSync(profile, 'utf8'), profileBytes);
    return { cases:native && invalidateNative ? 6 : 5, verifiedHelperDispatches:launches().length-baseline,
      noOriginEscape:true, nativeFailureNoRetry:Boolean(native && invalidateNative) };
  } finally {
    await Promise.all([stop(server), stop(outside)]);
  }
}

// Existing authenticated HTTP transport and stdio exercise the same public
// request. No token is passed on to the configured test-owned GET endpoint.
const splitBody = 'a'.repeat(16368) + '<title class=x>雪 café</title>' + 'x'.repeat(250000);
const lateTitle = 'b'.repeat(65536) + '<title>outside summary</title>';
async function configuredFixture(state, run) {
  const visits = [];
  let other = 0, credentials = false, otherPort;
  const outside = http.createServer((_req,res) => { other++; res.writeHead(200).end(); });
  const server = http.createServer((req,res) => {
    credentials ||= req.headers.authorization != null || req.headers.cookie != null;
    visits.push([req.method,req.url]);
    const redirect = location => res.writeHead(302,{connection:'close',location}).end();
    if (req.url === '/other') return redirect('http://' + HOST + ':' + otherPort + '/health');
    if (req.url === '/loop') return redirect('/loop');
    if (req.url.startsWith('/jump/')) {
      const next = Number(req.url.slice(6)) - 1;
      return redirect(next ? '/jump/' + next : '/health');
    }
    if (req.url === '/events') {
      res.writeHead(200,{connection:'close','content-type':'TEXT/event-stream; charset=utf-8'});
      res.write('data: keep open\n\n');
      return;
    }
    if (req.url === '/missing') return res.writeHead(404,headers).end(json);
    if (req.url === '/large') return res.writeHead(200,headers).end(splitBody);
    if (req.url === '/late') return res.writeHead(200,headers).end(lateTitle);
    if (req.url === '/html') return res.writeHead(200,{...headers,'content-type':'text/html'}).end(html);
    if (req.url === '/health') return res.writeHead(200,headers).end(json);
    res.writeHead(500,headers).end();
  });
  try {
    otherPort = await start(outside);
    const port = await start(server);
    const profile = path.join(state,'connection.json');
    const bytes = JSON.stringify({host:HOST,port});
    fs.writeFileSync(profile,bytes,{flag:'wx',mode:0o600});
    try {
      return await run({base:'http://' + HOST + ':' + port,otherPort,visits});
    } finally {
      assert.equal(fs.readFileSync(profile,'utf8'),bytes);
      fs.unlinkSync(profile);
      assert.equal(other,0,'a refused target was contacted');
      assert.equal(credentials,false,'private GET must not inherit transport credentials');
    }
  } finally { await Promise.all([stop(server),stop(outside)]); }
}

export async function installedConfiguredHttp({state,workspace,work_id,transport,peer,invoke}) {
  const dispatches = [];
  const counts = [peer.launches.length,peer.stage2Frames.length];
  let serial = 4000;
  const call = (route,scope = {workspace}) => invoke({name:'relai_validate',
    arguments:{...scope,action:'http',route,timeoutMs:++serial}});
  await configuredFixture(state,async ({base,otherPort,visits}) => {
    async function request(route,paths,success,scope) {
      const begin = [visits.length,peer.launches.length,peer.stage2Frames.length];
      const reply = await call(route,scope);
      assert.equal(reply?.isError,!success,reply?.structuredContent?.error);
      assert.notEqual(reply.structuredContent?.status,'running','the bounded local probe must finish');
      assert.deepEqual(visits.slice(begin[0]),paths.map(path => ['GET',path]));
      assert.deepEqual(peer.launches.slice(begin[1]),['canonical']);
      if (success) dispatches.push(...await waitForInstalledStage2Dispatch(peer.stage2Frames,begin[2],{
        transport,label:'configured route ' + route,routedBinding:'relai_validate:http',
        correlations:peer.stage2Correlations
      }));
      else assert.equal(peer.stage2Frames.length,begin[2]);
      return reply.structuredContent;
    }
    function verify(result,route,expectedTitle,body,final = route,status = 200) {
      const {operationId,timeline,...content} = result;
      assert.match(operationId,/^fallback_[0-9a-f-]{36}$/);
      assert.equal(timeline?.phase,'result-ready');
      assert.equal(timeline?.executed,true);
      // Compact HTTP removes unchanged argument echoes on successful calls.
      // The GET sequence above still proves the exact requested route.
      const echo = transport === 'streamable-http' && status === 200 ? {} : {route};
      assert.deepEqual(content,{ok:status===200,workspace,...echo,reachable:true,statusCode:status,
        finalUrl:base + final,responseBytes:Buffer.byteLength(body),title:expectedTitle});
    }
    verify(await request('/health',['/health'],true),'/health',title,json);
    if (work_id) verify(await request('/health',['/health'],true,{work_id}),'/health',title,json);
    verify(await request('/html',['/html'],true),'/html','Legacy résumé',html);
    verify(await request('/large',['/large'],true),'/large','雪 café',splitBody);
    verify(await request('/late',['/late'],true),'/late','',lateTitle);
    verify(await request('/events',['/events'],true),'/events','','');
    verify(await request('/jump/5',['/jump/5','/jump/4','/jump/3','/jump/2','/jump/1','/health'],true),
      '/jump/5',title,json,'/health');
    const missing = await request('/missing',['/missing'],false);
    verify(missing,'/missing',title,json,'/missing',404);
    const loop = await request('/loop',Array(6).fill('/loop'),false);
    assert.equal(loop.reachable,false);
    assert.match(loop.error,/HTTP probe exceeded 5 redirects/);
    const outside = await request('/other',['/other'],false);
    assert.equal(outside.reachable,false);
    assert.match(outside.error,/redirect outside the configured local Rel\.AI origin/);
    const bad = await request('/\\' + HOST + ':' + otherPort + '/health',[],false);
    assert.match(bad.error,/configured local Rel\.AI origin/);
    const relative = await request('//' + HOST + ':' + otherPort + '/health',[],false);
    assert.match(relative.error,/protocol-relative URLs are not accepted/);
  });
  const canonicalCalls = work_id ? 12 : 11;
  assert.deepEqual(peer.launches.slice(counts[0]),Array(canonicalCalls).fill('canonical'));
  assert.equal(dispatches.length,work_id ? 7 : 6);
  assert.equal(peer.stage2Frames.length - counts[1],dispatches.length);
  const verifyLoss = () => configuredFixture(state,async ({visits}) => {
    const start = [peer.launches.length,peer.stage2Frames.length];
    const denied = await call('/health');
    assert.equal(denied?.isError,true);
    assert.equal(denied.structuredContent?.errorCode,'NATIVE_ACTION_UNAVAILABLE');
    assert.equal(denied.structuredContent?.responseBytes,undefined);
    assert.deepEqual(visits,[]);
    assert.deepEqual([peer.launches.length,peer.stage2Frames.length],start);
  });
  return {dispatches,canonicalCalls,verifyLoss,workAfterRestart:Boolean(work_id),
    noOriginEscape:true,noCredentials:true,streamedSummary:true,redirectBound:true};
}
