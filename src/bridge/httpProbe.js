import { readConnectionProfile } from "../connectionProfile.js";
import { nativeHttpHealthAvailable, projectNativeHttpHealth } from "../nativeOrdinaryRead.js";
import { clampNumber } from "./limits.js";

const MAX_REDIRECTS = 5;
const TITLE_SAMPLE_BYTES = 64 * 1024;
// Even a title made entirely of JSON-escaped control characters fits the
// shared native response bound at this input size.
const NATIVE_HEALTH_BYTES = 20 * 1024;

function localConnectionTarget() {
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

function resolveLocalRouteTarget(rawRoute) {
  const route = String(rawRoute || "").trim();
  if (!route) throw new Error('relai_validate action "http" requires route.');
  if (!route.startsWith("/") || route.startsWith("//")) {
    throw new Error('relai_validate action "http" route must be a local path beginning with one \'/\'; absolute and protocol-relative URLs are not accepted.');
  }
  const { baseUrl, configuredLoopback } = localConnectionTarget();
  const base = new URL(baseUrl);
  const target = new URL(route, base);
  if (target.origin !== base.origin) {
    throw new Error('relai_validate action "http" route must resolve to the configured local Rel.AI origin.');
  }
  return { target: target.toString(), configuredLoopback };
}

async function probeHttpTarget(workspace, config, target, args, requested, context, configuredLoopback) {
  const controller = new AbortController();
  const timeoutMs = clampNumber(args.timeoutMs, 1000, 600000, 30000);
  const timer = setTimeout(() => controller.abort(), timeoutMs);
  try {
    const allowedOrigin = new URL(target).origin;
    let current = target;
    let response;
    let followedRedirect = false;
    for (let redirects = 0; redirects <= MAX_REDIRECTS; redirects += 1) {
      response = await fetch(current, { signal: controller.signal, redirect: 'manual' });
      const location = response.headers.get('location');
      if (response.status < 300 || response.status >= 400 || !location) break;
      if (redirects === MAX_REDIRECTS) throw new Error(`HTTP probe exceeded ${MAX_REDIRECTS} redirects.`);
      const next = new URL(location, current);
      if (next.origin !== allowedOrigin) throw new Error('HTTP probe refused a redirect outside the configured local Rel.AI origin.');
      followedRedirect = true;
      current = next.toString();
    }
    // Event streams intentionally never finish. A successful HTTP response
    // already proves reachability; do not wait for an endless body to close.
    const contentType = response.headers.get('content-type') || '';
    const streaming = /^text\/event-stream\b/i.test(contentType);
    const summary = streaming ? { bytes: 0, sample: Buffer.alloc(0) } : await readResponseSummary(response);
    if (streaming) void response.body?.cancel().catch(() => {});
    // The host retains the original network and redirect policy. Only the
    // complete body of the ordinary local health response goes to Rust.
    const encoding = response.headers.get('content-encoding') || '';
    const selected = args.route === '/health' && configuredLoopback && !followedRedirect
      && response.ok && response.status === 200 && response.url === target
      && !response.headers.has('location') && /^application\/json(?:\s*;|$)/i.test(contentType)
      && (encoding === '' || /^identity$/i.test(encoding))
      && summary.bytes > 0 && summary.bytes <= NATIVE_HEALTH_BYTES && summary.bytes === summary.sample.length
      && !workspace.directFilesystem && !context.workspaceOverride
      && Object.hasOwn(config?.workspaces || {}, workspace.alias)
      && nativeHttpHealthAvailable(config, context);
    const projection = selected ? await projectNativeHttpHealth(summary.sample, config, {
      ...context,
      signal: context.signal ? AbortSignal.any([controller.signal, context.signal]) : controller.signal
    })
      : projectLegacyResponseSummary(summary);
    return {
      ok: response.ok,
      workspace: workspace.alias,
      ...requested,
      reachable: true,
      statusCode: response.status,
      finalUrl: response.url || current,
      responseBytes: projection.responseBytes,
      title: projection.title
    };
  } catch (error) {
    return {
      ok: false,
      workspace: workspace.alias,
      ...requested,
      reachable: false,
      error: error instanceof Error ? error.message : String(error)
    };
  } finally {
    clearTimeout(timer);
  }
}

async function readResponseSummary(response) {
  if (!response.body) return { bytes: 0, sample: Buffer.alloc(0) };
  const reader = response.body.getReader();
  const chunks = [];
  let bytes = 0;
  let sampledBytes = 0;
  while (true) {
    const { done, value } = await reader.read();
    if (done) break;
    const chunk = Buffer.from(value);
    bytes += chunk.length;
    if (sampledBytes >= TITLE_SAMPLE_BYTES) continue;
    const retained = chunk.subarray(0, TITLE_SAMPLE_BYTES - sampledBytes);
    chunks.push(retained);
    sampledBytes += retained.length;
  }
  return { bytes, sample: Buffer.concat(chunks, sampledBytes) };
}

function projectLegacyResponseSummary(summary) {
  const text = summary.sample.toString('utf8');
  const title = ((text.match(/<title[^>]*>([^<]*)<\/title>/i) || [])[1] || '');
  return { responseBytes: summary.bytes, title };
}

async function relaiHttpProbe(workspace, config, args = {}, context = {}) {
  const route = String(args.route || "").trim();
  const { target, configuredLoopback } = resolveLocalRouteTarget(route);
  return probeHttpTarget(workspace, config, target, args, { route }, context, configuredLoopback);
}

export { relaiHttpProbe };
