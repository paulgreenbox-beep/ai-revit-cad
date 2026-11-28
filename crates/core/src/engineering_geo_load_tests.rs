//! Gate 2.4 shadow parity for configured reaction-group transfer into GEO.
//! All saved archives below use the existing synthetic Core fixture. A marked
//! manual witness is deliberately outside snapshot validation and tests signs.
use crate::engineering_geo_load_bridge::configured_group_load_via_contracts;
use crate::geo_foundation_loads::legacy_configured_group_load;
use crate::*;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::OpenOptions;
use std::io::Write;

#[test]
fn phase2_gate24_shadow_height_edit_preserves_archive_and_rejects_stale_preview() {
    let mut fixture = shared_fixture("1", [5.0, 6.0, GEO_FOUNDATION_DEMO_SOLE_Z_M]);
    let original = fixture.snapshot.clone();
    let old_load = assert_parity(
        "height-v1",
        "VALIDATED_SAVED_ARCHIVE",
        &fixture,
        &original,
        "1",
        &fixture.placements["1"],
    )
    .unwrap();
    let source = fixture
        .document
        .structural_configurator()
        .current()
        .unwrap();
    let mut building = source.building.clone();
    let section_a = building.sections[0].id.clone();
    let new_eave = building.sections[0].roof.eave_abs_m + 1.0;
    let unchanged_section_b = building.sections[1].clone();
    let foundation_groups = source.foundation_groups.values().cloned().collect();
    structural_configurator::set_section_eave(
        &mut building,
        section_a.as_str(),
        new_eave,
        structural_configurator::RoofHeightUpdate::PreserveRise,
    )
    .unwrap();
    assert_eq!(building.sections[1], unchanged_section_b);
    commit_commands(
        &mut fixture.document,
        "gate24-height-edit",
        vec![Command::StructuralConfigurator(
            StructuralConfiguratorCommand::UpdateBuildingAndRegenerate {
                building,
                foundation_groups,
            },
        )],
    );
    assert_eq!(
        fixture
            .document
            .configured_snapshot_status(fixture.snapshot_id),
        Some(EngineeringSnapshotStatus::Stale)
    );
    assert_eq!(
        fixture
            .document
            .structural_configurator()
            .snapshot(fixture.snapshot_id),
        Some(&original)
    );
    let before = fixture.document.to_json_string().unwrap();
    let mut input = foundation_core::RigidMatInput::default();
    input.mesh = foundation_core::MeshSpec { nx: 4, ny: 4 };
    let error = fixture
        .document
        .prepare_geo_foundation_analysis_from_configured("1", fixture.snapshot_id, input)
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("requires a current saved configurator result")
    );
    assert_eq!(fixture.document.to_json_string().unwrap(), before);
    // Pure historical conversion remains inspectable; currentness belongs to
    // the Document wrapper, which just refused the old source immutably.
    assert_parity(
        "height-stale-archive-raw",
        "RETAINED_HISTORICAL_ARCHIVE_NOT_CURRENT",
        &fixture,
        &original,
        "1",
        &fixture.placements["1"],
    )
    .unwrap();
    let fresh = analyze_configured_building(
        fixture
            .document
            .structural_configurator()
            .current()
            .unwrap(),
        ConfiguratorAnalysisRequest::WholeBuilding,
        producer(),
    )
    .unwrap();
    fresh.validate().unwrap();
    let receipt = commit_commands(
        &mut fixture.document,
        "gate24-height-reanalyze",
        vec![Command::StructuralConfigurator(
            StructuralConfiguratorCommand::SaveAnalysisSnapshot {
                snapshot: fresh.clone(),
            },
        )],
    );
    fixture.snapshot_id = receipt.delta.structural_configurator.created_snapshots[0];
    fixture.snapshot = fresh;
    let fresh_load = assert_parity(
        "height-v2",
        "VALIDATED_FRESH_SAVED_ARCHIVE",
        &fixture,
        &fixture.snapshot,
        "1",
        &fixture.placements["1"],
    )
    .unwrap();
    assert_ne!(old_load.n_kn.to_bits(), fresh_load.n_kn.to_bits());
}

const GEO_FOUNDATION_DEMO_SOLE_Z_M: f64 = crate::geo_foundation_demo::GEO_FOUNDATION_DEMO_SOLE_Z_M;
const GEO_FOUNDATION_DEMO_THICKNESS_M: f64 =
    crate::geo_foundation_demo::GEO_FOUNDATION_DEMO_THICKNESS_M;

