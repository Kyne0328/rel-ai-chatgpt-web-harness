import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { runInNewContext } from 'node:vm';
import { fileURLToPath } from 'node:url';
import { createPackage } from '@electron/asar';
import { assertComputerAppApproved } from '../src/computer/computerPolicy.ts';
import { serializeToolError } from '../src/tools/errors.js';
import { toolResult } from '../src/mcp/results.js';
import { assertNativeEffectReply, isInstalledFixtureBearer } from './fixtures/native-owned-all-effects.mjs';
import { assertNativeButtonDestroyed, createOwnedWindowStartupTrace, installedDescendantFailure, installedWindowFailureLine, installedWindowToolCategory, runOwnedDispatchAcceptance } from './fixtures/app-capture-dispatch-probe.mjs';

import { isSecureLinuxSandboxConfiguration, requireInstalledComputerWindowProof, requireInstalledWindowsClipboardProof, requireWindowsPortableClipboardProof, requireInstalledWindowsLogoutProof, requireWindowsUpdateTimingProof, verifyClassicDashboard } from '../scripts/validate-installed-release.mjs';
import { assertElectronRuntimeCoverage } from '../scripts/packaged-runtime-parity.mjs';
import { verifyPackagedWindowsUpdaterVersion } from '../scripts/packaged-windows-updater-version.mjs';
import { omittedPackageResource, sevenZipRuntimeDirectory } from '../scripts/node-runtime-utils.mjs';

assert.deepEqual(['linux', 'win32', 'darwin'].map(sevenZipRuntimeDirectory), ['linux', 'win', 'mac']);
assert.throws(() => sevenZipRuntimeDirectory('unsupported'), /unsupported 7zip runtime platform/);

for (const [platform, arch, other] of [
  ['win32', 'x64', 'arm64']
]) {
  const target = `node_modules/node-pty/prebuilds/${platform}-${arch}`;
  const options = { packageName: 'node-pty', platform, arch };
  assert.equal(omittedPackageResource(target, options), false, 'walk the target directory itself');
  assert.equal(omittedPackageResource(`${target}/pty.node`, options), false, 'keep the target addon');
  assert.equal(omittedPackageResource(`${target}/spawn-helper`, options), false, 'keep target helpers');
  assert.equal(omittedPackageResource(`node_modules/node-pty/prebuilds/${platform}-${other}`, options), true);
  assert.equal(omittedPackageResource(`${target}-other/pty.node`, options), true);
}
for (const arch of ['arm64', 'x64']) {
  const darwin = { packageName: 'node-pty', platform: 'darwin', arch };
  const directory = 'node_modules/node-pty/prebuilds';
  assert.equal(omittedPackageResource(directory, darwin), true, 'Rust owns the entire Darwin native subtree');
  for (const target of ['darwin-arm64', 'darwin-x64', 'win32-x64']) {
    for (const file of ['', '/pty.node', '/spawn-helper']) {
      assert.equal(omittedPackageResource(`${directory}/${target}${file}`, darwin), true);
    }
  }
  assert.equal(omittedPackageResource('node_modules/node-pty/lib/index.js', darwin), false);
}
const monaco = { packageName: 'monaco-editor' };
for (const file of ['dev', 'dev/vs/loader.js', 'esm', 'esm/vs/editor/editor.main.js']) {
  assert.equal(omittedPackageResource('node_modules/monaco-editor/' + file, monaco), true);
}
for (const file of ['package.json', 'LICENSE', 'ThirdPartyNotices.txt', 'min', 'min/vs', 'min/vs/loader.js',
  'min/vs/language/typescript/ts.worker.js']) {
  assert.equal(omittedPackageResource('node_modules/monaco-editor/' + file, monaco), false);
}
assert.equal(omittedPackageResource('node_modules/other/node_modules/monaco-editor/esm', monaco), false);

const linuxPty = { packageName: 'node-pty', platform: 'linux', arch: 'x64' };
assert.equal(omittedPackageResource('node_modules/node-pty/prebuilds/darwin-arm64', linuxPty), true);
assert.equal(omittedPackageResource('node_modules/node-pty/build/Release/pty.node', linuxPty), false);


const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const read = relativePath => fs.readFileSync(path.join(root, relativePath), 'utf8');
const packageJson = JSON.parse(read('package.json'));
const testRunner = read('test/run-tests.mjs');
const electronPackage = JSON.parse(read('electron/package.json'));
const electronPackageLock = JSON.parse(read('electron/package-lock.json'));

for (const [name, command] of Object.entries(packageJson.scripts || {})) {
  assert.doesNotMatch(command, /installed-app-smoke|test:installed|\/S\b|--uninstall|uninstall/i,
    `${name} must not invoke installer or uninstaller lifecycle behavior`);
}

for (const [name, mode, platform] of [
  ['electron:build', 'unpacked', 'win32'],
  ['electron:build:linux', 'unpacked', 'linux'],
  ['electron:build:mac', 'unpacked', 'darwin'],
  ['electron:dist', 'release', 'win32'],
  ['electron:dist:linux', 'release', 'linux'],
  ['electron:dist:mac', 'release', 'darwin']
]) {
  const command = String(packageJson.scripts[name] || '');
  assert.match(command, /scripts\/electron-package\.mjs/, `${name} must use the shared packaging entry point`);
  assert.match(command, new RegExp(`--mode\\s+${mode}\\b`), `${name} must select ${mode} packaging`);
  assert.match(command, new RegExp(`--platform\\s+${platform}\\b`), `${name} must select ${platform}`);
}
const packageWrapper = read('scripts/electron-package.mjs');
const cleanScript = read('scripts/clean.mjs');
const nativeLinuxPackager = read('scripts/package-native-desktop-linux.py');
const nativeLinuxWorkflow = read('.github/workflows/rust-native-desktop-package.yml');
const nativeResourceManifest = JSON.parse(read('vendor/node-runtime/service-resources.json'));
const nodeRuntimeManifest = JSON.parse(read('vendor/node-runtime/manifest.json'));
assert.match(packageWrapper, /assertSafeControllerOperation/, 'packaging must keep the destructive-operation safety guard');
assert.match(cleanScript, /assertSafeControllerOperation/, 'cleanup must keep the destructive-operation safety guard');
assert.doesNotMatch(packageWrapper, /npmCommand|npxCommand|npm\.cmd|npx\.cmd|shell:\s*true/i,
  'packaging must not introduce shell-mediated dependency execution');
assert.doesNotMatch(packageWrapper, /Setup.*\.exe|quitAndInstall|uninstall/i,
  'build orchestration must never execute installer lifecycle behavior');
assert.match(nativeLinuxPackager, /stage-node-service-resources\.mjs/,
  'the Linux native package must stage the real service closure rather than an unconsumed candidate');
