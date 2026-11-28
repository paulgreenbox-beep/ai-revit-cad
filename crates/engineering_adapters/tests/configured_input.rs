//! Source-bound adapter checks over the existing, wholly synthetic configurator
//! fixtures. Fixture generation here prepares test data only; production adapter
//! code calls neither the graph generator nor the structural solver.

use engineering_adapters::configured_input::{
    CONFIG_COVERAGE_NAMESPACE, CONFIG_DOMAIN, CONFIG_SCHEME, CONFIG_SCOPE_NAMESPACE,
    ConfiguredNumericSource, DECLARATION_VERSION, NumericInputError, ProjectionCandidate,
    ProjectionRequest, project_configured_numeric, validate_candidate,
};
use engineering_contracts::source_identity::{
    DocumentIdentity, DocumentRevision, DocumentSourceIdentity, EngineeringInputIdentity,
    FingerprintCoverage, FingerprintDeclaration, FingerprintKind, IdentityScope,
    LoadSourceIdentity,
};
use std::collections::{BTreeMap, BTreeSet};
use structural_configurator::{
    AnalysisLoadScope, BuildingConfig, ConnectedAnalysisScope, FixtureKind, GeneratedBuilding,
    SemanticId, connected_analysis_scope, dense_id_map, fixture, generate, to_structural_model,
    to_structural_model_for_scope,
};
use structural_core::{
    AnalysisTarget, LoadCaseId, LoadCaseKind, MemberUniformLoad, NodalLoad, NormativeStatus,
    StructuralModel, StructuralSpace,
};

/// All source values are synthetic fixtures. This helper intentionally invokes
/// the existing configurator only to prepare bounded test input.
fn synthetic_source_data(
    kind: FixtureKind,
    single_section: bool,
) -> (BuildingConfig, GeneratedBuilding, EngineeringInputIdentity) {
    let mut config = fixture(kind);
    if single_section {
        config.sections.retain(|section| section.id.as_str() == "A");
        config.interfaces.clear();
    }
    let generated = generate(&config).expect("synthetic configurator fixture generates");
    let identity = typed_identity(
        &config,
        &generated,
        digest32(&generated.config_fingerprint),
        CONFIG_SCOPE_NAMESPACE,
        CONFIG_COVERAGE_NAMESPACE,
        CONFIG_SCHEME,
        CONFIG_DOMAIN,
        true,
        Some(1),
    );
    (config, generated, identity)
}

fn typed_identity(
    config: &BuildingConfig,
    generated: &GeneratedBuilding,
    digest: [u8; 32],
    scope_namespace: &str,
    coverage_namespace: &str,
    scheme: &str,
    domain: &str,
    unknown_revision: bool,
    source_operation: Option<u64>,
) -> EngineeringInputIdentity {
    typed_identity_with_fingerprint_metadata(
        config,
        generated,
        digest,
        scope_namespace,
        coverage_namespace,
        "sha256",
        scheme,
        domain,
        DECLARATION_VERSION,
        unknown_revision,
        source_operation,
    )
}

fn typed_identity_with_fingerprint_metadata(
    config: &BuildingConfig,
    generated: &GeneratedBuilding,
    digest: [u8; 32],
    scope_namespace: &str,
    coverage_namespace: &str,
    algorithm: &str,
    scheme: &str,
    domain: &str,
    version: u32,
    unknown_revision: bool,
    source_operation: Option<u64>,
) -> EngineeringInputIdentity {
    let document = DocumentIdentity::try_new([1; 16]).expect("nonzero synthetic document ID");
    let document_source = if unknown_revision {
        DocumentSourceIdentity::try_with_unknown_revision(document, source_operation)
            .expect("valid synthetic source operation")
    } else {
        DocumentSourceIdentity::try_new(
            document,
            DocumentRevision::try_new(7).expect("valid synthetic revision"),
            source_operation,
        )
        .expect("valid synthetic document source")
    };
    let scope = IdentityScope::try_new(scope_namespace, config.id.as_str())
        .expect("valid synthetic input scope");
    let source = LoadSourceIdentity::try_new(coverage_namespace, config.id.as_str())
        .expect("valid synthetic config coverage source");
    let fingerprint = FingerprintDeclaration::try_new(
        FingerprintKind::Input,
        algorithm,
        scheme,
        domain,
        version,
        digest.len(),
        digest.to_vec(),
        FingerprintCoverage::try_declared_sources(vec![source])
            .expect("one explicit synthetic config coverage source"),
    )
    .expect("valid synthetic input fingerprint declaration");
    let _ = generated;
    EngineeringInputIdentity::try_new(document_source, scope, fingerprint)
        .expect("valid synthetic engineering input identity")
}

fn digest32(hex: &str) -> [u8; 32] {
    assert_eq!(hex.len(), 64, "expected a SHA-256 hex digest");
    let mut result = [0_u8; 32];
    for (index, pair) in hex.as_bytes().chunks_exact(2).enumerate() {
        let nibble = |value: u8| match value {
            b'0'..=b'9' => value - b'0',
            b'a'..=b'f' => value - b'a' + 10,
            b'A'..=b'F' => value - b'A' + 10,
            _ => panic!("non-hex SHA-256 digit"),
        };
        result[index] = nibble(pair[0]) * 16 + nibble(pair[1]);
    }
    result
}

