//! Source-bound transient vector projections from the current Scene into KM sheets.
//!
//! This crate never creates geometry or mutates a Document. It reads the exact
//! Scene objects and source manifest supplied by the caller, delegates the
//! authoritative DraftSnapshot to an existing SheetSourceResolver, and appends
//! bounded transient vector entities.

use cad_scene_core::{SceneManifest, SceneObjectRole, SceneSourceBinding, SourceIdentity, StructuralSourceKind};
use drafting_core::{DraftEntity, DraftEntityId, DraftLayer, DraftSnapshot, DraftStyle, DrawingPlane, EntityGeometry, LayerId, Point2};
use drawing_sheets::{ProjectionEntitySource, ProjectionProvenance, ProjectionSource, ResolvedSheetView, ResolvedSheetViewWithProvenance, SheetLoss, SheetSourceResolver, SheetsError, SheetsResult, ViewSourceRef, MAX_SOURCE_ENTITIES};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::io::{self, Write};
use viewer_core::{ObjectId, Scene, SceneObject, Vec3};

pub const PROJECTION_ALGORITHM_VERSION: &str = "cad-scene-feature-hlr-v1";
const FEATURE_EDGE_COSINE: f64 = 0.9995;
const PARAMETER_EPSILON: f64 = 1.0e-12;
const PLANE_AXIS_TOLERANCE: f64 = 1.0e-8;
const MAX_ABS_COORDINATE_M: f64 = 1.0e12;
const MAX_PROJECTION_VIEWS: usize = 128;
const MAX_PROJECTION_SOURCE_REQUESTS: usize = 25_000;
const MAX_MANIFEST_SOURCE_BINDINGS: usize = 100_000;
const MAX_MANIFEST_RELATED_IDENTITIES: usize = 250_000;
const MAX_ESTIMATED_WORKING_BYTES: u64 = 256 * 1024 * 1024;
const ESTIMATED_BYTES_PER_TRIANGLE: u64 = 1024;
const ESTIMATED_BYTES_PER_OUTPUT_ENTITY: u64 = 512;
const MAX_DEPTH_TOLERANCE_M: f64 = 1.0e-3;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectionPreset { Plan, Front, Side, Isometric }

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SectionPlane { pub origin_m: [f64; 3], pub normal: [f64; 3] }

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectionSpec {
    pub preset: ProjectionPreset,
    pub sources: BTreeSet<SourceIdentity>,
    /// Fingerprint of the authoritative DraftSnapshot captured for this view.
    /// It is mandatory when the ProjectionJob is frozen.
    pub expected_input_snapshot_fingerprint: Option<String>,
    pub section_plane: Option<SectionPlane>,
}
impl ProjectionSpec {
    pub fn new(preset: ProjectionPreset, sources: BTreeSet<SourceIdentity>) -> Self {
        Self { preset, sources, expected_input_snapshot_fingerprint: None, section_plane: None }
    }
    pub fn with_expected_input_snapshot_fingerprint(mut self, fingerprint: impl Into<String>) -> Self {
        self.expected_input_snapshot_fingerprint = Some(fingerprint.into());
        self
    }
    pub fn with_section_plane(mut self, section_plane: SectionPlane) -> Self {
        self.section_plane = Some(section_plane);
        self
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProjectionLimits {
    pub max_selected_objects: u64,
    pub max_input_triangles: u64,
    pub max_unique_edges: u64,
    pub max_edge_triangle_tests: u64,
    pub max_output_entities: u64,
}
impl Default for ProjectionLimits {
    fn default() -> Self {
        Self { max_selected_objects: 2_000, max_input_triangles: 100_000,
            max_unique_edges: 300_000, max_edge_triangle_tests: 50_000_000,
            max_output_entities: MAX_SOURCE_ENTITIES as u64 }
    }
}

/// Immutable Document/Scene closure plus explicit per-view source selections.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectionJob {
    pub document_uuid: String,
    pub document_revision: u64,
    pub scene_fingerprint: String,
    #[serde(with = "view_map_serde")]
    pub views: BTreeMap<ViewSourceRef, ProjectionSpec>,
    pub limits: ProjectionLimits,
}
impl ProjectionJob {
    pub fn new(manifest: &SceneManifest, views: BTreeMap<ViewSourceRef, ProjectionSpec>, limits: ProjectionLimits) -> Result<Self, ProjectionError> {
        let job = Self { document_uuid: manifest.document_uuid.clone(), document_revision: manifest.document_revision,
            scene_fingerprint: manifest.scene_fingerprint.clone(), views, limits };
        validate_job(&job)?;
        Ok(job)
    }
}

fn validate_job(job: &ProjectionJob) -> Result<(), ProjectionError> {
    validate_limits(&job.limits)?;
    if job.document_uuid.trim().is_empty() || !is_sha256(&job.scene_fingerprint) {
        return Err(ProjectionError::InvalidRequest("ProjectionJob needs a Document UUID and lowercase SHA-256 scene fingerprint".into()));
    }
    if job.views.is_empty() || job.views.len() > MAX_PROJECTION_VIEWS {
        return Err(ProjectionError::InvalidRequest(format!("ProjectionJob view count must be in 1..={MAX_PROJECTION_VIEWS}")));
    }
    let mut requested_sources = 0usize;
    for (source, spec) in &job.views {
        if spec.sources.is_empty() {
            return Err(ProjectionError::InvalidRequest(format!("Projection for {source:?} has no explicit source selection")));
        }
        reject_aggregate_joint_sources(&spec.sources)?;
        if spec.sources.len() as u64 > job.limits.max_selected_objects {
            return Err(ProjectionError::InvalidRequest(format!("Projection for {source:?} has more explicit sources than max_selected_objects")));
        }
        if !spec.expected_input_snapshot_fingerprint.as_deref().is_some_and(is_sha256) {
            return Err(ProjectionError::InvalidRequest(format!("Projection for {source:?} needs a lowercase SHA-256 authoritative DraftSnapshot fingerprint")));
        }
        if spec.section_plane.is_some() {
            return Err(ProjectionError::Unsupported("section projection requires the shared geometry clipping kernel".into()));
        }
        requested_sources = requested_sources.checked_add(spec.sources.len()).ok_or_else(|| ProjectionError::LimitExceeded {
            resource: "source_requests".into(), requested: u64::MAX, limit: MAX_PROJECTION_SOURCE_REQUESTS as u64,
        })?;
        if requested_sources > MAX_PROJECTION_SOURCE_REQUESTS {
            return Err(ProjectionError::LimitExceeded { resource: "source_requests".into(), requested: requested_sources as u64, limit: MAX_PROJECTION_SOURCE_REQUESTS as u64 });
        }
    }
    Ok(())
}

mod view_map_serde {
    use super::{ProjectionSpec, ViewSourceRef, MAX_PROJECTION_VIEWS};
    use serde::{de::{SeqAccess, Visitor}, ser::SerializeSeq, Deserialize, Deserializer, Serialize, Serializer};
    use std::{collections::BTreeMap, fmt};

    pub fn serialize<S: Serializer>(value: &BTreeMap<ViewSourceRef, ProjectionSpec>, serializer: S) -> Result<S::Ok, S::Error> {
        if value.len() > MAX_PROJECTION_VIEWS {
            return Err(<S::Error as serde::ser::Error>::custom(format!("ProjectionJob exceeds {MAX_PROJECTION_VIEWS} views")));
        }
        let mut sequence = serializer.serialize_seq(Some(value.len()))?;
        for (source, spec) in value { sequence.serialize_element(&(source, spec))?; }
        sequence.end()
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<BTreeMap<ViewSourceRef, ProjectionSpec>, D::Error> {
        struct MapVisitor;
        impl<'de> Visitor<'de> for MapVisitor {
            type Value = BTreeMap<ViewSourceRef, ProjectionSpec>;
            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(formatter, "a sequence of at most {MAX_PROJECTION_VIEWS} unique view/spec pairs")
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut sequence: A) -> Result<Self::Value, A::Error> {
                let mut result = BTreeMap::new();
                while let Some((source, spec)) = sequence.next_element::<(ViewSourceRef, ProjectionSpec)>()? {
                    if result.len() >= MAX_PROJECTION_VIEWS {
                        return Err(<A::Error as serde::de::Error>::custom(format!("ProjectionJob exceeds {MAX_PROJECTION_VIEWS} views")));
                    }
                    if result.insert(source, spec).is_some() {
                        return Err(<A::Error as serde::de::Error>::custom("duplicate ViewSourceRef in ProjectionJob"));
                    }
                }
                Ok(result)
            }
        }
        deserializer.deserialize_seq(MapVisitor)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProjectionError {
    InvalidRequest(String), StaleSource(String), MissingSource(String), Unsupported(String),
    InvalidGeometry(String), LimitExceeded { resource: String, requested: u64, limit: u64 },
    Serialization(String), SourceResolver(String),
}
impl fmt::Display for ProjectionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidRequest(m) => write!(f, "invalid projection: {m}"),
            Self::StaleSource(m) => write!(f, "stale projection source: {m}"),
            Self::MissingSource(m) => write!(f, "missing projection source: {m}"),
            Self::Unsupported(m) => write!(f, "unsupported projection: {m}"),
            Self::InvalidGeometry(m) => write!(f, "invalid projection geometry: {m}"),
            Self::LimitExceeded { resource, requested, limit } => write!(f, "projection {resource} limit exceeded: {requested} > {limit}"),
            Self::Serialization(m) => write!(f, "projection serialization: {m}"),
            Self::SourceResolver(m) => write!(f, "sheet source resolution: {m}"),
        }
    }
}
impl std::error::Error for ProjectionError {}