struct SavedFixture {
    document: Document,
    snapshot_id: EngineeringSnapshotId,
    snapshot: ConfiguratorAnalysisSnapshot,
    placements: BTreeMap<String, foundation_core::FoundationPlacement>,
}

fn producer() -> EngineeringSourceIdentity {
    EngineeringSourceIdentity {
        source_manifest_sha256: "e".repeat(64),
        executable_sha256: None,
        solver_version: "geo-configured-load-shadow-test".into(),
        source_label: "Synthetic Core fixture; no native GUI or engineering acceptance".into(),
    }
}

fn commit_commands(
    document: &mut Document,
    command_id: &str,
    commands: Vec<Command>,
) -> CommitReceipt {
    let mut transaction = document.begin_transaction(command_id, document.revision());
    for command in commands {
        transaction.push(command);
    }
    document.commit(transaction).unwrap()
}

fn move_key<T>(map: &mut BTreeMap<String, T>, old: &str, new: &str) {
    if old == new {
        return;
    }
    let value = map.remove(old).expect("synthetic fixture key exists");
    assert!(map.insert(new.to_owned(), value).is_none());
}

fn shared_fixture(foundation_id: &str, raft_center_m: [f64; 3]) -> SavedFixture {
    shared_fixture_with_reference(foundation_id, raft_center_m, None)
}

fn shared_fixture_with_reference(
    foundation_id: &str,
    raft_center_m: [f64; 3],
    reference: Option<[f64; 3]>,
) -> SavedFixture {
    // This is the exact GEO + stepped-connected synthetic source builder used
    // by geo_foundation_loads.rs tests, with only mesh size and placement ID /
    // centre bounded for this test fixture.
    let mut commands = geo_foundation_demo_commands().unwrap();
    for command in &mut commands {
        match command {
            Command::GeoFoundation(GeoFoundationCommand::ReplaceFoundationLayout { input }) => {
                let placement = input.layout.elements.first_mut().expect("demo raft exists");
                let old_id = placement_id(placement).to_owned();
                let id = foundation_core::FoundationId::new(foundation_id).unwrap();
                match placement {
                    foundation_core::FoundationPlacement::Raft {
                        id: placement_id,
                        center_m,
                        ..
                    } => {
                        *placement_id = id.clone();
                        *center_m = raft_center_m;
                    }
                    _ => panic!("geo_foundation_demo_commands must provide a raft"),
                }
                move_key(&mut input.ground_links, &old_id, foundation_id);
                move_key(&mut input.bedding_assumptions, &old_id, foundation_id);
            }
            Command::StructuralConfigurator(
                StructuralConfiguratorCommand::UpdateBuildingAndRegenerate {
                    foundation_groups,
                    ..
                },
            ) => {
                let id = foundation_core::FoundationId::new(foundation_id).unwrap();
                for group in foundation_groups {
                    group.foundation_id = id.clone();
                    group.input.foundation_id = id.clone();
                    group.input.mesh = foundation_core::MeshSpec { nx: 4, ny: 4 };
                    if let Some(point) = reference {
                        group.reference_point_m = point;
                    }
                }
            }
            _ => {}
        }
    }
    save_fixture("Gate 2.4 shared synthetic raft", commands)
}

fn independent_group(
    foundation_id: &str,
    section_id: structural_configurator::SemanticId,
    raft_center_m: [f64; 3],
    length_x_m: f64,
) -> FoundationAssignmentGroup {
    let mut input = foundation_core::RigidMatInput::default();
    input.foundation_id = foundation_core::FoundationId::new(foundation_id).unwrap();
    input.geometry.width_x_m = length_x_m;
    input.geometry.length_y_m = 12.0;
    input.mesh = foundation_core::MeshSpec { nx: 4, ny: 4 };
    input.soil = foundation_core::synthetic_scenarios()
        .into_iter()
        .find(|scenario| scenario.id.as_str() == "3")
        .expect("synthetic three-layer scenario exists");
    input.load = foundation_core::PressureLoad::manual(
        4321.125,
        17.75,
        -9.5,
        "gate24-explicit-synthetic-group-demand",
    );
    input.self_weight_policy = foundation_core::SelfWeightPolicy::ExcludedExplicitly;
    FoundationAssignmentGroup {
        foundation_id: input.foundation_id.clone(),
        member_section_ids: BTreeSet::from([section_id]),
        input,
        reference_point_m: raft_center_m,
    }
}

