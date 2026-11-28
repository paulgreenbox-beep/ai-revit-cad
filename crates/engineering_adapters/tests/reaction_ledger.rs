//! Source-bound reaction-ledger checks over one frozen synthetic archive.
//!
//! The fixture is an exact raw-JSON extraction of an existing Core snapshot;
//! this test never generates a graph or runs the structural solver. The
//! archive has only a whole A+B result, so no partial-result parity is claimed.

use engineering_adapters::configured_input::{
    CONFIG_COVERAGE_NAMESPACE, CONFIG_DOMAIN, CONFIG_SCHEME, CONFIG_SCOPE_NAMESPACE,
    ConfiguredNumericSource, DECLARATION_VERSION, ProjectionCandidate, ProjectionRequest,
    validate_candidate,
};
use engineering_adapters::reaction_ledger::{
    ConfiguredReactionEnvelope, ContextBindingView, FoundationGroupView, ReactionLedgerError,
    reaction_ledger,
};
use engineering_contracts::actions::ActionSide;
use engineering_contracts::reactions::SupportId;
use engineering_contracts::source_identity::{
    DocumentIdentity, DocumentSourceIdentity, EngineeringInputIdentity, FingerprintCoverage,
    FingerprintDeclaration, FingerprintKind, IdentityScope, LoadSourceIdentity,
};
use foundation_core::FoundationId;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use structural_configurator::{
    BuildingConfig, ConnectedAnalysisScope, DenseIdMap, GeneratedBuilding, SemanticId,
};
use structural_core::{AnalysisTarget, LoadCaseId, StructuralAnalysisResult, StructuralModel};

const SNAPSHOT_JSON: &str = include_str!("fixtures/reaction_baseline_snapshot.json");
const LEGACY_CONTEXT_REASON: &str = "legacy_archive_has_no_method_identity";

#[path = "reaction_ledger/available.rs"]
mod available;

struct FrozenFixture {
    raw: Value,
    config: BuildingConfig,
    generated: GeneratedBuilding,
    identity: EngineeringInputIdentity,
    scope: ConnectedAnalysisScope,
    dense_ids: DenseIdMap,
    model: StructuralModel,
    target: AnalysisTarget,
    result: StructuralAnalysisResult,
}

#[derive(Clone, Debug)]
struct OwnedGroup {
    id: FoundationId,
    members: BTreeSet<SemanticId>,
}

#[derive(Debug)]
struct ManualRow {
    support_id: String,
    owners: BTreeSet<String>,
    foundation_group_id: Option<String>,
    position_m: [f64; 3],
    force_moment: [f64; 6],
}

#[derive(Debug)]
struct ManualProjection {
    reactions: Vec<ManualRow>,
    exclusive_section_totals: BTreeMap<String, [f64; 6]>,
    shared_unallocated_total: [f64; 6],
    global_total: [f64; 6],
}

