//! Bounded, payload-derived checks for an explicitly available reaction context.
//! This verifies declaration consistency; it does not attest solver execution or
//! establish a method identity that the archived Core DTO does not contain.

use super::{ProducerDeclarationView, ReactionLedgerError, binding, resource};
use crate::configured_input::{NumericInputEnvelope, ProjectionRequest};
use engineering_contracts::reactions::{ReactionAnalysisContext, ReactionTarget};
use engineering_contracts::source_identity::{
    FingerprintDeclaration, FingerprintKind, IdentityScope,
};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::io::{self, Write};
use structural_configurator::SemanticId;
use structural_core::{AnalysisTarget, StructuralAnalysisResult};

const MAX_HASHED_BYTES: usize = 16 << 20;

/// Hash the exact JSON bytes of the actual Structural result. The writer stops
/// at the existing bounded-domain scale without constructing an output Vec.
pub(super) fn result_digest(
    result: &StructuralAnalysisResult,
) -> Result<[u8; 32], ReactionLedgerError> {
    hash_json("result", |writer| serde_json::to_writer(writer, result))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn validate_context(
    numeric: &NumericInputEnvelope<'_>,
    context: &ReactionAnalysisContext,
    request: ProjectionRequest<'_>,
    request_hex: &str,
    result_hex: &str,
    actual_result_digest: &[u8; 32],
    producer: ProducerDeclarationView<'_>,
    record_count: usize,
) -> Result<(), ReactionLedgerError> {
    // ReactionRecord owns a context and the caller may provide an arbitrarily
    // large typed coverage vector. Bound it before any per-record clone.
    super::context_budget::check_context(context, producer, record_count)?;

    let request_json = checked_request_json(numeric, request)?;
    let actual_request_digest = hash_json("request", |writer| {
        serde_json::to_writer(
            writer,
            &(
                request_json,
                numeric.scope(),
                numeric.target(),
                numeric.structural_input_fingerprint(),
            ),
        )
    })?;
    if decode_sha256(request_hex)? != actual_request_digest {
        return Err(binding("context.request", "actual_request_digest_mismatch"));
    }
    if decode_sha256(result_hex)? != *actual_result_digest {
        return Err(binding("context.result", "actual_result_digest_mismatch"));
    }

    let expected_target = match numeric.target() {
        AnalysisTarget::Case(id) => ReactionTarget::Case(
            engineering_contracts::loads::LoadCaseId::try_new(id.get().to_string())?,
        ),
        AnalysisTarget::Combination(id) => ReactionTarget::Combination(
            engineering_contracts::loads::CombinationId::try_new(id.get().to_string())?,
        ),
    };
    if context.target() != &expected_target {
        return Err(binding("context.target", "numeric_target_mismatch"));
    }

    let input = context.request().input();
    if input.document_source() != numeric.config_source_identity().document_source() {
        return Err(binding(
            "context.input.document_source",
            "config_source_mismatch",
        ));
    }
    let numeric_hex = numeric.structural_input_fingerprint();
    check_scope(input.scope(), "ai-revit.structural.input", numeric_hex)?;
    check_scope(
        context.request().scope(),
        "ai-revit.configured.request",
        request_hex,
    )?;
    check_fingerprint(
        input.fingerprint(),
        FingerprintKind::Input,
        "structural_core.input_fingerprint",
        "structural-model-and-target",
        "structural_core.input",
        numeric_hex,
    )?;
    let request_fingerprint = context
        .request()
        .request_fingerprint()
        .ok_or_else(|| binding("context.request", "request_fingerprint_absent"))?;
    check_fingerprint(
        request_fingerprint,
        FingerprintKind::Request,
        "ai-revit.configured.request.json-sha256",
        "configured-analysis-request",
        "ai-revit.configured.request",
        request_hex,
    )?;
    check_fingerprint(
        context.result().result_fingerprint(),
        FingerprintKind::Result,
        "ai-revit.structural.result.json-sha256",
        "structural-analysis-result",
        "structural_core.result",
        result_hex,
    )?;

    let source = context.source();
    let manifest = source
        .source_fingerprint()
        .ok_or_else(|| binding("context.producer", "source_manifest_absent"))?;
    check_producer_digest(
        manifest,
        FingerprintKind::Source,
        producer.source_manifest_sha256,
    )?;
    if source.solver_version().map(|value| value.as_str()) != Some(producer.solver_version) {
        return Err(binding(
            "context.producer",
            "actual_solver_version_mismatch",
        ));
    }
    match (source.executable_fingerprint(), producer.executable_sha256) {
        (Some(declaration), Some(hex)) => {
            check_producer_digest(declaration, FingerprintKind::Executable, hex)?;
        }
        (None, None) => {}
        _ => {
            return Err(binding(
                "context.producer",
                "actual_executable_presence_mismatch",
            ));
        }
    }
    Ok(())
}

fn checked_request_json(
    numeric: &NumericInputEnvelope<'_>,
    request: ProjectionRequest<'_>,
) -> Result<serde_json::Value, ReactionLedgerError> {
    match request {
        ProjectionRequest::WholeBuilding => {
            let all_sections: BTreeSet<SemanticId> = numeric
                .source_config()
                .sections
                .iter()
                .map(|section| section.id.clone())
                .collect();
            if numeric.scope().section_ids != all_sections {
                return Err(binding("context.request", "whole_scope_mismatch"));
            }
            Ok(json!({ "scope": "WHOLE_BUILDING" }))
        }
        ProjectionRequest::Connected {
            seed,
            complete_scope,
        } => {
            if complete_scope != numeric.scope() || !complete_scope.section_ids.contains(seed) {
                return Err(binding(
                    "context.request",
                    "complete_scope_or_seed_mismatch",
                ));
            }
            let actual = structural_configurator::connected_analysis_scope(
                numeric.source_generated(),
                seed.as_str(),
            )?;
            if actual != *complete_scope {
                return Err(binding("context.request", "source_closure_mismatch"));
            }
            Ok(json!({
                "scope": "CONNECTED_COMPONENT",
                "seed_section_id": seed.as_str(),
            }))
        }
    }
}

fn check_scope(
    scope: &IdentityScope,
    namespace: &str,
    key: &str,
) -> Result<(), ReactionLedgerError> {
    if scope.namespace() != namespace || scope.key() != key {
        return Err(binding("context.scope", "namespace_or_key_mismatch"));
    }
    Ok(())
}

fn check_fingerprint(
    declaration: &FingerprintDeclaration,
    kind: FingerprintKind,
    scheme: &str,
    domain: &str,
    coverage_namespace: &str,
    hex: &str,
) -> Result<(), ReactionLedgerError> {
    let digest = decode_sha256(hex)?;
    let coverage = declaration.coverage().declared_sources()?;
    if declaration.kind() != kind
        || declaration.algorithm() != "sha256"
        || declaration.scheme() != scheme
        || declaration.domain() != domain
        || declaration.version() != 1
        || declaration.declared_digest_len() != 32
        || declaration.digest() != digest.as_slice()
        || coverage.len() != 1
        || coverage[0].namespace() != coverage_namespace
        || coverage[0].key() != hex
    {
        return Err(binding(
            "context.fingerprint",
            "declaration_profile_or_digest_mismatch",
        ));
    }
    Ok(())
}

fn check_producer_digest(
    declaration: &FingerprintDeclaration,
    kind: FingerprintKind,
    actual_hex: &str,
) -> Result<(), ReactionLedgerError> {
    let digest = decode_sha256(actual_hex)?;
    if declaration.kind() != kind
        || declaration.algorithm() != "sha256"
        || declaration.declared_digest_len() != 32
        || declaration.digest() != digest.as_slice()
    {
        return Err(binding(
            "context.producer",
            "actual_producer_digest_mismatch",
        ));
    }
    // The producer scheme/domain/coverage are explicit caller declarations.
    // The adapter checks actual digest, kind and presence against Core's view.
    Ok(())
}

fn decode_sha256(hex: &str) -> Result<[u8; 32], ReactionLedgerError> {
    if hex.len() != 64 {
        return Err(binding("context.sha256", "wrong_hex_length"));
    }
    let nibble = |byte| match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    };
    let mut digest = [0; 32];
    for (index, pair) in hex.as_bytes().chunks_exact(2).enumerate() {
        let high = nibble(pair[0]).ok_or_else(|| binding("context.sha256", "invalid_hex"))?;
        let low = nibble(pair[1]).ok_or_else(|| binding("context.sha256", "invalid_hex"))?;
        digest[index] = high * 16 + low;
    }
    Ok(digest)
}

