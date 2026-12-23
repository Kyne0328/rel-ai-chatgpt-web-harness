// A command can enter the installed control channel only with a lease minted
// here for an already-authorized operation. No public argument, process
// option, launch callback or environment variable can manufacture a lease.
import fs from 'node:fs';
import path from 'node:path';
import { createHash } from 'node:crypto';
import { constants } from 'node:os';
import { Socket } from 'node:net';
import { INSTALLED_READ_OWNER } from './installedReadOwnership.js';
import { encodeEditPatchTargets, gitFileStamp } from './installedEditPatch.js';
import { INSTALLED_ACTION_VERSION as version, installedActionEnvelope, installedActionTransport } from './installedActionProtocol.ts';

const leases = new WeakMap();
const MAX_OWNER_REPLY = 8192;

function unavailable(code = 'NATIVE_ACTION_OWNER_UNAVAILABLE') {
  return Object.assign(new Error('The installed command owner could not complete this request.'), {
    code, retryable:false, source:'rel-ai-mcp-process', operation:'execute'
  });
}

function identity(path, unsigned = false) {
  const stat = fs.statSync(path, {bigint:true});
  if (!stat.isDirectory()) throw unavailable();
  return unsigned ? pushGitDescriptorIdentity(stat) : [String(stat.dev),String(stat.ino)];
}

function fields(value, keys) {
  return value && typeof value === 'object' && !Array.isArray(value)
    && Object.keys(value).length === keys.length && keys.every(key => Object.hasOwn(value,key));
}

export function takeInstalledExecLease(file, args, options) {
  const lease = leases.get(options);
  if (!lease) return null;
  leases.delete(options);
  if (file !== lease.file || args !== lease.args || options.shell || options.cwd || options.commandString) throw unavailable();
  return lease;
}

// The pinned Rust owner uses a private, close-on-exec socket. Guest streams
// remain byte-for-byte stdin/stdout/stderr and cannot supply status or Go.
function connect(socket, frame, scope, state, live, started) {
  if (!(socket instanceof Socket) || !socket.writable || !socket.readable) throw unavailable();
  const { requestId, role } = frame;
  const transport = role === 'stdio' ? 'stdio' : role === 'authenticated-http' ? 'streamable-http' : null;
  let pending = Buffer.alloc(0), remaining = MAX_OWNER_REPLY;
  const fail = () => { state.invalid = true; socket.destroy(); };
  function accept(reply) {
    if (state.invalid || state.final || reply?.requestId !== requestId || reply.version !== version) return fail();
    if (fields(reply,['version','requestId','ready'])) {
      const ready = reply.ready;
      if (state.admitted || state.waitingForGo || !fields(ready,Object.keys(scope))
        || !Object.entries(scope).every(([key,value]) => ready[key] === value) || !live()) return fail();
      // Host queue admission has already completed. This single-use Go is
      // sent only after the existing durable process registration barrier.
      const go = () => {
        state.admitted = true;
        state.onGo?.();
        socket.write(JSON.stringify({version,requestId,runAdmitted:true}) + '\n');
      };
      if (state.beforeGo) {
        // Push rechecks the matching configured remote without returning
        // credential-bearing URL material to the Rust unit.
        state.waitingForGo = true;
        const checking = new AbortController();
        const abort = () => checking.abort();
        socket.once('close',abort);
        void Promise.resolve().then(() => state.beforeGo(checking.signal)).then(() => {
          if (state.invalid || state.admitted || socket.destroyed || !socket.writable || !live()) return fail();
          go();
        }).catch(fail).finally(() => socket.off('close',abort));
      } else go();
    } else if (fields(reply,['version','requestId','running'])) {
      if (!state.admitted || state.started || reply.running !== true) return fail();
      state.started = true;
      started();
    } else if (fields(reply,['version','requestId','dispatchReceipt'])) {
      const receipt = reply.dispatchReceipt;
      if (!state.started || state.receipt || !state.observe || !transport || !fields(receipt,['transport','method','routedBinding'])
        || receipt.transport !== transport || receipt.method !== 'tools/call' || receipt.routedBinding !== 'relai_exec:default') return fail();
      state.receipt = receipt;
    } else if (fields(reply,['version','requestId','ok','value']) && reply.ok === true && state.started) {
      const result = reply.value;
      if (state.worktree) {
        if (!fields(result,['coordinator','rootIdentity','worktree'])
          || result.coordinator !== state.worktree.coordinator
          || !Array.isArray(result.rootIdentity) || result.rootIdentity.length !== 2
          || !result.rootIdentity.every((value,i) => value === state.worktree.rootIdentity[i])
          || !['inside','not-inside'].includes(result.worktree)) return fail();
        state.final = result;
        return;
      }
      const completed = fields(result, ['ok','executed','commandSucceeded','exitCode','signal'])
        && result.ok === true && result.executed === true && typeof result.commandSucceeded === 'boolean'
        && Number.isInteger(result.exitCode) && result.exitCode >= -1 && result.exitCode <= 255
        && (result.signal === null || (Number.isSafeInteger(result.signal) && result.signal > 0));
      const failed = result?.ok === false && (result.errorCode === 'NATIVE_PROFILE_CHANGED'
        || (result.executed === false && result.errorCode === 'PROCESS_SPAWN_FAILED'));
      if (!completed && !failed) return fail();
      state.final = result;
    } else if (fields(reply,['version','requestId','ok','errorCode']) && reply.ok === false
      && typeof reply.errorCode === 'string' && /^[A-Z0-9_]{1,80}$/.test(reply.errorCode)) {
      state.final = {ok:false,executed:state.started,errorCode:reply.errorCode};
    } else fail();
  }
  socket.on('error',fail);
  socket.on('data',chunk => {
    remaining -= chunk.length;
    if (remaining < 0) return fail();
    pending = Buffer.concat([pending,chunk]);
    try {
      for (let end; !state.invalid && (end=pending.indexOf(10)) >= 0;) {
        const line = pending.subarray(0,end);
        pending = pending.subarray(end+1);
        accept(JSON.parse(line.toString('utf8')));
      }
    } catch { fail(); }
  });
  socket.once('end',() => { state.complete = !pending.length && Boolean(state.final); });
  socket.write(frame.bytes);
}

