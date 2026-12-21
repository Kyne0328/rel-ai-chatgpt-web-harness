// @ts-check

/**
 * The native desktop owner uses this one-shot path for a first local setup.
 * It deliberately does not accept a path, token, port, host, tunnel id, or
 * API key from a caller. The trusted launcher supplies only the two existing
 * absolute state selections through the normal process environment.
 *
 * This is separate from saveLauncherConfig(): the Electron wizard is allowed
 * to update an existing configuration, while first-run native setup must
 * refuse to touch any existing credential or connector profile.
 */
import * as crypto from 'node:crypto';
import * as fs from 'node:fs';
import * as path from 'node:path';
import { getConfigPath, makeDefaultConfig } from './config.js';
import { defaultStateDir } from './stateLayout.js';
import { publishFreshWorkWriterCohort } from './stateDatabase.ts';
import { publishPlainLocalSetup } from './localSetupOwner.js';
import { claimLinuxLocalSetup } from './localSetupClaim.js';

const LOCAL_PORT = 3333;
const ENV_FILE = '.env';
const CONNECTION_PROFILE = 'connection.json';

/** @param {unknown} value */
function absolutePath(value) {
  const raw = String(value || '');
  if (!path.isAbsolute(raw)) throw new Error('Native local setup requires absolute state paths.');
  return path.resolve(raw);
}

/**
 * Check every existing path component without following a symlink. Missing
 * components are returned from the root down so callers can create them and
 * remember which directories belong to this transaction.
 *
 * @param {string} directory
 * @param {string[]} createdDirectories
 */
function ensurePrivateDirectory(directory, createdDirectories) {
  const target = absolutePath(directory);
  const missing = [];
  let current = target;
  while (true) {
    let stat;
    try {
      stat = fs.lstatSync(current);
    } catch (error) {
      if (error?.code !== 'ENOENT') throw error;
      missing.push(current);
      const parent = path.dirname(current);
      if (parent === current) throw new Error('Native local setup directory is unavailable.', { cause: error });
      current = parent;
      continue;
    }
    if (!stat.isDirectory() || stat.isSymbolicLink()) {
      throw new Error('Native local setup directory is not a private directory.');
    }
    // A pre-existing state directory must not be group/world writable before
    // the new credential file is created.
    if (current === target && (stat.mode & 0o077) !== 0) {
      throw new Error('Native local setup state directory is too broadly writable.');
    }
    const parent = path.dirname(current);
    if (parent === current) break;
    current = parent;
  }
  for (const component of missing.reverse()) {
    fs.mkdirSync(component, { mode: 0o700 });
    const stat = fs.lstatSync(component);
    if (!stat.isDirectory() || stat.isSymbolicLink()) {
      throw new Error('Native local setup directory changed during creation.');
    }
    // Do not rely on umask to make a credential parent private.
    fs.chmodSync(component, 0o700);
    createdDirectories.push(component);
  }
}

/** @param {string} target */
function targetExists(target) {
  try {
    fs.lstatSync(target);
    return true;
  } catch (error) {
    if (error?.code === 'ENOENT') return false;
    throw error;
  }
}

/**
 * Publish a file without replacing a concurrent file or symlink. A hard link
 * makes the completed bytes visible in one step; the temporary file is in the
 * same directory, so the operation cannot cross a filesystem boundary.
 *
 * @param {string} target
 * @param {string} contents
 */
function createExclusiveFile(target, contents) {
  const directory = path.dirname(target);
  const temporary = path.join(
    directory,
    `.relai-native-setup-${process.pid}-${crypto.randomBytes(12).toString('hex')}.tmp`
  );
  let fd;
  let published = false;
  let identity;
  try {
    fd = fs.openSync(temporary, fs.constants.O_WRONLY | fs.constants.O_CREAT | fs.constants.O_EXCL, 0o600);
    fs.writeFileSync(fd, contents, { encoding: 'utf8' });
    fs.fsyncSync(fd);
    identity = fileIdentity(fs.fstatSync(fd, { bigint: true }));
    fs.closeSync(fd);
    fd = undefined;
    fs.linkSync(temporary, target);
    published = true;
    fs.unlinkSync(temporary);
    syncDirectory(directory);
    if (!identity) throw new Error('Native local setup publication identity is unavailable.');
    return identity;
  } catch (error) {
    if (fd !== undefined) {
      try { fs.closeSync(fd); } catch {}
    }
    try { fs.unlinkSync(temporary); } catch {}
    if (published && identity) removeOwnedFile(target, identity);
    throw error;
  }
}

/** @param {string} directory */
function syncDirectory(directory) {
  const fd = fs.openSync(directory, fs.constants.O_RDONLY);
  try { fs.fsyncSync(fd); } finally { fs.closeSync(fd); }
}

/** @param {string} target @param {{ device: string, inode: string }} identity */
function removeOwnedFile(target, identity) {
  try {
    const current = fs.lstatSync(target);
    if (current.isSymbolicLink() || !current.isFile()) return;
    const currentIdentity = fileIdentity(fs.statSync(target, { bigint: true }));
    if (currentIdentity.device === identity.device && currentIdentity.inode === identity.inode) {
      fs.unlinkSync(target);
    }
  } catch (error) {
    if (error?.code !== 'ENOENT') throw error;
  }
}

