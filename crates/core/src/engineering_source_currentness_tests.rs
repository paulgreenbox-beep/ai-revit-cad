//! Gate 2.5: Document-owned GEO/configurator source and history boundaries.
//! Root registers this module. Only synthetic fixtures are used. The cached
//! fixture performs explicit analyses once; preview/history/codec assertions
//! below do not call analysis entrypoints or alter production DTOs.
use crate::*;
use std::sync::OnceLock;

struct Seed {
    native: String,
    configured_id: u64,
    geo_id: u64,
}

fn producer() -> EngineeringSourceIdentity {
    EngineeringSourceIdentity {
        source_manifest_sha256: "e".repeat(64),
        executable_sha256: None,
        solver_version: "phase2-gate25-explicit-synthetic-setup".into(),
        source_label: "Gate 2.5 synthetic fixture; no site or engineering approval".into(),
    }
}

fn numerical_input() -> foundation_core::RigidMatInput {
    let mut input = foundation_core::RigidMatInput::default();
    input.mesh = foundation_core::MeshSpec { nx: 4, ny: 4 };
    input
}

fn fixture_commands() -> Vec<Command> {
    let mut commands = geo_foundation_demo_commands().unwrap();
    for command in &mut commands {
        if let Command::StructuralConfigurator(
            StructuralConfiguratorCommand::UpdateBuildingAndRegenerate {
                foundation_groups, ..
            },
        ) = command
        {
            for group in foundation_groups {
                group.input.mesh = foundation_core::MeshSpec { nx: 4, ny: 4 };
            }
        }
    }
    commands
}

fn commit_commands(document: &mut Document, id: &str, commands: Vec<Command>) -> CommitReceipt {
    let mut transaction = document.begin_transaction(id, document.revision());
    for command in commands {
        transaction.push(command);
    }
    document.commit(transaction).unwrap()
}

fn seed() -> &'static Seed {
    static SEED: OnceLock<Seed> = OnceLock::new();
    SEED.get_or_init(|| {
        let mut document = Document::new("Gate 2.5 synthetic source lifecycle").unwrap();
        document.set_history_policy(HistoryPolicy::compact(2)).unwrap();
        commit_commands(&mut document, "gate25-source", fixture_commands());
        // Explicit setup only. No preview, history or codec operation below
        // invokes these numerical entrypoints.
        let configured = analyze_configured_building(
            document.structural_configurator().current().unwrap(),
            ConfiguratorAnalysisRequest::WholeBuilding,
            producer(),
        )
        .unwrap();
        let configured_id = commit_commands(
            &mut document,
            "gate25-configured-archive",
            vec![Command::StructuralConfigurator(
                StructuralConfiguratorCommand::SaveAnalysisSnapshot { snapshot: configured },
            )],
        )
        .delta
        .structural_configurator
        .created_snapshots[0];
        let input = document
            .prepare_geo_foundation_analysis_from_configured("1", configured_id, numerical_input())
            .unwrap();
        let snapshot = analyze_geo_foundation(input, producer()).unwrap();
        let geo_id = commit_commands(
            &mut document,
            "gate25-geo-archive",
            vec![Command::GeoFoundation(GeoFoundationCommand::SaveAnalysisSnapshot {
                snapshot,
            })],
        )
        .delta
        .geo_foundation
        .created_snapshots[0];
        Seed {
            native: document.to_json_string().unwrap(),
            configured_id: configured_id.get(),
            geo_id: geo_id.get(),
        }
    })
}

fn fixture() -> (Document, EngineeringSnapshotId, EngineeringSnapshotId) {
    let seed = seed();
    (
        Document::from_json_str(&seed.native).unwrap(),
        EngineeringSnapshotId::new(seed.configured_id),
        EngineeringSnapshotId::new(seed.geo_id),
    )
}

