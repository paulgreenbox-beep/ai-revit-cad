use crate::*;
use drawing_sheets::PaperPrimitiveGeometry;

fn commit(document: &mut Document, key: &str, commands: Vec<Command>) -> CommitReceipt {
    let transaction = commands.into_iter().fold(document.begin_transaction(key, document.revision()), |transaction, command| transaction.with(command));
    document.commit(transaction).unwrap()
}
fn sheet_command(document: &mut Document, key: &str, command: SheetCommand) -> CommitReceipt {
    commit(document, key, vec![Command::Sheets(command)])
}
fn fixture() -> (Document, SheetId, DrawingId, ViewDefinitionId, DraftEntityId) {
    let mut document = Document::new("Synthetic drawing sheets").unwrap();
    let receipt = commit(&mut document, "drawing", vec![Command::Draft(DraftCommand::CreateDrawing { name: "Model geometry".into(), plane: DrawingPlane::default() })]);
    let drawing_id = receipt.created_drawings[0];
    let layer_id = *document.drawing(drawing_id).unwrap().layers.keys().next().unwrap();
    let receipt = commit(&mut document, "model-line", vec![Command::Draft(DraftCommand::CreateDraftEntity { drawing_id, layer_id, geometry: DraftGeometry::Line { start: DraftPoint2::new(-5.0, 0.0), end: DraftPoint2::new(5.0, 0.0) }, style: DraftStyle::default() })]);
    let entity_id = receipt.created_draft_entities[0];
    commit(&mut document, "reference", vec![Command::Draft(DraftCommand::CreateViewDefinition { drawing_id, name: "Existing view definition".into(), source: DraftSourceReference::default() })]);
    let definition_id = *document.view_definitions().keys().next().unwrap();
    let first = document.next_sheet_operation_id();
    let plan = SavedViewId::new(first);
    let detail = SavedViewId::new(first + 1);
    commit(&mut document, "two-saved-views", vec![
        Command::Sheets(SheetCommand::UpsertSavedView { view: SavedView { id: plan, name: "Plan".into(), source: ViewSourceRef::DraftDrawing { drawing_id }, revision: 0 } }),
        Command::Sheets(SheetCommand::UpsertSavedView { view: SavedView { id: detail, name: "Definition".into(), source: ViewSourceRef::DraftViewDefinition { drawing_id, view_definition_id: definition_id.get() }, revision: 0 } }),
    ]);
    let sheet_id = document.next_sheet_id();
    sheet_command(&mut document, "a3-sheet", SheetCommand::UpsertSheet { sheet: Sheet { id: sheet_id, name: "A3-01".into(), paper: PaperFormat::default(), template_id: None, decoration: Default::default(), title_block: TitleBlockFields { sheet_number: "A3-01".into(), project_name: "Synthetic fixture".into(), ..TitleBlockFields::default() }, viewports: vec![], annotations: vec![], revision: 0 } });
    let first = document.next_sheet_operation_id();
    let viewport = |id, saved_view_id, x_mm, scale| SheetViewport {
        id: SheetViewportId::new(id), name: format!("View 1:{scale}"), caption: String::new(), saved_view_id,
        rect_mm: PaperRect { x_mm, y_mm: 60.0, width_mm: if scale == 50.0 { 200.0 } else { 180.0 }, height_mm: 170.0 },
        model_center_m: DraftPoint2::new(0.0, 0.0), scale_denominator: scale,
        rotation_rad: 0.0, hidden_layer_ids: vec![], scale_locked: false, print_style: PrintStyle::default(),
    };
    commit(&mut document, "two-viewports", vec![
        Command::Sheets(SheetCommand::UpsertViewport { sheet_id, viewport: viewport(first, plan, 20.0, 100.0) }),
        Command::Sheets(SheetCommand::UpsertViewport { sheet_id, viewport: viewport(first + 1, detail, 210.0, 50.0) }),
    ]);
    (document, sheet_id, drawing_id, definition_id, entity_id)
}

#[test]
fn sheets_common_history_preserves_scale_geometry_and_reference_identity() {
    let (mut document, sheet_id, drawing, definition, _) = fixture();
    let original = document.sheet_state().sheets[&sheet_id].viewports[0].clone();
    let model = document.drawing(drawing).unwrap().clone();
    let mut moved = original.clone();
    moved.rect_mm.x_mm += 3.0;
    moved.rect_mm.width_mm -= 10.0;
    let old_revision = document.revision();
    let receipt = sheet_command(&mut document, "move-frame", SheetCommand::UpsertViewport { sheet_id, viewport: moved.clone() });
    assert_eq!(receipt.delta.sheets.created_sheets, vec![]);
    assert!(receipt.affected_objects.contains(&ProjectObjectRef::SheetViewport { viewport_id: moved.id }));
    assert_eq!(document.drawing(drawing), Some(&model));
    assert_eq!(moved.scale_denominator, original.scale_denominator);
    assert_eq!(document.view_definition(definition).unwrap().drawing_id, drawing);
    document.undo().unwrap().unwrap();
    assert_eq!(document.sheet_state().sheets[&sheet_id].viewports[0], original);
    document.redo().unwrap().unwrap();
    assert_eq!(document.sheet_state().sheets[&sheet_id].viewports[0], moved);
    let replay = document.replay_revision(old_revision).unwrap();
    assert_eq!(replay.sheet_state().sheets[&sheet_id].viewports[0], original);
    let reopened = Document::from_json_str(&document.to_json_string().unwrap()).unwrap();
    assert_eq!(reopened.sheet_state(), document.sheet_state());
    assert_eq!(reopened.history_diff(0, reopened.revision()).unwrap().sheets.created_sheets, vec![sheet_id]);
}

