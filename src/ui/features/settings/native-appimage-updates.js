import React, { useRef, useState } from 'react';

const h = React.createElement;

export async function checkNativeAppImageRelease(bridge) {
  const reply = await bridge.checkAppImageUpdates();
  if (reply?.state === 'listedUnverified' && typeof reply.version === 'string'
    && /^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$/.test(reply.version)
    && reply.version.length <= 50) {
    return { state: reply.state, version: reply.version };
  }
  if (['channelUnavailable', 'noNewerListing'].includes(reply?.state)) return { state: reply.state };
  return { state: 'unavailable' };
}

function updateMessage({ state, version }) {
  switch (state) {
    case 'checking': return 'Checking official release listings…';
    case 'channelUnavailable': return 'Native AppImage updates are not available through this channel.';
    case 'noNewerListing': return 'No newer native AppImage is listed on this channel.';
    case 'listedUnverified':
      return `A native AppImage v${version} is listed, but its release proof has not been verified. No download is available here.`;
    case 'unavailable': return 'The official release channel could not be checked. Try again later.';
    default: return 'Check the official stable release channel for a native AppImage listing. This does not download or install anything.';
  }
}

export function NativeAppImageUpdateCheck({ bridge }) {
  const [result, setResult] = useState({ state: 'idle' });
  const checking = useRef(false);
  const check = async () => {
    if (checking.current) return;
    checking.current = true;
    setResult({ state: 'checking' });
    try {
      setResult(await checkNativeAppImageRelease(bridge));
    } catch {
      setResult({ state: 'unavailable' });
    } finally {
      checking.current = false;
    }
  };
  return h('div', { 'data-relai-native-appimage-update-state': result.state },
    h('p', { className: 'muted application-update-copy', role: 'status' }, updateMessage(result)),
    h('button', { type: 'button', className: 'secondary', disabled: result.state === 'checking', onClick: check },
      'Check for updates')
  );
}
