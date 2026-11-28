# AI Revit CAD development update — 28 November 2026

This draft publishes source for the November standalone CAD update. It follows the existing public Git history. The internal integration snapshot used for the source transfer is `3abcb2ee287e0a2f6545ae3c53b37104ceea2e89`. Public build inputs use documented repository-relative paths.

## Changes

- DWG UI controllers and layout operations are grouped under `crates/desktop/src/cad_2d/dwg`. Typed DWG projection, import and edit adapters live in `crates/cad_interop/src/dwg`. The common Document, editing history, drawing-sheet model and DXF backend retain their own boundaries.
- The optional Navisworks process and protocol are in `integrations/navisworks`. The integration includes tree navigation, search, isolation, clipping and verified coordinate picking within the supported views. The main Viewer remains independent.
- November DWG work expanded text and table readback, paper-space rendering and editing of selected dynamic block families. Local CAD work also tested drawing layouts in landscape and portrait. The tested table editing service binds to the supported landscape frame states.
- The source release carries original SIL OFL notices for two UI/PDF fonts and the MIT notice for ACadSharp. Third-party CAD SDKs are obtained separately. [Third-party notices](../THIRD_PARTY_NOTICES.md)

## Verification scope

The local integration passed 148 CAD, DXF and sheet tests, three dynamic DWG save-and-reread tests, two bridge tests and Rust desktop type checking. The optional standalone Navisworks worker was exercised with a licensed Autodesk installation. Native DWG opening and reopen scenarios were tested on a distinct, earlier desktop candidate. The combined local desktop executable did not link within the available disk space, so its native acceptance remains open.

The public Makepad revision remains the upstream build input. Two locally modified D3D11 source files used by the internal integration are outside this publication. Public API, native desktop, GPU and engineering claims are limited to the specific checks recorded for their source and dependency set.

On the publication checkout with the clean public Makepad pin, the locked Cargo graph resolved and `cargo check` passed for the Windows desktop. The checks passed 150 CAD, DXF, sheet and bridge unit tests and 12 synthetic reaction-ledger regression tests. Three real-DWG tests require local fixtures and are ignored in the ordinary public test command. The separately built .NET DWG worker passed locked restore and compilation. The publication check did not produce a release desktop executable or exercise native MSS.
