// Shared window lifetime; the installed case talks only to the already
// authenticated foreground NSIS service. No application input is generated.
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { spawn } from 'node:child_process';
import { buildNativeOwnedForm, isInstalledFixtureBearer, verifyNativeInstalledComputer as runEffects } from './native-owned-all-effects.mjs';
import { createInterface } from 'node:readline';
import { setTimeout as delay } from 'node:timers/promises';
import sharp from 'sharp';
import { mcpBody, mcpHeaders, readMcpResponse } from '../helpers/http-mcp.mjs';

// The installed harness carries only these private fixture stage labels across
// PowerShell. No exception text, native output, requests or response data leave it.
const phases = new Set(['entry','admission','spawn','ready','identity','unapproved','approve',
  'screenshot','observe','wrong-window','wrong-title','revoke','revoked','cleanup',
  'effects-admission','effects-identity','effects-spawn','effects-ready','effects-state','effects-unapproved',
  'effects-approve_app','effects-observe','effects-screenshot','effects-wait_for_change','effects-wait_for_stable',
  'effects-activate','effects-move','effects-click','effects-double_click','effects-right_click','effects-drag',
  'effects-scroll','effects-editor-click','effects-type','effects-key','effects-hotkey','effects-refresh',
  'effects-set_value','effects-revoke_app','effects-revoked','effects-proof','effects-cleanup']);
// The exact synthetic Win32 BUTTON is exposed as Pane by this hosted stock
// PowerShell provider (job 159614103634: raw/adapter/manager/public/installed).
// This is an Observe-only fixture expectation, never an activation contract.
const HOSTED_OWNED_CHILD_ROLE = 'Pane';
// The compiled native fixture independently verifies the Win32 BUTTON class.
// Rust reports UIA Button (job 160274378405). Select by harness, not reply.
const NATIVE_OWNED_CHILD_ROLE = 'Button';
const roleFailures = ['absent','empty','non-string','prefixed-button','case-variant','padded',
  'button','pane','custom','window','text','known-other','unknown'];
// Native installed diagnostics only. Never copy error text or caller-controlled
// codes into a CI marker; the shared stock proof keeps its original vocabulary.
const nativeToolFailures = new Map([
  ['COMPUTER_HELPER_TIMEOUT','helper-timeout'],
  ['COMPUTER_HELPER_TERMINATION_UNCONFIRMED','helper-drain'],
  ['COMPUTER_APP_TARGET_AMBIGUOUS','target-ambiguous'],
  ['COMPUTER_INPUT_TARGET_UNVERIFIED','target-unverified'],
  ['COMPUTER_WAIT_FOR_STABLE_TIMEOUT','stable-timeout'],
  ['COMPUTER_WAIT_FOR_CHANGE_TIMEOUT','change-timeout'],
  ['COMPUTER_OBSERVE_TIMEOUT','observe-timeout'],
  ['COMPUTER_OBSERVE_UNAVAILABLE','observe-unavailable'],
  ['WINDOWS_COMPOSITOR_TIMEOUT','compositor-timeout'],
  ['WINDOWS_COMPOSITOR_UNAVAILABLE','compositor-unavailable'],
  ['APP_TARGET_STALE','stale'],
  ['NATIVE_DESKTOP_TURN_UNAVAILABLE','native-turn'],
  ['INVALID_TOOL_ARGUMENTS','invalid-arguments'],
  ['WORKSPACE_NOT_CONFIGURED','workspace-missing'],
  ['TASK_ID_REQUIRED','work-required'],
  ['ENOENT','file-missing'], ['EACCES','access-denied'], ['EPERM','access-denied']
]);
export function installedWindowToolCategory(body, nativeTargetsOnly = false) {
  const common = Object.entries({
    COMPUTER_CONTROL_DISABLED:'disabled', AUTHORIZATION_DENIED:'authorization',
    COMPUTER_APP_APPROVAL_REQUIRED:'approval', COMPUTER_APP_TARGET_STALE:'stale',
    COMPUTER_APP_CAPTURE_UNAVAILABLE:'capture-unavailable'
  }).find(([code]) => body?.errorCode === code)?.[1];
  if (common || !nativeTargetsOnly) return common || 'tool-error';
  if (body?.ok === true) return 'unexpected-success';
  if (body?.ok !== false) return 'reply-shape';
  if (body.errorCode) return nativeToolFailures.get(body.errorCode) || 'tool-error';
  return typeof body.error === 'string' && body.error.startsWith('Windows UI Automation helper exited (')
    ? 'helper-exit' : 'uncoded-error';
}
const categories = new Set([
  ...nativeToolFailures.values(), 'unexpected-success','uncoded-error','helper-exit','unexpected','guard','start','build','deadline','child-exit','ready-record','identity','request',
  'http-auth','http-status','rpc','reply-deadline','state','tool-error','disabled','authorization','approval','stale','capture-unavailable',
  'denial-payload','reply-shape','geometry','pixels','observation','descendant-missing','descendant-source','descendant-duplicate',
  ...roleFailures.map(role => 'descendant-role-' + role),
  'descendant-identity','descendant-display','descendant-bounds','ocr','cleanup']);
