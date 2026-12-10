// Host evidence adapter for the ordinary Snapshot. The workspace was admitted
// by the tool handler; the Rust plan cannot choose a root or open paths.
import { discoverCommands } from '../commandDiscovery.js';
import { summarizeOperations } from '../journal.js';
import { resolvePolicy } from '../policyResolver.js';
import { readProjectInstructions } from '../projectInstructions.js';
import { readGitObservation } from '../repo/gitObservation.js';
import { classifyStatusOwnership } from '../repo/gitOps.js';
import { discoverSkillInventory } from '../skillDiscovery.js';
import { discoverRepositoryTopology } from '../workflow/topology.js';
import { collectWorkspaceTextFiles } from '../workspaceSources.js';
import { readSnapshotManifests } from './snapshotManifests.js';
import { finishStockSnapshot, planStockSnapshot } from './snapshotProjection.js';
import { workspaceWriteGuidance } from './writeGuidance.js';

export async function repoSnapshot(workspace, config, args = {}, context = {}) {
  context.signal?.throwIfAborted?.();
  const policy = resolvePolicy(workspace, config || {});
  const plan = planStockSnapshot(workspace.context?.snapshotMaxFiles, args.maxEntries,
    policy.sessionActive === true, config);
  // Overlap the existing bounded Git observation with synchronous host reads.
  const gitSummary = observeGitSummary(workspace, config, plan.gitPathLimit);
  const tree = collectWorkspaceTextFiles(workspace, { maxEntries: plan.maxEntries });
  const manifestContents = readSnapshotManifests(workspace.path);
  const topology = discoverRepositoryTopology(workspace.path);
  const discoveredCommands = discoverCommands(workspace.path, { topology });
  const projectInstructions = readProjectInstructions(workspace, { targetPath: args.instructionPath });
  const { skills, discovery: skillDiscovery } = discoverSkillInventory(workspace,
    { config, signal: context.signal, deadlineAt: context.deadlineAtMs });
  const git = await gitSummary;
  context.signal?.throwIfAborted?.();
  return finishStockSnapshot(plan, args.includeFiles === true, tree.truncated, {
    workspace: workspace.alias,
    root: workspace.path,
    manifestContents,
    discoveredCommands,
    projectInstructions,
    skills,
    skillDiscovery,
    files: tree.files,
    skipped: tree.skipped,
    git,
    writeGuidance: workspaceWriteGuidance(),
    operationJournal: summarizeOperations(config, workspace, args.journalLimit || plan.journalLimit)
  });
}

async function observeGitSummary(workspace, config, pathLimit) {
  try {
    const stat = await readGitObservation(workspace.path, config, { coalesce: true });
    if (stat.exitCode !== 0 || stat.stdoutTruncated) return null;
    const ownership = classifyStatusOwnership(workspace, config, stat.stdout || '');
    return {
      branch: ownership.branch,
      aheadBehind: ownership.aheadBehind,
      unborn: ownership.unborn,
      dirtyFiles: ownership.entries.length,
      ...(ownership.entries.length ? { changedFiles: ownership.entries.slice(0, pathLimit).map(entry => entry.path) } : {})
    };
  } catch {
    return null;
  }
}
