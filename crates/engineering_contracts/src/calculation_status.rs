//! Independent calculation-status axes. No axis implies another axis passes.

use crate::source_identity::IdentityScope;
use crate::validation::ContractError;

const MAX_NOT_APPLICABLE_REASON_BYTES: usize = 1024;
const MAX_EVIDENCE_REFERENCE_BYTES: usize = 4096;

/// Required explanation for an axis that does not apply to the declared case.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NotApplicableReason(String);

impl NotApplicableReason {
    pub fn try_new(value: impl Into<String>) -> Result<Self, ContractError> {
        let value = value.into();
        if value.is_empty() || value.trim() != value || value.chars().any(char::is_control) {
            return Err(ContractError::EmptyText("status.not_applicable_reason"));
        }
        if value.len() > MAX_NOT_APPLICABLE_REASON_BYTES {
            return Err(ContractError::OutOfRange("status.not_applicable_reason"));
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Caller-declared scope and evidence reference for an assessed status.
///
/// This records where a claim applies and which evidence was named. It does
/// not validate the referenced evidence or authenticate the claimant.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct StatusEvidence {
    scope: IdentityScope,
    evidence_reference: String,
}

impl StatusEvidence {
    pub fn try_new(
        scope: IdentityScope,
        evidence_reference: impl Into<String>,
    ) -> Result<Self, ContractError> {
        let evidence_reference = evidence_reference.into();
        if evidence_reference.is_empty()
            || evidence_reference.trim() != evidence_reference
            || evidence_reference.chars().any(char::is_control)
        {
            return Err(ContractError::EmptyText("status.evidence_reference"));
        }
        if evidence_reference.len() > MAX_EVIDENCE_REFERENCE_BYTES {
            return Err(ContractError::OutOfRange("status.evidence_reference"));
        }
        Ok(Self {
            scope,
            evidence_reference,
        })
    }

    pub const fn scope(&self) -> &IdentityScope {
        &self.scope
    }

    pub fn evidence_reference(&self) -> &str {
        &self.evidence_reference
    }
}

macro_rules! status_axis {
    ($name:ident { $($state:ident),+ $(,)? }) => {
        #[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub enum $name {
            /// Evidence cannot currently determine the status.
            Unknown,
            /// The axis has not been assessed.
            NotAssessed,
            /// The axis does not apply; a reason is mandatory.
            NotApplicable { reason: NotApplicableReason },
            /// A named assessment; the evidence reference is a declaration,
            /// not proof checked by this contract crate.
            $($state { evidence: StatusEvidence },)+
        }
    };
}

status_axis!(InputValidationStatus {
    Valid,
    Invalid,
    Incomplete,
});

status_axis!(NumericalExecutionStatus {
    NotStarted,
    ResultRecorded,
    Completed,
    Failed,
    Cancelled,
    Interrupted,
});

status_axis!(NumericalConvergenceStatus {
    Converged,
    NotConverged,
    ResidualsVerified,
    ResidualsNotVerified,
});

status_axis!(PhysicalAdmissibilityStatus {
    Admissible,
    NotAdmissible,
    Indeterminate,
    Conditional,
});

status_axis!(MethodApplicabilityStatus {
    Applicable,
    OutOfScope,
    Unsupported,
    NotImplemented,
    Conditional,
});

status_axis!(NormativeVerificationStatus {
    Verified,
    NotVerified,
    NonCompliant,
    Partial,
});

status_axis!(EngineeringReviewStatus {
    NotReviewed,
    NeedsReview,
    Accepted,
    Rejected,
    Conditional,
    NotImplemented,
});

status_axis!(SourceCurrentnessStatus {
    Current,
    Stale,
    Unverifiable,
});

/// A separately recorded numerical fact, not an overall engineering status.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NumericalDiagnosticKind {
    Convergence,
    Residual,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NumericalDiagnosticOutcome {
    Satisfied,
    NotSatisfied,
    Indeterminate,
}

/// Scoped, caller-declared diagnostic. No assertion of external verification.
#[derive(Clone, Debug, PartialEq)]
pub struct NumericalDiagnosticRecord {
    kind: NumericalDiagnosticKind,
    outcome: NumericalDiagnosticOutcome,
    evidence: StatusEvidence,
    reported_value: Option<f64>,
}

impl NumericalDiagnosticRecord {
    pub fn try_new(
        kind: NumericalDiagnosticKind,
        outcome: NumericalDiagnosticOutcome,
        evidence: StatusEvidence,
        reported_value: Option<f64>,
    ) -> Result<Self, ContractError> {
        if reported_value.is_some_and(|v| !v.is_finite()) {
            return Err(ContractError::NonFinite("numerical diagnostic value"));
        }
        Ok(Self {
            kind,
            outcome,
            evidence,
            reported_value,
        })
    }

