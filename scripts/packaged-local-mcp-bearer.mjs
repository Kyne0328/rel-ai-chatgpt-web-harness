import fs from 'node:fs';
import path from 'node:path';
import { buildLocalMcpBearerWasm, MAX_LOCAL_MCP_BEARER_WASM_BYTES } from './build-work-history-wasm.mjs';

const OWNER = 'src/http/configuredLocalBearerOwner.js';
const UNSEALED = 'const LOCAL_MCP_BEARER_SHA256 = null;';

export function stageConfiguredLocalBearer(stagingRoot, options) {
  const root = fs.realpathSync(stagingRoot);
  const file = path.join(root, OWNER), info = fs.lstatSync(file);
  if (!info.isFile() || info.nlink !== 1 || file !== fs.realpathSync(file)) {
    throw new Error('Expected the ordinary staged local MCP bearer declaration.');
  }
  const source = fs.readFileSync(file,'utf8');
  if (source !== fs.readFileSync(path.join(options.rootDir, OWNER),'utf8') || source.split(UNSEALED).length !== 2) {
    throw new Error('Expected an unsealed local MCP bearer declaration.');
  }
  const artifact = buildLocalMcpBearerWasm({rootDir:options.rootDir, outputRoot:root, toolchainBin:options.toolchainBin});
  if (!/^[a-f0-9]{64}$/.test(artifact.sha256)) throw new Error('Invalid local MCP bearer owner digest.');
  const bytes = Buffer.from(source.replace(UNSEALED, "const LOCAL_MCP_BEARER_SHA256 = '" + artifact.sha256 + "';"));
  fs.writeFileSync(file, bytes);
  return {
    artifact: {...artifact, label:'Local MCP Bearer', cap:MAX_LOCAL_MCP_BEARER_WASM_BYTES},
    owner: {assetPath:OWNER, bytes, label:'Local MCP Bearer Owner'}
  };
}
