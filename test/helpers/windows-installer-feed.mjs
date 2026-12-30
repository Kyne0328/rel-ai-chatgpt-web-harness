import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { gzipSync } from 'node:zlib';

// Inert PE-shaped input; use the locked release producer, not a second
// metadata writer. The independent BLAKE2b-144 vectors cover each half
// in order (Python hashlib.blake2b(chunk, digest_size=18)).
export function writeWindowsInstallerFeed(directory, version, names) {
  const setup = Buffer.alloc(512);
  setup.write('MZ');
  setup.writeUInt32LE(128, 60);
  setup.write('PE', 128);
  setup.writeUInt16LE(0x014c, 132);
  const checksums = ['79ok1blxNLJ9/O3t7gTbdM1q', 'PUK64DB2SkyhDe7Lk0YO28CS'];
  const sidecar = path.join(directory, names.blockmap);
  const writeMap = (overrides = {}) => fs.writeFileSync(sidecar, gzipSync(JSON.stringify({ version: '2', files: [
    { name: 'file', offset: 0, sizes: [256, 256], checksums, ...overrides }
  ] })));
  fs.writeFileSync(path.join(directory, names.installer), setup);
  writeMap();
  execFileSync('cargo', [
    '+1.95.0', 'run', '--quiet', '--release', '--locked', '--offline',
    '--manifest-path', fileURLToPath(new URL('../../crates/relai-appimage-feed/Cargo.toml', import.meta.url)),
    '--', directory, version, '--windows-nsis'
  ]);
  return { writeMap, checksums, feed: fs.readFileSync(path.join(directory, names.metadata), 'utf8') };
}
