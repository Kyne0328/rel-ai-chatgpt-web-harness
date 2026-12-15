// Only the selected Changes handler can offer this one-shot turn. Rust
// supplies the exact literal selection and decides whether the staged files
// authorize Restore. No wire-provided command, root or options are accepted.
import fs from 'node:fs';
import { runProcess, runReadOnlyProcess, summarizeCommand } from '../process.js';
import { resolveSafePath } from '../safety.js';
import { literalObservationPaths } from '../repo/gitObservation.js';
import { gitOperationOptions } from '../repo/gitOps.js';
import { invokeInstalledRestore } from './installedRustActions.ts';

function requireTurn(ok) {
  if (!ok) throw Object.assign(new Error('Restore owner unavailable.'),
    {code:'RESTORE_UNAVAILABLE',retryable:false});
}

function processFacts(result) {
  return {
    executed:result.executed,exitCode:result.exitCode,cancelled:Boolean(result.cancelled),
    timedOut:Boolean(result.timedOut),terminationConfirmed:result.terminationConfirmed,
    outputFinalizationTimedOut:Boolean(result.outputFinalizationTimedOut)
  };
}

export async function relaiRestorePaths(project, config, args = {}, context = {}) {
  const registration = await import('../bridge/restore.js');
  requireTurn(registration.relaiRestorePaths === relaiRestorePaths);
  const alias = project.alias;
  let paths, summary, atRisk = false, notExecuted = false;
  try {
    return await invokeInstalledRestore(config,project,args,context,(workId,authorize) => {
      let step = 'open', root, pin, specs;
      const safeSelection = () => {
        requireTurn(Array.isArray(args.paths) && args.paths.length >= 1 && args.paths.length <= 100);
        const files = args.paths.map(item => {
          requireTurn(typeof item === 'string');
          const file = resolveSafePath(project.path,item,{operation:'restore'}).relativePath;
          if (/[*?[\]]/.test(file) || file === '.') {
            throw new Error('relai_changes action "restore" requires literal file paths, not patterns: ' + file + '.');
          }
          return file;
        });
        return literalObservationPaths(project.path,files);
      };
      const same = (left,right) => Array.isArray(left) && left.length === right.length
        && left.every((file,i) => file === right[i]);
      function verify(signal) {
        signal.throwIfAborted();
        authorize();
        requireTurn(root === fs.realpathSync.native(project.path));
        const current = fs.statSync(project.path,{bigint:true});
        requireTurn(current.isDirectory() && current.dev === pin.dev && current.ino === pin.ino);
      }
      return {
        alias,workId,scope:'restore',
        get finished() { return step === 'done'; },
        async observe(input,signal) {
          requireTurn(input && typeof input === 'object' && !Array.isArray(input));
          if (step === 'open') {
            requireTurn(input.step === 'restoreOpen' && Object.keys(input).length === 4
              && input.alias === alias && input.workId === workId);
            root = input.root;
            pin = fs.statSync(project.path,{bigint:true});
            verify(signal);
            paths = safeSelection();
            step = 'index';
            return paths;
          }
          verify(signal);
          requireTurn(Object.keys(input).length === 2);
          const options = () => ({cwd:project.path,...gitOperationOptions({...context,signal})});
          if (step === 'index') {
            requireTurn(input.step === 'restoreIndex' && Array.isArray(input.specs)
              && input.specs.length === 2 * paths.length && paths.every((file,i) =>
                input.specs[2*i] === ':(literal)' + file && input.specs[2*i+1] === ':(exclude,literal)' + file + '/'));
            specs = input.specs;
            step = 'checking';
            const result = await runReadOnlyProcess('git',['ls-files','--stage','-z','--',...specs],
              {...options(),preserveOutputWhitespace:true},config);
            verify(signal);
            step = 'permit';
            return {outcome:processFacts(result),stdout:result.stdout || '',
              truncated:Boolean(result.stdoutTruncated || result.stdoutSpillTruncated)};
          }
          requireTurn(step === 'permit' && input.step === 'summaries' && typeof input.apply === 'boolean');
          step = 'closing';
          if (!input.apply) { step = 'done'; return null; }
          requireTurn(same(safeSelection(),paths));
          verify(signal);
          const processOptions = options();
          atRisk = true;
          const result = await runProcess('git',['restore','--',...specs],processOptions,config).catch(error => {
            notExecuted = error?.executed === false;
            throw error;
          });
          atRisk = result.executed !== false;
          verify(signal);
          summary = summarizeCommand(result);
          step = 'done';
          return processFacts(result);
        },
        finish(reply) {
          const body = reply.restore;
          requireTurn(step === 'done' && reply.ok === true && Object.keys(reply).length === 2
            && body?.workspace === alias && body.mode === 'paths' && same(body.paths,paths)
            && typeof body.ok === 'boolean' && body.mutationEffect === (atRisk ? 'unknown' : 'none')
            && (atRisk ? same(body.possibleChangedFiles,paths) : !Object.hasOwn(body,'possibleChangedFiles')));
          if (!summary) {
            requireTurn(!body.ok && body.executed === false && typeof body.error === 'string'
              && same(body.changedFiles,[]) && Object.keys(body).length === 8);
            return body;
          }
          requireTurn(Object.keys(body).length === (atRisk ? 6 : 5));
          return {...summary,...body};
        }
      };
    });
  } catch (cause) {
    // The existing queue must see an uncertain physical outcome on abort,
    // lost ack or a failed postcondition, not a retryable native refusal.
    if (!atRisk) throw cause;
    const error = 'Restore outcome could not be verified. Reconcile the selected files before retrying.';
    const none = notExecuted;
    throw Object.assign(none ? cause : new Error(error,{cause}), {
      ...(!none && {code:'RESTORE_OUTCOME_UNKNOWN',retryable:false,
        mutationEffect:'unknown',possibleChangedFiles:paths,changedFiles:[]}),
      handlerResult:{ok:false,workspace:alias,paths,mutationEffect:none ? 'none' : 'unknown',changedFiles:[],
        ...(!none && {possibleChangedFiles:paths}),error}
    });
  }
}
