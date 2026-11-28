//! Analytic drafting projection of one selected CAD space. The worker's raw
//! drawing remains the authority for dimensions, text, hatches and block data.

use crate::acadsharp::{
    CadDrawing, CadEntity, CadLayer, CadLoss, CadSourceFormat, CadSpace, CadSpaceKind,
};
use super::acadsharp_leader::{leader_arrow_polygons, leader_content_unsupported, leader_geometry_partial, leader_segments, UNSUPPORTED_LEADER_CONTENT, UNSUPPORTED_LEADER_GEOMETRY};
use super::acadsharp_picture::{dimension_picture, dimension_picture_non_geometry, solid_polygon};
use crate::acadsharp_viewport::leader_kind;
use drafting_core::{
    DraftStyle, DrawingId, EntityGeometry, GeometryLimits, ImportBatch, ImportEntity, ImportLayer,
    ImportSourceSpec, MAX_DOCUMENT_ENTITIES, MAX_LAYERS, Point2, PolylineVertex, UnitResolution,
};
use drafting_interop::{DxfUnitChoice, LossItem, LossReport, LossSeverity};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::f64::consts::TAU;

const MAX_PROJECTED_VERTICES: usize = 65_536;
const MAX_VISITED_ENTITIES: usize = MAX_DOCUMENT_ENTITIES * 4;
const MAX_MODEL_REGION_VISITS: usize = 1_000_000;
const MAX_INSERT_DEPTH: usize = 8;
const MAX_LOSSES: usize = 256;
const MAX_DETAIL_BLOCKS: usize = 1024;
const MAX_DETAIL_ENTITIES: usize = 100_000;
const MAX_DETAIL_REFERENCE_WARNINGS: usize = 512;
const NORMAL_TOLERANCE: f64 = 1e-10;
const PLANE_TOLERANCE_M: f64 = 1e-9;
const MAX_IMPORTED_FILL_BYTES: usize = 48 * 1024;

/// Axis-aligned area in the source Model Space XY drawing units.
#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct DwgModelRegion {
    pub min: [f64; 2],
    pub max: [f64; 2],
}

impl DwgModelRegion {
    pub fn validate(self) -> Result<Self, String> {
        if self.min.into_iter().chain(self.max).any(|v| !v.is_finite() || v.abs() > 1.0e12)
            || (0..2).any(|i| self.min[i] >= self.max[i])
        {
            return Err("Model Space region requires finite, increasing X and Y coordinates".into());
        }
        Ok(self)
    }

    fn intersects(self, geometry: &EntityGeometry, scale: f64) -> bool {
        geometry.bounds().is_ok_and(|bounds| {
            bounds.min.x <= self.max[0] * scale && bounds.max.x >= self.min[0] * scale
                && bounds.min.y <= self.max[1] * scale && bounds.max.y >= self.min[1] * scale
        })
    }
}

#[derive(Debug)]
pub struct DwgProjection {
    pub source: Option<ImportSourceSpec>,
    pub report: LossReport,
    pub layers: Vec<ImportLayer>,
    pub entities: Vec<ImportEntity>,
    pub decision_required: bool,
    pub can_apply: bool,
}

impl DwgProjection {
    pub fn to_batch(
        &self,
        drawing: DrawingId,
        accept_critical_losses: bool,
    ) -> Result<ImportBatch, String> {
        if self.decision_required {
            return Err(
                "a physical unit decision is required before importing this CAD space".into(),
            );
        }
        if !self.can_apply {
            return Err("no applicable CAD geometry was projected".into());
        }
        if self.report.has_critical() && !accept_critical_losses {
            return Err(
                "review and explicitly accept the CAD projection losses before import".into(),
            );
        }
        let source = self
            .source
            .clone()
            .ok_or("projected CAD provenance is missing")?;
        source.validate().map_err(|error| error.to_string())?;
        Ok(ImportBatch {
            drawing_id: drawing,
            source,
            layers: self.layers.clone(),
            entities: self.entities.clone(),
        })
    }
}

/// Source-native geometry and metadata for a selected entity or space and its
/// transitive local block definitions. Coordinates have not been transformed.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CadDetail<'a> {
    pub protocol: u16,
    pub backend: &'a str,
    pub backend_version: &'a str,
    pub source_sha256: &'a str,
    pub source_bytes: usize,
    pub format: CadSourceFormat,
    pub cad_version: &'a str,
    pub model_insunits: u16,
    pub space_handle: &'a str,
    pub space_name: &'a str,
    pub space_kind: CadSpaceKind,
    pub layout_handle: Option<&'a str>,
    pub base_point: Option<[f64; 3]>,
    pub space_metadata: &'a Map<String, Value>,
    pub selected_entity_handle: Option<&'a str>,
    pub entities: &'a [CadEntity],
    pub block_definitions: Vec<&'a CadSpace>,
    pub layers: &'a [CadLayer],
    pub reference_warnings: Vec<CadDetailReferenceWarning<'a>>,
    pub reference_warning_count: usize,
    pub drawing_reader_losses: &'a [CadLoss],
    pub drawing_reader_loss_count: usize,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CadDetailReferenceWarning<'a> {
    pub code: &'static str,
    pub entity_handle: &'a str,
    pub block_handle: Option<&'a str>,
}

pub fn extract_detail<'a>(
    drawing: &'a CadDrawing,
    space_handle: &str,
    entity_handle: Option<&str>,
) -> Result<CadDetail<'a>, String> {
    let space = selected_space(drawing, space_handle)?;
    if is_external(space) {
        return Err("cannot extract geometry of an external reference".into());
    }
    let selected = entity_handle
        .map(|handle| {
            space
                .entities
                .iter()
                .find(|entity| entity.handle.eq_ignore_ascii_case(handle))
                .ok_or("selected entity does not belong to the selected CAD space")
        })
        .transpose()?;
    let entities = selected.map_or(space.entities.as_slice(), std::slice::from_ref);
    if entities.len() > MAX_DETAIL_ENTITIES {
        return Err(
            "selected CAD detail exceeds the entity budget; select an individual entity".into(),
        );
    }
    let blocks: BTreeMap<_, _> = drawing
        .spaces
        .iter()
        .filter(|s| s.kind == CadSpaceKind::Block)
        .map(|s| (s.handle.to_ascii_uppercase(), s))
        .collect();
    let mut seen = BTreeSet::new();
    // When a single entity is selected from a block, include the complete
    // definition if a local recursive reference points back to that block.
    if selected.is_none() {
        seen.insert(space.handle.to_ascii_uppercase());
    }
    let mut pending = VecDeque::from([entities]);
    let mut detail = CadDetail {
        protocol: drawing.protocol,
        backend: &drawing.backend,
        backend_version: &drawing.backend_version,
        source_sha256: &drawing.source_sha256,
        source_bytes: drawing.source_bytes,
        format: drawing.format,
        cad_version: &drawing.version,
        model_insunits: drawing.units,
        space_handle: &space.handle,
        space_name: &space.name,
        space_kind: space.kind,
        layout_handle: space.layout_handle.as_deref(),
        base_point: space.base_point,
        space_metadata: &space.metadata,
        selected_entity_handle: selected.map(|entity| entity.handle.as_str()),
        entities,
        block_definitions: Vec::new(),
        layers: &drawing.layers,
        reference_warnings: Vec::new(),
        reference_warning_count: 0,
        drawing_reader_losses: &drawing.losses,
        drawing_reader_loss_count: drawing.loss_count,
    };
    let mut entity_count = entities.len();
    while let Some(entities) = pending.pop_front() {
        for entity in entities {
            if !matches!(entity.kind.as_str(), "INSERT" | "DIMENSION") {
                continue;
            }
            let block_handle = entity
                .geometry
                .as_ref()
                .and_then(|value| value["blockHandle"].as_str())
                .filter(|handle| !matches!(*handle, "" | "0"));
            let local_block =
                block_handle.and_then(|handle| blocks.get(&handle.to_ascii_uppercase()));
            let code = match local_block {
                Some(block) if is_external(block) => "external_block_reference_not_loaded",
                Some(block) => {
                    if seen.insert(block.handle.to_ascii_uppercase()) {
                        entity_count += block.entities.len();
                        if entity_count > MAX_DETAIL_ENTITIES
                            || detail.block_definitions.len() >= MAX_DETAIL_BLOCKS
                        {
                            return Err(
                                "referenced CAD blocks exceed the detail extraction budget".into(),
                            );
                        }
                        pending.push_back(&block.entities);
                        detail.block_definitions.push(block);
                    }
                    continue;
                }
                None if block_handle.is_some() || entity.kind == "INSERT" => {
                    "unresolved_local_block_reference"
                }
                None => continue,
            };
            detail.reference_warning_count += 1;
            if detail.reference_warnings.len() < MAX_DETAIL_REFERENCE_WARNINGS {
                detail.reference_warnings.push(CadDetailReferenceWarning {
                    code,
                    entity_handle: &entity.handle,
                    block_handle,
                });
            }
        }
    }
    Ok(detail)
}

