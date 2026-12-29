import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { NATIVE_NODE_CONNECTOR_PUBLISH_MODULES, trimNativeNodeConnectorPublish } from '../scripts/node-runtime-utils.mjs';
import { nativeWindowsStandaloneBearerServer } from '../scripts/packaged-local-mcp-bearer.mjs';
import { isInstalledFixtureBearer } from './fixtures/native-owned-all-effects.mjs';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const read = relativePath => fs.readFileSync(path.join(root, relativePath), 'utf8');
const portableScript = read('scripts/package-native-desktop-windows-portable.ps1');
assert.doesNotMatch(portableScript, /-cjoin/, 'PowerShell must not use the invalid -cjoin operator');
assert.equal(portableScript.includes("-replace '\\', '/'"), false,
  'PowerShell path normalization must not use an invalid single-backslash regex pattern');
assert.match(portableScript, /\.Replace\('\\',\s*'\/'\)/,
  'ZIP entry normalization must use literal backslash replacement');
assert.match(portableScript, /\.Replace\('\/',\s*'\\'\)/,
  'payload path normalization must use literal slash replacement');
assert.equal(portableScript.split('-join').length - 1, 2, 'the archive receipt comparison must use two case-sensitive -join operands');
const portableWorkflow = read('.github/workflows/rust-native-desktop-windows-portable.yml');
const electronPackage = JSON.parse(read('electron/package.json'));

