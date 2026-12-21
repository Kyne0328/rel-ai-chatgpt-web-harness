// Public CLI adapter only. No MCP request or renderer can supply setup
// authority, and no legacy re-execution follows an uncertain result.
import { spawn } from 'node:child_process';
import path from 'node:path';
import { defaultStateDir } from '../stateLayout.js';
import { openInstalledActionOwner } from '../nativeOrdinaryRead.js';

const OUTPUT_LIMIT = 4096;
const OWNER_TIMEOUT_MS = 8_000;
const failed = () => new Error('Installed local setup is unavailable.');
const identity = row => row && Object.keys(row).length === 2
  && typeof row.device === 'string' && /^[0-9]{1,20}$/u.test(row.device)
  && typeof row.inode === 'string' && /^[0-9]{1,20}$/u.test(row.inode);

function runSetup(binary, config, state) {
  return new Promise((resolve, reject) => {
    const child = spawn(`/proc/${process.pid}/fd/${binary.fd}`, ['--initialize-plain-local-stdio'], {
      cwd:'/', shell:false,
      env:{REL_AI_MCP_CONFIG:config,REL_AI_MCP_STATE_DIR:state},
      stdio:['ignore','pipe','ignore']
    });
    let stopped = false, bytes = 0;
    const chunks = [];
    const stop = () => {
      if (stopped) return;
      stopped = true;
      chunks.length = 0;
      // A failure may follow publication. Kill once, drain, and wait for
      // the child to close; neither the adapter nor a fallback repairs state.
      try { child.kill('SIGKILL'); } catch { /* Still retain custody until close. */ }
    };
    const watchdog = setTimeout(stop, OWNER_TIMEOUT_MS);
    child.stdout.on('data', chunk => {
      if (stopped) return;
      bytes += chunk.length;
      if (bytes > OUTPUT_LIMIT) return stop();
      chunks.push(chunk);
    });
    child.stdout.on('error', stop);
    child.on('error', stop);
    child.once('close', (code, signal) => {
      clearTimeout(watchdog);
      if (stopped || code !== 0 || signal !== null || bytes === 0) return reject(failed());
      resolve(Buffer.concat(chunks,bytes));
    });
  });
}

export async function initializePlainLocalHttpSetup() {
  const defaultState = defaultStateDir();
  const config = process.env.REL_AI_MCP_CONFIG || path.join(defaultState,'config.json');
  const state = process.env.REL_AI_MCP_STATE_DIR || defaultState;
  if (!path.isAbsolute(config) || !path.isAbsolute(state)) throw failed();
  // No existing workspace grants participate in pristine setup. The owner
  // is still the exact package-pinned/hash-verified canonical executable.
  const binary = await openInstalledActionOwner({workspaces:{}}).catch(() => { throw failed(); });
  try {
    const output = await runSetup(binary,path.resolve(config),path.resolve(state)).catch(() => { throw failed(); });
    try {
      const text = new TextDecoder('utf-8',{fatal:true}).decode(output);
      if (!text.endsWith('\n') || text.indexOf('\n') !== text.length - 1) throw failed();
      const receipt = JSON.parse(text);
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
