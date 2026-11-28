//! Deterministic, read-only compilation from Core snapshots into paper space.
//!
//! Compiled primitives are an ephemeral print-preview display list. They never
//! become a second document or a durable geometry cache.

use crate::*;
use crate::font::FontCatalog;
use drafting_core::{
    bulge_arc, DraftSnapshot, EntityGeometry, GeometryLimits, Point2, MAX_DOCUMENT_VERTICES,
    MAX_LAYERS,
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Write};

const MAX_SHEET_SET_JSON_BYTES: usize = MAX_PDF_BYTES;
const MAX_LOSSES: usize = MAX_PRIMITIVES;
const MAX_LOSS_CODE_BYTES: usize = 128;
const MAX_LOSS_ORIGINAL_BYTES: usize = 3500;
const MAX_COMPILED_STRING_BYTES: usize = MAX_PDF_BYTES;
const MAX_TRANSFORMED_RADIUS_MM: f64 = 1.0e12;
const MAX_SOURCE_ENTITY_VISITS: usize = MAX_PRIMITIVES * MAX_VIEWPORTS_PER_SHEET;
pub(crate) const MAX_PROJECTION_PROVENANCE_BYTES: usize = 16 * 1024 * 1024;
const MAX_PROJECTION_SOURCES: usize = MAX_SOURCE_ENTITIES;
const TEXT_OMITTED: &str = "[TEXT OMITTED]";
const SOURCE_MISSING: &str = "[SOURCE MISSING]";

enum CachedSource {
    Resolved(ResolvedSheetViewWithProvenance),
    Missing,
}

#[derive(Default)]
struct OutputBudget {
    string_bytes: usize,
}

impl OutputBudget {
    fn add_strings(&mut self, bytes: usize, label: &str) -> SheetsResult<()> {
        self.string_bytes = add_bounded(
            self.string_bytes,
            bytes,
            MAX_COMPILED_STRING_BYTES,
            label,
        )?;
        Ok(())
    }
}

/// Validate persistent state first, then resolve each exact source reference
/// at most once and compile pages in BTreeMap order.
pub fn compile_sheets<S: SheetSourceResolver + ?Sized>(
    set: &SheetSet,
    source: &S,
) -> SheetsResult<CompiledSheetSet> {
    compile_sheets_internal(set, source, None, false).map(|compiled| compiled.compiled)
}

pub fn compile_sheets_with_fonts<S: SheetSourceResolver + ?Sized>(
    set: &SheetSet,
    source: &S,
    fonts: &FontSet,
) -> SheetsResult<CompiledSheetSetWithMetadata> {
    let catalog = FontCatalog::new(fonts)?;
    catalog.layout(TEXT_OMITTED).map_err(|_| SheetsError::InvalidInput {
        path: "fonts".to_owned(),
        message: "font set must cover the ASCII text omission marker".to_owned(),
    })?;
    let mut compiled = compile_sheets_internal(set, source, Some(&catalog), true)?;
    compiled.font_set_fingerprint = Some(fonts.fingerprint().to_owned());
    compiled.font_manifest = fonts.manifest().to_vec();
    Ok(compiled)
}

fn compile_sheets_internal<S: SheetSourceResolver + ?Sized>(
    set: &SheetSet,
    source: &S,
    font_catalog: Option<&FontCatalog<'_>>,
    include_provenance: bool,
) -> SheetsResult<CompiledSheetSetWithMetadata> {
    set.validate()?;
    let sheet_set_fingerprint = fingerprint_sheet_set(set)?;

    let mut pages = Vec::new();
    pages
        .try_reserve(set.sheets.len())
        .map_err(|_| resource_limit("could not reserve the bounded page list"))?;
    let mut source_bindings = Vec::new();
    let mut losses = Vec::new();
    let mut output_budget = OutputBudget::default();
    let mut total_primitives = 0usize;
    let mut total_source_entity_visits = 0usize;
    let mut cache: BTreeMap<ViewSourceRef, CachedSource> = BTreeMap::new();
    let mut document_identity: Option<(String, u64)> = None;
    let mut source_cache_budget = SourceCacheBudget::default();
    let mut provenance_bytes = 0usize;
    let mut resolved_snapshot_content_bytes = 0usize;
    let mut resolved_snapshot_bindings = BTreeMap::<ViewSourceRef, ResolvedSnapshotContentBinding>::new();
    let mut projection_sources = BTreeMap::<ViewSourceRef, ProjectionSourceMapEntry>::new();
    let mut projection_bindings = Vec::<ViewportProjectionBinding>::new();
    let mut scene_fingerprint: Option<String> = None;

    for sheet in set.sheets.values() {
        let [paper_width_mm, paper_height_mm] = sheet.paper.dimensions_mm();
        let mut page = CompiledSheet {
            sheet_id: sheet.id,
            paper_width_mm,
            paper_height_mm,
            primitives: Vec::new(),
        };

        let template = sheet
            .template_id
            .and_then(|id| set.templates.get(&id));
        for viewport in &sheet.viewports {
            let saved_view = set
                .saved_views
                .get(&viewport.saved_view_id)
                .ok_or_else(|| SheetsError::MissingReference {
                    entity: "saved_view".to_owned(),
                    id: viewport.saved_view_id.to_string(),
                })?;
            let source_ref = &saved_view.source;

            if !cache.contains_key(source_ref) {
                let resolved = match if include_provenance {
                    source.resolve_with_provenance(source_ref)
                } else {
                    source.resolve(source_ref).map(|view| ResolvedSheetViewWithProvenance { view, provenance: None })
                } {
                    Ok(resolved) => {
                        let stats = validate_resolved_view(source_ref, &resolved.view)?;
                        source_cache_budget.include(stats)?;
                        let content_fingerprint = if include_provenance {
                            let (content_bytes, fingerprint) = snapshot_binding_fingerprint_with_size(&resolved.view.snapshot)?;
                            resolved_snapshot_content_bytes = add_bounded(
                                resolved_snapshot_content_bytes,
                                content_bytes,
                                MAX_PDF_BYTES,
                                "resolved per-view snapshot content bindings",
                            )?;
                            resolved_snapshot_bindings.insert(source_ref.clone(), ResolvedSnapshotContentBinding {
                                source: source_ref.clone(),
                                snapshot_content_fingerprint: fingerprint.clone(),
                            });
                            Some(fingerprint)
                        } else {
                            None
                        };
                        if let Some(provenance) = &resolved.provenance {
                            require_one_scene_fingerprint(&mut scene_fingerprint, &provenance.scene_fingerprint)?;
                            let content_fingerprint = content_fingerprint.as_deref().ok_or_else(|| SheetsError::SourceMismatch {
                                message: "projection provenance arrived without a resolved snapshot content binding".to_owned(),
                            })?;
                            let (size, provenance_fingerprint) = validate_projection_provenance(
                                source_ref,
                                &resolved.view,
                                provenance,
                                content_fingerprint,
                            )?;
                            provenance_bytes = provenance_bytes.checked_add(size)
                                .ok_or_else(|| resource_limit("projection provenance size overflow"))?;
                            if provenance_bytes > MAX_PROJECTION_PROVENANCE_BYTES {
                                return Err(resource_limit("projection provenance exceeds 16 MiB"));
                            }
                            projection_sources.insert(source_ref.clone(), ProjectionSourceMapEntry {
                                source: source_ref.clone(),
                                output_snapshot_content_fingerprint: provenance.output_snapshot_content_fingerprint.clone(),
                                provenance: provenance.clone(),
                                provenance_fingerprint,
                            });
                        }
                        let snapshot = &resolved.view.snapshot;
                        if let Some((document_id, document_revision)) = &document_identity {
                            if document_id != &snapshot.document_id
                                || *document_revision != snapshot.document_revision
                            {
                                return Err(SheetsError::SourceMismatch {
                                    message: "resolved sheet sources do not share one immutable document identity and revision".to_owned(),
                                });
                            }
                        } else {
                            document_identity = Some((
                                snapshot.document_id.clone(),
                                snapshot.document_revision,
                            ));
                        }
                        CachedSource::Resolved(resolved)
                    }
                    Err(SheetsError::MissingReference { .. }) => CachedSource::Missing,
                    Err(error) => return Err(error),
                };
                cache.insert(source_ref.clone(), resolved);
            }

            match cache
                .get(source_ref)
                .expect("inserted or previously cached source")
            {
                CachedSource::Missing => {
                    push_loss(
                        &mut losses,
                        &mut output_budget,
                        SheetLoss {
                            code: "missing_source".to_owned(),
                            message: format!(
                                "Could not resolve {}; viewport geometry was omitted.",
                                source_description(source_ref)
                            ),
                            sheet_id: Some(sheet.id),
                            viewport_id: Some(viewport.id),
                        },
                    )?;
                    let placeholder_height =
                        4.0_f64.min(viewport.rect_mm.height_mm / 1.3);
                    let placeholder_width =
                        1.2 * SOURCE_MISSING.chars().count() as f64 * placeholder_height
                            + 0.2 * placeholder_height;
                    append_text(
                        &mut page,
                        &mut total_primitives,
                        &mut losses,
                        &mut output_budget,
                        sheet.id,
                        Some(viewport.id),
                        SOURCE_MISSING,
                        Point2::new(
                            viewport.rect_mm.x_mm
                                + ((viewport.rect_mm.width_mm - placeholder_width).max(0.0) * 0.5)
                                + 0.2 * placeholder_height,
                            viewport.rect_mm.y_mm
                                + ((viewport.rect_mm.height_mm - 1.3 * placeholder_height)
                                    .max(0.0)
                                    * 0.5)
                                + 0.3 * placeholder_height,
                        ),
                        placeholder_height,
                        0.0,
                        viewport.print_style,
                        Some(viewport.rect_mm),
                        font_catalog,
                    )?;
                }
                CachedSource::Resolved(resolved) => {
                    let view = &resolved.view;
                    append_resolved_losses(
                        &view.losses,
                        sheet.id,
                        viewport.id,
                        &mut losses,
                        &mut output_budget,
                    )?;
                    let snapshot = &view.snapshot;
                    append_binding(
                        &mut source_bindings,
                        sheet.id,
                        viewport.id,
                        source_ref,
                        snapshot,
                        &mut output_budget,
                    )?;
                    if let Some(provenance) = &resolved.provenance {
                        if projection_bindings.len() >= MAX_SHEETS * MAX_VIEWPORTS_PER_SHEET {
                            return Err(resource_limit("projection viewport binding count exceeds the limit"));
                        }
                        projection_bindings.try_reserve(1).map_err(|_| resource_limit("could not reserve projection viewport bindings"))?;
                        let binding = source_bindings.last().cloned().ok_or_else(|| SheetsError::SourceMismatch {
                            message: "projection provenance has no source binding".to_owned(),
                        })?;
                        let provenance_fingerprint = projection_sources.get(source_ref)
                            .map(|entry| entry.provenance_fingerprint.clone())
                            .ok_or_else(|| SheetsError::SourceMismatch { message: "projection source map entry is absent".to_owned() })?;
                        projection_bindings.push(ViewportProjectionBinding {
                            binding,
                            provenance_fingerprint,
                            quality: provenance.quality.clone(),
                        });
                    }
                    compile_viewport_geometry(
                        snapshot,
                        viewport,
                        &mut page,
                        &mut total_primitives,
                        &mut total_source_entity_visits,
                        &mut losses,
                        &mut output_budget,
                    )?;
                    compile_imported_model_fills(snapshot, viewport, &mut page, &mut total_primitives)?;
                    if let Some(catalog) = font_catalog {
                        compile_imported_model_text(snapshot, viewport, &mut page, &mut total_primitives,
                            &mut losses, &mut output_budget, catalog)?;
                    } else if snapshot.import_sources.values().any(|asset| {
                        asset.source.report["model_region_labels_v1"].as_array().is_some_and(|labels| !labels.is_empty())
                    }) {
                        push_loss(&mut losses, &mut output_budget, SheetLoss {
                            code: "imported_model_text_requires_fonts".into(),
                            message: "Model Space labels require the font-aware paper compiler.".into(),
                            sheet_id: Some(sheet.id),
                            viewport_id: Some(viewport.id),
                        })?;
                    }
                }
            }

            if sheet.decoration == SheetDecoration::GenerateAiRevitFrame {
                compile_viewport_caption(
                    viewport,
                    sheet.id,
                    &mut page,
                    &mut total_primitives,
                    &mut losses,
                    &mut output_budget,
                    font_catalog,
                )?;
                compile_viewport_border(
                    viewport.rect_mm,
                    viewport.print_style,
                    &mut page,
                    &mut total_primitives,
                )?;
            }
        }

        if sheet.decoration == SheetDecoration::GenerateAiRevitFrame {
            compile_template_and_title_block(
                sheet,
                template,
                &mut page,
                &mut total_primitives,
                &mut losses,
                &mut output_budget,
                font_catalog,
            )?;
        }

        for annotation in &sheet.annotations {
            compile_annotation(
                annotation,
                sheet.id,
                &mut page,
                &mut total_primitives,
                &mut losses,
                &mut output_budget,
                font_catalog,
            )?;
        }

        pages.push(page);
    }

    let compiled = CompiledSheetSet {
        pages,
        source_bindings,
        losses,
        sheet_set_fingerprint,
    };
    let resolved_snapshot_bindings = resolved_snapshot_bindings.into_values().collect::<Vec<_>>();
    let projection_sources = projection_sources.into_values().collect::<Vec<_>>();
    let (compiled_fingerprint, source_map_fingerprint) = if include_provenance {
        let compiled_fingerprint = fingerprint_serialized(&compiled, MAX_PDF_BYTES)?.1;
        let source_map_fingerprint = fingerprint_serialized(
            &(&resolved_snapshot_bindings, &projection_sources, &projection_bindings),
            MAX_PROJECTION_PROVENANCE_BYTES,
        )?.1;
        (compiled_fingerprint, source_map_fingerprint)
    } else {
        // Preserve legacy compile_sheets acceptance and work: metadata hashing
        // is additive and only runs on the new font/provenance API.
        (String::new(), String::new())
    };
    Ok(CompiledSheetSetWithMetadata {
        compiled,
        resolved_snapshot_bindings,
        projection_sources,
        projection_bindings,
        source_map_fingerprint,
        compiled_fingerprint,
        font_set_fingerprint: font_catalog.map(|catalog| catalog.fingerprint().to_owned()),
        font_manifest: font_catalog.map_or_else(Vec::new, |catalog| catalog.manifest().to_vec()),
    })
}

fn resource_limit(message: impl Into<String>) -> SheetsError {
    SheetsError::ResourceLimit {
        message: message.into(),
    }
}

fn bounded_string(value: &str, limit: usize) -> bool {
    value.len() <= limit && !value.contains('\0')
}

fn source_invalid(path: impl Into<String>, message: impl Into<String>) -> SheetsError {
    SheetsError::InvalidInput {
        path: path.into(),
        message: message.into(),
    }
}

