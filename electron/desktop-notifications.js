import * as path from 'node:path';
import { spawnSync } from 'node:child_process';
import { importResourceModule } from './resource-path.js';

// Windows packages omit the former notification preference writer. Ordinary
// Electron development and the other desktop packages keep the same store.
const windowsPackage = process.platform === 'win32' && process.versions.electron !== undefined
  && (await import('electron')).app.isPackaged === true;
const legacyPreferences = windowsPackage ? null : await import('./legacy-notification-preferences.js');
const { errorGuidance } = await importResourceModule('src/contracts/errors.ts');

const DEFAULT_NOTIFICATION_PREFERENCES = Object.freeze({
  enabled: true,
  taskCompleted: true,
  errors: false,
  connectionStatus: true,
  applicationUpdates: true,
  ignoredUpdateVersion: ''
});
const NOTIFICATION_CATEGORIES = new Set([
  'taskCompleted',
  'errors',
  'connectionStatus',
  'applicationUpdates'
]);

function normalizeNotificationPreferences(value, fallback = DEFAULT_NOTIFICATION_PREFERENCES) {
  const source = value && typeof value === 'object' ? value : {};
  const base = fallback && typeof fallback === 'object' ? fallback : DEFAULT_NOTIFICATION_PREFERENCES;
  return {
    enabled: booleanValue(source.enabled, booleanValue(base.enabled, true)),
    taskCompleted: booleanValue(source.taskCompleted, booleanValue(base.taskCompleted, true)),
    errors: booleanValue(source.errors, booleanValue(base.errors, false)),
    connectionStatus: booleanValue(source.connectionStatus, booleanValue(base.connectionStatus, true)),
    applicationUpdates: booleanValue(source.applicationUpdates, booleanValue(base.applicationUpdates, true)),
    ignoredUpdateVersion: cleanText(
      typeof source.ignoredUpdateVersion === 'string'
        ? source.ignoredUpdateVersion
        : base.ignoredUpdateVersion,
      80
    )
  };
}

// The existing synchronous settings IPC must not acknowledge a save before
// the Rust owner finishes. Do not resolve a missing installed PE from source.
function dashboardNotificationPreferences(profile, preferences) {
  const unavailable = () => new Error('Desktop notification preferences unavailable.');
  if (process.platform !== 'win32' || typeof profile !== 'string' || !path.isAbsolute(profile)
    || typeof process.resourcesPath !== 'string' || !path.isAbsolute(process.resourcesPath)) throw unavailable();
  const binary = path.join(process.resourcesPath, 'bin/relai-native/desktop-backend/relai-mcp.exe');
  const env = process.env.SystemRoot ? { SystemRoot:process.env.SystemRoot } : {};
  const saving = preferences !== undefined;
  const result = spawnSync(binary, ['--desktop-window-session', 'notification-preferences'], {
    cwd:profile, env, shell:false, windowsHide:true, timeout:4000, maxBuffer:32 * 1024, killSignal:'SIGKILL',
    input:JSON.stringify(saving ? { op:'save', preferences } : { op:'read' }), encoding:'utf8'
  });
  if (result.status !== 0 || result.error || result.stderr) throw unavailable();
  let receipt;
  try { receipt = JSON.parse(result.stdout); } catch { throw unavailable(); }
  if (saving) {
    if (receipt?.saved !== true || Object.keys(receipt).length !== 1) throw unavailable();
    return;
  }
  if (typeof receipt?.recovered !== 'boolean' || Object.keys(receipt).length !== 2
    || !receipt.preferences || typeof receipt.preferences !== 'object' || Array.isArray(receipt.preferences)) throw unavailable();
  return receipt;
}

