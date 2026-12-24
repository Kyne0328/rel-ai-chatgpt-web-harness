import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = path.resolve(import.meta.dirname, '..');
const RUST = '1.95.0';
const TARGET = 'wasm32-unknown-unknown';
export const SNAPSHOT_WASM_PATH = 'bin/relai-native/snapshot/project.wasm';
export const MAX_SNAPSHOT_WASM_BYTES = 64 * 1024;
export const TUNNEL_RECOVERY_WASM_PATH = 'bin/relai-native/tunnel-recovery/project.wasm';
export const READ_SELECTION_WASM_PATH = 'bin/relai-native/read-selection/project.wasm';
export const MAX_READ_SELECTION_WASM_BYTES = 256 * 1024;
export const WORK_HISTORY_WASM_PATH = 'bin/relai-native/work-history/project.wasm';
export const WORK_REVIEW_WASM_PATH = 'bin/relai-native/git-review/project.wasm';
export const DIAGNOSTICS_WASM_PATH = 'bin/relai-native/diagnostics/project.wasm';
export const EXACT_REPLACE_WASM_PATH = 'bin/relai-native/exact-replace/project.wasm';
export const MAX_WORK_HISTORY_WASM_BYTES = 256 * 1024;
export const MAX_REVIEW_PRESENTATION_WASM_BYTES = 256 * 1024;
export const MAX_DIAGNOSTICS_PRESENTATION_WASM_BYTES = 256 * 1024;
export const MAX_EXACT_REPLACE_WASM_BYTES = 256 * 1024;

const SNAPSHOT = {
  label:'Snapshot WASM', crate:'relai-snapshot', assetPath:SNAPSHOT_WASM_PATH,
  maxBytes:MAX_SNAPSHOT_WASM_BYTES, maxMemory:2 * 1024 * 1024, exactMemoryPages:32, buffers:{input_ptr:[60003,1],output_ptr:[40000,2],receipt_ptr:[4096,1]},
  functions:{ input_ptr:0, output_ptr:0, manifest_units:1, abi_version:0, manifest_count:0, label_ptr:1, label_len:1,
    page_start:0, page_offer:2, receipt_ptr:0, stock_plan:4, stock_receipt:8, connector_receipt:6,
    profile_hint_count:0, profile_hint_mask:1, check_hint_term_count:0, check_hint_selected:1 }
};
export const buildSnapshotWasm = options => buildWasm(SNAPSHOT, options);

export const PROCESS_LIST_WASM_PATH = 'bin/relai-native/process-list/project.wasm';
export const MAX_PROCESS_LIST_WASM_BYTES = 64 * 1024;
const PROCESS_LIST = {
  label:'Process List WASM', crate:'relai-process-records-wasm', assetPath:PROCESS_LIST_WASM_PATH,
  maxBytes:MAX_PROCESS_LIST_WASM_BYTES, maxMemory:2 * 1024 * 1024, exactMemoryPages:32,
  buffers:{ output_ptr:[500 * 4,4] },
  functions:{ abi_version:0, output_ptr:0, begin:4, observe:4, finish:0, matches:1, reset:0 }
};
export const buildProcessListWasm = options => buildWasm(PROCESS_LIST, options);

export const GIT_STATUS_WASM_PATH = 'bin/relai-native/git-status/project.wasm';
export const MAX_GIT_STATUS_WASM_BYTES = 64 * 1024;
const GIT_STATUS = {
  label:'Git Status WASM', crate:'relai-git-status-receipt', assetPath:GIT_STATUS_WASM_PATH,
  maxBytes:MAX_GIT_STATUS_WASM_BYTES, maxMemory:2 * 1024 * 1024, exactMemoryPages:32,
  buffers:{ input_ptr:[4096,2] },
  functions:{ abi_version:0, input_ptr:0, field_ptr:1, field_len:1, layout:1, budget:1, offer:4, trim:1 }
};
export const buildGitStatusWasm = options => buildWasm(GIT_STATUS, options);

