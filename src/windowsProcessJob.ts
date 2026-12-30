import * as crypto from 'node:crypto';
import * as fs from 'node:fs';
import * as path from 'node:path';
import { fileURLToPath } from 'node:url';
import { makeProcessEnvironment } from './processEnvironment.js';
import { getStateDir } from './statePaths.js';
import { readWindowsProcessJobArtifacts } from './windowsProcessJobArtifacts.js';
import { execFile, spawn, type ChildProcessWithoutNullStreams } from 'node:child_process';
import { setTimeout as delay } from 'node:timers/promises';
import { promisify } from 'node:util';
import { prepareWslExecutionScope } from './wslExecutionScope.js';
const execFileAsync = promisify(execFile);

const HELPER = fileURLToPath(new URL('./windows-process-job.ps1', import.meta.url));
const RECEIPT_LIMIT = 16 * 1024;
const PROTOCOL = 1;
const READ_TURN = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/;
const GATED_READ_CONTROLLERS = new WeakMap<WindowsProcessJob, {
  requestId: string; challenge: string | null; stopped: boolean;
  scratch: fs.BigIntStats; request: fs.BigIntStats;
}>();

interface WindowsJobReceipt {
  readonly protocol: number;
  readonly final?: boolean;
  readonly nonce: string;
  readonly helperPid: number;
  readonly rootPid?: number;
  readonly rootCreationIdentity?: string;
  readonly rootExitCode?: number;
  readonly rootExited?: boolean;
  readonly installedReadTurn?: string;
  readonly readChallenge?: string;
  readonly activeProcesses?: number;
  readonly jobComplete?: boolean;
  readonly cleanupConfirmed?: boolean;
  readonly commandStarted?: boolean;
  readonly startupFailedBeforeCommand?: boolean;
  readonly stopReason?: string;
  readonly error?: string;
  readonly jobName?: string;
  readonly killOnClose?: boolean;
  readonly outputError?: string;
  readonly stdoutBytes?: string;
  readonly stderrBytes?: string;
}

function completedNativeJob(receipt: WindowsJobReceipt | null): boolean {
  return receipt?.final === true && receipt.jobComplete === true && receipt.cleanupConfirmed === true
    && receipt.activeProcesses === 0
    && ((receipt.commandStarted === true && receipt.rootExited === true)
      || (receipt.commandStarted === false && receipt.startupFailedBeforeCommand === true));
}

interface JobInput {
  readonly executable: string;
  readonly args: readonly string[];
  readonly cwd?: string;
  readonly env: Record<string, string | undefined>;
  readonly shellCommand?: string;
  readonly durableOutput?: boolean;
  readonly consoleMode?: 'hidden' | 'inherit';
}

interface NormalizedCommand {
  readonly file: string;
  readonly commandArguments: string[];
  readonly options: { readonly argv0?: string; readonly windowsVerbatimArguments?: boolean };
}
type ExecaNormalizer = (file: string, args: readonly string[], options: Record<string, unknown>) => NormalizedCommand;
let normalizerPromise: Promise<ExecaNormalizer> | null = null;

async function execaNormalizer(): Promise<ExecaNormalizer> {
  normalizerPromise ||= (async () => {
    // Execa 10 does not export its Windows normalizer publicly. This guarded
    // adapter reuses the shipped parser; do not duplicate batch/shebang escaping.
    const root = new URL('.', import.meta.resolve('execa'));
    const manifest = JSON.parse(fs.readFileSync(new URL('package.json', root), 'utf8')) as { version?: string };
    if (!/^10\./.test(String(manifest.version || ''))) throw new Error('Unsupported Execa version for native Windows job launch.');
    const module = await import(new URL('lib/arguments/options.js', root).href) as { normalizeOptions?: ExecaNormalizer };
    if (typeof module.normalizeOptions !== 'function') throw new Error('Execa Windows normalization is unavailable.');
    return module.normalizeOptions;
  })();
  return normalizerPromise;
}

function absoluteNativeExecutable(file: string): string {
  if (path.isAbsolute(file)) return file;
  if (/^cmd(?:\.exe)?$/i.test(file)) return path.join(process.env.SystemRoot || 'C:\\Windows', 'System32', 'cmd.exe');
  throw new Error('Windows job normalization did not resolve an absolute executable.');
}

