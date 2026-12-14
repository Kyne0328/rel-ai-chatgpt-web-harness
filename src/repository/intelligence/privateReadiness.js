// Only private path/LSP diagnostics and the unselected stock Audit renderer use this helper.
export function privateDiagnosticReadiness({languages,commands,discoveryWarnings,validationCommands}) {
  const diagnosticCommands = commands
    .filter(([key, command]) => /(?:typecheck|lint|check|analy|vet|clippy|doctor)/i.test(`${key} ${command}`))
    .map(([key, command]) => ({ key, command }));
  return {
    languages: Object.fromEntries(languages),
    diagnosticCommands,
    ...(discoveryWarnings.length ? { discoveryWarnings } : {}),
    validationCommands,
    diagnosticsExecuted: false,
    next: diagnosticCommands.length ? 'Run relai_validate checks at the appropriate level to execute diagnostics.' : 'No dedicated language diagnostic command was detected.'
  };
}
