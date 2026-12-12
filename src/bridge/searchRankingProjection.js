// Only host-observed labels, hit counts and workflow evidence enter Rust.
// Rust scores and orders them; the result can nominate only existing groups.
import { workflowPathEvidence as evidence } from '../workflow/searchEvidence.js';
import { loadPackagedProjection } from './packagedProjection.js';

const MAX_GROUPS = 1000;
const INPUT_BYTES = 131072;
const ABI = new Map([['abi_version', 0], ['input_ptr', 0], ['positions_ptr', 0],
  ['begin', 2], ['offer', 4], ['finish', 0]]);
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
