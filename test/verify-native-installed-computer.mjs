// Explicit installed Windows runner acceptance of the *packaged* native
// desktop service. Does not launch a standalone Node owner or test user apps.
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { runOwnedDispatchAcceptance, installedWindowFailureLine } from './fixtures/app-capture-dispatch-probe.mjs';
import { verifyNativeInstalledComputer } from './fixtures/native-owned-all-effects.mjs';

if (process.platform !== 'win32' || process.env.GITHUB_ACTIONS !== 'true'
    || process.env.RELAI_NATIVE_INSTALLED_COMPUTER_TEST !== '1') {
  throw new Error('Owned Windows native computer smoke requires the hosted installed test gate.');
}
const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
process.chdir(root);
const scratch = process.env.RELAI_NATIVE_INSTALLED_SCRATCH;
const token = process.env.RELAI_NATIVE_INSTALLED_TOKEN;
const workspace = process.env.RELAI_NATIVE_INSTALLED_WORKSPACE;
if (!scratch || !token || !workspace || !/^[A-Za-z0-9_-]{1,64}$/.test(workspace)) {
  throw new Error('Installed native computer fixture is missing a bounded owner input.');
}
try {
  const result = await runOwnedDispatchAcceptance(root, scratch, {
    port: 3333, token, workspace, nativeTargetsOnly: true
  });
  if (result?.appOwnedHttp !== true || result?.osInput !== false) {
    throw new Error('Installed computer proof did not use the app-owned HTTP service.');
  }
  process.stdout.write('RELAI_WINDOWS_INSTALLED_NATIVE_COMPUTER=owned-screenshot+observe approve-revoke rust-route\n');
  const effects = await verifyNativeInstalledComputer({
    scratch, port:3333, token, workspace, built: result.built
  });
  if (effects.verified.length !== 15 || effects.osInput !== true) {
    throw new Error('Installed native computer fixture did not prove all 15 bindings.');
  }
  process.stdout.write('RELAI_WINDOWS_INSTALLED_NATIVE_COMPUTER=all-15-verified actual-native-effects\n');
} catch (error) {
  console.error(installedWindowFailureLine(error));
  // The native result and token are never logged; keep a bounded failure
  // label so GitHub Actions identifies the first failed assertion.
  console.error('Native installed effect failure: ' + String(error?.message || 'unknown').slice(0, 220));
  process.exitCode = 1;
}
