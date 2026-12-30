import fs from 'node:fs';
import path from 'node:path';
import { buildLocalMcpBearerWasm, verifyLocalMcpBearerWasm,
  LOCAL_MCP_BEARER_WASM_PATH, MAX_LOCAL_MCP_BEARER_WASM_BYTES } from './build-work-history-wasm.mjs';
import { trimNativeNodeConnectorPublish } from './node-runtime-utils.mjs';

export const LOCAL_MCP_BEARER_OWNER = 'src/http/configuredLocalBearerOwner.js';
const UNSEALED = 'const LOCAL_MCP_BEARER_SHA256 = null;';
const STANDALONE_ROLE = "const LOCAL_MCP_BEARER_ROLE = 'standalone';";
const DESKTOP_ROLE = "const LOCAL_MCP_BEARER_ROLE = 'windows-utility';";
const LINUX_DESKTOP_ROLE = "const LOCAL_MCP_BEARER_ROLE = 'linux-desktop';";

function sealedOwner(source, digest, role) {
  if (!/^[a-f0-9]{64}$/.test(digest) || source.split(UNSEALED).length !== 2
      || source.split(STANDALONE_ROLE).length !== 2) {
    throw new Error('Expected the unsealed local MCP bearer declaration and role.');
  }
  const sealed = source.replace(UNSEALED, "const LOCAL_MCP_BEARER_SHA256 = '" + digest + "';");
  return Buffer.from(sealed.replace(STANDALONE_ROLE, role));
}

export function stageConfiguredLocalBearer(stagingRoot, options) {
  return stageBearer(stagingRoot, options, options.windowsUtility === true ? DESKTOP_ROLE : STANDALONE_ROLE);
}

function stageBearer(stagingRoot, options, role) {
  const root = fs.realpathSync(stagingRoot);
  const file = path.join(root, LOCAL_MCP_BEARER_OWNER), info = fs.lstatSync(file);
  if (!info.isFile() || info.nlink !== 1 || file !== fs.realpathSync(file)) {
    throw new Error('Expected the ordinary staged local MCP bearer declaration.');
  }
  const source = fs.readFileSync(file,'utf8');
  if (source !== fs.readFileSync(path.join(options.rootDir, LOCAL_MCP_BEARER_OWNER),'utf8')
      || source.split(UNSEALED).length !== 2 || source.split(STANDALONE_ROLE).length !== 2) {
    throw new Error('Expected an unsealed local MCP bearer declaration.');
  }
  const artifact = buildLocalMcpBearerWasm({rootDir:options.rootDir, outputRoot:root, toolchainBin:options.toolchainBin});
  const bytes = sealedOwner(source, artifact.sha256, role);
  fs.writeFileSync(file, bytes);
  return {
    artifact: {...artifact, label:'Local MCP Bearer', cap:MAX_LOCAL_MCP_BEARER_WASM_BYTES},
    owner: {assetPath:LOCAL_MCP_BEARER_OWNER, bytes, label:'Local MCP Bearer Owner'}
  };
}

function verifyPackagedLocalMcpBearer(stagingRoot, rootDir, role) {
  const root = fs.realpathSync(stagingRoot);
  const read = (relative, cap) => {
    const file = path.join(root, relative);
    const stat = fs.lstatSync(file);
    if (!stat.isFile() || stat.nlink !== 1 || stat.size <= 0 || stat.size > cap || file !== fs.realpathSync(file)) {
      throw new Error('Expected an exact ordinary local bearer resource.');
    }
    return fs.readFileSync(file);
  };
  const bytes = read(LOCAL_MCP_BEARER_WASM_PATH, MAX_LOCAL_MCP_BEARER_WASM_BYTES);
  const artifact = verifyLocalMcpBearerWasm(bytes);
  const owner = sealedOwner(fs.readFileSync(path.join(rootDir, LOCAL_MCP_BEARER_OWNER), 'utf8'), artifact.sha256, role);
  if (!read(LOCAL_MCP_BEARER_OWNER, 4096).equals(owner)
      || fs.readdirSync(path.dirname(path.join(root, LOCAL_MCP_BEARER_WASM_PATH))).join('\n') !== 'project.wasm') {
    throw new Error('The installed local bearer owner does not match its sealed Rust module.');
  }
  return {artifact, bytes, owner};
}