fn validate_resolved_view(
    requested: &ViewSourceRef,
    resolved: &ResolvedSheetView,
) -> SheetsResult<SourceCacheStats> {
    if &resolved.source != requested || resolved.snapshot.drawing_id != requested.drawing_id() {
        return Err(SheetsError::SourceMismatch {
            message: format!(
                "resolver returned a different source or drawing for {}",
                source_description(requested)
            ),
        });
    }

    let snapshot = &resolved.snapshot;
    if snapshot.drawing_id.get() == 0 {
        return Err(source_invalid(
            "source.snapshot.drawing_id",
            "source drawing identifier must be positive",
        ));
    }
    if !bounded_string(&snapshot.document_id, MAX_TEXT_BYTES)
        || snapshot.document_id.trim().is_empty()
    {
        return Err(source_invalid(
            "source.snapshot.document_id",
            "document identifier must be nonempty, NUL-free, and bounded",
        ));
    }
    if !valid_source_fingerprint(&snapshot.source_fingerprint) {
        return Err(source_invalid(
            "source.snapshot.source_fingerprint",
            "source fingerprint must be a bounded 64-digit SHA-256 value, optionally prefixed by sha256:",
        ));
    }
    if !bounded_string(&snapshot.name, 512) || snapshot.name.trim().is_empty() {
        return Err(source_invalid(
            "source.snapshot.name",
            "drawing name must be nonempty, NUL-free, and at most 512 bytes",
        ));
    }
    snapshot.plane.validate().map_err(|error| {
        source_invalid(
            "source.snapshot.plane",
            format!("invalid source drawing plane: {}", bounded_error(&error.message)),
        )
    })?;

    if snapshot.entities.len() > MAX_SOURCE_ENTITIES {
        return Err(resource_limit(format!(
            "source snapshot has {} entities; limit is {MAX_SOURCE_ENTITIES}",
            snapshot.entities.len()
        )));
    }
    if snapshot.layers.is_empty() {
        return Err(source_invalid(
            "source.snapshot.layers",
            "source snapshot must contain at least one drawing layer",
        ));
    }
    if snapshot.layers.len() > MAX_LAYERS {
        return Err(resource_limit(format!(
            "source snapshot has {} layers; limit is {MAX_LAYERS}",
            snapshot.layers.len()
        )));
    }

    if snapshot.import_sources.len() > MAX_PRIMITIVES {
        return Err(resource_limit(format!(
            "source snapshot has {} import sources; limit is {MAX_PRIMITIVES}",
            snapshot.import_sources.len()
        )));
    }
    if snapshot.revision > snapshot.document_revision {
        return Err(source_invalid(
            "source.snapshot.revision",
            "drawing revision cannot exceed its containing document revision",
        ));
    }

    let mut stats = SourceCacheStats {
        entities: snapshot.entities.len(),
        layers: snapshot.layers.len(),
        import_assets: snapshot.import_sources.len(),
        string_bytes: snapshot
            .document_id
            .len()
            .checked_add(snapshot.name.len())
            .and_then(|value| value.checked_add(snapshot.source_fingerprint.len()))
            .ok_or_else(|| resource_limit("source metadata string count overflow"))?,
        ..SourceCacheStats::default()
    };

    for (key, layer) in &snapshot.layers {
        if key.get() == 0 || *key != layer.id {
            return Err(source_invalid(
                "source.snapshot.layers",
                "layer map key must match a positive layer identifier",
            ));
        }
        if !bounded_string(&layer.name, 512) || layer.name.trim().is_empty() {
            return Err(source_invalid(
                "source.snapshot.layers.name",
                "layer name must be nonempty, NUL-free, and at most 512 bytes",
            ));
        }
        stats.string_bytes = add_bounded(
            stats.string_bytes,
            layer.name.len(),
            MAX_PDF_BYTES,
            "source metadata strings",
        )?;
        layer.style.validate().map_err(|error| {
            source_invalid(
                "source.snapshot.layers.style",
                format!("invalid source layer style: {}", bounded_error(&error.message)),
            )
        })?;
    }

    for (key, asset) in &snapshot.import_sources {
        if key.get() == 0 || *key != asset.id {
            return Err(source_invalid(
                "source.snapshot.import_sources",
                "import source map key must match a positive asset identifier",
            ));
        }
        asset.source.validate().map_err(|error| {
            source_invalid(
                "source.snapshot.import_sources.source",
                format!("invalid import metadata: {}", bounded_error(&error.message)),
            )
        })?;
        let report_bytes = serialized_json_size(&asset.source.report, MAX_PDF_BYTES)?;
        stats.import_report_bytes = add_bounded(
            stats.import_report_bytes,
            report_bytes,
            MAX_PDF_BYTES,
            "source import metadata JSON",
        )?;
        let unit_bytes = asset
            .source
            .unit_resolution
            .declared_unit
            .as_ref()
            .map_or(0, String::len);
        for length in [
            asset.source.name.len(),
            asset.source.sha256.len(),
            unit_bytes,
            asset.source.unit_resolution.resolved_unit.len(),
            asset.source.unit_resolution.decision_source.len(),
        ] {
            stats.string_bytes = add_bounded(
                stats.string_bytes,
                length,
                MAX_PDF_BYTES,
                "source metadata strings",
            )?;
        }
    }

    let mut total_vertices = 0usize;
    for (key, entity) in &snapshot.entities {
        if key.get() == 0 || *key != entity.id {
            return Err(source_invalid(
                "source.snapshot.entities",
                "entity map key must match a positive entity identifier",
            ));
        }
        if entity.revision > snapshot.revision {
            return Err(source_invalid(
                format!("source.snapshot.entities[{key}].revision"),
                "entity revision cannot exceed the source drawing revision",
            ));
        }
        if !snapshot.layers.contains_key(&entity.layer_id) {
            return Err(source_invalid(
                format!("source.snapshot.entities[{key}].layer_id"),
                "entity refers to a layer absent from the source snapshot",
            ));
        }
        if let Some(provenance) = &entity.source {
            if !snapshot.import_sources.contains_key(&provenance.import_asset_id) {
                return Err(source_invalid(
                    format!("source.snapshot.entities[{key}].source"),
                    "entity provenance refers to an absent import source",
                ));
            }
            if let Some(handle) = &provenance.source_handle {
                if handle.is_empty() || handle.len() > 64 || handle.contains('\0') {
                    return Err(source_invalid(
                        format!("source.snapshot.entities[{key}].source.source_handle"),
                        "source handle must be nonempty, NUL-free, and at most 64 bytes",
                    ));
                }
                stats.string_bytes = add_bounded(
                    stats.string_bytes,
                    handle.len(),
                    MAX_PDF_BYTES,
                    "source metadata strings",
                )?;
            }
        }
        entity.style.validate().map_err(|error| {
            source_invalid(
                format!("source.snapshot.entities[{key}].style"),
                format!("invalid source entity style: {}", bounded_error(&error.message)),
            )
        })?;
        if let EntityGeometry::Polyline { vertices, .. } = &entity.geometry {
            total_vertices = total_vertices.checked_add(vertices.len()).ok_or_else(|| {
                resource_limit("source vertex count overflowed its bounded counter")
            })?;
            if total_vertices > MAX_DOCUMENT_VERTICES {
                return Err(resource_limit(format!(
                    "source snapshot has more than {MAX_DOCUMENT_VERTICES} vertices"
                )));
            }
        }
        entity
            .geometry
            .validate(GeometryLimits::default())
            .map_err(|error| {
                source_invalid(
                    format!("source.snapshot.entities[{key}].geometry"),
                    format!("invalid source geometry: {}", bounded_error(&error.message)),
                )
            })?;
    }

    if resolved.losses.len() > MAX_LOSSES {
        return Err(resource_limit(format!(
            "resolved source reports more than {MAX_LOSSES} losses"
        )));
    }
    for loss in &resolved.losses {
        if loss.code.len() > MAX_LOSS_CODE_BYTES || loss.message.len() > MAX_TEXT_BYTES {
            return Err(source_invalid(
                "source.losses",
                "resolved source loss code or message exceeds the bounded string limit",
            ));
        }
        stats.losses = add_bounded(
            stats.losses,
            1,
            MAX_LOSSES,
            "source loss count",
        )?;
        stats.string_bytes = add_bounded(
            stats.string_bytes,
            loss.code.len().saturating_add(loss.message.len()),
            MAX_PDF_BYTES,
            "source metadata strings",
        )?;
    }
    stats.vertices = total_vertices;
    Ok(stats)
}

fn validate_projection_provenance(
    requested: &ViewSourceRef,
    resolved: &ResolvedSheetView,
    provenance: &ProjectionProvenance,
    actual_content_fingerprint: &str,
) -> SheetsResult<(usize, String)> {
    let snapshot = &resolved.snapshot;
    let context = source_description(requested);
    for (field, value, limit) in [
        ("method", provenance.method.as_str(), 128),
        ("algorithm_version", provenance.algorithm_version.as_str(), 128),
        ("projection_view", provenance.projection_view.as_str(), 64),
        ("coordinate_system", provenance.coordinate_system.as_str(), 128),
        ("units", provenance.units.as_str(), 32),
        ("quality", provenance.quality.as_str(), 4096),
    ] {
        if !bounded_string(value, limit) || value.trim().is_empty() {
            return Err(source_invalid(
                format!("projection.{field}"),
                format!("projection metadata for {context} must be nonempty, NUL-free, and at most {limit} bytes"),
            ));
        }
    }
    if !is_lower_sha256(&provenance.scene_fingerprint)
        || !is_lower_sha256(&provenance.input_snapshot_fingerprint)
        || !is_lower_sha256(&provenance.output_snapshot_fingerprint)
        || !is_lower_sha256(&provenance.output_snapshot_content_fingerprint)
    {
        return Err(source_invalid(
            "projection.fingerprints",
            "scene, input snapshot, and output snapshot fingerprints must be lowercase SHA-256 values",
        ));
    }
    if provenance.output_snapshot_fingerprint != snapshot.source_fingerprint {
        return Err(SheetsError::SourceMismatch {
            message: format!("projection output fingerprint does not bind the resolved snapshot for {context}"),
        });
    }
    if provenance.output_snapshot_content_fingerprint != actual_content_fingerprint {
        return Err(SheetsError::SourceMismatch {
            message: format!("projection output content fingerprint does not match the returned snapshot for {context}"),
        });
    }
    if provenance.source_revision != snapshot.revision {
        return Err(SheetsError::SourceMismatch {
            message: format!("projection source revision differs from the resolved snapshot for {context}"),
        });
    }
    if !finite_vector(provenance.right_axis_m)
        || !finite_vector(provenance.up_axis_m)
        || !finite_vector(provenance.plane_origin_m)
        || provenance.elevation_m.is_some_and(|value| !value.is_finite())
    {
        return Err(source_invalid(
            "projection.frame",
            "projection frame coordinates and optional elevation must be finite",
        ));
    }
    let right_norm = dot3(provenance.right_axis_m, provenance.right_axis_m);
    let up_norm = dot3(provenance.up_axis_m, provenance.up_axis_m);
    let axis_dot = dot3(provenance.right_axis_m, provenance.up_axis_m);
    if (right_norm - 1.0).abs() > 1.0e-9
        || (up_norm - 1.0).abs() > 1.0e-9
        || axis_dot.abs() > 1.0e-9
    {
        return Err(source_invalid(
            "projection.frame",
            "projection right and up axes must be unit length and orthogonal",
        ));
    }
    let plane_right = [snapshot.plane.u_axis.x, snapshot.plane.u_axis.y, snapshot.plane.u_axis.z];
    let plane_up = [snapshot.plane.v_axis.x, snapshot.plane.v_axis.y, snapshot.plane.v_axis.z];
    let plane_origin = [snapshot.plane.origin.x, snapshot.plane.origin.y, snapshot.plane.origin.z];
    if !vectors_near(provenance.right_axis_m, plane_right, 1.0e-9)
        || !vectors_near(provenance.up_axis_m, plane_up, 1.0e-9)
        || !vectors_near(provenance.plane_origin_m, plane_origin, 1.0e-9)
    {
        return Err(SheetsError::SourceMismatch {
            message: format!("projection frame does not match the resolved drawing plane for {context}"),
        });
    }
    match (provenance.projection_view.as_str(), provenance.elevation_m) {
        ("plan", Some(elevation)) if (elevation - snapshot.plane.origin.z).abs() <= 1.0e-9 => {}
        ("plan", _) => return Err(source_invalid("projection.elevation_m", "plan projection elevation must equal the resolved plane origin Z")),
        (_, None) => {}
        (_, Some(_)) => return Err(source_invalid("projection.elevation_m", "elevation is only supported for plan projections")),
    }
    if provenance.sources.len() > MAX_PROJECTION_SOURCES
        || provenance.entity_sources.len() > MAX_SOURCE_ENTITIES
    {
        return Err(resource_limit("projection source or entity map exceeds the source entity limit"));
    }
    if provenance.sources.is_empty() || provenance.entity_sources.is_empty() {
        return Err(source_invalid(
            "projection.sources",
            "a claimed scene projection must contain at least one selected source and one mapped projected entity",
        ));
    }

    let mut string_bytes = 0usize;
    let mut source_ids = BTreeSet::new();
    let mut source_lookup = BTreeMap::<(&str, &str), &ProjectionSource>::new();
    let mut previous_sort_key: Option<(&str, &str)> = None;
    for (index, source) in provenance.sources.iter().enumerate() {
        let path = format!("projection.sources[{index}]");
        canonical_positive_decimal(&source.scene_object_id, &format!("{path}.scene_object_id"))?;
        if !source_ids.insert(source.scene_object_id.as_str()) {
            return Err(source_invalid(format!("{path}.scene_object_id"), "scene object IDs must be unique"));
        }
        let sort_key = (source.source_identity_json.as_str(), source.scene_object_id.as_str());
        if previous_sort_key.is_some_and(|previous| previous >= sort_key) {
            return Err(source_invalid("projection.sources", "sources must be strictly sorted by canonical identity JSON then scene object ID"));
        }
        previous_sort_key = Some(sort_key);
        validate_canonical_identity_json(&source.source_identity_json, &format!("{path}.source_identity_json"))?;
        validate_related_identity_jsons(&source.related_source_identity_jsons, &format!("{path}.related_source_identity_jsons"))?;
        if !is_lower_sha256(&source.source_fingerprint) || !is_lower_sha256(&source.mesh_fingerprint) {
            return Err(source_invalid(format!("{path}.fingerprints"), "source and mesh fingerprints must be lowercase SHA-256 values"));
        }
        if source.document_revision != snapshot.document_revision {
            return Err(SheetsError::SourceMismatch {
                message: format!("scene source document revision differs from resolved document for {context}"),
            });
        }
        if let Some(operation_id) = &source.source_operation_id {
            canonical_positive_decimal(operation_id, &format!("{path}.source_operation_id"))?;
        }
        if !bounded_string(&source.status, 256) || source.status.trim().is_empty() {
            return Err(source_invalid(format!("{path}.status"), "source status must be nonempty, NUL-free, and bounded"));
        }
        if source.loss_code.as_ref().is_some_and(|value| !bounded_string(value, MAX_LOSS_CODE_BYTES) || value.is_empty())
            || source.loss_message.as_ref().is_some_and(|value| !bounded_string(value, 4096))
        {
            return Err(source_invalid(format!("{path}.loss"), "source loss code or message is invalid or exceeds its limit"));
        }
        for length in [
            source.scene_object_id.len(),
            source.source_identity_json.len(),
            source.source_fingerprint.len(),
            source.mesh_fingerprint.len(),
            source.status.len(),
            source.source_operation_id.as_ref().map_or(0, String::len),
            source.loss_code.as_ref().map_or(0, String::len),
            source.loss_message.as_ref().map_or(0, String::len),
        ] {
            string_bytes = add_bounded(string_bytes, length, MAX_PROJECTION_PROVENANCE_BYTES, "projection provenance strings")?;
        }
        for related in &source.related_source_identity_jsons {
            string_bytes = add_bounded(string_bytes, related.len(), MAX_PROJECTION_PROVENANCE_BYTES, "projection related identity strings")?;
        }
        source_lookup.insert(sort_key, source);
    }

    for (entity_id, owner) in &provenance.entity_sources {
        if entity_id.get() == 0 {
            return Err(source_invalid("projection.entity_sources", "transient drawing entity IDs must be positive"));
        }
        let entity = snapshot.entities.get(entity_id).ok_or_else(|| SheetsError::SourceMismatch {
            message: format!("projection source map names absent drawing entity {entity_id}"),
        })?;
        if !matches!(&entity.geometry, EntityGeometry::Line { .. }) {
            return Err(SheetsError::SourceMismatch {
                message: format!("projection source map entity {entity_id} is not a projected line"),
            });
        }
        canonical_positive_decimal(&owner.scene_object_id, "projection.entity_sources.scene_object_id")?;
        validate_canonical_identity_json(&owner.source_identity_json, "projection.entity_sources.source_identity_json")?;
        validate_related_identity_jsons(&owner.related_source_identity_jsons, "projection.entity_sources.related_source_identity_jsons")?;
        let source = source_lookup
            .get(&(owner.source_identity_json.as_str(), owner.scene_object_id.as_str()))
            .copied()
            .ok_or_else(|| SheetsError::SourceMismatch {
                message: format!("projection entity {entity_id} has no matching scene source entry"),
            })?;
        if source.related_source_identity_jsons != owner.related_source_identity_jsons {
            return Err(SheetsError::SourceMismatch {
                message: format!("projection entity {entity_id} related source identities differ from its scene source entry"),
            });
        }
        for length in [owner.scene_object_id.len(), owner.source_identity_json.len()] {
            string_bytes = add_bounded(string_bytes, length, MAX_PROJECTION_PROVENANCE_BYTES, "projection entity map strings")?;
        }
        for related in &owner.related_source_identity_jsons {
            string_bytes = add_bounded(string_bytes, related.len(), MAX_PROJECTION_PROVENANCE_BYTES, "projection entity related identity strings")?;
        }
    }

    let (serialized_bytes, fingerprint) = fingerprint_serialized(provenance, MAX_PROJECTION_PROVENANCE_BYTES)?;
    if serialized_bytes > MAX_PROJECTION_PROVENANCE_BYTES || string_bytes > MAX_PROJECTION_PROVENANCE_BYTES {
        return Err(resource_limit("projection provenance exceeds 16 MiB"));
    }
    Ok((serialized_bytes, fingerprint))
}

