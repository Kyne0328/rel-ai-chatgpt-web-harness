import React, { Suspense, lazy, useEffect, useMemo, useRef, useState } from 'react';
import { copyText } from '../../clipboard.js';
import { Icon } from '../../components/icons.js';
import { StatusPill } from '../../components/pill.js';
import { taskProgressView } from '../../components/task-progress.js';
import { toast } from '../../components/toast.js';
import { confirmAction } from '../../components/confirm-dialog.js';
import { fetchJson, postJson, reconcileUnconfirmedResult, requestDashboardRefresh } from '../../api.js';
import { taskControlMessage } from '../sessions/model.js';
import { routeMetadata } from '../../navigation-catalog.js';
import { getWorkspaceFilter, routeHref } from '../../router.js';
import { workSessionStateView } from '../../task-identity.js';
import { classifyTaskActivity } from '../../../taskActivityPresentation.js';
import { formatDuration, timeAgo } from '../../utils.js';
import { buildTaskSemanticProgress } from '../../../taskSemanticProgress.js';
import { completeDesktopSetup, desktopSetupSteps, dismissDesktopSetup, isDesktopSetupDismissed } from '../onboarding/index.js';
import { CHATGPT_CONNECTOR_CREATE_URL, chatGptFirstPrompt, chatGptGuideSteps } from '../settings/connection-guidance.js';
import { loadAnalyticsData, subscribeAnalyticsReset } from '../usage/data.js';
import { readNativeProjectsSummary } from '../../native-config-health.js';
import {
  canStartNativeLocalService,
  canStopNativeLocalService,
  startNativeLocalService,
  stopNativeLocalService,
  nativeConnectionServiceView,
  readNativeConnectionServiceStatus
} from '../../native-connection-service.js';
import { desktopSetupState, homeAnalyticsView, overviewState, overviewWorkspaceStatus } from './index.js';

const h = React.createElement;
const SparkChart = lazy(() => import('../../components/sparkline.js').then(module => ({ default: module.SparkChart })));
const HOME_STORE_KEYS = Object.freeze(['config', 'health', 'connection', 'connectionState', 'desktopStatus', 'mcpConnection', 'tasks', 'taskActivity', 'live']);
const HOME_TASK_SUMMARY_MAX = 180;

export function createHomeRoute(useDashboardSlices) {
  function StockHomeRoute() {
    return h(HomeView, { data: useDashboardSlices(HOME_STORE_KEYS) });
  }

  return function HomeRoute({ nativeReadOnly = false } = {}) {
    return nativeReadOnly ? h(NativeHomeSummary) : h(StockHomeRoute);
  };
}

const NATIVE_FILE_ACCESS_LABELS = Object.freeze({
  on: 'On',
  off: 'Off',
  missing: 'No saved configuration',
  unavailable: 'Unavailable',
  unsupported: 'Unsupported'
});

// The native desktop starts without the HTTP dashboard service. Keep the
// ordinary Overview route useful by reading the same bounded, canonical
// project summary used by Projects, instead of falling through to the generic
// "not connected" route. No paths or settings are inferred in this view.
export function NativeHomeSummary() {
  const [summary, setSummary] = useState(null);
  const [generation, setGeneration] = useState(0);
  useEffect(() => {
    let active = true;
    void readNativeProjectsSummary(globalThis.window?.relaiNative).catch(() => false)
      .then(result => { if (active) setSummary(result); });
    return () => { active = false; };
  }, [generation]);
  return h(NativeHomeView, { summary, onRetry: () => { setSummary(null); setGeneration(value => value + 1); } });
}

