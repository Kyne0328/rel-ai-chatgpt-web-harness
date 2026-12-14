// Source and unselected platforms only. The Linux npm and DEB products
// omit this owner; they retain the live manager's pipe/PTY handles.
export async function legacyProcessWrite(config, record, args, inputSignal, {
  clampNumber, notePtyInputAttempt, scheduleInteractivePtyRetirement, managedProcessInputError,
  resizeManagedPty, writeInitialProcessInput
}) {
  if (!['starting', 'running'].includes(record.status)) throw new Error(`Process ${record.processId} is not accepting input.`);
  const hasInput = args.input !== undefined;
  const hasResize = args.columns !== undefined || args.rows !== undefined;
  if (!hasInput && !hasResize) throw new Error('relai_process action "write" requires input or PTY columns+rows.');
  const input = hasInput ? String(args.input ?? '') : '';
  const bytes = Buffer.byteLength(input, 'utf8');
  if (bytes > 1024 * 1024) throw new Error('Process input exceeds 1 MiB.');
  if (hasInput && record.pty) {
    notePtyInputAttempt(record);
    scheduleInteractivePtyRetirement(config, record);
  }
  if (inputSignal?.aborted) throw managedProcessInputError(record, inputSignal, false);
  if (hasResize) {
    if (!record.pty || !record.ptyProcess) throw new Error('PTY resize requires a running pty:true process.');
    if (args.columns === undefined || args.rows === undefined) throw new Error('PTY resize requires both columns and rows.');
    await resizeManagedPty(config, record, clampNumber(args.columns, 1, 1000, record.columns || 80),
      clampNumber(args.rows, 1, 1000, record.rows || 24));
  }
  if (hasInput) {
    try {
      await writeInitialProcessInput(record, input, inputSignal);
    } catch (error) {
      if (hasResize && error instanceof Error) error.message += ' The PTY resize was already applied.';
      throw error;
    }
  }
  return {
    ok: true, processId: record.processId, acceptedBytes: bytes, status: record.status,
    ...(hasResize ? { resized: true, columns: record.columns, rows: record.rows } : {})
  };
}
