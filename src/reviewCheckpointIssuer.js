import * as crypto from 'node:crypto';
import * as fs from 'node:fs';
import * as path from 'node:path';
import { writeJsonAtomic } from './durableState.ts';
import { getStateDir } from './statePaths.js';

const REVIEW_SCHEMA_VERSION = 1;

function createReviewCheckpoint(workspace, config, review) {
  if (!review || review.ok !== true) throw new Error('Cannot checkpoint an unsuccessful review.');
  const directory = checkpointDirectory(workspace, config);
  fs.mkdirSync(directory, { recursive: true, mode: 0o700 });
  const createdAt = new Date().toISOString();
  const payload = clone(review);
  const payloadSha256 = digest(payload);
  let checkpointId;
  let target;
  do {
    checkpointId = `review_${crypto.randomBytes(24).toString('base64url')}`;
    target = path.join(directory, `${checkpointId}.json`);
  } while (fs.existsSync(target));
  const record = {
    schemaVersion: REVIEW_SCHEMA_VERSION,
    checkpointId,
    workspaceKey: workspaceKey(workspace),
    workspace: workspace.alias,
    createdAt,
    payloadSha256,
    payload
  };
  writeJsonAtomic(target, record, { mode: 0o600 });
  return { ...payload, checkpointId, payloadSha256, createdAt, replayed: false };
}

function checkpointDirectory(workspace, config) {
  return path.join(getStateDir(config), 'review-checkpoints', workspaceKey(workspace));
}

function workspaceKey(workspace) {
  let root = path.resolve(String(workspace?.path || ''));
  try { root = fs.realpathSync(root); } catch {}
  return keyForRoot(root);
}

function keyForRoot(root) {
  const normalized = process.platform === 'win32' ? root.toLowerCase() : root;
  return crypto.createHash('sha256').update(normalized).digest('hex').slice(0, 32);
}

function digest(value) {
  return crypto.createHash('sha256').update(JSON.stringify(value)).digest('hex');
}

function clone(value) {
  return JSON.parse(JSON.stringify(value));
}

export { REVIEW_SCHEMA_VERSION, checkpointDirectory, clone, createReviewCheckpoint, keyForRoot, workspaceKey };
