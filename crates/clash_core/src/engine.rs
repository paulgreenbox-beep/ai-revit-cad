use crate::model::*;
use crate::{broadphase, narrowphase, preparation};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use viewer_core::{Aabb, ObjectId, Scene};

const ENGINE_VERSION: &str = "clash_core/1-triangle-mesh-cpu";
const MAX_TEXT: usize = 4096;

fn invalid(path: &str, message: impl Into<String>) -> ClashError {
    ClashError::InvalidInput {
        path: path.into(),
        message: message.into(),
    }
}
fn limit(message: impl Into<String>) -> ClashError {
    ClashError::ResourceLimit {
        message: message.into(),
    }
}
fn ordered_pair(a: ObjectId, b: ObjectId) -> (ObjectId, ObjectId) {
    if a < b { (a, b) } else { (b, a) }
}
fn valid_bounds(bounds: Aabb, max: f64) -> bool {
    bounds.min.is_finite()
        && bounds.max.is_finite()
        && bounds.min.x <= bounds.max.x
        && bounds.min.y <= bounds.max.y
        && bounds.min.z <= bounds.max.z
        && [
            bounds.min.x,
            bounds.min.y,
            bounds.min.z,
            bounds.max.x,
            bounds.max.y,
            bounds.max.z,
        ]
        .iter()
        .all(|v| v.abs() <= max)
}
fn validate_options(options: &ClashOptions) -> ClashResult<()> {
    if !options.tolerance_m.is_finite() || !(1.0e-12..=1.0e-2).contains(&options.tolerance_m) {
        return Err(invalid(
            "tolerance_m",
            "expected finite metres within 1e-12..=1e-2",
        ));
    }
    if !options.clearance_m.is_finite() || !(0.0..=10_000.0).contains(&options.clearance_m) {
        return Err(invalid(
            "clearance_m",
            "expected finite nonnegative clearance <=10000 metres",
        ));
    }
    if !options.source_fingerprint.is_empty()
        && normalized_sha256(&options.source_fingerprint).is_none()
    {
        return Err(invalid(
            "source_fingerprint",
            "expected SHA-256 or empty unattested source",
        ));
    }
    let l = &options.limits;
    if l.max_objects == 0
        || l.max_objects > 1_000_000
        || l.max_triangles_per_object == 0
        || l.max_triangles_per_object > 2_000_000
        || l.max_total_triangles == 0
        || l.max_total_triangles > 10_000_000
        || l.max_candidates == 0
        || l.max_candidates > 10_000_000
        || l.max_triangle_tests == 0
        || l.max_triangle_tests > 1_000_000_000
        || !l.max_abs_coordinate_m.is_finite()
        || !(1.0..=1_000_000.0).contains(&l.max_abs_coordinate_m)
    {
        return Err(invalid(
            "limits",
            "nonzero bounded CPU limits and coordinate magnitude <=1e6 metres are required",
        ));
    }
    if options.object_evidence.len() > l.max_objects {
        return Err(limit("object evidence count exceeds object limit"));
    }
    Ok(())
}

struct BoundJoint<'a> {
    rule: &'a ExplicitJoint,
    matched: bool,
}

