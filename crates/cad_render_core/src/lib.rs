//! Bounded, deterministic diagnostic CPU rendering of public viewer scene types.
//!
//! Refactored from `crates/desktop/src/capture.rs` in the isolated source tree:
//! triangle projection, barycentric coverage, reciprocal depth, flat Lambert
//! shading and PNG encoding. Six-plane clipping, source IDs, affine orthographic
//! depth, finite validation and fail-closed budgets are added here. This is a
//! scene-mesh diagnostic, not desktop/GPU, material, BRep or HLR acceptance.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::{Deserialize, Serialize};
use viewer_core::{Camera, ObjectId, Scene, SceneObject, Vec3};

mod cad;
pub use cad::*;

pub const HARD_MAX_DIMENSION: u32 = 4096;
pub const HARD_MAX_PIXELS: u64 = 16_000_000;
pub const HARD_MAX_OBJECTS: u64 = 100_000;
pub const HARD_MAX_INPUT_TRIANGLES: u64 = 1_000_000;
pub const HARD_MAX_PIXEL_TESTS: u64 = 1_000_000_000;

/// Every limit is positive, configurable downward, and subject to a hard ceiling.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RenderLimits {
    pub max_dimension: u32,
    pub max_pixels: u64,
    pub max_objects: u64,
    pub max_input_triangles: u64,
    pub max_pixel_tests: u64,
}

impl Default for RenderLimits {
    fn default() -> Self {
        Self {
            max_dimension: HARD_MAX_DIMENSION,
            max_pixels: HARD_MAX_PIXELS,
            max_objects: HARD_MAX_OBJECTS,
            max_input_triangles: HARD_MAX_INPUT_TRIANGLES,
            max_pixel_tests: 250_000_000,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RenderOptions {
    pub width: u32,
    pub height: u32,
    pub background: [u8; 4],
    pub selected_ids: BTreeSet<ObjectId>,
    pub highlighted_colors: BTreeMap<ObjectId, [f32; 4]>,
    pub limits: RenderLimits,
}

impl Default for RenderOptions {
    fn default() -> Self {
        Self {
            width: 1280,
            height: 720,
            background: [18, 25, 33, 255],
            selected_ids: BTreeSet::new(),
            highlighted_colors: BTreeMap::new(),
            limits: RenderLimits::default(),
        }
    }
}

/// Serializable metadata. Infinite background depths remain outside this type.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RenderStats {
    /// Actual raster projection, independent from viewer_core's pose container.
    pub projection: String,
    /// The explicit vertical world span supplied for orthographic rendering.
    pub orthographic_vertical_span_m: Option<f64>,
    pub total_objects: u64,
    pub visible_objects: u64,
    pub skipped_objects: u64,
    pub input_triangles: u64,
    pub clipped_triangles: u64,
    pub degenerate_triangles: u64,
    pub rasterized_triangles: u64,
    pub pixel_tests: u64,
    pub non_background_pixels: u64,
    /// Decimal strings in JSON preserve source IDs above JavaScript's 2^53 limit.
    #[serde(with = "object_id_strings")]
    pub visible_ids: BTreeSet<ObjectId>,
    pub depth_min: Option<f64>,
    pub depth_max: Option<f64>,
    pub skipped_geometry: BTreeMap<String, u64>,
    pub limitations: Vec<String>,
}

mod object_id_strings {
    use std::collections::BTreeSet;
    use std::fmt;

    use serde::de::{Error as _, SeqAccess, Visitor};
    use serde::ser::SerializeSeq;
    use serde::{Deserializer, Serializer};
    use viewer_core::ObjectId;

    pub fn serialize<S: Serializer>(
        ids: &BTreeSet<ObjectId>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        let mut sequence = serializer.serialize_seq(Some(ids.len()))?;
        for id in ids {
            sequence.serialize_element(&id.to_string())?;
        }
        sequence.end()
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<BTreeSet<ObjectId>, D::Error> {
        struct IdsVisitor;
        impl<'de> Visitor<'de> for IdsVisitor {
            type Value = BTreeSet<ObjectId>;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter
                    .write_str("an array of unique nonzero canonical decimal object-ID strings")
            }

            fn visit_seq<A: SeqAccess<'de>>(
                self,
                mut sequence: A,
            ) -> Result<Self::Value, A::Error> {
                let mut ids = BTreeSet::new();
                while let Some(text) = sequence.next_element::<String>()? {
                    if ids.len() as u64 >= super::HARD_MAX_OBJECTS {
                        return Err(A::Error::custom("visible_ids exceeds the object limit"));
                    }
                    if text.is_empty()
                        || text.starts_with('0')
                        || !text.bytes().all(|byte| byte.is_ascii_digit())
                    {
                        return Err(A::Error::custom(
                            "object ID must be a nonzero canonical decimal string",
                        ));
                    }
                    let id = text
                        .parse::<ObjectId>()
                        .map_err(|_| A::Error::custom("object ID is outside u64 range"))?;
                    if !ids.insert(id) {
                        return Err(A::Error::custom("duplicate object ID"));
                    }
                }
                Ok(ids)
            }
        }
        deserializer.deserialize_seq(IdsVisitor)
    }
}

/// Row-major top-left buffers. Background has ID zero and infinite depth.
/// Deliberately not Serialize: JSON cannot faithfully represent infinite depth.
#[derive(Clone, Debug, PartialEq)]
pub struct RenderedImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub png: Vec<u8>,
    pub object_ids: Vec<ObjectId>,
    pub depth: Vec<f64>,
    pub stats: RenderStats,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RenderError {
    InvalidOptions(String),
    InvalidCamera(String),
    InvalidScene(String),
    LimitExceeded {
        resource: String,
        requested: u64,
        limit: u64,
    },
    Numerical(String),
    Allocation(String),
    Png(String),
    /// A requested CAD feature is deliberately not implemented.
    Unsupported(String),
}

impl fmt::Display for RenderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidOptions(message) => write!(f, "invalid render options: {message}"),
            Self::InvalidCamera(message) => write!(f, "invalid render camera: {message}"),
            Self::InvalidScene(message) => write!(f, "invalid render scene: {message}"),
            Self::LimitExceeded {
                resource,
                requested,
                limit,
            } => {
                write!(f, "render {resource} limit exceeded: {requested} > {limit}")
            }
            Self::Numerical(message) => write!(f, "render numerical error: {message}"),
            Self::Allocation(message) => write!(f, "render allocation failed: {message}"),
            Self::Png(message) => write!(f, "PNG encoding failed: {message}"),
            Self::Unsupported(message) => write!(f, "unsupported CAD rendering feature: {message}"),
        }
    }
}