assert.match(nativeLinuxPackager, /RESOURCE_ROOT\s*=\s*f["']usr\/libexec\/\{PACKAGE\}\/resources["']/,
  'the Linux native package must place the service at the runtime-owned resource root');
assert.match(nativeLinuxPackager, /verify-node-service-resources\.mjs/,
  'the Linux native package must verify the extracted service receipt');
assert.match(nativeLinuxWorkflow, /uses:\s+\.\/\.github\/actions\/work-history-toolchain/,
  'the Linux producer must prepare the existing locked WASM toolchain before generating assets');
assert.match(nativeLinuxWorkflow, /npm_config_build_from_source=true\s+npm rebuild node-pty/,
  'the Linux producer must build the pinned native PTY addon before staging');
// These three complete data declarations name Node stdio code that the archive
// verifier rejects. They are not packaging instructions.
const retiredStdioDeclarations = [
  'NODE_STDIO_MODULES = {"src/core/mcp-runtime.ts": 6, "src/mcp/transportFallback.ts": 4}',
  '                        "src/core/mcp-runtime.runtime.js", "src/mcp/transportFallback.runtime.js")',
  '                      b"createFallbackAwareStdioTransport", b"@modelcontextprotocol/server/stdio")'
];
// Match the actual exact old Tidy branch operand, never the replacement bytes.
const tidyStockOperand = [
  '            for operation, binding in (("Plan", "plan"), ("Run", "run")):',
  '                native = f"invokeInstalledTidy{operation}"',
  '                fallback = f"workspaceTidy{operation}"',
  '                replace((',
  '                    f"    if (isInstalledRustBinding(\'relai_changes\', {{action:\'tidy_{binding}\'}})) {{\\n"',
  '                    f"      const {{ {native} }} = await import(\'../mcp/installedRustActions.ts\');\\n"',
  '                    f"      return {native}(config, workspace, args, context);\\n"',
  '                    "    }\\n"',
  '                    f"    return {fallback}(workspace, config, args, context);\\n"',
  '                ).encode(), ('
];
const changesRetirementDiagnostics = new Map([
  ['apply_release_action_modules', [
    '                    "Only the exact Node Changes fallbacks may be removed from a shared caller.")'
  ]],
  ['released_deb_changes_callers', [
    '            require(payload.count(before) == 1, "Unexpected stock Tidy fallback boundary.")',
    '                "The Debian package retained a retired Node Changes fallback.")'
  ]]
]);
const alternateDebianRoute = 'the Linux native package must not route through Electron, stock release, or PATH fallback';

function assertNativeDebianEntryPoints(source) {
  // Electron and stock release links are always rejected, even in a reviewed
  // stock-source operand. Only the word "fallback" needs contextual handling.
  assert.doesNotMatch(source, /electron-package|electron\/|release\.yml/i, alternateDebianRoute);
  const lines = source.split(/\r?\n/);
  const preciseData = new Set();
  for (const declaration of retiredStdioDeclarations) {
    const index = lines.indexOf(declaration);
    assert.ok(index !== -1 && index === lines.lastIndexOf(declaration),
      'the Debian stdio retirement declarations must remain exact and unique');
    preciseData.add(index);
  }

  let owner = '';
  const seen = new Set();
  for (const [index, line] of lines.entries()) {
    const declaration = /^def ([A-Za-z_]\w*)\(/.exec(line);
    if (declaration) owner = declaration[1];
    else if (/^\S/.test(line)) owner = '';
    if (changesRetirementDiagnostics.get(owner)?.includes(line) && !seen.has(line)) {
      seen.add(line);
      preciseData.add(index);
    }
    if (owner === 'released_deb_changes_callers' && !seen.has(tidyStockOperand)
        && tidyStockOperand.every((part, offset) => lines[index + offset] === part)) {
      seen.add(tidyStockOperand);
      // Only the local name and the bytes being removed from the stock caller.
      preciseData.add(index + 2);
      preciseData.add(index + 8);
    }
  }
  const routingSource = lines.map((line, index) => preciseData.has(index) ? line.replace(/fallback/gi, 'legacy') : line).join('\n');
  const bareRuntimeLookup = /\b(?:run|check_call|check_output|call|Popen|which)\(\s*(?:\[\s*)?["']relai-(?:mcp(?:-config)?|desktop)["']/i;
  assert.doesNotMatch(routingSource, /fallback/i, alternateDebianRoute);
  assert.doesNotMatch(routingSource, bareRuntimeLookup, alternateDebianRoute);
}

assertNativeDebianEntryPoints(nativeLinuxPackager);
for (const forbidden of [
  '\nrun("node", "scripts/electron-package.mjs")',
  '\nrun("node", "electron/main.js")',
  '\nrun("gh", "workflow", "run", "release.yml")',
  '\nrun(shutil.which("relai-mcp"))',
  '\nsubprocess.run(["relai-desktop"], check=True)',
  '\nlaunch = installed if installed.exists() else fallback',
  '\ndef launch_installed_service():\n' + tidyStockOperand.join('\n')
]) {
  assert.throws(() => assertNativeDebianEntryPoints(nativeLinuxPackager + forbidden),
    /must not route through Electron, stock release, or PATH fallback/);
}
assert.equal(nativeResourceManifest.nodeExecutable, 'node-runtime/node');
assert.equal(nativeResourceManifest.serviceEntry, 'bin/rel-ai-mcp-http.js');
assert.equal(nativeResourceManifest.nodeModules.targetPruning.nodePtyNative, true);
assert.equal(nodeRuntimeManifest.nodeVersion, '26.8.2');
assert.equal(nodeRuntimeManifest.targets['linux/x64'].archiveSha256,
  '40e1d3225c1c9ae9a2671c98ecb9857e4d5555026394f348645676798840d5c5');

assert.equal(packageJson.scripts.test, 'npm run test:all');
assert.match(packageJson.scripts['test:all'], /npm run check/);
assert.match(packageJson.scripts['test:all'], /npm run test:security/);
assert.match(packageJson.scripts['test:all'], /npm run test:electron/);
assert.match(packageJson.scripts['test:all'], /npm run test:integration/);
assert.match(packageJson.scripts['test:all'], /npm run test:unit/);
assert.match(packageJson.scripts['test:unit'], /test\/run-tests\.mjs/);
assert.doesNotMatch(packageJson.scripts['test:all'], /release-check\.mjs/, 'normal development tests must not require finalized release metadata');
assert.doesNotMatch(packageJson.scripts['test:all'], /electron:dist|electron-builder|installer|uninstall/i);
assert.doesNotMatch(testRunner, /scripts\/installed-app-smoke|electron-builder|installer|uninstall/i);
assert.equal(fs.existsSync(path.join(root, 'scripts', 'installed-app-smoke.mjs')), false,
  'the host-destructive installed-app harness must remain removed');

assert.match(packageJson.scripts['release:check'], /release-check\.mjs/, 'release validation must still enforce finalized release metadata');

assert.match(String(electronPackage.scripts?.postinstall || ''), /electron\/install\.js/,
  'clean Electron installs must always provision the pinned runtime binary');
assert.match(electronPackage.devDependencies.electron, /^\d+\.\d+\.\d+$/,
  'Electron runtime provisioning must use an exact package version');
assert.equal(electronPackageLock.packages?.['']?.devDependencies?.electron, electronPackage.devDependencies.electron,
  'Electron runtime provisioning must remain pinned to the package version under test');
assert.deepEqual(electronPackage.build.linux.target, ['AppImage', 'deb']);
assert.deepEqual(electronPackage.build.mac.target, ['dmg']);
assert.equal(electronPackage.build.mac.identity, null, 'macOS builds remain unsigned until signing is implemented as a separate release improvement');
assert.match(electronPackage.build.dmg.artifactName, /\$\{version\}[\s\S]*\$\{arch\}[\s\S]*\$\{ext\}/);
assert.equal(electronPackage.build.nsis.deleteAppDataOnUninstall, false,
  'normal uninstall must not enable electron-builder app-data deletion');
assert.equal(electronPackage.homepage, 'https://github.com/Kyne0328/rel-ai-chatgpt-web-harness');
assert.equal(electronPackage.build.linux.maintainer, 'Kyne <Kyne0328@users.noreply.github.com>');
assert.match(electronPackage.build.appImage.artifactName, /\$\{version\}[\s\S]*\$\{ext\}/);
assert.match(electronPackage.build.deb.artifactName, /\$\{version\}[\s\S]*\$\{ext\}/);
assert.equal(electronPackage.build.deb.packageName, 'rel-ai-mcp-launcher',
  'DEB releases must keep the historical package identity so newer versions upgrade existing installations');

assert.equal(electronPackage.build.appId, 'com.relai.mcp');
assert.equal(electronPackage.build.productName, 'Rel.AI MCP');
assert.deepEqual(
  electronPackage.build.extraResources.find(resource => resource.to === 'app-icon.png'),
  { from: 'build/icon.png', to: 'app-icon.png' },
  'packaged desktop builds must keep a filesystem-backed runtime icon outside app.asar'
);
assert.ok(!Object.keys(packageJson.scripts).some(name => /installer|installed/.test(name)),
  'installer lifecycle tests must not be exposed through ordinary package scripts');
const installedReleaseValidation = read('scripts/validate-installed-release.mjs');
assert.match(installedReleaseValidation, /GITHUB_ACTIONS/,
  'installed release validation must remain restricted to disposable CI runners');
assert.match(installedReleaseValidation, /REL_AI_RELEASE_INSTALL_TEST/,
  'installed release validation must require an explicit release-only opt in');
assert.match(installedReleaseValidation, /createInstallerTestContext/,
  'Windows production-identity validation must retain the installer safety guard');
assert.match(installedReleaseValidation, /resources[',\s]+['"]package-type/,
  'Linux release validation must keep the electron-updater DEB package-type marker check');

const desktopFixture = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-classic-dashboard-'));
try {
  const copies = ['unpacked', 'installed'].map(name => path.join(desktopFixture, name));
  const renderers = copies.map(dir => path.join(dir, 'resources', 'public'));
  for (const dir of renderers) fs.cpSync(path.join(root, 'public'), dir, { recursive:true });
  assert.match(verifyClassicDashboard(...copies), /^[a-f0-9]{64}$/);
  const extra = path.join(renderers[1], 'dashboard-chunks', 'leftover-from-upgrade.js');
  fs.writeFileSync(extra, 'inert', { flag:'wx' });
  assert.throws(() => verifyClassicDashboard(...copies), /Classic dashboard differs/);
  fs.unlinkSync(extra);
  for (const [dir, file] of [[renderers[0], 'dashboard.js'], [renderers[1], 'dashboard.css']]) {
    fs.appendFileSync(path.join(dir, file), 'changed');
    assert.throws(() => verifyClassicDashboard(...copies), /Classic dashboard differs/);
    fs.copyFileSync(path.join(root, 'public', file), path.join(dir, file));
  }
} finally {
  fs.rmSync(desktopFixture, { recursive:true, force:true });
}

const installerSha = '1'.repeat(64);
const backendSha = '2'.repeat(64);
const timingReceipt = `RELAI_WINDOWS_INSTALLED_UPDATE_TIMING=rust installer=${installerSha} backend=${backendSha} updated-launch ordered-phases normal-close`;
const clipboard = 'RELAI_WINDOWS_INSTALLED_CLIPBOARD=rust installer=' + installerSha + ' backend=' + backendSha
  + ' app-owned-http exact-unicode private-dispatch-two owner-withheld no-fallback live-service';
const clipboardProof = output => requireInstalledWindowsClipboardProof(output, installerSha, backendSha);
assert.equal(clipboardProof('unrelated safe line\r\n' + clipboard + '\n'), clipboard);
for (const invalid of ['', clipboard + '\n' + clipboard, clipboard + ' private-text', ' ' + clipboard,
  clipboard.replace(installerSha,backendSha), clipboard.replace(backendSha,installerSha),
  clipboard.replace(' private-dispatch-two',''), clipboard.replace(' owner-withheld',''),
  clipboard.replace(' no-fallback',''), clipboard.replace(' live-service','')]) {
  assert.throws(() => clipboardProof(invalid), /installed Windows Clipboard ownership proof/);
}
const stockClipboard = read('scripts/verify-installed-windows-bootstrap.ps1');
const privateClipboardProfile = stockClipboard.slice(stockClipboard.indexOf('function Assert-StockClipboardProfile'),
  stockClipboard.indexOf('# Keep the ordinary app identity'));
assert.match(stockClipboard, /\$state = New-StockClipboardProfile 'bootstrap-state'/);
assert.match(stockClipboard, /Assert-StockClipboardProfile \$state\s+Invoke-InstalledTurn \$launcher -ClipboardProof/);
assert.match(privateClipboardProfile, /SetOwner\(\$owner\)/);
assert.match(privateClipboardProfile, /SetAccessRuleProtection\(\$true, \$false\)/);
assert.doesNotMatch(privateClipboardProfile, /Set-Acl|SetTokenInformation|icacls/i);
assert.match(stockClipboard, /Invoke-InstalledTurn \$launcher -ClipboardProof\s+Invoke-InstalledTurn \$launcher -ClipboardProof -WithholdClipboard\s+Write-Host "RELAI_WINDOWS_INSTALLED_CLIPBOARD=rust [^\r\n]+\s+Invoke-InstalledTurn \$menu/);
assert.equal(stockClipboard.match(/Write-Host "RELAI_WINDOWS_INSTALLED_CLIPBOARD=/g)?.length, 1);
assert.match(stockClipboard, /if \(-not \$Withhold\) \{\s+# One write only\.[^\r\n]+\s+\$stage = 'write'/);
assert.match(stockClipboard, /Assert-StockClipboardDispatch [^\r\n]+ 'clipboard_read' \$correlations \$excluded\s+if \(\$Withhold\) \{\s+\$stage = 'withheld'\s+Assert-StockClipboardOwnerWithheld \$ServiceProcess \$expected/);
assert.match(stockClipboard, /Assert-PortClosed "\$turn after normal close"[\s\S]+?Assert-StockClipboardWithheldClose \$prior \$before \$saved\s+\} elseif \(\$saved\.running -ne \$false -or \$saved\.launchId -cne \$before\.launchId -or\s+-not \$saved\.lastCleanExitAt -or \$saved\.lastCleanExitAt -ceq \$before\.lastCleanExitAt\)/);
const withheldCloseSource = stockClipboard.slice(stockClipboard.indexOf('function Assert-StockClipboardWithheldClose'),
  stockClipboard.indexOf('function Invoke-InstalledTurn'));
assert.match(stockClipboard, /\[IO\.File\]::Move\(\$backendPath, \$backup\)[\s\S]+?Assert-StockClipboardUnavailable \(Get-StockClipboardReply 4703 'clipboard_read'\)/);
assert.match(stockClipboard, /\[IO\.File\]::Move\(\$backup, \$backendPath\)\s+Assert-StockClipboardBackendIdentity \$held \$backendPath/);
assert.match(stockClipboard, /\[RelaiStockInstalledClipboard\]::ReadLauncherLine\(\$primary\.StandardError\.BaseStream, 2500\)/);
const writeStepSource = stockClipboard.slice(stockClipboard.indexOf('function Get-StockClipboardWriteFailureStep'),
  stockClipboard.indexOf('function Assert-StockClipboardValue'));
assert.match(writeStepSource, /\[string\]::Equals\(\$code, \$known, \[StringComparison\]::Ordinal\)/);
assert.doesNotMatch(writeStepSource, /Write-|Exception|return\s+["']?[^'"\r\n]*\$(?:code|body|Reply)/i);
assert.equal(stockClipboard.match(/Get-StockClipboardReply 4701 'clipboard_write'/g)?.length, 1);
assert.match(stockClipboard, /\$writeReply = Get-StockClipboardReply 4701 'clipboard_write' \$expected \(\[ref\]\$writeStep\)\s+\$writeStep = 'reply'\s+Assert-StockClipboardValue \$writeReply/);
assert.match(stockClipboard, /\$writeStep = 'receipt-read'\s+\$writeLine = \[RelaiStockInstalledClipboard\]::ReadLauncherLine\(\$pipe, 5000\)\s+\$writeStep = 'receipt-verify'\s+Assert-StockClipboardDispatch \$writeLine 'clipboard_write' \$correlations \$excluded\s+\$writeStep = 'os-value'/);
assert.match(stockClipboard, /if \(\$stage -ceq 'write'\) \{\s+if \(\$writeStep -ceq 'reply'\) \{ \$writeStep = Get-StockClipboardWriteFailureStep \$writeReply \}/);
assert.match(stockClipboard, /throw "Installed stock Clipboard proof failed \(phase=\$stage\$detail cleanup=\$cleanup\)\."/);
const clipboardRefusalMarker = stockClipboard.slice(stockClipboard.indexOf('function Get-StockClipboardLauncherRefusal'),
  stockClipboard.indexOf('function Get-StockClipboardConnectTiming'));
const clipboardConnectTimingMarker = stockClipboard.slice(stockClipboard.indexOf('function Get-StockClipboardConnectTiming'),
  stockClipboard.indexOf('function Select-StockClipboardMainRefusal'));
assert.match(stockClipboard, /ReadLauncherLine\(\$pipe, 32000\)[\s\S]+?Get-StockClipboardConnectTiming \$line/);
assert.match(clipboardConnectTimingMarker, /\$after -gt \$elapsed/);
assert.doesNotMatch(clipboardConnectTimingMarker, /(?:return\s+\$(?:sample|line|Matches)|Write-(?:Host|Output))/i);
const clipboardMainRefusalMarker = stockClipboard.slice(stockClipboard.indexOf('function Select-StockClipboardMainRefusal'),
  stockClipboard.indexOf('function Get-StockClipboardMainRefusal'));
const clipboardMainRefusalReader = stockClipboard.slice(stockClipboard.indexOf('function Get-StockClipboardMainRefusal'),
  stockClipboard.indexOf('function Assert-StockClipboardValue'));
assert.match(clipboardMainRefusalReader, /\$Runtime\.HasExited[\s\S]+?\$Runtime\.MainModule\.FileName[\s\S]+?\$Runtime\.StartTime/);
assert.match(clipboardMainRefusalReader, /ReparsePoint[\s\S]+?Read-InstalledLogoutStartupFile[\s\S]+?16384 -Tail/);
assert.match(stockClipboard, /launcherPhase -ceq 'claim-pipe-probe-pipe-state pipe_peek=after-peer pipe_error=broken-pipe'[\s\S]+?Get-StockClipboardMainRefusal \$Runtime/);
assert.doesNotMatch(clipboardMainRefusalMarker, /(?:return\s+\$(?:row|line|Tail)|Write-(?:Host|Output))/);
const measuredLauncher = read('crates/relai-windows-launcher/src/windows/process/main_broker.rs');
assert.match(measuredLauncher, /REL_AI_ACCEPTANCE_CLIPBOARD_REFUSAL=/);
assert.match(clipboardRefusalMarker, /\[StringComparison\]::Ordinal/);
assert.match(stockClipboard, /ReadLauncherLine\(\$pipe, 32000\)[\s\S]+?Get-StockClipboardLauncherRefusal/);
assert.match(stockClipboard, /launcher_phase=\$launcherPhase/);
assert.doesNotMatch(clipboardRefusalMarker, /return \$(?:Line|Matches)/i);
assert.deepEqual([...measuredLauncher.matchAll(/Self::\w+ => "((?:claim|turn|worker|owner|main)-[a-z-]+)",/g)]
  .map(match => match[1]).sort(),
  [...clipboardRefusalMarker.matchAll(/'((?:claim|turn|worker|owner|main)-[a-z-]+)'/g)].map(match => match[1]).sort(),
  'the installer may project only the Rust launcher’s finite refusal vocabulary');
for (const [rustType, selector] of [['ProbePeek', 'peek'], ['ProbePeekFailure', 'failure']]) {
  const body = measuredLauncher.match(new RegExp('impl ' + rustType +
    ' \\{\\s+fn marker[\\s\\S]+?\\n\\}'));
  const projected = clipboardRefusalMarker.match(new RegExp(
    'foreach \\(\\$' + selector + ' in @\\(([\\s\\S]+?)\\)\\)'));
  assert.ok(body && projected);
  assert.deepEqual([...body[0].matchAll(/=> "([a-z-]+)"/g)].map(match => match[1]).sort(),
    [...projected[1].matchAll(/'([a-z-]+)'/g)].map(match => match[1]).sort(),
    'the installer may project only finite ' + selector + ' metadata from the launcher');
}
assert.match(measuredLauncher, /REL_AI_ACCEPTANCE_CLIPBOARD_REFUSAL=\{phase\} pipe_peek=\{\} pipe_error=\{\}/);
const stockClipboardFixtureNative = read('test/fixtures/stock-installed-windows-clipboard.cs');
assert.match(stockClipboardFixtureNative, /NextFormat\(0\) != 0/);
const portableOuterImageNative = stockClipboardFixtureNative.slice(
  stockClipboardFixtureNative.indexOf('public static string ObservePortableOuterImage'),
  stockClipboardFixtureNative.indexOf('public static NamedPipeServerStream NewPortableObserver'));
assert.match(portableOuterImageNative, /SafeProcessHandle process, uint expectedPid, string expectedPath/);
assert.match(portableOuterImageNative, /process\.IsInvalid \|\| process\.IsClosed \|\| expectedPid == 0[\s\S]*GetProcessId\(process\)[\s\S]*pid != expectedPid[\s\S]*Path\.IsPathFullyQualified\(expectedPath\)/);
assert.match(portableOuterImageNative, /QueryFullProcessImageNameW\(process, 0[^,]*, path, ref length\)[\s\S]*Marshal\.GetLastWin32Error\(\) == 5[\s\S]*length == 0 \|\| length >= \(uint\)path\.Capacity \|\| length != \(uint\)path\.Length[\s\S]*String\.Equals\(path\.ToString\(\), expectedPath, StringComparison\.OrdinalIgnoreCase\)/);
assert.equal((portableOuterImageNative.match(/QueryFullProcessImageNameW\(/g) ?? []).length, 1);
assert.doesNotMatch(portableOuterImageNative, /MainModule|OpenProcess|GetProcessById|while \(|Thread\.Sleep|Console\./);
const portableSha = '3'.repeat(64);
const portableLine = 'RELAI_WINDOWS_PORTABLE_CLIPBOARD=rust portable=' + portableSha + ' backend=' + backendSha
  + ' relocated-outer same-wrapper argv-profile keep-data-logout exact-unicode private-dispatch owner-withheld live-service no-fallback extracted-cleanup';
const portableProof = output => requireWindowsPortableClipboardProof(output, portableSha, backendSha);
assert.equal(portableProof('unrelated safe line\r\n' + portableLine + '\n'), portableLine);
for (const invalid of ['', portableLine + '\n' + portableLine, portableLine + ' private-data',
  ' ' + portableLine, portableLine.replace(portableSha, installerSha), portableLine.replace(backendSha, installerSha),
  ...['relocated-outer','same-wrapper','keep-data-logout','argv-profile','private-dispatch',
    'owner-withheld','live-service','no-fallback','extracted-cleanup'].map(token => portableLine.replace(' ' + token, ''))]) {
  assert.throws(() => portableProof(invalid), /shipped Windows Portable Clipboard proof/);
}
const portableWindowsFixture = read('test/fixtures/stock-installed-windows-portable.ps1');
assert.match(portableWindowsFixture, /\$state = New-StockClipboardProfile \$\(if \(\$Withhold\) \{ 'portable-withheld-state' \} else \{ 'portable-positive-state' \}\)/);
assert.match(portableWindowsFixture, /Set-Content -LiteralPath \$config -Encoding utf8NoBOM\s+Assert-StockClipboardProfile \$state/);
assert.match(portableWindowsFixture, /Invoke-ExactPortableWrapper \$relocated \$outerInput \$pins \$false \(\[ref\]\$failureStep\)\s+\$phase = 'withheld'\s+Invoke-ExactPortableWrapper \$relocated \$outerInput \$pins \$true \(\[ref\]\$failureStep\)/);
const portableHandlerObserver = portableWindowsFixture.slice(portableWindowsFixture.indexOf('function Open-PortableHandlerObservation'),
  portableWindowsFixture.indexOf('function Assert-PortableArgv'));
assert.match(portableHandlerObserver, /OwnsPortableWindow[\s\S]*ParentProcessId = \$\(\$Main.Id\) AND SessionId = \$\(\$Main.SessionId\)[\s\S]*--type=crashpad-handler[\s\S]*\$beforeQuery = \[DateTime\]::UtcNow\.ToFileTimeUtc\(\)[\s\S]*Get-CimInstance[\s\S]*HoldPortableObservation\(\$Main, \$candidate, \$Image, \$beforeQuery\)[\s\S]*AND ProcessId = \$candidate[\s\S]*LivePortableObservation[\s\S]*OwnsPortableWindow/);
assert.equal((portableHandlerObserver.match(/-Property ProcessId -OperationTimeoutSec 1/g) ?? []).length, 2);
assert.doesNotMatch(portableHandlerObserver, /Write-|\.CommandLine|\.Kill\(|Start-Sleep|WaitForExit/);
assert.match(portableWindowsFixture, /ObservePortableResidue\(\$ownedTemp, \$extracted\)[\s\S]*'wrapper-extraction-electron-image' -and \$handler[\s\S]*ObservePortableExitOrder\(\$innerHandle, \$outerHandle, \$handler\)[\s\S]*throw 'The exact Portable extraction did not retire/);
const portableFailureOutput = portableWindowsFixture.slice(portableWindowsFixture.indexOf('function Get-StockPortableFailureDetail'));
const portableFailureFilter = portableFailureOutput.slice(0, portableFailureOutput.indexOf('function Assert-ExactShippedPortable'));
const portableFailureSteps = [...portableFailureFilter.matchAll(/'([a-z-]+)'/g)].map(match => match[1]);
assert.equal(new Set(portableFailureSteps).size, portableFailureSteps.length);
const trackedPortableSteps = [...portableWindowsFixture.matchAll(/\$(?:FailureStep\.Value|failureStep) = '([a-z-]+)'/g)].map(match => match[1]);
const portableOuterImageNativeSteps = [...portableOuterImageNative.matchAll(/"(outer-[a-z-]+)"/g)]
  .map(match => match[1]).filter(step => step !== 'outer-image-verified');
const portableResidueSteps = [...stockClipboardFixtureNative.matchAll(/"(wrapper-extraction-[a-z-]+)"/g)].map(match => match[1]);
assert.deepEqual([...new Set([...trackedPortableSteps, ...portableOuterImageNativeSteps, ...portableResidueSteps])].sort(),
  portableFailureSteps.sort());
const portableOuterLaunch = portableWindowsFixture.slice(portableWindowsFixture.indexOf("$FailureStep.Value = 'outer-start'"),
  portableWindowsFixture.indexOf("$phase = 'extraction'"));
assert.match(portableOuterLaunch, /Process\]::Start\(\$start\)[\s\S]*\$outerProcess\.SafeHandle[\s\S]*\$outerHandle\.IsInvalid -or \$outerHandle\.IsClosed[\s\S]*\$outerProcess.HasExited[\s\S]*::ObservePortableOuterImage\(\$outerHandle, \[uint32\]\$outerProcess.Id, \$Outer\)[\s\S]*\$outerProcess.HasExited[\s\S]*\$outerImage -cne 'outer-image-verified'/);
assert.equal((portableOuterLaunch.match(/Process\]::Start\(/g) ?? []).length, 1);
assert.doesNotMatch(portableOuterLaunch, /MainModule|Start-Sleep|WaitForExit|GetProcessById|Get-CimInstance/);
const portableLaunchAccessDenied = portableWindowsFixture.slice(portableWindowsFixture.indexOf('function Test-StockPortableLaunchAccessDenied'),
  portableWindowsFixture.indexOf('# The nested verifiers set these literals'));
assert.match(portableFailureOutput, /catch \{ \$failed = \$true \}\s+finally \{ if \(\$pin\) \{ \$pin.Dispose\(\) \} \}\s+if \(\$failed\) \{\s*\$detail = Get-StockPortableFailureDetail \$failureStep\s*throw "The shipped Windows Portable proof failed \(phase=\$phase\$detail\)\."\s*\}\s*Write-Host "RELAI_WINDOWS_PORTABLE_CLIPBOARD=/);
assert.doesNotMatch(portableFailureOutput, /\$_\.(?:Exception|ErrorDetails)|Write-Error/);
assert.match(portableWindowsFixture, /\$extractionLimitSeconds = 120\s+\$extractionWatch = \[Diagnostics.Stopwatch\]::StartNew\(\)/);
assert.match(portableWindowsFixture, /\$phase = 'dashboard'\s+\$FailureStep.Value = 'dashboard'\s+\$watch = \[Diagnostics.Stopwatch\]::StartNew\(\)[\s\S]*?\} while \(\$watch.Elapsed.TotalSeconds -lt 40\)\s+if \(-not \$runtime -or \$watch.Elapsed.TotalSeconds -ge 40\)/);
assert.match(portableWindowsFixture, /if \(\$completed\) \{ \$FailureStep\.Value = 'clipboard-clear' \}\s+\$cleared = \[RelaiStockInstalledClipboard\]::ClearOwnedValue/);
assert.match(portableWindowsFixture, /if \(\$attempted\) \{\s+if \(\$completed\) \{ \$FailureStep\.Value = 'clipboard-clear' \}/);
assert.match(portableWindowsFixture, /Exec|Start\(\$start\)/);
assert.match(portableWindowsFixture, /Invoke-InstalledLogoutUi \$Runtime \$Service/);
assert.match(portableWindowsFixture, /\$Runtime\.ExitCode -ne 119 -or -not \$Service\.WaitForExit/);
assert.match(portableWindowsFixture, /Assert-StockClipboardOwnerWithheld \$ServiceProcess \$value/);
assert.match(portableWindowsFixture, /Get-InstalledLogoutSetupState \$next \$invoked/);
assert.match(portableWindowsFixture, /\$null -ne \[RelaiStockInstalledClipboard\]::ReadLauncherLine\(\$observer, 2500\)/);
const portableHandoff = stockClipboard.slice(stockClipboard.indexOf('function Assert-OrdinaryPortableHandoffSafe'),
  stockClipboard.indexOf('function Invoke-OrdinaryShippedPortableProof'));
const ordinaryPackageCoordinator = stockClipboard.slice(stockClipboard.indexOf('function Invoke-OrdinaryWindowsPackageProofs'),
  stockClipboard.lastIndexOf('$baseConfigInput ='));
assert.match(stockClipboard, /Assert-PortClosed 'old installed Logout owner drained'\s+\$oldNormallyDrained = \$true/);
assert.match(stockClipboard, /\$nextRuntime\.MainModule\.FileName -ine \$electron\) \{[\s\S]*?throw 'The exact replacement Electron host changed\.'\s+\}\s+\$replacementIdentityVerified = \$true/);
assert.match(stockClipboard, /if \(\$failed -and \$oldNormallyDrained -and \$phase -ceq 'replacement' -and\s+\$replacementStep -ceq 'setup-route-not-recorded' -and \$replacementIdentityVerified\) \{[\s\S]*?\$replacementCustodyVerified = Test-InstalledLogoutReplacementCustody/);
assert.match(stockClipboard, /\$replacementLauncherExited = \$next\.WaitForExit\(5000\)/);
assert.match(stockClipboard, /\$replacementMainExited = \$nextRuntime\.WaitForExit\(5000\)/);
assert.match(stockClipboard, /\$replacementMainExited -and \$cleanup -ceq 'verified'\) \{\s+\$failure\.Data\['RelaiOwnedNsisLogoutRetired'\] = \$true/);
assert.match(ordinaryPackageCoordinator, /try \{\s+Assert-OrdinaryInstalledNsisInputs\s+Assert-OrdinaryPortableHandoffSafe/);
assert.match(ordinaryPackageCoordinator, /\$nsisFailure\.Exception\.Data\['RelaiOwnedNsisLogoutRetired'\][\s\S]*?\$retired -is \[bool\] -and \$retired/);
assert.match(ordinaryPackageCoordinator, /Assert-OrdinaryPortableHandoffSafe[\s\S]*?Invoke-OrdinaryShippedPortableProof/);
assert.match(ordinaryPackageCoordinator, /Invoke-OrdinaryShippedPortableProof[\s\S]*?Assert-OrdinaryInstalledNsisInputs/);
assert.match(portableHandoff, /Read-InstalledLogoutStartupFile[\s\S]*?Assert-StockClipboardProfile[\s\S]*?Get-CimInstance[\s\S]*?-ErrorAction Stop/);
assert.match(portableHandoff, /Get-NetTCPConnection -ErrorAction Stop \|\s+Where-Object \{ \$_\.State -eq 'Listen' -and \$_\.LocalPort -eq \$port \}/);
assert.doesNotMatch(portableHandoff, /SilentlyContinue|Assert-PortClosed/);
assert.match(portableHandoff, /Assert-SameFile \$env:REL_AI_MCP_CONFIG \$baseConfigInput/);
assert.doesNotMatch(portableHandoff + ordinaryPackageCoordinator, /Remove-Item|Set-Content|Get-ChildItem|\.(?:Kill|Start)\(|Start-Sleep/);
assert.equal(stockClipboard.match(/\n {4}Assert-ExactShippedPortable\b/g)?.length, 1, 'run the existing shipped Portable proof exactly once');

const unrelatedChildLine = 'Private diagnostic fixture sentinel';
const windows = 'RELAI_WINDOWS_INSTALLED_COMPUTER_WINDOWS=app-owned-http installer=' + installerSha
  + ' tools-call screenshot observe exact-target child-bounds stale-refused revoked both-destroyed';
const windowProof = output => requireInstalledComputerWindowProof(output, installerSha);
assert.equal(windowProof(unrelatedChildLine + '\r\n' + windows + '\r\n'), windows);
for (const invalid of [unrelatedChildLine, windows + '\n' + windows, windows + '\n ' + windows,
  windows.replace(installerSha,backendSha), windows.replace(' stale-refused',''), windows + unrelatedChildLine]) {
  assert.throws(() => windowProof(invalid), /installed Computer window proof/);
}
// A native process, IPC error or adapter assertion cannot send arbitrary
// text through the installed verifier's bounded failure record.
const failedEntry = 'owned-window-check-failed phase=entry category=unexpected native=none revoke=not-run cleanup=not-run';
assert.equal(installedWindowFailureLine(Error('synthetic private fixture output')), failedEntry);
assert.equal(installedWindowFailureLine({ first:{phase:'observe',category:'pixels'}, cleanup:'verified' }), failedEntry);
for (const [errorCode, expected] of [
  ['COMPUTER_HELPER_TIMEOUT','helper-timeout'], ['COMPUTER_HELPER_TERMINATION_UNCONFIRMED','helper-drain'],
  ['COMPUTER_APP_TARGET_AMBIGUOUS','target-ambiguous'], ['NATIVE_DESKTOP_TURN_UNAVAILABLE','native-turn'],
  ['COMPUTER_WAIT_FOR_STABLE_TIMEOUT','stable-timeout'], ['COMPUTER_WAIT_FOR_CHANGE_TIMEOUT','change-timeout'],
  ['COMPUTER_OBSERVE_TIMEOUT','observe-timeout'], ['COMPUTER_OBSERVE_UNAVAILABLE','observe-unavailable'],
  ['WINDOWS_COMPOSITOR_TIMEOUT','compositor-timeout'], ['WINDOWS_COMPOSITOR_UNAVAILABLE','compositor-unavailable'],
  ['APP_TARGET_STALE','stale'], ['COMPUTER_WAIT_FOR_STABLE_TIMEOUT private','tool-error'],
  ['INVALID_TOOL_ARGUMENTS','invalid-arguments'], ['ENOENT','file-missing'], ['EPERM','access-denied'],
  ['__proto__','tool-error'], ['COMPUTER_HELPER_TIMEOUT private','tool-error']
]) {
  const body = {ok:false,errorCode,error:'private fixture diagnostic'};
  assert.equal(installedWindowToolCategory(body,true),expected);
  assert.equal(installedWindowToolCategory(body,false),'tool-error');
}
assert.equal(installedWindowToolCategory({ok:false,errorCode:'COMPUTER_APP_APPROVAL_REQUIRED'},true),'approval');
assert.equal(installedWindowToolCategory({ok:false,error:'Windows UI Automation helper exited (1). private'},true),'helper-exit');
assert.equal(installedWindowToolCategory({ok:false,error:'private'},true),'uncoded-error');
assert.equal(installedWindowToolCategory({ok:true},true),'unexpected-success');
assert.equal(installedWindowToolCategory(undefined,true),'reply-shape');
// Exercise the same policy and public error envelope as tools/call. Both
// before approval and after revocation there is no workspace-bearing result.
{
  const workspace='owned-fixture', code='COMPUTER_APP_APPROVAL_REQUIRED';
  let denied;
  try { assertComputerAppApproved('owned-fixture.exe',null,'owned-fixture-session'); }
  catch (error) { denied=toolResult(serializeToolError('relai_computer',error),true); }
  assert.equal(denied?.structuredContent?.errorCode,code);
  for (const action of ['screenshot','observe']) {
    const check = reply => assertNativeEffectReply(reply,workspace,action,code);
    assert.equal(check(denied),denied.structuredContent);
    for (const extra of [{workspace},{ok:true},{errorCode:'AUTHORIZATION_DENIED'},{capture:{}},{elements:[]}]) {
      assert.throws(() => check({...denied,structuredContent:{...denied.structuredContent,...extra}}));
    }
    assert.throws(() => check({...denied,isError:false}));
    assert.throws(() => check({...denied,content:[{type:'image'}]}));
    const success = {ok:true,action,platform:'win32',workspace};
    const accept = body => assertNativeEffectReply(toolResult(body,false),workspace,action);
    assert.deepEqual(accept(success),success);
    for (const alias of [undefined,'other-fixture']) {
      assert.throws(() => accept({...success,workspace:alias}));
    }
    assert.throws(() => assertNativeEffectReply(denied,workspace,action));
  }
}
const ownedTargetPreparation = read('test/fixtures/app-capture-probe.ps1');
const ownedDispatchHarness = read('test/fixtures/app-capture-dispatch-probe.mjs');
const nativeInstalledComputer = read('test/verify-native-installed-computer.mjs');
// Execute the actual native verifier with inert process and network edges.
// A second deadline in revoke or a stalled child must not replace the first
// failure or leak the private error text from a malformed MCP response.
assert.doesNotMatch(nativeInstalledComputer,/error\?\.message|error\.stack|Native installed effect failure/);
{
  const effects = read('test/fixtures/native-owned-all-effects.mjs');
  const runner = effects.slice(effects.indexOf('const EFFECTS ='),effects.indexOf('async function until'))
    + effects.slice(effects.indexOf('export async function verifyNativeInstalledComputer'))
    .replace('export async function verifyNativeInstalledComputer','async function runEffects');
  const diagnostics = ownedDispatchHarness.slice(ownedDispatchHarness.indexOf('const phases ='),
    ownedDispatchHarness.indexOf('function hostedRustPortFixture')).replace(/^export /gm,'');
  const wrapper = ownedDispatchHarness.match(/^export (async function verifyNativeInstalledComputer[\s\S]*?^\})/m)?.[1];
  assert(wrapper);
  async function probeEffect({failure, revoke=false, cleanup=false}) {
    const actions=[], deadlines=[];
    const privateFailure=Error('private sample must not reach CI');
    const dummy = {pid:42,exitCode:null,signalCode:null,
      once(kind,callback) { if(kind==='exit') this.exited=callback; },
      kill() { if (!cleanup) this.exited(null,'SIGTERM'); }};
    const program=diagnostics+'\n'+runner+'\n'+wrapper+
      '\n verifyNativeInstalledComputer({scratch:"runner/relai-release-install-test",port:3333,workspace:"demo",token:"a".repeat(32)})'+
      '.catch(error=>installedWindowFailureLine(error))';
    const marker=await runInNewContext(program,{
      assert, path:path.posix, assertNativeEffectReply, isInstalledFixtureBearer, requireInstalledFixture(){},
      process:{platform:'win32',env:{GITHUB_ACTIONS:'true',RUNNER_ENVIRONMENT:'github-hosted',GITHUB_REF:'refs/heads/rust-port',
        REL_AI_RELEASE_INSTALL_TEST:'1', REL_AI_INSTALLER_TEST_ISOLATED:'1', REL_AI_ALLOW_PRODUCTION_INSTALLER_TEST:'1',
        RUNNER_TEMP:'runner'}},
      fixtureImage:()=>undefined, fixtureEnvironment:()=>({}), spawn:()=>dummy,
      until:async()=>{ if(failure==='ready') throw privateFailure; return '42'; },
      delay:async()=>{},setTimeout:()=>1,clearTimeout(){},state:()=>({clicks:0}),field:()=> 'owned',
      mcpHeaders:()=>({}),mcpBody:(id,_method,params)=>({id,...params.arguments}),
      AbortSignal:{timeout(ms){ deadlines.push(ms); return {aborted:false}; }},
      async fetch(_url,{body,signal}) {
        actions.push(body.action);
        if(failure==='child' && body.action==='observe') {
          dummy.exitCode=1; dummy.exited(1,null);
          throw privateFailure;
        }
        if(body.action===failure || (revoke && body.action==='revoke_app')) {
          signal.aborted=true;
          throw privateFailure;
        }
        return {status:200,body,signal};
      },
      async readMcpResponse({body:{id,action,observationId,x,y},signal}) {
        if(action==='observe' && failure==='response') { signal.aborted=true; throw privateFailure; }
        if(action==='wait_for_stable' && failure==='stable-timeout') {
          return {jsonrpc:'2.0',id,result:{isError:true,structuredContent:{
            ok:false,errorCode:'COMPUTER_WAIT_FOR_STABLE_TIMEOUT',error:privateFailure.message
          }}};
        }
        const denied = id===5401 || actions.includes('revoke_app') && action==='observe';
        const title='RelAI owned native effect fixture';
        return {jsonrpc:'2.0',id,result:{isError:denied,content:[{type:!denied&&action==='screenshot'?'image':'text'}],
          structuredContent: denied ? {ok:false,errorCode:'COMPUTER_APP_APPROVAL_REQUIRED'}
            : {ok:true,workspace:'demo',platform:'win32',action,approved:action==='approve_app',executed:true,
              stable:true,observationId:observationId||'id-'+id,window:{title},
              ...(action==='click'&&observationId ? {x:x+(failure==='remap'?160:80),y:y+120,displayId:'fixture'} : {}),
              capture:{originX:80,originY:120,displayId:'fixture',windowWidth:420,windowHeight:260,
                targetIdentity:{title,executablePath:'runner/relai-release-install-test/RelaiNativeOwnedFixture.exe'}}}}};
      }
    });
    assert.deepEqual(deadlines,actions.map(()=>20000));
    return {marker,actions};
  }
  const verify = async (options,phase,category,revoke,cleanup,actions) => {
    assert.deepEqual(await probeEffect(options),{
      marker:'owned-window-check-failed phase=effects-'+phase+' category='+category+' native=none revoke='+revoke+' cleanup='+cleanup,
      actions});
  };
  const attempted=['screenshot','approve_app','observe','revoke_app'];
  await verify({failure:'ready'},'ready','ready-record','not-run','verified',[]);
  await verify({failure:'screenshot'},'unapproved','deadline','not-run','verified',['screenshot']);
  await verify({failure:'approve_app'},'approve_app','deadline','verified','verified',['screenshot','approve_app','revoke_app']);
  await verify({failure:'observe',revoke:true,cleanup:true},'observe','deadline','failed','timeout',attempted);
  await verify({failure:'response'},'observe','reply-deadline','verified','verified',attempted);
  await verify({failure:'stable-timeout'},'wait_for_stable','stable-timeout','verified','verified',
    [...attempted.slice(0,3),'screenshot','wait_for_stable','revoke_app']);
  await verify({failure:'child'},'observe','request','verified','verified',attempted);
  const completed=[...attempted.slice(0,3),'screenshot','wait_for_stable','wait_for_change','activate',
    'move','click','double_click','right_click','drag','scroll','click','type','key','hotkey','observe','set_value','revoke_app'];
  await verify({failure:'remap'},'editor-click','geometry','verified','verified',
    [...completed.slice(0,completed.indexOf('type')),'revoke_app']);
  await verify({revoke:true},'revoke_app','deadline','failed','verified',completed);
  await verify({cleanup:true},'cleanup','cleanup','verified','timeout',[...completed,'observe']);
}
const startupPrefix = 'RELAI_OWNED_WINDOW_STARTUP_STAGE=';
const startupFrame = (stage, newline = '\r\n') => startupPrefix + stage + newline;
const fixtureStartupStages = [...ownedTargetPreparation.matchAll(/^\s*Write-NativeFixtureStartupStage '([a-z-]+)'$/gm)]
  .map(match => match[1]);
assert.equal(fixtureStartupStages.length, 15);
assert.equal(fixtureStartupStages.at(-2), 'ready-rename');
assert.equal(fixtureStartupStages.at(-1), 'ready-published');
assert.match(ownedTargetPreparation, /Write-NativeFixtureStartupStage 'winforms-load'\s+Add-Type/);
assert.match(ownedTargetPreparation, /Write-NativeFixtureStartupStage 'self-uia'\s+\$ownProcess/);
assert.match(ownedTargetPreparation, /Write-NativeFixtureStartupStage 'ready-rename'\s+\[System\.IO\.File\]::Move/);
const startup = text => {
  const trace = createOwnedWindowStartupTrace();
  trace.push(Buffer.from(text));
  return trace.latest();
};
let startupTranscript = '';
let previousStartup = 'none';
for (const stage of fixtureStartupStages) {
  // Exercise every byte split using the same live collector as the fixture.
  const frame = startupFrame(stage);
  for (let cut = 0; cut < frame.length; cut++) {
    const trace = createOwnedWindowStartupTrace();
    trace.push(Buffer.from(startupTranscript + frame.slice(0, cut)));
    assert.equal(trace.latest(), previousStartup);
    trace.push(Buffer.from(frame.slice(cut)));
    assert.equal(trace.latest(), stage);
  }
  startupTranscript += frame;
  previousStartup = stage;
}
assert.equal(startup('private exception from a child with no marker\n'), 'none');
assert.equal(startup('quoted "' + startupFrame('winforms-load') + '"'), 'none');
assert.equal(startup(startupFrame('winforms-load', '\n')), 'winforms-load');
assert.equal(startup(startupFrame('winforms-load') + startupFrame('winforms-load')), 'invalid');
assert.equal(startup(startupFrame('target-form')), 'invalid');
assert.equal(startup(startupFrame('winforms-load with private text')), 'invalid');
assert.equal(startup(startupFrame('winforms-load\rbroken')), 'invalid');
assert.equal(startup(startupFrame('winforms-load') + 'x'.repeat(2048)), 'invalid');
assert.match(nativeInstalledComputer, /runOwnedDispatchAcceptance\(root, scratch, \{\s*port: 3333, token, workspace, nativeTargetsOnly: true/);
assert.match(ownedDispatchHarness, /if \(nativeTargetsOnly\) \{[\s\S]*?built = buildNativeOwnedForm\(root, scratch\);[\s\S]*?const started = Date\.now\(\);/);
assert.match(ownedDispatchHarness, /const fixtureArgs = built \? \['--capture-targets', output, readyPath, stopPath\]/);
assert.match(ownedDispatchHarness, /: \['-NoProfile', '-NonInteractive', '-Sta', '-File',\s*path\.join\(root, 'test\/fixtures\/app-capture-probe\.ps1'\)/);
assert.match(ownedDispatchHarness, /const fixture = spawn\(built\?\.exe \?\? shell,/);
assert.match(nativeInstalledComputer, /scratch, port:3333, token, workspace, built: result\.built/);
// The native builder must accept the actual disposable owner's environment
// scoping. Evaluate its real guard with an inert compiler, not another gate.
const nativeOwnerEnv = read('scripts/verify-installed-native-desktop-windows.ps1')
  .match(/function Assert-InstalledNativeComputer\([\s\S]*?\$ownedEnvironment = @\{([\s\S]*?)\r?\n {4}\}/)?.[1];
assert.ok(nativeOwnerEnv);
const nativeOwnerFlags = Object.fromEntries([...nativeOwnerEnv.matchAll(/^\s*([A-Z_]+) = '1'\s*$/gm)]
  .map(([, name]) => [name, '1']));
const nativeBuilder = read('test/fixtures/native-owned-all-effects.mjs')
  .match(/^export (function buildNativeOwnedForm[\s\S]*?^\})/m)?.[1];
assert.ok(nativeBuilder);
let nativeCompilerCalls = 0;
const nativeBuilderControl = flags => runInNewContext(nativeBuilder + '\nbuildNativeOwnedForm', {
  assert, path:path.win32, fs:{existsSync:file => file.endsWith('build-native-effect-owned-form.ps1')},
  process:{platform:'win32',env:{GITHUB_ACTIONS:'true',RUNNER_ENVIRONMENT:'github-hosted',
    GITHUB_REF:'refs/heads/rust-port',RUNNER_TEMP:'T:\\runner',SystemRoot:'C:\\Windows',...flags}},
  spawnSync(_file,_args,options) {
    nativeCompilerCalls++;
    assert.equal(options.timeout,30_000);
    return {status:0,signal:null};
  },
  fixtureEnvironment:() => ({}),
  fixtureImage:exe => exe
})('R:\\fixture','T:\\runner\\relai-release-install-n0123456789ab');
assert.equal(nativeBuilderControl(nativeOwnerFlags),'T:\\runner\\relai-release-install-n0123456789ab\\RelaiNativeOwnedFixture.exe');
assert.throws(() => nativeBuilderControl({REL_AI_NATIVE_INSTALLED_COMPUTER_TEST:'1'}),{code:'ERR_ASSERTION'});
assert.equal(nativeCompilerCalls,1);
const compiledFixture = read('test/fixtures/native-effect-owned-form.cs');
const initialForm = compiledFixture.slice(compiledFixture.indexOf('private static void RunEffects'),
  compiledFixture.indexOf('internal static class RelaiNativeCaptureFixture'));
assert.doesNotMatch(initialForm, /editor\.Focus\(/);
assert.match(initialForm, /editor\.TabStop = false;/);
assert.match(initialForm, /button\.TabStop = false;/);
assert.match(initialForm, /form\.ActiveControl = null;[\s\S]*if \(editor\.Focused \|\| button\.Focused\)[\s\S]*File\.WriteAllText\(ready,/);
const compiledStageOrder = [...compiledFixture.matchAll(/\bMark\("([a-z-]+)"\)/g)].map(match => match[1]);
assert.deepEqual(compiledStageOrder, ['compiled-entry','target-form','target-show','child-hwnd','occluder',
  'target-paint','child-bounds','ready-write','ready-rename','ready-published']);
const compiledTrace = createOwnedWindowStartupTrace(true);
assert.equal(compiledTrace.latest(), 'none');
for (const stage of compiledStageOrder) {
  const marker = startupFrame(stage);
  for (const char of marker) compiledTrace.push(Buffer.from(char));
  assert.equal(compiledTrace.latest(), stage);
}
compiledTrace.push(Buffer.from(startupFrame('ready-published')));
assert.equal(compiledTrace.latest(), 'invalid', 'a replayed readiness marker is not evidence');
const wrongProbe = createOwnedWindowStartupTrace(true);
wrongProbe.push(Buffer.from(startupFrame('winforms-load')));
assert.equal(wrongProbe.latest(), 'invalid', 'the compiled child cannot borrow the older preparation witness');
const compiledCapture = compiledFixture.slice(compiledFixture.indexOf('internal static class RelaiNativeCaptureFixture'));
assert.match(compiledCapture, /CreateWindowExW\(0, "BUTTON", Child,/);
assert.match(compiledCapture, /Child = "TARGETCHILD"/);
assert.match(compiledCapture, /Font\("Arial", 28, FontStyle\.Bold\)/);
assert.match(compiledCapture, /"APPONLY"/);
assert.match(compiledCapture, /"OTHERONLY"/);
assert.match(compiledCapture, /SameRect\(root, other\)/);
assert.match(compiledCapture, /WindowFromPoint\(new Point\(root\.Left \+ 160, root\.Top \+ 90\)\).*occluderHandle/);
assert.match(compiledCapture, /DestroyWindow\(childHandle\) && !IsWindow\(childHandle\)/);
assert.match(compiledCapture, /Process\.GetCurrentProcess\(\)/);
assert.match(compiledCapture, /StartTime\.ToUniversalTime\(\)\.Ticks/);
assert.doesNotMatch(compiledCapture, /AutomationElement|PowerShell|Add-Type|PressKey|InvokePattern/);
assert.match(ownedDispatchHarness, /assert\.equal\(owned\.legacyBaseline, !nativeTargetsOnly/);
assert.match(ownedTargetPreparation, /if \(-not \$NativeInstalledTargetsOnly\) \{[\s\S]*?\. \(\[ScriptBlock\]::Create\(\$helperLibrary\)\)\r?\n\}/);
assert.match(ownedTargetPreparation, /if \(-not \$NativeInstalledTargetsOnly\) \{\s*#[^\n]+\s+\$stage = 'baseline'[\s\S]*?\$receipt\.legacyBaseline = \$true\s*\}\s*\$stage = 'occluder'/);
assert.match(ownedTargetPreparation, /legacyBaseline = \$receipt\.legacyBaseline/);
const fixtureSafeText = source => source.match(/function Safe-Text\([\s\S]*?\r?\n\}/)?.[0];
assert.ok(fixtureSafeText(ownedTargetPreparation));
assert.equal(fixtureSafeText(ownedTargetPreparation), fixtureSafeText(read('src/computer/windows-uia-helper.ps1')));
let refusedDiagnostic;
await assert.rejects(runOwnedDispatchAcceptance(root,root,{port:24681,token:'inert-not-a-bearer'}), error => {
  refusedDiagnostic = installedWindowFailureLine(error);
  return refusedDiagnostic === 'owned-window-check-failed phase=admission category=guard native=none revoke=not-run cleanup=not-run';
});
const failureShape = new RegExp(read('scripts/verify-installed-windows-bootstrap.ps1').split('\n')
  .filter(line => line.includes("'\\Aowned-window-check-failed") || /^\s*' (?:category|native)=/.test(line))
  .map(line => line.trim().match(/'([^']+)'/)?.[1] || '').join('').replace(/^\\A/, '^').replace(/\\z$/, '$'));
assert.match(refusedDiagnostic,failureShape);
assert.match('owned-window-check-failed phase=screenshot category=geometry native=none revoke=failed cleanup=windows',failureShape);
for (const invalid of [refusedDiagnostic + ' private-text', '\\n' + refusedDiagnostic, refusedDiagnostic + '\\n' + failedEntry,
  refusedDiagnostic.replace('guard','arbitrary-diagnostic')]) assert.doesNotMatch(invalid,failureShape);
const ownedBounds = {displayId:'fixture',originX:40,originY:80,childBounds:{x:20,y:116,width:125,height:40}};
const child = {targetId:'e1',source:'uia',role:'Pane',name:'TARGETCHILD',displayId:'fixture',
  x:60,y:196,width:125,height:40,centerX:122,centerY:216};
const fakeRoot = {targetId:'root',source:'uia',role:'Window',name:'RelAI synthetic target only',displayId:'fixture',
  x:40,y:80,width:320,height:180,centerX:200,centerY:170};
const osFailure = (target, category) => {
  assert.equal(installedDescendantFailure([target],ownedBounds),category);
  assert.match('owned-window-check-failed phase=observe category=' + category + ' native=none revoke=verified cleanup=verified',failureShape);
};
assert.equal(installedDescendantFailure([fakeRoot,child],ownedBounds),'');
osFailure(fakeRoot,'descendant-missing');
osFailure({...fakeRoot,name:'TARGETCHILD'},'descendant-role-window');
osFailure({...child,source:'ocr'},'descendant-source');
osFailure({...child,targetId:''},'descendant-identity');
osFailure({...child,displayId:'other'},'descendant-display');
osFailure({...child,x:359},'descendant-bounds');
osFailure({...child,centerY:110},'descendant-bounds');
osFailure({...fakeRoot,role:'Pane',name:'TARGETCHILD',targetId:'e1',centerX:122,centerY:216},'descendant-bounds');
osFailure({...child,x:61},'descendant-bounds');
osFailure({...child,width:124},'descendant-bounds');
osFailure({...child,role:'Button'},'descendant-role-button');
const nativeChild = {...child,role:'Button'};
assert.equal(installedDescendantFailure([fakeRoot,nativeChild],ownedBounds,true),'');
assert.equal(installedDescendantFailure([child],ownedBounds,true),'descendant-role-pane');
assert.equal(installedDescendantFailure([{...nativeChild,x:61}],ownedBounds,true),'descendant-bounds');
assert.equal(installedDescendantFailure([nativeChild,{...fakeRoot,targetId:'e1'}],ownedBounds,true),'descendant-identity');
osFailure({...child,targetId:'   '},'descendant-identity');
assert.equal(installedDescendantFailure([child,{...child,targetId:'e2'}],ownedBounds),'descendant-duplicate');
assert.equal(installedDescendantFailure([child,{...fakeRoot,targetId:'e1'}],ownedBounds),'descendant-identity');
for (const [role,kind] of [[undefined,'absent'],[null,'absent'],['','empty'],[42,'non-string'],
  [['Button'],'non-string'],['ControlType.Button','prefixed-button'],['BUTTON','case-variant'],
  [' Button ','padded'],['Custom','custom'],['Text','text'],['Edit','known-other'],
  ['Private provider text must not leak','unknown']]) {
  osFailure({...child,role},'descendant-role-' + kind);
  assert.equal(installedDescendantFailure([{...nativeChild,role}],ownedBounds,true),'descendant-role-' + kind);
}
assert.equal(installedDescendantFailure([{...child,role:'Text'},{...child,role:'Pane'}],ownedBounds),'descendant-duplicate');
for (const phase of ['child-identity','child-bounds']) {
  assert.match('owned-window-check-failed phase=ready category=child-exit native=' + phase + ' revoke=not-run cleanup=windows',failureShape);
}
assertNativeButtonDestroyed('7301',{windowId:'7301',destroyed:true});
for (const invalid of [undefined,{windowId:'7301',destroyed:false},{windowId:'7302',destroyed:true},
  {windowId:7301,destroyed:true}]) {
  assert.throws(() => assertNativeButtonDestroyed('7301',invalid),/exact native child/);
}
const logout = 'RELAI_WINDOWS_INSTALLED_LOGOUT=keep-data installer=' + installerSha
  + ' old-owner-drained foreground-setup data-preserved';
const logoutProof = stdout => requireInstalledWindowsLogoutProof(stdout, installerSha);
assert.equal(logoutProof(unrelatedChildLine + '\r\n' + logout + '\r\n'), logout);
for (const invalid of [unrelatedChildLine, logout + '\n' + logout, logout + '\n ' + logout,
  logout.replace(installerSha, backendSha), logout.replace(' old-owner-drained', ''),
  logout.replace('foreground-setup', 'background-setup'), logout.replace('keep-data', 'clear-data')]) {
  assert.throws(() => logoutProof(invalid), /installed Windows Logout proof/);
}
const logoutVerifier = read('scripts/verify-installed-windows-bootstrap.ps1');
assert.match(logoutVerifier, /Invoke-InstalledTurn \$launcher '--updated'\s*(?:[ \t]*#[^\n]*\n){2}[ \t]*Invoke-InstalledTurn \$launcher -KeepDataLogout/);
assert.match(logoutVerifier, /AutomationElement\]::FromHandle\(\$hwnd\)/);
assert.match(logoutVerifier, /InvokePattern\]::Pattern/);
assert.match(logoutVerifier, /ToggleState\]::On/);
// The installed receipt must be joined to the real, normal wizard window.
const setupManager = read('electron/setup-window.js');
const setupMarkup = read('electron/renderer/wizard.html');
assert.match(setupManager, /localRendererUrl\('wizard\.html', query\)/);
assert.match(setupManager, /url !== NORMAL_SETUP_URL \|\| statusCode !== 200/);
assert.match(setupManager, /contents\.getURL\(\) === NORMAL_SETUP_URL && !contents\.isLoadingMainFrame\(\)/);
assert.match(setupManager, /executeJavaScriptInIsolatedWorld\(NORMAL_SETUP_WORLD, \[\{ code: NORMAL_SETUP_DOM \}\], false\)/);
assert.match(setupManager, /if \(revision !== boundRevision \|\| !canInspect\(\)\) return;/);
assert.match(setupMarkup, /id="wizardTitle">Connect this computer to OpenAI<\/h1>/);
assert.match(setupMarkup, /id="connectBtn"[^>]*>Connect this computer<\/button>/);
const logoutSetupProof = logoutVerifier.slice(logoutVerifier.indexOf('function Get-InstalledLogoutSetupState'),
  logoutVerifier.indexOf('function Pin-InstalledLogoutLauncher'));
assert.match(logoutSetupProof, /Join-Path \$state 'controller-runtime\.json'/);
assert.match(logoutSetupProof, /\$length -lt 1 -or \$length -gt 4096/);
assert.match(logoutSetupProof, /\$marker\['pid'\] -ne \$Runtime\.Id/);
assert.match(logoutSetupProof, /\$startedAt -lt \$After -or \$startedAt -lt \$Runtime\.StartTime\.ToUniversalTime\(\)/);
assert.match(logoutSetupProof, /'normal-ready'\s*\{[\s\S]*?\[RelaiInstalledLogoutWindowProbe\]::Inspect\(\$hwnd, \[uint32\]\$Runtime\.Id\)/);
assert.doesNotMatch(logoutSetupProof, /MainWindow(?:Handle|Title)|AutomationElement/);
assert.match(logoutSetupProof, /if \(\$step -ceq 'setup-ready'\) \{ \$step = Get-LiveInstalledLogoutSetup \$Runtime \$hwnd \}/);
const liveLogoutSetup = logoutVerifier.slice(logoutVerifier.indexOf('function Get-LiveInstalledLogoutSetup'),
  logoutVerifier.indexOf('function Get-InstalledLogoutSetupState'));
assert.match(liveLogoutSetup, /AutomationElement\]::FromHandle\(\$Hwnd\)/);
assert.match(liveLogoutSetup, /\$document\.TryGetCurrentPattern\(\[System\.Windows\.Automation\.ValuePattern\]::Pattern/);
assert.equal(liveLogoutSetup.match(/\$value\.Current\.Value -cne 'relai-app:\/\/renderer\/wizard\.html'/g)?.length, 2);
assert.match(liveLogoutSetup, /Connect this computer to OpenAI[\s\S]*?'Connect this computer'/);
assert.match(logoutVerifier, /GetWindowThreadProcessId\(hwnd, out owner\)[\s\S]*?owner != expectedOwner/);
assert.match(logoutVerifier, /!IsWindowVisible\(hwnd\) \|\| IsIconic\(hwnd\)/);
assert.match(logoutVerifier, /\$priorSetupHwnd -eq \$setupHwnd -and \$priorSetupStartedAt -eq \$setupStartedAt -and\s*\$deadline\.Elapsed\.TotalSeconds -lt 40/);
assert.match(logoutVerifier, /Assert-PortClosed 'old installed Logout owner drained'/);
assert.match(logoutVerifier, /Assert-PortClosed 'new installed Logout setup has no listener'/);
assert.match(logoutVerifier, /Assert-SameFile \$sentinel \$sentinelInput/);
// This single JSON document access is not a desktop-wide UI Automation root.
const clipboardReceiptJsonRoot = /^ {4}\$json = \[Text\.Json\.JsonDocument\]::Parse\(\$Line\.Substring\(\$prefix\.Length\)\)\r?\n {4}try \{\r?\n {8}\$frame = \$json\.RootElement$/m;
assert.match(logoutVerifier, clipboardReceiptJsonRoot);
assert.doesNotMatch(logoutVerifier.replace(clipboardReceiptJsonRoot, ''), /SendKeys|SendInput|RootElement|remote-debugging|desktop:logout/);

const replacementVerdictStart = logoutVerifier.indexOf('        $replacementFailure = if');
const replacementVerdictEnd = logoutVerifier.indexOf('        if ($replacementFailure)', replacementVerdictStart);
assert.ok(replacementVerdictStart >= 0 && replacementVerdictEnd > replacementVerdictStart);
const replacementVerdict = logoutVerifier.slice(replacementVerdictStart, replacementVerdictEnd);
assert.match(logoutVerifier, /\$replacementIdentityVerified = \$false\s*\$setupStep = \$null\s*\$replacementStep = 'launcher-query'/);
assert.match(replacementVerdict, /if \(\$setupStep\) \{ \$setupStep \} else \{ \$replacementMissing \}/);

const startupEvidenceSource = logoutVerifier.slice(logoutVerifier.indexOf('function Read-InstalledLogoutStartupFile'),
  logoutVerifier.indexOf('# Admission for a second fixture only'));
assert.match(logoutSetupProof, /Step = 'setup-route-not-recorded'; StartedAt = \$startedAt/);
assert.match(logoutVerifier, /if \(\$replacementFailure -ceq 'setup-route-not-recorded'\) \{\s*try \{ \$startupEvidence = ' ' \+ \(Get-InstalledLogoutStartupEvidence \$Before \$LifecycleFile \$setup.StartedAt\)/);
assert.doesNotMatch(startupEvidenceSource, /Write-(?:Host|Output|Warning)|Get-Content/);
const startupRuntimeSource = startupEvidenceSource.slice(startupEvidenceSource.indexOf('function Get-InstalledLogoutStartupRuntime'));
assert.match(logoutVerifier, /try \{ \$startupEvidence \+= ' ' \+ \(Get-InstalledLogoutStartupRuntime \$nextRuntime \$setup\.StartedAt\)/);
assert.equal(logoutVerifier.match(/Get-InstalledLogoutStartupRuntime/g)?.length, 2, 'the runtime observation is only read after the original failure');
assert.match(startupRuntimeSource, /\$Runtime\.SafeHandle[\s\S]*?\$Runtime\.MainModule\.FileName -ine \$electron/);
assert.match(startupRuntimeSource, /::Inspect\(\$hwnd, \[uint32\]\$Runtime\.Id\) -ceq 'setup-ready'[\s\S]*?\$Runtime\.MainWindowHandle -eq \$hwnd/);
assert.match(startupRuntimeSource, /'Starting Rel\.AI MCP' \{ 'splash' \}/);
assert.match(startupRuntimeSource, /'Rel\.AI MCP - Setup' \{ 'setup-creating' \}/);
assert.match(startupRuntimeSource, /'Rel\.AI MCP Setup' \{ 'setup-candidate' \}/);
assert.match(setupMarkup, /<title>Rel\.AI MCP Setup<\/title>/);
assert.match(startupRuntimeSource, /-OperationTimeoutSec 2\)/);
assert.match(startupRuntimeSource, /return "startup_window=\$window lifecycle_helper=\$helper"/);
assert.doesNotMatch(startupRuntimeSource, /\$setupReady|FindAll|AutomationElement|Start-Sleep|\.(?:Kill|Invoke)\(/);


// Windows Stock exercises the actual parser under the verifier's StrictMode,
// with no installation, GUI, or live profile involved.
if (process.platform === 'win32') {
  const control = `
${logoutSetupProof}
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$state = [IO.Directory]::CreateTempSubdirectory('relai-logout-marker-unit-').FullName
$fixtureRuntime = [Diagnostics.Process]::GetCurrentProcess()
try {
    $Install = $state
    $electron = Join-Path $Install 'inert.exe'
    $desktopAsarRelative = 'resources/app.asar'
    $version = '1.0.0'
    $after = $fixtureRuntime.StartTime.ToUniversalTime().AddSeconds(-1)
    $file = Join-Path $state 'controller-runtime.json'
    $marker = @{
        schemaVersion = 1; pid = $fixtureRuntime.Id; packaged = $true; version = $version;
        execPath = $electron; resourcesPath = (Join-Path $Install 'resources');
        appPath = (Join-Path $Install $desktopAsarRelative); startedAt = [DateTime]::UtcNow.ToString('o')
    }
    function Assert-SetupMarkerStep([string] $Expected) {
        [IO.File]::WriteAllText($file, ($marker | ConvertTo-Json -Depth 4 -Compress))
        $result = Get-InstalledLogoutSetupState $fixtureRuntime $after
        if ($result.Step -cne $Expected) { throw 'Unexpected strict-mode Setup marker result.' }
    }
    Assert-SetupMarkerStep 'setup-route-not-recorded'
    $marker['initialView'] = $null
    Assert-SetupMarkerStep 'setup-route-not-recorded'
    $marker['initialView'] = @{}
    Assert-SetupMarkerStep 'setup-route-invalid'
    $marker['initialView'] = @{ phase = 'normal-loading' }
    Assert-SetupMarkerStep 'setup-route-normal-loading'
    $marker['initialView'] = @{ phase = 'normal-ready' }
    Assert-SetupMarkerStep 'setup-route-invalid'
    $marker['initialView']['hwnd'] = '9999999999999999999'
    Assert-SetupMarkerStep 'setup-route-invalid'
    $marker['pid'] = $fixtureRuntime.Id + 1
    Assert-SetupMarkerStep 'setup-controller-marker-other-generation'

    $nextRuntime = [pscustomobject]@{ HasExited = $false }
    $setupReady = $false
    $setupStep = $null
    $replacementMissing = 'electron-missing'
${replacementVerdict}
    if ($replacementFailure -cne 'electron-missing') { throw 'An incomplete census cannot claim a marker read.' }
    $setupStep = 'setup-route-not-recorded'
${replacementVerdict}
    if ($replacementFailure -cne 'setup-route-not-recorded') { throw 'An observed marker status must be preserved.' }
    Write-Output 'RELAI_WINDOWS_SETUP_MARKER_STRICT_MODE=verified'
} finally {
    $fixtureRuntime.Dispose()
    [IO.Directory]::Delete($state, $true)
}
`;
  const runStrictControl = (script, expected) => {
    const encoded = Buffer.from(script, 'utf16le').toString('base64');
    assert.ok(encoded.length < 28_000, 'the inert control must fit Win32 argv');
    const result = spawnSync('pwsh', ['-NoProfile', '-NonInteractive', '-EncodedCommand',
      encoded], { encoding: 'utf8', timeout: 15_000, windowsHide: true });
    assert.equal(result.status, 0, 'the isolated PowerShell Setup control must complete');
    assert.equal(result.stdout.trim(), expected);
  };
  runStrictControl(control, 'RELAI_WINDOWS_SETUP_MARKER_STRICT_MODE=verified');
  const encodePortablePins = portableWindowsFixture.split(/\r?\n/).find(line => line.startsWith('  process.stdout.write(JSON.stringify(Object.fromEntries(Object.entries(pins)'));
  assert.ok(encodePortablePins, 'the inert control must exercise the actual archive-to-PowerShell serializer');
  const portablePins = Object.fromEntries([
    'Rel.AI MCP.exe', 'Rel.AI MCP Portable Electron.exe',
    'resources/bin/relai-native/desktop-backend/relai-mcp.exe', 'resources/app.asar',
    'resources/relai-windows-portable-bootstrap.json'
  ].map(name => [name, { bytes: 3, sha: 'ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad' }]));
  let encodedPortablePins;
  runInNewContext(encodePortablePins, {
    pins: portablePins, process: { stdout: { write(value) { encodedPortablePins = value; } } }
  });
  assert.deepEqual(JSON.parse(encodedPortablePins), Object.fromEntries(Object.entries(portablePins)
    .map(([name, pin]) => [name.replaceAll('/', '\\'), { Bytes: pin.bytes, Sha: pin.sha }])));
  const portableFileAssertions = stockClipboard.slice(stockClipboard.indexOf('function Get-ExactFile'),
    stockClipboard.indexOf('foreach ($directory in @($Install, $Unpacked, $TestRoot))'));
  const portableFileGate = portableWindowsFixture.slice(portableWindowsFixture.indexOf('function Test-PortableInnerFiles'),
    portableWindowsFixture.indexOf('function Invoke-PortableClipboardRound'));
  runStrictControl(`
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
${portableFileAssertions}
${portableFileGate}
$pins = ConvertFrom-Json -AsHashtable -InputObject '${encodedPortablePins}'
$root = [IO.Directory]::CreateTempSubdirectory('relai-stock-portable-files-unit-').FullName
function Assert-InertFileRefused([string] $Expected) {
    $message = ''
    try { Test-PortableInnerFiles $root $pins } catch { $message = $_.Exception.Message }
    if ($message -cne $Expected) { throw 'The inert Portable file did not reach its expected refusal.' }
}
try {
    foreach ($name in $pins.Keys) {
        $path = Join-Path $root $name
        [void][IO.Directory]::CreateDirectory((Split-Path -Parent $path))
        [IO.File]::WriteAllText($path, 'abc')
    }
    Test-PortableInnerFiles $root $pins
    foreach ($name in $pins.Keys) {
        $path = Join-Path $root $name
        foreach ($replacement in @('xyz', 'abcd')) {
            [IO.File]::WriteAllText($path, $replacement)
            Assert-InertFileRefused 'Installed image differs from its exact package input.'
        }
        [IO.File]::WriteAllText($path, 'abc')
    }
    foreach ($name in @('resources/app-update.yml', 'resources/relai-windows-bootstrap.json', 'Rel.AI MCP Electron.exe', 'latest.yml')) {
        $path = Join-Path $root $name
        [IO.File]::WriteAllText($path, 'abc')
        Assert-InertFileRefused 'The actual Portable extraction contains installer or updater metadata.'
        [IO.File]::Delete($path)
    }
    Test-PortableInnerFiles $root $pins
    Write-Output 'RELAI_STOCK_PORTABLE_FILES=exact-envelope bytes-digest role-refusals'
} finally { [IO.Directory]::Delete($root, $true) }
`, 'RELAI_STOCK_PORTABLE_FILES=exact-envelope bytes-digest role-refusals');
  const portableFailureControl = `
${portableFailureOutput}
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$root = [IO.Directory]::CreateTempSubdirectory('relai-stock-portable-stage-unit-').FullName
$private = 'PRIVATE SYNTHETIC PATH OR VALUE' + [char]10 + 'clipboard-withheld'
$version = '1.3.0'
$desktopAsarRelative = 'resources/app.asar'
$backendInput = @{ Sha = ('b' * 64) }
$desktopFiles = @{ ($desktopAsarRelative) = @{ Sha = ('c' * 64) } }
function Get-ExactFile([string] $Path) {
    @{ Sha = (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant() }
}
function Assert-SameFile([string] $Path, $Expected) {
    if ((Get-ExactFile $Path).Sha -cne $Expected.Sha) { throw 'Inert bad file.' }
    if ($script:kind -ceq 'last' -and $Path -ceq $PortableArtifact) { throw $private }
}
function node { $global:LASTEXITCODE = 0; '{}' }
function Stop-InertNativeTurn([ref] $Step, [string] $Value) { $Step.Value = $Value; throw $private }
function Invoke-ExactPortableWrapper($Image, $InputProof, $Pins, [bool] $Withhold, [ref] $Step) {
    $script:turns.Add($Withhold)
    if ($script:kind -ceq 'first') { Stop-InertNativeTurn $Step 'observer-peer' }
    if ($script:kind -ceq 'malformed') { Stop-InertNativeTurn $Step $private }
    if ($script:kind -ceq 'withheld' -and $Withhold) { Stop-InertNativeTurn $Step 'clipboard-withheld' }
}
function Assert-InertFailure([string] $Kind, [string] $Expected, [int] $Count) {
    $script:kind = $Kind
    $script:turns = [Collections.Generic.List[bool]]::new()
    $TestRoot = Join-Path $root $Kind
    [void][IO.Directory]::CreateDirectory($TestRoot)
    $Artifact = Join-Path $TestRoot 'inert-installer.exe'
    $PortableArtifact = Join-Path $TestRoot "Rel.AI-MCP-Portable-$version.exe"
    [IO.File]::WriteAllText($PortableArtifact, 'not an executable')
    $PortableSha = (Get-ExactFile $PortableArtifact).Sha
    $actual = ''
    try { Assert-ExactShippedPortable } catch { $actual = $_.Exception.Message }
    if ($actual -cne "The shipped Windows Portable proof failed ($Expected)." -or
        $script:turns.Count -ne $Count -or $script:turns[0] -or ($Count -eq 2 -and -not $script:turns[1])) {
        throw 'The inert Portable verifier changed the first failure or ran a later effect.'
    }
}
try {
    Assert-InertFailure 'first' 'phase=positive step=observer-peer' 1
    Assert-InertFailure 'malformed' 'phase=positive' 1
    Assert-InertFailure 'withheld' 'phase=withheld step=clipboard-withheld' 2
    Assert-InertFailure 'last' 'phase=withheld step=archive-final-image' 2
    foreach ($bad in @('', 'OBSERVER-PEER', 'observer-peer ', ('observer-peer' + [char]10), $private)) {
        if (Get-StockPortableFailureDetail $bad) { throw 'Untrusted Portable diagnostic escaped.' }
    }
    Write-Output 'RELAI_STOCK_PORTABLE_FAILURE_DETAIL=fixed-first no-later-pass'
} finally { [IO.Directory]::Delete($root, $true) }
`;
  runStrictControl(portableFailureControl, 'RELAI_STOCK_PORTABLE_FAILURE_DETAIL=fixed-first no-later-pass');
  // Drive the held-wrapper loop with inert rows and simulated time at
  // the deadline and just before it. No fixture supplies an accepted child.
  const extractionLoop = portableWindowsFixture.slice(portableWindowsFixture.indexOf("$phase = 'extraction'"),
    portableWindowsFixture.indexOf("$FailureStep.Value = 'extraction-files'"));
  runStrictControl(`
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
${portableFailureFilter}
${portableWindowsFixture.slice(portableWindowsFixture.indexOf('function Get-PortableChild'),
    portableWindowsFixture.indexOf('function Open-PortableProcess'))}
function Get-CimInstance($ClassName, $Filter) {
    $script:queries++
    if ($ClassName -cne 'Win32_Process' -or $Filter -cne "ParentProcessId = $($self.Id)") { throw 'Wrong query.' }
    if ($kind -ceq 'error') { throw 'PRIVATE INERT QUERY ERROR' }
    $hit = @{ Name = 'Rel.AI MCP.exe'; ExecutablePath = [Environment]::ProcessPath }
    if ($kind -ceq 'duplicate') { return $hit, $hit }
    if ($kind -ceq 'match' -or ($kind -ceq 'near-cap' -and $script:queries -eq 2)) { return $hit }
    if ($kind -ceq 'query-overrun' -and $script:queries -eq 2) {
        $extractionWatch.Elapsed = [TimeSpan]::FromSeconds(120)
        return $hit
    }
    return @{ Name = 'other.exe' }
}
function Assert-PortablePath { throw 'Stop at identity check.' }
function Start-Sleep([int] $Milliseconds) {
    if ($Milliseconds -ne 150 -or $script:queries -ne 1) { throw 'Unexpected polling.' }
    $time = if ($kind -cin @('near-cap', 'query-overrun')) { 119 } else { 120 }
    Set-Variable -Scope 1 -Name extractionWatch -Value @{ Elapsed = [TimeSpan]::FromSeconds($time) }
    if ($kind -ceq 'late-exit') { Set-Variable -Scope 1 -Name outerProcess -Value @{ HasExited = $true } }
}
function Assert-ExtractionFailure($Kind, $Expected, $Count) {
    $script:queries = 0
    $step = ''
    $FailureStep = [ref]$step
    $inner = $null
    $ownedTemp = ''
    $outerProcess = if ($Kind -ceq 'exited') { @{ HasExited = $true } } else { $self }
    try {
${extractionLoop}
    } catch {
        if ((Get-StockPortableFailureDetail $step) -ceq " step=$Expected" -and $script:queries -eq $Count) { return }
    }
    throw 'Unexpected Portable extraction failure or additional query.'
}
$self = [Diagnostics.Process]::GetCurrentProcess()
try {
    Assert-ExtractionFailure 'exited' 'extraction-outer-exited' 0
    Assert-ExtractionFailure 'error' 'extraction-child-query' 1
    Assert-ExtractionFailure 'duplicate' 'extraction-child-ambiguous' 1
    Assert-ExtractionFailure 'miss' 'extraction-timeout-live' 1
    Assert-ExtractionFailure 'late-exit' 'extraction-outer-exited' 1
    Assert-ExtractionFailure 'match' 'extraction-identity' 1
    Assert-ExtractionFailure 'near-cap' 'extraction-identity' 2
    Assert-ExtractionFailure 'query-overrun' 'extraction-timeout-live' 2
    Write-Output 'RELAI_STOCK_PORTABLE_EXTRACTION=held-wrapper fixed-first no-later-query'
} finally { $self.Dispose() }
`, 'RELAI_STOCK_PORTABLE_EXTRACTION=held-wrapper fixed-first no-later-query');
  const portableSuccessorWait = portableWindowsFixture.slice(portableWindowsFixture.indexOf('function Set-PortableLogoutSuccessorWaitFailure'),
    portableWindowsFixture.indexOf('function Invoke-PortableKeepDataLogout'));
  runStrictControl(`
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
${portableSuccessorWait}
${portableFailureFilter}
function Assert-InertSuccessorWait($Wrapper, $Inner, [string] $Expected) {
    $step = 'logout-successor-query'
    Set-PortableLogoutSuccessorWaitFailure $Wrapper $Inner ([ref]$step)
    if ((Get-StockPortableFailureDetail $step) -cne " step=$Expected") { throw 'Unmatched Portable failure.' }
}
$alive = @{ HasExited = $false }
$exited = @{ HasExited = $true }
Assert-InertSuccessorWait $alive $alive 'logout-successor-timeout-live'
Assert-InertSuccessorWait $exited $alive 'logout-successor-outer-exited'
Assert-InertSuccessorWait $exited @{ HasExited = $true; ExitCode = 119 } 'logout-successor-inner-exit-119'
Assert-InertSuccessorWait $alive @{ HasExited = $true; ExitCode = 78 } 'logout-successor-inner-exit-78'
Assert-InertSuccessorWait $alive @{ HasExited = $true; ExitCode = 12345 } 'logout-successor-inner-exited'
Assert-InertSuccessorWait $alive $exited 'logout-successor-inner-exited'
Write-Output 'RELAI_STOCK_PORTABLE_SUCCESSOR_WAIT=fixed-held-exit no-private-data'
`, 'RELAI_STOCK_PORTABLE_SUCCESSOR_WAIT=fixed-held-exit no-private-data');
  const portableWrapperDrain = portableWindowsFixture.slice(portableWindowsFixture.indexOf("$FailureStep.Value = 'wrapper-inner-exit'"),
    portableWindowsFixture.indexOf("$FailureStep.Value = 'wrapper-port'"));
  runStrictControl(`
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
${portableFailureFilter}
Add-Type -Path (Join-Path (Get-Location) 'test/fixtures/stock-installed-windows-clipboard.cs')
function New-InertProcess([bool] $Exited, [int] $ExitCode, [int] $Wait) {
    $process = [pscustomobject]@{ Exited = $Exited; ExitCode = $ExitCode; Wait = $Wait }
    Add-Member -InputObject $process -MemberType ScriptMethod -Name WaitForExit -Value {
        param($milliseconds)
        if ($this.Wait -ne $milliseconds) { throw 'Wrong held-process deadline.' }
        return $this.Exited
    }
    return $process
}
function Test-Path([string] $LiteralPath) {
    if ($LiteralPath -cne $extracted) { throw 'Wrong extraction path.' }
    return $leftover
}
function Assert-InertWrapperDrain($Inner, $OuterProcess, [bool] $Withhold, [string] $Tail, [bool] $Leftover, [string] $Expected,
    [string] $ownedTemp = '', [string] $extracted = 'inert exact extraction') {
    $step = ''
    $handler = $null
    $FailureStep = [ref]$step
    $observer = [IO.MemoryStream]::new([Text.Encoding]::ASCII.GetBytes($Tail), $false)
    try {
        try {
${portableWrapperDrain}
        } catch {
            if ($Expected -and (Get-StockPortableFailureDetail $step) -ceq " step=$Expected") { return }
            throw
        }
        if ($Expected) { throw 'The wrapper drain failure was not rejected.' }
    } finally { $observer.Dispose() }
}
$innerOk = New-InertProcess $true 0 5000
$outerOk = New-InertProcess $true 0 8000
$innerNonzero = New-InertProcess $true 78 5000
$outerNonzero = New-InertProcess $true 78 8000
Assert-InertWrapperDrain (New-InertProcess $false 0 5000) $outerOk $false '' $false 'wrapper-inner-exit'
Assert-InertWrapperDrain $innerOk (New-InertProcess $false 0 8000) $false '' $false 'wrapper-outer-exit'
Assert-InertWrapperDrain $innerNonzero $outerNonzero $false '' $false 'wrapper-inner-status'
Assert-InertWrapperDrain $innerOk $outerNonzero $false '' $false 'wrapper-outer-status'
Assert-InertWrapperDrain $innerOk $outerOk $false "inert unexpected frame\`n" $false 'wrapper-observer-eof'
Assert-InertWrapperDrain $innerOk $outerOk $false 'inert partial frame' $false 'wrapper-observer-eof'
Assert-InertWrapperDrain $innerOk $outerOk $false '' $true 'wrapper-extraction-retirement'
Assert-InertWrapperDrain $innerOk $outerOk $false '' $false ''
Assert-InertWrapperDrain $innerNonzero $outerNonzero $true '' $false ''
$root = [IO.Directory]::CreateTempSubdirectory('relai-portable-residue-unit-').FullName
$owned = Join-Path $root 'portable-positive-temp'
$leaf = Join-Path $owned 'fixture'
$file = Join-Path $leaf 'inert'
$child = Join-Path $leaf 'child'
$redirect = Join-Path $root 'redirect'
$nestedRedirect = Join-Path $leaf 'nested-redirect'
function Assert-Residue($Parent, $Path, $Expected) {
    Assert-InertWrapperDrain $innerOk $outerOk $false '' $true $Expected $Parent $Path
}
try {
    [void][IO.Directory]::CreateDirectory($leaf)
    Assert-Residue $owned $leaf 'wrapper-extraction-empty-root'
    [void][IO.Directory]::CreateDirectory($child)
    [IO.File]::WriteAllText((Join-Path $child 'nested-private-name'), 'inert')
    Assert-Residue $owned $leaf 'wrapper-extraction-child-directory'
    $held = [IO.File]::Open($file, 'CreateNew', 'Write', 'None')
    try { Assert-Residue $owned $leaf 'wrapper-extraction-file-entry' } finally { $held.Dispose() }
    [IO.File]::SetAttributes($file, [IO.FileAttributes]::ReadOnly)
    Assert-Residue $owned $leaf 'wrapper-extraction-readonly-file'
    [IO.File]::SetAttributes($file, [IO.FileAttributes]::Normal)
    # Unknown files and near matches must stay generic. Known names are
    # classified from the held directory even with exclusive file locks.
    [IO.File]::WriteAllText((Join-Path $leaf 'Rel.AI MCP.exe.private'), 'inert')
    [IO.File]::WriteAllText((Join-Path $leaf 'private.dll'), 'inert')
    [void][IO.Directory]::CreateDirectory((Join-Path $child 'Rel.AI MCP.exe'))
    Assert-Residue $owned $leaf 'wrapper-extraction-file-entry'
    function Assert-RootEntry($Name, $Expected) {
        $locked = [IO.File]::Open((Join-Path $leaf $Name), 'CreateNew', 'Write', 'None')
        try { Assert-InertWrapperDrain $innerOk $outerOk $true '' $true $Expected $owned $leaf }
        finally { $locked.Dispose() }
    }
    Assert-RootEntry 'resources.pak' 'wrapper-extraction-runtime-data'
    Assert-RootEntry 'ffmpeg.dll' 'wrapper-extraction-runtime-module'
    Assert-RootEntry 'electron_wer.dll' 'wrapper-extraction-wer-module'
    Assert-RootEntry 'Rel.AI MCP Portable Electron.exe' 'wrapper-extraction-electron-image'
    Assert-RootEntry 'Rel.AI MCP.exe' 'wrapper-extraction-both-images'
    [IO.File]::Delete((Join-Path $leaf 'Rel.AI MCP Portable Electron.exe'))
    Assert-Residue $owned $leaf 'wrapper-extraction-launcher-image'
    Assert-Residue $leaf $owned 'wrapper-extraction-retirement'
    Assert-Residue $owned ($owned + '\\..\\portable-positive-temp\\fixture') 'wrapper-extraction-retirement'
    # A junction as the selected leaf, parent or earlier ancestor must not
    # provide a listing. A direct child junction is only an entry, not a root.
    [void](New-Item -ItemType Junction -Path $redirect -Target $owned)
    try {
        Assert-Residue $root $redirect 'wrapper-extraction-retirement'
        Assert-Residue $redirect (Join-Path $redirect 'fixture') 'wrapper-extraction-retirement'
        $indirect = Join-Path $redirect 'fixture'
        Assert-Residue $indirect (Join-Path $indirect 'child') 'wrapper-extraction-retirement'
    } finally { [IO.Directory]::Delete($redirect) }
    $outside = [IO.Directory]::CreateDirectory((Join-Path $root 'outside')).FullName
    [void](New-Item -ItemType Junction -Path $nestedRedirect -Target $outside)
    try { Assert-Residue $owned $leaf 'wrapper-extraction-reparse-entry' }
    finally { [IO.Directory]::Delete($nestedRedirect) }
} finally {
    if ([IO.File]::Exists($file)) { [IO.File]::SetAttributes($file, [IO.FileAttributes]::Normal) }
    [IO.Directory]::Delete($root, $true)
}
Write-Output 'RELAI_STOCK_PORTABLE_WRAPPER_DRAIN=fixed-first exact-existing-predicates'
`, 'RELAI_STOCK_PORTABLE_WRAPPER_DRAIN=fixed-first exact-existing-predicates');
  const portableOuterImageControl = `
${portableLaunchAccessDenied}
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
Add-Type -Path (Join-Path (Get-Location) 'test/fixtures/stock-installed-windows-clipboard.cs')
$runtime = [Diagnostics.Process]::GetCurrentProcess()
$invalid = [Microsoft.Win32.SafeHandles.SafeProcessHandle]::new([IntPtr]::Zero, $false)
try {
    $held = $runtime.SafeHandle
    $expected = [Environment]::ProcessPath
    if ([RelaiStockInstalledClipboard]::ObservePortableOuterImage($held, [uint32]$runtime.Id, $expected) -cne 'outer-image-verified' -or
        [RelaiStockInstalledClipboard]::ObservePortableOuterImage($held, [uint32]$runtime.Id, ($expected + '.wrong')) -cne 'outer-image-mismatch' -or
        [RelaiStockInstalledClipboard]::ObservePortableOuterImage($held, [uint32]$runtime.Id, 'relative.exe') -cne 'outer-image-mismatch' -or
        [RelaiStockInstalledClipboard]::ObservePortableOuterImage($held, ([uint32]$runtime.Id + [uint32]1), $expected) -cne 'outer-handle' -or
        [RelaiStockInstalledClipboard]::ObservePortableOuterImage($invalid, [uint32]$runtime.Id, $expected) -cne 'outer-handle') {
        throw 'The held-process outer image did not enforce its exact path and handle.'
    }
    $base = 'wrapper-extraction-electron-image'
    foreach ($sample in @(
        @(10, 20, 9, '-handler-before-inner'), @(10, 20, 12, '-handler-between-exits'),
        @(10, 20, 21, '-handler-after-outer'), @(10, 20, 10, ''), @(10, 20, 20, ''),
        @(20, 10, 15, ''), @(10, 10, 15, ''), @(0, 10, 11, ''), @(10, 20, 0, '')
    )) {
        if ([RelaiStockInstalledClipboard]::PortableExitOrder($sample[0], $sample[1], $sample[2]) -cne ($base + $sample[3])) {
            throw 'The Portable handler observation overstated the recorded exit order.'
        }
    }
    foreach ($created in @(9, 10, 11, 20, 21)) {
        if ([RelaiStockInstalledClipboard]::PortableGenerationPrecedesQuery(10, $created, 20) -ne ($created -eq 11)) {
            throw 'A stale, tied or recycled handler candidate was accepted.'
        }
    }
    if ([RelaiStockInstalledClipboard]::LivePortableObservation($invalid) -or
        [RelaiStockInstalledClipboard]::HoldPortableObservation($runtime, $runtime.Id, $expected, [DateTime]::UtcNow.ToFileTimeUtc())) {
        throw 'The diagnostic accepted an invalid handle or the Main itself.'
    }
    $denied = [ComponentModel.Win32Exception]::new(5)
    $wrapped = [InvalidOperationException]::new('inert wrapper', $denied)
    if (-not (Test-StockPortableLaunchAccessDenied $denied) -or
        -not (Test-StockPortableLaunchAccessDenied $wrapped) -or
        (Test-StockPortableLaunchAccessDenied ([ComponentModel.Win32Exception]::new(299))) -or
        (Test-StockPortableLaunchAccessDenied ([InvalidOperationException]::new('Access denied')))) {
        throw 'Expected exact native access-denied classification only.'
    }
    Write-Output 'RELAI_STOCK_PORTABLE_OUTER_IMAGE=exact-held-path wrong-path-pid-handle-refused'
} finally { $invalid.Dispose(); $runtime.Dispose() }
`;
  runStrictControl(portableOuterImageControl, 'RELAI_STOCK_PORTABLE_OUTER_IMAGE=exact-held-path wrong-path-pid-handle-refused');
  const ordinaryPackageCoordinatorControl = `
${ordinaryPackageCoordinator}
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
function Invoke-OrdinaryInstalledNsisProof {
    $script:calls.Add('nsis')
    if ($script:nsis -cne 'pass') {
        $failure = [InvalidOperationException]::new('first NSIS failure')
        if ($script:nsis -ceq 'retired') { $failure.Data['RelaiOwnedNsisLogoutRetired'] = $true }
        if ($script:nsis -ceq 'text') { $failure.Data['RelaiOwnedNsisLogoutRetired'] = 'true' }
        throw $failure
    }
}
function Assert-OrdinaryPortableHandoffSafe {
    $script:calls.Add('handoff')
    if ($script:unsafe) { throw 'unsafe shared fixture' }
}
function Invoke-OrdinaryShippedPortableProof {
    $script:calls.Add('portable')
    if ($script:portable) { throw 'original Portable failure' }
}
function Assert-OrdinaryInstalledNsisInputs {
    $script:calls.Add('parity')
    $script:parityCheckCount += 1
    if ($script:parityAt -eq $script:parityCheckCount) { throw 'changed release input' }
}
function Write-OrdinaryInstalledNsisProof { $script:calls.Add('nsis-receipt') }
function Assert-PackageOutcome($nsisMode, $unsafe, $portable, $parityAt, $expectedCalls, $expectedErrors, $expectedOutcome) {
    $script:calls = [Collections.Generic.List[string]]::new()
    $script:nsis = $nsisMode
    $script:unsafe = $unsafe
    $script:portable = $portable
    $script:parityAt = $parityAt
    $script:parityCheckCount = 0
    $messages = [Collections.Generic.List[string]]::new()
    $outcome = 'pass'
    try {
        Invoke-OrdinaryWindowsPackageProofs 2>&1 | ForEach-Object {
            if ($_ -isnot [Management.Automation.ErrorRecord]) { throw 'Unexpected proof output.' }
            $messages.Add($_.Exception.Message)
        }
    } catch { $outcome = $_.Exception.Message }
    if (($script:calls -join ',') -cne $expectedCalls -or
        ($messages -join ',') -cne $expectedErrors -or $outcome -cne $expectedOutcome) {
        throw 'Unverified independent Windows package outcome.'
    }
}
Assert-PackageOutcome 'pass' $false $false 0 'nsis,parity,handoff,portable,parity,nsis-receipt' '' 'pass'
Assert-PackageOutcome 'retired' $false $false 0 'nsis,parity,handoff,portable,parity' 'first NSIS failure' 'Ordinary Windows acceptance failed (nsis=failed portable=passed).'
Assert-PackageOutcome 'retired' $false $true 0 'nsis,parity,handoff,portable,parity' 'first NSIS failure,original Portable failure' 'Ordinary Windows acceptance failed (nsis=failed portable=failed).'
Assert-PackageOutcome 'uncertain' $false $false 0 'nsis,parity' 'first NSIS failure' 'Ordinary Windows acceptance failed (nsis=failed portable=not-run).'
Assert-PackageOutcome 'text' $false $false 0 'nsis,parity' 'first NSIS failure' 'Ordinary Windows acceptance failed (nsis=failed portable=not-run).'
Assert-PackageOutcome 'pass' $true $false 0 'nsis,parity,handoff,parity' 'unsafe shared fixture' 'Ordinary Windows acceptance failed (nsis=failed portable=not-run).'
Assert-PackageOutcome 'retired' $true $false 0 'nsis,parity,handoff,parity' 'first NSIS failure,unsafe shared fixture' 'Ordinary Windows acceptance failed (nsis=failed portable=not-run).'
Assert-PackageOutcome 'pass' $false $true 0 'nsis,parity,handoff,portable,parity,nsis-receipt' 'original Portable failure' 'Ordinary Windows acceptance failed (nsis=passed portable=failed).'
Assert-PackageOutcome 'retired' $false $false 1 'nsis,parity,parity' 'first NSIS failure,changed release input' 'Ordinary Windows acceptance failed (nsis=failed portable=not-run).'
Assert-PackageOutcome 'pass' $false $false 2 'nsis,parity,handoff,portable,parity' 'changed release input' 'Ordinary Windows acceptance failed (nsis=failed portable=passed).'
Write-Output 'RELAI_ORDINARY_WINDOWS_PACKAGE_OUTCOMES=verified'
`;
  runStrictControl(ordinaryPackageCoordinatorControl, 'RELAI_ORDINARY_WINDOWS_PACKAGE_OUTCOMES=verified');
  const ownedNsisRetirement = logoutVerifier.slice(logoutVerifier.indexOf('        $failure = [InvalidOperationException]::new("The installed keep-data Logout'),
    logoutVerifier.indexOf('        throw $failure') + '        throw $failure'.length);
  const replacementCustody = logoutVerifier.slice(logoutVerifier.indexOf('function Test-InstalledLogoutReplacementCustody'),
    logoutVerifier.indexOf('function Assert-InstalledLogoutRoundtrip'));
  const nsisRetirementControl = `
${replacementCustody}
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$launcher = 'inert setup launcher'
$electron = 'inert exact main'
$handle = [pscustomobject]@{ IsClosed = $false; IsInvalid = $false }
function New-InertHeldProcess($id, $session, $image, $start) {
    [pscustomobject]@{ SafeHandle = $handle; HasExited = $false; Id = $id; SessionId = $session;
        StartTime = $start; MainModule = [pscustomobject]@{ FileName = $image } } |
        Add-Member -MemberType ScriptMethod -Name Refresh -Value {} -PassThru
}
$started = [DateTime]::UtcNow
$rootProcess = New-InertHeldProcess 1 4 $launcher $started
$exactMain = New-InertHeldProcess 2 4 $electron ($started.AddSeconds(1))
foreach ($wrong in @(
    (New-InertHeldProcess 2 4 'other main image' ($started.AddSeconds(1))),
    (New-InertHeldProcess 3 4 $electron ($started.AddSeconds(1))),
    (New-InertHeldProcess 2 5 $electron ($started.AddSeconds(1))),
    (New-InertHeldProcess 2 4 $electron ($started.AddSeconds(-1)))
)) {
    if (Test-InstalledLogoutReplacementCustody $rootProcess $wrong $handle 1 2 4) {
        throw 'A retained but different Main was accepted.'
    }
}
if ((Test-InstalledLogoutReplacementCustody $rootProcess $exactMain ([pscustomobject]@{ IsClosed = $true; IsInvalid = $false }) 1 2 4) -or
    (Test-InstalledLogoutReplacementCustody $rootProcess $exactMain $handle 7 2 4)) {
    throw 'A closed or different launcher/desktop handle was accepted.'
}
$exactMain.HasExited = $true
if (Test-InstalledLogoutReplacementCustody $rootProcess $exactMain $handle 1 2 4) { throw 'An exited Main was accepted.' }
$exactMain.HasExited = $false
$confirmed = Test-InstalledLogoutReplacementCustody $rootProcess $exactMain $handle 1 2 4
if ($confirmed -isnot [bool] -or -not $confirmed) { throw 'Exact post-failure process custody was not observed.' }
function Test-LogoutRetired($phase, $replacementStep, $oldNormallyDrained, $replacementCustodyVerified,
    $replacementLauncherExited, $replacementMainExited, $cleanup, $expected) {
    $failed = $true
    $detail = ''
    try {
${ownedNsisRetirement}
    } catch {
        $value = $_.Exception.Data['RelaiOwnedNsisLogoutRetired']
        if (($value -is [bool] -and $value) -ne $expected) { throw 'Unexpected owned NSIS retirement proof.' }
    }
}
$late = 'setup-route-not-recorded'
Test-LogoutRetired 'replacement' $late $true $confirmed $true $true 'verified' $true
Test-LogoutRetired 'replacement' $late $true $false $true $true 'verified' $false
Test-LogoutRetired 'replacement' $late $false $confirmed $true $true 'verified' $false
Test-LogoutRetired 'replacement' $late $true $confirmed $false $true 'verified' $false
Test-LogoutRetired 'replacement' $late $true $confirmed $true $false 'verified' $false
Test-LogoutRetired 'replacement' $late $true $confirmed $true $true 'failed' $false
Test-LogoutRetired 'replacement' 'electron-continuity' $true $confirmed $true $true 'verified' $false
Test-LogoutRetired 'replacement' 'setup-controller-marker-invalid' $true $confirmed $true $true 'verified' $false
Test-LogoutRetired 'old-drain' $late $true $confirmed $true $true 'verified' $false
Test-LogoutRetired 'preservation' $late $true $confirmed $true $true 'verified' $false
Write-Output 'RELAI_ORDINARY_WINDOWS_NSIS_RETIREMENT=verified'
`;
  runStrictControl(nsisRetirementControl, 'RELAI_ORDINARY_WINDOWS_NSIS_RETIREMENT=verified');

  const exactFileAssertions = logoutVerifier.slice(logoutVerifier.indexOf('function Get-ExactFile'),
    logoutVerifier.indexOf('foreach ($directory in @($Install, $Unpacked, $TestRoot))'));
  const startupReader = startupEvidenceSource.slice(0, startupEvidenceSource.indexOf('function Get-InstalledLogoutStartupEvidence'));
  const portableHandoffControl = `
${exactFileAssertions}
${startupReader}
${portableHandoff}
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$TestRoot = [IO.Directory]::CreateTempSubdirectory('relai-ordinary-handoff-unit-').FullName
try {
    $profile = [IO.Directory]::CreateDirectory((Join-Path $TestRoot 'profile')).FullName
    $state = [IO.Directory]::CreateDirectory((Join-Path $TestRoot 'state')).FullName
    $version = '1.3.0'
    $port = 12345
    $lifecycle = Join-Path $profile 'desktop-lifecycle.json'
    $valid = '{"version":"1.3.0","running":true}'
    [IO.File]::WriteAllText($lifecycle, $valid)
    $env:REL_AI_MCP_CONFIG = Join-Path $state 'config.json'
    [IO.File]::WriteAllText($env:REL_AI_MCP_CONFIG, '{"inert":true}')
    $baseConfigInput = Get-ExactFile $env:REL_AI_MCP_CONFIG
    $script:active = $false
    $script:processQueryFails = $false
    $script:listenerMode = 'absent'
    $script:invalidOwner = $false
    function Get-CimInstance {
        [CmdletBinding()] param($ClassName, $Property, $Filter)
        if ($ClassName -cne 'Win32_Process' -or $Property -cne 'Name' -or -not $Filter.Contains("Name = 'relai-mcp.exe'")) {
            throw 'unexpected process query'
        }
        if ($script:processQueryFails) { throw [UnauthorizedAccessException]::new('inert denied process query') }
        if ($script:active) { return @{ Name = 'Rel.AI MCP Electron.exe' } }
    }
    function Get-NetTCPConnection {
        [CmdletBinding()] param()
        switch -CaseSensitive ($script:listenerMode) {
            'other' { return [pscustomobject]@{ State = 'Listen'; LocalPort = $port + 1 } }
            'busy' { return [pscustomobject]@{ State = 'Listen'; LocalPort = $port } }
            'denied' { Write-Error -Exception ([UnauthorizedAccessException]::new('inert denied listener query')) }
            'partial' {
                [pscustomobject]@{ State = 'Listen'; LocalPort = $port + 1 }
                Write-Error 'inert enumeration failed after a different listener'
            }
        }
    }
    function Assert-StockClipboardProfile($Directory) {
        if ($Directory -cne $state -or $script:invalidOwner) { throw 'inert profile not owned' }
    }
    function Assert-HandoffRefusal($expected) {
        $message = ''
        try { Assert-OrdinaryPortableHandoffSafe } catch { $message = $_.Exception.Message }
        if ($message -cne $expected) { throw 'Unexpected unsafe Portable handoff.' }
    }
    Assert-OrdinaryPortableHandoffSafe
    if ([IO.File]::ReadAllText($lifecycle) -cne $valid) { throw 'The shared lifecycle was modified.' }
    $script:active = $true
    Assert-HandoffRefusal 'A Rel.AI process remained after the installed NSIS fixture.'
    $script:active = $false
    $script:processQueryFails = $true
    Assert-HandoffRefusal 'Could not verify the retired NSIS process and listener census before Portable.'
    $script:processQueryFails = $false
    $script:listenerMode = 'other'
    Assert-OrdinaryPortableHandoffSafe
    $script:listenerMode = 'busy'
    Assert-HandoffRefusal 'The retired NSIS fixture port still has a listener.'
    foreach ($mode in @('denied', 'partial')) {
        $script:listenerMode = $mode
        Assert-HandoffRefusal 'Could not verify the retired NSIS process and listener census before Portable.'
    }
    $script:listenerMode = 'absent'
    $script:invalidOwner = $true
    Assert-HandoffRefusal 'inert profile not owned'
    $script:invalidOwner = $false
    foreach ($invalid in @('inert malformed lifecycle', '{"version":"other","running":true}', '{"version":"1.3.0","running":"true"}')) {
        [IO.File]::WriteAllText($lifecycle, $invalid)
        Assert-HandoffRefusal 'The exact disposable lifecycle is not safe for the separate Portable proof.'
    }
    [IO.File]::WriteAllText($lifecycle, $valid)
    $retained = Join-Path $state '.env.bak'
    [IO.File]::WriteAllText($retained, 'inert saved credential fixture')
    Assert-HandoffRefusal 'Prior NSIS connection material remains; Portable was not admitted.'
    [IO.File]::Delete($retained)
    [IO.File]::WriteAllText($env:REL_AI_MCP_CONFIG, '{"inert":false}')
    Assert-HandoffRefusal 'Installed image differs from its exact package input.'
    Write-Output 'RELAI_ORDINARY_WINDOWS_PORTABLE_HANDOFF=verified'
} finally { [IO.Directory]::Delete($TestRoot, $true) }
`;
  runStrictControl(portableHandoffControl, 'RELAI_ORDINARY_WINDOWS_PORTABLE_HANDOFF=verified');

  runStrictControl(`
${withheldCloseSource}
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$prior = '{"running":false,"launchId":"prior","launchCount":1,"lastCleanExitAt":"2026-01-01T00:00:00.000Z"}' | ConvertFrom-Json -AsHashtable
$before = '{"running":true,"launchId":"withheld","launchCount":2,"lastCleanExitAt":"2026-01-01T00:00:00.000Z"}' | ConvertFrom-Json -AsHashtable
Assert-StockClipboardWithheldClose $prior $before $before
function Reject-DifferentClose($Previous, $Current, $Saved) {
    $rejected = $false
    try { Assert-StockClipboardWithheldClose $Previous $Current $Saved } catch { $rejected = $true }
    if (-not $rejected) { throw 'Incorrect Clipboard lifecycle acknowledged.' }
}
foreach ($part in @(
    @{ running = $false }, @{ running = 'true' }, @{ launchId = 'foreign' }, @{ launchCount = 3 },
    @{ lastCleanExitAt = 'unknown' }, @{ lastCleanExitAt = $null }
)) {
    $saved = @{} + $before
    foreach ($key in $part.Keys) { $saved[$key] = $part[$key] }
    Reject-DifferentClose $prior $before $saved
}
$old = @{} + $prior
$old['running'] = $true
Reject-DifferentClose $old $before $before
$old = @{} + $prior
$old['launchId'] = $before.launchId
Reject-DifferentClose $old $before $before
$old = @{} + $prior
$old['launchCount'] = 0
Reject-DifferentClose $old $before $before
Write-Output 'RELAI_WINDOWS_CLIPBOARD_WITHHELD_CLOSE=verified'
`, 'RELAI_WINDOWS_CLIPBOARD_WITHHELD_CLOSE=verified');


  runStrictControl(`
${clipboardRefusalMarker}
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$prefix = 'REL_AI_ACCEPTANCE_CLIPBOARD_REFUSAL='
foreach ($stage in @('claim-pipe-connect', 'claim-pipe-peer',
    'claim-pipe-probe-early-bytes', 'claim-pipe-probe-accept-write',
    'claim-pipe-probe-read', 'claim-pipe-probe-shape', 'claim-pipe-probe-extra-bytes',
    'claim-pipe-probe-echo-write', 'claim-pipe-probe-main', 'claim-pipe-probe-deadline',
    'claim-pipe-probe-package', 'claim-pipe-probe-peer',
    'claim-frame', 'claim-profile-selection', 'claim-profile-mismatch',
    'claim-decode-encoding', 'claim-decode-prefix', 'claim-decode-syntax', 'claim-decode-schema',
    'claim-decode-protocol', 'claim-decode-digest',
    'worker-launch', 'owner-recheck', 'worker-precheck', 'worker-drain')) {
    if ((Get-StockClipboardLauncherRefusal ($prefix + $stage)) -cne $stage) {
        throw 'Exact private Clipboard phase not admitted.'
    }
}
$pipeState = 'claim-pipe-probe-pipe-state'
foreach ($peek in @('after-peer', 'before-accept', 'before-echo')) {
    foreach ($failure in @('broken-pipe', 'not-connected', 'no-data', 'access-denied',
        'invalid-handle', 'io-pending', 'other')) {
        $stage = "$pipeState pipe_peek=$peek pipe_error=$failure"
        if ((Get-StockClipboardLauncherRefusal ($prefix + $stage)) -cne $stage) {
            throw 'Exact private pipe-state witness not admitted.'
        }
    }
}
foreach ($line in @($null, '', ($prefix + 'CLAIM-FRAME'), ($prefix + 'claim-frame extra'), ('text ' + $prefix + 'claim-frame'),
    ($prefix + 'claim-frame' + [char]10 + $prefix + 'claim-decode-prefix'), ($prefix + 'claim-profile'),
    ($prefix + 'claim-decode'), ($prefix + 'claim-decode-schema wire'), ($prefix + 'claim-decode-x'),
    ($prefix + 'claim-pipe-probe'), ($prefix + 'claim-pipe-probe-read detail'),
    ($prefix + $pipeState), ($prefix + $pipeState + ' pipe_peek=before-echo'),
    ($prefix + $pipeState + ' pipe_peek=before-echo pipe_error=109'),
    ($prefix + $pipeState + ' pipe_peek=before-echo pipe_error=broken-pipe extra'),
    ($prefix + $pipeState + ' pipe_peek=after-accept pipe_error=broken-pipe'),
    ($prefix + $pipeState + ' pipe_peek=after-peer pipe_error=Broken-Pipe'),
    ($prefix + 'claim-pipe-probe-package' + [char]10 + $prefix + 'claim-pipe-probe-deadline'),
    ($prefix + 'opaque'), 'not a private witness')) {
    if ((Get-StockClipboardLauncherRefusal $line) -cne 'not-observed') {
        throw 'An untrusted Clipboard diagnostic was admitted.'
    }
}
Write-Output 'RELAI_WINDOWS_CLIPBOARD_REFUSAL_PHASES=verified'
`, 'RELAI_WINDOWS_CLIPBOARD_REFUSAL_PHASES=verified');

  runStrictControl(`
${clipboardConnectTimingMarker}
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$prefix = 'REL_AI_ACCEPTANCE_CLIPBOARD_REFUSAL=claim-pipe-probe-pipe-state pipe_peek=after-peer pipe_error=broken-pipe'
$valid = ' pre_gate_ms=0 post_gate_ms=4000 since_ready_ms=4200 post_checks=3'
if ((Get-StockClipboardConnectTiming ($prefix + $valid)) -cne $valid) { throw 'Expected bounded Connect timing.' }
$bounded = ' pre_gate_ms=30000 post_gate_ms=30000 since_ready_ms=30000 post_checks=1'
if ((Get-StockClipboardConnectTiming ($prefix + $bounded)) -cne $bounded) { throw 'Expected bounded Connect maximum.' }
foreach ($line in @($null, $prefix, ($prefix + $valid + ' extra=raw'),
    ($prefix + $valid + [char]10), ($prefix + $valid.Replace('4200','3999')),
    ($prefix + $valid.Replace('4200','30001')), ($prefix + $valid.Replace('pre_gate_ms=0','pre_gate_ms=00000')),
    ($prefix + $valid.Replace('post_gate_ms=4000','post_gate_ms=-4')),
    ($prefix + $valid.Replace('post_checks=3','post_checks=4')), (($prefix + $valid).Replace('after-peer','before-echo')),
    (($prefix + $valid).Replace('broken-pipe','access-denied')))) {
    if ($null -ne (Get-StockClipboardConnectTiming $line)) { throw 'Malformed Connect timing was admitted.' }
}
Write-Output 'RELAI_WINDOWS_CLIPBOARD_CONNECT_TIMING=verified'
`, 'RELAI_WINDOWS_CLIPBOARD_CONNECT_TIMING=verified');

  runStrictControl(`
${clipboardMainRefusalMarker}
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$since = [DateTimeOffset]'2026-01-01T00:00:00Z'
$until = $since.AddSeconds(5)
$stamp = "yyyy-MM-dd'T'HH:mm:ss.fff'Z'"
$row = [ordered]@{
    ts = $since.AddSeconds(1).ToString($stamp); level = 'warning'; source = 'desktop-clipboard'
    code = 'installed_clipboard_pre_accept_refusal'; message = 'Installed Clipboard carrier refused before acceptance.'
    details = [ordered]@{ stage = 'accept'; reason = 'timeout' }
}
function Assert-EarlyWitness([string] $Tail, [string] $Expected) {
    if ((Select-StockClipboardMainRefusal $Tail $since $until) -cne $Expected) {
        throw 'The isolated Clipboard Main refusal projection changed.'
    }
}
$absent = 'main_phase=not-observed'
$valid = ($row | ConvertTo-Json -Depth 3 -Compress)
Assert-EarlyWitness $valid 'main_phase=accept main_reason=timeout'
Assert-EarlyWitness ($valid + [char]10 + $valid) $absent
Assert-EarlyWitness ($valid.Replace('timeout','139')) $absent
Assert-EarlyWitness ($valid.Replace('timeout','Timeout')) $absent
Assert-EarlyWitness ($valid.Replace('"timeout"','"timeout unexpected"')) $absent
Assert-EarlyWitness ($valid.Replace('accept"','claim"')) $absent
Assert-EarlyWitness ($valid.Replace('desktop-clipboard','unknown')) $absent
Assert-EarlyWitness ($valid.Replace('"level":"warning"','"level":["warning"]')) $absent
Assert-EarlyWitness ($valid.Replace('"level":"warning"','"level":"warning","level":"warning"')) $absent
Assert-EarlyWitness ($valid.Replace('"reason":"timeout"','"reason":"timeout","reason":"timeout"')) $absent
Assert-EarlyWitness ($valid.Replace('"stage":"accept","reason":"timeout"','"stage":"connect","reason":"bad-frame"')) $absent
Assert-EarlyWitness ($valid.Replace('"reason":"timeout"','"reason":"not-pending"')) $absent
Assert-EarlyWitness ($valid.Replace('"stage":"accept","reason":"timeout"','"stage":"connect","reason":"not-pending"')) 'main_phase=connect main_reason=not-pending'
$row['unexpected'] = 'inert surplus field'
Assert-EarlyWitness ($row | ConvertTo-Json -Depth 3 -Compress) $absent
$row.Remove('unexpected')
Assert-EarlyWitness ($valid.Replace($row.ts,$since.AddSeconds(-1).ToString($stamp))) $absent
Assert-EarlyWitness ($valid.Replace($row.ts,$until.AddSeconds(1).ToString($stamp))) $absent
Assert-EarlyWitness ($valid.Replace($row.ts,'2026-02-31T00:00:01.000Z')) $absent
$row['repeatCount'] = 2
Assert-EarlyWitness ($row | ConvertTo-Json -Depth 3 -Compress) $absent
$row.Remove('repeatCount')
$row['details']['raw'] = 'inert private-looking text'
Assert-EarlyWitness ($row | ConvertTo-Json -Depth 3 -Compress) $absent
Write-Output 'RELAI_WINDOWS_CLIPBOARD_MAIN_REFUSAL=verified'
`, 'RELAI_WINDOWS_CLIPBOARD_MAIN_REFUSAL=verified');

  // Admit only fresh, current-user-owned directories and primary files.
  // Exercise the same Set-Content rewrite as the isolated installer does.
  runStrictControl(`
${privateClipboardProfile}
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$TestRoot = [IO.Directory]::CreateTempSubdirectory('relai-clipboard-profile-unit-').FullName
try {
    foreach ($name in @('bootstrap-state', 'portable-positive-state', 'portable-withheld-state')) {
        $dir = New-StockClipboardProfile $name
        if ($dir -cne (Join-Path $TestRoot $name)) { throw 'Unexpected profile path.' }
        $file = Join-Path $dir 'config.json'
        '{}' | Set-Content -LiteralPath $file -Encoding utf8NoBOM
        '{"version":7}' | Set-Content -LiteralPath $file -Encoding utf8NoBOM
        Assert-StockClipboardProfile $dir
        $rejected = $false
        try { New-StockClipboardProfile $name } catch { $rejected = $true }
        if (-not $rejected -or (Get-Content -LiteralPath $file -Raw).Trim() -cne '{"version":7}') {
            throw 'Existing profile was not preserved.'
        }
        [IO.File]::Delete($file)
        [IO.File]::WriteAllText($file, '{}')
        $rejected = $false
        try { Assert-StockClipboardProfile $dir } catch { $rejected = $true }
        if (-not $rejected) { throw 'Inherited file ACL was accepted without explicit fixture ownership.' }
    }
    Write-Output 'RELAI_WINDOWS_CLIPBOARD_FIXTURE_OWNER=verified'
} finally { [IO.Directory]::Delete($TestRoot, $true) }
`, 'RELAI_WINDOWS_CLIPBOARD_FIXTURE_OWNER=verified');

  runStrictControl(`
${writeStepSource}
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
function Assert-WriteStep($Code, $Expected) {
    $reply = @{ isError = $true; structuredContent = @{ ok = $false; errorCode = $Code; error = 'private fixture' } }
    $step = @(Get-StockClipboardWriteFailureStep $reply)
    if ($step.Count -ne 1 -or $step[0] -cne $Expected) { throw 'Unexpected Clipboard diagnostic.' }
}
foreach ($code in @('AUTHORIZATION_DENIED','COMPUTER_CONTROL_DISABLED','INVALID_TOOL_ARGUMENTS',
    'NATIVE_DESKTOP_TURN_UNAVAILABLE','NATIVE_DESKTOP_TURN_EXPIRED','CLIPBOARD_UNAVAILABLE',
    'CLIPBOARD_WRITE_OUTCOME_UNKNOWN')) {
    Assert-WriteStep $code "tool code=$code"
}
Assert-WriteStep 'private fixture' 'tool code=UNKNOWN'
Assert-WriteStep 'clipboard_unavailable' 'tool code=UNKNOWN'
Assert-WriteStep ('CLIPBOARD_UNAVAILABLE' + [char]0) 'tool code=UNKNOWN'
Assert-WriteStep @('CLIPBOARD_UNAVAILABLE') 'tool code=UNKNOWN'
Assert-WriteStep $null 'tool code=UNKNOWN'
if ((Get-StockClipboardWriteFailureStep @{ structuredContent = @{ ok = $true } }) -cne 'reply-shape') {
    throw 'A response-shape mismatch is not a public tool refusal.'
}
Write-Output 'RELAI_WINDOWS_CLIPBOARD_WRITE_CONTROL=verified'
`, 'RELAI_WINDOWS_CLIPBOARD_WRITE_CONTROL=verified');

  const startupControl = `
${startupEvidenceSource}
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$fixture = [IO.Directory]::CreateTempSubdirectory('relai-logout-startup-unit-').FullName
try {
    $lifecycle = Join-Path $fixture 'desktop-lifecycle.json'
    $diagnostics = [IO.Directory]::CreateDirectory((Join-Path $fixture 'diagnostics'))
    $log = Join-Path $diagnostics.FullName 'service.log'
    $startedAt = [DateTime]::UtcNow.AddSeconds(-5)
    $older = $startedAt.AddSeconds(-1).ToString('o')
    $fresh = $startedAt.AddSeconds(1).ToString('o')
    $before = @{ launchCount = 7; launchId = 'synthetic-prior'; lastCleanExitAt = $older }
    function Assert-StartupEvidence([string] $Expected) {
        $actual = @(Get-InstalledLogoutStartupEvidence $before $lifecycle $startedAt)
        if ($actual.Count -ne 1 -or $actual[0] -cne $Expected) { throw 'Unexpected bounded Logout startup evidence.' }
    }
    [IO.File]::WriteAllText($lifecycle, ($before | ConvertTo-Json -Compress))
    $oldLog = @{ ts = $older; source = 'desktop-performance'; message = 'Desktop lifecycle ready.' }
    $differentSource = @{ ts = $fresh; source = 'other'; message = 'Could not record the initial desktop view.'; level = 'warning' }
    [IO.File]::WriteAllLines($log, [string[]]@(
        ($oldLog | ConvertTo-Json -Compress), ($differentSource | ConvertTo-Json -Compress), 'INERT_FIXTURE_NOT_ALLOWED_IN_OUTPUT'
    ))
    Assert-StartupEvidence 'lifecycle=previous lifecycle_ready_event=not-observed view_write_error=not-observed'

    $new = @{ running = $true; launchCount = 8; launchId = 'synthetic-current'; lastCleanExitAt = $fresh; launchedAt = $fresh }
    [IO.File]::WriteAllText($lifecycle, ($new | ConvertTo-Json -Compress))
    $ready = @{ ts = $fresh; source = 'desktop-performance'; message = 'Desktop lifecycle ready.'; details = 'INERT_NOT_OUTPUT' }
    $warning = @{ ts = $fresh; source = 'desktop-lifecycle'; message = 'Could not record the initial desktop view.'; level = 'warning' }
    [IO.File]::WriteAllLines($log, [string[]]@( ('x' * 16500), ($ready | ConvertTo-Json -Compress) ))
    [IO.File]::AppendAllText($log, ($warning | ConvertTo-Json -Compress))
    Assert-StartupEvidence 'lifecycle=new-committed lifecycle_ready_event=observed view_write_error=not-observed'
    [IO.File]::AppendAllText($log, [Environment]::NewLine)
    Assert-StartupEvidence 'lifecycle=new-committed lifecycle_ready_event=observed view_write_error=observed'
    Write-Output 'RELAI_WINDOWS_SETUP_STARTUP_EVIDENCE=verified'
} finally {
    [IO.Directory]::Delete($fixture, $true)
}
`;
  runStrictControl(startupControl, 'RELAI_WINDOWS_SETUP_STARTUP_EVIDENCE=verified');
  const startupRuntimeControl = `
${startupRuntimeSource}
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$runtime = [Diagnostics.Process]::GetCurrentProcess()
try {
    $electron = $runtime.MainModule.FileName
    $backendPath = Join-Path ([IO.Path]::GetTempPath()) 'Inert Fixture/relai-mcp.exe'
    $started = $runtime.StartTime.ToUniversalTime()
    $script:rows = @()
    $script:probes = 0
    $script:rejectQuery = $false
    function Get-CimInstance($ClassName, $Filter, $Property, $OperationTimeoutSec) {
        if ($ClassName -cne 'Win32_Process' -or $OperationTimeoutSec -ne 2 -or
            $Filter -cne "ParentProcessId = $($runtime.Id) AND Name = 'relai-mcp.exe'") {
            throw 'Unexpected observation scope.'
        }
        $script:probes++
        if ($script:rejectQuery) { throw 'PRIVATE OBSERVER ERROR' }
        return $script:rows
    }
    function Assert-Evidence([string] $Expected) {
        $result = @(Get-InstalledLogoutStartupRuntime $runtime $started)
        if ($result.Count -ne 1 -or $result[0] -cnotmatch "\\Astartup_window=(not-observed|unavailable) lifecycle_helper=$Expected\\z") {
            throw 'Unexpected fixed Launcher/Setup evidence.'
        }
    }
    Assert-Evidence 'none'
    $row = @{
        ProcessId = 7701; ParentProcessId = $runtime.Id; SessionId = $runtime.SessionId
        CreationDate = [DateTime]::UtcNow; ExecutablePath = $backendPath
        CommandLine = '"' + $backendPath.ToUpperInvariant() + '" --desktop-window-session lifecycle-state'
    }
    $script:rows = @([pscustomobject]$row)
    Assert-Evidence 'exact-row'

    foreach ($change in @(
        @{ ParentProcessId = $runtime.Id + 1 }, @{ SessionId = $runtime.SessionId + 1 },
        @{ CreationDate = $started.AddSeconds(-1) }, @{ CreationDate = [DateTime]::UtcNow.AddSeconds(30) },
        @{ ExecutablePath = 'PRIVATE PATH' }, @{ CommandLine = 'PRIVATE COMMAND LINE' },
        @{ CommandLine = '"' + $backendPath + '" --desktop-window-session lifecycle-state unexpected' },
        @{ CommandLine = '"' + $backendPath + '" --desktop-window-session LIFECYCLE-STATE' }
    )) {
        $candidate = @{} + $row
        foreach ($name in $change.Keys) { $candidate[$name] = $change[$name] }
        $script:rows = @([pscustomobject]$candidate)
        Assert-Evidence 'none'
    }
    $script:rows = @([pscustomobject]$row, [pscustomobject]$row)
    Assert-Evidence 'unavailable'
    $script:rejectQuery = $true
    Assert-Evidence 'unavailable'
    $before = $script:probes
    $electron += '-unexpected'
    Assert-Evidence 'unavailable'
    if ($before -ne $script:probes) { throw 'A foreign Main must not be observed.' }
    Write-Output 'RELAI_WINDOWS_SETUP_RUNTIME_EVIDENCE=verified'
} finally { $runtime.Dispose() }
`;
  runStrictControl(startupRuntimeControl, 'RELAI_WINDOWS_SETUP_RUNTIME_EVIDENCE=verified');
  // Exercise real NTFS view-marker replacement in the same Windows job.
  await import('./controller-runtime-unit.mjs');
}


const timing = stdout => requireWindowsUpdateTimingProof(stdout, installerSha, backendSha);
assert.equal(timing(`${unrelatedChildLine}\r\n${timingReceipt}\r\n`), timingReceipt);
assert.throws(() => timing(unrelatedChildLine), /Expected one installed Windows update timing proof/);
assert.throws(() => timing(`${timingReceipt}\n${timingReceipt}`), /Expected one installed Windows update timing proof/);
assert.throws(() => timing(`${timingReceipt}\n ${timingReceipt} ${unrelatedChildLine}`),
  /Expected one installed Windows update timing proof/);
assert.throws(() => timing(`${timingReceipt} ${unrelatedChildLine}`),
  { message:'Invalid installed Windows update timing proof.' });
for (const expectedSha of [installerSha, backendSha]) {
  assert.throws(() => timing(timingReceipt.replace(expectedSha, '3'.repeat(64))),
    /different installer or native backend/);
}

const runtimeOptions = { electronRoot: path.join(root, 'electron'), electronPackage };
const linuxRuntime = assertElectronRuntimeCoverage({ ...runtimeOptions, platform: 'linux' });
const macRuntime = assertElectronRuntimeCoverage({ ...runtimeOptions, platform: 'darwin' });
assert.ok(!linuxRuntime.includes('build/icon.png'), 'Linux icon is an external runtime resource, not an ASAR entry');
assert.ok(!linuxRuntime.includes('build/update-status-helper.ps1'), 'Linux must not require the Windows updater helper');
assert.doesNotThrow(() => assertElectronRuntimeCoverage({ ...runtimeOptions, platform: 'linux', asarEntries: new Set(linuxRuntime) }));
const windowsRuntime = assertElectronRuntimeCoverage({ ...runtimeOptions, platform: 'win32' });
assert.ok(windowsRuntime.includes('build/update-status-helper.ps1'), 'Windows updater helper must remain packaged');
const legacyUpdaterAdmission = 'legacy-update-version-admission.js';
assert.ok(!linuxRuntime.includes(legacyUpdaterAdmission));
assert.ok(!windowsRuntime.includes(legacyUpdaterAdmission));
assert.ok(assertElectronRuntimeCoverage({ ...runtimeOptions, platform:'darwin' }).includes(legacyUpdaterAdmission));
const updaterWasm = windowsRuntime.find(file => file.includes('/windows-updater-version/') && file.endsWith('.wasm'));
assert.ok(updaterWasm);
assert.ok(linuxRuntime.includes(updaterWasm));
assert.throws(() => assertElectronRuntimeCoverage({ ...runtimeOptions, platform:'win32',
  asarEntries:new Set(windowsRuntime.filter(file => file !== updaterWasm)) }), /Incorrect packaged updater version owner/);
// A nested packed entry reaches the WASM verifier even on Windows, where
// ASAR requires backslashes to traverse its header. It must not pass the verifier.
const updaterAsarFixture = fs.mkdtempSync(path.join(os.tmpdir(), 'relai-updater-asar-'));
try {
  const input = path.join(updaterAsarFixture, 'input');
  const member = path.join(input, updaterWasm);
  const asar = path.join(updaterAsarFixture, 'app.asar');
  fs.mkdirSync(path.dirname(member), { recursive:true });
  fs.writeFileSync(member, 'inert', { flag:'wx' });
  await createPackage(input, asar);
  assert.throws(() => verifyPackagedWindowsUpdaterVersion(asar, root),
    /Windows Updater Version WASM: invalid module size/);
} finally {
  fs.rmSync(updaterAsarFixture, { recursive:true, force:true });
}
const legacyNotifications = 'legacy-notification-preferences.js';
assert.ok(linuxRuntime.includes(legacyNotifications));
assert.ok(assertElectronRuntimeCoverage({ ...runtimeOptions, platform:'darwin' }).includes(legacyNotifications));
assert.ok(!windowsRuntime.includes(legacyNotifications));
const withLegacyAnywhere = (key, member) => {
  const manifest = structuredClone(electronPackage);
  const target = key ? manifest.build[key] : manifest.build;
  target.files = [...(target.files || []), member];
  return { ...runtimeOptions, electronPackage:manifest, platform:'win32' };
};
assert.throws(() => assertElectronRuntimeCoverage(withLegacyAnywhere(null, legacyNotifications)),
  /shared Electron files allowlist must not select the retired Windows notification owner/);
assert.throws(() => assertElectronRuntimeCoverage(withLegacyAnywhere('win', '!' + legacyNotifications)),
  /separate Windows exclusion matcher for the retired notification owner/);
assert.throws(() => assertElectronRuntimeCoverage({ ...runtimeOptions, platform:'darwin',
  asarEntries:new Set(macRuntime.filter(file => file !== legacyNotifications)) }),
/Packaged ASAR is missing Electron runtime source: legacy-notification-preferences\.js/);
assert.doesNotThrow(() => assertElectronRuntimeCoverage({ ...runtimeOptions, platform:'win32', asarEntries:new Set(windowsRuntime) }));
assert.throws(() => assertElectronRuntimeCoverage({ ...runtimeOptions, platform:'win32',
  asarEntries: new Set([...windowsRuntime, legacyNotifications]) }), /Windows ASAR contains its retired Node notification preference owner/);
const legacyDiagnostics = 'legacy-diagnostic-export.js';
assert.ok(linuxRuntime.includes(legacyDiagnostics));
assert.ok(assertElectronRuntimeCoverage({ ...runtimeOptions, platform:'darwin' }).includes(legacyDiagnostics));
assert.ok(!windowsRuntime.includes(legacyDiagnostics));
assert.throws(() => assertElectronRuntimeCoverage(withLegacyAnywhere(null, legacyDiagnostics)),
  /shared Electron files allowlist must not select the retired Windows diagnostic export owner/);
assert.throws(() => assertElectronRuntimeCoverage(withLegacyAnywhere('win', '!' + legacyDiagnostics)),
  /separate Windows exclusion matcher for the retired diagnostic export owner/);
assert.throws(() => assertElectronRuntimeCoverage({ ...runtimeOptions, platform:'darwin',
  asarEntries:new Set(macRuntime.filter(file => file !== legacyDiagnostics)) }),
/Packaged ASAR is missing Electron runtime source: legacy-diagnostic-export\.js/);
assert.throws(() => assertElectronRuntimeCoverage({ ...runtimeOptions, platform:'win32',
  asarEntries:new Set([...windowsRuntime, legacyDiagnostics]) }), /Windows ASAR contains its retired Node diagnostic export owner/);
const legacyLifecycle = 'legacy-desktop-lifecycle-state.js';
assert.ok(linuxRuntime.includes(legacyLifecycle));
assert.ok(assertElectronRuntimeCoverage({ ...runtimeOptions, platform:'darwin' }).includes(legacyLifecycle));
assert.ok(!windowsRuntime.includes(legacyLifecycle));
assert.throws(() => assertElectronRuntimeCoverage(withLegacyAnywhere(null, legacyLifecycle)),
  /shared Electron files allowlist must not select the retired Windows lifecycle state owner/);
assert.throws(() => assertElectronRuntimeCoverage(withLegacyAnywhere('win', '!' + legacyLifecycle)),
  /separate Windows exclusion matcher for the retired lifecycle state owner/);
assert.throws(() => assertElectronRuntimeCoverage({ ...runtimeOptions, platform:'darwin',
  asarEntries:new Set(macRuntime.filter(file => file !== legacyLifecycle)) }),
/Packaged ASAR is missing Electron runtime source: legacy-desktop-lifecycle-state\.js/);
assert.throws(() => assertElectronRuntimeCoverage({ ...runtimeOptions, platform:'win32',
  asarEntries: new Set([...windowsRuntime, legacyLifecycle]) }), /Windows ASAR contains its retired Node lifecycle state owner/);
const legacyBuildStatus = 'legacy-build-provenance-reader.js';
assert.ok(!linuxRuntime.includes(legacyBuildStatus));
assert.throws(() => assertElectronRuntimeCoverage(withLegacyAnywhere('linux', legacyBuildStatus)),
  /retired Linux build status reader/);
assert.throws(() => assertElectronRuntimeCoverage(withLegacyAnywhere('linux', '!' + legacyBuildStatus)),
  /retired Linux build status reader/);
assert.throws(() => assertElectronRuntimeCoverage({ ...runtimeOptions, platform:'linux',
  asarEntries:new Set([...linuxRuntime, legacyBuildStatus]) }), /Linux ASAR contains its retired Node build status reader owner/);
assert.ok(assertElectronRuntimeCoverage({ ...runtimeOptions, platform:'darwin' }).includes(legacyBuildStatus));
assert.ok(!windowsRuntime.includes(legacyBuildStatus));
assert.throws(() => assertElectronRuntimeCoverage(withLegacyAnywhere(null, legacyBuildStatus)),
  /shared Electron files allowlist must not select the retired Windows build status reader owner/);
assert.throws(() => assertElectronRuntimeCoverage(withLegacyAnywhere('win', '!' + legacyBuildStatus)),
  /separate Windows exclusion matcher for the retired build status reader owner/);
assert.throws(() => assertElectronRuntimeCoverage({ ...runtimeOptions, platform:'darwin',
  asarEntries:new Set(macRuntime.filter(file => file !== legacyBuildStatus)) }),
  /Packaged ASAR is missing Electron runtime source: legacy-build-provenance-reader\.js/);
assert.throws(() => assertElectronRuntimeCoverage({ ...runtimeOptions, platform:'win32',
  asarEntries:new Set([...windowsRuntime, legacyBuildStatus]) }), /Windows ASAR contains its retired Node build status reader owner/);
const legacyUpdateCheck = 'legacy-update-check-store.js';
assert.ok(!linuxRuntime.includes(legacyUpdateCheck));
assert.throws(() => assertElectronRuntimeCoverage(withLegacyAnywhere('linux', legacyUpdateCheck)),
  /retired Linux update-check state store/);
assert.throws(() => assertElectronRuntimeCoverage(withLegacyAnywhere('linux', '!' + legacyUpdateCheck)),
  /retired Linux update-check state store/);
assert.throws(() => assertElectronRuntimeCoverage({ ...runtimeOptions, platform:'linux',
  asarEntries:new Set([...linuxRuntime, legacyUpdateCheck]) }), /Linux ASAR contains its retired Node update-check state store owner/);
assert.ok(assertElectronRuntimeCoverage({ ...runtimeOptions, platform:'darwin' }).includes(legacyUpdateCheck));
assert.ok(!windowsRuntime.includes(legacyUpdateCheck));
assert.throws(() => assertElectronRuntimeCoverage(withLegacyAnywhere(null, legacyUpdateCheck)),
  /shared Electron files allowlist must not select the retired Windows update-check state store owner/);
assert.throws(() => assertElectronRuntimeCoverage(withLegacyAnywhere('win', '!' + legacyUpdateCheck)),
  /separate Windows exclusion matcher for the retired update-check state store owner/);
assert.throws(() => assertElectronRuntimeCoverage({ ...runtimeOptions, platform:'darwin',
  asarEntries:new Set(macRuntime.filter(file => file !== legacyUpdateCheck)) }),
  /Packaged ASAR is missing Electron runtime source: legacy-update-check-store\.js/);
assert.throws(() => assertElectronRuntimeCoverage({ ...runtimeOptions, platform:'win32',
  asarEntries:new Set([...windowsRuntime, legacyUpdateCheck]) }), /Windows ASAR contains its retired Node update-check state store owner/);
assert.throws(() => assertElectronRuntimeCoverage({ ...runtimeOptions, platform: 'win32',
  asarEntries: new Set(windowsRuntime.filter(file => file !== 'build/update-status-helper.ps1')) }),
/Packaged ASAR is missing Electron runtime source: build\/update-status-helper\.ps1/);

const rootOwnedSetuidSandbox = { uid: 0, mode: 0o104755 };
const rootOwnedNamespaceSandbox = { uid: 0, mode: 0o100755 };
assert.equal(isSecureLinuxSandboxConfiguration(rootOwnedSetuidSandbox), true,
  'electron-builder setuid Chromium sandbox mode must remain valid');
assert.equal(isSecureLinuxSandboxConfiguration(rootOwnedNamespaceSandbox), true,
  'electron-builder root-owned non-setuid Chromium sandbox mode must remain valid');
assert.equal(isSecureLinuxSandboxConfiguration({ uid: 1000, mode: 0o104755 }), false,
  'setuid Chromium sandbox mode must still require root ownership');
assert.equal(isSecureLinuxSandboxConfiguration({ uid: 0, mode: 0o100777 }), false,
  'Chromium sandbox helper must never be group/world writable');
assert.equal(isSecureLinuxSandboxConfiguration({ uid: 0, mode: 0o100644 }), false,
  'Chromium sandbox helper must remain executable');

console.log('Cross-platform packaging entry-point isolation regression tests passed.');
