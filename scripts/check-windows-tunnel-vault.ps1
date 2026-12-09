# Windows CI only: the stock bundled backend from this checkout, and a fresh
# Electron profile on an ephemeral hosted runner. No live service or credentials.
param([Parameter(Mandatory=$true)][string]$Backend)
$ErrorActionPreference = 'Stop'
if ($env:CI -ne 'true' -or -not $env:RUNNER_TEMP -or -not [IO.Path]::IsPathFullyQualified($Backend)) {
  throw 'An isolated Windows CI runner and compiled backend are required.'
}
$Repo = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$Original = Join-Path $Repo 'electron/node_modules/electron/dist'
$Root = Join-Path $env:RUNNER_TEMP ('relai-vault-' + [Guid]::NewGuid().ToString('n'))
$null = New-Item -ItemType Directory $Root
try {
  $Dist = Join-Path $Root 'runtime'
  Copy-Item $Original $Dist -Recurse
  $Resource = Join-Path $Dist 'resources/bin/relai-native/desktop-backend'
  $null = New-Item -ItemType Directory $Resource
  Copy-Item $Backend (Join-Path $Resource 'relai-mcp.exe')
  $env:RELAI_TUNNEL_VAULT_CI_FIXTURE = $Root
  $HomeDir = Join-Path $Root 'chrome'
  $null = New-Item -ItemType Directory $HomeDir
  $Cmd = Join-Path $Dist 'electron.exe'
  # An Electron subsystem executable needs an explicitly joined process on Win32.
  $argv = @("`"--user-data-dir=$HomeDir`"", '--disable-gpu', "`"$(Join-Path $Repo 'electron/scripts/windows-tunnel-vault-fixture.js')`"")
  $p=Start-Process -FilePath $Cmd -ArgumentList $argv -PassThru -NoNewWindow
  $timedOut = -not $p.WaitForExit(120000)
  if ($timedOut) { $p.Kill($true); $p.WaitForExit() }
  # Fixed empty phase markers only; never print profile records or captured process data.
  $phase = 'not-entered'
  foreach ($name in 'entered','ready','passed') {
    if (Test-Path -LiteralPath (Join-Path $Root "phase-$name") -PathType Leaf) { $phase = $name }
  }
  if ($timedOut) { throw "Windows tunnel vault fixture timed out (phase: $phase)." }
  if ($p.ExitCode -ne 0 -or $phase -ne 'passed') {
    throw "Windows tunnel vault fixture did not pass (phase: $phase, exit: $($p.ExitCode))."
  }
  $oldDebug = $env:NODE_DEBUG
  try {
    $env:NODE_DEBUG = 'child_process'
    Push-Location $Repo
    try {
      $probe = @'
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { randomBytes } from 'node:crypto';
import { debuglog } from 'node:util';
import {createTunnelCredentialStore} from './electron/tunnel-credentials.js';
assert.ok(debuglog('child_process').enabled);
const root=process.env.RELAI_TUNNEL_VAULT_CI_FIXTURE;
const stateDir=path.join(root,'debug-blocked');
process.resourcesPath=path.join(root,'runtime','resources');
const denied=()=>{throw new Error('unreachable legacy storage');};
const store=createTunnelCredentialStore({stateDir,nativeWindows:true,safeStorage:{
  isEncryptionAvailable:denied,encryptString:denied,decryptString:denied}});
assert.throws(()=>store.setApiKey(randomBytes(48).toString('hex')),/Windows tunnel credential unavailable/);
assert.ok(!fs.existsSync(stateDir),'debug mode must fail before creating a profile or spawning');
'@
      node --input-type=module -e $probe
      if ($LASTEXITCODE -ne 0) { throw 'Credential debug guard did not pass.' }
    } finally { Pop-Location }
  } finally { $env:NODE_DEBUG=$oldDebug }
} finally {
  Remove-Item Env:RELAI_TUNNEL_VAULT_CI_FIXTURE -ErrorAction SilentlyContinue
  Remove-Item -LiteralPath $Root -Force -Recurse
}
