// Compatibility transport for the shipping Electron utility process. Only
// desktop startup installs it. The Rust owner selects the saved primary folder
// and calls the OS file manager; Node never receives or opens the folder path.
import { execFile } from 'node:child_process';
import { promisify } from 'node:util';
import path from 'node:path';
import { homedir } from 'node:os';

const run = promisify(execFile);
const directory = path.resolve(import.meta.dirname, '..', '..', 'bin', 'relai-native', 'desktop-backend');
const executable = path.join(directory, process.platform === 'win32' ? 'relai-mcp.exe' : 'relai-mcp');
const states = new Set(['opened', 'notFound', 'unavailable', 'unsupported']);
let busy = false;

export async function openDesktopProjectFolder(alias) {
  if (typeof alias !== 'string' || !alias.length || alias.length > 80 || /[^A-Za-z0-9._-]/.test(alias)) return { state:'notFound' };
  if (busy) return { state:'unavailable' };
  busy = true;
  try {
    // Pass only owner-selected config and the local graphical session, not
    // connector tokens, language runtimes, dynamic loader or program overrides.
    const env = { REL_AI_MCP_CONFIG:path.resolve(process.env.REL_AI_MCP_CONFIG || path.join(homedir(), '.rel-ai-mcp','config.json')) };
    for (const key of ['HOME','USERPROFILE','SystemRoot','WINDIR','LOCALAPPDATA','APPDATA','DISPLAY','WAYLAND_DISPLAY','XDG_RUNTIME_DIR','XDG_CONFIG_HOME','XDG_DATA_HOME','XDG_CONFIG_DIRS','XDG_DATA_DIRS','DBUS_SESSION_BUS_ADDRESS']) {
      if (process.env[key]) env[key] = process.env[key];
    }
    const {stdout} = await run(executable, ['--desktop-open-project',alias], {
      cwd:directory, env, shell:false, windowsHide:true, timeout:8000, maxBuffer:1024, encoding:'utf8', killSignal:'SIGKILL'
    });
    const reply = JSON.parse(stdout);
    if (reply && Object.keys(reply).length === 1 && states.has(reply.state)) return { state:reply.state };
  } catch { /* Never retry in JS or surface paths, raw stderr or config. */ }
  finally { busy = false; }
  return { state:'unavailable' };
}
