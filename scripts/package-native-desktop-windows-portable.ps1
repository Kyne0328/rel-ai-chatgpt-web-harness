[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][ValidateSet('Package', 'Verify')][string] $Mode,
    [string] $Payload,
    [Parameter(Mandatory = $true)][ValidatePattern('^[0-9]+\.[0-9]+\.[0-9]+$')][string] $Version,
    [string] $Output,
    [string] $Archive,
    [string] $Work
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

# This is intentionally a ZIP, not an EXE. The existing public
# Rel.AI-MCP-Portable-${version}.exe remains Electron-owned until an updater,
# profile, launch, and portable-contract parity proof exists. This script only
# packages an already verified native ReleaseInput payload and never installs,
# upgrades, uninstalls, or reads a user profile.
$root = Split-Path -Parent $PSScriptRoot
$manifestName = 'relai-native-portable.json'
$readmeName = 'README-PORTABLE.txt'
$serviceReceiptRelative = 'resources/relai-service-runtime.json'
$serviceEntryRelative = 'resources/bin/rel-ai-mcp-http.js'
$entryRelative = 'Rel. AI MCP.exe'
$mcpRelative = 'mcp/relai-mcp.exe'

function Get-Sha256([string] $Path) {
    (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant()
}

function Get-NodeCommand {
    $command = Get-Command node.exe -CommandType Application -ErrorAction Stop | Select-Object -First 1
    if (-not $command.Path -or -not (Test-Path -LiteralPath $command.Path -PathType Leaf)) {
        throw 'The pinned workflow Node executable was not found.'
    }
    $expected = 'v' + (Get-Content -LiteralPath (Join-Path $root '.node-version') -Raw).Trim().TrimStart('v')
    $actual = (& $command.Path --version | Out-String).Trim()
    if ($LASTEXITCODE -ne 0 -or $actual -cne $expected) {
        throw "The selected Node executable is not the pinned workflow version: expected $expected, got $actual."
    }
    return $command.Path
}

function Get-RelativePortablePath([string] $Base, [string] $Path) {
    $Path.Substring($Base.Length).TrimStart([char[]]'\/').Replace('\', '/')
}

function Assert-Directory([string] $Path, [string] $Label) {
    if (-not (Test-Path -LiteralPath $Path -PathType Container)) {
        throw "$Label is missing: $Path"
    }
    $item = Get-Item -LiteralPath $Path -Force
    if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) {
        throw "$Label must not be a reparse point: $Path"
    }
}

function Assert-RegularFile([string] $Path, [string] $Label) {
    if (-not (Test-Path -LiteralPath $Path -PathType Leaf)) {
        throw "$Label is missing: $Path"
    }
    $item = Get-Item -LiteralPath $Path -Force
    if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) {
        throw "$Label must not be a reparse point: $Path"
    }
}

function Assert-NativePe([string] $Path, [string] $Label) {
    Assert-RegularFile $Path $Label
    $bytes = [IO.File]::ReadAllBytes($Path)
    if ($bytes.Length -lt 0x40 -or [BitConverter]::ToUInt16($bytes, 0) -ne 0x5A4D) {
        throw "$Label is not a Windows PE executable: $Path"
    }
    $offset = [BitConverter]::ToInt32($bytes, 0x3c)
    if ($offset -lt 0x40 -or $offset -gt ($bytes.Length - 6) -or
        [BitConverter]::ToUInt32($bytes, $offset) -ne 0x00004550 -or
        [BitConverter]::ToUInt16($bytes, $offset + 4) -ne 0x8664) {
        throw "$Label is not a native Windows x64 executable: $Path"
    }
    $ascii = [Text.Encoding]::ASCII.GetString($bytes)
    if ($ascii -match 'REL_AI_DESKTOP_SMOKE_HOME|RELAI_NATIVE_DESKTOP_SMOKE_READY|relai-native-smoke:') {
        throw "$Label is an instrumented smoke executable: $Path"
    }
}