fn raft(
    foundation_id: &str,
    center_m: [f64; 3],
    length_x_m: f64,
) -> foundation_core::FoundationPlacement {
    foundation_core::FoundationPlacement::Raft {
        id: foundation_core::FoundationId::new(foundation_id).unwrap(),
        center_m,
        length_x_m,
        width_y_m: 12.0,
        thickness_m: GEO_FOUNDATION_DEMO_THICKNESS_M,
    }
}

fn independent_foundations_fixture() -> SavedFixture {
    let mut commands = geo_foundation_demo_commands().unwrap();
    for command in &mut commands {
        match command {
            Command::GeoFoundation(GeoFoundationCommand::ReplaceFoundationLayout { input }) => {
                let selection = input.ground_links.values().next().unwrap().clone();
                let bedding = input.bedding_assumptions.values().next().unwrap().clone();
                let center_a = [3.0, 6.0, GEO_FOUNDATION_DEMO_SOLE_Z_M];
                let center_b = [8.1, 6.0, GEO_FOUNDATION_DEMO_SOLE_Z_M];
                input.layout.elements = vec![raft("1", center_a, 5.8), raft("2", center_b, 3.8)];
                input.ground_links.clear();
                input.ground_links.insert("1".into(), selection.clone());
                input.ground_links.insert("2".into(), selection);
                input.bedding_assumptions.clear();
                input
                    .bedding_assumptions
                    .insert("1".into(), bedding.clone());
                input.bedding_assumptions.insert("2".into(), bedding);
            }
            Command::StructuralConfigurator(
                StructuralConfiguratorCommand::UpdateBuildingAndRegenerate {
                    building,
                    foundation_groups,
                },
            ) => {
                let (mut independent, _) = configured_fixture_input(
                    structural_configurator::FixtureKind::IndependentJoint,
                )
                .unwrap();
                for section in &mut independent.sections {
                    section.roof.base_abs_m +=
                        GEO_FOUNDATION_DEMO_SOLE_Z_M + GEO_FOUNDATION_DEMO_THICKNESS_M;
                    section.roof.eave_abs_m +=
                        GEO_FOUNDATION_DEMO_SOLE_Z_M + GEO_FOUNDATION_DEMO_THICKNESS_M;
                    section.roof.ridge_abs_m +=
                        GEO_FOUNDATION_DEMO_SOLE_Z_M + GEO_FOUNDATION_DEMO_THICKNESS_M;
                }
                let center_a = [3.0, 6.0, GEO_FOUNDATION_DEMO_SOLE_Z_M];
                let center_b = [8.1, 6.0, GEO_FOUNDATION_DEMO_SOLE_Z_M];
                *foundation_groups = vec![
                    independent_group("1", independent.sections[0].id.clone(), center_a, 5.8),
                    independent_group("2", independent.sections[1].id.clone(), center_b, 3.8),
                ];
                *building = independent;
            }
            _ => {}
        }
    }
    save_fixture("Gate 2.4 independent synthetic foundations", commands)
}

fn save_fixture(label: &str, commands: Vec<Command>) -> SavedFixture {
    let mut document = Document::new(label).unwrap();
    commit_commands(&mut document, "gate24-synthetic-source", commands);
    let source = document
        .structural_configurator()
        .current()
        .unwrap()
        .clone();
    let analyzed = analyze_configured_building(
        &source,
        ConfiguratorAnalysisRequest::WholeBuilding,
        producer(),
    )
    .unwrap();
    analyzed.validate().unwrap();
    let receipt = commit_commands(
        &mut document,
        "gate24-save-configurator-snapshot",
        vec![Command::StructuralConfigurator(
            StructuralConfiguratorCommand::SaveAnalysisSnapshot {
                snapshot: analyzed.clone(),
            },
        )],
    );
    let snapshot_id = receipt.delta.structural_configurator.created_snapshots[0];
    let snapshot = document
        .structural_configurator()
        .snapshot(snapshot_id)
        .unwrap()
        .clone();
    assert_eq!(snapshot, analyzed);
    snapshot.validate().unwrap();
    let placements = document
        .geo_foundation()
        .layout()
        .unwrap()
        .input
        .layout
        .elements
        .iter()
        .cloned()
        .map(|placement| (placement_id(&placement).to_owned(), placement))
        .collect();
    SavedFixture {
        document,
        snapshot_id,
        snapshot,
        placements,
    }
}

