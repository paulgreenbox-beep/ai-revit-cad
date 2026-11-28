//! Admission for rich, caller-declared reaction contexts before record clones.
//!
//! This is a borrowed size check only. It neither reconstructs nor authenticates
//! identities and never invokes a solver or accesses Core/Document state.

use super::{ProducerDeclarationView, ReactionLedgerError};
use engineering_contracts::reactions::{ReactionAnalysisContext, ReactionTarget};
use engineering_contracts::source_identity::{
    EngineeringInputIdentity, EngineeringRequestIdentity, EngineeringResultIdentity,
    EngineeringSourceIdentity, FingerprintDeclaration,
};

const MAX_COVERAGE_ITEMS: usize = 100_000;
const MAX_CONTEXT_BYTES: usize = 16 << 20;

/// Bound a context and its repeated owned copies before records clone it.
pub(super) fn check_context(
    context: &ReactionAnalysisContext,
    producer: ProducerDeclarationView<'_>,
    record_count: usize,
) -> Result<(), ReactionLedgerError> {
    let mut coverage_total = 0usize;
    let mut actual_bytes = 0usize;
    let mut cloned_context_bytes = 0usize;

    add_source(
        context.source(),
        &mut coverage_total,
        &mut actual_bytes,
        &mut cloned_context_bytes,
    )?;
    add_request(
        context.request(),
        &mut coverage_total,
        &mut actual_bytes,
        &mut cloned_context_bytes,
    )?;
    add_result(
        context.result(),
        &mut coverage_total,
        &mut actual_bytes,
        &mut cloned_context_bytes,
    )?;
    let target_text = match context.target() {
        ReactionTarget::Case(id) => id.as_str(),
        ReactionTarget::Combination(id) => id.as_str(),
    };
    add_context_bytes(&mut actual_bytes, &mut cloned_context_bytes, target_text)?;

    // The producer view is borrowed and is not cloned into each record, but its
    // raw text is part of this admission budget before digest comparisons.
    add_bytes(
        &mut actual_bytes,
        producer.source_manifest_sha256.len(),
        "context.producer",
    )?;
    if let Some(executable_sha256) = producer.executable_sha256 {
        add_bytes(
            &mut actual_bytes,
            executable_sha256.len(),
            "context.producer",
        )?;
    }
    add_bytes(
        &mut actual_bytes,
        producer.solver_version.len(),
        "context.producer",
    )?;

    // Every record owns a context; the envelope retains one additional copy.
    let copies = record_count
        .checked_add(1)
        .ok_or_else(|| resource("context.record_copies", "copy_count_overflow"))?;
    let Some(repeated_bytes) = cloned_context_bytes.checked_mul(copies) else {
        return Err(resource("context.record_copies", "byte_count_overflow"));
    };
    if repeated_bytes > MAX_CONTEXT_BYTES {
        return Err(resource("context.record_copies", "byte_budget_exceeded"));
    }
    Ok(())
}

fn add_source(
    source: &EngineeringSourceIdentity,
    coverage_total: &mut usize,
    actual_bytes: &mut usize,
    cloned_context_bytes: &mut usize,
) -> Result<(), ReactionLedgerError> {
    add_scope(source.scope(), actual_bytes, cloned_context_bytes)?;
    if let Some(fingerprint) = source.source_fingerprint() {
        add_fingerprint(
            fingerprint,
            coverage_total,
            actual_bytes,
            cloned_context_bytes,
        )?;
    }
    if let Some(version) = source.solver_version() {
        add_context_bytes(actual_bytes, cloned_context_bytes, version.as_str())?;
    }
    if let Some(fingerprint) = source.executable_fingerprint() {
        add_fingerprint(
            fingerprint,
            coverage_total,
            actual_bytes,
            cloned_context_bytes,
        )?;
    }
    Ok(())
}

fn add_request(
    request: &EngineeringRequestIdentity,
    coverage_total: &mut usize,
    actual_bytes: &mut usize,
    cloned_context_bytes: &mut usize,
) -> Result<(), ReactionLedgerError> {
    add_input(
        request.input(),
        coverage_total,
        actual_bytes,
        cloned_context_bytes,
    )?;
    add_scope(request.scope(), actual_bytes, cloned_context_bytes)?;
    let method = request.method();
    add_context_bytes(actual_bytes, cloned_context_bytes, method.method())?;
    add_context_bytes(actual_bytes, cloned_context_bytes, method.version())?;
    if let Some(problem) = method.physical_problem() {
        add_context_bytes(actual_bytes, cloned_context_bytes, problem)?;
    }
    if let Some(edition) = method.normative_edition() {
        add_context_bytes(actual_bytes, cloned_context_bytes, edition)?;
    }
    if let Some(fingerprint) = request.request_fingerprint() {
        add_fingerprint(
            fingerprint,
            coverage_total,
            actual_bytes,
            cloned_context_bytes,
        )?;
    }
    Ok(())
}