#[derive(Debug, PartialEq)]
struct Authority {
    native: String,
    revision: u64,
    next_operation: u64,
    next_element: u64,
    operations: usize,
    receipts: usize,
    undo: usize,
    redo: usize,
    retained_revisions: usize,
    format_version: u16,
    generation: Option<serde_json::Value>,
}

fn authority(document: &Document) -> Authority {
    Authority {
        native: document.to_json_string().unwrap(),
        revision: document.revision(),
        next_operation: document.next_operation_id,
        next_element: document.next_element_id,
        operations: document.operations.len(),
        receipts: document.command_receipts.len(),
        undo: document.undo_stack.len(),
        redo: document.redo_stack.len(),
        retained_revisions: document.revision_states.len(),
        format_version: document.format_version,
        generation: document
            .configurator_generation_diagnostics()
            .map(|value| serde_json::to_value(value).unwrap()),
    }
}

fn assert_invalid(error: CoreError, expected: &str) {
    match error {
        CoreError::InvalidDocument(message) => {
            assert!(message.contains(expected), "expected {expected:?}, got {message:?}");
        }
        other => panic!("expected InvalidDocument containing {expected:?}, got {other:?}"),
    }
}

fn assert_preview_refused(
    document: &Document,
    foundation: &str,
    configured_id: EngineeringSnapshotId,
    expected: &str,
) {
    let before = authority(document);
    assert_invalid(
        document
            .prepare_geo_foundation_analysis_from_configured(
                foundation,
                configured_id,
                numerical_input(),
            )
            .unwrap_err(),
        expected,
    );
    assert_eq!(authority(document), before);
}

fn assert_save_refused(
    document: &mut Document,
    snapshot: GeoFoundationAnalysisSnapshot,
    command_id: &str,
    expected: &str,
) {
    let transaction = document
        .begin_transaction(command_id, document.revision())
        .with(Command::GeoFoundation(GeoFoundationCommand::SaveAnalysisSnapshot {
            snapshot,
        }));
    let mut before = authority(document);
    assert_invalid(document.commit(transaction).unwrap_err(), expected);
    // Legacy rollback restores all persisted authority but deliberately clears
    // derived generation observations (transactions::rollback_journal).
    before.generation = None;
    assert!(document.configurator_generation_diagnostics().is_none());
    assert_eq!(authority(document), before);
}

#[test]
fn phase2_gate25_configured_preview_is_repeatable_and_preserves_document_history() {
    let (document, configured_id, geo_id) = fixture();
    let before = authority(&document);
    assert!(document.configurator_generation_diagnostics().is_none());
    let first = document
        .prepare_geo_foundation_analysis_from_configured("1", configured_id, numerical_input())
        .unwrap();
    let second = document
        .prepare_geo_foundation_analysis_from_configured("1", configured_id, numerical_input())
        .unwrap();
    assert_eq!(first, second);
    assert_eq!(first, document.geo_foundation().snapshot(geo_id).unwrap().input);
    assert_eq!(first.ground.selection, document.geo_foundation().layout().unwrap().input.ground_links["1"]);
    assert_eq!(authority(&document), before);
}

#[test]
fn phase2_gate25_missing_snapshot_and_placement_refuse_without_mutation() {
    let (document, configured_id, _) = fixture();
    assert_preview_refused(
        &document,
        "1",
        EngineeringSnapshotId::new(u64::MAX),
        "configured load source is not saved in this document revision",
    );
    assert_preview_refused(
        &document,
        "NO-SUCH-PLACEMENT",
        configured_id,
        "foundation placement is absent from the current layout",
    );
}