export function NativeHomeConnectionService({ status = null }) {
  const [observed, setObserved] = useState(status);
  const [attempt, setAttempt] = useState(0);
  const [busy, setBusy] = useState(false);
  const [actionError, setActionError] = useState('');
  const actionInFlight = useRef(false);
  useEffect(() => {
    if (status !== null) {
      setObserved(status);
      return undefined;
    }
    let active = true;
    void readNativeConnectionServiceStatus(globalThis.window?.relaiNative)
      .then(result => { if (active) setObserved(result); })
      .catch(() => { if (active) setObserved({ state: 'unavailable' }); });
    return () => { active = false; };
  }, [attempt, status]);
  const view = nativeConnectionServiceView(observed);
  // Unsupported platforms do not own this service and retain the stock view.
  if (!view) return null;
  const action = observed.state === 'stopped' ? 'start' : observed.state === 'running' ? 'stop' : null;
  const changeLocalService = async requestedAction => {
    if (actionInFlight.current) return;
    const allowed = requestedAction === 'start' ? canStartNativeLocalService(observed)
      : requestedAction === 'stop' ? canStopNativeLocalService(observed) : false;
    if (!allowed) return;
    actionInFlight.current = true;
    setBusy(true);
    setActionError('');
    try {
      if (requestedAction === 'start') {
        await startNativeLocalService(globalThis.window?.relaiNative, observed);
      } else {
        await stopNativeLocalService(globalThis.window?.relaiNative, observed);
      }
    } catch {
      setActionError('The local connection service action failed. Check again before trying again.');
    } finally {
      // Re-read the owner state instead of treating a command receipt as a
      // lasting status claim. The receipt is intentionally state-only.
      setObserved(null);
      setAttempt(value => value + 1);
      actionInFlight.current = false;
      setBusy(false);
    }
  };
  return h('section', { className: 'card', 'aria-label': 'Native connection service status', 'data-native-home-connection-service': observed.state },
    h('div', { className: 'card-head' },
      h('h3', null, 'Local connection service'),
      h('button', {
        type: 'button', className: 'secondary compact-button', disabled: busy,
        onClick: () => { if (!busy) { setObserved(null); setAttempt(value => value + 1); } }
      }, busy ? 'Checking…' : 'Check again')
    ),
    h('div', { className: 'card-body' },
      h('p', { role: 'status', 'aria-live': 'polite', 'data-native-home-connection-service-state': observed.state }, `${view.label}: ${view.detail}`),
      h('p', { className: 'settings-help' }, 'This is local service status only. It does not confirm a Secure MCP Tunnel or ChatGPT connection.'),
      action ? h(React.Fragment, null,
        h('p', { className: 'settings-help' }, action === 'start'
          ? 'Start only the local service on this computer. This does not create a tunnel or account.'
          : 'Stop only the local service on this computer. It does not create or manage a tunnel or account.'),
        h('button', {
          type: 'button', className: 'primary compact-button', disabled: busy,
          'data-native-home-connection-service-action': action, onClick: () => { void changeLocalService(action); }
        }, busy ? action === 'start' ? 'Starting…' : 'Stopping…' : action === 'start' ? 'Start local service' : 'Stop local service')
      ) : null,
      actionError ? h('p', { role: 'alert', className: 'settings-help' }, actionError) : null
    )
  );
}

export function NativeHomeView({ summary = null, onRetry = null }) {
  const loading = summary === null;
  const unavailable = summary === false;
  const health = summary && summary.health;
  const healthLabel = loading ? 'Checking project configuration…'
    : unavailable ? 'The native project summary did not respond.'
      : health?.state === 'healthy' ? 'Project configuration is healthy.'
        : health?.state === 'attention' ? 'Project configuration needs attention.'
          : health?.state === 'unsupported' ? 'Project checks are not supported on this platform yet.'
            : 'Project configuration could not be read.';
  const fileAccess = loading ? 'Checking…' : NATIVE_FILE_ACCESS_LABELS[summary?.fileAccess?.state] || 'Unavailable';
  const projectCount = health?.workspaceCount;
  const heroTitle = loading ? 'Checking project configuration…'
    : unavailable ? 'Project configuration is unavailable.'
      : health?.state === 'healthy' ? 'Project configuration is healthy.'
        : health?.state === 'unsupported' ? 'Project checks are not available here yet.'
          : 'Review your project configuration.';
  const heroTone = loading ? 'working' : unavailable ? 'bad'
    : health?.state === 'healthy' ? 'good'
      : health?.state === 'unsupported' ? 'warn' : 'bad';
  return h('div', { className: 'section', 'data-home-react': '', 'data-native-home': '' },
    h('section', { className: `overview-hero overview-hero-compact ${heroTone}`, 'aria-label': 'Native desktop overview' },
      h('div', { className: 'overview-copy' },
        h('h2', { className: 'overview-title' }, heroTitle),
        h('p', { className: 'overview-description' }, 'Project details are read-only while the full dashboard backend is being connected.')
      ),
      h('a', { className: 'buttonlike secondary compact-button', href: '#workspaces' }, 'View projects')
    ),
    h('section', { className: 'card', 'aria-label': 'Native project overview' },
      h('div', { className: 'card-head' },
        h('h3', null, 'Project configuration'),
        h('button', {
          type: 'button', className: 'secondary compact-button', disabled: loading || typeof onRetry !== 'function',
          onClick: onRetry || undefined
        }, 'Check again')
      ),
      h('div', { className: 'card-body' },
        h('p', { role: 'status', 'aria-live': 'polite', 'data-native-home-health': health?.state || (loading ? 'loading' : 'unavailable') }, healthLabel),
        projectCount != null ? h('p', { 'data-native-home-project-count': String(projectCount) },
          `${projectCount} configured project${projectCount === 1 ? '' : 's'}`) : null,
        h('p', { 'data-native-home-file-access': fileAccess }, `Access outside projects: ${fileAccess}`)
      )
    ),
    h(NativeHomeConnectionService)
  );
}

