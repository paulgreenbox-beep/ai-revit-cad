//! Validation of the actual, transformed triangle representation.
//!
//! Welding is exact (apart from the two encodings of zero). No render bound,
//! analytic metadata or caller declaration substitutes for this mesh audit.

use crate::broadphase::CpuAabbIndex;
use crate::model::{
    ClashError, ClashOptions, ClashResult, GeometryRepresentation, ObjectEvidence, PreparedObject,
    WorkBudget, normalized_sha256,
};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use viewer_core::{Aabb, SceneObject, Triangle, Vec3};

type VertexKey = [u64; 3];

fn invalid(object: &SceneObject, field: &str, message: impl Into<String>) -> ClashError {
    ClashError::InvalidInput {
        path: format!("objects[{}].{field}", object.object_id),
        message: message.into(),
    }
}

fn canonical_bits(value: f64) -> u64 {
    if value == 0.0 { 0 } else { value.to_bits() }
}

fn vertex_key(value: Vec3) -> VertexKey {
    [
        canonical_bits(value.x),
        canonical_bits(value.y),
        canonical_bits(value.z),
    ]
}

fn validate_transform(object: &SceneObject) -> ClashResult<()> {
    let transform = object.transform;
    if !transform.translation.is_finite() {
        return Err(invalid(
            object,
            "transform.translation",
            "translation must be finite",
        ));
    }
    if !transform.scale.is_finite()
        || [transform.scale.x, transform.scale.y, transform.scale.z]
            .iter()
            .any(|value| value.abs() <= 1.0e-15)
    {
        return Err(invalid(
            object,
            "transform.scale",
            "scale must be finite and invertible",
        ));
    }
    let q = transform.rotation;
    let norm_squared = q.w * q.w + q.x * q.x + q.y * q.y + q.z * q.z;
    if ![q.w, q.x, q.y, q.z].iter().all(|value| value.is_finite())
        || !norm_squared.is_finite()
        || norm_squared.sqrt() <= 1.0e-15
    {
        return Err(invalid(
            object,
            "transform.rotation",
            "quaternion must be finite and normalizable",
        ));
    }
    Ok(())
}

/// Hashes only transform components and the actual local triangle geometry.
///
/// The versioned binary encoding canonicalizes signed zero, triangle input
/// order and cyclic changes of a triangle's first vertex. It preserves winding
/// and transform components. Object/triangle IDs and all display/source
/// metadata are deliberately excluded from this geometry-only fingerprint.
pub fn geometry_fingerprint(object: &SceneObject) -> ClashResult<String> {
    validate_transform(object)?;
    let mut canonical_triangles = Vec::with_capacity(object.mesh.triangles().len());
    for (index, triangle) in object.mesh.triangles().iter().enumerate() {
        let mut vertices = [[0; 3]; 3];
        for (slot, vertex) in triangle.vertices.iter().copied().enumerate() {
            if !vertex.is_finite() {
                return Err(invalid(
                    object,
                    &format!("mesh.triangles[{index}]"),
                    "vertices must be finite",
                ));
            }
            if !object.transform.transform_point(vertex).is_finite() {
                return Err(invalid(
                    object,
                    &format!("mesh.triangles[{index}]"),
                    "transformed vertices must be finite",
                ));
            }
            vertices[slot] = vertex_key(vertex);
        }
        let rotations = [
            vertices,
            [vertices[1], vertices[2], vertices[0]],
            [vertices[2], vertices[0], vertices[1]],
        ];
        canonical_triangles.push(*rotations.iter().min().expect("three rotations"));
    }
    canonical_triangles.sort_unstable();
    let mut hash = Sha256::new();
    hash.update(b"clash_core/triangle-geometry/v1\0");
    let transform = object.transform;
    let q = transform.rotation;
    for value in [
        transform.translation.x,
        transform.translation.y,
        transform.translation.z,
        q.w,
        q.x,
        q.y,
        q.z,
        transform.scale.x,
        transform.scale.y,
        transform.scale.z,
    ] {
        hash.update(canonical_bits(value).to_le_bytes());
    }
    hash.update((canonical_triangles.len() as u64).to_le_bytes());
    for triangle in canonical_triangles {
        for vertex in triangle {
            for coordinate in vertex {
                hash.update(coordinate.to_le_bytes());
            }
        }
    }
    Ok(format!("sha256:{:x}", hash.finalize()))
}

