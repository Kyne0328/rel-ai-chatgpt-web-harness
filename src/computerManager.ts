import { setTimeout as delay } from 'node:timers/promises';

import type { ComputerControlResultDto, ComputerControlStatusDto } from './contracts/computer.ts';
import {
  computerAppSlot,
  assertComputerAppApproved,
  assertComputerControlEnabled,
  assertComputerTierAllowed,
  computerControlSettings,
  listComputerApprovedApps,
  normalizeAppName,
  tierForComputerApp,
  warningForComputerApp,
  ComputerSessionLockedError,
  type ComputerControlConfig
} from './computer/computerPolicy.ts';
import {
  createMidsceneComputerAdapter,
  type ComputerAdapter,
  type ComputerAppImage,
  type ComputerPixelProvenance,
  type ComputerPoint,
  type ScrollDirection
} from './computer/midsceneAdapter.ts';
import {
  computerImageSha256,
  normalizeScreenshotProfile,
  prepareComputerObservation,
  type ScreenshotProfile
} from './computer/computerObservation.ts';
import {
  createWindowsUiaAdapter,
  type ComputerSemanticAdapter,
  type SemanticPerception,
  type SemanticTarget
} from './computer/windowsUiaAdapter.ts';
import { appCaptureUnavailable, appInputTargetUnverified, validateAppImage, validateAppPixelProvenance } from './computer/appCapture.ts';
import { isResolvedAppApproved, selectAppTarget, type AppTargetOptions, type AppWindowCandidate, type ResolvedAppTarget } from './computer/appTarget.ts';
import { computerApp, computerStatus, computerStop, renderComputerStatus } from './computer/statusOwner.js';
import { computerBatch } from './computer/batchOwner.js';
import { computerDisplays } from './computer/displaysOwner.js';
import { principalFingerprint } from './mcp/principal.ts';
import { hasNativeWindowsEffectOwner, invokeNativeWindowsEffect } from './desktop/nativeEffectChannel.ts';

const COMPUTER_ACTIONS = new Set([
  'status', 'displays', 'observe', 'activate', 'set_value', 'screenshot', 'wait_for_change', 'wait_for_stable', 'move', 'click', 'double_click', 'right_click',
  'drag', 'scroll', 'type', 'key', 'hotkey', 'batch', 'stop', 'approve_app', 'revoke_app'
] as const);
const MAX_BATCH_ACTIONS = 20;
const MODIFIER_ALIASES = Object.freeze({
  ctrl: 'control', control: 'control', shift: 'shift', alt: 'alt', option: 'alt',
  cmd: 'command', command: 'command', meta: 'command', win: 'command', super: 'command'
} as const);
const KEY_ALIASES = Object.freeze({
  return: 'enter', esc: 'escape', spacebar: 'space', del: 'delete',
  arrowup: 'up', arrowdown: 'down', arrowleft: 'left', arrowright: 'right'
} as const);
const DEFAULT_SCROLL_DISTANCE = 700;
const MAX_TYPE_TEXT_BYTES = 64 * 1024;
const DISPLAY_SIZE_CACHE_TTL_MS = 3000;
const OBSERVATION_TTL_MS = 30_000;
const MAX_OBSERVATIONS = 128;
const SEMANTIC_OBSERVATION_TTL_MS = 30_000;
const MAX_SEMANTIC_OBSERVATIONS = 64;
const DEFAULT_SEMANTIC_ELEMENTS = 120;
const DEFAULT_CHANGE_TIMEOUT_MS = 5_000;
const DEFAULT_CHANGE_POLL_MS = 125;
const DEFAULT_STABLE_MS = 350;
const defaultComputerAdapter = createMidsceneComputerAdapter();
const defaultSemanticAdapter = createWindowsUiaAdapter();
const displaySizeCache = new Map<string, { value: { width: number; height: number }; expiresAt: number }>();
const observations = new Map<string, ComputerObservationRecord>();
const lastObservationByScope = new Map<string, string>();
const semanticObservations = new Map<string, SemanticObservationRecord>();
const lastSemanticObservationByScope = new Map<string, string>();
let inputQueue: Promise<unknown> = Promise.resolve();

type ComputerAction = typeof COMPUTER_ACTIONS extends Set<infer T> ? T : never;

type ComputerWorkspace = Readonly<{ alias: string }>;
type ComputerArgs = Readonly<Record<string, unknown> & {
  action?: unknown;
  displayId?: unknown;
  windowTitle?: unknown;
  windowId?: unknown;
  app?: unknown;
  x?: unknown;
  y?: unknown;
  toX?: unknown;
  toY?: unknown;
  direction?: unknown;
  distance?: unknown;
  text?: unknown;
  value?: unknown;
  key?: unknown;
  keys?: unknown;
  actions?: unknown;
  observationId?: unknown;
  previousObservationId?: unknown;
  profile?: unknown;
  forceImage?: unknown;
  timeoutMs?: unknown;
  pollMs?: unknown;
  semanticObservationId?: unknown;
  targetId?: unknown;
  maxElements?: unknown;
  perception?: unknown;
  stableMs?: unknown;
}>;
type ComputerObservationRecord = Readonly<{
  id: string;
  sessionId: string;
  app: string;
  displayId?: string;
  sourceSha256: string;
  sourceWidth: number;
  originX: number;
  originY: number;
  capture: ComputerPixelProvenance;
  sourceHeight: number;
  imageWidth: number;
  imageHeight: number;
  profile: ScreenshotProfile;
  capturedAt: number;
}>;
type SemanticObservationRecord = Readonly<{
  id: string;
  sessionId: string;
  app: string;
  maxElements: number;
  perception: SemanticPerception;
  fingerprint: string;
  targets: readonly SemanticTarget[];
  appTarget?: ResolvedAppTarget;
  capturedAt: number;
}>;
type ComputerSessionLock = { holder: string; app: string | null; since: string; lastActive: number };
let computerSessionLock: ComputerSessionLock | null = null;
const COMPUTER_LOCK_TTL_MS = 5 * 60 * 1000;
type ComputerContext = Readonly<{
  computerAdapter?: ComputerAdapter;
  semanticAdapter?: ComputerSemanticAdapter;
  signal?: AbortSignal;
  conversationId?: unknown;
  transportSessionId?: unknown;
  taskId?: unknown;
  principal?: unknown;
}>;


// A logical stop closes only this conversation's already-admitted work. Native
// requests already sent keep their own caller signal: interrupting the shared
// Windows helper here could also terminate another conversation's read.
type ComputerRunControl = {
  signal: AbortSignal;
  nativeSignal: AbortSignal | undefined;
  workspaceAlias: string;
  checkNativeTurn: () => void;
};
type OwnedDisplays = (displayArgs: ComputerArgs, signal: AbortSignal, recheckBatch: () => void) => Promise<ComputerControlResultDto>;
const activeComputerSessions = new Map<string, { stop: AbortController; calls: number; authority: object }>();
const appTargetBindings = new Map<string, ResolvedAppTarget>();

// Stop and app membership changes serialize against the same session's
// input queue. An aborted or denied decision releases the barrier unchanged.
const sessionStops = new Map<string, Promise<void>>();

function observeStopSlot(sessionId: string, context: ComputerContext) {
  const lock = currentComputerLock();
  const active = activeComputerSessions.get(sessionId);
  const relation = !lock ? 'absent' : lock.holder === sessionId ? 'owned' : 'foreign';
  let used = false;
  function claim() {
    context.signal?.throwIfAborted?.();
    const current = activeComputerSessions.get(sessionId);
    if (used || computerControlSessionId(context) !== sessionId || currentComputerLock() !== lock
      || (current !== active && !(active && active.calls === 0 && !current))) {
      throw Object.assign(new Error('Computer control generation changed before Stop.'), {
        code:'NATIVE_COMPUTER_STOP_UNAVAILABLE', retryable:false
      });
    }
    used = true;
  }
  return Object.freeze({
    lock: relation, active: Boolean(active),
    deny() {
      claim();
      if (lock && lock.holder !== sessionId) throw new ComputerSessionLockedError(lock.holder);
      throw new Error('Inconsistent Computer lock denial.');
    },
    retire(release: boolean, cancel: boolean) {
      claim();
      if (relation === 'foreign' || release !== (relation === 'owned') || cancel !== Boolean(active)) {
        throw new Error('Inconsistent Computer session retirement.');
      }
      // One synchronous effect. Never cancel a native adapter shared with
      // another session, or await between comparing and retiring this slot.
      if (release && !releaseComputerLock(sessionId)) throw new Error('Computer lock expired before Stop.');
      if (cancel && active) {
        activeComputerSessions.delete(sessionId);
        active.stop.abort(new DOMException('Computer control stopped for this session.', 'AbortError'));
      }
      displaySizeCache.clear();
      clearSessionObservations(sessionId);
      for (const key of appTargetBindings.keys()) if (key.startsWith(`${sessionId}\u0000`)) appTargetBindings.delete(key);
    }
  });
}

async function nativeAppTarget(
  app: string, options: AppTargetOptions, control: ComputerRunControl
): Promise<ResolvedAppTarget> {
  // Metadata only. No app name, title, approval or effect arguments come back
  // from the public caller as authority. The existing selector applies the
  // exact same alias, title, display, ambiguity and bound-identity rules.
  control.checkNativeTurn();
  // Keep the existing five-second discovery budget even across IPC setup,
  // repeated challenges and retirement of the private turn.
  const signal = AbortSignal.any([control.signal, AbortSignal.timeout(5_000)]);
  const result = await invokeNativeWindowsEffect({
    workspace: control.workspaceAlias, action: 'app_targets', timeoutMs: 5_000,
    arguments: options.windowId ? { windowId: options.windowId } : {},
    ...(options.binding ? { target: nativeWindowIdentity(options.binding) } : {})
  }, { check: control.checkNativeTurn, signal });
  signal.throwIfAborted();
  control.checkNativeTurn();
  if (result.truncated !== false || !Array.isArray(result.candidates) || result.candidates.length > 256) {
    throw Object.assign(new Error('Application discovery is incomplete.'), { code: 'COMPUTER_APP_TARGET_AMBIGUOUS' });
  }
  return selectAppTarget(app, result.candidates as AppWindowCandidate[], options);
}

