import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { createInterface } from 'node:readline';
import { localHttpFetch, reserveHttpTestPort } from './helpers/http-test-server.mjs';
import { readNativeLocalMonthlyTotals, readLocalUsageSnapshot, recordLocalToolOutcome, flushLocalAnalytics } from '../src/localAnalytics.js';
import { initializeStateDatabase, withStateDatabase } from '../src/stateDatabase.ts';

const root = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-monthly-view-'));
const config = { stateDir: root };
let view;
const month = '2026-08';
const unavailable = /Local monthly analytics are unavailable/;
const read = () => readNativeLocalMonthlyTotals(view, month);
const write = fn => withStateDatabase(config, fn, { transaction: true });
const cols = ['toolCalls', 'successes', 'failures', 'recoverableFailures', 'infrastructureFailures', 'executionMs'];
try {
  initializeStateDatabase(config, db => { view = db; });
  fs.mkdirSync(path.join(root, 'analytics', 'local'), { recursive: true });
  const legacy = path.join(root, 'analytics', 'local', month + '.json');
  fs.writeFileSync(legacy, '{"historical":"sentinel"}');
  assert.throws(read, unavailable);
  assert.equal(view.prepare("SELECT value FROM state_meta WHERE key='local_analytics_legacy_migrated_v1'").get(), undefined);
  assert.equal(fs.readFileSync(legacy, 'utf8'), '{"historical":"sentinel"}');
  fs.unlinkSync(legacy);
  assert.throws(() => readNativeLocalMonthlyTotals(view, '2026-13'), unavailable);
  assert.throws(() => write(db => readNativeLocalMonthlyTotals(db, month)), unavailable);

  for (const [ok, durationMs] of [[true, 31], [false, 12]]) {
    assert.equal(recordLocalToolOutcome(config, {
      tool: 'relai_read', workspace: 'private-fixture', at: month + '-08T10:15Z', durationMs, ok
    }), true);
  }
  const parity = () => {
    const stock = readLocalUsageSnapshot(config, month).totals;
    return { month, ...Object.fromEntries(cols.map(key => [key, stock[key]])) };
  };
  assert.equal(view.prepare('SELECT dirty FROM analytics_counter_state WHERE month=?').get(month).dirty, 1);
  assert.deepEqual(read(), parity());
  assert.equal(read().toolCalls, 2);
  assert(!JSON.stringify(read()).includes('private-fixture'));
  const zero = readNativeLocalMonthlyTotals(view, '2026-09');
  assert.deepEqual(zero, { month:'2026-09', ...Object.fromEntries(cols.map(key => [key, 0])) });
  assert.equal(view.isTransaction, false);

  write(db => db.prepare("UPDATE analytics_counter_rows SET payload='{}' WHERE month=? AND bucket='' AND kind='totals'").run(month));
  assert.throws(read, unavailable);
  const restoredTotals = { toolCalls:2, successes:1, failures:1, recoverableFailures:0, infrastructureFailures:0, executionMs:43 };
  write(db => db.prepare("UPDATE analytics_counter_rows SET payload=? WHERE month=? AND bucket='' AND kind='totals'")
    .run(JSON.stringify(restoredTotals), month));
  assert.deepEqual(read(), { month, ...restoredTotals });
  await flushLocalAnalytics(config);
  assert.equal(view.prepare('SELECT dirty FROM analytics_counter_state WHERE month=?').get(month).dirty, 0);
  assert.deepEqual(read(), parity());
  const original = view.prepare('SELECT payload FROM analytics_months WHERE month=?').get(month).payload;
  for (const invalid of ['{', JSON.stringify({ schemaVersion:5, month, totals:{} }), ' '.repeat(4 * 1024 * 1024 + 1)]) {
    write(db => db.prepare('UPDATE analytics_months SET payload=? WHERE month=?').run(invalid, month));
    assert.throws(read, unavailable);
    assert.equal(view.isTransaction, false);
  }
  write(db => db.prepare('UPDATE analytics_months SET payload=? WHERE month=?').run(original, month));
  const meta = 'local_analytics_legacy_migrated_v1_outcome';
  write(db => db.prepare('UPDATE state_meta SET value=? WHERE key=?').run('{"version":1,"recoveryRequired":true}', meta));
  assert.throws(read, unavailable);
  assert.equal(view.isTransaction, false);
} finally {
  await flushLocalAnalytics(config);
  view?.close();
  fs.rmSync(root, { recursive:true, force:true });
}