fn same_sha256(a: &str, b: &str) -> bool {
    match (normalized_sha256(a), normalized_sha256(b)) {
        (Some(a), Some(b)) => a == b,
        _ => false,
    }
}

fn bounded(value: Vec3, maximum: f64) -> bool {
    value.is_finite()
        && [value.x, value.y, value.z]
            .iter()
            .all(|value| value.abs() <= maximum)
}

fn evidence_issues(
    object: &SceneObject,
    fingerprint: &str,
    options: &ClashOptions,
    evidence: Option<&ObjectEvidence>,
    issues: &mut Vec<String>,
) {
    if normalized_sha256(&options.source_fingerprint).is_none() {
        issues.push(
            "SOURCE_FINGERPRINT_UNATTESTED: source fingerprint must be a SHA-256 digest".into(),
        );
    }
    let Some(evidence) = evidence else {
        issues.push(
            "OBJECT_EVIDENCE_MISSING: current triangle representation has no bound evidence".into(),
        );
        return;
    };
    if evidence.object_id != object.object_id {
        issues.push("OBJECT_EVIDENCE_ID_MISMATCH".into());
    }
    if !same_sha256(fingerprint, &evidence.geometry_fingerprint) {
        issues.push("GEOMETRY_FINGERPRINT_MISMATCH: evidence does not bind the current transform and triangles".into());
    }
    if !same_sha256(&options.source_fingerprint, &evidence.source_fingerprint) {
        issues.push(
            "SOURCE_FINGERPRINT_MISMATCH: evidence does not bind the requested source".into(),
        );
    }
    match evidence.representation {
        GeometryRepresentation::ClosedTriangleMesh => {}
        GeometryRepresentation::ApproximateRenderMesh => {
            issues.push(
                "APPROXIMATE_RENDER_MESH: no verified solid classification is supported".into(),
            );
        }
        GeometryRepresentation::Unsupported => {
            issues.push("UNSUPPORTED_REPRESENTATION".into());
        }
    }
}

/// Audits exact welded edge incidence, connectivity and the disk-like vertex
/// neighborhoods. Multiple shells (including nested cavity shells) are outside
/// this version's single interior-witness contract.
fn topology_issue(triangles: &[Triangle]) -> Option<String> {
    if triangles.is_empty() {
        return Some("EMPTY_TRIANGLE_MESH".into());
    }
    let mut vertices = BTreeMap::<VertexKey, usize>::new();
    let mut faces = Vec::<[usize; 3]>::with_capacity(triangles.len());
    let mut incident = Vec::<Vec<usize>>::new();
    let mut edges = BTreeMap::<(usize, usize), Vec<(usize, bool)>>::new();
    for (face, triangle) in triangles.iter().enumerate() {
        let mut ids = [0; 3];
        for (slot, point) in triangle.vertices.iter().enumerate() {
            let next = vertices.len();
            ids[slot] = *vertices.entry(vertex_key(*point)).or_insert_with(|| {
                incident.push(Vec::new());
                next
            });
            incident[ids[slot]].push(face);
        }
        if ids[0] == ids[1] || ids[1] == ids[2] || ids[2] == ids[0] {
            return Some("DEGENERATE_TRIANGLE: exact welded vertices coincide".into());
        }
        for (a, b) in [(ids[0], ids[1]), (ids[1], ids[2]), (ids[2], ids[0])] {
            let edge = (a.min(b), a.max(b));
            edges.entry(edge).or_default().push((face, a < b));
        }
        faces.push(ids);
    }
    let mut adjacency = vec![Vec::<usize>::with_capacity(3); triangles.len()];
    for uses in edges.values() {
        if uses.len() != 2 {
            return Some("OPEN_OR_NONMANIFOLD_EDGE: every exact welded edge must occur exactly twice; T-junctions are not welded".into());
        }
        if uses[0].1 == uses[1].1 {
            return Some("INCONSISTENT_EDGE_ORIENTATION: incident faces must traverse each edge in opposite directions".into());
        }
        adjacency[uses[0].0].push(uses[1].0);
        adjacency[uses[1].0].push(uses[0].0);
    }
    let mut reached = vec![false; triangles.len()];
    let mut stack = vec![0];
    reached[0] = true;
    let mut count = 0;
    while let Some(face) = stack.pop() {
        count += 1;
        for &neighbor in &adjacency[face] {
            if !reached[neighbor] {
                reached[neighbor] = true;
                stack.push(neighbor);
            }
        }
    }
    if count != triangles.len() {
        return Some(
            "MULTIPLE_SHELLS_UNSUPPORTED: a single connected closed triangle shell is required"
                .into(),
        );
    }
    // A connected edge-manifold may still pinch at a vertex. Audit each link
    // separately; marks avoid clearing a triangle-sized buffer for each vertex.
    let mut marks = vec![usize::MAX; triangles.len()];
    for (vertex, incident_faces) in incident.iter().enumerate() {
        stack.push(incident_faces[0]);
        marks[incident_faces[0]] = vertex;
        let mut count = 0;
        while let Some(face) = stack.pop() {
            count += 1;
            for &neighbor in &adjacency[face] {
                if marks[neighbor] != vertex && faces[neighbor].contains(&vertex) {
                    marks[neighbor] = vertex;
                    stack.push(neighbor);
                }
            }
        }
        if count != incident_faces.len() {
            return Some("NONMANIFOLD_VERTEX: the incident triangle fan is disconnected".into());
        }
    }
    None
}