export const WORKSPACE_QUEUE_WASM_PATH = 'bin/relai-native/workspace-queue/project.wasm';
export const MAX_WORKSPACE_QUEUE_WASM_BYTES = 64 * 1024;
const WORKSPACE_QUEUE = {
  label:'Workspace Queue WASM', crate:'relai-workspace-queue', assetPath:WORKSPACE_QUEUE_WASM_PATH,
  maxBytes:MAX_WORKSPACE_QUEUE_WASM_BYTES, maxMemory:64 * 1024 * 1024, exactMemoryPages:1024, buffers:{},
  functions:{ abi_version:0, enqueue:4, remove:2, advance:2, release:2, pending:1, waiting:2, writer:1, readers:1 }
};
export const buildWorkspaceQueueWasm = options => buildWasm(WORKSPACE_QUEUE, options);
export function workspaceQueueOwnerDeclaration(sha256) {
  if (typeof sha256 !== 'string' || !/^[a-f0-9]{64}$/.test(sha256)) {
    throw new Error('Invalid installed workspace queue digest.');
  }
  return "import { createWorkspaceQueueState as native } from './nativeWorkspaceQueueState.js';\n"
    + "export function createWorkspaceQueueState() { return native('" + sha256 + "'); }\n";
}

export const PUBLIC_TOOL_CATALOG_WASM_PATH = 'bin/relai-native/public-tool-catalog/project.wasm';
export const MAX_PUBLIC_TOOL_CATALOG_BYTES = 64 * 1024;
export const MAX_PUBLIC_TOOL_CATALOG_WASM_BYTES = 128 * 1024;
const PUBLIC_TOOL_CATALOG = {
  label:'Public Tool Catalog WASM', crate:'relai-public-tool-catalog', assetPath:PUBLIC_TOOL_CATALOG_WASM_PATH,
  maxBytes:MAX_PUBLIC_TOOL_CATALOG_WASM_BYTES, maxMemory:2 * 1024 * 1024, exactMemoryPages:32, buffers:{},
  functions:{ abi_version:0, catalog_ptr:0, catalog_len:0 }
};
export const DASHBOARD_TOOL_CATALOG_WASM_PATH = 'bin/relai-native/dashboard-tool-catalog/project.wasm';
export function buildPublicToolCatalogWasm(bytes, options, { dashboard = false } = {}) {
  check(Buffer.isBuffer(bytes) && bytes.length > 2 && bytes.length <= MAX_PUBLIC_TOOL_CATALOG_BYTES,
    'invalid staged public tool catalog');
  // Same immutable Rust ABI, but the browser view and SDK schemas have
  // different wire shapes. They must never replace each other's bytes.
  const spec = dashboard ? { ...PUBLIC_TOOL_CATALOG, assetPath:DASHBOARD_TOOL_CATALOG_WASM_PATH } : PUBLIC_TOOL_CATALOG;
  return buildWasm(spec, options, bytes);
}

export function verifyPublicToolCatalogWasm(wasm, catalog) {
  check(Buffer.isBuffer(catalog) && catalog.length > 2 && catalog.length <= MAX_PUBLIC_TOOL_CATALOG_BYTES,
    'invalid expected public tool catalog');
  return verifyWasm(wasm, PUBLIC_TOOL_CATALOG, catalog);
}

export const LOCAL_MCP_BEARER_WASM_PATH = 'bin/relai-native/local-mcp-bearer/project.wasm';
export const MAX_LOCAL_MCP_BEARER_WASM_BYTES = 64 * 1024;
const LOCAL_MCP_BEARER = {
  label:'Local MCP Bearer WASM', crate:'relai-local-mcp-bearer', assetPath:LOCAL_MCP_BEARER_WASM_PATH,
  maxBytes:MAX_LOCAL_MCP_BEARER_WASM_BYTES, maxMemory:2 * 1024 * 1024, exactMemoryPages:32,
  buffers:{token_ptr:[4096,1], offer_ptr:[4103,1]},
  functions:{abi_version:0, token_ptr:0, offer_ptr:0, begin:2, feed:2}
};
export const buildLocalMcpBearerWasm = options => buildWasm(LOCAL_MCP_BEARER, options);
export const verifyLocalMcpBearerWasm = bytes => verifyWasm(bytes, LOCAL_MCP_BEARER);

