// This stock decision does not ship in either selected Linux package.
export function legacyProcessStart(args, context, facts, host) {
  const { kind, purpose, lifecycle, pty, workSessionId, workspace } = facts;
  const { taskError, boundWorkspace, sameWorkspaceReference, clampNumber } = host;
  if (!['service', 'watcher', 'interactive'].includes(kind)) {
    throw new Error('relai_process action "start" requires kind: service, watcher, or interactive. Use relai_exec or relai_validate with action "checks" for one-shot commands.');
  }
  if (!purpose) throw new Error('relai_process action "start" requires a persistent-process purpose.');
  if (purpose.length > 300) throw new Error('relai_process action "start" purpose must be 300 characters or fewer.');
  if (pty && kind !== 'interactive') throw new Error('PTY mode is only available for kind: interactive.');
  if (!pty && (args.columns !== undefined || args.rows !== undefined)) throw new Error('columns and rows require pty:true.');
  if (lifecycle !== 'persistent' && lifecycle !== 'task') {
    throw new Error('relai_process start lifecycle must be persistent or task.');
  }
  if (lifecycle === 'task' && (!workSessionId
    || (context.connector === true && String(context.taskId || '').trim() !== workSessionId))) {
    throw taskError('PROCESS_TASK_LIFETIME_REQUIRES_WORK_ID', 'Task-lifetime processes require an active owning work_id.');
  }
  if (args.work_id && context.taskId && String(args.work_id).trim() !== String(context.taskId).trim()) {
    throw taskError('PROCESS_SESSION_MISMATCH', 'The supplied work_id does not match the active process owner.');
  }
  if (lifecycle === 'task') {
    const bound = boundWorkspace();
    if (!bound || !sameWorkspaceReference(bound, workspace)) {
      throw taskError('PROCESS_TASK_WORKSPACE_REQUIRED', 'Task-lifetime processes require a durable work_id already bound to this workspace. Begin a work session with this workspace, or use the default persistent lifecycle.');
    }
  }
  return {
    lifecycle,
    maxLogBytes: clampNumber(args.maxLogBytes, 65536, 256 * 1024 * 1024, 16 * 1024 * 1024),
    startupWaitMs: clampNumber(args.startupWaitMs, 0, 30000, 750),
    select(processes, reuseFingerprint) {
      if (args.reuseExisting === false || !reuseFingerprint) return null;
      return [...processes.values()].find(record =>
        record.reuseFingerprint === reuseFingerprint
        && ['starting', 'running'].includes(record.status)
        && (record.lifecycle === 'persistent' || record.lifecycle === 'task')
        && !record.discarded
      ) || null;
    }
  };
}
