use crate::model::*;
use crate::validation::{
    validate_annotation_input, validate_saved_view, validate_sheet_input, validate_template,
    validate_viewport_input,
};
use std::collections::BTreeSet;

fn invalid(path: impl Into<String>, message: impl Into<String>) -> SheetsError {
    SheetsError::InvalidInput {
        path: path.into(),
        message: message.into(),
    }
}

fn missing(entity: &str, id: impl ToString) -> SheetsError {
    SheetsError::MissingReference {
        entity: entity.to_owned(),
        id: id.to_string(),
    }
}

fn revision_preflight(set: &SheetSet, revision: u64) -> SheetsResult<()> {
    if revision == 0 || revision < set.revision {
        return Err(invalid(
            "revision",
            "revision must be positive and must not move backwards",
        ));
    }
    Ok(())
}

fn check_source(source: &ViewSourceRef) -> SheetsResult<()> {
    let drawing_id = source.drawing_id();
    if drawing_id.get() == 0 {
        return Err(invalid("saved_view.source.drawing_id", "identifier must be positive"));
    }
    if let ViewSourceRef::DraftViewDefinition {
        view_definition_id,
        ..
    } = source
    {
        if *view_definition_id == 0 {
            return Err(invalid(
                "saved_view.source.view_definition_id",
                "identifier must be positive",
            ));
        }
    }
    Ok(())
}

fn check_sheet_references(set: &SheetSet, sheet: &Sheet) -> SheetsResult<()> {
    if let Some(template_id) = sheet.template_id {
        if !set.templates.contains_key(&template_id) {
            return Err(missing("sheet_template", template_id));
        }
    }
    for viewport in &sheet.viewports {
        if !set.saved_views.contains_key(&viewport.saved_view_id) {
            return Err(missing("saved_view", viewport.saved_view_id));
        }
    }
    Ok(())
}

fn check_no_global_viewport_collision(
    set: &SheetSet,
    replaced_sheet: Option<SheetId>,
    incoming: &[SheetViewport],
) -> SheetsResult<()> {
    let incoming_ids: BTreeSet<_> = incoming.iter().map(|viewport| viewport.id).collect();
    for (sheet_id, sheet) in &set.sheets {
        if Some(*sheet_id) == replaced_sheet {
            continue;
        }
        if sheet
            .viewports
            .iter()
            .any(|viewport| incoming_ids.contains(&viewport.id))
        {
            return Err(invalid(
                "sheet.viewports",
                "viewport identifier is already used by another sheet",
            ));
        }
    }
    Ok(())
}

fn check_no_global_annotation_collision(
    set: &SheetSet,
    replaced_sheet: Option<SheetId>,
    incoming: &[PaperAnnotation],
) -> SheetsResult<()> {
    let incoming_ids: BTreeSet<_> = incoming.iter().map(PaperAnnotation::id).collect();
    for (sheet_id, sheet) in &set.sheets {
        if Some(*sheet_id) == replaced_sheet {
            continue;
        }
        if sheet
            .annotations
            .iter()
            .any(|annotation| incoming_ids.contains(&annotation.id()))
        {
            return Err(invalid(
                "sheet.annotations",
                "annotation identifier is already used by another sheet",
            ));
        }
    }
    Ok(())
}