// Both native Windows package roles verify this stage, not the Electron or
// npm service. Compare the exact transform (including Windows checkouts with
// CRLF TypeScript) and prove the receipt verifier rejects restoring a writer.
const serviceStager = read('scripts/stage-node-service-resources.mjs');
assert.match(serviceStager, /if \(platform === 'win32'\) \{\s+await retireNativeNodeConnectorPublish\(destination\);\s+stageNativeWindowsLocalMcpBearer\(destination,/);
assert.match(portableScript, /verify-node-service-resources\.mjs[\s\S]*--root \$resourceRoot --platform win32 --arch x64/);
const stockBinder = read('crates/relai-mcp/src/desktop_service.rs');
assert.match(stockBinder, /launch\.arg\(&command\.entry\)\.args\(\["--host", LOOPBACK_HOST\]\)[\s\S]*\.arg\("--no-profile-write"\)/);
const archivedModules = Object.keys(NATIVE_NODE_CONNECTOR_PUBLISH_MODULES);
assert.deepEqual(archivedModules, ['src/httpServer.ts', 'src/connectionProfile.js']);
const transformed = new Map();
for (const relative of archivedModules) {
  const source = read(relative);
  const trimmed = trimNativeNodeConnectorPublish(relative, source);
  transformed.set(relative, relative === 'src/httpServer.ts' ? nativeWindowsStandaloneBearerServer(trimmed) : trimmed);
  assert(trimmed.length < source.length);
  assert.doesNotMatch(trimmed, /legacy-connection-publish|writeConnectionProfile|writeLaunchEnv|clearConnectionState/);
  assert.match(trimmed, /readLaunchEnv/);
  assert.match(trimmed, /readConnectionProfile/);
  assert.equal(trimNativeNodeConnectorPublish(relative, source.replace(/\r?\n/gu, '\r\n')), trimmed);
  assert.doesNotMatch(trimmed, /\r/u);
  assert.throws(() => trimNativeNodeConnectorPublish(relative, source.replace('legacy-connection-publish begin', 'unexpected region')), /legacy connector writer/);
  assert.throws(() => trimNativeNodeConnectorPublish(relative, source + '\nexport function writeLaunchEnv() {}\n'), /legacy connector writer/);
}
assert.match(transformed.get('src/httpServer.ts'), /function startStandaloneHttpServer\(/);
assert.match(transformed.get('src/httpServer.ts'), /createConfiguredLocalBearerVerifier\(token\)/);
assert.match(transformed.get('src/connectionProfile.js'), /buildConnectionSummary/);
const staged = fs.mkdtempSync(path.join(tmpdir(), 'relai-inert-win-profile-stage-'));
try {
  const manifestName = 'vendor/node-runtime/service-resources.json';
  const manifest = JSON.parse(read(manifestName));
  const digest = bytes => createHash('sha256').update(bytes).digest('hex');
  const record = (relative, contents) => {
    const file = path.join(staged, relative);
    fs.mkdirSync(path.dirname(file), { recursive: true });
    fs.writeFileSync(file, contents);
    return { path: relative, bytes: fs.statSync(file).size, sha256: digest(fs.readFileSync(file)),
      executable: Boolean(fs.statSync(file).mode & 0o111) };
  };
  // Restore each stock mutation module individually and re-hash the altered
  // bytes. The package verifier must catch this before checking PE binaries.
  for (const restored of archivedModules) {
    const lock = record(manifest.dependencyLock, '{}');
    const files = [lock, ...archivedModules.map(relative => record(relative,
      relative === restored ? read(relative) : transformed.get(relative)))];
    fs.writeFileSync(path.join(staged, 'relai-service-runtime.json'), JSON.stringify({
      schemaVersion: 1, packageIdentity: manifest.packageIdentity, platform: 'win32', arch: 'x64',
      serviceEntry: manifest.serviceEntry, electronImports: [], sourceManifestSha256: digest(fs.readFileSync(path.join(root, manifestName))),
      dependencyLock: lock, files
    }));
    const verified = spawnSync(process.execPath, [path.join(root, 'scripts/verify-node-service-resources.mjs'),
      '--root', staged, '--platform', 'win32', '--arch', 'x64'], { encoding: 'utf8' });
    assert.equal(verified.status, 1, verified.stderr);
    assert.match(verified.stderr, /native Windows connector resources differ from the reviewed reader-only modules/);
  }
} finally {
  fs.rmSync(staged, { recursive: true, force: true });
}

assert.equal(electronPackage.build.portable.artifactName, 'Rel.AI-MCP-Portable-${version}.${ext}',
  'the existing public portable EXE contract must remain unchanged');
assert.match(portableScript, /native-portable-zip/,
  'the native portable artifact must carry an explicit package type');
assert.match(portableScript, /relai-service-runtime\.json/,
  'the native portable artifact must consume the verified service receipt');
assert.match(portableScript, /\$entryRelative\s*=\s*'Rel\.AI MCP\.exe'/,
  'the native portable entry must match the canonical Windows producer path');
assert.doesNotMatch(portableScript, /Rel\. AI MCP\.exe/,
  'the portable recipe must not use the non-canonical spaced product path');
assert.match(portableScript, /electronImports/,
  'portable packaging must reject a receipt that does not prove Electron-free resources');
assert.match(portableScript, /selfContained\s*=\s*\$true/,
  'the native portable manifest must assert self-contained contents');
assert.match(portableScript, /updater\s*=\s*\$false[\s\S]*legacyUpgrade\s*=\s*\$false/,
  'the native portable artifact must not claim updater or in-place upgrade semantics');
assert.match(portableScript, /ZipFile\]::CreateFromDirectory/,
  'the native portable recipe must produce a real ZIP archive');
assert.match(portableScript, /Native-Portable-\$Version\.zip/,
  'the native portable recipe must fail closed on a non-distinct archive name');
assert.match(portableScript, /Rel\.AI-MCP-Portable-\$\{version\}\.exe/,
  'the native recipe must document the preserved public Electron portable EXE name');
assert.doesNotMatch(portableScript, /electron:dist|electron-builder|parseLatestMetadata|releaseArtifactNames/i,
  'the native portable recipe must not invoke Electron packaging or fabricate updater metadata');
assert.doesNotMatch(portableScript, /Invoke-Installer|Start-Process|InstalledUpgrade|\/S\b/i,
  'the native portable recipe must not invoke installers or legacy uninstallers');
assert.match(portableWorkflow, /name:\s+Rust native desktop Windows portable ZIP/);
assert.match(portableWorkflow, /verify-installed-native-desktop-windows\.ps1\s+-Mode Package\s+-ReleaseInput/,
  'portable packaging must start from the existing verified native ReleaseInput payload');
assert.match(portableWorkflow, /package-native-desktop-windows-portable\.ps1\s+-Mode Package[\s\S]*-Output \$archive[\s\S]*packaging or verification failed[\s\S]*"path=\$archive"/,
  'the same verified Package output must be handed to the ZIP sidecar upload');
assert.doesNotMatch(portableWorkflow, /package-native-desktop-windows-portable\.ps1\s+-Mode Verify/,
  'the workflow must not repeat the full verification of its unchanged Package output');
const packageMode = portableScript.slice(portableScript.indexOf("if ($Mode -eq 'Package')"), portableScript.indexOf('if (-not $Archive)'));
assert.match(packageMode, /CreateFromDirectory\(\$stage, \$Output,[^\n]+\)\s*Assert-PortableArchive \$Output \$Version/,
  'Package verifies the completed output with the same full digest and entry checks as external Verify');
assert.match(portableScript, /if \(-not \$Archive\)[\s\S]*Assert-PortableArchive \$Archive \$Version\s*$/,
  'independent verification remains available for an archive supplied later');
assert.match(portableWorkflow, /Rel\.AI-MCP-Native-Portable-\$version\.zip/,
  'the native ZIP must use a distinct artifact name');
assert.match(portableWorkflow, /actions\/upload-artifact/);
assert.doesNotMatch(portableWorkflow, /electron:dist|electron-builder|latest\.yml|\.blockmap/i,
  'the native portable workflow must not touch the Electron feed');
assert.match(portableWorkflow, /Rel\.AI-MCP-Portable-\$version\.exe/,
  'the workflow must assert the public Electron portable EXE is not replaced');

const recipe = read('crates/relai-desktop/packaging/windows/portable.nsi');
const installer = read('crates/relai-desktop/packaging/windows/candidate.nsi');
const directoryPin = read('crates/relai-desktop/packaging/windows/held-directory.nsh');
const smoke = read('test/fixtures/native-installed-windows-portable.ps1');
const buildStep = portableWorkflow.slice(portableWorkflow.indexOf('      - name: Build and inspect the exact standalone native EXE'),
  portableWorkflow.indexOf('      - name: Verify the standalone native EXE under its own wrapper'));
const launchStep = portableWorkflow.slice(portableWorkflow.indexOf('      - name: Verify the standalone native EXE under its own wrapper'),
  portableWorkflow.indexOf('      - name: Upload native portable ZIP sidecar'));
assert.match(portableWorkflow, /runs-on: windows-2025\s*timeout-minutes: 45/);
assert.match(buildStep, /if: github\.event_name == 'push'\s*id: standalone-build[\s\S]*-Mode BuildStandalone -Payload \$payload -Version \$version -Work \$work[\s\S]*Standalone native portable build proof failed[\s\S]*"exe_sha256=\$\(\$proof\.exeSha256\)"[\s\S]*"records_sha256=\$\(\$proof\.recordsSha256\)"/);
assert.match(launchStep, /if: github\.event_name == 'push'\s*timeout-minutes: 10[\s\S]*steps\.standalone-build\.outputs\.exe_sha256[\s\S]*steps\.standalone-build\.outputs\.records_sha256[\s\S]*Remove-Item Env:PORTABLE_VERIFIED_EXE_SHA256,Env:PORTABLE_VERIFIED_RECORDS_SHA256[\s\S]*-Mode Standalone -Payload \$payload -Version \$version -Work \$work\s*`\s*-ExpectedExeSha256 \$expectedExe -ExpectedRecordsSha256 \$expectedRecords/);
assert.doesNotMatch(launchStep, /BuildStandalone|continue-on-error|if: always\(\)/);
assert.equal((portableScript.match(/@\(New-PortableExe \$Payload/g) ?? []).length, 1);
assert.equal((portableScript.match(/Invoke-NativePortableProof \$candidate/g) ?? []).length, 1);
const proofReader = portableScript.slice(portableScript.indexOf('function Open-VerifiedPortableProofInput'),
  portableScript.indexOf("if ($Mode -ne 'Standalone'"));
assert.match(proofReader, /Assert-RegularFile \$Path[\s\S]*FileShare\]::Read[\s\S]*\$held.Length -gt \$MaximumBytes[\s\S]*Get-FileHash -InputStream \$held -Algorithm SHA256[\s\S]*-cne \$Digest[\s\S]*\$held.Position = 0[\s\S]*Open-VerifiedPortableProofInput \$Path \$Digest 8MB[\s\S]*StreamReader\]::new\(\$held,[\s\S]*ConvertFrom-Csv/);
assert.match(portableScript, /if \(\$build\) \{[\s\S]*New-PortableExe \$Payload \$candidate \$Work \$compiler \$extractor[\s\S]*Get-Sha256 \$candidate[\s\S]*\$sourceRecords \| Export-Csv -LiteralPath \$recordsPath[\s\S]*return \[PSCustomObject\]@\{ exeSha256 = \$candidateHash; recordsSha256 = Get-Sha256 \$recordsPath \}[\s\S]*\$candidatePin = Open-VerifiedPortableProofInput \$candidate \$ExpectedExeSha256\s*try \{\s*\$sourceRecords = @\(Read-VerifiedPortableRecords \$recordsPath \$ExpectedRecordsSha256\)[\s\S]*Invoke-NativePortableProof \$candidate \$ExpectedExeSha256 \$sourceRecords\s*\} finally \{ \$candidatePin\.Dispose\(\) \}/);
assert.match(portableWorkflow, /"path=\$archive"[\s\S]*path: \$\{\{ steps\.portable\.outputs\.path \}\}/);
assert.equal((portableWorkflow.match(/uses: actions\/upload-artifact/g) ?? []).length, 1, 'only the ZIP is exported');
assert.match(portableScript, /\$candidate = Join-Path \$Work "Rel\.AI-MCP-Portable-\$Version\.exe"/);
assert.match(portableScript, /'sha256\.txt'[\s\S]*\$hashes\[0\][\s\S]*\$hashes\[1\]/);
assert.match(portableScript, /\$validation = Assert-NativePayload \$Stage[\s\S]*Write-ResourceCleanupInclude[\s\S]*& \$Compiler '\/WX'/);
assert.match(portableScript, /Plugins\/x86-unicode\/System\.dll/);
assert.match(portableScript, /Assert-PortableRecords \$expected \(Get-PayloadFiles \$expanded\) -ArchiveMembers/);
assert.match(portableScript, /\$pending\[\$relative\]\.sha256 -cne \$item\.sha256/);
for (const source of [recipe, installer]) assert.match(source, /!include "held-directory\.nsh"/);
assert.match(directoryPin, /CreateFileW[\s\S]*0x02200000[\s\S]*GetFileInformationByHandleEx[\s\S]*GetFinalPathNameByHandleW/);
assert.match(recipe, /RequestExecutionLevel user[\s\S]*SilentInstall silent[\s\S]*CRCCheck force/);
assert.match(recipe, /CoCreateGuid[\s\S]*GetTokenInformation[\s\S]*ConvertSidToStringSidW[\s\S]*O:\$3D:P\(A;OICI;FA;;;\$3\)[\s\S]*CreateDirectoryW/);
assert.match(recipe, /Call ReservePortableRoot[\s\S]*ExecWait '"\$INSTDIR\\\$\{OWNER_EXE\}"\$R4' \$R6[\s\S]*!insertmacro RemoveNativeResources[\s\S]*RMDir "\$INSTDIR"[\s\S]*SetErrorLevel \$R6/);
assert.doesNotMatch(recipe, /WriteReg|WriteUninstaller|CreateShortcut|RMDir\s+\/r|ExecShell|electron|powershell|cmd\.exe/i);
for (const source of [portableScript, smoke]) {
  assert.match(source, /RUNNER_ENVIRONMENT -cne 'github-hosted'/);
  assert.match(source, /GITHUB_EVENT_NAME -cne 'push'/);
  assert.match(source, /rust-native-desktop-windows-portable\.yml@refs\/heads\/rust-port/);
}
assert.match(smoke, /'fresh','relocated'/);
assert.match(smoke, /Assert-InstalledNativeService \$desktop\.Id \$node \$entryPath \$token/);
assert.match(smoke, /RELAI_NATIVE_PORTABLE_FRESH_BEARER[\s\S]*Assert-InstalledNativeComputer \$token \$alias[\s\S]*SetEnvironmentVariable\(\$testMarker, \$savedMarker, 'Process'\)/);
assert.doesNotMatch(smoke, /WriteAllText\(\$bearer|RandomNumberGenerator|rotated|\$before\[1\]\s*=/);
assert.match(smoke, /Get-NativePortableChild \$wrapper 'relai-portable-owner\.exe' \$Expected/);
assert.match(smoke, /Get-NativePortableChild \$owner 'Rel\.AI MCP\.exe' \$Expected/);
assert.match(smoke, /restart-busy[\s\S]*Invoke-PortableRestartWork[\s\S]*restart-handoff[\s\S]*\$desktop\.ExitCode -ne 118[\s\S]*\$priorService\.HasExited[\s\S]*Get-NativePortableChild \$owner[\s\S]*Assert-InstalledNativeService \$desktop\.Id \$node \$entryPath \$token/);
assert.match(smoke, /restart-busy-work-begin[\s\S]*restart-busy-menu[\s\S]*restart-busy-confirmation[\s\S]*restart-busy-result[\s\S]*restart-busy-continuity[\s\S]*restart-busy-work-cancel/);
assert.equal((smoke.match(/Invoke-PortableRestartMenu \$desktop/g) ?? []).length, 2, 'one menu gesture per busy or idle proof');
assert.equal((smoke.match(/Invoke-PortableRestartPrompt \$desktop \$restartOrigin \$false/g) ?? []).length, 2,
  'both Yes prompts use the original HWND of their single menu post');
assert.equal((smoke.match(/Invoke-PortableRestartPrompt \$desktop \$restartOrigin \$true/g) ?? []).length, 1,
  'only the Busy result can use its exact native OK');
const prompts = smoke.slice(smoke.indexOf('function Find-PortableRestartPrompt'),
  smoke.indexOf('function Get-PortableStartObservation'));
assert.match(smoke, /\$origin = \$Desktop\.MainWindowHandle[\s\S]*PostRestart\(\$origin, \[uint32\]\$Desktop\.Id\)[\s\S]*return \$origin/);
assert.match(smoke, /phase = 'restart-busy-confirmation'[\s\S]*Invoke-PortableRestartPrompt \$desktop \$restartOrigin \$false \(\[ref\]\$confirmationObservation\)[\s\S]*\$detail = Get-PortableRestartConfirmationDetail \$confirmationObservation\s+throw/);
assert.match(smoke, /phase = 'restart-busy-result'[\s\S]*Invoke-PortableRestartPrompt \$desktop \$restartOrigin \$true \(\[ref\]\$busyObservation\)[\s\S]*\$busyObservation -ceq 'owner-unavailable'[\s\S]*\$detail = ' reason=owner-unavailable'[\s\S]*\$busyObservation -cmatch '\\A\(\?:origin-unavailable[^']+\\z'[\s\S]*\$detail = " result=\$busyObservation"/);
assert.match(smoke, /phase = 'restart-busy-continuity'[\s\S]*Get-InstalledEffectOwner[\s\S]*\$still\.ProcessId -ne \$child\.ProcessId[\s\S]*\$still\.CreationDate -ne \$child\.CreationDate[\s\S]*Invoke-PortableRestartWork \$token \$alias 6518 -Action cancel -WorkId \$work\.work_id[\s\S]*phase = 'restart-busy-work-status'[\s\S]*Invoke-PortableRestartWork \$token \$alias 6519 -Action status -WorkId \$work\.work_id[\s\S]*Get-InstalledEffectOwner[\s\S]*\$still\.ProcessId -ne \$child\.ProcessId[\s\S]*\$still\.CreationDate -ne \$child\.CreationDate[\s\S]*RELAI_WINDOWS_NATIVE_PORTABLE_BUSY=exact-dialog same-generation work-cancelled/);
assert.equal((smoke.match(/Invoke-PortableRestartWork \$token \$alias 6518 -Action cancel/g) ?? []).length, 1);
assert.equal((smoke.match(/Invoke-PortableRestartWork \$token \$alias 6519 -Action status/g) ?? []).length, 1);
assert.match(prompts, /ObserveRestartPrompt\(\$Origin, \[uint32\]\$Desktop\.Id, \$BusyResult[\s\S]*Finish or cancel active Work before restarting\.[\s\S]*Restart Rel\.AI and keep your current local data\?[\s\S]*FromHandle\(\$modal\)[\s\S]*ProcessId -eq \$Desktop\.Id[\s\S]*ClassName -ceq '#32770'[\s\S]*Name -ceq 'Restart Rel\.AI'/);
assert.match(prompts, /Could not confirm a safe restart\. Close Rel\.AI normally\.[\s\S]*\$stage = 'owner-unavailable'[\s\S]*elseif \(Test-VisibleName \$window \$text\)[\s\S]*\$bodySeen = \$true[\s\S]*FromHandle\(\$buttonHandle\)[\s\S]*Name -ceq \$label[\s\S]*IsEnabled[\s\S]*IsOffscreen[\s\S]*BoundingRectangle\.IsEmpty[\s\S]*\$afterModal -ne \$modal[\s\S]*\$stage -ceq 'owner-unavailable'\) \{ return \$stage \}[\s\S]*\$afterButton -ne \$buttonHandle -or \$afterId -ne \$buttonId/);
assert.equal((prompts.match(/::ClickRestartPrompt\(/g) ?? []).length, 1);
assert.match(prompts, /TotalMilliseconds -lt 22000[\s\S]*Find-PortableRestartPrompt[\s\S]*\$stage -cin @\('ready', 'owner-unavailable'\)[\s\S]*Start-Sleep -Milliseconds 120\s*\}\s*if \(\$stage -ceq 'ready'\)[\s\S]*::ClickRestartPrompt\(\$Origin, \$modal, \$button, \$buttonId, \$Desktop\.Handle/,
  'failure is not actionable, and only read witnesses can repeat');
assert.doesNotMatch(prompts, /InvokePattern|\.Invoke\(|SetFocus\(|SendKeys|Get-Content|CommandLine|Standard(?:Error|Output)|\$_.Exception/);
const busyButton = smoke.slice(smoke.indexOf('private static string ObserveBusyPushbutton'),
  smoke.indexOf('public static string ObserveRestartPrompt'));
assert.match(busyButton, /EnumChildWindows\(modal[\s\S]*\+\+seen > 64[\s\S]*GetParent\(hwnd\) != modal[\s\S]*GetClassName\(hwnd[\s\S]*GetWindowLongW\(hwnd, -16[\s\S]*0x40000000[\s\S]*GetDlgCtrlID\(hwnd\)/);
assert.match(busyButton, /String\.Equals\(kind, "Static", StringComparison\.OrdinalIgnoreCase\)[\s\S]*0x0100[\s\S]*!passive && !interactiveIds\.Add\(id\)[\s\S]*pushbutton-id-ambiguous/);
assert.match(busyButton, /String\.Equals\(kind, "Button", StringComparison\.OrdinalIgnoreCase\)[\s\S]*style & 0x000F[\s\S]*<= 1[\s\S]*\+\+buttons != 1[\s\S]*GetParent\(candidate\) != modal[\s\S]*GetWindowThreadProcessId\(candidate, out pid\) != thread \|\| pid != expected[\s\S]*!IsWindowVisible\(candidate\)[\s\S]*!IsWindowEnabled\(candidate\)[\s\S]*GetDlgCtrlID\(candidate\) != candidateId[\s\S]*controlId = candidateId/);
assert.doesNotMatch(busyButton, /GetDlgItem\(|PostMessage|SendMessage|SetForegroundWindow|\.Invoke\(/);
const modalObservation = smoke.slice(smoke.indexOf('public static string ObserveRestartPrompt'),
  smoke.indexOf('public static bool ForegroundRestartPrompt'));
assert.match(modalObservation, /EnumThreadWindows\(thread[\s\S]*\+\+seen > 64[\s\S]*GetWindow\(hwnd, 4[^)]*\) != origin[\s\S]*ownerPid != expected[\s\S]*!= "#32770"/);
assert.match(modalObservation, /GetWindowText\(found[\s\S]*!= "Restart Rel\.AI"[\s\S]*modal = found;[\s\S]*if \(busyResult\) return ObserveBusyPushbutton\(found, expected, thread, out control, out controlId\);[\s\S]*yesId = 6[\s\S]*GetDlgItem\(found, yesId\)[\s\S]*GetParent\(button\) != found[\s\S]*IsWindowEnabled\(button\)/);
assert.match(modalObservation, /EnumChildWindows\(found[\s\S]*GetParent\(hwnd\) == found && GetDlgCtrlID\(hwnd\) == yesId[\s\S]*count != 1 \|\| different/);
assert.doesNotMatch(modalObservation, /PostMessage|SendMessage|SetForegroundWindow|\.Invoke\(/);
const targetedClick = smoke.slice(smoke.indexOf('public static bool ForegroundRestartPrompt'),
  smoke.indexOf('public static bool PostRestart'));
assert.match(targetedClick, /GetForegroundWindow\(\) == modal && IsWindowEnabled\(modal\)/);
assert.match(targetedClick, /EnumDesktopWindows\(IntPtr\.Zero[\s\S]*hwnd == origin[\s\S]*hwnd == modal[\s\S]*!sawOrigin \|\| !sawModal[\s\S]*ObserveRestartPrompt\(origin, expected, busyResult,[\s\S]*currentModal != modal \|\| currentButton != button \|\| currentId != buttonId[\s\S]*GetProcessId\(process\) != expected \|\| WaitForSingleObject\(process, 0\) != 0x102[\s\S]*!ForegroundRestartPrompt\(modal\)[\s\S]*remaining <= 0[\s\S]*SendMessageTimeoutW\(button, 0x00F5, UIntPtr\.Zero, IntPtr\.Zero,[\s\S]*Math\.Min\(1000, remaining\)/);
assert.equal((targetedClick.match(/SendMessageTimeoutW\(/g) ?? []).length, 1);
assert.doesNotMatch(targetedClick, /Set(?:Active|Foreground)Window\(|AttachThreadInput\(|SendInput\(|PostMessage\(|SendKeys/);
assert.match(portableScript, /--features native-portable-main[\s\S]*relai-portable-owner\.exe/);
assert.match(portableWorkflow, /--features custom-protocol,windows-local-setup,windows-portable-restart/);
assert.match(read('crates/relai-desktop/src/portable_restart.rs'), /on_menu_event[\s\S]*MessageBoxW[\s\S]*drain_for_restart\(&resources\)[\s\S]*finish_restart\(epoch\)/);
assert.doesNotMatch(read('crates/relai-desktop/build.rs'), /desktop_restart|portable_restart/);
assert.match(smoke, /AreAccessRulesProtected[\s\S]*GetOwner[\s\S]*Assert-PortableRecords \$Expected \(Get-PayloadFiles \$Path\)/);
assert.match(smoke, /\$record\.PSObject\.Properties\['error'\]/);
assert.doesNotMatch(smoke, /\$record\.error\b/);
const workReceipt = smoke.slice(smoke.indexOf('function Invoke-PortableRestartWork'),
  smoke.indexOf('function Wait-PortableSavedDashboard'));
assert.match(workReceipt, /ValidateSet\('begin','cancel','status'\)[\s\S]*'cancel' \{[\s\S]*\$arguments\.work_id = \$WorkId[\s\S]*\$arguments\.reason = \$cancelReason[\s\S]*'status' \{[\s\S]*\$arguments\.work_id = \$WorkId[\s\S]*\$arguments\.detail = 'compact'/);
assert.match(workReceipt, /Invoke-LocalServiceRequest 'POST' '\/mcp' \$Token \$request 'tools\/call' 'relai_work'[\s\S]*\$record\.id -ne \$Id[\s\S]*\$receipt\.ok -isnot \[bool\][\s\S]*\$receipt\.work_id -cne \$WorkId/);
assert.match(workReceipt, /\$receipt\.status -cne 'cancelled'[\s\S]*\$receipt\.duplicate -isnot \[bool\] -or \$receipt\.duplicate[\s\S]*\$receipt\.endReason -cne 'cancellation_requested'[\s\S]*\$receipt\.terminalReason -cne \$cancelReason/);
assert.match(workReceipt, /\$receipt\.status -cne 'planning' -or \$receipt\.identity -cne 'work_session' -or[\s\S]*\$receipt\.work_id -cnotmatch \$workPattern/);
assert.match(workReceipt, /\$receipt\.workspace\.alias -cne \$Workspace[\s\S]*\$receipt\.task\.status -cne 'cancelled'[\s\S]*\$receipt\.task\.current\.activity -cne \$cancelReason/);
assert.match(workReceipt, /catch \{[\s\S]*\$FailureDetail\.Value = " work=\$stage"\s*\}\s*throw/);
assert.doesNotMatch(workReceipt, /\$_.Exception|Start-Sleep|RELAI_WINDOWS_NATIVE_PORTABLE_BUSY|explicit_cancellation/);
const generations = smoke.split("$phase = 'restart-handoff-prior'");
assert.equal(generations.length, 2);
assert.match(generations[0], /Wait-InstalledSetupButton \$desktop -BringIntoView -FailureReason/);
const handoff = smoke.slice(smoke.indexOf("$phase = 'restart-handoff-prior'"),
  smoke.indexOf("$phase = 'restart-dashboard'"));
assert.match(handoff, /restart-handoff-prior[\s\S]*GetProcessById\(\$child\.ProcessId\)[\s\S]*\[void\]\$priorService\.Handle/);
assert.match(handoff, /restart-handoff-menu[\s\S]*Invoke-PortableRestartMenu \$desktop[\s\S]*restart-handoff-confirmation[\s\S]*Invoke-PortableRestartPrompt \$desktop \$restartOrigin \$false \(\[ref\]\$confirmationObservation\)[\s\S]*Get-PortableRestartConfirmationDetail \$confirmationObservation\s+throw/);
assert.match(handoff, /restart-handoff-desktop[\s\S]*-not \$desktop\.WaitForExit\(22000\) -or \$desktop\.ExitCode -ne 118/);
assert.match(handoff, /restart-handoff-drain[\s\S]*-not \$priorService\.HasExited -or \$owner\.HasExited -or \$wrapper\.HasExited[\s\S]*restart-handoff-successor[\s\S]*Get-NativePortableChild \$owner 'Rel\.AI MCP\.exe' \$Expected -SuccessorImage \(\[ref\]\$successorImage\)[\s\S]*\$next\.Id -eq \$priorDesktop -or \(Split-Path -Parent \$successorImage\) -ine \$extraction/);
assert.doesNotMatch(handoff, /\.MainModule\b/);
assert.match(handoff, /-SuccessorImage \(\[ref\]\$successorImage\)[\s\S]*-ArgumentData \$argumentData -DesktopEnvelope/);
const portableArgv = smoke.slice(smoke.indexOf('function Test-NativePortableCommand'), smoke.indexOf('function Get-NativePortableChild'));
assert.match(portableArgv, /ArgumentData\.Count -eq 0[\s\S]*\$command\.Success[\s\S]*DecodeCommandLine\(\$CommandLine\)[\s\S]*\$DesktopEnvelope -and \$parts\[1\] -cne '--'[\s\S]*\[string\]::Equals\(\$parts\[\$start \+ \$i\], \$ArgumentData\[\$i\], \[StringComparison\]::Ordinal\)/);
const decodeArgv = smoke.slice(smoke.indexOf('public static string[] DecodeCommandLine'), smoke.indexOf('public static string ReadOwnedExecutable'));
assert.match(decodeArgv, /CommandLineToArgvW\(commandLine, out count\)[\s\S]*count < 1 \|\| count > 10[\s\S]*LocalFree\(argv\)/);
assert.match(recipe, /GetCommandLineW\(\)[\s\S]*lstrlenW[\s\S]*NSIS_MAX_STRLEN[\s\S]*CompareStringOrdinal\(w r2,i -1,p r0,i -1,i 0\) i \.r2'\s*IntCmp \$2 2 0 unavailable unavailable/);
assert.match(recipe, /IntCmp \$4 \$1 executable_end 0 unavailable[\s\S]*System::Call '\*\$3\(&i2 \.r6\)'[\s\S]*IntCmp \$6 32 capture_tail 0 0[\s\S]*IntCmp \$6 9 capture_tail 0 0[\s\S]*IntCmp \$5 2 unavailable 0 0/);
assert.match(recipe, /capture_tail:\s*StrCpy \$R4 "\$CMDLINE" "" \$4\s*Return[\s\S]*ExecWait '"\$INSTDIR\\\$\{OWNER_EXE\}"\$R4'/);
assert.doesNotMatch(recipe, /GetParameters|StrCpy \$R4 " \$R4"/);
assert.match(smoke, /'--tail=quoted terminal' \+ \(' ' \* 2\)[\s\S]*' "--tail=quoted terminal' \+ \(' ' \* 2\)/);
assert.match(smoke, /\$argumentLine = ''\s*if \(\$reopen\)[\s\S]*space ' \+ \[char\]0x4E2D[\s\S]*\$launch\.Arguments = \$argumentLine[\s\S]*Get-NativePortableChild \$wrapper 'relai-portable-owner\.exe' \$Expected -ArgumentData \$argumentData[\s\S]*Get-NativePortableChild \$owner 'Rel\.AI MCP\.exe' \$Expected -ArgumentData \$argumentData -DesktopEnvelope/);
const nativeOwner = read('crates/relai-windows-launcher/src/windows/extraction/native.rs');
assert.match(nativeOwner, /native_application_tail\(std::env::args_os\(\)\.skip\(1\)\)[\s\S]*loop \{[\s\S]*suspended_portable\(&desktop, root, &tail\)/);
const nativePortable = read('crates/relai-desktop/src/portable_restart.rs');
assert.match(nativePortable, /args_os\(\)\.skip\(1\)[\s\S]*separator != "--" \|\| args\.next\(\)\.is_none\(\)[\s\S]*NativePortableMain::claim/);
assert.doesNotMatch(read('crates/relai-desktop/src/main.rs'), /std::env::args|parse_args|\.cli\(\)/);
assert.match(smoke, /RELAI_WINDOWS_NATIVE_PORTABLE_STANDALONE=[^\n]+opaque-argv-preserved/);
const childAdmission = smoke.slice(smoke.indexOf('function Get-NativePortableChild'), smoke.indexOf('function Invoke-PortableRestartWork'));
assert.match(childAdmission, /TotalSeconds -lt 60[\s\S]*Get-CimInstance -ClassName Win32_Process -Filter "ParentProcessId=\$\(\$Parent.Id\) AND Name='\$Name'"[\s\S]*\$rows\.Count -gt 1[\s\S]*GetProcessById\(\$row\.ProcessId\)/);
assert.match(childAdmission, /\[void\]\$child\.Handle[\s\S]*if \(\$SuccessorImage\) \{[\s\S]*ReadOwnedExecutable\(\$child\.Handle, \[uint32\]\$row\.ProcessId\)[\s\S]*IsNullOrEmpty\(\$path\)[\s\S]*\} else \{\s*\$path = \$child\.MainModule\.FileName/);
assert.match(childAdmission, /\$child\.SessionId -ne \$Parent\.SessionId -or \$child\.StartTime -lt \$Parent\.StartTime[\s\S]*\$path -ine \$row\.ExecutablePath[\s\S]*\(Split-Path -Leaf \$path\) -cne \$Name[\s\S]*-not \(Test-NativePortableCommand \$row\.CommandLine \$path \$ArgumentData \(\[bool\]\$DesktopEnvelope\)\)/);
assert.match(childAdmission, /Assert-PortableExtraction \(Split-Path -Parent \$path\) \$Expected[\s\S]*\$child\.HasExited -or \$Parent\.HasExited[\s\S]*\$SuccessorImage\.Value = \$path[\s\S]*return \$child[\s\S]*\$child\.Dispose\(\); throw/);
assert.equal((childAdmission.match(/ReadOwnedExecutable\(/g) ?? []).length, 1);
assert.equal((smoke.match(/-SuccessorImage \(\[ref\]/g) ?? []).length, 1, 'only the successor opts in');
const successorStages = ['parent', 'cim-query', 'multiple', 'process', 'handle', 'kernel-image', 'session-time',
  'cim-image', 'cim-image-empty', 'image-name', 'argv', 'argv-empty', 'extraction', 'ended', 'deadline'];
const reobserve = childAdmission.slice(childAdmission.indexOf('if ($SuccessorImage -and [string]::IsNullOrEmpty($row.ExecutablePath))'),
  childAdmission.indexOf("if ($Observation) { $Observation.Value = 'cim-image' }"));
assert.ok(reobserve.length > 0);
assert.deepEqual(Array.from(childAdmission.replace(reobserve, '').matchAll(/\$Observation\.Value = '([a-z-]+)'/g), match => match[1]), successorStages);
for (const [, stage] of reobserve.matchAll(/\$Observation\.Value = '([a-z-]+)'/g)) assert.ok(successorStages.includes(stage));
assert.equal((childAdmission.match(/Get-CimInstance\b/g) ?? []).length, 2, 'only a missing successor CIM image permits re-observation');
assert.equal((childAdmission.match(/GetProcessById\(/g) ?? []).length, 1, 'never reopen or replace the held process');
assert.equal((childAdmission.match(/Stopwatch\]::StartNew\(/g) ?? []).length, 1, 'one deadline for all observations');
assert.match(reobserve, /\$created = \$row\.CreationDate[\s\S]*\$child\.HasExited -or \$Parent\.HasExited[\s\S]*\$created -isnot \[datetime\] -or \$row\.CreationDate -ne \$created/);
assert.match(reobserve, /\$row\.ProcessId -ne \$child\.Id -or \$row\.ParentProcessId -ne \$Parent\.Id[\s\S]*\$row\.Name -cne \$Name -or \$row\.SessionId -ne \$child\.SessionId/);
assert.match(reobserve, /if \(-not \[string\]::IsNullOrEmpty\(\$row\.ExecutablePath\)\) \{ break \}[\s\S]*-not \[string\]::IsNullOrEmpty\(\$row\.CommandLine\)[\s\S]*-not \(Test-NativePortableCommand [^\n]+\) \{ throw \$changed \}/);
assert.match(reobserve, /\$watch\.ElapsedMilliseconds \+ 150 -ge 60000[\s\S]*Start-Sleep -Milliseconds 150[\s\S]*Floor\(60 - \$watch.Elapsed.TotalSeconds\)[\s\S]*\$remaining -lt 1[\s\S]*Get-CimInstance -ClassName Win32_Process -Filter "ParentProcessId=\$\(\$Parent.Id\) AND Name='\$Name'" -OperationTimeoutSec \$remaining -ErrorAction Stop/);
assert.match(reobserve, /\$rows\.Count -gt 1[\s\S]*\$rows\.Count -ne 1[\s\S]*\$watch.Elapsed.TotalSeconds -ge 60[\s\S]*\$row = \$rows\[0\]/);
assert.doesNotMatch(reobserve, /GetProcessById|\.Dispose\(|return\b|\$SuccessorImage\.Value|\$child\s*=|\$path\s*=/);
assert.match(childAdmission, /if \(\$path -ine \$row\.ExecutablePath\) \{\s*if \(\$Observation -and \[string\]::IsNullOrEmpty\(\$row\.ExecutablePath\)\) \{ \$Observation\.Value = 'cim-image-empty' \}\s*throw \$changed/);
assert.match(childAdmission, /if \(-not \(Test-NativePortableCommand [^\n]+\) \{\s*if \(\$Observation -and \[string\]::IsNullOrEmpty\(\$row\.CommandLine\)\) \{ \$Observation\.Value = 'argv-empty' \}\s*throw \$changed/);
assert.equal((smoke.match(/-Observation \(\[ref\]\$successorObservation\)/g) ?? []).length, 1);
assert.ok(handoff.includes("$successorObservation -cmatch '\\A(?:" + successorStages.join('|') + ")\\z'"));
assert.match(handoff, /\$detail = " successor=\$successorObservation"\s*\}\s*throw\s*\}[\s\S]*\$detail = ' successor=generation'\s*\$next\.Dispose\(\)\s*throw/);
assert.doesNotMatch(childAdmission, /Write-(?:Host|Warning|Error)|\$_.Exception|Invoke-PortableRestart/);
const imageWitness = smoke.slice(smoke.indexOf('public static string ReadOwnedExecutable'), smoke.indexOf('private static string ObserveBusyPushbutton'));
assert.match(imageWitness, /expected == 0 \|\| GetProcessId\(process\) != expected\) return null/);
assert.match(imageWitness, /StringBuilder\(32768\)[\s\S]*!QueryFullProcessImageNameW\(process, 0[^,]*, path, ref length\)[\s\S]*length == 0 \|\| length >= \(uint\)path\.Capacity \|\| length != \(uint\)path\.Length\) return null/);
assert.doesNotMatch(imageWitness, /OpenProcess|EnumProcess|GetModule|while \(|Thread\.Sleep|Console\./);
for (const entry of ['Invoke-PortableRestartMenu', 'Invoke-PortableRestartPrompt', 'Get-NativePortableChild', 'WaitForExit']) {
  assert.equal(handoff.split(entry).length, 2, entry + ' remains a single existing action or wait');
}
const confirmationDetail = smoke.slice(smoke.indexOf('function Get-PortableRestartConfirmationDetail'),
  smoke.indexOf('function Invoke-PortableRestartPrompt'));
assert.match(confirmationDetail, /-cmatch '\\A\(\?:origin-unavailable[\s\S]*\)\\z'[\s\S]*return " confirmation=\$Observation"[\s\S]*return ''/);
assert.doesNotMatch(handoff + confirmationDetail, /\$_.Exception|Start-Sleep|Invoke-LocalServiceRequest|Write-(?:Host|Warning|Error)/);
const restartedClipboard = smoke.slice(smoke.indexOf("$phase = 'restart-clipboard'"),
  smoke.indexOf("$phase = 'restart-computer'"));
assert.equal((restartedClipboard.match(/Assert-InstalledNativeClipboard \$token \$alias/g) ?? []).length, 1);
assert.match(restartedClipboard, /try \{\s*Assert-InstalledNativeClipboard \$token \$alias -PortableOwnerlessCleanup\s*\} catch \{\s*\$clipboardFailure = Get-PortableRestartClipboardFailure \(\[string\]\$_.Exception.Message\)\s*\$detail = " clipboard=\$clipboardFailure"\s*throw\s*\}/);
assert.doesNotMatch(restartedClipboard, /Invoke-LocalServiceRequest|Start-Sleep|WaitForExit|\.Body\b/);
const clipboardFailureProof = smoke.slice(smoke.indexOf('function Get-PortableRestartClipboardFailure'),
  smoke.indexOf('function Invoke-PortableRestartMenu'));
assert.match(clipboardFailureProof, /-cmatch '\\AInstalled native Clipboard \(clipboard_write id=901\|clipboard_read id=902\) code=\(\[A-Z0-9_-\]\{1,40\}\)\\z'/);
assert.match(clipboardFailureProof, /\$code -cin \$common[\s\S]*\$write -and \$code -cin @\('INVALID_TEXT_LENGTH', 'CLIPBOARD_WRITE_OUTCOME_UNKNOWN'\)[\s\S]*-not \$write -and \$code -ceq 'ROUNDTRIP_MISMATCH'[\s\S]*return "\$\{operation\}:\$code"[\s\S]*return 'unclassified'/);
assert.match(clipboardFailureProof, /-ceq 'Installed native Clipboard code=LOCAL_FIXTURE_CLEANUP_FAILED'\) \{\s*return 'cleanup:LOCAL_FIXTURE_CLEANUP_FAILED'/);
assert.doesNotMatch(clipboardFailureProof, /Invoke-LocalServiceRequest|Write-(?:Host|Warning|Error)|throw|return \$Message|return \$Matches/);
const installedVerifier = read('scripts/verify-installed-native-desktop-windows.ps1');
assert.match(installedVerifier, /verify-node-service-resources\.mjs[\s\S]*--root \$Stage --platform win32 --arch x64/);
assert.match(installedVerifier, /\$CommandLine\.Substring\(\$launchArgs\.Length\) -cmatch '[^'\n]+--no-profile-write/);
assert.equal((smoke.match(/Assert-InstalledNativeClipboard \$token \$alias -PortableOwnerlessCleanup/g) ?? []).length, 2);
assert.doesNotMatch(installedVerifier, /Assert-InstalledNativeClipboard \$token \$workspaceAlias -PortableOwnerlessCleanup/);
assert.match(installedVerifier, /if \(\$writeConfirmed\) \{[\s\S]*if \(\$PortableOwnerlessCleanup\) \{ Clear-PortableClipboardFixture \$expected \}\s*else \{ Clear-InstalledClipboardFixture \$expected \}/);
assert.match(installedVerifier, /\[Windows\.Forms\.Clipboard\]::GetText\([\s\S]*\) -cne \$Expected[\s\S]*\[Windows\.Forms\.Clipboard\]::Clear\(\)/);
const nativeCleanup = smoke.slice(smoke.indexOf('public static class RelaiNativePortableClipboard'),
  smoke.indexOf('public static class RelaiNativePortableMenu'));
assert.match(nativeCleanup, /expected\.Length != Prefix\.Length \+ 32[\s\S]*StartsWith\(Prefix, StringComparison\.Ordinal\)[\s\S]*!OpenClipboard\(IntPtr.Zero\)/);
assert.match(nativeCleanup, /IsClipboardOwnerless\(\) && MatchesSynthetic\(expected\) &&\s*EmptyClipboard\(\) && IsClipboardOwnerless\(\)[\s\S]*finally \{\s*closed = CloseClipboard\(\);[\s\S]*return cleared && closed/);
assert.match(nativeCleanup, /\[DllImport\("user32\.dll", SetLastError=true\)\] private static extern IntPtr GetClipboardOwner\(\);/);
assert.match(nativeCleanup, /private static bool IsClipboardOwnerless\(\) \{[\s\S]*SetLastError\(0\);\s*IntPtr owner = GetClipboardOwner\(\);\s*int error = Marshal\.GetLastWin32Error\(\);\s*return owner == IntPtr\.Zero && error == 0;/);
assert.match(nativeCleanup, /EnumClipboardFormats\(format\)[\s\S]*Marshal\.GetLastWin32Error\(\) != 0[\s\S]*\+\+count > 4 \|\| \(format != Unicode && format != 1 && format != 7 && format != 16\)[\s\S]*!unicode[\s\S]*GetClipboardData\(Unicode\)[\s\S]*GlobalSize\(block\).*2 \* \(expected.Length \+ 1\)/);
assert.match(nativeCleanup, /GlobalLock\(block\)[\s\S]*Marshal\.ReadInt16\(contents, i \* 2\) == expected\[i\][\s\S]*Marshal\.ReadInt16\(contents, expected.Length \* 2\) == 0[\s\S]*GlobalUnlock\(block\) \|\| Marshal\.GetLastWin32Error\(\) == 0[\s\S]*return same && unlocked/);
assert.doesNotMatch(nativeCleanup, /SetClipboardData|PostMessage|SendMessage|Clipboard\.Clear|Marshal\.PtrToString|Thread\.Sleep|Console\./);
const setupButton = installedVerifier.slice(installedVerifier.indexOf('function Wait-InstalledSetupButton('),
  installedVerifier.indexOf('function Assert-PristineServiceCredentials'));
assert.match(setupButton, /\$window\.Current\.ProcessId -eq \$Process\.Id[\s\S]*\$buttons\.Count -eq 1/);
assert.match(setupButton, /\$current\.IsOffscreen[\s\S]*\$BringIntoView -and -not \$scrolled[\s\S]*ScrollItemPattern[\s\S]*\$scrolled = \$true[\s\S]*\$scroll\.ScrollIntoView\(\)/);
assert.match(setupButton, /\$revealedHwnd = \$handle[\s\S]*\$revealedPid = \$window\.Current\.ProcessId[\s\S]*\$scroll\.ScrollIntoView\(\)/);
assert.match(setupButton, /\$scrolled -and \(\$handle -ne \$revealedHwnd -or \$Process\.Id -ne \$revealedPid\)/);
assert.match(setupButton, /\$scroll\.ScrollIntoView\(\)[\s\S]*continue[\s\S]*InvokePattern[\s\S]*\$Process\.MainWindowHandle -ne \$revealedHwnd[\s\S]*\$window\.Current\.ProcessId -ne \$revealedPid[\s\S]*return \$invoke/);
assert.doesNotMatch(setupButton, /\.Invoke\(|SetFocus\(|SendKeys/);
assert.match(installedVerifier, /\$button = Wait-InstalledSetupButton \$desktop\r?\n/,
  'ordinary installed Setup never opts into the Portable reveal');
const explicitStart = smoke.slice(smoke.indexOf("$phase = 'explicit-start-button'"), smoke.indexOf("$phase = 'saved-dashboard'"));
assert.equal((explicitStart.match(/\$button\.Invoke\(\)/g) ?? []).length, 1, 'fresh Start is invoked exactly once');
assert.match(explicitStart, /explicit-start-pristine[\s\S]*explicit-start-invoke[\s\S]*explicit-start-publication[\s\S]*explicit-start-profile[\s\S]*explicit-start-bearer/);
assert.match(explicitStart, /TotalSeconds -gt 25[\s\S]*Get-PortableStartObservation[\s\S]*\$observed -cmatch/);
const startObservation = smoke.slice(smoke.indexOf('function Get-PortableStartObservation'), smoke.indexOf('function Invoke-NativePortableProof'));
assert.match(startObservation, /Test-Path -LiteralPath \$_ -PathType Leaf[\s\S]*Get-InstalledServiceChild[\s\S]*Test-LocalPortClosed/);
assert.doesNotMatch(startObservation, /Get-Content|CommandLine|Standard(Error|Output)|\$_.Exception/);
assert.doesNotMatch(smoke.replace('Get-PortableRestartClipboardFailure ([string]$_.Exception.Message)', ''),
  /\$_.Exception\.Message|\$_.ScriptStackTrace/);
for (const generation of generations) {
  assert.match(generation, /Wait-PortableSavedDashboard \$desktop \$owner \$wrapper \$alias[\s\S]*Assert-PristineServiceCredentials[\s\S]*Get-InstalledEffectOwner[\s\S]*Assert-InstalledNativeService[\s\S]*Assert-InstalledNativeClipboard \$token \$alias[\s\S]*Assert-PortableNativeComputer \$token \$alias[\s\S]*Get-InstalledEffectOwner/);
}
assert.match(generations[1], /\$wrapper\.HasExited -or \$owner\.HasExited -or \$same\.ProcessId -ne \$successor\.ProcessId[\s\S]*\$same\.CreationDate -ne \$successor\.CreationDate/);
assert.match(smoke, /CloseMainWindow[\s\S]*Wait-InstalledServiceStopped[\s\S]*\$wrapper\.WaitForExit[\s\S]*Test-Path -LiteralPath \$extraction[\s\S]*Compare-Object \$before \$after/);
assert.doesNotMatch(smoke, /Remove-Item|Stop-Process|\.Kill\(|Invoke-Installer/);

const exampleBytes = Buffer.alloc(32, 0xff);
const sample = exampleBytes.toString('base64url');
const repo = 'Kyne0328/rel-ai-chatgpt-web-harness';
const hosted = {
  GITHUB_ACTIONS:'true', RUNNER_OS:'Windows', RUNNER_ENVIRONMENT:'github-hosted',
  GITHUB_REPOSITORY:repo, GITHUB_REF:'refs/heads/rust-port', GITHUB_EVENT_NAME:'push',
  GITHUB_WORKFLOW_REF:repo + '/.github/workflows/rust-native-desktop-windows-portable.yml@refs/heads/rust-port',
  RELAI_NATIVE_INSTALLED_COMPUTER_TEST:'1', RELAI_NATIVE_PORTABLE_FRESH_BEARER:'1',
  RELAI_NATIVE_INSTALLED_TOKEN:sample,
};
for (const native of [true,false]) {
  for (const size of [32,64]) {
    assert.equal(isInstalledFixtureBearer('d'.repeat(size),{},native),true,'stock hex fixture unchanged');
  }
}
assert.equal(isInstalledFixtureBearer(sample,hosted,true),true);
assert.equal(isInstalledFixtureBearer(sample,hosted,false),false);
for (const [key,value] of Object.entries(hosted)) {
  assert.equal(isInstalledFixtureBearer(sample,{...hosted,[key]:undefined},true),false);
  assert.equal(isInstalledFixtureBearer(sample,{...hosted,[key]:value + '-invalid'},true),false);
}
for (const spelling of [sample + '=', sample + '\\n', sample.slice(0,-1) + 'B', '+' + sample.slice(1),
                       '/' + sample.slice(1), sample.slice(1), sample + 'A', null, {}]) {
  assert.equal(isInstalledFixtureBearer(spelling,{...hosted,RELAI_NATIVE_INSTALLED_TOKEN:spelling},true),false);
}
for (let value=0; value<256; value++) {
  const generated=Buffer.alloc(32,value).toString('base64url');
  assert.equal(isInstalledFixtureBearer(generated,{...hosted,RELAI_NATIVE_INSTALLED_TOKEN:generated},true),true);
}
assert.match(read('test/fixtures/app-capture-dispatch-probe.mjs'), /isInstalledFixtureBearer\(token,env,nativeTargetsOnly\)/);
assert.match(read('test/fixtures/native-owned-all-effects.mjs'), /isInstalledFixtureBearer\(token,env,true\)/);

console.log('Native Windows portable artifact boundary tests passed.');
