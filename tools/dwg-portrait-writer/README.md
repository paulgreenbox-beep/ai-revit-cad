# Optional native DWG writer for portrait NX sheets

On Windows the desktop can edit one literal cell of a qualified A4‑V sheet in a copy. The qualification covers the physical 210 × 297 mm layout, Paper Space 1491, table 1890 or 1894 and a 7 × 5 grid. The destination must be next to the source DWG and its four relative signature references. Landscape editing continues to use its existing writer.

This component uses a separately installed and licensed AutoCAD 2022 Core Console. The repository contains the adapter code, while the operator provides the SDK and executable. The adapter does not install an SDK, choose a license or bind external signatures into the drawing.

1. Compile the plugin with `Build-PortraitTable.ps1 -OutputDirectory <existing isolated output directory>`. Record the SHA‑256 of the compiler output and the licensed `accoreconsole.exe`.
2. Place a runtime JSON file in a task-owned directory with a dedicated profile directory beside it. Create an isolated profile key beginning with `AICADPORTRAIT_` followed by a new 32-character lowercase hexadecimal value.
3. Bind the writer script and runtime JSON by SHA‑256 using the variables `AI_CAD_DWG_PORTRAIT_WRITER`, `AI_CAD_DWG_PORTRAIT_WRITER_SHA256`, `AI_CAD_DWG_PORTRAIT_RUNTIME` and `AI_CAD_DWG_PORTRAIT_RUNTIME_SHA256`. The desktop's common pinned frame Python runtime must be Python 3.11 or newer.

The runtime JSON has schema 1 with the fields `core`, `core_sha256`, `plugin`, `plugin_sha256`, `profile` and `profile_key`. Paths are absolute, local and free of reparse points. The dedicated AutoCAD profile admits the pinned plugin only during the load command and restores the previous trusted path immediately with secure loading enabled. A missing license, inadmissible profile or unknown DWG structure fails without publishing a copy. The desktop bounds the writer process and its descendants with its existing job and deadline.

The directory containing the pinned runtime and isolated profile also holds
private, temporary drawing copies. Choose a short owned path on the same
volume as the destination DWG. The verified output is moved without replacing
an existing file. Hex SHA‑256 pins accept either letter case.

The writer edits a private drawing copy and then opens the resulting DWG in another Core Console process. The verifier checks all 35 cells, the table identity, style and geometry, surrounding handles and geometry, frame state, visible logo, anchors, leaders, dimensions and four resolved external references. The source DWG and signature assets are rehashed before publication. The desktop then validates the writer receipt and moves the verified DWG to the selected new path. This contract covers the qualified portrait templates and a single edit per save. Support for arbitrary AutoCAD tables and change of frame orientation require their own verified path.
