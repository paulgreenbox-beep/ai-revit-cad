use crate::actions::{
    ActionSide, ApplicationPoint, Force3, InterfaceIdentity, Moment3, ResultantAction,
    SupportAction,
};
use crate::coordinates::{CoordinateFrame, FrameId, ReferencePoint3};
use crate::source_identity::LoadSourceIdentity;
use crate::units::{
    AccelerationMPerS2, ComputedWeight, ComputedWeightDensity, GravitySpecification,
    MassDensityKgPerM3, MassKg,
};
use crate::validation::ContractError;

fn frame(id: &str) -> CoordinateFrame {
    CoordinateFrame::try_new(
        FrameId::try_new(id).unwrap(),
        FrameId::try_new("declared-anchor").unwrap(),
        [0.0, 0.0, 0.0],
        [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        "synthetic declaration",
    )
    .unwrap()
}

fn point(frame: &CoordinateFrame, coordinates_m: [f64; 3]) -> ReferencePoint3 {
    ReferencePoint3::try_from_m(frame.clone(), coordinates_m).unwrap()
}

fn action(
    frame: &CoordinateFrame,
    application: [f64; 3],
    reference: [f64; 3],
    force: [f64; 3],
    moment: [f64; 3],
) -> SupportAction {
    SupportAction::try_new(
        InterfaceIdentity::try_new("structure", "support", "foundation").unwrap(),
        ActionSide::SupportOnStructure,
        frame.clone(),
        point(frame, application),
        point(frame, reference),
        Force3::try_from_kn(force).unwrap(),
        Moment3::try_from_knm(moment).unwrap(),
        LoadSourceIdentity::try_new("synthetic", "case-1-support-1").unwrap(),
    )
    .unwrap()
}

fn near(actual: [f64; 3], expected: [f64; 3]) {
    for (a, e) in actual.into_iter().zip(expected) {
        assert!((a - e).abs() <= 1e-12 * e.abs().max(1.0), "{a} != {e}");
    }
}

#[test]
fn independent_six_component_foundation_arithmetic_and_roundtrip() {
    let frame = frame("world");
    let initial = action(
        &frame,
        [3.0, 4.0, 2.0],
        [3.0, 4.0, 2.0],
        [4.0, -3.0, 100.0],
        [2.0, 5.0, -7.0],
    );
    let opposite = initial.opposite_side().unwrap();
    let shifted = opposite
        .translate_to(point(&frame, [1.0, 1.0, 0.0]))
        .unwrap();
    near(shifted.force().components_kn(), [-4.0, 3.0, -100.0]);
    near(shifted.moment().components_knm(), [-308.0, 187.0, 25.0]);
    assert_eq!(shifted.application_point(), initial.application_point());
    assert_eq!(shifted.source(), initial.source());
    assert_eq!(shifted.interface(), initial.interface());
    assert_eq!(shifted.side(), ActionSide::StructureOnFoundation);
    // Foundation-specific signs are checked as test arithmetic only, not as an adapter.
    let [fx, fy, fz] = shifted.force().components_kn();
    let [mx, my, mz] = shifted.moment().components_knm();
    assert_eq!(
        [-fz, -mx, my, fx, fy, mz],
        [100.0, 308.0, 187.0, -4.0, 3.0, 25.0]
    );
    let restored = shifted
        .translate_to(initial.moment_reference().clone())
        .unwrap()
        .opposite_side()
        .unwrap();
    near(
        restored.force().components_kn(),
        initial.force().components_kn(),
    );
    near(
        restored.moment().components_knm(),
        initial.moment().components_knm(),
    );
    assert_eq!(restored.application_point(), initial.application_point());
    assert_eq!(restored.moment_reference(), initial.moment_reference());
}

#[test]
fn rebasing_reference_does_not_move_application_point() {
    let frame = frame("world");
    let initial = action(
        &frame,
        [8.0, 4.0, 2.0],
        [0.0, 0.0, 0.0],
        [0.0, 0.0, -10.0],
        [4.0, 5.0, 6.0],
    );
    let shifted = initial
        .translate_to(point(&frame, [1.0, 0.0, 0.0]))
        .unwrap();
    near(shifted.moment().components_knm(), [4.0, -5.0, 6.0]);
    assert_eq!(shifted.application_point(), initial.application_point());
    assert_ne!(shifted.moment_reference(), initial.moment_reference());
    assert_eq!(
        shifted.opposite_side().unwrap().application_point(),
        initial.application_point()
    );
}

#[test]
fn resultant_keeps_unknown_application_point_without_inventing_a_support() {
    let frame = frame("world");
    let resultant = ResultantAction::try_new(
        ActionSide::StructureOnFoundation,
        Some(crate::actions::FoundationId::try_new("foundation").unwrap()),
        frame.clone(),
        ApplicationPoint::Unknown,
        point(&frame, [0.0; 3]),
        Force3::try_from_kn([2.0, 3.0, -7.0]).unwrap(),
        Moment3::try_from_knm([4.0, 5.0, 6.0]).unwrap(),
        vec![LoadSourceIdentity::try_new("synthetic", "ledger-1").unwrap()],
    )
    .unwrap();
    assert_eq!(resultant.application_point(), &ApplicationPoint::Unknown);
    assert_eq!(resultant.force().components_kn(), [2.0, 3.0, -7.0]);
    assert_eq!(resultant.moment().components_knm(), [4.0, 5.0, 6.0]);
}

#[test]
fn vertical_horizontal_and_free_moment_have_expected_independent_values() {
    let frame = frame("world");
    let vertical = action(
        &frame,
        [2.0, 0.0, 0.0],
        [2.0, 0.0, 0.0],
        [0.0, 0.0, -10.0],
        [0.0; 3],
    );
    let shifted = vertical.translate_to(point(&frame, [0.0; 3])).unwrap();
    near(shifted.moment().components_knm(), [0.0, 20.0, 0.0]);
    let horizontal = action(&frame, [0.0; 3], [0.0; 3], [5.0, -2.0, 0.0], [0.0; 3]);
    near(horizontal.force().components_kn(), [5.0, -2.0, 0.0]);
    let couple = action(
        &frame,
        [1.0, 2.0, 3.0],
        [1.0, 2.0, 3.0],
        [0.0; 3],
        [3.0, 4.0, 5.0],
    );
    near(
        couple
            .translate_to(point(&frame, [-2.0, 0.0, 4.0]))
            .unwrap()
            .moment()
            .components_knm(),
        [3.0, 4.0, 5.0],
    );
    assert!(Force3::try_from_kn([f64::NAN, 0.0, 0.0]).is_err());
    assert!(Moment3::try_from_knm([0.0, f64::INFINITY, 0.0]).is_err());
}

#[test]
fn same_local_rh_frame_is_usable_without_interframe_conversion() {
    let rotated = CoordinateFrame::try_new(
        FrameId::try_new("local").unwrap(),
        FrameId::try_new("anchor").unwrap(),
        [4.0, 5.0, 6.0],
        [[0.0, 1.0, 0.0], [-1.0, 0.0, 0.0], [0.0, 0.0, 1.0]],
        "declared synthetic basis",
    )
    .unwrap();
    let source = action(
        &rotated,
        [1.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        [0.0, 2.0, 0.0],
        [0.0; 3],
    );
    near(
        source
            .translate_to(point(&rotated, [0.0; 3]))
            .unwrap()
            .moment()
            .components_knm(),
        [0.0, 0.0, 2.0],
    );
}

#[test]
fn same_id_with_conflicting_frame_or_another_frame_is_refused() {
    let world = frame("world");
    let initial = action(&world, [0.0; 3], [0.0; 3], [1.0, 0.0, 0.0], [0.0; 3]);
    let other = frame("other");
    assert_eq!(
        initial.translate_to(point(&other, [0.0; 3])).unwrap_err(),
        ContractError::FrameMismatch
    );
    let conflicting = CoordinateFrame::try_new(
        FrameId::try_new("world").unwrap(),
        FrameId::try_new("different-anchor").unwrap(),
        [0.0; 3],
        [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        "synthetic declaration",
    )
    .unwrap();
    assert_eq!(
        initial
            .translate_to(point(&conflicting, [0.0; 3]))
            .unwrap_err(),
        ContractError::FrameMismatch
    );
    let different_origin = CoordinateFrame::try_new(
        FrameId::try_new("world").unwrap(),
        FrameId::try_new("declared-anchor").unwrap(),
        [1.0, 0.0, 0.0],
        [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        "synthetic declaration",
    )
    .unwrap();
    assert_eq!(
        initial
            .translate_to(point(&different_origin, [0.0; 3]))
            .unwrap_err(),
        ContractError::FrameMismatch
    );
    assert!(
        CoordinateFrame::try_new(
            FrameId::try_new("bad").unwrap(),
            FrameId::try_new("anchor").unwrap(),
            [0.0; 3],
            [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, -1.0]],
            "synthetic"
        )
        .is_err()
    );
}

#[test]
fn unknown_frame_origin_is_explicit_and_not_assumed_zero() {
    let unknown = CoordinateFrame::try_with_unknown_origin(
        FrameId::try_new("world").unwrap(),
        FrameId::try_new("declared-anchor").unwrap(),
        [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        "synthetic declaration",
    )
    .unwrap();
    assert_eq!(unknown.origin_m(), None);
    let initial = action(
        &unknown,
        [3.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        [0.0, 0.0, -10.0],
        [0.0; 3],
    );
    assert!(initial.translate_to(point(&unknown, [0.0; 3])).is_ok());
    assert_eq!(
        initial
            .translate_to(point(&frame("world"), [0.0; 3]))
            .unwrap_err(),
        ContractError::FrameMismatch
    );
}

#[test]
fn finite_input_can_overflow_but_never_returns_an_action() {
    let frame = frame("world");
    let initial = action(
        &frame,
        [1e200, 0.0, 0.0],
        [1e200, 0.0, 0.0],
        [0.0, 1e200, 0.0],
        [0.0; 3],
    );
    assert!(matches!(
        initial.translate_to(point(&frame, [0.0; 3])),
        Err(ContractError::Overflow(_))
    ));
    assert_eq!(
        initial.application_point().coordinates_m(),
        [1e200, 0.0, 0.0]
    );
}

#[test]
fn mass_weight_requires_explicit_gravity_and_retains_its_provenance() {
    let gravity = GravitySpecification::try_new(
        AccelerationMPerS2::try_new(9.81).unwrap(),
        "synthetic gravity",
    )
    .unwrap();
    let weight =
        ComputedWeight::from_mass(MassKg::try_new(1000.0).unwrap(), gravity.clone()).unwrap();
    assert!((weight.kn() - 9.81).abs() < 1e-12);
    assert_eq!(weight.gravity().provenance(), "synthetic gravity");
    assert_eq!(weight.mass().get(), 1000.0);
    let density = ComputedWeightDensity::from_mass_density(
        MassDensityKgPerM3::try_new(1000.0).unwrap(),
        gravity,
    )
    .unwrap();
    assert!((density.kn_per_m3() - 9.81).abs() < 1e-12);
    assert!(MassKg::try_new(-1.0).is_err());
    assert!(AccelerationMPerS2::try_new(0.0).is_err());
    assert!(AccelerationMPerS2::try_new(f64::NAN).is_err());
    assert!(
        GravitySpecification::try_new(AccelerationMPerS2::try_new(9.81).unwrap(), " ").is_err()
    );
}

#[test]
fn document_revision_operation_and_fingerprint_are_distinct() {
    use crate::source_identity::{
        DocumentIdentity, DocumentRevision, DocumentSourceIdentity, FingerprintCoverage,
        FingerprintDeclaration, FingerprintKind,
    };
    assert!(DocumentIdentity::try_new([0; 16]).is_err());
    let doc = DocumentIdentity::try_new([1; 16]).unwrap();
    let source =
        DocumentSourceIdentity::try_new(doc, DocumentRevision::try_new(0).unwrap(), Some(5))
            .unwrap();
    assert_eq!(source.revision().unwrap().get(), 0);
    assert_eq!(source.source_operation().unwrap().get(), 5);
    assert!(
        DocumentSourceIdentity::try_new(doc, DocumentRevision::try_new(0).unwrap(), Some(0))
            .is_err()
    );
    let unknown = DocumentSourceIdentity::try_with_unknown_revision(doc, Some(5)).unwrap();
    assert_eq!(unknown.revision(), None);
    assert!(
        FingerprintDeclaration::try_new(
            FingerprintKind::Input,
            "sha256",
            "schema",
            "input",
            1,
            31,
            vec![0; 31],
            FingerprintCoverage::unknown()
        )
        .is_err()
    );
    let declared = FingerprintDeclaration::try_new(
        FingerprintKind::Input,
        "sha256",
        "schema",
        "input",
        1,
        32,
        vec![0; 32],
        FingerprintCoverage::unknown(),
    )
    .unwrap();
    assert_eq!(declared.algorithm(), "sha256");
    assert!(!declared.coverage().is_known());
}

#[test]
fn numerical_success_does_not_advance_other_status_axes() {
    use crate::calculation_status::*;
    use crate::source_identity::IdentityScope;
    let evidence = StatusEvidence::try_new(
        IdentityScope::try_new("synthetic", "linear-system").unwrap(),
        "declared residual report",
    )
    .unwrap();
    let status = CalculationStatus::try_new(
        InputValidationStatus::Unknown,
        NumericalExecutionStatus::Completed {
            evidence: evidence.clone(),
        },
        NumericalConvergenceStatus::ResidualsVerified { evidence },
        PhysicalAdmissibilityStatus::Unknown,
        MethodApplicabilityStatus::NotAssessed,
        NormativeVerificationStatus::NotAssessed,
        EngineeringReviewStatus::NotAssessed,
        SourceCurrentnessStatus::Unknown,
    )
    .unwrap();
    assert_eq!(
        status.normative_verification(),
        &NormativeVerificationStatus::NotAssessed
    );
    assert_eq!(
        status.physical_admissibility(),
        &PhysicalAdmissibilityStatus::Unknown
    );
    assert_eq!(
        status.source_currentness(),
        &SourceCurrentnessStatus::Unknown
    );
    assert!(NotApplicableReason::try_new("").is_err());
    assert!(
        StatusEvidence::try_new(IdentityScope::try_new("synthetic", "scope").unwrap(), " ")
            .is_err()
    );
}

#[test]
fn scoped_numerical_facts_and_physical_indeterminacy_are_preserved() {
    use crate::calculation_status::*;
    use crate::source_identity::IdentityScope;
    let evidence = StatusEvidence::try_new(
        IdentityScope::try_new("synthetic", "slice-table").unwrap(),
        "declared diagnostics",
    )
    .unwrap();
    let convergence = NumericalDiagnosticRecord::try_new(
        NumericalDiagnosticKind::Convergence,
        NumericalDiagnosticOutcome::Satisfied,
        evidence.clone(),
        Some(0.00001),
    )
    .unwrap();
    let residual = NumericalDiagnosticRecord::try_new(
        NumericalDiagnosticKind::Residual,
        NumericalDiagnosticOutcome::Satisfied,
        evidence.clone(),
        Some(0.00002),
    )
    .unwrap();
    let envelope = NumericalDiagnosticEnvelope::try_new(
        NumericalConvergenceStatus::Converged {
            evidence: evidence.clone(),
        },
        vec![convergence, residual],
    )
    .unwrap();
    assert_eq!(envelope.records().len(), 2);
    assert_eq!(
        envelope.records()[0].kind(),
        NumericalDiagnosticKind::Convergence
    );
    assert_eq!(
        envelope.records()[1].kind(),
        NumericalDiagnosticKind::Residual
    );
    let indeterminate = PhysicalAdmissibilityStatus::Indeterminate { evidence };
    assert_ne!(indeterminate, PhysicalAdmissibilityStatus::Unknown);
    assert!(
        NumericalDiagnosticRecord::try_new(
            NumericalDiagnosticKind::Residual,
            NumericalDiagnosticOutcome::Indeterminate,
            StatusEvidence::try_new(
                IdentityScope::try_new("synthetic", "scope").unwrap(),
                "declared"
            )
            .unwrap(),
            Some(f64::NAN),
        )
        .is_err()
    );
}

fn weight_provenance(
    namespace: &str,
    key: &str,
    scope: &str,
    objects: Option<Vec<&str>>,
    state: crate::loads::WeightState,
    stage: crate::loads::Stage,
) -> Result<crate::loads::LoadProvenance, ContractError> {
    use crate::loads::{Coverage, LoadProvenance, LoadScope, PhysicalObjectId};
    let coverage = match objects {
        Some(ids) => Coverage::known(
            ids.into_iter()
                .map(|id| PhysicalObjectId::try_new(id).unwrap()),
        )?,
        None => Coverage::unknown(),
    };
    LoadProvenance::try_new(
        LoadSourceIdentity::try_new(namespace, key)?,
        LoadScope::try_new("physical-model", scope)?,
        coverage,
        state,
        stage,
    )
}

#[test]
fn automatic_weight_requires_known_coverage_and_detects_hidden_overlap() {
    use crate::loads::{
        AnalysisSituation, LoadCaseDescriptor, LoadCaseId, Stage, WeightInclusion, WeightState,
    };
    let automatic = WeightState::Include(WeightInclusion::Automatic);
    assert!(matches!(
        weight_provenance(
            "auto",
            "raft",
            "group",
            None,
            automatic,
            Stage::IncludedSelfWeight
        ),
        Err(ContractError::UnknownCoverage)
    ));
    let incoming_unknown = weight_provenance(
        "source-a",
        "reaction",
        "group",
        None,
        WeightState::Unknown,
        Stage::ResultantReaction,
    )
    .unwrap();
    let added = weight_provenance(
        "source-b",
        "new-raft",
        "group",
        Some(vec!["raft-1"]),
        automatic,
        Stage::IncludedSelfWeight,
    )
    .unwrap();
    let situation = AnalysisSituation::synthetic_unverified("G+Q").unwrap();
    assert!(matches!(
        LoadCaseDescriptor::try_new(
            LoadCaseId::try_new("case").unwrap(),
            "case",
            situation.clone(),
            vec![],
            vec![incoming_unknown, added.clone()]
        ),
        Err(ContractError::UnknownCoverage)
    ));
    let included = weight_provenance(
        "another-source",
        "existing-raft",
        "group",
        Some(vec!["raft-1"]),
        WeightState::Include(WeightInclusion::Explicit),
        Stage::ResultantReaction,
    )
    .unwrap();
    assert!(matches!(
        LoadCaseDescriptor::try_new(
            LoadCaseId::try_new("case").unwrap(),
            "case",
            situation.clone(),
            vec![],
            vec![included, added.clone()]
        ),
        Err(ContractError::Duplicate(_))
    ));
    let other_scope_unknown = weight_provenance(
        "other",
        "unknown",
        "another-group",
        None,
        WeightState::Unknown,
        Stage::ResultantReaction,
    )
    .unwrap();
    assert!(matches!(
        LoadCaseDescriptor::try_new(
            LoadCaseId::try_new("case").unwrap(),
            "case",
            situation,
            vec![],
            vec![other_scope_unknown, added]
        ),
        Err(ContractError::UnknownCoverage)
    ));
}

#[test]
fn independent_cases_and_distinct_physical_objects_are_not_multiplied() {
    use crate::loads::{
        AnalysisSituation, LoadCaseDescriptor, LoadCaseId, Stage, WeightInclusion, WeightState,
        validate_load_cases,
    };
    let situation = AnalysisSituation::synthetic_unverified("scenario").unwrap();
    let p = weight_provenance(
        "source",
        "a",
        "building",
        Some(vec!["column-a"]),
        WeightState::Include(WeightInclusion::Explicit),
        Stage::LoadCase,
    )
    .unwrap();
    let q = weight_provenance(
        "other",
        "b",
        "building",
        Some(vec!["column-b"]),
        WeightState::Include(WeightInclusion::Automatic),
        Stage::LoadCase,
    )
    .unwrap();
    let first = LoadCaseDescriptor::try_new(
        LoadCaseId::try_new("G").unwrap(),
        "G",
        situation.clone(),
        vec![],
        vec![p.clone(), q],
    )
    .unwrap();
    let second = LoadCaseDescriptor::try_new(
        LoadCaseId::try_new("Q").unwrap(),
        "Q",
        situation,
        vec![],
        vec![p],
    )
    .unwrap();
    assert!(validate_load_cases(&[first, second]).is_ok());
}

#[test]
fn combination_checks_selected_case_provenance_before_automatic_weight() {
    use crate::loads::{
        AnalysisSituation, CombinationId, CombinationTerm, LoadCaseDescriptor, LoadCaseId,
        LoadCombinationDescriptor, Stage, WeightInclusion, WeightState,
    };
    let situation = AnalysisSituation::synthetic_unverified("G+Q").unwrap();
    let case_id = LoadCaseId::try_new("G").unwrap();
    let unknown = weight_provenance(
        "upstream",
        "reaction",
        "scope",
        None,
        WeightState::Unknown,
        Stage::ResultantReaction,
    )
    .unwrap();
    let lineage = weight_provenance(
        "synthetic",
        "term",
        "scope",
        None,
        WeightState::LineageOnly,
        Stage::Combination,
    )
    .unwrap();
    let automatic = weight_provenance(
        "foundation",
        "raft",
        "scope",
        Some(vec!["raft-1"]),
        WeightState::Include(WeightInclusion::Automatic),
        Stage::IncludedSelfWeight,
    )
    .unwrap();
    let case = LoadCaseDescriptor::try_new(
        case_id.clone(),
        "G",
        situation.clone(),
        vec![],
        vec![unknown],
    )
    .unwrap();
    let term = CombinationTerm::try_new(case_id, 1.0, situation.clone(), vec![lineage]).unwrap();
    let combo = LoadCombinationDescriptor::try_new(
        CombinationId::try_new("G+Q").unwrap(),
        "G+Q",
        situation,
        vec![term],
        vec![automatic],
    )
    .unwrap();
    assert!(matches!(
        combo.validate_against(&[case]),
        Err(ContractError::UnknownCoverage)
    ));
}

fn reaction_context() -> crate::reactions::ReactionAnalysisContext {
    use crate::loads::LoadCaseId;
    use crate::method_identity::MethodIdentity;
    use crate::reactions::{ReactionAnalysisContext, ReactionTarget};
    use crate::source_identity::{
        DocumentIdentity, DocumentRevision, DocumentSourceIdentity, EngineeringInputIdentity,
        EngineeringRequestIdentity, EngineeringResultIdentity, EngineeringSourceIdentity,
        FingerprintCoverage, FingerprintDeclaration, FingerprintKind, IdentityScope, SolverVersion,
    };
    let scope = IdentityScope::try_new("synthetic", "frame").unwrap();
    let fp = |kind, byte| {
        FingerprintDeclaration::try_new(
            kind,
            "sha256",
            "synthetic",
            "test",
            1,
            32,
            vec![byte; 32],
            FingerprintCoverage::unknown(),
        )
        .unwrap()
    };
    let document = DocumentSourceIdentity::try_new(
        DocumentIdentity::try_new([1; 16]).unwrap(),
        DocumentRevision::try_new(0).unwrap(),
        Some(1),
    )
    .unwrap();
    let input =
        EngineeringInputIdentity::try_new(document, scope.clone(), fp(FingerprintKind::Input, 1))
            .unwrap();
    let source = EngineeringSourceIdentity::try_new(
        scope.clone(),
        Some(fp(FingerprintKind::Source, 2)),
        Some(SolverVersion::try_new("synthetic-v1").unwrap()),
        None,
    )
    .unwrap();
    let method = MethodIdentity::try_new("frame", "v1", None, None).unwrap();
    let request = EngineeringRequestIdentity::try_new(
        input,
        scope,
        method,
        Some(fp(FingerprintKind::Request, 3)),
    )
    .unwrap();
    let result = EngineeringResultIdentity::try_new(
        request.clone(),
        fp(FingerprintKind::Result, 4),
        Some(source.clone()),
    )
    .unwrap();
    ReactionAnalysisContext::try_new(
        source,
        request,
        result,
        ReactionTarget::Case(LoadCaseId::try_new("case").unwrap()),
    )
    .unwrap()
}

#[test]
fn shared_reaction_is_one_record_and_may_remain_unallocated() {
    use crate::actions::FoundationId;
    use crate::reactions::{
        FoundationGroupId, FoundationGroupRoute, ReactionLedger, ReactionRecord, RoutingPolicy,
        SectionId, SupportId, SupportOwnership,
    };
    use std::collections::BTreeSet;
    let frame = frame("world");
    let shared = SupportOwnership::shared(vec![
        SectionId::try_new("A").unwrap(),
        SectionId::try_new("B").unwrap(),
    ])
    .unwrap();
    let support = SupportId::try_new("support").unwrap();
    let context = reaction_context();
    let record = ReactionRecord::try_new(
        support.clone(),
        action(&frame, [0.0; 3], [0.0; 3], [0.0, 0.0, 40.0], [0.0; 3]),
        shared,
        context.clone(),
    )
    .unwrap();
    let unallocated = ReactionLedger::try_new(
        vec![record.clone()],
        vec![],
        RoutingPolicy::SectionExclusiveGroups,
    )
    .unwrap();
    assert_eq!(unallocated.unallocated_records().count(), 1);
    assert!(unallocated.require_provided_routes().is_err());
    let group = FoundationGroupId::try_new("common").unwrap();
    let incomplete = FoundationGroupRoute::try_new(
        support.clone(),
        group.clone(),
        FoundationId::try_new("foundation").unwrap(),
        vec![SectionId::try_new("A").unwrap()],
    )
    .unwrap();
    assert!(
        ReactionLedger::try_new(
            vec![record.clone()],
            vec![incomplete],
            RoutingPolicy::SectionExclusiveGroups
        )
        .is_err()
    );
    let route = FoundationGroupRoute::try_new(
        support.clone(),
        group.clone(),
        FoundationId::try_new("foundation").unwrap(),
        vec![
            SectionId::try_new("A").unwrap(),
            SectionId::try_new("B").unwrap(),
        ],
    )
    .unwrap();
    let routed = ReactionLedger::try_new(
        vec![record],
        vec![route],
        RoutingPolicy::SectionExclusiveGroups,
    )
    .unwrap();
    assert!(routed.require_provided_routes().is_ok());
    assert!(
        routed
            .checked_ready(&BTreeSet::from([support]), &context)
            .is_ok()
    );
    assert_eq!(routed.routed_to_group(&group).count(), 1);
}
