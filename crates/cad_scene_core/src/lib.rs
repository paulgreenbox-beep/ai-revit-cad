//! Document-bound composition of existing pure display builders, in metres/Z-up.
//! CHEAPEST_VERIFICATION_PATH: Root L0/L1 here, then L3 real headless CLI.
//! Meshes are diagnostic approximations; no solver, CAD authority or GUI lives here.

mod display_dto;
mod joints;
#[cfg(test)]
mod manifest_validation_tests;
pub use joints::sources_for_joint;
/// Compatibility value types for the SAME existing display source files.
pub mod drafting_canvas {
    pub use crate::display_dto::*;
}
#[path = "../../desktop/src/foundation_structural_render.rs"]
pub mod foundation;
#[path = "../../desktop/src/geo_foundation_render.rs"]
pub mod geo;
#[path = "../../desktop/src/structural_configurator_render.rs"]
pub mod structural;

use ai_revit_core::{Document, ElementId};
use ai_revit_geometry::GeometryCache;
use geo_core::{GeoSnapshotSelection, GroundModelId};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use structural_configurator::SemanticId;
use viewer_core::{Aabb, Camera, CameraState, Mesh, ObjectId, Scene, SceneObject, Vec3, Viewport};

const MAX_OBJECTS: u64 = 100_000;
const MAX_TRIANGLES: u64 = 1_000_000;
const MAX_COORDINATE_M: f64 = 1.0e9;
const MAX_ISSUES: usize = 100_000;
const MAX_MANIFEST_BYTES: usize = 64 << 20;

