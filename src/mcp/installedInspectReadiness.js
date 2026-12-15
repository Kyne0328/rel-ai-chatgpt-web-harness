// Selected Inspect. The admitted query worker remains the only
// source of facts. The Rust owner never names a path, command, or provider.
import fs from 'node:fs';
import { workspaceSourceEntries } from '../workspaceSources.js';
import { installedActionTransport } from './installedActionProtocol.ts';

const WINDOW = 8192;
const BATCH = 64;
export function requireTurn(ok) {
  if (!ok) throw Object.assign(new Error('The admitted Inspect observation is unavailable.'),
    {code:'NATIVE_INSPECT_READINESS_UNAVAILABLE',retryable:false});
}

function codeUnits(value) {
  return Array.from({length:value.length},(_,i) => value.charCodeAt(i));
}

export async function inspectScope(workspace,config,args,context) {
  const indexedSymbol = args.action === 'symbol' || args.action === 'trace';
  const locationQuery = args.action === 'hover' || args.action === 'references' || args.action === 'definition' || args.action === 'implementation';
  const structural = args.action === 'semantic' || indexedSymbol || locationQuery || args.action === 'impact' || args.action === 'related' || args.action === 'architecture' || args.action === 'audit';
  const role = installedActionTransport(context.principal);
  const alias = workspace.alias, work = String(context.taskId || '').trim() || null;
  requireTurn(role && !context.isolatedExecution
    && context.authorizedWorkspaces?.includes(alias) && (!args.work_id || String(args.work_id).trim() === work)
    && (locationQuery || !Object.hasOwn(args,'path')));
  const {observeTaskHistoryClearRevision} = await import('../taskHistoryStorage.ts');
  const epoch = () => work ? Number(observeTaskHistoryClearRevision(config)) : null;
  const clearRevision = epoch();
  requireTurn(!work || (Number.isSafeInteger(clearRevision) && clearRevision >= 0));
  function identities() {
    const roots = structural ? workspaceSourceEntries(workspace).map(s => s.root) : [workspace.path];
    return roots.map(root => {
      const stat = fs.statSync(root,{bigint:true});
      requireTurn(stat.isDirectory());
      return [String(stat.dev),String(stat.ino)];
    });
  }
  const roots = identities();
  const request = Object.freeze({action:args.action,workspace:alias,work_id:work,clearRevision,
    rootIdentity:roots[0],maxFiles:args.maxFiles ?? null,refresh:args.refresh ?? null,
    ...(structural ? {secondaryIdentities:roots.slice(1),maxResults:args.maxResults ?? null} : {}),
    ...(indexedSymbol || (structural && args.action !== 'related' && args.symbol) ? {symbol:codeUnits(args.symbol)} : {}),
    ...(args.action === 'related' ? {query:codeUnits(args.query || args.symbol || '')} : {}),
    ...(args.action === 'impact' ? {pathCount:args.paths?.filter(Boolean).length ?? 0,maxDepth:args.maxDepth ?? null} : {}),
    ...(args.action === 'trace' ? {maxDepth:args.maxDepth ?? null} : {}),
    ...(locationQuery ? {location:Boolean(args.path && args.line != null && args.column != null)} : {})});
  function verify() {
    requireTurn(JSON.stringify(identities()) === JSON.stringify(roots)
      && workspace.alias === alias && context.authorizedWorkspaces?.includes(alias)
      && installedActionTransport(context.principal) === role && clearRevision === epoch()
      && (String(context.taskId || '').trim() || null) === work);
  }

  return {request,verify,alias};
}

export async function inspectReadiness(workspace,config,args,context,observe) {
  const registration = await import('../repository/intelligence/publicReadiness.js');
  requireTurn(registration.inspectReadiness === inspectReadiness && args.action === 'diagnostics'
    && typeof observe === 'function');
  const {request,verify,alias} = await inspectScope(workspace,config,args,context);

  const {invokeInstalledInspect} = await import('./installedRustActions.ts');
  return invokeInstalledInspect(config,request,context,readinessTurn({alias,verify,observe}));
}

export function readinessTurn({alias,verify,observe,start=0,audit=false}) {
  // Display slots may contain unpaired JS surrogates, or labels larger than
  // the entire private frame. Only matching input crosses the pipe, in UTF-16
  // windows. Rust selects each completed row once, in discovery order.
  let pending, source, facts, error, label;
  let next = start, sent = 0, answered = 0, offset = 0, sealed = false;
  const selected = [];
  const cancel = new AbortController();
  async function exchange({ordinal,selected:mask},signal) {
    requireTurn(ordinal === next++ && !sealed && !error && Array.isArray(mask)
      && mask.length === sent - answered && mask.every(flag => typeof flag === 'boolean'));
    signal.throwIfAborted();
    if (ordinal === start) {
      verify();
      try {
        source = await observe(AbortSignal.any([signal,cancel.signal]));
      } catch (failure) {
        signal.throwIfAborted();
        error = failure;
        return {kind:'failed'};
      }
      verify();
      requireTurn(source?.ok === true && source.workspace === alias && source.action === (audit ? 'audit' : 'diagnostics'));
      facts = audit ? source.readiness : source.facts;
      const {languages,commands,discoveryWarnings,validationCommands:levels} = facts;
      return {kind:'facts',generation:source.index.generation,languages,commandCount:commands.length,
        warningCount:discoveryWarnings.length,checkCounts:[levels.quick.length,levels.standard.length,levels.release.length],
        serverCount:audit ? 0 : source.languageServers.length};
    }
    const {commands} = facts;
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
      requireTurn(sealed && answered === facts.commands.length
        && body.ok === true && body.action === 'diagnostics' && body.index === source.index.generation
        && body.diagnosticCommands === selected.length && body.diagnosticsExecuted === false
        && typeof body.next === 'string' && body.languageServers === (audit ? 0 : source.languageServers.length)
        && body.intelligence?.mode === 'native' && body.intelligence?.primary === 'relai-native'
        && body.intelligence?.authority === 'repository-structural' && body.intelligence?.fallbackUsed === false);
      const {languages,discoveryWarnings,validationCommands:levels} = facts;
      requireTurn(JSON.stringify(Object.entries(body.languages)) === JSON.stringify(languages)
        && body.discoveryWarnings === (discoveryWarnings.length || undefined)
        && body.validationCommands?.quick === levels.quick.length
        && body.validationCommands.standard === levels.standard.length
        && body.validationCommands.release === levels.release.length);
      const readiness = {languages:body.languages,diagnosticCommands:selected,
        ...(body.discoveryWarnings ? {discoveryWarnings} : {}),validationCommands:levels,
        diagnosticsExecuted:body.diagnosticsExecuted,next:body.next};
      if (audit) return readiness;
      return {ok:body.ok,workspace:body.workspace,action:body.action,index:source.index,...readiness,
        languageServers:source.languageServers,intelligence:body.intelligence};
    }
  };
  return host;
}