#[derive(Clone, Debug, PartialEq)]
pub struct ProjectionResolution { pub view: ResolvedSheetView, pub provenance: Option<ProjectionProvenance> }

pub struct SceneProjectionResolver<'a, R: SheetSourceResolver + ?Sized> {
    delegate: &'a R,
    scene: &'a Scene,
    manifest: &'a SceneManifest,
    job: &'a ProjectionJob,
}
impl<'a, R: SheetSourceResolver + ?Sized> SceneProjectionResolver<'a, R> {
    pub fn new(delegate: &'a R, scene: &'a Scene, manifest: &'a SceneManifest, job: &'a ProjectionJob) -> Result<Self, ProjectionError> {
        validate_job(job)?;
        if job.document_uuid != manifest.document_uuid || job.document_revision != manifest.document_revision
            || job.scene_fingerprint != manifest.scene_fingerprint {
            return Err(ProjectionError::StaleSource("ProjectionJob stamps do not match the current SceneManifest".into()));
        }
        // Root owns this public closure validator. Do not duplicate SceneCore hashes.
        cad_scene_core::validate_scene_manifest(scene, manifest).map_err(|e| ProjectionError::StaleSource(e.to_string()))?;
        validate_scene_bindings(scene, manifest)?;
        Ok(Self { delegate, scene, manifest, job })
    }

    pub fn resolve_projection(&self, source: &ViewSourceRef) -> Result<ProjectionResolution, ProjectionError> {
        let spec = match self.job.views.get(source) {
            Some(spec) => Some(spec),
            None => match source {
                // A generic resolver cannot prove that an unconfigured view
                // definition has no persisted model-view descriptor. Do not
                // let its delegate silently fall back to default XY drawing.
                ViewSourceRef::DraftViewDefinition { drawing_id, view_definition_id } => {
                    return Err(ProjectionError::Unsupported(format!(
                        "DraftViewDefinition {view_definition_id} in drawing {drawing_id} needs an explicit ProjectionSpec; refusing delegate fallback"
                    )));
                }
                // A plain DraftDrawing remains authoritative in the existing
                // delegate when no transient model projection was requested.
                ViewSourceRef::DraftDrawing { .. } => None,
            },
        };
        let mut resolved = self.delegate.resolve(source).map_err(|e| ProjectionError::SourceResolver(e.to_string()))?;
        if resolved.source != *source { return Err(ProjectionError::StaleSource("delegate returned a different ViewSourceRef".into())); }
        validate_snapshot_stamp(&resolved.snapshot, self.job)?;
        let Some(spec) = spec else {
            return Ok(ProjectionResolution { view: resolved, provenance: None });
        };
        let actual_snapshot_fingerprint = snapshot_binding_fingerprint(&resolved.snapshot)?;
        validate_expected_snapshot_fingerprint(&actual_snapshot_fingerprint, spec.expected_input_snapshot_fingerprint.as_deref())?;
        let provenance = project_into_snapshot(&mut resolved.snapshot, source, spec, self.scene, self.manifest, self.job, actual_snapshot_fingerprint)?;
        resolved.losses.push(SheetLoss {
            code: "projection_mesh_hlr_approximation".into(),
            message: "Reference geometry is projected from the current triangle mesh with a 64-ULP depth tolerance capped at 1 mm; intervals within that uncertainty are kept visible. This is not exact BRep hidden-line removal or engineering verification.".into(),
            sheet_id: None,
            viewport_id: None,
        });
        Ok(ProjectionResolution { view: resolved, provenance: Some(provenance) })
    }
}
impl<R: SheetSourceResolver + ?Sized> SheetSourceResolver for SceneProjectionResolver<'_, R> {
    fn resolve(&self, source: &ViewSourceRef) -> SheetsResult<ResolvedSheetView> {
        self.resolve_projection(source).map(|result| result.view).map_err(as_sheets_error)
    }
    fn resolve_with_provenance(&self, source: &ViewSourceRef) -> SheetsResult<ResolvedSheetViewWithProvenance> {
        self.resolve_projection(source).map(|result| ResolvedSheetViewWithProvenance {
            view: result.view, provenance: result.provenance,
        }).map_err(as_sheets_error)
    }
}

/// Root creates each automatic view's DraftDrawing with this matching plane.
pub fn drawing_plane_for_preset(preset: ProjectionPreset, origin_m: [f64; 3]) -> Result<DrawingPlane, ProjectionError> {
    if origin_m.iter().any(|v| !v.is_finite() || v.abs() > MAX_ABS_COORDINATE_M) {
        return Err(ProjectionError::InvalidRequest("Drawing plane origin must be finite and within 1e12 m".into()));
    }
    let (right, up) = preset_axes(preset);
    let plane = DrawingPlane {
        origin: drafting_core::Point3::new(origin_m[0], origin_m[1], origin_m[2]),
        u_axis: drafting_core::Point3::new(right.x, right.y, right.z),
        v_axis: drafting_core::Point3::new(up.x, up.y, up.z),
    };
    plane.validate().map_err(|e| ProjectionError::InvalidRequest(e.to_string()))?;
    Ok(plane)
}

fn preset_axes(preset: ProjectionPreset) -> (Vec3, Vec3) {
    match preset {
        ProjectionPreset::Plan => (Vec3::X, Vec3::Y),
        ProjectionPreset::Front => (Vec3::X, Vec3::Z),
        ProjectionPreset::Side => (Vec3::Y, Vec3::Z),
        ProjectionPreset::Isometric => (Vec3::new(1.0, 1.0, 0.0) / 2.0_f64.sqrt(), Vec3::new(-1.0, 1.0, 2.0) / 6.0_f64.sqrt()),
    }
}

#[derive(Clone, Copy, Debug)]
struct ProjectionBasis { origin: Vec3, right: Vec3, up: Vec3, toward_camera: Vec3 }

impl ProjectionBasis {
    fn from_snapshot(snapshot: &DraftSnapshot, preset: ProjectionPreset) -> Result<Self, ProjectionError> {
        snapshot.plane.validate().map_err(|e| ProjectionError::InvalidRequest(e.to_string()))?;
        let expected = preset_axes(preset);
        let right = point3_to_vec3(snapshot.plane.u_axis);
        let up = point3_to_vec3(snapshot.plane.v_axis);
        if !near_vec3(right, expected.0, PLANE_AXIS_TOLERANCE) || !near_vec3(up, expected.1, PLANE_AXIS_TOLERANCE) {
            return Err(ProjectionError::InvalidRequest(format!(
                "view_plane_mismatch: DraftSnapshot plane does not match {preset:?} preset"
            )));
        }
        let origin = point3_to_vec3(snapshot.plane.origin);
        if !origin.is_finite() { return Err(ProjectionError::InvalidRequest("DraftSnapshot plane origin is non-finite".into())); }
        Ok(Self { origin, right, up, toward_camera: right.cross(up) })
    }

