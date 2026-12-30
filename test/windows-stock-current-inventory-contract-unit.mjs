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
const stockPublic = new Map(observed.files
  .filter(item => item.path.startsWith('resources/public/'))
  .map(item => [item.path.slice('resources/public/'.length), item.sha256]));
const stagedCatalog = JSON.parse(await read('../rust-port/backend/stage/app-service/src/release_dashboard/assets.json'));
assert.equal(Object.keys(stagedCatalog).length, 61);
for (const [path, digest] of Object.entries(stagedCatalog)) {
  assert.equal(stockPublic.get(path), digest, 'the existing staged catalog must match the archived Windows renderer');
}
const stagedManifest = stockPublic.get('dashboard-generated-manifest.json');
assert.equal(stagedManifest, '27fbafb05bebac0e3a323a816f979e8b2fc0b07b5a62cd2db0fdec0d6e6d351d');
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
const evidenceAt = verifier.indexOf('function Write-InstalledDuplicateWindowEvidence');
const duplicateAt = verifier.indexOf('function Assert-InstalledDuplicateActivation');
const duplicateProof = verifier.slice(duplicateAt, verifier.indexOf('Add-Type -AssemblyName UIAutomationClient'));
const evidence = verifier.slice(evidenceAt, duplicateAt);
assert.equal((duplicateProof.match(/VisibleUnownedWindows\(\$Primary\.Id\)/g) ?? []).length, 2,
  'do not filter the existing primary baseline or new primary window delta');