fn source<'a>(
    config: &'a BuildingConfig,
    generated: &'a GeneratedBuilding,
    identity: &'a EngineeringInputIdentity,
) -> ConfiguredNumericSource<'a> {
    ConfiguredNumericSource::try_new(config, generated, identity)
        .expect("synthetic configured source has the declared input binding")
}

fn assert_incomplete(error: NumericInputError, expected_field: &str) {
    match error {
        NumericInputError::IncompleteInput { field, .. } => assert_eq!(field, expected_field),
        other => panic!("expected incomplete-input field {expected_field}, got {other:?}"),
    }
}

fn assert_resource(error: NumericInputError, expected_field: &str, expected_reason: &str) {
    match error {
        NumericInputError::Resource { field, reason } => {
            assert_eq!(field, expected_field);
            assert_eq!(reason, expected_reason);
        }
        other => panic!("expected bounded resource refusal, got {other:?}"),
    }
}

fn assert_configurator(error: NumericInputError) {
    assert!(
        matches!(error, NumericInputError::Configurator(_)),
        "expected existing Configurator refusal, got {error:?}"
    );
}

fn assert_array_bits<const N: usize>(actual: &[f64; N], expected: &[f64; N]) {
    for (actual, expected) in actual.iter().zip(expected) {
        assert_eq!(actual.to_bits(), expected.to_bits());
    }
}

/// Full ordered model parity: structural equality checks every field and order;
/// explicit bit comparisons also distinguish signed zero in every numeric field.
fn assert_full_model_bits(actual: &StructuralModel, expected: &StructuralModel) {
    assert_eq!(actual, expected);
    for (actual, expected) in actual.nodes.iter().zip(&expected.nodes) {
        assert_array_bits(&actual.position_m, &expected.position_m);
    }
    for (actual, expected) in actual.materials.iter().zip(&expected.materials) {
        assert_array_bits(
            &[
                actual.elastic_modulus_kn_m2,
                actual.shear_modulus_kn_m2,
                actual.weight_density_kn_m3,
            ],
            &[
                expected.elastic_modulus_kn_m2,
                expected.shear_modulus_kn_m2,
                expected.weight_density_kn_m3,
            ],
        );
    }
    for (actual, expected) in actual.sections.iter().zip(&expected.sections) {
        assert_array_bits(
            &[
                actual.area_m2,
                actual.iy_m4,
                actual.iz_m4,
                actual.torsional_constant_m4,
            ],
            &[
                expected.area_m2,
                expected.iy_m4,
                expected.iz_m4,
                expected.torsional_constant_m4,
            ],
        );
    }
    for (actual, expected) in actual.members.iter().zip(&expected.members) {
        match (actual.local_y_reference, expected.local_y_reference) {
            (Some(actual), Some(expected)) => assert_array_bits(&actual, &expected),
            (None, None) => {}
            _ => unreachable!("PartialEq already checked optional member orientation"),
        }
        match (actual.rigid_offset_m, expected.rigid_offset_m) {
            (Some(actual), Some(expected)) => {
                assert_array_bits(&actual[0], &expected[0]);
                assert_array_bits(&actual[1], &expected[1]);
            }
            (None, None) => {}
            _ => unreachable!("PartialEq already checked optional rigid offsets"),
        }
    }
    for (actual, expected) in actual.load_cases.iter().zip(&expected.load_cases) {
        for (actual, expected) in actual.nodal_loads.iter().zip(&expected.nodal_loads) {
            assert_array_bits(&actual.force_moment, &expected.force_moment);
        }
        for (actual, expected) in actual
            .uniform_member_loads
            .iter()
            .zip(&expected.uniform_member_loads)
        {
            assert_array_bits(&actual.local_force_kn_m, &expected.local_force_kn_m);
        }
    }
    for (actual, expected) in actual.combinations.iter().zip(&expected.combinations) {
        for (actual, expected) in actual.terms.iter().zip(&expected.terms) {
            assert_eq!(actual.coefficient.to_bits(), expected.coefficient.to_bits());
        }
    }
}

fn selected_owner(owner_ids: &BTreeSet<SemanticId>, scope: &ConnectedAnalysisScope) -> bool {
    !owner_ids.is_disjoint(&scope.section_ids)
}