    fn project(self, point: Vec3) -> Result<(Point2, f64), ProjectionError> {
        if !point.is_finite() { return Err(ProjectionError::InvalidGeometry("source point is non-finite".into())); }
        let relative = point - self.origin;
        let x = relative.dot(self.right);
        let y = relative.dot(self.up);
        // Lower depth is closer to the camera, matching the orthographic Z test.
        let depth = -relative.dot(self.toward_camera);
        if [x, y, depth].iter().any(|v| !v.is_finite() || v.abs() > MAX_ABS_COORDINATE_M) {
            return Err(ProjectionError::InvalidGeometry("projected coordinate is non-finite or exceeds 1e12 m".into()));
        }
        Ok((Point2::new(x, y), depth))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
struct VertexKey([u64; 3]);
impl VertexKey {
    fn from_point(point: Vec3) -> Self {
        fn bits(value: f64) -> u64 { if value == 0.0 { 0 } else { value.to_bits() } }
        Self([bits(point.x), bits(point.y), bits(point.z)])
    }
}

#[derive(Clone, Debug)]
struct EdgeRecord { object_id: ObjectId, start: Vec3, end: Vec3, adjacent_normals: Vec<Vec3> }
#[derive(Clone, Copy, Debug)]
struct ProjectedTriangle { points: [Point2; 3], depths: [f64; 3] }
#[derive(Clone, Copy, Debug)]
struct ProjectedEdge { object_id: ObjectId, start: Point2, end: Point2, start_depth: f64, end_depth: f64 }
#[derive(Clone, Copy, Debug)]
struct GeneratedSegment { object_id: ObjectId, start: Point2, end: Point2 }

fn project_into_snapshot(
    snapshot: &mut DraftSnapshot,
    source: &ViewSourceRef,
    spec: &ProjectionSpec,
    scene: &Scene,
    manifest: &SceneManifest,
    job: &ProjectionJob,
    actual_snapshot_fingerprint: String,
) -> Result<ProjectionProvenance, ProjectionError> {
    if spec.section_plane.is_some() {
        return Err(ProjectionError::Unsupported("section projection requires the shared geometry clipping kernel".into()));
    }
    if spec.sources.is_empty() { return Err(ProjectionError::InvalidRequest("projection has no explicit source selection".into())); }
    validate_snapshot_stamp(snapshot, job)?;
    let basis = ProjectionBasis::from_snapshot(snapshot, spec.preset)?;
    let selected = select_objects(spec, scene, manifest, &job.limits)?;
    let declared_snapshot_source_fingerprint = snapshot.source_fingerprint.clone();
    if !is_sha256(&declared_snapshot_source_fingerprint) {
        return Err(ProjectionError::StaleSource("authoritative DraftSnapshot fingerprint is not lowercase SHA-256".into()));
    }
    let input_snapshot_fingerprint = actual_snapshot_fingerprint;
    let estimated_working_bytes = estimate_projection_working_bytes(&selected, job)?;
    check_limit("estimated_working_bytes", estimated_working_bytes, MAX_ESTIMATED_WORKING_BYTES)?;
    let (segments, _feature_edge_count, _edge_triangle_tests) = project_feature_edges(&selected, basis, &job.limits)?;
    let total_entities = snapshot.entities.len().checked_add(segments.len()).ok_or_else(|| ProjectionError::LimitExceeded {
        resource: "source_entities".into(), requested: u64::MAX, limit: MAX_SOURCE_ENTITIES as u64,
    })?;
    check_limit("source_entities", total_entities as u64, MAX_SOURCE_ENTITIES as u64)?;
    check_limit("output_entities", segments.len() as u64, job.limits.max_output_entities)?;
    check_limit("drawing_layers", snapshot.layers.len() as u64 + 1, drafting_core::MAX_LAYERS as u64)?;

    let layer_id = allocate_layer_id(snapshot)?;
    let entity_ids = allocate_entity_ids(snapshot, segments.len())?;
    let projection_layer = DraftLayer {
        id: layer_id,
        name: format!("Transient {:?} scene projection", spec.preset),
        visible: true,
        locked: true,
        style: DraftStyle { color: [0.12, 0.16, 0.20, 1.0], width_px: 1.5 },
    };
    snapshot.layers.insert(layer_id, projection_layer.clone());

    let selected_by_id = selected.into_iter().map(|item| (item.object_id, item)).collect::<BTreeMap<_, _>>();
    let mut entity_sources = BTreeMap::new();
    let mut generated_for_fingerprint = Vec::with_capacity(segments.len());
    for (segment, entity_id) in segments.into_iter().zip(entity_ids) {
        let owner = selected_by_id.get(&segment.object_id).ok_or_else(|| ProjectionError::StaleSource("projected edge owner disappeared".into()))?;
        let entity = DraftEntity {
            id: entity_id,
            layer_id,
            geometry: EntityGeometry::Line { start: segment.start, end: segment.end },
            style: DraftStyle { color: owner.object.color, width_px: 1.5 },
            // This is a transient drawing entity. Its revision must respect the
            // drawing snapshot's revision, which may lag the Document revision.
            revision: snapshot.revision,
            source: None,
        };
        snapshot.entities.insert(entity_id, entity.clone());
        entity_sources.insert(entity_id, ProjectionEntitySource {
            scene_object_id: segment.object_id.to_string(),
            source_identity_json: canonical_source_json(&owner.binding.source)?,
            related_source_identity_jsons: canonical_related_jsons(&owner.binding.related_sources)?,
        });
        generated_for_fingerprint.push((entity_id, entity));
    }

    let mut sources = selected_by_id.values().map(projection_source).collect::<Result<Vec<_>, _>>()?;
    sources.sort_by(|left, right| left.source_identity_json.cmp(&right.source_identity_json)
        .then_with(|| left.scene_object_id.cmp(&right.scene_object_id)));
    let output_fingerprint = sha256_json(&(
        "cad-model-projection-output-v1", PROJECTION_ALGORITHM_VERSION, source, job.document_uuid.as_str(), job.document_revision,
        spec.preset, &spec.sources, manifest.scene_fingerprint.as_str(),
        &input_snapshot_fingerprint, &declared_snapshot_source_fingerprint, basis.origin, basis.right, basis.up,
        &projection_layer, sources.as_slice(), generated_for_fingerprint.as_slice(),
    ))?;
    snapshot.source_fingerprint = output_fingerprint.clone();
    let output_content_fingerprint = snapshot_binding_fingerprint(snapshot)?;

    // The snapshot plane is authoritative. Its axes were checked against the
    // preset above, but carry the exact accepted coordinates into provenance.
    let axes = (basis.right, basis.up);
    let plane_origin = point3_to_vec3(snapshot.plane.origin);
    Ok(ProjectionProvenance {
        method: "triangle_mesh_feature_edges_with_depth_occlusion".into(),
        algorithm_version: PROJECTION_ALGORITHM_VERSION.into(),
        coordinate_system: "metre_right_handed_xyz_z_up".into(),
        units: "m".into(),
        elevation_m: (spec.preset == ProjectionPreset::Plan).then_some(plane_origin.z),
        quality: "triangle_mesh_hlr_64ulp_depth_uncertainty_kept_visible_not_exact_brep".into(),
        source_revision: snapshot.revision,
        scene_fingerprint: manifest.scene_fingerprint.clone(),
        input_snapshot_fingerprint,
        output_snapshot_fingerprint: output_fingerprint,
        output_snapshot_content_fingerprint: output_content_fingerprint,
        projection_view: format!("{:?}", spec.preset).to_ascii_lowercase(),
        right_axis_m: [axes.0.x, axes.0.y, axes.0.z],
        up_axis_m: [axes.1.x, axes.1.y, axes.1.z],
        plane_origin_m: [plane_origin.x, plane_origin.y, plane_origin.z],
        sources,
        entity_sources,
    })
}

#[derive(Clone, Copy)]
struct SelectedObject<'a> { object_id: ObjectId, binding: &'a SceneSourceBinding, object: &'a SceneObject }

fn select_objects<'a>(spec: &ProjectionSpec, scene: &'a Scene, manifest: &'a SceneManifest, limits: &ProjectionLimits)
    -> Result<Vec<SelectedObject<'a>>, ProjectionError> {
    reject_aggregate_joint_sources(&spec.sources)?;
    if manifest.objects.len() > MAX_MANIFEST_SOURCE_BINDINGS {
        return Err(ProjectionError::LimitExceeded { resource: "manifest_source_bindings".into(), requested: manifest.objects.len() as u64, limit: MAX_MANIFEST_SOURCE_BINDINGS as u64 });
    }
    let related_count = manifest.objects.values().try_fold(0usize, |count, binding| count.checked_add(binding.related_sources.len()))
        .ok_or_else(|| ProjectionError::LimitExceeded { resource: "manifest_related_identities".into(), requested: u64::MAX, limit: MAX_MANIFEST_RELATED_IDENTITIES as u64 })?;
    if related_count > MAX_MANIFEST_RELATED_IDENTITIES {
        return Err(ProjectionError::LimitExceeded { resource: "manifest_related_identities".into(), requested: related_count as u64, limit: MAX_MANIFEST_RELATED_IDENTITIES as u64 });
    }
    let mut found_requests = BTreeSet::<SourceIdentity>::new();
    let mut direct_matches = BTreeMap::<SourceIdentity, usize>::new();
    let mut by_id = BTreeMap::<ObjectId, SelectedObject<'a>>::new();

    // One bounded pass over the current manifest replaces a full scan/allocation per request.
    for (object_id, binding) in &manifest.objects {
        let direct = spec.sources.contains(&binding.source);
        if !direct { continue; }
        found_requests.insert(binding.source.clone());
        let count = direct_matches.entry(binding.source.clone()).or_default();
        *count = count.saturating_add(1);
        if !is_supported_body_source(&binding.source) {
            return Err(ProjectionError::Unsupported(format!("selected source {:?} is not supported current physical body geometry", binding.source)));
        }
        if binding.role != SceneObjectRole::ModelGeometry {
            return Err(ProjectionError::Unsupported(format!("selected source {:?} has role {:?}, not current physical model geometry", binding.source, binding.role)));
        }
        let object = scene.get(*object_id).ok_or_else(|| ProjectionError::StaleSource(format!("manifest object {object_id} is missing from the Scene")))?;
        if object.color.iter().any(|component| !component.is_finite()) {
            return Err(ProjectionError::InvalidGeometry(format!("Scene object {object_id} has a non-finite display color")));
        }
        if !by_id.contains_key(object_id) && by_id.len() as u64 >= limits.max_selected_objects {
            return Err(ProjectionError::LimitExceeded { resource: "selected_objects".into(), requested: by_id.len() as u64 + 1, limit: limits.max_selected_objects });
        }
        // Visibility and clash inclusion are deliberately not selection inputs.
        by_id.entry(*object_id).or_insert(SelectedObject { object_id: *object_id, binding, object });
    }
    for requested in &spec.sources {
        if !found_requests.contains(requested) {
            return Err(ProjectionError::MissingSource(format!("requested source {requested:?} has no current Scene binding")));
        }
        let count = direct_matches.get(requested).copied().unwrap_or(0);
        if count != 1 {
            return Err(ProjectionError::InvalidRequest(format!("source {requested:?} resolves to {count} objects; selection must be unambiguous")));
        }
    }
    check_limit("selected_objects", by_id.len() as u64, limits.max_selected_objects)?;
    Ok(by_id.into_values().collect())
}

fn reject_aggregate_joint_sources(sources: &BTreeSet<SourceIdentity>) -> Result<(), ProjectionError> {
    if let Some(source) = sources.iter().find(|source| matches!(source, SourceIdentity::Joint { .. })) {
        return Err(ProjectionError::Unsupported(format!(
            "aggregate Joint source {source:?} cannot establish complete connected scope; supply explicit actual JointComponent sources and every desired connected Structural Member source using Document::inspect_joint(...).joint.definition.members plus current component sources, not sources_for_joint alone"
        )));
    }
    Ok(())
}

fn is_supported_body_source(source: &SourceIdentity) -> bool {
    matches!(source,
        SourceIdentity::Bim { .. }
        | SourceIdentity::Structural { kind: StructuralSourceKind::Member | StructuralSourceKind::Surface, .. }
        | SourceIdentity::JointComponent { .. }
        | SourceIdentity::Foundation { .. })
}

fn projection_source(selected: &SelectedObject<'_>) -> Result<ProjectionSource, ProjectionError> {
    let binding = selected.binding;
    Ok(ProjectionSource {
        scene_object_id: selected.object_id.to_string(),
        source_identity_json: canonical_source_json(&binding.source)?,
        related_source_identity_jsons: canonical_related_jsons(&binding.related_sources)?,
        source_fingerprint: binding.source_fingerprint.clone(),
        mesh_fingerprint: binding.mesh_fingerprint.clone(),
        source_operation_id: binding.source_operation_id.map(|id| id.to_string()),
        document_revision: binding.document_revision,
        status: if selected.object.visible {
            "projected_from_explicitly_selected_current_body".into()
        } else {
            "projected_from_explicitly_selected_hidden_body".into()
        },
        loss_code: Some("triangle_mesh_reference_projection".into()),
        loss_message: Some("Projected feature edges and occlusion use the current Scene triangle mesh; this is not exact BRep HLR or engineering verification.".into()),
    })
}

fn canonical_source_json(source: &SourceIdentity) -> Result<String, ProjectionError> {
    let value = serde_json::to_value(source).map_err(|error| ProjectionError::Serialization(error.to_string()))?;
    serde_json::to_string(&value).map_err(|error| ProjectionError::Serialization(error.to_string()))
}
fn canonical_related_jsons(sources: &[SourceIdentity]) -> Result<Vec<String>, ProjectionError> {
    let mut values = sources.iter().map(canonical_source_json).collect::<Result<Vec<_>, _>>()?;
    values.sort();
    values.dedup();
    Ok(values)
}
fn sha256_json(value: &impl Serialize) -> Result<String, ProjectionError> {
    let mut writer = BoundedShaWriter::new(drafting_core::MAX_JSON_BYTES as u64);
    if let Err(error) = serde_json::to_writer(&mut writer, value) {
        if writer.exceeded {
            return Err(ProjectionError::LimitExceeded {
                resource: "projection_fingerprint_bytes".into(),
                requested: writer.bytes.saturating_add(1),
                limit: drafting_core::MAX_JSON_BYTES as u64,
            });
        }
        return Err(ProjectionError::Serialization(error.to_string()));
    }
    Ok(format!("{:x}", writer.hasher.finalize()))
}

/// Hashes bounded canonical JSON for the actual returned snapshot contents,
/// including its declared `source_fingerprint`. Call this when freezing each
/// projection view; UUID/revision or the declared fingerprint alone are not a
/// content binding.
pub fn snapshot_binding_fingerprint(snapshot: &DraftSnapshot) -> Result<String, ProjectionError> {
    check_limit("snapshot_entities", snapshot.entities.len() as u64, drafting_core::MAX_DOCUMENT_ENTITIES as u64)?;
    check_limit("snapshot_layers", snapshot.layers.len() as u64, drafting_core::MAX_LAYERS as u64)?;
    check_limit("snapshot_import_sources", snapshot.import_sources.len() as u64, drafting_core::MAX_DOCUMENT_ENTITIES as u64)?;
    drawing_sheets::snapshot_binding_fingerprint(snapshot)
        .map_err(|error| ProjectionError::SourceResolver(error.to_string()))
}

struct BoundedShaWriter {
    hasher: Sha256,
    bytes: u64,
    max_bytes: u64,
    exceeded: bool,
}
impl BoundedShaWriter {
    fn new(max_bytes: u64) -> Self { Self { hasher: Sha256::new(), bytes: 0, max_bytes, exceeded: false } }
}
impl Write for BoundedShaWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let requested = self.bytes.checked_add(bytes.len() as u64).unwrap_or(u64::MAX);
        if requested > self.max_bytes {
            self.exceeded = true;
            return Err(io::Error::new(io::ErrorKind::Other, "snapshot binding JSON exceeds the configured byte limit"));
        }
        self.hasher.update(bytes);
        self.bytes = requested;
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> { Ok(()) }
}

