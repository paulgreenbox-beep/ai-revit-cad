use serde::{Deserialize, Serialize};

use crate::error::SolidResult;

/// A declarative recipe for one exact-solid operation.
///
/// Coordinates and lengths are in metres in the document's right-handed world
/// coordinate frame. A box is axis-aligned and `origin_m` is its minimum corner.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum SolidRecipe {
    Box {
        origin_m: [f64; 3],
        size_m: [f64; 3],
    },
    Sphere {
        center_m: [f64; 3],
        radius_m: f64,
    },
    Cylinder {
        base_m: [f64; 3],
        axis: [f64; 3],
        radius_m: f64,
        height_m: f64,
    },
    Extrusion {
        profile: PlanarProfile,
        direction_m: [f64; 3],
    },
    Difference {
        base: Box<SolidRecipe>,
        tool: Box<SolidRecipe>,
    },
}

/// A straight-edged planar profile expressed in a local 2D basis.
///
/// The implicit plane normal is `x_axis × y_axis`. Ring winding is retained as
/// supplied; validation does not reorder or reverse any vertices.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanarProfile {
    pub origin_m: [f64; 3],
    pub x_axis: [f64; 3],
    pub y_axis: [f64; 3],
    pub outer: Vec<[f64; 2]>,
    pub holes: Vec<Vec<[f64; 2]>>,
}

impl PlanarProfile {
    /// Construct an XY-plane profile at the world origin.
    pub fn xy(outer: Vec<[f64; 2]>, holes: Vec<Vec<[f64; 2]>>) -> Self {
        Self {
            origin_m: [0.0, 0.0, 0.0],
            x_axis: [1.0, 0.0, 0.0],
            y_axis: [0.0, 1.0, 0.0],
            outer,
            holes,
        }
    }
}

impl SolidRecipe {
    /// Validate recipe geometry and bounded input complexity without invoking a kernel.
    pub fn validate(&self) -> SolidResult<()> {
        crate::validation::validate_recipe(self)
    }
}
