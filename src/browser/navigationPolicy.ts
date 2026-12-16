// WHATWG URL parsing stays in the browser host. A private ownership frame
// never contains the destination's address, credentials or other page data.
type Destination =
  | Readonly<{ kind: 'missing' | 'malformed' | 'unsupported' }>
  | Readonly<{ kind: 'http'; target: string }>;

function browserDestination(value: unknown): Destination {
  const raw = String(value || '').trim();
  if (!raw) return { kind: 'missing' };
  try {
    const url = new URL(raw);
    if (url.protocol === 'http:' || url.protocol === 'https:') return { kind: 'http', target: url.href };
    return { kind: 'unsupported' };
  } catch {
    return { kind: 'malformed' };
  }
}

function browserDestinationError(kind: Exclude<Destination['kind'], 'http'>): Error {
  if (kind === 'missing') return new Error('Browser navigation requires url.');
  if (kind === 'malformed') return new Error('Browser url must be an absolute http or https URL.');
  return new Error('Browser url must use http or https.');
}

function normalizeBrowserUrl(value: unknown): string {
  const destination = browserDestination(value);
  if (destination.kind !== 'http') throw browserDestinationError(destination.kind);
  return destination.target;
}

export { browserDestination, browserDestinationError, normalizeBrowserUrl };