function HomeView({ data = {} }) {
  const workspace = getWorkspaceFilter();
  const state = useMemo(() => overviewState(data, workspace), [data, workspace]);
  const setup = useMemo(() => desktopSetupState(data), [data]);
  const activeCard = taskActivityModel(data.taskActivity, state.tasks[0]);
  const recentTasks = state.tasks.filter(task => workSessionStateView(task).terminal === true);
  return h('div', { className: 'section', 'data-home-react': '' },
    activeCard ? h(TaskActivityCard, { model: activeCard }) : null,
    h(DesktopSetupChecklist, { setup }),
    h(ConnectionHero, { state: state.bridgeState }),
    h(HomeAnalytics, { workspace }),
    h('div', { className: 'layout-grid' },
      h(WorkspaceSummaryCard, { workspaces: state.workspaces, findings: state.findings }),
      h(RecentTasksCard, { tasks: recentTasks })
    )
  );
}

function ConnectionHero({ state }) {
  if (state.tone === 'good') {
    return h('section', { className: 'overview-hero overview-hero-compact overview-hero-healthy good', 'data-home-live-connection': '' },
      h('div', { className: 'overview-healthy-summary' },
        h('span', { className: 'status-indicator status-good', 'aria-hidden': 'true' }),
        h('div', { className: 'overview-healthy-text' },
          h('strong', { className: 'overview-healthy-title' }, state.title || 'ChatGPT can work on your projects.'),
          state.description ? h('span', { className: 'overview-healthy-desc' }, state.description) : null
        )
      ),
      h('a', { className: 'buttonlike secondary compact-button', href: state.actionHref || routeMetadata('settings/connection').href }, state.actionLabel || 'View connection')
    );
  }
  return h('section', { className: `overview-hero overview-hero-compact ${state.tone}`, 'data-home-live-connection': '' },
    h('div', { className: 'overview-copy' },
      state.kicker ? h('div', { className: 'overview-kicker' }, state.kicker) : null,
      h('h2', { className: 'overview-title' }, state.title),
      state.description ? h('p', { className: 'overview-description' }, state.description) : null
    ),
    h('a', { className: 'buttonlike secondary compact-button', href: state.actionHref || routeMetadata('settings/connection').href }, state.actionLabel || 'View connection')
  );
}

function TaskActivityCard({ model }) {
  const task = model.task;
  if (model.active) {
    const startedAt = task.startedAtIso || task.createdAt || task.startedAt || '';
    const startedAtMs = Date.parse(startedAt) || Number(task.startedAt || Date.now());
    const stateClass = model.attention ? 'attention' : model.waiting ? 'waiting' : 'active';
    const multipleTasks = model.tasks?.length > 1;
    return h('section', { className: `card task-overview ${stateClass}${multipleTasks ? ' multiple' : ''}`, 'data-home-live-activity': '' },
      h('div', { className: 'task-overview-mark', 'aria-hidden': 'true' }, model.attention ? h(Icon, { name: 'warning', size: 18 }) : model.waiting ? h(Icon, { name: 'timer', size: 18 }) : h('span', { className: 'task-overview-spinner' })),
      h('div', { className: 'task-overview-copy' },
        multipleTasks
          ? h('div', { className: 'task-overview-multiple-head' },
              h('div', null,
                h('div', { className: 'overview-kicker' }, 'Active tasks'),
                h('h3', null, `${model.tasks.length} active ${pluralLabel(model.tasks.length, 'task')}`)
              ),
              h('a', { className: 'section-action', href: routeHref('tasks') }, 'View all tasks')
            )
          : h(React.Fragment, null,
              h('div', { className: 'overview-kicker' }, 'Current task'),
              h('h3', null, model.title),
              h('p', null, model.description)
            ),
        multipleTasks
          ? h(ActiveTasksSummary, { tasks: model.tasks })
          : h(TaskProgress, { progress: task.progress, status: task.status, compact: true })
      ),
      multipleTasks ? null : h('div', { className: 'task-overview-meta' },
        h('span', null, model.activityLabel),
        h('strong', { 'data-clock-elapsed-start': startedAt }, formatDuration(Date.now() - startedAtMs, { live: true })),
        model.detailsHref ? h('a', { className: 'task-overview-link', href: model.detailsHref }, 'View task') : null,
        h(HomeTaskControls, { key: task.id || task.taskId || task.work_id, task })
      )
    );
  }
  return h('section', { className: `card task-overview ${model.tone}`, 'data-home-live-activity': '' },
    h('div', { className: 'task-overview-mark', 'aria-hidden': 'true' }, h(Icon, { name: model.icon, size: 18 })),
    h('div', { className: 'task-overview-copy' },
      h('div', { className: 'overview-kicker' }, 'Previous task'),
      h('h3', null, task.title || model.title),
      h('p', { className: 'task-overview-summary' }, model.description),
      h(TaskProgress, { progress: task.progress, status: task.status, compact: true })
    ),
    h('div', { className: 'task-overview-meta' },
      h('span', { 'data-clock-relative': task.endedAt || task.completedAt || '' }, timeAgo(task.endedAt || task.completedAt)),
      h('strong', null, formatDuration(task.durationMs)),
      model.detailsHref ? h('a', { className: 'task-overview-link', href: model.detailsHref }, 'View task') : null
    )
  );
}

