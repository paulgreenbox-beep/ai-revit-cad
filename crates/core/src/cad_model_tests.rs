use crate::*;
use drafting_core::{DimensionAnchor, DimensionLocation, DimensionStatus, LinearDimension};

fn commit(document: &mut Document, key: &str, commands: Vec<Command>) -> CommitReceipt {
    let transaction = commands.into_iter().fold(
        document.begin_transaction(key, document.revision()),
        |t, c| t.with(c),
    );
    document.commit(transaction).unwrap()
}
fn fixture() -> (Document, DrawingId, DraftEntityId, LinearDimensionId) {
    let mut document = Document::new("Synthetic unified CAD fixture").unwrap();
    document
        .set_history_policy(HistoryPolicy::compact(4))
        .unwrap();
    let drawing = commit(
        &mut document,
        "drawing",
        vec![Command::Draft(DraftCommand::CreateDrawing {
            name: "Source drawing".into(),
            plane: DrawingPlane::default(),
        })],
    )
    .created_drawings[0];
    let layer = *document
        .drawing(drawing)
        .unwrap()
        .layers
        .keys()
        .next()
        .unwrap();
    let entity = commit(
        &mut document,
        "source-line",
        vec![Command::Draft(DraftCommand::CreateDraftEntity {
            drawing_id: drawing,
            layer_id: layer,
            geometry: DraftGeometry::Line {
                start: DraftPoint2::new(0., 0.),
                end: DraftPoint2::new(4., 0.),
            },
            style: DraftStyle::default(),
        })],
    )
    .created_draft_entities[0];
    let dimension = LinearDimension {
        first: DimensionAnchor::Entity {
            entity_id: entity,
            location: DimensionLocation::Start,
        },
        second: DimensionAnchor::Entity {
            entity_id: entity,
            location: DimensionLocation::End,
        },
        offset_m: 0.5,
        precision: 2,
    };
    let receipt = commit(
        &mut document,
        "dimension",
        vec![Command::Cad(CadCommand::CreateDimension {
            name: "Length".into(),
            drawing_id: drawing,
            dimension,
        })],
    );
    (
        document,
        drawing,
        entity,
        receipt.delta.cad_model.created_dimensions[0],
    )
}

#[test]
fn cad_dimension_follows_source_and_shared_history_across_native_roundtrip() {
    let (mut document, drawing_id, entity_id, id) = fixture();
    let initial_revision = document.revision();
    assert_eq!(
        document.resolved_linear_dimension(id).unwrap().value_m,
        Some(4.)
    );
    let receipt = commit(
        &mut document,
        "stretch-source",
        vec![Command::Draft(DraftCommand::UpdateDraftEntity {
            drawing_id,
            entity_id,
            geometry: DraftGeometry::Line {
                start: DraftPoint2::new(0., 0.),
                end: DraftPoint2::new(7., 0.),
            },
        })],
    );
    assert!(
        receipt
            .affected_objects
            .contains(&ProjectObjectRef::LinearDimension { dimension_id: id })
    );
    assert_eq!(
        document.resolved_linear_dimension(id).unwrap().value_m,
        Some(7.)
    );
    let encoded = document.to_json_string().unwrap();
    let mut reopened = Document::from_json_str(&encoded).unwrap();
    assert_eq!(reopened.document_uuid, document.document_uuid);
    assert_eq!(reopened.linear_dimension(id), document.linear_dimension(id));
    assert_eq!(
        reopened.resolved_linear_dimension(id).unwrap().value_m,
        Some(7.)
    );
    reopened.undo().unwrap().unwrap();
    assert_eq!(
        reopened.resolved_linear_dimension(id).unwrap().value_m,
        Some(4.)
    );
    reopened.redo().unwrap().unwrap();
    assert_eq!(
        reopened.resolved_linear_dimension(id).unwrap().value_m,
        Some(7.)
    );
    let prior = reopened.replay_revision(initial_revision).unwrap();
    assert_eq!(
        prior.resolved_linear_dimension(id).unwrap().value_m,
        Some(4.)
    );
    assert!(
        reopened
            .history_diff(initial_revision, document.revision())
            .unwrap()
            .cad_model
            .affected_objects
            .contains(&ProjectObjectRef::LinearDimension { dimension_id: id })
    );
    Document::from_json_str(&reopened.to_json_string().unwrap()).unwrap();
}