fn center_bits(placement: &foundation_core::FoundationPlacement) -> Option<[u64; 3]> {
    match placement {
        foundation_core::FoundationPlacement::Raft { center_m, .. }
        | foundation_core::FoundationPlacement::Strip { center_m, .. }
        | foundation_core::FoundationPlacement::Isolated { center_m, .. } => {
            Some(center_m.map(f64::to_bits))
        }
        foundation_core::FoundationPlacement::Stepped { .. } => None,
    }
}

fn load_bits(load: &foundation_core::PressureLoad) -> [u64; 6] {
    [
        load.n_kn.to_bits(),
        load.mx_pressure_knm.to_bits(),
        load.my_pressure_knm.to_bits(),
        load.fx_kn.to_bits(),
        load.fy_kn.to_bits(),
        load.mz_knm.to_bits(),
    ]
}

fn encode_load(result: &Result<foundation_core::PressureLoad, CoreError>) -> serde_json::Value {
    match result {
        Ok(load) => serde_json::json!({
            "status":"OK",
            "value":load,
            "serialized_dto_bytes":serde_json::to_vec(load).unwrap(),
            "six_scalar_f64_bits":load_bits(load),
        }),
        Err(error) => serde_json::json!({
            "status":"ERR",
            "debug":format!("{error:?}"),
            "display":error.to_string(),
        }),
    }
}

fn capture(
    case: &str,
    classification: &str,
    fixture: &SavedFixture,
    candidate_snapshot: &ConfiguratorAnalysisSnapshot,
    foundation_id: &str,
    placement: &foundation_core::FoundationPlacement,
    document_before: &str,
    legacy: &Result<foundation_core::PressureLoad, CoreError>,
    candidate: &Result<foundation_core::PressureLoad, CoreError>,
) {
    let Some(root) = std::env::var_os("AI_REVIT_PHASE2_PARITY_OUTPUT_ROOT") else {
        return;
    };
    let root = std::path::PathBuf::from(root).canonicalize().unwrap();
    let legacy_value = encode_load(legacy);
    let candidate_value = encode_load(candidate);
    let raw_reaction_bits: Vec<_> = candidate_snapshot
        .reactions
        .reactions
        .iter()
        .map(|reaction| {
            serde_json::json!({
                "support_node_id":reaction.support_node_id,
                "position_m":reaction.position_m.map(f64::to_bits),
                "force_moment":reaction.force_moment.map(f64::to_bits),
            })
        })
        .collect();
    let record = serde_json::json!({
        "case":case,
        "classification":classification,
        "pid":std::process::id(),
        "source_fingerprint":std::env::var("AI_REVIT_PHASE2_PARITY_SOURCE_FINGERPRINT").unwrap(),
        "snapshot_id":fixture.snapshot_id,
        "snapshot_content_fingerprint":candidate_snapshot.content_fingerprint,
        "foundation_id":foundation_id,
        "snapshot":candidate_snapshot,
        "placement":placement,
        "placement_center_f64_bits":center_bits(placement),
        "reaction_f64_bits":raw_reaction_bits,
        "document_native_json_before":document_before,
        "document_native_json_after":fixture.document.to_json_string().unwrap(),
        "legacy":legacy_value,
        "adapter":candidate_value,
        "exact_serialized_match":match (legacy, candidate) {
            (Ok(old), Ok(new)) => old == new && serde_json::to_vec(old).unwrap() == serde_json::to_vec(new).unwrap(),
            (Err(old), Err(new)) => format!("{old:?}") == format!("{new:?}") && old.to_string() == new.to_string(),
            _ => false,
        },
        "scope":"Core helper shadow parity only; no gate acceptance, UI, deployment or engineering acceptance",
    });
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(root.join(format!("gate24-{case}.json")))
        .unwrap();
    file.write_all(&serde_json::to_vec_pretty(&record).unwrap())
        .unwrap();
}

