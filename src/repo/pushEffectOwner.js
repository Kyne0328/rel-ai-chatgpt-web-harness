// Stock installed Push effect. The selected Debian package replaces this
// module with its pinned authenticated Rust command registrar.
import { runProcess, runReadOnlyProcess } from '../process.js';

export function readPushRemoteNames({workspace,config,options}) {
  return runReadOnlyProcess('git',['remote'],{cwd:workspace.path,...options},config);
}

export function readPushRemoteUrls({workspace,config,options,remote}) {
  return runReadOnlyProcess('git',['remote','get-url','--push','--all',remote],{cwd:workspace.path,...options},config);
}

export function readPushReference({workspace,config,options,probe}) {
  if (probe !== 'branch' && probe !== 'head') throw new TypeError('Invalid Push reference observation.');
  return runReadOnlyProcess('git',['rev-parse',probe === 'branch' ? '--abbrev-ref' : '--verify','HEAD'],
    {cwd:workspace.path,...options,...(probe === 'head' && {maxOutputBytes:4096})},config);
}

export function runPushEffect({workspace,config,options,remote,branch,dryRun,setUpstream,markAttempted}) {
  markAttempted();
  return runProcess('git',['push',...(dryRun ? ['--dry-run'] : []),
    ...(setUpstream ? ['--set-upstream'] : []),remote,branch],
  {cwd:workspace.path,...options,inheritCredentials:true},config);
}
