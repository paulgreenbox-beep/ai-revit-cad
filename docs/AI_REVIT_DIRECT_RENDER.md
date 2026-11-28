# AI-REVIT-DIRECT-RENDER-001

Base: `0d831a54201c349bee9c725238c49e9f690b156c`, isolated physical worktree
`work/ai-revit-direct-render-001`, branch `feature/ai-revit-direct-render-001`.
The prior DWG/Sheets checkout, EXE and evidence remain preserved.

CHEAPEST_VERIFICATION_PATH: L0/L1 command, clash, scene and CPU-render crates;
then L3 real CLI processes, source-bound execution, independent PNG/ID/depth
inspection, before/after collision fixtures and Save/Open reproduction. No
Makepad GUI or GPU acceptance is required for this headless milestone.

Dependency direction:

```text
ai_revit_direct -> cad_command_core -> existing AI Revit Document
                -> cad_scene_core -> GeometryCache + existing domain builders
                -> clash_core -> viewer_core (CPU math only)
                -> cad_render_core -> viewer_core + PNG
```

The existing Document is the only model authority. Every command batch uses
its transactions, revision and a native-document fingerprint. Work occurs on
an isolated clone; the CLI does not overwrite an input project. It writes a
new owned output directory and preserves failed attempts. No solver runs
implicitly on Open or in geometry-only commands.

Scene objects retain typed source references, document revision, actual mesh
fingerprints and explicit clash inclusion. Visibility is a rendering choice;
it does not suppress an included object's clash checks. GEO is context by
default, with that exclusion reported. Approximate render meshes, open
surfaces and proxies do not become exact BRep solids by attaching metadata.

Narrow-phase results are limited to independently checked supported triangle
mesh geometry. Missing evidence, invalid topology and numerical ambiguity
remain unverified. An explicit joint identifies an exact source pair, current
geometry and source revision; generic connectivity never suppresses a clash.
No SAFE or full engineering-approval result is emitted.

The CPU renderer reuses Viewer scene/camera conventions and existing capture
math, with bounded clipping, depth and object-ID buffers. Orthographic
isometric rendering is an explicit CPU projection mode because the current
Viewer Camera itself supports perspective only. The 2D plan is a transient
projection from actual scene geometry through the existing Drafting SVG
renderer; it is not a second persistent drawing/model authority.

## Build and run

From this physical repository root, with the pinned SDK already bootstrapped:

```powershell
New-Item -ItemType Directory -Force artifacts/direct | Out-Null
$env:AI_REVIT_DIRECT_COMPILED_SOURCE_MANIFEST_SHA256 = python tools/source_fingerprint.py --manifest artifacts/direct/source.json
cargo build --locked -p ai_revit_direct --bin ai-revit-direct -j1
./target/debug/ai-revit-direct.exe emit-demo before artifacts/direct/request.json
./target/debug/ai-revit-direct.exe run artifacts/direct/request.json --output artifacts/direct/before --source-manifest artifacts/direct/source.json
./target/debug/ai-revit-direct.exe inspect artifacts/direct/before/project.native.json
```

Use a new manifest/output path for each attempt. Changing application source,
documentation or lock requires a new source manifest and rebuild. The compile
environment hash is embedded in the executable; a supplied runtime manifest
must match it. Receipts also bind the actual executable bytes, request bytes,
argv, PID, commands, revisions and output hashes. This is not full compiler,
registry-cache or OS input tracing. `run` refuses a build without source binding.
It starts no window, listener, service, LLM call or GPU context.

`emit-demo before|after|height new-request.json` creates actual typed Core input:
the existing synthetic GEO/Foundation/configurator commands, explicit synthetic
I-profile dimensions, and one real BIM wall as a deliberate obstruction. `after`
moves that same element; `height` additionally raises A from 7 to 8 m, preserving
B at 4.2 m. These synthetic examples use absolute base Z=99.8 m, raft sole
Z=99.5 m, and the common site datum. Soil, profile properties and declared node
joints are assumptions, not site or structural design approval.

## Request v1

The JSON object has `schema_version: 1`, `project`, `batches`, `scene`, `render`
and `clashes`. Unknown fields and duplicate JSON keys are rejected, including
inside the older Core command DTOs. `emit-demo` supplies a complete executable
example. For an existing project, `project` is:

```json
{
  "kind": "open",
  "path": "absolute-or-repository-relative/project.native.json",
  "sha256": "COPY_EXACT_BYTE_SHA256_FROM_INSPECT",
  "document_uuid": "COPY_FROM_INSPECT",
  "revision": 3,
  "document_fingerprint": "COPY_EXACT_DOCUMENT_SHA256_FROM_INSPECT"
}
```

Each batch has version 1, a command ID, expected revision, expected fingerprint
and existing `ai_revit_core::Command` operations. An existing project's edit
batches require exact fingerprints. Creation can use a recorded `fresh_run_chain`
because its UUID is newly generated; every produced revision is fingerprinted.
An omitted `batches` list means read-only scene generation, not Analyze. A failed
batch produces no output document. Analysis/archive injection commands are
rejected; this geometry pipeline does not dispatch a structural/geotechnical solver.