/// Inspects all registered objects, including hidden objects, without a GPU or
/// any viewer collision callback. ObjectIds remain scene-local identifiers.
pub fn analyze_scene(
    scene: &Scene,
    options: &ClashOptions,
    explicit_joints: &[ExplicitJoint],
) -> ClashResult<ClashReport> {
    validate_options(options)?;
    if explicit_joints.len() > options.limits.max_candidates {
        return Err(limit("explicit joint count exceeds candidate budget"));
    }
    let mut stats = ClashStats::default();
    let mut total_triangles = 0usize;
    for object in scene.objects() {
        stats.object_count = stats
            .object_count
            .checked_add(1)
            .ok_or_else(|| limit("object count overflow"))?;
        if stats.object_count > options.limits.max_objects {
            return Err(limit("scene object count exceeds limit"));
        }
        if !object.visible {
            stats.hidden_object_count += 1;
        }
        let count = object.mesh.triangles().len();
        if count > options.limits.max_triangles_per_object {
            return Err(limit("one mesh exceeds triangle limit"));
        }
        total_triangles = total_triangles
            .checked_add(count)
            .ok_or_else(|| limit("total triangle count overflow"))?;
        if total_triangles > options.limits.max_total_triangles {
            return Err(limit("scene total triangle limit exceeded"));
        }
    }
    let mut evidence = BTreeMap::new();
    for item in &options.object_evidence {
        if scene.get(item.object_id).is_none() {
            return Err(invalid(
                "object_evidence",
                "evidence names an object absent from this scene",
            ));
        }
        if evidence.insert(item.object_id, item).is_some() {
            return Err(invalid("object_evidence", "duplicate object evidence"));
        }
        if item.geometry_fingerprint.len() > MAX_TEXT || item.source_fingerprint.len() > MAX_TEXT {
            return Err(limit("evidence fingerprint text exceeds limit"));
        }
    }

    let mut work = WorkBudget {
        triangle_tests: 0,
        limit: options.limits.max_triangle_tests,
    };
    let mut prepared = Vec::with_capacity(stats.object_count);
    let mut issues: BTreeMap<ObjectId, BTreeSet<String>> = BTreeMap::new();
    for object in scene.objects() {
        let result = preparation::prepare_object(
            object,
            options,
            evidence.get(&object.object_id).copied(),
            &mut work,
        )?;
        if !result.verified {
            let list = issues.entry(object.object_id).or_default();
            list.extend(result.issues.iter().cloned());
            if list.is_empty() {
                list.insert("mesh_not_verified".into());
            }
        }
        prepared.push(result);
    }
    let by_id: BTreeMap<_, _> = prepared.iter().map(|o| (o.object_id, o)).collect();
    let mut joints = BTreeMap::new();
    let mut invalid_joint_binding = false;
    for rule in explicit_joints {
        if rule.object_a == rule.object_b {
            return Err(invalid(
                "explicit_joints",
                "joint requires two distinct scene objects",
            ));
        }
        if rule.connection_id.trim().is_empty()
            || rule.connection_id.len() > 256
            || rule.connection_id.contains('\0')
        {
            return Err(invalid(
                "explicit_joints.connection_id",
                "expected nonempty bounded connection identity",
            ));
        }
        if rule.source_fingerprint.len() > MAX_TEXT
            || rule.geometry_fingerprint_a.len() > MAX_TEXT
            || rule.geometry_fingerprint_b.len() > MAX_TEXT
        {
            return Err(limit("joint fingerprint text exceeds limit"));
        }
        let a = by_id
            .get(&rule.object_a)
            .ok_or_else(|| invalid("explicit_joints", "object_a is absent"))?;
        let b = by_id
            .get(&rule.object_b)
            .ok_or_else(|| invalid("explicit_joints", "object_b is absent"))?;
        if let Some(region) = rule.allowed_contact_region {
            if !valid_bounds(region, options.limits.max_abs_coordinate_m) {
                return Err(invalid(
                    "explicit_joints.allowed_contact_region",
                    "expected finite ordered bounded world AABB",
                ));
            }
        }
        let source = normalized_sha256(&rule.source_fingerprint);
        let matched = source.is_some()
            && source == normalized_sha256(&options.source_fingerprint)
            && normalized_sha256(&rule.geometry_fingerprint_a)
                == normalized_sha256(&a.geometry_fingerprint)
            && normalized_sha256(&rule.geometry_fingerprint_b)
                == normalized_sha256(&b.geometry_fingerprint);
        if !matched {
            invalid_joint_binding = true;
            for id in [rule.object_a, rule.object_b] {
                issues.entry(id).or_default().insert(format!(
                    "explicit_joint_binding_mismatch:{}",
                    rule.connection_id
                ));
            }
        }
        if joints
            .insert(
                ordered_pair(rule.object_a, rule.object_b),
                BoundJoint { rule, matched },
            )
            .is_some()
        {
            return Err(invalid(
                "explicit_joints",
                "only one explicit connection rule per pair is supported",
            ));
        }
    }
    let mut bounds = Vec::new();
    let mut object_indices = Vec::new();
    for (index, object) in prepared.iter().enumerate() {
        if let Some(bound) = object.bounds {
            bounds.push(bound);
            object_indices.push(index);
        }
    }
    let tree = broadphase::CpuAabbIndex::build(&bounds)?;
    // Candidate coverage must include the same tolerance admitted by the final
    // clearance classification, including floating-point boundary rounding.
    let candidates = tree.candidate_pairs(
        &bounds,
        options.clearance_m + options.tolerance_m,
        options.limits.max_candidates,
        &mut stats.broadphase_node_visits,
    )?;
    stats.broadphase_candidates = candidates.len();
    let mut findings = Vec::with_capacity(candidates.len());
    for (left, right) in candidates {
        let a = &prepared[object_indices[left]];
        let b = &prepared[object_indices[right]];
        let mut result = if a.verified && b.verified {
            stats.narrowphase_pairs += 1;
            narrowphase::analyze_pair(a, b, options.tolerance_m, &mut work)?
        } else {
            let mut reasons = Vec::new();
            reasons.extend(
                a.issues
                    .iter()
                    .map(|v| format!("object {}: {v}", a.object_id)),
            );
            reasons.extend(
                b.issues
                    .iter()
                    .map(|v| format!("object {}: {v}", b.object_id)),
            );
            PairGeometryResult {
                classification: ClashClassification::Unverified,
                separation_m: None,
                boundary_distance_m: None,
                method: "unverified_triangle_mesh".into(),
                reasons,
                witnesses: vec![],
            }
        };
        if let Some(distance) = result.separation_m {
            if !distance.is_finite() || distance < 0.0 {
                return Err(invalid(
                    "narrowphase.separation_m",
                    "nonfinite or negative result refused",
                ));
            }
            if result.classification == ClashClassification::Separated
                && distance <= options.clearance_m + options.tolerance_m
            {
                result.classification = ClashClassification::Clearance;
            }
        }
        if result
            .boundary_distance_m
            .is_some_and(|d| !d.is_finite() || d < 0.0)
            || result.witnesses.iter().any(|p| !p.is_finite())
        {
            return Err(invalid("narrowphase", "nonfinite geometric result refused"));
        }
        result.witnesses.truncate(8);
        let pair = ordered_pair(a.object_id, b.object_id);
        let mut underlying = None;
        let mut connection_id = None;
        if let Some(joint) = joints.get(&pair) {
            if !joint.matched {
                result.reasons.push(
                    "explicit_joint_not_applied: provenance or geometry fingerprint mismatch"
                        .into(),
                );
            } else if matches!(
                result.classification,
                ClashClassification::Penetration | ClashClassification::Touching
            ) {
                let permitted = if let Some(region) = joint.rule.allowed_contact_region {
                    interaction_envelope(a.bounds.unwrap(), b.bounds.unwrap(), options.tolerance_m)
                        .is_some_and(|envelope| {
                            contains_bounds(region, envelope, options.tolerance_m)
                        })
                } else {
                    result.classification == ClashClassification::Touching
                };
                if permitted {
                    underlying = Some(result.classification);
                    result.classification = ClashClassification::IntentionalJoint;
                    connection_id = Some(joint.rule.connection_id.clone());
                } else {
                    result.reasons.push("explicit_joint_not_applied: contact exceeds declared region or penetration has no region".into());
                }
            }
        }
        result.reasons.sort();
        result.reasons.dedup();
        findings.push(ClashFinding {
            object_a: pair.0,
            object_b: pair.1,
            classification: result.classification,
            underlying_classification: underlying,
            separation_m: result.separation_m,
            boundary_distance_m: result.boundary_distance_m,
            method: result.method,
            reasons: result.reasons,
            witnesses: result.witnesses,
            connection_id,
        });
    }
    findings.sort_by_key(|f| (f.object_a, f.object_b));
    stats.triangle_tests = work.triangle_tests;
    let object_issues = issues
        .into_iter()
        .map(|(object_id, reasons)| ObjectIssue {
            object_id,
            reasons: reasons.into_iter().collect(),
        })
        .collect::<Vec<_>>();
    let complete = !invalid_joint_binding
        && object_issues.is_empty()
        && findings
            .iter()
            .all(|f| f.classification != ClashClassification::Unverified);
    let input_fingerprint = input_fingerprint(options, explicit_joints, &prepared)?;
    Ok(ClashReport {
        engine_version: ENGINE_VERSION.into(),
        source_fingerprint: options.source_fingerprint.clone(),
        input_fingerprint,
        complete,
        findings,
        object_issues,
        stats,
        limitations: vec![
            "verification_scope=triangle_mesh_only; no BRep equivalence or engineering approval"
                .into(),
            "Only one closed connected orientable shell per verified object is supported".into(),
            "Noncandidate far pairs are not materialized; hidden objects are included".into(),
            "ExactGeometryRef metadata is not an exact geometry solver".into(),
        ],
    })
}

