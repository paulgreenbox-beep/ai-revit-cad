[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][string]$DwgResult,
    [Parameter(Mandatory = $true)][string]$DxfResult,
    [Parameter(Mandatory = $true)][string]$MissingLayerDxfResult
)

$ErrorActionPreference = 'Stop'

function Require([bool]$Condition, [string]$Description) {
    if (!$Condition) { throw "Mismatch: $Description" }
}

function ReadViewportFixture([string]$Path, [string]$Format) {
    $result = Get-Content -LiteralPath $Path -Raw | ConvertFrom-Json
    Require ($result.format -eq $Format -and $result.version -eq 'AC1032') 'fixture format and version'
    $layouts = @($result.spaces | Where-Object { $_.kind -eq 'layout' -and $_.name -eq 'Fixture Sheet' })
    Require ($layouts.Count -eq 1) 'unique fixture layout'
    $layout = $layouts[0]
    Require ($layout.plot.paperUnits -eq 1 -and $layout.plot.paperWidth -eq 210 -and $layout.plot.paperHeight -eq 297) 'physical A4 page'

    $viewports = @($layout.entities | Where-Object { $_.kind -eq 'VIEWPORT' })
    Require ($viewports.Count -eq 3) 'three viewport entities'
    $paper, $rectangular, $diagnostic = $viewports
    Require ($paper.handle -ceq $layout.paperViewportHandle -and $paper.geometry.representsPaper) 'system viewport'
    Require (!$rectangular.geometry.representsPaper -and $rectangular.geometry.viewportId -eq 2) 'rectangular viewport identity'
    $rect = $rectangular.geometry
    Require (($rect.center -join ',') -ceq '100,120,0' -and $rect.width -eq 80 -and $rect.height -eq 60) 'paper placement'
    Require (($rect.viewCenter -join ',') -ceq '75,-25,0' -and ($rect.viewTarget -join ',') -ceq '1000,2000,0') 'model view center and target'
    Require (($rect.viewDirection -join ',') -ceq '0,0,1' -and $rect.viewHeight -eq 6000) 'top view direction and height'
    Require ([Math]::Abs($rect.twistAngle - [Math]::PI / 6) -lt 1e-12) 'view twist in radians'
    Require ($rect.status -eq 16384 -and $rect.scaleLocked -and !$rect.nonRectangularClip -and !$rect.viewportOff) 'locked active rectangle flags'
    Require ($rect.activeStatusFromSource -eq $false -and $diagnostic.geometry.activeStatusFromSource -eq $false) 'pinned reader group 68 limitation'

    $clip = $diagnostic.geometry
    Require ($clip.status -eq 196615 -and $clip.perspective -and $clip.frontClip -and $clip.backClip -and $clip.nonRectangularClip -and $clip.viewportOff) 'unsupported viewport flags'
    Require ($clip.frontClipPlane -eq 12 -and $clip.backClipPlane -eq -17) 'clipping planes'
    if ($Format -eq 'dwg') {
        Require ($clip.boundaryReferenceResolved -and $clip.boundaryKind -ceq 'LWPOLYLINE') 'resolved DWG clip boundary'
        Require ($clip.boundaryHandle -cin @($layout.entities | Where-Object kind -eq 'LWPOLYLINE' | ForEach-Object handle)) 'clip boundary belongs to the fixture layout'
    } else {
        Require ($clip.boundaryReferenceResolved -eq $false) 'pinned DXF reader clip boundary limitation'
    }

    return [pscustomobject]@{ Result = $result; Viewport = $rectangular }
}

foreach ($fixture in @((ReadViewportFixture $DwgResult dwg), (ReadViewportFixture $DxfResult dxf))) {
    $layer = $fixture.Result.layers | Where-Object name -ceq 'VP_FROZEN'
    $rect = $fixture.Viewport.geometry
    Require ($rect.frozenLayerReferencesComplete -and ($rect.frozenLayerNames -join ',') -ceq 'VP_FROZEN' -and
        ($rect.frozenLayerHandles -join ',') -ceq $layer.handle) 'resolved frozen layer identity'

    $model = $fixture.Result.spaces | Where-Object kind -eq model
    $dimension = ($model.entities | Where-Object kind -eq 'DIMENSION').geometry
    Require ($dimension.measurement -eq 100 -and $dimension.measurementKind -ceq 'drawing_units') 'raw dimension measurement'
    Require ($dimension.styleSettings.handle -and $dimension.styleHasOverrides -eq $false -and
        $dimension.styleSettings.linearScaleFactor -eq 1 -and $dimension.styleSettings.linearUnitFormat -eq 2 -and
        $dimension.styleSettings.decimalPlaces -eq 2) 'document-backed dimension style settings'
    $text = ($model.entities | Where-Object kind -eq 'TEXT').geometry
    $insert = ($model.entities | Where-Object kind -eq 'INSERT').geometry
    $attribute = $insert.attributes[0].geometry
    Require ($insert.hasSpatialFilter -eq $false) 'INSERT spatial filter state'
    Require ($text.styleHandle -and $attribute.styleHandle -ceq $text.styleHandle -and
        $attribute.font -ceq $text.font -and $attribute.bigFont -ceq $text.bigFont) 'attribute text style and font provenance'
}

$missing = ReadViewportFixture $MissingLayerDxfResult dxf
$rect = $missing.Viewport.geometry
Require ($rect.frozenLayerReferencesComplete -eq $false -and !$rect.frozenLayerHandles.Count -and
    ($rect.unresolvedFrozenLayerHandles -join ',') -ceq 'FFFFE') 'missing frozen layer remains explicit'
Require (@($missing.Result.losses | Where-Object { $_.code -eq 'reader_warning' -and $_.handle -ceq $missing.Viewport.handle }).Count -eq 1) 'missing frozen layer warning is attached to the viewport'

'Verified normalized DWG/DXF viewports, dimension and text styles, and missing frozen-layer control.'
