// This finite projection is retained in unselected roles only.
export function bindHealthProjection({ VERSION, nativeHttpHealthAvailable, canAdmit, takeSlot,
  releaseSlot, assertLive, verifyPackagedHelper, runHelper, exactFields }) {
  const MAX_HEALTH_BODY = 20 * 1024;
  return async function projectNativeHttpHealth(bodyBytes, config, context) {
    const unavailable = () => Error('Native local health response unavailable.');
    if (!nativeHttpHealthAvailable(config, context) || !canAdmit()
      || !Buffer.isBuffer(bodyBytes) || bodyBytes.length === 0 || bodyBytes.length > MAX_HEALTH_BODY) throw unavailable();
    let helper, response;
    takeSlot();
    try {
      assertLive(context);
      helper = await verifyPackagedHelper(config);
      const control = { version: VERSION, mode: 'probeReceipt', bodyBytes: bodyBytes.length };
      response = await runHelper(helper, null, control, context.signal, Number(context.deadlineAtMs) || 0, bodyBytes);
      assertLive(context);
    } catch {
      throw unavailable();
    } finally {
      if (helper) await Promise.allSettled([helper.close()]);
      releaseSlot();
    }
    if (!exactFields(response, ['version', 'mode', 'receipt'])
      || response.version !== VERSION || response.mode !== 'probeReceipt'
      || !exactFields(response.receipt, ['responseBytes', 'title'])
      || response.receipt.responseBytes !== bodyBytes.length || typeof response.receipt.title !== 'string') throw unavailable();
    return response.receipt;
  };
}
