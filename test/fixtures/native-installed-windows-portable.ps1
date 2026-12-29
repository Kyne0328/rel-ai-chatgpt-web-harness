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

function Test-NativePortableCommand([string] $CommandLine, [string] $Image, [string[]] $ArgumentData, [bool] $DesktopEnvelope) {
    if ($ArgumentData.Count -eq 0) {
        $command = [regex]::Match($CommandLine.Trim(), '^"([^"]+)"$')
        return $command.Success -and (Normalize-InstalledServicePath $command.Groups[1].Value) -ieq $Image
    }
    $parts = [RelaiNativePortableMenu]::DecodeCommandLine($CommandLine)
    $start = 1
    if ($DesktopEnvelope) { $start = 2 }
    if ($null -eq $parts -or $parts.Count -ne ($ArgumentData.Count + $start) -or
        (Normalize-InstalledServicePath $parts[0]) -ine $Image -or ($DesktopEnvelope -and $parts[1] -cne '--')) {
        return $false
    }
    for ($i = 0; $i -lt $ArgumentData.Count; ++$i) {
        if (-not [string]::Equals($parts[$start + $i], $ArgumentData[$i], [StringComparison]::Ordinal)) { return $false }
    }
    return $true
}

function Get-NativePortableChild($Parent, [string] $Name, [object[]] $Expected, [ref] $SuccessorImage,
    [string[]] $ArgumentData = @(), [switch] $DesktopEnvelope, [ref] $Observation) {
    $watch = [Diagnostics.Stopwatch]::StartNew()
    while ($watch.Elapsed.TotalSeconds -lt 60) {
        if ($Observation) { $Observation.Value = 'parent' }
        if ($Parent.HasExited) { throw 'The portable parent exited before child admission.' }
        if ($Observation) { $Observation.Value = 'cim-query' }
        $rows = @(Get-CimInstance -ClassName Win32_Process -Filter "ParentProcessId=$($Parent.Id) AND Name='$Name'")
        if ($Observation) { $Observation.Value = 'multiple' }
        if ($rows.Count -gt 1) { throw 'The portable parent launched multiple owners.' }
        if ($rows.Count -eq 1) {
            $row = $rows[0]
            if ($Observation) { $Observation.Value = 'process' }
            $child = [Diagnostics.Process]::GetProcessById($row.ProcessId)
            try {
                if ($Observation) { $Observation.Value = 'handle' }
                [void]$child.Handle
                if ($SuccessorImage) {
                    # The launcher can still be verifying the suspended child.
                    # Read its kernel executable image, not its loader module list.
                    if ($Observation) { $Observation.Value = 'kernel-image' }
                    $path = [RelaiNativePortableMenu]::ReadOwnedExecutable($child.Handle, [uint32]$row.ProcessId)
                    if ([string]::IsNullOrEmpty($path)) { throw 'The successor executable image is unavailable.' }
                } else {
                    $path = $child.MainModule.FileName
                }
                if ($Observation) { $Observation.Value = 'session-time' }
                $changed = 'The exact native Portable process or its opaque arguments changed.'
                if ($child.SessionId -ne $Parent.SessionId -or $child.StartTime -lt $Parent.StartTime) { throw $changed }
                if ($SuccessorImage -and [string]::IsNullOrEmpty($row.ExecutablePath)) {
                    # An empty CIM image is not evidence. Keep this process handle open and
                    # re-observe the whole sibling set, never restart or select a new child.
                    $created = $row.CreationDate
                    while ($true) {
                        if ($Observation) { $Observation.Value = 'ended' }
                        if ($child.HasExited -or $Parent.HasExited) { throw $changed }
                        if ($Observation) { $Observation.Value = 'session-time' }
                        if ($created -isnot [datetime] -or $row.CreationDate -ne $created -or
                            $row.ProcessId -ne $child.Id -or $row.ParentProcessId -ne $Parent.Id -or
                            $row.Name -cne $Name -or $row.SessionId -ne $child.SessionId -or
                            $child.SessionId -ne $Parent.SessionId -or $child.StartTime -lt $Parent.StartTime) { throw $changed }
                        if (-not [string]::IsNullOrEmpty($row.ExecutablePath)) { break }
                        if ($Observation) { $Observation.Value = 'argv' }
                        if (-not [string]::IsNullOrEmpty($row.CommandLine) -and
                            -not (Test-NativePortableCommand $row.CommandLine $path $ArgumentData ([bool]$DesktopEnvelope))) { throw $changed }
                        if ($Observation) { $Observation.Value = 'cim-image-empty' }
                        if ($watch.ElapsedMilliseconds + 150 -ge 60000) { throw $changed }
                        Start-Sleep -Milliseconds 150
                        # CIM operation timeouts are whole seconds. Never round up or reset the deadline.
                        $remaining = [Math]::Floor(60 - $watch.Elapsed.TotalSeconds)
                        if ($remaining -lt 1) { throw $changed }
                        if ($Observation) { $Observation.Value = 'ended' }
                        if ($child.HasExited -or $Parent.HasExited) { throw $changed }
                        if ($Observation) { $Observation.Value = 'cim-query' }
                        $rows = @(Get-CimInstance -ClassName Win32_Process -Filter "ParentProcessId=$($Parent.Id) AND Name='$Name'" -OperationTimeoutSec $remaining -ErrorAction Stop)
                        if ($Observation) { $Observation.Value = 'multiple' }
                        if ($rows.Count -gt 1) { throw 'The portable parent launched multiple owners.' }
                        if ($Observation) { $Observation.Value = 'ended' }
                        if ($rows.Count -ne 1) { throw $changed }
                        if ($Observation) { $Observation.Value = 'cim-image-empty' }
                        if ($watch.Elapsed.TotalSeconds -ge 60) { throw $changed }
                        $row = $rows[0]
                    }
                }
                if ($Observation) { $Observation.Value = 'cim-image' }
                if ($path -ine $row.ExecutablePath) {
                    if ($Observation -and [string]::IsNullOrEmpty($row.ExecutablePath)) { $Observation.Value = 'cim-image-empty' }
                    throw $changed
                }
                if ($Observation) { $Observation.Value = 'image-name' }
                if ((Split-Path -Leaf $path) -cne $Name) { throw $changed }
                if ($Observation) { $Observation.Value = 'argv' }
                if (-not (Test-NativePortableCommand $row.CommandLine $path $ArgumentData ([bool]$DesktopEnvelope))) {
                    if ($Observation -and [string]::IsNullOrEmpty($row.CommandLine)) { $Observation.Value = 'argv-empty' }
                    throw $changed
                }
                if ($Observation) { $Observation.Value = 'extraction' }
                Assert-PortableExtraction (Split-Path -Parent $path) $Expected
                if ($Observation) { $Observation.Value = 'ended' }
                if ($child.HasExited -or $Parent.HasExited) { throw 'The portable ownership chain ended early.' }
                if ($SuccessorImage) { $SuccessorImage.Value = $path }
                return $child
            } catch { $child.Dispose(); throw }
        }
        Start-Sleep -Milliseconds 150
    }
    if ($Observation) { $Observation.Value = 'deadline' }
    throw 'The portable parent did not launch its exact child.'
}

