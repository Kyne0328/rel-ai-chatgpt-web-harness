import fs from 'node:fs';
import path from 'node:path';
import { exerciseTooltipCoverage } from './tooltip-coverage.js';
import { exerciseSharedControlCoverage } from './shared-control-coverage.js';
import { UIUX_ROUTE_COVERAGE, UIUX_MANUAL_CHECKS } from '../../helpers/uiux-coverage-manifest.mjs';

export async function exerciseUIUXCoverage({ win, axePath, screenshotDir, auditAccessibility, waitFor, waitForCapturePaint }) {
  const routes = [];
  const extensionTabs = [];
  const accessibility = [];
  // This window has a fresh test-only profile. No real feature setting or
  // extension catalog is changed, and mutation endpoints are never invoked.
  await win.webContents.executeJavaScript(`(() => {
    window.__coverageOriginalFetch = window.fetch;
    window.__coverageOriginalDesktop = window.relaiDesktop;
    window.__coverageDeviceMutationAttempts = 0;
    const installed = [
      { id: 'fixture.long-skill-identifier-for-reflow-and-unicode-測試', name: 'Fixture skill with a long readable title and similarly named release-final-v2-2026-10-29-測試', version: '1.0.0', kind: 'skill', ready: true, description: 'Synthetic local coverage fixture with a long, readable description that should wrap without pushing its actions out of view. '.repeat(3), permissions: [], publisher: 'Fixture publisher — Équipe de qualité' },
      { id: 'fixture.command', name: 'Fixture command', version: '1.0.0', kind: 'cli', ready: false, missingCommands: ['fixture-command'], description: 'Setup-needed fixture.', permissions: [] }
    ];
    // Seed logs before any coverage route mounts, so the application's normal
    // history cache sees the synthetic dataset from its first coverage read.
    const longPath = 'C:/Users/Example/Documents/' + 'projects-with-long-descriptive-names/'.repeat(12) + 'final-release-v12';
    const stressfulSummaries = [
      'Compare release-final-v12-candidate-a.patch with release-final-v12-candidate-b.patch and preserve both full filenames.',
      'A long command output summary with no convenient breaks: ' + '0123456789abcdef'.repeat(16),
      'Multi-language project review — 測試 — résumé — اختبار — emoji 🛠️ — names must remain readable.',
      'Output includes literal <components> & markup-looking text without being parsed as HTML.'
    ];
    const entries = Array.from({ length: 160 }, (_, index) => ({
      id: 'coverage-' + index,
      timestamp: new Date(Date.now() - index * 1000).toISOString(),
      tool: 'relai_read', status: 'completed',
      workspace: index < stressfulSummaries.length ? longPath : 'coverage-only',
      summary: index < stressfulSummaries.length ? stressfulSummaries[index] : 'Keyboard coverage event ' + index
    }));
    window.fetch = (...args) => {
      const pathname = new URL(args[0]?.url ?? String(args[0]), location.href).pathname;
      const method = String(args[1]?.method ?? args[0]?.method ?? 'GET').toUpperCase();
      // Exercise the real fixture configuration read, but never let this
      // browser coverage save permissions or send an action to a device.
      if (pathname.startsWith('/api/devices/') || (pathname === '/api/devices' && method !== 'GET')) {
        window.__coverageDeviceMutationAttempts++;
        return Promise.reject(new Error('Device mutations are disabled in the coverage fixture.'));
      }
      if (String(args[0]).includes('/api/logs')) return Promise.resolve(new Response(JSON.stringify({ ok: true, entries, page: { hasMore: false } }), { status: 200, headers: { 'Content-Type': 'application/json' } }));
      if (String(args[0]).includes('/api/extensions')) return Promise.resolve(new Response(JSON.stringify({ ok: true, installed, catalog: installed.map(entry => ({ ...entry, installed: true, updateAvailable: false })), sources: [], installRoot: 'C:/fixture/extensions' }), { status: 200, headers: { 'Content-Type': 'application/json' } }));
      return window.__coverageOriginalFetch(...args);
    };
    delete window.relaiDesktop;
    localStorage.setItem('relai_developer_options_unlocked', '1');
    window.dispatchEvent(new Event('relai:developer-options-change'));
    localStorage.setItem('relai_developer_feature_extensions_enabled', '1');
    window.dispatchEvent(new CustomEvent('relai:developer-feature-change', { detail: { feature: 'extensions', enabled: true } }));
  })()`);
  try {
    for (const theme of ['dark', 'light']) {
      for (const viewport of [{ name: 'desktop', width: 1180, height: 760, zoom: 1 }, { name: 'reflow-320', width: 1280, height: 900, zoom: 4 }]) {
        await win.webContents.setZoomFactor(viewport.zoom);
        win.setContentSize(viewport.width, viewport.height);
        for (const route of UIUX_ROUTE_COVERAGE) {
          await win.webContents.executeJavaScript(`(() => { document.documentElement.dataset.theme = ${JSON.stringify(theme)}; location.hash = ${JSON.stringify('#' + route.route)}; })()`);
          await waitFor(win, `document.querySelector(${JSON.stringify(route.region)}) && !document.querySelector('.settings-loading, .extensions-loading-skeleton')`);
          await waitForCapturePaint(win);
          // Measure settled theme/route colors, not intermediate CSS transition frames.
          await win.webContents.executeJavaScript(`Promise.all(document.getAnimations().filter(animation => animation instanceof CSSTransition).map(animation => animation.finished.catch(() => {})))`);
          const result = await win.webContents.executeJavaScript(`(() => {
            const region = document.querySelector(${JSON.stringify(route.region)});
            const title = document.getElementById('pageTitle');
            const quick = document.getElementById('commandPaletteBtn');
            const overflow = [...document.querySelectorAll('main *')].filter(element => {
              const rect = element.getBoundingClientRect();
              return rect.width > 0 && (rect.right > innerWidth + 2 || rect.left < -2) && getComputedStyle(element).position !== 'fixed';
            }).slice(0, 8).map(element => ({ tag: element.tagName, className: String(element.className), width: element.getBoundingClientRect().width }));
            return { hash: location.hash, title: title?.textContent.trim(), viewportWidth: innerWidth, viewportHeight: innerHeight,
              horizontalOverflow: document.documentElement.scrollWidth > document.documentElement.clientWidth + 1,
              regionHasContent: Boolean(region?.textContent.trim()),
              duplicatePageHeading: [...(region?.querySelectorAll('h1, h2, h3') || [])].some(heading => heading.textContent.trim() === title?.textContent.trim()),
              quickNavigationName: quick?.getAttribute('aria-label') || '', overflow };
          })()`);
          const screenshot = path.join(screenshotDir, `coverage-${route.route.replaceAll('/', '-')}-${theme}-${viewport.name}.png`);
          fs.writeFileSync(screenshot, (await win.webContents.capturePage()).toPNG());
          routes.push({ route: route.route, theme, viewport: viewport.name, screenshot, ...result });
          // Audit every route in both themes. Reflow is measured separately so
          // axe is not mistaken for a substitute for geometry or manual checks.
          if (viewport.name === 'desktop') accessibility.push(await auditAccessibility(win, axePath, `${route.route}:${theme}`));
        }
        await win.webContents.executeJavaScript(`location.hash = '#extensions'`);
        await waitFor(win, `document.querySelector('[data-extension-tab="installed"]')`);
        for (const tab of ['installed', 'discover', 'advanced']) {
          await win.webContents.executeJavaScript(`document.querySelector('[data-extension-tab="${tab}"]').click()`);
          await waitFor(win, `document.querySelector('[data-extension-tab="${tab}"][aria-selected="true"]') && document.getElementById('extensions-panel-${tab}')`);
          await waitForCapturePaint(win);
          extensionTabs.push(await win.webContents.executeJavaScript(`({ tab: ${JSON.stringify(tab)}, theme: ${JSON.stringify(theme)}, viewport: ${JSON.stringify(viewport.name)}, horizontalOverflow: document.documentElement.scrollWidth > document.documentElement.clientWidth + 1, panelPresent: Boolean(document.getElementById('extensions-panel-${tab}')) })`));
          if (viewport.name === 'desktop') accessibility.push(await auditAccessibility(win, axePath, `extensions/${tab}:${theme}`));
          if (tab === 'advanced') {
            await win.webContents.executeJavaScript(`document.querySelector('[data-extension-advanced="developer"]').click()`);
            await waitFor(win, `document.querySelector('[data-extension-advanced="developer"][aria-pressed="true"]') && document.getElementById('extensions-panel-developer')`);
            if (viewport.name === 'desktop') accessibility.push(await auditAccessibility(win, axePath, `extensions/developer:${theme}`));
          }
        }
      }
    }
    const extensionSelection = await exerciseExtensionSelection(win, waitFor);
    const devices = await exerciseDevicePermissions(win, waitFor);
    const navigation = await exerciseNarrowNavigation(win, waitFor, waitForCapturePaint);
    const textSpacing = await exerciseTextSpacing(win, waitFor, waitForCapturePaint);
    const tooltipCoverage = await exerciseTooltipCoverage({ win, waitFor, waitForCapturePaint });
    const activityKeyboard = await exerciseActivityKeyboard(win, waitFor);
    const sharedControls = await exerciseSharedControlCoverage({ win, waitFor, waitForCapturePaint, screenshotDir });
    const deviceMutationAttempts = await win.webContents.executeJavaScript('window.__coverageDeviceMutationAttempts');
    return { routes, extensionTabs, extensionSelection, devices, deviceMutationAttempts, navigation, textSpacing, activityKeyboard, tooltipCoverage, sharedControls, accessibility, manual: UIUX_MANUAL_CHECKS,
      runtime: { electron: process.versions.electron, chrome: process.versions.chrome, node: process.versions.node, platform: process.platform, arch: process.arch } };
  } finally {
    await win.webContents.executeJavaScript(`(() => { window.fetch = window.__coverageOriginalFetch; window.relaiDesktop = window.__coverageOriginalDesktop; delete window.__coverageOriginalFetch; delete window.__coverageOriginalDesktop; delete window.__coverageDeviceMutationAttempts; })()`);
  }
}