fn validate_scene_bindings(scene: &Scene, manifest: &SceneManifest) -> Result<(), ProjectionError> {
    let scene_count = scene.object_ids().count();
    if scene_count > MAX_MANIFEST_SOURCE_BINDINGS || manifest.objects.len() > MAX_MANIFEST_SOURCE_BINDINGS {
        return Err(ProjectionError::LimitExceeded {
            resource: "manifest_source_bindings".into(),
            requested: scene_count.max(manifest.objects.len()) as u64,
            limit: MAX_MANIFEST_SOURCE_BINDINGS as u64,
        });
    }
    let scene_ids = scene.object_ids().collect::<BTreeSet<_>>();
    let manifest_ids = manifest.objects.keys().copied().collect::<BTreeSet<_>>();
    if scene_ids != manifest_ids {
        return Err(ProjectionError::StaleSource("Scene object IDs do not exactly match manifest object IDs".into()));
    }
    for (object_id, binding) in &manifest.objects {
        let object = scene.get(*object_id).ok_or_else(|| ProjectionError::StaleSource(format!("Scene object {object_id} is absent")))?;
        if object.object_id != *object_id || binding.object_id != *object_id
            || binding.document_uuid != manifest.document_uuid || binding.document_revision != manifest.document_revision
            || object.visible != binding.visible || object.mesh.triangles().len() as u64 != binding.triangle_count {
            return Err(ProjectionError::StaleSource(format!("Scene object {object_id} differs from its manifest identity, visibility, revision, or triangle count")));
        }
        let bounds = object.world_bounds().ok_or_else(|| ProjectionError::StaleSource(format!("Scene object {object_id} has no world bounds")))?;
        if !same_vec3(bounds.min, binding.world_bounds.min) || !same_vec3(bounds.max, binding.world_bounds.max) {
            return Err(ProjectionError::StaleSource(format!("Scene object {object_id} world bounds differ from its manifest")));
        }
        if !is_sha256(&binding.source_fingerprint) || !is_sha256(&binding.mesh_fingerprint) {
            return Err(ProjectionError::StaleSource(format!("Scene object {object_id} has an invalid source or mesh fingerprint")));
        }
    }
    Ok(())
}

