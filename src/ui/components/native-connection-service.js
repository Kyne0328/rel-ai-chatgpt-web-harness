import React, { useEffect, useRef, useState } from 'react';
import { confirmAction } from './confirm-dialog.js';
import {
  canStartNativeLocalService,
  canStopNativeLocalService,
  startNativeLocalService,
  stopNativeLocalService,
  nativeConnectionServiceView,
  readNativeConnectionServiceStatus
} from '../native-connection-service.js';

const h = React.createElement;

function confirmLocalService(start) {
  return confirmAction(start ? {
    title: 'Start local service?',
    message: 'Start the local MCP service on this computer.',
    detail: 'Rel.AI will reuse your saved setup or create a private local profile on first use. This does not connect a tunnel.',
    confirmLabel: 'Start service'
  } : {
    title: 'Stop local service?',
    message: 'Connected clients will lose access to this service. Running work may be interrupted.',
    detail: 'Your saved projects and credentials will stay on this computer.',
    confirmLabel: 'Stop service',
    danger: true
  });
}

// Overview keeps its existing explicit first-run action. Settings adds a
// confirmation before using the same serialized, state-only Rust commands.
export function NativeConnectionService({ status = null, settings = false, onSetupSettled = null }) {
  const [observed, setObserved] = useState(status);
  const [attempt, setAttempt] = useState(0);
  const [busy, setBusy] = useState(false);
  const [actionError, setActionError] = useState('');
  const actionInFlight = useRef(false);
  const bridge = globalThis.window?.relaiNative;
  useEffect(() => {
    let active = true;
    if (status === null) {
      void readNativeConnectionServiceStatus(bridge)
        .then(result => { if (active) setObserved(result); })
        .catch(() => { if (active) setObserved({ state: 'unavailable' }); });
    }
    return () => { active = false; actionInFlight.current = false; };
  }, [attempt, bridge, status]);
  const view = nativeConnectionServiceView(observed);
  if (!view && !settings) return null;
  const starting = canStartNativeLocalService(observed);
  const action = starting && typeof bridge?.startLocalService === 'function' ? 'start'
    : canStopNativeLocalService(observed) && typeof bridge?.stopLocalService === 'function' ? 'stop' : null;
  const refresh = () => {
    setObserved(null);
    setAttempt(value => value + 1);
  };

  const changeLocalService = async () => {
    if (actionInFlight.current || !action) return;
    actionInFlight.current = true;
    setActionError('');
    let attempted = false;
    try {
      if (settings && !await confirmLocalService(starting)) return;
      // A route change can unmount the control while the dialog is open.
      if (!actionInFlight.current) return;
      attempted = true;
      setBusy(true);
      if (starting) await startNativeLocalService(bridge, observed);
      else await stopNativeLocalService(bridge, observed);
    } catch {
      setActionError('The local service did not confirm the change. Check its status before trying again.');
    } finally {
      // Never treat the receipt as a lasting status claim, including on error.
      if (actionInFlight.current) {
        actionInFlight.current = false;
        setBusy(false);
        if (attempted) {
          refresh();
          // First-run setup may save the profile even if its listener fails.
          // Refresh Overview from the owner, never from the command outcome.
          if (starting) onSetupSettled?.();
        }
      }
    }
  };
  const state = observed?.state || 'loading';
  const unsupported = state === 'unsupported';
  const statusText = view ? `${view.label}: ${view.detail}` : unsupported
    ? 'Local service controls are not available in this build.' : 'Checking local service…';
  return h('section', {
    className: 'card', 'aria-label': 'Native connection service status',
    'data-native-home-connection-service': state
  },
    h('div', { className: 'card-head' },
      h('h3', null, 'Local connection service'),
      unsupported ? null : h('button', {
        type: 'button', className: 'secondary compact-button', disabled: busy || !observed,
        onClick: () => {
          if (actionInFlight.current) return;
          setActionError('');
          refresh();
        }
      }, !observed ? 'Checking…' : 'Check again')
    ),
    h('div', { className: settings ? 'card-body settings-panel-body' : 'card-body' },
      h('p', { role: 'status', 'data-native-home-connection-service-state': state }, statusText),
      h('p', { className: 'settings-help' }, 'This is local service status only. It does not confirm a Secure MCP Tunnel or ChatGPT connection.'),
      action ? h('div', { className: 'setting-row about-detail-row' },
        h('p', { className: 'settings-help' }, starting
          ? 'Start only the local service on this computer. This does not create a tunnel or account.'
          : 'Stop only the local service on this computer. It does not create or manage a tunnel or account.'),
        h('button', {
          type: 'button', className: 'primary compact-button', disabled: busy,
          'data-native-home-connection-service-action': action, onClick: () => void changeLocalService()
        }, busy ? starting ? 'Starting…' : 'Stopping…' : starting ? 'Start local service' : 'Stop local service')
      ) : null,
      actionError ? h('p', { role: 'alert', className: 'settings-help' }, actionError) : null
    )
  );
}