function Invoke-PortableRestartWork([string] $Token, [string] $Workspace, [int] $Id,
    [ValidateSet('begin','cancel','status')][string] $Action = 'begin', [string] $WorkId = '',
    [ref] $FailureDetail) {
    $cancelReason = 'Portable fixture complete.'
    $workPattern = '\A[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}\z'
    $stage = 'request-scope'
    try {
        if (($Action -ceq 'begin' -and $WorkId) -or
            ($Action -cne 'begin' -and $WorkId -cnotmatch $workPattern)) {
            throw 'Invalid Portable Work request scope.'
        }
        $arguments = @{workspace=$Workspace; action=$Action}
        switch -CaseSensitive ($Action) {
            'begin' {
                $arguments.mode = 'normal'
                $arguments.bootstrap = 'none'
                $arguments.objective = 'Check the isolated Portable fixture.'
            }
            'cancel' {
                $arguments.work_id = $WorkId
                $arguments.reason = $cancelReason
            }
            'status' {
                $arguments.work_id = $WorkId
                $arguments.detail = 'compact'
            }
        }
        $request = @{
            jsonrpc='2.0'; id=$Id; method='tools/call'
            params=@{name='relai_work'; arguments=$arguments; _meta=@{
                'io.modelcontextprotocol/protocolVersion'='2026-07-28'
                'io.modelcontextprotocol/clientInfo'=@{name='portable-restart-fixture'; version='1.0.0'}
                'io.modelcontextprotocol/clientCapabilities'=@{}
            }}
        } | ConvertTo-Json -Depth 9 -Compress
        $stage = 'transport'
        $http = Invoke-LocalServiceRequest 'POST' '/mcp' $Token $request 'tools/call' 'relai_work'
        $stage = 'http-status'
        if ($http.Status -ne 200) { throw 'Could not use authenticated Portable Work.' }
        $stage = 'rpc-envelope'
        $record = Convert-McpResponse $http.Body
        # Successful JSON-RPC responses omit error. Do not admit ambiguous
        # envelopes or read an absent optional property under StrictMode.
        if ($null -eq $record -or $null -ne $record.PSObject.Properties['error'] -or
            $null -eq $record.PSObject.Properties['id'] -or $record.id -ne $Id -or
            $null -eq $record.PSObject.Properties['result'] -or $null -eq $record.result) {
            throw 'Portable Work did not return the admitted RPC result.'
        }
        $stage = 'tool-result'
        if ($null -eq $record.result.PSObject.Properties['isError'] -or
            $record.result.isError -isnot [bool] -or $record.result.isError -or
            $null -eq $record.result.PSObject.Properties['structuredContent'] -or
            -not $record.result.structuredContent) {
            throw 'Portable Work did not settle.'
        }
        $stage = 'receipt-shape'
        $receipt = $record.result.structuredContent
        $fields = switch -CaseSensitive ($Action) {
            'begin' { @('ok', 'work_id', 'status', 'identity') }
            'cancel' { @('ok', 'work_id', 'status', 'duplicate', 'endReason', 'terminalReason') }
            'status' { @('ok', 'work_id', 'workspace', 'task') }
        }
        foreach ($field in $fields) {
            if ($null -eq $receipt.PSObject.Properties[$field]) { throw 'Portable Work receipt was incomplete.' }
        }
        $stage = 'receipt-scope'
        if ($receipt.ok -isnot [bool] -or -not $receipt.ok -or $receipt.work_id -isnot [string] -or
            ($Action -cne 'begin' -and $receipt.work_id -cne $WorkId)) {
            throw 'Portable Work receipt did not identify the exact session.'
        }
        switch -CaseSensitive ($Action) {
            'begin' {
                if ($receipt.status -cne 'planning' -or $receipt.identity -cne 'work_session' -or
                    $receipt.work_id -cnotmatch $workPattern) { throw 'Portable Work did not begin a live session.' }
            }
            'cancel' {
                $stage = 'first-cancel-status'
                if ($receipt.status -isnot [string] -or $receipt.status -cne 'cancelled' -or
                    $receipt.duplicate -isnot [bool] -or $receipt.duplicate) {
                    throw 'Portable Work did not first cancel the exact original session.'
                }
                # The public receipt pairs the settled status with the initial
                # cleanup-held request's reason. The separate read-only status
                # below must observe the same Work as terminal.
                $stage = 'first-cancel-reason'
                if ($receipt.endReason -isnot [string] -or $receipt.endReason -cne 'cancellation_requested' -or
                    $receipt.terminalReason -isnot [string] -or $receipt.terminalReason -cne $cancelReason) {
                    throw 'Portable Work did not record the exact cancellation request.'
                }
            }
            'status' {
                $stage = 'terminal-status'
                if ($receipt.workspace.alias -isnot [string] -or $receipt.workspace.alias -cne $Workspace -or
                    $receipt.task.status -isnot [string] -or $receipt.task.status -cne 'cancelled') {
                    throw 'Portable Work did not report terminal cancellation in the original workspace.'
                }
                $stage = 'terminal-reason'
                if ($receipt.task.current.activity -isnot [string] -or $receipt.task.current.activity -cne $cancelReason) {
                    throw 'Portable Work did not retain the original cancellation reason.'
                }
            }
        }
        return $receipt
    } catch {
        # Only the fixed local predicate is reported; never copy an exception,
        # HTTP body, workspace, work ID or reason into the hosted log.
        if ($FailureDetail) { $FailureDetail.Value = " work=$stage" }
        throw
    }
}