fn validate_canonical_identity_json(value: &str, path: &str) -> SheetsResult<()> {
    if value.is_empty() || value.len() > 8192 || value.contains('\0') {
        return Err(source_invalid(path, "identity JSON must be nonempty, NUL-free, and at most 8192 bytes"));
    }
    let parsed: serde_json::Value = serde_json::from_str(value).map_err(|_| source_invalid(path, "identity JSON is malformed"))?;
    if !parsed.is_object() {
        return Err(source_invalid(path, "typed source identity JSON must be an object"));
    }
    let canonical = serde_json::to_string(&parsed).map_err(|error| SheetsError::Serialization {
        message: format!("canonical identity JSON serialization failed: {}", bounded_error(&error.to_string())),
    })?;
    if canonical != value {
        return Err(source_invalid(path, "identity JSON is not in canonical serde_json form"));
    }
    Ok(())
}

fn validate_related_identity_jsons(values: &[String], path: &str) -> SheetsResult<()> {
    if values.len() > MAX_PROJECTION_SOURCES {
        return Err(resource_limit("related source identity count exceeds the projection source limit"));
    }
    for value in values {
        validate_canonical_identity_json(value, path)?;
    }
    if values.windows(2).any(|pair| pair[0] >= pair[1]) {
        return Err(source_invalid(path, "related identity JSON strings must be sorted and deduplicated"));
    }
    Ok(())
}

fn canonical_positive_decimal(value: &str, path: &str) -> SheetsResult<u64> {
    let parsed = value.parse::<u64>().map_err(|_| source_invalid(path, "ID must be a positive canonical decimal string"))?;
    if parsed == 0 || parsed.to_string() != value {
        return Err(source_invalid(path, "ID must be a positive canonical decimal string"));
    }
    Ok(parsed)
}

fn is_lower_sha256(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}
fn require_one_scene_fingerprint(current: &mut Option<String>, next: &str) -> SheetsResult<()> {
    if let Some(existing) = current {
        if existing != next {
            return Err(SheetsError::SourceMismatch {
                message: "projected views do not share one immutable scene fingerprint".to_owned(),
            });
        }
    } else {
        *current = Some(next.to_owned());
    }
    Ok(())
}

fn finite_vector(value: [f64; 3]) -> bool { value.into_iter().all(f64::is_finite) }
fn dot3(left: [f64; 3], right: [f64; 3]) -> f64 {
    left[0] * right[0] + left[1] * right[1] + left[2] * right[2]
}
fn vectors_near(left: [f64; 3], right: [f64; 3], tolerance: f64) -> bool {
    (0..3).all(|index| (left[index] - right[index]).abs() <= tolerance)
}

#[derive(Clone, Copy, Debug, Default)]
struct SourceCacheStats {
    entities: usize,
    vertices: usize,
    layers: usize,
    import_assets: usize,
    import_report_bytes: usize,
    losses: usize,
    string_bytes: usize,
}

#[derive(Default)]
struct SourceCacheBudget(SourceCacheStats);

impl SourceCacheBudget {
    fn include(&mut self, stats: SourceCacheStats) -> SheetsResult<()> {
        self.0.entities = add_bounded(
            self.0.entities,
            stats.entities,
            MAX_PRIMITIVES,
            "cached source entity count",
        )?;
        self.0.vertices = add_bounded(
            self.0.vertices,
            stats.vertices,
            MAX_DOCUMENT_VERTICES,
            "cached source vertex count",
        )?;
        self.0.layers = add_bounded(
            self.0.layers,
            stats.layers,
            MAX_PRIMITIVES,
            "cached source layer count",
        )?;
        self.0.import_assets = add_bounded(
            self.0.import_assets,
            stats.import_assets,
            MAX_PRIMITIVES,
            "cached source import count",
        )?;
        self.0.import_report_bytes = add_bounded(
            self.0.import_report_bytes,
            stats.import_report_bytes,
            MAX_PDF_BYTES,
            "cached source import report bytes",
        )?;
        self.0.losses = add_bounded(
            self.0.losses,
            stats.losses,
            MAX_LOSSES,
            "cached source loss count",
        )?;
        self.0.string_bytes = add_bounded(
            self.0.string_bytes,
            stats.string_bytes,
            MAX_PDF_BYTES,
            "cached source string bytes",
        )?;
        add_bounded(
            self.0.string_bytes,
            self.0.import_report_bytes,
            MAX_PDF_BYTES,
            "cached source metadata bytes",
        )?;
        Ok(())
    }
}

fn add_bounded(current: usize, added: usize, limit: usize, label: &str) -> SheetsResult<usize> {
    let next = current
        .checked_add(added)
        .ok_or_else(|| resource_limit(format!("{label} overflowed its bounded counter")))?;
    if next > limit {
        return Err(resource_limit(format!("{label} exceeds the {limit}-unit limit")));
    }
    Ok(next)
}

struct SizeWriter {
    count: usize,
    limit: usize,
    exceeded: bool,
}

impl SizeWriter {
    fn new(limit: usize) -> Self {
        Self {
            count: 0,
            limit,
            exceeded: false,
        }
    }
}

impl Write for SizeWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let Some(next) = self.count.checked_add(bytes.len()) else {
            self.exceeded = true;
            return Err(io::Error::other("JSON byte count overflow"));
        };
        if next > self.limit {
            self.exceeded = true;
            return Err(io::Error::other("JSON byte limit exceeded"));
        }
        self.count = next;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn serialized_json_size<T: serde::Serialize>(value: &T, limit: usize) -> SheetsResult<usize> {
    let mut writer = SizeWriter::new(limit);
    let result = serde_json::to_writer(&mut writer, value);
    if writer.exceeded {
        return Err(resource_limit(format!(
            "source JSON metadata exceeds the {limit}-byte limit"
        )));
    }
    result.map_err(|error| SheetsError::Serialization {
        message: bounded_error(&error.to_string()).to_owned(),
    })?;
    Ok(writer.count)
}

fn bounded_error(message: &str) -> &str {
    let mut end = message.len().min(MAX_TEXT_BYTES);
    while !message.is_char_boundary(end) {
        end -= 1;
    }
    &message[..end]
}

