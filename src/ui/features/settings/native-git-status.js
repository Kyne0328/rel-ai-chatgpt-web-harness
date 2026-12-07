import React, { useEffect, useState } from 'react';

const h = React.createElement;
const VERSION = /^git version [0-9]{1,4}\.[0-9]{1,4}\.[0-9]{1,4}(?:\.(?:rc)?[0-9]{1,4})?$/;

export async function readNativeGitStatus(bridge) {
  if (typeof bridge?.readGitStatus !== 'function') throw new Error('Native Git check unavailable.');
  const result = await bridge.readGitStatus();
  if (result?.state === 'installed' && typeof result.version === 'string'
      && VERSION.exec(result.version)?.[0] === result.version) {
    return { state: 'installed', version: result.version };
  }
  if (result?.state === 'unavailable' || result?.state === 'unsupported') return { state: result.state };
  throw new Error('Invalid Git check response.');
}

export function gitCliCheck(result) {
  const status = !result ? 'Checking' : result.state === 'installed' ? 'Passed'
    : result.state === 'unsupported' ? 'Unsupported' : 'Unavailable';
  const detail = status === 'Passed' ? result.version : status === 'Checking' ? 'Checking system Git…'
    : status === 'Unsupported' ? 'The native Git check is not supported on this platform.'
      : 'The trusted system Git version could not be verified.';
  return { id: 'git-cli', title: 'Git CLI', status, detail };
}

export function NativeGitStatus({ Grid }) {
  const [result, setResult] = useState(null);
  const [attempt, setAttempt] = useState(0);
  useEffect(() => {
    let current = true;
    void readNativeGitStatus(window.relaiNative).then(status => {
      if (current) setResult(status);
    }).catch(() => {
      if (current) setResult({ state: 'unavailable' });
    });
    return () => { current = false; };
  }, [attempt]);
  return h(React.Fragment, null,
    h('div', { 'aria-live': 'polite' }, h(Grid, { observedChecks: [gitCliCheck(result)] })),
    h('button', { type: 'button', className: 'secondary compact-button', disabled: !result || result.state === 'unsupported',
      onClick: () => { setResult(null); setAttempt(value => value + 1); } }, 'Check again')
  );
}