fn assert_coverage(
    envelope: &engineering_adapters::configured_input::NumericInputEnvelope<'_>,
    config: &BuildingConfig,
    generated: &GeneratedBuilding,
    scope: &ConnectedAnalysisScope,
) {
    let coverage = envelope.coverage();
    let dense = dense_id_map(generated).expect("fixture dense map");
    let global_members: BTreeSet<_> = generated.members.keys().cloned().collect();
    let selected_members: BTreeMap<_, _> = generated
        .members
        .iter()
        .filter(|(_, member)| selected_owner(&member.owners, scope))
        .map(|(id, _)| (id.clone(), dense.members[id]))
        .collect();
    let selected_supports: BTreeMap<_, _> = generated
        .nodes
        .iter()
        .filter(|(_, node)| node.restrained.is_some() && selected_owner(&node.owners, scope))
        .map(|(id, _)| (id.clone(), dense.nodes[id]))
        .collect();
    let selected_material_ids: BTreeSet<_> = generated
        .members
        .values()
        .filter(|member| selected_owner(&member.owners, scope))
        .map(|member| member.material_id.clone())
        .collect();
    let selected_profile_ids: BTreeSet<_> = generated
        .members
        .values()
        .filter(|member| selected_owner(&member.owners, scope))
        .map(|member| member.profile_id.clone())
        .collect();
    let selected_materials: BTreeMap<_, _> = selected_material_ids
        .iter()
        .map(|id| (id.clone(), dense.materials[id]))
        .collect();
    let selected_profiles: BTreeMap<_, _> = selected_profile_ids
        .iter()
        .map(|id| (id.clone(), dense.profiles[id]))
        .collect();
    let weight_sources: BTreeMap<_, _> = generated
        .members
        .values()
        .filter(|member| selected_owner(&member.owners, scope))
        .map(|member| (member.id.clone(), member.self_weight_source_id.clone()))
        .collect();

    assert_eq!(
        coverage.load_scope(),
        AnalysisLoadScope::FrameSelfWeightOnly
    );
    assert_eq!(coverage.global_member_ids(), &global_members);
    assert_eq!(coverage.selected_members(), &selected_members);
    assert_eq!(coverage.selected_supports(), &selected_supports);
    assert_eq!(coverage.selected_materials(), &selected_materials);
    assert_eq!(coverage.selected_profiles(), &selected_profiles);
    assert_eq!(coverage.member_weight_sources(), &weight_sources);
    assert_eq!(
        coverage.excluded_loads(),
        generated.analysis_load_ledger.excluded_loads.as_slice()
    );

    let case = &envelope.model().load_cases[0];
    let weight = &case.self_weight[0];
    assert_eq!(coverage.self_weight_source_id(), weight.source_id.as_str());
    assert_eq!(coverage.self_weight_members(), weight.members.as_slice());
    let selected_model_member_ids: Vec<_> = envelope
        .model()
        .members
        .iter()
        .map(|member| member.id)
        .collect();
    assert_eq!(
        coverage.self_weight_members(),
        selected_model_member_ids.as_slice()
    );
    assert_eq!(weight.members.len(), selected_members.len());
    assert_eq!(config.analysis_load_scope, coverage.load_scope());

    // Independent mapping oracle from source fields, without calling the leaf
    // projection again: material/profile properties and semantic endpoints.
    for material in &envelope.model().materials {
        let raw = generated
            .materials
            .iter()
            .find(|raw| dense.materials[&raw.id] == material.id.get())
            .unwrap();
        assert_array_bits(
            &[
                material.elastic_modulus_kn_m2,
                material.shear_modulus_kn_m2,
                material.weight_density_kn_m3,
            ],
            &[
                raw.elastic_modulus_kn_m2,
                raw.shear_modulus_kn_m2,
                raw.weight_density_kn_m3,
            ],
        );
    }
    for section in &envelope.model().sections {
        let raw = generated
            .profiles
            .iter()
            .find(|raw| dense.profiles[&raw.id] == section.id.get())
            .unwrap();
        assert_array_bits(
            &[
                section.area_m2,
                section.iy_m4,
                section.iz_m4,
                section.torsional_constant_m4,
            ],
            &[raw.area_m2, raw.iy_m4, raw.iz_m4, raw.torsional_constant_m4],
        );
    }
    for member in &envelope.model().members {
        let raw = generated
            .members
            .values()
            .find(|raw| dense.members[&raw.id] == member.id.get())
            .unwrap();
        assert_eq!(member.start.get(), dense.nodes[&raw.start]);
        assert_eq!(member.end.get(), dense.nodes[&raw.end]);
        assert_eq!(member.material.get(), dense.materials[&raw.material_id]);
        assert_eq!(member.section.get(), dense.profiles[&raw.profile_id]);
        assert_array_bits(&member.local_y_reference.unwrap(), &raw.local_y_reference);
    }
}