function readSmallJson(file: string, limit = RECEIPT_LIMIT): Record<string, unknown> | null {
  try {
    const fd = fs.openSync(file, 'r');
    try {
      const buffer = Buffer.alloc(limit + 1);
      const bytes = fs.readSync(fd, buffer, 0, buffer.length, 0);
      if (bytes > limit) return null;
      const value: unknown = JSON.parse(buffer.subarray(0, bytes).toString('utf8').replace(/^\uFEFF/, ''));
      return value && typeof value === 'object' && !Array.isArray(value) ? value as Record<string, unknown> : null;
    } finally { fs.closeSync(fd); }
  } catch { return null; }
}

function writeControl(file: string, value: object): void {
  const temporary = file + '.' + crypto.randomBytes(8).toString('hex');
  try {
    fs.writeFileSync(temporary, JSON.stringify(value), { flag: 'wx', mode: 0o600 });
    fs.renameSync(temporary, file);
  } finally { try { fs.rmSync(temporary, { force: true }); } catch {} }
}

export class WindowsProcessJob {
  readonly executable: string;
  readonly args: string[];
  readonly directory: string;
  readonly environment: Record<string, string | undefined>;
  // PowerShell 5 exits before executing -File with DETACHED_PROCESS. The
  // native companion supports detachment; fallback ownership is still safely
  // recoverable through the same named job if its console host disappears.
  readonly detached: boolean = false;
  private readonly nonce: string;
  private helperPid = 0;
  private completedReceipt: WindowsJobReceipt | null = null;

  constructor(directory: string, nonce: string, env?: Record<string, string | undefined>, installedReadTurn?: string) {
    const root = process.env.SystemRoot || process.env.WINDIR || 'C:\\Windows';
    this.executable = path.join(root, 'System32', 'WindowsPowerShell', 'v1.0', 'powershell.exe');
    this.environment = {};
    if (env !== undefined) {
      const targetEnvironment = { ...env };
      if (process.env.NODE_V8_COVERAGE && !Object.hasOwn(env, 'NODE_V8_COVERAGE')) targetEnvironment.NODE_V8_COVERAGE = process.env.NODE_V8_COVERAGE;
      const seen = new Set<string>();
      const entries: [string, string][] = [];
      for (const key of Object.keys(targetEnvironment).sort()) {
        const value = targetEnvironment[key];
        if (seen.has(key.toUpperCase())) continue;
        seen.add(key.toUpperCase());
        if (value === undefined) continue;
        if (!key || key.includes('=') || key.includes('\0') || value.includes('\0')) throw new Error('Invalid Windows target environment.');
        entries.push([key, value]);
      }
      // Match libuv's Windows required-variable fallback after Node's
      // case-insensitive key selection. Explicit empty values stay empty.
      const present = new Set(entries.map(([key]) => key.toUpperCase()));
      for (const key of ['HOMEDRIVE', 'HOMEPATH', 'LOGONSERVER', 'PATH', 'SYSTEMDRIVE', 'SYSTEMROOT', 'TEMP', 'USERDOMAIN', 'USERNAME', 'USERPROFILE', 'WINDIR']) {
        if (present.has(key)) continue;
        const hostKey = Object.keys(process.env).sort().find(name => name.toUpperCase() === key);
        const value = hostKey === undefined ? undefined : process.env[hostKey];
        if (value !== undefined) entries.push([key, value]);
      }
      const payload = JSON.stringify({ protocol: PROTOCOL, nonce, entries });
      if (payload.length > 24000) throw new Error('Windows target environment exceeds the 24000-character protected transport limit.');
      // Caller values only enter the in-memory payload. The trusted controller
      // starts with the host's filtered environment, never caller startup settings.
      // Windows PowerShell needs its own Utility module for New-Object and
      // ConvertTo-Json before it can publish even the first private receipt.
      const controller = makeProcessEnvironment({});
      if (process.platform === 'win32') controller.PSModulePath = path.join(path.dirname(this.executable), 'Modules');
      this.environment = { ...controller, ['REL_AI_JOB_ENV_' + nonce]: payload };
    }
    this.directory = directory;
    this.nonce = nonce;
    this.args = ['-NoLogo', '-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass', '-File', HELPER,
      '-RequestPath', path.join(directory, 'request.json'), '-ReceiptPath', path.join(directory, 'receipt.json'),
      '-ControlPath', path.join(directory, 'control.json')];
    // Imported job records can still be read on another OS, but only a
    // Windows launch can use or needs to measure the companion or fallback.
    if (process.platform !== 'win32' || installedReadTurn !== undefined) return;
    try {
      // Fixed shipped companion only; stale/missing artifacts use trusted source.
      const artifacts = readWindowsProcessJobArtifacts(path.dirname(HELPER));
      if (artifacts.proof.companion.runtime === 'nativeaot-win-x64' && process.arch !== 'x64')
        throw new Error('Native Windows companion architecture is unavailable.');
      this.executable = artifacts.executable;
      this.args = this.args.slice(this.args.indexOf('-RequestPath'));
      this.detached = true;
    } catch { /* PowerShell compiles or loads the source-pinned owner. */ }
  }

