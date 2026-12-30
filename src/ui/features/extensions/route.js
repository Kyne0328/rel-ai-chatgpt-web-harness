import React, { lazy, useEffect, useState } from 'react';
import { Icon } from '../../components/icons.js';

const h = React.createElement;
// The ordinary web dashboard owns the catalog and its mutations. Do not
// mount its hooks, progress polling, HTTP clients or dialogs in the WebView.
const Catalog = lazy(async () => ({ default: (await import('./react.js')).createExtensionsRoute() }));

export function createExtensionsRoute() {
  return function ExtensionsRoute({ nativeReadOnly = false } = {}) {
    return h(nativeReadOnly ? NativeInventory : Catalog);
  };
}

export async function readNativeExtensions(bridge) {
  if (typeof bridge?.readInstalledExtensions !== 'function') throw new Error('Inventory unavailable.');
  const rows = await bridge.readInstalledExtensions();
  if (!Array.isArray(rows) || rows.length > 100) throw new Error('Invalid inventory.');
  const names = new Set();
  return rows.map(row => {
    if (!row || Array.isArray(row) || Object.keys(row).length !== 3 ||
      typeof row.name !== 'string' || !/^[a-z0-9][a-z0-9.-]{0,79}$/.test(row.name) ||
      row.name.includes('..') || names.has(row.name) || row.status !== 'installed' ||
      typeof row.version !== 'string' || row.version.length > 80 ||
      !/^(?:0|[1-9]\d{0,15})(?:\.(?:0|[1-9]\d{0,15})){2}(?:-(?:alpha|beta|rc|dev)(?:\.(?:0|[1-9]\d{0,15}))?)?$/.test(row.version)) {
      throw new Error('Invalid inventory.');
    }
    names.add(row.name);
    return { name: row.name, version: row.version, status: row.status };
  });
}

export function InstalledExtensionList({ rows }) {
  return h('ul', { className: 'list', 'aria-label': 'Installed extensions' },
    rows.map(row => h('li', { key: row.name, className: 'list-item' },
      h('div', { className: 'finding-row' },
        h(Icon, { name: 'extensions', size: 20 }),
        h('div', { className: 'finding-main' },
          h('strong', { className: 'item-title', style: { overflowWrap: 'anywhere' } }, row.name),
          h('p', { className: 'item-sub', style: { overflowWrap: 'anywhere' } }, 'Version ' + row.version)
        ),
        h('span', { className: 'status-pill status-pill-compact' }, 'Installed')
      )
    ))
  );
}

function NativeInventory() {
  const [generation, refresh] = useState(0);
  const [result, setResult] = useState(null);
  const bridge = globalThis.window?.relaiNative;
  useEffect(() => {
    let current = true;
    readNativeExtensions(bridge).then(rows => {
      if (current) setResult({ rows, at: new Date().toLocaleTimeString() });
    }).catch(() => { if (current) setResult(false); });
    return () => { current = false; };
  }, [bridge, generation]);

  const busy = result === null;
  const summary = busy ? 'Checking installed extensions…'
    : !result ? 'Could not verify the installed extensions.'
    : !result.rows.length ? 'No extensions installed.'
    : result.rows.length + (result.rows.length === 1 ? ' extension' : ' extensions') + ' · Checked at ' + result.at;
  return h('section', { className: 'card', 'aria-label': 'Local extensions' },
    h('div', { className: 'card-head' },
      h('div', null,
        h('h2', { className: 'item-title' }, 'Installed on this computer'),
        h('p', { className: 'item-sub', role: 'status', 'aria-atomic': 'true', 'aria-busy': busy }, summary)
      ),
      h('button', { type: 'button', className: 'secondary compact-button', 'aria-disabled': busy, onClick: () => {
        if (busy) return;
        setResult(null);
        refresh(value => value + 1);
      } }, 'Refresh')
    ),
    result?.rows?.length ? h(InstalledExtensionList, { rows: result.rows }) : null,
    result === false ? h('div', { className: 'empty-state' },
      h('p', { className: 'empty-state-copy' }, 'Check the local service and retry after any installation finishes.'),
      h('a', { className: 'buttonlike secondary', href: '#settings/connection' }, 'Check local service')
    ) : null,
    result ? h('p', { className: 'card-body item-sub' },
      'Refresh checks local files only. It does not check for updates or run extension commands.') : null
  );
}