/// Project only the selected model, paper layout, or block definition. Paper
/// space coordinates use paper units. A viewport remains raw CAD metadata.
pub fn project_space(
    drawing: &CadDrawing,
    space_handle: &str,
    source_name: &str,
    unit_override: Option<&str>,
) -> Result<DwgProjection, String> {
    project_space_region(drawing, space_handle, source_name, unit_override, None)
}

pub fn project_space_region(
    drawing: &CadDrawing,
    space_handle: &str,
    source_name: &str,
    unit_override: Option<&str>,
    model_region: Option<DwgModelRegion>,
) -> Result<DwgProjection, String> {
    if !valid_name(source_name) {
        return Err("invalid source display name".into());
    }
    let space = selected_space(drawing, space_handle)?;
    let model_region = model_region.map(DwgModelRegion::validate).transpose()?;
    if model_region.is_some() && space.kind != CadSpaceKind::Model {
        return Err("A Model Space region can only be applied to Model Space".into());
    }
    let mut report = LossReport {
        source_sha256: Some(drawing.source_sha256.clone()),
        ..LossReport::default()
    };
    let Some(resolution) = resolve_units(drawing, space, unit_override)? else {
        push_loss(
            &mut report,
            "unit_resolution_required",
            "the selected space has no supported physical unit; select one explicitly",
            Some(&space.handle),
            true,
        );
        append_reader_losses(&mut report, drawing);
        return Ok(DwgProjection {
            source: None,
            report,
            layers: Vec::new(),
            entities: Vec::new(),
            decision_required: true,
            can_apply: false,
        });
    };
    report.unit_resolution = Some(resolution.clone());
    push_loss(
        &mut report,
        "dwg_drafting_style_subset",
        "Drafting projection uses analytic geometry, basic layer color and visibility; CAD linetypes, lineweights, and entity style overrides are retained only where available in the readback",
        None,
        false,
    );
    if space.kind == CadSpaceKind::Layout {
        push_loss(
            &mut report,
            "dwg_paper_layout_binding_not_applied",
            "paper-space geometry is projected in paper units; plot settings and model viewports do not become drawing-sheet bindings",
            Some(&space.handle),
            true,
        );
    }
    if model_region.is_some() {
        push_loss(
            &mut report,
            "dwg_model_region_geometry_subset",
            "The region imports supported entities whose XY bounds intersect it. A paper viewport clips their full geometry for printing. This does not create or reconstruct a DWG Layout.",
            Some(&space.handle),
            false,
        );
    }
    let exact_model_region = model_region.map(|region| recognized_frame_region(drawing, space, region));
    let mut state = ProjectionState {
        source_layers: drawing
            .layers
            .iter()
            .map(|layer| (layer.name.to_ascii_uppercase(), layer))
            .collect(),
        blocks: drawing
            .spaces
            .iter()
            .filter(|s| s.kind == CadSpaceKind::Block)
            .map(|s| (s.handle.to_ascii_uppercase(), s))
            .collect(),
        scale_to_m: resolution.scale_to_m,
        model_region: exact_model_region,
        layers: BTreeMap::new(),
        entities: Vec::new(),
        handles: BTreeSet::new(),
        vertices: 0,
        visited: 0,
        tables: Vec::new(),
        table_bytes: 0,
        fills: Vec::new(),
        fill_bytes: 0,
        capped: false,
        report,
    };
    if is_external(space) {
        state.skip(
            "xref_not_followed",
            "external reference geometry is not loaded",
            Some(&space.handle),
        );
    } else {
        let mut active_blocks = vec![space.handle.as_str()];
        state.walk(space, Transform::IDENTITY, "", None, &mut active_blocks, false);
    }
    state.report.converted_count = state.entities.len();
    append_reader_losses(&mut state.report, drawing);
    let (region_labels, dimensions) = if let Some(region) = exact_model_region {
        let region_text = crate::acadsharp_viewport::model_region_text(
            drawing, space, region, resolution.scale_to_m,
        );
        let labels = region_text.labels;
        if !labels.is_empty() {
            push_loss(&mut state.report, "dwg_model_label_approximation",
                "Supported Model Space labels retain source paths for printing. Font substitution and text shaping may differ from DWG.",
                Some(&space.handle), false);
            for label in &labels {
                if !state.layers.contains_key(&label.layer_name) && state.layers.len() < MAX_LAYERS {
                    let layer = drafting_layer(state.source_layers.get(&label.layer_name.to_ascii_uppercase()).copied(), &label.layer_name);
                    state.layers.insert(layer.name.clone(), layer);
                }
            }
        }
        if region_text.capped {
            state.skip("dwg_model_label_budget", "Model Space labels exceeded the import limit", Some(&space.handle));
        }
        if region_text.affine_approximated {
            push_loss(&mut state.report, "dwg_affine_text_approximation", "A reflected or nonuniform text transform cannot be reproduced exactly.", Some(&space.handle), false);
        }
        if region_text.unsupported_tables > 0 {
            state.skip(crate::acadsharp_table::UNSUPPORTED_TABLE_CONTENT, "Some table cells do not have a supported printable projection.", Some(&space.handle));
        }
        if region_text.omitted_inserts > 0 {
            push_loss(&mut state.report, "dwg_model_insert_annotation_omitted", "Some external, invalid or unsupported INSERT branches could not provide annotation.", Some(&space.handle), false);
        }
        if region_text.duplicate_paths > 0 {
            push_loss(&mut state.report, "dwg_model_duplicate_annotation_path", "Duplicate annotation source paths were omitted.", Some(&space.handle), false);
        }
        (Some(labels), region_text.dimensions)
    } else {
        (None, Vec::new())
    };
    let has_labels = region_labels.as_ref().is_some_and(|labels| !labels.is_empty());
    let frame = model_region.and_then(|region| {
        crate::acadsharp_model_frame::find_model_frame(drawing, space, region, resolution.scale_to_m)
    });
    let source = ImportSourceSpec {
        name: source_name.into(),
        sha256: drawing.source_sha256.clone(),
        unit_resolution: resolution,
        report: json!({
            "backend": drawing.backend,
            "backend_version": drawing.backend_version,
            "original_cad_sha256": drawing.source_sha256,
            "source_bytes": drawing.source_bytes,
            "format": drawing.format,
            "cad_version": drawing.version,
            "space_handle": space.handle,
            "space_name": space.name,
            "space_kind": space.kind,
            "layout_handle": space.layout_handle,
            "model_region": model_region,
            "model_region_effective": exact_model_region,
            "model_region_labels_v1": region_labels,
            "model_region_fills_v1": state.fills,
            "dimension_annotations_v1": dimensions,
            "source_model_frame_v1": frame,
            "table_content_v1": state.tables,
            "source_handle_convention": "Original handle or nested INSERT/DIMENSION path followed by the source entity handle; generated table or leader segments have indexed suffixes.",
            "projection_losses": state.report,
        }),
    };
    source.validate().map_err(|error| error.to_string())?;
    Ok(DwgProjection {
        source: Some(source),
        report: state.report,
        layers: state.layers.into_values().collect(),
        can_apply: (!state.entities.is_empty() || has_labels || !state.fills.is_empty()) && !state.capped,
        entities: state.entities,
        decision_required: false,
    })
}