const nativeStages = new Set(['none','target','baseline','occluder','child-identity','child-bounds','publish','window-loop']);
const revocations = new Set(['not-run','verified','failed']);
const cleanupStates = new Set(['not-run','verified','timeout','receipt','windows','exit','failed']);

const STARTUP_STAGE_PREFIX = 'RELAI_OWNED_WINDOW_STARTUP_STAGE=';
const STARTUP_STAGE_LIMIT = 2048;
const startupStages = ['winforms-load','uia-load','capture-load','targets-load','target-form',
  'target-show','child-hwnd','self-uia','target-binding','occluder','target-paint',
  'child-bounds','ready-write','ready-rename','ready-published'];
const compiledStartupStages = ['compiled-entry','target-form','target-show','child-hwnd','occluder',
  'target-paint','child-bounds','ready-write','ready-rename','ready-published'];
const startupResults = new Set(['none','invalid',...startupStages,...compiledStartupStages]);

// A hung owned child may not reach its JSON cleanup receipt. Accept only a
// contiguous prefix of complete fixed-order stage lines from its own stderr.
function installedWindowStartupStage(bytes, expected) {
  if (bytes.length > STARTUP_STAGE_LIMIT) return 'invalid';
  const lines = bytes.toString('utf8').split('\n');
  lines.pop(); // A partial line is not evidence.
  let count = 0;
  for (const line of lines) {
    if (!line.startsWith(STARTUP_STAGE_PREFIX)) continue;
    if (line.slice(STARTUP_STAGE_PREFIX.length).replace(/\r$/, '') !== expected[count]) return 'invalid';
    count++;
  }
  return expected[count - 1] ?? 'none';
}

export function createOwnedWindowStartupTrace(compiled = false) {
  const log = Buffer.alloc(STARTUP_STAGE_LIMIT + 1);
  let length = 0;
  return {
    push(bytes) {
      if (length < log.length) length += bytes.copy(log,length);
    },
    latest() { return installedWindowStartupStage(log.subarray(0,length), compiled ? compiledStartupStages : startupStages); }
  };
}

class InstalledWindowProbeFailure extends Error {
  constructor(probe) {
    super('Installed Computer window fixture failed.');
    this.first = probe.first || {phase:probe.phase,category:probe.category};
    this.native = probe.native;
    this.startup = probe.startup;
    this.revoke = probe.revoke;
    this.cleanup = probe.cleanup;
  }
}

export function installedWindowFailureLine(error) {
  const installed = error instanceof InstalledWindowProbeFailure ? error : null;
  return 'owned-window-check-failed phase=' + (phases.has(installed?.first.phase) ? installed.first.phase : 'entry')
    + ' category=' + (categories.has(installed?.first.category) ? installed.first.category : 'unexpected')
    + ' native=' + (nativeStages.has(installed?.native) ? installed.native : 'none')
    + ' revoke=' + (revocations.has(installed?.revoke) ? installed.revoke : 'not-run')
    + ' cleanup=' + (cleanupStates.has(installed?.cleanup) ? installed.cleanup : 'not-run')
    + (startupResults.has(installed?.startup) ? ' startup=' + installed.startup : '');
}

