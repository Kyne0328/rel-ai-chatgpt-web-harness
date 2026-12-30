(() => {
  if (window !== window.top || !window.relaiNative) return;
  const visible = el => el && el.getClientRects().length > 0 &&
    getComputedStyle(el).visibility === 'visible';
  const projectsReady = () => {
    const app = document.querySelector('[data-react-dashboard-ready="true"]');
    const el = app?.querySelector('[data-relai-config-health]');
    if (!visible(el) || !el.textContent.trim()) return null;
    const value = el.getAttribute('data-relai-config-health');
    const count = el.nextElementSibling;
    const project = app?.querySelector('[data-relai-project-name]');
    const access = app?.querySelector('[aria-label="File access"] p');
    if (value !== 'healthy' || !visible(access) || access.textContent.trim() !== 'Access outside projects: On' || !visible(count) ||
        count.textContent.trim() !== '1 configured project' ||
        !visible(project) || project.textContent.trim() !== 'smoke') return null;
    return 'healthy:1';
  };
  const privacyReady = () => {
    const app = document.querySelector('[data-react-dashboard-ready="true"]');
    const options = [
      ['directFilesystem', 'On'],
      ['computerControl', 'Off'],
      ['diagnosticTelemetry', 'Off']
    ];
    return options.every(([name, value]) => {
      const item = app?.querySelector(`[data-relai-privacy-choice="${name}"]`);
      return visible(item) && item.textContent.trim() === value;
    });
  };
  const systemGitReady = () => {
    const card = document.querySelector('[data-diagnostics-react] [data-relai-native-check="git-cli"]');
    const detail = card?.querySelector('.system-check-detail');
    if (!visible(card) || !visible(detail)) return null;
    const state = card.getAttribute('data-relai-native-check-status');
    if (state === 'Passed' && /^git version [0-9]+\.[0-9]+\.[0-9]+(?:\.(?:rc)?[0-9]+)?$/.test(detail.textContent.trim())) return 'passed';
    if (state === 'Unsupported' && detail.textContent.includes('not supported')) return 'unsupported';
    return null;
  };
  // The isolated smoke binary deliberately has no installed service. A
  // confirmed unavailability must render, not an enabled first-run action.
  const connectionReady = () => {
    const page = document.querySelector('[data-settings-react="connection"]');
    return visible(page?.querySelector('[data-native-home-connection-service-state="unsupported"]')) &&
      !page.querySelector('[data-native-home-connection-service-action], input') &&
      (!window.relaiNative.desktopInfo.primaryKeyMenu || page.textContent.includes('Connection Settings'));
  };
  const preferencesReady = () => visible(document.querySelector(
    '[data-settings-react="preferences"] [role="radiogroup"] [role="radio"][aria-checked="true"]'
  ));
  const aboutReady = () => {
    const about = document.querySelector('[data-settings-react="about"] .about-product');
    const version = window.relaiNative.desktopInfo.version;
    return visible(about) && version && about.textContent.includes('v' + version);
  };
  const checks = [
    ['#workspaces', projectsReady],
    ['#settings/privacy', privacyReady],
    ['#settings/connection', connectionReady],
    ['#settings', preferencesReady],
    ['#settings/about', aboutReady],
    ['#diagnostics', systemGitReady]
  ];
  let phase = 0;
  let waiting = false;
  const rendered = () => checks[phase][1]();
  const observer = new MutationObserver(() => {
    if (waiting || !rendered()) return;
    waiting = true;
    requestAnimationFrame(() => requestAnimationFrame(() => {
      waiting = false;
      const value = rendered();
      if (!value || document.visibilityState !== 'visible') return;
      if (phase + 1 < checks.length) {
        phase++;
        location.hash = checks[phase][0];
        return;
      }
      observer.disconnect();
      document.title = 'relai-native-smoke:healthy:1:git=' + value;
    }));
  });
  observer.observe(document, { childList: true, attributes: true, subtree: true, characterData: true });
})();
