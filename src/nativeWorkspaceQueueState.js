import { loadPackagedProjection } from './bridge/packagedProjection.js';

const MAX_BYTES = 64 * 1024;
const MAX_MEMORY = 64 * 1024 * 1024;

export function createWorkspaceQueueState(sha256) {
  const functions = new Map([['abi_version', 0], ['enqueue', 4], ['remove', 2], ['advance', 2],
    ['release', 2], ['pending', 1], ['waiting', 2], ['writer', 1], ['readers', 1]]);
  const unavailable = () => new Error('Installed workspace queue owner unavailable.');
  try {
    if (typeof sha256 !== 'string' || !/^[a-f0-9]{64}$/.test(sha256)) throw unavailable();
    return loadPackagedProjection('workspace-queue', functions, {}, MAX_BYTES, MAX_MEMORY, unavailable, sha256).api;
  } catch {
    throw unavailable();
  }
}