export function verifyPackagedWindowsLocalMcpBearer(stagingRoot, rootDir) {
  return verifyPackagedLocalMcpBearer(stagingRoot, rootDir, DESKTOP_ROLE);
}

const NATIVE_WINDOWS_SERVER = 'src/httpServer.ts';
const NATIVE_WINDOWS_AUTH = 'src/http/mcpAuth.ts';
const REQUIRES_OWNER = "  throw new Error('Installed local MCP bearer owner unavailable.');";

function replaceOnce(source, old, replacement) {
  if (source.split(old).length !== 2) throw new Error('The packaged local bearer source boundary changed.');
  return source.replace(old, replacement);
}

export function nativeWindowsStandaloneBearerServer(source) {
  const select = '  const admitConfiguredBearer = selectConfiguredBearer ? createConfiguredLocalBearerVerifier(token) : null;';
  return replaceOnce(source, select, '  if (!selectConfiguredBearer) {\n  ' + REQUIRES_OWNER + '\n  }\n' + select);
}

function nativeWindowsStandaloneBearerAuth(source) {
  let selected = source.replaceAll('\r\n', '\n');
  const start = '  const desktop = options.admitDesktopConfiguredBearer;';
  const end = '\n}\n\nfunction localAuthorization(';
  if (selected.split(start).length !== 2 || selected.split(end).length !== 2 || selected.indexOf(start) >= selected.indexOf(end)) {
    throw new Error('The native Windows standalone MCP fallback boundary changed.');
  }
  selected = selected.slice(0, selected.indexOf(start)) + REQUIRES_OWNER + selected.slice(selected.indexOf(end));
  selected = replaceOnce(selected, 'createLocalMcpAuthorization, createTunnelMcpAuthorization,', 'createLocalMcpAuthorization,');
  selected = replaceOnce(selected, 'import { isAuthorized, sendJson }', 'import { sendJson }');
  if (/\bisAuthorized\b|\bcreateTunnelMcpAuthorization\b|options\.(?:admitDesktopConfiguredBearer|allowNoAuth|getTunnelIds)\b/u.test(selected)) {
    throw new Error('The native Windows MCP package retained a fallback admission.');
  }
  return selected;
}

function nativeWindowsAdmissionFiles(stagingRoot, rootDir) {
  const original = file => fs.readFileSync(path.join(rootDir, file), 'utf8');
  const server = trimNativeNodeConnectorPublish(NATIVE_WINDOWS_SERVER, original(NATIVE_WINDOWS_SERVER));
  const auth = original(NATIVE_WINDOWS_AUTH);
  return [
    [NATIVE_WINDOWS_SERVER, server, nativeWindowsStandaloneBearerServer(server)],
    [NATIVE_WINDOWS_AUTH, auth, nativeWindowsStandaloneBearerAuth(auth)],
    ...['src/core/nativeConfiguredLocalBearer.js', 'src/bridge/packagedProjection.js'].map(file => {
      const source = original(file);
      return [file, source, source];
    })
  ].map(([relative, source, selected]) => {
    const file = path.join(stagingRoot, relative), info = fs.lstatSync(file);
    if (!info.isFile() || info.nlink !== 1 || file !== fs.realpathSync(file)) {
      throw new Error('Expected exact ordinary native Windows bearer modules.');
    }
    return {file, source, selected};
  });
}

export function stageNativeWindowsLocalMcpBearer(stagingRoot, options) {
  const root = fs.realpathSync(stagingRoot);
  const files = nativeWindowsAdmissionFiles(root, options.rootDir);
  if (files.some(({file, source}) => !fs.readFileSync(file).equals(Buffer.from(source)))
      || fs.lstatSync(path.dirname(path.join(root, LOCAL_MCP_BEARER_WASM_PATH)), {throwIfNoEntry:false})) {
    throw new Error('Expected unsealed native Windows bearer input.');
  }
  const { artifact } = stageConfiguredLocalBearer(root, options);
  for (const {file, source, selected} of files) {
    if (selected !== source) fs.writeFileSync(file, selected);
  }
  return artifact;
}

