//! Typed, non-serialized identities for engineering inputs and their provenance.
//!
//! Fingerprints in this module are declarations supplied by a caller. This
//! module neither computes nor authenticates them.

use crate::method_identity::MethodIdentity;
use crate::validation::ContractError;
use std::num::NonZeroU64;

const MAX_NAMESPACE_BYTES: usize = 128;
const MAX_KEY_BYTES: usize = 4096;
const MAX_SCOPE_KEY_BYTES: usize = 2048;
const MAX_ALGORITHM_BYTES: usize = 64;
const MAX_SCHEME_BYTES: usize = 128;
const MAX_DOMAIN_BYTES: usize = 256;
const MAX_DIGEST_BYTES: usize = 1024;
const MAX_SOLVER_VERSION_BYTES: usize = 128;

/// Opaque document identity encoded as 16 bytes, without a UUID dependency.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DocumentIdentity([u8; 16]);

impl DocumentIdentity {
    /// Creates an identity from the checked, fixed-size UUID representation.
    pub fn try_new(bytes: [u8; 16]) -> Result<Self, ContractError> {
        if bytes == [0; 16] {
            return Err(ContractError::OutOfRange("document_identity"));
        }
        Ok(Self(bytes))
    }

    pub const fn as_bytes(&self) -> &[u8; 16] {
        &self.0
    }
}

/// A document revision counter. Zero is a valid revision value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DocumentRevision(u64);

impl DocumentRevision {
    pub fn try_new(value: u64) -> Result<Self, ContractError> {
        Ok(Self(value))
    }

    pub const fn get(self) -> u64 {
        self.0
    }
}

/// A positive operation identifier, kept distinct from document revision.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PositiveOperationId(NonZeroU64);

impl PositiveOperationId {
    pub fn try_new(value: u64) -> Result<Self, ContractError> {
        NonZeroU64::new(value)
            .map(Self)
            .ok_or(ContractError::OutOfRange("source_operation_id"))
    }

    pub const fn get(self) -> u64 {
        self.0.get()
    }
}

/// Document lineage plus an optional operation binding.
///
/// The operation binding is not the document revision. A legacy snapshot that
/// records only an operation ID cannot be adapted by copying it into revision.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DocumentSourceIdentity {
    document: DocumentIdentity,
    revision: Option<DocumentRevision>,
    source_operation: Option<PositiveOperationId>,
}

impl DocumentSourceIdentity {
    pub fn try_new(
        document: DocumentIdentity,
        revision: DocumentRevision,
        source_operation_id: Option<u64>,
    ) -> Result<Self, ContractError> {
        let source_operation = source_operation_id
            .map(PositiveOperationId::try_new)
            .transpose()?;
        Ok(Self {
            document,
            revision: Some(revision),
            source_operation,
        })
    }

    pub const fn document(&self) -> DocumentIdentity {
        self.document
    }

    /// Retain an unknown document revision instead of inventing it from an operation ID.
    pub fn try_with_unknown_revision(
        document: DocumentIdentity,
        source_operation_id: Option<u64>,
    ) -> Result<Self, ContractError> {
        let source_operation = source_operation_id
            .map(PositiveOperationId::try_new)
            .transpose()?;
        Ok(Self {
            document,
            revision: None,
            source_operation,
        })
    }

    pub const fn revision(&self) -> Option<DocumentRevision> {
        self.revision
    }

    pub const fn source_operation(&self) -> Option<PositiveOperationId> {
        self.source_operation
    }
}

/// Namespaced identity of a declared load source.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LoadSourceIdentity {
    namespace: String,
    key: String,
}

impl LoadSourceIdentity {
    pub fn try_new(
        namespace: impl Into<String>,
        key: impl Into<String>,
    ) -> Result<Self, ContractError> {
        Ok(Self {
            namespace: checked_text(
                namespace.into(),
                "load_source.namespace",
                MAX_NAMESPACE_BYTES,
            )?,
            key: checked_text(key.into(), "load_source.key", MAX_KEY_BYTES)?,
        })
    }

    pub fn namespace(&self) -> &str {
        &self.namespace
    }

    pub fn key(&self) -> &str {
        &self.key
    }
}

/// Explicit scope attached to an input, request, result, or producer record.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct IdentityScope {
    namespace: String,
    key: String,
}

impl IdentityScope {
    pub fn try_new(
        namespace: impl Into<String>,
        key: impl Into<String>,
    ) -> Result<Self, ContractError> {
        Ok(Self {
            namespace: checked_text(
                namespace.into(),
                "identity_scope.namespace",
                MAX_NAMESPACE_BYTES,
            )?,
            key: checked_text(key.into(), "identity_scope.key", MAX_SCOPE_KEY_BYTES)?,
        })
    }

    pub fn namespace(&self) -> &str {
        &self.namespace
    }

    pub fn key(&self) -> &str {
        &self.key
    }
}

