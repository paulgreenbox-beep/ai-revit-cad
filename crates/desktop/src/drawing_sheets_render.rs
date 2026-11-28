//! Bounded paper-space preview adapter for the pure drawing-sheets display list.
//!
//! This module does not resolve source drawings or reapply viewport model
//! transforms. `CompiledSheet` already owns that derivation; this adapter only
//! maps its paper-mm primitives to the existing canvas layer.

use crate::drafting_canvas::{
    AnalysisCanvasLayer, CanvasFrame, ScreenLabel, ScreenLabelPlacement, ScreenSegment,
    ScreenRaster, ScreenTriangle,
};
use cad_interop::acadsharp_viewport::{
    CadPaperRaster, CadViewportAnnotation, CadViewportAnnotationKind, CadViewportComposition,
    CadViewportAnnotationHorizontalAlignment as TextHorizontal, CadViewportAnnotationVerticalAlignment as TextVertical,
    CadViewportDimensionText, CadViewportMeasurementKind, CadViewportRect, CadViewportStatus,
};
use drafting_core::{
    Bounds2, Camera2D, DisplayOptions, EntityGeometry, GeometryLimits, Point2,
    bulge_curve,
    tessellate_geometry,
};
use drafting_interop::ImportPreview;
use drawing_sheets::{
    CompiledSheet, PaperPrimitiveGeometry, PaperRect, SheetViewport, SheetViewportId,
};
use std::collections::BTreeMap;
use std::f64::consts::TAU;
use std::sync::Arc;

pub const SHEET_CANVAS_MARGIN_PX: f64 = 24.0;
pub const MIN_SHEET_CAMERA_ZOOM: f64 = 0.125;
pub const MAX_SHEET_CAMERA_ZOOM: f64 = 32.0;
pub const PAPER_FONTS: [(&str, &str, &[u8]); 2] = [
    (
        "ibm_plex_sans_regular",
        "975dcda37d80f038dcd143c22e33ca2d97a0cc5a929aace1c749153b0fe1afa5",
        include_bytes!("../../../third_party/fonts/ibm-plex-sans/IBMPlexSans-Regular.ttf"),
    ),
    (
        "noto_sans_regular",
        "371924e7480d3d01807fdc1bd30442d0a6651e6b5ea546482f5883d613cf0419",
        include_bytes!("../../../third_party/fonts/noto-sans/NotoSans-Regular.ttf"),
    ),
];
const MAX_CANVAS_DIMENSION_PX: f64 = 32_768.0;
const MAX_PAPER_SCREEN_COORDINATE: f64 = 4_194_304.0;
const MAX_PREVIEW_ARC_SEGMENTS: usize = 256;
const MAX_PREVIEW_SEGMENTS: usize = 200_000;
const MAX_PREVIEW_TEXT_SCALARS: usize = 100_000;
const MAX_PREVIEW_TRIANGLES: usize = 400_002;
const MAX_PREVIEW_PRIMITIVES: usize = 100_000;
const MAX_ARC_CHORD_PX: f64 = 8.0;
const MAX_DWG_PREVIEW_ENTITIES: usize = 20_000;
const MAX_DWG_PREVIEW_SEGMENTS: usize = 100_000;
const MAX_DWG_PREVIEW_WORK: usize = 100_000;
const MAX_DWG_PREVIEW_SEGMENTS_PER_CURVE: usize = 4_096;
const SELECTED_VIEWPORT_COLOR: [f32; 4] = [1.0, 0.64, 0.20, 1.0];
const PAGE_BORDER_COLOR: [f32; 4] = [0.20, 0.27, 0.34, 1.0];
const PAGE_WHITE: [f32; 4] = [0.985, 0.985, 0.975, 1.0];
const RESIZE_HANDLE_SIZE_PX: f64 = 10.0;
const RESIZE_HIT_SIZE_PX: f64 = 14.0;

pub fn fit_dwg_layout(
    layout: &CadViewportComposition,
    width: f64,
    height: f64,
) -> Result<Camera2D, String> {
    if let Some(region) = layout.model_region {
        let mut camera = Camera2D::new(width, height);
        camera.fit_bounds(
            Bounds2::from_points(Point2::new(region.min[0], region.min[1]), Point2::new(region.max[0], region.max[1])),
            SHEET_CANVAS_MARGIN_PX,
        ).map_err(|error| error.to_string())?;
        return Ok(camera);
    }
    let mut bounds = None;
    let mut include = |position: [f64; 2]| {
        let point = Point2::new(position[0], position[1]);
        let next = Bounds2::from_points(point, point);
        bounds = Some(bounds.map_or(next, |previous: Bounds2| previous.union(next)));
    };
    for viewport in &layout.viewports {
        if let Some(rect) = viewport.bounds.filter(|_| viewport.status != CadViewportStatus::System) {
            include(rect.min);
            include(rect.max);
        }
    }
    for segment in &layout.paper_segments {
        include(segment.start);
        include(segment.end);
    }
    for bitmap in &layout.paper_rasters {
        include(bitmap.bounds.min);
        include(bitmap.bounds.max);
    }
    for annotation in layout.annotations.iter().filter(|annotation| annotation.viewport_handle.is_none()) {
        include(annotation.paper_anchor);
    }
    let mut camera = Camera2D::new(width, height);
    camera.fit_bounds(bounds.ok_or("В листе нет подтверждённых 2D-границ.")?, SHEET_CANVAS_MARGIN_PX)
        .map_err(|error| error.to_string())?;
    Ok(camera)
}

pub fn dwg_layout_frame(
    layout: &CadViewportComposition,
    camera: &Camera2D,
    selected: Option<usize>,
    selected_annotation: Option<usize>,
    generation: u64,
) -> CanvasFrame {
    let mut segments = Vec::new();
    let visible = camera.viewport();
    let mut line = |a: [f64; 2], b: [f64; 2], color, width| {
        let start = camera.world_to_screen(Point2::new(a[0], a[1]));
        let end = camera.world_to_screen(Point2::new(b[0], b[1]));
        if let Some(segment) = drafting_core::clip_display_segment(drafting_core::ScreenSegment { start, end }, visible) {
            segments.push(ScreenSegment { start: segment.start, end: segment.end, color, width });
        }
    };
    let layer_color = |rgb: Option<[u8; 3]>, fallback| {
        rgb.map(|[r, g, b]| [r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, 1.0])
            .unwrap_or(fallback)
    };
    for segment in &layout.segments {
        line(segment.start, segment.end, layer_color(segment.layer_color_rgb, [0.65, 0.83, 0.96, 1.0]), 1.0);
    }
    for segment in &layout.paper_segments {
        line(segment.start, segment.end, layer_color(segment.layer_color_rgb, [0.96, 0.96, 0.94, 1.0]), 1.0);
    }
    for (index, viewport) in layout.viewports.iter().enumerate() {
        let Some(rect) = viewport.bounds else { continue };
        if viewport.status == CadViewportStatus::System {
            continue;
        }
        let color = if selected == Some(index) { SELECTED_VIEWPORT_COLOR }
            else if viewport.status == CadViewportStatus::Composed { [0.35, 0.73, 0.62, 1.0] }
            else { [0.85, 0.50, 0.39, 1.0] };
        for [a, b] in dwg_viewport_edges(rect) {
            line(a, b, color, 1.2);
        }
    }
    let labels = dwg_annotation_labels(layout, camera, selected_annotation);
    let mut analysis = AnalysisCanvasLayer { labels, ..AnalysisCanvasLayer::default() };
    for bitmap in &layout.paper_rasters {
        let [min,max] = [bitmap.bounds.min,bitmap.bounds.max]
            .map(|p|camera.world_to_screen(Point2::new(p[0],p[1])));
        if min.x >= camera.viewport_width || max.x <= 0.0 || max.y >= camera.viewport_height || min.y <= 0.0 {
            continue;
        }
        analysis.rasters.push(ScreenRaster {
            rect: makepad_widgets::Rect { pos: makepad_widgets::dvec2(min.x,max.y),
                size: makepad_widgets::dvec2(max.x-min.x,min.y-max.y) },
            width: bitmap.width, height: bitmap.height, pixels: Arc::clone(&bitmap.pixels),
        });
    }
    let clip = ScreenRect {min:Point2::default(),max:Point2::new(camera.viewport_width,camera.viewport_height)};
    for fill in &layout.fills {
        let points = fill.paper_points.iter().map(|p|camera.world_to_screen(Point2::new(p[0],p[1]))).collect();
        if let Ok(polygon)=clip_convex_screen_polygon(points,clip) {
            let color=if fill.viewport_handle.is_some() {[0.65,0.83,0.96,1.0]} else {[0.96,0.96,0.94,1.0]};
            if append_stroke_triangles(&mut analysis,&polygon,color).is_err(){break;}
        }
    }
    for fill in &layout.mesh_fills {
        let points = fill.paper_points.iter()
            .map(|p| camera.world_to_screen(Point2::new(p[0], p[1])))
            .collect();
        if let Ok(polygon) = clip_convex_screen_polygon(points, clip) {
            let color = layer_color(fill.layer_color_rgb, [0.65, 0.83, 0.96, 1.0]);
            if append_stroke_triangles(&mut analysis, &polygon, color).is_err() {
                break;
            }
        }
    }
    CanvasFrame {
        snapshot_token: format!("dwg-layout:{}:{}:{generation}", layout.source_sha256, layout.layout_space_handle),
        source_generation: generation,
        model_generation: generation,
        camera_revision: camera.revision,
        segments: Arc::new(segments),
        analysis: Arc::new(analysis),
        ..CanvasFrame::default()
    }
}

