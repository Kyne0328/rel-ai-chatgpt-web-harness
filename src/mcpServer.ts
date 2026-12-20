// Pin the optional installed local Read helper before public request handling.
import './nativeOrdinaryRead.js';
import { McpServer, ResourceTemplate, fromJsonSchema } from '@modelcontextprotocol/server';
import { readConfig } from './config.js';
import { SERVER_INSTANCE_ID, toolContext } from './mcp/context.js';
import {
  MCP_LEGACY_PROTOCOL_VERSIONS,
  MCP_PROTOCOL_VERSION
} from './mcp/protocol.js';
import { PUBLIC_MCP_SERVER_INSTRUCTIONS } from './mcp/serverInstructions.js';
import { toolResult } from './mcp/results.js';
import { validateToolOutput } from './tools/outputValidation.js';
import { packageMetadata as pkg } from './packageMetadata.js';
import { listResources, readResource, resourceCacheHint } from './resources.js';
import { getPublicToolSchemas, getToolSurfaceManifest } from './tools/schema.ts';
import { LOCAL_DEVELOPER_MODE } from './mcp/localDeveloperMode.js';
import { ARTIFACT_RESOURCE_TEMPLATE } from './artifactResources.js';
import { invokeInstalledDefaultAction, isInstalledRustBinding } from './mcp/installedRustActions.ts';
import { CHAT_LINK_RESOURCE_TEMPLATE } from './chatgptChatLink.js';

interface RelaiMcpServerOptions {
  config?: Record<string, unknown>;
  legacyCompatibility?: boolean;
  principal?: unknown;
  publicHttpOnly?: boolean;
  transportType?: string;
  requestId?: string;
  withAdmittedRequest?: <T>(operation: () => T | Promise<T>) => Promise<T>;
}

const MCP_SERVER_INFO = Object.freeze({
  name: String(pkg.name),
  version: String(pkg.version),
  websiteUrl: String(pkg.extensions?.['com.openai']?.interface?.websiteURL || pkg.homepage),
  toolSurfaceVersion: getToolSurfaceManifest().toolSurfaceVersion
});
const PUBLIC_TOOL_SCHEMAS = getPublicToolSchemas();
const TOOL_REGISTRATIONS = new Map(PUBLIC_TOOL_SCHEMAS.map(definition => [definition.name, toolRegistration(definition)]));

function createRelaiMcpServer(options: RelaiMcpServerOptions = {}): McpServer {
  const config = options.config || readConfig();
  const definitions = PUBLIC_TOOL_SCHEMAS;
  const surface = getToolSurfaceManifest(config);
  const legacyCompatibility = options.legacyCompatibility === true;
  const capabilities = {
    tools: {},
    resources: {},
    ...(options.transportType === 'streamable-http' && !legacyCompatibility ? { events: {} } : {}),
    experimental: {
      relai: {
        targetProtocolVersion: MCP_PROTOCOL_VERSION,
        supportedProtocolVersions: legacyCompatibility
          ? [...MCP_LEGACY_PROTOCOL_VERSIONS]
          : [MCP_PROTOCOL_VERSION],
        compatibilityMode: legacyCompatibility ? 'legacy_http' : 'modern',
        toolSurfaceVersion: surface.toolSurfaceVersion,
        toolCount: definitions.length,
        deploymentMode: LOCAL_DEVELOPER_MODE,
        taskIdentityVersion: 2,
        statelessRequestModel: true,
        manifestResource: 'relai://server/tool-surface'
      }
    }
  };
  const server: any = new McpServer(MCP_SERVER_INFO, {
    supportedProtocolVersions: legacyCompatibility
      ? [...MCP_LEGACY_PROTOCOL_VERSIONS]
      : [MCP_PROTOCOL_VERSION],
    capabilities,
    instructions: connectorInstructions(config),
    cacheHints: {
      'server/discover': { ttlMs: 30000, cacheScope: 'private' },
      'tools/list': { ttlMs: 30000, cacheScope: 'private' },
      'resources/list': { ttlMs: 15000, cacheScope: 'private' },
      'resources/read': { ttlMs: 5000, cacheScope: 'private' }
    },
  });

  for (const definition of definitions) registerTool(server, config, definition, options);
  for (const resource of listResources(config).resources) {
    server.registerResource(resource.name, resource.uri, {
      description: resource.description,
      mimeType: resource.mimeType,
      cacheHint: resourceCacheHint(resource.uri)
    }, async (uri: URL) => withAdmittedRequest(options,
      () => readResource(uri.href, { principal: options.principal })));
  }
  server.registerResource(
    'Rel.AI Artifact',
    new ResourceTemplate(ARTIFACT_RESOURCE_TEMPLATE, { list: undefined }),
    {
      description: 'Private principal- and workspace-bound artifact returned by relai_read asResource.',
      mimeType: 'application/octet-stream',
      cacheHint: { ttlMs: 0, cacheScope: 'private' }
    },
    async (uri: URL, _variables: Record<string, string>, context: any) => withAdmittedRequest(options, () => {
      if (isInstalledRustBinding('relai_read')) {
        return invokeInstalledDefaultAction(readConfig(), { method: 'resources/read', uri: uri.href }, toolContext(context, options));
      }
      return readResource(uri.href, {
        principal: options.principal || context?.http?.authInfo,
        // Native artifact reads only accept an identity supplied by the server
        // that created this stdio session, never the template request.
        ...(options.transportType === 'stdio' && options.principal
          ? { transportType: 'stdio', connector: false, signal: context?.mcpReq?.signal }
          : {})
      });
    })
  );
  server.registerResource('Rel.AI Chat Linking Receipt',
    new ResourceTemplate(CHAT_LINK_RESOURCE_TEMPLATE, { list: undefined }),
    { description: 'Read the returned receipt once in the originating Goal/Loop chat.',
      mimeType: 'application/json', cacheHint: { ttlMs: 0, cacheScope: 'private' } },
    async (uri: URL, _variables: Record<string, string>, context: any) => withAdmittedRequest(options,
      () => readResource(uri.href, { principal: options.principal || context?.http?.authInfo })));
  return server as McpServer;
}