/// Kind label for a caller-declared fingerprint.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FingerprintKind {
    Input,
    Source,
    Request,
    Result,
    Content,
    Executable,
}

/// Declared coverage for a fingerprint. `Unknown` is data, not proof of
/// complete coverage; callers that require a concrete declaration can use
/// [`Self::declared_sources`].
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FingerprintCoverage {
    sources: Option<Vec<LoadSourceIdentity>>,
}

impl FingerprintCoverage {
    pub const fn unknown() -> Self {
        Self { sources: None }
    }

    pub fn try_declared_sources(sources: Vec<LoadSourceIdentity>) -> Result<Self, ContractError> {
        if sources.is_empty() {
            return Err(ContractError::UnknownCoverage);
        }
        for (index, source) in sources.iter().enumerate() {
            if sources[..index].contains(source) {
                return Err(ContractError::Duplicate("fingerprint_coverage"));
            }
        }
        Ok(Self {
            sources: Some(sources),
        })
    }

    pub fn declared_sources(&self) -> Result<&[LoadSourceIdentity], ContractError> {
        self.sources
            .as_deref()
            .ok_or(ContractError::UnknownCoverage)
    }

    pub const fn is_known(&self) -> bool {
        self.sources.is_some()
    }
}

/// Caller-declared fingerprint metadata. It records kind, algorithm, scheme,
/// domain, version, declared digest length, digest bytes, and coverage; it does
/// not compute or authenticate any of them.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FingerprintDeclaration {
    kind: FingerprintKind,
    algorithm: String,
    scheme: String,
    domain: String,
    version: u32,
    declared_digest_len: usize,
    digest: Vec<u8>,
    coverage: FingerprintCoverage,
}

impl FingerprintDeclaration {
    pub fn try_new(
        kind: FingerprintKind,
        algorithm: impl Into<String>,
        scheme: impl Into<String>,
        domain: impl Into<String>,
        version: u32,
        declared_digest_len: usize,
        digest: Vec<u8>,
        coverage: FingerprintCoverage,
    ) -> Result<Self, ContractError> {
        if version == 0 {
            return Err(ContractError::OutOfRange("fingerprint.version"));
        }
        let algorithm = checked_text(
            algorithm.into(),
            "fingerprint.algorithm",
            MAX_ALGORITHM_BYTES,
        )?;
        if declared_digest_len == 0
            || declared_digest_len > MAX_DIGEST_BYTES
            || digest.len() != declared_digest_len
        {
            return Err(ContractError::OutOfRange("fingerprint.digest"));
        }
        if algorithm == "sha256" && declared_digest_len != 32 {
            return Err(ContractError::OutOfRange("fingerprint.sha256_digest"));
        }
        Ok(Self {
            kind,
            algorithm,
            scheme: checked_text(scheme.into(), "fingerprint.scheme", MAX_SCHEME_BYTES)?,
            domain: checked_text(domain.into(), "fingerprint.domain", MAX_DOMAIN_BYTES)?,
            version,
            declared_digest_len,
            digest,
            coverage,
        })
    }

    pub const fn kind(&self) -> FingerprintKind {
        self.kind
    }

    pub fn algorithm(&self) -> &str {
        &self.algorithm
    }

    pub fn scheme(&self) -> &str {
        &self.scheme
    }

    pub fn domain(&self) -> &str {
        &self.domain
    }

    pub const fn version(&self) -> u32 {
        self.version
    }

    pub const fn declared_digest_len(&self) -> usize {
        self.declared_digest_len
    }

    pub fn digest(&self) -> &[u8] {
        &self.digest
    }

    pub const fn coverage(&self) -> &FingerprintCoverage {
        &self.coverage
    }
}

/// A solver version string, separate from engineering method identity.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SolverVersion(String);

impl SolverVersion {
    pub fn try_new(value: impl Into<String>) -> Result<Self, ContractError> {
        Ok(Self(checked_text(
            value.into(),
            "solver_version",
            MAX_SOLVER_VERSION_BYTES,
        )?))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Typed input identity. The scope and document source binding are retained
/// separately from its declared input fingerprint.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EngineeringInputIdentity {
    document_source: DocumentSourceIdentity,
    scope: IdentityScope,
    fingerprint: FingerprintDeclaration,
}

impl EngineeringInputIdentity {
    pub fn try_new(
        document_source: DocumentSourceIdentity,
        scope: IdentityScope,
        fingerprint: FingerprintDeclaration,
    ) -> Result<Self, ContractError> {
        if fingerprint.kind() != FingerprintKind::Input {
            return Err(ContractError::InvalidOwnership("input_fingerprint.kind"));
        }
        Ok(Self {
            document_source,
            scope,
            fingerprint,
        })
    }

    pub const fn document_source(&self) -> DocumentSourceIdentity {
        self.document_source
    }

    pub const fn scope(&self) -> &IdentityScope {
        &self.scope
    }

