//! Read-only preview geometry for rectangular, orthographic +Z paper viewports.
//!
//! Model coordinates are source WCS drawing units. Paper coordinates are source
//! layout units. The viewport scale is their ratio, independent of INSUNITS.

use crate::acadsharp::{CadDrawing, CadEntity, CadSpace, CadSpaceKind};
use super::acadsharp_curves::{CurveError, solid_hatch, spline_segments};
use super::acadsharp_leader::{
    UNSUPPORTED_LEADER_CONTENT, UNSUPPORTED_LEADER_GEOMETRY, leader_annotation,
    leader_arrow_polygons, leader_content_unsupported, leader_geometry_partial, leader_segments,
};
use super::acadsharp_picture::{dimension_picture, dimension_picture_non_geometry, solid_polygon};
use crate::acadsharp_projection::{
    DwgModelRegion, Transform, is_external, polyline_vertex_count, recognized_frame_region,
};
use crate::acadsharp_table::{table_labels, table_segments};
use drafting_core::{
    ImportedModelFont, ImportedModelText, ModelTextHorizontal, ModelTextVertical, Point2,
};
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::f64::consts::TAU;

const MAX_VIEWPORTS: usize = 128;
const MAX_SEGMENTS: usize = 200_000;
const MAX_WORK: usize = 1_500_000;
const MAX_ENTITY_VERTICES: usize = 16_384;
const MAX_INSERT_DEPTH: usize = 8;
const MAX_WARNINGS: usize = 256;
const MAX_COORDINATE: f64 = 1e12;
const AXIS_TOLERANCE: f64 = 1e-10;
const CURVE_ERROR_PAPER_UNITS: f64 = 0.02;
const MAX_CURVE_SEGMENTS: usize = 256;
const MAX_ANNOTATIONS: usize = 4_096;
const MAX_ANNOTATION_ATTEMPTS: usize = 32_768;
const MAX_ANNOTATION_TEXT_BYTES: usize = 2_048;
const MAX_FILLS: usize = 4_096;
const MAX_MESH_COLLECTION: usize = 32_768;
const MAX_MESH_WORK: usize = 5_000_000;
const MAX_MESH_FILL_TRIANGLES: usize = 200_000;
const MAX_PAPER_RASTERS: usize = 8;
const MAX_RASTER_PIXELS: usize = 512 * 512;
const MAX_LINKED_IMAGE_DIMENSION: usize = 8_192;
const MAX_LINKED_IMAGE_PIXELS: usize = 16 * 1024 * 1024;
const MAX_REGION_LABELS: usize = 512;
const MAX_REGION_TEXT_BYTES: usize = 96 * 1024;
const MAX_REGION_LABEL_METADATA_BYTES: usize = 384 * 1024;
const MAX_WIPEOUT_BOUNDARY: usize = 128;
const MAX_WIPEOUT_WORK: usize = 4_000_000;
const WIPEOUT_EPSILON: f64 = 1.0e-10;

pub(crate) struct ModelRegionText {
    pub labels: Vec<ImportedModelText>,
    pub dimensions: Vec<ModelRegionDimension>,
    pub capped: bool,
    pub affine_approximated: bool,
    pub unsupported_tables: usize,
    pub omitted_inserts: usize,
    pub duplicate_paths: usize,
}

#[derive(Serialize)]
pub(crate) struct ModelRegionDimension {
    source_handle: String,
    source_path: String,
    picture_handle: Option<String>,
    raw_override: Option<String>,
    display_text: Option<String>,
    display_text_source_handle: Option<String>,
    measurement: Option<CadViewportMeasurement>,
}

