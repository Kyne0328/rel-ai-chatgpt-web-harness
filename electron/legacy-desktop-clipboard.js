// Kept only for Electron roles that still own the MCP Clipboard effect.
export function createLegacyDesktopClipboard(clipboard, assertSize, platform) {
  if (!clipboard || typeof clipboard.readText !== 'function' || typeof clipboard.writeText !== 'function') {
    throw new TypeError('Structured desktop operations require Electron clipboard APIs.');
  }
  return async (payload, { signal } = {}) => {
    const action = String(payload.action || '').trim();
    switch (action) {
      case 'clipboard_read': {
        signal?.throwIfAborted();
        const text = String((await clipboard.readText()) || '');
        signal?.throwIfAborted();
        assertSize(text);
        return { ok: true, platform, text };
      }
      case 'clipboard_write': {
        if (typeof payload.text !== 'string') throw new Error('Clipboard text must be a string.');
        const text = payload.text.replaceAll('\u0000', '');
        assertSize(text);
        clipboard.writeText(text);
        return { ok: true, platform };
      }
      default:
        throw new Error(`Unsupported native desktop action: ${action || '(missing)'}.`);
    }
  };
}
