//! Independent construction coordinates and document lifecycle checks for
//! CAD-2D-001. CHEAPEST_VERIFICATION_PATH: cargo test -p drafting_core
//! --offline --locked --test editing_goldens -j1, then the complete pure crate.
use drafting_core::*;
use std::f64::consts::{FRAC_PI_2, PI};

fn p(x: f64, y: f64) -> Point2 {
    Point2::new(x, y)
}
fn line(a: Point2, b: Point2) -> EntityGeometry {
    EntityGeometry::Line { start: a, end: b }
}
fn apply(doc: &mut LabDocument, name: &str, operations: Vec<DraftOperation>) -> CommandReceipt {
    doc.apply(CommandEnvelope {
        command_id: name.into(),
        expected_revision: doc.revision(),
        operations,
    })
    .unwrap()
}
fn seed(doc: &mut LabDocument, geometry: EntityGeometry) -> DraftEntityId {
    let name = format!("seed-{}", doc.revision());
    apply(
        doc,
        &name,
        vec![DraftOperation::Create {
            drawing_id: DrawingId::new(1),
            layer_id: LayerId::new(1),
            geometry,
            style: DraftStyle::default(),
        }],
    )
    .created_ids[0]
}
fn snapshot(doc: &LabDocument) -> DraftSnapshot {
    doc.snapshot(DrawingId::new(1)).unwrap()
}
fn near(actual: Point2, expected: Point2) {
    assert!(
        actual.distance(expected) < 1e-8,
        "actual {actual:?}, expected {expected:?}"
    );
}
fn line_golden(actual: &EntityGeometry, a: Point2, b: Point2) {
    let EntityGeometry::Line { start, end } = actual else {
        panic!("expected line: {actual:?}")
    };
    near(*start, a);
    near(*end, b);
}
fn edit_geometry(operations: &[DraftOperation]) -> &EntityGeometry {
    match &operations[0] {
        DraftOperation::Edit { geometry, .. } | DraftOperation::Create { geometry, .. } => geometry,
        _ => panic!("unexpected operation"),
    }
}

#[test]
fn snap_priority_tolerance_hidden_and_excluded_are_explicit() {
    let mut doc = LabDocument::new();
    let endpoint = seed(&mut doc, line(p(0., 0.), p(4., 0.)));
    seed(&mut doc, line(p(-2., 0.09), p(2., 0.09)));
    let s = snapshot(&doc);
    let candidate = snap_point(&s, &SnapQuery::new(p(0., 0.1), 0.1))
        .unwrap()
        .unwrap();
    assert_eq!(candidate.kind, SnapKind::Endpoint);
    assert_eq!(candidate.entity_id, endpoint);
    near(candidate.point, p(0., 0.));
    assert!(
        snap_point(&s, &SnapQuery::new(p(0., 0.1), 0.099))
            .unwrap()
            .is_some()
    ); // midpoint within .01
    let mut endpoint_only = SnapQuery::new(p(0., 0.1), 0.099);
    endpoint_only.modes = SnapModes {
        endpoint: true,
        midpoint: false,
        center: false,
        intersection: false,
    };
    assert!(snap_point(&s, &endpoint_only).unwrap().is_none());
    endpoint_only.tolerance_m = 0.1;
    endpoint_only.excluded_ids = vec![endpoint];
    assert!(snap_point(&s, &endpoint_only).unwrap().is_none());
    apply(
        &mut doc,
        "hide",
        vec![DraftOperation::SetLayer {
            drawing_id: DrawingId::new(1),
            layer_id: LayerId::new(1),
            visible: Some(false),
            locked: None,
            style: None,
        }],
    );
    assert!(
        snap_point(&snapshot(&doc), &SnapQuery::new(p(0., 0.), 1.))
            .unwrap()
            .is_none()
    );
}

