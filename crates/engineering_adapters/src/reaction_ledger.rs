//! Source-bound support reactions and legacy-compatible origin totals.
//!
//! Numeric scope and input completeness come from the Gate 2.2 envelope.
//! Rich declaration availability remains separate from a complete raw roster.
//! No Core types, Document access, solver execution, persisted schema or serde.

mod context_binding;
mod context_budget;

use crate::configured_input::{NumericInputEnvelope, ProjectionRequest};
use engineering_contracts::actions::{
    ActionSide, Force3, FoundationId as ContractFoundationId, InterfaceIdentity, Moment3,
    SupportAction,
};
use engineering_contracts::coordinates::{CoordinateFrame, FrameId, ReferencePoint3};
use engineering_contracts::reactions::{
    CheckedReactionLedger, FoundationGroupId, FoundationGroupRoute, ReactionAnalysisContext,
    ReactionLedger, ReactionRecord, RoutingPolicy, SectionId, SupportId, SupportOwnership,
};
use engineering_contracts::source_identity::{EngineeringInputIdentity, LoadSourceIdentity};
use engineering_contracts::validation::ContractError;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use structural_configurator::{ConfiguratorError, GeneratedNode, SemanticId};
use structural_core::{AnalysisTarget, StructuralAnalysisResult, StructuralError};

const MAX_BYTES: usize = 16 << 20;
const MAX_ITEMS: usize = 100_000;
const MAX_GROUPS: usize = 64; // existing Core configured-source group admission

/// Pure group membership view: no raft input/reference point or Core type.
#[derive(Clone, Copy, Debug)]
pub struct FoundationGroupView<'a> {
    pub foundation_id: &'a foundation_core::FoundationId,
    pub member_section_ids: &'a BTreeSet<SemanticId>,
}

/// Borrowed actual producer fields projected by Core from its validated
/// snapshot. No method identity is inferred from this solver-version string.
#[derive(Clone, Copy, Debug)]
pub struct ProducerDeclarationView<'a> {
    pub source_manifest_sha256: &'a str,
    pub executable_sha256: Option<&'a str>,
    pub solver_version: &'a str,
}

/// Metadata declared by the actual caller after existing snapshot validation.
/// Digests below must be computed over the exact Core-owned payloads specified
/// in API_CONTRACT.md. This view does not authenticate those declarations.
#[derive(Clone, Copy, Debug)]
pub enum ContextBindingView<'a> {
    Available {
        context: &'a ReactionAnalysisContext,
        request_sha256: &'a str,
        result_sha256: &'a str,
        producer: ProducerDeclarationView<'a>,
        /// Actual request descriptor; hashed and checked against numeric scope.
        request: ProjectionRequest<'a>,
    },
    /// Preserve the legacy projection without inventing missing method/source
    /// declarations. This is separate from an available but unallocated ledger.
    Unavailable(&'static str),
}

#[derive(Clone, Debug, PartialEq)]
pub enum ReactionLedgerError {
    Structural(StructuralError),
    Configurator(ConfiguratorError),
    Contract(ContractError),
    Resource {
        field: &'static str,
        reason: &'static str,
    },
    Binding {
        field: &'static str,
        reason: &'static str,
    },
    IncompleteGroup {
        foundation_id: foundation_core::FoundationId,
        reason: &'static str,
    },
    ContextUnavailable(&'static str),
}

impl From<StructuralError> for ReactionLedgerError {
    fn from(value: StructuralError) -> Self {
        Self::Structural(value)
    }
}
impl From<ConfiguratorError> for ReactionLedgerError {
    fn from(value: ConfiguratorError) -> Self {
        Self::Configurator(value)
    }
}
impl From<ContractError> for ReactionLedgerError {
    fn from(value: ContractError) -> Self {
        Self::Contract(value)
    }
}
impl fmt::Display for ReactionLedgerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Structural(e) => fmt::Display::fmt(e, f),
            Self::Configurator(e) => fmt::Display::fmt(e, f),
            Self::Contract(e) => write!(f, "reaction contract: {e}"),
            Self::Resource { field, reason } => write!(f, "reaction resource {field}: {reason}"),
            Self::Binding { field, reason } => write!(f, "reaction binding {field}: {reason}"),
            Self::IncompleteGroup {
                foundation_id,
                reason,
            } => {
                write!(f, "reaction group {foundation_id}: {reason}")
            }
            Self::ContextUnavailable(reason) => write!(f, "reaction context unavailable: {reason}"),
        }
    }
}
impl std::error::Error for ReactionLedgerError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Structural(e) => Some(e),
            Self::Configurator(e) => Some(e),
            Self::Contract(e) => Some(e),
            _ => None,
        }
    }
}

