//! ACadSharp source acquisition and discovery for the existing import plan registry.

use super::*;

pub(crate) fn read_acadsharp_ui_source(params: &Value) -> Result<CadReadResult, String> {
    let path = string(params, "path", 32768)?;
    let (canonical, bytes) = FilePolicy::from_environment()?.read(Path::new(path), Kind::AcadSharp.limit())?;
    App::drawing_acadsharp_ui_read_selected(params, &canonical, &bytes)
}

impl App {
    pub(crate) fn drawing_acadsharp_ui_read_selected(
        params: &Value, canonical: &Path, bytes: &[u8],
    ) -> Result<CadReadResult, String> {
        let options = parse_options(Kind::AcadSharp, params, canonical)?;
        let config = AcadSharpConfig::from_env().map_err(|error| error.to_string())?;
        read_acadsharp(&config, cad_source_format(&options)?, bytes)
    }
}

pub(super) fn validate_acadsharp_read(
    read: &CadReadResult,
    config: &AcadSharpConfig,
    options: &Value,
    binding: &Value,
    source_bytes: usize,
) -> Result<(), String> {
    if read.drawing.format != cad_source_format(options)?
        || read.drawing.source_bytes != source_bytes
        || binding.get("file_sha256").and_then(Value::as_str)
            != Some(read.drawing.source_sha256.as_str())
        || !read.runtime_sha256.eq_ignore_ascii_case(&config.runtime_sha256)
        || !read.worker_sha256.eq_ignore_ascii_case(&config.worker_sha256)
    {
        return Err("CAD source or adapter changed during the read; preview again".into());
    }
    Ok(())
}

pub(super) fn acadsharp_read_or_run(
    completed: Option<CadReadResult>,
    config: &AcadSharpConfig,
    format: CadSourceFormat,
    bytes: &[u8],
) -> Result<CadReadResult, String> {
    match completed {
        Some(result) => Ok(result),
        None => read_acadsharp(config, format, bytes),
    }
}

fn read_acadsharp(
    config: &AcadSharpConfig,
    format: CadSourceFormat,
    bytes: &[u8],
) -> Result<CadReadResult, String> {
    let root = std::env::temp_dir();
    #[cfg(windows)]
    let root = {
        use std::os::windows::ffi::OsStrExt;

        // CreateProcessW needs a short current directory. Reserve space for
        // the adapter's owned job name under the launcher's private TEMP.
        if root.canonicalize().ok().is_none_or(|path| {
            path.as_os_str().encode_wide().count() + 48 >= 260
        }) {
            crate::cad_2d::dwg::cad_interop_ui::conversion_root(&FilePolicy::from_environment()?)?
        } else {
            root
        }
    };
    read_cad(config, &root, format, bytes).map_err(|error| error.to_string())
}

