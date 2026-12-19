param(
    [Parameter(Mandatory = $true)][string] $Install,
    [Parameter(Mandatory = $true)][string] $Unpacked,
    [Parameter(Mandatory = $true)][string] $Artifact,
    [Parameter(Mandatory = $true)][ValidatePattern('^[0-9a-f]{64}$')][string] $ArtifactSha,
    [Parameter(Mandatory = $true)][string] $TestRoot,
    [Parameter(Mandatory = $true)][string] $RunId
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
if ($env:GITHUB_ACTIONS -cne 'true' -or $env:GITHUB_REF -cne 'refs/heads/rust-port' -or
    $env:REL_AI_RELEASE_INSTALL_TEST -cne '1' -or $env:REL_AI_INSTALLER_TEST_ISOLATED -cne '1' -or
    $env:REL_AI_ALLOW_PRODUCTION_INSTALLER_TEST -cne '1' -or $RunId -cnotmatch '^[a-z0-9]{6,20}$') {
    throw 'The installed Windows bootstrap proof requires the disposable rust-port installer job.'
}
if ($TestRoot -ine (Join-Path $env:RUNNER_TEMP "relai-release-install-$RunId") -or
    $Install -ine (Join-Path ([Environment]::GetFolderPath('LocalApplicationData')) 'Programs\Rel.AI MCP')) {
    throw 'Unexpected fixture or per-user installer root.'
}
$owned = Get-Content -LiteralPath (Join-Path $TestRoot '.relai-installer-test-owner.json') -Raw | ConvertFrom-Json
if ($owned.runId -cne $RunId -or $owned.testRoot -ine $TestRoot) { throw 'Wrong installer fixture ownership.' }

function Get-ExactFile([string] $Path) {
    $item = Get-Item -LiteralPath $Path -Force
    if ($item.PSIsContainer -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) -or $item.Length -le 0) {
        throw 'Expected one regular file in the verified installer fixture.'
    }
    return [pscustomobject]@{ Sha = (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant(); Bytes = $item.Length }
}
function Assert-SameFile([string] $Path, $Expected) {
    $actual = Get-ExactFile $Path
    if ($actual.Bytes -ne $Expected.Bytes -or $actual.Sha -cne $Expected.Sha) { throw 'Installed image differs from its exact package input.' }
}

foreach ($directory in @($Install, $Unpacked, $TestRoot)) {
    $item = Get-Item -LiteralPath $directory -Force
    if (-not $item.PSIsContainer -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw 'Expected ordinary installer fixture directories.'
    }
}
$launcher = Join-Path $Install 'Rel.AI MCP.exe'
$electron = Join-Path $Install 'Rel.AI MCP Electron.exe'
$artifactInput = Get-ExactFile $Artifact
if ($artifactInput.Sha -cne $ArtifactSha) { throw 'The NSIS installer changed since install admission.' }
$version = (Get-Content -LiteralPath (Join-Path $Install 'resources\package.json') -Raw | ConvertFrom-Json).version
$stampPath = Join-Path $Install 'resources\relai-windows-bootstrap.json'
$stampInput = Get-ExactFile $stampPath
if ($stampInput.Bytes -gt 4096) { throw 'Unexpected installed bootstrap receipt size.' }
$stamp = Get-Content -LiteralPath $stampPath -Raw | ConvertFrom-Json
if ($stamp.schemaVersion -ne 1 -or $stamp.role -cne 'windows-nsis-bootstrap' -or $stamp.version -cne $version) {
    throw 'Invalid installed NSIS bootstrap role receipt.'
}
$electronInput = Get-ExactFile (Join-Path $Unpacked 'Rel.AI MCP.exe')
$launcherInput = Get-ExactFile $launcher
if ($launcherInput.Sha -ceq $electronInput.Sha -or
    $stamp.electron.sha256 -cne $electronInput.Sha -or $stamp.electron.size -ne $electronInput.Bytes -or
    $stamp.launcher.sha256 -cne $launcherInput.Sha -or $stamp.launcher.size -ne $launcherInput.Bytes -or
    (Test-Path -LiteralPath (Join-Path $Unpacked 'Rel.AI MCP Electron.exe')) -or
    (Test-Path -LiteralPath (Join-Path $Unpacked 'resources\relai-windows-bootstrap.json'))) {
    throw 'Installed bootstrap receipt does not bind the verified stock Electron source and the distinct launcher.'
}
Assert-SameFile $electron $electronInput

# Seal the two selected catalog files to the common prepackaged Windows
# input. Bootstrap restoration changes the launcher, not these resources.
$catalogFiles = @{
    'resources\bin\relai-native\public-tool-catalog\project.wasm' = $null
    'resources\src\tools\publicToolCatalog.js' = $null
}
foreach ($relative in @($catalogFiles.Keys)) {
    $catalogFiles[$relative] = Get-ExactFile (Join-Path $Unpacked $relative)
    Assert-SameFile (Join-Path $Install $relative) $catalogFiles[$relative]
}
if ((Test-Path -LiteralPath (Join-Path $Install 'resources\src\tools\publicSchema.js')) -or
    (Test-Path -LiteralPath (Join-Path $Unpacked 'resources\src\tools\publicSchema.js'))) {
    throw 'The installed Windows catalog contains its superseded compactor.'
}

$menu = Join-Path ([Environment]::GetFolderPath('Programs')) 'Rel.AI MCP.lnk'
$desktop = Join-Path ([Environment]::GetFolderPath('DesktopDirectory')) 'Rel.AI MCP.lnk'
$shortcuts = New-Object -ComObject WScript.Shell
foreach ($link in @($menu, $desktop)) {
    [void](Get-ExactFile $link)
    $entry = $shortcuts.CreateShortcut($link)
    if ($entry.TargetPath -ine $launcher -or $entry.Arguments) { throw 'An installed shortcut bypasses the stable launcher.' }
}

function Assert-Refused([string] $Exe, [string] $Role = '') {
    $info = [Diagnostics.ProcessStartInfo]::new($Exe, $Role)
    $info.UseShellExecute = $false
    $info.RedirectStandardError = $true
    $info.RedirectStandardOutput = $true
    $process = [Diagnostics.Process]::Start($info)
    try {
        $stderr = $process.StandardError.ReadToEndAsync()
        $stdout = $process.StandardOutput.ReadToEndAsync()
        if (-not $process.WaitForExit(12000) -or $process.ExitCode -ne 78 -or
            -not $stderr.Wait(2500) -or -not $stdout.Wait(2500) -or $stdout.Result -cne '' -or
            $stderr.Result -cnotmatch '\ARELAI_WINDOWS_INSTALLED_BOOTSTRAP=refused\r?\n\z') {
            throw 'The installed bootstrap did not refuse this invalid invocation before startup.'
        }
    } finally {
        if (-not $process.HasExited) { $process.Kill($true); [void]$process.WaitForExit(5000) }
        $process.Dispose()
    }
}

# Assisted NSIS /S and --updated /S must not start an app without --force-run.
if (@(Get-CimInstance Win32_Process -Filter "Name = 'Rel.AI MCP.exe' OR Name = 'Rel.AI MCP Electron.exe'").Count -ne 0) {
    throw 'Silent installation unexpectedly started a desktop before the bootstrap test.'
}
$held = Join-Path (Split-Path -Parent $Install) ".relai-bootstrap-exact-$RunId.exe"
if (Test-Path -LiteralPath $held) { throw 'Unexpected executable backup in the isolated runner.' }
[IO.File]::Move($electron, $held)
try {
    Assert-Refused $launcher
    # Valid inert PE, padded to the exact size: a length-only check must fail.
    Copy-Item -LiteralPath (Join-Path ([Environment]::SystemDirectory) 'where.exe') -Destination $electron
    $wrong = [IO.File]::Open($electron, 'Open', 'Write', 'None')
    try { $wrong.SetLength($electronInput.Bytes) } finally { $wrong.Dispose() }
    $wrongInput = Get-ExactFile $electron
    if ($wrongInput.Bytes -ne $electronInput.Bytes -or $wrongInput.Sha -ceq $electronInput.Sha) { throw 'Invalid changed-image fixture.' }
    Assert-Refused $launcher
} finally {
    if (Test-Path -LiteralPath $electron -PathType Leaf) { [IO.File]::Delete($electron) }
    [IO.File]::Move($held, $electron)
}
Assert-SameFile $electron $electronInput
Assert-Refused $launcher '--relai-rejected-role'
$clone = Join-Path $TestRoot 'unregistered-bootstrap'
[void][IO.Directory]::CreateDirectory($clone)
Copy-Item -LiteralPath $launcher, $electron -Destination $clone
Assert-Refused (Join-Path $clone 'Rel.AI MCP.exe')

# Keep the ordinary app identity and the real launcher/utility process. Only
# fixture state and local credentials are supplied, without a launcher flag.
$profile = Join-Path ([Environment]::GetFolderPath('ApplicationData')) 'Rel.AI MCP'
$profileInfo = Get-Item -LiteralPath $profile -Force -ErrorAction SilentlyContinue
if ($profileInfo -and ((-not $profileInfo.PSIsContainer) -or ($profileInfo.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
    @(Get-ChildItem -LiteralPath $profile -Force | Where-Object Name -cne 'release-upgrade-sentinel.json').Count -ne 0)) {
    throw 'Unexpected saved production profile on the disposable runner.'
}
[void][IO.Directory]::CreateDirectory($profile)
$state = Join-Path $TestRoot 'bootstrap-state'
$project = Join-Path $TestRoot 'bootstrap-project'
[void][IO.Directory]::CreateDirectory($state)
[void][IO.Directory]::CreateDirectory($project)
@{ version = $version; launchCount = 0; running = $false; pendingConnectorRefreshRevision = ''; keepRunningOnClose = $false; pulseEnabled = $false; autoDownloadUpdates = $false } |
    ConvertTo-Json -Compress | Set-Content -LiteralPath (Join-Path $profile 'desktop-lifecycle.json') -Encoding utf8NoBOM
$listener = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback, 0)
$listener.Start()
try { $port = $listener.LocalEndpoint.Port } finally { $listener.Stop() }
$token = [Guid]::NewGuid().ToString('N')
$env:REL_AI_MCP_STATE_DIR = $state
$env:REL_AI_MCP_CONFIG = Join-Path $state 'config.json'
Remove-Item Env:REL_AI_ELECTRON_DEV_USER_DATA, Env:REL_AI_DESKTOP_SMOKE_NONCE -ErrorAction SilentlyContinue
@{ version = 7; stateDir = $state; telemetry = @{ diagnosticsEnabled = $false; usageReportingEnabled = $false; endpoint = '' };
    workspaces = @{ 'installed-bootstrap-fixture' = @{ path = $project; commands = @{}; testCommands = @{} } } } |
    ConvertTo-Json -Depth 5 -Compress | Set-Content -LiteralPath $env:REL_AI_MCP_CONFIG -Encoding utf8NoBOM
[IO.File]::WriteAllLines((Join-Path $state '.env'), [string[]]@("REL_AI_MCP_PORT=$port", "REL_AI_MCP_TOKEN=$token", 'REL_AI_MCP_LOCAL_ONLY=1'))
$health = "http://127.0.0.1:$port/health"
$mcp = "http://127.0.0.1:$port/mcp"
function Assert-PortClosed([string] $Phase) {
    if (@(Get-NetTCPConnection -LocalPort $port -State Listen -ErrorAction SilentlyContinue).Count -ne 0) {
        throw "The test loopback listener did not drain ($Phase)."
    }
}
function Test-Ready {
    try {
        $probe = Invoke-WebRequest -Uri $health -NoProxy -SkipHttpErrorCheck -TimeoutSec 1
        if ($probe.StatusCode -ne 200) { return $false }
        $authorized = Invoke-WebRequest -Uri $mcp -NoProxy -SkipHttpErrorCheck -TimeoutSec 2 -Headers @{ Authorization = "Bearer $token" }
        # This is the ordinary desktop readiness contract: GET reaches the
        # authenticated MCP route and receives its method-not-allowed response.
        return $authorized.StatusCode -eq 405
    } catch { return $false }
}

function Assert-OwnedPublicToolCatalog {
    $reference = Get-Content -LiteralPath (Join-Path $PSScriptRoot '..\release-manifest.json') -Raw | ConvertFrom-Json
    $protocol = [string]$reference.protocolVersion
    $headers = @{ Authorization = "Bearer $token"; Accept = 'application/json, text/event-stream';
        'MCP-Protocol-Version' = $protocol; 'MCP-Method' = 'tools/list' }
    $payload = @{ jsonrpc = '2.0'; id = 3101; method = 'tools/list'; params = @{ _meta = @{
        'io.modelcontextprotocol/protocolVersion' = $protocol
        'io.modelcontextprotocol/clientInfo' = @{ name = 'windows-installed-catalog-fixture'; version = '1.0.0' }
        'io.modelcontextprotocol/clientCapabilities' = @{}
    } } } | ConvertTo-Json -Compress -Depth 8
    $response = Invoke-WebRequest -Uri $mcp -Method Post -NoProxy -SkipHttpErrorCheck -TimeoutSec 10 -ContentType 'application/json' -Headers $headers -Body $payload
    if ($response.StatusCode -ne 200 -or [Text.Encoding]::UTF8.GetByteCount($response.Content) -gt 69632) {
        throw 'The app-owned HTTP catalog was unavailable or exceeded its response budget.'
    }
    $compare = @'
import fs from 'node:fs';
import {isDeepStrictEqual} from 'node:util';
import {verifyPackagedPublicToolCatalog} from './scripts/packaged-public-tool-catalog.mjs';
try {
  const body = fs.readFileSync(0,'utf8').trim();
  const frames = body.split(/\r?\n/).filter(line => line.startsWith('data:'));
  const reply = JSON.parse(frames.length === 1 ? frames[0].slice(5) : body);
  const {artifact,tools} = verifyPackagedPublicToolCatalog(process.argv[1], process.cwd());
  if (reply.jsonrpc !== '2.0' || reply.id !== 3101 || Object.hasOwn(reply,'error')
      || !isDeepStrictEqual(reply.result?.tools,tools)) process.exit(1);
  console.log('RELAI_WINDOWS_INSTALLED_PUBLIC_TOOL_CATALOG=rust-wasm sha256=' + artifact.sha256
    + ' tools=' + tools.length + ' app-owned-http-tools-list stock-schema-parity node-compactor-absent');
} catch { process.exit(1); }
'@
    $catalogReceipt = $response.Content | & node --input-type=module --eval $compare (Join-Path $Install 'resources')
    if ($LASTEXITCODE -ne 0 -or $catalogReceipt -cnotmatch '\ARELAI_WINDOWS_INSTALLED_PUBLIC_TOOL_CATALOG=rust-wasm sha256=[0-9a-f]{64} tools=[1-9][0-9]? app-owned-http-tools-list stock-schema-parity node-compactor-absent\z') {
        throw 'The authenticated app-owned catalog did not match the exact installed Rust and stock schema bytes.'
    }
    return $catalogReceipt
}

function Invoke-InstalledTurn([string] $Entry, [string] $Role = '', [switch] $IsBackground) {
    $turn = if ($IsBackground) { 'background-reopen' } elseif ($Role -ceq '--updated') { 'updated' } else { 'foreground-shortcut' }
    Assert-PortClosed "$turn before launch"
    $start = [Diagnostics.ProcessStartInfo]::new($Entry, $Role)
    $start.WorkingDirectory = $TestRoot
    $start.UseShellExecute = $Entry.EndsWith('.lnk', [StringComparison]::OrdinalIgnoreCase)
    $primary = [Diagnostics.Process]::Start($start)
    $runtime = $null
    $show = $null
    try {
        $deadline = [Diagnostics.Stopwatch]::StartNew()
        while ($deadline.Elapsed.TotalSeconds -lt 40 -and -not $primary.HasExited) {
            $ownedRows = @(Get-CimInstance Win32_Process -Filter "ParentProcessId = $($primary.Id)" |
                Where-Object ExecutablePath -ieq $electron)
            if ($ownedRows.Count -gt 1) { throw 'The installed launcher created more than one Electron host.' }
            if ($ownedRows.Count -eq 1) {
                if (-not $runtime) {
                    $runtime = [Diagnostics.Process]::GetProcessById($ownedRows[0].ProcessId)
                    # GetProcessById alone does not retain the handle required by ExitCode.
                    $runtimeHandle = $runtime.SafeHandle
                    if ($null -eq $runtimeHandle -or $runtimeHandle.IsInvalid -or $runtimeHandle.IsClosed) {
                        throw "Installed $turn desktop process handle could not be retained."
                    }
                }
                if ($runtime.Id -ne $ownedRows[0].ProcessId -or $runtime.HasExited -or
                    $runtime.MainModule.FileName -ine $electron -or $primary.MainModule.FileName -ine $launcher) {
                    throw 'The live process is not the installed launcher and its exact Electron child.'
                }
                if ($Role) {
                    if (-not ([string]$ownedRows[0].CommandLine).EndsWith(" $Role", [StringComparison]::Ordinal)) {
                        throw 'The installed launcher did not forward the expected fixed role.'
                    }
                }
                if (Test-Ready) { break }
            }
            Start-Sleep -Milliseconds 150
        }
        if (-not $runtime -or $runtime.HasExited -or $primary.HasExited -or -not (Test-Ready)) {
            throw 'The exact launcher did not retain a ready installed host.'
        }
        $denial = @{
            Uri = $mcp; Method = 'Post'; NoProxy = $true; SkipHttpErrorCheck = $true; TimeoutSec = 2;
            ContentType = 'application/json'; Headers = @{ Accept = 'application/json, text/event-stream' };
            Body = '{"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}'
        }
        $anonymous = Invoke-WebRequest @denial
        if ($anonymous.StatusCode -ne 401) { throw 'The installed MCP route did not require its fixture bearer.' }
        $owner = @(Get-NetTCPConnection -LocalAddress '127.0.0.1' -LocalPort $port -State Listen -ErrorAction Stop)
        if ($owner.Count -ne 1) { throw 'Could not identify the installed service listener.' }
        $service = Get-CimInstance Win32_Process -Filter "ProcessId = $($owner[0].OwningProcess)"
        if (-not $service -or $service.ParentProcessId -ne $runtime.Id -or $service.ExecutablePath -ine $electron) {
            throw 'The authenticated listener is not the exact installed host utility process.'
        }
        $serviceProcess = [Diagnostics.Process]::GetProcessById($service.ProcessId)
        try {
            if ($turn -ceq 'foreground-shortcut') {
                $catalogReceipt = Assert-OwnedPublicToolCatalog
                $catalogListener = @(Get-NetTCPConnection -LocalAddress '127.0.0.1' -LocalPort $port -State Listen -ErrorAction Stop)
                if ($runtime.HasExited -or $serviceProcess.HasExited -or $catalogListener.Count -ne 1 -or
                    $catalogListener[0].OwningProcess -ne $serviceProcess.Id) {
                    throw 'The installed utility process no longer owns the verified catalog listener.'
                }
                Write-Host $catalogReceipt
            }
            if ($IsBackground) {
                $runtime.Refresh()
                if ($runtime.MainWindowHandle -ne [IntPtr]::Zero) {
                    throw 'Launch-at-login role unexpectedly opened a foreground app window.'
                }
                # User reopening via the real shortcut must surface the same
                # session, not leave behind a second installed desktop owner.
                $showInfo = [Diagnostics.ProcessStartInfo]::new($menu)
                $showInfo.UseShellExecute = $true
                $show = [Diagnostics.Process]::Start($showInfo)
                if (-not $show.WaitForExit(10000) -or $show.ExitCode -ne 0) { throw 'The second shortcut did not yield to the running desktop.' }
            }
            # The configured default/reopen route is Overview. Do not post
            # WM_CLOSE to a splash, setup document, or untitled window.
            $dashboardTitle = "Overview $([char]0x00b7) Rel.AI MCP"
            $windowReady = $false
            $deadline.Restart()
            do {
                $runtime.Refresh()
                if ($runtime.HasExited -or $primary.HasExited) { throw "Installed $turn desktop exited before the dashboard." }
                if ($runtime.MainWindowHandle -ne [IntPtr]::Zero -and $runtime.MainWindowTitle -ceq $dashboardTitle) {
                    $windowReady = $true
                    break
                }
                Start-Sleep -Milliseconds 150
            } while ($deadline.Elapsed.TotalSeconds -lt 40)
            if (-not $windowReady) { throw "Installed $turn dashboard did not become ready for normal close." }
            $lifecycleFile = Join-Path $profile 'desktop-lifecycle.json'
            $before = Get-Content -LiteralPath $lifecycleFile -Raw | ConvertFrom-Json
            if ($before.running -ne $true -or $before.keepRunningOnClose -ne $false -or -not $before.launchId) {
                throw "Installed $turn lifecycle did not commit the normal-close fixture setting."
            }
            if (-not $runtime.CloseMainWindow()) { throw "Installed $turn dashboard did not accept normal close." }

            # The ordinary coordinator allows 35s for the service and up to
            # 90s across all bounded shutdown stages. Allow 5s for scheduling.
            if (-not $runtime.WaitForExit(95000)) { throw "Installed $turn desktop did not exit after normal close." }
            $desktopExitCode = $runtime.ExitCode
            if ($desktopExitCode -isnot [int]) { throw "Installed $turn desktop exit status is unavailable." }
            if ($desktopExitCode -ne 0) { throw "Installed $turn desktop exited uncleanly (exit $desktopExitCode)." }
            if (-not $primary.WaitForExit(5000)) { throw "Installed $turn launcher did not exit with its desktop." }
            if ($primary.ExitCode -ne 0) { throw "Installed $turn launcher exited uncleanly (exit $($primary.ExitCode))." }
            if (-not $serviceProcess.WaitForExit(5000)) { throw "Installed $turn local service did not drain." }
            Assert-PortClosed "$turn after normal close"
            $saved = Get-Content -LiteralPath $lifecycleFile -Raw | ConvertFrom-Json
            if ($saved.running -ne $false -or $saved.launchId -cne $before.launchId -or
                -not $saved.lastCleanExitAt -or $saved.lastCleanExitAt -ceq $before.lastCleanExitAt) {
                throw "Installed $turn lifecycle did not acknowledge this clean shutdown."
            }
        } finally { $serviceProcess.Dispose() }
    } finally {
        foreach ($process in @($show, $primary, $runtime)) {
            if ($null -ne $process) {
                if (-not $process.HasExited) { $process.Kill($true); [void]$process.WaitForExit(5000) }
                $process.Dispose()
            }
        }
    }
}

Invoke-InstalledTurn $menu
Invoke-InstalledTurn $launcher '--background' -IsBackground
Invoke-InstalledTurn $launcher '--updated'
Assert-SameFile $launcher $launcherInput
Assert-SameFile $electron $electronInput
Assert-SameFile $Artifact $artifactInput
Assert-SameFile $stampPath $stampInput
foreach ($relative in $catalogFiles.Keys) {
    Assert-SameFile (Join-Path $Install $relative) $catalogFiles[$relative]
}
Write-Host "RELAI_WINDOWS_INSTALLED_BOOTSTRAP_VERIFIED installer=$($artifactInput.Sha) launcher=$($launcherInput.Sha) electron=$($electronInput.Sha) shortcuts foreground background reopen drained refused=4"