fn binding(field: &'static str, reason: &'static str) -> ReactionLedgerError {
    ReactionLedgerError::Binding { field, reason }
}
fn resource(field: &'static str, reason: &'static str) -> ReactionLedgerError {
    ReactionLedgerError::Resource { field, reason }
}

/// Ordinary representation for mapping into unchanged Core DTOs. Owners come
/// from generated source; length one maps to Exclusive, otherwise Shared.
#[derive(Clone, Debug, PartialEq)]
pub struct LegacySupportReactionProjection {
    pub support_node_id: SemanticId,
    pub section_owners: BTreeSet<SemanticId>,
    pub foundation_group_id: Option<foundation_core::FoundationId>,
    pub position_m: [f64; 3],
    pub force_moment: [f64; 6],
}

#[derive(Clone, Debug, PartialEq)]
pub struct LegacyReactionLedgerProjection {
    pub reactions: Vec<LegacySupportReactionProjection>,
    pub exclusive_section_totals: BTreeMap<SemanticId, [f64; 6]>,
    pub shared_unallocated_total: [f64; 6],
    pub global_total: [f64; 6],
}

/// Source-derived coverage for one whole foundation group, including supports
/// outside the selected numerical model. Private proof fields cannot be edited.
#[derive(Clone, Debug)]
pub struct FoundationGroupCoverage {
    foundation_id: foundation_core::FoundationId,
    intersects_selected_scope: bool,
    complete_selected_scope: bool,
    expected_supports: BTreeSet<SupportId>,
}

/// Six-component typed action and complete owners, independent of the optional
/// rich analysis context. A complete numerical roster can coexist with absent
/// historical method metadata; that is not a missing physical reaction.
#[derive(Clone, Debug, PartialEq)]
pub struct TypedSupportReaction {
    support_id: SupportId,
    action: SupportAction,
    ownership: SupportOwnership,
}
impl TypedSupportReaction {
    pub fn support_id(&self) -> &SupportId {
        &self.support_id
    }
    pub fn action(&self) -> &SupportAction {
        &self.action
    }
    pub fn ownership(&self) -> &SupportOwnership {
        &self.ownership
    }
}

impl FoundationGroupCoverage {
    pub fn foundation_id(&self) -> &foundation_core::FoundationId {
        &self.foundation_id
    }
    pub fn intersects_selected_scope(&self) -> bool {
        self.intersects_selected_scope
    }
    pub fn complete_selected_scope(&self) -> bool {
        self.complete_selected_scope
    }
    pub fn expected_supports(&self) -> &BTreeSet<SupportId> {
        &self.expected_supports
    }
}

/// Owned ledger/projection; readiness is borrowed only after construction.
/// Structural model completeness alone does not imply whole-group readiness.
#[derive(Debug)]
pub struct ConfiguredReactionEnvelope {
    ledger: Option<ReactionLedger>,
    context: Option<ReactionAnalysisContext>,
    context_unavailable: Option<&'static str>,
    typed_reactions: Vec<TypedSupportReaction>,
    routes: Vec<FoundationGroupRoute>,
    config_source_identity: EngineeringInputIdentity,
    target: AnalysisTarget,
    structural_input_fingerprint: String,
    expected_supports: BTreeSet<SupportId>,
    projection: LegacyReactionLedgerProjection,
    group_coverage: Vec<FoundationGroupCoverage>,
}

