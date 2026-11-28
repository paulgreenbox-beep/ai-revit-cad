use crate::survey::GeoMaterialLocation;
use crate::*;

fn resolve(state: &GeoState) -> ResolvedGeoSnapshot {
    let snapshot = make_geo_snapshot(
        state,
        GeoSnapshotId::new("GEO003-TEST-SNAPSHOT").unwrap(),
        &GeoSnapshotSelection {
            model_id: GroundModelId::new(SYNTHETIC_SURVEY_MODEL_ID).unwrap(),
            scenario_id: Some(GroundScenarioId::new(SYNTHETIC_SURVEY_SCENARIO_ID).unwrap()),
        },
        state.head_revision.clone().unwrap(),
    )
    .unwrap();
    resolve_geo_scenario(
        &snapshot,
        &snapshot.records.scenarios[&GroundScenarioId::new(SYNTHETIC_SURVEY_SCENARIO_ID).unwrap()],
    )
    .unwrap()
}
fn model_mut(state: &mut GeoState) -> &mut GroundModel {
    state
        .records
        .models
        .get_mut(&GroundModelId::new(SYNTHETIC_SURVEY_MODEL_ID).unwrap())
        .unwrap()
}
fn near(actual: f64, expected: f64) {
    assert!(
        (actual - expected).abs() < 1e-9,
        "{actual} != independent expected {expected}"
    );
}

#[test]
fn geo003_source_fixture_preserves_pinch_logs_missing_flags_and_water_dates() {
    let state = synthetic_survey_state().unwrap();
    assert_eq!(
        (
            state.records.boreholes.len(),
            state.records.iges.len(),
            state.records.sections.len()
        ),
        (4, 3, 2)
    );
    for (suffix, collar, intervals) in [
        ("A", [0.0, 0.0, 100.0], 3),
        ("B", [20.0, 0.0, 102.0], 2),
        ("C", [20.0, 10.0, 104.0], 2),
        ("D", [0.0, 10.0, 102.0], 3),
    ] {
        let well =
            &state.records.boreholes[&BoreholeId::new(format!("BH-GEO003-{suffix}")).unwrap()];
        assert_eq!(well.collar_m, collar);
        assert_eq!(well.intervals.len(), intervals);
        assert!(
            well.intervals
                .iter()
                .all(|i| i.bottom_depth_m > i.top_depth_m)
        );
    }
    let resolved = resolve(&state);
    assert!(resolved.require_explicit_dry().is_err());
    let view = resolved.model_view().unwrap();
    assert_eq!(view.water.observations.len(), 4);
    assert_eq!(view.water.surface_status, QueryStatus::Unsupported);
    let a: Vec<_> = view
        .water
        .observations
        .iter()
        .filter(|o| o.xy_m == [0.0, 0.0])
        .collect();
    assert_eq!(a.len(), 2);
    assert_ne!(a[0].observed_at, a[1].observed_at);
    assert!(
        view.water
            .observations
            .iter()
            .any(|o| matches!(o.elevation_abs_m, Parameter::Missing { .. }))
    );
    assert_eq!(view.parameter_issues.len(), 4); // Three missing nu and missing sand E.
    assert!(
        view.sources
            .iter()
            .all(|s| s.origin == SourceOrigin::Synthetic)
    );
}

#[test]
fn geo003_columns_match_independent_hand_calculated_values_and_explicit_pinch() {
    let resolved = resolve(&synthetic_survey_state().unwrap());
    // Independent arithmetic is frozen in numerical-golden/geo/INDEPENDENT_EXPECTED.md.
    for (xy, expected) in [
        ([5.0, 5.0], [101.5, 99.25, 97.0, 91.5]),
        ([15.0, 5.0], [102.5, 99.75, 99.0, 93.5]),
        ([20.0, 5.0], [103.0, 100.0, 100.0, 94.5]),
    ] {
        let answer = resolved.column_at(xy).unwrap();
        assert_eq!(answer.status, QueryStatus::Known);
        let column = answer.column.unwrap();
        near(column.terrain_abs_m, expected[0]);
        for (layer, bottom) in column.layers.iter().zip(&expected[1..]) {
            near(layer.bottom_abs_m, *bottom);
        }
        assert_eq!(column.layers[1].pinched, xy[0] == 20.0);
    }
    for xy in [[-0.1, 5.0], [20.1, 5.0], [10.0, 10.1]] {
        let result = resolved.column_at(xy).unwrap();
        assert_eq!(result.status, QueryStatus::OutsideCoverage);
        assert!(result.column.is_none());
    }
}

