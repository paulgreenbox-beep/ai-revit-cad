//! Source-checked numeric completeness for the existing FrameSelfWeightOnly
//! Configurator projection. No graph generator or solver is invoked here.
//!
//! Core retains authored request/readiness, Document authority/currentness,
//! retained history, the combined state fingerprint and persisted DTOs. The
//! config digest covers the existing whole canonical BuildingConfig (including
//! visual/admission/assignment fields); it does not prove detailed joint
//! mass, cuts, resistance, load transfer or engineering acceptance.

mod exact;
mod preflight;

use engineering_contracts::source_identity::{EngineeringInputIdentity, FingerprintKind};
use engineering_contracts::validation::ContractError;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use structural_configurator::{
    AnalysisLoadScope, BuildingConfig, ConfiguratorError, ConnectedAnalysisScope, DenseIdMap,
    GeneratedBuilding, SemanticId,
};
use structural_core::{AnalysisTarget, MemberId, StructuralError, StructuralModel};

pub const CONFIG_SCHEME: &str = "structural_configurator.canonical_config.json-sha256";
pub const CONFIG_DOMAIN: &str = "configured-building.analytical-parameters";
pub const CONFIG_SCOPE_NAMESPACE: &str = "ai-revit.configurator.config-input";
pub const CONFIG_COVERAGE_NAMESPACE: &str = "structural_configurator.canonical_config";
pub const DECLARATION_VERSION: u32 = 1;

/// New failures remain distinct from the existing Configurator/Structural errors.
#[derive(Clone, Debug, PartialEq)]
pub enum NumericInputError {
    Configurator(ConfiguratorError),
    Structural(StructuralError),
    Contract(ContractError),
    Resource {
        field: &'static str,
        reason: &'static str,
    },
    Serialization(String),
    IncompleteInput {
        field: &'static str,
        reason: &'static str,
    },
}

impl fmt::Display for NumericInputError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Configurator(error) => fmt::Display::fmt(error, formatter),
            Self::Structural(error) => fmt::Display::fmt(error, formatter),
            Self::Contract(error) => write!(formatter, "numeric input contract: {error}"),
            Self::Resource { field, reason } => {
                write!(formatter, "numeric input resource {field}: {reason}")
            }
            Self::Serialization(reason) => {
                write!(formatter, "numeric input serialization: {reason}")
            }
            Self::IncompleteInput { field, reason } => {
                write!(formatter, "incomplete numeric input {field}: {reason}")
            }
        }
    }
}

impl std::error::Error for NumericInputError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Configurator(error) => Some(error),
            Self::Structural(error) => Some(error),
            Self::Contract(error) => Some(error),
            _ => None,
        }
    }
}

impl From<ConfiguratorError> for NumericInputError {
    fn from(error: ConfiguratorError) -> Self {
        Self::Configurator(error)
    }
}
impl From<StructuralError> for NumericInputError {
    fn from(error: StructuralError) -> Self {
        Self::Structural(error)
    }
}
impl From<ContractError> for NumericInputError {
    fn from(error: ContractError) -> Self {
        Self::Contract(error)
    }
}

fn incomplete(field: &'static str, reason: &'static str) -> NumericInputError {
    NumericInputError::IncompleteInput { field, reason }
}

/// Immutable source verified against the existing parameter-derived leaf binding.
/// Document lineage fields remain declarations whose authority belongs to Core.
#[derive(Clone, Copy, Debug)]
pub struct ConfiguredNumericSource<'s> {
    config: &'s BuildingConfig,
    generated: &'s GeneratedBuilding,
    config_source_identity: &'s EngineeringInputIdentity,
    config_digest: [u8; 32],
    graph_digest: [u8; 32],
}

