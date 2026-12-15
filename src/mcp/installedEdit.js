// Only a packaged public Edit registration receives this adapter. The guest
// holds the ordinary workspace transaction, bytes and sensitive-file policy.
// The verified installed action owns the form, sequence and one-shot recipe.
import fs from 'node:fs';
import { invokeInstalledEdit } from './installedRustActions.ts';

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
      let phase = 'open', root, pin, form;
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
              && message.direct === direct && Object.keys(message).length === 5);
            root = message.root;
            pin = fs.statSync(project.path,{bigint:true});
            verify(signal);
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
            const facts = await host.prepare(form,message.stage);
            verify(signal);
            phase = 'ready';
            return facts;
          }
          check(!issued && phase === 'ready' && message.step === 'summaries' && message.plan?.form === form
            && Object.keys(message).length === 2);
          phase = 'applying';
          issued = true;
          let outcome;
          try { outcome = await host.perform(message.plan); }
          catch (error) { guestFailure = error; throw error; }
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