function HomeTaskControls({ task }) {
  const [busy, setBusy] = useState('');
  const id = String(task.id || task.taskId || task.work_id || '');
  const control = async action => {
    if (!id || busy) return;
    if (action === 'cancel' && !await confirmAction({ title: 'Cancel task?', message: 'Cancel this task and stop its current actions?', detail: 'Persistent background processes can continue. Review Running commands for their status.', confirmLabel: 'Cancel task', danger: true })) return;
    setBusy(action);
    try {
      const mutation = await postJson('/api/tasks/control', { action, work_id: id }, { timeout: 10000, pauseTimeoutWhenHidden: false });
      const result = await reconcileUnconfirmedResult(mutation, action === 'cancel' || action === 'goal_stop' ? async () => {
        const latest = await fetchJson(`/api/tasks/session?task=${encodeURIComponent(id)}`, { cache: 'no-store', pauseTimeoutWhenHidden: false });
        if (!latest?.ok || String(latest.session?.id || latest.session?.work_id || latest.session?.taskId || '') !== id) return false;
        return action === 'cancel' ? latest.session.status === 'cancelled'
          : latest.session.goalMode?.goalActive === false;
      } : null);
      if (result?.outcomeUnknown) { toast(result.error, { variant: 'warn' }); return; }
      if (result?.ok === false) throw new Error(result.error || 'Task control failed.');
      toast(result.reconciled ? (action === 'cancel' ? 'Task cancellation confirmed.' : 'Goal stopped.')
        : taskControlMessage(action, result), { variant: result.processCleanup?.complete === false ? 'warn' : 'success' });
      requestDashboardRefresh();
    } catch (error) { toast(String(error?.message || error), { variant: 'error' }); }
    finally { setBusy(''); }
  };
  if (!id || workSessionStateView(task).terminal) return null;
  return h('div', { className: 'task-overview-controls' },
    task.goalMode?.goalActive ? h('button', { type: 'button', className: 'secondary compact-button', disabled: Boolean(busy), onClick: () => { void control('goal_stop'); } }, busy === 'goal_stop' ? 'Stopping…' : 'Stop Goal') : null,
    h('button', { type: 'button', className: 'secondary compact-button danger', disabled: Boolean(busy), onClick: () => { void control('cancel'); } }, busy === 'cancel' ? 'Requesting…' : 'Cancel task'));
}

function ActiveTasksSummary({ tasks = [] }) {
  const visible = tasks.slice(0, 3);
  return h('div', { className: 'overview-active-tasks', 'aria-label': 'Active tasks' },
    visible.map(task => {
      const taskId = String(task.id || task.taskId || task.work_id || '').trim();
      const href = taskId ? routeHref('tasks', { workspace: task.workspace || '', task: taskId }) : routeHref('tasks');
      const state = workSessionStateView(task);
      return h('a', { className: 'overview-active-task-row', href, key: taskId || `${task.workspace}-${task.title}-${task.startedAt || ''}` },
        h('span', { className: 'overview-active-task-copy' },
          h('strong', null, task.title || task.operation || taskAction(task.lastTool || task.tool)),
          h('span', null, task.workspace || 'No project')
        ),
        h(StatusPill, { state, label: state.label || statusLabel(task.status) })
      );
    }),
    tasks.length > visible.length ? h('a', { className: 'overview-active-task-more', href: routeHref('tasks') }, `+${tasks.length - visible.length} more active ${pluralLabel(tasks.length - visible.length, 'task')}`) : null
  );
}