impl std::error::Error for RenderError {}

/// Renders the perspective camera. Visibility comes only from Scene state.
pub fn render(
    scene: &Scene,
    camera: &Camera,
    options: &RenderOptions,
) -> Result<RenderedImage, RenderError> {
    render_impl(scene, camera, options, Projection::Perspective)
}

/// Renders an orthographic view with the camera pose and explicit world height.
/// `viewer_core::Camera` itself currently supports perspective only.
pub fn render_orthographic(
    scene: &Scene,
    camera: &Camera,
    vertical_span: f64,
    options: &RenderOptions,
) -> Result<RenderedImage, RenderError> {
    if !vertical_span.is_finite() || vertical_span <= 0.0 {
        return Err(RenderError::InvalidOptions(
            "orthographic vertical_span must be finite and positive".into(),
        ));
    }
    render_impl(
        scene,
        camera,
        options,
        Projection::Orthographic { vertical_span },
    )
}

#[derive(Clone, Copy)]
enum Projection {
    Perspective,
    Orthographic { vertical_span: f64 },
}

#[derive(Clone, Copy)]
struct View {
    position: Vec3,
    right: Vec3,
    up: Vec3,
    forward: Vec3,
    near: f64,
    far: f64,
    half_width: f64,
    half_height: f64,
    perspective: bool,
}

#[derive(Clone, Copy)]
struct Plane {
    normal: Vec3,
    offset: f64,
}

#[derive(Clone, Copy)]
struct ScreenVertex {
    x: f64,
    y: f64,
    z: f64,
}

fn limit(resource: &str, requested: u64, maximum: u64) -> Result<(), RenderError> {
    if requested > maximum {
        Err(RenderError::LimitExceeded {
            resource: resource.into(),
            requested,
            limit: maximum,
        })
    } else {
        Ok(())
    }
}