fn contains_bounds(outer: Aabb, inner: Aabb, tol: f64) -> bool {
    outer.min.x - tol <= inner.min.x
        && outer.min.y - tol <= inner.min.y
        && outer.min.z - tol <= inner.min.z
        && outer.max.x + tol >= inner.max.x
        && outer.max.y + tol >= inner.max.y
        && outer.max.z + tol >= inner.max.z
}
fn interaction_envelope(a: Aabb, b: Aabb, tol: f64) -> Option<Aabb> {
    let a = broadphase::expand_bounds(a, tol);
    let b = broadphase::expand_bounds(b, tol);
    let min = a.min.component_max(b.min);
    let max = a.max.component_min(b.max);
    if min.x <= max.x && min.y <= max.y && min.z <= max.z {
        Some(Aabb { min, max })
    } else {
        None
    }
}
fn input_fingerprint(
    options: &ClashOptions,
    joints: &[ExplicitJoint],
    objects: &[PreparedObject],
) -> ClashResult<String> {
    #[derive(Serialize)]
    struct Input<'a> {
        version: &'static str,
        clearance_m: f64,
        tolerance_m: f64,
        source_fingerprint: Option<String>,
        limits: &'a ClashLimits,
        evidence: Vec<&'a ObjectEvidence>,
        joints: Vec<&'a ExplicitJoint>,
        geometry: Vec<(String, &'a str)>,
    }
    let mut evidence = options.object_evidence.iter().collect::<Vec<_>>();
    evidence.sort_by_key(|e| e.object_id);
    let mut joints = joints.iter().collect::<Vec<_>>();
    joints.sort_by(|a, b| {
        ordered_pair(a.object_a, a.object_b)
            .cmp(&ordered_pair(b.object_a, b.object_b))
            .then_with(|| a.connection_id.cmp(&b.connection_id))
    });
    let value = Input {
        version: ENGINE_VERSION,
        clearance_m: options.clearance_m,
        tolerance_m: options.tolerance_m,
        source_fingerprint: normalized_sha256(&options.source_fingerprint),
        limits: &options.limits,
        evidence,
        joints,
        geometry: objects
            .iter()
            .map(|o| (o.object_id.to_string(), o.geometry_fingerprint.as_str()))
            .collect(),
    };
    let bytes = serde_json::to_vec(&value).map_err(|e| ClashError::Serialization {
        message: e.to_string(),
    })?;
    Ok(format!("sha256:{:x}", Sha256::digest(&bytes)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use viewer_core::{Mesh, Quat, SceneObject, Triangle, Vec3};
    fn options(scene: &Scene) -> ClashOptions {
        let source = "a".repeat(64);
        ClashOptions {
            source_fingerprint: source.clone(),
            object_evidence: scene
                .objects()
                .map(|o| ObjectEvidence {
                    object_id: o.object_id,
                    geometry_fingerprint: preparation::geometry_fingerprint(o).unwrap(),
                    source_fingerprint: source.clone(),
                    representation: GeometryRepresentation::ClosedTriangleMesh,
                })
                .collect(),
            ..ClashOptions::default()
        }
    }
    fn cubes(offset: f64) -> Scene {
        let mut scene = Scene::new();
        scene.insert(SceneObject::new(
            1,
            "A",
            Mesh::cuboid(Vec3::new(1.0, 1.0, 1.0)),
        ));
        let mut b = SceneObject::new(2, "B", Mesh::cuboid(Vec3::new(1.0, 1.0, 1.0)));
        b.transform.translation.x = offset;
        scene.insert(b);
        scene
    }
    fn i_profile_mesh() -> Mesh {
        // Independent .2 x .3 m I-profile polygon, web .012 m,
        // flanges .02 m, extruded through one metre. No cap fan crosses voids.
        let polygon = [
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
        let caps = [
            [0, 1, 2],
            [0, 2, 3],
            [0, 3, 10],
            [0, 10, 11],
            [3, 4, 9],
            [3, 9, 10],
            [6, 7, 8],
            [6, 8, 9],
            [6, 9, 4],
            [6, 4, 5],
        ];
        let point = |i: usize, z: f64| Vec3::new(polygon[i].0, polygon[i].1, z);
        let mut triangles = Vec::new();
        for f in caps {
            triangles.push(Triangle::new(
                triangles.len() as u32,
                point(f[2], 0.0),
                point(f[1], 0.0),
                point(f[0], 0.0),
            ));
            triangles.push(Triangle::new(
                triangles.len() as u32,
                point(f[0], 1.0),
                point(f[1], 1.0),
                point(f[2], 1.0),
            ));
        }
        for i in 0..polygon.len() {
            let j = (i + 1) % polygon.len();
            triangles.push(Triangle::new(
                triangles.len() as u32,
                point(i, 0.0),
                point(j, 0.0),
                point(j, 1.0),
            ));
            triangles.push(Triangle::new(
                triangles.len() as u32,
                point(i, 0.0),
                point(j, 1.0),
                point(i, 1.0),
            ));
        }
        Mesh::new(triangles)
    }
    #[test]
    fn rotated_i_profiles_keep_original_ids_across_spatial_bvh_reordering() {
        let permutation = [16, 0, 15, 1, 14, 2, 13, 3, 12, 4, 11, 5, 10, 6, 9, 7, 8];
        for coincident_x in [60.0, 120.0] {
            let mut scene = Scene::new();
            for (i, spatial_slot) in permutation.into_iter().enumerate() {
                let object_id = match i % 3 {
                    0 => 1000 + i as u64,
                    1 => 100000 + i as u64,
                    _ => 900000 + i as u64,
                };
                let mut object = SceneObject::new(
                    object_id,
                    format!("source-namespace-{}:member-{i}", i % 3),
                    i_profile_mesh(),
                );
                object.transform.rotation =
                    Quat::from_axis_angle(Vec3::Y, (i % 3 + 1) as f64 * 0.13);
                object.transform.translation = Vec3::new(spatial_slot as f64 * 3.0, 0.0, 0.0);
                if i == 0 || i == 16 {
                    object.transform.rotation = Quat::from_axis_angle(Vec3::Y, 0.37);
                    object.transform.translation = Vec3::new(coincident_x, 0.0, 2.0);
                }
                scene.insert(object);
            }
            let report = analyze_scene(&scene, &options(&scene), &[])
                .expect("same original bounds must survive spatial BVH sorting");
            assert!(
                report.complete,
                "issues={:?}; findings={:?}",
                report.object_issues, report.findings
            );
            assert_eq!(report.stats.object_count, 17);
            assert_eq!(report.findings.len(), 1);
            assert_eq!(
                (report.findings[0].object_a, report.findings[0].object_b),
                (1000, 100016)
            );
            assert_eq!(
                report.findings[0].classification,
                ClashClassification::Penetration
            );
        }
    }
    #[test]
    fn thirty_millimetres_touch_and_penetration_remain_distinct() {
        for (offset, expected, gap) in [
            (1.03, ClashClassification::Clearance, 0.03),
            (1.0, ClashClassification::Touching, 0.0),
            (0.8, ClashClassification::Penetration, 0.0),
        ] {
            let scene = cubes(offset);
            let report = analyze_scene(&scene, &options(&scene), &[]).unwrap();
            assert!(
                report.complete,
                "issues={:?}; findings={:?}",
                report.object_issues, report.findings
            );
            assert_eq!(report.findings.len(), 1);
            assert_eq!(report.findings[0].classification, expected);
            assert!((report.findings[0].separation_m.unwrap() - gap).abs() < 1e-7);
        }
    }
    #[test]
    fn hidden_objects_are_checked_and_missing_provenance_stays_unverified() {
        let mut scene = cubes(0.8);
        scene.get_mut(2).unwrap().visible = false;
        let report = analyze_scene(&scene, &options(&scene), &[]).unwrap();
        assert_eq!(report.stats.hidden_object_count, 1);
        assert_eq!(
            report.findings[0].classification,
            ClashClassification::Penetration
        );
        let unverified = analyze_scene(&scene, &ClashOptions::default(), &[]).unwrap();
        assert!(!unverified.complete);
        assert_eq!(
            unverified.findings[0].classification,
            ClashClassification::Unverified
        );
    }
    #[test]
    fn joints_require_exact_binding_and_penetration_region() {
        let scene = cubes(0.8);
        let opts = options(&scene);
        let mut joint = ExplicitJoint {
            object_a: 1,
            object_b: 2,
            connection_id: "connection-12".into(),
            source_fingerprint: opts.source_fingerprint.clone(),
            geometry_fingerprint_a: opts.object_evidence[0].geometry_fingerprint.clone(),
            geometry_fingerprint_b: opts.object_evidence[1].geometry_fingerprint.clone(),
            allowed_contact_region: None,
        };
        assert_eq!(
            analyze_scene(&scene, &opts, &[joint.clone()])
                .unwrap()
                .findings[0]
                .classification,
            ClashClassification::Penetration
        );
        joint.allowed_contact_region = Some(Aabb {
            min: Vec3::new(0.29, -0.51, -0.51),
            max: Vec3::new(0.51, 0.51, 0.51),
        });
        let declared = analyze_scene(&scene, &opts, &[joint.clone()]).unwrap();
        assert_eq!(
            declared.findings[0].classification,
            ClashClassification::IntentionalJoint
        );
        assert_eq!(
            declared.findings[0].underlying_classification,
            Some(ClashClassification::Penetration)
        );
        joint.geometry_fingerprint_a = "0".repeat(64);
        let stale = analyze_scene(&scene, &opts, &[joint]).unwrap();
        assert!(!stale.complete);
        assert_eq!(
            stale.findings[0].classification,
            ClashClassification::Penetration
        );
    }
    #[test]
    fn source_changes_invalidate_evidence_and_report_fingerprint() {
        let mut scene = cubes(1.03);
        let opts = options(&scene);
        let first = analyze_scene(&scene, &opts, &[]).unwrap();
        scene.get_mut(2).unwrap().transform.translation.x = 0.8;
        let stale = analyze_scene(&scene, &opts, &[]).unwrap();
        assert!(!stale.complete);
        assert_ne!(first.input_fingerprint, stale.input_fingerprint);
        let fresh = analyze_scene(&scene, &options(&scene), &[]).unwrap();
        assert_eq!(
            fresh.findings[0].classification,
            ClashClassification::Penetration
        );
    }
    #[test]
    fn invalid_options_duplicate_evidence_and_unbounded_candidates_are_refused() {
        let scene = cubes(0.0);
        let mut opts = options(&scene);
        opts.tolerance_m = f64::NAN;
        assert!(analyze_scene(&scene, &opts, &[]).is_err());
        let mut opts = options(&scene);
        opts.object_evidence.push(opts.object_evidence[0].clone());
        assert!(analyze_scene(&scene, &opts, &[]).is_err());
    }
}
