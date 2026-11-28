use crate::model::*;
use drafting_core::Point2;
use std::collections::BTreeSet;

const MAX_HIDDEN_LAYER_IDS_PER_VIEWPORT: usize = 4096;
const MAX_PRINT_LINE_WIDTH_MM: f64 = 10.0;
const MIN_SCALE_DENOMINATOR: f64 = 1.0e-6;
const MAX_ROTATION_RAD: f64 = std::f64::consts::TAU;
const MIN_PHYSICAL_MM: f64 = 1.0e-6;

fn invalid(path: impl Into<String>, message: impl Into<String>) -> SheetsError {
    SheetsError::InvalidInput {
        path: path.into(),
        message: message.into(),
    }
}

fn resource_limit(message: impl Into<String>) -> SheetsError {
    SheetsError::ResourceLimit {
        message: message.into(),
    }
}

fn missing(entity: &str, id: impl ToString) -> SheetsError {
    SheetsError::MissingReference {
        entity: entity.to_owned(),
        id: id.to_string(),
    }
}

fn check_text(path: &str, value: &str) -> SheetsResult<()> {
    if value.len() > MAX_TEXT_BYTES {
        return Err(resource_limit(format!(
            "{path} exceeds the {MAX_TEXT_BYTES}-byte text limit"
        )));
    }
    Ok(())
}

fn check_nonzero_id(path: &str, value: u64) -> SheetsResult<()> {
    if value == 0 {
        return Err(invalid(path, "identifier must be positive"));
    }
    Ok(())
}

fn check_record_revision(path: &str, record_revision: u64, set_revision: u64) -> SheetsResult<()> {
    if record_revision > set_revision {
        return Err(invalid(
            path,
            "record revision cannot exceed the sheet-set revision",
        ));
    }
    Ok(())
}

fn check_finite_range(path: &str, value: f64, min: f64, max: f64) -> SheetsResult<()> {
    if !value.is_finite() || value < min || value > max {
        return Err(invalid(
            path,
            format!("value must be finite and within [{min}, {max}]"),
        ));
    }
    Ok(())
}

fn check_model_point(path: &str, point: Point2) -> SheetsResult<()> {
    check_finite_range(
        &format!("{path}.x"),
        point.x,
        -MAX_MODEL_COORDINATE_M,
        MAX_MODEL_COORDINATE_M,
    )?;
    check_finite_range(
        &format!("{path}.y"),
        point.y,
        -MAX_MODEL_COORDINATE_M,
        MAX_MODEL_COORDINATE_M,
    )
}

fn check_paper_point(path: &str, point: Point2, width_mm: f64, height_mm: f64) -> SheetsResult<()> {
    check_finite_range(&format!("{path}.x"), point.x, 0.0, width_mm)?;
    check_finite_range(&format!("{path}.y"), point.y, 0.0, height_mm)
}

fn check_paper_rect(
    path: &str,
    rect: PaperRect,
    page_width_mm: f64,
    page_height_mm: f64,
) -> SheetsResult<()> {
    check_finite_range(
        &format!("{path}.x_mm"),
        rect.x_mm,
        0.0,
        page_width_mm,
    )?;
    check_finite_range(
        &format!("{path}.y_mm"),
        rect.y_mm,
        0.0,
        page_height_mm,
    )?;
    check_finite_range(
        &format!("{path}.width_mm"),
        rect.width_mm,
        MIN_PHYSICAL_MM,
        page_width_mm,
    )?;
    check_finite_range(
        &format!("{path}.height_mm"),
        rect.height_mm,
        MIN_PHYSICAL_MM,
        page_height_mm,
    )?;
    if rect.x_mm + rect.width_mm > page_width_mm
        || rect.y_mm + rect.height_mm > page_height_mm
    {
        return Err(invalid(path, "rectangle must fit inside the paper page"));
    }
    Ok(())
}

fn paper_dimensions(paper: &PaperFormat, path: &str) -> SheetsResult<[f64; 2]> {
    let dimensions = paper.dimensions_mm();
    for (axis, value) in [("width_mm", dimensions[0]), ("height_mm", dimensions[1])] {
        check_finite_range(
            &format!("{path}.{axis}"),
            value,
            MIN_PHYSICAL_MM,
            MAX_PAPER_DIMENSION_MM,
        )?;
    }
    Ok(dimensions)
}