impl<'s> ConfiguredNumericSource<'s> {
    pub fn try_new(
        config: &'s BuildingConfig,
        generated: &'s GeneratedBuilding,
        config_source_identity: &'s EngineeringInputIdentity,
    ) -> Result<Self, NumericInputError> {
        preflight::check_source(config, generated)?;
        structural_configurator::validate_generated_binding(config, generated)?;
        let config_digest = decode_digest(&generated.config_fingerprint, "config_digest")?;
        let graph_digest = decode_digest(&generated.graph_fingerprint, "graph_digest")?;
        validate_identity(config, config_source_identity, &config_digest)?;
        // The existing binding checks full global member/quantity/exclusion
        // ledgers with its existing numerical admission; do not tighten it.
        Ok(Self {
            config,
            generated,
            config_source_identity,
            config_digest,
            graph_digest,
        })
    }

    pub fn config_source_identity(&self) -> &'s EngineeringInputIdentity {
        self.config_source_identity
    }
    pub fn verified_config_digest(&self) -> &[u8; 32] {
        &self.config_digest
    }
    pub fn verified_graph_digest(&self) -> &[u8; 32] {
        &self.graph_digest
    }
    /// Existing verified hex, without inventing a graph FingerprintDeclaration.
    pub fn verified_graph_fingerprint(&self) -> &'s str {
        &self.generated.graph_fingerprint
    }
}

fn validate_identity(
    config: &BuildingConfig,
    identity: &EngineeringInputIdentity,
    config_digest: &[u8; 32],
) -> Result<(), NumericInputError> {
    let fingerprint = identity.fingerprint();
    if fingerprint.kind() != FingerprintKind::Input
        || fingerprint.algorithm() != "sha256"
        || fingerprint.scheme() != CONFIG_SCHEME
        || fingerprint.domain() != CONFIG_DOMAIN
        || fingerprint.version() != DECLARATION_VERSION
        || fingerprint.declared_digest_len() != 32
        || fingerprint.digest() != config_digest
    {
        return Err(incomplete(
            "config_identity.fingerprint",
            "declaration_mismatch",
        ));
    }
    if identity.scope().namespace() != CONFIG_SCOPE_NAMESPACE
        || identity.scope().key() != config.id.as_str()
    {
        return Err(incomplete("config_identity.scope", "declaration_mismatch"));
    }
    let sources = fingerprint
        .coverage()
        .declared_sources()
        .map_err(|_| incomplete("config_identity.coverage", "declaration_mismatch"))?;
    if sources.len() != 1
        || sources[0].namespace() != CONFIG_COVERAGE_NAMESPACE
        || sources[0].key() != config.id.as_str()
    {
        return Err(incomplete(
            "config_identity.coverage",
            "declaration_mismatch",
        ));
    }
    let document = identity.document_source();
    if document.revision().is_some() || document.source_operation().is_none() {
        return Err(incomplete(
            "config_identity.document_source",
            "unknown_revision_and_source_operation_required",
        ));
    }
    Ok(())
}

fn decode_digest(value: &str, field: &'static str) -> Result<[u8; 32], NumericInputError> {
    if value.len() != 64 {
        return Err(incomplete(field, "invalid_sha256_hex"));
    }
    fn nibble(value: u8) -> Option<u8> {
        match value {
            b'0'..=b'9' => Some(value - b'0'),
            b'a'..=b'f' => Some(value - b'a' + 10),
            b'A'..=b'F' => Some(value - b'A' + 10),
            _ => None,
        }
    }
    let mut digest = [0; 32];
    for (out, pair) in digest.iter_mut().zip(value.as_bytes().chunks_exact(2)) {
        let high = nibble(pair[0]).ok_or_else(|| incomplete(field, "invalid_sha256_hex"))?;
        let low = nibble(pair[1]).ok_or_else(|| incomplete(field, "invalid_sha256_hex"))?;
        *out = (high << 4) | low;
    }
    Ok(digest)
}

#[derive(Clone, Copy, Debug)]
pub enum ProjectionRequest<'a> {
    WholeBuilding,
    Connected {
        seed: &'a SemanticId,
        complete_scope: &'a ConnectedAnalysisScope,
    },
}

