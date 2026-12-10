import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { platformReleaseArtifactNames, releaseArtifactNames } from '../scripts/release-artifacts.mjs';

const version = '9.8.7';
const expected = {
  installer: 'Rel.AI-MCP-Setup-9.8.7.exe',
  portable: 'Rel.AI-MCP-Portable-9.8.7.exe',
  blockmap: 'Rel.AI-MCP-Setup-9.8.7.exe.blockmap',
  metadata: 'latest.yml',
  linuxAppImage: 'Rel.AI-MCP-9.8.7-linux-x64.AppImage',
  linuxDeb: 'Rel.AI-MCP-9.8.7-linux-x64.deb',
  linuxMetadata: 'latest-linux.yml',
  macMetadata: 'latest-mac.yml',
  macDmgX64: 'Rel.AI-MCP-9.8.7-mac-x64.dmg',
  macDmgArm64: 'Rel.AI-MCP-9.8.7-mac-arm64.dmg',
  checksums: 'SHA256SUMS.txt',
  sbom: 'sbom.cdx.json'
};

assert.deepEqual(releaseArtifactNames(version), expected,
  'the normal resolver must preserve the historical public artifact names');
assert.deepEqual(platformReleaseArtifactNames(version, 'win32'), [
  expected.installer, expected.portable, expected.blockmap, expected.metadata, expected.sbom
]);
assert.deepEqual(platformReleaseArtifactNames(version, 'linux', 'x64'), [
  expected.linuxAppImage, expected.linuxDeb, expected.linuxMetadata
]);
assert.deepEqual(platformReleaseArtifactNames(version, 'darwin', 'x64'), [expected.macDmgX64]);
assert.deepEqual(platformReleaseArtifactNames(version, 'darwin', 'arm64'), [expected.macDmgArm64]);

const legacyPackage = {
  build: {
    nsis: { artifactName: 'Setup-${version}.${ext}' },
    portable: { artifactName: 'Portable-${version}.${ext}' },
    appImage: { artifactName: 'Linux-${version}.${ext}' },
    deb: { artifactName: 'Debian-${version}.${ext}' },
    dmg: { artifactName: 'Mac-${version}-${arch}.${ext}' }
  }
};
const legacyNames = releaseArtifactNames(version, { electronPackage: legacyPackage });
assert.equal(legacyNames.installer, 'Setup-9.8.7.exe');
assert.equal(legacyNames.portable, 'Portable-9.8.7.exe');
assert.equal(legacyNames.linuxAppImage, 'Linux-9.8.7.AppImage');
assert.equal(legacyNames.linuxDeb, 'Debian-9.8.7.deb');
assert.equal(legacyNames.macDmgArm64, 'Mac-9.8.7-arm64.dmg');
assert.deepEqual(platformReleaseArtifactNames(version, 'linux', 'x64', { electronPackage: legacyPackage }), [
  legacyNames.linuxAppImage, legacyNames.linuxDeb, legacyNames.linuxMetadata
]);

// Import the resolver from a directory that has no electron/ tree at all.
// This exercises the default path in a fresh process, rather than relying on
// the parent test process having already loaded anything from the repository.
const resolver = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../scripts/release-artifacts.mjs');
const temporaryRoot = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-release-names-'));
try {
  assert.equal(fs.existsSync(path.join(temporaryRoot, 'electron')), false);
  fs.writeFileSync(path.join(temporaryRoot, 'package.json'), '{"version":"1.0.0"}\n');
  const child = spawnSync(process.execPath, [
    '--input-type=module',
    '-e',
    `import { releaseArtifactNames } from ${JSON.stringify(pathToFileURL(resolver).href)}; process.stdout.write(JSON.stringify(releaseArtifactNames(${JSON.stringify(version)})));`
  ], {
    cwd: temporaryRoot,
    env: { ...process.env, REL_AI_RELEASE_ROOT: temporaryRoot },
    encoding: 'utf8'
  });
  assert.equal(child.status, 0, child.stderr || child.stdout);
  assert.deepEqual(JSON.parse(child.stdout), expected,
    'the default resolver must work without an Electron package directory');

  const cli = spawnSync(process.execPath, [resolver, '--platform', 'linux', '--arch', 'x64', '--version', version], {
    cwd: temporaryRoot,
    env: { ...process.env, REL_AI_RELEASE_ROOT: temporaryRoot },
    encoding: 'utf8'
  });
  assert.equal(cli.status, 0, cli.stderr || cli.stdout);
  assert.deepEqual(cli.stdout.trim().split(/\r?\n/), [
    `dist/${expected.linuxAppImage}`,
    `dist/${expected.linuxDeb}`,
    `dist/${expected.linuxMetadata}`
  ], 'the release-artifact CLI must also resolve names without Electron metadata');
} finally {
  fs.rmSync(temporaryRoot, { recursive: true, force: true });
}

console.log('Release artifact-name parity and Electron-free default-path tests passed.');