fn validate_limits(limits: &RenderLimits) -> Result<(), RenderError> {
    for (name, value, maximum) in [
        (
            "dimension",
            limits.max_dimension as u64,
            HARD_MAX_DIMENSION as u64,
        ),
        ("pixels", limits.max_pixels, HARD_MAX_PIXELS),
        ("objects", limits.max_objects, HARD_MAX_OBJECTS),
        (
            "input_triangles",
            limits.max_input_triangles,
            HARD_MAX_INPUT_TRIANGLES,
        ),
        ("pixel_tests", limits.max_pixel_tests, HARD_MAX_PIXEL_TESTS),
    ] {
        if value == 0 || value > maximum {
            return Err(RenderError::InvalidOptions(format!(
                "{name} limit must be in 1..={maximum}, got {value}",
            )));
        }
    }
    Ok(())
}

fn validate_color(color: [f32; 4], context: &str) -> Result<(), RenderError> {
    if color
        .iter()
        .any(|value| !value.is_finite() || !(0.0..=1.0).contains(value))
    {
        return Err(RenderError::InvalidScene(format!(
            "{context} color must contain finite components in 0..=1",
        )));
    }
    Ok(())
}

/// Scale before normalization, avoiding overflow in length_squared().
fn unit(vector: Vec3, context: &str) -> Result<Vec3, RenderError> {
    if !vector.is_finite() {
        return Err(RenderError::Numerical(format!("non-finite {context}")));
    }
    let scale = vector.x.abs().max(vector.y.abs()).max(vector.z.abs());
    if scale == 0.0 {
        return Err(RenderError::Numerical(format!("zero {context}")));
    }
    let scaled = vector / scale;
    let length = scaled.length();
    let result = scaled / length;
    if !result.is_finite() {
        return Err(RenderError::Numerical(format!(
            "cannot normalize {context}"
        )));
    }
    Ok(result)
}

fn view(
    camera: &Camera,
    options: &RenderOptions,
    projection: Projection,
) -> Result<View, RenderError> {
    camera
        .validate()
        .map_err(|error| RenderError::InvalidCamera(error.to_string()))?;
    let forward = unit(camera.target - camera.position, "camera direction")?;
    let right = unit(forward.cross(unit(camera.up, "camera up")?), "camera right")?;
    let up = unit(right.cross(forward), "camera basis")?;
    let half_height = match projection {
        Projection::Perspective => (camera.vertical_fov_degrees.to_radians() * 0.5).tan(),
        Projection::Orthographic { vertical_span } => vertical_span * 0.5,
    };
    let half_width = half_height * options.width as f64 / options.height as f64;
    if !half_width.is_finite() || half_width <= 0.0 || half_height <= 0.0 {
        return Err(RenderError::InvalidCamera(
            "projection scale overflow/underflow".into(),
        ));
    }
    Ok(View {
        position: camera.position,
        right,
        up,
        forward,
        near: camera.near,
        far: camera.far,
        half_width,
        half_height,
        perspective: matches!(projection, Projection::Perspective),
    })
}

fn note(stats: &mut RenderStats, reason: &str) {
    *stats.skipped_geometry.entry(reason.into()).or_default() += 1;
}

fn validate_object(object: &SceneObject) -> Result<(), RenderError> {
    let q = object.transform.rotation;
    // viewer_core normalizes rotation at use; reject invalid raw quaternion
    // instead of allowing its identity fallback to hide corrupt scene input.
    let q_norm = q.w * q.w + q.x * q.x + q.y * q.y + q.z * q.z;
    if !object.transform.is_valid()
        || !q_norm.is_finite()
        || q_norm <= 1.0e-30
        || ![q.w, q.x, q.y, q.z].iter().all(|value| value.is_finite())
    {
        return Err(RenderError::InvalidScene(format!(
            "object {} has an invalid transform",
            object.object_id,
        )));
    }
    validate_color(object.color, &format!("object {}", object.object_id))?;
    for triangle in object.mesh.triangles() {
        if triangle.vertices.iter().any(|vertex| !vertex.is_finite()) {
            return Err(RenderError::InvalidScene(format!(
                "object {} triangle {} has non-finite vertices",
                object.object_id, triangle.triangle_id,
            )));
        }
    }
    Ok(())
}