function taskActivityModel(activity = {}, persistedTask = null) {
  const presentation = classifyTaskActivity(activity);
  const activeTasks = presentation.tasks;
  const active = presentation.category !== 'idle';
  const completedWithWarnings = persistedTask?.status === 'completed' && Number(persistedTask?.failedToolCallCount ?? persistedTask?.failures ?? 0) > 0;
  if (!active && !['failed', 'blocked', 'validation_failed'].includes(persistedTask?.status) && !completedWithWarnings) return null;
  const task = active ? presentation.primaryTask || primaryActiveTask(activeTasks) : persistedTask || activity.lastTask;
  if (!task) return null;
  if (active) {
    const activeCalls = presentation.activeCalls;
    const attention = presentation.category === 'attention';
    const waiting = presentation.category === 'waiting';
    const semantic = semanticProgressFor(task);
    const operation = semantic.currentActivity || task.currentActivity || task.operation || taskAction(task.lastTool || task.tool);
    const stage = String(semantic.currentStage || 'Task progress').trim();
    const activityText = String(semantic.currentActivity || '').trim();
    const location = task.workspace || activeTaskLocation(activeTasks);
    let title = task.title || operation || 'Current task';
    let description = activityText && activityText !== stage ? `${stage} · ${activityText}` : stage || activityText || 'Task is open';
    description = location ? `${description} in ${location}.` : `${description}.`;
    if (!attention && !waiting && activeTasks.length > 1) {
      title = `${activeTasks.length} active ${pluralLabel(activeTasks.length, 'task')}`;
      description = `${activeCalls} ${pluralLabel(activeCalls, 'active action')} across ${activeTaskLocation(activeTasks)}.`;
    }
    const taskId = String(task.id || task.taskId || task.work_id || '').trim();
    const detailsHref = taskId ? routeHref('tasks', { workspace: task.workspace || '', task: taskId }) : '';
    return {
      active: true,
      attention,
      waiting,
      task,
      tasks: activeTasks,
      title,
      description,
      stage,
      activity: activityText,
      location,
      detailsHref,
      activityLabel: attention
        ? `Action required · ${statusLabel(task.status)}`
        : waiting
          ? `${statusLabel(task.status)} · latest progress`
          : `${activeCalls} ${pluralLabel(activeCalls, 'active call')}`
    };
  }
  const attention = ['failed', 'blocked', 'validation_failed'].includes(task.status);
  const completed = task.status === 'completed' && task.completionKnown === true;
  const failed = Number(task.failures || 0);
  const callCount = Number(task.calls || 0);
  let icon = 'pause';
  let title = 'Last task is inactive';
  if (attention) {
    icon = 'warning';
    title = task.status === 'blocked' ? 'Last task was blocked' : task.status === 'validation_failed' ? 'Last task needs attention' : 'Last task failed';
  } else if (completed) {
    icon = 'success';
    title = 'Task completed';
  }
  const failureText = failed ? completed ? ` · ${failed} warning${failed === 1 ? '' : 's'}` : ` · ${failed} failed` : '';
  const completionSummary = completed ? compactTaskSummary(task.summary) || 'Final checks passed.' : 'ChatGPT did not report a final result.';
  const taskId = String(task.id || task.taskId || task.work_id || '').trim();
  const detailsHref = taskId ? routeHref('tasks', { workspace: task.workspace || '', task: taskId }) : '';
  return {
    active: false,
    task,
    icon,
    title,
    tone: attention ? 'attention' : completed ? 'completed' : 'waiting',
    detailsHref,
    description: `${task.workspace || 'No project'} · ${callCount} ${pluralLabel(callCount, 'action')}${failureText} · ${completionSummary}`
  };
}

function WorkspaceSummaryCard({ workspaces, findings }) {
  return h('section', { className: 'card', 'data-home-live-workspaces': '' },
    h('div', { className: 'card-head' }, h('h3', null, 'Projects'), h('a', { className: 'section-action', href: routeMetadata('workspaces').href }, 'Manage')),
    h('div', { className: 'card-body compact-workspace-list' },
      workspaces.length ? workspaces.slice(0, 6).map(workspace => h('div', { className: 'compact-workspace', key: workspace.alias || workspace.path },
        h('div', null, h('strong', null, workspace.alias || 'project'), h('div', { className: 'compact-workspace-path' }, workspace.path || '')),
        h(StatusPill, { value: overviewWorkspaceStatus(workspace, findings) })
      )) : h('div', { className: 'empty' }, 'No projects added yet. ', h('a', { className: 'buttonlike secondary compact-button', href: routeMetadata('workspaces').href }, 'Add your first project'))
    )
  );
}

function RecentTasksCard({ tasks }) {
  return h('section', { className: 'card', 'data-home-live-sessions': '' },
    h('div', { className: 'card-head' }, h('h3', null, 'Latest tasks'), h('a', { className: 'section-action', href: routeHref('tasks') }, 'See all tasks')),
    h('div', { className: 'card-body' },
      tasks.length ? tasks.slice(0, 5).map(task => {
        const endedAt = task.endedAt || task.completedAt;
        const warnings = task.status === 'completed' ? Number(task.failedToolCallCount ?? task.failures ?? 0) : 0;
        const warningText = warnings ? ` · ${warnings} warning${warnings === 1 ? '' : 's'}` : '';
        const taskId = String(task.id || task.taskId || task.work_id || '').trim();
        return h('a', { className: 'activity-row', href: routeHref('tasks', { workspace: task.workspace || '', task: taskId }), key: taskId || `${task.workspace}-${endedAt || task.startedAt || ''}` },
          h('span', { className: 'activity-time', 'data-clock-relative': endedAt || undefined }, endedAt ? timeAgo(endedAt) : 'now'),
          h('span', { className: 'activity-name truncate' }, h('strong', null, task.title || task.operation || taskAction(task.lastTool)), ` · ${task.workspace || 'No project'} · ${task.toolCallCount ?? task.calls ?? 0} actions${warningText}`),
          h(StatusPill, recentTaskStatusProps(task))
        );
      }) : h('div', { className: 'empty' }, 'Completed tasks will appear here.')
    )
  );
}

