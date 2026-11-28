# cad_model_projection v1

`cad_model_projection` is a pure adapter from the immutable `viewer_core::Scene`
and `cad_scene_core::SceneManifest` into transient `drafting_core::DraftSnapshot`
entities consumed by `drawing_sheets::SheetSourceResolver`. It has no Core,
Document, solver, file, GUI, Makepad, or renderer dependency. A generic existing
`SheetSourceResolver` remains the sole authority for persisted drawing entities,
layers, annotations, and source metadata.

## Public API

- `ProjectionPreset::{Plan, Front, Side, Isometric}` selects a true orthographic
  basis. `drawing_plane_for_preset(preset, origin_m)` returns the matching
  authoritative `drafting_core::DrawingPlane` for Root's per-view DraftDrawing.
- `ProjectionSpec::new(preset, sources).with_expected_input_snapshot_fingerprint(hash)`
  binds an explicit sorted set of typed `cad_scene_core::SourceIdentity`
  references and the canonical content hash of that view's current
  authoritative `DraftSnapshot` to one existing `ViewSourceRef`.
  A requested section plane currently returns `Unsupported`; no second clipping
  kernel is implemented here.
- `ProjectionJob::new(manifest, views, limits)` freezes Document UUID/revision,
  exact Scene fingerprint, source selection, presets, limits, and algorithm
  version for the immutable projection closure.
- `SceneProjectionResolver::new(delegate, scene, manifest, job)` validates the
  current Scene/manifest closure. For an explicitly configured source, its
  `resolve` delegates the original source, preserves every authoritative
  DraftSnapshot entity/layer/annotation, then appends deterministic positive-ID
  transient vector entities. An unconfigured plain `DraftDrawing` continues to
  delegate unchanged. An unconfigured `DraftViewDefinition` fails with
  `Unsupported` before delegation: this generic resolver cannot establish that
  the view definition has no persisted model-view descriptor, so it must not
  permit a silent default-XY fallback. Any such view needs an explicit
  `ProjectionSpec`. Its provenance-aware resolver result carries a per-entity
  owner map and source/mesh fingerprints to sheet compilation and PDF export.

`snapshot_binding_fingerprint(snapshot)` streams domain-tagged deterministic
JSON over the actual snapshot fields, including the delegate's declared source
fingerprint, with a 64 MiB cap. Root computes it from the current Document
snapshot before freezing each view; the resolver recomputes and compares it so
matching UUID/revision strings or a reused declared fingerprint cannot admit a
different clone. The output receipt binds this content digest and the declared
fingerprint separately. After generated entities are merged, the adapter
computes `output_snapshot_content_fingerprint` with the same shared Sheets
helper over the final snapshot; `output_snapshot_fingerprint` remains the
projection descriptor hash and is not treated as proof of snapshot contents.

The adapter requires the DraftSnapshot `DrawingPlane` axes to match the selected
preset. Geometry is orthographically projected into that plane's local metre
coordinates so existing annotations remain aligned. Presets use Plan `(X,Y)`,
Front `(X,Z)`, Side `(Y,Z)`, and Isometric `u=(1,1,0)/sqrt(2)`,
`v=(-1,1,2)/sqrt(6)`.

Only explicitly requested current BIM solids, structural members/surfaces,
foundations, and joint components with `ModelGeometry` role are accepted. Their
triangle meshes are read from the same
Scene that the manifest attests; display proxies, symbols, unverified axes, and
invented fallback geometry are rejected. Scene visibility and `ClashInclusion`
do not silently select or remove projection sources. Source selection is
independent and explicit. Every request must resolve at least one current source.

An aggregate `SourceIdentity::Joint` selector is unsupported because this
generic adapter cannot prove that manifest related-source links enumerate every
connected member. The caller must build the explicit selection from the
current `Document::inspect_joint(...).joint.definition.members` plus the actual
current `JointComponent` source references, then include every desired
`Structural` member source. `cad_scene_core::sources_for_joint` alone is not a
complete selection authority. No aggregate expansion is performed here.

Output lines are derived from mesh feature edges with bounded triangle-mesh
depth-occlusion interval checks. Scale-aware orientation predicates protect
small projected triangles; depth comparisons use a 64-ULP tolerance capped at
1 mm and keep uncertain spans visible. The resolver appends an explicit sheet
loss for this approximation while preserving all delegate losses, so strict
PDF export cannot present the mesh reference as exact BRep HLR or engineering
verification. The provenance records this limitation.
Resource-limit overflow, stale fingerprints, missing sources, plane mismatch,
or unsupported sections fail without partial geometry. Derived entity IDs scan
positive IDs deterministically around existing authoritative IDs. The output
snapshot fingerprint binds the actual authoritative snapshot content digest,
declared source fingerprint, Scene fingerprint, source/mesh hashes, projection
basis, algorithm version, and generated coordinates. Scene resolution uses a
single bounded manifest pass for all explicit sources and fails when selected
work exceeds the deterministic 256 MiB estimated working-set cap.

`cad_scene_core::validate_scene_manifest(scene, manifest)` is the required public
read-only closure validator. The adapter also checks object IDs, visibility,
triangle counts, and world bounds per binding; it does not duplicate SceneCore's
mesh/scene hash implementation.