fn selected_space<'a>(drawing: &'a CadDrawing, handle: &str) -> Result<&'a CadSpace, String> {
    drawing
        .spaces
        .iter()
        .find(|space| space.handle.eq_ignore_ascii_case(handle))
        .ok_or_else(|| "selected CAD space handle was not found".into())
}

pub(super) fn recognized_frame_region(
    drawing: &CadDrawing,
    model: &CadSpace,
    region: DwgModelRegion,
) -> DwgModelRegion {
    let Some(frame) = crate::acadsharp_model_frame::find_model_frame(drawing, model, region, 1.0) else {
        return region;
    };
    // Region text is commonly entered to six decimals. Snap only matching frame
    // edges; a broader selection keeps its independently specified boundaries.
    let snap = |value: f64, exact: f64| {
        let tolerance = 5e-7 + 8.0 * f64::EPSILON * exact.abs().max(value.abs());
        if (value - exact).abs() <= tolerance { exact } else { value }
    };
    DwgModelRegion {
        min: [0, 1].map(|axis| snap(region.min[axis], frame.bounds_m[0][axis])),
        max: [0, 1].map(|axis| snap(region.max[axis], frame.bounds_m[1][axis])),
    }
}

struct ProjectionState<'a> {
    source_layers: BTreeMap<String, &'a CadLayer>,
    blocks: BTreeMap<String, &'a CadSpace>,
    scale_to_m: f64,
    model_region: Option<DwgModelRegion>,
    layers: BTreeMap<String, ImportLayer>,
    entities: Vec<ImportEntity>,
    handles: BTreeSet<String>,
    vertices: usize,
    visited: usize,
    tables: Vec<Value>,
    table_bytes: usize,
    fills: Vec<ImportedFill>,
    fill_bytes: usize,
    capped: bool,
    report: LossReport,
}

#[derive(Serialize)]
struct ImportedFill {
    points_m: Vec<Point2>,
    layer_name: String,
    source_path: String,
}

impl<'a> ProjectionState<'a> {
    fn walk(
        &mut self,
        space: &'a CadSpace,
        transform: Transform,
        handle_prefix: &str,
        parent_layer: Option<&str>,
        active_blocks: &mut Vec<&'a str>,
        in_dimension_picture: bool,
    ) {
        for entity in &space.entities {
            if self.capped {
                break;
            }
            let limit = if self.model_region.is_some() { MAX_MODEL_REGION_VISITS } else { MAX_VISITED_ENTITIES };
            if self.visited >= limit {
                self.limit("CAD expansion exceeded the visited-entity budget");
                break;
            }
            self.visited += 1;
            if let Some(region) = self.model_region
                && let Some(bounds) = entity_source_bounds(entity, transform)
                && ((0..2).any(|i| bounds[1][i] < region.min[i] || bounds[0][i] > region.max[i]))
            {
                continue;
            }
            self.report.entity_count += 1;
            let Some(handle) = projected_handle(handle_prefix, &entity.handle) else {
                self.skip(
                    "invalid_cad_handle_path",
                    "invalid source handle or expanded path over 64 bytes",
                    Some(&entity.handle),
                );
                continue;
            };
            if entity.metadata.get("invisible").and_then(Value::as_bool) == Some(true) {
                self.skip(
                    "invisible_cad_entity_not_applied",
                    "invisible source entity was kept in the CAD readback",
                    Some(&handle),
                );
                continue;
            }
            let layer_name = if entity.layer == "0" {
                parent_layer.unwrap_or("0")
            } else {
                &entity.layer
            };
            if !valid_name(layer_name) {
                self.skip(
                    "invalid_cad_layer",
                    "source layer name is missing or invalid",
                    Some(&handle),
                );
                continue;
            }
            if in_dimension_picture && dimension_picture_non_geometry(&entity.kind, &entity.layer) {
                continue;
            }
            if entity.kind == "INSERT" {
                self.walk_insert(entity, transform, &handle, layer_name, active_blocks, in_dimension_picture);
                continue;
            }
            if entity.kind == "DIMENSION" {
                self.walk_dimension(entity, transform, &handle, layer_name, active_blocks);
                continue;
            }
            if entity.kind == "SOLID" && self.model_region.is_some() {
                match entity.geometry.as_ref().and_then(solid_polygon) {
                    Some(polygon) => self.push_fill(polygon, transform, handle, layer_name),
                    None => self.skip("dwg_solid_unsupported", "SOLID corners, plane or thickness were unsupported.", Some(&handle)),
                }
                continue;
            }
            if leader_kind(&entity.kind) {
                self.project_leader(entity, transform, &handle, layer_name);
                continue;
            }
            if matches!(entity.kind.as_str(), "ACAD_TABLE" | "TABLE") {
                let Some(value) = &entity.geometry else {
                    self.skip(crate::acadsharp_table::UNSUPPORTED_TABLE_CONTENT, "The worker did not supply table cell geometry.", Some(&handle));
                    continue;
                };
                match crate::acadsharp_table::table_segments(value) {
                    Ok(segments) => {
                        if self.model_region.is_none_or(|region| segments.iter().flatten().any(|point| {
                            let point = transform.point(*point);
                            (0..2).all(|axis| region.min[axis] <= point[axis] && point[axis] <= region.max[axis])
                        })) {
                            let bytes = serde_json::to_vec(value).map_or(usize::MAX, |bytes| bytes.len());
                            if self.tables.len() < 16 && self.table_bytes.saturating_add(bytes) <= 384 * 1024 {
                                self.table_bytes += bytes;
                                self.tables.push(json!({"source_path":handle,"source_handle":entity.handle,"geometry":value}));
                            } else {
                                self.skip(crate::acadsharp_table::UNSUPPORTED_TABLE_CONTENT, "Table metadata exceeds the bounded Document import allowance.", Some(&handle));
                            }
                        }
                        if value["contentComplete"].as_bool() != Some(true) {
                            self.skip(crate::acadsharp_table::UNSUPPORTED_TABLE_CONTENT, "The table includes cell data or presentation outside the supported subset.", Some(&handle));
                        }
                        for (index, segment) in segments.into_iter().enumerate() {
                            let [a, b] = segment.map(|point| transform.point(point));
                            if [a[2], b[2]].iter().any(|z| (z * self.scale_to_m).abs() > PLANE_TOLERANCE_M) {
                                continue;
                            }
                            let start = Point2::new(a[0] * self.scale_to_m, a[1] * self.scale_to_m);
                            let end = Point2::new(b[0] * self.scale_to_m, b[1] * self.scale_to_m);
                            let line = EntityGeometry::Line { start, end };
                            self.push_projected(entity, line, format!("{handle}/T{index:X}"), layer_name);
                            if self.capped { break }
                        }
                    }
                    Err(code) => self.skip(code, "Table grid cannot be reconstructed from this worker payload.", Some(&handle)),
                }
                continue;
            }
            let geometry = match analytic_geometry(entity, transform, self.scale_to_m) {
                Ok(geometry) => geometry,
                Err(message) => {
                    self.skip(
                        "cad_entity_not_applied",
                        &format!("{}: {message}", entity.kind),
                        Some(&handle),
                    );
                    continue;
                }
            };
            self.push_projected(entity, geometry, handle, layer_name);
        }
    }

