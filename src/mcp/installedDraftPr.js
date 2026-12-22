// The selected public handler retains only the stock host's fixed, read-only
// Git operations. Rust asks for observations, chooses refs, pins the commit
// pair, parses NUL-delimited paths, and owns the complete draft decision.
import fs from 'node:fs';
import { runReadOnlyProcess, summarizeCommand } from '../process.js';
import { executeDraftPrWorktree, pushGitDescriptorIdentity } from './installedExec.js';
import { invokeInstalledDraftPr } from './installedRustActions.ts';
import { INSTALLED_READ_OWNER } from './installedReadOwnership.js';
import { runDraftDiffObservation } from '../repo/draftDiffOwner.js';

function requireProbe(ok) {
  if (!ok) throw Object.assign(new Error('Draft repository observation unavailable.'),
    {code:'DRAFT_PR_UNAVAILABLE',retryable:false});
}

// JSON string fragments preserve lone UTF-16 surrogates in user labels.
const label = value => JSON.stringify(value).slice(1,-1);
const decode = value => {
  requireProbe(typeof value === 'string');
  const parsed = JSON.parse('"' + value + '"');
  requireProbe(typeof parsed === 'string');
  return parsed;
};

export async function draftPr(project,config,args,context,ops) {
  const registration = await import('../repo/publicDraftPr.js');
  requireProbe(registration.draftPr === draftPr);
  try {
    return await invokeInstalledDraftPr(config,project,args,context,(workId,authorize) =>
      draftObservations(project,config,args,context,workId,authorize,ops));
  } catch (error) {
    if (error?.code === 'DRAFT_PR_NOT_WORKTREE') {
      throw new Error("Workspace '" + project.alias + "' is not a git work tree.", {cause:error});
    }
    throw error;
  }
}