fn assert_whole_building_envelope(
    config: &BuildingConfig,
    generated: &GeneratedBuilding,
    identity: &EngineeringInputIdentity,
) {
    let source = source(config, generated, identity);
    let envelope = project_configured_numeric(source, ProjectionRequest::WholeBuilding)
        .expect("fixture whole-building numeric projection");
    let expected_model =
        to_structural_model(generated).expect("existing whole-building projection");
    let expected_dense = dense_id_map(generated).expect("existing global dense map");
    let expected_scope = ConnectedAnalysisScope {
        section_ids: config
            .sections
            .iter()
            .map(|section| section.id.clone())
            .collect(),
    };
    let expected_target = AnalysisTarget::Case(expected_model.load_cases[0].id);

    assert_full_model_bits(envelope.model(), &expected_model);
    assert_eq!(envelope.scope(), &expected_scope);
    assert_eq!(envelope.dense_ids(), &expected_dense);
    assert_eq!(
        format!("{:?}", envelope.target()),
        format!("{expected_target:?}")
    );
    assert_eq!(envelope.config_source_identity(), identity);
    assert_eq!(
        envelope.verified_graph_fingerprint(),
        generated.graph_fingerprint.as_str()
    );
    assert_eq!(
        *envelope.verified_graph_digest(),
        digest32(&generated.graph_fingerprint)
    );
    assert_eq!(
        envelope.structural_input_fingerprint(),
        structural_core::input_fingerprint(envelope.model(), envelope.target())
            .expect("existing leaf input fingerprint"),
    );
    assert_coverage(&envelope, config, generated, &expected_scope);

    // The finite payload is exactly one legacy frame-only case. Empty nodal and
    // uniform vectors are not declared physical zero; the full selected member
    // set must still appear once in the explicit self-weight source.
    assert_eq!(envelope.model().space, StructuralSpace::Frame3d);
    assert_eq!(envelope.model().load_cases.len(), 1);
    assert!(envelope.model().combinations.is_empty());
    let case = &envelope.model().load_cases[0];
    assert_eq!(case.id, LoadCaseId::new(1).unwrap());
    assert_eq!(case.kind, LoadCaseKind::Dead);
    assert_eq!(case.normative_status, NormativeStatus::Unverified);
    assert!(case.nodal_loads.is_empty());
    assert!(case.uniform_member_loads.is_empty());
    assert_eq!(case.self_weight.len(), 1);
    assert_eq!(
        case.self_weight[0].members.len(),
        envelope.model().members.len()
    );
    assert_eq!(
        case.self_weight[0].source_id,
        format!(
            "{}:FrameSelfWeightOnly:{}:{}",
            generated.id, generated.config_fingerprint, generated.graph_fingerprint
        )
    );

    let document_source = identity.document_source();
    assert_eq!(document_source.document().as_bytes(), &[1; 16]);
    assert!(document_source.revision().is_none());
    assert_eq!(document_source.source_operation().unwrap().get(), 1);
    assert_eq!(identity.scope().namespace(), CONFIG_SCOPE_NAMESPACE);
    assert_eq!(identity.scope().key(), config.id.as_str());
    assert_eq!(identity.fingerprint().kind(), FingerprintKind::Input);
    assert_eq!(identity.fingerprint().algorithm(), "sha256");
    assert_eq!(identity.fingerprint().scheme(), CONFIG_SCHEME);
    assert_eq!(identity.fingerprint().domain(), CONFIG_DOMAIN);
    assert_eq!(identity.fingerprint().version(), DECLARATION_VERSION);
    assert_eq!(identity.fingerprint().declared_digest_len(), 32);
    assert_eq!(
        identity.fingerprint().digest(),
        digest32(&generated.config_fingerprint).as_slice()
    );
    let declared_sources = identity
        .fingerprint()
        .coverage()
        .declared_sources()
        .unwrap();
    assert_eq!(declared_sources.len(), 1);
    assert_eq!(declared_sources[0].namespace(), CONFIG_COVERAGE_NAMESPACE);
    assert_eq!(declared_sources[0].key(), config.id.as_str());
}

#[test]
fn single_connected_and_disconnected_synthetic_models_keep_full_legacy_projection() {
    for (kind, single_section) in [
        (FixtureKind::EqualHeightConnected, true),
        (FixtureKind::SteppedConnected, false),
        (FixtureKind::EqualHeightConnected, false),
        (FixtureKind::IndependentJoint, false),
    ] {
        let (config, generated, identity) = synthetic_source_data(kind, single_section);
        assert_whole_building_envelope(&config, &generated, &identity);
    }
}

