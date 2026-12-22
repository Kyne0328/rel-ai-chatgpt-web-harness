import type { runProcess, runReadOnlyProcess } from '../process.ts';

export function readLegacyCommitIndexLocation(
  cwd: string,
  config: Parameters<typeof runReadOnlyProcess>[3],
  timeout: number,
  signal?: AbortSignal,
): ReturnType<typeof runReadOnlyProcess>;

export function runLegacyCommitCommand(input: {
  workspace: { path: string };
  config: Parameters<typeof runProcess>[3];
  verb: 'add' | 'staged' | 'record' | 'reset-selected';
  selected: readonly string[];
  addAll: boolean;
  message: string;
  options: NonNullable<Parameters<typeof runProcess>[2]>;
  markAttempted: () => void;
}): ReturnType<typeof runProcess>;