async function exerciseExtensionSelection(win, waitFor) {
  await win.webContents.setZoomFactor(1);
  win.setSize(1180, 760);
  await win.webContents.executeJavaScript(`document.querySelector('[data-extension-tab="installed"]').click()`);
  await waitFor(win, `document.querySelector('.extensions-search-input')`);
  const before = await win.webContents.executeJavaScript(`(() => {
    const search = document.querySelector('.extensions-search-input');
    const name = search.getAttribute('aria-label') || [...(search.labels || [])].map(label => label.textContent.trim()).join(' ');
    const skills = [...document.querySelectorAll('.extensions-filter-pill')].find(button => button.textContent.trim() === 'Skills');
    skills?.click();
    return { name, skillsPresent: Boolean(skills) };
  })()`);
  await waitFor(win, `[...document.querySelectorAll('.extensions-filter-pill')].find(button => button.textContent.trim() === 'Skills')?.getAttribute('aria-pressed') === 'true'`);
  await win.webContents.executeJavaScript(`[...document.querySelectorAll('.extensions-filter-pill')].find(button => button.textContent.trim() === 'Skills').click()`);
  await waitFor(win, `[...document.querySelectorAll('.extensions-filter-pill')].find(button => button.textContent.trim() === 'All types')?.getAttribute('aria-pressed') === 'true'`);
  await win.webContents.executeJavaScript(`(() => { const search = document.querySelector('.extensions-search-input'); Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set.call(search, 'fixture'); search.dispatchEvent(new Event('input', { bubbles: true })); })()`);
  await waitFor(win, `document.querySelector('.extensions-search-input')?.value === 'fixture'`);
  const afterName = await win.webContents.executeJavaScript(`(() => { const search = document.querySelector('.extensions-search-input'); return search.getAttribute('aria-label') || [...(search.labels || [])].map(label => label.textContent.trim()).join(' '); })()`);
  await win.webContents.executeJavaScript(`document.querySelector('[data-extension-tab="advanced"]').click()`);
  await waitFor(win, `document.querySelector('[data-extension-tab="advanced"][aria-selected="true"]')`);
  await win.webContents.executeJavaScript(`document.querySelector('[data-extension-advanced="developer"]').click()`);
  await waitFor(win, `document.querySelector('input[type="radio"]')`);
  const radiosBefore = await win.webContents.executeJavaScript(`(() => { const radios = [...document.querySelectorAll('input[type="radio"]')]; (radios.find(input => input.checked) || radios[0]).focus(); return radios.map(input => ({ value: input.value, checked: input.checked })); })()`);
  win.webContents.sendInputEvent({ type: 'keyDown', keyCode: 'Right' });
  win.webContents.sendInputEvent({ type: 'keyUp', keyCode: 'Right' });
  const selectedBefore = radiosBefore.find(input => input.checked)?.value;
  await waitFor(win, `document.activeElement?.matches('input[type="radio"]') && document.activeElement.checked && document.activeElement.value !== ${JSON.stringify(selectedBefore)}`);
  const radiosAfter = await win.webContents.executeJavaScript(`[...document.querySelectorAll('input[type="radio"]')].map(input => ({ value: input.value, checked: input.checked }))`);
  return { before, afterName, toggledBackToAll: true, radiosBefore, radiosAfter };
}

