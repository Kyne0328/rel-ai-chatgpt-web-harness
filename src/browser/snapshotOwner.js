// Stock package owner. Selected Linux archives install the canonical owner
// instead. The embedded Browser driver can already supply its bounded text.
import { MAX_SNAPSHOT_CHARS, boundText, timeoutFor } from '../computer/webPolicy.ts';
import { normalizeBrowserSnapshotDetail } from './layoutSnapshot.js';

export async function browserSnapshot(workspace, _config, args, _context, acquire) {
  const detail = normalizeBrowserSnapshotDetail(args.detail);
  const lease = acquire();
  const {snapshotPrefix,...observed} = await lease.capture(timeoutFor(args.timeoutMs),detail,MAX_SNAPSHOT_CHARS + 1);
  const value = {ok:true,workspace:workspace.alias,action:'snapshot',...lease.identity(),...observed};
  if (typeof snapshotPrefix !== 'string') return value;
  const result = boundText(snapshotPrefix,MAX_SNAPSHOT_CHARS);
  return {...value,snapshot:result.text,truncated:result.truncated};
}
