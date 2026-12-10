// Git commands, decoding, paths and ownership stay with their existing host.
// The packaged receipt receives only observed facts and selects output shape.
import { loadPackagedProjection } from '../bridge/packagedProjection.js';
import { gitStatusEntryPaths } from './gitStatus.js';

const ABI = new Map([['abi_version',0],['input_ptr',0],['field_ptr',1],['field_len',1],
  ['layout',1],['budget',1],['offer',4],['trim',1]]);
const WORDS = 2048;
const OK = 1 << 16, TASK_SUMMARY = 1 << 17;
const unavailable = () => new Error('Git status receipt unavailable.');
let runtime;

function check(value) {
  if (!value) throw unavailable();
}

export function gitStatusReceiptBudget(value) {
  const {api} = load();
  return api.budget(Number(value));
}

export function makeGitStatusReceipt({workspace, parsed, ownership, maxBytes, taskScoped, statusError}) {
  const {api, fields} = load();
  const layout = api.layout((parsed.repositoryHead !== undefined ? 1 : 0)
    | (ownership.baselineSource ? 2 : 0) | (statusError ? 4 : 0) | (taskScoped ? 8 : 0));
  check(layout > 0 && layout < (1 << 18));
  const scoped = Boolean(layout & TASK_SUMMARY);
  const sessionChangedFiles = scoped ? ownership.sessionTouched : ownership.sessionChanged;
  const sessionPaths = scoped ? new Set(sessionChangedFiles) : null;
  const evidence = {
    ok: Boolean(layout & OK),
    workspace: workspace.alias,
    branch: ownership.branch,
    aheadBehind: ownership.aheadBehind,
    unborn: ownership.unborn,
    repositoryHead: parsed.repositoryHead,
    status: formatGitStatusReceipt(lines(ownership), maxBytes, true, 'git status'),
    statusEntries: ownership.entries,
    changedFiles: [...new Set(ownership.entries.flatMap(gitStatusEntryPaths))],
    untrackedFiles: ownership.entries.filter(entry => entry.untracked).map(entry => entry.path),
    sessionChangedFiles,
    baselineChangedFiles: ownership.baselineChanged,
    untrackedSessionFiles: scoped ? ownership.untrackedSession.filter(file => sessionPaths.has(file)) : ownership.untrackedSession,
    untrackedBaselineFiles: ownership.untrackedBaseline,
    baselineSource: ownership.baselineSource,
    stderr: statusError ? formatGitStatusReceipt([statusError], maxBytes, false, 'git status stderr') : undefined
  };
  return Object.fromEntries(fields.flatMap((name, i) => (layout & (1 << i)) !== 0 ? [[name, evidence[name]]] : []));
}

function* lines(ownership) {
  if (ownership.branchRaw) yield ownership.branchRaw;
  for (const entry of ownership.entries) yield entry.raw || `${entry.indexStatus}${entry.worktreeStatus} ${entry.path}`;
}

function load() {
  if (runtime) return runtime;
  try {
    const asset = loadPackagedProjection('git-status', ABI, {input:[WORDS*2,2]}, 64*1024, 2*1024*1024, unavailable);
    const {api} = asset, decoder = new TextDecoder('utf-8', {fatal:true});
    const fields = Array.from({length:16}, (_, i) => {
      const at = api.field_ptr(i), size = api.field_len(i);
      check(at > 0 && size > 0 && size <= 64 && at + size <= api.memory.buffer.byteLength);
      return decoder.decode(new Uint8Array(api.memory.buffer, at, size));
    });
    check(new Set(fields).size === fields.length);
    return runtime = { ...asset, fields:Object.freeze(fields) };
  } catch { throw unavailable(); }
}

export function formatGitStatusReceipt(parts, cap, newline, label) {
  const {api, input} = load();
  const rendered = [];
  let used = 0;
  for (const text of parts) {
    const bytes = Buffer.byteLength(text, 'utf8');
    const step = api.offer(used, bytes, cap, newline ? 1 : 0);
    check(step !== -2147483648);
    if (step < 0) {
      const stop = -step - 1;
      check(stop >= 0 && stop <= bytes);
      const decoded = Buffer.from(text, 'utf8').subarray(0, stop).toString('utf8');
      let end = decoded.length;
      // A byte cut may split one UTF-8 scalar. Rust removes the exact trailing
      // replacement units, even when a long run spans several fixed buffers.
      while (end > 0) {
        const count = Math.min(WORDS, end), offset = end - count;
        const view = new Uint16Array(api.memory.buffer, input, count);
        for (let i = 0; i < count; i++) view[i] = decoded.charCodeAt(offset + i);
        const retained = api.trim(count);
        check(retained >= 0 && retained <= count);
        end = offset + retained;
        if (retained) break;
      }
      rendered.push(decoded.slice(0, end), `\n[rel-ai-mcp ${label} truncated at ${cap} bytes]`);
      break;
    }
    check(step === bytes + Number(newline));
    used += step;
    rendered.push(text);
    if (newline) rendered.push('\n');
  }
  return rendered.join('');
}