export function verifyNativeWindowsLocalMcpBearer(stagingRoot, rootDir) {
  const root = fs.realpathSync(stagingRoot);
  for (const {file, selected} of nativeWindowsAdmissionFiles(root, rootDir)) {
    if (!fs.readFileSync(file).equals(Buffer.from(selected))) {
      throw new Error('The native Windows MCP resource differs from its Rust-only local bearer route.');
    }
  }
  return verifyPackagedLocalMcpBearer(root, rootDir, STANDALONE_ROLE);
}

// The ordinary Linux AppImage has two public listener entry points: its
// Electron utility process (with live tunnel IDs) and the standalone CLI.
// Neither needs a second local credential comparison. Keep the tunnel
// admission code intact; explicit tokenless loopback remains a separate mode.
function linuxDesktopAdmissionFiles(stagingRoot, rootDir) {
  const source = file => fs.readFileSync(path.join(rootDir, file), 'utf8');
  const ioFile = 'src/http/io.ts', authFile = 'src/http/mcpAuth.ts';
  const ioSource = source(ioFile), authSource = source(authFile);
  const eol = text => text.replaceAll('\r\n', '\n');
  let io = replaceOnce(eol(ioSource), "import * as crypto from 'node:crypto';\n", '');
  const begin = '// relai-package: legacy-local-bearer begin\n';
  const end = '// relai-package: legacy-local-bearer end\n\n';
  if (io.split(begin).length !== 2 || io.split(end).length !== 2 || io.indexOf(begin) >= io.indexOf(end)) {
    throw new Error('The Linux HTTP local bearer comparison boundary changed.');
  }
  io = replaceOnce(io.slice(0, io.indexOf(begin)) + io.slice(io.indexOf(end) + end.length), 'isAuthorized, ', '');
  let auth = replaceOnce(eol(authSource), 'import { isAuthorized, sendJson }', 'import { sendJson }');
  auth = replaceOnce(auth,
    '  } else if (isAuthorized(req, { ...options, allowNoAuth: false })) {\n'
      + "    return localAuthorization(MCP_AUTH_MODE.STATIC_BEARER, 'secure-tunnel');\n",
    '  } else if (options.token) {\n  ' + REQUIRES_OWNER + '\n');
  if (/\bisAuthorized\b|\btimingSafeEqual\b/u.test(io + auth)) {
    throw new Error('The Linux desktop MCP package retained a Node local bearer comparison.');
  }
  return [[ioFile, ioSource, io], [authFile, authSource, auth]].map(([relative, stock, selected]) => {
    const file = path.join(stagingRoot, relative), info = fs.lstatSync(file);
    if (!info.isFile() || info.nlink !== 1 || info.size > 64 * 1024 || fs.realpathSync(file) !== file) {
      throw new Error('Expected ordinary Linux desktop HTTP modules.');
    }
    return {file, relative, stock:Buffer.from(stock), selected:Buffer.from(selected)};
  });
}

export function stageLinuxDesktopLocalMcpBearer(stagingRoot, options) {
  const root = fs.realpathSync(stagingRoot), files = linuxDesktopAdmissionFiles(root, options.rootDir);
  if (files.some(({file, stock}) => !fs.readFileSync(file).equals(stock))
      || fs.lstatSync(path.dirname(path.join(root, LOCAL_MCP_BEARER_WASM_PATH)), {throwIfNoEntry:false})) {
    throw new Error('Expected pristine Linux desktop local bearer inputs.');
  }
  const { artifact } = stageBearer(root, options, LINUX_DESKTOP_ROLE);
  for (const {file, selected} of files) fs.writeFileSync(file, selected);
  return artifact;
}

export function verifyLinuxDesktopLocalMcpBearer(stagingRoot, rootDir) {
  const root = fs.realpathSync(stagingRoot);
  const modules = new Map();
  for (const {file, relative, selected} of linuxDesktopAdmissionFiles(root, rootDir)) {
    if (!fs.readFileSync(file).equals(selected)) {
      throw new Error('The Linux desktop MCP package differs from its Rust-only local bearer route.');
    }
    modules.set(relative, selected);
  }
  return {...verifyPackagedLocalMcpBearer(root, rootDir, LINUX_DESKTOP_ROLE), modules};
}
