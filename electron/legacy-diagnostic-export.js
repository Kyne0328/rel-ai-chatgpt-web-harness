// Existing export writer for development and non-Windows packages only.
import * as fs from 'node:fs';
import * as path from 'node:path';

export async function exportLegacyDiagnosticReport({
  sanitized, exportedAt, ensureDirectory, encodeDiagnosticPayload, fileTimestamp
}) {
  const text = encodeDiagnosticPayload({ schemaVersion: 1, exportedAt: exportedAt.toISOString(), report: sanitized });
  const directory = await ensureDirectory();
  const filename = `relai-diagnostic-state-${fileTimestamp(exportedAt)}.json`;
  const target = path.join(directory, filename);
  await fs.promises.writeFile(target, text, { encoding: 'utf8', mode: 0o600 });
  return { ok: true, path: target, directory, filename };
}
