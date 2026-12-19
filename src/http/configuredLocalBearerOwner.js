import { createNativeConfiguredLocalBearerVerifier } from '../core/nativeConfiguredLocalBearer.js';

// Only the selected Linux npm stage seals the expected artifact digest.
// Eligibility at server startup is separate from the owner's result.
/** @type {string | null} */
const LOCAL_MCP_BEARER_SHA256 = null;
export const PACKAGED_CONFIGURED_LOCAL_BEARER = LOCAL_MCP_BEARER_SHA256 !== null;

/** @param {string} token */
export function createConfiguredLocalBearerVerifier(token) {
  if (LOCAL_MCP_BEARER_SHA256 === null) throw new Error('Installed local MCP bearer owner unavailable.');
  return createNativeConfiguredLocalBearerVerifier(token,LOCAL_MCP_BEARER_SHA256);
}