fn assert_parity(
    case: &str,
    classification: &str,
    fixture: &SavedFixture,
    candidate_snapshot: &ConfiguratorAnalysisSnapshot,
    foundation_id: &str,
    placement: &foundation_core::FoundationPlacement,
) -> Option<foundation_core::PressureLoad> {
    let document_before = fixture.document.to_json_string().unwrap();
    let live_source_before = serde_json::to_vec(
        fixture
            .document
            .structural_configurator()
            .current()
            .unwrap(),
    )
    .unwrap();
    let saved_snapshot_before = serde_json::to_vec(
        fixture
            .document
            .structural_configurator()
            .snapshot(fixture.snapshot_id)
            .unwrap(),
    )
    .unwrap();
    let candidate_snapshot_before = serde_json::to_vec(candidate_snapshot).unwrap();
    let placement_before = serde_json::to_vec(placement).unwrap();

    let legacy = legacy_configured_group_load(candidate_snapshot, foundation_id, placement);
    let candidate =
        configured_group_load_via_contracts(candidate_snapshot, foundation_id, placement);
    capture(
        case,
        classification,
        fixture,
        candidate_snapshot,
        foundation_id,
        placement,
        &document_before,
        &legacy,
        &candidate,
    );

    assert_eq!(fixture.document.to_json_string().unwrap(), document_before);
    assert_eq!(
        serde_json::to_vec(
            fixture
                .document
                .structural_configurator()
                .current()
                .unwrap()
        )
        .unwrap(),
        live_source_before,
    );
    assert_eq!(
        serde_json::to_vec(
            fixture
                .document
                .structural_configurator()
                .snapshot(fixture.snapshot_id)
                .unwrap()
        )
        .unwrap(),
        saved_snapshot_before,
    );
    assert_eq!(
        serde_json::to_vec(candidate_snapshot).unwrap(),
        candidate_snapshot_before
    );
    assert_eq!(serde_json::to_vec(placement).unwrap(), placement_before);

    match (legacy, candidate) {
        (Ok(old), Ok(new)) => {
            assert_eq!(old, new, "{case}: complete PressureLoad differs");
            assert_eq!(
                serde_json::to_vec(&old).unwrap(),
                serde_json::to_vec(&new).unwrap()
            );
            assert_eq!(
                load_bits(&old),
                load_bits(&new),
                "{case}: one of six scalar bits differs"
            );
            Some(old)
        }
        (Err(old), Err(new)) => {
            assert_eq!(
                format!("{old:?}"),
                format!("{new:?}"),
                "{case}: exact error variant differs"
            );
            assert_eq!(
                old.to_string(),
                new.to_string(),
                "{case}: exact error display differs"
            );
            None
        }
        (old, new) => panic!("{case}: legacy/candidate result shape differs: {old:?} vs {new:?}"),
    }
}

#[test]
fn phase2_gate24_shadow_matches_saved_shared_foundation_all_six_and_multiple_supports() {
    let fixture = shared_fixture("1", [5.0, 6.0, GEO_FOUNDATION_DEMO_SOLE_Z_M]);
    fixture.snapshot.validate().unwrap();
    let foundation_id = foundation_core::FoundationId::new("1").unwrap();
    let calculation = fixture
        .snapshot
        .foundations
        .iter()
        .find(|value| value.foundation_id == foundation_id)
        .unwrap();
    assert!(!calculation.support_node_ids.is_empty());
    assert!(fixture.snapshot.reactions.reactions.len() > 1);
    assert_eq!(
        calculation.support_node_ids.len(),
        fixture.snapshot.reactions.reactions.len()
    );
    assert!(
        fixture
            .snapshot
            .reactions
            .reactions
            .iter()
            .all(|reaction| reaction.foundation_group_id.as_ref() == Some(&foundation_id))
    );
    assert!(
        fixture
            .snapshot
            .reactions
            .reactions
            .iter()
            .any(|reaction| reaction.section_owners.len() > 1),
        "common fixture retains a shared physical support record"
    );

    let placement = &fixture.placements["1"];
    let load = assert_parity(
        "saved-shared-multiple-supports",
        "VALIDATED_SAVED_DOCUMENT_ARCHIVE_AND_ACTUAL_PLACEMENT",
        &fixture,
        &fixture.snapshot,
        "1",
        placement,
    )
    .unwrap();
    assert_eq!(
        load.original_structural_reactions.len(),
        calculation.support_node_ids.len()
    );
    assert_eq!(
        load_bits(&load),
        load_bits(&configured_group_load_via_contracts(&fixture.snapshot, "1", placement).unwrap())
    );
}

#[test]
fn phase2_gate24_shadow_translates_actual_shifted_xyz_raft_center() {
    let shifted_center = [7.25, 3.5, 100.25];
    let fixture = shared_fixture("1", shifted_center);
    fixture.snapshot.validate().unwrap();
    let placement = &fixture.placements["1"];
    assert_eq!(
        center_bits(placement),
        Some(shifted_center.map(f64::to_bits))
    );
    let load = assert_parity(
        "actual-shifted-center-xyz",
        "VALIDATED_SAVED_DOCUMENT_ARCHIVE_AND_ACTUAL_SHIFTED_PLACEMENT",
        &fixture,
        &fixture.snapshot,
        "1",
        placement,
    )
    .unwrap();
    for original in &load.original_structural_reactions {
        let support = original
            .source_id
            .strip_prefix("configured-support:")
            .unwrap();
        let reaction = fixture
            .snapshot
            .reactions
            .reactions
            .iter()
            .find(|reaction| reaction.support_node_id.as_str() == support)
            .unwrap();
        let foundation_core::FoundationPlacement::Raft { center_m, .. } = placement else {
            panic!("fixture stores a raft placement");
        };
        assert_eq!(
            original.location_m,
            std::array::from_fn(|axis| reaction.position_m[axis] - center_m[axis])
        );
    }
}

