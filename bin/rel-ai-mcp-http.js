#!/usr/bin/env node
import net from 'node:net';
import { Command, InvalidArgumentError } from 'commander';
import {
  classifyHttpShutdownOwnerSteps, registerHttpCliShutdownSignals, recordHttpCliShutdownProgress
} from '../src/http/close-server.js';
// relai-package: legacy-local-setup begin
import { initializePlainLocalHttpSetup } from '../src/localSetupOwner.js';
// relai-package: legacy-local-setup end

function parsePort(value) {
  const port = Number(value);
  if (!Number.isInteger(port) || port < 0 || port > 65535) {
    throw new InvalidArgumentError('Port must be an integer from 0 to 65535.');
  }
  return port;
}

const program = new Command()
  .name('rel-ai-mcp-http')
  .description('Start the Rel.AI MCP local HTTP server.')
  .option('--host <host>', 'Bind host. Default: 127.0.0.1')
  .option('--port <port>', 'Bind port. Default: 3333', parsePort)
  .option('--token <token>', 'Bearer token. Prefer REL_AI_MCP_TOKEN.')
  .option('--allow-no-auth', 'Disable auth for local testing only.')
  // relai-package: legacy-local-setup begin
  .option('--initialize-local', 'Create a fresh local-only config and bearer credential, then exit.')
  .option('--fresh-work-writer', 'With --initialize-local only: enroll a new private Linux Work writer profile.')
  // relai-package: legacy-local-setup end
  .option('--no-profile-write', 'Do not update the saved connector profile (connection.json).')
  .showHelpAfterError();

program.addHelpText('after', '\nExample:\n  REL_AI_MCP_TOKEN=... rel-ai-mcp-http --host 127.0.0.1 --port 3333');
program.parse(process.argv);

const parsed = program.opts();
// relai-package: legacy-local-setup begin
if (parsed.freshWorkWriter && !parsed.initializeLocal) {
  console.error('[rel-ai-mcp-http] fresh Work writer enrollment requires --initialize-local.');
  process.exit(1);
}
if (parsed.initializeLocal) {
  // This bootstrap relies on POSIX private file modes and directory syncing.
  // Other packaged platforms can start with saved credentials, not create them here.
  if (process.platform !== 'linux' && process.platform !== 'darwin') {
    console.error('[rel-ai-mcp-http] local setup is unavailable on this platform.');
    process.exit(1);
  }
  // First-run setup intentionally has no caller-supplied host, port, token,
  // auth bypass, or profile mode. The native owner supplies only the existing
  // absolute config/state environment and starts the normal service after the
  // files are committed.
  if (parsed.host || parsed.port != null || parsed.token || parsed.allowNoAuth === true || parsed.profileWrite === false) {
    console.error('[rel-ai-mcp-http] local setup accepts no launch overrides.');
    process.exit(1);
  }
  try {
    const receipt = parsed.freshWorkWriter === true
      ? (await import('../src/localSetup.js')).initializeLocalSetup({freshWorkWriter:true})
      : await initializePlainLocalHttpSetup();
    process.stdout.write(`${JSON.stringify(receipt)}\n`);
    process.exit(0);
  } catch {
    // Never disclose a state path or generated credential in a setup error.
    console.error('[rel-ai-mcp-http] local setup could not be completed without changing existing state.');
    process.exit(1);
  }
}
// relai-package: legacy-local-setup end
let server;
let stopping = null;
const parentControlled = process.env.REL_AI_MCP_PARENT_CONTROL === '1';
let idleDrainOwner;

