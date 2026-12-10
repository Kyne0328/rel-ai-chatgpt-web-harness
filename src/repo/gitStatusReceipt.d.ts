import type { GitStatusEntry, GitStatusOwner, ParsedGitStatus } from './gitStatus.ts';

type OwnedEntry = GitStatusEntry & { readonly owner: GitStatusOwner };

type OwnershipFacts = Pick<ParsedGitStatus, 'branchRaw' | 'branch' | 'aheadBehind' | 'unborn'> & {
  entries: OwnedEntry[];
  sessionTouched: string[];
  sessionChanged: string[];
  baselineChanged: string[];
  untrackedSession: string[];
  untrackedBaseline: string[];
  baselineSource: 'session' | null;
};

type RepositoryReceipt = Pick<ParsedGitStatus, 'branch' | 'aheadBehind' | 'unborn' | 'repositoryHead'> & {
  ok: boolean;
  workspace: string;
  status: string;
  statusEntries: OwnedEntry[];
  changedFiles: string[];
  untrackedFiles: string[];
  sessionChangedFiles: string[];
  baselineChangedFiles: string[];
  untrackedSessionFiles: string[];
  untrackedBaselineFiles: string[];
  baselineSource?: 'session';
  stderr?: string;
};

export function gitStatusReceiptBudget(value: unknown): number;
export function makeGitStatusReceipt(input: {
  workspace: { alias: string };
  parsed: Pick<ParsedGitStatus, 'repositoryHead'>;
  ownership: OwnershipFacts;
  maxBytes: number;
  taskScoped: boolean;
  statusError: string;
}): RepositoryReceipt;
export function formatGitStatusReceipt(parts: Iterable<string>, cap: number, newline: boolean, label: string): string;