function registerTool(
  server: any,
  config: Record<string, unknown>,
  definition: (typeof PUBLIC_TOOL_SCHEMAS)[number],
  options: RelaiMcpServerOptions
): void {
  server.registerTool(definition.name, TOOL_REGISTRATIONS.get(definition.name),
    async (args: Record<string, unknown> | undefined, context: any) => withAdmittedRequest(options, async () => {
      const { invokeRelaiTool } = await import('./mcp/toolInvocation.js');
      const input = args || {};
      const admitted = toolContext(context, options);
      if (options.transportType === 'stdio'
        && (definition.name === 'relai_read' || definition.name === 'relai_snapshot')
        && isInstalledRustBinding(definition.name)) {
        // The SDK owns cancellation for this request. Keep any host deadline too.
        const requestSignal = context?.mcpReq?.signal;
        if (!(requestSignal instanceof AbortSignal)) {
          const action = definition.name === 'relai_read' ? 'Read' : 'Snapshot';
          throw new Error(`The installed ${action} request signal is unavailable.`);
        }
        admitted.signal = admitted.signal ? AbortSignal.any([admitted.signal, requestSignal]) : requestSignal;
      }
      return invokeRelaiTool({
        config,
        name: definition.name,
        args: input,
        context: admitted,
        validateOutput: (output: unknown) => validateToolOutput(config, definition.name, input, output)
      });
    }));
}

function withAdmittedRequest<T>(options: RelaiMcpServerOptions, operation: () => T | Promise<T>): Promise<T> {
  return options.withAdmittedRequest ? options.withAdmittedRequest(operation) : Promise.resolve().then(operation);
}

function toolRegistration(definition: (typeof PUBLIC_TOOL_SCHEMAS)[number]): Record<string, unknown> {
  return {
    title: definition.title,
    description: definition.description,
    inputSchema: fromJsonSchema(definition.inputSchema as Parameters<typeof fromJsonSchema>[0]),
    outputSchema: fromJsonSchema(definition.outputSchema as Parameters<typeof fromJsonSchema>[0]),
    annotations: definition.annotations,
    ...(definition._meta ? { _meta: definition._meta } : {})
  };
}

function connectorInstructions(_config: Record<string, unknown> = readConfig()): string {
  return PUBLIC_MCP_SERVER_INSTRUCTIONS;
}

export {
  SERVER_INSTANCE_ID,
  connectorInstructions,
  createRelaiMcpServer,
  MCP_SERVER_INFO,
  toolResult
};
