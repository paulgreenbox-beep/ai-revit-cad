//! Immutable load-case descriptors and physical-coverage provenance.
//!
//! These values describe supplied inputs. They do not choose normative
//! coefficients, infer physical disjointness from source names, or run a solver.

use crate::actions::SupportAction;
use crate::source_identity::LoadSourceIdentity;
use crate::validation::{ContractError, checked_text, finite};

/// A typed identity for one load case.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LoadCaseId(String);

impl LoadCaseId {
    pub fn try_new(value: impl Into<String>) -> Result<Self, ContractError> {
        Ok(Self(checked_text(value.into(), "load case id")?))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A typed identity for one load combination.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CombinationId(String);

impl CombinationId {
    pub fn try_new(value: impl Into<String>) -> Result<Self, ContractError> {
        Ok(Self(checked_text(value.into(), "load combination id")?))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A typed identity for one load contribution.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LoadContributionId(String);

impl LoadContributionId {
    pub fn try_new(value: impl Into<String>) -> Result<Self, ContractError> {
        Ok(Self(checked_text(value.into(), "load contribution id")?))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The declared calculation stage of a contribution. Stage is retained as
/// provenance; it is not evidence that physical weight at another stage is
/// disjoint or absent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Stage {
    SourceElement,
    LoadCase,
    Combination,
    ResultantReaction,
    IncludedSelfWeight,
}

/// Whether self-weight is included, excluded, or unresolved in this record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WeightState {
    /// Self-weight is numerically included by the indicated path.
    Include(WeightInclusion),
    /// This record explicitly excludes self-weight.
    Exclude,
    /// Self-weight has no meaning for this record.
    NotApplicable,
    /// This record carries lineage only; it contributes no numerical weight.
    LineageOnly,
    /// The source does not establish whether self-weight is included.
    Unknown,
}

/// Whether a weight inclusion was authored explicitly or added automatically.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WeightInclusion {
    Explicit,
    Automatic,
}

/// An immutable declared identity for one physical object.
///
/// Use this only when the identity denotes the exact physical entity. Different
/// source keys or arbitrary unique labels do not establish disjoint physical
/// coverage; use unknown coverage when exact object identity is not established.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PhysicalObjectId(String);

impl PhysicalObjectId {
    pub fn try_new(value: impl Into<String>) -> Result<Self, ContractError> {
        Ok(Self(checked_text(value.into(), "physical object id")?))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Explicit namespace and key for interpreting physical-object coverage.
///
/// This coverage namespace is separate from LoadSourceIdentity.namespace().
/// It must identify the physical-object identity domain; the constructor never
/// assumes that a source namespace is the same thing.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LoadScope {
    coverage_namespace: String,
    key: String,
}

impl LoadScope {
    pub fn try_new(
        coverage_namespace: impl Into<String>,
        key: impl Into<String>,
    ) -> Result<Self, ContractError> {
        Ok(Self {
            coverage_namespace: checked_text(coverage_namespace.into(), "load coverage namespace")?,
            key: checked_text(key.into(), "load scope key")?,
        })
    }

    pub fn coverage_namespace(&self) -> &str {
        &self.coverage_namespace
    }

    pub fn key(&self) -> &str {
        &self.key
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum CoverageValue<T> {
    Known(Vec<T>),
    Unknown,
}

/// A checked, immutable physical-coverage declaration.
///
/// Known IDs are sorted and duplicate-free. This validates representation only;
/// callers should use Known only with an exact physical inventory. Unique source
/// IDs alone do not prove disjoint physical coverage.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Coverage<T> {
    value: CoverageValue<T>,
}

impl<T: Ord> Coverage<T> {
    /// Declares an exact set of physical objects and stores it in sorted order.
    pub fn known(objects: impl IntoIterator<Item = T>) -> Result<Self, ContractError> {
        let mut objects: Vec<T> = objects.into_iter().collect();
        objects.sort();
        if objects.windows(2).any(|pair| pair[0] == pair[1]) {
            return Err(ContractError::Duplicate("coverage object id"));
        }
        Ok(Self {
            value: CoverageValue::Known(objects),
        })
    }
}

impl<T> Coverage<T> {
    /// Preserves unknown coverage explicitly.
    pub fn unknown() -> Self {
        Self {
            value: CoverageValue::Unknown,
        }
    }

    pub fn known_ids(&self) -> Option<&[T]> {
        match &self.value {
            CoverageValue::Known(ids) => Some(ids),
            CoverageValue::Unknown => None,
        }
    }

    pub fn is_unknown(&self) -> bool {
        matches!(&self.value, CoverageValue::Unknown)
    }
}

/// Provenance for one supplied load contribution.
///
/// The source namespace/key identify lineage; they do not partition physical
/// overlap checks. Coverage is interpreted only inside LoadScope.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoadProvenance {
    source_identity: LoadSourceIdentity,
    scope: LoadScope,
    physical_objects: Coverage<PhysicalObjectId>,
    weight_state: WeightState,
    stage: Stage,
}

impl LoadProvenance {
    pub fn try_new(
        source_identity: LoadSourceIdentity,
        scope: LoadScope,
        physical_objects: Coverage<PhysicalObjectId>,
        weight_state: WeightState,
        stage: Stage,
    ) -> Result<Self, ContractError> {
        if matches!(weight_state, WeightState::Include(_)) {
            let Some(objects) = physical_objects.known_ids() else {
                return Err(ContractError::UnknownCoverage);
            };
            if objects.is_empty() {
                return Err(ContractError::UnknownCoverage);
            }
        }

        Ok(Self {
            source_identity,
            scope,
            physical_objects,
            weight_state,
            stage,
        })
    }

    pub fn source_identity(&self) -> &LoadSourceIdentity {
        &self.source_identity
    }

    /// Namespace of the source identity. It is distinct from the coverage
    /// namespace in LoadScope and is not used to infer physical disjointness.
    pub fn namespace(&self) -> &str {
        self.source_identity.namespace()
    }

    pub fn scope(&self) -> &LoadScope {
        &self.scope
    }

    pub fn physical_objects(&self) -> &Coverage<PhysicalObjectId> {
        &self.physical_objects
    }

    pub fn weight_state(&self) -> WeightState {
        self.weight_state
    }

    pub fn stage(&self) -> Stage {
        self.stage
    }
}

/// The descriptor always makes its evidential status explicit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SituationKind {
    Synthetic,
    Declared,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SituationVerification {
    Unverified,
}

/// A checked situation. Both synthetic and declared situations remain
/// explicitly unverified; a declared ULS/SLS label does not verify its factors.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AnalysisSituation {
    id: String,
    kind: SituationKind,
    verification: SituationVerification,
}

impl AnalysisSituation {
    pub fn synthetic_unverified(id: impl Into<String>) -> Result<Self, ContractError> {
        Self::try_with_kind(id, SituationKind::Synthetic)
    }

    pub fn declared_unverified(id: impl Into<String>) -> Result<Self, ContractError> {
        Self::try_with_kind(id, SituationKind::Declared)
    }

    fn try_with_kind(id: impl Into<String>, kind: SituationKind) -> Result<Self, ContractError> {
        Ok(Self {
            id: checked_text(id.into(), "analysis situation id")?,
            kind,
            verification: SituationVerification::Unverified,
        })
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn kind(&self) -> SituationKind {
        self.kind
    }

    pub fn verification(&self) -> SituationVerification {
        self.verification
    }
}

/// A contribution payload represented by this Phase 1 module.
#[derive(Clone, Debug, PartialEq)]
pub enum ContributionData {
    /// A typed six-component action with explicit side, frame, points, and source.
    Action(SupportAction),
    /// A contribution exists but its physical load data is unspecified, not zero.
    Unspecified,
}

/// One immutable contribution attached to one typed case.
#[derive(Clone, Debug, PartialEq)]
pub struct LoadContribution {
    id: LoadContributionId,
    case_id: LoadCaseId,
    data: ContributionData,
    provenance: LoadProvenance,
}

impl LoadContribution {
    pub fn try_new(
        id: LoadContributionId,
        case_id: LoadCaseId,
        data: ContributionData,
        provenance: LoadProvenance,
    ) -> Result<Self, ContractError> {
        if let ContributionData::Action(action) = &data {
            if action.source() != provenance.source_identity() {
                return Err(ContractError::Unsupported(
                    "contribution action source differs from its provenance",
                ));
            }
            if provenance.weight_state() == WeightState::LineageOnly {
                return Err(ContractError::InvalidOwnership(
                    "action contribution cannot be marked lineage-only",
                ));
            }
        }
        Ok(Self {
            id,
            case_id,
            data,
            provenance,
        })
    }

    pub fn id(&self) -> &LoadContributionId {
        &self.id
    }

    pub fn case_id(&self) -> &LoadCaseId {
        &self.case_id
    }

    pub fn data(&self) -> &ContributionData {
        &self.data
    }

    pub fn provenance(&self) -> &LoadProvenance {
        &self.provenance
    }
}

/// One immutable load case. The name is descriptive and has no normative meaning.
#[derive(Clone, Debug, PartialEq)]
pub struct LoadCaseDescriptor {
    id: LoadCaseId,
    name: String,
    situation: AnalysisSituation,
    contributions: Vec<LoadContribution>,
    provenance: Vec<LoadProvenance>,
}

impl LoadCaseDescriptor {
    pub fn try_new(
        id: LoadCaseId,
        name: impl Into<String>,
        situation: AnalysisSituation,
        contributions: Vec<LoadContribution>,
        provenance: Vec<LoadProvenance>,
    ) -> Result<Self, ContractError> {
        let name = checked_text(name.into(), "load case name")?;
        if contributions.is_empty() && provenance.is_empty() {
            return Err(ContractError::Unsupported(
                "load case requires a contribution or explicit provenance",
            ));
        }

        for (index, contribution) in contributions.iter().enumerate() {
            if contribution.case_id != id {
                return Err(ContractError::InvalidOwnership(
                    "contribution belongs to a different load case",
                ));
            }
            if contributions[..index]
                .iter()
                .any(|prior| prior.id == contribution.id)
            {
                return Err(ContractError::Duplicate("load contribution id"));
            }
        }

        let entries = case_provenance_refs(&contributions, &provenance);
        validate_weight_provenance(&entries)?;

        Ok(Self {
            id,
            name,
            situation,
            contributions,
            provenance,
        })
    }

    pub fn id(&self) -> &LoadCaseId {
        &self.id
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn situation(&self) -> &AnalysisSituation {
        &self.situation
    }

    pub fn contributions(&self) -> &[LoadContribution] {
        &self.contributions
    }

    pub fn provenance(&self) -> &[LoadProvenance] {
        &self.provenance
    }
}

/// An explicitly supplied coefficient and its source case context.
#[derive(Clone, Debug, PartialEq)]
pub struct CombinationTerm {
    case_id: LoadCaseId,
    coefficient: f64,
    case_context: AnalysisSituation,
    provenance: Vec<LoadProvenance>,
}

impl CombinationTerm {
    pub fn try_new(
        case_id: LoadCaseId,
        coefficient: f64,
        case_context: AnalysisSituation,
        provenance: Vec<LoadProvenance>,
    ) -> Result<Self, ContractError> {
        let coefficient = finite(coefficient, "combination coefficient")?;
        if provenance.is_empty() {
            return Err(ContractError::Unsupported(
                "combination term requires explicit provenance",
            ));
        }
        let entries: Vec<&LoadProvenance> = provenance.iter().collect();
        validate_weight_provenance(&entries)?;

        Ok(Self {
            case_id,
            coefficient,
            case_context,
            provenance,
        })
    }

    pub fn case_id(&self) -> &LoadCaseId {
        &self.case_id
    }

    pub fn coefficient(&self) -> f64 {
        self.coefficient
    }

    pub fn case_context(&self) -> &AnalysisSituation {
        &self.case_context
    }

    pub fn provenance(&self) -> &[LoadProvenance] {
        &self.provenance
    }
}

/// An immutable combination with explicit terms and an unverified situation.
///
/// No coefficient is generated. A zero coefficient is retained and checked
/// conservatively because no zero-term exclusion policy is defined here.
#[derive(Clone, Debug, PartialEq)]
pub struct LoadCombinationDescriptor {
    id: CombinationId,
    name: String,
    situation: AnalysisSituation,
    terms: Vec<CombinationTerm>,
    provenance: Vec<LoadProvenance>,
}

/// Borrowed proof that a combination was validated against these selected
/// cases. Its fields are private and it has no unchecked public constructor.
#[derive(Clone, Debug)]
pub struct CheckedSelection<'a> {
    combination: &'a LoadCombinationDescriptor,
    cases: Vec<&'a LoadCaseDescriptor>,
}

impl<'a> CheckedSelection<'a> {
    pub fn combination(&self) -> &'a LoadCombinationDescriptor {
        self.combination
    }

    pub fn cases(&self) -> &[&'a LoadCaseDescriptor] {
        &self.cases
    }
}

impl LoadCombinationDescriptor {
    pub fn try_new(
        id: CombinationId,
        name: impl Into<String>,
        situation: AnalysisSituation,
        terms: Vec<CombinationTerm>,
        provenance: Vec<LoadProvenance>,
    ) -> Result<Self, ContractError> {
        let name = checked_text(name.into(), "load combination name")?;
        if terms.is_empty() {
            return Err(ContractError::Unsupported(
                "load combination requires at least one explicit term",
            ));
        }
        if provenance.is_empty() {
            return Err(ContractError::Unsupported(
                "load combination requires explicit provenance",
            ));
        }

        for (index, term) in terms.iter().enumerate() {
            if term.case_context != situation {
                return Err(ContractError::Unsupported(
                    "combination term context differs from combination situation",
                ));
            }
            if terms[..index]
                .iter()
                .any(|prior| prior.case_id == term.case_id)
            {
                return Err(ContractError::Duplicate("combination case term"));
            }
        }
        let entries: Vec<&LoadProvenance> = provenance.iter().collect();
        validate_weight_provenance(&entries)?;

        Ok(Self {
            id,
            name,
            situation,
            terms,
            provenance,
        })
    }

    /// Validates references and compares physical-weight coverage only after
    /// these cases are concretely selected by this combination. Different
    /// uncombined cases are never compared. Source namespaces/keys and stage
    /// labels do not establish disjointness. Zero-coefficient terms remain in
    /// this check until a separate explicit zero-term policy exists.
    pub fn validate_against<'a>(
        &'a self,
        cases: &'a [LoadCaseDescriptor],
    ) -> Result<CheckedSelection<'a>, ContractError> {
        validate_load_cases(cases)?;

        let mut selected_provenance: Vec<&LoadProvenance> = self.provenance.iter().collect();
        let mut selected_cases = Vec::with_capacity(self.terms.len());

        for term in &self.terms {
            let Some(case) = cases.iter().find(|case| case.id == term.case_id) else {
                return Err(ContractError::Unsupported(
                    "combination references an unknown load case",
                ));
            };
            if case.situation != term.case_context || case.situation != self.situation {
                return Err(ContractError::Unsupported(
                    "combination case situation does not match its declared context",
                ));
            }

            selected_cases.push(case);
            selected_provenance.extend(term.provenance.iter());
            selected_provenance.extend(case.provenance.iter());
            selected_provenance.extend(
                case.contributions
                    .iter()
                    .map(|contribution| &contribution.provenance),
            );
        }

        // A contribution with no specified numerical payload cannot support
        // a checked analysis selection. Keep it in raw descriptors for
        // preservation and review, but fail closed before any selection is
        // returned, independent of its self-weight state or other entries.
        if selected_cases
            .iter()
            .flat_map(|case| &case.contributions)
            .any(|contribution| matches!(contribution.data(), ContributionData::Unspecified))
        {
            return Err(ContractError::UnknownPayload);
        }

        validate_weight_provenance(&selected_provenance)?;
        Ok(CheckedSelection {
            combination: self,
            cases: selected_cases,
        })
    }

    pub fn id(&self) -> &CombinationId {
        &self.id
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn situation(&self) -> &AnalysisSituation {
        &self.situation
    }

    pub fn terms(&self) -> &[CombinationTerm] {
        &self.terms
    }

    pub fn provenance(&self) -> &[LoadProvenance] {
        &self.provenance
    }
}

/// Rejects duplicate typed case identities only. Physical overlap between
/// cases is deferred until a concrete LoadCombinationDescriptor selects them.
pub fn validate_load_cases(cases: &[LoadCaseDescriptor]) -> Result<(), ContractError> {
    for (index, case) in cases.iter().enumerate() {
        if cases[..index].iter().any(|prior| prior.id == case.id) {
            return Err(ContractError::Duplicate("load case id"));
        }
    }
    Ok(())
}

/// Rejects duplicate typed combination identities.
pub fn validate_load_combinations(
    combinations: &[LoadCombinationDescriptor],
) -> Result<(), ContractError> {
    for (index, combination) in combinations.iter().enumerate() {
        if combinations[..index]
            .iter()
            .any(|prior| prior.id == combination.id)
        {
            return Err(ContractError::Duplicate("load combination id"));
        }
    }
    Ok(())
}

fn case_provenance_refs<'a>(
    contributions: &'a [LoadContribution],
    provenance: &'a [LoadProvenance],
) -> Vec<&'a LoadProvenance> {
    let mut entries: Vec<&LoadProvenance> = provenance.iter().collect();
    entries.extend(
        contributions
            .iter()
            .map(|contribution| &contribution.provenance),
    );
    entries
}

