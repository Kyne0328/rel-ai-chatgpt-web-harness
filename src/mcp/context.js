import * as crypto from 'node:crypto';
import * as fs from 'node:fs';
import * as path from 'node:path';
import {
  BAGGAGE_META_KEY,
  CLIENT_CAPABILITIES_META_KEY,
  CLIENT_INFO_META_KEY,
  PROTOCOL_VERSION_META_KEY,
  TRACEPARENT_META_KEY,
  TRACESTATE_META_KEY
} from '@modelcontextprotocol/server';
import { getStateDir } from '../statePaths.js';
import { MCP_PROTOCOL_VERSION } from './protocol.js';
import { principalIdentity } from './principal.ts';

const SERVER_INSTANCE_ID = crypto.randomUUID();
const OPENAI_SESSION_META_KEY = 'openai/session';

function openAiConversationId(value) {
  const source = objectValue(value);
  const nestedMeta = objectValue(source._meta);
  return String(source[OPENAI_SESSION_META_KEY] || nestedMeta[OPENAI_SESSION_META_KEY] || '');
}

function toolContext(context, options = {}) {
  const envelope = context?.mcpReq?.envelope || {};
  const requestMeta = context?.mcpReq?._meta || context?.mcpReq?.params?._meta || {};
  const client = objectValue(envelope[CLIENT_INFO_META_KEY]);
  const capabilities = objectValue(envelope[CLIENT_CAPABILITIES_META_KEY]);
  const requestHeaders = httpHeaders(context?.http?.req);
  for (const key of [TRACEPARENT_META_KEY, TRACESTATE_META_KEY, BAGGAGE_META_KEY]) {
    if (envelope[key] != null) requestHeaders[key] = String(envelope[key]);
  }
  return {
    publicHttpOnly: options.publicHttpOnly === true || Boolean(context?.http),
    requestId: options.requestId ?? context?.mcpReq?.id,
    serverInstanceId: SERVER_INSTANCE_ID,
    transportType: String(options.transportType || (context?.http ? 'streamable-http' : 'stdio')),
    protocolVersion: String(envelope[PROTOCOL_VERSION_META_KEY] || MCP_PROTOCOL_VERSION),
    clientName: String(client.name || ''),
    clientVersion: String(client.version || ''),
    clientCapabilities: capabilities,
    conversationId: openAiConversationId(requestMeta) || openAiConversationId(envelope),
    requestHeaders,
    principal: options.principal || context?.http?.authInfo || principalIdentity(options.principal || context?.http?.authInfo),
    signal: options.signal || context?.http?.req?.signal,
    mcp: {
      envelope,
      method: context?.mcpReq?.method,
      authInfo: context?.http?.authInfo || null,
      inputResponses: context?.mcpReq?.inputResponses || null
    }
  };
}


function httpHeaders(request) {
  const result = {};
  try {
    for (const [key, value] of request?.headers?.entries?.() || []) {
      result[String(key).toLowerCase()] = String(value);
    }
  } catch {}
  return result;
}

const keyPublicationWait = new Int32Array(new SharedArrayBuffer(4));
const KEY_UNAVAILABLE = 'Request state key is unavailable.';

function sameStateFile(left, right) {
  return left.dev === right.dev && left.ino === right.ino && left.mode === right.mode
    && left.size === right.size && left.mtimeNs === right.mtimeNs
    && left.ctimeNs === right.ctimeNs && left.nlink === right.nlink;
}

function readPublishedRequestKey(file) {
  for (let attempt = 0; attempt <= 12; attempt += 1) {
    let named;
    try { named = fs.lstatSync(file, { bigint: true }); }
    catch (error) {
      if (error?.code === 'ENOENT') return null;
      throw error;
    }
    if (!named.isFile()
      || (typeof process.geteuid === 'function' && (named.uid !== BigInt(process.geteuid()) || (named.mode & 0o077n)))) {
      throw new Error(KEY_UNAVAILABLE);
    }
    if (named.nlink === 2n && named.size === 44n && attempt < 12) {
      // The file is fully synced, but the writer has not unlinked its
      // staging name yet. Never use a multiply-linked saved key.
      Atomics.wait(keyPublicationWait, 0, 0, 5);
      continue;
    }
    if (named.nlink !== 1n) throw new Error(KEY_UNAVAILABLE);
    const fd = fs.openSync(file, fs.constants.O_RDONLY | (fs.constants.O_NOFOLLOW || 0) | (fs.constants.O_NONBLOCK || 0));
    try {
      if (!sameStateFile(named, fs.fstatSync(fd, { bigint: true }))) throw new Error(KEY_UNAVAILABLE);
      const existing = fs.readFileSync(fd, 'utf8').trim();
      if (Buffer.byteLength(existing, 'utf8') < 32
        || !sameStateFile(named, fs.fstatSync(fd, { bigint: true }))
        || !sameStateFile(named, fs.lstatSync(file, { bigint: true }))) throw new Error(KEY_UNAVAILABLE);
      return existing;
    } finally {
      fs.closeSync(fd);
    }
  }
  throw new Error(KEY_UNAVAILABLE);
}

