import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import crypto from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { deflateRawSync } from 'node:zlib';
import { writeWindowsInstallerFeed } from './helpers/windows-installer-feed.mjs';
import { generateMacUpdaterFeed } from '../scripts/prepare-release-assets.mjs';
import { releaseArtifactNames } from '../scripts/release-artifacts.mjs';
import { verifyPlatformUpdaterArtifacts, verifyUpdaterArtifacts } from '../scripts/verify-updater-artifacts.mjs';

import {
  CHECKSUM_ASSET_NAME,
  LATEST_MAC_URL,
  RELEASES_FEED_URL,
  checksumFor,
  createMacManualUpdater,
  parseRelease
} from '../electron/macos-manual-updater.js';

const roots = [];

function tempRoot() {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-macos-updater-'));
  roots.push(root);
  return root;
}

function releaseFixture(version, arch, bytes, overrides = {}) {
  const assetName = `Rel.AI-MCP-${version}-mac-${arch}.dmg`;
  const assetUrl = `https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/releases/download/${version}/${assetName}`;
  const checksumUrl = `https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/releases/download/${version}/${CHECKSUM_ASSET_NAME}`;
  return {
    assetName,
    assetUrl,
    checksumUrl,
    payload: {
      tag_name: version,
      draft: false,
      prerelease: false,
      published_at: '2026-08-29T00:00:00.000Z',
      body: 'macOS update notes',
      assets: [
        { name: assetName, browser_download_url: assetUrl, size: bytes.length },
        { name: CHECKSUM_ASSET_NAME, browser_download_url: checksumUrl, size: 200 }
      ],
      ...overrides
    }
  };
}

function dualArchFeed(version, intel, arm) {
  const directory = tempRoot();
  const names = releaseArtifactNames(version);
  fs.writeFileSync(path.join(directory, names.macDmgX64), intel);
  fs.writeFileSync(path.join(directory, names.macDmgArm64), arm);
  generateMacUpdaterFeed(directory, version);
  assert.deepEqual(fs.readdirSync(directory).sort(), [names.macDmgX64, names.macDmgArm64, names.macMetadata].sort());
  return fs.readFileSync(path.join(directory, names.macMetadata), 'utf8');
}