fn preflight(scene: &Scene, options: &RenderOptions) -> Result<(usize, RenderStats), RenderError> {
    validate_limits(&options.limits)?;
    if options.width == 0 || options.height == 0 {
        return Err(RenderError::InvalidOptions(
            "dimensions must be nonzero".into(),
        ));
    }
    limit(
        "width",
        options.width as u64,
        options.limits.max_dimension as u64,
    )?;
    limit(
        "height",
        options.height as u64,
        options.limits.max_dimension as u64,
    )?;
    let pixels = options.width as u64 * options.height as u64;
    limit("pixels", pixels, options.limits.max_pixels)?;
    limit(
        "selected_ids",
        options.selected_ids.len() as u64,
        options.limits.max_objects,
    )?;
    limit(
        "highlighted_colors",
        options.highlighted_colors.len() as u64,
        options.limits.max_objects,
    )?;
    let mut stats = RenderStats::default();
    let mut opaque_alpha = false;
    let mut textures = false;
    for (key, object) in scene.object_ids().zip(scene.objects()) {
        stats.total_objects += 1;
        limit("objects", stats.total_objects, options.limits.max_objects)?;
        stats.input_triangles = stats
            .input_triangles
            .checked_add(object.mesh.triangles().len() as u64)
            .ok_or_else(|| RenderError::Numerical("triangle count overflow".into()))?;
        limit(
            "input_triangles",
            stats.input_triangles,
            options.limits.max_input_triangles,
        )?;
        if key == 0 || object.object_id == 0 || key != object.object_id {
            return Err(RenderError::InvalidScene(format!(
                "registry ID {key} and object ID {} must agree and be nonzero",
                object.object_id,
            )));
        }
        validate_object(object)?;
        if !object.visible {
            stats.skipped_objects += 1;
            note(&mut stats, "hidden_objects");
        } else if object.mesh.triangles().is_empty() {
            stats.skipped_objects += 1;
            note(&mut stats, "empty_mesh_objects");
        } else {
            stats.visible_objects += 1;
            opaque_alpha |= object.color[3] != 1.0;
            textures |= object.render_texture.is_some();
        }
    }
    for id in options
        .selected_ids
        .iter()
        .chain(options.highlighted_colors.keys())
    {
        if *id == 0 || scene.get(*id).is_none() {
            return Err(RenderError::InvalidOptions(format!(
                "unknown option object ID {id}"
            )));
        }
    }
    for (id, color) in &options.highlighted_colors {
        validate_color(*color, &format!("highlight {id}"))?;
        opaque_alpha |= color[3] != 1.0;
    }
    stats.limitations.push(
        "Diagnostic flat two-sided Lambert shading; no antialiasing, shadows, Section Box, exact BRep/HLR, or desktop/GPU acceptance.".into(),
    );
    if opaque_alpha {
        stats.limitations.push(
            "Nonunit surface alpha, including zero, is rendered opaque (alpha 255); transparency is unsupported and depth describes opaque mesh surfaces.".into(),
        );
    }
    if textures {
        stats
            .limitations
            .push("Scene textures are ignored; flat object colors are used.".into());
    }
    let pixel_count = usize::try_from(pixels)
        .map_err(|_| RenderError::Allocation("pixel count does not fit address space".into()))?;
    Ok((pixel_count, stats))
}

fn filled<T: Clone>(length: usize, value: T) -> Result<Vec<T>, RenderError> {
    let mut buffer = Vec::new();
    buffer
        .try_reserve_exact(length)
        .map_err(|error| RenderError::Allocation(error.to_string()))?;
    buffer.resize(length, value);
    Ok(buffer)
}

fn planes(view: View) -> Result<[Plane; 6], RenderError> {
    let plane = |normal: Vec3, offset: f64| -> Result<Plane, RenderError> {
        let scale = normal.length();
        if !scale.is_finite() || scale <= 0.0 {
            return Err(RenderError::Numerical("invalid frustum normal".into()));
        }
        Ok(Plane {
            normal: normal / scale,
            offset: offset / scale,
        })
    };
    let (x_slope, y_slope, x_offset, y_offset) = if view.perspective {
        (view.half_width, view.half_height, 0.0, 0.0)
    } else {
        (0.0, 0.0, view.half_width, view.half_height)
    };
    Ok([
        plane(Vec3::new(0.0, 0.0, 1.0), -view.near)?,
        plane(Vec3::new(0.0, 0.0, -1.0), view.far)?,
        plane(Vec3::new(1.0, 0.0, x_slope), x_offset)?,
        plane(Vec3::new(-1.0, 0.0, x_slope), x_offset)?,
        plane(Vec3::new(0.0, 1.0, y_slope), y_offset)?,
        plane(Vec3::new(0.0, -1.0, y_slope), y_offset)?,
    ])
}

