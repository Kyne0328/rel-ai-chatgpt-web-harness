// Private service lifecycle results, never a desktop launch authorization.
import type { Socket } from 'node:net';

type Outcome = 'busy' | 'drained' | 'unconfirmed';

/**
 * Consume only the bounded owner-stdin command. The caller supplies the
 * existing server and the captured service pipe, never a renderer request.
 * Rust accepts the reply only from its current, kernel-attested child and
 * only for the one in-memory request it sent. An exit code is not the reply.
 */
export function startNativeIdleDrain(
  command: string,
  tryDrain: () => Promise<boolean> | null,
  reply: (nonce: string, outcome: Outcome) => Promise<boolean>
): { started: boolean; settled: Promise<boolean> } | undefined {
  const prefix = 'idle-drain ';
  if (!command.startsWith(prefix)) return undefined;
  const nonce = command.slice(prefix.length);
  if (nonce.length !== 64 || !/^[0-9a-f]+$/u.test(nonce)) return undefined;
  const result = tryDrain();
  return {
    started: result !== null,
    settled: (async () => {
      const outcome: Outcome = result === null ? 'busy'
        : await result.catch(() => false) === true ? 'drained' : 'unconfirmed';
      const delivered = await reply(nonce, outcome).catch(() => false);
      return delivered && outcome === 'drained';
    })()
  };
}

export function nativeIdleDrainEndpoint(nonce: string): string {
  return '\\\\.\\pipe\\relai-idle-drain-' + nonce;
}

export function sendNativeIdleDrainReply(socket: Socket, nonce: string, outcome: Outcome): Promise<boolean> {
  return new Promise(resolve => {
    let complete = false;
    const finish = (ok: boolean) => {
      if (complete) return;
      complete = true;
      clearTimeout(timeout);
      socket.destroy();
      resolve(ok);
    };
    const timeout = setTimeout(() => finish(false), 2_000);
    socket.once('connect', () => socket.write('idle-drain ' + nonce + ' ' + outcome + '\n'));
    socket.once('data', bytes => {
      // Remain connected until the parent has observed a live kernel peer
      // and read our exact frame. Then close without sending any tail.
      if (bytes.length !== 1 || bytes[0] !== 0x06) return finish(false);
      socket.end(() => finish(true));
    });
    socket.once('error', () => finish(false));
    socket.once('close', () => finish(false));
  });
}
