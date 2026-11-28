use crate::units::LengthM;
use crate::validation::ContractError;

/// Frame identifiers are limited to 128 UTF-8 bytes.
const MAX_FRAME_ID_BYTES: usize = 128;

/// Absolute tolerance used for unit-length and pairwise-orthogonality checks.
const ORTHONORMAL_TOLERANCE: f64 = 1.0e-10;

/// An immutable, validated identifier for a coordinate frame.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct FrameId(String);

impl FrameId {
    pub fn try_new(value: impl Into<String>) -> Result<Self, ContractError> {
        let value = value.into();
        if value.is_empty() {
            return Err(ContractError::EmptyText("frame id"));
        }
        if value.chars().any(char::is_control) {
            return Err(ContractError::InvalidFrame);
        }
        if value.trim().is_empty() {
            return Err(ContractError::EmptyText("frame id"));
        }
        if value.trim() != value {
            return Err(ContractError::InvalidFrame);
        }
        if value.len() > MAX_FRAME_ID_BYTES {
            return Err(ContractError::OutOfRange("frame id length"));
        }

        Ok(Self(value))
    }

    pub fn get(&self) -> &str {
        &self.0
    }
}

/// A right-handed orthonormal basis expressed in its anchor frame.
///
/// A declared origin, when available, and the three rows of `axes` are expressed
/// in `anchor` coordinates. An unknown origin is never assumed to be zero.
/// The rows are axis vectors. This validates the declaration, not its physical
/// provenance; it does not transform values between frames.
#[derive(Clone, Debug, PartialEq)]
pub struct CoordinateFrame {
    id: FrameId,
    anchor: FrameId,
    origin_m: Option<[LengthM; 3]>,
    axes: [[f64; 3]; 3],
    provenance: String,
}

impl CoordinateFrame {
    pub fn try_new(
        id: FrameId,
        anchor: FrameId,
        origin_m: [f64; 3],
        axes: [[f64; 3]; 3],
        provenance: impl Into<String>,
    ) -> Result<Self, ContractError> {
        Self::try_build(id, anchor, Some(origin_m), axes, provenance.into())
    }

    /// Describe a same-frame basis without inventing its anchor-space origin.
    pub fn try_with_unknown_origin(
        id: FrameId,
        anchor: FrameId,
        axes: [[f64; 3]; 3],
        provenance: impl Into<String>,
    ) -> Result<Self, ContractError> {
        Self::try_build(id, anchor, None, axes, provenance.into())
    }

    fn try_build(
        id: FrameId,
        anchor: FrameId,
        origin_m: Option<[f64; 3]>,
        axes: [[f64; 3]; 3],
        provenance: String,
    ) -> Result<Self, ContractError> {
        if id == anchor {
            let identity_axes = axes == [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
            let zero_origin = origin_m == Some([0.0, 0.0, 0.0]);
            if !identity_axes || !zero_origin {
                return Err(ContractError::InvalidFrame);
            }
        }

        let provenance =
            crate::validation::checked_text(provenance, "coordinate frame provenance")?;

        let origin_m = match origin_m {
            Some(origin) => Some([
                LengthM::try_new(origin[0])?,
                LengthM::try_new(origin[1])?,
                LengthM::try_new(origin[2])?,
            ]),
            None => None,
        };

        if axes
            .iter()
            .flatten()
            .any(|component| !component.is_finite())
        {
            return Err(ContractError::NonFinite("coordinate frame axes"));
        }

        for row in 0..3 {
            let norm_squared = dot(axes[row], axes[row])?;
            if (norm_squared - 1.0).abs() > ORTHONORMAL_TOLERANCE {
                return Err(ContractError::InvalidFrame);
            }
        }

        for first in 0..3 {
            for second in (first + 1)..3 {
                if dot(axes[first], axes[second])?.abs() > ORTHONORMAL_TOLERANCE {
                    return Err(ContractError::InvalidFrame);
                }
            }
        }

        let row_1_cross_row_2 = cross(axes[1], axes[2])?;
        let oriented_volume = dot(axes[0], row_1_cross_row_2)?;
        if oriented_volume <= 0.0 {
            return Err(ContractError::InvalidFrame);
        }

        Ok(Self {
            id,
            anchor,
            origin_m,
            axes,
            provenance,
        })
    }

    pub fn id(&self) -> &FrameId {
        &self.id
    }

    pub fn anchor(&self) -> &FrameId {
        &self.anchor
    }

    pub fn origin_m(&self) -> Option<[f64; 3]> {
        self.origin_m
            .map(|origin| [origin[0].get(), origin[1].get(), origin[2].get()])
    }

    pub const fn axes(&self) -> [[f64; 3]; 3] {
        self.axes
    }

    pub fn provenance(&self) -> &str {
        &self.provenance
    }
}

/// A finite point in a specific coordinate frame.
#[derive(Clone, Debug, PartialEq)]
pub struct ReferencePoint3 {
    frame: CoordinateFrame,
    coordinates_m: [LengthM; 3],
}

impl ReferencePoint3 {
    pub fn try_new(
        frame: CoordinateFrame,
        components_m: [LengthM; 3],
    ) -> Result<Self, ContractError> {
        Ok(Self {
            frame,
            coordinates_m: components_m,
        })
    }

