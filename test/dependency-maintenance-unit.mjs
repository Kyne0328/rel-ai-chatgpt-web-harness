import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const read = relativePath => fs.readFileSync(path.join(root, relativePath), 'utf8');
const rootPackage = JSON.parse(read('package.json'));
const electronPackage = JSON.parse(read('electron/package.json'));

assert.match(rootPackage.scripts?.check || '', /ensure-node-version\.mjs/, 'the normal local check gate must reject an unsupported executing Node runtime before validation');
assert.equal(electronPackage.overrides?.['js-yaml'], '4.3.2', 'Electron must independently pin the patched js-yaml release');

// The extraResources tree is copied from the root install, not Electron's
// build dependencies. Literal package selections must be production roots
// in that exact lockfile; nested versions travel with their own parent.
const rootLock = JSON.parse(read('package-lock.json')).packages;
const modules = electronPackage.build.extraResources.find(item => item.from === '../node_modules');
for (const filter of modules.filter) {
  if (filter.startsWith('!')) continue;
  const [first, second] = filter.split('/');
  const name = first.startsWith('@') ? `${first}/${second}` : first;
  if (name.includes('*')) continue;
  const locked = rootLock[`node_modules/${name}`];
  assert.ok(locked && !locked.dev, `Electron resource filter ${filter} selects an absent or dev-only dependency`);
}

for (const workflowPath of [
  '.github/workflows/ci.yml',
  '.github/workflows/release.yml',
  '.github/workflows/manual-electron-dist.yml',
  '.github/workflows/dependency-health.yml'
]) {
  const workflow = read(workflowPath);
  assert.match(workflow, /node-version-file:\s*\.node-version/, `${workflowPath} must consume the repository Node pin`);
  assert.doesNotMatch(workflow, /node-version:\s*26\b/, `${workflowPath} must not float on the Node 26 major`);
}

const dependabot = read('.github/dependabot.yml');
assert.match(dependabot, /directory:\s*\/\s*(?:\r?\n)/, 'Dependabot must maintain the root dependency tree');
assert.match(dependabot, /directory:\s*\/electron\b/, 'Dependabot must maintain the Electron dependency tree');
assert.match(dependabot, /interval:\s*weekly/g, 'Dependabot updates must run on a recurring schedule');

const health = read('.github/workflows/dependency-health.yml');
assert.match(health, /schedule:[\s\S]*cron:/, 'dependency health must run on a schedule');
assert.match(health, /workflow_dispatch:/, 'dependency health must also support manual runs');
assert.match(health, /working-directory:\s*electron/, 'dependency health must install the Electron dependency tree independently');
assert.match(health, /npm run audit:production/, 'dependency health must run the production advisory gate');
assert.match(health, /npm run audit:packaging/, 'dependency health must run the packaging advisory gate');
assert.match(health, /npm outdated --long/, 'dependency health must report root updates');
assert.match(health, /npm outdated --prefix electron --long/, 'dependency health must report Electron updates');

console.log('Dependency maintenance policy is wired to both npm trees and the pinned toolchain.');