pub fn dwg_annotation_measurement(annotation: &CadViewportAnnotation) -> Option<String> {
    let measurement = annotation.measurement.as_ref()?;
    let (value, unit) = match measurement.kind {
        CadViewportMeasurementKind::Radians => (measurement.value.to_degrees(), "°"),
        CadViewportMeasurementKind::DrawingUnits => (measurement.value, match measurement.model_insunits {
            Some(1) => "in", Some(2) => "ft", Some(4) => "мм", Some(5) => "см", Some(6) => "м",
            _ => "ед. DWG",
        }),
    };
    let number = format!("{value:.6}");
    let number = number.trim_end_matches('0').trim_end_matches('.');
    Some(format!("{number} {unit}"))
}

fn raster_pixel_at(bitmap: &CadPaperRaster, point: Point2) -> Option<[u8; 4]> {
    let [left, bottom] = bitmap.bounds.min;
    let [right, top] = bitmap.bounds.max;
    if !(left <= point.x && point.x < right && bottom < point.y && point.y <= top) {
        return None;
    }
    let x = ((point.x - left) / (right - left) * bitmap.width as f64) as usize;
    // Paper Y points up while PNG buffer rows start at the top.
    let y = ((top - point.y) / (top - bottom) * bitmap.height as f64) as usize;
    if x >= bitmap.width || y >= bitmap.height {
        return None;
    }
    let index = y.checked_mul(bitmap.width)?.checked_add(x)?;
    bitmap.pixels.get(index).map(|pixel| pixel.to_le_bytes())
}

fn pale_linked_raster_at(rasters: &[&CadPaperRaster], point: Point2) -> bool {
    rasters.iter().rev().find_map(|bitmap| raster_pixel_at(bitmap, point))
        .is_some_and(|[blue, green, red, alpha]| {
            alpha >= 224 && (54 * u32::from(red) + 183 * u32::from(green)
                + 19 * u32::from(blue)) >= 160 * 256
        })
}

fn dwg_annotation_labels(
    layout: &CadViewportComposition,
    camera: &Camera2D,
    selected: Option<usize>,
) -> Vec<ScreenLabel> {
    const LABEL_LIMIT: usize = 2048;
    const GLYPH_LIMIT: usize = 48_000;
    let world = camera.world_bounds();
    let Ok(fonts) = super::drawing_sheets_ui::bundled_sheet_fonts() else { return Vec::new() };
    let linked_rasters: Vec<_> = layout.paper_rasters.iter().filter(|bitmap| {
        layout.linked_paper_images.iter().any(|image| image.source_handle == bitmap.source_handle)
    }).collect();
    let mut glyphs = 0;
    let mut labels = Vec::new();
    let order = selected.into_iter().chain((0..layout.annotations.len()).filter(|index| Some(*index) != selected));
    for index in order {
        let annotation = &layout.annotations[index];
        let [x, y] = annotation.paper_anchor;
        if x < world.min.x || x > world.max.x || y < world.min.y || y > world.max.y {
            continue;
        }
        let is_dimension = annotation.kind == CadViewportAnnotationKind::Dimension;
        let chosen = selected == Some(index);
        let height = annotation.paper_height.unwrap_or(0.0) * camera.pixels_per_metre;
        if !chosen && height < 3.0 {
            continue;
        }
        if annotation.dimension_text == Some(CadViewportDimensionText::Suppressed)
            || annotation.display_text.as_deref().is_some_and(|text| text.contains('\u{fffd}')) {
            continue;
        }
        let rendered = annotation.display_text.as_deref().map(str::to_owned)
            .or_else(|| is_dimension.then(|| dwg_annotation_measurement(annotation)).flatten());
        let Some(rendered) = rendered else { continue };
        let anchor = camera.world_to_screen(Point2::new(x, y));
        let (mut clip_min, mut clip_max) = (Point2::default(), Point2::new(camera.viewport_width, camera.viewport_height));
        let clip = annotation.viewport_handle.as_deref().and_then(|id| layout.viewports.iter().find(|v| v.handle == id))
            .and_then(|v| v.bounds).or_else(|| layout.model_region.map(|r| CadViewportRect { min:r.min, max:r.max }));
        if let Some(clip) = clip {
            let [min, max] = [clip.min,clip.max].map(|p|camera.world_to_screen(Point2::new(p[0],p[1])));
            clip_min = Point2::new(min.x.max(0.0), max.y.max(0.0));
            clip_max = Point2::new(max.x.min(camera.viewport_width), min.y.min(camera.viewport_height));
        }
        let rotation = annotation.paper_rotation_radians.unwrap_or(0.0);
        let (sin, cos) = rotation.sin_cos();
        let cell_size_px = annotation.paper_cell_bounds.map(|cell| {
            let [min, max] = [cell.min, cell.max].map(|p| camera.world_to_screen(Point2::new(p[0], p[1])));
            clip_min = Point2::new(clip_min.x.max(min.x), clip_min.y.max(max.y));
            clip_max = Point2::new(clip_max.x.min(max.x), clip_max.y.min(min.y));
            (max.x - min.x, min.y - max.y)
        });
        if clip_min.x >= clip_max.x || clip_min.y >= clip_max.y { continue; }
        let mut em = if chosen && annotation.kind != CadViewportAnnotationKind::TableCell { height.max(14.0) } else { height }.min(512.0);
        let rows: Vec<_> = rendered.lines().collect();
        let mut measured = Vec::new();
        for (row, line) in rows.iter().enumerate() {
            let mut text = (*line).to_owned();
            if is_dimension && annotation.display_text.is_none() { text.insert_str(0, "≈ "); }
            if text.is_empty() { continue; }
            glyphs += text.chars().count();
            if glyphs > GLYPH_LIMIT { return labels; }
            if let Some(metrics) = fonts.measure_text(&text) {
                measured.push((row, text, metrics));
            }
        }
        let table_line_bounds = cell_size_px.and_then(|(width, height)| {
            let mut lines = measured.iter().map(|(row, _, m)| {
                let baseline = *row as f64 * 1.2;
                (m.advance, m.min_y - baseline, m.max_y - baseline)
            });
            let first = lines.next()?;
            let (advance, bottom, top) = lines.fold(first, |a, b| (a.0.max(b.0), a.1.min(b.1), a.2.max(b.2)));
            // The viewport can zoom or crop the cell without moving its text.
            // Fit the fallback glyphs to the original inner cell dimensions.
            let (width, height) = if cos.abs() > 1.0 - 1.0e-8 { (width, height) }
                else if sin.abs() > 1.0 - 1.0e-8 { (height, width) }
                else { (width.min(height) * 0.7, width.min(height) * 0.7) };
            em = em.min(width / (advance + 0.1)).min(height / (top - bottom + 0.1));
            Some((bottom, top))
        });
        if !em.is_finite() || em <= 0.0 { continue; }
        for (row, text, metrics) in measured {
            if labels.len() >= LABEL_LIMIT { return labels; }
            let dx = -em * match annotation.alignment.horizontal {
                TextHorizontal::Left => 0.0, TextHorizontal::Center => metrics.advance * 0.5, TextHorizontal::Right => metrics.advance,
            };
            let (bottom, top) = table_line_bounds.unwrap_or((metrics.min_y - (rows.len()-1) as f64 * 1.2, metrics.max_y));
            let first = match annotation.alignment.vertical {
                TextVertical::Baseline => 0.0,
                TextVertical::Bottom => bottom,
                TextVertical::Middle => (bottom + top) * 0.5,
                TextVertical::Top => top,
            };
            let dy = em * (-first - row as f64 * 1.2);
            let position = Point2::new(anchor.x + cos * dx - sin * dy, anchor.y - sin * dx - cos * dy);
            let color = if chosen || is_dimension {
                [1.0, 0.78, 0.38, 1.0]
            } else {
                // Sample beneath the rotated glyph row, since an aligned insertion point
                // can fall outside the image even when the glyphs are over it.
                let glyph_mid = em * (metrics.min_y + metrics.max_y) * 0.5;
                let bright_samples = [0.2, 0.5, 0.8].into_iter().filter(|fraction| {
                    let advance = em * metrics.advance * fraction;
                    let screen = Point2::new(position.x + cos * advance - sin * glyph_mid,
                        position.y - sin * advance - cos * glyph_mid);
                    pale_linked_raster_at(&linked_rasters, camera.screen_to_world(screen))
                }).count();
                if bright_samples >= 2 { [0.07, 0.10, 0.14, 1.0] } else { [0.99, 0.98, 0.92, 1.0] }
            };
            labels.push(ScreenLabel {
                position, text, color,
                placement: ScreenLabelPlacement::Paper { em_px: em, clockwise_radians: -rotation, clip_min, clip_max },
            });
        }
    }
    labels
}