fn plane_distance(plane: Plane, point: Vec3) -> Result<f64, RenderError> {
    let distance = plane.normal.dot(point) + plane.offset;
    if !distance.is_finite() {
        return Err(RenderError::Numerical("frustum distance overflow".into()));
    }
    Ok(distance)
}

fn clip_triangle(
    vertices: [Vec3; 3],
    planes: &[Plane; 6],
) -> Result<(Vec<Vec3>, bool), RenderError> {
    let mut polygon = vertices.to_vec();
    let mut changed = false;
    for &plane in planes {
        if polygon.is_empty() {
            break;
        }
        let mut output = Vec::with_capacity(16);
        let mut previous = polygon[polygon.len() - 1];
        let mut previous_distance = plane_distance(plane, previous)?;
        for &current in &polygon {
            let distance = plane_distance(plane, current)?;
            let inside = distance >= 0.0;
            let previous_inside = previous_distance >= 0.0;
            if !inside {
                changed = true;
            }
            if inside != previous_inside {
                let a = previous_distance.abs();
                let b = distance.abs();
                // Stable a/(a+b), including opposing distances near f64::MAX.
                let t = if a > b {
                    1.0 / (1.0 + b / a)
                } else {
                    let ratio = a / b;
                    ratio / (1.0 + ratio)
                };
                let intersection = previous * (1.0 - t) + current * t;
                if !intersection.is_finite() {
                    return Err(RenderError::Numerical(
                        "frustum intersection overflow".into(),
                    ));
                }
                output.push(intersection);
            }
            if inside {
                output.push(current);
            }
            if output.len() > 16 {
                return Err(RenderError::Numerical(
                    "clipped polygon exceeded geometric bound".into(),
                ));
            }
            previous = current;
            previous_distance = distance;
        }
        polygon = output;
    }
    Ok((polygon, changed))
}

fn project(point: Vec3, view: View, options: &RenderOptions) -> Result<ScreenVertex, RenderError> {
    let z = point.z.clamp(view.near, view.far);
    let divisor = if view.perspective { z } else { 1.0 };
    // Divide in stages: multiplication by a large depth can overflow.
    let x = (point.x / divisor / view.half_width + 1.0) * 0.5 * options.width as f64;
    let y = (1.0 - point.y / divisor / view.half_height) * 0.5 * options.height as f64;
    if !x.is_finite() || !y.is_finite() || !z.is_finite() {
        return Err(RenderError::Numerical("projection overflow".into()));
    }
    Ok(ScreenVertex { x, y, z })
}

fn shaded_color(normal: Vec3, color: [f32; 4]) -> [u8; 4] {
    let light = Vec3::new(-0.35, -0.45, 0.82).normalized();
    let shade = (0.48 + 0.52 * normal.dot(light).abs()).clamp(0.0, 1.0) as f32;
    [
        (color[0] * shade * 255.0).round().clamp(0.0, 255.0) as u8,
        (color[1] * shade * 255.0).round().clamp(0.0, 255.0) as u8,
        (color[2] * shade * 255.0).round().clamp(0.0, 255.0) as u8,
        255,
    ]
}

fn object_color(object: &SceneObject, options: &RenderOptions) -> [f32; 4] {
    if let Some(color) = options.highlighted_colors.get(&object.object_id) {
        *color
    } else if object.highlighted {
        [1.0, 0.72, 0.2, 1.0]
    } else if object.selected || options.selected_ids.contains(&object.object_id) {
        [0.34, 0.68, 0.98, 1.0]
    } else {
        object.color
    }
}

