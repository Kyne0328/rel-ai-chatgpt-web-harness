import fs from 'node:fs';
import path from 'node:path';

export const WINDOWS_RUNTIME_BUILD_IDENTITY = 'src/runtimeBuildIdentity.js';
export const WINDOWS_RUNTIME_BUILD_STATUS_HTTP = 'src/httpServer.ts';
export const WINDOWS_RETIRED_BUILD_PROVENANCE = 'src/buildProvenance.js';

function ordinary(file, limit) {
  const stat = fs.lstatSync(file);
  if (!stat.isFile() || stat.nlink !== 1 || stat.size <= 0 || stat.size > limit
      || fs.realpathSync(file) !== file) throw new Error('Invalid packaged runtime build status resource.');
  return fs.readFileSync(file);
}

function replaceOnce(source, original, next) {
  if (source.split(original).length !== 2) throw new Error('Packaged runtime build status source contract changed.');
  return source.replace(original, next);
}

function replaceBlock(source, name, value) {
  const a = `// relai-package: ${name} begin\n`;
  const b = `// relai-package: ${name} end\n`;
  const start = source.indexOf(a), end = source.indexOf(b, start + a.length);
  if (start < 0 || end < 0 || source.indexOf(a, start + 1) !== -1) {
    throw new Error('Packaged runtime build status source contract changed.');
  }
  return source.slice(0, start) + value + source.slice(end + b.length);
}

// The packaged utility and its supported standalone connector take the same
// fixed Rust projection as the desktop Build Status page. Their existing
// ESM startup waits for the one bounded asynchronous read before listening.
// Subsequent status calls are synchronous and never consult the old receipt.
function ownerBytes(sourceRoot, windows) {
  const executable = windows ? 'relai-mcp.exe' : 'relai-mcp';
  const args = windows ? "'--desktop-build-status'" : "'--desktop-window-session', 'build-status'";
  const env = windows ? 'process.env.SystemRoot ? { SystemRoot:process.env.SystemRoot } : {}' : '{}';
  let source = ordinary(path.join(fs.realpathSync(sourceRoot), WINDOWS_RUNTIME_BUILD_IDENTITY), 32 * 1024).toString('utf8');
  source = replaceOnce(source, "import fs from 'node:fs';",
    "import { execFile } from 'node:child_process';\nimport { fileURLToPath } from 'node:url';");
  source = replaceOnce(source,
    "import { normalizeBuildProvenance, readRepositoryBuildState } from './buildProvenance.js';\n", '');
  source = replaceOnce(source, "import { packageMetadata, packageRoot } from './packageMetadata.js';",
    "import { packageMetadata } from './packageMetadata.js';");
  source = replaceBlock(source, 'legacy-build-comparison-setup', '');
  source = replaceBlock(source, 'legacy-build-comparison', '');
  source = replaceBlock(source, 'legacy-build-identity', `async function nativeBuildStatus() {
  try {
    const resources = fileURLToPath(new URL('../', import.meta.url));
    const backend = path.join(resources, 'bin/relai-native/desktop-backend/${executable}');
    const env = ${env};
    const output = await new Promise((resolve, reject) => {
      const child = execFile(backend, [${args}], {
        cwd:resources, env, shell:false, windowsHide:true, timeout:4000, maxBuffer:4096,
        killSignal:'SIGKILL', encoding:'utf8'
      }, (error, stdout, stderr) => {
        if (error || stderr) return reject(error || new Error('Native build status unavailable.'));
        resolve(stdout);
      });
      // The fixed command accepts no input. Child close, not stdin closing,
      // determines whether the sealed output can be projected.
      child.stdin?.on('error', () => {});
      child.stdin?.end();
    });
    const status = JSON.parse(output);
    if (status?.state !== 'recorded' || Object.keys(status).length !== 7
      || status.version !== packageMetadata.version || typeof status.sourceDirty !== 'boolean'
      || typeof status.builtAt !== 'string' || !Number.isFinite(Date.parse(status.builtAt))
      || typeof status.sourceRevision !== 'string' || !/^[a-f0-9]{40,64}$/.test(status.sourceRevision)
      || typeof status.sourceFingerprint !== 'string' || !/^[a-f0-9]{64}$/.test(status.sourceFingerprint)
      || status.buildId !== status.sourceFingerprint.slice(0, 12)) return null;
    return Object.freeze({ schemaVersion:1, builtAt:status.builtAt,
      sourceRevision:status.sourceRevision, sourceFingerprint:status.sourceFingerprint, dirty:status.sourceDirty });
  } catch { return null; }
}

const runtimeBuildIdentity = snapshotBuildIdentity(await nativeBuildStatus(), PROCESS_STARTED_AT);
`);
  source = replaceOnce(source,
    'cachedRepositoryBuildState, compareRuntimeBuildToRepository, createRuntimeBuildIdentityReader, runtimeBuildIdentity',
    'cachedRepositoryBuildState, runtimeBuildIdentity');
  return Buffer.from(source);
}

