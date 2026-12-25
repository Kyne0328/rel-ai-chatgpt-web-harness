# Dot-sourced solely by the isolated, checked Standalone package job.
# Start only the outer portable EXE; never the staged desktop or unpacked CLI.
function Assert-PortableExtraction([string] $Path, [object[]] $Expected) {
    $local = [Environment]::GetFolderPath('LocalApplicationData')
    if ((Split-Path -Parent $Path) -ine $local -or
        (Split-Path -Leaf $Path) -notmatch '^RelAI-\{[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}\}$') {
        throw 'Native portable extraction is not in a private launcher directory.'
    }
    Assert-Directory $Path 'native portable extraction'
    $security = Get-Acl -LiteralPath $Path
    $identity = [Security.Principal.WindowsIdentity]::GetCurrent()
    try {
        $sid = [Security.Principal.SecurityIdentifier]
        $rules = @($security.GetAccessRules($true, $true, $sid))
        if (-not $security.AreAccessRulesProtected -or $security.GetOwner($sid).Value -cne $identity.User.Value -or
            $rules.Count -ne 1 -or $rules[0].IdentityReference.Value -cne $identity.User.Value -or
            $rules[0].AccessControlType -ne 'Allow' -or $rules[0].FileSystemRights -ne 'FullControl' -or
            $rules[0].InheritanceFlags -ne [Security.AccessControl.InheritanceFlags]'ContainerInherit,ObjectInherit') {
            throw 'Portable extraction did not receive the private token-user descriptor.'
        }
    } finally { $identity.Dispose() }
    Assert-PortableRecords $Expected (Get-PayloadFiles $Path)
}

function Get-PortableDesktop($Wrapper, [object[]] $Expected) {
    $watch = [Diagnostics.Stopwatch]::StartNew()
    while ($watch.Elapsed.TotalSeconds -lt 60) {
        if ($Wrapper.HasExited) { throw 'The portable wrapper exited before desktop admission.' }
        $rows = @(Get-CimInstance -ClassName Win32_Process -Filter "ParentProcessId=$($Wrapper.Id) AND Name='Rel.AI MCP.exe'")
        if ($rows.Count -gt 1) { throw 'The portable wrapper launched multiple owners.' }
        if ($rows.Count -eq 1) {
            $row = $rows[0]
            $desktop = [Diagnostics.Process]::GetProcessById($row.ProcessId)
            try {
                [void]$desktop.Handle
                $path = $desktop.MainModule.FileName
                if ($desktop.SessionId -ne $Wrapper.SessionId -or $desktop.StartTime -lt $Wrapper.StartTime -or
                    $path -ine $row.ExecutablePath -or (Split-Path -Leaf $path) -cne 'Rel.AI MCP.exe' -or
                    $row.CommandLine.Trim() -ine ('"' + $path + '"')) {
                    throw 'The direct no-argument native desktop identity changed.'
                }
                Assert-PortableExtraction (Split-Path -Parent $path) $Expected
                if ($desktop.HasExited -or $Wrapper.HasExited) { throw 'The portable ownership chain ended early.' }
                return $desktop
            } catch { $desktop.Dispose(); throw }
        }
        Start-Sleep -Milliseconds 150
    }
    throw 'The portable wrapper did not launch the native desktop.'
}

