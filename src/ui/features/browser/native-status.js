import React, { useEffect, useState } from 'react';
import { Icon } from '../../components/icons.js';
import { readNativeProjectsSummary, validAlias } from '../../native-config-health.js';

const h = React.createElement;

// Independent inventory only. No session IDs, profiles, tab details or
// fallback to Electron's remote preview belong in the native WebView.
export async function readNativeBrowserStatus(bridge, alias) {
  if (typeof bridge?.readBrowserStatus !== 'function' || !validAlias(alias)) {
    throw new Error('Browser status unavailable.');
  }
  const { sessionCount, tabCount, handoffCount } = await bridge.readBrowserStatus(alias);
  if (![sessionCount, tabCount, handoffCount].every(value => Number.isSafeInteger(value) && value >= 0)
      || sessionCount > 8 || tabCount > sessionCount * 8 || handoffCount > sessionCount) {
    throw new Error('Invalid browser status.');
  }
  return { sessionCount, tabCount, handoffCount };
}

function statusText({ sessionCount, tabCount, handoffCount }) {
  if (!sessionCount) return 'No browser sessions for this project.';
  const sessions = sessionCount + (sessionCount === 1 ? ' session' : ' sessions');
  const tabs = tabCount + (tabCount === 1 ? ' tab' : ' tabs');
  return sessions + ' · ' + tabs + (handoffCount ? ' · ' + handoffCount + ' awaiting input' : '');
}

export function NativeBrowserStatus() {
  const [projects, setProjects] = useState(null);
  const [selection, setSelection] = useState('');
  const [generation, refresh] = useState(0);
  const [result, setResult] = useState(null);
  const names = projects?.names || [];
  const alias = names.includes(selection) ? selection : names.length === 1 ? names[0] : '';

  useEffect(() => {
    let active = true;
    readNativeProjectsSummary(window.relaiNative).then(value => {
      if (active) setProjects(value);
    }).catch(() => { if (active) setProjects(false); });
    return () => { active = false; };
  }, [generation]);

  useEffect(() => {
    if (!alias || !projects) return;
    let active = true;
    readNativeBrowserStatus(window.relaiNative, alias).then(value => {
      if (active) setResult({ ...value, at: new Date().toLocaleTimeString() });
    }).catch(() => { if (active) setResult(false); });
    return () => { active = false; };
  }, [alias, projects]);

  const busy = projects === null || Boolean(alias && result === null);
  const unavailable = projects === false || ['unavailable', 'unsupported'].includes(projects?.state);
  const heading = projects === null ? 'Loading projects…'
    : unavailable ? 'Could not read the project list.'
    : !names.length ? 'Add a project to check its browser sessions.'
    : !alias ? 'Choose a project to check its browser sessions.'
    : result === null ? 'Checking browser sessions…'
    : result === false ? 'Could not check browser sessions.'
    : statusText(result);

  return h('section', { className: 'section browser-route', 'aria-label': 'Browser sessions' },
    h('div', { className: 'card browser-remote' },
      h('div', { className: 'browser-remote-head' },
        names.length ? h('label', { className: 'browser-remote-copy' },
          h('span', null, 'Project'),
          h('select', { value: alias, onChange: event => {
            setResult(null);
            setSelection(event.target.value);
          } },
          !alias ? h('option', { value: '', disabled: true }, 'Choose a project') : null,
          names.map(name => h('option', { key: name, value: name }, name)))
        ) : h('strong', null, 'Browser sessions'),
        h('button', { type: 'button', className: 'secondary compact-button', 'aria-disabled': busy,
          onClick: () => {
            if (busy) return;
            setResult(null);
            setProjects(null);
            refresh(value => value + 1);
          } }, 'Refresh')
      ),
      h('div', { className: 'browser-empty' },
        h(Icon, { name: 'browser', className: 'browser-empty-icon', size: 28 }),
        h('h2', { 'aria-live': 'polite', 'aria-atomic': 'true', 'aria-busy': busy }, heading),
        result ? h('p', null, 'Last checked at ' + result.at + '. Refresh to check again.') : null,
        result?.handoffCount ? h('p', null, 'Continue in the existing browser window. Enter passwords and codes there.') : null,
        result === false ? h('a', { className: 'buttonlike secondary', href: '#settings/connection' }, 'Check local service') : null,
        projects !== null && !names.length ? h('a', { className: 'buttonlike secondary', href: '#workspaces' }, 'View projects') : null,
        projects?.omittedCount ? h('p', null, 'Some project names are not shown.') : null
      ),
      h('p', { className: 'browser-remote-note' },
        'Only sessions for this local connection are counted. This view hides page contents and addresses.')
    )
  );
}
