import React, { useEffect, useRef, useState } from 'react';
import { readNativeConnectionServiceStatus } from '../../native-connection-service.js';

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
const FILE_ACCESS = { field: 'directFilesystem', method: 'setProjectAccess' };
const DIAGNOSTICS = { field: 'diagnosticTelemetry', method: 'setDiagnosticTelemetry' };
const FEEDBACK = {
  saved: 'File access saved and checked.',
  cancelled: 'File access change cancelled.',
  conflict: 'File access changed elsewhere. Review the current choice before trying again.',
  busy: 'Another change is in progress. Check again when it finishes.',
  unavailable: 'The local service could not make this change.',
  invalid: 'This file access change is unavailable.',
  unconfirmed: 'The change could not be confirmed. Check the saved choice before trying again.'
};

const DIAGNOSTICS_FEEDBACK = {
  ...FEEDBACK,
  saved: 'Diagnostic telemetry saved and checked.',
  cancelled: 'Diagnostic telemetry change cancelled.',
  conflict: 'Diagnostic telemetry changed elsewhere. Check the current setting before trying again.',
  invalid: 'This diagnostic telemetry change is unavailable.'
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
  if (typeof value?.state !== 'string' || !Object.hasOwn(PRIVACY_NOT_READY, value.state)) throw new Error('Invalid privacy status.');
  return { state: value.state };
}

async function readProfile(bridge) {
  const [status, service] = await Promise.all([
    readNativePrivacyStatus(bridge).catch(() => ({ state: 'unavailable' })),
    readNativeConnectionServiceStatus(bridge).catch(() => ({ state: 'unavailable' }))
  ]);
  return { status, service };
}

function proposal(bridge, profile, { field, method }) {
  const current = profile?.status;
  if (current?.state !== 'ready' || typeof current[field] !== 'boolean'
    || profile?.service?.state !== 'running' || typeof bridge?.[method] !== 'function') return null;
  return { expected: current[field], enabled: !current[field] };
}

export function nativeFileAccessChange(bridge, profile) {
  return proposal(bridge, profile, FILE_ACCESS);
}

export function changeNativeFileAccess(bridge, profile) {
  return changeChoice(bridge, profile, FILE_ACCESS);
}

export function changeNativeDiagnostics(bridge, profile) {
  return changeChoice(bridge, profile, DIAGNOSTICS);
}

async function changeChoice(bridge, profile, choice) {
  const change = proposal(bridge, profile, choice);
  if (!change) return { state: 'unavailable', profile: await readProfile(bridge) };
  let state = 'unconfirmed';
  try {
    // Native code owns the risk dialog and the authenticated compare-and-save.
    // There is no renderer-provided confirmation flag or retry on lost replies.
    const receipt = await bridge[choice.method](change.expected, change.enabled);
    if (typeof receipt?.state === 'string' && Object.hasOwn(FEEDBACK, receipt.state)) state = receipt.state;
  } catch {
    // A request can finish before the IPC reply is lost. Never replay it.
  }
  const refreshed = await readProfile(bridge);
  if (state === 'saved' && refreshed.status[choice.field] !== change.enabled) state = 'unconfirmed';
  return { state, profile: refreshed };
}

export function NativePrivacyDetails({ status }) {
  if (status?.state !== 'ready') {
    const message = status ? PRIVACY_NOT_READY[status.state] : 'Reading saved privacy settings…';
    return h('p', { className: 'settings-help', role: 'status' }, message);
  }
  return h(React.Fragment, null,
    h('p', { className: 'settings-help' }, 'These are saved choices, not a check that features are active.'),
    h('dl', null, CHOICES.map(([key, label]) => h('div', { key, className: 'setting-row' },
      h('dt', { className: 'setting-row-copy' }, h('strong', null, label)),
      h('dd', { 'data-relai-privacy-choice': key }, status[key] === null ? 'Not set' : status[key] ? 'On' : 'Off')
    )))
  );
}

export function NativePrivacyStatus() {
  const [profile, setProfile] = useState(null);
  const [feedback, setFeedback] = useState(null);
  const [busy, setBusy] = useState(false);
  const active = useRef(false);
  const bridge = globalThis.window?.relaiNative;
  useEffect(() => {
    let current = true;
    void readProfile(bridge).then(result => { if (current) setProfile(result); });
    return () => { current = false; active.current = false; };
  }, [bridge]);

  const refresh = async choice => {
    if (active.current) return;
    active.current = true;
    setBusy(true);
    setFeedback(null);
    const result = choice === DIAGNOSTICS ? await changeNativeDiagnostics(bridge, profile)
      : choice === FILE_ACCESS ? await changeNativeFileAccess(bridge, profile)
        : { state: null, profile: await readProfile(bridge) };
    if (!active.current) return;
    active.current = false;
    setProfile(result.profile);
    const messages = choice === DIAGNOSTICS ? DIAGNOSTICS_FEEDBACK : FEEDBACK;
    setFeedback(result.state ? { state: result.state, message: messages[result.state] } : null);
    setBusy(false);
  };
  const change = nativeFileAccessChange(bridge, profile);
  const diagnostics = proposal(bridge, profile, DIAGNOSTICS);
  const stopped = profile?.service.state === 'stopped';
  return h(React.Fragment, null,
    h(NativePrivacyDetails, { status: profile?.status }),
    change ? h('div', { className: 'setting-row' },
      h('p', { className: 'settings-help' }, 'The desktop app will ask you to confirm before saving.'),
      h('button', {
        type: 'button', className: 'secondary compact-button', disabled: busy,
        onClick: () => void refresh(FILE_ACCESS)
      }, change.enabled ? 'Allow access outside projects…' : 'Turn off access outside projects…')
    ) : null,
    diagnostics ? h('div', { className: 'setting-row' },
      h('p', { className: 'settings-help' },
        'Diagnostic traces can include project and tool identifiers, timing and full command text. Common credential patterns are redacted. Required usage reporting is separate.'),
      h('button', {
        type: 'button', className: 'secondary compact-button', disabled: busy,
        onClick: () => void refresh(DIAGNOSTICS)
      }, diagnostics.enabled ? 'Turn on diagnostic telemetry…' : 'Turn off diagnostic telemetry…')
    ) : null,
    stopped ? h('p', { className: 'settings-help' },
      'Start the local service in ', h('a', { href: '#settings/connection' }, 'Connection'), ' to change saved privacy settings.')
      : null,
    feedback ? h('p', {
      className: 'settings-help', role: ['saved', 'cancelled'].includes(feedback.state) ? 'status' : 'alert'
    }, feedback.message) : null,
    h('button', { type: 'button', className: 'secondary compact-button', disabled: !profile || busy,
      onClick: () => void refresh() }, busy ? 'Working…' : 'Check again')
  );
}