function HomeAnalytics({ workspace }) {
  const desktop = globalThis.window?.relaiDesktop;
  const [resetRevision, setResetRevision] = useState(0);
  const [analytics, setAnalytics] = useState({ scope: null, error: false, loading: true });
  useEffect(() => subscribeAnalyticsReset(desktop, () => {
    setAnalytics({ scope: null, error: false, loading: true });
    setResetRevision(value => value + 1);
  }), [desktop]);
  useEffect(() => {
    let active = true;
    const timer = window.setTimeout(() => {
      setAnalytics(current => ({ ...current, loading: !current.scope, error: false }));
      void loadAnalyticsData({ desktop, range: '24h', now: new Date(), workspace })
        .then(({ current }) => { if (active) setAnalytics({ scope: current, error: false, loading: false }); })
        .catch(() => { if (active) setAnalytics(current => ({ ...current, error: true, loading: false })); });
    }, 180);
    return () => { active = false; window.clearTimeout(timer); };
  }, [desktop, workspace, resetRevision]);
  if (analytics.scope) return h(HomeAnalyticsContent, { scope: analytics.scope, refreshing: analytics.loading });
  return h('section', { className: 'card home-analytics-card compact-summary', 'data-home-analytics': '', 'aria-busy': analytics.loading ? 'true' : 'false' },
    h('div', { className: 'card-head home-analytics-head' },
      h('div', null, h('h3', null, 'Last 24 hours'), h('p', null, analytics.error ? 'Activity could not be loaded.' : 'Loading activity…')),
      h('a', { className: 'buttonlike secondary compact-button', href: routeHref('usage', workspace ? { workspace } : {}) }, 'View analytics')
    ),
    analytics.loading ? h('div', { className: 'home-analytics-loading', 'aria-hidden': 'true' }, h('span'), h('span'), h('span')) : null
  );
}

function HomeAnalyticsContent({ scope, refreshing }) {
  const view = homeAnalyticsView(scope);
  const metrics = view.metrics.slice(0, 3);
  return h('section', { className: 'card home-analytics-card compact-summary', 'data-home-analytics': '', 'aria-busy': refreshing ? 'true' : 'false' },
    h('div', { className: 'card-head home-analytics-head' },
      h('div', null, h('div', { className: 'home-analytics-title-row' }, h(Icon, { name: 'usage', className: 'home-analytics-title-icon', size: 17 }), h('h3', null, view.workspaceScoped ? `${view.workspace} · 24h` : 'Last 24 hours'))),
      h('a', { className: 'buttonlike secondary compact-button home-analytics-link', href: routeHref('usage', view.workspaceScoped ? { workspace: view.workspace } : {}) }, h('span', null, 'View analytics'), h(Icon, { name: 'chevronRight', size: 15 }))
    ),
    h('div', { className: 'home-analytics-body' },
      h('div', { className: 'home-analytics-metrics' }, metrics.map(metric => h('div', { className: 'home-analytics-metric', key: metric.label }, h('div', { className: 'home-analytics-metric-label' }, h(Icon, { name: homeAnalyticsMetricIcon(metric.label), size: 15 }), h('span', null, metric.label)), h('strong', null, metric.value), metric.detail ? h('small', null, metric.detail) : null))),
      h(HomeAnalyticsPulse, { pulse: view.pulse }),
      view.errorSummary ? h('div', { className: 'home-analytics-foot bad', role: 'status' }, h('span', null, view.errorSummary), h('a', { href: routeHref('diagnostics') }, 'Troubleshoot')) : null
    )
  );
}

function homeAnalyticsMetricIcon(label) {
  if (label === 'Successful actions') return 'success';
  if (label === 'Average time') return 'timer';
  return 'activity';
}

function HomeAnalyticsPulse({ pulse }) {
  const latestIndex = Math.max(0, Number.isInteger(pulse.latestIndex) ? pulse.latestIndex : pulse.values.length - 1);
  const [activeIndex, setActiveIndex] = useState(latestIndex);
  const signature = `${pulse.values.join('|')}:${pulse.labels?.join('|') || ''}`;
  useEffect(() => { setActiveIndex(latestIndex); }, [signature, latestIndex]);
  if (pulse.empty) return h('div', { className: 'home-analytics-pulse-empty compact' }, 'No activity yet.');

  const safeIndex = Math.max(0, Math.min(latestIndex, activeIndex));
  const selected = Number(pulse.values[safeIndex] || 0);
  const selectedTime = pulse.detailedLabels?.[safeIndex] || pulse.labels?.[safeIndex] || 'Selected hour';
  const peak = Number(pulse.peak || 0);
  const readoutId = 'home-analytics-chart-readout';
  return h('div', { className: 'home-analytics-chart compact' },
    h('div', { className: 'home-analytics-chart-readout', id: readoutId },
      h('span', null, selectedTime),
      h('strong', null, `${selected.toLocaleString()} ${pluralLabel(selected, 'action')}`),
      h('small', null, safeIndex === pulse.peakIndex ? 'Peak in this range' : `Peak ${peak.toLocaleString()}`)
    ),
    h(Suspense, { fallback: h('div', { className: 'home-analytics-chart-canvas chart-loading', 'aria-hidden': 'true' }) },
      h(SparkChart, {
        values: pulse.values,
        className: 'home-analytics-chart-canvas',
        ariaLabel: pulse.summary,
        ariaDescribedBy: readoutId,
        decorative: false,
        interactive: true,
        activeIndex: safeIndex,
        onActiveIndexChange: setActiveIndex
      })
    ),
    h('div', { className: 'home-analytics-scale', 'aria-hidden': 'true' },
      h('span', null, pulse.labels?.[0] || ''),
      h('span', null, pulse.labels?.at(-1) || '')
    )
  );
}

