// The process owner supplies already-admitted records. The import-free
// projector sees only phase codes and parsed timestamps, never record IDs,
// credentials, paths, PIDs, log text, or the ability to act on a process.
import { loadPackagedProjection } from './packagedProjection.js';

const PHASES = ['starting', 'running', 'stopping', 'orphaned', 'stopped', 'exited', 'failed'];
const ABI = new Map([['abi_version',0],['output_ptr',0],['begin',4],['observe',4],
  ['finish',0],['matches',1],['reset',0]]);
const MAX_PAGE = 500;
const unavailable = () => new Error('Native process list unavailable.');
let runtime;

function check(value) {
  if (!value) throw unavailable();
}

export function projectProcessPositions(records, args) {
  let loaded;
  try {
    runtime ||= loadPackagedProjection('process-list', ABI,
      {output:[MAX_PAGE * 4,4]}, 64*1024, 2*1024*1024, unavailable);
    loaded = runtime;
    const {api, output} = loaded;
    const status = String(args.status || '').trim();
    const phase = status ? PHASES.indexOf(status) : -1;
    const flags = (args.includeTerminal === true ? 1 : 0) | (args.terminalOnly === true ? 2 : 0);
    const limit = api.begin(status && phase === -1 ? -2 : phase, flags, Number(args.limit), records.length);
    check(limit >= 1 && limit <= MAX_PAGE);
    for (const record of records) {
      check(api.observe(PHASES.indexOf(record.status), Date.parse(record.startedAt),
        record.endedAt ? Date.parse(record.endedAt) : NaN, record.endedAt ? 1 : 0) === 0);
    }
    const count = api.finish();
    if (count === -2) {
      // Preserve only the old ordering of admitted rows with an invalid
      // timestamp. V8 treats NaN comparisons as equal; substituting a sort
      // key would reorder legacy records. Rust still selects and caps.
      const positions = [];
      for (let i = 0; i < records.length; i++) {
        const match = api.matches(PHASES.indexOf(records[i].status));
        check(match === 0 || match === 1);
        if (match === 1) positions.push(i);
      }
      const stamp = record => Date.parse(args.terminalOnly === true
        ? String(record.endedAt || record.startedAt || '') : record.startedAt);
      return positions.sort((left, right) => stamp(records[right]) - stamp(records[left])).slice(0, limit);
    }
    check(count >= 0 && count <= limit && count <= records.length);
    const positions = Array.from(new Uint32Array(api.memory.buffer, output, count));
    check(new Set(positions).size === count && positions.every(i => i < records.length));
    return positions;
  } catch {
    throw unavailable();
  } finally {
    loaded?.api.reset();
  }
}