export const WINDOWS_UPDATER_VERSION_WASM_PATH = 'bin/relai-native/windows-updater-version/project.wasm';
export const MAX_WINDOWS_UPDATER_VERSION_WASM_BYTES = 64 * 1024;
const WINDOWS_UPDATER_VERSION = {
  label:'Windows Updater Version WASM', crate:'relai-windows-updater-version', assetPath:WINDOWS_UPDATER_VERSION_WASM_PATH,
  maxBytes:MAX_WINDOWS_UPDATER_VERSION_WASM_BYTES, maxMemory:2 * 1024 * 1024, exactMemoryPages:32,
  buffers:{ input_ptr:[512,1] },
  functions:{ abi_version:0, input_ptr:0, admit:4, install_gate:4 }
};
export const buildWindowsUpdaterVersionWasm = options => buildWasm(WINDOWS_UPDATER_VERSION, options);
export const verifyWindowsUpdaterVersionWasm = bytes => verifyWasm(bytes, WINDOWS_UPDATER_VERSION);

const TUNNEL_RECOVERY = {
  label:'Tunnel recovery WASM', crate:'relai-tunnel-recovery', assetPath:TUNNEL_RECOVERY_WASM_PATH,
  maxBytes:64 * 1024, maxMemory:2 * 1024 * 1024, buffers:{ input_ptr:[384,1] },
  functions:{ abi_version:0, input_ptr:0, event:6, queued:0, active:0, attempt:0, default_delay:1 }
};
export const buildTunnelRecoveryWasm = options => buildWasm(TUNNEL_RECOVERY, options);

const READ_SELECTION = {
  label:'Read Selection WASM', crate:'relai-read-selection-wasm', assetPath:READ_SELECTION_WASM_PATH,
  maxBytes:MAX_READ_SELECTION_WASM_BYTES, maxMemory:4 * 1024 * 1024, exactMemoryPages:64,
  buffers:{ input_ptr:[65536, 2], receipt_ptr:[12, 4], output_ptr:[524288, 1] },
  functions:{ abi_version:0, input_ptr:0, receipt_ptr:0, scan:5, displayed_end:3, trim_tail:1, output_ptr:0, cursor_plan:3, cursor_finish:4, file_shape_chunk:2, file_metadata:1 }
};

export const verifyReadSelectionWasm = bytes => verifyWasm(bytes, READ_SELECTION);
export const buildReadSelectionWasm = options => buildWasm(READ_SELECTION, options);

const WORK_HISTORY = {
  label:'Work History WASM', crate:'relai-work-history-wasm', assetPath:WORK_HISTORY_WASM_PATH,
  maxBytes:MAX_WORK_HISTORY_WASM_BYTES, maxMemory:2 * 1024 * 1024,
  buffers:{ input_ptr:[2048 * 2, 2], output_ptr:[2048 * 2, 2] },
  functions:{ abi_version:0, input_ptr:0, output_ptr:0, project:2, recovery_step:2, exec_receipt:2 }
};
const REVIEW = {
  label:'Git Review WASM', crate:'relai-review-presentation-wasm', assetPath:WORK_REVIEW_WASM_PATH,
  maxBytes:MAX_REVIEW_PRESENTATION_WASM_BYTES, maxMemory:32 * 1024 * 1024,
  buffers:{ input_ptr:[5 * 1024 * 1024 + 24, 1], output_ptr:[5 * 1024 * 1024 + 128, 1] },
  functions:{ abi_version:0, input_ptr:0, output_ptr:0, result_flags:0, run:5 }
};