function observedOutcome(state, processResult, isolated) {
  const result = { ...processResult };
  const valid = state.complete && !state.invalid && result.exitCode === 0 && !result.signal;
  const physical = valid && state.final;
  if (isolated) isolated.safeToCleanup = result.terminationConfirmed === true;
  if (result.timedOut || result.cancelled || result.executed === false) {
    // A deadline or cancellation may terminate the whole group before
    // receipt. Never claim the controller's exit status was the command's.
    return { ...result, executed:state.started, commandSucceeded:false, exitCode:-1 };
  }
  if (physical && physical.errorCode === 'PROCESS_SPAWN_FAILED') {
    if (isolated) throw unavailable('ISOLATION_RUNTIME_UNAVAILABLE');
    return { ...result, executed:false, exitCode:-1, spawnError:true, error:'Could not start the requested executable.' };
  }
  if (!state.started && (!state.admitted || physical?.executed === false)) {
    throw unavailable(physical?.errorCode);
  }
  if (!physical || physical.ok !== true) {
    // A lost post-Go response is not a pre-effect failure. Keep the journal,
    // output and uncertainty; no fallback invocation and no unsafe retry.
    return { ...result, executed:true, exitCode:physical?.exitCode ?? -1, receiptMissing:true, retryable:false };
  }
  const signal = physical.signal && Object.keys(constants.signals).find(key => constants.signals[key] === physical.signal);
  if (state.receipt) {
    const productionDispatch = {entrypoint:'installed-production-default',...state.receipt,handler:'rust',
      implementationCrate:'relai-mcp',usedLegacyFallback:false,correlation:state.requestId};
    try { fs.writeSync(2,'REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH=' + JSON.stringify({productionDispatch,childPid:state.childPid}) + '\n'); }
    catch { /* Evidence failure cannot turn a completed command into a retry. */ }
  }
  return { ...result, exitCode:physical.exitCode, commandSucceeded:physical.commandSucceeded, ...(signal ? {signal} : {}) };
}

// Apply can mutate after Go even if the owned control socket never delivers
// Running. Keep this projection local to unified Edit; Exec and check keep
// their existing process result semantics.
export function installedEditApplyObservation() {
  return installedFixedMutationObservation();
}

// Only selected Commit uses the thrown-error disposition. This state cannot
// start any command without the existing installed owner's minted lease.
export function installedCommitCommandObservation(onGo) {
  return installedFixedMutationObservation(onGo);
}

// Push marks its effect attempted only after the fresh remote check.
export function installedPushCommandObservation(markAttempted,beforeGo) {
  return installedFixedMutationObservation(markAttempted,beforeGo);
}

function installedFixedMutationObservation(onGo,beforeGo) {
  const state = {admitted:false,started:false,invalid:false,complete:false,onGo,beforeGo};
  let confirmedRefusal = false;
  return Object.freeze({
    connect:(socket,frame,scope,live,started) => connect(socket,frame,scope,state,live,started),
    outcome(result) {
      const settled = state.complete && !state.invalid && result.exitCode === 0 && !result.signal
        && result.terminationConfirmed === true && !result.forcedTermination
        && !result.outputFinalizationTimedOut && !result.mutationOwnershipPersistenceError;
      const interrupted = result.timedOut || result.cancelled || result.executed === false;
      const physical = settled ? state.final : null;
      // The authenticated, fully drained refusal is ordered before Running.
      if (!state.started && physical?.executed === false) {
        confirmedRefusal = true;
        throw Object.assign(unavailable(physical.errorCode),{executed:false});
      }
      if (!state.admitted) {
        if (interrupted) return observedOutcome(state,result,null);
        throw Object.assign(unavailable(),{executed:false});
      }
      const spawnRefused = physical?.executed === false && physical.errorCode === 'PROCESS_SPAWN_FAILED';
      if (!state.started || interrupted || (physical?.ok !== true && !spawnRefused)) {
        return {...result,executed:true,exitCode:-1,commandSucceeded:false,receiptMissing:true,retryable:false};
      }
      return observedOutcome(state,result,null);
    },
    failure(cause) {
      if (!state.admitted || confirmedRefusal) {
        const detail = cause instanceof Error ? cause.message : 'The installed Commit command could not begin.';
        return Object.assign(new Error(detail,{cause}),{
          code:typeof cause?.code === 'string' ? cause.code : 'PUBLISH_COMMIT_UNAVAILABLE',
          executed:false,retryable:false
        });
      }
      // Once a Go write was attempted, even a synchronous write/setup error
      // cannot disprove delivery. Do not trust an outer error's executed bit.
      return Object.assign(new Error('The installed Commit command outcome could not be verified.',{cause}),{
        code:'PUBLISH_COMMIT_OUTCOME_UNKNOWN',executed:true,receiptMissing:true,retryable:false
      });
    }
  });
}

