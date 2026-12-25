import net from 'node:net';
import { randomUUID } from 'node:crypto';

type EffectRequest = Readonly<{
  workspace: string;
  action: string;
  arguments: Record<string, unknown>;
  app?: string;
  target?: unknown;
  member?: unknown;
  max?: number;
  displayId?: string;
  observation?: unknown;
  previous?: string;
  timeoutMs?: number;
  pollMs?: number;
  stableMs?: number;
}>;

type EffectOptions = Readonly<{
  check: () => void | Promise<void>;
  signal?: AbortSignal;
}>;

const MAX_REQUEST_BYTES = 384 * 1024;
const MAX_RESULT_BYTES = 24 * 1024 * 1024;
const DEFAULT_TIMEOUT_MS = 8_000;
const MAX_TIMEOUT_MS = 30_000;
const TERMINAL_RETIREMENT_MS = 1_500;
const NATIVE_UNAVAILABLE = 'NATIVE_DESKTOP_TURN_UNAVAILABLE';

function nativeError(code: string): Error {
  return Object.assign(new Error(code), { code, retryable: false });
}

/** This is only an inherited, private pipe from the native desktop parent. */
export function hasNativeWindowsEffectOwner(): boolean {
  return process.platform === 'win32' && process.env.REL_AI_MCP_PARENT_CONTROL === '1'
    && /^\\\\\.\\pipe\\relai-native-[0-9a-f]{8}-[0-9a-f]{64}$/i.test(
      process.env.REL_AI_MCP_NATIVE_DESKTOP_PIPE || ''
    );
}

/**
 * The authenticated tool owner supplies a live re-admission callback. A local
 * transport token or public JSON flag can never issue an effect by itself.
 * Every native effect, including input after a wait, is denied if that
 * callback no longer admits the same principal/Work/session/target.
 */