async function exerciseDevicePermissions(win, waitFor) {
  await win.webContents.executeJavaScript(`location.hash = '#devices?workspace=fixture&host=fixture.invalid&token=synthetic-marker'`);
  // Devices is projectless and must not accept URL inputs. The fixture
  // directory only appears after the real local settings GET.
  await waitFor(win, `location.hash === '#devices' && document.querySelector('[data-devices-react] form .device-help code')?.textContent.trim()`);
  await win.webContents.executeJavaScript(`(() => {
    const region = document.querySelector('[data-devices-react]');
    const open = region.querySelector('button[aria-expanded="false"]');
    if (!open || region.querySelector('.device-terminal, #device-port, #device-host')) {
      throw new Error('Device permissions must not initialize the manual console.');
    }
    open.click();
  })()`);
  await waitFor(win, `document.querySelector('[data-devices-react] .device-terminal .xterm')`);
  const readState = `(() => {
    const region = document.querySelector('[data-devices-react]');
    const button = label => [...region.querySelectorAll('button')].find(item => item.textContent.trim() === label);
    const control = id => region.querySelector('#' + id);
    return {
      serialSelected: button('USB / serial')?.getAttribute('aria-pressed') === 'true',
      sshSelected: button('SSH')?.getAttribute('aria-pressed') === 'true',
      serialField: control('device-port')?.labels[0]?.textContent.trim() || null,
      sshField: control('device-host')?.labels[0]?.textContent.trim() || null,
      endpointEntered: Boolean(control('device-port')?.value || control('device-host')?.value),
      scanDisabled: button('Scan ports')?.disabled ?? null,
      connectDisabled: button('Connect')?.disabled === true,
      captureOff: [...region.querySelectorAll('label')].some(label =>
        label.textContent.includes('Save received console bytes') && label.control?.checked === false),
      inactive: region.querySelector('.device-state')?.textContent.trim() === 'No active session'
    };
  })()`;
  const enterEndpoint = (id, value) => win.webContents.executeJavaScript(`(() => {
    const input = document.getElementById(${JSON.stringify(id)});
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set.call(input, ${JSON.stringify(value)});
    input.dispatchEvent(new Event('input', { bubbles: true }));
  })()`);
  await enterEndpoint('device-port', 'fixture-serial');
  const serial = await win.webContents.executeJavaScript(readState);
  await win.webContents.executeJavaScript(`[...document.querySelectorAll('[data-devices-react] button')].find(button => button.textContent.trim() === 'SSH').click()`);
  await waitFor(win, `document.getElementById('device-host')`);
  await enterEndpoint('device-host', 'fixture.invalid');
  const ssh = await win.webContents.executeJavaScript(readState);
  return { serial, ssh };
}