fn add_result(
    result: &EngineeringResultIdentity,
    coverage_total: &mut usize,
    actual_bytes: &mut usize,
    cloned_context_bytes: &mut usize,
) -> Result<(), ReactionLedgerError> {
    // The result identity owns another copy of its request and producer/source.
    add_request(
        result.request(),
        coverage_total,
        actual_bytes,
        cloned_context_bytes,
    )?;
    add_fingerprint(
        result.result_fingerprint(),
        coverage_total,
        actual_bytes,
        cloned_context_bytes,
    )?;
    if let Some(source) = result.source() {
        add_source(source, coverage_total, actual_bytes, cloned_context_bytes)?;
    }
    Ok(())
}

fn add_input(
    input: &EngineeringInputIdentity,
    coverage_total: &mut usize,
    actual_bytes: &mut usize,
    cloned_context_bytes: &mut usize,
) -> Result<(), ReactionLedgerError> {
    add_scope(input.scope(), actual_bytes, cloned_context_bytes)?;
    add_fingerprint(
        input.fingerprint(),
        coverage_total,
        actual_bytes,
        cloned_context_bytes,
    )
}

fn add_scope(
    scope: &engineering_contracts::source_identity::IdentityScope,
    actual_bytes: &mut usize,
    cloned_context_bytes: &mut usize,
) -> Result<(), ReactionLedgerError> {
    add_context_bytes(actual_bytes, cloned_context_bytes, scope.namespace())?;
    add_context_bytes(actual_bytes, cloned_context_bytes, scope.key())
}

fn add_fingerprint(
    fingerprint: &FingerprintDeclaration,
    coverage_total: &mut usize,
    actual_bytes: &mut usize,
    cloned_context_bytes: &mut usize,
) -> Result<(), ReactionLedgerError> {
    add_context_bytes(actual_bytes, cloned_context_bytes, fingerprint.algorithm())?;
    add_context_bytes(actual_bytes, cloned_context_bytes, fingerprint.scheme())?;
    add_context_bytes(actual_bytes, cloned_context_bytes, fingerprint.domain())?;
    add_context_bytes(
        actual_bytes,
        cloned_context_bytes,
        fingerprint.digest().len(),
    )?;

    // Unknown coverage is allowed at this admission layer; Available profile
    // validation remains responsible for requiring declared sources where needed.
    let Ok(sources) = fingerprint.coverage().declared_sources() else {
        return Ok(());
    };
    if sources.len() > MAX_COVERAGE_ITEMS {
        return Err(resource(
            "context.coverage",
            "per_fingerprint_item_limit_exceeded",
        ));
    }
    let Some(total) = coverage_total.checked_add(sources.len()) else {
        return Err(resource("context.coverage", "item_count_overflow"));
    };
    if total > MAX_COVERAGE_ITEMS {
        return Err(resource("context.coverage", "total_item_limit_exceeded"));
    }
    *coverage_total = total;

    // Include the owned vector entries as well as their string buffers. This
    // bounds rich-record amplification for many tiny coverage strings too.
    let entry_bytes = sources
        .len()
        .checked_mul(std::mem::size_of::<
            engineering_contracts::source_identity::LoadSourceIdentity,
        >())
        .ok_or_else(|| resource("context.coverage", "byte_count_overflow"))?;
    add_context_bytes(actual_bytes, cloned_context_bytes, entry_bytes)?;

    for source in sources {
        add_context_bytes(actual_bytes, cloned_context_bytes, source.namespace())?;
        add_context_bytes(actual_bytes, cloned_context_bytes, source.key())?;
    }
    Ok(())
}

fn add_context_bytes(
    actual_bytes: &mut usize,
    cloned_context_bytes: &mut usize,
    value: impl ByteLength,
) -> Result<(), ReactionLedgerError> {
    let byte_len = value.byte_len();
    add_bytes(actual_bytes, byte_len, "context.text")?;
    add_bytes(cloned_context_bytes, byte_len, "context.text")
}

trait ByteLength {
    fn byte_len(self) -> usize;
}

impl ByteLength for &str {
    fn byte_len(self) -> usize {
        self.len()
    }
}

impl ByteLength for usize {
    fn byte_len(self) -> usize {
        self
    }
}

fn add_bytes(
    total: &mut usize,
    amount: usize,
    field: &'static str,
) -> Result<(), ReactionLedgerError> {
    let Some(next) = total.checked_add(amount) else {
        return Err(resource(field, "byte_count_overflow"));
    };
    if next > MAX_CONTEXT_BYTES {
        return Err(resource(field, "byte_budget_exceeded"));
    }
    *total = next;
    Ok(())
}

fn resource(field: &'static str, reason: &'static str) -> ReactionLedgerError {
    ReactionLedgerError::Resource { field, reason }
}

#[cfg(test)]
mod tests {
    use super::{MAX_CONTEXT_BYTES, add_bytes};

    #[test]
    fn byte_budget_accepts_exact_limit_and_rejects_next_byte() {
        let mut total = MAX_CONTEXT_BYTES - 1;
        assert!(add_bytes(&mut total, 1, "test").is_ok());
        assert_eq!(total, MAX_CONTEXT_BYTES);
        assert!(add_bytes(&mut total, 1, "test").is_err());
        assert_eq!(total, MAX_CONTEXT_BYTES);
    }
}
