param(
    [Parameter(Mandatory = $true, Position = 0)]
    [ValidateSet('cargo', 'node', 'python', 'native-nsis-stock-upgrade')]
    [string] $FixtureProgram,
    [Parameter(Position = 1, ValueFromRemainingArguments = $true)]
    [string[]] $FixtureArguments
)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false

$nativeUpgrade = $FixtureProgram -eq 'native-nsis-stock-upgrade'
if ($nativeUpgrade) {
    $repo = 'Kyne0328/rel-ai-chatgpt-web-harness'
    $workflow = "$repo/.github/workflows/rust-native-desktop-windows-upgrade.yml@refs/heads/rust-port"
    if ($PSBoundParameters.ContainsKey('FixtureArguments') -or
        $env:GITHUB_ACTIONS -cne 'true' -or $env:RUNNER_ENVIRONMENT -cne 'github-hosted' -or $env:RUNNER_OS -cne 'Windows' -or
        $env:GITHUB_REPOSITORY -cne $repo -or $env:GITHUB_REF -cne 'refs/heads/rust-port' -or
        $env:GITHUB_WORKFLOW_REF -cne $workflow -or $env:GITHUB_EVENT_NAME -cnotin @('push', 'workflow_dispatch') -or
        $env:RELAI_STOCK_PROOF_TAG -cne '1.3.0' -or [string]::IsNullOrWhiteSpace($env:RUNNER_TEMP) -or
        (Test-Path Env:REL_AI_RELEASE_ROOT) -or (Test-Path Env:TAURI_CONFIG)) {
        throw 'Native NSIS default-owner preparation requires the exact hosted stock 1.3.0 fixture.'
    }
}

# Hosted elevated Windows runners can default new objects to Administrators.
# Model a normal desktop user only for the isolated fixture program. Neither
# host settings, group membership, privileges, nor existing ACLs change.
$identity = [System.Security.Principal.WindowsIdentity]::GetCurrent()
$creationOwner = 'token-user'
try {
    $expectedUser = $identity.User
    if (-not $expectedUser.Equals($identity.Owner)) {
        if ($nativeUpgrade) {
            if ($null -eq $identity.Owner -or -not $identity.Owner.IsWellKnown(
                [System.Security.Principal.WellKnownSidType]::BuiltinAdministratorsSid)) {
                throw 'The hosted NSIS fixture has an unexpected default-owner category.'
            }
            $creationOwner = 'administrators'
        }
        Add-Type -TypeDefinition @'
using System;
using System.ComponentModel;
using System.Runtime.InteropServices;
using System.Security.Principal;

public static class RelAiFixtureOwner {
    [DllImport("kernel32.dll")] static extern IntPtr GetCurrentProcess();
    [DllImport("kernel32.dll")] static extern bool CloseHandle(IntPtr handle);
    [DllImport("advapi32.dll", SetLastError = true)]
    static extern bool OpenProcessToken(IntPtr process, uint access, out IntPtr token);
    [DllImport("advapi32.dll", SetLastError = true)]
    static extern bool SetTokenInformation(IntPtr token, int type, ref IntPtr owner, int length);

    public static void Apply(SecurityIdentifier user) {
        byte[] sid = new byte[user.BinaryLength];
        user.GetBinaryForm(sid, 0);
        var pinned = GCHandle.Alloc(sid, GCHandleType.Pinned);
        try {
            IntPtr token;
            if (!OpenProcessToken(GetCurrentProcess(), 0x80, out token))
                throw new Win32Exception(Marshal.GetLastWin32Error());
            try {
                IntPtr owner = pinned.AddrOfPinnedObject();
                if (!SetTokenInformation(token, 4, ref owner, IntPtr.Size))
                    throw new Win32Exception(Marshal.GetLastWin32Error());
            } finally { CloseHandle(token); }
        } finally { pinned.Free(); }
    }
}
'@
        [RelAiFixtureOwner]::Apply($expectedUser)
    }
} finally {
    $identity.Dispose()
}
$verified = [System.Security.Principal.WindowsIdentity]::GetCurrent()
try {
    if (-not $verified.User.Equals($expectedUser) -or -not $verified.User.Equals($verified.Owner)) {
        throw 'The isolated Windows process does not create fixture files as the same user.'
    }
    if (-not $nativeUpgrade) { $sid = $verified.User.Value }
} finally {
    $verified.Dispose()
}

if ($nativeUpgrade) {
    # Match normal per-user creation without changing privilege, group
    # membership or existing objects. Use the ordinary installer and exact
    # handoff; only this short-lived hosted PowerShell's TokenOwner changes.
    Write-Host "RELAI_WINDOWS_NSIS_FIXTURE_CREATION=prior=$creationOwner current=token-user same-user no-file-reowner"
    $target = Join-Path $env:RUNNER_TEMP 'relai-upgrade-target'
    $work = Join-Path $env:RUNNER_TEMP 'relai-windows-upgrade-proof'
    & (Join-Path $PSScriptRoot 'verify-installed-native-desktop-windows.ps1') -Mode InstalledUpgrade -ReleaseInput `
        -Binary (Join-Path $target 'release/relai-desktop.exe') `
        -McpBinary (Join-Path $target 'x86_64-pc-windows-msvc/release/relai-mcp.exe') `
        -Work $work -StockReleaseTag '1.3.0' -VerifyStagedMcpDiscovery
    exit 0
}

# Runner TEMP may also have inherited write rights for unrelated Users.
# Remove inheritance only on a newly created fixture directory, never TEMP itself.
$fixture = [System.IO.Directory]::CreateTempSubdirectory('relai-owned-config-')
try {
    $icacls = Join-Path $env:SystemRoot 'System32/icacls.exe'
    & $icacls $fixture.FullName '/inheritance:r' '/grant:r' "*${sid}:(OI)(CI)F" | Out-Null
    if ($LASTEXITCODE -ne 0) { throw 'Could not isolate the new Windows fixture ACL.' }
    $env:TMP = $fixture.FullName
    $env:TEMP = $fixture.FullName
    $env:TMPDIR = $fixture.FullName
    & $FixtureProgram @FixtureArguments
    $result = $LASTEXITCODE
} finally {
    $fixture.Delete($true)
}
exit $result