fn valid_source_fingerprint(value: &str) -> bool {
    let digest = value.strip_prefix("sha256:").unwrap_or(value);
    digest.len() == 64 && digest.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn source_description(source: &ViewSourceRef) -> String {
    match source {
        ViewSourceRef::DraftDrawing { drawing_id } => format!("drawing {drawing_id}"),
        ViewSourceRef::DraftImportFrame { drawing_id, import_asset_id } => format!("drawing {drawing_id} DWG frame {import_asset_id}"),
        ViewSourceRef::DraftViewDefinition {
            drawing_id,
            view_definition_id,
        } => format!("drawing {drawing_id}, view definition {view_definition_id}"),
    }
}

fn append_resolved_losses(
    source_losses: &[SheetLoss],
    sheet_id: SheetId,
    viewport_id: SheetViewportId,
    losses: &mut Vec<SheetLoss>,
    output_budget: &mut OutputBudget,
) -> SheetsResult<()> {
    if source_losses.len() > MAX_LOSSES {
        return Err(resource_limit("resolved source loss count exceeds the limit"));
    }
    for source_loss in source_losses {
        ensure_loss_budget(losses)?;
        let string_bytes = source_loss
            .code
            .len()
            .checked_add(source_loss.message.len())
            .ok_or_else(|| resource_limit("resolved source loss string count overflow"))?;
        output_budget.add_strings(string_bytes, "compiled loss strings")?;
        reserve_loss_slot(losses)?;
        let mut loss = source_loss.clone();
        loss.sheet_id = Some(sheet_id);
        loss.viewport_id = Some(viewport_id);
        losses.push(loss);
    }
    Ok(())
}

fn push_loss(
    losses: &mut Vec<SheetLoss>,
    output_budget: &mut OutputBudget,
    loss: SheetLoss,
) -> SheetsResult<()> {
    if loss.code.len() > MAX_LOSS_CODE_BYTES || loss.message.len() > MAX_TEXT_BYTES {
        return Err(resource_limit("loss code or message exceeds the bounded string limit"));
    }
    ensure_loss_budget(losses)?;
    let string_bytes = loss
        .code
        .len()
        .checked_add(loss.message.len())
        .ok_or_else(|| resource_limit("compiled loss string count overflow"))?;
    output_budget.add_strings(string_bytes, "compiled loss strings")?;
    reserve_loss_slot(losses)?;
    losses.push(loss);
    Ok(())
}

fn reserve_loss_slot(losses: &mut Vec<SheetLoss>) -> SheetsResult<()> {
    ensure_loss_budget(losses)?;
    losses
        .try_reserve(1)
        .map_err(|_| resource_limit("could not reserve the bounded loss list"))?;
    Ok(())
}

fn ensure_loss_budget(losses: &[SheetLoss]) -> SheetsResult<()> {
    if losses.len() >= MAX_LOSSES {
        return Err(resource_limit(format!(
            "compiled loss count exceeds the {MAX_LOSSES}-loss limit"
        )));
    }
    Ok(())
}

fn append_binding(
    bindings: &mut Vec<ViewportSourceBinding>,
    sheet_id: SheetId,
    viewport_id: SheetViewportId,
    source: &ViewSourceRef,
    snapshot: &DraftSnapshot,
    output_budget: &mut OutputBudget,
) -> SheetsResult<()> {
    if bindings.len() >= MAX_SHEETS * MAX_VIEWPORTS_PER_SHEET {
        return Err(resource_limit("compiled viewport source binding count exceeds the limit"));
    }
    let string_bytes = snapshot
        .document_id
        .len()
        .checked_add(snapshot.source_fingerprint.len())
        .ok_or_else(|| resource_limit("source binding string count overflow"))?;
    output_budget.add_strings(string_bytes, "compiled binding strings")?;
    bindings
        .try_reserve(1)
        .map_err(|_| resource_limit("could not reserve the bounded source binding list"))?;
    bindings.push(ViewportSourceBinding {
        sheet_id,
        viewport_id,
        source: source.clone(),
        document_id: snapshot.document_id.clone(),
        document_revision: snapshot.document_revision,
        source_revision: snapshot.revision,
        source_fingerprint: snapshot.source_fingerprint.clone(),
    });
    Ok(())
}

fn fingerprint_sheet_set(set: &SheetSet) -> SheetsResult<String> {
    let mut writer = FingerprintWriter::new(MAX_SHEET_SET_JSON_BYTES);
    let result = serde_json::to_writer(&mut writer, set);
    if writer.exceeded {
        return Err(resource_limit(format!(
            "sheet set JSON exceeds the {MAX_SHEET_SET_JSON_BYTES}-byte fingerprint budget"
        )));
    }
    result.map_err(|error| SheetsError::Serialization {
        message: bounded_error(&error.to_string()).to_owned(),
    })?;
    let digest = writer.hasher.finalize();
    let mut hex = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as FmtWrite;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    Ok(format!("sha256:{hex}"))
}

struct FingerprintWriter {
    hasher: Sha256,
    count: usize,
    limit: usize,
    exceeded: bool,
}

impl FingerprintWriter {
    fn new(limit: usize) -> Self {
        Self {
            hasher: Sha256::new(),
            count: 0,
            limit,
            exceeded: false,
        }
    }
}

impl Write for FingerprintWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let Some(next) = self.count.checked_add(bytes.len()) else {
            self.exceeded = true;
            return Err(io::Error::other("fingerprint byte count overflow"));
        };
        if next > self.limit {
            self.exceeded = true;
            return Err(io::Error::other("fingerprint byte budget exceeded"));
        }
        self.hasher.update(bytes);
        self.count = next;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub(crate) fn fingerprint_serialized<T: Serialize>(value: &T, limit: usize) -> SheetsResult<(usize, String)> {
    let mut writer = FingerprintWriter::new(limit);
    let result = serde_json::to_writer(&mut writer, value);
    if writer.exceeded {
        return Err(resource_limit(format!("serialized fingerprint input exceeds the {limit}-byte limit")));
    }
    result.map_err(|error| SheetsError::Serialization {
        message: bounded_error(&error.to_string()).to_owned(),
    })?;
    let bytes = writer.count;
    let digest = writer.hasher.finalize();
    let mut hex = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as FmtWrite;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    Ok((bytes, hex))
}

/// Stable, bounded per-snapshot content commitment shared with transient adapters.
/// It binds this exact DraftSnapshot payload, including its declared source stamp;
/// it does not attest that separate resolver calls share one Document.
pub fn snapshot_binding_fingerprint(snapshot: &DraftSnapshot) -> SheetsResult<String> {
    snapshot_binding_fingerprint_with_size(snapshot).map(|(_, fingerprint)| fingerprint)
}

fn snapshot_binding_fingerprint_with_size(snapshot: &DraftSnapshot) -> SheetsResult<(usize, String)> {
    if snapshot.entities.len() > drafting_core::MAX_DOCUMENT_ENTITIES
        || snapshot.layers.len() > drafting_core::MAX_LAYERS
        || snapshot.import_sources.len() > drafting_core::MAX_DOCUMENT_ENTITIES
    {
        return Err(resource_limit("snapshot content binding exceeds the bounded item limits"));
    }
    fingerprint_serialized(
        &("cad-model-projection-snapshot-binding-v1", snapshot),
        drafting_core::MAX_JSON_BYTES,
    )
}

fn compile_template_and_title_block(
    sheet: &Sheet,
    template: Option<&SheetTemplate>,
    page: &mut CompiledSheet,
    total_primitives: &mut usize,
    losses: &mut Vec<SheetLoss>,
    output_budget: &mut OutputBudget,
    font_catalog: Option<&FontCatalog<'_>>,
) -> SheetsResult<()> {
    let [width_mm, height_mm] = [page.paper_width_mm, page.paper_height_mm];
    if let Some(border) = template.and_then(|template| template.border.as_ref()) {
        let inner = PaperRect {
            x_mm: border.margins.left_mm,
            y_mm: border.margins.bottom_mm,
            width_mm: width_mm - border.margins.left_mm - border.margins.right_mm,
            height_mm: height_mm - border.margins.top_mm - border.margins.bottom_mm,
        };
        append_rect_outline(page, total_primitives, inner, border.style)?;
    }

    let explicit_rect = template.and_then(|template| template.title_block_rect_mm);
    if let Some(rect) = explicit_rect {
        let style = template
            .and_then(|template| template.border.as_ref())
            .map(|border| border.style)
            .unwrap_or_default();
        append_rect_outline(page, total_primitives, rect, style)?;
        compile_title_fields(
            &sheet.title_block,
            rect,
            style,
            Some(rect),
            sheet.id,
            page,
            total_primitives,
            losses,
            output_budget,
            font_catalog,
        )?;
    } else if title_block_has_values(&sheet.title_block) {
        let style = template
            .and_then(|template| template.border.as_ref())
            .map(|border| border.style)
            .unwrap_or_default();
        let default_rect = if width_mm > 10.0 && height_mm > 10.0 {
            PaperRect {
                x_mm: 5.0,
                y_mm: 5.0,
                width_mm: width_mm - 10.0,
                height_mm: (height_mm - 10.0).min(24.0),
            }
        } else {
            PaperRect {
                x_mm: 0.0,
                y_mm: 0.0,
                width_mm,
                height_mm,
            }
        };
        compile_title_fields(
            &sheet.title_block,
            default_rect,
            style,
            Some(default_rect),
            sheet.id,
            page,
            total_primitives,
            losses,
            output_budget,
            font_catalog,
        )?;
    }
    Ok(())
}

fn title_block_has_values(fields: &TitleBlockFields) -> bool {
    [
        fields.project_name.as_str(),
        fields.sheet_number.as_str(),
        fields.sheet_title.as_str(),
        fields.date.as_str(),
        fields.revision.as_str(),
        fields.drawn_by.as_str(),
    ]
    .iter()
    .any(|value| !value.is_empty())
}

fn compile_title_fields(
    fields: &TitleBlockFields,
    rect: PaperRect,
    style: PrintStyle,
    clip: Option<PaperRect>,
    sheet_id: SheetId,
    page: &mut CompiledSheet,
    total_primitives: &mut usize,
    losses: &mut Vec<SheetLoss>,
    output_budget: &mut OutputBudget,
    font_catalog: Option<&FontCatalog<'_>>,
) -> SheetsResult<()> {
    let entries = [
        ("Project", fields.project_name.as_str()),
        ("Sheet", fields.sheet_number.as_str()),
        ("Title", fields.sheet_title.as_str()),
        ("Date", fields.date.as_str()),
        ("Revision", fields.revision.as_str()),
        ("Drawn by", fields.drawn_by.as_str()),
    ];
    let row_height = rect.height_mm / entries.len() as f64;
    let text_height = (row_height * 0.72).min(3.5);
    for (index, (label, value)) in entries.into_iter().enumerate() {
        if value.is_empty() {
            continue;
        }
        let y = rect.y_mm + rect.height_mm - (index as f64 + 1.0) * row_height
            + 0.3 * text_height;
        append_text(
            page,
            total_primitives,
            losses,
            output_budget,
            sheet_id,
            None,
            label,
            Point2::new(rect.x_mm + 2.0, y),
            text_height,
            0.0,
            style,
            clip,
            font_catalog,
        )?;
        append_text(
            page,
            total_primitives,
            losses,
            output_budget,
            sheet_id,
            None,
            value,
            Point2::new(rect.x_mm + (rect.width_mm * 0.28).max(24.0), y),
            text_height,
            0.0,
            style,
            clip,
            font_catalog,
        )?;
    }
    Ok(())
}

fn append_rect_outline(
    page: &mut CompiledSheet,
    total_primitives: &mut usize,
    rect: PaperRect,
    style: PrintStyle,
) -> SheetsResult<()> {
    let left = rect.x_mm;
    let bottom = rect.y_mm;
    let right = rect.x_mm + rect.width_mm;
    let top = rect.y_mm + rect.height_mm;
    // Each primitive has butt caps. Extending both ends by half the width
    // makes the four opaque bars cover the exact rectangular miter stroke,
    // including the otherwise missing outer corner squares.
    let half_width = style.line_width_mm * 0.5;
    for (start, end) in [
        (Point2::new(left - half_width, bottom), Point2::new(right + half_width, bottom)),
        (Point2::new(right, bottom - half_width), Point2::new(right, top + half_width)),
        (Point2::new(right + half_width, top), Point2::new(left - half_width, top)),
        (Point2::new(left, top + half_width), Point2::new(left, bottom - half_width)),
    ] {
        append_line_primitive(page, total_primitives, start, end, style, None)?;
    }
    Ok(())
}

fn compile_viewport_caption(
    viewport: &SheetViewport,
    sheet_id: SheetId,
    page: &mut CompiledSheet,
    total_primitives: &mut usize,
    losses: &mut Vec<SheetLoss>,
    output_budget: &mut OutputBudget,
    font_catalog: Option<&FontCatalog<'_>>,
) -> SheetsResult<()> {
    let rect = viewport.rect_mm;
    let text_height = 3.0_f64.min(rect.height_mm / 1.3);
    let inset_x = (rect.width_mm * 0.02).min(2.0);
    let inset_y = (rect.height_mm - text_height).max(0.0).min(2.0);
    if !viewport.caption.is_empty() {
        append_text(
            page,
            total_primitives,
            losses,
            output_budget,
            sheet_id,
            Some(viewport.id),
            &viewport.caption,
            Point2::new(rect.x_mm + inset_x, rect.y_mm + rect.height_mm - text_height),
            text_height,
            0.0,
            viewport.print_style,
            Some(rect),
            font_catalog,
        )?;
    }
    let scale_caption = crate::scale_label(viewport.scale_denominator);
    append_text(
        page,
        total_primitives,
        losses,
        output_budget,
        sheet_id,
        Some(viewport.id),
        &scale_caption,
        Point2::new(rect.x_mm + inset_x, rect.y_mm + inset_y),
        text_height,
        0.0,
        viewport.print_style,
        Some(rect),
        font_catalog,
    )
}

fn compile_viewport_border(
    rect: PaperRect,
    style: PrintStyle,
    page: &mut CompiledSheet,
    total_primitives: &mut usize,
) -> SheetsResult<()> {
    append_rect_outline(page, total_primitives, rect, style)
}

fn compile_annotation(
    annotation: &PaperAnnotation,
    sheet_id: SheetId,
    page: &mut CompiledSheet,
    total_primitives: &mut usize,
    losses: &mut Vec<SheetLoss>,
    output_budget: &mut OutputBudget,
    font_catalog: Option<&FontCatalog<'_>>,
) -> SheetsResult<()> {
    match annotation {
        PaperAnnotation::Line {
            start_mm,
            end_mm,
            style,
            ..
        } => append_line_primitive(
            page,
            total_primitives,
            *start_mm,
            *end_mm,
            *style,
            None,
        ),
        PaperAnnotation::Text {
            origin_mm,
            text,
            height_mm,
            rotation_rad,
            color_rgb,
            ..
        } => {
            let style = PrintStyle {
                color_rgb: *color_rgb,
                line_width_mm: PrintStyle::default().line_width_mm,
            };
            let clip = PaperRect {
                x_mm: 0.0,
                y_mm: 0.0,
                width_mm: page.paper_width_mm,
                height_mm: page.paper_height_mm,
            };
            let (sin, cos) = rotation_rad.sin_cos();
            for (index, line) in text.lines().enumerate() {
                // Advance in the text's local downward direction, including empty lines.
                let drop_mm = index as f64 * 1.2 * height_mm;
                let baseline = Point2::new(
                    origin_mm.x + sin * drop_mm,
                    origin_mm.y - cos * drop_mm,
                );
                append_text(
                    page,
                    total_primitives,
                    losses,
                    output_budget,
                    sheet_id,
                    None,
                    line,
                    baseline,
                    *height_mm,
                    *rotation_rad,
                    style,
                    Some(clip),
                    font_catalog,
                )?;
            }
            Ok(())
        }
        PaperAnnotation::Table {
            origin_mm,
            column_widths_mm,
            row_heights_mm,
            cells,
            text_height_mm,
            style,
            ..
        } => {
            let right = origin_mm.x + column_widths_mm.iter().sum::<f64>();
            let bottom = origin_mm.y - row_heights_mm.iter().sum::<f64>();
            let mut x = origin_mm.x;
            append_line_primitive(page, total_primitives, *origin_mm, Point2::new(x, bottom), *style, None)?;
            for width in column_widths_mm {
                x += width;
                append_line_primitive(page, total_primitives, Point2::new(x, origin_mm.y), Point2::new(x, bottom), *style, None)?;
            }
            let mut top = origin_mm.y;
            append_line_primitive(page, total_primitives, *origin_mm, Point2::new(right, top), *style, None)?;
            let padding = (*text_height_mm * 0.3).max(0.5);
            let leading = *text_height_mm * 1.25;
            for (height, row) in row_heights_mm.iter().zip(cells) {
                let row_bottom = top - height;
                append_line_primitive(page, total_primitives, Point2::new(origin_mm.x, row_bottom), Point2::new(right, row_bottom), *style, None)?;
                let mut left = origin_mm.x;
                for (width, cell) in column_widths_mm.iter().zip(row) {
                    let clip = PaperRect { x_mm: left, y_mm: row_bottom, width_mm: *width, height_mm: *height };
                    for (index, text) in cell.split('\n').enumerate() {
                        let y = top - padding - text_height_mm - index as f64 * leading;
                        let origin = Point2::new(left + padding, y);
                        append_text(page, total_primitives, losses, output_budget, sheet_id, None,
                            &text.replace('\t', " "), origin, *text_height_mm, 0.0, *style, Some(clip), font_catalog)?;
                    }
                    left += width;
                }
                top = row_bottom;
            }
            Ok(())
        }
    }
}

fn open_polyline_has_exact_straight_joins(
    vertices: &[drafting_core::PolylineVertex],
    closed: bool,
) -> bool {
    if closed || vertices.iter().any(|vertex| vertex.bulge != 0.0) {
        return false;
    }
    // Refuse uncertain arithmetic rather than treating a small turn as straight.
    // TwoDiff exposes any rounding in coordinate subtraction. A normal-sized
    // TwoProduct retains both parts of each cross product without cancellation.
    fn exact_delta(to: f64, from: f64) -> Option<f64> {
        let value = to - from;
        let from_virtual = to - value;
        let to_virtual = value + from_virtual;
        let error = (to - to_virtual) + (from_virtual - from);
        (error == 0.0).then_some(value)
    }
    fn exact_product(a: f64, b: f64) -> Option<(f64, f64)> {
        let high = a * b;
        if a == 0.0 || b == 0.0 { return Some((high, 0.0)); }
        // Keep the product's low 53 bits above the subnormal underflow boundary.
        let minimum = f64::MIN_POSITIVE * 9_007_199_254_740_992.0;
        (high.is_finite() && high.abs() >= minimum).then(|| (high, a.mul_add(b, -high)))
    }
    vertices.windows(3).all(|points| {
        let (Some(ax), Some(ay), Some(bx), Some(by)) = (
            exact_delta(points[1].point.x, points[0].point.x),
            exact_delta(points[1].point.y, points[0].point.y),
            exact_delta(points[2].point.x, points[1].point.x),
            exact_delta(points[2].point.y, points[1].point.y),
        ) else { return false; };
        let (Some(left), Some(right)) = (exact_product(ax, by), exact_product(ay, bx)) else {
            return false;
        };
        left == right && ax * bx + ay * by > 0.0
    })
}

fn compile_viewport_geometry(
    snapshot: &DraftSnapshot,
    viewport: &SheetViewport,
    page: &mut CompiledSheet,
    total_primitives: &mut usize,
    total_entity_visits: &mut usize,
    losses: &mut Vec<SheetLoss>,
    output_budget: &mut OutputBudget,
) -> SheetsResult<()> {
    *total_entity_visits = add_bounded(
        *total_entity_visits,
        snapshot.entities.len(),
        MAX_SOURCE_ENTITY_VISITS,
        "compiled source entity visits",
    )?;
    let hidden_layers: BTreeSet<_> = viewport
        .hidden_layer_ids
        .iter()
        .filter(|layer_id| snapshot.layers.contains_key(*layer_id))
        .copied()
        .collect();
    let mut source_weights = BTreeMap::new();
    for asset in snapshot.import_sources.values() {
        if let Some(weights)=asset.source.report["source_model_frame_v1"]["lineweights"].as_array() {
            for weight in weights.iter().take(256) {
                if let (Some(path),Some(width))=(weight["source_path"].as_str(),weight["width_mm"].as_f64()) {
                    if (0.01..=2.11).contains(&width) {source_weights.insert((asset.id,path),width);}
                }
            }
        }
    }
    for entity in snapshot.entities.values() {
        let layer = snapshot.layers.get(&entity.layer_id).ok_or_else(|| {
            source_invalid(
                format!("source.snapshot.entities[{}].layer_id", entity.id),
                "entity refers to a layer absent from the source snapshot",
            )
        })?;
        if !layer.visible || hidden_layers.contains(&entity.layer_id) {
            continue;
        }
        let mut style=viewport.print_style;
        if let Some(width)=entity.source.as_ref().and_then(|s|source_weights.get(&(s.import_asset_id,s.source_handle.as_deref()?))) {
            style.line_width_mm=*width;
        }

        match &entity.geometry {
            EntityGeometry::Line { start, end } => append_model_line(
                viewport,
                *start,
                *end,
                style,
                page,
                total_primitives,
            )?,
            EntityGeometry::Circle { center, radius } => {
                append_model_arc(
                    viewport,
                    *center,
                    *radius,
                    0.0,
                    std::f64::consts::TAU,
                    style,
                    page,
                    total_primitives,
                )?;
            }
            EntityGeometry::Arc {
                center,
                radius,
                start_angle,
                sweep_angle,
            } => append_model_arc(
                viewport,
                *center,
                *radius,
                *start_angle,
                *sweep_angle,
                style,
                page,
                total_primitives,
            )?,
            EntityGeometry::Polyline { vertices, closed } => {
                let segment_count = if *closed {
                    vertices.len()
                } else {
                    vertices.len().saturating_sub(1)
                };
                if segment_count > 1 && !open_polyline_has_exact_straight_joins(vertices, *closed) {
                    push_loss(
                        losses,
                        output_budget,
                        SheetLoss {
                            code: "polyline_joins_not_preserved".to_owned(),
                            message: format!(
                                "Polyline {} is rendered as independent butt-ended segments; its original joins are not preserved.",
                                entity.id
                            ),
                            sheet_id: Some(page.sheet_id),
                            viewport_id: Some(viewport.id),
                        },
                    )?;
                }
                for index in 0..segment_count {
                    let start = vertices[index];
                    let end = vertices[(index + 1) % vertices.len()];
                    match bulge_arc(start.point, end.point, start.bulge).map_err(|error| {
                        source_invalid(
                            format!("source.snapshot.entities[{}].geometry", entity.id),
                            format!("invalid polyline segment: {}", bounded_error(&error.message)),
                        )
                    })? {
                        Some(arc) => append_model_arc(
                            viewport,
                            arc.center,
                            arc.radius,
                            arc.start_angle,
                            arc.sweep_angle,
                            style,
                            page,
                            total_primitives,
                        )?,
                        None => append_model_line(
                            viewport,
                            start.point,
                            end.point,
                            style,
                            page,
                            total_primitives,
                        )?,
                    }
                }
            }
        }
    }
    Ok(())
}

fn compile_imported_model_fills(snapshot:&DraftSnapshot,viewport:&SheetViewport,page:&mut CompiledSheet,
    total:&mut usize) -> SheetsResult<()> {
    #[derive(serde::Deserialize)]
    struct Fill { points_m:Vec<Point2>, layer_name:String }
    for asset in snapshot.import_sources.values() {
        let Some(fills)=asset.source.report["model_region_fills_v1"].as_array() else {continue};
        if fills.len()>2048 {return Err(resource_limit("imported DWG fill budget exceeded"));}
        for value in fills {
            let fill:Fill=serde_json::from_value(value.clone())
                .map_err(|e|source_invalid("source.model_region_fills_v1",e.to_string()))?;
            if !(3..=4).contains(&fill.points_m.len()) {
                return Err(source_invalid("source.model_region_fills_v1", "expected three or four vertices"));
            }
            if snapshot.layers.values().find(|layer|layer.name==fill.layer_name)
                .is_some_and(|layer|!layer.visible||viewport.hidden_layer_ids.contains(&layer.id)) {continue;}
            let points_mm=fill.points_m.into_iter().map(|p|crate::transform::model_to_paper(viewport,p)).collect::<SheetsResult<Vec<_>>>()?;
            let clip=viewport.rect_mm;
            let disjoint=|f:fn(&Point2)->f64, min, max|points_mm.iter().all(|p|f(p)<min)||points_mm.iter().all(|p|f(p)>max);
            if disjoint(|p|p.x,clip.x_mm,clip.x_mm+clip.width_mm)||disjoint(|p|p.y,clip.y_mm,clip.y_mm+clip.height_mm){continue;}
            push_primitive(page,total,PaperPrimitive{geometry:PaperPrimitiveGeometry::Fill{points_mm},
                style:viewport.print_style,clip_mm:Some(clip)})?;
        }
    }
    Ok(())
}

fn compile_imported_model_text(
    snapshot: &DraftSnapshot,
    viewport: &SheetViewport,
    page: &mut CompiledSheet,
    total_primitives: &mut usize,
    losses: &mut Vec<SheetLoss>,
    output_budget: &mut OutputBudget,
    fonts: &FontCatalog<'_>,
) -> SheetsResult<()> {
    use drafting_core::{ImportedModelText, ModelTextHorizontal, ModelTextVertical};
    let sheet_id = page.sheet_id;
    let clip = viewport.rect_mm;
    for asset in snapshot.import_sources.values() {
        let Some(labels) = asset.source.report["model_region_labels_v1"].as_array() else { continue };
        if labels.len() > 512 {
            return Err(resource_limit("an imported model region has more than 512 labels"));
        }
        for raw in labels {
            let label: ImportedModelText = serde_json::from_value(raw.clone())
                .map_err(|error| source_invalid("source.imported_model_text", &error.to_string()))?;
            let layer = snapshot.layers.values().find(|layer| layer.name == label.layer_name);
            if layer.is_some_and(|layer| !layer.visible || viewport.hidden_layer_ids.contains(&layer.id)) {
                continue;
            }
            let anchor = crate::transform::model_to_paper(viewport, label.anchor_m)?;
            if anchor.x < clip.x_mm || anchor.x > clip.x_mm + clip.width_mm
                || anchor.y < clip.y_mm || anchor.y > clip.y_mm + clip.height_mm {
                continue;
            }
            let height_mm = label.height_m * (1000.0 / viewport.scale_denominator);
            let rotation_rad = label.rotation_rad + viewport.rotation_rad;
            let lines: Vec<_> = label.text.lines().collect();
            if lines.len() > 64 {
                return Err(resource_limit("an imported label has more than 64 lines"));
            }
            let (sin, cos) = rotation_rad.sin_cos();
            let leading = (lines.len().saturating_sub(1) as f64) * 1.2;
            for (line_index, line) in lines.into_iter().enumerate() {
                let mut origin = anchor;
                if let Ok(layout) = fonts.layout(line) {
                    let x = -height_mm * match label.horizontal {
                        ModelTextHorizontal::Left => 0.0,
                        ModelTextHorizontal::Center => layout.advance_em * 0.5,
                        ModelTextHorizontal::Right => layout.advance_em,
                    };
                    let first = match label.vertical {
                        ModelTextVertical::Baseline => 0.0,
                        ModelTextVertical::Bottom => layout.min_y_em - leading,
                        ModelTextVertical::Middle => (layout.min_y_em + layout.max_y_em - leading) * 0.5,
                        ModelTextVertical::Top => layout.max_y_em,
                    };
                    let y = height_mm * (-first - line_index as f64 * 1.2);
                    origin.x += cos * x - sin * y;
                    origin.y += sin * x + cos * y;
                }
                append_text(page, total_primitives, losses, output_budget, sheet_id, Some(viewport.id),
                    line, origin, height_mm, rotation_rad, viewport.print_style, Some(clip), Some(fonts))?;
            }
        }
    }
    Ok(())
}

fn append_model_line(
    viewport: &SheetViewport,
    start_model: Point2,
    end_model: Point2,
    style: PrintStyle,
    page: &mut CompiledSheet,
    total_primitives: &mut usize,
) -> SheetsResult<()> {
    let start = crate::transform::model_to_paper(viewport, start_model)?;
    let end = crate::transform::model_to_paper(viewport, end_model)?;
    let half_width = style.line_width_mm * 0.5;
    let expanded_rect = PaperRect {
        x_mm: viewport.rect_mm.x_mm - half_width,
        y_mm: viewport.rect_mm.y_mm - half_width,
        width_mm: viewport.rect_mm.width_mm + style.line_width_mm,
        height_mm: viewport.rect_mm.height_mm + style.line_width_mm,
    };
    let Some([clipped_start, clipped_end]) =
        crate::transform::clip_line_to_rect(expanded_rect, start, end)?
    else {
        return Ok(());
    };
    append_line_primitive(
        page,
        total_primitives,
        clipped_start,
        clipped_end,
        style,
        Some(viewport.rect_mm),
    )
}

fn append_model_arc(
    viewport: &SheetViewport,
    center_model: Point2,
    radius_m: f64,
    start_angle_rad: f64,
    sweep_angle_rad: f64,
    style: PrintStyle,
    page: &mut CompiledSheet,
    total_primitives: &mut usize,
) -> SheetsResult<()> {
    let center_mm = crate::transform::model_to_paper(viewport, center_model)?;
    let radius_mm = radius_m * (1000.0 / viewport.scale_denominator);
    let start_angle_rad = start_angle_rad + viewport.rotation_rad;
    if !radius_mm.is_finite()
        || radius_mm <= 0.0
        || radius_mm > MAX_TRANSFORMED_RADIUS_MM
        || center_mm.x.abs() + radius_mm > MAX_TRANSFORMED_RADIUS_MM
        || center_mm.y.abs() + radius_mm > MAX_TRANSFORMED_RADIUS_MM
        || !start_angle_rad.is_finite()
        || !sweep_angle_rad.is_finite()
    {
        return Err(source_invalid(
            "source.snapshot.geometry.arc",
            "transformed arc exceeds the finite paper-space bound",
        ));
    }
    push_primitive(
        page,
        total_primitives,
        PaperPrimitive {
            geometry: PaperPrimitiveGeometry::Arc {
                center_mm,
                radius_mm,
                start_angle_rad,
                sweep_angle_rad,
            },
            style,
            clip_mm: Some(viewport.rect_mm),
        },
    )
}

fn append_line_primitive(
    page: &mut CompiledSheet,
    total_primitives: &mut usize,
    start_mm: Point2,
    end_mm: Point2,
    style: PrintStyle,
    clip_mm: Option<PaperRect>,
) -> SheetsResult<()> {
    push_primitive(
        page,
        total_primitives,
        PaperPrimitive {
            geometry: PaperPrimitiveGeometry::Line { start_mm, end_mm },
            style,
            clip_mm,
        },
    )
}

fn append_text(
    page: &mut CompiledSheet,
    total_primitives: &mut usize,
    losses: &mut Vec<SheetLoss>,
    output_budget: &mut OutputBudget,
    sheet_id: SheetId,
    viewport_id: Option<SheetViewportId>,
    text: &str,
    origin_mm: Point2,
    height_mm: f64,
    rotation_rad: f64,
    style: PrintStyle,
    clip_mm: Option<PaperRect>,
    font_catalog: Option<&FontCatalog<'_>>,
) -> SheetsResult<()> {
    if text.len() > MAX_TEXT_BYTES {
        return Err(resource_limit(format!(
            "paper text exceeds the {MAX_TEXT_BYTES}-byte limit"
        )));
    }
    if !origin_mm.is_finite()
        || !height_mm.is_finite()
        || height_mm <= 0.0
        || !rotation_rad.is_finite()
    {
        return Err(SheetsError::InvalidInput {
            path: "compiled_text".to_owned(),
            message: "paper text position, height, and rotation must be finite and valid".to_owned(),
        });
    }
    if text.is_empty() {
        return Ok(());
    }
    ensure_primitive_budget(*total_primitives)?;

    let (rendered, font_layout) = if let Some(catalog) = font_catalog {
        match catalog.layout(text) {
            Ok(layout) => (text, Some(layout)),
            Err(error) => {
                let (code, reason) = match error {
                    FontTextError::UnsupportedShaping(character) => (
                        "unsupported_text_shaping",
                        format!("scalar U+{:04X} needs combining, bidi, or script shaping that this LTR scalar backend does not implement", character as u32),
                    ),
                    FontTextError::MissingGlyph(character) => (
                        "font_glyph_missing",
                        format!("no supplied font contains a drawable glyph for U+{:04X}", character as u32),
                    ),
                    FontTextError::TooManyGlyphs => (
                        "font_text_resource_limit",
                        "text exceeds the 65,534 glyph per-face CID limit".to_owned(),
                    ),
                };
                reserve_loss_slot(losses)?;
                let original = bounded_original(text, MAX_LOSS_ORIGINAL_BYTES);
                push_loss(
                    losses,
                    output_budget,
                    SheetLoss {
                        code: code.to_owned(),
                        message: format!("{reason}; text was replaced by the visible omission marker; bounded original: {original}"),
                        sheet_id: Some(sheet_id),
                        viewport_id,
                    },
                )?;
                let marker_layout = catalog.layout(TEXT_OMITTED).map_err(|_| SheetsError::InvalidInput {
                    path: "fonts".to_owned(),
                    message: "font set must cover the ASCII text omission marker".to_owned(),
                })?;
                (TEXT_OMITTED, Some(marker_layout))
            }
        }
    } else {
        let supported = text
            .chars()
            .all(|character| character.is_ascii() && !character.is_ascii_control());
        if supported {
            (text, None)
        } else {
            reserve_loss_slot(losses)?;
            let original = bounded_original(text, MAX_LOSS_ORIGINAL_BYTES);
            let message = format!(
                "Unsupported non-ASCII or control text was omitted; bounded original: {original}"
            );
            push_loss(
                losses,
                output_budget,
                SheetLoss {
                    code: "unicode_text_omitted".to_owned(),
                    message,
                    sheet_id: Some(sheet_id),
                    viewport_id,
                },
            )?;
            (TEXT_OMITTED, None)
        }
    };
    if let Some(clip) = clip_mm {
        let fits = if let Some(layout) = &font_layout {
            text_fits_with_font_layout(layout, origin_mm, height_mm, rotation_rad, clip)
        } else {
            text_fits_within_clip(rendered, origin_mm, height_mm, rotation_rad, clip)
        };
        if !fits {
            reserve_loss_slot(losses)?;
            let original = bounded_original(text, MAX_LOSS_ORIGINAL_BYTES);
            push_loss(
                losses,
                output_budget,
                SheetLoss {
                    code: "text_layout_overflow".to_owned(),
                    message: format!(
                        "Text does not fit its paper clip at the declared size; bounded original: {original}"
                    ),
                    sheet_id: Some(sheet_id),
                    viewport_id,
                },
            )?;
        }
    }
    output_budget.add_strings(rendered.len(), "compiled text strings")?;
    page.primitives
        .try_reserve(1)
        .map_err(|_| resource_limit("could not reserve the bounded page primitive list"))?;
    let rendered = rendered.to_owned();
    push_primitive(
        page,
        total_primitives,
        PaperPrimitive {
            geometry: PaperPrimitiveGeometry::Text {
                origin_mm,
                text: rendered,
                height_mm,
                rotation_rad,
            },
            style,
            clip_mm,
        },
    )
}

/// Bound Helvetica text conservatively, including horizontal side bearing and
/// descenders, so captions and title fields are not silently clipped.
fn text_fits_within_clip(
    text: &str,
    origin: Point2,
    height_mm: f64,
    rotation_rad: f64,
    clip: PaperRect,
) -> bool {
    let width = 1.2 * text.chars().count() as f64 * height_mm;
    let left = -0.2 * height_mm;
    let bottom = -0.3 * height_mm;
    let (sin, cos) = rotation_rad.sin_cos();
    let corners = [
        (left, bottom),
        (width, bottom),
        (width, height_mm),
        (left, height_mm),
    ];
    let corners = corners.map(|(x, y)| {
        Point2::new(
            origin.x + cos * x - sin * y,
            origin.y + sin * x + cos * y,
        )
    });
    let min_x = corners.iter().map(|point| point.x).fold(f64::INFINITY, f64::min);
    let min_y = corners.iter().map(|point| point.y).fold(f64::INFINITY, f64::min);
    let max_x = corners.iter().map(|point| point.x).fold(f64::NEG_INFINITY, f64::max);
    let max_y = corners.iter().map(|point| point.y).fold(f64::NEG_INFINITY, f64::max);
    const PAPER_FIT_TOLERANCE_MM: f64 = 1.0e-9;
    min_x >= clip.x_mm - PAPER_FIT_TOLERANCE_MM
        && min_y >= clip.y_mm - PAPER_FIT_TOLERANCE_MM
        && max_x <= clip.x_mm + clip.width_mm + PAPER_FIT_TOLERANCE_MM
        && max_y <= clip.y_mm + clip.height_mm + PAPER_FIT_TOLERANCE_MM
}

fn bounded_original(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_owned();
    }
    let mut end = max_bytes;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let mut result = text[..end].to_owned();
    result.push_str("...");
    result
}

