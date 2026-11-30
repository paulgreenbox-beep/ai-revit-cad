# AI CAD — Experimental

AI CAD is a standalone public Rust and Makepad BIM/CAD repository. Its root is the Cargo workspace for the application; the project no longer depends on a neighboring Rust Makepad Toolkit checkout.

The application source is MIT licensed. Third-party components retain their own licenses; see [LICENSE](LICENSE) and [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md). This is an experimental source distribution, not a certified engineering product.

New project copies use the `*.ai-cad.json` extension. The reader accepts existing
project identity and validates its original schema and declared features before
normalizing it. The first save of a migrated project creates a new
`*.ai-cad.json` file at a vacant path. The renamed desktop and engineering
tools use the `AI_CAD_*` environment
variables documented below. Existing deployment profiles should be updated only
when they are switched over to the new executable.

## Modules and status

| Module | Available source surface | Status |
|---|---|---|
| BIM / Document | Levels, grids, walls, openings, slabs, project history, typed IDs, versioned Save/Open | Prototype; tests cover supported contracts |
| 2D CAD / Drafting | Analytic entities, endpoint/intersection/midpoint/center snaps, Copy/Rotate/Mirror/Trim/Extend/Offset, associative aligned dimensions and shared history | Experimental; supported target types are bounded |
| Parametric Solid CAD | Sketch-linked polygon extrusion, Box/Sphere/Cylinder, reference-based Boolean Difference, parameter editing, native10 history and Save/Open | Experimental; real OCCT BRep requires the optional `solid-occt` build below; mesh remains a display derivative |
| Drawing Sheets | Reference-only paper-space sheets, typed viewports, physical scales, common Document/history and deterministic vector PDF | Experimental; ASCII PDF font, linked BIM projection and native acceptance remain limited; see [sheets and DWG](docs/CAD_DWG_SHEETS.md) |
| CAD Interop | [ACadSharp DWG/DXF inspection and 2D import](docs/CAD_DWG_MIT_001.md), loss reporting, bounded writes and a separate opt-in external converter | Experimental; write support depends on the document, operation and configured writer |
| Navisworks | [Local NWD viewing, tree, picking and section box](integrations/navisworks/README.md) | Optional Windows worker using a separately installed and licensed Navisworks Manage 2022 |
| Viewer / Geometry | Scene/camera, picking, mesh quantities, supported collision and section geometry | Experimental; private project assets excluded |
| Headless Direct CAD | Typed Document transactions, CPU indexed triangle-mesh clash checks, orthographic/perspective PNG, object-ID maps and diagnostic SVG | Experimental; isolated CLI, explicit geometric scope and source binding; see [Direct Render](docs/AI_CAD_DIRECT_RENDER.md) |
| GEO | Boreholes, intervals, IGE/material provenance, bounded TIN, geological sections and spatial queries | Partial; synthetic fixtures and limited interpolation, not site approval |
| GEO-SLOPE | Existing planar/circular dry-ground methods, Fellenius/Bishop and bounded critical search | Experimental / Partial; method-specific physical limits remain |
| STRUCTURAL | Bounded linear-elastic truss/frame core, typed loads, reactions, parameterized multi-section steel geometry | Partial; dense limits remain 64 nodes / 128 members; no full material-specific code compliance |
| FOUNDATION | Existing rigid raft / compression-only contact, explicit assumed bedding stiffness, source-bound reactions and ground context | Partial; spring displacements are preliminary estimates |
| Native UI / automation | Makepad 2D/3D source; manual app input | Experimental; source/build checks do not establish native acceptance |

Normative ULS bearing capacity, code-verified layered settlement, reinforcement, punching, groundwater/pore pressure, piles and a complete building safety check are **not** declared implemented. A positive numerical result is not engineering approval. Synthetic geology is explicitly marked and does not represent a real site. Mesh colors and visual triangles are not the source of calculation data.

## Native UI and GPU limits

### Optional exact-solid build (Windows)

The default build preserves CAD recipes and history but reports the exact
backend as unavailable. To enable real solids, obtain an OCCT development SDK
separately. The tested development configuration is official
[OCCT 8.0.1](https://github.com/Open-Cascade-SAS/OCCT/releases/tag/V8.0.1),
Windows/MSVC, dynamic linkage, with its matching TBB and jemalloc runtime.
Do not mix SDK headers, import libraries and DLL versions. SDK and runtime
files are excluded from this repository; retain their original licenses and
notices as described in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).

After the ordinary pinned Makepad SDK setup, configure process-local paths:

```powershell
$env:SOLID_CORE_OCCT_ROOT = 'C:\path\to\opencascade-8.0.1-vc14-64'
$env:SOLID_CORE_OCCT_LINK_KIND = 'dylib'
$env:PATH = "$env:SOLID_CORE_OCCT_ROOT\win64\vc14\bin;C:\path\to\tbb\bin;C:\path\to\jemalloc\bin;$env:PATH"
cargo run --locked -p ai_cad_desktop --bin ai_cad_desktop --features solid-occt
```

