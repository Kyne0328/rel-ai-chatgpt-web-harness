// Build only from the exact stock generator in the private package stage.
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import {
  buildPublicToolCatalogWasm, verifyPublicToolCatalogWasm, PUBLIC_TOOL_CATALOG_WASM_PATH, DASHBOARD_TOOL_CATALOG_WASM_PATH,
  MAX_PUBLIC_TOOL_CATALOG_BYTES, MAX_PUBLIC_TOOL_CATALOG_WASM_BYTES
} from './build-work-history-wasm.mjs';

export const PUBLIC_TOOL_CATALOG_OWNER = 'src/tools/publicToolCatalog.js';
export const PUBLIC_TOOL_CATALOG_COMPACTOR = 'src/tools/publicSchema.js';
const OWNER = PUBLIC_TOOL_CATALOG_OWNER;
const COMPACTOR = PUBLIC_TOOL_CATALOG_COMPACTOR;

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
  const artifact = buildPublicToolCatalogWasm(measureStockCatalog(root), {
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

// Only the same-ID Mac and Debian releases select this separate, config-
// independent Dashboard projection of the same registry.
// Keep actionMetadata, the MCP manifest and group callers intact.
export function stageDashboardToolCatalog(stagingRoot, options, { prepareOnly = false } = {}) {
  const root = fs.realpathSync(stagingRoot), relative = 'src/tools/surface.js';
  const file = path.join(root, relative), info = fs.lstatSync(file);
  const source = fs.readFileSync(path.join(options.rootDir, relative), 'utf8');
  if (!info.isFile() || info.nlink !== 1 || fs.realpathSync(file) !== file
      || !fs.readFileSync(file).equals(Buffer.from(source))
      || fs.lstatSync(path.dirname(path.join(root, DASHBOARD_TOOL_CATALOG_WASM_PATH)), {throwIfNoEntry:false})) {
    throw new Error('Expected the pristine dashboard tool metadata owner.');
  }
  const artifact = buildPublicToolCatalogWasm(measureStockCatalog(root, true), {
    rootDir:options.rootDir, outputRoot:root, toolchainBin:options.toolchainBin
  }, {dashboard:true});
  const bytes = dashboardToolCatalogOwner(source, artifact.sha256);
  // The Debian release applies this exact replacement with its resource receipt.
  if (!prepareOnly) fs.writeFileSync(file, bytes);
  return {artifact, owner:{assetPath:relative, bytes, omitted:[]}};
}

export function dashboardToolCatalogOwner(source, sha256) {
  const begin = 'function getToolMetadata() {', end = 'function getToolSurfaceManifest() {';
  if (source.split(begin).length !== 2 || source.split(end).length !== 2 || source.indexOf(begin) >= source.indexOf(end)) {
    throw new Error('Expected the stock dashboard tool metadata boundaries.');
  }
  const loader = `import { loadPackagedProjection } from '../bridge/packagedProjection.js';
function getToolMetadata() {
  const unavailable = () => new Error('Installed dashboard tool catalog unavailable.');
  try {
${catalogReader(sha256, 'dashboard-tool-catalog')}
    const registered = getCatalogTools();
    if (!Array.isArray(tools) || !tools.length || tools.length > 64 || tools.length !== registered.length
      || tools.some((row, index) => row?.name !== registered[index].definition.name)) throw unavailable();
    return tools;
  } catch {
    throw unavailable();
  }
}

`;
  return Buffer.from(source.slice(0, source.indexOf(begin)) + loader + source.slice(source.indexOf(end)));
}

function measureStockCatalog(root, dashboard = false) {
  const program = dashboard
    ? "import { getToolMetadata } from './src/tools/surface.js'; process.stdout.write(JSON.stringify(getToolMetadata()));"
    : "import { getPublicToolSchemas } from './src/tools/schema.js'; process.stdout.write(JSON.stringify(getPublicToolSchemas()));";
  const result = spawnSync(process.execPath, ['--input-type=module', '--eval', program], {
    cwd:root, env:{LC_ALL:'C', ...(process.platform === 'win32' && process.env.SystemRoot
      ? {SystemRoot:process.env.SystemRoot} : {})}, windowsHide:true,
    timeout:15_000, maxBuffer:MAX_PUBLIC_TOOL_CATALOG_BYTES
  });
  if (result.error || result.signal || result.status !== 0
      || !Array.isArray(JSON.parse(result.stdout.toString('utf8')))) {
    throw new Error('Could not materialize the exact staged public tool catalog.');
  }
  return result.stdout;
}

// Only an independently materialized stock catalog and the exact loader for
// these bounded immutable Rust bytes can qualify the packaged substitution.
export function verifyPackagedPublicToolCatalog(stagingRoot, rootDir) {
  const root = fs.realpathSync(stagingRoot);
  const read = (relative, limit) => {
    const file = path.join(root, relative), stat = fs.lstatSync(file);
    if (!stat.isFile() || stat.nlink !== 1 || stat.size <= 0 || stat.size > limit
        || fs.realpathSync(file) !== file) throw new Error('Invalid packaged public catalog file.');
    return fs.readFileSync(file);
  };
  const bytes = read(PUBLIC_TOOL_CATALOG_WASM_PATH, MAX_PUBLIC_TOOL_CATALOG_WASM_BYTES);
  const expected = measureStockCatalog(rootDir);
  const artifact = verifyPublicToolCatalogWasm(bytes, expected);
  const owner = Buffer.from(ownerSource(artifact.sha256));
  if (!read(OWNER, 4096).equals(owner)
      || fs.lstatSync(path.join(root, COMPACTOR), { throwIfNoEntry:false })
      || fs.readdirSync(path.dirname(path.join(root, PUBLIC_TOOL_CATALOG_WASM_PATH))).join('\n') !== 'project.wasm') {
    throw new Error('Packaged public catalog has an altered owner or a live legacy compactor.');
  }
  return {artifact, bytes, owner, tools:JSON.parse(expected.toString('utf8'))};
}

function catalogReader(sha256, folder) {
  if (!/^[a-f0-9]{64}$/.test(sha256)) throw new Error('Invalid public catalog artifact digest.');
  return `    const abi = new Map([['abi_version', 0], ['catalog_ptr', 0], ['catalog_len', 0]]);
    const {api} = loadPackagedProjection('${folder}', abi, {}, ${MAX_PUBLIC_TOOL_CATALOG_WASM_BYTES},
      2 * 1024 * 1024, unavailable, '${sha256}');
    const offset = api.catalog_ptr(), length = api.catalog_len();
    if (!Number.isInteger(offset) || offset < 0 || !Number.isInteger(length) || length <= 2
      || length > ${MAX_PUBLIC_TOOL_CATALOG_BYTES} || offset + length > api.memory.buffer.byteLength) throw unavailable();
    const bytes = new Uint8Array(api.memory.buffer, offset, length);
    const tools = JSON.parse(new TextDecoder('utf-8', {fatal:true}).decode(bytes));`;
}

function ownerSource(sha256) {
  // Installed code only observes immutable Rust-owned catalog bytes; the
  // stock projector and its schema compactor are absent from this archive.
  return `import { loadPackagedProjection } from '../bridge/packagedProjection.js';

export function loadPublicToolCatalog() {
  const unavailable = () => new Error('Installed public tool catalog unavailable.');
  try {
${catalogReader(sha256, 'public-tool-catalog')}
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