#[test]
fn snap_equal_distance_uses_stable_identity_and_curves_use_arc_length_midpoint() {
    let mut doc = LabDocument::new();
    let first = seed(&mut doc, line(p(-1., 0.), p(-2., 0.)));
    seed(&mut doc, line(p(1., 0.), p(2., 0.)));
    let mut query = SnapQuery::new(p(0., 0.), 1.);
    query.modes = SnapModes {
        endpoint: true,
        midpoint: false,
        center: false,
        intersection: false,
    };
    assert_eq!(
        snap_point(&snapshot(&doc), &query)
            .unwrap()
            .unwrap()
            .entity_id,
        first
    );
    let mut curves = LabDocument::new();
    seed(
        &mut curves,
        EntityGeometry::Polyline {
            vertices: vec![
                PolylineVertex::new(p(-1., 0.), 1.),
                PolylineVertex::new(p(1., 0.), 0.),
            ],
            closed: false,
        },
    );
    let mut query = SnapQuery::new(p(0., -1.01), 0.02);
    query.modes = SnapModes {
        endpoint: false,
        midpoint: true,
        center: false,
        intersection: false,
    };
    let hit = snap_point(&snapshot(&curves), &query).unwrap().unwrap();
    assert_eq!(hit.kind, SnapKind::Midpoint);
    near(hit.point, p(0., -1.));
    query.point = p(0., 0.);
    query.modes = SnapModes {
        endpoint: false,
        midpoint: false,
        center: true,
        intersection: false,
    };
    near(
        snap_point(&snapshot(&curves), &query)
            .unwrap()
            .unwrap()
            .point,
        p(0., 0.),
    );
}

#[test]
fn analytic_intersections_match_constructed_chords_tangents_and_arc_domains() {
    let circle = EntityGeometry::Circle {
        center: p(0., 0.),
        radius: 5.,
    };
    let horizontal = line(p(-10., 3.), p(10., 3.));
    let points = geometry_intersections(&circle, &horizontal).unwrap();
    assert_eq!(points.len(), 2);
    near(points[0], p(-4., 3.));
    near(points[1], p(4., 3.));
    let tangent = geometry_intersections(&circle, &line(p(-10., 5.), p(10., 5.))).unwrap();
    assert_eq!(tangent.len(), 1);
    near(tangent[0], p(0., 5.));
    let upper_right = EntityGeometry::Arc {
        center: p(0., 0.),
        radius: 5.,
        start_angle: 0.,
        sweep_angle: FRAC_PI_2,
    };
    let points = geometry_intersections(&upper_right, &horizontal).unwrap();
    assert_eq!(points.len(), 1);
    near(points[0], p(4., 3.));
    let other = EntityGeometry::Circle {
        center: p(6., 0.),
        radius: 5.,
    };
    let points = geometry_intersections(&circle, &other).unwrap();
    assert_eq!(points.len(), 2);
    near(points[0], p(3., -4.));
    near(points[1], p(3., 4.));
    assert!(geometry_intersections(&circle, &circle).unwrap().is_empty());
    assert!(
        geometry_intersections(&line(p(0., 0.), p(1., 0.)), &line(p(2., -1.), p(2., 1.)))
            .unwrap()
            .is_empty()
    );
    assert!(
        geometry_intersections(&line(p(0., 0.), p(2., 0.)), &line(p(1., 0.), p(3., 0.)))
            .unwrap()
            .is_empty()
    );
}

#[test]
fn snap_finite_intersection_is_not_an_infinite_supporting_line_crossing() {
    let mut doc = LabDocument::new();
    seed(&mut doc, line(p(-2., 0.), p(2., 0.)));
    seed(&mut doc, line(p(1., -2.), p(1., 2.)));
    let mut query = SnapQuery::new(p(1.02, 0.02), 0.05);
    query.modes = SnapModes {
        endpoint: false,
        midpoint: false,
        center: false,
        intersection: true,
    };
    let hit = snap_point(&snapshot(&doc), &query).unwrap().unwrap();
    assert_eq!(hit.kind, SnapKind::Intersection);
    near(hit.point, p(1., 0.));
    query.point = p(3., 0.);
    query.tolerance_m = 0.1;
    assert!(snap_point(&snapshot(&doc), &query).unwrap().is_none());
}

