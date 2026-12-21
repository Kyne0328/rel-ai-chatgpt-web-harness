// Static dependency model for dynamically selected packaged runtime modules.
// This file is analyzed by Knip and is never executed or included in release artifacts.
import '@modelcontextprotocol/node';
import '@modelcontextprotocol/server';
import '@opentelemetry/api';
import '@opentelemetry/exporter-trace-otlp-http';
import '@opentelemetry/resources';
import '@opentelemetry/sdk-trace';
import '@opentelemetry/context-async-hooks';
import '@opentelemetry/core';
import '@opentelemetry/semantic-conventions';
// Model exact APIs consumed across Electron's dynamic resource-import boundary.
import { createDesktopGitVersionProbe } from '../src/core/desktopGitVersionProbe.js';
import { forgetPersistentBrowserSite, persistentBrowserProfileDirectories, readPersistentBrowserSites } from '../src/browser/browserProfile.ts';
import { stopAllBrowserSessions } from '../src/browser/browserRuntime.ts';
// Linux npm and Debian select this API by replacing src/bridge/httpProbe.js at staging.
import { relaiHttpProbe } from '../src/mcp/installedHttpProbe.js';
import { draftPr } from '../src/mcp/installedDraftPr.js';
import { pushBranch } from '../src/mcp/installedPush.js';
import { commit } from '../src/mcp/installedCommit.js';
import { executeEdit } from '../src/mcp/installedEdit.js';
import { relaiRestorePaths } from '../src/mcp/installedRestore.js';
// Both Linux packages replace the stock Computer and Browser status modules.
import { uiConsole, uiInteract, uiNavigate, uiNetwork, uiReload, uiScreenshot, uiSnapshot, uiStart, uiStop, uiViewport } from '../src/mcp/installedUiStop.js';
import { browserInteract } from '../src/mcp/installedBrowserInteract.js';
import { browserStatus } from '../src/mcp/installedBrowserStatus.js';
import { browserOpenTab } from '../src/mcp/installedBrowserOpenTab.js';
import { browserStop } from '../src/mcp/installedBrowserStop.js';
import { browserCloseTab } from '../src/mcp/installedBrowserCloseTab.js';
import { browserHandoff } from '../src/mcp/installedBrowserHandoff.js';
import { browserSnapshot } from '../src/mcp/installedBrowserSnapshot.js';
import { browserTabs } from '../src/mcp/installedBrowserTabs.js';
import { browserNavigate } from '../src/mcp/installedBrowserNavigate.js';
import { browserResume } from '../src/mcp/installedBrowserResume.js';
import { browserStart } from '../src/mcp/installedBrowserStart.js';
import { browserDownload } from '../src/mcp/installedBrowserDownload.js';
import { browserUpload } from '../src/mcp/installedBrowserUpload.js';
import { browserScreenshot } from '../src/mcp/installedBrowserScreenshot.js';
import { computerStatus, computerStop, computerApp } from '../src/mcp/installedComputerStatus.js';
import { computerDisplays } from '../src/mcp/installedComputerDisplays.js';
import { computerBatch } from '../src/mcp/installedComputerBatch.js';
import { composeTools } from '../src/mcp/installedCompose.js';
// The same installers replace the public Inspect registrations.
import { inspectRelated } from '../src/mcp/installedInspectRelated.js';
import { inspectArchitecture } from '../src/mcp/installedInspectArchitecture.js';
import { runSemanticSearch } from '../src/mcp/installedSemanticSearch.js';
import { inspectAudit } from '../src/mcp/installedInspectAudit.js';
import { inspectSymbol } from '../src/mcp/installedInspectSymbol.js';
import { inspectTrace } from '../src/mcp/installedInspectTrace.js';
import { inspectImpact } from '../src/mcp/installedInspectImpact.js';
import { inspectHover, inspectDefinition, inspectImplementation } from '../src/mcp/installedInspectHover.js';
import { inspectReferences } from '../src/mcp/installedInspectReferences.js';
import { inspectReadiness } from '../src/mcp/installedInspectReadiness.js';
// The native Debian package replaces src/desktop/openUriOwner.js at staging.
import { openDesktopPath, revealDesktopPath } from '../src/mcp/installedDesktopReveal.js';
import { launchDesktopApplication, openDesktopUri } from '../src/mcp/installedDesktopOpenUri.js';

void createDesktopGitVersionProbe;
void forgetPersistentBrowserSite;
void persistentBrowserProfileDirectories;
void readPersistentBrowserSites;
void stopAllBrowserSessions;
void relaiHttpProbe;
void draftPr;
void pushBranch;
void commit;
void relaiRestorePaths;
void executeEdit;
void uiConsole;
void uiNetwork;
void uiInteract;
void uiNavigate;
void uiReload;
void uiScreenshot;
void uiSnapshot;
void uiStart;
void uiStop;
void uiViewport;
void browserInteract;
void browserStatus;
void browserHandoff;
void browserTabs;
void browserOpenTab;
void browserStop;
void browserCloseTab;
void browserNavigate;
void browserSnapshot;
void browserResume;
void browserStart;
void browserDownload;
void browserUpload;
void browserScreenshot;
void computerStatus;
void computerDisplays;
void computerBatch;
void computerStop;
void computerApp;
void composeTools;
void inspectReadiness;
void inspectRelated;
void inspectArchitecture;
void inspectAudit;
void runSemanticSearch;
void inspectSymbol;
void inspectTrace;
void inspectHover;
void inspectReferences;
void inspectDefinition;
void inspectImpact;
void inspectImplementation;
void openDesktopUri;
void launchDesktopApplication;
void revealDesktopPath;
void openDesktopPath;

/**
 * @typedef {import('../src/repo/gitStatus.ts').GitAheadBehind} GitAheadBehind
 * @typedef {import('../src/process.ts').RunProcessResult} RunProcessResult
 */
/** @type {ReadonlyArray<GitAheadBehind | RunProcessResult>} */
const exportedRuntimeResultTypes = [];
void exportedRuntimeResultTypes;

export const packagedRuntimeDependencyModel = Object.freeze({
  cli: ['bin/rel-ai-mcp.js', 'bin/rel-ai-mcp-http.js', 'bin/relai-mcp-config.js', 'bin/relai-extension.js'],
  backend: ['src/server.js', 'src/httpServer.ts', 'src/mcpServer.js', 'src/http/mcpTransport.ts', 'src/telemetry.js'],
  electronExtraResources: ['src/**/*.js', 'public/**/*', 'node_modules/@modelcontextprotocol/**', 'node_modules/@opentelemetry/**']
});

// The sealed Linux npm package's plain HTTP setup owner is selected at pack time.
void import('../src/mcp/installedPlainLocalSetup.js');