  ownershipReference(): { directory: string; nonce: string } {
    return { directory: this.directory, nonce: this.nonce };
  }

  hasQueryableIdentity(): boolean {
    const receipt = this.receipt();
    return receipt?.jobName === 'Local\\RelAiJob-' + this.nonce && receipt.killOnClose === true;
  }

  async inspect(): Promise<{ status: 'running' | 'stopped' | 'unknown'; reason: string }> {
    if (this.outcome().exited) return { status: 'stopped', reason: 'verified-native-receipt' };
    const receipt = this.receipt();
    const name = 'Local\\RelAiJob-' + this.nonce;
    if (!receipt || !this.hasQueryableIdentity())
      return { status: 'unknown', reason: 'The original controller did not retain a queryable Windows job identity.' };
    try {
      const args = path.extname(this.executable).toLowerCase() === '.exe' && !this.args.includes('-File')
        ? ['-InspectJob', name]
        : [...this.args.slice(0, this.args.indexOf('-RequestPath')), '-InspectJob', name];
      const env = { ...makeProcessEnvironment({}) };
      for (const key of Object.keys(env)) if (key.toLowerCase() === 'psmodulepath') delete env[key];
      const { stdout } = await execFileAsync(this.executable, args, { env, windowsHide: true, encoding: 'utf8', timeout: 5000, maxBuffer: 4096 });
      const observed = JSON.parse(stdout);
      if (observed.protocol !== PROTOCOL || observed.jobName !== name || !Number.isSafeInteger(observed.activeProcesses)
        || observed.activeProcesses < -1) throw new Error('Invalid Windows job inspection response.');
      if (observed.activeProcesses === 0 && receipt.commandStarted !== true)
        return { status: 'unknown', reason: 'The controller has not yet published command admission; an empty job may still receive its root process.' };
      return { status: observed.activeProcesses > 0 ? 'running' : 'stopped',
        reason: observed.activeProcesses === -1 ? 'verified-native-job-destroyed' : 'verified-native-job-membership' };
    } catch (error) {
      return { status: 'unknown', reason: `Windows job inspection failed: ${error instanceof Error ? error.message : String(error)}` };
    }
  }

  bind(pid: number | null | undefined): void {
    const helperPid = Number(pid) || 0;
    if (helperPid !== this.helperPid) this.completedReceipt = null;
    this.helperPid = helperPid;
  }

  receipt(): WindowsJobReceipt | null {
    // Final native-zero proof is immutable for this nonce/helper identity.
    // Keep it when our own cleanup removes the receipt during a concurrent stop.
    if (this.completedReceipt) return this.completedReceipt;
    const value = readSmallJson(path.join(this.directory, 'receipt.json'));
    if (!value || value.protocol !== PROTOCOL || value.nonce !== this.nonce
      || !Number.isSafeInteger(value.helperPid) || Number(value.helperPid) <= 0
      || this.helperPid <= 0 || value.helperPid !== this.helperPid) return null;
    const receipt = value as unknown as WindowsJobReceipt;
    if (completedNativeJob(receipt)) this.completedReceipt = Object.freeze({ ...receipt });
    return this.completedReceipt || receipt;
  }

  /** Correlate the exact owned, still-empty Job. This is not effect admission. */
  continueInstalledRead(requestId: string): boolean {
    const gate = GATED_READ_CONTROLLERS.get(this);
    if (!gate || gate.requestId !== requestId || gate.stopped || gate.challenge !== null) return false;
    const receipt = this.receipt();
    if (receipt?.installedReadTurn !== gate.requestId || receipt.final !== false
      || receipt.killOnClose !== true || receipt.jobName !== 'Local\\RelAiJob-' + this.nonce
      || receipt.commandStarted !== false || receipt.rootPid !== 0 || receipt.activeProcesses !== 0
      || typeof receipt.readChallenge !== 'string' || receipt.readChallenge.length !== 32
      || !/^[0-9a-f]{32}$/.test(receipt.readChallenge)) return false;
    gate.challenge = receipt.readChallenge;
    writeControl(path.join(this.directory, 'read-continue.json'), {
      protocol:PROTOCOL, nonce:this.nonce, requestId, challenge:receipt.readChallenge, action:'continue'
    });
    return true;
  }

