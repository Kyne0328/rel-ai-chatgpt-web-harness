import assert from 'node:assert/strict';
import React from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { SettingsView } from '../src/ui/features/settings/react.js';
import { NativePrivacyDetails, readNativePrivacyStatus } from '../src/ui/features/settings/privacy-read-only.js';

import { createWorkspacesRoute, ProjectFileAccessStatus } from '../src/ui/features/workspaces/react.js';

const h = React.createElement;
const ProjectRoute = createWorkspacesRoute(() => ({ config: { projectAccess: { directFilesystem: true } } }));
globalThis.location = {hash: '#workspaces'};
assert.match(renderToStaticMarkup(h(ProjectRoute)), /Access outside projects: On/);
globalThis.window = {relaiDesktop: {}};
assert.match(renderToStaticMarkup(h(ProjectRoute)), /Access outside projects: Checking/);
assert.match(renderToStaticMarkup(h(ProjectRoute, {nativeReadOnly: true})), /Access outside projects: Checking/);
delete globalThis.window;
delete globalThis.location;
for (const [state, text] of [['on','On'],['off','Off'],['missing','No saved configuration'],['unavailable','Unavailable'],['unsupported','Unsupported']]) {
  assert.match(renderToStaticMarkup(h(ProjectFileAccessStatus, {state})), new RegExp('Access outside projects: '+text));
}

const page = renderToStaticMarkup(h(SettingsView, { subPage: 'privacy', nativeReadOnly: true }));
assert.match(page, /data-settings-react="privacy"/);
assert.match(page, /Saved privacy settings/);
assert.match(page, /Reading saved privacy settings…/);
assert.doesNotMatch(page, /role="switch"|<input|Sign out|Clear local data/);

const candidate = { state: 'ready', directFilesystem: true, computerControl: false, diagnosticTelemetry: null };
const result = await readNativePrivacyStatus({ readPrivacyStatus(...args) {
  assert.deepEqual(args, []);
  return { ...candidate, path: '/fixture/private' };
} });
assert.deepEqual(result, candidate);
const renderChoice = status => renderToStaticMarkup(h(NativePrivacyDetails, { status }));
const rendered = renderChoice(result);
assert.match(rendered, /data-relai-privacy-choice="directFilesystem">On</);
assert.match(rendered, /data-relai-privacy-choice="computerControl">Off</);
assert.match(rendered, /data-relai-privacy-choice="diagnosticTelemetry">Not set</);
assert.doesNotMatch(rendered, /role="switch"|<input|fixture\/private/);
for (const state of ['missing', 'unsupported', 'unavailable']) {
  assert.deepEqual(await readNativePrivacyStatus({ readPrivacyStatus: () => ({ state }) }), { state });
  assert.doesNotMatch(renderChoice({ state }), /data-relai-privacy-choice/);
}
await assert.rejects(readNativePrivacyStatus({ readPrivacyStatus: () => ({ ...candidate, directFilesystem: 0 }) }));
await assert.rejects(readNativePrivacyStatus({ readPrivacyStatus: () => ({ state: 'ready' }) }));
await assert.rejects(readNativePrivacyStatus());
console.log('Native Privacy & data renders saved true/false/unset separately, and missing/unavailable never appears as Off.');