fn frozen_fixture() -> FrozenFixture {
    let raw: Value = serde_json::from_str(SNAPSHOT_JSON)
        .expect("the checked-in raw snapshot extraction parses as JSON");
    let source = &raw["source"];
    let config: BuildingConfig = serde_json::from_value(source["building"].clone())
        .expect("frozen source building deserializes");
    let generated: GeneratedBuilding = serde_json::from_value(source["generated"].clone())
        .expect("frozen generated source deserializes");
    let scope: ConnectedAnalysisScope =
        serde_json::from_value(raw["scope"].clone()).expect("frozen scope deserializes");
    let dense_ids: DenseIdMap =
        serde_json::from_value(raw["dense_ids"].clone()).expect("frozen dense map deserializes");
    let definition = &raw["structural"]["input"]["definition"];
    let model: StructuralModel = serde_json::from_value(definition["structural_model"].clone())
        .expect("frozen structural model deserializes");
    let target: AnalysisTarget = serde_json::from_value(definition["analysis_target"].clone())
        .expect("frozen target deserializes");
    let result: StructuralAnalysisResult =
        serde_json::from_value(raw["structural"]["structural_result"].clone())
            .expect("frozen structural result deserializes");

    let source_revision = &source["source_revision"];
    let document = DocumentIdentity::try_new(parse_uuid(
        source_revision["document_uuid"]
            .as_str()
            .expect("archived document UUID is text"),
    ))
    .expect("archived document identity is nonzero");
    let operation = source_revision["operation_id"]
        .as_str()
        .expect("archived source operation is text")
        .parse::<u64>()
        .expect("archived source operation is an integer");
    let document_source =
        DocumentSourceIdentity::try_with_unknown_revision(document, Some(operation))
            .expect("keep the archived revision unknown and retain its operation ID");
    let scope_identity = IdentityScope::try_new(CONFIG_SCOPE_NAMESPACE, config.id.as_str())
        .expect("source scope identity is valid");
    let coverage_source =
        LoadSourceIdentity::try_new(CONFIG_COVERAGE_NAMESPACE, config.id.as_str())
            .expect("source coverage identity is valid");
    let coverage = FingerprintCoverage::try_declared_sources(vec![coverage_source])
        .expect("the archive declares exactly one canonical config source");
    let config_digest = decode_sha256(&generated.config_fingerprint);
    let fingerprint = FingerprintDeclaration::try_new(
        FingerprintKind::Input,
        "sha256",
        CONFIG_SCHEME,
        CONFIG_DOMAIN,
        DECLARATION_VERSION,
        config_digest.len(),
        config_digest.to_vec(),
        coverage,
    )
    .expect("config fingerprint declaration is typed");
    let identity = EngineeringInputIdentity::try_new(document_source, scope_identity, fingerprint)
        .expect("source-bound input identity is typed");

    assert_eq!(raw["request"]["scope"].as_str(), Some("WHOLE_BUILDING"));
    assert_eq!(scope.section_ids.len(), 2);
    assert_eq!(result.reactions.len(), 9);
    assert_eq!(result.target, target);

    FrozenFixture {
        raw,
        config,
        generated,
        identity,
        scope,
        dense_ids,
        model,
        target,
        result,
    }
}

fn parse_uuid(text: &str) -> [u8; 16] {
    let hex: Vec<_> = text.bytes().filter(|byte| *byte != b'-').collect();
    assert_eq!(hex.len(), 32, "UUID has 32 hex digits");
    let mut output = [0_u8; 16];
    for (index, pair) in hex.chunks_exact(2).enumerate() {
        output[index] = (hex_nibble(pair[0]) << 4) | hex_nibble(pair[1]);
    }
    output
}

fn decode_sha256(text: &str) -> [u8; 32] {
    assert_eq!(text.len(), 64, "config fingerprint is SHA-256 hex");
    let mut output = [0_u8; 32];
    for (index, pair) in text.as_bytes().chunks_exact(2).enumerate() {
        output[index] = (hex_nibble(pair[0]) << 4) | hex_nibble(pair[1]);
    }
    output
}

fn hex_nibble(value: u8) -> u8 {
    match value {
        b'0'..=b'9' => value - b'0',
        b'a'..=b'f' => value - b'a' + 10,
        b'A'..=b'F' => value - b'A' + 10,
        _ => panic!("non-hex character in archived identity"),
    }
}

fn numeric_envelope(
    fixture: &FrozenFixture,
) -> engineering_adapters::configured_input::NumericInputEnvelope<'_> {
    let source =
        ConfiguredNumericSource::try_new(&fixture.config, &fixture.generated, &fixture.identity)
            .expect("frozen source has the declared config binding");
    validate_candidate(
        source,
        ProjectionRequest::WholeBuilding,
        ProjectionCandidate {
            scope: fixture.scope.clone(),
            dense_ids: fixture.dense_ids.clone(),
            model: fixture.model.clone(),
            target: fixture.target,
        },
    )
    .expect("the archived complete whole-building payload matches its source")
}

fn foundation_groups(fixture: &FrozenFixture) -> Vec<OwnedGroup> {
    fixture.raw["source"]["foundation_groups"]
        .as_object()
        .expect("frozen source groups are a map")
        .values()
        .map(|group| {
            let id = FoundationId::new(
                group["foundation_id"]
                    .as_str()
                    .expect("foundation ID is text"),
            )
            .expect("archived positive decimal foundation ID is valid");
            let members = group["member_section_ids"]
                .as_array()
                .expect("foundation section roster is an array")
                .iter()
                .map(|owner| semantic(owner.as_str().expect("section ID is text")))
                .collect();
            OwnedGroup { id, members }
        })
        .collect()
}