  /** Non-final, still-active, or unsignalled roots cannot prove a safe release. */
  installedReadJobDrained(requestId: string): boolean {
    const gate = GATED_READ_CONTROLLERS.get(this);
    const r = this.receipt();
    if (gate?.requestId !== requestId || !r || !completedNativeJob(r)) return false;
    const neverSpawned = r.rootPid === 0 && r.commandStarted === false && r.startupFailedBeforeCommand === true;
    if (gate.challenge === null) return neverSpawned;
    return r.installedReadTurn === requestId && r.readChallenge === gate.challenge
      && r.killOnClose === true && r.jobName === 'Local\\RelAiJob-' + this.nonce
      && (neverSpawned || (r.rootExited === true && Number.isSafeInteger(r.rootPid) && Number(r.rootPid) > 0));
  }

  outcome(): { exited: boolean; forced: boolean; error?: string } {
    const receipt = this.receipt();
    const complete = completedNativeJob(receipt);
    return {
      exited: complete,
      forced: Boolean(receipt?.stopReason),
      ...(!complete ? { error: receipt?.error || 'Native Windows job completion was not confirmed; ownership is retained.' } : {})
    };
  }

  async waitStarted(signal?: AbortSignal): Promise<WindowsJobReceipt> {
    const deadline = Date.now() + 15000;
    while (Date.now() < deadline) {
      if (signal?.aborted) throw signal.reason || new Error('Windows process startup was cancelled.');
      const receipt = this.receipt();
      if (receipt?.commandStarted || receipt?.startupFailedBeforeCommand || receipt?.jobComplete) return receipt;
      await new Promise(resolve => setTimeout(resolve, 20));
    }
    throw new Error('Native Windows job startup receipt was not confirmed.');
  }

  async stop(reason: 'cancel' | 'timeout' | 'stop', waitMs: number): Promise<{ exited: boolean; forced: boolean; error?: string }> {
    const gate = GATED_READ_CONTROLLERS.get(this);
    if (gate) gate.stopped = true;
    if (this.outcome().exited) return this.outcome();
    try { writeControl(path.join(this.directory, 'control.json'), { protocol: PROTOCOL, nonce: this.nonce, action: 'stop', reason }); }
    catch { return { exited: false, forced: false, error: 'Native Windows job cancellation could not be recorded.' }; }
    const deadline = Date.now() + Math.max(1000, Math.min(30000, waitMs));
    do {
      const outcome = this.outcome();
      if (outcome.exited) return outcome;
      await new Promise(resolve => setTimeout(resolve, 20));
    } while (Date.now() < deadline);
    return this.outcome();
  }

  cleanup(): boolean {
    if (!this.outcome().exited) return false;
    try { fs.rmSync(this.directory, { recursive: true, force: true, maxRetries: 10, retryDelay: 50 }); return true; } catch { return false; }
  }
}

export function prepareWindowsProcessJob(config: Record<string, unknown>, input: JobInput, parentDirectory?: string): Promise<WindowsProcessJob> {
  return prepareProcessJob(config, input, parentDirectory);
}

/** Internal only. The caller must already own the fixed packaged target and
 * admission; an action's path, PID or nonce cannot supply those facts. */
function prepareWindowsInstalledReadJob(config: Record<string, unknown>, input: JobInput, requestId: string): Promise<WindowsProcessJob> {
  if (process.platform !== 'win32' || requestId.length !== 36 || !READ_TURN.test(requestId)
    || typeof input.executable !== 'string' || !path.isAbsolute(input.executable)
    || path.extname(input.executable).toLowerCase() !== '.exe' || input.executable.includes('\0')
    || !Array.isArray(input.args) || input.args.some(value => typeof value !== 'string' || value.includes('\0'))
    || input.shellCommand !== undefined || input.durableOutput || input.consoleMode === 'inherit') {
    return Promise.reject(new Error('Installed Windows read Job is unavailable.'));
  }
  return prepareProcessJob(config, { ...input, consoleMode:'hidden' }, undefined, requestId);
}

