// One wall-clock deadline covers installed dispatch, index readiness,
// all query workers, selection and cancellation. The release registrations
// replace the entire stock projection, never retry it after owner loss.
import * as batchTools from './queryBatch.js';
import { runSemanticSearch } from '../repository/intelligence/publicSemantic.js';

const SEMANTIC_SEARCH_TOTAL_TIMEOUT_MS = 30_000;

async function relaiSemanticSearch(workspace, config, args = {}, context = {}) {
  const deadline = createSemanticSearchDeadline(context);
  try {
    return await runSemanticSearch(workspace, config, args, { ...context, signal: deadline.signal }, batchTools);
  } catch (error) {
    if (deadline.didTimeout()) throw semanticSearchTimeoutError(deadline.timeoutMs);
    throw error;
  } finally {
    deadline.dispose();
  }
}

function createSemanticSearchDeadline(context = {}) {
  const timeoutMs = positiveTimeout(context.semanticTimeoutMs, SEMANTIC_SEARCH_TOTAL_TIMEOUT_MS);
  const controller = new AbortController();
  const callerSignal = context.signal;
  let timedOut = false;
  const onCallerAbort = () => controller.abort(callerSignal?.reason);
  if (callerSignal?.aborted) controller.abort(callerSignal.reason);
  else callerSignal?.addEventListener?.('abort', onCallerAbort, { once: true });
  const timer = setTimeout(() => {
    if (controller.signal.aborted) return;
    timedOut = true;
    controller.abort(semanticSearchTimeoutError(timeoutMs));
  }, timeoutMs);
  timer.unref?.();
  return {
    signal: controller.signal,
    timeoutMs,
    didTimeout: () => timedOut,
    dispose() {
      clearTimeout(timer);
      callerSignal?.removeEventListener?.('abort', onCallerAbort);
    }
  };
}

function semanticSearchTimeoutError(timeoutMs) {
  const error = new Error(`Semantic search exceeded ${timeoutMs}ms including index readiness and query execution.`);
  error.name = 'AbortError';
  error.code = 'QUERY_TIMEOUT';
  return error;
}

function positiveTimeout(value, fallback) {
  const numeric = Number(value);
  return Number.isFinite(numeric) && numeric > 0 ? numeric : fallback;
}

export { SEMANTIC_SEARCH_TOTAL_TIMEOUT_MS, relaiSemanticSearch };