fn group(id: &str, members: &[&str]) -> OwnedGroup {
    OwnedGroup {
        id: FoundationId::new(id).expect("synthetic test group ID is positive decimal"),
        members: members.iter().map(|member| semantic(member)).collect(),
    }
}

fn semantic(value: &str) -> SemanticId {
    SemanticId::new(value).expect("fixture section and node IDs are valid")
}

fn group_views(groups: &[OwnedGroup]) -> Vec<FoundationGroupView<'_>> {
    groups
        .iter()
        .map(|group| FoundationGroupView {
            foundation_id: &group.id,
            member_section_ids: &group.members,
        })
        .collect()
}

fn run_ledger(
    fixture: &FrozenFixture,
    result: &StructuralAnalysisResult,
    groups: &[OwnedGroup],
) -> Result<ConfiguredReactionEnvelope, ReactionLedgerError> {
    let numeric = numeric_envelope(fixture);
    let views = group_views(groups);
    reaction_ledger(
        &numeric,
        result,
        &views,
        ContextBindingView::Unavailable(LEGACY_CONTEXT_REASON),
    )
}

/// Independent six-component oracle with the legacy left-to-right expression
/// grouping and original solver reaction iteration order.
fn manual_projection(fixture: &FrozenFixture, groups: &[OwnedGroup]) -> ManualProjection {
    let reverse: BTreeMap<u64, &SemanticId> = fixture
        .dense_ids
        .nodes
        .iter()
        .map(|(semantic, dense)| (*dense, semantic))
        .collect();
    let mut expected = ManualProjection {
        reactions: Vec::new(),
        exclusive_section_totals: BTreeMap::new(),
        shared_unallocated_total: [0.0; 6],
        global_total: [0.0; 6],
    };

    for raw in &fixture.result.reactions {
        let semantic = reverse
            .get(&raw.node.get())
            .expect("every archived reaction has a global semantic support");
        let source_node = fixture
            .generated
            .nodes
            .get(*semantic)
            .expect("semantic reaction support exists in source graph");
        let total = manual_origin_moment(raw.position_m, raw.force_moment);
        add_six(&mut expected.global_total, total);
        if source_node.owners.len() == 1 {
            let owner = source_node
                .owners
                .iter()
                .next()
                .expect("exclusive support has its owner")
                .as_str()
                .to_owned();
            add_six(
                expected
                    .exclusive_section_totals
                    .entry(owner)
                    .or_insert([0.0; 6]),
                total,
            );
        } else {
            add_six(&mut expected.shared_unallocated_total, total);
        }
        let group = groups
            .iter()
            .find(|group| source_node.owners.is_subset(&group.members));
        expected.reactions.push(ManualRow {
            support_id: semantic.as_str().to_owned(),
            owners: source_node
                .owners
                .iter()
                .map(|owner| owner.as_str().to_owned())
                .collect(),
            foundation_group_id: group.map(|group| group.id.as_str().to_owned()),
            position_m: raw.position_m,
            force_moment: raw.force_moment,
        });
    }
    expected
        .reactions
        .sort_by(|left, right| left.support_id.cmp(&right.support_id));
    expected
}

fn manual_origin_moment([x, y, z]: [f64; 3], force: [f64; 6]) -> [f64; 6] {
    let mx_after_y_fz = force[3] + y * force[2];
    let mx = mx_after_y_fz - z * force[1];
    let my_after_z_fx = force[4] + z * force[0];
    let my = my_after_z_fx - x * force[2];
    let mz_after_x_fy = force[5] + x * force[1];
    let mz = mz_after_x_fy - y * force[0];
    [force[0], force[1], force[2], mx, my, mz]
}

fn add_six(total: &mut [f64; 6], value: [f64; 6]) {
    for (sum, component) in total.iter_mut().zip(value) {
        *sum += component;
    }
}