#[test]
fn rotate_and_mirror_goldens_keep_analytic_arc_orientation_and_bulges() {
    let mut doc = LabDocument::new();
    let id = seed(
        &mut doc,
        EntityGeometry::Arc {
            center: p(2., 1.),
            radius: 2.,
            start_angle: 0.,
            sweep_angle: FRAC_PI_2,
        },
    );
    let operations = plan_draft_edit(
        &snapshot(&doc),
        &[id],
        DraftEdit::Rotate {
            pivot: p(1., 1.),
            angle_radians: FRAC_PI_2,
        },
    )
    .unwrap();
    let EntityGeometry::Arc {
        center,
        radius,
        start_angle,
        sweep_angle,
    } = edit_geometry(&operations)
    else {
        panic!()
    };
    near(*center, p(1., 2.));
    assert_eq!(*radius, 2.);
    assert!((*start_angle - FRAC_PI_2).abs() < 1e-12);
    assert_eq!(*sweep_angle, FRAC_PI_2);
    let operations = plan_draft_edit(
        &snapshot(&doc),
        &[id],
        DraftEdit::Mirror {
            axis_start: p(0., 0.),
            axis_end: p(0., 2.),
            copy: false,
        },
    )
    .unwrap();
    let EntityGeometry::Arc {
        center,
        start_angle,
        sweep_angle,
        ..
    } = edit_geometry(&operations)
    else {
        panic!()
    };
    near(*center, p(-2., 1.));
    assert!((*start_angle - PI).abs() < 1e-12);
    assert_eq!(*sweep_angle, -FRAC_PI_2);
    let polyline = seed(
        &mut doc,
        EntityGeometry::Polyline {
            vertices: vec![
                PolylineVertex::new(p(1., 1.), 1.),
                PolylineVertex::new(p(3., 1.), 0.),
            ],
            closed: false,
        },
    );
    let operations = plan_draft_edit(
        &snapshot(&doc),
        &[polyline],
        DraftEdit::Mirror {
            axis_start: p(0., 0.),
            axis_end: p(1., 1.),
            copy: true,
        },
    )
    .unwrap();
    let EntityGeometry::Polyline { vertices, .. } = edit_geometry(&operations) else {
        panic!()
    };
    near(vertices[0].point, p(1., 1.));
    near(vertices[1].point, p(1., 3.));
    assert_eq!(vertices[0].bulge, -1.);
}

#[test]
fn copied_entities_use_existing_history_and_survive_save_load_undo_redo() {
    let mut doc = LabDocument::new();
    let original = seed(&mut doc, line(p(0., 0.), p(3., 4.)));
    let ops = plan_draft_edit(
        &snapshot(&doc),
        &[original],
        DraftEdit::Copy { delta: p(5., -1.) },
    )
    .unwrap();
    let copy = apply(&mut doc, "copy", ops).created_ids[0];
    assert_ne!(original, copy);
    line_golden(
        &snapshot(&doc).entity(copy).unwrap().geometry,
        p(5., -1.),
        p(8., 3.),
    );
    let json = doc.to_json().unwrap();
    let mut restored = LabDocument::from_json(&json).unwrap();
    let revision = restored.revision();
    restored.undo("undo-copy", revision).unwrap();
    assert!(!snapshot(&restored).entities.contains_key(&copy));
    let revision = restored.revision();
    restored.redo("redo-copy", revision).unwrap();
    line_golden(
        &snapshot(&restored).entity(copy).unwrap().geometry,
        p(5., -1.),
        p(8., 3.),
    );
    line_golden(
        &snapshot(&restored).entity(original).unwrap().geometry,
        p(0., 0.),
        p(3., 4.),
    );
}

#[test]
fn trim_middle_interval_is_two_atomic_pieces_and_undo_restores_original() {
    let mut doc = LabDocument::new();
    let target = seed(&mut doc, line(p(0., 0.), p(10., 0.)));
    let a = seed(&mut doc, line(p(3., -1.), p(3., 1.)));
    let b = seed(&mut doc, line(p(7., -1.), p(7., 1.)));
    let operations = plan_trim(&snapshot(&doc), target, &[b, a], p(5., 0.)).unwrap();
    assert_eq!(operations.len(), 2);
    line_golden(edit_geometry(&operations), p(0., 0.), p(3., 0.));
    let receipt = apply(&mut doc, "trim", operations);
    let new = receipt.created_ids[0];
    line_golden(
        &snapshot(&doc).entity(new).unwrap().geometry,
        p(7., 0.),
        p(10., 0.),
    );
    let revision = doc.revision();
    doc.undo("undo-trim", revision).unwrap();
    line_golden(
        &snapshot(&doc).entity(target).unwrap().geometry,
        p(0., 0.),
        p(10., 0.),
    );
    assert!(!snapshot(&doc).entities.contains_key(&new));
    assert_eq!(
        plan_trim(&snapshot(&doc), target, &[a, b], p(3., 0.))
            .unwrap_err()
            .code,
        "ambiguous_trim_pick"
    );
}

