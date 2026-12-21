// Only a packaged public Edit registration receives this adapter. The guest
// holds the ordinary workspace transaction, bytes and sensitive-file policy.
// The verified installed action owns the form, sequence and one-shot recipe.
import fs from 'node:fs';
import { invokeInstalledEdit } from './installedRustActions.ts';
import { executeEditPatchUnit, executeEditWorktree, pushGitDescriptorIdentity } from './installedExec.js';
import { installedEditPatchPhases } from './installedEditPatch.js';
import { gitOperationOptions } from '../repo/gitOps.js';

function check(condition) {
  if (!condition) throw Object.assign(new Error('Edit owner unavailable.'),{code:'EDIT_OWNER_UNAVAILABLE',retryable:false});
}

export async function executeEdit(project,config,args,context,host) {
  const registration = await import('../bridge/editOwner.js');
  check(registration.executeEdit === executeEdit);
  const {alias} = project, direct = project.directFilesystem === true;
  let issued = false, guestFailure;
  try {
    return await invokeInstalledEdit(config,project,args,context,(workId,authorize) => {
      let phase = 'open', root, pin, form, scope, worktree;
      function verify(signal) {
        signal.throwIfAborted();
        authorize();
        check(fs.realpathSync.native(project.path) === root);
        const current = fs.statSync(project.path,{bigint:true});
        check(current.isDirectory() && current.dev === pin.dev && current.ino === pin.ino);
      }
      return {
        alias,workId,scope:'edit',
        get finished() { return phase === 'done'; },
        async observe(message,signal) {
          check(message && typeof message === 'object' && !Array.isArray(message));
          if (phase === 'open') {
            check(message.step === 'editOpen' && message.alias === alias && message.workId === workId
              && message.direct === direct && Object.keys(message).length === 7);
            root = message.root;
            pin = fs.statSync(project.path,{bigint:true});
            verify(signal);
            scope = {coordinator:message.coordinator,clearRevision:message.clearRevision,
              rootIdentity:pushGitDescriptorIdentity(pin)};
            phase = 'prepare';
            return host.facts;
          }
          verify(signal);
          if (message.step === 'summaries' && typeof message.reject === 'string' && !issued) {
            check(message.reject.length <= 2048 && Object.keys(message).length === 2);
            throw new Error(message.reject);
          }
          if (phase === 'prepare') {
            check(message.step === 'editPrepare' && Object.keys(message).length === 3);
            form = message.form;
            phase = 'preparing';
            const facts = await host.prepare(form,message.stage,true);
            verify(signal);
            phase = facts.patchFormat === 'unified-diff' ? 'worktree' : 'ready';
            return facts;
          }
          if (phase === 'worktree') {
            check(!direct && message.step === 'editWorktree' && Object.keys(message).length === 1);
            const admitted = {...context,signal};
            worktree = await executeEditWorktree({workspace:project,config,context:admitted,
              options:gitOperationOptions(admitted,30000),...scope});
            verify(signal);
            phase = worktree.worktree === 'inside' ? 'ready' : 'refused';
            return worktree;
          }
          check(!issued && phase === 'ready' && message.step === 'summaries' && message.plan?.form === form
            && Object.keys(message).length === 2);
          phase = 'applying';
          issued = true;
          let outcome;
          let authorized = false, git;
          const gitStamp = (executable,stamp) => {
            if (!git) git = [executable,stamp];
            return git[0] === executable && git[1] === stamp;
          };
          const authorizeWorktree = worktree?.worktree === 'inside' ? () => {
            check(phase === 'applying' && !authorized);
            verify(signal);
            authorized = true;
          } : undefined;
          const patch = authorizeWorktree && installedEditPatchPhases(root, () => {
            check(phase === 'applying' && authorized);
            verify(signal);
          }, (action,input,receipt,targets,timeout,maxOutputBytes) => {
            const admitted = {...context,signal};
            return executeEditPatchUnit({workspace:project,config,context:admitted,action,input,receipt,targets,
              ...scope,gitStamp,options:{...gitOperationOptions(admitted,timeout),maxOutputBytes}});
          });
          try { outcome = await host.perform(message.plan,authorizeWorktree,patch); }
          catch (error) { guestFailure = error; throw error; }
          check(!authorizeWorktree || authorized);
          verify(signal);
          phase = 'done';
          return outcome;
        },
        finish(reply) {
          check(phase === 'done' && reply.ok === true && reply.edit?.form === form && Object.keys(reply).length === 2);
          return reply.edit;
        },
        // The same outer Edit queue still owns the operation. Its optional
        // Checks/Diff need their own leases after the Edit child's EOF.
        async after(ack) { check(phase === 'done'); phase = 'post'; return host.complete(ack); }
      };
    });
  } catch (cause) {
    if (!issued && cause?.code === 'EDIT_NOT_WORKTREE')
      throw new Error("Workspace '" + alias + "' is not a git work tree.",{cause});
    if (!issued || cause === guestFailure) throw cause;
    const result = host.effect();
    const effect = result?.mutationEffect ?? (host.facts.dryRun ? 'none'
      : result && !result.changedFiles?.length ? 'none' : 'unknown');
    const error = 'The Edit acknowledgement was lost. Reconcile this operation before retrying.';
    throw Object.assign(new Error(error,{cause}), {
      code:'EDIT_OUTCOME_UNKNOWN',retryable:false,mutationEffect:effect,
      handlerResult:{workspace:alias,ok:false,error,mutationEffect:effect,
        changedFiles:result?.changedFiles || [],possibleChangedFiles:result?.possibleChangedFiles || []}
    });
  }
}
