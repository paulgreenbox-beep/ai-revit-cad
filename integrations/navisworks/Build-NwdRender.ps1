param(
    [Parameter(Mandatory)]
    [string]$OutputDirectory
)

$ErrorActionPreference = 'Stop'
if ([Environment]::OSVersion.Platform -ne [PlatformID]::Win32NT) {
    throw 'API_UNAVAILABLE: The Navisworks adapter builds on Windows.'
}

$runtime = 'C:\Program Files\Autodesk\Navisworks Manage 2022'
if (-not (Test-Path -LiteralPath $runtime -PathType Container)) {
    $autodesk = Split-Path -Parent $runtime
    $another = Get-ChildItem -LiteralPath $autodesk -Directory -Filter 'Navisworks Manage *' -ErrorAction SilentlyContinue |
        Where-Object { Test-Path -LiteralPath (Join-Path $_.FullName 'Autodesk.Navisworks.Api.dll') }
    if ($another) {
        throw 'UNSUPPORTED_VERSION: The adapter requires Navisworks Manage 2022.'
    }
    throw 'NOT_INSTALLED: The supported local Navisworks Manage 2022 installation was not found.'
}

$references = @(
    'Autodesk.Navisworks.Api.dll'
    'Autodesk.Navisworks.Controls.dll'
    'Autodesk.Navisworks.ComApi.dll'
    'Autodesk.Navisworks.Interop.ComApi.dll'
    'Autodesk.Navisworks.Resolver.dll'
)
foreach ($reference in $references) {
    $path = Join-Path $runtime $reference
    if (-not (Test-Path -LiteralPath $path -PathType Leaf)) {
        throw "API_UNAVAILABLE: Required local Autodesk component is missing: $reference"
    }
}
$api = Get-Item -LiteralPath (Join-Path $runtime $references[0])
if ($api.VersionInfo.FileMajorPart -ne 19) {
    throw 'UNSUPPORTED_VERSION: The local Navisworks API must have major version 19.'
}

$compiler = Join-Path $env:SystemRoot 'Microsoft.NET\Framework64\v4.0.30319\csc.exe'
if (-not (Test-Path -LiteralPath $compiler -PathType Leaf)) {
    throw 'API_UNAVAILABLE: The Windows .NET Framework x64 C# compiler was not found.'
}

$destination = [IO.Path]::GetFullPath($OutputDirectory)
if (-not (Test-Path -LiteralPath $destination)) {
    New-Item -ItemType Directory -Path $destination | Out-Null
}
$result = Join-Path $destination 'NwdRender.exe'
if (Test-Path -LiteralPath $result) {
    throw "Choose a new output. Existing worker at $result."
}

$sources = @(
    'NwdRender.cs'
    'NwdModelTree.cs'
    'NwdSectionBox.cs'
    'NwdTrayData.cs'
    'NwdTrayPicker.cs'
) | ForEach-Object { Join-Path $PSScriptRoot $_ }
$compilerArguments = @(
    '/nologo'
    '/target:exe'
    '/platform:x64'
    '/optimize+'
    '/codepage:65001'
    "/out:$result"
    '/reference:System.Drawing.dll'
    '/reference:System.Windows.Forms.dll'
    '/reference:System.Web.Extensions.dll'
)
$compilerArguments += $references | ForEach-Object { '/reference:' + (Join-Path $runtime $_) }
$compilerArguments += $sources
& $compiler @compilerArguments
if ($LASTEXITCODE -ne 0 -or -not (Test-Path -LiteralPath $result -PathType Leaf)) {
    throw "NwdRender build did not produce a worker. Compiler exit code $LASTEXITCODE."
}

$hash = Get-FileHash -LiteralPath $result -Algorithm SHA256
[pscustomobject]@{
    path = $hash.Path
    sha256 = $hash.Hash.ToLowerInvariant()
    sdk_product_version = $api.VersionInfo.ProductVersion
}
