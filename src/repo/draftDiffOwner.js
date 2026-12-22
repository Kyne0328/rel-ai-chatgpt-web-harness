// The ordinary/npm Draft path keeps the original process owner and result shape.
import { runReadOnlyProcess } from '../process.js';
export function runDraftDiffObservation({workspace,config,commits,nameOnly,context}) {
  const range = commits[0] + '...' + commits[1];
  return runReadOnlyProcess('git',nameOnly ? ['diff','--name-only','-z',range] : ['diff',range],{
    cwd:workspace.path,timeout:60000,signal:context.signal,maxOutputBytes:2*1024*1024,
    ...(nameOnly && {preserveOutputWhitespace:true})
  },config);
}