fn dwg_viewport_edges(rect: CadViewportRect) -> [[[f64; 2]; 2]; 4] {
    let [left, bottom] = rect.min;
    let [right, top] = rect.max;
    [[rect.min, [right, bottom]], [[right, bottom], rect.max],
     [rect.max, [left, top]], [[left, top], rect.min]]
}

/// Screen-space rectangle in canvas-local logical pixels.
/// `min` is the top-left corner; `max` is the bottom-right corner.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScreenRect {
    pub min: Point2,
    pub max: Point2,
}

impl ScreenRect {
    pub fn width(self) -> f64 {
        self.max.x - self.min.x
    }

    pub fn height(self) -> f64 {
        self.max.y - self.min.y
    }

    pub fn contains(self, point: Point2) -> bool {
        point.is_finite()
            && point.x >= self.min.x
            && point.x <= self.max.x
            && point.y >= self.min.y
            && point.y <= self.max.y
    }

}

/// Fits a bottom-left-origin paper page inside a canvas while preserving its
/// aspect ratio. The paper dimensions and all canvas measurements use mm and
/// logical pixels respectively.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SheetCanvasTransform {
    paper_width_mm: f64,
    paper_height_mm: f64,
    canvas_width_px: f64,
    canvas_height_px: f64,
    pixels_per_mm: f64,
    paper_left_px: f64,
    paper_top_px: f64,
}

impl SheetCanvasTransform {
    #[cfg(test)]
    pub fn fit(
        canvas_width_px: f64,
        canvas_height_px: f64,
        paper_width_mm: f64,
        paper_height_mm: f64,
    ) -> Result<Self, String> {
        Self::fit_with_camera(
            canvas_width_px,
            canvas_height_px,
            paper_width_mm,
            paper_height_mm,
            None,
        )
    }

    /// A paper camera targets a point in paper mm and magnifies the normal fit.
    pub fn fit_with_camera(
        canvas_width_px: f64,
        canvas_height_px: f64,
        paper_width_mm: f64,
        paper_height_mm: f64,
        camera: Option<(Point2, f64)>,
    ) -> Result<Self, String> {
        if !canvas_width_px.is_finite()
            || !canvas_height_px.is_finite()
            || canvas_width_px <= 0.0
            || canvas_height_px <= 0.0
            || canvas_width_px > MAX_CANVAS_DIMENSION_PX
            || canvas_height_px > MAX_CANVAS_DIMENSION_PX
        {
            return Err("canvas bounds must be finite, positive, and at most 32768 px".into());
        }
        if !paper_width_mm.is_finite()
            || !paper_height_mm.is_finite()
            || paper_width_mm <= 0.0
            || paper_height_mm <= 0.0
        {
            return Err("paper dimensions must be finite and positive".into());
        }
        let available_width = canvas_width_px - 2.0 * SHEET_CANVAS_MARGIN_PX;
        let available_height = canvas_height_px - 2.0 * SHEET_CANVAS_MARGIN_PX;
        if available_width <= 0.0 || available_height <= 0.0 {
            return Err("canvas is too small for the 24 px paper margin".into());
        }

        let (center_mm, zoom) = camera.unwrap_or((
            Point2::new(paper_width_mm * 0.5, paper_height_mm * 0.5),
            1.0,
        ));
        if !center_mm.is_finite() || !(MIN_SHEET_CAMERA_ZOOM..=MAX_SHEET_CAMERA_ZOOM).contains(&zoom) {
            return Err("paper camera center or zoom is outside the preview range".into());
        }
        let pixels_per_mm =
            (available_width / paper_width_mm).min(available_height / paper_height_mm) * zoom;
        let paper_screen_width = paper_width_mm * pixels_per_mm;
        let paper_screen_height = paper_height_mm * pixels_per_mm;
        let paper_left_px = canvas_width_px * 0.5 - center_mm.x * pixels_per_mm;
        let paper_top_px = canvas_height_px * 0.5 - (paper_height_mm - center_mm.y) * pixels_per_mm;
        if ![
            pixels_per_mm,
            paper_screen_width,
            paper_screen_height,
        ]
        .iter()
        .all(|value| value.is_finite() && *value > 0.0)
            || ![
                paper_left_px,
                paper_left_px + paper_screen_width,
                paper_top_px,
                paper_top_px + paper_screen_height,
            ]
            .iter()
            .all(|edge| edge.abs() <= MAX_PAPER_SCREEN_COORDINATE)
        {
            return Err("paper-to-canvas transform is outside the finite display range".into());
        }

        Ok(Self {
            paper_width_mm,
            paper_height_mm,
            canvas_width_px,
            canvas_height_px,
            pixels_per_mm,
            paper_left_px,
            paper_top_px,
        })
    }

    pub fn pixels_per_mm(&self) -> f64 {
        self.pixels_per_mm
    }

    pub fn canvas_size_px(&self) -> Point2 {
        Point2::new(self.canvas_width_px, self.canvas_height_px)
    }

    /// Converts paper mm to canvas-local logical pixels. Paper Y points up;
    /// screen Y points down. Points outside the paper are left unclipped.
    pub fn to_screen(&self, paper_mm: Point2) -> Result<Point2, String> {
        if !paper_mm.is_finite() {
            return Err("paper point must be finite".into());
        }
        let screen = Point2::new(
            self.paper_left_px + paper_mm.x * self.pixels_per_mm,
            self.paper_top_px
                + (self.paper_height_mm - paper_mm.y) * self.pixels_per_mm,
        );
        if !screen.is_finite() {
            return Err("paper point projects outside the finite screen range".into());
        }
        Ok(screen)
    }

    /// Converts canvas-local logical pixels back to bottom-left-origin paper mm.
    /// Coordinates outside the paper are left unclipped.
    pub fn from_screen(&self, screen_px: Point2) -> Result<Point2, String> {
        if !screen_px.is_finite() {
            return Err("screen point must be finite".into());
        }
        let paper = Point2::new(
            (screen_px.x - self.paper_left_px) / self.pixels_per_mm,
            self.paper_height_mm
                - (screen_px.y - self.paper_top_px) / self.pixels_per_mm,
        );
        if !paper.is_finite() {
            return Err("screen point maps outside the finite paper range".into());
        }
        Ok(paper)
    }

    pub fn paper_rect(&self) -> ScreenRect {
        ScreenRect {
            min: Point2::new(self.paper_left_px, self.paper_top_px),
            max: Point2::new(
                self.paper_left_px + self.paper_width_mm * self.pixels_per_mm,
                self.paper_top_px + self.paper_height_mm * self.pixels_per_mm,
            ),
        }
    }

    /// Projects `[x_mm, y_mm, width_mm, height_mm]` paper rectangles. The
    /// rectangle is not clipped; the caller applies the source plan's clip.
    pub fn viewport_rect(&self, rect_mm: [f64; 4]) -> Result<ScreenRect, String> {
        let [x_mm, y_mm, width_mm, height_mm] = rect_mm;
        if !rect_mm.iter().all(|value| value.is_finite())
            || width_mm <= 0.0
            || height_mm <= 0.0
        {
            return Err("paper rectangle must be finite with positive width and height".into());
        }
        let right_mm = x_mm + width_mm;
        let top_mm = y_mm + height_mm;
        if !right_mm.is_finite() || !top_mm.is_finite() {
            return Err("paper rectangle bounds overflow".into());
        }
        let top_left = self.to_screen(Point2::new(x_mm, top_mm))?;
        let bottom_right = self.to_screen(Point2::new(right_mm, y_mm))?;
        Ok(ScreenRect {
            min: Point2::new(top_left.x.min(bottom_right.x), top_left.y.min(bottom_right.y)),
            max: Point2::new(top_left.x.max(bottom_right.x), top_left.y.max(bottom_right.y)),
        })
    }