impl ConfiguredReactionEnvelope {
    /// Inspect rich records when honest metadata exists. Do not expose the raw
    /// ReactionLedger itself: its generic checked_ready knows only the selected
    /// model roster and would allow an accidental partial-group bypass.
    pub fn contract_records(&self) -> Option<&[ReactionRecord]> {
        self.ledger.as_ref().map(ReactionLedger::records)
    }
    pub fn context_unavailable(&self) -> Option<&'static str> {
        self.context_unavailable
    }
    pub fn typed_reactions(&self) -> &[TypedSupportReaction] {
        &self.typed_reactions
    }
    pub fn routes(&self) -> &[FoundationGroupRoute] {
        &self.routes
    }
    pub fn config_source_identity(&self) -> &EngineeringInputIdentity {
        &self.config_source_identity
    }
    pub fn target(&self) -> AnalysisTarget {
        self.target
    }
    pub fn structural_input_fingerprint(&self) -> &str {
        &self.structural_input_fingerprint
    }
    pub fn expected_supports(&self) -> &BTreeSet<SupportId> {
        &self.expected_supports
    }
    pub fn legacy_projection(&self) -> &LegacyReactionLedgerProjection {
        &self.projection
    }
    pub fn group_coverage(&self) -> &[FoundationGroupCoverage] {
        &self.group_coverage
    }

    pub fn checked_ready(&self) -> Result<CheckedReactionLedger<'_>, ReactionLedgerError> {
        let context = self.context.as_ref().ok_or_else(|| {
            ReactionLedgerError::ContextUnavailable(
                self.context_unavailable.unwrap_or("no_verified_context"),
            )
        })?;
        let ledger = self
            .ledger
            .as_ref()
            .ok_or_else(|| ReactionLedgerError::ContextUnavailable("no_contract_ledger"))?;
        for group in self
            .group_coverage
            .iter()
            .filter(|g| g.intersects_selected_scope)
        {
            let incomplete = |reason| ReactionLedgerError::IncompleteGroup {
                foundation_id: group.foundation_id.clone(),
                reason,
            };
            if !group.complete_selected_scope {
                return Err(incomplete("member_sections_outside_selected_scope"));
            }
            if group.expected_supports.is_empty() {
                return Err(incomplete("no_assigned_supports"));
            }
            if !group.expected_supports.is_subset(&self.expected_supports) {
                return Err(incomplete("whole_group_supports_outside_selected_model"));
            }
            let expected_group_text = group.foundation_id.as_str();
            for support in &group.expected_supports {
                let Some(route) = ledger.routes().iter().find(|r| r.support_id() == support) else {
                    return Err(incomplete("whole_group_support_has_no_route"));
                };
                if route.group_id().as_str() != expected_group_text
                    || route.target_foundation().as_str() != expected_group_text
                {
                    return Err(incomplete("whole_group_support_routes_elsewhere"));
                }
            }
        }
        Ok(ledger.checked_ready(&self.expected_supports, context)?)
    }
}

struct ExpectedSupport<'a> {
    semantic: &'a SemanticId,
    node: &'a GeneratedNode,
    group: Option<usize>,
}

