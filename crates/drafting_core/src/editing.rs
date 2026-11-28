//! Analytical drafting operations planned as the existing transactional
//! Create/Edit operations. No mutable geometry store lives in this module.
use crate::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::f64::consts::TAU;

const MAX_SNAP_PARTS: usize = 4096;
const MAX_INTERSECTION_WORK: usize = 100_000;

fn sub(a: Point2, b: Point2) -> Point2 {
    Point2::new(a.x - b.x, a.y - b.y)
}
fn mul(a: Point2, t: f64) -> Point2 {
    Point2::new(a.x * t, a.y * t)
}
fn dot(a: Point2, b: Point2) -> f64 {
    a.x * b.x + a.y * b.y
}
fn cross(a: Point2, b: Point2) -> f64 {
    a.x * b.y - a.y * b.x
}
fn midpoint(a: Point2, b: Point2) -> Point2 {
    a.offset(mul(sub(b, a), 0.5))
}
fn line_parameter_tolerance(_a: Point2, _b: Point2) -> f64 {
    // Eligibility uses local normalized arithmetic, never absolute world
    // position: at 1e12 a valid 5 mm segment must not acquire a 7 mm aperture.
    32. * f64::EPSILON
}
fn in_line_segment(t: f64, a: Point2, b: Point2) -> bool {
    let epsilon = line_parameter_tolerance(a, b);
    (-epsilon..=1. + epsilon).contains(&t)
}
fn authored_line_endpoint(a: Point2, b: Point2, t: f64) -> Option<Point2> {
    let epsilon = line_parameter_tolerance(a, b);
    if t.abs() <= epsilon {
        Some(a)
    } else if (t - 1.).abs() <= epsilon {
        Some(b)
    } else {
        None
    }
}
fn checked(geometry: EntityGeometry) -> DraftResult<EntityGeometry> {
    geometry.validate(GeometryLimits::default())?;
    Ok(geometry)
}
fn offset_pair_work(geometry: &EntityGeometry) -> usize {
    let EntityGeometry::Polyline { vertices, closed } = geometry else {
        return 0;
    };
    let count = if *closed {
        vertices.len()
    } else {
        vertices.len().saturating_sub(1)
    };
    (count
        .saturating_sub(1)
        .saturating_mul(count.saturating_sub(2))
        / 2)
    .saturating_sub(usize::from(*closed && count >= 3))
}
fn check_offset_work(work: usize) -> DraftResult<()> {
    if work > MAX_INTERSECTION_WORK {
        Err(DraftError::new(
            "offset_budget",
            "offset nonadjacent-pair work budget exceeded",
        ))
    } else {
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "edit", rename_all = "snake_case", deny_unknown_fields)]
pub enum DraftEdit {
    Copy {
        delta: Point2,
    },
    Rotate {
        pivot: Point2,
        angle_radians: f64,
    },
    Mirror {
        axis_start: Point2,
        axis_end: Point2,
        copy: bool,
    },
    /// Positive distance is left of directed lines/polylines and increases
    /// the radius of circles/arcs. Offset always creates a new entity.
    Offset {
        distance: f64,
    },
}

fn visible_editable(snapshot: &DraftSnapshot, id: DraftEntityId) -> DraftResult<&DraftEntity> {
    let entity = snapshot.entity(id)?;
    let layer = snapshot
        .layers
        .get(&entity.layer_id)
        .ok_or_else(|| DraftError::new("layer_not_found", "entity layer is absent"))?;
    if layer.locked {
        return Err(DraftError::new(
            "locked_layer",
            "entity belongs to a locked layer",
        ));
    }
    if !layer.visible {
        return Err(DraftError::new(
            "hidden_layer",
            "editing hidden entities is not supported",
        ));
    }
    entity.geometry.validate(GeometryLimits::default())?;
    Ok(entity)
}

fn map_geometry(
    geometry: &EntityGeometry,
    map: impl Fn(Point2) -> Point2,
    angle_delta: f64,
    reflected: bool,
) -> DraftResult<EntityGeometry> {
    checked(match geometry {
        EntityGeometry::Line { start, end } => EntityGeometry::Line {
            start: map(*start),
            end: map(*end),
        },
        EntityGeometry::Circle { center, radius } => EntityGeometry::Circle {
            center: map(*center),
            radius: *radius,
        },
        EntityGeometry::Arc {
            center,
            radius,
            start_angle,
            sweep_angle,
        } => {
            // Reduce each angle through its actual trigonometric phase before
            // adding; a small rotation must survive a large legacy start angle.
            let phase = start_angle.sin().atan2(start_angle.cos());
            let delta = angle_delta.sin().atan2(angle_delta.cos());
            EntityGeometry::Arc {
                center: map(*center),
                radius: *radius,
                start_angle: (if reflected {
                    delta - phase
                } else {
                    delta + phase
                })
                .rem_euclid(TAU),
                sweep_angle: if reflected {
                    -sweep_angle
                } else {
                    *sweep_angle
                },
            }
        }
        EntityGeometry::Polyline { vertices, closed } => EntityGeometry::Polyline {
            vertices: vertices
                .iter()
                .map(|v| {
                    PolylineVertex::new(map(v.point), if reflected { -v.bulge } else { v.bulge })
                })
                .collect(),
            closed: *closed,
        },
    })
}