    pub fn try_from_m(
        frame: CoordinateFrame,
        components_m: [f64; 3],
    ) -> Result<Self, ContractError> {
        Self::try_new(
            frame,
            [
                LengthM::try_new(components_m[0])?,
                LengthM::try_new(components_m[1])?,
                LengthM::try_new(components_m[2])?,
            ],
        )
    }

    pub fn frame(&self) -> &CoordinateFrame {
        &self.frame
    }

    pub const fn coordinates_m(&self) -> [f64; 3] {
        [
            self.coordinates_m[0].get(),
            self.coordinates_m[1].get(),
            self.coordinates_m[2].get(),
        ]
    }
}

fn dot(left: [f64; 3], right: [f64; 3]) -> Result<f64, ContractError> {
    let value = left[0] * right[0] + left[1] * right[1] + left[2] * right[2];
    if value.is_finite() {
        Ok(value)
    } else {
        Err(ContractError::Overflow("coordinate frame dot product"))
    }
}

fn cross(left: [f64; 3], right: [f64; 3]) -> Result<[f64; 3], ContractError> {
    let value = [
        left[1] * right[2] - left[2] * right[1],
        left[2] * right[0] - left[0] * right[2],
        left[0] * right[1] - left[1] * right[0],
    ];
    if value.iter().all(|component| component.is_finite()) {
        Ok(value)
    } else {
        Err(ContractError::Overflow("coordinate frame cross product"))
    }
}

#[cfg(test)]
mod tests {
    use super::{ContractError, CoordinateFrame, FrameId};

    const IDENTITY_AXES: [[f64; 3]; 3] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

    fn id(value: &str) -> FrameId {
        FrameId::try_new(value).expect("test frame id is valid")
    }

    #[test]
    fn self_anchor_rejects_unknown_origin() {
        let result = CoordinateFrame::try_with_unknown_origin(
            id("self"),
            id("self"),
            IDENTITY_AXES,
            "test provenance",
        );

        assert_eq!(result, Err(ContractError::InvalidFrame));
    }

    #[test]
    fn self_anchor_rejects_nonzero_origin() {
        let result = CoordinateFrame::try_new(
            id("self"),
            id("self"),
            [1.0, 0.0, 0.0],
            IDENTITY_AXES,
            "test provenance",
        );

        assert_eq!(result, Err(ContractError::InvalidFrame));
    }

    #[test]
    fn self_anchor_rejects_rotated_basis() {
        let rotated_axes = [[0.0, 1.0, 0.0], [-1.0, 0.0, 0.0], [0.0, 0.0, 1.0]];
        let result = CoordinateFrame::try_new(
            id("self"),
            id("self"),
            [0.0, 0.0, 0.0],
            rotated_axes,
            "test provenance",
        );

        assert_eq!(result, Err(ContractError::InvalidFrame));
    }

    #[test]
    fn self_anchor_accepts_exact_zero_origin_and_identity_basis() {
        let frame = CoordinateFrame::try_new(
            id("self"),
            id("self"),
            [0.0, 0.0, 0.0],
            IDENTITY_AXES,
            "test provenance",
        )
        .expect("self-anchor identity frame is valid");

        assert_eq!(frame.id(), frame.anchor());
        assert_eq!(frame.origin_m(), Some([0.0, 0.0, 0.0]));
        assert_eq!(frame.axes(), IDENTITY_AXES);
    }

    #[test]
    fn local_frame_with_separate_anchor_keeps_origin_and_rotation() {
        let rotated_axes = [[0.0, 1.0, 0.0], [-1.0, 0.0, 0.0], [0.0, 0.0, 1.0]];
        let frame = CoordinateFrame::try_new(
            id("local"),
            id("anchor"),
            [1.0, 2.0, 3.0],
            rotated_axes,
            "test provenance",
        )
        .expect("a local frame may have an offset and rotated basis");

        assert_eq!(frame.origin_m(), Some([1.0, 2.0, 3.0]));
        assert_eq!(frame.axes(), rotated_axes);
    }
}
