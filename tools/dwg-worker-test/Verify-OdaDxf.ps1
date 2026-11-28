[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][string]$Dxf,
    [Parameter(Mandatory = $true)][string]$Receipt
)

$ErrorActionPreference = 'Stop'
$source = Get-Item -LiteralPath $Dxf
if ($source.Length -gt 2MB) { throw 'The synthetic fixture DXF exceeds 2 MiB.' }
if (Test-Path -LiteralPath $Receipt) { throw 'The receipt already exists.' }
$lines = [IO.File]::ReadAllLines($source.FullName)
if ($lines.Count % 2) { throw 'Malformed DXF group pairs.' }
$records = [Collections.Generic.List[object]]::new()
$section = ''
$current = $null
$units = $null
for ($i = 0; $i -lt $lines.Count; $i += 2) {
    $code = [int]$lines[$i].Trim()
    $value = $lines[$i + 1].Trim()
    if ($code -eq 0) {
        if ($value -eq 'SECTION') { $section = $lines[$i + 3].Trim() }
        $current = [pscustomobject]@{
            Section = $section
            Kind = $value
            Groups = [Collections.Generic.Dictionary[int,Collections.Generic.List[string]]]::new()
        }
        $records.Add($current)
        continue
    }
    if ($section -eq 'HEADER' -and $code -eq 9 -and $value -eq '$INSUNITS') {
        if ([int]$lines[$i + 2].Trim() -ne 70) { throw 'Wrong INSUNITS group.' }
        $units = [int]$lines[$i + 3].Trim()
    }
    if ($null -ne $current) {
        if (!$current.Groups.ContainsKey($code)) {
            $current.Groups.Add($code, [Collections.Generic.List[string]]::new())
        }
        $current.Groups[$code].Add($value)
    }
}

$verified = [Collections.Generic.List[string]]::new()
function Require([bool]$Condition, [string]$Description) {
    if (!$Condition) { throw "Mismatch: $Description" }
    $verified.Add($Description)
}
function Single([object[]]$Candidates, [string]$Description) {
    if ($Candidates.Count -ne 1) { throw "Expected one $Description, got $($Candidates.Count)." }
    return $Candidates[0]
}
function Values($Record, [int]$Code) {
    if (!$Record.Groups.ContainsKey($Code)) { throw "Missing DXF group $Code on $($Record.Kind)." }
    return ,$Record.Groups[$Code].ToArray()
}
function Near($Record, [int]$Code, [double[]]$Expected, [string]$Description) {
    $values = Values $Record $Code
    if ($values.Count -ne $Expected.Count) { throw "Wrong group count: $Description" }
    for ($j = 0; $j -lt $values.Count; $j++) {
        $actual = [double]::Parse($values[$j], [Globalization.CultureInfo]::InvariantCulture)
        if (![double]::IsFinite($actual) -or [Math]::Abs($actual - $Expected[$j]) -gt 1e-8) {
            throw "Wrong coordinate/value for $Description. Expected $($Expected[$j]), got $actual."
        }
    }
    $verified.Add($Description)
}
function Entity([string]$Kind) {
    Single @($records | Where-Object { $_.Section -eq 'ENTITIES' -and $_.Kind -eq $Kind }) "model-space $Kind"
}

Require ($units -eq 4) 'INSUNITS millimetres'
$line = Entity 'LINE'
Near $line 10 @(12) 'line start X'
Near $line 20 @(34) 'line start Y'
Near $line 11 @(130) 'line end X'
Near $line 21 @(150) 'line end Y'
$circle = Entity 'CIRCLE'
Near $circle 10 @(245) 'circle centre X'
Near $circle 20 @(85) 'circle centre Y'
Near $circle 40 @(17) 'circle radius'
$arc = Entity 'ARC'
Near $arc 10 @(311) 'arc centre X'
Near $arc 20 @(120) 'arc centre Y'
Near $arc 40 @(23) 'arc radius'
Near $arc 50 @(30) 'arc start 30 degrees'
Near $arc 51 @(150) 'arc end 150 degrees'
$polyline = Entity 'LWPOLYLINE'
Near $polyline 90 @(3) 'polyline vertex count'
Require (([int](Values $polyline 70)[0] -band 1) -eq 1) 'polyline closed'
Near $polyline 10 @(400,450,420) 'polyline vertices X'
Near $polyline 20 @(100,100,130) 'polyline vertices Y'
Near $polyline 42 @(0.25) 'polyline bulge'
$text = Entity 'TEXT'
Require ((Values $text 1)[0] -ceq 'CAD MIT FIXTURE') 'text value'
Near $text 40 @(8) 'text height'

