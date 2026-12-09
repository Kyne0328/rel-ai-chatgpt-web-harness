param(
    [Parameter(Mandatory = $true)][ValidateSet('Package', 'InstalledSmoke')][string] $Mode,
    [Parameter(Mandatory = $true)][string] $Binary,
    [Parameter(Mandatory = $true)][string] $McpBinary,
    [Parameter(Mandatory = $true)][string] $Work
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$name = 'Rel.AI MCP Native Cutover'
$root = Split-Path $PSScriptRoot -Parent
$key = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\RelAIMcpNativeCutover'
$assets = Join-Path $root 'public/assets'
$paths = @{
    'relai-desktop.exe' = $Binary
    'mcp\relai-mcp.exe' = $McpBinary
    'LICENSE' = (Join-Path $root 'LICENSE')
    'NOTICE' = (Join-Path $root 'NOTICE')
    'geist-LICENSE.txt' = (Join-Path $assets 'geist-LICENSE.txt')
    'geist-mono-LICENSE.txt' = (Join-Path $assets 'geist-mono-LICENSE.txt')
}
$installer = Join-Path $Work 'Rel.AI-MCP-Native-Cutover-Setup-x64.exe'

function Get-Sha([string] $Path) {
    (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant()
}

function Assert-CleanX64Binary([string] $Path) {
    $reader = [IO.BinaryReader]::new([IO.File]::OpenRead($Path))
    try {
        if ($reader.ReadUInt16() -ne 0x5A4D) { throw 'Not a Windows PE executable.' }
        $reader.BaseStream.Position = 0x3c
        $offset = $reader.ReadUInt32()
        if ($offset -lt 64 -or $offset -gt ($reader.BaseStream.Length - 6)) { throw 'Invalid PE header.' }
        $reader.BaseStream.Position = $offset
        if ($reader.ReadUInt32() -ne 0x00004550 -or $reader.ReadUInt16() -ne 0x8664) {
            throw 'Not a native Windows x64 executable.'
        }
    } finally { $reader.Dispose() }
    $text = [Text.Encoding]::ASCII.GetString([IO.File]::ReadAllBytes($Path))
    if ($text -match 'REL_AI_DESKTOP_SMOKE_HOME|RELAI_NATIVE_DESKTOP_SMOKE_READY|relai-native-smoke:') {
        throw 'Refusing to package an instrumented smoke executable.'
    }
}

function Assert-Evergreen {
    $client = '{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}'
    foreach ($location in @("HKLM:\SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\$client",
                            "HKCU:\SOFTWARE\Microsoft\EdgeUpdate\Clients\$client")) {
        $value = Get-ItemPropertyValue -LiteralPath $location -Name pv -ErrorAction SilentlyContinue
        $installedVersion = $null
        if ([version]::TryParse([string]$value, [ref]$installedVersion) -and $installedVersion -gt [version]'0.0.0.0') {
            Write-Host "System Evergreen WebView2: $installedVersion"
            return
        }
    }
    throw 'The hosted runner does not have the required system Evergreen WebView2 Runtime.'
}

function Invoke-InstallerProcess([string] $File, [int] $ExpectedExit = 0, [string] $Arguments = '/S') {
    $options = [Diagnostics.ProcessStartInfo]::new($File, $Arguments)
    $options.UseShellExecute = $false
    $proc = [Diagnostics.Process]::Start($options)
    try {
        if (-not $proc.WaitForExit(45000)) { throw 'Installer process timed out.' }
        if ($proc.ExitCode -ne $ExpectedExit) {
            throw "Installer or uninstaller exited $($proc.ExitCode); expected $ExpectedExit."
        }
    } finally {
        if (-not $proc.HasExited) { $proc.Kill(); $proc.WaitForExit() }
        $proc.Dispose()
    }
}

function Test-VisibleName($Window, [string] $Label) {
    $property = [System.Windows.Automation.AutomationElement]::NameProperty
    $exact = [System.Windows.Automation.PropertyCondition]::new($property, $Label)
    foreach ($match in $Window.FindAll([System.Windows.Automation.TreeScope]::Descendants, $exact)) {
        if (-not $match.Current.IsOffscreen -and -not $match.Current.BoundingRectangle.IsEmpty) { return $true }
    }
    return $false
}

function Assert-UninstallerRefusesJunction([string] $Install, [string] $Fixture) {
    $owned = Join-Path $Install 'mcp'
    $moved = Join-Path $Install 'mcp-test-held'
    $outside = Join-Path $Fixture 'uninstall-boundary'
    [IO.Directory]::CreateDirectory($outside) | Out-Null
    $sentinel = Join-Path $outside 'relai-mcp.exe'
    [IO.File]::WriteAllText($sentinel, 'synthetic outside payload must survive')
    $hash = Get-Sha $sentinel
    [IO.Directory]::Move($owned, $moved)
    try {
        New-Item -ItemType Junction -Path $owned -Value $outside | Out-Null
        if (-not ((Get-Item -LiteralPath $owned -Force).Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            throw 'The uninstall guard fixture is not a junction.'
        }
        # NSIS _?= is deliberately last and unquoted. The direct process
        # exposes .onInit's refusal rather than the normal relaunch stub.
        Invoke-InstallerProcess (Join-Path $Install 'Uninstall.exe') 7 ('/S _?=' + $Install)
        if ((Get-Sha $sentinel) -ne $hash -or -not (Test-Path -LiteralPath $key)) {
            throw 'Candidate uninstaller crossed the synthetic junction boundary.'
        }
        Write-Host 'RELAI_WINDOWS_CANDIDATE_UNINSTALL_JUNCTION_REFUSED'
    } finally {
        $linkItem = Get-Item -LiteralPath $owned -Force -ErrorAction SilentlyContinue
        if ($linkItem -and ($linkItem.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            # Delete the test link itself, never the pointed-to directory.
            [IO.Directory]::Delete($owned, $false)
        }
        [IO.Directory]::Move($moved, $owned)
    }
}

function Get-RegistrationState {
    $paths = @(
        'HKCU:\Environment',
        'HKLM:\SYSTEM\CurrentControlSet\Control\Session Manager\Environment'
    )
    $settings = @($paths | ForEach-Object {
        [string](Get-ItemPropertyValue -LiteralPath $_ -Name 'Path' -ErrorAction SilentlyContinue)
    })
    $aliases = @(
        'HKCU:\Software\Microsoft\Windows\CurrentVersion\App Paths\relai-mcp.exe',
        'HKLM:\Software\Microsoft\Windows\CurrentVersion\App Paths\relai-mcp.exe',
        'HKLM:\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\App Paths\relai-mcp.exe'
    )
    foreach ($alias in $aliases) {
        if (Test-Path -LiteralPath $alias) { throw 'The candidate sidecar has an unexpected global launcher registration.' }
    }
    $settings | ConvertTo-Json -Compress
}

Assert-CleanX64Binary $Binary
Assert-CleanX64Binary $McpBinary
$appConfig = Get-Content -LiteralPath (Join-Path $root 'crates/relai-desktop/tauri.conf.json') -Raw | ConvertFrom-Json
$version = $appConfig.version
if ($appConfig.identifier -ne 'com.relai.mcp') { throw 'Unexpected native app identifier.' }
if ($version -notmatch '^[0-9]+\.[0-9]+\.[0-9]+$') { throw 'Unexpected native app package version.' }

if ($Mode -eq 'Package') {
    if (Test-Path -LiteralPath $Work) { throw 'Use a fresh output directory.' }
    $payload = Join-Path $Work 'payload'
    [IO.Directory]::CreateDirectory($payload) | Out-Null
    foreach ($entry in $paths.GetEnumerator()) {
        $destination = Join-Path $payload $entry.Key
        [IO.Directory]::CreateDirectory((Split-Path $destination -Parent)) | Out-Null
        Copy-Item -LiteralPath $entry.Value -Destination $destination
    }
    Copy-Item -LiteralPath (Join-Path $assets 'favicon.ico') -Destination $payload
    $nsis = Join-Path ([Environment]::GetEnvironmentVariable('ProgramFiles(x86)')) 'NSIS/makensis.exe'
    $recipe = Join-Path $root 'crates/relai-desktop/packaging/windows/candidate.nsi'
    & $nsis '/WX' '/V3' "/DPAYLOAD_DIR=$payload" "/DAPP_VERSION=$version" "/DCANDIDATE_EXE=$installer" $recipe
    if ($LASTEXITCODE -ne 0 -or -not (Test-Path -LiteralPath $installer -PathType Leaf)) {
        throw 'NSIS did not produce the branch-only installer.'
    }
    $zip = Join-Path $env:ProgramFiles '7-Zip/7z.exe'
    $listing = & $zip 'l' '-slt' '--' $installer
    if ($LASTEXITCODE -ne 0 -or -not ($listing -match '^Type = Nsis$')) {
        throw 'Could not inspect the native installer.'
    }
    $archivePaths = @($listing | Where-Object { $_ -like 'Path = *' } | Select-Object -Skip 1 |
        ForEach-Object { (($_ -replace '^Path = ', '') -replace '^\$INSTDIR[\\/]', '') -replace '/', '\' })
    # Extractors may or may not list the NSIS-generated uninstaller. It is
    # independently required and exercised from the actual installed payload.
    $archivePaths = @($archivePaths | Where-Object { $_ -ne 'Uninstall.exe' })
    # Only the checksum-pinned NSIS compiler's own temporary guard DLL is
    # accepted as an engine member. It is not an installed payload.
    $engineMember = '$PLUGINSDIR\System.dll'
    $engineCompilerFile = Join-Path (Split-Path $nsis -Parent) 'Plugins/x86-unicode/System.dll'
    $archiveAllowlist = @($paths.Keys) + $engineMember
    if (Compare-Object -CaseSensitive ($archiveAllowlist | Sort-Object) ($archivePaths | Sort-Object)) {
        throw "Unexpected archive payload: $($archivePaths -join ', ')."
    }
    $exploded = Join-Path $Work 'archive-inspection'
    & $zip 'x' '-y' "-o$exploded" '--' $installer | Out-Null
    if ($LASTEXITCODE -ne 0) { throw 'Could not extract the NSIS payload for byte verification.' }
    $basePath = (Get-Item -LiteralPath $exploded).FullName
    $expanded = @{}
    foreach ($file in @(Get-ChildItem -LiteralPath $exploded -Recurse -File -Force)) {
        $relative = $file.FullName.Substring($basePath.Length).TrimStart([char[]]'\/') -replace '^\$INSTDIR[\\/]', ''
        if ($relative -eq 'Uninstall.exe') { continue }
        if ($expanded.ContainsKey($relative) -or ($file.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            throw 'Unexpected duplicate or redirected installer archive member.'
        }
        $expanded[$relative] = $file.FullName
    }
    foreach ($entry in $paths.GetEnumerator()) {
        if (-not $expanded.ContainsKey($entry.Key) -or (Get-Sha $expanded[$entry.Key]) -ne (Get-Sha $entry.Value)) {
            throw "Installer archive bytes did not match: $($entry.Key)."
        }
    }
    if (Compare-Object -CaseSensitive ($archiveAllowlist | Sort-Object) ($expanded.Keys | Sort-Object)) {
        throw 'Extracted installer archive differs from the exact allowlist.'
    }
    $engineHash = Get-Sha $engineCompilerFile
    if ((Get-Sha $expanded[$engineMember]) -ne $engineHash) {
        throw 'Temporary NSIS guard plugin differs from the pinned compiler input.'
    }
    Write-Host "RELAI_WINDOWS_ARCHIVE_COMPILER_ONLY_SYSTEM_DLL_SHA256=$engineHash"
    [IO.File]::WriteAllLines((Join-Path $Work 'sha256.txt'), @((Get-Sha $Binary), (Get-Sha $McpBinary), (Get-Sha $installer)))
    Write-Host "RELAI_WINDOWS_INSTALLER_ARCHIVE_VERIFIED=$((Get-Sha $installer))"
    return
}

if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or
    $env:RUNNER_OS -ne 'Windows') {
    throw 'Installed UI testing requires the disposable interactive hosted Windows runner.'
}
$recorded = @(Get-Content -LiteralPath (Join-Path $Work 'sha256.txt'))
if ($recorded.Count -ne 3 -or $recorded[0] -ne (Get-Sha $Binary) -or
    $recorded[1] -ne (Get-Sha $McpBinary) -or $recorded[2] -ne (Get-Sha $installer)) {
    throw 'Installer or input executable changed after package verification.'
}
Assert-Evergreen
$localAppData = [Environment]::GetFolderPath('LocalApplicationData')
$install = Join-Path $localAppData $name
# Tauri's normal Windows composition resolves Known Folder LocalAppData
# plus the actual app identifier. Only the throwaway hosted runner's
# previously absent profile may be used, and the runner disposes of it.
$webview = Join-Path $localAppData $appConfig.identifier
$link = Join-Path ([Environment]::GetFolderPath('Programs')) "$name.lnk"
$exactExe = Join-Path $install 'relai-desktop.exe'
$exactMcp = Join-Path $install 'mcp/relai-mcp.exe'
$registrationBefore = Get-RegistrationState
foreach ($existing in @($install, $link, $key, $webview,
    (Join-Path ([Environment]::GetFolderPath('ApplicationData')) 'com.relai.mcp'),
    (Join-Path ([Environment]::GetFolderPath('ApplicationData')) 'Rel.AI MCP'),
    (Join-Path ([Environment]::GetFolderPath('UserProfile')) '.rel-ai-mcp'))) {
    if (Test-Path -LiteralPath $existing) { throw 'Runner already has Rel.AI files or a candidate registration.' }
}
foreach ($registry in @('HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall',
                         'HKLM:\Software\Microsoft\Windows\CurrentVersion\Uninstall',
                         'HKLM:\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall')) {
    $existingProducts = @(Get-ChildItem -LiteralPath $registry -ErrorAction SilentlyContinue |
        Get-ItemProperty -ErrorAction SilentlyContinue |
        Where-Object { $_.PSObject.Properties['DisplayName'] -and $_.DisplayName -like 'Rel.AI MCP*' })
    if ($existingProducts.Count -gt 0) { throw 'Runner already has a registered Rel.AI installation.' }
}

# Files and ACL changes below are restricted to one newly created synthetic fixture.
$homeDir = Join-Path $Work ('profile-' + [Guid]::NewGuid().ToString('N'))
$state = Join-Path $homeDir 'state'
$project = Join-Path $homeDir 'project'
$config = Join-Path $state 'config.json'
New-Item -ItemType Directory -Path $homeDir | Out-Null
$identity = [Security.Principal.WindowsIdentity]::GetCurrent()
try {
    $owner = $identity.User
    $acl = Get-Acl -LiteralPath $homeDir
    $acl.SetAccessRuleProtection($true, $false)
    $acl.SetOwner($owner)
    $rule = [Security.AccessControl.FileSystemAccessRule]::new($owner, 'FullControl', 'ContainerInherit,ObjectInherit', 'None', 'Allow')
    $acl.SetAccessRule($rule)
    Set-Acl -LiteralPath $homeDir -AclObject $acl
    New-Item -ItemType Directory -Path $state,$project | Out-Null
    $workspaceAlias = 'RelaiWindowsProjectsProof'
    $workspaceEntries = @{}
    $workspaceEntries[$workspaceAlias] = @{ path = $project }
    $fixture = @{ version = 7; workspaces = $workspaceEntries } | ConvertTo-Json -Depth 5 -Compress
    [IO.File]::WriteAllText($config, $fixture, [Text.UTF8Encoding]::new($false))
    foreach ($file in @($state, $config)) {
        $acl = Get-Acl -LiteralPath $file
        $acl.SetOwner($owner)
        Set-Acl -LiteralPath $file -AclObject $acl
    }
} finally { $identity.Dispose() }
$configHash = Get-Sha $config
$mcpCwd = Join-Path $homeDir 'mcp-cwd'
$grantedFile = Join-Path $project 'owned.txt'
$decoyFile = Join-Path $mcpCwd 'owned.txt'
[IO.Directory]::CreateDirectory($mcpCwd) | Out-Null
$utf8 = [Text.UTF8Encoding]::new($false)
[IO.File]::WriteAllText($grantedFile, "header`r`nexact installed file line`r`n", $utf8)
[IO.File]::WriteAllText((Join-Path $project 'ungranted.txt'), 'synthetic and not granted', $utf8)
[IO.File]::WriteAllText($decoyFile, 'unrelated cwd decoy', $utf8)

function Assert-InstalledDuplicateActivation($Primary, [IntPtr]$Handle, $Launch, $Root, $Labels) {
    if ($Primary.HasExited -or $handle -eq [IntPtr]::Zero -or
        -not [RelaiInstalledWindow]::IsOwnedVisibleWindow($handle, $Primary.Id)) {
        throw 'The verified installed dashboard window lost its owner or visibility.'
    }
    # WebView/runtime infrastructure may already expose other top-level
    # handles. Keep a baseline of them; the second launch must add none.
    $baselineWindows = @([RelaiInstalledWindow]::VisibleUnownedWindows($Primary.Id))
    if ($handle -notin $baselineWindows) {
        throw 'The verified dashboard was absent from the installed window baseline.'
    }
    if ([RelaiInstalledWindow]::IsIconic($handle)) {
        throw 'The verified installed dashboard was already minimized.'
    }
    if (-not [RelaiInstalledWindow]::ShowWindowAsync($handle, 6)) { # SW_MINIMIZE
        throw 'Windows did not accept the minimize request for the verified dashboard.'
    }
    $deadline = [Diagnostics.Stopwatch]::StartNew()
    while (-not [RelaiInstalledWindow]::IsIconic($handle) -or
        [RelaiInstalledWindow]::GetForegroundWindow() -eq $handle) {
        if ($Primary.HasExited -or $deadline.Elapsed.TotalSeconds -ge 3) {
            throw 'The installed dashboard did not minimize and lose native focus.'
        }
        Start-Sleep -Milliseconds 50
    }

    # The documented WebView2 override is a second-process-only tripwire.
    # The original process retains its verified default Known Folder profile.
    $sentinel = Join-Path $Root 'unopened-duplicate-webview'
    if (Test-Path -LiteralPath $sentinel) { throw 'Duplicate profile sentinel already exists.' }
    $Launch.EnvironmentVariables['WEBVIEW2_USER_DATA_FOLDER'] = $sentinel
    try { $duplicate = [Diagnostics.Process]::Start($Launch) }
    finally { [void]$Launch.EnvironmentVariables.Remove('WEBVIEW2_USER_DATA_FOLDER') }
    try {
        $restored = $false
        $deadline.Restart()
        while ($deadline.Elapsed.TotalSeconds -lt 8) {
            if ($Primary.HasExited -or -not [RelaiInstalledWindow]::IsOwnedWindow($handle, $Primary.Id)) {
                throw 'Duplicate launch replaced the installed dashboard window.'
            }
            $currentWindows = @([RelaiInstalledWindow]::VisibleUnownedWindows($Primary.Id))
            if (@($currentWindows | Where-Object { $_ -notin $baselineWindows }).Count -ne 0 -or
                (-not $duplicate.HasExited -and
                 [RelaiInstalledWindow]::VisibleUnownedWindows($duplicate.Id).Length -ne 0)) {
                throw 'Duplicate launch created a new installed top-level window.'
            }
            if (Test-Path -LiteralPath $sentinel) { throw 'Duplicate launch initialized a second WebView profile.' }
            if ($duplicate.HasExited -and $duplicate.ExitCode -ne 0) { throw 'Duplicate installed executable did not exit normally.' }
            if ($duplicate.HasExited -and -not [RelaiInstalledWindow]::IsIconic($handle) -and
                [RelaiInstalledWindow]::IsOwnedVisibleWindow($handle, $Primary.Id) -and
                [RelaiInstalledWindow]::GetForegroundWindow() -eq $handle) {
                $restored = $true
                break
            }
            Start-Sleep -Milliseconds 50
        }
        if (-not $restored) { throw 'The duplicate did not exit and focus the same restored installed window.' }
        $window = [System.Windows.Automation.AutomationElement]::FromHandle($handle)
        if (-not $window -or $window.Current.ProcessId -ne $Primary.Id -or
            @($Labels | Where-Object { -not (Test-VisibleName $window $_) }).Count -ne 0) {
            throw 'The restored installed window lost its verified dashboard content.'
        }
        Write-Host 'RELAI_WINDOWS_INSTALLED_DUPLICATE=exit0 same-window focused no-second-profile'
    } finally {
        if (-not $duplicate.HasExited) { $duplicate.Kill(); [void]$duplicate.WaitForExit(5000) }
        $duplicate.Dispose()
    }
}

Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;

public static class RelaiInstalledWindow {
    private delegate bool WindowCallback(IntPtr window, IntPtr unused);

    [DllImport("user32.dll")]
    private static extern bool EnumWindows(WindowCallback callback, IntPtr unused);

    [DllImport("user32.dll")]
    private static extern bool IsWindowVisible(IntPtr window);

    [DllImport("user32.dll")]
    private static extern uint GetWindowThreadProcessId(IntPtr window, out uint owner);

    [DllImport("user32.dll")]
    private static extern IntPtr GetWindow(IntPtr window, uint command);

    // Same top-level window criteria as Process.MainWindowHandle. Owned
    // auxiliary WebView/tool windows are not independent dashboard windows.
    public static bool IsOwnedWindow(IntPtr window, uint processId) {
        uint owner;
        return GetWindowThreadProcessId(window, out owner) != 0 && owner == processId;
    }

    public static bool IsOwnedVisibleWindow(IntPtr window, uint processId) {
        const uint GW_OWNER = 4;
        return IsOwnedWindow(window, processId) && IsWindowVisible(window)
            && GetWindow(window, GW_OWNER) == IntPtr.Zero;
    }

    [DllImport("user32.dll")]
    public static extern bool ShowWindowAsync(IntPtr window, int command);

    [DllImport("user32.dll")]
    public static extern bool IsIconic(IntPtr window);

    [DllImport("user32.dll")]
    public static extern IntPtr GetForegroundWindow();

    public static IntPtr[] VisibleUnownedWindows(uint processId) {
        var windows = new System.Collections.Generic.List<IntPtr>();
        bool complete = EnumWindows(delegate (IntPtr current, IntPtr unused) {
            if (IsOwnedVisibleWindow(current, processId)) {
                windows.Add(current);
            }
            return true;
        }, IntPtr.Zero);
        if (!complete) {
            throw new InvalidOperationException("Could not enumerate test-owned windows.");
        }
        return windows.ToArray();
    }
}
'@
Invoke-InstallerProcess $installer
$verificationFailure = $null
try {
    $installedNames = @(Get-ChildItem -LiteralPath $install -Force | ForEach-Object {
        if ($_.Attributes -band [IO.FileAttributes]::ReparsePoint) {
            throw 'Unexpected reparse point in installed package.'
        }
        if ($_.PSIsContainer) {
            if ($_.Name -cne 'mcp') { throw 'Unexpected directory in installed package.' }
            Get-ChildItem -LiteralPath $_.FullName -Force | ForEach-Object {
                if ($_.PSIsContainer -or ($_.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
                    throw 'Unexpected nested directory or reparse point in the installed MCP payload.'
                }
                'mcp\' + $_.Name
            }
        } else {
            $_.Name
        }
    })
    if (Compare-Object -CaseSensitive ($installedNames | Sort-Object) ((@($paths.Keys) + 'Uninstall.exe') | Sort-Object)) {
        throw 'Installed Windows payload contains unexpected files.'
    }
    foreach ($entry in $paths.GetEnumerator()) {
        if ((Get-Sha (Join-Path $install $entry.Key)) -ne (Get-Sha $entry.Value)) {
            throw "Installed bytes did not match: $($entry.Key)."
        }
    }
    $shortcutMaker = New-Object -ComObject WScript.Shell
    $shortcut = $shortcutMaker.CreateShortcut($link)
    if (-not (Test-Path -LiteralPath $link) -or $shortcut.TargetPath -ne $exactExe) {
        throw 'Installed Start Menu shortcut does not target the verified executable.'
    }
    $registered = Get-ItemProperty -LiteralPath $key
    if ($registered.InstallLocation -ne $install -or $registered.DisplayVersion -ne $version) {
        throw 'Wrong isolated Windows installer registration.'
    }
    Write-Host "RELAI_WINDOWS_INSTALLED_PAYLOAD_VERIFIED=$((Get-Sha $exactExe))"
    Write-Host "RELAI_WINDOWS_INSTALLED_MCP_PAYLOAD_VERIFIED=$((Get-Sha $exactMcp))"
    if ((Get-RegistrationState) -cne $registrationBefore) { throw 'Installation changed PATH.' }
    $mcpFailure = $null
    try {
        # The installed MCP transport uses explicit stdin encoding in modern
        # .NET; keep Windows PowerShell for the independent UI Automation.
        $pwsh = Join-Path $env:ProgramFiles 'PowerShell/7/pwsh.exe'
        $mcpSmoke = Join-Path $PSScriptRoot 'verify-installed-native-mcp-windows.ps1'
        & $pwsh -NoLogo -NoProfile -NonInteractive -File $mcpSmoke -Exe $exactMcp -Config $config `
            -Directory $mcpCwd -GrantedFile $grantedFile -DecoyFile $decoyFile -WorkspaceAlias $workspaceAlias
        if ($LASTEXITCODE -ne 0) { throw "Installed MCP pipe check exited $LASTEXITCODE." }
    } catch {
        # A failed sidecar assertion must not hide the independent installed UI result.
        $mcpFailure = $_
        Write-Warning "Installed MCP verification failed: $($_.Exception.Message)"
    }

    $launch = [Diagnostics.ProcessStartInfo]::new($exactExe)
    $launch.WorkingDirectory = $homeDir
    $launch.UseShellExecute = $false
    foreach ($envKey in @($launch.EnvironmentVariables.Keys)) {
        if ($envKey -match '^(REL_AI_|WEBVIEW2_|NODE_)') { $launch.EnvironmentVariables.Remove([string]$envKey) }
    }
    $launch.EnvironmentVariables['REL_AI_MCP_CONFIG'] = $config
    $launch.EnvironmentVariables['REL_AI_MCP_STATE_DIR'] = $state
    if (Test-Path -LiteralPath $webview) {
        throw 'Installed package created a WebView profile before the app was launched.'
    }
    # The WebView2 environment override accepts channel ordinals, not API
    # bitmask values: 0 = Stable Evergreen, 1 = Beta, 2 = Dev, 3 = Canary.
    $launch.EnvironmentVariables['WEBVIEW2_RELEASE_CHANNELS'] = '0'
    # Microsoft supports enabling accessibility directly when there is no
    # screen reader in the hosted session. This is a test-process-only flag.
    $launch.EnvironmentVariables['WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS'] = '--force-renderer-accessibility'
    $process = [Diagnostics.Process]::Start($launch)
    try {
        $labels = @('Projects', 'Configuration is healthy.', '1 configured project', $workspaceAlias)
        $deadline = [Diagnostics.Stopwatch]::StartNew()
        $ready = $false
        $observedWindow = $false
        $verifiedHandle = [IntPtr]::Zero
        $missing = $labels
        while (-not $ready -and $deadline.Elapsed.TotalSeconds -lt 45) {
            $process.Refresh()
            if ($process.HasExited) { throw "Installed desktop exited before render: $($process.ExitCode)." }
            $observedHandle = $process.MainWindowHandle
            if ($observedHandle -ne [IntPtr]::Zero) {
                try {
                    $window = [System.Windows.Automation.AutomationElement]::FromHandle($observedHandle)
                    if ($window -and $window.Current.ProcessId -eq $process.Id) {
                        $observedWindow = $true
                        $missing = @($labels | Where-Object { -not (Test-VisibleName $window $_) })
                        $ready = $missing.Count -eq 0
                        if ($ready) { $verifiedHandle = $observedHandle }
                    }
                } catch [System.Windows.Automation.ElementNotAvailableException] { }
            }
            if (-not $ready) { Start-Sleep -Milliseconds 250 }
        }
        $profile = Get-Item -LiteralPath $webview -Force -ErrorAction SilentlyContinue
        $browserData = Join-Path $webview 'EBWebView'
        $browserProfile = Get-Item -LiteralPath $browserData -Force -ErrorAction SilentlyContinue
        if (-not $profile -or -not $profile.PSIsContainer -or
            ($profile.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
            -not $browserProfile -or -not $browserProfile.PSIsContainer -or
            ($browserProfile.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
            @(Get-ChildItem -LiteralPath $browserData -Force).Count -eq 0) {
            throw "The installed WebView2 did not populate the clean runner's default app profile (owned window observed: $observedWindow; missing labels: $($missing -join ', '))."
        }
        Write-Host 'RELAI_WINDOWS_FRESH_DEFAULT_WEBVIEW_PROFILE_VERIFIED'
        if (-not $ready) {
            throw "The installed WebView2 profile exists, but UI Automation did not see the expected labels (owned window observed: $observedWindow; missing: $($missing -join ', '))."
        }
        Write-Host 'RELAI_WINDOWS_INSTALLED_UI_LABELS_VERIFIED=healthy projects=1'
        Assert-InstalledDuplicateActivation $process $verifiedHandle $launch $homeDir $labels
        if (-not $process.CloseMainWindow() -or -not $process.WaitForExit(15000) -or $process.ExitCode -ne 0) {
            throw 'Installed app did not close normally through its Windows window.'
        }
        if ((Get-Sha $config) -ne $configHash) { throw 'Installed app changed a read-only fixture.' }
        Write-Host 'RELAI_WINDOWS_INSTALLED_NATIVE_UI=healthy projects=1 exit=0'
    } finally {
        if (-not $process.HasExited) { $process.Kill(); $process.WaitForExit() }
        $process.Dispose()
    }
    Assert-UninstallerRefusesJunction $install $homeDir
    if ($null -ne $mcpFailure) { throw $mcpFailure }
} catch {
    # Still prove normal cleanup; any prior installed check stays a CI failure.
    $verificationFailure = $_
    Write-Warning "Installed candidate verification failed: $($_.Exception.Message)"
} finally {
    Invoke-InstallerProcess (Join-Path $install 'Uninstall.exe')
}
$deadline = [Diagnostics.Stopwatch]::StartNew()
while ((Test-Path -LiteralPath $install) -and $deadline.Elapsed.TotalSeconds -lt 15) { Start-Sleep -Milliseconds 200 }
foreach ($removed in @($install, $link, $key)) {
    if (Test-Path -LiteralPath $removed) { throw 'Candidate uninstaller left package-owned files or registration.' }
}
if ((Get-Sha $config) -ne $configHash) { throw 'Candidate uninstaller changed the synthetic configuration.' }
if ((Get-RegistrationState) -cne $registrationBefore) { throw 'Uninstallation changed PATH.' }
Write-Host 'RELAI_WINDOWS_CANDIDATE_UNINSTALL_VERIFIED'
if ($null -ne $verificationFailure) { throw $verificationFailure }