    pub const fn fingerprint(&self) -> &FingerprintDeclaration {
        &self.fingerprint
    }
}

/// Producer/source declaration. Optional executable and solver-version
/// evidence remains separate from source-tree fingerprint data.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EngineeringSourceIdentity {
    scope: IdentityScope,
    source_fingerprint: Option<FingerprintDeclaration>,
    solver_version: Option<SolverVersion>,
    executable_fingerprint: Option<FingerprintDeclaration>,
}

impl EngineeringSourceIdentity {
    pub fn try_new(
        scope: IdentityScope,
        source_fingerprint: Option<FingerprintDeclaration>,
        solver_version: Option<SolverVersion>,
        executable_fingerprint: Option<FingerprintDeclaration>,
    ) -> Result<Self, ContractError> {
        if source_fingerprint
            .as_ref()
            .is_some_and(|value| value.kind() != FingerprintKind::Source)
        {
            return Err(ContractError::InvalidOwnership("source_fingerprint.kind"));
        }
        if executable_fingerprint
            .as_ref()
            .is_some_and(|value| value.kind() != FingerprintKind::Executable)
        {
            return Err(ContractError::InvalidOwnership(
                "executable_fingerprint.kind",
            ));
        }
        if source_fingerprint.is_none()
            && solver_version.is_none()
            && executable_fingerprint.is_none()
        {
            return Err(ContractError::EmptyText("source_identity.evidence"));
        }
        Ok(Self {
            scope,
            source_fingerprint,
            solver_version,
            executable_fingerprint,
        })
    }

    pub const fn scope(&self) -> &IdentityScope {
        &self.scope
    }

    pub const fn source_fingerprint(&self) -> Option<&FingerprintDeclaration> {
        self.source_fingerprint.as_ref()
    }

    pub const fn solver_version(&self) -> Option<&SolverVersion> {
        self.solver_version.as_ref()
    }

    pub const fn executable_fingerprint(&self) -> Option<&FingerprintDeclaration> {
        self.executable_fingerprint.as_ref()
    }
}

/// Typed analysis-request identity. Method identity is separate from the
/// producer's optional [`SolverVersion`]; input and request scopes are kept.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EngineeringRequestIdentity {
    input: EngineeringInputIdentity,
    scope: IdentityScope,
    method: MethodIdentity,
    request_fingerprint: Option<FingerprintDeclaration>,
}

impl EngineeringRequestIdentity {
    pub fn try_new(
        input: EngineeringInputIdentity,
        scope: IdentityScope,
        method: MethodIdentity,
        request_fingerprint: Option<FingerprintDeclaration>,
    ) -> Result<Self, ContractError> {
        if request_fingerprint
            .as_ref()
            .is_some_and(|value| value.kind() != FingerprintKind::Request)
        {
            return Err(ContractError::InvalidOwnership("request_fingerprint.kind"));
        }
        Ok(Self {
            input,
            scope,
            method,
            request_fingerprint,
        })
    }

    pub const fn input(&self) -> &EngineeringInputIdentity {
        &self.input
    }

    pub const fn scope(&self) -> &IdentityScope {
        &self.scope
    }

    pub const fn method(&self) -> &MethodIdentity {
        &self.method
    }

    pub const fn request_fingerprint(&self) -> Option<&FingerprintDeclaration> {
        self.request_fingerprint.as_ref()
    }
}

/// Typed result identity. A result declaration binds to its request and keeps
/// producer evidence optional without inferring it from a digest.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EngineeringResultIdentity {
    request: EngineeringRequestIdentity,
    result_fingerprint: FingerprintDeclaration,
    source: Option<EngineeringSourceIdentity>,
}

impl EngineeringResultIdentity {
    pub fn try_new(
        request: EngineeringRequestIdentity,
        result_fingerprint: FingerprintDeclaration,
        source: Option<EngineeringSourceIdentity>,
    ) -> Result<Self, ContractError> {
        if result_fingerprint.kind() != FingerprintKind::Result {
            return Err(ContractError::InvalidOwnership("result_fingerprint.kind"));
        }
        Ok(Self {
            request,
            result_fingerprint,
            source,
        })
    }

    pub const fn request(&self) -> &EngineeringRequestIdentity {
        &self.request
    }

    pub const fn result_fingerprint(&self) -> &FingerprintDeclaration {
        &self.result_fingerprint
    }

    pub const fn source(&self) -> Option<&EngineeringSourceIdentity> {
        self.source.as_ref()
    }
}

/// Contract-facing name for the distinct typed request identity.
pub type AnalysisRequestIdentity = EngineeringRequestIdentity;

/// Contract-facing name for the distinct typed result identity.
pub type CalculationResultIdentity = EngineeringResultIdentity;

fn checked_text(
    value: String,
    field: &'static str,
    max_bytes: usize,
) -> Result<String, ContractError> {
    if value.is_empty() || value.trim() != value || value.chars().any(char::is_control) {
        return Err(ContractError::EmptyText(field));
    }
    if value.len() > max_bytes {
        return Err(ContractError::OutOfRange(field));
    }
    Ok(value)
}