function rememberFailure(probe, signal) {
  if (probe) probe.first ||= {phase:probe.phase,category:signal?.aborted ? 'deadline' : probe.category};
}

function hostedRustPortFixture() {
  const env = process.env;
  return process.platform === 'win32' && env.GITHUB_ACTIONS === 'true'
    && env.RUNNER_ENVIRONMENT === 'github-hosted' && env.GITHUB_REF === 'refs/heads/rust-port';
}

function requireInstalledFixture(scratch, {port, token, nativeTargetsOnly}) {
  const env = process.env;
  assert(hostedRustPortFixture() && env.REL_AI_RELEASE_INSTALL_TEST === '1'
    && env.REL_AI_INSTALLER_TEST_ISOLATED === '1' && env.REL_AI_ALLOW_PRODUCTION_INSTALLER_TEST === '1');
  const owner = JSON.parse(fs.readFileSync(path.join(scratch, '.relai-installer-test-owner.json'), 'utf8'));
  assert(/^[a-z0-9]{6,20}$/.test(owner.runId) && owner.testRoot === scratch
    && path.join(env.RUNNER_TEMP, 'relai-release-install-' + owner.runId) === scratch);
  assert(Number.isSafeInteger(port) && port > 0 && port <= 65535 && isInstalledFixtureBearer(token,env,nativeTargetsOnly));
}

function insideOwnedWindow(target, originX, originY) {
  return target.width > 0 && target.height > 0 && target.x >= originX && target.y >= originY
    && target.x + target.width <= originX + 320 && target.y + target.height <= originY + 180;
}

function boundedRoleKind(row) {
  if (!Object.hasOwn(row,'role') || row.role == null) return 'absent';
  const role = row.role;
  if (typeof role !== 'string') return 'non-string';
  if (!role.trim()) return 'empty';
  if (role !== role.trim()) return 'padded';
  if (role === 'Button') return 'button';
  if (role === 'ControlType.Button') return 'prefixed-button';
  if (role.toLowerCase() === 'button') return 'case-variant';
  if (['Custom','Pane','Window','Text'].includes(role)) return role.toLowerCase();
  if (['Group','Hyperlink','Image','Edit','CheckBox','RadioButton','SplitButton','MenuItem','ListItem'].includes(role)) return 'known-other';
  return 'unknown';
}

function matchingRoleKind(elements) {
  const kinds = new Set(elements.filter(item => item?.name === 'TARGETCHILD' && item?.source === 'uia').map(boundedRoleKind));
  return kinds.size === 0 ? 'no-row' : kinds.size === 1 ? [...kinds][0] : 'multiple';
}

export function installedDescendantFailure(elements, owned, nativeTargetsOnly = false) {
  const named = elements.filter(item => item.name === 'TARGETCHILD');
  if (!named.length) return 'descendant-missing';
  if (named.length !== 1) return 'descendant-duplicate';
  const child = named[0];
  if (child.source !== 'uia') return 'descendant-source';
  const expectedRole = nativeTargetsOnly === true ? NATIVE_OWNED_CHILD_ROLE : HOSTED_OWNED_CHILD_ROLE;
  if (child.role !== expectedRole) return 'descendant-role-' + boundedRoleKind(child);
  if (typeof child.targetId !== 'string' || !/^e[1-9][0-9]*$/.test(child.targetId)
    || elements.some(other => other !== child && other.targetId === child.targetId)) return 'descendant-identity';
  if (child.displayId !== owned.displayId) return 'descendant-display';
  const {originX,originY,childBounds: expected} = owned;
  // Win32 readiness publishes child HWND coordinates relative to the
  // independently held root. Compare the entire UIA rectangle, not merely
  // membership of one point in the host-sized rectangle.
  if (!expected || !insideOwnedWindow(expected,0,0) || !insideOwnedWindow(child,originX,originY)
    || (expected.width === 320 && expected.height === 180)
    || child.x !== originX + expected.x || child.y !== originY + expected.y
    || child.width !== expected.width || child.height !== expected.height
    || !Number.isSafeInteger(child.centerX) || !Number.isSafeInteger(child.centerY)
    || child.centerX < child.x || child.centerX >= child.x + child.width
    || child.centerY < child.y || child.centerY >= child.y + child.height) return 'descendant-bounds';
  return '';
}

