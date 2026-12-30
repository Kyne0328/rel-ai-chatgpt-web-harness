import * as fs from 'node:fs';
import * as path from 'node:path';
import { performance } from 'node:perf_hooks';

import { getConfigPath, readConfig } from '../config.js';
import { initializeKnowledgeDatabase, maintainKnowledgeDatabase } from '../knowledgeStore.js';
import { finishExistingWorkWriterCohort, joinExistingWorkWriterCohort, stateDatabasePath, initializeStateDatabase, maintainStateDatabase, openStateDatabase, retryStateDatabaseBusy, StateJournalModeBusyError } from '../stateDatabase.ts';
import { hasWorkWriterLifetimeSlot } from '../workWriterLifetime.ts';
import { leaveWorkWriterUnretired } from '../workWriterEpoch.ts';
import { SqliteCheckpointBusyError } from '../sqliteDurability.ts';
import { hasInstalledActionOwner, verifyInstalledActionOwnerAtStartup } from '../nativeOrdinaryRead.js';
import { hasInstalledWorkReader } from '../mcp/installedRustActions.ts';
import { prepareInstalledWorkReadState } from '../installedWorkReadStartup.ts';
import { initializeTelemetry } from '../telemetry.js';
import { startGoalMonitor, stopGoalMonitor } from '../chatgptGoalMode.js';
import { startAutomaticMutationRecovery } from '../mutationAutoRecovery.js';
import { initializeManagedProcessRecovery } from '../processManager.js';
import { stopFallbackExecutionsForShutdown, verifyFallbackDurabilityForShutdown } from '../mcp/fallbackExecutions.js';

export interface RelaiCoreRuntimeOptions {
  config?: Record<string, unknown>;
  isolated?: boolean;
  stopManagedProcessesOnShutdown?: boolean;
  ownsProcessBrowserSessions?: boolean;
  ownsProcessWorkWriter?: boolean;
  nativeMonthlyAnalytics?: boolean;
}

export interface CoreShutdownResult {
  clean: boolean;
  fallbackResults?: Record<string, unknown>;
  managedProcesses: Record<string, unknown>;
  repositoryIntelligence: Record<string, unknown>;
  errors: Array<{ step: string; error: string }>;
  reason?: string;
}

export interface RelaiCoreRuntime {
  readonly config: Record<string, unknown>;
  readonly isolated: boolean;
  start(): Record<string, unknown>;
  shutdown(): Promise<CoreShutdownResult>;
  finishWorkTransport(transportClean: boolean): Promise<boolean>;
  readNativeMonthlyAnalytics(month: string): Promise<unknown>;
}

