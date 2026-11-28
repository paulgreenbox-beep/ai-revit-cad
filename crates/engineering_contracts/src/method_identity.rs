//! Validated engineering-method identity, separate from solver/build identity.

use crate::validation::ContractError;

const MAX_METHOD_BYTES: usize = 128;
const MAX_VERSION_BYTES: usize = 128;
const MAX_PHYSICAL_PROBLEM_BYTES: usize = 256;
const MAX_NORMATIVE_EDITION_BYTES: usize = 256;

/// Validated stable method identifier, distinct from its version and solver.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EngineeringMethodId(String);

impl EngineeringMethodId {
    pub fn try_new(value: impl Into<String>) -> Result<Self, ContractError> {
        Ok(Self(checked_text(
            value.into(),
            "method.id",
            MAX_METHOD_BYTES,
        )?))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Validated version of an engineering method, not a solver build version.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EngineeringMethodVersion(String);

impl EngineeringMethodVersion {
    pub fn try_new(value: impl Into<String>) -> Result<Self, ContractError> {
        Ok(Self(checked_text(
            value.into(),
            "method.version",
            MAX_VERSION_BYTES,
        )?))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Stable method label and version with optional physical-problem and
/// normative-edition declarations kept separate.
///
/// This is descriptive identity data; it does not authenticate a method or
/// imply that a normative check was performed. No serde or hash implementation
/// is attached to this type.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MethodIdentity {
    method_id: EngineeringMethodId,
    method_version: EngineeringMethodVersion,
    physical_problem: Option<String>,
    normative_edition: Option<String>,
}

impl MethodIdentity {
    pub fn try_new(
        method: impl Into<String>,
        version: impl Into<String>,
        physical_problem: Option<String>,
        normative_edition: Option<String>,
    ) -> Result<Self, ContractError> {
        Self::try_new_typed(
            EngineeringMethodId::try_new(method)?,
            EngineeringMethodVersion::try_new(version)?,
            physical_problem,
            normative_edition,
        )
    }

    pub fn try_new_typed(
        method_id: EngineeringMethodId,
        method_version: EngineeringMethodVersion,
        physical_problem: Option<String>,
        normative_edition: Option<String>,
    ) -> Result<Self, ContractError> {
        let physical_problem = physical_problem
            .map(|value| checked_text(value, "method.physical_problem", MAX_PHYSICAL_PROBLEM_BYTES))
            .transpose()?;
        let normative_edition = normative_edition
            .map(|value| {
                checked_text(
                    value,
                    "method.normative_edition",
                    MAX_NORMATIVE_EDITION_BYTES,
                )
            })
            .transpose()?;

        Ok(Self {
            method_id,
            method_version,
            physical_problem,
            normative_edition,
        })
    }

    pub fn method(&self) -> &str {
        self.method_id.as_str()
    }

    pub fn version(&self) -> &str {
        self.method_version.as_str()
    }

    pub const fn method_id(&self) -> &EngineeringMethodId {
        &self.method_id
    }

    pub const fn method_version(&self) -> &EngineeringMethodVersion {
        &self.method_version
    }

    pub fn physical_problem(&self) -> Option<&str> {
        self.physical_problem.as_deref()
    }

    pub fn normative_edition(&self) -> Option<&str> {
        self.normative_edition.as_deref()
    }
}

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