fn validate_limits(limits: &ProjectionLimits) -> Result<(), ProjectionError> {
    for (name, value, ceiling) in [
        ("selected_objects", limits.max_selected_objects, 100_000),
        ("input_triangles", limits.max_input_triangles, 1_000_000),
        ("unique_edges", limits.max_unique_edges, 3_000_000),
        ("edge_triangle_tests", limits.max_edge_triangle_tests, 250_000_000),
        ("output_entities", limits.max_output_entities, MAX_SOURCE_ENTITIES as u64),
    ] {
        if value == 0 || value > ceiling {
            return Err(ProjectionError::InvalidRequest(format!("{name} limit must be in 1..={ceiling}, got {value}")));
        }
    }
    Ok(())
}
fn validate_snapshot_stamp(snapshot: &DraftSnapshot, job: &ProjectionJob) -> Result<(), ProjectionError> {
    if snapshot.document_id != job.document_uuid || snapshot.document_revision != job.document_revision {
        return Err(ProjectionError::StaleSource("authoritative DraftSnapshot UUID/revision differs from the Scene closure".into()));
    }
    if !is_sha256(&snapshot.source_fingerprint) {
        return Err(ProjectionError::StaleSource("authoritative DraftSnapshot fingerprint is not lowercase SHA-256".into()));
    }
    Ok(())
}
fn validate_expected_snapshot_fingerprint(actual: &str, expected: Option<&str>) -> Result<(), ProjectionError> {
    if expected != Some(actual) {
        return Err(ProjectionError::StaleSource("authoritative DraftSnapshot fingerprint differs from the frozen per-view projection job".into()));
    }
    Ok(())
}
fn check_limit(resource: &str, requested: u64, limit: u64) -> Result<(), ProjectionError> {
    if requested > limit { return Err(ProjectionError::LimitExceeded { resource: resource.into(), requested, limit }); }
    Ok(())
}
fn estimate_projection_working_bytes(selected: &[SelectedObject<'_>], job: &ProjectionJob) -> Result<u64, ProjectionError> {
    let triangles = selected.iter().try_fold(0_u64, |sum, item| sum.checked_add(item.binding.triangle_count))
        .ok_or_else(|| ProjectionError::LimitExceeded { resource: "input_triangles".into(), requested: u64::MAX, limit: job.limits.max_input_triangles })?;
    check_limit("input_triangles", triangles, job.limits.max_input_triangles)?;
    let edge_upper_bound = triangles.checked_mul(3).ok_or_else(|| ProjectionError::LimitExceeded {
        resource: "unique_edges".into(), requested: u64::MAX, limit: job.limits.max_unique_edges,
    })?.min(job.limits.max_unique_edges.saturating_add(1));
    let triangle_bytes = triangles.checked_mul(ESTIMATED_BYTES_PER_TRIANGLE);
    let edge_bytes = edge_upper_bound.checked_mul(192);
    let output_bytes = job.limits.max_output_entities.checked_mul(ESTIMATED_BYTES_PER_OUTPUT_ENTITY);
    let selected_bytes = (selected.len() as u64).checked_mul(512);
    let estimated = triangle_bytes.and_then(|v| edge_bytes.and_then(|e| v.checked_add(e)))
        .and_then(|v| output_bytes.and_then(|o| v.checked_add(o)))
        .and_then(|v| selected_bytes.and_then(|s| v.checked_add(s)))
        .ok_or_else(|| ProjectionError::LimitExceeded { resource: "estimated_working_bytes".into(), requested: u64::MAX, limit: MAX_ESTIMATED_WORKING_BYTES })?;
    check_limit("estimated_working_bytes", estimated, MAX_ESTIMATED_WORKING_BYTES)?;
    Ok(estimated)
}
fn allocate_entity_ids(snapshot: &DraftSnapshot, count: usize) -> Result<Vec<DraftEntityId>, ProjectionError> {
    check_limit("output_entities", count as u64, MAX_SOURCE_ENTITIES as u64)?;
    let mut result = Vec::with_capacity(count);
    let mut candidate = 1_u64;
    for _ in 0..count {
        while snapshot.entities.contains_key(&DraftEntityId::new(candidate)) {
            candidate = candidate.checked_add(1).ok_or_else(|| ProjectionError::LimitExceeded { resource: "draft_entity_id".into(), requested: u64::MAX, limit: u64::MAX - 1 })?;
        }
        result.push(DraftEntityId::new(candidate));
        candidate = candidate.checked_add(1).ok_or_else(|| ProjectionError::LimitExceeded { resource: "draft_entity_id".into(), requested: u64::MAX, limit: u64::MAX - 1 })?;
    }
    Ok(result)
}
fn allocate_layer_id(snapshot: &DraftSnapshot) -> Result<LayerId, ProjectionError> {
    let mut candidate = 1_u64;
    while snapshot.layers.contains_key(&LayerId::new(candidate)) {
        candidate = candidate.checked_add(1).ok_or_else(|| ProjectionError::LimitExceeded { resource: "draft_layer_id".into(), requested: u64::MAX, limit: u64::MAX - 1 })?;
    }
    Ok(LayerId::new(candidate))
}
fn as_sheets_error(error: ProjectionError) -> SheetsError {
    match error {
        ProjectionError::LimitExceeded { resource, requested, limit } => SheetsError::ResourceLimit { message: format!("projection {resource} limit exceeded: {requested} > {limit}") },
        error => SheetsError::InvalidInput { path: "scene_projection".into(), message: error.to_string() },
    }
}
fn point3_to_vec3(point: drafting_core::Point3) -> Vec3 { Vec3::new(point.x, point.y, point.z) }
fn near_vec3(a: Vec3, b: Vec3, tolerance: f64) -> bool {
    (a.x-b.x).abs() <= tolerance && (a.y-b.y).abs() <= tolerance && (a.z-b.z).abs() <= tolerance
}
fn same_vec3(a: Vec3, b: Vec3) -> bool { a.x.to_bits()==b.x.to_bits() && a.y.to_bits()==b.y.to_bits() && a.z.to_bits()==b.z.to_bits() }
fn is_sha256(value: &str) -> bool { value.len()==64 && value.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)) }

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    struct CountingResolver {
        calls: Cell<usize>,
        snapshot: DraftSnapshot,
    }

    impl SheetSourceResolver for CountingResolver {
        fn resolve(&self, source: &ViewSourceRef) -> SheetsResult<ResolvedSheetView> {
            self.calls.set(self.calls.get() + 1);
            Ok(ResolvedSheetView {
                source: source.clone(),
                snapshot: self.snapshot.clone(),
                losses: Vec::new(),
            })
        }
    }

    fn snapshot(fingerprint: &str) -> DraftSnapshot {
        DraftSnapshot {
            document_id: "same-document".into(),
            document_revision: 17,
            drawing_id: drafting_core::DrawingId::new(1),
            name: "projection fixture".into(),
            revision: 4,
            plane: DrawingPlane::default(),
            entities: BTreeMap::new(),
            layers: BTreeMap::new(),
            import_sources: BTreeMap::new(),
            source_fingerprint: fingerprint.into(),
        }
    }

    fn empty_manifest() -> SceneManifest {
        SceneManifest {
            schema_version: 1,
            document_uuid: "same-document".into(),
            document_revision: 17,
            coordinate_system: "metre_right_handed_xyz_z_up".into(),
            objects: BTreeMap::new(),
            building_bounds: None,
            overall_bounds: None,
            section_bounds: BTreeMap::new(),
            foundation_bounds: BTreeMap::new(),
            issues: Vec::new(),
            scene_fingerprint: "a".repeat(64),
        }
    }

    #[test]
    fn aggregate_joint_selector_is_rejected_and_requires_explicit_member_and_component_sources() {
        let manifest = empty_manifest();
        let aggregate_joint: SourceIdentity = serde_json::from_value(serde_json::json!({
            "domain": "joint",
            "building_id": "fixture-building",
            "joint_id": "21"
        }))
        .unwrap();
        let view = ViewSourceRef::DraftDrawing {
            drawing_id: drafting_core::DrawingId::new(9),
        };
        let spec = ProjectionSpec::new(ProjectionPreset::Plan, BTreeSet::from([aggregate_joint]))
            .with_expected_input_snapshot_fingerprint("b".repeat(64));

        let error = ProjectionJob::new(
            &manifest,
            BTreeMap::from([(view, spec)]),
            ProjectionLimits::default(),
        )
        .unwrap_err();
        assert!(matches!(error, ProjectionError::Unsupported(message)
            if message.contains("JointComponent")
                && message.contains("Structural Member")
                && message.contains("Document::inspect_joint")
                && message.contains("not sources_for_joint alone")));
    }

    #[test]
    fn unconfigured_view_definition_fails_before_delegate_but_plain_drawing_still_delegates() {
        use cad_scene_core::{FoundationOrigin, SourceIdentity};

        let manifest = empty_manifest();
        let configured_source = SourceIdentity::Foundation {
            foundation_id: "F-1".into(),
            origin: FoundationOrigin::FoundationStructuralInput,
        };
        let configured_view = ViewSourceRef::DraftDrawing {
            drawing_id: drafting_core::DrawingId::new(99),
        };
        let spec = ProjectionSpec::new(ProjectionPreset::Plan, BTreeSet::from([configured_source]))
            .with_expected_input_snapshot_fingerprint("b".repeat(64));
        let job = ProjectionJob::new(
            &manifest,
            BTreeMap::from([(configured_view, spec)]),
            ProjectionLimits::default(),
        )
        .unwrap();
        let delegate = CountingResolver {
            calls: Cell::new(0),
            snapshot: snapshot(&"c".repeat(64)),
        };
        let scene = Scene::new();
        // Exercise resolve_projection's source gate directly: the rejection
        // must happen before a generic delegate can apply any default view.
        let resolver = SceneProjectionResolver {
            delegate: &delegate,
            scene: &scene,
            manifest: &manifest,
            job: &job,
        };

        let unconfigured_view = ViewSourceRef::DraftViewDefinition {
            drawing_id: drafting_core::DrawingId::new(1),
            view_definition_id: 7,
        };
        assert!(matches!(
            resolver.resolve_projection(&unconfigured_view),
            Err(ProjectionError::Unsupported(message)) if message.contains("explicit ProjectionSpec")
        ));
        assert_eq!(delegate.calls.get(), 0);

        let legacy_drawing = ViewSourceRef::DraftDrawing {
            drawing_id: drafting_core::DrawingId::new(1),
        };
        let pass_through = resolver.resolve_projection(&legacy_drawing).unwrap();
        assert!(pass_through.provenance.is_none());
        assert_eq!(delegate.calls.get(), 1);
    }

    fn triangle(points: [(f64, f64); 3], depth: f64) -> ProjectedTriangle {
        ProjectedTriangle {
            points: points.map(|(x, y)| Point2::new(x, y)),
            depths: [depth; 3],
        }
    }

    fn close(a: f64, b: f64) -> bool { (a - b).abs() <= 1.0e-9 }

    #[test]
    fn snapshot_binding_rejects_clone_and_annotation_changes_even_if_stamps_match() {
        let current = snapshot(&"a".repeat(64));
        let other_clone = snapshot(&"b".repeat(64));
        assert_eq!(current.document_id, other_clone.document_id);
        assert_eq!(current.document_revision, other_clone.document_revision);
        let current_fingerprint = snapshot_binding_fingerprint(&current).unwrap();
        let other_fingerprint = snapshot_binding_fingerprint(&other_clone).unwrap();
        assert_ne!(current_fingerprint, other_fingerprint);
        assert!(validate_expected_snapshot_fingerprint(&current_fingerprint, Some(current_fingerprint.as_str())).is_ok());
        assert!(matches!(
            validate_expected_snapshot_fingerprint(&other_fingerprint, Some(current_fingerprint.as_str())),
            Err(ProjectionError::StaleSource(_))
        ));

        let mut changed_annotation = current.clone();
        changed_annotation.entities.insert(DraftEntityId::new(41), DraftEntity {
            id: DraftEntityId::new(41),
            layer_id: LayerId::new(7),
            geometry: EntityGeometry::Line { start: Point2::new(0.0, 0.0), end: Point2::new(2.0, 0.0) },
            style: DraftStyle::default(),
            revision: current.revision,
            source: None,
        });
        assert_eq!(current.document_id, changed_annotation.document_id);
        assert_eq!(current.document_revision, changed_annotation.document_revision);
        assert_eq!(current.source_fingerprint, changed_annotation.source_fingerprint);
        let changed_content_fingerprint = snapshot_binding_fingerprint(&changed_annotation).unwrap();
        assert_ne!(current_fingerprint, changed_content_fingerprint);
        assert!(matches!(
            validate_expected_snapshot_fingerprint(&changed_content_fingerprint, Some(current_fingerprint.as_str())),
            Err(ProjectionError::StaleSource(_))
        ));
    }

    #[test]
    fn projection_preserves_authored_entities_when_drawing_revision_lags_document() {
        use cad_scene_core::{ClashInclusion, FoundationOrigin};
        use viewer_core::{Mesh, Triangle};

        let mut draft = snapshot(&"a".repeat(64));
        draft.document_revision = 7;
        draft.revision = 4;
        let authored_id = DraftEntityId::new(1);
        let authored_layer = LayerId::new(1);
        draft.layers.insert(authored_layer, DraftLayer {
            id: authored_layer, name: "authored".into(), visible: true,
            locked: false, style: DraftStyle::default(),
        });
        let authored = DraftEntity {
            id: authored_id, layer_id: authored_layer,
            geometry: EntityGeometry::Line { start: Point2::new(3.0, 4.0), end: Point2::new(5.0, 6.0) },
            style: DraftStyle::default(), revision: 2, source: None,
        };
        draft.entities.insert(authored_id, authored.clone());
        let input_digest = snapshot_binding_fingerprint(&draft).unwrap();

        let source = SourceIdentity::Foundation {
            foundation_id: "F-1".into(), origin: FoundationOrigin::FoundationStructuralInput,
        };
        let object_id = 42;
        let object = SceneObject::new(object_id, "foundation", Mesh::new(vec![
            Triangle::new(1, Vec3::ZERO, Vec3::X, Vec3::Y),
        ]));
        let binding = SceneSourceBinding {
            object_id, source: source.clone(), related_sources: Vec::new(),
            document_uuid: draft.document_id.clone(), document_revision: 7,
            source_operation_id: None, source_fingerprint: "b".repeat(64),
            mesh_fingerprint: "c".repeat(64), triangle_count: 1,
            world_bounds: object.world_bounds().unwrap(), visible: true,
            sections: BTreeSet::new(), role: SceneObjectRole::ModelGeometry,
            clash: ClashInclusion::Included,
        };
        let mut scene = Scene::new();
        scene.insert(object);
        let manifest = SceneManifest {
            schema_version: 1, document_uuid: draft.document_id.clone(), document_revision: 7,
            coordinate_system: "metre_right_handed_xyz_z_up".into(),
            objects: BTreeMap::from([(object_id, binding)]), building_bounds: None,
            overall_bounds: None, section_bounds: BTreeMap::new(), foundation_bounds: BTreeMap::new(),
            issues: Vec::new(), scene_fingerprint: "d".repeat(64),
        };
        let view = ViewSourceRef::DraftDrawing { drawing_id: draft.drawing_id };
        let spec = ProjectionSpec::new(ProjectionPreset::Plan, BTreeSet::from([source]))
            .with_expected_input_snapshot_fingerprint(input_digest.clone());
        let job = ProjectionJob::new(&manifest, BTreeMap::from([(view.clone(), spec.clone())]), ProjectionLimits::default()).unwrap();
        let provenance = project_into_snapshot(&mut draft, &view, &spec, &scene, &manifest, &job, input_digest).unwrap();

        assert_eq!(draft.entities.get(&authored_id), Some(&authored));
        assert_eq!(draft.revision, 4);
        assert_eq!(draft.document_revision, 7);
        assert!(!provenance.entity_sources.is_empty());
        for id in provenance.entity_sources.keys() {
            assert_ne!(*id, authored_id);
            assert_eq!(draft.entities.get(id).unwrap().revision, draft.revision);
        }
        assert_eq!(provenance.source_revision, draft.revision);
        assert_eq!(provenance.output_snapshot_content_fingerprint, snapshot_binding_fingerprint(&draft).unwrap());
    }

    #[test]
    fn feature_edge_occlusion_splits_a_line_at_projected_triangle_bounds() {
        let edge = ProjectedEdge {
            object_id: 1,
            start: Point2::new(0.0, 0.0),
            end: Point2::new(1.0, 0.0),
            start_depth: 2.0,
            end_depth: 2.0,
        };
        let triangles = [
            triangle([(0.25, -0.5), (0.75, -0.5), (0.75, 0.5)], 1.0),
            triangle([(0.25, -0.5), (0.75, 0.5), (0.25, 0.5)], 1.0),
        ];
        let mut work = 0;
        let intervals = visible_edge_intervals(edge, &triangles, 2, &mut work).unwrap();
        assert_eq!(work, 2);
        assert_eq!(intervals.len(), 2);
        assert!(close(intervals[0].0, 0.0) && close(intervals[0].1, 0.25));
        assert!(close(intervals[1].0, 0.75) && close(intervals[1].1, 1.0));
    }

    #[test]
    fn coplanar_triangle_does_not_hide_its_own_boundary_edge() {
        let edge = ProjectedEdge {
            object_id: 1,
            start: Point2::new(0.0, 0.0),
            end: Point2::new(1.0, 0.0),
            start_depth: 1.0,
            end_depth: 1.0,
        };
        let triangles = [triangle([(0.0, -1.0), (1.0, -1.0), (0.5, 1.0)], 1.0)];
        let mut work = 0;
        let intervals = visible_edge_intervals(edge, &triangles, 1, &mut work).unwrap();
        assert_eq!(intervals, vec![(0.0, 1.0)]);
    }

    #[test]
    fn occlusion_work_overflow_fails_instead_of_returning_partial_lines() {
        let edge = ProjectedEdge {
            object_id: 1,
            start: Point2::new(0.0, 0.0),
            end: Point2::new(1.0, 0.0),
            start_depth: 2.0,
            end_depth: 2.0,
        };
        let triangles = [triangle([(0.0, -1.0), (1.0, -1.0), (0.5, 1.0)], 1.0)];
        let mut work = 0;
        let error = visible_edge_intervals(edge, &triangles, 0, &mut work).unwrap_err();
        assert!(matches!(error, ProjectionError::LimitExceeded { .. }));
    }

    #[test]
    fn depth_classification_is_stable_under_large_camera_axis_translation() {
        fn interval(offset: f64, triangle_depth: f64) -> Result<Option<(f64, f64)>, ProjectionError> {
            let edge = ProjectedEdge {
                object_id: 1,
                start: Point2::new(0.0, 0.0),
                end: Point2::new(1.0, 0.0),
                start_depth: offset + 1.0,
                end_depth: offset + 1.0,
            };
            let tri = triangle([(0.0, -1.0), (1.0, -1.0), (0.5, 1.0)], triangle_depth);
            triangle_occlusion_interval(edge, tri)
        }
        for offset in [0.0, 1.0e9] {
            // At y=0 this triangle spans x=1/4..3/4, independent of depth.
            let (start, end) = interval(offset, offset).unwrap().unwrap();
            assert!(close(start, 0.25) && close(end, 0.75));
            // The same covered interval cannot occlude a nearer edge.
            assert_eq!(interval(offset, offset + 2.0).unwrap(), None);
            assert_eq!(interval(offset, offset + 1.0).unwrap(), None);
            let tolerance = depth_tolerance(offset + 1.0, offset + 1.0, offset, offset).unwrap();
            let uncertain_front = offset + 1.0 - tolerance * 0.25;
            assert_eq!(interval(offset, uncertain_front).unwrap(), None);
        }
    }

    #[test]
    fn world_datum_and_normal_origin_shifts_preserve_resolved_depth_classification() {
        let datum = 1.0e9 - 10.0;
        let edge_world = [Vec3::new(datum, datum, datum), Vec3::new(datum + 1.0, datum, datum)];
        let make_triangle = |z: f64| [
            Vec3::new(datum, datum - 1.0, z),
            Vec3::new(datum + 1.0, datum - 1.0, z),
            Vec3::new(datum + 0.5, datum + 1.0, z),
        ];
        for origin_z in [0.0, datum, 2.0 * datum] {
            let basis = ProjectionBasis {
                origin: Vec3::new(datum, datum, origin_z),
                right: Vec3::X, up: Vec3::Y, toward_camera: Vec3::Z,
            };
            let (start, start_depth) = basis.project(edge_world[0]).unwrap();
            let (end, end_depth) = basis.project(edge_world[1]).unwrap();
            let edge = ProjectedEdge { object_id: 1, start, end, start_depth, end_depth };
            let project_triangle = |z| {
                let p = make_triangle(z).map(|point| basis.project(point).unwrap());
                ProjectedTriangle { points: p.map(|value| value.0), depths: p.map(|value| value.1) }
            };
            let (t0, t1) = triangle_occlusion_interval(edge, project_triangle(datum + 1.0)).unwrap().unwrap();
            assert!(close(t0, 0.25) && close(t1, 0.75));
            assert_eq!(triangle_occlusion_interval(edge, project_triangle(datum - 1.0)).unwrap(), None);
            assert_eq!(triangle_occlusion_interval(edge, project_triangle(datum)).unwrap(), None);
            assert!(basis.project(Vec3::new(f64::NAN, datum, datum)).is_err());
            assert!(basis.project(Vec3::new(f64::INFINITY, datum, datum)).is_err());
        }
        // Above the admitted uncertainty the operation fails closed, rather
        // than treating a distant real separation as definitely coplanar.
        assert!(matches!(depth_tolerance(1.0e12, 1.0e12, 1.0e12, 1.0e12),
            Err(ProjectionError::InvalidGeometry(_))));
    }

    #[test]
    fn numerically_indeterminate_projected_triangle_cannot_hide_an_edge() {
        let base = 1.0e9;
        let tri = triangle([(base, base), (base + 1.0, base), (base + 2.0, base + 1.0e-7)], -1.0);
        let edge = ProjectedEdge {
            object_id: 1, start: Point2::new(base, base), end: Point2::new(base + 1.0, base),
            start_depth: 0.0, end_depth: 0.0,
        };
        let area = orient(tri.points[0], tri.points[1], tri.points[2]);
        assert!(area != 0.0 && area.abs() <= orient_error_bound(tri.points[0], tri.points[1], tri.points[2]));
        assert_eq!(triangle_occlusion_interval(edge, tri).unwrap(), None);
    }

    #[test]
    fn tiny_projected_triangles_reject_outside_segments_for_either_winding() {
        let triangle = [
            Point2::new(0.0, 0.0),
            Point2::new(1.0e-6, 0.0),
            Point2::new(0.0, 1.0e-6),
        ];
        let outside_start = Point2::new(-1.0e-6, -0.4e-6);
        let outside_end = Point2::new(2.0e-6, -0.4e-6);
        assert_eq!(clip_segment_to_triangle(outside_start, outside_end, triangle), None);

        let crossing_start = Point2::new(-1.0e-6, 0.25e-6);
        let crossing_end = Point2::new(2.0e-6, 0.25e-6);
        let forward = clip_segment_to_triangle(crossing_start, crossing_end, triangle).unwrap();
        let reverse = clip_segment_to_triangle(crossing_start, crossing_end, [triangle[0], triangle[2], triangle[1]]).unwrap();
        assert!(close(forward.0, 1.0 / 3.0) && close(forward.1, 7.0 / 12.0));
        assert!(close(reverse.0, forward.0) && close(reverse.1, forward.1));
    }

    #[test]
    fn coplanar_facet_diagonals_are_suppressed_but_shallow_silhouettes_remain() {
        let planar = EdgeRecord { object_id: 1, start: Vec3::ZERO, end: Vec3::X, adjacent_normals: vec![Vec3::Z, Vec3::Z] };
        let reverse_winding = EdgeRecord { object_id: 1, start: Vec3::ZERO, end: Vec3::X, adjacent_normals: vec![Vec3::Z, -Vec3::Z] };
        let crease = EdgeRecord { object_id: 1, start: Vec3::ZERO, end: Vec3::X, adjacent_normals: vec![Vec3::Z, Vec3::X] };
        let angle = 0.5_f64.to_radians();
        let shallow_silhouette = EdgeRecord {
            object_id: 1,
            start: Vec3::ZERO,
            end: Vec3::X,
            adjacent_normals: vec![Vec3::new(angle.sin(), 0.0, angle.cos()), Vec3::new(angle.sin(), 0.0, -angle.cos())],
        };
        assert!(!is_feature_edge(&planar, Vec3::Z));
        assert!(!is_feature_edge(&reverse_winding, Vec3::Z));
        assert!(is_feature_edge(&crease, Vec3::Z));
        assert!(is_feature_edge(&shallow_silhouette, Vec3::Z));
    }

    #[test]
    fn named_view_planes_are_valid_and_match_the_projection_basis() {
        for preset in [ProjectionPreset::Plan, ProjectionPreset::Front, ProjectionPreset::Side, ProjectionPreset::Isometric] {
            let plane = drawing_plane_for_preset(preset, [12.0, -4.5, 99.8]).unwrap();
            plane.validate().unwrap();
            let (right, up) = preset_axes(preset);
            assert!(near_vec3(point3_to_vec3(plane.u_axis), right, 1.0e-12));
            assert!(near_vec3(point3_to_vec3(plane.v_axis), up, 1.0e-12));
        }
    }

    #[test]
    fn projection_job_view_specs_serialize_as_a_bounded_unique_sequence() {
        let source = SourceIdentity::Foundation {
            foundation_id: "F-1".into(),
            origin: cad_scene_core::FoundationOrigin::FoundationStructuralInput,
        };
        let mut views = BTreeMap::new();
        views.insert(
            ViewSourceRef::DraftDrawing { drawing_id: drafting_core::DrawingId::new(9) },
            ProjectionSpec::new(ProjectionPreset::Plan, BTreeSet::from([source]))
                .with_expected_input_snapshot_fingerprint("c".repeat(64)),
        );
        let job = ProjectionJob {
            document_uuid: "document".into(),
            document_revision: 5,
            scene_fingerprint: "d".repeat(64),
            views,
            limits: ProjectionLimits::default(),
        };
        let encoded = serde_json::to_string(&job).unwrap();
        let decoded: ProjectionJob = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, job);
        assert!(validate_job(&decoded).is_ok());
        let mut bypassed_constructor = decoded;
        bypassed_constructor.limits.max_input_triangles = 0;
        assert!(validate_job(&bypassed_constructor).is_err());
    }
}

