//! Core-owned extraction from immutable authoritative DTOs.
//!
//! Document authority, persisted DTOs and solver execution stay with their
//! existing owners. Gate 2.1 consumer admission follows independent parity review.

use crate::{CoreError, FoundationLoadSource, FoundationStructuralInput};
use engineering_adapters::foundation_transfer::{
    FoundationReactionView, transfer_foundation_reactions,
};
use engineering_contracts::actions::{
    ActionSide, Force3, FoundationId, InterfaceIdentity, Moment3, SupportAction,
};
use engineering_contracts::coordinates::{CoordinateFrame, FrameId, ReferencePoint3};
use engineering_contracts::source_identity::LoadSourceIdentity;

fn bridge_error(error: impl std::fmt::Display) -> CoreError {
    CoreError::InvalidDocument(format!("structural/foundation: {error}"))
}

/// Gate 2.1 immutable transfer; retained legacy helper remains the parity oracle.
pub(crate) fn resolve_foundation_input_via_contracts(
    input: &FoundationStructuralInput,
    result: &structural_core::StructuralAnalysisResult,
) -> Result<Option<foundation_core::RigidMatInput>, CoreError> {
    // Preserve the original Option and manual branch admission/priority.
    let Some(mut foundation) = input.foundation.clone() else {
        return Ok(None);
    };
    if input.foundation_load_source == FoundationLoadSource::StructuralReactions {
        crate::foundation_structural::validate_structural_result_binding(input, result)?;
        // Project only the historical refusal for an invalid raw reference.
        // No successful fallback can bypass the typed boundary. Reusing the
        // retained authority preserves error details and priority (including
        // an empty supplied-reaction list) without duplicating kernel checks.
        if input
            .foundation_reference_point_m
            .iter()
            .any(|v| !v.is_finite())
        {
            return match crate::foundation_structural::legacy_resolve_foundation_input(
                input, result,
            ) {
                Err(error) => Err(error),
                Ok(_) => Err(bridge_error(
                    "legacy unexpectedly accepted a nonfinite reference",
                )),
            };
        }
        let input_fingerprint = input.fingerprint()?;
        let frame_id = FrameId::try_new("ai-revit:global-rh-z-up").map_err(bridge_error)?;
        let frame = CoordinateFrame::try_new(
            frame_id.clone(),
            frame_id,
            [0.0; 3],
            [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            format!("Existing Core global RH Z-up convention; input={input_fingerprint}"),
        )
        .map_err(bridge_error)?;
        let base = ReferencePoint3::try_from_m(frame.clone(), input.foundation_reference_point_m)
            .map_err(bridge_error)?;
        let target = FoundationId::try_legacy_positive_decimal(foundation.foundation_id.as_str())
            .map_err(bridge_error)?;
        let source_ids: Vec<_> = result
            .reactions
            .iter()
            .map(|reaction| format!("structural-support:{}", reaction.node.get()))
            .collect();
        let actions: Vec<_> = result
            .reactions
            .iter()
            .zip(&source_ids)
            .map(|(reaction, source_id)| {
                let point = ReferencePoint3::try_from_m(frame.clone(), reaction.position_m)?;
                SupportAction::try_new(
                    InterfaceIdentity::try_with_foundation_id(
                        format!("structural-input:{input_fingerprint}"),
                        reaction.node.get().to_string(),
                        target.clone(),
                    )?,
                    ActionSide::SupportOnStructure,
                    frame.clone(),
                    point.clone(),
                    point,
                    Force3::try_from_kn([
                        reaction.force_moment[0],
                        reaction.force_moment[1],
                        reaction.force_moment[2],
                    ])?,
                    Moment3::try_from_knm([
                        reaction.force_moment[3],
                        reaction.force_moment[4],
                        reaction.force_moment[5],
                    ])?,
                    LoadSourceIdentity::try_new(
                        format!("ai_revit_core.resolve_foundation_input:{input_fingerprint}"),
                        source_id.clone(),
                    )?,
                )
            })
            .collect::<Result<_, _>>()
            .map_err(bridge_error)?;
        let views: Vec<_> = actions
            .iter()
            .zip(&source_ids)
            .map(|(action, source_id)| FoundationReactionView::try_new(action, source_id))
            .collect::<Result<_, _>>()
            .map_err(bridge_error)?;
        foundation.load = transfer_foundation_reactions(&views, &target, &base)
            .map_err(bridge_error)?
            .into_pressure_load();
    }
    foundation_core::validate_input(&foundation).map_err(bridge_error)?;
    Ok(Some(foundation))
}

/// Gate 2.2 immutable projection. Core owns source authority, authored closure,
/// persisted definition/fingerprint and source operation; the leaf envelope
/// checks actual immutable numeric payload rather than descriptive selection.
pub(crate) fn configured_analysis_input_via_contracts(
    source: &crate::ConfiguredBuildingState,
    request: &crate::ConfiguratorAnalysisRequest,
) -> Result<crate::ConfiguredAnalysisInput, CoreError> {
    use crate::configured_building::configurator_error;
    use engineering_adapters::configured_input::{
        ConfiguredNumericSource, ProjectionRequest, project_configured_numeric,
    };
    use engineering_contracts::source_identity::{
        DocumentIdentity, DocumentSourceIdentity, EngineeringInputIdentity, FingerprintCoverage,
        FingerprintDeclaration, FingerprintKind, IdentityScope,
    };

    let readiness = crate::configured_analysis_readiness(source, request)?;
    let crate::ConfiguratorAnalysisReadiness::Ready {
        scope,
        nodes,
        members,
    } = readiness
    else {
        return Err(configurator_error(format!(
            "analysis is blocked: {readiness:?}"
        )));
    };
    // The existing state records an authored operation, not a document revision.
    let doc_source = DocumentSourceIdentity::try_with_unknown_revision(
        DocumentIdentity::try_new(*source.source_revision.document_uuid.as_bytes())
            .map_err(configurator_error)?,
        Some(source.source_revision.operation_id.get()),
    )
    .map_err(configurator_error)?;
    let config_digest =
        decode_sha256(&source.generated.config_fingerprint).map_err(configurator_error)?;
    let config_source_id = LoadSourceIdentity::try_new(
        "structural_configurator.canonical_config",
        source.building.id.to_string(),
    )
    .map_err(configurator_error)?;
    let identity = EngineeringInputIdentity::try_new(
        doc_source,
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
            config_digest,
            FingerprintCoverage::try_declared_sources(vec![config_source_id])
                .map_err(configurator_error)?,
        )
        .map_err(configurator_error)?,
    )
    .map_err(configurator_error)?;
    let numeric_source =
        ConfiguredNumericSource::try_new(&source.building, &source.generated, &identity)
            .map_err(configured_numeric_error)?;
    let projection_request = match request {
        crate::ConfiguratorAnalysisRequest::WholeBuilding => ProjectionRequest::WholeBuilding,
        crate::ConfiguratorAnalysisRequest::ConnectedComponent { seed_section_id } => {
            ProjectionRequest::Connected {
                seed: seed_section_id,
                complete_scope: &scope,
            }
        }
    };
    let projection = project_configured_numeric(numeric_source, projection_request)
        .map_err(configured_numeric_error)?
        .into_projection();
    if projection.scope != scope
        || projection.model.nodes.len() != nodes
        || projection.model.members.len() != members
    {
        return Err(configurator_error(
            "dense projection omits physical component nodes or members",
        ));
    }
    let definition = crate::FoundationStructuralInput {
        structural_model: projection.model,
        analysis_target: projection.target,
        foundation: None,
        foundation_load_source: crate::FoundationLoadSource::StructuralReactions,
        foundation_reference_point_m: [0.0; 3],
    };
    definition.validate()?;
    crate::configured_analysis::validate_dense_mapping(
        source,
        &scope,
        &projection.dense_ids,
        &definition.structural_model,
    )?;
    let input = crate::FoundationStructuralInputState {
        input_fingerprint: definition.fingerprint()?,
        definition,
        source_revision: source.source_revision.clone(),
    };
    Ok(crate::ConfiguredAnalysisInput {
        scope,
        dense_ids: projection.dense_ids,
        input,
    })
}

fn configured_numeric_error(
    error: engineering_adapters::configured_input::NumericInputError,
) -> CoreError {
    match error {
        // Legacy definition.validate owns Structural errors after projection.
        // Earlier pure-envelope validation must retain that exact namespace.
        engineering_adapters::configured_input::NumericInputError::Structural(error) => {
            bridge_error(error)
        }
        other => crate::configured_building::configurator_error(other),
    }
}

fn decode_sha256(value: &str) -> Result<Vec<u8>, &'static str> {
    if value.len() != 64 || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("invalid declared SHA-256 source digest");
    }
    value
        .as_bytes()
        .chunks_exact(2)
        .map(|pair| {
            let text =
                std::str::from_utf8(pair).map_err(|_| "invalid declared SHA-256 source digest")?;
            u8::from_str_radix(text, 16).map_err(|_| "invalid declared SHA-256 source digest")
        })
        .collect()
}
