param(
    [Parameter(Mandatory = $true, Position = 0)]
    [ValidateSet('cargo', 'node', 'python')]
    [string] $FixtureProgram,
    [Parameter(Position = 1, ValueFromRemainingArguments = $true)]
    [string[]] $FixtureArguments
)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false

# Hosted elevated Windows runners can default new objects to Administrators.
# Model a normal desktop user only for the isolated fixture program. Neither
# host settings, group membership, privileges, nor existing ACLs change.
$identity = [System.Security.Principal.WindowsIdentity]::GetCurrent()
try {
    if (-not $identity.User.Equals($identity.Owner)) {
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
        [RelAiFixtureOwner]::Apply($identity.User)
    }
} finally {
    $identity.Dispose()
}
$verified = [System.Security.Principal.WindowsIdentity]::GetCurrent()
try {
    if (-not $verified.User.Equals($verified.Owner)) {
        throw 'The isolated Windows process does not create user-owned fixture files.'
    }
    $sid = $verified.User.Value
} finally {
    $verified.Dispose()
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