async function exerciseNarrowNavigation(win, waitFor, waitForCapturePaint) {
  const results = [];
  for (const width of [320, 375, 760, 761, 980]) {
    await win.webContents.setZoomFactor(2);
    win.setContentSize(width * 2, 900);
    await win.webContents.executeJavaScript(`location.hash = '#tasks'`);
    await waitFor(win, `document.querySelector('[data-sessions-react]')`);
    await waitForCapturePaint(win);
    // Developer-only Tools is covered by the route sweep, not the standard navigation checks.
    for (const route of UIUX_ROUTE_COVERAGE.filter(item => ['devices', 'processes', 'diagnostics', 'usage'].includes(item.route) || item.route.startsWith('settings'))) {
      if (route.route.startsWith('settings/') || route.route === 'devices') {
        await win.webContents.executeJavaScript(`(() => {
          for (const details of document.querySelectorAll('.mobile-nav details, .sidebar details')) details.open = true;
          const parent = [...document.querySelectorAll('nav a[href="#settings"]')].find(link => link.getBoundingClientRect().width > 0);
          parent?.click();
        })()`);
        await waitFor(win, `document.querySelector('[data-settings-react="preferences"]')`);
      }
      if (route.route === 'devices') {
        await win.webContents.executeJavaScript(`document.querySelector('[data-settings-page="privacy"]').click()`);
        await waitFor(win, `document.querySelector('[data-settings-react="privacy"] a[href="#devices"]')`);
      }
      const found = await win.webContents.executeJavaScript(`(() => {
        for (const details of document.querySelectorAll('.mobile-nav details, .sidebar details')) details.open = true;
        const links = [...document.querySelectorAll('nav a, .sidebar a, [data-settings-react="privacy"] a[href="#devices"]')].filter(link => link.getAttribute('href') === ${JSON.stringify('#' + route.route)});
        const link = links.find(item => { const rect = item.getBoundingClientRect(); return rect.width > 0 && rect.height > 0 && getComputedStyle(item).visibility !== 'hidden'; });
        if (!link) return false;
        link.focus(); link.click(); return true;
      })()`);
      if (found) await waitFor(win, `document.querySelector(${JSON.stringify(route.region)})`);
      results.push({ requestedWidth: width, route: route.route, found, actualWidth: await win.webContents.executeJavaScript('innerWidth'), quickNavigationName: await win.webContents.executeJavaScript(`document.getElementById('commandPaletteBtn')?.getAttribute('aria-label')`), shortcut: await win.webContents.executeJavaScript(`document.getElementById('commandPaletteBtn')?.getAttribute('aria-keyshortcuts')`) });
    }
  }
  return results;
}

