import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const read = relativePath => fs.readFileSync(path.join(root, relativePath), 'utf8');
const portableScript = read('scripts/package-native-desktop-windows-portable.ps1');
assert.doesNotMatch(portableScript, /-cjoin/, 'PowerShell must not use the invalid -cjoin operator');
assert.equal(portableScript.includes("-replace '\\', '/'"), false,
  'PowerShell path normalization must not use an invalid single-backslash regex pattern');
assert.match(portableScript, /\.Replace\('\\',\s*'\/'\)/,
  'ZIP entry normalization must use literal backslash replacement');
assert.match(portableScript, /\.Replace\('\/',\s*'\\'\)/,
  'payload path normalization must use literal slash replacement');
assert.equal(portableScript.split('-join').length - 1, 2, 'the archive receipt comparison must use two case-sensitive -join operands');
const portableWorkflow = read('.github/workflows/rust-native-desktop-windows-portable.yml');
const electronPackage = JSON.parse(read('electron/package.json'));

assert.equal(electronPackage.build.portable.artifactName, 'Rel.AI-MCP-Portable-${version}.${ext}',
  'the existing public portable EXE contract must remain unchanged');
assert.match(portableScript, /native-portable-zip/,
  'the native portable artifact must carry an explicit package type');
assert.match(portableScript, /relai-service-runtime\.json/,
  'the native portable artifact must consume the verified service receipt');
assert.match(portableScript, /\$entryRelative\s*=\s*'Rel\.AI MCP\.exe'/,
  'the native portable entry must match the canonical Windows producer path');
assert.doesNotMatch(portableScript, /Rel\. AI MCP\.exe/,
  'the portable recipe must not use the non-canonical spaced product path');
assert.match(portableScript, /electronImports/,
  'portable packaging must reject a receipt that does not prove Electron-free resources');
assert.match(portableScript, /selfContained\s*=\s*\$true/,
  'the native portable manifest must assert self-contained contents');
assert.match(portableScript, /updater\s*=\s*\$false[\s\S]*legacyUpgrade\s*=\s*\$false/,
  'the native portable artifact must not claim updater or in-place upgrade semantics');
assert.match(portableScript, /ZipFile\]::CreateFromDirectory/,
  'the native portable recipe must produce a real ZIP archive');
assert.match(portableScript, /Native-Portable-\$Version\.zip/,
  'the native portable recipe must fail closed on a non-distinct archive name');
assert.match(portableScript, /Rel\.AI-MCP-Portable-\$\{version\}\.exe/,
  'the native recipe must document the preserved public Electron portable EXE name');
assert.doesNotMatch(portableScript, /electron:dist|electron-builder|parseLatestMetadata|releaseArtifactNames/i,
  'the native portable recipe must not invoke Electron packaging or fabricate updater metadata');
assert.doesNotMatch(portableScript, /Invoke-Installer|Start-Process|InstalledUpgrade|\/S\b/i,
  'the native portable recipe must not invoke installers or legacy uninstallers');
assert.match(portableWorkflow, /name:\s+Rust native desktop Windows portable ZIP/);
assert.match(portableWorkflow, /verify-installed-native-desktop-windows\.ps1\s+-Mode Package\s+-ReleaseInput/,
  'portable packaging must start from the existing verified native ReleaseInput payload');
assert.match(portableWorkflow, /package-native-desktop-windows-portable\.ps1\s+-Mode Package/);
assert.match(portableWorkflow, /package-native-desktop-windows-portable\.ps1\s+-Mode Verify/);
assert.match(portableWorkflow, /Rel\.AI-MCP-Native-Portable-\$version\.zip/,
  'the native ZIP must use a distinct artifact name');
assert.match(portableWorkflow, /actions\/upload-artifact/);
assert.doesNotMatch(portableWorkflow, /electron:dist|electron-builder|latest\.yml|\.blockmap/i,
  'the native portable workflow must not touch the Electron feed');
assert.match(portableWorkflow, /Rel\.AI-MCP-Portable-\$version\.exe/,
  'the workflow must assert the public Electron portable EXE is not replaced');

console.log('Native Windows portable artifact boundary tests passed.');
