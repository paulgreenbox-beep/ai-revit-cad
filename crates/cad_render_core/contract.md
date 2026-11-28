# cad_render_core public contract

Pure deterministic CPU rasterization of the public `viewer_core::Scene` and
`viewer_core::Camera`. No document, desktop, Makepad, GPU, SDK or Toolkit dependency.

```rust
pub struct RenderOptions {
    pub width: u32,
    pub height: u32,
    pub background: [u8; 4],
    pub selected_ids: BTreeSet<ObjectId>,
    pub highlighted_colors: BTreeMap<ObjectId, [f32; 4]>,
    pub limits: RenderLimits,
}
pub struct RenderLimits {
    pub max_dimension: u32,
    pub max_pixels: u64,
    pub max_objects: u64,
    pub max_input_triangles: u64,
    pub max_pixel_tests: u64,
}
pub fn render(scene: &Scene, camera: &Camera, options: &RenderOptions)
    -> Result<RenderedImage, RenderError>;
pub fn render_orthographic(scene: &Scene, camera: &Camera, vertical_span: f64,
    options: &RenderOptions) -> Result<RenderedImage, RenderError>;
pub struct RenderedImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub png: Vec<u8>,
    pub object_ids: Vec<ObjectId>,
    pub depth: Vec<f64>,
    pub stats: RenderStats,
}
pub struct RenderStats {
    pub projection: String,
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
    pub visible_ids: BTreeSet<ObjectId>,
    pub depth_min: Option<f64>,
    pub depth_max: Option<f64>,
    pub skipped_geometry: BTreeMap<String, u64>,
    pub limitations: Vec<String>,
}
```

`RenderOptions::default()` is 1280 by 720, background `[18,25,33,255]`, empty
selection/highlights and default limits. `RenderLimits::default()` and hard
ceilings are dimension 4096, pixels 16,000,000, objects 100,000, input triangles
1,000,000; pixel-test default is 250,000,000 and ceiling 1,000,000,000. Caller
limits must be positive and cannot exceed hard ceilings. Limit violations return
an error, never partial/truncated success. Pixel tests count bounding-box samples
including samples outside a triangle. Input limits count all objects/triangles,
including hidden objects. Invalid camera, color, transform, non-finite geometry,
zero/mismatched source IDs and numerical overflow return errors.

Buffers are top-left, row-major. ID 0 and positive infinity depth mean background;
scene source IDs must be nonzero. Depth is positive camera-forward distance in
scene units, perspective-correct reciprocal depth or affine orthographic depth.
`depth` is an in-memory buffer and is deliberately not JSON-serializable;
`RenderStats` is serializable with finite optional depth extrema. Exact depth ties
choose the smaller stable source ID, independent of scene traversal order.
`visible_ids` retains the Rust `BTreeSet<ObjectId>` type but its JSON form is an
array of decimal strings, preserving exact IDs above 2^53. Deserialization accepts
only unique nonzero canonical decimal strings within u64 range (no leading zero,
sign, whitespace or numeric JSON value), bounded by the hard object limit.
`projection` records the actual rasterizer (`perspective` or `orthographic`),
independently of the viewer camera pose container's perspective-only enum.
`orthographic_vertical_span_m` is `Some` of the explicit world span for
orthographic output and `None` for perspective output; scene world units are m.
The insertion-order regression verifies the stable Scene registry's traversal;
Scene uses a BTreeMap, so it does not exercise a different traversal order or
independently cover the rasterizer's smaller-ID equal-depth fallback branch.

All six frustum planes clip triangles before projection; crossing near-plane
triangles are retained and triangulated. `clipped_triangles` counts source
triangles changed or rejected by the frustum; `rasterized_triangles` counts
nondegenerate clipped output triangles whose pixel bounding box is sampled.
`visible_objects` counts Scene-visible nonempty objects; `skipped_objects` counts
hidden or empty objects. `visible_ids` counts final pixel-buffer owners.

Scene visibility alone controls inclusion, independently from collision results.
Selection is the union of object selected state and `selected_ids`; explicit
`highlighted_colors` override the object's amber highlighted state and selection
blue, in that order. Flat two-sided diagnostic Lambert
shading uses world triangle normals. Surfaces, including alpha zero, are rendered
opaque with alpha 255; any nonunit input alpha produces an explicit limitation.
No transparency, texture/material fidelity, shadows, antialiasing, Section Box,
BRep/HLR, GPU or desktop visual acceptance is claimed. Existing textures are
reported as ignored. Unknown option IDs are rejected.

Source reuse: refactors the CPU triangle projection, barycentric coverage,
reciprocal depth, Lambert shading and PNG encoding from
`crates/desktop/src/capture.rs` in this isolated source tree. It replaces that
algorithm's whole-triangle near rejection, implicit coverage/depth assumptions,
missing stable ID buffer and unbounded raster work; desktop remains untouched.
The public viewer camera currently supports perspective only; orthographic entry
point reuses its pose/near/far with an explicit positive world-unit vertical span.

