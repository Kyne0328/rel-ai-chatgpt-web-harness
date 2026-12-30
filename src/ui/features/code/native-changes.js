// A native Changes request selects an existing Work item only. It never
// supplies a filename, asks for a diff, starts an editor or opens HTTP.
import React, { useRef, useState } from 'react';

const h = React.createElement;
const CODES = new Map([
  ['M', 'Modified'], ['A', 'Added'], ['D', 'Deleted'], ['T', 'Type changed'],
  ['U', 'Untracked'], ['!', 'Conflict'], ['R', 'Renamed'], ['C', 'Copied'], ['?', 'Recorded']
]);
const ORIGINS = new Map([['live', 'Working tree'], ['committed', 'Committed'], ['unavailable', 'Unverified history']]);
const PAGE = 50;

function selection(task) {
  if (typeof task?.id !== 'string' || !/^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/.test(task.id)
      || typeof task.workspace !== 'string' || !/^[A-Za-z0-9._-]{1,80}$/.test(task.workspace)) return null;
  const cursor = task.sourceCursor;
  if (cursor != null && (typeof cursor.id !== 'string' || !cursor.id || cursor.id.length > 200
      || !Number.isSafeInteger(cursor.updatedAtMs) || cursor.updatedAtMs <= 0)) return null;
  return {
    id: task.id, workspace: task.workspace,
    cursor: cursor ? { id: cursor.id, updatedAtMs: cursor.updatedAtMs } : null
  };
}

export async function readNativeTaskChanges(bridge, task) {
  const request = selection(task);
  if (!request || typeof bridge?.readTaskChanges !== 'function') throw new Error('Select an available project task.');
  const page = await bridge.readTaskChanges(request);
  if (page?.id !== request.id || page.workspace !== request.workspace
      || !Array.isArray(page.files) || page.files.length > 500 || typeof page.truncated !== 'boolean') {
    throw new Error('Changes did not match this task.');
  }
  const seen = new Set();
  const files = page.files.map(row => {
    const path = row?.path;
    const lines = [row?.additions, row?.deletions];
    if (typeof path !== 'string' || !path || path.length > 1000 || seen.has(path)
        || /[\\:\p{Cc}\p{Bidi_Control}]/u.test(path) || path.split('/').some(part => !part || part === '.' || part === '..')
        || !CODES.has(row.code) || !ORIGINS.has(row.historyMode)
        || (row.code === '?') !== (row.historyMode === 'unavailable')
        || !(lines.every(n => n === null) || (row.code !== '?' && lines.every(n => Number.isSafeInteger(n) && n >= 0)))) {
      throw new Error('Invalid change metadata.');
    }
    seen.add(path);
    return { path, label: CODES.get(row.code), origin: ORIGINS.get(row.historyMode),
      additions: row.additions, deletions: row.deletions };
  });
  return { files, truncated: page.truncated };
}

export function NativeTaskChanges({ task, disabled }) {
  const [changes, setChanges] = useState(null);
  const [state, setState] = useState('idle');
  const [query, setQuery] = useState('');
  const [limit, setLimit] = useState(PAGE);
  const reading = useRef(false);
  if (!selection(task)) return null;
  const load = async () => {
    if (disabled || reading.current) return;
    reading.current = true;
    setState('loading');
    setChanges(null);
    setLimit(PAGE);
    try {
      setChanges(await readNativeTaskChanges(window.relaiNative, task));
      setState('ready');
    } catch {
      setState('failed');
    } finally {
      reading.current = false;
    }
  };
  const files = changes?.files || [];
  const visible = files.filter(row => row.path.toLowerCase().includes(query.trim().toLowerCase()));
  return h('section', { className: 'native-task-changes', 'aria-label': 'Task changes', 'aria-busy': state === 'loading' },
    h('div', { className: 'native-changes-title' },
      h('h3', null, 'Changes'),
      h('button', { type: 'button', className: 'secondary compact-button', disabled: disabled || state === 'loading',
        onClick: () => { void load(); } },
      state === 'idle' ? 'Show changed files' : state === 'loading' ? 'Checking…'
        : state === 'failed' ? 'Retry changes' : 'Refresh changes')
    ),
    state === 'failed' ? h('p', { role: 'alert' }, 'Could not verify changes. Refresh tasks and check the project and local service.') : null,
    changes ? h(React.Fragment, null,
      h('p', { role: 'status' }, files.length ? files.length + (files.length === 1 ? ' file' : ' files') + ' listed for this task. File contents are not shown.'
        : 'No changes are available to show for this task.'),
      changes.truncated ? h('p', { role: 'note' }, 'Partial list. Some files were omitted by the service or hidden for privacy.') : null,
      files.length > 8 || query ? h('input', { type: 'search', value: query, maxLength: 200,
        'aria-label': 'Filter changed files', placeholder: 'Filter changed files',
        onChange: event => { setQuery(event.target.value); setLimit(PAGE); } }) : null,
      files.length && !visible.length ? h('p', { role: 'status' }, 'No changed files match this filter.') : null,
      visible.length ? h('ul', { role: 'list' }, visible.slice(0, limit).map(file =>
        h('li', { key: file.path },
          h('code', { dir: 'auto' }, file.path),
          h('span', null, file.label, ' · ', file.origin),
          file.additions !== null ? h('span', { className: 'native-change-lines',
            'aria-label': file.additions + ' lines added, ' + file.deletions + ' removed' },
          '+' + file.additions + ' −' + file.deletions) : null
        ))) : null,
      visible.length > limit ? h('button', { className: 'secondary', type: 'button',
        onClick: () => setLimit(n => n + PAGE) }, 'Show more files') : null
    ) : null
  );
}