async function authorizeResolvedApp(
  semanticAdapter: ComputerSemanticAdapter, app: string, config: ComputerControlConfig | null | undefined,
  args: ComputerArgs, sessionId: string, action: string, control: ComputerRunControl
): Promise<ResolvedAppTarget | undefined> {
  const { signal } = control;
  signal.throwIfAborted();
  const native = hasNativeWindowsEffectOwner();
  if (!native && (typeof semanticAdapter.resolveAppTarget !== 'function' || !semanticAdapter.supported())) {
    assertComputerAppApproved(app, config, sessionId);
    assertComputerTierAllowed(app, action);
    return undefined;
  }
  const bindingKey = [sessionId, app, ...(native ? [control.workspaceAlias] : []),
    String(args.windowId || ''), String(args.windowTitle || '')].join('\u0000');
  const observed = args.observationId ? requireComputerObservation(args.observationId, sessionId, app).capture.targetIdentity : undefined;
  const semantic = args.semanticObservationId ? requireSemanticObservation(args.semanticObservationId, sessionId, app).appTarget : undefined;
  const options = {
    ...(appTargetBindings.has(bindingKey) ? { binding: appTargetBindings.get(bindingKey)! } : {}),
    ...(args.windowId ? { windowId: String(args.windowId) } : {}),
    ...(args.windowTitle ? { windowTitle: String(args.windowTitle) } : {}),
    ...(args.displayId ? { displayId: String(args.displayId) } : {}),
    approvedApps: listComputerApprovedApps(config, sessionId)
  };
  // Empty approval sets cannot possibly match any identity. Do not start
  // discovery in that case. With approvals, aliases and title selectors
  // still require the original identity-aware check, not a raw string test.
  if (native && options.approvedApps.length === 0) assertComputerAppApproved(app, config, sessionId);
  const target = observed || semantic || (native
    ? await nativeAppTarget(app, options, control)
    : await semanticAdapter.resolveAppTarget!(app, options, control.nativeSignal));
  signal.throwIfAborted();
  assertResolvedApproval(app, target, config, sessionId, action);
  appTargetBindings.set(bindingKey, target);
  if (appTargetBindings.size > MAX_OBSERVATIONS) appTargetBindings.delete(appTargetBindings.keys().next().value!);
  return target;
}

function assertResolvedApproval(
  app: string, target: ResolvedAppTarget, config: ComputerControlConfig | null | undefined,
  sessionId: string, action: string
): void {
  const approved = listComputerApprovedApps(config, sessionId);
  if (target.approvalBasis === 'title') {
    // Captions select an already approved identity; they never grant one.
    if (!isResolvedAppApproved(target, approved)) assertComputerAppApproved(target.canonicalApp, config, sessionId);
  } else if (!approved.includes(app) && !isResolvedAppApproved(target, approved)) {
    assertComputerAppApproved(app, config, sessionId);
  }
  assertComputerTierAllowed(app, action);
  for (const name of target.policyNames) assertComputerTierAllowed(name, action);
}

function resolvedAppTier(app: string, target?: ResolvedAppTarget): ReturnType<typeof tierForComputerApp> {
  const tiers = [app, ...(target?.policyNames || [])].map(tierForComputerApp);
  return tiers.includes('read') ? 'read' : tiers.includes('click') ? 'click' : 'full';
}

// Snapshot the lock before the adapter await, and approvals afterwards.
// This shared metadata operation cannot issue device or input commands.
async function observeComputerStatus(
  config: ComputerControlConfig | null | undefined,
  context: ComputerContext
) {
  const settings = computerControlSettings(config);
  if (settings.enabled) startSemanticWarmup(context);
  const adapter = resolveAdapter(context);
  const sessionId = computerControlSessionId(context);
  const current = currentComputerLock();
  const lock = current ? { holder: current.holder, since: current.since } : null;
  const facts = () => ({
    enabled: settings.enabled, engine: adapter.engine, lock,
    approvedApps: listComputerApprovedApps(config, sessionId)
  });
  try {
    const environment = await adapter.environment();
    return { ...facts(), environment };
  } catch (error) {
    return { ...facts(), failure: errorMessage(error) };
  }
}

async function readComputerStatus(
  config: ComputerControlConfig | null | undefined,
  context: ComputerContext = {}
): Promise<ComputerControlStatusDto> {
  return renderComputerStatus(() => observeComputerStatus(config, context));
}

async function runComputerAction(
  workspace: ComputerWorkspace,
  config: ComputerControlConfig | null | undefined,
  args: ComputerArgs = {},
  context: ComputerContext = {}
): Promise<ComputerControlResultDto> {
  context.signal?.throwIfAborted?.();
  const action = normalizeAction(args.action);
  if (action === 'status') {
    return computerStatus(workspace, config, { ...args, action }, context, () => observeComputerStatus(config, context));
  }
  assertComputerControlEnabled(config);
  // Installed Windows computer effects fail closed without their supervised Rust owner.
  if (process.platform === 'win32' && process.env.REL_AI_MCP_PARENT_CONTROL === '1'
      && !['displays', 'stop', 'approve_app', 'revoke_app', 'batch'].includes(action)
      && !hasNativeWindowsEffectOwner()) {
    throw Object.assign(new Error('NATIVE_DESKTOP_TURN_UNAVAILABLE'), {
      code: 'NATIVE_DESKTOP_TURN_UNAVAILABLE', retryable: false
    });
  }
  const sessionId = computerControlSessionId(context);
  while (sessionStops.has(sessionId)) {
    await sessionStops.get(sessionId);
    context.signal?.throwIfAborted?.();
  }
  if (action === 'stop' || action === 'approve_app' || action === 'revoke_app') {
    let release!: () => void;
    const pending = new Promise<void>(resolve => { release = resolve; });
    sessionStops.set(sessionId,pending);
    try {
      if (action === 'stop') {
        return await computerStop(workspace, config, { ...args, action }, context, () => observeStopSlot(sessionId,context));
      }
      const requestedApp = args.app;
      return await computerApp(workspace, config, { ...args, action, app: requestedApp }, context, () => {
        const slot = computerAppSlot(requestedApp, sessionId, config);
        return Object.freeze({
          ...slot,
          apply(change: 'add' | 'delete' | 'keep', evict: boolean) {
            context.signal?.throwIfAborted?.();
            assertComputerControlEnabled(config);
            if (computerControlSessionId(context) !== sessionId || sessionStops.get(sessionId) !== pending
                || evict !== (action === 'revoke_app') || (evict ? change === 'add' : change === 'delete')) {
              throw Object.assign(new Error('Computer approval scope changed.'), {
                code: 'NATIVE_COMPUTER_APP_UNAVAILABLE', retryable: false
              });
            }
            const apps = slot.apply(change);
            if (evict) {
              // A later re-grant cannot revive an in-flight native turn.
              const active = activeComputerSessions.get(sessionId);
              if (active) active.authority = {};
              const prefix = `${sessionId}\u0000${slot.app}\u0000`;
              for (const key of appTargetBindings.keys()) if (key.startsWith(prefix)) appTargetBindings.delete(key);
            }
            return apps;
          }
        });
      }, () => startSemanticWarmup(context));
    } finally {
      sessionStops.delete(sessionId);
      release();
    }
  }
  startSemanticWarmup(context);

  const adapter = resolveAdapter(context);
  const semanticAdapter = resolveSemanticAdapter(context);
  if (action === 'displays') {
    return computerDisplays(workspace,config,{...args,action},context,adapter);
  }
  const active = activeComputerSessions.get(sessionId) || { stop: new AbortController(), calls: 0, authority: {} };
  activeComputerSessions.set(sessionId, active);
  active.calls++;
  const { authority } = active;
  const workspaceAlias = workspace.alias;
  const signal = context.signal ? AbortSignal.any([context.signal, active.stop.signal]) : active.stop.signal;
  const control = {
    signal, nativeSignal: context.signal, workspaceAlias,
    checkNativeTurn() {
      // context.signal includes this call's request, Work and deadline signals.
      signal.throwIfAborted();
      assertComputerControlEnabled(config);
      if (activeComputerSessions.get(sessionId) !== active || active.authority !== authority
          || computerControlSessionId(context) !== sessionId || workspace.alias !== workspaceAlias) {
        throw Object.assign(new Error('Computer session changed.'), { code: 'NATIVE_DESKTOP_TURN_UNAVAILABLE' });
      }
    }
  };
  try {
    return await dispatchComputerOperation(adapter, semanticAdapter, workspace, config, action, args, sessionId, control, context,
      (displayArgs, signal, recheckBatch) => computerDisplays(workspace,config,{...displayArgs,action:'displays'},
        {...context,signal},adapter,recheckBatch));
  } finally {
    if (--active.calls === 0 && activeComputerSessions.get(sessionId) === active) activeComputerSessions.delete(sessionId);
  }
}

type NativeComputerOptions = Readonly<{
  member?: SemanticTarget;
  max?: number;
  displayId?: string;
  observation?: ComputerObservationRecord;
  previous?: string;
  timeoutMs?: number;
  pollMs?: number;
  stableMs?: number;
}>;

function nativeWindowIdentity(target: ResolvedAppTarget) {
  const identity = (value: Pick<ResolvedAppTarget, 'windowId' | 'processId' | 'processStartedAt' | 'executablePath' | 'packageFamily' | 'applicationId'>) => ({
    windowId: value.windowId,
    process: {
      processId: value.processId,
      processStartedAt: value.processStartedAt,
      executablePath: value.executablePath,
      packageFamily: value.packageFamily || '',
      applicationId: value.applicationId || ''
    }
  });
  return {
    ...identity(target),
    ...(target.content ? { content: identity({
      ...target.content, packageFamily: target.content.packageFamily, applicationId: target.content.applicationId
    } as ResolvedAppTarget) } : {})
  };
}