#[test]
fn geo003_volume_integrals_match_independent_triangle_integrals() {
    let answer = resolve(&synthetic_survey_state().unwrap())
        .query(&GeoQuery::LayerVolumes)
        .unwrap();
    assert_eq!(answer.status, QueryStatus::Known);
    let expected = [
        ("IGE-GEO003-FILL", 500.0),
        ("IGE-GEO003-LOAM", 300.0),
        ("IGE-GEO003-SAND", 1100.0),
    ];
    assert_eq!(answer.volumes.len(), 3);
    for (id, volume) in expected {
        near(
            answer
                .volumes
                .iter()
                .find(|v| v.ige_id.as_str() == id)
                .unwrap()
                .volume_m3,
            volume,
        );
    }
}

#[test]
fn geo003_two_saved_sections_match_independent_stations_and_provenance() {
    let resolved = resolve(&synthetic_survey_state().unwrap());
    for (name, rows) in [
        (
            "SECTION-GEO003-SOUTH",
            [
                [100.0, 98.0, 95.0, 90.0],
                [101.0, 98.5, 97.0, 92.0],
                [102.0, 99.0, 99.0, 94.0],
            ],
        ),
        (
            "SECTION-GEO003-NORTH",
            [
                [102.0, 100.0, 97.0, 91.0],
                [103.0, 100.5, 99.0, 93.0],
                [104.0, 101.0, 101.0, 95.0],
            ],
        ),
    ] {
        let answer = resolved
            .saved_section(&GeoSectionId::new(name).unwrap(), 10.0)
            .unwrap();
        assert_eq!(answer.status, QueryStatus::Known);
        assert!(
            answer
                .source_ids
                .contains(&SourceId::new("SRC-GEO003-INTERPRETATION").unwrap())
        );
        let section = answer.section.unwrap();
        assert_eq!(section.samples.len(), 3);
        for (index, sample) in section.samples.iter().enumerate() {
            near(sample.station_m, index as f64 * 10.0);
            let col = sample.result.column.as_ref().unwrap();
            near(col.terrain_abs_m, rows[index][0]);
            for (layer, expected) in col.layers.iter().zip(&rows[index][1..]) {
                near(layer.bottom_abs_m, *expected);
            }
        }
        assert_eq!(section.borehole_projections.len(), 4);
    }
    assert!(matches!(
        resolved.saved_section(&GeoSectionId::new("unselected").unwrap(), 1.0),
        Err(GeoError::MissingReference { .. })
    ));
    assert!(
        resolved
            .saved_section(&GeoSectionId::new("SECTION-GEO003-SOUTH").unwrap(), 1e-8)
            .is_err()
    );
}

#[test]
fn geo003_mesh_facets_are_exact_source_cells_and_queries_are_immutable() {
    let state = synthetic_survey_state().unwrap();
    let resolved = resolve(&state);
    let before = serde_json::to_vec(&resolved).unwrap();
    let view = resolved.model_view().unwrap();
    assert_eq!(view.status, QueryStatus::Known);
    assert_eq!(view.terrain_facets.len(), 2);
    assert!(view.omitted_cells.is_empty());
    assert_eq!(view.contact_meshes.len(), 3);
    let model = &resolved.snapshot.records.models[&view.model_id];
    for facet in &view.terrain_facets {
        let cell = model
            .triangles
            .iter()
            .find(|t| t.id == facet.triangle_id)
            .unwrap();
        for (index, id) in cell.vertices.iter().enumerate() {
            assert_eq!(
                facet.vertices_m[index],
                resolved.snapshot.records.boreholes[id].collar_m
            );
        }
        assert!(!facet.source_ids.is_empty());
    }
    for mesh in &view.contact_meshes {
        assert_eq!(mesh.facets.len(), 2);
        let contact = model
            .contacts
            .iter()
            .find(|c| c.id == mesh.horizon_id)
            .unwrap();
        for facet in &mesh.facets {
            let cell = model
                .triangles
                .iter()
                .find(|t| t.id == facet.triangle_id)
                .unwrap();
            for (index, id) in cell.vertices.iter().enumerate() {
                near(
                    facet.vertices_m[index][2],
                    *contact.elevations_abs_m[id].known().unwrap(),
                );
            }
        }
    }
    assert_eq!(
        view.provenance.content_fingerprint,
        resolved.snapshot.content_fingerprint
    );
    assert_eq!(view.provenance.source_ids.len(), 4);
    resolved.material_at([5.0, 5.0, 95.0]).unwrap();
    assert_eq!(before, serde_json::to_vec(&resolved).unwrap());
    let json = serde_json::to_string(&view).unwrap();
    assert_eq!(view, serde_json::from_str::<GeoModelView>(&json).unwrap());
}

