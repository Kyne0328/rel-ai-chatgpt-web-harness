#!/usr/bin/env node
import { Command, InvalidArgumentError } from 'commander';
import { startHttpServer } from '../src/httpServer.ts';
import { closeHttpServer } from '../src/http/close-server.js';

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
  .option('--no-profile-write', 'Do not update the saved connector profile (connection.json).')
  .showHelpAfterError();

program.addHelpText('after', '\nExample:\n  REL_AI_MCP_TOKEN=... rel-ai-mcp-http --host 127.0.0.1 --port 3333');
program.parse(process.argv);

const parsed = program.opts();
let server;
let stopping = null;
const parentControlled = process.env.REL_AI_MCP_PARENT_CONTROL === '1';

async function stop(signal) {
  if (stopping) return stopping;
  stopping = (async () => {
    try {
      const result = await closeHttpServer(server);
      const cleanup = await server?.waitForShutdown?.();
      if (!result.closed || cleanup?.clean === false) {
        console.error('[rel-ai-mcp-http] Shutdown cleanup could not be confirmed.');
        process.exitCode = 1;
      } else {
        process.exitCode = 0;
      }
    } catch (error) {
      console.error(`[rel-ai-mcp-http] ${signal} shutdown failed: ${error instanceof Error ? error.message : String(error)}`);
      process.exitCode = 1;
    }
  })();
  return stopping;
}

try {
  server = startHttpServer({
    ...(parsed.host ? { host: parsed.host } : {}),
    ...(parsed.port != null ? { port: parsed.port } : {}),
    ...(parsed.token ? { token: parsed.token } : {}),
    allowNoAuth: parsed.allowNoAuth === true,
    writeProfile: parsed.profileWrite !== false
  });
  process.on('SIGTERM', () => void stop('SIGTERM'));
  process.on('SIGINT', () => void stop('SIGINT'));
  if (parentControlled) {
    // Only the trusted native owner enables this private control channel. It
    // is not exposed through the renderer or any network route.
    let controlBuffer = '';
    process.stdin.setEncoding('utf8');
    process.stdin.on('data', chunk => {
      controlBuffer += chunk;
      let newline;
      while ((newline = controlBuffer.indexOf('\n')) !== -1) {
        const command = controlBuffer.slice(0, newline).replace(/\r$/, '');
        controlBuffer = controlBuffer.slice(newline + 1);
        if (command === 'shutdown') void stop('parent-control');
      }
    });
    process.stdin.on('end', () => void stop('parent-control-eof'));
  }
} catch (error) {
  console.error(`[rel-ai-mcp-http] fatal: ${error instanceof Error ? error.stack || error.message : String(error)}`);
  process.exit(1);
}