fn assert_projection(actual: &ConfiguredReactionEnvelope, expected: &ManualProjection) {
    let projection = actual.legacy_projection();
    assert_eq!(projection.reactions.len(), expected.reactions.len());
    for (actual, expected) in projection.reactions.iter().zip(&expected.reactions) {
        assert_eq!(actual.support_node_id.as_str(), expected.support_id);
        assert_eq!(owner_strings(&actual.section_owners), expected.owners);
        assert_eq!(
            actual.foundation_group_id.as_ref().map(|id| id.as_str()),
            expected.foundation_group_id.as_deref()
        );
        assert_array_bits(actual.position_m, expected.position_m);
        assert_array_bits(actual.force_moment, expected.force_moment);
    }
    assert_eq!(
        projection.exclusive_section_totals.len(),
        expected.exclusive_section_totals.len()
    );
    for (owner, totals) in &projection.exclusive_section_totals {
        assert_array_bits(*totals, expected.exclusive_section_totals[owner.as_str()]);
    }
    assert_array_bits(
        projection.shared_unallocated_total,
        expected.shared_unallocated_total,
    );
    assert_array_bits(projection.global_total, expected.global_total);
}

fn assert_matches_frozen_core_ledger(actual: &ConfiguredReactionEnvelope, raw: &Value) {
    let frozen = &raw["reactions"];
    let projection = actual.legacy_projection();
    let frozen_rows = frozen["reactions"]
        .as_array()
        .expect("frozen reaction rows");
    assert_eq!(projection.reactions.len(), frozen_rows.len());
    for (actual, expected) in projection.reactions.iter().zip(frozen_rows) {
        assert_eq!(
            actual.support_node_id.as_str(),
            expected["support_node_id"]
                .as_str()
                .expect("support ID text")
        );
        let frozen_owners: BTreeSet<_> = expected["section_owners"]
            .as_array()
            .expect("frozen row owners")
            .iter()
            .map(|owner| owner.as_str().expect("frozen owner text").to_owned())
            .collect();
        assert_eq!(owner_strings(&actual.section_owners), frozen_owners);
        assert_eq!(
            actual.foundation_group_id.as_ref().map(|id| id.as_str()),
            expected["foundation_group_id"].as_str()
        );
        let ownership = if frozen_owners.len() == 1 {
            "EXCLUSIVE"
        } else {
            "SHARED_UNALLOCATED"
        };
        assert_eq!(expected["ownership"]["ownership"].as_str(), Some(ownership));
        assert_array_bits(actual.position_m, json_array::<3>(&expected["position_m"]));
        assert_array_bits(
            actual.force_moment,
            json_array::<6>(&expected["force_moment"]),
        );
    }
    let frozen_exclusive = frozen["exclusive_section_totals"]
        .as_object()
        .expect("frozen exclusive totals");
    assert_eq!(
        projection.exclusive_section_totals.len(),
        frozen_exclusive.len()
    );
    for (owner, totals) in &projection.exclusive_section_totals {
        assert_array_bits(*totals, json_array::<6>(&frozen_exclusive[owner.as_str()]));
    }
    assert_array_bits(
        projection.shared_unallocated_total,
        json_array::<6>(&frozen["shared_unallocated_total"]),
    );
    assert_array_bits(
        projection.global_total,
        json_array::<6>(&frozen["global_total"]),
    );
}