#[test]
fn phase2_gate24_shadow_routes_two_independent_sections_to_distinct_foundations() {
    let fixture = independent_foundations_fixture();
    fixture.snapshot.validate().unwrap();
    assert_eq!(fixture.snapshot.source.foundation_groups.len(), 2);
    for id in ["1", "2"] {
        let calculation_id = foundation_core::FoundationId::new(id).unwrap();
        let calculation = fixture
            .snapshot
            .foundations
            .iter()
            .find(|value| value.foundation_id == calculation_id)
            .unwrap();
        assert!(!calculation.support_node_ids.is_empty());
        assert!(
            fixture
                .snapshot
                .reactions
                .reactions
                .iter()
                .any(|reaction| reaction.foundation_group_id.as_ref() == Some(&calculation_id))
        );
        let load = assert_parity(
            &format!("independent-foundation-{id}"),
            "VALIDATED_SAVED_DOCUMENT_ARCHIVE_AND_ACTUAL_PLACEMENT",
            &fixture,
            &fixture.snapshot,
            id,
            &fixture.placements[id],
        )
        .unwrap();
        assert!(!load.original_structural_reactions.is_empty());
    }
}

#[test]
fn phase2_gate24_shadow_manual_single_support_checks_horizontal_torsion_signs() {
    let fixture = shared_fixture("1", [10.0, 20.0, 99.5]);
    fixture.snapshot.validate().unwrap();
    let mut witness = fixture.snapshot.clone();
    let mut reaction = witness.reactions.reactions[0].clone();
    let support_id = reaction.support_node_id.clone();
    let group_id = foundation_core::FoundationId::new("1").unwrap();
    reaction.foundation_group_id = Some(group_id.clone());
    reaction.position_m = [12.0, 25.0, 101.5];
    reaction.force_moment = [5.0, -4.0, 100.0, 3.0, -2.0, 7.0];
    witness.reactions.reactions = vec![reaction];
    let outcome = witness
        .foundations
        .iter_mut()
        .find(|value| value.foundation_id == group_id)
        .unwrap();
    outcome.support_node_ids = BTreeSet::from([support_id]);

    // This intentionally altered, one-record witness is not a validated or
    // saved archive and does not claim to be a one-column building model.
    let load = assert_parity(
        "manual-single-support-horizontal-torsion",
        "DERIVED_MANUAL_ONE_SUPPORT_HELPER_WITNESS_NOT_ARCHIVE_VALIDATED",
        &fixture,
        &witness,
        "1",
        &fixture.placements["1"],
    )
    .expect("manual finite witness is transferred");
    assert_eq!(load.n_kn, 100.0);
    assert_eq!(load.mx_pressure_knm, 511.0);
    assert_eq!(load.my_pressure_knm, 192.0);
    assert_eq!(load.fx_kn, -5.0);
    assert_eq!(load.fy_kn, 4.0);
    assert_eq!(load.mz_knm, 26.0);
    assert!(
        [
            load.n_kn,
            load.mx_pressure_knm,
            load.my_pressure_knm,
            load.fx_kn,
            load.fy_kn,
            load.mz_knm
        ]
        .into_iter()
        .all(|value| value != 0.0)
    );
}