The 3D solid panel creates and edits Core-owned features. Capture a selected
straight closed 2D polyline to make a linked extrusion; select explicit base
and tool feature IDs for subtraction. Successful differences hide consumed
operand meshes while retaining editable source features. All project data
uses the common Save/Open and Undo/Redo actions. Closed-ring positional corner
dimension anchors are unsupported; lost dimension references show an orphan
status rather than an old measurement. Revolution, union/intersection, split,
STEP export, general solid transforms/gizmos and material design remain future
work. Neither native UI acceptance nor engineering approval follows from
these source capabilities; each needs its own recorded evidence.

The public distribution does not provide the private Windows UI Automation action hooks used by local development tooling. UIA fixture modes are rejected; manual Makepad input remains available. Native, Remote and Linux GUI acceptance must be established separately.

Raw D3D11 device/texture access, GPU selection policy, viewport GPU export and native GPU profiling depend on hooks absent from the pinned public SDK. Those operations report **UNSUPPORTED_PUBLIC_SDK**; adapter identity and VRAM remain unknown. A required-GPU request is not satisfied by a CPU fallback. The ordinary Makepad draw path is unchanged, and GPU/native qualification remains **NOT_TESTED**.

The nine proposed GEO/Foundation desktop agent routes are not registered in this source snapshot. The ordinary app API is loopback-only; publication does not start an application, service or API listener.

## Build

Requirements: Git, a stable Rust toolchain with edition 2024 support, and Makepad platform build tools. Windows builds require MSVC C++ Build Tools and the Windows SDK. Python 3.11+ is optional for source-bound engineering examples.

From PowerShell:

    git clone https://github.com/paulgreenbox-beep/ai-revit-cad.git
    cd ai-revit-cad
    ./tools/bootstrap-makepad.ps1
    cargo check --locked -p ai_cad_desktop -j1
    cargo build --locked -p ai_cad_desktop --bin ai_cad_desktop -j1
    cargo test --locked --workspace --all-targets -j1 -- --test-threads=1
    cargo test --locked --manifest-path deps/viewer_core/Cargo.toml -j1 -- --test-threads=1

The bootstrap fetches and verifies Makepad revision 2271c0eb350cedd497c84373f17ad2b0b662cb72 in the ignored repository-root .deps/makepad directory. The Makepad SDK is separately licensed. See [third-party notices](THIRD_PARTY_NOTICES.md).

## Source-bound GEO/Foundation example

The CLI takes exactly one bounded JSON request file as its command-line argument. The demo_state operation constructs synthetic source data. Analyses are explicit operations; Open, Undo and Redo do not run a solver.

From the repository root, after bootstrapping the SDK:

    $env:AI_CAD_GF_COMPILED_SOURCE_MANIFEST_SHA256 = python tools/source_fingerprint.py
    cargo build --locked -p ai_cad_core --example geo_foundation_cli -j1
    cargo build --locked -p ai_cad_desktop --bin ai_cad_desktop -j1
    $env:AI_CAD_GF_SOURCE_MANIFEST_SHA256 = $env:AI_CAD_GF_COMPILED_SOURCE_MANIFEST_SHA256
    $env:AI_CAD_GF_EXECUTABLE_SHA256 = (Get-FileHash target/debug/ai_cad_desktop.exe -Algorithm SHA256).Hash
    ./target/debug/ai_cad_desktop.exe

The fingerprint binds the application source, lock and pinned clean SDK revision; it is not a full compiler/OS input trace. Source changes require rebuilding and a new fingerprint. The current standalone fingerprint and verification details belong in [validation.json](validation.json).

For a synthetic CLI request:

    [IO.File]::WriteAllText('demo-request.local.json', '{"operation":"demo_state"}')
    ./target/debug/examples/geo_foundation_cli.exe demo-request.local.json

See [the typed Core contract](crates/core/src/geo_foundation.rs) and [the CLI request interface](crates/core/examples/geo_foundation_cli.rs).

## Tests and distribution boundary

Small first-party synthetic inputs and independent high-precision numerical references are included as test source. Large generated report archives are not committed. Archive/persistence tests explicitly initialize fresh synthetic fixtures in a new process-owned temporary directory, using the current solver source identity. Their generated numbers are setup data, not independent goldens. The separate historical-identity control verifies Stale behavior; it is not proof from a historical solver run. Numerical golden tests remain separate.

Hardware CUDA tests require an explicitly selected supported NVIDIA adapter and remain ignored without that opt-in. A Rust test or successful compile does not prove native GUI, GPU, engineering or release acceptance.

The public source distribution excludes credentials, user-profile paths, customer and site material, native captures, local deployment profiles, third-party SDKs, executable files, caches and generated reports. The generic mesh decoder, synthetic viewer scenes and two separately licensed font files are included.

The [previous standalone verification](validation.json) and [Toolkit-package results](docs/validation-toolkit-snapshot.json) are historical records. See [PUBLICATION.md](PUBLICATION.md) for the status of this source candidate and [public checks](.github/workflows/public-checks.yml) for its CI commands.
