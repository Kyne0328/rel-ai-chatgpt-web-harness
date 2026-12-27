param(
    [Parameter(Mandatory = $true)][string] $Install,
    [Parameter(Mandatory = $true)][string] $Unpacked,
    [Parameter(Mandatory = $true)][string] $Artifact,
    [Parameter(Mandatory = $true)][ValidatePattern('^[0-9a-f]{64}$')][string] $ArtifactSha,
    [Parameter(Mandatory = $true)][string] $PortableArtifact,
    [Parameter(Mandatory = $true)][ValidatePattern('^[0-9a-f]{64}$')][string] $PortableSha,
    [Parameter(Mandatory = $true)][string] $TestRoot,
    [Parameter(Mandatory = $true)][string] $RunId
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
if ($env:GITHUB_ACTIONS -cne 'true' -or $env:RUNNER_ENVIRONMENT -cne 'github-hosted' -or
    $env:GITHUB_REF -cne 'refs/heads/rust-port' -or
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
# Join the ordinary package verifier's exact ASAR and backend inputs to the
# two actual NSIS-installed files. No installer phase rewrites either member.
$desktopAsarRelative = 'resources\app.asar'
$desktopBackendRelative = 'resources\bin\relai-native\desktop-backend\relai-mcp.exe'
$desktopFiles = @{
    $desktopAsarRelative = $null
    $desktopBackendRelative = $null
    'resources\src\runtimeBuildIdentity.js' = $null
    'resources\src\httpServer.ts' = $null
    'resources\build-provenance.json' = $null
}
foreach ($resourceRoot in @($Install, $Unpacked)) {
    $directory = $resourceRoot
    foreach ($part in @('resources', 'bin', 'relai-native', 'desktop-backend')) {
        $directory = Join-Path $directory $part
        $item = Get-Item -LiteralPath $directory -Force
        if (-not $item.PSIsContainer -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            throw 'Expected ordinary directories for the verified desktop package resources.'
        }
    }
}
$bearerRelative = 'resources\bin\relai-native\local-mcp-bearer\project.wasm'
$bearerFiles = @{
    $bearerRelative = $null
    'resources\src\http\configuredLocalBearerOwner.js' = $null
    'resources\src\core\nativeConfiguredLocalBearer.js' = $null
}
foreach ($files in @($catalogFiles, $bearerFiles, $desktopFiles)) {
    foreach ($relative in @($files.Keys)) {
        $files[$relative] = Get-ExactFile (Join-Path $Unpacked $relative)
        Assert-SameFile (Join-Path $Install $relative) $files[$relative]
    }
}
if ($stamp.backend.sha256 -cne $desktopFiles[$desktopBackendRelative].Sha -or
    $stamp.backend.size -ne $desktopFiles[$desktopBackendRelative].Bytes) {
    throw 'The bootstrap receipt does not bind the independently verified desktop backend.'
}
if ((Test-Path -LiteralPath (Join-Path $Install 'resources\src\tools\publicSchema.js')) -or
    (Test-Path -LiteralPath (Join-Path $Unpacked 'resources\src\tools\publicSchema.js'))) {
    throw 'The installed Windows catalog contains its superseded compactor.'
}
foreach ($resourceRoot in @($Install, $Unpacked)) {
    if (Test-Path -LiteralPath (Join-Path $resourceRoot 'resources\src\buildProvenance.js')) {
        throw 'The installed Windows runtime identity contains its superseded Node provenance reader.'
    }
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

# Keep the exact, authorized installer on its normal startup path. The sole
# changed byte is in a disposable copy of its fixed backend, not Electron.
$backendPath = Join-Path $Install $desktopBackendRelative
$backendInput = $desktopFiles[$desktopBackendRelative]
$heldBackend = Join-Path (Split-Path -Parent $Install) ".relai-bootstrap-backend-$RunId.exe"
if (Test-Path -LiteralPath $heldBackend) { throw 'Unexpected backend backup in the isolated runner.' }
[IO.File]::Move($backendPath, $heldBackend)
try {
    [IO.File]::Copy($heldBackend, $backendPath, $false)
    $changed = [IO.File]::Open($backendPath, 'Open', 'ReadWrite', 'None')
    try {
        $position = $changed.Length - 1
        $changed.Position = $position
        $last = $changed.ReadByte()
        if ($last -lt 0) { throw 'Unexpected empty backend fixture.' }
        $changed.Position = $position
        $changed.WriteByte([byte]($last -bxor 1))
    } finally { $changed.Dispose() }
    $altered = Get-ExactFile $backendPath
    if ($altered.Bytes -ne $backendInput.Bytes -or $altered.Sha -ceq $backendInput.Sha) {
        throw 'The backend refusal fixture must differ without changing its size.'
    }
    Assert-Refused $launcher
} finally {
    if (Test-Path -LiteralPath $backendPath -PathType Leaf) { [IO.File]::Delete($backendPath) }
    [IO.File]::Move($heldBackend, $backendPath)
}
Assert-SameFile $backendPath $backendInput
Assert-Refused $launcher '--relai-rejected-role'
$clone = Join-Path $TestRoot 'unregistered-bootstrap'
[void][IO.Directory]::CreateDirectory($clone)
Copy-Item -LiteralPath $launcher, $electron -Destination $clone
Assert-Refused (Join-Path $clone 'Rel.AI MCP.exe')

function Assert-StockClipboardProfile([string] $Directory) {
    $identity = [Security.Principal.WindowsIdentity]::GetCurrent()
    try {
        $sid = [Security.Principal.SecurityIdentifier]
        foreach ($entry in @($Directory, (Join-Path $Directory 'config.json'))) {
            $item = Get-Item -LiteralPath $entry -Force
            if ($item.PSIsContainer -ne ($entry -ceq $Directory) -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
                throw 'The disposable Clipboard profile is not an ordinary directory and primary file.'
            }
            $acl = Get-Acl -LiteralPath $entry
            $rules = @($acl.GetAccessRules($true, $true, $sid))
            if (-not $acl.AreAccessRulesProtected -or -not $acl.GetOwner($sid).Equals($identity.User) -or
                $rules.Count -ne 1 -or -not $rules[0].IdentityReference.Equals($identity.User) -or
                $rules[0].AccessControlType -ne 'Allow' -or $rules[0].FileSystemRights -ne 'FullControl') {
                throw 'The disposable Clipboard profile is not private to the current user.'
            }
        }
    } finally { $identity.Dispose() }
}

function New-StockClipboardProfile(
    [ValidateSet('bootstrap-state', 'portable-positive-state', 'portable-withheld-state')][string] $Name
) {
    # The installed worker checks the token user on both objects. Elevated
    # hosted runners can create Administrators-owned files in shared TEMP.
    # Supply protection at creation, never change an existing ACL or token.
    $directory = Join-Path $TestRoot $Name
    if (Test-Path -LiteralPath $directory) { throw 'The Clipboard fixture root is not fresh.' }
    $identity = [Security.Principal.WindowsIdentity]::GetCurrent()
    try {
        $owner = $identity.User
        $folder = [Security.AccessControl.DirectorySecurity]::new()
        $file = [Security.AccessControl.FileSecurity]::new()
        foreach ($acl in @($folder, $file)) {
            $acl.SetAccessRuleProtection($true, $false)
            $acl.SetOwner($owner)
        }
        $folder.SetAccessRule([Security.AccessControl.FileSystemAccessRule]::new(
            $owner, 'FullControl', 'ContainerInherit,ObjectInherit', 'None', 'Allow'))
        $file.SetAccessRule([Security.AccessControl.FileSystemAccessRule]::new($owner, 'FullControl', 'Allow'))
        [IO.FileSystemAclExtensions]::Create([IO.DirectoryInfo]::new($directory), $folder)
        $config = [IO.FileInfo]::new((Join-Path $directory 'config.json'))
        $stream = [IO.FileSystemAclExtensions]::Create($config, 'CreateNew', 'Write', 'None', 4096, 'None', $file)
        $stream.Dispose()
    } finally { $identity.Dispose() }
    Assert-StockClipboardProfile $directory
    return $directory
}

# Keep the ordinary app identity and the real launcher/utility process. Only
# fixture state and local credentials are supplied, without a launcher flag.
$profile = Join-Path ([Environment]::GetFolderPath('ApplicationData')) 'Rel.AI MCP'
$profileInfo = Get-Item -LiteralPath $profile -Force -ErrorAction SilentlyContinue
if ($profileInfo -and ((-not $profileInfo.PSIsContainer) -or ($profileInfo.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
    @(Get-ChildItem -LiteralPath $profile -Force | Where-Object Name -cne 'release-upgrade-sentinel.json').Count -ne 0)) {
    throw 'Unexpected saved production profile on the disposable runner.'
}
[void][IO.Directory]::CreateDirectory($profile)
$state = New-StockClipboardProfile 'bootstrap-state'
$project = Join-Path $TestRoot 'bootstrap-project'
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
$tunnelA = 'tunnel_bootstrapFixtureA1234'
$tunnelB = 'tunnel_bootstrapFixtureB1234'
$tunnelUnconfigured = 'tunnel_bootstrapUnknown1234'
$tunnelSettings = Join-Path $state 'openai-additional-tunnels.json'
$mintFixture = @'
import fs from 'node:fs';
import path from 'node:path';
import {pathToFileURL} from 'node:url';
try {
  const {tunnelLocalToken} = await import(pathToFileURL(path.join(process.argv[1], 'src/mcp/tunnelIdentity.js')));
  const secret = fs.readFileSync(0,'utf8').trim();
  process.stdout.write(JSON.stringify(process.argv.slice(2).map(id => tunnelLocalToken(secret,id))));
} catch { process.exit(1); }
'@
$fixtureCredentialsJson = $token | & node --input-type=module --eval $mintFixture (Join-Path $Install 'resources') $tunnelA $tunnelB $tunnelUnconfigured
if ($LASTEXITCODE -ne 0 -or -not $fixtureCredentialsJson) { throw 'Could not prepare the disposable tunnel authorization fixture.' }
$fixtureCredentials = @($fixtureCredentialsJson | ConvertFrom-Json)
if ($fixtureCredentials.Count -ne 3 -or @($fixtureCredentials | Select-Object -Unique).Count -ne 3) {
    throw 'Expected three distinct disposable tunnel credentials.'
}
function Set-FixtureTunnelPeers([string[]] $Ids) {
    # A colon rejects this inert record before secure storage or the runtime
    # pool can start a tunnel. Only server-side configured ids are exercised.
    $peers = @($Ids | ForEach-Object { @{ tunnelId = $_; label = 'Fixture'; enabled = $true;
        encryptedApiKey = 'fixture:no-runtime-key' } })
    $document = @{ version = 1; connections = $peers } | ConvertTo-Json -Compress -Depth 4
    [IO.File]::WriteAllText($tunnelSettings, $document, [Text.UTF8Encoding]::new($false))
}
function Assert-McpStatus([string] $Bearer, [int] $Expected) {
    $headers = @{}
    if ($Bearer) { $headers.Authorization = "Bearer $Bearer" }
    $response = Invoke-WebRequest -Uri $mcp -NoProxy -SkipHttpErrorCheck -TimeoutSec 3 -Headers $headers
    if ($response.StatusCode -ne $Expected -or ($Expected -eq 401 -and
        $response.Headers['WWW-Authenticate'] -cnotcontains 'Bearer realm="rel-ai-local"')) {
        throw 'The installed utility changed its configured local or tunnel authentication decisions.'
    }
}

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

function Assert-OwnedRuntimeBuildIdentity {
    try {
        $dashboard = "http://127.0.0.1:$port/dashboard?token=$([uri]::EscapeDataString($token))"
        $launch = Invoke-WebRequest -Uri $dashboard -NoProxy -SkipHttpErrorCheck -TimeoutSec 10 -SessionVariable ownedDashboard
        if ($launch.StatusCode -ne 200) { throw 'missing dashboard session' }
        $runtime = Invoke-WebRequest -Uri "http://127.0.0.1:$port/api/dashboard/v10" -NoProxy -SkipHttpErrorCheck -TimeoutSec 10 -WebSession $ownedDashboard
        if ($runtime.StatusCode -ne 200 -or [Text.Encoding]::UTF8.GetByteCount($runtime.Content) -gt 1048576) {
            throw 'missing dashboard runtime'
        }
    } catch { throw 'Could not read the installed utility-owned runtime build identity over the authenticated dashboard.' }
    $compare = @'
import fs from 'node:fs';
import path from 'node:path';
import {verifyWindowsRuntimeBuildStatus} from './scripts/packaged-windows-runtime-build-status.mjs';
try {
  const root = process.argv[1];
  verifyWindowsRuntimeBuildStatus(root, process.cwd());
  const response = JSON.parse(fs.readFileSync(0,'utf8'));
  const id = response.runtime?.buildIdentity;
  const status = JSON.parse(fs.readFileSync(path.join(root,'build-provenance.json'),'utf8'));
  if (response.ok !== true || id?.state !== 'recorded' || id.provenanceSchemaVersion !== 1
      || id.sourceFingerprint !== status.sourceFingerprint || id.buildId !== status.sourceFingerprint.slice(0,12)
      || id.sourceRevision !== status.sourceRevision || id.builtAt !== status.builtAt || id.dirty !== status.dirty
      || !Number.isFinite(Date.parse(id.startedAt)) || !/^[A-Za-z0-9_-]{43}$/.test(id.schemaDigest)) process.exit(1);
  console.log('RELAI_WINDOWS_INSTALLED_RUNTIME_BUILD_IDENTITY=rust app-owned-http node-provenance-absent');
} catch { process.exit(1); }
'@
    $receipt = $runtime.Content | & node --input-type=module --eval $compare (Join-Path $Install 'resources')
    if ($LASTEXITCODE -ne 0 -or $receipt -cne 'RELAI_WINDOWS_INSTALLED_RUNTIME_BUILD_IDENTITY=rust app-owned-http node-provenance-absent') {
        throw 'The app-owned runtime build identity did not match the exact installed Rust projection.'
    }
    return $receipt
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

# Exercise the foreground shortcut's real utility, not the source manager.
# Keep the local token on stdin. The probe never emits pixels, OCR or RPC data.
function Assert-OwnedComputerWindows {
    $PSNativeCommandUseErrorActionPreference = $false
    $OutputEncoding = [Text.UTF8Encoding]::new($false)
    $probe = @'
import fs from 'node:fs';
let describeFailure;
try {
  const fixture = await import('./test/fixtures/app-capture-dispatch-probe.mjs');
  describeFailure = fixture.installedWindowFailureLine;
  const token = fs.readFileSync(0,'utf8').replace(/\r?\n$/,'');
  await fixture.runOwnedDispatchAcceptance(process.cwd(),process.argv[1],{port:Number(process.argv[2]),token});
  console.log('owned-window-check-complete');
} catch (error) {
  console.log(describeFailure?.(error) ?? 'owned-window-check-failed phase=entry category=unexpected native=none revoke=not-run cleanup=not-run');
  process.exitCode = 1;
}
'@
    $result = @($token | & node --input-type=module --eval $probe $TestRoot $port 2>$null)
    $exitCode = $LASTEXITCODE
    if ($exitCode -ne 0 -or $result.Count -ne 1 -or $result[0] -cne 'owned-window-check-complete') {
        $shape = '\Aowned-window-check-failed phase=(entry|admission|spawn|ready|identity|unapproved|approve|screenshot|observe|wrong-window|wrong-title|revoke|revoked|cleanup)' +
            ' category=(unexpected|guard|start|deadline|child-exit|ready-record|identity|request|http-auth|http-status|rpc|tool-error|disabled|authorization|approval|stale|capture-unavailable|denial-payload|reply-shape|geometry|pixels|observation|descendant-missing|descendant-source|descendant-duplicate|descendant-role-(?:absent|empty|non-string|prefixed-button|case-variant|padded|button|custom|window|text|known-other|unknown)|descendant-identity|descendant-display|descendant-bounds|ocr|cleanup)' +
            ' native=(none|target|baseline|occluder|child-identity|child-bounds|publish|window-loop) revoke=(not-run|verified|failed) cleanup=(not-run|verified|timeout|receipt|windows|exit|failed)\z'
        if ($exitCode -ne 0 -and $result.Count -eq 1 -and $result[0] -cmatch $shape) {
            throw "The authenticated installed Computer window proof failed ($($result[0]))."
        }
        throw 'The authenticated installed Computer window proof failed without an allowlisted probe diagnostic.'
    }
    return "RELAI_WINDOWS_INSTALLED_COMPUTER_WINDOWS=app-owned-http installer=$ArtifactSha tools-call screenshot observe exact-target child-bounds stale-refused revoked both-destroyed"
}

function New-UpdateTimingFixture {
    # The existing disposable userData is owned and the prior app has drained.
    # Seed only a journal, not an installer, download, or updater connection.
    $seeded = [DateTimeOffset]::UtcNow
    $started = $seeded.AddSeconds(-20)
    $at = { param([int] $seconds) $started.AddSeconds($seconds).ToString('yyyy-MM-ddTHH:mm:ss.fffZ', [Globalization.CultureInfo]::InvariantCulture) }
    $record = @{ schemaVersion = 2; targetVersion = $version; phase = 'installing';
        sourcePid = $PID; startedAt = (& $at 0); updatedAt = (& $at 9); message = '';
        events = @{ preparing = (& $at 0); stopping = (& $at 2); closing = (& $at 5); installing = (& $at 9) } }
    $bytes = [Text.Encoding]::UTF8.GetBytes(($record | ConvertTo-Json -Depth 4 -Compress))
    $file = [IO.File]::Open((Join-Path $profile 'update-installing.json'), [IO.FileMode]::CreateNew,
        [IO.FileAccess]::Write, [IO.FileShare]::None)
    try { $file.Write($bytes, 0, $bytes.Length) } finally { $file.Dispose() }
    return $seeded
}

function Assert-OwnedUpdateTiming([Diagnostics.Process] $Runtime, [DateTimeOffset] $Seeded) {
    $log = Join-Path $profile 'diagnostics\service.log'
    $deadline = [Diagnostics.Stopwatch]::StartNew()
    do {
        if ($Runtime.HasExited -or $Runtime.MainModule.FileName -ine $electron) {
            throw 'The verified installed updater host exited before its timing observation.'
        }
        $info = Get-Item -LiteralPath $log -Force -ErrorAction SilentlyContinue
        if ($info) {
            if ($info.PSIsContainer -or ($info.Attributes -band [IO.FileAttributes]::ReparsePoint) -or $info.Length -gt 262144) {
                throw 'Cannot bound the installed update timing diagnostic.'
            }
            $completionEntries = @(Get-Content -LiteralPath $log -Tail 40 | ForEach-Object {
                try { $entry = $_ | ConvertFrom-Json -AsHashtable } catch { return }
                if ($entry['source'] -ceq 'updater' -and $entry['details'] -and
                    $entry['details']['targetVersion'] -ceq $version -and $entry['details']['updateTiming'] -and
                    [DateTimeOffset]$entry['ts'] -ge $Seeded) {
                    $entry
                }
            })
            if ($completionEntries.Count -gt 1) { throw 'The installed update completion diagnostic was duplicated.' }
            if ($completionEntries.Count -eq 1) {
                $timing = $completionEntries[0]['details']['updateTiming']
                $ordered = @('preparingMs', 'stoppingMs', 'closingMs', 'installingMs', 'startingMs', 'completeMs')
                if ($timing.Count -ne 7) { throw 'The installed native update timing has unexpected fields.' }
                foreach ($field in ($ordered + 'totalMs')) {
                    $value = $timing[$field]
                    if (($value -isnot [int64] -and $value -isnot [int32]) -or $value -lt 0) {
                        throw 'The installed native update timing is not a bounded millisecond count.'
                    }
                }
                $sum = ($ordered | ForEach-Object { $timing[$_] } | Measure-Object -Sum).Sum
                if ($timing['preparingMs'] -ne 2000 -or $timing['stoppingMs'] -ne 3000 -or
                    $timing['closingMs'] -ne 4000 -or $timing['installingMs'] -lt 11000 -or
                    $timing['completeMs'] -ne 0 -or $timing['totalMs'] -ne $sum -or
                    $timing['totalMs'] -lt 20000 -or $timing['totalMs'] -gt 120000) {
                    throw 'The installed native update timing did not observe the exact fixture phases.'
                }
                return
            }
        }
        Start-Sleep -Milliseconds 100
    } while ($deadline.Elapsed.TotalSeconds -lt 8)
    throw 'The actual installed updated launch did not report its completion timing.'
}

# As in the installed native setup proof, use UI Automation only underneath
# a held application HWND. Never address the desktop, send input, or expose
# a remote debugger. Names here describe the installed app's own UI.
function Find-InstalledLogoutElement($Scope, [int] $Owner, [string] $Name, $Type, [switch] $ControlView) {
    $conditions = @(
        [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::NameProperty, $Name),
        [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::ControlTypeProperty, $Type)
    )
    if ($ControlView) { $conditions += [System.Windows.Automation.Automation]::ControlViewCondition }
    $condition = [System.Windows.Automation.AndCondition]::new([System.Windows.Automation.Condition[]]$conditions)
    $elements = $Scope.FindAll([System.Windows.Automation.TreeScope]::Descendants, $condition)
    if ($elements.Count -gt 1) { throw 'The installed Logout control was ambiguous.' }
    if ($elements.Count -eq 0) { return $null }
    $element = $elements[0]
    if ($element.Current.ProcessId -ne $Owner -or $element.Current.Name -cne $Name -or $element.Current.ControlType -ne $Type) {
        throw 'The installed Logout control was not owned by the pinned app window.'
    }
    return $element
}

function Invoke-InstalledLogoutUi([Diagnostics.Process] $Runtime, [Diagnostics.Process] $Service, [ref] $Phase, [ref] $InvokedAt) {
    Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
    $hwnd = $Runtime.MainWindowHandle
    if ($hwnd -eq [IntPtr]::Zero -or $Runtime.HasExited -or $Runtime.MainModule.FileName -ine $electron) {
        throw 'The installed Logout Dashboard was not retained.'
    }
    $deadline = [Diagnostics.Stopwatch]::StartNew()
    $step = 0
    $scrolled = $false
    while ($step -lt 4 -and $deadline.Elapsed.TotalSeconds -lt 40) {
        $Phase.Value = @('settings', 'connection', 'logout', 'confirm')[$step]
        $Runtime.Refresh()
        if ($Runtime.HasExited -or $Runtime.MainWindowHandle -ne $hwnd -or $Runtime.MainModule.FileName -ine $electron) {
            throw 'The installed Logout Dashboard changed before its action.'
        }
        $action = $null
        try {
            $root = [System.Windows.Automation.AutomationElement]::FromHandle($hwnd)
            if (-not $root -or $root.Current.ProcessId -ne $Runtime.Id) {
                throw 'The installed Logout root was not the pinned Dashboard.'
            }
            $scope = $root
            if ($step -eq 3) {
                $scope = Find-InstalledLogoutElement $root $Runtime.Id 'Log out of Rel.AI' ([System.Windows.Automation.ControlType]::Window)
                if (-not $scope) { Start-Sleep -Milliseconds 150; continue }
                $keep = Find-InstalledLogoutElement $scope $Runtime.Id 'Keep my local Rel.AI data' ([System.Windows.Automation.ControlType]::CheckBox)
                $toggle = $null
                if (-not $keep -or $keep.Current.IsOffscreen -or -not $keep.TryGetCurrentPattern(
                        [System.Windows.Automation.TogglePattern]::Pattern, [ref]$toggle) -or
                    $toggle.Current.ToggleState -ne [System.Windows.Automation.ToggleState]::On) {
                    throw 'The installed Logout confirmation did not keep local data selected.'
                }
            }
            $name = @('Settings', 'Connection', 'Log out', 'Log out')[$step]
            $type = if ($step -lt 2) { [System.Windows.Automation.ControlType]::Hyperlink } else { [System.Windows.Automation.ControlType]::Button }
            $element = Find-InstalledLogoutElement $scope $Runtime.Id $name $type
            if ($element -and $element.Current.IsEnabled) {
                if ($element.Current.IsOffscreen -and $step -eq 2 -and -not $scrolled) {
                    $scroll = $null
                    if ($element.TryGetCurrentPattern([System.Windows.Automation.ScrollItemPattern]::Pattern, [ref]$scroll)) {
                        $scrolled = $true
                        $scroll.ScrollIntoView()
                    }
                } elseif (-not $element.Current.IsOffscreen -and -not $element.Current.BoundingRectangle.IsEmpty) {
                    if (-not $element.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern, [ref]$action)) {
                        throw 'The exact installed Logout control did not expose Invoke.'
                    }
                }
            }
        } catch [System.Windows.Automation.ElementNotAvailableException] {
            $action = $null
        }
        if (-not $action) { Start-Sleep -Milliseconds 150; continue }
        $Runtime.Refresh()
        if ($Runtime.HasExited -or $Runtime.MainWindowHandle -ne $hwnd -or $element.Current.ProcessId -ne $Runtime.Id) {
            throw 'The installed Logout control changed at Invoke.'
        }
        # Never retry an Invoke (even if the provider disappears as Logout exits).
        if ($step -eq 3) {
            $listeners = @(Get-NetTCPConnection -LocalAddress '127.0.0.1' -LocalPort $port -State Listen -ErrorAction Stop)
            if ($listeners.Count -ne 1 -or $listeners[0].OwningProcess -ne $Service.Id -or $Service.HasExited -or
                $toggle.Current.ToggleState -ne [System.Windows.Automation.ToggleState]::On) {
                throw 'The exact installed Logout admission changed at confirmation.'
            }
            $InvokedAt.Value = [DateTime]::UtcNow
        }
        $action.Invoke()
        $step++
    }
    if ($step -ne 4) {
        throw 'The exact installed Logout UI was unavailable.'
    }
}

function Initialize-InstalledLogoutWindowProbe {
    Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;

public static class RelaiInstalledLogoutWindowProbe {
    [StructLayout(LayoutKind.Sequential)]
    struct Rect { public int Left, Top, Right, Bottom; }
    [DllImport("user32.dll")] static extern bool IsWindow(IntPtr hwnd);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr hwnd);
    [DllImport("user32.dll")] static extern bool IsIconic(IntPtr hwnd);
    [DllImport("user32.dll")] static extern IntPtr GetAncestor(IntPtr hwnd, uint flags);
    [DllImport("user32.dll")] static extern IntPtr MonitorFromWindow(IntPtr hwnd, uint flags);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint owner);
    [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr hwnd, out Rect bounds);

    public static string Inspect(IntPtr hwnd, uint expectedOwner) {
        uint owner;
        Rect bounds;
        if (!IsWindow(hwnd)) return "setup-window-stale";
        if (GetWindowThreadProcessId(hwnd, out owner) == 0 || owner != expectedOwner) return "setup-window-owner";
        if (GetAncestor(hwnd, 2) != hwnd) return "setup-window-not-top-level";
        if (!IsWindowVisible(hwnd) || IsIconic(hwnd) || MonitorFromWindow(hwnd, 0) == IntPtr.Zero ||
            !GetWindowRect(hwnd, out bounds) || bounds.Right <= bounds.Left || bounds.Bottom <= bounds.Top) {
            return "setup-window-not-visible";
        }
        return GetWindowThreadProcessId(hwnd, out owner) != 0 && owner == expectedOwner
            ? "setup-ready" : "setup-window-owner";
    }
}
'@
}

function Get-LiveInstalledLogoutSetup([Diagnostics.Process] $Runtime, [IntPtr] $Hwnd) {
    # Start at the exact, already pinned and visible top-level window, not a
    # caption or the process's inferred MainWindowHandle. Only read the
    # document's own URL and fixed normal wizard controls, never input values.
    try {
        $root = [System.Windows.Automation.AutomationElement]::FromHandle($Hwnd)
        if (-not $root -or $root.Current.ProcessId -ne $Runtime.Id -or
            ([IntPtr]$root.Current.NativeWindowHandle) -ne $Hwnd) { return 'setup-live-root-mismatch' }
        $documentType = [System.Windows.Automation.PropertyCondition]::new(
            [System.Windows.Automation.AutomationElement]::ControlTypeProperty, [System.Windows.Automation.ControlType]::Document)
        $documentCondition = [System.Windows.Automation.AndCondition]::new([System.Windows.Automation.Condition[]]@(
            $documentType, [System.Windows.Automation.Automation]::ControlViewCondition))
        $documents = $root.FindAll([System.Windows.Automation.TreeScope]::Descendants, $documentCondition)
        if ($documents.Count -ne 1) { return 'setup-live-document-count' }
        $document = $documents[0]
        $value = $null
        if ($document.Current.ProcessId -ne $Runtime.Id -or $document.Current.IsOffscreen -or
            $document.Current.BoundingRectangle.IsEmpty -or
            -not $document.TryGetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern, [ref]$value)) {
            return 'setup-live-document-unavailable'
        }
        if ($value.Current.Value -cne 'relai-app://renderer/wizard.html') { return 'setup-live-document-route' }
        $heading = Find-InstalledLogoutElement $document $Runtime.Id 'Connect this computer to OpenAI' ([System.Windows.Automation.ControlType]::Text) -ControlView
        if (-not $heading -or $heading.Current.IsOffscreen -or $heading.Current.BoundingRectangle.IsEmpty) {
            return 'setup-live-heading-missing'
        }
        $connect = Find-InstalledLogoutElement $document $Runtime.Id 'Connect this computer' ([System.Windows.Automation.ControlType]::Button) -ControlView
        if (-not $connect -or -not $connect.Current.IsEnabled) { return 'setup-live-action-missing' }
        if ($value.Current.Value -cne 'relai-app://renderer/wizard.html') { return 'setup-live-document-route' }
        return [RelaiInstalledLogoutWindowProbe]::Inspect($Hwnd, [uint32]$Runtime.Id)
    } catch {
        return 'setup-live-provider-unavailable'
    }
}

function Get-InstalledLogoutSetupState([Diagnostics.Process] $Runtime, [DateTime] $After) {
    $markerFile = Join-Path $state 'controller-runtime.json'
    $item = Get-Item -LiteralPath $markerFile -Force -ErrorAction SilentlyContinue
    if (-not $item) { return @{ Step = 'setup-controller-marker-missing' } }
    if ($item.PSIsContainer -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        return @{ Step = 'setup-controller-marker-invalid' }
    }
    try {
        # The ordinary main-process marker is atomically replaced. Share
        # delete while taking one bounded snapshot of exactly that handle.
        $share = [IO.FileShare]::ReadWrite -bor [IO.FileShare]::Delete
        $stream = [IO.File]::Open($markerFile, [IO.FileMode]::Open, [IO.FileAccess]::Read, $share)
        try {
            $length = $stream.Length
            if ($length -lt 1 -or $length -gt 4096) { return @{ Step = 'setup-controller-marker-invalid' } }
            $bytes = [byte[]]::new([int]$length)
            $stream.ReadExactly($bytes)
            if ($stream.ReadByte() -ne -1) { return @{ Step = 'setup-controller-marker-invalid' } }
        } finally { $stream.Dispose() }
        $marker = [Text.UTF8Encoding]::new($false, $true).GetString($bytes) | ConvertFrom-Json -AsHashtable
        if ($marker -isnot [Collections.IDictionary] -or $marker['schemaVersion'] -ne 1 -or
            ($marker['pid'] -isnot [long] -and $marker['pid'] -isnot [int]) -or
            $marker['packaged'] -isnot [bool] -or -not $marker['packaged'] -or
            $marker['version'] -isnot [string] -or $marker['version'] -cne $version -or
            $marker['execPath'] -isnot [string] -or $marker['execPath'] -ine $electron -or
            $marker['resourcesPath'] -isnot [string] -or $marker['appPath'] -isnot [string] -or
            $marker['resourcesPath'] -ine (Join-Path $Install 'resources') -or
            $marker['appPath'] -ine (Join-Path $Install $desktopAsarRelative)) {
            return @{ Step = 'setup-controller-marker-identity' }
        }
        if ($marker['pid'] -ne $Runtime.Id) { return @{ Step = 'setup-controller-marker-other-generation' } }
        $startedAt = ([DateTimeOffset]$marker['startedAt']).UtcDateTime
        if ($startedAt -lt $After -or $startedAt -lt $Runtime.StartTime.ToUniversalTime() -or $startedAt -gt [DateTime]::UtcNow) {
            return @{ Step = 'setup-controller-marker-chronology' }
        }
    } catch {
        return @{ Step = 'setup-controller-marker-invalid' }
    }
    # The main process atomically writes its base identity before recording a
    # view. Missing Hashtable keys return null without a strict-mode error.
    $view = $marker['initialView']
    if ($null -eq $view) { return @{ Step = 'setup-route-not-recorded'; StartedAt = $startedAt } }
    if ($view -isnot [Collections.IDictionary] -or $view['phase'] -isnot [string]) { return @{ Step = 'setup-route-invalid' } }
    switch -CaseSensitive -Exact ($view['phase']) {
        'configured' { return @{ Step = 'setup-route-configured' } }
        'update' { return @{ Step = 'setup-route-update' } }
        'normal-loading' { return @{ Step = 'setup-route-normal-loading' } }
        'normal-load-failed' { return @{ Step = 'setup-route-normal-load-failed' } }
        'normal-response-invalid' { return @{ Step = 'setup-route-normal-response-invalid' } }
        'normal-dom-unverified' { return @{ Step = 'setup-route-normal-dom-unverified' } }
        'normal-window-unavailable' { return @{ Step = 'setup-route-normal-window-unavailable' } }
        'normal-ready' {
            $number = [long]0
            if ($view['hwnd'] -isnot [string] -or $view['hwnd'] -cnotmatch '\A[1-9][0-9]{0,18}\z' -or
                -not [long]::TryParse($view['hwnd'], [ref]$number) -or $number -le 0) {
                return @{ Step = 'setup-route-invalid' }
            }
            $hwnd = [IntPtr]::new($number)
            $step = [RelaiInstalledLogoutWindowProbe]::Inspect($hwnd, [uint32]$Runtime.Id)
            if ($step -ceq 'setup-ready') { $step = Get-LiveInstalledLogoutSetup $Runtime $hwnd }
            if ($step -ceq 'setup-ready') {
                $Runtime.Refresh()
                if ($Runtime.HasExited) { return @{ Step = 'setup-process-exited' } }
                if ($Runtime.MainModule.FileName -ine $electron) { return @{ Step = 'setup-window-owner' } }
                return @{ Step = $step; Hwnd = $hwnd; StartedAt = $startedAt }
            }
            return @{ Step = $step }
        }
        default { return @{ Step = 'setup-route-invalid' } }
    }
}

function Pin-InstalledLogoutLauncher($Row, $Prior, [DateTime] $After) {
    if ($Row.ProcessId -eq $Prior.Id -or $Row.CreationDate.ToUniversalTime() -lt $After) {
        throw 'Logout did not produce a new installed launcher generation.'
    }
    $candidate = [Diagnostics.Process]::GetProcessById($Row.ProcessId)
    $retained = $false
    try {
        $handle = $candidate.SafeHandle
        if (-not $handle -or $handle.IsInvalid -or $handle.IsClosed -or $candidate.HasExited -or
            $candidate.MainModule.FileName -ine $launcher -or $candidate.SessionId -ne $Row.SessionId -or
            $candidate.StartTime.ToUniversalTime() -lt $After) {
            throw 'The replacement installed launcher could not be pinned.'
        }
        $retained = $true
        return $candidate
    } finally { if (-not $retained) { $candidate.Dispose() } }
}

function Read-InstalledLogoutStartupFile([string] $Path, [int] $Limit, [switch] $Tail) {
    $item = Get-Item -LiteralPath $Path -Force -ErrorAction Stop
    if ($item.PSIsContainer -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) { return $null }
    $share = [IO.FileShare]::ReadWrite -bor [IO.FileShare]::Delete
    $stream = [IO.File]::Open($Path, [IO.FileMode]::Open, [IO.FileAccess]::Read, $share)
    try {
        $length = $stream.Length
        if ($length -lt 1 -or (($length -gt $Limit) -and -not $Tail)) { return $null }
        $offset = [Math]::Max([long]0, $length - $Limit)
        if ($offset -gt 0) { $stream.Position = $offset }
        $bytes = [byte[]]::new([int]($length - $offset))
        $stream.ReadExactly($bytes)
        $text = [Text.Encoding]::UTF8.GetString($bytes)
        if ($Tail) {
            # Observe complete rows only, not a partial cap boundary or append.
            if ($offset -gt 0) {
                $split = $text.IndexOf([char]10)
                if ($split -lt 0) { return $null }
                $text = $text.Substring($split + 1)
            }
            $last = $text.LastIndexOf([char]10)
            if ($last -lt 0) { return $null }
            $text = $text.Substring(0, $last + 1)
        }
        return $text
    } finally { $stream.Dispose() }
}

function Get-InstalledLogoutStartupEvidence($Before, [string] $LifecycleFile, [DateTime] $StartedAt) {
    $lifecycle = 'not-confirmed'
    $readyEvent = 'unavailable'
    $writeError = 'unavailable'
    $profileParent = $null
    try {
        $profileParent = Get-Item -LiteralPath (Split-Path -Parent $LifecycleFile) -Force -ErrorAction Stop
        if (-not $profileParent.PSIsContainer -or ($profileParent.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            throw 'The synthetic profile evidence directory changed.'
        }
        $snapshot = Read-InstalledLogoutStartupFile $LifecycleFile 4096
        if ($snapshot) {
            $saved = ConvertFrom-Json -InputObject $snapshot -AsHashtable
            if ($saved -is [Collections.IDictionary]) {
                if ($saved['launchCount'] -eq $Before.launchCount -and $saved['launchId'] -ceq $Before.launchId) {
                    $lifecycle = 'previous'
                } elseif ($saved['running'] -eq $true -and $saved['launchId'] -and $saved['launchId'] -cne $Before.launchId -and
                    $saved['launchCount'] -eq ($Before.launchCount + 1) -and $saved['lastCleanExitAt'] -and
                    $saved['lastCleanExitAt'] -cne $Before.lastCleanExitAt -and $saved['launchedAt'] -and
                    ([DateTimeOffset]$saved['launchedAt']).UtcDateTime -ge $StartedAt) {
                    $lifecycle = 'new-committed'
                }
            }
        }
    } catch {}
    try {
        if (-not $profileParent -or -not $profileParent.PSIsContainer -or
            ($profileParent.Attributes -band [IO.FileAttributes]::ReparsePoint)) { throw 'The synthetic profile evidence directory changed.' }
        $logDirectory = Get-Item -LiteralPath (Join-Path $profileParent.FullName 'diagnostics') -Force -ErrorAction Stop
        if (-not $logDirectory.PSIsContainer -or ($logDirectory.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            throw 'The synthetic startup log directory changed.'
        }
        $tail = Read-InstalledLogoutStartupFile (Join-Path $logDirectory.FullName 'service.log') 16384 -Tail
        if ($tail) {
            $readyEvent = $writeError = 'not-observed'
            foreach ($line in $tail.Split([char]10)) {
                if (-not $line.Contains('Desktop lifecycle ready.') -and
                    -not $line.Contains('Could not record the initial desktop view.')) { continue }
                try {
                    $row = ConvertFrom-Json -InputObject $line -AsHashtable
                    if ($row -isnot [Collections.IDictionary] -or -not ($row['lastTs'] -or $row['ts'])) { continue }
                    $time = if ($row['lastTs']) { [DateTimeOffset]$row['lastTs'] } else { [DateTimeOffset]$row['ts'] }
                    if ($time.UtcDateTime -lt $StartedAt -or $time.UtcDateTime -gt [DateTime]::UtcNow) { continue }
                    if ($row['source'] -ceq 'desktop-performance' -and $row['message'] -ceq 'Desktop lifecycle ready.') {
                        $readyEvent = 'observed'
                    }
                    if ($row['source'] -ceq 'desktop-lifecycle' -and $row['level'] -ceq 'warning' -and
                        $row['message'] -ceq 'Could not record the initial desktop view.') { $writeError = 'observed' }
                } catch {}
            }
        }
    } catch {}
    return "lifecycle=$lifecycle lifecycle_ready_event=$readyEvent view_write_error=$writeError"
}

function Get-InstalledLogoutStartupRuntime([Diagnostics.Process] $Runtime, [DateTime] $StartedAt) {
    # Failure diagnostics only. A pinned Main window's caption can suggest a
    # startup stage, but does not attest the Setup document or its readiness.
    $unknown = 'startup_window=unavailable lifecycle_helper=unavailable'
    try {
        $Runtime.Refresh()
        $handle = $Runtime.SafeHandle
        if (-not $handle -or $handle.IsInvalid -or $handle.IsClosed -or $Runtime.HasExited -or
            $Runtime.MainModule.FileName -ine $electron -or $Runtime.StartTime.ToUniversalTime() -gt $StartedAt) {
            return $unknown
        }
    } catch { return $unknown }

    $window = 'unavailable'
    try {
        $hwnd = $Runtime.MainWindowHandle
        if ($hwnd -eq [IntPtr]::Zero) { $window = 'not-observed' }
        elseif ([RelaiInstalledLogoutWindowProbe]::Inspect($hwnd, [uint32]$Runtime.Id) -ceq 'setup-ready') {
            $caption = $Runtime.MainWindowTitle
            $Runtime.Refresh()
            if (-not $Runtime.HasExited -and $Runtime.MainWindowHandle -eq $hwnd) {
                $window = switch -CaseSensitive -Exact ($caption) {
                    'Starting Rel.AI MCP' { 'splash' }
                    'Rel.AI MCP - Setup' { 'setup-creating' }
                    'Rel.AI MCP Setup' { 'setup-candidate' }
                    default { 'other' }
                }
            }
        }
    } catch {}

    $helper = 'unavailable'
    try {
        # Observe the already-measured helper's exact child row, never raw
        # command lines or arguments. Absence is not a native acknowledgement.
        $children = @(Get-CimInstance Win32_Process -Filter "ParentProcessId = $($Runtime.Id) AND Name = 'relai-mcp.exe'" `
            -Property ProcessId, ParentProcessId, SessionId, CreationDate, ExecutablePath, CommandLine -OperationTimeoutSec 2)
        $imageArg = '"' + $backendPath + '"'
        $sampledAt = [DateTime]::UtcNow
        $observed = @($children | Where-Object {
            $_.ParentProcessId -eq $Runtime.Id -and $_.SessionId -eq $Runtime.SessionId -and
            $_.CreationDate -is [DateTime] -and $_.CreationDate.ToUniversalTime() -ge $StartedAt -and
            $_.CreationDate.ToUniversalTime() -le $sampledAt -and $_.ExecutablePath -ieq $backendPath -and
            $_.CommandLine -is [string] -and $_.CommandLine.StartsWith($imageArg, [StringComparison]::OrdinalIgnoreCase) -and
            $_.CommandLine.Substring($imageArg.Length) -ceq ' --desktop-window-session lifecycle-state'
        })
        if ($observed.Count -eq 0) { $helper = 'none' }
        elseif ($observed.Count -eq 1) { $helper = 'exact-row' }
    } catch {}

    try {
        $Runtime.Refresh()
        if ($Runtime.HasExited -or $Runtime.MainModule.FileName -ine $electron) { return $unknown }
    } catch { return $unknown }
    return "startup_window=$window lifecycle_helper=$helper"
}

# Admission for a second fixture only, never evidence that Logout passed.
function Test-InstalledLogoutReplacementCustody($RootProcess, $Main, $MainHandle, $LauncherPid, $MainPid, $Session) {
    try {
        $RootProcess.Refresh()
        $Main.Refresh()
        $launcherHandle = $RootProcess.SafeHandle
        return ($launcherHandle -and -not $launcherHandle.IsInvalid -and -not $launcherHandle.IsClosed -and
            $MainHandle -and -not $MainHandle.IsInvalid -and -not $MainHandle.IsClosed -and
            -not $RootProcess.HasExited -and -not $Main.HasExited -and
            $RootProcess.Id -eq $LauncherPid -and $Main.Id -eq $MainPid -and
            $RootProcess.SessionId -eq $Session -and $Main.SessionId -eq $Session -and
            $Main.StartTime -ge $RootProcess.StartTime -and
            $RootProcess.MainModule.FileName -ieq $launcher -and $Main.MainModule.FileName -ieq $electron)
    } catch { return $false }
}

function Assert-InstalledLogoutRoundtrip($Primary, $Runtime, $Service, $Before, [string] $LifecycleFile) {
    $config = Join-Path $state 'config.json'
    $sentinel = Join-Path $state 'keep-logout-proof.txt'
    $file = [IO.File]::Open($sentinel, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write, [IO.FileShare]::None)
    try { $file.WriteByte(42) } finally { $file.Dispose() }
    $configInput = Get-ExactFile $config
    $sentinelInput = Get-ExactFile $sentinel
    $session = $Primary.SessionId
    $serviceHandle = $Service.SafeHandle
    if (-not $serviceHandle -or $serviceHandle.IsInvalid -or $serviceHandle.IsClosed -or
        $Service.HasExited -or $Service.MainModule.FileName -ine $electron) {
        throw 'The installed Logout listener process was not retained.'
    }
    $launcherFilter = "Name = 'Rel.AI MCP.exe' AND SessionId = $session"
    $beforeLaunchers = @(Get-CimInstance Win32_Process -Filter $launcherFilter | Where-Object ExecutablePath -ieq $launcher)
    if ($beforeLaunchers.Count -ne 1 -or $beforeLaunchers[0].ProcessId -ne $Primary.Id) {
        throw 'The installed Logout launcher was not exclusive before the action.'
    }
    $next = $null
    $nextRuntime = $null
    $nextRuntimeHandle = $null
    $phase = 'uia'
    $replacementStep = 'launcher-query'
    $startupEvidence = ''
    $invokedAt = $null
    $failed = $false
    $cleanupFailed = $false
    $oldNormallyDrained = $false
    $replacementIdentityVerified = $false
    $replacementCustodyVerified = $false
    $replacementLauncherExited = $false
    $replacementMainExited = $false
    try {
        Initialize-InstalledLogoutWindowProbe
        Invoke-InstalledLogoutUi $Runtime $Service ([ref]$phase) ([ref]$invokedAt)
        $phase = 'old-drain'
        if (-not $Runtime.WaitForExit(95000) -or $Runtime.ExitCode -ne 0 -or
            -not $Primary.WaitForExit(5000) -or $Primary.ExitCode -ne 0 -or -not $Service.WaitForExit(5000)) {
            throw 'The old installed Logout processes did not drain cleanly.'
        }
        Assert-PortClosed 'old installed Logout owner drained'
        $oldNormallyDrained = $true
        $phase = 'replacement'
        $deadline = [Diagnostics.Stopwatch]::StartNew()
        $setupReady = $false
        $setupHwnd = [IntPtr]::Zero
        $setupStartedAt = $null
        do {
            $priorSetupHwnd = $setupHwnd
            $priorSetupStartedAt = $setupStartedAt
            $setupHwnd = [IntPtr]::Zero
            $setupStartedAt = $null
            $replacementIdentityVerified = $false
            $setupStep = $null
            $replacementStep = 'launcher-query'
            $rows = @(Get-CimInstance Win32_Process -Filter $launcherFilter | Where-Object ExecutablePath -ieq $launcher)
            $replacementStep = 'launcher-count'
            if ($rows.Count -gt 1) { throw 'Logout produced more than one installed launcher.' }
            $replacementMissing = 'launcher-missing'
            if ($rows.Count -eq 1) {
                $row = $rows[0]
                $replacementStep = 'launcher-pin'
                if (-not $next) { $next = Pin-InstalledLogoutLauncher $row $Primary $invokedAt }
                $replacementStep = 'launcher-continuity'
                if ($next.Id -ne $row.ProcessId -or $next.HasExited) { throw 'The replacement installed launcher changed.' }
                $replacementStep = 'electron-query'
                $children = @(Get-CimInstance Win32_Process -Filter "ParentProcessId = $($next.Id)" | Where-Object ExecutablePath -ieq $electron)
                $replacementStep = 'electron-count'
                if ($children.Count -gt 1) { throw 'Logout produced more than one replacement Electron host.' }
                $replacementMissing = 'electron-missing'
                if ($children.Count -eq 1) {
                    $replacementStep = 'foreground-command-read'
                    $commandLine = [string]$children[0].CommandLine
                    $expectedCommand = '"' + $electron + '"'
                    if ($commandLine -ine $expectedCommand) {
                        # Classify without reporting any image spelling, command line,
                        # argument, or untrusted message.
                        $replacementStep = if (-not $commandLine) { 'foreground-command-missing' }
                        elseif ($commandLine.StartsWith($expectedCommand, [StringComparison]::OrdinalIgnoreCase)) { 'foreground-command-suffix' }
                        elseif ($commandLine -cmatch '\A"[^"]+"\z') { 'foreground-command-spelling' }
                        else { 'foreground-command-shape' }
                        throw 'The replacement Electron host was not started with the foreground role.'
                    }
                    $replacementStep = 'electron-pin'
                    if (-not $nextRuntime) {
                        $nextRuntime = [Diagnostics.Process]::GetProcessById($children[0].ProcessId)
                        $nextRuntimeHandle = $nextRuntime.SafeHandle
                        if (-not $nextRuntimeHandle -or $nextRuntimeHandle.IsInvalid -or $nextRuntimeHandle.IsClosed) {
                            throw 'The replacement Electron process handle could not be retained.'
                        }
                    }
                    $replacementStep = 'electron-continuity'
                    $nextRuntime.Refresh()
                    if ($nextRuntime.Id -ne $children[0].ProcessId -or $nextRuntime.HasExited -or
                        $nextRuntime.SessionId -ne $session -or $nextRuntime.StartTime -lt $next.StartTime -or
                        $nextRuntime.MainModule.FileName -ine $electron) {
                        throw 'The exact replacement Electron host changed.'
                    }
                    $replacementIdentityVerified = $true
                    $replacementStep = 'setup-window-read'
                    $setup = Get-InstalledLogoutSetupState $nextRuntime $invokedAt
                    $setupStep = $setup.Step
                    if ($setupStep -ceq 'setup-ready') {
                        $setupHwnd = $setup.Hwnd
                        $setupStartedAt = $setup.StartedAt
                        $setupStep = 'setup-unstable'
                        # Require the same live setup in two consecutive polls.
                        if ($priorSetupHwnd -eq $setupHwnd -and $priorSetupStartedAt -eq $setupStartedAt -and
                            $deadline.Elapsed.TotalSeconds -lt 40) {
                            $setupReady = $true
                            break
                        }
                    }
                }
            }
            Start-Sleep -Milliseconds 150
        } while ($deadline.Elapsed.TotalSeconds -lt 40)
        $replacementStep = 'setup-window-read'
        $replacementFailure = if (-not $nextRuntime) { $replacementMissing }
        elseif ($nextRuntime.HasExited) { 'setup-process-exited' }
        elseif (-not $setupReady) { if ($setupStep) { $setupStep } else { $replacementMissing } }
        if ($replacementFailure) {
            $replacementStep = $replacementFailure
            if ($replacementFailure -ceq 'setup-route-not-recorded') {
                try { $startupEvidence = ' ' + (Get-InstalledLogoutStartupEvidence $Before $LifecycleFile $setup.StartedAt) }
                catch { $startupEvidence = ' lifecycle=not-confirmed lifecycle_ready_event=unavailable view_write_error=unavailable' }
                try { $startupEvidence += ' ' + (Get-InstalledLogoutStartupRuntime $nextRuntime $setup.StartedAt) }
                catch { $startupEvidence += ' startup_window=unavailable lifecycle_helper=unavailable' }
            }
            throw 'The installed Logout replacement did not open the foreground setup window.'
        }
        $phase = 'preservation'
        Assert-PortClosed 'new installed Logout setup has no listener'
        $saved = Get-Content -LiteralPath $LifecycleFile -Raw | ConvertFrom-Json
        if ($saved.running -ne $true -or -not $saved.launchId -or $saved.launchId -ceq $Before.launchId -or
            $saved.launchCount -ne ($Before.launchCount + 1) -or -not $saved.lastCleanExitAt -or
            $saved.lastCleanExitAt -ceq $Before.lastCleanExitAt) {
            throw 'Logout did not persist a new launch after the old clean shutdown.'
        }
        foreach ($name in @('.env', 'connection.json', '.env.bak', 'connection.json.bak')) {
            if (Test-Path -LiteralPath (Join-Path $state $name)) { throw 'The installed Logout left synthetic connection state behind.' }
        }
        Assert-SameFile $config $configInput
        Assert-SameFile $sentinel $sentinelInput
        $setup = Get-InstalledLogoutSetupState $nextRuntime $invokedAt
        if ($setup.Step -cne 'setup-ready' -or $setup.Hwnd -ne $setupHwnd -or $setup.StartedAt -ne $setupStartedAt) {
            throw 'The installed Logout setup window changed during the preservation check.'
        }
    } catch { $failed = $true }
    finally {
        if ($failed -and $oldNormallyDrained -and $phase -ceq 'replacement' -and
            $replacementStep -ceq 'setup-route-not-recorded' -and $replacementIdentityVerified) {
            # Only the known late, base-marker-verified failure can authorize
            # another leg. Recheck both held identities before disposing them.
            $replacementCustodyVerified = Test-InstalledLogoutReplacementCustody `
                $next $nextRuntime $nextRuntimeHandle $row.ProcessId $children[0].ProcessId $session
        }
        if ($failed -and $invokedAt -and -not $next) {
            # Invoke may report provider loss even after committing the UI
            # action. Retire the same held old fixture first, then look only
            # for this action's exact expected successor. Never kill a row.
            try {
                foreach ($old in @($Primary, $Runtime)) {
                    if (-not $old.HasExited) { $old.Kill($true) }
                    if (-not $old.WaitForExit(5000)) { throw 'The old Logout fixture did not exit during disposal.' }
                }
                $cleanupDeadline = [Diagnostics.Stopwatch]::StartNew()
                do {
                    $rows = @(Get-CimInstance Win32_Process -Filter $launcherFilter | Where-Object ExecutablePath -ieq $launcher)
                    if ($rows.Count -gt 1) { throw 'The Logout cleanup candidate was ambiguous.' }
                    if ($rows.Count -eq 1) {
                        $next = Pin-InstalledLogoutLauncher $rows[0] $Primary $invokedAt
                        break
                    }
                    Start-Sleep -Milliseconds 150
                } while ($cleanupDeadline.Elapsed.TotalSeconds -lt 5)
            } catch { $cleanupFailed = $true }
        }
        # Setup has no normal app-quit button. Dispose only the held, exact
        # replacement launcher tree; the old owner had to exit normally.
        if ($next) {
            try {
                if (-not $next.HasExited) { $next.Kill($true) }
                $replacementLauncherExited = $next.WaitForExit(5000)
                if (-not $replacementLauncherExited) { $cleanupFailed = $true }
            } catch { $cleanupFailed = $true } finally { $next.Dispose() }
        }
        if ($nextRuntime) {
            try {
                if ($nextRuntimeHandle -and -not $nextRuntimeHandle.IsInvalid -and -not $nextRuntimeHandle.IsClosed) {
                    $replacementMainExited = $nextRuntime.WaitForExit(5000)
                }
                if (-not $replacementMainExited) { $cleanupFailed = $true }
            } catch { $cleanupFailed = $true } finally { $nextRuntime.Dispose() }
        }
    }
    if ($failed -or $cleanupFailed) {
        $cleanup = if ($cleanupFailed) { 'failed' } elseif ($next) { 'verified' } else { 'not-acquired' }
        $detail = if ($phase -ceq 'replacement') {
            $allowed = @(
                'launcher-query', 'launcher-count', 'launcher-pin', 'launcher-continuity', 'launcher-missing',
                'electron-query', 'electron-count', 'electron-pin', 'electron-continuity', 'electron-missing',
                'foreground-command-read', 'foreground-command-missing', 'foreground-command-suffix',
                'foreground-command-spelling', 'foreground-command-shape',
                'setup-window-read', 'setup-process-exited', 'setup-unstable',
                'setup-controller-marker-missing', 'setup-controller-marker-invalid', 'setup-controller-marker-identity',
                'setup-controller-marker-other-generation', 'setup-controller-marker-chronology', 'setup-route-not-recorded',
                'setup-route-invalid', 'setup-route-configured', 'setup-route-update', 'setup-route-normal-loading',
                'setup-route-normal-load-failed', 'setup-route-normal-response-invalid', 'setup-route-normal-dom-unverified',
                'setup-route-normal-window-unavailable',
                'setup-window-stale', 'setup-window-owner', 'setup-window-not-top-level', 'setup-window-not-visible',
                'setup-live-root-mismatch', 'setup-live-document-count', 'setup-live-document-unavailable',
                'setup-live-document-route', 'setup-live-heading-missing', 'setup-live-action-missing', 'setup-live-provider-unavailable'
            )
            if ($allowed -cnotcontains $replacementStep) { $replacementStep = 'unknown' }
            " step=$replacementStep$startupEvidence"
        } else { '' }
        $failure = [InvalidOperationException]::new("The installed keep-data Logout proof failed (phase=$phase$detail cleanup=$cleanup).")
        if ($failed -and $phase -ceq 'replacement' -and $replacementStep -ceq 'setup-route-not-recorded' -and
            $oldNormallyDrained -and $replacementCustodyVerified -and $replacementLauncherExited -and
            $replacementMainExited -and $cleanup -ceq 'verified') {
            $failure.Data['RelaiOwnedNsisLogoutRetired'] = $true
        }
        throw $failure
    }
    Write-Host "RELAI_WINDOWS_INSTALLED_LOGOUT=keep-data installer=$ArtifactSha old-owner-drained foreground-setup data-preserved"
}

function Get-StockClipboardReply([int] $Id, [string] $Action, [string] $Value = '', [ref] $WriteStep) {
    $arguments = @{ workspace = 'installed-bootstrap-fixture'; action = $Action }
    if ($Action -ceq 'clipboard_write') { $arguments.text = $Value }
    $protocol = (Get-Content -LiteralPath (Join-Path $PSScriptRoot '..\release-manifest.json') -Raw |
        ConvertFrom-Json).protocolVersion
    $headers = @{ Authorization = "Bearer $token"; Accept = 'application/json, text/event-stream';
        'MCP-Protocol-Version' = $protocol; 'MCP-Method' = 'tools/call'; 'MCP-Name' = 'relai_desktop' }
    $payload = @{ jsonrpc = '2.0'; id = $Id; method = 'tools/call'; params = @{
        name = 'relai_desktop'; arguments = $arguments; _meta = @{
            'io.modelcontextprotocol/protocolVersion' = $protocol
            'io.modelcontextprotocol/clientInfo' = @{ name = 'windows-installed-clipboard-fixture'; version = '1.0.0' }
            'io.modelcontextprotocol/clientCapabilities' = @{}
        }
    } } | ConvertTo-Json -Compress -Depth 8
    $http = @{ Uri = $mcp; Method = 'Post'; NoProxy = $true; SkipHttpErrorCheck = $true; TimeoutSec = 12
        ContentType = 'application/json; charset=utf-8'; Headers = $headers; Body = [Text.Encoding]::UTF8.GetBytes($payload) }
    if ($null -ne $WriteStep) { $WriteStep.Value = 'http' }
    $response = Invoke-WebRequest @http
    if ($null -ne $WriteStep) { $WriteStep.Value = 'http-response' }
    if ($response.StatusCode -ne 200 -or [Text.Encoding]::UTF8.GetByteCount($response.Content) -gt 16384) {
        throw 'Installed Clipboard HTTP response refused.'
    }
    if ($null -ne $WriteStep) { $WriteStep.Value = 'rpc' }
    $lines = @($response.Content -split '\r?\n' | Where-Object { $_.StartsWith('data:', [StringComparison]::Ordinal) })
    if ($lines.Count -gt 1) { throw 'Installed Clipboard RPC returned extra frames.' }
    $body = if ($lines.Count -eq 1) { $lines[0].Substring(5) } else { $response.Content }
    $reply = ConvertFrom-Json -InputObject $body -AsHashtable
    if ($reply -isnot [Collections.IDictionary] -or $reply['jsonrpc'] -cne '2.0' -or
        ($reply['id'] -isnot [int] -and $reply['id'] -isnot [long]) -or $reply['id'] -ne $Id -or
        $reply.Contains('error') -or $reply['result'] -isnot [Collections.IDictionary] -or
        $reply['result']['structuredContent'] -isnot [Collections.IDictionary]) {
        throw 'Installed Clipboard RPC shape mismatch.'
    }
    return $reply['result']
}

function Get-StockClipboardWriteFailureStep($Reply) {
    # A failed public result can select a constant, never supply diagnostic text.
    $body = $Reply['structuredContent']
    if (($Reply['isError'] -isnot [bool] -or -not $Reply['isError']) -and
        ($body['ok'] -isnot [bool] -or $body['ok'])) { return 'reply-shape' }
    $code = $body['errorCode']
    if ($code -is [string]) {
        foreach ($known in @(
            'AUTHORIZATION_DENIED', 'COMPUTER_CONTROL_DISABLED', 'INVALID_TOOL_ARGUMENTS',
            'NATIVE_DESKTOP_TURN_UNAVAILABLE', 'NATIVE_DESKTOP_TURN_EXPIRED',
            'CLIPBOARD_UNAVAILABLE', 'CLIPBOARD_WRITE_OUTCOME_UNKNOWN'
        )) {
            if ([string]::Equals($code, $known, [StringComparison]::Ordinal)) { return "tool code=$known" }
        }
    }
    return 'tool code=UNKNOWN'
}

function Get-StockClipboardLauncherRefusal([string] $Line) {
    $prefix = 'REL_AI_ACCEPTANCE_CLIPBOARD_REFUSAL='
    foreach ($stage in @(
        'claim-startup', 'claim-pipe-connect', 'claim-pipe-peer',
        'claim-pipe-probe-early-bytes', 'claim-pipe-probe-accept-write',
        'claim-pipe-probe-read', 'claim-pipe-probe-shape', 'claim-pipe-probe-extra-bytes',
        'claim-pipe-probe-echo-write', 'claim-pipe-probe-main', 'claim-pipe-probe-deadline',
        'claim-pipe-probe-package', 'claim-pipe-probe-peer',
        'claim-frame', 'claim-profile-selection', 'claim-profile-mismatch',
        'claim-decode-encoding', 'claim-decode-prefix', 'claim-decode-syntax', 'claim-decode-schema',
        'claim-decode-protocol', 'claim-decode-digest',
        'claim-ack', 'turn-package', 'turn-frame',
        'worker-launch', 'worker-custody', 'worker-resume', 'worker-first-frame', 'owner-recheck',
        'owner-started', 'worker-precheck', 'worker-effect', 'worker-drain', 'main-delivery'
    )) {
        if ([string]::Equals($Line, ($prefix + $stage), [StringComparison]::Ordinal)) { return $stage }
    }
    foreach ($peek in @('after-peer', 'before-accept', 'before-echo')) {
        foreach ($failure in @('broken-pipe', 'not-connected', 'no-data', 'access-denied',
            'invalid-handle', 'io-pending', 'other')) {
            $stage = "claim-pipe-probe-pipe-state pipe_peek=$peek pipe_error=$failure"
            if ([string]::Equals($Line, ($prefix + $stage), [StringComparison]::Ordinal)) { return $stage }
        }
    }
    return 'not-observed'
}

function Get-StockClipboardConnectTiming([string] $Line) {
    $pattern = '\AREL_AI_ACCEPTANCE_CLIPBOARD_REFUSAL=claim-pipe-probe-pipe-state pipe_peek=after-peer pipe_error=broken-pipe pre_gate_ms=(0|[1-9][0-9]{0,4}) post_gate_ms=(0|[1-9][0-9]{0,4}) since_ready_ms=(0|[1-9][0-9]{0,4}) post_checks=([1-3])\z'
    $sample = [regex]::Match($Line, $pattern)
    if (-not $sample.Success) { return $null }
    $before = [int]$sample.Groups[1].Value
    $after = [int]$sample.Groups[2].Value
    $elapsed = [int]$sample.Groups[3].Value
    $checks = [int]$sample.Groups[4].Value
    if ($before -gt 30000 -or $elapsed -gt 30000 -or $after -gt $elapsed) { return $null }
    return " pre_gate_ms=$before post_gate_ms=$after since_ready_ms=$elapsed post_checks=$checks"
}

function Select-StockClipboardMainRefusal([string] $Tail, [DateTimeOffset] $Since, [DateTimeOffset] $Until) {
    # Match the exact six-field JSON.stringify row written by the fixed Main event.
    # Do not deserialize foreign rows; a parser could silently accept duplicate keys.
    $pattern = [regex]::new(
        '\A\{"ts":"(?<ts>[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}\.[0-9]{3}Z)",' +
        '"level":"warning","source":"desktop-clipboard","code":"installed_clipboard_pre_accept_refusal",' +
        '"message":"Installed Clipboard carrier refused before acceptance\.","details":\{"stage":"(?<stage>connect|accept)",' +
        '"reason":"(?<reason>not-pending|not-live|timeout|stream-closed|bad-frame|inlet-end|inlet-close|' +
        'inlet-error|reply-finish|reply-close|reply-error)"\}\}\z',
        [Text.RegularExpressions.RegexOptions]::CultureInvariant)
    $selected = 'main_phase=not-observed'
    foreach ($line in $Tail.Split([char]10)) {
        $match = $pattern.Match($line)
        if (-not $match.Success) { continue }
        $when = [DateTimeOffset]::MinValue
        if (-not [DateTimeOffset]::TryParseExact($match.Groups['ts'].Value, "yyyy-MM-dd'T'HH:mm:ss.fff'Z'",
                [Globalization.CultureInfo]::InvariantCulture, [Globalization.DateTimeStyles]::AssumeUniversal,
                [ref] $when) -or $when -lt $Since -or $when -gt $Until) { continue }
        $stage = $match.Groups['stage'].Value
        $reason = $match.Groups['reason'].Value
        # Only the frame parser can reject the bytes; only connect can be not pending.
        if (($stage -ceq 'connect' -and $reason -ceq 'bad-frame') -or
            ($stage -ceq 'accept' -and $reason -ceq 'not-pending')) { continue }
        if ($selected -cne 'main_phase=not-observed') { return 'main_phase=not-observed' }
        $selected = "main_phase=$stage main_reason=$reason"
    }
    return $selected
}

function Get-StockClipboardMainRefusal([Diagnostics.Process] $Runtime) {
    try {
        if ($Runtime.HasExited -or $Runtime.MainModule.FileName -ine $electron) { return 'main_phase=not-observed' }
        $since = [DateTimeOffset]::new($Runtime.StartTime.ToUniversalTime())
        foreach ($path in @($profile, (Join-Path $profile 'diagnostics'))) {
            $item = Get-Item -LiteralPath $path -Force
            if (-not $item.PSIsContainer -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
                return 'main_phase=not-observed'
            }
        }
        # Existing disposable startup evidence reader: bounded, complete lines,
        # already constrained to the exact live installed Main's fixture profile.
        $tail = Read-InstalledLogoutStartupFile (Join-Path $profile 'diagnostics\service.log') 16384 -Tail
        if ($tail) { return Select-StockClipboardMainRefusal $tail $since ([DateTimeOffset]::UtcNow) }
    } catch { }
    return 'main_phase=not-observed'
}

function Assert-StockClipboardValue($Reply, [string] $Action, [string] $Expected) {
    $body = $Reply['structuredContent']
    if (($Reply.Contains('isError') -and ($Reply['isError'] -isnot [bool] -or $Reply['isError'])) -or
        $body['ok'] -isnot [bool] -or -not $body['ok'] -or
        $body['workspace'] -cne 'installed-bootstrap-fixture' -or
        $body['action'] -cne $Action -or $body['platform'] -cne 'win32' -or
        ($body['textLength'] -isnot [int] -and $body['textLength'] -isnot [long]) -or
        $body['textLength'] -ne $Expected.Length) { throw 'Installed Clipboard result shape mismatch.' }
    if ($Action -ceq 'clipboard_read') {
        if ($body['text'] -isnot [string] -or
            -not [string]::Equals($body['text'], $Expected, [StringComparison]::Ordinal)) {
            throw 'Installed Clipboard Unicode value mismatch.'
        }
    } elseif ($body.Contains('text')) { throw 'Installed Clipboard Write exposed its payload.' }
}

function Assert-StockClipboardUnavailable($Reply) {
    $body = $Reply['structuredContent']
    if ($Reply['isError'] -isnot [bool] -or -not $Reply['isError'] -or
        $body['ok'] -isnot [bool] -or $body['ok'] -or
        $body['errorCode'] -cne 'NATIVE_DESKTOP_TURN_UNAVAILABLE' -or
        $body.Contains('text') -or $body.Contains('textLength')) {
        throw 'The withheld Clipboard owner did not return its exact pre-effect refusal.'
    }
}

function Assert-StockClipboardJsonKeys($Object, [string[]] $Keys) {
    if ($Object.ValueKind -ne [Text.Json.JsonValueKind]::Object) { throw 'Invalid launcher receipt object.' }
    $actual = @($Object.EnumerateObject() | ForEach-Object { $_.Name })
    if ($actual.Count -ne $Keys.Count) { throw 'Invalid launcher receipt size.' }
    foreach ($key in $Keys) {
        if (@($actual | Where-Object { $_ -ceq $key }).Count -ne 1) { throw 'Invalid launcher receipt field.' }
    }
}

function Assert-StockClipboardDispatch([string] $Line, [string] $Action, $Correlations, [int[]] $ExcludedPids) {
    $prefix = 'REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH='
    if (-not $Line.StartsWith($prefix, [StringComparison]::Ordinal)) { throw 'Missing private launcher dispatch.' }
    $json = [Text.Json.JsonDocument]::Parse($Line.Substring($prefix.Length))
    try {
        $frame = $json.RootElement
        Assert-StockClipboardJsonKeys $frame @('productionDispatch', 'childPid')
        $pidSeen = [uint32]0
        if (-not $frame.GetProperty('childPid').TryGetUInt32([ref]$pidSeen) -or $pidSeen -eq 0 -or $ExcludedPids -contains $pidSeen) {
            throw 'Invalid launcher worker identity.'
        }
        $dispatch = $frame.GetProperty('productionDispatch')
        $fixed = @{
            entrypoint = 'installed-production-default'; method = 'tools/call'; transport = 'streamable-http';
            routedBinding = "relai_desktop:$Action"; handler = 'rust'; implementationCrate = 'relai-mcp'
        }
        Assert-StockClipboardJsonKeys $dispatch (@($fixed.Keys) + @('usedLegacyFallback', 'correlation'))
        foreach ($key in $fixed.Keys) {
            if ($dispatch.GetProperty($key).GetString() -cne $fixed[$key]) { throw 'Wrong launcher dispatch binding.' }
        }
        $correlation = $dispatch.GetProperty('correlation').GetString()
        if ($dispatch.GetProperty('usedLegacyFallback').ValueKind -ne [Text.Json.JsonValueKind]::False -or
            $correlation -cnotmatch '\A[a-f0-9]{8}-[a-f0-9]{4}-4[a-f0-9]{3}-[89ab][a-f0-9]{3}-[a-f0-9]{12}\z' -or
            -not $Correlations.Add($correlation)) { throw 'Invalid or reused launcher dispatch correlation.' }
    } finally { $json.Dispose() }
}

function Assert-StockClipboardService([Diagnostics.Process] $ServiceProcess) {
    $bound = @(Get-NetTCPConnection -LocalAddress '127.0.0.1' -LocalPort $port -State Listen -ErrorAction Stop)
    if ($ServiceProcess.HasExited -or $bound.Count -ne 1 -or $bound[0].OwningProcess -ne $ServiceProcess.Id) {
        throw 'The original installed Clipboard service no longer owns its listener.'
    }
    Assert-McpStatus $token 405
    Assert-McpStatus '' 401
    $null = Assert-OwnedPublicToolCatalog
    if ($ServiceProcess.HasExited) { throw 'The original installed Clipboard service exited during discovery.' }
}

function Assert-StockClipboardBackendIdentity([IO.FileStream] $Held, [string] $Candidate) {
    Assert-SameFile $Candidate $backendInput
    $reopened = [IO.File]::Open($Candidate, [IO.FileMode]::Open, [IO.FileAccess]::Read, [IO.FileShare]::Read)
    try {
        if (-not [RelaiStockInstalledClipboard]::SameFile($Held, $reopened)) {
            throw 'The disposable Clipboard worker file identity changed.'
        }
    } finally { $reopened.Dispose() }
}

function Assert-StockClipboardOwnerWithheld([Diagnostics.Process] $ServiceProcess, [string] $Expected) {
    # The positive receipts already joined the measured worker's ACK and physical
    # retirement. Rename its same verified PE out of the fixed at-rest slot.
    $backup = Join-Path (Split-Path -Parent $backendPath) ".relai-clipboard-held-$RunId.exe"
    if (Test-Path -LiteralPath $backup) { throw 'Unexpected Clipboard worker backup.' }
    Assert-SameFile $backendPath $backendInput
    $share = [IO.FileShare]::Read -bor [IO.FileShare]::Delete
    $held = [IO.File]::Open($backendPath, [IO.FileMode]::Open, [IO.FileAccess]::Read, $share)
    $moved = $false
    try {
        Assert-StockClipboardBackendIdentity $held $backendPath
        [IO.File]::Move($backendPath, $backup)
        $moved = $true
        Assert-StockClipboardBackendIdentity $held $backup
        if (Test-Path -LiteralPath $backendPath) { throw 'The Clipboard worker slot was not withheld.' }
        Assert-StockClipboardService $ServiceProcess
        Assert-StockClipboardUnavailable (Get-StockClipboardReply 4703 'clipboard_read')
        if (-not [RelaiStockInstalledClipboard]::ContainsOwnedValue($Expected)) {
            throw 'The withheld Clipboard owner did not preserve the owned value.'
        }
        Assert-StockClipboardService $ServiceProcess
    } finally {
        try {
            if ($moved) {
                Assert-StockClipboardBackendIdentity $held $backup
                # Move is deliberately no-overwrite. Never remove a new file if
                # an unrelated operation repopulated the fixed slot.
                [IO.File]::Move($backup, $backendPath)
                Assert-StockClipboardBackendIdentity $held $backendPath
            }
        } finally { $held.Dispose() }
    }
}

function Assert-StockInstalledClipboard([Diagnostics.Process] $Launcher, [Diagnostics.Process] $Runtime, [Diagnostics.Process] $ServiceProcess, [switch] $Withhold) {
    $stage = 'guard'
    $failed = $false
    $seedAttempted = $false
    $seeded = $false
    $cleanup = 'not-seeded'
    $nonce = [Guid]::NewGuid().ToString('N')
    $seed = "relai-stock-clipboard-$nonce-seed"
    # BMP and non-BMP, plus a decomposed scalar sequence. Compare ordinal text
    # and UTF-16 public length, not normalized or replacement-character text.
    $expected = "relai-stock-clipboard-$nonce-value-" + [char]0x03C0 + [char]0x4E2D +
        'e' + [char]0x0301 + [char]::ConvertFromUtf32(0x1F642)
    try {
        if ($env:RUNNER_OS -cne 'Windows' -or $env:GITHUB_REPOSITORY -cne 'Kyne0328/rel-ai-chatgpt-web-harness') {
            throw 'Clipboard fixture must run on the exact disposable Windows installer job.'
        }
        # Hold the exact listener process across the positive and withheld turns.
        $serviceHandle = $ServiceProcess.SafeHandle
        if ($serviceHandle.IsInvalid -or $serviceHandle.IsClosed -or $ServiceProcess.HasExited) {
            throw 'The measured installed Clipboard service handle was not retained.'
        }
        Add-Type -Path (Join-Path $PSScriptRoot '..\test\fixtures\stock-installed-windows-clipboard.cs')
        $pipe = $Launcher.StandardError.BaseStream
        $correlations = [Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
        $excluded = @($Launcher.Id, $Runtime.Id, $ServiceProcess.Id)
        $stage = 'launcher'
        if ([RelaiStockInstalledClipboard]::ReadLauncherLine($pipe, 5000) -cne 'RELAI_WINDOWS_INSTALLED_BOOTSTRAP=electron-image-pinned') {
            throw 'Unexpected stock launcher witness.'
        }
        $stage = 'seed'
        $seedAttempted = $true
        # Like Portable, the negative establishes the current owner with one
        # genuine Read before withholding it, without another MCP Write.
        $seedValue = if ($Withhold) { $expected } else { $seed }
        [RelaiStockInstalledClipboard]::Seed($seedValue)
        $seeded = $true
        if (-not [RelaiStockInstalledClipboard]::ContainsOwnedValue($seedValue)) {
            throw 'The disposable Clipboard did not retain the seed.'
        }
        if (-not $Withhold) {
            # One write only. An ambiguous effect never authorizes a retry.
            $stage = 'write'
            $writeStep = 'request'
            $writeReply = Get-StockClipboardReply 4701 'clipboard_write' $expected ([ref]$writeStep)
            $writeStep = 'reply'
            Assert-StockClipboardValue $writeReply 'clipboard_write' $expected
            $writeStep = 'receipt-read'
            $writeLine = [RelaiStockInstalledClipboard]::ReadLauncherLine($pipe, 5000)
            $writeStep = 'receipt-verify'
            Assert-StockClipboardDispatch $writeLine 'clipboard_write' $correlations $excluded
            $writeStep = 'os-value'
            if (-not [RelaiStockInstalledClipboard]::ContainsOwnedValue($expected)) {
                throw 'The installed write did not commit the owned Unicode value.'
            }
        }
        $stage = 'read'
        Assert-StockClipboardValue (Get-StockClipboardReply 4702 'clipboard_read') 'clipboard_read' $expected
        Assert-StockClipboardDispatch ([RelaiStockInstalledClipboard]::ReadLauncherLine($pipe, 5000)) 'clipboard_read' $correlations $excluded
        if ($Withhold) {
            $stage = 'withheld'
            Assert-StockClipboardOwnerWithheld $ServiceProcess $expected
        }
    } catch {
        $failed = $true
    } finally {
        if ($seedAttempted) {
            if ($seeded) { $cleanup = 'failed' }
            try {
                # A seed call that throws after publishing must still retire
                # only our exact value. Nonfixture data is never cleared.
                if ([RelaiStockInstalledClipboard]::ClearOwnedValue($seed, $expected)) { $cleanup = 'verified' }
            } catch { }
        }
    }
    if ($failed -or $cleanup -cne 'verified') {
        $detail = ''
        if ($stage -ceq 'write') {
            if ($writeStep -ceq 'reply') { $writeStep = Get-StockClipboardWriteFailureStep $writeReply }
            $detail = " step=$writeStep"
            if ($writeStep -ceq 'tool code=NATIVE_DESKTOP_TURN_UNAVAILABLE') {
                # The first failure only; never retry an ambiguous or refused write.
                $launcherPhase = 'not-observed'
                $connectTiming = $null
                try {
                    # Match the existing 30-second Rust claim deadline, plus
                    # a bounded margin for the launcher diagnostic to arrive.
                    $line = [RelaiStockInstalledClipboard]::ReadLauncherLine($pipe, 32000)
                    $launcherPhase = Get-StockClipboardLauncherRefusal $line
                    $connectTiming = Get-StockClipboardConnectTiming $line
                    if ($connectTiming) {
                        $launcherPhase = 'claim-pipe-probe-pipe-state pipe_peek=after-peer pipe_error=broken-pipe'
                    }
                } catch { }
                $detail += " launcher_phase=$launcherPhase$connectTiming"
                if ($launcherPhase -ceq 'claim-pipe-probe-pipe-state pipe_peek=after-peer pipe_error=broken-pipe') {
                    $detail += " $(Get-StockClipboardMainRefusal $Runtime)"
                }
            }
        }
        throw "Installed stock Clipboard proof failed (phase=$stage$detail cleanup=$cleanup)."
    }
}

function Assert-StockClipboardWithheldClose($Prior, $Before, $After) {
    # The missing worker revokes the carrier before a terminal receipt. That
    # generation must drain without publishing a clean marker. The clean
    # acknowledgement belongs to the prior, separately verified turn.
    if ($Prior.running -isnot [bool] -or $Prior.running -or -not $Prior.launchId -or -not $Prior.lastCleanExitAt -or
        $Before.running -isnot [bool] -or -not $Before.running -or -not $Before.launchId -or
        $Before.launchId -ceq $Prior.launchId -or $Before.launchCount -ne ($Prior.launchCount + 1) -or
        $Before.lastCleanExitAt -cne $Prior.lastCleanExitAt -or
        $After.running -isnot [bool] -or -not $After.running -or $After.launchId -cne $Before.launchId -or
        $After.launchCount -ne $Before.launchCount -or $After.lastCleanExitAt -cne $Before.lastCleanExitAt) {
        throw 'Installed clipboard-withheld lifecycle did not retain the unconfirmed retirement marker.'
    }
}

function Invoke-InstalledTurn([string] $Entry, [string] $Role = '', [switch] $IsBackground, [switch] $KeepDataLogout,
    [switch] $ClipboardProof, [switch] $WithholdClipboard) {
    if ($WithholdClipboard -and -not $ClipboardProof) { throw 'Clipboard withholding requires the installed Clipboard proof.' }
    if ($ClipboardProof -and ($Entry -ine $launcher -or $Role -or $IsBackground -or $KeepDataLogout)) {
        throw 'Clipboard proof requires the ordinary installed launcher with no role arguments.'
    }
    if ($KeepDataLogout -and ($Entry -ine $launcher -or $Role -or $IsBackground)) {
        throw 'Keep-data Logout must start with the ordinary installed foreground launcher.'
    }
    $turn = if ($WithholdClipboard) { 'clipboard-withheld' } elseif ($ClipboardProof) { 'clipboard-foreground' } elseif ($KeepDataLogout) { 'keep-data-logout' } elseif ($IsBackground) { 'background-reopen' } elseif ($Role -ceq '--updated') { 'updated' } else { 'foreground-shortcut' }
    Assert-PortClosed "$turn before launch"
    $lifecycleFile = Join-Path $profile 'desktop-lifecycle.json'
    $prior = if ($WithholdClipboard) { Get-Content -LiteralPath $lifecycleFile -Raw | ConvertFrom-Json } else { $null }
    $updateSeeded = if ($turn -ceq 'updated') { New-UpdateTimingFixture } else { $null }
    $start = [Diagnostics.ProcessStartInfo]::new($Entry, $Role)
    $start.WorkingDirectory = $TestRoot
    $start.UseShellExecute = $Entry.EndsWith('.lnk', [StringComparison]::OrdinalIgnoreCase)
    if ($ClipboardProof) {
        # Observer only: the exact launcher still receives no role or selector.
        # Electron's fd2 is NUL, not this launcher-owned stream.
        $start.RedirectStandardError = $true
        $start.Environment['REL_AI_ACCEPTANCE_PRODUCTION_DISPATCH'] = '1'
    }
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
            Assert-McpStatus $token 405
            Assert-McpStatus '' 401
            # Wrong, same-length local token: do not let a length rejection
            # alone satisfy the exact credential comparison.
            $last = if ($token.EndsWith('0', [StringComparison]::Ordinal)) { '1' } else { '0' }
            Assert-McpStatus ($token.Substring(0, $token.Length - 1) + $last) 401
            Assert-McpStatus $fixtureCredentials[0] 405
            $expectedPeerB = if ($turn -ceq 'foreground-shortcut' -or $ClipboardProof) { 405 } else { 401 }
            Assert-McpStatus $fixtureCredentials[1] $expectedPeerB
            Assert-McpStatus $fixtureCredentials[2] 401
            if ($turn -ceq 'foreground-shortcut') {
                $catalogReceipt = Assert-OwnedPublicToolCatalog
                Write-Host $catalogReceipt
                Write-Host (Assert-OwnedRuntimeBuildIdentity)
                Write-Host (Assert-OwnedComputerWindows)
            }
            if ($ClipboardProof) { Assert-StockInstalledClipboard $primary $runtime $serviceProcess -Withhold:$WithholdClipboard }
            $verifiedListener = @(Get-NetTCPConnection -LocalAddress '127.0.0.1' -LocalPort $port -State Listen -ErrorAction Stop)
            if ($runtime.HasExited -or $serviceProcess.HasExited -or $verifiedListener.Count -ne 1 -or
                $verifiedListener[0].OwningProcess -ne $serviceProcess.Id) {
                throw 'The installed utility process no longer owns its verified MCP listener.'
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
            if ($null -ne $updateSeeded) { Assert-OwnedUpdateTiming $runtime $updateSeeded }
            $before = Get-Content -LiteralPath $lifecycleFile -Raw | ConvertFrom-Json
            if ($before.running -ne $true -or $before.keepRunningOnClose -ne $false -or -not $before.launchId) {
                throw "Installed $turn lifecycle did not commit the normal-close fixture setting."
            }
            if ($KeepDataLogout) {
                Assert-InstalledLogoutRoundtrip $primary $runtime $serviceProcess $before $lifecycleFile
                return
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
            if ($ClipboardProof -and $null -ne [RelaiStockInstalledClipboard]::ReadLauncherLine($primary.StandardError.BaseStream, 2500)) {
                throw 'Unexpected extra private launcher output after the expected Clipboard dispatches.'
            }
            $saved = Get-Content -LiteralPath $lifecycleFile -Raw | ConvertFrom-Json
            if ($WithholdClipboard) {
                Assert-StockClipboardWithheldClose $prior $before $saved
            } elseif ($saved.running -ne $false -or $saved.launchId -cne $before.launchId -or
                -not $saved.lastCleanExitAt -or $saved.lastCleanExitAt -ceq $before.lastCleanExitAt) {
                throw "Installed $turn lifecycle did not acknowledge this clean shutdown."
            }
            if ($ClipboardProof) {
                Assert-SameFile $Artifact $artifactInput
                Assert-SameFile $backendPath $backendInput
                Assert-SameFile (Join-Path $Unpacked $desktopBackendRelative) $backendInput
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

# Negative startup against the actual installed app, not a direct verifier
# or helper. Bounded fixed log evidence is required as well as no listener.
function Assert-WithheldBearerOwner {
    Assert-PortClosed 'before bearer-owner loss'
    $wasm = Join-Path $Install $bearerRelative
    $backup = "$wasm.$RunId.withheld"
    $log = Join-Path $profile 'diagnostics\service.log'
    $start = [Diagnostics.ProcessStartInfo]::new($launcher)
    $start.WorkingDirectory = $TestRoot
    $start.UseShellExecute = $false
    $primary = $null
    $runtime = $null
    $attemptedAt = [DateTimeOffset]::UtcNow
    [IO.File]::Move($wasm, $backup)
    try {
        $primary = [Diagnostics.Process]::Start($start)
        $deadline = [Diagnostics.Stopwatch]::StartNew()
        $denied = $false
        while ($deadline.Elapsed.TotalSeconds -lt 35 -and -not $primary.HasExited) {
            Assert-PortClosed 'during bearer-owner loss'
            $children = @(Get-CimInstance Win32_Process -Filter "ParentProcessId = $($primary.Id)" |
                Where-Object ExecutablePath -ieq $electron)
            if ($children.Count -gt 1) { throw 'Expected at most one withheld-owner desktop host.' }
            if ($children.Count -eq 1 -and -not $runtime) {
                $runtime = [Diagnostics.Process]::GetProcessById($children[0].ProcessId)
            }
            if ($runtime -and -not $runtime.HasExited -and $runtime.MainModule.FileName -ieq $electron -and
                $primary.MainModule.FileName -ieq $launcher -and (Test-Path -LiteralPath $log -PathType Leaf) -and
                (Get-Item -LiteralPath $log).Length -lt 262144) {
                foreach ($line in (Get-Content -LiteralPath $log -Tail 30)) {
                    try { $entry = $line | ConvertFrom-Json -AsHashtable } catch { continue }
                    if ($entry['source'] -ceq 'desktop' -and $entry['code'] -ceq 'local_service_start_failed' -and
                        $entry['message'] -ceq 'Installed local MCP Bearer [redacted] unavailable.' -and
                        [DateTimeOffset]$entry['ts'] -ge $attemptedAt) { $denied = $true; break }
                }
            }
            if ($denied) { break }
            Start-Sleep -Milliseconds 125
        }
        if (-not $denied) { throw 'The exact installed app did not refuse to start without its bearer owner.' }
        Assert-PortClosed 'after bearer-owner refusal'
    } finally {
        try {
            # Negative startup never bound a service or reached a dashboard.
            # The fixture owns this exact launcher and every descendant.
            if ($primary -and -not $primary.HasExited) {
                $primary.Kill($true)
                if (-not $primary.WaitForExit(5000)) { throw 'Withheld-owner launcher failed to drain.' }
            }
            if ($runtime -and -not $runtime.WaitForExit(5000)) { throw 'Withheld-owner desktop failed to drain.' }
            Assert-PortClosed 'after withheld-owner fixture disposal'
        } finally {
            if ($runtime) { $runtime.Dispose() }
            if ($primary) { $primary.Dispose() }
            [IO.File]::Move($backup, $wasm)
        }
    }
}

function Invoke-OrdinaryInstalledNsisProof {
    Set-FixtureTunnelPeers @($tunnelA, $tunnelB)
    # Only this foreground turn has computer control enabled. No saved approvals.
    try {
        $fixtureConfig = [Text.Encoding]::UTF8.GetString($baseConfig) | ConvertFrom-Json -AsHashtable
        $fixtureConfig['computerControl'] = @{ enabled = $true }
        $fixtureConfig | ConvertTo-Json -Depth 5 -Compress | Set-Content -LiteralPath $env:REL_AI_MCP_CONFIG -Encoding utf8NoBOM
        # Keep a verified clean shutdown distinct from the fail-closed generation.
        Assert-StockClipboardProfile $state
        Invoke-InstalledTurn $launcher -ClipboardProof
        Invoke-InstalledTurn $launcher -ClipboardProof -WithholdClipboard
        Write-Host "RELAI_WINDOWS_INSTALLED_CLIPBOARD=rust installer=$ArtifactSha backend=$($backendInput.Sha) app-owned-http exact-unicode private-dispatch-two owner-withheld no-fallback live-service"
        Invoke-InstalledTurn $menu
    } finally {
        [IO.File]::WriteAllBytes($env:REL_AI_MCP_CONFIG, $baseConfig)
    }
    # The installed hot-update claim is deliberately not made: normal launcher
    # turns re-open the disposable profile with the changed server-side policy.
    Set-FixtureTunnelPeers @($tunnelA)
    Invoke-InstalledTurn $launcher '--background' -IsBackground
    Assert-WithheldBearerOwner
    Invoke-InstalledTurn $launcher '--updated'
    # Logout clears only the synthetic connection state; run it after the
    # existing three normal close turns, with no launcher role or test switch.
    Invoke-InstalledTurn $launcher -KeepDataLogout
}

function Assert-OrdinaryPortableHandoffSafe {
    # The two proofs keep the real app identity. Do not reset or delete the
    # shared disposable APPDATA profile and never terminate by a process row.
    $profileItem = Get-Item -LiteralPath $profile -Force -ErrorAction Stop
    if (-not $profileItem.PSIsContainer -or ($profileItem.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw 'The disposable shared lifecycle directory changed before Portable.'
    }
    $saved = $null
    try {
        $profileText = Read-InstalledLogoutStartupFile (Join-Path $profile 'desktop-lifecycle.json') 4096
        if ($profileText) { $saved = ConvertFrom-Json -InputObject $profileText -AsHashtable }
    } catch { }
    if ($saved -isnot [Collections.IDictionary] -or $saved['version'] -isnot [string] -or
        $saved['version'] -cne $version -or $saved['running'] -isnot [bool]) {
        throw 'The exact disposable lifecycle is not safe for the separate Portable proof.'
    }
    Assert-StockClipboardProfile $state
    Assert-SameFile $env:REL_AI_MCP_CONFIG $baseConfigInput
    foreach ($name in @('.env', 'connection.json', '.env.bak', 'connection.json.bak')) {
        if (Test-Path -LiteralPath (Join-Path $state $name) -ErrorAction Stop) {
            throw 'Prior NSIS connection material remains; Portable was not admitted.'
        }
    }
    try {
        $active = @(Get-CimInstance Win32_Process -Property Name -Filter (
            "Name = 'Rel.AI MCP.exe' OR Name = 'Rel.AI MCP Electron.exe' OR " +
            "Name = 'Rel.AI MCP Portable Electron.exe' OR Name = 'relai-mcp.exe'") -ErrorAction Stop)
        # An unfiltered query can succeed with no matching rows. Errors
        # (including denied access) are not evidence the old listener is gone.
        $listeners = @(Get-NetTCPConnection -ErrorAction Stop |
            Where-Object { $_.State -eq 'Listen' -and $_.LocalPort -eq $port })
    } catch { throw 'Could not verify the retired NSIS process and listener census before Portable.' }
    if ($active.Count -ne 0) { throw 'A Rel.AI process remained after the installed NSIS fixture.' }
    if ($listeners.Count -ne 0) { throw 'The retired NSIS fixture port still has a listener.' }
}

function Invoke-OrdinaryShippedPortableProof {
    . (Join-Path $PSScriptRoot '..\test\fixtures\stock-installed-windows-portable.ps1')
    Assert-ExactShippedPortable
}

function Assert-OrdinaryInstalledNsisInputs {
    Assert-SameFile $launcher $launcherInput
    Assert-SameFile $electron $electronInput
    Assert-SameFile $Artifact $artifactInput
    Assert-SameFile $stampPath $stampInput
    foreach ($files in @($catalogFiles, $bearerFiles, $desktopFiles)) {
        foreach ($relative in $files.Keys) { Assert-SameFile (Join-Path $Install $relative) $files[$relative] }
    }
    foreach ($relative in $desktopFiles.Keys) { Assert-SameFile (Join-Path $Unpacked $relative) $desktopFiles[$relative] }
}

function Write-OrdinaryInstalledNsisProof {
    Write-Host "RELAI_WINDOWS_INSTALLED_DESKTOP_RESOURCE_PARITY installer=$($artifactInput.Sha) asar=$($desktopFiles[$desktopAsarRelative].Sha) backend=$($desktopFiles[$desktopBackendRelative].Sha) exact-verified-unpacked"
    Write-Host "RELAI_WINDOWS_INSTALLED_UPDATE_TIMING=rust installer=$($artifactInput.Sha) backend=$($desktopFiles[$desktopBackendRelative].Sha) updated-launch ordered-phases normal-close"
    Write-Host "RELAI_WINDOWS_INSTALLED_LOCAL_MCP_BEARER=rust-wasm sha256=$($bearerFiles[$bearerRelative].Sha) app-owned-http correct-wrong-absent configured-peer-relaunch unconfigured-denied owner-loss-no-listener"
    Write-Host "RELAI_WINDOWS_INSTALLED_BOOTSTRAP_VERIFIED installer=$($artifactInput.Sha) launcher=$($launcherInput.Sha) electron=$($electronInput.Sha) shortcuts foreground background reopen drained refused=5"
}

function Invoke-OrdinaryWindowsPackageProofs {
    $nsisFailure = $null
    $handoffFailure = $null
    $portableFailure = $null
    $parityFailure = $null
    $portableResult = 'not-run'
    try { Invoke-OrdinaryInstalledNsisProof } catch { $nsisFailure = $_ }
    $retired = if ($nsisFailure) { $nsisFailure.Exception.Data['RelaiOwnedNsisLogoutRetired'] }
    if (-not $nsisFailure -or ($retired -is [bool] -and $retired)) {
        try {
            Assert-OrdinaryInstalledNsisInputs
            Assert-OrdinaryPortableHandoffSafe
        } catch { $handoffFailure = $_ }
        if (-not $handoffFailure) {
            $portableResult = 'failed'
            try {
                Invoke-OrdinaryShippedPortableProof
                $portableResult = 'passed'
            } catch { $portableFailure = $_ }
        }
    }
    # Keep the final installed and unpacked byte checks even when either
    # actual package acceptance failed. Only emit that package's own receipt.
    try { Assert-OrdinaryInstalledNsisInputs } catch { $parityFailure = $_ }
    if (-not $nsisFailure -and -not $handoffFailure -and -not $parityFailure) { Write-OrdinaryInstalledNsisProof }
    if ($nsisFailure -or $handoffFailure -or $parityFailure -or $portableResult -cne 'passed') {
        foreach ($failure in @($nsisFailure, $handoffFailure, $portableFailure, $parityFailure)) {
            if ($failure) { Write-Error -ErrorRecord $failure -ErrorAction Continue }
        }
        $nsisResult = if ($nsisFailure -or $handoffFailure -or $parityFailure) { 'failed' } else { 'passed' }
        throw "Ordinary Windows acceptance failed (nsis=$nsisResult portable=$portableResult)."
    }
}

$baseConfigInput = Get-ExactFile $env:REL_AI_MCP_CONFIG
$baseConfig = [IO.File]::ReadAllBytes($env:REL_AI_MCP_CONFIG)
Invoke-OrdinaryWindowsPackageProofs
