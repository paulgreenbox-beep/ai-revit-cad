//! UI-free value types shared by the existing display-scene builders.
//!
//! Coordinates are canvas-local logical pixels. These values carry presentation
//! primitives only; they do not own source geometry or model provenance.

use drafting_core::Point2;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScreenSegment {
    pub start: Point2,
    pub end: Point2,
    pub color: [f32; 4],
    pub width: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ScreenTriangle {
    pub vertices: [Point2; 3],
    pub color: [f32; 4],
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ScreenLabelPlacement {
    #[default]
    Absolute,
    Hud,
    Legend,
    Footer,
    Callout,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ScreenLabel {
    pub position: Point2,
    pub text: String,
    pub color: [f32; 4],
    pub placement: ScreenLabelPlacement,
}

/// Transient analysis/display decorations; these are not document entities.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AnalysisCanvasLayer {
    pub triangles: Vec<ScreenTriangle>,
    pub segments: Vec<ScreenSegment>,
    pub labels: Vec<ScreenLabel>,
}
