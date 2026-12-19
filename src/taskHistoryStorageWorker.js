import { parentPort } from 'node:worker_threads';
import { performance } from 'node:perf_hooks';

import { withWorkWriterWorkerTicket } from './workWriterEpoch.ts';
import { withStateDatabase } from './stateDatabase.ts';
import { upsertTaskHistorySession } from './taskHistoryPersistence.ts';
import { pruneSessions } from './taskHistoryStorage.ts';

if (!parentPort) throw new Error('Task history storage worker requires a parent port.');

parentPort.on('message', message => {
  const id = Number(message?.id || 0);
  const started = performance.now();
  try {
    const result = withWorkWriterWorkerTicket(message.stateDir, message.writerTicket, () => message.action === 'prune'
      ? (pruneSessions(String(message.directory || ''), { timeoutMs: 5000 }), null)
      : withStateDatabase({ stateDir: String(message.stateDir || '') }, db =>
        upsertTaskHistorySession(db, message.session, message.updatedAtMs, message.fence), { transaction: true, timeoutMs: 5000 }));
    parentPort.postMessage({
      id,
      ok: true,
      action: message.action,
      bytes: Number(result?.bytes || 0),
      stamp: result?.stamp,
      clearRevision: result?.clearRevision,
      durationMs: performance.now() - started
    });
  } catch (error) {
    parentPort.postMessage({
      id,
      ok: false,
      error: {
        message: error instanceof Error ? error.message : String(error || 'Task history write failed.'),
        code: error && typeof error === 'object' && 'code' in error ? String(error.code || '') : ''
      },
      durationMs: performance.now() - started
    });
  }
});