fn check_margins(path: &str, margins: PaperMargins) -> SheetsResult<()> {
    for (field, value) in [
        ("left_mm", margins.left_mm),
        ("right_mm", margins.right_mm),
        ("top_mm", margins.top_mm),
        ("bottom_mm", margins.bottom_mm),
    ] {
        check_finite_range(
            &format!("{path}.{field}"),
            value,
            0.0,
            MAX_PAPER_DIMENSION_MM,
        )?;
    }
    Ok(())
}

fn check_color(path: &str, color: [f64; 3]) -> SheetsResult<()> {
    for (index, value) in color.into_iter().enumerate() {
        check_finite_range(&format!("{path}[{index}]"), value, 0.0, 1.0)?;
    }
    Ok(())
}

fn check_print_style(path: &str, style: PrintStyle) -> SheetsResult<()> {
    check_color(&format!("{path}.color_rgb"), style.color_rgb)?;
    check_finite_range(
        &format!("{path}.line_width_mm"),
        style.line_width_mm,
        MIN_PHYSICAL_MM,
        MAX_PRINT_LINE_WIDTH_MM,
    )
}

fn check_source(source: &ViewSourceRef, path: &str) -> SheetsResult<()> {
    check_nonzero_id(&format!("{path}.drawing_id"), source.drawing_id().get())?;
    if let ViewSourceRef::DraftViewDefinition {
        view_definition_id,
        ..
    } = source
    {
        check_nonzero_id(&format!("{path}.view_definition_id"), *view_definition_id)?;
    }
    if let ViewSourceRef::DraftImportFrame { import_asset_id, .. } = source {
        check_nonzero_id(&format!("{path}.import_asset_id"), import_asset_id.get())?;
    }
    Ok(())
}

pub(crate) fn validate_template(template: &SheetTemplate) -> SheetsResult<()> {
    check_nonzero_id("template.id", template.id.get())?;
    check_text("template.name", &template.name)?;
    if let Some(border) = template.border.as_ref() {
        check_margins("template.border.margins", border.margins)?;
        check_print_style("template.border.style", border.style)?;
        if border.margins.left_mm + border.margins.right_mm >= MAX_PAPER_DIMENSION_MM
            || border.margins.top_mm + border.margins.bottom_mm >= MAX_PAPER_DIMENSION_MM
        {
            return Err(invalid(
                "template.border.margins",
                "margins must leave a positive printable area within the paper dimension limit",
            ));
        }
    }
    if let Some(rect) = template.title_block_rect_mm {
        check_paper_rect(
            "template.title_block_rect_mm",
            rect,
            MAX_PAPER_DIMENSION_MM,
            MAX_PAPER_DIMENSION_MM,
        )?;
    }
    Ok(())
}

pub(crate) fn validate_saved_view(view: &SavedView) -> SheetsResult<()> {
    check_nonzero_id("saved_view.id", view.id.get())?;
    check_text("saved_view.name", &view.name)?;
    check_source(&view.source, "saved_view.source")
}

pub(crate) fn validate_viewport_input(
    viewport: &SheetViewport,
    page_width_mm: f64,
    page_height_mm: f64,
) -> SheetsResult<()> {
    check_nonzero_id("viewport.id", viewport.id.get())?;
    check_nonzero_id("viewport.saved_view_id", viewport.saved_view_id.get())?;
    check_text("viewport.name", &viewport.name)?;
    check_text("viewport.caption", &viewport.caption)?;
    check_paper_rect("viewport.rect_mm", viewport.rect_mm, page_width_mm, page_height_mm)?;
    check_model_point("viewport.model_center_m", viewport.model_center_m)?;
    check_finite_range(
        "viewport.scale_denominator",
        viewport.scale_denominator,
        MIN_SCALE_DENOMINATOR,
        MAX_SCALE_DENOMINATOR,
    )?;
    check_finite_range(
        "viewport.rotation_rad",
        viewport.rotation_rad,
        -MAX_ROTATION_RAD,
        MAX_ROTATION_RAD,
    )?;
    check_print_style("viewport.print_style", viewport.print_style)?;
    if viewport.hidden_layer_ids.len() > MAX_HIDDEN_LAYER_IDS_PER_VIEWPORT {
        return Err(resource_limit(format!(
            "viewport.hidden_layer_ids exceeds the {MAX_HIDDEN_LAYER_IDS_PER_VIEWPORT}-entry limit"
        )));
    }
    let mut hidden_layers = BTreeSet::new();
    for layer_id in &viewport.hidden_layer_ids {
        check_nonzero_id("viewport.hidden_layer_ids", layer_id.get())?;
        if !hidden_layers.insert(*layer_id) {
            return Err(invalid(
                "viewport.hidden_layer_ids",
                "layer identifiers must be unique",
            ));
        }
    }
    Ok(())
}

