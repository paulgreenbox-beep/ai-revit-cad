//! Source-bound 2D description of a fastening block for downstream modelling.

use crate::acadsharp::{CadDrawing, CadEntity, CadSpaceKind};
use crate::acadsharp_projection::{extract_detail, project_space};
use drafting_core::{Bounds2, EntityGeometry, ImportEntity, Point2, UnitResolution};
use drafting_interop::LossReport;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

const MAX_FASTENER_GEOMETRY: usize = 4096;
const ENDPOINT_TOLERANCE_M: f64 = 1e-8;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum SourceStatus {
    VerifiedSource,
    DerivedFromGeometry,
    Ambiguous,
    Missing,
    Unsupported,
}

#[derive(Debug, Serialize)]
pub struct Sourced<T> {
    pub status: SourceStatus,
    pub value: Option<T>,
}

impl<T> Sourced<T> {
    fn known(status: SourceStatus, value: T) -> Self {
        Self {
            status,
            value: Some(value),
        }
    }

    fn unknown(status: SourceStatus) -> Self {
        Self {
            status,
            value: None,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct FastenerContourEdge {
    pub source_handle: String,
    pub reversed: bool,
}

#[derive(Debug, Serialize)]
pub struct FastenerContour {
    pub edges: Vec<FastenerContourEdge>,
    pub bounds_m: Bounds2,
}

#[derive(Debug, Serialize)]
pub struct FastenerCircularOpening {
    pub source_handle: String,
    pub centre_m: Point2,
    pub diameter_m: f64,
}

#[derive(Debug, Serialize)]
pub struct ElectricalFastenerSourceRecord<'a> {
    pub schema_version: u16,
    pub fastener_id: String,
    pub original_dwg_sha256: &'a str,
    pub layout_handle: Option<&'a str>,
    pub block_handle: &'a str,
    pub name: Sourced<&'a str>,
    pub article: Sourced<String>,
    pub source_counts: BTreeMap<String, usize>,
    pub source_layers: BTreeSet<&'a str>,
    pub unit_resolution: UnitResolution,
    pub projected_geometry: Vec<ImportEntity>,
    pub bounds_m: Sourced<Bounds2>,
    pub overall_size_m: Sourced<[f64; 2]>,
    pub closed_contours: Sourced<Vec<FastenerContour>>,
    pub circular_opening_candidates: Sourced<Vec<FastenerCircularOpening>>,
    pub thickness_m: Sourced<f64>,
    pub material: Sourced<String>,
    pub mount_points_m: Sourced<Vec<Point2>>,
    pub dimension_records: Sourced<Vec<&'a CadEntity>>,
    pub text_records: Sourced<Vec<&'a CadEntity>>,
    pub attribute_records: Sourced<Vec<&'a CadEntity>>,
    pub unsupported_fields: Vec<&'static str>,
    pub import_loss_report: LossReport,
}

/// `unit_override` is retained in provenance. An unresolved unit blocks the
/// record, since the dimensional fields in this contract are SI quantities.
pub fn extract_fastener<'a>(
    drawing: &'a CadDrawing,
    block_handle: &str,
    unit_override: Option<&str>,
) -> Result<ElectricalFastenerSourceRecord<'a>, String> {
    let detail = extract_detail(drawing, block_handle, None)?;
    if detail.space_kind != CadSpaceKind::Block {
        return Err("select a local block definition for fastener extraction".into());
    }
    let entity_count = detail
        .block_definitions
        .iter()
        .fold(detail.entities.len(), |count, block| {
            count.saturating_add(block.entities.len())
        });
    if entity_count > MAX_FASTENER_GEOMETRY {
        return Err("fastener block exceeds the source entity budget".into());
    }
    let entities: Vec<_> = detail
        .entities
        .iter()
        .chain(
            detail
                .block_definitions
                .iter()
                .flat_map(|block| block.entities.iter()),
        )
        .collect();
    let projection = project_space(drawing, block_handle, "fastener.dwg", unit_override)?;
    let unit_resolution = projection
        .report
        .unit_resolution
        .clone()
        .ok_or("fastener unit resolution is required")?;
    let visible_layers: BTreeSet<_> = projection
        .layers
        .iter()
        .filter(|layer| layer.visible)
        .map(|layer| layer.name.as_str())
        .collect();
    let projected_geometry: Vec<_> = projection
        .entities
        .into_iter()
        .filter(|entity| visible_layers.contains(entity.layer_name.as_str()))
        .collect();
    if projected_geometry.is_empty() || projected_geometry.len() > MAX_FASTENER_GEOMETRY {
        return Err("fastener has no bounded visible 2D projection".into());
    }
    let mut bounds: Option<Bounds2> = None;
    for entity in &projected_geometry {
        let next = entity
            .geometry
            .bounds()
            .map_err(|error| error.to_string())?;
        bounds = Some(bounds.map_or(next, |previous| previous.union(next)));
    }
    let bounds = bounds.ok_or("fastener bounds missing")?;
    let contours = closed_contours(&projected_geometry)?;
    let circles = projected_geometry
        .iter()
        .filter_map(|entity| {
            let EntityGeometry::Circle { center, radius } = entity.geometry else {
                return None;
            };
            let [contour] = contours.as_slice() else {
                return None;
            };
            let outer = contour.bounds_m;
            // Bounding-box containment is only a candidate, not a topology or
            // machining decision. Preserve the original circle handle.
            (center.x - radius > outer.min.x
                && center.x + radius < outer.max.x
                && center.y - radius > outer.min.y
                && center.y + radius < outer.max.y)
                .then(|| FastenerCircularOpening {
                    source_handle: entity.source_handle.clone().unwrap_or_default(),
                    centre_m: center,
                    diameter_m: radius * 2.0,
                })
        })
        .collect::<Vec<_>>();
    let annotation = |kinds: &[&str]| {
        let matches: Vec<_> = entities
            .iter()
            .copied()
            .filter(|entity| kinds.contains(&entity.kind.as_str()))
            .collect();
        if matches.is_empty() {
            Sourced::unknown(SourceStatus::Missing)
        } else {
            Sourced::known(SourceStatus::VerifiedSource, matches)
        }
    };
    let mut source_counts = BTreeMap::new();
    for entity in &entities {
        *source_counts.entry(entity.kind.clone()).or_default() += 1;
    }
    Ok(ElectricalFastenerSourceRecord {
        schema_version: 1,
        fastener_id: format!("{}:{}", drawing.source_sha256, detail.space_handle),
        original_dwg_sha256: detail.source_sha256,
        layout_handle: detail.layout_handle,
        block_handle: detail.space_handle,
        name: Sourced::known(SourceStatus::VerifiedSource, detail.space_name),
        article: Sourced::unknown(SourceStatus::Missing),
        source_counts,
        source_layers: entities
            .iter()
            .map(|entity| entity.layer.as_str())
            .collect(),
        unit_resolution,
        projected_geometry,
        bounds_m: Sourced::known(SourceStatus::DerivedFromGeometry, bounds),
        overall_size_m: Sourced::known(
            SourceStatus::DerivedFromGeometry,
            [bounds.max.x - bounds.min.x, bounds.max.y - bounds.min.y],
        ),
        closed_contours: if contours.is_empty() {
            Sourced::unknown(SourceStatus::Ambiguous)
        } else {
            Sourced::known(SourceStatus::DerivedFromGeometry, contours)
        },
        circular_opening_candidates: if circles.is_empty() {
            Sourced::unknown(SourceStatus::Missing)
        } else {
            Sourced::known(SourceStatus::Ambiguous, circles)
        },
        thickness_m: Sourced::unknown(SourceStatus::Missing),
        material: Sourced::unknown(SourceStatus::Missing),
        mount_points_m: Sourced::unknown(SourceStatus::Missing),
        dimension_records: annotation(&["DIMENSION"]),
        text_records: annotation(&["TEXT", "MTEXT"]),
        attribute_records: annotation(&["ATTRIB", "ATTDEF"]),
        unsupported_fields: vec![
            "dynamic_block_state",
            "bend_parameters",
            "bearing_capacity",
            "verified_3d_geometry",
        ],
        import_loss_report: projection.report,
    })
}