#[test]
fn connected_component_projection_keeps_global_map_and_exact_selected_coverage() {
    let (config, generated, identity) = synthetic_source_data(FixtureKind::IndependentJoint, false);
    let source = source(&config, &generated, &identity);
    let global_dense = dense_id_map(&generated).unwrap();

    for section_name in ["A", "B"] {
        let seed = SemanticId::new(section_name).unwrap();
        let scope = connected_analysis_scope(&generated, seed.as_str()).unwrap();
        let envelope = project_configured_numeric(
            source,
            ProjectionRequest::Connected {
                seed: &seed,
                complete_scope: &scope,
            },
        )
        .expect("one complete independent component is selectable");
        let expected = to_structural_model_for_scope(&generated, &scope).unwrap();
        assert_full_model_bits(envelope.model(), &expected);
        assert_eq!(envelope.scope(), &scope);
        assert_eq!(envelope.dense_ids(), &global_dense);
        assert_coverage(&envelope, &config, &generated, &scope);
        assert_eq!(scope.section_ids.len(), 1);
        assert!(
            envelope.coverage().global_member_ids().len()
                > envelope.coverage().selected_members().len()
        );
    }

    let seed_a = SemanticId::new("A").unwrap();
    let (connected_config, connected_generated, connected_identity) =
        synthetic_source_data(FixtureKind::SteppedConnected, false);
    let connected_source = ConfiguredNumericSource::try_new(
        &connected_config,
        &connected_generated,
        &connected_identity,
    )
    .unwrap();
    let partial_scope = ConnectedAnalysisScope {
        section_ids: BTreeSet::from([seed_a.clone()]),
    };
    let error = project_configured_numeric(
        connected_source,
        ProjectionRequest::Connected {
            seed: &seed_a,
            complete_scope: &partial_scope,
        },
    )
    .unwrap_err();
    assert_incomplete(error, "request");

    let outside_seed = SemanticId::new("not-in-the-scope").unwrap();
    let valid_scope = connected_analysis_scope(&generated, "A").unwrap();
    let error = project_configured_numeric(
        source,
        ProjectionRequest::Connected {
            seed: &outside_seed,
            complete_scope: &valid_scope,
        },
    )
    .unwrap_err();
    assert_incomplete(error, "request");
}

#[test]
fn configured_source_requires_exact_digest_scope_coverage_and_unknown_revision_binding() {
    let (config, generated, correct_identity) =
        synthetic_source_data(FixtureKind::EqualHeightConnected, false);
    let mut wrong_digest = digest32(&generated.config_fingerprint);
    wrong_digest[0] ^= 1;
    let wrong_identity = typed_identity(
        &config,
        &generated,
        wrong_digest,
        CONFIG_SCOPE_NAMESPACE,
        CONFIG_COVERAGE_NAMESPACE,
        CONFIG_SCHEME,
        CONFIG_DOMAIN,
        true,
        Some(1),
    );
    assert_incomplete(
        ConfiguredNumericSource::try_new(&config, &generated, &wrong_identity).unwrap_err(),
        "config_identity.fingerprint",
    );

    let wrong_scope = typed_identity(
        &config,
        &generated,
        digest32(&generated.config_fingerprint),
        "other.config.scope",
        CONFIG_COVERAGE_NAMESPACE,
        CONFIG_SCHEME,
        CONFIG_DOMAIN,
        true,
        Some(1),
    );
    assert_incomplete(
        ConfiguredNumericSource::try_new(&config, &generated, &wrong_scope).unwrap_err(),
        "config_identity.scope",
    );

    let wrong_coverage = typed_identity(
        &config,
        &generated,
        digest32(&generated.config_fingerprint),
        CONFIG_SCOPE_NAMESPACE,
        "other.config.source",
        CONFIG_SCHEME,
        CONFIG_DOMAIN,
        true,
        Some(1),
    );
    assert_incomplete(
        ConfiguredNumericSource::try_new(&config, &generated, &wrong_coverage).unwrap_err(),
        "config_identity.coverage",
    );

    let wrong_scheme = typed_identity(
        &config,
        &generated,
        digest32(&generated.config_fingerprint),
        CONFIG_SCOPE_NAMESPACE,
        CONFIG_COVERAGE_NAMESPACE,
        "other.sha256.scheme",
        CONFIG_DOMAIN,
        true,
        Some(1),
    );
    assert_incomplete(
        ConfiguredNumericSource::try_new(&config, &generated, &wrong_scheme).unwrap_err(),
        "config_identity.fingerprint",
    );

    for (algorithm, scheme, domain, version) in [
        ("sha512", CONFIG_SCHEME, CONFIG_DOMAIN, DECLARATION_VERSION),
        (
            "sha256",
            CONFIG_SCHEME,
            "other.config.domain",
            DECLARATION_VERSION,
        ),
        (
            "sha256",
            CONFIG_SCHEME,
            CONFIG_DOMAIN,
            DECLARATION_VERSION + 1,
        ),
    ] {
        let wrong_metadata = typed_identity_with_fingerprint_metadata(
            &config,
            &generated,
            digest32(&generated.config_fingerprint),
            CONFIG_SCOPE_NAMESPACE,
            CONFIG_COVERAGE_NAMESPACE,
            algorithm,
            scheme,
            domain,
            version,
            true,
            Some(1),
        );
        assert_incomplete(
            ConfiguredNumericSource::try_new(&config, &generated, &wrong_metadata).unwrap_err(),
            "config_identity.fingerprint",
        );
    }

    let known_revision = typed_identity(
        &config,
        &generated,
        digest32(&generated.config_fingerprint),
        CONFIG_SCOPE_NAMESPACE,
        CONFIG_COVERAGE_NAMESPACE,
        CONFIG_SCHEME,
        CONFIG_DOMAIN,
        false,
        Some(1),
    );
    assert_incomplete(
        ConfiguredNumericSource::try_new(&config, &generated, &known_revision).unwrap_err(),
        "config_identity.document_source",
    );
    let missing_operation = typed_identity(
        &config,
        &generated,
        digest32(&generated.config_fingerprint),
        CONFIG_SCOPE_NAMESPACE,
        CONFIG_COVERAGE_NAMESPACE,
        CONFIG_SCHEME,
        CONFIG_DOMAIN,
        true,
        None,
    );
    assert_incomplete(
        ConfiguredNumericSource::try_new(&config, &generated, &missing_operation).unwrap_err(),
        "config_identity.document_source",
    );
    assert!(correct_identity.document_source().revision().is_none());
}

