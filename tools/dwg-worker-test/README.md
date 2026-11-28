# Synthetic DWG export verification

This tool creates a synthetic AC1032 DWG in a dedicated output directory. The test uses the same locked ACadSharp package as the read worker. It accepts a directory and has no drawing input. It opens its single output with `CreateNew`.

1. Build `AiRevit.DwgExportFixture.csproj` with the .NET 10 SDK and the package lock. Create separate empty `dwg` and `dxf` directories.
2. Run the built `AiRevit.DwgExportFixture.dll` with the absolute `dwg` directory path. The file is named `synthetic-mit-export.dwg`.
3. For the optional independent comparison, run a separately installed ODA File Converter 27.9 with arguments `<dwg-directory> <dxf-directory> ACAD2018 DXF 0 0 synthetic-mit-export.dwg`. Use only the synthetic file in these directories.
4. Run `Verify-OdaDxf.ps1 -Dxf <dxf-directory>/synthetic-mit-export.dxf -Receipt <new-receipt-path>` with PowerShell. The script checks raw DXF groups against authored values, using neither ACadSharp nor the AI Revit importer.

The assertions cover model and layout records, length units, line and curve geometry, a closed polyline with a bulge, block placement and attribute ownership, text, an aligned dimension, and a solid hatch boundary. ODA is a local verification tool for this fixture. It is not required by the worker. These checks establish only the synthetic export subset. AI Revit's ACadSharp reader does not enable editing or writing source DWGs.

## Viewport projection fixture

Pass `viewport-dwg` or `viewport-dxf` after the absolute output directory to generate `synthetic-viewport.dwg` or `synthetic-viewport.dxf`. The named A4 layout has a system viewport, a twisted top-view rectangle with one frozen layer, and an inactive perspective viewport with clipping planes and a polygon boundary.

Read both files with the production worker in separate staged jobs. Make a third job with a copy of the synthetic DXF whose viewport group `331` reference to the `VP_FROZEN` layer is replaced with `FFFFE`. Run `Verify-ViewportProjection.ps1 -DwgResult <result.json> -DxfResult <result.json> -MissingLayerDxfResult <result.json>` on the three worker outputs. The pinned reader leaves the active/stacking value at its default and does not resolve the DXF clip boundary in this fixture. The DWG path resolves the boundary and the worker records the unresolved frozen-layer handle on the modified DXF.
