import assert from 'node:assert/strict';
import { createInterface } from 'node:readline';
import {
  CLIENT_CAPABILITIES_META_KEY,
  CLIENT_INFO_META_KEY,
  PROTOCOL_VERSION_META_KEY
} from '@modelcontextprotocol/server';
import { localHttpFetch } from './http-test-server.mjs';

export const MCP_VERSION = '2026-07-28';

export function mcpHeaders(method, {
  token = '',
  name = '',
  sessionId = '',
  protocolVersion = MCP_VERSION,
  extra = {}
} = {}) {
  return {
    'content-type': 'application/json',
    accept: 'application/json, text/event-stream',
    ...(protocolVersion ? { 'mcp-protocol-version': protocolVersion } : {}),
    ...(method ? { 'mcp-method': method } : {}),
    ...(name ? { 'mcp-name': name } : {}),
    ...(sessionId ? { 'mcp-session-id': sessionId } : {}),
    ...(token ? { authorization: `Bearer ${token}` } : {}),
    ...extra
  };
}

export function mcpBody(id, method, params = {}, options = {}) {
  const clientInfo = options.clientInfo || { name: 'relai-http-test', version: '1.0.0' };
  const capabilities = options.capabilities || {};
  const protocolVersion = options.protocolVersion === undefined ? MCP_VERSION : options.protocolVersion;
  return JSON.stringify({
    jsonrpc: '2.0',
    ...(id == null ? {} : { id }),
    method,
    params: {
      ...params,
      _meta: {
        ...(params?._meta || {}),
        [PROTOCOL_VERSION_META_KEY]: protocolVersion,
        [CLIENT_INFO_META_KEY]: clientInfo,
        [CLIENT_CAPABILITIES_META_KEY]: capabilities
      }
    }
  });
}

// One reader for Exec and its concurrent Work.cancel: replies may arrive in
// either order. A completed request from this same child, not stderr, another
// launcher, or an unsolicited notification, demonstrates forward progress.
export function installedStdioRpc(server, {watchdog = false} = {}) {
  const pending = new Map();
  const lines = createInterface({input:server.stdout});
  const started = Date.now();
  let last = started, expired = '', timer;
  const detail = () => 'elapsedMs=' + (Date.now()-started) + ' idleMs=' + (Date.now()-last)
    + ' exit=' + (server.exitCode ?? '-') + ' signal=' + (server.signalCode ?? '-')
    + ' watchdog=' + (expired || 'no');
  const rejectPending = error => {
    for (const {reject} of pending.values()) reject(error);
    pending.clear();
  };
  function expire(reason) {
    if (expired) return;
    expired = reason;
    rejectPending(Error('installed stdio watchdog fired: ' + detail()));
    server.kill('SIGKILL');
  }
  // Keep the outer 90 s bound even when this CLI is run without its parent.
  const total = watchdog ? setTimeout(() => expire('total'),90_000) : undefined;
  function progress() {
    if (!watchdog || expired) return;
    clearTimeout(timer);
    last = Date.now();
    timer = setTimeout(() => expire('idle'),40_000);
  }
  progress();
  server.once('close', () => { clearTimeout(timer); clearTimeout(total); });
  lines.on('line',value => {
    if (!value.trim()) return;
    try {
      assert(value.length <= 2*1024*1024,'oversized installed STDIO frame');
      const message = JSON.parse(value), waiter = pending.get(message.id);
      if (!waiter) return;
      assert(message.jsonrpc === '2.0' && Object.hasOwn(message,'result') !== Object.hasOwn(message,'error'),
        'invalid installed stdio reply');
      pending.delete(message.id);
      progress();
      waiter.resolve(message);
    } catch (error) { rejectPending(error); }
  });
  lines.once('close',() => rejectPending(Error('installed stdio closed before reply: ' + detail())));
  return async function rpc(id, method, params = {}) {
    assert(!pending.has(id),'duplicate pending installed stdio request');
    assert(!expired && !lines.closed, 'installed stdio closed before request: ' + detail());
    const result = new Promise((resolve,reject) => pending.set(id,{resolve,reject}));
    server.stdin.write(mcpBody(id, method, params) + '\n');
    return result;
  };
}

export async function readMcpResponse(response) {
  const text = await response.text();
  if (!text.trim()) return null;
  if ((response.headers.get('content-type') || '').includes('text/event-stream')) {
    const frames = text.split(/\n\n+/).map(frame => frame.trim()).filter(Boolean);
    const data = frames.flatMap(frame => frame.split(/\r?\n/))
      .filter(line => line.startsWith('data:'))
      .map(line => line.slice(5).trim())
      .filter(Boolean);
    if (!data.length) throw new Error(`MCP SSE response contained no data: ${text}`);
    return JSON.parse(data.at(-1));
  }
  return JSON.parse(text);
}

export async function postMcp(base, {
  id,
  method,
  params = {},
  token = '',
  name = '',
  sessionId = '',
  protocolVersion = MCP_VERSION,
  clientInfo,
  capabilities = {},
  extraHeaders = {}
}) {
  const response = await localHttpFetch(`${base}/mcp`, {
    method: 'POST',
    headers: mcpHeaders(method, { token, name, sessionId, protocolVersion, extra: extraHeaders }),
    body: mcpBody(id, method, params, { protocolVersion, clientInfo, capabilities })
  });
  return { response, body: await readMcpResponse(response) };
}

export async function createHttpMcpSession(base, options = {}) {
  const token = String(options.token || '');
  const clientInfo = options.clientInfo || { name: options.clientName || 'relai-http-test', version: '1.0.0' };
  const capabilities = options.capabilities || {};
  let nextId = Number(options.initialRequestId || 1);
  const discovery = await postMcp(base, {
    id: nextId++,
    method: 'server/discover',
    token,
    clientInfo,
    capabilities
  });
  if (discovery.response.status !== 200 || discovery.body?.error) {
    throw new Error(`MCP server/discover failed with HTTP ${discovery.response.status}: ${JSON.stringify(discovery.body)}`);
  }

  async function request(method, params = {}, requestOptions = {}) {
    const requestCapabilities = requestOptions.capabilities === undefined
      ? capabilities
      : requestOptions.capabilities;
    const requestClientInfo = requestOptions.clientInfo || clientInfo;
    const name = requestOptions.name === undefined
      ? expectedName(method, params)
      : requestOptions.name;
    return postMcp(base, {
      id: requestOptions.id ?? nextId++,
      method,
      params,
      token,
      name,
      sessionId: requestOptions.sessionId || '',
      protocolVersion: requestOptions.protocolVersion === undefined ? MCP_VERSION : requestOptions.protocolVersion,
      clientInfo: requestClientInfo,
      capabilities: requestCapabilities,
      extraHeaders: requestOptions.extraHeaders || {}
    });
  }

  async function notify(method, params = {}, requestOptions = {}) {
    return request(method, params, { ...requestOptions, id: null });
  }

  async function close() {
    return { ok: true, stateless: true };
  }

  return {
    base,
    token,
    sessionId: '',
    initialize: discovery,
    discovery,
    clientInfo,
    capabilities,
    request,
    notify,
    close
  };
}

function expectedName(method, params) {
  if (method === 'tools/call' || method === 'prompts/get') return String(params?.name || '');
  if (['events/subscribe', 'events/unsubscribe'].includes(method)) return String(params?.name || '');
  if (['resources/read', 'resources/subscribe', 'resources/unsubscribe'].includes(method)) {
    return String(params?.uri || '');
  }
  return '';
}