/// Raw owned data, without any completeness claim. Changes require revalidation.
#[derive(Clone, Debug)]
pub struct ProjectionCandidate {
    pub scope: ConnectedAnalysisScope,
    pub dense_ids: DenseIdMap,
    pub model: StructuralModel,
    pub target: AnalysisTarget,
}

/// Derived coverage only within the existing FrameSelfWeightOnly projection.
/// Excluded physical effects remain excluded, not numerically zero or verified.
#[derive(Clone, Debug)]
pub struct ConfiguredFrameCoverage {
    global_member_ids: BTreeSet<SemanticId>,
    selected_members: BTreeMap<SemanticId, u64>,
    selected_supports: BTreeMap<SemanticId, u64>,
    selected_materials: BTreeMap<SemanticId, u64>,
    selected_profiles: BTreeMap<SemanticId, u64>,
    member_weight_sources: BTreeMap<SemanticId, SemanticId>,
    self_weight_source_id: String,
    self_weight_members: Vec<MemberId>,
    excluded_loads: Vec<String>,
}

impl ConfiguredFrameCoverage {
    pub fn load_scope(&self) -> AnalysisLoadScope {
        AnalysisLoadScope::FrameSelfWeightOnly
    }
    pub fn global_member_ids(&self) -> &BTreeSet<SemanticId> {
        &self.global_member_ids
    }
    pub fn selected_members(&self) -> &BTreeMap<SemanticId, u64> {
        &self.selected_members
    }
    pub fn selected_supports(&self) -> &BTreeMap<SemanticId, u64> {
        &self.selected_supports
    }
    pub fn selected_materials(&self) -> &BTreeMap<SemanticId, u64> {
        &self.selected_materials
    }
    pub fn selected_profiles(&self) -> &BTreeMap<SemanticId, u64> {
        &self.selected_profiles
    }
    pub fn member_weight_sources(&self) -> &BTreeMap<SemanticId, SemanticId> {
        &self.member_weight_sources
    }
    pub fn self_weight_source_id(&self) -> &str {
        &self.self_weight_source_id
    }
    pub fn self_weight_members(&self) -> &[MemberId] {
        &self.self_weight_members
    }
    pub fn excluded_loads(&self) -> &[String] {
        &self.excluded_loads
    }
}

/// An owned complete numeric payload for this declared scope, borrowing its
/// immutable verified config/graph. Not a Document/currentness/execution proof.
#[derive(Debug)]
pub struct NumericInputEnvelope<'s> {
    source: ConfiguredNumericSource<'s>,
    projection: ProjectionCandidate,
    coverage: ConfiguredFrameCoverage,
    structural_input_fingerprint: String,
}

impl<'s> NumericInputEnvelope<'s> {
    /// The exact immutable source retained by this checked numeric envelope.
    pub fn source_config(&self) -> &BuildingConfig {
        self.source.config
    }
    /// The exact immutable graph, including out-of-scope entities and coverage.
    pub fn source_generated(&self) -> &GeneratedBuilding {
        self.source.generated
    }
    pub fn config_source_identity(&self) -> &EngineeringInputIdentity {
        self.source.config_source_identity
    }
    pub fn verified_graph_digest(&self) -> &[u8; 32] {
        self.source.verified_graph_digest()
    }
    pub fn verified_graph_fingerprint(&self) -> &str {
        self.source.verified_graph_fingerprint()
    }
    pub fn scope(&self) -> &ConnectedAnalysisScope {
        &self.projection.scope
    }
    pub fn dense_ids(&self) -> &DenseIdMap {
        &self.projection.dense_ids
    }
    pub fn model(&self) -> &StructuralModel {
        &self.projection.model
    }
    pub fn target(&self) -> AnalysisTarget {
        self.projection.target
    }
    pub fn coverage(&self) -> &ConfiguredFrameCoverage {
        &self.coverage
    }
    pub fn structural_input_fingerprint(&self) -> &str {
        &self.structural_input_fingerprint
    }
    /// Consuming the envelope returns ordinary mutable data, not a transferable
    /// proof after mutation. Core must persist exactly the checked projection.
    pub fn into_projection(self) -> ProjectionCandidate {
        self.projection
    }
}

