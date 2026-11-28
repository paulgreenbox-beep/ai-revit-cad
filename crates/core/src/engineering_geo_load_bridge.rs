//! Gate 2.4 admitted transfer. Core-owned extraction; no persistence or solver call.
use crate::{ConfiguratorAnalysisSnapshot, ConfiguredFoundationStatus, CoreError};
use engineering_adapters::foundation_transfer::{
    FoundationReactionView, legacy_global_frame, transfer_foundation_reactions,
};
use engineering_contracts::actions::{
    ActionSide, Force3, FoundationId as ContractFoundationId, InterfaceIdentity, Moment3,
    SupportAction,
};
use engineering_contracts::coordinates::ReferencePoint3;
use engineering_contracts::source_identity::LoadSourceIdentity;

fn load_error(error: impl std::fmt::Display) -> CoreError {
    CoreError::InvalidDocument(format!("GEO/foundation load: {error}"))
}

/// Immutable shadow for the configured GEO-foundation group transfer.
/// Document selection, archive validation and currentness stay in the wrapper.
pub(crate) fn configured_group_load_via_contracts(
    snapshot: &ConfiguratorAnalysisSnapshot,
    foundation_id: &str,
    placement: &foundation_core::FoundationPlacement,
) -> Result<foundation_core::PressureLoad, CoreError> {
    let id = foundation_core::FoundationId::new(foundation_id).map_err(load_error)?;
    if crate::geo_foundation::placement_id(placement) != foundation_id {
        return Err(load_error(
            "configured load foundation identity differs from its GEO placement",
        ));
    }
    let group = snapshot.source.foundation_groups.get(&id).ok_or_else(|| {
        load_error("configured source has no exact selected foundation assignment group")
    })?;
    let calculation = snapshot
        .foundations
        .iter()
        .find(|calculation| calculation.foundation_id == id)
        .ok_or_else(|| {
            load_error("configured archive has no outcome for the selected foundation group")
        })?;
    if !matches!(
        calculation.status,
        ConfiguredFoundationStatus::Computed | ConfiguredFoundationStatus::CalculationFailed
    ) || calculation.effective_input.is_none()
        || calculation.support_node_ids.is_empty()
    {
        return Err(load_error(
            "selected configured foundation demand is incomplete, shared/unallocated, or has no assigned supports",
        ));
    }
    let reactions: Vec<_> = snapshot
        .reactions
        .reactions
        .iter()
        .filter(|reaction| {
            !reaction
                .section_owners
                .is_disjoint(&group.member_section_ids)
        })
        .collect();
    if reactions.is_empty()
        || reactions
            .iter()
            .any(|reaction| reaction.foundation_group_id.as_ref() != Some(&id))
        || reactions
            .iter()
            .map(|reaction| reaction.support_node_id.clone())
            .collect::<std::collections::BTreeSet<_>>()
            != calculation.support_node_ids
    {
        return Err(load_error(
            "configured reaction ledger is incomplete or not exclusively routed to the selected common foundation group",
        ));
    }
    let foundation_core::FoundationPlacement::Raft { center_m, .. } = placement else {
        return Err(load_error(
            "configured numerical load transfer currently supports an explicit rectangular raft only",
        ));
    };

    // The legacy kernel owns the exact field/reason error for raw numeric
    // invalidity. Use only its Err; never accept a successful legacy fallback.
    let raw_numeric_invalid = !center_m.iter().all(|coordinate| coordinate.is_finite())
        || reactions.iter().any(|reaction| {
            reaction
                .position_m
                .iter()
                .chain(reaction.force_moment.iter())
                .any(|component| !component.is_finite())
        });
    if raw_numeric_invalid {
        return match crate::geo_foundation_loads::legacy_configured_group_load(
            snapshot,
            foundation_id,
            placement,
        ) {
            Err(error) => Err(error),
            Ok(_) => Err(load_error(
                "legacy unexpectedly accepted raw nonfinite configured reaction data",
            )),
        };
    }

    let target = ContractFoundationId::try_legacy_positive_decimal(foundation_id.to_owned())
        .map_err(load_error)?;
    let namespace = format!("configured-snapshot:{}", snapshot.content_fingerprint);
    let frame = legacy_global_frame(format!(
        "Configured support reactions in legacy global RH Z-up; snapshot={}",
        snapshot.content_fingerprint
    ))
    .map_err(load_error)?;
    let base = ReferencePoint3::try_from_m(frame.clone(), *center_m).map_err(load_error)?;
    let mut actions = Vec::with_capacity(reactions.len());
    let mut source_keys = Vec::with_capacity(reactions.len());
    for reaction in &reactions {
        let semantic_id = reaction.support_node_id.to_string();
        let source_key = format!("configured-support:{semantic_id}");
        let point =
            ReferencePoint3::try_from_m(frame.clone(), reaction.position_m).map_err(load_error)?;
        let force = reaction.force_moment;
        let action = SupportAction::try_new(
            InterfaceIdentity::try_with_foundation_id(
                namespace.clone(),
                semantic_id,
                target.clone(),
            )
            .map_err(load_error)?,
            ActionSide::SupportOnStructure,
            frame.clone(),
            point.clone(),
            point,
            Force3::try_from_kn([force[0], force[1], force[2]]).map_err(load_error)?,
            Moment3::try_from_knm([force[3], force[4], force[5]]).map_err(load_error)?,
            LoadSourceIdentity::try_new(namespace.clone(), source_key.clone())
                .map_err(load_error)?,
        )
        .map_err(load_error)?;
        actions.push(action);
        source_keys.push(source_key);
    }
    let views: Vec<_> = actions
        .iter()
        .zip(&source_keys)
        .map(|(action, source_key)| FoundationReactionView::try_new(action, source_key))
        .collect::<Result<_, _>>()
        .map_err(load_error)?;
    transfer_foundation_reactions(&views, &target, &base)
        .map(|transfer| transfer.into_pressure_load())
        .map_err(load_error)
}
