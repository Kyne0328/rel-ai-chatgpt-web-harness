// Exercise the installed default stdio route against two private loopback fixture origins only.
import assert from 'node:assert/strict';
import { once } from 'node:events';
import fs from 'node:fs';
import http from 'node:http';
import path from 'node:path';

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