export function assertNativeButtonDestroyed(windowId, cleanup) {
  assert.match(windowId,/^[1-9]\d*$/);
  assert.deepEqual(cleanup,{windowId,destroyed:true},'The exact native child must be independently destroyed.');
}

async function checkInstalledWindows({port, token, nativeTargetsOnly, workspace = 'installed-bootstrap-fixture'}, fixture, owned, signal, probe) {
  probe.phase = 'identity'; probe.category = 'identity';
  const app = fixture.spawnfile;
  assert.equal(owned.executablePath.toLowerCase(), app.toLowerCase());
  assert.equal(owned.title, 'RelAI synthetic target only');
  assert(owned.displayId && Number.isSafeInteger(owned.originX) && Number.isSafeInteger(owned.originY));
  assert(owned.childBounds && insideOwnedWindow(owned.childBounds,0,0)
    && [owned.childBounds.x,owned.childBounds.y,owned.childBounds.width,owned.childBounds.height].every(Number.isSafeInteger));
  for (const value of [owned.windowId, owned.occluderWindowId, owned.processStartedAt]) assert.match(value, /^[1-9]\d*$/);
  assert.notEqual(owned.windowId, owned.occluderWindowId);
  const target = {windowId: owned.windowId, windowTitle: owned.title};
  const assertLive = () => {
    signal.throwIfAborted();
    assert(fixture.exitCode === null && fixture.signalCode === null && !fixture.killed);
  };
  let id = 3200;
  async function call(phase, action, options = {}, expectedError = '') {
    probe.phase = phase; probe.category = 'child-exit';
    assertLive();
    probe.category = 'request';
    const name = 'relai_computer';
    const response = await fetch('http://127.0.0.1:' + port + '/mcp', {
      method:'POST', redirect:'error', signal,
      headers:mcpHeaders('tools/call', {token, name}),
      body:mcpBody(++id, 'tools/call', {name, arguments:{workspace, action, app, ...options}})
    });
    probe.category = response.status === 401 || response.status === 403 ? 'http-auth' : 'http-status';
    assert.equal(response.status, 200);
    probe.category = 'rpc';
    const reply = await readMcpResponse(response);
    probe.category = 'child-exit';
    assertLive();
    probe.category = 'rpc';
    assert(reply?.jsonrpc === '2.0' && reply.id === id && !Object.hasOwn(reply, 'error'));
    const {isError, structuredContent: body, content} = reply.result;
    probe.category = installedWindowToolCategory(body, nativeTargetsOnly === true);
    assert.equal(isError, Boolean(expectedError));
    assert.equal(body.ok, !expectedError);
    assert(!JSON.stringify(reply).includes('OTHERONLY'));
    if (expectedError) {
      assert.equal(body.errorCode, expectedError);
      probe.category = 'denial-payload';
      assert(content.every(item => item.type === 'text'));
      for (const key of ['image','capture','elements','window','observationId','semanticObservationId']) {
        assert(!Object.hasOwn(body,key));
      }
      assert(!/APPONLY|TARGETCHILD|iVBORw0KGgo/.test(JSON.stringify(reply)));
      return;
    }
    probe.category = 'reply-shape';
    assert.deepEqual([body.workspace,body.action,body.platform,body.app], [workspace,action,'win32',app.toLowerCase()]);
    const images = content.filter(item => item.type === 'image');
    assert.equal(images.length, action === 'screenshot' ? 1 : 0);
    if (action === 'observe' || action === 'screenshot') {
      probe.category = 'geometry';
      const {scope,coordinateSpace,displayId,originX,originY,windowWidth,windowHeight} = body.capture;
      assert.deepEqual([scope,coordinateSpace,displayId,originX,originY,windowWidth,windowHeight],
        ['app-window','window-local-pixels',owned.displayId,owned.originX,owned.originY,320,180]);
      probe.category = 'identity';
      for (const identity of [body.capture,body.capture.targetIdentity]) {
        assert.deepEqual([identity.windowId, identity.processId, identity.processStartedAt],
          [owned.windowId,fixture.pid,owned.processStartedAt]);
      }
      assert.equal(body.capture.targetIdentity.executablePath.toLowerCase(), app.toLowerCase());
      assert.equal(body.capture.targetIdentity.title, owned.title);
    }
    if (action === 'screenshot') {
      probe.category = 'pixels';
      assert(body.observationId && body.engine === body.capture.method);
      assert.deepEqual([images[0].mimeType,body.image.width,body.image.height], ['image/png',320,180]);
      assert(!Object.hasOwn(body.image,'data'));
      const png = Buffer.from(images[0].data,'base64');
      assert.equal(png.length,body.image.bytes);
      await assertOwnedPixels(png);
    }
    return body;
  }

  await call('unapproved','screenshot',target,'COMPUTER_APP_APPROVAL_REQUIRED');
  let failure;
  try {
    assert.equal((await call('approve','approve_app')).approved,true);
    await call('screenshot','screenshot',{...target,profile:'detail',forceImage:true});
    const observed = await call('observe','observe',{...target,perception:'hybrid',maxElements:120});
    probe.category = 'observation';
    assert(observed.semanticObservationId && observed.semanticAvailable && observed.ocrAvailable);
    assert.deepEqual([observed.window.processId,observed.window.title],[fixture.pid,owned.title]);
    probe.category = installedDescendantFailure(observed.elements,owned,nativeTargetsOnly);
    assert.equal(probe.category,'');
    probe.category = 'ocr';
    const marker = observed.elements.find(item => item.source === 'ocr' && /APPONLY/.test(item.name));
    assert(marker?.targetId && marker.displayId === owned.displayId);
    assert(insideOwnedWindow(marker,owned.originX,owned.originY));
    // Same process, different real HWND. Neither a matching executable nor
    // a matching title alone authorizes the occluding window's pixels.
    await call('wrong-window','observe',{...target,windowId:owned.occluderWindowId},'COMPUTER_APP_TARGET_STALE');
    await call('wrong-title','screenshot',{...target,windowTitle:'not-the-owned-fixture-title'},'COMPUTER_APP_TARGET_STALE');
  } catch (error) {
    failure = error;
    rememberFailure(probe,signal);
  } finally {
    try {
      assert.equal((await call('revoke','revoke_app')).approved,false);
      probe.revoke = 'verified';
    } catch (error) {
      probe.revoke = 'failed';
      failure ||= error;
    }
  }
  if (failure) throw failure;
  await call('revoked','observe',target,'COMPUTER_APP_APPROVAL_REQUIRED');
}

