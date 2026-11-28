# CAD-DWG-SHEETS-001

Development branch starts at public `ai-revit-cad` commit
`75972126b4a52de1b41141bdc9082d89512b7040`. The integration is local and
experimental. Historical `validation.json` does not certify this branch.

## Sheet architecture

`drawing_sheets` is a pure Rust leaf using metres for model data and millimetres
for sheets. A viewport refers to a SavedView, which carries an existing drawing
or `DraftViewDefinition` ID. Source geometry is resolved for each export and is
not copied into the sheet authority. The existing unified `Document` owns sheet
records, inverse history, source fingerprints and typed ID allocation. Native8
adds an exact cumulative `drawing_sheets_v1` feature contract; older formats keep
their prior feature contracts. Open does not run an engineering solver.

Formats A4-A0 and custom dimensions, independent scales/centres/rotation,
layer hiding, viewport frame editing, scale locking, templates, title blocks
and annotations are represented in the domain. The UI includes Model/Sheet
tabs, frame move/resize, print preview and PDF controls.
The separate DWG entry is available without creating a paper sheet; opening
that workspace changes presentation only.

The first deterministic PDF backend uses standard Helvetica and printable
ASCII. Unsupported Unicode is an explicit loss; strict export refuses it, while
an explicit lossy export prints an omitted-text marker and reports Partial.
Curves use bounded vector cubic approximations with a reported limitation.
Multisegment model polylines are currently emitted as independent strokes;
unpreserved or uncertain joins produce `polyline_joins_not_preserved`, which
strict PDF export refuses. Proven straight, same-direction open polylines are
exempt. Explicit lossy export preserves that report. Rectangular
paper frames use overlapping strokes that preserve their square corner joins.
Uniform viewport print widths are specified in millimetres, independently of
the existing DraftStyle screen-pixel width. ESKD/SPDS compliance and real-printer
calibration are not established.

Screen preview currently omits paper text with an explicit limitation: the
reused canvas cannot yet reproduce its physical font sizing and per-label clip.
Supported ASCII text remains in the vector PDF. This preview limitation is
separate from the PDF Unicode limitation and from native qualification.

The synthetic example contains two distinct model-space drafting views for a
10x12 m plan and a stepped-height section. Those model lines are manually
authored fixtures; automatic source linkage to the structural configurator is
not implemented. Nonempty BIM-source view definitions currently report an
explicit projection-unavailable loss, preserving the reference. This is a
material limit on the linked BIM/engineering drawing workflow.

## External DWG adapter

`cad_interop` accepts a bounded byte snapshot. The desktop admits original files
through FilePolicy, rejects reparse paths, and binds a preview to original hash,
Document UUID, runtime instance, revision, epoch and target drawing. Import is
one existing atomic Draft command, performed after explicit acceptance of the
displayed losses. New source/settings or Document context invalidate staging.

The converter executable is explicitly configured by absolute path and pinned
by its SHA-256 for that operation. The candidate positional argv profile is
named `ExperimentalUnqualifiedOdaPositionalV1`; ODA's public page does not define
the exact ordering for every installed build. Use requires separate licensing
review, as described in THIRD_PARTY_NOTICES. There is no bundled converter or
direct licensed SDK backend.

An explicit search action lists candidate files from a bounded, nonrecursive
scan of standard installation locations or `AI_REVIT_ODA_CONVERTER`. Discovery
does not execute candidates or prove ODA provenance. Multiple results require
an explicit path selection; conversion never searches for an executable.

Only one staged source file is passed to fresh input/output directories; the
original directory is never passed to the converter. Recursion and audit are
disabled. Limits include 8 MiB input/output, bounded parsed entities/tags and a
30-second conversion deadline. Windows uses a suspended child and an owned Job
Object. Retained job directories support diagnosis; no cleanup removes source
documents. OS permissions and the external converter's internal behavior are
outside a claim of a complete filesystem sandbox.

DWG metadata begins with a signature-version observation; this is not proof
that a DWG is valid. Units/layouts/entity counts and XREF descriptors are
inspected from the bounded converted ASCII DXF. XREF paths are metadata only
and are never opened by the application. Paper Space, text, blocks,
dimensions, hatches, ACIS and 3D solids are not silently treated as supported
rendered geometry. The existing LossReport gates unsupported content.

DWG export has a separate preview/report step. Writing requires the same
Document/converter/destination binding and explicit loss acceptance. It exports
only the active analytic Model Space drawing to a new file: Drawing Sheets,
Paper Space and linked BIM underlays are not exported. The result is Partial.

## Verification

Cheapest path: leaf `drawing_sheets`, `cad_interop` and `drafting_interop` tests;
then focused/all unified-Core history/persistence tests, a new-process Save/Open
fixture, independent PDF physical-size/vector checks and rendering, followed by
the desktop build. All source/build/runtime evidence is bound to the actual
integration version; ordinary native application acceptance is separate.

The v2 source fingerprint helper includes JSON fixtures and documentation as
well as implementation/manifests, and rejects reparse content and an unclean
SDK. The baseline `validation.json` retains the historical v1 scope unchanged.

    cargo test --offline --locked -p drawing_sheets -p drafting_interop -p cad_interop -j1 -- --test-threads=1
    cargo test --offline --locked -p ai_revit_core --lib -j1 -- --test-threads=1
    cargo build --offline --locked -p ai_revit_core --example sheets_native_roundtrip -j1
    cargo build --offline --locked -p ai_revit_desktop --bin ai_revit_desktop -j1

Run `sheets_native_roundtrip create project.json first.pdf`, then launch a new
process with `open project.json reopened.pdf`. The example refuses existing
output paths and reports source bindings and byte hashes.
`create-multi` creates an A3+A4 document whose extra viewport refers to the same
model source without adding model entities; open it in a second process to
compare the multipage bytes and bindings as well.
The bounded real ODA result is described below. Native 2D editing, UI Save/Open,
another CAD application's rendering and trusted automation qualification
require separate evidence; a mock or CLI fixture cannot pass those gates.
Local evidence is under `artifacts/cad-dwg-sheets-001`.

## Observed ODA 27.9 subset, 2026-10-27

The separately installed Windows ODA File Converter 27.9.0.0 was exercised
with the exact executable SHA-256 supplied at runtime, `ACAD2018`, and the
documented candidate argv. Four synthetic cases passed DXF -> DWG -> DXF:
independently authored modern DXF in mm/metres, plus the production DXF writer
in each unit. Each contains a 10 m line, a 1 m-radius circle, a 2 m-radius
quarter arc, and an open three-vertex straight-segment polyline. Returned
canonical metre coordinates were compared to hand-authored expected values
at 1e-6 m and 1e-8 rad tolerances. The header units were preserved without
an override, and original DXF/DWG byte snapshots were unchanged. All eight
converter processes exited 0, with their owned Windows Job trees stopped.

The real runs exposed and fixed missing modern space/linetype records and
ARC subclass field ordering in the existing DXF writer. Raw-tag reference and
subclass-order tests supplement the converter checks. The independent fixture
also needed valid modern records; failed attempts and diagnostic sidecars
remain retained. Guards were kept intact.

The returned DXFs still contain unsupported sections/metadata: strict import
preview refuses their reported critical losses. Explicit acceptance was tested
only in a synthetic preview; no Document was mutated by this driver. Correct
geometry in that subset does not establish lossless file preservation, rich
entities/layouts, arbitrary DWGs, another CAD application's rendering, or UI
import/Save/Open. The code profile deliberately retains its conservative
`ExperimentalUnqualifiedOdaPositionalV1` name. Converter paths, local hashes,
binaries and run evidence are excluded from publication.
