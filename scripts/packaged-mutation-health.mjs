// Package-time only. Every selected product installs both private scopes and
// the exact measured Diagnostics WASM digest, never a user-selected mode.
export const MUTATION_HEALTH_OWNER = 'src/mutationHealthOwner.js';

const ROLES = new Map([
  ['linux-x64-npm','Linux npm'],
  ['linux-x64-deb','Linux Debian'],
  ['macos-native','native macOS']
]);

export function mutationHealthOwnerDeclaration(sha256, role = 'linux-x64-npm') {
  const label = ROLES.get(role);
  if (typeof sha256 !== 'string' || !/^[a-f0-9]{64}$/u.test(sha256) || !label) {
    throw new Error('Expected an exact Diagnostics SHA-256 and supported mutation health package role.');
  }
  return Buffer.from(`// Selected ${label}: the legacy mutation health classifier is absent.
import { projectIndependentMutationHealth as independent, projectServiceMutationHealth as service } from './bridge/diagnosticProjection.js';

const DIAGNOSTICS_SHA256 = '${sha256}';

export const projectIndependentMutationHealth = facts => independent(facts, DIAGNOSTICS_SHA256);
export const projectServiceMutationHealth = facts => service(facts, DIAGNOSTICS_SHA256);
`);
}
