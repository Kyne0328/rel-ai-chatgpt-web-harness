param(
    [Parameter(Mandatory = $true)][ValidateSet('Package', 'InstalledSmoke', 'InstalledUpgrade')][string] $Mode,
    [Parameter(Mandatory = $true)][string] $Binary,
    [Parameter(Mandatory = $true)][string] $McpBinary,
    [Parameter(Mandatory = $true)][string] $Work,
    [switch] $ReleaseInput,
    [string] $VerifiedResourceStage,
    [string] $MigrationHelper,
    [string] $MigrationInventory,
    [string] $CurrentStockInventory,
    [string] $NativePredecessorDirectory,
    [ValidateSet('1.2.0', '1.3.0')][string] $StockReleaseTag = '1.2.0',
    [switch] $VerifyStagedMcpDiscovery
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$upgrade = $Mode -eq 'InstalledUpgrade'
$releaseFresh = $ReleaseInput -and $Mode -eq 'InstalledSmoke'
$currentLifecycle = $releaseFresh -or ($StockReleaseTag -ceq '1.3.0')
$nativePredecessor = [bool]$NativePredecessorDirectory
$updaterReopen = $upgrade -and ($StockReleaseTag -ceq '1.3.0' -or $nativePredecessor)
# The stock 1.3.0 leg must exercise the installer-reopened app. Keep the
# historical and native-predecessor installer-only controls out of input tests.
$stockReopenEffects = $updaterReopen -and $ReleaseInput -and -not $nativePredecessor -and $StockReleaseTag -ceq '1.3.0'
$exerciseEffects = $Mode -eq 'InstalledSmoke' -or $stockReopenEffects
$effectsVerified = $false
$migration = [bool]($MigrationHelper -and $MigrationInventory)
if ($VerifyStagedMcpDiscovery -and (-not $upgrade -or -not $ReleaseInput -or
    $StockReleaseTag -cne '1.3.0' -or $nativePredecessor)) {
    throw 'Staged MCP discovery is only for the closed stock 1.3.0 upgrade fixture.'
}
if ($nativePredecessor -and (-not $ReleaseInput -or $Mode -notin @('Package', 'InstalledUpgrade') -or
    ($Mode -eq 'Package' -and -not $migration) -or $CurrentStockInventory -or $StockReleaseTag -cne '1.2.0')) {
    throw 'The exact native predecessor is only for its same-run release-input fixture.'
}
if (($upgrade -and -not $ReleaseInput) -or
    (($MigrationHelper -or $MigrationInventory) -and (-not $migration -or -not $ReleaseInput -or $Mode -ne 'Package'))) {
    throw 'Only the stock-identity Windows package may carry a migration helper and inventory.'
}
if (($CurrentStockInventory -and (-not $ReleaseInput -or -not $migration -or $Mode -ne 'Package')) -or
    ($StockReleaseTag -cne '1.2.0' -and -not $upgrade)) {
    throw 'Current stock evidence is limited to the package archive and installed migration proof.'
}
if ($VerifiedResourceStage -and (-not $ReleaseInput -or $Mode -ne 'Package')) {
    throw "Only release-input packaging may reuse the same job's verified resource stage."
}
$name = if ($ReleaseInput) { 'Rel.AI MCP' } else { 'Rel.AI MCP Native Cutover' }
$mainExecutable = if ($ReleaseInput) { 'Rel.AI MCP.exe' } else { 'relai-desktop.exe' }
$uninstallExecutable = if ($ReleaseInput) { 'Uninstall Rel.AI MCP.exe' } else { 'Uninstall.exe' }
$root = Split-Path $PSScriptRoot -Parent
$stockId = 'ec2789f2-8b77-5e50-ae3c-6c12a7aa6ecb'
$compatKey = "HKCU:\Software\$stockId"
$key = if ($ReleaseInput) {
    "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\$stockId"
} else { 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\RelAIMcpNativeCutover' }
$assets = Join-Path $root 'public/assets'
$paths = @{
    $mainExecutable = $Binary
    'mcp\relai-mcp.exe' = $McpBinary
    'LICENSE' = (Join-Path $root 'LICENSE')
    'NOTICE' = (Join-Path $root 'NOTICE')
    'geist-LICENSE.txt' = (Join-Path $assets 'geist-LICENSE.txt')
    'geist-mono-LICENSE.txt' = (Join-Path $assets 'geist-mono-LICENSE.txt')
}
$installer = Join-Path $Work 'Rel.AI-MCP-Native-Cutover-Setup-x64.exe'
$resourceStage = Join-Path $Work 'resource-stage'
$servicePort = 3333

function Get-Sha([string] $Path) {
    (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant()
}

function Get-VerifiedNativeInventorySha([string] $Directory) {
    $proof = Get-Item -LiteralPath (Join-Path $Directory 'migration-native-inventory-verified') -Force -ErrorAction Stop
    if ($proof.PSIsContainer -or ($proof.Attributes -band [IO.FileAttributes]::ReparsePoint) -or $proof.Length -ne 64) {
        throw 'The archived native inventory proof must be an exact digest file.'
    }
    $expected = [IO.File]::ReadAllText($proof.FullName)
    $inventory = Get-Item -LiteralPath (Join-Path $Directory 'native-migration-inventory.json') -Force -ErrorAction Stop
    if ($expected -cnotmatch '^[0-9a-f]{64}$' -or $inventory.PSIsContainer -or
        ($inventory.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
        $inventory.Length -le 0 -or $inventory.Length -gt 8MB -or (Get-Sha $inventory.FullName) -cne $expected) {
        throw 'The native inventory changed after installer archive verification.'
    }
    return $expected
}

function Assert-GuardedInstallerEntriesAbsent(
    [Collections.IDictionary] $Entries,
    [ValidateSet('install-preflight', 'fresh-receipt')][string] $Phase
) {
    foreach ($entry in $Entries.GetEnumerator()) {
        try {
            # The literal Get-Item fallback also detects a dangling reparse entry.
            $present = (Test-Path -LiteralPath $entry.Value -ErrorAction Stop) -or
                $null -ne (Get-Item -LiteralPath $entry.Value -Force -ErrorAction Stop)
        } catch [Management.Automation.ItemNotFoundException] {
            $present = $false
        } catch {
            throw "Could not check guarded Rel.AI entry [$Phase/$($entry.Key)]."
        }
        if ($present) { throw "Guarded Rel.AI entry must be absent [$Phase/$($entry.Key)]." }
    }
}

function Get-VerifiedNativeUninstaller([string] $Install, [string] $Name, [string] $ExpectedSha) {
    $directory = Get-Item -LiteralPath $Install -Force
    if (-not $directory.PSIsContainer -or ($directory.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw 'The verified native installation must be a real directory.'
    }
    $uninstaller = Get-Item -LiteralPath (Join-Path $directory.FullName $Name) -Force
    if ($uninstaller.PSIsContainer -or ($uninstaller.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
        (Get-Sha $uninstaller.FullName) -cne $ExpectedSha) {
        throw 'The installed native uninstaller differs from the compiled, verified package payload.'
    }
    $uninstaller.FullName
}

function Assert-FreshReleaseProof([string] $Path, [Collections.IDictionary] $Expected) {
    $item = Get-Item -LiteralPath $Path -Force -ErrorAction Stop
    if ($item.PSIsContainer -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
        $item.Length -le 0 -or $item.Length -gt 4096) {
        throw 'The fresh native lifecycle proof must be a small regular file.'
    }
    # Both commands on this runner use the same ordered, write-once receipt.
    # Compare its exact serialization, including every binding and field type.
    $encoding = [Text.UTF8Encoding]::new($false, $true)
    $expectedText = ($Expected | ConvertTo-Json -Compress) + [Environment]::NewLine
    if ($item.Length -ne $encoding.GetByteCount($expectedText) -or
        $encoding.GetString([IO.File]::ReadAllBytes($item.FullName)) -cne $expectedText) {
        throw 'The fresh native lifecycle proof is not bound to this installer and workflow run.'
    }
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

function Test-NativeReleaseInstallerResource($item) {
    return ($item.ProductName -ceq 'Rel.AI MCP' -and
        $item.FileDescription -ceq 'Rel.AI MCP native per-user installer (x64)')
}

function Assert-ExecutableProductVersion([string] $Path, [string] $Expected, [string] $NativeInstallerSha) {
    $held = $null
    try {
        if ($PSBoundParameters.ContainsKey('NativeInstallerSha')) {
            $file = Get-Item -LiteralPath $Path -Force
            if ($file.PSIsContainer -or ($file.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
                $file.Length -le 0 -or $NativeInstallerSha -cnotmatch '^[0-9a-f]{64}$') {
                throw 'Expected an ordinary installer with a pinned SHA-256.'
            }
            # Bind the OS's VERSIONINFO observation to the exact archive input.
            # On Windows this read handle denies writes and deletion while held.
            $held = [IO.File]::Open($Path, [IO.FileMode]::Open, [IO.FileAccess]::Read, [IO.FileShare]::Read)
            if ((Get-FileHash -InputStream $held -Algorithm SHA256).Hash.ToLowerInvariant() -cne $NativeInstallerSha) {
                throw 'The pinned installer changed before PE identity verification.'
            }
        }
        $item = [Diagnostics.FileVersionInfo]::GetVersionInfo($Path)
        if ($null -ne $held -and -not (Test-NativeReleaseInstallerResource $item)) {
            throw [IO.InvalidDataException]::new('The installer PE identifies a different Windows release role.')
        }
        $number = '{0}.{1}.{2}.{3}' -f $item.ProductMajorPart, $item.ProductMinorPart, $item.ProductBuildPart, $item.ProductPrivatePart
        if ($number -cne "$Expected.0") {
            throw "Executable PE product version does not match the analyzed source version $Expected."
        }
    } finally {
        if ($null -ne $held) { $held.Dispose() }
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

function Invoke-InstallerProcess(
    [string] $File, [int] $ExpectedExit = 0, [string] $Arguments = '/S', [switch] $CarryDesktopFixture
) {
    $options = [Diagnostics.ProcessStartInfo]::new($File, $Arguments)
    $options.UseShellExecute = $false
    if ($CarryDesktopFixture) {
        if (-not $updaterReopen -or $File -cne $installer -or $Arguments -cne '--updated /S --force-run' -or $ExpectedExit -ne 0) {
            throw 'Only the current exact native updater handoff may inherit the disposable desktop fixture.'
        }
        Set-InstalledDesktopFixtureEnvironment $options
    }
    # Wait for this installer only, never for its automatically reopened app.
    $proc = [Diagnostics.Process]::Start($options)
    try {
        if (-not $proc.WaitForExit($(if ($upgrade -or $releaseFresh) { 180000 } else { 45000 }))) { throw 'Installer process timed out.' }
        if ($proc.ExitCode -ne $ExpectedExit) {
            throw "Installer or uninstaller exited $($proc.ExitCode); expected $ExpectedExit."
        }
    } finally {
        if (-not $proc.HasExited) { $proc.Kill(); $proc.WaitForExit() }
        $proc.Dispose()
    }
}

function Set-InstalledDesktopFixtureEnvironment([Diagnostics.ProcessStartInfo] $Launch) {
    foreach ($envKey in @($Launch.EnvironmentVariables.Keys)) {
        if ($envKey -match '^(REL_AI_|WEBVIEW2_|NODE_)') { $Launch.EnvironmentVariables.Remove([string]$envKey) }
    }
    $Launch.EnvironmentVariables['REL_AI_MCP_CONFIG'] = $config
    $Launch.EnvironmentVariables['REL_AI_MCP_STATE_DIR'] = $state
    if ($releaseFresh) { $Launch.EnvironmentVariables['WEBVIEW2_USER_DATA_FOLDER'] = $webview }
    # Test only: pin Stable WebView2 and enable accessibility on the runner
    # without altering the application's own profile or settings.
    $Launch.EnvironmentVariables['WEBVIEW2_RELEASE_CHANNELS'] = '0'
    $Launch.EnvironmentVariables['WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS'] = '--force-renderer-accessibility'
}

function Get-InstallerReopenedDesktop([string] $ExpectedExe, [DateTime] $NotBefore) {
    $runner = [Diagnostics.Process]::GetCurrentProcess()
    try { $sessionId = $runner.SessionId } finally { $runner.Dispose() }
    $deadline = [Diagnostics.Stopwatch]::StartNew()
    while ($deadline.Elapsed.TotalSeconds -lt 20) {
        $rows = @(Get-CimInstance -ClassName Win32_Process -Filter "Name = 'Rel.AI MCP.exe'" -Property ProcessId, ParentProcessId, ExecutablePath, SessionId, CreationDate)
        if ($rows.Count -gt 1) { throw 'The installer reopened more than one Rel.AI dashboard.' }
        if ($rows.Count -eq 1) {
            $row = $rows[0]
            if ($row.ExecutablePath -ine $ExpectedExe -or $row.ParentProcessId -eq $PID -or
                $row.ParentProcessId -eq 0 -or $row.SessionId -ne $sessionId -or
                $row.CreationDate.ToUniversalTime() -lt $NotBefore) {
                throw 'The updater handoff did not reopen the exact native dashboard in the interactive runner session.'
            }
            $process = [Diagnostics.Process]::GetProcessById($row.ProcessId)
            try {
                [void]$process.Handle
                if ($process.MainModule.FileName -ine $ExpectedExe -or $process.StartTime.ToUniversalTime() -lt $NotBefore) {
                    throw 'The reopened dashboard process identity changed before verification.'
                }
                return $process
            } catch {
                $process.Dispose()
                throw
            }
        }
        Start-Sleep -Milliseconds 200
    }
    throw 'The installer did not automatically reopen the native dashboard, and the verifier will not launch it.'
}

function Test-VisibleName($Window, [string] $Label) {
    $property = [System.Windows.Automation.AutomationElement]::NameProperty
    $exact = [System.Windows.Automation.PropertyCondition]::new($property, $Label)
    foreach ($match in $Window.FindAll([System.Windows.Automation.TreeScope]::Descendants, $exact)) {
        if (-not $match.Current.IsOffscreen -and -not $match.Current.BoundingRectangle.IsEmpty) { return $true }
    }
    return $false
}

function Invoke-InstalledSettingsControl($Process, [IntPtr] $Handle, [string] $Label, $Type) {
    $condition = [System.Windows.Automation.PropertyCondition]::new(
        [System.Windows.Automation.AutomationElement]::NameProperty, $Label)
    $deadline = [Diagnostics.Stopwatch]::StartNew()
    while ($deadline.Elapsed.TotalSeconds -lt 15 -and -not $Process.HasExited) {
        $window = [System.Windows.Automation.AutomationElement]::FromHandle($Handle)
        if (-not $window -or $window.Current.ProcessId -ne $Process.Id) {
            throw 'The installed update window changed ownership.'
        }
        try {
            $matches = @($window.FindAll([System.Windows.Automation.TreeScope]::Descendants, $condition) |
                Where-Object { $_.Current.ControlType -eq $Type -and $_.Current.IsEnabled -and
                    -not $_.Current.IsOffscreen -and -not $_.Current.BoundingRectangle.IsEmpty })
            if ($matches.Count -gt 1) { throw 'The installed update control is ambiguous.' }
            if ($matches.Count -eq 1) {
                $invoke = $null
                if ($matches[0].TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern, [ref]$invoke)) {
                    $invoke.Invoke()
                    return
                }
            }
        } catch [System.Windows.Automation.ElementNotAvailableException] { }
        Start-Sleep -Milliseconds 200
    }
    throw "The installed dashboard did not expose the expected Settings control: $Label."
}

function Get-InstalledNsisSettingsFailure($Process, [IntPtr] $Handle) {
    # Only observe the same still-owned window, without scrolling, retrying or
    # exporting the UI tree. The fixed fallback text is not a route assertion.
    try {
        if ($Process.HasExited -or -not [RelaiInstalledWindow]::IsOwnedVisibleWindow($Handle, $Process.Id)) {
            return 'window-unavailable'
        }
        $window = [System.Windows.Automation.AutomationElement]::FromHandle($Handle)
        if (-not $window -or $window.Current.ProcessId -ne $Process.Id) { return 'window-unavailable' }
        $exact = [System.Windows.Automation.PropertyCondition]::new(
            [System.Windows.Automation.AutomationElement]::NameProperty, 'Check for updates')
        $matches = @($window.FindAll([System.Windows.Automation.TreeScope]::Descendants, $exact) |
            Where-Object { $_.Current.Name -ceq 'Check for updates' })
        if ($matches.Count -gt 1) { return 'ambiguous' }
        if ($matches.Count -eq 1) {
            $current = $matches[0].Current
            if ($current.ControlType -ne [System.Windows.Automation.ControlType]::Button) { return 'wrong-type' }
            if (-not $current.IsEnabled) { return 'disabled' }
            if ($current.IsOffscreen -or $current.BoundingRectangle.IsEmpty) { return 'offscreen' }
            $invoke = $null
            if (-not $matches[0].TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern, [ref]$invoke)) {
                return 'invoke-unavailable'
            }
            return 'visible-after-failure'
        }
        if (Test-VisibleName $window 'This page is not connected to the native backend yet.') { return 'fallback-visible' }
        if (Test-VisibleName $window 'App updates') { return 'panel-visible-button-missing' }
        return 'button-missing'
    } catch {
        return 'observation-unavailable'
    }
}

function Assert-InstalledNsisUserOwnership([string] $Observation) {
    if ($Observation -cne 'owner-probe=objects directory-owner=match desktop-owner=match uninstaller-owner=match') {
        if ($Observation -cmatch '\Aowner-probe=(?:process-token|token-user|other-process-user|known-folder|install-anchor|objects) directory-owner=(?:match|mismatch|unknown) desktop-owner=(?:match|mismatch|unknown) uninstaller-owner=(?:match|mismatch|unknown)\z') {
            Write-Host "RELAI_WINDOWS_NSIS_INSTALLED_OWNER_REFUSED=$Observation"
        }
        throw 'The measured native NSIS root, desktop and uninstaller must all be owned by the reopened user.'
    }
}

function Assert-InstalledNsisUpdateListing($Process, [IntPtr] $Handle, [string] $ExactExe) {
    # Observe only the installer-reopened dashboard; no WebView script, fake
    # feed, environment gate, or download/install invocation.
    $link = [System.Windows.Automation.ControlType]::Hyperlink
    $button = [System.Windows.Automation.ControlType]::Button
    Invoke-InstalledSettingsControl $Process $Handle 'Settings' $link
    Invoke-InstalledSettingsControl $Process $Handle 'Application' $link
    try { Invoke-InstalledSettingsControl $Process $Handle 'Check for updates' $button }
    catch {
        $observation = Get-InstalledNsisSettingsFailure $Process $Handle
        $imageSpelling = 'unknown'
        $owners = 'owner-probe=not-observed directory-owner=unknown desktop-owner=unknown uninstaller-owner=unknown'
        try {
            if ($observation -cnotin @('window-unavailable', 'observation-unavailable') -and
                -not $Process.HasExited -and [RelaiInstalledWindow]::IsOwnedVisibleWindow($Handle, $Process.Id)) {
                $imageSpelling = if ($Process.MainModule.FileName -ceq $ExactExe) { 'match' } else { 'mismatch' }
                $owners = [RelaiEmptyWebviewScaffold]::ObserveInstalledNsisOwners($Process.Handle)
            }
        } catch {
            $owners = 'owner-probe=unavailable directory-owner=unknown desktop-owner=unknown uninstaller-owner=unknown'
        }
        Write-Host "RELAI_WINDOWS_NATIVE_NSIS_SETTINGS_FAILURE=ui=$observation observed-image-spelling=$imageSpelling $owners"
        throw
    }
    $deadline = [Diagnostics.Stopwatch]::StartNew()
    while ($deadline.Elapsed.TotalSeconds -lt 25 -and -not $Process.HasExited) {
        $window = [System.Windows.Automation.AutomationElement]::FromHandle($Handle)
        if (-not $window -or $window.Current.ProcessId -ne $Process.Id) {
            throw 'The installed update window changed ownership.'
        }
        try {
            if (Test-VisibleName $window 'Native Windows installer updates are not available through this channel.') {
                foreach ($entry in $window.FindAll([System.Windows.Automation.TreeScope]::Descendants,
                    [System.Windows.Automation.Condition]::TrueCondition)) {
                    $current = $entry.Current
                    if ($current.ControlType -in @($link, $button) -and -not $current.IsOffscreen -and
                        -not $current.BoundingRectangle.IsEmpty -and
                        $current.Name -match '^(Download|Install|Restart and install)\b') {
                        throw 'The read-only installed check granted an update action.'
                    }
                }
                Invoke-InstalledSettingsControl $Process $Handle 'Overview' $link
                Write-Host 'RELAI_WINDOWS_NATIVE_NSIS_SETTINGS=installer-reopened official-stable-stock-denied no-download-or-install'
                return
            }
        } catch [System.Windows.Automation.ElementNotAvailableException] { }
        Start-Sleep -Milliseconds 200
    }
    throw 'The installed read-only Settings check did not verify the official stock-negative result.'
}

function Assert-UninstallerRefusesJunction([string] $Install, [string] $Fixture, [string] $Relative = 'mcp') {
    $owned = Join-Path $Install $Relative
    $moved = Join-Path $Install ($Relative + '-test-held')
    $outside = Join-Path $Fixture 'uninstall-boundary'
    [IO.Directory]::CreateDirectory($outside) | Out-Null
    $sentinel = Join-Path $outside (($Relative -replace '\\', '-') + '-sentinel.txt')
    [IO.File]::WriteAllText($sentinel, 'synthetic outside payload must survive')
    $hash = Get-Sha $sentinel
    $protected = @(
        $mainExecutable,
        'mcp\relai-mcp.exe',
        'resources\node-runtime\node.exe',
        'resources\bin\rel-ai-mcp-http.js'
    )
    $protectedHashes = @{}
    foreach ($relativeFile in $protected) {
        $path = Join-Path $Install $relativeFile
        if (Test-Path -LiteralPath $path -PathType Leaf) {
            $protectedHashes[$relativeFile] = Get-Sha $path
        }
    }
    [IO.Directory]::Move($owned, $moved)
    try {
        New-Item -ItemType Junction -Path $owned -Value $outside | Out-Null
        if (-not ((Get-Item -LiteralPath $owned -Force).Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            throw 'The uninstall guard fixture is not a junction.'
        }
        # NSIS _?= is deliberately last and unquoted. The direct process
        # exposes .onInit's refusal rather than the normal relaunch stub.
        $nativeUninstaller = if ($releaseFresh) {
            Get-VerifiedNativeUninstaller $Install $uninstallExecutable $uninstallerHash
        } else { Join-Path $Install $uninstallExecutable }
        Invoke-InstallerProcess $nativeUninstaller 7 ('/S _?=' + $Install)
        foreach ($relativeFile in $protectedHashes.Keys) {
            $insideMoved = $relativeFile -eq $Relative -or
                ([string]$relativeFile).StartsWith($Relative + '\', [StringComparison]::OrdinalIgnoreCase)
            if ($insideMoved) {
                $checkPath = Join-Path $moved $relativeFile.Substring($Relative.Length).TrimStart([char[]]'\/')
            } else {
                $checkPath = Join-Path $Install $relativeFile
            }
            if (-not (Test-Path -LiteralPath $checkPath -PathType Leaf) -or
                (Get-Sha $checkPath) -ne $protectedHashes[$relativeFile]) {
                throw "Candidate uninstaller changed a protected binary while refusing junction: $relativeFile"
            }
        }
        if ((Get-Sha $sentinel) -ne $hash -or -not (Test-Path -LiteralPath $key)) {
            throw 'Candidate uninstaller crossed the synthetic junction boundary.'
        }
        Write-Host "RELAI_WINDOWS_CANDIDATE_UNINSTALL_JUNCTION_REFUSED=$Relative"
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

function Get-NodeCommand {
    # setup-node prepends the pinned application. Select one command, not the
    # array of all matching node.exe paths (there is also a runner-baked Node).
    $command = Get-Command node.exe -CommandType Application -ErrorAction Stop |
        Select-Object -First 1
    if (-not $command.Path -or -not (Test-Path -LiteralPath $command.Path -PathType Leaf)) {
        throw 'The pinned workflow Node executable was not found.'
    }
    $expected = 'v' + (Get-Content -LiteralPath (Join-Path $root '.node-version') -Raw).Trim().TrimStart('v')
    $actual = (& $command.Path --version | Out-String).Trim()
    if ($LASTEXITCODE -ne 0 -or $actual -cne $expected) {
        throw 'The selected workflow Node executable is not the pinned version.'
    }
    return $command.Path
}

function Verify-ResourceStage([string] $Stage) {
    if (-not (Test-Path -LiteralPath $Stage -PathType Container)) {
        throw 'The staged Windows service resource root is missing.'
    }
    $node = Get-NodeCommand
    $verifier = Join-Path $root 'scripts/verify-node-service-resources.mjs'
    & $node $verifier --root $Stage --platform win32 --arch x64
    if ($LASTEXITCODE -ne 0) { throw "Windows service resource verification exited $LASTEXITCODE." }
}

function Stage-ResourcePayload([string] $Stage) {
    if (Test-Path -LiteralPath $Stage) { throw 'Use a fresh Windows resource staging directory.' }
    $node = Get-NodeCommand
    $stager = Join-Path $root 'scripts/stage-node-service-resources.mjs'
    & $node $stager --destination $Stage --platform win32 --arch x64
    if ($LASTEXITCODE -ne 0) { throw "Windows service resource staging exited $LASTEXITCODE." }
    Verify-ResourceStage $Stage
}

function Add-StagedResourceFiles([hashtable] $Table, [string] $Stage) {
    Verify-ResourceStage $Stage
    foreach ($file in @(Get-ChildItem -LiteralPath $Stage -Recurse -File -Force)) {
        if ($file.Attributes -band [IO.FileAttributes]::ReparsePoint) {
            throw 'The staged Windows resource payload contains a reparse point.'
        }
        $relative = $file.FullName.Substring($Stage.Length).TrimStart([char[]]'\/') -replace '/', '\'
        $key = "resources\$relative"
        if ($Table.ContainsKey($key)) { throw "Duplicate staged Windows resource path: $key" }
        $Table[$key] = $file.FullName
    }
}

function Normalize-InstalledServicePath([string] $Path) {
    $native = $Path.Replace('/', '\')
    if ($native.StartsWith('\\?\UNC\', [StringComparison]::OrdinalIgnoreCase)) {
        return '\\' + $native.Substring(8)
    }
    if ($native.StartsWith('\\?\', [StringComparison]::OrdinalIgnoreCase)) {
        return $native.Substring(4)
    }
    return $native
}

function Test-InstalledServiceCommand([string] $CommandLine, [string] $NodePath, [string] $EntryPath) {
    # These first two arguments are absolute filenames and cannot contain a
    # literal quote. Windows may quote either filename or report a verbatim path.
    $launchArgs = [regex]::Match($CommandLine, '^(?:"(?<node>[^"]+)"|(?<node>[^"\s]+))\s+(?:"(?<entry>[^"]+)"|(?<entry>[^"\s]+))(?=\s|$)')
    if (-not $launchArgs.Success) { return $false }
    return [string]::Equals((Normalize-InstalledServicePath $launchArgs.Groups['node'].Value),
        (Normalize-InstalledServicePath $NodePath), [StringComparison]::OrdinalIgnoreCase) -and
        [string]::Equals((Normalize-InstalledServicePath $launchArgs.Groups['entry'].Value),
        (Normalize-InstalledServicePath $EntryPath), [StringComparison]::OrdinalIgnoreCase) -and
        $CommandLine.Substring($launchArgs.Length) -cmatch '^\s+--host\s+127\.0\.0\.1(?:\s+--port\s+[0-9]{1,5})?\s+--no-profile-write\s*$'
}

function Get-InstalledServiceChild([int] $ParentId, [string] $NodePath, [string] $EntryPath) {
    $children = @(Get-CimInstance -ClassName Win32_Process -Filter "ParentProcessId = $ParentId" -ErrorAction Stop |
        Where-Object {
            [string]::Equals([string]$_.ExecutablePath, $NodePath, [StringComparison]::OrdinalIgnoreCase)
        })
    if ($children.Count -ne 1) {
        throw "The installed desktop must own exactly one bundled Node service child; observed $($children.Count)."
    }
    $commandLine = [string]$children[0].CommandLine
    if (-not (Test-InstalledServiceCommand $commandLine $NodePath $EntryPath)) {
        throw 'The app-owned Node child did not launch the packaged HTTP CLI entry.'
    }
    if ($commandLine -match '(?i)(^|\s)--allow-no-auth(?:\s|$)') {
        throw 'The app-owned HTTP service was launched with authentication disabled.'
    }
    return $children[0]
}

function Invoke-LocalServiceRequest([string] $Method, [string] $Route, [string] $Token = $null, [string] $Body = $null,
    [string] $ProtocolMethod = 'server/discover', [string] $ToolName = '', [switch] $CaptureBearerProbeBody) {
    $headers = @{ Accept = 'application/json, text/event-stream' }
    if ($null -ne $Token -and $Token.Length -gt 0) { $headers.Authorization = "Bearer $Token" }
    $parameters = @{
        Uri = "http://127.0.0.1:$servicePort$Route"
        Method = $Method
        Headers = $headers
        UseBasicParsing = $true
        TimeoutSec = 5
        ErrorAction = 'Stop'
    }
    if (-not [string]::IsNullOrEmpty($Body)) {
        $parameters.Body = $Body
        $parameters.ContentType = 'application/json'
        $headers['MCP-Method'] = $ProtocolMethod
        $headers['MCP-Protocol-Version'] = '2026-07-28'
        if ($ToolName) { $headers['MCP-Name'] = $ToolName }
    }
    if ($CaptureBearerProbeBody) {
        if ($Method -cne 'POST' -or $Route -cne '/mcp' -or $ProtocolMethod -cne 'tools/call' -or $ToolName -cne 'relai_read') {
            throw 'Raw response capture is reserved for the installed bearer validation probe.'
        }
        # Read the response once, including a non-success body. The Windows
        # PowerShell web cmdlet owns its error response stream; the returned
        # stream is not a body receipt for this negative SDK assertion.
        Add-Type -AssemblyName System.Net.Http
        $handler = [Net.Http.HttpClientHandler]::new()
        $client = $null
        $request = $null
        $reply = $null
        try {
            $handler.AllowAutoRedirect = $false
            $handler.UseProxy = $false
            $client = [Net.Http.HttpClient]::new($handler, $false)
            $client.Timeout = [TimeSpan]::FromSeconds($parameters.TimeoutSec)
            $client.MaxResponseContentBufferSize = 65536
            $request = [Net.Http.HttpRequestMessage]::new([Net.Http.HttpMethod]::Post, $parameters.Uri)
            $request.Content = [Net.Http.StringContent]::new($Body, [Text.Encoding]::UTF8, 'application/json')
            foreach ($header in $headers.GetEnumerator()) {
                if (-not $request.Headers.TryAddWithoutValidation([string]$header.Key, [string]$header.Value)) {
                    throw 'The installed bearer validation header could not be supplied.'
                }
            }
            $reply = $client.SendAsync($request).GetAwaiter().GetResult()
            return [PSCustomObject]@{ Status = [int]$reply.StatusCode; Body = $reply.Content.ReadAsStringAsync().GetAwaiter().GetResult() }
        } catch {
            throw 'The installed bearer validation request did not return a bounded response.'
        } finally {
            if ($null -ne $reply) { $reply.Dispose() }
            if ($null -ne $request) { $request.Dispose() }
            if ($null -ne $client) { $client.Dispose() }
            $handler.Dispose()
        }
    }
    try {
        $response = Invoke-WebRequest @parameters
        return [PSCustomObject]@{ Status = [int]$response.StatusCode; Body = [string]$response.Content }
    } catch {
        $webResponse = $_.Exception.Response
        if ($null -eq $webResponse) { throw "Local service request failed: $Method $Route" }
        $stream = $webResponse.GetResponseStream()
        $reader = [IO.StreamReader]::new($stream)
        try { $bodyText = $reader.ReadToEnd() } finally {
            $reader.Dispose()
            $stream.Dispose()
        }
        return [PSCustomObject]@{ Status = [int]$webResponse.StatusCode; Body = $bodyText }
    }
}

function Convert-McpResponse([string] $Body) {
    $text = $Body.Trim()
    $dataLines = @($text -split "`r?`n" | Where-Object { $_ -match '^data:\s*' })
    if ($dataLines.Count -gt 0) {
        if ($dataLines.Count -ne 1) { throw 'The installed MCP response contained multiple data records.' }
        $text = $dataLines[0].Substring(5).Trim()
    }
    if ([string]::IsNullOrWhiteSpace($text)) { throw 'The installed MCP response was empty.' }
    return $text | ConvertFrom-Json
}

function Assert-InstalledNodePty([string] $NodePath, [string] $Resources) {
    $package = Join-Path $Resources 'node_modules/node-pty'
    if (-not (Test-Path -LiteralPath $package -PathType Container)) {
        throw 'The installed node-pty package is missing from the app-private resource closure.'
    }
    $artifact = Join-Path $package 'prebuilds/win32-x64/pty.node'
    if (-not (Test-Path -LiteralPath $artifact -PathType Leaf)) {
        throw 'The installed node-pty Windows x64 native artifact is missing.'
    }
    # Invoke the exact bundled Node executable, not the workflow Node or PATH,
    # and load the staged native addon through its absolute package directory.
    $probe = "const p=require(process.argv[1]);if(typeof p.spawn !== 'function')process.exit(1);"
    Push-Location $Resources
    try {
        & $NodePath '-e' $probe $package *> $null
        if ($LASTEXITCODE -ne 0) { throw 'The exact bundled Node runtime could not load the staged node-pty addon.' }
    } finally { Pop-Location }
    Write-Host 'RELAI_WINDOWS_INSTALLED_NODE_PTY=loaded-by-bundled-node'
}

function Test-LocalPortClosed([int] $Port) {
    $client = [Net.Sockets.TcpClient]::new()
    try {
        $client.Connect('127.0.0.1', $Port)
        return -not $client.Connected
    } catch [Net.Sockets.SocketException] {
        if ($_.Exception.SocketErrorCode -eq [Net.Sockets.SocketError]::ConnectionRefused) { return $true }
        throw
    } finally { $client.Dispose() }
}

function Wait-InstalledServiceStopped([int] $ParentId, [string] $NodePath) {
    $deadline = [Diagnostics.Stopwatch]::StartNew()
    while ($deadline.Elapsed.TotalSeconds -lt 15) {
        $children = @(Get-CimInstance -ClassName Win32_Process -Filter "ParentProcessId = $ParentId" -ErrorAction SilentlyContinue |
            Where-Object {
                [string]::Equals([string]$_.ExecutablePath, $NodePath, [StringComparison]::OrdinalIgnoreCase)
            })
        if ($children.Count -eq 0 -and (Test-LocalPortClosed $servicePort)) {
            Write-Host 'RELAI_WINDOWS_INSTALLED_NATIVE_SERVICE_DRAIN=child-gone port-released'
            return
        }
        Start-Sleep -Milliseconds 200
    }
    throw 'The normal desktop close did not release its app-owned Node child and loopback listener.'
}

function Assert-InstalledNativeService([int] $ParentId, [string] $NodePath, [string] $EntryPath, [string] $Token) {
    $child = Get-InstalledServiceChild $ParentId $NodePath $EntryPath
    $health = Invoke-LocalServiceRequest 'GET' '/health'
    $healthJson = $health.Body | ConvertFrom-Json
    if ($health.Status -ne 200 -or $healthJson.auth -ne 'bearer') {
        throw 'The app-owned installed service did not report bearer-authenticated health.'
    }
    if (($currentLifecycle -or $nativePredecessor) -and $healthJson.version -cne $version) {
        throw 'The installed app-owned HTTP runtime did not report the exact newer source version.'
    }
    $discovery = @{
        jsonrpc = '2.0'
        id = 1
        method = 'server/discover'
        params = @{ _meta = @{
            'io.modelcontextprotocol/protocolVersion' = '2026-07-28'
            'io.modelcontextprotocol/clientInfo' = @{ name = 'native-installed-windows-fixture'; version = '1.0.0' }
            'io.modelcontextprotocol/clientCapabilities' = @{}
        } }
    } | ConvertTo-Json -Depth 10 -Compress
    $denied = Invoke-LocalServiceRequest 'POST' '/mcp' $null $discovery
    if ($denied.Status -ne 401) { throw 'The installed service accepted an unauthenticated MCP request.' }
    $authorized = Invoke-LocalServiceRequest 'POST' '/mcp' $Token $discovery
    if ($authorized.Status -ne 200 -or [string]::IsNullOrWhiteSpace($authorized.Body)) {
        throw 'The installed service did not return the authorized server/discover body.'
    }
    $response = Convert-McpResponse $authorized.Body
    if ($response.id -ne 1 -or $null -eq $response.result.capabilities.tools) {
        throw 'The installed service did not complete the authorized server/discover request.'
    }
    # With the normal installed listener and saved bearer, the same inert
    # tools/call must be rejected before SDK validation or reach that exact
    # validation without performing a Read. No alternate test route owns it.
    $probe = @{
        jsonrpc = '2.0'
        id = 3100
        method = 'tools/call'
        params = @{ name = 'relai_read'; arguments = @{ paths = $false }; _meta = @{
            'io.modelcontextprotocol/protocolVersion' = '2026-07-28'
            'io.modelcontextprotocol/clientInfo' = @{ name = 'native-installed-windows-fixture'; version = '1.0.0' }
            'io.modelcontextprotocol/clientCapabilities' = @{}
        } }
    } | ConvertTo-Json -Depth 10 -Compress
    foreach ($offer in @($null, ($Token + 'X'), ($Token + ', Bearer ' + $Token))) {
        $rejected = Invoke-LocalServiceRequest 'POST' '/mcp' $offer $probe 'tools/call' 'relai_read' -CaptureBearerProbeBody
        if ($rejected.Status -eq 401 -and [string]::IsNullOrWhiteSpace($rejected.Body)) {
            throw 'The rejected installed bearer probe returned no body.'
        }
        if ($rejected.Status -ne 401 -or (Convert-McpResponse $rejected.Body).PSObject.Properties['result']) {
            throw 'An unadmitted local bearer reached the installed SDK validation.'
        }
    }
    $admitted = Invoke-LocalServiceRequest 'POST' '/mcp' $Token $probe 'tools/call' 'relai_read' -CaptureBearerProbeBody
    if ($admitted.Status -ne 200 -or [string]::IsNullOrWhiteSpace($admitted.Body)) {
        throw 'The authorized installed bearer probe did not return the SDK validation body.'
    }
    $toolResult = Convert-McpResponse $admitted.Body
    $validation = $toolResult.result.structuredContent
    $issues = @($validation.validation.issues)
    $items = $validation.PSObject.Properties['items']
    $timeline = $validation.PSObject.Properties['timeline']
    $executed = if ($timeline -and $timeline.Value) { $timeline.Value.PSObject.Properties['executed'] }
    if ($toolResult.id -ne 3100 -or $toolResult.result.isError -ne $true -or
        $validation.errorCode -cne 'INVALID_TOOL_ARGUMENTS' -or $issues.Count -ne 1 -or $issues[0].field -cne 'paths' -or
        ($items -and $items.Value) -or ($executed -and $executed.Value)) {
        throw 'The authorized bearer did not preserve installed SDK validation before effect.'
    }
    $same = Get-InstalledServiceChild $ParentId $NodePath $EntryPath
    if ($same.ProcessId -ne $child.ProcessId -or $same.CreationDate -ne $child.CreationDate) {
        throw 'The installed local bearer proof did not retain the original service child.'
    }
    Write-Host "RELAI_WINDOWS_INSTALLED_NATIVE_SERVICE=owned-node child=$($child.ProcessId) bearer-required mcp-discover"
}

function Get-InstalledEffectOwner($Desktop, [string] $NodePath, [string] $EntryPath) {
    # The effect endpoint must belong to this installed app's own service,
    # not a different listener on the expected port or a restarted child.
    $child = Get-InstalledServiceChild $Desktop.Id $NodePath $EntryPath
    $listeners = @(Get-NetTCPConnection -LocalAddress '127.0.0.1' -LocalPort $servicePort -State Listen -ErrorAction Stop)
    if ($Desktop.HasExited -or $null -eq $child.CreationDate -or $listeners.Count -ne 1 -or
        $listeners[0].OwningProcess -ne $child.ProcessId) {
        throw 'The installed effect endpoint is not owned by the verified desktop service.'
    }
    return $child
}

function Clear-InstalledClipboardFixture([string] $Expected) {
    if ($Expected -cnotmatch '^installed-native-clipboard-[0-9a-f]{32}$' -or
        [Threading.Thread]::CurrentThread.GetApartmentState() -ne 'STA') {
        throw 'The local clipboard cleanup fixture is unavailable.'
    }
    Add-Type -AssemblyName System.Windows.Forms -ErrorAction Stop
    if ([Windows.Forms.Clipboard]::GetText([Windows.Forms.TextDataFormat]::UnicodeText) -cne $Expected) {
        throw 'The local clipboard no longer contains the synthetic fixture.'
    }
    [Windows.Forms.Clipboard]::Clear()
}

function Assert-InstalledNativeClipboard([string] $Token, [string] $Workspace, [switch] $PortableOwnerlessCleanup) {
    if ($env:GITHUB_ACTIONS -cne 'true' -or $env:RUNNER_ENVIRONMENT -cne 'github-hosted' -or
        $env:RUNNER_OS -cne 'Windows' -or $env:GITHUB_REF -cne 'refs/heads/rust-port' -or
        $env:GITHUB_REPOSITORY -cne 'Kyne0328/rel-ai-chatgpt-web-harness' -or -not $exerciseEffects) {
        throw 'Native installed clipboard proof requires the isolated rust-port Windows runner.'
    }
    $metadata = @{
        'io.modelcontextprotocol/protocolVersion' = '2026-07-28'
        'io.modelcontextprotocol/clientInfo' = @{ name = 'installed-native-effect-proof'; version = '1.0.0' }
        'io.modelcontextprotocol/clientCapabilities' = @{}
    }
    function Invoke-Clipboard([int] $Id, [string] $Action, [string] $Text = '') {
        $arguments = @{ workspace = $Workspace; action = $Action }
        if ($Action -eq 'clipboard_write') { $arguments.text = $Text }
        $request = @{
            jsonrpc = '2.0'
            id = $Id
            method = 'tools/call'
            params = @{ name = 'relai_desktop'; arguments = $arguments; _meta = $metadata }
        } | ConvertTo-Json -Depth 10 -Compress
        $prefix = "Installed native Clipboard $Action id=$Id"
        try { $http = Invoke-LocalServiceRequest 'POST' '/mcp' $Token $request 'tools/call' 'relai_desktop' }
        catch { throw "$prefix code=HTTP_UNAVAILABLE" }
        if ($http.Status -ne 200) { throw "$prefix code=HTTP_NOT_OK" }
        try { $response = Convert-McpResponse $http.Body }
        catch { throw "$prefix code=INVALID_RPC_RESPONSE" }
        $responseId = if ($null -ne $response) { $response.PSObject.Properties['id'] } else { $null }
        if ($null -eq $responseId -or $responseId.Value -ne $Id) { throw "$prefix code=RPC_ID_MISMATCH" }
        $rpcError = $response.PSObject.Properties['error']
        if ($null -ne $rpcError) {
            $code = if ($null -ne $rpcError.Value) { $rpcError.Value.PSObject.Properties['code'] } else { $null }
            if ($null -ne $code -and ($code.Value -is [int] -or $code.Value -is [long]) -and
                $code.Value -in @(-32700, -32600, -32601, -32602, -32603, -32000, -32020, -32022)) {
                throw "$prefix code=RPC_$($code.Value)"
            }
            throw "$prefix code=RPC_ERROR"
        }
        $toolResult = $response.PSObject.Properties['result']
        if ($null -eq $toolResult -or $null -eq $toolResult.Value) { throw "$prefix code=INVALID_TOOL_RESPONSE" }
        $structured = $toolResult.Value.PSObject.Properties['structuredContent']
        $result = if ($null -ne $structured) { $structured.Value } else { $null }
        $failed = $toolResult.Value.PSObject.Properties['isError']
        if ($null -ne $failed -and $failed.Value -eq $true) {
            $code = if ($null -ne $result) { $result.PSObject.Properties['errorCode'] } else { $null }
            if ($null -ne $code -and $code.Value -is [string] -and $code.Value -cin @(
                'AUTHORIZATION_DENIED', 'COMPUTER_CONTROL_DISABLED', 'INVALID_TOOL_ARGUMENTS',
                'NATIVE_DESKTOP_TURN_UNAVAILABLE', 'NATIVE_DESKTOP_TURN_EXPIRED',
                'CLIPBOARD_UNAVAILABLE', 'CLIPBOARD_WRITE_OUTCOME_UNKNOWN'
            )) { throw "$prefix code=$($code.Value)" }
            throw "$prefix code=TOOL_ERROR"
        }
        if ($null -eq $result) { throw "$prefix code=INVALID_TOOL_RESULT" }
        foreach ($field in @('ok', 'platform', 'workspace', 'action', 'textLength')) {
            if ($null -eq $result.PSObject.Properties[$field]) { throw "$prefix code=INVALID_TOOL_RESULT" }
        }
        if ($result.ok -ne $true -or $result.platform -cne 'win32' -or
            $result.workspace -cne $Workspace -or $result.action -cne $Action -or
            ($Action -eq 'clipboard_read' -and $null -eq $result.PSObject.Properties['text'])) {
            throw "$prefix code=INVALID_TOOL_RESULT"
        }
        return $result
    }
    $expected = 'installed-native-clipboard-' + [Guid]::NewGuid().ToString('N')
    $primaryFailure = $null
    $writeConfirmed = $false
    try {
        $write = Invoke-Clipboard 901 'clipboard_write' $expected
        $writeConfirmed = $true
        if ($write.textLength -ne $expected.Length) {
            throw 'Installed native Clipboard clipboard_write id=901 code=INVALID_TEXT_LENGTH'
        }
        $read = Invoke-Clipboard 902 'clipboard_read'
        if ($read.text -cne $expected -or
            $read.textLength -ne $expected.Length) {
            throw 'Installed native Clipboard clipboard_read id=902 code=ROUNDTRIP_MISMATCH'
        }
    } catch {
        $primaryFailure = $_
        if ([string]$_.Exception.Message -match 'code=CLIPBOARD_WRITE_OUTCOME_UNKNOWN') {
            # Never retry an ambiguous write. Compare only the disposable
            # runner's own synthetic value, without printing clipboard data.
            try {
                $after = Invoke-Clipboard 904 'clipboard_read'
                if ($after.text -ceq $expected) {
                    $writeConfirmed = $true
                    Write-Warning 'Installed native Clipboard ambiguous write: synthetic effect observed.'
                } else {
                    Write-Warning 'Installed native Clipboard ambiguous write: synthetic effect not observed.'
                }
            } catch {
                Write-Warning 'Installed native Clipboard ambiguous write: independent readback unavailable.'
            }
        }
    } finally {
        if ($writeConfirmed) {
            # This is the disposable runner's own synthetic fixture. An empty
            # public clipboard_write is invalid, and is not a cleanup route.
            try {
                if ($PortableOwnerlessCleanup) { Clear-PortableClipboardFixture $expected }
                else { Clear-InstalledClipboardFixture $expected }
            } catch {
                if ($null -eq $primaryFailure) { throw 'Installed native Clipboard code=LOCAL_FIXTURE_CLEANUP_FAILED' }
                Write-Warning 'Installed native Clipboard code=LOCAL_FIXTURE_CLEANUP_FAILED after an earlier failure.'
            }
        }
    }
    if ($null -ne $primaryFailure) { throw $primaryFailure }
    Write-Host 'RELAI_WINDOWS_INSTALLED_NATIVE_EFFECT=clipboard_read+clipboard_write rust-owned child-bound pipe'
}

function Assert-InstalledNativeComputer([string] $Token, [string] $Workspace) {
    # Only the disposable hosted release-runner may observe its own two
    # synthetic test windows. No customer desktop, production clipboard
    # contents, or ambient process list is used as the evidence source.
    if ($env:GITHUB_ACTIONS -cne 'true' -or $env:GITHUB_REF -cne 'refs/heads/rust-port' -or
        $env:RUNNER_ENVIRONMENT -cne 'github-hosted' -or $env:RUNNER_OS -cne 'Windows' -or
        $env:GITHUB_REPOSITORY -cne 'Kyne0328/rel-ai-chatgpt-web-harness' -or -not $exerciseEffects) {
        throw 'Native installed computer proof requires the isolated rust-port Windows runner.'
    }
    $ownerId = 'n' + [Guid]::NewGuid().ToString('N').Substring(0, 12)
    $scratch = Join-Path $env:RUNNER_TEMP ('relai-release-install-' + $ownerId)
    [void](New-Item -ItemType Directory -Path $scratch -ErrorAction Stop)
    $owner = @{ runId = $ownerId; testRoot = $scratch } | ConvertTo-Json -Compress
    [IO.File]::WriteAllText((Join-Path $scratch '.relai-installer-test-owner.json'),
        $owner, [Text.UTF8Encoding]::new($false))
    $ownedEnvironment = @{
        REL_AI_RELEASE_INSTALL_TEST = '1'
        REL_AI_INSTALLER_TEST_ISOLATED = '1'
        REL_AI_ALLOW_PRODUCTION_INSTALLER_TEST = '1'
        RELAI_NATIVE_INSTALLED_COMPUTER_TEST = '1'
        RELAI_NATIVE_INSTALLED_SCRATCH = $scratch
        RELAI_NATIVE_INSTALLED_TOKEN = $Token
        RELAI_NATIVE_INSTALLED_WORKSPACE = $Workspace
    }
    $previous = @{}
    foreach ($entry in $ownedEnvironment.GetEnumerator()) {
        $previous[$entry.Key] = [Environment]::GetEnvironmentVariable($entry.Key, 'Process')
        [Environment]::SetEnvironmentVariable($entry.Key, $entry.Value, 'Process')
    }
    try {
        & node (Join-Path $PSScriptRoot '../test/verify-native-installed-computer.mjs')
        if ($LASTEXITCODE -ne 0) {
            throw "The installed Rust Computer effects proof failed."
        }
    } finally {
        foreach ($key in $ownedEnvironment.Keys) {
            [Environment]::SetEnvironmentVariable($key, $previous[$key], 'Process')
        }
        # The synthetic test window fixture owns and destroys its HWNDs. We
        # own only this newly created runner-scoped scratch directory.
        if (Test-Path -LiteralPath $scratch -PathType Container) {
            Remove-Item -LiteralPath $scratch -Recurse -Force -ErrorAction Stop
        }
    }
}

function Wait-InstalledSetupButton($Process, [switch] $BringIntoView, [ref] $FailureReason) {
    $property = [System.Windows.Automation.AutomationElement]::NameProperty
    $condition = [System.Windows.Automation.PropertyCondition]::new($property, 'Start local service')
    $deadline = [Diagnostics.Stopwatch]::StartNew()
    $scrolled = $false
    $revealedHwnd = [IntPtr]::Zero
    $revealedPid = $null
    while ($deadline.Elapsed.TotalSeconds -lt 35) {
        if ($FailureReason) { $FailureReason.Value = 'no-window' }
        $Process.Refresh()
        if ($Process.HasExited) {
            if ($FailureReason) { $FailureReason.Value = 'desktop-exited' }
            throw "Pristine desktop exited: $($Process.ExitCode)."
        }
        $handle = $Process.MainWindowHandle
        if ($scrolled -and ($handle -ne $revealedHwnd -or $Process.Id -ne $revealedPid)) {
            if ($FailureReason) { $FailureReason.Value = 'originating-window-changed' }
            throw 'The Portable Start window changed after its control was revealed.'
        }
        if ($handle -ne [IntPtr]::Zero) {
            if ($FailureReason) { $FailureReason.Value = 'unverified-window' }
            try {
                $window = [System.Windows.Automation.AutomationElement]::FromHandle($handle)
                if ($scrolled -and (-not $window -or $window.Current.ProcessId -ne $revealedPid)) {
                    if ($FailureReason) { $FailureReason.Value = 'originating-window-changed' }
                    throw 'The revealed Portable Start window changed ownership.'
                }
                if ($window -and $window.Current.ProcessId -eq $Process.Id) {
                    $buttons = @($window.FindAll([System.Windows.Automation.TreeScope]::Descendants, $condition))
                    if ($FailureReason) { $FailureReason.Value = 'button-missing' }
                    if (-not $BringIntoView -or $buttons.Count -eq 1) {
                        foreach ($button in $buttons) {
                            $current = $button.Current
                            if ($current.ControlType -ne [System.Windows.Automation.ControlType]::Button -or -not $current.IsEnabled) {
                                if ($FailureReason) { $FailureReason.Value = 'button-not-enabled' }
                                continue
                            }
                            if ($current.IsOffscreen -or $current.BoundingRectangle.IsEmpty) {
                                if ($FailureReason) { $FailureReason.Value = 'button-offscreen' }
                                # Portable supports short work areas. Reveal this
                                # one verified control with the real UIA scroll
                                # pattern, but never invoke until it is visible.
                                if ($BringIntoView -and -not $scrolled) {
                                    $scroll = $null
                                    if ($button.TryGetCurrentPattern([System.Windows.Automation.ScrollItemPattern]::Pattern, [ref]$scroll)) {
                                        $revealedHwnd = $handle
                                        $revealedPid = $window.Current.ProcessId
                                        if ($Process.HasExited -or $revealedPid -ne $Process.Id) {
                                            if ($FailureReason) { $FailureReason.Value = 'originating-window-changed' }
                                            throw 'The owned Portable Start window changed before reveal.'
                                        }
                                        $scrolled = $true
                                        $scroll.ScrollIntoView()
                                    }
                                }
                                continue
                            }
                            $invoke = $null
                            if ($button.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern, [ref]$invoke)) {
                                if ($scrolled) {
                                    $Process.Refresh()
                                    if ($Process.HasExited -or $Process.Id -ne $revealedPid -or
                                        $Process.MainWindowHandle -ne $revealedHwnd -or $window.Current.ProcessId -ne $revealedPid) {
                                        if ($FailureReason) { $FailureReason.Value = 'originating-window-changed' }
                                        throw 'The revealed Portable Start window changed before its control was acquired.'
                                    }
                                }
                                return $invoke
                            }
                            if ($FailureReason) { $FailureReason.Value = 'invoke-unavailable' }
                        }
                    } elseif ($buttons.Count -gt 1 -and $FailureReason) {
                        $FailureReason.Value = 'button-ambiguous'
                    }
                }
            } catch [System.Windows.Automation.ElementNotAvailableException] { }
        }
        Start-Sleep -Milliseconds 200
    }
    throw 'The pristine installed dashboard did not expose an enabled Start local service action.'
}

function Assert-PristineServiceCredentials([string] $Path) {
    $file = Get-Item -LiteralPath $Path -Force
    if ($file.PSIsContainer -or ($file.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw 'Fresh credentials did not resolve to a regular package-owned profile file.'
    }
    $identity = [Security.Principal.WindowsIdentity]::GetCurrent()
    try {
        $acl = Get-Acl -LiteralPath $file.FullName
        $sidType = [Security.Principal.SecurityIdentifier]
        $ownerSid = $identity.User.Value
        if ($acl.GetOwner($sidType).Value -ne $ownerSid -or -not $acl.AreAccessRulesProtected) {
            throw 'The fresh bearer file does not have an explicit private DACL owned by the installed app user.'
        }
        $safeSids = @($ownerSid, 'S-1-5-18', 'S-1-5-32-544')
        $publicAllow = @($acl.GetAccessRules($true, $true, $sidType) | Where-Object {
            $_.AccessControlType -eq [Security.AccessControl.AccessControlType]::Allow -and
            $_.IdentityReference.Value -notin $safeSids
        })
        if ($publicAllow.Count -ne 0) { throw 'The fresh bearer file grants access outside the private profile.' }
    } finally { $identity.Dispose() }
}

function Assert-InstalledPristineService([string] $Exe, [string] $Node, [string] $Entry, [string] $WorkRoot) {
    $pristine = Join-Path $WorkRoot ('pristine-' + [Guid]::NewGuid().ToString('N'))
    [void][IO.Directory]::CreateDirectory($pristine)
    $pristineState = Join-Path $pristine '.rel-ai-mcp'
    $pristineConfig = Join-Path $pristineState 'config.json'
    $pristineEnv = Join-Path $pristineState '.env'
    $pristineProfile = Join-Path $pristineState 'connection.json'
    $profileFiles = @($pristineConfig, $pristineEnv, $pristineProfile)
    $startup = [Diagnostics.ProcessStartInfo]::new($Exe)
    $startup.WorkingDirectory = $pristine
    $startup.UseShellExecute = $false
    foreach ($key in @($startup.EnvironmentVariables.Keys)) {
        if ($key -match '^(REL_AI_|WEBVIEW2_|NODE_)') { $startup.EnvironmentVariables.Remove([string]$key) }
    }
    $startup.EnvironmentVariables['REL_AI_MCP_CONFIG'] = $pristineConfig
    $startup.EnvironmentVariables['REL_AI_MCP_STATE_DIR'] = $pristineState
    $startup.EnvironmentVariables['WEBVIEW2_USER_DATA_FOLDER'] = Join-Path $pristine 'webview'
    $startup.EnvironmentVariables['WEBVIEW2_RELEASE_CHANNELS'] = '0'
    $startup.EnvironmentVariables['WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS'] = '--force-renderer-accessibility'
    if (-not (Test-LocalPortClosed $servicePort)) { throw 'The pristine fixture did not start with a closed local port.' }
    $desktop = [Diagnostics.Process]::Start($startup)
    try {
        $button = Wait-InstalledSetupButton $desktop
        if (@($profileFiles | Where-Object { Test-Path -LiteralPath $_ }).Count -ne 0 -or
            -not (Test-LocalPortClosed $servicePort)) {
            throw 'Pristine local setup wrote profile files or opened a listener before explicit Start.'
        }
        $button.Invoke()
        $deadline = [Diagnostics.Stopwatch]::StartNew()
        while (-not (Test-Path -LiteralPath $pristineProfile -PathType Leaf)) {
            if ($desktop.HasExited -or $deadline.Elapsed.TotalSeconds -ge 25) {
                throw 'Explicit Start did not create a fresh local connector profile.'
            }
            Start-Sleep -Milliseconds 150
        }
        foreach ($path in $profileFiles) {
            $info = Get-Item -LiteralPath $path -Force
            if ($info.PSIsContainer -or ($info.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
                throw 'Explicit Start did not create regular profile files.'
            }
        }
        Assert-PristineServiceCredentials $pristineEnv
        $record = Get-Content -LiteralPath $pristineProfile -Raw | ConvertFrom-Json
        if ($record.host -cne '127.0.0.1' -or $record.port -ne $servicePort -or $record.tunnelId -or
            $record.tunnelProvider -cne 'openai-secure-mcp' -or
            -not [string]::Equals((Normalize-InstalledServicePath $record.configPath), $pristineConfig,
                [StringComparison]::OrdinalIgnoreCase)) {
            throw 'First-run setup did not publish the expected local-only connector profile.'
        }
        $credentials = Get-Content -LiteralPath $pristineEnv -Raw
        $localBearer = [regex]::Match($credentials, '(?m)^REL_AI_MCP_TOKEN="?([A-Za-z0-9_-]{43})"?\r?$')
        if (-not $localBearer.Success -or $credentials -notmatch '(?m)^REL_AI_MCP_LOCAL_ONLY=1\r?$') {
            throw 'First-run setup did not create a private local-only bearer.'
        }
        $before = @($profileFiles | ForEach-Object { Get-Sha $_ })
        Assert-InstalledNativeService $desktop.Id $Node $Entry $localBearer.Groups[1].Value
        if (-not $desktop.CloseMainWindow() -or -not $desktop.WaitForExit(15000) -or $desktop.ExitCode -ne 0) {
            throw 'The pristine installed desktop did not close normally.'
        }
        Wait-InstalledServiceStopped $desktop.Id $Node
        $after = @($profileFiles | ForEach-Object { Get-Sha $_ })
        if (@(Compare-Object -ReferenceObject $before -DifferenceObject $after -SyncWindow 0).Count -ne 0) {
            throw 'Authenticated discovery or normal close changed the fresh profile.'
        }
        Write-Host 'RELAI_WINDOWS_INSTALLED_PRISTINE_LOCAL_SETUP=explicit-start private-bearer authorized-discover exit0 port-released'
    } finally {
        if (-not $desktop.HasExited) { $desktop.Kill(); [void]$desktop.WaitForExit(5000) }
        $desktop.Dispose()
    }
}

Assert-CleanX64Binary $Binary
Assert-CleanX64Binary $McpBinary
$appConfig = Get-Content -LiteralPath (Join-Path $root 'crates/relai-desktop/tauri.conf.json') -Raw | ConvertFrom-Json
$version = $appConfig.version
if ($appConfig.identifier -cne 'com.relai.mcp') { throw 'Unexpected native app identifier.' }
if ($version -notmatch '^[0-9]+\.[0-9]+\.[0-9]+$') { throw 'Unexpected native app package version.' }
if ($ReleaseInput) {
    $manifest = Get-Content -LiteralPath (Join-Path $root 'release-manifest.json') -Raw | ConvertFrom-Json
    if ($manifest.applicationVersion -cne $version -or $appConfig.productName -cne 'Rel.AI MCP') {
        throw 'The release version or desktop identity differs from the canonical release inputs.'
    }
    $installer = Join-Path $Work "Rel.AI-MCP-Setup-$version.exe"
}

if ($nativePredecessor) {
    $fixtureRepo = 'Kyne0328/rel-ai-chatgpt-web-harness'
    if ($version -cne '1.4.0' -or $env:GITHUB_ACTIONS -cne 'true' -or
        $env:RUNNER_ENVIRONMENT -cne 'github-hosted' -or $env:RUNNER_OS -cne 'Windows' -or
        $env:GITHUB_REPOSITORY -cne $fixtureRepo -or $env:GITHUB_EVENT_NAME -cne 'push' -or
        $env:GITHUB_REF -cne 'refs/heads/rust-port' -or
        $env:GITHUB_WORKFLOW_REF -cne "$fixtureRepo/.github/workflows/rust-native-desktop-windows-upgrade.yml@refs/heads/rust-port" -or
        [IO.Path]::GetFullPath($NativePredecessorDirectory) -cne (Join-Path $env:RUNNER_TEMP 'relai-native-predecessor-input')) {
        throw 'Only the exact disposable native 1.4.0 hosted job may use this predecessor.'
    }
    Assert-ExecutableProductVersion $Binary $version
    $priorRoot = Get-Item -LiteralPath $NativePredecessorDirectory -Force -ErrorAction Stop
    if (-not $priorRoot.PSIsContainer -or ($priorRoot.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw 'Native predecessor inputs must be in the verified work directory.'
    }
    $priorInputs = @(Get-ChildItem -LiteralPath $priorRoot.FullName -Force)
    if (Compare-Object -CaseSensitive ($priorInputs.Name | Sort-Object) @(
        'installed-fresh-proof.json', 'native-migration-inventory.json', 'Rel.AI-MCP-Setup-1.3.65535.exe')) {
        throw 'The installed native predecessor input set is incomplete.'
    }
    if (@($priorInputs | Where-Object { $_.PSIsContainer -or
        ($_.Attributes -band [IO.FileAttributes]::ReparsePoint) }).Count -ne 0) {
        throw 'The predecessor input files must be ordinary.'
    }
    $priorProofPath = Join-Path $priorRoot.FullName 'installed-fresh-proof.json'
    $priorInventory = Join-Path $priorRoot.FullName 'native-migration-inventory.json'
    $priorInstaller = Join-Path $priorRoot.FullName 'Rel.AI-MCP-Setup-1.3.65535.exe'
    if ((Get-Item -LiteralPath $priorProofPath).Length -gt 4096) { throw 'Predecessor proof too large.' }
    $priorProof = [IO.File]::ReadAllText($priorProofPath) | ConvertFrom-Json
    if ($priorProof.schema -cne 'relai-windows-fresh-proof-v2' -or $priorProof.sourceSha -cne $env:GITHUB_SHA -or
        $priorProof.runId -cne $env:GITHUB_RUN_ID -or $priorProof.runAttempt -cne $env:GITHUB_RUN_ATTEMPT -or
        $priorProof.version -cne '1.3.65535' -or $priorProof.installIdentity -cne 'com.relai.mcp' -or
        $priorProof.registration -cne 'hkcu-known-folder-shortcuts-quoted-native-uninstaller-no-quiet' -or
        $priorProof.fixtureScope -cne 'disposable-native-predecessor-not-a-release' -or
        $priorProof.profileFixture -cne 'preserved' -or $priorProof.nativeUninstall -cne 'verified' -or
        (Get-Sha $priorInventory) -cne $priorProof.inventorySha256 -or
        (Get-Sha $priorInstaller) -cne $priorProof.installerSha256) {
        throw 'The native predecessor is not the verified same-run fixture.'
    }
    Assert-ExecutableProductVersion $priorInstaller $priorProof.version -NativeInstallerSha $priorProof.installerSha256
}
$currentStockInventorySha = $null
if ($CurrentStockInventory -or $currentLifecycle) {
    if ([version]$version -le [version]'1.3.0') {
        throw 'A native replacement for published Electron 1.3.0 must have a strictly newer canonical version.'
    }
    Assert-ExecutableProductVersion $Binary $version
    $currentManifest = Get-Content -LiteralPath (Join-Path $root 'vendor/windows-stock/electron-1.3.0-inventory-manifest.json') -Raw | ConvertFrom-Json
    $currentStockInventorySha = $currentManifest.inventory.jsonSha256
    if ($currentStockInventorySha -cne 'e22524ff7a0c64b6f80bfddd04a9210f4f9ce0b7677669561e07fd4d114693e1') {
        throw 'Current stock inventory does not match the first-party audited receipt.'
    }
}

function Convert-ToNsisPath([string] $Relative) {
    ($Relative -replace '/', '\').Replace('$', '$$').Replace('"', '$\"')
}

function Write-ResourceCleanupInclude([string] $Stage, [string] $Output) {
    # The stager's receipt is the ownership boundary.  Do not turn an
    # incidental file found in the staging directory into an uninstall
    # instruction.  Verify-ResourceStage has already checked that this
    # receipt is complete and that every listed path is a regular file.
    $receiptPath = Join-Path $Stage 'relai-service-runtime.json'
    if (-not (Test-Path -LiteralPath $receiptPath -PathType Leaf)) {
        throw 'The staged Windows service resource receipt is missing.'
    }
    $receipt = Get-Content -LiteralPath $receiptPath -Raw | ConvertFrom-Json
    $files = @($receipt.files | ForEach-Object { [string]$_.path }) + 'relai-service-runtime.json'
    if ($files.Count -eq 0) { throw 'The staged Windows service resource receipt has no files.' }
    $directorySet = [Collections.Generic.HashSet[string]]::new([StringComparer]::OrdinalIgnoreCase)
    [void]$directorySet.Add('')
    foreach ($relativeFile in $files) {
        $normalized = ($relativeFile -replace '/', '\').TrimStart([char[]]'\/')
        $parts = $normalized -split '\\'
        for ($index = 0; $index -lt ($parts.Count - 1); $index++) {
            [void]$directorySet.Add(($parts[0..$index] -join '\'))
        }
    }
    $directoryRows = @($directorySet | ForEach-Object {
        $relative = [string]$_
        $full = if ($relative) { Join-Path $Stage $relative } else { $Stage }
        $item = Get-Item -LiteralPath $full -Force -ErrorAction Stop
        if (-not $item.PSIsContainer -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            throw "The staged cleanup directory is not a regular directory: $relative"
        }
        $depth = 0
        if ($relative) { $depth = ($relative -split '\\').Count }
        [PSCustomObject]@{ Relative = $relative; Depth = $depth }
    } | Sort-Object -Property Depth, Relative)
    $fileRows = @($files | Sort-Object)
    $lines = [Collections.Generic.List[string]]::new()
    $lines.Add('; Generated from the verified Windows service resource receipt. Do not edit.')
    $lines.Add('!macro RemoveNativeResources')
    # Pin every receipt-owned directory top-down before deleting any file.
    # The NSIS stack retains each handle, so an ancestor cannot be renamed or
    # replaced with a junction while the receipt-owned files are removed.
    foreach ($row in $directoryRows) {
        $relative = if ($row.Relative) { '\' + (Convert-ToNsisPath $row.Relative) } else { '' }
        # NSIS exposes only $R0..$R9.  $R8/$R9 are held for the install root
        # and MCP directory, so reuse the uninstaller's free $R7 slot here.
        $lines.Add(('  !insertmacro PinUninstallDirectory "$INSTDIR\resources{0}" "$R7"' -f $relative))
        $lines.Add('  Push $R7')
    }
    foreach ($file in $fileRows) {
        $relative = Convert-ToNsisPath $file
        $lines.Add(('  Delete "$INSTDIR\resources\{0}"' -f $relative))
    }
    # Pop in the exact reverse of the top-down preflight.  Close only the
    # directory being removed, then use non-recursive RMDir; all ancestors
    # remain pinned until their own reverse-order turn.
    for ($index = $directoryRows.Count - 1; $index -ge 0; $index--) {
        $row = $directoryRows[$index]
        $relative = if ($row.Relative) { '\' + (Convert-ToNsisPath $row.Relative) } else { '' }
        $lines.Add('  Pop $R7')
        $lines.Add("  System::Call 'kernel32::CloseHandle(p `$R7)'")
        $lines.Add(('  RMDir "$INSTDIR\resources{0}"' -f $relative))
    }
    $lines.Add('!macroend')
    [IO.File]::WriteAllLines($Output, $lines)
}

if ($Mode -eq 'Package') {
    if (Test-Path -LiteralPath $Work) { throw 'Use a fresh output directory.' }
    $payload = Join-Path $Work 'payload'
    [IO.Directory]::CreateDirectory($payload) | Out-Null
    if ($VerifiedResourceStage) {
        $stageItem = Get-Item -LiteralPath $VerifiedResourceStage -Force
        if (-not $stageItem.PSIsContainer -or ($stageItem.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            throw 'The verified resource stage must be a real directory.'
        }
        $resourceStage = $stageItem.FullName
    } else {
        Stage-ResourcePayload $resourceStage
    }
    # Revalidate every source resource and its receipt, even when the same
    # hosted job has already constructed a candidate from this stage.
    Add-StagedResourceFiles $paths $resourceStage
    $cleanupInclude = Join-Path $Work 'resources-cleanup.nsh'
    Write-ResourceCleanupInclude $resourceStage $cleanupInclude
    foreach ($entry in $paths.GetEnumerator()) {
        $destination = Join-Path $payload $entry.Key
        [IO.Directory]::CreateDirectory((Split-Path $destination -Parent)) | Out-Null
        Copy-Item -LiteralPath $entry.Value -Destination $destination
    }
    Copy-Item -LiteralPath (Join-Path $assets 'favicon.ico') -Destination $payload
    $nsis = Join-Path ([Environment]::GetEnvironmentVariable('ProgramFiles(x86)')) 'NSIS/makensis.exe'
    $recipe = Join-Path $root 'crates/relai-desktop/packaging/windows/candidate.nsi'
    $arguments = @('/WX', '/V3', "/DPAYLOAD_DIR=$payload", "/DAPP_VERSION=$version",
        "/DCANDIDATE_EXE=$installer", "/DRESOURCE_CLEANUP=$cleanupInclude")
    if ($ReleaseInput) { $arguments += '/DRELAI_RELEASE_INPUT' }
    $migrationMembers = @{}
    if ($migration) {
        Assert-CleanX64Binary $MigrationHelper
        $manifest = Get-Content -LiteralPath (Join-Path $root 'vendor/windows-stock/manifest.json') -Raw | ConvertFrom-Json
        if ((Get-Sha $MigrationInventory) -cne $manifest.inventory.jsonSha256) {
            throw 'The migration inventory differs from the pinned offline receipt.'
        }
        $packagedUninstaller = Join-Path $payload $uninstallExecutable
        $uninstallerGenerator = Join-Path $Work 'build-native-uninstaller.exe'
        $generatorArguments = @('/WX', '/V3', '/DRELAI_RELEASE_INPUT', "/DPAYLOAD_DIR=$payload",
            "/DAPP_VERSION=$version", "/DCANDIDATE_EXE=$uninstallerGenerator", "/DRESOURCE_CLEANUP=$cleanupInclude",
            "/DRELAI_UNINSTALLER_OUTPUT=$packagedUninstaller")
        & $nsis @generatorArguments $recipe
        if ($LASTEXITCODE -ne 0 -or -not (Test-Path -LiteralPath $uninstallerGenerator -PathType Leaf)) {
            throw 'The pinned compiler did not produce the native uninstaller generator.'
        }
        Invoke-InstallerProcess $uninstallerGenerator
        if (-not (Test-Path -LiteralPath $packagedUninstaller -PathType Leaf)) {
            throw 'The compiler-generated native uninstaller was not materialized.'
        }
        $paths[$uninstallExecutable] = $packagedUninstaller
        $nativeReceipt = Join-Path $Work 'native-migration-inventory.json'
        $receiptHash = & (Get-NodeCommand) (Join-Path $PSScriptRoot 'write-windows-native-inventory.mjs') $payload $nativeReceipt
        if ($LASTEXITCODE -ne 0 -or $receiptHash -cnotmatch '^[0-9a-f]{64}$' -or
            (Get-Sha $nativeReceipt) -cne $receiptHash) { throw 'The native migration receipt could not be verified.' }
        $migrationMembers['$PLUGINSDIR\relai-windows-migration.exe'] = $MigrationHelper
        $migrationMembers['$PLUGINSDIR\relai-stock-inventory.json'] = $MigrationInventory
        $migrationMembers['$PLUGINSDIR\relai-native-inventory.json'] = $nativeReceipt
        if ($CurrentStockInventory) {
            $current = Get-Item -LiteralPath $CurrentStockInventory -Force
            if ($current.PSIsContainer -or ($current.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
                $current.Length -ne $currentManifest.inventory.jsonBytes -or
                (Get-Sha $current.FullName) -cne $currentStockInventorySha) {
                throw 'Current stock inventory failed the pinned exact-file check.'
            }
            $migrationMembers['$PLUGINSDIR\relai-stock-current-inventory.json'] = $current.FullName
            $arguments += "/DRELAI_MIGRATION_CURRENT_INVENTORY=$($current.FullName)"
        }
        if ($nativePredecessor) {
            $migrationMembers['$PLUGINSDIR\relai-native-predecessor-fixture.json'] = $priorInventory
            $arguments += "/DRELAI_NATIVE_PREDECESSOR_FIXTURE=$priorInventory"
        }
        $arguments += @('/DRELAI_MIGRATION_HELPER', "/DRELAI_MIGRATION_HELPER_BINARY=$MigrationHelper",
                       "/DRELAI_MIGRATION_INVENTORY=$MigrationInventory", "/DRELAI_MIGRATION_UNINSTALLER=$packagedUninstaller",
                       "/DRELAI_NATIVE_INVENTORY=$nativeReceipt", "/DRELAI_NATIVE_INVENTORY_SHA256=$receiptHash")
    }
    & $nsis @arguments $recipe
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
    if (-not $migration) { $archivePaths = @($archivePaths | Where-Object { $_ -ne $uninstallExecutable }) }
    # Only the checksum-pinned NSIS compiler's own temporary guard DLL is
    # accepted as an engine member. It is not an installed payload.
    $engineMember = '$PLUGINSDIR\System.dll'
    $engineCompilerFile = Join-Path (Split-Path $nsis -Parent) 'Plugins/x86-unicode/System.dll'
    $archiveAllowlist = @($paths.Keys) + $engineMember + @($migrationMembers.Keys)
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
        if (-not $migration -and $relative -eq $uninstallExecutable) { continue }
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
    foreach ($entry in $migrationMembers.GetEnumerator()) {
        if (-not $expanded.ContainsKey($entry.Key) -or (Get-Sha $expanded[$entry.Key]) -cne (Get-Sha $entry.Value)) {
            throw 'Temporary Windows migration input differs from the verified build input.'
        }
    }
    $engineHash = Get-Sha $engineCompilerFile
    if ((Get-Sha $expanded[$engineMember]) -ne $engineHash) {
        throw 'Temporary NSIS guard plugin differs from the pinned compiler input.'
    }
    Write-Host "RELAI_WINDOWS_ARCHIVE_COMPILER_ONLY_SYSTEM_DLL_SHA256=$engineHash"
    $archiveSha = Get-Sha $installer
    if ($ReleaseInput) {
        Assert-ExecutableProductVersion $installer $version -NativeInstallerSha $archiveSha
        Write-Host "RELAI_WINDOWS_NATIVE_NSIS_IMAGE=sha256=$archiveSha native-per-user-role"
    }
    [IO.File]::WriteAllLines((Join-Path $Work 'sha256.txt'), @((Get-Sha $Binary), (Get-Sha $McpBinary), $archiveSha))
    Write-Host "RELAI_WINDOWS_INSTALLER_ARCHIVE_VERIFIED=$archiveSha"
    if ($migration) {
        $uninstallerHash = Get-Sha $packagedUninstaller
        [IO.File]::WriteAllText((Join-Path $Work 'migration-archive-verified'), $uninstallerHash)
        if ($CurrentStockInventory) {
            [IO.File]::WriteAllText((Join-Path $Work 'migration-current-archive-verified'), $currentStockInventorySha)
            [IO.File]::WriteAllText((Join-Path $Work 'migration-native-inventory-verified'), $receiptHash)
        }
        Write-Host "RELAI_WINDOWS_MIGRATION_INSTALLER_ARCHIVE_VERIFIED=version=$version inventory=exact helper=exact"
    } elseif ($ReleaseInput) {
        Write-Host "RELAI_WINDOWS_RELEASE_INPUT_VERIFIED=per-user identity=com.relai.mcp version=$version pack-only upgrade=unverified"
    }
    return
}

if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or
    $env:RUNNER_OS -ne 'Windows') {
    throw 'Installed UI testing requires the disposable interactive hosted Windows runner.'
}
if ($upgrade -or $releaseFresh) {
    $repo = 'Kyne0328/rel-ai-chatgpt-web-harness'
    $proofRef = "$repo/.github/workflows/rust-native-desktop-windows-upgrade.yml@refs/heads/rust-port"
    if ($env:GITHUB_REF -cne 'refs/heads/rust-port' -or $env:GITHUB_REPOSITORY -cne $repo -or
        $env:GITHUB_WORKFLOW_REF -cne $proofRef -or $env:GITHUB_EVENT_NAME -cnotin @('push', 'workflow_dispatch')) {
        throw 'Release-input installation proof requires its exact first-party disposable Windows workflow.'
    }
    if ($stockReopenEffects) {
        $identity = [Security.Principal.WindowsIdentity]::GetCurrent()
        try {
            if (-not $identity.User.Equals($identity.Owner)) {
                throw 'Stock NSIS Settings proof requires user-default object creation on the hosted fixture.'
            }
        } finally { $identity.Dispose() }
    }
    $proof = Get-Item -LiteralPath (Join-Path $Work 'migration-archive-verified') -Force
    if ($proof.PSIsContainer -or ($proof.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw 'The migration archive proof must be a regular file.'
    }
    $uninstallerHash = [IO.File]::ReadAllText($proof.FullName)
    if ($uninstallerHash -cnotmatch '^[0-9a-f]{64}$') { throw 'The migration archive proof is malformed.' }
}
if ($currentLifecycle) {
    $proof = Get-Item -LiteralPath (Join-Path $Work 'migration-current-archive-verified') -Force
    if ($proof.PSIsContainer -or ($proof.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
        [IO.File]::ReadAllText($proof.FullName) -cne $currentStockInventorySha) {
        throw 'The tested release archive is not verified for current Electron 1.3.0.'
    }
}
if ($currentLifecycle) {
    $archive = Get-Item -LiteralPath $installer -Force
    if ($archive.PSIsContainer -or ($archive.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw 'The verified installer must be a regular file.'
    }
}
$archiveReceipt = Get-Item -LiteralPath (Join-Path $Work 'sha256.txt') -Force
if ($archiveReceipt.PSIsContainer -or ($archiveReceipt.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
    $archiveReceipt.Length -gt 4096) {
    throw 'The verified archive digest receipt must be a small regular file.'
}
# Get-Content adds provider metadata that ConvertTo-Json would serialize.
$recorded = [IO.File]::ReadAllLines($archiveReceipt.FullName)
if ($recorded.Count -ne 3 -or ($recorded -cnotmatch '^[0-9a-f]{64}$') -or
    $recorded[0] -cne (Get-Sha $Binary) -or $recorded[1] -cne (Get-Sha $McpBinary) -or
    $recorded[2] -cne (Get-Sha $installer)) {
    throw 'Installer or input executable changed after package verification.'
}
if ($ReleaseInput) {
    Assert-ExecutableProductVersion $installer $version -NativeInstallerSha $recorded[2]
}
if ($currentLifecycle) {
    if ($env:GITHUB_SHA -cnotmatch '^[0-9a-f]{40}$' -or $env:GITHUB_RUN_ID -cnotmatch '^[0-9]+$' -or
        $env:GITHUB_RUN_ATTEMPT -cnotmatch '^[1-9][0-9]*$') {
        throw 'The current native lifecycle proof requires an exact hosted commit, run and attempt.'
    }
    $nativeInventorySha = Get-VerifiedNativeInventorySha $Work
    $freshProofPath = Join-Path $Work 'installed-fresh-proof.json'
    # Fixed fixture facts only; never serialize registry values, profile data
    # or runner paths. The paired upgrade compares this exact receipt.
    $freshProof = [ordered]@{
        schema = 'relai-windows-fresh-proof-v2'
        sourceSha = $env:GITHUB_SHA
        runId = $env:GITHUB_RUN_ID
        runAttempt = $env:GITHUB_RUN_ATTEMPT
        version = $version
        installIdentity = $appConfig.identifier
        installerSha256 = $recorded[2]
        desktopSha256 = $recorded[0]
        mcpSha256 = $recorded[1]
        uninstallerSha256 = $uninstallerHash
        inventorySha256 = $nativeInventorySha
        fixtureScope = 'disposable-native-predecessor-not-a-release'
        registration = 'hkcu-known-folder-shortcuts-quoted-native-uninstaller-no-quiet'
        invocation = '/S'
        profileFixture = 'preserved'
        nativeUninstall = 'verified'
    }
    if ($releaseFresh) {
        if (Test-Path -LiteralPath $freshProofPath) { throw 'The fresh native lifecycle proof must not exist yet.' }
    } else {
        Assert-FreshReleaseProof $freshProofPath $freshProof
    }
}
Add-StagedResourceFiles $paths $resourceStage
Assert-Evergreen
$localAppData = [Environment]::GetFolderPath('LocalApplicationData')
$install = if ($ReleaseInput) { Join-Path $localAppData 'Programs\Rel.AI MCP' } else { Join-Path $localAppData $name }
# The subsequent migration must still observe the normal default WebView path.
$defaultWebview = Join-Path $localAppData $appConfig.identifier
$link = Join-Path ([Environment]::GetFolderPath('Programs')) "$name.lnk"
$desktopLink = Join-Path ([Environment]::GetFolderPath('DesktopDirectory')) "$name.lnk"
$exactExe = Join-Path $install $mainExecutable
$exactMcp = Join-Path $install 'mcp/relai-mcp.exe'
$registrationBefore = Get-RegistrationState
if ($ReleaseInput -and (Test-Path -LiteralPath $compatKey)) { throw 'The stock compatibility registry key is not clean.' }
if ($releaseFresh) {
    foreach ($existing in @($desktopLink, "$install.native-stage", "$install.electron-backup")) {
        if (Test-Path -LiteralPath $existing) { throw 'The runner already has stock-identity Windows package paths.' }
    }
}
if ((Test-Path -LiteralPath $defaultWebview) -or
    $null -ne (Get-Item -LiteralPath $defaultWebview -Force -ErrorAction SilentlyContinue)) {
    throw 'The runner already has a default WebView directory or redirect.'
}
$roamingAppData = [Environment]::GetFolderPath('ApplicationData')
$roamingProfiles = [ordered]@{
    'native-roaming-profile' = (Join-Path $roamingAppData 'com.relai.mcp')
    'stock-roaming-profile' = (Join-Path $roamingAppData 'Rel.AI MCP')
}
$guardedEntries = [ordered]@{
    'install-root' = $install
    'start-menu-shortcut' = $link
    'uninstall-registration' = $key
    'native-roaming-profile' = $roamingProfiles['native-roaming-profile']
    'stock-roaming-profile' = $roamingProfiles['stock-roaming-profile']
    'default-connector-profile' = (Join-Path ([Environment]::GetFolderPath('UserProfile')) '.rel-ai-mcp')
}
Assert-GuardedInstallerEntriesAbsent $guardedEntries 'install-preflight'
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
$webview = if ($releaseFresh) { Join-Path $homeDir 'fresh-webview' } else { $defaultWebview }
$state = Join-Path $homeDir 'state'
$project = Join-Path $homeDir 'project'
$config = Join-Path $state 'config.json'
$envFile = Join-Path $state '.env'
$connectionProfile = Join-Path $state 'connection.json'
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
    # The process override selects the service state, but auditLogPath is
    # normalized from the saved config. Keep those writes inside this fixture.
    $fixtureData = @{ version = 7; stateDir = $state; workspaces = $workspaceEntries }
    if ($exerciseEffects) {
        # Disposable CI-only owner consent; the installed product remains off by default.
        $fixtureData.computerControl = @{ enabled = $true; approvedApps = @() }
    }
    $fixture = $fixtureData | ConvertTo-Json -Depth 5 -Compress
    [IO.File]::WriteAllText($config, $fixture, [Text.UTF8Encoding]::new($false))
    $tokenBytes = New-Object byte[] 32
    $random = [Security.Cryptography.RandomNumberGenerator]::Create()
    try { $random.GetBytes($tokenBytes) } finally { $random.Dispose() }
    $token = [BitConverter]::ToString($tokenBytes).Replace('-', '').ToLowerInvariant()
    [IO.File]::WriteAllText($envFile, "REL_AI_MCP_TOKEN=$token`r`nREL_AI_MCP_LOCAL_ONLY=1`r`n", [Text.UTF8Encoding]::new($false))
    $profileInputs = @($state, $config, $envFile)
    if ($upgrade) {
        $record = [ordered]@{host = '127.0.0.1'; port = 3333; tunnelId = ''; tunnelProvider = 'openai-secure-mcp'; configPath = $config}
        [IO.File]::WriteAllText($connectionProfile, ($record | ConvertTo-Json -Compress), [Text.UTF8Encoding]::new($false))
        $profileInputs += $connectionProfile
    }
    foreach ($file in $profileInputs) {
        $acl = Get-Acl -LiteralPath $file
        $acl.SetOwner($owner)
        Set-Acl -LiteralPath $file -AclObject $acl
    }
} finally { $identity.Dispose() }
$configHash = Get-Sha $config
$envHash = Get-Sha $envFile
$connectionProfileExisted = Test-Path -LiteralPath $connectionProfile -PathType Leaf
$connectionProfileHash = if ($connectionProfileExisted) { Get-Sha $connectionProfile } else { $null }
$mcpCwd = Join-Path $homeDir 'mcp-cwd'
$grantedFile = Join-Path $project 'owned.txt'
$decoyFile = Join-Path $mcpCwd 'owned.txt'
[IO.Directory]::CreateDirectory($mcpCwd) | Out-Null
$utf8 = [Text.UTF8Encoding]::new($false)
[IO.File]::WriteAllText($grantedFile, "header`r`nexact installed file line`r`n", $utf8)
[IO.File]::WriteAllText((Join-Path $project 'ungranted.txt'), 'synthetic and not granted', $utf8)
[IO.File]::WriteAllText($decoyFile, 'unrelated cwd decoy', $utf8)

function Write-InstalledDuplicateWindowEvidence(
    [ValidateSet('primary', 'duplicate')][string] $Role,
    [uint32] $ProcessId,
    [IntPtr[]] $Windows
) {
    $count = if ($Windows.Length -gt 3) { '4plus' } else { $Windows.Length }
    for ($i = 0; $i -lt [Math]::Min($Windows.Length, 3); $i++) {
        $facts = try { [RelaiInstalledWindow]::DescribeExtraWindow($Windows[$i], $ProcessId) }
                 catch { 'owner=unknown metadata=unavailable' }
        Write-Host "RELAI_WINDOWS_INSTALLED_DUPLICATE_WINDOW=role=$Role count=$count sample=$($i + 1) $facts"
    }
}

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
            $primaryExtra = @($currentWindows | Where-Object { $_ -notin $baselineWindows })
            if ($primaryExtra.Count -ne 0) {
                Write-InstalledDuplicateWindowEvidence 'primary' $Primary.Id $primaryExtra
                throw 'Duplicate launch introduced an additional primary-process top-level window.'
            }
            if (-not $duplicate.HasExited) {
                $duplicateWindows = @([RelaiInstalledWindow]::VisibleUnownedWindows($duplicate.Id))
                if ($duplicateWindows.Count -ne 0) {
                    Write-InstalledDuplicateWindowEvidence 'duplicate' $duplicate.Id $duplicateWindows
                    throw 'Duplicate launch created a second-process installed top-level window.'
                }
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
using System.Text;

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
    // Called only after the strict enumeration has already found a failure.
    // These bounded categories never influence membership or accept a window.
    [StructLayout(LayoutKind.Sequential)]
    private struct DiagnosticRect {
        public int Left, Top, Right, Bottom;
        public string Extent(bool known) {
            return !known ? "unknown" : Right == Left && Bottom == Top ? "zero" : "nonzero";
        }
    }

    [DllImport("user32.dll", CharSet = CharSet.Unicode, ExactSpelling = true)]
    private static extern int GetClassNameW(IntPtr window, StringBuilder buffer, int length);

    [DllImport("user32.dll", ExactSpelling = true, SetLastError = true)]
    private static extern int GetWindowLongW(IntPtr window, int index);

    [DllImport("user32.dll")]
    private static extern bool GetWindowRect(IntPtr window, out DiagnosticRect rect);

    [DllImport("user32.dll")]
    private static extern bool GetClientRect(IntPtr window, out DiagnosticRect rect);

    [DllImport("kernel32.dll")]
    private static extern void SetLastError(uint error);

    [DllImport("user32.dll", CharSet = CharSet.Unicode, ExactSpelling = true, SetLastError = true)]
    private static extern int GetWindowTextLengthW(IntPtr window);

    private static string DiagnosticStyle(IntPtr window, int index) {
        SetLastError(0);
        uint style = unchecked((uint)GetWindowLongW(window, index));
        int error = Marshal.GetLastWin32Error();
        if (style == 0 && error != 0) { return "unknown"; }
        if (index == -20) { // GWL_EXSTYLE
            if (style == 0x080800A0) { return "tao-requested"; }
            if ((style & 0x00080080) == 0x00080080) { return "layered-tool"; }
        } else { // GWL_STYLE
            if (style == 0x90000000) { return "tao-requested"; }
            if ((style & 0x00C00000) == 0x00C00000) { return "captioned"; }
            if ((style & 0x90000000) == 0x90000000) { return "visible-popup-other"; }
        }
        return "other";
    }

    public static string DescribeExtraWindow(IntPtr window, uint processId) {
        uint owner;
        uint thread = GetWindowThreadProcessId(window, out owner);
        if (thread == 0) { return "owner=gone metadata=unavailable"; }
        if (owner != processId) { return "owner=other metadata=unavailable"; }

        var windowClass = new StringBuilder(64);
        int classLength = GetClassNameW(window, windowClass, windowClass.Capacity);
        string category = classLength == 0 || classLength >= windowClass.Capacity - 1 ? "unknown" :
            String.Equals(windowClass.ToString(), "Tao Thread Event Target", StringComparison.Ordinal) ?
                "tao-event-target" : "other";
        DiagnosticRect outer, client;
        bool outerKnown = GetWindowRect(window, out outer);
        bool clientKnown = GetClientRect(window, out client);
        string style = DiagnosticStyle(window, -16);
        string extendedStyle = DiagnosticStyle(window, -20);
        SetLastError(0);
        int captionLength = GetWindowTextLengthW(window);
        int captionError = Marshal.GetLastWin32Error();
        if (GetWindowThreadProcessId(window, out owner) != thread || owner != processId) {
            return "owner=changed metadata=unavailable";
        }
        return "owner=exact class=" + category + " outer=" + outer.Extent(outerKnown) +
            " client=" + client.Extent(clientKnown) + " caption=" +
            (captionLength > 0 ? "present" : captionError == 0 ? "empty" : "unknown") +
            " style=" + style + " exstyle=" + extendedStyle;
    }
}
'@
# The owner observation is also used after the exact stock-reopen Settings
# failure; only the separate fresh branch below may run the cleanup tests.
if ($releaseFresh -or $stockReopenEffects) {
    Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.RegularExpressions;
using Microsoft.Win32.SafeHandles;
using System.Security.Principal;

public static class RelaiEmptyWebviewScaffold {
    private const uint ListDirectory = 1, ReadAttributes = 0x80, DeleteAccess = 0x10000;
    private const uint ReadControl = 0x20000, TokenQuery = 8;
    private const uint ShareRead = 1, ShareWrite = 2, GenericRead = 0x80000000;
    private const uint OpenExisting = 3, OpenReparsePoint = 0x00200000, BackupSemantics = 0x02000000;
    private const uint DirectoryAttribute = 0x10, ReparseAttribute = 0x400;
    private const int FileStandardInfo = 1, FileRenameInfo = 3, FileDispositionInfo = 4;
    private const int FileStreamInfo = 7, FileAttributeTagInfo = 9;
    private const int FileFullDirectoryInfo = 14, FileFullDirectoryRestartInfo = 15;
    private const int MaxStateBytes = 4096;
    private const string WindowFileName = "dashboard-window-state.json";

    [StructLayout(LayoutKind.Sequential)]
    private struct AttributeTag {
        public uint Attributes;
        public uint Tag;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct StandardInfo {
        public long AllocationSize;
        public long EndOfFile;
        public uint NumberOfLinks;
        public byte DeletePending;
        public byte Directory;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct RenameInfo {
        public uint ReplaceOrFlags;
        public IntPtr RootDirectory;
        public uint FileNameLength;
        public ushort FileName;
    }

    [DllImport("kernel32.dll", ExactSpelling = true, CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern SafeFileHandle CreateFileW(string path, uint access, uint share,
        IntPtr security, uint creation, uint flags, IntPtr template);

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern bool GetFileInformationByHandleEx(SafeFileHandle handle, int kind,
        out AttributeTag buffer, uint size);

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern bool GetFileInformationByHandleEx(SafeFileHandle handle, int kind,
        out StandardInfo buffer, uint size);

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern bool GetFileInformationByHandleEx(SafeFileHandle handle, int kind,
        IntPtr buffer, uint size);

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern bool SetFileInformationByHandle(SafeFileHandle handle, int kind,
        ref byte buffer, uint size);

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern bool SetFileInformationByHandle(SafeFileHandle handle, int kind,
        IntPtr buffer, uint size);

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern bool ReadFile(SafeFileHandle handle, [Out] byte[] buffer, uint length,
        out uint bytesRead, IntPtr overlapped);

    [DllImport("advapi32.dll", SetLastError = true)]
    private static extern bool OpenProcessToken(IntPtr process, uint access, out SafeFileHandle token);

    [DllImport("advapi32.dll")]
    private static extern uint GetSecurityInfo(SafeFileHandle handle, uint objectType, uint information,
        out IntPtr owner, IntPtr group, IntPtr dacl, IntPtr sacl, out IntPtr descriptor);

    [DllImport("kernel32.dll")]
    private static extern IntPtr LocalFree(IntPtr memory);

    private static void ReleasePins(Stack<SafeFileHandle> pins) {
        while (pins.Count > 0) pins.Pop().Dispose();
    }

    private static Stack<SafeFileHandle> PinDirectories(DirectoryInfo directory, uint ancestorSharing,
        uint leafAccess = DeleteAccess) {
        string root = directory.Root.FullName;
        if (root.Length != 3 || root[1] != ':' || root[2] != '\\' || directory.Parent == null) {
            throw new IOException("Expected a local, non-root fixture directory.");
        }
        var segments = new Stack<string>();
        for (var current = directory; current != null; current = current.Parent) {
            segments.Push(current.FullName);
        }

        var pins = new Stack<SafeFileHandle>();
        bool pinned = false;
        try {
            // FILE_LIST_DIRECTORY participates in sharing checks. Acquire
            // every ancestor before traversing the next path component, and
            // never share delete (which includes renames).
            while (segments.Count > 0) {
                bool leaf = segments.Count == 1;
                var handle = CreateFileW(segments.Pop(), ListDirectory | ReadAttributes | (leaf ? leafAccess : 0),
                    leaf ? ShareRead : ancestorSharing, IntPtr.Zero, OpenExisting,
                    OpenReparsePoint | BackupSemantics, IntPtr.Zero);
                if (handle.IsInvalid) {
                    int error = Marshal.GetLastWin32Error();
                    handle.Dispose();
                    if (leaf && error == 2) return null;
                    throw new IOException("Could not pin the verified fixture path (Win32 " + error + ").");
                }
                pins.Push(handle);
                AttributeTag info;
                if (!GetFileInformationByHandleEx(handle, FileAttributeTagInfo, out info, 8)
                    || (info.Attributes & DirectoryAttribute) == 0 || (info.Attributes & ReparseAttribute) != 0) {
                    throw new IOException("The fixture path contains a file or redirect; left untouched.");
                }
            }
            pinned = true;
            return pins;
        } finally {
            if (!pinned) ReleasePins(pins);
        }
    }

    private static string OwnerMatches(SafeFileHandle handle, SecurityIdentifier user) {
        IntPtr owner, descriptor;
        uint status = GetSecurityInfo(handle, 1, 1, out owner, IntPtr.Zero, IntPtr.Zero, IntPtr.Zero, out descriptor);
        try {
            if (status != 0 || owner == IntPtr.Zero || descriptor == IntPtr.Zero) return "unknown";
            return user.Equals(new SecurityIdentifier(owner)) ? "match" : "mismatch";
        } finally { if (descriptor != IntPtr.Zero) LocalFree(descriptor); }
    }

    private static string InstalledOwnerMatches(string path, SecurityIdentifier user) {
        using (var file = CreateFileW(path, GenericRead, ShareRead, IntPtr.Zero, OpenExisting,
            OpenReparsePoint, IntPtr.Zero)) {
            AttributeTag attributes;
            StandardInfo info;
            if (file.IsInvalid || !GetFileInformationByHandleEx(file, FileAttributeTagInfo, out attributes, 8)
                || (attributes.Attributes & (DirectoryAttribute | ReparseAttribute)) != 0
                || !GetFileInformationByHandleEx(file, FileStandardInfo, out info, (uint)Marshal.SizeOf(typeof(StandardInfo)))
                || info.Directory != 0 || info.DeletePending != 0 || info.NumberOfLinks != 1) return "unknown";
            return OwnerMatches(file, user);
        }
    }

    // Read only owner equality on the exact three fixed, pinned install
    // objects. This does not validate their DACLs or confer any authority.
    public static string ObserveInstalledNsisOwners(IntPtr process) {
        const string unknown = "directory-owner=unknown desktop-owner=unknown uninstaller-owner=unknown";
        SafeFileHandle token;
        if (!OpenProcessToken(process, TokenQuery, out token)) return "owner-probe=process-token " + unknown;
        SecurityIdentifier user;
        using (token) {
            try {
                using (var identity = new WindowsIdentity(token.DangerousGetHandle())) { user = identity.User; }
            } catch (System.Security.SecurityException) { return "owner-probe=token-user " + unknown; }
              catch (ArgumentException) { return "owner-probe=token-user " + unknown; }
        }
        if (user == null) return "owner-probe=token-user " + unknown;
        using (var current = WindowsIdentity.GetCurrent()) {
            if (!user.Equals(current.User)) return "owner-probe=other-process-user " + unknown;
        }
        string local = Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData);
        if (String.IsNullOrEmpty(local)) return "owner-probe=known-folder " + unknown;
        var directory = new DirectoryInfo(Path.Combine(local, "Programs", "Rel.AI MCP"));
        Stack<SafeFileHandle> pins;
        try { pins = PinDirectories(directory, ShareRead | ShareWrite, ReadControl); }
        catch (IOException) { return "owner-probe=install-anchor " + unknown; }
        if (pins == null) return "owner-probe=install-anchor " + unknown;
        try {
            return "owner-probe=objects directory-owner=" + OwnerMatches(pins.Peek(), user)
                + " desktop-owner=" + InstalledOwnerMatches(Path.Combine(directory.FullName, "Rel.AI MCP.exe"), user)
                + " uninstaller-owner=" + InstalledOwnerMatches(Path.Combine(directory.FullName, "Uninstall Rel.AI MCP.exe"), user);
        } finally { ReleasePins(pins); }
    }

    private static void MarkEmptyDirectoryForRemoval(SafeFileHandle handle) {
        // FileDispositionInfo takes a one-byte BOOLEAN. NTFS refuses a
        // nonempty directory; this never removes a child.
        byte deleteEmpty = 1;
        if (!SetFileInformationByHandle(handle, FileDispositionInfo, ref deleteEmpty, 1)) {
            int error = Marshal.GetLastWin32Error();
            if (error == 145) throw new IOException("The fixture directory contains entries; left untouched.");
            throw new IOException("Could not remove only the empty fixture directory (Win32 " + error + ").");
        }
    }

    public static bool RemovePinnedEmptyDirectory(string path) {
        var pins = PinDirectories(new DirectoryInfo(path), ShareRead);
        if (pins == null) return false;
        try {
            MarkEmptyDirectoryForRemoval(pins.Peek());
            return true;
        } finally {
            ReleasePins(pins);
        }
    }

    private static void RequireOnlyWindowFile(SafeFileHandle profile, IntPtr buffer) {
        // FILE_FULL_DIR_INFO: NextEntryOffset at 0, FileNameLength at 60,
        // UTF-16 name at 68. Enumerate only this retained directory handle.
        const int nameOffset = 68;
        int kind = FileFullDirectoryRestartInfo;
        bool found = false;
        while (GetFileInformationByHandleEx(profile, kind, buffer, MaxStateBytes)) {
            kind = FileFullDirectoryInfo;
            int offset = 0;
            for (;;) {
                int length = Marshal.ReadInt32(buffer, offset + 60);
                int next = Marshal.ReadInt32(buffer, offset);
                if (length <= 0 || (length & 1) != 0 || length > MaxStateBytes - offset - nameOffset
                    || (next != 0 && ((next & 7) != 0 || next < nameOffset + length
                        || next > MaxStateBytes - offset - nameOffset))) {
                    throw new IOException("Could not verify the window-placement directory listing.");
                }
                string name = Marshal.PtrToStringUni(IntPtr.Add(buffer, offset + nameOffset), length / 2);
                if (name != "." && name != "..") {
                    if (found || !string.Equals(name, WindowFileName, StringComparison.Ordinal)) {
                        throw new IOException("The window-placement fixture contains an unexpected entry.");
                    }
                    found = true;
                }
                if (next == 0) break;
                offset += next;
            }
        }
        int error = Marshal.GetLastWin32Error();
        if (error != 18 || !found) {
            throw new IOException("The window-placement fixture is not exactly one known document.");
        }
    }

    private static void RequireOnlyDefaultStream(SafeFileHandle handle, IntPtr buffer, bool isDirectory) {
        // FILE_STREAM_INFO has its UTF-16 name after the two large integers.
        // A directory with no named data streams reports ERROR_HANDLE_EOF.
        const int nameOffset = 24;
        bool listed = GetFileInformationByHandleEx(handle, FileStreamInfo, buffer, MaxStateBytes);
        int error = listed ? 0 : Marshal.GetLastWin32Error();
        if (isDirectory ? (!listed && error == 38) :
            (listed && Marshal.ReadInt32(buffer, 0) == 0 && Marshal.ReadInt32(buffer, 4) == 14
             && Marshal.PtrToStringUni(IntPtr.Add(buffer, nameOffset), 7) == "::$DATA")) {
            return;
        }
        throw new IOException("The window-placement fixture has unexpected or unreadable streams.");
    }

    private static void RequireWindowStateDocument(byte[] bytes) {
        // Match only the fixed serde_json pretty document emitted by
        // desktop_window_session.rs, never arbitrary roaming-profile JSON.
        const string number = @"(-?(?:0|[1-9][0-9]*)(?:\.[0-9]+)?(?:[eE][+-]?[0-9]+)?)";
        string pattern = @"\A\{\n  ""version"": 2,\n  ""x"": " + number
            + @",\n  ""y"": " + number + @",\n  ""width"": " + number
            + @",\n  ""height"": " + number + @"\n\}\z";
        try {
            Match match = Regex.Match(new UTF8Encoding(false, true).GetString(bytes), pattern,
                RegexOptions.CultureInvariant, TimeSpan.FromMilliseconds(250));
            if (match.Success) {
                bool valid = true;
                for (int i = 1; i <= 4; i++) {
                    double value;
                    if (!Double.TryParse(match.Groups[i].Value, NumberStyles.Float, CultureInfo.InvariantCulture, out value)
                        || Double.IsNaN(value) || Double.IsInfinity(value) || (i >= 3 && value <= 0)) valid = false;
                }
                if (valid) return;
            }
        } catch (DecoderFallbackException) {
        } catch (RegexMatchTimeoutException) {
        }
        throw new IOException("The window-placement document is not the expected version-2 geometry.");
    }

    private static void RenameNoReplace(SafeFileHandle source, string destination) {
        // Destination is a new direct sibling file in the pinned parent,
        // hence it is on the same volume; no replace or copy fallback.
        byte[] name = Encoding.Unicode.GetBytes(destination);
        int lengthOffset = Marshal.OffsetOf(typeof(RenameInfo), "FileNameLength").ToInt32();
        int nameOffset = Marshal.OffsetOf(typeof(RenameInfo), "FileName").ToInt32();
        var info = new byte[Marshal.SizeOf(typeof(RenameInfo)) + name.Length + 2];
        // ReplaceOrFlags and RootDirectory stay zero: no replace, full path.
        Array.Copy(BitConverter.GetBytes(name.Length), 0, info, lengthOffset, 4);
        Array.Copy(name, 0, info, nameOffset, name.Length);
        IntPtr buffer = Marshal.AllocHGlobal(info.Length);
        try {
            Marshal.Copy(info, 0, buffer, info.Length);
            if (!SetFileInformationByHandle(source, FileRenameInfo, buffer, (uint)info.Length)) {
                int error = Marshal.GetLastWin32Error();
                throw new IOException("Window-placement fixture quarantine rename failed (Win32 " + error + ").");
            }
        } finally {
            Marshal.FreeHGlobal(buffer);
        }
    }

    public static bool PreserveFreshWindowState(string path, Guid quarantineId) {
        var directory = new DirectoryInfo(path);
        if (directory.Name != "com.relai.mcp" || quarantineId == Guid.Empty) {
            throw new IOException("Expected the exact fresh native fixture identity.");
        }
        // Permit the kernel rename to open the parent to add a name, while
        // leaving that directory and every ancestor pinned against renames.
        var pins = PinDirectories(directory, ShareRead | ShareWrite);
        if (pins == null) return false;
        IntPtr buffer = IntPtr.Zero;
        try {
            buffer = Marshal.AllocHGlobal(MaxStateBytes);
            SafeFileHandle profile = pins.Peek();
            RequireOnlyDefaultStream(profile, buffer, true);
            RequireOnlyWindowFile(profile, buffer);
            using (SafeFileHandle source = CreateFileW(Path.Combine(directory.FullName, WindowFileName),
                GenericRead | DeleteAccess, ShareRead, IntPtr.Zero, OpenExisting,
                OpenReparsePoint | BackupSemantics, IntPtr.Zero)) {
                AttributeTag file;
                StandardInfo standard;
                if (source.IsInvalid || !GetFileInformationByHandleEx(source, FileAttributeTagInfo, out file, 8)
                    || (file.Attributes & (DirectoryAttribute | ReparseAttribute)) != 0
                    || !GetFileInformationByHandleEx(source, FileStandardInfo, out standard,
                        (uint)Marshal.SizeOf(typeof(StandardInfo)))
                    || standard.Directory != 0 || standard.DeletePending != 0 || standard.NumberOfLinks != 1
                    || standard.EndOfFile <= 0 || standard.EndOfFile > MaxStateBytes) {
                    throw new IOException("The window-placement entry is not one bounded regular file.");
                }
                RequireOnlyDefaultStream(source, buffer, false);
                var bytes = new byte[(int)standard.EndOfFile];
                uint read;
                if (!ReadFile(source, bytes, (uint)bytes.Length, out read, IntPtr.Zero) || read != (uint)bytes.Length) {
                    throw new IOException("Could not read the pinned window-placement document.");
                }
                RequireWindowStateDocument(bytes);
                RequireOnlyWindowFile(profile, buffer);
                string name = "relai-ci-fresh-window-state-" + quarantineId.ToString("N") + ".json";
                RenameNoReplace(source, Path.Combine(directory.Parent.FullName, name));
                RequireOnlyDefaultStream(source, buffer, false);
                // If an extra entry arrived, NTFS refuses removal of the
                // original directory. Only the validated document has moved
                // and remains preserved; the test does not issue a receipt.
                RequireOnlyDefaultStream(profile, buffer, true);
                MarkEmptyDirectoryForRemoval(profile);
            }
            return true;
        } finally {
            if (buffer != IntPtr.Zero) Marshal.FreeHGlobal(buffer);
            ReleasePins(pins);
        }
    }
}
'@
}
if ($releaseFresh) {
    # Exercise the same handle operation only in an inert, newly created Work
    # subtree. Genuine browser data and both kinds of redirects must survive.
    $fixtureRoot = Join-Path $Work ('scaffold-boundary-' + [Guid]::NewGuid().ToString('N'))
    $empty = Join-Path $fixtureRoot 'empty'
    $nested = Join-Path $fixtureRoot 'nonempty\nested'
    $outsideInner = Join-Path $fixtureRoot 'untouched\inner'
    [void][IO.Directory]::CreateDirectory($empty)
    [void][IO.Directory]::CreateDirectory($nested)
    [void][IO.Directory]::CreateDirectory($outsideInner)
    $sentinel = Join-Path $nested 'sentinel.txt'
    [IO.File]::WriteAllText($sentinel, 'synthetic directory custody')
    $original = Get-Sha $sentinel
    $outside = Split-Path $outsideInner -Parent
    $outsideSentinel = Join-Path $outside 'untouched.txt'
    [IO.File]::WriteAllText($outsideSentinel, 'synthetic redirected target custody')
    $outsideOriginal = Get-Sha $outsideSentinel
    $junction = Join-Path $fixtureRoot 'redirect'
    New-Item -ItemType Junction -Path $junction -Value $outside | Out-Null
    if (-not [RelaiEmptyWebviewScaffold]::RemovePinnedEmptyDirectory($empty) -or (Test-Path -LiteralPath $empty) -or
        [RelaiEmptyWebviewScaffold]::RemovePinnedEmptyDirectory($empty)) {
        throw 'The empty scaffold cleanup did not remove exactly one empty directory.'
    }
    foreach ($blocked in @((Split-Path $nested -Parent), $sentinel, $junction, (Join-Path $junction 'inner'))) {
        $refused = $false
        try { [void][RelaiEmptyWebviewScaffold]::RemovePinnedEmptyDirectory($blocked) } catch {
            if ($_.Exception.GetBaseException().Message -notmatch 'contains (entries|a file or redirect)') { throw }
            $refused = $true
        }
        if (-not $refused) { throw 'The scaffold cleanup accepted a nonempty or redirected test path.' }
    }
    if ((Get-Sha $sentinel) -cne $original -or (Get-Sha $outsideSentinel) -cne $outsideOriginal -or
        -not (Test-Path -LiteralPath $outsideInner -PathType Container) -or
        -not ((Get-Item -LiteralPath $junction -Force).Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw 'Scaffold cleanup changed a guarded fixture entry.'
    }
    Write-Host 'RELAI_WINDOWS_EMPTY_WEBVIEW_CLEANUP_BOUNDARY=empty-only nonempty-file-and-redirects-preserved'
    # Run the quarantine implementation on inert fixtures before touching the
    # actual hosted install. No test reads outside the disposable Work tree.
    $windowFile = 'dashboard-window-state.json'
    $windowText = @('{', '  "version": 2,', '  "x": -48.0,', '  "y": 2.3e+1,',
        '  "width": 849.0,', '  "height": 660.0', '}') -join [char]10
    $windowEncoding = [Text.UTF8Encoding]::new($false, $true)
    $windowStatePath = Join-Path $fixtureRoot 'window-session\com.relai.mcp'
    [void][IO.Directory]::CreateDirectory($windowStatePath)
    $windowDocument = Join-Path $windowStatePath $windowFile
    [IO.File]::WriteAllText($windowDocument, $windowText, $windowEncoding)
    $windowSha = Get-Sha $windowDocument
    $quarantineId = [Guid]::NewGuid()
    $quarantineFile = Join-Path (Split-Path $windowStatePath -Parent) "relai-ci-fresh-window-state-$($quarantineId.ToString('N')).json"
    if (-not [RelaiEmptyWebviewScaffold]::PreserveFreshWindowState($windowStatePath, $quarantineId) -or
        (Test-Path -LiteralPath $windowStatePath) -or (Get-Sha $quarantineFile) -cne $windowSha -or
        [RelaiEmptyWebviewScaffold]::PreserveFreshWindowState($windowStatePath, $quarantineId)) {
        throw 'Hosted window-placement fixture quarantine did not preserve the exact document and restore absence.'
    }
    $linkedOriginal = Join-Path $outside 'window-hardlink-original.json'
    [IO.File]::WriteAllText($linkedOriginal, $windowText, $windowEncoding)
    $linkSha = Get-Sha $linkedOriginal
    $actualAncestorRedirect = Join-Path $outsideInner 'com.relai.mcp'
    [void][IO.Directory]::CreateDirectory($actualAncestorRedirect)
    [IO.File]::WriteAllText((Join-Path $actualAncestorRedirect $windowFile), $windowText, $windowEncoding)
    foreach ($case in @('extra', 'shape', 'stream', 'hardlink', 'leaf-redirect', 'ancestor-redirect', 'collision')) {
        $fixture = Join-Path $fixtureRoot "$case\com.relai.mcp"
        if ($case -ceq 'ancestor-redirect') {
            $fixture = Join-Path $junction 'inner\com.relai.mcp'
        } else {
            [void][IO.Directory]::CreateDirectory($fixture)
        }
        $document = Join-Path $fixture $windowFile
        $blockedId = [Guid]::NewGuid()
        $blockedQuarantine = Join-Path (Split-Path $fixture -Parent) "relai-ci-fresh-window-state-$($blockedId.ToString('N')).json"
        if ($case -ceq 'leaf-redirect') {
            New-Item -ItemType Junction -Path $document -Value $outside | Out-Null
        } elseif ($case -ceq 'hardlink') {
            New-Item -ItemType HardLink -Path $document -Value $linkedOriginal | Out-Null
        } elseif ($case -ceq 'shape') {
            [IO.File]::WriteAllText($document, ($windowText -replace '"height"', '"unknown"'), $windowEncoding)
        } elseif ($case -cne 'ancestor-redirect') {
            [IO.File]::WriteAllText($document, $windowText, $windowEncoding)
        }
        $extra = Join-Path $fixture 'extra.txt'
        if ($case -ceq 'extra') { [IO.File]::WriteAllText($extra, 'extra fixture', $windowEncoding) }
        if ($case -ceq 'stream') { Set-Content -LiteralPath $document -Stream 'extra' -Value 'extra stream' -NoNewline }
        if ($case -ceq 'collision') { [IO.File]::WriteAllText($blockedQuarantine, 'reserved fixture', $windowEncoding) }
        $originalDocumentHash = if ($case -cnotin @('leaf-redirect', 'ancestor-redirect')) { Get-Sha $document } else { $null }
        $expectedFailure = switch -CaseSensitive ($case) {
            'extra' { 'unexpected entry' }
            'shape' { 'expected version-2 geometry' }
            'stream' { 'unexpected or unreadable streams' }
            'hardlink' { 'bounded regular file' }
            'leaf-redirect' { 'bounded regular file' }
            'ancestor-redirect' { 'contains a file or redirect' }
            'collision' { 'quarantine rename failed' }
        }
        $refused = $false
        try { [void][RelaiEmptyWebviewScaffold]::PreserveFreshWindowState($fixture, $blockedId) } catch {
            if ($_.Exception.GetBaseException().Message -notlike "*$expectedFailure*") { throw }
            $refused = $true
        }
        if (-not $refused -or -not (Test-Path -LiteralPath $fixture -PathType Container) -or
            ($null -ne $originalDocumentHash -and (Get-Sha $document) -cne $originalDocumentHash) -or
            ($case -cne 'collision' -and (Test-Path -LiteralPath $blockedQuarantine)) -or
            ($case -ceq 'extra' -and [IO.File]::ReadAllText($extra) -cne 'extra fixture') -or
            ($case -ceq 'stream' -and (Get-Content -LiteralPath $document -Stream 'extra' -Raw) -cne 'extra stream') -or
            ($case -ceq 'leaf-redirect' -and -not ((Get-Item -LiteralPath $document -Force).Attributes -band [IO.FileAttributes]::ReparsePoint)) -or
            ($case -ceq 'collision' -and [IO.File]::ReadAllText($blockedQuarantine) -cne 'reserved fixture')) {
            throw 'Hosted window-placement quarantine changed a guarded negative fixture.'
        }
    }
    if ((Get-Sha $outsideSentinel) -cne $outsideOriginal -or (Get-Sha $linkedOriginal) -cne $linkSha -or
        (Get-Sha (Join-Path $actualAncestorRedirect $windowFile)) -cne $windowSha -or
        -not ((Get-Item -LiteralPath $junction -Force).Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw 'Window-placement quarantine changed a redirected fixture target.'
    }
    Write-Host 'RELAI_WINDOWS_WINDOW_STATE_QUARANTINE_BOUNDARY=exact-document-only extras-shape-streams-links-redirects-collisions-preserved'
}
if ($nativePredecessor) {
    foreach ($path in @($desktopLink, "$install.native-stage", "$install.native-backup", "$install.electron-backup")) {
        if ($null -ne (Get-Item -LiteralPath $path -Force -ErrorAction SilentlyContinue)) {
            throw 'The isolated native fixture already has an installer path or recovery entry.'
        }
    }
    Invoke-InstallerProcess $priorInstaller 0 '/S'
    $oldRegistration = Get-ItemProperty -LiteralPath $key
    $shortcuts = New-Object -ComObject WScript.Shell
    if ($oldRegistration.DisplayVersion -cne $priorProof.version -or $oldRegistration.InstallLocation -ine $install -or
        $oldRegistration.UninstallString -ine ('"{0}"' -f (Join-Path $install $uninstallExecutable)) -or
        $null -ne $oldRegistration.PSObject.Properties['QuietUninstallString'] -or
        -not (Test-Path -LiteralPath $link -PathType Leaf) -or -not (Test-Path -LiteralPath $desktopLink -PathType Leaf) -or
        $shortcuts.CreateShortcut($link).TargetPath -ine $exactExe -or
        $shortcuts.CreateShortcut($desktopLink).TargetPath -ine $exactExe -or
        (Get-Sha $exactExe) -cne $priorProof.desktopSha256 -or (Get-Sha $exactMcp) -cne $priorProof.mcpSha256) {
        throw 'The exact freshly installed native predecessor did not land.'
    }
    [void](Get-VerifiedNativeUninstaller $install $uninstallExecutable $priorProof.uninstallerSha256)
    if (@(Get-CimInstance Win32_Process -Filter "Name = 'Rel.AI MCP.exe'").Count -ne 0) {
        throw 'The predecessor NSIS installer unexpectedly launched the app.'
    }
    # The real next installer must refuse both a modified tree and stock-like
    # registration while leaving the genuine predecessor eligible.
    $sentinel = Join-Path $install 'relai-ci-unowned-file.txt'
    $sentinelStream = [IO.File]::Open($sentinel, [IO.FileMode]::CreateNew)
    try { $sentinelStream.WriteByte(1) } finally { $sentinelStream.Dispose() }
    try {
        Invoke-InstallerProcess $installer 11 '--updated /S --force-run'
        if (-not (Test-Path -LiteralPath $sentinel -PathType Leaf) -or (Get-Sha $exactExe) -cne $priorProof.desktopSha256) {
            throw 'A refused native upgrade changed the authentic predecessor or unowned entry.'
        }
    } finally { [IO.File]::Delete($sentinel) }
    New-ItemProperty -LiteralPath $key -Name QuietUninstallString -PropertyType String -Value 'synthetic fixture, do not execute' -ErrorAction Stop | Out-Null
    try {
        Invoke-InstallerProcess $installer 11 '--updated /S --force-run'
        if ((Get-ItemProperty -LiteralPath $key).QuietUninstallString -cne 'synthetic fixture, do not execute' -or
            (Get-Sha $exactExe) -cne $priorProof.desktopSha256) {
            throw 'A refused native upgrade changed an unowned registration field.'
        }
    } finally { Remove-ItemProperty -LiteralPath $key -Name QuietUninstallString -ErrorAction Stop }
    Invoke-InstallerProcess $priorInstaller 10 '--updated /S --force-run'
    foreach ($path in @("$install.native-stage", "$install.native-backup", "$install.electron-backup")) {
        if ($null -ne (Get-Item -LiteralPath $path -Force -ErrorAction SilentlyContinue)) {
            throw 'A refused upgrade touched stage or recovery state.'
        }
    }
    if ((Get-ItemProperty -LiteralPath $key).DisplayVersion -cne $priorProof.version -or
        (Get-Sha $exactExe) -cne $priorProof.desktopSha256 -or (Get-Sha $exactMcp) -cne $priorProof.mcpSha256) {
        throw 'Predecessor state changed during denied upgrade controls.'
    }
    Write-Host "RELAI_WINDOWS_NATIVE_PREDECESSOR_INSTALLED=version=1.3.65535 installer=$($priorProof.installerSha256) fresh-registration strict-denials"
} elseif ($upgrade) {
    $stockSource = if ($StockReleaseTag -ceq '1.3.0') {
        Get-Content -LiteralPath (Join-Path $root 'vendor/windows-stock/electron-1.3.0-source.json') -Raw | ConvertFrom-Json
    } else {
        (Get-Content -LiteralPath (Join-Path $root 'vendor/windows-stock/manifest.json') -Raw | ConvertFrom-Json).source
    }
    if ($stockSource.releaseTag -cne $StockReleaseTag) { throw 'The audited stock archive has the wrong release tag.' }
    $stockAsset = Join-Path $Work $stockSource.asset
    $stockUrl = "https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/releases/download/$($stockSource.releaseTag)/$($stockSource.asset)"
    Invoke-WebRequest -Uri $stockUrl -OutFile $stockAsset -UseBasicParsing
    if ((Get-Item -LiteralPath $stockAsset).Length -ne $stockSource.byteLength -or
        (Get-Sha $stockAsset) -cne $stockSource.sha256) {
        throw 'The old Windows installer is not the audited release asset.'
    }
    if ($StockReleaseTag -ceq '1.3.0') {
        # This authenticated stock input has the same canonical public name
        # template, but must never be eligible for the native installer role.
        $differentRole = $false
        try { Assert-ExecutableProductVersion $stockAsset $StockReleaseTag -NativeInstallerSha $stockSource.sha256 }
        catch [IO.InvalidDataException] {
            if ($_.Exception.Message -cne 'The installer PE identifies a different Windows release role.') { throw }
            $differentRole = $true
        }
        if (-not $differentRole) { throw 'The exact historical stock installer passed native PE role admission.' }
        Write-Host 'RELAI_WINDOWS_NATIVE_NSIS_STOCK_REFUSED=version=1.3.0 exact-image-role'
    }
    Invoke-InstallerProcess $stockAsset 0 '/S /currentuser'
    if (@(Get-CimInstance Win32_Process -Filter "Name = 'Rel.AI MCP.exe'").Count -ne 0) {
        throw 'The stock app must not run during this upgrade proof.'
    }
    $record = Get-ItemProperty -LiteralPath $key
    $location = (Get-ItemProperty -LiteralPath $compatKey).InstallLocation
    if ($record.DisplayVersion -cne $stockSource.releaseTag -or $location.TrimEnd([char]92) -ine $install -or
        -not (Test-Path -LiteralPath (Join-Path $install 'resources/app.asar') -PathType Leaf) -or
        (Get-Sha $exactExe) -ceq (Get-Sha $Binary)) {
        throw 'The exact historical per-user stock installation did not land.'
    }
    Write-Host "RELAI_WINDOWS_STOCK_INSTALL_PRESENT=version=$StockReleaseTag same-default-location electron-installed"
    if ($VerifyStagedMcpDiscovery) {
        # The exact verified stock installation above remains closed. Exercise
        # only the separate staged binary; the smoke owns its temporary profile.
        $stagedTarget = Join-Path $env:RUNNER_TEMP 'relai-staged-mcp-discovery'
        $stagedPlatform = Join-Path $stagedTarget 'x86_64-pc-windows-msvc'
        $stagedRelease = Join-Path $stagedPlatform 'release'
        foreach ($path in @($env:RUNNER_TEMP, $stagedTarget, $stagedPlatform, $stagedRelease)) {
            $directory = Get-Item -LiteralPath $path -Force
            if (-not $directory.PSIsContainer -or ($directory.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
                throw 'The staged MCP build must be under the hosted runner temporary directory.'
            }
        }
        $stagedBinary = Get-Item -LiteralPath (Join-Path $stagedRelease 'relai-service.exe') -Force
        $stagedDigest = Get-Item -LiteralPath (Join-Path $stagedTarget 'staged-mcp-discovery.sha256') -Force
        foreach ($item in @($stagedBinary, $stagedDigest)) {
            if ($item.PSIsContainer -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
                throw 'The staged MCP input must be a regular file from the fixture build.'
            }
        }
        if ($stagedBinary.Length -le 0 -or $stagedBinary.Length -gt 128MB -or $stagedDigest.Length -ne 64) {
            throw 'The staged MCP build inputs are not bounded.'
        }
        $builtSha = [IO.File]::ReadAllText($stagedDigest.FullName)
        if ($builtSha -cnotmatch '^[0-9a-f]{64}$' -or (Get-Sha $stagedBinary.FullName) -cne $builtSha) {
            throw 'The staged MCP fixture binary differs from the verified build.'
        }
        $stockPublic = Join-Path $install 'resources/public'
        foreach ($path in @($install, (Join-Path $install 'resources'), $stockPublic)) {
            $directory = Get-Item -LiteralPath $path -Force
            if (-not $directory.PSIsContainer -or ($directory.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
                throw 'The archived stock renderer must be under its ordinary installed directories.'
            }
        }
        $stockGraph = Get-Item -LiteralPath (Join-Path $stockPublic 'dashboard-generated-manifest.json') -Force
        # Bind this fixture to the 1.3.0 graph from the audited stock inventory,
        # not any other catalog entry. The Rust service verifies every leaf.
        if ($stockGraph.PSIsContainer -or ($stockGraph.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
            $stockGraph.Length -ne 6856 -or
            (Get-Sha $stockGraph.FullName) -cne '27fbafb05bebac0e3a323a816f979e8b2fc0b07b5a62cd2db0fdec0d6e6d351d') {
            throw 'The installed stock renderer manifest differs from the archived fixture.'
        }
        if (-not (Test-LocalPortClosed $servicePort)) {
            throw 'The stock service port must be vacant before staged discovery.'
        }
        # The fixture itself binds port zero and verifies its own loopback port.
        # Use the same isolated TokenUser-owned TEMP as the Windows Rust
        # fixtures. The staged service must still verify the config itself.
        $pwsh = Join-Path $env:ProgramFiles 'PowerShell/7/pwsh.exe'
        & $pwsh -NoLogo -NoProfile -NonInteractive -File (Join-Path $root 'scripts/with-windows-fixture-owner.ps1') `
            python -B (Join-Path $root 'rust-port/backend/tests/backend-transport-smoke.py') $stagedBinary.FullName --assets $stockPublic --sha256 $builtSha
        if ($LASTEXITCODE -ne 0) { throw 'The staged Windows MCP discovery subprocess fixture failed.' }
        Write-Host "RELAI_WINDOWS_STAGED_MCP_DISCOVERY=$builtSha archived-renderer not-installed-owner"
    }
}
# Keep the audited stock app closed. The current fixture exercises the exact
# arguments produced by electron-updater; it does not simulate a feed or Settings.
$nativeInstallArguments = if ($updaterReopen) { '--updated /S --force-run' } elseif ($upgrade) { '--updated /S' } else { '/S' }
if ($releaseFresh) {
    if ((Get-Sha $installer) -cne $recorded[2]) { throw 'The installer changed before the forced-reopen refusal proof.' }
    Invoke-InstallerProcess $installer 10 '--updated /S --force-run'
    Assert-GuardedInstallerEntriesAbsent $guardedEntries 'install-preflight'
    Write-Host 'RELAI_WINDOWS_FORCE_REOPEN_FRESH_REFUSED=no-stock-install'
}
if ($ReleaseInput -and (Get-Sha $installer) -cne $recorded[2]) {
    throw 'The installer bytes changed before the verified lifecycle launch.'
}
if ($updaterReopen -and ((Test-Path -LiteralPath $webview) -or -not (Test-LocalPortClosed $servicePort))) {
    throw 'The updater reopen proof requires no active WebView or local listener before installation.'
}
if ($upgrade) { Write-Host "RELAI_WINDOWS_UPGRADE_HANDOFF=$nativeInstallArguments" }
$verificationFailure = $null
$reopenedProcess = $null
$installed = $false
try {
    $handoffStart = [DateTime]::UtcNow
    Invoke-InstallerProcess $installer 0 $nativeInstallArguments -CarryDesktopFixture:$updaterReopen
    $installed = $true
    if ($updaterReopen) {
        $reopenedProcess = Get-InstallerReopenedDesktop $exactExe $handoffStart
    }
    $rootItems = @(Get-ChildItem -LiteralPath $install -Force)
    $expectedRootFiles = @($paths.Keys | Where-Object { $_ -notmatch '\\' } | ForEach-Object { $_ }) + $uninstallExecutable
    $expectedRootDirectories = @('mcp', 'resources')
    foreach ($item in $rootItems) {
        if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) {
            throw 'Unexpected reparse point in installed package.'
        }
        if ($item.PSIsContainer) {
            if ($item.Name -cnotin $expectedRootDirectories) { throw 'Unexpected directory in installed package.' }
        } elseif ($item.Name -cnotin $expectedRootFiles) {
            throw 'Unexpected file in installed package.'
        }
    }
    $installedDirectories = @(Get-ChildItem -LiteralPath $install -Recurse -Directory -Force)
    foreach ($directory in $installedDirectories) {
        if ($directory.Attributes -band [IO.FileAttributes]::ReparsePoint) {
            throw 'Unexpected reparse point in installed package subtree.'
        }
    }
    if ($releaseFresh) {
        # Files are checked below, including the independently pinned
        # compiler-generated uninstaller. Also close the directory inventory.
        $nativeInventory = Get-Content -LiteralPath (Join-Path $Work 'native-migration-inventory.json') -Raw | ConvertFrom-Json
        $relativeDirectories = @($installedDirectories | ForEach-Object {
            $_.FullName.Substring($install.Length).TrimStart([char[]]'\/') -replace '\\', '/'
        })
        if (Compare-Object -CaseSensitive ($nativeInventory.directories | Sort-Object) ($relativeDirectories | Sort-Object)) {
            throw 'Fresh install directories differ from the verified native inventory.'
        }
    }
    $installedFiles = @(Get-ChildItem -LiteralPath $install -Recurse -File -Force | ForEach-Object {
        ($_.FullName.Substring($install.Length).TrimStart([char[]]'\/') -replace '/', '\')
    })
    if (Compare-Object -CaseSensitive ($installedFiles | Sort-Object) ((@($paths.Keys) + $uninstallExecutable) | Sort-Object)) {
        throw 'Installed Windows payload contains unexpected files.'
    }
    foreach ($entry in $paths.GetEnumerator()) {
        if ((Get-Sha (Join-Path $install $entry.Key)) -ne (Get-Sha $entry.Value)) {
            throw "Installed bytes did not match: $($entry.Key)."
        }
    }
    if ($currentLifecycle -or $nativePredecessor) {
        Assert-ExecutableProductVersion $exactExe $version
    }
    $exactNode = Join-Path $install 'resources/node-runtime/node.exe'
    $exactEntry = Join-Path $install 'resources/bin/rel-ai-mcp-http.js'
    if (-not (Test-Path -LiteralPath $exactNode -PathType Leaf) -or
        -not (Test-Path -LiteralPath $exactEntry -PathType Leaf)) {
        throw 'Installed native service is not at the fixed app-private resource paths.'
    }
    Write-Host "RELAI_WINDOWS_INSTALLED_NODE_RUNTIME=$((Get-Sha $exactNode))"
    Write-Host "RELAI_WINDOWS_INSTALLED_HTTP_ENTRY=$((Get-Sha $exactEntry))"
    if ($ReleaseInput) {
        [void](Get-VerifiedNativeUninstaller $install $uninstallExecutable $uninstallerHash)
    }
    Assert-InstalledNodePty $exactNode (Join-Path $install 'resources')
    $shortcutMaker = New-Object -ComObject WScript.Shell
    $shortcut = $shortcutMaker.CreateShortcut($link)
    if (-not (Test-Path -LiteralPath $link) -or $shortcut.TargetPath -ne $exactExe) {
        throw 'Installed Start Menu shortcut does not target the verified executable.'
    }
    $registered = Get-ItemProperty -LiteralPath $key
    if ($registered.InstallLocation -ne $install -or $registered.DisplayVersion -ne $version) {
        throw 'Wrong isolated Windows installer registration.'
    }
    if ($releaseFresh -or $nativePredecessor) {
        $desktopShortcut = $shortcutMaker.CreateShortcut($desktopLink)
        $compatRegistered = Get-ItemProperty -LiteralPath $compatKey
        $quotedUninstaller = '"{0}"' -f (Join-Path $install $uninstallExecutable)
        if (-not (Test-Path -LiteralPath $desktopLink -PathType Leaf) -or
            $desktopShortcut.TargetPath -ine $exactExe -or $compatRegistered.InstallLocation -ine $install -or
            $compatRegistered.ShortcutName -cne $name -or $registered.UninstallString -ine $quotedUninstaller -or
            $registered.DisplayName -cne $name -or $null -ne $registered.PSObject.Properties['QuietUninstallString']) {
            throw 'The fresh stock-identity package did not register its own shortcuts and native uninstaller.'
        }
    }
    if ($stockReopenEffects) {
        $observedOwners = [RelaiEmptyWebviewScaffold]::ObserveInstalledNsisOwners($reopenedProcess.Handle)
        Assert-InstalledNsisUserOwnership $observedOwners
        Write-Host 'RELAI_WINDOWS_NSIS_INSTALLED_OWNER=measured-directory-desktop-uninstaller exact-reopened-token-user'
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
        $releaseVersionCheck = @()
        if ($currentLifecycle -or $nativePredecessor) { $releaseVersionCheck = @('-ExpectedReleaseVersion', $version) }
        & $pwsh -NoLogo -NoProfile -NonInteractive -File $mcpSmoke -Exe $exactMcp -Config $config `
            -Directory $mcpCwd -GrantedFile $grantedFile -DecoyFile $decoyFile -WorkspaceAlias $workspaceAlias @releaseVersionCheck
        if ($LASTEXITCODE -ne 0) { throw "Installed MCP pipe check exited $LASTEXITCODE." }
    } catch {
        # A failed sidecar assertion must not hide the independent installed UI result.
        $mcpFailure = $_
        Write-Warning "Installed MCP verification failed: $($_.Exception.Message)"
    }

    $launch = [Diagnostics.ProcessStartInfo]::new($exactExe)
    $launch.WorkingDirectory = $homeDir
    $launch.UseShellExecute = $false
    Set-InstalledDesktopFixtureEnvironment $launch
    if ($updaterReopen) {
        # Observe the installed process; never substitute a verifier launch
        # if the actual installer did not reopen it.
        $process = $reopenedProcess
    } else {
        if (Test-Path -LiteralPath $webview) {
            throw 'Installed package created a WebView profile before the app was launched.'
        }
        if (-not (Test-LocalPortClosed $servicePort)) {
            throw "The disposable runner already has a listener on the native service port $servicePort."
        }
        if (@(Get-CimInstance -ClassName Win32_Process -Filter "Name = '$mainExecutable'").Count -ne 0) {
            throw 'A non-reopen install must not start a desktop process.'
        }
        $process = [Diagnostics.Process]::Start($launch)
    }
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
            throw "The installed WebView2 did not populate the verified clean app profile (owned window observed: $observedWindow; missing labels: $($missing -join ', '))."
        }
        if ($releaseFresh) {
            Write-Host 'RELAI_WINDOWS_FRESH_ISOLATED_WEBVIEW_PROFILE_VERIFIED'
        } else {
            Write-Host 'RELAI_WINDOWS_FRESH_DEFAULT_WEBVIEW_PROFILE_VERIFIED'
        }
        if (-not $ready) {
            throw "The installed WebView2 profile exists, but UI Automation did not see the expected labels (owned window observed: $observedWindow; missing: $($missing -join ', '))."
        }
        Write-Host 'RELAI_WINDOWS_INSTALLED_UI_LABELS_VERIFIED=healthy projects=1'
        Assert-InstalledNativeService $process.Id $exactNode $exactEntry $token
        if ($exerciseEffects) {
            $ownerBefore = Get-InstalledEffectOwner $process $exactNode $exactEntry
            Assert-InstalledNativeClipboard $token $workspaceAlias
            Assert-InstalledNativeComputer $token $workspaceAlias
            $ownerAfter = Get-InstalledEffectOwner $process $exactNode $exactEntry
            if ($ownerBefore.ProcessId -ne $ownerAfter.ProcessId -or $ownerBefore.CreationDate -ne $ownerAfter.CreationDate) {
                throw 'The installed app changed service identity during the native effects proof.'
            }
            $effectsVerified = $true
        }
        Assert-InstalledDuplicateActivation $process $verifiedHandle $launch $homeDir $labels
        if ($stockReopenEffects) { Assert-InstalledNsisUpdateListing $process $verifiedHandle $exactExe }
        if (-not $process.CloseMainWindow() -or -not $process.WaitForExit(15000) -or $process.ExitCode -ne 0) {
            throw 'Installed app did not close normally through its Windows window.'
        }
        Wait-InstalledServiceStopped $process.Id $exactNode
        if ((Get-Sha $config) -ne $configHash) { throw 'Installed app changed a read-only fixture.' }
        if ((Get-Sha $envFile) -ne $envHash) { throw 'Installed app changed the synthetic service credentials fixture.' }
        $connectionProfileNowExists = Test-Path -LiteralPath $connectionProfile -PathType Leaf
        if ($connectionProfileNowExists -ne $connectionProfileExisted -or
            ($connectionProfileNowExists -and (Get-Sha $connectionProfile) -ne $connectionProfileHash)) {
            throw 'Installed app changed the synthetic connector profile fixture.'
        }
        Write-Host 'RELAI_WINDOWS_INSTALLED_NATIVE_UI=healthy projects=1 exit=0'
    } finally {
        if (-not $process.HasExited) { $process.Kill(); $process.WaitForExit() }
        $process.Dispose()
        if ($updaterReopen) { $reopenedProcess = $null }
    }
    if (-not $upgrade) {
        Assert-InstalledPristineService $exactExe $exactNode $exactEntry $Work
        Assert-UninstallerRefusesJunction $install $homeDir 'mcp'
        Assert-UninstallerRefusesJunction $install $homeDir 'resources'
        Assert-UninstallerRefusesJunction $install $homeDir 'resources\node_modules\node-pty'
    } else {
        if (Test-Path -LiteralPath "$install.native-stage") { throw 'The active native tree was not fully moved out of staging.' }
        $recovery = Get-Item -LiteralPath "$install.electron-backup" -Force -ErrorAction SilentlyContinue
        if ($null -ne $recovery -or (Test-Path -LiteralPath "$install.electron-backup")) {
            throw 'The Windows cutover retained a stock Electron recovery directory.'
        }
    }
    if ($null -ne $mcpFailure) { throw $mcpFailure }
} catch {
    # Still prove normal cleanup; any prior installed check stays a CI failure.
    $verificationFailure = $_
    Write-Warning "Installed candidate verification failed: $($_.Exception.Message)"
} finally {
    # On a failed check, close only the previously identified installer-started
    # fixture process on this disposable runner.
    if ($null -ne $reopenedProcess) {
        try {
            if (-not $reopenedProcess.HasExited) {
                [void]$reopenedProcess.CloseMainWindow()
                if (-not $reopenedProcess.WaitForExit(5000)) {
                    $reopenedProcess.Kill()
                    [void]$reopenedProcess.WaitForExit(5000)
                }
            }
        } finally { $reopenedProcess.Dispose() }
    }
    if (($releaseFresh -or $nativePredecessor) -and $null -eq $verificationFailure) {
        # Never execute an unverified uninstaller to clean up a failed test.
        # The disposable runner handles teardown on failure.
        Invoke-InstallerProcess (Get-VerifiedNativeUninstaller $install $uninstallExecutable $uninstallerHash) 0 '/S'
    } elseif (-not $ReleaseInput -and $installed) {
        try { Invoke-InstallerProcess (Join-Path $install $uninstallExecutable) }
        catch {
            if ($null -eq $verificationFailure) { throw }
            Write-Warning 'Installed candidate uninstaller failed after an earlier verification failure.'
            throw $verificationFailure
        }
    }
}
if ($nativePredecessor) {
    if ($null -ne $verificationFailure) { throw $verificationFailure }
    $removed = @($install, $link, $desktopLink, $key, $compatKey,
        "$install.native-stage", "$install.native-backup", "$install.electron-backup")
    $deadline = [Diagnostics.Stopwatch]::StartNew()
    while (@($removed | Where-Object { $null -ne (Get-Item -LiteralPath $_ -Force -ErrorAction SilentlyContinue) }).Count -ne 0) {
        if ($deadline.Elapsed.TotalSeconds -ge 15) { throw 'The verified native successor did not uninstall cleanly.' }
        Start-Sleep -Milliseconds 200
    }
    if ((Get-Sha $config) -cne $configHash -or (Get-Sha $envFile) -cne $envHash -or
        -not $connectionProfileExisted -or (Get-Sha $connectionProfile) -cne $connectionProfileHash -or
        (Get-Sha $priorInstaller) -cne $priorProof.installerSha256 -or (Get-Sha $installer) -cne $recorded[2] -or
        (Get-RegistrationState) -cne $registrationBefore -or -not (Test-LocalPortClosed $servicePort)) {
        throw 'The isolated native lifecycle changed verified profile, installer, or host state.'
    }
    Write-Host "RELAI_WINDOWS_NATIVE_FIXTURE_SUCCESSOR=1.3.65535-to-1.4.0 prior=$($priorProof.installerSha256) successor=$($recorded[2]) same-per-user profile-unchanged owned-drain uninstalled no-feed"
    return
}
if ($upgrade) {
    # Keep the installed result in place for host teardown and diagnostics.
    if ($null -ne $verificationFailure) { throw $verificationFailure }
    if ($StockReleaseTag -ceq '1.3.0') {
        # Recheck all three verified inputs after lifecycle cleanup, before
        # the workflow seals them into the single-file fixture.
        $retainedInstaller = Get-Item -LiteralPath $installer -Force -ErrorAction Stop
        if ($retainedInstaller.PSIsContainer -or ($retainedInstaller.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
            $retainedInstaller.Length -le 0 -or (Get-Sha $retainedInstaller.FullName) -cne $freshProof.installerSha256) {
            throw 'The retained installer is not the exact verified regular file.'
        }
        if ((Get-VerifiedNativeInventorySha $Work) -cne $freshProof.inventorySha256) {
            throw 'The retained inventory is not bound to the fresh proof.'
        }
        Assert-FreshReleaseProof $freshProofPath $freshProof
        if (-not $stockReopenEffects -or -not $effectsVerified) {
            throw 'The auto-reopened stock replacement did not verify its desktop actions.'
        }
        Write-Host "RELAI_WINDOWS_STOCK_REOPEN_EFFECTS=installer=$($recorded[2]) desktop=$($recorded[0]) clipboard-2 computer-15 same-service profile-unchanged"
        Write-Host "RELAI_WINDOWS_INSTALLED_NEWER_VERSION=$version installer=$($recorded[2]) desktop=$($recorded[0]) mcp=$($recorded[1]) exact-registration owned-http released-stdio"
        Write-Host "RELAI_WINDOWS_INSTALLER_REOPEN_VERIFIED=sha256=$($recorded[2]) exact-native interactive-session owned-http no-verifier-launch no-stock-settings-or-feed"
        Write-Host "RELAI_WINDOWS_SAME_INSTALLER_LIFECYCLE=sha256=$($recorded[2]) source=$env:GITHUB_SHA version=$version fresh-native-uninstall stock-1.3.0-migration"
    } elseif ((Get-Sha $installer) -cne $recorded[2]) {
        throw 'The installer bytes changed during upgrade proof.'
    }
    Write-Host "RELAI_WINDOWS_IN_PLACE_UPGRADE=${StockReleaseTag}-to-native same-per-user-identity stock-electron-removed no-recovery-tree authorized-mcp profile-unchanged"
    return
}
if ($releaseFresh -and $null -ne $verificationFailure) { throw $verificationFailure }
$removedPaths = [ordered]@{ 'install-root' = $install; 'start-menu-shortcut' = $link; 'uninstall-registration' = $key }
if ($releaseFresh) {
    $removedPaths['desktop-shortcut'] = $desktopLink
    $removedPaths['compatibility-registration'] = $compatKey
    $removedPaths['native-stage'] = "$install.native-stage"
    $removedPaths['electron-backup'] = "$install.electron-backup"
}
# The NSIS launcher can exit before its uninstall child finishes. Wait for
# all owned files and registration, not just the installation directory.
$deadline = [Diagnostics.Stopwatch]::StartNew()
while ($true) {
    $remaining = @($removedPaths.Keys | Where-Object {
        $ownedPath = $removedPaths[$_]
        (Test-Path -LiteralPath $ownedPath) -or $null -ne (Get-Item -LiteralPath $ownedPath -Force -ErrorAction SilentlyContinue)
    })
    if ($remaining.Count -eq 0) { break }
    if ($deadline.Elapsed.TotalSeconds -ge 15) {
        $prior = if ($null -ne $verificationFailure) { 'failed' } else { 'passed' }
        throw "Native uninstaller left package-owned files or registration (slots=$($remaining -join '|'), prior-verification=$prior)."
    }
    Start-Sleep -Milliseconds 200
}
if ((Get-Sha $config) -ne $configHash) { throw 'Candidate uninstaller changed the synthetic configuration.' }
if ((Get-RegistrationState) -cne $registrationBefore) { throw 'Uninstallation changed PATH.' }
if ($null -ne $verificationFailure) { throw $verificationFailure }
if ($releaseFresh) {
    $credentials = Get-Item -LiteralPath $envFile -Force -ErrorAction SilentlyContinue
    if ($null -eq $credentials -or $credentials.PSIsContainer -or
        ($credentials.Attributes -band [IO.FileAttributes]::ReparsePoint) -or (Get-Sha $envFile) -cne $envHash) {
        throw 'Fresh install or uninstall changed the isolated service credentials fixture.'
    }
    if ($connectionProfileExisted -or (Test-Path -LiteralPath $connectionProfile) -or
        $null -ne (Get-Item -LiteralPath $connectionProfile -Force -ErrorAction SilentlyContinue)) {
        throw 'Fresh install or uninstall left a connector profile in the configured-only fixture.'
    }
    $verifiedInstaller = Get-Item -LiteralPath $installer -Force -ErrorAction SilentlyContinue
    if ($null -eq $verifiedInstaller -or $verifiedInstaller.PSIsContainer -or
        ($verifiedInstaller.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
        (Get-Sha $installer) -cne $recorded[2]) {
        throw 'Fresh install or uninstall changed the verified installer bytes.'
    }
    # Tauri creates the Known Folder scaffold before WebView2 applies the
    # isolated browser-data override. It was absent before this exact fresh
    # proof. Remove only an ordinary empty scaffold, never a real profile.
    if ($defaultWebview -cne (Join-Path ([Environment]::GetFolderPath('LocalApplicationData')) 'com.relai.mcp')) {
        throw 'The default WebView scaffold is not the exact application Known Folder child.'
    }
    [void][RelaiEmptyWebviewScaffold]::RemovePinnedEmptyDirectory($defaultWebview)
    if ((Test-Path -LiteralPath $defaultWebview) -or
        $null -ne (Get-Item -LiteralPath $defaultWebview -Force -ErrorAction SilentlyContinue)) {
        throw 'The fresh proof did not restore the absent default WebView directory before migration.'
    }
    # The first-party fresh gate started with these Known Folder children
    # absent. Closing the real dashboard may save placement despite the
    # isolated service and browser profiles. Keep only that known document,
    # on this runner, without deleting profile data or relaxing admission.
    if ($appConfig.identifier -cne 'com.relai.mcp' -or
        $roamingProfiles['native-roaming-profile'] -cne (Join-Path ([Environment]::GetFolderPath('ApplicationData')) 'com.relai.mcp')) {
        throw 'The fresh native RoamingAppData fixture is not the exact app-id Known Folder child.'
    }
    $quarantined = [RelaiEmptyWebviewScaffold]::PreserveFreshWindowState(
        $roamingProfiles['native-roaming-profile'], [Guid]::NewGuid())
    # Do not seal a fresh proof if any original guarded entry reappeared.
    # In particular, never remove or otherwise adopt a default connector profile.
    Assert-GuardedInstallerEntriesAbsent $guardedEntries 'fresh-receipt'
    if ($quarantined) { Write-Host 'RELAI_WINDOWS_FRESH_WINDOW_STATE_QUARANTINED=known-document-preserved' }
    if ((Get-VerifiedNativeInventorySha $Work) -cne $nativeInventorySha) {
        throw 'Fresh install or uninstall changed the verified native inventory.'
    }
    $output = [IO.File]::Open($freshProofPath, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write, [IO.FileShare]::None)
    try {
        $bytes = [Text.UTF8Encoding]::new($false).GetBytes(($freshProof | ConvertTo-Json -Compress) + [Environment]::NewLine)
        $output.Write($bytes, 0, $bytes.Length)
    } finally { $output.Dispose() }
    Write-Host "RELAI_WINDOWS_RELEASE_INPUT_FRESH_INSTALL_UNINSTALL_VERIFIED=$($recorded[2])"
} else {
    Write-Host 'RELAI_WINDOWS_CANDIDATE_UNINSTALL_VERIFIED'
}