pub(crate) fn validate_annotation_input(
    annotation: &PaperAnnotation,
    page_width_mm: f64,
    page_height_mm: f64,
) -> SheetsResult<()> {
    check_nonzero_id("annotation.id", annotation.id().get())?;
    match annotation {
        PaperAnnotation::Line {
            start_mm,
            end_mm,
            style,
            ..
        } => {
            check_paper_point("annotation.start_mm", *start_mm, page_width_mm, page_height_mm)?;
            check_paper_point("annotation.end_mm", *end_mm, page_width_mm, page_height_mm)?;
            check_print_style("annotation.style", *style)?;
        }
        PaperAnnotation::Text {
            origin_mm,
            text,
            height_mm,
            rotation_rad,
            color_rgb,
            ..
        } => {
            check_text("annotation.text", text)?;
            check_paper_point("annotation.origin_mm", *origin_mm, page_width_mm, page_height_mm)?;
            check_finite_range(
                "annotation.height_mm",
                *height_mm,
                MIN_PHYSICAL_MM,
                MAX_PAPER_DIMENSION_MM,
            )?;
            check_finite_range(
                "annotation.rotation_rad",
                *rotation_rad,
                -MAX_ROTATION_RAD,
                MAX_ROTATION_RAD,
            )?;
            check_color("annotation.color_rgb", *color_rgb)?;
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
            let (rows, columns) = crate::table_clipboard::table_shape(cells)
                .map_err(|error| invalid("annotation.table.cells", error))?;
            if column_widths_mm.len() != columns || row_heights_mm.len() != rows {
                return Err(invalid("annotation.table", "table dimensions must match the cell grid"));
            }
            check_paper_point("annotation.table.origin_mm", *origin_mm, page_width_mm, page_height_mm)?;
            for width in column_widths_mm {
                check_finite_range("annotation.table.column_widths_mm", *width, MIN_PHYSICAL_MM, page_width_mm)?;
            }
            for height in row_heights_mm {
                check_finite_range("annotation.table.row_heights_mm", *height, MIN_PHYSICAL_MM, page_height_mm)?;
            }
            let width = column_widths_mm.iter().sum::<f64>();
            let height = row_heights_mm.iter().sum::<f64>();
            check_paper_rect("annotation.table", PaperRect {
                x_mm: origin_mm.x,
                y_mm: origin_mm.y - height,
                width_mm: width,
                height_mm: height,
            }, page_width_mm, page_height_mm)?;
            check_finite_range("annotation.table.text_height_mm", *text_height_mm, MIN_PHYSICAL_MM, MAX_PAPER_DIMENSION_MM)?;
            check_print_style("annotation.table.style", *style)?;
        }
    }
    Ok(())
}