#[test]
fn circle_trim_keeps_the_opposite_semicircle_and_arc_trim_is_analytic() {
    let mut doc = LabDocument::new();
    let circle = seed(
        &mut doc,
        EntityGeometry::Circle {
            center: p(0., 0.),
            radius: 5.,
        },
    );
    let boundary = seed(&mut doc, line(p(0., -6.), p(0., 6.)));
    let operations = plan_trim(&snapshot(&doc), circle, &[boundary], p(5., 0.)).unwrap();
    let EntityGeometry::Arc {
        center,
        radius,
        start_angle,
        sweep_angle,
    } = edit_geometry(&operations)
    else {
        panic!()
    };
    near(*center, p(0., 0.));
    assert_eq!(*radius, 5.);
    assert!((*start_angle - FRAC_PI_2).abs() < 1e-12);
    assert!((*sweep_angle - PI).abs() < 1e-12);
    let arc = seed(
        &mut doc,
        EntityGeometry::Arc {
            center: p(0., 0.),
            radius: 5.,
            start_angle: 0.,
            sweep_angle: PI,
        },
    );
    let operations = plan_trim(&snapshot(&doc), arc, &[boundary], p(4., 3.)).unwrap();
    let EntityGeometry::Arc {
        start_angle,
        sweep_angle,
        ..
    } = edit_geometry(&operations)
    else {
        panic!()
    };
    assert!((*start_angle - FRAC_PI_2).abs() < 1e-12);
    assert!((*sweep_angle - FRAC_PI_2).abs() < 1e-12);
}

#[test]
fn extend_chooses_first_forward_crossing_and_preserves_other_endpoint() {
    let mut doc = LabDocument::new();
    let target = seed(&mut doc, line(p(0., 0.), p(2., 0.)));
    let a = seed(&mut doc, line(p(5., -1.), p(5., 1.)));
    let b = seed(&mut doc, line(p(10., -1.), p(10., 1.)));
    let operations = plan_extend(&snapshot(&doc), target, &[b, a], p(2., 0.)).unwrap();
    line_golden(edit_geometry(&operations), p(0., 0.), p(5., 0.));
    let c = seed(&mut doc, line(p(-3., -1.), p(-3., 1.)));
    let operations = plan_extend(&snapshot(&doc), target, &[c], p(0., 0.)).unwrap();
    line_golden(edit_geometry(&operations), p(-3., 0.), p(2., 0.));
    let arc = seed(
        &mut doc,
        EntityGeometry::Arc {
            center: p(0., 0.),
            radius: 5.,
            start_angle: 0.,
            sweep_angle: FRAC_PI_2,
        },
    );
    let horizontal = seed(&mut doc, line(p(-6., 0.), p(6., 0.)));
    let operations = plan_extend(&snapshot(&doc), arc, &[horizontal], p(0., 5.)).unwrap();
    let EntityGeometry::Arc {
        start_angle,
        sweep_angle,
        ..
    } = edit_geometry(&operations)
    else {
        panic!()
    };
    assert_eq!(*start_angle, 0.);
    assert!((*sweep_angle - PI).abs() < 1e-12);
}

#[test]
fn offset_goldens_cover_parallel_concentric_and_closed_miter_geometry() {
    line_golden(
        &offset_geometry(&line(p(0., 0.), p(3., 4.)), 5.).unwrap(),
        p(-4., 3.),
        p(-1., 7.),
    );
    assert_eq!(
        offset_geometry(
            &EntityGeometry::Circle {
                center: p(2., 3.),
                radius: 5.
            },
            2.
        )
        .unwrap(),
        EntityGeometry::Circle {
            center: p(2., 3.),
            radius: 7.
        }
    );
    assert!(
        offset_geometry(
            &EntityGeometry::Circle {
                center: p(0., 0.),
                radius: 2.
            },
            -2.
        )
        .is_err()
    );
    let rectangle = EntityGeometry::Polyline {
        vertices: vec![p(0., 0.), p(10., 0.), p(10., 6.), p(0., 6.)]
            .into_iter()
            .map(|p| PolylineVertex::new(p, 0.))
            .collect(),
        closed: true,
    };
    let EntityGeometry::Polyline { vertices, closed } = offset_geometry(&rectangle, 1.).unwrap()
    else {
        panic!()
    };
    assert!(closed);
    for (actual, expected) in vertices
        .iter()
        .zip([p(1., 1.), p(9., 1.), p(9., 5.), p(1., 5.)])
    {
        near(actual.point, expected);
    }
    assert!(offset_geometry(&rectangle, 4.).is_err());
    let curved = EntityGeometry::Polyline {
        vertices: vec![
            PolylineVertex::new(p(0., 0.), 1.),
            PolylineVertex::new(p(2., 0.), 0.),
        ],
        closed: false,
    };
    assert_eq!(
        offset_geometry(&curved, 1.).unwrap_err().code,
        "unsupported_offset"
    );
}