function requiresNativeInputLock(action: ComputerAction): boolean {
  return !['observe', 'screenshot'].includes(action);
}

/** Only the already authorized Computer owner may supply this held target.
 * Live Node admission and the OS-side Rust lease are both required.
 */
async function executeNativeComputerEffect(
  workspace: ComputerWorkspace,
  config: ComputerControlConfig | null | undefined,
  action: ComputerAction,
  app: string,
  target: ResolvedAppTarget | undefined,
  args: Record<string, unknown>,
  sessionId: string,
  control: ComputerRunControl,
  options: NativeComputerOptions = {}
): Promise<Record<string, unknown>> {
  if (!target) throw Object.assign(new Error('Native application target is unavailable.'), {
    code: 'COMPUTER_INPUT_TARGET_UNVERIFIED', retryable: false
  });
  const verify = () => {
    control.checkNativeTurn();
    assertResolvedApproval(app, target, config, sessionId, action);
    if (requiresNativeInputLock(action) && currentComputerLock()?.holder !== sessionId) {
      throw new Error('The authorized computer session lock has changed.');
    }
  };
  verify();
  return invokeNativeWindowsEffect({
    workspace: workspace.alias, action, arguments: args, app,
    target: nativeWindowIdentity(target), ...options
  }, { check: verify, signal: control.signal });
}

async function executeNativeVisualAction(
  workspace: ComputerWorkspace,
  semanticAdapter: ComputerSemanticAdapter,
  config: ComputerControlConfig | null | undefined,
  action: 'observe' | 'screenshot' | 'wait_for_change' | 'wait_for_stable',
  args: ComputerArgs,
  sessionId: string,
  control: ComputerRunControl
): Promise<ComputerControlResultDto> {
  const app = requiredComputerApp(args.app);
  const displayId = optionalDisplayId(args.displayId);
  const target = await authorizeResolvedApp(semanticAdapter, app, config, args, sessionId, action, control);
  const requestedAt = Date.now();
  const wait = action === 'wait_for_change' || action === 'wait_for_stable';
  const timeoutMs = wait
    ? boundedInteger(args.timeoutMs, 100, 30_000, DEFAULT_CHANGE_TIMEOUT_MS, 'timeoutMs') : 8_000;
  const pollMs = wait ? boundedInteger(args.pollMs, 50, 1_000, DEFAULT_CHANGE_POLL_MS, 'pollMs') : undefined;
  const stableMs = action === 'wait_for_stable'
    ? Math.min(timeoutMs, boundedInteger(args.stableMs, 100, 5_000, DEFAULT_STABLE_MS, 'stableMs'))
    : undefined;
  const max = action === 'observe'
    ? boundedInteger(args.maxElements, 1, 300, DEFAULT_SEMANTIC_ELEMENTS, 'maxElements') : undefined;
  const perception = action === 'observe' ? normalizeSemanticPerception(args.perception) : undefined;
  let previous: ComputerObservationRecord | undefined;
  if (wait) {
    acquireComputerLock(sessionId, app);
    const scope = observationScopeKey(sessionId, app, displayId);
    const previousId = optionalObservationId(args.previousObservationId);
    previous = previousId
      ? requireComputerObservation(previousId, sessionId, app, displayId)
      : observationById(lastObservationByScope.get(scope)) || undefined;
  }
  const native = await executeNativeComputerEffect(workspace, config, action, app, target,
    { action, ...(perception ? { perception } : {}) },
    sessionId, control, {
      ...(displayId ? { displayId } : {}),
      ...(max !== undefined ? { max } : {}),
      ...(wait ? { timeoutMs, pollMs:pollMs! } : {}),
      ...(stableMs !== undefined ? { stableMs } : {}),
      ...(action === 'wait_for_change' && previous ? { previous: previous.sourceSha256 } : {})
    });
  control.checkNativeTurn();
  const tier = resolvedAppTier(app, target);
  const admittedCapture = (capture: ComputerPixelProvenance): ComputerPixelProvenance => {
    if (!target || capture.windowId !== target.windowId || capture.processId !== target.processId
        || capture.processStartedAt !== target.processStartedAt) throw appInputTargetUnverified();
    return { ...capture, targetIdentity: target };
  };
  if (action === 'observe' && native.semanticAvailable === true
      && Array.isArray(native.elements) && native.elements.length > 0) {
    const elements = native.elements as SemanticTarget[];
    const capture = elements.some(element => element.source === 'ocr')
      ? admittedCapture(validateAppPixelProvenance(native.capture, app, displayId, requestedAt))
      : null;
    const remembered = rememberSemanticObservation(sessionId, app, max!, perception!, elements, target);
    return baseResult(workspace, action, {
      app, tier, perception: native.perception || perception, semanticAvailable:true,
      semanticObservationId: remembered.id, ...(capture ? { capture } : {}),
      changed: remembered.changed, count: elements.length,
      ...(native.ocrAvailable !== undefined ? { ocrAvailable:native.ocrAvailable } : {}),
      ...(native.ocrReason ? { ocrReason:native.ocrReason } : {}),
      ...(remembered.changed ? {
        window:native.window, elements, truncated:native.truncated === true
      } : {}),
      engine: String(native.engine || 'windows-uia')
    });
  }
  const image = validateAppImage(native.image, app, displayId, requestedAt);
  const ownedImage: ComputerAppImage = { ...image, provenance: admittedCapture(image.provenance) };
  const observation = await prepareObservationResult(
    ownedImage, sessionId, app, displayId, args.profile, args.forceImage === true,
    previous?.id && observationById(previous.id) ? previous.id : args.previousObservationId,
    control.signal
  );
  control.checkNativeTurn();
  if (wait) touchComputerLock(sessionId, control.signal);
  return baseResult(workspace, action, {
    ...(displayId ? { displayId } : {}), app, tier,
    ...(action === 'observe' ? {
      perception, semanticAvailable:false,
      semanticReason: 'Structured desktop controls were unavailable; returned a visual observation instead.',
      ...(native.ocrAvailable !== undefined ? { ocrAvailable:native.ocrAvailable } : {}),
      ...(native.ocrReason ? { ocrReason:native.ocrReason } : {})
    } : {}),
    ...(wait ? { durationMs: native.durationMs } : {}),
    ...(action === 'wait_for_stable' ? { stable:true, stableMs:native.stableMs } : {}),
    ...observation, engine:String(native.engine || observation.captureEngine || 'windows-graphics-capture')
  });
}

async function dispatchComputerOperation(
  adapter: ComputerAdapter, semanticAdapter: ComputerSemanticAdapter, workspace: ComputerWorkspace,
  config: ComputerControlConfig | null | undefined, action: ComputerAction, args: ComputerArgs,
  sessionId: string, control: ComputerRunControl, context: ComputerContext, displays: OwnedDisplays
): Promise<ComputerControlResultDto> {
  if (hasNativeWindowsEffectOwner() && (action === 'observe' || action === 'screenshot'
      || action === 'wait_for_change' || action === 'wait_for_stable')) {
    const operation = () => executeNativeVisualAction(workspace, semanticAdapter, config, action, args, sessionId, control);
    return action.startsWith('wait_for_')
      ? queueInput(operation, control.signal, sessionId) : operation();
  }
  if (action === 'observe') {
    return executeObserve(adapter, semanticAdapter, workspace, config, args, sessionId, control);
  }
  if (action === 'screenshot') {
    const displayId = optionalDisplayId(args.displayId);
    const app = requiredComputerApp(args.app);
    const appTarget = await authorizeResolvedApp(semanticAdapter, app, config, args, sessionId, 'screenshot', control);
    const observation = await captureComputerObservation(adapter, sessionId, app, displayId, args, appTarget, control);
    return baseResult(workspace, action, {
      ...(displayId ? { displayId } : {}),
      app,
      tier: resolvedAppTier(app, appTarget),
      ...observation,
      engine: String(observation.captureEngine || adapter.engine || '@midscene/computer')
    });
  }
  if (action === 'wait_for_change') {
    return queueInput(
      () => executeWaitForChange(adapter, semanticAdapter, workspace, config, args, sessionId, control),
      control.signal, sessionId
    );
  }
  if (action === 'wait_for_stable') {
    return queueInput(
      () => executeWaitForStable(adapter, semanticAdapter, workspace, config, args, sessionId, control),
      control.signal, sessionId
    );
  }
  if (action === 'batch') {
    const steps = normalizeBatchSteps(args.actions);
    return queueInput(
      () => executeBatchAction(adapter, semanticAdapter, workspace, config, steps, args, sessionId, control, context, displays),
      control.signal, sessionId
    );
  }
  return queueInput(() => executeInputAction(adapter, semanticAdapter, workspace, config, action, args, sessionId, control), control.signal, sessionId);
}

