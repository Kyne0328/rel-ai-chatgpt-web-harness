param(
    [Parameter(Mandatory = $true)][ValidateSet('Package', 'InstalledSmoke')][string] $Mode,
    [Parameter(Mandatory = $true)][string] $Binary,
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
    'LICENSE' = (Join-Path $root 'LICENSE')
    'NOTICE' = (Join-Path $root 'NOTICE')
    'geist-LICENSE.txt' = (Join-Path $assets 'geist-LICENSE.txt')
    'geist-mono-LICENSE.txt' = (Join-Path $assets 'geist-mono-LICENSE.txt')
}
$installer = Join-Path $Work 'Rel.AI-MCP-Native-Cutover-Setup-x64.exe'

function Get-Sha([string] $Path) {
    (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant()
}

function Assert-CleanX64Binary {
    $reader = [IO.BinaryReader]::new([IO.File]::OpenRead($Binary))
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
    $text = [Text.Encoding]::ASCII.GetString([IO.File]::ReadAllBytes($Binary))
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

function Invoke-InstallerProcess([string] $File) {
    $options = [Diagnostics.ProcessStartInfo]::new($File, '/S')
    $options.UseShellExecute = $false
    $proc = [Diagnostics.Process]::Start($options)
    try {
        if (-not $proc.WaitForExit(45000)) { throw 'Installer process timed out.' }
        if ($proc.ExitCode -ne 0) { throw "Installer or uninstaller exited $($proc.ExitCode)." }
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

Assert-CleanX64Binary
$appConfig = Get-Content -LiteralPath (Join-Path $root 'crates/relai-desktop/tauri.conf.json') -Raw | ConvertFrom-Json
$version = $appConfig.version
if ($appConfig.identifier -ne 'com.relai.mcp') { throw 'Unexpected native app identifier.' }
if ($version -notmatch '^[0-9]+\.[0-9]+\.[0-9]+$') { throw 'Unexpected native app package version.' }

if ($Mode -eq 'Package') {
    if (Test-Path -LiteralPath $Work) { throw 'Use a fresh output directory.' }
    $payload = Join-Path $Work 'payload'
    [IO.Directory]::CreateDirectory($payload) | Out-Null
    foreach ($entry in $paths.GetEnumerator()) {
        Copy-Item -LiteralPath $entry.Value -Destination (Join-Path $payload $entry.Key)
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
        ForEach-Object { ($_ -replace '^Path = ', '') -replace '^\$INSTDIR[\\/]', '' })
    # Extractors may or may not list the NSIS-generated uninstaller. It is
    # independently required and exercised from the actual installed payload.
    $archivePaths = @($archivePaths | Where-Object { $_ -ne 'Uninstall.exe' })
    if (Compare-Object ($paths.Keys | Sort-Object) ($archivePaths | Sort-Object)) {
        throw "Unexpected archive payload: $($archivePaths -join ', ')."
    }
    $exploded = Join-Path $Work 'archive-inspection'
    & $zip 'x' '-y' "-o$exploded" '--' $installer | Out-Null
    if ($LASTEXITCODE -ne 0) { throw 'Could not extract the NSIS payload for byte verification.' }
    foreach ($entry in $paths.GetEnumerator()) {
        $found = @(Get-ChildItem -LiteralPath $exploded -Recurse -File | Where-Object { $_.Name -eq $entry.Key })
        if ($found.Count -ne 1 -or (Get-Sha $found[0].FullName) -ne (Get-Sha $entry.Value)) {
            throw "Installer archive bytes did not match: $($entry.Key)."
        }
    }
    [IO.File]::WriteAllLines((Join-Path $Work 'sha256.txt'), @((Get-Sha $Binary), (Get-Sha $installer)))
    Write-Host "RELAI_WINDOWS_INSTALLER_ARCHIVE_VERIFIED=$((Get-Sha $installer))"
    return
}

if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or
    $env:RUNNER_OS -ne 'Windows') {
    throw 'Installed UI testing requires the disposable interactive hosted Windows runner.'
}
$recorded = @(Get-Content -LiteralPath (Join-Path $Work 'sha256.txt'))
if ($recorded.Count -ne 2 -or $recorded[0] -ne (Get-Sha $Binary) -or $recorded[1] -ne (Get-Sha $installer)) {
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
foreach ($existing in @($install, $link, $key, $webview,
    (Join-Path ([Environment]::GetFolderPath('ApplicationData')) 'com.relai.mcp'),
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
    $fixture = @{ version = 7; workspaces = @{ installed = @{ path = $project } } } | ConvertTo-Json -Depth 5 -Compress
    [IO.File]::WriteAllText($config, $fixture, [Text.UTF8Encoding]::new($false))
    foreach ($file in @($state, $config)) {
        $acl = Get-Acl -LiteralPath $file
        $acl.SetOwner($owner)
        Set-Acl -LiteralPath $file -AclObject $acl
    }
} finally { $identity.Dispose() }
$configHash = Get-Sha $config

Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
Invoke-InstallerProcess $installer
try {
    $installedNames = @(Get-ChildItem -LiteralPath $install -Force | ForEach-Object {
        if ($_.PSIsContainer -or ($_.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            throw 'Unexpected directory or reparse point in installed package.'
        }
        $_.Name
    })
    if (Compare-Object ($installedNames | Sort-Object) ((@($paths.Keys) + 'Uninstall.exe') | Sort-Object)) {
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
        $labels = @('Projects', 'Configuration is healthy.', '1 configured project')
        $deadline = [Diagnostics.Stopwatch]::StartNew()
        $ready = $false
        $observedWindow = $false
        $missing = $labels
        while (-not $ready -and $deadline.Elapsed.TotalSeconds -lt 45) {
            $process.Refresh()
            if ($process.HasExited) { throw "Installed desktop exited before render: $($process.ExitCode)." }
            if ($process.MainWindowHandle -ne [IntPtr]::Zero) {
                try {
                    $window = [System.Windows.Automation.AutomationElement]::FromHandle($process.MainWindowHandle)
                    if ($window -and $window.Current.ProcessId -eq $process.Id) {
                        $observedWindow = $true
                        $missing = @($labels | Where-Object { -not (Test-VisibleName $window $_) })
                        $ready = $missing.Count -eq 0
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
        if (-not $process.CloseMainWindow() -or -not $process.WaitForExit(15000) -or $process.ExitCode -ne 0) {
            throw 'Installed app did not close normally through its Windows window.'
        }
        if ((Get-Sha $config) -ne $configHash) { throw 'Installed app changed a read-only fixture.' }
        Write-Host 'RELAI_WINDOWS_INSTALLED_NATIVE_UI=healthy projects=1 exit=0'
    } finally {
        if (-not $process.HasExited) { $process.Kill(); $process.WaitForExit() }
        $process.Dispose()
    }
} finally {
    Invoke-InstallerProcess (Join-Path $install 'Uninstall.exe')
}
$deadline = [Diagnostics.Stopwatch]::StartNew()
while ((Test-Path -LiteralPath $install) -and $deadline.Elapsed.TotalSeconds -lt 15) { Start-Sleep -Milliseconds 200 }
foreach ($removed in @($install, $link, $key)) {
    if (Test-Path -LiteralPath $removed) { throw 'Candidate uninstaller left package-owned files or registration.' }
}
if ((Get-Sha $config) -ne $configHash) { throw 'Candidate uninstaller changed the synthetic configuration.' }
Write-Host 'RELAI_WINDOWS_CANDIDATE_UNINSTALL_VERIFIED'