/// Ready producer; raw projection is deliberately private.
pub fn project_configured_numeric<'s>(
    source: ConfiguredNumericSource<'s>,
    request: ProjectionRequest<'_>,
) -> Result<NumericInputEnvelope<'s>, NumericInputError> {
    let projection = expected_projection(&source, request)?;
    finish(source, projection)
}

/// Check a stored/raw complete candidate without hashing or cloning it first.
/// Refusal priority: resource admission, request/leaf projection, scope/dense/
/// target, explicit load completeness, existing structural checks, exact model.
pub fn validate_candidate<'s>(
    source: ConfiguredNumericSource<'s>,
    request: ProjectionRequest<'_>,
    candidate: ProjectionCandidate,
) -> Result<NumericInputEnvelope<'s>, NumericInputError> {
    preflight::check_candidate(&candidate)?;
    let expected = expected_projection(&source, request)?;
    if candidate.scope != expected.scope {
        return Err(incomplete("scope", "scope_mismatch"));
    }
    if candidate.dense_ids != expected.dense_ids {
        return Err(incomplete("dense_ids", "global_dense_map_mismatch"));
    }
    if candidate.target != expected.target {
        return Err(incomplete("target", "legacy_target_mismatch"));
    }
    validate_load_shape(&candidate.model, &expected.model)?;
    structural_core::validate_target(&candidate.model, candidate.target)?;
    if !exact::same_model(&candidate.model, &expected.model) {
        return Err(incomplete("model", "ordered_payload_mismatch"));
    }
    // Store the source-derived owned model; equality above included all bits,
    // sequence order, metadata, load payload and support/member fields.
    finish(source, expected)
}

fn expected_projection(
    source: &ConfiguredNumericSource<'_>,
    request: ProjectionRequest<'_>,
) -> Result<ProjectionCandidate, NumericInputError> {
    let generated = source.generated;
    let (scope, model) = match request {
        ProjectionRequest::WholeBuilding => {
            let scope = ConnectedAnalysisScope {
                section_ids: source
                    .config
                    .sections
                    .iter()
                    .map(|section| section.id.clone())
                    .collect(),
            };
            (
                scope,
                structural_configurator::to_structural_model(generated)?,
            )
        }
        ProjectionRequest::Connected {
            seed,
            complete_scope,
        } => {
            if !complete_scope.section_ids.contains(seed) {
                return Err(incomplete("request", "seed_outside_complete_scope"));
            }
            let derived =
                structural_configurator::connected_analysis_scope(generated, seed.as_str())?;
            if derived != *complete_scope {
                return Err(incomplete("request", "complete_scope_mismatch"));
            }
            (
                complete_scope.clone(),
                structural_configurator::to_structural_model_for_scope(generated, complete_scope)?,
            )
        }
    };
    // Preserve the legacy vector-order target selection, never minimum ID.
    let target = if let Some(combination) = model.combinations.first() {
        AnalysisTarget::Combination(combination.id)
    } else {
        AnalysisTarget::Case(
            model
                .load_cases
                .first()
                .ok_or_else(|| incomplete("load_cases", "missing_explicit_case"))?
                .id,
        )
    };
    let dense_ids = structural_configurator::dense_id_map(generated)?;
    structural_core::validate_target(&model, target)?;
    Ok(ProjectionCandidate {
        scope,
        dense_ids,
        model,
        target,
    })
}

