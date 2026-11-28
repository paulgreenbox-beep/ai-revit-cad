//! Immutable reaction extraction. Core retains Document authority and archives.
use crate::configured_building::configurator_error;
use crate::*;
use engineering_adapters::configured_input::{
    ConfiguredNumericSource, ProjectionCandidate, ProjectionRequest, validate_candidate,
};
use engineering_adapters::reaction_ledger::{
    ContextBindingView, FoundationGroupView, reaction_ledger,
};
use engineering_contracts::source_identity::{
    DocumentIdentity, DocumentSourceIdentity, EngineeringInputIdentity, FingerprintCoverage,
    FingerprintDeclaration, FingerprintKind, IdentityScope, LoadSourceIdentity,
};

/// Gate 2.3 admitted this raw boundary after parity and independent review.
pub(crate) fn reaction_ledger_via_contracts(
    source: &ConfiguredBuildingState,
    plan: &ConfiguredAnalysisInput,
    result: &structural_core::StructuralAnalysisResult,
    request: &ConfiguratorAnalysisRequest,
) -> Result<ConfiguratorReactionLedger, CoreError> {
    // Preserve the legacy refusal priority before checking additional proofs.
    structural_core::validate_result_binding(
        &plan.input.definition.structural_model,
        plan.input.definition.analysis_target,
        result,
    )
    .map_err(configurator_error)?;
    source.validate()?;
    if plan.input.source_revision != source.source_revision {
        return Err(configurator_error(
            "reaction plan source revision differs from its source",
        ));
    }
    if plan.input.input_fingerprint != plan.input.definition.fingerprint()? {
        return Err(configurator_error(
            "reaction plan input fingerprint differs from its definition",
        ));
    }
    let identity = numeric_source_identity(source)?;
    let numeric_source =
        ConfiguredNumericSource::try_new(&source.building, &source.generated, &identity)
            .map_err(configurator_error)?;
    let projection_request = match request {
        ConfiguratorAnalysisRequest::WholeBuilding => ProjectionRequest::WholeBuilding,
        ConfiguratorAnalysisRequest::ConnectedComponent { seed_section_id } => {
            ProjectionRequest::Connected {
                seed: seed_section_id,
                complete_scope: &plan.scope,
            }
        }
    };
    let numeric = validate_candidate(
        numeric_source,
        projection_request,
        ProjectionCandidate {
            scope: plan.scope.clone(),
            dense_ids: plan.dense_ids.clone(),
            model: plan.input.definition.structural_model.clone(),
            target: plan.input.definition.analysis_target,
        },
    )
    .map_err(configurator_error)?;
    let groups: Vec<_> = source
        .foundation_groups
        .values()
        .map(|group| FoundationGroupView {
            foundation_id: &group.foundation_id,
            member_section_ids: &group.member_section_ids,
        })
        .collect();
    // These historical DTOs have no persisted method ID/version. Do not infer
    // one from producer text or turn raw completeness into a rich ledger PASS.
    let envelope = reaction_ledger(
        &numeric,
        result,
        &groups,
        ContextBindingView::Unavailable("legacy_archive_has_no_method_identity"),
    )
    .map_err(configurator_error)?;
    let projection = envelope.legacy_projection();
    Ok(ConfiguratorReactionLedger {
        reactions: projection
            .reactions
            .iter()
            .map(|reaction| ConfiguredSupportReaction {
                support_node_id: reaction.support_node_id.clone(),
                section_owners: reaction.section_owners.clone(),
                ownership: if reaction.section_owners.len() == 1 {
                    ConfiguredReactionOwnership::Exclusive {
                        section_id: reaction.section_owners.iter().next().unwrap().clone(),
                    }
                } else {
                    ConfiguredReactionOwnership::SharedUnallocated
                },
                foundation_group_id: reaction.foundation_group_id.clone(),
                position_m: reaction.position_m,
                force_moment: reaction.force_moment,
            })
            .collect(),
        exclusive_section_totals: projection.exclusive_section_totals.clone(),
        shared_unallocated_total: projection.shared_unallocated_total,
        global_total: projection.global_total,
    })
}

fn numeric_source_identity(
    source: &ConfiguredBuildingState,
) -> Result<EngineeringInputIdentity, CoreError> {
    let digest = &source.generated.config_fingerprint;
    if digest.len() != 64 || !digest.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(configurator_error("invalid declared SHA-256 source digest"));
    }
    let bytes = digest
        .as_bytes()
        .chunks_exact(2)
        .map(|pair| {
            let text = std::str::from_utf8(pair).map_err(configurator_error)?;
            u8::from_str_radix(text, 16).map_err(configurator_error)
        })
        .collect::<Result<Vec<_>, _>>()?;
    EngineeringInputIdentity::try_new(
        DocumentSourceIdentity::try_with_unknown_revision(
            DocumentIdentity::try_new(*source.source_revision.document_uuid.as_bytes())
                .map_err(configurator_error)?,
            Some(source.source_revision.operation_id.get()),
        )
        .map_err(configurator_error)?,
        IdentityScope::try_new(
            "ai-revit.configurator.config-input",
            source.building.id.to_string(),
        )
        .map_err(configurator_error)?,
        FingerprintDeclaration::try_new(
            FingerprintKind::Input,
            "sha256",
            "structural_configurator.canonical_config.json-sha256",
            "configured-building.analytical-parameters",
            1,
            32,
            bytes,
            FingerprintCoverage::try_declared_sources(vec![
                LoadSourceIdentity::try_new(
                    "structural_configurator.canonical_config",
                    source.building.id.to_string(),
                )
                .map_err(configurator_error)?,
            ])
            .map_err(configurator_error)?,
        )
        .map_err(configurator_error)?,
    )
    .map_err(configurator_error)
}
