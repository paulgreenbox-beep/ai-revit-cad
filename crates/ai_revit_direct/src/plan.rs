//! Source-bound diagnostic XY projection of visible scene-mesh triangle edges.
//!
//! This module projects an already-owned viewer scene into a transient drafting
//! snapshot. It does not create or mutate a BIM or LabDocument and does not
//! claim that the projected edges are a normative drawing or authoritative CAD.

use drafting_core::{
    Camera2D, DisplayOptions, DraftEntity, DraftEntityId, DraftLayer, DraftSnapshot, DraftStyle,
    DrawingId, DrawingPlane, EntityGeometry, LayerId, Point2, build_display,
};
use serde_json::json;
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use viewer_core::{ObjectId, Scene};

const MAX_SEGMENTS: usize = 20_000;
const MAX_DIMENSION: u32 = 4_096;
const CAMERA_PADDING_RATIO: f64 = 0.1;
const MAX_PROVENANCE_TEXT: usize = 4096;

#[path = "../../desktop/src/drafting_export.rs"]
mod drafting_export;

/// A diagnostic SVG and its transient drafting-entity to scene-object mapping.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlanExport {
    pub svg: String,
    pub entity_owners: BTreeMap<DraftEntityId, ObjectId>,
    pub generated_segment_count: usize,
    pub omitted_degenerate_edge_occurrences: usize,
}

#[derive(Clone, Copy, Debug, Eq)]
struct PointKey {
    x_bits: u64,
    y_bits: u64,
}

impl PointKey {
    fn new(point: Point2) -> Self {
        let x = canonical_zero(point.x);
        let y = canonical_zero(point.y);
        Self {
            x_bits: x.to_bits(),
            y_bits: y.to_bits(),
        }
    }

    fn x(self) -> f64 {
        f64::from_bits(self.x_bits)
    }

    fn y(self) -> f64 {
        f64::from_bits(self.y_bits)
    }

    fn point(self) -> Point2 {
        Point2::new(self.x(), self.y())
    }
}

impl PartialEq for PointKey {
    fn eq(&self, other: &Self) -> bool {
        self.x_bits == other.x_bits && self.y_bits == other.y_bits
    }
}

