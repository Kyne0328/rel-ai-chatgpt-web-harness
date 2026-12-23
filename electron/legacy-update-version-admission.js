// Development and stock Linux only. Ordinary Windows never packages this owner.
import { compareUpdateVersions, isUpdateVersion } from './update-version.js';

export const legacyUpdateVersionAdmission = {
  offer(available, installed, allowPrerelease) {
    if (!isUpdateVersion(available, { allowPrerelease })) return 2;
    if (!isUpdateVersion(installed, { allowPrerelease:true })) return 3;
    return compareUpdateVersions(available, installed, { allowPrerelease:true }) > 0 ? 1 : 4;
  },
  downloaded(version, expected, allowPrerelease) {
    return isUpdateVersion(version, { allowPrerelease }) && version === expected ? 1 : 5;
  }
};
