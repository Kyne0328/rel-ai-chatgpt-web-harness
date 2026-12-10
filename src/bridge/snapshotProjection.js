// The packaged Rust Snapshot module owns the ordinary plan and both receipt
// shapes. The host materializes opaque read-only evidence without serializing
// its bytes into WASM (e.g. a manifest can end in a lone UTF-16 surrogate).
import { loadPackagedProjection } from './packagedProjection.js';

const ABI = new Map([['abi_version',0],['manifest_count',0],['label_ptr',1],['label_len',1],
  ['page_start',0],['page_offer',2],['stock_plan',4],['stock_receipt',8],['connector_receipt',6],
  ['input_ptr',0],['output_ptr',0],['manifest_units',1],['receipt_ptr',0],
  ['profile_hint_count',0],['profile_hint_mask',1],['check_hint_term_count',0],['check_hint_selected',1]]);
const RECEIPT_BYTES = 4096;
// A receipt may choose from these connector-safe observations only. Never
// let a packaged module select local-only bodies, roots, or journal data.
const CONNECTOR_EVIDENCE = new Set([
  'ok', 'workspace', 'manifests', 'discoveredCommands', 'projectInstructions',
  'skills', 'skillDiscovery', 'fileCount', 'files', 'hints', 'git', 'recommendedFlow'
]);
const unavailable = () => new Error('Snapshot presentation unavailable.');
const check = value => { if (!value) throw unavailable(); };
const decoder = new TextDecoder('utf-8', { fatal: true });
let runtime;
let profile;

function labelsFromRust(api, start, count) {
  check(count > 0 && count <= 31);
  const labels = Array.from({length:count}, (_,i) => {
    const id = start + i, at = api.label_ptr(id), len = api.label_len(id);
    check(at > 0 && len > 0 && len <= 128 && at + len <= api.memory.buffer.byteLength);
    return decoder.decode(new Uint8Array(api.memory.buffer, at, len));
  });
  check(new Set(labels).size === labels.length);
  return Object.freeze(labels);
}

function load() {
  if (runtime) return runtime;
  try {
    const asset = loadPackagedProjection('snapshot', ABI,
      {input:[60003,1],output:[40000,2],receipt:[RECEIPT_BYTES,1]}, 64*1024, 2*1024*1024, unavailable);
    const {api} = asset;
    const manifests = labelsFromRust(api, 0, api.manifest_count());
    return runtime = { ...asset, manifests };
  } catch { throw unavailable(); }
}

function loadProjectProfile() {
  if (profile) return profile;
  const {api, manifests} = load();
  const hints = labelsFromRust(api, manifests.length, api.profile_hint_count());
  const terms = labelsFromRust(api, manifests.length + hints.length, api.check_hint_term_count());
  return profile = {api, manifests, hints, terms};
}

// These two displays use admitted manifest names and discovered display keys.
// Only masks go into WASM; no file paths, command values, or config are copied.
export function workspaceProfileHints(observed) {
  const {api, manifests, hints} = loadProjectProfile();
  const facts = manifests.reduce((mask,name,i) => observed.includes(name) ? mask | (1 << i) : mask, 0);
  const selected = api.profile_hint_mask(facts);
  check(selected >= 0 && selected < 2 ** hints.length);
  return hints.filter((_,i) => (selected & (1 << i)) !== 0);
}

export function projectCheckHintKeys(discovered) {
  const keys = Object.keys(discovered);
  if (!keys.length) return keys;
  const {api, terms} = loadProjectProfile();
  return keys.filter(key => {
    const command = discovered[key];
    const facts = terms.reduce((mask,term,i) =>
      key.includes(term) || command.includes(term) ? mask | (1 << i) : mask, 0);
    const selected = api.check_hint_selected(facts);
    check(selected === 0 || selected === 1);
    return selected === 1;
  }).sort((left,right) => left.localeCompare(right));
}