async function assertOwnedPixels(bytes) {
  const pixels = await sharp(bytes,{limitInputPixels:320*180}).removeAlpha().raw().toBuffer({resolveWithObject:true});
  assert.deepEqual([pixels.info.width,pixels.info.height,pixels.info.channels], [320,180,3]);
  const rgb = (x,y) => [...pixels.data.subarray((y*320+x)*3, (y*320+x)*3+3)];
  assert.deepEqual(rgb(160,90), [210,20,30]);
  assert.deepEqual(rgb(310,170), [25,40,220]);
  return {width:pixels.info.width,height:pixels.info.height,centerRgb:rgb(160,90),markerRgb:rgb(310,170)};
}

// Keep the second fixture's first failure separate from revoke/teardown.
// No response text, native exception, target or request value enters CI.
export async function verifyNativeInstalledComputer(installation) {
  const probe = {phase:'effects-admission',category:'guard',native:'none',revoke:'not-run',cleanup:'not-run',
    remember: () => rememberFailure(probe),
    toolFailure: body => installedWindowToolCategory(body, true)};
  try {
    requireInstalledFixture(installation.scratch,{...installation,nativeTargetsOnly:true});
    return await runEffects(installation,probe);
  } catch {
    throw new InstalledWindowProbeFailure(probe);
  }
}

export async function runOwnedDispatchAcceptance(root, scratch, installed) {
  if (!installed) return exerciseOwnedDispatch(root,scratch);
  const probe = {phase:'admission',category:'guard',native:'none',revoke:'not-run',cleanup:'not-run'};
  try {
    requireInstalledFixture(scratch,installed);
    probe.phase = 'spawn'; probe.category = 'start';
    return await exerciseOwnedDispatch(root,scratch,installed,probe);
  } catch {
    throw new InstalledWindowProbeFailure(probe);
  }
}

