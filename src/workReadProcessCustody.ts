import { readlinkSync, statSync } from 'node:fs';

export type WorkReadProcessCustody = Readonly<{
  version: 1;
  platform: 'linux';
  requestId: string;
  host: string;
  boot: string;
  pidNamespace: string;
  parentPid: number;
  parentCreation: string;
  childPid: number;
  childCreation: string;
}>;
const minted = new WeakSet<WorkReadProcessCustody>();
const HASH = /^[0-9a-f]{64}$/;
const UUID_V4 = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/;
const CREATION = /^linux:[0-9]+$/;
const NAMESPACE = /^pid:\[[0-9]+\]$/;
const KEYS = ['version', 'platform', 'requestId', 'host', 'boot', 'pidNamespace', 'parentPid',
  'parentCreation', 'childPid', 'childCreation'] as const;

// Keep the process lifecycle modules out of ordinary database-open paths.
// Their existing OS observers are loaded only for an explicit claim/recovery.
async function readProcessCreationIdentity(pid: number): Promise<string> {
  return (await import('./process.ts')).readProcessCreationIdentity(pid);
}
async function currentMutationBootIdentity(): Promise<unknown> {
  return (await import('./mutationBootIdentity.js')).currentMutationBootIdentity();
}

function unavailable(): Error {
  return Object.assign(new Error('TASK_HISTORY_HANDOFF_UNAVAILABLE'), { code:'TASK_HISTORY_HANDOFF_UNAVAILABLE' });
}
function validPid(pid: unknown): pid is number {
  return typeof pid === 'number' && Number.isSafeInteger(pid) && pid > 0;
}
function validBoot(value: unknown): value is Record<string, unknown> & { platform:'linux'; host:string; boot:string } {
  if (!value || typeof value !== 'object') return false;
  const row = value as Record<string, unknown>;
  return row.platform === 'linux' && typeof row.host === 'string' && HASH.test(row.host)
    && typeof row.boot === 'string' && HASH.test(row.boot);
}
function parse(value: string): WorkReadProcessCustody | null {
  try {
    const row: unknown = JSON.parse(value);
    if (!row || typeof row !== 'object' || Array.isArray(row)) return null;
    const record = row as Record<string, unknown>;
    if (Object.keys(record).length !== KEYS.length || KEYS.some(key => !Object.hasOwn(record,key))
      || record.version !== 1 || !validBoot(record)
      || typeof record.requestId !== 'string' || !UUID_V4.test(record.requestId)
      || typeof record.pidNamespace !== 'string' || !NAMESPACE.test(record.pidNamespace)
      || !validPid(record.parentPid) || !validPid(record.childPid) || record.parentPid === record.childPid
      || typeof record.parentCreation !== 'string' || !CREATION.test(record.parentCreation)
      || typeof record.childCreation !== 'string' || !CREATION.test(record.childCreation)) return null;
    return record as unknown as WorkReadProcessCustody;
  } catch { return null; }
}

/** Capture only for the parent's already-spawned, Ready canonical child. The
 * parent must still check its ChildProcess close state before claim and Go.
 * No request argument supplies these observations or this receipt.
 */
export async function captureWorkReadProcessCustody(childPid: number, requestId: string): Promise<WorkReadProcessCustody> {
  if (process.platform !== 'linux' || !validPid(childPid) || childPid === process.pid
    || typeof requestId !== 'string' || !UUID_V4.test(requestId)) throw unavailable();
  const boot = await currentMutationBootIdentity();
  if (!validBoot(boot)) throw unavailable();
  let pidNamespace: string;
  try { pidNamespace = readlinkSync('/proc/self/ns/pid'); } catch { throw unavailable(); }
  const [parentCreation, childCreation] = await Promise.all([
    readProcessCreationIdentity(process.pid), readProcessCreationIdentity(childPid)
  ]);
  if (!NAMESPACE.test(pidNamespace) || !CREATION.test(parentCreation) || !CREATION.test(childCreation)) throw unavailable();
  const receipt: WorkReadProcessCustody = Object.freeze({
    version:1, platform:'linux', requestId, host:boot.host, boot:boot.boot, pidNamespace,
    parentPid:process.pid, parentCreation, childPid, childCreation
  });
  minted.add(receipt);
  return receipt;
}

/** Only the factory's owner-derived observations may enter a new claim. */
export function serializeWorkReadProcessCustody(receipt: WorkReadProcessCustody, requestId: string): string {
  if (!receipt || !minted.has(receipt) || receipt.requestId !== requestId) throw unavailable();
  return JSON.stringify(receipt);
}

async function originalProcessGone(pid: number, creation: string): Promise<boolean> {
  const observed = await readProcessCreationIdentity(pid);
  if (observed) return CREATION.test(observed) && observed !== creation;
  // The existing identity reader intentionally collapses errors. An empty
  // identity is NOT death proof. Confirm actual absence in the same namespace;
  // permission/I/O errors and a live but unreadable process stay unavailable.
  try { statSync(`/proc/${pid}`); return false; }
  catch (error) { return (error as NodeJS.ErrnoException)?.code === 'ENOENT'; }
}

/** No signalling and no age/timeout policy. A same-host kernel reboot proves
 * both processes gone; otherwise both original identities must be gone in the
 * same PID namespace. The caller subsequently compare-deletes the same row.
 */
export async function workReadProcessesGone(serialized: string, requestId: string): Promise<boolean> {
  const receipt = parse(serialized);
  if (!receipt || receipt.requestId !== requestId || process.platform !== 'linux') return false;
  const current = await currentMutationBootIdentity();
  if (!validBoot(current) || current.host !== receipt.host) return false;
  if (current.boot !== receipt.boot) return true;
  try { if (readlinkSync('/proc/self/ns/pid') !== receipt.pidNamespace) return false; }
  catch { return false; }
  const [parentGone, childGone] = await Promise.all([
    originalProcessGone(receipt.parentPid,receipt.parentCreation),
    originalProcessGone(receipt.childPid,receipt.childCreation)
  ]);
  return parentGone && childGone;
}