// HTTP routes load dashboard/Work lazily. Explicitly make the selected
// packaged HTTP module await the same snapshot before either launcher listens.
function httpEntryBytes(sourceRoot) {
  const body = ordinary(path.join(fs.realpathSync(sourceRoot), WINDOWS_RUNTIME_BUILD_STATUS_HTTP), 64 * 1024);
  const source = body.toString('utf8');
  const first = 'import * as http from "node:http";';
  const eol = source.startsWith(first + '\r\n') ? '\r\n' : source.startsWith(first + '\n') ? '\n' : null;
  if (!eol || source.indexOf(first, first.length) !== -1 || source.includes('./runtimeBuildIdentity.js')) {
    throw new Error('Packaged runtime build status source contract changed.');
  }
  // Git may check out this TypeScript entry with CRLF. Match its first
  // terminator for the preload, and leave every original byte intact.
  return Buffer.concat([Buffer.from("import './runtimeBuildIdentity.js';" + eol), body]);
}

function stageRuntimeBuildStatus(stagingRoot, sourceRoot, windows) {
  const root = fs.realpathSync(stagingRoot), source = fs.realpathSync(sourceRoot);
  const owner = path.join(root, WINDOWS_RUNTIME_BUILD_IDENTITY);
  for (const relative of [WINDOWS_RUNTIME_BUILD_IDENTITY, WINDOWS_RUNTIME_BUILD_STATUS_HTTP, WINDOWS_RETIRED_BUILD_PROVENANCE]) {
    if (!ordinary(path.join(root, relative), 64 * 1024).equals(ordinary(path.join(source, relative), 64 * 1024))) {
      throw new Error('Expected the stock runtime build status files before staging.');
    }
  }
  const identity = ownerBytes(source, windows), httpEntry = httpEntryBytes(source);
  fs.writeFileSync(owner, identity);
  fs.writeFileSync(path.join(root, WINDOWS_RUNTIME_BUILD_STATUS_HTTP), httpEntry);
  fs.unlinkSync(path.join(root, WINDOWS_RETIRED_BUILD_PROVENANCE));
}

function verifyRuntimeBuildStatus(stagingRoot, sourceRoot, windows) {
  const root = fs.realpathSync(stagingRoot), identity = ownerBytes(sourceRoot, windows), httpEntry = httpEntryBytes(sourceRoot);
  if (fs.lstatSync(path.join(root, WINDOWS_RETIRED_BUILD_PROVENANCE), { throwIfNoEntry:false })
      || !ordinary(path.join(root, WINDOWS_RUNTIME_BUILD_IDENTITY), 32 * 1024).equals(identity)
      || !ordinary(path.join(root, WINDOWS_RUNTIME_BUILD_STATUS_HTTP), 64 * 1024).equals(httpEntry)) {
    throw new Error('Packaged runtime build status contains a legacy owner or differs from its Rust projection.');
  }
  return { identity, httpEntry };
}

export function stageWindowsRuntimeBuildStatus(stagingRoot, sourceRoot) {
  stageRuntimeBuildStatus(stagingRoot, sourceRoot, true);
}

export function verifyWindowsRuntimeBuildStatus(stagingRoot, sourceRoot) {
  return verifyRuntimeBuildStatus(stagingRoot, sourceRoot, true);
}

export function stageLinuxRuntimeBuildStatus(stagingRoot, sourceRoot) {
  stageRuntimeBuildStatus(stagingRoot, sourceRoot, false);
}

export function verifyLinuxRuntimeBuildStatus(stagingRoot, sourceRoot) {
  return verifyRuntimeBuildStatus(stagingRoot, sourceRoot, false);
}