    fn push_projected(&mut self, entity: &CadEntity, geometry: EntityGeometry, handle: String, layer_name: &str) {
            if let Err(error) = geometry.validate(GeometryLimits::default()) {
                self.skip(
                    "invalid_projected_geometry",
                    &error.to_string(),
                    Some(&handle),
                );
                return;
            }
            if self.model_region.is_some_and(|region| !region.intersects(&geometry, self.scale_to_m)) {
                return;
            }
            let vertices = match &geometry {
                EntityGeometry::Polyline { vertices, .. } => vertices.len(),
                _ => 0,
            };
            if vertices > 0 && entity.geometry.as_ref().is_some_and(has_polyline_width) {
                push_loss(
                    &mut self.report,
                    "polyline_width_not_applied",
                    "source polyline width is retained in readback; Drafting applies its centerline",
                    Some(&handle),
                    true,
                );
            }
            if self.entities.len() >= MAX_DOCUMENT_ENTITIES
                || self.vertices + vertices > MAX_PROJECTED_VERTICES
            {
                self.limit("selected CAD space exceeded the Drafting geometry budget");
                return;
            }
            if !self.handles.insert(handle.clone()) {
                self.skip(
                    "duplicate_projected_handle",
                    "duplicate source entity or INSERT path",
                    Some(&handle),
                );
                return;
            }
            let source_layer = self
                .source_layers
                .get(&layer_name.to_ascii_uppercase())
                .copied();
            let layer = drafting_layer(source_layer, layer_name);
            if self.layers.len() >= MAX_LAYERS && !self.layers.contains_key(&layer.name) {
                self.limit("selected CAD space exceeded the Drafting layer budget");
                return;
            }
            let mut style = layer.style.clone();
            if let Some(color) = entity.metadata.get("color").and_then(drafting_color) {
                style.color = color;
            }
            self.entities.push(ImportEntity {
                geometry,
                layer_name: layer.name.clone(),
                style,
                source_handle: Some(handle),
            });
            self.layers.entry(layer.name.clone()).or_insert(layer);
            self.vertices += vertices;
    }

    fn walk_insert(
        &mut self,
        entity: &CadEntity,
        transform: Transform,
        handle: &str,
        layer: &str,
        active_blocks: &mut Vec<&'a str>,
        in_dimension_picture: bool,
    ) {
        let definition = entity.geometry.as_ref().and_then(|geometry| {
            let target = geometry["blockHandle"].as_str()?.to_ascii_uppercase();
            self.blocks.get(&target).map(|block| (geometry, *block))
        });
        let Some((geometry, block)) = definition else {
            self.skip(
                "unresolved_insert",
                "INSERT has no local block definition",
                Some(handle),
            );
            return;
        };
        if is_external(block) {
            self.skip(
                "xref_not_followed",
                "external block reference was retained as metadata",
                Some(handle),
            );
            return;
        }
        if active_blocks.len() >= MAX_INSERT_DEPTH || active_blocks.contains(&block.handle.as_str())
        {
            self.skip(
                "insert_cycle_or_depth_limit",
                "cyclic or deeply nested INSERT was not projected",
                Some(handle),
            );
            return;
        }
        if self
            .source_layers
            .get(&layer.to_ascii_uppercase())
            .is_some_and(|layer| !layer_is_visible(layer))
        {
            self.skip(
                "hidden_insert_not_applied",
                "INSERT on a hidden layer was kept in source readback",
                Some(handle),
            );
            return;
        }
        let Some(placement) = Transform::insert(geometry, block.base_point) else {
            self.skip("unsupported_insert_transform", "INSERT needs a planar orientation, valid base point and finite scales; rectangular arrays are not projected", Some(handle));
            return;
        };
        if in_dimension_picture && (geometry["hasSpatialFilter"].as_bool() == Some(true)
            || block.metadata.get("dynamic").and_then(Value::as_bool) == Some(true))
        {
            self.skip("dwg_dimension_picture_insert_unsupported", "A clipped or dynamic dimension picture insert could not be projected.", Some(handle));
            return;
        }
        push_loss(
            &mut self.report,
            "insert_definition_flattened",
            "INSERT geometry is flattened into the Drafting layer; definition, attributes and dynamic behavior stay in source readback",
            Some(handle),
            true,
        );
        active_blocks.push(&block.handle);
        self.walk(
            block,
            transform.compose(placement),
            handle,
            Some(layer),
            active_blocks,
            in_dimension_picture,
        );
        active_blocks.pop();
    }

    fn walk_dimension(
        &mut self,
        entity: &CadEntity,
        transform: Transform,
        handle: &str,
        layer: &str,
        active_blocks: &mut Vec<&'a str>,
    ) {
        if self.source_layers.get(&layer.to_ascii_uppercase()).is_some_and(|layer| !layer_is_visible(layer)) {
            return;
        }
        let Some(block) = entity.geometry.as_ref().and_then(|geometry| dimension_picture(&self.blocks, geometry))
            .filter(|block| active_blocks.len() < MAX_INSERT_DEPTH && !active_blocks.contains(&block.handle.as_str()))
        else {
            self.skip("dwg_dimension_picture_unsupported", "The dimension has no supported, resolved local picture block.", Some(handle));
            return;
        };
        active_blocks.push(&block.handle);
        self.walk(block, transform, handle, Some(layer), active_blocks, true);
        active_blocks.pop();
    }

    fn push_fill(&mut self, polygon: Vec<[f64; 3]>, transform: Transform, handle: String, layer_name: &str) {
        let Some(region) = self.model_region else { return };
        let layer = self.source_layers.get(&layer_name.to_ascii_uppercase()).copied();
        if layer.is_some_and(|layer| !layer_is_visible(layer)) {
            return;
        }
        let points: Vec<_> = polygon.into_iter().map(|point| transform.point(point)).collect();
        if points.iter().flatten().any(|coord| !coord.is_finite() || coord.abs() > 1e12)
            || points.iter().any(|point| (point[2] * self.scale_to_m).abs() > PLANE_TOLERANCE_M)
        {
            self.skip("dwg_fill_plane_unsupported", "Filled source geometry is outside the bounded drawing XY plane.", Some(&handle));
            return;
        }
        if (0..2).any(|axis| points.iter().all(|p| p[axis] < region.min[axis]) || points.iter().all(|p| p[axis] > region.max[axis])) {
            return;
        }
        let layer = drafting_layer(layer, layer_name);
        if self.layers.len() >= MAX_LAYERS && !self.layers.contains_key(&layer.name) {
            self.limit("selected CAD space exceeded the Drafting layer budget");
            return;
        }
        let fill = ImportedFill {
            points_m: points.iter().map(|point| Point2::new(point[0] * self.scale_to_m, point[1] * self.scale_to_m)).collect(),
            layer_name: layer.name.clone(),
            source_path: handle,
        };
        let bytes = serde_json::to_vec(&fill).map_or(MAX_IMPORTED_FILL_BYTES, |bytes| bytes.len() + 1);
        if self.fill_bytes.saturating_add(bytes) > MAX_IMPORTED_FILL_BYTES {
            self.skip("dwg_fill_budget", "Filled source geometry exceeded the bounded Document import allowance.", Some(&fill.source_path));
            return;
        }
        if !self.handles.insert(fill.source_path.clone()) {
            self.skip("duplicate_projected_handle", "duplicate filled source entity or INSERT path", Some(&fill.source_path));
            return;
        }
        self.fill_bytes += bytes;
        self.layers.entry(layer.name.clone()).or_insert(layer);
        self.fills.push(fill);
    }

