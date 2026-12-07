// Builds only local locked source into private disposable output; never installs a target.
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import {
  buildReviewPresentationWasm, buildWorkHistoryWasm, MAX_WORK_HISTORY_WASM_BYTES,
  verifyReviewPresentationWasm, verifyWorkHistoryWasm, WORK_HISTORY_WASM_PATH, WORK_REVIEW_WASM_PATH
} from '../scripts/build-work-history-wasm.mjs';

const target = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-work-history-package-test-'));
try {
  const options = { outputRoot:target, toolchainBin:process.argv[2] };
  const receipt = buildWorkHistoryWasm(options);
  const file = path.join(target, WORK_HISTORY_WASM_PATH), bytes = fs.readFileSync(file);
  assert.deepEqual(receipt, { assetPath:WORK_HISTORY_WASM_PATH, abiVersion:1,
    sha256:createHash('sha256').update(bytes).digest('hex'), size:bytes.length });
  assert.deepEqual(verifyWorkHistoryWasm(bytes), receipt);
  assert.deepEqual(buildWorkHistoryWasm(options), receipt);
  assert.equal(fs.readdirSync(path.dirname(file)).length, 1);
  assert.throws(() => verifyWorkHistoryWasm(Buffer.alloc(MAX_WORK_HISTORY_WASM_BYTES + 1)), /module size/);
  const wrongExport = Buffer.from(bytes), index = wrongExport.indexOf('abi_version');
  assert(index > 0);
  wrongExport[index] = 0x58;
  assert.throws(() => verifyWorkHistoryWasm(wrongExport), /module exports/);
  // Do not overwrite an unrelated file under the reserved generated resource name.
  const sentinel = Buffer.from('synthetic human-owned text');
  fs.writeFileSync(file, sentinel);
  assert.throws(() => buildWorkHistoryWasm(options), /refusing to replace/);
  assert.deepEqual(fs.readFileSync(file), sentinel);
  const review = buildReviewPresentationWasm(options);
  const reviewFile = path.join(target, WORK_REVIEW_WASM_PATH), reviewBytes = fs.readFileSync(reviewFile);
  assert.deepEqual(review, { assetPath:WORK_REVIEW_WASM_PATH, abiVersion:1,
    sha256:createHash('sha256').update(reviewBytes).digest('hex'), size:reviewBytes.length });
  assert.deepEqual(verifyReviewPresentationWasm(reviewBytes), review);
  assert.deepEqual(buildReviewPresentationWasm(options), review);
  assert.deepEqual(fs.readdirSync(path.dirname(reviewFile)), ['project.wasm']);
  assert.throws(() => verifyReviewPresentationWasm(bytes), /module exports/);
  assert.throws(() => verifyWorkHistoryWasm(reviewBytes), /module exports/);
  fs.writeFileSync(reviewFile, sentinel);
  assert.throws(() => buildReviewPresentationWasm(options), /refusing to replace/);
  assert.deepEqual(fs.readFileSync(reviewFile), sentinel);
  console.log('Work History and Git Review: locked offline build, exact artifact identity, ABI and destination checks passed.');
} finally { fs.rmSync(target, { recursive:true }); }
