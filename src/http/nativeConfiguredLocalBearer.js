import { loadPackagedProjection } from '../bridge/packagedProjection.js';

const CHUNK = 4096;
const SCHEME_BYTES = 7; // Initial extra bytes in the Rust transfer ABI.
const DENIED = 0;
const LOCAL_ADMIN = 1;
const MORE = 2;
const unavailable = () => new Error('Installed local MCP bearer owner unavailable.');

/**
 * @param {string} token the existing launch resolver's unchanged credential
 * @param {string} sha256 digest sealed by the selected installation stage
 * @returns {(authorization: string) => 'local_admin' | null}
 */
export function createNativeConfiguredLocalBearerVerifier(token, sha256) {
  let api, tokenScratch, offerScratch;
  try {
    if (typeof token !== 'string' || !token || !/^[a-f0-9]{64}$/.test(sha256)) throw unavailable();
    const abi = new Map([['abi_version',0], ['token_ptr',0], ['offer_ptr',0], ['begin',2], ['feed',2]]);
    const owner = loadPackagedProjection('local-mcp-bearer', abi,
      {token:[CHUNK,1], offer:[CHUNK + SCHEME_BYTES,1]}, 64 * 1024, 2 * 1024 * 1024, unavailable, sha256);
    api = owner.api;
    tokenScratch = new Uint8Array(api.memory.buffer, owner.token, CHUNK);
    offerScratch = new Uint8Array(api.memory.buffer, owner.offer, CHUNK + SCHEME_BYTES);
    // Validate the fixed startup decision before allowing the listener to bind.
    if (api.begin(1, 0) !== DENIED) throw unavailable();
  } catch {
    throw unavailable();
  }
  let failed = false;
  return authorization => {
    if (failed) throw unavailable();
    let credential, offered;
    try {
      // Exactly the previous comparison's Node trim and UTF-8 conversion.
      // Only the credential bytes and the complete offered value cross over;
      // Rust owns the scheme, exact comparison and fixed principal decision.
      credential = Buffer.from(token.trim());
      offered = Buffer.from(authorization.trim());
      let result = api.begin(credential.length, offered.length);
      if (result === DENIED) return null;
      if (result !== MORE || !credential.length || offered.length !== credential.length + SCHEME_BYTES) throw unavailable();
      for (let offset = 0; offset < credential.length; offset += CHUNK) {
        const count = Math.min(CHUNK, credential.length - offset);
        const start = offset === 0 ? 0 : offset + SCHEME_BYTES;
        const end = offset + count + SCHEME_BYTES;
        tokenScratch.set(credential.subarray(offset, offset + count));
        offerScratch.set(offered.subarray(start, end));
        result = api.feed(count, end - start);
        if (offset + count < credential.length ? result !== MORE : result !== DENIED && result !== LOCAL_ADMIN) {
          throw unavailable();
        }
      }
      return result === LOCAL_ADMIN ? 'local_admin' : null;
    } catch {
      // A trapped or inconsistent installed owner is never retried, and no
      // request in this process may fall over to stock authorization.
      failed = true;
      throw unavailable();
    } finally {
      credential?.fill(0);
      offered?.fill(0);
      tokenScratch.fill(0);
      offerScratch.fill(0);
    }
  };
}
