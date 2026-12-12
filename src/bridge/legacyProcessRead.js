// Source and unselected roles only. Selected Linux products omit this
// public operation, preserving separate dashboard and lifecycle log consumers.
export function legacyProcessRead(record, args, { clampNumber, processMetadataRevision, readLogRange, processSnapshot }) {
  const maxBytes = clampNumber(args.maxBytes, 1000, 1024 * 1024, 65536);
  const revision = processMetadataRevision(record);
  const includeMetadata = args.includeMetadata !== false
    && String(args.metadataRevision || '') !== revision;
  const output = {
    stdout: readLogRange(record, 'stdout', args.stdoutOffset, maxBytes),
    stderr: readLogRange(record, 'stderr', args.stderrOffset, maxBytes)
  };
  if (!includeMetadata) {
    return {
      ok: !['failed', 'orphaned'].includes(record.status),
      processId: record.processId,
      status: record.status,
      metadataRevision: revision,
      ...output
    };
  }
  return { ...processSnapshot(record), ...output };
}
