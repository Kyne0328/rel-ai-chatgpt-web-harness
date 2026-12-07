import assert from 'node:assert/strict';
import React from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { SystemCheckGrid } from '../src/ui/features/settings/diagnostics-react.js';
import { gitCliCheck, readNativeGitStatus } from '../src/ui/features/settings/native-git-status.js';

const read = result => readNativeGitStatus({ readGitStatus(...args) {
  assert.deepEqual(args, []);
  return result;
} });
const card = result => renderToStaticMarkup(React.createElement(SystemCheckGrid, { observedChecks: [gitCliCheck(result)] }));
const installed = await read({ state: 'installed', version: 'git version 2.47.3', executable: '/fixture/secret' });
assert.deepEqual(installed, { state: 'installed', version: 'git version 2.47.3' });
const yes = card(installed);
assert.match(yes, /data-relai-native-check="git-cli" data-relai-native-check-status="Passed"/);
assert.match(yes, />git version 2\.47\.3</);
assert.doesNotMatch(yes, /Local service|Terminal runtime|fixture\/secret/);
assert.match(card(await read({ state: 'unavailable' })), /data-relai-native-check-status="Unavailable"/);
assert.match(card(await read({ state: 'unsupported' })), /data-relai-native-check-status="Unsupported"/);
assert.match(card(null), /data-relai-native-check-status="Checking"/);
for (const version of ['git version 2.47.3\n', 'git version secret', 'git version 2.47.3 /private']) {
  await assert.rejects(read({ state: 'installed', version }));
}
await assert.rejects(readNativeGitStatus({}));
console.log('Existing Git CLI card renders observed installed, unavailable, unsupported, and checking separately.');