fn project_feature_edges(
    selected: &[SelectedObject<'_>],
    basis: ProjectionBasis,
    limits: &ProjectionLimits,
) -> Result<(Vec<GeneratedSegment>, u64, u64), ProjectionError> {
    let mut triangles = Vec::new();
    let mut edges = BTreeMap::<(ObjectId, VertexKey, VertexKey), EdgeRecord>::new();
    for selected_object in selected {
        for triangle in selected_object.object.mesh.triangles() {
            let world = triangle.vertices.map(|p| selected_object.object.transform.transform_point(p));
            if world.iter().any(|p| !p.is_finite()) {
                return Err(ProjectionError::InvalidGeometry(format!("Scene object {} has a non-finite world triangle", selected_object.object_id)));
            }
            let cross = (world[1] - world[0]).cross(world[2] - world[0]);
            let length = cross.length();
            if !length.is_finite() || length <= 1.0e-18 {
                return Err(ProjectionError::InvalidGeometry(format!("Scene object {} contains a degenerate source triangle", selected_object.object_id)));
            }
            let normal = cross / length;
            let mut points = [Point2::new(0.0, 0.0); 3];
            let mut depths = [0.0; 3];
            for index in 0..3 { (points[index], depths[index]) = basis.project(world[index])?; }
            triangles.push(ProjectedTriangle { points, depths });
            check_limit("input_triangles", triangles.len() as u64, limits.max_input_triangles)?;

            for (start, end) in [(world[0], world[1]), (world[1], world[2]), (world[2], world[0])] {
                let start_key = VertexKey::from_point(start);
                let end_key = VertexKey::from_point(end);
                if start_key == end_key { return Err(ProjectionError::InvalidGeometry("source triangle has a zero-length edge".into())); }
                let (a_key, b_key, edge_start, edge_end) = if start_key < end_key {
                    (start_key, end_key, start, end)
                } else { (end_key, start_key, end, start) };
                let key = (selected_object.object_id, a_key, b_key);
                let record = edges.entry(key).or_insert_with(|| EdgeRecord {
                    object_id: selected_object.object_id, start: edge_start, end: edge_end, adjacent_normals: Vec::new(),
                });
                record.adjacent_normals.push(normal);
                if record.adjacent_normals.len() > 256 {
                    return Err(ProjectionError::LimitExceeded { resource: "edge_face_adjacency".into(), requested: record.adjacent_normals.len() as u64, limit: 256 });
                }
                check_limit("unique_edges", edges.len() as u64, limits.max_unique_edges)?;
            }
        }
    }
    if triangles.is_empty() { return Err(ProjectionError::InvalidGeometry("explicit source selection has no mesh triangles".into())); }

    let mut output = Vec::new();
    let mut work = 0_u64;
    let mut feature_edges = 0_u64;
    for edge in edges.values() {
        if !is_feature_edge(edge, basis.toward_camera) { continue; }
        feature_edges = feature_edges.saturating_add(1);
        let (start, start_depth) = basis.project(edge.start)?;
        let (end, end_depth) = basis.project(edge.end)?;
        if (end.x - start.x).hypot(end.y - start.y) <= 1.0e-12 { continue; }
        let projected_edge = ProjectedEdge { object_id: edge.object_id, start, end, start_depth, end_depth };
        for (t0, t1) in visible_edge_intervals(projected_edge, &triangles, limits.max_edge_triangle_tests, &mut work)? {
            if t1 - t0 <= PARAMETER_EPSILON { continue; }
            check_limit("output_entities", output.len() as u64 + 1, limits.max_output_entities)?;
            output.push(GeneratedSegment { object_id: edge.object_id, start: lerp_point(start, end, t0), end: lerp_point(start, end, t1) });
        }
    }
    if output.is_empty() { return Err(ProjectionError::InvalidGeometry("explicit source selection produced no visible feature edges".into())); }
    Ok((output, feature_edges, work))
}

fn is_feature_edge(edge: &EdgeRecord, toward_camera: Vec3) -> bool {
    if edge.adjacent_normals.len() != 2 { return true; }
    let a = edge.adjacent_normals[0];
    let b = edge.adjacent_normals[1];
    let face_alignment = a.dot(b).abs().clamp(0.0, 1.0);
    // Suppress exact coplanar triangulation diagonals and opposite-winding
    // seams before testing silhouette; zero face/view dots otherwise make a
    // planar mesh diagonal look like a camera-plane crossing.
    if face_alignment >= 1.0 - 1.0e-10 { return false; }
    let crease = face_alignment < FEATURE_EDGE_COSINE;
    let silhouette = a.dot(toward_camera) * b.dot(toward_camera) < 0.0;
    crease || silhouette
}

fn visible_edge_intervals(
    edge: ProjectedEdge,
    triangles: &[ProjectedTriangle],
    max_tests: u64,
    work: &mut u64,
) -> Result<Vec<(f64, f64)>, ProjectionError> {
    let mut occluded = Vec::new();
    for triangle in triangles {
        *work = work.checked_add(1).ok_or_else(|| ProjectionError::LimitExceeded { resource: "edge_triangle_tests".into(), requested: u64::MAX, limit: max_tests })?;
        check_limit("edge_triangle_tests", *work, max_tests)?;
        if let Some(interval) = triangle_occlusion_interval(edge, *triangle)? { occluded.push(interval); }
    }
    if occluded.is_empty() { return Ok(vec![(0.0, 1.0)]); }
    occluded.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.total_cmp(&b.1)));
    let mut merged: Vec<(f64, f64)> = Vec::new();
    for interval in occluded {
        if let Some(last) = merged.last_mut() {
            if interval.0 <= last.1 + PARAMETER_EPSILON { last.1 = last.1.max(interval.1); continue; }
        }
        merged.push(interval);
    }
    let mut visible = Vec::new();
    let mut cursor = 0.0;
    for (start, end) in merged {
        if start > cursor + PARAMETER_EPSILON { visible.push((cursor, start.min(1.0))); }
        cursor = cursor.max(end).min(1.0);
    }
    if cursor < 1.0 - PARAMETER_EPSILON { visible.push((cursor, 1.0)); }
    Ok(visible)
}

