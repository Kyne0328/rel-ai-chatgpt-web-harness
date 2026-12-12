// Source and unselected package roles only. Selected Linux roles replace
// this entire action module with the canonical Diagnostics owner.
import * as path from 'node:path';
import { runProcess } from '../process.js';
import { isTimeoutAbort } from '../abortSignals.js';
import { clampNumber } from './limits.js';
import { diagnosticInputs, finishDiagnosticProgress, runDiagnosticPlan } from './diagnosticsPlan.js';
import { projectDiagnostics } from './diagnosticProjection.js';
async function relaiDiagnosticsRun(workspace, config, args = {}, context = {}) {
  const commands = selectDiagnosticCommands(workspace, args);
  if (!commands.length) {
    return { ok: false, workspace: workspace.alias, commands: [], diagnostics: [], message: 'No diagnostic command was detected. Pass command or configure lint/typecheck/analyze/vet/clippy checks.' };
  }
  const { results, signal, execution } = await runDiagnosticPlan(workspace, config, args, context, commands,
    args.stopOnFailure !== false, (command, options) => runProcess(command, [], {
      ...options, shell:true, commandString:command
    }, config));
  const diagnostics = results.flatMap(row => {
    const parsed = parseDiagnostics(`${row.stdout || ''}\n${row.stderr || ''}`, row.command, workspace.path);
    row.diagnostics = parsed.length;
    return parsed;
  });
  const projection = projectDiagnostics(diagnostics, Math.floor(clampNumber(args.maxResults, 1, 5000, 500)));
  const timedOut = isTimeoutAbort(signal) || results.some(item => item.timedOut === true);
  const cancelled = (signal?.aborted === true && !isTimeoutAbort(signal)) || results.some(item => item.cancelled === true);
  const ok = !cancelled && !timedOut && results.length === commands.length && results.every(item => item.ok);
  finishDiagnosticProgress(commands, results, { cancelled, timedOut, ok });
  return {
    ok,
    workspace: workspace.alias,
    commands,
    results,
    diagnostics: projection.diagnostics,
    diagnosticCount: diagnostics.length,
    completedUnits: results.filter(item => item.cancelled !== true).length,
    totalUnits: commands.length,
    execution,
    cancelled,
    timedOut,
    truncated: projection.truncated
  };
}

function selectDiagnosticCommands(workspace, args) {
  const { explicit, candidates } = diagnosticInputs(workspace, args);
  if (explicit) return [...new Set(candidates)];
  const diagnostic = candidates.filter(command => /(?:typecheck|tsc|eslint|lint|analy[sz]e|mypy|pyright|ruff|vet|clippy|doctor|check)/i.test(command));
  return diagnostic.length ? diagnostic : candidates.slice(0, 2);
}

function parseDiagnostics(output, command, workspaceRoot) {
  const source = diagnosticSource(command);
  const diagnostics = [];
  for (const rawLine of String(output || '').split(/\r?\n/)) {
    const line = rawLine.trim();
    if (!line) continue;
    const parsed = parseDiagnosticLine(line);
    if (!parsed) continue;
    diagnostics.push({
      path: normalizeDiagnosticPath(parsed.path, workspaceRoot),
      line: parsed.line,
      column: parsed.column,
      severity: parsed.severity,
      code: parsed.code,
      message: parsed.message.slice(0, 2000),
      source
    });
  }
  return diagnostics;
}

function parseDiagnosticLine(line) {
  let match = /^(.*?)[(:](\d+)[,:](\d+)\)?\s*[-:]\s*(error|warning|warn|info)?\s*([A-Za-z]+\d+)?\s*[:-]?\s*(.+)$/i.exec(line);
  if (match) return { path: match[1], line: Number(match[2]), column: Number(match[3]), severity: normalizeSeverity(match[4]), code: match[5] || '', message: match[6] };
  match = /^(.*?):(\d+):(\d+):\s*(error|warning|note|info):\s*(.+?)(?:\s+\[([^\]]+)\])?$/i.exec(line);
  if (match) return { path: match[1], line: Number(match[2]), column: Number(match[3]), severity: normalizeSeverity(match[4]), code: match[6] || '', message: match[5] };
  match = /^(.+?):(\d+):(\d+)\s+([A-Z]\d+)\s+(.+)$/.exec(line);
  if (match) return { path: match[1], line: Number(match[2]), column: Number(match[3]), severity: 'error', code: match[4], message: match[5] };
  return null;
}

function normalizeDiagnosticPath(value, root) {
  const text = String(value || '').trim().replace(/^['"]|['"]$/g, '');
  if (!text) return '';
  if (path.isAbsolute(text)) return path.relative(root, text).replaceAll(path.sep, '/');
  return text.replaceAll('\\', '/').replace(/^\.\//, '');
}

function normalizeSeverity(value) {
  const text = String(value || 'error').toLowerCase();
  if (text === 'warn') return 'warning';
  if (text === 'note') return 'info';
  return ['error', 'warning', 'info'].includes(text) ? text : 'error';
}

function diagnosticSource(command) {
  const text = String(command).toLowerCase();
  for (const source of ['typescript', 'eslint', 'mypy', 'pyright', 'ruff', 'dart', 'flutter', 'clippy', 'cargo', 'go', 'javac', 'gradle']) {
    if (text.includes(source)) return source;
  }
  if (text.includes('tsc')) return 'typescript';
  if (text.includes('analyze')) return 'analyzer';
  return 'command';
}

export { relaiDiagnosticsRun };