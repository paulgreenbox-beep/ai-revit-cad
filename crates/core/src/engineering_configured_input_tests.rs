//! Gate 2.2 shadow parity for configured-analysis input projection.
//! These tests inspect projection DTOs only; they never run a solver.
use crate::configured_analysis::legacy_configured_analysis_input;
use crate::engineering_adapter_bridge::configured_analysis_input_via_contracts;
use crate::*;
use structural_configurator::{FixtureKind, RoofHeightUpdate, SemanticId};

fn commit_fixture(
    document: &mut Document,
    building: structural_configurator::BuildingConfig,
    foundation_groups: Vec<FoundationAssignmentGroup>,
    command_id: &str,
) -> CommitReceipt {
    let command = Command::StructuralConfigurator(
        StructuralConfiguratorCommand::UpdateBuildingAndRegenerate {
            building,
            foundation_groups,
        },
    );
    let transaction = document
        .begin_transaction(command_id, document.revision())
        .with(command);
    document.commit(transaction).unwrap()
}

fn encoded_result(result: &Result<ConfiguredAnalysisInput, CoreError>) -> serde_json::Value {
    match result {
        Ok(value) => serde_json::json!({"status":"Ok", "value":value}),
        Err(error) => serde_json::json!({
            "status":"Err", "debug":format!("{error:?}"), "display":error.to_string()
        }),
    }
}

fn capture(
    case: &str,
    document: &Document,
    document_before: &str,
    source: &ConfiguredBuildingState,
    request: &ConfiguratorAnalysisRequest,
    legacy: &Result<ConfiguredAnalysisInput, CoreError>,
    adapter: &Result<ConfiguredAnalysisInput, CoreError>,
) {
    if let Some(root) = std::env::var_os("AI_REVIT_PHASE2_PARITY_OUTPUT_ROOT") {
        let root = std::path::PathBuf::from(root).canonicalize().unwrap();
        let legacy_value = encoded_result(legacy);
        let adapter_value = encoded_result(adapter);
        let record = serde_json::json!({
            "case":case,
            "pid":std::process::id(),
            "source_fingerprint":std::env::var("AI_REVIT_PHASE2_PARITY_SOURCE_FINGERPRINT").unwrap(),
            "request":request,
            "source":source,
            "document_native_json_before":document_before,
            "document_native_json_after":document.to_json_string().unwrap(),
            "legacy":legacy_value,
            "adapter":adapter_value,
            "exact_serialized_match":serde_json::to_vec(&legacy_value).unwrap()==serde_json::to_vec(&adapter_value).unwrap(),
            "scope":"Core configured-input projection parity only; no solver or engineering acceptance"
        });
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(root.join(format!("gate22-{case}.json")))
            .unwrap();
        std::io::Write::write_all(&mut file, &serde_json::to_vec_pretty(&record).unwrap()).unwrap();
    }
}

fn assert_projection_parity(
    case: &str,
    document: &Document,
    source: &ConfiguredBuildingState,
    request: &ConfiguratorAnalysisRequest,
) -> Option<ConfiguredAnalysisInput> {
    let document_before = document.to_json_string().unwrap();
    let source_before = serde_json::to_vec(source).unwrap();
    let legacy = legacy_configured_analysis_input(source, request);
    let adapter = configured_analysis_input_via_contracts(source, request);
    capture(
        case,
        document,
        &document_before,
        source,
        request,
        &legacy,
        &adapter,
    );
    assert_eq!(serde_json::to_vec(source).unwrap(), source_before);
    assert_eq!(document.to_json_string().unwrap(), document_before);
    match (legacy, adapter) {
        (Ok(old), Ok(new)) => {
            assert_eq!(old, new, "{case}: full configured-input DTO differs");
            assert_eq!(
                serde_json::to_vec(&old).unwrap(),
                serde_json::to_vec(&new).unwrap()
            );
            assert_eq!(old.scope, new.scope);
            assert_eq!(old.dense_ids, new.dense_ids);
            assert_eq!(
                old.input.definition.structural_model,
                new.input.definition.structural_model
            );
            assert_eq!(old.input.input_fingerprint, new.input.input_fingerprint);
            assert_eq!(old.input.source_revision, source.source_revision);
            assert_eq!(new.input.source_revision, source.source_revision);
            assert_eq!(
                old.input.source_revision.document_uuid,
                document.document_uuid
            );
            Some(old)
        }
        (Err(old), Err(new)) => {
            assert_eq!(
                format!("{old:?}"),
                format!("{new:?}"),
                "{case}: error variants differ"
            );
            assert_eq!(
                old.to_string(),
                new.to_string(),
                "{case}: error messages differ"
            );
            None
        }
        (old, new) => panic!("{case}: legacy/adapter result shape differs: {old:?} vs {new:?}"),
    }
}