#[allow(clippy::too_many_arguments)]
fn rasterize(
    vertices: [ScreenVertex; 3],
    color: [u8; 4],
    object_id: ObjectId,
    view: View,
    options: &RenderOptions,
    rgba: &mut [u8],
    ids: &mut [ObjectId],
    depth: &mut [f64],
    stats: &mut RenderStats,
) -> Result<(), RenderError> {
    let [a, b, c] = vertices;
    let denominator = (b.y - c.y) * (a.x - c.x) + (c.x - b.x) * (a.y - c.y);
    if !denominator.is_finite() {
        return Err(RenderError::Numerical(
            "triangle screen area overflow".into(),
        ));
    }
    if denominator.abs() < 1.0e-12 {
        stats.degenerate_triangles += 1;
        note(stats, "degenerate_screen_triangles");
        return Ok(());
    }
    let raw_min_x = a.x.min(b.x).min(c.x);
    let raw_max_x = a.x.max(b.x).max(c.x);
    let raw_min_y = a.y.min(b.y).min(c.y);
    let raw_max_y = a.y.max(b.y).max(c.y);
    // Pixel centers, not corners, define conservative sample bounds.
    let min_x = (raw_min_x - 0.5).ceil().max(0.0);
    let max_x = (raw_max_x - 0.5).floor().min((options.width - 1) as f64);
    let min_y = (raw_min_y - 0.5).ceil().max(0.0);
    let max_y = (raw_max_y - 0.5).floor().min((options.height - 1) as f64);
    if min_x > max_x || min_y > max_y {
        return Ok(());
    }
    let (min_x, max_x, min_y, max_y) = (
        min_x as usize,
        max_x as usize,
        min_y as usize,
        max_y as usize,
    );
    let tests = (max_x - min_x + 1) as u64 * (max_y - min_y + 1) as u64;
    let next_tests = stats
        .pixel_tests
        .checked_add(tests)
        .ok_or_else(|| RenderError::Numerical("pixel-test count overflow".into()))?;
    limit("pixel_tests", next_tests, options.limits.max_pixel_tests)?;
    stats.pixel_tests = next_tests;
    stats.rasterized_triangles += 1;
    for y in min_y..=max_y {
        for x in min_x..=max_x {
            let px = x as f64 + 0.5;
            let py = y as f64 + 0.5;
            let w0 = ((b.y - c.y) * (px - c.x) + (c.x - b.x) * (py - c.y)) / denominator;
            let w1 = ((c.y - a.y) * (px - c.x) + (a.x - c.x) * (py - c.y)) / denominator;
            let w2 = 1.0 - w0 - w1;
            if w0 < -1.0e-10 || w1 < -1.0e-10 || w2 < -1.0e-10 {
                continue;
            }
            // Remove tiny negative boundary round-off before interpolation.
            let weights = [w0.max(0.0), w1.max(0.0), w2.max(0.0)];
            let sum = weights.iter().sum::<f64>();
            let weights = weights.map(|weight| weight / sum);
            let z = if view.perspective {
                // near-relative reciprocals avoid 1/z overflow for small z.
                let reciprocal = weights[0] * (view.near / a.z)
                    + weights[1] * (view.near / b.z)
                    + weights[2] * (view.near / c.z);
                view.near / reciprocal
            } else {
                // Scale by max depth so the convex weighted sum cannot overflow.
                let scale = a.z.max(b.z).max(c.z);
                (weights[0] * (a.z / scale)
                    + weights[1] * (b.z / scale)
                    + weights[2] * (c.z / scale))
                    * scale
            };
            if !z.is_finite() || z <= 0.0 {
                return Err(RenderError::Numerical(
                    "non-finite interpolated depth".into(),
                ));
            }
            let z = z.clamp(view.near, view.far);
            let index = y * options.width as usize + x;
            if z < depth[index]
                || (z == depth[index] && (ids[index] == 0 || object_id < ids[index]))
            {
                depth[index] = z;
                ids[index] = object_id;
                rgba[index * 4..index * 4 + 4].copy_from_slice(&color);
            }
        }
    }
    Ok(())
}

fn encode_png(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, RenderError> {
    let mut bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut bytes, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder
            .write_header()
            .map_err(|error| RenderError::Png(error.to_string()))?;
        writer
            .write_image_data(rgba)
            .map_err(|error| RenderError::Png(error.to_string()))?;
        writer
            .finish()
            .map_err(|error| RenderError::Png(error.to_string()))?;
    }
    Ok(bytes)
}