mod decimal_u64 {
    use serde::{Deserialize, Deserializer, Serializer, de::Error};
    pub fn serialize<S: Serializer>(value: &u64, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&value.to_string())
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
        let text = String::deserialize(deserializer)?;
        let value = text.parse::<u64>().map_err(D::Error::custom)?;
        if value.to_string() != text {
            return Err(D::Error::custom("noncanonical decimal identifier"));
        }
        Ok(value)
    }
}
mod optional_decimal_u64 {
    use serde::{Deserialize, Deserializer, Serializer, de::Error};
    pub fn serialize<S: Serializer>(value: &Option<u64>, serializer: S) -> Result<S::Ok, S::Error> {
        match value {
            Some(value) => serializer.serialize_some(&value.to_string()),
            None => serializer.serialize_none(),
        }
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<u64>, D::Error> {
        let Some(text) = Option::<String>::deserialize(deserializer)? else {
            return Ok(None);
        };
        let value = text.parse::<u64>().map_err(D::Error::custom)?;
        if value.to_string() != text {
            return Err(D::Error::custom("noncanonical optional decimal identifier"));
        }
        Ok(Some(value))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "domain", rename_all = "snake_case", deny_unknown_fields)]
pub enum SourceIdentity {
    Joint {
        building_id: SemanticId,
        joint_id: km_joint_core::JointId,
    },
    JointComponent {
        building_id: SemanticId,
        component_id: km_joint_core::JointComponentId,
    },
    Bim {
        element_id: ElementId,
    },
    Structural {
        building_id: SemanticId,
        kind: StructuralSourceKind,
        semantic_id: SemanticId,
    },
    Geo {
        model_id: GroundModelId,
        kind: GeoSourceKind,
        record_ids: BTreeMap<String, String>,
    },
    Foundation {
        foundation_id: String,
        origin: FoundationOrigin,
    },
}
pub type TypedSourceRef = SourceIdentity;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StructuralSourceKind {
    Node,
    Member,
    Surface,
    Section,
    Interface,
    Support,
    Analysis,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GeoSourceKind {
    TerrainTriangle,
    LayerVolume,
    Contact,
    Borehole,
    BoreholeInterval,
    ContactUnknown,
    WaterObservation,
    UnknownZone,
    Section,
    Ige,
    Soil,
}
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum FoundationOrigin {
    GeoLayout {
        layout_id: String,
        tier_id: Option<String>,
    },
    ConfiguredGroup {
        building_id: SemanticId,
    },
    FoundationStructuralInput,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SceneObjectRole {
    ModelGeometry,
    GeoContext,
    DisplaySymbol,
    DisplayProxy,
    UnverifiedGeometry,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "included", rename_all = "snake_case", deny_unknown_fields)]
pub enum ClashInclusion {
    Included,
    Excluded { reason: String },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SceneSourceBinding {
    #[serde(with = "decimal_u64")]
    pub object_id: ObjectId,
    pub source: SourceIdentity,
    pub related_sources: Vec<SourceIdentity>,
    pub document_uuid: String,
    pub document_revision: u64,
    #[serde(with = "optional_decimal_u64")]
    pub source_operation_id: Option<u64>,
    pub source_fingerprint: String,
    pub mesh_fingerprint: String,
    pub triangle_count: u64,
    pub world_bounds: Aabb,
    pub visible: bool,
    pub sections: BTreeSet<SemanticId>,
    pub role: SceneObjectRole,
    pub clash: ClashInclusion,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SceneIssue {
    pub code: String,
    pub source: Option<SourceIdentity>,
    pub message: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SceneManifest {
    pub schema_version: u32,
    pub document_uuid: String,
    pub document_revision: u64,
    pub coordinate_system: String,
    pub objects: BTreeMap<ObjectId, SceneSourceBinding>,
    pub building_bounds: Option<Aabb>,
    pub overall_bounds: Option<Aabb>,
    pub section_bounds: BTreeMap<SemanticId, Aabb>,
    pub foundation_bounds: BTreeMap<String, Aabb>,
    pub issues: Vec<SceneIssue>,
    pub scene_fingerprint: String,
}
#[derive(Debug)]
pub struct BuiltScene {
    pub scene: Scene,
    pub manifest: SceneManifest,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SceneLimits {
    pub max_objects: u64,
    pub max_triangles: u64,
}
impl Default for SceneLimits {
    fn default() -> Self {
        Self {
            max_objects: MAX_OBJECTS,
            max_triangles: MAX_TRIANGLES,
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SceneBuildOptions {
    pub include_bim: bool,
    pub include_structural: bool,
    /// Presentation only: keep all structural sources, hide cladding via Frame mode.
    pub structural_frame_only: bool,
    pub include_foundations: bool,
    pub include_geo_context: bool,
    /// Presentation only: terrain remains source-bound and in the clash scope.
    pub show_geo_terrain: bool,
    pub include_symbols: bool,
    pub geo_in_clash: bool,
    pub geo_selections: Vec<GeoSnapshotSelection>,
    pub hidden_sources: BTreeSet<SourceIdentity>,
    pub limits: SceneLimits,
}
impl Default for SceneBuildOptions {
    fn default() -> Self {
        Self {
            include_bim: true,
            include_structural: true,
            structural_frame_only: false,
            include_foundations: true,
            include_geo_context: true,
            show_geo_terrain: true,
            include_symbols: false,
            geo_in_clash: false,
            geo_selections: Vec::new(),
            hidden_sources: BTreeSet::new(),
            limits: SceneLimits::default(),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SceneError {
    pub code: String,
    pub message: String,
}
impl std::fmt::Display for SceneError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}
impl std::error::Error for SceneError {}
fn error(code: &str, message: impl Into<String>) -> SceneError {
    SceneError {
        code: code.into(),
        message: message.into(),
    }
}
fn source_hash(value: &impl Serialize) -> Result<String, SceneError> {
    let bytes =
        serde_json::to_vec(value).map_err(|e| error("source_serialization", e.to_string()))?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

/// The v1 fingerprint binds the original local triangles, their IDs and the
/// exact transform; world-space coordinates are validated, not re-hashed.
fn checked_mesh_fingerprint(object: &SceneObject) -> Result<String, SceneError> {
    let q = object.transform.rotation;
    let norm_squared = q.w * q.w + q.x * q.x + q.y * q.y + q.z * q.z;
    if !object.transform.is_valid()
        || ![q.w, q.x, q.y, q.z].iter().all(|value| value.is_finite())
        || !norm_squared.is_finite()
        || norm_squared <= 1.0e-30
        || object.color.iter().any(|v| !v.is_finite() || !(0.0..=1.0).contains(v))
    {
        return Err(error("invalid_geometry", "Invalid object transform, rotation or color"));
    }
    if object.mesh.triangles().is_empty() {
        return Err(error("empty_mesh", "A source builder returned an empty physical object"));
    }
    let mut mesh_hash = Sha256::new();
    mesh_hash.update(b"cad-scene-mesh-v1\0");
    mesh_hash.update(
        serde_json::to_vec(&object.transform)
            .map_err(|e| error("mesh_serialization", e.to_string()))?,
    );
    for triangle in object.mesh.triangles() {
        mesh_hash.update(triangle.triangle_id.to_le_bytes());
        for point in triangle.vertices {
            let world = object.transform.transform_point(point);
            if !point.is_finite() || !world.is_finite()
                || [world.x, world.y, world.z].iter().any(|v| v.abs() > MAX_COORDINATE_M)
            {
                return Err(error("coordinate_limit", "World mesh coordinates exceed finite 1e9 metre bound"));
            }
            for value in [point.x, point.y, point.z] {
                mesh_hash.update(value.to_bits().to_le_bytes());
            }
        }
    }
    Ok(format!("{:x}", mesh_hash.finalize()))
}

/// Admission before cloning/serializing an untrusted manifest. JSON is streamed
/// into a counter, so an oversized string or metadata collection is refused
/// before allocating a second complete manifest representation.
fn check_manifest_size(manifest: &SceneManifest) -> Result<(), SceneError> {
    struct Counter(usize);
    impl std::io::Write for Counter {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            let next = self.0.checked_add(bytes.len())
                .filter(|size| *size <= MAX_MANIFEST_BYTES)
                .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::Other, "scene manifest byte limit exceeded"))?;
            self.0 = next;
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> { Ok(()) }
    }
    // Builder hashes while this field is empty. Reserve the 64 ASCII bytes of
    // its finished digest so the same limit applies to the finished manifest.
    let reserve = if manifest.scene_fingerprint.is_empty() { 64 } else { 0 };
    serde_json::to_writer(Counter(reserve), manifest)
        .map_err(|e| error("manifest_size_or_serialization", e.to_string()))
}

/// Computes the original v1 closure using the manifest with an empty digest.
/// Scene iteration is the existing registry order and presentation fields are
/// exactly the fields used in the original builder.
fn compute_scene_fingerprint(scene: &Scene, manifest: &SceneManifest) -> Result<String, SceneError> {
    check_manifest_size(manifest)?;
    compute_scene_fingerprint_prechecked(scene, manifest)
}

fn compute_scene_fingerprint_prechecked(scene: &Scene, manifest: &SceneManifest) -> Result<String, SceneError> {
    let mut digest = Sha256::new();
    digest.update(b"cad-scene-v1\0");
    if manifest.scene_fingerprint.is_empty() {
        digest.update(serde_json::to_vec(manifest)
            .map_err(|e| error("manifest_serialization", e.to_string()))?);
    } else {
        let mut unhashed = manifest.clone();
        unhashed.scene_fingerprint.clear();
        digest.update(serde_json::to_vec(&unhashed)
            .map_err(|e| error("manifest_serialization", e.to_string()))?);
    }
    for object in scene.objects() {
        digest.update(serde_json::to_vec(&(
            object.object_id, object.visible, object.selected, object.highlighted, object.color,
        )).map_err(|e| error("presentation_serialization", e.to_string()))?);
    }
    Ok(format!("{:x}", digest.finalize()))
}

struct Composer<'a> {
    document: &'a Document,
    options: &'a SceneBuildOptions,
    output: BuiltScene,
    triangles: u64,
}
impl Composer<'_> {
    fn issue(
        &mut self,
        code: &str,
        source: Option<SourceIdentity>,
        message: impl Into<String>,
    ) -> Result<(), SceneError> {
        if self.output.manifest.issues.len() >= MAX_ISSUES {
            return Err(error("issue_limit", "Scene issue limit exceeded"));
        }
        self.output.manifest.issues.push(SceneIssue {
            code: code.into(),
            source,
            message: message.into(),
        });
        Ok(())
    }
    fn binding(
        &self,
        source: SourceIdentity,
        operation: Option<u64>,
        fingerprint: String,
        sections: BTreeSet<SemanticId>,
        role: SceneObjectRole,
        clash: ClashInclusion,
    ) -> SceneSourceBinding {
        SceneSourceBinding {
            object_id: 0,
            source,
            related_sources: Vec::new(),
            document_uuid: self.output.manifest.document_uuid.clone(),
            document_revision: self.document.revision(),
            source_operation_id: operation,
            source_fingerprint: fingerprint,
            mesh_fingerprint: String::new(),
            triangle_count: 0,
            world_bounds: Aabb::empty(),
            visible: true,
            sections,
            role,
            clash,
        }
    }
    fn insert(
        &mut self,
        mut object: SceneObject,
        mut binding: SceneSourceBinding,
        preserve_bim_id: bool,
    ) -> Result<(), SceneError> {
        let count = object.mesh.triangles().len() as u64;
        if self.output.manifest.objects.len() as u64 >= self.options.limits.max_objects
            || self
                .triangles
                .checked_add(count)
                .is_none_or(|n| n > self.options.limits.max_triangles)
        {
            return Err(error(
                "scene_limit",
                "Composite object or triangle budget exceeded; no partial scene returned",
            ));
        }
        binding.mesh_fingerprint = checked_mesh_fingerprint(&object)?;
        let id = if preserve_bim_id {
            object.object_id
        } else {
            object_id_for_source(&binding.source)?
        };
        if id == 0 || self.output.manifest.objects.contains_key(&id) {
            return Err(error(
                "object_id_collision",
                format!("ObjectId {id} is zero or collides across typed source namespaces"),
            ));
        }
        object.object_id = id;
        binding.object_id = id;
        if self.options.hidden_sources.contains(&binding.source)
            || binding
                .related_sources
                .iter()
                .any(|s| self.options.hidden_sources.contains(s))
        {
            object.visible = false
        }
        let bounds = object.world_bounds().filter(|b| valid_scene_bounds(*b)).ok_or_else(|| {
            error(
                "object_bounds_missing",
                "Source object has no nonempty world bounds",
            )
        })?;
        binding.triangle_count = count;
        binding.world_bounds = bounds;
        binding.visible = object.visible;
        include_bounds(&mut self.output.manifest.overall_bounds, bounds);
        self.triangles += count;
        self.output.manifest.objects.insert(id, binding);
        self.output.scene.insert(object);
        Ok(())
    }
}

/// Stable across revisions; a collision is an error, never resolved by renumbering.
pub fn object_id_for_source(source: &SourceIdentity) -> Result<ObjectId, SceneError> {
    if let SourceIdentity::Bim { element_id } = source {
        return Ok(element_id.get());
    }
    let digest = Sha256::digest(
        serde_json::to_vec(source).map_err(|e| error("identity_serialization", e.to_string()))?,
    );
    let mut bytes = [0u8; 8];
    bytes.copy_from_slice(&digest[..8]);
    let namespace = match source {
        SourceIdentity::Structural { .. } => 0xe1,
        SourceIdentity::Geo { .. } => 0xe2,
        SourceIdentity::Foundation { .. } => 0xe3,
        SourceIdentity::Joint { .. } | SourceIdentity::JointComponent { .. } => 0xe4,
        SourceIdentity::Bim { .. } => unreachable!(),
    };
    Ok((u64::from_le_bytes(bytes) & 0x00ff_ffff_ffff_ffff) | ((namespace as u64) << 56))
}

fn valid_scene_bounds(bounds: Aabb) -> bool {
    bounds.min.is_finite() && bounds.max.is_finite() && !bounds.is_empty()
}

fn check_manifest_bounds(manifest: &SceneManifest) -> Result<(), SceneError> {
    if manifest.building_bounds.is_some_and(|b| !valid_scene_bounds(b))
        || manifest.overall_bounds.is_some_and(|b| !valid_scene_bounds(b))
        || manifest.section_bounds.values().any(|b| !valid_scene_bounds(*b))
        || manifest.foundation_bounds.values().any(|b| !valid_scene_bounds(*b))
    {
        return Err(error("manifest_bounds", "Scene manifest contains invalid or non-finite bounds"));
    }
    Ok(())
}

fn valid_document_uuid(value: &str) -> bool {
    value.len() == 36
        && value != "00000000-0000-0000-0000-000000000000"
        && value.bytes().enumerate().all(|(i, byte)| {
            if [8, 13, 18, 23].contains(&i) {
                byte == b'-'
            } else {
                byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)
            }
        })
}

/// Check that the current scene and manifest are mutually consistent with the
/// builder's v1 fingerprints and bounded geometry. This is not authentication:
/// without the originating Document a caller cannot prove that a self-consistent
/// manifest's source claims are genuine or current. Object names, exact geometry
/// references and textures are outside the v1 fingerprint contract.
pub fn validate_scene_manifest(scene: &Scene, manifest: &SceneManifest) -> Result<(), SceneError> {
    if manifest.schema_version != 1
        || manifest.coordinate_system != "metre_right_handed_xyz_z_up"
        || !valid_document_uuid(&manifest.document_uuid)
    {
        return Err(error("manifest_identity", "Invalid scene schema, document UUID or coordinate system"));
    }
    if manifest.objects.len() as u64 > MAX_OBJECTS
        || manifest.issues.len() > MAX_ISSUES
        || manifest.section_bounds.len() as u64 > MAX_OBJECTS
        || manifest.foundation_bounds.len() as u64 > MAX_OBJECTS
    {
        return Err(error("scene_limit", "Scene manifest exceeds object, bounds or issue limits"));
    }
    check_manifest_size(manifest)?;
    check_manifest_bounds(manifest)?;
    let scene_object_count = scene.object_ids().take(MAX_OBJECTS as usize + 1).count();
    if scene_object_count as u64 > MAX_OBJECTS {
        return Err(error("scene_limit", "Scene object budget exceeded"));
    }
    if scene_object_count != manifest.objects.len() {
        return Err(error("manifest_object_count", "Scene and manifest object counts differ"));
    }
    let mut total_triangles = 0u64;
    let mut overall = None;
    for id in scene.object_ids() {
        let object = scene.get(id).ok_or_else(|| error("scene_object_missing", "Scene object ID is missing"))?;
        let binding = manifest.objects.get(&id)
            .ok_or_else(|| error("manifest_object_missing", "Scene object has no source binding"))?;
        if id == 0 || object.object_id != id || binding.object_id != id
            || object_id_for_source(&binding.source)? != id
        {
            return Err(error("manifest_object_identity", "Scene key, object and source identities disagree"));
        }
        if binding.document_uuid != manifest.document_uuid
            || binding.document_revision != manifest.document_revision
            || binding.source_operation_id == Some(0)
        {
            return Err(error("manifest_source_revision", "Source binding has a different document or invalid operation"));
        }
        if binding.visible != object.visible {
            return Err(error("manifest_visibility", "Source visibility disagrees with the scene"));
        }
        let count = object.mesh.triangles().len() as u64;
        total_triangles = total_triangles.checked_add(count)
            .filter(|total| *total <= MAX_TRIANGLES)
            .ok_or_else(|| error("scene_limit", "Scene triangle budget exceeded"))?;
        if binding.triangle_count != count {
            return Err(error("manifest_triangle_count", "Source triangle count disagrees with the scene"));
        }
        if checked_mesh_fingerprint(object)? != binding.mesh_fingerprint {
            return Err(error("manifest_mesh_fingerprint", "Source mesh fingerprint disagrees with the scene"));
        }
        let bounds = object.world_bounds()
            .filter(|b| valid_scene_bounds(*b))
            .ok_or_else(|| error("object_bounds_missing", "Scene object has invalid world bounds"))?;
        if !valid_scene_bounds(binding.world_bounds) || binding.world_bounds != bounds {
            return Err(error("manifest_object_bounds", "Source bounds disagree with the scene"));
        }
        include_bounds(&mut overall, bounds);
    }
    if overall != manifest.overall_bounds {
        return Err(error("manifest_overall_bounds", "Scene overall bounds disagree with its objects"));
    }
    if compute_scene_fingerprint_prechecked(scene, manifest)? != manifest.scene_fingerprint {
        return Err(error("manifest_scene_fingerprint", "Scene fingerprint disagrees with current contents"));
    }
    Ok(())
}

pub fn build_document_scene(
    document: &Document,
    cache: &mut GeometryCache,
    options: &SceneBuildOptions,
) -> Result<BuiltScene, SceneError> {
    build_scene(document, cache, options)
}
pub fn build_scene(
    document: &Document,
    cache: &mut GeometryCache,
    options: &SceneBuildOptions,
) -> Result<BuiltScene, SceneError> {
    if options.limits.max_objects == 0
        || options.limits.max_objects > MAX_OBJECTS
        || options.limits.max_triangles == 0
        || options.limits.max_triangles > MAX_TRIANGLES
    {
        return Err(error(
            "invalid_limits",
            "Scene limits must be positive and <=100000 objects / 1000000 triangles",
        ));
    }
    if options.geo_selections.len() > 64 || options.hidden_sources.len() as u64 > MAX_OBJECTS {
        return Err(error(
            "input_limit",
            "Too many GEO selections or hidden sources",
        ));
    }
    // Document is the existing transaction/open-validated authority. Its private
    // invariant checker is not bypassed or reimplemented here; each source
    // display builder additionally validates the geometry that it consumes.
    let manifest = SceneManifest {
        schema_version: 1,
        document_uuid: document.document_uuid.to_string(),
        document_revision: document.revision(),
        coordinate_system: "metre_right_handed_xyz_z_up".into(),
        objects: BTreeMap::new(),
        building_bounds: None,
        overall_bounds: None,
        section_bounds: BTreeMap::new(),
        foundation_bounds: BTreeMap::new(),
        issues: Vec::new(),
        scene_fingerprint: String::new(),
    };
    let mut composer = Composer {
        document,
        options,
        output: BuiltScene {
            scene: Scene::new(),
            manifest,
        },
        triangles: 0,
    };
    composer.issue(
        "approximate_mesh",
        None,
        "Diagnostic meshes are derived display geometry, not exact BRep or engineering approval.",
    )?;
    if options.include_bim {
        compose_bim(&mut composer, cache)?
    }
    if options.include_structural {
        compose_structural(&mut composer)?
    }
    if options.include_geo_context || options.include_foundations {
        compose_geo(&mut composer)?
    }
    if options.include_foundations {
        compose_authored_foundations(&mut composer)?
    }
    if document.structural_configurator().snapshots().len() != 0
        || document.geo_foundation().snapshots().len() != 0
        || document.foundation_structural().snapshots().len() != 0
    {
        composer.issue("analysis_overlays_not_requested",None,"Stored analysis snapshots are retained by Document; this composition shows current source geometry without legacy result overlays or new solver calls.")?;
    }
    for hidden in &options.hidden_sources {
        if !composer
            .output
            .manifest
            .objects
            .values()
            .any(|binding| &binding.source == hidden || binding.related_sources.contains(hidden))
        {
            composer.issue(
                "hidden_source_not_present",
                Some(hidden.clone()),
                "Hidden source is not in this composite scene",
            )?
        }
    }
    check_manifest_bounds(&composer.output.manifest)?;
    composer.output.manifest.scene_fingerprint =
        compute_scene_fingerprint(&composer.output.scene, &composer.output.manifest)?;
    Ok(composer.output)
}

fn clone_object(object: &SceneObject) -> SceneObject {
    let mut result = SceneObject::new(
        object.object_id,
        object.name.clone(),
        Mesh::new(object.mesh.triangles().to_vec()),
    );
    result.transform = object.transform;
    result.visible = object.visible;
    result.selected = object.selected;
    result.highlighted = object.highlighted;
    result.color = object.color;
    result.exact_geometry = object.exact_geometry.clone();
    result.render_texture = object.render_texture.clone();
    result
}
fn include_bounds(target: &mut Option<Aabb>, bounds: Aabb) {
    if bounds.is_empty() {
        return;
    }
    if let Some(existing) = target {
        for i in 0..8 {
            existing.include_point(bounds.corner(i))
        }
    } else {
        *target = Some(bounds)
    }
}
fn compose_bim(composer: &mut Composer<'_>, cache: &mut GeometryCache) -> Result<(), SceneError> {
    if composer.document.elements().len() as u64 > composer.options.limits.max_objects {
        return Err(error(
            "bim_object_limit",
            "Document element count exceeds scene object admission before cache rebuild",
        ));
    }
    // UUID/revision alone do not distinguish divergent legitimate Document
    // clones. Rebuild this derived cache cold against the exact supplied head.
    cache.invalidate_all();
    cache.set_show_opening_volumes(composer.options.include_symbols);
    cache.rebuild(composer.document);
    let mut total = 0u64;
    for object in cache.scene().objects() {
        total = total
            .checked_add(object.mesh.triangles().len() as u64)
            .ok_or_else(|| error("triangle_overflow", "BIM count overflow"))?
    }
    if total > composer.options.limits.max_triangles {
        return Err(error(
            "bim_triangle_limit",
            "Current BIM cache exceeds composite triangle budget",
        ));
    }
    for failure in cache.geometry_errors() {
        composer.issue(
            "bim_geometry_unavailable",
            Some(SourceIdentity::Bim {
                element_id: failure.element_id,
            }),
            failure.to_string(),
        )?
    }
    for (id, message) in cache.resolution_errors() {
        composer.issue(
            "bim_resolution_unavailable",
            Some(SourceIdentity::Bim { element_id: id }),
            message,
        )?
    }
    for projected in cache.projected_elements() {
        let source = SourceIdentity::Bim {
            element_id: projected.element_id,
        };
        let Some(object) = cache.scene().get(projected.object_id) else {
            continue;
        };
        let element = composer
            .document
            .element(projected.element_id)
            .ok_or_else(|| {
                error(
                    "bim_source_missing",
                    "Projected BIM source is absent from current Document",
                )
            })?;
        let opening = matches!(
            element.kind,
            ai_revit_core::ElementKind::Opening(_)
                | ai_revit_core::ElementKind::PolygonalOpening(_)
        );
        if opening && !composer.options.include_symbols {
            continue;
        }
        let record = cache.record(projected.element_id).ok_or_else(|| {
            error(
                "cache_binding_missing",
                "Projected BIM object has no geometry source record",
            )
        })?;
        if !record.valid {
            return Err(error(
                "cache_binding_invalid",
                "Projected BIM object has an invalid record",
            ));
        }
        if let Some(bounds) = object.world_bounds() {
            include_bounds(&mut composer.output.manifest.building_bounds, bounds)
        }
        let (role, clash) = if opening {
            composer.issue("opening_volume_is_display_proxy",Some(source.clone()),"An opening is a source void; its optional display mesh cannot act as a solid collision obstacle")?;
            (
                SceneObjectRole::DisplayProxy,
                ClashInclusion::Excluded {
                    reason: "Opening void display volume is not physical geometry".into(),
                },
            )
        } else {
            (SceneObjectRole::ModelGeometry, ClashInclusion::Included)
        };
        let binding = composer.binding(
            source,
            None,
            record.geometry_fingerprint.clone(),
            BTreeSet::new(),
            role,
            clash,
        );
        composer.insert(clone_object(object), binding, true)?;
    }
    Ok(())
}

fn compose_structural(composer: &mut Composer<'_>) -> Result<(), SceneError> {
    let document = composer.document;
    let joint_geometry = joints::JointSceneGeometry::from_document(document)?;
    let Some(state) = document.structural_configurator().current() else {
        return Ok(());
    };
    state
        .validate()
        .map_err(|e| error("structural_binding", e.to_string()))?;
    if state
        .generated
        .members
        .len()
        .saturating_add(state.generated.surfaces.len()) as u64
        > composer.options.limits.max_objects
    {
        return Err(error(
            "structural_object_limit",
            "Generated physical objects exceed scene object admission",
        ));
    }
    let render_options = structural::ScRenderOptions {
        mode: if composer.options.structural_frame_only {
            structural::ScViewMode::Frame
        } else {
            structural::ScViewMode::Architectural
        },
        hide_cladding: composer.options.structural_frame_only,
        cladding_alpha: 1.0,
        ..Default::default()
    };
    let mut rendered = structural::build_scene(&state.generated, &render_options)
        .map_err(|e| error("structural_projection", e))?;
    if let Some(bounds) = rendered.overall_bounds.filter(|_| !joint_geometry.is_present()) {
        include_bounds(&mut composer.output.manifest.building_bounds, bounds)
    }
    if !joint_geometry.is_present() {
        composer.output.manifest.section_bounds = rendered.section_bounds.clone();
    }
    for message in &rendered.status {
        composer.issue("structural_display_status", None, message.clone())?
    }
    let owners: BTreeMap<ObjectId, BTreeSet<SemanticId>> = rendered
        .by_section
        .iter()
        .flat_map(|(section, ids)| ids.iter().map(move |id| (*id, section.clone())))
        .fold(BTreeMap::new(), |mut map, (id, section)| {
            map.entry(id).or_default().insert(section);
            map
        });
    let ids: Vec<_> = rendered.scene.object_ids().collect();
    for id in ids {
        let pick = rendered.picks.get(&id).ok_or_else(|| {
            error(
                "structural_pick_missing",
                "Source builder omitted semantic pick",
            )
        })?;
        let (kind, semantic_id, role) = match pick {
            structural::ScPick::Member(id) => (
                StructuralSourceKind::Member,
                id.clone(),
                SceneObjectRole::ModelGeometry,
            ),
            structural::ScPick::Surface(id) => (
                StructuralSourceKind::Surface,
                id.clone(),
                SceneObjectRole::ModelGeometry,
            ),
            structural::ScPick::Node(id) => (
                StructuralSourceKind::Node,
                id.clone(),
                SceneObjectRole::DisplaySymbol,
            ),
            structural::ScPick::Section(id) => (
                StructuralSourceKind::Section,
                id.clone(),
                SceneObjectRole::DisplayProxy,
            ),
            structural::ScPick::Interface(id) => (
                StructuralSourceKind::Interface,
                id.clone(),
                SceneObjectRole::DisplaySymbol,
            ),
            structural::ScPick::Support(id) => (
                StructuralSourceKind::Support,
                id.clone(),
                SceneObjectRole::DisplaySymbol,
            ),
            _ => {
                return Err(error(
                    "unexpected_structural_overlay",
                    "Base builder unexpectedly produced an analysis overlay",
                ));
            }
        };
        if !composer.options.include_symbols
            && matches!(
                role,
                SceneObjectRole::DisplaySymbol | SceneObjectRole::DisplayProxy
            )
        {
            continue;
        }
        let source = SourceIdentity::Structural {
            building_id: state.generated.id.clone(),
            kind,
            semantic_id: semantic_id.clone(),
        };
        let mut role = role;
        let mut clash = if role == SceneObjectRole::ModelGeometry {
            ClashInclusion::Included
        } else {
            ClashInclusion::Excluded {
                reason: "Display marker/proxy is not a physical obstacle".into(),
            }
        };
        let prepared_body = if kind == StructuralSourceKind::Member {
            joint_geometry.prepared_member(&semantic_id)
        } else {
            None
        };
        let fingerprint = if kind == StructuralSourceKind::Member {
            let member = state
                .generated
                .members
                .get(&semantic_id)
                .ok_or_else(|| error("member_missing", "Generated member missing"))?;
            let profile = state
                .generated
                .profiles
                .iter()
                .find(|p| p.id == member.profile_id)
                .ok_or_else(|| error("profile_missing", "Generated member profile missing"))?;
            if profile.visualization.is_none() {
                role = SceneObjectRole::UnverifiedGeometry;
                clash=ClashInclusion::Excluded{reason:"Profile visualization absent; illustrative axis cylinder is not physical clash geometry".into()};
                composer.issue("member_profile_unverified",Some(source.clone()),"No authored profile visualization; retained illustrative axis is not collision evidence")?;
            }
            if let Some(body) = prepared_body {
                source_hash(&(member, profile, &state.generated.graph_fingerprint,
                    &body.geometry_fingerprint, &body.provenance))?
            } else {
                source_hash(&(member, profile, &state.generated.graph_fingerprint))?
            }
        } else if kind == StructuralSourceKind::Surface {
            role = SceneObjectRole::UnverifiedGeometry;
            clash=ClashInclusion::Excluded{reason:"Open generated face has no authored solid thickness; volume clash is unverified".into()};
            composer.issue("open_surface_clash_unverified",Some(source.clone()),"Generated surface is a real open face. It remains rendered, but is not a closed solid and is not a passed volume-clash check")?;
            source_hash(&(
                state.generated.surfaces.get(&semantic_id),
                &state.generated.graph_fingerprint,
            ))?
        } else {
            state.generated.graph_fingerprint.clone()
        };
        let mut binding = composer.binding(
            source,
            Some(state.source_revision.operation_id.get()),
            fingerprint,
            owners.get(&id).cloned().unwrap_or_default(),
            role,
            clash,
        );
        let mut object = rendered
            .scene
            .remove(id)
            .ok_or_else(|| error("object_missing", "Generated object disappeared"))?;
        if let Some(body) = prepared_body {
            joints::replace_member_body(&mut object, body)?;
            binding.related_sources = joint_geometry.related_sources(body)?;
        }
        if joint_geometry.is_present()
            && matches!(kind, StructuralSourceKind::Member | StructuralSourceKind::Surface)
        {
            joints::include_physical_bounds(composer, &object, &binding.sections)?;
        }
        composer.insert(object, binding, false)?;
    }
    joint_geometry.append_components(composer)?;
    Ok(())
}

fn compose_geo(composer: &mut Composer<'_>) -> Result<(), SceneError> {
    let document = composer.document;
    let state = document.geo_state();
    if state.records.models.is_empty() || !composer.options.include_geo_context {
        return Ok(());
    }
    let mut selections = BTreeMap::new();
    if composer.options.geo_selections.is_empty() {
        if let Some(layout) = document.geo_foundation().layout() {
            for selection in layout.input.ground_links.values() {
                selections.insert(
                    (selection.model_id.clone(), selection.scenario_id.clone()),
                    selection.clone(),
                );
            }
        }
    } else {
        for selection in &composer.options.geo_selections {
            if selections
                .insert(
                    (selection.model_id.clone(), selection.scenario_id.clone()),
                    selection.clone(),
                )
                .is_some()
            {
                return Err(error(
                    "duplicate_geo_selection",
                    "Duplicate explicit model/scenario selection",
                ));
            }
        }
    }
    if selections.is_empty() {
        composer.issue("geo_selection_required",None,"GEO records exist but no explicit scenario or authored layout ground link was requested; no dry-ground or layer geometry is invented")?;
        return Ok(());
    }
    if selections.len() > 64 {
        return Err(error(
            "geo_selection_limit",
            "At most 64 explicit ground closures can be composed",
        ));
    }
    let mut selected_models = BTreeSet::new();
    for selection in selections.values() {
        if !selected_models.insert(selection.model_id.clone()) {
            return Err(error(
                "multiple_geo_scenarios_for_model",
                "One scene can select only one explicit scenario per GroundModel; select the desired closure instead of overlapping alternative scenarios",
            ));
        }
    }
    for selection in selections.into_values() {
        let head = state.head_revision.clone().ok_or_else(|| {
            error(
                "geo_revision_missing",
                "Authored GEO has no source revision",
            )
        })?;
        let snapshot = geo_core::make_geo_snapshot(
            state,
            geo_core::GeoSnapshotId::new("direct-render-current")
                .map_err(|e| error("geo_snapshot", e.to_string()))?,
            &selection,
            head,
        )
        .map_err(|e| error("geo_snapshot", e.to_string()))?;
        let scenario_id = selection.scenario_id.as_ref().ok_or_else(|| {
            error(
                "geo_scenario_required",
                "Missing scenario is never interpreted as dry ground",
            )
        })?;
        let scenario = snapshot.records.scenarios.get(scenario_id).ok_or_else(|| {
            error(
                "geo_scenario_missing",
                "Selected authored water scenario is missing",
            )
        })?;
        let resolved = geo_core::resolve_geo_scenario(&snapshot, scenario)
            .map_err(|e| error("geo_resolution", e.to_string()))?;
        let options = geo::GeoRenderOptions {
            view: geo::GeoViewMode::Ground3D,
            show_terrain: composer.options.show_geo_terrain,
            show_foundations: false,
            show_boreholes: composer.options.include_symbols,
            show_water: composer.options.include_symbols,
            ..Default::default()
        };
        // The legacy show_terrain=false path omits its mesh. Build the canonical
        // source set once, then apply the requested presentation visibility so
        // source IDs, geometry and collision scope never depend on this toggle.
        let mut source_options = options.clone();
        source_options.show_terrain = true;
        let input = geo::GeoFoundationRenderInput {
            state,
            resolved: &resolved,
            snapshot_is_stored: false,
            layout: None,
            ground_map: None,
            foundation_snapshot: None,
            options: &source_options,
            selection: None,
        };
        let mut rendered = geo::scene(&input).map_err(|e| error("geo_projection", e))?;
        for message in &rendered.status {
            composer.issue("geo_display_status", None, message.clone())?
        }
        let ids: Vec<_> = rendered.scene.object_ids().collect();
        for id in ids {
            let pick = rendered.picks.get(&id).ok_or_else(|| {
                error("geo_pick_missing", "GEO source builder omitted typed pick")
            })?;
            let (source, symbol) = geo_source(pick)?;
            if symbol && !composer.options.include_symbols {
                continue;
            }
            let open = matches!(
                &source,
                SourceIdentity::Geo {
                    kind: GeoSourceKind::TerrainTriangle | GeoSourceKind::Contact,
                    ..
                }
            );
            let role = if symbol {
                SceneObjectRole::DisplaySymbol
            } else {
                SceneObjectRole::GeoContext
            };
            let clash = if symbol {
                ClashInclusion::Excluded {
                    reason: "GEO marker is a display symbol, not an authored solid".into(),
                }
            } else if open && composer.options.geo_in_clash {
                composer.issue("open_geo_surface_clash_unverified",Some(source.clone()),"Requested GEO participant is an open terrain/contact surface; it cannot become a solid soil barrier or a passed volume-clash check")?;
                ClashInclusion::Excluded{reason:"Open GEO surface has no closed authored volume; requested volume clash is unverified".into()}
            } else if composer.options.geo_in_clash {
                ClashInclusion::Included
            } else {
                ClashInclusion::Excluded{reason:"GEO is explicit context; geo_in_clash=false. No soil is silently a solid obstacle".into()}
            };
            let fingerprint =
                source_hash(&(&source, &rendered.source_fingerprint, &resolved.scenario))?;
            let binding = composer.binding(
                source,
                Some(snapshot.source_revision.operation_id),
                fingerprint,
                BTreeSet::new(),
                role,
                clash,
            );
            let mut object = rendered
                .scene
                .remove(id)
                .ok_or_else(|| error("geo_object_missing", "GEO object disappeared"))?;
            if !options.show_terrain && matches!(pick, geo::GeoPick::TerrainTriangle { .. }) {
                object.visible = false
            }
            composer.insert(object, binding, false)?;
        }
    }
    Ok(())
}

fn geo_source(pick: &geo::GeoPick) -> Result<(SourceIdentity, bool), SceneError> {
    use geo::GeoPick;
    let (model_id, kind, ids, symbol) = match pick {
        GeoPick::TerrainTriangle {
            model_id,
            triangle_id,
        } => (
            model_id,
            GeoSourceKind::TerrainTriangle,
            vec![("triangle_id", triangle_id.to_string())],
            false,
        ),
        GeoPick::LayerVolume {
            model_id,
            triangle_id,
            horizon_id,
            ige_id,
        } => (
            model_id,
            GeoSourceKind::LayerVolume,
            vec![
                ("triangle_id", triangle_id.to_string()),
                ("horizon_id", horizon_id.to_string()),
                ("ige_id", ige_id.to_string()),
            ],
            false,
        ),
        GeoPick::Contact {
            model_id,
            horizon_id,
            ige_id,
        } => (
            model_id,
            GeoSourceKind::Contact,
            vec![
                ("horizon_id", horizon_id.to_string()),
                ("ige_id", ige_id.to_string()),
            ],
            false,
        ),
        GeoPick::Borehole {
            model_id,
            borehole_id,
        } => (
            model_id,
            GeoSourceKind::Borehole,
            vec![("borehole_id", borehole_id.to_string())],
            true,
        ),
        GeoPick::BoreholeInterval {
            model_id,
            borehole_id,
            interval_id,
        } => (
            model_id,
            GeoSourceKind::BoreholeInterval,
            vec![
                ("borehole_id", borehole_id.to_string()),
                ("interval_id", interval_id.to_string()),
            ],
            true,
        ),
        GeoPick::ContactUnknown {
            model_id,
            horizon_id,
            borehole_id,
            state,
        } => (
            model_id,
            GeoSourceKind::ContactUnknown,
            vec![
                ("horizon_id", horizon_id.to_string()),
                ("borehole_id", borehole_id.to_string()),
                ("parameter_state", format!("{state:?}")),
            ],
            true,
        ),
        GeoPick::WaterObservation {
            model_id,
            scenario_id,
            observation_id,
        } => (
            model_id,
            GeoSourceKind::WaterObservation,
            vec![
                ("scenario_id", scenario_id.to_string()),
                ("observation_id", observation_id.to_string()),
            ],
            true,
        ),
        GeoPick::UnknownZone { model_id, index } => (
            model_id,
            GeoSourceKind::UnknownZone,
            vec![("zone_index", index.to_string())],
            true,
        ),
        GeoPick::Section {
            model_id,
            section_id,
        } => (
            model_id,
            GeoSourceKind::Section,
            vec![("section_id", section_id.to_string())],
            true,
        ),
        GeoPick::Ige { model_id, ige_id } => (
            model_id,
            GeoSourceKind::Ige,
            vec![("ige_id", ige_id.to_string())],
            true,
        ),
        GeoPick::Soil { model_id, soil_id } => (
            model_id,
            GeoSourceKind::Soil,
            vec![("soil_id", soil_id.to_string())],
            true,
        ),
        _ => {
            return Err(error(
                "unexpected_geo_overlay",
                "Ground-only source builder unexpectedly emitted a foundation result overlay",
            ));
        }
    };
    Ok((
        SourceIdentity::Geo {
            model_id: model_id.clone(),
            kind,
            record_ids: ids
                .into_iter()
                .map(|(key, value)| (key.into(), value))
                .collect(),
        },
        symbol,
    ))
}

fn authored_prism(
    source: &SourceIdentity,
    center_base: [f64; 3],
    size: [f64; 3],
    rotation: f64,
) -> Result<SceneObject, SceneError> {
    if center_base
        .iter()
        .chain(size.iter())
        .any(|v| !v.is_finite())
        || size.iter().any(|v| *v <= 0.0)
        || !rotation.is_finite()
    {
        return Err(error(
            "foundation_dimensions",
            "Foundation geometry requires explicit positive finite dimensions",
        ));
    }
    // This cuboid represents an ACTUAL authored rectangular raft/strip/tier;
    // its dimensions are never obtained from an AABB or an illustrative proxy.
    let mut object = SceneObject::new(
        object_id_for_source(source)?,
        format!("Foundation {source:?}"),
        Mesh::cuboid(Vec3::new(size[0], size[1], size[2])),
    );
    object.transform = viewer_core::Transform3::new(
        Vec3::new(
            center_base[0],
            center_base[1],
            center_base[2] + size[2] * 0.5,
        ),
        viewer_core::Quat::from_axis_angle(Vec3::Z, rotation),
        Vec3::new(1.0, 1.0, 1.0),
    );
    object.color = [0.68, 0.71, 0.76, 1.0];
    Ok(object)
}

fn add_foundation(
    composer: &mut Composer<'_>,
    object: SceneObject,
    mut binding: SceneSourceBinding,
) -> Result<(), SceneError> {
    let SourceIdentity::Foundation { foundation_id, .. } = &binding.source else {
        return Err(error(
            "foundation_source",
            "Unexpected foundation source kind",
        ));
    };
    let existing: Vec<ObjectId> = composer
        .output
        .manifest
        .objects
        .iter()
        .filter_map(|(id, b)| {
            matches!(&b.source,SourceIdentity::Foundation{foundation_id:id,..}if id==foundation_id)
                .then_some(*id)
        })
        .collect();
    if !existing.is_empty() {
        let id = existing[0];
        let known = composer.output.scene.get(id).ok_or_else(|| {
            error(
                "foundation_binding_missing",
                "Foundation manifest object is absent",
            )
        })?;
        // Compare actual world-space authored shape, not just equal AABBs.
        if existing.len() != 1
            || known.mesh.triangles() != object.mesh.triangles()
            || known.transform != object.transform
        {
            let reason = "Contradictory authored foundation shapes are retained separately; their volume-clash interpretation is unverified";
            composer.issue(
                "foundation_definition_conflict",
                Some(binding.source.clone()),
                format!("Foundation {foundation_id}: {reason}"),
            )?;
            for id in existing {
                let prior = composer.output.manifest.objects.get_mut(&id).unwrap();
                prior.role = SceneObjectRole::UnverifiedGeometry;
                prior.clash = ClashInclusion::Excluded {
                    reason: reason.into(),
                };
            }
            binding.role = SceneObjectRole::UnverifiedGeometry;
            binding.clash = ClashInclusion::Excluded {
                reason: reason.into(),
            };
            let bounds = object
                .world_bounds()
                .ok_or_else(|| error("foundation_bounds", "Conflicting foundation has no bound"))?;
            let prior = composer
                .output
                .manifest
                .foundation_bounds
                .entry(foundation_id.clone())
                .or_insert(bounds);
            *prior = prior.union(bounds);
            return composer.insert(object, binding, false);
        }
        let old = composer.output.manifest.objects.get_mut(&id).unwrap();
        if composer.options.hidden_sources.contains(&binding.source) {
            composer.output.scene.get_mut(id).unwrap().visible = false;
            old.visible = false;
        }
        old.related_sources.push(binding.source);
        old.sections.extend(binding.sections);
        old.source_fingerprint =
            source_hash(&(&old.source_fingerprint, &binding.source_fingerprint))?;
        return Ok(());
    }
    let bounds = object
        .world_bounds()
        .ok_or_else(|| error("foundation_bounds", "Foundation source has no finite bound"))?;
    let existing = composer
        .output
        .manifest
        .foundation_bounds
        .entry(foundation_id.clone())
        .or_insert(bounds);
    *existing = existing.union(bounds);
    composer.insert(object, binding, false)
}

fn compose_authored_foundations(composer: &mut Composer<'_>) -> Result<(), SceneError> {
    let document = composer.document;
    if let Some(layout) = document.geo_foundation().layout() {
        foundation_core::derive_layout_geometry(&layout.input.layout)
            .map_err(|e| error("foundation_layout", e.to_string()))?;
        let fingerprint = layout.input_fingerprint.clone();
        for placement in &layout.input.layout.elements {
            let origin = FoundationOrigin::GeoLayout {
                layout_id: layout.input.layout.id.clone(),
                tier_id: None,
            };
            let (id, center, size, rotation) = match placement {
                foundation_core::FoundationPlacement::Raft {
                    id,
                    center_m,
                    length_x_m,
                    width_y_m,
                    thickness_m,
                }
                | foundation_core::FoundationPlacement::Isolated {
                    id,
                    center_m,
                    length_x_m,
                    width_y_m,
                    thickness_m,
                } => (id, center_m, [*length_x_m, *width_y_m, *thickness_m], 0.0),
                foundation_core::FoundationPlacement::Strip {
                    id,
                    center_m,
                    length_m,
                    width_m,
                    rotation_rad,
                    thickness_m,
                } => (
                    id,
                    center_m,
                    [*length_m, *width_m, *thickness_m],
                    *rotation_rad,
                ),
                foundation_core::FoundationPlacement::Stepped { id, tiers } => {
                    for tier in tiers {
                        let source = SourceIdentity::Foundation {
                            foundation_id: id.to_string(),
                            origin: FoundationOrigin::GeoLayout {
                                layout_id: layout.input.layout.id.clone(),
                                tier_id: Some(tier.id.clone()),
                            },
                        };
                        let object = authored_prism(
                            &source,
                            tier.center_m,
                            [tier.length_x_m, tier.width_y_m, tier.thickness_m],
                            0.0,
                        )?;
                        let binding = composer.binding(
                            source,
                            Some(layout.source_revision.operation_id.get()),
                            fingerprint.clone(),
                            BTreeSet::new(),
                            SceneObjectRole::ModelGeometry,
                            ClashInclusion::Included,
                        );
                        // Distinct authored tiers are one foundation's separate
                        // physical components, not duplicate alternative inputs.
                        let bounds = object
                            .world_bounds()
                            .ok_or_else(|| error("foundation_bounds", "Tier has no bound"))?;
                        let prior = composer
                            .output
                            .manifest
                            .foundation_bounds
                            .entry(id.to_string())
                            .or_insert(bounds);
                        *prior = prior.union(bounds);
                        composer.insert(object, binding, false)?;
                    }
                    continue;
                }
            };
            let source = SourceIdentity::Foundation {
                foundation_id: id.to_string(),
                origin,
            };
            let object = authored_prism(&source, *center, size, rotation)?;
            let binding = composer.binding(
                source,
                Some(layout.source_revision.operation_id.get()),
                fingerprint.clone(),
                BTreeSet::new(),
                SceneObjectRole::ModelGeometry,
                ClashInclusion::Included,
            );
            add_foundation(composer, object, binding)?;
        }
    }
    if let Some(state) = document.structural_configurator().current() {
        for group in state.foundation_groups.values() {
            let source = SourceIdentity::Foundation {
                foundation_id: group.foundation_id.to_string(),
                origin: FoundationOrigin::ConfiguredGroup {
                    building_id: state.generated.id.clone(),
                },
            };
            let geometry = &group.input.geometry;
            let object = authored_prism(
                &source,
                group.reference_point_m,
                [
                    geometry.width_x_m,
                    geometry.length_y_m,
                    geometry.thickness_m,
                ],
                0.0,
            )?;
            let binding = composer.binding(
                source,
                Some(state.source_revision.operation_id.get()),
                source_hash(group)?,
                group.member_section_ids.clone(),
                SceneObjectRole::ModelGeometry,
                ClashInclusion::Included,
            );
            add_foundation(composer, object, binding)?;
        }
    }
    if let Some(input) = document.foundation_structural().input() {
        let _ = input;
        composer.issue("stage1_structural_not_composed",None,"Legacy Stage1 frame/foundation display proxies are not physical scene fallbacks. Use an authored GEO FoundationLayout or configured foundation group; Stage1 input remains retained by Document")?;
    }
    Ok(())
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum FitTarget {
    Building,
    Section { section_id: SemanticId },
    Foundation { foundation_id: String },
    All,
}
#[derive(Clone, Debug)]
pub struct FittedCamera {
    pub camera: Camera,
    pub vertical_span_m: f64,
    pub bounds: Aabb,
}

fn target_bounds(manifest: &SceneManifest, target: &FitTarget) -> Result<Aabb, SceneError> {
    let bounds = match target {
        FitTarget::Building => manifest.building_bounds,
        FitTarget::Section { section_id } => manifest.section_bounds.get(section_id).copied(),
        FitTarget::Foundation { foundation_id } => {
            manifest.foundation_bounds.get(foundation_id).copied()
        }
        FitTarget::All => manifest.overall_bounds,
    }
    .ok_or_else(|| {
        error(
            "fit_target_missing",
            "Requested fit target has no authored source bounds",
        )
    })?;
    if bounds.is_empty() || !bounds.min.is_finite() || !bounds.max.is_finite() {
        return Err(error(
            "fit_bounds_invalid",
            "Fit target must have finite nonempty bounds",
        ));
    }
    Ok(bounds)
}
pub fn fit_camera(
    manifest: &SceneManifest,
    target: &FitTarget,
    width: u32,
    height: u32,
) -> Result<Camera, SceneError> {
    if width == 0 || height == 0 || width > 4096 || height > 4096 {
        return Err(error(
            "fit_viewport",
            "Fit size must be nonzero and <=4096 each axis",
        ));
    }
    let bounds = target_bounds(manifest, target)?;
    let center = bounds.center();
    let radius = bounds.extent().length().max(0.01);
    let mut camera = Camera::new(CameraState {
        position: center + Vec3::new(1.0, -1.0, 1.0).normalized() * (radius * 3.0 + 1.0),
        target: center,
        pivot: center,
        up: Vec3::Z,
        projection: Default::default(),
        vertical_fov_degrees: 45.0,
        near: 0.001,
        far: radius * 20.0 + 10.0,
    })
    .map_err(|e| error("fit_camera", e.to_string()))?;
    camera
        .fit_bounds(bounds, Viewport::new(width as f64, height as f64), 1.12)
        .map_err(|e| error("fit_camera", e.to_string()))?;
    // The existing fit clamps its limiting angle and leaves near/far unchanged.
    // Correct the narrow-aspect case using actual eight-corner inequalities.
    let forward = camera.forward();
    let right = camera.right();
    let up = camera.camera_up();
    let tan_v = (camera.state().vertical_fov_degrees.to_radians() * 0.5).tan();
    let tan_h = tan_v * width as f64 / height as f64;
    let mut distance = (center - camera.state().position).dot(forward).max(0.01);
    for index in 0..8 {
        let point = bounds.corner(index) - center;
        distance = distance.max(1.12 * point.dot(right).abs() / tan_h - point.dot(forward));
        distance = distance.max(1.12 * point.dot(up).abs() / tan_v - point.dot(forward));
    }
    let mut state = camera.state();
    state.position = center - forward * distance;
    let mut min_depth = f64::INFINITY;
    let mut max_depth = f64::NEG_INFINITY;
    for index in 0..8 {
        let depth = (bounds.corner(index) - state.position).dot(forward);
        min_depth = min_depth.min(depth);
        max_depth = max_depth.max(depth);
    }
    if !min_depth.is_finite() || !max_depth.is_finite() || min_depth <= 0.0 {
        return Err(error(
            "fit_depth_invalid",
            "Fitted source bounds do not have finite positive depth",
        ));
    }
    let padding = (radius * 0.05)
        .max(max_depth.abs() * 64.0 * f64::EPSILON)
        .max(0.001);
    state.near = (min_depth * 0.5).max(f64::MIN_POSITIVE);
    state.far = max_depth + padding;
    camera = Camera::new(state).map_err(|e| error("fit_camera", e.to_string()))?;
    Ok(camera)
}
pub fn fit_orthographic_camera(
    manifest: &SceneManifest,
    target: &FitTarget,
    width: u32,
    height: u32,
) -> Result<FittedCamera, SceneError> {
    let bounds = target_bounds(manifest, target)?;
    let camera = fit_camera(manifest, target, width, height)?;
    let center = bounds.center();
    let aspect = width as f64 / height as f64;
    let mut half_span = 0.0_f64;
    for index in 0..8 {
        let relative = bounds.corner(index) - center;
        half_span = half_span
            .max(relative.dot(camera.camera_up()).abs())
            .max(relative.dot(camera.right()).abs() / aspect);
    }
    let vertical_span_m = (2.0 * half_span * 1.12).max(0.0001);
    if !vertical_span_m.is_finite() {
        return Err(error("fit_span_invalid", "Orthographic span is not finite"));
    }
    Ok(FittedCamera {
        camera,
        vertical_span_m,
        bounds,
    })
}
