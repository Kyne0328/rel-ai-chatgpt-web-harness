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
  let phase = 'projects';
  let waiting = false;
  const rendered = () => phase === 'projects' ? projectsReady() : phase === 'privacy' ? privacyReady() : systemGitReady();
  const observer = new MutationObserver(() => {
    if (waiting || !rendered()) return;
    waiting = true;
    requestAnimationFrame(() => requestAnimationFrame(() => {
      waiting = false;
      const value = rendered();
      if (!value || document.visibilityState !== 'visible') return;
      if (phase === 'projects') {
        phase = 'privacy';
        location.hash = '#settings/privacy';
        return;
      }
      if (phase === 'privacy') {
        phase = 'git';
        location.hash = '#diagnostics';
        return;
      }
      observer.disconnect();
      document.title = 'relai-native-smoke:healthy:1:git=' + value;
    }));
  });
  observer.observe(document, { childList: true, attributes: true, subtree: true, characterData: true });
})();