    pub fn hit_viewport_rect(&self, rect_mm: [f64; 4], screen_px: Point2) -> bool {
        self.viewport_rect(rect_mm)
            .is_ok_and(|rect| rect.contains(screen_px))
    }

    fn rect_from_paper_rect(&self, rect: &PaperRect) -> Result<ScreenRect, String> {
        self.viewport_rect([rect.x_mm, rect.y_mm, rect.width_mm, rect.height_mm])
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SheetViewportHit {
    Viewport(SheetViewportId),
    Resize(SheetViewportId),
}

#[derive(Clone, Debug)]
pub struct PreviewFrame {
    pub frame: CanvasFrame,
    pub transform: SheetCanvasTransform,
    /// Explicit preview limits; this is not a print/PDF fidelity claim.
    pub limitations: Vec<String>,
}

fn visible_paper_rect(transform: &SheetCanvasTransform) -> ScreenRect {
    let mut rect = transform.paper_rect();
    let canvas = transform.canvas_size_px();
    rect.min.x = rect.min.x.max(0.0);
    rect.min.y = rect.min.y.max(0.0);
    rect.max.x = rect.max.x.min(canvas.x);
    rect.max.y = rect.max.y.min(canvas.y);
    rect
}

fn paper_clip_rect(
    transform: &SheetCanvasTransform,
    clip_mm: Option<&PaperRect>,
) -> Result<Option<ScreenRect>, String> {
    let mut rect = visible_paper_rect(transform);
    if let Some(clip_mm) = clip_mm {
        let clip = transform.rect_from_paper_rect(clip_mm)?;
        rect.min.x = rect.min.x.max(clip.min.x);
        rect.min.y = rect.min.y.max(clip.min.y);
        rect.max.x = rect.max.x.min(clip.max.x);
        rect.max.y = rect.max.y.min(clip.max.y);
    }
    Ok((rect.max.x > rect.min.x && rect.max.y > rect.min.y).then_some(rect))
}

/// Clip the area of the original butt-capped stroke, never its centreline.
/// A convex quad clipped by four AABB edges has at most eight vertices.
fn clipped_stroke_polygon(
    start: Point2,
    end: Point2,
    width_px: f64,
    clip: ScreenRect,
) -> Result<Vec<Point2>, String> {
    if !start.is_finite() || !end.is_finite() || !width_px.is_finite() || width_px <= 0.0
        || !clip.min.is_finite() || !clip.max.is_finite()
        || clip.width() <= 0.0 || clip.height() <= 0.0
    {
        return Err("stroke or clip is outside the finite preview range".into());
    }
    let dx = end.x - start.x;
    let dy = end.y - start.y;
    let length = dx.hypot(dy);
    if !length.is_finite() { return Err("stroke direction overflows the preview range".into()); }
    if length == 0.0 { return Ok(Vec::new()); } // PDF butt caps have no zero-length ink.
    let half = width_px * 0.5;
    let nx = -(dy / length) * half;
    let ny = (dx / length) * half;
    let polygon = vec![
        Point2::new(start.x + nx, start.y + ny),
        Point2::new(end.x + nx, end.y + ny),
        Point2::new(end.x - nx, end.y - ny),
        Point2::new(start.x - nx, start.y - ny),
    ];
    clip_convex_screen_polygon(polygon,clip)
}

fn clip_convex_screen_polygon(mut polygon: Vec<Point2>, clip: ScreenRect) -> Result<Vec<Point2>, String> {
    if polygon.len()>8 || polygon.iter().any(|point|!point.is_finite()) {return Err("Invalid convex preview polygon".into());}
    for (axis, boundary, keep_greater) in [
        (0, clip.min.x, true), (0, clip.max.x, false),
        (1, clip.min.y, true), (1, clip.max.y, false),
    ] {
        if polygon.is_empty() { break; }
        let mut output = Vec::with_capacity(8);
        let coord = |p: Point2| if axis == 0 { p.x } else { p.y };
        let inside = |p: Point2| if keep_greater { coord(p) >= boundary } else { coord(p) <= boundary };
        let mut previous = *polygon.last().unwrap();
        let mut previous_inside = inside(previous);
        for current in polygon {
            let current_inside = inside(current);
            if current_inside != previous_inside {
                let a = coord(previous);
                let b = coord(current);
                let denominator = b - a;
                if !denominator.is_finite() || denominator == 0.0 {
                    return Err("stroke clipping intersection is outside the finite range".into());
                }
                let t = ((boundary - a) / denominator).clamp(0.0, 1.0);
                // Convex interpolation avoids overflowing current-previous on
                // the other axis when two finite source coordinates straddle it.
                let mut point = Point2::new(
                    previous.x * (1.0 - t) + current.x * t,
                    previous.y * (1.0 - t) + current.y * t,
                );
                if axis == 0 { point.x = boundary; } else { point.y = boundary; }
                if !point.is_finite() { return Err("stroke clipping produced a non-finite vertex".into()); }
                if output.last() != Some(&point) { output.push(point); }
            }
            if current_inside && output.last() != Some(&current) { output.push(current); }
            previous = current;
            previous_inside = current_inside;
        }
        if output.len() > 1 && output.first() == output.last() { output.pop(); }
        if output.len() > 12 { return Err("stroke clipping polygon budget exceeded".into()); }
        polygon = output;
    }
    // Remove only round-off excursions after the exact clip intersections.
    for point in &mut polygon {
        point.x = point.x.clamp(clip.min.x, clip.max.x);
        point.y = point.y.clamp(clip.min.y, clip.max.y);
    }
    Ok(polygon)
}

fn append_stroke_triangles(
    layer: &mut AnalysisCanvasLayer,
    polygon: &[Point2],
    color: [f32; 4],
) -> Result<(), String> {
    if polygon.len() < 3 { return Ok(()); }
    if polygon.len() > 8 { return Err("stroke triangulation polygon budget exceeded".into()); }
    let first = polygon[0];
    for pair in polygon[1..].windows(2) {
        let a = pair[0];
        let b = pair[1];
        let twice_area = (a.x-first.x)*(b.y-first.y) - (a.y-first.y)*(b.x-first.x);
        if !twice_area.is_finite() { return Err("stroke triangle area overflows".into()); }
        if twice_area == 0.0 { continue; }
        if layer.triangles.len() >= MAX_PREVIEW_TRIANGLES {
            return Err("paper preview exceeds its 400002-triangle work limit".into());
        }
        layer.triangles.push(ScreenTriangle { vertices: [first, a, b], color });
    }
    Ok(())
}

fn push_segment(
    layer: &mut AnalysisCanvasLayer,
    transform: &SheetCanvasTransform,
    start_mm: Point2,
    end_mm: Point2,
    color_rgb: [f64; 3],
    width_mm: f64,
    clip_mm: Option<&PaperRect>,
    limitations: &mut Vec<String>,
    segment_work: &mut usize,
) -> Result<(), String> {
    if *segment_work >= MAX_PREVIEW_SEGMENTS {
        return Err("paper preview exceeds its 200000-stroke work limit".into());
    }
    *segment_work += 1; // Charge even fully clipped strokes before allocation.
    if color_rgb
        .iter()
        .any(|channel| !channel.is_finite() || !(0.0..=1.0).contains(channel))
        || !width_mm.is_finite()
        || width_mm <= 0.0
    {
        return Err("compiled paper primitive has invalid print style".into());
    }
    let width_px = width_mm * transform.pixels_per_mm();
    if !width_px.is_finite() || width_px <= 0.0 {
        return Err("paper line width is outside the finite preview range".into());
    }
    let Some(clip) = paper_clip_rect(transform, clip_mm)? else { return Ok(()); };
    let polygon = clipped_stroke_polygon(transform.to_screen(start_mm)?, transform.to_screen(end_mm)?, width_px, clip)?;
    append_stroke_triangles(layer, &polygon, [color_rgb[0] as f32, color_rgb[1] as f32, color_rgb[2] as f32, 1.0])?;
    if !polygon.is_empty() {
        push_limitation(limitations, "Paper strokes use clipped triangle fills; antialiasing and subpixel slivers can differ from PDF rasterization.");
    }
    Ok(())
}

fn push_limitation(limitations: &mut Vec<String>, message: &str) {
    if !limitations.iter().any(|existing| existing == message) {
        limitations.push(message.to_owned());
    }
}

/// Creates the page fill and its border. In `DraftingCanvas` the analysis layer
/// is drawn before the model and overlay lists, so this white fill stays behind
/// the compiled vector preview.
pub fn paper_background(transform: &SheetCanvasTransform) -> AnalysisCanvasLayer {
    let rect = transform.paper_rect();
    let top_left = rect.min;
    let top_right = Point2::new(rect.max.x, rect.min.y);
    let bottom_right = rect.max;
    let bottom_left = Point2::new(rect.min.x, rect.max.y);
    let visible = visible_paper_rect(transform);
    let triangles = if visible.width() > 0.0 && visible.height() > 0.0 {
        let top_left = visible.min;
        let top_right = Point2::new(visible.max.x, visible.min.y);
        let bottom_right = visible.max;
        let bottom_left = Point2::new(visible.min.x, visible.max.y);
        vec![
            ScreenTriangle {
                vertices: [top_left, top_right, bottom_right],
                color: PAGE_WHITE,
            },
            ScreenTriangle {
                vertices: [top_left, bottom_right, bottom_left],
                color: PAGE_WHITE,
            },
        ]
    } else {
        Vec::new()
    };
    AnalysisCanvasLayer {
        rasters: Vec::new(),
        triangles,
        segments: vec![
            ScreenSegment {
                start: top_left,
                end: top_right,
                color: PAGE_BORDER_COLOR,
                width: 1.0,
            },
            ScreenSegment {
                start: top_right,
                end: bottom_right,
                color: PAGE_BORDER_COLOR,
                width: 1.0,
            },
            ScreenSegment {
                start: bottom_right,
                end: bottom_left,
                color: PAGE_BORDER_COLOR,
                width: 1.0,
            },
            ScreenSegment {
                start: bottom_left,
                end: top_left,
                color: PAGE_BORDER_COLOR,
                width: 1.0,
            },
        ],
        labels: Vec::new(),
    }
}

fn render_text(
    layer: &mut AnalysisCanvasLayer,
    transform: &SheetCanvasTransform,
    origin_mm: Point2,
    text: &str,
    height_mm: f64,
    rotation_rad: f64,
    color_rgb: [f64; 3],
    clip_mm: Option<&PaperRect>,
    limitations: &mut Vec<String>,
    text_work: &mut usize,
) -> Result<(), String> {
    if !origin_mm.is_finite() || text.len() > drawing_sheets::MAX_TEXT_BYTES
        || !height_mm.is_finite()
        || height_mm <= 0.0
        || !rotation_rad.is_finite()
        || color_rgb
            .iter()
            .any(|channel| !channel.is_finite() || !(0.0..=1.0).contains(channel))
    {
        return Err("compiled paper text has invalid dimensions, rotation or color".into());
    }
    let em_px = height_mm * transform.pixels_per_mm();
    if !em_px.is_finite() || em_px <= 0.0 {
        return Err("paper text height is outside the finite preview range".into());
    }
    let position = transform.to_screen(origin_mm)?;
    let Some(clip) = paper_clip_rect(transform, clip_mm)? else {
        return Ok(());
    };
    if text.is_empty() {
        return Ok(());
    }
    if em_px > MAX_PAPER_SCREEN_COORDINATE
        || position.x.abs().max(position.y.abs()) > MAX_PAPER_SCREEN_COORDINATE
    {
        push_limitation(
            limitations,
            "Часть надписей выходит за диапазон экранных координат предпросмотра.",
        );
        return Ok(());
    }
    let scalar_count = text.chars().count();
    if scalar_count > MAX_PREVIEW_TEXT_SCALARS - *text_work {
        push_limitation(
            limitations,
            "Достигнут предел предпросмотра в 100 000 символов. Часть надписей пропущена.",
        );
        return Ok(());
    }
    *text_work += scalar_count;
    layer.labels.push(ScreenLabel {
        position,
        text: text.to_owned(),
        color: [color_rgb[0] as f32, color_rgb[1] as f32, color_rgb[2] as f32, 1.0],
        placement: ScreenLabelPlacement::Paper {
            em_px,
            clockwise_radians: -(rotation_rad % TAU),
            clip_min: clip.min,
            clip_max: clip.max,
        },
    });
    push_limitation(
        limitations,
        "Надписи используют глифы IBM Plex Sans и Noto Sans на базовой линии PDF. Сглаживание и порядок наложения могут отличаться от PDF.",
    );
    Ok(())
}

fn render_primitive(
    layer: &mut AnalysisCanvasLayer,
    transform: &SheetCanvasTransform,
    primitive: &drawing_sheets::PaperPrimitive,
    limitations: &mut Vec<String>,
    segment_work: &mut usize,
    text_work: &mut usize,
) -> Result<(), String> {
    let clip_mm = primitive.clip_mm.as_ref();
    match &primitive.geometry {
        PaperPrimitiveGeometry::Fill { points_mm } => {
            let Some(clip)=paper_clip_rect(transform,clip_mm)? else {return Ok(());};
            let points=points_mm.iter().map(|point|transform.to_screen(*point)).collect::<Result<Vec<_>,_>>()?;
            let polygon=clip_convex_screen_polygon(points,clip)?;
            let [r,g,b]=primitive.style.color_rgb.map(|channel|channel as f32);
            append_stroke_triangles(layer,&polygon,[r,g,b,1.0])
        }
        PaperPrimitiveGeometry::Line { start_mm, end_mm } => push_segment(
            layer,
            transform,
            *start_mm,
            *end_mm,
            primitive.style.color_rgb,
            primitive.style.line_width_mm,
            clip_mm,
            limitations,
            segment_work,
        ),
        PaperPrimitiveGeometry::Arc {
            center_mm,
            radius_mm,
            start_angle_rad,
            sweep_angle_rad,
        } => {
            if !center_mm.is_finite()
                || !radius_mm.is_finite()
                || *radius_mm < 0.0
                || !start_angle_rad.is_finite()
                || !sweep_angle_rad.is_finite()
            {
                return Err("compiled paper arc is outside the finite preview range".into());
            }
            if *radius_mm == 0.0 || *sweep_angle_rad == 0.0 {
                return Ok(());
            }
            push_limitation(limitations, "Arc strokes use butt-ended chord polygons; joins and curvature differ from the continuous PDF curve.");
            let length_px = *radius_mm * sweep_angle_rad.abs() * transform.pixels_per_mm();
            let required_segments = (length_px / MAX_ARC_CHORD_PX).ceil();
            let steps = if !required_segments.is_finite()
                || required_segments > MAX_PREVIEW_ARC_SEGMENTS as f64
            {
                push_limitation(
                    limitations,
                    "Some paper arcs use the 256-segment preview cap and may appear coarser.",
                );
                MAX_PREVIEW_ARC_SEGMENTS
            } else {
                (required_segments as usize).clamp(1, MAX_PREVIEW_ARC_SEGMENTS)
            };
            // A short full turn still needs distinct chord endpoints. Arc
            // length alone could otherwise collapse a small circle to a point.
            let angular_steps = (sweep_angle_rad.abs() / std::f64::consts::FRAC_PI_4)
                .ceil().clamp(1.0, MAX_PREVIEW_ARC_SEGMENTS as f64) as usize;
            let steps = steps.max(angular_steps);
            let mut previous: Option<Point2> = None;
            for index in 0..=steps {
                let t = index as f64 / steps as f64;
                let angle = *start_angle_rad + *sweep_angle_rad * t;
                let point = Point2::new(
                    center_mm.x + radius_mm * angle.cos(),
                    center_mm.y + radius_mm * angle.sin(),
                );
                if !point.is_finite() {
                    return Err("compiled paper arc point is outside the finite preview range".into());
                }
                if let Some(start) = previous {
                    push_segment(
                        layer,
                        transform,
                        start,
                        point,
                        primitive.style.color_rgb,
                        primitive.style.line_width_mm,
                        clip_mm,
                        limitations,
                        segment_work,
                    )?;
                }
                previous = Some(point);
            }
            Ok(())
        }
        PaperPrimitiveGeometry::Text {
            origin_mm,
            text,
            height_mm,
            rotation_rad,
        } => render_text(
            layer,
            transform,
            *origin_mm,
            text,
            *height_mm,
            *rotation_rad,
            primitive.style.color_rgb,
            clip_mm,
            limitations,
            text_work,
        ),
    }
}

fn append_rect_outline(layer: &mut AnalysisCanvasLayer, rect: ScreenRect, width: f32) {
    let tl = rect.min;
    let tr = Point2::new(rect.max.x, rect.min.y);
    let br = rect.max;
    let bl = Point2::new(rect.min.x, rect.max.y);
    for (start, end) in [(tl, tr), (tr, br), (br, bl), (bl, tl)] {
        layer.segments.push(ScreenSegment {
            start,
            end,
            color: SELECTED_VIEWPORT_COLOR,
            width,
        });
    }
}

fn append_resize_handle(layer: &mut AnalysisCanvasLayer, rect: ScreenRect) {
    let anchor = rect.max;
    let half = RESIZE_HANDLE_SIZE_PX * 0.5;
    let handle = ScreenRect {
        min: Point2::new(anchor.x - half, anchor.y - half),
        max: Point2::new(anchor.x + half, anchor.y + half),
    };
    append_rect_outline(layer, handle, 1.5);
}

/// Compiles paper primitives to the existing canvas presentation layer. The
/// pure sheet compiler remains the only authority for source drawing geometry,
/// viewport transforms and source-plan clipping.
#[cfg(test)]
pub fn preview_frame(
    page: &CompiledSheet,
    selected: Option<&SheetViewport>,
    width_px: f64,
    height_px: f64,
    document_revision: u64,
    generation: u64,
) -> Result<PreviewFrame, String> {
    preview_frame_with_camera(
        page,
        selected,
        width_px,
        height_px,
        document_revision,
        generation,
        None,
    )
}

/// Projects the compiled sheet with an optional view-only paper camera.
pub fn preview_frame_with_camera(
    page: &CompiledSheet,
    selected: Option<&SheetViewport>,
    width_px: f64,
    height_px: f64,
    document_revision: u64,
    generation: u64,
    camera: Option<(Point2, f64)>,
) -> Result<PreviewFrame, String> {
    if page.primitives.len() > MAX_PREVIEW_PRIMITIVES {
        return Err("paper preview exceeds its 100000-primitive input limit".into());
    }
    let transform = SheetCanvasTransform::fit_with_camera(
        width_px,
        height_px,
        page.paper_width_mm,
        page.paper_height_mm,
        camera,
    )?;
    let mut analysis = paper_background(&transform);
    let mut limitations = Vec::new();
    let mut segment_work = 0;
    let mut text_work = 0;
    for primitive in &page.primitives {
        render_primitive(
            &mut analysis,
            &transform,
            primitive,
            &mut limitations,
            &mut segment_work,
            &mut text_work,
        )?;
    }
    if let Some(selected) = selected {
        let rect = transform.rect_from_paper_rect(&selected.rect_mm)?;
        append_rect_outline(&mut analysis, rect, 2.0);
        append_resize_handle(&mut analysis, rect);
    }

    let mut snapshot_token = format!(
        "sheet-preview:{}:d{}:g{}:w{:x}:h{:x}",
        page.sheet_id.get(),
        document_revision,
        generation,
        width_px.to_bits(),
        height_px.to_bits(),
    );
    if let Some((center, zoom)) = camera {
        snapshot_token.push_str(&format!(
            ":cx{:x}:cy{:x}:z{:x}",
            center.x.to_bits(),
            center.y.to_bits(),
            zoom.to_bits(),
        ));
    }
    let frame = CanvasFrame {
        snapshot_token,
        source_generation: generation,
        model_generation: generation,
        document_revision,
        camera_revision: generation,
        segments: Arc::new(Vec::new()),
        highlights: Arc::new(Vec::new()),
        preview: Vec::new(),
        crosshair: None,
        analysis: Arc::new(analysis),
        ..CanvasFrame::default()
    };
    Ok(PreviewFrame {
        frame,
        transform,
        limitations,
    })
}

fn curve_work_bound(
    radius: f64,
    sweep_angle: f64,
    camera: &Camera2D,
    options: &DisplayOptions,
) -> Result<usize, String> {
    let radius_px = radius * camera.pixels_per_metre * options.dpi_factor;
    if !radius_px.is_finite() || !sweep_angle.is_finite() {
        return Err("import preview curve work bound is non-finite".into());
    }
    let max_angle = 4.0
        * (options.pixel_error / (2.0 * radius_px))
            .clamp(0.0, 1.0)
            .sqrt()
            .asin();
    let needed = (sweep_angle.abs() / max_angle.max(f64::MIN_POSITIVE)).ceil();
    let minimum = if sweep_angle.abs() >= TAU - 1e-12 {
        4
    } else {
        1
    };
    if !needed.is_finite() || needed > options.max_segments_per_curve as f64 {
        return Err("import preview curve exceeds its per-curve tessellation budget".into());
    }
    let count = (needed as usize).max(minimum);
    if count > options.max_segments_per_curve {
        return Err("import preview curve minimum exceeds its tessellation budget".into());
    }
    Ok(count)
}

fn geometry_work_bound(
    geometry: &EntityGeometry,
    camera: &Camera2D,
    options: &DisplayOptions,
) -> Result<usize, String> {
    match geometry {
        EntityGeometry::Line { .. } => Ok(1),
        EntityGeometry::Circle { radius, .. } => {
            curve_work_bound(*radius, TAU, camera, options)
        }
        EntityGeometry::Arc {
            radius,
            sweep_angle,
            ..
        } => curve_work_bound(*radius, *sweep_angle, camera, options),
        EntityGeometry::Polyline { vertices, closed } => {
            if vertices.len() < 2 {
                return Err("import preview contains a degenerate polyline".into());
            }
            let edge_count = if *closed {
                vertices.len()
            } else {
                vertices.len() - 1
            };
            let mut bound = 0usize;
            for index in 0..edge_count {
                let a = vertices[index];
                let b = vertices[(index + 1) % vertices.len()];
                let edge_bound = match bulge_curve(a.point, b.point, a.bulge)
                    .map_err(|error| error.to_string())?
                {
                    Some(arc) => curve_work_bound(arc.radius, arc.sweep_angle, camera, options)?,
                    None => 1,
                };
                bound = bound
                    .checked_add(edge_bound)
                    .ok_or_else(|| "import preview work bound overflow".to_string())?;
            }
            Ok(bound)
        }
    }
}

fn finite_bounds(bounds: Bounds2) -> bool {
    bounds.min.is_finite()
        && bounds.max.is_finite()
        && bounds.min.x <= bounds.max.x
        && bounds.min.y <= bounds.max.y
}

/// Builds a transient preview from the already unit-resolved 2D entities in an
/// import result. It does not create a Document or alter the caller-owned loss
/// report. The supported preview is limited to ImportPreview's 2D entity set;
/// caller keeps and presents `ImportPreview.report` as the import LOSS_REPORT.
/// Import geometry is already converted to metres by `import_preview`; its unit
/// scale is validated here and is deliberately not applied a second time. For a
/// DWG wrapper, `source.sha256` may identify the original DWG while
/// `ImportPreview.source_hash` and `report.source_sha256` identify its converted
/// DXF bytes; the host envelope owns the original-file guard and provenance.
pub fn dwg_preview_frame(
    preview: &ImportPreview,
    width: f64,
    height: f64,
    generation: u64,
) -> Result<CanvasFrame, String> {
    if preview.decision_required {
        return Err("import preview requires a unit decision before display".into());
    }
    if preview.entities.len() > MAX_DWG_PREVIEW_ENTITIES {
        return Err("import preview exceeds its 20000-entity display limit".into());
    }
    if !width.is_finite()
        || !height.is_finite()
        || width <= 0.0
        || height <= 0.0
        || width > MAX_CANVAS_DIMENSION_PX
        || height > MAX_CANVAS_DIMENSION_PX
        || width <= 2.0 * SHEET_CANVAS_MARGIN_PX
        || height <= 2.0 * SHEET_CANVAS_MARGIN_PX
    {
        return Err("import preview canvas dimensions must be finite, positive, and bounded".into());
    }

    let source = preview
        .source
        .as_ref()
        .ok_or_else(|| "import preview has no resolved source metadata".to_string())?;
    source.validate().map_err(|error| error.to_string())?;
    if source.name != preview.source_name
        || preview.report.source_sha256.as_deref() != Some(preview.source_hash.as_str())
        || preview.report.unit_resolution.as_ref() != Some(&source.unit_resolution)
    {
        return Err("import preview source metadata or unit resolution is unresolved/inconsistent".into());
    }

    let mut visible_layers = BTreeMap::new();
    for layer in &preview.layers {
        layer.style.validate().map_err(|error| error.to_string())?;
        let key = layer.name.to_ascii_lowercase();
        if key.trim().is_empty() || visible_layers.insert(key, layer.visible).is_some() {
            return Err("import preview has an empty or duplicate layer name".into());
        }
    }

    let mut visible_bounds: Option<Bounds2> = None;
    for entity in &preview.entities {
        entity.style.validate().map_err(|error| error.to_string())?;
        entity
            .geometry
            .validate(GeometryLimits::default())
            .map_err(|error| error.to_string())?;
        let bounds = entity
            .geometry
            .bounds()
            .map_err(|error| error.to_string())?;
        if !finite_bounds(bounds) {
            return Err("import preview contains non-finite geometry bounds".into());
        }
        let visible = visible_layers
            .get(&entity.layer_name.to_ascii_lowercase())
            .copied()
            .ok_or_else(|| format!("import preview entity references missing layer {:?}", entity.layer_name))?;
        if visible {
            visible_bounds = Some(visible_bounds.map_or(bounds, |old| old.union(bounds)));
        }
    }
    let bounds = visible_bounds.ok_or_else(|| "import preview has no visible 2D geometry".to_string())?;
    if !finite_bounds(bounds) {
        return Err("visible import preview bounds are non-finite".into());
    }

    let mut camera = Camera2D::new(width, height);
    camera
        .fit_bounds(bounds, SHEET_CANVAS_MARGIN_PX)
        .map_err(|error| error.to_string())?;
    let camera_bounds = camera.world_bounds();
    if !finite_bounds(camera_bounds) {
        return Err("fitted import preview camera has non-finite world bounds".into());
    }

    let mut options = DisplayOptions {
        generation,
        max_segments_per_curve: MAX_DWG_PREVIEW_SEGMENTS_PER_CURVE,
        ..DisplayOptions::default()
    };
    let mut work_total = 0usize;
    let mut segment_total = 0usize;
    let mut screen_segments = Vec::new();
    for entity in &preview.entities {
        let visible = visible_layers
            .get(&entity.layer_name.to_ascii_lowercase())
            .copied()
            .unwrap_or(false);
        if !visible {
            continue;
        }
        let entity_bounds = entity
            .geometry
            .bounds()
            .map_err(|error| error.to_string())?;
        if !entity_bounds.intersects(camera_bounds) {
            continue;
        }
        let work_bound = geometry_work_bound(&entity.geometry, &camera, &options)?;
        let remaining_work = MAX_DWG_PREVIEW_WORK.saturating_sub(work_total);
        if work_bound == 0 || work_bound > remaining_work {
            return Err("import preview exceeds its 100000-unit global tessellation work limit".into());
        }
        // Reserve the source tessellator's generated-segment work before each
        // call, so cumulative clipped and visible curve work stays bounded.
        options.max_primitives = work_bound;
        let projected = tessellate_geometry(&entity.geometry, &camera, &options)
            .map_err(|error| error.to_string())?;
        work_total = work_total
            .checked_add(work_bound)
            .ok_or_else(|| "import preview work total overflow".to_string())?;
        segment_total = segment_total
            .checked_add(projected.len())
            .ok_or_else(|| "import preview segment total overflow".to_string())?;
        if segment_total > MAX_DWG_PREVIEW_SEGMENTS {
            return Err("import preview exceeds its 100000-segment display limit".into());
        }
        for segment in projected {
            if !segment.start.is_finite() || !segment.end.is_finite() {
                return Err("tessellated import preview contains non-finite screen coordinates".into());
            }
            screen_segments.push(ScreenSegment {
                start: segment.start,
                end: segment.end,
                color: entity.style.color,
                width: entity.style.width_px as f32,
            });
        }
    }
    if screen_segments.is_empty() {
        return Err("import preview produced no visible 2D display segments".into());
    }

    let snapshot_token = format!(
        "dwg-preview:{}:g{}:w{:x}:h{:x}",
        preview.source_hash,
        generation,
        width.to_bits(),
        height.to_bits(),
    );
    Ok(CanvasFrame {
        snapshot_token,
        source_generation: generation,
        model_generation: generation,
        document_revision: 0,
        camera_revision: camera.revision,
        segments: Arc::new(screen_segments),
        highlights: Arc::new(Vec::new()),
        preview: Vec::new(),
        crosshair: None,
        analysis: Arc::new(AnalysisCanvasLayer::default()),
        ..CanvasFrame::default()
    })
}

/// Hit-tests viewports from topmost to bottommost. The lower-right handle has
/// priority over the viewport body and uses a slightly wider target.
pub fn hit_test_viewports(
    transform: &SheetCanvasTransform,
    viewports: &[SheetViewport],
    screen_px: Point2,
) -> Option<SheetViewportHit> {
    if !screen_px.is_finite() {
        return None;
    }
    for viewport in viewports.iter().rev() {
        let Ok(rect) = transform.rect_from_paper_rect(&viewport.rect_mm) else {
            continue;
        };
        let anchor = rect.max;
        let half = RESIZE_HIT_SIZE_PX * 0.5;
        let resize_hit = ScreenRect {
            min: Point2::new(anchor.x - half, anchor.y - half),
            max: Point2::new(anchor.x + half, anchor.y + half),
        };
        if resize_hit.contains(screen_px) {
            return Some(SheetViewportHit::Resize(viewport.id));
        }
        if rect.contains(screen_px) {
            return Some(SheetViewportHit::Viewport(viewport.id));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linked_raster_contrast_uses_top_down_bgra_and_respects_bounds() {
        let raster = CadPaperRaster {
            bounds: CadViewportRect { min: [10.0, 20.0], max: [14.0, 24.0] },
            source_handle: "AB".to_owned(),
            width: 2,
            height: 2,
            pixels: Arc::from([0xff00ff00, 0x00ffffff, 0xffff0000, 0xff010203]),
        };
        assert!(pale_linked_raster_at(&[&raster], Point2::new(11.0, 23.0)));
        assert!(!pale_linked_raster_at(&[&raster], Point2::new(13.0, 23.0)));
        assert!(!pale_linked_raster_at(&[&raster], Point2::new(11.0, 21.0)));
        assert!(!pale_linked_raster_at(&[&raster], Point2::new(15.0, 23.0)));
        assert!(!pale_linked_raster_at(&[], Point2::new(11.0, 23.0)));
    }

    #[test]
    fn paper_transform_preserves_bottom_left_origin_and_round_trips() {
        let transform = SheetCanvasTransform::fit(600.0, 600.0, 420.0, 297.0).unwrap();
        let page = transform.paper_rect();
        let origin = transform.to_screen(Point2::new(0.0, 0.0)).unwrap();
        let top_right = transform.to_screen(Point2::new(420.0, 297.0)).unwrap();

        assert!((origin.x - page.min.x).abs() < 1e-9);
        assert!((origin.y - page.max.y).abs() < 1e-9);
        assert!((top_right.x - page.max.x).abs() < 1e-9);
        assert!((top_right.y - page.min.y).abs() < 1e-9);
        assert!((page.min.y - SHEET_CANVAS_MARGIN_PX).abs() > 1.0); // vertical letterbox

        let point = Point2::new(137.25, 88.5);
        let round_trip = transform.from_screen(transform.to_screen(point).unwrap()).unwrap();
        assert!((round_trip.x - point.x).abs() < 1e-9);
        assert!((round_trip.y - point.y).abs() < 1e-9);
    }

    #[test]
    fn viewport_rect_hit_uses_bottom_left_paper_coordinates() {
        let transform = SheetCanvasTransform::fit(800.0, 600.0, 420.0, 297.0).unwrap();
        let rect_mm = [25.0, 40.0, 100.0, 70.0];
        let screen = transform.viewport_rect(rect_mm).unwrap();
        let inside = Point2::new(
            screen.min.x + screen.width() * 0.5,
            screen.min.y + screen.height() * 0.5,
        );

        assert!(transform.hit_viewport_rect(rect_mm, inside));
        assert!(!transform.hit_viewport_rect(
            rect_mm,
            Point2::new(screen.max.x + 1.0, screen.max.y + 1.0),
        ));
    }

    #[test]
    fn paper_preview_clip_restricts_stroke_vertices_to_page_and_viewport() {
        let transform = SheetCanvasTransform::fit(640.0, 480.0, 420.0, 297.0).unwrap();
        let clip_mm = PaperRect {
            x_mm: 100.0,
            y_mm: 80.0,
            width_mm: 120.0,
            height_mm: 90.0,
        };
        let mut layer = AnalysisCanvasLayer::default();
        let mut limitations = Vec::new();
        let mut work = 0;
        push_segment(
            &mut layer, &transform,
            Point2::new(50.0, 125.0),
            Point2::new(300.0, 125.0),
            [0.0; 3], 8.0, Some(&clip_mm), &mut limitations, &mut work,
        ).unwrap();
        let clip_screen = transform.rect_from_paper_rect(&clip_mm).unwrap();
        assert!(!layer.triangles.is_empty());
        assert!(layer.segments.is_empty()); // No thick segment can leak after clipping.
        for vertex in layer.triangles.iter().flat_map(|triangle| triangle.vertices) {
            assert!(clip_screen.contains(vertex));
            assert!(transform.paper_rect().contains(vertex));
        }
        let area = triangle_area(&layer.triangles);
        assert!((area - 120.0 * 8.0 * transform.pixels_per_mm().powi(2)).abs() < 1e-7);
    }

    fn triangle_area(triangles: &[ScreenTriangle]) -> f64 {
        triangles.iter().map(|triangle| {
            let [a,b,c] = triangle.vertices;
            ((b.x-a.x)*(c.y-a.y)-(b.y-a.y)*(c.x-a.x)).abs() * 0.5
        }).sum()
    }

    fn clipped_area(start: Point2, end: Point2, width: f64, clip: ScreenRect) -> f64 {
        let polygon = clipped_stroke_polygon(start, end, width, clip).unwrap();
        assert!(polygon.iter().all(|point| clip.contains(*point)));
        let mut layer = AnalysisCanvasLayer::default();
        append_stroke_triangles(&mut layer, &polygon, [0.0,0.0,0.0,1.0]).unwrap();
        triangle_area(&layer.triangles)
    }

    #[test]
    fn outside_centerline_stroke_keeps_the_analytical_visible_sliver() {
        let clip = ScreenRect { min: Point2::new(0.0,0.0), max: Point2::new(10.0,10.0) };
        // The axis y=-1 is outside, but the 4px butt stroke intersects
        // [1,9] x [0,1]. Its visible area is exactly 8 square pixels.
        assert!((clipped_area(Point2::new(1.0,-1.0),Point2::new(9.0,-1.0),4.0,clip)-8.0).abs()<1e-10);
        // Contact at the edge alone has no area; a stroke centred on the
        // edge has exactly its inner half, never ink outside the clip.
        assert_eq!(clipped_area(Point2::new(1.0,-2.0),Point2::new(9.0,-2.0),4.0,clip),0.0);
        assert!((clipped_area(Point2::new(-5.0,0.0),Point2::new(15.0,0.0),2.0,clip)-10.0).abs()<1e-10);
    }

    #[test]
    fn diagonal_stroke_clip_has_reference_area_in_both_directions() {
        let clip = ScreenRect { min: Point2::new(0.0,0.0), max: Point2::new(10.0,10.0) };
        // Square minus two right triangles for |y-x| <= sqrt(2).
        let expected = 20.0 * 2.0_f64.sqrt() - 2.0;
        let a = Point2::new(-2.0,-2.0);
        let b = Point2::new(12.0,12.0);
        for (start,end) in [(a,b),(b,a)] {
            assert!((clipped_area(start,end,2.0,clip)-expected).abs()<1e-10);
        }
    }

    #[test]
    fn fully_clipped_strokes_still_consume_the_bounded_work_budget() {
        let transform = SheetCanvasTransform::fit(148.0,148.0,100.0,100.0).unwrap();
        let mut layer = AnalysisCanvasLayer::default();
        let mut limitations = Vec::new();
        let mut work = MAX_PREVIEW_SEGMENTS - 1;
        push_segment(&mut layer,&transform,Point2::new(-20.0,-20.0),Point2::new(-10.0,-20.0),[0.0;3],1.0,None,&mut limitations,&mut work).unwrap();
        assert_eq!(work,MAX_PREVIEW_SEGMENTS);
        assert!(layer.triangles.is_empty());
        assert!(push_segment(&mut layer,&transform,Point2::new(-20.0,-20.0),Point2::new(-10.0,-20.0),[0.0;3],1.0,None,&mut limitations,&mut work).is_err());
        assert!(layer.triangles.is_empty());
    }

    #[test]
    fn paper_text_keeps_baseline_rotation_color_and_clip_even_at_the_boundary() {
        let transform = SheetCanvasTransform::fit(148.0, 148.0, 100.0, 100.0).unwrap();
        let clip = PaperRect { x_mm: 10.0, y_mm: 10.0, width_mm: 20.0, height_mm: 20.0 };
        let mut layer = AnalysisCanvasLayer::default();
        let mut limitations = Vec::new();
        let mut work = 0;
        // The baseline is just outside the left edge. Part of the run still
        // enters the viewport and must reach the actual glyph clip.
        let origin = Point2::new(9.8, 20.0);
        let text = "Ёж №1";
        render_text(
            &mut layer, &transform, origin, text, 3.0, 0.3, [0.25, 0.5, 0.75],
            Some(&clip), &mut limitations, &mut work,
        ).unwrap();
        let label = &layer.labels[0];
        let clip = transform.rect_from_paper_rect(&clip).unwrap();
        assert_eq!(label.position, transform.to_screen(origin).unwrap());
        assert!(!clip.contains(label.position));
        assert_eq!(label.text, text);
        assert_eq!(label.color, [0.25, 0.5, 0.75, 1.0]);
        assert_eq!(label.placement, ScreenLabelPlacement::Paper {
            em_px: 3.0,
            clockwise_radians: -0.3,
            clip_min: clip.min,
            clip_max: clip.max,
        });
        assert_eq!(work, text.chars().count());
    }

    #[test]
    fn paper_camera_centers_the_requested_paper_point_and_clips_to_the_canvas() {
        let center = Point2::new(0.0, 70.0);
        let transform = SheetCanvasTransform::fit_with_camera(
            148.0, 148.0, 100.0, 100.0, Some((center, 2.0)),
        ).unwrap();
        let canvas_center = Point2::new(74.0, 74.0);
        assert_eq!(transform.to_screen(center).unwrap(), canvas_center);
        assert_eq!(transform.from_screen(canvas_center).unwrap(), center);
        assert_eq!(transform.pixels_per_mm(), 2.0);
        assert_eq!(paper_clip_rect(&transform, None).unwrap(), Some(ScreenRect {
            min: Point2::new(74.0, 14.0),
            max: Point2::new(148.0, 148.0),
        }));
        let offscreen_clip = PaperRect { x_mm: 95.0, y_mm: 0.0, width_mm: 5.0, height_mm: 5.0 };
        assert_eq!(paper_clip_rect(&transform, Some(&offscreen_clip)).unwrap(), None);
        let background = paper_background(&transform);
        let canvas = ScreenRect {
            min: Point2::new(0.0, 0.0),
            max: transform.canvas_size_px(),
        };
        assert!(background.triangles.iter().flat_map(|triangle| triangle.vertices)
            .all(|point| canvas.contains(point)));
        assert!(SheetCanvasTransform::fit_with_camera(
            148.0, 148.0, 100.0, 100.0, Some((center, MAX_SHEET_CAMERA_ZOOM * 2.0)),
        ).is_err());
    }

    #[test]
    fn small_full_turn_arc_does_not_collapse_to_a_zero_length_stroke() {
        let page = CompiledSheet {
            sheet_id: drawing_sheets::SheetId::new(1),paper_width_mm:100.0,paper_height_mm:100.0,
            primitives:vec![drawing_sheets::PaperPrimitive {
                geometry:PaperPrimitiveGeometry::Arc { center_mm:Point2::new(50.0,50.0),radius_mm:0.8,start_angle_rad:0.0,sweep_angle_rad:TAU },
                style:drawing_sheets::PrintStyle { color_rgb:[0.0;3],line_width_mm:0.1 },clip_mm:None,
            }],
        };
        let preview = preview_frame(&page,None,148.0,148.0,1,1).unwrap();
        assert!(triangle_area(&preview.frame.analysis.triangles[2..])>0.1);
    }

    #[test]
    fn transform_rejects_unbounded_canvas_and_nonpositive_paper() {
        assert!(SheetCanvasTransform::fit(32_769.0, 600.0, 420.0, 297.0).is_err());
        assert!(SheetCanvasTransform::fit(600.0, 600.0, 420.0, 0.0).is_err());
        assert!(SheetCanvasTransform::fit(48.0, 600.0, 420.0, 297.0).is_err());
    }
}
