import React, { useEffect, useState } from 'react';
import { readNativeProjectsSummary, validAlias } from '../../native-config-health.js';

const h = React.createElement;
const PAGE = 25;

// Only the fixed counters cross into this view. No labels, commands, process
// handles or output, and no fallback to the global web dashboard.
export async function readNativeRunningCommands(bridge, alias) {
  if (typeof bridge?.readRunningCommands !== 'function' || !validAlias(alias)) {
    throw new Error('Command status unavailable.');
  }
  const { starting, running, stopping, unresolved, hasMore } = await bridge.readRunningCommands(alias);
  const counts = [starting, running, stopping, unresolved];
  if (!counts.every(count => Number.isSafeInteger(count) && count >= 0)) {
    throw new Error('Invalid command status.');
  }
  const total = starting + running + stopping + unresolved;
  if (total > PAGE || typeof hasMore !== 'boolean' || (hasMore && total !== PAGE)) {
    throw new Error('Invalid command status.');
  }
  return { starting, running, stopping, unresolved, hasMore };
}

function summary(result) {
  const { starting, running, stopping, unresolved } = result;
  if (!starting && !running && !stopping && !unresolved) return 'No active managed commands for this project.';
  if (!starting && !running && !stopping && !result.hasMore) return 'No confirmed active commands.';
  return running + ' running · ' + starting + ' starting · ' + stopping + ' stopping';
}

export function NativeRunningCommands() {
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
    readNativeRunningCommands(window.relaiNative, alias).then(counts => {
      if (active) setResult({ alias, generation, counts, at: new Date().toLocaleTimeString() });
    }).catch(() => { if (active) setResult({ alias, generation, counts: false }); });
    return () => { active = false; };
  }, [alias, generation, projects]);

  const counts = result?.alias === alias && result.generation === generation ? result.counts : null;
  const busy = projects === null || Boolean(alias && counts === null);
  const unavailable = projects === false || ['unavailable', 'unsupported'].includes(projects?.state);
  const message = projects === null ? 'Loading projects…'
    : unavailable ? 'Could not read the project list.'
    : !names.length ? 'Add a project to check running commands.'
    : !alias ? 'Choose a project to check running commands.'
    : counts === null ? 'Checking managed commands…'
    : counts === false ? 'Could not check running commands.'
    : summary(counts);

  return h('section', { className: 'section processes-page', 'aria-label': 'Managed commands' },
    h('div', { className: 'card processes-card' },
      h('div', { className: 'card-head' },
        names.length ? h('label', { className: 'filter-field' },
          h('span', null, 'Project'),
          h('select', { value: alias, onChange: event => {
            setResult(null);
            setSelection(event.target.value);
          } },
          !alias ? h('option', { value: '', disabled: true }, 'Choose a project') : null,
          names.map(name => h('option', { key: name, value: name }, name)))
        ) : h('strong', null, 'Managed commands'),
        h('button', { type: 'button', className: 'secondary compact-button', 'aria-disabled': busy,
          onClick: () => {
            if (busy) return;
            setResult(null);
            setProjects(null);
            refresh(value => value + 1);
          } }, 'Refresh')
      ),
      h('div', { className: 'card-body' },
        h('div', { role: 'status', 'aria-atomic': 'true', 'aria-busy': busy },
          h('h2', null, message),
          counts?.hasMore ? h('p', null, 'Counts cover only the latest ' + PAGE + ' managed commands.') : null,
          counts?.unresolved ? h('p', { className: 'process-output-notice warning' },
            'Cleanup unconfirmed: ' + counts.unresolved + '. These are not counted as running.') : null
        ),
        counts ? h('p', { className: 'process-meta' }, 'Last checked at ' + result.at + '. Refresh to check again.') : null,
        counts === false ? h('a', { className: 'buttonlike secondary', href: '#settings/connection' }, 'Check local service') : null,
        projects !== null && !names.length ? h('a', { className: 'buttonlike secondary', href: '#workspaces' }, 'View projects') : null,
        projects?.omittedCount ? h('p', null, 'Some project names are not shown.') : null
      )
    ),
    h('p', { className: 'process-meta' },
      'Only managed commands for this local connection are counted. One-time commands and output are not shown.')
  );
}
