# CAD Scene Core v1 — proposed stable integration contract

Source root: `work/ai-revit-direct-render-001`. Pure Rust; no Makepad/GPU/LLM,
no file I/O, second Document, solver, or mutation of Document/history.
CHEAPEST_VERIFICATION_PATH: Root L0 named tests, L1 cad_scene_core, then L3 CLI.

## Public entry points

`build_scene(document: &ai_revit_core::Document, cache: &mut ai_revit_geometry::GeometryCache, options: &SceneBuildOptions) -> Result<BuiltScene, SceneError>`

`build_document_scene` is an exact public alias with the same signature.

The supplied cache is refreshed against this exact immutable Document before
composition. Scene geometry is copied from the existing GeometryCache and the
existing structural/GEO/foundation display builders, never dummy mesh boxes.
Cache mutation is derived state only.

`SceneBuildOptions` (Default + serde, deny unknown fields):
`include_bim: bool`, `include_structural: bool`, `structural_frame_only: bool`,
`include_foundations: bool`, `include_geo_context: bool`, `show_geo_terrain: bool`,
`include_symbols: bool`, `geo_in_clash: bool`,
`geo_selections: Vec<geo_core::GeoSnapshotSelection>`,
`hidden_sources: BTreeSet<SourceIdentity>`, `limits: SceneLimits`.
Defaults: include BIM/structural/foundations/GEO, exclude symbols/proxies, GEO
context excluded from clashes. An empty GEO selection list uses only explicit
layout ground links; without links GEO requires an explicit scenario selection
and is reported unavailable, never silently interpreted as dry ground.
Only one explicit scenario per GroundModel is admitted in one scene; alternative
scenarios fail with `multiple_geo_scenarios_for_model` rather than overlapping IDs.
`structural_frame_only` defaults false. True uses existing ScViewMode::Frame and
hide_cladding: surfaces remain in Scene/manifest with unchanged IDs/meshes/source
bindings, but are invisible; frame members remain visible. `show_geo_terrain`
defaults true. False hides existing terrain objects without deleting source
geometry; canonical source composition still includes them for stable IDs and
clash accounting. It does not move terrain, alter IGE volumes or change foundations.
These presentation flags change visible metadata and scene_fingerprint, not
source_fingerprint, mesh_fingerprint, typed source identities or clash inclusion.

`SceneLimits { max_objects: u64, max_triangles: u64 }` hard ceilings 100000 / 1000000.
Exceeding limits fails atomically; no silent truncation.

`BuiltScene { scene: viewer_core::Scene, manifest: SceneManifest }`.
Manifest is serializable; Scene itself is the existing Viewer pure type.

`SceneManifest { schema_version: u32, document_uuid: String, document_revision: u64,
coordinate_system: String, objects: BTreeMap<ObjectId, SceneSourceBinding>,
building_bounds: Option<Aabb>, overall_bounds: Option<Aabb>, section_bounds: BTreeMap<SemanticId,Aabb>,
foundation_bounds: BTreeMap<String,Aabb>, issues: Vec<SceneIssue>,
scene_fingerprint: String }`.
Coordinate system is `metre_right_handed_xyz_z_up`. Fingerprint binds current
manifest source references, actual triangle bytes, transforms and presentation;
it is a derived scene fingerprint, not a substitute for Root's source/executable
or full saved Document hash.

`SceneSourceBinding { object_id: ObjectId, source: SourceIdentity,
related_sources: Vec<SourceIdentity>, document_uuid: String, document_revision: u64,
source_operation_id: Option<u64>, source_fingerprint: String,
mesh_fingerprint: String, triangle_count:u64, world_bounds:Aabb, visible:bool,
sections: BTreeSet<SemanticId>, role: SceneObjectRole,
clash: ClashInclusion }`.
ObjectId and optional source_operation_id serialize as canonical decimal strings
(or null for an absent operation); map keys are strings. Rust fields remain u64.
No IEEE-754/JavaScript number conversion is used for namespaced IDs.