fn preflight_command(set: &SheetSet, command: &SheetCommand, revision: u64) -> SheetsResult<()> {
    revision_preflight(set, revision)?;
    match command {
        SheetCommand::UpsertTemplate { template } => {
            validate_template(template)?;
            if !set.templates.contains_key(&template.id) && set.templates.len() >= MAX_TEMPLATES {
                return Err(SheetsError::ResourceLimit {
                    message: format!("template count exceeds the {MAX_TEMPLATES}-template limit"),
                });
            }
        }
        SheetCommand::UpsertSavedView { view } => {
            validate_saved_view(view)?;
            check_source(&view.source)?;
            if !set.saved_views.contains_key(&view.id) && set.saved_views.len() >= MAX_SAVED_VIEWS {
                return Err(SheetsError::ResourceLimit {
                    message: format!("saved view count exceeds the {MAX_SAVED_VIEWS}-view limit"),
                });
            }
        }
        SheetCommand::UpsertSheet { sheet } => {
            validate_sheet_input(sheet)?;
            check_sheet_references(set, sheet)?;
            if !set.sheets.contains_key(&sheet.id) && set.sheets.len() >= MAX_SHEETS {
                return Err(SheetsError::ResourceLimit {
                    message: format!("sheet count exceeds the {MAX_SHEETS}-sheet limit"),
                });
            }
            check_no_global_viewport_collision(set, Some(sheet.id), &sheet.viewports)?;
            check_no_global_annotation_collision(set, Some(sheet.id), &sheet.annotations)?;
            if let Some(previous) = set.sheets.get(&sheet.id) {
                for next_viewport in &sheet.viewports {
                    if let Some(previous_viewport) = previous
                        .viewports
                        .iter()
                        .find(|viewport| viewport.id == next_viewport.id)
                    {
                        if previous_viewport.scale_locked
                            && previous_viewport.scale_denominator
                                != next_viewport.scale_denominator
                        {
                            return Err(invalid(
                                "sheet.viewports.scale_denominator",
                                "unlock the existing viewport in a prior command before changing its scale",
                            ));
                        }
                    }
                }
            }
        }
        SheetCommand::UpsertViewport {
            sheet_id,
            viewport,
        } => {
            let sheet = set
                .sheets
                .get(sheet_id)
                .ok_or_else(|| missing("sheet", sheet_id))?;
            let [width_mm, height_mm] = sheet.paper.dimensions_mm();
            validate_viewport_input(viewport, width_mm, height_mm)?;
            if !set.saved_views.contains_key(&viewport.saved_view_id) {
                return Err(missing("saved_view", viewport.saved_view_id));
            }
            if sheet.viewports.len() >= MAX_VIEWPORTS_PER_SHEET
                && !sheet.viewports.iter().any(|existing| existing.id == viewport.id)
            {
                return Err(SheetsError::ResourceLimit {
                    message: format!(
                        "sheet viewports exceed the {MAX_VIEWPORTS_PER_SHEET}-entry limit"
                    ),
                });
            }
            if let Some(previous) = sheet
                .viewports
                .iter()
                .find(|existing| existing.id == viewport.id)
            {
                if previous.scale_locked && previous.scale_denominator != viewport.scale_denominator {
                    return Err(invalid(
                        "viewport.scale_denominator",
                        "unlock the existing viewport in a prior command before changing its scale",
                    ));
                }
            }
            check_no_global_viewport_collision(set, Some(*sheet_id), std::slice::from_ref(viewport))?;
        }
        SheetCommand::RemoveViewport {
            sheet_id,
            viewport_id,
        } => {
            let sheet = set
                .sheets
                .get(sheet_id)
                .ok_or_else(|| missing("sheet", sheet_id))?;
            if !sheet.viewports.iter().any(|viewport| viewport.id == *viewport_id) {
                return Err(missing("sheet_viewport", viewport_id));
            }
        }
        SheetCommand::UpsertAnnotation {
            sheet_id,
            annotation,
        } => {
            let sheet = set
                .sheets
                .get(sheet_id)
                .ok_or_else(|| missing("sheet", sheet_id))?;
            let [width_mm, height_mm] = sheet.paper.dimensions_mm();
            validate_annotation_input(annotation, width_mm, height_mm)?;
            if sheet.annotations.len() >= MAX_ANNOTATIONS_PER_SHEET
                && !sheet
                    .annotations
                    .iter()
                    .any(|existing| existing.id() == annotation.id())
            {
                return Err(SheetsError::ResourceLimit {
                    message: format!(
                        "sheet annotations exceed the {MAX_ANNOTATIONS_PER_SHEET}-entry limit"
                    ),
                });
            }
            check_no_global_annotation_collision(
                set,
                Some(*sheet_id),
                std::slice::from_ref(annotation),
            )?;
        }
        SheetCommand::RemoveAnnotation {
            sheet_id,
            annotation_id,
        } => {
            let sheet = set
                .sheets
                .get(sheet_id)
                .ok_or_else(|| missing("sheet", sheet_id))?;
            if !sheet
                .annotations
                .iter()
                .any(|annotation| annotation.id() == *annotation_id)
            {
                return Err(missing("paper_annotation", annotation_id));
            }
        }
        SheetCommand::RemoveSheet { sheet_id } => {
            if !set.sheets.contains_key(sheet_id) {
                return Err(missing("sheet", sheet_id));
            }
        }
        SheetCommand::RemoveSavedView { saved_view_id } => {
            if !set.saved_views.contains_key(saved_view_id) {
                return Err(missing("saved_view", saved_view_id));
            }
            if set.sheets.values().any(|sheet| {
                sheet
                    .viewports
                    .iter()
                    .any(|viewport| viewport.saved_view_id == *saved_view_id)
            }) {
                return Err(invalid(
                    "saved_view_id",
                    "cannot remove a saved view while a viewport references it",
                ));
            }
        }
        SheetCommand::RemoveTemplate { template_id } => {
            if !set.templates.contains_key(template_id) {
                return Err(missing("sheet_template", template_id));
            }
            if set
                .sheets
                .values()
                .any(|sheet| sheet.template_id == Some(*template_id))
            {
                return Err(invalid(
                    "template_id",
                    "cannot remove a template while a sheet references it",
                ));
            }
        }
    }
    Ok(())
}