async function prepareProcessJob(config: Record<string, unknown>, input: JobInput, parentDirectory?: string, installedReadTurn?: string): Promise<WindowsProcessJob> {
  if (input.consoleMode !== undefined && input.consoleMode !== 'hidden' && input.consoleMode !== 'inherit')
    throw new Error('Windows job consoleMode must be hidden or inherit.');
  if (Reflect.has(process, 'permission')) throw Object.assign(
    new Error('Native Windows job launch is unavailable under the Node permission model; caller code was not executed.'),
    { code: 'WINDOWS_JOB_PERMISSION_MODEL_UNSUPPORTED', executed: false }
  );
  const cwd = path.resolve(input.cwd || process.cwd());
  // The private turn already holds the exact native worker. Execa's generic
  // Windows resolver adds argv0 even for a .exe and can follow a shebang or
  // admit a shell transform. Neither belongs on this fixed Job request:
  // let the existing native controller quote its literal argv.
  const normalize = installedReadTurn === undefined ? await execaNormalizer() : null;
  const normalized: NormalizedCommand | null = input.shellCommand === undefined
    ? normalize
      ? normalize(input.executable, input.args, { cwd, env: input.env, extendEnv: false, shell: false })
      : {file:input.executable, commandArguments:[...input.args], options:{}}
    : null;
  if (normalized && (typeof normalized.file !== 'string' || !Array.isArray(normalized.commandArguments)
    || normalized.commandArguments.some(value => typeof value !== 'string') || !normalized.options || typeof normalized.options !== 'object')) {
    throw new Error('Execa returned an unsupported Windows command shape.');
  }
  const executable = normalized ? absoluteNativeExecutable(normalized.file)
    : path.join(process.env.SystemRoot || 'C:\\Windows', 'System32', 'cmd.exe');
  const root = parentDirectory || path.join(getStateDir(config), 'process-jobs');
  fs.mkdirSync(root, { recursive: true, mode: 0o700 });
  const directory = fs.mkdtempSync(path.join(root, 'job-'));
  const nonce = crypto.randomBytes(32).toString('hex');
  try {
    const guest = input.durableOutput && normalized
      ? prepareWslExecutionScope(executable, normalized.commandArguments, directory, nonce) : null;
    fs.writeFileSync(path.join(directory, 'request.json'), JSON.stringify({
      protocol: PROTOCOL, nonce, jobName: 'Local\\RelAiJob-' + nonce, executable, args: guest?.args || normalized?.commandArguments || [], cwd,
      consoleMode: input.consoleMode || 'hidden',
      ...(installedReadTurn !== undefined ? { installedReadTurn } : {}),
      ...(guest ? { guestScope: guest.identity } : {}),
      ...(input.durableOutput ? { durableOutput: true } : {}),
      environmentTransportKey: 'REL_AI_JOB_ENV_' + nonce,
      ...(normalized?.options.argv0 ? { argv0: normalized.options.argv0 } : {}),
      ...(normalized?.options.windowsVerbatimArguments === true ? { windowsVerbatimArguments: true } : {}),
      ...(input.shellCommand !== undefined ? { rawCommandLine: '"' + executable + '" /d /s /c "' + input.shellCommand + '"' } : {})
    }), { flag: 'wx', mode: 0o600 });
    const job = new WindowsProcessJob(directory, nonce, input.env, installedReadTurn);
    if (installedReadTurn !== undefined) GATED_READ_CONTROLLERS.set(job, {
      requestId:installedReadTurn, challenge:null, stopped:false,
      scratch:fs.lstatSync(directory, {bigint:true}),
      request:fs.lstatSync(path.join(directory, 'request.json'), {bigint:true})
    });
    return job;
  } catch (error) {
    fs.rmSync(directory, { recursive: true, force: true });
    throw error;
  }
}

// Native all-process completion, not helper-PID disappearance, is recovery proof.
export function persistedWindowsJobComplete(config: Record<string, unknown>, reference: {
  directory?: string; nonce?: string
}, helperPid = 0): boolean {
  if (process.platform !== 'win32' || !/^[a-f0-9]{64}$/.test(String(reference?.nonce || '')))
    return false;
  const directory = path.resolve(String(reference?.directory || ''));
  const parent = path.resolve(getStateDir(config), 'process-jobs');
  if (path.dirname(directory).toLowerCase() !== parent.toLowerCase()
    || !path.basename(directory).startsWith('job-')) return false;
  try {
    const stat = fs.lstatSync(directory);
    if (!stat.isDirectory() || stat.isSymbolicLink()) return false;
    const requestPath = path.join(directory, 'request.json');
    const receiptPath = path.join(directory, 'receipt.json');
    if (!fs.lstatSync(requestPath).isFile() || !fs.lstatSync(receiptPath).isFile()
      || fs.lstatSync(requestPath).isSymbolicLink() || fs.lstatSync(receiptPath).isSymbolicLink())
      return false;
    const request = readSmallJson(requestPath, 256 * 1024);
    const receipt = readSmallJson(receiptPath);
    return request?.protocol === PROTOCOL && request?.nonce === reference.nonce
      && receipt?.protocol === PROTOCOL && receipt.nonce === reference.nonce
      && Number(receipt.helperPid) > 0
      && (!helperPid || receipt.helperPid === helperPid)
      && completedNativeJob(receipt as unknown as WindowsJobReceipt);
  } catch { return false; }
}

