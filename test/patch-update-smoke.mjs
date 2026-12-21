import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

import { relaiApplyPatch, normalizeOpenAIPatchFormat } from "../src/localRepoBridge.js";
import { prepareInstalledEditPatch } from "../src/bridge/patch.js";
import { installedEditPatchPhases } from '../src/mcp/installedEditPatch.js';
import { makeProcessEnvironment } from '../src/processEnvironment.js';
import { validateToolOutput } from '../src/tools/outputValidation.js';
import { GIT_EXECUTABLE } from './helpers/git-executable.mjs';

function git(args, options = {}) {
  return execFileSync(GIT_EXECUTABLE, args, options);
}

const temp = fs.mkdtempSync(path.join(os.tmpdir(), 'rel-ai-patch-smoke-'));
const workspacePath = path.join(temp, 'workspace');
const stateDir = path.join(temp, 'state');
fs.mkdirSync(workspacePath, { recursive: true });
fs.mkdirSync(stateDir, { recursive: true });

git(['init'], { cwd: workspacePath, stdio: 'ignore' });
git(['config', 'user.email', 'relai@example.test'], { cwd: workspacePath });
git(['config', 'user.name', 'RelAI Patch Smoke'], { cwd: workspacePath });
fs.writeFileSync(path.join(workspacePath, 'hello.txt'), 'Hello, world!\n');
fs.writeFileSync(path.join(workspacePath, '.npmrc'), 'registry=https://registry.npmjs.org/\nengine-strict=true\n');
git(['add', 'hello.txt', '.npmrc'], { cwd: workspacePath });
git(['commit', '-m', 'init'], { cwd: workspacePath, stdio: 'ignore' });

const config = { stateDir };
const workspace = { alias: 'smoke', path: workspacePath };

