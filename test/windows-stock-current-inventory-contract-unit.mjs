import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { createHash } from 'node:crypto';
import { gunzipSync } from 'node:zlib';

const read = path => readFile(new URL(path, import.meta.url), 'utf8');
const current = JSON.parse(await read('../vendor/windows-stock/electron-1.3.0-source.json'));
assert.deepEqual(current, {
  schemaVersion: 1, repository: 'Kyne0328/rel-ai-chatgpt-web-harness',
  releaseTag: '1.3.0', tagCommit: 'd3fe775b8f61d858c6e205fba970bc4a21f43376',
  asset: 'Rel.AI-MCP-Setup-1.3.0.exe', assetId: 778100891, byteLength: 191726413,
  sha256: 'e14aae08369a119055107c03d40606c7913774e2ce95753a026225dd904c5928'
});
const inventory = JSON.parse(await read('../vendor/windows-stock/electron-1.3.0-inventory-manifest.json'));
assert.equal(inventory.evidence.producerCommit, '252137662e3d16f98a591129a0b426482d584564');
assert.equal(inventory.evidence.runId, 48485239148);
assert.equal(inventory.evidence.jobId, 148942362139);
assert.equal(inventory.evidence.artifactId, 16373220135);
assert.equal(inventory.evidence.artifactSha256, '7be249eb0c74ac817ef923bae7bf8f654dda665dc620918197cc8c4991e2b7ca');
const sha256 = bytes => createHash('sha256').update(bytes).digest('hex');
const gzip = await readFile(new URL('../vendor/windows-stock/windows-stock-1.3.0-inventory.json.gz', import.meta.url));
assert.equal(sha256(gzip), '7a3c426568c388705b27b596f0488566444d0d589ea7042621ae8440bf53edd9');
const raw = gunzipSync(gzip, { maxOutputLength: 2_795_803 });
assert.equal(raw.length, 2_795_803);
assert.equal(sha256(raw), 'e22524ff7a0c64b6f80bfddd04a9210f4f9ce0b7677669561e07fd4d114693e1');
const observed = JSON.parse(raw);
assert.equal(observed.files.length, 12_289);
assert.equal(observed.directories.length, 2_310);
assert.equal(observed.installId, 'ec2789f2-8b77-5e50-ae3c-6c12a7aa6ecb');
assert.equal(observed.stockRegistration.uninstallInstallLocation, null);
assert.equal(observed.stockRegistration.quietUninstallCommand.argumentSuffix, ' /currentuser /S');
assert.deepEqual(observed.stockRegistration.registryViews, ['Registry32', 'Registry64']);
const historical = JSON.parse(await read('../vendor/windows-stock/manifest.json'));
assert.equal(historical.source.releaseTag, '1.2.0');
assert.equal(historical.inventory.jsonSha256, 'c07c671720ae07946f6e9cf2b6281032598bf10c3471fd19b46d977011988c2e');

const workflow = await read('../.github/workflows/rust-native-windows-stock-inventory.yml');
const collector = await read('../scripts/collect-windows-stock-inventory.ps1');
assert.match(workflow, /strategy:\s*\n\s+fail-fast: false\s*\n\s+matrix:\s*\n\s+include:\s*\n\s+- stock_tag: '1\.2\.0'[\s\S]*?- stock_tag: '1\.3\.0'/);
assert.match(workflow, /native ownership check\s*\n\s+if: matrix\.stock_tag == '1\.2\.0'/,
  'new observation is not an admitted migration inventory');