export const REVIEW_REPLAY_WASM_PATH = 'bin/relai-native/review-replay/project.wasm';
export const MAX_REVIEW_REPLAY_WASM_BYTES = 64 * 1024;
const REVIEW_REPLAY = {
  label:'Review Replay WASM', crate:'relai-review-replay-wasm', assetPath:REVIEW_REPLAY_WASM_PATH,
  maxBytes:MAX_REVIEW_REPLAY_WASM_BYTES, maxMemory:2 * 1024 * 1024, exactMemoryPages:32,
  buffers:{ input_ptr:[16 * 1024,1] },
  functions:{ abi_version:0, input_ptr:0, begin:0, feed:1, finish:0, reset:0 }
};
export const buildReviewReplayWasm = options => buildWasm(REVIEW_REPLAY, options);

const DIAGNOSTICS = {
  label:'Diagnostics WASM', crate:'relai-diagnostics-presentation-wasm', assetPath:DIAGNOSTICS_WASM_PATH, abiVersion:2,
  maxBytes:MAX_DIAGNOSTICS_PRESENTATION_WASM_BYTES, maxMemory:8 * 1024 * 1024, exactMemoryPages:128,
  buffers:{ digest_ptr:[32, 1], earlier_ptr:[4096, 2], incoming_ptr:[4096, 2],
    request_ptr:[24, 4], positions_ptr:[20000, 4], validation_rows_ptr:[4096, 2],
    validation_facts_ptr:[20, 4] },
  functions:{ abi_version:0, begin:1, digest_ptr:0, offer:2, earlier_ptr:0, incoming_ptr:0,
    request_ptr:0, compare:1, finish:1, positions_ptr:0, truncated:0, reset:0,
    validation_rows_ptr:0, validation_facts_ptr:0, validation_fold:1, validation_outcome:4,
    health_begin:1, health_receive:6, health_reset:0 }
};

const EXACT_REPLACE = {
  label:'Exact Replace WASM', crate:'relai-exact-replace-wasm', assetPath:EXACT_REPLACE_WASM_PATH,
  maxBytes:MAX_EXACT_REPLACE_WASM_BYTES, maxMemory:8 * 1024 * 1024, exactMemoryPages:128,
  buffers:{ needle_ptr:[100000, 2], chunk_ptr:[8192, 2], receipt_ptr:[160, 4] },
  functions:{ abi_version:0, needle_ptr:0, chunk_ptr:0, receipt_ptr:0, begin:3, feed:2, finish:1, reset:0,
    batch_shape:3, batch_budget:3 }
};

export const SEARCH_RANKING_WASM_PATH = 'bin/relai-native/search-ranking/project.wasm';
export const MAX_SEARCH_RANKING_WASM_BYTES = 128 * 1024;
const SEARCH_RANKING = {
  label:'Search Ranking WASM', crate:'relai-search-ranking-wasm', assetPath:SEARCH_RANKING_WASM_PATH,
  maxBytes:MAX_SEARCH_RANKING_WASM_BYTES, maxMemory:4 * 1024 * 1024,
  buffers:{ input_ptr:[131072,1], positions_ptr:[4000,4] },
  functions:{ abi_version:0, input_ptr:0, positions_ptr:0, begin:2, offer:4, finish:0 }
};
export const buildSearchRankingWasm = options => buildWasm(SEARCH_RANKING, options);