#[test]
fn cad_dimension_orphan_retains_reference_and_never_retains_old_measurement() {
    let (mut document, drawing_id, entity_id, id) = fixture();
    commit(
        &mut document,
        "delete-source",
        vec![Command::Draft(DraftCommand::DeleteDraftEntity {
            drawing_id,
            entity_ids: vec![entity_id],
        })],
    );
    let orphan = document.resolved_linear_dimension(id).unwrap();
    assert_eq!(orphan.status, DimensionStatus::Orphaned);
    assert_eq!(orphan.value_m, None);
    assert!(orphan.segments.is_empty());
    assert_eq!(orphan.missing_entity_ids, vec![entity_id]);
    let mut reopened = Document::from_json_str(&document.to_json_string().unwrap()).unwrap();
    assert_eq!(
        reopened.resolved_linear_dimension(id).unwrap().value_m,
        None
    );
    reopened.undo().unwrap().unwrap();
    assert_eq!(
        reopened.resolved_linear_dimension(id).unwrap().value_m,
        Some(4.)
    );
    reopened.redo().unwrap().unwrap();
    assert_eq!(
        reopened.resolved_linear_dimension(id).unwrap().value_m,
        None
    );
    Document::from_json_str(&reopened.to_json_string().unwrap()).unwrap();
}

#[test]
fn cad_dimension_failed_atomic_batch_restores_drawing_records_history_and_allocators() {
    let (mut document, drawing_id, entity_id, _) = fixture();
    let before = document.to_json_string().unwrap();
    let expected = document.next_linear_dimension_id();
    let dimension = LinearDimension {
        first: DimensionAnchor::Entity {
            entity_id: DraftEntityId::new(u64::MAX),
            location: DimensionLocation::Start,
        },
        second: DimensionAnchor::Fixed {
            point: DraftPoint2::new(5., 0.),
        },
        offset_m: 0.5,
        precision: 2,
    };
    let transaction = document
        .begin_transaction("must-rollback", document.revision())
        .with(Command::Draft(DraftCommand::DeleteDraftEntity {
            drawing_id,
            entity_ids: vec![entity_id],
        }))
        .with(Command::Cad(CadCommand::CreateDimension {
            name: "Bad reference".into(),
            drawing_id,
            dimension,
        }));
    assert!(document.commit(transaction).is_err());
    assert_eq!(document.next_linear_dimension_id(), expected);
    assert_eq!(document.to_json_string().unwrap(), before);
}

#[test]
fn cad_persisted_dimension_rejects_positional_vertex_anchors_before_index_rebinding() {
    let (mut document, drawing_id, entity_id, id) = fixture();
    // Inserting a polyline point can change what position 1 means. Core does
    // not pretend that index is a stable topology ID in a persisted dimension.
    let geometry = DraftGeometry::Polyline {
        vertices: [(0., 0.), (1., 0.), (4., 0.), (4., 3.)]
            .into_iter()
            .map(|(x, y)| PolylineVertex {
                point: DraftPoint2::new(x, y),
                bulge: 0.,
            })
            .collect(),
        closed: false,
    };
    commit(
        &mut document,
        "insert-positional-vertex",
        vec![Command::Draft(DraftCommand::UpdateDraftEntity {
            drawing_id,
            entity_id,
            geometry,
        })],
    );
    let dimension = LinearDimension {
        first: DimensionAnchor::Entity {
            entity_id,
            location: DimensionLocation::Start,
        },
        second: DimensionAnchor::Entity {
            entity_id,
            location: DimensionLocation::Vertex { index: 1 },
        },
        offset_m: 0.5,
        precision: 2,
    };
    for (key, command) in [
        (
            "new-vertex-dimension",
            CadCommand::CreateDimension {
                name: "Unsupported vertex".into(),
                drawing_id,
                dimension: dimension.clone(),
            },
        ),
        (
            "update-to-vertex",
            CadCommand::UpdateDimension { id, dimension },
        ),
    ] {
        let before = document.to_json_string().unwrap();
        let transaction = document
            .begin_transaction(key, document.revision())
            .with(Command::Cad(command));
        let error = document.commit(transaction).unwrap_err().to_string();
        assert!(
            error.contains("unsupported_positional_vertex_anchor"),
            "{error}"
        );
        assert_eq!(document.to_json_string().unwrap(), before);
    }
    let mut wire: serde_json::Value =
        serde_json::from_str(&document.to_json_string().unwrap()).unwrap();
    wire["document"]["cad_model"]["dimensions"][id.get().to_string()]["dimension"]["second"]["location"] =
        serde_json::json!({"location":"vertex","index":1});
    let error = Document::from_json_str(&wire.to_string())
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("unsupported_positional_vertex_anchor"),
        "{error}"
    );
}