assert.match(workflow, /windows-stock-\$\{\{ matrix\.stock_tag \}\}-inventory\.json\.sha256/);
assert.doesNotMatch(workflow, /path:.*(?:\.exe|\*)/, 'do not upload an installer or a work directory');
assert.match(collector, /GITHUB_WORKFLOW_REF -cne \$caller/);
assert.match(collector, /RUNNER_ENVIRONMENT -cne 'github-hosted'/);
assert.match(collector, /git ls-remote --refs[\s\S]+?-cne \("\$tagCommit"/,
  'prove the pinned release tag still refers to the exact source');
assert.match(collector, /\(Get-Item -LiteralPath \$installer\)\.Length -ne \$bytes -or \(Get-Sha \$installer\) -cne \$sha[\s\S]*?Start-Process -FilePath \$installer -ArgumentList @\('\/S', '\/currentuser'\)/);
assert.equal([...collector.matchAll(/\bStart-Process\b/g)].length, 1, 'never launch the app or its old uninstaller');
assert.match(collector, /\$id = \$user64\[0\]/, 'observe current registry identity instead of assuming the old GUID');
assert.match(collector, /MachineHive|machineHive/);
assert.match(collector, /evidencePurpose.*observation-only-not-admitted-for-migration/);
assert.match(collector, /FileAttributes\]::ReparsePoint/);
assert.doesNotMatch(collector, /\b(?:Remove-Item|Remove-Directory|Invoke-Expression)\b/);
const nsis = await read('../crates/relai-desktop/packaging/windows/candidate.nsi');
const owner = await read('../crates/relai-windows-migration/src/registration.rs');
const verifier = await read('../scripts/verify-installed-native-desktop-windows.ps1');
const upgrade = await read('../.github/workflows/rust-native-desktop-windows-upgrade.yml');
const stdio = await read('../scripts/verify-installed-native-mcp-windows.ps1');
assert.match(nsis, /\$\{VersionCompare\} "\$\{APP_VERSION\}" "1\.3\.0"[\s\S]*?Goto already_present/,
  'same-version and downgrade attempts must not stage current stock');