    fn project_leader(&mut self, entity: &CadEntity, transform: Transform, handle: &str, layer: &str) {
        let geometry = entity.geometry.as_ref().unwrap_or(&Value::Null);
        if leader_content_unsupported(&entity.kind, geometry) {
            self.skip(UNSUPPORTED_LEADER_CONTENT, "Some leader content could not be applied from source data.", Some(handle));
        }
        match leader_segments(&entity.kind, geometry) {
            Ok(segments) => {
                if leader_geometry_partial(&entity.kind, geometry) {
                    self.skip(UNSUPPORTED_LEADER_GEOMETRY, "Some leader branches could not be applied from source data.", Some(handle));
                }
                for (index, segment) in segments.into_iter().enumerate() {
                    let [a, b] = segment.map(|point| transform.point(point));
                    if [a[2], b[2]].iter().any(|z| !z.is_finite() || (z * self.scale_to_m).abs() > PLANE_TOLERANCE_M) {
                        self.skip(UNSUPPORTED_LEADER_GEOMETRY, "A leader segment was outside the drafting XY plane.", Some(handle));
                        continue;
                    }
                    let start = Point2::new(a[0] * self.scale_to_m, a[1] * self.scale_to_m);
                    let end = Point2::new(b[0] * self.scale_to_m, b[1] * self.scale_to_m);
                    self.push_projected(entity, EntityGeometry::Line { start, end }, format!("{handle}/L{index:X}"), layer);
                    if self.capped {
                        return;
                    }
                }
            }
            Err(code) => self.skip(code, "The source leader path has no supported planar geometry.", Some(handle)),
        }
        if self.model_region.is_some() {
            match leader_arrow_polygons(&entity.kind, geometry) {
                Ok(polygons) => for (index, polygon) in polygons.into_iter().enumerate() {
                    self.push_fill(polygon, transform, format!("{handle}/A{index:X}"), layer);
                    if self.capped {
                        break;
                    }
                },
                Err(code) => self.skip(code, "Some leader arrowheads could not be applied from source data.", Some(handle)),
            }
        }
    }

    fn skip(&mut self, code: &str, message: &str, handle: Option<&str>) {
        self.report.unsupported_count += 1;
        push_loss(&mut self.report, code, message, handle, true);
    }

    fn limit(&mut self, message: &str) {
        self.capped = true;
        if self.report.items.len() >= MAX_LOSSES {
            // Keep the terminal cause visible when earlier loss samples have
            // already filled the diagnostic budget.
            if let Some(last) = self.report.items.pop() {
                self.report.omitted_items += 1;
                if last.severity == LossSeverity::Critical {
                    self.report.omitted_critical_items += 1;
                    if let Some(index) = self.report.critical_losses.iter().rposition(|item| item.code == last.code && item.entity_handle == last.entity_handle) {
                        self.report.critical_losses.remove(index);
                    }
                } else if let Some(index) = self.report.warnings.iter().rposition(|item| item.code == last.code && item.entity_handle == last.entity_handle) {
                    self.report.warnings.remove(index);
                }
            }
        }
        push_loss(
            &mut self.report,
            "projection_budget_exceeded",
            message,
            None,
            true,
        );
    }
}

fn entity_source_bounds(entity: &CadEntity, transform: Transform) -> Option<[[f64; 2]; 2]> {
    let geometry = entity.geometry.as_ref()?;
    let bounds = match entity.kind.as_str() {
        "LINE" => {
            let a = transform.point(array3(&geometry["start"])?);
            let b = transform.point(array3(&geometry["end"])?);
            [[a[0].min(b[0]), a[1].min(b[1])], [a[0].max(b[0]), a[1].max(b[1])]]
        }
        "ARC" | "CIRCLE" => {
            let center = transform.point(array3(&geometry["center"])?);
            let r = finite(&geometry["radius"])? * transform.xy_scale_bound();
            [[center[0] - r, center[1] - r], [center[0] + r, center[1] + r]]
        }
        _ => return None,
    };
    bounds.iter().flatten().all(|v| v.is_finite()).then_some(bounds)
}

fn valid_name(name: &str) -> bool {
    !name.trim().is_empty() && name.len() <= 512 && !name.contains('\0')
}

fn projected_handle(prefix: &str, handle: &str) -> Option<String> {
    if handle.is_empty()
        || handle.len() > 16
        || !handle.bytes().all(|value| value.is_ascii_hexdigit())
    {
        return None;
    }
    let path = if prefix.is_empty() {
        handle.to_ascii_uppercase()
    } else {
        format!("{prefix}/{}", handle.to_ascii_uppercase())
    };
    (path.len() <= 64).then_some(path)
}

pub(super) fn is_external(space: &CadSpace) -> bool {
    space
        .metadata
        .get("externalReference")
        .and_then(Value::as_bool)
        .unwrap_or(false)
        || space
            .metadata
            .get("flags")
            .and_then(Value::as_u64)
            .is_some_and(|flags| flags & (4 | 8 | 16) != 0)
}

fn resolve_units(
    drawing: &CadDrawing,
    space: &CadSpace,
    unit_override: Option<&str>,
) -> Result<Option<UnitResolution>, String> {
    let (code, source) = match space.kind {
        CadSpaceKind::Model => (Some(u64::from(drawing.units)), "cad_header_insunits"),
        CadSpaceKind::Block => (
            space.metadata.get("blockUnits").and_then(Value::as_u64),
            "cad_block_record_units",
        ),
        CadSpaceKind::Layout => (
            space
                .metadata
                .get("plot")
                .and_then(|plot| plot["paperUnits"].as_u64())
                .and_then(|unit| match unit {
                    0 => Some(1),
                    1 => Some(4),
                    _ => None,
                }),
            "cad_plot_paper_units",
        ),
    };
    let declared = code.and_then(|code| match code {
        1 => Some(DxfUnitChoice::Inch),
        2 => Some(DxfUnitChoice::Foot),
        4 => Some(DxfUnitChoice::Millimeter),
        5 => Some(DxfUnitChoice::Centimeter),
        6 => Some(DxfUnitChoice::Meter),
        _ => None,
    });
    let explicit = unit_override.map(DxfUnitChoice::parse_name).transpose()?;
    Ok(explicit.or(declared).map(|unit| UnitResolution {
        declared_unit: declared
            .map(|unit| unit.name().into())
            .or_else(|| code.map(|code| code.to_string())),
        resolved_unit: unit.name().into(),
        scale_to_m: unit.meters_per_unit(),
        decision_source: if explicit.is_some() {
            "explicit_override"
        } else {
            source
        }
        .into(),
    }))
}

fn push_loss(
    report: &mut LossReport,
    code: &str,
    message: &str,
    handle: Option<&str>,
    critical: bool,
) {
    if report.items.len() >= MAX_LOSSES {
        report.omitted_items += 1;
        report.omitted_critical_items += usize::from(critical);
        return;
    }
    let item = LossItem {
        code: code.chars().take(96).collect(),
        severity: if critical {
            LossSeverity::Critical
        } else {
            LossSeverity::Warning
        },
        message: message.chars().take(256).collect(),
        entity_handle: handle.map(|value| value.chars().take(64).collect()),
        group_code: None,
    };
    if critical {
        report.critical_losses.push(item.clone());
    } else {
        report.warnings.push(item.clone());
    }
    report.items.push(item);
}

fn append_reader_losses(report: &mut LossReport, drawing: &CadDrawing) {
    for loss in &drawing.losses {
        push_loss(
            report,
            &loss.code,
            &loss.message,
            loss.handle.as_deref(),
            true,
        );
    }
    let unrecorded = drawing.loss_count.saturating_sub(drawing.losses.len());
    report.omitted_items += unrecorded;
    report.omitted_critical_items += unrecorded;
}

fn layer_is_visible(layer: &CadLayer) -> bool {
    layer
        .metadata
        .get("isOn")
        .and_then(Value::as_bool)
        .unwrap_or(true)
        && layer
            .metadata
            .get("flags")
            .and_then(Value::as_u64)
            .is_none_or(|flags| flags & 1 == 0)
}

fn drafting_layer(source: Option<&CadLayer>, fallback_name: &str) -> ImportLayer {
    let mut style = DraftStyle::default();
    if let Some(color) = source
        .and_then(|layer| layer.metadata.get("color"))
        .and_then(drafting_color)
    {
        style.color = color;
    }
    ImportLayer {
        name: source.map_or(fallback_name, |layer| &layer.name).to_owned(),
        visible: source.is_none_or(layer_is_visible),
        locked: source
            .and_then(|layer| layer.metadata.get("flags"))
            .and_then(Value::as_u64)
            .is_some_and(|flags| flags & 4 != 0),
        style,
    }
}