#[test]
fn sheets_native8_exact_features_and_retained_only_history_reject_downgrades_and_forgery() {
    let (mut document, sheet_id, _, _, _) = fixture();
    sheet_command(&mut document, "remove-sheet", SheetCommand::RemoveSheet { sheet_id });
    for _ in 0..4 { document.undo().unwrap().unwrap(); }
    assert_eq!(document.sheet_state(), &SheetSet::default(), "only retained history owns the sheet feature");
    let native = document.to_json_string().unwrap();
    let original: serde_json::Value = serde_json::from_str(&native).unwrap();
    assert_eq!(original["format_version"], 8);
    assert_eq!(original["required_features"].as_array().unwrap().last().unwrap(), SHEETS_FEATURE);
    for alteration in 0..4 {
        let mut changed = original.clone();
        match alteration {
            0 => { changed["required_features"].as_array_mut().unwrap().pop(); }
            1 => { changed["format_version"] = 7.into(); changed["document"]["format_version"] = 7.into(); changed["required_features"].as_array_mut().unwrap().pop(); }
            2 => { changed["document"]["sheets"]["unexpected_authority"] = true.into(); }
            _ => { changed["document"]["sheets"]["content_fingerprint"] = "0".repeat(64).into(); }
        }
        assert!(Document::from_json_str(&changed.to_string()).is_err(), "forged Native8 alteration {alteration}");
    }
    Document::from_json_str(&native).unwrap();
    let old = Document::new("Native2 remains Native2").unwrap().to_json_string().unwrap();
    let value: serde_json::Value = serde_json::from_str(&old).unwrap();
    assert_eq!(value["format_version"], 2);
    assert!(value["document"].get("sheets").is_none());
}

#[test]
fn sheets_native_history_rejects_forged_original_requests_and_incomplete_delta_summaries() {
    let (document, _, _, _, _) = fixture();
    let original: serde_json::Value = serde_json::from_str(&document.to_json_string().unwrap()).unwrap();
    let mut forged = original.clone();
    let stored = &mut forged["document"]["command_receipts"]["two-viewports"];
    stored["recorded_commands"][0]["sheets"]["viewport"]["rect_mm"]["x_mm"] = 27.0.into();
    stored["payload_json"] = serde_json::to_string(&stored["recorded_commands"]).unwrap().into();
    assert!(Document::from_json_str(&forged.to_string()).is_err(), "retry bytes and their claimed original cannot overrule the independent effect journal");
    let mut forged = original;
    let revision = document.revision().to_string();
    forged["document"]["revision_states"][&revision]["delta"]["summary"]["sheets"]["affected_objects"] = serde_json::json!([]);
    assert!(Document::from_json_str(&forged.to_string()).is_err(), "sheet summary must match canonical semantic replay");
}

#[test]
fn sheets_reject_forged_creation_ids_foreign_layers_and_final_dangling_links_atomically() {
    let (mut document, sheet_id, _, _, _) = fixture();
    let before = document.to_json_string().unwrap();
    let mut foreign = document.sheet_state().sheets[&sheet_id].viewports[0].clone();
    foreign.id = SheetViewportId::new(1);
    let transaction = document.begin_transaction("forged-id", document.revision()).with(Command::Sheets(SheetCommand::UpsertViewport { sheet_id, viewport: foreign }));
    assert!(document.commit(transaction).is_err());
    let mut foreign = document.sheet_state().sheets[&sheet_id].viewports[0].clone();
    foreign.hidden_layer_ids = vec![DraftLayerId::new(999_999)];
    let transaction = document.begin_transaction("foreign-layer", document.revision()).with(Command::Sheets(SheetCommand::UpsertViewport { sheet_id, viewport: foreign }));
    assert!(document.commit(transaction).is_err());
    let first = document.next_sheet_operation_id();
    let transaction = document.begin_transaction("dangling-view", document.revision()).with(Command::Sheets(SheetCommand::UpsertSavedView { view: SavedView { id: SavedViewId::new(first), name: "Absent source".into(), source: ViewSourceRef::DraftDrawing { drawing_id: DrawingId::new(999_999) }, revision: 0 } }));
    assert!(document.commit(transaction).is_err());
    assert_eq!(document.to_json_string().unwrap(), before);
}

