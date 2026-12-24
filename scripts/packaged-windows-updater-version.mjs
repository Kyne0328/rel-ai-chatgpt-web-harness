import { createHash } from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { extractFile, statFile } from '@electron/asar';
import { buildWindowsUpdaterVersionWasm, verifyWindowsUpdaterVersionWasm,
  WINDOWS_UPDATER_VERSION_WASM_PATH } from './build-work-history-wasm.mjs';

export const WINDOWS_UPDATER_VERSION_ASAR_DIRECTORY = 'build/relai-windows-updater-version';
const OWNER = 'src/bridge/windowsUpdaterVersion.js';
const LOADER = 'src/bridge/packagedProjection.js';
const UNSEALED = 'const WINDOWS_UPDATER_VERSION_SHA256 = null;';
export const WINDOWS_UPDATER_VERSION_ASAR_FILES = [OWNER, LOADER, WINDOWS_UPDATER_VERSION_WASM_PATH]
  .map(entry => WINDOWS_UPDATER_VERSION_ASAR_DIRECTORY + '/' + entry);

function sealedOwner(root, digest) {
  const source = fs.readFileSync(path.join(root, OWNER), 'utf8');
  if (!/^[a-f0-9]{64}$/.test(digest) || source.split(UNSEALED).length !== 2) {
    throw new Error('Expected the unsealed Windows updater version declaration.');
  }
  return Buffer.from(source.replace(UNSEALED, `const WINDOWS_UPDATER_VERSION_SHA256 = '${digest}';`));
}

export function withStagedWindowsUpdaterVersion(rootDir, build) {
  const root = fs.realpathSync(rootDir);
  const stage = path.join(root, 'electron', WINDOWS_UPDATER_VERSION_ASAR_DIRECTORY);
  if (fs.realpathSync(path.dirname(stage)) !== path.dirname(stage)) {
    throw new Error('The Windows ASAR updater staging directory is not ordinary.');
  }
  // Never remove or overwrite a pre-existing directory. This private generated
  // tree exists only while the normal Electron builder seals its ASAR.
  fs.mkdirSync(stage, { mode:0o700 });
  try {
    const artifact = buildWindowsUpdaterVersionWasm({ rootDir:root, outputRoot:stage });
    fs.mkdirSync(path.join(stage, path.posix.dirname(OWNER)), { recursive:true });
    fs.copyFileSync(path.join(root, LOADER), path.join(stage, LOADER), fs.constants.COPYFILE_EXCL);
    fs.writeFileSync(path.join(stage, OWNER), sealedOwner(root, artifact.sha256), { flag:'wx' });
    build(artifact);
  } finally {
    fs.rmSync(stage, { recursive:true });
  }
}

export function verifyPackagedWindowsUpdaterVersion(archive, root) {
  const extract = entry => {
    // The manifest uses portable names; ASAR traverses with the host separator.
    const member = path.normalize(entry);
    const stat = statFile(archive, member, false);
    if (stat.unpacked || stat.link || typeof stat.offset !== 'string' || stat.integrity?.algorithm !== 'SHA256') {
      throw new Error('The updater version owner must stay inside the integrity-protected Windows ASAR.');
    }
    const bytes = extractFile(archive, member, false);
    if (bytes.length !== stat.size || createHash('sha256').update(bytes).digest('hex') !== stat.integrity.hash) {
      throw new Error('Windows ASAR updater version entry failed its content integrity check.');
    }
    return bytes;
  };
  const [owner, loader, wasm] = WINDOWS_UPDATER_VERSION_ASAR_FILES;
  const artifact = verifyWindowsUpdaterVersionWasm(extract(wasm));
  if (!extract(owner).equals(sealedOwner(root, artifact.sha256))
      || !extract(loader).equals(fs.readFileSync(path.join(root, LOADER)))) {
    throw new Error('The installed Windows ASAR updater owner differs from its verified Rust module.');
  }
  return artifact;
}
