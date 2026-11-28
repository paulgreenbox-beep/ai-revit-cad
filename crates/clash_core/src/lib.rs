//! CPU-only, provenance-bound triangle-solid clash checks; never BIM authority.
//! CHEAPEST_VERIFICATION_PATH: Root serialized L1 clash_core, then real CLI L3.
mod broadphase;
mod engine;
mod model;
mod narrowphase;
mod preparation;
pub use engine::analyze_scene;
pub use model::{
    ClashClassification, ClashError, ClashFinding, ClashLimits, ClashOptions, ClashReport,
    ClashResult, ClashStats, ExplicitJoint, GeometryRepresentation, ObjectEvidence, ObjectIssue,
};
pub use preparation::geometry_fingerprint;
