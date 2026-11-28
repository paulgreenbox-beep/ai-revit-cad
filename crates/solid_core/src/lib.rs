//! Parametric recipes and an optional exact OCCT BRep backend.
//!
//! All authored lengths use metres in a right-handed, Z-up world. Recipes are
//! persistent data; native shapes and display tessellations are derived. The
//! `occt` feature uses real analytic BRep construction and Boolean subtraction.
//! Without it, the backend refuses construction instead of returning a mesh or
//! substituting an analytical volume for an unconstructed solid.

#![deny(unsafe_op_in_unsafe_fn)]

mod error;
#[cfg(feature = "occt")]
mod occt;
mod recipe;
mod validation;

pub use error::SolidError;
pub use recipe::{PlanarProfile, SolidRecipe};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SolidRepresentation {
    ExactBrep,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SolidCapabilities {
    pub backend: String,
    pub backend_version: Option<String>,
    pub exact_brep: bool,
    pub primitive_creation: bool,
    pub extrude: bool,
    pub revolve: bool,
    pub boolean_difference: bool,
    pub boolean_union: bool,
    pub boolean_intersection: bool,
    pub plane_split: bool,
    pub section: bool,
    pub step_export: bool,
    pub analytic_primitives: bool,
    pub polygon_extrusion: bool,
    pub profile_holes: bool,
    pub volume_from_brep: bool,
    pub brep_validation: bool,
    pub tessellation: bool,
    pub exact_section: bool,
    pub fillet: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SolidOperation {
    PrimitiveCreation,
    Extrude,
    Revolve,
    BooleanDifference,
    BooleanUnion,
    BooleanIntersection,
    PlaneSplit,
    Section,
    StepExport,
}

impl SolidCapabilities {
    pub fn supports(&self, operation: SolidOperation) -> bool {
        match operation {
            SolidOperation::PrimitiveCreation => self.primitive_creation,
            SolidOperation::Extrude => self.extrude,
            SolidOperation::Revolve => self.revolve,
            SolidOperation::BooleanDifference => self.boolean_difference,
            SolidOperation::BooleanUnion => self.boolean_union,
            SolidOperation::BooleanIntersection => self.boolean_intersection,
            SolidOperation::PlaneSplit => self.plane_split,
            SolidOperation::Section => self.section,
            SolidOperation::StepExport => self.step_export,
        }
    }

    pub fn require(&self, operation: SolidOperation) -> Result<(), SolidError> {
        if self.supports(operation) {
            Ok(())
        } else {
            Err(SolidError::UnsupportedFeature {
                feature: match operation {
                    SolidOperation::PrimitiveCreation => "primitive_creation",
                    SolidOperation::Extrude => "extrude",
                    SolidOperation::Revolve => "revolve",
                    SolidOperation::BooleanDifference => "boolean_difference",
                    SolidOperation::BooleanUnion => "boolean_union",
                    SolidOperation::BooleanIntersection => "boolean_intersection",
                    SolidOperation::PlaneSplit => "plane_split",
                    SolidOperation::Section => "section",
                    SolidOperation::StepExport => "step_export",
                }
                .into(),
            })
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Bounds3 {
    pub min: [f64; 3],
    pub max: [f64; 3],
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SolidObservation {
    pub representation: SolidRepresentation,
    pub valid: bool,
    pub is_empty: bool,
    pub solid_count: u32,
    pub volume_m3: f64,
    pub surface_area_m2: f64,
    pub bounds_m: Option<Bounds3>,
}

/// Approximate rendering data. It is never the authority for a Boolean or volume.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TriangleMesh {
    pub vertices_m: Vec<[f64; 3]>,
    pub triangles: Vec<[u32; 3]>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TessellationOptions {
    pub linear_deflection_m: f64,
    pub angular_deflection_rad: f64,
    /// Bounds output buffers; this is not a hard bound on OCCT's internal work.
    pub max_triangles: usize,
}

impl Default for TessellationOptions {
    fn default() -> Self {
        Self {
            linear_deflection_m: 0.001,
            angular_deflection_rad: 0.25,
            max_triangles: 250_000,
        }
    }
}

impl TessellationOptions {
    pub fn validate(&self) -> Result<(), SolidError> {
        if !self.linear_deflection_m.is_finite() || self.linear_deflection_m < 1.0e-7 {
            return Err(SolidError::InvalidInput {
                field: "linear_deflection_m".into(),
                reason: "must be finite and at least 1e-7 metres".into(),
            });
        }
        if !self.angular_deflection_rad.is_finite()
            || self.angular_deflection_rad <= 0.0
            || self.angular_deflection_rad >= std::f64::consts::PI
        {
            return Err(SolidError::InvalidInput {
                field: "angular_deflection_rad".into(),
                reason: "must be finite and strictly between zero and pi".into(),
            });
        }
        if self.max_triangles == 0 || self.max_triangles > 1_000_000 {
            return Err(SolidError::InvalidInput {
                field: "max_triangles".into(),
                reason: "must be between 1 and 1000000".into(),
            });
        }
        Ok(())
    }
}

/// Owned native BRep. No pointer, kernel identity or tessellation is persisted.
pub struct ExactSolid {
    #[cfg(feature = "occt")]
    pub(crate) inner: cxx::UniquePtr<occt::ffi::Shape>,
}

impl std::fmt::Debug for ExactSolid {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ExactSolid").finish_non_exhaustive()
    }
}

pub trait SolidGeometryBackend {
    type Solid;
    fn capabilities(&self) -> SolidCapabilities;
    fn require_operation(&self, operation: SolidOperation) -> Result<(), SolidError> {
        self.capabilities().require(operation)
    }
    fn rebuild(&self, recipe: &SolidRecipe) -> Result<Self::Solid, SolidError>;
    fn observe(&self, solid: &Self::Solid) -> Result<SolidObservation, SolidError>;
    fn tessellate(
        &self,
        solid: &Self::Solid,
        options: TessellationOptions,
    ) -> Result<TriangleMesh, SolidError>;
}

#[derive(Clone, Copy, Debug, Default)]
pub struct OcctBackend;

impl SolidGeometryBackend for OcctBackend {
    type Solid = ExactSolid;

    fn capabilities(&self) -> SolidCapabilities {
        let available = cfg!(feature = "occt");
        SolidCapabilities {
            backend: "occt".into(),
            #[cfg(feature = "occt")]
            backend_version: Some(occt::ffi::kernel_version()),
            #[cfg(not(feature = "occt"))]
            backend_version: None,
            exact_brep: available,
            primitive_creation: available,
            extrude: available,
            revolve: false,
            boolean_difference: available,
            boolean_union: false,
            boolean_intersection: false,
            plane_split: false,
            section: false,
            step_export: false,
            analytic_primitives: available,
            polygon_extrusion: available,
            profile_holes: available,
            volume_from_brep: available,
            brep_validation: available,
            tessellation: available,
            exact_section: false,
            fillet: false,
        }
    }

    fn rebuild(&self, recipe: &SolidRecipe) -> Result<ExactSolid, SolidError> {
        recipe.validate()?;
        #[cfg(feature = "occt")]
        {
            occt::rebuild(recipe)
        }
        #[cfg(not(feature = "occt"))]
        {
            Err(SolidError::KernelUnavailable)
        }
    }

    fn observe(&self, solid: &ExactSolid) -> Result<SolidObservation, SolidError> {
        #[cfg(feature = "occt")]
        {
            occt::observe(solid)
        }
        #[cfg(not(feature = "occt"))]
        {
            let _ = solid;
            Err(SolidError::KernelUnavailable)
        }
    }

    fn tessellate(
        &self,
        solid: &ExactSolid,
        options: TessellationOptions,
    ) -> Result<TriangleMesh, SolidError> {
        options.validate()?;
        #[cfg(feature = "occt")]
        {
            occt::tessellate(solid, options)
        }
        #[cfg(not(feature = "occt"))]
        {
            let _ = solid;
            Err(SolidError::KernelUnavailable)
        }
    }
}

pub fn rebuild(recipe: &SolidRecipe) -> Result<ExactSolid, SolidError> {
    OcctBackend.rebuild(recipe)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(feature = "occt"))]
    #[test]
    fn absent_native_feature_never_claims_or_fakes_an_exact_solid() {
        let backend = OcctBackend;
        let capabilities = backend.capabilities();
        assert!(!capabilities.exact_brep);
        assert!(!capabilities.boolean_difference);
        assert!(!capabilities.volume_from_brep);
        let recipe = SolidRecipe::Box {
            origin_m: [0.0; 3],
            size_m: [2.0, 3.0, 4.0],
        };
        assert!(matches!(
            backend.rebuild(&recipe),
            Err(SolidError::KernelUnavailable)
        ));
    }

    #[test]
    fn tessellation_requests_reject_unsafe_or_unbounded_output_parameters() {
        assert!(TessellationOptions::default().validate().is_ok());
        for value in [f64::NAN, f64::INFINITY, -1.0, 0.0, 1.0e-9] {
            assert!(
                TessellationOptions {
                    linear_deflection_m: value,
                    ..TessellationOptions::default()
                }
                .validate()
                .is_err()
            );
        }
        assert!(
            TessellationOptions {
                max_triangles: 1_000_001,
                ..TessellationOptions::default()
            }
            .validate()
            .is_err()
        );
    }

    #[test]
    fn unimplemented_operations_have_explicit_flags_and_typed_refusals() {
        let backend = OcctBackend;
        let caps = backend.capabilities();
        for operation in [
            SolidOperation::Revolve,
            SolidOperation::BooleanUnion,
            SolidOperation::BooleanIntersection,
            SolidOperation::PlaneSplit,
            SolidOperation::Section,
            SolidOperation::StepExport,
        ] {
            assert!(!caps.supports(operation));
            assert!(matches!(
                backend.require_operation(operation),
                Err(SolidError::UnsupportedFeature { .. })
            ));
        }
    }
}