async function executeInputAction(
  adapter: ComputerAdapter,
  semanticAdapter: ComputerSemanticAdapter,
  workspace: ComputerWorkspace,
  config: ComputerControlConfig | null | undefined,
  action: ComputerAction,
  args: ComputerArgs,
  sessionId: string,
  control: ComputerRunControl
): Promise<ComputerControlResultDto> {
  const { signal } = control;
  const app = requiredComputerApp((args as Record<string, unknown>).app);
  const displayId = resolveInputDisplayId(sessionId, app, args.displayId, args.observationId);
  const nativePointer = hasNativeWindowsEffectOwner();
  const appTarget = await authorizeResolvedApp(semanticAdapter, app, config, args, sessionId, action, control);
  signal.throwIfAborted();
  acquireComputerLock(sessionId, app);

  if (action === 'activate') {
    const semanticObservationId = requiredIdentifier(args.semanticObservationId, 'activate requires semanticObservationId.');
    const targetId = requiredIdentifier(args.targetId, 'activate requires targetId.');
    const stored = requireSemanticObservation(semanticObservationId, sessionId, app);
    const original = stored.targets.find(target => target.targetId === targetId);
    if (!original) throw new Error(`Semantic target '${targetId}' is not part of observation '${semanticObservationId}'.`);
    signal?.throwIfAborted?.();
    if (hasNativeWindowsEffectOwner()) {
      const native = await executeNativeComputerEffect(workspace, config, action, app, appTarget,
        { action, semanticObservationId, targetId }, sessionId, control,
        { member:original, max:stored.maxElements });
      adapter.invalidateScreenshot?.(String(native.displayId || original.displayId));
      touchComputerLock(sessionId, signal);
      return baseResult(workspace, action, {
        executed:true, app, tier:resolvedAppTier(app, appTarget), semanticObservationId,
        targetId, ...(native.displayId ? { displayId:native.displayId } : {}),
        x:native.x, y:native.y, method:native.method
      });
    }
    let current: SemanticTarget | null = null;
    let semanticMethod = '';
    let handled = false;
    if (typeof semanticAdapter.activate === 'function') {
      const activation = await semanticAdapter.activate(app, original, stored.maxElements, stored.perception, control.nativeSignal, appTarget);
      if (!activation.available || !activation.target) {
        throw new Error(activation.reason || `Semantic target '${targetId}' is stale or unavailable; take a new relai_computer observe result and retry.`);
      }
      current = activation.target;
      semanticMethod = activation.method || '';
      handled = activation.handled === true;
    } else {
      const refreshed = await semanticAdapter.observe(app, stored.maxElements, stored.perception, control.nativeSignal, appTarget);
      if (!refreshed.available || !Array.isArray(refreshed.elements)) {
        throw new Error('Semantic target could not be revalidated; take a new relai_computer observe result and retry.');
      }
      current = revalidatedSemanticTarget(original, refreshed.elements);
    }
    if (!current || !current.enabled) {
      throw new Error(`Semantic target '${targetId}' is stale or unavailable; take a new relai_computer observe result and retry.`);
    }
    if (handled) {
      adapter.invalidateScreenshot?.(current.displayId);
      touchComputerLock(sessionId, signal);
      return baseResult(workspace, action, {
        executed: true,
        app,
        tier: resolvedAppTier(app, appTarget),
        semanticObservationId,
        targetId,
        displayId: current.displayId,
        x: current.centerX,
        y: current.centerY,
        method: semanticMethod || 'uia-native'
      });
    }
    const size = await cachedDisplaySize(adapter, current.displayId);
    const point = resolvePointInSize(
      current.displayId,
      current.centerX,
      current.centerY,
      'semantic target center',
      size
    );
    // Semantic identity does not prove ownership of a global pointer point.
    // Obtain fresh app-bound geometry and fail closed if final hit-testing fails.
    if (typeof adapter.assertAppInputTarget !== 'function') throw appInputTargetUnverified();
    const capture = await captureAppImage(adapter, app, current.displayId, appTarget, args, control);
    signal?.throwIfAborted?.();
    try {
      await adapter.assertAppInputTarget(app, {
        provenance: capture.provenance, width: capture.width, height: capture.height,
        points: [point], requiresFocus: false
      });
    } catch {
      signal?.throwIfAborted?.();
      throw appInputTargetUnverified();
    }
    signal?.throwIfAborted?.();
    await adapter.click(current.displayId, point);
    touchComputerLock(sessionId, signal);
    return baseResult(workspace, action, {
      executed: true,
      app,
      tier: resolvedAppTier(app, appTarget),
      semanticObservationId,
      targetId,
      displayId: current.displayId,
      x: point.x,
      y: point.y,
      method: semanticMethod || 'semantic-center-click'
    });
  }

  if (action === 'set_value') {
    const semanticObservationId = requiredIdentifier(args.semanticObservationId, 'set_value requires semanticObservationId.');
    const targetId = requiredIdentifier(args.targetId, 'set_value requires targetId.');
    const text = String(args.value ?? '');
    const textBytes = Buffer.byteLength(text, 'utf8');
    if (textBytes > MAX_TYPE_TEXT_BYTES) throw new Error(`set_value text exceeds the ${MAX_TYPE_TEXT_BYTES}-byte limit.`);
    const stored = requireSemanticObservation(semanticObservationId, sessionId, app);
    const original = stored.targets.find(target => target.targetId === targetId);
    if (!original) throw new Error(`Semantic target '${targetId}' is not part of observation '${semanticObservationId}'.`);
    if (hasNativeWindowsEffectOwner()) {
      signal?.throwIfAborted?.();
      const native = await executeNativeComputerEffect(workspace, config, action, app, appTarget,
        { action, semanticObservationId, targetId, value:text }, sessionId, control,
        { member:original, max:stored.maxElements });
      adapter.invalidateScreenshot?.(String(native.displayId || original.displayId));
      touchComputerLock(sessionId, signal);
      return baseResult(workspace, action, {
        executed:true, app, tier:resolvedAppTier(app, appTarget), semanticObservationId,
        targetId, displayId:native.displayId || original.displayId,
        x:native.x, y:native.y, textLength:native.textLength, method:native.method
      });
    }
    if (typeof semanticAdapter.setValue !== 'function') {
      throw new Error('Native semantic value setting is unavailable; use click/type for this application instead.');
    }
    signal?.throwIfAborted?.();
    const result = await semanticAdapter.setValue(app, original, text, stored.maxElements, control.nativeSignal, appTarget);
    if (!result.available || !result.target) {
      throw new Error(result.reason || `Semantic target '${targetId}' is stale or unavailable; take a new relai_computer observe result and retry.`);
    }
    if (!result.handled) {
      throw new Error(result.reason || 'Semantic target does not expose a writable native value pattern; use click/type instead.');
    }
    adapter.invalidateScreenshot?.(result.target.displayId);
    touchComputerLock(sessionId, signal);
    return baseResult(workspace, action, {
      executed: true,
      app,
      tier: resolvedAppTier(app, appTarget),
      semanticObservationId,
      targetId,
      displayId: result.target.displayId,
      x: result.target.centerX,
      y: result.target.centerY,
      textLength: text.length,
      method: result.method || 'uia-set-value'
    });
  }

  const appFields = {
    app,
    tier: resolvedAppTier(app, appTarget),
    ...(optionalObservationId(args.observationId) ? { observationId: optionalObservationId(args.observationId) } : {}),
    ...(warningForComputerApp(app) ? { warning: warningForComputerApp(app) } : {})
  };

  if (nativePointer && ['move', 'click', 'double_click', 'right_click', 'drag', 'scroll'].includes(action)) {
    // Do not start Midscene or PowerShell for a native pointer turn. Rust
    // rechecks the held window, display, capture and actual hit before input.
    // Its planner expects image pixels for an observation, not the already
    // mapped display coordinates returned to the caller.
    const observation = appFields.observationId
      ? requireComputerObservation(appFields.observationId, sessionId, app, displayId) : undefined;
    const point = (x: unknown, y: unknown, label: string) => observation
      ? resolvePointInSize(displayId, x, y, label, { width: observation.imageWidth, height: observation.imageHeight })
      : boundedPoint(x, y, label);
    const wheel = action === 'scroll' ? {
      direction: normalizeScrollDirection(args.direction),
      distance: boundedInteger(args.distance, 1, 100000, DEFAULT_SCROLL_DISTANCE, 'distance')
    } : undefined;
    if (wheel && (args.x === undefined) !== (args.y === undefined)) {
      throw new Error('scroll requires both x and y when either coordinate is provided.');
    }
    const from = wheel && args.x === undefined ? undefined : point(args.x, args.y, 'x/y');
    const to = action === 'drag' ? point(args.toX, args.toY, 'toX/toY') : undefined;
    if (observation && (!from || observation.capture.inputMappingReliable !== true || !observation.capture.targetIdentity)) {
      throw appInputTargetUnverified();
    }
    signal.throwIfAborted();
    const native = await executeNativeComputerEffect(workspace, config, action, app, appTarget, {
      action, ...(displayId ? { displayId } : {}), ...(observation ? { observationId: observation.id } : {}),
      ...from, ...(to ? { toX: to.x, toY: to.y } : {}), ...wheel
    }, sessionId, control, observation ? { observation } : {});
    if (native.executed !== true || (displayId && native.displayId !== displayId)
        || (from && (!Number.isSafeInteger(native.x) || !Number.isSafeInteger(native.y)))
        || (to && (!Number.isSafeInteger(native.toX) || !Number.isSafeInteger(native.toY)))) {
      throw Object.assign(new Error('Native pointer outcome could not be verified.'), {
        code: 'COMPUTER_INPUT_OUTCOME_UNKNOWN', retryable: false
      });
    }
    touchComputerLock(sessionId, signal);
    return baseResult(workspace, action, {
      ...(from ? { x: native.x, y: native.y } : {}), ...(to ? { toX: native.toX, toY: native.toY } : {}),
      ...wheel, ...(displayId ? { displayId } : {}), executed: true, ...appFields
    });
  }

  const inputPoint = (x: unknown, y: unknown, label: string) =>
    resolveDisplayPoint(adapter, displayId, x, y, label, sessionId, args.observationId, app);

  if (action === 'move' || action === 'click' || action === 'double_click' || action === 'right_click') {
    const point = await inputPoint(args.x, args.y, 'x/y');
    await assertObservationInputTarget(adapter, sessionId, app, displayId, args.observationId, [point], false, signal);
    signal.throwIfAborted();
    if (action === 'move') await adapter.move(displayId, point);
    else if (action === 'click') await adapter.click(displayId, point);
    else if (action === 'double_click') await adapter.doubleClick(displayId, point);
    else await adapter.rightClick(displayId, point);
    touchComputerLock(sessionId, signal);
    return baseResult(workspace, action, { ...point, ...(displayId ? { displayId } : {}), executed: true, ...appFields });
  }

  if (action === 'drag') {
    const from = await inputPoint(args.x, args.y, 'x/y');
    const to = await inputPoint(args.toX, args.toY, 'toX/toY');
    await assertObservationInputTarget(adapter, sessionId, app, displayId, args.observationId, [from, to], false, signal);
    signal.throwIfAborted();
    await adapter.drag(displayId, from, to);
    touchComputerLock(sessionId, signal);
    return baseResult(workspace, action, {
      x: from.x, y: from.y, toX: to.x, toY: to.y,
      ...(displayId ? { displayId } : {}), executed: true, ...appFields
    });
  }

  if (action === 'scroll') {
    const direction = normalizeScrollDirection(args.direction);
    const distance = boundedInteger(args.distance, 1, 100000, DEFAULT_SCROLL_DISTANCE, 'distance');
    let point: ComputerPoint | undefined;
    if (args.x !== undefined || args.y !== undefined) {
      if (args.x === undefined || args.y === undefined) throw new Error('scroll requires both x and y when either coordinate is provided.');
      point = await inputPoint(args.x, args.y, 'x/y');
    }
    await assertObservationInputTarget(adapter, sessionId, app, displayId, args.observationId, point ? [point] : [], false, signal);
    signal.throwIfAborted();
    await adapter.scroll(displayId, { direction, distance, ...(point ? { point } : {}) });
    touchComputerLock(sessionId, signal);
    return baseResult(workspace, action, {
      direction,
      distance,
      ...(point ? { x: point.x, y: point.y } : {}),
      ...(displayId ? { displayId } : {}),
      executed: true, ...appFields
    });
  }

  if (action === 'type') {
    const text = String(args.text ?? '');
    if (!text) throw new Error('type requires non-empty text.');
    const textBytes = Buffer.byteLength(text, 'utf8');
    if (textBytes > MAX_TYPE_TEXT_BYTES) throw new Error(`type text exceeds the ${MAX_TYPE_TEXT_BYTES}-byte limit.`);
    await assertObservationInputTarget(adapter, sessionId, app, displayId, args.observationId, [], true, signal);
    signal.throwIfAborted();
    if (hasNativeWindowsEffectOwner()) {
      await executeNativeComputerEffect(workspace, config, action, app, appTarget,
        { action, text }, sessionId, control);
    } else await adapter.typeText(text);
    touchComputerLock(sessionId, signal);
    return baseResult(workspace, action, { executed: true, textLength: text.length, ...appFields });
  }

  if (action === 'key') {
    const key = normalizeKey(args.key);
    await assertObservationInputTarget(adapter, sessionId, app, displayId, args.observationId, [], true, signal);
    signal.throwIfAborted();
    if (hasNativeWindowsEffectOwner()) {
      await executeNativeComputerEffect(workspace, config, action, app, appTarget,
        { action, key }, sessionId, control);
    } else await adapter.pressKey(key);
    touchComputerLock(sessionId, signal);
    return baseResult(workspace, action, { executed: true, key, ...appFields });
  }

  if (action === 'hotkey') {
    const chord = normalizeHotkey(args.keys);
    await assertObservationInputTarget(adapter, sessionId, app, displayId, args.observationId, [], true, signal);
    signal.throwIfAborted();
    if (hasNativeWindowsEffectOwner()) {
      await executeNativeComputerEffect(workspace, config, action, app, appTarget,
        { action, keys:chord.keys }, sessionId, control);
    } else await adapter.pressKey(chord.keyName);
    touchComputerLock(sessionId, signal);
    return baseResult(workspace, action, { executed: true, key: chord.key, keys: chord.keys, ...appFields });
  }

  throw new Error(`Unsupported computer input action: ${action}.`);
}

