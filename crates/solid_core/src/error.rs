use core::fmt;

/// Errors returned by solid recipe validation and backend operations.
///
/// These variants describe the API boundary only; their presence does not imply
/// that a solid kernel is available or that a boundary representation exists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SolidError {
    InvalidInput { field: String, reason: String },
    ComplexityLimit { kind: String, limit: usize },
    UnsupportedFeature { feature: String },
    KernelUnavailable,
    KernelFailure { operation: String, message: String },
    InvalidBrep { reason: String },
}

pub type SolidResult<T> = Result<T, SolidError>;

impl fmt::Display for SolidError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidInput { field, reason } => {
                write!(f, "invalid input for {field}: {reason}")
            }
            Self::ComplexityLimit { kind, limit } => {
                write!(f, "{kind} exceeds the limit of {limit}")
            }
            Self::UnsupportedFeature { feature } => {
                write!(f, "unsupported solid feature: {feature}")
            }
            Self::KernelUnavailable => f.write_str("solid kernel is unavailable"),
            Self::KernelFailure { operation, message } => {
                write!(f, "solid kernel operation {operation} failed: {message}")
            }
            Self::InvalidBrep { reason } => write!(f, "invalid boundary representation: {reason}"),
        }
    }
}

impl std::error::Error for SolidError {}