    pub const fn kind(&self) -> NumericalDiagnosticKind {
        self.kind
    }
    pub const fn outcome(&self) -> NumericalDiagnosticOutcome {
        self.outcome
    }
    pub const fn evidence(&self) -> &StatusEvidence {
        &self.evidence
    }
    pub const fn reported_value(&self) -> Option<f64> {
        self.reported_value
    }
}

/// Preserve independently scoped convergence and residual observations beside
/// a summary. This does not claim lossless mapping of any legacy DTO.
#[derive(Clone, Debug, PartialEq)]
pub struct NumericalDiagnosticEnvelope {
    summary: NumericalConvergenceStatus,
    records: Vec<NumericalDiagnosticRecord>,
}

impl NumericalDiagnosticEnvelope {
    pub fn try_new(
        summary: NumericalConvergenceStatus,
        records: Vec<NumericalDiagnosticRecord>,
    ) -> Result<Self, ContractError> {
        if records.is_empty() {
            return Err(ContractError::UnknownCoverage);
        }
        Ok(Self { summary, records })
    }

    pub const fn summary(&self) -> &NumericalConvergenceStatus {
        &self.summary
    }
    pub fn records(&self) -> &[NumericalDiagnosticRecord] {
        &self.records
    }
}

/// Eight required, independent status axes.
///
/// Construction requires every axis explicitly. This aggregate intentionally
/// has no default and performs no roll-up to a universal pass/fail value.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CalculationStatus {
    input_validation: InputValidationStatus,
    numerical_execution: NumericalExecutionStatus,
    numerical_convergence: NumericalConvergenceStatus,
    physical_admissibility: PhysicalAdmissibilityStatus,
    method_applicability: MethodApplicabilityStatus,
    normative_verification: NormativeVerificationStatus,
    engineering_review: EngineeringReviewStatus,
    source_currentness: SourceCurrentnessStatus,
}

impl CalculationStatus {
    #[allow(clippy::too_many_arguments)]
    pub fn try_new(
        input_validation: InputValidationStatus,
        numerical_execution: NumericalExecutionStatus,
        numerical_convergence: NumericalConvergenceStatus,
        physical_admissibility: PhysicalAdmissibilityStatus,
        method_applicability: MethodApplicabilityStatus,
        normative_verification: NormativeVerificationStatus,
        engineering_review: EngineeringReviewStatus,
        source_currentness: SourceCurrentnessStatus,
    ) -> Result<Self, ContractError> {
        Ok(Self {
            input_validation,
            numerical_execution,
            numerical_convergence,
            physical_admissibility,
            method_applicability,
            normative_verification,
            engineering_review,
            source_currentness,
        })
    }

    pub const fn input_validation(&self) -> &InputValidationStatus {
        &self.input_validation
    }

    pub const fn numerical_execution(&self) -> &NumericalExecutionStatus {
        &self.numerical_execution
    }

    pub const fn numerical_convergence(&self) -> &NumericalConvergenceStatus {
        &self.numerical_convergence
    }

    pub const fn physical_admissibility(&self) -> &PhysicalAdmissibilityStatus {
        &self.physical_admissibility
    }

    pub const fn method_applicability(&self) -> &MethodApplicabilityStatus {
        &self.method_applicability
    }

    pub const fn normative_verification(&self) -> &NormativeVerificationStatus {
        &self.normative_verification
    }

    pub const fn engineering_review(&self) -> &EngineeringReviewStatus {
        &self.engineering_review
    }

    pub const fn source_currentness(&self) -> &SourceCurrentnessStatus {
        &self.source_currentness
    }
}
