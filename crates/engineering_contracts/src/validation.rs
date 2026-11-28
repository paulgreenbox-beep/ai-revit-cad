//! Validation errors used by the new in-memory contracts.

use std::fmt;

/// A failed contract precondition or an unrepresentable intermediate value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ContractError {
    NonFinite(&'static str),
    OutOfRange(&'static str),
    EmptyText(&'static str),
    FrameMismatch,
    InvalidFrame,
    Overflow(&'static str),
    Duplicate(&'static str),
    UnknownCoverage,
    UnknownPayload,
    InvalidOwnership(&'static str),
    Unsupported(&'static str),
}

impl fmt::Display for ContractError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NonFinite(context) => write!(formatter, "non-finite {context}"),
            Self::OutOfRange(context) => write!(formatter, "out-of-range {context}"),
            Self::EmptyText(context) => write!(formatter, "empty or invalid {context}"),
            Self::FrameMismatch => formatter.write_str("coordinate frames do not match"),
            Self::InvalidFrame => formatter.write_str("invalid coordinate frame"),
            Self::Overflow(context) => write!(formatter, "non-finite arithmetic result: {context}"),
            Self::Duplicate(context) => write!(formatter, "duplicate {context}"),
            Self::UnknownCoverage => formatter.write_str("physical coverage is unknown"),
            Self::UnknownPayload => formatter.write_str("selected load payload is unknown"),
            Self::InvalidOwnership(context) => write!(formatter, "invalid ownership: {context}"),
            Self::Unsupported(context) => write!(formatter, "unsupported {context}"),
        }
    }
}

impl std::error::Error for ContractError {}

/// Reject non-finite numbers at a typed boundary.
pub(crate) fn finite(value: f64, label: &'static str) -> Result<f64, ContractError> {
    if value.is_finite() {
        Ok(value)
    } else {
        Err(ContractError::NonFinite(label))
    }
}

/// Preserve exact text; never silently trim or normalize source identities.
pub(crate) fn checked_text(value: String, label: &'static str) -> Result<String, ContractError> {
    if value.is_empty() || value.trim() != value || value.chars().any(char::is_control) {
        return Err(ContractError::EmptyText(label));
    }
    if value.len() > 1024 {
        return Err(ContractError::OutOfRange(label));
    }
    Ok(value)
}
