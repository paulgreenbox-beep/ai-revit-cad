//! Explicitly synthetic additional method metadata, never an archival upgrade.
use super::*;
use engineering_adapters::reaction_ledger::ProducerDeclarationView;
use engineering_contracts::method_identity::MethodIdentity;
use engineering_contracts::reactions::{ReactionAnalysisContext, ReactionTarget};
use engineering_contracts::source_identity::{
    EngineeringRequestIdentity, EngineeringResultIdentity, EngineeringSourceIdentity, SolverVersion,
};
use sha2::{Digest, Sha256};

fn actual_producer(fixture: &FrozenFixture) -> ProducerDeclarationView<'_> {
    let raw = &fixture.raw["structural"]["producer"];
    ProducerDeclarationView {
        source_manifest_sha256: raw["source_manifest_sha256"].as_str().unwrap(),
        executable_sha256: raw["executable_sha256"].as_str(),
        solver_version: raw["solver_version"].as_str().unwrap(),
    }
}

fn hex32(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn actual_digests(
    fixture: &FrozenFixture,
    numeric: &engineering_adapters::configured_input::NumericInputEnvelope<'_>,
) -> (String, String) {
    // The retained Core request JSON is independent of the adapter's pure
    // request-descriptor construction. Tuple order is the approved Core scheme.
    let request_bytes = serde_json::to_vec(&(
        &fixture.raw["request"],
        numeric.scope(),
        numeric.target(),
        numeric.structural_input_fingerprint(),
    ))
    .unwrap();
    let result_bytes = serde_json::to_vec(&fixture.result).unwrap();
    (
        hex32(&Sha256::digest(request_bytes)),
        hex32(&Sha256::digest(result_bytes)),
    )
}

fn declaration(
    kind: FingerprintKind,
    scheme: &str,
    domain: &str,
    coverage_namespace: &str,
    hex: &str,
) -> FingerprintDeclaration {
    FingerprintDeclaration::try_new(
        kind,
        "sha256",
        scheme,
        domain,
        1,
        32,
        decode_sha256(hex).to_vec(),
        FingerprintCoverage::try_declared_sources(vec![
            LoadSourceIdentity::try_new(coverage_namespace, hex).unwrap(),
        ])
        .unwrap(),
    )
    .unwrap()
}

/// The archive has no method identity. This explicitly synthetic declaration
/// tests metadata binding and never asserts which method produced the archive.
fn synthetic_context(
    fixture: &FrozenFixture,
    numeric: &engineering_adapters::configured_input::NumericInputEnvelope<'_>,
    request_hex: &str,
    result_hex: &str,
    producer_coverage: FingerprintCoverage,
) -> ReactionAnalysisContext {
    let producer = actual_producer(fixture);
    let producer_source = EngineeringSourceIdentity::try_new(
        IdentityScope::try_new("synthetic-test.producer", "frozen-numeric-fixture").unwrap(),
        Some(
            FingerprintDeclaration::try_new(
                FingerprintKind::Source,
                "sha256",
                "synthetic-test.actual-source-manifest.sha256",
                "synthetic-test-producer-evidence",
                1,
                32,
                decode_sha256(producer.source_manifest_sha256).to_vec(),
                producer_coverage,
            )
            .unwrap(),
        ),
        Some(SolverVersion::try_new(producer.solver_version).unwrap()),
        producer.executable_sha256.map(|hex| {
            FingerprintDeclaration::try_new(
                FingerprintKind::Executable,
                "sha256",
                "synthetic-test.actual-executable.sha256",
                "synthetic-test-executable-evidence",
                1,
                32,
                decode_sha256(hex).to_vec(),
                FingerprintCoverage::unknown(),
            )
            .unwrap()
        }),
    )
    .unwrap();
    let input_hex = numeric.structural_input_fingerprint();
    let input = EngineeringInputIdentity::try_new(
        numeric.config_source_identity().document_source(),
        IdentityScope::try_new("ai-revit.structural.input", input_hex).unwrap(),
        declaration(
            FingerprintKind::Input,
            "structural_core.input_fingerprint",
            "structural-model-and-target",
            "structural_core.input",
            input_hex,
        ),
    )
    .unwrap();
    let request = EngineeringRequestIdentity::try_new(
        input,
        IdentityScope::try_new("ai-revit.configured.request", request_hex).unwrap(),
        MethodIdentity::try_new(
            "synthetic-reaction-context-test",
            "synthetic-test-v1",
            Some("Extra synthetic test metadata; not the archived method identity".into()),
            None,
        )
        .unwrap(),
        Some(declaration(
            FingerprintKind::Request,
            "ai-revit.configured.request.json-sha256",
            "configured-analysis-request",
            "ai-revit.configured.request",
            request_hex,
        )),
    )
    .unwrap();
    let result = EngineeringResultIdentity::try_new(
        request.clone(),
        declaration(
            FingerprintKind::Result,
            "ai-revit.structural.result.json-sha256",
            "structural-analysis-result",
            "structural_core.result",
            result_hex,
        ),
        Some(producer_source.clone()),
    )
    .unwrap();
    let target = match numeric.target() {
        AnalysisTarget::Case(id) => ReactionTarget::Case(
            engineering_contracts::loads::LoadCaseId::try_new(id.get().to_string()).unwrap(),
        ),
        AnalysisTarget::Combination(id) => ReactionTarget::Combination(
            engineering_contracts::loads::CombinationId::try_new(id.get().to_string()).unwrap(),
        ),
    };
    ReactionAnalysisContext::try_new(producer_source, request, result, target).unwrap()
}

#[test]
fn synthetic_available_context_binds_actual_payloads_and_whole_roster() {
    let fixture = frozen_fixture();
    let numeric = numeric_envelope(&fixture);
    let groups = foundation_groups(&fixture);
    let views = group_views(&groups);
    let (request_hex, result_hex) = actual_digests(&fixture, &numeric);
    let context = synthetic_context(
        &fixture,
        &numeric,
        &request_hex,
        &result_hex,
        FingerprintCoverage::unknown(),
    );
    let ledger = reaction_ledger(
        &numeric,
        &fixture.result,
        &views,
        ContextBindingView::Available {
            context: &context,
            request_sha256: &request_hex,
            result_sha256: &result_hex,
            producer: actual_producer(&fixture),
            request: ProjectionRequest::WholeBuilding,
        },
    )
    .unwrap();
    assert_eq!(ledger.context_unavailable(), None);
    assert_eq!(ledger.contract_records().unwrap().len(), 9);
    assert_eq!(ledger.checked_ready().unwrap().expected_supports().len(), 9);
    assert_matches_frozen_core_ledger(&ledger, &fixture.raw);
    assert_typed_actions(&fixture, &ledger, &groups);
    assert!(
        fixture.raw["structural"]["producer"]
            .get("method_id")
            .is_none()
    );
}

#[test]
fn self_consistent_wrong_digests_do_not_bind_actual_request_or_result() {
    let fixture = frozen_fixture();
    let numeric = numeric_envelope(&fixture);
    let groups = foundation_groups(&fixture);
    let views = group_views(&groups);
    let (request_hex, result_hex) = actual_digests(&fixture, &numeric);
    let mut changed = decode_sha256(&result_hex);
    changed[0] ^= 1;
    let wrong_result = hex32(&changed);
    let context = synthetic_context(
        &fixture,
        &numeric,
        &request_hex,
        &wrong_result,
        FingerprintCoverage::unknown(),
    );
    let error = reaction_ledger(
        &numeric,
        &fixture.result,
        &views,
        ContextBindingView::Available {
            context: &context,
            request_sha256: &request_hex,
            result_sha256: &wrong_result,
            producer: actual_producer(&fixture),
            request: ProjectionRequest::WholeBuilding,
        },
    )
    .unwrap_err();
    assert_binding(error, "context.result");

    let mut changed = decode_sha256(&request_hex);
    changed[0] ^= 1;
    let wrong_request = hex32(&changed);
    let context = synthetic_context(
        &fixture,
        &numeric,
        &wrong_request,
        &result_hex,
        FingerprintCoverage::unknown(),
    );
    let error = reaction_ledger(
        &numeric,
        &fixture.result,
        &views,
        ContextBindingView::Available {
            context: &context,
            request_sha256: &wrong_request,
            result_sha256: &result_hex,
            producer: actual_producer(&fixture),
            request: ProjectionRequest::WholeBuilding,
        },
    )
    .unwrap_err();
    assert_binding(error, "context.request");
}

#[test]
fn producer_evidence_is_checked_against_independent_literal_view() {
    let fixture = frozen_fixture();
    let numeric = numeric_envelope(&fixture);
    let groups = foundation_groups(&fixture);
    let views = group_views(&groups);
    let (request_hex, result_hex) = actual_digests(&fixture, &numeric);
    let context = synthetic_context(
        &fixture,
        &numeric,
        &request_hex,
        &result_hex,
        FingerprintCoverage::unknown(),
    );
    let mut wrong = actual_producer(&fixture);
    wrong.solver_version = "synthetic-wrong-producer-version";
    assert_binding(
        reaction_ledger(
            &numeric,
            &fixture.result,
            &views,
            ContextBindingView::Available {
                context: &context,
                request_sha256: &request_hex,
                result_sha256: &result_hex,
                producer: wrong,
                request: ProjectionRequest::WholeBuilding,
            },
        )
        .unwrap_err(),
        "context.producer",
    );
    let mut wrong = actual_producer(&fixture);
    let alternate_hex = "1".repeat(64);
    wrong.executable_sha256 = if wrong.executable_sha256.is_some() {
        None
    } else {
        Some(&alternate_hex)
    };
    assert_binding(
        reaction_ledger(
            &numeric,
            &fixture.result,
            &views,
            ContextBindingView::Available {
                context: &context,
                request_sha256: &request_hex,
                result_sha256: &result_hex,
                producer: wrong,
                request: ProjectionRequest::WholeBuilding,
            },
        )
        .unwrap_err(),
        "context.producer",
    );
}

#[test]
fn rich_copy_budget_does_not_refuse_unavailable_raw_output() {
    let fixture = frozen_fixture();
    let numeric = numeric_envelope(&fixture);
    let groups = foundation_groups(&fixture);
    let views = group_views(&groups);
    let (request_hex, result_hex) = actual_digests(&fixture, &numeric);
    let prefix = "x".repeat(4090);
    let sources = (0..300)
        .map(|index| {
            LoadSourceIdentity::try_new(
                "synthetic.producer.coverage",
                format!("{prefix}-{index:04}"),
            )
            .unwrap()
        })
        .collect();
    let context = synthetic_context(
        &fixture,
        &numeric,
        &request_hex,
        &result_hex,
        FingerprintCoverage::try_declared_sources(sources).unwrap(),
    );
    match reaction_ledger(
        &numeric,
        &fixture.result,
        &views,
        ContextBindingView::Available {
            context: &context,
            request_sha256: &request_hex,
            result_sha256: &result_hex,
            producer: actual_producer(&fixture),
            request: ProjectionRequest::WholeBuilding,
        },
    )
    .unwrap_err()
    {
        ReactionLedgerError::Resource {
            field: "context.record_copies",
            ..
        } => {}
        error => panic!("expected rich context copy budget, got {error:?}"),
    }
    let raw = reaction_ledger(
        &numeric,
        &fixture.result,
        &views,
        ContextBindingView::Unavailable(LEGACY_CONTEXT_REASON),
    )
    .unwrap();
    assert_eq!(raw.typed_reactions().len(), 9);
    assert_context_unavailable(&raw);
    assert_matches_frozen_core_ledger(&raw, &fixture.raw);
}

#[test]
fn actual_partial_component_with_available_context_cannot_check_whole_ab_group() {
    // Root captured this actual A-only solver result. No result field is
    // synthesized or edited, and no generator/solver runs in this test.
    let capture: Value =
        serde_json::from_str(include_str!("../fixtures/reaction_partial_capture.json")).unwrap();
    assert_eq!(capture["case"], "component-common-group");
    assert_eq!(capture["request"]["scope"], "CONNECTED_COMPONENT");
    assert_eq!(capture["request"]["seed_section_id"], "A");
    assert_eq!(capture["legacy"]["status"], "Ok");
    assert_eq!(capture["exact_serialized_match"], true);

    let config: BuildingConfig =
        serde_json::from_value(capture["source"]["building"].clone()).unwrap();
    let generated: GeneratedBuilding =
        serde_json::from_value(capture["source"]["generated"].clone()).unwrap();
    let scope: ConnectedAnalysisScope =
        serde_json::from_value(capture["plan"]["scope"].clone()).unwrap();
    let dense_ids: DenseIdMap =
        serde_json::from_value(capture["plan"]["dense_ids"].clone()).unwrap();
    let model: StructuralModel =
        serde_json::from_value(capture["plan"]["input"]["definition"]["structural_model"].clone())
            .unwrap();
    let target: AnalysisTarget =
        serde_json::from_value(capture["plan"]["input"]["definition"]["analysis_target"].clone())
            .unwrap();
    let result: StructuralAnalysisResult =
        serde_json::from_value(capture["structural_result"].clone()).unwrap();
    let revision = &capture["source"]["source_revision"];
    let document =
        DocumentIdentity::try_new(parse_uuid(revision["document_uuid"].as_str().unwrap())).unwrap();
    let operation = revision["operation_id"]
        .as_str()
        .unwrap()
        .parse::<u64>()
        .unwrap();
    let identity = EngineeringInputIdentity::try_new(
        DocumentSourceIdentity::try_with_unknown_revision(document, Some(operation)).unwrap(),
        IdentityScope::try_new(CONFIG_SCOPE_NAMESPACE, config.id.as_str()).unwrap(),
        FingerprintDeclaration::try_new(
            FingerprintKind::Input,
            "sha256",
            CONFIG_SCHEME,
            CONFIG_DOMAIN,
            DECLARATION_VERSION,
            32,
            decode_sha256(&generated.config_fingerprint).to_vec(),
            FingerprintCoverage::try_declared_sources(vec![
                LoadSourceIdentity::try_new(CONFIG_COVERAGE_NAMESPACE, config.id.as_str()).unwrap(),
            ])
            .unwrap(),
        )
        .unwrap(),
    )
    .unwrap();
    // The capture has no persisted producer/method declaration. Supply an
    // explicitly SYNTHETIC test producer tied to the real fixture-provenance
    // manifest bytes, with no executable claim. This is not the archived run's
    // producer; only the request/result payloads are the actual captured ones.
    let provenance = include_str!("../fixtures/reaction_partial_provenance.json");
    let test_producer_manifest = hex32(&Sha256::digest(provenance.as_bytes()));
    let raw = serde_json::json!({
        "source": capture["source"].clone(),
        "request": capture["request"].clone(),
        "reactions": capture["legacy"]["value"].clone(),
        "structural": {"producer": {
            "source_manifest_sha256": test_producer_manifest,
            "executable_sha256": null,
            "solver_version": "synthetic-context-only-producer"
        }}
    });
    let fixture = FrozenFixture {
        raw,
        config,
        generated,
        identity,
        scope,
        dense_ids,
        model,
        target,
        result,
    };
    assert_eq!(fixture.scope.section_ids, BTreeSet::from([semantic("A")]));
    let seed = semantic("A");
    let numeric_source =
        ConfiguredNumericSource::try_new(&fixture.config, &fixture.generated, &fixture.identity)
            .unwrap();
    let numeric = validate_candidate(
        numeric_source,
        ProjectionRequest::Connected {
            seed: &seed,
            complete_scope: &fixture.scope,
        },
        ProjectionCandidate {
            scope: fixture.scope.clone(),
            dense_ids: fixture.dense_ids.clone(),
            model: fixture.model.clone(),
            target: fixture.target,
        },
    )
    .unwrap();
    let groups = foundation_groups(&fixture);
    assert_eq!(groups.len(), 1);
    assert_eq!(
        groups[0].members,
        BTreeSet::from([semantic("A"), semantic("B")])
    );
    let views = group_views(&groups);
    let (request_hex, result_hex) = actual_digests(&fixture, &numeric);
    let context = synthetic_context(
        &fixture,
        &numeric,
        &request_hex,
        &result_hex,
        FingerprintCoverage::unknown(),
    );
    let result_before = serde_json::to_vec(&fixture.result).unwrap();
    let ledger = reaction_ledger(
        &numeric,
        &fixture.result,
        &views,
        ContextBindingView::Available {
            context: &context,
            request_sha256: &request_hex,
            result_sha256: &result_hex,
            producer: actual_producer(&fixture),
            request: ProjectionRequest::Connected {
                seed: &seed,
                complete_scope: &fixture.scope,
            },
        },
    )
    .unwrap();
    assert_eq!(serde_json::to_vec(&fixture.result).unwrap(), result_before);
    assert_eq!(ledger.context_unavailable(), None);
    assert_eq!(
        ledger.contract_records().unwrap().len(),
        fixture.result.reactions.len()
    );
    assert_typed_actions(&fixture, &ledger, &groups);
    assert_projection(&ledger, &manual_projection(&fixture, &groups));
    assert_matches_frozen_core_ledger(&ledger, &fixture.raw);
    assert_routes_for_group(&ledger, groups[0].id.as_str(), &["A", "B"]);

    let full_ab_supports: BTreeSet<_> = fixture
        .generated
        .nodes
        .values()
        .filter(|node| node.restrained.is_some() && !node.owners.is_disjoint(&groups[0].members))
        .map(|node| SupportId::try_new(node.id.as_str()).unwrap())
        .collect();
    let b_supports: BTreeSet<_> = fixture
        .generated
        .nodes
        .values()
        .filter(|node| node.restrained.is_some() && node.owners.contains(&semantic("B")))
        .map(|node| SupportId::try_new(node.id.as_str()).unwrap())
        .collect();
    assert!(!b_supports.is_empty());
    assert!(b_supports.is_disjoint(ledger.expected_supports()));
    assert_eq!(ledger.group_coverage().len(), 1);
    let coverage = &ledger.group_coverage()[0];
    assert!(coverage.intersects_selected_scope());
    assert!(!coverage.complete_selected_scope());
    assert_eq!(coverage.expected_supports(), &full_ab_supports);
    assert!(b_supports.is_subset(coverage.expected_supports()));
    assert!(
        !coverage
            .expected_supports()
            .is_subset(ledger.expected_supports())
    );
    match ledger.checked_ready() {
        Err(ReactionLedgerError::IncompleteGroup {
            foundation_id,
            reason,
        }) => {
            assert_eq!(foundation_id, groups[0].id);
            assert_eq!(reason, "member_sections_outside_selected_scope");
        }
        Err(error) => panic!("expected whole-group guard with available context, got {error:?}"),
        Ok(_) => panic!("A-only model must not check the full AB group"),
    }
}