function receipt(call) {
  try {
    const {api, receipt:offset} = load();
    const size = call(api);
    check(Number.isSafeInteger(size) && size > 0 && size <= RECEIPT_BYTES);
    return JSON.parse(decoder.decode(new Uint8Array(api.memory.buffer, offset, size)));
  } catch { throw unavailable(); }
}

function materialize(rows, evidence, allowed) {
  check(Array.isArray(rows));
  const fields = [];
  for (const row of rows) {
    check(Array.isArray(row) && typeof row[0] === 'string');
    const [name, kind, payload] = row;
    if (kind === 'literal') {
      fields.push([name, payload]);
      continue;
    }
    check(!allowed || allowed.has(name));
    const value = Object.hasOwn(evidence, name) ? evidence[name] : undefined;
    switch (kind) {
      case 'copy':
        fields.push([name, value]);
        break;
      case 'optional':
        if (value != null && (!Array.isArray(value) || value.length > 0)) fields.push([name, value]);
        break;
      case 'prefix':
        check(Array.isArray(value) && Number.isInteger(payload) && payload >= 0 && payload <= value.length);
        fields.push([name, value.slice(0, payload)]);
        break;
      default:
        throw unavailable();
    }
  }
  return Object.fromEntries(fields);
}

// Rust does not grant path access. Confirm exact membership in the existing
// independent host allowlist before passing a name to fs.
export function snapshotManifestCatalog(allowed) {
  const {manifests} = load();
  check(manifests.length === allowed.size && manifests.every(path => allowed.has(path)));
  return manifests;
}

export function planStockSnapshot(configured, requested, active, config) {
  return receipt(api => api.stock_plan(Number(configured), Number(requested), active ? 1 : 0,
    active ? Number(config?.trustedBudgetMultiplier) : NaN));
}

export function finishStockSnapshot(plan, includeFiles, treeTruncated, evidence) {
  const mask = load().manifests.reduce((bits, name, i) =>
    Object.hasOwn(evidence.manifestContents, name) ? bits | (1 << i) : bits, 0);
  return materialize(receipt(api => api.stock_receipt(
    plan.maxEntries, plan.budgetMultiplied ? 1 : 0, includeFiles ? 1 : 0, treeTruncated ? 1 : 0,
    mask, evidence.files.length, evidence.skipped.length, evidence.git ? 1 : 0
  )), evidence);
}

export function compactSnapshot(evidence) {
  const {api} = load(), present = Array.isArray(evidence.files);
  let used = api.page_start(), kept = 0;
  check(used > 0);
  if (present) for (const file of evidence.files) {
    // Use the actual stock JSON wire length, including escaped lone surrogates.
    const size = Buffer.byteLength(JSON.stringify(file), 'utf8');
    const next = api.page_offer(used, size);
    if (next === 0) break;
    check(next > used);
    used = next;
    kept++;
  }
  const skipped = Array.isArray(evidence.skipped);
  return materialize(receipt(wasm => wasm.connector_receipt(
    present ? 1 : 0, present ? evidence.files.length : 0, kept,
    skipped ? 1 : 0, skipped ? evidence.skipped.length : 0, evidence.truncated === true ? 1 : 0
  )), evidence, CONNECTOR_EVIDENCE);
}

// The host only fills a bounded buffer. Rust returns exact UTF-16 units,
// including lone surrogates when the stock prefix ends mid-scalar.
export function snapshotManifestBody(observe) {
  const {api,input,output}=load();
  const raw=new Uint8Array(api.memory.buffer,input,60003);
  const body=Buffer.from(api.memory.buffer,output,40000);
  try {
    const size=observe(raw);
    if (size===null) return null;
    check(Number.isSafeInteger(size) && size>=0 && size<=raw.byteLength);
    const units=api.manifest_units(size);
    check(Number.isSafeInteger(units) && units>=0 && units*2<=body.length);
    return body.toString('utf16le',0,units*2);
  } finally { raw.fill(0); body.fill(0); }
}