#[test]
fn geo003_xyz_classification_preserves_boundaries_pinch_and_missing_material_data() {
    let resolved = resolve(&synthetic_survey_state().unwrap());
    for (z, suffix) in [(100.0, "FILL"), (98.0, "LOAM"), (95.0, "SAND")] {
        let answer = resolved.material_at([5.0, 5.0, z]).unwrap();
        assert_eq!(answer.status, QueryStatus::Known);
        assert_eq!(answer.location, GeoMaterialLocation::WithinLayer);
        assert_eq!(answer.candidates.len(), 1);
        assert!(answer.candidates[0].ige.id.as_str().ends_with(suffix));
        assert!(
            answer
                .parameter_issues
                .iter()
                .any(|i| i.parameter == "poisson_ratio")
        );
        if suffix == "SAND" {
            assert!(
                answer
                    .parameter_issues
                    .iter()
                    .any(|i| i.parameter == "elastic_modulus_kpa")
            );
        }
    }
    let top = resolved.material_at([5.0, 5.0, 101.5]).unwrap();
    assert_eq!(top.status, QueryStatus::Known);
    assert_eq!(top.location, GeoMaterialLocation::OnTerrain);
    let base = resolved.material_at([5.0, 5.0, 91.5]).unwrap();
    assert_eq!(base.status, QueryStatus::Known);
    assert_eq!(base.location, GeoMaterialLocation::OnModelBase);
    assert_eq!(base.candidates.len(), 1);
    assert!(base.candidates[0].ige.id.as_str().ends_with("SAND"));
    assert_eq!(
        resolved
            .material_at([5.0, 5.0, 91.5 - 1e-6])
            .unwrap()
            .status,
        QueryStatus::OutsideCoverage
    );
    for (xyz, count) in [([5.0, 5.0, 99.25], 2), ([20.0, 5.0, 100.0], 3)] {
        let answer = resolved.material_at(xyz).unwrap();
        assert_eq!(answer.status, QueryStatus::Unknown);
        assert_eq!(answer.location, GeoMaterialLocation::ContactBoundary);
        assert_eq!(answer.candidates.len(), count);
        if count == 3 {
            assert!(answer.candidates[1].layer.pinched);
        }
    }
    for (z, location) in [
        (102.0, GeoMaterialLocation::AboveTerrain),
        (91.0, GeoMaterialLocation::BelowModel),
    ] {
        let answer = resolved.material_at([5.0, 5.0, z]).unwrap();
        assert_eq!(answer.status, QueryStatus::OutsideCoverage);
        assert_eq!(answer.location, location);
        assert!(answer.candidates.is_empty());
    }
    assert_eq!(
        resolved.material_at([21.0, 5.0, 100.0]).unwrap().status,
        QueryStatus::OutsideCoverage
    );
    for xyz in [
        [0.0, 0.0, f64::NAN],
        [0.0, f64::INFINITY, 0.0],
        [0.0, 0.0, MAX_ABS_COORDINATE_M + 1.0],
    ] {
        assert!(resolved.material_at(xyz).is_err());
    }
}

#[test]
fn geo003_mesh_withholds_cells_crossing_small_unsampled_unknown_zone() {
    let mut state = synthetic_survey_state().unwrap();
    model_mut(&mut state).unknown_zones.push(UnknownZone {
        polygon_xy_m: vec![[14.0, 1.0], [15.0, 1.0], [15.0, 2.0], [14.0, 2.0]],
        reason: "synthetic interior gap".into(),
        source_ids: vec![SourceId::new("SRC-GEO003-INTERPRETATION").unwrap()],
    });
    let resolved = resolve(&state);
    let view = resolved.model_view().unwrap();
    assert_eq!(view.status, QueryStatus::Unknown);
    assert_eq!(view.omitted_cells.len(), 1);
    assert_eq!(view.omitted_cells[0].triangle_id.as_str(), "GEO003-ABC");
    assert!(view.omitted_cells[0].reasons[0].contains("UNKNOWN_ZONE"));
    assert_eq!(view.terrain_facets.len(), 1);
    assert_eq!(view.terrain_facets[0].triangle_id.as_str(), "GEO003-ACD");
    assert!(view.contact_meshes.iter().all(|m| m.facets.len() == 1));
    assert_eq!(
        resolved.material_at([14.5, 1.5, 95.0]).unwrap().status,
        QueryStatus::Unknown
    );
    assert_eq!(
        resolved.query(&GeoQuery::LayerVolumes).unwrap().status,
        QueryStatus::Unknown
    );
}

