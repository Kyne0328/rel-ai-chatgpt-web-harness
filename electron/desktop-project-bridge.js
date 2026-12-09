import { execFile } from 'node:child_process';
import * as path from 'node:path';
import { promisify } from 'node:util';

import { resolveResourcePath } from './resource-path.js';

const runFile = promisify(execFile);
const PROJECT_FOLDER_STATES = new Set(['opened', 'notFound', 'unavailable', 'unsupported']);
const PROJECT_ACCESS_STATES = new Set(['on', 'off', 'missing', 'unavailable', 'unsupported']);

function createDesktopProjectBridge({ app, serviceCwd, execute = runFile } = {}) {
  if (!app || typeof app.getPath !== 'function') throw new TypeError('Electron app is required.');
  if (!path.isAbsolute(serviceCwd || '')) throw new TypeError('Service working directory is required.');
  let opening = false;
  let accessPending = null;

  async function run(args, graphical) {
    const executable = resolveResourcePath(path.join(
      'bin', 'relai-native', 'desktop-backend', process.platform === 'win32' ? 'relai-mcp.exe' : 'relai-mcp'
    ));
    // Relative overrides must select the same config as the utility service.
    const env = {
      REL_AI_MCP_CONFIG: path.resolve(
        serviceCwd, process.env.REL_AI_MCP_CONFIG || path.join(app.getPath('home'), '.rel-ai-mcp', 'config.json')
      )
    };
    const keys = ['HOME', 'USERPROFILE', 'SystemRoot', 'WINDIR', 'LOCALAPPDATA', 'APPDATA'];
    if (graphical) keys.push(
      'DISPLAY', 'WAYLAND_DISPLAY', 'XDG_RUNTIME_DIR', 'XDG_CONFIG_HOME', 'XDG_DATA_HOME',
      'XDG_CONFIG_DIRS', 'XDG_DATA_DIRS', 'DBUS_SESSION_BUS_ADDRESS'
    );
    for (const key of keys) if (process.env[key]) env[key] = process.env[key];
    const { stdout } = await execute(executable, args, {
      cwd: path.dirname(executable),
      env,
      shell: false,
      windowsHide: true,
      timeout: 8_000,
      maxBuffer: 1_024,
      encoding: 'utf8',
      killSignal: 'SIGKILL'
    });
    return stdout;
  }

  async function openFolder(alias) {
    if (typeof alias !== 'string' || !alias.length || alias.length > 80 || /[^A-Za-z0-9._-]/.test(alias)) {
      return { state: 'notFound' };
    }
    if (opening) return { state: 'unavailable' };
    opening = true;
    try {
      const reply = JSON.parse(await run(['--desktop-open-project', alias], true));
      if (reply && Object.keys(reply).length === 1 && PROJECT_FOLDER_STATES.has(reply.state)) {
        return { state: reply.state };
      }
    } catch { /* Rust is the only behavior owner; never retry or fall back in JS. */ }
    finally { opening = false; }
    return { state: 'unavailable' };
  }

  function readFileAccess() {
    accessPending ??= run(['--desktop-project-file-access'], false)
      .then(stdout => {
        const reply = JSON.parse(stdout);
        if (!reply || Object.keys(reply).length !== 1 || !PROJECT_ACCESS_STATES.has(reply.state)) {
          throw new Error('Invalid saved file access.');
        }
        return { state: reply.state };
      })
      .catch(() => ({ state: 'unavailable' }))
      .finally(() => { accessPending = null; });
    return accessPending;
  }

  return Object.freeze({ openFolder, readFileAccess });
}

export { createDesktopProjectBridge };