async function stop(signal) {
  if (stopping) return stopping;
  stopping = (async () => {
    try {
      recordHttpCliShutdownProgress('entered');
      const { result, cleanup } = await server.closeStandaloneWorkTransport();
      if (!result.closed || cleanup?.clean === false) {
        console.error('[rel-ai-mcp-http] Shutdown cleanup could not be confirmed.');
        if (process.env.REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH === '1') {
          // Fixed acceptance diagnostics only: neither close errors nor cleanup
          // receipts may expose process, profile or request data in job logs.
          const http = result.closed ? 'closed' : result.forced ? 'timeout' : 'close-error';
          const owner = cleanup?.clean === false ? 'unconfirmed' : cleanup?.clean === true ? 'confirmed' : 'missing';
          const steps = classifyHttpShutdownOwnerSteps(cleanup).join('|') || 'none';
          console.error(`RELAI_HTTP_SHUTDOWN_FAILURE=http:${http},owner:${owner},ownerSteps:${steps}`);
        }
        process.exitCode = 1;
      } else {
        process.exitCode = 0;
      }
      recordHttpCliShutdownProgress('exit-ready');
    } catch (error) {
      console.error(`[rel-ai-mcp-http] ${signal} shutdown failed: ${error instanceof Error ? error.message : String(error)}`);
      process.exitCode = 1;
    }
  })();
  return stopping;
}

try {
  const { startStandaloneHttpServer } = await import('../src/httpServer.ts');
  if (parentControlled && process.platform === 'win32' && process.env.REL_AI_MCP_NATIVE_DESKTOP_PIPE) {
    const [desktop, native] = await Promise.all([
      import('../src/desktopManager.ts'), import('../src/desktop/nativeEffectChannel.ts')
    ]);
    if (!native.hasNativeWindowsEffectOwner()) throw new Error('Native desktop effect owner is unavailable.');
    const lifecycle = await import('../src/desktop/nativeIdleDrain.ts');
    idleDrainOwner = command => lifecycle.startNativeIdleDrain(
      command,
      () => server.tryDrainIdleStandaloneWorkTransport(),
      (nonce, outcome) => lifecycle.sendNativeIdleDrainReply(
        net.createConnection(lifecycle.nativeIdleDrainEndpoint(nonce)), nonce, outcome
      )
    );
    desktop.configureDesktopNativeBridge((payload, options, owner) => {
      if (!owner?.workspace || typeof owner.check !== 'function') {
        throw new Error('The admitted desktop owner is unavailable.');
      }
      return native.invokeNativeWindowsEffect({
        workspace: owner.workspace, action: payload.action, arguments: payload
      }, { check: owner.check, signal: options?.signal });
    });
  }
  if (parentControlled) {
    // The desktop starts its health and MCP probes at the listening receipt.
    // Finish the same cold transport import before opening the listener; a
    // failed import must take the startup error path, not advertise readiness.
    const { prewarmHttpRoutes } = await import('../src/http/routes.ts');
    await prewarmHttpRoutes();
  }
  server = startStandaloneHttpServer({
    ...(parsed.host ? { host: parsed.host } : {}),
    ...(parsed.port != null ? { port: parsed.port } : {}),
    ...(parsed.token ? { token: parsed.token } : {}),
    allowNoAuth: parsed.allowNoAuth === true,
    writeProfile: parsed.profileWrite !== false
  });
  registerHttpCliShutdownSignals(stop);
  if (parentControlled) {
    // Only the trusted native owner enables this private control channel. It
    // is not exposed through the renderer or any network route.
    let controlBuffer = '';
    let skippingControlLine = false;
    process.stdin.setEncoding('utf8');
    process.stdin.on('data', chunk => {
      controlBuffer += chunk;
      let newline;
      while ((newline = controlBuffer.indexOf('\n')) !== -1) {
        const line = controlBuffer.slice(0, newline);
        controlBuffer = controlBuffer.slice(newline + 1);
        const skip = skippingControlLine || line.length > 128;
        skippingControlLine = false;
        if (skip) continue;
        if (line === 'shutdown' || line === 'shutdown\r') {
          void stop('parent-control');
        } else if (idleDrainOwner && !stopping) {
          const attempt = idleDrainOwner(line);
          if (attempt?.started) {
            stopping = attempt.settled.then(clean => { process.exitCode = clean ? 0 : 1; });
          }
        }
      }
      // Only a bounded, complete command can survive to the next read.
      if (controlBuffer.length > 128) {
        skippingControlLine = true;
        controlBuffer = '';
      }
    });
    process.stdin.on('end', () => void stop('parent-control-eof'));
  }
} catch (error) {
  console.error(`[rel-ai-mcp-http] fatal: ${error instanceof Error ? error.stack || error.message : String(error)}`);
  process.exit(1);
}