async function exerciseTextSpacing(win, waitFor, waitForCapturePaint) {
  await win.webContents.setZoomFactor(2);
  win.setContentSize(640, 900);
  await win.webContents.executeJavaScript(`(() => {
    const style = document.createElement('style'); style.id = 'coverage-text-spacing';
    style.textContent = '* { line-height: 1.5 !important; letter-spacing: .12em !important; word-spacing: .16em !important; } p { margin-block-end: 2em !important; }';
    document.head.append(style);
  })()`);
  const results = [];
  try {
    for (const route of UIUX_ROUTE_COVERAGE.filter(item => ['tasks', 'workspaces', 'settings', 'extensions'].includes(item.route))) {
      await win.webContents.executeJavaScript(`location.hash = ${JSON.stringify('#' + route.route)}`);
      await waitFor(win, `document.querySelector(${JSON.stringify(route.region)})`);
      await waitForCapturePaint(win);
      results.push(await win.webContents.executeJavaScript(`({ route: ${JSON.stringify(route.route)}, viewportWidth: innerWidth, horizontalOverflow: document.documentElement.scrollWidth > document.documentElement.clientWidth + 1 })`));
    }
  } finally { await win.webContents.executeJavaScript(`document.getElementById('coverage-text-spacing')?.remove()`); }
  return results;
}