fn drafting_color(color: &Value) -> Option<[f32; 4]> {
    if let Some([red, green, blue]) =
        array3(&color["trueColor"]).filter(|rgb| rgb.iter().all(|v| (0.0..=255.0).contains(v)))
    {
        return Some([
            red as f32 / 255.0,
            green as f32 / 255.0,
            blue as f32 / 255.0,
            1.0,
        ]);
    }
    match color["index"].as_u64()? {
        1 => Some([1.0, 0.0, 0.0, 1.0]),
        2 => Some([1.0, 1.0, 0.0, 1.0]),
        3 => Some([0.0, 1.0, 0.0, 1.0]),
        4 => Some([0.0, 1.0, 1.0, 1.0]),
        5 => Some([0.0, 0.0, 1.0, 1.0]),
        6 => Some([1.0, 0.0, 1.0, 1.0]),
        7 => Some([1.0, 1.0, 1.0, 1.0]),
        _ => None,
    }
}

fn has_polyline_width(geometry: &Value) -> bool {
    finite(&geometry["constantWidth"]).is_some_and(|value| value != 0.0)
        || ["startWidths", "endWidths"].iter().any(|key| {
            geometry[*key]
                .as_array()
                .is_some_and(|widths| widths.iter().filter_map(finite).any(|value| value != 0.0))
        })
}

#[derive(Clone, Copy)]
pub(super) struct Transform {
    x: [f64; 2],
    y: [f64; 2],
    origin: [f64; 3],
    z_scale: f64,
}

impl Transform {
    pub(super) const IDENTITY: Self = Self {
        x: [1.0, 0.0],
        y: [0.0, 1.0],
        origin: [0.0; 3],
        z_scale: 1.0,
    };

    pub(super) fn vector(self, x: f64, y: f64) -> [f64; 2] {
        [self.x[0] * x + self.y[0] * y, self.x[1] * x + self.y[1] * y]
    }

    pub(super) fn point(self, [x, y, z]: [f64; 3]) -> [f64; 3] {
        let [x, y] = self.vector(x, y);
        [
            x + self.origin[0],
            y + self.origin[1],
            z * self.z_scale + self.origin[2],
        ]
    }

    /// Upper bound on XY distance expansion, including shear from nesting.
    pub(super) fn xy_scale_bound(self) -> f64 {
        let x = self.x[0].hypot(self.x[1]);
        let y = self.y[0].hypot(self.y[1]);
        let dot = (self.x[0] * self.y[0] + self.x[1] * self.y[1]).abs();
        (x.max(y).powi(2) + dot).sqrt()
    }

    pub(super) fn compose(self, child: Self) -> Self {
        Self {
            x: self.vector(child.x[0], child.x[1]),
            y: self.vector(child.y[0], child.y[1]),
            origin: self.point(child.origin),
            z_scale: self.z_scale * child.z_scale,
        }
    }

    pub(super) fn insert(geometry: &Value, base_point: Option<[f64; 3]>) -> Option<Self> {
        if !default_normal(geometry)
            || geometry["rows"].as_u64()? != 1
            || geometry["columns"].as_u64()? != 1
        {
            return None;
        }
        let position = array3(&geometry["position"])?;
        let [sx, sy, sz] = array3(&geometry["scales"])?;
        if [sx, sy, sz].contains(&0.0) {
            return None;
        }
        let (sin, cos) = finite(&geometry["rotation"])?.sin_cos();
        let [bx, by, bz] = base_point?;
        let mut out = Self {
            x: [sx * cos, sx * sin],
            y: [-sy * sin, sy * cos],
            origin: position,
            z_scale: sz,
        };
        let [dx, dy] = out.vector(bx, by);
        out.origin = [position[0] - dx, position[1] - dy, position[2] - sz * bz];
        out.origin.iter().all(|n| n.is_finite()).then_some(out)
    }

    // Uniform XY scale plus rotation/reflection. Circular geometry cannot be
    // projected exactly through a transform that would make it elliptical.
    fn similarity(self) -> Option<(f64, f64)> {
        let x_length = self.x[0].hypot(self.x[1]);
        let y_length = self.y[0].hypot(self.y[1]);
        if !x_length.is_finite() || !y_length.is_finite() || x_length <= 0.0 || y_length <= 0.0 {
            return None;
        }
        let x = [self.x[0] / x_length, self.x[1] / x_length];
        let y = [self.y[0] / y_length, self.y[1] / y_length];
        if (x_length - y_length).abs() > NORMAL_TOLERANCE * x_length.max(y_length)
            || (x[0] * y[0] + x[1] * y[1]).abs() > NORMAL_TOLERANCE
        {
            return None;
        }
        Some((x_length, (x[0] * y[1] - x[1] * y[0]).signum()))
    }
}

fn array3(value: &Value) -> Option<[f64; 3]> {
    let array = value.as_array()?;
    if let [x, y, z] = array.as_slice() {
        return Some([finite(x)?, finite(y)?, finite(z)?]);
    }
    None
}

pub(super) fn polyline_vertex_count(geometry: &Value, vertices: &[Value], bulges: &[Value], closed: bool) -> usize {
    let count = vertices.len();
    if !closed || count < 4 || bulges.last().and_then(finite) != Some(0.0)
        || ["startWidths", "endWidths"].iter().any(|key| geometry[*key].as_array()
            .is_some_and(|widths| widths.get(count - 1).and_then(finite) != Some(0.0)))
    {
        return count;
    }
    let [Some(first), Some(second), Some(previous), Some(last)] =
        [0, 1, count - 2, count - 1].map(|index| array3(&vertices[index]))
    else { return count };
    let distance = |a: [f64; 3], b: [f64; 3]| (a[0] - b[0]).hypot(a[1] - b[1]).hypot(a[2] - b[2]);
    // CAD coordinates can acquire rounding noise during repeated block edits. Treat
    // only an almost-identical terminal corner as explicit closure and preserve
    // the previous vertex's bulge, which still owns the genuine closing edge.
    let scale = first.into_iter().chain(last).map(f64::abs).fold(1.0, f64::max);
    let tolerance = (512.0 * f64::EPSILON * scale).min(1e-9);
    if distance(first, last) <= tolerance
        && distance(first, second).min(distance(previous, last)) > tolerance * 1024.0
    {
        count - 1
    } else {
        count
    }
}

fn finite(value: &Value) -> Option<f64> {
    value.as_f64().filter(|v| v.is_finite())
}

fn default_normal(geometry: &Value) -> bool {
    array3(&geometry["normal"]).is_some_and(|[x, y, z]| {
        x.abs() <= NORMAL_TOLERANCE
            && y.abs() <= NORMAL_TOLERANCE
            && (z - 1.0).abs() <= NORMAL_TOLERANCE
    })
}

