// Builds only local locked source into private disposable output; never installs a target.
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import {
  buildDiagnosticsPresentationWasm, buildExactReplaceWasm, buildReviewPresentationWasm, buildWorkHistoryWasm,
  DIAGNOSTICS_WASM_PATH, EXACT_REPLACE_WASM_PATH, MAX_WORK_HISTORY_WASM_BYTES,
  verifyDiagnosticsPresentationWasm, verifyExactReplaceWasm, verifyReviewPresentationWasm, verifyWorkHistoryWasm,
  WORK_HISTORY_WASM_PATH, WORK_REVIEW_WASM_PATH
} from '../scripts/build-work-history-wasm.mjs';

const target = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-work-history-package-test-'));
try {
  const options = { outputRoot:target, toolchainBin:process.argv[2] };
  const receipt = buildWorkHistoryWasm(options);
  const file = path.join(target, WORK_HISTORY_WASM_PATH), bytes = fs.readFileSync(file);
  assert.deepEqual(receipt, { assetPath:WORK_HISTORY_WASM_PATH, abiVersion:1,
    sha256:createHash('sha256').update(bytes).digest('hex'), size:bytes.length });
  assert.deepEqual(verifyWorkHistoryWasm(bytes), receipt);
  const execReceipt = new WebAssembly.Instance(new WebAssembly.Module(bytes)).exports.exec_receipt;
  for (const [exitCode, observed, expected] of [[0,1,17],[1,1,1],[0,5,5],[0,7,3],[NaN,8,8],[0,16,-1]]) {
    assert.equal(execReceipt(exitCode,observed),expected);
  }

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
  const diagnostics = buildDiagnosticsPresentationWasm(options);
  const diagnosticsFile = path.join(target, DIAGNOSTICS_WASM_PATH), diagnosticsBytes = fs.readFileSync(diagnosticsFile);
  assert.deepEqual(diagnostics, { assetPath:DIAGNOSTICS_WASM_PATH, abiVersion:1,
    sha256:createHash('sha256').update(diagnosticsBytes).digest('hex'), size:diagnosticsBytes.length });
  assert.deepEqual(verifyDiagnosticsPresentationWasm(diagnosticsBytes), diagnostics);
  assert.deepEqual(buildDiagnosticsPresentationWasm(options), diagnostics);
  assert.deepEqual(fs.readdirSync(path.dirname(diagnosticsFile)), ['project.wasm']);
  assert.throws(() => verifyDiagnosticsPresentationWasm(reviewBytes), /module exports/);
  assert.throws(() => verifyWorkHistoryWasm(diagnosticsBytes), /module exports/);
  fs.writeFileSync(diagnosticsFile, sentinel);
  assert.throws(() => buildDiagnosticsPresentationWasm(options), /refusing to replace/);
  assert.deepEqual(fs.readFileSync(diagnosticsFile), sentinel);
  const exactReplace = buildExactReplaceWasm(options);
  const exactReplaceFile = path.join(target, EXACT_REPLACE_WASM_PATH), exactReplaceBytes = fs.readFileSync(exactReplaceFile);
  assert.deepEqual(exactReplace, { assetPath:EXACT_REPLACE_WASM_PATH, abiVersion:1,
    sha256:createHash('sha256').update(exactReplaceBytes).digest('hex'), size:exactReplaceBytes.length });
  assert.deepEqual(verifyExactReplaceWasm(exactReplaceBytes), exactReplace);
  assert.deepEqual(buildExactReplaceWasm(options), exactReplace);
  assert.deepEqual(fs.readdirSync(path.dirname(exactReplaceFile)), ['project.wasm']);
  assert.throws(() => verifyExactReplaceWasm(diagnosticsBytes), /module exports/);
  assert.throws(() => verifyWorkHistoryWasm(exactReplaceBytes), /module exports/);
  fs.writeFileSync(exactReplaceFile, sentinel);
  assert.throws(() => buildExactReplaceWasm(options), /refusing to replace/);
  assert.deepEqual(fs.readFileSync(exactReplaceFile), sentinel);
  console.log('All four WASM modules passed locked offline build, artifact identity, ABI and destination checks.');
} finally { fs.rmSync(target, { recursive:true }); }