#[test]
fn cad_closed_ring_endpoints_never_rebind_dimensions_on_cyclic_vertex_reorder() {
    let (mut document, drawing_id, entity_id, id) = fixture();
    let dimension = LinearDimension {
        first: DimensionAnchor::Entity {
            entity_id,
            location: DimensionLocation::Start,
        },
        second: DimensionAnchor::Fixed {
            point: DraftPoint2::new(10., 0.),
        },
        offset_m: 0.5,
        precision: 2,
    };
    commit(
        &mut document,
        "dimension-to-fixed",
        vec![Command::Cad(CadCommand::UpdateDimension {
            id,
            dimension: dimension.clone(),
        })],
    );
    assert_eq!(
        document.resolved_linear_dimension(id).unwrap().value_m,
        Some(10.)
    );
    for (key, points) in [
        (
            "close-polyline",
            vec![(0., 0.), (4., 0.), (4., 3.), (0., 3.)],
        ),
        (
            "cyclic-reorder-same-ring",
            vec![(4., 0.), (4., 3.), (0., 3.), (0., 0.)],
        ),
    ] {
        let geometry = DraftGeometry::Polyline {
            vertices: points
                .into_iter()
                .map(|(x, y)| PolylineVertex {
                    point: DraftPoint2::new(x, y),
                    bulge: 0.,
                })
                .collect(),
            closed: true,
        };
        commit(
            &mut document,
            key,
            vec![Command::Draft(DraftCommand::UpdateDraftEntity {
                drawing_id,
                entity_id,
                geometry,
            })],
        );
        let resolved = document.resolved_linear_dimension(id).unwrap();
        assert_eq!(resolved.status, DimensionStatus::Orphaned);
        assert_eq!(
            resolved.value_m, None,
            "same closed region must not silently relabel 10m as 6m"
        );
        assert!(resolved.segments.is_empty());
    }
    for (key, command) in [
        (
            "new-closed-ring-link",
            CadCommand::CreateDimension {
                name: "Unsupported corner".into(),
                drawing_id,
                dimension: dimension.clone(),
            },
        ),
        (
            "update-closed-ring-link",
            CadCommand::UpdateDimension { id, dimension },
        ),
    ] {
        let before = document.to_json_string().unwrap();
        let tx = document
            .begin_transaction(key, document.revision())
            .with(Command::Cad(command));
        let error = document.commit(tx).unwrap_err().to_string();
        assert!(
            error.contains("unsupported_closed_polyline_endpoint_anchor"),
            "{error}"
        );
        assert_eq!(document.to_json_string().unwrap(), before);
    }
    let mut reopened = Document::from_json_str(&document.to_json_string().unwrap()).unwrap();
    assert_eq!(
        reopened.resolved_linear_dimension(id).unwrap().value_m,
        None
    );
    reopened.undo().unwrap().unwrap();
    assert_eq!(
        reopened.resolved_linear_dimension(id).unwrap().value_m,
        None
    );
    reopened.undo().unwrap().unwrap();
    assert_eq!(
        reopened.resolved_linear_dimension(id).unwrap().value_m,
        Some(10.)
    );
}