export function createRelaiCoreRuntime(options: RelaiCoreRuntimeOptions = {}): RelaiCoreRuntime {
  const nativeAnalytics = options.nativeMonthlyAnalytics === true && options.isolated !== true && !options.config;
  const configPath = getConfigPath();
  const configIdentity = nativeAnalytics ? nativeAnalyticsIdentity(configPath, true) : null;
  const config = options.config || readConfig();
  const databasePath = stateDatabasePath(config);
  let databaseIdentity: string | null = null;
  const isolated = options.isolated === true;
  const ownsProcessBrowserSessions = options.ownsProcessBrowserSessions === true;
  const stopManagedProcessesOnShutdown = options.stopManagedProcessesOnShutdown !== false;
  let startup: Record<string, unknown> | null = null;
  let shutdownPromise: Promise<CoreShutdownResult> | null = null;
  let recoveryMonitor: ReturnType<typeof startAutomaticMutationRecovery> | null = null;
  let bootWarmup: ReturnType<typeof setImmediate> | null = null;
  let processRecovery: Promise<void> = Promise.resolve();
  let stateView: ReturnType<typeof openStateDatabase> = null;
  let enrolled = false;
  let finishPromise:Promise<boolean>|undefined;

  function closeStateView(): void {
    if (!stateView) return;
    const view = stateView;
    stateView = null;
    view.close();
  }

  function start(): Record<string, unknown> {
    if (startup) return startup;
    try { return startOwnedServices(); }
    catch (error) { closeStateView(); throw error; }
  }

  function startOwnedServices(): Record<string, unknown> {
    const stateStarted = performance.now();
    const installedRead = !isolated && hasInstalledWorkReader();
    // Metadata presence is not executable trust. Verify the same bounded
    // descriptor/hash contract as a real installed action before state changes.
    if (installedRead) verifyInstalledActionOwnerAtStartup(config);
    if (config.requiredWorkWriterEpoch!==undefined || hasWorkWriterLifetimeSlot(path.dirname(stateDatabasePath(config)))) {
      // Only the actual nonisolated CLI owner can settle this process. Merely
      // seeing a slot is insufficient: joining verifies the v2 generation,
      // all SQLite guards, original inode and actual shared OS lifetime.
      if (isolated || !options.ownsProcessWorkWriter) throw new Error('Work writer cohort requires a standalone owner.');
      joinExistingWorkWriterCohort(config);
      enrolled=true;
    }
    const state = initializeStateDatabase(config, !isolated && (nativeAnalytics || hasInstalledActionOwner())
      ? view => { stateView = view; }
      : undefined, installedRead ? prepareInstalledWorkReadState : undefined);
    if (nativeAnalytics && state.recovered === false) databaseIdentity = nativeAnalyticsIdentity(databasePath, false);
    const stateDatabaseMs = performance.now() - stateStarted;
    // Install mutation barriers synchronously only for uncertain workspaces.
    recoveryMonitor = isolated ? null : startAutomaticMutationRecovery(config);
    const mutationRecovery = recoveryMonitor?.initial || null;
    // Warm boot identity and checkpoint historical processes off the startup path.
    if (!isolated) {
      bootWarmup = setImmediate(() => {
        bootWarmup = null;
        processRecovery = initializeManagedProcessRecovery(config).catch(error => {
          if (process.env.REL_AI_MCP_DEBUG) console.error('[rel-ai-mcp] managed process recovery:', error);
        });
      });
      bootWarmup.unref?.();
    }
    const knowledgeStarted = performance.now();
    const knowledge = initializeKnowledgeDatabase(config);
    const knowledgeDatabaseMs = performance.now() - knowledgeStarted;
    const telemetryStarted = performance.now();
    const telemetry = isolated ? false : initializeTelemetry(config);
    if (!isolated) startGoalMonitor(config);
    const telemetrySetupMs = performance.now() - telemetryStarted;
    startup = {
      config,
      isolated,
      state,
      knowledge,
      telemetry,
      mutationRecovery,
      startupTimings: {
        stateDatabaseMs,
        knowledgeDatabaseMs,
        telemetrySetupMs
      }
    };
    return startup;
  }

  function shutdown(): Promise<CoreShutdownResult> {
    if (shutdownPromise) return shutdownPromise;
    if (!startup || isolated) {
      // Isolation skips shared profile/daemon maintenance, not the browser
      // children this standalone process explicitly owns. Embedded isolated
      // servers can share the registries and must leave them alone.
      shutdownPromise = startup && isolated && ownsProcessBrowserSessions
        ? shutdownIsolatedBrowserSessions()
        : Promise.resolve(emptyShutdownResult(isolated ? 'isolated' : 'not_started'));
      return shutdownPromise;
    }
    // Attach rejection handlers immediately, and join actual publishers before
    // the final history flush. Cancelling only their timers is not quiescence.
    const backgroundProducers = Promise.allSettled([stopGoalMonitor(), recoveryMonitor?.stop()]);
    if (bootWarmup) clearImmediate(bootWarmup);
    shutdownPromise = processRecovery.then(() => shutdownCoreRuntime(config, {
      stopManagedProcessesOnShutdown, backgroundProducers, closeStateView
    })).finally(closeStateView);
    return shutdownPromise;
  }

  function finishWorkTransport(transportClean:boolean):Promise<boolean> {
    if(!enrolled)return Promise.resolve(true); // no change to legacy startup or shutdown
    return finishPromise ??= (async()=>{
      const directory=path.dirname(stateDatabasePath(config));
      try {
        const result=shutdownPromise && await shutdownPromise;
        if(!transportClean || !result?.clean || isolated)return false;
        const history=await import('../taskHistoryStore.ts');
        if(!history.workHistoryIdleForRetirement())return false;
        finishExistingWorkWriterCohort(config);
        return true;
      } catch { return false; }
      finally { leaveWorkWriterUnretired(directory); }
    })();
  }

  async function readNativeMonthlyAnalytics(month: string): Promise<unknown> {
    const view = stateView;
    const current = () => nativeAnalytics && view && stateView === view && startup && !shutdownPromise
      && configIdentity && configIdentity === nativeAnalyticsIdentity(configPath, true)
      && databaseIdentity && databaseIdentity === nativeAnalyticsIdentity(databasePath, false);
    if (!view || !current()) throw new Error('Local monthly analytics are unavailable.');
    const { readNativeLocalMonthlyTotals } = await import('../localAnalytics.js');
    if (!current()) throw new Error('Local monthly analytics are unavailable.');
    const result = readNativeLocalMonthlyTotals(view, month);
    if (!current()) throw new Error('Local monthly analytics are unavailable.');
    return result;
  }

  return Object.freeze({ config, isolated, start, shutdown, finishWorkTransport, readNativeMonthlyAnalytics });
}