// Non-zero exits are valid observations. The host supplies cancellation and
// queue facts but never infers command success from the supervisor exit code.
export function projectReceipt(result) {
  if (result.receiptMissing || typeof result.commandSucceeded !== 'boolean') return null;
  return {
    executed:result.executed === true, timedOut:result.timedOut === true,
    cancelled:result.cancelled === true && result.timedOut !== true,
    queueTimedOut:result.queueTimedOut === true, commandSucceeded:result.commandSucceeded
  };
}

export async function executeCommand(details) {
  return runAdmittedCommand(details, null);
}

// A diagnostic unit is an already-selected shell check, not a second public
// Exec request. Preserve the stock /bin/sh -c (never login-shell) semantics
// and use the same pinned native owner, descriptor lease and journalled group.
// There is no public command hook or receipt for a nested guest.
export async function executeDiagnosticUnit({ workspace, config, context, command, options, clearRevision, rootIdentity }) {
  const { relaiDiagnosticsRun } = await import('./installedDiagnostics.js');
  const registration = await import('../bridge/diagnosticsRunner.js');
  if (registration.relaiDiagnosticsRun !== relaiDiagnosticsRun || context.isolatedExecution
    || command === 'git' || typeof command !== 'string' || !command.trim()) throw unavailable();
  const { cwd, timeout, signal, maxOutputBytes } = options;
  const relative = path.relative(workspace.path, cwd);
  if (path.isAbsolute(relative) || relative.split(path.sep).includes('..')) throw unavailable();
  const outcome = await runAdmittedCommand({ workspace, config, context, args:{},
    invocation:{executable:'/bin/sh',argv:['-c',command]},
    cwd:{absolutePath:cwd,relativePath:relative || '.'},
    options:{ timeout, signal, maxOutputBytes, resourceClass:'heavy', resourceOwner:workspace.alias }
  }, {clearRevision, rootIdentity});
  if (outcome.receiptMissing) throw unavailable('PROCESS_TERMINATION_UNCERTAIN');
  return { ...outcome, ok:outcome.commandSucceeded === true && outcome.executed !== false
    && !outcome.timedOut && !outcome.cancelled && outcome.terminationConfirmed === true };
}

// Only a selected candidate of the current Checks plan reaches this
// private stream. No caller-supplied shell, argv, environment or input.
export async function executeCheckUnit({workspace,config,context,command,options,clearRevision,rootIdentity,
  coordinator,position,candidateCount,text}) {
  const { relaiVerify } = await import('./installedChecks.js');
  const registration = await import('../bridge/validation.js');
  if (registration.relaiVerify !== relaiVerify || context.isolatedExecution
    || typeof command !== 'string' || command === 'git' || !command.trim()
    || command.length > (text === true ? 100000 : 20000)) throw unavailable();
  const { cwd, timeout, signal, maxOutputBytes, outputSpillTaskId, resourceClass } = options;
  const relative = path.relative(workspace.path, cwd);
  if (path.isAbsolute(relative) || relative.split(path.sep).includes('..')) throw unavailable();
  const result = await runAdmittedCommand({workspace,config,context,args:{},invocation:{},
    cwd:{absolutePath:cwd,relativePath:relative || '.'},
    options:{timeout,signal,maxOutputBytes,outputSpillTaskId,resourceClass,resourceOwner:workspace.alias}
  }, {clearRevision,rootIdentity,checks:{coordinator,position,candidateCount,text,command}});
  if (result.receiptMissing) throw unavailable('PROCESS_TERMINATION_UNCERTAIN');
  return { ...result, ok:result.commandSucceeded === true && result.executed !== false
    && !result.timedOut && !result.cancelled && result.terminationConfirmed === true };
}

// Node's bigint stat can expose the signed view of a kernel u64.
// Retain all identity bits in the decimal spelling expected by Rust.
export function pushGitDescriptorIdentity(stat) {
  return [stat.dev,stat.ino].map(value => BigInt.asUintN(64,value).toString());
}

// Publish worktree probes are private units, never public Exec requests.
// Only the corresponding live installed registration can ask for one.
export async function executePushWorktree(options) {
  const { pushBranch } = await import('./installedPush.js');
  const registration = await import('../repo/publicPush.js');
  if (registration.pushBranch !== pushBranch) throw unavailable();
  return executeGitWorktree('push-worktree',options);
}