// Remove native evidence only after the linked durable mutation marker has
// already been archived or retired. Failed cleanup leaves proof intact.
export function cleanupPersistedWindowsJob(config: Record<string, unknown>, reference: {
  directory?: string; nonce?: string
}, helperPid = 0): boolean {
  if (!persistedWindowsJobComplete(config, reference, helperPid)) return false;
  try { fs.rmSync(String(reference.directory), { recursive: true, force: true }); return true; }
  catch { return false; }
}

export function restoreWindowsProcessJob(directory: string, helperPid: number | null | undefined): WindowsProcessJob | null {
  const value = readSmallJson(path.join(directory, 'request.json'), 256 * 1024);
  if (!value || value.protocol !== PROTOCOL || typeof value.nonce !== 'string' || !/^[a-f0-9]{64}$/.test(value.nonce)) return null;
  const job = new WindowsProcessJob(directory, value.nonce);
  job.bind(helperPid);
  return job;
}

// Internal request-owned Windows Job transport for bounded read-only turns.
// No production selector uses it. The caller must independently hold an
// authenticated immutable turn and attest the exact installed worker before
// preparing the Job. Neither a Job receipt nor the following frames grant it.
const READY_BYTES = 16 * 1024;
const FRAME_BYTES = 1024 * 1024;
const CLOSE_MS = 12_000;
const refused = () => new Error('WINDOWS_INSTALLED_READ_TURN_UNAVAILABLE');
const record = (value: unknown): value is Record<string, unknown> =>
  !!value && typeof value === 'object' && !Array.isArray(value);
const decoder = new TextDecoder('utf-8', { fatal:true });
type Result =
  | Readonly<{kind:'reply'; drained:true; reply:Record<string, unknown>}>
  | Readonly<{kind:'refused'; drained:true}>
  | Readonly<{kind:'unconfirmed'; drained:false}>;
type Target = Parameters<typeof prepareWindowsInstalledReadJob>[1];
type Turn = Readonly<{
  requestId: string;
  frame: Buffer;
  signal: AbortSignal;
  // The already-admitted request identity, policy and current generation.
  current(): boolean;
}>;
type Schedule = (ready: Ready, go: () => Promise<Result>) => Promise<void>;
const UNCONFIRMED = Object.freeze({kind:'unconfirmed',drained:false} as const);

// No raw child scope is handed to the host queue. Reconstruct and freeze
// only the scalar fields in InstalledPreparedScope; the real caller must
// still check these against its original admitted Work and request.
type Ready = Readonly<{
  workspaceAlias: string;
  workId: string | null;
  workPhase: 'independent' | 'active' | 'host';
  clearRevision: number | null;
}>;

function readReady(value: unknown): Ready {
  if (!record(value) || Object.keys(value).length !== 4) throw refused();
  const {workspaceAlias, workId, workPhase, clearRevision} = value;
  if (typeof workspaceAlias !== 'string' || workspaceAlias.length > 200
    || (workId !== null && (typeof workId !== 'string' || workId.length === 0 || workId.length > 200))
    || (workPhase !== 'independent' && workPhase !== 'active' && workPhase !== 'host')
    || (clearRevision !== null && (typeof clearRevision !== 'number'
      || !Number.isSafeInteger(clearRevision) || clearRevision < 0))
    || (workId === null ? clearRevision !== null || workPhase === 'active'
      : clearRevision === null || workPhase === 'independent')) throw refused();
  return Object.freeze({workspaceAlias, workId, workPhase, clearRevision});
}

// Called only before invoking spawn or after Node's synchronous argument
// validation has refused before process creation. Leave all uncertain
// artifacts untouched. Never recursively remove a purported Job directory.
function discardUnlaunchedRead(job: WindowsProcessJob, requestId: string): void {
  const gate = GATED_READ_CONTROLLERS.get(job);
  if (gate?.requestId !== requestId || gate.challenge !== null) return;
  const leaf = path.join(job.directory, 'request.json');
  const same = (open: fs.BigIntStats, held: fs.BigIntStats) =>
    open.ino !== 0n && open.ino === held.ino && open.dev === held.dev;
  try {
    const dir = fs.lstatSync(job.directory, {bigint:true});
    const request = fs.lstatSync(leaf, {bigint:true});
    const entries = fs.readdirSync(job.directory);
    if (!dir.isDirectory() || dir.isSymbolicLink() || !same(dir, gate.scratch) || !request.isFile()
      || !same(request, gate.request) || request.mtimeNs !== gate.request.mtimeNs
      || entries.length !== 1 || entries[0] !== 'request.json') return;
    fs.unlinkSync(leaf);
    fs.rmdirSync(job.directory);
  } catch { /* Retain any scratch whose identity or absence is not proven. */ }
}