function DesktopSetupChecklist({ setup }) {
  const [dismissed, setDismissed] = useState(() => isDesktopSetupDismissed());
  const [copyState, setCopyState] = useState('idle');
  const steps = desktopSetupSteps(setup);
  const remaining = steps.filter(item => !item.complete);
  const current = steps.find(item => !item.complete && !item.locked) || remaining[0];
  const completedCount = steps.length - remaining.length;
  useEffect(() => {
    const onState = event => setDismissed(event?.detail?.pending !== true);
    window.addEventListener('relai:onboarding-state', onState);
    return () => window.removeEventListener('relai:onboarding-state', onState);
  }, []);
  useEffect(() => {
    if (remaining.length) return;
    void completeDesktopSetup().then(result => {
      if (result?.ok) toast('Rel.AI is connected and ready to use with ChatGPT!', { variant: 'success' });
    });
  }, [remaining.length]);
  if (!remaining.length || dismissed) return null;
  const dismiss = async () => {
    setDismissed(true);
    const result = await dismissDesktopSetup();
    if (!result?.ok) {
      setDismissed(false);
      toast('Could not dismiss the getting started guide. Try again.', { variant: 'error' });
      return;
    }
    toast('Getting started guide dismissed.', { variant: 'info' });
  };
  const copyPrompt = async () => {
    try {
      await copyText(chatGptFirstPrompt(setup.workspaceAlias));
      setCopyState('copied');
      window.setTimeout(() => setCopyState('idle'), 1400);
    } catch { toast('Clipboard access failed.', { variant: 'error' }); }
  };
  return h('section', { className: 'card desktop-setup-checklist', 'data-desktop-setup-checklist': '' },
    h('div', { className: 'card-head desktop-setup-head' },
      h('div', null, h('span', { className: 'desktop-setup-eyebrow' }, 'Getting started'), h('h3', null, 'Get Rel.AI working with ChatGPT'), h('p', null, `${completedCount} of ${steps.length} steps complete.`)),
      h('button', { className: 'secondary compact-button', type: 'button', onClick: dismiss }, 'Dismiss guide')
    ),
    h('div', { className: 'card-body desktop-setup-items' }, steps.map((item, index) => h(DesktopSetupStep, { key: item.id, item, index, current: item.id === current?.id, setup, copyState, onCopy: copyPrompt })))
  );
}

function DesktopSetupStep({ item, index, current, setup, copyState, onCopy }) {
  const state = item.complete ? 'Done' : item.locked ? 'Not ready' : current ? 'Next' : 'Ready';
  const className = `desktop-setup-item${item.complete ? ' done' : ''}${current ? ' current' : ''}${item.locked ? ' locked' : ''}`;
  return h('div', { className },
    h('span', { className: 'desktop-setup-index', 'aria-hidden': 'true' }, item.complete ? h(Icon, { name: 'check', size: 12 }) : index + 1),
    h('div', { className: 'desktop-setup-copy' },
      h('div', { className: 'desktop-setup-title-row' }, h('strong', null, item.title), h('span', { className: 'desktop-setup-state' }, state)),
      h('p', null, item.description),
      item.id === 'first-request' && current ? h('div', { className: 'desktop-first-request' }, h('span', null, 'Paste this into ChatGPT'), h('code', null, chatGptFirstPrompt(setup.workspaceAlias))) : null,
      item.id === 'chatgpt' && current ? h(ChatGptSetupGuide, { tunnelId: setup.tunnelId }) : null
    ),
    setupAction(item, current, copyState, onCopy)
  );
}

function setupAction(item, current, copyState, onCopy) {
  if (item.complete || item.locked || item.actionType === 'guide') return null;
  if (item.actionType === 'copy') return h('button', { className: `${current ? 'primary' : 'secondary'} compact-button`, type: 'button', onClick: onCopy }, copyState === 'copied' ? 'Copied' : item.action);
  return h('a', { className: `buttonlike ${current ? 'primary' : 'secondary'} compact-button`, href: item.href }, item.action);
}