#[test]
fn candidate_validation_rejects_missing_or_unsupported_load_payload_instead_of_zero() {
    let (config, generated, identity) =
        synthetic_source_data(FixtureKind::EqualHeightConnected, true);
    let source = source(&config, &generated, &identity);

    let make_candidate = || {
        project_configured_numeric(source, ProjectionRequest::WholeBuilding)
            .unwrap()
            .into_projection()
    };
    let request = || ProjectionRequest::WholeBuilding;

    let mut candidate = make_candidate();
    candidate.model.load_cases[0].nodal_loads.push(NodalLoad {
        node: candidate.model.nodes[0].id,
        force_moment: [0.0; 6],
        source_id: "unbound-zero-nodal-payload".into(),
    });
    assert_incomplete(
        validate_candidate(source, request(), candidate).unwrap_err(),
        "nodal_loads",
    );

    let mut candidate = make_candidate();
    candidate.model.load_cases[0]
        .uniform_member_loads
        .push(MemberUniformLoad {
            member: candidate.model.members[0].id,
            local_force_kn_m: [0.0; 3],
            source_id: "unbound-zero-uniform-payload".into(),
        });
    assert_incomplete(
        validate_candidate(source, request(), candidate).unwrap_err(),
        "uniform_member_loads",
    );

    let mut candidate = make_candidate();
    candidate.model.load_cases[0].self_weight.clear();
    assert_incomplete(
        validate_candidate(source, request(), candidate).unwrap_err(),
        "self_weight",
    );

    let mut candidate = make_candidate();
    candidate.model.load_cases[0].self_weight[0].members.clear();
    assert_incomplete(
        validate_candidate(source, request(), candidate).unwrap_err(),
        "self_weight.members",
    );

    let mut candidate = make_candidate();
    candidate.model.load_cases.clear();
    assert_incomplete(
        validate_candidate(source, request(), candidate).unwrap_err(),
        "load_cases",
    );

    let mut candidate = make_candidate();
    candidate
        .model
        .load_cases
        .push(candidate.model.load_cases[0].clone());
    assert_incomplete(
        validate_candidate(source, request(), candidate).unwrap_err(),
        "load_cases",
    );

    let mut candidate = make_candidate();
    candidate.model.load_cases[0].self_weight[0]
        .source_id
        .push_str(":tampered");
    assert_incomplete(
        validate_candidate(source, request(), candidate).unwrap_err(),
        "self_weight.source_id",
    );
}

#[test]
fn candidate_validation_rejects_scope_dense_map_target_and_support_tampering() {
    let (config, generated, identity) =
        synthetic_source_data(FixtureKind::EqualHeightConnected, true);
    let source = source(&config, &generated, &identity);
    let make_candidate = || {
        project_configured_numeric(source, ProjectionRequest::WholeBuilding)
            .unwrap()
            .into_projection()
    };
    let request = || ProjectionRequest::WholeBuilding;

    let mut candidate = make_candidate();
    candidate
        .scope
        .section_ids
        .insert(SemanticId::new("extra-section").unwrap());
    assert_incomplete(
        validate_candidate(source, request(), candidate).unwrap_err(),
        "scope",
    );

    let mut candidate = make_candidate();
    let key = candidate.dense_ids.members.keys().next().unwrap().clone();
    candidate.dense_ids.members.remove(&key);
    assert_incomplete(
        validate_candidate(source, request(), candidate).unwrap_err(),
        "dense_ids",
    );

    let mut candidate = make_candidate();
    candidate.target = AnalysisTarget::Case(LoadCaseId::new(2).unwrap());
    assert_incomplete(
        validate_candidate(source, request(), candidate).unwrap_err(),
        "target",
    );

    let mut candidate = make_candidate();
    candidate.model.supports.pop();
    assert_incomplete(
        validate_candidate(source, request(), candidate).unwrap_err(),
        "model",
    );

    let mut candidate = make_candidate();
    candidate.model.members.pop();
    // The retained self-weight source still references the removed member;
    // existing Structural reference validation owns this refusal.
    assert!(matches!(
        validate_candidate(source, request(), candidate),
        Err(NumericInputError::Structural(_))
    ));
}

