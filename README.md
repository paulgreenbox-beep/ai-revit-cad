# AI Revit CAD

AI Revit CAD is a standalone Rust and Makepad application for BIM and CAD. A unified document stores model elements, drawings, revisions, and engineering data. The application source is available under the [MIT license](LICENSE). External dependencies retain their own terms. [Third-party notices](THIRD_PARTY_NOTICES.md)

## Modules

| Module | Supported scope |
| --- | --- |
| BIM and 3D Viewer | Levels, grids, walls, openings, slabs, typed object IDs, editing history, versioned project files, 2D and 3D views |
| Drafting and Drawing Sheets | 2D drafting, bounded DXF interchange, layouts, viewports, tables, annotations, and vector PDF in the documented subset |
| DWG | Optional ACadSharp worker for reading, inspecting and importing supported entities. Write support is restricted to explicit workflows and supported dynamic block families. [DWG setup and format limits](docs/CAD_DWG_MIT_001.md) |
| Navisworks | Optional Windows adapter for viewing an external NWD, navigating its tree, selecting geometry and clipping. Uses a separately installed, licensed Navisworks Manage 2022. [Integration](integrations/navisworks/README.md) |
| CAD solids | Experimental analytic primitives and selected parametric operations. The optional exact backend links to a separately installed OCCT SDK |
| GEO and GEO-SLOPE | Experimental borehole, terrain and layer data with bounded queries. Existing dry-ground slope methods apply within their documented domains |
| STRUCTURAL and FOUNDATION | Partial linear-elastic frame and truss analysis, dense model limits, reaction transfer and preliminary rigid-raft contact analysis |

## Build from source

Use Git, a Rust toolchain with Cargo, and PowerShell. The Windows desktop uses the MSVC toolchain. The bootstrap checks out the public Makepad revision `2271c0eb350cedd497c84373f17ad2b0b662cb72` in the repository-local `.deps/makepad`.

```powershell
pwsh -File tools/bootstrap-makepad.ps1
cargo check --locked -p ai_revit_desktop
cargo test --locked -p cad_interop -p drafting_interop -p drawing_sheets -p navisworks_bridge
cargo build --locked -p ai_revit_desktop --bin ai_revit_desktop
cargo run --locked -p ai_revit_desktop -- --no-cad-api
```

Install .NET 10 and configure the optional DWG worker separately. Optional Navisworks, ODA and OCCT installations follow their own licensing and platform requirements. [DWG worker](docs/CAD_DWG_MIT_001.md) · [Navisworks adapter](integrations/navisworks/README.md) · [Solid backend](THIRD_PARTY_NOTICES.md#optional-open-cascade-solid-backend)

This source release is experimental. Its engineering modules are partial and their checks apply to the documented numerical cases. Public builds exclude customer models, local profiles and CAD executables. See the [November development note](docs/DEVELOPMENT_2026-11-28.md) for the distinction between public source checks and local native verification.
