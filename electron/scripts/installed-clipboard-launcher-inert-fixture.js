// This synthetic Main never loads the desktop, a real profile, or Clipboard.
import { app } from 'electron';
import { isAbsolute } from 'node:path';
import { verifyInertElectronDirectionalClaim } from '../../test/fixtures/installed-clipboard-launcher-claim.mjs';

// These finite statuses are read by the inert Rust test only. No child output,
// paths, receipts, identities or pipe names are given to the test log.
const status = Object.freeze({
  'entry-guard': 70,
  'app-setup': 71,
  'runtime-pin': 72,
  'before-verifier': 73,
  'verifier-spawn': 74,
  'verifier-receipt': 75,
  'pipe-connect': 76,
  'pipe-connected': 77,
  'pipe-error': 78,
  'inert-retirement': 79,
  'ordinary-stdout': 80,
  'inert-role-layout': 81,
  'inherited-stdin-access': 82,
  'inherited-stdin-shape': 83,
  'inherited-stdin-not-live': 84,
  'inherited-stdin-selected': 85,
  'inert-backend-measure': 86
});
let stage = 'entry-guard';
const root = process.env.REL_AI_STOCK_CLAIM_INERT_ROOT;
try {
  if (process.platform !== 'win32' || process.type !== 'browser' || !root || !isAbsolute(root)) {
    throw new Error('Invalid inert Main.');
  }
  stage = 'app-setup';
  app.disableHardwareAcceleration();
  app.commandLine.appendSwitch('disable-background-networking');
  app.setPath('userData', root);
  stage = 'runtime-pin';
  await verifyInertElectronDirectionalClaim(value => { stage = value; });
  app.exit(0);
} catch {
  app.exit(status[stage] ?? 1);
}