#[test]
fn public_candidate_preflight_refuses_oversized_scope_and_dense_model_before_comparison() {
    let (config, generated, identity) =
        synthetic_source_data(FixtureKind::EqualHeightConnected, true);
    let source = source(&config, &generated, &identity);
    let make_candidate = || {
        project_configured_numeric(source, ProjectionRequest::WholeBuilding)
            .unwrap()
            .into_projection()
    };
    let request = || ProjectionRequest::WholeBuilding;

    let mut candidate: ProjectionCandidate = make_candidate();
    for index in 0..65 {
        candidate
            .scope
            .section_ids
            .insert(SemanticId::new(format!("extra-{index}")).unwrap());
    }
    assert_resource(
        validate_candidate(source, request(), candidate).unwrap_err(),
        "candidate.scope.section_ids",
        "count_limit_exceeded",
    );

    let mut candidate = make_candidate();
    let template = candidate.model.nodes[0].clone();
    while candidate.model.nodes.len() <= structural_core::MAX_NODES {
        candidate.model.nodes.push(template.clone());
    }
    assert_resource(
        validate_candidate(source, request(), candidate).unwrap_err(),
        "candidate.model.nodes",
        "count_limit_exceeded",
    );

    let mut candidate = make_candidate();
    let template = candidate.model.members[0].clone();
    while candidate.model.members.len() <= structural_core::MAX_MEMBERS {
        candidate.model.members.push(template.clone());
    }
    assert_resource(
        validate_candidate(source, request(), candidate).unwrap_err(),
        "candidate.model.members",
        "count_limit_exceeded",
    );
}

#[test]
fn geometry_only_contact_is_not_admitted_as_a_numeric_load_path() {
    let (config, generated, identity) = synthetic_source_data(FixtureKind::GeometryOnly, false);
    match ConfiguredNumericSource::try_new(&config, &generated, &identity) {
        Err(NumericInputError::Configurator(_)) => {}
        Err(other) => panic!("expected existing Configurator refusal, got {other:?}"),
        Ok(source) => assert_configurator(
            project_configured_numeric(source, ProjectionRequest::WholeBuilding).unwrap_err(),
        ),
    }
}

#[test]
fn exact_candidate_order_and_signed_zero_are_checked_separately_from_hashes() {
    let (config, generated, identity) =
        synthetic_source_data(FixtureKind::EqualHeightConnected, true);
    let source = source(&config, &generated, &identity);
    let envelope = project_configured_numeric(source, ProjectionRequest::WholeBuilding).unwrap();
    let fingerprint = envelope.structural_input_fingerprint().to_owned();
    let mut candidate = envelope.into_projection();
    candidate.model.nodes.reverse();
    assert_eq!(
        structural_core::input_fingerprint(&candidate.model, candidate.target).unwrap(),
        fingerprint
    );
    assert_incomplete(
        validate_candidate(source, ProjectionRequest::WholeBuilding, candidate).unwrap_err(),
        "model",
    );

    let mut candidate = project_configured_numeric(source, ProjectionRequest::WholeBuilding)
        .unwrap()
        .into_projection();
    let coordinate = candidate
        .model
        .nodes
        .iter_mut()
        .flat_map(|node| node.position_m.iter_mut())
        .find(|value| **value == 0.0)
        .unwrap();
    *coordinate = f64::from_bits(coordinate.to_bits() ^ (1_u64 << 63));
    assert_incomplete(
        validate_candidate(source, ProjectionRequest::WholeBuilding, candidate).unwrap_err(),
        "model",
    );
}

#[test]
fn incomplete_member_weight_and_extra_rosters_are_rejected() {
    let (config, generated, identity) =
        synthetic_source_data(FixtureKind::EqualHeightConnected, true);
    let source = source(&config, &generated, &identity);
    let make = || {
        project_configured_numeric(source, ProjectionRequest::WholeBuilding)
            .unwrap()
            .into_projection()
    };
    let mut candidate = make();
    candidate.model.load_cases[0].self_weight[0].members.pop();
    assert_incomplete(
        validate_candidate(source, ProjectionRequest::WholeBuilding, candidate).unwrap_err(),
        "self_weight.members",
    );
    let mut candidate = make();
    let id = candidate.model.load_cases[0].self_weight[0].members[0];
    candidate.model.load_cases[0].self_weight[0]
        .members
        .push(id);
    assert_incomplete(
        validate_candidate(source, ProjectionRequest::WholeBuilding, candidate).unwrap_err(),
        "self_weight.members",
    );
    let mut candidate = make();
    candidate
        .dense_ids
        .nodes
        .insert(SemanticId::new("invented-node").unwrap(), 123);
    assert_incomplete(
        validate_candidate(source, ProjectionRequest::WholeBuilding, candidate).unwrap_err(),
        "dense_ids",
    );
    let mut candidate = make();
    let extra_node = candidate
        .model
        .nodes
        .iter()
        .find(|node| {
            !candidate
                .model
                .supports
                .iter()
                .any(|support| support.node == node.id)
        })
        .unwrap()
        .id;
    candidate
        .model
        .supports
        .push(structural_core::StructuralSupport {
            node: extra_node,
            restrained: [true; 6],
        });
    assert_incomplete(
        validate_candidate(source, ProjectionRequest::WholeBuilding, candidate).unwrap_err(),
        "model",
    );
}