#[test]
fn planners_reject_hidden_locked_duplicates_invalid_axes_and_nonfinite_inputs() {
    let mut doc = LabDocument::new();
    let id = seed(&mut doc, line(p(0., 0.), p(1., 0.)));
    assert!(
        plan_draft_edit(
            &snapshot(&doc),
            &[id, id],
            DraftEdit::Copy { delta: p(1., 0.) }
        )
        .is_err()
    );
    assert_eq!(
        plan_draft_edit(
            &snapshot(&doc),
            &[id],
            DraftEdit::Mirror {
                axis_start: p(0., 0.),
                axis_end: p(0., 0.),
                copy: false
            }
        )
        .unwrap_err()
        .code,
        "degenerate_axis"
    );
    assert!(
        plan_draft_edit(
            &snapshot(&doc),
            &[id],
            DraftEdit::Copy {
                delta: p(f64::NAN, 0.)
            }
        )
        .is_err()
    );
    apply(
        &mut doc,
        "lock",
        vec![DraftOperation::SetLayer {
            drawing_id: DrawingId::new(1),
            layer_id: LayerId::new(1),
            visible: None,
            locked: Some(true),
            style: None,
        }],
    );
    assert_eq!(
        plan_draft_edit(&snapshot(&doc), &[id], DraftEdit::Copy { delta: p(1., 0.) })
            .unwrap_err()
            .code,
        "locked_layer"
    );
    // A locked entity remains a legitimate snap construction target.
    assert!(
        snap_point(&snapshot(&doc), &SnapQuery::new(p(0., 0.), 0.1))
            .unwrap()
            .is_some()
    );
    assert!(snap_point(&snapshot(&doc), &SnapQuery::new(p(0., 0.), f64::NAN)).is_err());
}

#[test]
fn associative_dimension_remeasures_move_and_reports_deleted_target_without_stale_value() {
    let mut doc = LabDocument::new();
    let target = seed(&mut doc, line(p(0., 0.), p(3., 4.)));
    let dimension = LinearDimension {
        first: DimensionAnchor::Entity {
            entity_id: target,
            location: DimensionLocation::Start,
        },
        second: DimensionAnchor::Entity {
            entity_id: target,
            location: DimensionLocation::End,
        },
        offset_m: 2.,
        precision: 2,
    };
    let record = serde_json::to_string(&dimension).unwrap();
    let dimension: LinearDimension = serde_json::from_str(&record).unwrap();
    let resolved = resolve_linear_dimension(&snapshot(&doc), &dimension).unwrap();
    assert_eq!(resolved.status, DimensionStatus::Valid);
    assert_eq!(resolved.value_m, Some(5.));
    assert_eq!(resolved.label, "5.00 m");
    near(resolved.segments[2][0], p(-1.6, 1.2));
    near(resolved.segments[2][1], p(1.4, 5.2));
    apply(
        &mut doc,
        "stretch",
        vec![DraftOperation::Edit {
            drawing_id: DrawingId::new(1),
            id: target,
            geometry: line(p(0., 0.), p(6., 8.)),
        }],
    );
    assert_eq!(
        resolve_linear_dimension(&snapshot(&doc), &dimension)
            .unwrap()
            .value_m,
        Some(10.)
    );
    apply(
        &mut doc,
        "delete-target",
        vec![DraftOperation::Delete {
            drawing_id: DrawingId::new(1),
            ids: vec![target],
        }],
    );
    let resolved = resolve_linear_dimension(&snapshot(&doc), &dimension).unwrap();
    assert_eq!(resolved.status, DimensionStatus::Orphaned);
    assert_eq!(resolved.value_m, None);
    assert!(resolved.segments.is_empty());
    assert_eq!(resolved.missing_entity_ids, vec![target]);
    let revision = doc.revision();
    doc.undo("recover-target", revision).unwrap();
    assert_eq!(
        resolve_linear_dimension(&snapshot(&doc), &dimension)
            .unwrap()
            .value_m,
        Some(10.)
    );
}