const home = fs.realpathSync.native(fs.mkdtempSync(path.join(os.tmpdir(), 'relai-native-monthly-owner-')));
const state = path.join(home, 'state'), configPath = path.join(home, 'config.json');
const token = 'fixture-native-monthly-owner-token';
const ownerConfig = {version:7, stateDir:state, telemetry:{diagnosticsEnabled:false,usageReportingEnabled:false,endpoint:''}, workspaces:{}};
fs.mkdirSync(state);
fs.writeFileSync(configPath, JSON.stringify(ownerConfig), {mode:0o600});
fs.writeFileSync(path.join(state, '.env'), 'REL_AI_MCP_TOKEN=' + token + '\n', {mode:0o600});
async function listener(parentControlled) {
  const port = await reserveHttpTestPort();
  const child = spawn(process.execPath, ['bin/rel-ai-mcp-http.js', '--host', '127.0.0.1', '--port', String(port), '--no-profile-write'], {
    cwd: new URL('../', import.meta.url),
    env: { PATH:process.env.PATH, SystemRoot:process.env.SystemRoot, HOME:home, USERPROFILE:home,
      REL_AI_MCP_CONFIG:configPath, REL_AI_MCP_STATE_DIR:state, ...(parentControlled ? {REL_AI_MCP_PARENT_CONTROL:'1'} : {}) },
    stdio:['pipe','ignore','pipe'], windowsHide:true
  });
  const exit = once(child, 'exit');
  const ready = Promise.withResolvers();
  let notes = '';
  const lines = createInterface({ input:child.stderr });
  lines.on('line', line => {
    notes = (notes + line + '\n').slice(-8192);
    if (line.endsWith('HTTP server listening on http://127.0.0.1:' + port)) ready.resolve(true);
  });
  let timer;
  try {
    const deadline = new Promise(resolve => { timer = setTimeout(() => resolve(false), 20_000); });
    assert.equal(await Promise.race([ready.promise, exit, deadline]), true, notes);
    const base = 'http://127.0.0.1:' + port;
    const login = await localHttpFetch(base + '/dashboard?token=' + token);
    assert.equal(login.status, 200);
    const cookie = login.headers.get('set-cookie').split(';')[0];
    await login.arrayBuffer();
    const bearer = 'Bearer ' + token;
    const analytics = async (status, query = '?month=' + month, headers = {cookie, authorization:bearer}) => {
      const response = await localHttpFetch(base + '/api/native/monthly-analytics' + query, { headers });
      assert.equal(response.status, status);
      return await response.json();
    };
    if (!parentControlled) {
      await analytics(404);
      return;
    }
    await analytics(401, '?month=' + month, {authorization:bearer});
    await analytics(401, '?month=' + month, {cookie});
    await analytics(401, '?month=' + month, {cookie, authorization:bearer + '-wrong'});
    await analytics(400, '?month=' + month + '&month=' + month);
    await analytics(503); // Pristine, not migrated; do not lie with a zero.
    assert.equal(withStateDatabase(ownerConfig, db => db.prepare("SELECT value FROM state_meta WHERE key='local_analytics_legacy_migrated_v1'").get(), {readonly:true}), undefined);
    assert.equal(recordLocalToolOutcome(ownerConfig, { tool:'relai_read', workspace:'private-sentinel', ok:true, at:month + '-08T10:15Z', durationMs:17 }), true);
    const reply = await analytics(200);
    assert.deepEqual(reply, {ok:true, analytics:{month, toolCalls:1, successes:1, failures:0,
      recoverableFailures:0, infrastructureFailures:0, executionMs:17}});
    assert.deepEqual((await analytics(200, '?month=2026-09')).analytics, {month:'2026-09', ...Object.fromEntries(cols.map(key => [key, 0]))});
    fs.writeFileSync(configPath, JSON.stringify(ownerConfig) + '\n', {mode:0o600});
    await analytics(503); // The bound config generation cannot be refreshed through this endpoint.
  } finally {
    clearTimeout(timer);
    if (child.exitCode === null && child.signalCode === null) {
      if (parentControlled) child.stdin.end('shutdown\n');
      else child.kill('SIGTERM');
    }
    let stopTimer;
    try {
      const deadline = new Promise(resolve => { stopTimer = setTimeout(() => { child.kill('SIGKILL'); resolve(null); }, 15_000); });
      const result = await Promise.race([exit, deadline]);
      assert.notEqual(result, null, notes);
      if (parentControlled) assert.equal(result[0], 0, notes);
    } finally {
      clearTimeout(stopTimer);
      lines.close();
    }
  }
}
try {
  await listener(false);
  await listener(true);
} finally {
  await flushLocalAnalytics(ownerConfig);
  fs.rmSync(home, {recursive:true, force:true});
}
console.log('Native monthly Analytics: durable totals parity, healthy zero, bounds, both auth layers and stale-generation refusal passed.');