function Get-PayloadFiles([string] $PayloadRoot) {
    Assert-Directory $PayloadRoot 'native payload root'
    $files = @(Get-ChildItem -LiteralPath $PayloadRoot -Recurse -Force)
    foreach ($item in $files) {
        if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) {
            throw "Native portable payload contains a reparse point: $($item.FullName)"
        }
        if (-not $item.PSIsContainer -and -not ($item.Attributes -band [IO.FileAttributes]::Archive) -and
            $item.Length -lt 0) {
            throw "Native portable payload contains an unreadable file: $($item.FullName)"
        }
    }
    $records = @($files | Where-Object { -not $_.PSIsContainer } | ForEach-Object {
        $relative = Get-RelativePortablePath $PayloadRoot $_.FullName
        [PSCustomObject]@{
            path = $relative
            bytes = [int64]$_.Length
            sha256 = Get-Sha256 $_.FullName
        }
    } | Sort-Object -Property path)
    if ($records.Count -eq 0) { throw 'Native portable payload is empty.' }
    return $records
}

function Assert-NoForbiddenPayloadPath([object[]] $Records) {
    foreach ($record in $Records) {
        $path = [string]$record.path
        if ($path -match '(?i)(^|/)(?:app\.asar|electron(?:\.exe|\.asar)?|LICENSE\.electron\.txt|chrome_[^/]+\.pak)$' -or
            $path -match '(?i)(^|/)electron(?:/|$)' -or
            $path -match '(?i)(^|/)node_modules/(?:electron|@electron)(?:/|$)' -or
            $path -match '(?i)(^|/)(?:latest\.yml|latest-[^/]+\.yml|[^/]+\.blockmap)$' -or
            $path -match '(?i)(^|/)(?:Rel\.AI-MCP-(?:Portable|Setup)-[^/]+\.exe|Uninstall[^/]*\.exe)$') {
            throw "Electron or updater artifact is forbidden in the native portable payload: $path"
        }
        if ($path -match '(?i)(^|/)(?:\.env(?:\..*)?|connection\.json(?:\.bak)?|config\.json|[^/]+\.(?:pem|key))$') {
            throw "Credential or profile material is forbidden in the native portable payload: $path"
        }
    }
}

