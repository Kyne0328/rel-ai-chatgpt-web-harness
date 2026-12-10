[CmdletBinding()]
param([ValidateSet('1.2.0', '1.3.0')][string] $ReleaseTag = '1.2.0')
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

# Inventory one exact published stock installer on its own clean runner.
# This job never upgrades a real installation or runs the stock uninstaller.
$repository = 'Kyne0328/rel-ai-chatgpt-web-harness'
if ($env:OS -cne 'Windows_NT' -or $env:GITHUB_ACTIONS -cne 'true' -or
    $env:RUNNER_ENVIRONMENT -cne 'github-hosted' -or $env:GITHUB_REPOSITORY -cne $repository -or
    $env:GITHUB_REF -cne 'refs/heads/rust-port' -or $env:GITHUB_SERVER_URL -cne 'https://github.com') {
    throw 'Stock inventory collection is restricted to first-party hosted Windows rust-port CI.'
}

$version = $ReleaseTag
$observeCurrent = $version -ceq '1.3.0'
if ($observeCurrent) {
    $caller = "$repository/.github/workflows/rust-native-windows-stock-inventory.yml@refs/heads/rust-port"
    if ($env:GITHUB_WORKFLOW_REF -cne $caller -or $env:GITHUB_EVENT_NAME -cnotin @('push', 'workflow_dispatch') -or
        $env:GITHUB_SHA -cnotmatch '^[0-9a-f]{40}$' -or $env:GITHUB_RUN_ID -cnotmatch '^[0-9]+$') {
        throw 'Current stock observation requires the exact first-party inventory workflow and run.'
    }
    $manifest = Join-Path (Split-Path $PSScriptRoot -Parent) 'vendor/windows-stock/electron-1.3.0-source.json'
    $receipt = Get-Content -LiteralPath $manifest -Raw | ConvertFrom-Json
    if ($receipt.schemaVersion -ne 1 -or $receipt.repository -cne $repository -or
        $receipt.releaseTag -cne $version -or $receipt.asset -cne "Rel.AI-MCP-Setup-$version.exe" -or
        $receipt.tagCommit -cnotmatch '^[0-9a-f]{40}$' -or $receipt.sha256 -cnotmatch '^[0-9a-f]{64}$' -or
        $receipt.assetId -le 0 -or $receipt.byteLength -le 0) {
        throw 'Invalid current stock source pin.'
    }
    $tagCommit = $receipt.tagCommit
    $asset = $receipt.asset
    $bytes = $receipt.byteLength
    $sha = $receipt.sha256
} else {
    $tagCommit = '9166987bd5b134e7218217d8f5df1a598e914ef5'
    $asset = 'Rel.AI-MCP-Setup-1.2.0.exe'
    $bytes = 185649487
    $sha = '2ff733521341a194cfcf406eada1c65f25755f13f534fa5514886198bd80e157'
}
$url = "https://github.com/$repository/releases/download/$version/$asset"
$id = 'ec2789f2-8b77-5e50-ae3c-6c12a7aa6ecb'
$compatSubKey = "Software\$id"
$uninstallBase = 'Software\Microsoft\Windows\CurrentVersion\Uninstall'
$uninstallSubKey = "$uninstallBase\$id"
$installRoot = Join-Path $env:LOCALAPPDATA 'Programs\Rel.AI MCP'

