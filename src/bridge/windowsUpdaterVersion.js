import { loadPackagedProjection } from './packagedProjection.js';

// Filled only by the ordinary Windows packager. Development does not use this owner.
const WINDOWS_UPDATER_VERSION_SHA256 = null;
const MAX_VERSION = 256;
const ABI = new Map([['abi_version', 0], ['input_ptr', 0], ['admit', 4]]);
const unavailable = () => new Error('The installed Windows update version verifier is unavailable.');

export function createWindowsUpdaterVersionAdmission() {
  if (!/^[a-f0-9]{64}$/.test(WINDOWS_UPDATER_VERSION_SHA256)) throw unavailable();
  const { api, input } = loadPackagedProjection('windows-updater-version', ABI,
    { input:[2 * MAX_VERSION, 1] }, 64 * 1024, 2 * 1024 * 1024, unavailable, WINDOWS_UPDATER_VERSION_SHA256);
  const bytes = new Uint8Array(api.memory.buffer, input, 2 * MAX_VERSION);
  const encoder = new TextEncoder();
  const write = (text, offset) => {
    if (typeof text !== 'string' || text.length > MAX_VERSION) return MAX_VERSION + 1;
    const encoded = encoder.encode(text);
    if (encoded.length <= MAX_VERSION) bytes.set(encoded, offset);
    return encoded.length;
  };
  const run = (kind, left, right, prerelease) =>
    api.admit(kind, write(left, 0), write(right, MAX_VERSION), prerelease === true ? 1 : 0);
  return {
    offer: (available, installed, prerelease) => run(1, available, installed, prerelease),
    downloaded: (version, expected, prerelease) => run(2, version, expected, prerelease)
  };
}
