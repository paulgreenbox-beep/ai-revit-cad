# clash_core v1 — integration contract

Pure CPU Rust leaf. Dependencies: viewer_core, serde, serde_json, sha2 only. No Core/Makepad/Geometry SpatialIndex/GPU/file/process calls. Root owns workspace/lock, Document/CLI and authoritative semantic ID bindings. All scene objects, including hidden ones, are inspected. ObjectId is renderer-local and is never called a BIM ID by this crate.

```rust
pub fn analyze_scene(
    scene: &viewer_core::Scene,
    options: &ClashOptions,
    explicit_joints: &[ExplicitJoint],
) -> Result<ClashReport, ClashError>;
pub fn geometry_fingerprint(object: &viewer_core::SceneObject)
    -> Result<String, ClashError>;
```

`ClashOptions { clearance_m:f64, tolerance_m:f64, source_fingerprint:String, object_evidence:Vec<ObjectEvidence>, limits:ClashLimits }`. Defaults: clearance 0.03 m, tolerance 1e-8 m, empty source fingerprint/evidence (numerical source not attested: unverified). `ClashLimits { max_objects:usize,max_triangles_per_object:usize,max_total_triangles:usize,max_candidates:usize,max_triangle_tests:usize,max_abs_coordinate_m:f64 }`; default 50000/50000/2000000/1000000/20000000/1000000m. Invalid inputs/budget refusals return typed errors; uncertainty about an individual mesh is recorded as unverified.

`ObjectEvidence { object_id:ObjectId, geometry_fingerprint:String, source_fingerprint:String, representation:GeometryRepresentation }`. `GeometryRepresentation::{ClosedTriangleMesh,ApproximateRenderMesh,Unsupported}`. ClosedTriangleMesh is a caller's explicit representation declaration bound to current geometry/source hashes; the engine still validates the topology/geometry and never trusts the declaration alone. Missing/mismatched evidence or approximate geometry cannot produce a verified classification. Root supplies real source fingerprints from its scene bindings. ExactGeometryRef/Step/FCStd/Box/Sphere metadata is not itself a geometric solver or proof and is not trusted to replace the mesh.

`ExplicitJoint { object_a:ObjectId,object_b:ObjectId,connection_id:String,source_fingerprint:String,geometry_fingerprint_a:String,geometry_fingerprint_b:String,allowed_contact_region:Option<viewer_core::Aabb> }`. Exact distinct pair, nonempty connection ID and matching source/current object fingerprints are required. No ConnectsTo/wildcard inference. Without a region, only verified touching may become IntentionalJoint. Penetration requires the complete conservative overlap envelope to lie inside the explicit region; otherwise the original classification is retained. Unverified findings are never exempted.

`ClashClassification::{Penetration,Touching,Clearance,Separated,IntentionalJoint,Unverified}`. Touching is within tolerance; Clearance is a positive verified volume separation <= clearance_m; Separated is a genuine narrow-phase separation for a broad-phase candidate. No SAFE enum or engineering approval. Far noncandidate pairs are not materialized.

`ClashFinding { object_a:ObjectId,object_b:ObjectId,classification:ClashClassification,underlying_classification:Option<ClashClassification>,separation_m:Option<f64>,boundary_distance_m:Option<f64>,method:String,reasons:Vec<String>,witnesses:Vec<viewer_core::Vec3>,connection_id:Option<String> }`. separation_m is the nonnegative distance between solid volumes: zero for overlap/touch, positive for disjoint solids. It is not a penetration depth. boundary_distance_m may be positive under containment. Unsupported/open/nonmanifold/self-intersecting or numerically ambiguous mesh cases remain Unverified, with no invented distance.

`ObjectIssue { object_id:ObjectId, reasons:Vec<String> }`.
`ClashStats { object_count:usize,hidden_object_count:usize,broadphase_node_visits:usize,broadphase_candidates:usize,narrowphase_pairs:usize,triangle_tests:usize }`.
`ClashReport { engine_version:String,source_fingerprint:String,input_fingerprint:String,complete:bool,findings:Vec<ClashFinding>,object_issues:Vec<ObjectIssue>,stats:ClashStats,limitations:Vec<String> }`. Deterministic object/pair ordering. complete is false when any object/pair is unverified, never an engineering acceptance flag. Geometry-only hashes bind transform and actual triangles; evidence and joints enter input_fingerprint.

`ClashError` tagged code: `InvalidInput { path:String,message:String }`, `ResourceLimit { message:String }`, `Serialization { message:String }`; Display/Error. All owned DTOs Serialize/Deserialize; enums snake_case; struct unknown fields refused; ObjectId fields encode canonical decimal strings for JS safety.

Implementation: CPU median-split AABB tree and per-mesh CPU hierarchy, strict finite/nondegenerate/oriented closed manifold audit (T-junction/open meshes unverified), triangle feature distances/intersections plus solid containment. Supported closed triangle solids are solved only in the declared triangle-mesh representation and within numeric tolerance. This does not assert BRep equivalence of an approximate BIM render mesh. Independent tests cover AABB false positives, penetration, touching, 30mm gap, containment, explicit joints, hidden objects, invalid/open meshes, source changes, and sparse large scenes without n-squared broad-phase enumeration.

Root alone runs Cargo/tests/CLI. L1 result, real L3 CLI evidence and renderer acceptance are separate. Freeze will be reported before final source-bound checks.
