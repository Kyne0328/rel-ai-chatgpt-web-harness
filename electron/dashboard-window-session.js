// Fixed local calls from Electron main. No renderer IPC, shell program, or
// caller-selected file path. The native owner handles v2 parsing and replacement.
import { execFile } from 'node:child_process';
import { promisify } from 'node:util';
import path from 'node:path';
import { resolveResourcePath } from './resource-path.js';

const run = promisify(execFile);

export function createDashboardWindowSession(profile) {
  async function call(words) {
    if (typeof profile !== 'string' || !path.isAbsolute(profile)) throw new Error('No dashboard profile');
    const name = process.platform === 'win32' ? 'relai-mcp.exe' : 'relai-mcp';
    const binary = resolveResourcePath('bin/relai-native/desktop-backend/' + name);
    const env = {};
    if (process.platform === 'win32' && process.env.SystemRoot) env.SystemRoot = process.env.SystemRoot;
    const {stdout} = await run(binary, ['--desktop-window-session', ...words], {
      cwd:profile, env, shell:false, windowsHide:true, timeout:4000, maxBuffer:1024, killSignal:'SIGKILL', encoding:'utf8'
    });
    return JSON.parse(stdout);
  }
  return {
    read: () => call(['read']),
    async save({x, y, width, height}) {
      if (![x, y, width, height].every(Number.isFinite) || width <= 0 || height <= 0) throw new Error('Invalid window bounds');
      if (await call(['save', ...[x, y, width, height].map(String)]) !== true) throw new Error('Window session did not persist');
    }
  };
}