function Assert-NativePayload([string] $PayloadRoot) {
    $records = Get-PayloadFiles $PayloadRoot
    Assert-NoForbiddenPayloadPath $records
    Assert-NativePe (Join-Path $PayloadRoot $entryRelative) 'native desktop executable'
    Assert-NativePe (Join-Path $PayloadRoot $mcpRelative) 'native MCP executable'
    foreach ($required in @('LICENSE', 'NOTICE', 'favicon.ico', 'geist-LICENSE.txt', 'geist-mono-LICENSE.txt',
                            $serviceReceiptRelative, $serviceEntryRelative)) {
        Assert-RegularFile (Join-Path $PayloadRoot ($required -replace '/', '\')) "native portable payload member $required"
    }
    $resourceRoot = Join-Path $PayloadRoot 'resources'
    $verifier = Join-Path $root 'scripts/verify-node-service-resources.mjs'
    $node = Get-NodeCommand
    & $node $verifier --root $resourceRoot --platform win32 --arch x64 | Out-Host
    if ($LASTEXITCODE -ne 0) { throw "Verified native service resource receipt rejected the portable payload (exit $LASTEXITCODE)." }
    $receipt = Get-Content -LiteralPath (Join-Path $PayloadRoot ($serviceReceiptRelative -replace '/', '\')) -Raw | ConvertFrom-Json
    if ($null -eq $receipt.electronImports -or @($receipt.electronImports).Count -ne 0) {
        throw 'The native service receipt does not prove an Electron-free resource closure.'
    }
    return [PSCustomObject]@{
        records = $records
        serviceReceiptSha256 = Get-Sha256 (Join-Path $PayloadRoot ($serviceReceiptRelative -replace '/', '\'))
    }
}

function Write-PortableReadme([string] $Path, [string] $Version) {
    $content = @"
Rel.AI MCP native Windows portable archive
Version: $Version

Extract this complete archive to a writable directory and launch "Rel. AI MCP.exe".
This archive contains the native Windows desktop executable, MCP executable, pinned
Node service runtime, and the verified service-resource receipt. It contains no
Electron runtime, updater metadata, blockmap, legacy installer, profile, or bearer
credential.

This ZIP is a distinct native artifact. It does not replace the public
Rel.AI-MCP-Portable-${version}.exe contract, does not participate in latest.yml,
does not perform an in-place upgrade, and never invokes a legacy uninstaller.
Keep the directory layout intact after extraction. User state and credentials are
created by the application at runtime and are not bundled in this archive.
"@
    [IO.File]::WriteAllText($Path, $content, [Text.UTF8Encoding]::new($false))
}

function New-PortableManifest([string] $Stage, [string] $Version, [object] $Validation) {
    $records = @(Get-PayloadFiles $Stage | Where-Object { $_.path -ne $manifestName })
    Assert-NoForbiddenPayloadPath $records
    $manifest = [ordered]@{
        schemaVersion = 1
        packageType = 'native-portable-zip'
        version = $Version
        platform = 'win32'
        arch = 'x64'
        selfContained = $true
        updater = $false
        legacyUpgrade = $false
        entry = $entryRelative
        serviceEntry = $serviceEntryRelative
        serviceReceipt = $serviceReceiptRelative
        serviceReceiptSha256 = $Validation.serviceReceiptSha256
        files = @($records)
    }
    $manifestPath = Join-Path $Stage $manifestName
    [IO.File]::WriteAllText($manifestPath, (($manifest | ConvertTo-Json -Depth 8) + [Environment]::NewLine),
        [Text.UTF8Encoding]::new($false))
    return $manifestPath
}

function Get-ZipEntry([IO.Compression.ZipArchive] $Zip, [string] $Name) {
    $matches = @($Zip.Entries | Where-Object { $_.FullName.Replace('\', '/') -eq $Name })
    if ($matches.Count -ne 1) { throw "Portable archive must contain exactly one entry: $Name" }
    return $matches[0]
}

function Get-ZipEntrySha256([IO.Compression.ZipArchiveEntry] $Entry) {
    $hash = [Security.Cryptography.SHA256]::Create()
    $stream = $Entry.Open()
    try { return ([BitConverter]::ToString($hash.ComputeHash($stream))).Replace('-', '').ToLowerInvariant() }
    finally { $stream.Dispose(); $hash.Dispose() }
}

function Get-ZipEntryText([IO.Compression.ZipArchiveEntry] $Entry) {
    $stream = $Entry.Open()
    $reader = [IO.StreamReader]::new($stream, [Text.UTF8Encoding]::new($false, $true))
    try { return $reader.ReadToEnd() }
    finally { $reader.Dispose(); $stream.Dispose() }
}

function Assert-PortableArchive([string] $ArchivePath, [string] $ExpectedVersion) {
    Assert-RegularFile $ArchivePath 'native portable archive'
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $zip = [IO.Compression.ZipFile]::OpenRead($ArchivePath)
    try {
        $names = @($zip.Entries | ForEach-Object { $_.FullName.Replace('\', '/') })
        $unsafeNames = @($names | Where-Object {
            $_.StartsWith('/') -or $_ -match '(^|/)\.\.?(/|$)' -or $_.EndsWith('/')
        })
        if ($names.Count -eq 0 -or $unsafeNames.Count -ne 0) {
            throw 'Native portable archive contains an unsafe, duplicate, or directory entry.'
        }
        if (@($names | Sort-Object -Unique).Count -ne $names.Count) { throw 'Native portable archive contains duplicate entries.' }
        $manifestEntry = Get-ZipEntry $zip $manifestName
        $manifest = Get-ZipEntryText $manifestEntry | ConvertFrom-Json
        if ($manifest.schemaVersion -ne 1 -or $manifest.packageType -cne 'native-portable-zip' -or
            $manifest.version -cne $ExpectedVersion -or $manifest.platform -cne 'win32' -or
            $manifest.arch -cne 'x64' -or $manifest.selfContained -ne $true -or
            $manifest.updater -ne $false -or $manifest.legacyUpgrade -ne $false) {
            throw 'Native portable manifest is not the expected self-contained Windows format.'
        }
        if ($manifest.entry -cne $entryRelative -or $manifest.serviceEntry -cne $serviceEntryRelative -or
            $manifest.serviceReceipt -cne $serviceReceiptRelative) {
            throw 'Native portable manifest has an unexpected entry layout.'
        }
        $records = @($manifest.files)
        $recordNames = @($records | ForEach-Object { [string]$_.path })
        if ($recordNames.Count -eq 0 -or @($recordNames | Sort-Object -Unique).Count -ne $recordNames.Count) {
            throw 'Native portable manifest has no unique file receipt.'
        }
        if ($recordNames -contains $manifestName -or $recordNames.Count -ne ($names.Count - 1) -or
            (@($names | Where-Object { $_ -ne $manifestName } | Sort-Object) -cjoin '|') -cne (@($recordNames | Sort-Object) -cjoin '|')) {
            throw 'Native portable archive entries differ from its exact file receipt.'
        }
        Assert-NoForbiddenPayloadPath $records
        foreach ($record in $records) {
            $name = [string]$record.path
            if ($record.bytes -lt 0 -or [string]$record.sha256 -notmatch '^[0-9a-f]{64}$') {
                throw "Invalid native portable file receipt: $name"
            }
            $entry = Get-ZipEntry $zip $name
            if ([int64]$entry.Length -ne [int64]$record.bytes -or (Get-ZipEntrySha256 $entry) -cne [string]$record.sha256) {
                throw "Native portable archive hash mismatch: $name"
            }
        }
        $receiptEntry = Get-ZipEntry $zip $serviceReceiptRelative
        if ((Get-ZipEntrySha256 $receiptEntry) -cne [string]$manifest.serviceReceiptSha256) {
            throw 'Native service receipt hash differs from the portable manifest.'
        }
        $receipt = Get-ZipEntryText $receiptEntry | ConvertFrom-Json
        if ($null -eq $receipt.electronImports -or @($receipt.electronImports).Count -ne 0) {
            throw 'Native service receipt does not prove an Electron-free portable closure.'
        }
        foreach ($required in @($entryRelative, $mcpRelative, $serviceEntryRelative, $serviceReceiptRelative, $readmeName)) {
            [void](Get-ZipEntry $zip ($required -replace '\', '/'))
        }
        Write-Host "RELAI_WINDOWS_NATIVE_PORTABLE_VERIFIED=version=$ExpectedVersion files=$($records.Count) self-contained=true electron=false updater=false"
    } finally { $zip.Dispose() }
}

if ($Mode -eq 'Package') {
    if (-not $Payload -or -not $Output -or -not $Work) { throw 'Package mode requires -Payload, -Output, and -Work.' }
    if ([IO.Path]::GetFileName($Output) -cne "Rel.AI-MCP-Native-Portable-$Version.zip") {
        throw "Native portable output must be named Rel.AI-MCP-Native-Portable-$Version.zip."
    }
    if (Test-Path -LiteralPath $Work) { throw 'Use a fresh portable working directory.' }
    if (Test-Path -LiteralPath $Output) { throw 'Refusing to overwrite an existing portable archive.' }
    $validation = Assert-NativePayload $Payload
    [IO.Directory]::CreateDirectory($Work) | Out-Null
    $stage = Join-Path $Work 'stage'
    [IO.Directory]::CreateDirectory($stage) | Out-Null
    foreach ($item in @(Get-ChildItem -LiteralPath $Payload -Force)) {
        Copy-Item -LiteralPath $item.FullName -Destination $stage -Recurse -Force
    }
    Write-PortableReadme (Join-Path $stage $readmeName) $Version
    [void](New-PortableManifest $stage $Version $validation)
    $parent = Split-Path -Parent $Output
    if ($parent) { [IO.Directory]::CreateDirectory($parent) | Out-Null }
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    [IO.Compression.ZipFile]::CreateFromDirectory($stage, $Output, [IO.Compression.CompressionLevel]::Optimal, $false)
    Assert-PortableArchive $Output $Version
    Write-Host "RELAI_WINDOWS_NATIVE_PORTABLE_PACKAGED=version=$Version archive=$Output self-contained=true electron=false updater=false"
    exit 0
}

if (-not $Archive) { throw 'Verify mode requires -Archive.' }
if ([IO.Path]::GetFileName($Archive) -cne "Rel.AI-MCP-Native-Portable-$Version.zip") {
    throw "Native portable archive must be named Rel.AI-MCP-Native-Portable-$Version.zip."
}
Assert-PortableArchive $Archive $Version
