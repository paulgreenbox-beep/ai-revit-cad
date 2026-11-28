//! Additive, bounded CAD diagnostics built on the legacy rasterizer.
use super::*;
use viewer_core::Aabb;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CadProjection { Perspective, Orthographic { vertical_span_m: f64 } }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CadEdgeMode { Off, Feature }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CadAlphaMode { Opaque, BoundedLayers { max_layers_per_sample: u8 } }
#[derive(Clone, Debug, PartialEq)]
pub struct CadStyle {
    pub projection: CadProjection,
    /// Grid per axis, exactly 1, 2 or 4. Even grids use an additional centre pass.
    pub aa_grid: u8,
    pub edge_mode: CadEdgeMode,
    pub edge_width_px: f64,
    pub edge_color: [u8; 4],
    /// World-space quantization step, applied independently within each object.
    pub weld_step_m: f64,
    pub crease_angle_radians: f64,
    pub alpha_mode: CadAlphaMode,
    /// Set this if labels are required; labels are not yet implemented.
    pub labels_requested: bool,
}
impl Default for CadStyle {
    fn default() -> Self { Self { projection: CadProjection::Perspective, aa_grid: 1,
        edge_mode: CadEdgeMode::Feature, edge_width_px: 1.0, edge_color: [10, 10, 10, 255],
        weld_step_m: 1.0e-7, crease_angle_radians: 0.35,
        alpha_mode: CadAlphaMode::Opaque, labels_requested: false } }
}
/// Bit 0: AA sample owners differ from each other or the centre owner, including
/// background. Bit 1: an edge covered a sample.
pub const CAD_PIXEL_MIXED_OWNERSHIP: u8 = 1;
pub const CAD_PIXEL_EDGE: u8 = 2;
#[derive(Clone, Debug, PartialEq)]
pub struct CadFrame {
    /// RGBA is downsampled; IDs/depth are independently sampled at pixel centre.
    pub image: RenderedImage,
    pub pixel_flags: Vec<u8>,
    pub aa_grid: u8,
    pub aggregate_pixel_tests: u64,
    pub edge_candidates: u64,
    /// An adjacency > 2 is a feature edge but is not manifold-verified.
    pub nonmanifold_edges: u64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CadViewPreset { Front, Side, Plan, Isometric }
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FittedCadCamera { pub camera: Camera, pub vertical_span_m: f64 }

/// Fit an orthographic camera to all eight corners of finite world-space bounds.
/// The camera's viewer projection remains its supported perspective value; the
/// returned span is the sole orthographic raster projection authority.
pub fn fit_cad_camera(bounds: Aabb, preset: CadViewPreset, width: u32, height: u32,
                      margin: f64) -> Result<FittedCadCamera, RenderError> {
    if !bounds.min.is_finite() || !bounds.max.is_finite() || bounds.is_empty()
        || width == 0 || height == 0 || !margin.is_finite() || margin < 1.0 || margin > 100.0 {
        return Err(RenderError::InvalidOptions("invalid fit bounds, dimensions or margin".into()));
    }
    let center = bounds.min * 0.5 + bounds.max * 0.5;
    let eye = match preset { CadViewPreset::Front => Vec3::new(0.0,-1.0,0.0),
        CadViewPreset::Side => Vec3::new(1.0,0.0,0.0), CadViewPreset::Plan => Vec3::Z,
        CadViewPreset::Isometric => unit(Vec3::new(1.0,-1.0,1.0), "isometric eye")? };
    let up_hint = if preset == CadViewPreset::Plan { Vec3::Y } else { Vec3::Z };
    let forward = eye * -1.0;
    let right = unit(forward.cross(up_hint), "fit right")?;
    let up = unit(right.cross(forward), "fit up")?;
    let mut extent_x: f64 = 0.0;
    let mut extent_y: f64 = 0.0;
    let mut extent_depth: f64 = 0.0;
    for x in [bounds.min.x, bounds.max.x] { for y in [bounds.min.y, bounds.max.y] {
        for z in [bounds.min.z, bounds.max.z] {
            let p = Vec3::new(x,y,z) - center;
            extent_x = extent_x.max(p.dot(right).abs());
            extent_y = extent_y.max(p.dot(up).abs());
            extent_depth = extent_depth.max(p.dot(eye).abs());
        }
    }}
    let span = (2.0 * extent_y.max(extent_x * height as f64 / width as f64) * margin).max(1.0e-6);
    let padding = (span * 0.05).max(1.0e-6);
    let distance = extent_depth + padding * 2.0;
    let far = distance + extent_depth + padding;
    if !center.is_finite() || !span.is_finite() || !distance.is_finite() || !far.is_finite() {
        return Err(RenderError::Numerical("fit overflow".into()));
    }
    let camera = Camera { position: center + eye * distance, target: center, pivot: center,
        up, near: padding, far, ..Camera::default() };
    camera.validate().map_err(|e| RenderError::InvalidCamera(e.to_string()))?;
    Ok(FittedCadCamera { camera, vertical_span_m: span })
}

type Key = [i64; 3];
struct Edge { a: Vec3, b: Vec3, normals: Vec<Vec3> }
fn key(p: Vec3, step: f64) -> Result<Key, RenderError> {
    let mut out = [0; 3];
    for (i, v) in [p.x,p.y,p.z].into_iter().enumerate() {
        let q = (v / step).round();
        if !q.is_finite() || q.abs() >= i64::MAX as f64 {
            return Err(RenderError::Numerical("edge weld coordinate overflow".into()));
        }
        out[i] = q as i64;
    }
    Ok(out)
}
fn camera_point(p: Vec3, v: View) -> Result<Vec3, RenderError> {
    let d = p - v.position;
    let result = Vec3::new(d.dot(v.right), d.dot(v.up), d.dot(v.forward));
    if !d.is_finite() || !result.is_finite() { return Err(RenderError::Numerical("edge transform overflow".into())); }
    Ok(result)
}
fn clip_segment(mut a: Vec3, mut b: Vec3, ps: &[Plane;6]) -> Result<Option<(Vec3,Vec3)>, RenderError> {
    for &p in ps {
        let da = plane_distance(p,a)?;
        let db = plane_distance(p,b)?;
        if da < 0.0 && db < 0.0 { return Ok(None); }
        if (da < 0.0) != (db < 0.0) {
            let x = da.abs(); let y = db.abs();
            let t = if x > y { 1.0 / (1.0 + y / x) } else { let r = x / y; r / (1.0+r) };
            let intersection = a * (1.0-t) + b * t;
            if !intersection.is_finite() { return Err(RenderError::Numerical("edge clipping overflow".into())); }
            if da < 0.0 { a = intersection; } else { b = intersection; }
        }
    }
    Ok(Some((a,b)))
}

/// Opaque-only CAD render. All nonunit effective alpha, including zero, is
/// rejected; no translucent geometry can silently become opaque or disappear.
/// `projection` controls rasterization regardless of the viewer pose's enum.
pub fn render_cad(scene: &Scene, camera: &Camera, options: &RenderOptions,
                  style: &CadStyle) -> Result<CadFrame, RenderError> {
    let (count, _) = preflight(scene, options)?;
    if ![1,2,4].contains(&style.aa_grid) || !style.edge_width_px.is_finite()
        || !(0.0..=16.0).contains(&style.edge_width_px) || !style.weld_step_m.is_finite()
        || style.weld_step_m <= 0.0 || !style.crease_angle_radians.is_finite()
        || !(0.0..=std::f64::consts::PI).contains(&style.crease_angle_radians) {
        return Err(RenderError::InvalidOptions("invalid CAD style".into()));
    }
    if style.labels_requested { return Err(RenderError::Unsupported("labels and font layout".into())); }
    if let CadAlphaMode::BoundedLayers { max_layers_per_sample } = style.alpha_mode {
        if !(1..=8).contains(&max_layers_per_sample) {
            return Err(RenderError::InvalidOptions("transparency layer bound must be 1..=8".into()));
        }
        return Err(RenderError::Unsupported("bounded transparency".into()));
    }
    if style.edge_color[3] != 255 { return Err(RenderError::Unsupported("translucent edges".into())); }
    for object in scene.objects().filter(|o| o.visible) {
        if object_color(object,options)[3] != 1.0 { return Err(RenderError::Unsupported("nonunit effective surface alpha, including zero".into())); }
    }
    let projection = match style.projection {
        CadProjection::Perspective => Projection::Perspective,
        CadProjection::Orthographic { vertical_span_m } if vertical_span_m.is_finite() && vertical_span_m > 0.0 => Projection::Orthographic { vertical_span: vertical_span_m },
        _ => return Err(RenderError::InvalidOptions("invalid orthographic span".into())),
    };
    let grid = style.aa_grid as u32;
    let mut sampled_options = options.clone();
    sampled_options.width = options.width.checked_mul(grid).ok_or_else(|| RenderError::Numerical("sample width overflow".into()))?;
    sampled_options.height = options.height.checked_mul(grid).ok_or_else(|| RenderError::Numerical("sample height overflow".into()))?;
    let samples = u64::from(sampled_options.width) * u64::from(sampled_options.height);
    limit("AA samples", samples, options.limits.max_pixels)?;
    preflight(scene, &sampled_options)?;
    // Account conservatively for centre/sample buffers, PNG, flags and adjacency.
    let triangles = scene.objects().map(|o| o.mesh.triangles().len() as u64).sum::<u64>();
    let bytes = samples.checked_mul(48).and_then(|n| n.checked_add((count as u64).checked_mul(48)?))
        .and_then(|n| n.checked_add(triangles.checked_mul(if style.edge_mode == CadEdgeMode::Feature { 768 } else { 0 })?))
        .ok_or_else(|| RenderError::Numerical("CAD working-byte overflow".into()))?;
    limit("CAD working bytes",bytes,256 * 1024 * 1024)?;
    // Reserve output resolve work before rasterizing; each following pass can
    // spend only the unconsumed portion of the caller's aggregate work limit.
    let budget=options.limits.max_pixel_tests;
    if samples >= budget { return Err(RenderError::LimitExceeded { resource:"pixel_tests".into(), requested:samples.saturating_add(1), limit:budget }); }
    let mut centre_options=options.clone();
    centre_options.limits.max_pixel_tests=budget-samples;
    let mut centre = render_impl(scene,camera,&centre_options,projection)?;
    let mut tests = samples.checked_add(centre.stats.pixel_tests).ok_or_else(|| RenderError::Numerical("pixel test overflow".into()))?;
    let mut sampled = if grid == 1 { centre.clone() } else {
        let remaining=budget-tests;
        if remaining == 0 { return Err(RenderError::LimitExceeded { resource:"pixel_tests".into(), requested:budget.saturating_add(1), limit:budget }); }
        sampled_options.limits.max_pixel_tests=remaining;
        let result=render_impl(scene,camera,&sampled_options,projection)?;
        tests=tests.checked_add(result.stats.pixel_tests).ok_or_else(|| RenderError::Numerical("pixel test overflow".into()))?;
        result
    };
    limit("pixel_tests", tests, options.limits.max_pixel_tests)?;
    let mut sample_edges = filled(samples as usize, false)?;
    let mut candidates = 0u64; let mut nonmanifold = 0u64;
    if style.edge_mode == CadEdgeMode::Feature && style.edge_width_px > 0.0 {
        let v = view(camera,&sampled_options,projection)?;
        let ps = planes(v)?;
        for object in scene.objects().filter(|o| o.visible) {
            let mut edges: BTreeMap<(Key,Key),Edge> = BTreeMap::new();
            for triangle in object.mesh.triangles() {
                let p = triangle.vertices.map(|x| object.transform.transform_point(x));
                if p.iter().any(|x| !x.is_finite()) { return Err(RenderError::Numerical("edge world overflow".into())); }
                let u = p[1]-p[0]; let w = p[2]-p[0];
                let scale = u.x.abs().max(u.y.abs()).max(u.z.abs()).max(w.x.abs()).max(w.y.abs()).max(w.z.abs());
                if !scale.is_finite() { return Err(RenderError::Numerical("edge normal overflow".into())); }
                if scale == 0.0 { continue; }
                let cross = (u/scale).cross(w/scale);
                if cross.length_squared() <= 1.0e-28 { continue; }
                let normal = unit(cross,"edge normal")?;
                for (i,j) in [(0,1),(1,2),(2,0)] {
                    let ki=key(p[i],style.weld_step_m)?; let kj=key(p[j],style.weld_step_m)?;
                    if ki == kj { continue; }
                    let pair = if ki < kj {(ki,kj)} else {(kj,ki)};
                    let e = edges.entry(pair).or_insert_with(|| Edge { a:p[i], b:p[j], normals:Vec::new() });
                    e.normals.push(normal);
                }
            }
            for edge in edges.values() {
                let n = edge.normals.len();
                let feature = if n != 2 { true } else {
                    let dot = edge.normals[0].dot(edge.normals[1]).clamp(-1.0,1.0);
                    // Suppress coplanar triangulation seams even with reversed winding.
                    let crease = dot.abs().acos() > style.crease_angle_radians;
                    let direction = if v.perspective { (edge.a + edge.b) * 0.5 - v.position } else { v.forward };
                    let silhouette = edge.normals[0].dot(direction) * edge.normals[1].dot(direction) < 0.0 && dot.abs() < 1.0 - 1.0e-10;
                    crease || silhouette
                };
                if !feature { continue; }
                candidates += 1;
                if n > 2 { nonmanifold += 1; }
                let Some((a,b)) = clip_segment(camera_point(edge.a,v)?,camera_point(edge.b,v)?,&ps)? else { continue; };
                let a=project(a,v,&sampled_options)?; let b=project(b,v,&sampled_options)?;
                let radius = style.edge_width_px * grid as f64 * 0.5;
                let min_x=(a.x.min(b.x)-radius-0.5).ceil().max(0.0) as usize;
                let max_x=(a.x.max(b.x)+radius-0.5).floor().min((sampled_options.width-1) as f64);
                let min_y=(a.y.min(b.y)-radius-0.5).ceil().max(0.0) as usize;
                let max_y=(a.y.max(b.y)+radius-0.5).floor().min((sampled_options.height-1) as f64);
                if max_x < min_x as f64 || max_y < min_y as f64 { continue; }
                let max_x=max_x as usize; let max_y=max_y as usize;
                let work=(max_x-min_x+1) as u64 * (max_y-min_y+1) as u64;
                tests=tests.checked_add(work).ok_or_else(|| RenderError::Numerical("edge work overflow".into()))?;
                limit("pixel_tests",tests,options.limits.max_pixel_tests)?;
                let dx=b.x-a.x; let dy=b.y-a.y; let len=dx*dx+dy*dy;
                if !len.is_finite() { return Err(RenderError::Numerical("edge screen overflow".into())); }
                for y in min_y..=max_y { for x in min_x..=max_x {
                    let px=x as f64+0.5; let py=y as f64+0.5;
                    let t=if len == 0.0 { 0.0 } else { (((px-a.x)*dx+(py-a.y)*dy)/len).clamp(0.0,1.0) };
                    let distance=(px-(a.x+t*dx)).hypot(py-(a.y+t*dy));
                    if distance > radius { continue; }
                    let z=if v.perspective { v.near / ((1.0-t)*(v.near/a.z)+t*(v.near/b.z)) } else { a.z*(1.0-t)+b.z*t };
                    if !z.is_finite() { return Err(RenderError::Numerical("edge depth overflow".into())); }
                    let index=y*sampled_options.width as usize+x;
                    // Numerical self-surface allowance, not a physical clearance tolerance.
                    let epsilon=64.0*f64::EPSILON*z.abs().max(sampled.depth[index].abs().min(v.far)).max(1.0);
                    if z <= sampled.depth[index] + epsilon {
                        sampled.rgba[index*4..index*4+4].copy_from_slice(&style.edge_color);
                        sample_edges[index]=true;
                    }
                }}
            }
        }
    }
    let mut flags=filled(count,0u8)?;
    for y in 0..options.height as usize { for x in 0..options.width as usize {
        let out=y*options.width as usize+x;
        let mut sums=[0u64;4]; let mut first=None; let mut mixed=false; let mut edge=false;
        for sy in 0..grid as usize { for sx in 0..grid as usize {
            let idx=(y*grid as usize+sy)*sampled_options.width as usize+x*grid as usize+sx;
            let id=sampled.object_ids[idx];
            if let Some(prev)=first { mixed |= prev != id; } else { first=Some(id); }
            edge |= sample_edges[idx];
            let alpha=sampled.rgba[idx*4+3] as u64;
            sums[3]+=alpha;
            for c in 0..3 { sums[c]+=(sampled.rgba[idx*4+c] as u64)*alpha; }
        }}
        let n=(grid*grid) as u64;
        for c in 0..3 { centre.rgba[out*4+c]=if sums[3] == 0 { 0 } else { ((sums[c]+sums[3]/2)/sums[3]) as u8 }; }
        centre.rgba[out*4+3]=((sums[3]+n/2)/n) as u8;
        if first != Some(centre.object_ids[out]) { mixed=true; }
        if mixed { flags[out] |= CAD_PIXEL_MIXED_OWNERSHIP; }
        if edge { flags[out] |= CAD_PIXEL_EDGE; }
    }}
    centre.png=encode_png(options.width,options.height,&centre.rgba)?;
    centre.stats.limitations.retain(|s| !s.contains("no antialiasing"));
    centre.stats.limitations.push("CAD opaque diagnostic: IDs/depth are centre-ray geometry, AA colors may have mixed owners; feature edges are approximate mesh adjacency and do not change IDs/depth. No labels, transparency, exact HLR or engineering acceptance.".into());
    Ok(CadFrame { image:centre,pixel_flags:flags,aa_grid:style.aa_grid,aggregate_pixel_tests:tests,edge_candidates:candidates,nonmanifold_edges:nonmanifold })
}