/// Produce ordinary commands for one revision-checked transaction. Selection
/// order does not affect allocation order; duplicate IDs are rejected.
pub fn plan_draft_edit(
    snapshot: &DraftSnapshot,
    ids: &[DraftEntityId],
    edit: DraftEdit,
) -> DraftResult<Vec<DraftOperation>> {
    if ids.is_empty() || ids.len() > MAX_DOCUMENT_ENTITIES {
        return Err(DraftError::new(
            "invalid_selection",
            "select at least one bounded set of entities",
        ));
    }
    let unique: BTreeSet<_> = ids.iter().copied().collect();
    if unique.len() != ids.len() {
        return Err(DraftError::new(
            "duplicate_entity",
            "selection contains a duplicate entity",
        ));
    }
    match edit {
        DraftEdit::Copy { delta } if !delta.is_finite() => {
            return Err(DraftError::new(
                "nonfinite_geometry",
                "copy delta must be finite",
            ));
        }
        DraftEdit::Rotate {
            pivot,
            angle_radians,
        } if !pivot.is_finite() || !angle_radians.is_finite() || angle_radians.abs() > 1e12 => {
            return Err(DraftError::new(
                "nonfinite_geometry",
                "rotation pivot and bounded angle must be finite",
            ));
        }
        DraftEdit::Mirror {
            axis_start,
            axis_end,
            ..
        } if !axis_start.is_finite()
            || !axis_end.is_finite()
            || axis_start.distance(axis_end) <= 1e-12 =>
        {
            return Err(DraftError::new(
                "degenerate_axis",
                "mirror axis requires distinct finite points",
            ));
        }
        DraftEdit::Offset { distance } if !distance.is_finite() || distance.abs() <= 1e-12 => {
            return Err(DraftError::new(
                "invalid_offset",
                "offset distance must be finite and nonzero",
            ));
        }
        _ => {}
    }
    if matches!(edit, DraftEdit::Offset { .. }) {
        // Charge the complete selection before generating any candidate or
        // entering any polyline pair loop. Per-entity caps cannot bound a batch.
        let mut work = 0usize;
        for id in &unique {
            work = work.saturating_add(offset_pair_work(&snapshot.entity(*id)?.geometry));
            check_offset_work(work)?;
        }
    }
    let mut operations = Vec::with_capacity(ids.len());
    for id in unique {
        let entity = visible_editable(snapshot, id)?;
        let (geometry, create) = match edit {
            DraftEdit::Copy { delta } => (checked(entity.geometry.translated(delta))?, true),
            DraftEdit::Rotate {
                pivot,
                angle_radians,
            } => {
                let (s, c) = angle_radians.sin_cos();
                (
                    map_geometry(
                        &entity.geometry,
                        |p| {
                            let d = sub(p, pivot);
                            pivot.offset(Point2::new(c * d.x - s * d.y, s * d.x + c * d.y))
                        },
                        angle_radians,
                        false,
                    )?,
                    false,
                )
            }
            DraftEdit::Mirror {
                axis_start,
                axis_end,
                copy,
            } => {
                let d = sub(axis_end, axis_start);
                let length = d.x.hypot(d.y);
                let u = mul(d, 1. / length);
                (
                    map_geometry(
                        &entity.geometry,
                        |p| {
                            let q = sub(p, axis_start);
                            axis_start.offset(sub(mul(u, 2. * dot(q, u)), q))
                        },
                        2. * u.y.atan2(u.x),
                        true,
                    )?,
                    copy,
                )
            }
            DraftEdit::Offset { distance } => (offset_geometry(&entity.geometry, distance)?, true),
        };
        operations.push(if create {
            DraftOperation::Create {
                drawing_id: snapshot.drawing_id,
                layer_id: entity.layer_id,
                geometry,
                style: entity.style.clone(),
            }
        } else {
            DraftOperation::Edit {
                drawing_id: snapshot.drawing_id,
                id,
                geometry,
            }
        });
    }
    Ok(operations)
}

