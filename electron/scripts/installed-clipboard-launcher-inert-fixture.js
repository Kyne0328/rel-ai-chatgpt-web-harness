// This synthetic Main never loads the desktop, a real profile, or Clipboard.
import { app } from 'electron';
import { isAbsolute } from 'node:path';
import { verifyInertElectronDirectionalClaim } from '../../test/fixtures/installed-clipboard-launcher-claim.mjs';

const root = process.env.REL_AI_STOCK_CLAIM_INERT_ROOT;
if (process.platform !== 'win32' || process.type !== 'browser' || !root || !isAbsolute(root)) {
  app.exit(1);
} else {
  app.disableHardwareAcceleration();
  app.commandLine.appendSwitch('disable-background-networking');
  app.setPath('userData', root);
  try {
    await verifyInertElectronDirectionalClaim();
    app.exit(0);
  } catch {
    app.exit(1);
  }
}