pub(crate) fn validate_sheet_input(sheet: &Sheet) -> SheetsResult<()> {
    check_nonzero_id("sheet.id", sheet.id.get())?;
    if let Some(template_id) = sheet.template_id {
        check_nonzero_id("sheet.template_id", template_id.get())?;
    }
    check_text("sheet.name", &sheet.name)?;
    let [page_width_mm, page_height_mm] = paper_dimensions(&sheet.paper, "sheet.paper")?;
    for (path, value) in [
        ("sheet.title_block.project_name", &sheet.title_block.project_name),
        ("sheet.title_block.sheet_number", &sheet.title_block.sheet_number),
        ("sheet.title_block.sheet_title", &sheet.title_block.sheet_title),
        ("sheet.title_block.date", &sheet.title_block.date),
        ("sheet.title_block.revision", &sheet.title_block.revision),
        ("sheet.title_block.drawn_by", &sheet.title_block.drawn_by),
    ] {
        check_text(path, value)?;
    }
    if sheet.viewports.len() > MAX_VIEWPORTS_PER_SHEET {
        return Err(resource_limit(format!(
            "sheet.viewports exceeds the {MAX_VIEWPORTS_PER_SHEET}-entry limit"
        )));
    }
    if sheet.annotations.len() > MAX_ANNOTATIONS_PER_SHEET {
        return Err(resource_limit(format!(
            "sheet.annotations exceeds the {MAX_ANNOTATIONS_PER_SHEET}-entry limit"
        )));
    }
    let mut viewport_ids = BTreeSet::new();
    for viewport in &sheet.viewports {
        validate_viewport_input(viewport, page_width_mm, page_height_mm)?;
        if !viewport_ids.insert(viewport.id) {
            return Err(invalid(
                "sheet.viewports",
                "viewport identifiers must be unique",
            ));
        }
    }
    let mut annotation_ids = BTreeSet::new();
    for annotation in &sheet.annotations {
        validate_annotation_input(annotation, page_width_mm, page_height_mm)?;
        if !annotation_ids.insert(annotation.id()) {
            return Err(invalid(
                "sheet.annotations",
                "annotation identifiers must be unique",
            ));
        }
    }
    Ok(())
}

fn validate_template_for_page(
    template: &SheetTemplate,
    page_width_mm: f64,
    page_height_mm: f64,
) -> SheetsResult<()> {
    if let Some(border) = template.border.as_ref() {
        if border.margins.left_mm + border.margins.right_mm >= page_width_mm
            || border.margins.top_mm + border.margins.bottom_mm >= page_height_mm
        {
            return Err(invalid(
                "sheet.template.border.margins",
                "margins must leave a positive printable area on this paper format",
            ));
        }
    }
    if let Some(rect) = template.title_block_rect_mm {
        check_paper_rect(
            "sheet.template.title_block_rect_mm",
            rect,
            page_width_mm,
            page_height_mm,
        )?;
    }
    Ok(())
}

