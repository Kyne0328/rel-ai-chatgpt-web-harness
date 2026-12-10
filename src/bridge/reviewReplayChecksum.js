// Replay's owner reads and admits the stored checkpoint. The packaged verifier
// sees only the same byte sequence hashed at issuance, never an authority.
import { loadPackagedProjection } from './packagedProjection.js';

const CHUNK = 16 * 1024;
const ABI = new Map([['abi_version',0],['input_ptr',0],['begin',0],['feed',1],['finish',0],['reset',0]]);
const unavailable = () => new Error('Native review checkpoint replay unavailable.');
let runtime;

export function verifyReviewReplayChecksum(payloadBytes, expected) {
  const hex = Buffer.from(String(expected || ''), 'utf8');
  if (hex.length !== 64) return false;
  try {
    runtime ||= loadPackagedProjection('review-replay', ABI, { input:[CHUNK,1] },
      64 * 1024, 2 * 1024 * 1024, unavailable);
    const { api, input } = runtime;
    api.begin();
    for (let at = 0; at < payloadBytes.length; at += CHUNK) {
      const chunk = payloadBytes.subarray(at, at + CHUNK);
      new Uint8Array(api.memory.buffer, input, chunk.length).set(chunk);
      if (api.feed(chunk.length) !== 0) throw unavailable();
    }
    new Uint8Array(api.memory.buffer, input, 64).set(hex);
    const result = api.finish();
    if (result !== 0 && result !== 1) throw unavailable();
    return result === 1;
  } catch {
    throw unavailable();
  } finally {
    runtime?.api.reset();
  }
}