fn validate_load_shape(
    model: &StructuralModel,
    expected: &StructuralModel,
) -> Result<(), NumericInputError> {
    if model.load_cases.len() != 1 {
        return Err(incomplete("load_cases", "expected_single_frame_case"));
    }
    if !model.combinations.is_empty() {
        return Err(incomplete("combinations", "unsupported_combinations"));
    }
    let case = &model.load_cases[0];
    let expected_case = &expected.load_cases[0];
    if case.id.get() != 1
        || case.kind != structural_core::LoadCaseKind::Dead
        || case.normative_status != structural_core::NormativeStatus::Unverified
        || case.name != "Frame self-weight only"
    {
        return Err(incomplete("load_case", "unsupported_frame_case_schema"));
    }
    if !case.nodal_loads.is_empty() {
        return Err(incomplete("nodal_loads", "unsupported_nodal_payload"));
    }
    if !case.uniform_member_loads.is_empty() {
        return Err(incomplete(
            "uniform_member_loads",
            "unsupported_uniform_payload",
        ));
    }
    if case.self_weight.len() != 1 {
        return Err(incomplete("self_weight", "expected_single_weight_source"));
    }
    let weight = &case.self_weight[0];
    if weight.members.is_empty() {
        return Err(incomplete("self_weight.members", "missing_member_payload"));
    }
    if weight.source_id != expected_case.self_weight[0].source_id {
        return Err(incomplete("self_weight.source_id", "source_mismatch"));
    }
    if weight.members != expected_case.self_weight[0].members {
        return Err(incomplete(
            "self_weight.members",
            "selected_member_coverage_mismatch",
        ));
    }
    if case.id != expected_case.id
        || case.name != expected_case.name
        || case.kind != expected_case.kind
        || case.normative_status != expected_case.normative_status
        || case.provenance != expected_case.provenance
    {
        return Err(incomplete("load_case", "frame_case_metadata_mismatch"));
    }
    Ok(())
}

fn finish<'s>(
    source: ConfiguredNumericSource<'s>,
    projection: ProjectionCandidate,
) -> Result<NumericInputEnvelope<'s>, NumericInputError> {
    // Shape is checked explicitly even for the ready producer; validation alone
    // permits cases with omitted load vectors and does not prove completeness.
    validate_load_shape(&projection.model, &projection.model)?;
    let coverage = derive_coverage(&source, &projection)?;
    let structural_input_fingerprint =
        structural_core::input_fingerprint(&projection.model, projection.target)?;
    Ok(NumericInputEnvelope {
        source,
        projection,
        coverage,
        structural_input_fingerprint,
    })
}

