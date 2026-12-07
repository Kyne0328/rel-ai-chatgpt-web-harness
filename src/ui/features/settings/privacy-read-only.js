import React, { useEffect, useState } from 'react';

const h = React.createElement;
const CHOICES = [
  ['directFilesystem', 'Access outside projects'],
  ['computerControl', 'Allow computer control'],
  ['diagnosticTelemetry', 'Diagnostic telemetry']
];
const PRIVACY_NOT_READY = {
  missing: 'No primary configuration file was found.',
  unavailable: 'Saved privacy settings could not be read.',
  unsupported: 'Reading saved privacy settings is not supported on this platform.'
};

export async function readNativePrivacyStatus(bridge) {
  if (typeof bridge?.readPrivacyStatus !== 'function') throw new Error('Native privacy settings unavailable.');
  const value = await bridge.readPrivacyStatus();
  if (value?.state === 'ready') {
    const choices = {};
    for (const [key] of CHOICES) {
      if (value[key] !== null && typeof value[key] !== 'boolean') throw new Error('Invalid privacy choice.');
      choices[key] = value[key];
    }
    return { state: 'ready', ...choices };
  }
  if (!Object.hasOwn(PRIVACY_NOT_READY, value?.state)) throw new Error('Invalid privacy status.');
  return { state: value.state };
}

export function NativePrivacyDetails({ status }) {
  if (status?.state !== 'ready') {
    const message = status ? PRIVACY_NOT_READY[status.state] : 'Reading saved privacy settings…';
    return h('p', { className: 'settings-help', role: 'status' }, message);
  }
  return h(React.Fragment, null,
    h('p', { className: 'settings-help' }, 'These are saved choices, not a check that features are active. They can’t be changed here yet.'),
    h('dl', null, CHOICES.map(([key, label]) => h('div', { key, className: 'setting-row' },
      h('dt', { className: 'setting-row-copy' }, h('strong', null, label)),
      h('dd', { 'data-relai-privacy-choice': key }, status[key] === null ? 'Not set' : status[key] ? 'On' : 'Off')
    )))
  );
}

export function NativePrivacyStatus() {
  const [status, setStatus] = useState(null);
  const [attempt, setAttempt] = useState(0);
  useEffect(() => {
    let current = true;
    void readNativePrivacyStatus(window.relaiNative).then(result => {
      if (current) setStatus(result);
    }).catch(() => {
      if (current) setStatus({ state: 'unavailable' });
    });
    return () => { current = false; };
  }, [attempt]);

  return h(React.Fragment, null,
    h(NativePrivacyDetails, { status }),
    h('button', { type: 'button', className: 'secondary compact-button', disabled: !status,
      onClick: () => { setStatus(null); setAttempt(value => value + 1); } }, 'Check again')
  );
}