fn hash_json<F>(field: &'static str, serialize: F) -> Result<[u8; 32], ReactionLedgerError>
where
    F: FnOnce(&mut BoundedHashWriter) -> Result<(), serde_json::Error>,
{
    let mut writer = BoundedHashWriter::new();
    let outcome = serialize(&mut writer);
    if writer.exceeded {
        return Err(resource(field, "byte_budget_exceeded"));
    }
    outcome.map_err(|_| binding(field, "serialization_failed"))?;
    let hash = writer.hasher.finalize();
    let mut digest = [0; 32];
    digest.copy_from_slice(&hash);
    Ok(digest)
}

struct BoundedHashWriter {
    hasher: Sha256,
    bytes: usize,
    exceeded: bool,
}

impl BoundedHashWriter {
    fn new() -> Self {
        Self {
            hasher: Sha256::new(),
            bytes: 0,
            exceeded: false,
        }
    }
}

impl Write for BoundedHashWriter {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        let Some(next) = self.bytes.checked_add(buffer.len()) else {
            self.exceeded = true;
            return Err(io::Error::other("bounded JSON byte counter overflow"));
        };
        if next > MAX_HASHED_BYTES {
            self.exceeded = true;
            return Err(io::Error::other("bounded JSON byte budget exceeded"));
        }
        self.hasher.update(buffer);
        self.bytes = next;
        Ok(buffer.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
