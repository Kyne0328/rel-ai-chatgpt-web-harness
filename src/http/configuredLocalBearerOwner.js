import { createNativeConfiguredLocalBearerVerifier } from '../core/nativeConfiguredLocalBearer.js';

// The exact package seals the artifact digest and the installation role.
// Eligibility at server startup is separate from the owner's result.
/** @type {string | null} */
const LOCAL_MCP_BEARER_SHA256 = null;
/** @type {string} */
const LOCAL_MCP_BEARER_ROLE = 'standalone';
// The ordinary Linux desktop ships both the utility listener and CLI.
export const PACKAGED_LINUX_LOCAL_BEARER = LOCAL_MCP_BEARER_ROLE === 'linux-desktop';
export const PACKAGED_CONFIGURED_LOCAL_BEARER = LOCAL_MCP_BEARER_SHA256 !== null && LOCAL_MCP_BEARER_ROLE === 'standalone';
export const PACKAGED_DESKTOP_CONFIGURED_LOCAL_BEARER = LOCAL_MCP_BEARER_SHA256 !== null && LOCAL_MCP_BEARER_ROLE === 'windows-utility';

/** @param {string} token */
export function createConfiguredLocalBearerVerifier(token) {
  if (LOCAL_MCP_BEARER_SHA256 === null) throw new Error('Installed local MCP bearer owner unavailable.');
  return createNativeConfiguredLocalBearerVerifier(token,LOCAL_MCP_BEARER_SHA256);
}
