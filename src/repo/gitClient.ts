import * as path from 'node:path';
import type { simpleGit as SimpleGitFactory, SimpleGit } from 'simple-git';
import { resolveGitExecutable } from '../gitExecutable.js';

type GitClientOptions = {
  readonly signal?: AbortSignal;
  readonly timeoutMs?: number;
};

function createGitClient(simpleGit: typeof SimpleGitFactory, baseDir: string, options: GitClientOptions): SimpleGit {
  const timeoutMs = boundedTimeout(options.timeoutMs, 30_000);
  const resolvedBinary = resolveGitExecutable();
  const pathLookup = !resolvedBinary || gitExecutableIsOnPath(resolvedBinary);
  return simpleGit({
    baseDir,
    binary: pathLookup ? 'git' : resolvedBinary,
    maxConcurrentProcesses: 1,
    trimmed: false,
    ...(options.signal ? { abort: options.signal } : {}),
    ...(!pathLookup ? { unsafe: { allowUnsafeCustomBinary: true } } : {}),
    timeout: { block: timeoutMs, stdOut: false, stdErr: false }
  });
}

async function checkGitRepository(baseDir: string, options: GitClientOptions = {}): Promise<boolean> {
  const { simpleGit } = await import('simple-git');
  options.signal?.throwIfAborted();
  return createGitClient(simpleGit, baseDir, options).checkIsRepo();
}

function gitExecutableIsOnPath(executable: string): boolean {
  const resolved = path.resolve(executable);
  return String(process.env.PATH || '')
    .split(path.delimiter)
    .filter(Boolean)
    .some(directory => path.resolve(directory, path.basename(executable)) === resolved);
}

function boundedTimeout(value: unknown, fallback: number): number {
  const number = Number(value);
  if (!Number.isFinite(number) || number <= 0) return fallback;
  return Math.min(86_400_000, Math.max(1000, Math.floor(number)));
}

export { checkGitRepository };
export { readGitStatus } from './gitObservation.js';
