const WORKSPACE_PACKAGE_FILES = Object.freeze([
  'src/contracts/package.json',
  'src/core/package.json',
  'src/repository/intelligence/package.json',
  'src/ui/package.json'
]);

const NATIVE_DESKTOP_FILES = Object.freeze([
  'crates/relai-desktop/tauri.conf.json', 'crates/relai-desktop/Cargo.toml', 'crates/relai-desktop/Cargo.lock'
]);

// Preserve every other byte, including the private MCP/dependency versions.
function desktopVersionSurface(file, text) {
  if (!NATIVE_DESKTOP_FILES.includes(file)) throw new Error('Unrecognized native desktop release surface.');
  let block = text, pattern = /^( {2}"version": ")([^"\r\n]+)",\r?$/gm;
  if (!file.endsWith('.json')) {
    const header = file.endsWith('.lock') ? /^\[\[package\]\]\r?$/m : /^\[package\]\r?$/m;
    const blocks = text.split(/(?=^\[)/m).filter(part => header.test(part) && /^name = "relai-desktop"\r?$/m.test(part));
    block = blocks.length === 1 && !/^(source|checksum) = /m.test(blocks[0]) ? blocks[0] : '';
    pattern = /^(version = ")([^"\r\n]+)"\r?$/gm;
  }
  const matches = [...block.matchAll(pattern)];
  if (matches.length !== 1 || (file.endsWith('.json') && JSON.parse(text).version !== matches[0][2])) {
    throw new Error(file + ': expected one local desktop product version.');
  }
  const match = matches[0], value = match[2];
  const start = text.indexOf(block) + match.index + match[1].length;
  return { value, withVersion: next => text.slice(0, start) + next + text.slice(start + value.length) };
}

const VERSION_JSON_FILES = Object.freeze([
  'package.json',
  'package-lock.json',
  ...WORKSPACE_PACKAGE_FILES,
  'electron/package.json',
  'electron/package-lock.json'
]);

const RELEASE_CHANGE_FILES = Object.freeze([
  ...VERSION_JSON_FILES,
  ...NATIVE_DESKTOP_FILES,
  'release-manifest.json',
  'CHANGELOG.md',
  'electron/renderer/splash.html'
]);

function isReleaseChangeFile(relativePath) {
  return RELEASE_CHANGE_FILES.includes(String(relativePath || '').replaceAll('\\', '/'));
}

export { NATIVE_DESKTOP_FILES, desktopVersionSurface, RELEASE_CHANGE_FILES, VERSION_JSON_FILES, WORKSPACE_PACKAGE_FILES, isReleaseChangeFile };