async function verifyPushOwner(workspace,context,coordinator,gitStamp,verify) {
  if (INSTALLED_READ_OWNER !== 'linux-x64-deb-rust'
    || installedActionTransport(context.principal) !== 'authenticated-http'
    || workspace.directFilesystem === true || context.isolatedExecution
    || typeof coordinator !== 'string' || typeof gitStamp !== 'function' || typeof verify !== 'function')
    throw unavailable('PUBLISH_PUSH_UNAVAILABLE');
  const {pushBranch} = await import('./installedPush.js');
  const publicOwner = await import('../repo/publicPush.js');
  const effectOwner = await import('../repo/pushEffectOwner.js');
  if (publicOwner.pushBranch !== pushBranch || effectOwner.runPushEffect !== executePushCommand
    || effectOwner.readPushRemoteNames !== executePushRemoteNames
    || effectOwner.readPushRemoteUrls !== executePushRemoteUrls
    || effectOwner.readPushReference !== executePushReference) throw unavailable('PUBLISH_PUSH_UNAVAILABLE');
  verify();
}

/** @knipdynamic Debian selects this fixed observation instead of the stock Git listing. */
export function executePushRemoteNames(options) {
  return executePushObservation(options,{action:'push-remotes'});
}

/** @knipdynamic The same configured-name probe runs for selection and both pre-Go checks. */
export function executePushRemoteUrls(options) {
  if (typeof options.remote !== 'string') throw unavailable('PUBLISH_PUSH_UNAVAILABLE');
  return executePushObservation(options,{action:'push-urls',remote:options.remote});
}

/** @knipdynamic Debian selects this fixed reference observation in the installed Push host. */
export function executePushReference(options) {
  if (options.probe !== 'branch' && options.probe !== 'head') throw unavailable('PUBLISH_PUSH_UNAVAILABLE');
  return executePushObservation(options,{action:'push-ref',probe:options.probe});
}

async function executePushObservation({workspace,config,context,options,coordinator,
  clearRevision,rootIdentity,gitStamp,verify},intent) {
  await verifyPushOwner(workspace,context,coordinator,gitStamp,verify);
  const {signal,timeout} = options;
  const deadlineAtMs = Math.min(context.deadlineAtMs > 0 ? context.deadlineAtMs : Infinity,Date.now() + timeout);
  const result = await runAdmittedCommand({workspace,config,context,args:{},invocation:{executable:'git'},
    cwd:{absolutePath:workspace.path,relativePath:'.'},
    options:{signal,timeout,deadlineAtMs,...(intent.probe === 'head' && {maxOutputBytes:4096}),resourceOwner:workspace.alias}
  },{clearRevision,rootIdentity,coordinator,gitStamp,pushObservation:{intent,verify}});
  if (result.receiptMissing) throw unavailable('PUBLISH_PUSH_UNAVAILABLE');
  const {internalReadOnlyProcessOutcome} = await import('../process.js');
  return internalReadOnlyProcessOutcome(result);
}

/** @knipdynamic The selected Debian package replaces the stock Push effect with this private owner. */
export async function executePushCommand({workspace,config,context,options,remote,branch,dryRun,setUpstream,
  coordinator,clearRevision,rootIdentity,gitStamp,verify,beforeGo,markAttempted}) {
  if (typeof beforeGo !== 'function' || typeof markAttempted !== 'function'
    || typeof remote !== 'string' || typeof branch !== 'string'
    || typeof dryRun !== 'boolean' || typeof setUpstream !== 'boolean') throw unavailable('PUBLISH_PUSH_UNAVAILABLE');
  await verifyPushOwner(workspace,context,coordinator,gitStamp,verify);
  const observation = installedPushCommandObservation(markAttempted,beforeGo);
  const {signal,timeout} = options;
  const deadlineAtMs = Math.min(context.deadlineAtMs > 0 ? context.deadlineAtMs : Infinity,Date.now() + timeout);
  const outcome = await runAdmittedCommand({workspace,config,context,args:{},invocation:{executable:'git'},
    cwd:{absolutePath:workspace.path,relativePath:'.'},
    // The existing process owner applies the exact stock filtered
    // credential environment. Only the private command socket receives it.
    options:{signal,timeout,deadlineAtMs,inheritCredentials:true,resourceOwner:workspace.alias}
  },{clearRevision,rootIdentity,coordinator,gitStamp,pushEffect:{remote,branch,dryRun,setUpstream,verify,observation}});
  if (outcome.receiptMissing) throw unavailable(dryRun ? 'PUBLISH_PUSH_UNAVAILABLE' : 'PUBLISH_PUSH_OUTCOME_UNKNOWN');
  return outcome;
}

export async function executeCommitWorktree(options) {
  const { commit } = await import('./installedCommit.js');
  const registration = await import('../repo/publicCommit.js');
  if (registration.commit !== commit) throw unavailable();
  return executeGitWorktree('commit-worktree',options);
}

export async function executeDraftPrWorktree(options) {
  const { draftPr } = await import('./installedDraftPr.js');
  const registration = await import('../repo/publicDraftPr.js');
  if (registration.draftPr !== draftPr) throw unavailable();
  return executeGitWorktree('draft-pr-worktree',options);
}

export async function executeEditWorktree(options) {
  const { executeEdit } = await import('./installedEdit.js');
  const registration = await import('../bridge/editOwner.js');
  if (registration.executeEdit !== executeEdit || options.workspace.directFilesystem === true) throw unavailable();
  return executeGitWorktree('edit-worktree',options);
}