fn analytic_geometry(
    entity: &CadEntity,
    transform: Transform,
    scale_to_m: f64,
) -> Result<EntityGeometry, &'static str> {
    let geometry = entity
        .geometry
        .as_ref()
        .ok_or("worker did not project this entity")?;
    let point = |raw: &Value| -> Result<Point2, &'static str> {
        let [x, y, z] = transform.point(array3(raw).ok_or("missing or invalid coordinates")?);
        if !z.is_finite() || (z * scale_to_m).abs() > PLANE_TOLERANCE_M {
            return Err("coordinates are outside the drafting XY plane");
        }
        Ok(Point2::new(x * scale_to_m, y * scale_to_m))
    };
    let require_flat = || -> Result<(), &'static str> {
        if finite(&geometry["thickness"]) != Some(0.0) {
            return Err("a zero source thickness is required");
        }
        Ok(())
    };
    let require_normal = || -> Result<(), &'static str> {
        if !default_normal(geometry) {
            return Err("source extrusion is not the default +Z plane");
        }
        Ok(())
    };
    match entity.kind.as_str() {
        "LINE" => {
            require_flat()?;
            Ok(EntityGeometry::Line {
                start: point(&geometry["start"])?,
                end: point(&geometry["end"])?,
            })
        }
        "ARC" | "CIRCLE" => {
            require_flat()?;
            require_normal()?;
            let (scale, sign) = transform
                .similarity()
                .ok_or("transformed circle would be elliptical")?;
            let center = point(&geometry["center"])?;
            let radius = finite(&geometry["radius"]).ok_or("missing radius")? * scale * scale_to_m;
            if entity.kind == "CIRCLE" {
                return Ok(EntityGeometry::Circle { center, radius });
            }
            let start = finite(&geometry["startAngle"]).ok_or("missing start angle")?;
            let end = finite(&geometry["endAngle"]).ok_or("missing end angle")?;
            let sweep_angle = (end - start).rem_euclid(TAU) * sign;
            let (sin, cos) = start.sin_cos();
            let [x, y] = transform.vector(cos, sin);
            Ok(EntityGeometry::Arc {
                center,
                radius,
                start_angle: y.atan2(x),
                sweep_angle,
            })
        }
        "LWPOLYLINE" | "POLYLINE" => {
            require_flat()?;
            require_normal()?;
            if geometry["is3d"].as_bool() == Some(true) {
                return Err("3D polyline is retained only in source readback");
            }
            if entity.kind == "POLYLINE"
                && geometry["flags"]
                    .as_u64()
                    .is_some_and(|flags| flags & (2 | 4 | 16 | 64) != 0)
            {
                return Err("fitted, spline or mesh polyline is retained only in source readback");
            }
            let points = geometry["vertices"]
                .as_array()
                .ok_or("missing polyline vertices")?;
            let bulges = geometry["bulges"]
                .as_array()
                .filter(|bulges| bulges.len() == points.len())
                .ok_or("missing polyline bulges")?;
            let closed = geometry["closed"]
                .as_bool()
                .ok_or("missing polyline closure flag")?;
            let vertex_count = polyline_vertex_count(geometry, points, bulges, closed);
            if vertex_count > GeometryLimits::default().max_vertices {
                return Err("polyline exceeds the vertex budget");
            }
            let similarity = transform.similarity();
            let vertices = points
                .iter()
                .zip(bulges)
                .take(vertex_count)
                .map(|(raw, bulge)| {
                    let bulge = finite(bulge).ok_or("invalid polyline bulge")?;
                    let oriented_bulge = if bulge == 0.0 {
                        0.0
                    } else {
                        bulge
                            * similarity
                                .ok_or("transformed polyline bulge would be elliptical")?
                                .1
                    };
                    Ok(PolylineVertex::new(point(raw)?, oriented_bulge))
                })
                .collect::<Result<Vec<_>, _>>()?;
            Ok(EntityGeometry::Polyline { vertices, closed })
        }
        _ => Err(
            "entity metadata is available in source readback; this geometry has no Drafting projection",
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::FRAC_PI_2;

    fn fixture(spaces: Vec<Value>, model_units: u16) -> CadDrawing {
        serde_json::from_value(json!({
            "protocol": 1,
            "backend": "acadsharp",
            "backendVersion": "3.8.35",
            "sourceSha256": "a".repeat(64),
            "sourceBytes": 1,
            "format": "dwg",
            "version": "AC1032",
            "units": model_units,
            "layers": [{"name":"Supports","handle":"F","isOn":true,"flags":0,"color":{"index":2}}],
            "spaces": spaces,
            "losses": [],
            "lossCount": 0,
        }))
        .unwrap()
    }

    fn near(actual: f64, expected: f64) {
        assert!(
            (actual - expected).abs() < 1e-12,
            "{actual} differs from {expected}"
        );
    }

    #[test]
    fn closed_polyline_normalizes_only_a_redundant_terminal_corner() {
        let mut geometry = json!({"vertices":[[-190,5,0],[-190,60,0],[-5,60,0],[-5,5,0],
            [-190.0000000000145,5.000000000007276,0]],"bulges":[0,0,0,0,0],
            "startWidths":[0,0,0,0,0],"endWidths":[0,0,0,0,0],"closed":true,
            "normal":[0,0,1],"thickness":0});
        let count = |g: &Value, closed| polyline_vertex_count(g, g["vertices"].as_array().unwrap(), g["bulges"].as_array().unwrap(), closed);
        assert_eq!(count(&geometry, true), 4);
        assert_eq!(count(&geometry, false), 5);
        geometry["bulges"][3] = json!(0.25);
        let entity: CadEntity = serde_json::from_value(json!({"handle":"1C3C2A","layer":"Supports","kind":"LWPOLYLINE","geometry":geometry})).unwrap();
        let EntityGeometry::Polyline { vertices, closed } = analytic_geometry(&entity, Transform::IDENTITY, 0.001).unwrap() else { panic!("expected polyline") };
        assert!(closed);
        assert_eq!(vertices.len(), 4);
        assert_eq!(vertices[3].bulge, 0.25);
        geometry["bulges"][4] = json!(0.25);
        assert_eq!(count(&geometry, true), 5);
        geometry["bulges"][4] = json!(0);
        geometry["vertices"][4][1] = json!(5.0000001);
        assert_eq!(count(&geometry, true), 5);
    }

    #[test]
    fn dimension_picture_keeps_override_lines_nested_ticks_and_filled_arrows() {
        let drawing = fixture(vec![
            json!({"handle":"70","kind":"model","name":"Model","entities":[
                {"handle":"F1752","kind":"DIMENSION","layer":"Supports","geometry":{
                    "blockHandle":"D4","text":"1400","measurement":1407.9871196246131,
                    "measurementKind":"drawing_units","normal":[0,0,1],
                    "points":{"textMiddlePoint":[10,25,0]}}}
            ]}),
            json!({"handle":"D4","kind":"block","name":"*D40","basePoint":[0,0,0],"entities":[
                {"handle":"D41","kind":"LINE","layer":"0","geometry":{"start":[-5,5,0],"end":[20,5,0],"thickness":0}},
                {"handle":"D42","kind":"INSERT","layer":"0","geometry":{
                    "blockHandle":"A1","position":[10,15,0],"scales":[2,2,2],"rotation":0,
                    "normal":[0,0,1],"rows":1,"columns":1}},
                {"handle":"D43","kind":"SOLID","layer":"0","geometry":{
                    "vertices":[[-3,7,0],[3,7,0],[3,12,0],[3,12,0]],"normal":[0,0,1],"thickness":0}},
                {"handle":"D44","kind":"MTEXT","layer":"0","geometry":{
                    "position":[10,25,0],"normal":[0,0,1],"height":2,"rotation":0,
                    "attachmentPoint":5,"text":"1400"}},
                {"handle":"D45","kind":"POINT","layer":"Defpoints","geometry":{"position":[0,0,0]}}
            ]}),
            json!({"handle":"A1","kind":"block","name":"Tick","basePoint":[0,0,0],"entities":[
                {"handle":"A11","kind":"LINE","layer":"0","geometry":{"start":[-1,-1,0],"end":[1,1,0],"thickness":0}}
            ]}),
        ], 4);
        let region = DwgModelRegion { min: [0.0, 0.0], max: [30.0, 30.0] };
        let projection = project_space_region(&drawing, "70", "fixture.dwg", None, Some(region)).unwrap();
        assert!(projection.can_apply);
        let paths: Vec<_> = projection.entities.iter().map(|e| e.source_handle.as_deref().unwrap()).collect();
        assert_eq!(paths, ["F1752/D41", "F1752/D42/A11"]);
        let report = projection.source.unwrap().report;
        let label = &report["model_region_labels_v1"][0];
        assert_eq!(label["text"], "1400");
        assert_eq!(label["display_text_source_handle"], "D44");
        assert_eq!(report["model_region_labels_v1"].as_array().unwrap().len(), 1);
        let dimension = &report["dimension_annotations_v1"][0];
        assert_eq!(dimension["source_path"], "F1752");
        assert_eq!(dimension["picture_handle"], "D4");
        assert_eq!(dimension["raw_override"], "1400");
        assert_eq!(dimension["measurement"]["value"], 1407.9871196246131);
        assert_eq!(dimension["measurement"]["modelInsunits"], 4);
        let fill = &report["model_region_fills_v1"][0];
        assert_eq!(fill["source_path"], "F1752/D43");
        assert_eq!(fill["layer_name"], "Supports");
        assert_eq!(fill["points_m"].as_array().unwrap().len(), 3);

        let preview = crate::acadsharp_viewport::compose_model_region_preview(&drawing, region).unwrap();
        assert_eq!(preview.paper_segments.len(), 2);
        near(preview.paper_segments[0].start[0], 0.0);
        near(preview.paper_segments[0].start[1], 5.0);
        assert_eq!(preview.paper_segments[1].start, [8.0, 13.0]);
        assert_eq!(preview.annotations.len(), 1);
        assert_eq!(preview.fills.len(), 1);
        assert_eq!(preview.fills[0].source_path, "F1752/D43");
        assert!(preview.fills[0].paper_points.iter().all(|point| point[0] >= 0.0));
        assert!(preview.fills[0].paper_points.len() >= 3);
    }

    #[test]
    fn model_region_excludes_far_geometry_and_preserves_source_units() {
        let drawing = fixture(vec![json!({
            "handle": "70", "name": "Model", "kind": "model", "entities": [
                {"handle":"A1","kind":"LINE","layer":"0","geometry":{"start":[-5,0,0],"end":[15,0,0],"thickness":0}},
                {"handle":"A2","kind":"LINE","layer":"0","geometry":{"start":[100,0,0],"end":[120,0,0],"thickness":0}}
            ]
        })], 4);
        let projection = project_space_region(
            &drawing, "70", "fixture.dwg", None,
            Some(DwgModelRegion { min: [0.0, -10.0], max: [10.0, 10.0] }),
        ).unwrap();
        assert!(projection.can_apply);
        assert_eq!(projection.entities.len(), 1);
        assert_eq!(projection.entities[0].source_handle.as_deref(), Some("A1"));
        let EntityGeometry::Line { start, end } = &projection.entities[0].geometry else {
            panic!("expected unclipped source geometry");
        };
        near(start.x, -0.005);
        near(end.x, 0.015);
        assert_eq!(projection.source.unwrap().report["model_region"]["max"][0], 10.0);
    }

    #[test]
    fn reflects_block_with_base_point_and_retains_instance_provenance() {
        let drawing = fixture(
            vec![
                json!({"handle":"A","name":"Model","kind":"model","entities":[
                    {"handle":"10","kind":"INSERT","layer":"Supports","geometry":{
                        "position":[10,20,0],"blockHandle":"B","normal":[0,0,1],
                        "scales":[-2,2,1],"rotation":FRAC_PI_2,"rows":1,"columns":1
                    }}
                ]}),
                json!({"handle":"B","name":"Clip","kind":"block","basePoint":[1,1,0],"entities":[
                    {"handle":"21","kind":"LINE","layer":"0","geometry":{"start":[1,1,0],"end":[3,1,0],"thickness":0}},
                    {"handle":"22","kind":"ARC","layer":"0","geometry":{"center":[1,1,0],"radius":2,
                        "startAngle":0,"endAngle":FRAC_PI_2,"normal":[0,0,1],"thickness":0}},
                    {"handle":"23","kind":"LWPOLYLINE","layer":"0","geometry":{
                        "vertices":[[1,1,0],[3,1,0]],"bulges":[0.5,0],"closed":false,"normal":[0,0,1],"thickness":0}}
                ]}),
            ],
            4,
        );
        let output = project_space(&drawing, "A", "clip.dwg", None).unwrap();
        assert!(output.to_batch(DrawingId::new(1), false).is_err());
        let batch = output.to_batch(DrawingId::new(1), true).unwrap();
        assert_eq!(batch.entities.len(), 3);
        assert_eq!(batch.entities[0].source_handle.as_deref(), Some("10/21"));
        assert_eq!(batch.entities[0].layer_name, "Supports");
        let EntityGeometry::Line { start, end } = batch.entities[0].geometry else {
            panic!("expected line")
        };
        near(start.x, 0.010);
        near(start.y, 0.020);
        near(end.x, 0.010);
        near(end.y, 0.016);
        let EntityGeometry::Arc {
            radius,
            start_angle,
            sweep_angle,
            ..
        } = batch.entities[1].geometry
        else {
            panic!("expected arc")
        };
        near(radius, 0.004);
        near(start_angle, -FRAC_PI_2);
        near(sweep_angle, -FRAC_PI_2);
        let EntityGeometry::Polyline { vertices, .. } = &batch.entities[2].geometry else {
            panic!("expected polyline")
        };
        near(vertices[0].bulge, -0.5);
    }

    #[test]
    fn uses_layout_paper_units_and_preserves_raw_dimension_metadata() {
        let drawing = fixture(
            vec![
                json!({"handle":"A","name":"Sheet","kind":"layout","layoutHandle":"AA",
                "plot":{"paperUnits":1},"entities":[
                    {"handle":"31","kind":"LINE","layer":"0","geometry":{"start":[0,0,0],"end":[25.4,0,0],"thickness":0}},
                    {"handle":"32","kind":"DIMENSION","layer":"0","geometry":{"measurement":25.4,"measurementKind":"drawing_units","text":"<>"}}
                ]}),
            ],
            1,
        );
        let projected = project_space(&drawing, "A", "layout.dwg", None).unwrap();
        let EntityGeometry::Line { end, .. } = projected.entities[0].geometry else {
            panic!("expected line")
        };
        near(end.x, 0.0254);
        assert_eq!(projected.report.unsupported_count, 1);
        assert!(
            projected
                .report
                .critical_losses
                .iter()
                .any(|loss| loss.entity_handle.as_deref() == Some("32"))
        );
        let detail = extract_detail(&drawing, "A", Some("32")).unwrap();
        assert_eq!(detail.model_insunits, 1);
        assert_eq!(detail.layout_handle, Some("AA"));
        assert_eq!(
            detail.entities[0].geometry.as_ref().unwrap()["measurement"],
            25.4
        );
    }

    #[test]
    fn returns_raw_local_detail_closure_and_reports_external_blocks() {
        let drawing = fixture(
            vec![
                json!({"handle":"A","name":"Model","kind":"model","entities":[
                    {"handle":"51","kind":"INSERT","layer":"0","geometry":{"blockHandle":"B"}}
                ]}),
                json!({"handle":"B","name":"Part","kind":"block","entities":[
                    {"handle":"61","kind":"DIMENSION","layer":"0","geometry":{"blockHandle":"C","measurement":100}},
                    {"handle":"62","kind":"INSERT","layer":"0","geometry":{"blockHandle":"D"}}
                ]}),
                json!({"handle":"C","name":"*D1","kind":"block","entities":[
                    {"handle":"71","kind":"INSERT","layer":"0","geometry":{"blockHandle":"B"}}
                ]}),
                json!({"handle":"D","name":"external","kind":"block","externalReference":true,"entities":[]}),
            ],
            4,
        );
        let detail = extract_detail(&drawing, "A", Some("51")).unwrap();
        assert_eq!(detail.selected_entity_handle, Some("51"));
        assert_eq!(
            detail
                .block_definitions
                .iter()
                .map(|s| s.handle.as_str())
                .collect::<Vec<_>>(),
            vec!["B", "C"]
        );
        assert_eq!(detail.reference_warning_count, 1);
        assert_eq!(detail.reference_warnings[0].block_handle, Some("D"));
        assert!(extract_detail(&drawing, "A", Some("62")).is_err());
    }
}