#[test]
fn dimension_handles_removed_vertex_hidden_association_and_invalid_payload() {
    let mut doc = LabDocument::new();
    let target = seed(&mut doc, line(p(0., 0.), p(1., 0.)));
    let mut dimension = LinearDimension {
        first: DimensionAnchor::Fixed { point: p(0., 0.) },
        second: DimensionAnchor::Entity {
            entity_id: target,
            location: DimensionLocation::Vertex { index: 3 },
        },
        offset_m: 1.,
        precision: 2,
    };
    assert_eq!(
        resolve_linear_dimension(&snapshot(&doc), &dimension)
            .unwrap()
            .status,
        DimensionStatus::Orphaned
    );
    dimension.second = DimensionAnchor::Entity {
        entity_id: target,
        location: DimensionLocation::End,
    };
    apply(
        &mut doc,
        "hide",
        vec![DraftOperation::SetLayer {
            drawing_id: DrawingId::new(1),
            layer_id: LayerId::new(1),
            visible: Some(false),
            locked: None,
            style: None,
        }],
    );
    let resolved = resolve_linear_dimension(&snapshot(&doc), &dimension).unwrap();
    assert_eq!(resolved.value_m, Some(1.));
    assert!(!resolved.visible);
    dimension.precision = 9;
    assert!(dimension.validate().is_err());
}

#[test]
fn finite_domains_and_distinct_cuts_survive_long_entities_and_small_circles() {
    let long = line(p(-5e11, 0.), p(5e11, 0.));
    let outside = line(p(5e11 + 1., -1.), p(5e11 + 1., 1.));
    assert!(
        geometry_intersections(&long, &outside).unwrap().is_empty(),
        "a normalized epsilon must not admit a crossing one metre past an endpoint"
    );
    let mut doc = LabDocument::new();
    let target = seed(&mut doc, line(p(0., 0.), p(1e12, 0.)));
    let a = seed(&mut doc, line(p(100., -1.), p(100., 1.)));
    let b = seed(&mut doc, line(p(150., -1.), p(150., 1.)));
    let operations = plan_trim(&snapshot(&doc), target, &[a, b], p(125., 0.)).unwrap();
    assert_eq!(operations.len(), 2);
    line_golden(edit_geometry(&operations), p(0., 0.), p(100., 0.));
    let EntityGeometry::Line { start, end } = (match &operations[1] {
        DraftOperation::Create { geometry, .. } => geometry,
        _ => panic!(),
    }) else {
        panic!()
    };
    near(*start, p(150., 0.));
    near(*end, p(1e12, 0.));
    let tiny = EntityGeometry::Circle {
        center: p(0., 0.),
        radius: 1e-8,
    };
    let crossing = geometry_intersections(&tiny, &line(p(-2e-8, 0.), p(2e-8, 0.))).unwrap();
    assert_eq!(crossing.len(), 2);
    assert!((crossing[0].x + 1e-8).abs() < 1e-22);
    assert!((crossing[1].x - 1e-8).abs() < 1e-22);
}

#[test]
fn a_polyline_arc_center_snaps_outside_its_curve_bounds() {
    let mut doc = LabDocument::new();
    // Quarter circle from (1,0) to (0,1), bulge tan(pi/8).
    seed(
        &mut doc,
        EntityGeometry::Polyline {
            vertices: vec![
                PolylineVertex::new(p(1., 0.), (PI / 8.).tan()),
                PolylineVertex::new(p(0., 1.), 0.),
            ],
            closed: false,
        },
    );
    let mut query = SnapQuery::new(p(0., 0.), 1e-6);
    query.modes = SnapModes {
        endpoint: false,
        midpoint: false,
        intersection: false,
        center: true,
    };
    let found = snap_point(&snapshot(&doc), &query).unwrap().unwrap();
    assert_eq!(found.kind, SnapKind::Center);
    near(found.point, p(0., 0.));
}

#[test]
fn tiny_rotation_of_a_large_start_angle_preserves_the_geometric_endpoint() {
    let mut doc = LabDocument::new();
    let source = AnalyticArc {
        center: p(0., 0.),
        radius: 1e8,
        start_angle: 1e12,
        sweep_angle: 1e-6,
    };
    let id = seed(
        &mut doc,
        EntityGeometry::Arc {
            center: source.center,
            radius: source.radius,
            start_angle: source.start_angle,
            sweep_angle: source.sweep_angle,
        },
    );
    let operations = plan_draft_edit(
        &snapshot(&doc),
        &[id],
        DraftEdit::Rotate {
            pivot: p(0., 0.),
            angle_radians: 1e-6,
        },
    )
    .unwrap();
    let EntityGeometry::Arc {
        center,
        radius,
        start_angle,
        sweep_angle,
    } = edit_geometry(&operations)
    else {
        panic!()
    };
    let transformed = AnalyticArc {
        center: *center,
        radius: *radius,
        start_angle: *start_angle,
        sweep_angle: *sweep_angle,
    };
    let original = source.point(0.);
    let (s, c) = 1e-6_f64.sin_cos();
    let expected = p(
        c * original.x - s * original.y,
        s * original.x + c * original.y,
    );
    assert!(transformed.point(0.).distance(expected) < 1e-6);
}

