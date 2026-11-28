//! Associative aligned dimensions. Records contain references, never a cached
//! measurement; glyphs are derived afresh from the authoritative drawing.
use crate::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "anchor", rename_all = "snake_case", deny_unknown_fields)]
pub enum DimensionAnchor {
    Fixed {
        point: Point2,
    },
    Entity {
        entity_id: DraftEntityId,
        location: DimensionLocation,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "location", rename_all = "snake_case", deny_unknown_fields)]
pub enum DimensionLocation {
    /// Physical endpoint of a line, arc or open polyline. Closed polylines
    /// have no endpoint and deliberately resolve this location as orphaned.
    Start,
    End,
    Center,
    /// Positional index for transient tools only. Insertion/reordering can
    /// rebind it; persistent authorities must reject this location unless
    /// they provide their own stable vertex identity contract.
    Vertex {
        index: usize,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LinearDimension {
    pub first: DimensionAnchor,
    pub second: DimensionAnchor,
    /// Signed displacement along the left normal of first -> second, in metres.
    pub offset_m: f64,
    /// Decimal places in the metre label (0..=8).
    pub precision: u8,
}

impl LinearDimension {
    pub fn validate(&self) -> DraftResult<()> {
        if !self.offset_m.is_finite() || self.offset_m.abs() > 1e12 || self.precision > 8 {
            return Err(DraftError::new(
                "invalid_dimension",
                "dimension offset/precision is outside the supported domain",
            ));
        }
        for anchor in [&self.first, &self.second] {
            match anchor {
                DimensionAnchor::Fixed { point }
                    if !point.is_finite() || point.x.abs() > 1e12 || point.y.abs() > 1e12 =>
                {
                    return Err(DraftError::new(
                        "invalid_dimension",
                        "dimension anchor must be a finite bounded point",
                    ));
                }
                DimensionAnchor::Entity {
                    entity_id,
                    location,
                } => {
                    if entity_id.get() == 0
                        || matches!(location, DimensionLocation::Vertex { index } if *index >= GeometryLimits::default().max_vertices)
                    {
                        return Err(DraftError::new(
                            "invalid_dimension",
                            "dimension reference is outside the supported domain",
                        ));
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DimensionStatus {
    Valid,
    Orphaned,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ResolvedLinearDimension {
    pub status: DimensionStatus,
    pub value_m: Option<f64>,
    pub label: String,
    pub segments: Vec<[Point2; 2]>,
    pub label_position: Option<Point2>,
    /// Also includes an entity whose requested location no longer exists.
    pub missing_entity_ids: Vec<DraftEntityId>,
    pub visible: bool,
}

fn resolve_anchor(snapshot: &DraftSnapshot, anchor: &DimensionAnchor) -> Option<Point2> {
    match anchor {
        DimensionAnchor::Fixed { point } => Some(*point),
        DimensionAnchor::Entity {
            entity_id,
            location,
        } => {
            let geometry = &snapshot.entities.get(entity_id)?.geometry;
            match (geometry, location) {
                (EntityGeometry::Line { start, .. }, DimensionLocation::Start) => Some(*start),
                (EntityGeometry::Line { end, .. }, DimensionLocation::End) => Some(*end),
                (
                    EntityGeometry::Circle { center, .. } | EntityGeometry::Arc { center, .. },
                    DimensionLocation::Center,
                ) => Some(*center),
                (
                    EntityGeometry::Arc {
                        center,
                        radius,
                        start_angle,
                        sweep_angle,
                    },
                    DimensionLocation::Start | DimensionLocation::End,
                ) => Some(
                    AnalyticArc {
                        center: *center,
                        radius: *radius,
                        start_angle: *start_angle,
                        sweep_angle: *sweep_angle,
                    }
                    .point(if *location == DimensionLocation::Start {
                        0.
                    } else {
                        1.
                    }),
                ),
                (
                    EntityGeometry::Polyline {
                        vertices,
                        closed: false,
                    },
                    DimensionLocation::Start,
                ) => vertices.first().map(|v| v.point),
                (
                    EntityGeometry::Polyline {
                        vertices,
                        closed: false,
                    },
                    DimensionLocation::End,
                ) => vertices.last().map(|v| v.point),
                (
                    EntityGeometry::Polyline { vertices, .. },
                    DimensionLocation::Vertex { index },
                ) => vertices.get(*index).map(|v| v.point),
                _ => None,
            }
        }
    }
}

pub fn resolve_linear_dimension(
    snapshot: &DraftSnapshot,
    dimension: &LinearDimension,
) -> DraftResult<ResolvedLinearDimension> {
    dimension.validate()?;
    let mut missing = Vec::new();
    let mut visible = true;
    for anchor in [&dimension.first, &dimension.second] {
        if let DimensionAnchor::Entity { entity_id, .. } = anchor {
            if resolve_anchor(snapshot, anchor).is_none() {
                missing.push(*entity_id);
            }
            visible &= snapshot
                .entities
                .get(entity_id)
                .and_then(|e| snapshot.layers.get(&e.layer_id))
                .is_some_and(|l| l.visible);
        }
    }
    missing.sort();
    missing.dedup();
    let mut resolved = ResolvedLinearDimension {
        status: DimensionStatus::Orphaned,
        value_m: None,
        label: "[orphaned]".into(),
        segments: Vec::new(),
        label_position: None,
        missing_entity_ids: missing,
        visible,
    };
    let (Some(first), Some(second)) = (
        resolve_anchor(snapshot, &dimension.first),
        resolve_anchor(snapshot, &dimension.second),
    ) else {
        return Ok(resolved);
    };
    let length = first.distance(second);
    if !length.is_finite() || length <= GeometryLimits::default().linear_tolerance_m {
        return Err(DraftError::new(
            "degenerate_dimension",
            "dimension anchors coincide or their distance is not finite",
        ));
    }
    let tangent = Point2::new((second.x - first.x) / length, (second.y - first.y) / length);
    let normal = Point2::new(-tangent.y, tangent.x);
    let shift = Point2::new(normal.x * dimension.offset_m, normal.y * dimension.offset_m);
    let a = first.offset(shift);
    let b = second.offset(shift);
    let tick_length = (length * 0.02).min(dimension.offset_m.abs().max(length * 0.01) * 0.2);
    let tick = Point2::new(
        (tangent.x + normal.x) * tick_length,
        (tangent.y + normal.y) * tick_length,
    );
    resolved.segments = vec![
        [first, a],
        [second, b],
        [a, b],
        [Point2::new(a.x - tick.x, a.y - tick.y), a.offset(tick)],
        [Point2::new(b.x - tick.x, b.y - tick.y), b.offset(tick)],
    ];
    if resolved
        .segments
        .iter()
        .flatten()
        .any(|p| !p.is_finite() || p.x.abs() > 1e12 || p.y.abs() > 1e12)
    {
        return Err(DraftError::new(
            "dimension_geometry_budget",
            "dimension glyph exceeds the drawing domain",
        ));
    }
    resolved.status = DimensionStatus::Valid;
    resolved.value_m = Some(length);
    resolved.label = format!("{:.*} m", dimension.precision as usize, length);
    resolved.label_position = Some(Point2::new(
        a.x + (b.x - a.x) * 0.5,
        a.y + (b.y - a.y) * 0.5,
    ));
    Ok(resolved)
}
