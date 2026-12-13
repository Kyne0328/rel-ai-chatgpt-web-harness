// Selected no-path Inspect only. The admitted query worker remains the only
// source of facts. The Rust owner never names a path, command, or provider.
import fs from 'node:fs';
import { installedActionTransport } from './installedActionProtocol.ts';

const WINDOW = 8192;
const BATCH = 64;
function requireTurn(ok) {
  if (!ok) throw Object.assign(new Error('The admitted Inspect observation is unavailable.'),
    {code:'NATIVE_INSPECT_READINESS_UNAVAILABLE',retryable:false});
}

export async function inspectReadiness(workspace,config,args,context,observe) {
  const registration = await import('../repository/intelligence/publicReadiness.js');
  const role = installedActionTransport(context.principal);
  const alias = workspace.alias, work = String(context.taskId || '').trim() || null;
  requireTurn(registration.inspectReadiness === inspectReadiness && role && !context.isolatedExecution
    && context.authorizedWorkspaces?.includes(alias) && (!args.work_id || String(args.work_id).trim() === work)
    && args.action === 'diagnostics' && !Object.hasOwn(args,'path') && typeof observe === 'function');
  const {observeTaskHistoryClearRevision} = await import('../taskHistoryStorage.ts');
  const epoch = () => work ? Number(observeTaskHistoryClearRevision(config)) : null;
  const clearRevision = epoch();
  requireTurn(!work || (Number.isSafeInteger(clearRevision) && clearRevision >= 0));
  const root = fs.statSync(workspace.path,{bigint:true});
  const request = Object.freeze({action:'diagnostics',workspace:alias,work_id:work,clearRevision,
    rootIdentity:[String(root.dev),String(root.ino)],maxFiles:args.maxFiles ?? null,refresh:args.refresh ?? null});
  function verify() {
    const now = fs.statSync(workspace.path,{bigint:true});
    requireTurn(now.isDirectory() && now.dev === root.dev && now.ino === root.ino
      && workspace.alias === alias && context.authorizedWorkspaces?.includes(alias)
      && installedActionTransport(context.principal) === role && clearRevision === epoch()
      && (String(context.taskId || '').trim() || null) === work);
  }

  // Display slots may contain unpaired JS surrogates, or labels larger than
  // the entire private frame. Only matching input crosses the pipe, in UTF-16
  // windows. Rust selects each completed row once, in discovery order.
  let pending, source, error, label;
  let next = 0, sent = 0, answered = 0, offset = 0, sealed = false;
  const selected = [];
  const cancel = new AbortController();
  async function exchange({ordinal,selected:mask},signal) {
    requireTurn(ordinal === next++ && !sealed && !error && Array.isArray(mask)
      && mask.length === sent - answered && mask.every(flag => typeof flag === 'boolean'));
    signal.throwIfAborted();
    if (!ordinal) {
      verify();
      try {
        source = await observe(AbortSignal.any([signal,cancel.signal]));
      } catch (failure) {
        signal.throwIfAborted();
        error = failure;
        return {kind:'failed'};
      }
      verify();
      requireTurn(source?.ok === true && source.workspace === alias && source.action === 'diagnostics');
      const {languages,commands,discoveryWarnings,validationCommands:levels} = source.facts;
      return {kind:'facts',generation:source.index.generation,languages,commandCount:commands.length,
        warningCount:discoveryWarnings.length,checkCounts:[levels.quick.length,levels.standard.length,levels.release.length],
        serverCount:source.languageServers.length};
    }
    const {commands} = source.facts;
    for (const accepted of mask) {
      const [key,command] = commands[answered++];
      if (accepted) selected.push({key,command});
    }
    if (sent === commands.length) {
      sealed = true;
      return {kind:'sealed'};
    }
    const parts = [];
    let remaining = WINDOW;
    while (remaining && sent < commands.length && parts.length < BATCH) {
      if (!offset) {
        const [key, command] = commands[sent];
        label = key + ' ' + command;
      }
      const end = Math.min(label.length,offset+remaining);
      parts.push(Buffer.from(label.slice(offset,end),'utf16le').toString('base64'));
      remaining -= end - offset;
      offset = end;
      if (offset === label.length) {
        offset = 0;
        sent++;
        label = undefined;
      }
    }
    return {kind:'labels',parts,splitLast:Boolean(offset)};
  }
  const host = {
    async exchange(message,signal) {
      requireTurn(Object.keys(message).length === 2);
      pending = exchange(message,signal);
      return {ordinal:message.ordinal,observation:await pending};
    },
    async drain() {
      cancel.abort();
      await pending;
    },
    async finish(body) {
      verify();
      requireTurn(body.workspace === alias);
      if (error) {
        requireTurn(body.ok === false && body.failed === true);
        throw error;
      }
      requireTurn(sealed && answered === source.facts.commands.length
        && body.ok === true && body.action === 'diagnostics' && body.index === source.index.generation
        && body.diagnosticCommands === selected.length && body.diagnosticsExecuted === false
        && typeof body.next === 'string' && body.languageServers === source.languageServers.length
        && body.intelligence?.mode === 'native' && body.intelligence?.primary === 'relai-native'
        && body.intelligence?.authority === 'repository-structural' && body.intelligence?.fallbackUsed === false);
      const {languages,discoveryWarnings,validationCommands:levels} = source.facts;
      requireTurn(JSON.stringify(Object.entries(body.languages)) === JSON.stringify(languages)
        && body.discoveryWarnings === (discoveryWarnings.length || undefined)
        && body.validationCommands?.quick === levels.quick.length
        && body.validationCommands.standard === levels.standard.length
        && body.validationCommands.release === levels.release.length);
      return {ok:body.ok,workspace:body.workspace,action:body.action,index:source.index,
        languages:body.languages,diagnosticCommands:selected,
        ...(body.discoveryWarnings ? {discoveryWarnings} : {}), validationCommands:levels,
        diagnosticsExecuted:body.diagnosticsExecuted,next:body.next,
        languageServers:source.languageServers,intelligence:body.intelligence};
    }
  };
  const {invokeInstalledInspectReadiness} = await import('./installedRustActions.ts');
  return invokeInstalledInspectReadiness(config,request,context,host);
}