function requireFact(condition, text) {
  if (!condition) throw new Error(text);
}
function check(condition, text) {
  requireFact(condition, 'Packaged Rust WASM: ' + text);
}
function regular(file) {
  check(fs.lstatSync(file, { throwIfNoEntry:false })?.isFile() && fs.realpathSync(file) === file,
    'expected a regular file at ' + file);
}
function hostToolchain(bin) {
  const arch = { x64:'x86_64', arm64:'aarch64' }[process.arch];
  const suffixes = { linux:['unknown-linux-gnu', 'unknown-linux-musl'], win32:['pc-windows-msvc', 'pc-windows-gnu'], darwin:['apple-darwin'] }[process.platform];
  check(arch && suffixes, 'unsupported build host');
  const hosts = suffixes.map(s => arch + '-' + s);
  if (bin === undefined) {
    // Resolve only an installed, exact Rustup toolchain. Never download a
    // target/toolchain implicitly or execute a rustup proxy from PATH.
    const home = process.env.RUSTUP_HOME || path.join(os.homedir(), '.rustup');
    check(path.isAbsolute(home), 'RUSTUP_HOME must be absolute');
    bin = hosts.map(host => path.join(home, 'toolchains', RUST + '-' + host, 'bin'))
      .find(dir => fs.lstatSync(dir, { throwIfNoEntry:false })?.isDirectory());
  }
  check(typeof bin === 'string' && path.isAbsolute(bin), 'install Rust ' + RUST + ' with target ' + TARGET + ' before building');
  const directory = fs.realpathSync(bin);
  const extension = process.platform === 'win32' ? '.exe' : '';
  const cargo = path.join(directory, 'cargo' + extension), rustc = path.join(directory, 'rustc' + extension);
  regular(cargo); regular(rustc);
  return { cargo, rustc, hosts };
}

// Validate the import-free build output, never a downloaded or caller-supplied module.
// A package verifier can check the verified receipt against its own archive bytes.
export function verifyWorkHistoryWasm(bytes) {
  return verifyWasm(bytes, WORK_HISTORY);
}

export function verifyReviewPresentationWasm(bytes) {
  return verifyWasm(bytes, REVIEW);
}

export function verifyDiagnosticsPresentationWasm(bytes) {
  return verifyWasm(bytes, DIAGNOSTICS);
}

export function verifyExactReplaceWasm(bytes) {
  return verifyWasm(bytes, EXACT_REPLACE);
}

function verifyWasm(bytes, spec, catalog) {
  const check = (condition, text) => requireFact(condition, spec.label + ': ' + text);
  check(bytes instanceof Uint8Array && bytes.length > 8 && bytes.length <= spec.maxBytes, 'invalid module size');
  const module = new WebAssembly.Module(bytes);
  check(WebAssembly.Module.imports(module).length === 0, 'module cannot import host functionality');
  const exports = WebAssembly.Module.exports(module).map(({ name, kind }) => name + ':' + kind).sort();
  const expected = ['__data_end:global', '__heap_base:global', 'memory:memory',
    ...Object.keys(spec.functions).map(name => name + ':function')];
  check(exports.join('|') === expected.sort().join('|'), 'unexpected module exports');
  // The module has one bounded private memory and no start function. Inspect these
  // declarations before instantiation, so oversized initial memory cannot allocate.
  let i = 8, initialPages = 0;
  function u32() {
    let result = 0;
    for (let shift = 0; shift <= 28 && i < bytes.length; shift += 7) {
      const byte = bytes[i++];
      result += (byte & 127) * 2 ** shift;
      if (byte < 128) return result;
    }
    throw new Error(spec.label + ': invalid section length');
  }
  while (i < bytes.length) {
    const id = bytes[i++], n = u32(), end = i + n;
    check(end <= bytes.length && id !== 8, 'invalid or executable start section');
    if (id === 5) {
      check(u32() === 1 && u32() === 1, 'expected one non-shared memory with a maximum');
      initialPages = u32();
      const maxPages = u32();
      check(initialPages > 0 && initialPages <= maxPages && maxPages * 65536 <= spec.maxMemory
        && (spec.exactMemoryPages === undefined || maxPages === spec.exactMemoryPages) && i === end, 'memory is not bounded');
    }
    i = end;
  }
  check(initialPages !== 0, 'memory missing');
  const e = new WebAssembly.Instance(module).exports;
  for (const symbol of [e.__data_end, e.__heap_base]) {
    check(Number.isInteger(symbol.value) && symbol.value >= 0 && symbol.value <= e.memory.buffer.byteLength, 'invalid linker boundary');
    let immutable = false;
    const value = symbol.value;
    try { symbol.value = value; } catch (err) { immutable = err instanceof TypeError; }
    check(immutable, 'mutable linker export');
  }
  const abiVersion = spec.abiVersion ?? 1;
  check(Object.entries(spec.functions).every(([name, arity]) => e[name].length === arity)
    && e.abi_version() === abiVersion, 'incompatible ABI');
  const limit = initialPages * 65536;
  const buffers = Object.entries(spec.buffers).map(([accessor, [size, alignment]]) => {
    const offset = e[accessor]();
    check(Number.isInteger(offset) && offset >= 0 && offset % alignment === 0
      && offset + size <= limit, 'incompatible ABI buffers');
    return [offset, offset + size];
  }).sort(([left], [right]) => left - right);
  check(e.memory.buffer.byteLength === limit && buffers.every(([offset], index) => !index
    || offset >= buffers[index - 1][1]), 'incompatible ABI buffers');
  if (catalog) {
    const offset = e.catalog_ptr(), length = e.catalog_len();
    check(Number.isInteger(offset) && offset >= 0 && length === catalog.length && offset + length <= limit
      && Buffer.from(e.memory.buffer, offset, length).equals(catalog), 'embedded catalog differs from staged SDK input');
  }
  return { assetPath:spec.assetPath, sha256:createHash('sha256').update(bytes).digest('hex'), size:bytes.length, abiVersion };
}