// The retained view is never replaced by a fresh named open for an Analytics
// request. A changed config generation or replaced database requires a new
// service start. Normal database writes do not change its file identity.
function nativeAnalyticsIdentity(file: string, exact: boolean): string | null {
  try {
    const named = path.resolve(file);
    if (fs.realpathSync.native(named) !== named) return null;
    const stat = fs.lstatSync(named, { bigint:true });
    if (!stat.isFile() || stat.nlink !== 1n || !stat.ino) return null;
    return [stat.dev, stat.ino, ...(exact ? [stat.size, stat.mtimeNs, stat.ctimeNs] : [])].join(':');
  } catch { return null; }
}

async function shutdownIsolatedBrowserSessions(): Promise<CoreShutdownResult> {
  const steps = ['browserSessions', 'uiSessions'];
  const results = await Promise.allSettled([
    import('../browser/browserRuntime.ts').then(owner => owner.stopAllBrowserSessions()),
    import('../webAutomationManager.js').then(owner => owner.stopAllUiSessions())
  ]);
  const errors = results.flatMap((result, index) => result.status === 'rejected'
    ? [{ step: steps[index]!, error: errorMessage(result.reason) }]
    : []);
  return { ...emptyShutdownResult('isolated'), clean: errors.length === 0, errors };
}