fn assert_typed_actions(
    fixture: &FrozenFixture,
    actual: &ConfiguredReactionEnvelope,
    groups: &[OwnedGroup],
) {
    let reverse: BTreeMap<u64, &SemanticId> = fixture
        .dense_ids
        .nodes
        .iter()
        .map(|(semantic, dense)| (*dense, semantic))
        .collect();
    assert_eq!(
        actual.typed_reactions().len(),
        fixture.result.reactions.len()
    );
    let typed: BTreeMap<_, _> = actual
        .typed_reactions()
        .iter()
        .map(|reaction| (reaction.support_id().as_str(), reaction))
        .collect();
    let identity_axes = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

    for raw in &fixture.result.reactions {
        let semantic = reverse[&raw.node.get()];
        let id = semantic.as_str();
        let source_node = &fixture.generated.nodes[semantic];
        let actual = typed[id];
        let action = actual.action();
        assert_eq!(action.side(), ActionSide::SupportOnStructure);
        assert_eq!(action.interface().structure(), fixture.config.id.as_str());
        assert_eq!(action.interface().support(), id);
        let expected_group = groups
            .iter()
            .find(|group| source_node.owners.is_subset(&group.members));
        assert_eq!(
            action
                .interface()
                .foundation()
                .map(|foundation| foundation.as_str()),
            expected_group.map(|group| group.id.as_str())
        );
        assert_eq!(action.frame().id().get(), "ai-revit:global-rh-z-up");
        assert_eq!(action.frame().anchor().get(), "ai-revit:global-rh-z-up");
        assert_eq!(action.frame().origin_m(), Some([0.0; 3]));
        assert_eq!(action.frame().axes(), identity_axes);
        assert_eq!(action.application_point(), action.moment_reference());
        assert_eq!(action.application_point().frame(), action.frame());
        assert_eq!(action.moment_reference().frame(), action.frame());
        assert_array_bits(action.application_point().coordinates_m(), raw.position_m);
        assert_array_bits(action.moment_reference().coordinates_m(), raw.position_m);
        assert_array_bits(
            action.force().components_kn(),
            [
                raw.force_moment[0],
                raw.force_moment[1],
                raw.force_moment[2],
            ],
        );
        assert_array_bits(
            action.moment().components_knm(),
            [
                raw.force_moment[3],
                raw.force_moment[4],
                raw.force_moment[5],
            ],
        );
        assert_eq!(
            action.source().namespace(),
            "structural_configurator.support-reaction"
        );
        assert_eq!(action.source().key(), format!("configured-support:{id}"));

        let owners = actual.ownership();
        assert_eq!(owners.is_shared(), source_node.owners.len() > 1);
        assert_eq!(
            owners
                .owners()
                .iter()
                .map(|owner| owner.as_str().to_owned())
                .collect::<Vec<_>>(),
            source_node
                .owners
                .iter()
                .map(|owner| owner.as_str().to_owned())
                .collect::<Vec<_>>()
        );
    }
}

fn assert_array_bits<const N: usize>(actual: [f64; N], expected: [f64; N]) {
    for (index, (actual, expected)) in actual.into_iter().zip(expected).enumerate() {
        assert_eq!(
            actual.to_bits(),
            expected.to_bits(),
            "binary64 component {index} differs: {actual:?} versus {expected:?}"
        );
    }
}

fn json_array<const N: usize>(value: &Value) -> [f64; N] {
    let values: Vec<f64> = value
        .as_array()
        .expect("frozen numeric value is an array")
        .iter()
        .map(|component| component.as_f64().expect("frozen component is numeric"))
        .collect();
    assert_eq!(
        values.len(),
        N,
        "frozen numeric array has the expected length"
    );
    values
        .try_into()
        .unwrap_or_else(|_| unreachable!("array length was checked above"))
}

fn owner_strings(owners: &BTreeSet<SemanticId>) -> BTreeSet<String> {
    owners
        .iter()
        .map(|owner| owner.as_str().to_owned())
        .collect()
}

fn assert_context_unavailable(envelope: &ConfiguredReactionEnvelope) {
    assert_eq!(envelope.context_unavailable(), Some(LEGACY_CONTEXT_REASON));
    assert!(envelope.contract_records().is_none());
    match envelope.checked_ready() {
        Err(ReactionLedgerError::ContextUnavailable(reason)) => {
            assert_eq!(reason, LEGACY_CONTEXT_REASON)
        }
        Err(error) => panic!("expected unavailable legacy context, got {error:?}"),
        Ok(_) => panic!("unavailable legacy context cannot be checked ready"),
    }
}

fn assert_routes_for_group(envelope: &ConfiguredReactionEnvelope, group_id: &str, owners: &[&str]) {
    assert_eq!(envelope.routes().len(), envelope.expected_supports().len());
    let expected_owners: Vec<_> = owners.iter().map(|owner| owner.to_string()).collect();
    let routed: BTreeSet<_> = envelope
        .routes()
        .iter()
        .map(|route| {
            assert_eq!(route.group_id().as_str(), group_id);
            assert_eq!(route.target_foundation().as_str(), group_id);
            assert_eq!(
                route
                    .group_owners()
                    .iter()
                    .map(|owner| owner.as_str().to_owned())
                    .collect::<Vec<_>>(),
                expected_owners
            );
            route.support_id().as_str().to_owned()
        })
        .collect();
    let expected: BTreeSet<_> = envelope
        .expected_supports()
        .iter()
        .map(|support| support.as_str().to_owned())
        .collect();
    assert_eq!(routed, expected);
}

