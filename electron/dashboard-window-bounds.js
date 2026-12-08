import fs from 'node:fs';
import { resolveResourcePath } from './resource-path.js';

const DASHBOARD_WINDOW_STATE_VERSION = 2;
// BrowserWindow's native minimum; the v2 placement policy lives in Rust.
const DASHBOARD_WINDOW_LIMITS = Object.freeze({ minWidth: 900, minHeight: 600 });
let placement;

function projectedBounds(raw, area, restore) {
  if (!placement) {
    const bytes = fs.readFileSync(resolveResourcePath('bin/relai-native/dashboard-placement/project.wasm'));
    const { exports } = new WebAssembly.Instance(new WebAssembly.Module(bytes));
    if (exports.abi_version() !== 1 || exports.coordinate.length !== 10) throw new Error('Incompatible dashboard placement WASM');
    placement = exports.coordinate;
  }
  const values = [area?.x, area?.y, area?.width, area?.height, raw.x, raw.y, raw.width, raw.height].map(Number);
  const at = index => placement(index, Number(restore), ...values);
  return { x:at(0), y:at(1), width:at(2), height:at(3) };
}

function defaultDashboardBounds(screenApi) {
  return projectedBounds({}, resolveWorkArea(screenApi, {}), false);
}

function restoreDashboardBounds(value, screenApi) {
  if (!value || Number(value.version) !== DASHBOARD_WINDOW_STATE_VERSION) {
    return defaultDashboardBounds(screenApi);
  }
  return projectedBounds(value, resolveWorkArea(screenApi, value), true);
}

function dashboardWindowState(win, screenApi) {
  const raw = readNormalBounds(win);
  return { version:DASHBOARD_WINDOW_STATE_VERSION, ...projectedBounds(raw, resolveWorkArea(screenApi, raw), true) };
}

function readNormalBounds(win) {
  if (!win) return {};
  try {
    if (typeof win.getNormalBounds === 'function') return win.getNormalBounds();
  } catch { /* fall back to current bounds */ }
  return typeof win.getBounds === 'function' ? win.getBounds() : {};
}

function resolveWorkArea(screenApi, bounds) {
  let display = null;
  try {
    if (screenApi && typeof screenApi.getDisplayMatching === 'function' && hasPosition(bounds)) {
      display = screenApi.getDisplayMatching(bounds);
    }
    if (!display && screenApi && typeof screenApi.getPrimaryDisplay === 'function') display = screenApi.getPrimaryDisplay();
  } catch { /* use fallback work area */ }
  const area = display?.workArea;
  if (area && positive(area.width) && positive(area.height)) {
    return area;
  }
  const size = display?.workAreaSize;
  if (size && positive(size.width) && positive(size.height)) {
    return { x: 0, y: 0, width: Number(size.width), height: Number(size.height) };
  }
  return null;
}

function hasPosition(value) {
  return Number.isFinite(Number(value?.x)) && Number.isFinite(Number(value?.y));
}

function positive(value) {
  return Number.isFinite(Number(value)) && Number(value) > 0;
}

export { DASHBOARD_WINDOW_LIMITS, DASHBOARD_WINDOW_STATE_VERSION, dashboardWindowState, defaultDashboardBounds, restoreDashboardBounds };
