// The ordinary/npm Draft path keeps the original process owner and result shape.
import { runReadOnlyProcess } from '../process.js';
export function runDraftDiffObservation({workspace,config,commits,nameOnly,context}) {
  const range = commits[0] + '...' + commits[1];
  return runReadOnlyProcess('git',nameOnly ? ['diff','--name-only','-z',range] : ['diff',range],{
    cwd:workspace.path,timeout:60000,signal:context.signal,maxOutputBytes:2*1024*1024,
    ...(nameOnly && {preserveOutputWhitespace:true})
  },config);
}

export function runDraftRefObservation({workspace,config,context,probe}) {
  let argv;
  switch (probe.kind) {
    case 'current': argv = ['rev-parse','--abbrev-ref','HEAD']; break;
    case 'remotes': argv = ['remote']; break;
    case 'symbolic': argv = ['symbolic-ref','--quiet','refs/remotes/' + probe.remote + '/HEAD']; break;
    case 'local': argv = ['rev-parse','--verify','--quiet','refs/heads/' + probe.branch]; break;
    case 'resolve': argv = ['rev-parse','--revs-only','--end-of-options',probe.base + '^{commit}',probe.head + '^{commit}']; break;
    case 'cached': argv = ['rev-parse','--verify','--quiet',probe.tracking + '^{commit}']; break;
    default: throw new TypeError('Unknown Draft reference observation.');
  }
  return runReadOnlyProcess('git',argv,{cwd:workspace.path,timeout:30000,signal:context.signal,
    ...(probe.kind === 'resolve' && {maxOutputBytes:4096})},config);
}
