[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][ValidateSet('Package', 'Verify', 'BuildStandalone', 'Standalone')][string] $Mode,
    [string] $Payload,
    [Parameter(Mandatory = $true)][ValidatePattern('^[0-9]+\.[0-9]+\.[0-9]+$')][string] $Version,
    [string] $Output,
    [string] $Archive,
    [string] $Work,
    [ValidatePattern('\A[0-9a-f]{64}\z')][string] $ExpectedExeSha256,
    [ValidatePattern('\A[0-9a-f]{64}\z')][string] $ExpectedRecordsSha256
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

# The ZIP remains a distinct sidecar. The hosted job builds and runs an unpublished
# direct native wrapper in a separate disposable work directory. Neither path
# replaces the public portable owner or changes installer/updater registration.
$root = Split-Path -Parent $PSScriptRoot
$manifestName = 'relai-native-portable.json'
$readmeName = 'README-PORTABLE.txt'
$serviceReceiptRelative = 'resources/relai-service-runtime.json'
$serviceEntryRelative = 'resources/bin/rel-ai-mcp-http.js'
$entryRelative = 'Rel.AI MCP.exe'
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
        Assert-RegularFile (Join-Path $PayloadRoot ($required.Replace('/', '\'))) "native portable payload member $required"
    }
    $resourceRoot = Join-Path $PayloadRoot 'resources'
    $verifier = Join-Path $root 'scripts/verify-node-service-resources.mjs'
    $node = Get-NodeCommand
    & $node $verifier --root $resourceRoot --platform win32 --arch x64 | Out-Host
    if ($LASTEXITCODE -ne 0) { throw "Verified native service resource receipt rejected the portable payload (exit $LASTEXITCODE)." }
    $receipt = Get-Content -LiteralPath (Join-Path $PayloadRoot ($serviceReceiptRelative.Replace('/', '\'))) -Raw | ConvertFrom-Json
    if ($null -eq $receipt.electronImports -or @($receipt.electronImports).Count -ne 0) {
        throw 'The native service receipt does not prove an Electron-free resource closure.'
    }
    return [PSCustomObject]@{
        records = $records
        serviceReceiptSha256 = Get-Sha256 (Join-Path $PayloadRoot ($serviceReceiptRelative.Replace('/', '\')))
    }
}

function Write-PortableReadme([string] $Path, [string] $Version) {
    $content = @"
Rel.AI MCP native Windows portable archive
Version: $Version

Extract this complete archive to a writable directory and launch "Rel.AI MCP.exe".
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
            (@($names | Where-Object { $_ -ne $manifestName } | Sort-Object) -join '|') -cne (@($recordNames | Sort-Object) -join '|')) {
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
            [void](Get-ZipEntry $zip ($required.Replace('\', '/')))
        }
        Write-Host "RELAI_WINDOWS_NATIVE_PORTABLE_VERIFIED=version=$ExpectedVersion files=$($records.Count) self-contained=true electron=false updater=false"
    } finally { $zip.Dispose() }
}

# The EXE input is the same already-inspected, unpacked ReleaseInput tree,
# never a ZIP, a second build, an installer or a legacy portable executable.
function Assert-PortableRecords([object[]] $Expected, [object[]] $Actual, [switch] $ArchiveMembers) {
    $pending = [Collections.Generic.Dictionary[string,object]]::new([StringComparer]::OrdinalIgnoreCase)
    foreach ($item in $Expected) { $pending.Add([string]$item.path, $item) }
    foreach ($item in $Actual) {
        $relative = [string]$item.path
        if ($ArchiveMembers) { $relative = $relative -creplace '^\$INSTDIR/', '' }
        if (-not $pending.ContainsKey($relative) -or $pending[$relative].path -cne $relative -or
            $pending[$relative].bytes -ne $item.bytes -or $pending[$relative].sha256 -cne $item.sha256) {
            throw 'Portable EXE contents differ from the verified ReleaseInput.'
        }
        [void]$pending.Remove($relative)
    }
    if ($pending.Count -ne 0) { throw 'Portable EXE is missing a required file.' }
}

function New-PortableOwner([string] $Stage, [string] $Directory) {
    $desktop = Join-Path $Stage $entryRelative
    $mcp = Join-Path $Stage $mcpRelative
    $inputs = @{
        RELAI_WINDOWS_BOOTSTRAP_PACKAGE_VERSION = $Version
        RELAI_PORTABLE_NATIVE_DESKTOP_BYTES = [string](Get-Item -LiteralPath $desktop).Length
        RELAI_PORTABLE_NATIVE_DESKTOP_SHA256 = (Get-Sha256 $desktop)
        RELAI_PORTABLE_NATIVE_MCP_BYTES = [string](Get-Item -LiteralPath $mcp).Length
        RELAI_PORTABLE_NATIVE_MCP_SHA256 = (Get-Sha256 $mcp)
    }
    $saved = @{}
    $target = Join-Path $Directory 'measured-owner'
    try {
        foreach ($name in $inputs.Keys) {
            $saved[$name] = [Environment]::GetEnvironmentVariable($name, 'Process')
            [Environment]::SetEnvironmentVariable($name, $inputs[$name], 'Process')
        }
        $manifest = Join-Path $root 'crates/relai-windows-launcher/Cargo.toml'
        & cargo '+1.95.0' build --locked --release --target x86_64-pc-windows-msvc --manifest-path $manifest --features native-portable-main --target-dir $target | Out-Host
        if ($LASTEXITCODE -ne 0) { throw 'The measured native Portable owner could not be built.' }
    } finally {
        foreach ($name in $saved.Keys) {
            [Environment]::SetEnvironmentVariable($name, $saved[$name], 'Process')
        }
    }
    $owner = Join-Path $target 'x86_64-pc-windows-msvc/release/relai-windows-launcher.exe'
    Assert-NativePe $owner 'measured native portable owner'
    return $owner
}

function New-PortableExe([string] $Stage, [string] $Target, [string] $Directory, [string] $Compiler, [string] $Extractor) {
    $validation = Assert-NativePayload $Stage
    $owner = New-PortableOwner $Stage $Directory
    $ownerRecord = [PSCustomObject]@{
        path = 'relai-portable-owner.exe'
        bytes = (Get-Item -LiteralPath $owner).Length
        sha256 = Get-Sha256 $owner
    }
    $cleanup = Join-Path $Directory 'portable-resources.nsh'
    Write-ResourceCleanupInclude (Join-Path $Stage 'resources') $cleanup
    $recipe = Join-Path $root 'crates/relai-desktop/packaging/windows/portable.nsi'
    & $Compiler '/WX' '/V3' "/DPAYLOAD_DIR=$Stage" "/DAPP_VERSION=$Version" "/DPORTABLE_EXE=$Target" "/DRESOURCE_CLEANUP=$cleanup" "/DOWNER_BINARY=$owner" $recipe | Out-Host
    if ($LASTEXITCODE -ne 0) { throw 'The native standalone portable build failed.' }
    Assert-RegularFile $Target 'native standalone Windows portable'
    Assert-ExecutableProductVersion $Target $Version
    $engineFile = Join-Path (Split-Path -Parent $Compiler) 'Plugins/x86-unicode/System.dll'
    Assert-RegularFile $engineFile 'pinned compiler plugin'
    $engine = [PSCustomObject]@{
        path = '$PLUGINSDIR/System.dll'
        bytes = (Get-Item -LiteralPath $engineFile).Length
        sha256 = Get-Sha256 $engineFile
    }
    $portableRecords = @($validation.records) + $ownerRecord
    $expected = $portableRecords + $engine
    $listing = & $Extractor 'l' '-slt' '--' $Target
    if ($LASTEXITCODE -ne 0 -or -not ($listing -match '^Type = Nsis$')) { throw 'Unable to inspect the portable NSIS container.' }
    $members = @($listing | Where-Object { $_ -like 'Path = *' } | Select-Object -Skip 1 |
        ForEach-Object { ($_.Substring(7).Replace('\','/') -creplace '^\$INSTDIR/', '') })
    if (Compare-Object -CaseSensitive ($expected.path | Sort-Object) ($members | Sort-Object)) {
        throw 'The portable EXE archive is not the exact native file set.'
    }
    $expanded = Join-Path $Directory 'inspected'
    & $Extractor 'x' '-y' "-o$expanded" '--' $Target | Out-Null
    if ($LASTEXITCODE -ne 0) { throw 'Could not extract the portable archive for inspection.' }
    Assert-PortableRecords $expected (Get-PayloadFiles $expanded) -ArchiveMembers
    return $portableRecords
}

function Open-VerifiedPortableProofInput([string] $Path, [string] $Digest, [long] $MaximumBytes = [long]::MaxValue) {
    $held = $null
    try {
        Assert-RegularFile $Path 'native portable proof input'
        $held = [IO.File]::Open($Path, [IO.FileMode]::Open, [IO.FileAccess]::Read, [IO.FileShare]::Read)
        if ($held.Length -le 0 -or $held.Length -gt $MaximumBytes -or
            (Get-FileHash -InputStream $held -Algorithm SHA256).Hash.ToLowerInvariant() -cne $Digest) {
            throw 'Native portable proof input differs from the verified build.'
        }
        $held.Position = 0
        return $held
    } catch {
        if ($null -ne $held) { $held.Dispose() }
        throw 'Native portable proof input differs from the verified build.'
    }
}

function Read-VerifiedPortableRecords([string] $Path, [string] $Digest) {
    $held = Open-VerifiedPortableProofInput $Path $Digest 8MB
    try {
        $reader = [IO.StreamReader]::new($held, [Text.UTF8Encoding]::new($false, $true), $true, 4096, $true)
        try { $records = @($reader.ReadToEnd() | ConvertFrom-Csv) } finally { $reader.Dispose() }
        if ($records.Count -eq 0) { throw 'Native portable build file records are missing.' }
        foreach ($record in $records) {
            $bytes = 0L
            if (@($record.PSObject.Properties).Count -ne 3 -or -not $record.path -or
                $record.sha256 -cnotmatch '\A[0-9a-f]{64}\z' -or
                $record.bytes -cnotmatch '\A(?:0|[1-9][0-9]{0,18})\z' -or
                -not [long]::TryParse($record.bytes, [ref]$bytes)) {
                throw 'Native portable build file records are malformed.'
            }
            [PSCustomObject]@{ path = [string]$record.path; bytes = $bytes; sha256 = [string]$record.sha256 }
        }
    } finally { $held.Dispose() }
}

if ($Mode -ne 'Standalone' -and ($ExpectedExeSha256 -or $ExpectedRecordsSha256)) {
    throw 'Only the hosted portable runtime proof consumes the build digests.'
}
if ($Mode -in @('BuildStandalone','Standalone')) {
    $repo = 'Kyne0328/rel-ai-chatgpt-web-harness'
    if ($env:GITHUB_ACTIONS -cne 'true' -or $env:RUNNER_ENVIRONMENT -cne 'github-hosted' -or
        $env:RUNNER_OS -cne 'Windows' -or $env:GITHUB_REF -cne 'refs/heads/rust-port' -or
        $env:GITHUB_REPOSITORY -cne $repo -or $env:GITHUB_EVENT_NAME -cne 'push' -or
        $env:GITHUB_WORKFLOW_REF -cne "$repo/.github/workflows/rust-native-desktop-windows-portable.yml@refs/heads/rust-port" -or
        [Threading.Thread]::CurrentThread.GetApartmentState() -ne 'STA') {
        throw 'Standalone smoke requires the disposable first-party Windows push job.'
    }
    $build = $Mode -eq 'BuildStandalone'
    if ($Work -cne (Join-Path $env:RUNNER_TEMP 'relai-native-portable-standalone') -or
        $Payload -cne (Join-Path $env:RUNNER_TEMP 'relai-native-windows-portable-package/payload') -or
        $Output -or $Archive -or
        $Version -cne (Get-Content -LiteralPath (Join-Path $root 'release-manifest.json') -Raw | ConvertFrom-Json).applicationVersion) {
        throw 'The hosted portable proof requires the exact same-job release payload and scratch directory.'
    }
    if ($build) {
        if (Test-Path -LiteralPath $Work) { throw 'A fresh private portable work directory is required.' }
    } else {
        Assert-Directory $Work 'same-job native portable proof directory'
        if (-not $ExpectedExeSha256 -or -not $ExpectedRecordsSha256) {
            throw 'The hosted portable runtime proof requires both verified build digests.'
        }
    }
    $receipt = Join-Path (Split-Path -Parent $Payload) 'sha256.txt'
    Assert-RegularFile $receipt 'same-job package hashes'
    $hashes = [IO.File]::ReadAllLines($receipt)
    if ($hashes.Count -ne 3 -or $hashes[0] -cne (Get-Sha256 (Join-Path $Payload $entryRelative)) -or
        $hashes[1] -cne (Get-Sha256 (Join-Path $Payload $mcpRelative))) {
        throw 'The native release input binaries differ from the inspected payload.'
    }
    # Reuse only the exact named definitions from the installed verifier.
    # Keep the source filename for its repository-relative Computer probe.
    # No top-level installer, uninstaller or upgrade command is evaluated.
    $source = Join-Path $PSScriptRoot 'verify-installed-native-desktop-windows.ps1'
    $tokens = $null
    $errors = $null
    $parser = [Management.Automation.Language.Parser]
    $ast = $parser::ParseFile($source, [ref]$tokens, [ref]$errors)
    if ($errors.Count) { throw 'Could not parse installed native verifier.' }
    $required = @('Convert-ToNsisPath','Write-ResourceCleanupInclude','Assert-ExecutableProductVersion',
        'Assert-Evergreen','Get-RegistrationState','Set-InstalledDesktopFixtureEnvironment',
        'Normalize-InstalledServicePath','Test-InstalledServiceCommand','Get-InstalledServiceChild',
        'Invoke-LocalServiceRequest','Convert-McpResponse','Test-LocalPortClosed','Wait-InstalledServiceStopped',
        'Assert-InstalledNativeService','Get-InstalledEffectOwner','Clear-InstalledClipboardFixture','Assert-InstalledNativeClipboard',
        'Assert-InstalledNativeComputer','Wait-InstalledSetupButton','Assert-PristineServiceCredentials','Test-VisibleName')
    foreach ($name in $required) {
        $fn = @($ast.EndBlock.Statements | Where-Object {
            $_ -is [Management.Automation.Language.FunctionDefinitionAst] -and $_.Name -ceq $name
        })
        if ($fn.Count -ne 1) { throw 'The installed native proof contract changed.' }
        $declaration = $parser::ParseInput($fn[0].Extent.Text, $source, [ref]$tokens, [ref]$errors)
        if ($errors.Count) { throw 'Invalid installed native proof function.' }
        . ($declaration.GetScriptBlock())
    }
    $candidate = Join-Path $Work "Rel.AI-MCP-Portable-$Version.exe"
    $recordsPath = Join-Path $Work 'verified-portable-records.csv'
    Assert-Evergreen
    if ($build) {
        [void](New-Item -ItemType Directory -Path $Work -ErrorAction Stop)
        $compiler = Join-Path ([Environment]::GetEnvironmentVariable('ProgramFiles(x86)')) 'NSIS/makensis.exe'
        $extractor = Join-Path $env:ProgramFiles '7-Zip/7z.exe'
        $sourceRecords = @(New-PortableExe $Payload $candidate $Work $compiler $extractor)
        $candidateHash = Get-Sha256 $candidate
        $sourceRecords | Export-Csv -LiteralPath $recordsPath -NoTypeInformation -Encoding UTF8 -NoClobber
        Write-Host "RELAI_NATIVE_PORTABLE_EXE_VERIFIED=sha256=$candidateHash exact-release-input electron=false"
        return [PSCustomObject]@{ exeSha256 = $candidateHash; recordsSha256 = Get-Sha256 $recordsPath }
    }
    # Only this same job's verified executable and its exact file records cross
    # into the launch step. Deny writes/deletion between the digest and the launch.
    $candidatePin = Open-VerifiedPortableProofInput $candidate $ExpectedExeSha256
    try {
        $sourceRecords = @(Read-VerifiedPortableRecords $recordsPath $ExpectedRecordsSha256)
        . (Join-Path $PSScriptRoot '../test/fixtures/native-installed-windows-portable.ps1')
        Invoke-NativePortableProof $candidate $ExpectedExeSha256 $sourceRecords
    } finally { $candidatePin.Dispose() }
    return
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
