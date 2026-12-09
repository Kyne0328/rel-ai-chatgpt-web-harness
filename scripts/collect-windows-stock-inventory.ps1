[CmdletBinding()]
param()
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

# Inventory the exact last verified stock installer on its own clean runner.
# This job never upgrades a real installation or runs the stock uninstaller.
$repository = 'Kyne0328/rel-ai-chatgpt-web-harness'
if ($env:OS -cne 'Windows_NT' -or $env:GITHUB_ACTIONS -cne 'true' -or
    $env:RUNNER_ENVIRONMENT -cne 'github-hosted' -or $env:GITHUB_REPOSITORY -cne $repository -or
    $env:GITHUB_REF -cne 'refs/heads/rust-port' -or $env:GITHUB_SERVER_URL -cne 'https://github.com') {
    throw 'Stock inventory collection is restricted to first-party hosted Windows rust-port CI.'
}

$version = '1.2.0'
$tagCommit = '9166987bd5b134e7218217d8f5df1a598e914ef5'
$asset = 'Rel.AI-MCP-Setup-1.2.0.exe'
$bytes = 185649487
$sha = '2ff733521341a194cfcf406eada1c65f25755f13f534fa5514886198bd80e157'
$url = "https://github.com/$repository/releases/download/$version/$asset"
$id = 'ec2789f2-8b77-5e50-ae3c-6c12a7aa6ecb'
$compatSubKey = "Software\$id"
$uninstallSubKey = "Software\Microsoft\Windows\CurrentVersion\Uninstall\$id"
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

Assert-OrdinaryDirectory $env:RUNNER_TEMP
Assert-OrdinaryDirectory $env:LOCALAPPDATA
$programs = Split-Path -Parent $installRoot
if (Test-Path -LiteralPath $programs) { Assert-OrdinaryDirectory $programs }
if (Test-Path -LiteralPath $installRoot) { throw 'Default stock installation path is not clean.' }
foreach ($hive in @([Microsoft.Win32.RegistryHive]::LocalMachine, [Microsoft.Win32.RegistryHive]::CurrentUser)) {
    foreach ($view in @([Microsoft.Win32.RegistryView]::Registry32, [Microsoft.Win32.RegistryView]::Registry64)) {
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
$work = Join-Path $env:RUNNER_TEMP 'relai-stock-windows-inventory'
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
$registration = Get-ItemProperty -LiteralPath "HKCU:\$uninstallSubKey"
$compat = Get-ItemProperty -LiteralPath "HKCU:\$compatSubKey"
# Stock electron-builder records the location in the compatibility key,
# not the uninstall key. Its default DisplayName carries the version suffix.
$expectedDisplayName = "Rel.AI MCP $version"
$expectedUninstaller = Join-Path $installRoot 'Uninstall Rel.AI MCP.exe'
$expectedUninstall = '"' + $expectedUninstaller + '" /currentuser'
if ($registration.DisplayName -cne $expectedDisplayName) { throw 'Stock DisplayName does not match its versioned name.' }
if ($registration.DisplayVersion -cne $version) { throw 'Stock DisplayVersion does not match the pinned version.' }
if ($compat.InstallLocation.TrimEnd([char]92) -ine $installRoot) { throw 'Stock compatibility InstallLocation is not the default per-user root.' }
if ($compat.ShortcutName -cne 'Rel.AI MCP') { throw 'Stock shortcut identity does not match.' }
if ($registration.UninstallString -ine $expectedUninstall) { throw 'Stock uninstall metadata does not match the original per-user identity.' }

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
    schemaVersion = 1
    source = [ordered]@{releaseTag = $version; tagCommit = $tagCommit; asset = $asset; sha256 = $sha; byteLength = $bytes}
    producerCommit = $env:GITHUB_SHA
    installId = $id
    installRoot = '%LOCALAPPDATA%/Programs/Rel.AI MCP'
    stockRegistration = [ordered]@{displayName = $expectedDisplayName; displayVersion = $version; shortcutName = 'Rel.AI MCP'; uninstallMode = 'currentuser'}
    directories = @($directories | Sort-Object)
    files = @($files | Sort-Object path)
}
$output = Join-Path $work 'windows-stock-1.2.0-inventory.json'
[IO.File]::WriteAllText($output, (($inventory | ConvertTo-Json -Depth 6) + "`n"), [Text.UTF8Encoding]::new($false))
[IO.File]::WriteAllText("$output.sha256", ((Get-Sha $output) + "`n"), [Text.UTF8Encoding]::new($false))
Write-Host "RELAI_WINDOWS_STOCK_INVENTORY=version=$version files=$($files.Count) directories=$($directories.Count) profile=untouched-by-verifier"
