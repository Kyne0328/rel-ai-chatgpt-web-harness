// Source tests and the manual macOS installer only. Windows and Linux omit this module.
import { compareUpdateVersions, isUpdateVersion } from './update-version.js';

export const legacyUpdateVersionAdmission = {
  offer(available, installed, allowPrerelease) {
    if (!isUpdateVersion(available, { allowPrerelease })) return 2;
    if (!isUpdateVersion(installed, { allowPrerelease:true })) return 3;
    return compareUpdateVersions(available, installed, { allowPrerelease:true }) > 0 ? 1 : 4;
  },
  downloaded(version, expected, allowPrerelease) {
    return isUpdateVersion(version, { allowPrerelease }) && version === expected ? 1 : 5;
  },
  install(mode, data, observeWork) {
    if (mode === 'direct' && data.attempt) return 'busy';
    if (!data.started) return 'skip';
    if (mode === 'resume' && (!data.deferred || data.state !== 'downloaded' || !data.verified)) return 'skip';
    if (data.retrying) return 'busy';
    if (data.state !== 'downloaded' || !data.verified) return 'unverified';
    const { blocked, deferIfBusy } = observeWork();
    if (mode === 'resume') return blocked ? 'waiting' : 'consume-deferred';
    if (mode === 'defer') return blocked ? 'arm' : 'direct';
    if (blocked) return deferIfBusy ? 'recheck-deferral' : 'blocked';
    return 'begin';
  }
};
