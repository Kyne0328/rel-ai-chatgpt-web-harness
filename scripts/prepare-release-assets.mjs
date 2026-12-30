import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { parseAssetList, parseChecksumManifest, releaseArtifactNames } from './release-artifacts.mjs';
import { verifyPlatformUpdaterArtifacts, verifyReleaseChecksum } from './verify-updater-artifacts.mjs';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');

function prepareReleaseAssets(directory = path.join(root, 'dist')) {
  if (!fs.lstatSync(directory).isDirectory()) throw new Error('Expected an ordinary release staging directory.');
  // The workflow consumes only this fixed publication marker. Withdraw the old
  // decision before assembly, and fail closed even if a later verifier rejects.
  const assetList = path.join(directory, 'release-assets.txt');
  fs.rmSync(assetList, { force: true });
  try {
    const version = JSON.parse(fs.readFileSync(path.join(root, 'package.json'), 'utf8')).version;
    const names = releaseArtifactNames(version);
    for (const name of Object.values(names)) {
      if (name !== names.macMetadata && name !== names.checksums) {
        requireFile(path.join(directory, name), `Required release output ${name}`);
      }
    }
    generateMacUpdaterFeed(directory, version);
    runProducer(directory, version, '--release-manifests');
    return verifyAssembly(directory, version, names, assetList);
  } catch (error) {
    fs.rmSync(assetList, { force: true });
    throw error;
  }
}

function verifyAssembly(directory, version, names, assetList) {
  // Do not let the producer define its own approval policy: require the entire
  // public set, with no private receipts, duplicate names or checksum self-entry.
  const expected = Object.values(names);
  const text = fs.readFileSync(assetList, 'utf8');
  const listed = parseAssetList(text);
  const checksums = path.join(directory, names.checksums);
  const checksumText = fs.readFileSync(checksums, 'utf8');
  const sums = parseChecksumManifest(checksumText);
  if (listed.size !== expected.length || sums.size !== expected.length - 1
      || text !== [...listed].join('\n') + '\n'
      || expected.some(name => !listed.has(name) || (name !== names.checksums && !sums.has(name)))) {
    throw new Error('Release manifests do not match the exact public release roles.');
  }
  // Check the downloaded NSIS feed, installer and differential map, not
  // just the packager's successful result before the bundle was uploaded.
  const windows = verifyPlatformUpdaterArtifacts({ directory, platform: 'win32' });
  verifyReleaseChecksum(directory, sums, names.installer);
  verifyReleaseChecksum(directory, sums, names.blockmap);
  verifyReleaseChecksum(directory, sums, names.metadata);
  const windowsVerification = { referencedArtifacts: windows.referencedArtifacts, listedAssets: [...listed].sort() };
  // Recheck the downloaded AppImage-only pair, not the producer job's result.
  // The separately listed native DEB must never become the updater target.
  const { referencedArtifacts } = verifyPlatformUpdaterArtifacts({ directory, platform: 'linux' });
  verifyReleaseChecksum(directory, sums, names.linuxAppImage);
  verifyReleaseChecksum(directory, sums, names.linuxMetadata);
  const linuxVerification = { referencedArtifacts, listedAssets: [...listed].sort() };
  // A valid digest for one listed DMG does not establish a dual-architecture feed.
  const mac = verifyPlatformUpdaterArtifacts({ directory, platform: 'darwin' });
  verifyReleaseChecksum(directory, sums, names.macDmgX64);
  verifyReleaseChecksum(directory, sums, names.macDmgArm64);
  verifyReleaseChecksum(directory, sums, names.macMetadata);
  const macVerification = { referencedArtifacts: mac.referencedArtifacts, listedAssets: [...listed].sort() };
  if (fs.readFileSync(assetList, 'utf8') !== text || fs.readFileSync(checksums, 'utf8') !== checksumText) {
    throw new Error('Release manifests changed during verification.');
  }
  return {
    version,
    assets: [...listed],
    verification: { windows: windowsVerification, linux: linuxVerification, mac: macVerification }
  };
}

function generateMacUpdaterFeed(directory, version) {
  runProducer(directory, version, '--macos-dmg');
}

function runProducer(directory, version, mode) {
  execFileSync('cargo', [
    '+1.95.0', 'run', '--quiet', '--release', '--locked', '--offline',
    '--manifest-path', 'crates/relai-appimage-feed/Cargo.toml',
    '--', path.resolve(directory), version, mode
  ], { cwd: root, stdio: ['ignore', 'inherit', 'inherit'] });
}

function requireFile(file, label) {
  if (!fs.existsSync(file) || !fs.statSync(file).isFile()) throw new Error(`${label} is missing: ${file}.`);
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try {
    const directoryIndex = process.argv.indexOf('--dir');
    const directory = directoryIndex >= 0 ? path.resolve(root, String(process.argv[directoryIndex + 1] || '')) : path.join(root, 'dist');
    const result = prepareReleaseAssets(directory);
    console.log(`Prepared and verified ${result.assets.length} Windows, Linux, and macOS release assets for ${result.version}.`);
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    process.exitCode = 1;
  }
}

export { prepareReleaseAssets, generateMacUpdaterFeed };
