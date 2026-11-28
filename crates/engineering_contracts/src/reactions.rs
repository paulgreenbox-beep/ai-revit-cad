//! Support-reaction ownership, declared routing, and separate readiness proof.
//!
//! Each ReactionRecord retains one physical SupportAction. Shared ownership is
//! metadata on that record; this module never expands a shared action into
//! per-section copies or computes section totals.

use crate::actions::{ActionSide, FoundationId, SupportAction};
use crate::loads::{CombinationId, LoadCaseId};
use crate::source_identity::{
    EngineeringRequestIdentity, EngineeringResultIdentity, EngineeringSourceIdentity,
};
use crate::validation::{ContractError, checked_text};
use std::collections::{BTreeMap, BTreeSet};

/// A typed section identity.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SectionId(String);

impl SectionId {
    pub fn try_new(value: impl Into<String>) -> Result<Self, ContractError> {
        Ok(Self(checked_text(value.into(), "section id")?))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A typed physical support identity.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SupportId(String);

impl SupportId {
    pub fn try_new(value: impl Into<String>) -> Result<Self, ContractError> {
        Ok(Self(checked_text(value.into(), "support id")?))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A typed common-foundation group identity.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FoundationGroupId(String);

impl FoundationGroupId {
    pub fn try_new(value: impl Into<String>) -> Result<Self, ContractError> {
        Ok(Self(checked_text(value.into(), "foundation group id")?))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Preserve the exact legacy group key, which is a foundation's positive
    /// canonical decimal identity. Generic text admission remains unchanged;
    /// document/transport resource bounds are still the caller's responsibility.
    pub fn try_legacy_positive_decimal(value: impl Into<String>) -> Result<Self, ContractError> {
        let value = value.into();
        if value.is_empty() || value.starts_with('0') || !value.bytes().all(|b| b.is_ascii_digit()) {
            return Err(ContractError::InvalidOwnership(
                "legacy foundation group identity must be a positive canonical decimal string",
            ));
        }
        Ok(Self(value))
    }
}

#[cfg(test)]
mod legacy_group_identity_tests {
    use super::*;

    #[test]
    fn positive_decimal_group_keeps_full_target_and_generic_limit() {
        let raw = "7".repeat(4096);
        assert!(FoundationGroupId::try_new(raw.clone()).is_err());
        let group = FoundationGroupId::try_legacy_positive_decimal(raw.clone()).unwrap();
        let target = FoundationId::try_legacy_positive_decimal(raw.clone()).unwrap();
        let route = FoundationGroupRoute::try_new(
            SupportId::try_new("support").unwrap(), group, target,
            vec![SectionId::try_new("A").unwrap()],
        ).unwrap();
        assert_eq!(route.group_id().as_str(), raw);
        assert_eq!(route.target_foundation().as_str(), raw);
    }

    #[test]
    fn legacy_group_rejects_noncanonical_decimal_text() {
        for raw in ["", "0", "00", "01", "+1", "-1", "1.0", "1e3", " 1", "1 ", "١"] {
            assert!(FoundationGroupId::try_legacy_positive_decimal(raw).is_err());
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum OwnershipKind {
    Exclusive,
    Shared,
}

/// An immutable checked owner set for one physical support action.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SupportOwnership {
    kind: OwnershipKind,
    owners: Vec<SectionId>,
}

impl SupportOwnership {
    pub fn exclusive(owner: SectionId) -> Self {
        Self {
            kind: OwnershipKind::Exclusive,
            owners: vec![owner],
        }
    }

    pub fn shared(mut owners: Vec<SectionId>) -> Result<Self, ContractError> {
        owners.sort();
        if owners.windows(2).any(|pair| pair[0] == pair[1]) {
            return Err(ContractError::Duplicate("shared section owner"));
        }
        if owners.len() < 2 {
            return Err(ContractError::InvalidOwnership(
                "shared ownership requires more than one owner",
            ));
        }
        Ok(Self {
            kind: OwnershipKind::Shared,
            owners,
        })
    }

    pub fn owners(&self) -> &[SectionId] {
        &self.owners
    }

    pub fn is_shared(&self) -> bool {
        matches!(&self.kind, OwnershipKind::Shared)
    }
}

/// One checked route for one support into one common foundation group.
///
/// group_owners is the caller-declared complete membership of that group.
/// This module checks consistency and inclusion of every support owner; it
/// cannot authenticate the external group roster.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FoundationGroupRoute {
    support_id: SupportId,
    group_id: FoundationGroupId,
    target_foundation: FoundationId,
    group_owners: Vec<SectionId>,
}

impl FoundationGroupRoute {
    pub fn try_new(
        support_id: SupportId,
        group_id: FoundationGroupId,
        target_foundation: FoundationId,
        mut group_owners: Vec<SectionId>,
    ) -> Result<Self, ContractError> {
        group_owners.sort();
        if group_owners.is_empty() {
            return Err(ContractError::InvalidOwnership(
                "foundation group routing requires its complete owner set",
            ));
        }
        if group_owners.windows(2).any(|pair| pair[0] == pair[1]) {
            return Err(ContractError::Duplicate("foundation group owner"));
        }

        Ok(Self {
            support_id,
            group_id,
            target_foundation,
            group_owners,
        })
    }

    pub fn support_id(&self) -> &SupportId {
        &self.support_id
    }

    pub fn group_id(&self) -> &FoundationGroupId {
        &self.group_id
    }

    pub fn target_foundation(&self) -> &FoundationId {
        &self.target_foundation
    }

    /// Complete, sorted group membership asserted by the caller.
    pub fn group_owners(&self) -> &[SectionId] {
        &self.group_owners
    }
}

/// The caller-declared case or combination selected for a reaction analysis.
/// This label does not prove which load a solver actually processed.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ReactionTarget {
    Case(LoadCaseId),
    Combination(CombinationId),
}

/// Caller-supplied analysis identity. Its declarations are checked for an
/// internally consistent source, request, and result binding, not authenticated.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReactionAnalysisContext {
    source: EngineeringSourceIdentity,
    request: EngineeringRequestIdentity,
    result: EngineeringResultIdentity,
    target: ReactionTarget,
}

impl ReactionAnalysisContext {
    pub fn try_new(
        source: EngineeringSourceIdentity,
        request: EngineeringRequestIdentity,
        result: EngineeringResultIdentity,
        target: ReactionTarget,
    ) -> Result<Self, ContractError> {
        let context = Self {
            source,
            request,
            result,
            target,
        };
        context.validate_evidence()?;
        Ok(context)
    }

    fn validate_evidence(&self) -> Result<(), ContractError> {
        if self.source.source_fingerprint().is_none()
            || self.source.solver_version().is_none()
            || self.request.request_fingerprint().is_none()
        {
            return Err(ContractError::Unsupported(
                "reaction context requires source fingerprint, solver version, and request fingerprint",
            ));
        }
        if self.result.request() != &self.request {
            return Err(ContractError::InvalidOwnership(
                "reaction result belongs to a different request",
            ));
        }
        if self.result.source() != Some(&self.source) {
            return Err(ContractError::InvalidOwnership(
                "reaction result lacks matching source evidence",
            ));
        }
        Ok(())
    }

    pub fn source(&self) -> &EngineeringSourceIdentity {
        &self.source
    }

    pub fn request(&self) -> &EngineeringRequestIdentity {
        &self.request
    }

    pub fn result(&self) -> &EngineeringResultIdentity {
        &self.result
    }

    pub fn target(&self) -> &ReactionTarget {
        &self.target
    }
}

/// One physical support reaction. Its action remains in SupportOnStructure
/// convention until an explicit, separately reviewed adapter changes side.
#[derive(Clone, Debug, PartialEq)]
pub struct ReactionRecord {
    support_id: SupportId,
    action: SupportAction,
    ownership: SupportOwnership,
    context: ReactionAnalysisContext,
}

impl ReactionRecord {
    pub fn try_new(
        support_id: SupportId,
        action: SupportAction,
        ownership: SupportOwnership,
        context: ReactionAnalysisContext,
    ) -> Result<Self, ContractError> {
        if action.interface().support() != support_id.as_str() {
            return Err(ContractError::InvalidOwnership(
                "support id does not match action interface",
            ));
        }
        if action.side() != ActionSide::SupportOnStructure {
            return Err(ContractError::Unsupported(
                "reaction record requires SupportOnStructure action side",
            ));
        }

        Ok(Self {
            support_id,
            action,
            ownership,
            context,
        })
    }

    pub fn support_id(&self) -> &SupportId {
        &self.support_id
    }

    pub fn action(&self) -> &SupportAction {
        &self.action
    }

    pub fn ownership(&self) -> &SupportOwnership {
        &self.ownership
    }

    pub fn context(&self) -> &ReactionAnalysisContext {
        &self.context
    }
}

/// The only routing policy admitted by this baseline contract.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoutingPolicy {
    /// A section may belong to only one complete declared group roster, and
    /// one typed foundation target may belong to only one group. Multiple
    /// supports may route to that same foundation through its single group.
    SectionExclusiveGroups,
}

/// A raw ledger whose records may remain unallocated.
///
/// Shared reactions stay one record with multiple owners. No method expands,
/// partitions, or sums the action once per owner. Construction checks all
/// provided routes but does not assert coverage of an expected support set.
#[derive(Clone, Debug, PartialEq)]
pub struct ReactionLedger {
    records: Vec<ReactionRecord>,
    routes: Vec<FoundationGroupRoute>,
    policy: RoutingPolicy,
}

impl ReactionLedger {
    pub fn try_new(
        records: Vec<ReactionRecord>,
        routes: Vec<FoundationGroupRoute>,
        policy: RoutingPolicy,
    ) -> Result<Self, ContractError> {
        let mut record_ids = BTreeSet::new();
        for record in &records {
            if !record_ids.insert(record.support_id.clone()) {
                return Err(ContractError::Duplicate("support reaction id"));
            }
        }

        let mut route_ids = BTreeSet::new();
        let mut groups = BTreeMap::new();
        for route in &routes {
            if !route_ids.insert(route.support_id.clone()) {
                return Err(ContractError::Duplicate("support group route"));
            }
            if !record_ids.contains(&route.support_id) {
                return Err(ContractError::InvalidOwnership(
                    "group route references an absent support reaction",
                ));
            }

            match groups.get(&route.group_id) {
                Some((target, owners))
                    if target != &route.target_foundation || owners != &route.group_owners =>
                {
                    return Err(ContractError::InvalidOwnership(
                        "routes disagree on foundation target or complete group owners",
                    ));
                }
                Some(_) => {}
                None => {
                    groups.insert(
                        route.group_id.clone(),
                        (route.target_foundation.clone(), route.group_owners.clone()),
                    );
                }
            }
        }

        match policy {
            RoutingPolicy::SectionExclusiveGroups => {
                let mut group_by_section: BTreeMap<SectionId, FoundationGroupId> = BTreeMap::new();
                let mut group_by_foundation: BTreeMap<FoundationId, FoundationGroupId> =
                    BTreeMap::new();
                for (group_id, (target, owners)) in &groups {
                    if group_by_foundation
                        .insert(target.clone(), group_id.clone())
                        .is_some()
                    {
                        return Err(ContractError::InvalidOwnership(
                            "foundation target belongs to more than one group",
                        ));
                    }
                    for owner in owners {
                        if let Some(previous) =
                            group_by_section.insert(owner.clone(), group_id.clone())
                        {
                            if &previous != group_id {
                                return Err(ContractError::InvalidOwnership(
                                    "section belongs to more than one foundation group roster",
                                ));
                            }
                        }
                    }
                }
            }
        }

        for route in &routes {
            let Some(record) = records
                .iter()
                .find(|record| record.support_id == route.support_id)
            else {
                return Err(ContractError::InvalidOwnership(
                    "group route references an absent support reaction",
                ));
            };

            if record.action.interface().foundation() != Some(&route.target_foundation) {
                return Err(ContractError::InvalidOwnership(
                    "route target differs from action foundation identity",
                ));
            }

            if record
                .ownership
                .owners
                .iter()
                .any(|owner| route.group_owners.binary_search(owner).is_err())
            {
                return Err(ContractError::InvalidOwnership(
                    "foundation group route omits a support owner",
                ));
            }
        }

        Ok(Self {
            records,
            routes,
            policy,
        })
    }

    pub fn records(&self) -> &[ReactionRecord] {
        &self.records
    }

    pub fn routes(&self) -> &[FoundationGroupRoute] {
        &self.routes
    }

    pub fn policy(&self) -> RoutingPolicy {
        self.policy
    }

    /// Physical reaction records without an explicit group route remain
    /// preserved and visible as unallocated.
    pub fn unallocated_records(&self) -> impl Iterator<Item = &ReactionRecord> {
        self.records.iter().filter(|record| {
            !self
                .routes
                .iter()
                .any(|route| route.support_id == record.support_id)
        })
    }

    /// Check only that each provided record has a route. This is not a
    /// readiness proof: it knows no expected support set or analysis context.
    pub fn require_provided_routes(&self) -> Result<(), ContractError> {
        if self.unallocated_records().next().is_some() {
            return Err(ContractError::InvalidOwnership(
                "support reaction ledger contains unallocated records",
            ));
        }
        Ok(())
    }

    /// Prove exact expected support coverage, uniform analysis identity, and
    /// complete routing before a consumer uses the declared reactions.
    pub fn checked_ready(
        &self,
        expected_supports: &BTreeSet<SupportId>,
        expected_context: &ReactionAnalysisContext,
    ) -> Result<CheckedReactionLedger<'_>, ContractError> {
        if expected_supports.is_empty() {
            return Err(ContractError::UnknownCoverage);
        }
        expected_context.validate_evidence()?;
        let provided: BTreeSet<_> = self.records.iter().map(|r| r.support_id.clone()).collect();
        if &provided != expected_supports {
            return Err(ContractError::InvalidOwnership(
                "provided support reactions differ from expected support set",
            ));
        }
        if self.records.iter().any(|r| &r.context != expected_context) {
            return Err(ContractError::InvalidOwnership(
                "reaction analysis context differs from expected context",
            ));
        }
        self.require_provided_routes()?;
        Ok(CheckedReactionLedger {
            ledger: self,
            expected_supports: expected_supports.clone(),
            context: expected_context.clone(),
        })
    }

    /// Returns each assigned physical support once; owner sets are not expanded.
    pub fn routed_to_group<'a>(
        &'a self,
        group_id: &'a FoundationGroupId,
    ) -> impl Iterator<Item = (&'a ReactionRecord, &'a FoundationGroupRoute)> + 'a {
        self.routes.iter().filter_map(move |route| {
            if &route.group_id != group_id {
                return None;
            }
            self.records
                .iter()
                .find(|record| record.support_id == route.support_id)
                .map(|record| (record, route))
        })
    }
}