pub(super) fn acadsharp_config_fingerprint(config: &AcadSharpConfig) -> Result<String, String> {
    let identity = json!({
        "runtime": config.runtime.to_string_lossy(),
        "runtime_sha256": config.runtime_sha256,
        "worker": config.worker.to_string_lossy(),
        "worker_sha256": config.worker_sha256,
    });
    Ok(sha256(&serde_json::to_vec(&identity).map_err(|error| error.to_string())?))
}
pub(super) fn canonicalize_acadsharp_projection(
    projection: &mut cad_interop::acadsharp_projection::DwgProjection,
) -> Result<(), String> {
    fn severity_rank(severity: LossSeverity) -> u8 {
        match severity {
            LossSeverity::Info => 0,
            LossSeverity::Warning => 1,
            LossSeverity::Critical => 2,
        }
    }
    fn sort_items(items: &mut [LossItem]) {
        items.sort_by(|left, right| {
            severity_rank(left.severity)
                .cmp(&severity_rank(right.severity))
                .then_with(|| left.code.cmp(&right.code))
                .then_with(|| left.entity_handle.cmp(&right.entity_handle))
                .then_with(|| left.group_code.cmp(&right.group_code))
                .then_with(|| left.message.cmp(&right.message))
        });
    }

    projection
        .entities
        .sort_by(|left, right| left.source_handle.cmp(&right.source_handle));
    projection
        .layers
        .sort_by(|left, right| left.name.cmp(&right.name));
    sort_items(&mut projection.report.items);
    sort_items(&mut projection.report.discarded_fields);
    sort_items(&mut projection.report.opaque_fields);
    sort_items(&mut projection.report.warnings);
    sort_items(&mut projection.report.critical_losses);
    if let Some(source) = &mut projection.source {
        let report = source
            .report
            .as_object_mut()
            .ok_or("AcadSharp provenance report is not an object")?;
        report.insert(
            "projection_losses".into(),
            serde_json::to_value(&projection.report).map_err(|error| error.to_string())?,
        );
    }
    Ok(())
}
pub(super) fn cad_source_format(options: &Value) -> Result<CadSourceFormat, String> {
    match options.get("format").and_then(Value::as_str) {
        Some("dwg") => Ok(CadSourceFormat::Dwg),
        Some("dxf") => Ok(CadSourceFormat::Dxf),
        _ => Err("format must be 'dwg' or 'dxf'".into()),
    }
}
pub(super) fn bounded_text(value: &str, max_chars: usize) -> (String, bool) {
    let mut chars = value.chars();
    let preview = chars.by_ref().take(max_chars).collect::<String>();
    (preview, chars.next().is_some())
}
pub(super) fn cad_read_loss_preview(drawing: &CadDrawing) -> Value {
    const MAX_ITEMS: usize = 128;
    let mut losses = drawing.losses.iter().collect::<Vec<_>>();
    losses.sort_by(|left, right| {
        left.code
            .cmp(&right.code)
            .then_with(|| left.handle.cmp(&right.handle))
            .then_with(|| left.message.cmp(&right.message))
    });
    let items = losses
        .iter()
        .take(MAX_ITEMS)
        .map(|loss| {
            let (message, message_truncated) = bounded_text(&loss.message, 512);
            json!({"code":loss.code,"handle":loss.handle,"message":message,
                "message_truncated":message_truncated})
        })
        .collect::<Vec<_>>();
    json!({"total":drawing.loss_count,"recorded_samples":drawing.losses.len(),
        "items":items,"truncated":drawing.loss_count>items.len()})
}
pub(super) fn space_page_params(params: &Value) -> Result<(usize, usize), String> {
    const MAX_SPACE_PAGE: u64 = 256;
    let offset = params
        .get("space_offset")
        .map_or(Ok(0), |value| value.as_u64().ok_or("space_offset must be unsigned"))?;
    let limit = params.get("space_limit").map_or(Ok(128), |value| {
        value.as_u64().ok_or("space_limit must be unsigned")
    })?;
    if limit == 0 || limit > MAX_SPACE_PAGE {
        return Err(format!("space_limit must be in 1..={MAX_SPACE_PAGE}"));
    }
    let _ = offset.checked_add(limit).ok_or("space_offset + space_limit overflows")?;
    Ok((
        usize::try_from(offset).map_err(|_| "space_offset is outside this platform's range")?,
        usize::try_from(limit).map_err(|_| "space_limit is outside this platform's range")?,
    ))
}
pub(super) fn acadsharp_space_discovery(result: &CadReadResult, (offset, limit): (usize, usize)) -> Value {
    let mut ordered = result.drawing.spaces.iter().collect::<Vec<_>>();
    ordered.sort_by(|left, right| left.handle.cmp(&right.handle));
    let spaces = ordered
        .iter()
        .skip(offset)
        .take(limit)
        .map(|space| {
            json!({"handle":space.handle,"name":bounded_text(&space.name,512).0,
                "name_truncated":space.name.chars().count()>512,"kind":space.kind,
                "layout_handle":space.layout_handle,"entity_count":space.entities.len()})
        })
        .collect::<Vec<_>>();
    let total = ordered.len();
    let end = offset.saturating_add(spaces.len());
    json!({"preview_only":true,"inspection_only":true,"document_changed":false,
        "space_selection_required":true,"source_format":result.drawing.format,
        "source_sha256":result.drawing.source_sha256,"source_bytes":result.drawing.source_bytes,
        "cad_version":result.drawing.version,"header_units":result.drawing.units,
        "available_spaces":spaces,"spaces_total":total,"space_offset":offset,"space_limit":limit,
        "next_space_offset":if end<total{Some(end)}else{None},
        "cad_read_loss_inventory":cad_read_loss_preview(&result.drawing),
        "process_receipt":result.process,
        "runtime_sha256":result.runtime_sha256,"worker_sha256":result.worker_sha256,
        "source_fidelity":"PARTIAL_UNVERIFIED"})
}
pub(super) fn acadsharp_source_detail_inventory(drawing: &CadDrawing, space_handle: &str) -> Value {
    const MAX_ITEMS: usize = 128;
    const MAX_TEXT_CHARS: usize = 512;
    let detail = match extract_detail(drawing, space_handle, None) {
        Ok(detail) => detail,
        Err(error) => return json!({"available":false,"reason":error}),
    };
    let mut entities: Vec<(&str, &CadEntity)> = detail
        .entities
        .iter()
        .map(|entity| (detail.space_handle, entity))
        .collect();
    for block in &detail.block_definitions {
        entities.extend(
            block
                .entities
                .iter()
                .map(|entity| (block.handle.as_str(), entity)),
        );
    }
    entities.sort_by(|(left_space, left), (right_space, right)| {
        left_space
            .cmp(right_space)
            .then_with(|| left.handle.cmp(&right.handle))
    });
    let dimensions = entities
        .iter()
        .filter(|(_, entity)| entity.kind.eq_ignore_ascii_case("DIMENSION"))
        .copied()
        .collect::<Vec<_>>();
    let inserts = entities
        .iter()
        .filter(|(_, entity)| entity.kind.eq_ignore_ascii_case("INSERT"))
        .copied()
        .collect::<Vec<_>>();
    let dimension_items = dimensions
        .iter()
        .take(MAX_ITEMS)
        .map(|(owner, entity)| {
            let geometry = entity.geometry.as_ref();
            let text = geometry
                .and_then(|value| value.get("text"))
                .and_then(Value::as_str);
            let text_preview = text.map(|text| bounded_text(text, MAX_TEXT_CHARS).0);
            json!({"space_handle":owner,"handle":entity.handle,"layer":entity.layer,
                "measurement":geometry.and_then(|value|value.get("measurement")),
                "measurement_kind":geometry.and_then(|value|value.get("measurementKind")),
                "style":geometry.and_then(|value|value.get("style")),
                "style_settings":geometry.and_then(|value|value.get("styleSettings")),
                "style_has_overrides":geometry.and_then(|value|value.get("styleHasOverrides")),
                "subtype":geometry.and_then(|value|value.get("subtype")),"text":text_preview,
                "text_truncated":text.is_some_and(|text|text.chars().count()>MAX_TEXT_CHARS)})
        })
        .collect::<Vec<_>>();
    let block_items = inserts
        .iter()
        .take(MAX_ITEMS)
        .map(|(owner, entity)| {
            let geometry = entity.geometry.as_ref();
            let block_name = geometry
                .and_then(|value| value.get("blockName"))
                .and_then(Value::as_str);
            json!({"space_handle":owner,"handle":entity.handle,"layer":entity.layer,
                "block_handle":geometry.and_then(|value|value.get("blockHandle")),
                "block_name":block_name.map(|name|bounded_text(name,MAX_TEXT_CHARS).0),
                "block_name_truncated":block_name.is_some_and(|name|name.chars().count()>MAX_TEXT_CHARS)})
        })
        .collect::<Vec<_>>();
    let mut annotations = Vec::new();
    let mut hatch_count = 0;
    let mut hatches = Vec::new();
    let mut annotation_count = 0;
    let mut table_count = 0;
    let mut tables = Vec::new();
    let mut hidden_annotations = 0;
    let mut add_annotation = |owner: &str, parent: Option<&str>, handle: &str, kind: &str, layer: &str, geometry: &Value| {
        annotation_count += 1;
        if annotations.len() >= MAX_ITEMS { return; }
        let text = geometry["text"].as_str().map(|text| bounded_text(text, MAX_TEXT_CHARS));
        let plain = geometry["plainText"].as_str().map(|text| bounded_text(text, MAX_TEXT_CHARS));
        annotations.push(json!({"space_handle":owner,"parent_handle":parent,"handle":handle,"kind":kind,"layer":layer,
            "text":text.as_ref().map(|value| &value.0),"text_truncated":text.is_some_and(|value| value.1),
            "plain_text":plain.as_ref().map(|value| &value.0),"plain_text_truncated":plain.is_some_and(|value| value.1),
            "style":geometry["style"],"font":geometry["font"],"tag":geometry["tag"],
            "position":geometry["position"],"height":geometry["height"],"rotation":geometry["rotation"],
            "horizontal_alignment":geometry["horizontalAlignment"],"vertical_alignment":geometry["verticalAlignment"],
            "attachment_point":geometry["attachmentPoint"]}));
    };
    for (owner, entity) in &entities {
        if matches!(entity.kind.as_str(), "TABLE" | "ACAD_TABLE") {
            table_count += 1;
            if tables.len() < 16 {
                let content = entity.geometry.as_ref().and_then(|v| cad_interop::acadsharp_table::parse_table(v).ok());
                let entry = if let Some(table) = content {
                    let (values, blocks, fields, unsupported) = table.cell_counts();
                    let cells = table.rows.iter().enumerate().flat_map(|(r, row)| {
                        row.cells.iter().enumerate().filter_map(move |(c, cell)| {
                            let contents: Vec<_> = cell.contents.iter().take(8).map(|value| json!({
                                "kind": format!("{:?}", value.kind),
                                "text":value.text.as_deref().map(|text|bounded_text(text,MAX_TEXT_CHARS).0),
                                "formatted_text":value.formatted_text.as_deref().map(|text|bounded_text(text,MAX_TEXT_CHARS).0),
                            })).collect();
                            (!contents.is_empty()).then(|| json!({"row":r+1,"column":c+1,"contents":contents}))
                        })
                    }).take(MAX_ITEMS).collect::<Vec<_>>();
                    json!({"space_handle":owner,"handle":entity.handle,"rows":table.row_count,"columns":table.column_count,
                        "row_heights":table.rows.iter().map(|row|row.height).collect::<Vec<_>>(),
                        "column_widths":table.columns.iter().map(|column|column.width).collect::<Vec<_>>(),
                        "merged_ranges_zero_based":table.merged_ranges,"status":if table.content_complete {"EXTRACTED"} else {"UNSUPPORTED_TABLE_CONTENT"},
                        "issues":table.content_issues,"values":values,"blocks":blocks,"fields":fields,"unsupported":unsupported,
                        "cells":cells,"cell_sample_limit":MAX_ITEMS})
                } else {
                    json!({"space_handle":owner,"handle":entity.handle,"status":"UNSUPPORTED_TABLE_CONTENT",
                        "reason": "Worker has no complete bounded cell grid for this table."})
                };
                tables.push(entry);
            }
        }
        let Some(geometry) = &entity.geometry else { continue };
        match entity.kind.as_str() {
            "TEXT" | "MTEXT" | "ATTRIB" | "ATTDEF" => {
                hidden_annotations += usize::from(entity.metadata["invisible"].as_bool() == Some(true)
                    || geometry["flags"].as_u64().is_some_and(|flags| flags & 1 != 0));
                add_annotation(owner, None, &entity.handle, &entity.kind, &entity.layer, geometry);
            }
            "INSERT" => {
                if let Some(attributes) = geometry["attributes"].as_array() {
                    for attribute in attributes {
                        if let Some(handle) = attribute["handle"].as_str() {
                            hidden_annotations += usize::from(attribute["invisible"].as_bool() == Some(true)
                                || attribute["geometry"]["flags"].as_u64().is_some_and(|flags| flags & 1 != 0));
                            add_annotation(owner, Some(&entity.handle), handle, "ATTRIB",
                                attribute["layer"].as_str().unwrap_or(&entity.layer), &attribute["geometry"]);
                        }
                    }
                }
            }
            "HATCH" => {
                hatch_count += 1;
                if hatches.len() < MAX_ITEMS {
                    hatches.push(json!({"space_handle":owner,"handle":entity.handle,"layer":entity.layer,
                        "solid":geometry["solid"],"pattern":geometry["pattern"],"pattern_scale":geometry["patternScale"],
                        "pattern_angle":geometry["patternAngle"],"boundary_count":geometry["paths"].as_array().map_or(0, Vec::len)}));
                }
            }
            _ => {}
        }
    }
    json!({"available":true,"scope":"selected space plus unique referenced block definitions",
        "selected_space_handle":detail.space_handle,"reference_warning_count":detail.reference_warning_count,
        "dimensions":{"total":dimensions.len(),"items":dimension_items,"truncated":dimensions.len()>MAX_ITEMS},
        "annotations":{"total":annotation_count,"hidden":hidden_annotations,"items":annotations,"truncated":annotation_count>MAX_ITEMS},
        "tables":{"total":table_count,"items":tables,"truncated":table_count>16},
        "hatches":{"total":hatch_count,"items":hatches,"truncated":hatch_count>MAX_ITEMS},
        "block_references":{"total":inserts.len(),"items":block_items,"truncated":inserts.len()>MAX_ITEMS}})
}