#[test]
fn geo003_missing_and_conflicting_contact_evidence_never_become_mesh_zero() {
    let base = synthetic_survey_state().unwrap();
    for conflicting in [false, true] {
        let mut state = base.clone();
        let id = BoreholeId::new("BH-GEO003-B").unwrap();
        let contact = &mut model_mut(&mut state).contacts[0];
        let original = contact.elevations_abs_m[&id].clone();
        let parameter = if conflicting {
            let Parameter::Known {
                value,
                source_ids,
                metadata,
            } = original
            else {
                panic!()
            };
            Parameter::Conflicting {
                candidates: vec![
                    ParameterCandidate {
                        value,
                        source_ids: source_ids.clone(),
                        metadata: metadata.clone(),
                    },
                    ParameterCandidate {
                        value: value - 0.5,
                        source_ids,
                        metadata,
                    },
                ],
            }
        } else {
            Parameter::Missing {
                reason: "WITHHELD_SYNTHETIC_VERTEX".into(),
            }
        };
        contact.elevations_abs_m.insert(id, parameter);
        let view = resolve(&state).model_view().unwrap();
        assert_eq!(
            view.status,
            if conflicting {
                QueryStatus::Conflicting
            } else {
                QueryStatus::Unknown
            }
        );
        assert_eq!(view.terrain_facets.len(), 1);
        assert_eq!(view.omitted_cells.len(), 1);
        assert!(
            view.omitted_cells[0]
                .reasons
                .iter()
                .any(|r| r.contains(if conflicting { "conflicts" } else { "WITHHELD" }))
        );
    }
}

#[test]
fn geo003_views_hold_on_unknown_reference_frames_and_reject_forged_bindings() {
    let mut state = synthetic_survey_state().unwrap();
    model_mut(&mut state).frame.vertical_datum = None;
    // Preserve collar/contact datum evidence; missing model datum is a draft state.
    let resolved = resolve(&state);
    let view = resolved.model_view().unwrap();
    assert_eq!(view.status, QueryStatus::Unknown);
    assert!(view.terrain_facets.is_empty());
    assert_eq!(view.omitted_cells.len(), 2);
    assert_eq!(view.boreholes.len(), 4);
    assert_eq!(
        resolved.material_at([5.0, 5.0, 95.0]).unwrap().status,
        QueryStatus::Unknown
    );
    let mut forged = resolve(&synthetic_survey_state().unwrap());
    forged
        .snapshot
        .records
        .boreholes
        .values_mut()
        .next()
        .unwrap()
        .collar_m[2] += 0.1;
    assert!(forged.model_view().is_err());
    assert!(forged.material_at([5.0, 5.0, 95.0]).is_err());
    assert!(
        forged
            .saved_section(&GeoSectionId::new("SECTION-GEO003-SOUTH").unwrap(), 10.0)
            .is_err()
    );
}

#[test]
fn geo003_roundtrip_preserves_source_records_and_derived_views() {
    let state = synthetic_survey_state().unwrap();
    let reopened: GeoState = serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
    assert_eq!(state, reopened);
    validate_geo_state(&reopened).unwrap();
    let before = resolve(&state);
    let after = resolve(&reopened);
    assert_eq!(
        before.snapshot.content_fingerprint,
        after.snapshot.content_fingerprint
    );
    assert_eq!(before.model_view().unwrap(), after.model_view().unwrap());
    assert_eq!(
        before.material_at([5.0, 5.0, 95.0]).unwrap(),
        after.material_at([5.0, 5.0, 95.0]).unwrap()
    );
}