function Wait-PortableSavedDashboard($desktop, $owner, $wrapper, [string] $alias) {
    $watch = [Diagnostics.Stopwatch]::StartNew()
    $ready = $false
    while (-not $ready -and $watch.Elapsed.TotalSeconds -lt 45) {
        $desktop.Refresh()
        if ($wrapper.HasExited -or $owner.HasExited -or $desktop.HasExited) { throw 'Portable dashboard closed unexpectedly.' }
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

function Assert-PortableNativeComputer([string] $token, [string] $alias) {
    $testMarker = 'RELAI_NATIVE_PORTABLE_FRESH_BEARER'
    $savedMarker = [Environment]::GetEnvironmentVariable($testMarker, 'Process')
    try {
        [Environment]::SetEnvironmentVariable($testMarker, '1', 'Process')
        Assert-InstalledNativeComputer $token $alias
    } finally {
        [Environment]::SetEnvironmentVariable($testMarker, $savedMarker, 'Process')
    }
}

# The shared installed verifier already emits bounded failure codes. Recover
# only its exact known proof stages; never append an exception or RPC body.
function Get-PortableRestartClipboardFailure([string] $Message) {
    if ($Message -ceq 'Installed native Clipboard code=LOCAL_FIXTURE_CLEANUP_FAILED') {
        return 'cleanup:LOCAL_FIXTURE_CLEANUP_FAILED'
    }
    if ($Message -ceq 'Native installed clipboard proof requires the isolated rust-port Windows runner.') {
        return 'guard:ISOLATION_REQUIRED'
    }
    if ($Message -cmatch '\AInstalled native Clipboard (clipboard_write id=901|clipboard_read id=902) code=([A-Z0-9_-]{1,40})\z') {
        $write = $Matches[1] -ceq 'clipboard_write id=901'
        $code = $Matches[2]
        $common = @('HTTP_UNAVAILABLE', 'HTTP_NOT_OK', 'INVALID_RPC_RESPONSE', 'RPC_ID_MISMATCH', 'RPC_ERROR',
            'RPC_-32700', 'RPC_-32600', 'RPC_-32601', 'RPC_-32602', 'RPC_-32603', 'RPC_-32000', 'RPC_-32020', 'RPC_-32022',
            'INVALID_TOOL_RESPONSE', 'AUTHORIZATION_DENIED', 'COMPUTER_CONTROL_DISABLED', 'INVALID_TOOL_ARGUMENTS',
            'NATIVE_DESKTOP_TURN_UNAVAILABLE', 'NATIVE_DESKTOP_TURN_EXPIRED', 'CLIPBOARD_UNAVAILABLE',
            'TOOL_ERROR', 'INVALID_TOOL_RESULT')
        if ($code -cin $common -or ($write -and $code -cin @('INVALID_TEXT_LENGTH', 'CLIPBOARD_WRITE_OUTCOME_UNKNOWN')) -or
            (-not $write -and $code -ceq 'ROUNDTRIP_MISMATCH')) {
            $operation = if ($write) { 'write' } else { 'read' }
            return "${operation}:$code"
        }
    }
    return 'unclassified'
}

function Invoke-PortableRestartMenu($Desktop) {
    $Desktop.Refresh()
    $origin = $Desktop.MainWindowHandle
    if ($Desktop.HasExited -or $origin -eq [IntPtr]::Zero -or
        -not [RelaiNativePortableMenu]::PostRestart($origin, [uint32]$Desktop.Id)) {
        throw 'The native Portable Restart menu was unavailable.'
    }
    return $origin
}

function Find-PortableRestartPrompt($Desktop, [IntPtr] $Origin, [bool] $BusyResult,
    [ref] $FoundModal, [ref] $FoundControl, [ref] $FoundId) {
    if ($Desktop.HasExited) { return 'origin-unavailable' }
    $modal = [IntPtr]::Zero
    $buttonHandle = [IntPtr]::Zero
    $buttonId = 0
    $state = [RelaiNativePortableMenu]::ObserveRestartPrompt($Origin, [uint32]$Desktop.Id, $BusyResult,
        [ref]$modal, [ref]$buttonHandle, [ref]$buttonId)
    if ($modal -eq [IntPtr]::Zero) { return $state }

    $text = if ($BusyResult) { 'Finish or cancel active Work before restarting.' }
        else { 'Restart Rel.AI and keep your current local data?' }
    $label = if ($BusyResult) { 'OK' } else { 'Yes' }
    $bodySeen = $false
    $stage = 'uia-dialog'
    try {
        $window = [System.Windows.Automation.AutomationElement]::FromHandle($modal)
        if ($window -and $window.Current.ProcessId -eq $Desktop.Id -and
            $window.Current.ClassName -ceq '#32770' -and $window.Current.Name -ceq 'Restart Rel.AI') {
            $stage = 'uia-text'
            if ($BusyResult -and (Test-VisibleName $window 'Could not confirm a safe restart. Close Rel.AI normally.')) {
                $stage = 'owner-unavailable'
            } elseif (Test-VisibleName $window $text) {
                $bodySeen = $true
                $stage = $state
                if ($state -ceq 'native-dialog') {
                    $stage = 'uia-button'
                    $button = [System.Windows.Automation.AutomationElement]::FromHandle($buttonHandle)
                    if ($button -and $button.Current.ProcessId -eq $Desktop.Id -and
                        $button.Current.Name -ceq $label -and $button.Current.IsEnabled -and
                        -not $button.Current.IsOffscreen -and -not $button.Current.BoundingRectangle.IsEmpty) {
                        $stage = 'ready'
                    }
                }
            }
        }
    } catch [System.Windows.Automation.ElementNotAvailableException] { }
    $afterModal = [IntPtr]::Zero
    $afterButton = [IntPtr]::Zero
    $afterId = 0
    if ($Desktop.HasExited) { return 'origin-unavailable' }
    $after = [RelaiNativePortableMenu]::ObserveRestartPrompt($Origin, [uint32]$Desktop.Id, $BusyResult,
        [ref]$afterModal, [ref]$afterButton, [ref]$afterId)
    if ($afterModal -ne $modal) { return 'owned-modal-changed' }
    if ($stage -ceq 'owner-unavailable') { return $stage }
    if ($after -cne $state -or $afterButton -ne $buttonHandle -or $afterId -ne $buttonId) { $stage = 'owned-modal-changed' }
    if ($stage -ceq 'ready') {
        if ([RelaiNativePortableMenu]::ForegroundRestartPrompt($modal)) {
            $FoundModal.Value = $modal
            $FoundControl.Value = $buttonHandle
            $FoundId.Value = $buttonId
        } else { $stage = 'native-not-foreground' }
    }
    if ($BusyResult -and $bodySeen -and $stage -cne 'ready') { return "busy-observed-$stage" }
    return $stage
}

function Get-PortableRestartConfirmationDetail([string] $Observation) {
    if ($Observation -cmatch '\A(?:origin-unavailable|observation-unavailable|owned-modal-(?:not-observed|ambiguous|changed|title|button)|uia-(?:dialog|text|button)|native-(?:not-foreground|desktop-unavailable|click-(?:deadline|unconfirmed)))\z') {
        return " confirmation=$Observation"
    }
    return ''
}

function Invoke-PortableRestartPrompt($Desktop, [IntPtr] $Origin, [bool] $BusyResult, [ref] $Observation) {
    $watch = [Diagnostics.Stopwatch]::StartNew()
    $modal = [IntPtr]::Zero
    $button = [IntPtr]::Zero
    $buttonId = 0
    $stage = 'origin-unavailable'
    try {
        while ($watch.Elapsed.TotalMilliseconds -lt 22000 -and -not $Desktop.HasExited) {
            $stage = Find-PortableRestartPrompt $Desktop $Origin $BusyResult ([ref]$modal) ([ref]$button) ([ref]$buttonId)
            if ($stage -cin @('ready', 'owner-unavailable')) { break }
            Start-Sleep -Milliseconds 120
        }
        if ($stage -ceq 'ready') {
            # UIA independently proved the exact body. Use its witnessed
            # native Yes or Busy OK button once, outside the read loop.
            $stage = [RelaiNativePortableMenu]::ClickRestartPrompt($Origin, $modal, $button, $buttonId, $Desktop.Handle,
                [uint32]$Desktop.Id, $BusyResult, $watch)
            if ($stage -ceq 'native-click-delivered') { return }
            if ($BusyResult) { $stage = "busy-observed-$stage" }
        }
    } catch {
        if ($Observation) { $Observation.Value = 'observation-unavailable' }
        throw
    }
    if ($Observation) { $Observation.Value = $stage }
    throw 'The exact native Portable Restart prompt was not completed.'
}

# Fault observation only. No credential reads, raw child output, or extra Start.
function Get-PortableStartObservation($Desktop, $Owner, $Wrapper, [string] $NodePath, [string] $EntryPath,
    [string[]] $Inputs, [int] $Port) {
    if ($Wrapper.HasExited) { return 'peer=wrapper-exited' }
    if ($Owner.HasExited) { return 'peer=launcher-exited' }
    if ($Desktop.HasExited) { return 'peer=desktop-exited' }

    $files = 'unavailable'
    try {
        # Three fixed presence bits: config, bearer, connection. Leaf presence
        # is only telemetry; the proof still verifies regular files and ACLs.
        $files = (@($Inputs | ForEach-Object {
            [int](Test-Path -LiteralPath $_ -PathType Leaf -ErrorAction Stop)
        }) -join '')
    } catch {}
    $node = 'not-observed'
    try {
        $child = Get-InstalledServiceChild $Desktop.Id $NodePath $EntryPath
        if (-not $Desktop.HasExited -and $null -ne $child.CreationDate) { $node = 'exact' }
    } catch {}
    $listener = 'unavailable'
    try {
        if (Test-LocalPortClosed $Port) { $listener = 'closed' }
        else { $listener = 'open-unverified' }
    } catch {}
    $ui = 'unclassified'
    try {
        $Desktop.Refresh()
        if (-not $Desktop.HasExited -and $Desktop.MainWindowHandle -ne [IntPtr]::Zero) {
            $view = [System.Windows.Automation.AutomationElement]::FromHandle($Desktop.MainWindowHandle)
            if ($view -and $view.Current.ProcessId -eq $Desktop.Id) {
                if (Test-VisibleName $view 'The local connection service action failed. Check again before trying again.') {
                    $ui = 'action-failed'
                } elseif (Test-VisibleName $view ('Starting' + [char]0x2026)) {
                    $ui = 'starting'
                }
            }
        }
    } catch {}
    return "files=$files node=$node listener=$listener ui=$ui"
}

function Clear-PortableClipboardFixture([string] $Expected) {
    if ([Threading.Thread]::CurrentThread.GetApartmentState() -ne 'STA' -or
        -not [RelaiNativePortableClipboard]::ClearSynthetic($Expected)) {
        throw 'The disposable Portable clipboard could not be cleared without an owner.'
    }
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
    Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Text;
using System.Runtime.InteropServices;
public static class RelaiNativePortableClipboard {
    private const uint Unicode = 13;
    private const string Prefix = "installed-native-clipboard-";

    [DllImport("user32.dll")] private static extern bool OpenClipboard(IntPtr window);
    [DllImport("user32.dll")] private static extern bool CloseClipboard();
    [DllImport("user32.dll", SetLastError=true)] private static extern IntPtr GetClipboardOwner();
    [DllImport("user32.dll", SetLastError=true)] private static extern uint EnumClipboardFormats(uint format);
    [DllImport("user32.dll")] private static extern IntPtr GetClipboardData(uint format);
    [DllImport("user32.dll")] private static extern bool EmptyClipboard();
    [DllImport("kernel32.dll")] private static extern UIntPtr GlobalSize(IntPtr block);
    [DllImport("kernel32.dll")] private static extern IntPtr GlobalLock(IntPtr block);
    [DllImport("kernel32.dll", SetLastError=true)] private static extern bool GlobalUnlock(IntPtr block);
    [DllImport("kernel32.dll")] private static extern void SetLastError(uint code);

    public static bool ClearSynthetic(string expected) {
        if (expected == null || expected.Length != Prefix.Length + 32 ||
            !expected.StartsWith(Prefix, StringComparison.Ordinal)) return false;
        for (int i = Prefix.Length; i < expected.Length; ++i) {
            char value = expected[i];
            if (!(value >= '0' && value <= '9') && !(value >= 'a' && value <= 'f')) return false;
        }
        // Retain one native open through identification, exact comparison and
        // clearing. Null HWND prevents assigning OLE ownership to the STA
        // that will wait synchronously on the next real Clipboard request.
        if (!OpenClipboard(IntPtr.Zero)) return false;
        bool cleared;
        bool closed;
        try {
            cleared = IsClipboardOwnerless() && MatchesSynthetic(expected) &&
                EmptyClipboard() && IsClipboardOwnerless();
        } finally {
            closed = CloseClipboard();
        }
        return cleared && closed;
    }

    private static bool IsClipboardOwnerless() {
        // Windows PowerShell runs on .NET Framework, which leaves the
        // native thread's last error untouched before a SetLastError import.
        SetLastError(0);
        IntPtr owner = GetClipboardOwner();
        int error = Marshal.GetLastWin32Error();
        return owner == IntPtr.Zero && error == 0;
    }

    private static bool MatchesSynthetic(string expected) {
        bool unicode = false;
        int count = 0;
        uint format = 0;
        while (true) {
            SetLastError(0);
            format = EnumClipboardFormats(format);
            if (format == 0) {
                if (Marshal.GetLastWin32Error() != 0) return false;
                break;
            }
            // Win32 may synthesize ANSI, OEM and locale from Unicode. Reject
            // anything else before asking for data or clearing the Clipboard.
            if (++count > 4 || (format != Unicode && format != 1 && format != 7 && format != 16)) return false;
            if (format == Unicode) unicode = true;
        }
        if (!unicode) return false;
        IntPtr block = GetClipboardData(Unicode);
        if (block == IntPtr.Zero || GlobalSize(block).ToUInt64() < (ulong)(2 * (expected.Length + 1))) return false;
        IntPtr contents = GlobalLock(block);
        if (contents == IntPtr.Zero) return false;
        bool same = true;
        bool unlocked;
        try {
            for (int i = 0; i < expected.Length && same; ++i) {
                same = (ushort)Marshal.ReadInt16(contents, i * 2) == expected[i];
            }
            same = same && Marshal.ReadInt16(contents, expected.Length * 2) == 0;
        } finally {
            SetLastError(0);
            unlocked = GlobalUnlock(block) || Marshal.GetLastWin32Error() == 0;
        }
        return same && unlocked;
    }
}

public static class RelaiNativePortableMenu {
    [DllImport("user32.dll")] private static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint pid);
    [DllImport("user32.dll")] private static extern bool SetForegroundWindow(IntPtr hwnd);
    [DllImport("user32.dll")] private static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] private static extern IntPtr GetMenu(IntPtr hwnd);
    [DllImport("user32.dll")] private static extern IntPtr GetSubMenu(IntPtr menu, int pos);
    [DllImport("user32.dll")] private static extern int GetMenuItemCount(IntPtr menu);
    [DllImport("user32.dll")] private static extern uint GetMenuItemID(IntPtr menu, int pos);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] private static extern int GetMenuString(IntPtr menu, uint pos, StringBuilder text, int count, uint flags);
    [DllImport("user32.dll")] private static extern bool PostMessage(IntPtr hwnd, uint message, UIntPtr w, IntPtr l);
    private delegate bool EnumWindow(IntPtr hwnd, IntPtr data);
    [DllImport("user32.dll")] private static extern bool EnumThreadWindows(uint threadId, EnumWindow callback, IntPtr data);
    [DllImport("user32.dll")] private static extern bool EnumChildWindows(IntPtr parent, EnumWindow callback, IntPtr data);
    [DllImport("user32.dll")] private static extern bool EnumDesktopWindows(IntPtr desktop, EnumWindow callback, IntPtr data);
    [DllImport("user32.dll")] private static extern int GetDlgCtrlID(IntPtr hwnd);
    [DllImport("user32.dll", ExactSpelling=true)] private static extern int GetWindowLongW(IntPtr hwnd, int index);
    [DllImport("user32.dll", ExactSpelling=true)] private static extern IntPtr SendMessageTimeoutW(
        IntPtr hwnd, uint message, UIntPtr w, IntPtr l, uint flags, uint milliseconds, out UIntPtr result);
    [DllImport("kernel32.dll")] private static extern uint GetProcessId(IntPtr process);
    [DllImport("kernel32.dll", ExactSpelling=true, CharSet=CharSet.Unicode)]
    private static extern bool QueryFullProcessImageNameW(IntPtr process, uint flags, StringBuilder path, ref uint length);
    [DllImport("kernel32.dll")] private static extern uint WaitForSingleObject(IntPtr process, uint milliseconds);
    [DllImport("user32.dll")] private static extern IntPtr GetWindow(IntPtr hwnd, uint relation);
    [DllImport("user32.dll")] private static extern IntPtr GetDlgItem(IntPtr dialog, int id);
    [DllImport("user32.dll")] private static extern IntPtr GetParent(IntPtr hwnd);
    [DllImport("user32.dll")] private static extern bool IsWindowVisible(IntPtr hwnd);
    [DllImport("user32.dll")] private static extern bool IsWindowEnabled(IntPtr hwnd);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] private static extern int GetClassName(IntPtr hwnd, StringBuilder name, int max);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] private static extern int GetWindowText(IntPtr hwnd, StringBuilder title, int max);

    [DllImport("shell32.dll", ExactSpelling=true, CharSet=CharSet.Unicode)]
    private static extern IntPtr CommandLineToArgvW(string commandLine, out int count);
    [DllImport("kernel32.dll")] private static extern IntPtr LocalFree(IntPtr memory);

    // An independent Win32 parser, not a copy of the launcher's encoder.
    public static string[] DecodeCommandLine(string commandLine) {
        if (String.IsNullOrEmpty(commandLine) || commandLine.Length >= 32767) return null;
        int count;
        IntPtr argv = CommandLineToArgvW(commandLine, out count);
        if (argv == IntPtr.Zero) return null;
        try {
            if (count < 1 || count > 10) return null;
            var parts = new string[count];
            for (int i = 0; i < count; ++i) {
                parts[i] = Marshal.PtrToStringUni(Marshal.ReadIntPtr(argv, i * IntPtr.Size));
                if (parts[i] == null) return null;
            }
            return parts;
        } finally {
            LocalFree(argv);
        }
    }

    public static string ReadOwnedExecutable(IntPtr process, uint expected) {
        if (expected == 0 || GetProcessId(process) != expected) return null;
        var path = new StringBuilder(32768);
        uint length = (uint)path.Capacity;
        if (!QueryFullProcessImageNameW(process, 0 /* Win32 path */, path, ref length) ||
            length == 0 || length >= (uint)path.Capacity || length != (uint)path.Length) return null;
        return path.ToString();
    }

    private static string ObserveBusyPushbutton(IntPtr modal, uint expected, uint thread,
            out IntPtr control, out int controlId) {
        control = IntPtr.Zero;
        controlId = 0;
        // MB_OK promises one standard OK pushbutton. The MessageBox return
        // value IDOK is not used to look up its native child HWND.
        var interactiveIds = new HashSet<int>();
        var name = new StringBuilder(32);
        IntPtr candidate = IntPtr.Zero;
        int candidateId = 0, seen = 0, buttons = 0;
        string refused = null;
        EnumChildWindows(modal, (hwnd, ignored) => {
            if (++seen > 64) { refused = "pushbutton-enumeration"; return false; }
            if (GetParent(hwnd) != modal) return true;
            if (GetClassName(hwnd, name, name.Capacity) == 0) {
                refused = "pushbutton-enumeration";
                return false;
            }
            string kind = name.ToString();
            int style = GetWindowLongW(hwnd, -16 /* GWL_STYLE */);
            if ((style & 0x40000000 /* WS_CHILD */) == 0) {
                refused = "pushbutton-enumeration";
                return false;
            }
            int id = GetDlgCtrlID(hwnd);
            // Windows permits shared identifiers for passive static text/icons.
            bool passive = String.Equals(kind, "Static", StringComparison.OrdinalIgnoreCase) &&
                (style & 0x0100 /* SS_NOTIFY */) == 0;
            if (!passive && !interactiveIds.Add(id)) {
                refused = "pushbutton-id-ambiguous";
                return false;
            }
            if (String.Equals(kind, "Button", StringComparison.OrdinalIgnoreCase) &&
                (style & 0x000F /* BS_TYPEMASK */) <= 1 /* BS_PUSHBUTTON or BS_DEFPUSHBUTTON */) {
                if (++buttons != 1) { refused = "pushbutton-ambiguous"; return false; }
                candidate = hwnd;
                candidateId = id;
            }
            return true;
        }, IntPtr.Zero);
        if (refused != null) return refused;
        if (buttons != 1) return "pushbutton-missing";
        uint pid;
        if (GetParent(candidate) != modal ||
            GetWindowThreadProcessId(candidate, out pid) != thread || pid != expected) return "pushbutton-owner";
        if (!IsWindowVisible(candidate)) return "pushbutton-hidden";
        if (!IsWindowEnabled(candidate)) return "pushbutton-disabled";
        if (candidateId <= 0 || candidateId > 0xffff || GetDlgCtrlID(candidate) != candidateId) return "pushbutton-id";
        control = candidate;
        controlId = candidateId;
        return "native-dialog";
    }

    // Read-only witness for the original target of the one menu post.
    // An exact modal may be inspected even if its expected control is absent.
    public static string ObserveRestartPrompt(IntPtr origin, uint expected, bool busyResult,
            out IntPtr modal, out IntPtr control, out int controlId) {
        modal = control = IntPtr.Zero;
        controlId = 0;
        uint pid;
        uint thread = GetWindowThreadProcessId(origin, out pid);
        if (thread == 0 || pid != expected) return "origin-unavailable";
        IntPtr found = IntPtr.Zero;
        int seen = 0;
        bool ambiguous = false;
        var name = new StringBuilder(32);
        bool completed = EnumThreadWindows(thread, (hwnd, ignored) => {
            if (++seen > 64) return false;
            uint ownerPid;
            if (GetWindow(hwnd, 4 /* GW_OWNER */) != origin || !IsWindowVisible(hwnd) ||
                GetWindowThreadProcessId(hwnd, out ownerPid) != thread || ownerPid != expected ||
                GetClassName(hwnd, name, name.Capacity) == 0 || name.ToString() != "#32770") return true;
            if (found != IntPtr.Zero) { ambiguous = true; return false; }
            found = hwnd;
            return true;
        }, IntPtr.Zero);
        if (GetWindowThreadProcessId(origin, out pid) != thread || pid != expected) return "origin-unavailable";
        if (ambiguous) return "owned-modal-ambiguous";
        if (!completed) return "observation-unavailable";
        if (found == IntPtr.Zero) return "owned-modal-not-observed";
        if (GetWindow(found, 4 /* GW_OWNER */) != origin ||
            GetWindowThreadProcessId(found, out pid) != thread || pid != expected) return "owned-modal-changed";
        if (GetWindowText(found, name, name.Capacity) == 0 ||
            name.ToString() != "Restart Rel.AI") return "owned-modal-title";
        modal = found;
        if (busyResult) return ObserveBusyPushbutton(found, expected, thread, out control, out controlId);
        const int yesId = 6; /* IDYES */
        IntPtr button = GetDlgItem(found, yesId);
        if (button == IntPtr.Zero || GetParent(button) != found ||
            GetWindowThreadProcessId(button, out pid) != thread || pid != expected ||
            !IsWindowVisible(button) || !IsWindowEnabled(button) ||
            GetClassName(button, name, name.Capacity) == 0 || name.ToString() != "Button") return "owned-modal-button";
        int children = 0;
        int count = 0;
        bool different = false;
        EnumChildWindows(found, (hwnd, ignored) => {
            if (++children > 64) return false;
            if (GetParent(hwnd) == found && GetDlgCtrlID(hwnd) == yesId) {
                count++;
                if (hwnd != button) { different = true; return false; }
            }
            return true;
        }, IntPtr.Zero);
        if (children > 64 || count != 1 || different) return "owned-modal-button";
        control = button;
        controlId = yesId;
        return "native-dialog";
    }

    public static bool ForegroundRestartPrompt(IntPtr modal) {
        return modal != IntPtr.Zero && GetForegroundWindow() == modal && IsWindowEnabled(modal);
    }

    public static string ClickRestartPrompt(IntPtr origin, IntPtr modal, IntPtr button, int buttonId,
            IntPtr process, uint expected, bool busyResult, Stopwatch watch) {
        // Only the current desktop, never AttachThreadInput or forced activation.
        int seen = 0;
        bool sawOrigin = false, sawModal = false;
        EnumDesktopWindows(IntPtr.Zero, (hwnd, ignored) => {
            if (++seen > 512) return false;
            if (hwnd == origin) sawOrigin = true;
            if (hwnd == modal) sawModal = true;
            return !sawOrigin || !sawModal;
        }, IntPtr.Zero);
        if (!sawOrigin || !sawModal) return "native-desktop-unavailable";
        IntPtr currentModal, currentButton;
        int currentId;
        if (ObserveRestartPrompt(origin, expected, busyResult, out currentModal, out currentButton, out currentId) != "native-dialog" ||
            currentModal != modal || currentButton != button || currentId != buttonId ||
            GetProcessId(process) != expected || WaitForSingleObject(process, 0) != 0x102)
            return "owned-modal-changed";
        if (!ForegroundRestartPrompt(modal)) return "native-not-foreground";
        long remaining = 22000 - watch.ElapsedMilliseconds;
        if (remaining <= 0) return "native-click-deadline";
        UIntPtr ignoredResult;
        // BM_CLICK generates the witnessed control's real BN_CLICKED.
        return SendMessageTimeoutW(button, 0x00F5, UIntPtr.Zero, IntPtr.Zero,
            0x0003 /* SMTO_BLOCK | SMTO_ABORTIFHUNG */, (uint)Math.Min(1000, remaining), out ignoredResult) != IntPtr.Zero
            ? "native-click-delivered" : "native-click-unconfirmed";
    }

    public static bool PostRestart(IntPtr hwnd, uint expected) {
        uint pid;
        if (GetWindowThreadProcessId(hwnd, out pid) == 0 || expected != pid) return false;
        IntPtr menu = GetMenu(hwnd);
        int count = GetMenuItemCount(menu);
        if (count < 1 || count > 16) return false;
        uint found = 0;
        for (int i = 0; i < count; ++i) {
            var sub = GetSubMenu(menu, i);
            int items = GetMenuItemCount(sub);
            if (items < 1 || items > 32) continue;
            for (uint pos = 0; pos < items; ++pos) {
                var label = new StringBuilder(96);
                if (GetMenuString(sub, pos, label, label.Capacity, 0x400) <= 0 ||
                    label.ToString() != "Restart Rel.AI" + (char)0x2026) continue;
                uint id = GetMenuItemID(sub, (int)pos);
                if (found != 0 || id == 0 || id > 65535) return false;
                found = id;
            }
        }
        if (found == 0 || GetWindowThreadProcessId(hwnd, out pid) == 0 || pid != expected) return false;
        SetForegroundWindow(hwnd);
        if (GetForegroundWindow() != hwnd) return false;
        return PostMessage(hwnd, 0x111, new UIntPtr(found), IntPtr.Zero);
    }
}
'@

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
        [string[]] $argumentData = @()
        $argumentLine = ''
        if ($reopen) {
            $argumentData = @(
                ('--relai-portable-argv=space ' + [char]0x4E2D),
                ('--label=quoted "' + [char]0x03BB + '"\'),
                ('--tail=quoted terminal' + (' ' * 2))
            )
            # Windows PowerShell 5.1 lacks ProcessStartInfo.ArgumentList. Use
            # fixed input spelling and observe it via a separate Win32 decoder.
            # The final value has a quote open at end-of-line: its trailing spaces are literal.
            $argumentLine = '"--relai-portable-argv=space ' + [char]0x4E2D + '" "--label=quoted \"' +
                [char]0x03BB + '\"' + '\\' + '"' + ' "--tail=quoted terminal' + (' ' * 2)
        }
        $wrapper = $null
        $desktop = $null
        $owner = $null
        $detail = ''
        $pin = [IO.File]::Open($image, 'Open', 'Read', 'Read')
        try {
            if ((Get-Sha256 $image) -cne $ExpectedHash -or -not (Test-LocalPortClosed $servicePort)) {
                throw 'The exact portable entry or service slot is unavailable.'
            }
            $phase = 'direct-launch'
            $launch = [Diagnostics.ProcessStartInfo]::new($image)
            $launch.Arguments = $argumentLine
            $launch.WorkingDirectory = $profileRoot
            $launch.UseShellExecute = $false
            Set-InstalledDesktopFixtureEnvironment $launch
            $wrapper = [Diagnostics.Process]::Start($launch)
            [void]$wrapper.Handle
            if ($wrapper.MainModule.FileName -ine $image) { throw 'The exact portable image did not launch.' }
            $phase = 'extraction'
            $owner = Get-NativePortableChild $wrapper 'relai-portable-owner.exe' $Expected -ArgumentData $argumentData
            $desktop = Get-NativePortableChild $owner 'Rel.AI MCP.exe' $Expected -ArgumentData $argumentData -DesktopEnvelope
            if ((Split-Path -Parent $owner.MainModule.FileName) -ine (Split-Path -Parent $desktop.MainModule.FileName)) {
                throw 'Native dashboard escaped its measured Portable owner.'
            }
            $extraction = Split-Path -Parent $desktop.MainModule.FileName
            if (-not $used.Add($extraction)) { throw 'Portable wrapper reused a prior extraction.' }
            $node = Join-Path $extraction 'resources/node-runtime/node.exe'
            $entryPath = Join-Path $extraction 'resources/bin/rel-ai-mcp-http.js'
            if (-not $reopen) {
                $phase = 'explicit-start-button'
                $buttonReason = ''
                try { $button = Wait-InstalledSetupButton $desktop -BringIntoView -FailureReason ([ref]$buttonReason) }
                catch {
                    if ($buttonReason -cin @('no-window','desktop-exited','unverified-window','button-missing',
                            'button-not-enabled','button-offscreen','invoke-unavailable','button-ambiguous',
                            'originating-window-changed')) {
                        $detail = " ui=$buttonReason"
                    }
                    throw
                }
                $phase = 'explicit-start-pristine'
                if (@($inputs | Where-Object { Test-Path -LiteralPath $_ }).Count -or -not (Test-LocalPortClosed $servicePort)) {
                    throw 'Pristine portable created a service before Start.'
                }
                $phase = 'explicit-start-invoke'
                $button.Invoke()
                $phase = 'explicit-start-publication'
                $watch = [Diagnostics.Stopwatch]::StartNew()
                while (-not (Test-Path -LiteralPath $connection -PathType Leaf)) {
                    if ($desktop.HasExited -or $wrapper.HasExited -or $watch.Elapsed.TotalSeconds -gt 25) {
                        $observed = Get-PortableStartObservation $desktop $owner $wrapper $node $entryPath $inputs $servicePort
                        if ($observed -cmatch '\A(?:peer=(?:wrapper|launcher|desktop)-exited|files=(?:[01]{3}|unavailable) node=(?:exact|not-observed) listener=(?:closed|open-unverified|unavailable) ui=(?:action-failed|starting|unclassified))\z') {
                            $detail = " $observed"
                        }
                        throw 'Portable did not publish the private local connection.'
                    }
                    Start-Sleep -Milliseconds 150
                }
                $phase = 'explicit-start-profile'
                foreach ($path in $inputs) { Assert-RegularFile $path 'local profile file' }
                $record = Get-Content -LiteralPath $connection -Raw | ConvertFrom-Json
                if ($record.host -cne '127.0.0.1' -or $record.port -ne $servicePort -or $record.tunnelId -or
                    $record.tunnelProvider -cne 'openai-secure-mcp' -or
                    (Normalize-InstalledServicePath $record.configPath) -ine $config) {
                    throw 'Incorrect first-run local service profile.'
                }
                $phase = 'explicit-start-bearer'
                $credentials = Get-Content -LiteralPath $bearer -Raw
                $match = [regex]::Match($credentials, '(?m)^REL_AI_MCP_TOKEN="?([A-Za-z0-9_-]{43})"?\r?$')
                if (-not $match.Success -or $credentials -notmatch '(?m)^REL_AI_MCP_LOCAL_ONLY=1\r?$') {
                    throw 'Missing private local-only token.'
                }
                $token = $match.Groups[1].Value
            } else {
                $phase = 'saved-dashboard'
                Wait-PortableSavedDashboard $desktop $owner $wrapper $alias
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
                Assert-InstalledNativeClipboard $token $alias -PortableOwnerlessCleanup
                $phase = 'computer'
                Assert-PortableNativeComputer $token $alias
            }
            $phase = 'child-continuity'
            $same = Get-InstalledEffectOwner $desktop $node $entryPath
            if ($wrapper.HasExited -or $owner.HasExited -or $same.ProcessId -ne $child.ProcessId -or $same.CreationDate -ne $child.CreationDate) {
                throw 'The original Portable service changed.'
            }
            Assert-PortableExtraction $extraction $Expected
            if ($reopen) {
                $phase = 'restart-busy-work-begin'
                $work = Invoke-PortableRestartWork $token $alias 6517
                if ([string]$work.work_id -notmatch '^[0-9a-f-]{36}$') { throw 'Missing live Portable Work scope.' }
                $phase = 'restart-busy-menu'
                $restartOrigin = Invoke-PortableRestartMenu $desktop
                $phase = 'restart-busy-confirmation'
                $confirmationObservation = ''
                try {
                    Invoke-PortableRestartPrompt $desktop $restartOrigin $false ([ref]$confirmationObservation)
                } catch {
                    $detail = Get-PortableRestartConfirmationDetail $confirmationObservation
                    throw
                }
                $phase = 'restart-busy-result'
                $busyObservation = ''
                try {
                    Invoke-PortableRestartPrompt $desktop $restartOrigin $true ([ref]$busyObservation)
                } catch {
                    if ($busyObservation -ceq 'owner-unavailable') {
                        $detail = ' reason=owner-unavailable'
                    } elseif ($busyObservation -cmatch '\A(?:origin-unavailable|observation-unavailable|owned-modal-(?:not-observed|ambiguous|changed|title)|uia-(?:dialog|text)|busy-observed-(?:owned-modal-changed|pushbutton-(?:enumeration|missing|ambiguous|id(?:-ambiguous)?|owner|hidden|disabled)|uia-button|native-(?:not-foreground|desktop-unavailable|click-(?:deadline|unconfirmed))))\z') {
                        $detail = " result=$busyObservation"
                    }
                    throw
                }
                $phase = 'restart-busy-continuity'
                $still = Get-InstalledEffectOwner $desktop $node $entryPath
                if ($desktop.HasExited -or $owner.HasExited -or $wrapper.HasExited -or
                    $still.ProcessId -ne $child.ProcessId -or $still.CreationDate -ne $child.CreationDate) {
                    throw 'Busy Work did not keep the original generation.'
                }
                $phase = 'restart-busy-work-cancel'
                [void](Invoke-PortableRestartWork $token $alias 6518 -Action cancel -WorkId $work.work_id -FailureDetail ([ref]$detail))
                $phase = 'restart-busy-work-status'
                [void](Invoke-PortableRestartWork $token $alias 6519 -Action status -WorkId $work.work_id -FailureDetail ([ref]$detail))
                $still = Get-InstalledEffectOwner $desktop $node $entryPath
                if ($desktop.HasExited -or $owner.HasExited -or $wrapper.HasExited -or
                    $still.ProcessId -ne $child.ProcessId -or $still.CreationDate -ne $child.CreationDate) {
                    throw 'The exact Portable service changed during cancellation settlement.'
                }
                Write-Host 'RELAI_WINDOWS_NATIVE_PORTABLE_BUSY=exact-dialog same-generation work-cancelled'

                $phase = 'restart-handoff-prior'
                $priorDesktop = $desktop.Id
                $priorService = [Diagnostics.Process]::GetProcessById($child.ProcessId)
                try {
                    [void]$priorService.Handle
                    $phase = 'restart-handoff-menu'
                    $restartOrigin = Invoke-PortableRestartMenu $desktop
                    $phase = 'restart-handoff-confirmation'
                    $confirmationObservation = ''
                    try {
                        Invoke-PortableRestartPrompt $desktop $restartOrigin $false ([ref]$confirmationObservation)
                    } catch {
                        $detail = Get-PortableRestartConfirmationDetail $confirmationObservation
                        throw
                    }
                    $phase = 'restart-handoff-desktop'
                    if (-not $desktop.WaitForExit(22000) -or $desktop.ExitCode -ne 118) {
                        throw 'The original service and desktop did not retire under the same wrapper.'
                    }
                    $phase = 'restart-handoff-drain'
                    if (-not $priorService.HasExited -or $owner.HasExited -or $wrapper.HasExited) {
                        throw 'The original service and desktop did not retire under the same wrapper.'
                    }
                    $phase = 'restart-handoff-successor'
                    $successorImage = ''
                    # Only identify the failed check. Never print process data or retry the restart.
                    $successorObservation = ''
                    try {
                        $next = Get-NativePortableChild $owner 'Rel.AI MCP.exe' $Expected -SuccessorImage ([ref]$successorImage) `
                            -ArgumentData $argumentData -DesktopEnvelope -Observation ([ref]$successorObservation)
                    } catch {
                        if ($successorObservation -cmatch '\A(?:parent|cim-query|multiple|process|handle|kernel-image|session-time|cim-image|cim-image-empty|image-name|argv|argv-empty|extraction|ended|deadline)\z') {
                            $detail = " successor=$successorObservation"
                        }
                        throw
                    }
                    if ($next.Id -eq $priorDesktop -or (Split-Path -Parent $successorImage) -ine $extraction) {
                        $detail = ' successor=generation'
                        $next.Dispose()
                        throw 'The measured replacement is not a distinct desktop in the same extraction.'
                    }
                    $desktop.Dispose()
                    $desktop = $next
                    $phase = 'restart-dashboard'
                    Wait-PortableSavedDashboard $desktop $owner $wrapper $alias
                    Assert-PristineServiceCredentials $bearer
                    $successor = Get-InstalledEffectOwner $desktop $node $entryPath
                    Assert-InstalledNativeService $desktop.Id $node $entryPath $token
                    if ($successor.ProcessId -eq $priorService.Id -or
                        (Compare-Object $before @($inputs | ForEach-Object { Get-Sha256 $_ }) -SyncWindow 0)) {
                        throw 'Restart did not preserve the unmodified original bearer and profile.'
                    }
                    $phase = 'restart-clipboard'
                    try {
                        Assert-InstalledNativeClipboard $token $alias -PortableOwnerlessCleanup
                    } catch {
                        $clipboardFailure = Get-PortableRestartClipboardFailure ([string]$_.Exception.Message)
                        $detail = " clipboard=$clipboardFailure"
                        throw
                    }
                    $phase = 'restart-computer'
                    Assert-PortableNativeComputer $token $alias
                    $phase = 'restart-continuity'
                    $same = Get-InstalledEffectOwner $desktop $node $entryPath
                    if ($wrapper.HasExited -or $owner.HasExited -or $same.ProcessId -ne $successor.ProcessId -or
                        $same.CreationDate -ne $successor.CreationDate) {
                        throw 'The measured successor service changed during its effects.'
                    }
                } finally { $priorService.Dispose() }
                Write-Host 'RELAI_WINDOWS_NATIVE_PORTABLE_RESTART=busy-refused explicit-idle same-wrapper distinct-main original-bearer successor-all-17'
            }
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
            throw "Native portable verification failed (pass=$pass phase=$phase$detail)."
        } finally {
            # Do not touch any other window/process or recursively clean up a
            # stale extraction. The disposable runner owns failure teardown.
            if ($desktop) {
                if (-not $desktop.HasExited) { [void]$desktop.CloseMainWindow() }
                $desktop.Dispose()
            }
            if ($owner) { $owner.Dispose() }
            if ($wrapper) { $wrapper.Dispose() }
            $pin.Dispose()
        }
    }
    Write-Host "RELAI_WINDOWS_NATIVE_PORTABLE_STANDALONE=sha256=$ExpectedHash no-args private-setup relocated original-bearer saved-profile child-bound-auth all-17 normal-close extraction-retired registration-unchanged opaque-argv-preserved"
}
