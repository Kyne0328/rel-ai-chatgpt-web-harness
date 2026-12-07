import { createHash } from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { packPlugin } from './pack-plugin.mjs';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const PACKAGE = 'rel-ai-mcp';
const VARIANT = 'linux-x64';
const VERSION = /^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?$/;

function requireFact(value, message) {
  if (!value) throw new Error(`Linux stdio release: ${message}`);
}

function parseArgs(args) {
  const options = {};
  const keys = new Map([['--destination', 'destination'], ['--native-read-toolchain-bin', 'nativeReadToolchainBin']]);
  for (let i = 0; i < args.length; i += 2) {
    const key = keys.get(args[i]);
    requireFact(key && !Object.hasOwn(options, key) && path.isAbsolute(args[i + 1] ?? ''),
      'use --destination and --native-read-toolchain-bin once, each with an absolute directory');
    options[key] = args[i + 1];
  }
  return options;
}

async function packLinuxStdioRelease({ destination, nativeReadToolchainBin, rootDir = root } = {}) {
  requireFact(process.platform === 'linux' && process.arch === 'x64', 'requires a native Linux x64 host');
  requireFact(typeof nativeReadToolchainBin === 'string' && path.isAbsolute(nativeReadToolchainBin),
    'requires an absolute Rust 1.95.0 toolchain bin directory');
  requireFact(typeof destination === 'string' && path.isAbsolute(destination), 'requires an absolute destination directory');
  const directory = path.resolve(destination);
  requireFact(fs.lstatSync(directory, { throwIfNoEntry: false })?.isDirectory() && fs.realpathSync(directory) === directory,
    'destination must be an existing directory with no symlink components');
  const manifest = JSON.parse(fs.readFileSync(path.join(rootDir, 'package.json'), 'utf8'));
  const { version } = manifest;
  requireFact(manifest.name === PACKAGE && typeof version === 'string' && VERSION.test(version)
    && manifest.bin?.[PACKAGE] === 'bin/rel-ai-mcp.js', 'unexpected npm package identity or default launcher');
  const filename = `${PACKAGE}-${version}-${VARIANT}.tgz`;
  const artifactPath = path.join(directory, filename);
  requireFact(!fs.lstatSync(artifactPath, { throwIfNoEntry: false }), `output already exists: ${filename}`);

  const stage = fs.mkdtempSync(path.join(directory, '.relai-linux-stdio-'));
  try {
    // packPlugin verifies the fixed crate, Rust 1.95.0, the locked/offline
    // build, and the exact helper and manifest entries in the final npm tar.
    const packed = packPlugin({ rootDir, destination: stage, nativeReadToolchainBin });
    const nativeRead = packed.nativeRead;
    const expectedPack = path.join(stage, `${PACKAGE}-${version}.tgz`);
    requireFact(packed.name === PACKAGE && packed.version === version && packed.artifactPath === expectedPack
      && nativeRead?.platform === 'linux' && nativeRead.arch === 'x64' && nativeRead.binary === 'relai-mcp-read'
      && /^[a-f0-9]{64}$/.test(nativeRead.sha256) && Number.isSafeInteger(nativeRead.size) && nativeRead.size > 0,
    'package or required native helper receipt missing or invalid');

    const sha256 = createHash('sha256');
    const sha512 = createHash('sha512');
    let size = 0;
    for await (const chunk of fs.createReadStream(expectedPack)) {
      size += chunk.length;
      sha256.update(chunk);
      sha512.update(chunk);
    }
    requireFact(size > 0 && size === packed.size && packed.integrity === `sha512-${sha512.digest('base64')}`,
      'packaged archive does not match npm size and integrity');
    const receipt = { artifactPath, filename, version, size, sha256: sha256.digest('hex'), nativeRead };
    // Publish only within this caller-owned directory. A hardlink provides
    // atomic no-overwrite even if another packaging job won the name after our check.
    fs.linkSync(expectedPack, artifactPath);
    return receipt;
  } finally {
    fs.rmSync(stage, { recursive: true });
  }
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try {
    console.log(JSON.stringify(await packLinuxStdioRelease(parseArgs(process.argv.slice(2)))));
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    process.exitCode = 1;
  }
}

export { packLinuxStdioRelease };
