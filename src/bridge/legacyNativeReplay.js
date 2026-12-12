// Finite legacy adapter only. Selected Linux packages replace this body
// with an import-free refusal and remove the checksum adapter entirely.
export function bindReplayProjection({ VERSION, MAX_REPLAY_BYTES, nativeReplayAvailable, canAdmit,
  takeSlot, releaseSlot, assertLive, verifyPackagedHelper, runHelper, exactFields }) {
  const MAX_REPLAY_METADATA = 1024;
  return async function projectNativeReplay(record, config, context) {
    const unavailable = () => Error('Native review checkpoint replay unavailable.');
    const { payloadBytes, expectedSha256, requestedId, createdAt, workspaceKey, recordWorkspaceKey } = record;
    if (!nativeReplayAvailable(config, context) || !canAdmit()
      || !Buffer.isBuffer(payloadBytes) || payloadBytes.length < 2 || payloadBytes.length > MAX_REPLAY_BYTES
      || typeof expectedSha256 !== 'string' || !/^[a-f0-9]{64}$/.test(expectedSha256)
      || typeof requestedId !== 'string' || !/^review_[A-Za-z0-9_-]{24,160}$/.test(requestedId)
      || typeof createdAt !== 'string' || Buffer.byteLength(createdAt) > 64
      || typeof workspaceKey !== 'string' || !/^[a-f0-9]{32}$/.test(workspaceKey)
      || workspaceKey !== recordWorkspaceKey) throw unavailable();
    const metadata = Buffer.from(JSON.stringify({ expectedSha256, requestedId, createdAt, workspaceKey, recordWorkspaceKey }));
    if (metadata.length === 0 || metadata.length > MAX_REPLAY_METADATA) throw unavailable();
    let helper, response;
    takeSlot();
    try {
      assertLive(context);
      helper = await verifyPackagedHelper(config);
      const control = { version: VERSION, mode: 'replay', metadataBytes: metadata.length, payloadBytes: payloadBytes.length };
      response = await runHelper(helper, null, control, context.signal, Number(context.deadlineAtMs) || 0,
        Buffer.concat([metadata, payloadBytes]));
      assertLive(context);
    } catch {
      throw unavailable();
    } finally {
      if (helper) await Promise.allSettled([helper.close()]);
      releaseSlot();
    }
    if (response?.version !== VERSION || response.mode !== 'replay') throw unavailable();
    if (exactFields(response, ['version', 'mode', 'error']) && response.error === 'integrityMismatch') {
      throw Error(`Review checkpoint ${requestedId} failed its integrity check.`);
    }
    const projected = response.receipt;
    if (!exactFields(response, ['version', 'mode', 'receipt']) || !projected || typeof projected !== 'object'
      || Array.isArray(projected) || projected.checkpointId !== requestedId || projected.createdAt !== createdAt
      || projected.payloadSha256 !== expectedSha256 || projected.replayed !== true) throw unavailable();
    return projected;
  };
}
