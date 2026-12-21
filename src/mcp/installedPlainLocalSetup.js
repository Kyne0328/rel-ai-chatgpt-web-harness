// Public CLI adapter only. No MCP request or renderer can supply setup
// authority, and no legacy re-execution follows an uncertain result.
import { spawnSync } from 'node:child_process';
import path from 'node:path';
import { defaultStateDir } from '../stateLayout.js';
import { openInstalledActionOwner } from '../nativeOrdinaryRead.js';

const failed = () => new Error('Installed local setup is unavailable.');
const identity = row => row && Object.keys(row).length === 2
  && typeof row.device === 'string' && /^[0-9]{1,20}$/u.test(row.device)
  && typeof row.inode === 'string' && /^[0-9]{1,20}$/u.test(row.inode);

export async function initializePlainLocalHttpSetup() {
  const defaultState = defaultStateDir();
  const config = process.env.REL_AI_MCP_CONFIG || path.join(defaultState,'config.json');
  const state = process.env.REL_AI_MCP_STATE_DIR || defaultState;
  if (!path.isAbsolute(config) || !path.isAbsolute(state)) throw failed();
  // No existing workspace grants participate in pristine setup. The owner
  // is still the exact package-pinned/hash-verified canonical executable.
  const binary = await openInstalledActionOwner({workspaces:{}}).catch(() => { throw failed(); });
  try {
    const result = spawnSync('/proc/' + process.pid + '/fd/' + binary.fd,
      ['--initialize-plain-local-stdio'],{
        env:{REL_AI_MCP_CONFIG:path.resolve(config),REL_AI_MCP_STATE_DIR:path.resolve(state)},
        stdio:['ignore','pipe','ignore'],encoding:'utf8',maxBuffer:4096
      });
    if (result.error || result.status !== 0 || result.signal || !result.stdout) throw failed();
    try {
      const receipt = JSON.parse(result.stdout);
      if (receipt?.ok !== true || Object.keys(receipt).length !== 2
        || Object.keys(receipt.files ?? {}).length !== 2
        || !identity(receipt.files.config) || !identity(receipt.files.credentials)) throw failed();
      return receipt;
    } catch {
      throw failed();
    }
  } finally {
    await binary.close();
  }
}
