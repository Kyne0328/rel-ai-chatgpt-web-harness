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
    if (value !== 'healthy' || !visible(count) ||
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
  let checkingPrivacy = false;
  let waiting = false;
  const rendered = () => checkingPrivacy ? privacyReady() : projectsReady();
  const observer = new MutationObserver(() => {
    if (waiting || !rendered()) return;
    waiting = true;
    requestAnimationFrame(() => requestAnimationFrame(() => {
      waiting = false;
      const value = rendered();
      if (!value || document.visibilityState !== 'visible') return;
      if (!checkingPrivacy) {
        checkingPrivacy = true;
        location.hash = '#settings/privacy';
        return;
      }
      observer.disconnect();
      document.title = 'relai-native-smoke:healthy:1';
    }));
  });
  observer.observe(document, { childList: true, attributes: true, subtree: true, characterData: true });
})();