/** @param {{ dev: bigint | number, ino: bigint | number }} stat */
function fileIdentity(stat) {
  return { device: String(stat.dev), inode: String(stat.ino) };
}

/** @param {string[]} createdFiles @param {Map<string, { device: string, inode: string }>} identities */
function rollbackFiles(createdFiles, identities) {
  for (const target of [...createdFiles].reverse()) {
    const identity = identities.get(target);
    if (identity) removeOwnedFile(target, identity);
  }
}

/** @param {string[]} createdDirectories */
function rollbackDirectories(createdDirectories) {
  for (const directory of [...createdDirectories].reverse()) {
    try { fs.rmdirSync(directory); } catch (error) {
      if (error?.code !== 'ENOENT' && error?.code !== 'ENOTEMPTY' && error?.code !== 'EEXIST') throw error;
    }
  }
}

/**
 * Create the same local-only bootstrap that the stock Electron launcher uses,
 * but only for a completely fresh state. The token is generated here with the
 * existing crypto primitive and is never returned, logged, or passed on an
 * argument list. The caller starts the existing HTTP owner after this returns.
 */
function initializeLocalSetup({freshWorkWriter=false} = {}) {
  const stateDir = absolutePath(process.env.REL_AI_MCP_STATE_DIR || defaultStateDir());
  const configPath = absolutePath(getConfigPath());
  const envPath = path.join(stateDir, ENV_FILE);
  const profilePath = path.join(stateDir, CONNECTION_PROFILE);
  const targets = [configPath, `${configPath}.bak`, envPath, `${envPath}.bak`, profilePath, `${profilePath}.bak`];

  const createdDirectories = [];
  const createdFiles = [];
  const identities = new Map();
  // Normal setup retains its original config-then-credentials ordering.
  // Selected setup first reserves its credential without replacing any file,
  // then publishes config *after* the selected database has been synced.
  function prepareSetup(epoch) {
    ensurePrivateDirectory(stateDir, createdDirectories);
    ensurePrivateDirectory(path.dirname(configPath), createdDirectories);
    // Recheck after directory creation. A concurrent setup must win or make
    // this attempt fail closed; it is never overwritten or merged.
    if (targets.some(targetExists)) throw new Error('Native local setup already has saved state.');

    const config = makeDefaultConfig();
    config.stateDir = stateDir;
    if(epoch)config.requiredWorkWriterEpoch=epoch;
    const token = crypto.randomBytes(32).toString('base64url');
    const env = [
      '# Rel.AI MCP local launch secrets.',
      '# Keep this file private. It is generated by the Rel.AI MCP desktop app.',
      `REL_AI_MCP_PORT=${LOCAL_PORT}`,
      `REL_AI_MCP_TOKEN=${JSON.stringify(token)}`,
      'REL_AI_MCP_LOCAL_ONLY=1',
      ''
    ].join('\n');

    const publish=(target,contents)=>{
      const identity=createExclusiveFile(target,contents);
      createdFiles.push(target);identities.set(target,identity);
    };
    const publishConfig=()=>publish(configPath,`${JSON.stringify(config,null,2)}\n`);
    const publishCredential=()=>publish(envPath,env);
    if(epoch){publishCredential();return publishConfig;}
    publishConfig();return publishCredential;
  }
  try {
    if (freshWorkWriter) {
      // Enroll only through the existing first-run command. A present state
      // directory (even empty), an external config or a concurrent setup is
      // not a fresh cohort and must never be adopted.
      if (process.platform !== 'linux' || configPath !== path.join(stateDir,'config.json')
        || targetExists(stateDir) || targets.some(targetExists)) throw new Error('Fresh Work writer setup requires a new state directory.');
      publishFreshWorkWriterCohort({stateDir}, prepareSetup);
    } else {
      ensurePrivateDirectory(stateDir, createdDirectories);
      ensurePrivateDirectory(path.dirname(configPath), createdDirectories);
      const claim = claimLinuxLocalSetup([stateDir, path.dirname(configPath)]);
      try {
        claim.verify();
        publishPlainLocalSetup(stateDir,prepareSetup);
        claim.verify();
      } finally { claim.release(); }
    }
    const configIdentity = identities.get(configPath);
    const credentialsIdentity = identities.get(envPath);
    if (!configIdentity || !credentialsIdentity) throw new Error('Native local setup receipt is incomplete.');
    return {
      ok: true,
      // This is a private, non-secret ownership receipt. The native owner
      // verifies these identities before and after it starts the listener so
      // it never rolls back a file another process replaced after setup.
      files: {
        config: configIdentity,
        credentials: credentialsIdentity
      }
    };
  } catch (error) {
    rollbackFiles(createdFiles, identities);
    rollbackDirectories(createdDirectories);
    throw error;
  }
}

export { initializeLocalSetup };
