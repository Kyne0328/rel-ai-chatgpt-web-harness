import { execFileSync } from 'node:child_process';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');

// Both Windows package modes run the same producer. No Node YAML writer or
// fallback: a missing toolchain, manifest mismatch or occupied slot fails.
export function stageWindowsUpdaterConfig({ appDirectory, targetDirectory, version }) {
  execFileSync('cargo', [
    '+1.95.0', 'run', '--release', '--locked', '--offline',
    '--manifest-path', path.join(root, 'crates', 'relai-appimage-feed', 'Cargo.toml'),
    '--target-dir', targetDirectory,
    '--', appDirectory, version, '--windows-config', path.join(root, 'electron', 'package.json')
  ], { cwd: root, windowsHide: true, stdio: 'inherit' });
  return path.join(appDirectory, 'resources', 'app-update.yml');
}