#[test]
fn phase2_gate24_shadow_refuses_missing_wrong_group_outcome_roster_and_strip() {
    let fixture = shared_fixture("1", [5.0, 6.0, GEO_FOUNDATION_DEMO_SOLE_Z_M]);
    fixture.snapshot.validate().unwrap();
    let actual = &fixture.placements["1"];

    let mut missing_group = fixture.snapshot.clone();
    missing_group.source.foundation_groups.clear();
    assert!(
        assert_parity(
            "missing-group",
            "DERIVED_NEGATIVE_CASE_FROM_SAVED_ARCHIVE",
            &fixture,
            &missing_group,
            "1",
            actual
        )
        .is_none()
    );

    let mut wrong_route = fixture.snapshot.clone();
    wrong_route.reactions.reactions[0].foundation_group_id =
        Some(foundation_core::FoundationId::new("2").unwrap());
    assert!(
        assert_parity(
            "wrong-group-route",
            "DERIVED_NEGATIVE_CASE_FROM_SAVED_ARCHIVE",
            &fixture,
            &wrong_route,
            "1",
            actual
        )
        .is_none()
    );

    let mut missing_outcome = fixture.snapshot.clone();
    missing_outcome.foundations.clear();
    assert!(
        assert_parity(
            "missing-outcome",
            "DERIVED_NEGATIVE_CASE_FROM_SAVED_ARCHIVE",
            &fixture,
            &missing_outcome,
            "1",
            actual
        )
        .is_none()
    );

    let mut refused_outcome = fixture.snapshot.clone();
    refused_outcome.foundations[0].status = ConfiguredFoundationStatus::SharedReactionsUnallocated;
    assert!(
        assert_parity(
            "unallocated-outcome",
            "DERIVED_NEGATIVE_CASE_FROM_SAVED_ARCHIVE",
            &fixture,
            &refused_outcome,
            "1",
            actual
        )
        .is_none()
    );

    let mut mismatched_roster = fixture.snapshot.clone();
    let first_support = mismatched_roster.foundations[0]
        .support_node_ids
        .iter()
        .next()
        .unwrap()
        .clone();
    mismatched_roster.foundations[0]
        .support_node_ids
        .remove(&first_support);
    assert!(
        assert_parity(
            "support-roster-mismatch",
            "DERIVED_NEGATIVE_CASE_FROM_SAVED_ARCHIVE",
            &fixture,
            &mismatched_roster,
            "1",
            actual
        )
        .is_none()
    );

    let mut unallocated_reaction = fixture.snapshot.clone();
    unallocated_reaction.reactions.reactions[0].foundation_group_id = None;
    assert!(
        assert_parity(
            "unallocated-reaction-route",
            "DERIVED_NEGATIVE_CASE_FROM_SAVED_ARCHIVE",
            &fixture,
            &unallocated_reaction,
            "1",
            actual
        )
        .is_none()
    );

    let wrong_placement = raft("2", [5.0, 6.0, GEO_FOUNDATION_DEMO_SOLE_Z_M], 10.0);
    assert!(
        assert_parity(
            "wrong-placement-identity",
            "DERIVED_WRONG_PLACEMENT_CASE",
            &fixture,
            &fixture.snapshot,
            "1",
            &wrong_placement
        )
        .is_none()
    );

    let strip = foundation_core::FoundationPlacement::Strip {
        id: foundation_core::FoundationId::new("1").unwrap(),
        center_m: [5.0, 6.0, GEO_FOUNDATION_DEMO_SOLE_Z_M],
        length_m: 10.0,
        width_m: 1.0,
        rotation_rad: 0.0,
        thickness_m: GEO_FOUNDATION_DEMO_THICKNESS_M,
    };
    assert!(
        assert_parity(
            "strip-placement-refusal",
            "DERIVED_UNSUPPORTED_PLACEMENT_CASE",
            &fixture,
            &fixture.snapshot,
            "1",
            &strip
        )
        .is_none()
    );

    assert!(
        assert_parity(
            "invalid-decimal-id",
            "DERIVED_INVALID_ID_CASE",
            &fixture,
            &fixture.snapshot,
            "01",
            actual
        )
        .is_none()
    );
}

