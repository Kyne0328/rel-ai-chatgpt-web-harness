// Stock installed Push effect. The selected Debian package replaces this
// module with its pinned authenticated Rust command registrar.
import { runProcess, runReadOnlyProcess } from '../process.js';

export function readPushRemoteNames({workspace,config,options}) {
  return runReadOnlyProcess('git',['remote'],{cwd:workspace.path,...options},config);
}

export function runPushEffect({workspace,config,options,remote,branch,dryRun,setUpstream,markAttempted}) {
  markAttempted();
  return runProcess('git',['push',...(dryRun ? ['--dry-run'] : []),
    ...(setUpstream ? ['--set-upstream'] : []),remote,branch],
  {cwd:workspace.path,...options,inheritCredentials:true},config);
}