#[test]
fn cad_native10_retained_feature_gate_rejects_downgrade_forged_effects_and_summary() {
    let (mut document, _, _, _) = fixture();
    document.undo().unwrap().unwrap();
    assert!(document.linear_dimensions().is_empty());
    let native = document.to_json_string().unwrap();
    let original: serde_json::Value = serde_json::from_str(&native).unwrap();
    assert_eq!(original["format_version"], 10);
    assert_eq!(
        original["required_features"]
            .as_array()
            .unwrap()
            .last()
            .unwrap(),
        CAD_MODEL_FEATURE
    );
    for alteration in 0..4 {
        let mut forged = original.clone();
        match alteration {
            0 => {
                forged["required_features"].as_array_mut().unwrap().pop();
            }
            1 => {
                forged["format_version"] = 9.into();
                forged["document"]["format_version"] = 9.into();
                forged["required_features"].as_array_mut().unwrap().pop();
            }
            2 => {
                let stored = &mut forged["document"]["command_receipts"]["dimension"];
                stored["recorded_commands"][0]["cad"]["dimension"]["offset_m"] = 8.0.into();
                stored["payload_json"] = serde_json::to_string(&stored["recorded_commands"])
                    .unwrap()
                    .into();
            }
            _ => {
                forged["document"]["revision_states"]["3"]["delta"]["summary"]["cad_model"]["created_dimensions"] =
                    serde_json::json!([]);
            }
        }
        assert!(
            Document::from_json_str(&forged.to_string()).is_err(),
            "forgery {alteration}"
        );
    }
    Document::from_json_str(&native).unwrap();
    let old: serde_json::Value = serde_json::from_str(
        &Document::new("Legacy blank")
            .unwrap()
            .to_json_string()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(old["format_version"], 2);
    assert!(old["document"].get("cad_model").is_none());
}

#[test]
fn cad_annotations_and_geo_share_one_document_uuid_revision_and_history() {
    let (mut document, _, _, id) = fixture();
    let mut state = geo_core::synthetic_survey_state().unwrap();
    state.head_revision = None;
    let receipt = commit(
        &mut document,
        "synthetic-geo",
        vec![Command::GeoFoundation(
            GeoFoundationCommand::ReplaceGeoState { state },
        )],
    );
    assert_eq!(receipt.revision_before + 1, receipt.revision_after);
    let reopened = Document::from_json_str(&document.to_json_string().unwrap()).unwrap();
    assert_eq!(reopened.geo_state(), document.geo_state());
    assert_eq!(reopened.linear_dimension(id), document.linear_dimension(id));
    assert!(!reopened.geo_state().records.models.is_empty());
    document.undo().unwrap().unwrap();
    assert_eq!(document.geo_state(), &geo_core::GeoState::empty());
    assert!(document.linear_dimension(id).is_some());
    document.undo().unwrap().unwrap();
    assert!(document.linear_dimensions().is_empty());
    document.redo().unwrap().unwrap();
    document.redo().unwrap().unwrap();
    assert_eq!(document.geo_state(), reopened.geo_state());
    Document::from_json_str(&document.to_json_string().unwrap()).unwrap();
}

fn add_box(document: &mut Document, key: &str, size_m: [f64; 3]) -> SolidFeatureId {
    commit(
        document,
        key,
        vec![Command::Cad(CadCommand::CreateSolidFeature {
            name: key.into(),
            definition: SolidFeatureDefinition::Primitive {
                recipe: solid_core::SolidRecipe::Box {
                    origin_m: [0.; 3],
                    size_m,
                },
            },
        })],
    )
    .delta
    .cad_model
    .created_features[0]
}

#[test]
fn cad_solid_parameter_edits_preserve_ids_and_regenerate_difference_references() {
    let mut document = Document::new("Synthetic feature graph").unwrap();
    let base_id = add_box(&mut document, "base", [4., 3., 2.]);
    let tool_id = add_box(&mut document, "tool", [1., 1., 4.]);
    let difference_id = commit(
        &mut document,
        "difference",
        vec![Command::Cad(CadCommand::CreateSolidFeature {
            name: "Difference".into(),
            definition: SolidFeatureDefinition::Difference { base_id, tool_id },
        })],
    )
    .delta
    .cad_model
    .created_features[0];
    let before_revision = document.revision();
    let before = document.solid_recipe(difference_id).unwrap();
    let receipt = commit(
        &mut document,
        "change-base-height",
        vec![Command::Cad(CadCommand::UpdateSolidFeature {
            id: base_id,
            definition: SolidFeatureDefinition::Primitive {
                recipe: solid_core::SolidRecipe::Box {
                    origin_m: [0.; 3],
                    size_m: [4., 3., 5.],
                },
            },
        })],
    );
    assert_eq!(receipt.delta.cad_model.updated_features, vec![base_id]);
    assert!(
        receipt
            .affected_objects
            .contains(&ProjectObjectRef::SolidFeature {
                feature_id: difference_id
            })
    );
    let after = document.solid_recipe(difference_id).unwrap();
    assert_ne!(after, before);
    assert_eq!(document.solid_feature(base_id).unwrap().id, base_id);
    assert!(
        matches!(&after, solid_core::SolidRecipe::Difference { base, tool }
        if matches!(base.as_ref(), solid_core::SolidRecipe::Box { size_m, .. } if size_m == &[4.,3.,5.])
        && matches!(tool.as_ref(), solid_core::SolidRecipe::Box { size_m, .. } if size_m == &[1.,1.,4.]))
    );
    let mut reopened = Document::from_json_str(&document.to_json_string().unwrap()).unwrap();
    assert_eq!(reopened.solid_recipe(difference_id).unwrap(), after);
    reopened.undo().unwrap().unwrap();
    assert_eq!(reopened.solid_recipe(difference_id).unwrap(), before);
    reopened.redo().unwrap().unwrap();
    assert_eq!(reopened.solid_recipe(difference_id).unwrap(), after);
    assert_eq!(
        reopened
            .replay_revision(before_revision)
            .unwrap()
            .solid_recipe(difference_id)
            .unwrap(),
        before
    );
    Document::from_json_str(&reopened.to_json_string().unwrap()).unwrap();
}

#[test]
fn cad_sketch_extrusion_uses_current_polyline_and_explicit_authoritative_plane() {
    let (mut document, drawing_id, entity_id, dimension_id) = fixture();
    let rectangle = |width| DraftGeometry::Polyline {
        vertices: [(0., 0.), (width, 0.), (width, 3.), (0., 3.)]
            .into_iter()
            .map(|(x, y)| PolylineVertex {
                point: DraftPoint2::new(x, y),
                bulge: 0.,
            })
            .collect(),
        closed: true,
    };
    commit(
        &mut document,
        "closed-profile",
        vec![Command::Draft(DraftCommand::UpdateDraftEntity {
            drawing_id,
            entity_id,
            geometry: rectangle(4.),
        })],
    );
    let feature_id = commit(
        &mut document,
        "linked-extrude",
        vec![Command::Cad(CadCommand::CreateSolidFeature {
            name: "Linked extrude".into(),
            definition: SolidFeatureDefinition::SketchExtrusion {
                drawing_id,
                entity_id,
                direction_m: [0., 0., 2.],
            },
        })],
    )
    .delta
    .cad_model
    .created_features[0];
    let before = document.solid_recipe(feature_id).unwrap();
    let receipt = commit(
        &mut document,
        "change-sketch-width",
        vec![Command::Draft(DraftCommand::UpdateDraftEntity {
            drawing_id,
            entity_id,
            geometry: rectangle(8.),
        })],
    );
    assert!(
        receipt
            .affected_objects
            .contains(&ProjectObjectRef::SolidFeature { feature_id })
    );
    assert!(
        receipt
            .affected_objects
            .contains(&ProjectObjectRef::LinearDimension { dimension_id })
    );
    let after = document.solid_recipe(feature_id).unwrap();
    assert!(
        matches!(&after, solid_core::SolidRecipe::Extrusion { profile, direction_m }
        if profile.outer == vec![[0.,0.],[8.,0.],[8.,3.],[0.,3.]] && direction_m == &[0.,0.,2.]
        && profile.origin_m == [0.,0.,0.] && profile.x_axis == [1.,0.,0.] && profile.y_axis == [0.,1.,0.])
    );
    let native = document.to_json_string().unwrap();
    let wire: serde_json::Value = serde_json::from_str(&native).unwrap();
    let stored = &wire["document"]["cad_model"]["features"][feature_id.get().to_string()];
    assert!(
        stored["definition"].get("profile").is_none(),
        "feature must not persist a copied sketch ring"
    );
    assert!(stored.get("mesh").is_none());
    assert!(stored.get("brep").is_none());
    let mut reopened = Document::from_json_str(&native).unwrap();
    assert_eq!(reopened.solid_recipe(feature_id).unwrap(), after);
    reopened.undo().unwrap().unwrap();
    assert_eq!(reopened.solid_recipe(feature_id).unwrap(), before);
    reopened.redo().unwrap().unwrap();
    commit(
        &mut reopened,
        "remove-extrusion-source",
        vec![Command::Draft(DraftCommand::DeleteDraftEntity {
            drawing_id,
            entity_ids: vec![entity_id],
        })],
    );
    assert!(
        reopened.solid_recipe(feature_id).is_err(),
        "no stale shape after deleting source"
    );
    assert_eq!(
        reopened
            .resolved_linear_dimension(dimension_id)
            .unwrap()
            .value_m,
        None
    );
    Document::from_json_str(&reopened.to_json_string().unwrap()).unwrap();
}

#[test]
fn cad_solid_cycle_invalid_parameter_and_dangling_dependency_fail_atomically() {
    let mut document = Document::new("Synthetic dependency rejection").unwrap();
    let base_id = add_box(&mut document, "base", [4., 3., 2.]);
    let tool_id = add_box(&mut document, "tool", [1., 1., 4.]);
    let cut_id = commit(
        &mut document,
        "cut",
        vec![Command::Cad(CadCommand::CreateSolidFeature {
            name: "Cut".into(),
            definition: SolidFeatureDefinition::Difference { base_id, tool_id },
        })],
    )
    .delta
    .cad_model
    .created_features[0];
    for (key, command) in [
        (
            "cycle",
            CadCommand::UpdateSolidFeature {
                id: base_id,
                definition: SolidFeatureDefinition::Difference {
                    base_id: cut_id,
                    tool_id,
                },
            },
        ),
        (
            "invalid-size",
            CadCommand::UpdateSolidFeature {
                id: base_id,
                definition: SolidFeatureDefinition::Primitive {
                    recipe: solid_core::SolidRecipe::Box {
                        origin_m: [0.; 3],
                        size_m: [0., 3., 2.],
                    },
                },
            },
        ),
        (
            "delete-dependency",
            CadCommand::DeleteSolidFeature { id: tool_id },
        ),
    ] {
        let before = document.to_json_string().unwrap();
        let allocator = document.next_solid_feature_id();
        let transaction = document
            .begin_transaction(key, document.revision())
            .with(Command::Cad(command));
        assert!(document.commit(transaction).is_err(), "{key}");
        assert_eq!(document.next_solid_feature_id(), allocator);
        assert_eq!(
            document.to_json_string().unwrap(),
            before,
            "{key} left partial state"
        );
    }
}

#[test]
fn cad_geo_survey_snapshot_view_queries_and_foundation_binding_survive_history_and_open() {
    let (mut document, _, _, dimension_id) = fixture();
    let mut state = geo_core::synthetic_survey_state().unwrap();
    state.head_revision = None;
    let snapshot_id = geo_core::GeoSnapshotId::new("CAD-GEO003-PERSISTED").unwrap();
    let selection = geo_core::GeoSnapshotSelection {
        model_id: geo_core::GroundModelId::new(geo_core::SYNTHETIC_SURVEY_MODEL_ID).unwrap(),
        scenario_id: Some(
            geo_core::GroundScenarioId::new(geo_core::SYNTHETIC_SURVEY_SCENARIO_ID).unwrap(),
        ),
    };
    commit(
        &mut document,
        "survey-and-snapshot",
        vec![
            Command::GeoFoundation(GeoFoundationCommand::ReplaceGeoState { state }),
            Command::GeoFoundation(GeoFoundationCommand::EditGeo {
                command: geo_core::GeoCommand::SaveSnapshot {
                    id: snapshot_id.clone(),
                    selection: selection.clone(),
                },
            }),
        ],
    );
    let snapshot = document.geo_state().snapshots[&snapshot_id].clone();
    assert_eq!(
        snapshot.source_revision.document_uuid,
        document.document_uuid.to_string()
    );
    let scenario = &snapshot.records.scenarios[selection.scenario_id.as_ref().unwrap()];
    let resolved = geo_core::resolve_geo_scenario(&snapshot, scenario).unwrap();
    let view = geo_core::build_geo_model_view(&resolved).unwrap();
    assert_eq!(
        (view.boreholes.len(), view.iges.len(), view.sections.len()),
        (4, 3, 2)
    );
    assert_eq!(view.water.observations.len(), 4);
    assert_eq!(
        view.water.surface_status,
        geo_core::QueryStatus::Unsupported
    );
    assert!(
        resolved.require_explicit_dry().is_err(),
        "dated water observations must not become dry"
    );
    let column = document
        .query_geo(&selection, &geo_core::GeoQuery::ColumnAt { xy_m: [5., 5.] })
        .unwrap();
    assert_eq!(column.status, geo_core::QueryStatus::Known);
    assert_eq!(column.column.as_ref().unwrap().terrain_abs_m, 101.5);
    assert_eq!(column.column.as_ref().unwrap().layers.len(), 3);
    let material = geo_core::query_material_at(&resolved, [5., 5., 98.]).unwrap();
    assert_eq!(material.candidates.len(), 1);
    assert!(material.candidates[0].ige.id.as_str().ends_with("LOAM"));
    assert!(
        !material.parameter_issues.is_empty(),
        "missing soil parameters must remain explicit"
    );
    let section_id = view.sections[0].id.clone();
    let section = geo_core::query_saved_section(&resolved, &section_id, 2.).unwrap();
    assert!(section.section.as_ref().unwrap().samples.len() > 2);
    let layout: foundation_core::FoundationLayout = serde_json::from_value(serde_json::json!({
        "id":"SYNTHETIC-CAD-FOOTPRINT","elements":[{"kind":"RAFT","id":"1","center_m":[5.,5.,98.],"length_x_m":2.,"width_y_m":2.,"thickness_m":0.3}]
    })).unwrap();
    let foundation_context =
        foundation_core::geo_context::resolve_geo_context(&resolved, &layout).unwrap();
    assert!(!foundation_context.samples.is_empty());
    assert!(foundation_context.samples.iter().all(|s| {
        s.result.status == geo_core::QueryStatus::Known
            && s.result
                .column
                .as_ref()
                .is_some_and(|c| c.layers.len() == 3)
    }));
    assert!(matches!(
        foundation_context.water_scenario,
        geo_core::WaterScenario::Observations { .. }
    ));
    assert_eq!(
        foundation_context.readiness.gate_foundation_b.groundwater,
        foundation_core::geo_context::FoundationMethodStatus::NotImplemented
    );
    let mut reopened = Document::from_json_str(&document.to_json_string().unwrap()).unwrap();
    assert_eq!(
        reopened.linear_dimension(dimension_id),
        document.linear_dimension(dimension_id)
    );
    let saved = &reopened.geo_state().snapshots[&snapshot_id];
    let reopened_resolved = geo_core::resolve_geo_scenario(
        saved,
        &saved.records.scenarios[selection.scenario_id.as_ref().unwrap()],
    )
    .unwrap();
    assert_eq!(
        geo_core::build_geo_model_view(&reopened_resolved).unwrap(),
        view
    );
    assert_eq!(
        geo_core::query_material_at(&reopened_resolved, [5., 5., 98.]).unwrap(),
        material
    );
    assert_eq!(
        geo_core::query_saved_section(&reopened_resolved, &section_id, 2.).unwrap(),
        section
    );
    assert_eq!(
        foundation_core::geo_context::resolve_geo_context(&reopened_resolved, &layout).unwrap(),
        foundation_context
    );
    let mut soil = reopened
        .geo_state()
        .records
        .soils
        .values()
        .next()
        .unwrap()
        .clone();
    soil.name.push_str(" - explicit edited source");
    commit(
        &mut reopened,
        "edit-selected-soil",
        vec![Command::GeoFoundation(GeoFoundationCommand::EditGeo {
            command: geo_core::GeoCommand::UpsertSoil { record: soil },
        })],
    );
    assert_eq!(
        geo_core::snapshot_currentness(reopened.geo_state(), &snapshot).unwrap(),
        geo_core::SnapshotCurrentness::Stale
    );
    assert_eq!(
        geo_core::build_geo_model_view(&reopened_resolved).unwrap(),
        view,
        "captured immutable view never silently changes"
    );
    reopened.undo().unwrap().unwrap();
    assert_eq!(
        geo_core::snapshot_currentness(reopened.geo_state(), &snapshot).unwrap(),
        geo_core::SnapshotCurrentness::Current
    );
    reopened.redo().unwrap().unwrap();
    assert_eq!(
        geo_core::snapshot_currentness(reopened.geo_state(), &snapshot).unwrap(),
        geo_core::SnapshotCurrentness::Stale
    );
    let stale_open = Document::from_json_str(&reopened.to_json_string().unwrap()).unwrap();
    assert_eq!(
        geo_core::snapshot_currentness(
            stale_open.geo_state(),
            &stale_open.geo_state().snapshots[&snapshot_id]
        )
        .unwrap(),
        geo_core::SnapshotCurrentness::Stale
    );
}