// Two fixed subordinate phases of the same already authorized Edit. The
// existing mutation process runner must own the apply child and its drain.
export async function executeEditPatchUnit({workspace,config,context,action,input,receipt,targets,
  coordinator,clearRevision,rootIdentity,options,gitStamp}) {
  const { executeEdit } = await import('./installedEdit.js');
  const registration = await import('../bridge/editOwner.js');
  if (registration.executeEdit !== executeEdit || workspace.directFilesystem === true || context.isolatedExecution
    || !['edit-patch-check','edit-patch-apply'].includes(action) || (action === 'edit-patch-apply') !== Boolean(targets)
    || typeof coordinator !== 'string' || !coordinator || typeof input !== 'string') throw unavailable();
  const deadlineAtMs = Math.min(context.deadlineAtMs > 0 ? context.deadlineAtMs : Infinity,
    Date.now() + options.timeout);
  const wire = targets ? encodeEditPatchTargets(targets) : null;
  return runAdmittedCommand({workspace,config,context,args:{},invocation:{executable:'git'},
    cwd:{absolutePath:workspace.path,relativePath:'.'},
    // No caller passed env/credential options. The existing process owner
    // creates the identical stock filtered childEnvironment below.
    options:{timeout:options.timeout,signal:options.signal,maxOutputBytes:options.maxOutputBytes,
      input:input + (wire?.bytes ?? ''),deadlineAtMs,resourceOwner:workspace.alias}
  }, {clearRevision,rootIdentity,coordinator,editPatch:{action,receipt,targets:wire?.descriptor ?? null,gitStamp}});
}

// The existing installed Commit registration is the only caller. Targets are
// normalized labels, not argv; Commit's Rust guest independently shapes Git.
const COMMIT_INDEX_COMMANDS = new Set(['add','staged','record','reset-selected']);
const COMMIT_STATUS_COMMANDS = new Set(['status','status-exact']);
const COMMIT_READ_COMMANDS = new Set(['index-location','repository-root','staged','verify-head',...COMMIT_STATUS_COMMANDS]);
export async function executeCommitCommand({workspace,config,context,options,verb,paths,message,index,
  coordinator,clearRevision,rootIdentity,gitStamp,verify,onGo}) {
  const observation = installedCommitCommandObservation(verb === 'record' ? onGo : undefined);
  try {
    if (INSTALLED_READ_OWNER !== 'linux-x64-deb-rust'
      || installedActionTransport(context.principal) !== 'authenticated-http') throw unavailable();
    const { commit } = await import('./installedCommit.js');
    const registration = await import('../repo/publicCommit.js');
    if (registration.commit !== commit || workspace.directFilesystem === true || context.isolatedExecution
      || !(COMMIT_INDEX_COMMANDS.has(verb) || COMMIT_READ_COMMANDS.has(verb))
      || COMMIT_INDEX_COMMANDS.has(verb) !== Boolean(index)
      || (verb === 'record') !== (typeof message === 'string')
      || typeof gitStamp !== 'function' || typeof verify !== 'function' || !Array.isArray(paths)
      || (verb === 'status' && paths.length !== 0) || (verb === 'status-exact' && !(paths.length > 0 && paths.length <= 100))
      || paths.some(label => typeof label !== 'string' || !label || label.includes('\0'))) throw unavailable();
    const input = paths.length ? paths.join('\0') + '\0' : '';
    const targetBytes = Buffer.byteLength(input);
    if (targetBytes > 8 * 1024 * 1024) throw unavailable();
    const {signal,timeout,maxOutputBytes,preserveOutputWhitespace} = options;
    const deadlineAtMs = Math.min(context.deadlineAtMs > 0 ? context.deadlineAtMs : Infinity, Date.now() + timeout);
    return await runAdmittedCommand({workspace,config,context,args:{},invocation:{executable:'git'},
      cwd:{absolutePath:workspace.path,relativePath:'.'},
      options:{signal,timeout,deadlineAtMs,maxOutputBytes,preserveOutputWhitespace,input,resourceOwner:workspace.alias}
    }, {clearRevision,rootIdentity,coordinator,gitStamp,commitCommand:{
      verb,message,index,verify,observation,targetBytes,targetSha256:createHash('sha256').update(input).digest('hex')
    }});
  } catch (error) {
    // Keep the existing Git observation scheduler's unconfirmed-process
    // evidence, rather than hiding it in the mutation-specific error.
    if (COMMIT_STATUS_COMMANDS.has(verb) && error?.executed === true && error.terminationConfirmed === false) throw error;
    throw observation.failure(error);
  }
}