async function exerciseActivityKeyboard(win, waitFor) {
  await win.webContents.setZoomFactor(1);
  win.setContentSize(1180, 760);
  await win.webContents.executeJavaScript(`(() => {
    window.__activityCoverageFetch = window.fetch;
    const entries = Array.from({ length: 160 }, (_, index) => ({ id: 'coverage-' + index, timestamp: new Date(Date.now() - index * 1000).toISOString(), tool: 'relai_read', status: 'completed', workspace: 'coverage-only', summary: 'Keyboard coverage event ' + index }));
    window.fetch = async (...args) => {
      if (String(args[0]).includes('/api/logs')) return new Response(JSON.stringify({ ok: true, entries, page: { hasMore: false } }), { status: 200, headers: { 'Content-Type': 'application/json' } });
      const response = await window.__activityCoverageFetch(...args);
      if (!String(args[0]).includes('/api/dashboard/v10')) return response;
      const data = await response.json();
      data.auditTail = { ...(data.auditTail || {}), entries };
      return new Response(JSON.stringify(data), { status: response.status, headers: response.headers });
    };
    location.hash = '#activity?workspace=coverage-only';
    window.dispatchEvent(new CustomEvent('relai:dashboard-refresh'));
  })()`);
  try {
    await waitFor(win, `document.querySelector('.activity-table')?.getAttribute('aria-rowcount') === '161'`);
    const before = await win.webContents.executeJavaScript(`(() => {
      document.querySelector('.activity-row-trigger').focus();
      return { mountedRows: document.querySelectorAll('.activity-data-row').length, rowCount: Number(document.querySelector('.activity-table').getAttribute('aria-rowcount')) };
    })()`);
    const visited = [];
    for (let index = 0; index < 160; index += 1) {
      await waitFor(win, `Number(document.activeElement?.closest('.activity-data-row')?.getAttribute('aria-rowindex')) === ${index + 2}`);
      visited.push(await win.webContents.executeJavaScript(`Number(document.activeElement.closest('.activity-data-row').getAttribute('aria-rowindex'))`));
      if (index < 159) {
        win.webContents.sendInputEvent({ type: 'keyDown', keyCode: 'Down' });
        win.webContents.sendInputEvent({ type: 'keyUp', keyCode: 'Down' });
      }
    }
    for (const [key, rowIndex] of [['Home', 2], ['End', 161], ['PageUp', 151], ['PageDown', 161]]) {
      win.webContents.sendInputEvent({ type: 'keyDown', keyCode: key });
      win.webContents.sendInputEvent({ type: 'keyUp', keyCode: key });
      await waitFor(win, `Number(document.activeElement?.closest('.activity-data-row')?.getAttribute('aria-rowindex')) === ${rowIndex}`);
    }
    const focusedBeforeTick = await win.webContents.executeJavaScript(`document.activeElement.closest('.activity-data-row').dataset.activityEventId`);
    await win.webContents.executeJavaScript(`window.dispatchEvent(new CustomEvent('relai:clock-tick', { detail: { now: Date.now() + 1000 } }))`);
    const focusedAfterTick = await win.webContents.executeJavaScript(`document.activeElement?.closest('.activity-data-row')?.dataset.activityEventId`);
    // Retain the focused final row while pointer-scrolling elsewhere, then let
    // native Tab use that still-mounted origin before the blur releases it.
    await win.webContents.executeJavaScript(`(() => {
      window.__activityPinnedTrigger = document.activeElement;
      document.querySelector('.activity-list-pane').scrollTop = 0;
      const next = document.createElement('button');
      next.id = 'activity-coverage-next';
      next.textContent = 'Next fixture control';
      document.querySelector('.activity-table').after(next);
    })()`);
    await waitFor(win, `window.__activityPinnedTrigger?.isConnected && document.querySelector('.activity-list-pane').scrollTop === 0`);
    win.webContents.sendInputEvent({ type: 'keyDown', keyCode: 'Tab' });
    win.webContents.sendInputEvent({ type: 'keyUp', keyCode: 'Tab' });
    await waitFor(win, `document.activeElement?.id === 'activity-coverage-next'`);
    const offrangeTab = true;
    await win.webContents.executeJavaScript(`document.getElementById('activity-coverage-next').remove(); delete window.__activityPinnedTrigger;`);
    return { before, visited, focusedBeforeTick, focusedAfterTick, offrangeTab };
  } finally {
    await win.webContents.executeJavaScript(`(() => { window.fetch = window.__activityCoverageFetch; delete window.__activityCoverageFetch; })()`);
  }
}