function draftObservations(project,config,args,context,workId,authorize,ops) {
  const {gitOperationOptions,currentGitBranch,configuredRemoteNames,completeGitCommand} = ops;
  const text = key => String(args[key] || '').trim();
  const title = text('title'), body = text('body');
  const summary = {};
  let step = 'open', root, pin, currentHead, currentBase, remotes, tracking, commits, scope, gitIdentity;
  const gitStamp = (exe, stamp) => {
    if (!gitIdentity) gitIdentity = [exe,stamp];
    return gitIdentity[0] === exe && gitIdentity[1] === stamp;
  };
  const diff = (nameOnly,signal) => runDraftDiffObservation({
    workspace:project,config,context:{...context,signal},commits,nameOnly,...scope,gitStamp,verify:() => verify(signal)
  });
  const examined = new Set();
  function verify(signal) {
    signal.throwIfAborted();
    authorize();
    requireProbe(root === fs.realpathSync.native(project.path));
    const st = fs.statSync(project.path,{bigint:true});
    requireProbe(st.isDirectory() && st.dev === pin.dev && st.ino === pin.ino);
  }
  async function observe(input,signal) {
    const git = (argv,options = {}) => runReadOnlyProcess('git',argv,
      {cwd:project.path,timeout:30000,signal,...options},config);
    const complete = result => completeGitCommand(result) && !result.stdoutTruncated && !result.stdoutSpillTruncated;
    const keys = count => requireProbe(Object.keys(input).length === count);
    if (input.step === 'draftOpen') {
      keys(6);
      requireProbe(step === 'open' && input.alias === project.alias && input.workId === workId);
      const admitted = {...context,signal};
      scope = {coordinator:input.coordinator,clearRevision:input.clearRevision,rootIdentity:pushGitDescriptorIdentity(pin)};
      const admission = await executeDraftPrWorktree({
        workspace:project,config,context:admitted,options:gitOperationOptions(admitted,30000),...scope,
        ...(INSTALLED_READ_OWNER === 'linux-x64-deb-rust' ? {gitStamp} : {})
      });
      step = 'refs';
      return {admission,base:args.base ? label(text('base')) : null,head:args.head ? label(text('head')) : null,
        titleSupplied:Boolean(title),bodySupplied:Boolean(body)};
    }
    if (input.step === 'draftHead' || input.step === 'draftBase') {
      keys(1);
      const head = input.step === 'draftHead';
      requireProbe(step === 'refs' && (head ? !args.head && currentHead === undefined
        : !args.base && currentBase === undefined));
      const value = await currentGitBranch(project,config,{signal});
      if (head) currentHead = value; else currentBase = value;
      return label(value);
    }
    if (input.step === 'draftRemotes') {
      keys(1);
      requireProbe(step === 'refs' && !args.base && !remotes);
      const result = await git(['remote']);
      // Preserve the stock host's locale collation. Origin preference and
      // selection from these labels belong to Rust, not this observation.
      remotes = result.exitCode === 0 ? configuredRemoteNames(result.stdout).sort((a,b) => a.localeCompare(b)) : [];
      return remotes;
    }
    if (input.step === 'draftSymbolic') {
      keys(2);
      const ordinal = input.ordinal, remote = remotes?.[ordinal];
      requireProbe(step === 'refs' && Number.isSafeInteger(ordinal) && ordinal >= 0
        && !examined.has(ordinal) && typeof remote === 'string' && /^[A-Za-z0-9._/-]{1,200}$/.test(remote)
        && !remote.startsWith('-') && !remote.includes('..'));
      examined.add(ordinal);
      const prefix = 'refs/remotes/' + remote + '/';
      const value = await git(['symbolic-ref','--quiet',prefix + 'HEAD']);
      tracking = String(value.stdout || '').trim();
      return {complete:complete(value),value:tracking};
    }
    if (input.step === 'draftLocal') {
      keys(2);
      requireProbe(step === 'refs' && !args.base && ['main','master'].includes(input.branch)
        && !examined.has(input.branch));
      examined.add(input.branch);
      return (await git(['rev-parse','--verify','--quiet','refs/heads/' + input.branch])).exitCode === 0;
    }
    if (input.step === 'draftResolve') {
      keys(2);
      requireProbe(step === 'refs');
      const base = {supplied:args.base ? text('base') : undefined,tracking,current:currentBase,
        main:'refs/heads/main',master:'refs/heads/master'};
      const rev = Object.hasOwn(base,input.base) ? base[input.base] : null;
      const head = args.head ? text('head') : currentHead;
      requireProbe(typeof rev === 'string' && typeof head === 'string');
      const result = await git(['rev-parse','--revs-only','--end-of-options',rev + '^{commit}',head + '^{commit}'],
        {maxOutputBytes:4096});
      summary.revisions = summarizeCommand(result);
      commits = String(result.stdout || '').trim().split(/\r?\n/);
      step = 'resolved';
      return {complete:complete(result),commits};
    }
    if (input.step === 'draftCached') {
      keys(1);
      requireProbe(step === 'resolved' && typeof tracking === 'string');
      step = 'failed';
      return (await git(['rev-parse','--verify','--quiet',tracking + '^{commit}'])).exitCode === 0;
    }
    if (input.step === 'draftPatch') {
      keys(3);
      requireProbe(step === 'resolved' && commits.length === 2 && commits[0] === input.base
        && commits[1] === input.head && commits.every(hash => /^[a-f0-9]{40,64}$/i.test(hash)));
      const result = await diff(false,signal);
      summary.diff = summarizeCommand(result);
      step = 'patch';
      return {complete:completeGitCommand(result),blank:!String(result.stdout || '').trim()};
    }
    if (input.step === 'draftFiles') {
      keys(1);
      requireProbe(step === 'patch');
      const result = await diff(true,signal);
      summary.fileList = summarizeCommand(result);
      step = 'listed';
      return {complete:completeGitCommand(result),truncated:Boolean(result.stdoutTruncated),stdout:result.stdout || ''};
    }
    keys(1);
    requireProbe(input.step === 'summaries' && ['resolved','failed','listed'].includes(step));
    step = 'done';
    return true;
  }

  return {
    alias:project.alias,workId,scope:'draft_pr',
    get finished() { return step === 'done'; },
    async observe(input,signal) {
      requireProbe(input && typeof input === 'object' && !Array.isArray(input));
      if (step === 'open') {
        requireProbe(input.step === 'draftOpen');
        root = input.root;
        pin = fs.statSync(project.path,{bigint:true});
      }
      verify(signal);
      const facts = await observe(input,signal);
      verify(signal);
      return facts;
    },
    finish(result) {
      // Reattach only the original summary objects, preserving the process
      // host's read-only outcome provenance, and the user's opaque text slots.
      requireProbe(step === 'done' && result?.ok === true && Object.keys(result).length === 2);
      const draft = result.draft;
      requireProbe(draft?.workspace === project.alias && typeof draft.ok === 'boolean'
        && draft.remoteChanged === false && draft.draftOnly === true && typeof draft.emptyDiff === 'boolean'
        && Array.isArray(draft.changedFiles) && draft.changedFiles.length === draft.changedFileCount
        && draft.changedFiles.every(file => typeof file === 'string')
        && Object.keys(draft).every(key => ['ok','workspace','base','head','title','body','changedFiles',
          'changedFileCount','emptyDiff','draftOnly','remoteChanged','error','warning','diff','revisions','fileList'].includes(key)));
      for (const key of ['base','head','warning']) if (Object.hasOwn(draft,key)) draft[key] = decode(draft[key]);
      if (draft.title === null) { requireProbe(title); draft.title = title; }
      else draft.title = decode(draft.title);
      if (draft.body === null) { requireProbe(body); draft.body = body; }
      requireProbe(typeof draft.body === 'string' && (Object.hasOwn(draft,'diff') !== Object.hasOwn(draft,'revisions')));
      for (const key of ['diff','revisions','fileList']) if (Object.hasOwn(draft,key)) {
        requireProbe(draft[key] === true && summary[key]);
        draft[key] = summary[key];
      }
      return draft;
    }
  };
}
