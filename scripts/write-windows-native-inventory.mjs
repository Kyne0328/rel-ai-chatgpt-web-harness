#!/usr/bin/env node
// Build-side receipt for the exact, self-contained native package payload.
import { createHash } from 'node:crypto';
import { createReadStream } from 'node:fs';
import { lstat, readdir, writeFile } from 'node:fs/promises';
import { join, resolve } from 'node:path';

const required = ['Rel.AI MCP.exe', 'Uninstall Rel.AI MCP.exe', 'mcp/relai-mcp.exe',
  'resources/node-runtime/node.exe', 'resources/bin/rel-ai-mcp-http.js'];
const compare = (a, b) => a < b ? -1 : a > b ? 1 : 0;

async function inventory(root) {
  const meta = await lstat(root);
  if (!meta.isDirectory() || meta.isSymbolicLink()) throw new Error('Native payload root must be an ordinary directory.');
  const pending = [''];
  const seen = new Set();
  const files = [];
  const directories = [];
  while (pending.length) {
    const relative = pending.pop();
    for (const leaf of await readdir(join(root, relative))) {
      // NSIS consumes this icon when compiling. It is not installed.
      if (!relative && leaf === 'favicon.ico') continue;
      const path = relative ? `${relative}/${leaf}` : leaf;
      const key = path.toLowerCase();
      if (seen.has(key) || path.length > 200 ||
          !/^[\x20-\x7e]+$/.test(path) || /[\\:<>"|?*]/.test(leaf) || /[ .]$/.test(leaf) ||
          /^(con|prn|aux|nul|com[1-9]|lpt[1-9])(\.|$)/i.test(leaf)) {
        throw new Error('Native payload contains an ambiguous or unsupported filename.');
      }
      seen.add(key);
      const absolute = join(root, path);
      const stat = await lstat(absolute);
      if (stat.isSymbolicLink()) throw new Error('Native payload contains an indirect member.');
      if (stat.isDirectory()) {
        directories.push(path);
        pending.push(path);
      } else if (stat.isFile()) {
        const hash = createHash('sha256');
        let size = 0;
        for await (const bytes of createReadStream(absolute)) {
          size += bytes.length;
          hash.update(bytes);
        }
        if (stat.size !== size) throw new Error('Native payload changed during receipt generation.');
        files.push({ path, size, sha256: hash.digest('hex') });
      } else {
        throw new Error('Native payload contains a non-regular file.');
      }
    }
  }
  const names = new Set(files.map(entry => entry.path));
  if (required.some(name => !names.has(name)) || seen.has('resources/app.asar')) {
    throw new Error('Native payload is missing its fixed layout or contains Electron.');
  }
  directories.sort(compare);
  files.sort((a, b) => compare(a.path, b.path));
  return { schemaVersion: 1, directories, files };
}

try {
  if (process.argv.length !== 4) throw new Error('Usage: node write-windows-native-inventory.mjs <payload> <new-output>');
  const raw = Buffer.from(`${JSON.stringify(await inventory(resolve(process.argv[2])))}\n`);
  if (raw.length > 8 * 1024 * 1024) throw new Error('Native payload receipt exceeds its runtime bound.');
  await writeFile(resolve(process.argv[3]), raw, { flag: 'wx' });
  process.stdout.write(`${createHash('sha256').update(raw).digest('hex')}\n`);
} catch (error) {
  process.stderr.write(`Windows migration receipt: ${error.message}\n`);
  process.exitCode = 1;
}