async function exerciseOwnedDispatch(root, scratch, installed, probe) {
  // Keep source imports outside the original fixture deadline. None of
  // these implementations may satisfy the installed public HTTP calls.
  const source = installed ? null : {
    runComputerAction: (await import('../../src/computerManager.js')).runComputerAction,
    createWindowsUiaAdapter: (await import('../../src/computer/windowsUiaAdapter.ts')).createWindowsUiaAdapter,
    resolveToolOperation: (await import('../../src/tools/actionCatalog.js')).resolveToolOperation,
    serializeConnectorResult: (await import('../../src/tools/connector.js')).serializeConnectorResult,
    toolResult: (await import('../../src/mcp/results.js')).toolResult
  };
  const nativeTargetsOnly = installed?.nativeTargetsOnly === true;
  let built;
  if (nativeTargetsOnly) {
    probe.category = 'build';
    built = buildNativeOwnedForm(root, scratch);
    probe.category = 'start';
  }
  const started = Date.now();
  const readyPath = path.join(scratch, 'dispatch-ready.json');
  const stopPath = path.join(scratch, 'dispatch-stop');
  const output = path.join(scratch, 'dispatch-owned-windows.json');
  const shell = installed ? path.join(process.env.SystemRoot,'System32','WindowsPowerShell','v1.0','powershell.exe') : 'powershell.exe';
  const env = installed ? Object.fromEntries(Object.entries(process.env).filter(([key]) =>
    /^(SystemRoot|Windir|Path|TEMP|TMP|APPDATA|LOCALAPPDATA|USERPROFILE|ProgramFiles|ProgramFiles\(x86\)|PSModulePath)$/i.test(key))) : process.env;
  const fixtureArgs = built ? ['--capture-targets', output, readyPath, stopPath]
    : ['-NoProfile', '-NonInteractive', '-Sta', '-File',
      path.join(root, 'test/fixtures/app-capture-probe.ps1'), '-OutputPath', output,
      '-DispatchReadyPath', readyPath, '-DispatchStopPath', stopPath];
  const fixture = spawn(built?.exe ?? shell, fixtureArgs, { cwd: root, env, windowsHide: true, stdio: ['ignore', 'pipe', 'pipe'] });
  let stdout = '', stderr = '';
  fixture.stdout.on('data', value => { stdout = (stdout + value).slice(-8000); });
  const startupTrace = nativeTargetsOnly ? createOwnedWindowStartupTrace(true) : null;
  fixture.stderr.on('data', value => {
    stderr = (stderr + value).slice(-8000);
    startupTrace?.push(value);
  });
  let childExit;
  const fixtureExit = new Promise(resolve => {
    fixture.once('exit', (code, signal) => resolve(childExit = { code, signal }));
    fixture.once('error', error => resolve(childExit = { error: error.message }));
  });
  const controller = new AbortController();
  const deadline = setTimeout(() => controller.abort(new Error('Owned dispatch acceptance deadline exceeded.')), 15_000);
  const receipt = installed ? { appOwnedHttp: true, osInput: false, ...(built ? { built } : {}) }
    : { publicActionResolver: true, manager: true, realHelperTransport: true, osInput: false, helpers: [] };
  let failure;
  try {
    if (probe) {probe.phase = 'ready'; probe.category = 'child-exit';}
    while (!fs.existsSync(readyPath)) {
      controller.signal.throwIfAborted();
      if (childExit || fixture.exitCode !== null || fixture.signalCode !== null) {
        if (probe && childExit?.error) probe.category = 'start';
        throw new Error('Owned window fixture exited before ready: ' + stderr);
      }
      await delay(20, undefined, { signal: controller.signal });
    }
    if (probe) probe.category = 'ready-record';
    const owned = JSON.parse(fs.readFileSync(readyPath, 'utf8').replace(/^\uFEFF/, ''));
    assert.equal(owned.processId, fixture.pid);
    assert.equal(owned.legacyBaseline, !nativeTargetsOnly, 'The fixture must use the selected preparation path');
    const {windowId,processId,app,title,occluderWindowId,childWindowId} = owned;
    assert.match(childWindowId,/^[1-9]\d*$/);
    assert(childWindowId !== windowId && childWindowId !== occluderWindowId);
    receipt.owned = {windowId,processId,app,title,occluderWindowId,childWindowId};
    if (installed) await checkInstalledWindows(installed, fixture, owned, controller.signal, probe);
    else await checkSourceWindows(owned, fixture, controller, receipt, source);
  } catch (error) {
    failure = error;
    rememberFailure(probe,controller.signal);
    if (startupTrace && probe?.first?.phase === 'ready') {
      // Last entry observed before the failure, not a claim that it caused it.
      probe.startup = startupTrace.latest();
    }
    if (!installed) receipt.error = error.stack || error.message;
  } finally {
    clearTimeout(deadline);
  }
  if (probe) {probe.phase = 'cleanup'; probe.category = 'cleanup'; probe.cleanup = 'failed';}
  try {
    fs.writeFileSync(stopPath, 'stop owned fixture');
    const exited = await Promise.race([fixtureExit, delay(2500).then(() => null)]);
    if (!exited) {
      if (probe) probe.cleanup = 'timeout';
      fixture.kill('SIGKILL'); await fixtureExit;
      throw new Error('Owned fixture did not close gracefully.');
    }
    receipt.fixtureExit = exited;
    if (probe) probe.cleanup = 'receipt';
    const native = fs.existsSync(output) ? JSON.parse(fs.readFileSync(output, 'utf8').replace(/^\uFEFF/, '')) : {};
    receipt.cleanup = native.cleanup || [];
    receipt.childCleanup = native.childCleanup;
    if (probe && nativeStages.has(native.failureStage)) probe.native = native.failureStage;
    receipt.durationMs = Date.now() - started;
    if (!installed) {
      receipt.stderr = stderr; receipt.stdout = stdout;
      fs.writeFileSync(path.join(scratch, 'dispatch-result.json'), JSON.stringify(receipt, null, 2));
      assert.ok(receipt.helpers.every(child => child.exitConfirmed), 'Every actual helper must confirm exit');
    }
    if (probe) probe.cleanup = 'windows';
    assert.equal(receipt.cleanup.length, 2);
    assert.ok(receipt.cleanup.every(item => item.destroyed), 'Both fixture HWNDs must be destroyed');
    assertNativeButtonDestroyed(receipt.owned.childWindowId,receipt.childCleanup);
    if (probe) probe.cleanup = 'exit';
    assert.deepEqual(receipt.fixtureExit, {code:0,signal:null});
    if (probe) probe.cleanup = 'windows';
    assert.deepEqual(receipt.cleanup.map(item => item.windowId).sort(), [receipt.owned.windowId,receipt.owned.occluderWindowId].sort());
    if (!installed) assert.ok(receipt.helpers.length > 0, 'Owned dispatch must start an actual helper');
    if (probe) probe.cleanup = 'verified';
  } catch (error) {
    if (fixture.pid && fixture.exitCode === null && fixture.signalCode === null) {
      try { fixture.kill('SIGKILL'); await fixtureExit; } catch {}
    }
    failure ||= error;
    rememberFailure(probe);
  }
  if (failure) throw failure;
  return receipt;
}

