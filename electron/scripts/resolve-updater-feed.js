import fs from 'node:fs';
import path from 'node:path';
import { parseUpdateInfo, findFile } from 'electron-updater/out/providers/Provider.js';
import { GitHubProvider } from 'electron-updater/out/providers/GitHubProvider.js';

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
  return { files, selected };
}
