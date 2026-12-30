// The native command has no parameters. Only reviewed event metadata may
// reach this page, never the web log inspector, its HTTP client or Copy UI.
import React, { useEffect, useState } from 'react';
import { StatusPill } from '../../components/pill.js';
import { validAlias } from '../../native-config-health.js';
import { formatDuration } from '../../utils.js';

const h = React.createElement;
const TOOLS = new Map(Object.entries({
  work: 'Work', snapshot: 'Snapshot', search: 'Search', inspect: 'Inspect', read: 'Read',
  edit: 'Edit', exec: 'Run command', process: 'Manage process', validate: 'Validate',
  changes: 'Changes', publish: 'Publish', compose: 'Compose', ui: 'Interface', desktop: 'Desktop',
  browser: 'Browser', computer: 'Computer', serial: 'Serial', ssh: 'SSH', other: 'Other activity'
}));
const STATUSES = new Map(Object.entries({
  succeeded: ['Succeeded', 'success'], failed: ['Failed', 'danger'], blocked: ['Blocked', 'warning'],
  cancelled: ['Cancelled', 'neutral'], active: ['In progress', 'information'], other: ['Other', 'neutral']
}));

function checkedTime(value) {
  if (value === null) return null;
  if (typeof value !== 'string' || value.length !== 24 ||
      !/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}\.\d{3}Z$/.test(value)) {
    throw new Error('Invalid activity time.');
  }
  // A malformed historical clock must not hide the other recent events.
  return Number.isFinite(Date.parse(value)) && new Date(value).toISOString() === value ? value : null;
}

export async function readNativeActivity(bridge) {
  if (typeof bridge?.readRecentActivity !== 'function') throw new Error('Activity is unavailable.');
  const page = await bridge.readRecentActivity();
  if (!Array.isArray(page?.entries) || page.entries.length > 50 || typeof page.olderTasks !== 'boolean') {
    throw new Error('Invalid recent activity.');
  }
  const entries = page.entries.map(item => {
    if (!TOOLS.has(item?.tool) || !STATUSES.has(item.status)
        || !(item.project === null || validAlias(item.project))
        || !(item.durationMs === null || (Number.isSafeInteger(item.durationMs)
          && item.durationMs >= 0 && item.durationMs <= 2147483647))) {
      throw new Error('Invalid activity metadata.');
    }
    return { tool: item.tool, status: item.status, at: checkedTime(item.at),
      project: item.project, durationMs: item.durationMs };
  });
  return { entries, olderTasks: page.olderTasks };
}

function filter(label, value, update, options) {
  return h('select', { 'aria-label': label, value, onChange: event => update(event.target.value) },
    h('option', { value: '' }, label),
    options.map(([key, name]) => h('option', { key, value: key }, name)));
}

export function NativeActivityList({ page }) {
  const [status, setStatus] = useState('');
  const [project, setProject] = useState('');
  const [tool, setTool] = useState('');
  const rows = page.entries.filter(row => (!status || status === row.status)
    && (!project || project === (row.project || '*')) && (!tool || tool === row.tool));
  const names = [...new Set(page.entries.map(row => row.project).filter(Boolean))].sort();
  const projects = names.map(name => [name, name]);
  if (page.entries.some(row => !row.project)) projects.push(['*', 'No project shown']);
  const tools = [...new Set(page.entries.map(row => row.tool))].sort().map(key => [key, TOOLS.get(key)]);
  if (!page.entries.length) return h('p', { role: 'status', className: 'empty' }, 'No recent activity was returned.');
  return h(React.Fragment, null,
    h('div', { className: 'native-activity-filters' },
      filter('All projects', project, setProject, projects),
      filter('All tools', tool, setTool, tools),
      filter('All statuses', status, setStatus, [...STATUSES].map(([key, [name]]) => [key, name])),
      project || tool || status ? h('button', { type: 'button', className: 'secondary compact-button',
        onClick: () => { setProject(''); setTool(''); setStatus(''); } }, 'Clear filters') : null
    ),
    h('p', { role: 'status', className: 'native-activity-note' },
      rows.length ? rows.length + ' of ' + page.entries.length + ' recent events' : 'No recent events match these filters.',
      page.olderTasks ? ' Older task events are not shown.' : ''),
    rows.length ? h('ol', { className: 'card native-activity-events', role: 'list', 'aria-label': 'Recent activity' },
      rows.map((row, index) => {
        const [label, tone] = STATUSES.get(row.status);
        const ms = row.durationMs;
        return h('li', { key: index },
          h('span', { className: 'native-activity-name' },
            h('strong', null, TOOLS.get(row.tool)),
            h('span', null, row.project || 'No project shown')),
          h(StatusPill, { label, tone }),
          h('span', { className: 'native-activity-time' },
            row.at ? h('time', { dateTime: row.at }, new Date(row.at).toLocaleString()) : 'Time unavailable',
            ms === null ? null : h('span', null, ms < 1000 ? ms + ' ms' : formatDuration(ms, { live: true })))
        );
      })) : null
  );
}

export function NativeActivity() {
  const [request, setRequest] = useState(0);
  const [result, setResult] = useState(null);
  const loading = !result;
  useEffect(() => {
    let active = true;
    readNativeActivity(window.relaiNative).then(page => {
      if (active) setResult({ page });
    }).catch(() => {
      if (active) setResult({ failed: true });
    });
    return () => { active = false; };
  }, [request]);
  return h('section', { className: 'section native-activity', 'data-native-activity': '', 'aria-busy': loading },
    h('div', { className: 'feature-toolbar native-activity-toolbar' },
      h('p', { className: 'native-activity-note' },
        'Up to 50 recent events, newest first. Commands, file names and output are hidden.'),
      h('button', { type: 'button', className: 'secondary compact-button', disabled: loading,
        onClick: () => { setResult(null); setRequest(value => value + 1); } }, result?.failed ? 'Retry' : 'Refresh')
    ),
    loading ? h('p', { role: 'status', className: 'empty' }, 'Loading activity…')
      : result.failed ? h('p', { role: 'alert', className: 'connection-notice bad' },
        'Activity could not be verified. Check the local service in Connection.')
        : h(NativeActivityList, { page: result.page })
  );
}