#[test]
fn geo003_material_provenance_includes_separate_parameter_sources_and_conflicts() {
    let mut state = synthetic_survey_state().unwrap();
    let source_id = SourceId::new("SRC-SEPARATE-PARAMETER").unwrap();
    let mut source = state.records.sources.values().next().unwrap().clone();
    source.id = source_id.clone();
    source.title = "Separate synthetic parameter source".into();
    state.records.sources.insert(source_id.clone(), source);
    let soil = state
        .records
        .soils
        .get_mut(&GeoSoilId::new("SOIL-GEO003-SAND").unwrap())
        .unwrap();
    soil.parameters.elastic_modulus_kpa = Parameter::Conflicting {
        candidates: vec![
            ParameterCandidate {
                value: 22000.0,
                source_ids: vec![source_id.clone()],
                metadata: ParameterMetadata {
                    unit: ParameterUnit::Kpa,
                    value_class: ValueClass::Synthetic,
                    ..ParameterMetadata::default()
                },
            },
            ParameterCandidate {
                value: 30000.0,
                source_ids: vec![source_id.clone()],
                metadata: ParameterMetadata {
                    unit: ParameterUnit::Kpa,
                    value_class: ValueClass::Synthetic,
                    ..ParameterMetadata::default()
                },
            },
        ],
    };
    let answer = resolve(&state).material_at([5.0, 5.0, 95.0]).unwrap();
    assert_eq!(answer.status, QueryStatus::Known); // Geological identity, not numerical readiness.
    assert!(answer.provenance.source_ids.contains(&source_id));
    assert!(
        answer
            .parameter_issues
            .iter()
            .any(|issue| issue.parameter == "elastic_modulus_kpa"
                && issue.status == QueryStatus::Conflicting)
    );
    assert!(matches!(
        answer.candidates[0].soil.parameters.elastic_modulus_kpa,
        Parameter::Conflicting { .. }
    ));
}

#[test]
fn geo003_explicit_dry_and_unknown_water_never_claim_a_derived_surface() {
    let mut state = synthetic_survey_state().unwrap();
    let id = GroundScenarioId::new(SYNTHETIC_SURVEY_SCENARIO_ID).unwrap();
    for water in [
        WaterScenario::Unknown,
        WaterScenario::ExplicitDry {
            source_ids: vec![SourceId::new("SRC-GEO003-WATER").unwrap()],
        },
    ] {
        state.records.scenarios.get_mut(&id).unwrap().water = water.clone();
        let resolved = resolve(&state);
        let view = resolved.model_view().unwrap();
        assert_eq!(view.water.scenario, water);
        assert!(view.water.observations.is_empty());
        assert_ne!(view.water.surface_status, QueryStatus::Known);
        assert_eq!(
            resolved.require_explicit_dry().is_ok(),
            matches!(water, WaterScenario::ExplicitDry { .. })
        );
    }
    let view = resolve(&synthetic_survey_state().unwrap())
        .model_view()
        .unwrap();
    let loam = view
        .contact_meshes
        .iter()
        .find(|mesh| mesh.ige_id.as_str().ends_with("LOAM"))
        .unwrap();
    assert_eq!(loam.facets[0].pinched_vertices, [false, true, true]);
    assert_eq!(loam.facets[1].pinched_vertices, [false, true, false]);
    assert!(
        view.terrain_facets
            .iter()
            .all(|facet| facet.pinched_vertices == [false; 3])
    );
}

/// Optional explicit evidence output owned by the task; no output without env.
#[test]
fn geo003_capture_synthetic_evidence_when_requested() {
    let Some(directory) = std::env::var_os("GEO003_ARTIFACT_DIR") else {
        return;
    };
    let path = std::path::PathBuf::from(directory);
    std::fs::create_dir_all(&path).unwrap();
    let state = synthetic_survey_state().unwrap();
    let resolved = resolve(&state);
    let outputs = [
        ("source-state.json", serde_json::to_value(&state).unwrap()),
        (
            "resolved-snapshot.json",
            serde_json::to_value(&resolved).unwrap(),
        ),
        (
            "model-view.json",
            serde_json::to_value(resolved.model_view().unwrap()).unwrap(),
        ),
        (
            "section-south.json",
            serde_json::to_value(
                resolved
                    .saved_section(&GeoSectionId::new("SECTION-GEO003-SOUTH").unwrap(), 10.0)
                    .unwrap(),
            )
            .unwrap(),
        ),
        (
            "section-north.json",
            serde_json::to_value(
                resolved
                    .saved_section(&GeoSectionId::new("SECTION-GEO003-NORTH").unwrap(), 10.0)
                    .unwrap(),
            )
            .unwrap(),
        ),
        (
            "volumes.json",
            serde_json::to_value(resolved.query(&GeoQuery::LayerVolumes).unwrap()).unwrap(),
        ),
        (
            "columns.json",
            serde_json::to_value(
                query_columns(&resolved, &[[5.0, 5.0], [15.0, 5.0], [20.0, 5.0]]).unwrap(),
            )
            .unwrap(),
        ),
        (
            "material-point.json",
            serde_json::to_value(resolved.material_at([5.0, 5.0, 95.0]).unwrap()).unwrap(),
        ),
    ];
    for (name, value) in outputs {
        std::fs::write(path.join(name), serde_json::to_vec_pretty(&value).unwrap()).unwrap();
    }
}