impl PartialOrd for PointKey {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for PointKey {
    fn cmp(&self, other: &Self) -> Ordering {
        self.x()
            .total_cmp(&other.x())
            .then_with(|| self.y().total_cmp(&other.y()))
    }
}

type OwnedEdgeKey = (ObjectId, PointKey, PointKey);
type ProjectedEdges = BTreeMap<OwnedEdgeKey, (Point2, Point2)>;

/// Projects selected, visible scene triangles to their world-transformed XY
/// edges and renders the result through the existing pure drafting SVG path.
///
/// The input scene is the only geometry source. Object IDs in the returned map
/// are the original viewer scene IDs; DraftEntityId values are local transient
/// IDs assigned for this export. The caller is responsible for choosing
/// included IDs from the intended physical source scope.
pub fn project_plan_svg(
    scene: &Scene,
    included: &BTreeSet<ObjectId>,
    document_uuid: &str,
    revision: u64,
    scene_fingerprint: &str,
    width: u32,
    height: u32,
) -> Result<PlanExport, String> {
    validate_request(document_uuid, scene_fingerprint, width, height)?;
    let (edges, omitted_degenerate_edge_occurrences) = collect_projected_edges(scene, included)?;

    let layer_id = LayerId::new(1);
    let mut entities = BTreeMap::new();
    let mut entity_owners = BTreeMap::new();
    for (index, (key, (start, end))) in edges.iter().enumerate() {
        let entity_id = DraftEntityId::new(index as u64 + 1);
        entities.insert(
            entity_id,
            DraftEntity {
                id: entity_id,
                layer_id,
                geometry: EntityGeometry::Line {
                    start: *start,
                    end: *end,
                },
                style: DraftStyle::default(),
                revision,
                source: None,
            },
        );
        entity_owners.insert(entity_id, key.0);
    }

    let snapshot = DraftSnapshot {
        document_id: document_uuid.to_owned(),
        document_revision: revision,
        drawing_id: DrawingId::new(1),
        name: "Transient diagnostic XY plan projection".to_owned(),
        revision,
        plane: DrawingPlane::default(),
        entities,
        layers: BTreeMap::from([(
            layer_id,
            DraftLayer {
                id: layer_id,
                name: "Projected scene triangle edges".to_owned(),
                visible: true,
                locked: true,
                style: DraftStyle::default(),
            },
        )]),
        import_sources: BTreeMap::new(),
        source_fingerprint: scene_fingerprint.to_owned(),
    };

    let mut camera = Camera2D::new(width as f64, height as f64);
    if let Some(bounds) = snapshot.bounds(false).map_err(|error| error.to_string())? {
        let padding = (width.min(height) as f64 * CAMERA_PADDING_RATIO).min(24.0);
        camera
            .fit_bounds(bounds, padding)
            .map_err(|error| error.to_string())?;
    }

    let options = DisplayOptions {
        max_primitives: MAX_SEGMENTS,
        ..DisplayOptions::default()
    };
    let display = build_display(&snapshot, &camera, &options).map_err(|error| error.to_string())?;

    let owner_rows = entity_owners
        .iter()
        .map(|(draft_id, object_id)| {
            json!({
                "transient_draft_entity_id": draft_id.get(),
                "viewer_scene_object_id": object_id.to_string(),
            })
        })
        .collect::<Vec<_>>();
    let projected_object_ids = entity_owners
        .values()
        .copied()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .map(|id| id.to_string())
        .collect::<Vec<_>>();
    let metadata = json!({
        "artifact_kind": "diagnostic_plan_projection",
        "projection": "world_transformed_scene_triangle_edges_xy",
        "source": {
            "document_uuid": document_uuid,
            "document_revision": revision,
            "scene_fingerprint": scene_fingerprint,
            "requested_included_object_ids": included.iter().map(|id|id.to_string()).collect::<Vec<_>>(),
            "projected_object_ids": projected_object_ids,
        },
        "units": "metre",
        "generated_segment_count": edges.len(),
        "omitted_degenerate_projected_edge_occurrences":omitted_degenerate_edge_occurrences,
        "projection_linear_tolerance_m":drafting_core::GeometryLimits::default().linear_tolerance_m,
        "entity_owners": owner_rows,
        "representation": "render_scene_triangle_edges",
        "transient_draft_snapshot": true,
        "normative_drawing": false,
        "source_authority": false,
        "hidden_line_removal": false,
        "hidden_scene_objects_projected": false,
    });

    // Use the shared renderer's metadata-aware entry point so provenance names
    // the actual scene fingerprint instead of hashing this transient snapshot
    // as if it were the authoritative model source.
    let svg = drafting_export::render_svg_with_metadata(&display, &metadata)?;
    Ok(PlanExport {
        svg,
        generated_segment_count: edges.len(),
        omitted_degenerate_edge_occurrences,
        entity_owners,
    })
}

fn validate_request(
    document_uuid: &str,
    scene_fingerprint: &str,
    width: u32,
    height: u32,
) -> Result<(), String> {
    if document_uuid.trim().is_empty() || document_uuid.len() > MAX_PROVENANCE_TEXT {
        return Err("document UUID must be non-empty and within the provenance text budget".into());
    }
    if scene_fingerprint.trim().is_empty() || scene_fingerprint.len() > MAX_PROVENANCE_TEXT {
        return Err(
            "scene fingerprint must be non-empty and within the provenance text budget".into(),
        );
    }
    if width == 0 || height == 0 || width > MAX_DIMENSION || height > MAX_DIMENSION {
        return Err(format!(
            "plan dimensions must be in 1..={MAX_DIMENSION} pixels"
        ));
    }
    Ok(())
}

fn collect_projected_edges(
    scene: &Scene,
    included: &BTreeSet<ObjectId>,
) -> Result<(ProjectedEdges, usize), String> {
    let scene_ids = scene
        .objects()
        .map(|object| object.object_id)
        .collect::<BTreeSet<_>>();
    if let Some(missing_id) = included.difference(&scene_ids).next() {
        return Err(format!(
            "included scene object {missing_id} is absent from the supplied scene"
        ));
    }

    let mut edges = ProjectedEdges::new();
    let mut omitted_degenerate = 0;
    for object in scene
        .objects()
        .filter(|object| object.visible && included.contains(&object.object_id))
    {
        for triangle in object.mesh.triangles() {
            let world = triangle
                .vertices
                .map(|vertex| object.transform.transform_point(vertex));
            if world.iter().any(|point| !point.is_finite()) {
                return Err(format!(
                    "scene object {} has a non-finite transformed triangle vertex",
                    object.object_id
                ));
            }

            let points =
                world.map(|point| Point2::new(canonical_zero(point.x), canonical_zero(point.y)));
            for (start, end) in [
                (points[0], points[1]),
                (points[1], points[2]),
                (points[2], points[0]),
            ] {
                // A valid 3D edge may collapse to a zero-length XY projection,
                // including a few residual floating-point bits after a cut.
                // Keep this drawing tolerance identical to the Draft validator.
                // Source bodies and the complete clash scene remain unchanged.
                if start.distance(end)
                    <= drafting_core::GeometryLimits::default().linear_tolerance_m
                {
                    omitted_degenerate += 1;
                    continue;
                }
                let start_key = PointKey::new(start);
                let end_key = PointKey::new(end);
                let (key, ordered_points) = if start_key <= end_key {
                    (
                        (object.object_id, start_key, end_key),
                        (start_key.point(), end_key.point()),
                    )
                } else {
                    (
                        (object.object_id, end_key, start_key),
                        (end_key.point(), start_key.point()),
                    )
                };
                if !edges.contains_key(&key) {
                    edges.insert(key, ordered_points);
                    if edges.len() > MAX_SEGMENTS {
                        return Err(format!("plan segment budget exceeded ({MAX_SEGMENTS})"));
                    }
                }
            }
        }
    }
    Ok((edges, omitted_degenerate))
}

fn canonical_zero(value: f64) -> f64 {
    if value == 0.0 { 0.0 } else { value }
}

#[cfg(test)]
mod tests {
    use super::*;
    use viewer_core::{Mesh, SceneObject, Triangle, Vec3};

