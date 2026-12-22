// Stock installed Commit effects. The sealed Debian package omits these
// command bodies after the installed route selects its pinned Rust guest.
import { runProcess, runReadOnlyProcess } from '../process.js';
import { INTERNAL_STATUS_MAX_BYTES } from './gitStatus.js';

export function readLegacyCommitIndexLocation(cwd, config, timeout, signal) {
  return runReadOnlyProcess('git', ['rev-parse', '--git-path', 'index'],
    { cwd, timeout, ...(signal ? { signal } : {}), maxOutputBytes: 16384, preserveOutputWhitespace: true }, config);
}

export function runLegacyCommitCommand({workspace, config, verb, selected, addAll, message, options, markAttempted}) {
  const literal = selected.map(file => ':(literal)' + file);
  const opts = {cwd:workspace.path,...options};
  switch (verb) {
    case 'add':
      return runProcess('git',addAll ? ['add','-A'] : ['add','--',...literal],opts,config);
    case 'staged':
      return runReadOnlyProcess('git',
        ['diff','--cached','--name-only','-z',...(selected.length ? ['--',...literal] : [])],
        {...opts,preserveOutputWhitespace:true,maxOutputBytes:INTERNAL_STATUS_MAX_BYTES},config);
    case 'record':
      markAttempted();
      return runProcess('git',['commit',...(selected.length ? ['--only'] : []),'-m',message,
        ...(selected.length ? ['--',...literal] : [])],opts,config);
    case 'reset-selected':
      return runProcess('git',['reset','--quiet','HEAD','--',...literal],opts,config);
    default:
      throw new TypeError('Unknown installed Commit command.');
  }
}
