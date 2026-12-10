# Verify only the existing candidate installer fixture. Windows Desktop
# PowerShell still owns the UIA and install/uninstall steps.
param(
    [Parameter(Mandatory = $true)][string] $Exe,
    [Parameter(Mandatory = $true)][string] $Config,
    [Parameter(Mandatory = $true)][string] $Directory,
    [Parameter(Mandatory = $true)][string] $GrantedFile,
    [Parameter(Mandatory = $true)][string] $DecoyFile,
    [Parameter(Mandatory = $true)][ValidatePattern('^[A-Za-z0-9._-]{1,80}$')][string] $WorkspaceAlias,
    [ValidatePattern('^[0-9]+\.[0-9]+\.[0-9]+$')][string] $ExpectedReleaseVersion
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
if ($PSVersionTable.PSEdition -cne 'Core' -or $PSVersionTable.PSVersion.Major -lt 7) {
    throw 'Installed MCP pipe verification requires PowerShell 7.'
}

function Get-Sha([string] $Path) {
    (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant()
}

function Invoke-InstalledMcp([string] $Exe, [string] $Config, [string] $Directory, [string] $WorkspaceAlias, [bool] $Grant, [object[]] $Messages) {
    $start = [Diagnostics.ProcessStartInfo]::new($Exe, ('--stdio --config "' + $Config + '"'))
    $start.WorkingDirectory = $Directory
    $start.UseShellExecute = $false
    $start.CreateNoWindow = $true
    $start.RedirectStandardInput = $true
    $start.RedirectStandardOutput = $true
    $start.RedirectStandardError = $true
    $utf8 = [Text.UTF8Encoding]::new($false)
    # Windows PowerShell 5.1's redirected writer can auto-flush a BOM
    # before the caller touches BaseStream. Match the raw Rust harness.
    $start.StandardInputEncoding = $utf8
    $start.StandardOutputEncoding = $utf8
    $start.StandardErrorEncoding = $utf8
    $start.EnvironmentVariables.Clear()
    $start.EnvironmentVariables['SystemRoot'] = $env:SystemRoot
    $start.EnvironmentVariables['USERPROFILE'] = $Directory
    $start.EnvironmentVariables['TEMP'] = $Directory
    $start.EnvironmentVariables['TMP'] = $Directory
    if ($Grant) {
        $start.EnvironmentVariables['REL_AI_MCP_READ_WORKSPACE'] = $WorkspaceAlias
        $start.EnvironmentVariables['REL_AI_MCP_READ_PATHS'] = '["owned.txt"]'
    }
    $child = [Diagnostics.Process]::Start($start)
    try {
        $stdout = $child.StandardOutput.ReadToEndAsync()
        $stderr = $child.StandardError.ReadToEndAsync()
        $lines = @($Messages | ForEach-Object { $_ | ConvertTo-Json -Depth 12 -Compress })
        $inputStream = $child.StandardInput
        if ($inputStream.Encoding.GetPreamble().Length -ne 0) {
            throw 'Installed MCP stdin is not configured for BOM-free UTF-8.'
        }
        $inputStream.Write(($lines -join "`n") + "`n")
        $inputStream.Close()
        if (-not $child.WaitForExit(15000)) { throw 'Installed MCP did not exit after stdio EOF.' }
        if (-not $stdout.Wait(3000) -or -not $stderr.Wait(3000)) { throw 'Installed MCP did not close its stdio streams.' }
        if ($child.ExitCode -ne 0 -or $stderr.Result.Length -ne 0 -or $stdout.Result.Length -gt 32768) {
            throw "Installed MCP produced an unexpected stdio result (exit $($child.ExitCode))."
        }
        $replies = @($stdout.Result -split '\r?\n' | Where-Object { $_ -ne '' })
        if ($replies.Count -ne $Messages.Count) {
            throw "Installed MCP returned $($replies.Count) frames; expected $($Messages.Count)."
        }
        $rows = @(for ($i = 0; $i -lt $replies.Count; $i++) {
            $method = $Messages[$i].method
            $id = $Messages[$i].id
            try { $row = ConvertFrom-Json -InputObject $replies[$i] -AsHashtable -NoEnumerate }
            catch { throw "Installed MCP returned invalid JSON for ${method} id ${id}." }
            if ($row -isnot [Collections.IDictionary] -or $row['jsonrpc'] -cne '2.0' -or
                ($row['id'] -isnot [long] -and $row['id'] -isnot [int]) -or $row['id'] -ne $id) {
                $code = if ($row -is [Collections.IDictionary] -and $row['error'] -is [Collections.IDictionary]) {
                    $row['error']['code']
                }
                $failure = if ($code -is [long] -or $code -is [int]) { " (error code $code)" } else { '' }
                throw "Installed MCP did not return a matching JSON-RPC response for ${method} id ${id}${failure}."
            }
            $row
        })
        $rows
    } finally {
        if (-not $child.HasExited) { $child.Kill(); $child.WaitForExit() }
        $child.Dispose()
    }
}

function New-McpMessage([int] $Id, [string] $Method, [hashtable] $Params) {
    $Params['_meta'] = @{
        'io.modelcontextprotocol/protocolVersion' = '2026-07-28'
        'io.modelcontextprotocol/clientInfo' = @{ name = 'installed-windows-mcp-fixture'; version = '1' }
        'io.modelcontextprotocol/clientCapabilities' = @{}
    }
    @{ jsonrpc = '2.0'; id = $Id; method = $Method; params = $Params }
}

function Assert-InstalledMcp([string] $Exe, [string] $Config, [string] $Directory, [string] $GrantedFile, [string] $DecoyFile, [string] $WorkspaceAlias) {
    $metadata = New-McpMessage 1 'server/discover' @{}
    $tools = New-McpMessage 2 'tools/list' @{}
    $read = New-McpMessage 3 'tools/call' @{
        name = 'relai_read'; arguments = @{ workspace = $WorkspaceAlias; paths = @('owned.txt'); startLine = 2; endLine = 2 }
    }
    $wrong = New-McpMessage 4 'tools/call' @{
        name = 'relai_read'; arguments = @{ workspace = $WorkspaceAlias; paths = @('ungranted.txt') }
    }
    $snapshot = New-McpMessage 5 'tools/call' @{
        name = 'relai_snapshot'; arguments = @{ workspace = $WorkspaceAlias; includeFiles = $true }
    }
    $control = @(Invoke-InstalledMcp $Exe $Config $Directory $WorkspaceAlias $false @($metadata, $tools, $read, $snapshot))
    if ($control[0].result.supportedVersions -notcontains '2026-07-28' -or
        $control[0].result.cacheScope -cne 'private' -or $control[0].result.ttlMs -ne 0 -or
        @($control[1].result.tools).Count -ne 0 -or $control[2].error.code -ne -32602 -or
        $control[3].error.code -ne -32602) {
        throw 'Installed MCP did not support metadata-only stdio or refused to enforce the absent grant.'
    }
    if ($ExpectedReleaseVersion) {
        $identity = $control[0]['result']['_meta']['io.modelcontextprotocol/serverInfo']
        if ($identity -isnot [Collections.IDictionary] -or $identity['name'] -cne 'rel-ai-mcp' -or
            $identity['version'] -cne $ExpectedReleaseVersion) {
            throw 'Installed Rust MCP did not report the exact released product identity and version.'
        }
    }
    $grantedHash = Get-Sha $GrantedFile
    $decoyHash = Get-Sha $DecoyFile
    $scoped = @(Invoke-InstalledMcp $Exe $Config $Directory $WorkspaceAlias $true @($tools, $read, $wrong, $snapshot))
    $offered = @($scoped[0].result.tools)
    $items = @($scoped[1].result.structuredContent.items)
    if ($offered.Count -ne 2 -or $offered[0].name -cne 'relai_snapshot' -or
        $offered[1].name -cne 'relai_read' -or
        $items.Count -ne 1 -or $items[0].path -cne 'owned.txt' -or
        $items[0].content -cne "exact installed file line`r`n" -or $items[0].sha256 -cne $grantedHash -or
        $scoped[2].error.code -ne -32602) {
        throw 'Installed MCP did not return the exact granted line or did not refuse the ungranted file.'
    }
    $inventory = $scoped[3].result.structuredContent
    $files = @($inventory.files)
    if ($scoped[3].result.isError -ne $false -or $inventory.coverage -cne 'explicitFileGrant' -or
        $inventory.grantedFiles -ne 1 -or $inventory.checkedFiles -ne 1 -or
        $inventory.fileCount -ne 1 -or $files.Count -ne 1 -or $files[0] -cne 'owned.txt' -or
        $inventory.Contains('manifestContents') -or $inventory.Contains('recommendedFlow')) {
        throw 'Installed MCP Snapshot did not return only the explicitly granted primary file.'
    }
    if ((Get-Sha $GrantedFile) -ne $grantedHash -or (Get-Sha $DecoyFile) -ne $decoyHash) {
        throw 'Installed MCP changed a synthetic file.'
    }
    Write-Host 'RELAI_WINDOWS_INSTALLED_MCP_STDIO=metadata:ok no-grant:denied exact-file:ok ungranted:denied'
    Write-Host 'RELAI_WINDOWS_INSTALLED_MCP_SNAPSHOT=explicit-file:ok no-grant:denied'
}

Assert-InstalledMcp $Exe $Config $Directory $GrantedFile $DecoyFile $WorkspaceAlias
