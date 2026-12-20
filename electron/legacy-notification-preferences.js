import { importResourceModule } from './resource-path.js';

const { readJsonFile, writeJsonAtomic } = await importResourceModule('src/durableState.ts');

export function readNotificationPreferences(statePath, fallback, onRecovery) {
  return readJsonFile(statePath, { backup: true, fallback, onRecovery });
}

export function writeNotificationPreferences(statePath, preferences) {
  writeJsonAtomic(statePath, preferences, { mode: 0o600, backup: true });
}
