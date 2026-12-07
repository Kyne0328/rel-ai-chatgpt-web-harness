import * as fs from 'node:fs';
import { resolveSafePath } from '../safety.js';
import { previewReadAllowance, renderUntrackedPart, renderUntrackedOmitted,
  renderUntrackedExhausted } from './gitReviewProjection.js';

function buildUntrackedDiff(workspace, paths, maxBytes = 1024 * 1024) {
  const budget = Math.max(0, Math.min(5 * 1024 * 1024, Math.floor(Number(maxBytes) || 0)));
  const sections = [];
  let remaining = budget;
  let truncated = false;
  let readOmitted = false;
  for (const relativePath of paths) {
    if (remaining < 256) {
      truncated = true;
      sections.push(renderUntrackedExhausted());
      break;
    }
    let descriptor, label, stat, bytes;
    let omitted = false;
    try {
      try {
        const safe = resolveSafePath(workspace.path, relativePath, { operation: 'review' });
        label = safe.relativePath;
        descriptor = fs.openSync(safe.absolutePath, 'r');
        stat = fs.fstatSync(descriptor);
        if (!stat.isFile()) throw new Error('Not a regular file.');
      } catch {
        omitted = true;
      }
      if (!omitted) {
        // A bounded budget from Rust is needed before allocating or reading.
        // A projector failure is not a filesystem omission and must propagate.
        const allowance = previewReadAllowance(label, remaining);
        try {
          const data = Buffer.alloc(Math.min(stat.size, allowance));
          let count = 0;
          while (count < data.length) {
            const read = fs.readSync(descriptor, data, count, data.length - count, count);
            if (!read) break;
            count += read;
          }
          bytes = data.subarray(0, count);
        } catch {
          omitted = true;
        }
      }
    } finally {
      if (descriptor !== undefined) fs.closeSync(descriptor);
    }
    const part = omitted
      ? renderUntrackedOmitted(remaining)
      : renderUntrackedPart(label, bytes, bytes.length < stat.size, remaining);
    readOmitted ||= omitted;
    truncated ||= part.truncated;
    sections.push(part.text);
    remaining -= Buffer.byteLength(part.text);
  }
  return { text: sections.join(''), truncated, readOmitted };
}

function normalizePaths(values) {
  return [...new Set((values || []).map(value => String(value || '').trim().replaceAll('\\', '/').replace(/^\.\//, '')).filter(Boolean))].sort();
}

export { buildUntrackedDiff, normalizePaths };
