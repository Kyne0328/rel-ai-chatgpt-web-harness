

import fs from 'node:fs';
import * as path from "node:path";
import { cleanText } from './app-updater-status.js';
import { updateCheckTime } from './update-install-marker.js';

const AUTO_CHECK_INTERVAL_MS = 24 * 60 * 60 * 1000;
const AUTO_CHECK_DELAY_MS = 15 * 1000;

function createUpdateStateStore({ app, onLog = () => {} }) {
  const native = app.isPackaged === true && (process.platform === 'win32' || process.platform === 'linux');
  // Neither installed owner resolves the JS state file or a fallback cwd.
  let statePath;
  if (!native) {
    let profile;
    try { profile = app.getPath('userData'); } catch { profile = process.cwd(); }
    statePath = path.join(profile, 'update-state.json');
  }
  const legacy = native ? null : import('./legacy-update-check-store.js')
    .then(({ createLegacyUpdateCheckStore }) => createLegacyUpdateCheckStore(statePath));
  let lastCheckAt = 0;
  const hydrated = (native ? updateCheckTime(app) : legacy.then(store => store.read()))
    .then(value => { lastCheckAt = Number(value.lastCheckAt || 0); })
    .catch(error => logStateError('read', error));

  async function readLastCheck() {
    await hydrated;
    return lastCheckAt;
  }

  async function writeLastCheck(timestamp) {
    await hydrated;
    lastCheckAt = Number(timestamp || 0);
    try {
      if (native) await updateCheckTime(app, lastCheckAt);
      else {
        // Capture this caller's value before loading the legacy store.
        const next = lastCheckAt;
        await legacy.then(store => store.write(next));
      }
    } catch (error) {
      logStateError('save', error);
    }
  }

  function logStateError(action, error) {
    onLog(`Could not ${action} update-check time: ${cleanText(error?.message || error, 200)}`, {
      source: 'updater',
      level: 'warning'
    });
  }

  return { readLastCheck, writeLastCheck };
}

function detectUpdateSupport({ app, platform, env, resourcesPath = process.resourcesPath }) {
  if (!app.isPackaged) return { supported: false, reason: 'Updates are available only in an installed Rel.AI MCP build.' };
  if (platform === 'win32') {
    if (env.PORTABLE_EXECUTABLE_DIR || env.PORTABLE_EXECUTABLE_FILE) {
      return { supported: false, reason: 'Portable builds must be updated manually from the GitHub Releases page.' };
    }
    return { supported: true, reason: '' };
  }
  if (platform === 'linux') {
    if (env.APPIMAGE || readLinuxPackageType(resourcesPath) === 'deb') return { supported: true, reason: '' };
    return { supported: false, reason: 'Automatic updates are available for installed Linux AppImage and DEB builds.' };
  }
  if (platform === 'darwin') return { supported: true, reason: '' };
  return { supported: false, reason: 'Automatic updates are not available for this operating system.' };
}

function readLinuxPackageType(resourcesPath) {
  try {
    return fs.readFileSync(path.join(String(resourcesPath || ''), 'package-type'), 'utf8').trim().toLowerCase();
  } catch {
    return '';
  }
}

function createLogger(onLog) {
  const write = (level, args) => {
    const message = args.map(value => value instanceof Error ? value.message : String(value || '')).join(' ');
    onLog(cleanText(message, 1000), { source: 'updater', level });
  };
  return {
    info: (...args) => write('info', args),
    warn: (...args) => write('warning', args),
    error: (...args) => write('error', args),
    debug: (...args) => write('info', args)
  };
}

export { AUTO_CHECK_DELAY_MS, AUTO_CHECK_INTERVAL_MS, createLogger, createUpdateStateStore, detectUpdateSupport };