/// Exact parallel line / concentric curve offset. Straight polyline joins use
/// intersections of adjacent offset support lines. Curved polyline offsets and
/// reversing or self-intersecting joins are rejected, never approximated.
pub fn offset_geometry(geometry: &EntityGeometry, distance: f64) -> DraftResult<EntityGeometry> {
    geometry.validate(GeometryLimits::default())?;
    check_offset_work(offset_pair_work(geometry))?;
    if !distance.is_finite() || distance.abs() <= 1e-12 {
        return Err(DraftError::new(
            "invalid_offset",
            "offset requires finite nonzero distance",
        ));
    }
    let result = match geometry {
        EntityGeometry::Line { start, end } => {
            let d = sub(*end, *start);
            let shift = mul(Point2::new(-d.y, d.x), distance / d.x.hypot(d.y));
            EntityGeometry::Line {
                start: start.offset(shift),
                end: end.offset(shift),
            }
        }
        EntityGeometry::Circle { center, radius } => EntityGeometry::Circle {
            center: *center,
            radius: radius + distance,
        },
        EntityGeometry::Arc {
            center,
            radius,
            start_angle,
            sweep_angle,
        } => EntityGeometry::Arc {
            center: *center,
            radius: radius + distance,
            start_angle: *start_angle,
            sweep_angle: *sweep_angle,
        },
        EntityGeometry::Polyline { vertices, closed } => {
            if vertices.iter().any(|v| v.bulge != 0.) {
                return Err(DraftError::new(
                    "unsupported_offset",
                    "curved polyline offset is not supported",
                ));
            }
            let n = vertices.len();
            let count = if *closed { n } else { n - 1 };
            let mut lines = Vec::with_capacity(count);
            for i in 0..count {
                let a = vertices[i].point;
                let b = vertices[(i + 1) % n].point;
                let d = sub(b, a);
                let shift = mul(Point2::new(-d.y, d.x), distance / d.x.hypot(d.y));
                lines.push((a.offset(shift), b.offset(shift)));
            }
            let mut shifted = Vec::with_capacity(n);
            for i in 0..n {
                let point = if !closed && i == 0 {
                    lines[0].0
                } else if !closed && i == n - 1 {
                    lines[count - 1].1
                } else {
                    let (a, b) = lines[(i + count - 1) % count];
                    let (c, d) = lines[i % count];
                    match support_line_intersection(a, b, c, d) {
                        Some((point, _, _)) => {
                            if point.distance(vertices[i].point) > distance.abs() * 1e6 {
                                return Err(DraftError::new(
                                    "invalid_offset",
                                    "offset miter exceeds supported limit",
                                ));
                            }
                            point
                        }
                        None if dot(sub(b, a), sub(d, c)) > 0. => midpoint(b, c),
                        None => {
                            return Err(DraftError::new(
                                "invalid_offset",
                                "offset has a reversing join",
                            ));
                        }
                    }
                };
                shifted.push(PolylineVertex::new(point, 0.));
            }
            for i in 0..count {
                if dot(
                    sub(vertices[(i + 1) % n].point, vertices[i].point),
                    sub(shifted[(i + 1) % n].point, shifted[i].point),
                ) <= 0.
                {
                    return Err(DraftError::new(
                        "invalid_offset",
                        "offset collapses or reverses a segment",
                    ));
                }
            }
            for i in 0..count {
                for j in i + 2..count {
                    if *closed && i == 0 && j == count - 1 {
                        continue;
                    }
                    if let Some((_, t, u)) = support_line_intersection(
                        shifted[i].point,
                        shifted[(i + 1) % n].point,
                        shifted[j].point,
                        shifted[(j + 1) % n].point,
                    ) {
                        if in_line_segment(t, shifted[i].point, shifted[(i + 1) % n].point)
                            && in_line_segment(u, shifted[j].point, shifted[(j + 1) % n].point)
                        {
                            return Err(DraftError::new(
                                "invalid_offset",
                                "offset produces a self-intersection",
                            ));
                        }
                    }
                }
            }
            EntityGeometry::Polyline {
                vertices: shifted,
                closed: *closed,
            }
        }
    };
    checked(result)
}

#[derive(Clone, Copy, Debug)]
enum Part {
    Line(Point2, Point2),
    Arc(AnalyticArc),
}
impl Part {
    fn bounds(self) -> Bounds2 {
        match self {
            Self::Line(a, b) => Bounds2::from_points(a, b),
            Self::Arc(a) => a.bounds(),
        }
    }
    fn contains(self, p: Point2) -> bool {
        match self {
            Self::Line(a, b) => {
                let d = sub(b, a);
                let t = dot(sub(p, a), d) / dot(d, d);
                in_line_segment(t, a, b)
            }
            Self::Arc(a) => a.contains_angle((p.y - a.center.y).atan2(p.x - a.center.x)),
        }
    }
    fn mid(self) -> Point2 {
        match self {
            Self::Line(a, b) => midpoint(a, b),
            Self::Arc(a) => a.point(0.5),
        }
    }
    fn parameter_tolerance(self) -> f64 {
        match self {
            Self::Line(a, b) => line_parameter_tolerance(a, b),
            Self::Arc(a) => 32. * f64::EPSILON / a.sweep_angle.abs().min(1.),
        }
    }
}