#[test]
fn sheets_source_edits_change_fingerprint_without_paper_copies_and_pdf_is_read_only() {
    let (mut document, sheet_id, drawing_id, _, entity_id) = fixture();
    let paper = document.sheet_state().clone();
    let compiled = document.compile_sheets().unwrap();
    assert_eq!(compiled.pages[0].paper_width_mm, 420.0);
    assert_eq!(compiled.pages[0].paper_height_mm, 297.0);
    let print_lengths: Vec<_> = compiled.pages[0].primitives.iter().filter_map(|primitive| match &primitive.geometry {
        PaperPrimitiveGeometry::Line { start_mm, end_mm } if primitive.clip_mm.is_some() => Some(start_mm.distance(*end_mm)),
        _ => None,
    }).collect();
    // Independent scale check: the 10m line fits these deliberately sized
    // viewports at 100mm and 200mm. Partial clipping has separate leaf tests.
    assert!(print_lengths.iter().any(|value| (*value - 100.0).abs() < 1e-9));
    assert!(print_lengths.iter().any(|value| (*value - 200.0).abs() < 1e-9));
    commit(&mut document, "change-model", vec![Command::Draft(DraftCommand::UpdateDraftEntity { drawing_id, entity_id, geometry: DraftGeometry::Line { start: DraftPoint2::new(-3.0, 0.0), end: DraftPoint2::new(3.0, 0.0) } })]);
    let updated = document.compile_sheets().unwrap();
    assert_ne!(compiled.source_bindings[0].source_fingerprint, updated.source_bindings[0].source_fingerprint);
    assert_eq!(document.sheet_state(), &paper);
    assert_eq!(document.sheet_state().sheets[&sheet_id].viewports.len(), 2);
    assert_eq!(document.drawing(drawing_id).unwrap().entities.len(), 1);
    let before = document.to_json_string().unwrap();
    let first = document.export_sheets_pdf(&PdfOptions::default()).unwrap();
    let second = document.export_sheets_pdf(&PdfOptions::default()).unwrap();
    assert_eq!(first.status, ExportStatus::Complete);
    assert_eq!(first.bytes, second.bytes);
    assert_eq!(document.to_json_string().unwrap(), before);
}

#[test]
fn sheets_missing_bim_sources_survive_deletion_history_open_and_warn_without_recalculation() {
    let (mut document, sheet_id, _, definition, _) = fixture();
    let receipt = commit(&mut document, "bim-wall", vec![Command::CreateElement { name: "Reference wall".into(), class_id: BUILTIN_WALL_CLASS_ID.into(), kind: ElementKind::Wall(WallSpec { start: Point2::new(0.0, 0.0), end: Point2::new(5.0, 0.0), base_elevation_m: 0.0, height_m: 3.0, thickness_m: 0.2 }), properties: BTreeMap::new() }]);
    let element = receipt.created_elements[0];
    commit(&mut document, "view-reference", vec![Command::Draft(DraftCommand::UpdateViewDefinition { view_definition_id: definition, name: None, source: Some(DraftSourceReference { element_ids: vec![element], ..DraftSourceReference::default() }) })]);
    let before_atomic = document.to_json_string().unwrap();
    let mut renamed = document.sheet_state().sheets[&sheet_id].clone();
    renamed.name = "Atomic new sheet edit".into();
    let transaction = document.begin_transaction("sheet-and-source-delete", document.revision())
        .with(Command::Sheets(SheetCommand::UpsertSheet { sheet: renamed }))
        .with(Command::DeleteElement { element_id: element });
    assert!(document.commit(transaction).is_err(), "a new sheet edit must resolve against its final atomic successor");
    assert_eq!(document.to_json_string().unwrap(), before_atomic);
    commit(&mut document, "delete-model-source", vec![Command::DeleteElement { element_id: element }]);
    let paper = document.sheet_state().clone();
    assert!(document.compile_sheets().unwrap().losses.iter().any(|loss| loss.code == "missing_bim_source"));
    assert!(document.export_sheets_pdf(&PdfOptions::default()).is_err());
    let partial = document.export_sheets_pdf(&PdfOptions { allow_lossy: true }).unwrap();
    assert_eq!(partial.status, ExportStatus::Partial);
    let native = document.to_json_string().unwrap();
    let reopened = Document::from_json_str(&native).unwrap();
    assert_eq!(reopened.sheet_state(), &paper);
    assert!(reopened.compile_sheets().unwrap().losses.iter().any(|loss| loss.code == "missing_bim_source"));
    let mut changed = document.sheet_state().sheets[&sheet_id].clone();
    changed.name = "Changed stale-source sheet".into();
    let transaction = document.begin_transaction("edit-stale-sheet", document.revision()).with(Command::Sheets(SheetCommand::UpsertSheet { sheet: changed }));
    assert!(document.commit(transaction).is_err());
    assert_eq!(document.to_json_string().unwrap(), native);
}
