param(
    [Parameter(Mandatory)][string]$OutputDirectory,
    [string]$AutodeskRoot = 'C:\Program Files\Autodesk\AutoCAD 2022'
)

$ErrorActionPreference = 'Stop'
$source = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot 'PortraitTable.cs')).Path
$autodesk = (Resolve-Path -LiteralPath $AutodeskRoot).Path
$output = (Resolve-Path -LiteralPath $OutputDirectory).Path
$plugin = Join-Path $output 'PortraitTable.dll'
if (Test-Path -LiteralPath $plugin) { throw 'Choose a build directory without PortraitTable.dll.' }

$compiler = Join-Path $env:WINDIR 'Microsoft.NET\Framework64\v4.0.30319\csc.exe'
$references = @('accoremgd.dll', 'acdbmgd.dll') | ForEach-Object {
    '/reference:' + (Resolve-Path -LiteralPath (Join-Path $autodesk $_)).Path
}
& $compiler /nologo /target:library /platform:x64 /codepage:65001 /reference:System.Runtime.Serialization.dll ("/out:$plugin") @references $source
if ($LASTEXITCODE -ne 0) { throw "Portrait writer compilation failed ($LASTEXITCODE)." }

Get-FileHash -LiteralPath $source, $plugin, (Join-Path $autodesk 'accoreconsole.exe') -Algorithm SHA256
