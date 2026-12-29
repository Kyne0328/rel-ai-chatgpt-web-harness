import { execFileSync } from 'node:child_process';
import crypto from 'node:crypto';
import { gunzipSync } from 'node:zlib';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  parseAssetList,
  parseChecksumManifest,
  parseLatestMetadata,
  releaseArtifactNames
} from './release-artifacts.mjs';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');

function currentReleaseVersion() {
  return JSON.parse(fs.readFileSync(path.join(root, 'package.json'), 'utf8')).version;
}

function parseArguments(argv) {
  const valueAfter = (name, fallback) => {
    const index = argv.indexOf(name);
    if (index < 0) return fallback;
    const value = argv[index + 1];
    if (!value || value.startsWith('--')) throw new Error(`${name} requires a value.`);
    return value;
  };
  return {
    directory: path.resolve(root, valueAfter('--dir', 'dist')),
    assetList: path.resolve(root, valueAfter('--asset-list', 'dist/release-assets.txt')),
    metadata: valueAfter('--metadata', 'latest.yml'),
    checksums: valueAfter('--checksums', 'SHA256SUMS.txt'),
    requireBlockmaps: !argv.includes('--no-blockmaps'),
    platform: valueAfter('--platform', '')
  };
}

function verifyPlatformUpdaterArtifacts(options) {
  const platform = String(options.platform || '').trim().toLowerCase();
  if (!['win32', 'linux'].includes(platform)) {
    throw new Error('--platform must be win32 or linux.');
  }
  const version = currentReleaseVersion();
  const names = releaseArtifactNames(version);
  if (platform === 'linux') {
    // The ordinary Linux release publishes an AppImage-only feed. Keep the
    // packaged updater's own parser/selection check before promotion as well.
    const receipt = execFileSync('cargo', [
      '+1.95.0', 'run', '--quiet', '--release', '--locked', '--offline',
      '--manifest-path', path.join(root, 'crates', 'relai-appimage-feed', 'Cargo.toml'),
      '--', path.resolve(options.directory), version, '--verify-appimage-feed'
    ], { cwd: root, windowsHide: true, encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'] });
    if (receipt !== `RELAI_LINUX_UPDATER_PREFLIGHT=rust version=${version}\n`) {
      throw new Error('Missing or invalid Rust Linux updater preflight receipt.');
    }
    return { platform, referencedArtifacts: [names.linuxAppImage] };
  }
  const expectedArtifact = names.installer;
  const metadataPath = path.join(options.directory, names.metadata);
  requireFile(metadataPath, 'Updater metadata');
  const references = parseLatestMetadata(fs.readFileSync(metadataPath, 'utf8'), version);
  if (references.length !== 1 || references[0].basename !== expectedArtifact) {
    throw new Error(`Updater metadata must reference only the canonical ${platform} artifact: ${expectedArtifact}.`);
  }
  const reference = references[0];
  const artifactPath = path.join(options.directory, reference.basename);
  requireFile(artifactPath, 'Updater artifact');
  const actualSha512 = hashFile(artifactPath, 'sha512', 'base64');
  if (!constantTimeEqual(actualSha512, reference.sha512)) {
    throw new Error(`SHA-512 mismatch for ${reference.basename}.`);
  }
  requireFile(path.join(options.directory, names.blockmap), 'Updater blockmap');
  return { platform, referencedArtifacts: [reference.basename] };
}

// The Windows client selects a full NSIS installer, then requests the
// adjacent gzip block map. Verify both against the bytes actually promoted.
// No Settings action, update download or installer execution occurs here.
export async function verifyWindowsFeedConsumer({ directory, resources, version, manifest }) {
  const { resolveWindowsFeed } = await import('../electron/scripts/resolve-updater-feed.js');
  const names = releaseArtifactNames(version);
  const { info, blockChecksum } = await resolveWindowsFeed({ directory, resources, version, names, manifest });
  verifyInstallerMap(directory, names, info, blockChecksum);
}

function verifyInstallerMap(directory, names, info, blockChecksum) {
  const file = path.join(directory, names.installer);
  const sidecar = path.join(directory, names.blockmap);
  if (fs.statSync(sidecar).size > 4 * 1024 * 1024 || fs.statSync(file).size !== info.size) {
    throw new Error('Unexpected Windows installer or map length.');
  }
  const map = JSON.parse(gunzipSync(fs.readFileSync(sidecar), { maxOutputLength: 16 * 1024 * 1024 }));
  const part = map.files?.[0];
  if (map.version !== '2' || map.files?.length !== 1 || part?.name !== 'file' || part.offset !== 0
      || !Array.isArray(part.sizes) || !Array.isArray(part.checksums) || part.sizes.length !== part.checksums.length) {
    throw new Error('Invalid Windows differential update map.');
  }
  const sha512 = crypto.createHash('sha512');
  const buffer = Buffer.alloc(1024 * 1024);
  const fd = fs.openSync(file, 'r');
  let offset = 0;
  try {
    for (const [index, length] of part.sizes.entries()) {
      if (!Number.isSafeInteger(length) || length < 1 || length > buffer.length || offset + length > info.size
          || fs.readSync(fd, buffer, 0, length, offset) !== length) {
        throw new Error('Invalid Windows differential update chunk.');
      }
      const chunk = buffer.subarray(0, length);
      if (blockChecksum(chunk) !== part.checksums[index]) {
        throw new Error('Windows differential block map does not describe the final installer.');
      }
      sha512.update(chunk);
      offset += length;
    }
  } finally { fs.closeSync(fd); }
  if (offset !== info.size || !constantTimeEqual(sha512.digest('base64'), info.sha512)) {
    throw new Error('Windows updater installer size or SHA-512 mismatch.');
  }
}

// Use the packaged client's locked parser, GitHub resolver and AppImage selection
// before promotion. No update check, download, install or network executor.
export async function verifyLinuxFeedConsumer({ directory, resources, version, includeDeb, publish }) {
  const { resolveLinuxFeed } = await import('../electron/scripts/resolve-updater-feed.js');
  const names = releaseArtifactNames(version);
  const expected = includeDeb ? [names.linuxAppImage, names.linuxDeb] : [names.linuxAppImage];
  const { files, selected } = resolveLinuxFeed({
    directory, resources, version, metadataName: names.linuxMetadata, expected, publish
  });
  const base = 'https://github.com/' + publish.owner + '/' + publish.repo + '/releases/download/' + version + '/';
  for (const [index, name] of expected.entries()) {
    const file = path.join(directory, name);
    const { info: item, url } = files[index];
    if (item.url !== name || url.href !== base + name || item.size !== fs.statSync(file).size
        || !constantTimeEqual(item.sha512, hashFile(file, 'sha512', 'base64'))) {
      throw new Error('Linux updater target or digest mismatch: ' + name);
    }
  }
  const fd = fs.openSync(path.join(directory, expected[0]), 'r');
  try {
    const length = Buffer.alloc(4);
    if (fs.readSync(fd, length, 0, 4, selected.info.size - 4) !== 4
        || !selected.info.blockMapSize || selected.info.blockMapSize !== length.readUInt32BE()) {
      throw new Error('Linux updater embedded block map length mismatch.');
    }
  } finally { fs.closeSync(fd); }
}

function verifyUpdaterArtifacts(options) {
  requireFile(options.assetList, 'Release asset list');
  const assets = parseAssetList(fs.readFileSync(options.assetList, 'utf8'));
  const metadataPath = path.join(options.directory, options.metadata);
  const checksumPath = path.join(options.directory, options.checksums);
  requireFile(metadataPath, 'Updater metadata');
  requireFile(checksumPath, 'SHA-256 manifest');
  const references = parseLatestMetadata(fs.readFileSync(metadataPath, 'utf8'), currentReleaseVersion());
  const checksums = parseChecksumManifest(fs.readFileSync(checksumPath, 'utf8'));

  for (const reference of references) {
    assertListed(assets, reference.basename, 'Updater artifact');
    const artifactPath = path.join(options.directory, reference.basename);
    requireFile(artifactPath, 'Updater artifact');
    const actualSha512 = hashFile(artifactPath, 'sha512', 'base64');
    if (!constantTimeEqual(actualSha512, reference.sha512)) {
      throw new Error(`SHA-512 mismatch for ${reference.basename}.`);
    }
    if (options.requireBlockmaps !== false) {
      const blockmap = `${reference.basename}.blockmap`;
      assertListed(assets, blockmap, 'Updater blockmap');
      requireFile(path.join(options.directory, blockmap), 'Updater blockmap');
    }
    verifyReleaseChecksum(options.directory, checksums, reference.basename);
  }

  for (const required of [options.metadata, options.checksums]) assertListed(assets, required, 'Release metadata');
  return {
    referencedArtifacts: references.map(reference => reference.basename),
    listedAssets: [...assets].sort()
  };
}

export function verifyReleaseChecksum(directory, checksums, basename) {
  const expected = checksums.get(basename);
  if (!expected) throw new Error(`SHA256SUMS.txt does not include ${basename}.`);
  if (!constantTimeEqual(hashFile(path.join(directory, basename), 'sha256', 'hex'), expected)) {
    throw new Error(`SHA-256 mismatch for ${basename}.`);
  }
}

function assertListed(assets, basename, label) {
  if (!assets.has(basename)) throw new Error(`${label} is not present under its exact basename in the release asset list: ${basename}.`);
}

function requireFile(file, label) {
  if (!fs.existsSync(file) || !fs.statSync(file).isFile()) throw new Error(`${label} is missing: ${file}.`);
}

function hashFile(file, algorithm, encoding) {
  return crypto.createHash(algorithm).update(fs.readFileSync(file)).digest(encoding);
}

function constantTimeEqual(left, right) {
  const leftBuffer = Buffer.from(String(left || '').trim());
  const rightBuffer = Buffer.from(String(right || '').trim());
  return leftBuffer.length === rightBuffer.length && crypto.timingSafeEqual(leftBuffer, rightBuffer);
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try {
    const options = parseArguments(process.argv.slice(2));
    const report = options.platform ? verifyPlatformUpdaterArtifacts(options) : verifyUpdaterArtifacts(options);
    console.log(`Updater artifact contract verified for ${report.referencedArtifacts.join(', ')}.`);
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    process.exitCode = 1;
  }
}

export { parseArguments, verifyPlatformUpdaterArtifacts, verifyUpdaterArtifacts };
