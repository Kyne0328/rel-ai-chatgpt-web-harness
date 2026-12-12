import fs from 'node:fs';
import { isDeepStrictEqual } from 'node:util';
import path from 'node:path';
import { parseUpdateInfo, findFile } from 'electron-updater/out/providers/Provider.js';
import { GitHubProvider } from 'electron-updater/out/providers/GitHubProvider.js';

// The Linux client defaults to AppImageUpdater and selects DebUpdater only
// when this exact marker is present. Check both sides of each archive build.
export function verifyLinuxUpdaterConfig({ resources, manifest, deb }) {
  const yaml = path.join(resources, 'app-update.yml');
  const marker = path.join(resources, 'package-type');
  const configStat = fs.lstatSync(yaml, { bigint: true });
  const typeStat = fs.lstatSync(marker, { bigint: true, throwIfNoEntry: false });
  if (!configStat.isFile() || (deb ? !typeStat?.isFile() || fs.readFileSync(marker, 'utf8') !== 'deb' : typeStat)) {
    throw new Error('Wrong Linux package-type or updater configuration file.');
  }
  const config = parseUpdateInfo(fs.readFileSync(yaml, 'utf8'), 'app-update.yml');
  const publish = manifest.build.publish[0];
  const name = manifest.name?.trim();
  if (!name || publish?.provider !== 'github'
      || !isDeepStrictEqual(config, { ...publish, updaterCacheDirName: name.toLowerCase() + '-updater' })) {
    throw new Error('Packaged Linux GitHub updater configuration changed.');
  }
  return [configStat, typeStat].filter(Boolean).map(s => [s.dev, s.ino, s.mtimeNs].join(':')).join('/');
}

// Resolve with the same locked updater as the packaged client. No network executor.
export function resolveLinuxFeed({ directory, resources, version, metadataName, expected, publish }) {
  const config = parseUpdateInfo(fs.readFileSync(path.join(resources, 'app-update.yml'), 'utf8'), 'app-update.yml');
  if (config.provider !== 'github' || config.owner !== publish.owner || config.repo !== publish.repo
      || config.releaseType !== publish.releaseType) {
    throw new Error('Packaged Linux GitHub updater configuration changed.');
  }
  const provider = new GitHubProvider(config, {}, { platform: 'linux' });
  const metadata = provider.channel + '.yml';
  if (metadata !== metadataName) throw new Error('Unexpected Linux updater channel.');
  const info = parseUpdateInfo(fs.readFileSync(path.join(directory, metadata), 'utf8'), metadata);
  if (info.version !== version || info.path !== expected[0] || info.files?.length !== expected.length
      || info.sha512 !== info.files[0].sha512 || new Date(info.releaseDate).toISOString() !== info.releaseDate) {
    throw new Error('Malformed Linux updater feed or legacy fields.');
  }
  const files = provider.resolveFiles({ ...info, tag: version });
  const selected = findFile(files, 'AppImage', ['rpm', 'deb', 'pacman']);
  if (selected !== files[0]) throw new Error('Linux updater did not select the AppImage.');
  if (expected.length === 2 && findFile(files, 'deb', ['AppImage', 'rpm', 'pacman']) !== files[1]) {
    throw new Error('Stock Linux updater did not select its DEB.');
  }
  return { files, selected };
}

// Verify the packaged client config independently of the Rust writer.
export function verifyWindowsUpdaterConfig({ resources, manifest }) {
  const config = parseUpdateInfo(fs.readFileSync(path.join(resources, 'app-update.yml'), 'utf8'), 'app-update.yml');
  const publish = Array.isArray(manifest.build.publish) ? manifest.build.publish[0] : manifest.build.publish;
  const name = manifest.name?.trim();
  if (!name || publish?.provider !== 'github'
      || !isDeepStrictEqual(config, { ...publish, updaterCacheDirName: name.toLowerCase() + '-updater' })) {
    throw new Error('Packaged Windows GitHub updater configuration changed.');
  }
  return config;
}

// Select the actual per-user NSIS package (never the portable executable)
// and resolve the sidecar exactly as the installed client will.
export async function resolveWindowsFeed({ directory, resources, version, names, manifest }) {
  const config = verifyWindowsUpdaterConfig({ resources, manifest });
  const provider = new GitHubProvider(config, {}, { platform: 'win32' });
  if (provider.channel + '.yml' !== names.metadata) throw new Error('Unexpected Windows updater channel.');
  const info = parseUpdateInfo(fs.readFileSync(path.join(directory, names.metadata), 'utf8'), names.metadata);
  if (info.version !== version || info.path !== names.installer || info.files?.length !== 1
      || info.sha512 !== info.files[0].sha512 || new Date(info.releaseDate).toISOString() !== info.releaseDate) {
    throw new Error('Malformed Windows update feed or legacy fields.');
  }
  const files = provider.resolveFiles({ ...info, tag: version });
  const selected = findFile(files, 'exe');
  const base = 'https://github.com/' + config.owner + '/' + config.repo + '/releases/download/' + version + '/';
  if (selected !== files[0] || selected.url.href !== base + names.installer
      || selected.info.url !== names.installer || selected.info.blockMapSize != null
      || selected.packageInfo != null || info.isAdminRightsRequired === true) {
    throw new Error('The Windows updater did not select the ordinary full per-user NSIS installer.');
  }
  const [, sidecar] = await provider.getBlockMapFiles(selected.url, version, version);
  if (sidecar.href !== base + names.blockmap) throw new Error('Unexpected Windows updater block map URL.');
  // Use the same BLAKE2b-144 implementation pinned by app-builder-lib.
  const { blake2b } = await import('@noble/hashes/blake2.js');
  return {
    info: selected.info,
    blockChecksum: (chunk) => Buffer.from(blake2b(chunk, { dkLen: 18 })).toString('base64')
  };
}