#[test]
fn phase2_gate25_wrong_archive_kind_fingerprint_and_load_preserve_legacy_refusals() {
    let (document, configured_id, geo_id) = fixture();
    let input = document.geo_foundation().snapshot(geo_id).unwrap().input.clone();
    let configured = document.structural_configurator().snapshot(configured_id).unwrap();
    let before = authority(&document);
    let wrong_operation = GeoFoundationLoadBinding::Configured {
        snapshot_id: EngineeringSnapshotId::new(input.layout_source_revision.operation_id.get()),
        content_fingerprint: configured.content_fingerprint.clone(),
    };
    assert_invalid(
        document.geo_foundation_load_is_current(&wrong_operation).unwrap_err(),
        "configured load source identity references another operation kind",
    );
    let mut wrong_content = input.clone();
    wrong_content.load_binding = GeoFoundationLoadBinding::Configured {
        snapshot_id: configured_id,
        content_fingerprint: "0".repeat(64),
    };
    assert_invalid(
        document.validate_geo_foundation_load_binding(&wrong_content).unwrap_err(),
        "differs from its pinned content",
    );
    let mut wrong_load = input;
    wrong_load.effective_input.load.n_kn += 1.0;
    assert_invalid(
        document.validate_geo_foundation_load_binding(&wrong_load).unwrap_err(),
        "differs from its complete archived configurator reaction group",
    );
    assert_eq!(authority(&document), before);
}

#[test]
fn phase2_gate25_foreign_document_cannot_adopt_a_configured_archive() {
    let (source, configured_id, _) = fixture();
    let snapshot = source.structural_configurator().snapshot(configured_id).unwrap().clone();
    let mut foreign = Document::new("Gate 2.5 different Document UUID").unwrap();
    foreign.set_history_policy(HistoryPolicy::compact(2)).unwrap();
    commit_commands(&mut foreign, "foreign-authored-source", fixture_commands());
    assert_ne!(source.document_uuid, foreign.document_uuid);
    let mut before = authority(&foreign);
    let transaction = foreign
        .begin_transaction("foreign-archive-refused", foreign.revision())
        .with(Command::StructuralConfigurator(
            StructuralConfiguratorCommand::SaveAnalysisSnapshot { snapshot },
        ));
    assert_invalid(
        foreign.commit(transaction).unwrap_err(),
        "configurator result is stale or has no current generated source",
    );
    // Failed commits intentionally leave generation diagnostics cold; they
    // must still restore the complete authoritative state captured above.
    before.generation = None;
    assert!(foreign.configurator_generation_diagnostics().is_none());
    assert_eq!(authority(&foreign), before);
}

#[test]
fn phase2_gate25_selected_placement_without_configured_group_refuses_immutably() {
    let (mut document, configured_id, _) = fixture();
    let mut layout = document.geo_foundation().layout().unwrap().input.clone();
    let selection = layout.ground_links.remove("1").unwrap();
    let bedding = layout.bedding_assumptions.remove("1").unwrap();
    let foundation_core::FoundationPlacement::Raft { id, .. } = &mut layout.layout.elements[0] else {
        panic!("synthetic fixture requires a raft");
    };
    *id = foundation_core::FoundationId::new("2").unwrap();
    layout.ground_links.insert("2".into(), selection);
    layout.bedding_assumptions.insert("2".into(), bedding);
    commit_commands(
        &mut document,
        "gate25-layout-without-group",
        vec![Command::GeoFoundation(GeoFoundationCommand::ReplaceFoundationLayout { input: layout })],
    );
    assert_preview_refused(
        &document,
        "2",
        configured_id,
        "configured source has no exact selected foundation assignment group",
    );
}

