// This public route is absent from both selected Linux roles. The dashboard,
// Work cleanup and shutdown retain their own direct lifecycle control.
export async function legacyProcessStop(config, args, context, stopManagedProcess) {
  const { canArchiveRecovery: _dashboardOnly, ...response } = await stopManagedProcess(config, args, context);
  return response;
}
