//! Gate 2.3 shadow parity for immutable configured reaction-ledger extraction.
use crate::configured_analysis::legacy_reaction_ledger;
use crate::engineering_reaction_bridge::reaction_ledger_via_contracts;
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

fn common_group(
    foundation_id: &str,
    sections: impl IntoIterator<Item = SemanticId>,
) -> FoundationAssignmentGroup {
    let mut input = foundation_core::RigidMatInput::default();
    input.foundation_id = foundation_core::FoundationId::new(foundation_id).unwrap();
    input.geometry.width_x_m = 10.0;
    input.geometry.length_y_m = 12.0;
    input.mesh = foundation_core::MeshSpec { nx: 4, ny: 4 };
    input.load =
        foundation_core::PressureLoad::manual(4321.125, 17.75, -9.5, "gate23-raw-group-demand");
    input.self_weight_policy = foundation_core::SelfWeightPolicy::ExcludedExplicitly;
    FoundationAssignmentGroup {
        foundation_id: input.foundation_id.clone(),
        member_section_ids: sections.into_iter().collect(),
        input,
        reference_point_m: [5.0, 6.0, 0.0],
    }
}

fn encode_result(result: &Result<ConfiguratorReactionLedger, CoreError>) -> serde_json::Value {
    match result {
        Ok(ledger) => serde_json::json!({"status":"Ok", "value":ledger}),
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
    plan: &ConfiguredAnalysisInput,
    request: &ConfiguratorAnalysisRequest,
    structural_result: &structural_core::StructuralAnalysisResult,
    legacy: &Result<ConfiguratorReactionLedger, CoreError>,
    adapter: &Result<ConfiguratorReactionLedger, CoreError>,
) {
    if let Some(root) = std::env::var_os("AI_REVIT_PHASE2_PARITY_OUTPUT_ROOT") {
        let root = std::path::PathBuf::from(root).canonicalize().unwrap();
        let legacy_value = encode_result(legacy);
        let adapter_value = encode_result(adapter);
        let record = serde_json::json!({
            "case":case,
            "pid":std::process::id(),
            "source_fingerprint":std::env::var("AI_REVIT_PHASE2_PARITY_SOURCE_FINGERPRINT").unwrap(),
            "request":request,
            "source":source,
            "plan":plan,
            "structural_model":&plan.input.definition.structural_model,
            "structural_result":structural_result,
            "document_native_json_before":document_before,
            "document_native_json_after":document.to_json_string().unwrap(),
            "legacy":legacy_value,
            "adapter":adapter_value,
            "exact_serialized_match":serde_json::to_vec(&legacy_value).unwrap()==serde_json::to_vec(&adapter_value).unwrap(),
            "scope":"Core reaction-ledger extraction parity; one synthetic structural solve per source state, no UI or engineering acceptance"
        });
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(root.join(format!("gate23-{case}.json")))
            .unwrap();
        std::io::Write::write_all(&mut file, &serde_json::to_vec_pretty(&record).unwrap()).unwrap();
    }
}

fn analyze_once(
    source: &ConfiguredBuildingState,
    request: &ConfiguratorAnalysisRequest,
) -> (
    ConfiguredAnalysisInput,
    structural_core::StructuralAnalysisResult,
) {
    let plan = configured_analysis_input(source, request).unwrap();
    let result = structural_core::analyze(
        &plan.input.definition.structural_model,
        plan.input.definition.analysis_target,
    )
    .unwrap();
    (plan, result)
}

fn assert_reaction_parity(
    case: &str,
    document: &Document,
    source: &ConfiguredBuildingState,
    plan: &ConfiguredAnalysisInput,
    request: &ConfiguratorAnalysisRequest,
    structural_result: &structural_core::StructuralAnalysisResult,
) -> Option<ConfiguratorReactionLedger> {
    let document_before = document.to_json_string().unwrap();
    let source_before = serde_json::to_vec(source).unwrap();
    let plan_before = serde_json::to_vec(plan).unwrap();
    let result_before = serde_json::to_vec(structural_result).unwrap();
    let legacy = legacy_reaction_ledger(source, plan, structural_result);
    let adapter = reaction_ledger_via_contracts(source, plan, structural_result, request);
    capture(
        case,
        document,
        &document_before,
        source,
        plan,
        request,
        structural_result,
        &legacy,
        &adapter,
    );
    assert_eq!(serde_json::to_vec(source).unwrap(), source_before);
    assert_eq!(serde_json::to_vec(plan).unwrap(), plan_before);
    assert_eq!(
        serde_json::to_vec(structural_result).unwrap(),
        result_before
    );
    assert_eq!(document.to_json_string().unwrap(), document_before);
    match (legacy, adapter) {
        (Ok(old), Ok(new)) => {
            assert_eq!(old, new, "{case}: full ConfiguratorReactionLedger differs");
            assert_eq!(
                serde_json::to_vec(&old).unwrap(),
                serde_json::to_vec(&new).unwrap()
            );
            for axis in 0..6 {
                assert_eq!(
                    old.global_total[axis].to_bits(),
                    new.global_total[axis].to_bits()
                );
                assert_eq!(
                    old.shared_unallocated_total[axis].to_bits(),
                    new.shared_unallocated_total[axis].to_bits()
                );
            }
            assert_eq!(old.exclusive_section_totals, new.exclusive_section_totals);
            assert_eq!(old.reactions.len(), new.reactions.len());
            for (old_reaction, new_reaction) in old.reactions.iter().zip(&new.reactions) {
                assert_eq!(old_reaction.support_node_id, new_reaction.support_node_id);
                assert_eq!(old_reaction.section_owners, new_reaction.section_owners);
                assert_eq!(old_reaction.ownership, new_reaction.ownership);
                assert_eq!(
                    old_reaction.foundation_group_id,
                    new_reaction.foundation_group_id
                );
                for axis in 0..3 {
                    assert_eq!(
                        old_reaction.position_m[axis].to_bits(),
                        new_reaction.position_m[axis].to_bits()
                    );
                }
                for axis in 0..6 {
                    assert_eq!(
                        old_reaction.force_moment[axis].to_bits(),
                        new_reaction.force_moment[axis].to_bits()
                    );
                }
            }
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
fn phase2_gate23_shadow_matches_connected_whole_building_reaction_ledgers() {
    for (kind, case) in [
        (FixtureKind::SteppedConnected, "stepped-whole"),
        (FixtureKind::EqualHeightConnected, "equal-height-whole"),
    ] {
        let (building, groups) = configured_fixture_input(kind).unwrap();
        let mut document = Document::new("Gate 2.3 connected ledger parity").unwrap();
        let receipt = commit_fixture(&mut document, building, groups, case);
        assert_eq!(receipt.operation_ids, vec![OperationId(1)]);
        let source = document.structural_configurator().current().unwrap();
        let (eave_a, eave_b) = (
            source.building.sections[0].roof.eave_abs_m,
            source.building.sections[1].roof.eave_abs_m,
        );
        if kind == FixtureKind::SteppedConnected {
            assert_ne!(eave_a, eave_b);
        } else {
            assert_eq!(eave_a, eave_b);
        }
        let request = ConfiguratorAnalysisRequest::WholeBuilding;
        let (plan, result) = analyze_once(source, &request);
        let ledger =
            assert_reaction_parity(case, &document, source, &plan, &request, &result).unwrap();
        let ids: std::collections::BTreeSet<_> = ledger
            .reactions
            .iter()
            .map(|reaction| reaction.support_node_id.clone())
            .collect();
        assert_eq!(
            ids.len(),
            ledger.reactions.len(),
            "one physical record per support ID"
        );
        let shared: Vec<_> = ledger
            .reactions
            .iter()
            .filter(|reaction| reaction.section_owners.len() > 1)
            .collect();
        assert!(
            !shared.is_empty(),
            "connected fixture should retain shared support records"
        );
        assert!(
            shared.iter().all(
                |reaction| reaction.ownership == ConfiguredReactionOwnership::SharedUnallocated
            )
        );
        assert!(
            shared
                .iter()
                .all(|reaction| reaction.foundation_group_id.is_some())
        );
    }
}

#[test]
fn phase2_gate23_shadow_matches_acknowledged_independent_source_without_groups() {
    let (mut building, groups) = configured_fixture_input(FixtureKind::IndependentJoint).unwrap();
    building.foundation_assignments.clear();
    assert!(groups.is_empty());
    assert!(building.foundation_assignments.is_empty());
    assert!(building.allow_disconnected_analysis);
    let mut document = Document::new("Gate 2.3 acknowledged independent ledger").unwrap();
    commit_fixture(&mut document, building, groups, "independent-no-groups");
    let source = document.structural_configurator().current().unwrap();
    assert!(source.foundation_groups.is_empty());
    let request = ConfiguratorAnalysisRequest::WholeBuilding;
    let (plan, result) = analyze_once(source, &request);
    let ledger = assert_reaction_parity(
        "independent-no-groups",
        &document,
        source,
        &plan,
        &request,
        &result,
    )
    .unwrap();
    assert!(!ledger.reactions.is_empty());
    assert!(
        ledger
            .reactions
            .iter()
            .all(|reaction| reaction.foundation_group_id.is_none())
    );
}

#[test]
fn phase2_gate23_shadow_preserves_raw_common_group_demand_for_component_a() {
    let (building, _) = configured_fixture_input(FixtureKind::IndependentJoint).unwrap();
    let section_a = building.sections[0].id.clone();
    let section_ids: Vec<_> = building
        .sections
        .iter()
        .map(|section| section.id.clone())
        .collect();
    let group = common_group("37", section_ids);
    let group_id = group.foundation_id.clone();
    let raw_load_bytes = serde_json::to_vec(&group.input.load).unwrap();
    let mut document = Document::new("Gate 2.3 component retains common group demand").unwrap();
    commit_fixture(
        &mut document,
        building,
        vec![group],
        "component-common-group",
    );
    let source = document.structural_configurator().current().unwrap();
    let stored_group = source.foundation_groups.get(&group_id).unwrap();
    assert_eq!(
        serde_json::to_vec(&stored_group.input.load).unwrap(),
        raw_load_bytes
    );
    let request = ConfiguratorAnalysisRequest::ConnectedComponent {
        seed_section_id: section_a,
    };
    let (plan, result) = analyze_once(source, &request);
    assert_eq!(plan.scope.section_ids.len(), 1);
    let ledger = assert_reaction_parity(
        "component-common-group",
        &document,
        source,
        &plan,
        &request,
        &result,
    )
    .unwrap();
    assert!(!ledger.reactions.is_empty());
    assert!(
        ledger
            .reactions
            .iter()
            .all(|reaction| reaction.foundation_group_id.as_ref() == Some(&group_id))
    );
    assert_eq!(
        serde_json::to_vec(&stored_group.input.load).unwrap(),
        raw_load_bytes
    );
}

#[test]
fn phase2_gate23_shadow_preserves_long_canonical_foundation_group_id() {
    let (building, mut groups) = configured_fixture_input(FixtureKind::SteppedConnected).unwrap();
    assert!(
        building.foundation_assignments.is_empty(),
        "fixture has no authored per-support overrides"
    );
    let long_id_text = "9".repeat(4096);
    let long_id = foundation_core::FoundationId::new(long_id_text.as_str()).unwrap();
    groups[0].foundation_id = long_id.clone();
    groups[0].input.foundation_id = long_id.clone();
    let mut document = Document::new("Gate 2.3 long foundation identity").unwrap();
    commit_fixture(&mut document, building, groups, "long-foundation-id");
    let source = document.structural_configurator().current().unwrap();
    let request = ConfiguratorAnalysisRequest::WholeBuilding;
    let (plan, result) = analyze_once(source, &request);
    let ledger = assert_reaction_parity(
        "long-foundation-id",
        &document,
        source,
        &plan,
        &request,
        &result,
    )
    .unwrap();
    assert!(!ledger.reactions.is_empty());
    assert!(
        ledger
            .reactions
            .iter()
            .all(|reaction| reaction.foundation_group_id.as_ref() == Some(&long_id))
    );
    assert_eq!(
        ledger
            .reactions
            .iter()
            .filter(|reaction| reaction.section_owners.len() > 1)
            .count(),
        ledger
            .reactions
            .iter()
            .filter(|reaction| reaction.ownership == ConfiguredReactionOwnership::SharedUnallocated)
            .count()
    );
}

#[test]
fn phase2_gate23_shadow_matches_malformed_structural_result_errors() {
    let (building, groups) = configured_fixture_input(FixtureKind::SteppedConnected).unwrap();
    let mut document = Document::new("Gate 2.3 malformed structural results").unwrap();
    commit_fixture(&mut document, building, groups, "malformed-ledger-source");
    let source = document.structural_configurator().current().unwrap();
    let request = ConfiguratorAnalysisRequest::WholeBuilding;
    let (plan, result) = analyze_once(source, &request);

    let mut missing = result.clone();
    assert!(!missing.reactions.is_empty());
    missing.reactions.pop();
    assert!(
        assert_reaction_parity(
            "malformed-missing",
            &document,
            source,
            &plan,
            &request,
            &missing
        )
        .is_none()
    );

    let extra_node = result
        .nodes
        .iter()
        .find(|node| {
            result
                .reactions
                .iter()
                .all(|reaction| &reaction.node != &node.node)
        })
        .expect("fixture has non-support structural nodes");
    let mut extra = result.clone();
    extra.reactions.push(structural_core::StructuralReaction {
        node: extra_node.node.clone(),
        position_m: extra_node.position_m,
        restrained: [false; 6],
        force_moment: [0.0; 6],
    });
    assert!(
        assert_reaction_parity(
            "malformed-extra",
            &document,
            source,
            &plan,
            &request,
            &extra
        )
        .is_none()
    );

    let mut duplicate = result.clone();
    let repeated = duplicate.reactions[0].clone();
    duplicate.reactions.push(repeated);
    assert!(
        assert_reaction_parity(
            "malformed-duplicate",
            &document,
            source,
            &plan,
            &request,
            &duplicate
        )
        .is_none()
    );

    let mut wrong_position = result.clone();
    wrong_position.reactions[0].position_m[0] += 0.25;
    assert!(
        assert_reaction_parity(
            "malformed-position",
            &document,
            source,
            &plan,
            &request,
            &wrong_position
        )
        .is_none()
    );

    let mut wrong_fingerprint = result.clone();
    wrong_fingerprint.input_fingerprint.push('0');
    assert!(
        assert_reaction_parity(
            "malformed-fingerprint",
            &document,
            source,
            &plan,
            &request,
            &wrong_fingerprint
        )
        .is_none()
    );
}

#[test]
fn phase2_gate23_shadow_old_result_refuses_height_edit_then_fresh_result_matches() {
    let (mut building, groups) = configured_fixture_input(FixtureKind::SteppedConnected).unwrap();
    let mut document = Document::new("Gate 2.3 height-bound reaction ledger").unwrap();
    let first = commit_fixture(&mut document, building.clone(), groups.clone(), "height-v1");
    let request = ConfiguratorAnalysisRequest::WholeBuilding;
    let source_before = document.structural_configurator().current().unwrap();
    let (plan_before, result_before) = analyze_once(source_before, &request);
    assert_reaction_parity(
        "height-v1",
        &document,
        source_before,
        &plan_before,
        &request,
        &result_before,
    )
    .unwrap();
    assert_eq!(
        source_before.source_revision.operation_id,
        first.operation_ids[0]
    );

    let section_b = building.sections[1].id.clone();
    structural_configurator::set_section_eave(
        &mut building,
        section_b.as_str(),
        5.0,
        RoofHeightUpdate::PreserveRise,
    )
    .unwrap();
    let second = commit_fixture(&mut document, building, groups, "height-v2");
    assert_eq!(second.operation_ids, vec![OperationId(2)]);
    let source_after = document.structural_configurator().current().unwrap();
    assert_eq!(
        source_after.source_revision.operation_id,
        second.operation_ids[0]
    );
    let plan_after = configured_analysis_input(source_after, &request).unwrap();
    assert!(
        assert_reaction_parity(
            "height-old-result-refusal",
            &document,
            source_after,
            &plan_after,
            &request,
            &result_before
        )
        .is_none()
    );
    let (fresh_plan, fresh_result) = analyze_once(source_after, &request);
    assert_reaction_parity(
        "height-fresh-result",
        &document,
        source_after,
        &fresh_plan,
        &request,
        &fresh_result,
    )
    .unwrap();
    assert_ne!(
        plan_before.input.definition.structural_model,
        fresh_plan.input.definition.structural_model
    );
    assert_ne!(
        plan_before.input.input_fingerprint,
        fresh_plan.input.input_fingerprint
    );
    assert_eq!(
        fresh_plan.input.source_revision.operation_id,
        second.operation_ids[0]
    );
}
