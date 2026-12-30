import { createHash } from 'node:crypto';
import { existsSync, lstatSync, readFileSync, statSync } from 'node:fs';
import { mkdtemp, readdir, readFile, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { dirname, join, relative, resolve, sep } from 'node:path';
import { spawn } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import {
  darwinNodePtySpawnHelper, linuxTypeScriptLibraries, NATIVE_NODE_CONNECTOR_PUBLISH_MODULES,
  omittedPackageResource, sevenZipRuntimeDirectory, targetKey, trimNativeNodeConnectorPublish, verifyStagedNode
} from './node-runtime-utils.mjs';
import { nativeWindowsStandaloneBearerServer, verifyNativeWindowsLocalMcpBearer } from './packaged-local-mcp-bearer.mjs';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const serviceManifestPath = join(root, 'vendor/node-runtime/service-resources.json');
const serviceManifest = JSON.parse(readFileSync(serviceManifestPath, 'utf8'));

function fail(message) { throw new Error(`[verify-service-resources] ${message}`); }
function sha256(path) { return createHash('sha256').update(readFileSync(path)).digest('hex'); }

function parseArgs() {
  const args = new Map();
  for (let i = 2; i < process.argv.length; i += 1) {
    const value = process.argv[i];
    if (!value.startsWith('--')) fail(`unexpected argument ${value}`);
    args.set(value.slice(2), process.argv[i + 1] ?? true);
    if (process.argv[i + 1] && !process.argv[i + 1].startsWith('--')) i += 1;
  }
  const platform = args.get('platform') || process.platform;
  const arch = args.get('arch') || (process.arch === 'arm64' ? 'arm64' : 'x64');
  targetKey(platform, arch);
  const directory = args.get('root');
  if (!directory || typeof directory !== 'string') fail('use --root <directory>');
  return { platform, arch, directory: resolve(directory), smoke: args.has('smoke') };
}

async function listFiles(directory) {
  const files = [];
  async function walk(current) {
    for (const name of (await readdir(current)).sort()) {
      const path = join(current, name);
      const info = lstatSync(path);
      if (info.isSymbolicLink()) fail(`staged resource contains a symlink: ${path}`);
      if (info.isDirectory()) await walk(path);
      else if (info.isFile()) files.push(relative(directory, path).replaceAll(sep, '/'));
      else fail(`staged resource contains a special file: ${path}`);
    }
  }
  await walk(directory);
  return files;
}

function assertReceipt(receipt, platform, arch) {
  if (receipt.schemaVersion !== 1 || receipt.packageIdentity !== serviceManifest.packageIdentity) fail('resource receipt schema or package identity is invalid');
  if (receipt.platform !== platform || receipt.arch !== arch) fail('resource receipt target does not match requested target');
  if (receipt.serviceEntry !== serviceManifest.serviceEntry) fail('resource receipt service entry differs from the pinned manifest');
  if (receipt.electronImports?.length !== 0) fail('resource receipt reports Electron imports');
}

function nodePtyArtifact(platform, arch) {
  if (platform === 'linux') return 'node_modules/node-pty/build/Release/pty.node';
  const target = platform === 'win32' ? `win32-${arch}` : `darwin-${arch}`;
  return `node_modules/node-pty/prebuilds/${target}/pty.node`;
}

async function verifyMonacoBrowserAssets(receipt) {
  const name = 'monaco-editor';
  const base = 'node_modules/' + name;
  const source = join(root, base);
  const version = JSON.parse(readFileSync(join(source, 'package.json'), 'utf8')).version;
  const lock = JSON.parse(readFileSync(join(root, serviceManifest.dependencyLock), 'utf8'));
  if (!version || lock.packages?.[base]?.version !== version) fail('Monaco does not match the locked runtime package');
  const entries = receipt.files.filter(item => item.path.startsWith(base + '/'));
  if (entries.some(item => omittedPackageResource(item.path, { packageName:name }))) {
    fail('unused Monaco build trees are present in the native package');
  }
  // Preserve the full AMD browser tree, subject only to the common staging
  // omissions for declarations, source maps, tests and CLI shims.
  const found = (await listFiles(join(source, 'min', 'vs'))).filter(file =>
    !/\.(?:map|ts|cts|mts)$|(^|\/)(?:\.?tests?|\.bin)(\/|$)/.test(file));
  if (!found.includes('loader.js') || !found.includes('editor/editor.main.js')) fail('missing locked Monaco browser bundle');
  const assets = found.map(file => 'min/vs/' + file);
  const carried = new Map(entries.map(item => [item.path.slice(base.length + 1), item]));
  if (entries.filter(item => item.path.startsWith(base + '/min/vs/')).length !== assets.length) {
    fail('staged Monaco AMD assets differ from the complete locked browser tree');
  }
  for (const file of ['package.json', 'LICENSE', 'ThirdPartyNotices.txt', ...assets]) {
    if (carried.get(file)?.sha256 !== sha256(join(source, file))) fail('staged Monaco browser data or notices changed');
  }
}

async function verify(directory, platform, arch) {
  if (!existsSync(directory) || !statSync(directory).isDirectory()) fail(`resource root is missing: ${directory}`);
  const receiptPath = join(directory, 'relai-service-runtime.json');
  if (!existsSync(receiptPath)) fail('resource receipt is missing');
  const receipt = JSON.parse(await readFile(receiptPath, 'utf8'));
  assertReceipt(receipt, platform, arch);
  if (sha256(serviceManifestPath) !== receipt.sourceManifestSha256) fail('service-resource manifest changed after staging');
  const lockPath = join(directory, receipt.dependencyLock.path);
  if (!existsSync(lockPath) || sha256(lockPath) !== receipt.dependencyLock.sha256) fail('dependency lock changed or is missing');
  const files = await listFiles(directory);
  const expected = new Set([...receipt.files.map(item => item.path), 'relai-service-runtime.json']);
  if (files.length !== expected.size || files.some(file => !expected.has(file))) fail('staged files differ from the signed receipt');
  for (const item of receipt.files) {
    const path = join(directory, item.path);
    const info = statSync(path);
    if (info.size !== item.bytes || sha256(path) !== item.sha256) fail(`staged resource hash mismatch: ${item.path}`);
    if (item.executable !== Boolean(info.mode & 0o111)) fail(`staged resource executable bit mismatch: ${item.path}`);
  }
  if (platform === 'win32') {
    // A regenerated file receipt cannot put the stock connector mutations
    // back into the installed native NSIS or Portable resource payload.
    for (const file of Object.keys(NATIVE_NODE_CONNECTOR_PUBLISH_MODULES)) {
      const reader = trimNativeNodeConnectorPublish(file, readFileSync(join(root, file), 'utf8'));
      const expected = file === 'src/httpServer.ts' ? nativeWindowsStandaloneBearerServer(reader) : reader;
      if (!files.includes(file) || !readFileSync(join(directory, file)).equals(Buffer.from(expected))) {
        fail('native Windows connector resources differ from the reviewed reader-only modules');
      }
    }
    verifyNativeWindowsLocalMcpBearer(directory, root);
  }
  const nodeExecutable = platform === 'win32' ? `${serviceManifest.nodeExecutable}.exe` : serviceManifest.nodeExecutable;
  const nodePath = join(directory, nodeExecutable);
  const nodeReceipt = verifyStagedNode(nodePath, platform, arch);
  if (receipt.node.path !== nodeExecutable || receipt.node.license !== serviceManifest.nodeLicense ||
      !existsSync(join(directory, serviceManifest.nodeLicense)) || receipt.node.version !== nodeReceipt.nodeVersion || receipt.node.archiveSha256 !== nodeReceipt.archiveSha256) {
    fail('pinned Node receipt does not match the runtime manifest');
  }
  const entry = join(directory, serviceManifest.serviceEntry);
  if (!existsSync(entry)) fail(`service entry is missing: ${serviceManifest.serviceEntry}`);
  const forbidden = serviceManifest.forbiddenResourcePaths;
  if (files.some(file => forbidden.some(path => file === path || file.startsWith(`${path}/`)))) fail('forbidden Electron resource path is present');
  const targetDir = sevenZipRuntimeDirectory(platform);
  const targetBinary = platform === 'win32' ? '7za.exe' : '7za';
  const target7za = `node_modules/7zip-bin/${targetDir}/${arch}/${targetBinary}`;
  if (!files.includes(target7za)) fail(`target 7zip binary is missing: ${target7za}`);
  const platformDirs = ['linux', 'win', 'mac'].filter(name => name !== targetDir);
  if (files.some(file => platformDirs.some(name => file.startsWith(`node_modules/7zip-bin/${name}/`)))) fail('non-target 7zip platform resources are present');
  if (platform === 'linux' && arch === 'x64') {
    // The receipt alone cannot distinguish owner-only execution from 0755.
    if ((statSync(join(directory, target7za)).mode & 0o7777) !== 0o755) fail('Linux 7zip binary must have mode 0755');
    linuxTypeScriptLibraries(join(directory, 'node_modules/@typescript/typescript-linux-x64'));
  }
  await verifyMonacoBrowserAssets(receipt);
  const nativePtyPath = nodePtyArtifact(platform, arch);
  if (!files.includes(nativePtyPath)) fail(`pinned node-pty native artifact is missing: ${nativePtyPath}`);
  const ptyPrebuilds = files.filter(file => file.startsWith('node_modules/node-pty/prebuilds/'));
  if (platform === 'linux' && ptyPrebuilds.length) fail('non-target node-pty prebuilds are present in the Linux closure');
  if (platform !== 'linux') {
    const targetPrefix = nativePtyPath.slice(0, nativePtyPath.lastIndexOf('/') + 1);
    if (ptyPrebuilds.some(file => !file.startsWith(targetPrefix))) fail('non-target node-pty prebuilds are present');
  }
  if (platform === 'darwin') {
    const helper = darwinNodePtySpawnHelper(arch);
    if (!files.includes(helper) || !receipt.files.some(item => item.path === helper && item.executable === true)) {
      fail('pinned macOS node-pty spawn-helper is missing or not executable');
    }
  }
  const nativeDependency = receipt.nativeDependencies?.find(item => item.package === 'node-pty');
  if (!nativeDependency || nativeDependency.path !== nativePtyPath || nativeDependency.bytes !== statSync(join(directory, nativePtyPath)).size ||
      nativeDependency.sha256 !== sha256(join(directory, nativePtyPath))) fail('node-pty native dependency receipt is missing or stale');
  return { receipt, nodePath, entry, files };
}

function waitForLine(child, pattern, timeoutMs) {
  return new Promise((resolvePromise, reject) => {
    let output = '';
    const timer = setTimeout(() => reject(new Error(`timed out waiting for service startup; output=${output}`)), timeoutMs);
    const onData = chunk => {
      output += chunk.toString();
      const match = output.match(pattern);
      if (!match) return;
      clearTimeout(timer);
      resolvePromise({ match, output });
    };
    child.stderr.on('data', onData);
    child.once('error', error => { clearTimeout(timer); reject(error); });
    child.once('exit', code => { if (code !== null && code !== 0) { clearTimeout(timer); reject(new Error(`service exited before startup (${code}); output=${output}`)); } });
  });
}

async function smoke(directory, nodePath, entry) {
  const home = await mkdtemp(join(tmpdir(), 'relai-native-service-home-'));
  const token = 'native-service-smoke-token';
  const child = spawn(nodePath, [entry, '--host', '127.0.0.1', '--port', '0', '--no-profile-write'], {
    cwd: directory,
    env: {
      ...process.env,
      HOME: home,
      TMPDIR: home,
      REL_AI_MCP_TOKEN: token,
      REL_AI_MCP_ISOLATED: '1',
      REL_AI_OTEL_SAMPLE_RATIO: '0',
      REL_AI_MCP_NO_PROFILE_WRITE: '1',
      PATH: '/usr/bin:/bin'
    },
    stdio: ['ignore', 'pipe', 'pipe']
  });
  try {
    const started = await waitForLine(child, /HTTP server listening on http:\/\/127\.0\.0\.1:(\d+)/, 20_000);
    const port = Number(started.match[1]);
    const health = await fetch(`http://127.0.0.1:${port}/health`);
    if (health.status !== 200) fail(`authenticated service health returned ${health.status}`);
    const unauthenticated = await fetch(`http://127.0.0.1:${port}/mcp`, { method: 'POST', headers: { 'content-type': 'application/json' }, body: '{}' });
    if (unauthenticated.status !== 401) fail(`unauthenticated MCP request returned ${unauthenticated.status}`);
    const metadata = {
      jsonrpc: '2.0',
      id: 1,
      method: 'server/discover',
      params: {
        _meta: {
          // These are the wire keys exported by the locked MCP server SDK.
          // Keep the smoke independent of the source tree's module resolver while
          // still exercising the same authenticated protocol envelope.
          'io.modelcontextprotocol/protocolVersion': '2026-07-28',
          'io.modelcontextprotocol/clientInfo': { name: 'relai-native-service-smoke', version: '1.0.0' },
          'io.modelcontextprotocol/clientCapabilities': {}
        }
      }
    };
    const metadataResponse = await fetch(`http://127.0.0.1:${port}/mcp`, {
      method: 'POST',
      headers: {
        'content-type': 'application/json',
        accept: 'application/json, text/event-stream',
        authorization: `Bearer ${token}`,
        'mcp-method': 'server/discover',
        'mcp-protocol-version': '2026-07-28'
      },
      body: JSON.stringify(metadata)
    });
    const metadataBody = await metadataResponse.json();
    if (metadataResponse.status !== 200 || metadataBody.error || !metadataBody.result) {
      fail(`authorized MCP metadata request failed: ${metadataResponse.status} ${JSON.stringify(metadataBody)}`);
    }
    child.kill('SIGTERM');
    const exitCode = await new Promise(resolvePromise => child.once('exit', code => resolvePromise(code)));
    if (exitCode !== 0) fail(`service shutdown returned ${exitCode}`);
    console.log(`RELAI_NODE_SERVICE_AUTH_SMOKE=health:${health.status} unauthenticated-mcp:${unauthenticated.status} metadata:200 shutdown:0`);
  } finally {
    if (!child.killed) child.kill('SIGKILL');
    await rm(home, { recursive: true, force: true });
  }
}

const { platform, arch, directory, smoke: runSmoke } = parseArgs();
const result = await verify(directory, platform, arch);
if (runSmoke) await smoke(directory, result.nodePath, result.entry);
console.log(`RELAI_NODE_SERVICE_RESOURCES_VERIFIED platform=${platform} arch=${arch} files=${result.files.length}`);