/// Validate persistent sheet DTOs without resolving their referenced source
/// drawings. Source lookup belongs to Core's existing Document authority.
pub fn validate_sheet_set(set: &SheetSet) -> SheetsResult<()> {
    if set.sheets.len() > MAX_SHEETS {
        return Err(resource_limit(format!(
            "sheet count exceeds the {MAX_SHEETS}-sheet limit"
        )));
    }
    if set.saved_views.len() > MAX_SAVED_VIEWS {
        return Err(resource_limit(format!(
            "saved view count exceeds the {MAX_SAVED_VIEWS}-view limit"
        )));
    }
    if set.templates.len() > MAX_TEMPLATES {
        return Err(resource_limit(format!(
            "template count exceeds the {MAX_TEMPLATES}-template limit"
        )));
    }

    for (key, template) in &set.templates {
        check_nonzero_id("templates.key", key.get())?;
        if *key != template.id {
            return Err(invalid(
                "templates",
                "map key must match the template identifier",
            ));
        }
        check_record_revision("templates.revision", template.revision, set.revision)?;
        validate_template(template)?;
    }
    for (key, view) in &set.saved_views {
        check_nonzero_id("saved_views.key", key.get())?;
        if *key != view.id {
            return Err(invalid(
                "saved_views",
                "map key must match the saved view identifier",
            ));
        }
        check_record_revision("saved_views.revision", view.revision, set.revision)?;
        validate_saved_view(view)?;
    }

    let mut all_viewport_ids = BTreeSet::new();
    let mut all_annotation_ids = BTreeSet::new();
    for (key, sheet) in &set.sheets {
        check_nonzero_id("sheets.key", key.get())?;
        if *key != sheet.id {
            return Err(invalid(
                "sheets",
                "map key must match the sheet identifier",
            ));
        }
        check_record_revision("sheets.revision", sheet.revision, set.revision)?;
        validate_sheet_input(sheet)?;

        if let Some(template_id) = sheet.template_id {
            let template = set
                .templates
                .get(&template_id)
                .ok_or_else(|| missing("sheet_template", template_id))?;
            let [page_width_mm, page_height_mm] = sheet.paper.dimensions_mm();
            validate_template_for_page(template, page_width_mm, page_height_mm)?;
        }
        for viewport in &sheet.viewports {
            if !set.saved_views.contains_key(&viewport.saved_view_id) {
                return Err(missing("saved_view", viewport.saved_view_id));
            }
            if !all_viewport_ids.insert(viewport.id) {
                return Err(invalid(
                    "sheets.viewports",
                    "viewport identifiers must be unique across the sheet set",
                ));
            }
        }
        for annotation in &sheet.annotations {
            if !all_annotation_ids.insert(annotation.id()) {
                return Err(invalid(
                    "sheets.annotations",
                    "annotation identifiers must be unique across the sheet set",
                ));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::validate_sheet_set;
    use crate::model::*;
    use drafting_core::{DrawingId, Point2};
    use std::collections::BTreeMap;

    fn sheet(id: u64) -> Sheet {
        Sheet {
            id: SheetId::new(id),
            name: format!("Sheet {id}"),
            paper: PaperFormat::default(),
            template_id: None,
            decoration: Default::default(),
            title_block: TitleBlockFields::default(),
            viewports: Vec::new(),
            annotations: Vec::new(),
            revision: 1,
        }
    }

    fn set_with_viewport(center: Point2) -> SheetSet {
        let view_id = SavedViewId::new(20);
        let mut set = SheetSet::default();
        set.saved_views.insert(
            view_id,
            SavedView {
                id: view_id,
                name: "Plan".to_owned(),
                source: ViewSourceRef::DraftDrawing {
                    drawing_id: DrawingId::new(30),
                },
                revision: 1,
            },
        );
        set.revision = 1;
        let mut page = sheet(10);
        page.viewports.push(SheetViewport {
            id: SheetViewportId::new(40),
            name: "Main view".to_owned(),
            caption: "Plan".to_owned(),
            saved_view_id: view_id,
            rect_mm: PaperRect {
                x_mm: 20.0,
                y_mm: 20.0,
                width_mm: 200.0,
                height_mm: 150.0,
            },
            model_center_m: center,
            scale_denominator: 50.0,
            rotation_rad: 0.0,
            hidden_layer_ids: Vec::new(),
            scale_locked: false,
            print_style: PrintStyle::default(),
        });
        set.sheets.insert(page.id, page);
        set
    }

    #[test]
    fn rejects_model_center_beyond_the_declared_coordinate_bound() {
        let set = set_with_viewport(Point2::new(MAX_MODEL_COORDINATE_M + 1.0, 0.0));
        let error = validate_sheet_set(&set).expect_err("unbounded model coordinate");
        assert!(matches!(error, SheetsError::InvalidInput { path, .. } if path.contains("model_center_m")));
    }

    #[test]
    fn rejects_sheet_count_over_limit_before_examining_records() {
        let mut set = SheetSet {
            sheets: BTreeMap::new(),
            ..SheetSet::default()
        };
        set.revision = 1;
        for id in 1..=(MAX_SHEETS as u64 + 1) {
            let record = sheet(id);
            set.sheets.insert(record.id, record);
        }
        let error = validate_sheet_set(&set).expect_err("sheet count exceeds contract limit");
        assert!(matches!(error, SheetsError::ResourceLimit { .. }));
    }

    #[test]
    fn rejects_record_revision_above_set_revision_but_allows_initial_zero() {
        let mut initial = SheetSet::default();
        let mut draft = sheet(1);
        draft.revision = 0;
        initial.sheets.insert(draft.id, draft);
        assert!(validate_sheet_set(&initial).is_ok());

        let mut inconsistent = SheetSet::default();
        inconsistent.revision = 1;
        let mut newer_record = sheet(1);
        newer_record.revision = 2;
        inconsistent.sheets.insert(newer_record.id, newer_record);
        let error = validate_sheet_set(&inconsistent).expect_err("record revision is in the future");
        assert!(matches!(error, SheetsError::InvalidInput { path, .. } if path == "sheets.revision"));
    }

    #[test]
    fn rejects_print_width_below_pdf_physical_resolution() {
        let mut set = set_with_viewport(Point2::new(0.0, 0.0));
        set.sheets
            .get_mut(&SheetId::new(10))
            .expect("fixture sheet")
            .viewports[0]
            .print_style
            .line_width_mm = 0.5e-6;
        let error = validate_sheet_set(&set).expect_err("print width rounds below supported precision");
        assert!(matches!(error, SheetsError::InvalidInput { path, .. } if path.contains("line_width_mm")));
    }
}