function decode(frame: Buffer, requestId: string, version: number): Record<string, unknown> {
  const message: unknown = JSON.parse(decoder.decode(frame));
  if (!record(message) || message.version !== version || message.requestId !== requestId) throw refused();
  return message;
}

function observeFrames(child: ChildProcessWithoutNullStreams, requestId: string, version: number, fail: () => void) {
  const pending = Buffer.alloc(FRAME_BYTES);
  let size = 0;
  let limit = 1;
  let invalid = false;
  const frames: Record<string, unknown>[] = [];
  child.stdout.on('data', (chunk: Buffer) => {
    if (invalid) return;
    try {
      // A matching child emits one bounded Ready before Go and just Running
      // and a bounded terminal frame after that. Drain without storing extras.
      for (let offset = 0; offset < chunk.length;) {
        const stop = chunk.indexOf(10, offset);
        const part = chunk.subarray(offset, stop < 0 ? chunk.length : stop);
        if (frames.length >= limit
          || size + part.length > (frames.length < 2 ? READY_BYTES : FRAME_BYTES)) throw refused();
        part.copy(pending, size);
        size += part.length;
        if (stop < 0) break;
        frames.push(decode(pending.subarray(0, size), requestId, version));
        size = 0;
        offset = stop + 1;
      }
    } catch {
      invalid = true;
      size = 0;
      fail();
    }
  });
  child.stdout.on('end', () => { if (size !== 0) fail(); });
  child.stdout.on('error', fail);
  child.stderr.on('error', fail);
  child.stderr.resume(); // Never publish controller/worker diagnostic bytes.
  return { frames, afterGo() { limit = 3; } };
}

/** `schedule` is the current owner queue and may refuse or acquire its own
 * durable lease. It may release that lease only on the original Go's
 * `drained:true` result; missing or synthetic receipts are not sufficient.
 * A scheduler that has not settled at revocation cannot prove its own
 * lifecycle is joined, even if the worker is stopped. Any original Go
 * already handed out gets its actual native completion result separately.
 * No worker output is returned before exact Job and process/pipe drain. */