fn render_impl(
    scene: &Scene,
    camera: &Camera,
    options: &RenderOptions,
    projection: Projection,
) -> Result<RenderedImage, RenderError> {
    let (pixel_count, mut stats) = preflight(scene, options)?;
    match projection {
        Projection::Perspective => {
            stats.projection = "perspective".into();
            stats.orthographic_vertical_span_m = None;
        }
        Projection::Orthographic { vertical_span } => {
            stats.projection = "orthographic".into();
            stats.orthographic_vertical_span_m = Some(vertical_span);
        }
    }
    let view = view(camera, options, projection)?;
    let planes = planes(view)?;
    let mut rgba = filled(
        pixel_count
            .checked_mul(4)
            .ok_or_else(|| RenderError::Allocation("RGBA size overflow".into()))?,
        0_u8,
    )?;
    for pixel in rgba.chunks_exact_mut(4) {
        pixel.copy_from_slice(&options.background);
    }
    let mut object_ids = filled(pixel_count, 0_u64)?;
    let mut depth = filled(pixel_count, f64::INFINITY)?;
    for object in scene.objects().filter(|object| object.visible) {
        let base_color = object_color(object, options);
        for triangle in object.mesh.triangles() {
            let world = triangle
                .vertices
                .map(|vertex| object.transform.transform_point(vertex));
            if world.iter().any(|vertex| !vertex.is_finite()) {
                return Err(RenderError::Numerical(format!(
                    "object {} world transform overflow",
                    object.object_id,
                )));
            }
            let e0 = world[1] - world[0];
            let e1 = world[2] - world[0];
            if !e0.is_finite() || !e1.is_finite() {
                return Err(RenderError::Numerical(
                    "world triangle edge overflow".into(),
                ));
            }
            let scale =
                e0.x.abs()
                    .max(e0.y.abs())
                    .max(e0.z.abs())
                    .max(e1.x.abs())
                    .max(e1.y.abs())
                    .max(e1.z.abs());
            let normal = if scale == 0.0 {
                Vec3::ZERO
            } else {
                (e0 / scale).cross(e1 / scale)
            };
            if normal.length_squared() <= 1.0e-28 {
                stats.degenerate_triangles += 1;
                note(&mut stats, "degenerate_world_triangles");
                continue;
            }
            let normal = unit(normal, "world triangle normal")?;
            let shade = shaded_color(normal, base_color);
            let mut camera_vertices = [Vec3::ZERO; 3];
            for (destination, point) in camera_vertices.iter_mut().zip(world) {
                let relative = point - view.position;
                *destination = Vec3::new(
                    relative.dot(view.right),
                    relative.dot(view.up),
                    relative.dot(view.forward),
                );
                if !relative.is_finite() || !destination.is_finite() {
                    return Err(RenderError::Numerical(
                        "camera-space transform overflow".into(),
                    ));
                }
            }
            let (polygon, changed) = clip_triangle(camera_vertices, &planes)?;
            if changed {
                stats.clipped_triangles += 1;
            }
            if polygon.len() < 3 {
                note(&mut stats, "frustum_rejected_triangles");
                continue;
            }
            let first = project(polygon[0], view, options)?;
            for index in 1..polygon.len() - 1 {
                let vertices = [
                    first,
                    project(polygon[index], view, options)?,
                    project(polygon[index + 1], view, options)?,
                ];
                rasterize(
                    vertices,
                    shade,
                    object.object_id,
                    view,
                    options,
                    &mut rgba,
                    &mut object_ids,
                    &mut depth,
                    &mut stats,
                )?;
            }
        }
    }
    for (&id, &z) in object_ids.iter().zip(&depth) {
        if id != 0 {
            stats.non_background_pixels += 1;
            stats.visible_ids.insert(id);
            stats.depth_min = Some(stats.depth_min.map_or(z, |value| value.min(z)));
            stats.depth_max = Some(stats.depth_max.map_or(z, |value| value.max(z)));
        }
    }
    let png = encode_png(options.width, options.height, &rgba)?;
    Ok(RenderedImage {
        width: options.width,
        height: options.height,
        rgba,
        png,
        object_ids,
        depth,
        stats,
    })
}
