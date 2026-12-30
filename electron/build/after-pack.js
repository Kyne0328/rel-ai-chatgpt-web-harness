'use strict';

import fs from 'node:fs';
import { execFileSync } from 'node:child_process';
import * as path from 'node:path';
import { flipFuses, FuseVersion, FuseV1Options } from '@electron/fuses';
import { normalizeBuildProvenance } from '../../src/buildProvenance.js';
import { Arch } from 'electron-builder';
import { preparePackagedSevenZipExecutable } from '../../scripts/packaged-seven-zip.mjs';
import { LOCAL_MCP_BEARER_WASM_PATH, PUBLIC_TOOL_CATALOG_WASM_PATH } from '../../scripts/build-work-history-wasm.mjs';
import { stagePublicToolCatalog } from '../../scripts/packaged-public-tool-catalog.mjs';
import { stageConfiguredLocalBearer, stageLinuxDesktopLocalMcpBearer } from '../../scripts/packaged-local-mcp-bearer.mjs';
import { stageLinuxRuntimeBuildStatus, stageWindowsRuntimeBuildStatus } from '../../scripts/packaged-windows-runtime-build-status.mjs';

export default async function hardenElectronBinary(context) {
  const executable = resolveExecutable(context);
  await flipFuses(executable, {
    version: FuseVersion.V1,
    [FuseV1Options.RunAsNode]: false,
    [FuseV1Options.EnableCookieEncryption]: true,
    [FuseV1Options.EnableNodeOptionsEnvironmentVariable]: false,
    [FuseV1Options.EnableNodeCliInspectArguments]: false,
    [FuseV1Options.EnableEmbeddedAsarIntegrityValidation]: true,
    [FuseV1Options.OnlyLoadAppFromAsar]: true,
    [FuseV1Options.LoadBrowserProcessSpecificV8Snapshot]: false,
    [FuseV1Options.GrantFileProtocolExtraPrivileges]: false
  });
  const resources = resolveResourcesDirectory(context);
  preparePackagedSevenZipExecutable(resources, context.electronPlatformName, Arch[context.arch]);
  const rootDir = path.resolve(import.meta.dirname, '../..');
  if (context.electronPlatformName === 'win32' || context.electronPlatformName === 'linux') {
    if (fs.lstatSync(path.dirname(path.join(resources, PUBLIC_TOOL_CATALOG_WASM_PATH)), { throwIfNoEntry:false })) {
      throw new Error('Expected no prebuilt public tool catalog in the desktop package stage.');
    }
    if (fs.lstatSync(path.dirname(path.join(resources, LOCAL_MCP_BEARER_WASM_PATH)), { throwIfNoEntry:false })) {
      throw new Error('Expected no prebuilt local MCP bearer in the desktop package stage.');
    }
    // The app-owned service and standalone connector use the same SDK
    // registration. Replace its projector before sealing either archive.
    stagePublicToolCatalog(resources, { rootDir });
  }
  if (context.electronPlatformName === 'win32') {
    // This private unpacked tree feeds both ordinary Windows archives, before
    // a Stock CI launcher can be substituted for just the NSIS entry point.
    stageConfiguredLocalBearer(resources, { rootDir, windowsUtility:true });
    stageWindowsRuntimeBuildStatus(resources, rootDir);
  } else if (context.electronPlatformName === 'linux') {
    stageLinuxDesktopLocalMcpBearer(resources, { rootDir });
    stageLinuxRuntimeBuildStatus(resources, rootDir);
  }
  writeBuildProvenance(context);
};

export function writeBuildProvenance(context, env = process.env) {
  const raw = String(env.REL_AI_BUILD_PROVENANCE || '');
  const packageVersion = String(context.packager.appInfo.version || '').trim();
  const resources = resolveResourcesDirectory(context);
  const windows = context.electronPlatformName === 'win32';
  if (windows || context.electronPlatformName === 'linux') {
    const platform = windows ? 'Windows' : 'Linux';
    const target = windows ? env.REL_AI_WINDOWS_BUILD_TARGET : env.REL_AI_LINUX_BUILD_TARGET;
    if (!raw || !packageVersion || !target || !path.isAbsolute(target)) {
      throw new Error(`Use the guarded Rel.AI ${platform} packaging command.`);
    }
    const root = path.resolve(import.meta.dirname, '../..');
    const receipt = execFileSync('cargo', [
      '+1.95.0', 'run', '--quiet', '--release', '--locked', '--offline',
      '--manifest-path', path.join(root, 'crates', 'relai-appimage-feed', 'Cargo.toml'),
      '--target-dir', target, '--', resources, packageVersion, windows ? '--windows-provenance' : '--linux-provenance'
    ], { cwd: root, env, input: raw, stdio: 'pipe', encoding: 'utf8', windowsHide: true });
    if (receipt.trim() !== `RELAI_${platform.toUpperCase()}_BUILD_PROVENANCE=rust version=${packageVersion}`) {
      throw new Error(`The Rust ${platform} build provenance receipt is missing.`);
    }
    console.log(receipt.trim());
    return;
  }
  if (context.electronPlatformName !== 'darwin') throw new Error('Unsupported build provenance platform.');
  let provenance;
  try {
    provenance = normalizeBuildProvenance(JSON.parse(raw));
  } catch {}
  if (!provenance) throw new Error('REL_AI_BUILD_PROVENANCE is missing or invalid. Use the guarded Rel.AI packaging command.');
  if (provenance.version !== packageVersion) {
    throw new Error(`Build provenance version ${provenance.version} does not match packaged version ${packageVersion}.`);
  }
  fs.writeFileSync(path.join(resources, 'build-provenance.json'), `${JSON.stringify(provenance, null, 2)}\n`, 'utf8');
}

function resolveExecutable(context) {
  const productName = context.packager.appInfo.productFilename;
  if (context.electronPlatformName === 'darwin') {
    return path.join(context.appOutDir, `${productName}.app`, 'Contents', 'MacOS', productName);
  }
  if (context.electronPlatformName === 'linux') {
    return path.join(context.appOutDir, context.packager.executableName);
  }
  return path.join(context.appOutDir, `${productName}.exe`);
}

function resolveResourcesDirectory(context) {
  if (context.electronPlatformName === 'darwin') {
    const productName = context.packager.appInfo.productFilename;
    return path.join(context.appOutDir, `${productName}.app`, 'Contents', 'Resources');
  }
  return path.join(context.appOutDir, 'resources');
}