export function invokeNativeWindowsEffect(
  request: EffectRequest,
  { check, signal }: EffectOptions
): Promise<Record<string, unknown>> {
  if (!hasNativeWindowsEffectOwner()) throw nativeError(NATIVE_UNAVAILABLE);
  if (typeof check !== 'function' || !request.workspace || !request.action) {
    throw nativeError(NATIVE_UNAVAILABLE);
  }
  signal?.throwIfAborted();
  const requestId = randomUUID();
  const timeoutMs = Number.isSafeInteger(request.timeoutMs) && request.timeoutMs! > 0
    ? Math.min(request.timeoutMs!, MAX_TIMEOUT_MS) : DEFAULT_TIMEOUT_MS;
  const wire = JSON.stringify({
    version: 1, requestId, workspace: request.workspace, action: request.action,
    arguments: request.arguments,
    ...(request.app ? { app: request.app } : {}),
    ...(request.target ? { target: request.target } : {}),
    ...(request.member ? { member: request.member } : {}),
    ...(request.max != null ? { max: request.max } : {}),
    ...(request.displayId ? { displayId: request.displayId } : {}),
    ...(request.observation ? { observation: request.observation } : {}),
    ...(request.previous ? { previous: request.previous } : {}),
    timeoutMs,
    ...(request.pollMs != null ? { pollMs: request.pollMs } : {}),
    ...(request.stableMs != null ? { stableMs: request.stableMs } : {})
  }) + '\n';
  if (Buffer.byteLength(wire) > MAX_REQUEST_BYTES) throw nativeError('INVALID_TOOL_ARGUMENTS');
  return new Promise((resolve, reject) => {
    const socket = net.createConnection(process.env.REL_AI_MCP_NATIVE_DESKTOP_PIPE!);
    let finished = false;
    let started = false;
    const mutation = !new Set([
      'clipboard_read', 'app_targets', 'observe', 'screenshot', 'wait_for_change', 'wait_for_stable'
    ]).has(request.action);
    const lostOutcome = () => nativeError(started && mutation
      ? request.action === 'clipboard_write' ? 'CLIPBOARD_WRITE_OUTCOME_UNKNOWN'
        : 'COMPUTER_INPUT_OUTCOME_UNKNOWN'
      : NATIVE_UNAVAILABLE);
    const decoder = new TextDecoder('utf-8', { fatal: true, ignoreBOM: true });
    let buffer = '';
    let bufferedBytes = 0;
    let sequence = Promise.resolve();
    let terminal: { error: Error | undefined; value: Record<string, unknown> | undefined } | undefined;
    let retirementTimer: ReturnType<typeof setTimeout> | undefined;
    function finish(error?: Error, value?: Record<string, unknown>): void {
      if (finished) return;
      finished = true;
      clearTimeout(retirementTimer);
      signal?.removeEventListener('abort', onAbort);
      socket.removeAllListeners('timeout');
      socket.removeAllListeners('data');
      // Keep our guarded error handler for late close/write errors.
      socket.removeAllListeners('end');
      socket.removeAllListeners('close');
      socket.end();
      if (error) reject(error);
      else resolve(value || {});
    }
    function finishFromPeer(): void {
      if (terminal) finish(terminal.error, terminal.value);
      else finish(lostOutcome());
    }
    function receiveTerminal(error?: Error, value?: Record<string, unknown>): void {
      terminal = { error, value };
      // Keep the write side open until Rust retires the pipe, allowing it
      // to consume the one receipt before any next turn can use the slot.
      // An absent receipt never changes an already received result or
      // substitutes for a missing one; this wait has no effect to replay.
      retirementTimer = setTimeout(() => {
        finishFromPeer();
        socket.destroy();
      }, TERMINAL_RETIREMENT_MS);
      socket.write(JSON.stringify({ phase: 'received', requestId }) + '\n', writeError => {
        if (!writeError) return;
        finishFromPeer();
        socket.destroy();
      });
    }
    function onAbort(): void {
      // Once the OS boundary is acknowledged, a late cancellation cannot
      // claim a clean, safely-retryable refusal.
      if (!started) {
        finish(nativeError(NATIVE_UNAVAILABLE));
        socket.destroy();
      }
    }
    async function onFrame(line: string): Promise<void> {
      if (finished || terminal) return;
      let frame: Record<string, unknown>;
      try {
        frame = JSON.parse(line) as Record<string, unknown>;
      } catch {
        throw nativeError(NATIVE_UNAVAILABLE);
      }
      if (frame.requestId !== requestId) throw nativeError(NATIVE_UNAVAILABLE);
      if (frame.phase === 'recheck' || frame.phase === 'started') {
        let admitted = true;
        try {
          signal?.throwIfAborted();
          await check();
          signal?.throwIfAborted();
        } catch {
          admitted = false;
        }
        if (frame.phase === 'started' && admitted) started = true;
        if (!finished) {
          socket.write(JSON.stringify({
            phase: frame.phase, requestId, ok: admitted
          }) + '\n');
        }
        return;
      }
      if (frame.phase === 'result') {
        if (frame.ok === false && typeof frame.error === 'string' && /^[A-Z0-9_]+$/.test(frame.error)) {
          receiveTerminal(nativeError(frame.error));
          return;
        }
        if (frame.ok !== true || !started || !frame.result || typeof frame.result !== 'object' || Array.isArray(frame.result)) {
          throw nativeError(NATIVE_UNAVAILABLE);
        }
        receiveTerminal(undefined, frame.result as Record<string, unknown>);
        return;
      }
      throw nativeError(NATIVE_UNAVAILABLE);
    }
    signal?.addEventListener('abort', onAbort, { once: true });
    socket.on('connect', () => {
      if (!finished) socket.write(wire);
    });
    socket.on('data', (chunk: Buffer) => {
      if (finished || terminal) return;
      // Windows named pipes can split a UTF-8 scalar across data events.
      // Count wire bytes, including any partial scalar still held by the decoder.
      bufferedBytes += chunk.length;
      if (bufferedBytes > MAX_RESULT_BYTES + 4096) {
        finish(lostOutcome());
        socket.destroy();
        return;
      }
      try {
        buffer += decoder.decode(chunk, { stream: true });
      } catch {
        finish(lostOutcome());
        socket.destroy();
        return;
      }
      let index;
      while ((index = buffer.indexOf('\n')) !== -1) {
        const framed = buffer.slice(0, index + 1);
        bufferedBytes -= Buffer.byteLength(framed);
        const line = framed.slice(0, -1).replace(/\r$/, '');
        buffer = buffer.slice(index + 1);
        sequence = sequence.then(() => onFrame(line)).catch(() => {
          finishFromPeer();
          socket.destroy();
        });
      }
    });
    socket.on('timeout', () => {
      finishFromPeer();
      socket.destroy();
    });
    socket.setTimeout(timeoutMs + 2_000);
    socket.on('error', finishFromPeer);
    socket.on('end', finishFromPeer);
    socket.on('close', finishFromPeer);
  });
}