async function executeBatchAction(
  adapter: ComputerAdapter,
  semanticAdapter: ComputerSemanticAdapter,
  workspace: ComputerWorkspace,
  config: ComputerControlConfig | null | undefined,
  steps: ComputerArgs[],
  parentArgs: ComputerArgs,
  sessionId: string,
  control: ComputerRunControl,
  context: ComputerContext,
  displays: OwnedDisplays
): Promise<ComputerControlResultDto> {
  const { signal } = control;
  const parentApp = requiredComputerApp((parentArgs as Record<string, unknown>).app);
  const parentTarget = await authorizeResolvedApp(semanticAdapter, parentApp, config, parentArgs, sessionId, 'batch', control);
  signal.throwIfAborted();
  // The queue and the session hold only the approved parent and the
  // existing single-action capabilities. The selected coordinator owns
  // order, inheritance, membership, stop-on-failure and public Batch shape.
  const recheckReceipt = () => {
    assertComputerControlEnabled(config);
    assertComputerAppApproved(parentApp,config,sessionId);
    assertComputerTierAllowed(parentApp,'batch');
    if (currentComputerLock()?.holder !== sessionId) throw new Error('Computer batch no longer owns its session lock.');
  };
  const recheck = () => {
    signal.throwIfAborted();
    recheckReceipt();
  };
  const touch = () => touchComputerLock(sessionId, signal);
  return computerBatch(workspace, config, parentArgs, context, {
    app: parentApp, tier: resolvedAppTier(parentApp, parentTarget), steps,
    signal, begin: () => acquireComputerLock(sessionId, parentApp), touch, recheck, recheckReceipt,
    normalize: normalizeAction,
    async run(stepAction: ComputerAction, stepArgs: ComputerArgs) {
      // A child cannot substitute a different raw request or recursively
      // acquire the input queue. Each selected step uses its normal owner.
      if (stepAction !== normalizeAction(stepArgs.action)) throw new Error('Computer batch step changed.');
      let result;
      if (hasNativeWindowsEffectOwner() && (stepAction === 'observe' || stepAction === 'screenshot'
          || stepAction === 'wait_for_change' || stepAction === 'wait_for_stable')) {
        result = await executeNativeVisualAction(workspace, semanticAdapter, config,
          stepAction, stepArgs, sessionId, control);
      } else if (stepAction === 'observe') {
        result = await executeObserve(adapter, semanticAdapter, workspace, config, stepArgs, sessionId, control);
      } else if (stepAction === 'screenshot' || stepAction === 'displays' || stepAction === 'wait_for_change' || stepAction === 'wait_for_stable') {
        const displayId = optionalDisplayId(stepArgs.displayId);
        if (stepAction === 'displays') {
          result = await displays(stepArgs,signal,recheck);
        } else if (stepAction === 'wait_for_change') {
          result = await executeWaitForChange(adapter, semanticAdapter, workspace, config, stepArgs, sessionId, control);
        } else if (stepAction === 'wait_for_stable') {
          result = await executeWaitForStable(adapter, semanticAdapter, workspace, config, stepArgs, sessionId, control);
        } else {
          const stepApp = requiredComputerApp(stepArgs.app);
          const stepTarget = await authorizeResolvedApp(semanticAdapter, stepApp, config, stepArgs, sessionId, stepAction, control);
          const observation = await captureComputerObservation(adapter, sessionId, stepApp, displayId, stepArgs, stepTarget, control);
          result = baseResult(workspace, stepAction, {
            ...(displayId ? { displayId } : {}),
            app: stepApp,
            tier: resolvedAppTier(stepApp, stepTarget),
            ...observation,
            engine: String(observation.captureEngine || adapter.engine || '@midscene/computer')
          });
        }
      } else {
        return executeInputAction(adapter, semanticAdapter, workspace, config, stepAction, stepArgs, sessionId, control);
      }
      touch();
      return result;
    }
  });
}

async function executeObserve(
  adapter: ComputerAdapter,
  semanticAdapter: ComputerSemanticAdapter,
  workspace: ComputerWorkspace,
  config: ComputerControlConfig | null | undefined,
  args: ComputerArgs,
  sessionId: string,
  control: ComputerRunControl
): Promise<ComputerControlResultDto> {
  const { signal } = control;
  const app = requiredComputerApp(args.app);
  const appTarget = await authorizeResolvedApp(semanticAdapter, app, config, args, sessionId, 'observe', control);
  const maxElements = boundedInteger(args.maxElements, 1, 300, DEFAULT_SEMANTIC_ELEMENTS, 'maxElements');
  const perception = normalizeSemanticPerception(args.perception);
  try {
    signal.throwIfAborted();
    const semantic = await semanticAdapter.observe(app, maxElements, perception, control.nativeSignal, appTarget);
    signal?.throwIfAborted?.();
    if (semantic.available === true && Array.isArray(semantic.elements) && semantic.elements.length > 0) {
      const capture = semantic.elements.some(target => target.source === 'ocr')
        ? validateAppPixelProvenance(semantic.pixelProvenance, app, semantic.window?.displayId)
        : null;
      const remembered = rememberSemanticObservation(sessionId, app, maxElements, perception, semantic.elements, appTarget);
      return baseResult(workspace, 'observe', {
        app,
        tier: resolvedAppTier(app, appTarget),
        perception: semantic.perception || perception,
        semanticAvailable: true,
        semanticObservationId: remembered.id,
        ...(capture ? { capture } : {}),
        changed: remembered.changed,
        count: semantic.elements.length,
        ...(semantic.ocrAvailable !== undefined ? { ocrAvailable: semantic.ocrAvailable } : {}),
        ...(semantic.ocrReason ? { ocrReason: semantic.ocrReason } : {}),
        ...(remembered.changed ? {
          window: semantic.window,
          elements: semantic.elements,
          truncated: semantic.truncated === true
        } : {}),
        engine: semanticAdapter.engine
      });
    }
    const displayId = optionalDisplayId(args.displayId);
    const fallback = await captureComputerObservation(adapter, sessionId, app, displayId, args, appTarget, control);
    return baseResult(workspace, 'observe', {
      ...(displayId ? { displayId } : {}),
      app,
      tier: resolvedAppTier(app, appTarget),
      perception,
      semanticAvailable: false,
      semanticReason: semantic.reason || 'Structured desktop controls were unavailable; returned a visual observation instead.',
      ...(semantic.ocrAvailable !== undefined ? { ocrAvailable: semantic.ocrAvailable } : {}),
      ...(semantic.ocrReason ? { ocrReason: semantic.ocrReason } : {}),
      ...fallback,
      engine: String(fallback.captureEngine || adapter.engine || '@midscene/computer')
    });
  } catch (error) {
    signal?.throwIfAborted?.();
    if ((error as { code?: string })?.code === 'COMPUTER_APP_CAPTURE_UNAVAILABLE') throw error;
    const displayId = optionalDisplayId(args.displayId);
    const fallback = await captureComputerObservation(adapter, sessionId, app, displayId, args, appTarget, control);
    return baseResult(workspace, 'observe', {
      ...(displayId ? { displayId } : {}),
      app,
      tier: resolvedAppTier(app, appTarget),
      perception,
      semanticAvailable: false,
      semanticReason: `Structured desktop observation failed; returned a visual observation instead: ${errorMessage(error)}`,
      ...fallback,
      engine: String(fallback.captureEngine || adapter.engine || '@midscene/computer')
    });
  }
}