export function buildWorkHistoryWasm(options) {
  return buildWasm(WORK_HISTORY, options);
}

export function buildReviewPresentationWasm(options) {
  return buildWasm(REVIEW, options);
}

export function buildDiagnosticsPresentationWasm(options) {
  return buildWasm(DIAGNOSTICS, options);
}

export function buildExactReplaceWasm(options) {
  return buildWasm(EXACT_REPLACE, options);
}

function buildWasm(spec, { rootDir = ROOT, outputRoot = rootDir, toolchainBin } = {}, catalog) {
  const root = fs.realpathSync(rootDir), output = fs.realpathSync(outputRoot);
  const { cargo, rustc, hosts } = hostToolchain(toolchainBin);
  const crate = path.join(root, 'crates', spec.crate), manifest = path.join(crate, 'Cargo.toml');
  regular(manifest); regular(path.join(crate, 'Cargo.lock'));
  const work = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), 'relai-wasm-build-')));
  try {
    const env = { RUSTC:rustc, CARGO_NET_OFFLINE:'true', CARGO_INCREMENTAL:'0', CARGO_BUILD_JOBS:'1', LC_ALL:'C' };
    if (catalog) {
      const input = path.join(work, 'staged-public-catalog.json');
      fs.writeFileSync(input, catalog, {flag:'wx',mode:0o600});
      env.RELAI_BUILD_PUBLIC_TOOL_CATALOG = input;
    }
    // Cargo must link build.rs for the build HOST before producing wasm32.
    // Preserve the SDK/linker environment on Windows/macOS, not Rust flags,
    // compiler wrappers, registry credentials or application settings.
    const sdk = process.platform === 'win32' ? ['ProgramFiles', 'ProgramFiles(x86)', 'ProgramData',
      'LOCALAPPDATA', 'LIB', 'LIBPATH', 'INCLUDE', 'VSINSTALLDIR', 'VCINSTALLDIR', 'VCToolsInstallDir',
      'WindowsSdkDir', 'WindowsSDKVersion', 'UniversalCRTSdkDir', 'UCRTVersion']
      : process.platform === 'darwin' ? ['DEVELOPER_DIR', 'SDKROOT', 'MACOSX_DEPLOYMENT_TARGET'] : [];
    for (const key of ['PATH', 'HOME', 'USERPROFILE', 'SYSTEMROOT', 'SystemDrive', 'TEMP', 'TMP', 'TMPDIR', 'CARGO_HOME', ...sdk]) {
      if (process.env[key]) env[key] = process.env[key];
    }
    function run(exe, args, timeout) {
      const r = spawnSync(exe, args, { cwd:work, env, timeout, shell:false, windowsHide:true, encoding:'utf8', maxBuffer:4*1024*1024 });
      if (r.error) throw r.error;
      check(r.status === 0, path.basename(exe) + ' failed: ' + (r.stderr || r.signal || r.status).toString().slice(-2000));
      return r.stdout;
    }
    const version = run(rustc, ['-vV'], 15000).split(/\r?\n/u);
    check(version.includes('release: ' + RUST) && hosts.some(host => version.includes('host: ' + host)), 'expected native Rust ' + RUST);
    check(run(cargo, ['--version'], 15000).startsWith('cargo ' + RUST + ' '), 'expected Cargo ' + RUST);
    run(cargo, ['build', '--manifest-path', manifest, '--lib', '--locked', '--offline', '--target', TARGET,
      '--target-dir', work, '--release'], 180000);
    const built = path.join(work, TARGET, 'release', spec.crate.replaceAll('-', '_') + '.wasm');
    regular(built);
    check(fs.statSync(built).size <= spec.maxBytes, 'build output exceeds its limit');
    const bytes = fs.readFileSync(built), receipt = verifyWasm(bytes, spec, catalog);
    let dir = output;
    for (const part of spec.assetPath.split('/').slice(0, -1)) {
      dir = path.join(dir, part);
      fs.mkdirSync(dir, { recursive:true });
      check(fs.lstatSync(dir).isDirectory() && dir === fs.realpathSync(dir), 'output directory crosses symlink');
    }
    const target = path.join(dir, 'project.wasm');
    const existing = fs.lstatSync(target, { throwIfNoEntry:false });
    if (existing) {
      check(existing.isFile() && existing.nlink === 1 && target === fs.realpathSync(target), 'output is not an ordinary generated asset');
      check(existing.size > 8 && existing.size <= spec.maxBytes, 'refusing to replace an unrelated file');
      const prior = fs.readFileSync(target);
      if (prior.equals(bytes)) return receipt;
      check(prior.readUInt32BE(0) === 0x0061736d && prior.readUInt32LE(4) === 1, 'refusing to replace a non-WASM file');
    }
    // Publish an entire verified artifact or none. Stage on the same volume
    // for atomic replacement under Windows/POSIX; never write through a link.
    const tmp = fs.mkdtempSync(path.join(dir, '.relai-wasm-'));
    try {
      const leaf = path.join(tmp, 'project.wasm');
      fs.writeFileSync(leaf, bytes, { flag:'wx', mode:0o644 });
      fs.renameSync(leaf, target);
    } finally { fs.rmSync(tmp, { recursive:true }); }
    return receipt;
  } finally { fs.rmSync(work, { recursive:true }); }
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const opts = {};
  const keys = new Map([['--output-root','outputRoot'], ['--toolchain-bin','toolchainBin'], ['--asset','asset']]);
  const assetBuilders = new Map([['git-status', buildGitStatusWasm], ['process-list', buildProcessListWasm], ['snapshot', buildSnapshotWasm], ['read-selection', buildReadSelectionWasm], ['review', buildReviewPresentationWasm], ['review-replay', buildReviewReplayWasm], ['diagnostics', buildDiagnosticsPresentationWasm],
    ['exact-replace', buildExactReplaceWasm], ['tunnel-recovery', buildTunnelRecoveryWasm], ['search-ranking', buildSearchRankingWasm], ['workspace-queue', buildWorkspaceQueueWasm],
    ['local-mcp-bearer', buildLocalMcpBearerWasm]]);
  for (let i=2; i<process.argv.length; i+=2) {
    const key = keys.get(process.argv[i]), value = process.argv[i+1];
    check(key && !Object.hasOwn(opts, key) && value && (key === 'asset' ? assetBuilders.has(value) : path.isAbsolute(value)),
      'expected optional --output-root /directory, --toolchain-bin /directory, or --asset git-status|process-list|snapshot|read-selection|review|review-replay|diagnostics|exact-replace|tunnel-recovery|search-ranking|workspace-queue|local-mcp-bearer');
    opts[key] = value;
  }
  const build = opts.asset === undefined ? buildWorkHistoryWasm : assetBuilders.get(opts.asset);
  console.log(JSON.stringify(build(opts)));
}
