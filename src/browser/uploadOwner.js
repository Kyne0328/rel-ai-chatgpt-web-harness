// Stock/unselected roles only. Installed Linux archives replace this entire
// module with a direct registration of the canonical action, not a fallback.
import fs from 'node:fs';
import { resolveWorkspaceSourcePath } from '../workspaceSources.js';

export async function browserUpload(workspace,_config,args,_context,acquire) {
  const lease = acquire();
  const safe = resolveWorkspaceSourcePath(lease.workspace,args.path,{operation:'read',label:'Browser upload file'});
  const before = await fs.promises.stat(safe.absolutePath);
  if (!before.isFile()) throw new Error('Browser upload target is not a file: ' + safe.relativePath);
  const result = await lease.assign(safe.absolutePath,lease.timeoutMs);
  return {ok:true,workspace:workspace.alias,action:'upload',...lease.identity(),...result,
    path:safe.relativePath,bytes:before.size};
}
