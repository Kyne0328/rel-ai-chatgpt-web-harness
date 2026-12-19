// Build only from the exact stock generator in the private package stage.
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import {
  buildPublicToolCatalogWasm, MAX_PUBLIC_TOOL_CATALOG_BYTES, MAX_PUBLIC_TOOL_CATALOG_WASM_BYTES
} from './build-work-history-wasm.mjs';

const OWNER = 'src/tools/publicToolCatalog.js';
const COMPACTOR = 'src/tools/publicSchema.js';

export function stagePublicToolCatalog(stagingRoot, options, { prepareOnly = false } = {}) {
  const root = fs.realpathSync(stagingRoot);
  const old = [OWNER, COMPACTOR].map(relative => {
    const file = path.join(root, relative), stat = fs.lstatSync(file);
    if (!stat.isFile() || stat.nlink !== 1 || file !== fs.realpathSync(file)
      || !fs.readFileSync(file).equals(fs.readFileSync(path.join(options.rootDir, relative)))) {
      throw new Error('The staged public catalog must be the source generator, not an alternate registration.');
    }
    return file;
  });
  const result = spawnSync(process.execPath, ['--input-type=module', '--eval',
    "import { getPublicToolSchemas } from './src/tools/schema.js';"
    + 'process.stdout.write(JSON.stringify(getPublicToolSchemas()));'], {
    cwd:root, env:{LC_ALL:'C'}, timeout:15_000, maxBuffer:MAX_PUBLIC_TOOL_CATALOG_BYTES
  });
  if (result.error || result.signal || result.status !== 0
      || !Array.isArray(JSON.parse(result.stdout.toString('utf8')))) {
    throw new Error('Could not materialize the exact staged public tool catalog.');
  }
  const artifact = buildPublicToolCatalogWasm(result.stdout, {
    rootDir:options.rootDir, outputRoot:root, toolchainBin:options.toolchainBin
  });
  const bytes = Buffer.from(ownerSource(artifact.sha256));
  // Native Debian applies these exact source changes with its resource receipt.
  if (!prepareOnly) {
    fs.writeFileSync(old[0], bytes);
    fs.unlinkSync(old[1]);
  }
  return {artifact:{...artifact, label:'Public Tool Catalog', cap:MAX_PUBLIC_TOOL_CATALOG_WASM_BYTES},
    owner:{assetPath:OWNER, bytes, label:'Public Tool Catalog Owner', omitted:[COMPACTOR]}};
}

function ownerSource(sha256) {
  if (!/^[a-f0-9]{64}$/.test(sha256)) throw new Error('Invalid public catalog artifact digest.');
  // Installed code only observes immutable Rust-owned catalog bytes; the
  // stock projector and its schema compactor are absent from this archive.
  return `import { loadPackagedProjection } from '../bridge/packagedProjection.js';

export function loadPublicToolCatalog() {
  const unavailable = () => new Error('Installed public tool catalog unavailable.');
  try {
    const abi = new Map([['abi_version', 0], ['catalog_ptr', 0], ['catalog_len', 0]]);
    const {api} = loadPackagedProjection('public-tool-catalog', abi, {}, ${MAX_PUBLIC_TOOL_CATALOG_WASM_BYTES},
      2 * 1024 * 1024, unavailable, '${sha256}');
    const offset = api.catalog_ptr(), length = api.catalog_len();
    if (!Number.isInteger(offset) || offset < 0 || !Number.isInteger(length) || length <= 2
      || length > ${MAX_PUBLIC_TOOL_CATALOG_BYTES} || offset + length > api.memory.buffer.byteLength) throw unavailable();
    const bytes = new Uint8Array(api.memory.buffer, offset, length);
    const tools = JSON.parse(new TextDecoder('utf-8', {fatal:true}).decode(bytes));
    if (!Array.isArray(tools) || !tools.length || tools.length > 64 || tools.some(tool => !tool
      || Object.keys(tool).sort().join(',') !== '_meta,annotations,description,inputSchema,name,outputSchema,title'
      || ['name', 'title', 'description'].some(key => typeof tool[key] !== 'string')
      || ['inputSchema', 'outputSchema', 'annotations', '_meta'].some(key => !tool[key]
        || typeof tool[key] !== 'object' || Array.isArray(tool[key])))) throw unavailable();
    return Object.freeze(tools.map(tool => Object.freeze(tool)));
  } catch {
    throw unavailable();
  }
}
`;
}