## Additive CAD diagnostics (source implementation; verification pending)

`render_cad` adds `CadStyle`, `CadProjection`, `CadEdgeMode`, `CadAlphaMode`,
`CadFrame`, pixel flag constants and `fit_cad_camera`. It reuses the original
rasterizer and does not change the legacy render entry-point algorithms. The
additional `RenderError::Unsupported` variant is a source-level consideration for
callers with exhaustive enum matches.

```rust
pub enum CadProjection { Perspective, Orthographic { vertical_span_m: f64 } }
pub enum CadEdgeMode { Off, Feature }
pub enum CadAlphaMode { Opaque, BoundedLayers { max_layers_per_sample: u8 } }
pub struct CadStyle {
    pub projection: CadProjection,
    pub aa_grid: u8,
    pub edge_mode: CadEdgeMode,
    pub edge_width_px: f64,
    pub edge_color: [u8; 4],
    pub weld_step_m: f64,
    pub crease_angle_radians: f64,
    pub alpha_mode: CadAlphaMode,
    pub labels_requested: bool,
}
pub struct CadFrame {
    pub image: RenderedImage,
    pub pixel_flags: Vec<u8>,
    pub aa_grid: u8,
    pub aggregate_pixel_tests: u64,
    pub edge_candidates: u64,
    pub nonmanifold_edges: u64,
}
pub enum CadViewPreset { Front, Side, Plan, Isometric }
pub struct FittedCadCamera { pub camera: Camera, pub vertical_span_m: f64 }
pub fn render_cad(scene: &Scene, camera: &Camera, options: &RenderOptions,
    style: &CadStyle) -> Result<CadFrame, RenderError>;
pub fn fit_cad_camera(bounds: Aabb, preset: CadViewPreset, width: u32,
    height: u32, margin: f64) -> Result<FittedCadCamera, RenderError>;
```

`CadProjection` alone selects raster projection; `viewer_core::Camera` remains a
validated pose and perspective-only lens container. `fit_cad_camera` returns a
camera and explicit orthographic vertical span for Front (-Y eye, +X right/+Z up),
Side (+X eye, +Y right/+Z up), Plan (+Z eye, +X right/+Y up), or Isometric. It
fits all eight supplied finite world bound corners with margin and near/far padding;
it does not derive or validate model membership or clash scope.

AA is 1, 2 or 4 samples per axis, obtained using the same rasterizer at scaled
resolution. The existing dimension ceiling applies to the scaled dimensions; the
actual sample count is also subject to `max_pixels`. For 2/4 a separate original
resolution pass determines the centre-ray geometry ID and depth, which are not
modified by edges or averaged from subpixels. Background has ID zero/infinite
depth and exact geometry depth ties choose the smaller ID as in legacy rendering.
Flag `CAD_PIXEL_MIXED_OWNERSHIP` means geometry owners differ between the AA
samples or between their owner and the centre ray, including background; it is not
a claim of a single color owner.
`CAD_PIXEL_EDGE` marks at least one sample touched by an edge. Color downsampling
uses premultiplied alpha averaging and outputs straight RGBA. Geometry-only stats
and centre owners cannot prove readable labels or engineering acceptance.

Feature edges derive independently per object from transformed mesh triangle
adjacency with explicit world-coordinate quantization step and crease angle.
Coplanar triangulation diagonals are suppressed; boundary, silhouette and crease
edges are candidates; nonmanifold edge count is exposed and those edges are
approximate. Lines are six-plane clipped and depth tested per sample, using
perspective reciprocal or orthographic affine depth. Edge self-depth epsilon is
numerical only and is not a physical clearance or engineering tolerance. Edge
color is opaque, and edges do not change geometry ID/depth. Quantization may merge
nearby vertices within a quantization cell, so this is mesh diagnostic output,
not exact topology or hidden-line acceptance.

`CadAlphaMode::BoundedLayers` validates a bound of 1..=8 and returns Unsupported;
all effective visible surface alpha below 1, including alpha zero, is rejected
instead of being rendered opaque or omitted. Labels_requested returns Unsupported;
no fonts, text layout or annotation hit maps are implemented. Textures remain
ignored and reported as such. Source visibility is not physical clash membership.

The 256 MiB conservative admission estimate includes output/sample allocations and
per-triangle adjacency. Pixel tests reserve sample resolve before rendering, then
each raster pass receives only the remaining aggregate budget; edge bounding-box
work is charged before each edge is drawn. Errors never return partial images. These
are deterministic application limits, independent of host available RAM. Oracles
in `tests/cad_contract.rs` are source only until executed by Root; no build or
runtime acceptance is claimed here.