/// Checks physical self-weight overlap inside one declared case/context or one
/// concrete combination. Scope and situation/case are supplied by the caller.
/// Different source identities and stages are deliberately not treated as
/// disjointness evidence. LineageOnly does not represent a numerical inclusion.
fn validate_weight_provenance(entries: &[&LoadProvenance]) -> Result<(), ContractError> {
    for left_index in 0..entries.len() {
        let left = entries[left_index];
        for right in &entries[(left_index + 1)..] {
            if matches!(
                left.weight_state,
                WeightState::Exclude | WeightState::NotApplicable | WeightState::LineageOnly
            ) || matches!(
                right.weight_state,
                WeightState::Exclude | WeightState::NotApplicable | WeightState::LineageOnly
            ) {
                continue;
            }

            // Distinct scope labels are not evidence that the underlying
            // physical entities are disjoint. Without a shared identity
            // domain or explicit proof, overlap cannot be decided.
            if left.scope != right.scope {
                return Err(ContractError::UnknownCoverage);
            }

            if left.weight_state == WeightState::Unknown
                || right.weight_state == WeightState::Unknown
            {
                return Err(ContractError::UnknownCoverage);
            }

            let left_objects = left
                .physical_objects
                .known_ids()
                .ok_or(ContractError::UnknownCoverage)?;
            let right_objects = right
                .physical_objects
                .known_ids()
                .ok_or(ContractError::UnknownCoverage)?;

            if left_objects
                .iter()
                .any(|object| right_objects.binary_search(object).is_ok())
            {
                return Err(ContractError::Duplicate("physical self-weight coverage"));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actions::{ActionSide, Force3, InterfaceIdentity, Moment3};
    use crate::coordinates::{CoordinateFrame, FrameId, ReferencePoint3};

    fn source(key: &str) -> crate::source_identity::LoadSourceIdentity {
        crate::source_identity::LoadSourceIdentity::try_new("loads-test", key).unwrap()
    }

    fn lineage_provenance(key: &str, weight_state: WeightState) -> LoadProvenance {
        LoadProvenance::try_new(
            source(key),
            LoadScope::try_new("physical-object-domain", "test-scope").unwrap(),
            Coverage::unknown(),
            weight_state,
            Stage::SourceElement,
        )
        .unwrap()
    }

    fn action(
        source_identity: &crate::source_identity::LoadSourceIdentity,
    ) -> crate::actions::SupportAction {
        action_with_force(source_identity, [0.0; 3])
    }

    fn action_with_force(
        source_identity: &crate::source_identity::LoadSourceIdentity,
        force_kn: [f64; 3],
    ) -> crate::actions::SupportAction {
        let frame = CoordinateFrame::try_new(
            FrameId::try_new("action-frame").unwrap(),
            FrameId::try_new("anchor-frame").unwrap(),
            [0.0; 3],
            [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            "test declaration",
        )
        .unwrap();
        let point = |coordinates| ReferencePoint3::try_from_m(frame.clone(), coordinates).unwrap();
        let application_point = point([0.0; 3]);
        let moment_reference = point([0.0; 3]);

        crate::actions::SupportAction::try_new(
            InterfaceIdentity::try_new("structure", "support", "foundation").unwrap(),
            ActionSide::SupportOnStructure,
            frame,
            application_point,
            moment_reference,
            Force3::try_from_kn(force_kn).unwrap(),
            Moment3::try_from_knm([0.0; 3]).unwrap(),
            source_identity.clone(),
        )
        .unwrap()
    }

    fn combination_and_case() -> (LoadCombinationDescriptor, LoadCaseDescriptor) {
        let situation = AnalysisSituation::synthetic_unverified("test-situation").unwrap();
        let case_id = LoadCaseId::try_new("test-case").unwrap();
        let case = LoadCaseDescriptor::try_new(
            case_id.clone(),
            "Test case",
            situation.clone(),
            Vec::new(),
            vec![lineage_provenance("case", WeightState::LineageOnly)],
        )
        .unwrap();
        let term = CombinationTerm::try_new(
            case_id,
            1.0,
            situation.clone(),
            vec![lineage_provenance("term", WeightState::LineageOnly)],
        )
        .unwrap();
        let combination = LoadCombinationDescriptor::try_new(
            CombinationId::try_new("test-combination").unwrap(),
            "Test combination",
            situation,
            vec![term],
            vec![lineage_provenance("combination", WeightState::LineageOnly)],
        )
        .unwrap();
        (combination, case)
    }

    #[test]
    fn action_contribution_rejects_lineage_only_weight_state() {
        let action_source = source("action");
        let contribution = LoadContribution::try_new(
            LoadContributionId::try_new("action-contribution").unwrap(),
            LoadCaseId::try_new("action-case").unwrap(),
            ContributionData::Action(action(&action_source)),
            lineage_provenance("action", WeightState::LineageOnly),
        );

        assert!(matches!(
            contribution,
            Err(crate::validation::ContractError::InvalidOwnership(_))
        ));
    }

    #[test]
    fn action_contribution_allows_explicit_excluded_or_not_applicable_weight() {
        for (suffix, state) in [
            ("excluded", WeightState::Exclude),
            ("not-applicable", WeightState::NotApplicable),
        ] {
            let action_source = source(suffix);
            let contribution = LoadContribution::try_new(
                LoadContributionId::try_new(format!("action-{suffix}")).unwrap(),
                LoadCaseId::try_new(format!("case-{suffix}")).unwrap(),
                ContributionData::Action(action(&action_source)),
                lineage_provenance(suffix, state),
            );
            assert!(contribution.is_ok(), "{suffix} should be an explicit claim");
        }
    }

    #[test]
    fn validate_against_returns_checked_selection_for_valid_case() {
        let (combination, case) = combination_and_case();
        let checked = combination
            .validate_against(std::slice::from_ref(&case))
            .unwrap();

        assert_eq!(checked.combination().id(), combination.id());
        assert_eq!(checked.cases().len(), 1);
        assert_eq!(checked.cases()[0].id(), case.id());
    }

    #[test]
    fn validate_against_rejects_missing_case_without_checked_selection() {
        let (combination, _case) = combination_and_case();
        let result = combination.validate_against(&[]);

        assert!(matches!(
            result,
            Err(crate::validation::ContractError::Unsupported(_))
        ));
    }

    #[test]
    fn unspecified_lineage_only_payload_is_preserved_in_raw_case() {
        let situation =
            AnalysisSituation::synthetic_unverified("unknown-payload-situation").unwrap();
        let case_id = LoadCaseId::try_new("unknown-payload-case").unwrap();
        let contribution = LoadContribution::try_new(
            LoadContributionId::try_new("unknown-payload-contribution").unwrap(),
            case_id.clone(),
            ContributionData::Unspecified,
            lineage_provenance("unknown-payload", WeightState::LineageOnly),
        )
        .unwrap();

        let case = LoadCaseDescriptor::try_new(
            case_id,
            "Preserved raw case",
            situation,
            vec![contribution],
            Vec::new(),
        )
        .unwrap();

        assert!(matches!(
            case.contributions()[0].data(),
            ContributionData::Unspecified
        ));
    }

    #[test]
    fn selected_unspecified_payload_is_rejected_even_with_lineage_only_weight() {
        let situation =
            AnalysisSituation::synthetic_unverified("selected-unknown-situation").unwrap();
        let case_id = LoadCaseId::try_new("selected-unknown-case").unwrap();
        let contribution = LoadContribution::try_new(
            LoadContributionId::try_new("selected-unknown-contribution").unwrap(),
            case_id.clone(),
            ContributionData::Unspecified,
            lineage_provenance("selected-unknown", WeightState::LineageOnly),
        )
        .unwrap();
        let case = LoadCaseDescriptor::try_new(
            case_id.clone(),
            "Unknown selected case",
            situation.clone(),
            vec![contribution],
            Vec::new(),
        )
        .unwrap();
        let term = CombinationTerm::try_new(
            case_id,
            1.0,
            situation.clone(),
            vec![lineage_provenance(
                "selected-unknown-term",
                WeightState::LineageOnly,
            )],
        )
        .unwrap();
        let combination = LoadCombinationDescriptor::try_new(
            CombinationId::try_new("selected-unknown-combination").unwrap(),
            "Combination with unknown payload",
            situation,
            vec![term],
            vec![lineage_provenance(
                "selected-unknown-combination",
                WeightState::LineageOnly,
            )],
        )
        .unwrap();

        let selected_cases = [case];
        let result = combination.validate_against(&selected_cases);

        assert!(matches!(
            result,
            Err(crate::validation::ContractError::UnknownPayload)
        ));
    }

    #[test]
    fn selected_unspecified_payload_is_rejected_alongside_automatic_weight() {
        let situation =
            AnalysisSituation::synthetic_unverified("unknown-plus-auto-situation").unwrap();
        let case_id = LoadCaseId::try_new("unknown-plus-auto-case").unwrap();
        let contribution = LoadContribution::try_new(
            LoadContributionId::try_new("unknown-plus-auto-contribution").unwrap(),
            case_id.clone(),
            ContributionData::Unspecified,
            lineage_provenance("unknown-plus-auto-contribution", WeightState::LineageOnly),
        )
        .unwrap();
        let automatic_weight = LoadProvenance::try_new(
            source("unknown-plus-auto-weight"),
            LoadScope::try_new("physical-object-domain", "test-scope").unwrap(),
            Coverage::known([PhysicalObjectId::try_new("foundation-object").unwrap()]).unwrap(),
            WeightState::Include(WeightInclusion::Automatic),
            Stage::IncludedSelfWeight,
        )
        .unwrap();
        let case = LoadCaseDescriptor::try_new(
            case_id.clone(),
            "Unknown payload plus auto weight",
            situation.clone(),
            vec![contribution],
            vec![automatic_weight],
        )
        .unwrap();
        let term = CombinationTerm::try_new(
            case_id,
            1.0,
            situation.clone(),
            vec![lineage_provenance(
                "unknown-plus-auto-term",
                WeightState::LineageOnly,
            )],
        )
        .unwrap();
        let combination = LoadCombinationDescriptor::try_new(
            CombinationId::try_new("unknown-plus-auto-combination").unwrap(),
            "Combination with unknown payload and automatic weight",
            situation,
            vec![term],
            vec![lineage_provenance(
                "unknown-plus-auto-combination",
                WeightState::LineageOnly,
            )],
        )
        .unwrap();

        let selected_cases = [case];
        let result = combination.validate_against(&selected_cases);

        assert!(matches!(
            result,
            Err(crate::validation::ContractError::UnknownPayload)
        ));
    }

    #[test]
    fn selected_known_action_payload_returns_checked_selection() {
        let situation = AnalysisSituation::synthetic_unverified("known-action-situation").unwrap();
        let case_id = LoadCaseId::try_new("known-action-case").unwrap();
        let action_source = source("known-action");
        let action_provenance = LoadProvenance::try_new(
            action_source.clone(),
            LoadScope::try_new("physical-object-domain", "test-scope").unwrap(),
            Coverage::unknown(),
            WeightState::NotApplicable,
            Stage::SourceElement,
        )
        .unwrap();
        let contribution = LoadContribution::try_new(
            LoadContributionId::try_new("known-action-contribution").unwrap(),
            case_id.clone(),
            ContributionData::Action(action_with_force(&action_source, [12.0, 0.0, 0.0])),
            action_provenance,
        )
        .unwrap();
        let case = LoadCaseDescriptor::try_new(
            case_id.clone(),
            "Known action case",
            situation.clone(),
            vec![contribution],
            Vec::new(),
        )
        .unwrap();
        let term = CombinationTerm::try_new(
            case_id,
            1.0,
            situation.clone(),
            vec![lineage_provenance(
                "known-action-term",
                WeightState::LineageOnly,
            )],
        )
        .unwrap();
        let combination = LoadCombinationDescriptor::try_new(
            CombinationId::try_new("known-action-combination").unwrap(),
            "Combination with known action",
            situation,
            vec![term],
            vec![lineage_provenance(
                "known-action-combination",
                WeightState::LineageOnly,
            )],
        )
        .unwrap();

        let selected_cases = [case];
        let checked = combination.validate_against(&selected_cases).unwrap();

        assert_eq!(checked.cases().len(), 1);
        assert!(matches!(
            checked.cases()[0].contributions()[0].data(),
            ContributionData::Action(_)
        ));
    }
}
