import { createHash } from 'node:crypto';
export { principalFingerprint } from '../mcp/principal.ts';

export const COMPOSITION_LIMITS = Object.freeze({
  sourceBytes: 128 * 1024, memoryBytes: 64 * 1024 * 1024, cpuMs: 2000,
  wallMs: 120_000, calls: 64, concurrentCalls: 8, argumentBytes: 1024 * 1024,
  resultBytes: 8 * 1024 * 1024, totalResultBytes: 32 * 1024 * 1024,
  textBytes: 128 * 1024, outputBytes: 12 * 1024 * 1024, outputItems: 64, images: 4,
  activeRuns: 4, principalRuns: 2, settlementMs: 5000
});
export const WORK_ACTIONS = Object.freeze(['context', 'status', 'result', 'history', 'plan']);
export const RECEIPT_FIELDS = Object.freeze(['operationId', 'processId', 'stdoutOutputRef', 'stderrOutputRef', 'mutationEffect', 'mutationUnknown', 'executed', 'commandSucceeded', 'exitCode', 'timedOut', 'cancelled', 'rootExitConfirmed', 'terminationConfirmed', 'validationStatus', 'committed', 'completionKnown', 'handlerCompleted', 'operationOk']);

export function imageKey(value) {
  if (!value || typeof value !== 'object' || typeof value.data !== 'string' || typeof value.mimeType !== 'string') return '';
  return createHash('sha256').update(value.mimeType).update('\0').update(value.data).digest('hex');
}
export function visitImages(value, remember, depth = 0) {
  if (!value || typeof value !== 'object' || depth > 30) return;
  if (value.image) { const key = imageKey(value.image); if (key) remember(key); }
  if (value.type === 'image') { const key = imageKey(value); if (key) remember(key); }
  for (const child of Object.values(value)) visitImages(child, remember, depth + 1);
}