try {
  fs.writeFileSync(path.join(workspacePath, 'hello.txt'), 'Hello, updated world!\n');
  const diff = git(['diff', 'hello.txt'], { cwd: workspacePath }).toString('utf8');
  git(['checkout', '--', 'hello.txt'], { cwd: workspacePath });

  // Model what staged commit hands from prepare to perform: an already
  // admitted patch followed by different, equally long synthetic text.
  const changedText = diff.replace('updated world', 'altered world');
  assert.notEqual(changedText, diff);
  assert.equal(Buffer.byteLength(changedText), Buffer.byteLength(diff));
  const prepared = prepareInstalledEditPatch(workspace, config, { patch: diff }, diff);
  assert.equal(prepared.format, 'unified-diff');
  const fixture = path.join(workspacePath, 'hello.txt');
  const index = path.join(workspacePath, '.git', 'index');
  const before = [fs.readFileSync(fixture), fs.readFileSync(index), fs.readdirSync(stateDir).sort()];
  let permitCalls = 0;
  await assert.rejects(
    () => relaiApplyPatch(workspace, config, { patch: changedText, returnDiff: false }, {}, prepared, () => { permitCalls++; }),
    /prepared Edit patch changed before application/
  );
  // The private permit precedes both Git inspection and application.
  assert.equal(permitCalls, 0);
  assert.deepEqual([fs.readFileSync(fixture), fs.readFileSync(index), fs.readdirSync(stateDir).sort()], before);

  // Validate the real checked command summary from the prepared Edit dry run.
  // A successful Git admission does not count if the public DTO rejects its check.
  const dryArgs = { updateText: diff, dryRun: true, returnDiff: false };
  const missingNative = prepareInstalledEditPatch(workspace, config, dryArgs, diff);
  await assert.rejects(
    () => relaiApplyPatch(workspace, config, dryArgs, {}, missingNative, () => { permitCalls++; }),
    /Installed Edit worktree admission unavailable/
  );
  assert.equal(permitCalls, 0, 'the worktree permit alone cannot select legacy Git');
  assert.deepEqual([fs.readFileSync(fixture), fs.readFileSync(index), fs.readdirSync(stateDir).sort()], before);

  // Model the owned check capability against this inert worktree. Never
  // provide a mutating phase, or let the installed bridge pick the stock path.
  let checks = 0;
  const dryPhases = installedEditPatchPhases(workspacePath, () => { assert.equal(permitCalls, 1); },
    (action, input, receipt, targets, timeout, maxBuffer) => {
      assert.equal(action, 'edit-patch-check');
      assert.equal(targets, null);
      assert.equal(input, diff.replaceAll('\r\n', '\n'));
      assert.deepEqual(receipt, {
        inputBytes: Buffer.byteLength(input),
        inputSha256: createHash('sha256').update(input).digest('hex')
      });
      checks++;
      const stdout = git(['-c', 'core.hooksPath='+path.join(temp,'no-hooks'), '-c', 'core.fsmonitor=false',
        'apply', '--check', '--numstat', '-z', '--summary', '--recount', '-'], {
        cwd: workspacePath, input, encoding: 'utf8', timeout, maxBuffer,
        env: makeProcessEnvironment({ HOME:temp, USERPROFILE:temp, GIT_CONFIG_NOSYSTEM:'1' })
      });
      return { executed:true, exitCode:0, commandSucceeded:true, terminationConfirmed:true, stdout };
    });
  const dryPrepared = prepareInstalledEditPatch(workspace, config, dryArgs, diff);
  const dry = await relaiApplyPatch(workspace, config, dryArgs, {}, dryPrepared, () => { permitCalls++; }, dryPhases);
  assert.equal(permitCalls, 1);
  assert.equal(checks, 1);
  assert.equal(dry.operation, 'applyPatch:dryRun');
  assert.equal(dry.check.ok, true);
  assert.equal(dry.check.exitCode, 0);
  assert.deepEqual(dry.touchedPaths, ['hello.txt']);
  assert.deepEqual([fs.readFileSync(fixture), fs.readFileSync(index), fs.readdirSync(stateDir).sort()], before);
  const output = { ...dry, mutationEffect: 'none' };
  await validateToolOutput(config, 'relai_edit', dryArgs, output);
  for (const check of ['not a command summary', { ok: true },
    { ...dry.check, stdout: {} }, { ...dry.check, unexpected: true }]) {
    await assert.rejects(() => validateToolOutput(config, 'relai_edit', dryArgs, { ...output, check }),
      /Output validation error for relai_edit/);
  }
  const probe = { action: 'http', workspace: workspace.alias, route: '/health' };
  await validateToolOutput(config, 'relai_validate', probe, { ok: true, check: 'fixture-check-name' });
  await assert.rejects(() => validateToolOutput(config, 'relai_validate', probe, { ok: true, check: dry.check }),
    /Output validation error for relai_validate/);

  const applied = await relaiApplyPatch(workspace, { ...config, patch: { backup: false, requireCleanGit: true, maxUpdateBytes: 10 } }, { patch: diff, returnDiff: false });
  assert.equal(applied.ok, true);
  assert.match(fs.readFileSync(path.join(workspacePath, 'hello.txt'), 'utf8'), /updated world/);
  git(['checkout', '--', 'hello.txt'], { cwd: workspacePath });

  const credentialUnifiedDiff = `--- a/.npmrc
+++ b/.npmrc
@@ -1,2 +1 @@
-registry=https://registry.npmjs.org/
-engine-strict=true
+//registry.npmjs.org/:_authToken=top-secret
`;
  await assert.rejects(
    () => relaiApplyPatch(workspace, config, { patch: credentialUnifiedDiff, returnDiff: false }),
    (error) => error?.code === 'SENSITIVE_PATCH_REQUIRES_CONTENT_VALIDATION' && /proposed final content/.test(error.message)
  );
  assert.equal(
    fs.readFileSync(path.join(workspacePath, '.npmrc'), 'utf8'),
    'registry=https://registry.npmjs.org/\nengine-strict=true\n',
    'a refused unified diff must not alter the sensitive-classified file'
  );

  const timestampHeaderPatch = `--- /dev/null
+++ b/.env\t2024-01-01
@@ -0,0 +1 @@
+API_KEY=demo
`;
  await assert.rejects(
    () => relaiApplyPatch(workspace, config, { patch: timestampHeaderPatch, returnDiff: false }),
    (error) => error?.code === 'SENSITIVE_PATCH_REQUIRES_CONTENT_VALIDATION' && error.path === '.env'
  );
  assert.equal(fs.existsSync(path.join(workspacePath, '.env')), false, 'Git-canonical .env path must be rejected before apply');

  const sensitiveRenamePatch = `diff --git a/.npmrc b/public-config.txt
similarity index 100%
rename from .npmrc
rename to public-config.txt
`;
  await assert.rejects(
    () => relaiApplyPatch(workspace, config, { patch: sensitiveRenamePatch, returnDiff: false }),
    (error) => error?.code === 'SENSITIVE_PATCH_REQUIRES_CONTENT_VALIDATION' && error.path === '.npmrc'
  );
  assert.equal(fs.existsSync(path.join(workspacePath, '.npmrc')), true, 'sensitive rename source must remain unchanged');
  assert.equal(fs.existsSync(path.join(workspacePath, 'public-config.txt')), false, 'rejected rename must not create its destination');

  const credentialStructuredPatch = `*** Begin Patch
*** Update File: .npmrc
@@
-registry=https://registry.npmjs.org/
-engine-strict=true
+//registry.npmjs.org/:_authToken=top-secret
*** End Patch
`;
  const blockedStructured = await relaiApplyPatch(workspace, config, { patch: credentialStructuredPatch, returnDiff: false });
  assert.equal(blockedStructured.ok, false);
  assert.match(blockedStructured.error, /blocked sensitive path/);
  assert.equal(
    fs.readFileSync(path.join(workspacePath, '.npmrc'), 'utf8'),
    'registry=https://registry.npmjs.org/\nengine-strict=true\n',
    'a rejected structured patch must roll back the original public content'
  );

  const safeStructuredPatch = `*** Begin Patch
*** Update File: .npmrc
@@
 registry=https://registry.npmjs.org/
-engine-strict=true
+fund=false
*** End Patch
`;
  const safeStructured = await relaiApplyPatch(workspace, config, { patch: safeStructuredPatch, returnDiff: false });
  assert.equal(safeStructured.ok, true);
  assert.equal(fs.readFileSync(path.join(workspacePath, '.npmrc'), 'utf8'), 'registry=https://registry.npmjs.org/\nfund=false\n');

  await assert.rejects(
    () => relaiApplyPatch(workspace, config, { patch: '   ' }),
    /relai_edit requires non-empty updateText/
  );
  assert.equal(applied.ok, true, 'legacy patch tuning must not throttle or reject a valid edit after the hard cutover');

  const truncated = '*** Begin Patch\n*** Add File: clipped.txt\n+first line';
  const clipped = path.join(workspacePath, 'clipped.txt');
  assert.throws(() => normalizeOpenAIPatchFormat(truncated), /closing.*End Patch/);
  for (const dryRun of [true, false]) {
    await assert.rejects(() => relaiApplyPatch(workspace, config, { patch: truncated, dryRun, returnDiff: false }), /closing.*End Patch/);
    assert.equal(fs.existsSync(clipped), false, 'a truncated patch must not create a partial file');
  }
  const retry = await relaiApplyPatch(workspace, config, {
    patch: truncated + '\n+second line\n*** End Patch', returnDiff: false
  });
  assert.equal(retry.ok, true);
  assert.equal(fs.readFileSync(clipped, 'utf8'), 'first line\nsecond line\n');

  const openAiPatch = `*** Begin Patch
*** Update File: hello.txt
@@
-Hello, world!
+Hello from OpenAI patch!
*** End Patch
`;
  const structured = await relaiApplyPatch(workspace, config, { patch: openAiPatch, returnDiff: false });
  assert.equal(structured.ok, true);
  assert.equal(structured.sourceFormat, 'openai-patch');
  assert.match(fs.readFileSync(path.join(workspacePath, 'hello.txt'), 'utf8'), /OpenAI patch/);
  git(['checkout', '--', 'hello.txt'], { cwd: workspacePath });

  fs.writeFileSync(path.join(workspacePath, 'obsolete.txt'), 'remove me\n');
  git(['add', 'obsolete.txt'], { cwd: workspacePath });
  git(['commit', '-m', 'add obsolete'], { cwd: workspacePath, stdio: 'ignore' });
  const deletePatch = `*** Begin Patch
*** Delete File: obsolete.txt
*** End Patch
`;
  const deleted = await relaiApplyPatch(workspace, config, { patch: deletePatch, returnDiff: false });
  assert.equal(deleted.ok, true);
  assert.equal(fs.existsSync(path.join(workspacePath, 'obsolete.txt')), false);

  const repeatPath = path.join(workspacePath, 'repeated.js');
  const repeated = 'function first() {\n  return 1;\n}\nfunction second() {\n  return 1;\n}\n';
  const updateRepeated = body => relaiApplyPatch(workspace, config, {
    patch: `*** Begin Patch\n*** Update File: repeated.js\n${body}\n*** End Patch\n`, returnDiff: false
  });
  fs.writeFileSync(repeatPath, repeated);
  assert.equal((await updateRepeated('@@ function second() {\n-  return 1;\n+  return 2;')).ok, true);
  assert.equal(fs.readFileSync(repeatPath, 'utf8'), repeated.replace('function second() {\n  return 1;', 'function second() {\n  return 2;'));
  for (const body of [
    '@@\n-  return 1;\n+  return 2;',
    '@@ function missing() {\n-  return 1;\n+  return 2;',
    '@@\n+// ambiguous insertion'
  ]) {
    fs.writeFileSync(repeatPath, repeated);
    await assert.rejects(() => updateRepeated(body), /ambiguous|does not match/);
    assert.equal(fs.readFileSync(repeatPath, 'utf8'), repeated, 'rejected placement must not mutate any bytes');
  }
  fs.writeFileSync(repeatPath, 'repeat\nmiddle\nrepeat\n');
  assert.equal((await updateRepeated('@@\n-repeat\n+last\n*** End of File')).ok, true);
  assert.equal(fs.readFileSync(repeatPath, 'utf8'), 'repeat\nmiddle\nlast\n');
  assert.equal((await updateRepeated('@@\n+appended\n*** End of File')).ok, true);
  assert.equal(fs.readFileSync(repeatPath, 'utf8'), 'repeat\nmiddle\nlast\nappended\n');
  fs.writeFileSync(repeatPath, repeated);
  assert.equal((await updateRepeated('@@ function second() {\n+  // second body')).ok, true);
  assert.equal(fs.readFileSync(repeatPath, 'utf8'), repeated.replace('function second() {\n', 'function second() {\n  // second body\n'));
  fs.writeFileSync(repeatPath, 'class First {\n  value = 1;\n}\nclass Second {\n  value = 1;\n}\n');
  assert.equal((await updateRepeated('@@ class Second {\n-  value = 1;\n+  value = 2;')).ok, true);
  assert.equal(fs.readFileSync(repeatPath, 'utf8'), 'class First {\n  value = 1;\n}\nclass Second {\n  value = 2;\n}\n');
  fs.writeFileSync(repeatPath, 'section\nvalue\nsection\nvalue\n');
  await assert.rejects(() => updateRepeated('@@ section\n-value\n+new'), /anchor is ambiguous/);
  assert.equal(fs.readFileSync(repeatPath, 'utf8'), 'section\nvalue\nsection\nvalue\n');

  console.log('Patch update smoke test passed.');
} finally {
  fs.rmSync(temp, { recursive: true, force: true });
}