pub(crate) fn prepare_object(
    object: &SceneObject,
    options: &ClashOptions,
    evidence: Option<&ObjectEvidence>,
    work: &mut WorkBudget,
) -> ClashResult<PreparedObject> {
    validate_transform(object)?;
    let source_triangles = object.mesh.triangles();
    if source_triangles.len() > options.limits.max_triangles_per_object {
        return Err(ClashError::ResourceLimit {
            message: format!(
                "object {} exceeds max_triangles_per_object",
                object.object_id
            ),
        });
    }
    let maximum = options.limits.max_abs_coordinate_m;
    if !bounded(object.transform.translation, maximum) {
        return Err(invalid(
            object,
            "transform.translation",
            "translation exceeds the permitted coordinate magnitude",
        ));
    }
    let fingerprint = geometry_fingerprint(object)?;
    let mut issues = Vec::new();
    evidence_issues(object, &fingerprint, options, evidence, &mut issues);
    let mut ids = BTreeSet::new();
    let mut triangles = Vec::with_capacity(source_triangles.len());
    let mut bounds = Aabb::empty();
    let mut area_sum = 0.0;
    let mut degenerate = false;
    for (index, triangle) in source_triangles.iter().enumerate() {
        if !ids.insert(triangle.triangle_id) {
            return Err(invalid(
                object,
                &format!("mesh.triangles[{index}].triangle_id"),
                "triangle IDs must be unique within an object",
            ));
        }
        let mut world = [Vec3::ZERO; 3];
        for (slot, vertex) in triangle.vertices.iter().copied().enumerate() {
            if !bounded(vertex, maximum) {
                return Err(invalid(
                    object,
                    &format!("mesh.triangles[{index}]"),
                    "local vertex exceeds the permitted coordinate magnitude",
                ));
            }
            world[slot] = object.transform.transform_point(vertex);
            if !bounded(world[slot], maximum) {
                return Err(invalid(
                    object,
                    &format!("mesh.triangles[{index}]"),
                    "world vertex exceeds the permitted coordinate magnitude",
                ));
            }
            bounds.include_point(world[slot]);
        }
        work.charge()?;
        let edges = [
            world[1] - world[0],
            world[2] - world[1],
            world[0] - world[2],
        ];
        let longest = edges
            .iter()
            .map(|edge| edge.length())
            .fold(0.0_f64, f64::max);
        let double_area = edges[0].cross(world[2] - world[0]).length();
        if !longest.is_finite() || !double_area.is_finite() {
            return Err(invalid(
                object,
                &format!("mesh.triangles[{index}]"),
                "triangle arithmetic exceeds the supported numeric range",
            ));
        }
        if longest <= options.tolerance_m || double_area <= options.tolerance_m * longest {
            degenerate = true;
        }
        area_sum += double_area * 0.5;
        triangles.push(Triangle {
            triangle_id: triangle.triangle_id,
            vertices: world,
        });
    }
    if degenerate {
        issues.push("DEGENERATE_OR_UNRESOLVED_TRIANGLE: triangle altitude is not larger than the requested tolerance".into());
    }
    if let Some(issue) = topology_issue(&triangles) {
        issues.push(issue);
    }
    let bounds = (!triangles.is_empty()).then_some(bounds);
    // Geometry and topology are inspected even without attestation, but the
    // potentially expensive proof predicates are reserved for eligible solids.
    let mut interior_witness = None;
    if issues.is_empty() {
        let origin = bounds.expect("nonempty audited mesh").center();
        let mut six_volume = 0.0;
        let mut correction = 0.0;
        let mut absolute_terms = 0.0;
        for triangle in &triangles {
            let [a, b, c] = triangle.vertices.map(|point| point - origin);
            let term = a.dot(b.cross(c));
            absolute_terms += term.abs();
            let corrected = term - correction;
            let sum = six_volume + corrected;
            correction = (sum - six_volume) - corrected;
            six_volume = sum;
        }
        let volume_guard = (6.0 * options.tolerance_m * area_sum).max(absolute_terms * 1.0e-14);
        if !six_volume.is_finite() || !volume_guard.is_finite() || six_volume.abs() <= volume_guard
        {
            issues.push("UNRESOLVED_SOLID_VOLUME: a nonzero enclosed volume could not be established at the requested tolerance".into());
        } else if let Some(reason) =
            crate::narrowphase::audit_self_intersections(&triangles, options.tolerance_m, work)?
        {
            issues.push(reason);
        } else {
            interior_witness =
                crate::narrowphase::find_interior_witness(&triangles, options.tolerance_m, work)?;
            if interior_witness.map_or(true, |point| !bounded(point, maximum)) {
                interior_witness = None;
                issues.push("INTERIOR_WITNESS_UNRESOLVED: a strictly interior point could not be established".into());
            }
        }
    }
    let verified = issues.is_empty();
    let triangle_index = if verified {
        let triangle_bounds: Vec<Aabb> =
            triangles.iter().map(|triangle| triangle.bounds()).collect();
        Some(CpuAabbIndex::build(&triangle_bounds)?)
    } else {
        None
    };
    Ok(PreparedObject {
        object_id: object.object_id,
        triangles,
        bounds,
        geometry_fingerprint: fingerprint,
        issues,
        verified,
        interior_witness,
        triangle_index,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use viewer_core::{ExactGeometryRef, ExactGeometrySource, Mesh, Quat};

    fn cube(id: u64) -> SceneObject {
        SceneObject::new(id, "box", Mesh::cuboid(Vec3::new(1.0, 1.0, 1.0)))
    }

    fn options() -> ClashOptions {
        ClashOptions {
            source_fingerprint: "ab".repeat(32),
            ..ClashOptions::default()
        }
    }

    fn evidence(object: &SceneObject, options: &ClashOptions) -> ObjectEvidence {
        ObjectEvidence {
            object_id: object.object_id,
            geometry_fingerprint: geometry_fingerprint(object).unwrap(),
            source_fingerprint: options.source_fingerprint.clone(),
            representation: GeometryRepresentation::ClosedTriangleMesh,
        }
    }

    fn prepare(
        object: &SceneObject,
        options: &ClashOptions,
        evidence: Option<&ObjectEvidence>,
    ) -> ClashResult<PreparedObject> {
        let mut work = WorkBudget {
            triangle_tests: 0,
            limit: 100_000,
        };
        prepare_object(object, options, evidence, &mut work)
    }

    #[test]
    fn attested_cube_has_actual_world_bounds_and_interior_witness() {
        let mut object = cube(7);
        object.transform.translation = Vec3::new(3.0, 4.0, 5.0);
        let options = options();
        let bound = evidence(&object, &options);
        let prepared = prepare(&object, &options, Some(&bound)).unwrap();
        assert!(prepared.verified, "{:?}", prepared.issues);
        assert_eq!(
            prepared.bounds.unwrap(),
            Aabb::new(Vec3::new(2.5, 3.5, 4.5), Vec3::new(3.5, 4.5, 5.5))
        );
        assert!(prepared.interior_witness.is_some());
        assert!(prepared.triangle_index.is_some());
    }

    #[test]
    fn fingerprint_is_canonical_geometry_only_and_binds_transform() {
        let mut object = cube(1);
        let original = geometry_fingerprint(&object).unwrap();
        object.object_id = 123;
        object.name = "different name".into();
        object.visible = false;
        object.selected = true;
        object.highlighted = true;
        object.color = [0.0; 4];
        object.exact_geometry = Some(ExactGeometryRef {
            revision: "untrusted".into(),
            source: ExactGeometrySource::Sphere { radius: 999.0 },
        });
        object.transform.translation = Vec3::new(-0.0, 0.0, -0.0);
        let triangles = object
            .mesh
            .triangles()
            .iter()
            .rev()
            .enumerate()
            .map(|(index, triangle)| {
                Triangle::new(
                    index as u32,
                    triangle.vertices[1],
                    triangle.vertices[2],
                    triangle.vertices[0],
                )
            })
            .collect();
        object.mesh = Mesh::new(triangles);
        assert_eq!(geometry_fingerprint(&object).unwrap(), original);
        object.transform.translation.x = 0.001;
        assert_ne!(geometry_fingerprint(&object).unwrap(), original);
    }

    #[test]
    fn metadata_cannot_attest_an_open_or_approximate_mesh() {
        let mut object = cube(1);
        object.mesh = Mesh::new(object.mesh.triangles()[1..].to_vec());
        object.exact_geometry = Some(ExactGeometryRef {
            revision: "not geometry proof".into(),
            source: ExactGeometrySource::Box {
                size: Vec3::new(1.0, 1.0, 1.0),
            },
        });
        let options = options();
        let mut bound = evidence(&object, &options);
        let prepared = prepare(&object, &options, Some(&bound)).unwrap();
        assert!(!prepared.verified);
        assert!(
            prepared
                .issues
                .iter()
                .any(|reason| reason.contains("OPEN_OR_NONMANIFOLD_EDGE"))
        );
        bound.representation = GeometryRepresentation::ApproximateRenderMesh;
        let prepared = prepare(&object, &options, Some(&bound)).unwrap();
        assert!(
            prepared
                .issues
                .iter()
                .any(|reason| reason.contains("APPROXIMATE_RENDER_MESH"))
        );
        assert!(prepared.triangle_index.is_none());
    }

    #[test]
    fn t_junction_is_not_soft_welded_into_a_closed_mesh() {
        let mut object = cube(1);
        let mut triangles = object.mesh.triangles().to_vec();
        let [a, b, c] = triangles[0].vertices;
        let midpoint = (a + b) * 0.5;
        triangles[0] = Triangle::new(1, a, midpoint, c);
        triangles.push(Triangle::new(13, midpoint, b, c));
        object.mesh = Mesh::new(triangles);
        let options = options();
        let bound = evidence(&object, &options);
        let prepared = prepare(&object, &options, Some(&bound)).unwrap();
        assert!(!prepared.verified);
        assert!(
            prepared
                .issues
                .iter()
                .any(|reason| reason.contains("OPEN_OR_NONMANIFOLD_EDGE"))
        );
    }

    #[test]
    fn missing_stale_and_wrong_source_evidence_remain_unverified() {
        let object = cube(1);
        let options = options();
        assert!(!prepare(&object, &options, None).unwrap().verified);
        let mut bound = evidence(&object, &options);
        bound.geometry_fingerprint = "cd".repeat(32);
        assert!(!prepare(&object, &options, Some(&bound)).unwrap().verified);
        bound = evidence(&object, &options);
        bound.source_fingerprint = "ef".repeat(32);
        assert!(!prepare(&object, &options, Some(&bound)).unwrap().verified);
        bound = evidence(&object, &options);
        bound.object_id = 2;
        assert!(!prepare(&object, &options, Some(&bound)).unwrap().verified);
    }

    #[test]
    fn optional_sha_prefix_and_hex_case_bind_the_same_evidence() {
        let object = cube(1);
        let options = options();
        let mut bound = evidence(&object, &options);
        bound.source_fingerprint = format!("sha256:{}", bound.source_fingerprint.to_uppercase());
        bound.geometry_fingerprint = bound
            .geometry_fingerprint
            .strip_prefix("sha256:")
            .unwrap()
            .to_uppercase();
        assert!(prepare(&object, &options, Some(&bound)).unwrap().verified);
    }

    #[test]
    fn invalid_quaternions_and_singular_scales_are_typed_errors() {
        let mut object = cube(1);
        let options = options();
        for q in [
            Quat {
                w: f64::NAN,
                x: 0.0,
                y: 0.0,
                z: 0.0,
            },
            Quat {
                w: 0.0,
                x: 0.0,
                y: 0.0,
                z: 0.0,
            },
            Quat {
                w: f64::MAX,
                x: 0.0,
                y: 0.0,
                z: 0.0,
            },
        ] {
            object.transform.rotation = q;
            assert!(matches!(
                prepare(&object, &options, None),
                Err(ClashError::InvalidInput { .. })
            ));
            assert!(geometry_fingerprint(&object).is_err());
        }
        object.transform.rotation = Quat::IDENTITY;
        object.transform.scale.x = 0.0;
        assert!(matches!(
            prepare(&object, &options, None),
            Err(ClashError::InvalidInput { .. })
        ));
    }

    #[test]
    fn negative_scale_preserves_a_valid_closed_solid() {
        let mut object = cube(1);
        object.transform.scale = Vec3::new(-1.0, 2.0, 0.5);
        let options = options();
        let bound = evidence(&object, &options);
        let prepared = prepare(&object, &options, Some(&bound)).unwrap();
        assert!(prepared.verified, "{:?}", prepared.issues);
        assert_eq!(prepared.bounds.unwrap().extent(), Vec3::new(1.0, 2.0, 0.5));
    }

    #[test]
    fn concave_i_profile_prism_is_not_rejected_for_nonconvexity() {
        // Metres: b=.2, h=.3, tw=.012, tf=.02. Cap triangles preserve all
        // section boundary vertices and share exact coordinates with sides.
        let xy = [
            (-0.1, -0.15),
            (0.1, -0.15),
            (0.1, -0.13),
            (0.006, -0.13),
            (0.006, 0.13),
            (0.1, 0.13),
            (0.1, 0.15),
            (-0.1, 0.15),
            (-0.1, 0.13),
            (-0.006, 0.13),
            (-0.006, -0.13),
            (-0.1, -0.13),
        ];
        let cross = |a: usize, b: usize, c: usize| {
            let (ax, ay) = xy[a];
            let (bx, by) = xy[b];
            let (cx, cy) = xy[c];
            (bx - ax) * (cy - ay) - (by - ay) * (cx - ax)
        };
        let mut remaining: Vec<usize> = (0..xy.len()).collect();
        let mut cap = Vec::new();
        while remaining.len() > 3 {
            let ear = (0..remaining.len())
                .find(|&slot| {
                    let a = remaining[(slot + remaining.len() - 1) % remaining.len()];
                    let b = remaining[slot];
                    let c = remaining[(slot + 1) % remaining.len()];
                    cross(a, b, c) > 0.0
                        && !remaining.iter().copied().any(|p| {
                            p != a
                                && p != b
                                && p != c
                                && cross(a, b, p) >= 0.0
                                && cross(b, c, p) >= 0.0
                                && cross(c, a, p) >= 0.0
                        })
                })
                .expect("simple I-profile has an ear");
            cap.push([
                remaining[(ear + remaining.len() - 1) % remaining.len()],
                remaining[ear],
                remaining[(ear + 1) % remaining.len()],
            ]);
            remaining.remove(ear);
        }
        cap.push([remaining[0], remaining[1], remaining[2]]);
        let point = |index: usize, z| Vec3::new(xy[index].0, xy[index].1, z);
        let mut triangles = Vec::new();
        for [a, b, c] in cap {
            let id = triangles.len() as u32;
            triangles.push(Triangle::new(
                id,
                point(c, -0.5),
                point(b, -0.5),
                point(a, -0.5),
            ));
            triangles.push(Triangle::new(
                id + 1,
                point(a, 0.5),
                point(b, 0.5),
                point(c, 0.5),
            ));
        }
        for a in 0..xy.len() {
            let b = (a + 1) % xy.len();
            let id = triangles.len() as u32;
            triangles.push(Triangle::new(
                id,
                point(a, -0.5),
                point(b, -0.5),
                point(b, 0.5),
            ));
            triangles.push(Triangle::new(
                id + 1,
                point(a, -0.5),
                point(b, 0.5),
                point(a, 0.5),
            ));
        }
        let object = SceneObject::new(0, "concave I profile", Mesh::new(triangles));
        let options = options();
        let bound = evidence(&object, &options);
        let prepared = prepare(&object, &options, Some(&bound)).unwrap();
        assert!(prepared.verified, "{:?}", prepared.issues);
    }

    #[test]
    fn nested_individual_solids_prepare_but_multiple_shell_object_is_unverified() {
        let outer = SceneObject::new(1, "outer", Mesh::cuboid(Vec3::new(4.0, 4.0, 4.0)));
        let inner = cube(2);
        let options = options();
        let outer_bound = evidence(&outer, &options);
        let inner_bound = evidence(&inner, &options);
        assert!(
            prepare(&outer, &options, Some(&outer_bound))
                .unwrap()
                .verified
        );
        assert!(
            prepare(&inner, &options, Some(&inner_bound))
                .unwrap()
                .verified
        );
        let mut combined = outer.mesh.triangles().to_vec();
        combined.extend(inner.mesh.triangles().iter().map(|triangle| Triangle {
            triangle_id: triangle.triangle_id + 12,
            vertices: triangle.vertices,
        }));
        let combined = SceneObject::new(3, "nested shells", Mesh::new(combined));
        let bound = evidence(&combined, &options);
        let prepared = prepare(&combined, &options, Some(&bound)).unwrap();
        assert!(!prepared.verified);
        assert!(
            prepared
                .issues
                .iter()
                .any(|reason| reason.contains("MULTIPLE_SHELLS_UNSUPPORTED"))
        );
    }

    #[test]
    fn duplicate_triangle_ids_and_coordinate_and_work_limits_refuse_input() {
        let mut object = cube(1);
        let options = options();
        let mut triangles = object.mesh.triangles().to_vec();
        triangles[1].triangle_id = triangles[0].triangle_id;
        object.mesh = Mesh::new(triangles);
        assert!(matches!(
            prepare(&object, &options, None),
            Err(ClashError::InvalidInput { .. })
        ));
        let mut object = cube(1);
        object.transform.translation.x = options.limits.max_abs_coordinate_m + 1.0;
        assert!(matches!(
            prepare(&object, &options, None),
            Err(ClashError::InvalidInput { .. })
        ));
        let object = cube(1);
        let mut work = WorkBudget {
            triangle_tests: 0,
            limit: 0,
        };
        assert!(matches!(
            prepare_object(&object, &options, None, &mut work),
            Err(ClashError::ResourceLimit { .. })
        ));
    }

    #[test]
    fn a_folded_closed_topology_does_not_establish_a_verified_solid() {
        let mut object = cube(1);
        let triangles = object
            .mesh
            .triangles()
            .iter()
            .map(|triangle| Triangle {
                triangle_id: triangle.triangle_id,
                vertices: triangle.vertices.map(|point| {
                    if point == Vec3::new(-0.5, -0.5, -0.5) {
                        Vec3::new(0.75, 0.75, 0.75)
                    } else {
                        point
                    }
                }),
            })
            .collect();
        object.mesh = Mesh::new(triangles);
        let options = options();
        let bound = evidence(&object, &options);
        assert!(!prepare(&object, &options, Some(&bound)).unwrap().verified);
    }
}