fn ensure_primitive_budget(total: usize) -> SheetsResult<()> {
    if total >= MAX_PRIMITIVES {
        return Err(resource_limit(format!(
            "compiled primitive count exceeds the {MAX_PRIMITIVES}-primitive limit"
        )));
    }
    Ok(())
}

fn text_fits_with_font_layout(
    layout: &TextLayout,
    origin: Point2,
    height_mm: f64,
    rotation_rad: f64,
    clip: PaperRect,
) -> bool {
    let corners = [
        (layout.min_x_em * height_mm, layout.min_y_em * height_mm),
        (layout.max_x_em * height_mm, layout.min_y_em * height_mm),
        (layout.max_x_em * height_mm, layout.max_y_em * height_mm),
        (layout.min_x_em * height_mm, layout.max_y_em * height_mm),
    ];
    let (sin, cos) = rotation_rad.rem_euclid(std::f64::consts::TAU).sin_cos();
    let corners = corners.map(|(x, y)| {
        Point2::new(
            origin.x + cos * x - sin * y,
            origin.y + sin * x + cos * y,
        )
    });
    let min_x = corners.iter().map(|point| point.x).fold(f64::INFINITY, f64::min);
    let min_y = corners.iter().map(|point| point.y).fold(f64::INFINITY, f64::min);
    let max_x = corners.iter().map(|point| point.x).fold(f64::NEG_INFINITY, f64::max);
    let max_y = corners.iter().map(|point| point.y).fold(f64::NEG_INFINITY, f64::max);
    const PAPER_FIT_TOLERANCE_MM: f64 = 1.0e-9;
    min_x >= clip.x_mm - PAPER_FIT_TOLERANCE_MM
        && min_y >= clip.y_mm - PAPER_FIT_TOLERANCE_MM
        && max_x <= clip.x_mm + clip.width_mm + PAPER_FIT_TOLERANCE_MM
        && max_y <= clip.y_mm + clip.height_mm + PAPER_FIT_TOLERANCE_MM
}

