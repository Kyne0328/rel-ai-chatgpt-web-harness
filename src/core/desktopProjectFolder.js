// Compatibility transport for the shipping Electron utility process. Only
// desktop startup installs it. The Rust owner selects the configured folder,
// or returns the saved file access state. Neither operation returns a path.
import { execFile } from 'node:child_process';
import { promisify } from 'node:util';
import path from 'node:path';
import { homedir } from 'node:os';

const run = promisify(execFile);
const directory = path.resolve(import.meta.dirname, '..', '..', 'bin', 'relai-native', 'desktop-backend');
const executable = path.join(directory, process.platform === 'win32' ? 'relai-mcp.exe' : 'relai-mcp');
const states = new Set(['opened', 'notFound', 'unavailable', 'unsupported']);
let busy = false;
let accessPending = null;

export async function openDesktopProjectFolder(alias) {
  if (typeof alias !== 'string' || !alias.length || alias.length > 80 || /[^A-Za-z0-9._-]/.test(alias)) return { state:'notFound' };
  if (busy) return { state:'unavailable' };
  busy = true;
  try {
    // Pass only owner-selected config and the local graphical session, not
    // connector tokens, language runtimes, dynamic loader or program overrides.
    const stdout = await runDesktop(['--desktop-open-project',alias], true);
    const reply = JSON.parse(stdout);
    if (reply && Object.keys(reply).length === 1 && states.has(reply.state)) return { state:reply.state };
  } catch { /* Never retry in JS or surface paths, raw stderr or config. */ }
  finally { busy = false; }
  return { state:'unavailable' };
}

async function runDesktop(args, graphical) {
  const env = { REL_AI_MCP_CONFIG:path.resolve(process.env.REL_AI_MCP_CONFIG || path.join(homedir(), '.rel-ai-mcp','config.json')) };
  const keys = ['HOME','USERPROFILE','SystemRoot','WINDIR','LOCALAPPDATA','APPDATA'];
  if (graphical) keys.push('DISPLAY','WAYLAND_DISPLAY','XDG_RUNTIME_DIR','XDG_CONFIG_HOME','XDG_DATA_HOME','XDG_CONFIG_DIRS','XDG_DATA_DIRS','DBUS_SESSION_BUS_ADDRESS');
  for (const key of keys) if (process.env[key]) env[key] = process.env[key];
  const {stdout} = await run(executable, args, {
    cwd:directory, env, shell:false, windowsHide:true, timeout:8000, maxBuffer:1024, encoding:'utf8', killSignal:'SIGKILL'
  });
  return stdout;
}

const accessStates = new Set(['on','off','missing','unavailable','unsupported']);
export function readDesktopProjectFileAccess() {
  // Coalesce concurrent reads only; a new page read must see the current primary.
  accessPending ??= runDesktop(['--desktop-project-file-access'],false).then(stdout => {
    const reply = JSON.parse(stdout);
    if (!reply || Object.keys(reply).length !== 1 || !accessStates.has(reply.state)) throw new Error('Invalid saved file access.');
    return { state:reply.state };
  }).catch(() => ({state:'unavailable'})).finally(() => { accessPending = null; });
  return accessPending;
}
