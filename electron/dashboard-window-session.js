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
    async place(area, saved = null) {
      const values = [area?.x, area?.y, area?.width, area?.height];
      if (!values.every(Number.isFinite) || area.width <= 0 || area.height <= 0) throw new Error('Invalid display bounds');
      const restore = saved !== null;
      const raw = restore ? [saved?.x, saved?.y, saved?.width, saved?.height] : [0, 0, 1, 1];
      if (!raw.every(Number.isFinite) || (restore && (saved.width <= 0 || saved.height <= 0))) throw new Error('Invalid window bounds');
      return call(['place', restore ? '1' : '0', ...values.map(String), ...raw.map(String)]);
    },
    async save(area, {x, y, width, height}) {
      const display = [area?.x, area?.y, area?.width, area?.height];
      if (!display.every(Number.isFinite) || area.width <= 0 || area.height <= 0) throw new Error('Invalid display bounds');
      if (![x, y, width, height].every(Number.isFinite) || width <= 0 || height <= 0) throw new Error('Invalid window bounds');
      return call(['save', ...display.map(String), ...[x, y, width, height].map(String)]);
    }
  };
}