    #[test]
    fn near_vertical_cut_edge_uses_drafting_tolerance_and_reports_omission() {
        let mut scene = Scene::new();
        scene.insert(SceneObject::new(
            77,
            "near vertical cut edge",
            Mesh::new(vec![Triangle::new(
                1,
                Vec3::new(0.0, 0.0, 0.0),
                Vec3::new(1e-13, 0.0, 1.0),
                Vec3::new(1.0, 1.0, 0.0),
            )]),
        ));
        let exported = project_plan_svg(
            &scene,
            &BTreeSet::from([77]),
            "synthetic",
            1,
            "synthetic-scene",
            400,
            300,
        )
        .unwrap();
        assert_eq!(exported.generated_segment_count, 2);
        assert_eq!(exported.omitted_degenerate_edge_occurrences, 1);
        assert!(
            exported
                .svg
                .contains("omitted_degenerate_projected_edge_occurrences")
        );
    }

    fn triangle_object(id: ObjectId, offset: Vec3) -> SceneObject {
        let triangle = Triangle::new(
            1,
            Vec3::new(-1.0, 0.0, 0.0),
            Vec3::new(1.0, 0.0, 0.0),
            Vec3::new(0.0, 1.0, 1.0),
        );
        let mut object = SceneObject::new(id, format!("triangle {id}"), Mesh::new(vec![triangle]));
        object.transform.translation = offset;
        object
    }

