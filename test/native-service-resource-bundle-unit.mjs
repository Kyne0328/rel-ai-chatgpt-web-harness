import assert from 'node:assert/strict';
import { chmod, cp, mkdir, mkdtemp, readFile, readdir, rm, stat, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { spawnSync } from 'node:child_process';

import { linuxTypeScriptLibraries, retireDebianNodePtyWindowsJs } from '../scripts/node-runtime-utils.mjs';
import { verifyNodePtyPackage } from '../scripts/verify-node-pty-runtime.mjs';

const root = fileURLToPath(new URL('..', import.meta.url));
if (process.platform === 'linux') {
  // Keep the installed Linux addon and Unix JS byte-for-byte, then exercise
  // the existing native ABI loader against exactly the trimmed package.
  const fixture = await mkdtemp(join(tmpdir(), 'relai-deb-node-pty-'));
  try {
    const relative = 'node_modules/node-pty';
    const source = join(root, relative);
    const staged = join(fixture, relative);
    const removed = ['lib/windowsTerminal.js', 'lib/windowsPtyAgent.js'];
    const retained = ['package.json', 'LICENSE', 'lib/index.js', 'lib/unixTerminal.js', 'build/Release/pty.node'];
    await mkdir(join(staged, 'build/Release'), { recursive: true });
    await cp(join(source, 'lib'), join(staged, 'lib'), { recursive: true });
    for (const entry of retained.filter(entry => !entry.startsWith('lib/'))) {
      await cp(join(source, entry), join(staged, entry));
    }
    const lock = JSON.parse(await readFile(join(root, 'package-lock.json'), 'utf8'));
    const wrongLock = structuredClone(lock);
    wrongLock.packages[relative].version = '1.1.1';
    await assert.rejects(retireDebianNodePtyWindowsJs(fixture, wrongLock), /Linux node-pty import boundary changed/);
    for (const entry of removed) {
      assert.deepEqual(await readFile(join(staged, entry)), await readFile(join(source, entry)));
    }
    await retireDebianNodePtyWindowsJs(fixture, lock);
    for (const entry of removed) {
      await assert.rejects(readFile(join(staged, entry)), { code: 'ENOENT' });
      assert.ok((await readFile(join(source, entry))).length);
    }
    for (const entry of retained) {
      assert.deepEqual(await readFile(join(staged, entry)), await readFile(join(source, entry)));
    }
    assert.equal(verifyNodePtyPackage(staged).entry, join(staged, 'lib/index.js'));
  } finally {
    await rm(fixture, { recursive: true, force: true });
  }
}
const ownership = spawnSync('python3', ['-B', join(root, 'test/native-deb-read-ownership-unit.py')],
  { cwd: root, encoding: 'utf8' });
assert.equal(ownership.status, 0, `${ownership.stdout}\n${ownership.stderr}`);
const destination = await mkdtemp(join(tmpdir(), 'relai-native-service-bundle-'));
try {
  const stage = spawnSync(process.execPath, [
    join(root, 'scripts/stage-node-service-resources.mjs'),
    '--destination', destination,
    '--platform', 'linux',
    '--arch', 'x64'
  ], { cwd: root, encoding: 'utf8' });
  assert.equal(stage.status, 0, `${stage.stdout}\n${stage.stderr}`);
  // The common stage keeps the original readers. AppImage and the release
  // DEB apply their product-specific omissions only after this step.
  for (const file of ['src/runtimeBuildIdentity.js', 'src/buildProvenance.js', 'src/bridge/windowsUpdaterVersion.js']) {
    assert.deepEqual(await readFile(join(destination, file)), await readFile(join(root, file)));
  }
  for (const name of ['workWriterEpochSchema.json', 'workStateMigrationSchema.json']) {
    const schema = `crates/relai-work/schema/${name}`;
    assert.deepEqual(await readFile(join(destination, schema)), await readFile(join(root, schema)));
    await assert.rejects(readFile(join(destination, 'src', name)), { code: 'ENOENT' });
  }
  const verifyStage = (...extra) => spawnSync(process.execPath, [
    join(root, 'scripts/verify-node-service-resources.mjs'),
    '--root', destination,
    '--platform', 'linux',
    '--arch', 'x64',
    ...extra
  ], { cwd: root, encoding: 'utf8' });
  const verify = verifyStage('--smoke');
  assert.equal(verify.status, 0, `${verify.stdout}\n${verify.stderr}`);
  assert.match(verify.stdout, /RELAI_NODE_SERVICE_AUTH_SMOKE=health:200 unauthenticated-mcp:401 metadata:200 shutdown:0/);
  // The AppImage uses this common stage without the Debian release profile.
  const unpacker = 'node_modules/7zip-bin/linux/x64/7za';
  const helper = join(destination, unpacker);
  assert.deepEqual(await readFile(helper), await readFile(join(root, unpacker)));
  assert.equal((await stat(helper)).mode & 0o7777, 0o755);
  const receipt = JSON.parse(await readFile(join(destination, 'relai-service-runtime.json'), 'utf8'));
  assert.deepEqual(receipt.files.filter(row => row.path === unpacker).map(row => row.executable), [true]);
  // Owner-only execution still matches the Boolean receipt, but would fail
  // for a non-root user on a SquashFS built with -all-root.
  await chmod(helper, 0o744);
  const restricted = verifyStage();
  assert.notEqual(restricted.status, 0);
  assert.match(restricted.stderr, /Linux 7zip binary must have mode 0755/);
  await chmod(helper, 0o755);
  const provider = 'node_modules/@typescript/typescript-linux-x64';
  const staged = join(destination, provider);
  const libraries = linuxTypeScriptLibraries(staged);
  assert.equal(libraries.length, 108);
  assert.deepEqual((await readdir(join(staged, 'lib'))).filter(name => name.endsWith('.ts')).sort(), libraries);
  for (const name of libraries) {
    assert.deepEqual(await readFile(join(staged, 'lib', name)), await readFile(join(root, provider, 'lib', name)));
  }
  await assert.rejects(readFile(join(destination, 'node_modules/typescript/lib/getExePath.d.ts')), { code: 'ENOENT' });
  // A regenerated receipt must not excuse a modified or missing standard library.
  const library = join(staged, 'lib', 'lib.d.ts');
  const bytes = await readFile(library);
  bytes[0] ^= 1;
  await writeFile(library, bytes);
  assert.throws(() => linuxTypeScriptLibraries(staged), /do not match the locked provider/);
  await rm(library);
  assert.throws(() => linuxTypeScriptLibraries(staged), /do not match the locked provider/);
  console.log('Native service resource extraction and loopback auth smoke passed.');
} finally {
  await rm(destination, { recursive: true, force: true });
}