#[test]
fn millimetre_geometry_at_large_origins_has_no_world_sized_eligibility_or_dedup_aperture() {
    let origin = 1e12 - 1.;
    let short = line(p(origin, origin), p(origin + 0.005, origin + 0.005));
    // Their AABBs overlap, but the support lines cross beyond the 5 mm target.
    let beyond = line(
        p(origin + 0.004, origin + 0.008),
        p(origin + 0.008, origin + 0.004),
    );
    assert!(geometry_intersections(&short, &beyond).unwrap().is_empty());
    let circle = EntityGeometry::Circle {
        center: p(origin, 0.),
        radius: 0.002,
    };
    let chord = line(p(origin - 0.01, 0.), p(origin + 0.01, 0.));
    let hits = geometry_intersections(&circle, &chord).unwrap();
    assert_eq!(
        hits.len(),
        2,
        "two representable crossings 4 mm apart must stay distinct"
    );
    assert!(hits[0].x < origin && hits[1].x > origin);
    let mut doc = LabDocument::new();
    let target = seed(&mut doc, short);
    let boundary = seed(&mut doc, beyond);
    assert_eq!(
        plan_trim(
            &snapshot(&doc),
            target,
            &[boundary],
            p(origin + 0.002, origin + 0.002)
        )
        .unwrap_err()
        .code,
        "no_trim_intersection"
    );
    let mut query = SnapQuery::new(p(origin + 0.006, origin + 0.006), 0.01);
    query.modes = SnapModes {
        endpoint: false,
        midpoint: false,
        center: false,
        intersection: true,
    };
    assert!(snap_point(&snapshot(&doc), &query).unwrap().is_none());
}

#[test]
fn offset_precharges_single_and_aggregate_pair_work_before_generating_results() {
    let polyline = |count: usize, y: f64| EntityGeometry::Polyline {
        vertices: (0..count)
            .map(|i| PolylineVertex::new(p(i as f64, y), 0.))
            .collect(),
        closed: false,
    };
    let largest = polyline(GeometryLimits::default().max_vertices, 0.);
    largest.validate(GeometryLimits::default()).unwrap();
    assert_eq!(
        offset_geometry(&largest, 1.).unwrap_err().code,
        "offset_budget"
    );
    let modest = polyline(300, 0.);
    assert!(
        offset_geometry(&modest, 1.).is_ok(),
        "one 300-vertex polyline stays within the pair budget"
    );
    let mut doc = LabDocument::new();
    let ids = [
        seed(&mut doc, modest),
        seed(&mut doc, polyline(300, 5.)),
        seed(&mut doc, polyline(300, 10.)),
    ];
    let before = doc.clone();
    assert_eq!(
        plan_draft_edit(&snapshot(&doc), &ids, DraftEdit::Offset { distance: 1. })
            .unwrap_err()
            .code,
        "offset_budget"
    );
    assert_eq!(doc, before);
}

#[test]
fn coincident_dimension_is_degenerate_instead_of_a_missing_reference() {
    let doc = LabDocument::new();
    let dimension = LinearDimension {
        first: DimensionAnchor::Fixed { point: p(2., 3.) },
        second: DimensionAnchor::Fixed { point: p(2., 3.) },
        offset_m: 1.,
        precision: 2,
    };
    dimension.validate().unwrap();
    assert_eq!(
        resolve_linear_dimension(&snapshot(&doc), &dimension)
            .unwrap_err()
            .code,
        "degenerate_dimension"
    );
}

#[test]
fn a_long_chord_does_not_erase_millimetre_crossings_or_circle_displacement() {
    let long = line(p(-1e12, -1e12), p(1e12, 1e12));
    let circle = EntityGeometry::Circle {
        center: p(0., 0.003),
        radius: 0.005,
    };
    let hits = geometry_intersections(&long, &circle).unwrap();
    assert_eq!(hits.len(), 2);
    // y=x in x^2+(y-.003)^2=.005^2 gives (3 +/- sqrt(41))/2000.
    let lo = (3. - 41_f64.sqrt()) / 2000.;
    let hi = (3. + 41_f64.sqrt()) / 2000.;
    assert!(hits[0].distance(p(lo, lo)) < 1e-14);
    assert!(hits[1].distance(p(hi, hi)) < 1e-14);
    let tiny = EntityGeometry::Circle {
        center: p(0., 0.),
        radius: 1e-6,
    };
    let hits = geometry_intersections(&line(p(-1e12, 0.), p(1e12, 0.)), &tiny).unwrap();
    assert_eq!(hits.len(), 2);
    assert_eq!(hits[0], p(-1e-6, 0.));
    assert_eq!(hits[1], p(1e-6, 0.));
}