fn triangle_occlusion_interval(edge: ProjectedEdge, tri: ProjectedTriangle) -> Result<Option<(f64, f64)>, ProjectionError> {
    let Some((t0, t1)) = clip_segment_to_triangle(edge.start, edge.end, tri.points) else { return Ok(None); };
    if t1 - t0 <= PARAMETER_EPSILON { return Ok(None); }
    let p0 = lerp_point(edge.start, edge.end, t0);
    let p1 = lerp_point(edge.start, edge.end, t1);
    let Some(tri_d0) = barycentric_depth(p0, tri) else { return Ok(None); };
    let Some(tri_d1) = barycentric_depth(p1, tri) else { return Ok(None); };
    let edge_d0 = edge.start_depth + (edge.end_depth - edge.start_depth) * t0;
    let edge_d1 = edge.start_depth + (edge.end_depth - edge.start_depth) * t1;
    let tol = depth_tolerance(edge_d0, edge_d1, tri_d0, tri_d1)?;
    let d0 = tri_d0 - edge_d0 + tol;
    let d1 = tri_d1 - edge_d1 + tol;
    if d0 < 0.0 && d1 < 0.0 { return Ok(Some((t0, t1))); }
    if d0 >= 0.0 && d1 >= 0.0 { return Ok(None); }
    let crossing = (t0 + (t1 - t0) * d0 / (d0 - d1)).clamp(t0, t1);
    if d0 < 0.0 { Ok(Some((t0, crossing))) } else { Ok(Some((crossing, t1))) }
}

