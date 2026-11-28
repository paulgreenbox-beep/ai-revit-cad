//! In-memory engineering contracts with explicit units and provenance.
//!
//! This crate does not validate external evidence, perform engineering design,
//! implement legacy adapters, or serialize existing project documents.
//!
//! Force and moment units are distinct at the type boundary:
//! ```compile_fail
//! use engineering_contracts::actions::Force3;
//! use engineering_contracts::units::MomentKnm;
//! let m = MomentKnm::try_new(1.0).unwrap();
//! let _ = Force3::try_new([m, m, m]);
//! ```
#![forbid(unsafe_code)]

pub mod actions;
pub mod calculation_status;
pub mod coordinates;
pub mod loads;
pub mod method_identity;
pub mod reactions;
pub mod source_identity;
pub mod units;
pub mod validation;

#[cfg(test)]
mod tests;
