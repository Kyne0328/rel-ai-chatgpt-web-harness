import fs from 'node:fs';
import path from 'node:path';
import { buildLocalMcpBearerWasm, verifyLocalMcpBearerWasm,
  LOCAL_MCP_BEARER_WASM_PATH, MAX_LOCAL_MCP_BEARER_WASM_BYTES } from './build-work-history-wasm.mjs';

export const LOCAL_MCP_BEARER_OWNER = 'src/http/configuredLocalBearerOwner.js';
const UNSEALED = 'const LOCAL_MCP_BEARER_SHA256 = null;';
const STANDALONE_ROLE = "const LOCAL_MCP_BEARER_ROLE = 'standalone';";
const DESKTOP_ROLE = "const LOCAL_MCP_BEARER_ROLE = 'windows-utility';";

function sealedOwner(source, digest, windowsUtility) {
  if (!/^[a-f0-9]{64}$/.test(digest) || source.split(UNSEALED).length !== 2
      || source.split(STANDALONE_ROLE).length !== 2) {
    throw new Error('Expected the unsealed local MCP bearer declaration and role.');
  }
  const sealed = source.replace(UNSEALED, "const LOCAL_MCP_BEARER_SHA256 = '" + digest + "';");
  return Buffer.from(windowsUtility ? sealed.replace(STANDALONE_ROLE, DESKTOP_ROLE) : sealed);
}

export function stageConfiguredLocalBearer(stagingRoot, options) {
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
  const bytes = sealedOwner(source, artifact.sha256, options.windowsUtility === true);
  fs.writeFileSync(file, bytes);
  return {
    artifact: {...artifact, label:'Local MCP Bearer', cap:MAX_LOCAL_MCP_BEARER_WASM_BYTES},
    owner: {assetPath:LOCAL_MCP_BEARER_OWNER, bytes, label:'Local MCP Bearer Owner'}
  };
}

export function verifyPackagedWindowsLocalMcpBearer(stagingRoot, rootDir) {
  const root = fs.realpathSync(stagingRoot);
  const read = (relative, cap) => {
    const file = path.join(root, relative);
    const stat = fs.lstatSync(file);
    if (!stat.isFile() || stat.nlink !== 1 || stat.size <= 0 || stat.size > cap || file !== fs.realpathSync(file)) {
      throw new Error('Expected an exact ordinary Windows local bearer resource.');
    }
    return fs.readFileSync(file);
  };
  const bytes = read(LOCAL_MCP_BEARER_WASM_PATH, MAX_LOCAL_MCP_BEARER_WASM_BYTES);
  const artifact = verifyLocalMcpBearerWasm(bytes);
  const owner = sealedOwner(fs.readFileSync(path.join(rootDir, LOCAL_MCP_BEARER_OWNER), 'utf8'), artifact.sha256, true);
  if (!read(LOCAL_MCP_BEARER_OWNER, 4096).equals(owner)
      || fs.readdirSync(path.dirname(path.join(root, LOCAL_MCP_BEARER_WASM_PATH))).join('\n') !== 'project.wasm') {
    throw new Error('The installed Windows local bearer owner does not match its sealed Rust module.');
  }
  return {artifact, bytes, owner};
}