// The Debian package replaces the two legacy standalone Git reads with this
// typed, descriptor-pinned owner. Its only inputs are the approved commit pair.
/** @knipdynamic The selected Debian package generates this import when replacing the stock Git diff owner. */
export async function executeDraftDiffUnit({workspace,config,context,commits,nameOnly,coordinator,
  clearRevision,rootIdentity,gitStamp,verify}) {
  if (INSTALLED_READ_OWNER !== 'linux-x64-deb-rust'
    || installedActionTransport(context.principal) !== 'authenticated-http'
    || workspace.directFilesystem === true || context.isolatedExecution
    || typeof coordinator !== 'string' || typeof nameOnly !== 'boolean'
    || typeof gitStamp !== 'function' || typeof verify !== 'function'
    || !Array.isArray(commits) || commits.length !== 2
    || commits.some(oid => typeof oid !== 'string' || !/^(?:[a-f0-9]{40}|[a-f0-9]{64})$/i.test(oid))
    || commits[0].length !== commits[1].length) throw unavailable('DRAFT_PR_UNAVAILABLE');
  const {draftPr} = await import('./installedDraftPr.js');
  const publicOwner = await import('../repo/publicDraftPr.js');
  const diffOwner = await import('../repo/draftDiffOwner.js');
  if (publicOwner.draftPr !== draftPr || diffOwner.runDraftDiffObservation !== executeDraftDiffUnit)
    throw unavailable('DRAFT_PR_UNAVAILABLE');
  verify();
  const deadlineAtMs = Math.min(context.deadlineAtMs > 0 ? context.deadlineAtMs : Infinity, Date.now() + 60000);
  const result = await runAdmittedCommand({workspace,config,context,args:{},invocation:{executable:'git'},
    cwd:{absolutePath:workspace.path,relativePath:'.'},
    options:{timeout:60000,signal:context.signal,deadlineAtMs,maxOutputBytes:2*1024*1024,
      preserveOutputWhitespace:nameOnly,resourceOwner:workspace.alias}
  },{clearRevision,rootIdentity,coordinator,gitStamp,draftDiff:{commits,nameOnly,verify}});
  if (result.receiptMissing) throw unavailable('DRAFT_PR_UNAVAILABLE');
  const {internalReadOnlyProcessOutcome} = await import('../process.js');
  return internalReadOnlyProcessOutcome(result);
}

// Like the paired diff owner, this is a package-only fixed Git unit.
const DRAFT_REF_KINDS = new Set(['current','remotes','symbolic','local','resolve','cached']);
/** @knipdynamic The selected Debian package generates this import when replacing the stock Git ref owner. */
export async function executeDraftRefUnit({workspace,config,context,probe,coordinator,
  clearRevision,rootIdentity,gitStamp,verify}) {
  if (INSTALLED_READ_OWNER !== 'linux-x64-deb-rust'
    || installedActionTransport(context.principal) !== 'authenticated-http'
    || workspace.directFilesystem === true || context.isolatedExecution
    || typeof coordinator !== 'string' || typeof gitStamp !== 'function' || typeof verify !== 'function'
    || !DRAFT_REF_KINDS.has(probe?.kind)) throw unavailable('DRAFT_PR_UNAVAILABLE');
  const {draftPr} = await import('./installedDraftPr.js');
  const publicOwner = await import('../repo/publicDraftPr.js');
  const diffOwner = await import('../repo/draftDiffOwner.js');
  if (publicOwner.draftPr !== draftPr || diffOwner.runDraftRefObservation !== executeDraftRefUnit)
    throw unavailable('DRAFT_PR_UNAVAILABLE');
  // This exactly follows Node's UTF-8 argv encoding for opaque UTF-16
  // commit-ish strings; Draft's original response labels are untouched.
  if (probe.kind === 'resolve') {
    if (typeof probe.base !== 'string' || typeof probe.head !== 'string') throw unavailable('DRAFT_PR_UNAVAILABLE');
    // Like the stock process boundary, an unexecutable argument fails before
    // Git starts. Do not turn invalid text into an owner-loss error or echo it.
    if (probe.base.includes('\0') || probe.head.includes('\0'))
      throw new TypeError('A pull request reference must be a string without null bytes.');
    probe = {kind:'resolve',base:Buffer.from(probe.base).toString('utf8'),head:Buffer.from(probe.head).toString('utf8')};
  }
  verify();
  const deadlineAtMs = Math.min(context.deadlineAtMs > 0 ? context.deadlineAtMs : Infinity, Date.now() + 30000);
  const result = await runAdmittedCommand({workspace,config,context,args:{},invocation:{executable:'git'},
    cwd:{absolutePath:workspace.path,relativePath:'.'},
    options:{timeout:30000,signal:context.signal,deadlineAtMs,
      ...(probe.kind === 'resolve' && {maxOutputBytes:4096}),resourceOwner:workspace.alias}
  },{clearRevision,rootIdentity,coordinator,gitStamp,draftRef:{probe,verify}});
  if (result.receiptMissing) throw unavailable('DRAFT_PR_UNAVAILABLE');
  const {internalReadOnlyProcessOutcome} = await import('../process.js');
  return internalReadOnlyProcessOutcome(result);
}

function executeGitWorktree(worktreeAction,{workspace,config,context,options,coordinator,clearRevision,rootIdentity,gitStamp}) {
  if (context.isolatedExecution || typeof coordinator !== 'string' || !coordinator) throw unavailable();
  const { signal, timeout } = options;
  const deadlineAtMs = Math.min(context.deadlineAtMs > 0 ? context.deadlineAtMs : Infinity, Date.now() + timeout);
  return runAdmittedCommand({workspace,config,context,args:{},invocation:{executable:'git'},
    cwd:{absolutePath:workspace.path,relativePath:'.'},
    options:{signal,timeout,deadlineAtMs,maxOutputBytes:4096,resourceOwner:workspace.alias}
  }, {clearRevision,rootIdentity,coordinator,worktreeAction,gitStamp});
}

