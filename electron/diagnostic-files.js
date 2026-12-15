import { execFile } from 'node:child_process';
import * as fs from 'node:fs';
import * as path from 'node:path';
import { importResourceModule } from './resource-path.js';

const { sanitizeDiagnosticValue } = await importResourceModule('src/diagnostics.js');

const EXPORT_LIMIT = 2 * 1024 * 1024;
const EXPORT_TOO_LARGE = 'Diagnostic export exceeds the 2 MiB safety limit.';

async function exportWindowsReport(profile, sanitized) {
  const text = JSON.stringify(sanitized, null, 2);
  // Bound the outgoing pipe. Only Rust assembles and checks the final bytes.
  if (Buffer.byteLength(text, 'utf8') > EXPORT_LIMIT) throw new Error(EXPORT_TOO_LARGE);
  const unavailable = () => new Error('Desktop diagnostic export unavailable.');
  if (typeof profile !== 'string' || !path.isAbsolute(profile)
    || typeof process.resourcesPath !== 'string' || !path.isAbsolute(process.resourcesPath)) throw unavailable();
  const binary = path.join(process.resourcesPath, 'bin/relai-native/desktop-backend/relai-mcp.exe');
  const env = process.env.SystemRoot ? { SystemRoot:process.env.SystemRoot } : {};
  const receipt = await new Promise((resolve, reject) => {
    let inputFailed = false;
    const child = execFile(binary, ['--desktop-export-diagnostics'], {
      cwd:profile, env, encoding:'utf8', shell:false, windowsHide:true, timeout:10000, maxBuffer:2048, killSignal:'SIGKILL'
    }, (error, stdout, stderr) => {
      // A lost acknowledgement is not a reason to rewrite via JS or retry.
      if (inputFailed || error || stderr) return reject(unavailable());
      try { resolve(JSON.parse(stdout)); } catch { reject(unavailable()); }
    });
    if (!child.stdin) return reject(unavailable());
    child.stdin.on('error', () => { inputFailed = true; });
    child.stdin.end(text);
  });
  if (!receipt || Object.keys(receipt).length !== 1) throw unavailable();
  if (receipt.tooLarge === true) throw new Error(EXPORT_TOO_LARGE);
  const { filename } = receipt;
  if (typeof filename !== 'string' || !/^relai-diagnostic-state-\d{8}-\d{6}Z\.json$/.test(filename)) throw unavailable();
  const directory = path.join(profile, 'diagnostics');
  return { ok:true, path:path.join(directory, filename), directory, filename };
}

function createDiagnosticFiles({ app, shell, now = () => new Date() } = {}) {
  if (!app || typeof app.getPath !== 'function') throw new Error('Electron app path access is required.');
  if (!shell || typeof shell.openPath !== 'function') throw new Error('Electron shell access is required.');

  function directory() {
    return path.join(app.getPath('userData'), 'diagnostics');
  }

  function serviceLogPath() {
    return path.join(directory(), 'service.log');
  }

  function crashDumpsPath() {
    try {
      const configured = String(app.getPath('crashDumps') || '').trim();
      if (configured) return configured;
    } catch {}
    return path.join(directory(), 'crashes');
  }

  function listCrashDumps(limit = 20) {
    let entries;
    try { entries = fs.readdirSync(crashDumpsPath(), { withFileTypes: true }); }
    catch { return []; }
    return entries
      .filter(entry => entry.isFile() && !entry.isSymbolicLink() && entry.name.toLowerCase().endsWith('.dmp'))
      .map(entry => {
        const file = path.join(crashDumpsPath(), entry.name);
        const stat = fs.statSync(file);
        return { name: entry.name, bytes: stat.size, modifiedAt: stat.mtime.toISOString() };
      })
      .sort((left, right) => right.modifiedAt.localeCompare(left.modifiedAt))
      .slice(0, Math.max(0, Math.min(100, Number(limit) || 20)));
  }

  async function openFolder() {
    const target = await ensureDirectory();
    const error = await shell.openPath(target);
    if (error) throw new Error(error);
    return { ok: true, directory: target };
  }

  async function exportReport(report) {
    const windows = process.platform === 'win32' && app.isPackaged === true;
    const exportedAt = windows ? null : now();
    const sanitized = sanitizeDiagnosticValue({
      ...(report || {}),
      desktopCrashDumps: listCrashDumps()
    });
    if (windows) return exportWindowsReport(app.getPath('userData'), sanitized);
    const payload = {
      schemaVersion: 1,
      exportedAt: exportedAt.toISOString(),
      report: sanitized
    };
    const text = JSON.stringify(payload, null, 2);
    if (Buffer.byteLength(text, 'utf8') > EXPORT_LIMIT) throw new Error(EXPORT_TOO_LARGE);
    const targetDirectory = await ensureDirectory();
    const filename = `relai-diagnostic-state-${fileTimestamp(exportedAt)}.json`;
    const target = path.join(targetDirectory, filename);
    await fs.promises.writeFile(target, text, { encoding: 'utf8', mode: 0o600 });
    return { ok: true, path: target, directory: targetDirectory, filename };
  }

  async function ensureDirectory() {
    const target = directory();
    await fs.promises.mkdir(target, { recursive: true, mode: 0o700 });
    return target;
  }

  return { directory, serviceLogPath, crashDumpsPath, listCrashDumps, openFolder, exportReport };
}

function fileTimestamp(value) {
  return value.toISOString().replace(/[-:]/g, '').replace(/\.\d{3}Z$/, 'Z').replace('T', '-');
}

export { createDiagnosticFiles, fileTimestamp };