`SourceIdentity` is a tagged `domain` enum with stable source IDs:
- `Bim { element_id: ai_revit_core::ElementId }`
- `Structural { building_id: SemanticId, kind: StructuralSourceKind, semantic_id: SemanticId }`
- `Geo { model_id: GroundModelId, kind: GeoSourceKind, record_ids: BTreeMap<String,String> }`
- `Foundation { foundation_id: String, origin: FoundationOrigin }`

StructuralSourceKind: node/member/surface/section/interface/support/analysis.
`TypedSourceRef` is a public type alias of `SourceIdentity`.
GeoSourceKind: terrain_triangle/layer_volume/contact/borehole/borehole_interval/
contact_unknown/water_observation/unknown_zone/section/ige/soil.
`FoundationOrigin`: `GeoLayout { layout_id:String, tier_id:Option<String> }`,
`ConfiguredGroup { building_id:SemanticId }`, `FoundationStructuralInput`.
Foundation IDs are actual persisted placement/group IDs; never a renderer ID.
Geo record_ids values carry actual typed Geo IDs in canonical source strings;
unknown-zone indices are explicitly indices, not fabricated persistent IDs.

`SceneObjectRole`: model_geometry/geo_context/display_symbol/display_proxy/
unverified_geometry. `ClashInclusion` tagged `included`: `Included` or
`Excluded { reason:String }`. Hidden source filters change rendering visibility
only, never clash inclusion. Missing profile dimensions, markers/proxies, open
surfaces and synthetic Stage1 inputs are explicitly accounted; a display marker
cannot become a physical collision obstacle. Open model/GEO surfaces and missing
profile dimensions have explicit unverified issues and exclusion reasons, never
a passed clash status. `geo_in_clash` includes only generated closed-volume
candidates; the external clash engine still validates them independently.
Equal authored layout/group raft shapes retain one GeoLayout object with the
group in related_sources. Contradictory shapes remain separate, explicitly
unverified and excluded from confirmed volume checks; they are not auto-merged.

`SceneIssue { code:String, source:Option<SourceIdentity>, message:String }`.
`SceneError { code:String, message:String }`, Display/Error; errors never publish
a partial BuiltScene.

`FitTarget` (serde tagged `kind`): `Building`, `Section { section_id:SemanticId }`,
`Foundation { foundation_id:String }`, `All`.
`fit_camera(manifest:&SceneManifest,target:&FitTarget,width:u32,height:u32) -> Result<viewer_core::Camera,SceneError>`
is a perspective pose along [1,-1,1] in the same metre/Z-up frame, using the
existing Camera::fit_bounds; it is not labelled orthographic isometry.
`FittedCamera { camera:Camera, vertical_span_m:f64, bounds:Aabb }` and
`fit_orthographic_camera(manifest,target,width,height)->Result<FittedCamera,SceneError>`
use the same existing pose container plus a span fitted to all eight bound
corners/aspect. Pass this to `cad_render_core::render_orthographic`; its stats
record actual projection independently of CameraState's perspective-only enum.
Missing or invalid typed bounds fail explicitly.

## Reuse boundary

Initial implementation compiles the same existing pure desktop source files
through path modules: structural_configurator_render.rs, geo_foundation_render.rs,
foundation_structural_render.rs. It does not copy their geometry engines or
change desktop/SDK. Their pure analysis-canvas DTO dependency is supplied by a
small UI-free value-type module. The Stage1 synthetic scene is audited but is
not used as an undocumented physical-geometry fallback. A later source move or
desktop re-export needs Root's exact-path approval.

All mesh representations remain approximate diagnostic display geometry.
GEO context is never silently a solid barrier; external clash_core must use
manifest inclusion and inspect supported geometry, including hidden objects.
No source audit, successful compile, or PNG existence establishes acceptance.
