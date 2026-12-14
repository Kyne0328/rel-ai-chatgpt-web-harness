import assert from 'node:assert/strict';
import { mkdtemp, readFile, readdir, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { spawnSync } from 'node:child_process';

import { linuxTypeScriptLibraries } from '../scripts/node-runtime-utils.mjs';

const root = fileURLToPath(new URL('..', import.meta.url));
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
  const verify = spawnSync(process.execPath, [
    join(root, 'scripts/verify-node-service-resources.mjs'),
    '--root', destination,
    '--platform', 'linux',
    '--arch', 'x64',
    '--smoke'
  ], { cwd: root, encoding: 'utf8' });
  assert.equal(verify.status, 0, `${verify.stdout}\n${verify.stderr}`);
  assert.match(verify.stdout, /RELAI_NODE_SERVICE_AUTH_SMOKE=health:200 unauthenticated-mcp:401 metadata:200 shutdown:0/);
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