/// Read display labels whose anchors are in a selected Model Space region.
/// Dimension labels come from the source picture when available.
pub(crate) fn model_region_text(
    drawing: &CadDrawing,
    space: &CadSpace,
    region: DwgModelRegion,
    metres_per_unit: f64,
) -> ModelRegionText {
    let preview = model_region_composition(drawing, space, region, false);
    let warning_count = |code| {
        preview
            .warning_counts
            .get(code)
            .copied()
            .unwrap_or_default()
    };
    let mut result = ModelRegionText {
        labels: Vec::new(),
        dimensions: Vec::new(),
        capped: warning_count("model_region_walk_budget") > 0
            || warning_count("model_region_annotation_budget") > 0,
        affine_approximated: false,
        unsupported_tables: warning_count("preview_table_text_unsupported"),
        omitted_inserts: preview
            .warning_counts
            .iter()
            .filter(|(code, _)| code.starts_with("preview_insert_"))
            .map(|(_, count)| count)
            .sum(),
        duplicate_paths: warning_count("model_region_duplicate_annotation"),
    };
    let mut text_bytes = 0usize;
    let mut metadata_bytes = 0usize;
    let mut dimension_bytes = 0usize;
    for annotation in preview.annotations {
        if annotation.kind == CadViewportAnnotationKind::Dimension {
            let dimension = ModelRegionDimension {
                source_handle: annotation.source_handle.clone(),
                source_path: annotation.source_path.clone(),
                picture_handle: annotation.dimension_picture_handle.clone(),
                raw_override: annotation.raw_text.clone(),
                display_text: annotation.display_text.clone(),
                display_text_source_handle: annotation.display_text_source_handle.clone(),
                measurement: annotation.measurement,
            };
            dimension_bytes +=
                serde_json::to_vec(&dimension).map_or(48 * 1024, |bytes| bytes.len() + 1);
            if dimension_bytes <= 48 * 1024 {
                result.dimensions.push(dimension);
            } else {
                result.capped = true;
            }
        }
        let [x, y] = annotation.paper_anchor;
        let (Some(text), Some(height), Some(rotation_rad)) = (
            annotation.display_text,
            annotation.paper_height,
            annotation.paper_rotation_radians,
        ) else {
            continue;
        };
        let affine_approximate = annotation
            .limitations
            .contains(&CadViewportAnnotationLimitation::AffineTextApproximate);
        let font = ImportedModelFont {
            style: annotation.font.style,
            style_handle: annotation.font.style_handle,
            font: annotation.font.font,
            big_font: annotation.font.big_font,
        };
        let label = ImportedModelText {
            source_handle: annotation.source_handle,
            source_path: Some(annotation.source_path),
            layer_name: annotation.source_layer,
            anchor_m: Point2::new(x * metres_per_unit, y * metres_per_unit),
            height_m: height * metres_per_unit,
            rotation_rad,
            text,
            raw_text: annotation.raw_text,
            font: (font != ImportedModelFont::default()).then_some(font),
            display_text_source_handle: annotation.display_text_source_handle,
            attribute_tag: annotation.attribute_tag,
            attribute_legacy_text: annotation.attribute_legacy_text,
            table_row: annotation.table_row,
            table_column: annotation.table_column,
            affine_approximate,
            horizontal: match annotation.alignment.horizontal {
                CadViewportAnnotationHorizontalAlignment::Left => ModelTextHorizontal::Left,
                CadViewportAnnotationHorizontalAlignment::Center => ModelTextHorizontal::Center,
                CadViewportAnnotationHorizontalAlignment::Right => ModelTextHorizontal::Right,
            },
            vertical: match annotation.alignment.vertical {
                CadViewportAnnotationVerticalAlignment::Baseline => ModelTextVertical::Baseline,
                CadViewportAnnotationVerticalAlignment::Bottom => ModelTextVertical::Bottom,
                CadViewportAnnotationVerticalAlignment::Middle => ModelTextVertical::Middle,
                CadViewportAnnotationVerticalAlignment::Top => ModelTextVertical::Top,
            },
        };
        text_bytes += label.text.len();
        let Ok(encoded) = serde_json::to_vec(&label) else {
            result.capped = true;
            break;
        };
        metadata_bytes += encoded.len() + 1;
        if result.labels.len() >= MAX_REGION_LABELS
            || text_bytes > MAX_REGION_TEXT_BYTES
            || metadata_bytes > MAX_REGION_LABEL_METADATA_BYTES
        {
            result.capped = true;
            break;
        }
        result.affine_approximated |= affine_approximate;
        result.labels.push(label);
    }
    result
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CadViewportPaperUnit {
    Inch,
    Millimeter,
    Pixel,
    Unknown,
}

impl CadViewportPaperUnit {
    pub fn scale_to_m(self) -> Option<f64> {
        match self {
            Self::Inch => Some(0.0254),
            Self::Millimeter => Some(0.001),
            Self::Pixel | Self::Unknown => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CadViewportPage {
    /// The DXF plot media width is always in physical millimetres.
    pub width_mm: f64,
    pub height_mm: f64,
    /// DXF plot rotation code, 0–3, independent of the layout WCS.
    pub rotation: Option<u8>,
    /// Lower-left media corner in layout coordinates, when known.
    pub origin: Option<[f64; 2]>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct CadViewportRect {
    pub min: [f64; 2],
    pub max: [f64; 2],
}

impl CadViewportRect {
    fn new(center: [f64; 2], width: f64, height: f64) -> Option<Self> {
        let half_size = [width / 2.0, height / 2.0];
        let min = std::array::from_fn(|axis| center[axis] - half_size[axis]);
        let max = std::array::from_fn(|axis| center[axis] + half_size[axis]);
        (bounded(min) && bounded(max) && (0..2).all(|axis| min[axis] < max[axis]))
            .then_some(Self { min, max })
    }

    fn contains(self, point: [f64; 2]) -> bool {
        (0..2).all(|axis| self.min[axis] <= point[axis] && point[axis] <= self.max[axis])
    }

    /// Clip a straight segment to a closed rectangle, preserving its direction.
    /// A single point of contact is omitted because it has no drawable length.
    pub fn clip_segment(self, start: [f64; 2], end: [f64; 2]) -> Option<[[f64; 2]; 2]> {
        if start == end
            || !bounded(start)
            || !bounded(end)
            || !bounded(self.min)
            || !bounded(self.max)
        {
            return None;
        }
        let mut enter: f64 = 0.0;
        let mut exit: f64 = 1.0;
        let delta: [f64; 2] = std::array::from_fn(|axis| end[axis] - start[axis]);
        for axis in 0..2 {
            if self.min[axis] >= self.max[axis] {
                return None;
            }
            if delta[axis] == 0.0 {
                if start[axis] < self.min[axis] || start[axis] > self.max[axis] {
                    return None;
                }
                continue;
            }
            let lower = (self.min[axis] - start[axis]) / delta[axis];
            let upper = (self.max[axis] - start[axis]) / delta[axis];
            enter = enter.max(lower.min(upper));
            exit = exit.min(lower.max(upper));
            if enter >= exit {
                return None;
            }
        }
        let position = |t: f64| match t {
            0.0 => start,
            1.0 => end,
            _ => std::array::from_fn(|axis| {
                delta[axis]
                    .mul_add(t, start[axis])
                    .clamp(self.min[axis], self.max[axis])
            }),
        };
        let clipped = [position(enter), position(exit)];
        (clipped[0] != clipped[1]).then_some(clipped)
    }
}

fn clip_polygon(mut points: Vec<[f64; 2]>, bounds: CadViewportRect) -> Vec<[f64; 2]> {
    for axis in 0..2 {
        for (bound, sign) in [(bounds.min[axis], 1.0), (bounds.max[axis], -1.0)] {
            let Some(mut previous) = points.last().copied() else {
                return points;
            };
            let signed = |point: [f64; 2]| (point[axis] - bound) * sign;
            let mut output = Vec::new();
            for current in points {
                let a = signed(previous);
                let b = signed(current);
                if (a < 0.0) != (b < 0.0) {
                    let other = 1 - axis;
                    let mut point = current;
                    point[axis] = bound;
                    point[other] =
                        (current[other] - previous[other]).mul_add(a / (a - b), previous[other]);
                    output.push(point);
                }
                if b >= 0.0 {
                    output.push(current);
                }
                previous = current;
            }
            output.dedup();
            if output.len() > 1 && output.first() == output.last() {
                output.pop();
            }
            points = output;
        }
    }
    points
}

fn visible_polygon(points: &[[f64; 2]]) -> bool {
    let Some(origin) = points.first() else { return false };
    let area = points[1..]
        .windows(2)
        .map(|edge| {
            let a = [edge[0][0] - origin[0], edge[0][1] - origin[1]];
            let b = [edge[1][0] - origin[0], edge[1][1] - origin[1]];
            a[0] * b[1] - a[1] * b[0]
        })
        .sum::<f64>();
    area.is_finite() && area != 0.0
}

type MeshTriangle = [[f64; 3]; 3];

fn indexed_face_triangles(face: &Value, vertices: &[[f64; 3]]) -> Option<[Option<MeshTriangle>; 2]> {
    let face = face.as_array()?;
    if !matches!(face.len(), 3 | 4) {
        return None;
    }
    let mut indices = [usize::MAX; 4];
    let mut positions = [[0.0; 3]; 4];
    for (corner, value) in face.iter().enumerate() {
        let index = usize::try_from(value.as_u64()?).ok()?;
        if indices[..corner].contains(&index) {
            return None;
        }
        indices[corner] = index;
        positions[corner] = *vertices.get(index)?;
    }
    let [a, b, c, d] = positions;
    if face.len() == 3 {
        return Some([Some([a, b, c]), None]);
    }
    let turn = |p: [f64; 3], q: [f64; 3], r: [f64; 3]| {
        (q[0] - p[0]) * (r[1] - p[1]) - (q[1] - p[1]) * (r[0] - p[0])
    };
    // Use the interior diagonal of a concave quadrilateral in the +Z view.
    if turn(a, b, c) * turn(a, c, d) < 0.0 {
        if turn(b, c, d) * turn(b, d, a) < 0.0 {
            return None;
        }
        return Some([Some([b, c, d]), Some([b, d, a])]);
    }
    Some([Some([a, b, c]), Some([a, c, d])])
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CadModelPoint(pub [f64; 3]);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CadPaperPoint(pub [f64; 2]);

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CadViewportTransform {
    pub paper_bounds: CadViewportRect,
    /// Paper layout units per model drawing unit, DXF group 41 / group 45.
    pub paper_units_per_model_unit: f64,
    /// Inclusive WCS elevations in drawing units, [back/min, front/max].
    /// A null entry represents an inactive clipping plane.
    pub depth_bounds_wcs: [Option<f64>; 2],
    paper_center: [f64; 2],
    view_center_dcs: [f64; 2],
    target_wcs: [f64; 3],
    twist_angle: f64,
    sin: f64,
    cos: f64,
}

impl CadViewportTransform {
    /// Project a model WCS point to source paper units before clipping.
    pub fn project(self, CadModelPoint(point): CadModelPoint) -> Option<CadPaperPoint> {
        if !bounded(point) {
            return None;
        }
        let x = point[0] - self.target_wcs[0];
        let y = point[1] - self.target_wcs[1];
        // Autodesk's DCS -> WCS transformation rotates by -ViewTwist about
        // ViewTarget. Its inverse rotates WCS offsets by +ViewTwist.
        let dcs = [
            self.cos.mul_add(x, -self.sin * y),
            self.sin.mul_add(x, self.cos * y),
        ];
        let paper = std::array::from_fn(|axis| {
            self.paper_units_per_model_unit.mul_add(
                dcs[axis] - self.view_center_dcs[axis],
                self.paper_center[axis],
            )
        });
        bounded(paper).then_some(CadPaperPoint(paper))
    }

    fn depth_planes(self) -> impl Iterator<Item = (f64, bool)> {
        self.depth_bounds_wcs
            .into_iter()
            .enumerate()
            .filter_map(|(side, depth)| depth.map(|depth| (depth, side == 0)))
    }

    fn contains_depth(self, z: f64) -> bool {
        self.depth_planes()
            .all(|(plane, keep_above)| inside_depth(z, plane, keep_above))
    }

    fn clip_depth_segment(self, mut start: [f64; 3], mut end: [f64; 3]) -> Option<[[f64; 3]; 2]> {
        for (plane, keep_above) in self.depth_planes() {
            match (
                inside_depth(start[2], plane, keep_above),
                inside_depth(end[2], plane, keep_above),
            ) {
                (false, false) => return None,
                (false, true) => start = depth_intersection(start, end, plane),
                (true, false) => end = depth_intersection(start, end, plane),
                (true, true) => {}
            }
        }
        Some([start, end])
    }

    fn clip_depth_polygon(self, mut vertices: Vec<[f64; 3]>) -> Vec<[f64; 3]> {
        for (plane, keep_above) in self.depth_planes() {
            let Some(&last) = vertices.last() else { break };
            let mut previous = last;
            let mut previous_inside = inside_depth(last[2], plane, keep_above);
            let mut output = Vec::with_capacity(vertices.len() + 1);
            for current in vertices {
                let current_inside = inside_depth(current[2], plane, keep_above);
                if current_inside != previous_inside {
                    output.push(depth_intersection(previous, current, plane));
                }
                if current_inside {
                    output.push(current);
                }
                previous = current;
                previous_inside = current_inside;
            }
            vertices = output;
        }
        vertices
    }
}

fn inside_depth(z: f64, plane: f64, keep_above: bool) -> bool {
    if keep_above { z >= plane } else { z <= plane }
}

fn depth_intersection(start: [f64; 3], end: [f64; 3], plane: f64) -> [f64; 3] {
    let t = (plane - start[2]) / (end[2] - start[2]);
    let at = |axis: usize| (end[axis] - start[axis]).mul_add(t, start[axis]);
    [at(0), at(1), plane]
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CadViewportStatus {
    Composed,
    System,
    Off,
    Unsupported,
    Invalid,
    BudgetExceeded,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CadViewportBoundary {
    pub handle: String,
    pub viewport_id: Option<i64>,
    /// Source viewport rectangle. For custom clips this is the enclosing
    /// rectangle, available for inspection even though content is omitted.
    pub bounds: Option<CadViewportRect>,
    pub status: CadViewportStatus,
    pub transform: Option<CadViewportTransform>,
    pub segment_count: usize,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CadViewportSegment {
    pub start: [f64; 2],
    pub end: [f64; 2],
    pub viewport_handle: String,
    pub source_handle: String,
    pub source_layer: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub layer_color_rgb: Option<[u8; 3]>,
    /// Sequence of INSERT instance handles ending in the source entity handle.
    pub source_path: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CadPaperSegment {
    pub start: [f64; 2],
    pub end: [f64; 2],
    pub source_handle: String,
    pub source_layer: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub layer_color_rgb: Option<[u8; 3]>,
    pub source_path: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CadViewportFill {
    pub paper_points: Vec<[f64; 2]>,
    pub source_handle: String,
    pub source_layer: String,
    pub source_path: String,
    pub viewport_handle: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub layer_color_rgb: Option<[u8; 3]>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CadPaperRaster {
    pub bounds: CadViewportRect,
    pub source_handle: String,
    pub width: usize,
    pub height: usize,
    #[serde(skip)]
    pub pixels: std::sync::Arc<[u32]>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CadLinkedPaperImage {
    pub bounds: CadViewportRect,
    pub source_handle: String,
    pub relative_path: String,
    pub pixel_width: usize,
    pub pixel_height: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CadViewportAnnotationKind {
    Text,
    MText,
    Dimension,
    Leader,
    Attribute,
    AttributeDefinition,
    TableCell,
}

impl CadViewportAnnotationKind {
    fn from_source(kind: &str) -> Option<Self> {
        match kind {
            "TEXT" => Some(Self::Text),
            "MTEXT" => Some(Self::MText),
            "DIMENSION" => Some(Self::Dimension),
            "ATTRIB" => Some(Self::Attribute),
            "ATTDEF" => Some(Self::AttributeDefinition),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CadViewportMeasurementKind {
    DrawingUnits,
    Radians,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CadViewportMeasurement {
    /// Measurement reported by the reader in entity coordinates, before INSERT placement
    /// and viewport projection. Dimension-style display factors and rounding are absent.
    pub value: f64,
    pub kind: CadViewportMeasurementKind,
    /// Raw model INSUNITS, for model-space linear measurements only. Zero is unitless.
    pub model_insunits: Option<u16>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CadViewportDimensionText {
    Generated,
    LiteralOverride,
    TemplatedOverride,
    Suppressed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CadViewportAnnotationHorizontalAlignment {
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CadViewportAnnotationVerticalAlignment {
    Top,
    Middle,
    Bottom,
    Baseline,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct CadViewportAnnotationAlignment {
    pub horizontal: CadViewportAnnotationHorizontalAlignment,
    pub vertical: CadViewportAnnotationVerticalAlignment,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CadViewportAnnotationFont {
    pub style: Option<String>,
    pub style_handle: Option<String>,
    pub font: Option<String>,
    pub big_font: Option<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CadViewportAnnotationLimitation {
    FontAndLayoutApproximate,
    ViewportAnchorClipOnly,
    FormattingOmitted,
    DisplayTextUnavailable,
    DecodingReplacement,
    TextBudget,
    AffineTextApproximate,
    DimensionPictureOmitted,
    DimensionTextConflict,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CadViewportAnnotation {
    pub kind: CadViewportAnnotationKind,
    pub source_handle: String,
    pub source_layer: String,
    pub source_path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attribute_tag: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub table_row: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub table_column: Option<u32>,
    /// Padded cell rectangle used to clip text in axis-aligned sheet previews.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub paper_cell_bounds: Option<CadViewportRect>,
    pub viewport_handle: Option<String>,
    pub paper_anchor: [f64; 2],
    pub paper_height: Option<f64>,
    pub paper_rotation_radians: Option<f64>,
    pub alignment: CadViewportAnnotationAlignment,
    pub raw_text: Option<String>,
    /// Legacy single-line value when a multiline attribute carries its own value.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attribute_legacy_text: Option<String>,
    pub display_text: Option<String>,
    /// Original entity handle in the stored dimension picture when it supplied the display text.
    pub display_text_source_handle: Option<String>,
    pub dimension_text: Option<CadViewportDimensionText>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dimension_picture_handle: Option<String>,
    pub measurement: Option<CadViewportMeasurement>,
    pub font: CadViewportAnnotationFont,
    pub limitations: Vec<CadViewportAnnotationLimitation>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CadViewportWarning {
    pub code: &'static str,
    pub message: &'static str,
    pub viewport_handle: Option<String>,
    pub source_handle: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CadViewportComposition {
    pub source_sha256: String,
    pub layout_space_handle: String,
    pub layout_handle: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_region: Option<DwgModelRegion>,
    pub model_insunits: u16,
    pub paper_unit: CadViewportPaperUnit,
    pub page: Option<CadViewportPage>,
    pub viewports: Vec<CadViewportBoundary>,
    pub segments: Vec<CadViewportSegment>,
    pub paper_segments: Vec<CadPaperSegment>,
    pub paper_rasters: Vec<CadPaperRaster>,
    #[serde(skip_serializing_if = "wipeout_count_is_zero")]
    pub model_wipeout_count: usize,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub linked_paper_images: Vec<CadLinkedPaperImage>,
    pub fills: Vec<CadViewportFill>,
    /// Faceted +Z viewport preview, in back-to-front order within each viewport.
    /// Draw these before paper annotations and traditional fills.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub mesh_fills: Vec<CadViewportFill>,
    pub annotations: Vec<CadViewportAnnotation>,
    pub circular_geometry_tessellated: bool,
    pub warnings: Vec<CadViewportWarning>,
    pub warning_count: usize,
    pub warning_counts: BTreeMap<&'static str, usize>,
}

impl CadViewportComposition {
    fn new(drawing: &CadDrawing, space: &CadSpace) -> Self {
        Self {
            source_sha256: drawing.source_sha256.clone(),
            layout_space_handle: space.handle.clone(),
            layout_handle: space.layout_handle.clone(),
            model_region: None,
            model_insunits: drawing.units,
            paper_unit: CadViewportPaperUnit::Unknown,
            page: None,
            viewports: Vec::new(),
            segments: Vec::new(),
            paper_segments: Vec::new(),
            paper_rasters: Vec::new(),
            model_wipeout_count: 0,
            linked_paper_images: Vec::new(),
            fills: Vec::new(),
            mesh_fills: Vec::new(),
            annotations: Vec::new(),
            circular_geometry_tessellated: false,
            warnings: Vec::new(),
            warning_count: 0,
            warning_counts: BTreeMap::new(),
        }
    }

    fn warn(
        &mut self,
        code: &'static str,
        message: &'static str,
        viewport: Option<&str>,
        source: Option<&str>,
    ) {
        self.warning_count += 1;
        *self.warning_counts.entry(code).or_default() += 1;
        if self.warnings.len() < MAX_WARNINGS {
            self.warnings.push(CadViewportWarning {
                code,
                message,
                viewport_handle: viewport.map(str::to_owned),
                source_handle: source.map(str::to_owned),
            });
        }
    }
}

/// Preview the selected Model Space area in source WCS drawing units.
pub fn compose_model_region_preview(
    drawing: &CadDrawing,
    region: DwgModelRegion,
) -> Result<CadViewportComposition, String> {
    let region = region.validate()?;
    let model = drawing
        .spaces
        .iter()
        .find(|space| space.kind == CadSpaceKind::Model)
        .ok_or("CAD Model Space was not found")?;
    let exact = recognized_frame_region(drawing, model, region);
    let mut result = model_region_composition(drawing, model, exact, true);
    result.model_region = Some(region);
    Ok(result)
}

fn model_region_composition(
    drawing: &CadDrawing,
    model: &CadSpace,
    region: DwgModelRegion,
    include_geometry: bool,
) -> CadViewportComposition {
    let mut result = CadViewportComposition::new(drawing, model);
    result.model_region = Some(region);
    let source = PreviewGeometrySource::new(drawing);
    let preview = PreviewGeometry {
        source: &source,
        frozen_layers: &BTreeSet::new(),
        viewport: None,
        model_region: Some(CadViewportRect {
            min: region.min,
            max: region.max,
        }),
        include_geometry,
    };
    let mut budget = PreviewBudget::new(MAX_WORK / 2);
    if !preview.walk(
        &mut result,
        &mut budget,
        model,
        Transform::IDENTITY,
        &mut BlockPath::default(),
        None,
    ) {
        result.warn(
            "model_region_walk_budget",
            "Model Space expansion exceeded the preview work budget.",
            None,
            Some(&model.handle),
        );
    }
    if budget.annotation_exhausted {
        result.warn(
            "model_region_annotation_budget",
            "Model Space annotations exceeded the preview work budget.",
            None,
            Some(&model.handle),
        );
    }
    result
}

/// Compose a layout selected by its block-record handle or layout object
/// handle. The original CAD document and layout remain read-only.
pub fn compose_layout_viewports(
    drawing: &CadDrawing,
    layout_handle: &str,
) -> Result<CadViewportComposition, String> {
    let layout = drawing
        .spaces
        .iter()
        .find(|space| {
            space.kind == CadSpaceKind::Layout
                && (space.handle.eq_ignore_ascii_case(layout_handle)
                    || space
                        .layout_handle
                        .as_deref()
                        .is_some_and(|handle| handle.eq_ignore_ascii_case(layout_handle)))
        })
        .ok_or("selected CAD layout was not found")?;
    let plot = layout.metadata.get("plot").unwrap_or(&Value::Null);
    let paper_unit = match plot["paperUnits"].as_u64() {
        Some(0) => CadViewportPaperUnit::Inch,
        Some(1) => CadViewportPaperUnit::Millimeter,
        Some(2) => CadViewportPaperUnit::Pixel,
        _ => CadViewportPaperUnit::Unknown,
    };
    let page = positive(&plot["paperWidth"])
        .zip(positive(&plot["paperHeight"]))
        .map(|(width_mm, height_mm)| CadViewportPage {
            width_mm,
            height_mm,
            rotation: plot["paperRotation"]
                .as_u64()
                .filter(|value| *value <= 3)
                .map(|value| value as u8),
            // Plot origin is the printer-margin-relative offset (DXF 46/47).
            // It does not specify where the media edge is in layout WCS.
            origin: None,
        });
    let mut result = CadViewportComposition::new(drawing, layout);
    result.paper_unit = paper_unit;
    result.page = page;
    if paper_unit.scale_to_m().is_none() {
        result.warn(
            "paper_physical_units_unavailable",
            "Physical paper units are unavailable. Preview coordinates are in source layout units.",
            None,
            None,
        );
    }
    let layer_names_by_handle: BTreeMap<_, _> = drawing
        .layers
        .iter()
        .map(|layer| (layer.handle.to_ascii_uppercase(), layer.name.as_str()))
        .collect();
    let model = drawing
        .spaces
        .iter()
        .find(|space| space.kind == CadSpaceKind::Model);
    let geometry_source = PreviewGeometrySource::new(drawing);
    let paper_viewport = layout
        .metadata
        .get("paperViewportHandle")
        .and_then(Value::as_str);
    let mut budget = PreviewBudget::new(MAX_WORK / 4);
    let no_frozen_layers = BTreeSet::new();
    let paper_preview = PreviewGeometry {
        source: &geometry_source,
        frozen_layers: &no_frozen_layers,
        viewport: None,
        model_region: None,
        include_geometry: true,
    };
    if !paper_preview.walk(
        &mut result,
        &mut budget,
        layout,
        Transform::IDENTITY,
        &mut BlockPath::default(),
        None,
    ) {
        result.paper_segments.clear();
        result.paper_rasters.clear();
        result.linked_paper_images.clear();
        result.fills.clear();
        result.annotations.clear();
        result.warn(
            "paper_geometry_budget",
            "Paper-space preview geometry exceeded its budget and was omitted.",
            None,
            None,
        );
    }
    budget.geometry_left = MAX_WORK;
    let mut budget_exhausted = false;
    for entity in layout
        .entities
        .iter()
        .filter(|entity| entity.kind == "VIEWPORT")
    {
        if result.viewports.len() == MAX_VIEWPORTS {
            result.warn(
                "viewport_count_budget",
                "The layout exceeds the viewport count budget.",
                None,
                Some(&entity.handle),
            );
            break;
        }
        let geometry = entity.geometry.as_ref().unwrap_or(&Value::Null);
        let mut boundary = CadViewportBoundary {
            handle: entity.handle.clone(),
            viewport_id: geometry["viewportId"].as_i64(),
            bounds: viewport_rect(geometry),
            status: CadViewportStatus::Invalid,
            transform: None,
            segment_count: 0,
        };
        let view = match viewport_transform(entity, paper_viewport, &boundary) {
            Ok(view) => view,
            Err((status, code, message)) => {
                boundary.status = status;
                result.warn(code, message, Some(&entity.handle), None);
                result.viewports.push(boundary);
                continue;
            }
        };
        boundary.transform = Some(view);
        let first_segment = result.segments.len();
        let first_fill = result.fills.len();
        let first_annotation = result.annotations.len();
        boundary.status = match model {
            None => {
                result.warn(
                    "viewport_model_space_missing",
                    "No model space is available for this viewport.",
                    Some(&entity.handle),
                    None,
                );
                CadViewportStatus::Invalid
            }
            Some(_) if budget_exhausted => CadViewportStatus::BudgetExceeded,
            Some(model) => {
                let (frozen, unresolved) = frozen_layers(geometry, &layer_names_by_handle);
                if unresolved {
                    result.warn("viewport_frozen_layers_unresolved", "Some frozen layer references could not be resolved. Viewport content was omitted.", Some(&entity.handle), None);
                    CadViewportStatus::Unsupported
                } else {
                    let preview = PreviewGeometry {
                        source: &geometry_source,
                        frozen_layers: &frozen,
                        viewport: Some((&entity.handle, view)),
                        model_region: None,
                        include_geometry: true,
                    };
                    budget_exhausted = !preview.walk(
                        &mut result,
                        &mut budget,
                        model,
                        Transform::IDENTITY,
                        &mut BlockPath::default(),
                        None,
                    );
                    if budget_exhausted {
                        budget.mesh_batch.clear();
                        result.segments.truncate(first_segment);
                        result.fills.truncate(first_fill);
                        result.annotations.truncate(first_annotation);
                        result.warn("viewport_geometry_budget", "The layout exceeded the preview budget. This viewport's geometry was omitted.", Some(&entity.handle), None);
                        CadViewportStatus::BudgetExceeded
                    } else {
                        budget.finish_mesh_batch(&mut result, &entity.handle);
                        CadViewportStatus::Composed
                    }
                }
            }
        };
        boundary.segment_count = result.segments.len() - first_segment;
        result.viewports.push(boundary);
    }
    if budget.annotation_exhausted {
        result.warn(
            "preview_annotation_budget",
            "The layout exceeded the annotation preview budget. Some annotations were omitted.",
            None,
            None,
        );
    }
    if result.circular_geometry_tessellated {
        result.warn(
            "preview_circular_geometry_tessellated",
            "Arcs and circles are displayed as clipped line segments.",
            None,
            None,
        );
    }
    Ok(result)
}

fn viewport_rect(geometry: &Value) -> Option<CadViewportRect> {
    CadViewportRect::new(
        xy(point(&geometry["center"])?),
        positive(&geometry["width"])?,
        positive(&geometry["height"])?,
    )
}

fn viewport_transform(
    entity: &CadEntity,
    paper_viewport: Option<&str>,
    boundary: &CadViewportBoundary,
) -> Result<CadViewportTransform, (CadViewportStatus, &'static str, &'static str)> {
    use CadViewportStatus::{Invalid, Off, System, Unsupported};
    let geometry = entity.geometry.as_ref().unwrap_or(&Value::Null);
    let flags = geometry["status"].as_u64();
    let flag = |name: &str, mask| {
        geometry[name].as_bool() == Some(true) || flags.is_some_and(|value| value & mask != 0)
    };
    if paper_viewport.is_some_and(|handle| handle.eq_ignore_ascii_case(&entity.handle))
        || geometry["representsPaper"].as_bool() == Some(true)
        || boundary.viewport_id == Some(1)
    {
        return Err((
            System,
            "system_paper_viewport",
            "The system viewport describes paper space itself.",
        ));
    }
    // The pinned reader can leave group 68 at its library default in DWG
    // and DXF. Group 90 carries the viewport off bit in both formats.
    let has_active_status = geometry["activeStatusFromSource"].as_bool() == Some(true);
    if flag("viewportOff", 0x2_0000)
        || (has_active_status && geometry["activeStatus"].as_i64() == Some(0))
    {
        return Err((Off, "viewport_off", "The source viewport is switched off."));
    }
    if flag("perspective", 1) {
        return Err((
            Unsupported,
            "viewport_perspective",
            "Perspective viewports are outside the supported preview.",
        ));
    }
    if flag("nonRectangularClip", 0x1_0000)
        || geometry["boundaryReferenceResolved"].as_bool() == Some(false)
        || geometry["boundaryHandle"]
            .as_str()
            .is_some_and(|handle| !matches!(handle, "" | "0"))
    {
        return Err((
            Unsupported,
            "viewport_custom_clip",
            "Non-rectangular viewport clipping is outside the supported preview.",
        ));
    }
    if flags.is_none() {
        return Err((
            Invalid,
            "viewport_status_missing",
            "The viewport does not have readable source status flags.",
        ));
    }
    let invalid_scale = (
        Invalid,
        "viewport_invalid_scale",
        "The viewport has invalid paper dimensions or model view height.",
    );
    let paper_bounds = boundary.bounds.ok_or(invalid_scale)?;
    let height = positive(&geometry["height"]).ok_or(invalid_scale)?;
    let view_height = positive(&geometry["viewHeight"]).ok_or(invalid_scale)?;
    let paper_units_per_model_unit = height / view_height;
    if !paper_units_per_model_unit.is_finite() || paper_units_per_model_unit <= 0.0 {
        return Err(invalid_scale);
    }
    if !point(&geometry["viewDirection"]).is_some_and(positive_z) {
        return Err((
            Unsupported,
            "viewport_direction",
            "The preview supports orthographic views from positive Z.",
        ));
    }
    let invalid_camera = (
        Invalid,
        "viewport_camera_invalid",
        "The viewport camera center, target, or twist is invalid.",
    );
    let twist_angle = number(&geometry["twistAngle"]).ok_or(invalid_camera)?;
    let (sin, cos) = twist_angle.sin_cos();
    let target_wcs = point(&geometry["viewTarget"]).ok_or(invalid_camera)?;
    let front_clip = flag("frontClip", 2);
    if front_clip && !flag("frontClipNotAtEye", 16) {
        return Err((
            Unsupported,
            "viewport_front_clip_at_eye",
            "The preview requires the front clipping plane to be specified relative to the view target.",
        ));
    }
    let depth_bound = |enabled: bool, key: &str| {
        if !enabled {
            return Ok(None);
        }
        number(&geometry[key])
            .map(|offset| target_wcs[2] + offset)
            .filter(|z| bounded([*z]))
            .map(Some)
            .ok_or((
                Invalid,
                "viewport_depth_clip_distance",
                "The active clipping plane has no valid depth offset from the view target.",
            ))
    };
    // In a +Z orthographic view DCS depth increases from the target toward
    // the camera. DXF 43 (front) is the upper bound, 44 (back) the lower.
    let depth_bounds_wcs = [
        depth_bound(flag("backClip", 4), "backClipPlane")?,
        depth_bound(front_clip, "frontClipPlane")?,
    ];
    if let [Some(back), Some(front)] = depth_bounds_wcs {
        if back >= front {
            return Err((
                Invalid,
                "viewport_depth_clip_order",
                "The back clipping plane must be below the front clipping plane.",
            ));
        }
    }
    Ok(CadViewportTransform {
        paper_bounds,
        paper_units_per_model_unit,
        depth_bounds_wcs,
        paper_center: xy(point(&geometry["center"]).ok_or(invalid_camera)?),
        view_center_dcs: point_2d(&geometry["viewCenter"]).ok_or(invalid_camera)?,
        target_wcs,
        twist_angle,
        sin,
        cos,
    })
}

fn frozen_layers(
    geometry: &Value,
    layer_names_by_handle: &BTreeMap<String, &str>,
) -> (BTreeSet<String>, bool) {
    let mut unresolved = geometry["frozenLayerReferencesComplete"].as_bool() == Some(false);
    let mut names = BTreeSet::new();
    if let Some(handles) = geometry["frozenLayerHandles"].as_array() {
        for handle in handles {
            if let Some(name) = handle
                .as_str()
                .and_then(|handle| layer_names_by_handle.get(&handle.to_ascii_uppercase()))
            {
                names.insert(name.to_ascii_uppercase());
            } else {
                unresolved = true;
            }
        }
    } else if !geometry["frozenLayerHandles"].is_null() {
        unresolved = true;
    }
    if let Some(layer_names) = geometry["frozenLayerNames"].as_array() {
        names.extend(
            layer_names
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_ascii_uppercase),
        );
    }
    (names, unresolved)
}

fn mtext_alignment(attachment: u64) -> CadViewportAnnotationAlignment {
    use CadViewportAnnotationHorizontalAlignment::{Center, Left, Right};
    use CadViewportAnnotationVerticalAlignment::{Bottom, Middle, Top};
    let index = attachment.saturating_sub(1).min(8);
    CadViewportAnnotationAlignment {
        horizontal: [Left, Center, Right][(index % 3) as usize],
        vertical: [Top, Middle, Bottom][(index / 3) as usize],
    }
}

fn text_anchor(
    geometry: &Value,
    multiline: bool,
) -> Option<([f64; 3], CadViewportAnnotationAlignment)> {
    use CadViewportAnnotationHorizontalAlignment::{Center, Left, Right};
    use CadViewportAnnotationVerticalAlignment::{Baseline, Bottom, Middle, Top};
    if multiline {
        return Some((
            point(&geometry["position"])?,
            mtext_alignment(geometry["attachmentPoint"].as_u64().unwrap_or(1)),
        ));
    }
    let horizontal = geometry["horizontalAlignment"].as_u64().unwrap_or(0);
    let vertical = geometry["verticalAlignment"].as_u64().unwrap_or(0);
    let point_key = if matches!(horizontal, 3 | 5) || (horizontal == 0 && vertical == 0) {
        "position"
    } else {
        "alignmentPoint"
    };
    Some((
        point(&geometry[point_key])?,
        CadViewportAnnotationAlignment {
            horizontal: match horizontal {
                1 | 4 => Center,
                2 => Right,
                _ => Left,
            },
            vertical: match (horizontal, vertical) {
                (4, _) | (_, 2) => Middle,
                (_, 1) => Bottom,
                (_, 3) => Top,
                _ => Baseline,
            },
        },
    ))
}

fn dimension_measurement(
    geometry: &Value,
    model_insunits: Option<u16>,
) -> Option<CadViewportMeasurement> {
    use CadViewportMeasurementKind::{DrawingUnits, Radians};
    let kind = match geometry["measurementKind"].as_str()? {
        "drawing_units" => DrawingUnits,
        "radians" => Radians,
        _ => return None,
    };
    Some(CadViewportMeasurement {
        value: number(&geometry["measurement"])?,
        kind,
        model_insunits: model_insunits.filter(|_| kind == DrawingUnits),
    })
}

fn annotation_font(geometry: &Value, style: &str, style_handle: &str) -> CadViewportAnnotationFont {
    let metadata = |key: &str| {
        geometry[key]
            .as_str()
            .filter(|value| !value.is_empty())
            .and_then(bounded_annotation_text)
            .map(str::to_owned)
    };
    CadViewportAnnotationFont {
        style: metadata(style),
        style_handle: metadata(style_handle),
        font: metadata("font"),
        big_font: metadata("bigFont"),
    }
}

fn bounded_annotation_text(text: &str) -> Option<&str> {
    (text.len() <= MAX_ANNOTATION_TEXT_BYTES).then_some(text)
}

fn has_decoding_replacement(text: &str) -> bool {
    text.contains('\u{fffd}')
}

fn preview_annotation_text(
    raw: Option<&str>,
    multiline: bool,
    limitations: &mut Vec<CadViewportAnnotationLimitation>,
) -> Option<String> {
    let raw = raw?;
    let display = decode_annotation_text(raw, multiline);
    if display.as_deref() != Some(raw)
        && !limitations.contains(&CadViewportAnnotationLimitation::FormattingOmitted)
    {
        limitations.push(CadViewportAnnotationLimitation::FormattingOmitted);
    }
    display.filter(|text| !text.trim().is_empty())
}

// Interpret the bounded set of controls used by plain preview labels. Fields,
// stacking and unrecognized formatting are kept as raw source for inspection.
fn decode_annotation_text(mut rest: &str, multiline: bool) -> Option<String> {
    if rest.contains("%<") {
        return None;
    }
    let mut display = String::with_capacity(rest.len());
    let mut group_depth: u8 = 0;
    while let Some(character) = rest.chars().next() {
        rest = &rest[character.len_utf8()..];
        match character {
            '%' if rest.starts_with('%') => {
                rest = rest.strip_prefix('%')?;
                let control = rest.chars().next()?;
                rest = &rest[control.len_utf8()..];
                match control.to_ascii_lowercase() {
                    'c' => display.push('⌀'),
                    'd' => display.push('°'),
                    'p' => display.push('±'),
                    '%' => display.push('%'),
                    'u' | 'o' | 'k' => {}
                    _ => return None,
                }
            }
            '\\' if rest.starts_with("U+") => {
                let code = rest.get(2..6)?;
                let code = u32::from_str_radix(code, 16).ok()?;
                display.push(char::from_u32(code).filter(|c| !c.is_control())?);
                rest = &rest[6..];
            }
            '\\' if multiline => {
                let control = rest.chars().next()?;
                rest = &rest[control.len_utf8()..];
                match control {
                    'P' => display.push('\n'),
                    '~' => display.push('\u{a0}'),
                    '\\' | '{' | '}' => display.push(control),
                    'L' | 'l' | 'O' | 'o' | 'K' | 'k' => {}
                    'A' | 'C' | 'c' | 'F' | 'f' | 'H' | 'Q' | 'T' | 'W' | 'p' => {
                        let (arguments, remaining) = rest.split_once(';')?;
                        if arguments.contains(['\\', '{', '}']) {
                            return None;
                        }
                        rest = remaining;
                    }
                    _ => return None,
                }
            }
            '{' if multiline => {
                group_depth = group_depth.checked_add(1).filter(|depth| *depth <= 8)?;
            }
            '}' if multiline => group_depth = group_depth.checked_sub(1)?,
            '\r' | '\n' | '\t' => display.push(character),
            control if control.is_control() => return None,
            _ => display.push(character),
        }
    }
    (group_depth == 0).then_some(display)
}

struct PreviewGeometrySource<'a> {
    blocks: BTreeMap<String, &'a CadSpace>,
    clipped_inserts: BTreeSet<String>,
    hidden_layers: BTreeSet<String>,
    layer_colors: BTreeMap<String, [u8; 3]>,
}

impl<'a> PreviewGeometrySource<'a> {
    fn new(drawing: &'a CadDrawing) -> Self {
        Self {
            blocks: drawing
                .spaces
                .iter()
                .filter(|space| space.kind == CadSpaceKind::Block)
                .map(|space| (space.handle.to_ascii_uppercase(), space))
                .collect(),
            clipped_inserts: drawing
                .losses
                .iter()
                .filter(|loss| loss.code == "insert_clipping_not_projected")
                .filter_map(|loss| {
                    loss.handle
                        .as_ref()
                        .map(|handle| handle.to_ascii_uppercase())
                })
                .collect(),
            hidden_layers: drawing
                .layers
                .iter()
                .filter(|layer| {
                    layer.metadata.get("isOn").and_then(Value::as_bool) == Some(false)
                        || layer
                            .metadata
                            .get("flags")
                            .and_then(Value::as_u64)
                            .is_some_and(|flags| flags & 1 != 0)
                })
                .map(|layer| layer.name.to_ascii_uppercase())
                .collect(),
            layer_colors: drawing
                .layers
                .iter()
                .filter_map(|layer| {
                    let color = layer.metadata.get("color").and_then(preview_layer_color)?;
                    Some((layer.name.to_ascii_uppercase(), color))
                })
                .collect(),
        }
    }
}

fn preview_layer_color(color: &Value) -> Option<[u8; 3]> {
    if let Some([r, g, b]) = color["trueColor"].as_array().map(Vec::as_slice) {
        let channel = |value: &Value| u8::try_from(value.as_u64()?).ok();
        return Some([channel(r)?, channel(g)?, channel(b)?]);
    }
    // Keep the existing foreground for the background-dependent ACI 7.
    match color["index"].as_u64()? {
        1 => Some([255, 0, 0]),
        2 => Some([255, 255, 0]),
        3 => Some([0, 255, 0]),
        4 => Some([0, 255, 255]),
        5 => Some([0, 0, 255]),
        6 => Some([255, 0, 255]),
        8 => Some([128, 128, 128]),
        9 => Some([192, 192, 192]),
        _ => None,
    }
}

struct PreviewGeometry<'a> {
    source: &'a PreviewGeometrySource<'a>,
    frozen_layers: &'a BTreeSet<String>,
    viewport: Option<(&'a str, CadViewportTransform)>,
    model_region: Option<CadViewportRect>,
    include_geometry: bool,
}

struct PreviewBudget {
    geometry_left: usize,
    wipeout_work_left: usize,
    mesh_work_left: usize,
    mesh_triangles_left: usize,
    mesh_batch: Vec<(f64, CadViewportFill)>,
    mesh_capped: bool,
    annotation_attempts_left: usize,
    annotation_exhausted: bool,
    region_label_paths: BTreeSet<(String, Option<u32>, Option<u32>)>,
}

impl PreviewBudget {
    fn new(geometry_left: usize) -> Self {
        Self {
            geometry_left,
            wipeout_work_left: MAX_WIPEOUT_WORK,
            mesh_work_left: MAX_MESH_WORK,
            mesh_triangles_left: MAX_MESH_FILL_TRIANGLES,
            mesh_batch: Vec::new(),
            mesh_capped: false,
            annotation_attempts_left: MAX_ANNOTATION_ATTEMPTS,
            annotation_exhausted: false,
            region_label_paths: BTreeSet::new(),
        }
    }

    fn take_mesh_work(&mut self, amount: usize) -> bool {
        if self.mesh_capped || !take_work(&mut self.mesh_work_left, amount) {
            self.mesh_capped = true;
            return false;
        }
        true
    }

    fn finish_mesh_batch(&mut self, result: &mut CadViewportComposition, viewport: &str) {
        if self.mesh_capped {
            result.warn(
                "preview_mesh_budget",
                "The MESH face preview reached its layout limit. Some faces are omitted.",
                Some(viewport),
                None,
            );
        }
        self.mesh_capped = false;
        self.mesh_batch.sort_by(|(a, _), (b, _)| a.total_cmp(b));
        result.mesh_fills.extend(self.mesh_batch.drain(..).map(|(_, fill)| fill));
    }

    fn take_annotation(&mut self, annotation_count: usize) -> bool {
        if self.annotation_exhausted
            || annotation_count >= MAX_ANNOTATIONS
            || !take_work(&mut self.annotation_attempts_left, 1)
        {
            self.annotation_exhausted = true;
            return false;
        }
        true
    }
}

#[derive(Default)]
struct BlockPath<'a> {
    instances: Vec<&'a str>,
    definitions: Vec<&'a str>,
    attribute_overrides: Vec<Option<BTreeSet<String>>>,
    dimension_picture_depth: usize,
}

impl BlockPath<'_> {
    fn entity(&self, handle: &str) -> String {
        let mut path = self.instances.join("/");
        if !path.is_empty() {
            path.push('/');
        }
        path.push_str(handle);
        path
    }
}

fn valid_source_handle(handle: &str) -> bool {
    !handle.is_empty() && handle.len() <= 16 && handle.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn attribute_tag(geometry: &Value) -> Option<&str> {
    geometry["tag"]
        .as_str()
        .filter(|tag| !tag.is_empty() && tag.len() <= 512)
}

fn table_kind(kind: &str) -> bool {
    matches!(kind, "TABLE" | "ACAD_TABLE")
}

pub(super) fn leader_kind(kind: &str) -> bool {
    matches!(kind, "LEADER" | "MLEADER" | "MULTILEADER")
}

struct AnnotationEntity<'a> {
    handle: &'a str,
    kind: CadViewportAnnotationKind,
    geometry: &'a Value,
}

impl<'a> PreviewGeometry<'a> {
    fn walk(
        &self,
        result: &mut CadViewportComposition,
        budget: &mut PreviewBudget,
        space: &'a CadSpace,
        transform: Transform,
        path: &mut BlockPath<'a>,
        parent_layer: Option<&str>,
    ) -> bool {
        for entity in &space.entities {
            if !take_work(&mut budget.geometry_left, 1) {
                return false;
            }
            if entity.kind == "VIEWPORT"
                || entity.metadata.get("invisible").and_then(Value::as_bool) == Some(true)
            {
                continue;
            }
            let layer = if entity.layer == "0" {
                parent_layer.unwrap_or("0")
            } else {
                &entity.layer
            };
            if self.layer_hidden(layer) {
                continue;
            }
            if self.model_region.is_some()
                && (!valid_source_handle(&entity.handle) || layer.len() > 512)
            {
                continue;
            }
            let viewport_handle = self.viewport.map(|(handle, _)| handle);
            if path.dimension_picture_depth > 0
                && dimension_picture_non_geometry(&entity.kind, &entity.layer)
            {
                continue;
            }
            if entity.kind == "INSERT" {
                match self.insert(entity, path) {
                    Ok((block, placement)) => {
                        path.definitions.push(&block.handle);
                        path.instances.push(&entity.handle);
                        let overrides = if path.dimension_picture_depth == 0 {
                            self.insert_annotations(result, budget, entity, transform, path, layer)
                        } else {
                            None
                        };
                        path.attribute_overrides.push(overrides);
                        let completed = self.walk(
                            result,
                            budget,
                            block,
                            transform.compose(placement),
                            path,
                            Some(layer),
                        );
                        path.instances.pop();
                        path.definitions.pop();
                        path.attribute_overrides.pop();
                        if !completed {
                            return false;
                        }
                    }
                    Err((code, message)) => {
                        result.warn(code, message, viewport_handle, Some(&entity.handle))
                    }
                }
                continue;
            }
            if let Some(kind) = CadViewportAnnotationKind::from_source(&entity.kind) {
                if self.model_region.is_some()
                    && path.instances.is_empty()
                    && matches!(
                        kind,
                        CadViewportAnnotationKind::Attribute
                            | CadViewportAnnotationKind::AttributeDefinition
                    )
                {
                    continue;
                }
                if budget.take_annotation(result.annotations.len())
                    && let Some(geometry) = entity.geometry.as_ref()
                    && let Some(annotation) = self.annotation(
                        AnnotationEntity {
                            handle: &entity.handle,
                            kind,
                            geometry,
                        },
                        transform,
                        path,
                        layer,
                        result.model_insunits,
                    )
                {
                    self.push_annotation(result, budget, annotation);
                }
                if kind == CadViewportAnnotationKind::Dimension
                    && self.include_geometry
                    && !self.walk_dimension_picture(result, budget, entity, transform, path, layer)
                {
                    return false;
                }
                continue;
            }
            if leader_kind(&entity.kind) {
                let geometry = entity.geometry.as_ref().unwrap_or(&Value::Null);
                if let Some(text) = leader_annotation(&entity.kind, geometry)
                    && budget.take_annotation(result.annotations.len())
                    && let Some(annotation) = self.annotation(
                        AnnotationEntity {
                            handle: &entity.handle,
                            kind: CadViewportAnnotationKind::Leader,
                            geometry: text,
                        },
                        transform,
                        path,
                        layer,
                        result.model_insunits,
                    )
                {
                    self.push_annotation(result, budget, annotation);
                }
                if self.include_geometry {
                    if leader_content_unsupported(&entity.kind, geometry) {
                        result.warn(
                            UNSUPPORTED_LEADER_CONTENT,
                            "Some leader content could not be rendered from source data.",
                            viewport_handle,
                            Some(&entity.handle),
                        );
                    }
                    if leader_geometry_partial(&entity.kind, geometry) {
                        result.warn(
                            UNSUPPORTED_LEADER_GEOMETRY,
                            "Some leader branches could not be rendered from source data.",
                            viewport_handle,
                            Some(&entity.handle),
                        );
                    }
                    match leader_arrow_polygons(&entity.kind, geometry) {
                        Ok(polygons) => {
                            for (index, polygon) in polygons.into_iter().enumerate() {
                                let source_path =
                                    format!("{}/A{index:X}", path.entity(&entity.handle));
                                if !self.push_fill(
                                    result,
                                    budget,
                                    entity,
                                    transform,
                                    source_path,
                                    layer,
                                    polygon,
                                ) {
                                    return false;
                                }
                            }
                        }
                        Err(code) => result.warn(
                            code,
                            "Some leader arrowheads could not be rendered from source data.",
                            viewport_handle,
                            Some(&entity.handle),
                        ),
                    }
                }
            }
            if table_kind(&entity.kind) && !budget.annotation_exhausted {
                let Some(geometry) = entity.geometry.as_ref() else {
                    result.warn(
                        "preview_table_text_unsupported",
                        "The CAD table has no supported cell data.",
                        viewport_handle,
                        Some(&entity.handle),
                    );
                    continue;
                };
                let cells = geometry["rowCount"]
                    .as_u64()
                    .unwrap_or_default()
                    .saturating_mul(geometry["columnCount"].as_u64().unwrap_or_default())
                    .clamp(1, 8_192) as usize;
                if !take_work(&mut budget.geometry_left, cells) {
                    return false;
                }
                self.table_annotations(result, budget, entity, transform, path, layer, geometry);
            }
            if !self.include_geometry {
                continue;
            }
            if entity.kind == "WIPEOUT" {
                if self.model_region.is_none() || path.dimension_picture_depth != 0 {
                    result.warn("preview_wipeout_scope_unsupported", "WIPEOUT vector masking is limited to Model Space region previews.", viewport_handle, Some(&entity.handle));
                    continue;
                }
                let geometry = entity.geometry.as_ref().unwrap_or(&Value::Null);
                if geometry["enabled"].as_bool() == Some(false) {
                    continue;
                }
                match ModelWipeout::new(geometry, transform, &mut budget.wipeout_work_left)
                    .and_then(|mask| mask.mask_lower_strokes(result, &mut budget.wipeout_work_left))
                {
                    Ok(()) => result.model_wipeout_count += 1,
                    Err((code, message)) => result.warn(code, message, None, Some(&entity.handle)),
                }
                continue;
            }
            if entity.kind == "IMAGE" {
                if self.viewport.is_some() || self.model_region.is_some() || !path.instances.is_empty() {
                    result.warn("preview_linked_image_placement_unsupported", "Only direct Paper Space IMAGE references are supported.", viewport_handle, Some(&entity.handle));
                } else if entity.geometry.as_ref().and_then(|geometry| geometry["showImage"].as_bool()) != Some(false) {
                    match linked_paper_image(entity, transform) {
                        Ok(image) if result.linked_paper_images.len() < MAX_PAPER_RASTERS => result.linked_paper_images.push(image),
                        Ok(_) => result.warn("preview_linked_image_budget", "The layout exceeds the linked IMAGE count limit.", None, Some(&entity.handle)),
                        Err((code, message)) => result.warn(code, message, None, Some(&entity.handle)),
                    }
                }
                continue;
            }
            if entity.kind == "OLE2FRAME" && self.viewport.is_none() && self.model_region.is_none() {
                if result.paper_rasters.len() < MAX_PAPER_RASTERS {
                    if let Some(raster) = paper_raster(entity, transform) {
                        result.paper_rasters.push(raster);
                        continue;
                    }
                }
                result.warn(
                    "preview_ole_raster_unsupported",
                    "The OLE frame has no supported passive bitmap preview or exceeds the image limit.",
                    None,
                    Some(&entity.handle),
                );
                continue;
            }
            if entity.kind == "SOLID" {
                let polygon = entity.geometry.as_ref().and_then(solid_polygon);
                if let Some(polygon) = polygon {
                    if !self.push_fill(
                        result,
                        budget,
                        entity,
                        transform,
                        path.entity(&entity.handle),
                        layer,
                        polygon,
                    ) {
                        return false;
                    }
                } else {
                    result.warn(
                        "preview_solid_unsupported",
                        "The source SOLID has unsupported planar corners or thickness.",
                        viewport_handle,
                        Some(&entity.handle),
                    );
                }
                continue;
            }
            if entity.kind == "MESH" && self.viewport.is_some() {
                self.push_mesh_faces(result, budget, entity, transform, path, layer);
                continue;
            }
            if self.circular_geometry_is_outside(entity, transform) {
                continue;
            }
            let curve_scale = self
                .viewport
                .map_or(1.0, |(_, view)| view.paper_units_per_model_unit)
                * transform.xy_scale_bound();
            if entity.kind == "HATCH" {
                let geometry = entity.geometry.as_ref().unwrap_or(&Value::Null);
                let strips = solid_hatch(geometry, curve_scale).and_then(|strips| {
                    if result.fills.len().saturating_add(strips.len()) > MAX_FILLS
                        || strips.len().saturating_mul(4) > budget.geometry_left {
                        Err(CurveError::Budget)
                    } else {
                        Ok(strips)
                    }
                });
                match strips {
                    Ok(strips) => {
                        let source_path = path.entity(&entity.handle);
                        for polygon in strips {
                            if !self.push_fill(result, budget, entity, transform, source_path.clone(), layer, polygon) {
                                return false;
                            }
                        }
                    }
                    Err(error) => {
                        let (code, message) = curve_warning("hatch", error);
                        result.warn(code, message, viewport_handle, Some(&entity.handle));
                    }
                }
                continue;
            }
            let segments = match source_segments(entity, curve_scale) {
                Ok(segments) => segments,
                Err((code, message)) => {
                    result.warn(code, message, viewport_handle, Some(&entity.handle));
                    continue;
                }
            };
            if !take_work(&mut budget.geometry_left, segments.len()) {
                return false;
            }
            let source_path = path.entity(&entity.handle);
            let layer_color_rgb = self.preview_color(entity, layer);
            for [start, end] in segments {
                let [start, end] = [transform.point(start), transform.point(end)];
                let Some([start, end]) = self.preview_segment(result, entity, start, end) else {
                    continue;
                };
                if result.segments.len() + result.paper_segments.len() >= MAX_SEGMENTS {
                    return false;
                }
                result.circular_geometry_tessellated |=
                    matches!(entity.kind.as_str(), "ARC" | "CIRCLE");
                if let Some(viewport_handle) = viewport_handle {
                    result.segments.push(CadViewportSegment {
                        start,
                        end,
                        viewport_handle: viewport_handle.to_owned(),
                        source_handle: entity.handle.clone(),
                        source_layer: layer.to_owned(),
                        layer_color_rgb,
                        source_path: source_path.clone(),
                    });
                } else {
                    result.paper_segments.push(CadPaperSegment {
                        start,
                        end,
                        source_handle: entity.handle.clone(),
                        source_layer: layer.to_owned(),
                        layer_color_rgb,
                        source_path: source_path.clone(),
                    });
                }
            }
        }
        true
    }

    fn walk_dimension_picture(
        &self,
        result: &mut CadViewportComposition,
        budget: &mut PreviewBudget,
        dimension: &'a CadEntity,
        transform: Transform,
        path: &mut BlockPath<'a>,
        layer: &str,
    ) -> bool {
        let block = dimension
            .geometry
            .as_ref()
            .and_then(|geometry| dimension_picture(&self.source.blocks, geometry));
        let Some(block) = block.filter(|block| {
            path.definitions.len() < MAX_INSERT_DEPTH
                && !path.definitions.contains(&block.handle.as_str())
        }) else {
            result.warn(
                "preview_dimension_picture_unsupported",
                "The dimension has no supported, resolved local picture block.",
                self.viewport.map(|(handle, _)| handle),
                Some(&dimension.handle),
            );
            return true;
        };
        path.definitions.push(&block.handle);
        path.instances.push(&dimension.handle);
        path.dimension_picture_depth += 1;
        // A zero-base *D picture already stores its coordinates in the dimension's containing space.
        let completed = self.walk(result, budget, block, transform, path, Some(layer));
        path.dimension_picture_depth -= 1;
        path.instances.pop();
        path.definitions.pop();
        completed
    }

    fn push_fill(
        &self,
        result: &mut CadViewportComposition,
        budget: &mut PreviewBudget,
        entity: &CadEntity,
        transform: Transform,
        source_path: String,
        layer: &str,
        polygon: Vec<[f64; 3]>,
    ) -> bool {
        if !take_work(&mut budget.geometry_left, polygon.len()) {
            return false;
        }
        let vertices: Vec<_> = polygon.into_iter().map(|p| transform.point(p)).collect();
        let Some((points, _)) = self.clip_fill(vertices) else {
            result.warn(
                "preview_coordinate_out_of_bounds",
                "A transformed fill coordinate exceeds the preview numeric range.",
                self.viewport.map(|(handle, _)| handle),
                Some(&entity.handle),
            );
            return true;
        };
        if !visible_polygon(&points) {
            return true;
        }
        if result.fills.len() >= MAX_FILLS {
            return false;
        }
        result.fills.push(CadViewportFill {
            paper_points: points,
            source_handle: entity.handle.clone(),
            source_layer: layer.to_owned(),
            source_path,
            viewport_handle: self.viewport.map(|(handle, _)| handle.to_owned()),
            layer_color_rgb: None,
        });
        true
    }

    fn clip_fill(&self, vertices: Vec<[f64; 3]>) -> Option<(Vec<[f64; 2]>, f64)> {
        if !vertices.iter().copied().all(bounded) {
            return None;
        }
        let (mut points, depth) = match self.viewport {
            Some((_, view)) => {
                let vertices = view.clip_depth_polygon(vertices);
                let average_z = vertices.iter().map(|p| p[2]).sum::<f64>() / vertices.len().max(1) as f64;
                let projected = vertices.into_iter()
                    .map(|point| view.project(CadModelPoint(point)).map(|p| p.0))
                    .collect::<Option<Vec<_>>>()?;
                (projected, average_z)
            }
            None => (vertices.into_iter().map(xy).collect(), 0.0),
        };
        if let Some(bounds) = self.viewport.map(|(_, view)| view.paper_bounds).or(self.model_region) {
            points = clip_polygon(points, bounds);
        }
        Some((points, depth))
    }

    fn push_mesh_faces(
        &self,
        result: &mut CadViewportComposition,
        budget: &mut PreviewBudget,
        entity: &CadEntity,
        transform: Transform,
        path: &BlockPath<'_>,
        layer: &str,
    ) {
        let Some((viewport, view)) = self.viewport else { return };
        let geometry = entity.geometry.as_ref().unwrap_or(&Value::Null);
        let (Some(vertices), Some(faces)) = (geometry["vertices"].as_array(), geometry["faces"].as_array()) else {
            result.warn("preview_mesh_geometry_unsupported", "The MESH has no indexed source face data.", Some(viewport), Some(&entity.handle));
            return;
        };
        if geometry["subdivisionLevel"].as_u64().unwrap_or(0) != 0 {
            result.warn("preview_mesh_subdivision_unsupported", "Subdivided MESH surfaces are not supported in the sheet preview.", Some(viewport), Some(&entity.handle));
            return;
        }
        if vertices.len() > MAX_MESH_COLLECTION || faces.len() > MAX_MESH_COLLECTION {
            result.warn("preview_mesh_entity_budget", "A MESH exceeds the indexed face preview limit.", Some(viewport), Some(&entity.handle));
            return;
        }
        if !budget.take_mesh_work(vertices.len() + faces.len()) {
            return;
        }
        let Some(vertices) = vertices.iter()
            .map(|value| point(value).map(|point| transform.point(point)).filter(|point| bounded(*point)))
            .collect::<Option<Vec<_>>>() else {
            result.warn("preview_mesh_geometry_unsupported", "A MESH vertex lies outside the supported numeric range.", Some(viewport), Some(&entity.handle));
            return;
        };
        if view.depth_planes().any(|(plane, above)| vertices.iter().all(|p| !inside_depth(p[2], plane, above))) {
            return;
        }
        let color = self.preview_color(entity, layer);
        let path = path.entity(&entity.handle);
        for (index, face) in faces.iter().enumerate() {
            let Some(triangles) = indexed_face_triangles(face, &vertices) else {
                result.warn("preview_mesh_face_unsupported", "The MESH has an invalid triangle or quadrilateral index list.", Some(viewport), Some(&entity.handle));
                continue;
            };
            for triangle in triangles.into_iter().flatten() {
                if !budget.take_mesh_work(triangle.len()) {
                    return;
                }
                let Some((points, depth)) = self.clip_fill(triangle.to_vec()) else { continue };
                if !visible_polygon(&points) {
                    continue;
                }
                if !take_work(&mut budget.mesh_triangles_left, points.len() - 2) {
                    budget.mesh_capped = true;
                    return;
                }
                budget.mesh_batch.push((depth, CadViewportFill {
                    paper_points: points,
                    source_handle: entity.handle.clone(),
                    source_layer: layer.to_owned(),
                    source_path: format!("{path}/F{index:X}"),
                    viewport_handle: Some(viewport.to_owned()),
                    layer_color_rgb: color,
                }));
            }
        }
    }

    fn preview_color(&self, entity: &CadEntity, layer: &str) -> Option<[u8; 3]> {
        match entity.metadata.get("color") {
            Some(color) if color["trueColor"].is_array()
                || color["index"].as_u64().is_some_and(|index| (1..=255).contains(&index)) =>
            {
                preview_layer_color(color)
            }
            _ => self.source.layer_colors.get(&layer.to_ascii_uppercase()).copied(),
        }
    }

    fn layer_hidden(&self, layer: &str) -> bool {
        let key = layer.to_ascii_uppercase();
        self.source.hidden_layers.contains(&key) || self.frozen_layers.contains(&key)
    }

    fn push_annotation(
        &self,
        result: &mut CadViewportComposition,
        budget: &mut PreviewBudget,
        annotation: CadViewportAnnotation,
    ) {
        if self.model_region.is_some()
            && !budget.region_label_paths.insert((
                annotation.source_path.to_ascii_uppercase(),
                annotation.table_row,
                annotation.table_column,
            ))
        {
            result.warn(
                "model_region_duplicate_annotation",
                "Repeated annotation paths in the source were omitted.",
                None,
                Some(&annotation.source_handle),
            );
            return;
        }
        result.annotations.push(annotation);
    }

    fn table_annotations(
        &self,
        result: &mut CadViewportComposition,
        budget: &mut PreviewBudget,
        entity: &CadEntity,
        transform: Transform,
        path: &BlockPath<'a>,
        layer: &str,
        geometry: &Value,
    ) {
        match table_labels(geometry) {
            Ok(cells) => {
                for cell in cells {
                    if !budget.take_annotation(result.annotations.len()) {
                        break;
                    }
                    if let Some(mut annotation) = self.annotation(
                        AnnotationEntity {
                            handle: &entity.handle,
                            kind: CadViewportAnnotationKind::TableCell,
                            geometry: &cell.geometry,
                        },
                        transform,
                        path,
                        layer,
                        result.model_insunits,
                    ) {
                        annotation.table_row = Some(cell.row);
                        annotation.table_column = Some(cell.column);
                        let corners = cell.bounds.map(|p| {
                            let placed = transform.point(p);
                            match self.viewport {
                                Some((_, view)) => view.project(CadModelPoint(placed)).map(|p| p.0),
                                None => bounded(placed).then(|| xy(placed)),
                            }
                        });
                        if let [Some(a), Some(b), Some(c), Some(d)] = corners {
                            let corners = [a, b, c, d];
                            let min = std::array::from_fn(|axis| corners.iter().map(|p| p[axis]).fold(f64::INFINITY, f64::min));
                            let max = std::array::from_fn(|axis| corners.iter().map(|p| p[axis]).fold(f64::NEG_INFINITY, f64::max));
                            let tolerance = 1.0e-8 * (max[0] - min[0]).max(max[1] - min[1]);
                            if (0..2).all(|i| min[i] < max[i]) && corners.iter().all(|p| {
                                (0..2).all(|i| (p[i] - min[i]).abs() <= tolerance || (p[i] - max[i]).abs() <= tolerance)
                            }) {
                                annotation.paper_cell_bounds = Some(CadViewportRect { min, max });
                            }
                        }
                        self.push_annotation(result, budget, annotation);
                    }
                }
            }
            Err(code) => result.warn(
                "preview_table_text_unsupported",
                code,
                self.viewport.map(|(handle, _)| handle),
                Some(&entity.handle),
            ),
        }
    }

    fn insert_annotations(
        &self,
        result: &mut CadViewportComposition,
        budget: &mut PreviewBudget,
        insert: &CadEntity,
        parent_placement: Transform,
        path: &BlockPath<'a>,
        insert_layer: &str,
    ) -> Option<BTreeSet<String>> {
        let mut overrides = BTreeSet::new();
        let Some(attributes) = insert
            .geometry
            .as_ref()
            .and_then(|g| g["attributes"].as_array())
        else {
            return Some(overrides);
        };
        for attribute in attributes {
            if !budget.take_annotation(result.annotations.len()) {
                return None;
            }
            if attribute["kind"].as_str() != Some("ATTRIB") {
                continue;
            }
            let geometry = &attribute["geometry"];
            if let Some(tag) = attribute_tag(geometry) {
                // An explicit instance value owns the tag even when invisible or blank.
                overrides.insert(tag.to_ascii_uppercase());
            }
            let Some(handle) = attribute["handle"].as_str() else {
                continue;
            };
            if attribute["invisible"].as_bool() == Some(true)
                || (self.model_region.is_some() && !valid_source_handle(handle))
            {
                continue;
            }
            let layer = attribute["layer"]
                .as_str()
                .filter(|layer| *layer != "0")
                .unwrap_or(insert_layer);
            if self.layer_hidden(layer) || (self.model_region.is_some() && layer.len() > 512) {
                continue;
            }
            // An attached ATTRIB is stored in its containing space's coordinates.
            // Apply the ancestors' placement; the immediate INSERT is only provenance.
            if let Some(annotation) = self.annotation(
                AnnotationEntity {
                    handle,
                    kind: CadViewportAnnotationKind::Attribute,
                    geometry,
                },
                parent_placement,
                path,
                layer,
                result.model_insunits,
            ) {
                self.push_annotation(result, budget, annotation);
            }
        }
        Some(overrides)
    }

    fn annotation(
        &self,
        source: AnnotationEntity<'_>,
        placement: Transform,
        path: &BlockPath<'a>,
        layer: &str,
        model_insunits: u16,
    ) -> Option<CadViewportAnnotation> {
        use CadViewportAnnotationKind::{
            Attribute, AttributeDefinition, Dimension, Leader, MText, TableCell,
        };
        use CadViewportAnnotationLimitation as Limitation;
        let geometry = source.geometry;
        let mut source_tag = None;
        if matches!(source.kind, Attribute | AttributeDefinition) {
            source_tag = attribute_tag(geometry);
            let flags = geometry["flags"].as_u64().unwrap_or_default();
            if flags & 1 != 0
                || (source.kind == AttributeDefinition
                    && !path.instances.is_empty()
                    && (flags & 2 == 0
                        || path.attribute_overrides.last().is_some_and(|overrides| {
                            overrides.as_ref().is_none_or(|overrides| {
                                source_tag.is_some_and(|tag| {
                                    overrides.contains(&tag.to_ascii_uppercase())
                                })
                            })
                        })))
            {
                return None;
            }
        }
        if !point(&geometry["normal"]).is_some_and(positive_z) {
            return None;
        }
        let multiline_attribute = matches!(source.kind, Attribute | AttributeDefinition)
            && geometry["multiline"].is_object();
        let text_geometry = if multiline_attribute {
            &geometry["multiline"]
        } else {
            geometry
        };
        if !point(&text_geometry["normal"]).is_some_and(positive_z) {
            return None;
        }
        let multiline = matches!(source.kind, MText | TableCell | Leader) || multiline_attribute;
        let (anchor, mut alignment) = if source.kind == Dimension {
            (
                point(&geometry["points"]["textMiddlePoint"])?,
                mtext_alignment(5),
            )
        } else {
            text_anchor(text_geometry, multiline)?
        };
        let placed = placement.point(anchor);
        let paper_anchor = if let Some((_, view)) = self.viewport {
            if !view.contains_depth(placed[2]) {
                return None;
            }
            let paper = view.project(CadModelPoint(placed))?.0;
            if (0..2).any(|axis| {
                paper[axis] < view.paper_bounds.min[axis]
                    || paper[axis] > view.paper_bounds.max[axis]
            }) {
                return None;
            }
            paper
        } else {
            if !bounded(placed)
                || self
                    .model_region
                    .is_some_and(|region| !region.contains(xy(placed)))
            {
                return None;
            }
            xy(placed)
        };
        let mut limitations = vec![Limitation::FontAndLayoutApproximate];
        if self.viewport.is_some() {
            limitations.push(Limitation::ViewportAnchorClipOnly);
        }
        let raw = text_geometry["text"].as_str();
        let raw_text = raw.and_then(bounded_annotation_text).map(str::to_owned);
        if raw.is_some() && raw_text.is_none() {
            limitations.push(Limitation::TextBudget);
        }
        let mut display_text_source_handle = None;
        let mut dimension_text = None;
        let mut dimension_picture_handle = None;
        let mut measurement = None;
        let mut height = positive(&text_geometry["height"]);
        let mut rotation = number(&text_geometry["rotation"]);
        let mut font = annotation_font(text_geometry, "style", "styleHandle");
        let display_text = if source.kind == Dimension {
            use CadViewportDimensionText::{
                Generated, LiteralOverride, Suppressed, TemplatedOverride,
            };
            dimension_picture_handle = geometry["blockHandle"]
                .as_str()
                .filter(|handle| valid_source_handle(handle))
                .map(str::to_owned);
            if dimension_picture(&self.source.blocks, geometry).is_none() {
                limitations.push(Limitation::DimensionPictureOmitted);
            }
            let mode = match raw {
                None | Some("" | "<>") => Generated,
                Some(" ") => Suppressed,
                Some(text)
                    if bounded_annotation_text(text).is_some_and(|text| text.contains("<>")) =>
                {
                    TemplatedOverride
                }
                Some(_) => LiteralOverride,
            };
            dimension_text = Some(mode);
            measurement = dimension_measurement(
                geometry,
                (self.viewport.is_some() || self.model_region.is_some()).then_some(model_insunits),
            );
            font = annotation_font(&geometry["styleSettings"], "textStyle", "textStyleHandle");
            height = None;
            rotation = None;
            let literal = if mode == LiteralOverride {
                preview_annotation_text(raw_text.as_deref(), true, &mut limitations)
            } else {
                None
            };
            if mode == Suppressed {
                None
            } else if let Some(label) = self.dimension_label(geometry, anchor, layer) {
                let geometry = label.geometry.as_ref()?;
                let is_mtext = label.kind == "MTEXT";
                let stored = preview_annotation_text(
                    geometry["text"].as_str().and_then(bounded_annotation_text),
                    is_mtext,
                    &mut limitations,
                );
                if literal.is_some() && stored.is_some() && literal != stored {
                    limitations.push(Limitation::DimensionTextConflict);
                    None
                } else if stored.is_some() {
                    display_text_source_handle = Some(label.handle.clone());
                    (_, alignment) = text_anchor(geometry, is_mtext)?;
                    height = positive(&geometry["height"]);
                    rotation = number(&geometry["rotation"]);
                    font = annotation_font(geometry, "style", "styleHandle");
                    stored
                } else {
                    literal
                }
            } else {
                literal
            }
        } else if source.kind == TableCell {
            text_geometry["plainText"].as_str().and_then(bounded_annotation_text)
                .filter(|text| !text.trim().is_empty() && text.chars().all(|c| !c.is_control() || matches!(c, '\n' | '\t')))
                .map(str::to_owned)
                .or_else(|| preview_annotation_text(raw_text.as_deref(), multiline, &mut limitations))
        } else {
            preview_annotation_text(raw_text.as_deref(), multiline, &mut limitations)
        };
        if display_text.is_none() && dimension_text != Some(CadViewportDimensionText::Suppressed) {
            limitations.push(Limitation::DisplayTextUnavailable);
        }
        if raw_text.as_deref().is_some_and(has_decoding_replacement)
            || display_text
                .as_deref()
                .is_some_and(has_decoding_replacement)
        {
            limitations.push(Limitation::DecodingReplacement);
        }
        let (paper_height, paper_rotation_radians) =
            self.annotation_metrics(placement, height, rotation, &mut limitations);
        Some(CadViewportAnnotation {
            kind: source.kind,
            source_handle: source.handle.to_owned(),
            source_layer: layer.to_owned(),
            source_path: path.entity(source.handle),
            attribute_tag: source_tag.map(str::to_owned),
            table_row: None,
            table_column: None,
            paper_cell_bounds: None,
            viewport_handle: self.viewport.map(|(handle, _)| handle.to_owned()),
            paper_anchor,
            paper_height,
            paper_rotation_radians,
            alignment,
            raw_text: text_geometry["rawCellText"]
                .as_str()
                .and_then(bounded_annotation_text)
                .map(str::to_owned)
                .or(raw_text),
            attribute_legacy_text: multiline_attribute
                .then(|| geometry["text"].as_str())
                .flatten()
                .and_then(bounded_annotation_text)
                .map(str::to_owned),
            display_text,
            display_text_source_handle,
            dimension_text,
            dimension_picture_handle,
            measurement,
            font,
            limitations,
        })
    }

    fn dimension_label(
        &self,
        geometry: &Value,
        anchor: [f64; 3],
        dimension_layer: &str,
    ) -> Option<&CadEntity> {
        let block = dimension_picture(&self.source.blocks, geometry)?;
        // Only a single visible text entity in a dimension's own anonymous picture
        // is a reliable source for its stored label. Verify its anchor separately.
        let mut labels = block.entities.iter().filter(|entity| {
            matches!(entity.kind.as_str(), "TEXT" | "MTEXT")
                && entity.metadata.get("invisible").and_then(Value::as_bool) != Some(true)
                && !self.layer_hidden(if entity.layer == "0" {
                    dimension_layer
                } else {
                    &entity.layer
                })
        });
        let label = labels.next()?;
        if labels.next().is_some() {
            return None;
        }
        let label_geometry = label.geometry.as_ref()?;
        if !point(&label_geometry["normal"]).is_some_and(positive_z) {
            return None;
        }
        let (label_anchor, _) = text_anchor(label_geometry, label.kind == "MTEXT")?;
        let same_anchor = (0..3).all(|axis| {
            let scale = label_anchor[axis].abs().max(anchor[axis].abs());
            (label_anchor[axis] - anchor[axis]).abs() <= 1e-7 + 64.0 * f64::EPSILON * scale
        });
        same_anchor.then_some(label)
    }

    fn annotation_metrics(
        &self,
        placement: Transform,
        height: Option<f64>,
        rotation: Option<f64>,
        limitations: &mut Vec<CadViewportAnnotationLimitation>,
    ) -> (Option<f64>, Option<f64>) {
        let Some(rotation) = rotation else {
            return (None, None);
        };
        let (sin, cos) = rotation.sin_cos();
        let [bx, by] = placement.vector(cos, sin);
        let [ux, uy] = placement.vector(-sin, cos);
        let baseline = bx.hypot(by);
        let upward = ux.hypot(uy);
        if !baseline.is_finite() || !upward.is_finite() || baseline == 0.0 || upward == 0.0 {
            return (None, None);
        }
        let [bx, by] = [bx / baseline, by / baseline];
        let [ux, uy] = [ux / upward, uy / upward];
        if (baseline - upward).abs() > 1e-6 * baseline.max(upward)
            || (bx * ux + by * uy).abs() > 1e-6
            || bx * uy - by * ux <= 0.0
        {
            limitations.push(CadViewportAnnotationLimitation::AffineTextApproximate);
        }
        let scale = self
            .viewport
            .map_or(1.0, |(_, view)| view.paper_units_per_model_unit);
        let twist = self.viewport.map_or(0.0, |(_, view)| view.twist_angle);
        (
            height
                .map(|height| height * upward * scale)
                .filter(|height| *height > 0.0 && *height <= MAX_COORDINATE),
            Some((by.atan2(bx) + twist.rem_euclid(TAU)).rem_euclid(TAU)),
        )
    }

    fn circular_geometry_is_outside(&self, entity: &CadEntity, placement: Transform) -> bool {
        if self.viewport.is_none() && self.model_region.is_none() {
            return false;
        }
        if !matches!(entity.kind.as_str(), "ARC" | "CIRCLE") {
            return false;
        }
        let Some(geometry) = &entity.geometry else {
            return false;
        };
        if !point(&geometry["normal"]).is_some_and(positive_z) {
            return false;
        }
        let Some(([x, y, z], radius)) =
            point(&geometry["center"]).zip(positive(&geometry["radius"]))
        else {
            return false;
        };
        // The affine image of this square encloses the entire circular curve.
        let corners = [
            [x - radius, y - radius, z],
            [x - radius, y + radius, z],
            [x + radius, y - radius, z],
            [x + radius, y + radius, z],
        ];
        let (bounds, points) = if let Some((_, view)) = self.viewport {
            (
                view.paper_bounds,
                corners.map(|corner| {
                    view.project(CadModelPoint(placement.point(corner)))
                        .map(|p| p.0)
                }),
            )
        } else if let Some(region) = self.model_region {
            (
                region,
                corners.map(|corner| {
                    let placed = placement.point(corner);
                    bounded(placed).then(|| xy(placed))
                }),
            )
        } else {
            return false;
        };
        let [Some(a), Some(b), Some(c), Some(d)] = points else {
            return false;
        };
        let points = [a, b, c, d];
        (0..2).any(|axis| {
            points.iter().all(|p| p[axis] < bounds.min[axis])
                || points.iter().all(|p| p[axis] > bounds.max[axis])
        })
    }

    fn insert(
        &self,
        entity: &CadEntity,
        path: &BlockPath<'a>,
    ) -> Result<(&'a CadSpace, Transform), (&'static str, &'static str)> {
        let unresolved = (
            "preview_insert_unresolved",
            "The INSERT has no resolved local block definition.",
        );
        let geometry = entity.geometry.as_ref().ok_or(unresolved)?;
        let block_handle = geometry["blockHandle"].as_str().ok_or(unresolved)?;
        let block = self
            .source
            .blocks
            .get(&block_handle.to_ascii_uppercase())
            .copied()
            .ok_or(unresolved)?;
        if is_external(block) {
            return Err((
                "preview_insert_external",
                "External references are omitted from the preview.",
            ));
        }
        if path.definitions.len() == MAX_INSERT_DEPTH
            || path.definitions.contains(&block.handle.as_str())
        {
            return Err((
                "preview_insert_depth",
                "A cyclic or deeply nested INSERT was omitted.",
            ));
        }
        if geometry["hasSpatialFilter"].as_bool() == Some(true)
            || self
                .source
                .clipped_inserts
                .contains(&entity.handle.to_ascii_uppercase())
        {
            return Err((
                "preview_insert_clipping",
                "The preview omits INSERT instances with a spatial clipping filter.",
            ));
        }
        if block.metadata.get("dynamic").and_then(Value::as_bool) == Some(true)
            && !crate::dynamic_visibility::is_materialized_dynamic_variant(block)
        {
            return Err((
                "preview_insert_dynamic",
                "The preview omits dynamic block instances.",
            ));
        }
        let placement = Transform::insert(geometry, block.base_point).ok_or((
            "preview_insert_placement_unsupported",
            "The preview requires a planar, single-instance INSERT with valid scales and placement.",
        ))?;
        Ok((block, placement))
    }

    fn preview_segment(
        &self,
        result: &mut CadViewportComposition,
        entity: &CadEntity,
        start: [f64; 3],
        end: [f64; 3],
    ) -> Option<[[f64; 2]; 2]> {
        let [start, end] = if let Some((_, view)) = self.viewport {
            if bounded(start) && bounded(end) {
                view.clip_depth_segment(start, end)?
            } else {
                [start, end]
            }
        } else {
            [start, end]
        };
        let (start, end) = match self.viewport {
            Some((_, view)) => view
                .project(CadModelPoint(start))
                .zip(view.project(CadModelPoint(end)))
                .map(|(CadPaperPoint(start), CadPaperPoint(end))| (start, end)),
            None => (bounded(start) && bounded(end)).then(|| (xy(start), xy(end))),
        }
        .or_else(|| {
            result.warn(
                "preview_coordinate_out_of_bounds",
                "A transformed coordinate exceeds the preview numeric range.",
                self.viewport.map(|(handle, _)| handle),
                Some(&entity.handle),
            );
            None
        })?;
        match self.viewport {
            Some((_, view)) => view.paper_bounds.clip_segment(start, end),
            None => match self.model_region {
                Some(region) => region.clip_segment(start, end),
                None => (start != end).then_some([start, end]),
            },
        }
    }
}
fn wipeout_count_is_zero(count: &usize) -> bool {
    *count == 0
}

type WipeoutError = (&'static str, &'static str);
const INVALID_WIPEOUT: WipeoutError = (
    "preview_wipeout_invalid_boundary",
    "WIPEOUT requires a finite, simple polygon in the preview XY plane.",
);
const WIPEOUT_BUDGET: WipeoutError = (
    "preview_wipeout_budget",
    "WIPEOUT exceeds the vector clipping budget. Its covered strokes were left intact.",
);

struct ModelWipeout {
    origin: [f64; 2],
    extent: [f64; 2],
    scale: f64,
    vertices: Vec<[f64; 2]>,
}

impl ModelWipeout {
    fn new(geometry: &Value, transform: Transform, work_left: &mut usize) -> Result<Self, WipeoutError> {
        let boundary = geometry["boundary"].as_array().ok_or(INVALID_WIPEOUT)?;
        if geometry["enabled"].as_bool() != Some(true) || boundary.len() < 3 {
            return Err(INVALID_WIPEOUT);
        }
        if boundary.len() > MAX_WIPEOUT_BOUNDARY || !take_work(work_left, boundary.len().pow(2)) {
            return Err(WIPEOUT_BUDGET);
        }
        let mut world = boundary.iter().map(|vertex| {
            point(vertex).map(|vertex| transform.point(vertex)).filter(|vertex| bounded(*vertex))
        }).collect::<Option<Vec<_>>>().ok_or(INVALID_WIPEOUT)?;
        debug_assert!(world.len() >= 3);
        if world.first() == world.last() {
            world.pop();
        }
        if world.len() < 3 {
            return Err(INVALID_WIPEOUT);
        }
        let mut origin = xy(world[0]);
        let mut extent = origin;
        for vertex in &world[1..] {
            for axis in 0..2 {
                origin[axis] = origin[axis].min(vertex[axis]);
                extent[axis] = extent[axis].max(vertex[axis]);
            }
        }
        let scale = (extent[0] - origin[0]).max(extent[1] - origin[1]);
        if scale <= 0.0 || world.iter().any(|vertex| (vertex[2] - world[0][2]).abs() > WIPEOUT_EPSILON * scale) {
            return Err(INVALID_WIPEOUT);
        }
        let mut mask = Self { origin, extent, scale, vertices: Vec::with_capacity(world.len()) };
        mask.vertices = world.into_iter().map(|vertex| mask.normalized(xy(vertex))).collect();
        if !mask.is_simple() {
            return Err(INVALID_WIPEOUT);
        }
        Ok(mask)
    }

    fn normalized(&self, [x, y]: [f64; 2]) -> [f64; 2] {
        [(x - self.origin[0]) / self.scale, (y - self.origin[1]) / self.scale]
    }

    fn edges(&self) -> impl Iterator<Item = ([f64; 2], [f64; 2])> + '_ {
        self.vertices.iter().copied().zip(self.vertices.iter().copied().cycle().skip(1))
    }

    fn is_simple(&self) -> bool {
        let edges: Vec<_> = self.edges().collect();
        let twice_area: f64 = edges.iter().map(|&(a, b)| cross2(a, b)).sum();
        if twice_area.abs() <= WIPEOUT_EPSILON {
            return false;
        }
        for (index, &(a, b)) in edges.iter().enumerate() {
            let span = subtract2(b, a);
            if span[0].hypot(span[1]) <= WIPEOUT_EPSILON {
                return false;
            }
            let next = edges[(index + 1) % edges.len()].1;
            if (on_wipeout_edge(next, a, b) || on_wipeout_edge(a, b, next)) && next != b {
                return false;
            }
            for (other_index, &(c, d)) in edges.iter().enumerate().skip(index + 2) {
                if index == 0 && other_index == edges.len() - 1 {
                    continue;
                }
                if wipeout_edges_touch(a, b, c, d) {
                    return false;
                }
            }
        }
        true
    }

    fn contains(&self, p: [f64; 2]) -> bool {
        let mut inside = false;
        for (a, b) in self.edges() {
            if on_wipeout_edge(p, a, b) {
                return true;
            }
            if (a[1] > p[1]) != (b[1] > p[1]) {
                let x = a[0] + (p[1] - a[1]) * (b[0] - a[0]) / (b[1] - a[1]);
                if p[0] < x {
                    inside = !inside;
                }
            }
        }
        inside
    }

    fn outside_intervals(&self, [start, end]: [[f64; 2]; 2]) -> Option<Vec<[f64; 2]>> {
        let [a, b] = [self.normalized(start), self.normalized(end)];
        let vector = subtract2(b, a);
        let length = vector[0].hypot(vector[1]);
        if length == 0.0 || !length.is_finite() {
            return None;
        }
        let direction = [vector[0] / length, vector[1] / length];
        let along = |[x, y]: [f64; 2]| x * direction[0] + y * direction[1];
        let mut cuts = vec![0.0, 1.0];
        for (c, d) in self.edges() {
            let edge = subtract2(d, c);
            let to_c = subtract2(c, a);
            let normal_c = cross2(to_c, direction);
            let denominator = cross2(direction, edge);
            if denominator.abs() <= WIPEOUT_EPSILON {
                if normal_c.abs() <= WIPEOUT_EPSILON {
                    for point in [c, d] {
                        cuts.push((along(subtract2(point, a)) / length).clamp(0.0, 1.0));
                    }
                }
            } else {
                let at_edge = normal_c / denominator;
                if (-WIPEOUT_EPSILON..=1.0 + WIPEOUT_EPSILON).contains(&at_edge) {
                    cuts.push((cross2(to_c, edge) / denominator / length).clamp(0.0, 1.0));
                }
            }
        }
        cuts.sort_by(f64::total_cmp);
        cuts.dedup();
        let mut intervals: Vec<[f64; 2]> = Vec::new();
        for cut in cuts.windows(2) {
            let [t0, t1] = [cut[0], cut[1]];
            if self.contains(interpolate2(a, b, t0 + (t1 - t0) * 0.5)) {
                continue;
            }
            if let Some(previous) = intervals.last_mut().filter(|previous| previous[1] == t0) {
                previous[1] = t1;
            } else {
                intervals.push([t0, t1]);
            }
        }
        Some(intervals)
    }

    fn mask_lower_strokes(&self, result: &mut CadViewportComposition, work_left: &mut usize) -> Result<(), WipeoutError> {
        let mut replacements = Vec::new();
        let mut final_count = result.paper_segments.len();
        if !take_work(work_left, final_count) {
            return Err(WIPEOUT_BUDGET);
        }
        for (index, segment) in result.paper_segments.iter().enumerate() {
            if (0..2).any(|axis| {
                segment.start[axis].max(segment.end[axis]) < self.origin[axis]
                    || segment.start[axis].min(segment.end[axis]) > self.extent[axis]
            }) {
                continue;
            }
            if !take_work(work_left, self.vertices.len().pow(2)) {
                return Err(WIPEOUT_BUDGET);
            }
            let Some(intervals) = self.outside_intervals([segment.start, segment.end]) else {
                return Err(INVALID_WIPEOUT);
            };
            if intervals.as_slice() == [[0.0, 1.0]] {
                continue;
            }
            final_count = final_count - 1 + intervals.len();
            if final_count > MAX_SEGMENTS {
                return Err(WIPEOUT_BUDGET);
            }
            replacements.push((index, intervals));
        }
        if replacements.is_empty() {
            return Ok(());
        }
        let mut replacements = replacements.into_iter().peekable();
        let earlier = std::mem::replace(&mut result.paper_segments, Vec::with_capacity(final_count));
        for (index, segment) in earlier.into_iter().enumerate() {
            if let Some((_, intervals)) = replacements.next_if(|&(next, _)| next == index) {
                for [t0, t1] in intervals {
                    let start = interpolate2(segment.start, segment.end, t0);
                    let end = interpolate2(segment.start, segment.end, t1);
                    if start != end {
                        result.paper_segments.push(CadPaperSegment { start, end, ..segment.clone() });
                    }
                }
            } else {
                result.paper_segments.push(segment);
            }
        }
        Ok(())
    }
}

fn subtract2(a: [f64; 2], b: [f64; 2]) -> [f64; 2] {
    [a[0] - b[0], a[1] - b[1]]
}

fn interpolate2(a: [f64; 2], b: [f64; 2], t: f64) -> [f64; 2] {
    [a[0] * (1.0 - t) + b[0] * t, a[1] * (1.0 - t) + b[1] * t]
}

fn cross2(a: [f64; 2], b: [f64; 2]) -> f64 {
    a[0] * b[1] - a[1] * b[0]
}

fn on_wipeout_edge(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> bool {
    cross2(subtract2(b, a), subtract2(p, a)).abs() <= WIPEOUT_EPSILON
        && (0..2).all(|axis| {
            a[axis].min(b[axis]) - WIPEOUT_EPSILON <= p[axis]
                && p[axis] <= a[axis].max(b[axis]) + WIPEOUT_EPSILON
        })
}

fn wipeout_edges_touch(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> bool {
    let orientation = |p, q, r| cross2(subtract2(q, p), subtract2(r, p));
    let opposite = |x, y| {
        (x > WIPEOUT_EPSILON && y < -WIPEOUT_EPSILON) || (y > WIPEOUT_EPSILON && x < -WIPEOUT_EPSILON)
    };
    (opposite(orientation(a, b, c), orientation(a, b, d))
        && opposite(orientation(c, d, a), orientation(c, d, b)))
        || on_wipeout_edge(a, c, d)
        || on_wipeout_edge(b, c, d)
        || on_wipeout_edge(c, a, b)
        || on_wipeout_edge(d, a, b)
}

fn source_segments(
    entity: &CadEntity,
    curve_scale: f64,
) -> Result<Vec<[[f64; 3]; 2]>, (&'static str, &'static str)> {
    if leader_kind(&entity.kind) {
        let geometry = entity.geometry.as_ref().unwrap_or(&Value::Null);
        return leader_segments(&entity.kind, geometry).map_err(|code| {
            (
                code,
                "The source leader path has no supported planar geometry.",
            )
        });
    }
    if table_kind(&entity.kind) {
        let geometry = entity.geometry.as_ref().unwrap_or(&Value::Null);
        return table_segments(geometry)
            .map_err(|code| ("preview_table_geometry_unsupported", code));
    }
    if entity.kind == "SPLINE" {
        return spline_segments(entity.geometry.as_ref().unwrap_or(&Value::Null), curve_scale)
            .map_err(|error| curve_warning("spline", error));
    }
    let unsupported = (
        "preview_entity_type_unsupported",
        "The source entity type is outside the supported preview geometry.",
    );
    if !matches!(
        entity.kind.as_str(),
        "LINE" | "LWPOLYLINE" | "POLYLINE" | "ARC" | "CIRCLE"
    ) {
        return Err(unsupported);
    }
    let invalid = (
        "preview_entity_geometry_invalid",
        "The source entity geometry is missing, invalid, or outside the preview numeric range.",
    );
    let geometry = entity.geometry.as_ref().ok_or(invalid)?;
    if !geometry["thickness"].is_null() && number(&geometry["thickness"]) != Some(0.0) {
        return Err((
            "preview_entity_thickness_unsupported",
            "The preview omits entities with extrusion thickness.",
        ));
    }
    match entity.kind.as_str() {
        "LINE" => Ok(vec![[
            point(&geometry["start"]).ok_or(invalid)?,
            point(&geometry["end"]).ok_or(invalid)?,
        ]]),
        "ARC" | "CIRCLE" => {
            if !point(&geometry["normal"]).is_some_and(positive_z) {
                return Err((
                    "preview_circle_plane_unsupported",
                    "The preview omits circular geometry outside the positive-Z source plane.",
                ));
            }
            let center = point(&geometry["center"]).ok_or(invalid)?;
            let radius = positive(&geometry["radius"])
                .filter(|r| *r <= MAX_COORDINATE)
                .ok_or(invalid)?;
            let (start, sweep) = if entity.kind == "CIRCLE" {
                (0.0, TAU)
            } else {
                let start = number(&geometry["startAngle"])
                    .ok_or(invalid)?
                    .rem_euclid(TAU);
                let end = number(&geometry["endAngle"])
                    .ok_or(invalid)?
                    .rem_euclid(TAU);
                (start, (end - start).rem_euclid(TAU))
            };
            if sweep == 0.0 {
                return Err(invalid);
            }
            let radius_on_paper = radius * curve_scale;
            // Chord sagitta = r(1 - cos(theta / 2)). Use asin of the
            // half-angle to avoid cancellation for large radii.
            let max_angle = 4.0
                * (CURVE_ERROR_PAPER_UNITS / (2.0 * radius_on_paper))
                    .sqrt()
                    .min(1.0)
                    .asin();
            let steps = ((sweep / max_angle).ceil() as usize).clamp(
                if entity.kind == "CIRCLE" { 8 } else { 1 },
                MAX_CURVE_SEGMENTS,
            );
            let circular_point = |i| {
                let (sin, cos) = (start + sweep * i as f64 / steps as f64).sin_cos();
                [
                    radius.mul_add(cos, center[0]),
                    radius.mul_add(sin, center[1]),
                    center[2],
                ]
            };
            let first = circular_point(0);
            let mut previous = first;
            let mut segments = Vec::with_capacity(steps);
            for i in 1..=steps {
                let next = if i == steps && entity.kind == "CIRCLE" {
                    first
                } else {
                    circular_point(i)
                };
                segments.push([previous, next]);
                previous = next;
            }
            Ok(segments)
        }
        "LWPOLYLINE" | "POLYLINE" => {
            if geometry["is3d"].as_bool() != Some(true)
                && !point(&geometry["normal"]).is_some_and(positive_z)
            {
                return Err((
                    "preview_polyline_plane_unsupported",
                    "The preview omits 2D polylines outside the positive-Z source plane.",
                ));
            }
            if entity.kind == "POLYLINE"
                && geometry["flags"]
                    .as_u64()
                    .is_some_and(|flags| flags & (2 | 4 | 16 | 64) != 0)
            {
                return Err((
                    "preview_polyline_fit_unsupported",
                    "The preview omits fitted, spline, and mesh polylines.",
                ));
            }
            let vertices = geometry["vertices"].as_array().ok_or(invalid)?;
            if vertices.len() > MAX_ENTITY_VERTICES {
                return Err((
                    "preview_entity_vertex_budget",
                    "The polyline exceeds the per-entity preview vertex budget.",
                ));
            }
            let bulges = geometry["bulges"]
                .as_array()
                .filter(|bulges| bulges.len() == vertices.len())
                .ok_or(invalid)?;
            let closed = geometry["closed"].as_bool().ok_or(invalid)?;
            let vertex_count = polyline_vertex_count(geometry, vertices, bulges, closed);
            if bulges
                .iter()
                .take(vertex_count.saturating_sub(usize::from(!closed)))
                .any(|bulge| number(bulge) != Some(0.0))
            {
                return Err((
                    "preview_polyline_bulge_unsupported",
                    "The preview omits polylines that contain curved segments.",
                ));
            }
            let has_width = number(&geometry["constantWidth"]).is_some_and(|width| width != 0.0)
                || ["startWidths", "endWidths"].into_iter().any(|key| {
                    geometry[key].as_array().is_some_and(|widths| {
                        widths.iter().filter_map(number).any(|width| width != 0.0)
                    })
                });
            if has_width {
                return Err((
                    "preview_polyline_width_unsupported",
                    "The preview omits polylines with source widths.",
                ));
            }
            let vertices = vertices
                .iter()
                .take(vertex_count)
                .map(point)
                .collect::<Option<Vec<_>>>()
                .ok_or(invalid)?;
            let mut segments = vertices
                .windows(2)
                .map(|pair| [pair[0], pair[1]])
                .collect::<Vec<_>>();
            if closed && let (Some(first), Some(last)) = (vertices.first(), vertices.last()) {
                segments.push([*last, *first]);
            }
            Ok(segments)
        }
        _ => Err(unsupported),
    }
}

fn curve_warning(kind: &str, error: CurveError) -> (&'static str, &'static str) {
    let code = if kind == "spline" { "preview_spline_unsupported" } else { "preview_hatch_unsupported" };
    let message = match error {
        CurveError::Budget => "The source curve or solid hatch exceeds the preview budget.",
        CurveError::Invalid => "The source curve or hatch boundaries are invalid for preview.",
        CurveError::Unsupported => "The source curve or hatch form is outside the supported preview geometry.",
    };
    (code, message)
}

fn take_work(work_left: &mut usize, amount: usize) -> bool {
    match work_left.checked_sub(amount) {
        Some(left) => {
            *work_left = left;
            true
        }
        None => false,
    }
}

fn paper_raster(entity: &CadEntity, transform: Transform) -> Option<CadPaperRaster> {
    let geometry = entity.geometry.as_ref()?;
    let lower = point(&geometry["lowerLeft"])?;
    let upper = point(&geometry["upperRight"])?;
    let a = transform.point(lower);
    let b = transform.point(upper);
    let corner = transform.point([upper[0],lower[1],lower[2]]);
    let w = b[0] - a[0];
    let h = b[1] - a[1];
    let tolerance = w.max(h) * 1e-9;
    if w <= 0.0 || h <= 0.0 || !bounded(a) || !bounded(b)
        || (corner[0]-b[0]).abs() > tolerance || (corner[1]-a[1]).abs() > tolerance
        || (a[2]-b[2]).abs() > tolerance || (a[2]-corner[2]).abs() > tolerance {
        return None;
    }
    let width = usize::try_from(geometry["width"].as_u64()?).ok()?;
    let height = usize::try_from(geometry["height"].as_u64()?).ok()?;
    let pixel_count = width.checked_mul(height)?;
    if pixel_count == 0 || pixel_count > MAX_RASTER_PIXELS || width > 512 || height > 512 {
        return None;
    }
    let rgba = geometry["rgba"].as_str()?;
    let expected_bytes = pixel_count * 4;
    if rgba.len() != expected_bytes.div_ceil(3) * 4 {
        return None;
    }
    let rgba = makepad_base64::base64_decode(rgba.as_bytes()).ok()?;
    if rgba.len() != expected_bytes {
        return None;
    }
    let pixels = rgba.chunks_exact(4).map(|p| u32::from_le_bytes([p[2],p[1],p[0],p[3]])).collect();
    Some(CadPaperRaster {
        bounds: CadViewportRect { min: xy(a), max: xy(b) },
        source_handle: entity.handle.clone(), width, height, pixels,
    })
}

fn linked_paper_image(entity: &CadEntity, transform: Transform) -> Result<CadLinkedPaperImage, (&'static str, &'static str)> {
    let geometry = entity.geometry.as_ref().unwrap_or(&Value::Null);
    if geometry["clipEnabled"].as_bool() == Some(true) {
        return Err(("preview_linked_image_clipped", "Clipped IMAGE references are not supported in the sheet preview."));
    }
    let unsupported = || ("preview_linked_image_unsupported", "The IMAGE requires bounded pixels, a relative file path and positive XY axes.");
    if geometry["kind"].as_str() != Some("raster_image_ref")
        || geometry["showImage"].as_bool() != Some(true)
        || geometry["clipEnabled"].as_bool() != Some(false)
    {
        return Err(unsupported());
    }
    let relative_path = geometry["path"].as_str().filter(|path| {
        !path.is_empty() && path.len() <= 1_024 && !path.starts_with(['/', '\\'])
            && !path.contains(':') && !path.chars().any(char::is_control)
            && !path.split(['/', '\\']).any(|part| part == ".." || part.is_empty())
    }).ok_or_else(unsupported)?;
    let dimension = |name: &str| {
        geometry[name].as_u64().and_then(|value| usize::try_from(value).ok())
            .filter(|&value| (1..=MAX_LINKED_IMAGE_DIMENSION).contains(&value))
            .ok_or_else(unsupported)
    };
    let (pixel_width, pixel_height) = (dimension("pixelWidth")?, dimension("pixelHeight")?);
    if pixel_width * pixel_height > MAX_LINKED_IMAGE_PIXELS {
        return Err(unsupported());
    }
    let insertion = point(&geometry["insertion"]).ok_or_else(unsupported)?;
    let axis_end = |key: &str, pixels: usize| -> Result<[f64; 3], (&'static str, &'static str)> {
        let vector = point(&geometry[key]).ok_or_else(unsupported)?;
        Ok(transform.point(std::array::from_fn(|axis| vector[axis] * pixels as f64 + insertion[axis])))
    };
    let lower = transform.point(insertion);
    let right: [f64; 3] = axis_end("u", pixel_width)?;
    let top: [f64; 3] = axis_end("v", pixel_height)?;
    let (width, height) = (right[0] - lower[0], top[1] - lower[1]);
    if width <= 0.0 || height <= 0.0 || ![lower, right, top].into_iter().all(bounded)
        || (right[1] - lower[1]).hypot(right[2] - lower[2]) > width * AXIS_TOLERANCE
        || (top[0] - lower[0]).hypot(top[2] - lower[2]) > height * AXIS_TOLERANCE
    {
        return Err(unsupported());
    }
    Ok(CadLinkedPaperImage {
        bounds: CadViewportRect { min: xy(lower), max: [right[0], top[1]] },
        source_handle: entity.handle.clone(), relative_path: relative_path.to_owned(), pixel_width, pixel_height,
    })
}

fn point(value: &Value) -> Option<[f64; 3]> {
    let [x, y, z] = value.as_array()?.as_slice() else {
        return None;
    };
    let point = [number(x)?, number(y)?, number(z)?];
    bounded(point).then_some(point)
}

fn point_2d(value: &Value) -> Option<[f64; 2]> {
    let ([x, y] | [x, y, _]) = value.as_array()?.as_slice() else {
        return None;
    };
    let point = [number(x)?, number(y)?];
    bounded(point).then_some(point)
}

fn xy([x, y, _]: [f64; 3]) -> [f64; 2] {
    [x, y]
}

fn bounded<const N: usize>(coordinates: [f64; N]) -> bool {
    coordinates
        .into_iter()
        .all(|coordinate| coordinate.abs() <= MAX_COORDINATE)
}

fn number(value: &Value) -> Option<f64> {
    value.as_f64().filter(|value| value.is_finite())
}

fn positive(value: &Value) -> Option<f64> {
    number(value).filter(|value| *value > 0.0)
}

fn positive_z([x, y, z]: [f64; 3]) -> bool {
    z > 0.0 && x.hypot(y) <= AXIS_TOLERANCE * z
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::f64::consts::FRAC_PI_2;

    fn line(handle: &str, layer: &str, start: [f64; 3], end: [f64; 3]) -> Value {
        json!({
            "handle": handle, "kind": "LINE", "layer": layer,
            "geometry": { "start": start, "end": end, "thickness": 0 }
        })
    }

    fn view(handle: &str, id: i64, geometry_overrides: Value) -> Value {
        let mut geometry = json!({
            "center": [100.0, 50.0, 0.0], "width": 40.0, "height": 20.0,
            "viewCenter": [0.0, 0.0, 0.0], "viewTarget": [0.0, 0.0, 0.0],
            "viewDirection": [0.0, 0.0, 1.0], "viewHeight": 10.0,
            "twistAngle": 0.0, "viewportId": id, "activeStatus": 1,
            "status": 32768, "frozenLayerHandles": [],
        });
        geometry
            .as_object_mut()
            .unwrap()
            .extend(geometry_overrides.as_object().unwrap().clone());
        json!({ "handle": handle, "kind": "VIEWPORT", "layer": "0", "geometry": geometry })
    }

    fn drawing(model: Vec<Value>, layout: Vec<Value>, extra_spaces: Vec<Value>) -> CadDrawing {
        let mut spaces = vec![
            json!({ "handle": "A", "name": "Model", "kind": "model", "entities": model }),
            json!({
                "handle": "B", "name": "Sheet", "kind": "layout", "layoutHandle": "BB",
                "paperViewportHandle": "10",
                "plot": { "paperUnits": 0, "paperWidth": 210.0, "paperHeight": 297.0,
                          "paperRotation": 1, "plotOrigin": [5.0, 5.0] },
                "entities": layout
            }),
        ];
        spaces.extend(extra_spaces);
        serde_json::from_value(json!({
            "protocol": 1, "backend": "acadsharp", "backendVersion": "3.8.35",
            "sourceSha256": "a".repeat(64), "sourceBytes": 1, "format": "dwg",
            "version": "AC1032", "units": 0, "losses": [], "lossCount": 0,
            "layers": [
                {"handle": "C1", "name": "Viewport-frozen"},
                {"handle": "C2", "name": "Hidden", "isOn": false},
                {"handle": "C3", "name": "Global-frozen", "flags": 1},
                {"handle": "C4", "name": "Visible"},
            ],
            "spaces": spaces,
        }))
        .unwrap()
    }

    fn assert_point(actual: [f64; 2], expected: [f64; 2]) {
        for axis in 0..2 {
            assert!(
                (actual[axis] - expected[axis]).abs() < 1e-10,
                "{actual:?} vs {expected:?}"
            );
        }
    }

    fn text(handle: &str, kind: &str, layer: &str, raw: &str, position: [f64; 3]) -> Value {
        json!({
            "handle": handle, "kind": kind, "layer": layer,
            "geometry": { "text": raw, "position": position, "alignmentPoint": position,
                "normal": [0,0,1], "height": 2.5, "rotation": 0, "attachmentPoint": 5,
                "style": "Standard", "styleHandle": "55", "font": "arial.ttf" }
        })
    }

    fn dimension(
        handle: &str,
        raw: &str,
        measurement: f64,
        measurement_kind: &str,
        anchor: [f64; 3],
        block_handle: Option<&str>,
    ) -> Value {
        json!({
            "handle": handle, "kind": "DIMENSION", "layer": "Visible",
            "geometry": { "text": raw, "measurement": measurement,
                "measurementKind": measurement_kind, "blockHandle": block_handle,
                "normal": [0,0,1], "points": { "textMiddlePoint": anchor } }
        })
    }

    fn insert(
        handle: &str,
        layer: &str,
        block: &str,
        position: [f64; 3],
        scales: [f64; 3],
        rotation: f64,
        attributes: Vec<Value>,
    ) -> Value {
        json!({ "handle": handle, "kind": "INSERT", "layer": layer, "geometry": {
            "blockHandle": block, "position": position, "scales": scales, "rotation": rotation,
            "normal": [0,0,1], "rows": 1, "columns": 1, "attributes": attributes
        }})
    }

    fn block(handle: &str, base_point: [f64; 3], entities: Vec<Value>) -> Value {
        json!({ "handle": handle, "name": "Block", "kind": "block", "basePoint": base_point, "entities": entities })
    }

    fn wipeout(handle: &str, boundary: &[[f64; 2]], enabled: bool) -> Value {
        let points: Vec<_> = boundary.iter().map(|&[x, y]| [x, y, 0.0]).collect();
        json!({"handle": handle, "kind": "WIPEOUT", "layer": "0", "geometry": {
            "boundary": points, "enabled": enabled
        }})
    }

    #[test]
    fn model_wipeout_removes_only_lower_strokes_inside_a_concave_mask() {
        let mask = [[-2., -2.], [2., -2.], [2., 2.], [1., 2.], [1., -1.], [-1., -1.], [-1., 2.], [-2., 2.]];
        let document = drawing(vec![
            line("10", "0", [-3., 0., 0.], [3., 0., 0.]),
            line("11", "0", [1.2, 0.5, 0.], [1.8, 0.5, 0.]),
            wipeout("12", &mask, true),
            line("13", "0", [1.2, 0.5, 0.], [1.8, 0.5, 0.]),
        ], vec![], vec![]);
        let result = compose_model_region_preview(&document, DwgModelRegion { min: [-4., -3.], max: [4., 3.] }).unwrap();
        assert_eq!(result.model_wipeout_count, 1);
        let visible = &result.paper_segments;
        assert_eq!(visible.len(), 4);
        for (segment, [x0, x1]) in visible.iter().zip([[-3., -2.], [-1., 1.], [2., 3.]]) {
            assert_eq!(segment.source_path, "10");
            assert_point(segment.start, [x0, 0.]);
            assert_point(segment.end, [x1, 0.]);
        }
        assert_eq!(visible[3].source_path, "13");
        assert_point(visible[3].start, [1.2, 0.5]);
        assert_point(visible[3].end, [1.8, 0.5]);
    }

    #[test]
    fn model_wipeout_applies_nested_insert_transform_and_preserves_anchor_strokes() {
        let mask = [[0., 0.], [2., 0.], [2., 1.], [0., 1.]];
        let anchor = block("D", [0.; 3], vec![
            wipeout("23", &mask, true),
            line("24", "0", [0.5, 0.5, 0.], [1.5, 0.5, 0.]),
        ]);
        let wrapper = block("E", [0.; 3], vec![insert("22", "0", "D", [0.; 3], [1.; 3], FRAC_PI_2, vec![])]);
        let document = drawing(vec![
            line("20", "Visible", [11., 21., 0.], [8., 21., 0.]),
            insert("21", "0", "E", [10., 20., 0.], [1.; 3], 0.0, vec![]),
        ], vec![], vec![anchor, wrapper]);
        let result = compose_model_region_preview(&document, DwgModelRegion { min: [7., 19.], max: [12., 23.] }).unwrap();
        assert_eq!(result.model_wipeout_count, 1);
        let visible = &result.paper_segments;
        assert_eq!(visible.len(), 3);
        assert_eq!(visible[0].source_layer, "Visible");
        assert_point(visible[0].start, [11., 21.]);
        assert_point(visible[0].end, [10., 21.]);
        assert_point(visible[1].start, [9., 21.]);
        assert_point(visible[1].end, [8., 21.]);
        assert_eq!(visible[2].source_path, "21/22/24");
        assert_point(visible[2].start, [9.5, 20.5]);
        assert_point(visible[2].end, [9.5, 21.5]);
    }

    #[test]
    fn model_wipeout_preserves_strokes_when_disabled_invalid_or_out_of_budget() {
        let shape = [[-1., -1.], [1., -1.], [1., 1.], [-1., 1.]];
        let crossed = [[-1., -1.], [1., 1.], [1., -1.], [-1., 1.]];
        let document = drawing(vec![
            line("20", "0", [-2., 0., 0.], [2., 0., 0.]),
            wipeout("21", &shape, false),
            wipeout("22", &crossed, true),
            wipeout("23", &[[0., 0.]; MAX_WIPEOUT_BOUNDARY + 1], true),
        ], vec![], vec![]);
        let result = compose_model_region_preview(&document, DwgModelRegion { min: [-3., -3.], max: [3., 3.] }).unwrap();
        assert_eq!(result.model_wipeout_count, 0);
        assert_eq!(result.paper_segments.len(), 1);
        assert_point(result.paper_segments[0].start, [-2., 0.]);
        assert_point(result.paper_segments[0].end, [2., 0.]);
        assert_eq!(result.warning_counts.get("preview_wipeout_invalid_boundary"), Some(&1));
        assert_eq!(result.warning_counts.get("preview_wipeout_budget"), Some(&1));
    }

    fn attribute(
        handle: &str,
        kind: &str,
        tag: &str,
        value: &str,
        position: [f64; 3],
        flags: u8,
    ) -> Value {
        let mut entity = text(handle, kind, "0", value, position);
        entity["geometry"]["tag"] = json!(tag);
        entity["geometry"]["flags"] = json!(flags);
        entity
    }

    #[test]
    fn model_region_labels_transform_nested_blocks_and_keep_instance_provenance() {
        let model = vec![
            insert(
                "10",
                "Visible",
                "D",
                [100.0, 200.0, 0.0],
                [2.0; 3],
                FRAC_PI_2,
                vec![],
            ),
            insert(
                "11",
                "Visible",
                "D",
                [100.0, 230.0, 0.0],
                [-2.0, 3.0, 1.0],
                FRAC_PI_2,
                vec![],
            ),
            insert(
                "12",
                "Hidden",
                "D",
                [100.0, 240.0, 0.0],
                [1.0; 3],
                0.0,
                vec![],
            ),
            insert(
                "13",
                "Visible",
                "D",
                [100.0, 500.0, 0.0],
                [1.0; 3],
                0.0,
                vec![],
            ),
        ];
        let mut mtext = text("30", "MTEXT", "0", "%%CТекст\\Pстрока", [9.0, 11.0, 0.0]);
        mtext["geometry"]["bigFont"] = json!("big.shx");
        let spaces = vec![
            block(
                "D",
                [5.0, 5.0, 0.0],
                vec![insert(
                    "20",
                    "0",
                    "E",
                    [7.0, 8.0, 0.0],
                    [1.0; 3],
                    0.0,
                    vec![],
                )],
            ),
            block(
                "E",
                [8.0, 9.0, 0.0],
                vec![
                    mtext.clone(),
                    mtext,
                    text(
                        "31",
                        "TEXT",
                        "Global-frozen",
                        "outside visibility",
                        [9.0, 11.0, 0.0],
                    ),
                    line("32", "0", [-200.0, 11.0, 0.0], [200.0, 11.0, 0.0]),
                ],
            ),
        ];
        let drawing = drawing(
            model,
            vec![text("AB", "TEXT", "0", "Paper label", [90.0, 206.0, 0.0])],
            spaces,
        );
        let region = DwgModelRegion {
            min: [70.0, 180.0],
            max: [110.0, 250.0],
        };
        let result = model_region_text(&drawing, &drawing.spaces[0], region, 0.001);
        assert!(!result.capped);
        assert!(result.affine_approximated);
        assert_eq!(result.duplicate_paths, 2);
        assert_eq!(result.labels.len(), 2);
        let label = &result.labels[0];
        assert_eq!(label.source_handle, "30");
        assert_eq!(label.source_path.as_deref(), Some("10/20/30"));
        assert_eq!(label.layer_name, "Visible");
        assert_eq!(label.text, "⌀Текст\nстрока");
        assert_eq!(label.raw_text.as_deref(), Some("%%CТекст\\Pстрока"));
        let font = label.font.as_ref().unwrap();
        assert_eq!(font.font.as_deref(), Some("arial.ttf"));
        assert_eq!(font.big_font.as_deref(), Some("big.shx"));
        assert_eq!(font.style_handle.as_deref(), Some("55"));
        assert_point([label.anchor_m.x, label.anchor_m.y], [0.09, 0.206]);
        assert_eq!(label.height_m, 0.005);
        assert_eq!(label.rotation_rad, FRAC_PI_2);
        assert!(!label.affine_approximate);
        assert_eq!(result.labels[1].source_path.as_deref(), Some("11/20/30"));
        assert!(result.labels[1].affine_approximate);

        let preview = compose_model_region_preview(&drawing, region).unwrap();
        assert!(preview.viewports.is_empty());
        assert_eq!(preview.layout_handle, None);
        assert_eq!(preview.model_region.unwrap().min, region.min);
        assert_eq!(preview.annotations.len(), 2);
        assert_point(preview.annotations[0].paper_anchor, [90.0, 206.0]);
        assert!(
            preview
                .paper_segments
                .iter()
                .flat_map(|segment| [segment.start, segment.end])
                .all(|point| CadViewportRect {
                    min: region.min,
                    max: region.max
                }
                .contains(point))
        );
        assert!(!preview.paper_segments.is_empty());
    }

    #[test]
    fn projects_effective_layer_colors_and_keeps_neutral_paper_fallback() {
        let mut drawing = drawing(
            vec![insert("1A", "rEd", "D", [0.0; 3], [1.0; 3], 0.0, vec![])],
            vec![
                view("11", 2, json!({})),
                line("12", "TRUE", [0.0; 3], [3.0, 0.0, 0.0]),
                line("13", "0", [0.0; 3], [0.0, 3.0, 0.0]),
            ],
            vec![block("D", [0.0; 3], vec![line("1B", "0", [0.0; 3], [2.0, 0.0, 0.0])])],
        );
        for layer in [
            json!({"handle": "D1", "name": "Red", "color": {"index": 1}}),
            json!({"handle": "D2", "name": "TRUE", "color": {"trueColor": [11, 150, 229]}}),
            json!({"handle": "D3", "name": "0", "color": {"index": 7}}),
        ] {
            drawing.layers.push(serde_json::from_value(layer).unwrap());
        }
        let result = compose_layout_viewports(&drawing, "B").unwrap();
        assert_eq!(result.segments[0].layer_color_rgb, Some([255, 0, 0]));
        assert_eq!(result.paper_segments[0].layer_color_rgb, Some([11, 150, 229]));
        assert_eq!(result.paper_segments[1].layer_color_rgb, None);
    }

    #[test]
    fn model_region_attributes_prefer_explicit_and_embedded_values() {
        let mut actual = attribute("1C4718", "ATTRIB", "DESCRIPTION", "+++", [2.0, 3.0, 0.0], 0);
        actual["geometry"]["multiline"] = text(
            "1C4718",
            "MTEXT",
            "0",
            "\\W0.7500;Типовая схема монтажа ремонтного выключателя",
            [2.0, 3.0, 0.0],
        )["geometry"]
            .clone();
        let mut empty = attribute("1C471D", "ATTRIB", "BLANK", "stale", [3.0, 3.0, 0.0], 0);
        empty["geometry"]["multiline"] =
            text("1C471D", "MTEXT", "0", "\\W0.7500;", [3.0, 3.0, 0.0])["geometry"].clone();
        let drawing = drawing(
            vec![insert(
                "1C46E0",
                "Visible",
                "D",
                [100.0, 200.0, 0.0],
                [2.0; 3],
                FRAC_PI_2,
                vec![],
            )],
            vec![],
            vec![
                block(
                    "D",
                    [0.0; 3],
                    vec![insert(
                        "20",
                        "0",
                        "E",
                        [6.0, 7.0, 0.0],
                        [2.0; 3],
                        0.0,
                        vec![
                            actual,
                            empty,
                            attribute(
                                "21",
                                "ATTRIB",
                                "HIDDEN",
                                "hidden override",
                                [4.0, 3.0, 0.0],
                                1,
                            ),
                        ],
                    )],
                ),
                block(
                    "E",
                    [0.0; 3],
                    vec![
                        attribute(
                            "30",
                            "ATTDEF",
                            "description",
                            "constant replaced",
                            [0.0; 3],
                            2,
                        ),
                        attribute(
                            "31",
                            "ATTDEF",
                            "blank",
                            "constant blank override",
                            [0.0; 3],
                            2,
                        ),
                        attribute(
                            "32",
                            "ATTDEF",
                            "hidden",
                            "constant invisible override",
                            [0.0; 3],
                            2,
                        ),
                        attribute(
                            "33",
                            "ATTDEF",
                            "SHEET",
                            "ЧМ-ПР-С-100-ЭМ.КЖ",
                            [1.0, 2.0, 0.0],
                            2,
                        ),
                        attribute("34", "ATTDEF", "VARIABLE", "default variable", [0.0; 3], 0),
                    ],
                ),
            ],
        );
        let region = DwgModelRegion {
            min: [50.0, 150.0],
            max: [150.0, 250.0],
        };
        let labels = model_region_text(&drawing, &drawing.spaces[0], region, 1.0).labels;
        assert_eq!(labels.len(), 2);
        assert_eq!(
            labels[0].text,
            "Типовая схема монтажа ремонтного выключателя"
        );
        assert_eq!(labels[0].source_path.as_deref(), Some("1C46E0/20/1C4718"));
        assert_eq!(labels[0].attribute_tag.as_deref(), Some("DESCRIPTION"));
        assert_eq!(labels[0].attribute_legacy_text.as_deref(), Some("+++"));
        assert_point([labels[0].anchor_m.x, labels[0].anchor_m.y], [94.0, 204.0]);
        assert_eq!(labels[0].height_m, 5.0);
        assert_eq!(labels[1].text, "ЧМ-ПР-С-100-ЭМ.КЖ");
        assert_point([labels[1].anchor_m.x, labels[1].anchor_m.y], [78.0, 216.0]);
        assert_eq!(labels[1].height_m, 10.0);
        let preview = compose_model_region_preview(&drawing, region).unwrap();
        let blank = preview
            .annotations
            .iter()
            .find(|a| a.source_handle == "1C471D")
            .unwrap();
        assert_eq!(blank.display_text, None);
        assert_eq!(blank.attribute_legacy_text.as_deref(), Some("stale"));
    }

    #[test]
    fn model_region_labels_report_caps_and_invalid_inserts() {
        let mut clipped = insert("C", "0", "D", [0.0; 3], [1.0; 3], 0.0, vec![]);
        clipped["geometry"]["hasSpatialFilter"] = json!(true);
        let mut model = vec![clipped];
        model.extend(
            (0..=MAX_REGION_LABELS)
                .map(|index| text(&format!("{index:X}00"), "TEXT", "0", "caption", [0.0; 3])),
        );
        let drawing = drawing(
            model,
            vec![],
            vec![block(
                "D",
                [0.0; 3],
                vec![text("D1", "TEXT", "0", "clipped", [0.0; 3])],
            )],
        );
        let result = model_region_text(
            &drawing,
            &drawing.spaces[0],
            DwgModelRegion {
                min: [-1.0; 2],
                max: [1.0; 2],
            },
            1.0,
        );
        assert!(result.capped);
        assert_eq!(result.omitted_inserts, 1);
        assert_eq!(result.labels.len(), MAX_REGION_LABELS);
        assert!(result.labels.iter().all(|label| label.text == "caption"));
    }

    #[test]
    fn model_region_table_cells_share_handle_and_keep_distinct_indices() {
        let table = json!({ "handle": "C54C7", "kind": "ACAD_TABLE", "layer": "0", "geometry": {
            "position": [0,20,0], "normal": [0,0,1],
            "rowCount": 1, "columnCount": 2, "columns": [{"width": 10}, {"width": 20}],
            "rows": [{"height": 8, "cells": [
                {"contents": [{"kind": "value", "text": "Левая", "format": {"textHeight": 2.5}}]},
                {"contents": [{"kind": "value", "text": "Правая\\PСтрока 2", "plainText": "Правая\nСтрока 2", "format": {"textHeight": 2.5}}]}
            ]}], "contentComplete": true
        }});
        let drawing = drawing(
            vec![insert(
                "20",
                "Visible",
                "D",
                [100.0, 200.0, 0.0],
                [2.0; 3],
                0.0,
                vec![],
            )],
            vec![],
            vec![block("D", [0.0; 3], vec![table])],
        );
        let region = DwgModelRegion {
            min: [100.0, 210.0],
            max: [161.0, 241.0],
        };
        let result = model_region_text(&drawing, &drawing.spaces[0], region, 1.0);
        assert_eq!(result.labels.len(), 2);
        assert_eq!(result.duplicate_paths, 0);
        assert_eq!(result.unsupported_tables, 0);
        for (index, label) in result.labels.iter().enumerate() {
            assert_eq!(label.source_handle, "C54C7");
            assert_eq!(label.source_path.as_deref(), Some("20/C54C7"));
            assert_eq!(label.layer_name, "Visible");
            assert_eq!(label.table_row, Some(0));
            assert_eq!(label.table_column, Some(index as u32));
            assert_eq!(label.height_m, 5.0);
        }
        assert_point(
            [result.labels[0].anchor_m.x, result.labels[0].anchor_m.y],
            [110.0, 232.0],
        );
        assert_point(
            [result.labels[1].anchor_m.x, result.labels[1].anchor_m.y],
            [140.0, 232.0],
        );
        let preview = compose_model_region_preview(&drawing, region).unwrap();
        assert_eq!(preview.annotations.len(), 2);
        assert!(
            preview
                .annotations
                .iter()
                .all(|annotation| annotation.kind == CadViewportAnnotationKind::TableCell)
        );
        assert_eq!(preview.annotations[0].paper_cell_bounds, Some(CadViewportRect {
            min: [102.0, 226.0], max: [118.0, 238.0],
        }));
        assert_eq!(preview.annotations[1].paper_cell_bounds, Some(CadViewportRect {
            min: [122.0, 226.0], max: [158.0, 238.0],
        }));
        assert_eq!(preview.annotations[1].display_text.as_deref(), Some("Правая\nСтрока 2"));
        assert_eq!(preview.paper_segments.len(), 7);
        assert!(
            preview
                .paper_segments
                .iter()
                .all(|segment| segment.source_path == "20/C54C7")
        );
    }

    #[test]
    fn annotations_share_view_clip_layer_and_insert_coordinates() {
        let mut visible_text = text("2A", "TEXT", "0", "%%UВидимая надпись", [5.0, 5.0, 0.0]);
        visible_text["geometry"]["horizontalAlignment"] = json!(1);
        let mut hidden_attribute = text("2F", "ATTRIB", "0", "hidden", [1.0, 1.0, 0.0]);
        hidden_attribute["geometry"]["flags"] = json!(1);
        let drawing = drawing(
            vec![
                json!({
                    "handle":"1A", "kind":"INSERT", "layer":"Visible",
                    "geometry":{"blockHandle":"D","position":[1,1,0],
                        "normal":[0,0,1],"scales":[2,1,1],"rotation":0,
                        "rows":1,"columns":1,"attributes":[
                            text("2E", "ATTRIB", "0", "actual", [2.0,1.0,0.0]),
                            hidden_attribute
                        ]}
                }),
                text("1B", "TEXT", "Hidden", "hidden", [0.0; 3]),
                text("1C", "TEXT", "Viewport-frozen", "frozen", [0.0; 3]),
                text("1D", "TEXT", "Visible", "outside", [0.0, 6.0, 0.0]),
            ],
            vec![
                view("11", 2, json!({"frozenLayerHandles":["c1"]})),
                text("3A", "TEXT", "Visible", "paper", [500.0, 800.0, 0.0]),
            ],
            vec![json!({
                "handle":"D", "name":"Block", "kind":"block", "basePoint":[5,5,0],
                "entities":[visible_text, text("2B","ATTDEF","0","default",[5.0,5.0,0.0])]
            })],
        );
        let result = compose_layout_viewports(&drawing, "B").unwrap();
        assert_eq!(result.viewports[0].status, CadViewportStatus::Composed);
        assert_eq!(result.annotations.len(), 3);
        let paper = &result.annotations[0];
        assert_eq!(paper.source_path, "3A");
        assert_eq!(paper.viewport_handle, None);
        assert_eq!(paper.paper_anchor, [500.0, 800.0]);
        let attribute = &result.annotations[1];
        assert_eq!(attribute.source_path, "1A/2E");
        assert_point(attribute.paper_anchor, [104.0, 52.0]);
        let text = &result.annotations[2];
        assert_eq!(text.source_path, "1A/2A");
        assert_eq!(text.viewport_handle.as_deref(), Some("11"));
        assert_eq!(text.source_layer, "Visible");
        assert_eq!(text.paper_height, Some(5.0));
        assert_eq!(text.paper_rotation_radians, Some(0.0));
        assert_point(text.paper_anchor, [102.0, 52.0]);
        assert_eq!(text.raw_text.as_deref(), Some("%%UВидимая надпись"));
        assert_eq!(text.display_text.as_deref(), Some("Видимая надпись"));
        assert!(
            text.limitations
                .contains(&CadViewportAnnotationLimitation::ViewportAnchorClipOnly)
        );
        assert!(
            text.limitations
                .contains(&CadViewportAnnotationLimitation::AffineTextApproximate)
        );
    }

    #[test]
    fn dimensions_preserve_measured_value_override_and_stored_label_provenance() {
        use CadViewportDimensionText::{Generated, LiteralOverride, Suppressed, TemplatedOverride};
        let mut drawing = drawing(
            vec![
                dimension(
                    "1A",
                    "1400",
                    1407.987,
                    "drawing_units",
                    [1.0, 1.0, 0.0],
                    Some("D1"),
                ),
                dimension(
                    "1B",
                    "",
                    439.9999,
                    "drawing_units",
                    [2.0, 1.0, 0.0],
                    Some("D2"),
                ),
                dimension("1C", "<> deg", FRAC_PI_2, "radians", [3.0, 1.0, 0.0], None),
                dimension("1D", " ", 11.0, "drawing_units", [4.0, 1.0, 0.0], None),
                dimension(
                    "1E",
                    "300",
                    400.0,
                    "drawing_units",
                    [2.0, 1.0, 0.0],
                    Some("D2"),
                ),
            ],
            vec![view("11", 2, json!({}))],
            vec![
                json!({ "handle":"D1", "name":"*D40", "kind":"block", "basePoint":[0,0,0],
                    "entities":[text("2A","MTEXT","0","1400",[1.0,1.0,0.0])] }),
                json!({ "handle":"D2", "name":"*D19", "kind":"block", "basePoint":[0,0,0],
                    "entities":[text("2B","MTEXT","0","440",[2.0,1.0,0.0])] }),
            ],
        );
        drawing.units = 4;
        let result = compose_layout_viewports(&drawing, "B").unwrap();
        let [literal, generated, template, suppressed, conflict] = result.annotations.as_slice()
        else {
            panic!("unexpected annotations: {:?}", result.annotations);
        };
        assert_eq!(literal.dimension_text, Some(LiteralOverride));
        assert_eq!(literal.measurement.unwrap().value, 1407.987);
        assert_eq!(literal.measurement.unwrap().model_insunits, Some(4));
        assert_eq!(literal.display_text.as_deref(), Some("1400"));
        assert_eq!(literal.display_text_source_handle.as_deref(), Some("2A"));
        assert_eq!(literal.paper_height, Some(5.0));
        assert_eq!(generated.dimension_text, Some(Generated));
        assert_eq!(generated.raw_text.as_deref(), Some(""));
        assert_eq!(generated.display_text.as_deref(), Some("440"));
        assert_eq!(generated.measurement.unwrap().value, 439.9999);
        assert_eq!(generated.display_text_source_handle.as_deref(), Some("2B"));
        assert_eq!(template.dimension_text, Some(TemplatedOverride));
        assert_eq!(template.display_text, None);
        assert_eq!(
            template.measurement.unwrap().kind,
            CadViewportMeasurementKind::Radians
        );
        assert_eq!(template.measurement.unwrap().model_insunits, None);
        assert_eq!(suppressed.dimension_text, Some(Suppressed));
        assert_eq!(suppressed.display_text, None);
        assert_eq!(conflict.display_text, None);
        assert!(
            conflict
                .limitations
                .contains(&CadViewportAnnotationLimitation::DimensionTextConflict)
        );
    }

    #[test]
    fn mtext_preview_preserves_raw_unicode_and_refuses_unknown_fields() {
        let formatted = r"\pxql;{\W0.75;КРОНШТЕЙН\P\W0.8;ОПОРА}";
        let drawing = drawing(
            vec![
                text("1A", "MTEXT", "0", formatted, [0.0; 3]),
                text("1B", "MTEXT", "0", "%<opaque>%", [0.0; 3]),
                text("1C", "TEXT", "0", "Broken \u{fffd}", [0.0; 3]),
                text(
                    "1D",
                    "TEXT",
                    "0",
                    &"A".repeat(MAX_ANNOTATION_TEXT_BYTES + 1),
                    [0.0; 3],
                ),
            ],
            vec![view("11", 2, json!({}))],
            vec![],
        );
        let result = compose_layout_viewports(&drawing, "B").unwrap();
        let [formatted_label, field, damaged, oversize] = result.annotations.as_slice() else {
            panic!("unexpected annotations: {:?}", result.annotations);
        };
        assert_eq!(formatted_label.raw_text.as_deref(), Some(formatted));
        assert_eq!(
            formatted_label.display_text.as_deref(),
            Some("КРОНШТЕЙН\nОПОРА")
        );
        assert_eq!(field.display_text, None);
        assert!(
            damaged
                .limitations
                .contains(&CadViewportAnnotationLimitation::DecodingReplacement)
        );
        assert_eq!(oversize.raw_text, None);
        assert!(
            oversize
                .limitations
                .contains(&CadViewportAnnotationLimitation::TextBudget)
        );
    }

    #[test]
    fn annotation_cap_preserves_geometry_and_viewport_status() {
        let mut model = vec![text("1A", "TEXT", "0", "label", [0.0; 3]); MAX_ANNOTATIONS + 1];
        model.push(line("1B", "Visible", [0.0; 3], [1.0, 0.0, 0.0]));
        let drawing = drawing(model, vec![view("11", 2, json!({}))], vec![]);
        let result = compose_layout_viewports(&drawing, "B").unwrap();
        assert_eq!(result.annotations.len(), MAX_ANNOTATIONS);
        assert_eq!(result.segments.len(), 1);
        assert_eq!(result.viewports[0].status, CadViewportStatus::Composed);
        assert_eq!(result.warning_counts["preview_annotation_budget"], 1);
    }

    #[test]
    fn composes_target_dcs_center_positive_twist_and_view_scale_in_source_units() {
        let drawing = drawing(
            vec![line("1A", "Visible", [10.0, 17.0, 8.0], [26.0, 17.0, -6.0])],
            vec![
                view("10", 1, json!({})),
                view(
                    "11",
                    2,
                    json!({
                        "viewTarget": [10.0, 20.0, 2.0], "viewCenter": [3.0, 6.0],
                        "viewDirection": [0.0, 0.0, 8.0], "twistAngle": FRAC_PI_2,
                    }),
                ),
                line("1B", "Visible", [1.0, 2.0, 0.0], [2.0, 3.0, 0.0]),
            ],
            vec![],
        );
        let result = compose_layout_viewports(&drawing, "bb").unwrap();
        assert_eq!(result.model_insunits, 0);
        assert_eq!(result.layout_space_handle, "B");
        assert_eq!(result.paper_unit.scale_to_m(), Some(0.0254));
        assert_eq!(
            result.page,
            Some(CadViewportPage {
                width_mm: 210.0,
                height_mm: 297.0,
                rotation: Some(1),
                origin: None
            }),
        );
        assert_eq!(result.viewports[0].status, CadViewportStatus::System);
        assert_eq!(result.viewports[1].status, CadViewportStatus::Composed);
        let transform = result.viewports[1].transform.unwrap();
        assert_eq!(transform.paper_units_per_model_unit, 2.0);
        assert_point(
            transform
                .project(CadModelPoint([10.0, 20.0, 0.0]))
                .unwrap()
                .0,
            [94.0, 38.0],
        );
        assert_eq!(result.segments.len(), 1);
        assert_point(result.segments[0].start, [100.0, 40.0]);
        assert_point(result.segments[0].end, [100.0, 60.0]);
        assert_eq!(result.segments[0].source_handle, "1A");
        assert_eq!(result.paper_segments[0].start, [1.0, 2.0]);
        assert!(compose_layout_viewports(&drawing, "A").is_err());
    }

    #[test]
    fn clipping_preserves_reversed_edge_segments_and_omits_tangent_points() {
        let rect = CadViewportRect {
            min: [-2.0, -1.0],
            max: [2.0, 1.0],
        };
        assert_eq!(
            rect.clip_segment([3.0, 1.0], [-3.0, 1.0]),
            Some([[2.0, 1.0], [-2.0, 1.0]])
        );
        assert_eq!(
            rect.clip_segment([3.0, 2.0], [1.0, 0.0]),
            Some([[2.0, 1.0], [1.0, 0.0]])
        );
        assert_eq!(rect.clip_segment([2.0, 1.0], [3.0, 2.0]), None);
        assert_eq!(rect.clip_segment([3.0, 1.0], [3.0, -1.0]), None);
        assert_eq!(rect.clip_segment([f64::NAN, 1.0], [0.0, 1.0]), None);
    }

    #[test]
    fn applies_global_and_per_viewport_layers_and_fails_closed_on_unresolved_references() {
        let mut invisible = line("1E", "Visible", [0.0, 1.0, 0.0], [4.0, 1.0, 0.0]);
        invisible["invisible"] = json!(true);
        let drawing = drawing(
            vec![
                line("1A", "viewport-frozen", [0.0, 0.0, 0.0], [2.0, 0.0, 0.0]),
                line("1B", "hidden", [0.0, 1.0, 0.0], [2.0, 1.0, 0.0]),
                line("1C", "Global-frozen", [0.0, 2.0, 0.0], [2.0, 2.0, 0.0]),
                line("1D", "Visible", [0.0, 3.0, 0.0], [2.0, 3.0, 0.0]),
                invisible,
            ],
            vec![
                view("11", 2, json!({"frozenLayerHandles":["c1"]})),
                view("12", 3, json!({})),
                view("13", 4, json!({"frozenLayerHandles":["c9"]})),
                view("14", 5, json!({"frozenLayerReferencesComplete": false})),
            ],
            vec![],
        );
        let result = compose_layout_viewports(&drawing, "B").unwrap();
        assert_eq!(
            result
                .viewports
                .iter()
                .map(|v| v.segment_count)
                .collect::<Vec<_>>(),
            [1, 2, 0, 0]
        );
        assert_eq!(
            result.warning_counts["viewport_frozen_layers_unresolved"],
            2
        );
        assert_eq!(
            result
                .segments
                .iter()
                .map(|s| s.source_handle.as_str())
                .collect::<Vec<_>>(),
            ["1D", "1A", "1D"]
        );
    }

    #[test]
    fn rejects_system_off_perspective_custom_at_eye_or_bad_scale_viewports() {
        let drawing = drawing(
            vec![line("1A", "Visible", [0.0, 0.0, 0.0], [2.0, 0.0, 0.0])],
            vec![
                view("10", 100, json!({})),
                view("11", 2, json!({"status": 1})),
                view("12", 3, json!({"status": 2})),
                view("13", 4, json!({"status": 65536})),
                view("14", 5, json!({"status": 131072})),
                view("15", 6, json!({"viewHeight": 0})),
                view("16", 7, json!({"viewDirection": [0.0, 0.0, -1.0]})),
                view(
                    "17",
                    8,
                    json!({"activeStatus": 0, "activeStatusFromSource": true}),
                ),
                view(
                    "18",
                    9,
                    json!({"activeStatus": 0, "activeStatusFromSource": false}),
                ),
                view(
                    "19",
                    10,
                    json!({"status": 16384, "activeStatus": -1, "activeStatusFromSource": true}),
                ),
            ],
            vec![],
        );
        let result = compose_layout_viewports(&drawing, "B").unwrap();
        use CadViewportStatus::*;
        assert_eq!(
            result
                .viewports
                .iter()
                .map(|v| v.status)
                .collect::<Vec<_>>(),
            [
                System,
                Unsupported,
                Unsupported,
                Unsupported,
                Off,
                Invalid,
                Unsupported,
                Off,
                Composed,
                Composed
            ]
        );
        assert_eq!(
            result
                .segments
                .iter()
                .map(|s| s.viewport_handle.as_str())
                .collect::<Vec<_>>(),
            ["18", "19"]
        );
    }

    #[test]
    fn clips_model_segments_to_target_relative_depth_before_paper_projection() {
        let drawing = drawing(
            vec![
                line("1A", "Visible", [-10.0, 0.0, 80.0], [10.0, 0.0, 120.0]),
                line("1B", "Visible", [10.0, 1.0, 120.0], [-10.0, 1.0, 80.0]),
                line("1C", "Visible", [-2.0, 2.0, 110.0], [2.0, 2.0, 110.0]),
                line("1D", "Visible", [-2.0, 3.0, 111.0], [2.0, 3.0, 111.0]),
                line("1E", "Visible", [-2.0, 4.0, 89.0], [2.0, 4.0, 89.0]),
                text("1F", "TEXT", "Visible", "HIGH", [0.0, 0.0, 111.0]),
            ],
            vec![view("11", 2, json!({
                "status": 2 | 4 | 16, "viewTarget": [0.0, 0.0, 100.0],
                "frontClipPlane": 10.0, "backClipPlane": -10.0,
            }))],
            vec![],
        );
        let result = compose_layout_viewports(&drawing, "B").unwrap();
        assert_eq!(result.viewports[0].status, CadViewportStatus::Composed);
        assert_eq!(result.viewports[0].transform.unwrap().depth_bounds_wcs, [Some(90.0), Some(110.0)]);
        assert_eq!(
            result.segments.iter().map(|segment| (segment.source_handle.as_str(), segment.start, segment.end)).collect::<Vec<_>>(),
            [
                ("1A", [90.0, 50.0], [110.0, 50.0]),
                ("1B", [110.0, 52.0], [90.0, 52.0]),
                ("1C", [96.0, 54.0], [104.0, 54.0]),
            ],
        );
        assert!(result.annotations.is_empty());
    }

    fn mesh(handle: &str, layer: &str, color: u8, vertices: &[[f64; 3]], faces: Value) -> Value {
        json!({"handle": handle, "kind": "MESH", "layer": layer, "color": {"index": color},
            "geometry": {"vertices": vertices, "faces": faces, "subdivisionLevel": 0}})
    }

    #[test]
    fn mesh_viewport_projects_clipped_faces_with_color_and_depth_order() {
        let flat = |z| [[-1.0, -1.0, z], [1.0, -1.0, z], [0.0, 1.0, z]];
        let drawing = drawing(
            vec![
                mesh("1A", "Visible", 4, &flat(109.0), json!([[0, 1, 2]])),
                mesh("1B", "Visible", 1, &[[-15.0, -2.0, 90.0], [5.0, -2.0, 130.0], [5.0, 4.0, 90.0]],
                    json!([[0, 1, 2], [0, 1, 8]])),
                mesh("1C", "Visible", 8, &flat(92.0), json!([[0, 1, 2]])),
                mesh("1D", "Visible", 1, &flat(120.0), json!([[0, 1, 2]])),
                mesh("1E", "Viewport-frozen", 1, &flat(100.0), json!([[0, 1, 2]])),
                line("1F", "Visible", [0.0, 0.0, 100.0], [3.0, 0.0, 100.0]),
            ],
            vec![view("11", 2, json!({
                "status": 2 | 4 | 16, "viewTarget": [0.0, 0.0, 100.0],
                "frontClipPlane": 10.0, "backClipPlane": -10.0, "frozenLayerHandles": ["C1"],
            }))],
            vec![],
        );
        let result = compose_layout_viewports(&drawing, "B").unwrap();
        assert_eq!(result.segments.len(), 1);
        assert_eq!(result.viewports[0].status, CadViewportStatus::Composed);
        assert!(result.fills.is_empty());
        let faces = result.mesh_fills.iter().map(|f| (f.source_handle.as_str(), f.layer_color_rgb)).collect::<Vec<_>>();
        assert_eq!(faces, [("1C", Some([128, 128, 128])), ("1B", Some([255, 0, 0])), ("1A", Some([0, 255, 255]))]);
        let clipped = &result.mesh_fills[1];
        assert_eq!(clipped.source_path, "1B/F0");
        assert_eq!(clipped.source_layer, "Visible");
        assert_eq!(clipped.viewport_handle.as_deref(), Some("11"));
        assert!(clipped.paper_points.contains(&[80.0, 46.0]));
        assert!(clipped.paper_points.contains(&[90.0, 46.0]));
        assert!(clipped.paper_points.contains(&[110.0, 52.0]));
        assert_eq!(result.warning_counts.get("preview_mesh_face_unsupported"), Some(&1));
    }

    #[test]
    fn mesh_viewport_budget_preserves_ordinary_lines() {
        let drawing = drawing(
            vec![mesh("1A", "Visible", 4, &[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]], json!([[0, 1, 2]])),
                 line("1B", "Visible", [0.0, 0.0, 0.0], [2.0, 0.0, 0.0])],
            vec![view("11", 2, json!({}))],
            vec![],
        );
        let layout = &drawing.spaces[1];
        let view = compose_layout_viewports(&drawing, "B").unwrap().viewports[0].transform.unwrap();
        let source = PreviewGeometrySource::new(&drawing);
        let frozen_layers = BTreeSet::new();
        let preview = PreviewGeometry {
            source: &source, frozen_layers: &frozen_layers, viewport: Some(("11", view)),
            model_region: None, include_geometry: true,
        };
        let mut result = CadViewportComposition::new(&drawing, layout);
        let mut budget = PreviewBudget::new(10);
        budget.mesh_triangles_left = 0;
        assert!(preview.walk(&mut result, &mut budget, &drawing.spaces[0], Transform::IDENTITY, &mut BlockPath::default(), None));
        budget.finish_mesh_batch(&mut result, "11");
        assert_eq!(result.warning_counts.get("preview_mesh_budget"), Some(&1));
        assert_eq!(result.segments[0].source_handle, "1B");
        assert!(result.mesh_fills.is_empty());
    }

    #[test]
    fn linked_image_uses_pixel_vectors_and_rejects_unsupported_refs() {
        let mut image = json!({"handle": "1A", "kind": "IMAGE", "layer": "Visible", "geometry": {
            "kind": "raster_image_ref", "path": "images\\section.png", "insertion": [40, 90, 0],
            "u": [0.25, 0, 0], "v": [0, 0.25, 0], "pixelWidth": 3200, "pixelHeight": 1800,
            "showImage": true, "clipEnabled": false,
        }});
        let good = image.clone();
        image["geometry"]["path"] = json!("../private.png");
        let traversal = image;
        let mut clipped = good.clone();
        clipped["geometry"]["clipEnabled"] = json!(true);
        let mut rotated = good.clone();
        rotated["geometry"]["u"] = json!([0.25, 0.05, 0]);
        let mut hidden = good.clone();
        hidden["geometry"]["showImage"] = json!(false);
        let drawing = drawing(vec![], vec![good, traversal, clipped, rotated, hidden], vec![]);
        let result = compose_layout_viewports(&drawing, "B").unwrap();
        let [image] = result.linked_paper_images.as_slice() else { panic!("Expected one valid IMAGE") };
        assert_eq!(image.bounds, CadViewportRect { min: [40.0, 90.0], max: [840.0, 540.0] });
        assert_eq!((image.pixel_width, image.pixel_height), (3200, 1800));
        assert_eq!(image.relative_path, "images\\section.png");
        assert_eq!(result.warning_counts.get("preview_linked_image_unsupported"), Some(&2));
        assert_eq!(result.warning_counts.get("preview_linked_image_clipped"), Some(&1));
    }

    #[test]
    fn zero_depth_offset_is_active_only_with_its_flag() {
        let drawing = drawing(
            vec![line("1A", "Visible", [-2.0, 0.0, -2.0], [2.0, 0.0, 2.0])],
            vec![
                view("11", 2, json!({"status": 16, "frontClipPlane": 0, "backClipPlane": 0})),
                view("12", 3, json!({"status": 2 | 16, "frontClipPlane": 0})),
                view("13", 4, json!({"status": 4, "backClipPlane": 0})),
                view("14", 5, json!({"status": 2 | 4 | 16, "frontClipPlane": -2, "backClipPlane": 1})),
                view("15", 6, json!({"status": 4})),
            ],
            vec![],
        );
        let result = compose_layout_viewports(&drawing, "B").unwrap();
        assert_eq!(
            result.segments.iter().map(|segment| (segment.viewport_handle.as_str(), segment.start[0], segment.end[0])).collect::<Vec<_>>(),
            [("11", 96.0, 104.0), ("12", 96.0, 100.0), ("13", 100.0, 104.0)],
        );
        assert_eq!(result.viewports[3].status, CadViewportStatus::Invalid);
        assert_eq!(result.viewports[4].status, CadViewportStatus::Invalid);
    }

    #[test]
    fn block_insertion_preserves_layer_provenance_and_tessellates_visible_circle() {
        let drawing = drawing(
            vec![
                json!({
                    "handle":"1A", "kind":"INSERT", "layer":"Visible",
                    "geometry":{"blockHandle":"D","position":[1.0, 1.0, 0.0],
                        "normal":[0.0,0.0,1.0],"scales":[2.0,1.0,1.0],"rotation":0.0,
                        "rows":1,"columns":1}
                }),
                json!({
                    "handle":"1B","kind":"CIRCLE","layer":"Visible",
                    "geometry":{"center":[0.0,0.0,0.0],"normal":[0.0,0.0,1.0],"radius":2.0}
                }),
                json!({
                    "handle":"1C","kind":"CIRCLE","layer":"Visible",
                    "geometry":{"center":[100.0,100.0,0.0],"normal":[0.0,0.0,1.0],"radius":2.0}
                }),
            ],
            vec![view("11", 2, json!({}))],
            vec![json!({
                "handle":"D", "name":"Block", "kind":"block", "basePoint":[5.0,5.0,0.0],
                "entities":[line("2A", "0", [5.0, 5.0, 0.0], [6.0, 5.0, 0.0])]
            })],
        );
        let result = compose_layout_viewports(&drawing, "B").unwrap();
        assert!(result.circular_geometry_tessellated);
        assert_eq!(result.segments.len(), 33);
        let block_line = &result.segments[0];
        assert_eq!(block_line.source_path, "1A/2A");
        assert_eq!(block_line.source_layer, "Visible");
        assert_eq!(block_line.start, [102.0, 52.0]);
        assert_eq!(block_line.end, [106.0, 52.0]);
        assert!(result.segments[1..].iter().all(|s| s.source_handle == "1B"));
    }

    #[test]
    fn viewport_geometry_budget_drops_an_incomplete_view() {
        let repeated_line = line("1A", "Visible", [0.0, 0.0, 0.0], [2.0, 0.0, 0.0]);
        let drawing = drawing(
            vec![repeated_line; MAX_SEGMENTS + 1],
            vec![
                view("11", 2, json!({})),
                view("12", 3, json!({})),
                line("1B", "Visible", [1.0, 2.0, 0.0], [2.0, 3.0, 0.0]),
            ],
            vec![],
        );
        let result = compose_layout_viewports(&drawing, "B").unwrap();
        assert_eq!(result.paper_segments.len(), 1);
        assert!(result.segments.is_empty());
        assert_eq!(
            result
                .viewports
                .iter()
                .map(|v| v.status)
                .collect::<Vec<_>>(),
            [
                CadViewportStatus::BudgetExceeded,
                CadViewportStatus::BudgetExceeded
            ]
        );
        assert_eq!(result.warning_counts["viewport_geometry_budget"], 1);
    }
}
