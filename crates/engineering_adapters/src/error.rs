use engineering_contracts::validation::ContractError;
use foundation_core::FoundationError;
use std::fmt;

/// Contract/bridge failures remain distinguishable from existing kernel errors.
#[derive(Clone, Debug, PartialEq)]
pub enum AdapterError {
    Contract(ContractError),
    Foundation(FoundationError),
    InvalidInput(&'static str),
}

impl From<ContractError> for AdapterError {
    fn from(error: ContractError) -> Self {
        Self::Contract(error)
    }
}

impl From<FoundationError> for AdapterError {
    fn from(error: FoundationError) -> Self {
        Self::Foundation(error)
    }
}

impl fmt::Display for AdapterError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Contract(error) => write!(formatter, "engineering contract: {error}"),
            Self::Foundation(error) => fmt::Display::fmt(error, formatter),
            Self::InvalidInput(reason) => write!(formatter, "engineering adapter: {reason}"),
        }
    }
}

impl std::error::Error for AdapterError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Contract(error) => Some(error),
            Self::Foundation(error) => Some(error),
            Self::InvalidInput(_) => None,
        }
    }
}
