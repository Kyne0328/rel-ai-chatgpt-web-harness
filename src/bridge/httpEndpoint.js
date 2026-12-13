// Only the saved service profile and the original local defaults select the target.
import { readConnectionProfile } from "../connectionProfile.js";

export function localConnectionTarget() {
  let host = "127.0.0.1";
  let port = Number(process.env.REL_AI_MCP_PORT || 3333);
  let configuredLoopback = false;
  try {
    const profile = readConnectionProfile();
    host = profile.host || host;
    port = Number(profile.port || port || 3333);
    configuredLoopback = profile.host === "127.0.0.1" &&
      Number.isInteger(profile.port) && profile.port > 0 && profile.port <= 65535;
  } catch {}
  if (host === "0.0.0.0") host = "127.0.0.1";
  return { baseUrl: `http://${host}:${port || 3333}`, configuredLoopback };
}