export async function runWindowsInstalledReadTurn(
  config: Record<string, unknown>, target: Target, turn: Turn, schedule: Schedule,
): Promise<Result> {
  const requestId = turn.requestId;
  const {INSTALLED_ACTION_VERSION:version} = await import('./mcp/installedActionProtocol.ts');
  if (!Buffer.isBuffer(turn.frame) || turn.frame.length < 2 || turn.frame.length > FRAME_BYTES) throw refused();
  const frame = Buffer.from(turn.frame);
  if (frame.indexOf(10) !== frame.length - 1) throw refused();
  const initial = decode(frame.subarray(0, -1), requestId, version);
  const request = initial.request;
  // This staged seam cannot become a general command, mutation, or other
  // installed action transport. All public routing remains unselected.
  if (!record(request) || request.method !== 'tools/call' || request.tool !== 'relai_desktop'
    || !record(request.arguments) || request.arguments.action !== 'clipboard_read') throw refused();
  const deadline = performance.now() + 20_000;
  let failed = false;
  const check = () => {
    if (failed || turn.current() !== true || turn.signal.aborted || performance.now() >= deadline) throw refused();
  };
  check();
  const job = await prepareWindowsInstalledReadJob(config, target, requestId);
  // This recheck is before the spawn call itself, unlike the ambiguous
  // exception/close of a controller that may already own the target Job.
  try { check(); } catch (error) {
    discardUnlaunchedRead(job, requestId);
    throw error;
  }
  let child: ChildProcessWithoutNullStreams;
  try {
    child = spawn(job.executable, job.args, {env:job.environment, windowsHide:true,stdio:'pipe'});
  } catch (error) {
    // Node's synchronous argument-validation TypeErrors precede uv_spawn.
    // A different throw does not prove that no controller was created.
    const code = (error as {code?:unknown} | null)?.code;
    if (error instanceof TypeError && (code === 'ERR_INVALID_ARG_TYPE' || code === 'ERR_INVALID_ARG_VALUE')) {
      discardUnlaunchedRead(job, requestId);
    }
    throw error;
  }
  job.bind(child.pid);
  let closed = false, code: number | null = null;
  child.once('close', (exit) => { code = exit; closed = true; });
  let stopped: Promise<unknown> | undefined;
  let stopUntil: number | undefined;
  let scheduling = false, used = false;
  let revokeSchedule!: () => void;
  const revoked = new Promise<'revoked'>(resolve => { revokeSchedule = () => resolve('revoked'); });
  const stop = () => {
    // Disable the capability before yielding, not after the OS has drained.
    failed = true;
    scheduling = false;
    revokeSchedule();
    if (!stopped) {
      stopUntil = performance.now() + CLOSE_MS;
      stopped = job.stop(turn.signal.aborted ? 'cancel' : 'stop', CLOSE_MS).catch(() => null);
    }
  };
  child.once('error', stop);
  child.stdin.on('error', stop);
  turn.signal.addEventListener('abort', stop, {once:true});
  // Keep this bound live even if the controller closes while the owner
  // queue promise remains pending and there are no other active handles.
  const watch = setTimeout(stop, Math.max(1, deadline - performance.now()));
  const received = observeFrames(child, requestId, version, stop);
  const wait = async <T>(read: () => T | undefined): Promise<T> => {
    for (;;) {
      check();
      const value = read();
      if (value !== undefined) return value;
      if (closed) throw refused();
      await delay(10);
    }
  };
  const joined = async (): Promise<boolean> => {
    const until = performance.now() + CLOSE_MS;
    while (!closed && performance.now() < Math.min(until, stopUntil ?? until)) await delay(10);
    const drained = closed && child.stdout.readableEnded && child.stderr.readableEnded
      && job.installedReadJobDrained(requestId);
    if (drained) job.cleanup();
    return drained;
  };
  const deny = async (): Promise<Result> => {
    stop();
    await stopped;
    return await joined() ? Object.freeze({kind:'refused',drained:true}) : UNCONFIRMED;
  };
  let execution: Promise<Result> | undefined;
  try {
    await wait(() => job.continueInstalledRead(requestId) ? true : undefined);
    check();
    child.stdin.write(frame);
    const message = await wait(() => received.frames[0]);
    if (Object.keys(message).length !== 3) return await deny();
    const ready = readReady(message.ready);
    const go = (): Promise<Result> => {
      if (!scheduling) return Promise.resolve(UNCONFIRMED);
      if (used) {
        stop();
        return Promise.resolve(UNCONFIRMED);
      }
      used = true; // Mark before entering synchronous I/O or any reentrant check.
      execution = (async (): Promise<Result> => {
        try {
          check();
          received.afterGo();
          child.stdin.end(JSON.stringify({version,requestId,runAdmitted:true}) + '\n');
          const running = await wait(() => received.frames[1]);
          if (Object.keys(running).length !== 3 || running.running !== true) throw refused();
          const reply = await wait(() => received.frames[2]);
          if (typeof reply.ok !== 'boolean' || !await joined()) return await deny();
          check();
          if (code !== 0 || received.frames.length !== 3) throw refused();
          return Object.freeze({kind:'reply',drained:true,reply});
        } catch { return await deny(); }
      })();
      return execution;
    };
    // Install both handlers before invoking the scheduler. Its eventual
    // rejection after revocation is observed but cannot resume the worker.
    const owner = Promise.resolve().then(() => {
      check();
      scheduling = true;
      return schedule(ready, go);
    }).then(
      () => { scheduling = false; return 'settled' as const; },
      () => { scheduling = false; return 'rejected' as const; }
    );
    const finished = await Promise.race([owner, revoked]);
    scheduling = false;
    if (finished === 'revoked') {
      const native = await deny();
      // A Go already issued may deliver genuine drain to its own writer.
      // Wait for that current owner's acknowledgment only inside the same
      // bounded stop window, not during a new or unbounded lease wait.
      const remaining = used ? Math.max(0, (stopUntil ?? performance.now()) - performance.now()) : 0;
      const joinedOwner = await new Promise<boolean>(resolve => {
        const timer = setTimeout(() => resolve(false), remaining);
        void owner.then(status => {
          clearTimeout(timer);
          resolve(status === 'settled');
        });
      });
      // Do not substitute controller drain for an unjoined lease lifecycle.
      return joinedOwner ? native : UNCONFIRMED;
    }
    if (finished === 'rejected') {
      await deny();
      if (execution) await execution;
      // A rejected queue may have acquired its lease before failing.
      return UNCONFIRMED;
    }
    return execution ? await execution : await deny();
  } catch {
    scheduling = false;
    return await deny();
  } finally {
    clearTimeout(watch);
    turn.signal.removeEventListener('abort', stop);
  }
}