function createDesktopNotifications(options = {}) {
  const {
    app,
    Notification,
    iconPath = '',
    isReady = () => true,
    useNativeNotifications = true,
    showFallbackNotification = null,
    onNotificationClick = () => {},
    onLog = () => {}
  } = options;
  if (!app || typeof app.getPath !== 'function') throw new TypeError('Electron app is required.');

  const windows = windowsPackage || (process.platform === 'win32' && app.isPackaged === true);
  const statePath = windows ? null : path.join(safeUserDataPath(app), 'desktop-notifications.json');
  const notifiedKeys = new Set();
  let ownerUnavailable = false;
  let preferences = readPreferences();
  let lastDeliveryIssueKey = '';

  function readPreferences() {
    try {
      const onRecovery = details => onLog('Recovered desktop notification preferences from backup.', {
        source: 'desktop-notifications',
        level: 'warning',
        ...details
      });
      if (windows) {
        const profile = app.getPath('userData');
        const receipt = dashboardNotificationPreferences(profile);
        if (receipt.recovered) {
          const file = path.join(profile, 'desktop-notifications.json');
          onRecovery({ path:file, backupPath:file + '.bak', reason:'malformed_json' });
        }
        ownerUnavailable = false;
        return normalizeNotificationPreferences(receipt.preferences);
      }
      return normalizeNotificationPreferences(legacyPreferences.readNotificationPreferences(
        statePath, DEFAULT_NOTIFICATION_PREFERENCES, onRecovery
      ));
    } catch (error) {
      onLog(`Desktop notification preferences could not be read: ${cleanText(error?.message || error, 240)}`, {
        source: 'desktop-notifications',
        level: 'warning'
      });
      // An unavailable owner must not silently unmute an existing profile.
      // No defaults are written. A later settings read/change can recover.
      if (windows) {
        ownerUnavailable = true;
        return { ...DEFAULT_NOTIFICATION_PREFERENCES, enabled:false };
      }
      return { ...DEFAULT_NOTIFICATION_PREFERENCES };
    }
  }

  function getPreferences() {
    if (ownerUnavailable) preferences = readPreferences();
    return { ...preferences };
  }

  function updatePreferences(patch = {}) {
    if (ownerUnavailable) preferences = readPreferences();
    const next = normalizeNotificationPreferences(
      patch && typeof patch === 'object' ? { ...preferences, ...patch } : preferences,
      preferences
    );
    try {
      if (ownerUnavailable) throw new Error('Desktop notification preferences unavailable.');
      if (windows) dashboardNotificationPreferences(app.getPath('userData'), next);
      else legacyPreferences.writeNotificationPreferences(statePath, next);
      preferences = next;
      return { ok: true, preferences: getPreferences() };
    } catch (error) {
      const technicalMessage = cleanText(error?.message || error, 400) || 'Desktop notification preferences could not be saved.';
      onLog(technicalMessage, { source: 'desktop-notifications', level: 'error', code: 'notification_preferences_save_failed' });
      return {
        ok: false,
        error: 'Desktop notification settings could not be saved. Try again. Open Troubleshooting if the problem continues.',
        preferences: { ...preferences }
      };
    }
  }

  function setEnabled(value) {
    const result = updatePreferences({ enabled: value === true });
    if (!result.ok) throw new Error(result.error || 'Desktop notification preferences could not be saved.');
    return result.preferences.enabled;
  }

  function reportDeliveryIssue(code, message, technicalDetail = '') {
    const detail = cleanText(technicalDetail, 240);
    const issueKey = `${code}:${detail || message}`;
    if (issueKey === lastDeliveryIssueKey) return;
    lastDeliveryIssueKey = issueKey;
    onLog(detail ? `${message}: ${detail}` : message, {
      source: 'desktop-notifications',
      level: 'warning',
      code
    });
  }

  function show(category, content = {}, eventOptions = {}) {
    if (!NOTIFICATION_CATEGORIES.has(category)) return false;
    if (!preferences.enabled || !preferences[category]) return false;
    const version = cleanText(eventOptions.version, 80);
    if (category === 'applicationUpdates' && version && preferences.ignoredUpdateVersion === version) return false;
    if (!isReady()) return false;

    const title = cleanText(content.title, 100);
    const body = cleanText(content.body, 260);
    if (!title) return false;
    if (!useNativeNotifications) {
      try {
        const shown = typeof showFallbackNotification === 'function'
          && showFallbackNotification({ category, title, body, silent: false }) === true;
        if (!shown) {
          reportDeliveryIssue('notification_delivery_unavailable', 'Desktop notifications are unavailable in the current system configuration.');
          return false;
        }
        lastDeliveryIssueKey = '';
        return true;
      } catch (error) {
        reportDeliveryIssue(
          'notification_delivery_failed',
          'Desktop notification could not be shown',
          error?.message || error
        );
        return false;
      }
    }
    if (typeof Notification?.isSupported === 'function' && !Notification.isSupported()) {
      reportDeliveryIssue('notification_delivery_unavailable', 'Desktop notifications are unavailable in the current system configuration.');
      return false;
    }

    try {
      const notificationOptions = { title, body, silent: false };
      if (iconPath) notificationOptions.icon = iconPath;
      const notification = new Notification(notificationOptions);
      if (typeof notification.on === 'function') notification.on('click', onNotificationClick);
      notification.show();
      lastDeliveryIssueKey = '';
      return true;
    } catch (error) {
      reportDeliveryIssue(
        'notification_delivery_failed',
        'Desktop notification could not be shown',
        error?.message || error
      );
      return false;
    }
  }

  function showOnce(key, category, content, eventOptions) {
    const normalizedKey = cleanText(key, 200);
    if (!normalizedKey || notifiedKeys.has(normalizedKey)) return false;
    const shown = show(category, content, eventOptions);
    if (shown) notifiedKeys.add(normalizedKey);
    return shown;
  }

  function handleDesktopStatusChange(previous = {}, current = {}) {
    const previousState = desktopState(previous);
    const currentState = desktopState(current);
    if (previousState === currentState) return false;
    if (currentState === 'error') {
      const guidance = errorGuidance(current.errorCode);
      return show('errors', {
        title: 'Rel.AI needs attention',
        body: cleanText(`${guidance.title}. ${guidance.recovery}`, 220)
      });
    }
    if (currentState === 'ready') {
      return show('connectionStatus', {
        title: 'Connection ready',
        body: 'The secure ChatGPT connection is active and configured workspaces are available.'
      });
    }
    if (currentState === 'authorization_required') {
      return show('connectionStatus', {
        title: 'ChatGPT authorization required',
        body: 'Open Rel.AI to approve the current ChatGPT connection.'
      });
    }
    if (currentState === 'stopped' && previousState !== 'stopped') {
      return show('connectionStatus', {
        title: 'Rel.AI service stopped',
        body: 'The local service and public ChatGPT connection are no longer running.'
      });
    }
    return false;
  }

  function handleUpdateStatus(status = {}) {
    const state = String(status.state || '');
    const version = cleanText(status.availableVersion, 80);
    if (state === 'available' && version) {
      return showOnce(`update:available:${version}`, 'applicationUpdates', {
        title: 'Update available',
        body: `Rel.AI MCP ${version} is available to download.`
      }, { version });
    }
    if (state === 'downloaded' && version && status.integrityVerified === true) {
      return showOnce(`update:downloaded:${version}`, 'applicationUpdates', {
        title: 'Update ready to install',
        body: `Rel.AI MCP ${version} is downloaded and ready to install.`
      }, { version });
    }
    if (state === 'error') {
      const error = cleanText(status.error, 200);
      const guidance = errorGuidance('update_failed');
      return showOnce(`update:error:${status.errorCode || ''}:${error}`, 'errors', {
        title: 'Application update failed',
        body: guidance.recovery
      });
    }
    return false;
  }

  return {
    getPreferences,
    updatePreferences,
    setEnabled,
    show,
    handleDesktopStatusChange,
    handleUpdateStatus
  };
}

function desktopState(status = {}) {
  if (status.errorCode || status.error || status.tunnelStatus === 'failed') return 'error';
  if (status.serverRunning && status.authenticationRequired === true) return 'authorization_required';
  if (status.connectionState?.chatgptReadiness?.status === 'ready') return 'ready';
  if (!status.serverRunning) return 'stopped';
  return 'connecting';
}

function booleanValue(value, fallback) {
  return typeof value === 'boolean' ? value : fallback;
}

function cleanText(value, limit) {
  const text = String(value || '').replace(/[\r\n\t]+/g, ' ').replace(/\s+/g, ' ').trim();
  if (!limit || text.length <= limit) return text;
  return `${text.slice(0, Math.max(0, limit - 1)).trimEnd()}...`;
}

function safeUserDataPath(app) {
  try { return app.getPath('userData'); } catch { return process.cwd(); }
}

export {
  DEFAULT_NOTIFICATION_PREFERENCES,
  createDesktopNotifications,
  normalizeNotificationPreferences
};