`scene` controls inclusion, GEO snapshot selection and presentation. Hiding a
source or choosing `structural_frame_only` changes visibility while keeping its
source/geometry and clash policy. `show_geo_terrain: false` hides only terrain;
it does not move layers or foundations. Excluding a whole domain changes the
explicit scene/check scope and is recorded. GEO context and open generated
cladding surfaces are excluded from verified volume clashes with reasons.

`render` defaults to 1280x720, `orthographic_isometric`, Fit Building, with
optional typed `selected_sources`. Fit forms are `{"kind":"building"}`,
`{"kind":"section","section_id":"B"}` and
`{"kind":"foundation","foundation_id":"..."}`. Perspective is an explicit
alternative. The camera manifest records the actual renderer projection,
separately from the existing Viewer camera's perspective-only state DTO.

`clashes` defaults to `clearance_m: 0.03`, `tolerance_m: 1e-8`, no joints and
`geometry_scope: conservative_source_geometry`. Existing display meshes are
approximate source representations; the conservative mode leaves them unverified.
The synthetic diagnostic example explicitly chooses
`geometry_scope: diagnostic_closed_triangle_meshes`: independently validated
closed triangle bodies can then be classified **as those triangle bodies**.
Every geometry record retains its diagnostic display quality, and reports still
deny exact BIM/BRep equivalence. This opt-in does not attest an approximate
display model as exact physical geometry.
An explicit joint supplies two typed source references, connection ID and an
contact AABB. CLI v1 requires `source_node_id` and the region: that exact node
must be an endpoint of both structural members in the stated building and
contact region. The CLI binds current source and mesh hashes. The general
Clash Core supports an explicitly declared no-region touching pair, but the
CLI does not expose that broader path. Penetration requires its conservative
overlap envelope entirely inside the declared region. Underlying classification is
retained. The demo emits small, explicitly marked synthetic node contact regions;
this is not automatic exemption of every connected or overlapping member.

## Outputs and limits

Every successful new directory contains:

- `scene.png`, `clashes.png`: actual bounded CPU renders;
- `plan.svg`: diagnostic XY triangle-edge projection through existing Drafting
  SVG output; not hidden-line removal or a finished construction drawing;
- `clashes.json`: findings, typed source bindings, separations, witnesses,
  explicit assumptions, exclusions, scope and limitations;
- `scene-manifest.json`: source IDs, revision/fingerprints, actual local triangles,
  transforms, world bounds, camera, image statistics and plan entity bindings;
- `scene-object-ids.bin`, `clashes-object-ids.bin`: row-major top-left u64 LE
  per-pixel object IDs, zero for background; decimal-string manifest keys resolve
  them to authoritative BIM/Structural/GEO/Foundation sources;
- `project.native.json`: the same authoritative native Document serialization;
- `execution-receipt.json`: success marker written last, hashing every other
  output. Its own hash is bound externally by the verification report.

Requests are capped at 16 MiB; projects at 64 MiB; 256 batches / 1024 commands;
dimensions at 4096 per axis and 8,388,608 pixels; each artifact at 64 MiB and the
bundle at 256 MiB. Tolerances use metres. Plan projection caps at 20,000 segments;
scene manifest at 200,000 triangles. Component-specific CPU work, geometry and
coordinate limits can cause typed refusals before publication. Read/write paths
reject reparse links and parent traversal and never replace existing output.
These checks do not provide a kernel filesystem sandbox or atomic handle-identity
guarantee against a hostile process changing paths concurrently.

Rasterization uses clipping and a depth/object buffer. Flat opaque color is
supported; transparency (including alpha zero), textures, shadows, antialiasing,
BRep equivalence and GPU rendering are not implemented here. Buried foundations
can be inspected by explicitly excluding GEO context and fitting the foundation;
geometry is not offset or excavated for the image. Visibility, source inclusion
and supported clash solids remain distinct recorded decisions.

Clash reports classify penetration, touching, clearance, intentional joint,
separated broad-phase candidates and unverified geometry. Separation is the
nonnegative distance between volumes, **not penetration depth**. No far-pair
enumeration, whole-project clearance certificate, SAFE or engineering approval
is emitted. Unsupported/open/invalid/self-intersecting or ambiguous meshes do
not acquire a verified classification.

## Verification

```powershell
$env:RUST_MIN_STACK = '16777216'
cargo test --locked -p cad_command_core -p clash_core -p cad_scene_core -p cad_render_core -p ai_revit_direct -j1
python tools/verify-direct-flow.py --executable target/debug/ai-revit-direct.exe --manifest artifacts/direct/source.json --output artifacts/direct/verification
```

The Python verifier requires Pillow. It launches real separate CLI processes,
independently reads PNG pixels and u64 maps, checks SHA-256, literal fixture
coordinates/heights/counts and transformed mesh bounds, compares the three wall
penetrations before correction with zero afterward, tests hidden-object checks,
selection/Fit Section/Fit Foundation, rejects invalid inputs and reproduces
Save/Open in a new PID. Scene images, ID maps, SVG and native bytes must reproduce
exactly on Open. Analytical geometry fixtures separately cover AABB false
positives, containment, touching, 30 mm clearance and explicit joints.

Measured local acceptance, executable/source hashes and real images belong in
`artifacts/ai-revit-direct-render-001/`, not in inherited GEO or native badges.
All normative/structural/geotechnical acceptance remains separate.