assert.match(duplicateProof, /\$primaryExtra = @\(\$currentWindows \| Where-Object \{ \$_ -notin \$baselineWindows \}\)\s*if \(\$primaryExtra\.Count -ne 0\) \{\s*Write-InstalledDuplicateWindowEvidence 'primary' \$Primary\.Id \$primaryExtra\s*throw/);
assert.match(duplicateProof, /if \(-not \$duplicate\.HasExited\) \{\s*\$duplicateWindows = @\(\[RelaiInstalledWindow\]::VisibleUnownedWindows\(\$duplicate\.Id\)\)\s*if \(\$duplicateWindows\.Count -ne 0\) \{\s*Write-InstalledDuplicateWindowEvidence 'duplicate' \$duplicate\.Id \$duplicateWindows\s*throw/);
assert.match(duplicateProof, /Duplicate launch replaced the installed dashboard window/);
assert.match(duplicateProof, /Duplicate launch initialized a second WebView profile/);
assert.match(duplicateProof, /TotalSeconds -ge 3[\s\S]*TotalSeconds -lt 8/);
assert.equal((duplicateProof.match(/Start-Sleep -Milliseconds 50/g) ?? []).length, 2);
assert.match(duplicateProof, /GetForegroundWindow\(\) -eq \$handle/);
assert.match(verifier, /return IsOwnedWindow\(window, processId\) && IsWindowVisible\(window\)\s*&& GetWindow\(window, GW_OWNER\) == IntPtr\.Zero;/);
assert.match(verifier, /if \(IsOwnedVisibleWindow\(current, processId\)\) \{\s*windows\.Add\(current\);\s*\}/);
assert.doesNotMatch(verifier, /IsTaoThreadTarget|VisibleUnownedDuplicateWindows|AssertInertTaoThreadTargetProof/);
assert.match(evidence, /\$Windows\.Length -gt 3\) \{ '4plus' \}/);
assert.match(evidence, /\[Math\]::Min\(\$Windows\.Length, 3\)/);
assert.match(evidence, /DescribeExtraWindow\(\$Windows\[\$i\], \$ProcessId\)/);
assert.match(verifier, /if \(GetWindowThreadProcessId\(window, out owner\) != thread \|\| owner != processId\) \{\s*return "owner=changed metadata=unavailable";/);
assert.match(nsis, /\$\{VersionCompare\} "\$\{APP_VERSION\}" "1\.3\.0"[\s\S]*?Goto already_present/,
  'same-version and downgrade attempts must not stage current stock');
assert.match(nsis, /reserve-stage "\$MigrationStockReceipt" "\$\{APP_VERSION\}"/);
assert.match(nsis, /publish-installed "\$MigrationStockReceipt"/);
assert.doesNotMatch(nsis, /ExecWait[^\n]*(?:UNINSTALL_EXE|UninstallString|Uninstall Rel\.AI MCP)/i);
assert.match(owner, /require_string\("InstallLocation", install\.as_os_str\(\)\)/);
assert.match(owner, /require_string\(\s*"QuietUninstallString",\s*&command\(&uninstaller, " \/currentuser \/S"\)/,
  'the newly observed quiet uninstaller command is verified only as exact non-executed metadata');
assert.doesNotMatch(owner, /Command::new|CreateProcess|ShellExecute/);
assert.match(owner, /if !registration_is_current\(\) \{\s*return Ok\(PublishedMigration::RegistrationChangedBeforeCleanup\)/);
assert.match(owner, /retire_verified_stock\(&programs, stock\.ownership\(\), native\)[\s\S]*?if reopen \{[\s\S]*?!registration_is_current\(\)[\s\S]*?reopen_verified_desktop\(&programs, native\)/);
const migrationOwner = await read('../crates/relai-windows-migration/src/main.rs');
const activation = await read('../crates/relai-windows-migration/src/activate.rs');
assert.match(migrationOwner, /updater_reopen\(handoff\)\?[\s\S]*?if reopen \{\s*activate::await_updater_desktop_exit\(\)/);
assert.match(activation, /Instant::now\(\) \+ Duration::from_secs\(15\)[\s\S]*?while desktop_is_running\(\)\?/);
assert.match(activation, /FILE_LIST_DIRECTORY \| FILE_READ_ATTRIBUTES[\s\S]*?install\.join\("Rel\.AI MCP\.exe"\)[\s\S]*?nNumberOfLinks != 1[\s\S]*?sha\.finalize\(\)[\s\S]*?require_desktop_closed\(\)\?;[\s\S]*?Command::new\(&exe\)\s*\.current_dir\(&install\)\s*\.spawn\(\)/);
assert.match(nsis, /StrCmpS "\$0" "--updated \/S --force-run" 0 \+2\s+StrCpy \$MigrationHandoff " --force-run"/);
assert.match(nsis, /If\} \$MigrationHandoff != ""\s+Goto already_present/);
assert.match(nsis, /publish-installed [^\n]*\}\x22\$MigrationHandoff/);
assert.match(verifier, /\[version\]\$version -le \[version\]'1\.3\.0'/);
assert.match(upgrade, /stock_tag: \['1\.2\.0', '1\.3\.0'\]/, 'preserve both real stock proofs on separate runners');
assert.match(upgrade, /if: matrix\.stock_tag == '1\.3\.0'/);
assert.match(upgrade, /GITHUB_WORKFLOW_REF -cne/);
assert.match(upgrade, /git rev-parse HEAD/);
assert.match(upgrade, /Test-Path Env:REL_AI_RELEASE_ROOT/);
assert.match(upgrade, /Test-Path Env:TAURI_CONFIG/);
assert.match(upgrade, /\$target = '1\.3\.65535'/, 'a sealed test target, not a caller input');
assert.match(upgrade, /node scripts\/release-bump\.mjs \$target --allow-same --date 2000-01-01/,
  'the historical fixture remains fixed even when the branch is newer');
assert.match(upgrade, /node scripts\/release-bump\.mjs 1\.4\.0 --allow-same --date 2000-01-01/);
assert.match(upgrade, /if \(\$version -cne '1\.4\.0'\) \{ throw 'The native successor must preserve its fixed fixture version\.'/);
assert.match(upgrade, /--stock-release 1\.3\.0/);
assert.match(upgrade, /-MigrationInventory \$inventory @currentStock/);
assert.match(upgrade, /-StockReleaseTag \$env:RELAI_STOCK_PROOF_TAG/);
assert.match(upgrade, /Parser\]::ParseFile/);
const stagedBuildAt = upgrade.indexOf('      - name: Build the opt-in staged MCP discovery fixture from the exact source');
const bumpAt = upgrade.indexOf('      - name: Prepare a disposable higher target without changing the repository version');
assert.ok(stagedBuildAt >= 0 && stagedBuildAt < bumpAt, 'build the fixture from the source before the test-only version bump');
const stagedBuild = upgrade.slice(stagedBuildAt, bumpAt);
assert.match(stagedBuild, /if: matrix\.stock_tag == '1\.3\.0'/);
assert.match(stagedBuild, /\$head -cne \$env:GITHUB_SHA/);
assert.match(stagedBuild, /cargo \+1\.95\.0 build --locked --release --target x86_64-pc-windows-msvc[^\n]+--features windows-native-mcp-discovery --bin relai-service/);
assert.match(stagedBuild, /Join-Path \$env:RUNNER_TEMP 'relai-staged-mcp-discovery'/);
assert.match(stagedBuild, /Get-FileHash -LiteralPath \$fixture -Algorithm SHA256[\s\S]*?staged-mcp-discovery\.sha256/);
const fixtureOwner = await read('../scripts/with-windows-fixture-owner.ps1');
assert.match(upgrade, /if \(\$env:RELAI_STOCK_PROOF_TAG -ceq '1\.3\.0'\) \{[\s\S]*?with-windows-fixture-owner\.ps1 -FixtureProgram 'native-nsis-stock-upgrade'\s+exit \$LASTEXITCODE/);
assert.match(fixtureOwner, /\$PSBoundParameters\.ContainsKey\('FixtureArguments'\)[\s\S]*?RUNNER_ENVIRONMENT -cne 'github-hosted'[\s\S]*?GITHUB_WORKFLOW_REF -cne \$workflow[\s\S]*?RELAI_STOCK_PROOF_TAG -cne '1\.3\.0'[\s\S]*?throw/);
assert.match(fixtureOwner, /BuiltinAdministratorsSid[\s\S]*?\$creationOwner = 'administrators'[\s\S]*?SetTokenInformation\(token, 4, ref owner, IntPtr\.Size\)[\s\S]*?Apply\(\$expectedUser\)/);
assert.match(fixtureOwner, /-not \$verified\.User\.Equals\(\$expectedUser\) -or -not \$verified\.User\.Equals\(\$verified\.Owner\)/);
assert.match(fixtureOwner, /RELAI_WINDOWS_NSIS_FIXTURE_CREATION=prior=\$creationOwner current=token-user same-user no-file-reowner[\s\S]*?verify-installed-native-desktop-windows\.ps1'\) -Mode InstalledUpgrade -ReleaseInput[\s\S]*?-Work \$work -StockReleaseTag '1\.3\.0' -VerifyStagedMcpDiscovery[\s\S]*?exit 0[\s\S]*?CreateTempSubdirectory/);
assert.doesNotMatch(fixtureOwner, /Set-Acl|AccessControl\.FileSystemAccessRule|--updated/);
assert.match(verifier, /\$VerifyStagedMcpDiscovery -and \(-not \$upgrade -or -not \$ReleaseInput -or\s*\$StockReleaseTag -cne '1\.3\.0' -or \$nativePredecessor\)/);
const stockInstalledAt = verifier.indexOf('RELAI_WINDOWS_STOCK_INSTALL_PRESENT=');
const handoffAt = verifier.indexOf('$nativeInstallArguments =');
assert.ok(stockInstalledAt >= 0 && stockInstalledAt < handoffAt);
const stagedSmoke = verifier.slice(stockInstalledAt, handoffAt);
assert.ok(stagedSmoke.includes(stagedManifest));
assert.match(stagedSmoke, /\(Get-Sha \$stagedBinary\.FullName\) -cne \$builtSha/);
assert.match(stagedSmoke, /\$stockPublic = Join-Path \$install 'resources\/public'/);
assert.match(stagedSmoke, /Test-LocalPortClosed \$servicePort[\s\S]*?& \$pwsh -NoLogo -NoProfile -NonInteractive -File \(Join-Path \$root 'scripts\/with-windows-fixture-owner\.ps1'\)[\s\S]*?python -B[^\n]+backend-transport-smoke\.py[^\n]+--assets \$stockPublic --sha256 \$builtSha/);
assert.match(stagedSmoke, /\$LASTEXITCODE -ne 0[^\n]+ throw/);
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
assert.doesNotMatch(upgrade, /workflow_call|inputs:|gh release|git push|git tag|latest\.yml|blockmap/);
const sealAt = upgrade.indexOf('      - name: Seal all three verified native predecessor inputs together');
const retainAt = upgrade.indexOf('      - name: Retain the verified disposable native predecessor fixture');
assert.ok(migrationAt < sealAt && sealAt < retainAt, 'seal only after both lifecycle checks succeed');
const sealStep = upgrade.slice(sealAt, retainAt);
assert.match(sealStep, /if: success\(\) && matrix\.stock_tag == '1\.3\.0'/);
assert.match(sealStep, /python -B scripts\/seal-windows-native-predecessor\.py \$work\s+if \(\$LASTEXITCODE -ne 0\) \{ exit \$LASTEXITCODE \}/);
assert.doesNotMatch(upgrade.slice(0, retainAt), /upload-artifact/);
assert.equal([...upgrade.matchAll(/uses: actions\/upload-artifact@/g)].length, 1);
const successorAt = upgrade.indexOf('  native-fixture-successor:');
assert.ok(successorAt > retainAt);
const retain = upgrade.slice(retainAt, successorAt);
const successor = upgrade.slice(successorAt);
assert.match(successor, /needs: native-stock-upgrade/);
assert.doesNotMatch(successor, /VerifyStagedMcpDiscovery|windows-native-mcp-discovery/);
assert.match(successor, /github\.event_name == 'push'/);
assert.doesNotMatch(successor, /github-token|run-id:|permissions:|upload-artifact|secrets\./);
assert.match(successor, /download-artifact@3e5f45b2cfb9172054b4087a40e8e0b5a5461e7c/);
assert.match(successor, /skip-decompress: true/);
assert.match(successor, /digest-mismatch: error/);
assert.ok(successor.includes('name: relai-windows-native-predecessor-fixture-${{ github.run_id }}-${{ github.run_attempt }}.zip'));
assert.match(successor, /--same-run-input \$bundle \$prior/);
assert.match(successor, /release-bump\.mjs 1\.4\.0/);
assert.match(successor, /inventory="\$RUNNER_TEMP\/relai-native-predecessor-input\/native-migration-inventory\.json"/);
assert.match(successor, /digest_line=\$\(sha256sum --binary < "\$inventory"\)/);
assert.match(successor, /RELAI_NATIVE_PREDECESSOR_FIXTURE_SHA256="\$\{digest_line%% \*\}"/);
assert.match(successor, /\^\[0-9a-f\]\{64\}\$/);
assert.match(successor, /cargo \+1\.95\.0 test[^\n]+--features native-predecessor-fixture/);
assert.match(successor, /-Mode Package -ReleaseInput[^\n]+-NativePredecessorDirectory \$prior/);
assert.match(successor, /-Mode InstalledUpgrade -ReleaseInput[^\n]+-NativePredecessorDirectory \$prior/);
assert.match(retain, /if: success\(\) && matrix\.stock_tag == '1\.3\.0'/);
assert.match(retain, /if-no-files-found: error/);
assert.match(retain, /archive: false/);
assert.deepEqual([...retain.matchAll(/^\s+path: (.*)$/gm)].map(match => match[1]), [
  '${{ runner.temp }}/relai-windows-upgrade-proof/relai-windows-native-predecessor-fixture-${{ github.run_id }}-${{ github.run_attempt }}.zip'
], 'upload one verified ZIP, never three partial paths or the work directory');
const sealer = await read('../scripts/seal-windows-native-predecessor.py');
assert.match(sealer, /installer = f"Rel\.AI-MCP-Setup-\{proof\['version'\]\}\.exe"/);
assert.match(sealer, /ZipFile\(partial, "x", compression=ZIP_STORED\)/);
assert.match(sealer, /ZipFile\(partial, "r"\)[\s\S]*?checked\.namelist\(\) != list\(members\)[\s\S]*?digest\(contents\) != expected_sha/);
assert.match(sealer, /partial\.rename\(target\)/);
assert.match(verifier, /\$recorded = \[IO\.File\]::ReadAllLines\(\$archiveReceipt\.FullName\)/);
assert.doesNotMatch(verifier, /\$recorded\s*=.*Get-Content/);
assert.match(verifier, /\$installer = Join-Path \$Work "Rel\.AI-MCP-Setup-\$version\.exe"/);
assert.match(verifier, /Invoke-InstallerProcess \$stockAsset 0 '\/S \/currentuser'/);
assert.match(verifier, /\$nativeInstallArguments = if \(\$updaterReopen\) \{ '--updated \/S --force-run' \} elseif \(\$upgrade\) \{ '--updated \/S' \} else \{ '\/S' \}/);
assert.match(verifier, /Invoke-InstallerProcess \$installer 10 '--updated \/S --force-run'\s+Assert-GuardedInstallerEntriesAbsent \$guardedEntries 'install-preflight'/);
assert.match(verifier, /Invoke-InstallerProcess \$installer 0 \$nativeInstallArguments -CarryDesktopFixture:\$updaterReopen[\s\S]*?Get-InstallerReopenedDesktop \$exactExe \$handoffStart/);
assert.match(verifier, /\$row\.ParentProcessId -eq \$PID[\s\S]*?\$row\.SessionId -ne \$sessionId[\s\S]*?\$row\.CreationDate\.ToUniversalTime\(\) -lt \$NotBefore/);
assert.match(verifier, /\$process = \$reopenedProcess\s+\} else \{[\s\S]*?\$process = \[Diagnostics\.Process\]::Start\(\$launch\)/);
assert.match(verifier, /RELAI_WINDOWS_INSTALLER_REOPEN_VERIFIED=[^\n]*no-verifier-launch no-stock-settings-or-feed/);
// The app auto-reopened by the stock-identity replacement must handle the same
// effects as a fresh install, before sealing the one installer for reuse.
assert.match(verifier, /^\$updaterReopen = \$upgrade -and \(\$StockReleaseTag -ceq '1\.3\.0' -or \$nativePredecessor\)$/m);
assert.match(verifier, /^\$stockReopenEffects = \$updaterReopen -and \$ReleaseInput -and -not \$nativePredecessor -and \$StockReleaseTag -ceq '1\.3\.0'$/m);
assert.match(verifier, /^\$exerciseEffects = \$Mode -eq 'InstalledSmoke' -or \$stockReopenEffects$/m);
assert.match(verifier, /if \(\$exerciseEffects\) \{\s*# Disposable CI-only owner consent[^\n]*\s*\$fixtureData\.computerControl = @\{ enabled = \$true; approvedApps = @\(\) \}/);
// Process-level state overrides do not pin the normalized audit path.
assert.match(verifier, /\$state = Join-Path \$homeDir 'state'[\s\S]*?\$fixtureData = @\{ version = 7; stateDir = \$state; workspaces = \$workspaceEntries \}/);
assert.match(verifier, /'default-connector-profile' = \(Join-Path \(\[Environment\]::GetFolderPath\('UserProfile'\)\) '\.rel-ai-mcp'\)/);
assert.equal((verifier.match(/-or -not \$exerciseEffects\) \{/g) ?? []).length, 2,
  'both effect probes must enforce the installed-effect scope');
const beforeEffects = verifier.indexOf('Assert-InstalledNativeService $process.Id $exactNode $exactEntry $token');
const afterEffects = verifier.indexOf('Assert-InstalledDuplicateActivation $process $verifiedHandle $launch $homeDir $labels');
assert.ok(beforeEffects > verifier.indexOf('$process = $reopenedProcess') && afterEffects > beforeEffects);
const effects = verifier.slice(beforeEffects, afterEffects);
assert.match(effects, /if \(\$exerciseEffects\) \{\s*\$ownerBefore = Get-InstalledEffectOwner \$process \$exactNode \$exactEntry\s+Assert-InstalledNativeClipboard \$token \$workspaceAlias\s+Assert-InstalledNativeComputer \$token \$workspaceAlias\s+\$ownerAfter = Get-InstalledEffectOwner \$process \$exactNode \$exactEntry/);
assert.match(effects, /\$ownerBefore\.ProcessId -ne \$ownerAfter\.ProcessId -or \$ownerBefore\.CreationDate -ne \$ownerAfter\.CreationDate/);
assert.match(verifier, /function Get-InstalledEffectOwner[\s\S]*?Get-InstalledServiceChild \$Desktop\.Id \$NodePath \$EntryPath[\s\S]*?Get-NetTCPConnection -LocalAddress '127\.0\.0\.1' -LocalPort \$servicePort -State Listen[\s\S]*?\$listeners\[0\]\.OwningProcess -ne \$child\.ProcessId/);
assert.match(verifier, /Assert-FreshReleaseProof \$freshProofPath \$freshProof\s+if \(-not \$stockReopenEffects -or -not \$effectsVerified\) \{[\s\S]*?RELAI_WINDOWS_STOCK_REOPEN_EFFECTS=installer=\$\(\$recorded\[2\]\) desktop=\$\(\$recorded\[0\]\) clipboard-2 computer-15 same-service profile-unchanged/);
assert.match(verifier, /GITHUB_WORKFLOW_REF -cne \$proofRef/);
assert.match(verifier, /Assert-ExecutableProductVersion \$installer \$version -NativeInstallerSha \$archiveSha[\s\S]*?RELAI_WINDOWS_NATIVE_NSIS_IMAGE=sha256=\$archiveSha native-per-user-role/);
assert.match(verifier, /\$item\.ProductName -ceq 'Rel\.AI MCP' -and\s*\$item\.FileDescription -ceq 'Rel\.AI MCP native per-user installer \(x64\)'/);
assert.match(verifier, /\[IO\.FileShare\]::Read\)[\s\S]*?Get-FileHash -InputStream \$held -Algorithm SHA256[\s\S]*?\[Diagnostics\.FileVersionInfo\]::GetVersionInfo\(\$Path\)/);
assert.match(verifier, /Assert-ExecutableProductVersion \$installer \$version -NativeInstallerSha \$recorded\[2\]/);
assert.match(verifier, /Assert-ExecutableProductVersion \$stockAsset \$StockReleaseTag -NativeInstallerSha \$stockSource\.sha256[\s\S]*?RELAI_WINDOWS_NATIVE_NSIS_STOCK_REFUSED=version=1\.3\.0 exact-image-role[\s\S]*?Invoke-InstallerProcess \$stockAsset/);
assert.match(verifier, /Assert-ExecutableProductVersion \$exactExe \$version/);
assert.match(verifier, /\$healthJson\.version -cne \$version/);
assert.match(verifier, /migration-current-archive-verified/);
assert.match(verifier, /\$install = if \(\$ReleaseInput\) \{ Join-Path \$localAppData 'Programs\\Rel\.AI MCP'/);
assert.match(verifier, /\$releaseFresh\) \{ \$Launch\.EnvironmentVariables\['WEBVIEW2_USER_DATA_FOLDER'\] = \$webview \}/);
// The labels are diagnostic only: every original package-owned path must
// still be tested, including hidden/dangling entries checked by Get-Item.
const uninstallResiduePattern = /^\$removedPaths = [\s\S]*?(?=^if \(\(Get-Sha \$config\) -ne \$configHash\))/m;
const uninstallResidueGuard = guard => {
  assert.ok(guard, 'the fresh/candidate uninstall wait must precede profile verification');
  const lines = guard.split(/\r?\n/u).map(line => line.trim()).filter(line => line && !line.startsWith('#'));
  assert.deepEqual(lines, [
    "$removedPaths = [ordered]@{ 'install-root' = $install; 'start-menu-shortcut' = $link; 'uninstall-registration' = $key }",
    'if ($releaseFresh) {',
    "$removedPaths['desktop-shortcut'] = $desktopLink",
    "$removedPaths['compatibility-registration'] = $compatKey",
    '$removedPaths[\'native-stage\'] = "$install.native-stage"',
    '$removedPaths[\'electron-backup\'] = "$install.electron-backup"',
    '}',
    '$deadline = [Diagnostics.Stopwatch]::StartNew()',
    'while ($true) {',
    '$remaining = @($removedPaths.Keys | Where-Object {',
    '$ownedPath = $removedPaths[$_]',
    '(Test-Path -LiteralPath $ownedPath) -or $null -ne (Get-Item -LiteralPath $ownedPath -Force -ErrorAction SilentlyContinue)',
    '})',
    'if ($remaining.Count -eq 0) { break }',
    'if ($deadline.Elapsed.TotalSeconds -ge 15) {',
    "$prior = if ($null -ne $verificationFailure) { 'failed' } else { 'passed' }",
    'throw "Native uninstaller left package-owned files or registration (slots=$($remaining -join \'|\'), prior-verification=$prior)."',
    '}',
    'Start-Sleep -Milliseconds 200',
    '}'
  ], 'the uninstall wait must fail on bounded, fixed slot labels, never raw paths or prior error text');
};
for (const lineEnding of ['\n', '\r\n']) {
  const source = verifier.replace(/\r?\n/gu, lineEnding);
  const guard = source.match(uninstallResiduePattern)?.[0];
  uninstallResidueGuard(guard);
  for (const [before, after] of [
    ["'uninstall-registration' = $key", "'uninstall-registration' = $compatKey"],
    ["    $removedPaths['desktop-shortcut'] = $desktopLink", ''],
    ["    $removedPaths['compatibility-registration'] = $compatKey", ''],
    ["    $removedPaths['native-stage'] =", "    $removedPaths['wrong-stage'] ="],
    ["$removedPaths['electron-backup'] =", "$removedPaths['wrong-backup'] ="],
    ['if ($remaining.Count -eq 0) { break }', 'if ($remaining.Count -le 1) { break }'],
    ['if ($deadline.Elapsed.TotalSeconds -ge 15) {\n        $prior'.replace('\n', lineEnding), 'if ($deadline.Elapsed.TotalSeconds -ge 30) {\n        $prior'.replace('\n', lineEnding)],
    ['(Test-Path -LiteralPath $ownedPath) -or $null -ne (Get-Item -LiteralPath $ownedPath -Force -ErrorAction SilentlyContinue)', '(Test-Path -LiteralPath $ownedPath)'],
    ["slots=$($remaining -join '|')", "slots=$($removedPaths.Values -join '|')"],
    ['prior-verification=$prior', 'prior-verification=$verificationFailure'],
    ['throw "Native uninstaller left package-owned files or registration (slots=', 'Write-Warning "Native uninstaller left package-owned files or registration (slots=']
  ]) {
    assert.ok(guard.includes(before), 'the negative control must change the measured uninstall block');
    assert.throws(() => uninstallResidueGuard(guard.replace(before, after)), { name: 'AssertionError' });
  }
}
// The native successor proof has its own unchanged native-backup slot.
assert.match(verifier, /if \(\$nativePredecessor\) \{\s+if \(\$null -ne \$verificationFailure\) \{ throw \$verificationFailure \}\s+\$removed = @\(\$install, \$link, \$desktopLink, \$key, \$compatKey,\s+"\$install\.native-stage", "\$install\.native-backup", "\$install\.electron-backup"\)\s+\$deadline = \[Diagnostics\.Stopwatch\]::StartNew\(\)\s+while \(@\(\$removed \| Where-Object \{ \$null -ne \(Get-Item -LiteralPath \$_ -Force -ErrorAction SilentlyContinue\) \}\)\.Count -ne 0\) \{\s+if \(\$deadline\.Elapsed\.TotalSeconds -ge 15\) \{ throw 'The verified native successor did not uninstall cleanly\.' \}/u);
assert.match(verifier, /if \(\(\$releaseFresh -or \$nativePredecessor\) -and \$null -eq \$verificationFailure\) \{[\s\S]*?Invoke-InstallerProcess \(Get-VerifiedNativeUninstaller \$install \$uninstallExecutable \$uninstallerHash\) 0 '\/S'/);
assert.match(verifier, /\(Get-Sha \$uninstaller\.FullName\) -cne \$ExpectedSha/);
assert.match(verifier, /runAttempt = \$env:GITHUB_RUN_ATTEMPT[\s\S]*?installerSha256 = \$recorded\[2\][\s\S]*?uninstallerSha256 = \$uninstallerHash/);
assert.match(verifier, /Assert-FreshReleaseProof \$freshProofPath \$freshProof[\s\S]*?Invoke-InstallerProcess \$stockAsset 0/);
const freshReceipt = verifier.match(/\$freshProof = \[ordered\]@\{([\s\S]*?)\n {4}\}/)?.[1];
assert.ok(freshReceipt);
assert.deepEqual([...freshReceipt.matchAll(/^\s*(\w+) = /gm)].map(field => field[1]), [
  'schema', 'sourceSha', 'runId', 'runAttempt', 'version', 'installIdentity', 'installerSha256', 'desktopSha256',
  'mcpSha256', 'uninstallerSha256', 'inventorySha256', 'fixtureScope', 'registration', 'invocation', 'profileFixture', 'nativeUninstall'
]);
assert.match(freshReceipt, /schema = 'relai-windows-fresh-proof-v2'/);
assert.match(freshReceipt, /inventorySha256 = \$nativeInventorySha/);
assert.match(freshReceipt, /fixtureScope = 'disposable-native-predecessor-not-a-release'/);
assert.match(freshReceipt, /registration = 'hkcu-known-folder-shortcuts-quoted-native-uninstaller-no-quiet'/);
assert.match(verifier, /\$registered\.DisplayName -cne \$name -or \$null -ne \$registered\.PSObject\.Properties\['QuietUninstallString'\]/);
assert.match(verifier, /function Get-VerifiedNativeInventorySha[\s\S]*?ReparsePoint[\s\S]*?\$inventory\.Length -gt 8MB[\s\S]*?\(Get-Sha \$inventory\.FullName\) -cne \$expected/);
assert.match(verifier, /foreach \(\$entry in \$migrationMembers\.GetEnumerator\(\)\)[\s\S]*?\(Get-Sha \$expanded\[\$entry\.Key\]\) -cne \(Get-Sha \$entry\.Value\)[\s\S]*?WriteAllText\(\(Join-Path \$Work 'migration-native-inventory-verified'\), \$receiptHash\)/);
assert.match(verifier, /Compare-Object -CaseSensitive \(\$nativeInventory\.directories \| Sort-Object\) \(\$relativeDirectories \| Sort-Object\)/);
assert.match(verifier, /'fresh-receipt'[\s\S]*?\(Get-VerifiedNativeInventorySha \$Work\) -cne \$nativeInventorySha[\s\S]*?FileMode\]::CreateNew/);
assert.match(verifier, /\$installer = Join-Path \$Work 'Rel\.AI-MCP-Native-Cutover-Setup-x64\.exe'/);
assert.match(verifier, /\$inventory = Get-Item -LiteralPath \(Join-Path \$Directory 'native-migration-inventory\.json'\) -Force -ErrorAction Stop/);
assert.match(verifier, /\$freshProofPath = Join-Path \$Work 'installed-fresh-proof\.json'/);
assert.match(verifier, /function Assert-FreshReleaseProof[\s\S]*?Get-Item -LiteralPath \$Path -Force -ErrorAction Stop[\s\S]*?ReparsePoint[\s\S]*?ReadAllBytes\(\$item\.FullName\)\) -cne \$expectedText/);
const retentionGuardPattern = /# Keep the installed result in place for host teardown and diagnostics\.\r?\n([\s\S]*?)\r?\n {4}return\r?\n\}/;
const retainedChecks = [
  /\$retainedInstaller = Get-Item -LiteralPath \$installer -Force -ErrorAction Stop[\s\S]*?\$retainedInstaller\.PSIsContainer[\s\S]*?ReparsePoint[\s\S]*?\(Get-Sha \$retainedInstaller\.FullName\) -cne \$freshProof\.installerSha256/,
  /\(Get-VerifiedNativeInventorySha \$Work\) -cne \$freshProof\.inventorySha256/,
  /Assert-FreshReleaseProof \$freshProofPath \$freshProof/
];
const assertRetentionGuard = guard => {
  assert.ok(guard, 'the final lifecycle must have a pre-upload guard');
  const success = guard.indexOf('RELAI_WINDOWS_SAME_INSTALLER_LIFECYCLE=');
  assert.ok(success >= 0);
  for (const check of retainedChecks) assert.match(guard.slice(0, success), check);
};
// PowerShell files can use CRLF on a Windows checkout. Exercise the
// positive and all three missing-member controls with both line endings.
for (const lineEnding of ['\n', '\r\n']) {
  const retentionGuard = verifier.replace(/\r?\n/g, lineEnding).match(retentionGuardPattern)?.[1];
  assertRetentionGuard(retentionGuard);
  for (const missingMemberCheck of retainedChecks) {
    assert.throws(() => assertRetentionGuard(retentionGuard.replace(missingMemberCheck, '')),
      { name: 'AssertionError' }, 'the final guard must fail closed if any one file check is absent');
  }
}
const migrationLib = await read('../crates/relai-windows-migration/src/lib.rs');
assert.match(migrationLib, /option_env!\("RELAI_NATIVE_PREDECESSOR_FIXTURE_SHA256"\)/);
assert.match(migrationLib, /pub const VERSION: &'static str = "1\.3\.65535"/);
assert.match(migrationLib, /pub const TARGET: &'static str = "1\.4\.0"/);
assert.match(nsis, /!ifdef RELAI_NATIVE_PREDECESSOR_FIXTURE[\s\S]*?\$0 == "1\.3\.65535"[\s\S]*?\$MigrationHandoff == ""[\s\S]*?Goto already_present/);
assert.match(nsis, /reserve-native-fixture-stage/);
assert.match(nsis, /publish-native-fixture/);
assert.match(owner, /fn open_fresh_native[\s\S]*?require_no_machine_registration\(\)\?[\s\S]*?open_compat[\s\S]*?DisplayVersion[\s\S]*?UninstallString[\s\S]*?QuietUninstallString[\s\S]*?NoModify/);
assert.match(owner, /activate_native_fixture[\s\S]*?key\.write\("DisplayVersion"[\s\S]*?retire_verified_native_fixture[\s\S]*?reopen_verified_desktop/);
assert.match(activation, /NATIVE_RECOVERY_FOLDER: &str = "Rel\.AI MCP\.native-backup"/);
assert.match(activation, /native_fixture_restores_prior_on_registration_failure/);
assert.match(verifier, /Invoke-InstallerProcess \$priorInstaller 0 '\/S'/);
assert.match(verifier, /Invoke-InstallerProcess \$priorInstaller 10 '--updated \/S --force-run'/);
assert.equal((verifier.match(/Invoke-InstallerProcess \$installer 11 '--updated \/S --force-run'/g) ?? []).length, 2);
assert.match(verifier, /RELAI_WINDOWS_NATIVE_FIXTURE_SUCCESSOR=1\.3\.65535-to-1\.4\.0[^\n]*same-per-user profile-unchanged owned-drain uninstalled no-feed/);
const nativeInventoryWriter = await read('../scripts/write-windows-native-inventory.mjs');
assert.match(nativeInventoryWriter, /const required = \['Rel\.AI MCP\.exe', 'Uninstall Rel\.AI MCP\.exe',/);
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
assert.match(verifier, /GetFolderPath\('ApplicationData'\)\) 'com\.relai\.mcp'\)[\s\S]*?::PreserveFreshWindowState\(\s*\$roamingProfiles\['native-roaming-profile'\], \[Guid\]::NewGuid\(\)\)[\s\S]*?Assert-GuardedInstallerEntriesAbsent \$guardedEntries 'fresh-receipt'[\s\S]*?FileMode\]::CreateNew/);
assert.match(verifier, /Guarded Rel\.AI entry must be absent \[\$Phase\/\$\(\$entry\.Key\)\]/);
assert.match(verifier, /RELAI_WINDOWS_SAME_INSTALLER_LIFECYCLE=/);
assert.match(verifier, /stock-electron-removed no-recovery-tree authorized-mcp profile-unchanged/);
assert.match(verifier, /System\.Windows\.Automation|UIAutomationClient/);
assert.match(stdio, /serverInfo[\s\S]*?\$identity\['version'\] -cne \$ExpectedReleaseVersion/);
assert.match(verifier, /if \(\$stockReopenEffects\) \{ Assert-InstalledNsisUpdateListing \$process \$verifiedHandle \$exactExe \}/);
assert.match(verifier, /'Settings' \$link[\s\S]*?'Application' \$link[\s\S]*?'Check for updates' \$button[\s\S]*?Native Windows installer updates are not available through this channel\./);
assert.match(verifier, /RELAI_WINDOWS_NATIVE_NSIS_SETTINGS=installer-reopened official-stable-stock-denied no-download-or-install/);
assert.match(verifier, /if \(\$stockReopenEffects\) \{\s+\$identity = \[Security\.Principal\.WindowsIdentity\]::GetCurrent\(\)[\s\S]*?-not \$identity\.User\.Equals\(\$identity\.Owner\)[\s\S]*?throw 'Stock NSIS Settings proof requires user-default object creation/);
assert.match(verifier, /Get-VerifiedNativeUninstaller \$install \$uninstallExecutable \$uninstallerHash[\s\S]*?ObserveInstalledNsisOwners\(\$reopenedProcess\.Handle\)[\s\S]*?Assert-InstalledNsisUserOwnership \$observedOwners\s+Write-Host 'RELAI_WINDOWS_NSIS_INSTALLED_OWNER=measured-directory-desktop-uninstaller exact-reopened-token-user'/);
assert.match(verifier, /function Assert-InstalledNsisUserOwnership[\s\S]*?\$Observation -cne 'owner-probe=objects directory-owner=match desktop-owner=match uninstaller-owner=match'[\s\S]*?throw/);
const settingsObservation = verifier.slice(verifier.indexOf('function Get-InstalledNsisSettingsFailure'),
  verifier.indexOf('function Assert-InstalledNsisUserOwnership'));
assert.match(settingsObservation, /IsOwnedVisibleWindow\(\$Handle, \$Process\.Id\)/);
assert.match(settingsObservation, /ControlType\]::Button[\s\S]*?IsOffscreen[\s\S]*?return 'offscreen'/);
assert.match(settingsObservation, /This page is not connected to the native backend yet\.[\s\S]*?return 'fallback-visible'/);
assert.doesNotMatch(settingsObservation, /\.Invoke\(|ScrollIntoView|Write-(?:Host|Warning)/);
assert.match(verifier, /\[RelaiInstalledWindow\]::IsOwnedVisibleWindow\(\$Handle, \$Process\.Id\)\) \{\s+\$imageSpelling[\s\S]*?\[RelaiEmptyWebviewScaffold\]::ObserveInstalledNsisOwners\(\$Process\.Handle\)/);
assert.match(verifier, /RELAI_WINDOWS_NATIVE_NSIS_SETTINGS_FAILURE=ui=\$observation observed-image-spelling=\$imageSpelling \$owners"\s+throw/);
assert.match(verifier, /if \(\$releaseFresh -or \$stockReopenEffects\) \{\s+Add-Type -TypeDefinition @'[\s\S]*?class RelaiEmptyWebviewScaffold[\s\S]*?public static string ObserveInstalledNsisOwners[\s\S]*?^'@\s+\}\s+if \(\$releaseFresh\) \{\s+# Exercise the same handle operation/m);
const ownershipObservation = verifier.slice(verifier.indexOf('private static string OwnerMatches'),
  verifier.indexOf('private static void MarkEmptyDirectoryForRemoval'));
assert.match(ownershipObservation, /GetSecurityInfo\(handle, 1, 1, out owner/);
assert.match(ownershipObservation, /user\.Equals\(new SecurityIdentifier\(owner\)\) \? "match" : "mismatch"/);
assert.match(ownershipObservation, /OpenProcessToken\(process, TokenQuery[\s\S]*?identity\.User[\s\S]*?Path\.Combine\(local, "Programs", "Rel\.AI MCP"\)/);
assert.match(ownershipObservation, /PinDirectories\(directory, ShareRead \| ShareWrite, ReadControl\)/);
assert.match(ownershipObservation, /owner-probe=process-token[\s\S]*?owner-probe=token-user[\s\S]*?owner-probe=known-folder[\s\S]*?owner-probe=install-anchor[\s\S]*?owner-probe=objects/);
assert.match(ownershipObservation, /info\.NumberOfLinks != 1\) return "unknown"/);
assert.doesNotMatch(ownershipObservation, /SetSecurityInfo|SetFileInformation|WriteFile|ReadFile\(|ReadAll|\.Value\b|\.Translate\(/);
const nativeMain = await read('../crates/relai-desktop/src/main.rs');
assert.match(nativeMain, /feature = "windows-nsis-release-check",[\s\S]*?not\(feature = "windows-portable-restart"\)/);
assert.match(nativeMain, /fn desktop_check_windows_nsis_updates[\s\S]*?dashboard_document[\s\S]*?with_installed_role\([\s\S]*?Role::WindowsNsis/);
const nsisRole = await read('../crates/relai-desktop/src/windows_nsis_release.rs');
assert.match(nsisRole, /check_native_release_installation\(version\)[\s\S]*?current_exe\(\)[\s\S]*?with_owned_profile[\s\S]*?_uninstaller = hold/);
console.log('Current and historical stock Windows custody and installed proof contracts passed; no Windows install was run.');