/// Apply one leaf command to a private candidate and return it only after the
/// complete resulting value passes validation. Core owns operation allocation,
/// transactions, persistence and history.
pub fn apply_sheet_command(
    set: &SheetSet,
    command: &SheetCommand,
    revision: u64,
) -> SheetsResult<SheetSet> {
    crate::validate_sheet_set(set)?;
    preflight_command(set, command, revision)?;

    let mut candidate = set.clone();
    match command {
        SheetCommand::UpsertTemplate { template } => {
            let mut updated = template.clone();
            updated.revision = revision;
            candidate.templates.insert(updated.id, updated);
        }
        SheetCommand::UpsertSavedView { view } => {
            let mut updated = view.clone();
            updated.revision = revision;
            candidate.saved_views.insert(updated.id, updated);
        }
        SheetCommand::UpsertSheet { sheet } => {
            let mut updated = sheet.clone();
            updated.revision = revision;
            candidate.sheets.insert(updated.id, updated);
        }
        SheetCommand::UpsertViewport {
            sheet_id,
            viewport,
        } => {
            let sheet = candidate
                .sheets
                .get_mut(sheet_id)
                .ok_or_else(|| missing("sheet", sheet_id))?;
            if let Some(existing) = sheet
                .viewports
                .iter_mut()
                .find(|existing| existing.id == viewport.id)
            {
                *existing = viewport.clone();
            } else {
                sheet.viewports.push(viewport.clone());
            }
            sheet.revision = revision;
        }
        SheetCommand::RemoveViewport {
            sheet_id,
            viewport_id,
        } => {
            let sheet = candidate
                .sheets
                .get_mut(sheet_id)
                .ok_or_else(|| missing("sheet", sheet_id))?;
            sheet.viewports.retain(|viewport| viewport.id != *viewport_id);
            sheet.revision = revision;
        }
        SheetCommand::UpsertAnnotation {
            sheet_id,
            annotation,
        } => {
            let sheet = candidate
                .sheets
                .get_mut(sheet_id)
                .ok_or_else(|| missing("sheet", sheet_id))?;
            if let Some(existing) = sheet
                .annotations
                .iter_mut()
                .find(|existing| existing.id() == annotation.id())
            {
                *existing = annotation.clone();
            } else {
                sheet.annotations.push(annotation.clone());
            }
            sheet.revision = revision;
        }
        SheetCommand::RemoveAnnotation {
            sheet_id,
            annotation_id,
        } => {
            let sheet = candidate
                .sheets
                .get_mut(sheet_id)
                .ok_or_else(|| missing("sheet", sheet_id))?;
            sheet
                .annotations
                .retain(|annotation| annotation.id() != *annotation_id);
            sheet.revision = revision;
        }
        SheetCommand::RemoveSheet { sheet_id } => {
            candidate.sheets.remove(sheet_id);
        }
        SheetCommand::RemoveSavedView { saved_view_id } => {
            candidate.saved_views.remove(saved_view_id);
        }
        SheetCommand::RemoveTemplate { template_id } => {
            candidate.templates.remove(template_id);
        }
    }
    candidate.revision = revision;
    crate::validate_sheet_set(&candidate)?;
    Ok(candidate)
}