function normalizeBatchSteps(value: unknown): ComputerArgs[] {
  if (!Array.isArray(value) || value.length === 0) throw new Error('batch requires a non-empty actions array.');
  if (value.length > MAX_BATCH_ACTIONS) throw new Error(`batch supports at most ${MAX_BATCH_ACTIONS} actions per call.`);
  return value.map((entry, index) => {
    if (!entry || typeof entry !== 'object' || Array.isArray(entry)) {
      throw new Error(`batch actions[${index}] must be an object with an action field.`);
    }
    const step = entry as Record<string, unknown>;
    normalizeAction(step.action);
    return step as ComputerArgs;
  });
}

function currentComputerLock(): ComputerSessionLock | null {
  if (!computerSessionLock) return null;
  if (Date.now() - computerSessionLock.lastActive > COMPUTER_LOCK_TTL_MS) {
    computerSessionLock = null;
    return null;
  }
  return computerSessionLock;
}

function acquireComputerLock(holder: string, app: string | null): void {
  const current = currentComputerLock();
  if (current && current.holder !== holder) throw new ComputerSessionLockedError(current.holder);
  const now = Date.now();
  if (current && current.holder === holder) {
    current.lastActive = now;
    if (app) current.app = app;
    return;
  }
  computerSessionLock = { holder, app, since: new Date(now).toISOString(), lastActive: now };
}

function touchComputerLock(sessionId: string, signal: AbortSignal): void {
  if (!signal.aborted && computerSessionLock?.holder === sessionId) computerSessionLock.lastActive = Date.now();
}

function releaseComputerLock(holder: string): boolean {
  const current = currentComputerLock();
  if (!current) return false;
  if (current.holder !== holder) throw new ComputerSessionLockedError(current.holder);
  computerSessionLock = null;
  return true;
}

async function captureComputerObservation(
  adapter: ComputerAdapter,
  sessionId: string,
  app: string,
  displayId: string | undefined,
  args: ComputerArgs,
  appTarget?: ResolvedAppTarget,
  control?: ComputerRunControl
): Promise<Record<string, unknown>> {
  const image = await captureAppImage(adapter, app, displayId, appTarget, args, control);
  return prepareObservationResult(image, sessionId, app, displayId, args.profile, args.forceImage === true, args.previousObservationId, control?.signal);
}

async function captureAppImage(adapter: ComputerAdapter, app: string, displayId?: string, appTarget?: ResolvedAppTarget, args: ComputerArgs = {}, control?: ComputerRunControl): Promise<ComputerAppImage> {
  const signal = control?.signal;
  signal?.throwIfAborted();
  if (typeof adapter.screenshotApp !== 'function') throw appCaptureUnavailable();
  const requestedAt = Date.now();
  try {
    const image = await adapter.screenshotApp(app, displayId, { fresh: true, ...(control?.nativeSignal ? { signal: control.nativeSignal } : {}), ...(appTarget ? { target: appTarget } : {}), ...(args.windowTitle ? { windowTitle: String(args.windowTitle) } : {}), ...(args.windowId ? { windowId: String(args.windowId) } : {}) });
    signal?.throwIfAborted();
    return validateAppImage(image, app, displayId, requestedAt);
  } catch (error) {
    signal?.throwIfAborted?.();
    const code = String((error as { code?: string })?.code || '');
    if (/^COMPUTER_(APP_CAPTURE|APP_TARGET|APPROVAL|TIER|HELPER)_/.test(code)) throw error;
    const detail = error instanceof Error ? error.message : String(error);
    if (/APP_CAPTURE_DENIED|WGC_DENIED/.test(detail)) throw appCaptureUnavailable('Windows denied capture of this app. Use supported semantic controls or browser tools; another pixel provider will not bypass this restriction.');
    if (/APP_TARGET_STALE/.test(detail)) throw appCaptureUnavailable('The selected app window changed during capture. Select its current windowTitle/windowId and retry.');
    throw appCaptureUnavailable('This app could not provide verified window pixels. Use an executable or product name (for example, notepad or Visual Studio Code), optionally select windowTitle/windowId, and restore minimized windows yourself. If pixels remain unavailable, use supported semantic controls or browser tools.');
  }
}

function appImageSha256(source: ComputerAppImage): string {
  const p = source.provenance;
  return principalFingerprint(JSON.stringify([computerImageSha256(source), p.windowId, p.processId, p.processStartedAt, p.displayId, p.originX, p.originY, source.width, source.height]));
}

async function prepareObservationResult(
  source: ComputerAppImage,
  sessionId: string,
  app: string,
  displayId: string | undefined,
  profileValue: unknown,
  forceImage: boolean,
  previousObservationIdValue?: unknown,
  signal?: AbortSignal
): Promise<Record<string, unknown>> {
  signal?.throwIfAborted();
  pruneObservations();
  const profile = normalizeScreenshotProfile(profileValue);
  const sourceSha256 = appImageSha256(source);
  const scope = observationScopeKey(sessionId, app, displayId);
  displayId = source.provenance.displayId;
  const explicitPreviousId = optionalObservationId(previousObservationIdValue);
  const previous = explicitPreviousId
    ? requireComputerObservation(explicitPreviousId, sessionId, app, displayId)
    : observationById(lastObservationByScope.get(scope));
  const observationId = observationIdFor(sessionId, app, displayId, sourceSha256, profile);

  if (!forceImage && previous && previous.sourceSha256 === sourceSha256 && previous.profile === profile) {
    const record: ComputerObservationRecord = { ...previous, id: observationId, capture: source.provenance, capturedAt: Date.now() };
    rememberObservation(scope, record);
    return {
      observationId,
      previousObservationId: previous.id,
      changed: false,
      displayId,
      capture: source.provenance,
      captureEngine: source.provenance.method,
      profile
    };
  }

  const prepared = await prepareComputerObservation(source, profile);
  signal?.throwIfAborted();
  const record: ComputerObservationRecord = {
    id: observationId,
    sessionId,
    app,
    ...(displayId ? { displayId } : {}),
    sourceSha256,
    sourceWidth: prepared.image.sourceWidth,
    originX: source.provenance.originX,
    originY: source.provenance.originY,
    capture: source.provenance,
    sourceHeight: prepared.image.sourceHeight,
    imageWidth: prepared.image.width,
    imageHeight: prepared.image.height,
    profile,
    capturedAt: Date.now()
  };
  rememberObservation(scope, record);
  const changed = !previous || previous.sourceSha256 !== record.sourceSha256;
  return {
    observationId,
    ...(previous ? { previousObservationId: previous.id } : {}),
    changed,
    displayId,
    capture: source.provenance,
      captureEngine: source.provenance.method,
    profile,
    image: prepared.image
  };
}

async function executeWaitForChange(
  adapter: ComputerAdapter,
  semanticAdapter: ComputerSemanticAdapter,
  workspace: ComputerWorkspace,
  config: ComputerControlConfig | null | undefined,
  args: ComputerArgs,
  sessionId: string,
  control: ComputerRunControl
): Promise<ComputerControlResultDto> {
  const { signal } = control;
  const app = requiredComputerApp(args.app);
  const displayId = optionalDisplayId(args.displayId);
  const appTarget = await authorizeResolvedApp(semanticAdapter, app, config, args, sessionId, 'wait_for_change', control);
  signal.throwIfAborted();
  acquireComputerLock(sessionId, app);

  const timeoutMs = boundedInteger(args.timeoutMs, 100, 30_000, DEFAULT_CHANGE_TIMEOUT_MS, 'timeoutMs');
  const pollMs = boundedInteger(args.pollMs, 50, 1_000, DEFAULT_CHANGE_POLL_MS, 'pollMs');
  const scope = observationScopeKey(sessionId, app, displayId);
  const explicitPreviousId = optionalObservationId(args.previousObservationId);
  const previous = explicitPreviousId
    ? requireComputerObservation(explicitPreviousId, sessionId, app, displayId)
    : observationById(lastObservationByScope.get(scope));
  let baselineSha256 = previous?.sourceSha256;
  if (!baselineSha256) {
    const baseline = await captureAppImage(adapter, app, displayId, appTarget, args, control);
    baselineSha256 = appImageSha256(baseline);
  }

  const startedAt = performance.now();
  while (performance.now() - startedAt < timeoutMs) {
    signal?.throwIfAborted?.();
    const remaining = timeoutMs - (performance.now() - startedAt);
    await delay(Math.max(1, Math.min(pollMs, remaining)), undefined, signal ? { signal } : undefined);
    const source = await captureAppImage(adapter, app, displayId, appTarget, args, control);
    if (appImageSha256(source) === baselineSha256) continue;
    const observation = await prepareObservationResult(
      source,
      sessionId,
      app,
      displayId,
      args.profile,
      args.forceImage === true,
      previous?.id && observationById(previous.id) ? previous.id : undefined, signal
    );
    touchComputerLock(sessionId, signal);
    return baseResult(workspace, 'wait_for_change', {
      ...(displayId ? { displayId } : {}),
      app,
      tier: resolvedAppTier(app, appTarget),
      durationMs: Math.round(performance.now() - startedAt),
      ...observation,
      engine: String(observation.captureEngine || adapter.engine || '@midscene/computer')
    });
  }
  throw new Error(`Computer display did not change within ${timeoutMs}ms.`);
}

