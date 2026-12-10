// Only host-observed labels, hit counts and workflow evidence enter Rust.
// Rust scores and orders them; the result can nominate only existing groups.
import { loadPackagedProjection } from './packagedProjection.js';

const MAX_GROUPS = 1000;
const INPUT_BYTES = 131072;
const ABI = new Map([['abi_version', 0], ['input_ptr', 0], ['positions_ptr', 0],
  ['begin', 2], ['offer', 4], ['finish', 0]]);
const OWNED = 1;
const IMPACTED = 2;
const PACKAGE = 4;
const encoder = new TextEncoder();
const unavailable = () => new Error('Search result ranking is unavailable.');
const check = value => { if (!value) throw unavailable(); };
let runtime;

function load() {
  if (runtime) return runtime;
  try {
    runtime = loadPackagedProjection('search-ranking', ABI,
      { input: [INPUT_BYTES, 1], positions: [MAX_GROUPS * 4, 4] },
      128 * 1024, 4 * 1024 * 1024, unavailable);
    return runtime;
  } catch {
    throw unavailable();
  }
}

// Map host workflow labels to facts, not weights. These labels are not
// filesystem admission and are never used here to open or authorize a path.
function evidence(context) {
  const normalizeLabel = value => String(value || '').trim().replaceAll('\\', '/').replace(/^\.\//, '').replace(/\/$/, '');
  const owned = new Set((context.taskOwnedPaths || []).map(normalizeLabel));
  const impacted = new Set((context.impactedPaths || []).map(normalizeLabel));
  const packages = (context.packagePaths || []).map(normalizeLabel).filter(Boolean);
  return path => {
    const label = normalizeLabel(path);
    if (!label) return [0, 0];
    const mask = (owned.has(label) ? OWNED : 0)
      | (impacted.has(label) ? IMPACTED : 0)
      | (packages.some(p => label === p || label.startsWith(p + '/')) ? PACKAGE : 0);
    return [mask, Number(context.graphPathScores?.[label] || 0)];
  };
}

export function rankMatchGroups(groups, pattern, workflowContext = {}) {
  if (!groups.length) return [];
  check(groups.length <= MAX_GROUPS);
  const { input, positions, instantiate } = load();
  const api = instantiate();
  const write = value => {
    const view = new Uint8Array(api.memory.buffer, input, INPUT_BYTES);
    const { read, written } = encoder.encodeInto(value, view);
    check(read === value.length);
    return written;
  };
  const hints = evidence(workflowContext);
  check(api.begin(write(String(pattern || '')), groups.length) === 0);
  for (const group of groups) {
    const [mask, graph] = hints(group.path);
    check(api.offer(write(String(group.path || '')), group.matches.length, mask, graph) === 0);
  }
  const count = api.finish();
  check(count === groups.length);
  const output = new DataView(api.memory.buffer, positions, count * 4);
  const selected = new Set();
  return Array.from({ length: count }, (_, slot) => {
    const index = output.getUint32(slot * 4, true);
    check(index < count && !selected.has(index));
    selected.add(index);
    return groups[index];
  });
}
