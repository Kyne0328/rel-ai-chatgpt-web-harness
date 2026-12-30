import React, { useEffect, useState } from 'react';

const h = React.createElement;

// Counts are bounded by configSchema. There are deliberately no host, port,
// terminal, identity, general-work, machine command or executable fields.
export async function readNativeDevicePolicy(bridge) {
  if (typeof bridge?.readDevicePolicy !== 'function') throw new Error('Device settings unavailable.');
  const result = await bridge.readDevicePolicy();
  const flags = ['serialEnabled', 'allowWrite', 'sshEnabled', 'allowInput'];
  const counts = ['approvedPortCount', 'approvedHostCount'];
  if (!result || Array.isArray(result) || Object.keys(result).length !== flags.length + counts.length
    || !flags.every(key => Object.hasOwn(result, key) && typeof result[key] === 'boolean')
    || !counts.every(key => Object.hasOwn(result, key) && Number.isInteger(result[key]) && result[key] >= 0 && result[key] <= 32)) {
    throw new Error('Invalid device settings.');
  }
  const { serialEnabled, allowWrite, approvedPortCount, sshEnabled, allowInput, approvedHostCount } = result;
  return { serialEnabled, allowWrite, approvedPortCount, sshEnabled, allowInput, approvedHostCount };
}

function PolicyGroup({ title, rows }) {
  return h('section', { className: 'card', 'aria-label': title },
    h('div', { className: 'card-head' }, h('h3', null, title)),
    h('dl', { className: 'card-body' }, rows.map(([label, value]) =>
      h('div', { key: label, className: 'setting-row about-detail-row' },
        h('dt', { className: 'setting-row-copy' }, h('strong', null, label)),
        h('dd', { className: 'about-detail-value' }, typeof value === 'boolean' ? value ? 'On' : 'Off' : value)
      )))
  );
}

export function NativeDevicePolicyDetails({ policy }) {
  return h('div', { className: 'settings-grid' },
    h(PolicyGroup, { title: 'USB / serial', rows: [
      ['Serial sessions', policy.serialEnabled], ['Serial writes', policy.allowWrite],
      ['Approved port entries', policy.approvedPortCount]
    ] }),
    h(PolicyGroup, { title: 'SSH', rows: [
      ['SSH sessions', policy.sshEnabled], ['Interactive input', policy.allowInput],
      ['Approved host entries', policy.approvedHostCount]
    ] })
  );
}

export function NativeDevicePolicy() {
  const [generation, refresh] = useState(0);
  const [result, setResult] = useState(null);
  const bridge = globalThis.window?.relaiNative;
  useEffect(() => {
    let current = true;
    readNativeDevicePolicy(bridge).then(policy => {
      if (current) setResult({ policy, at: new Date().toLocaleTimeString() });
    }).catch(() => { if (current) setResult(false); });
    return () => { current = false; };
  }, [bridge, generation]);

  const busy = result === null;
  return h('section', { className: 'settings-content', 'aria-label': 'Saved device permissions', 'data-devices-react': true },
    h('div', { className: 'setting-row about-detail-row' },
      h('div', { className: 'settings-header' },
        h('h2', null, 'Saved device permissions'),
        h('p', null, 'These settings do not show live connections. No ports are scanned or hosts contacted.')
      ),
      h('button', { className: 'secondary compact-button', type: 'button', 'aria-disabled': busy, onClick: () => {
        if (busy) return;
        setResult(null);
        refresh(value => value + 1);
      } }, 'Refresh')
    ),
    h('p', { className: 'settings-help', role: 'status', 'aria-atomic': 'true' },
      busy ? 'Reading saved device permissions…' : result
        ? 'Last checked at ' + result.at + '.' : 'Could not read saved device permissions.'),
    result ? h(NativeDevicePolicyDetails, { policy: result.policy }) : null,
    result ? h('p', { className: 'settings-help' },
      'Writes and input require an enabled session type and an approved target. Port names and host addresses stay hidden.') : null,
    result === false ? h('div', null,
      h('a', { className: 'buttonlike secondary', href: '#settings/connection' }, 'Check local service')) : null
  );
}