async function runAdmittedCommand({ workspace, config, args, context, invocation, cwd, options }, unit) {
  // A private source import cannot claim a production dispatch. Installed
  // packaging replaces exactly the owner module, not the admission policy.
  const registration = await import('../bridge/execOwner.js');
  if (registration.executeCommand !== executeCommand) throw unavailable();
  const role = installedActionTransport(context.principal);
  if (!role || process.platform !== 'linux' || process.arch !== 'x64'
    || !context.authorizedWorkspaces?.includes(workspace.alias)) throw unavailable('AUTHORIZATION_DENIED');
  const workId = String(context.taskId || args.work_id || '').trim() || null;
  const isolated = context.isolatedExecution;
  if (isolated && (!workId || isolated.image !== args.containerImage || args.input != null || Object.keys(args.env || {}).length)) {
    throw unavailable('ISOLATION_UNSUPPORTED_INPUT');
  }
  const {openInstalledActionOwner} = await import('../nativeOrdinaryRead.js');
  const {runProcess,runReadOnlyProcess} = await import('../process.js');
  const {resolveGitExecutable} = await import('../gitExecutable.js');
  const {observeTaskHistoryClearRevision} = await import('../taskHistoryStorage.ts');
  const revision = () => workId ? Number(observeTaskHistoryClearRevision(config)) : null;
  const clearRevision = revision();
  if (workId && (!Number.isSafeInteger(clearRevision) || clearRevision < 0)) throw unavailable('TASK_HISTORY_UNAVAILABLE');
  const scope = {workspaceAlias:workspace.alias,workId,workPhase:workId ? 'active' : 'independent',clearRevision};
  const commit = unit?.commitCommand, draftDiff = unit?.draftDiff, draftRef = unit?.draftRef;
  const push = unit?.pushEffect, pushObservation = unit?.pushObservation;
  const live = () => {
    if (options.signal?.aborted || (options.deadlineAtMs > 0 && Date.now() >= options.deadlineAtMs)
      || clearRevision !== revision() || installedActionTransport(context.principal) !== role) return false;
    commit?.verify();
    draftDiff?.verify();
    draftRef?.verify();
    push?.verify();
    pushObservation?.verify();
    return true;
  };
  if (!live()) throw unavailable();
  const worktree = unit?.worktreeAction ? unit : null;
  const patch = unit?.editPatch;
  const ownedOutcome = commit?.observation ?? push?.observation ?? (patch?.action === 'edit-patch-apply' ? installedEditApplyObservation() : null);
  const treeAction = worktree?.worktreeAction;
  const unsigned = Boolean(patch || commit || draftDiff || draftRef || push || pushObservation)
    || ['commit-worktree','draft-pr-worktree','edit-worktree'].includes(treeAction)
    || (treeAction === 'push-worktree' && Boolean(unit?.gitStamp));
  const rootIdentity = identity(workspace.path,unsigned), cwdIdentity = identity(cwd.absolutePath,unsigned);
  if (unit && (unit.clearRevision !== clearRevision
    || rootIdentity.some((value, i) => value !== unit.rootIdentity[i]))) throw unavailable('TASK_HISTORY_UNAVAILABLE');
  const observe = !unit && process.env.REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH === '1' && role !== 'developer-loopback-http';
  const state = { observe, worktree, admitted:false, started:false, invalid:false, complete:false };
  const binary = await openInstalledActionOwner(config).catch(() => { throw unavailable(); });
  const file = '/proc/' + process.pid + '/fd/' + binary.fd;
  const ownerArgs = Object.freeze(['--installed-mcp-action',role,'--exec-stdio']);
  const owned = Object.freeze({...options,
    ...(isolated ? {timeout:options.timeout || 10 * 60_000} : {})});
  try {
    const owner = Object.freeze({
      file, args:ownerArgs,
      environment:Object.freeze(Object.fromEntries(['HOME','REL_AI_MCP_CONFIG','REL_AI_MCP_STATE_DIR',
        ...(worktree ? ['PATH','XDG_CONFIG_HOME'] : [])]
        .flatMap(key => process.env[key] === undefined ? [] : [[key,process.env[key]]]))),
      connect(socket,environment,hooksPath,started,childPid) {
        if (observe && INSTALLED_READ_OWNER === 'linux-x64-deb-rust'
          && process.env.REL_AI_MCP_PARENT_CONTROL === '1' && role === 'authenticated-http'
          && Number.isSafeInteger(childPid) && childPid > 0) state.childPid = childPid;
        const host = {workspaceAlias:workspace.alias,workId,clearRevision,rootIdentity,cwdIdentity,
          environment:worktree ? {} : environment,
          ...(invocation.command ? {shell:invocation.processExecutable} : {}),
          ...(!isolated && invocation.executable === 'git' ? {git:{executable:resolveGitExecutable() || 'git',hooksPath}} : {}),
          ...(isolated ? {volume:isolated.volume} : {}),
          ...(options.deadlineAtMs > 0 ? {deadlineAtMs:Math.floor(options.deadlineAtMs)} : {})};
        let gitIdentity;
        if (worktree || patch || commit || draftDiff || draftRef || push || pushObservation) {
          if (!path.isAbsolute(host.git.executable)) throw unavailable();
          const stat = fs.statSync(host.git.executable,{bigint:true});
          if (!stat.isFile()) throw unavailable();
          gitIdentity = pushGitDescriptorIdentity(stat);
          if (patch && !patch.gitStamp(host.git.executable,gitFileStamp(stat))) throw unavailable('EDIT_PATCH_STALE');
          if (unit?.gitStamp && !unit.gitStamp(host.git.executable,gitFileStamp(stat)))
            throw unavailable(push || pushObservation || worktree?.worktreeAction === 'push-worktree' ? 'PUBLISH_PUSH_UNAVAILABLE'
              : draftDiff || draftRef || worktree?.worktreeAction === 'draft-pr-worktree' ? 'DRAFT_PR_UNAVAILABLE' : 'PUBLISH_COMMIT_STALE');
        }
        const frame = installedActionEnvelope(context.principal, patch ? {
          method:'tools/call',tool:'relai_edit',
          arguments:{action:patch.action,workspace:workspace.alias,workId,host,
            coordinator:unit.coordinator,gitIdentity,targets:patch.targets,...patch.receipt}
        } : commit ? {
          method:'tools/call',tool:'relai_publish',
          arguments:{action:'commit-command',workspace:workspace.alias,workId,host,coordinator:unit.coordinator,
            gitIdentity,verb:commit.verb,message:commit.message,index:commit.index,
            targetBytes:commit.targetBytes,targetSha256:commit.targetSha256}
        } : pushObservation ? {
          method:'tools/call',tool:'relai_publish',
          arguments:{...pushObservation.intent,workspace:workspace.alias,workId,host,coordinator:unit.coordinator,gitIdentity}
        } : push ? {
          method:'tools/call',tool:'relai_publish',
          arguments:{action:'push-command',workspace:workspace.alias,workId,host,coordinator:unit.coordinator,
            gitIdentity,remote:push.remote,branch:push.branch,dryRun:push.dryRun,setUpstream:push.setUpstream}
        } : draftDiff ? {
          method:'tools/call',tool:'relai_publish',
          arguments:{action:'draft-diff',workspace:workspace.alias,workId,host,coordinator:unit.coordinator,
            gitIdentity,commits:draftDiff.commits,nameOnly:draftDiff.nameOnly}
        } : draftRef ? {
          method:'tools/call',tool:'relai_publish',
          arguments:{action:'draft-ref',workspace:workspace.alias,workId,host,coordinator:unit.coordinator,
            gitIdentity,probe:draftRef.probe}
        } : worktree ? {
          method:'tools/call',tool:worktree.worktreeAction === 'edit-worktree' ? 'relai_edit' : 'relai_publish',
          arguments:{action:worktree.worktreeAction,
            workspace:workspace.alias,workId,host,coordinator:worktree.coordinator,gitIdentity}
        } : unit?.checks ? {
          method:'tools/call',tool:'relai_validate',arguments:{action:'checks-unit',
            workspace:workspace.alias,workId,cwd:cwd.relativePath,host,...unit.checks}
        } : {method:'tools/call',tool:'relai_exec',arguments:{
          workspace:workspace.alias,workId,cwd:cwd.relativePath,host,
          ...(invocation.command ? {command:invocation.command} : {executable:invocation.executable,argv:invocation.argv}),
          ...(isolated ? {containerImage:isolated.image} : {})
        }},observe);
        if (!frame || frame.role !== role) throw unavailable();
        state.requestId = frame.requestId;
        if (ownedOutcome) ownedOutcome.connect(socket,frame,scope,live,started);
        else connect(socket,frame,scope,state,live,started);
      }
    });
    leases.set(owned,owner);
    if (isolated) isolated.started = true;
    // The fixed observation must not acquire/clear a mutation journal.
    // Keep the exact leased options object and the supervised process group.
    const launch = worktree || draftDiff || draftRef || pushObservation || patch?.action === 'edit-patch-check' || COMMIT_READ_COMMANDS.has(commit?.verb)
      ? runReadOnlyProcess : runProcess;
    const result = await launch(file,ownerArgs,owned,config);
    if (worktree) {
      options.signal?.throwIfAborted();
      if (!live() || !state.complete || state.invalid || !state.started || !state.final?.worktree
        || !result.executed || result.exitCode !== 0 || result.signal || result.timedOut || result.cancelled
        || result.terminationConfirmed !== true || result.forcedTermination || result.outputFinalizationTimedOut
        || result.mutationOwnershipPersistenceError || result.stdoutBytes || result.stderrBytes) {
        const code = worktree.worktreeAction === 'edit-worktree' ? 'EDIT_OWNER_UNAVAILABLE'
          : worktree.worktreeAction === 'draft-pr-worktree' ? 'DRAFT_PR_UNAVAILABLE'
            : worktree.worktreeAction === 'commit-worktree' ? 'PUBLISH_COMMIT_UNAVAILABLE' : 'PUBLISH_PUSH_UNAVAILABLE';
        throw unavailable(code);
      }
      return state.final;
    }
    if (ownedOutcome) return ownedOutcome.outcome(result);
    if (patch && !state.started && state.complete && !state.invalid && state.final?.executed === false)
      throw Object.assign(unavailable(state.final.errorCode),{executed:false});
    return observedOutcome(state,result,isolated);
  } finally {
    leases.delete(owned);
    await binary.close();
  }
}