#[test]
fn shared_authored_vertex_is_one_exact_crossing_for_intersection_snap_and_trim() {
    let target = line(
        p(-536.9390985261189, 764.7656102356596),
        p(357.9593990174126, -509.84374015710637),
    );
    let boundary = EntityGeometry::Polyline {
        vertices: vec![
            PolylineVertex::new(p(-311.18327130569924, 373.99545343767295), 0.),
            PolylineVertex::new(p(0., 0.), 0.),
            PolylineVertex::new(p(500.2673719043669, -222.16101346690903), 0.),
        ],
        closed: false,
    };
    assert_eq!(
        geometry_intersections(&target, &boundary).unwrap(),
        vec![p(0., 0.)]
    );
    assert_eq!(
        geometry_intersections(&boundary, &target).unwrap(),
        vec![p(0., 0.)]
    );
    let mut doc = LabDocument::new();
    let id = seed(&mut doc, target);
    let boundary_id = seed(&mut doc, boundary);
    let mut query = SnapQuery::new(p(0., 0.), 1e-10);
    query.modes = SnapModes {
        endpoint: false,
        midpoint: false,
        center: false,
        intersection: true,
    };
    let hit = snap_point(&snapshot(&doc), &query).unwrap().unwrap();
    assert_eq!(hit.kind, SnapKind::Intersection);
    assert_eq!(hit.point, p(0., 0.));
    let operations = plan_trim(&snapshot(&doc), id, &[boundary_id], p(-100., 150.)).unwrap();
    assert_eq!(operations.len(), 1);
    let EntityGeometry::Line { start, end } = edit_geometry(&operations) else {
        panic!()
    };
    assert_eq!(*start, p(0., 0.));
    assert_eq!(*end, p(357.9593990174126, -509.84374015710637));
    assert_eq!(
        plan_trim(&snapshot(&doc), id, &[boundary_id], p(0., 0.))
            .unwrap_err()
            .code,
        "ambiguous_trim_pick"
    );
}

#[test]
fn a_closed_polyline_has_no_start_or_end_dimension_anchor_to_retarget_by_cyclic_reorder() {
    let mut doc = LabDocument::new();
    let vertices = vec![p(0., 0.), p(3., 0.), p(0., 2.)]
        .into_iter()
        .map(|point| PolylineVertex::new(point, 0.))
        .collect::<Vec<_>>();
    let id = seed(
        &mut doc,
        EntityGeometry::Polyline {
            vertices: vertices.clone(),
            closed: false,
        },
    );
    let dimension = LinearDimension {
        first: DimensionAnchor::Entity {
            entity_id: id,
            location: DimensionLocation::Start,
        },
        second: DimensionAnchor::Entity {
            entity_id: id,
            location: DimensionLocation::End,
        },
        offset_m: 1.,
        precision: 2,
    };
    let resolved = resolve_linear_dimension(&snapshot(&doc), &dimension).unwrap();
    assert_eq!(resolved.status, DimensionStatus::Valid);
    assert_eq!(resolved.value_m, Some(2.));
    apply(
        &mut doc,
        "close-ring",
        vec![DraftOperation::Edit {
            drawing_id: DrawingId::new(1),
            id,
            geometry: EntityGeometry::Polyline {
                vertices: vertices.clone(),
                closed: true,
            },
        }],
    );
    let resolved = resolve_linear_dimension(&snapshot(&doc), &dimension).unwrap();
    assert_eq!(resolved.status, DimensionStatus::Orphaned);
    assert_eq!(resolved.value_m, None);
    assert!(resolved.segments.is_empty());
    assert_eq!(resolved.missing_entity_ids, vec![id]);
    let mut reordered = vertices;
    reordered.rotate_left(1);
    apply(
        &mut doc,
        "reorder-ring",
        vec![DraftOperation::Edit {
            drawing_id: DrawingId::new(1),
            id,
            geometry: EntityGeometry::Polyline {
                vertices: reordered,
                closed: true,
            },
        }],
    );
    let resolved = resolve_linear_dimension(&snapshot(&doc), &dimension).unwrap();
    assert_eq!(resolved.status, DimensionStatus::Orphaned);
    assert_eq!(resolved.value_m, None);
    assert!(resolved.segments.is_empty());
    assert_eq!(resolved.missing_entity_ids, vec![id]);
}