async function executeWaitForStable(
  adapter: ComputerAdapter,
  semanticAdapter: ComputerSemanticAdapter,
  workspace: ComputerWorkspace,
  config: ComputerControlConfig | null | undefined,
  args: ComputerArgs,
  sessionId: string,
  control: ComputerRunControl
): Promise<ComputerControlResultDto> {
  const { signal } = control;
  const app = requiredComputerApp(args.app);
  const displayId = optionalDisplayId(args.displayId);
  const appTarget = await authorizeResolvedApp(semanticAdapter, app, config, args, sessionId, 'wait_for_stable', control);
  signal.throwIfAborted();
  acquireComputerLock(sessionId, app);

  const timeoutMs = boundedInteger(args.timeoutMs, 100, 30_000, DEFAULT_CHANGE_TIMEOUT_MS, 'timeoutMs');
  const pollMs = boundedInteger(args.pollMs, 50, 1_000, DEFAULT_CHANGE_POLL_MS, 'pollMs');
  const stableMs = Math.min(
    timeoutMs,
    boundedInteger(args.stableMs, 100, 5_000, DEFAULT_STABLE_MS, 'stableMs')
  );
  const scope = observationScopeKey(sessionId, app, displayId);
  const explicitPreviousId = optionalObservationId(args.previousObservationId);
  const previous = explicitPreviousId
    ? requireComputerObservation(explicitPreviousId, sessionId, app, displayId)
    : observationById(lastObservationByScope.get(scope));

  let source = await captureAppImage(adapter, app, displayId, appTarget, args, control);
  let lastSha256 = appImageSha256(source);
  let stableSince = performance.now();
  const startedAt = stableSince;
  while (true) {
    signal?.throwIfAborted?.();
    const now = performance.now();
    if (now - stableSince >= stableMs) {
      const observation = await prepareObservationResult(
        source,
        sessionId,
        app,
        displayId,
        args.profile,
        args.forceImage === true,
        previous?.id && observationById(previous.id) ? previous.id : undefined, signal
      );
      touchComputerLock(sessionId, signal);
      return baseResult(workspace, 'wait_for_stable', {
        ...(displayId ? { displayId } : {}),
        app,
        tier: resolvedAppTier(app, appTarget),
        stable: true,
        stableMs,
        durationMs: Math.round(now - startedAt),
        ...observation,
        engine: String(observation.captureEngine || adapter.engine || '@midscene/computer')
      });
    }
    if (now - startedAt >= timeoutMs) break;
    const remaining = timeoutMs - (now - startedAt);
    const untilStable = stableMs - (now - stableSince);
    await delay(Math.max(1, Math.min(pollMs, remaining, untilStable)), undefined, signal ? { signal } : undefined);
    source = await captureAppImage(adapter, app, displayId, appTarget, args, control);
    const sha256 = appImageSha256(source);
    if (sha256 !== lastSha256) {
      lastSha256 = sha256;
      stableSince = performance.now();
    }
  }
  throw new Error(`Computer display did not remain stable for ${stableMs}ms within ${timeoutMs}ms.`);
}

function observationScopeKey(sessionId: string, app: string, displayId?: string): string {
  return `${sessionId}\u0000${app}\u0000${displayId || '__primary__'}`;
}

function observationIdFor(
  sessionId: string,
  app: string,
  displayId: string | undefined,
  sourceSha256: string,
  profile: ScreenshotProfile
): string {
  return `obs_${principalFingerprint(`${sessionId}:${app}:${displayId || '__primary__'}:${sourceSha256}:${profile}`).slice(0, 24)}`;
}

function rememberObservation(scope: string, record: ComputerObservationRecord): void {
  observations.delete(record.id);
  observations.set(record.id, record);
  lastObservationByScope.set(scope, record.id);
  pruneObservations();
}

function pruneObservations(): void {
  const now = Date.now();
  for (const [id, record] of observations) {
    if (now - record.capturedAt <= OBSERVATION_TTL_MS) continue;
    observations.delete(id);
  }
  while (observations.size > MAX_OBSERVATIONS) {
    const oldest = observations.keys().next().value as string | undefined;
    if (!oldest) break;
    observations.delete(oldest);
  }
  for (const [scope, id] of lastObservationByScope) {
    if (!observations.has(id)) lastObservationByScope.delete(scope);
  }
}

function observationById(value: unknown): ComputerObservationRecord | null {
  const id = optionalObservationId(value);
  if (!id) return null;
  const record = observations.get(id);
  if (!record) return null;
  if (Date.now() - record.capturedAt > OBSERVATION_TTL_MS) {
    observations.delete(id);
    return null;
  }
  return record;
}

function requireComputerObservation(
  value: unknown,
  sessionId: string,
  app: string,
  displayId?: string
): ComputerObservationRecord {
  const id = optionalObservationId(value);
  const record = observationById(id);
  if (!id || !record) throw new Error('Computer observation is missing or expired; take a new screenshot and retry.');
  if (record.sessionId !== sessionId || record.app !== app) {
    throw new Error('Computer observation belongs to a different session or app; take a new screenshot and retry.');
  }
  if (displayId && record.displayId !== displayId) {
    throw new Error(`Computer observation does not belong to display '${displayId}'.`);
  }
  return record;
}

function resolveInputDisplayId(
  sessionId: string,
  app: string,
  displayIdValue: unknown,
  observationIdValue: unknown
): string | undefined {
  const explicit = optionalDisplayId(displayIdValue);
  const observationId = optionalObservationId(observationIdValue);
  if (!observationId) return explicit;
  const observation = requireComputerObservation(observationId, sessionId, app, explicit);
  return observation.displayId || explicit;
}

function optionalObservationId(value: unknown): string | undefined {
  const id = String(value ?? '').trim();
  return id || undefined;
}


async function assertObservationInputTarget(
  adapter: ComputerAdapter, sessionId: string, app: string, displayId: string | undefined,
  observationIdValue: unknown, points: readonly ComputerPoint[], requiresFocus: boolean, signal?: AbortSignal
): Promise<void> {
  const id = optionalObservationId(observationIdValue);
  if (!id) return;
  const observation = requireComputerObservation(id, sessionId, app, displayId);
  if ((!requiresFocus && points.length === 0) || typeof adapter.assertAppInputTarget !== 'function') throw appInputTargetUnverified();
  signal?.throwIfAborted?.();
  try {
    await adapter.assertAppInputTarget(app, {
      provenance: observation.capture, width: observation.sourceWidth, height: observation.sourceHeight,
      points, requiresFocus
    });
  } catch {
    signal?.throwIfAborted?.();
    throw appInputTargetUnverified();
  }
  signal?.throwIfAborted?.();
}

async function resolveDisplayPoint(
  adapter: ComputerAdapter,
  displayId: string | undefined,
  xValue: unknown,
  yValue: unknown,
  label: string,
  sessionId: string,
  observationIdValue: unknown,
  app: string
): Promise<ComputerPoint> {
  const observationId = optionalObservationId(observationIdValue);
  if (observationId) {
    const observation = requireComputerObservation(observationId, sessionId, app, displayId);
    const observed = resolvePointInSize(
      displayId,
      xValue,
      yValue,
      label,
      { width: observation.imageWidth, height: observation.imageHeight }
    );
    return {
      x: observation.originX + Math.min(observation.sourceWidth - 1, Math.floor(observed.x * observation.sourceWidth / observation.imageWidth)),
      y: observation.originY + Math.min(observation.sourceHeight - 1, Math.floor(observed.y * observation.sourceHeight / observation.imageHeight))
    };
  }
  const size = await cachedDisplaySize(adapter, displayId);
  return resolvePointInSize(displayId, xValue, yValue, label, size);
}

function boundedPoint(xValue: unknown, yValue: unknown, label: string): ComputerPoint {
  const x = boundedInteger(xValue, 0, 100000, null, `${label} x`);
  const y = boundedInteger(yValue, 0, 100000, null, `${label} y`);
  return { x, y };
}

function resolvePointInSize(
  displayId: string | undefined,
  xValue: unknown,
  yValue: unknown,
  label: string,
  size: { width: number; height: number }
): ComputerPoint {
  const { x, y } = boundedPoint(xValue, yValue, label);
  if (x >= size.width || y >= size.height) {
    const target = displayId ? `display '${displayId}'` : 'the primary display';
    throw new Error(`${label} must be inside ${target} (${size.width}x${size.height}).`);
  }
  return { x, y };
}

async function cachedDisplaySize(
  adapter: ComputerAdapter,
  displayId: string | undefined
): Promise<{ width: number; height: number }> {
  const key = `${adapter.engine || 'default'}::${displayId || '__primary__'}`;
  const cached = displaySizeCache.get(key);
  if (cached && cached.expiresAt > Date.now()) return cached.value;
  const value = await adapter.size(displayId);
  displaySizeCache.set(key, { value, expiresAt: Date.now() + DISPLAY_SIZE_CACHE_TTL_MS });
  return value;
}

function normalizeAction(value: unknown): ComputerAction {
  const action = String(value || '').trim().toLowerCase();
  if (!COMPUTER_ACTIONS.has(action as ComputerAction)) {
    throw new Error(`Unsupported computer action: ${action || '(missing)'}.`);
  }
  return action as ComputerAction;
}

