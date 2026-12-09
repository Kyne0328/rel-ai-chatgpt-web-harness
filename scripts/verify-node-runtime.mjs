import { targetKey, verifyStagedNode } from './node-runtime-utils.mjs';

const args = new Map(process.argv.slice(2).reduce((all, value, index, values) => {
  if (value.startsWith('--')) all.push([value.slice(2), values[index + 1] ?? true]);
  return all;
}, []));
const platform = args.get('platform') || process.platform;
const arch = args.get('arch') || (process.arch === 'arm64' ? 'arm64' : 'x64');
const path = args.get('path') || `vendor/node-runtime/${platform}/${arch}/${platform === 'win32' ? 'node.exe' : 'node'}`;
targetKey(platform, arch);
const result = verifyStagedNode(path, platform, arch);
console.log(`RELAI_NODE_RUNTIME_VERIFIED platform=${platform} arch=${arch} version=${result.nodeVersion} sha256=${result.archiveSha256}`);
