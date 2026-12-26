// Native device command and policy operations shared by the authenticated dashboard.
import { readConfig } from '../config.js';
import { updateDeviceAccess } from '../configEditor.js';
import { machineWorkDirectory } from '../generalMachineScope.js';
import { callTool } from '../tools/callTool.js';
import { closeNativeDeviceConnections } from '../deviceNativeBridge.js';

export function getDeviceSettings() {
  const config = readConfig();
  return {
    ok: true, deviceAccess: config.deviceAccess, machineAccess: config.machineAccess,
    generalWorkDirectory: machineWorkDirectory(config)
  };
}

export function applyDeviceSettings(body) {
  updateDeviceAccess(readConfig(), body);
  closeNativeDeviceConnections();
  return getDeviceSettings();
}

export async function dispatchDeviceAction(body) {
  if (!body || typeof body !== 'object' || Array.isArray(body)) {
    throw new Error('Device action body must be an object.');
  }
  const { kind, ...args } = body;
  const tool = kind === 'serial' ? 'relai_serial' : kind === 'ssh' ? 'relai_ssh' : '';
  if (!tool) throw new Error('Unknown device kind.');
  return callTool(tool, args, { principal: 'local:trusted', trackTaskActivity: false });
}
