// Build-time only. The desktop binary embeds this directory; Node does not
// serve it and isn't part of its runtime or the installed application.
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { verifyDashboardGeneratedState } from './dashboard-generated-integrity.mjs';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const assets = path.join(root, 'public');
if (!verifyDashboardGeneratedState(root, assets)) throw new Error('Stale dashboard assets: run npm run build:frontend first.');
const target = path.join(root, 'target');
fs.mkdirSync(target, { recursive: true });
if (fs.realpathSync(target) !== fs.realpathSync(root) + path.sep + 'target') throw new Error('Native asset target must stay in the checkout.');
const output = path.join(target, 'native-dashboard');
const stage = fs.mkdtempSync(path.join(target, '.native-dashboard-'));
try {
  const publicDir = path.join(stage, 'public');
  fs.mkdirSync(publicDir);
  for (const dir of ['dashboard-chunks', 'dashboard-assets', 'assets']) {
    fs.cpSync(path.join(assets, dir), path.join(publicDir, dir), { recursive: true });
  }
  for (const name of ['dashboard-app.js', 'dashboard-react.js', 'dashboard.css']) {
    fs.copyFileSync(path.join(assets, name), path.join(publicDir, name));
  }
  fs.writeFileSync(path.join(stage, 'index.html'), `<!doctype html>
<html lang="en" data-runtime="native" data-surface="desktop" data-window-chrome="native">
<head>
<meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1">
<title>Projects · Rel.AI MCP</title>
<link rel="icon" href="/public/assets/favicon.ico">
<link rel="stylesheet" href="/public/dashboard.css">
</head>
<body><div id="dashboardRoot"></div><script type="module" src="/public/dashboard-app.js"></script></body>
</html>\n`);
  fs.rmSync(output, { force: true, recursive: true });
  fs.renameSync(stage, output);
} finally {
  fs.rmSync(stage, { force: true, recursive: true });
}
console.log('Prepared target/native-dashboard from the production dashboard.');
