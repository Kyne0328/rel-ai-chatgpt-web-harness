import { execFileSync } from 'node:child_process';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');

// No Node YAML writer or fallback: a missing toolchain, manifest mismatch
// or occupied slot fails before the app can be packaged.
function stageConfig({ appDirectory, targetDirectory, version }, mode) {
  execFileSync('cargo', [
    '+1.95.0', 'run', '--release', '--locked', '--offline',
    '--manifest-path', path.join(root, 'crates', 'relai-appimage-feed', 'Cargo.toml'),
    '--target-dir', targetDirectory,
    '--', appDirectory, version, mode, path.join(root, 'electron', 'package.json')
  ], { cwd: root, windowsHide: true, stdio: 'inherit' });
  return path.join(appDirectory, 'resources', 'app-update.yml');
}

export function stageWindowsUpdaterConfig(options) {
  return stageConfig(options, '--windows-config');
}

export async function stageLinuxUpdaterConfig(options) {
  const { verifyLinuxUpdaterConfig } = await import('../electron/scripts/resolve-updater-feed.js');
  const resources = path.join(options.appDirectory, 'resources');
  const { manifest, deb = false } = options;
  stageConfig(options, deb ? '--linux-deb-config' : '--linux-config');
  const verify = () => verifyLinuxUpdaterConfig({ resources, manifest, deb });
  const original = verify();
  return () => {
    if (verify() !== original) throw new Error('Linux packager replaced the staged updater identity.');
  };
}