fn parts(geometry: &EntityGeometry) -> DraftResult<Vec<Part>> {
    geometry.validate(GeometryLimits::default())?;
    Ok(match geometry {
        EntityGeometry::Line { start, end } => vec![Part::Line(*start, *end)],
        EntityGeometry::Circle { center, radius } => vec![Part::Arc(AnalyticArc {
            center: *center,
            radius: *radius,
            start_angle: 0.,
            sweep_angle: TAU,
        })],
        EntityGeometry::Arc {
            center,
            radius,
            start_angle,
            sweep_angle,
        } => vec![Part::Arc(AnalyticArc {
            center: *center,
            radius: *radius,
            start_angle: *start_angle,
            sweep_angle: *sweep_angle,
        })],
        EntityGeometry::Polyline { vertices, closed } => {
            let count = if *closed {
                vertices.len()
            } else {
                vertices.len() - 1
            };
            let mut output = Vec::with_capacity(count);
            for i in 0..count {
                let a = vertices[i];
                let b = vertices[(i + 1) % vertices.len()];
                output.push(match bulge_arc(a.point, b.point, a.bulge)? {
                    Some(arc) => Part::Arc(arc),
                    None => Part::Line(a.point, b.point),
                });
            }
            output
        }
    })
}

fn support_line_intersection(
    a: Point2,
    b: Point2,
    c: Point2,
    d: Point2,
) -> Option<(Point2, f64, f64)> {
    let r = sub(b, a);
    let s = sub(d, c);
    let determinant = cross(r, s);
    if determinant.abs() <= 32. * f64::EPSILON * r.x.hypot(r.y) * s.x.hypot(s.y) {
        return None;
    }
    let t = cross(sub(c, a), s) / determinant;
    let u = cross(sub(c, a), r) / determinant;
    Some((a.offset(mul(r, t)), t, u))
}

fn intersections(a: Part, b: Part, finite_a: bool, finite_b: bool) -> Vec<Point2> {
    let points = match (a, b) {
        (Part::Line(a, b), Part::Line(c, d)) => support_line_intersection(a, b, c, d)
            .into_iter()
            // Clip using local parameters before constructing/rounding the
            // large world point. A rounded point alone loses this evidence.
            .filter(|(_, t, u)| {
                (!finite_a || in_line_segment(*t, a, b)) && (!finite_b || in_line_segment(*u, c, d))
            })
            .map(|(point, t, u)| {
                // Shared vertices have one authored coordinate. Recover it
                // from the retained part parameter rather than merging nearby
                // world points with an aperture that could erase real crossings.
                let first = finite_a.then(|| authored_line_endpoint(a, b, t)).flatten();
                let second = finite_b.then(|| authored_line_endpoint(c, d, u)).flatten();
                first.or(second).unwrap_or(point)
            })
            .collect(),
        (Part::Arc(_), Part::Line(..)) => return intersections(b, a, finite_b, finite_a),
        (Part::Line(a, b), Part::Arc(arc)) => {
            let (unit, length, along, perpendicular) =
                crate::geometry::line_projection_frame(a, b, arc.center);
            let squared = (arc.radius - perpendicular.abs()) * (arc.radius + perpendicular.abs());
            let scale = arc.radius.max(perpendicular.abs());
            if squared < -64. * f64::EPSILON * scale * scale {
                return Vec::new();
            }
            let half = squared.max(0.).sqrt();
            let offsets = if half == 0. {
                vec![0.]
            } else {
                vec![-half, half]
            };
            let projection = arc
                .center
                .offset(mul(Point2::new(-unit.y, unit.x), perpendicular));
            offsets
                .into_iter()
                .filter(|offset| !finite_a || in_line_segment((along + *offset) / length, a, b))
                .map(|offset| {
                    if finite_a {
                        if let Some(endpoint) =
                            authored_line_endpoint(a, b, (along + offset) / length)
                        {
                            return endpoint;
                        }
                    }
                    projection.offset(mul(unit, offset))
                })
                .collect()
        }
        (Part::Arc(a), Part::Arc(b)) => {
            let delta = sub(b.center, a.center);
            let distance = delta.x.hypot(delta.y);
            if distance == 0. {
                return Vec::new();
            } // coincident circles have no unique intersection
            let tolerance = 64. * f64::EPSILON * a.radius.max(b.radius).max(distance);
            if distance > a.radius + b.radius + tolerance
                || distance < (a.radius - b.radius).abs() - tolerance
            {
                return Vec::new();
            }
            let along = (distance + (a.radius - b.radius) * (a.radius + b.radius) / distance) * 0.5;
            let squared = (a.radius - along) * (a.radius + along);
            if squared < -tolerance * a.radius {
                return Vec::new();
            }
            let unit = mul(delta, 1. / distance);
            let center = a.center.offset(mul(unit, along));
            let half = squared.max(0.).sqrt();
            if half == 0. {
                vec![center]
            } else {
                let n = Point2::new(-unit.y, unit.x);
                vec![center.offset(mul(n, -half)), center.offset(mul(n, half))]
            }
        }
    };
    points
        .into_iter()
        .filter(|point| {
            (!finite_a || matches!(a, Part::Line(..)) || a.contains(*point))
                && (!finite_b || matches!(b, Part::Line(..)) || b.contains(*point))
        })
        .collect()
}