#[test]
fn phase2_gate25_selected_geology_edit_stales_archive_and_blocks_old_result_save() {
    let (mut document, configured_id, geo_id) = fixture();
    let frozen = document.geo_foundation().snapshot(geo_id).unwrap().clone();
    let mut soil = document.geo_state().records.soils.values().next().unwrap().clone();
    if let geo_core::Parameter::Known { value, .. } = &mut soil.parameters.cohesion_kpa {
        *value += 0.1;
    } else {
        panic!("synthetic fixture requires known cohesion");
    }
    commit_commands(
        &mut document,
        "gate25-selected-soil-edit",
        vec![Command::GeoFoundation(GeoFoundationCommand::EditGeo {
            command: geo_core::GeoCommand::UpsertSoil { record: soil },
        })],
    );
    assert_eq!(document.configured_snapshot_status(configured_id), Some(EngineeringSnapshotStatus::Current));
    assert_eq!(document.geo_foundation_snapshot_status(geo_id), Some(EngineeringSnapshotStatus::Stale));
    assert_eq!(document.geo_foundation().snapshot(geo_id), Some(&frozen));
    assert_save_refused(&mut document, frozen.clone(), "gate25-stale-soil-save", "GEO-linked result is stale");
    let mut reopened = Document::from_json_str(&document.to_json_string().unwrap()).unwrap();
    assert_eq!(reopened.geo_foundation_snapshot_status(geo_id), Some(EngineeringSnapshotStatus::Stale));
    reopened.undo().unwrap().unwrap();
    assert_eq!(reopened.geo_foundation_snapshot_status(geo_id), Some(EngineeringSnapshotStatus::Current));
    assert_eq!(reopened.geo_foundation().snapshot(geo_id), Some(&frozen));
    reopened.redo().unwrap().unwrap();
    assert_eq!(reopened.geo_foundation_snapshot_status(geo_id), Some(EngineeringSnapshotStatus::Stale));
}

#[test]
fn phase2_gate25_placement_edit_stales_only_geometry_binding_and_undo_restores() {
    let (mut document, configured_id, geo_id) = fixture();
    let frozen = document.geo_foundation().snapshot(geo_id).unwrap().clone();
    let mut layout = document.geo_foundation().layout().unwrap().input.clone();
    let foundation_core::FoundationPlacement::Raft { length_x_m, .. } = &mut layout.layout.elements[0] else {
        panic!("synthetic fixture requires a raft");
    };
    *length_x_m -= 0.2;
    commit_commands(
        &mut document,
        "gate25-placement-edit",
        vec![Command::GeoFoundation(GeoFoundationCommand::ReplaceFoundationLayout { input: layout })],
    );
    assert_eq!(document.configured_snapshot_status(configured_id), Some(EngineeringSnapshotStatus::Current));
    assert_eq!(document.geo_foundation().ground_snapshot_status(geo_id), Some(EngineeringSnapshotStatus::Stale));
    assert_eq!(document.geo_foundation_snapshot_status(geo_id), Some(EngineeringSnapshotStatus::Stale));
    assert_save_refused(&mut document, frozen.clone(), "gate25-stale-placement-save", "GEO-linked result is stale");
    let current = document.prepare_geo_foundation_analysis_from_configured("1", configured_id, numerical_input()).unwrap();
    assert_ne!(current.placement_fingerprint, frozen.input.placement_fingerprint);
    assert_eq!(current.effective_input.geometry.width_x_m, 9.8);
    document.undo().unwrap().unwrap();
    assert_eq!(document.geo_foundation_snapshot_status(geo_id), Some(EngineeringSnapshotStatus::Current));
    assert_eq!(document.geo_foundation().snapshot(geo_id), Some(&frozen));
}

