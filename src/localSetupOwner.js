// The unselected HTTP CLI keeps its existing plain first-run owner. The
// selected Linux npm package replaces only this registration.
import { hasWorkWriterLifetimeSlot } from './workWriterLifetime.ts';

export function publishPlainLocalSetup(stateDir, prepareSetup) {
  if (hasWorkWriterLifetimeSlot(stateDir)) throw new Error('Native local setup already has saved state.');
  prepareSetup(undefined)();
}

export async function initializePlainLocalHttpSetup() {
  const { initializeLocalSetup } = await import('./localSetup.js');
  return initializeLocalSetup();
}
