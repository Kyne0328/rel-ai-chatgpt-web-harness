import { stagePinnedNode, targetKey } from './node-runtime-utils.mjs';
import { mkdir } from 'node:fs/promises';
import { dirname, join } from 'node:path';

const args = new Map(process.argv.slice(2).reduce((all, value, index, values) => {
  if (value.startsWith('--')) all.push([value.slice(2), values[index + 1] ?? true]);
  return all;
}, []));
const platform = args.get('platform') || process.platform;
const arch = args.get('arch') || (process.arch === 'arm64' ? 'arm64' : 'x64');
const destination = args.get('destination') || join('vendor', 'node-runtime', platform, arch, platform === 'win32' ? 'node.exe' : 'node');
targetKey(platform, arch);
await mkdir(dirname(destination), { recursive: true });
const result = await stagePinnedNode(destination, platform, arch);
console.log(`RELAI_NODE_RUNTIME_STAGED platform=${platform} arch=${arch} version=${result.nodeVersion} sha256=${result.archiveSha256}`);
