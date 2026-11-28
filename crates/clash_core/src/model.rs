use serde::{Deserialize, Serialize};
use viewer_core::{Aabb, ObjectId, Vec3};

pub(crate) mod decimal_id {
    use serde::{Deserialize, Deserializer, Serializer, de::Error};
    pub fn serialize<S: Serializer>(value: &u64, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&value.to_string())
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<u64, D::Error> {
        let text = String::deserialize(d)?;
        let value = text.parse::<u64>().map_err(D::Error::custom)?;
        if text != value.to_string() {
            return Err(D::Error::custom("noncanonical decimal ObjectId"));
        }
        Ok(value)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ClashLimits {
    pub max_objects: usize,
    pub max_triangles_per_object: usize,
    pub max_total_triangles: usize,
    pub max_candidates: usize,
    pub max_triangle_tests: usize,
    pub max_abs_coordinate_m: f64,
}
impl Default for ClashLimits {
    fn default() -> Self {
        Self {
            max_objects: 50_000,
            max_triangles_per_object: 50_000,
            max_total_triangles: 2_000_000,
            max_candidates: 1_000_000,
            max_triangle_tests: 20_000_000,
            max_abs_coordinate_m: 1_000_000.0,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GeometryRepresentation {
    ClosedTriangleMesh,
    ApproximateRenderMesh,
    Unsupported,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ObjectEvidence {
    #[serde(with = "decimal_id")]
    pub object_id: ObjectId,
    pub geometry_fingerprint: String,
    pub source_fingerprint: String,
    pub representation: GeometryRepresentation,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ClashOptions {
    pub clearance_m: f64,
    pub tolerance_m: f64,
    pub source_fingerprint: String,
    pub object_evidence: Vec<ObjectEvidence>,
    pub limits: ClashLimits,
}
impl Default for ClashOptions {
    fn default() -> Self {
        Self {
            clearance_m: 0.03,
            tolerance_m: 1.0e-8,
            source_fingerprint: String::new(),
            object_evidence: vec![],
            limits: ClashLimits::default(),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExplicitJoint {
    #[serde(with = "decimal_id")]
    pub object_a: ObjectId,
    #[serde(with = "decimal_id")]
    pub object_b: ObjectId,
    pub connection_id: String,
    pub source_fingerprint: String,
    pub geometry_fingerprint_a: String,
    pub geometry_fingerprint_b: String,
    pub allowed_contact_region: Option<Aabb>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClashClassification {
    Penetration,
    Touching,
    Clearance,
    Separated,
    IntentionalJoint,
    Unverified,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClashFinding {
    #[serde(with = "decimal_id")]
    pub object_a: ObjectId,
    #[serde(with = "decimal_id")]
    pub object_b: ObjectId,
    pub classification: ClashClassification,
    pub underlying_classification: Option<ClashClassification>,
    pub separation_m: Option<f64>,
    pub boundary_distance_m: Option<f64>,
    pub method: String,
    pub reasons: Vec<String>,
    pub witnesses: Vec<Vec3>,
    pub connection_id: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ObjectIssue {
    #[serde(with = "decimal_id")]
    pub object_id: ObjectId,
    pub reasons: Vec<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClashStats {
    pub object_count: usize,
    pub hidden_object_count: usize,
    pub broadphase_node_visits: usize,
    pub broadphase_candidates: usize,
    pub narrowphase_pairs: usize,
    pub triangle_tests: usize,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClashReport {
    pub engine_version: String,
    pub source_fingerprint: String,
    pub input_fingerprint: String,
    pub complete: bool,
    pub findings: Vec<ClashFinding>,
    pub object_issues: Vec<ObjectIssue>,
    pub stats: ClashStats,
    pub limitations: Vec<String>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "code", rename_all = "snake_case", deny_unknown_fields)]
pub enum ClashError {
    InvalidInput { path: String, message: String },
    ResourceLimit { message: String },
    Serialization { message: String },
}
impl std::fmt::Display for ClashError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for ClashError {}
pub type ClashResult<T> = Result<T, ClashError>;

pub(crate) fn normalized_sha256(value: &str) -> Option<String> {
    let raw = value.strip_prefix("sha256:").unwrap_or(value);
    if raw.len() == 64 && raw.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some(raw.to_ascii_lowercase())
    } else {
        None
    }
}

#[derive(Clone, Debug)]
pub(crate) struct PreparedObject {
    pub object_id: ObjectId,
    pub triangles: Vec<viewer_core::Triangle>,
    pub bounds: Option<Aabb>,
    pub geometry_fingerprint: String,
    pub issues: Vec<String>,
    pub verified: bool,
    pub interior_witness: Option<Vec3>,
    pub triangle_index: Option<crate::broadphase::CpuAabbIndex>,
}
#[derive(Clone, Debug)]
pub(crate) struct PairGeometryResult {
    pub classification: ClashClassification,
    pub separation_m: Option<f64>,
    pub boundary_distance_m: Option<f64>,
    pub method: String,
    pub reasons: Vec<String>,
    pub witnesses: Vec<Vec3>,
}
pub(crate) struct WorkBudget {
    pub triangle_tests: usize,
    pub limit: usize,
}
impl WorkBudget {
    pub fn charge(&mut self) -> ClashResult<()> {
        if self.triangle_tests >= self.limit {
            return Err(ClashError::ResourceLimit {
                message: "triangle predicate budget exhausted".into(),
            });
        }
        self.triangle_tests += 1;
        Ok(())
    }
}