#[test]
fn frozen_whole_building_ledger_matches_core_and_manual_six_component_oracle() {
    let fixture = frozen_fixture();
    let groups = foundation_groups(&fixture);
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].id.as_str(), "1");
    assert_eq!(
        owner_strings(&groups[0].members),
        BTreeSet::from([String::from("A"), String::from("B")])
    );

    let envelope = run_ledger(&fixture, &fixture.result, &groups)
        .expect("bound whole-building result produces a raw legacy projection");
    let independent = manual_projection(&fixture, &groups);
    assert_projection(&envelope, &independent);
    assert_matches_frozen_core_ledger(&envelope, &fixture.raw);
    assert_typed_actions(&fixture, &envelope, &groups);
    assert_context_unavailable(&envelope);

    assert_eq!(envelope.expected_supports().len(), 9);
    let expected_supports = envelope.expected_supports().clone();
    let typed_supports: BTreeSet<_> = envelope
        .typed_reactions()
        .iter()
        .map(|reaction| SupportId::try_new(reaction.support_id().as_str()).unwrap())
        .collect();
    assert_eq!(expected_supports, typed_supports);
    assert_routes_for_group(&envelope, "1", &["A", "B"]);
    assert_eq!(envelope.group_coverage().len(), 1);
    let coverage = &envelope.group_coverage()[0];
    assert_eq!(coverage.foundation_id().as_str(), "1");
    assert!(coverage.intersects_selected_scope());
    assert!(coverage.complete_selected_scope());
    assert_eq!(coverage.expected_supports(), &expected_supports);
}

#[test]
fn absent_group_metadata_keeps_all_raw_reactions_and_does_not_mean_zero() {
    let fixture = frozen_fixture();
    let envelope = run_ledger(&fixture, &fixture.result, &[])
        .expect("complete raw reactions remain available without group declarations");
    let independent = manual_projection(&fixture, &[]);
    assert_projection(&envelope, &independent);
    assert_context_unavailable(&envelope);
    assert_eq!(envelope.group_coverage().len(), 0);
    assert_eq!(envelope.routes().len(), 0);
    assert_eq!(envelope.typed_reactions().len(), 9);
    assert!(
        envelope
            .legacy_projection()
            .global_total
            .iter()
            .any(|value| *value != 0.0)
    );
    assert_typed_actions(&fixture, &envelope, &[]);
    assert!(
        envelope.typed_reactions().iter().all(|reaction| reaction
            .action()
            .interface()
            .foundation()
            .is_none())
    );
}

#[test]
fn split_group_views_route_exclusive_supports_once_and_leave_shared_actions_single() {
    let fixture = frozen_fixture();
    // Synthetic caller-view variant over the same frozen whole A+B result.
    let groups = vec![group("11", &["A"]), group("22", &["B"])];
    let envelope = run_ledger(&fixture, &fixture.result, &groups)
        .expect("disjoint complete group views are internally consistent");
    assert_projection(&envelope, &manual_projection(&fixture, &groups));
    assert_typed_actions(&fixture, &envelope, &groups);
    assert_context_unavailable(&envelope);
    assert_eq!(envelope.routes().len(), 6);
    assert_eq!(envelope.typed_reactions().len(), 9);

    let mut routed_ids = BTreeSet::new();
    for route in envelope.routes() {
        let support = route.support_id().as_str();
        assert!(routed_ids.insert(support.to_owned()));
        assert!(matches!(route.group_id().as_str(), "11" | "22"));
        assert_eq!(
            route.group_id().as_str(),
            route.target_foundation().as_str()
        );
    }
    let shared: Vec<_> = envelope
        .typed_reactions()
        .iter()
        .filter(|reaction| reaction.ownership().is_shared())
        .collect();
    assert_eq!(shared.len(), 3);
    assert!(shared.iter().all(|reaction| {
        reaction.action().interface().foundation().is_none()
            && !routed_ids.contains(reaction.support_id().as_str())
    }));
    assert_eq!(envelope.group_coverage().len(), 2);
    assert!(
        envelope
            .group_coverage()
            .iter()
            .all(|coverage| coverage.complete_selected_scope()
                && coverage.expected_supports().len() == 6)
    );
}