function Get-Sha([string] $Path) {
    (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant()
}
function Assert-OrdinaryDirectory([string] $Path) {
    $item = Get-Item -LiteralPath $Path -Force
    if (-not $item.PSIsContainer -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw 'The stock inventory path is not an ordinary directory.'
    }
}
function Assert-NoRunningElectron {
    if (@(Get-CimInstance Win32_Process -Filter "Name = 'Rel.AI MCP.exe'").Count -ne 0) {
        throw 'The inventory runner has a running stock app.'
    }
}

# Only on the disposable current-stock runner: find our product entries
# without assuming the historical 1.2.0 GUID or publishing unrelated values.
function Find-RelaiRegistration([Microsoft.Win32.RegistryHive] $Hive, [Microsoft.Win32.RegistryView] $View) {
    $base = [Microsoft.Win32.RegistryKey]::OpenBaseKey($Hive, $View)
    try {
        $list = $base.OpenSubKey($uninstallBase)
        if ($null -eq $list) { return }
        try {
            foreach ($name in $list.GetSubKeyNames()) {
                $key = $list.OpenSubKey($name)
                if ($null -eq $key) { continue }
                try {
                    $display = $key.GetValue('DisplayName', $null, [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
                    if ($display -is [string] -and $display -cmatch '^Rel[.]AI MCP(?: |$)') { $name }
                } finally { $key.Dispose() }
            }
        } finally { $list.Dispose() }
    } finally { $base.Dispose() }
}

# Collect only a canonical relative location and the observed trailing slash
# count. Never put the runner's home path or arbitrary command text in JSON.
function Measure-StockLocation($Value) {
    if ($Value -isnot [string] -or $Value.TrimEnd([char]92) -ine $installRoot) {
        throw 'Current stock registration points away from its default root.'
    }
    [ordered]@{path = '%LOCALAPPDATA%/Programs/Rel.AI MCP'; trailingBackslashes = $Value.Length - $Value.TrimEnd([char]92).Length}
}

function Measure-StockUninstallCommand($Value) {
    $prefix = '"' + (Join-Path $installRoot 'Uninstall Rel.AI MCP.exe') + '"'
    if ($Value -isnot [string] -or -not $Value.StartsWith($prefix, [StringComparison]::OrdinalIgnoreCase)) {
        throw 'Current stock uninstall metadata does not point at the installed package.'
    }
    $suffix = $Value.Substring($prefix.Length)
    if ($suffix -cnotmatch '^(?: +[-/][A-Za-z]+)*$') { throw 'Current stock uninstall metadata has unexpected arguments.' }
    [ordered]@{executable = '%LOCALAPPDATA%/Programs/Rel.AI MCP/Uninstall Rel.AI MCP.exe'; quoted = $true; argumentSuffix = $suffix}
}

Assert-OrdinaryDirectory $env:RUNNER_TEMP
Assert-OrdinaryDirectory $env:LOCALAPPDATA
$programs = Split-Path -Parent $installRoot
if (Test-Path -LiteralPath $programs) { Assert-OrdinaryDirectory $programs }
if (Test-Path -LiteralPath $installRoot) { throw 'Default stock installation path is not clean.' }
if ($observeCurrent) {
    $profilePaths = @(
        (Join-Path ([Environment]::GetFolderPath('ApplicationData')) 'Rel.AI MCP'),
        (Join-Path ([Environment]::GetFolderPath('ApplicationData')) 'com.relai.mcp'),
        (Join-Path ([Environment]::GetFolderPath('UserProfile')) '.rel-ai-mcp')
    )
    foreach ($path in $profilePaths + @(
        (Join-Path ([Environment]::GetFolderPath('DesktopDirectory')) 'Rel.AI MCP.lnk'),
        (Join-Path ([Environment]::GetFolderPath('Programs')) 'Rel.AI MCP.lnk')
    )) {
        if (Test-Path -LiteralPath $path) { throw 'Current stock inventory needs a clean profile and shortcuts.' }
    }
}
foreach ($hive in @([Microsoft.Win32.RegistryHive]::LocalMachine, [Microsoft.Win32.RegistryHive]::CurrentUser)) {
    foreach ($view in @([Microsoft.Win32.RegistryView]::Registry32, [Microsoft.Win32.RegistryView]::Registry64)) {
        if ($observeCurrent -and @(Find-RelaiRegistration $hive $view).Count -ne 0) {
            throw 'A Rel.AI product is already registered on the current stock inventory runner.'
        }
        $root = [Microsoft.Win32.RegistryKey]::OpenBaseKey($hive, $view)
        try {
            foreach ($path in @($compatSubKey, $uninstallSubKey)) {
                $found = $root.OpenSubKey($path)
                if ($null -ne $found) {
                    $found.Dispose()
                    throw 'Stock installer registration already exists.'
                }
            }
        } finally { $root.Dispose() }
    }
}
Assert-NoRunningElectron

$ref = @(git ls-remote --refs "https://github.com/$repository.git" "refs/tags/$version")
if ($LASTEXITCODE -ne 0 -or $ref.Count -ne 1 -or
    $ref[0] -cne ("$tagCommit" + "`trefs/tags/$version")) {
    throw 'The stock tag must resolve to its pinned source commit.'
}
$work = Join-Path $env:RUNNER_TEMP $(if ($observeCurrent) { 'relai-stock-windows-inventory-1.3.0' } else { 'relai-stock-windows-inventory' })
if (Test-Path -LiteralPath $work) { throw 'Stock inventory work directory is not clean.' }
[void][IO.Directory]::CreateDirectory($work)
$installer = Join-Path $work $asset
Invoke-WebRequest -Uri $url -OutFile $installer
if ((Get-Item -LiteralPath $installer).Length -ne $bytes -or (Get-Sha $installer) -cne $sha) {
    throw 'The pinned stock installer failed size or SHA-256 verification.'
}

# The historical assisted installer uses /S without --force-run. Never launch
# the installed executable or invoke an old uninstaller in this inventory job.
$proc = Start-Process -FilePath $installer -ArgumentList @('/S', '/currentuser') -PassThru
try {
    if (-not $proc.WaitForExit(180000)) { throw 'The pinned stock installer timed out.' }
    if ($proc.ExitCode -ne 0) { throw "The pinned stock installer exited $($proc.ExitCode)." }
} finally {
    if (-not $proc.HasExited) { $proc.Kill($true); [void]$proc.WaitForExit(5000) }
    $proc.Dispose()
}
Assert-NoRunningElectron
Assert-OrdinaryDirectory $programs
Assert-OrdinaryDirectory $installRoot
if ($observeCurrent) {
    $userHive = [Microsoft.Win32.RegistryHive]::CurrentUser
    $machineHive = [Microsoft.Win32.RegistryHive]::LocalMachine
    $view64 = [Microsoft.Win32.RegistryView]::Registry64
    $view32 = [Microsoft.Win32.RegistryView]::Registry32
    $user64 = @(Find-RelaiRegistration $userHive $view64)
    $user32 = @(Find-RelaiRegistration $userHive $view32)
    if (@(Find-RelaiRegistration $machineHive $view64).Count -ne 0 -or
        @(Find-RelaiRegistration $machineHive $view32).Count -ne 0 -or $user64.Count -ne 1 -or
        $user32.Count -gt 1 -or ($user32.Count -eq 1 -and $user32[0] -ine $user64[0])) {
        throw 'Current stock must have one per-user installation and no competing registration.'
    }
    $id = $user64[0]
    if ($id -cnotmatch '^[a-fA-F0-9]{8}(?:-[a-fA-F0-9]{4}){3}-[a-fA-F0-9]{12}$') {
        throw 'Current stock has an unexpected registration key.'
    }
    $compatSubKey = "Software\$id"
    $uninstallSubKey = "$uninstallBase\$id"
}
$registration = Get-ItemProperty -LiteralPath "HKCU:\$uninstallSubKey"
$compat = Get-ItemProperty -LiteralPath "HKCU:\$compatSubKey"
if ($observeCurrent) {
    if ($registration.DisplayVersion -cne $version -or
        $registration.DisplayName -cnotin @('Rel.AI MCP', "Rel.AI MCP $version") -or $compat.ShortcutName -cne 'Rel.AI MCP') {
        throw 'Current stock registration does not describe the pinned product and version.'
    }
    $stockRegistration = [ordered]@{
        displayName = $registration.DisplayName
        displayVersion = $registration.DisplayVersion
        shortcutName = $compat.ShortcutName
        compatInstallLocation = Measure-StockLocation $compat.InstallLocation
        uninstallInstallLocation = if ($registration.PSObject.Properties['InstallLocation']) {
            Measure-StockLocation $registration.InstallLocation
        } else { $null }
        uninstallCommand = Measure-StockUninstallCommand $registration.UninstallString
        quietUninstallCommand = if ($registration.PSObject.Properties['QuietUninstallString']) {
            Measure-StockUninstallCommand $registration.QuietUninstallString
        } else { $null }
        registryViews = @(if ($user32.Count -eq 1) { 'Registry32' }; 'Registry64')
    }
    foreach ($path in $profilePaths) {
        if (Test-Path -LiteralPath $path) { throw 'The silent stock setup changed a clean runner profile.' }
    }
} else {
    # Preserve the audited historical 1.2.0 contract exactly.
    $expectedDisplayName = "Rel.AI MCP $version"
    $expectedUninstaller = Join-Path $installRoot 'Uninstall Rel.AI MCP.exe'
    $expectedUninstall = '"' + $expectedUninstaller + '" /currentuser'
    if ($registration.DisplayName -cne $expectedDisplayName) { throw 'Stock DisplayName does not match its versioned name.' }
    if ($registration.DisplayVersion -cne $version) { throw 'Stock DisplayVersion does not match the pinned version.' }
    if ($compat.InstallLocation.TrimEnd([char]92) -ine $installRoot) { throw 'Stock compatibility InstallLocation is not the default per-user root.' }
    if ($compat.ShortcutName -cne 'Rel.AI MCP') { throw 'Stock shortcut identity does not match.' }
    if ($registration.UninstallString -ine $expectedUninstall) { throw 'Stock uninstall metadata does not match the original per-user identity.' }
    $stockRegistration = [ordered]@{displayName = $expectedDisplayName; displayVersion = $version; shortcutName = 'Rel.AI MCP'; uninstallMode = 'currentuser'}
}

$files = [Collections.Generic.List[object]]::new()
$directories = [Collections.Generic.List[string]]::new()
$pending = [Collections.Generic.Stack[string]]::new()
$pending.Push($installRoot)
while ($pending.Count -gt 0) {
    $directory = $pending.Pop()
    Assert-OrdinaryDirectory $directory
    foreach ($item in (Get-ChildItem -LiteralPath $directory -Force)) {
        if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) {
            throw 'The stock install contains a reparse member; inventory refused.'
        }
        $relative = $item.FullName.Substring($installRoot.Length + 1).Replace('\', '/')
        if ($item.PSIsContainer) {
            $directories.Add($relative)
            $pending.Push($item.FullName)
        } else {
            $files.Add([pscustomobject][ordered]@{path = $relative; size = [int64]$item.Length; sha256 = Get-Sha $item.FullName})
        }
    }
}
$names = @($files | ForEach-Object path)
foreach ($required in @('Rel.AI MCP.exe', 'Uninstall Rel.AI MCP.exe', 'resources/app.asar', 'chrome_100_percent.pak')) {
    if ($required -cnotin $names) { throw "Pinned stock Electron member not found: $required" }
}
$inventory = [ordered]@{
    schemaVersion = if ($observeCurrent) { 2 } else { 1 }
    source = [ordered]@{releaseTag = $version; tagCommit = $tagCommit; asset = $asset; sha256 = $sha; byteLength = $bytes}
    producerCommit = $env:GITHUB_SHA
    installId = $id
    installRoot = '%LOCALAPPDATA%/Programs/Rel.AI MCP'
    stockRegistration = $stockRegistration
    directories = @($directories | Sort-Object)
    files = @($files | Sort-Object path)
}
if ($observeCurrent) {
    $inventory.source['assetId'] = $receipt.assetId
    $inventory['producerRunId'] = $env:GITHUB_RUN_ID
    $inventory['evidencePurpose'] = 'observation-only-not-admitted-for-migration'
}
$output = Join-Path $work "windows-stock-$version-inventory.json"
[IO.File]::WriteAllText($output, (($inventory | ConvertTo-Json -Depth 6) + "`n"), [Text.UTF8Encoding]::new($false))
[IO.File]::WriteAllText("$output.sha256", ((Get-Sha $output) + "`n"), [Text.UTF8Encoding]::new($false))
Write-Host "RELAI_WINDOWS_STOCK_INVENTORY=version=$version files=$($files.Count) directories=$($directories.Count) profile=untouched-by-verifier"