fn push_primitive(
    page: &mut CompiledSheet,
    total_primitives: &mut usize,
    primitive: PaperPrimitive,
) -> SheetsResult<()> {
    ensure_primitive_budget(*total_primitives)?;
    page.primitives
        .try_reserve(1)
        .map_err(|_| resource_limit("could not reserve the bounded page primitive list"))?;
    page.primitives.push(primitive);
    *total_primitives += 1;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use drafting_core::{
        DraftEntity, DraftEntityId, DraftLayer, DraftStyle, DrawingId, DrawingPlane,
        ImportAsset, ImportAssetId, ImportSourceSpec, LayerId, PolylineVertex, UnitResolution,
    };
    use std::cell::Cell;

    const TEST_FONT_BYTES: &[u8] = include_bytes!("../../../third_party/fonts/ibm-plex-sans/IBMPlexSans-Regular.ttf");
    const TEST_FONT_SHA256: &str = "975dcda37d80f038dcd143c22e33ca2d97a0cc5a929aace1c749153b0fe1afa5";

    fn test_font_set() -> FontSet {
        FontSet::new(vec![FontFaceInput {
            id: "ibm_plex_sans_regular".to_owned(),
            bytes: TEST_FONT_BYTES.to_vec(),
            face_index: 0,
            expected_sha256: TEST_FONT_SHA256.to_owned(),
        }]).expect("Root-pinned test font")
    }

    fn line(start: Point2, end: Point2) -> EntityGeometry {
        EntityGeometry::Line { start, end }
    }

    fn source_snapshot(fingerprint: &str) -> DraftSnapshot {
        let layer_visible = LayerId::new(1);
        let layer_hidden_in_view = LayerId::new(2);
        let layer_invisible = LayerId::new(3);
        let mut layers = BTreeMap::new();
        for (id, name, visible) in [
            (layer_visible, "visible", true),
            (layer_hidden_in_view, "viewport hidden", true),
            (layer_invisible, "source invisible", false),
        ] {
            layers.insert(
                id,
                DraftLayer {
                    id,
                    name: name.to_owned(),
                    visible,
                    locked: false,
                    style: DraftStyle::default(),
                },
            );
        }

        let entities = [
            (
                1,
                layer_visible,
                line(Point2::new(-5.0, 0.0), Point2::new(0.0, 0.0)),
            ),
            (
                2,
                layer_visible,
                line(Point2::new(-20.0, 0.0), Point2::new(20.0, 0.0)),
            ),
            (
                3,
                layer_hidden_in_view,
                line(Point2::new(-3.0, 0.5), Point2::new(-2.0, 0.5)),
            ),
            (
                4,
                layer_invisible,
                line(Point2::new(-3.0, 1.0), Point2::new(-2.0, 1.0)),
            ),
            (
                5,
                layer_visible,
                EntityGeometry::Circle {
                    center: Point2::new(-4.0, 2.0),
                    radius: 1.0,
                },
            ),
            (
                6,
                layer_visible,
                EntityGeometry::Arc {
                    center: Point2::new(-4.0, 3.0),
                    radius: 2.0,
                    start_angle: 0.25,
                    sweep_angle: std::f64::consts::FRAC_PI_2,
                },
            ),
            (
                7,
                layer_visible,
                EntityGeometry::Polyline {
                    vertices: vec![
                        PolylineVertex::new(Point2::new(-4.0, 4.0), 1.0),
                        PolylineVertex::new(Point2::new(-2.0, 4.0), 0.0),
                    ],
                    closed: false,
                },
            ),
            (
                8,
                layer_visible,
                EntityGeometry::Polyline {
                    vertices: vec![
                        PolylineVertex::new(Point2::new(-4.0, 5.0), 0.0),
                        PolylineVertex::new(Point2::new(-2.0, 5.0), 0.0),
                    ],
                    closed: false,
                },
            ),
        ]
        .into_iter()
        .map(|(id, layer_id, geometry)| {
            let id = DraftEntityId::new(id);
            (
                id,
                DraftEntity {
                    id,
                    layer_id,
                    geometry,
                    style: DraftStyle::default(),
                    revision: 1,
                    source: None,
                },
            )
        })
        .collect();

        DraftSnapshot {
            document_id: "doc-immutable-1".to_owned(),
            document_revision: 7,
            drawing_id: DrawingId::new(30),
            name: "Fixture drawing".to_owned(),
            revision: 4,
            plane: DrawingPlane::default(),
            entities,
            layers,
            // The stored source was imported from millimetres, but the snapshot
            // entities above are already authoritative metre coordinates.
            import_sources: BTreeMap::from([(
                ImportAssetId::new(1),
                ImportAsset {
                    id: ImportAssetId::new(1),
                    source: ImportSourceSpec {
                        name: "millimetre source sentinel".to_owned(),
                        sha256: "c".repeat(64),
                        unit_resolution: UnitResolution {
                            declared_unit: Some("mm".to_owned()),
                            resolved_unit: "mm".to_owned(),
                            scale_to_m: 0.001,
                            decision_source: "analytic fixture".to_owned(),
                        },
                        report: serde_json::Value::Null,
                    },
                },
            )]),
            source_fingerprint: fingerprint.to_owned(),
        }
    }

    struct FixtureResolver {
        snapshot: DraftSnapshot,
        calls: Cell<usize>,
    }

    impl FixtureResolver {
        fn new(snapshot: DraftSnapshot) -> Self {
            Self {
                snapshot,
                calls: Cell::new(0),
            }
        }
    }

    impl SheetSourceResolver for FixtureResolver {
        fn resolve(&self, requested: &ViewSourceRef) -> SheetsResult<ResolvedSheetView> {
            self.calls.set(self.calls.get() + 1);
            Ok(ResolvedSheetView {
                source: requested.clone(),
                snapshot: self.snapshot.clone(),
                losses: Vec::new(),
            })
        }
    }

    fn view_source() -> ViewSourceRef {
        ViewSourceRef::DraftDrawing {
            drawing_id: DrawingId::new(30),
        }
    }

    fn viewport(
        id: u64,
        saved_view_id: u64,
        x_mm: f64,
        scale: f64,
        rotation_rad: f64,
        hidden_layer_ids: Vec<LayerId>,
    ) -> SheetViewport {
        SheetViewport {
            id: SheetViewportId::new(id),
            name: format!("View {id}"),
            caption: String::new(),
            saved_view_id: SavedViewId::new(saved_view_id),
            rect_mm: PaperRect {
                x_mm,
                y_mm: 20.0,
                width_mm: 200.0,
                height_mm: 200.0,
            },
            model_center_m: Point2::new(-5.0, 0.0),
            scale_denominator: scale,
            rotation_rad,
            hidden_layer_ids,
            scale_locked: false,
            print_style: PrintStyle::default(),
        }
    }

    fn two_view_sheet_set() -> SheetSet {
        let source = view_source();
        let first_view = SavedViewId::new(11);
        let second_view = SavedViewId::new(12);
        let mut set = SheetSet {
            revision: 1,
            ..SheetSet::default()
        };
        set.saved_views.insert(
            first_view,
            SavedView {
                id: first_view,
                name: "One to fifty".to_owned(),
                source: source.clone(),
                revision: 1,
            },
        );
        set.saved_views.insert(
            second_view,
            SavedView {
                id: second_view,
                name: "One to one hundred".to_owned(),
                source,
                revision: 1,
            },
        );

        let first_page_id = SheetId::new(10);
        let mut first_page = Sheet {
            id: first_page_id,
            name: "A3 two views".to_owned(),
            paper: PaperFormat::default(),
            template_id: None,
            decoration: Default::default(),
            title_block: TitleBlockFields::default(),
            viewports: vec![
                viewport(21, first_view.get(), 5.0, 50.0, 0.0, Vec::new()),
                viewport(
                    22,
                    second_view.get(),
                    215.0,
                    100.0,
                    std::f64::consts::FRAC_PI_2,
                    vec![LayerId::new(2)],
                ),
            ],
            annotations: Vec::new(),
            revision: 1,
        };
        // Reversing the saved vector does not change the explicit scale inputs;
        // BTreeMap page order and viewport vector order remain independently testable.
        first_page.viewports.swap(0, 1);
        let second_page_id = SheetId::new(2);
        let second_page = Sheet {
            id: second_page_id,
            name: "Empty page".to_owned(),
            paper: PaperFormat::default(),
            template_id: None,
            decoration: Default::default(),
            title_block: TitleBlockFields::default(),
            viewports: Vec::new(),
            annotations: Vec::new(),
            revision: 1,
        };
        set.sheets.insert(first_page_id, first_page);
        set.sheets.insert(second_page_id, second_page);
        set
    }

    #[test]
    fn paper_table_retains_grid_dimensions_and_clips_cell_text() {
        let mut set = two_view_sheet_set();
        set.sheets.retain(|id, _| *id == SheetId::new(2));
        let sheet = set.sheets.values_mut().next().unwrap();
        sheet.decoration = SheetDecoration::NoFrame;
        sheet.annotations.push(PaperAnnotation::Table {
            id: PaperAnnotationId::new(19),
            origin_mm: Point2::new(30.0, 50.0),
            column_widths_mm: vec![14.0, 16.0],
            row_heights_mm: vec![8.0, 5.0],
            cells: vec![vec!["A\nB".into(), "C".into()], vec!["".into(), "overflowed".into()]],
            text_height_mm: 2.5,
            style: PrintStyle::default(),
        });
        let wire = serde_json::to_vec(&set).unwrap();
        assert_eq!(serde_json::from_slice::<SheetSet>(&wire).unwrap(), set);
        let compiled = compile_sheets(&set, &MissingResolver).unwrap();
        let page = &compiled.pages[0];
        let grid: Vec<_> = page.primitives.iter().filter_map(|primitive| match primitive.geometry {
            PaperPrimitiveGeometry::Line { start_mm, end_mm } => Some((start_mm, end_mm)),
            _ => None,
        }).collect();
        assert_eq!(grid, [
            (Point2::new(30.0, 50.0), Point2::new(30.0, 37.0)),
            (Point2::new(44.0, 50.0), Point2::new(44.0, 37.0)),
            (Point2::new(60.0, 50.0), Point2::new(60.0, 37.0)),
            (Point2::new(30.0, 50.0), Point2::new(60.0, 50.0)),
            (Point2::new(30.0, 42.0), Point2::new(60.0, 42.0)),
            (Point2::new(30.0, 37.0), Point2::new(60.0, 37.0)),
        ]);
        let labels: Vec<_> = page.primitives.iter().filter_map(|primitive| match &primitive.geometry {
            PaperPrimitiveGeometry::Text { origin_mm, text, height_mm, .. } => {
                Some((text.as_str(), *origin_mm, *height_mm, primitive.clip_mm.unwrap()))
            }
            _ => None,
        }).collect();
        assert_eq!(labels.len(), 4);
        assert_eq!(labels[0], ("A", Point2::new(30.75, 46.75), 2.5,
            PaperRect { x_mm: 30.0, y_mm: 42.0, width_mm: 14.0, height_mm: 8.0 }));
        assert_eq!(labels[1].0, "B");
        assert_eq!(labels[1].1.y, 43.625);
        assert_eq!(labels[3].3, PaperRect { x_mm: 44.0, y_mm: 37.0, width_mm: 16.0, height_mm: 5.0 });
        assert_eq!(compiled.losses.len(), 1);
        assert_eq!(compiled.losses[0].code, "text_layout_overflow");
        let sheet = set.sheets.values_mut().next().unwrap();
        let PaperAnnotation::Table { origin_mm, .. } = &mut sheet.annotations[0] else { panic!("table") };
        origin_mm.y = 12.0;
        assert!(set.validate().is_err());
    }

    #[test]
    fn original_frame_and_no_frame_skip_all_generated_decoration() {
        let mut set=two_view_sheet_set();
        let page=set.sheets.get_mut(&SheetId::new(10)).unwrap();
        page.title_block.sheet_title="Generated title must be suppressed".to_owned();
        let legacy=serde_json::to_value(&*page).unwrap();
        assert!(legacy.get("decoration").is_none());
        assert_eq!(serde_json::from_value::<Sheet>(legacy).unwrap().decoration,SheetDecoration::GenerateAiRevitFrame);
        let baseline=compile_sheets(&set,&MissingResolver).unwrap();
        assert!(baseline.pages[1].primitives.iter().any(|p|p.clip_mm.is_none()));
        for decoration in [SheetDecoration::UseSourceDrawingFrame,SheetDecoration::NoFrame] {
            set.sheets.get_mut(&SheetId::new(10)).unwrap().decoration=decoration;
            let page=&compile_sheets(&set,&MissingResolver).unwrap().pages[1];
            // The missing-source diagnostic is clipped to its own view. The
            // generated border and the title fields must not be emitted.
            assert!(page.primitives.iter().all(|p|p.clip_mm.is_some()));
            assert!(!page.primitives.iter().any(|p|matches!(&p.geometry,PaperPrimitiveGeometry::Text{text,..}
                if text.contains("Generated title"))));
        }
    }

    fn near(actual: f64, expected: f64) {
        assert!(
            (actual - expected).abs() < 1.0e-8,
            "actual {actual} differs from analytical {expected}"
        );
    }

    #[test]
    fn thick_rectangle_butt_strokes_cover_the_exact_miter_ring_and_all_four_corners() {
        let mut page = CompiledSheet {
            sheet_id: SheetId::new(1),
            paper_width_mm: 210.0,
            paper_height_mm: 297.0,
            primitives: Vec::new(),
        };
        let rect = PaperRect { x_mm: 20.0, y_mm: 30.0, width_mm: 40.0, height_mm: 20.0 };
        let style = PrintStyle { line_width_mm: 10.0, ..PrintStyle::default() };
        let mut total = 0;
        append_rect_outline(&mut page, &mut total, rect, style).unwrap();
        assert_eq!(page.primitives.len(), 4);

        // Independently measure butt-stroke coverage using longitudinal and
        // perpendicular distances, then compare with the analytical miter ring:
        // outer [15,65] x [25,55], excluding inner (25,55) x (35,45).
        for x in 14..66 {
            for y in 24..56 {
                let point = Point2::new(x as f64 + 0.5, y as f64 + 0.5);
                let covered = page.primitives.iter().any(|primitive| {
                    let PaperPrimitiveGeometry::Line { start_mm, end_mm } = &primitive.geometry else {
                        panic!("rectangle outlines contain only line strokes");
                    };
                    let dx = end_mm.x - start_mm.x;
                    let dy = end_mm.y - start_mm.y;
                    let length = dx.hypot(dy);
                    let px = point.x - start_mm.x;
                    let py = point.y - start_mm.y;
                    let along = (px * dx + py * dy) / length;
                    let across = (px * dy - py * dx).abs() / length;
                    (0.0..=length).contains(&along) && across <= primitive.style.line_width_mm * 0.5
                });
                let inside_outer = (15.0..=65.0).contains(&point.x)
                    && (25.0..=55.0).contains(&point.y);
                let inside_hole = point.x > 25.0 && point.x < 55.0
                    && point.y > 35.0 && point.y < 45.0;
                assert_eq!(covered, inside_outer && !inside_hole, "stroke coverage at {point:?}");
            }
        }
    }

    #[test]
    fn multisegment_polyline_keeps_geometry_but_requires_explicit_lossy_pdf_export() {
        let mut set = two_view_sheet_set();
        set.sheets.remove(&SheetId::new(2));
        let sheet = set.sheets.get_mut(&SheetId::new(10)).unwrap();
        sheet.viewports.retain(|view| view.id == SheetViewportId::new(21));
        sheet.viewports[0].print_style.line_width_mm = 10.0;

        let mut snapshot = source_snapshot(&"a".repeat(64));
        snapshot.entities.retain(|id, _| *id == DraftEntityId::new(8));
        let vertices = vec![
            PolylineVertex::new(Point2::new(-5.0, 0.0), 0.0),
            PolylineVertex::new(Point2::new(-3.0, 0.0), 0.0),
            PolylineVertex::new(Point2::new(-3.0, 2.0), 0.0),
        ];

        // A single segment has no joint to lose and remains a strict Complete export.
        snapshot.entities.get_mut(&DraftEntityId::new(8)).unwrap().geometry = EntityGeometry::Polyline {
            vertices: vertices[..2].to_vec(), closed: false,
        };
        let single = FixtureResolver::new(snapshot.clone());
        assert_eq!(crate::export_pdf(&set, &single, &PdfOptions::default()).unwrap().status, ExportStatus::Complete);

        // Collinear segments in one direction have exactly the same butt-stroke
        // union as one straight line, including unequal diagonal segment lengths.
        for points in [
            [Point2::new(-5.0, 0.0), Point2::new(-3.0, 0.0), Point2::new(-1.0, 0.0)],
            [Point2::new(-5.0, 0.0), Point2::new(-4.0, 1.0), Point2::new(-2.0, 3.0)],
        ] {
            snapshot.entities.get_mut(&DraftEntityId::new(8)).unwrap().geometry = EntityGeometry::Polyline {
                vertices: points.into_iter().map(|point| PolylineVertex::new(point, 0.0)).collect(),
                closed: false,
            };
            let collinear = FixtureResolver::new(snapshot.clone());
            assert!(compile_sheets(&set, &collinear).unwrap().losses.is_empty());
            assert_eq!(crate::export_pdf(&set, &collinear, &PdfOptions::default()).unwrap().status, ExportStatus::Complete);
        }

        for closed in [false, true] {
            snapshot.entities.get_mut(&DraftEntityId::new(8)).unwrap().geometry = EntityGeometry::Polyline {
                vertices: vertices.clone(), closed,
            };
            let resolver = FixtureResolver::new(snapshot.clone());
            let compiled = compile_sheets(&set, &resolver).unwrap();
            assert_eq!(compiled.losses.len(), 1);
            let loss = &compiled.losses[0];
            assert_eq!(loss.code, "polyline_joins_not_preserved");
            assert_eq!(loss.sheet_id, Some(SheetId::new(10)));
            assert_eq!(loss.viewport_id, Some(SheetViewportId::new(21)));
            let segments: Vec<_> = compiled.pages[0].primitives.iter().filter_map(|primitive| {
                match &primitive.geometry {
                    PaperPrimitiveGeometry::Line { start_mm, end_mm } if primitive.clip_mm.is_some() => {
                        Some((*start_mm, *end_mm))
                    }
                    _ => None,
                }
            }).collect();
            let mut expected = vec![
                (Point2::new(105.0, 120.0), Point2::new(145.0, 120.0)),
                (Point2::new(145.0, 120.0), Point2::new(145.0, 160.0)),
            ];
            if closed { expected.push((Point2::new(145.0, 160.0), Point2::new(105.0, 120.0))); }
            assert_eq!(segments, expected, "loss reporting must not change source centerlines");
            assert!(matches!(
                crate::export_pdf(&set, &resolver, &PdfOptions::default()),
                Err(SheetsError::LossRefused { losses }) if losses == compiled.losses
            ));
            let lossy = crate::export_pdf(&set, &resolver, &PdfOptions { allow_lossy: true }).unwrap();
            assert_eq!(lossy.status, ExportStatus::Partial);
            assert_eq!(lossy.losses, compiled.losses);
            assert!(!lossy.bytes.is_empty());
        }
    }

    #[test]
    fn straight_polyline_join_proof_refuses_reversal_curves_closure_and_rounded_cross_products() {
        let mut vertices = vec![
            PolylineVertex::new(Point2::new(0.0, 0.0), 0.0),
            PolylineVertex::new(Point2::new(2.0, 2.0), 0.0),
            PolylineVertex::new(Point2::new(5.0, 5.0), 0.0),
        ];
        assert!(open_polyline_has_exact_straight_joins(&vertices, false));
        assert!(!open_polyline_has_exact_straight_joins(&vertices, true));
        vertices[2].point = Point2::new(1.0, 1.0);
        assert!(!open_polyline_has_exact_straight_joins(&vertices, false));
        vertices[2].point = Point2::new(5.0, 5.0);
        vertices[0].bulge = 0.5;
        assert!(!open_polyline_has_exact_straight_joins(&vertices, false));

        // The ordinary rounded products are equal, but the exact determinant
        // is -1: this almost-straight joint must keep its loss report.
        let almost_straight = [
            PolylineVertex::new(Point2::new(0.0, 0.0), 0.0),
            PolylineVertex::new(Point2::new(100_000_000.0, 100_000_001.0), 0.0),
            PolylineVertex::new(Point2::new(200_000_001.0, 200_000_003.0), 0.0),
        ];
        assert_eq!(100_000_000.0_f64 * 100_000_002.0, 100_000_001.0_f64 * 100_000_001.0);
        assert!(!open_polyline_has_exact_straight_joins(&almost_straight, false));
    }

    #[test]
    fn a3_two_viewports_keep_analytical_scale_rotation_clipping_and_layer_visibility() {
        let set = two_view_sheet_set();
        let resolver = FixtureResolver::new(source_snapshot(&"a".repeat(64)));
        let compiled = compile_sheets(&set, &resolver).expect("valid source-backed sheet set");

        assert_eq!(
            compiled.pages.iter().map(|page| page.sheet_id).collect::<Vec<_>>(),
            vec![SheetId::new(2), SheetId::new(10)]
        );
        assert_eq!(compiled.pages[1].paper_width_mm, 420.0);
        assert_eq!(compiled.pages[1].paper_height_mm, 297.0);
        assert_eq!(resolver.calls.get(), 1, "identical source ref resolves once");
        assert_eq!(compiled.source_bindings.len(), 2);
        assert!(compiled.losses.is_empty());

        let first_page = &compiled.pages[1];
        let clipped = first_page
            .primitives
            .iter()
            .filter_map(|primitive| match &primitive.geometry {
                PaperPrimitiveGeometry::Line { start_mm, end_mm }
                    if primitive.clip_mm.is_some()
                        && (start_mm.x - 4.825).abs() < 1.0e-8
                        && (end_mm.x - 205.175).abs() < 1.0e-8
                        && (start_mm.y - 120.0).abs() < 1.0e-8
                        && (end_mm.y - 120.0).abs() < 1.0e-8 =>
                {
                    Some((start_mm, end_mm))
                }
                _ => None,
            })
            .next()
            .expect("long line clipped to viewport rectangle");
        near(clipped.0.x, 4.825);
        near(clipped.1.x, 205.175);

        let five_metre_1_50 = first_page
            .primitives
            .iter()
            .filter_map(|primitive| match &primitive.geometry {
                PaperPrimitiveGeometry::Line { start_mm, end_mm }
                    if primitive.clip_mm == Some(PaperRect {
                        x_mm: 5.0,
                        y_mm: 20.0,
                        width_mm: 200.0,
                        height_mm: 200.0,
                    })
                        && (start_mm.x - 105.0).abs() < 1.0e-8
                        && (end_mm.x - 205.0).abs() < 1.0e-8 =>
                {
                    Some((start_mm, end_mm))
                }
                _ => None,
            })
            .next()
            .expect("five metres at 1:50");
        near(five_metre_1_50.1.x - five_metre_1_50.0.x, 100.0);

        let rotated_five_metre_1_100 = first_page
            .primitives
            .iter()
            .filter_map(|primitive| match &primitive.geometry {
                PaperPrimitiveGeometry::Line { start_mm, end_mm }
                    if primitive.clip_mm == Some(PaperRect {
                        x_mm: 215.0,
                        y_mm: 20.0,
                        width_mm: 200.0,
                        height_mm: 200.0,
                    })
                        && (start_mm.x - 315.0).abs() < 1.0e-8
                        && (end_mm.x - 315.0).abs() < 1.0e-8
                        && (start_mm.y - 120.0).abs() < 1.0e-8
                        && (end_mm.y - 170.0).abs() < 1.0e-8 =>
                {
                    Some((start_mm, end_mm))
                }
                _ => None,
            })
            .next()
            .expect("five metres at 1:100 rotated counterclockwise by 90 degrees");
        let rotated_delta_x = rotated_five_metre_1_100.1.x - rotated_five_metre_1_100.0.x;
        let rotated_delta_y = rotated_five_metre_1_100.1.y - rotated_five_metre_1_100.0.y;
        near(rotated_delta_x.hypot(rotated_delta_y), 50.0);

        assert!(first_page.primitives.iter().any(|primitive| matches!(
            &primitive.geometry,
            PaperPrimitiveGeometry::Arc { radius_mm, .. } if (*radius_mm - 20.0).abs() < 1.0e-8
        )), "circle is emitted as a paper-space arc");
        assert!(first_page.primitives.iter().filter(|primitive| matches!(
            &primitive.geometry,
            PaperPrimitiveGeometry::Arc { .. }
        )).count() >= 3, "source arc and bulged polyline arcs are retained analytically");

        let hidden_line_present = first_page.primitives.iter().any(|primitive| match &primitive.geometry {
            PaperPrimitiveGeometry::Line { start_mm, end_mm } => {
                primitive.clip_mm == Some(PaperRect { x_mm: 215.0, y_mm: 20.0, width_mm: 200.0, height_mm: 200.0 })
                    && (start_mm.x - 310.0).abs() < 1.0e-8
                    && (end_mm.x - 310.0).abs() < 1.0e-8
                    && (start_mm.y - 140.0).abs() < 1.0e-8
                    && (end_mm.y - 150.0).abs() < 1.0e-8
            }
            _ => false,
        });
        assert!(!hidden_line_present, "viewport-hidden source layer is omitted");

        let invisible_source_layer_line_present = first_page.primitives.iter().any(|primitive| {
            match &primitive.geometry {
                PaperPrimitiveGeometry::Line { start_mm, end_mm } => {
                    primitive.clip_mm
                        == Some(PaperRect {
                            x_mm: 5.0,
                            y_mm: 20.0,
                            width_mm: 200.0,
                            height_mm: 200.0,
                        })
                        && (start_mm.x - 145.0).abs() < 1.0e-8
                        && (end_mm.x - 165.0).abs() < 1.0e-8
                        && (start_mm.y - 140.0).abs() < 1.0e-8
                        && (end_mm.y - 140.0).abs() < 1.0e-8
                }
                _ => false,
            }
        });
        assert!(
            !invisible_source_layer_line_present,
            "source-invisible layer is omitted from every viewport"
        );

        assert_eq!(compiled.source_bindings[0].source_fingerprint, "a".repeat(64));
        let changed_resolver = FixtureResolver::new(source_snapshot(&"b".repeat(64)));
        let changed = compile_sheets(&set, &changed_resolver).expect("fresh source snapshot");
        assert_eq!(changed_resolver.calls.get(), 1);
        assert_eq!(changed.source_bindings[0].source_fingerprint, "b".repeat(64));
        assert_ne!(
            compiled.source_bindings[0].source_fingerprint,
            changed.source_bindings[0].source_fingerprint
        );
    }

    struct MissingResolver;

    impl SheetSourceResolver for MissingResolver {
        fn resolve(&self, _requested: &ViewSourceRef) -> SheetsResult<ResolvedSheetView> {
            Err(SheetsError::MissingReference {
                entity: "draft_view".to_owned(),
                id: "30".to_owned(),
            })
        }
    }

    #[test]
    fn missing_source_is_reported_at_viewport_and_shows_a_placeholder() {
        let mut set = SheetSet {
            revision: 1,
            ..SheetSet::default()
        };
        let saved_view_id = SavedViewId::new(11);
        set.saved_views.insert(
            saved_view_id,
            SavedView {
                id: saved_view_id,
                name: "Missing source".to_owned(),
                source: view_source(),
                revision: 1,
            },
        );
        let sheet_id = SheetId::new(10);
        let viewport_id = SheetViewportId::new(21);
        let mut page = Sheet {
            id: sheet_id,
            name: "Missing source page".to_owned(),
            paper: PaperFormat::default(),
            template_id: None,
            decoration: Default::default(),
            title_block: TitleBlockFields::default(),
            viewports: vec![viewport(
                viewport_id.get(),
                saved_view_id.get(),
                5.0,
                50.0,
                0.0,
                Vec::new(),
            )],
            annotations: Vec::new(),
            revision: 1,
        };
        page.viewports[0].caption = "Missing view".to_owned();
        set.sheets.insert(sheet_id, page);

        let compiled = compile_sheets(&set, &MissingResolver).expect("missing source is lossy");
        assert_eq!(compiled.losses.len(), 1);
        assert_eq!(compiled.losses[0].code, "missing_source");
        assert_eq!(compiled.losses[0].sheet_id, Some(sheet_id));
        assert_eq!(compiled.losses[0].viewport_id, Some(viewport_id));
        assert!(compiled.pages[0].primitives.iter().any(|primitive| matches!(
            &primitive.geometry,
            PaperPrimitiveGeometry::Text { text, .. } if text == SOURCE_MISSING
        )));
    }

    #[test]
    fn unsupported_cyrillic_paper_text_becomes_a_visible_placeholder_and_loss() {
        let sheet_id = SheetId::new(10);
        let annotation_id = PaperAnnotationId::new(7);
        let mut set = SheetSet {
            revision: 1,
            ..SheetSet::default()
        };
        set.sheets.insert(
            sheet_id,
            Sheet {
                id: sheet_id,
                name: "Text sheet".to_owned(),
                paper: PaperFormat::default(),
                template_id: None,
                decoration: Default::default(),
                title_block: TitleBlockFields::default(),
                viewports: Vec::new(),
                annotations: vec![PaperAnnotation::Text {
                    id: annotation_id,
                    origin_mm: Point2::new(10.0, 10.0),
                    text: "Привет, чертёж".to_owned(),
                    height_mm: 3.0,
                    rotation_rad: 0.0,
                    color_rgb: [0.0, 0.0, 0.0],
                }],
                revision: 1,
            },
        );

        let compiled = compile_sheets(&set, &MissingResolver).expect("paper text has no source");
        assert_eq!(compiled.losses.len(), 1);
        assert_eq!(compiled.losses[0].code, "unicode_text_omitted");
        assert_eq!(compiled.losses[0].sheet_id, Some(sheet_id));
        assert!(compiled.losses[0].message.contains("Привет, чертёж"));
        assert!(compiled.pages[0].primitives.iter().any(|primitive| matches!(
            &primitive.geometry,
            PaperPrimitiveGeometry::Text { text, .. } if text == TEXT_OMITTED
        )));
        assert!(!compiled.pages[0].primitives.iter().any(|primitive| matches!(
            &primitive.geometry,
            PaperPrimitiveGeometry::Text { text, .. } if text.contains('?')
        )));
    }

    #[test]
    fn font_aware_compiler_preserves_cyrillic_and_engineering_text() {
        let text = "Ёж Й № Ø ± 0,30 м";
        let sheet_id = SheetId::new(10);
        let mut set = SheetSet { revision: 1, ..SheetSet::default() };
        set.sheets.insert(sheet_id, Sheet {
            id: sheet_id,
            name: "Unicode sheet".to_owned(),
            paper: PaperFormat::default(),
            template_id: None,
            decoration: Default::default(),
            title_block: TitleBlockFields::default(),
            viewports: Vec::new(),
            annotations: vec![PaperAnnotation::Text {
                id: PaperAnnotationId::new(7),
                origin_mm: Point2::new(10.0, 10.0),
                text: text.to_owned(),
                height_mm: 3.0,
                rotation_rad: 0.0,
                color_rgb: [0.0, 0.0, 0.0],
            }],
            revision: 1,
        });

        let fonts = test_font_set();
        let compiled = compile_sheets_with_fonts(&set, &MissingResolver, &fonts).expect("font-aware compile");
        assert!(compiled.compiled.losses.is_empty());
        assert!(compiled.compiled.pages[0].primitives.iter().any(|primitive| matches!(
            &primitive.geometry,
            PaperPrimitiveGeometry::Text { text: value, .. } if value == text
        )));
        assert_eq!(compiled.font_set_fingerprint.as_deref(), Some(fonts.fingerprint()));
        assert_eq!(compiled.font_manifest.as_slice(), fonts.manifest());
        assert!(is_lower_sha256(&compiled.compiled_fingerprint));
        assert!(is_lower_sha256(&compiled.source_map_fingerprint));
    }

    #[test]
    fn multiline_paper_text_preserves_cyrillic_blank_lines_and_rotated_baselines() {
        let sheet_id = SheetId::new(10);
        let mut set = SheetSet { revision: 1, ..SheetSet::default() };
        let content = "Строка 1\r\n\r\nОтметка +15,730\nСетка";
        let angle = std::f64::consts::FRAC_PI_2;
        set.sheets.insert(sheet_id, Sheet {
            id: sheet_id,
            name: "Многострочный текст".to_owned(),
            paper: PaperFormat::default(),
            template_id: None,
            decoration: Default::default(),
            title_block: TitleBlockFields::default(),
            viewports: Vec::new(),
            annotations: vec![PaperAnnotation::Text {
                id: PaperAnnotationId::new(7),
                origin_mm: Point2::new(30.0, 50.0),
                text: content.to_owned(),
                height_mm: 2.5,
                rotation_rad: angle,
                color_rgb: [0.0, 0.0, 0.0],
            }],
            revision: 1,
        });

        let report = compile_sheets_with_fonts(&set, &MissingResolver, &test_font_set()).unwrap();
        assert!(report.compiled.losses.is_empty());
        let text: Vec<_> = report.compiled.pages[0].primitives.iter().filter_map(|primitive| {
            if let PaperPrimitiveGeometry::Text { origin_mm, text, height_mm, rotation_rad } = &primitive.geometry {
                Some((text.as_str(), *origin_mm, *height_mm, *rotation_rad))
            } else {
                None
            }
        }).collect();
        assert_eq!(text.len(), 3);
        for (actual, expected) in text.iter().zip([("Строка 1", 30.0), ("Отметка +15,730", 36.0), ("Сетка", 39.0)]) {
            assert_eq!(actual.0, expected.0);
            assert!((actual.1.x - expected.1).abs() < 1e-10);
            assert!((actual.1.y - 50.0).abs() < 1e-10);
            assert_eq!((actual.2, actual.3), (2.5, angle));
        }
        assert_eq!(set.sheets[&sheet_id].annotations.len(), 1);
    }

    #[test]
    fn font_compile_binds_each_unique_resolved_snapshot_including_analytic_views() {
        let set = two_view_sheet_set();
        let snapshot = source_snapshot(&"a".repeat(64));
        let expected_content = snapshot_binding_fingerprint(&snapshot).unwrap();
        let resolver = FixtureResolver::new(snapshot);
        let compiled = compile_sheets_with_fonts(&set, &resolver, &test_font_set()).expect("font-aware compile");
        assert_eq!(resolver.calls.get(), 1, "duplicate source references share one frozen resolved snapshot");
        assert_eq!(compiled.resolved_snapshot_bindings.len(), 1);
        assert_eq!(compiled.resolved_snapshot_bindings[0].source, view_source());
        assert_eq!(compiled.resolved_snapshot_bindings[0].snapshot_content_fingerprint, expected_content);
        assert!(compiled.projection_sources.is_empty());
    }

    #[test]
    fn font_aware_compiler_refuses_combining_sequences_with_an_explicit_loss() {
        let sheet_id = SheetId::new(10);
        let mut set = SheetSet { revision: 1, ..SheetSet::default() };
        set.sheets.insert(sheet_id, Sheet {
            id: sheet_id,
            name: "Unsupported shaping sheet".to_owned(),
            paper: PaperFormat::default(),
            template_id: None,
            decoration: Default::default(),
            title_block: TitleBlockFields::default(),
            viewports: Vec::new(),
            annotations: vec![PaperAnnotation::Text {
                id: PaperAnnotationId::new(7),
                origin_mm: Point2::new(10.0, 10.0),
                text: "е\u{0308}".to_owned(),
                height_mm: 3.0,
                rotation_rad: 0.0,
                color_rgb: [0.0, 0.0, 0.0],
            }],
            revision: 1,
        });
        let compiled = compile_sheets_with_fonts(&set, &MissingResolver, &test_font_set()).expect("loss is reported, not shaped falsely");
        assert_eq!(compiled.compiled.losses.len(), 1);
        assert_eq!(compiled.compiled.losses[0].code, "unsupported_text_shaping");
        assert!(compiled.compiled.pages[0].primitives.iter().any(|primitive| matches!(
            &primitive.geometry,
            PaperPrimitiveGeometry::Text { text, .. } if text == TEXT_OMITTED
        )));
    }

    #[test]
    fn font_layout_uses_measured_advances_and_pdf_angle_reduction() {
        let fonts = test_font_set();
        let catalog = FontCatalog::new(&fonts).expect("font catalog");
        let narrow = catalog.layout("iiii").expect("narrow layout");
        let wide = catalog.layout("WWWW").expect("wide layout");
        let clip = PaperRect { x_mm: 0.0, y_mm: 0.0, width_mm: 20.0, height_mm: 20.0 };
        let origin = Point2::new(1.0, 3.0);
        assert!(text_fits_with_font_layout(&narrow, origin, 10.0, 0.0, clip));
        assert!(!text_fits_with_font_layout(&wide, origin, 10.0, 0.0, clip));
        let angle = 1.0e12_f64;
        assert_eq!(
            text_fits_with_font_layout(&narrow, origin, 10.0, angle, clip),
            text_fits_with_font_layout(&narrow, origin, 10.0, angle.rem_euclid(std::f64::consts::TAU), clip),
        );
    }

    #[test]
    fn snapshot_binding_fingerprint_matches_adapter_domain_and_detects_geometry_changes() {
        let original = source_snapshot(&"a".repeat(64));
        let actual = snapshot_binding_fingerprint(&original).expect("bounded snapshot digest");
        let expected_bytes = serde_json::to_vec(&("cad-model-projection-snapshot-binding-v1", &original)).unwrap();
        assert_eq!(actual, format!("{:x}", Sha256::digest(expected_bytes)));

        let mut changed = original;
        changed.entities.get_mut(&DraftEntityId::new(1)).unwrap().geometry = line(
            Point2::new(100.0, 200.0),
            Point2::new(101.0, 201.0),
        );
        assert_ne!(actual, snapshot_binding_fingerprint(&changed).unwrap());
    }

    #[test]
    fn projection_provenance_recomputes_snapshot_content_and_binds_frame() {
        let (resolved, provenance) = projection_fixture();
        assert!(validate_projection_with_snapshot(&resolved, &provenance).is_ok());

        let mut changed = resolved.clone();
        changed.snapshot.entities.get_mut(&DraftEntityId::new(99)).unwrap().geometry = line(
            Point2::new(5.0, 6.0),
            Point2::new(7.0, 8.0),
        );
        assert!(matches!(
            validate_projection_with_snapshot(&changed, &provenance),
            Err(SheetsError::SourceMismatch { .. })
        ));

        let mut wrong_frame = provenance;
        wrong_frame.right_axis_m = [-1.0, 0.0, 0.0];
        assert!(matches!(
            validate_projection_with_snapshot(&resolved, &wrong_frame),
            Err(SheetsError::SourceMismatch { .. })
        ));
    }

    #[test]
    fn projected_views_must_share_one_scene_fingerprint() {
        let mut closure = None;
        require_one_scene_fingerprint(&mut closure, &"a".repeat(64)).unwrap();
        assert!(matches!(
            require_one_scene_fingerprint(&mut closure, &"b".repeat(64)),
            Err(SheetsError::SourceMismatch { .. })
        ));
    }

    fn projection_fixture() -> (ResolvedSheetView, ProjectionProvenance) {
        let mut snapshot = source_snapshot(&"a".repeat(64));
        snapshot.source_fingerprint = "d".repeat(64);
        let entity_id = DraftEntityId::new(99);
        snapshot.entities.insert(entity_id, DraftEntity {
            id: entity_id,
            layer_id: LayerId::new(1),
            geometry: line(Point2::new(1.0, 2.0), Point2::new(3.0, 4.0)),
            style: DraftStyle::default(),
            revision: snapshot.revision,
            source: None,
        });
        let output_snapshot_content_fingerprint = snapshot_binding_fingerprint(&snapshot).unwrap();
        let source = view_source();
        let identity = r#"{"kind":"fixture"}"#.to_owned();
        let related = vec![r#"{"kind":"joint"}"#.to_owned()];
        let provenance = ProjectionProvenance {
            method: "triangle_mesh_feature_edges_with_depth_occlusion".to_owned(),
            algorithm_version: "test-v1".to_owned(),
            projection_view: "plan".to_owned(),
            coordinate_system: "metre_right_handed_xyz_z_up".to_owned(),
            units: "m".to_owned(),
            right_axis_m: [1.0, 0.0, 0.0],
            up_axis_m: [0.0, 1.0, 0.0],
            plane_origin_m: [0.0, 0.0, 0.0],
            elevation_m: Some(0.0),
            quality: "triangle_mesh_reference_projection".to_owned(),
            source_revision: snapshot.revision,
            scene_fingerprint: "b".repeat(64),
            input_snapshot_fingerprint: "c".repeat(64),
            output_snapshot_fingerprint: snapshot.source_fingerprint.clone(),
            output_snapshot_content_fingerprint,
            sources: vec![ProjectionSource {
                scene_object_id: "7".to_owned(),
                source_identity_json: identity.clone(),
                related_source_identity_jsons: related.clone(),
                source_fingerprint: "e".repeat(64),
                mesh_fingerprint: "f".repeat(64),
                source_operation_id: Some("2".to_owned()),
                document_revision: snapshot.document_revision,
                status: "projected_from_explicitly_selected_current_body".to_owned(),
                loss_code: Some("triangle_mesh_reference_projection".to_owned()),
                loss_message: Some("Test projection is approximate.".to_owned()),
            }],
            entity_sources: BTreeMap::from([(entity_id, ProjectionEntitySource {
                scene_object_id: "7".to_owned(),
                source_identity_json: identity,
                related_source_identity_jsons: related,
            })]),
        };
        let resolved = ResolvedSheetView { source, snapshot, losses: Vec::new() };
        (resolved, provenance)
    }

    fn validate_projection_with_snapshot(
        resolved: &ResolvedSheetView,
        provenance: &ProjectionProvenance,
    ) -> SheetsResult<(usize, String)> {
        let actual_content_fingerprint = snapshot_binding_fingerprint(&resolved.snapshot)?;
        validate_projection_provenance(
            &resolved.source,
            resolved,
            provenance,
            &actual_content_fingerprint,
        )
    }

    #[test]
    fn bottom_title_field_keeps_descenders_inside_the_title_block_clip() {
        let template_id = SheetTemplateId::new(3);
        let sheet_id = SheetId::new(10);
        let title_rect = PaperRect {
            x_mm: 20.0,
            y_mm: 20.0,
            width_mm: 180.0,
            height_mm: 18.0,
        };
        let mut set = SheetSet {
            revision: 1,
            ..SheetSet::default()
        };
        set.templates.insert(
            template_id,
            SheetTemplate {
                id: template_id,
                name: "Bottom title block".to_owned(),
                border: None,
                title_block_rect_mm: Some(title_rect),
                revision: 1,
            },
        );
        set.sheets.insert(
            sheet_id,
            Sheet {
                id: sheet_id,
                name: "Title block page".to_owned(),
                paper: PaperFormat::default(),
                template_id: Some(template_id),
                decoration: Default::default(),
                title_block: TitleBlockFields {
                    drawn_by: "gyp/_j".to_owned(),
                    ..TitleBlockFields::default()
                },
                viewports: Vec::new(),
                annotations: Vec::new(),
                revision: 1,
            },
        );

        let compiled = compile_sheets(&set, &MissingResolver).expect("valid bottom title field");
        assert!(compiled.losses.is_empty());
        let (origin, height) = compiled.pages[0]
            .primitives
            .iter()
            .find_map(|primitive| match &primitive.geometry {
                PaperPrimitiveGeometry::Text {
                    origin_mm,
                    text,
                    height_mm,
                    ..
                } if text == "gyp/_j" => Some((*origin_mm, *height_mm)),
                _ => None,
            })
            .expect("drawn-by value is emitted");
        assert!(origin.y > title_rect.y_mm, "baseline clears the lower edge");
        assert!(origin.y - 0.3 * height >= title_rect.y_mm - 1.0e-9);
        assert!(origin.y + height <= title_rect.y_mm + title_rect.height_mm);
    }

    #[test]
    fn overlong_ascii_title_text_is_reported_before_the_pdf_clip_truncates_it() {
        let template_id = SheetTemplateId::new(3);
        let sheet_id = SheetId::new(10);
        let mut set = SheetSet {
            revision: 1,
            ..SheetSet::default()
        };
        set.templates.insert(
            template_id,
            SheetTemplate {
                id: template_id,
                name: "Narrow title block".to_owned(),
                border: None,
                title_block_rect_mm: Some(PaperRect {
                    x_mm: 20.0,
                    y_mm: 20.0,
                    width_mm: 100.0,
                    height_mm: 24.0,
                }),
                revision: 1,
            },
        );
        set.sheets.insert(
            sheet_id,
            Sheet {
                id: sheet_id,
                name: "Long stamp page".to_owned(),
                paper: PaperFormat::default(),
                template_id: Some(template_id),
                decoration: Default::default(),
                title_block: TitleBlockFields {
                    sheet_title: "Long ASCII title ".repeat(40),
                    ..TitleBlockFields::default()
                },
                viewports: Vec::new(),
                annotations: Vec::new(),
                revision: 1,
            },
        );

        let compiled = compile_sheets(&set, &MissingResolver).expect("bounded title text");
        assert!(compiled.losses.iter().any(|loss| {
            loss.code == "text_layout_overflow"
                && loss.sheet_id == Some(sheet_id)
                && loss.message.contains("Long ASCII title")
        }));
    }

    #[test]
    fn resolved_losses_gain_each_viewport_location_and_source_mismatch_is_fatal() {
        let source = view_source();
        let mut snapshot = source_snapshot(&"a".repeat(64));
        let source_loss = SheetLoss {
            code: "source_note".to_owned(),
            message: "source annotation was omitted".to_owned(),
            sheet_id: None,
            viewport_id: None,
        };
        let resolver = LossResolver {
            snapshot: snapshot.clone(),
            source: source.clone(),
            losses: vec![source_loss],
        };
        let set = two_view_sheet_set();
        let compiled = compile_sheets(&set, &resolver).expect("valid source loss report");
        let propagated = compiled
            .losses
            .iter()
            .filter(|loss| loss.code == "source_note")
            .collect::<Vec<_>>();
        assert_eq!(propagated.len(), 2);
        assert!(propagated.iter().all(|loss| loss.sheet_id == Some(SheetId::new(10))));
        assert_eq!(
            propagated
                .iter()
                .map(|loss| loss.viewport_id)
                .collect::<Vec<_>>(),
            vec![Some(SheetViewportId::new(22)), Some(SheetViewportId::new(21))]
        );

        snapshot.drawing_id = DrawingId::new(31);
        let wrong = LossResolver {
            snapshot,
            source,
            losses: Vec::new(),
        };
        assert!(matches!(
            compile_sheets(&set, &wrong),
            Err(SheetsError::SourceMismatch { .. })
        ));
    }

    struct LossResolver {
        snapshot: DraftSnapshot,
        source: ViewSourceRef,
        losses: Vec<SheetLoss>,
    }

    impl SheetSourceResolver for LossResolver {
        fn resolve(&self, _requested: &ViewSourceRef) -> SheetsResult<ResolvedSheetView> {
            Ok(ResolvedSheetView {
                source: self.source.clone(),
                snapshot: self.snapshot.clone(),
                losses: self.losses.clone(),
            })
        }
    }
}
