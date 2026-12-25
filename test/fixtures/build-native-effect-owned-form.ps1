param([Parameter(Mandatory=$true)][string] $OutputPath)
$ErrorActionPreference = 'Stop'
$source = Join-Path $PSScriptRoot 'native-effect-owned-form.cs'
if (-not (Test-Path -LiteralPath $source -PathType Leaf)) {
    throw 'The owned native fixture source was not found.'
}
Add-Type -Path $source -OutputAssembly $OutputPath -OutputType WindowsApplication `
    -ReferencedAssemblies 'System.Windows.Forms', 'System.Drawing' -ErrorAction Stop
if (-not (Test-Path -LiteralPath $OutputPath -PathType Leaf)) {
    throw 'The owned native fixture executable was not compiled.'
}