// Use the ordinary combined-release command on inert files, not a second writer.
function checkReleaseAssembly() {
  const directory = tempRoot();
  const { version } = JSON.parse(fs.readFileSync(new URL('../package.json', import.meta.url), 'utf8'));
  const names = releaseArtifactNames(version);
  const file = name => path.join(directory, name);
  const sha512 = name => crypto.createHash('sha512').update(fs.readFileSync(file(name))).digest('base64');
  for (const name of Object.values(names)) {
    if (![names.macMetadata, names.checksums, names.linuxMetadata, names.linuxAppImage,
      names.metadata, names.installer, names.blockmap].includes(name)) {
      fs.writeFileSync(file(name), 'fixture: ' + name);
    }
  }
  // Windows and Linux arrive already assembled; the Mac writer may not touch either.
  const { feed: windows, writeMap, checksums: chunks } = writeWindowsInstallerFeed(directory, version, names);
  // Build an inert x64 Type 2 fixture and use the real Linux feed producer.
  const body = Buffer.alloc(256);
  body.write('\x7fELF\x02\x01\x01\x00AI\x02');
  body.writeUInt16LE(62, 18);
  const map = deflateRawSync(JSON.stringify({ version: '2', files: [
    // Independent hashlib.blake2b(body, digest_size=18) vector.
    { name: 'file', offset: 0, sizes: [body.length], checksums: ['fFLZWWMRPgWSznx2IAIMTjoD'] }
  ] }));
  const trailer = Buffer.alloc(4);
  trailer.writeUInt32BE(map.length);
  const image = Buffer.concat([body, map, trailer]);
  fs.writeFileSync(file(names.linuxAppImage), image);
  execFileSync('cargo', [
    '+1.95.0', 'run', '--quiet', '--release', '--locked', '--offline',
    '--manifest-path', fileURLToPath(new URL('../crates/relai-appimage-feed/Cargo.toml', import.meta.url)),
    '--', directory, version
  ]);
  const linux = fs.readFileSync(file(names.linuxMetadata), 'utf8');
  const foreign = [names.metadata, names.linuxMetadata].map(sha512);
  const privateNames = [names.linuxDeb + '.cdx.json', ...[names.macDmgX64, names.macDmgArm64].map(name => name.replace(/\.dmg$/, '.sbom.cdx.json'))];
  for (const name of privateNames) fs.writeFileSync(file(name), 'private receipt');
  const assemble = (env = process.env) => execFileSync(process.execPath, [
    fileURLToPath(new URL('../scripts/prepare-release-assets.mjs', import.meta.url)), '--dir', directory
  ], { env, encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'] });
  const output = assemble();
  assert.match(output, /RELAI_MACOS_UPDATER_FEED=rust version=\S+ arches=x64,arm64/);
  assert.ok(output.includes('RELAI_RELEASE_MANIFESTS=rust version=' + version));
  const uploads = [
    names.installer, names.portable, names.blockmap, names.metadata,
    names.linuxAppImage, names.linuxDeb, names.linuxMetadata,
    names.macDmgX64, names.macDmgArm64, names.sbom, names.macMetadata
  ];
  const marker = file('release-assets.txt');
  const checksums = file(names.checksums);
  const list = [...uploads, names.checksums, ''].join('\n');
  const sums = uploads.slice().sort().map(name =>
    crypto.createHash('sha256').update(fs.readFileSync(file(name))).digest('hex') + '  ' + name + '\n'
  ).join('');
  assert.equal(fs.readFileSync(marker, 'utf8'), list);
  assert.equal(fs.readFileSync(checksums, 'utf8'), sums);
  for (const name of privateNames) assert.equal(fs.readFileSync(file(name), 'utf8'), 'private receipt');
  const emitted = fs.readFileSync(checksums, 'utf8');
  for (const name of [names.macDmgX64, names.macDmgArm64]) {
    assert.equal(checksumFor(emitted, name), crypto.createHash('sha256').update(fs.readFileSync(file(name))).digest('hex'));
  }
  const intel = names.macDmgX64;
  const arm = names.macDmgArm64;
  const expected = [
    'version: ' + version, 'files:',
    '  - url: ' + intel, '    sha512: ' + sha512(intel), '    size: ' + fs.statSync(file(intel)).size,
    '  - url: ' + arm, '    sha512: ' + sha512(arm), '    size: ' + fs.statSync(file(arm)).size,
    'path: ' + intel, 'sha512: ' + sha512(intel), ''
  ].join('\n');
  const feed = file(names.macMetadata);
  assert.equal(fs.readFileSync(feed, 'utf8'), expected);
  const preflight = () => verifyPlatformUpdaterArtifacts({ directory, platform: 'darwin' });
  assert.deepEqual(preflight().referencedArtifacts, [intel, arm]);
  // The producer writes this feed during assembly. Exercise its independent
  // read-only preflight on the bytes that could change before publication.
  const entries = expected.split('\n');
  const x64Entry = entries.slice(2, 5).join('\n') + '\n';
  const armEntry = entries.slice(5, 8).join('\n') + '\n';
  for (const invalid of [
    expected.replace('\nsha512: ', '\nsha512: changed'),
    expected.replace('    size: ', '    size: 9'),
    expected.replace(armEntry, ''),
    expected.replace(armEntry, x64Entry),
    expected.replace(x64Entry + armEntry, armEntry + x64Entry),
    expected.replace('url: ', 'url: nested/'),
    expected.replace('path: ' + intel + '\nsha512: ' + sha512(intel), 'path: ' + arm + '\nsha512: ' + sha512(arm)),
    expected + 'extra: true\n',
    'version: ' + version + '\npath: ' + names.linuxDeb + '\nsha512: ' + sha512(names.linuxDeb) + '\n'
  ]) {
    assert.notEqual(invalid, expected);
    fs.writeFileSync(feed, invalid);
    assert.throws(preflight, /macOS feed does not describe the exact DMG pair/);
    assert.equal(fs.readFileSync(feed, 'utf8'), invalid, 'preflight must not repair a bad feed');
  }
  assert.match(assemble(), /Prepared and verified/);
  assert.deepEqual([names.metadata, names.linuxMetadata].map(sha512), foreign);
  const verify = () => verifyUpdaterArtifacts({
    directory, assetList: file('release-assets.txt'), metadata: names.macMetadata, checksums: names.checksums, requireBlockmaps: false
  });
  assert.deepEqual(verify().referencedArtifacts, [intel, arm]);
  const rejected = (failure, run = assemble) => {
    assert.throws(run, failure);
    assert.equal(fs.existsSync(marker), false, 'rejected assembly must withdraw its public upload list');
    assert.throws(verify, /Release asset list is missing/);
  };
  // Simulate each failure with an already successful pair in the same directory.
  rejected(/cargo.*ENOENT/, () => assemble({ PATH: directory }));
  assert.equal(fs.readFileSync(checksums, 'utf8'), sums, 'old checksums alone must never authorize publication');
  assemble();
  fs.renameSync(checksums, file('prior-checksums'));
  fs.mkdirSync(checksums);
  rejected(/expected a regular assembly output/);
  fs.rmdirSync(checksums);
  fs.renameSync(file('prior-checksums'), checksums);
  assemble();
  for (const invalid of [
    windows.replace(sha512(names.installer), sha512(names.portable)),
    windows.replace('\nsha512: ', '\nsha512: changed'),
    windows.replace(/^ +size: .+\n/m, ''),
    windows.replace('url: ', 'url: nested/'),
    windows + 'isAdminRightsRequired: true\n'
  ]) {
    fs.writeFileSync(file(names.metadata), invalid);
    rejected(/Windows feed does not describe the exact artifact/);
    assert.ok(fs.statSync(checksums).isFile(), 'a new checksum manifest alone cannot approve a bad feed');
    fs.writeFileSync(file(names.metadata), windows);
    assemble();
  }
  writeMap({ checksums: chunks.toReversed() });
  rejected(/block map does not describe the final installer/);
  writeMap();
  assemble();
  // Downloads can differ from the producer's preflight. Even a different
  // listed asset with its own correct digest must not be accepted here.
  for (const invalid of [
    linux.replace('\nsha512: ', '\nsha512: changed'),
    linux.replace('    size: ', '    size: 9'),
    linux.replace('    blockMapSize: ', '    blockMapSize: 9'),
    linux.replace(/^ +blockMapSize: .+\n/m, ''),
    linux + 'unexpected: true\n',
    `version: ${version}\npath: ${names.linuxDeb}\nsha512: ${sha512(names.linuxDeb)}\n`
  ]) {
    assert.notEqual(invalid, linux);
    fs.writeFileSync(file(names.linuxMetadata), invalid);
    rejected(/feed does not describe the exact artifact/);
  }
  fs.writeFileSync(file(names.linuxMetadata), linux);
  assemble();
  const changed = Buffer.from(image);
  changed[80] ^= 1;
  // A freshly hashed download and regenerated release checksums cannot
  // authorize a stale differential map. Assembly must withdraw its upload list.
  const originalDigest = sha512(names.linuxAppImage);
  fs.writeFileSync(file(names.linuxAppImage), changed);
  const rehashed = linux.replaceAll(originalDigest, sha512(names.linuxAppImage));
  assert.notEqual(rehashed, linux);
  fs.writeFileSync(file(names.linuxMetadata), rehashed);
  rejected(/AppImage differential block map does not describe the final archive/);
  fs.writeFileSync(file(names.linuxAppImage), image);
  fs.writeFileSync(file(names.linuxMetadata), linux);
  assemble();
  fs.renameSync(file(names.sbom), file('prior-sbom'));
  rejected(/Required release output sbom\.cdx\.json is missing/);
  fs.renameSync(file('prior-sbom'), file(names.sbom));
  if (process.platform !== 'win32') {
    assemble();
    fs.renameSync(file(names.portable), file('prior-portable'));
    fs.symlinkSync(file('prior-portable'), file(names.portable));
    rejected(/--release-manifests/);
    fs.unlinkSync(file(names.portable));
    fs.renameSync(file('prior-portable'), file(names.portable));
  }
  assemble();
  assert.equal(fs.readFileSync(marker, 'utf8'), list);
  assert.equal(fs.readFileSync(checksums, 'utf8'), sums);
  console.log('Combined Rust release manifests verified: exact 12 uploads, 11 SHA-256 entries, no stale publish list.');
  fs.writeFileSync(file(arm), 'changed bytes');
  assert.throws(preflight, /macOS feed does not describe the exact DMG pair/);
  assert.throws(verify, /SHA-512 mismatch/);
  fs.truncateSync(file(arm));
  rejected(/nonempty regular updater artifact/);
  assert.equal(fs.readFileSync(file(names.macMetadata), 'utf8'), expected, 'failed assembly must retain the prior feed');
  if (process.platform !== 'win32') {
    fs.unlinkSync(file(arm));
    fs.symlinkSync(file(intel), file(arm));
    rejected(/--macos-dmg/);
    assert.equal(fs.readFileSync(file(names.macMetadata), 'utf8'), expected);
  }
}

checkReleaseAssembly();

function rangeResponse(bytes, options = {}) {
  const range = String(options?.headers?.Range || '');
  if (!range) return new Response(bytes, { status: 200, headers: { 'content-length': String(bytes.length) } });
  const match = range.match(/^bytes=(\d+)-$/);
  assert.ok(match, `unexpected range request: ${range}`);
  const offset = Number(match[1]);
  const remaining = bytes.subarray(offset);
  return new Response(remaining, {
    status: 206,
    headers: {
      'content-length': String(remaining.length),
      'content-range': `bytes ${offset}-${bytes.length - 1}/${bytes.length}`
    }
  });
}

const root = tempRoot();
const version = '0.28.0';
const bytes = Buffer.from('verified fake dmg bytes');
const fixture = releaseFixture(version, 'x64', bytes);
const armBytes = Buffer.from('verified Apple Silicon fixture');
const stableMetadata = dualArchFeed(version, bytes, armBytes);
const digest = crypto.createHash('sha256').update(bytes).digest('hex');
const checksumBody = `${digest}  ${fixture.assetName}\n`;
const fetchCalls = [];
let openedPath = '';
const progress = [];

const updater = createMacManualUpdater({
  app: { getPath: name => { assert.equal(name, 'userData'); return root; } },
  arch: 'x64',
  fetchImpl: async (url, options) => {
    fetchCalls.push({ url: String(url), range: String(options?.headers?.Range || '') });
    if (url === LATEST_MAC_URL) return new Response(stableMetadata, { status: 200 });
    if (url === fixture.checksumUrl) return new Response(checksumBody, { status: 200 });
    if (url === fixture.assetUrl) return rangeResponse(bytes, options);
    return new Response('not found', { status: 404 });
  },
  openPath: async file => { openedPath = file; return ''; },
  now: (() => { let value = 1_000; return () => (value += 100); })()
});

const release = await updater.checkForUpdates();
assert.equal(release.version, version);
assert.equal(release.assetName, fixture.assetName);
assert.equal(release.releaseNotes, '', 'stable CDN metadata intentionally avoids the GitHub API release body');

const updateDirectory = path.join(root, 'updates');
fs.mkdirSync(updateDirectory, { recursive: true });
const expectedPath = path.join(updateDirectory, fixture.assetName);
const partialPath = `${expectedPath}.part`;
const partialLength = 7;
fs.writeFileSync(partialPath, bytes.subarray(0, partialLength));

const downloaded = await updater.downloadUpdate({ version, onProgress: value => progress.push(value) });
assert.equal(downloaded.assetName, fixture.assetName);
assert.equal(fs.readFileSync(expectedPath).toString(), bytes.toString());
assert.equal(fs.existsSync(partialPath), false);
assert.ok(progress.length >= 1, 'download must publish progress');
assert.equal(progress.at(-1).percent, 100);
assert.ok(fetchCalls.some(call => call.url === fixture.assetUrl && call.range === `bytes=${partialLength}-`), 'partial DMGs must resume with an HTTP Range request');

await updater.downloadUpdate({ version, onProgress: value => progress.push(value) });
assert.equal(fetchCalls.filter(call => call.url === fixture.assetUrl).length, 1, 'a verified cached DMG must not be downloaded again');

const requestsBeforeOpen = fetchCalls.length;
const opened = await updater.openDownloaded(version);
assert.equal(opened.ok, true);
assert.equal(opened.assetName, fixture.assetName);
assert.equal(openedPath, expectedPath);
assert.equal(fetchCalls.length, requestsBeforeOpen, 'opening a verified cached DMG must work offline');
openedPath = '';
fs.truncateSync(expectedPath, 0);
await assert.rejects(() => updater.openDownloaded(version), /download it again/i);
assert.equal(openedPath, '', 'a damaged cached DMG must not reach the OS opener');
assert.equal(fetchCalls.length, requestsBeforeOpen, 'a damaged cache must not initiate a download on open');
await updater.downloadUpdate({ version });
assert.equal((await updater.openDownloaded(version)).ok, true, 'downloading verified bytes again restores opening');
assert.equal(openedPath, expectedPath);

const armFixture = releaseFixture(version, 'arm64', armBytes);
const armUpdater = createMacManualUpdater({
  app: { getPath: () => root },
  arch: 'arm64',
  fetchImpl: async (url, options) => {
    if (url === LATEST_MAC_URL) return new Response(stableMetadata);
    if (url === armFixture.checksumUrl) return new Response(crypto.createHash('sha256').update(armBytes).digest('hex') + '  ' + armFixture.assetName + '\n');
    assert.equal(url, armFixture.assetUrl);
    return rangeResponse(armBytes, options);
  },
  openPath: async () => ''
});
assert.equal((await armUpdater.checkForUpdates()).assetName, armFixture.assetName);
await armUpdater.downloadUpdate({ version });
assert.deepEqual(fs.readFileSync(path.join(updateDirectory, armFixture.assetName)), armBytes);
assert.equal(parseRelease(armFixture.payload, 'arm64').assetName, armFixture.assetName, 'Apple Silicon must select the arm64 DMG');
assert.equal(checksumFor(checksumBody, fixture.assetName), digest);

const betaRoot = tempRoot();
const betaFixture = releaseFixture('0.29.0-beta.1', 'x64', bytes, { prerelease: true });
const betaMetadataUrl = `https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/releases/download/${betaFixture.payload.tag_name}/latest-mac.yml`;
const betaFeed = `<feed><entry><link rel="alternate" href="https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/releases/tag/${betaFixture.payload.tag_name}" /></entry></feed>`;
const betaMetadata = dualArchFeed(betaFixture.payload.tag_name, bytes, armBytes);
const betaUpdater = createMacManualUpdater({
  app: { getPath: () => betaRoot },
  arch: 'x64',
  fetchImpl: async url => {
    if (url === RELEASES_FEED_URL) return new Response(betaFeed, { status: 200 });
    if (url === betaMetadataUrl) return new Response(betaMetadata, { status: 200 });
    return new Response('not found', { status: 404 });
  },
  openPath: async () => ''
});
assert.equal((await betaUpdater.checkForUpdates({ channel: 'beta' })).version, '0.29.0-beta.1', 'beta channel must accept pre-release candidates');

const badRoot = tempRoot();
const badFixture = releaseFixture('0.28.1', 'x64', bytes);
const badMetadata = dualArchFeed(badFixture.payload.tag_name, bytes, armBytes);
const badUpdater = createMacManualUpdater({
  app: { getPath: () => badRoot },
  arch: 'x64',
  fetchImpl: async (url, options) => {
    if (url === LATEST_MAC_URL) return new Response(badMetadata, { status: 200 });
    if (url === badFixture.checksumUrl) return new Response(`${'0'.repeat(64)}  ${badFixture.assetName}\n`, { status: 200 });
    if (url === badFixture.assetUrl) return rangeResponse(bytes, options);
    return new Response('not found', { status: 404 });
  },
  openPath: async () => ''
});
await badUpdater.checkForUpdates();
await assert.rejects(() => badUpdater.downloadUpdate({ version: '0.28.1' }), /SHA-256 verification/);
assert.equal(fs.existsSync(path.join(badRoot, 'updates', badFixture.assetName)), false, 'checksum failure must not promote the downloaded DMG');

const untrusted = releaseFixture('0.28.2', 'x64', bytes);
untrusted.payload.assets[0].browser_download_url = 'https://example.com/Rel.AI-MCP-0.28.2-mac-x64.dmg';
assert.throws(() => parseRelease(untrusted.payload, 'x64'), /untrusted download URL/i);

for (const candidate of [
  { tag_name: 'v0.28.0-beta.1', assets: [] },
  { tag_name: '0.28.0', draft: true, assets: [] },
  { tag_name: '0.28.0', prerelease: true, assets: [] }
]) {
  assert.throws(() => parseRelease(candidate, 'x64'));
}

for (const item of roots) fs.rmSync(item, { recursive: true, force: true });
console.log('macOS manual updater unit tests passed.');
