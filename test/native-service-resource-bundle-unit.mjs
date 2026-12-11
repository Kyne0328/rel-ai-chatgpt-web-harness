import assert from 'node:assert/strict';
import { mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { spawnSync } from 'node:child_process';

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
  console.log('Native service resource extraction and loopback auth smoke passed.');
} finally {
  await rm(destination, { recursive: true, force: true });
}