#[test]
fn long_legacy_group_identity_is_retained_in_projection_action_and_routes() {
    let fixture = frozen_fixture();
    let long_id = "7".repeat(1025);
    let groups = vec![group(&long_id, &["A", "B"])];
    let envelope = run_ledger(&fixture, &fixture.result, &groups)
        .expect("canonical decimal identity is preserved without generic text truncation");
    assert_projection(&envelope, &manual_projection(&fixture, &groups));
    assert_typed_actions(&fixture, &envelope, &groups);
    assert_routes_for_group(&envelope, &long_id, &["A", "B"]);
    assert!(
        envelope
            .legacy_projection()
            .reactions
            .iter()
            .all(|reaction| reaction.foundation_group_id.as_ref().unwrap().as_str() == long_id)
    );
    assert!(
        envelope.typed_reactions().iter().all(|reaction| reaction
            .action()
            .interface()
            .foundation()
            .unwrap()
            .as_str()
            == long_id)
    );
}

fn assert_binding(error: ReactionLedgerError, field: &str) {
    match error {
        ReactionLedgerError::Binding { field: actual, .. } => assert_eq!(actual, field),
        other => panic!("expected binding refusal for {field}, got {other:?}"),
    }
}

#[test]
fn malformed_group_rosters_fail_closed_before_any_group_assignment() {
    let fixture = frozen_fixture();
    let result = &fixture.result;

    let duplicate_id = vec![group("12", &["A"]), group("12", &["B"])];
    assert_binding(
        run_ledger(&fixture, result, &duplicate_id).unwrap_err(),
        "groups",
    );

    let overlap = vec![group("12", &["A"]), group("13", &["A", "B"])];
    assert_binding(
        run_ledger(&fixture, result, &overlap).unwrap_err(),
        "groups.owners",
    );

    let empty = vec![group("12", &[])];
    assert_binding(
        run_ledger(&fixture, result, &empty).unwrap_err(),
        "groups.owners",
    );

    let unknown = vec![group("12", &["X"])];
    assert_binding(
        run_ledger(&fixture, result, &unknown).unwrap_err(),
        "groups.owners",
    );
}

#[test]
fn group_count_budget_is_checked_before_duplicate_identity_validation() {
    let fixture = frozen_fixture();
    let repeated = group("12", &["A"]);
    let groups = vec![repeated; 65];
    match run_ledger(&fixture, &fixture.result, &groups).unwrap_err() {
        ReactionLedgerError::Resource { field, reason } => {
            assert_eq!(field, "groups");
            assert_eq!(reason, "item_limit_exceeded");
        }
        other => panic!("expected bounded group-count refusal, got {other:?}"),
    }
}

fn assert_structural(error: ReactionLedgerError) {
    assert!(
        matches!(error, ReactionLedgerError::Structural(_)),
        "expected existing Structural result-binding refusal, got {error:?}"
    );
}

#[test]
fn tampered_archived_results_are_refused_by_existing_structural_binding() {
    let fixture = frozen_fixture();

    let mut missing = fixture.result.clone();
    missing.reactions.pop();
    assert_structural(run_ledger(&fixture, &missing, &[]).unwrap_err());

    let mut extra = fixture.result.clone();
    extra.reactions.push(extra.reactions[0].clone());
    assert_structural(run_ledger(&fixture, &extra, &[]).unwrap_err());

    let mut duplicate_support = fixture.result.clone();
    duplicate_support.reactions[1] = duplicate_support.reactions[0].clone();
    assert_structural(run_ledger(&fixture, &duplicate_support, &[]).unwrap_err());

    let mut wrong_position = fixture.result.clone();
    wrong_position.reactions[0].position_m[0] += 0.125;
    assert_structural(run_ledger(&fixture, &wrong_position, &[]).unwrap_err());

    let mut wrong_target = fixture.result.clone();
    wrong_target.target = AnalysisTarget::Case(LoadCaseId::new(2).expect("positive test case ID"));
    assert_structural(run_ledger(&fixture, &wrong_target, &[]).unwrap_err());

    let mut stale_fingerprint = fixture.result.clone();
    stale_fingerprint.input_fingerprint = "stale-archived-result".into();
    assert_structural(run_ledger(&fixture, &stale_fingerprint, &[]).unwrap_err());
}