/// Immutable proof of the checks performed by `ReactionLedger::checked_ready`.
/// It certifies internal declarations only, not a solver or physical interface.
#[derive(Clone, Debug)]
pub struct CheckedReactionLedger<'a> {
    ledger: &'a ReactionLedger,
    expected_supports: BTreeSet<SupportId>,
    context: ReactionAnalysisContext,
}

impl<'a> CheckedReactionLedger<'a> {
    pub fn ledger(&self) -> &'a ReactionLedger {
        self.ledger
    }

    pub fn expected_supports(&self) -> &BTreeSet<SupportId> {
        &self.expected_supports
    }

    pub fn context(&self) -> &ReactionAnalysisContext {
        &self.context
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actions::{Force3, InterfaceIdentity, Moment3};
    use crate::coordinates::{CoordinateFrame, FrameId, ReferencePoint3};
    use crate::method_identity::MethodIdentity;
    use crate::source_identity::{
        DocumentIdentity, DocumentRevision, DocumentSourceIdentity, EngineeringInputIdentity,
        FingerprintCoverage, FingerprintDeclaration, FingerprintKind, IdentityScope,
        LoadSourceIdentity, SolverVersion,
    };

    fn source_id() -> LoadSourceIdentity {
        LoadSourceIdentity::try_new("synthetic", "reaction-source").unwrap()
    }

    fn fingerprint(kind: FingerprintKind, marker: u8) -> FingerprintDeclaration {
        FingerprintDeclaration::try_new(
            kind,
            "synthetic-digest",
            "test-v1",
            "reaction-fixture",
            1,
            1,
            vec![marker],
            FingerprintCoverage::try_declared_sources(vec![source_id()]).unwrap(),
        )
        .unwrap()
    }

    fn request(key: &str, with_fingerprint: bool) -> EngineeringRequestIdentity {
        let document = DocumentSourceIdentity::try_new(
            DocumentIdentity::try_new([1; 16]).unwrap(),
            DocumentRevision::try_new(0).unwrap(),
            None,
        )
        .unwrap();
        let input = EngineeringInputIdentity::try_new(
            document,
            IdentityScope::try_new("synthetic", "input").unwrap(),
            fingerprint(FingerprintKind::Input, 1),
        )
        .unwrap();
        EngineeringRequestIdentity::try_new(
            input,
            IdentityScope::try_new("synthetic", key).unwrap(),
            MethodIdentity::try_new("synthetic", "1", None, None).unwrap(),
            with_fingerprint.then(|| fingerprint(FingerprintKind::Request, 2)),
        )
        .unwrap()
    }

    fn source(version: &str, with_fingerprint: bool) -> EngineeringSourceIdentity {
        EngineeringSourceIdentity::try_new(
            IdentityScope::try_new("synthetic", "producer").unwrap(),
            with_fingerprint.then(|| fingerprint(FingerprintKind::Source, 3)),
            Some(SolverVersion::try_new(version).unwrap()),
            None,
        )
        .unwrap()
    }

    fn context(
        request_key: &str,
        version: &str,
        target: ReactionTarget,
    ) -> ReactionAnalysisContext {
        let request = request(request_key, true);
        let source = source(version, true);
        let result = EngineeringResultIdentity::try_new(
            request.clone(),
            fingerprint(FingerprintKind::Result, 4),
            Some(source.clone()),
        )
        .unwrap();
        ReactionAnalysisContext::try_new(source, request, result, target).unwrap()
    }

    fn case_target(id: &str) -> ReactionTarget {
        ReactionTarget::Case(LoadCaseId::try_new(id).unwrap())
    }

    fn frame() -> CoordinateFrame {
        CoordinateFrame::try_new(
            FrameId::try_new("world").unwrap(),
            FrameId::try_new("anchor").unwrap(),
            [0.0; 3],
            [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            "synthetic frame",
        )
        .unwrap()
    }

    fn action(support: &str, foundation: Option<&str>) -> SupportAction {
        let frame = frame();
        let interface = match foundation {
            Some(id) => InterfaceIdentity::try_new("structure", support, id).unwrap(),
            None => InterfaceIdentity::try_unbound("structure", support).unwrap(),
        };
        SupportAction::try_new(
            interface,
            ActionSide::SupportOnStructure,
            frame.clone(),
            ReferencePoint3::try_from_m(frame.clone(), [0.0; 3]).unwrap(),
            ReferencePoint3::try_from_m(frame.clone(), [0.0; 3]).unwrap(),
            Force3::try_from_kn([0.0, 0.0, 10.0]).unwrap(),
            Moment3::try_from_knm([0.0; 3]).unwrap(),
            source_id(),
        )
        .unwrap()
    }

    fn record(
        support: &str,
        foundation: Option<&str>,
        ownership: SupportOwnership,
        context: ReactionAnalysisContext,
    ) -> ReactionRecord {
        ReactionRecord::try_new(
            SupportId::try_new(support).unwrap(),
            action(support, foundation),
            ownership,
            context,
        )
        .unwrap()
    }

    fn route(support: &str, group: &str, target: &str, owners: &[&str]) -> FoundationGroupRoute {
        FoundationGroupRoute::try_new(
            SupportId::try_new(support).unwrap(),
            FoundationGroupId::try_new(group).unwrap(),
            FoundationId::try_new(target).unwrap(),
            owners
                .iter()
                .map(|owner| SectionId::try_new(*owner).unwrap())
                .collect(),
        )
        .unwrap()
    }

    fn expected(ids: &[&str]) -> BTreeSet<SupportId> {
        ids.iter()
            .map(|id| SupportId::try_new(*id).unwrap())
            .collect()
    }

    fn baseline_context() -> ReactionAnalysisContext {
        context("request-1", "solver-1", case_target("G"))
    }

    #[test]
    fn unbound_support_cannot_be_reversed_or_declared_on_foundation() {
        let unbound = action("S1", None);
        assert!(unbound.interface().foundation().is_none());
        assert!(unbound.opposite_side().is_err());
        assert!(
            SupportAction::try_new(
                unbound.interface().clone(),
                ActionSide::StructureOnFoundation,
                unbound.frame().clone(),
                unbound.application_point().clone(),
                unbound.moment_reference().clone(),
                unbound.force(),
                unbound.moment(),
                unbound.source().clone(),
            )
            .is_err()
        );
    }

    #[test]
    fn route_target_must_match_action_foundation_not_group_label() {
        let record = record(
            "S1",
            Some("F1"),
            SupportOwnership::exclusive(SectionId::try_new("A").unwrap()),
            baseline_context(),
        );
        assert!(
            ReactionLedger::try_new(
                vec![record],
                vec![route("S1", "F1", "F2", &["A"])],
                RoutingPolicy::SectionExclusiveGroups,
            )
            .is_err()
        );
    }

    #[test]
    fn readiness_requires_nonempty_exact_expected_support_set() {
        let context = baseline_context();
        let one = ReactionLedger::try_new(
            vec![record(
                "S1",
                Some("F1"),
                SupportOwnership::exclusive(SectionId::try_new("A").unwrap()),
                context.clone(),
            )],
            vec![route("S1", "G", "F1", &["A"])],
            RoutingPolicy::SectionExclusiveGroups,
        )
        .unwrap();
        assert!(one.require_provided_routes().is_ok());
        assert!(one.checked_ready(&expected(&[]), &context).is_err());
        assert!(
            one.checked_ready(&expected(&["S1", "S2"]), &context)
                .is_err()
        );
        assert!(one.checked_ready(&expected(&["S1"]), &context).is_ok());

        let two = ReactionLedger::try_new(
            vec![
                record(
                    "S1",
                    Some("F1"),
                    SupportOwnership::exclusive(SectionId::try_new("A").unwrap()),
                    context.clone(),
                ),
                record(
                    "S2",
                    Some("F1"),
                    SupportOwnership::exclusive(SectionId::try_new("B").unwrap()),
                    context.clone(),
                ),
            ],
            vec![
                route("S1", "G", "F1", &["A", "B"]),
                route("S2", "G", "F1", &["A", "B"]),
            ],
            RoutingPolicy::SectionExclusiveGroups,
        )
        .unwrap();
        assert!(two.checked_ready(&expected(&["S1"]), &context).is_err());
    }

    #[test]
    fn mixed_case_combination_request_and_source_cannot_be_ready() {
        let baseline = baseline_context();
        let variants = [
            context("request-1", "solver-1", case_target("Q")),
            context(
                "request-1",
                "solver-1",
                ReactionTarget::Combination(CombinationId::try_new("G+Q").unwrap()),
            ),
            context("request-2", "solver-1", case_target("G")),
            context("request-1", "solver-2", case_target("G")),
        ];
        for variant in variants {
            let ledger = ReactionLedger::try_new(
                vec![
                    record(
                        "S1",
                        Some("F1"),
                        SupportOwnership::exclusive(SectionId::try_new("A").unwrap()),
                        baseline.clone(),
                    ),
                    record(
                        "S2",
                        Some("F1"),
                        SupportOwnership::exclusive(SectionId::try_new("B").unwrap()),
                        variant,
                    ),
                ],
                vec![
                    route("S1", "G", "F1", &["A", "B"]),
                    route("S2", "G", "F1", &["A", "B"]),
                ],
                RoutingPolicy::SectionExclusiveGroups,
            )
            .unwrap();
            assert!(
                ledger
                    .checked_ready(&expected(&["S1", "S2"]), &baseline)
                    .is_err()
            );
        }
    }

    #[test]
    fn missing_fingerprints_or_mismatched_result_binding_reject_context() {
        let target = case_target("G");
        let good_request = request("request-1", true);
        let good_source = source("solver-1", true);
        let result = EngineeringResultIdentity::try_new(
            good_request.clone(),
            fingerprint(FingerprintKind::Result, 4),
            Some(good_source.clone()),
        )
        .unwrap();
        assert!(
            ReactionAnalysisContext::try_new(
                source("solver-1", false),
                good_request.clone(),
                result.clone(),
                target.clone(),
            )
            .is_err()
        );
        let missing_solver_source = EngineeringSourceIdentity::try_new(
            IdentityScope::try_new("synthetic", "producer").unwrap(),
            Some(fingerprint(FingerprintKind::Source, 3)),
            None,
            None,
        )
        .unwrap();
        let missing_solver_result = EngineeringResultIdentity::try_new(
            good_request.clone(),
            fingerprint(FingerprintKind::Result, 4),
            Some(missing_solver_source.clone()),
        )
        .unwrap();
        assert!(
            ReactionAnalysisContext::try_new(
                missing_solver_source,
                good_request.clone(),
                missing_solver_result,
                target.clone(),
            )
            .is_err()
        );
        assert!(
            ReactionAnalysisContext::try_new(
                good_source.clone(),
                request("request-1", false),
                result.clone(),
                target.clone(),
            )
            .is_err()
        );
        let wrong_request_result = EngineeringResultIdentity::try_new(
            request("request-2", true),
            fingerprint(FingerprintKind::Result, 4),
            Some(good_source.clone()),
        )
        .unwrap();
        assert!(
            ReactionAnalysisContext::try_new(
                good_source.clone(),
                good_request.clone(),
                wrong_request_result,
                target.clone(),
            )
            .is_err()
        );
        let missing_source_result = EngineeringResultIdentity::try_new(
            good_request.clone(),
            fingerprint(FingerprintKind::Result, 4),
            None,
        )
        .unwrap();
        assert!(
            ReactionAnalysisContext::try_new(
                good_source.clone(),
                good_request.clone(),
                missing_source_result,
                target.clone(),
            )
            .is_err()
        );
        let wrong_source_result = EngineeringResultIdentity::try_new(
            good_request.clone(),
            fingerprint(FingerprintKind::Result, 4),
            Some(source("solver-2", true)),
        )
        .unwrap();
        assert!(
            ReactionAnalysisContext::try_new(
                good_source,
                good_request,
                wrong_source_result,
                target,
            )
            .is_err()
        );
    }

    #[test]
    fn declared_section_cannot_be_split_between_group_rosters() {
        let context = baseline_context();
        let records = vec![
            record(
                "S1",
                Some("F1"),
                SupportOwnership::exclusive(SectionId::try_new("A").unwrap()),
                context.clone(),
            ),
            record(
                "S2",
                Some("F2"),
                SupportOwnership::exclusive(SectionId::try_new("B").unwrap()),
                context,
            ),
        ];
        let routes = vec![
            route("S1", "G1", "F1", &["A", "X"]),
            route("S2", "G2", "F2", &["B", "X"]),
        ];
        let result =
            ReactionLedger::try_new(records, routes, RoutingPolicy::SectionExclusiveGroups);
        assert!(matches!(
            result,
            Err(crate::validation::ContractError::InvalidOwnership(
                "section belongs to more than one foundation group roster"
            ))
        ));
    }

    #[test]
    fn one_foundation_cannot_be_split_between_distinct_groups() {
        let context = baseline_context();
        let records = vec![
            record(
                "S1",
                Some("F1"),
                SupportOwnership::exclusive(SectionId::try_new("A").unwrap()),
                context.clone(),
            ),
            record(
                "S2",
                Some("F1"),
                SupportOwnership::exclusive(SectionId::try_new("B").unwrap()),
                context,
            ),
        ];
        let routes = vec![
            route("S1", "G1", "F1", &["A"]),
            route("S2", "G2", "F1", &["B"]),
        ];
        assert!(
            ReactionLedger::try_new(records, routes, RoutingPolicy::SectionExclusiveGroups,)
                .is_err()
        );
    }

    #[test]
    fn one_group_can_route_two_supports_to_the_same_foundation() {
        let context = baseline_context();
        let records = vec![
            record(
                "S1",
                Some("F1"),
                SupportOwnership::exclusive(SectionId::try_new("A").unwrap()),
                context.clone(),
            ),
            record(
                "S2",
                Some("F1"),
                SupportOwnership::exclusive(SectionId::try_new("B").unwrap()),
                context.clone(),
            ),
        ];
        let routes = vec![
            route("S1", "G", "F1", &["A", "B"]),
            route("S2", "G", "F1", &["A", "B"]),
        ];
        let ledger =
            ReactionLedger::try_new(records, routes, RoutingPolicy::SectionExclusiveGroups)
                .unwrap();
        let checked = ledger
            .checked_ready(&expected(&["S1", "S2"]), &context)
            .unwrap();
        assert_eq!(checked.ledger().routes().len(), 2);
        assert_eq!(
            checked
                .ledger()
                .routed_to_group(&FoundationGroupId::try_new("G").unwrap())
                .count(),
            2
        );
    }

    #[test]
    fn shared_support_stays_one_record_in_checked_group() {
        let context = baseline_context();
        let shared = SupportOwnership::shared(vec![
            SectionId::try_new("A").unwrap(),
            SectionId::try_new("B").unwrap(),
        ])
        .unwrap();
        let group = FoundationGroupId::try_new("G").unwrap();
        let ledger = ReactionLedger::try_new(
            vec![record("S1", Some("F1"), shared, context.clone())],
            vec![route("S1", "G", "F1", &["A", "B"])],
            RoutingPolicy::SectionExclusiveGroups,
        )
        .unwrap();
        let checked = ledger.checked_ready(&expected(&["S1"]), &context).unwrap();
        assert_eq!(checked.ledger().records().len(), 1);
        assert_eq!(checked.ledger().routed_to_group(&group).count(), 1);
        assert!(checked.ledger().records()[0].ownership().is_shared());
    }

    #[test]
    fn unbound_unallocated_record_remains_inspectable_but_not_ready() {
        let context = baseline_context();
        let ledger = ReactionLedger::try_new(
            vec![record(
                "S1",
                None,
                SupportOwnership::exclusive(SectionId::try_new("A").unwrap()),
                context.clone(),
            )],
            vec![],
            RoutingPolicy::SectionExclusiveGroups,
        )
        .unwrap();
        assert_eq!(ledger.unallocated_records().count(), 1);
        assert!(ledger.require_provided_routes().is_err());
        assert!(ledger.checked_ready(&expected(&["S1"]), &context).is_err());
        assert!(
            ReactionLedger::try_new(
                ledger.records().to_vec(),
                vec![route("S1", "G", "F1", &["A"])],
                RoutingPolicy::SectionExclusiveGroups,
            )
            .is_err()
        );
    }
}