async function shutdownCoreRuntime(
  config: Record<string, unknown>,
  options: {
    stopManagedProcessesOnShutdown: boolean;
    backgroundProducers: Promise<PromiseSettledResult<unknown>[]>;
    closeStateView: () => void;
  }
): Promise<CoreShutdownResult> {
  try {
    const [
      auditModule,
      analyticsModule,
      browserRuntimeModule,
      processManagerModule,
      repositoryIntelligenceModule,
      taskHistoryModule,
      telemetryModule,
      webAutomationModule
    ] = await Promise.all([
      import('../audit.js'),
      import('../localAnalytics.js'),
      import('../browser/browserRuntime.ts'),
      import('../processManager.js'),
      import('../repository/intelligence/service.js'),
      import('../taskHistoryStore.ts'),
      import('../telemetry.js'),
      import('../webAutomationManager.js')
    ]);

    const managedProcessesPromise = options.stopManagedProcessesOnShutdown
      ? processManagerModule.stopAllManagedProcesses(config)
      : Promise.resolve({ attempted: 0, stopped: 0, orphaned: 0, unresolved: 0, complete: true, skipped: true });
    const repositoryIntelligencePromise = repositoryIntelligenceModule.repositoryIntelligence.shutdown()
      .then(() => ({ closed: true }));
    // Stop producers first: process/browser shutdown may enqueue final audit and
    // task-history writes. A concurrent flush cannot certify those later writes.
    const producers = [...await Promise.allSettled([
      stopFallbackExecutionsForShutdown(config),
      managedProcessesPromise,
      browserRuntimeModule.stopAllBrowserSessions(),
      webAutomationModule.stopAllUiSessions(),
      repositoryIntelligencePromise
    ]), ...await options.backgroundProducers];
    const drains = await Promise.allSettled([
      auditModule.flushAuditWrites(),
      taskHistoryModule.flushTaskHistoryPersistence(),
      analyticsModule.flushLocalAnalytics(),
      telemetryModule.shutdownTelemetry()
    ]);

    // Release the journal view after producers/drains and before normal
    // checkpoint/maintenance; it is never an independent service lifetime.
    options.closeStateView();
    const maintenance = await Promise.allSettled([
      // Two stdio principals sharing a profile may finish together. Retry
      // only a busy journal-mode read or a refused checkpoint. Never retry
      // a mode change, schema operation, backup, Work drain or tool call.
      retryStateDatabaseBusy(() => maintainStateDatabase(config), {
        shouldRetry: error => error instanceof StateJournalModeBusyError || error instanceof SqliteCheckpointBusyError
      }),
      Promise.resolve().then(() => maintainKnowledgeDatabase(config))
    ]);
    const managedProcesses = settledRecord(
      producers[1],
      { attempted: 0, stopped: 0, orphaned: 1, error: settledError(producers[1]) }
    );
    const repositoryIntelligence = settledRecord(
      producers[4],
      { closed: false, error: settledError(producers[4]) }
    );
    const producerLabels = ['fallbackResults', 'managedProcesses', 'browserSessions', 'uiSessions', 'repositoryIntelligence', 'goalMonitor', 'mutationRecovery'];
    const drainLabels = ['audit', 'taskHistory', 'analytics', 'telemetry'];
    const errors: Array<{ step: string; error: string }> = producers.flatMap((result, index) => result.status === 'rejected'
      ? [{ step: producerLabels[index] ?? `producer-${index}`, error: errorMessage(result.reason) }]
      : []);
    errors.push(...drains.flatMap((result, index) => result.status === 'rejected'
      ? [{ step: drainLabels[index] ?? `drain-${index}`, error: errorMessage(result.reason) }]
      : []));
    const taskHistoryFlush = settledRecord(drains[1], {});
    if (drains[1]?.status === 'fulfilled' && (taskHistoryFlush.ok === false
      || Number(taskHistoryFlush.failed || 0) > 0 || Number(taskHistoryFlush.pending || 0) > 0)) {
      errors.push({
        step: 'taskHistory',
        error: `Task history persistence reported an incomplete flush: ${Number(taskHistoryFlush.failed || 0)} failed, ${Number(taskHistoryFlush.pending || 0)} pending.`
      });
    }
    const auditFlush = settledRecord(drains[0], {});
    if (drains[0]?.status === 'fulfilled' && auditFlush.ok === false) {
      errors.push({ step: 'audit',
        error: `Audit persistence remains incomplete: ${Number(auditFlush.pending || 0)} pending, ${Number(auditFlush.droppedEntries || 0)} dropped.` });
    }
    let fallbackResults: Record<string, unknown>;
    try {
      fallbackResults = verifyFallbackDurabilityForShutdown(config);
    } catch (error) {
      fallbackResults = { ok: false, error: errorMessage(error) };
    }
    if (fallbackResults.ok !== true || settledRecord(producers[0], {}).timedOut === true
      || Number(settledRecord(producers[0], {}).pending || 0) > 0) {
      errors.push({ step: 'fallbackResults',
        error: 'An operation did not reach a confirmed durable terminal state. Preserve retained receipts and inspect recovery before retrying.' });
    }
    if (maintenance[0]?.status === 'rejected') errors.push({ step: 'stateMaintenance', error: errorMessage(maintenance[0].reason) });
    if (maintenance[1]?.status === 'rejected') errors.push({ step: 'knowledgeMaintenance', error: errorMessage(maintenance[1].reason) });

    return {
      clean: errors.length === 0 && managedProcesses.complete === true
        && Number(managedProcesses.unresolved || 0) === 0
        && Number(managedProcesses.orphaned || 0) === 0 && repositoryIntelligence.closed !== false,
      fallbackResults,
      managedProcesses,
      repositoryIntelligence,
      errors
    };
  } catch (error) {
    return {
      clean: false,
      managedProcesses: { attempted: 0, stopped: 0, orphaned: 1, error: errorMessage(error) },
      repositoryIntelligence: { closed: false, error: errorMessage(error) },
      errors: [{ step: 'coreRuntime', error: errorMessage(error) }]
    };
  }
}

function emptyShutdownResult(reason: string): CoreShutdownResult {
  return {
    clean: true,
    managedProcesses: { attempted: 0, stopped: 0, orphaned: 0, unresolved: 0, complete: true, skipped: true },
    repositoryIntelligence: { closed: true, skipped: true },
    errors: [],
    reason
  };
}

function settledRecord(result: PromiseSettledResult<unknown> | undefined, fallback: Record<string, unknown>): Record<string, unknown> {
  return result?.status === 'fulfilled' && result.value && typeof result.value === 'object'
    ? result.value as Record<string, unknown>
    : fallback;
}

function settledError(result: PromiseSettledResult<unknown> | undefined): string {
  return result?.status === 'rejected' ? errorMessage(result.reason) : '';
}

function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : String(error || 'Unknown error');
}