#[test]
fn phase2_gate22_shadow_matches_connected_height_fixtures_and_full_dto_bytes() {
    for (kind, case) in [
        (FixtureKind::SteppedConnected, "stepped-connected"),
        (FixtureKind::EqualHeightConnected, "equal-height-connected"),
    ] {
        let (building, groups) = configured_fixture_input(kind).unwrap();
        let mut document = Document::new("Gate 2.2 connected projection parity").unwrap();
        let receipt = commit_fixture(&mut document, building, groups, case);
        assert_eq!(receipt.operation_ids, vec![OperationId(1)]);
        let source = document.structural_configurator().current().unwrap();
        let heights = (
            source.building.sections[0].roof.eave_abs_m,
            source.building.sections[1].roof.eave_abs_m,
        );
        if kind == FixtureKind::SteppedConnected {
            assert_ne!(heights.0, heights.1);
        } else {
            assert_eq!(heights.0, heights.1);
        }
        let request = ConfiguratorAnalysisRequest::WholeBuilding;
        let dto = assert_projection_parity(case, &document, source, &request).unwrap();
        assert_eq!(dto.scope.section_ids.len(), 2);
        assert_eq!(
            dto.input.source_revision.operation_id,
            receipt.operation_ids[0]
        );
    }
}

#[test]
fn phase2_gate22_shadow_matches_acknowledged_independent_sections() {
    let (building, groups) = configured_fixture_input(FixtureKind::IndependentJoint).unwrap();
    assert!(building.allow_disconnected_analysis);
    assert!(matches!(
        &building.interfaces[0].kind,
        structural_configurator::InterfaceKind::IndependentWithJoint { .. }
    ));
    let mut document = Document::new("Gate 2.2 acknowledged independent projection").unwrap();
    let receipt = commit_fixture(&mut document, building, groups, "independent-acknowledged");
    let source = document.structural_configurator().current().unwrap();
    let request = ConfiguratorAnalysisRequest::WholeBuilding;
    let dto =
        assert_projection_parity("independent-acknowledged", &document, source, &request).unwrap();
    assert_eq!(dto.scope.section_ids.len(), 2);
    assert_eq!(
        dto.input.source_revision.operation_id,
        receipt.operation_ids[0]
    );
}

#[test]
fn phase2_gate22_shadow_matches_geometry_only_and_unknown_seed_refusals() {
    let (building, groups) = configured_fixture_input(FixtureKind::GeometryOnly).unwrap();
    let mut document = Document::new("Gate 2.2 refusal parity").unwrap();
    commit_fixture(&mut document, building, groups, "geometry-only-refusal");
    let source = document.structural_configurator().current().unwrap();
    assert!(
        assert_projection_parity(
            "geometry-only-refusal",
            &document,
            source,
            &ConfiguratorAnalysisRequest::WholeBuilding,
        )
        .is_none()
    );
    let unknown = ConfiguratorAnalysisRequest::ConnectedComponent {
        seed_section_id: SemanticId::new("PHASE2-UNKNOWN-SECTION").unwrap(),
    };
    assert!(
        assert_projection_parity("unknown-seed-refusal", &document, source, &unknown).is_none()
    );
}

#[test]
fn phase2_gate22_shadow_matches_dense_capacity_refusal() {
    let (mut building, groups) =
        configured_fixture_input(FixtureKind::EqualHeightConnected).unwrap();
    for section in &mut building.sections {
        section.grid.column_stations =
            structural_configurator::GridSpacing::Uniform { pitch_m: 0.5 };
        section.grid.purlin_pitch_m = 100.0;
        section.grid.wall_girt_pitch_m = 100.0;
    }
    let seed = building.sections[0].id.clone();
    let mut document = Document::new("Gate 2.2 dense capacity refusal").unwrap();
    commit_fixture(&mut document, building, groups, "dense-capacity-refusal");
    let source = document.structural_configurator().current().unwrap();
    let request = ConfiguratorAnalysisRequest::ConnectedComponent {
        seed_section_id: seed,
    };
    assert!(
        assert_projection_parity("dense-capacity-refusal", &document, source, &request).is_none()
    );
}