$block = Single @($records | Where-Object {
    $_.Section -eq 'BLOCKS' -and $_.Kind -eq 'BLOCK' -and (Values $_ 2)[0] -ceq 'AICAD_FASTENER'
}) 'fastening block'
Near $block 10 @(3) 'block base X'
Near $block 20 @(7) 'block base Y'
$insert = Entity 'INSERT'
Require ((Values $insert 2)[0] -ceq 'AICAD_FASTENER') 'insert block reference'
Near $insert 10 @(500) 'insert position X'
Near $insert 20 @(600) 'insert position Y'
Near $insert 41 @(2) 'insert scale X'
Near $insert 42 @(3) 'insert scale Y'
Near $insert 50 @(45) 'insert rotation'
$attribute = Entity 'ATTRIB'
Require ((Values $attribute 1)[0] -ceq 'FASTENER-017') 'attribute value'
Require ((Values $attribute 2)[0] -ceq 'PART_NO') 'attribute tag'
Require ((Values $attribute 330)[0] -ceq (Values $insert 5)[0]) 'attribute owner handle'
$dimension = Entity 'DIMENSION'
Require ((Values $dimension 1)[0] -ceq 'M<>mm') 'dimension display template'
Near $dimension 13 @(30) 'dimension first point X'
Near $dimension 23 @(70) 'dimension first point Y'
Near $dimension 14 @(130) 'dimension second point X'
Near $dimension 24 @(70) 'dimension second point Y'
Near $dimension 42 @(100) 'dimension length 100 mm'
$hatch = Entity 'HATCH'
Require ((Values $hatch 2)[0] -ceq 'SOLID') 'solid hatch'
Near $hatch 91 @(1) 'hatch boundary count'
Near $hatch 93 @(4) 'hatch boundary edge count'
Near $hatch 10 @(0,650,670,670,650) 'hatch edge start X'
Near $hatch 20 @(0,700,700,720,720) 'hatch edge start Y'
Near $hatch 11 @(670,670,650,650) 'hatch edge end X'
Near $hatch 21 @(700,720,720,700) 'hatch edge end Y'
$layout = Single @($records | Where-Object {
    $_.Section -eq 'OBJECTS' -and $_.Kind -eq 'LAYOUT' -and 'Fixture Sheet' -cin (Values $_ 1)
}) 'named sheet'
$layoutBlockHandle = (Values $layout 330)[-1]
$layoutLine = Single @($records | Where-Object {
    $_.Section -eq 'BLOCKS' -and $_.Kind -eq 'LINE' -and (Values $_ 330)[0] -ceq $layoutBlockHandle
}) 'sheet line owned by the associated block'
Near $layoutLine 10 @(21) 'sheet line start X'
Near $layoutLine 20 @(26) 'sheet line start Y'
Near $layoutLine 11 @(93) 'sheet line end X'
Near $layoutLine 21 @(106) 'sheet line end Y'

$report = [ordered]@{
    status = 'PASS'
    scope = 'ACadSharp synthetic DWG writer, independently converted to DXF by ODA'
    dxfSha256 = (Get-FileHash -LiteralPath $source.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
    tolerance = 1e-8
    checks = $verified
}
$stream = [IO.File]::Open($Receipt, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write, [IO.FileShare]::None)
try {
    $writer = [IO.StreamWriter]::new($stream)
    try { $writer.WriteLine(($report | ConvertTo-Json -Depth 4)) } finally { $writer.Dispose() }
} finally { $stream.Dispose() }
"Verified $($verified.Count) raw DXF assertions."