function syncRequestKeyDirectory(directory, pinned) {
  if (pinned !== null) {
    fs.fsyncSync(pinned);
    return;
  }
  let fd;
  try {
    fd = fs.openSync(directory, 'r');
    fs.fsyncSync(fd);
  } catch (error) {
    // Match the existing durable writer's platform-specific directory sync.
    if (!['EINVAL', 'EPERM', 'EACCES', 'ENOTSUP', 'EISDIR'].includes(error?.code)) throw error;
  } finally {
    if (fd !== undefined) fs.closeSync(fd);
  }
}

function requestStateKey(config) {
  const explicit = String(process.env.REL_AI_REQUEST_STATE_KEY || '').trim();
  if (Buffer.byteLength(explicit, 'utf8') >= 32) return explicit;
  let pinned = null;
  try {
    const selected = getStateDir(config);
    fs.mkdirSync(selected, { recursive: true, mode: 0o700 });
    const directory = fs.realpathSync.native(selected);
    const owned = fs.statSync(directory, { bigint: true });
    if (!owned.isDirectory()
      || (typeof process.geteuid === 'function' && (owned.uid !== BigInt(process.geteuid()) || (owned.mode & 0o022n)))) {
      throw new Error(KEY_UNAVAILABLE);
    }
    if (process.platform === 'linux') {
      pinned = fs.openSync(directory, fs.constants.O_RDONLY | fs.constants.O_DIRECTORY | fs.constants.O_NOFOLLOW);
    }
    const rooted = pinned === null ? directory : '/proc/self/fd/' + pinned;
    const verifyDirectory = () => {
      const current = fs.statSync(selected, { bigint: true });
      const held = pinned === null ? owned : fs.fstatSync(pinned, { bigint: true });
      if (!current.isDirectory() || !held.isDirectory() || current.dev !== owned.dev
        || current.ino !== owned.ino || held.dev !== owned.dev || held.ino !== owned.ino
        || current.mode !== owned.mode || current.uid !== owned.uid) throw new Error(KEY_UNAVAILABLE);
    };
    verifyDirectory();
    const file = path.join(rooted, 'request-state.key');
    const current = readPublishedRequestKey(file);
    if (current !== null) {
      verifyDirectory();
      return current;
    }
    const stage = fs.mkdtempSync(path.join(rooted, '.relai-request-key-'));
    const candidate = path.join(stage, 'key');
    let created = false;
    try {
      const fd = fs.openSync(candidate, 'wx', 0o600);
      created = true;
      try {
        if (process.platform !== 'win32') fs.fchmodSync(fd, 0o600);
        fs.writeFileSync(fd, crypto.randomBytes(32).toString('base64url') + '\n', 'utf8');
        fs.fsyncSync(fd);
      } finally {
        fs.closeSync(fd);
      }
      verifyDirectory();
      try { fs.linkSync(candidate, file); }
      catch (error) {
        if (error?.code !== 'EEXIST') throw error;
      }
    } finally {
      if (created) fs.unlinkSync(candidate);
      fs.rmdirSync(stage);
    }
    syncRequestKeyDirectory(directory, pinned);
    const winner = readPublishedRequestKey(file);
    verifyDirectory();
    if (winner !== null) return winner;
  } catch {
    // Paths, temp filenames, and key bytes are not part of the public error.
    throw new Error(KEY_UNAVAILABLE);
  } finally {
    if (pinned !== null) fs.closeSync(pinned);
  }
  throw new Error(KEY_UNAVAILABLE);
}

function objectValue(value) {
  return value && typeof value === 'object' && !Array.isArray(value) ? value : {};
}

export { SERVER_INSTANCE_ID, openAiConversationId, requestStateKey, toolContext };