#[test]
fn phase2_gate22_shadow_height_edit_rebinds_projection_to_committed_operation() {
    let (mut building, groups) = configured_fixture_input(FixtureKind::SteppedConnected).unwrap();
    let mut document = Document::new("Gate 2.2 operation binding parity").unwrap();
    let first = commit_fixture(
        &mut document,
        building.clone(),
        groups.clone(),
        "height-before",
    );
    let request = ConfiguratorAnalysisRequest::WholeBuilding;
    let before = assert_projection_parity(
        "height-before",
        &document,
        document.structural_configurator().current().unwrap(),
        &request,
    )
    .unwrap();
    assert_eq!(
        before.input.source_revision.operation_id,
        first.operation_ids[0]
    );
    let section_id = building.sections[0].id.clone();
    structural_configurator::set_section_eave(
        &mut building,
        section_id.as_str(),
        8.25,
        RoofHeightUpdate::PreserveRise,
    )
    .unwrap();
    let second = commit_fixture(&mut document, building, groups, "height-after");
    assert_eq!(second.operation_ids, vec![OperationId(2)]);
    let after = assert_projection_parity(
        "height-after",
        &document,
        document.structural_configurator().current().unwrap(),
        &request,
    )
    .unwrap();
    assert_ne!(
        before.input.definition.structural_model,
        after.input.definition.structural_model
    );
    assert_ne!(
        before.input.input_fingerprint,
        after.input.input_fingerprint
    );
    assert_eq!(
        after.input.source_revision.operation_id,
        second.operation_ids[0]
    );
    assert_eq!(
        after.input.source_revision.document_uuid,
        document.document_uuid
    );
}

#[test]
fn phase2_gate22_shadow_preserves_structural_validation_error_namespace() {
    let (mut building, groups) = configured_fixture_input(FixtureKind::SteppedConnected).unwrap();
    for section in &mut building.sections {
        section.base_restraints = [false; 6];
    }
    let mut document = Document::new("Gate 2.2 structural refusal namespace").unwrap();
    commit_fixture(
        &mut document,
        building,
        groups,
        "source-valid-free-supports",
    );
    let source = document.structural_configurator().current().unwrap();
    let request = ConfiguratorAnalysisRequest::WholeBuilding;
    assert!(matches!(
        configured_analysis_readiness(source, &request).unwrap(),
        ConfiguratorAnalysisReadiness::Ready { .. }
    ));
    let error = legacy_configured_analysis_input(source, &request)
        .unwrap_err()
        .to_string();
    assert!(error.contains("structural/foundation:"), "{error}");
    assert!(
        assert_projection_parity("structural-error-namespace", &document, source, &request)
            .is_none()
    );
}

#[test]
fn phase2_gate22_shadow_matches_selected_complete_components() {
    for (kind, case, expected_sections) in [
        (
            FixtureKind::SteppedConnected,
            "connected-component-complete",
            2,
        ),
        (
            FixtureKind::IndependentJoint,
            "independent-component-complete",
            1,
        ),
    ] {
        let (building, groups) = configured_fixture_input(kind).unwrap();
        let seed = building.sections[0].id.clone();
        let mut document = Document::new("Gate 2.2 complete component parity").unwrap();
        commit_fixture(&mut document, building, groups, case);
        let source = document.structural_configurator().current().unwrap();
        let request = ConfiguratorAnalysisRequest::ConnectedComponent {
            seed_section_id: seed,
        };
        let dto = assert_projection_parity(case, &document, source, &request).unwrap();
        assert_eq!(dto.scope.section_ids.len(), expected_sections);
        assert_eq!(
            dto.dense_ids,
            structural_configurator::dense_id_map(&source.generated).unwrap()
        );
        if expected_sections == 1 {
            assert!(dto.input.definition.structural_model.nodes.len() < dto.dense_ids.nodes.len());
        }
    }
}