    #[test]
    fn projects_transformed_triangle_edges_and_maps_transient_owners() {
        let mut scene = Scene::new();
        scene.insert(triangle_object(42, Vec3::new(10.0, -3.0, 5.0)));

        let export = project_plan_svg(
            &scene,
            &BTreeSet::from([42]),
            "document-42",
            7,
            "scene-fingerprint-7",
            200,
            100,
        )
        .unwrap();

        assert_eq!(export.generated_segment_count, 3);
        assert_eq!(export.entity_owners.len(), 3);
        assert!(export.entity_owners.values().all(|owner| *owner == 42));
        assert!(
            export
                .svg
                .contains("width=\"200\" height=\"100\" viewBox=\"0 0 200 100\"")
        );
        assert!(export.svg.contains("M 20 90 L 180 90"));
        assert!(
            export
                .svg
                .contains("world_transformed_scene_triangle_edges_xy")
        );
        assert!(export.svg.contains("scene-fingerprint-7"));
    }

    #[test]
    fn includes_only_requested_visible_objects_and_deduplicates_same_owner_edges() {
        let mut scene = Scene::new();
        let mut included = triangle_object(7, Vec3::ZERO);
        included.mesh = Mesh::new(vec![Triangle::new(
            1,
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(0.0, 0.0, 1.0),
            Vec3::new(1.0, 0.0, 0.0),
        )]);
        scene.insert(included);
        scene.insert(triangle_object(8, Vec3::new(20.0, 0.0, 0.0)));
        let mut hidden = triangle_object(9, Vec3::new(40.0, 0.0, 0.0));
        hidden.visible = false;
        scene.insert(hidden);

        let export = project_plan_svg(
            &scene,
            &BTreeSet::from([7, 9]),
            "document-1",
            1,
            "fingerprint-1",
            320,
            200,
        )
        .unwrap();

        assert_eq!(export.generated_segment_count, 1);
        assert_eq!(
            export.entity_owners.values().copied().collect::<Vec<_>>(),
            vec![7]
        );
    }

    #[test]
    fn validates_dimensions_provenance_and_included_scene_ownership() {
        let scene = Scene::new();
        let included = BTreeSet::new();

        assert!(project_plan_svg(&scene, &included, "", 0, "fingerprint", 100, 100).is_err());
        assert!(project_plan_svg(&scene, &included, "doc", 0, " ", 100, 100).is_err());
        assert!(project_plan_svg(&scene, &included, "doc", 0, "fingerprint", 0, 100).is_err());
        assert!(project_plan_svg(&scene, &included, "doc", 0, "fingerprint", 4097, 100).is_err());
        assert!(
            project_plan_svg(
                &scene,
                &BTreeSet::from([123]),
                "doc",
                0,
                "fingerprint",
                100,
                100,
            )
            .is_err()
        );
    }

    #[test]
    fn rejects_non_finite_transformed_geometry_and_excess_segments() {
        let mut invalid_scene = Scene::new();
        let mut invalid = triangle_object(3, Vec3::ZERO);
        invalid.transform.translation.x = f64::INFINITY;
        invalid_scene.insert(invalid);
        assert!(
            project_plan_svg(
                &invalid_scene,
                &BTreeSet::from([3]),
                "doc",
                1,
                "fingerprint",
                100,
                100,
            )
            .is_err()
        );

        let triangle_count = MAX_SEGMENTS / 3 + 1;
        let triangles = (0..triangle_count)
            .map(|index| {
                let x = index as f64 * 3.0;
                Triangle::new(
                    index as u32 + 1,
                    Vec3::new(x, 0.0, 0.0),
                    Vec3::new(x + 1.0, 0.0, 0.0),
                    Vec3::new(x, 1.0, 1.0),
                )
            })
            .collect();
        let mut large_scene = Scene::new();
        large_scene.insert(SceneObject::new(5, "large mesh", Mesh::new(triangles)));
        assert!(
            project_plan_svg(
                &large_scene,
                &BTreeSet::from([5]),
                "doc",
                1,
                "fingerprint",
                100,
                100,
            )
            .is_err()
        );
    }
}