#[cfg(test)]
mod tests {
    use super::apply_sheet_command;
    use crate::model::*;
    use drafting_core::{DrawingId, Point2};

    fn valid_set() -> SheetSet {
        let saved_view_id = SavedViewId::new(20);
        let mut set = SheetSet::default();
        set.saved_views.insert(
            saved_view_id,
            SavedView {
                id: saved_view_id,
                name: "Plan".to_owned(),
                source: ViewSourceRef::DraftDrawing {
                    drawing_id: DrawingId::new(30),
                },
                revision: 1,
            },
        );
        let sheet_id = SheetId::new(10);
        set.sheets.insert(
            sheet_id,
            Sheet {
                id: sheet_id,
                name: "A3".to_owned(),
                paper: PaperFormat::default(),
                template_id: None,
                decoration: Default::default(),
                title_block: TitleBlockFields::default(),
                viewports: vec![SheetViewport {
                    id: SheetViewportId::new(40),
                    name: "Main".to_owned(),
                    caption: "Plan".to_owned(),
                    saved_view_id,
                    rect_mm: PaperRect {
                        x_mm: 20.0,
                        y_mm: 20.0,
                        width_mm: 200.0,
                        height_mm: 150.0,
                    },
                    model_center_m: Point2::new(0.0, 0.0),
                    scale_denominator: 50.0,
                    rotation_rad: 0.0,
                    hidden_layer_ids: Vec::new(),
                    scale_locked: true,
                    print_style: PrintStyle::default(),
                }],
                annotations: Vec::new(),
                revision: 1,
            },
        );
        set.revision = 1;
        set
    }

    #[test]
    fn failed_upsert_sheet_cannot_bypass_a_locked_scale_or_mutate_the_source() {
        let set = valid_set();
        let before = set.clone();
        let mut changed = set.sheets[&SheetId::new(10)].clone();
        changed.viewports[0].scale_denominator = 100.0;
        changed.viewports[0].scale_locked = false;

        let result = apply_sheet_command(
            &set,
            &SheetCommand::UpsertSheet { sheet: changed },
            2,
        );

        assert!(matches!(result, Err(SheetsError::InvalidInput { .. })));
        assert_eq!(set, before);
    }

    #[test]
    fn a_prior_unlock_command_allows_a_later_scale_change() {
        let set = valid_set();
        let sheet_id = SheetId::new(10);
        let mut unlocked = set.sheets[&sheet_id].viewports[0].clone();
        unlocked.scale_locked = false;
        let after_unlock = apply_sheet_command(
            &set,
            &SheetCommand::UpsertViewport {
                sheet_id,
                viewport: unlocked,
            },
            2,
        )
        .expect("unlock with the current scale");

        let mut changed = after_unlock.sheets[&sheet_id].clone();
        changed.viewports[0].scale_denominator = 100.0;
        let after_scale_change = apply_sheet_command(
            &after_unlock,
            &SheetCommand::UpsertSheet { sheet: changed },
            2,
        )
        .expect("scale change after an explicit prior unlock");

        assert_eq!(
            after_scale_change.sheets[&sheet_id].viewports[0].scale_denominator,
            100.0
        );
    }
}