fn closed_contours(geometry: &[ImportEntity]) -> Result<Vec<FastenerContour>, String> {
    let mut result = Vec::new();
    let mut open = Vec::new();
    for entity in geometry {
        let handle = entity
            .source_handle
            .as_ref()
            .ok_or("fastener geometry lost source handle")?;
        match &entity.geometry {
            EntityGeometry::Polyline { closed: true, .. } => result.push(FastenerContour {
                edges: vec![FastenerContourEdge {
                    source_handle: handle.clone(),
                    reversed: false,
                }],
                bounds_m: entity
                    .geometry
                    .bounds()
                    .map_err(|error| error.to_string())?,
            }),
            EntityGeometry::Polyline {
                vertices,
                closed: false,
            } => {
                if let (Some(first), Some(last)) = (vertices.first(), vertices.last()) {
                    open.push((entity, first.point, last.point));
                }
            }
            EntityGeometry::Line { start, end } => open.push((entity, *start, *end)),
            _ => {}
        }
    }
    let mut used = vec![false; open.len()];
    for (seed, &(entity, start, mut end)) in open.iter().enumerate() {
        if used[seed] {
            continue;
        }
        used[seed] = true;
        let mut chain = vec![(entity, false)];
        while end.distance(start) > ENDPOINT_TOLERANCE_M {
            let mut candidates = open.iter().enumerate().filter_map(|(index, &(_, a, b))| {
                if used[index] {
                    return None;
                }
                if end.distance(a) <= ENDPOINT_TOLERANCE_M {
                    Some((index, b, false))
                } else if end.distance(b) <= ENDPOINT_TOLERANCE_M {
                    Some((index, a, true))
                } else {
                    None
                }
            });
            let Some((index, next, reverse)) = candidates.next() else {
                break;
            };
            if candidates.next().is_some() {
                break;
            }
            used[index] = true;
            chain.push((open[index].0, reverse));
            end = next;
        }
        if chain.len() < 2 || end.distance(start) > ENDPOINT_TOLERANCE_M {
            continue;
        }
        let mut bounds = Bounds2::from_points(start, start);
        let mut edges = Vec::with_capacity(chain.len());
        for (entity, reversed) in chain {
            bounds = bounds.union(
                entity
                    .geometry
                    .bounds()
                    .map_err(|error| error.to_string())?,
            );
            edges.push(FastenerContourEdge {
                source_handle: entity.source_handle.clone().unwrap_or_default(),
                reversed,
            });
        }
        result.push(FastenerContour {
            edges,
            bounds_m: bounds,
        });
    }
    Ok(result)
}