#[test]
fn phase2_gate24_shadow_preserves_exact_legacy_nonfinite_refusal() {
    let fixture = shared_fixture("1", [5.0, 6.0, GEO_FOUNDATION_DEMO_SOLE_Z_M]);
    fixture.snapshot.validate().unwrap();

    let mut nan_center = fixture.placements["1"].clone();
    if let foundation_core::FoundationPlacement::Raft { center_m, .. } = &mut nan_center {
        center_m[0] = f64::NAN;
    }
    assert!(
        assert_parity(
            "nan-raft-center",
            "DERIVED_NONFINITE_LEGACY_ERROR_CASE",
            &fixture,
            &fixture.snapshot,
            "1",
            &nan_center
        )
        .is_none()
    );

    let mut infinite_position = fixture.snapshot.clone();
    infinite_position.reactions.reactions[0].position_m[1] = f64::INFINITY;
    assert!(
        assert_parity(
            "infinite-reaction-position",
            "DERIVED_NONFINITE_LEGACY_ERROR_CASE",
            &fixture,
            &infinite_position,
            "1",
            &fixture.placements["1"]
        )
        .is_none()
    );

    let mut infinite_force = fixture.snapshot.clone();
    infinite_force.reactions.reactions[0].force_moment[4] = f64::NEG_INFINITY;
    assert!(
        assert_parity(
            "negative-infinite-reaction-moment",
            "DERIVED_NONFINITE_LEGACY_ERROR_CASE",
            &fixture,
            &infinite_force,
            "1",
            &fixture.placements["1"]
        )
        .is_none()
    );

    let mut missing_group = fixture.snapshot.clone();
    missing_group.source.foundation_groups.clear();
    assert!(
        assert_parity(
            "missing-group-before-nan-center",
            "DERIVED_MULTIPLE_INVALID_FIELDS",
            &fixture,
            &missing_group,
            "1",
            &nan_center
        )
        .is_none()
    );

    let mut finite_overflow = fixture.snapshot.clone();
    finite_overflow.reactions.reactions[0].position_m[0] = f64::MAX;
    let mut distant_base = fixture.placements["1"].clone();
    if let foundation_core::FoundationPlacement::Raft { center_m, .. } = &mut distant_base {
        center_m[0] = -f64::MAX;
    }
    assert!(
        assert_parity(
            "finite-relative-arm-overflow",
            "DERIVED_FINITE_OVERFLOW_NOT_VALID_ARCHIVE",
            &fixture,
            &finite_overflow,
            "1",
            &distant_base
        )
        .is_none()
    );
    finite_overflow.reactions.reactions[0].force_moment[2] = f64::MAX;
    assert!(
        assert_parity(
            "finite-moment-product-overflow",
            "DERIVED_FINITE_OVERFLOW_NOT_VALID_ARCHIVE",
            &fixture,
            &finite_overflow,
            "1",
            &fixture.placements["1"]
        )
        .is_none()
    );
}

#[test]
fn phase2_gate24_shadow_preserves_demand_when_foundation_calculation_failed() {
    let fixture = shared_fixture_with_reference(
        "1",
        [5.0, 6.0, GEO_FOUNDATION_DEMO_SOLE_Z_M],
        Some([1005.0, 1006.0, GEO_FOUNDATION_DEMO_SOLE_Z_M]),
    );
    fixture.snapshot.validate().unwrap();
    let calculation = &fixture.snapshot.foundations[0];
    assert_eq!(
        calculation.status,
        ConfiguredFoundationStatus::CalculationFailed
    );
    assert!(
        calculation.effective_input.is_some()
            && calculation.failure.is_some()
            && calculation.result.is_none()
    );
    let load = assert_parity(
        "calculation-failed-demand-preserved",
        "VALIDATED_SAVED_FAILED_OUTCOME_WITH_COMPLETE_DEMAND",
        &fixture,
        &fixture.snapshot,
        "1",
        &fixture.placements["1"],
    )
    .unwrap();
    assert!(!load.original_structural_reactions.is_empty());
}

#[test]
fn phase2_gate24_shadow_preserves_4096_digit_foundation_identity() {
    let id = "9".repeat(4096);
    // GEO layout retains its existing 128-byte ID admission. This checks the
    // broader legacy numerical FoundationId domain at the pure helper only;
    // it is not a claim that this raft can be committed to a GEO layout.
    let mut commands = geo_foundation_demo_commands().unwrap();
    for command in &mut commands {
        if let Command::StructuralConfigurator(
            StructuralConfiguratorCommand::UpdateBuildingAndRegenerate {
                foundation_groups, ..
            },
        ) = command
        {
            for group in foundation_groups {
                group.foundation_id = foundation_core::FoundationId::new(&id).unwrap();
                group.input.foundation_id = group.foundation_id.clone();
                group.input.mesh = foundation_core::MeshSpec { nx: 4, ny: 4 };
            }
        }
    }
    let fixture = save_fixture("Long legacy numerical ID, unchanged GEO layout", commands);
    let standalone = raft(&id, [5.0, 6.0, GEO_FOUNDATION_DEMO_SOLE_Z_M], 10.0);
    fixture.snapshot.validate().unwrap();
    let load = assert_parity(
        "long-decimal-foundation-id-4096",
        "VALIDATED_CONFIGURATOR_ARCHIVE_AND_STANDALONE_RAFT_NOT_GEO_LAYOUT_ADMISSION",
        &fixture,
        &fixture.snapshot,
        &id,
        &standalone,
    )
    .unwrap();
    assert!(!load.original_structural_reactions.is_empty());
}