fn derive_coverage(
    source: &ConfiguredNumericSource<'_>,
    projection: &ProjectionCandidate,
) -> Result<ConfiguredFrameCoverage, NumericInputError> {
    let g = source.generated;
    let scope = &projection.scope.section_ids;
    let dense = &projection.dense_ids;
    let global_member_ids: BTreeSet<_> = g.members.keys().cloned().collect();
    if g.analysis_load_scope != AnalysisLoadScope::FrameSelfWeightOnly
        || g.analysis_load_ledger.scope != AnalysisLoadScope::FrameSelfWeightOnly
        || g.analysis_load_ledger.projected_member_ids != global_member_ids
    {
        return Err(incomplete(
            "analysis_load_ledger",
            "global_source_coverage_mismatch",
        ));
    }
    let mut selected_members = BTreeMap::new();
    let mut selected_nodes: BTreeSet<_> = g
        .nodes
        .values()
        .filter(|node| !node.owners.is_disjoint(scope))
        .map(|node| node.id.clone())
        .collect();
    let mut material_ids = BTreeSet::new();
    let mut profile_ids = BTreeSet::new();
    let mut member_weight_sources = BTreeMap::new();
    for member in g
        .members
        .values()
        .filter(|member| !member.owners.is_disjoint(scope))
    {
        if !member.owners.is_subset(scope) {
            return Err(incomplete("members.owners", "owner_outside_complete_scope"));
        }
        selected_members.insert(
            member.id.clone(),
            lookup(&dense.members, &member.id, "dense_ids.members")?,
        );
        selected_nodes.insert(member.start.clone());
        selected_nodes.insert(member.end.clone());
        material_ids.insert(member.material_id.clone());
        profile_ids.insert(member.profile_id.clone());
        member_weight_sources.insert(member.id.clone(), member.self_weight_source_id.clone());
    }
    let selected_numbers: BTreeSet<_> = selected_members.values().copied().collect();
    if selected_numbers.is_empty()
        || selected_numbers
            != projection
                .model
                .members
                .iter()
                .map(|member| member.id.get())
                .collect()
    {
        return Err(incomplete("members", "selected_member_coverage_mismatch"));
    }
    let mut node_numbers = BTreeSet::new();
    let mut selected_supports = BTreeMap::new();
    for id in selected_nodes {
        let node = g
            .nodes
            .get(&id)
            .ok_or_else(|| incomplete("nodes", "missing_source_node"))?;
        if !node.owners.is_subset(scope) {
            return Err(incomplete("nodes.owners", "owner_outside_complete_scope"));
        }
        let number = lookup(&dense.nodes, &id, "dense_ids.nodes")?;
        node_numbers.insert(number);
        if let Some(restrained) = node.restrained {
            if !projection
                .model
                .supports
                .iter()
                .any(|support| support.node.get() == number && support.restrained == restrained)
            {
                return Err(incomplete("supports", "selected_support_coverage_mismatch"));
            }
            selected_supports.insert(id, number);
        }
    }
    if node_numbers
        != projection
            .model
            .nodes
            .iter()
            .map(|node| node.id.get())
            .collect()
        || selected_supports.values().copied().collect::<BTreeSet<_>>()
            != projection
                .model
                .supports
                .iter()
                .map(|support| support.node.get())
                .collect()
    {
        return Err(incomplete(
            "nodes.supports",
            "selected_node_or_support_coverage_mismatch",
        ));
    }
    let selected_materials = select_map(&material_ids, &dense.materials, "dense_ids.materials")?;
    let selected_profiles = select_map(&profile_ids, &dense.profiles, "dense_ids.profiles")?;
    if selected_materials
        .values()
        .copied()
        .collect::<BTreeSet<_>>()
        != projection
            .model
            .materials
            .iter()
            .map(|material| material.id.get())
            .collect()
        || selected_profiles.values().copied().collect::<BTreeSet<_>>()
            != projection
                .model
                .sections
                .iter()
                .map(|section| section.id.get())
                .collect()
    {
        return Err(incomplete(
            "materials.sections",
            "selected_property_coverage_mismatch",
        ));
    }
    let weight = &projection.model.load_cases[0].self_weight[0];
    let expected_source = format!(
        "{}:FrameSelfWeightOnly:{}:{}",
        g.id, g.config_fingerprint, g.graph_fingerprint
    );
    let expected_provenance = format!(
        "FrameSelfWeightOnly; graph_fingerprint={}; panels, snow, and wind excluded; normative status unverified",
        g.graph_fingerprint
    );
    if weight.source_id != expected_source
        || projection.model.load_cases[0].provenance != expected_provenance
    {
        return Err(incomplete(
            "self_weight.source",
            "source_projection_mismatch",
        ));
    }
    if weight.members
        != projection
            .model
            .members
            .iter()
            .map(|member| member.id)
            .collect::<Vec<_>>()
    {
        return Err(incomplete(
            "self_weight.members",
            "ordered_selected_member_coverage_mismatch",
        ));
    }
    Ok(ConfiguredFrameCoverage {
        global_member_ids,
        selected_members,
        selected_supports,
        selected_materials,
        selected_profiles,
        member_weight_sources,
        self_weight_source_id: weight.source_id.clone(),
        self_weight_members: weight.members.clone(),
        excluded_loads: g.analysis_load_ledger.excluded_loads.clone(),
    })
}

fn lookup(
    map: &BTreeMap<SemanticId, u64>,
    id: &SemanticId,
    field: &'static str,
) -> Result<u64, NumericInputError> {
    map.get(id)
        .copied()
        .ok_or_else(|| incomplete(field, "missing_source_identity"))
}
fn select_map(
    ids: &BTreeSet<SemanticId>,
    map: &BTreeMap<SemanticId, u64>,
    field: &'static str,
) -> Result<BTreeMap<SemanticId, u64>, NumericInputError> {
    ids.iter()
        .map(|id| Ok((id.clone(), lookup(map, id, field)?)))
        .collect()
}