#[test]
fn phase2_gate25_building_edit_stales_load_but_not_ground_and_refuses_preview() {
    let (mut document, configured_id, geo_id) = fixture();
    let frozen = document.geo_foundation().snapshot(geo_id).unwrap().clone();
    let source = document.structural_configurator().current().unwrap();
    let mut building = source.building.clone();
    let foundation_groups = source.foundation_groups.values().cloned().collect();
    let section_id = building.sections[0].id.clone();
    let raised = building.sections[0].roof.eave_abs_m + 0.5;
    structural_configurator::set_section_eave(
        &mut building,
        section_id.as_str(),
        raised,
        structural_configurator::RoofHeightUpdate::PreserveRise,
    ).unwrap();
    commit_commands(
        &mut document,
        "gate25-building-edit",
        vec![Command::StructuralConfigurator(
            StructuralConfiguratorCommand::UpdateBuildingAndRegenerate { building, foundation_groups },
        )],
    );
    assert_eq!(document.geo_foundation().ground_snapshot_status(geo_id), Some(EngineeringSnapshotStatus::Current));
    assert_eq!(document.geo_foundation_snapshot_status(geo_id), Some(EngineeringSnapshotStatus::Stale));
    assert_preview_refused(&document, "1", configured_id, "requires a current saved configurator result");
    assert_save_refused(&mut document, frozen.clone(), "gate25-stale-building-save", "stale structural load sources");
    let mut reopened = Document::from_json_str(&document.to_json_string().unwrap()).unwrap();
    assert_eq!(reopened.geo_foundation_snapshot_status(geo_id), Some(EngineeringSnapshotStatus::Stale));
    reopened.undo().unwrap().unwrap();
    assert_eq!(reopened.geo_foundation_snapshot_status(geo_id), Some(EngineeringSnapshotStatus::Current));
    assert_eq!(reopened.geo_foundation().snapshot(geo_id), Some(&frozen));
    reopened.redo().unwrap().unwrap();
    assert_eq!(reopened.geo_foundation_snapshot_status(geo_id), Some(EngineeringSnapshotStatus::Stale));
}

#[test]
fn phase2_gate25_retained_archive_after_undo_is_valid_but_not_a_live_preview_source() {
    let (mut document, configured_id, geo_id) = fixture();
    let frozen_geo = document.geo_foundation().snapshot(geo_id).unwrap().clone();
    let frozen_configured = document.structural_configurator().snapshot(configured_id).unwrap().clone();
    document.undo().unwrap().unwrap(); // Undo GEO result save.
    document.undo().unwrap().unwrap(); // Undo configured result save.
    assert!(document.geo_foundation().snapshot(geo_id).is_none());
    assert!(document.structural_configurator().snapshot(configured_id).is_none());
    let before = authority(&document);
    document.validate_geo_foundation_load_binding(&frozen_geo.input).unwrap();
    assert!(!document.geo_foundation_load_is_current(&frozen_geo.input.load_binding).unwrap());
    assert_eq!(authority(&document), before);
    assert_preview_refused(&document, "1", configured_id, "not saved in this document revision");
    let encoded = document.to_json_string().unwrap();
    let mut reopened = Document::from_json_str(&encoded).unwrap();
    assert!(reopened.configurator_generation_diagnostics().is_none());
    reopened.validate_geo_foundation_load_binding(&frozen_geo.input).unwrap();
    reopened.redo().unwrap().unwrap();
    assert_eq!(reopened.structural_configurator().snapshot(configured_id), Some(&frozen_configured));
    reopened.redo().unwrap().unwrap();
    assert_eq!(reopened.geo_foundation().snapshot(geo_id), Some(&frozen_geo));
    assert_eq!(reopened.geo_foundation_snapshot_status(geo_id), Some(EngineeringSnapshotStatus::Current));
    assert!(reopened.configurator_generation_diagnostics().is_none());
}

#[test]
fn phase2_gate25_encode_decode_preserves_results_and_cold_generation_state() {
    let (document, configured_id, geo_id) = fixture();
    let configured = document.structural_configurator().snapshot(configured_id).unwrap().clone();
    let geo = document.geo_foundation().snapshot(geo_id).unwrap().clone();
    let before = authority(&document);
    assert!(before.generation.is_none());
    let reopened = Document::from_json_str(&before.native).unwrap();
    assert_eq!(authority(&document), before);
    assert_eq!(reopened.to_json_string().unwrap(), before.native);
    assert_eq!(reopened.structural_configurator().snapshot(configured_id), Some(&configured));
    assert_eq!(reopened.geo_foundation().snapshot(geo_id), Some(&geo));
    assert_eq!(geo.producer, producer());
    assert_eq!(reopened.geo_foundation_snapshot_status(geo_id), Some(EngineeringSnapshotStatus::Current));
    assert!(reopened.configurator_generation_diagnostics().is_none());
    // This guards archived outputs and generation state. It is not a solver
    // invocation counter or evidence of file I/O / Open in another process.
}
