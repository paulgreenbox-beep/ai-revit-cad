# CAD-DWG-MIT-001

AI Revit reads DWG and DXF through a separately built .NET 10 worker using
ACadSharp 3.8.35. The Rust adapter accepts a byte snapshot and launches the
worker against a copy in an owned directory. The worker never receives the
original file path. The ACadSharp workspace provides reading, inspection,
detail extraction, and import of the supported 2D projection.

## Build and configure

```powershell
dotnet restore tools/dwg-worker/AiRevit.DwgWorker.csproj --locked-mode
dotnet build tools/dwg-worker/AiRevit.DwgWorker.csproj --no-restore -c Release -o <worker-directory>
cargo test --locked -p cad_interop --lib
cargo build --locked -p cad_interop --example acadsharp_inspect
cargo build --locked -p ai_revit_desktop --bin ai_revit_desktop
```

Set these environment variables on the process launching AI Revit or the
inspector. Use absolute paths and obtain the digests from trusted builds.

| Setting | Value |
| --- | --- |
| `AI_REVIT_ACADSHARP_DOTNET` | Path to `dotnet.exe` with .NET 10 available |
| `AI_REVIT_ACADSHARP_DOTNET_SHA256` | SHA-256 of that executable |
| `AI_REVIT_ACADSHARP_WORKER` | Path to `AiRevit.DwgWorker.dll` |
| `AI_REVIT_ACADSHARP_WORKER_SHA256` | SHA-256 of that worker assembly |

Keep the build's dependency manifest, runtime configuration and ACadSharp
assembly beside the worker. The adapter also verifies the hash of
`ACadSharp.dll` against the official `net10.0` assembly in the locked package.
See [third-party notices](../THIRD_PARTY_NOTICES.md) and the
[dependency audit](../licenses/acadsharp-dependency-audit.json).

On Windows, pass `--no-cad-api` to start AI Revit without its separate
loopback CAD listener. Makepad Remote and the application's DWG and file
controls remain available. An MSS candidate can pin this argument and the
worker files in its launch descriptor.

## Inspection and import

- The worker reports source SHA-256, DWG/DXF version, `INSUNITS`, layers,
  Model Space, named layouts, block definitions, entity handles and losses.
- Structured inspection includes line, arc, circle, polyline, insert,
  dimension, text, multiline text, hatch and attribute families within the
  supported ACadSharp properties. Layout plot settings and viewport metadata
  remain available for inspection. Reader warnings and unsupported or
  incompletely extracted content are reported. External references are not
  opened.
- The 2D Drafting projection covers supported planar analytic geometry and
  local block inserts that can be transformed exactly. Raw dimension
  measurements, text, hatches and unsupported geometry remain accessible in
  the inspection packet. This projection does not compose paper viewports
  or reproduce CAD annotation styles.
- An import plan is bound to the original snapshot, selected space, target
  drawing and Unified Document state. Acceptance of critical losses is
  explicit. An accepted plan commits through the existing atomic drafting
  import with origin identifiers. For geometry originating in local block
  instances, the origin handle records the INSERT chain and source entity
  handle so separate occurrences remain distinguishable.

```text
acadsharp_inspect SOURCE.{dwg,dxf} EXISTING_JOB_ROOT NEW_RESULT.json
acadsharp_inspect --detail RESULT.json SPACE_HANDLE ENTITY_HANDLE_OR_DASH NEW_DETAIL.json
node tools/check-acadsharp-corpus.mjs INSPECTOR.exe EM_CATALOG.json NEW_OUTPUT_DIR
```

Detail extraction returns the raw selected entity or space and its local block
dependencies. It carries source digest, handles, units, layers, dimensions and
reference warnings. These source quantities need engineering interpretation
before use as parameters. The corpus tool reads the five catalog DWGs and the
DXF containing 93 sheets. It verifies original SHA-256 before and after each
read and independently checks the DXF layout handles and names from raw tags.

## Resource limits and export

The Windows adapter uses an owned Job Object, one worker process, a 90-second
deadline, a 2 GiB process-memory cap, 96 MiB input and 128 MiB response budgets.
The worker additionally bounds record counts, diagnostic samples and serialized
fields. The app has no filesystem sandbox claim for the worker's process
identity. Non-Windows hosts return a typed containment error for this adapter.

The production ACadSharp worker has no write operation. The optional
`tools/dwg-worker-test` program writes only a new synthetic fixture. Its
verification is recorded separately from production import and from whole-file
fidelity. The existing external-converter path remains a separate feature.
## Source layout

Desktop DWG controls, sheet actions, source acquisition and MSS table adapters live under `crates/desktop/src/cad_2d/dwg`. The `cad_interop` format implementation lives under `crates/cad_interop/src/dwg`. Its existing `cad_interop::*` module paths remain available. `tools/dwg-worker` retains the standalone ACadSharp process and the locked build commands below. `drawing_sheets`, `drafting_core` and `drafting_interop` own the shared sheet model, 2D geometry and DXF respectively.