async function checkSourceWindows(owned, fixture, controller, receipt, source) {
  const { runComputerAction, createWindowsUiaAdapter, resolveToolOperation, serializeConnectorResult, toolResult } = source;
  const helpers = [];
  const roleTrace = {powerShellWire:'no-frame', adapter:'no-row', manager:'no-row', publicShape:'no-row'};
  const semantic = createWindowsUiaAdapter({ platform: 'win32', spawnProcess(...args) {
    const child = spawn(...args);
    helpers.push(child);
    // Read only the existing helper's bounded JSON frame for this fixture's
    // hybrid observation; never persist the line, role text, or body.
    const lines = createInterface({input:child.stdout,crlfDelay:Infinity});
    lines.on('line', line => {
      if (line.length > 256 * 1024) return;
      try {
        const message = JSON.parse(line);
        const result = message.ok === true ? message.result : undefined;
        const capture = result?.pixelProvenance;
        if (capture?.scope !== 'app-window' || capture.windowId !== owned.windowId
          || capture.processId !== fixture.pid || capture.processStartedAt !== owned.processStartedAt
          || !Array.isArray(result.elements)) return;
        roleTrace.powerShellWire = matchingRoleKind(result.elements);
      } catch {}
    });
    return child;
  } });
  const semanticAdapter = {...semantic, async observe(...args) {
    const result = await semantic.observe(...args);
    roleTrace.adapter = matchingRoleKind(result.elements || []);
    return result;
  }};
  const computer = { engine: 'actual-native-window-bridge',
    screenshotApp: (app, display, options) => semantic.screenshotApp(app, display, options) };
  const workspace = { alias: 'owned-native-fixture' };
  const config = { computerControl: { enabled: true } };
  const context = { computerAdapter: computer, semanticAdapter, signal: controller.signal,
    conversationId: 'owned-native-dispatch-' + fixture.pid, principal: 'owned-native-dispatch-' + fixture.pid };
  const dispatch = args => {
    const resolved = resolveToolOperation('relai_computer', { workspace: workspace.alias, ...args });
    return runComputerAction(workspace, config, resolved.operationArgs, context);
  };
  try {
    await dispatch({ action: 'approve_app', app: owned.app });
    const captureStarted = Date.now();
    const image = await dispatch({ action: 'screenshot', app: owned.app, windowId: owned.windowId, windowTitle: owned.title, profile: 'detail', forceImage: true });
    assert.equal(image.capture.windowId, owned.windowId);
    assert.equal(image.capture.processId, owned.processId);
    assert.equal(image.capture.targetIdentity.windowId, owned.windowId);
    assert.equal(image.engine, image.capture.method);
    const pixels = await assertOwnedPixels(Buffer.from(image.image.data, 'base64'));
    receipt.capture = {method:image.engine,durationMs:Date.now()-captureStarted,...pixels};
    await assert.rejects(() => dispatch({ action: 'screenshot', app: owned.app, windowId: owned.windowId, windowTitle: 'not-the-owned-fixture-title' }), error => error.code === 'COMPUTER_APP_TARGET_STALE');
    receipt.wrongTitleRejected = true;
    const aliasImage = await dispatch({ action: 'screenshot', app: 'Windows PowerShell', windowId: owned.windowId, profile: 'detail', forceImage: true });
    assert.equal(aliasImage.capture.processId, owned.processId);
    receipt.approvedCanonicalAlias = true;
    const args = { workspace:workspace.alias, action:'observe', app:owned.app, windowId:owned.windowId, perception:'hybrid', maxElements:120 };
    const observation = await dispatch(args);
    roleTrace.manager = matchingRoleKind(observation.elements || []);
    const value = serializeConnectorResult({publicName:'relai_computer',action:'observe',
      operationName:resolveToolOperation('relai_computer',args).operationName,value:observation,args});
    const wire = JSON.parse(JSON.stringify(toolResult(value,false)));
    roleTrace.publicShape = matchingRoleKind(wire.structuredContent.elements || []);
    receipt.roleTrace = roleTrace;
    if (hostedRustPortFixture()) {
      // This independently owned preflight exercises the same fixed role and
      // held-child rectangle through the actual OS helper before the ordinary
      // installed HTTP pass. It cannot satisfy or replace the installed call.
      assert.deepEqual(roleTrace,{powerShellWire:'pane',adapter:'pane',manager:'pane',publicShape:'pane'});
      assert.equal(installedDescendantFailure(wire.structuredContent.elements,owned),'');
    }
    assert.equal(observation.ocrAvailable, true, 'Native OCR must actually be available for this acceptance');
    const text = (observation.elements || []).filter(element => element.source === 'ocr').map(element => element.name).join(' ');
    assert.match(text, /APPONLY/);
    assert.doesNotMatch(text, /OTHERONLY/);
    assert.equal(observation.capture.windowId, owned.windowId);
    receipt.ocr = { text, method: observation.capture.method, processId: observation.capture.processId };
  } finally {
    try { await semantic.shutdown(); } finally {
      receipt.helpers = helpers.map(child => ({ pid: child.pid, exitCode: child.exitCode, signal: child.signalCode, exitConfirmed: child.exitCode !== null || child.signalCode !== null }));
    }
  }
}
