function contextDiagnostics(parts = {}) {
  const diagnostics = {};
  let totalBytes = 0;
  for (const [name, value] of Object.entries(parts)) {
    if (value == null) continue;
    const bytes = serializedBytes(value);
    totalBytes += bytes;
    diagnostics[name] = { bytes, estimatedTokens: Math.ceil(bytes / 4) };
  }
  diagnostics.total = { bytes: totalBytes, estimatedTokens: Math.ceil(totalBytes / 4) };
  return diagnostics;
}

function serializedBytes(value) {
  return Buffer.byteLength(typeof value === 'string' ? value : JSON.stringify(value), 'utf8');
}

export { contextDiagnostics };