#[test]
fn public_source_and_candidate_byte_budgets_precede_hashing_and_comparison() {
    let (config, mut generated, identity) =
        synthetic_source_data(FixtureKind::EqualHeightConnected, true);
    let numeric_source = source(&config, &generated, &identity);
    let mut candidate =
        project_configured_numeric(numeric_source, ProjectionRequest::WholeBuilding)
            .unwrap()
            .into_projection();
    candidate.model.materials[0].name = "x".repeat(16 << 20);
    assert_resource(
        validate_candidate(numeric_source, ProjectionRequest::WholeBuilding, candidate)
            .unwrap_err(),
        "candidate",
        "byte_budget_exceeded",
    );
    // The graph hash now also disagrees. Raw byte admission must refuse before
    // the existing binding clones or hashes this oversized supplied graph.
    generated.limitations.push("x".repeat(16 << 20));
    assert_resource(
        ConfiguredNumericSource::try_new(&config, &generated, &identity).unwrap_err(),
        "source",
        "byte_budget_exceeded",
    );
}

#[test]
fn source_tamper_and_unknown_coverage_do_not_become_numeric_proof() {
    let (config, generated, identity) =
        synthetic_source_data(FixtureKind::EqualHeightConnected, true);
    let mut changed = generated.clone();
    changed
        .analysis_load_ledger
        .projected_member_ids
        .pop_first();
    assert_configurator(
        ConfiguredNumericSource::try_new(&config, &changed, &identity).unwrap_err(),
    );
    let f = identity.fingerprint();
    let unknown = EngineeringInputIdentity::try_new(
        identity.document_source(),
        identity.scope().clone(),
        FingerprintDeclaration::try_new(
            FingerprintKind::Input,
            f.algorithm(),
            f.scheme(),
            f.domain(),
            f.version(),
            32,
            f.digest().to_vec(),
            FingerprintCoverage::unknown(),
        )
        .unwrap(),
    )
    .unwrap();
    assert_incomplete(
        ConfiguredNumericSource::try_new(&config, &generated, &unknown).unwrap_err(),
        "config_identity.coverage",
    );
}

#[test]
fn oversized_global_graph_still_allows_one_whole_bounded_component() {
    let mut config = fixture(FixtureKind::IndependentJoint);
    config
        .sections
        .iter_mut()
        .find(|section| section.id.as_str() == "B")
        .unwrap()
        .grid
        .frame_stations = structural_configurator::GridSpacing::Uniform { pitch_m: 0.25 };
    let generated = generate(&config).unwrap(); // synthetic test data only
    assert!(generated.nodes.len() > 64 || generated.members.len() > 128);
    let identity = typed_identity(
        &config,
        &generated,
        digest32(&generated.config_fingerprint),
        CONFIG_SCOPE_NAMESPACE,
        CONFIG_COVERAGE_NAMESPACE,
        CONFIG_SCHEME,
        CONFIG_DOMAIN,
        true,
        Some(1),
    );
    let source = source(&config, &generated, &identity);
    assert_configurator(
        project_configured_numeric(source, ProjectionRequest::WholeBuilding).unwrap_err(),
    );
    let seed = SemanticId::new("A").unwrap();
    let complete_scope = connected_analysis_scope(&generated, seed.as_str()).unwrap();
    let envelope = project_configured_numeric(
        source,
        ProjectionRequest::Connected {
            seed: &seed,
            complete_scope: &complete_scope,
        },
    )
    .unwrap();
    assert!(envelope.model().nodes.len() <= 64 && envelope.model().members.len() <= 128);
    assert_coverage(&envelope, &config, &generated, &complete_scope);
}

#[test]
fn unsupported_roof_keeps_existing_hold_and_invalid_grid_error_owner() {
    let mut config = fixture(FixtureKind::EqualHeightConnected);
    config.sections.retain(|section| section.id.as_str() == "A");
    config.interfaces.clear();
    config.sections[0].roof.kind = structural_configurator::RoofKind::Hip;
    config.sections[0].grid.frame_stations =
        structural_configurator::GridSpacing::Uniform { pitch_m: 1.0 };
    let generated = generate(&config).unwrap(); // no physical frame for this held source
    let identity = typed_identity(
        &config,
        &generated,
        digest32(&generated.config_fingerprint),
        CONFIG_SCOPE_NAMESPACE,
        CONFIG_COVERAGE_NAMESPACE,
        CONFIG_SCHEME,
        CONFIG_DOMAIN,
        true,
        Some(1),
    );
    let source = source(&config, &generated, &identity);
    assert_configurator(
        project_configured_numeric(source, ProjectionRequest::WholeBuilding).unwrap_err(),
    );
    // Invalid raw persisted input: the existing config validator owns this
    // refusal, before graph hash checks. Do not try to generate invalid data.
    let mut invalid_config = config.clone();
    invalid_config.sections[0].grid.frame_stations =
        structural_configurator::GridSpacing::Uniform { pitch_m: 1.0e-12 };
    assert_configurator(
        ConfiguredNumericSource::try_new(&invalid_config, &generated, &identity).unwrap_err(),
    );
}
