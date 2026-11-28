//! Immutable representation bridges; numerical methods remain in their kernels.
//!
//! A successful conversion does not authenticate a document, establish source
//! currentness, prove load completeness or attest execution of a solver.
#![forbid(unsafe_code)]

mod error;
pub mod configured_input;
pub mod foundation_transfer;
pub mod reaction_ledger;

pub use error::AdapterError;