/// Preserve one immutable physical support action once. No solver invocation.
pub fn reaction_ledger(
    numeric: &NumericInputEnvelope<'_>,
    result: &StructuralAnalysisResult,
    groups: &[FoundationGroupView<'_>],
    context_binding: ContextBindingView<'_>,
) -> Result<ConfiguredReactionEnvelope, ReactionLedgerError> {
    // Raw archived result may be adversarial even though numerical input is
    // capability-checked. Bound serialization without allocating output bytes.
    let actual_result_digest = context_binding::result_digest(result)?;
    structural_core::validate_result_binding(numeric.model(), numeric.target(), result)?;

    let generated = numeric.source_generated(); // approved additive prerequisite
    let config = numeric.source_config(); // approved additive prerequisite
    let scope = &numeric.scope().section_ids;
    let dense = numeric.dense_ids();
    let canonical_dense = structural_configurator::dense_id_map(generated)?;
    if dense != &canonical_dense {
        return Err(binding("dense_ids", "global_dense_map_mismatch"));
    }
    if generated.id != config.id {
        return Err(binding("source", "config_generated_identity_mismatch"));
    }
    // Never collect into an inverse map before checking injectivity.
    let mut reverse = BTreeMap::new();
    for (semantic, number) in &dense.nodes {
        if *number == 0 || reverse.insert(*number, semantic).is_some() {
            return Err(binding("dense_ids.nodes", "not_positive_global_bijection"));
        }
        let node = generated
            .nodes
            .get(semantic)
            .ok_or_else(|| binding("dense_ids.nodes", "semantic_node_absent"))?;
        if &node.id != semantic {
            return Err(binding("generated.nodes", "map_key_entity_id_mismatch"));
        }
    }
    if reverse.len() != generated.nodes.len() {
        return Err(binding("dense_ids.nodes", "global_node_roster_mismatch"));
    }

    let group_by_section = validate_groups(numeric, groups)?;
    let mut expected_by_dense = BTreeMap::new();
    let mut expected_supports = BTreeSet::new();
    for support in &numeric.model().supports {
        let semantic = *reverse
            .get(&support.node.get())
            .ok_or_else(|| binding("supports", "missing_global_semantic_identity"))?;
        let node = generated
            .nodes
            .get(semantic)
            .ok_or_else(|| binding("supports", "source_node_absent"))?;
        if node.owners.is_empty() || !node.owners.is_subset(scope) {
            return Err(binding(
                "supports.owners",
                "empty_or_outside_complete_scope",
            ));
        }
        if node.restrained != Some(support.restrained) {
            return Err(binding("supports.restrained", "source_model_mismatch"));
        }
        let model_node = numeric
            .model()
            .nodes
            .iter()
            .find(|n| n.id == support.node)
            .ok_or_else(|| binding("supports", "model_node_absent"))?;
        if !same_three_bits(node.position_m, model_node.position_m) {
            return Err(binding("supports.position_m", "source_model_mismatch"));
        }
        let typed_id = SupportId::try_new(semantic.as_str())?;
        if !expected_supports.insert(typed_id)
            || expected_by_dense
                .insert(
                    support.node.get(),
                    ExpectedSupport {
                        semantic,
                        node,
                        group: containing_group(&node.owners, &group_by_section),
                    },
                )
                .is_some()
        {
            return Err(binding("supports", "duplicate_expected_physical_support"));
        }
    }
    let selected_source_supports: BTreeSet<_> = generated
        .nodes
        .values()
        .filter(|n| n.restrained.is_some() && !n.owners.is_disjoint(scope))
        .map(|n| SupportId::try_new(n.id.as_str()))
        .collect::<Result<_, _>>()?;
    if selected_source_supports != expected_supports {
        return Err(binding(
            "supports",
            "selected_source_model_support_roster_mismatch",
        ));
    }
    let expected_map: BTreeMap<_, _> = expected_by_dense
        .iter()
        .map(|(dense_id, support)| ((*support.semantic).clone(), *dense_id))
        .collect();
    if &expected_map != numeric.coverage().selected_supports() {
        return Err(binding("supports", "gate22_coverage_mismatch"));
    }

    // Whole-group roster comes from every generated support, including nodes
    // outside selected scope, rather than filtering through selected records.
    let mut group_coverage: Vec<_> = groups
        .iter()
        .map(|group| FoundationGroupCoverage {
            foundation_id: (*group.foundation_id).clone(),
            intersects_selected_scope: !group.member_section_ids.is_disjoint(scope),
            complete_selected_scope: group.member_section_ids.is_subset(scope),
            expected_supports: BTreeSet::new(),
        })
        .collect();
    for node in generated.nodes.values().filter(|n| n.restrained.is_some()) {
        let affected: BTreeSet<_> = node
            .owners
            .iter()
            .filter_map(|owner| group_by_section.get(owner).copied())
            .collect();
        if !affected.is_empty() {
            let id = SupportId::try_new(node.id.as_str())?;
            for index in affected {
                group_coverage[index].expected_supports.insert(id.clone());
            }
        }
    }

    // Incoming group text is bounded by the inherited source-domain budget.
    // The selected model bounds copies to 64 supports. Do not introduce a new
    // repeated-output text cap here: Core owns the later full snapshot budget.

    let context = match context_binding {
        ContextBindingView::Available {
            context,
            request_sha256,
            result_sha256,
            producer,
            request,
        } => {
            context_binding::validate_context(
                numeric,
                context,
                request,
                request_sha256,
                result_sha256,
                &actual_result_digest,
                producer,
                result.reactions.len(),
            )?;
            Some(context)
        }
        ContextBindingView::Unavailable(_) => None,
    };
    let frame = global_frame()?;
    let mut projection = LegacyReactionLedgerProjection {
        reactions: Vec::with_capacity(result.reactions.len()),
        exclusive_section_totals: BTreeMap::new(),
        shared_unallocated_total: [0.0; 6],
        global_total: [0.0; 6],
    };
    let mut records = Vec::with_capacity(result.reactions.len());
    let mut typed_reactions = Vec::with_capacity(result.reactions.len());
    let mut routes = Vec::new();
    let mut seen = BTreeSet::new();

    // Numerical compatibility: iteration and operation order are intentional.
    for raw in &result.reactions {
        let expected = expected_by_dense
            .get(&raw.node.get())
            .ok_or_else(|| binding("reactions", "unexpected_support"))?;
        let id = SupportId::try_new(expected.semantic.as_str())?;
        if !seen.insert(id.clone()) {
            return Err(binding("reactions", "physical_support_reaction_repeated"));
        }
        // Existing leaf validation checked position/restraint equality. Retain
        // raw result point bits, including signed zero, in both representations;
        // do not introduce a new raw-vs-source signed-zero rejection here.
        let total = legacy_reaction_about_origin(raw.position_m, raw.force_moment)?;
        add_six(&mut projection.global_total, total)?;
        if expected.node.owners.len() == 1 {
            let owner = expected
                .node
                .owners
                .iter()
                .next()
                .ok_or_else(|| binding("reactions.owners", "empty_owner_set"))?;
            add_six(
                projection
                    .exclusive_section_totals
                    .entry(owner.clone())
                    .or_insert([0.0; 6]),
                total,
            )?;
        } else {
            add_six(&mut projection.shared_unallocated_total, total)?;
        }
        let raw_group = expected
            .group
            .map(|index| (*groups[index].foundation_id).clone());
        projection.reactions.push(LegacySupportReactionProjection {
            support_node_id: (*expected.semantic).clone(),
            section_owners: expected.node.owners.clone(),
            foundation_group_id: raw_group,
            position_m: raw.position_m,
            force_moment: raw.force_moment,
        });

        let (contract_foundation, route) = if let Some(index) = expected.group {
            let group = groups[index];
            let text = group.foundation_id.as_str();
            let target = ContractFoundationId::try_legacy_positive_decimal(text)?;
            // Approved additive prerequisite; generic 1024-byte try_new
            // would reject valid long legacy IDs and is not a substitute.
            let group_id = FoundationGroupId::try_legacy_positive_decimal(text)?;
            let roster = group
                .member_section_ids
                .iter()
                .map(|s| SectionId::try_new(s.as_str()))
                .collect::<Result<Vec<_>, _>>()?;
            let route =
                FoundationGroupRoute::try_new(id.clone(), group_id, target.clone(), roster)?;
            (Some(target), Some(route))
        } else {
            (None, None)
        };
        let interface = match contract_foundation {
            Some(target) => InterfaceIdentity::try_with_foundation_id(
                config.id.as_str(),
                expected.semantic.as_str(),
                target,
            )?,
            None => InterfaceIdentity::try_unbound(config.id.as_str(), expected.semantic.as_str())?,
        };
        let point = ReferencePoint3::try_from_m(frame.clone(), raw.position_m)?;
        let f = raw.force_moment;
        let action = SupportAction::try_new(
            interface,
            ActionSide::SupportOnStructure,
            frame.clone(),
            point.clone(),
            point,
            Force3::try_from_kn([f[0], f[1], f[2]])?,
            Moment3::try_from_knm([f[3], f[4], f[5]])?,
            LoadSourceIdentity::try_new(
                "structural_configurator.support-reaction",
                format!("configured-support:{}", expected.semantic),
            )?,
        )?;
        let mut owners = expected
            .node
            .owners
            .iter()
            .map(|s| SectionId::try_new(s.as_str()))
            .collect::<Result<Vec<_>, _>>()?;
        let ownership = if owners.len() == 1 {
            SupportOwnership::exclusive(owners.remove(0))
        } else {
            SupportOwnership::shared(owners)?
        };
        typed_reactions.push(TypedSupportReaction {
            support_id: id.clone(),
            action: action.clone(),
            ownership: ownership.clone(),
        });
        if let Some(context) = context {
            records.push(ReactionRecord::try_new(
                id,
                action,
                ownership,
                (*context).clone(),
            )?);
        }
        if let Some(route) = route {
            routes.push(route);
        }
    }
    if seen != expected_supports || result.reactions.len() != expected_supports.len() {
        return Err(binding(
            "reactions",
            "exact_expected_support_roster_mismatch",
        ));
    }
    // Do not move these sorts before origin moment arithmetic/totals.
    projection
        .reactions
        .sort_by(|a, b| a.support_node_id.cmp(&b.support_node_id));
    records.sort_by(|a, b| a.support_id().cmp(b.support_id()));
    typed_reactions.sort_by(|a, b| a.support_id().cmp(b.support_id()));
    routes.sort_by(|a, b| a.support_id().cmp(b.support_id()));
    let ledger = if context.is_some() {
        Some(ReactionLedger::try_new(
            records,
            routes.clone(),
            RoutingPolicy::SectionExclusiveGroups,
        )?)
    } else {
        None
    };
    Ok(ConfiguredReactionEnvelope {
        ledger,
        context: context.cloned(),
        context_unavailable: match context_binding {
            ContextBindingView::Unavailable(reason) => Some(reason),
            _ => None,
        },
        typed_reactions,
        routes,
        expected_supports,
        projection,
        group_coverage,
        config_source_identity: numeric.config_source_identity().clone(),
        target: numeric.target(),
        structural_input_fingerprint: numeric.structural_input_fingerprint().to_owned(),
    })
}

fn validate_groups(
    numeric: &NumericInputEnvelope<'_>,
    groups: &[FoundationGroupView<'_>],
) -> Result<BTreeMap<SemanticId, usize>, ReactionLedgerError> {
    if groups.len() > MAX_GROUPS {
        return Err(resource("groups", "item_limit_exceeded"));
    }
    let config = numeric.source_config();
    let known_sections: BTreeSet<_> = config.sections.iter().map(|s| &s.id).collect();
    let mut by_section = BTreeMap::new();
    let mut identities = BTreeSet::new();
    let mut text_bytes = 0usize;
    let mut owner_count = 0usize;
    for (index, group) in groups.iter().enumerate() {
        add_budget(
            &mut text_bytes,
            group.foundation_id.as_str().len(),
            MAX_BYTES,
            "groups.text",
        )?;
        add_budget(
            &mut owner_count,
            group.member_section_ids.len(),
            MAX_ITEMS,
            "groups.owners",
        )?;
        if !identities.insert(group.foundation_id.as_str()) {
            return Err(binding("groups", "duplicate_foundation_group_identity"));
        }
        if group.member_section_ids.is_empty() {
            return Err(binding("groups.owners", "empty_complete_group_roster"));
        }
        for owner in group.member_section_ids {
            add_budget(
                &mut text_bytes,
                owner.as_str().len(),
                MAX_BYTES,
                "groups.text",
            )?;
            if !known_sections.contains(owner) {
                return Err(binding("groups.owners", "unknown_section"));
            }
            if by_section.insert(owner.clone(), index).is_some() {
                return Err(binding("groups.owners", "section_in_multiple_groups"));
            }
        }
    }
    // Optional overrides must agree whenever their section belongs to a group.
    // Empty override list remains legal AllSupportsOfMemberSections routing.
    for assignment in &config.foundation_assignments {
        if let Some(index) = by_section.get(&assignment.section_id) {
            if assignment.foundation_id.as_str() != groups[*index].foundation_id.as_str() {
                return Err(binding(
                    "foundation_assignments",
                    "override_disagrees_with_group",
                ));
            }
        }
    }
    Ok(by_section)
}

fn containing_group(
    owners: &BTreeSet<SemanticId>,
    by_section: &BTreeMap<SemanticId, usize>,
) -> Option<usize> {
    let mut indices = owners.iter().map(|owner| by_section.get(owner).copied());
    let first = indices.next().flatten()?;
    indices.all(|index| index == Some(first)).then_some(first)
}

fn global_frame() -> Result<CoordinateFrame, ContractError> {
    let id = FrameId::try_new(crate::foundation_transfer::LEGACY_GLOBAL_FRAME_ID)?;
    CoordinateFrame::try_new(
        id.clone(),
        id,
        [0.0; 3],
        [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        "Existing structural_core unit contract: global RH z-up; m, kN, kNm",
    )
}

fn same_three_bits(a: [f64; 3], b: [f64; 3]) -> bool {
    a.into_iter()
        .zip(b)
        .all(|(a, b)| a.to_bits() == b.to_bits())
}

fn finite(value: f64, field: &'static str) -> Result<f64, ReactionLedgerError> {
    if value.is_finite() {
        Ok(value)
    } else {
        Err(ContractError::Overflow(field).into())
    }
}

/// Literal legacy grouping; not generic translate_to and not M + (a - b).
fn legacy_reaction_about_origin(
    [x, y, z]: [f64; 3],
    f: [f64; 6],
) -> Result<[f64; 6], ReactionLedgerError> {
    for value in [x, y, z].into_iter().chain(f) {
        if !value.is_finite() {
            return Err(ContractError::NonFinite("support action").into());
        }
    }
    let mx_add = finite(f[3] + finite(y * f[2], "origin.y_fz")?, "origin.mx_add")?;
    let mx = finite(mx_add - finite(z * f[1], "origin.z_fy")?, "origin.mx_sub")?;
    let my_add = finite(f[4] + finite(z * f[0], "origin.z_fx")?, "origin.my_add")?;
    let my = finite(my_add - finite(x * f[2], "origin.x_fz")?, "origin.my_sub")?;
    let mz_add = finite(f[5] + finite(x * f[1], "origin.x_fy")?, "origin.mz_add")?;
    let mz = finite(mz_add - finite(y * f[0], "origin.y_fx")?, "origin.mz_sub")?;
    Ok([f[0], f[1], f[2], mx, my, mz])
}

fn add_six(total: &mut [f64; 6], value: [f64; 6]) -> Result<(), ReactionLedgerError> {
    for (sum, value) in total.iter_mut().zip(value) {
        // Exactly one binary64 addition in the original sequence.
        *sum = finite(*sum + value, "reaction total")?;
    }
    Ok(())
}

fn add_budget(
    total: &mut usize,
    amount: usize,
    limit: usize,
    field: &'static str,
) -> Result<(), ReactionLedgerError> {
    *total = total
        .checked_add(amount)
        .ok_or_else(|| resource(field, "count_overflow"))?;
    if *total > limit {
        return Err(resource(field, "budget_exceeded"));
    }
    Ok(())
}

// Independent helper checks are intentionally local: no production solver as
// oracle, no fabricated full StructuralAnalysisResult that bypasses binding.
// These test definitions are NOT_RUN and do not establish whole-ledger parity.
#[cfg(test)]
mod independent_expected_tests {
    use super::*;

    #[test]
    fn manual_six_component_origin_witnesses() {
        let a = legacy_reaction_about_origin([1.0, 2.0, 3.0], [10.0, -20.0, 30.0, 4.0, 5.0, -6.0])
            .unwrap();
        let b = legacy_reaction_about_origin([-2.0, 4.0, 1.0], [-7.0, 11.0, 13.0, -2.0, 3.0, 8.0])
            .unwrap();
        assert_eq!(a, [10.0, -20.0, 30.0, 124.0, 5.0, -46.0]);
        assert_eq!(b, [-7.0, 11.0, 13.0, 39.0, 22.0, 14.0]);
        let mut total = [0.0; 6];
        add_six(&mut total, a).unwrap();
        add_six(&mut total, b).unwrap();
        assert_eq!(total, [3.0, -9.0, 43.0, 163.0, 27.0, -32.0]);
    }

    #[test]
    fn binary64_operation_grouping_is_legacy_grouping() {
        let result =
            legacy_reaction_about_origin([0.0, 1.0, -1.0], [0.0, 1.0, -1.0e16, 1.0e16, 0.0, 0.0])
                .unwrap();
        assert_eq!(result[3].to_bits(), 1.0f64.to_bits());
        let alternate = 1.0e16f64 + (1.0 * -1.0e16 - -1.0 * 1.0);
        assert_eq!(alternate.to_bits(), 0.0f64.to_bits());
    }

    #[test]
    fn original_result_order_must_precede_record_sort() {
        let mut original = [0.0; 6];
        for value in [1.0e16, -1.0e16, 1.0] {
            add_six(&mut original, [value, 0.0, 0.0, 0.0, 0.0, 0.0]).unwrap();
        }
        let mut reordered = [0.0; 6];
        for value in [1.0e16, 1.0, -1.0e16] {
            add_six(&mut reordered, [value, 0.0, 0.0, 0.0, 0.0, 0.0]).unwrap();
        }
        assert_eq!(original[0], 1.0);
        assert_eq!(reordered[0], 0.0);
    }

    #[test]
    fn checked_arithmetic_rejects_intermediate_and_sum_overflow() {
        assert!(
            legacy_reaction_about_origin([0.0, 2.0, 0.0], [0.0, 0.0, f64::MAX, 0.0, 0.0, 0.0])
                .is_err()
        );
        assert!(add_six(&mut [f64::MAX; 6], [f64::MAX; 6]).is_err());
        assert!(legacy_reaction_about_origin([f64::NAN, 0.0, 0.0], [0.0; 6]).is_err());
    }
}