/// Finite analytic intersections, including polyline bulge arcs. Collinear
/// overlap and coincident circles yield no unique point. Results are sorted
/// and duplicate tangent/vertex points are removed.
pub fn geometry_intersections(
    first: &EntityGeometry,
    second: &EntityGeometry,
) -> DraftResult<Vec<Point2>> {
    let a = parts(first)?;
    let b = parts(second)?;
    if a.len().saturating_mul(b.len()) > MAX_INTERSECTION_WORK {
        return Err(DraftError::new(
            "intersection_budget",
            "intersection part budget exceeded",
        ));
    }
    let mut output = Vec::new();
    for a in a {
        for b in &b {
            if !a.bounds().intersects(b.bounds()) {
                continue;
            }
            output.extend(intersections(a, *b, true, true));
        }
    }
    sort_points(&mut output);
    Ok(output)
}
fn sort_points(points: &mut Vec<Point2>) {
    points.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
    // Adjacent representable world points may be distinct real crossings.
    points.dedup();
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SnapKind {
    Endpoint,
    Intersection,
    Midpoint,
    Center,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnapModes {
    pub endpoint: bool,
    pub midpoint: bool,
    pub center: bool,
    pub intersection: bool,
}
impl Default for SnapModes {
    fn default() -> Self {
        Self {
            endpoint: true,
            midpoint: true,
            center: true,
            intersection: true,
        }
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct SnapQuery {
    pub point: Point2,
    pub tolerance_m: f64,
    pub modes: SnapModes,
    pub excluded_ids: Vec<DraftEntityId>,
}
impl SnapQuery {
    pub fn new(point: Point2, tolerance_m: f64) -> Self {
        Self {
            point,
            tolerance_m,
            modes: SnapModes::default(),
            excluded_ids: Vec::new(),
        }
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct SnapCandidate {
    pub point: Point2,
    pub kind: SnapKind,
    pub entity_id: DraftEntityId,
    pub other_entity_id: Option<DraftEntityId>,
    pub sub_index: usize,
    pub distance_m: f64,
}

/// Snap arbitration is kind priority (endpoint, intersection, midpoint, center),
/// then distance, entity ID, other entity ID and part index. Tolerance is
/// inclusive in metres; UI callers convert logical pixels through their camera.
pub fn snap_point(
    snapshot: &DraftSnapshot,
    query: &SnapQuery,
) -> DraftResult<Option<SnapCandidate>> {
    if !query.point.is_finite()
        || !query.tolerance_m.is_finite()
        || query.tolerance_m <= 0.
        || query.tolerance_m > 1e12
    {
        return Err(DraftError::new(
            "invalid_snap_query",
            "snap requires a finite point and positive bounded tolerance",
        ));
    }
    let excluded: BTreeSet<_> = query.excluded_ids.iter().copied().collect();
    let region = Bounds2::from_points(query.point, query.point).expanded(query.tolerance_m);
    let mut best: Option<SnapCandidate> = None;
    let mut offer = |point: Point2,
                     kind: SnapKind,
                     id: DraftEntityId,
                     other: Option<DraftEntityId>,
                     index: usize| {
        let distance = point.distance(query.point);
        if distance > query.tolerance_m {
            return;
        }
        let candidate = SnapCandidate {
            point,
            kind,
            entity_id: id,
            other_entity_id: other,
            sub_index: index,
            distance_m: distance,
        };
        if best.as_ref().is_none_or(|old| {
            kind.cmp(&old.kind)
                .then(distance.total_cmp(&old.distance_m))
                .then(id.cmp(&old.entity_id))
                .then(other.cmp(&old.other_entity_id))
                .then(index.cmp(&old.sub_index))
                .is_lt()
        }) {
            best = Some(candidate);
        }
    };
    let mut nearby = Vec::new();
    for entity in snapshot.entities.values() {
        if excluded.contains(&entity.id)
            || !snapshot
                .layers
                .get(&entity.layer_id)
                .is_some_and(|l| l.visible)
        {
            continue;
        }
        let geometry = &entity.geometry;
        // Circle/arc centres may be snap candidates even when their curve
        // bounds do not intersect the cursor neighbourhood.
        if query.modes.center {
            match geometry {
                EntityGeometry::Circle { center, .. } | EntityGeometry::Arc { center, .. } => {
                    offer(*center, SnapKind::Center, entity.id, None, 0)
                }
                _ => {}
            }
        }
        if !geometry.bounds()?.intersects(region)
            && !(query.modes.center && matches!(geometry, EntityGeometry::Polyline { .. }))
        {
            continue;
        }
        let segments = parts(geometry)?;
        if query.modes.endpoint {
            match geometry {
                EntityGeometry::Line { start, end } => {
                    offer(*start, SnapKind::Endpoint, entity.id, None, 0);
                    offer(*end, SnapKind::Endpoint, entity.id, None, 1);
                }
                EntityGeometry::Arc { .. } => {
                    if let Part::Arc(a) = segments[0] {
                        offer(a.point(0.), SnapKind::Endpoint, entity.id, None, 0);
                        offer(a.point(1.), SnapKind::Endpoint, entity.id, None, 1);
                    }
                }
                EntityGeometry::Polyline { vertices, .. } => {
                    for (i, v) in vertices.iter().enumerate() {
                        offer(v.point, SnapKind::Endpoint, entity.id, None, i);
                    }
                }
                _ => {}
            }
        }
        for (index, part) in segments.into_iter().enumerate() {
            if query.modes.midpoint && !matches!(geometry, EntityGeometry::Circle { .. }) {
                offer(part.mid(), SnapKind::Midpoint, entity.id, None, index);
            }
            if query.modes.center && matches!(geometry, EntityGeometry::Polyline { .. }) {
                if let Part::Arc(a) = part {
                    offer(a.center, SnapKind::Center, entity.id, None, index);
                }
            }
            if query.modes.intersection && part.bounds().intersects(region) {
                if nearby.len() >= MAX_SNAP_PARTS {
                    return Err(DraftError::new(
                        "snap_budget",
                        "nearby analytical part budget exceeded",
                    ));
                }
                nearby.push((entity.id, index, part));
            }
        }
    }
    let mut work = 0;
    for i in 0..nearby.len() {
        for j in i + 1..nearby.len() {
            let (a_id, a_index, a) = nearby[i];
            let (b_id, b_index, b) = nearby[j];
            if a_id == b_id && a_index == b_index {
                continue;
            }
            if !a.bounds().intersects(b.bounds()) {
                continue;
            }
            work += 1;
            if work > MAX_INTERSECTION_WORK {
                return Err(DraftError::new(
                    "snap_budget",
                    "intersection work budget exceeded",
                ));
            }
            for p in intersections(a, b, true, true) {
                offer(p, SnapKind::Intersection, a_id, Some(b_id), a_index);
            }
        }
    }
    Ok(best)
}

fn boundary_parts(
    snapshot: &DraftSnapshot,
    id: DraftEntityId,
    boundaries: &[DraftEntityId],
) -> DraftResult<Vec<Part>> {
    if boundaries.is_empty() || boundaries.len() > MAX_DOCUMENT_ENTITIES {
        return Err(DraftError::new(
            "invalid_boundaries",
            "select at least one bounded boundary set",
        ));
    }
    let mut output = Vec::new();
    let mut seen = BTreeSet::new();
    for boundary in boundaries {
        if *boundary == id || !seen.insert(*boundary) {
            continue;
        }
        let entity = snapshot.entity(*boundary)?;
        if !snapshot
            .layers
            .get(&entity.layer_id)
            .is_some_and(|l| l.visible)
        {
            continue;
        }
        output.extend(parts(&entity.geometry)?);
        if output.len() > MAX_INTERSECTION_WORK {
            return Err(DraftError::new(
                "intersection_budget",
                "boundary part budget exceeded",
            ));
        }
    }
    if output.is_empty() {
        return Err(DraftError::new(
            "invalid_boundaries",
            "no visible distinct boundaries",
        ));
    }
    Ok(output)
}
fn arc_geometry(a: AnalyticArc) -> EntityGeometry {
    EntityGeometry::Arc {
        center: a.center,
        radius: a.radius,
        start_angle: a.start_angle.rem_euclid(TAU),
        sweep_angle: a.sweep_angle,
    }
}
fn arc_parameter(a: AnalyticArc, p: Point2) -> f64 {
    let angle = (p.y - a.center.y).atan2(p.x - a.center.x);
    let start = a.start_angle.sin().atan2(a.start_angle.cos());
    if a.sweep_angle > 0. {
        (angle - start).rem_euclid(TAU) / a.sweep_angle
    } else {
        (start - angle).rem_euclid(TAU) / -a.sweep_angle
    }
}
fn slice_geometry(part: Part, lo: f64, hi: f64) -> DraftResult<EntityGeometry> {
    checked(match part {
        Part::Line(a, b) => EntityGeometry::Line {
            start: a.offset(mul(sub(b, a), lo)),
            end: a.offset(mul(sub(b, a), hi)),
        },
        Part::Arc(a) => arc_geometry(AnalyticArc {
            start_angle: a.direction(lo).y.atan2(a.direction(lo).x),
            sweep_angle: a.sweep_angle * (hi - lo),
            ..a
        }),
    })
}
fn output_replacements(
    snapshot: &DraftSnapshot,
    entity: &DraftEntity,
    geometries: Vec<EntityGeometry>,
) -> DraftResult<Vec<DraftOperation>> {
    if geometries.is_empty() {
        return Err(DraftError::new(
            "empty_trim",
            "trim would remove the entire target",
        ));
    }
    let mut output = Vec::with_capacity(geometries.len());
    for (i, geometry) in geometries.into_iter().enumerate() {
        output.push(if i == 0 {
            DraftOperation::Edit {
                drawing_id: snapshot.drawing_id,
                id: entity.id,
                geometry,
            }
        } else {
            DraftOperation::Create {
                drawing_id: snapshot.drawing_id,
                layer_id: entity.layer_id,
                geometry,
                style: entity.style.clone(),
            }
        });
    }
    Ok(output)
}

/// Remove the interval of a line/arc/circle containing the picked point, split
/// only at finite visible boundary intersections. Remaining pieces retain
/// analytic geometry; a two-piece trim is one Edit plus one Create transaction.
pub fn plan_trim(
    snapshot: &DraftSnapshot,
    id: DraftEntityId,
    boundaries: &[DraftEntityId],
    pick: Point2,
) -> DraftResult<Vec<DraftOperation>> {
    if !pick.is_finite() {
        return Err(DraftError::new("invalid_pick", "trim pick must be finite"));
    }
    let entity = visible_editable(snapshot, id)?;
    if matches!(entity.geometry, EntityGeometry::Polyline { .. }) {
        return Err(DraftError::new(
            "unsupported_trim",
            "trim supports line, arc and circle targets",
        ));
    }
    let target = parts(&entity.geometry)?[0];
    let epsilon = target.parameter_tolerance();
    let boundaries = boundary_parts(snapshot, id, boundaries)?;
    let mut cuts = Vec::new();
    let mut cut_points = Vec::new();
    for b in boundaries {
        for p in intersections(target, b, true, true) {
            let parameter = match target {
                Part::Line(a, b) => dot(sub(p, a), sub(b, a)) / dot(sub(b, a), sub(b, a)),
                Part::Arc(a) => arc_parameter(a, p),
            };
            cuts.push(parameter);
            cut_points.push((parameter, p));
        }
    }
    cuts.sort_by(f64::total_cmp);
    cuts.dedup_by(|a, b| (*a - *b).abs() <= epsilon);
    let trim_slice = |lo: f64, hi: f64| -> DraftResult<EntityGeometry> {
        if let Part::Line(a, b) = target {
            let point_at = |t: f64| {
                if t == 0. {
                    a
                } else if t == 1. {
                    b
                } else {
                    cut_points
                        .iter()
                        .find(|(parameter, _)| *parameter == t)
                        .map(|(_, point)| *point)
                        .unwrap_or_else(|| a.offset(mul(sub(b, a), t)))
                }
            };
            // Keep the canonical crossing rather than reintroducing rounding
            // by reconstructing the same point from its target parameter.
            checked(EntityGeometry::Line {
                start: point_at(lo),
                end: point_at(hi),
            })
        } else {
            slice_geometry(target, lo, hi)
        }
    };
    let circular = matches!(entity.geometry, EntityGeometry::Circle { .. });
    if circular {
        if cuts.len() < 2 {
            return Err(DraftError::new(
                "no_trim_intersection",
                "circle trim requires two distinct boundary crossings",
            ));
        }
        let Part::Arc(a) = target else { unreachable!() };
        let t = arc_parameter(a, pick);
        if cuts.iter().any(|cut| (cut - t).abs() <= epsilon) {
            return Err(DraftError::new(
                "ambiguous_trim_pick",
                "pick lies on a boundary crossing",
            ));
        }
        let upper = cuts.partition_point(|v| *v <= t);
        let lo = if upper == 0 {
            cuts[cuts.len() - 1] - 1.
        } else {
            cuts[upper - 1]
        };
        let hi = if upper == cuts.len() {
            cuts[0] + 1.
        } else {
            cuts[upper]
        };
        let remaining = trim_slice(hi, lo + 1.)?;
        return output_replacements(snapshot, entity, vec![remaining]);
    }
    cuts.retain(|t| *t > epsilon && *t < 1. - epsilon);
    if cuts.is_empty() {
        return Err(DraftError::new(
            "no_trim_intersection",
            "no interior boundary crossing",
        ));
    }
    let t = match target {
        Part::Line(a, b) => {
            (dot(sub(pick, a), sub(b, a)) / dot(sub(b, a), sub(b, a))).clamp(0., 1.)
        }
        Part::Arc(a) => {
            let angle = (pick.y - a.center.y).atan2(pick.x - a.center.x);
            if a.contains_angle(angle) {
                arc_parameter(a, pick).clamp(0., 1.)
            } else if pick.distance(a.point(0.)) < pick.distance(a.point(1.)) {
                0.
            } else {
                1.
            }
        }
    };
    if cuts.iter().any(|cut| (cut - t).abs() <= epsilon) {
        return Err(DraftError::new(
            "ambiguous_trim_pick",
            "pick lies on a boundary crossing",
        ));
    }
    let lower = cuts
        .iter()
        .copied()
        .filter(|v| *v < t)
        .next_back()
        .unwrap_or(0.);
    let upper = cuts.iter().copied().find(|v| *v > t).unwrap_or(1.);
    let mut geometry = Vec::new();
    if lower > epsilon {
        geometry.push(trim_slice(0., lower)?);
    }
    if upper < 1. - epsilon {
        geometry.push(trim_slice(upper, 1.)?);
    }
    output_replacements(snapshot, entity, geometry)
}

/// Extend the endpoint nearest the pick to the first finite boundary crossing
/// beyond that endpoint. Lines and arcs retain the other endpoint unchanged.
pub fn plan_extend(
    snapshot: &DraftSnapshot,
    id: DraftEntityId,
    boundaries: &[DraftEntityId],
    pick: Point2,
) -> DraftResult<Vec<DraftOperation>> {
    if !pick.is_finite() {
        return Err(DraftError::new(
            "invalid_pick",
            "extend pick must be finite",
        ));
    }
    let entity = visible_editable(snapshot, id)?;
    if !matches!(
        entity.geometry,
        EntityGeometry::Line { .. } | EntityGeometry::Arc { .. }
    ) {
        return Err(DraftError::new(
            "unsupported_extend",
            "extend supports line and arc targets",
        ));
    }
    let target = parts(&entity.geometry)?[0];
    let epsilon = target.parameter_tolerance();
    let boundaries = boundary_parts(snapshot, id, boundaries)?;
    let (start, end) = match target {
        Part::Line(a, b) => (a, b),
        Part::Arc(a) => (a.point(0.), a.point(1.)),
    };
    let at_start = pick.distance(start) < pick.distance(end);
    let mut best: Option<f64> = None;
    for b in boundaries {
        for p in intersections(target, b, false, true) {
            let parameter = match target {
                Part::Line(a, b) => dot(sub(p, a), sub(b, a)) / dot(sub(b, a), sub(b, a)),
                Part::Arc(a) => {
                    let mut t = arc_parameter(a, p);
                    if at_start {
                        t -= TAU / a.sweep_angle.abs();
                    }
                    t
                }
            };
            if let Part::Arc(a) = target {
                let sweep = if at_start {
                    (1. - parameter) * a.sweep_angle.abs()
                } else {
                    parameter * a.sweep_angle.abs()
                };
                if sweep > TAU + 32. * f64::EPSILON {
                    continue;
                }
            }
            if (at_start && parameter < -epsilon) || (!at_start && parameter > 1. + epsilon) {
                if best.is_none_or(|old| {
                    if at_start {
                        parameter > old
                    } else {
                        parameter < old
                    }
                }) {
                    best = Some(parameter);
                }
            }
        }
    }
    let Some(parameter) = best else {
        return Err(DraftError::new(
            "no_extend_intersection",
            "no boundary crossing beyond the chosen endpoint",
        ));
    };
    let geometry = if at_start {
        slice_geometry(target, parameter, 1.)?
    } else {
        slice_geometry(target, 0., parameter)?
    };
    output_replacements(snapshot, entity, vec![geometry])
}
