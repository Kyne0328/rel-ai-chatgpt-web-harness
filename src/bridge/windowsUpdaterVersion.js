import { loadPackagedProjection } from './packagedProjection.js';

// Filled only by the ordinary Windows and Linux packager. Development does not use this owner.
const WINDOWS_UPDATER_VERSION_SHA256 = null;
const MAX_VERSION = 256;
const ABI = new Map([['abi_version', 0], ['input_ptr', 0], ['admit', 4], ['install_gate', 4]]);
const unavailable = () => new Error('The installed Windows update version verifier is unavailable.');

// The host holds the live state. Keep these enum values aligned with Install
// in relai-windows-updater-version; an unrecognized result never starts work.
const outcomes = [null, null, 'busy', 'skip', 'unverified', 'blocked', 'recheck-deferral',
  'arm', 'waiting', 'direct', 'consume-deferred', 'begin'];
const replies = { direct:[5, 6, 11], defer:[7, 9], resume:[8, 10] };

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
    downloaded: (version, expected, prerelease) => run(2, version, expected, prerelease),
    install(mode, data, observeWork) {
      const kind = { direct:1, defer:2, resume:3 }[mode];
      const flags = Number(data.attempt) | (Number(data.started) << 1) | (Number(data.retrying) << 2)
        | (Number(data.state === 'downloaded') << 3) | (Number(data.verified) << 4) | (Number(data.deferred) << 5);
      let code = api.install_gate(kind, flags, 0, 0);
      // Before observing Work the module can only refuse or ask to observe.
      // A premature Begin (even a valid final code) is never an admission.
      if (code !== 1) {
        if (![2, 3, 4].includes(code)) throw unavailable();
        return outcomes[code];
      }
      const { blocked, deferIfBusy } = observeWork();
      code = api.install_gate(kind, flags, blocked ? 2 : 1, Number(deferIfBusy));
      const outcome = outcomes[code];
      if (!replies[mode].includes(code) || (outcome === 'begin' && blocked !== false)) {
        throw unavailable();
      }
      return outcome;
    }
  };
}