fn clip_segment_to_triangle(start: Point2, end: Point2, tri: [Point2; 3]) -> Option<(f64, f64)> {
    let area = orient(tri[0], tri[1], tri[2]);
    if !area.is_finite() || area.abs() <= orient_error_bound(tri[0], tri[1], tri[2]) { return None; }
    let winding = area.signum();
    let (mut lower, mut upper) = (0.0_f64, 1.0_f64);
    for index in 0..3 {
        let a = tri[index];
        let b = tri[(index + 1) % 3];
        let f0 = winding * orient(a, b, start);
        let f1 = winding * orient(a, b, end);
        let epsilon = orient_error_bound(a, b, start).max(orient_error_bound(a, b, end));
        if f0 < -epsilon && f1 < -epsilon { return None; }
        if f0 < -epsilon { lower = lower.max((-epsilon - f0) / (f1 - f0)); }
        else if f1 < -epsilon { upper = upper.min((-epsilon - f0) / (f1 - f0)); }
        if lower > upper + PARAMETER_EPSILON { return None; }
    }
    Some((lower.clamp(0.0, 1.0), upper.clamp(0.0, 1.0)))
}

fn barycentric_depth(point: Point2, tri: ProjectedTriangle) -> Option<f64> {
    let [a, b, c] = tri.points;
    let area = orient(a, b, c);
    if !area.is_finite() || area.abs() <= orient_error_bound(a, b, c) { return None; }
    let w0 = orient(b, c, point) / area;
    let w1 = orient(c, a, point) / area;
    let w2 = 1.0 - w0 - w1;
    let depth = w0 * tri.depths[0] + w1 * tri.depths[1] + w2 * tri.depths[2];
    depth.is_finite().then_some(depth)
}

fn depth_tolerance(a: f64, b: f64, c: f64, d: f64) -> Result<f64, ProjectionError> {
    let scale = 1.0_f64.max(a.abs()).max(b.abs()).max(c.abs()).max(d.abs());
    let tolerance = 64.0 * f64::EPSILON * scale;
    if !tolerance.is_finite() || tolerance > MAX_DEPTH_TOLERANCE_M {
        return Err(ProjectionError::InvalidGeometry(format!(
            "orthographic depth precision floor {tolerance} m exceeds the 1 mm uncertainty limit"
        )));
    }
    Ok(tolerance)
}
fn orient(a: Point2, b: Point2, c: Point2) -> f64 { (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x) }
fn orient_error_bound(a: Point2, b: Point2, c: Point2) -> f64 {
    let dx1 = b.x - a.x;
    let dy1 = b.y - a.y;
    let dx2 = c.x - a.x;
    let dy2 = c.y - a.y;
    let product_scale = (dx1 * dy2).abs() + (dy1 * dx2).abs();
    let subtraction_scale = (a.x.abs() + b.x.abs()) * dy2.abs()
        + (a.y.abs() + b.y.abs()) * dx2.abs()
        + (a.x.abs() + c.x.abs()) * dy1.abs()
        + (a.y.abs() + c.y.abs()) * dx1.abs();
    (32.0 * f64::EPSILON * product_scale + 8.0 * f64::EPSILON * subtraction_scale).max(f64::MIN_POSITIVE)
}
fn lerp_point(a: Point2, b: Point2, t: f64) -> Point2 { Point2::new(a.x + (b.x - a.x) * t, a.y + (b.y - a.y) * t) }
