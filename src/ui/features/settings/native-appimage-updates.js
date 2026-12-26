import React, { useRef, useState } from 'react';

const h = React.createElement;

export async function checkNativeRelease(bridge, kind) {
  const reply = await (kind === 'windows-nsis' ? bridge.checkWindowsNsisUpdates() : bridge.checkAppImageUpdates());
  if (reply?.state === 'listedUnverified' && typeof reply.version === 'string'
    && /^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$/.test(reply.version)
    && reply.version.length <= 50) {
    return { state: reply.state, version: reply.version };
  }
  if (['channelUnavailable', 'noNewerListing'].includes(reply?.state)) return { state: reply.state };
  return { state: 'unavailable' };
}

function updateMessage({ state, version }, kind) {
  const name = kind === 'windows-nsis' ? 'native Windows installer' : 'native AppImage';
  switch (state) {
    case 'checking': return 'Checking official release listings…';
    case 'channelUnavailable': return kind === 'windows-nsis'
      ? 'Native Windows installer updates are not available through this channel.'
      : 'Native AppImage updates are not available through this channel.';
    case 'noNewerListing': return `No newer ${name} is listed on this channel.`;
    case 'listedUnverified':
      return `A ${name} v${version} is listed, but its release proof has not been verified. No download is available here.`;
    case 'unavailable': return 'The official release channel could not be checked. Try again later.';
    default: return `Check the official stable release channel for a ${name} listing. This does not download or install anything.`;
  }
}

export function NativeReleaseUpdateCheck({ bridge, kind }) {
  const [result, setResult] = useState({ state: 'idle' });
  const checking = useRef(false);
  const check = async () => {
    if (checking.current) return;
    checking.current = true;
    setResult({ state: 'checking' });
    try {
      setResult(await checkNativeRelease(bridge, kind));
    } catch {
      setResult({ state: 'unavailable' });
    } finally {
      checking.current = false;
    }
  };
  return h('div', { [kind === 'windows-nsis' ? 'data-relai-native-nsis-update-state' : 'data-relai-native-appimage-update-state']: result.state },
    h('p', { className: 'muted application-update-copy', role: 'status' }, updateMessage(result, kind)),
    h('button', { type: 'button', className: 'secondary', disabled: result.state === 'checking', onClick: check },
      'Check for updates')
  );
}
