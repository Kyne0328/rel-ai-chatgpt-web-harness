import { createHash } from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { packPlugin } from './pack-plugin.mjs';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const PACKAGE = 'rel-ai-mcp';
const VARIANT = 'linux-x64';
const VERSION = /^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?$/;

function requireFact(value, message) {
  if (!value) throw new Error(`Linux stdio release: ${message}`);
}

function parseArgs(args) {
  const options = {};
  const keys = new Map([['--destination', 'destination'], ['--native-read-toolchain-bin', 'nativeReadToolchainBin'],
    ['--installed-read-owner', 'installedReadOwner']]);
  for (let i = 0; i < args.length; i += 2) {
    const key = keys.get(args[i]);
    requireFact(key && !Object.hasOwn(options, key) &&
      (key === 'installedReadOwner' ? args[i + 1] === 'rust' : path.isAbsolute(args[i + 1] ?? '')),
    'use directory options once, each with an absolute directory; optional --installed-read-owner accepts only rust');
    options[key] = args[i + 1];
  }
  return options;
}

async function packLinuxStdioRelease({ destination, nativeReadToolchainBin, installedReadOwner, rootDir = root } = {}) {
  requireFact(process.platform === 'linux' && process.arch === 'x64', 'requires a native Linux x64 host');
  requireFact(typeof nativeReadToolchainBin === 'string' && path.isAbsolute(nativeReadToolchainBin),
    'requires an absolute Rust 1.95.0 toolchain bin directory');
  requireFact(typeof destination === 'string' && path.isAbsolute(destination), 'requires an absolute destination directory');
  const directory = path.resolve(destination);
  requireFact(fs.lstatSync(directory, { throwIfNoEntry: false })?.isDirectory() && fs.realpathSync(directory) === directory,
    'destination must be an existing directory with no symlink components');
  const manifest = JSON.parse(fs.readFileSync(path.join(rootDir, 'package.json'), 'utf8'));
  const { version } = manifest;
  requireFact(manifest.name === PACKAGE && typeof version === 'string' && VERSION.test(version)
    && manifest.bin?.[PACKAGE] === 'bin/rel-ai-mcp.js', 'unexpected npm package identity or default launcher');
  const filename = `${PACKAGE}-${version}-${VARIANT}.tgz`;
  const artifactPath = path.join(directory, filename);
  requireFact(!fs.lstatSync(artifactPath, { throwIfNoEntry: false }), `output already exists: ${filename}`);

  const stage = fs.mkdtempSync(path.join(directory, '.relai-linux-stdio-'));
  try {
    // Both executables and their manifests come from the exact locked/offline
    // Rust 1.95.0 builds and are verified against the final npm archive.
    const packed = packPlugin({ rootDir, destination: stage, nativeReadToolchainBin, installedReadOwner,
      installedSearchOwner:'rust' });
    if (installedReadOwner === 'rust') requireFact(packed.installedComputerStatusOwnership?.selected === true,
      'Computer status must be native in the Linux x64 archive');
    if (installedReadOwner === 'rust') requireFact(packed.installedComputerDisplaysOwnership?.selected === true,
      'Computer Displays must be native in the Linux x64 archive');
    if (installedReadOwner === 'rust') requireFact(packed.installedComputerBatchOwnership?.selected === true,
      'Computer Batch must be native in the Linux x64 archive');
    if (installedReadOwner === 'rust') requireFact(packed.installedUiStopOwnership?.selected === true,
      'UI Stop must be native in the Linux x64 archive');
    if (installedReadOwner === 'rust') requireFact(packed.installedBrowserTabsOwnership?.selected === true,
      'ordinary package lacks the canonical Browser Tabs registration');
    if (installedReadOwner === 'rust') requireFact(packed.installedBrowserHandoffOwnership?.selected === true,
      'ordinary package lacks the canonical Browser Handoff registration');
    if (installedReadOwner === 'rust') requireFact(packed.installedBrowserNavigateOwnership?.selected === true,
      'ordinary package lacks the canonical Browser Navigate registration');
    if (installedReadOwner === 'rust') requireFact(packed.installedBrowserResumeOwnership?.selected === true,
      'ordinary package lacks the canonical Browser Resume registration');
    if (installedReadOwner === 'rust') requireFact(packed.installedBrowserStartOwnership?.selected === true,
      'Browser Start must be native in the Linux x64 archive');
    if (installedReadOwner === 'rust') requireFact(packed.installedBrowserDownloadOwnership?.selected === true,
      'Browser download must be native in the Linux x64 archive');
    if (installedReadOwner === 'rust') requireFact(packed.installedBrowserScreenshotOwnership?.selected === true,
      'Browser screenshot must be native in the Linux x64 archive');
    if (installedReadOwner === 'rust') requireFact(packed.installedBrowserInteractOwnership?.selected === true,
      'normal installed Browser Interact ownership was not selected');
    if (installedReadOwner === 'rust') requireFact(packed.installedBrowserStatusOwnership?.selected === true,
      'Browser status must be native in the Linux x64 archive');
    if (installedReadOwner === 'rust') requireFact(packed.installedBrowserOpenTabOwnership?.selected === true,
      'Browser Open Tab must be native in the Linux x64 archive');
    if (installedReadOwner === 'rust') requireFact(packed.installedBrowserStopOwnership?.selected === true,
      'Browser Stop must be native in the Linux x64 archive');
    if (installedReadOwner === 'rust') requireFact(packed.installedBrowserCloseTabOwnership?.selected === true,
      'Browser Close Tab must be native in the Linux x64 archive');
    if (installedReadOwner === 'rust') requireFact(packed.installedBrowserSnapshotOwnership?.selected === true,
      'Browser Snapshot must be native in the Linux x64 archive');
    if (installedReadOwner === 'rust') requireFact(packed.installedBrowserUploadOwnership?.selected === true,
      'Browser Upload must be native in the Linux x64 archive');
    if (installedReadOwner === 'rust') requireFact(packed.installedInspectSymbolOwnership?.selected === true,
      'Inspect symbol must be native in the Linux x64 archive');
    if (installedReadOwner === 'rust') requireFact(packed.installedInspectTraceOwnership?.selected === true,
      'Inspect trace must be native in the Linux x64 archive');
    if (installedReadOwner === 'rust') requireFact(packed.installedInspectHoverOwnership?.selected === true,
      'Inspect hover must be native in the Linux x64 archive');
    if (installedReadOwner === 'rust') requireFact(packed.installedInspectReferencesOwnership?.selected === true,
      'Inspect references must be native in the Linux x64 archive');
    if (installedReadOwner === 'rust') requireFact(packed.installedDraftPrOwnership?.selected === true,
      'Local PR draft must be native in the Linux x64 archive');
    if (installedReadOwner === 'rust') requireFact(packed.installedPushOwnership?.selected === true,
      'shipping Linux archive must replace the Git Push owner');
    if (installedReadOwner === 'rust') requireFact(packed.installedCommitOwnership?.selected === true,
      'Local commit must be native in the Linux x64 archive');
    if (installedReadOwner === 'rust') requireFact(packed.installedRestoreOwnership?.selected === true,
      'Restore must be native in the Linux x64 archive');
    if (installedReadOwner === 'rust') requireFact(packed.installedEditOwnership?.selected === true,
      'Edit must be native in the Linux x64 archive');
    if (installedReadOwner === 'rust') requireFact(packed.installedInspectDefinitionOwnership?.selected === true,
      'Inspect definition must be native in the Linux x64 archive');
    if (installedReadOwner === 'rust') requireFact(packed.installedInspectImplementationOwnership?.selected === true,
      'Inspect implementation must be native in the Linux x64 archive');
    if (installedReadOwner === 'rust') requireFact(packed.installedInspectImpactOwnership?.selected === true,
      'Inspect impact must be native in the Linux x64 archive');
    if (installedReadOwner === 'rust') requireFact(packed.installedInspectRelatedOwnership?.selected === true,
      'Inspect related must be native in the Linux x64 archive');
    if (installedReadOwner === 'rust') requireFact(packed.installedInspectArchitectureOwnership?.selected === true,
      'Inspect architecture must be native in the Linux x64 archive');
    if (installedReadOwner === 'rust') requireFact(packed.installedComposeOwnership?.selected === true,
      'Compose must be native in the Linux x64 archive');
    if (installedReadOwner === 'rust') requireFact(packed.installedInspectAuditOwnership?.selected === true,
      'Inspect audit must be native in the Linux x64 archive');
    if (installedReadOwner === 'rust') requireFact(packed.installedSemanticSearchOwnership?.selected === true,
      'Semantic search must be native in the Linux x64 archive');
    if (installedReadOwner === 'rust') requireFact(packed.installedInspectReadinessOwnership?.selected === true,
      'Inspect diagnostics readiness must be native in the Linux x64 archive');
    if (installedReadOwner === 'rust') requireFact(packed.installedHttpProbeOwnership?.selected === true,
      'Configured HTTP validation must be native in the Linux x64 archive');
    if (installedReadOwner === 'rust') requireFact(packed.installedChecksOwnership?.selected === true,
      'Validation Checks must be native in the Linux x64 archive');
    if (installedReadOwner === 'rust') requireFact(packed.installedDiagnosticsOwnership?.selected === true,
      'Diagnostics must be native in the Linux x64 archive');
    requireFact(packed.installedProcessListOwnership?.selected === true, 'Process List must be native in the Linux x64 archive');
    requireFact(packed.installedProcessReadOwnership?.selected === true, 'Process Read must be native in the Linux x64 archive');
    requireFact(packed.installedProcessWriteOwnership?.selected === true, 'Process Write must be native in the Linux x64 archive');
    requireFact(packed.installedProcessStartOwnership?.selected === true, 'Process Start must be native in the Linux x64 archive');
    requireFact(packed.installedProcessStopOwnership?.selected === true, 'Process Stop must be native in the Linux x64 archive');
    requireFact(packed.installedGoalStatusOwnership?.selected === true,
      'the normal Linux package must select the canonical Goal Status owner');
    requireFact(packed.installedGoalPauseOwnership?.selected === true,
      'the normal Linux package must select the canonical Goal Pause owner');
    requireFact(packed.installedGoalStopOwnership?.selected === true,
      'the normal Linux package must select the canonical Goal Stop owner');
    requireFact(packed.installedGoalResumeOwnership?.selected === true,
      'the normal Linux package must select the canonical Goal Resume owner');
    requireFact(packed.installedGoalUpdateOwnership?.selected === true,
      'the normal Linux package must select the canonical Goal Update owner');
    requireFact(packed.installedWorkResultOwnership?.selected === true,
      'the normal Linux package must select the canonical Work Result owner');
    requireFact(packed.installedWorkStatusOwnership?.selected === true,
      'the normal Linux package must select the canonical Work Status owner');
    requireFact(packed.installedWorkBeginOwnership?.selected === true,
      'the normal Linux package must select the canonical Work Begin owner');
    requireFact(packed.installedWorkPlanOwnership?.selected === true,
      'the normal Linux package must select the canonical Work Plan owner');
    requireFact(packed.installedWorkContextOwnership?.selected === true,
      'the normal Linux package must select the canonical Work Context owner');
    requireFact(packed.installedWorkStopOwnership?.selected === true,
      'the normal Linux package must select the canonical Work Stop owner');
    requireFact(packed.installedWorkCancelOwnership?.selected === true,
      'the normal Linux package must select the canonical Work Cancel owner');
    requireFact(packed.installedWorkFinishOwnership?.selected === true,
      'the normal Linux package must select the canonical Work Finish owner');
    requireFact(packed.installedWorkHistoryOwnership?.selected === true,
      'the normal Linux package must select the canonical Work History owner');
    requireFact(packed.installedSearchOwnership?.selected === true && !packed.searchRankingWasm,
      'the normal Linux x64 archive must contain only the canonical text Search owner');
    requireFact(packed.installedReplayOwnership?.selected === true && !packed.reviewReplayWasm,
      'the normal Linux x64 archive must contain only the canonical Replay owner');
    if (installedReadOwner === 'rust') requireFact(packed.workspaceQueueWasm?.abiVersion === 1,
      'the selected Linux x64 archive must seal its Rust workspace queue');
    if (installedReadOwner === 'rust') requireFact(packed.publicToolCatalogWasm?.abiVersion === 1,
      'the selected Linux x64 archive must seal its exact Rust public tool catalog');
    if (installedReadOwner === 'rust') requireFact(packed.localMcpBearerWasm?.abiVersion === 1,
      'the selected Linux x64 archive must seal its configured local MCP bearer owner');
    const { nativeRead, nativeAction } = packed;
    const expectedPack = path.join(stage, `${PACKAGE}-${version}.tgz`);
    requireFact(packed.name === PACKAGE && packed.version === version && packed.artifactPath === expectedPack,
      'unexpected package output');
    for (const [member, name, protocol] of [[nativeRead, 'relai-mcp-read', 6], [nativeAction, 'relai-mcp', 2]]) {
      requireFact(member?.platform === 'linux' && member.arch === 'x64' && member.binary === name
        && member.schemaVersion === 1 && member.protocol === protocol
        && /^[a-f0-9]{64}$/.test(member.sha256) && Number.isSafeInteger(member.size) && member.size > 0,
      `required native receipt missing or invalid: ${name}`);
    }

    const sha256 = createHash('sha256');
    const sha512 = createHash('sha512');
    let size = 0;
    for await (const chunk of fs.createReadStream(expectedPack)) {
      size += chunk.length;
      sha256.update(chunk);
      sha512.update(chunk);
    }
    requireFact(size > 0 && size === packed.size && packed.integrity === `sha512-${sha512.digest('base64')}`,
      'packaged archive does not match npm size and integrity');
    const receipt = { artifactPath, filename, version, size, sha256: sha256.digest('hex'), nativeRead, nativeAction,
      ...(packed.workspaceQueueWasm ? { workspaceQueueWasm: packed.workspaceQueueWasm } : {}),
      ...(packed.publicToolCatalogWasm ? { publicToolCatalogWasm: packed.publicToolCatalogWasm } : {}),
      ...(packed.localMcpBearerWasm ? { localMcpBearerWasm: packed.localMcpBearerWasm } : {}),
      ...(packed.installedReplayOwnership ? { installedReplayOwnership: packed.installedReplayOwnership } : {}),
      ...(packed.installedSnapshotOwnership ? { installedSnapshotOwnership: packed.installedSnapshotOwnership } : {}),
      installedProcessListOwnership:packed.installedProcessListOwnership,
      installedProcessReadOwnership:packed.installedProcessReadOwnership,
      installedProcessWriteOwnership:packed.installedProcessWriteOwnership,
      installedProcessStartOwnership:packed.installedProcessStartOwnership,
      installedProcessStopOwnership:packed.installedProcessStopOwnership,
      installedGoalStatusOwnership:packed.installedGoalStatusOwnership,
      installedGoalPauseOwnership:packed.installedGoalPauseOwnership,
      installedGoalStopOwnership:packed.installedGoalStopOwnership,
      installedGoalResumeOwnership:packed.installedGoalResumeOwnership,
      installedGoalUpdateOwnership:packed.installedGoalUpdateOwnership,
      installedWorkHistoryOwnership:packed.installedWorkHistoryOwnership,
      installedWorkResultOwnership:packed.installedWorkResultOwnership,
      installedWorkStatusOwnership:packed.installedWorkStatusOwnership,
      installedWorkBeginOwnership:packed.installedWorkBeginOwnership,
      installedWorkPlanOwnership:packed.installedWorkPlanOwnership,
      installedWorkContextOwnership:packed.installedWorkContextOwnership,
      installedWorkStopOwnership:packed.installedWorkStopOwnership,
      installedWorkCancelOwnership:packed.installedWorkCancelOwnership,
      installedWorkFinishOwnership:packed.installedWorkFinishOwnership,
      installedSearchOwnership:packed.installedSearchOwnership,
      installedExecOwnership: packed.installedExecOwnership,
      ...(packed.installedComputerStatusOwnership ? {installedComputerStatusOwnership:packed.installedComputerStatusOwnership} : {}),
      ...(packed.installedComputerDisplaysOwnership ? {installedComputerDisplaysOwnership:packed.installedComputerDisplaysOwnership} : {}),
      ...(packed.installedComputerBatchOwnership ? {installedComputerBatchOwnership:packed.installedComputerBatchOwnership} : {}),
      ...(packed.installedUiStopOwnership ? {installedUiStopOwnership:packed.installedUiStopOwnership} : {}),
      ...(packed.installedBrowserStartOwnership ? {installedBrowserStartOwnership:packed.installedBrowserStartOwnership} : {}),
      ...(packed.installedBrowserDownloadOwnership ? {installedBrowserDownloadOwnership:packed.installedBrowserDownloadOwnership} : {}),
      ...(packed.installedBrowserScreenshotOwnership ? {installedBrowserScreenshotOwnership:packed.installedBrowserScreenshotOwnership} : {}),
      ...(packed.installedBrowserStatusOwnership ? {installedBrowserStatusOwnership:packed.installedBrowserStatusOwnership} : {}),
      ...(packed.installedBrowserInteractOwnership ? {installedBrowserInteractOwnership:packed.installedBrowserInteractOwnership} : {}),
      ...(packed.installedBrowserTabsOwnership ? {installedBrowserTabsOwnership:packed.installedBrowserTabsOwnership} : {}),
      ...(packed.installedBrowserOpenTabOwnership ? {installedBrowserOpenTabOwnership:packed.installedBrowserOpenTabOwnership} : {}),
      ...(packed.installedBrowserStopOwnership ? {installedBrowserStopOwnership:packed.installedBrowserStopOwnership} : {}),
      ...(packed.installedBrowserCloseTabOwnership ? {installedBrowserCloseTabOwnership:packed.installedBrowserCloseTabOwnership} : {}),
      ...(packed.installedBrowserHandoffOwnership ? {installedBrowserHandoffOwnership:packed.installedBrowserHandoffOwnership} : {}),
      ...(packed.installedBrowserNavigateOwnership ? {installedBrowserNavigateOwnership:packed.installedBrowserNavigateOwnership} : {}),
      ...(packed.installedBrowserSnapshotOwnership ? {installedBrowserSnapshotOwnership:packed.installedBrowserSnapshotOwnership} : {}),
      ...(packed.installedBrowserResumeOwnership ? {installedBrowserResumeOwnership:packed.installedBrowserResumeOwnership} : {}),
      ...(packed.installedBrowserUploadOwnership ? {installedBrowserUploadOwnership:packed.installedBrowserUploadOwnership} : {}),
      ...(packed.installedInspectSymbolOwnership ? {installedInspectSymbolOwnership:packed.installedInspectSymbolOwnership} : {}),
      ...(packed.installedInspectTraceOwnership ? {installedInspectTraceOwnership:packed.installedInspectTraceOwnership} : {}),
      ...(packed.installedInspectHoverOwnership ? {installedInspectHoverOwnership:packed.installedInspectHoverOwnership} : {}),
      ...(packed.installedInspectReferencesOwnership ? {installedInspectReferencesOwnership:packed.installedInspectReferencesOwnership} : {}),
      ...(packed.installedDraftPrOwnership ? {installedDraftPrOwnership:packed.installedDraftPrOwnership} : {}),
      ...(packed.installedPushOwnership ? {installedPushOwnership:packed.installedPushOwnership} : {}),
      ...(packed.installedCommitOwnership ? {installedCommitOwnership:packed.installedCommitOwnership} : {}),
      ...(packed.installedRestoreOwnership ? {installedRestoreOwnership:packed.installedRestoreOwnership} : {}),
      ...(packed.installedEditOwnership ? {installedEditOwnership:packed.installedEditOwnership} : {}),
      ...(packed.installedInspectDefinitionOwnership ? {installedInspectDefinitionOwnership:packed.installedInspectDefinitionOwnership} : {}),
      ...(packed.installedInspectImplementationOwnership ? {installedInspectImplementationOwnership:packed.installedInspectImplementationOwnership} : {}),
      ...(packed.installedInspectImpactOwnership ? {installedInspectImpactOwnership:packed.installedInspectImpactOwnership} : {}),
      ...(packed.installedInspectRelatedOwnership ? {installedInspectRelatedOwnership:packed.installedInspectRelatedOwnership} : {}),
      ...(packed.installedInspectArchitectureOwnership ? {installedInspectArchitectureOwnership:packed.installedInspectArchitectureOwnership} : {}),
      ...(packed.installedComposeOwnership ? {installedComposeOwnership:packed.installedComposeOwnership} : {}),
      ...(packed.installedInspectAuditOwnership ? {installedInspectAuditOwnership:packed.installedInspectAuditOwnership} : {}),
      ...(packed.installedSemanticSearchOwnership ? {installedSemanticSearchOwnership:packed.installedSemanticSearchOwnership} : {}),
      ...(packed.installedInspectReadinessOwnership ? {installedInspectReadinessOwnership:packed.installedInspectReadinessOwnership} : {}),
      ...(packed.installedHttpProbeOwnership ? {installedHttpProbeOwnership:packed.installedHttpProbeOwnership} : {}),
      ...(packed.installedChecksOwnership ? {installedChecksOwnership:packed.installedChecksOwnership} : {}),
      ...(packed.installedDiagnosticsOwnership ? {installedDiagnosticsOwnership:packed.installedDiagnosticsOwnership} : {}),
      ...(packed.installedReadOwnership ? { installedReadOwnership: packed.installedReadOwnership } : {}) };
    // Publish only within this caller-owned directory. A hardlink provides
    // atomic no-overwrite even if another packaging job won the name after our check.
    fs.linkSync(expectedPack, artifactPath);
    return receipt;
  } finally {
    fs.rmSync(stage, { recursive: true });
  }
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try {
    console.log(JSON.stringify(await packLinuxStdioRelease(parseArgs(process.argv.slice(2)))));
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    process.exitCode = 1;
  }
}

export { packLinuxStdioRelease };
