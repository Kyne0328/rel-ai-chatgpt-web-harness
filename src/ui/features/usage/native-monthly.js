import React, { useEffect, useState } from 'react';

const h = React.createElement;
const FIELDS = ['toolCalls', 'successes', 'failures', 'recoverableFailures', 'infrastructureFailures', 'executionMs'];
const monthLabel = new Intl.DateTimeFormat(undefined, { month:'long', year:'numeric', timeZone:'UTC' });
const integer = new Intl.NumberFormat();
const seconds = new Intl.NumberFormat(undefined, { style:'unit', unit:'second', maximumFractionDigits:2 });

async function readMonthlyAnalytics(bridge, month) {
  if (typeof bridge?.readMonthlyAnalytics !== 'function') throw new Error('Analytics unavailable.');
  const result = await bridge.readMonthlyAnalytics(month);
  if (!result || Array.isArray(result) || Object.keys(result).length !== 7 || result.month !== month ||
      !FIELDS.every(key => Object.hasOwn(result, key) && Number.isSafeInteger(result[key]) && result[key] >= 0) ||
      result.toolCalls !== result.successes + result.failures) throw new Error('Analytics unavailable.');
  return { month, ...Object.fromEntries(FIELDS.map(key => [key, result[key]])) };
}

function months(now = new Date()) {
  return Array.from({ length:7 }, (_, i) => {
    const date = new Date(Date.UTC(now.getUTCFullYear(), now.getUTCMonth() - i, 1));
    return { month:date.toISOString().slice(0, 7), label:monthLabel.format(date) };
  });
}

export function NativeMonthlyAnalytics() {
  const [options] = useState(months);
  const [month, setMonth] = useState(options[0].month);
  const [version, setVersion] = useState(0);
  const [result, setResult] = useState(null);
  useEffect(() => {
    let current = true;
    readMonthlyAnalytics(globalThis.window?.relaiNative, month).then(value => {
      if (current) setResult(value);
    }).catch(() => { if (current) setResult(false); });
    return () => { current = false; };
  }, [month, version]);
  const current = result && result.month === month ? result : null;
  const rows = current ? [
    ['Actions', integer.format(current.toolCalls)],
    ['Successful actions', integer.format(current.successes)],
    ['Failed actions', integer.format(current.failures)],
    ['Retryable problems', integer.format(current.recoverableFailures)],
    ['Internal errors', integer.format(current.infrastructureFailures)],
    ['Average time', current.toolCalls ? seconds.format(current.executionMs / current.toolCalls / 1_000) : 'Not enough data']
  ] : [];
  return h('section', { className:'card', 'aria-label':'Local monthly analytics' },
    h('div', { className:'card-head' },
      h('div', null,
        h('h2', { className:'item-title' }, 'Monthly analytics'),
        h('p', { className:'item-sub' }, 'Action totals for this computer, by UTC month.')),
      h('label', null, 'Month ', h('select', { value:month, onChange:event => {
        setResult(null); setMonth(event.target.value);
      } }, options.map(option => h('option', { key:option.month, value:option.month }, option.label)))),
      h('button', { type:'button', className:'secondary compact-button', disabled:result === null,
        onClick:() => { setResult(null); setVersion(i => i + 1); } }, 'Refresh')),
    h('div', { className:'card-body', 'aria-busy':result === null },
      h('p', { role:'status' }, result === null ? 'Loading monthly analytics…' :
        result === false ? 'Monthly analytics could not be verified.' :
          current && current.toolCalls === 0 ? 'No actions recorded for this month.' : 'Monthly totals loaded.'),
      result === false ? h('p', null,
        'Older or unavailable history is not shown as zero. Check the ', h('a', { href:'#settings/connection' }, 'local service'), ' and retry.') : null,
      rows.length ? h('dl', null, rows.map(([label, value]) => h('div', { key:label, className:'list-item' },
        h('dt', null, label), h('dd', null, value)))) : null));
}
