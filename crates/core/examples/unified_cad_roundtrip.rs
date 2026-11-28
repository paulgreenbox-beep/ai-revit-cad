//! Two-process parameter/history persistence proof. Explicit native modes
//! require real OCCT construction and independent volume checks. No GUI, site
//! or engineering acceptance is asserted by this synthetic fixture.
use ai_revit_core::*;
use solid_core::SolidGeometryBackend;
use std::error::Error;
use std::path::Path;

fn commit(
    document: &mut Document,
    key: &str,
    commands: Vec<Command>,
) -> Result<CommitReceipt, CoreError> {
    let transaction = commands.into_iter().fold(
        document.begin_transaction(key, document.revision()),
        |t, c| t.with(c),
    );
    document.commit(transaction)
}
fn create(
    path: &Path,
    native: bool,
    current_head: bool,
) -> Result<(Document, serde_json::Value), Box<dyn Error>> {
    let mut document = Document::new("SYNTHETIC unified CAD persistence fixture")?;
    document.set_history_policy(HistoryPolicy::compact(4))?;
    let drawing_id = commit(
        &mut document,
        "create-drawing",
        vec![Command::Draft(DraftCommand::CreateDrawing {
            name: "Extrusion sketch".into(),
            plane: DrawingPlane::default(),
        })],
    )?
    .created_drawings[0];
    let layer_id = *document
        .drawing(drawing_id)
        .unwrap()
        .layers
        .keys()
        .next()
        .unwrap();
    let geometry = DraftGeometry::Polyline {
        vertices: vec![(0., 0.), (4., 0.), (4., 3.), (0., 3.)]
            .into_iter()
            .map(|(x, y)| PolylineVertex {
                point: DraftPoint2::new(x, y),
                bulge: 0.,
            })
            .collect(),
        closed: true,
    };
    let entity_id = commit(
        &mut document,
        "create-profile",
        vec![Command::Draft(DraftCommand::CreateDraftEntity {
            drawing_id,
            layer_id,
            geometry,
            style: DraftStyle::default(),
        })],
    )?
    .created_draft_entities[0];
    let dimension_entity_id = commit(
        &mut document,
        "create-dimension-line",
        vec![Command::Draft(DraftCommand::CreateDraftEntity {
            drawing_id,
            layer_id,
            geometry: DraftGeometry::Line {
                start: DraftPoint2::new(0., -1.),
                end: DraftPoint2::new(4., -1.),
            },
            style: DraftStyle::default(),
        })],
    )?
    .created_draft_entities[0];
    let extrusion = document.next_solid_feature_id();
    commit(
        &mut document,
        "extrude-profile",
        vec![Command::Cad(CadCommand::CreateSolidFeature {
            name: "Sketch-linked extrusion".into(),
            definition: SolidFeatureDefinition::SketchExtrusion {
                drawing_id,
                entity_id,
                direction_m: [0., 0., 2.],
            },
        })],
    )?;
    let tool = document.next_solid_feature_id();
    commit(
        &mut document,
        "create-cutting-tool",
        vec![Command::Cad(CadCommand::CreateSolidFeature {
            name: "Analytic cutting cylinder".into(),
            definition: SolidFeatureDefinition::Primitive {
                recipe: solid_core::SolidRecipe::Cylinder {
                    base_m: [2., 1.5, -1.],
                    axis: [0., 0., 1.],
                    radius_m: 0.5,
                    height_m: 4.,
                },
            },
        })],
    )?;
    commit(
        &mut document,
        "cut-body",
        vec![Command::Cad(CadCommand::CreateSolidFeature {
            name: "Difference feature".into(),
            definition: SolidFeatureDefinition::Difference {
                base_id: extrusion,
                tool_id: tool,
            },
        })],
    )?;
    commit(
        &mut document,
        "dimension",
        vec![Command::Cad(CadCommand::CreateDimension {
            name: "Sketch endpoint distance".into(),
            drawing_id,
            dimension: drafting_core::LinearDimension {
                first: drafting_core::DimensionAnchor::Entity {
                    entity_id: dimension_entity_id,
                    location: drafting_core::DimensionLocation::Start,
                },
                second: drafting_core::DimensionAnchor::Entity {
                    entity_id: dimension_entity_id,
                    location: drafting_core::DimensionLocation::End,
                },
                offset_m: -0.4,
                precision: 3,
            },
        })],
    )?;
    let mut state = geo_core::synthetic_survey_state()?;
    state.head_revision = None;
    commit(
        &mut document,
        "geo-context",
        vec![
            Command::GeoFoundation(GeoFoundationCommand::ReplaceGeoState { state }),
            Command::GeoFoundation(GeoFoundationCommand::EditGeo {
                command: geo_core::GeoCommand::SaveSnapshot {
                    id: geo_core::GeoSnapshotId::new("CAD-ROUNDTRIP-GEO003")?,
                    selection: geo_core::GeoSnapshotSelection {
                        model_id: geo_core::GroundModelId::new(
                            geo_core::SYNTHETIC_SURVEY_MODEL_ID,
                        )?,
                        scenario_id: Some(geo_core::GroundScenarioId::new(
                            geo_core::SYNTHETIC_SURVEY_SCENARIO_ID,
                        )?),
                    },
                },
            }),
        ],
    )?;
    if !current_head {
        // The history fixture retains undo and redo across Save/Open. The
        // current-head fixture saves all GEO records already selected instead.
        document.undo()?.ok_or("missing GEO undo")?;
    }
    let before_save_native = if native {
        native_observations(&document)?
    } else {
        serde_json::json!({"status":"NOT_RUN"})
    };
    document.save(path)?;
    Ok((document, before_save_native))
}
fn native_observations(document: &Document) -> Result<serde_json::Value, Box<dyn Error>> {
    let backend = solid_core::OcctBackend;
    if !backend.capabilities().exact_brep {
        return Err("native verification requires solid_core/occt; no fallback is accepted".into());
    }
    if document.solid_features().len() != 3 {
        return Err("native verification requires the three known fixture features".into());
    }
    // Independent fixture arithmetic, not a value returned by the backend.
    const LITERAL_PI: f64 = 3.14159265358979323846264338327950288;
    let mut observations = Vec::new();
    for (id, feature) in document.solid_features() {
        let shape = document.rebuild_solid(*id, &backend)?;
        let observation = backend.observe(&shape)?;
        let expected_volume = match &feature.definition {
            SolidFeatureDefinition::SketchExtrusion { .. } => 24.,
            SolidFeatureDefinition::Primitive { .. } => LITERAL_PI,
            SolidFeatureDefinition::Difference { .. } => 24. - LITERAL_PI / 2.,
        };
        if !observation.valid
            || observation.is_empty
            || observation.solid_count != 1
            || (observation.volume_m3 - expected_volume).abs() > 1e-7
        {
            return Err(format!("native feature {} failed independent expected volume {expected_volume}: {observation:?}", id.get()).into());
        }
        let mesh = backend.tessellate(&shape, solid_core::TessellationOptions::default())?;
        if mesh.vertices_m.is_empty() || mesh.triangles.is_empty() {
            return Err("native display tessellation is empty".into());
        }
        observations.push(serde_json::json!({"feature_id":id,"observation":observation,"expected_volume_m3":expected_volume,
            "display_vertices":mesh.vertices_m.len(),"display_triangles":mesh.triangles.len(),"mesh_role":"approximate-display-only"}));
    }
    Ok(
        serde_json::json!({"status":"PASS","capabilities":backend.capabilities(),"oracle_pi_literal":LITERAL_PI,
            "oracle_description":"4*3*2; pi*0.5^2*4; 4*3*2-pi*0.5^2*2","features":observations}),
    )
}
fn report(mut document: Document, mode: &str) -> Result<serde_json::Value, Box<dyn Error>> {
    let id = *document
        .linear_dimensions()
        .keys()
        .next()
        .ok_or("missing dimension")?;
    let before = document.revision();
    let current_head = mode.contains("-current");
    let geo_models_at_open = document.geo_state().records.models.len();
    let objects_at_open = serde_json::json!({
        "drawings":document.drawings().len(),"solid_features":document.solid_features().len(),
        "dimensions":document.linear_dimensions().len(),"geo_models":geo_models_at_open,
        "boreholes":document.geo_state().records.boreholes.len(),
        "iges":document.geo_state().records.iges.len(),
        "sections":document.geo_state().records.sections.len(),
        "geo_snapshots":document.geo_state().snapshots.len()
    });
    if current_head
        && (
            document.geo_state().records.boreholes.len(),
            document.geo_state().records.iges.len(),
            document.geo_state().records.sections.len(),
            document.geo_state().snapshots.len(),
        ) != (4, 3, 2, 1)
    {
        return Err("current-head project did not contain all GEO objects before any Redo".into());
    }
    let selected_geo_empty = document.geo_state().records.models.is_empty();
    if !current_head {
        document.redo()?.ok_or("missing persisted redo entry")?;
    }
    let geo_models = document.geo_state().records.models.len();
    let snapshot = document
        .geo_state()
        .snapshots
        .values()
        .next()
        .ok_or("missing persisted GEO survey snapshot")?
        .clone();
    if selected_geo_empty != !current_head
        || geo_models != 1
        || document.drawings().len() != 1
        || document.linear_dimensions().len() != 1
        || document.solid_features().len() != 3
        || snapshot.source_revision.document_uuid != document.document_uuid.to_string()
    {
        return Err("unified document fixture identity or record counts changed".into());
    }
    let scenario_id = snapshot
        .selection
        .scenario_id
        .as_ref()
        .ok_or("missing observed groundwater scenario")?;
    let resolved =
        geo_core::resolve_geo_scenario(&snapshot, &snapshot.records.scenarios[scenario_id])?;
    let view = geo_core::build_geo_model_view(&resolved)?;
    if (view.boreholes.len(), view.iges.len(), view.sections.len()) != (4, 3, 2)
        || view.water.observations.len() != 4
        || resolved.require_explicit_dry().is_ok()
    {
        return Err("persisted GEO fixture lost survey inputs or incorrectly became dry".into());
    }
    let material = geo_core::query_material_at(&resolved, [5., 5., 98.])?;
    let section = geo_core::query_saved_section(&resolved, &view.sections[0].id, 2.)?;
    if material.candidates.len() != 1
        || !material.candidates[0].ige.id.as_str().ends_with("LOAM")
        || material.parameter_issues.is_empty()
        || section
            .section
            .as_ref()
            .is_none_or(|s| s.samples.len() <= 2)
    {
        return Err(
            "persisted GEO material/section query lost its explicit inputs or limitations".into(),
        );
    }
    let layout: foundation_core::FoundationLayout = serde_json::from_value(serde_json::json!({
        "id":"SYNTHETIC-CAD-FOOTPRINT","elements":[{"kind":"RAFT","id":"1","center_m":[5.,5.,98.],"length_x_m":2.,"width_y_m":2.,"thickness_m":0.3}]
    }))?;
    let foundation = foundation_core::geo_context::resolve_geo_context(&resolved, &layout)?;
    if foundation.samples.is_empty()
        || foundation.samples.iter().any(|s| {
            s.result.status != geo_core::QueryStatus::Known
                || s.result.column.as_ref().is_none_or(|c| c.layers.len() != 3)
        })
        || !matches!(
            &foundation.water_scenario,
            geo_core::WaterScenario::Observations { .. }
        )
        || foundation.readiness.gate_foundation_b.groundwater
            != foundation_core::geo_context::FoundationMethodStatus::NotImplemented
        || foundation.binding.geo_snapshot_id != snapshot.id
        || foundation.binding.content_fingerprint != snapshot.content_fingerprint
    {
        return Err(
            "foundation query did not preserve its bound GEO snapshot or method limitations".into(),
        );
    }
    let survey = serde_json::json!({"snapshot_id":snapshot.id,"content_fingerprint":snapshot.content_fingerprint,
        "boreholes":view.boreholes.len(),"ige_count":view.iges.len(),"section_count":view.sections.len(),
        "water_observations":view.water.observations,"water_surface_status":view.water.surface_status,
        "material_query":material,"section_samples":section.section.as_ref().map(|s|s.samples.len())});
    let replay = document.replay_revision(2)?;
    if !replay.solid_features().is_empty() {
        return Err("revision2 must precede all solid features".into());
    }
    let recipes = document
        .solid_features()
        .keys()
        .map(|id| Ok(serde_json::json!({"feature_id":id,"recipe":document.solid_recipe(*id)?})))
        .collect::<Result<Vec<_>, CoreError>>()?;
    let dimension = document.resolved_linear_dimension(id)?;
    if dimension.status != drafting_core::DimensionStatus::Valid || dimension.value_m != Some(4.) {
        return Err("persisted associative dimension lost its current source measurement".into());
    }
    let native_kernel = if mode.ends_with("-native") {
        native_observations(&document)?
    } else {
        serde_json::json!({"status":"NOT_RUN"})
    };
    let current = geo_core::snapshot_currentness(document.geo_state(), &snapshot)?;
    let mut soil = document
        .geo_state()
        .records
        .soils
        .values()
        .next()
        .ok_or("missing survey soil")?
        .clone();
    soil.name
        .push_str(" - explicit source edit for staleness proof");
    commit(
        &mut document,
        "edit-selected-soil",
        vec![Command::GeoFoundation(GeoFoundationCommand::EditGeo {
            command: geo_core::GeoCommand::UpsertSoil { record: soil },
        })],
    )?;
    let stale = geo_core::snapshot_currentness(document.geo_state(), &snapshot)?;
    document.undo()?.ok_or("missing source edit undo")?;
    let after_undo = geo_core::snapshot_currentness(document.geo_state(), &snapshot)?;
    document.redo()?.ok_or("missing source edit redo")?;
    let after_redo = geo_core::snapshot_currentness(document.geo_state(), &snapshot)?;
    let stale_open = Document::from_json_str(&document.to_json_string()?)?;
    let after_stale_open = geo_core::snapshot_currentness(
        stale_open.geo_state(),
        &stale_open.geo_state().snapshots[&snapshot.id],
    )?;
    if current != geo_core::SnapshotCurrentness::Current
        || stale != geo_core::SnapshotCurrentness::Stale
        || after_undo != geo_core::SnapshotCurrentness::Current
        || after_redo != geo_core::SnapshotCurrentness::Stale
        || after_stale_open != geo_core::SnapshotCurrentness::Stale
        || geo_core::build_geo_model_view(&resolved)? != view
        || foundation_core::geo_context::resolve_geo_context(&resolved, &layout)? != foundation
    {
        return Err(
            "GEO snapshot staleness/history or immutable Foundation projection changed".into(),
        );
    }
    document.undo()?.ok_or("missing source edit reset")?;
    document.undo()?.ok_or("missing shared undo")?;
    if !document.geo_state().records.models.is_empty() {
        return Err("shared undo did not restore GEO state".into());
    }
    let native = document.to_json_string()?;
    let reopened = Document::from_json_str(&native)?;
    if reopened.linear_dimension(id) != document.linear_dimension(id) {
        return Err("dimension changed through roundtrip".into());
    }
    Ok(serde_json::json!({
        "mode":mode,"process_id":std::process::id(),"worker_stack_bytes":8*1024*1024,
        "evidence":"document-history-persistence","native_kernel":native_kernel,"native_gui":"NOT_RUN",
        "document_uuid":document.document_uuid,"saved_revision":before,"revision_after_redo_undo":document.revision(),
        "selected_geo_empty":selected_geo_empty,"geo_model_count_at_open_before_any_redo":geo_models_at_open,
        "objects_at_open_before_any_redo":objects_at_open,
        "geo_was_current_before_any_redo":current_head && geo_models_at_open == 1,
        "query_geo_model_count":geo_models,"drawing_count":document.drawings().len(),
        "geo_survey":survey,
        "foundation_geo_context":foundation,"snapshot_currentness":{"initial":current,"edited":stale,
            "after_undo":after_undo,"after_redo":after_redo,"after_stale_open":after_stale_open},
        "solid_features":recipes,"dimension_id":id,"dimension_value_m":dimension.value_m,"dimension_label":dimension.label,
        "historical_revision2_solid_count":replay.solid_features().len(),"persistence_verified":true
    }))
}
fn run() -> Result<(), Box<dyn Error>> {
    let args = std::env::args().collect::<Vec<_>>();
    if args.len() != 3 {
        return Err(
            "usage: unified_cad_roundtrip write|read|write-native|read-native|write-current|read-current|write-current-native|read-current-native <new-project-path>"
                .into(),
        );
    }
    let path = Path::new(&args[2]);
    let (document, before_save_native) = match args[1].as_str() {
        "write" | "write-native" | "write-current" | "write-current-native" => {
            if path.exists() {
                return Err("write fixture requires a new path".into());
            }
            create(
                path,
                args[1].ends_with("-native"),
                args[1].contains("-current"),
            )?
        }
        "read" | "read-native" | "read-current" | "read-current-native" => (
            Document::open(path)?,
            serde_json::json!({"status":"NOT_APPLICABLE_READER"}),
        ),
        _ => return Err("unsupported roundtrip mode".into()),
    };
    let mut result = report(document, &args[1])?;
    result["native_before_save"] = before_save_native;
    println!("{}", serde_json::to_string_pretty(&result)?);
    Ok(())
}

fn main() -> Result<(), Box<dyn Error>> {
    // The synthetic history fixture holds several full Document snapshots.
    // Match Desktop's existing 8 MiB stack with an owned bounded worker.
    std::thread::Builder::new()
        .name("unified-cad-roundtrip".into())
        .stack_size(8 * 1024 * 1024)
        .spawn(|| run().map_err(|error| error.to_string()))?
        .join()
        .map_err(|_| "roundtrip worker panicked")?
        .map_err(Into::into)
}
