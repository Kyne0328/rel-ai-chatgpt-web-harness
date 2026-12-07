// Preserve the former template string's equality in UTF-16, without
// concatenating potentially long display paths or losing lone surrogates.
import { createHash } from 'node:crypto';

const SEPARATOR = ':';
const WORDS = 2048;

function keyParts(row) {
  return [String(row.path), SEPARATOR, String(row.line), SEPARATOR, String(row.column),
    SEPARATOR, String(row.code), SEPARATOR, String(row.message)];
}

export function diagnosticKeyDigest(row) {
  const hash = createHash('sha256'), buf = Buffer.allocUnsafe(WORDS * 2);
  let words = 0, size = 0;
  for (const part of keyParts(row)) {
    size += part.length;
    for (let i = 0; i < part.length; i++) {
      buf.writeUInt16LE(part.charCodeAt(i), words++ * 2);
      if (words === WORDS) { hash.update(buf); words = 0; }
    }
  }
  if (words) hash.update(buf.subarray(0, words * 2));
  return { digest:hash.digest(), codeUnits:size };
}

// The selector supplies the interval and never receives references to the
// source rows. Consume complete part lengths so a chunk may cross a colon.
export function writeDiagnosticKeyWindow(row, start, count, view) {
  if (!Number.isSafeInteger(start) || start < 0 || !Number.isInteger(count) || count < 0
    || count > WORDS || !(view instanceof DataView) || view.byteLength < count * 2) return false;
  let skipped = start, written = 0;
  for (const part of keyParts(row)) {
    if (skipped >= part.length) { skipped -= part.length; continue; }
    for (let i = skipped; i < part.length && written < count; i++) {
      view.setUint16(written++ * 2, part.charCodeAt(i), true);
    }
    skipped = 0;
    if (written === count) return true;
  }
  return skipped === 0 && written === count;
}