function Invoke-NativePortableProof([string] $Outer, [string] $ExpectedHash, [object[]] $Expected) {
    $repo = 'Kyne0328/rel-ai-chatgpt-web-harness'
    if ($env:GITHUB_ACTIONS -cne 'true' -or $env:RUNNER_ENVIRONMENT -cne 'github-hosted' -or
        $env:RUNNER_OS -cne 'Windows' -or $env:GITHUB_REF -cne 'refs/heads/rust-port' -or
        $env:GITHUB_REPOSITORY -cne $repo -or $env:GITHUB_EVENT_NAME -cne 'push' -or
        [Threading.Thread]::CurrentThread.GetApartmentState() -ne 'STA' -or
        $Work -cne (Join-Path $env:RUNNER_TEMP 'relai-native-portable-standalone') -or
        $Outer -cne (Join-Path $Work "Rel.AI-MCP-Portable-$Version.exe") -or
        $env:GITHUB_WORKFLOW_REF -cne "$repo/.github/workflows/rust-native-desktop-windows-portable.yml@refs/heads/rust-port") {
        throw 'The native portable ownership proof requires the isolated Windows runner.'
    }
    Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
    $releaseFresh = $true
    $currentLifecycle = $true
    $nativePredecessor = $false
    $servicePort = 3333
    $phase = 'setup'
    $local = [Environment]::GetFolderPath('LocalApplicationData')
    $id = 'ec2789f2-8b77-5e50-ae3c-6c12a7aa6ecb'
    $forbidden = @(
        "HKCU:\Software\$id",
        "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\$id",
        (Join-Path $local 'Programs\Rel.AI MCP'),
        (Join-Path ([Environment]::GetFolderPath('Programs')) 'Rel.AI MCP.lnk'),
        (Join-Path ([Environment]::GetFolderPath('DesktopDirectory')) 'Rel.AI MCP.lnk'),
        (Join-Path ([Environment]::GetFolderPath('UserProfile')) '.rel-ai-mcp')
    )
    $registration = Get-RegistrationState
    foreach ($entry in $forbidden) { if (Test-Path -LiteralPath $entry) { throw 'Not a clean Windows runner.' } }
    $profileRoot = Join-Path $Work 'synthetic profile'
    [void](New-Item -ItemType Directory -Path $profileRoot -ErrorAction Stop)
    $state = Join-Path $profileRoot '.rel-ai-mcp'
    $webview = Join-Path $profileRoot 'webview'
    $project = Join-Path $profileRoot 'project'
    $config = Join-Path $state 'config.json'
    $bearer = Join-Path $state '.env'
    $connection = Join-Path $state 'connection.json'
    $inputs = @($config,$bearer,$connection)
    $alias = 'RelaiWindowsProjectsProof'
    $renamed = Join-Path $Work 'Relocated desktop proof.exe'
    [IO.File]::Copy($Outer, $renamed, $false)
    $used = [Collections.Generic.HashSet[string]]::new([StringComparer]::OrdinalIgnoreCase)
    # The relocated launch must perform actual installed effects with the
    # bearer generated by Start, not a credential supplied by the test.
    foreach ($pass in @('fresh','relocated')) {
        $phase = 'pin'
        $reopen = $pass -ne 'fresh'
        $exerciseEffects = $reopen
        $image = if ($reopen) { $renamed } else { $Outer }
        $wrapper = $null
        $desktop = $null
        $pin = [IO.File]::Open($image, 'Open', 'Read', 'Read')
        try {
            if ((Get-Sha256 $image) -cne $ExpectedHash -or -not (Test-LocalPortClosed $servicePort)) {
                throw 'The exact portable entry or service slot is unavailable.'
            }
            $phase = 'direct-launch'
            $launch = [Diagnostics.ProcessStartInfo]::new($image)
            $launch.WorkingDirectory = $profileRoot
            $launch.UseShellExecute = $false
            Set-InstalledDesktopFixtureEnvironment $launch
            $wrapper = [Diagnostics.Process]::Start($launch)
            [void]$wrapper.Handle
            if ($wrapper.MainModule.FileName -ine $image) { throw 'The exact portable image did not launch.' }
            $phase = 'extraction'
            $desktop = Get-PortableDesktop $wrapper $Expected
            $extraction = Split-Path -Parent $desktop.MainModule.FileName
            if (-not $used.Add($extraction)) { throw 'Portable wrapper reused a prior extraction.' }
            $node = Join-Path $extraction 'resources/node-runtime/node.exe'
            $entryPath = Join-Path $extraction 'resources/bin/rel-ai-mcp-http.js'
            if (-not $reopen) {
                $phase = 'explicit-start'
                $button = Wait-InstalledSetupButton $desktop
                if (@($inputs | Where-Object { Test-Path -LiteralPath $_ }).Count -or -not (Test-LocalPortClosed $servicePort)) {
                    throw 'Pristine portable created a service before Start.'
                }
                $button.Invoke()
                $watch = [Diagnostics.Stopwatch]::StartNew()
                while (-not (Test-Path -LiteralPath $connection -PathType Leaf)) {
                    if ($desktop.HasExited -or $wrapper.HasExited -or $watch.Elapsed.TotalSeconds -gt 25) {
                        throw 'Portable did not publish the private local connection.'
                    }
                    Start-Sleep -Milliseconds 150
                }
                foreach ($path in $inputs) { Assert-RegularFile $path 'local profile file' }
                $record = Get-Content -LiteralPath $connection -Raw | ConvertFrom-Json
                if ($record.host -cne '127.0.0.1' -or $record.port -ne $servicePort -or $record.tunnelId -or
                    $record.tunnelProvider -cne 'openai-secure-mcp' -or
                    (Normalize-InstalledServicePath $record.configPath) -ine $config) {
                    throw 'Incorrect first-run local service profile.'
                }
                $credentials = Get-Content -LiteralPath $bearer -Raw
                $match = [regex]::Match($credentials, '(?m)^REL_AI_MCP_TOKEN="?([A-Za-z0-9_-]{43})"?\r?$')
                if (-not $match.Success -or $credentials -notmatch '(?m)^REL_AI_MCP_LOCAL_ONLY=1\r?$') {
                    throw 'Missing private local-only token.'
                }
                $token = $match.Groups[1].Value
            } else {
                $phase = 'saved-dashboard'
                $watch = [Diagnostics.Stopwatch]::StartNew()
                $ready = $false
                while (-not $ready -and $watch.Elapsed.TotalSeconds -lt 45) {
                    $desktop.Refresh()
                    if ($wrapper.HasExited -or $desktop.HasExited) { throw 'Portable dashboard closed unexpectedly.' }
                    if ($desktop.MainWindowHandle -ne [IntPtr]::Zero) {
                        try {
                            $view = [System.Windows.Automation.AutomationElement]::FromHandle($desktop.MainWindowHandle)
                            $ready = $view -and $view.Current.ProcessId -eq $desktop.Id -and
                                (Test-VisibleName $view 'Projects') -and (Test-VisibleName $view 'Configuration is healthy.') -and
                                (Test-VisibleName $view '1 configured project') -and (Test-VisibleName $view $alias)
                        } catch [System.Windows.Automation.ElementNotAvailableException] { }
                    }
                    if (-not $ready) { Start-Sleep -Milliseconds 200 }
                }
                if (-not $ready) { throw 'The relocated Portable did not reuse its configured workspace.' }
            }
            $phase = 'authenticated-owner'
            Assert-PristineServiceCredentials $bearer
            $current = @($inputs | ForEach-Object { Get-Sha256 $_ })
            if (-not $reopen) { $before = $current }
            elseif (Compare-Object $before $current -SyncWindow 0) {
                throw 'The relocated Portable changed a saved profile input before its effects.'
            }
            $child = Get-InstalledEffectOwner $desktop $node $entryPath
            Assert-InstalledNativeService $desktop.Id $node $entryPath $token
            if ($exerciseEffects) {
                $phase = 'clipboard'
                Assert-InstalledNativeClipboard $token $alias
                $phase = 'computer'
                $testMarker = 'RELAI_NATIVE_PORTABLE_FRESH_BEARER'
                $savedMarker = [Environment]::GetEnvironmentVariable($testMarker, 'Process')
                try {
                    [Environment]::SetEnvironmentVariable($testMarker, '1', 'Process')
                    Assert-InstalledNativeComputer $token $alias
                } finally {
                    [Environment]::SetEnvironmentVariable($testMarker, $savedMarker, 'Process')
                }
            }
            $phase = 'child-continuity'
            $same = Get-InstalledEffectOwner $desktop $node $entryPath
            if ($wrapper.HasExited -or $same.ProcessId -ne $child.ProcessId -or $same.CreationDate -ne $child.CreationDate) {
                throw 'The original Portable service changed.'
            }
            Assert-PortableExtraction $extraction $Expected
            $phase = 'normal-close'
            if (-not $desktop.CloseMainWindow() -or -not $desktop.WaitForExit(15000) -or $desktop.ExitCode -ne 0) {
                throw 'The portable app did not close normally.'
            }
            Wait-InstalledServiceStopped $desktop.Id $node
            $phase = 'wrapper-drain'
            if (-not $wrapper.WaitForExit(30000) -or $wrapper.ExitCode -ne 0 -or
                (Test-Path -LiteralPath $extraction) -or (Get-Sha256 $image) -cne $ExpectedHash) {
                throw 'The original wrapper did not retire its exact extraction cleanly.'
            }
            $phase = 'profile'
            $after = @($inputs | ForEach-Object { Get-Sha256 $_ })
            if (Compare-Object $before $after -SyncWindow 0) { throw 'The private portable profile changed.' }
            foreach ($entry in $forbidden) { if (Test-Path -LiteralPath $entry) { throw 'Unexpected installation state.' } }
            if ((Get-RegistrationState) -cne $registration) { throw 'Portable altered registered paths.' }
            if (-not $reopen) {
                # Explicit consent for this runner's own disposable project only.
                [void](New-Item -ItemType Directory -Path $project -ErrorAction Stop)
                $policy = Get-Content -LiteralPath $config -Raw | ConvertFrom-Json
                $policy.workspaces = @{ $alias = @{ path = $project } }
                if ($policy.computerControl.enabled) { throw 'Computer consent must default to off.' }
                $policy.computerControl = @{enabled = $true; approvedApps = @()}
                [IO.File]::WriteAllText($config, ($policy | ConvertTo-Json -Depth 30), [Text.UTF8Encoding]::new($false))
                $before[0] = Get-Sha256 $config
            }
        } catch {
            throw "Native portable verification failed (pass=$pass phase=$phase)."
        } finally {
            # Do not touch any other window/process or recursively clean up a
            # stale extraction. The disposable runner owns failure teardown.
            if ($desktop) {
                if (-not $desktop.HasExited) { [void]$desktop.CloseMainWindow() }
                $desktop.Dispose()
            }
            if ($wrapper) { $wrapper.Dispose() }
            $pin.Dispose()
        }
    }
    Write-Host "RELAI_WINDOWS_NATIVE_PORTABLE_STANDALONE=sha256=$ExpectedHash no-args private-setup relocated original-bearer saved-profile child-bound-auth all-17 normal-close extraction-retired registration-unchanged"
}