function rememberSemanticObservation(
  sessionId: string,
  app: string,
  maxElements: number,
  perception: SemanticPerception,
  targets: readonly SemanticTarget[],
  appTarget?: ResolvedAppTarget
): { id: string; changed: boolean } {
  pruneSemanticObservations();
  const scope = `${sessionId}\u0000${app}`;
  const fingerprint = principalFingerprint(JSON.stringify([appTarget?.windowId, appTarget?.processStartedAt, appTarget?.content?.processStartedAt, targets.map(target => [
    target.source, target.role, target.name, target.automationId, target.className, target.enabled,
    target.displayId, target.x, target.y, target.width, target.height, target.centerX, target.centerY,
    target.patterns || []
  ])]));
  const previousId = lastSemanticObservationByScope.get(scope);
  const previous = previousId ? semanticObservations.get(previousId) : undefined;
  if (previous && previous.fingerprint === fingerprint && previous.maxElements === maxElements && previous.perception === perception) {
    semanticObservations.set(previous.id, Object.freeze({
      ...previous,
      targets: Object.freeze([...targets]),
      ...(appTarget ? { appTarget } : {}),
      capturedAt: Date.now()
    }));
    return { id: previous.id, changed: false };
  }
  const id = `uia_${principalFingerprint(`${sessionId}:${app}:${Date.now()}:${semanticObservations.size}:${fingerprint}`).slice(0, 24)}`;
  semanticObservations.set(id, Object.freeze({
    id,
    sessionId,
    app,
    maxElements,
    perception,
    fingerprint,
    targets: Object.freeze([...targets]),
    ...(appTarget ? { appTarget } : {}),
    capturedAt: Date.now()
  }));
  lastSemanticObservationByScope.set(scope, id);
  pruneSemanticObservations();
  return { id, changed: true };
}

function requireSemanticObservation(value: unknown, sessionId: string, app: string): SemanticObservationRecord {
  const id = requiredIdentifier(value, 'semanticObservationId is required.');
  pruneSemanticObservations();
  const record = semanticObservations.get(id);
  if (!record) throw new Error('Semantic desktop observation is missing or expired; run relai_computer observe again.');
  if (record.sessionId !== sessionId || record.app !== app) {
    throw new Error('Semantic desktop observation belongs to a different session or app; run relai_computer observe again.');
  }
  return record;
}

function pruneSemanticObservations(): void {
  const now = Date.now();
  for (const [id, record] of semanticObservations) {
    if (now - record.capturedAt > SEMANTIC_OBSERVATION_TTL_MS) semanticObservations.delete(id);
  }
  while (semanticObservations.size > MAX_SEMANTIC_OBSERVATIONS) {
    const oldest = semanticObservations.keys().next().value as string | undefined;
    if (!oldest) break;
    semanticObservations.delete(oldest);
  }
  for (const [scope, id] of lastSemanticObservationByScope) {
    if (!semanticObservations.has(id)) lastSemanticObservationByScope.delete(scope);
  }
}

function revalidatedSemanticTarget(original: SemanticTarget, current: readonly SemanticTarget[]): SemanticTarget | null {
  const sameRole = (target: SemanticTarget) => target.source === original.source && target.role === original.role;
  let candidates: SemanticTarget[];
  if (original.automationId) {
    candidates = current.filter(target => sameRole(target) && target.automationId === original.automationId);
    if (original.className && candidates.length > 1) candidates = candidates.filter(target => target.className === original.className);
    if (original.name && candidates.length > 1) candidates = candidates.filter(target => target.name === original.name);
  } else {
    candidates = current.filter(target => sameRole(target) && target.name === original.name && target.className === original.className);
  }
  return candidates.length === 1 ? (candidates[0] ?? null) : null;
}

function clearSessionObservations(sessionId: string): void {
  for (const [id, record] of observations) {
    if (record.sessionId === sessionId) observations.delete(id);
  }
  for (const [scope, id] of lastObservationByScope) {
    if (!observations.has(id) || scope.startsWith(`${sessionId}\u0000`)) lastObservationByScope.delete(scope);
  }
  for (const [id, record] of semanticObservations) {
    if (record.sessionId === sessionId) semanticObservations.delete(id);
  }
  for (const [scope, id] of lastSemanticObservationByScope) {
    if (!semanticObservations.has(id) || scope.startsWith(`${sessionId}\u0000`)) lastSemanticObservationByScope.delete(scope);
  }
}

function requiredIdentifier(value: unknown, message: string): string {
  const identifier = String(value ?? '').trim();
  if (!identifier) throw new Error(message);
  return identifier;
}

function resolveAdapter(context: ComputerContext): ComputerAdapter {
  if (context.computerAdapter) return context.computerAdapter;
  return {
    ...defaultComputerAdapter,
    screenshotApp: (app, displayId, options) => defaultSemanticAdapter.screenshotApp!(app, displayId, options),
    assertAppInputTarget: (app, target) => defaultSemanticAdapter.assertAppInputTarget!(app, target)
  };
}

function resolveSemanticAdapter(context: ComputerContext): ComputerSemanticAdapter {
  if (context.semanticAdapter) return context.semanticAdapter;
  if (context.computerAdapter) return {
    engine: 'injected-adapter-semantic-unavailable', supported: () => false,
    warmup: async () => ({ supported: false, available: false, ocrAvailable: false }),
    observe: async () => ({ supported: false, available: false, reason: 'No semantic adapter was supplied with this custom computer adapter.' }),
    activate: async () => ({ supported: false, available: false, handled: false }),
    setValue: async () => ({ supported: false, available: false, handled: false }),
    shutdown: async () => {}
  };
  return defaultSemanticAdapter;
}

function startSemanticWarmup(context: ComputerContext): void {
  if (hasNativeWindowsEffectOwner()) return;
  if (context.computerAdapter && !context.semanticAdapter) return;
  const semanticAdapter = resolveSemanticAdapter(context);
  if (!semanticAdapter.supported() || typeof semanticAdapter.warmup !== 'function') return;
  void semanticAdapter.warmup().catch(() => {});
}

function normalizeSemanticPerception(value: unknown): SemanticPerception {
  const perception = String(value || 'auto').trim().toLowerCase();
  if (perception === 'auto' || perception === 'semantic' || perception === 'hybrid') return perception;
  throw new Error('perception must be auto, semantic, or hybrid.');
}

function optionalDisplayId(value: unknown): string | undefined {
  const displayId = String(value ?? '').trim();
  return displayId || undefined;
}

function requiredComputerApp(value: unknown): string {
  const app = normalizeAppName(value);
  if (!app) throw new Error('Computer control requires an explicit app for this action.');
  return app;
}

function computerControlSessionId(context: ComputerContext): string {
  const conversationId = String(context.conversationId || '').trim();
  if (conversationId) return `conversation:${principalFingerprint(`conversation:${conversationId}`).slice(0, 16)}`;
  const transportSessionId = String(context.transportSessionId || '').trim();
  if (transportSessionId) return `transport:${principalFingerprint(`transport:${transportSessionId}`).slice(0, 16)}`;
  const taskId = String(context.taskId || '').trim();
  if (taskId) return `task:${principalFingerprint(`task:${taskId}`).slice(0, 16)}`;
  return `principal:${principalFingerprint(context.principal || 'local:trusted').slice(0, 16)}`;
}

function baseResult(
  workspace: ComputerWorkspace,
  action: string,
  extra: Readonly<Record<string, unknown>> = {}
): ComputerControlResultDto {
  return { ok: true, workspace: workspace.alias, action, platform: process.platform, ...extra };
}

function normalizeKey(value: unknown): string {
  const key = String(value || '').trim().toLowerCase();
  if (!key) throw new Error('key requires a key name.');
  if (Object.hasOwn(MODIFIER_ALIASES, key)) throw new Error('Use hotkey for modifier chords.');
  return KEY_ALIASES[key as keyof typeof KEY_ALIASES] || key;
}

function normalizeHotkey(value: unknown): { key: string; keys: string[]; keyName: string } {
  if (!Array.isArray(value) || value.length < 2) throw new Error('hotkey requires at least one modifier and one key.');
  const raw = value.map(item => String(item || '').trim().toLowerCase()).filter(Boolean);
  if (raw.length < 2) throw new Error('hotkey requires at least one modifier and one key.');
  const key = normalizeKey(raw.at(-1));
  const modifiers = raw.slice(0, -1).map(item => MODIFIER_ALIASES[item as keyof typeof MODIFIER_ALIASES]);
  if (modifiers.some(item => !item)) throw new Error('hotkey modifiers must be ctrl/control, shift, alt/option, or cmd/command/meta/win/super.');
  const keys = [...modifiers, key] as string[];
  return { key, keys, keyName: keys.join('+') };
}

function normalizeScrollDirection(value: unknown): ScrollDirection {
  const direction = String(value || '').toLowerCase();
  if (!['up', 'down', 'left', 'right'].includes(direction)) throw new Error('scroll direction must be up, down, left, or right.');
  return direction as ScrollDirection;
}

function boundedInteger(
  value: unknown,
  min: number,
  max: number,
  fallback: number | null,
  label: string
): number {
  if (value === undefined || value === null || value === '') {
    if (fallback !== null) return fallback;
    throw new Error(`${label} is required.`);
  }
  const number = Number(value);
  if (!Number.isFinite(number)) throw new Error(`${label} must be a number.`);
  const integer = Math.round(number);
  if (integer < min || integer > max) throw new Error(`${label} must be between ${min} and ${max}.`);
  return integer;
}

function queueInput<T>(operation: () => Promise<T>, signal: AbortSignal, sessionId: string): Promise<T> {
  signal?.throwIfAborted?.();
  let started = false;
  const execute = async () => {
    while (sessionStops.has(sessionId)) await sessionStops.get(sessionId);
    signal.throwIfAborted();
    started = true;
    return operation();
  };
  const run = inputQueue.then(execute, execute);
  inputQueue = run.catch(() => undefined);
  if (!signal) return run;

  return new Promise<T>((resolve, reject) => {
    let cancelledWhileQueued = false;
    const onAbort = () => {
      if (started) return;
      cancelledWhileQueued = true;
      try {
        signal.throwIfAborted();
      } catch (error) {
        reject(error);
      }
    };
    signal.addEventListener('abort', onAbort, { once: true });
    run.then(
      value => {
        signal.removeEventListener('abort', onAbort);
        if (!cancelledWhileQueued) resolve(value);
      },
      error => {
        signal.removeEventListener('abort', onAbort);
        if (!cancelledWhileQueued) reject(error);
      }
    );
  });
}

function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : String(error || 'unknown error');
}

export { computerControlSettings, readComputerStatus, runComputerAction };
