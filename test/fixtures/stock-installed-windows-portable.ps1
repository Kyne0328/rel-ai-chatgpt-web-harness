# Loaded by the existing stock release verifier only after its guarded NSIS
# work. Every Portable process still starts through the completed outer EXE.
function Assert-PortablePath([string] $RootPath, [string] $ChildPath) {
    $relative = [IO.Path]::GetRelativePath($RootPath, $ChildPath)
    if ([IO.Path]::IsPathRooted($relative) -or $relative -eq '.' -or $relative.Split('\')[0] -eq '..') {
        throw 'The live Portable extraction is outside its owned temporary root.'
    }
    $directory = $RootPath
    foreach ($part in $relative.Split('\')) {
        $directory = Join-Path $directory $part
        $item = Get-Item -LiteralPath $directory -Force
        if (-not $item.PSIsContainer -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            throw 'The live Portable extraction must use ordinary directories.'
        }
    }
}

function Get-PortableChild([Diagnostics.Process] $Parent, [string] $Name, [string] $Image = '', [ref] $FailureStep) {
    $rows = @(Get-CimInstance Win32_Process -Filter "ParentProcessId = $($Parent.Id)" | Where-Object {
        $_.Name -ieq $Name -and (-not $Image -or $_.ExecutablePath -ieq $Image)
    })
    if ($rows.Count -gt 1) {
        if ($FailureStep) { $FailureStep.Value = 'extraction-child-ambiguous' }
        throw 'The exact Portable parent has ambiguous children.'
    }
    if ($rows.Count -eq 1) { return $rows[0] }
}

function Open-PortableProcess($Row, [Diagnostics.Process] $Parent, [string] $Image) {
    $process = [Diagnostics.Process]::GetProcessById($Row.ProcessId)
    try {
        $handle = $process.SafeHandle
        if ($handle.IsInvalid -or $handle.IsClosed -or $process.HasExited -or $Parent.HasExited -or
            $process.SessionId -ne $Parent.SessionId -or $process.StartTime -lt $Parent.StartTime -or
            $process.MainModule.FileName -ine $Image) { throw 'The live Portable child identity was not retained.' }
        return $process
    } catch { $process.Dispose(); throw }
}

# Query only the visible final Main's embedded Crashpad child. Project no
# command line, retain no file handles, and never let sampling affect a verdict.
function Open-PortableHandlerObservation([Diagnostics.Process] $Main, [IntPtr] $Window, [string] $Image) {
    $held = $null
    try {
        if ($Window -eq [IntPtr]::Zero) { $Window = $Main.MainWindowHandle }
        if (-not [RelaiStockInstalledClipboard]::OwnsPortableWindow($Window, $Main)) { return }
        $filter = "ParentProcessId = $($Main.Id) AND SessionId = $($Main.SessionId) AND " +
            "Name = 'Rel.AI MCP Portable Electron.exe' AND " +
            'CommandLine LIKE ''"%Rel.AI MCP Portable Electron.exe" --type=crashpad-handler % --initial-client-data=%'''
        $beforeQuery = [DateTime]::UtcNow.ToFileTimeUtc()
        $rows = @(Get-CimInstance Win32_Process -Filter $filter -Property ProcessId -OperationTimeoutSec 1 -ErrorAction Stop |
            Select-Object -First 2)
        if ($rows.Count -ne 1) { return }
        $candidate = [uint32]$rows[0].ProcessId
        $held = [RelaiStockInstalledClipboard]::HoldPortableObservation($Main, $candidate, $Image, $beforeQuery)
        if (-not $held) { return }
        # Recheck the role and direct parent with the child handle retained.
        $again = @(Get-CimInstance Win32_Process -Filter "$filter AND ProcessId = $candidate" -Property ProcessId -OperationTimeoutSec 1 -ErrorAction Stop |
            Select-Object -First 2)
        if ($again.Count -ne 1 -or $again[0].ProcessId -ne $candidate -or
            -not [RelaiStockInstalledClipboard]::LivePortableObservation($held) -or
            -not [RelaiStockInstalledClipboard]::OwnsPortableWindow($Window, $Main)) { return }
        $result = $held
        $held = $null
        return $result
    } catch { }
    finally { if ($held) { $held.Dispose() } }
}

function Assert-PortableArgv($Row, [string] $Image, [string[]] $Expected) {
    $parts = [RelaiStockInstalledClipboard]::ParsePortableCommand([string]$Row.CommandLine)
    if ($parts.Count -ne $Expected.Count + 1 -or $parts[0] -ine $Image) {
        throw 'The Portable launcher command shape changed.'
    }
    for ($i = 0; $i -lt $Expected.Count; $i++) {
        if (-not [string]::Equals($parts[$i + 1], $Expected[$i], [StringComparison]::Ordinal)) {
            throw 'The Portable argument vector changed.'
        }
    }
}

function Read-PortableDispatch($Observer, [Diagnostics.Process] $Wrapper, [Diagnostics.Process] $Inner, [string] $Action, $Correlations, [int[]] $ExcludedPids) {
    if ($Wrapper.HasExited -or -not [RelaiStockInstalledClipboard]::IsPortableObserverPeer($Observer, $Inner)) {
        throw 'The Portable observer did not originate in the exact live inner launcher.'
    }
    $line = [RelaiStockInstalledClipboard]::ReadLauncherLine($Observer, 5000)
    if ($Wrapper.HasExited -or -not [RelaiStockInstalledClipboard]::IsPortableObserverPeer($Observer, $Inner)) {
        throw 'The Portable observer changed during receipt collection.'
    }
    Assert-StockClipboardDispatch $line $Action $Correlations $ExcludedPids
}

function Test-PortableInnerFiles([string] $RootPath, $Pins) {
    foreach ($name in $Pins.Keys) {
        Assert-SameFile (Join-Path $RootPath $name) $Pins[$name]
    }
    foreach ($name in @('resources\app-update.yml', 'resources\relai-windows-bootstrap.json', 'Rel.AI MCP Electron.exe', 'latest.yml')) {
        if (Test-Path -LiteralPath (Join-Path $RootPath $name)) {
            throw 'The actual Portable extraction contains installer or updater metadata.'
        }
    }
}

function Invoke-PortableClipboardRound($Observer, $Wrapper, $Inner, $Runtime, $ServiceProcess, [bool] $Withhold, [ref] $FailureStep) {
    $FailureStep.Value = 'clipboard-seed'
    $nonce = [Guid]::NewGuid().ToString('N')
    $seed = "relai-portable-$nonce-seed"
    $value = "relai-portable-$nonce-value-" + [char]0x03C0 + [char]0x4E2D +
        'e' + [char]0x0301 + [char]::ConvertFromUtf32(0x1F642)
    $correlations = [Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
    $excluded = @($Wrapper.Id, $Inner.Id, $Runtime.Id, $ServiceProcess.Id)
    $attempted = $false
    $completed = $false
    try {
        # The negative has no destructive public action. Seed the expected value
        # and observe one real positive Read before denying the same binding.
        $attempted = $true
        if ($Withhold) { [RelaiStockInstalledClipboard]::Seed($value) }
        else {
            [RelaiStockInstalledClipboard]::Seed($seed)
            if (-not [RelaiStockInstalledClipboard]::ContainsOwnedValue($seed)) {
                throw 'The owned Portable Clipboard seed was lost.'
            }
            $FailureStep.Value = 'clipboard-write-reply'
            Assert-StockClipboardValue (Get-StockClipboardReply 4711 'clipboard_write' $value) 'clipboard_write' $value
            $FailureStep.Value = 'clipboard-write-dispatch'
            Read-PortableDispatch $Observer $Wrapper $Inner 'clipboard_write' $correlations $excluded
            $FailureStep.Value = 'clipboard-write-value'
            if (-not [RelaiStockInstalledClipboard]::ContainsOwnedValue($value)) {
                throw 'The actual Portable Write did not commit the owned value.'
            }
        }
        $FailureStep.Value = 'clipboard-read-reply'
        Assert-StockClipboardValue (Get-StockClipboardReply 4712 'clipboard_read') 'clipboard_read' $value
        $FailureStep.Value = 'clipboard-read-dispatch'
        Read-PortableDispatch $Observer $Wrapper $Inner 'clipboard_read' $correlations $excluded
        $FailureStep.Value = 'clipboard-withheld'
        if ($Withhold) { Assert-StockClipboardOwnerWithheld $ServiceProcess $value }
        $completed = $true
    } finally {
        if ($attempted) {
            if ($completed) { $FailureStep.Value = 'clipboard-clear' }
            $cleared = [RelaiStockInstalledClipboard]::ClearOwnedValue($seed, $value)
            if ($completed -and -not $cleared) { throw 'The Portable Clipboard fixture did not clean its owned value.' }
        }
    }
}

# Report only fixed observations of the same already-retained processes.
# An inner status of 119 does not attest that a successor was admitted.
function Set-PortableLogoutSuccessorWaitFailure($Wrapper, $Inner, [ref] $FailureStep) {
    if ($Inner.HasExited) {
        $FailureStep.Value = 'logout-successor-inner-exited'
        try {
            if ($Inner.ExitCode -eq 119) { $FailureStep.Value = 'logout-successor-inner-exit-119' }
            elseif ($Inner.ExitCode -eq 78) { $FailureStep.Value = 'logout-successor-inner-exit-78' }
        } catch { }
    } elseif ($Wrapper.HasExited) {
        $FailureStep.Value = 'logout-successor-outer-exited'
    } else {
        $FailureStep.Value = 'logout-successor-timeout-live'
    }
}

function Invoke-PortableKeepDataLogout($Wrapper, $Inner, $Runtime, $Service, [string[]] $ArgsToKeep, [string] $LifecycleFile, [ref] $FailureStep, [ref] $Observation) {
    $FailureStep.Value = 'logout-profile-input'
    $config = Join-Path $state 'config.json'
    $localData = Join-Path $state 'portable-keep-data.txt'
    $local = [IO.File]::Open($localData, 'CreateNew', 'Write', 'None')
    try { $local.WriteByte(42) } finally { $local.Dispose() }
    $configInput = Get-ExactFile $config
    $dataInput = Get-ExactFile $localData
    $before = Get-Content -LiteralPath $LifecycleFile -Raw | ConvertFrom-Json
    $invoked = $null
    $phase = 'portable-ui'
    $FailureStep.Value = 'logout-ui'
    Invoke-InstalledLogoutUi $Runtime $Service ([ref]$phase) ([ref]$invoked)
    $FailureStep.Value = 'logout-old-drain'
    if (-not $Runtime.WaitForExit(95000) -or $Runtime.ExitCode -ne 119 -or -not $Service.WaitForExit(5000) -or
        $Wrapper.HasExited -or $Inner.HasExited) { throw 'The same Portable wrapper did not retire its former Main and Utility.' }
    Assert-PortClosed 'Portable Logout previous owner drained'
    $next = $null
    try {
        $watch = [Diagnostics.Stopwatch]::StartNew()
        $last = $null
        do {
            $FailureStep.Value = 'logout-successor-query'
            if ($Wrapper.HasExited -or $Inner.HasExited) {
                Set-PortableLogoutSuccessorWaitFailure $Wrapper $Inner $FailureStep
                throw 'The original Portable wrapper closed before replacement.'
            }
            $row = Get-PortableChild $Inner 'Rel.AI MCP Portable Electron.exe' $electron
            if ($row) {
                $FailureStep.Value = 'logout-successor-identity'
                Assert-PortableArgv $row $electron $ArgsToKeep
                if (-not $next) { $next = Open-PortableProcess $row $Inner $electron }
                if ($next.Id -ne $row.ProcessId -or $next.Id -eq $Runtime.Id -or $next.HasExited -or
                    $next.StartTime.ToUniversalTime() -lt $invoked) {
                    throw 'Portable Logout did not create a distinct same-wrapper Main.'
                }
                $FailureStep.Value = 'logout-setup'
                $view = Get-InstalledLogoutSetupState $next $invoked
                if ($view.Step -ceq 'setup-ready') {
                    if ($last -and $last.Hwnd -eq $view.Hwnd -and $last.StartedAt -eq $view.StartedAt) { break }
                    $last = $view
                } else { $last = $null }
            }
            Start-Sleep -Milliseconds 150
        } while ($watch.Elapsed.TotalSeconds -lt 40)
        if ($next) { $FailureStep.Value = 'logout-setup' }
        else { Set-PortableLogoutSuccessorWaitFailure $Wrapper $Inner $FailureStep }
        if (-not $next -or -not $last -or $watch.Elapsed.TotalSeconds -ge 40) {
            throw 'The actual Portable replacement did not reach stable unconfigured Setup.'
        }
        $FailureStep.Value = 'logout-preservation'
        Assert-PortClosed 'Portable Logout replacement Setup'
        $saved = Get-Content -LiteralPath $LifecycleFile -Raw | ConvertFrom-Json
        if ($saved.running -ne $true -or -not $saved.launchId -or $saved.launchId -ceq $before.launchId -or
            $saved.launchCount -ne ($before.launchCount + 1) -or -not $saved.lastCleanExitAt -or
            $saved.lastCleanExitAt -ceq $before.lastCleanExitAt) {
            throw 'Portable Logout did not preserve the original profile across the wrapper handoff.'
        }
        foreach ($name in @('.env', 'connection.json', '.env.bak', 'connection.json.bak')) {
            if (Test-Path -LiteralPath (Join-Path $state $name)) { throw 'Portable Logout retained old connection material.' }
        }
        Assert-SameFile $config $configInput
        Assert-SameFile $localData $dataInput
        $Observation.Value = Open-PortableHandlerObservation $next $last.Hwnd $electron
        $view = Get-InstalledLogoutSetupState $next $invoked
        if ($view.Step -cne 'setup-ready' -or $view.Hwnd -ne $last.Hwnd -or $view.StartedAt -ne $last.StartedAt -or
            $Wrapper.HasExited -or $Inner.HasExited) { throw 'Portable Logout replacement changed during proof.' }
        # Close the exact renderer-witnessed Setup HWND, not a process
        # MainWindowHandle guess that can identify a retired splash window.
        $FailureStep.Value = 'logout-close'
        if (-not [RelaiStockInstalledClipboard]::ClosePortableSetupWindow($view.Hwnd, $next) -or
            -not $next.WaitForExit(95000) -or $next.ExitCode -ne 0) {
            throw 'The exact Portable Setup did not close normally.'
        }
    } finally {
        if ($next) { $next.Dispose() }
    }
}

function Invoke-ExactPortableWrapper([string] $Outer, $OuterInput, $Pins, [bool] $Withhold, [ref] $FailureStep) {
    $phase = 'guard'
    $FailureStep.Value = 'profile-guard'
    $failed = $false
    $ownedTemp = Join-Path $TestRoot $(if ($Withhold) { 'portable-withheld-temp' } else { 'portable-positive-temp' })
    $state = New-StockClipboardProfile $(if ($Withhold) { 'portable-withheld-state' } else { 'portable-positive-state' })
    $config = Join-Path $state 'config.json'
    $lifecycle = Join-Path $profile 'desktop-lifecycle.json'
    $outerProcess = $null
    $inner = $null
    $runtime = $null
    $serviceProcess = $null
    $observer = $null
    $handler = $null
    $extracted = $null
    try {
        if (Test-Path -LiteralPath $ownedTemp) { throw 'The Portable fixture root is not fresh.' }
        [void][IO.Directory]::CreateDirectory($ownedTemp)
        $portProbe = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback, 0)
        $portProbe.Start()
        try { $port = $portProbe.LocalEndpoint.Port } finally { $portProbe.Stop() }
        $token = [Guid]::NewGuid().ToString('N')
        $mcp = "http://127.0.0.1:$port/mcp"
        $health = "http://127.0.0.1:$port/health"
        $portableConfig = [Text.Encoding]::UTF8.GetString($baseConfig) | ConvertFrom-Json -AsHashtable
        $portableConfig['stateDir'] = $state
        $portableConfig['computerControl'] = @{ enabled = $true }
        $portableConfig | ConvertTo-Json -Depth 5 -Compress | Set-Content -LiteralPath $config -Encoding utf8NoBOM
        Assert-StockClipboardProfile $state
        [IO.File]::WriteAllLines((Join-Path $state '.env'), [string[]]@("REL_AI_MCP_PORT=$port", "REL_AI_MCP_TOKEN=$token", 'REL_AI_MCP_LOCAL_ONLY=1'))
        $beforeProfile = Get-Content -LiteralPath $lifecycle -Raw | ConvertFrom-Json -AsHashtable
        $beforeProfile['keepRunningOnClose'] = $false
        $beforeProfile['autoDownloadUpdates'] = $false
        $beforeProfile | ConvertTo-Json -Compress | Set-Content -LiteralPath $lifecycle -Encoding utf8NoBOM
        Assert-PortClosed 'before exact Portable launch'
        $phase = 'outer'
        $FailureStep.Value = 'observer-prepare'
        $observerNonce = [Guid]::NewGuid().ToString('N')
        $observer = [RelaiStockInstalledClipboard]::NewPortableObserver($observerNonce)
        $connected = $observer.WaitForConnectionAsync()
        $start = [Diagnostics.ProcessStartInfo]::new($Outer)
        $start.UseShellExecute = $false
        $start.WorkingDirectory = $TestRoot
        $start.Environment['TEMP'] = $ownedTemp
        $start.Environment['TMP'] = $ownedTemp
        $start.Environment['REL_AI_MCP_STATE_DIR'] = $state
        $start.Environment['REL_AI_MCP_CONFIG'] = $config
        $start.Environment['REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH'] = '1'
        $start.Environment['REL_AI_ACCEPTANCE_PORTABLE_OBSERVER_NONCE'] = $observerNonce
        foreach ($key in @('REL_AI_ELECTRON_DEV_USER_DATA', 'PORTABLE_EXECUTABLE_DIR', 'PORTABLE_EXECUTABLE_FILE',
            'PORTABLE_EXECUTABLE_APP_FILENAME', 'REL_AI_DESKTOP_SMOKE_NONCE')) { [void]$start.Environment.Remove($key) }
        # Unknown inert application argument with whitespace and a BMP scalar,
        # passed through the real outer extractor via its original argv.
        $arguments = [string[]]@('--relai-portable-argv=space ' + [char]0x4E2D)
        foreach ($argument in $arguments) { $start.ArgumentList.Add($argument) }
        $FailureStep.Value = 'outer-start'
        try {
            $outerProcess = [Diagnostics.Process]::Start($start)
            if ($null -eq $outerProcess) { throw 'The exact relocated Portable wrapper did not return a process.' }
            $FailureStep.Value = 'outer-handle'
            $outerHandle = $outerProcess.SafeHandle
        } catch {
            if (Test-StockPortableLaunchAccessDenied $_.Exception) {
                if ($FailureStep.Value -ceq 'outer-start') { $FailureStep.Value = 'outer-start-access-denied' }
                else { $FailureStep.Value = 'outer-handle-access-denied' }
            }
            throw
        }
        if (-not $outerHandle -or $outerHandle.IsInvalid -or $outerHandle.IsClosed) {
            throw 'The exact relocated Portable wrapper handle was not retained.'
        }
        $FailureStep.Value = 'outer-exited'
        if ($outerProcess.HasExited) { throw 'The relocated Portable wrapper exited before image observation.' }
        $FailureStep.Value = 'outer-image-unavailable'
        $outerImage = [RelaiStockInstalledClipboard]::ObservePortableOuterImage($outerHandle, [uint32]$outerProcess.Id, $Outer)
        if ($outerProcess.HasExited) {
            $FailureStep.Value = 'outer-exited'
            throw 'The relocated Portable wrapper exited during image observation.'
        }
        if ($outerImage -cne 'outer-image-verified') {
            $FailureStep.Value = $outerImage
            throw 'The exact relocated Portable wrapper image was not observed.'
        }
        $phase = 'extraction'
        $FailureStep.Value = 'extraction-child'
        # The stock wrapper unpacks app-64.7z and copies the staged tree
        # before it launches the child. Give that work its own bounded
        # window, separate from the Dashboard readiness deadline.
        $extractionLimitSeconds = 120
        $extractionWatch = [Diagnostics.Stopwatch]::StartNew()
        do {
            if ($outerProcess.HasExited) {
                $FailureStep.Value = 'extraction-outer-exited'
                throw 'The Portable wrapper exited before measured extraction.'
            }
            $FailureStep.Value = 'extraction-child-query'
            $row = Get-PortableChild $outerProcess 'Rel.AI MCP.exe' -FailureStep $FailureStep
            if ($row -and $extractionWatch.Elapsed.TotalSeconds -lt $extractionLimitSeconds) {
                $FailureStep.Value = 'extraction-identity'
                $extracted = Split-Path -Parent $row.ExecutablePath
                Assert-PortablePath $ownedTemp $extracted
                $launcher = Join-Path $extracted 'Rel.AI MCP.exe'
                Assert-PortableArgv $row $launcher $arguments
                $inner = Open-PortableProcess $row $outerProcess $launcher
                $innerHandle = $inner.SafeHandle
                break
            }
            $FailureStep.Value = 'extraction-child'
            if ($extractionWatch.Elapsed.TotalSeconds -lt $extractionLimitSeconds) { Start-Sleep -Milliseconds 150 }
        } while ($extractionWatch.Elapsed.TotalSeconds -lt $extractionLimitSeconds)
        if (-not $inner) {
            # No row was admitted before the deadline. Observe only the held
            # wrapper; never infer that a child did not run between samples.
            if ($outerProcess.HasExited) { $FailureStep.Value = 'extraction-outer-exited' }
            else { $FailureStep.Value = 'extraction-timeout-live' }
            throw 'The exact Portable child was not observed.'
        }
        $FailureStep.Value = 'extraction-files'
        Test-PortableInnerFiles $extracted $Pins
        Assert-SameFile $Outer $OuterInput
        # Supply the independently pinned extracted layout to the existing,
        # strict authenticated service/Setup/package identity assertions.
        $Install = $extracted
        $electron = Join-Path $extracted 'Rel.AI MCP Portable Electron.exe'
        $backendPath = Join-Path $extracted $desktopBackendRelative
        $backendInput = $Pins[$desktopBackendRelative]
        $phase = 'dashboard'
        $FailureStep.Value = 'dashboard'
        $watch = [Diagnostics.Stopwatch]::StartNew()
        do {
            if ($outerProcess.HasExited -or $inner.HasExited) { throw 'The ordinary Portable launcher exited before Dashboard.' }
            $row = Get-PortableChild $inner 'Rel.AI MCP Portable Electron.exe' $electron
            if ($row) {
                Assert-PortableArgv $row $electron $arguments
                if (-not $runtime) { $runtime = Open-PortableProcess $row $inner $electron }
                $runtime.Refresh()
                if ($runtime.HasExited -or $runtime.Id -ne $row.ProcessId) { throw 'The Portable Main changed before admission.' }
                if ($runtime.MainWindowHandle -ne [IntPtr]::Zero -and
                    $runtime.MainWindowTitle -ceq "Overview $([char]0x00b7) Rel.AI MCP" -and (Test-Ready)) { break }
            }
            Start-Sleep -Milliseconds 150
        } while ($watch.Elapsed.TotalSeconds -lt 40)
        if (-not $runtime -or $watch.Elapsed.TotalSeconds -ge 40) { throw 'The real Portable Dashboard was not ready.' }
        $FailureStep.Value = 'observer-peer'
        if (-not $connected.Wait(5000) -or -not [RelaiStockInstalledClipboard]::IsPortableObserverPeer($observer, $inner)) {
            throw 'The private Portable observer was not joined to its exact original inner launcher.'
        }
        $FailureStep.Value = 'service-owner'
        $ownedListener = @(Get-NetTCPConnection -LocalAddress '127.0.0.1' -LocalPort $port -State Listen -ErrorAction Stop)
        if ($ownedListener.Count -ne 1) { throw 'The Portable service listener was not exclusive.' }
        $serviceRow = Get-CimInstance Win32_Process -Filter "ProcessId = $($ownedListener[0].OwningProcess)"
        if (-not $serviceRow -or $serviceRow.ParentProcessId -ne $runtime.Id -or $serviceRow.ExecutablePath -ine $electron) {
            throw 'The listener was not the original Portable Utility.'
        }
        $serviceProcess = Open-PortableProcess $serviceRow $runtime $electron
        $FailureStep.Value = 'service-auth'
        Assert-StockClipboardService $serviceProcess
        if ($Withhold) { $handler = Open-PortableHandlerObservation $runtime ([IntPtr]::Zero) $electron }
        $phase = 'clipboard'
        Invoke-PortableClipboardRound $observer $outerProcess $inner $runtime $serviceProcess $Withhold $FailureStep
        $FailureStep.Value = 'post-clipboard-files'
        Test-PortableInnerFiles $extracted $Pins
        if ($Withhold) {
            $phase = 'negative-close'
            $FailureStep.Value = 'negative-close'
            if (-not $runtime.CloseMainWindow() -or -not $runtime.WaitForExit(95000) -or -not $serviceProcess.WaitForExit(5000)) {
                throw 'The withheld Portable fixture did not drain on normal close.'
            }
        } else {
            $phase = 'logout'
            Invoke-PortableKeepDataLogout $outerProcess $inner $runtime $serviceProcess $arguments $lifecycle $FailureStep ([ref]$handler)
        }
        $phase = 'cleanup'
        $FailureStep.Value = 'wrapper-inner-exit'
        if (-not $inner.WaitForExit(5000)) { throw 'The measured Portable launcher did not exit.' }
        $FailureStep.Value = 'wrapper-outer-exit'
        if (-not $outerProcess.WaitForExit(8000)) { throw 'The exact Portable wrapper did not exit.' }
        if (-not $Withhold) {
            $FailureStep.Value = 'wrapper-inner-status'
            if ($inner.ExitCode -ne 0) { throw 'The measured Portable launcher did not exit normally.' }
            $FailureStep.Value = 'wrapper-outer-status'
            if ($outerProcess.ExitCode -ne 0) { throw 'The exact Portable wrapper did not exit normally.' }
        }
        $FailureStep.Value = 'wrapper-observer-eof'
        if ($null -ne [RelaiStockInstalledClipboard]::ReadLauncherLine($observer, 2500)) {
            throw 'The original Portable observer did not retire.'
        }
        $FailureStep.Value = 'wrapper-extraction-retirement'
        if (Test-Path -LiteralPath $extracted) {
            # The verdict is already final. Inspect only fixed, bounded
            # metadata if a safe handle is available after the failure.
            try {
                $FailureStep.Value = [RelaiStockInstalledClipboard]::ObservePortableResidue($ownedTemp, $extracted)
                if ($FailureStep.Value -ceq 'wrapper-extraction-electron-image' -and $handler) {
                    $FailureStep.Value = [RelaiStockInstalledClipboard]::ObservePortableExitOrder($innerHandle, $outerHandle, $handler)
                }
            } catch { }
            throw 'The exact Portable extraction did not retire.'
        }
        $FailureStep.Value = 'wrapper-port'
        Assert-PortClosed 'after exact Portable wrapper drain'
        $FailureStep.Value = 'wrapper-source-image'
        Assert-SameFile $Outer $OuterInput
    } catch { $failed = $true }
    finally {
        # Terminate only the tree obtained from the exact created wrapper, and
        # only on fixture failure. A forced close never supplies evidence.
        if ($outerProcess) {
            try { if (-not $outerProcess.HasExited) { $outerProcess.Kill($true); [void]$outerProcess.WaitForExit(5000) } }
            catch { $failed = $true }
        }
        foreach ($process in @($serviceProcess, $runtime, $inner, $outerProcess)) {
            if ($process) { $process.Dispose() }
        }
        if ($handler) { $handler.Dispose() }
        if ($observer) { $observer.Dispose() }
    }
    if ($failed) { throw "The exact Portable ownership fixture failed (phase=$phase)." }
}


function Test-StockPortableLaunchAccessDenied([Exception] $ErrorRecord) {
    $cause = $ErrorRecord.GetBaseException()
    return $cause -is [ComponentModel.Win32Exception] -and $cause.NativeErrorCode -eq 5
}

# The nested verifiers set these literals before their existing assertions.
# Never surface their exceptions, file paths, arguments or private observations.
function Get-StockPortableFailureDetail([string] $Step) {
    if ($Step -cin @(
        'profile-guard', 'observer-prepare', 'outer-start', 'outer-start-access-denied', 'outer-handle',
        'outer-handle-access-denied', 'outer-exited', 'outer-image-unavailable', 'outer-image-access-denied',
        'outer-image-mismatch', 'extraction-child', 'extraction-outer-exited', 'extraction-child-query',
        'extraction-child-ambiguous', 'extraction-timeout-live', 'extraction-identity', 'extraction-files',
        'dashboard', 'observer-peer', 'service-owner', 'service-auth',
        'clipboard-seed', 'clipboard-write-reply', 'clipboard-write-dispatch', 'clipboard-write-value',
        'clipboard-read-reply', 'clipboard-read-dispatch', 'clipboard-withheld', 'clipboard-clear',
        'post-clipboard-files', 'negative-close', 'logout-profile-input', 'logout-ui', 'logout-old-drain',
        'logout-successor-query', 'logout-successor-outer-exited', 'logout-successor-inner-exited',
        'logout-successor-inner-exit-119', 'logout-successor-inner-exit-78', 'logout-successor-timeout-live',
        'logout-successor-identity', 'logout-setup', 'logout-preservation',
        'logout-close', 'wrapper-inner-exit', 'wrapper-outer-exit', 'wrapper-inner-status',
        'wrapper-outer-status', 'wrapper-observer-eof', 'wrapper-extraction-retirement',
        'wrapper-extraction-empty-root', 'wrapper-extraction-child-directory', 'wrapper-extraction-file-entry',
        'wrapper-extraction-readonly-file', 'wrapper-extraction-reparse-entry',
        'wrapper-extraction-both-images', 'wrapper-extraction-launcher-image', 'wrapper-extraction-electron-image',
        'wrapper-extraction-electron-image-handler-before-inner', 'wrapper-extraction-electron-image-handler-between-exits',
        'wrapper-extraction-electron-image-handler-after-outer', 'wrapper-extraction-electron-image-handler-still-live',
        'wrapper-extraction-wer-module', 'wrapper-extraction-runtime-module', 'wrapper-extraction-runtime-data',
        'wrapper-port', 'wrapper-source-image', 'archive-final-image'
    )) { return " step=$Step" }
    return ''
}

function Assert-ExactShippedPortable {
    $phase = 'archive'
    $failureStep = ''
    $pin = $null
    $failed = $false
    try {
        $ownPath = Join-Path (Split-Path -Parent $Artifact) "Rel.AI-MCP-Portable-$version.exe"
        if ($PortableArtifact -ine $ownPath) { throw 'Expected the same-build canonical Portable output.' }
        $pin = [IO.File]::Open($PortableArtifact, 'Open', 'Read', 'Read')
        $outerInput = Get-ExactFile $PortableArtifact
        if ($outerInput.Sha -cne $PortableSha) { throw 'The completed Portable source bytes changed.' }
        $members = @'
import assert from 'node:assert/strict';
import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { spawnSync } from 'node:child_process';
import { extractExactMembers } from './scripts/windows-bootstrap-package.mjs';
try {
  const [archive, scratch, version, backendSha, asarSha] = process.argv.slice(1);
  const zip = path.join(process.env.ProgramFiles, '7-Zip', '7z.exe');
  const nested = '$PLUGINSDIR/app-64.7z';
  const outer = path.join(scratch, 'portable-proof-outer');
  const inner = path.join(scratch, 'portable-proof-inputs');
  const backend = 'resources/bin/relai-native/desktop-backend/relai-mcp.exe';
  const asar = 'resources/app.asar';
  const inventory = 'resources/relai-windows-portable-bootstrap.json';
  const names = ['Rel.AI MCP.exe', 'Rel.AI MCP Portable Electron.exe', backend, asar, inventory];
  extractExactMembers({ zip, type:'Nsis', archive, directory:outer, members:[nested] });
  const payload = path.join(outer,nested);
  const listed = spawnSync(zip,['l','-slt','-sccUTF-8','--',payload],{encoding:'utf8',maxBuffer:4*1024*1024,windowsHide:true,timeout:45_000});
  assert.equal(listed.status,0);
  const forbidden = new Set(['rel.ai mcp electron.exe','resources/app-update.yml','resources/relai-windows-bootstrap.json','latest.yml']);
  const members = listed.stdout.split(/\r?\n/).filter(line=>line.startsWith('Path = ')).slice(1)
    .map(line=>line.slice(7).replaceAll('\\','/').toLowerCase());
  assert(!members.some(name=>forbidden.has(name)));
  extractExactMembers({zip,type:'7z',archive:payload,directory:inner,members:names});
  const pins = {};
  for (const name of names) {
    const file = path.join(inner,name);
    const info = fs.lstatSync(file);
    assert(info.isFile() && info.size > 0 && info.size <= 512*1024*1024 && fs.realpathSync(file) === file);
    pins[name] = {bytes:info.size,sha:crypto.createHash('sha256').update(fs.readFileSync(file)).digest('hex')};
  }
  assert.equal(pins[backend].sha,backendSha);
  assert.equal(pins[asar].sha,asarSha);
  assert(pins[inventory].bytes <= 4096);
  const record = JSON.parse(fs.readFileSync(path.join(inner,inventory),'utf8'));
  assert.equal(record.schemaVersion,1);
  assert.equal(record.role,'windows-portable-bootstrap');
  assert.equal(record.version,version);
  for (const [key,name] of Object.entries({launcher:names[0],electron:names[1],backend,asar})) {
    assert.equal(record[key].sha256,pins[name].sha);
    assert.equal(record[key].size,pins[name].bytes);
  }
  // The strict PowerShell consumer uses case-sensitive ordered hashtables.
  process.stdout.write(JSON.stringify(Object.fromEntries(Object.entries(pins).map(([name,pin])=>[name.replaceAll('/','\\'), { Bytes: pin.bytes, Sha: pin.sha }]))));
} catch { process.exitCode = 1; }
'@
        $pinsEncoded = & node --input-type=module --eval $members $PortableArtifact $TestRoot $version $backendInput.Sha $desktopFiles[$desktopAsarRelative].Sha 2>$null
        if ($LASTEXITCODE -ne 0 -or -not $pinsEncoded) { throw 'The exact Portable artifact could not be independently measured.' }
        $pins = ConvertFrom-Json -AsHashtable -InputObject $pinsEncoded
        $relocated = Join-Path $TestRoot 'relocated Portable proof 1.exe'
        [IO.File]::Copy($PortableArtifact, $relocated, $false)
        Assert-SameFile $relocated $outerInput
        $phase = 'positive'
        Invoke-ExactPortableWrapper $relocated $outerInput $pins $false ([ref]$failureStep)
        $phase = 'withheld'
        Invoke-ExactPortableWrapper $relocated $outerInput $pins $true ([ref]$failureStep)
        $failureStep = 'archive-final-image'
        Assert-SameFile $PortableArtifact $outerInput
    } catch { $failed = $true }
    finally { if ($pin) { $pin.Dispose() } }
    if ($failed) {
        $detail = Get-StockPortableFailureDetail $failureStep
        throw "The shipped Windows Portable proof failed (phase=$phase$detail)."
    }
    Write-Host "RELAI_WINDOWS_PORTABLE_CLIPBOARD=rust portable=$PortableSha backend=$($backendInput.Sha) relocated-outer same-wrapper argv-profile keep-data-logout exact-unicode private-dispatch owner-withheld live-service no-fallback extracted-cleanup"
}