function ChatGptSetupGuide({ tunnelId }) {
  const steps = chatGptGuideSteps({ mode: 'create', tunnelId });
  return h('div', { className: 'chatgpt-setup-guide compact desktop-chatgpt-guide' },
    h('div', { className: 'chatgpt-guide-heading' }, h('span', null, 'Use Tunnel + No authentication.')),
    h('section', { className: 'chatgpt-connector-handoff', 'aria-label': 'ChatGPT connector setup' },
      h('dl', { className: 'chatgpt-connector-values' }, h('dt', null, 'Name'), h('dd', null, 'Rel.AI MCP'), h('dt', null, 'Connection'), h('dd', null, 'Tunnel'), h('dt', null, 'Tunnel'), h('dd', { className: 'mono' }, tunnelId || 'Select this computer’s tunnel'), h('dt', null, 'Authentication'), h('dd', null, 'No authentication')),
      h('div', { className: 'chatgpt-connector-actions', role: 'group', 'aria-label': 'ChatGPT connector setup actions' },
        h('button', { className: 'primary', type: 'button', onClick: () => window.open(CHATGPT_CONNECTOR_CREATE_URL, '_blank', 'noopener,noreferrer') }, 'ChatGPT setup')
      )
    ),
    h('ol', null, steps.map(step => h('li', { key: step }, step)))
  );
}

function primaryActiveTask(tasks) { return tasks.find(item => Number(item.activeCalls || 0) > 0) || tasks[0]; }
function semanticProgressFor(task = {}) { return task.semanticProgress && typeof task.semanticProgress === 'object' ? task.semanticProgress : buildTaskSemanticProgress(task); }
function activeTaskLocation(tasks) {
  const workspaces = [...new Set(tasks.map(item => item.workspace).filter(Boolean))];
  if (workspaces.length === 1) return workspaces[0];
  if (workspaces.length > 1) return `${workspaces.length} projects`;
  return 'your projects';
}
function taskAction(tool) {
  const value = String(tool || '');
  if (/run_checks|browser/.test(value)) return 'Checking changes';
  if (/diff|git_status/.test(value)) return 'Reviewing changes';
  if (/git_draft_pr|git_create_pr/.test(value)) return 'Preparing pull request text';
  if (/git_commit|git_push/.test(value)) return 'Publishing changes';
  if (/edit|write|replace|tidy_run|restore|reset_workspace/.test(value)) return 'Applying changes';
  return 'Looking through the project';
}

function TaskProgress({ progress, status, compact = false }) {
  const view = taskProgressView(progress, status, { compact });
  const attributes = {
    className: view.className,
    role: view.role || undefined,
    'aria-label': view.ariaLabel || undefined
  };
  const label = h('div', { className: 'task-progress-label' },
    h('span', null, view.label),
    view.state ? h('strong', null, view.state) : null
  );
  if (view.kind === 'static') return h('div', attributes, label);
  if (view.kind === 'indeterminate') {
    return h('div', { ...attributes, role: 'progressbar', 'aria-busy': 'true', 'aria-valuemin': 0, 'aria-valuemax': 100 },
      label,
      h('div', { className: 'task-progress-track' })
    );
  }
  return h('div', attributes,
    label,
    h('progress', {
      className: 'task-progress-track',
      'aria-label': view.progressAriaLabel,
      value: view.value,
      max: 100
    })
  );
}

function recentTaskStatusProps(task) {
  const status = String(task?.status || '');
  if (status === 'failed') return { value: 'failed' };
  if (status === 'blocked') { const state = workSessionStateView(task); return { value: state.label.toLowerCase(), classOverride: state.pillClass }; }
  if (status === 'completed') return { value: 'completed' };
  if (status === 'running' || status === 'working') return { value: 'running' };
  if (status === 'validating') return { value: 'validating' };
  if (status === 'validation_failed') return { value: 'validation failed' };
  if (status === 'expired') return { value: 'expired' };
  if (status === 'inactive') return { value: 'inactive' };
  if (status === 'cancelled') return { value: 'cancelled' };
  if (['queued', 'planning', 'waiting_for_approval', 'waiting', 'settling'].includes(status)) return { value: 'open' };
  return { value: 'unknown' };
}
function statusLabel(status) { return String(status || 'open').replaceAll('_', ' '); }
function compactTaskSummary(value, maxLength = HOME_TASK_SUMMARY_MAX) {
  const text = String(value || '').replace(/\s+/g, ' ').trim();
  if (text.length <= maxLength) return text;
  const boundary = text.lastIndexOf(' ', maxLength - 1);
  const end = boundary >= Math.floor(maxLength * 0.65) ? boundary : maxLength - 1;
  return `${text.slice(0, end).trimEnd()}…`;
}
function pluralLabel(count, singular) { return Number(count) === 1 ? singular : `${singular}s`; }
