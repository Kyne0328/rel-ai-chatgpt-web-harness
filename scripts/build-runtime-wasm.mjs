import path from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  buildDiagnosticsPresentationWasm, buildExactReplaceWasm,
  buildReviewReplayWasm, REVIEW_REPLAY_WASM_PATH, MAX_REVIEW_REPLAY_WASM_BYTES,
  buildGitStatusWasm, GIT_STATUS_WASM_PATH, MAX_GIT_STATUS_WASM_BYTES,
  buildSnapshotWasm, SNAPSHOT_WASM_PATH, MAX_SNAPSHOT_WASM_BYTES,
  buildProcessListWasm, PROCESS_LIST_WASM_PATH, MAX_PROCESS_LIST_WASM_BYTES,
  buildReadSelectionWasm, buildReviewPresentationWasm, buildWorkHistoryWasm, buildTunnelRecoveryWasm,
  TUNNEL_RECOVERY_WASM_PATH, DIAGNOSTICS_WASM_PATH, EXACT_REPLACE_WASM_PATH, READ_SELECTION_WASM_PATH,
  MAX_WORK_HISTORY_WASM_BYTES, MAX_REVIEW_PRESENTATION_WASM_BYTES, MAX_DIAGNOSTICS_PRESENTATION_WASM_BYTES,
  MAX_EXACT_REPLACE_WASM_BYTES, MAX_READ_SELECTION_WASM_BYTES, WORK_HISTORY_WASM_PATH, WORK_REVIEW_WASM_PATH,
  buildSearchRankingWasm, SEARCH_RANKING_WASM_PATH, MAX_SEARCH_RANKING_WASM_BYTES,
  buildWorkspaceQueueWasm, WORKSPACE_QUEUE_WASM_PATH, MAX_WORKSPACE_QUEUE_WASM_BYTES
} from './build-work-history-wasm.mjs';

// An installed MCP needs all the common projections, not the desktop-only window and tunnel modules.
const common = [
  ['workHistoryWasm', WORK_HISTORY_WASM_PATH, 'Work History', buildWorkHistoryWasm, MAX_WORK_HISTORY_WASM_BYTES],
  ['reviewPresentationWasm', WORK_REVIEW_WASM_PATH, 'Git Review', buildReviewPresentationWasm, MAX_REVIEW_PRESENTATION_WASM_BYTES],
  ['diagnosticsPresentationWasm', DIAGNOSTICS_WASM_PATH, 'Diagnostics', buildDiagnosticsPresentationWasm, MAX_DIAGNOSTICS_PRESENTATION_WASM_BYTES],
  ['exactReplaceWasm', EXACT_REPLACE_WASM_PATH, 'Exact Replace', buildExactReplaceWasm, MAX_EXACT_REPLACE_WASM_BYTES],
  ['readSelectionWasm', READ_SELECTION_WASM_PATH, 'Read Selection', buildReadSelectionWasm, MAX_READ_SELECTION_WASM_BYTES],
  ['snapshotWasm', SNAPSHOT_WASM_PATH, 'Snapshot', buildSnapshotWasm, MAX_SNAPSHOT_WASM_BYTES],
  ['processListWasm', PROCESS_LIST_WASM_PATH, 'Process List', buildProcessListWasm, MAX_PROCESS_LIST_WASM_BYTES],
  ['searchRankingWasm', SEARCH_RANKING_WASM_PATH, 'Search Ranking', buildSearchRankingWasm, MAX_SEARCH_RANKING_WASM_BYTES],
  ['reviewReplayWasm', REVIEW_REPLAY_WASM_PATH, 'Review Replay', buildReviewReplayWasm, MAX_REVIEW_REPLAY_WASM_BYTES],
  ['gitStatusWasm', GIT_STATUS_WASM_PATH, 'Git Status', buildGitStatusWasm, MAX_GIT_STATUS_WASM_BYTES]
];
const desktop = [...common,
  ['tunnelRecoveryWasm', TUNNEL_RECOVERY_WASM_PATH, 'Tunnel Recovery', buildTunnelRecoveryWasm]
];

export const desktopWasmPaths = desktop.map(([, assetPath]) => assetPath);
export function buildRuntimeWasm(target, options) {
  if (!['mcp', 'desktop'].includes(target)) throw new Error('Expected an explicit mcp or desktop build target.');
  const selectedRead = options?.installedReadOwner === 'rust';
  if (options?.installedReadOwner !== undefined && (!selectedRead || target !== 'mcp'
    || process.platform !== 'linux' || process.arch !== 'x64')) {
    throw new Error('Read projection omission requires an explicit Linux x64 npm Rust Read owner.');
  }
  const selectedReplay = options?.installedReplayOwner === 'rust';
  if (options?.installedReplayOwner !== undefined && (!selectedReplay || target !== 'mcp'
    || process.platform !== 'linux' || process.arch !== 'x64')) {
    throw new Error('Replay projection omission requires the sealed Linux x64 npm Replay owner.');
  }
  const selectedSearch = options?.installedSearchOwner === 'rust';
  if (options?.installedSearchOwner !== undefined && (!selectedSearch || target !== 'mcp'
    || process.platform !== 'linux' || process.arch !== 'x64')) {
    throw new Error('Search ranking omission requires an explicit Linux x64 npm Rust Search owner.');
  }
  const members = target === 'desktop' ? desktop : selectedRead ? [...common,
    ['workspaceQueueWasm', WORKSPACE_QUEUE_WASM_PATH, 'Workspace Queue', buildWorkspaceQueueWasm, MAX_WORKSPACE_QUEUE_WASM_BYTES]
  ] : common;
  const buildOptions = selectedRead || selectedSearch || selectedReplay ? { ...options } : options;
  if (selectedReplay) delete buildOptions.installedReplayOwner;
  if (selectedSearch) delete buildOptions.installedSearchOwner;
  if (selectedRead) delete buildOptions.installedReadOwner;
  return Object.fromEntries(members.filter(([key]) => (!selectedRead || key !== 'readSelectionWasm')
    && (!selectedSearch || key !== 'searchRankingWasm')
    && (!selectedReplay || key !== 'reviewReplayWasm'))
    .map(([key, , label, build, cap]) => {
      const receipt = build(buildOptions);
      return [key, { ...receipt, label, cap }];
    }));
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  if (process.argv.length !== 3) throw new Error('Usage: node scripts/build-runtime-wasm.mjs mcp|desktop');
  console.log(JSON.stringify(buildRuntimeWasm(process.argv[2])));
}
