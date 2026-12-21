// Stock role only. The selected Linux npm pack replaces this entire
// classifier with the sealed Rust projection, not a runtime fallback.
// Pending bits match the private recovery observation and Rust decoder.
const PENDING_INCOMPLETE = 1;
const PENDING_INVALID = 2;
const PENDING_LEGACY_UNBOUND = 4;

const pendingTermination = 'A previous mutating process may still be running. Project changes are blocked until its termination is confirmed and safe recovery is completed.';

function projectWorkspaceMutationHealth(observation) {
  const { kind, blockedAt, flags } = observation;
  switch (kind) {
    case 'clear':
      return null;
    case 'queueBlocked':
      return { blocked: true, code: 'WORKSPACE_MUTATION_BLOCKED', blockedAt,
        terminationCertainty: 'unknown', message: pendingTermination };
    case 'invalidCheckpoint':
      return recoverySummary('WORKSPACE_MUTATION_RECOVERY_STATE_INVALID', null,
        'Saved mutation recovery evidence is missing or changed; changes remain protected.');
    case 'pending':
      if (flags & PENDING_INCOMPLETE) {
        return recoverySummary('WORKSPACE_MUTATION_RECOVERY_INCOMPLETE', blockedAt,
          'Process recovery inventory is incomplete. Project changes are blocked until the outstanding state is reviewed.');
      }
      if (flags & PENDING_INVALID) {
        return recoverySummary('WORKSPACE_MUTATION_RECOVERY_STATE_INVALID', blockedAt,
          'Process recovery state is invalid or unreadable. Project changes are blocked until that state is reviewed.');
      }
      if (flags & PENDING_LEGACY_UNBOUND) {
        return recoverySummary('WORKSPACE_MUTATION_LEGACY_AUTHORITY_UNCERTAIN', blockedAt,
          'Existing recovery records do not identify a verified project folder. Project changes are blocked until that state is reviewed.');
      }
      return recoverySummary('WORKSPACE_MUTATION_TERMINATION_UNCERTAIN', blockedAt, pendingTermination);
    default:
      return recoverySummary('WORKSPACE_MUTATION_RECOVERY_UNAVAILABLE', null,
        'Process recovery state cannot be verified. Project changes require review before they can resume.');
  }
}

function recoverySummary(code, blockedAt, message) {
  return { blocked: true, code, blockedAt, terminationCertainty: 'unknown',
    recoveryRequired: true, source: 'persistent_recovery', message };
}

export { projectWorkspaceMutationHealth as projectIndependentMutationHealth,
  projectWorkspaceMutationHealth as projectServiceMutationHealth };