assert.match(nsis, /reserve-stage "\$MigrationStockReceipt" "\$\{APP_VERSION\}"/);
assert.match(nsis, /publish-installed "\$MigrationStockReceipt"/);
assert.doesNotMatch(nsis, /ExecWait[^\n]*(?:UNINSTALL_EXE|UninstallString|Uninstall Rel\.AI MCP)/i);
assert.match(owner, /require_string\("InstallLocation", install\.as_os_str\(\)\)/);
assert.match(owner, /require_string\(\s*"QuietUninstallString",\s*&command\(&uninstaller, " \/currentuser \/S"\)/,
  'the newly observed quiet uninstaller command is verified only as exact non-executed metadata');
assert.doesNotMatch(owner, /Command::new|CreateProcess|ShellExecute/);
assert.match(owner, /if !live_ok \{\s*return Ok\(PublishedMigration::RegistrationChangedBeforeCleanup\)/);
assert.match(verifier, /\[version\]\$version -le \[version\]'1\.3\.0'/);
assert.match(upgrade, /stock_tag: \['1\.2\.0', '1\.3\.0'\]/, 'preserve both real stock proofs on separate runners');
assert.match(upgrade, /if: matrix\.stock_tag == '1\.3\.0'/);
assert.match(upgrade, /GITHUB_WORKFLOW_REF -cne/);
assert.match(upgrade, /git rev-parse HEAD/);
assert.match(upgrade, /Test-Path Env:REL_AI_RELEASE_ROOT/);
assert.match(upgrade, /Test-Path Env:TAURI_CONFIG/);
assert.match(upgrade, /\$target = '1\.3\.65535'/, 'a sealed test target, not a caller input');
assert.match(upgrade, /node scripts\/release-bump\.mjs \$target/);
assert.match(upgrade, /--stock-release 1\.3\.0/);
assert.match(upgrade, /-MigrationInventory \$inventory @currentStock/);
assert.match(upgrade, /-StockReleaseTag \$env:RELAI_STOCK_PROOF_TAG/);
assert.match(upgrade, /Parser\]::ParseFile/);
const packageAt = upgrade.indexOf('      - name: Build and inspect the stock-identity migration installer');
const freshAt = upgrade.indexOf('      - name: Fresh install and uninstall the exact stock-identity migration installer');
const migrationAt = upgrade.indexOf('      - name: Upgrade the real stock install and launch the exact versioned replacement');
assert.ok(packageAt >= 0 && packageAt < freshAt && freshAt < migrationAt);
const freshStep = upgrade.slice(freshAt, migrationAt);
assert.match(freshStep, /if: matrix\.stock_tag == '1\.3\.0'/, 'the historical matrix runs unchanged');
assert.match(freshStep, /-Mode InstalledSmoke -ReleaseInput -Binary \$desktop -McpBinary \$mcp -Work \$work/);
for (const step of [upgrade.slice(packageAt, freshAt), freshStep, upgrade.slice(migrationAt)]) {
  assert.match(step, /\$work = Join-Path \$env:RUNNER_TEMP 'relai-windows-upgrade-proof'/);
}
assert.doesNotMatch(upgrade, /workflow_call|inputs:|upload-artifact|gh release|git push|git tag/);
assert.match(verifier, /Invoke-InstallerProcess \$stockAsset 0 '\/S \/currentuser'/);
assert.match(verifier, /\$nativeInstallArguments = if \(\$upgrade\) \{ '--updated \/S' \} else \{ '\/S' \}/);
assert.match(verifier, /Invoke-InstallerProcess \$installer 0 \$nativeInstallArguments/);
assert.match(verifier, /GITHUB_WORKFLOW_REF -cne \$proofRef/);
assert.match(verifier, /Assert-ExecutableProductVersion \$installer \$version/);
assert.match(verifier, /Assert-ExecutableProductVersion \$exactExe \$version/);
assert.match(verifier, /\$healthJson\.version -cne \$version/);
assert.match(verifier, /migration-current-archive-verified/);
assert.match(verifier, /\$install = if \(\$ReleaseInput\) \{ Join-Path \$localAppData 'Programs\\Rel\.AI MCP'/);
assert.match(verifier, /\$releaseFresh\) \{ \$launch\.EnvironmentVariables\['WEBVIEW2_USER_DATA_FOLDER'\] = \$webview \}/);
assert.match(verifier, /\$removedPaths \+= @\(\$desktopLink, \$compatKey, "\$install\.native-stage", "\$install\.electron-backup"\)/);
assert.match(verifier, /if \(\$releaseFresh -and \$null -eq \$verificationFailure\) \{[\s\S]*?Invoke-InstallerProcess \(Get-VerifiedNativeUninstaller \$install \$uninstallExecutable \$uninstallerHash\) 0 '\/S'/);
assert.match(verifier, /\(Get-Sha \$uninstaller\.FullName\) -cne \$ExpectedSha/);
assert.match(verifier, /runAttempt = \$env:GITHUB_RUN_ATTEMPT[\s\S]*?installerSha256 = \$recorded\[2\][\s\S]*?uninstallerSha256 = \$uninstallerHash/);
assert.match(verifier, /Assert-FreshReleaseProof \$freshProofPath \$freshProof[\s\S]*?Invoke-InstallerProcess \$stockAsset 0/);
assert.match(verifier, /Get-Item -LiteralPath \$defaultWebview -Force -ErrorAction SilentlyContinue[\s\S]*?runner already has a default WebView directory or redirect/);
assert.match(verifier, /ListDirectory = 1[\s\S]*?ShareRead = 1[\s\S]*?OpenReparsePoint = 0x00200000/);
assert.match(verifier, /CreateFileW\(segments\.Pop\(\), ListDirectory \| ReadAttributes[\s\S]*?\(info\.Attributes & ReparseAttribute\) != 0/);
assert.match(verifier, /while \(pins\.Count > 0\) pins\.Pop\(\)\.Dispose\(\)/);
assert.match(verifier, /SetFileInformationByHandle\(handle, FileDispositionInfo, ref deleteEmpty, 1\)/);
assert.match(verifier, /nonempty-file-and-redirects-preserved/);
assert.match(verifier, /\(Get-Sha \$outsideSentinel\) -cne \$outsideOriginal/);
assert.match(verifier, /\$defaultWebview -cne \(Join-Path \(\[Environment\]::GetFolderPath\('LocalApplicationData'\)\) 'com\.relai\.mcp'\)/);
assert.match(verifier, /RemovePinnedEmptyDirectory\(\$defaultWebview\)[\s\S]*?Test-Path -LiteralPath \$defaultWebview[\s\S]*?FileMode\]::CreateNew[\s\S]*?RELAI_WINDOWS_RELEASE_INPUT_FRESH_INSTALL_UNINSTALL_VERIFIED/);
assert.match(verifier, /\(Get-Sha \$envFile\) -cne \$envHash[\s\S]*?changed the isolated service credentials fixture/);
assert.match(verifier, /\$connectionProfileExisted -or \(Test-Path -LiteralPath \$connectionProfile\)[\s\S]*?configured-only fixture/);
assert.match(verifier, /\(Get-Sha \$installer\) -cne \$recorded\[2\][\s\S]*?Fresh install or uninstall changed the verified installer bytes/);
assert.match(verifier, /native-roaming-profile' = \(Join-Path \$roamingAppData 'com\.relai\.mcp'\)/);
assert.match(verifier, /stock-roaming-profile' = \(Join-Path \$roamingAppData 'Rel\.AI MCP'\)/);
assert.match(verifier, /Assert-GuardedInstallerEntriesAbsent \$guardedEntries 'install-preflight'/);
const placement = await read('../crates/relai-mcp/src/desktop_window_session.rs');
assert.match(placement, /const FILE: &str = "dashboard-window-state\.json";/);
assert.match(placement, /serde_json::to_vec_pretty\(&Document \{ version: 2, bounds \}\)/);
assert.match(verifier, /const string WindowFileName = "dashboard-window-state\.json"/);
assert.match(verifier, /Assert-GuardedInstallerEntriesAbsent \$guardedEntries 'install-preflight'[\s\S]*?Invoke-InstallerProcess \$installer/);
assert.match(verifier, /RELAI_WINDOWS_WINDOW_STATE_QUARANTINE_BOUNDARY=exact-document-only extras-shape-streams-links-redirects-collisions-preserved/);
assert.match(verifier, /standard\.NumberOfLinks != 1[\s\S]*?RequireOnlyDefaultStream\(source, buffer, false\)[\s\S]*?RequireWindowStateDocument\(bytes\)[\s\S]*?RequireOnlyWindowFile\(profile, buffer\)[\s\S]*?RenameNoReplace\(source, Path\.Combine\(directory\.Parent\.FullName, name\)\)[\s\S]*?MarkEmptyDirectoryForRemoval\(profile\)/);
assert.match(verifier, /SetFileInformationByHandle\(source, FileRenameInfo, buffer/);
assert.match(verifier, /\(Get-Sha \$quarantineFile\) -cne \$windowSha/);
assert.match(verifier, /GetFolderPath\('ApplicationData'\)\) 'com\.relai\.mcp'\)[\s\S]*?::PreserveFreshWindowState\(\s*\$roamingProfiles\['native-roaming-profile'\], \[Guid\]::NewGuid\(\)\)[\s\S]*?Assert-GuardedInstallerEntriesAbsent \$roamingProfiles 'fresh-receipt'[\s\S]*?FileMode\]::CreateNew/);
assert.match(verifier, /Guarded Rel\.AI entry must be absent \[\$Phase\/\$\(\$entry\.Key\)\]/);
assert.match(verifier, /RELAI_WINDOWS_SAME_INSTALLER_LIFECYCLE=/);
assert.match(verifier, /stock-electron-removed no-recovery-tree authorized-mcp profile-unchanged/);
assert.match(verifier, /System\.Windows\.Automation|UIAutomationClient/);
assert.match(stdio, /serverInfo[\s\S]*?\$identity\['version'\] -cne \$ExpectedReleaseVersion/);
console.log('Current and historical stock Windows custody and installed proof contracts passed; no Windows install was run.');
