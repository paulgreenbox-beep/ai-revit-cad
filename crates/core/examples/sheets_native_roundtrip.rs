//! Independent-process Native8 fixture: run `create project.json output.pdf`,
//! then launch a new process with `open project.json reopened.pdf` and compare
//! the printed PDF/source hashes. Root owns execution and visual verification.
use ai_revit_core::*;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{env, fs::{self, OpenOptions}, io::Write, path::Path};

fn commit(document: &mut Document, name: &str, commands: Vec<Command>) -> Result<CommitReceipt, Box<dyn std::error::Error>> {
    let transaction = commands.into_iter().fold(document.begin_transaction(name, document.revision()), |transaction, command| transaction.with(command));
    Ok(document.commit(transaction)?)
}
fn make_drawing(document: &mut Document, name: &str, segments: &[[f64; 4]]) -> Result<(DrawingId, ViewDefinitionId), Box<dyn std::error::Error>> {
    let receipt = commit(document, &format!("create-{name}"), vec![Command::Draft(DraftCommand::CreateDrawing { name: name.into(), plane: DrawingPlane::default() })])?;
    let drawing_id = receipt.created_drawings[0];
    let layer_id = *document.drawing(drawing_id).ok_or("drawing missing")?.layers.keys().next().ok_or("layer missing")?;
    let commands = segments.iter().map(|line| Command::Draft(DraftCommand::CreateDraftEntity {
        drawing_id, layer_id, geometry: DraftGeometry::Line { start: DraftPoint2::new(line[0], line[1]), end: DraftPoint2::new(line[2], line[3]) }, style: DraftStyle::default(),
    })).collect();
    commit(document, &format!("geometry-{name}"), commands)?;
    commit(document, &format!("definition-{name}"), vec![Command::Draft(DraftCommand::CreateViewDefinition { drawing_id, name: name.into(), source: DraftSourceReference::default() })])?;
    let definition = document.view_definitions().values().find(|view| view.drawing_id == drawing_id).ok_or("view definition missing")?.id;
    Ok((drawing_id, definition))
}
fn fixture(multipage: bool) -> Result<Document, Box<dyn std::error::Error>> {
    let mut document = Document::new("SYNTHETIC frame drawing sheets")?;
    // These are explicit model-space analytic fixtures, not a calculated
    // structural model, engineering drawing or copy stored inside a viewport.
    let plan = make_drawing(&mut document, "Frame plan", &[
        [-6.,-5.,6.,-5.],[6.,-5.,6.,5.],[6.,5.,-6.,5.],[-6.,5.,-6.,-5.],
        [-6.,0.,6.,0.],[0.,-5.,0.,5.],[-6.,-5.,0.,0.],[0.,0.,6.,-5.],
    ])?;
    let section = make_drawing(&mut document, "Frame section", &[
        [-5.,0.,-5.,7.],[0.,0.,0.,7.],[5.,0.,5.,4.2],
        [-5.,7.,-2.5,8.5],[-2.5,8.5,0.,7.],[0.,4.2,2.5,4.8],[2.5,4.8,5.,4.2],
        [-5.,0.,0.,7.],[0.,0.,5.,4.2],[-5.,0.,5.,0.],
    ])?;
    let start = document.next_sheet_operation_id();
    let plan_view = SavedViewId::new(start);
    let section_view = SavedViewId::new(start + 1);
    let commands = [(plan_view, "Plan", plan), (section_view, "Section", section)].into_iter().map(|(id, name, (drawing_id, definition_id))| Command::Sheets(SheetCommand::UpsertSavedView { view: SavedView {
        id, name: name.into(), source: ViewSourceRef::DraftViewDefinition { drawing_id, view_definition_id: definition_id.get() }, revision: 0,
    } })).collect();
    commit(&mut document, "save-two-existing-views", commands)?;
    let template_id = document.next_sheet_template_id();
    commit(&mut document, "paper-template", vec![Command::Sheets(SheetCommand::UpsertTemplate { template: SheetTemplate {
        id: template_id, name: "Synthetic A3 border".into(), border: Some(SheetBorder { margins: PaperMargins::default(), style: PrintStyle::default() }),
        title_block_rect_mm: Some(PaperRect { x_mm: 215., y_mm: 5., width_mm: 200., height_mm: 35. }), revision: 0,
    } })])?;
    let sheet_id = document.next_sheet_id();
    commit(&mut document, "paper-sheet", vec![Command::Sheets(SheetCommand::UpsertSheet { sheet: Sheet {
        id: sheet_id, name: "KM-01".into(), paper: PaperFormat::default(), template_id: Some(template_id),
        decoration: Default::default(),
        title_block: TitleBlockFields { project_name: "SYNTHETIC STEEL FRAME".into(), sheet_number: "KM-01".into(), sheet_title: "Plan / section".into(), date: "2026-10-27".into(), revision: "A".into(), drawn_by: "AI Revit CAD fixture".into() },
        viewports: vec![], annotations: vec![], revision: 0,
    } })])?;
    let start = document.next_sheet_operation_id();
    let viewport = |id, view, name: &str, rect, center, scale| SheetViewport {
        id: SheetViewportId::new(id), name: name.into(), caption: name.into(), saved_view_id: view, rect_mm: rect,
        model_center_m: center, scale_denominator: scale, rotation_rad: 0.0, hidden_layer_ids: vec![], scale_locked: false, print_style: PrintStyle::default(),
    };
    commit(&mut document, "two-viewports-one-revision", vec![
        Command::Sheets(SheetCommand::UpsertViewport { sheet_id, viewport: viewport(start, plan_view, "Frame plan 1:100", PaperRect { x_mm: 25., y_mm: 65., width_mm: 165., height_mm: 210. }, DraftPoint2::new(0.,0.), 100.) }),
        Command::Sheets(SheetCommand::UpsertViewport { sheet_id, viewport: viewport(start + 1, section_view, "Frame section 1:50", PaperRect { x_mm: 200., y_mm: 65., width_mm: 210., height_mm: 210. }, DraftPoint2::new(0.,4.25), 50.) }),
    ])?;
    if multipage {
        let second=document.next_sheet_id();
        commit(&mut document,"a4-reference-sheet",vec![Command::Sheets(SheetCommand::UpsertSheet{sheet:Sheet{
            id:second,name:"REFERENCE-02".into(),paper:PaperFormat::Iso{size:IsoPaperSize::A4,orientation:PaperOrientation::Portrait},
            template_id:None,decoration:Default::default(),title_block:TitleBlockFields::default(),viewports:vec![],annotations:vec![],revision:0,
        }})])?;
        let next=document.next_sheet_operation_id();
        commit(&mut document,"a4-same-model-reference",vec![Command::Sheets(SheetCommand::UpsertViewport{
            sheet_id:second,viewport:viewport(next,plan_view,"Same model 1:100",PaperRect{x_mm:10.,y_mm:60.,width_mm:190.,height_mm:200.},DraftPoint2::new(0.,0.),100.)
        })])?;
        let id=document.next_paper_annotation_id();
        commit(&mut document,"a4-paper-label",vec![Command::Sheets(SheetCommand::UpsertAnnotation{sheet_id:second,
            annotation:PaperAnnotation::Text{id,origin_mm:DraftPoint2::new(10.,280.),text:"MODEL REFERENCE - SAME SOURCE".into(),height_mm:3.,rotation_rad:0.,color_rgb:[0.,0.,0.]}
        })])?;
    }
    Ok(document)
}
fn main() {
    if let Err(error) = run() { eprintln!("{error}"); std::process::exit(1); }
}
fn run() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = env::args_os().collect();
    if args.len() != 4 { return Err("usage: sheets_native_roundtrip create|create-multi|open <native.json> <new.pdf>".into()); }
    let action = args[1].to_str().ok_or("non-Unicode action")?;
    let native_path = Path::new(&args[2]);
    let pdf_path = Path::new(&args[3]);
    if pdf_path.exists() { return Err("PDF output exists; preserve it and choose a new path".into()); }
    let mut document = match action {
        "create" | "create-multi" => {
            if native_path.exists() { return Err("native output exists; preserve it and choose a new path".into()); }
            let document = fixture(action=="create-multi")?;
            document.save(native_path)?;
            document
        }
        "open" => Document::open(native_path)?,
        _ => return Err("unknown action; use create, create-multi or open".into()),
    };
    let before = document.to_json_string()?;
    let export = document.export_sheets_pdf(&PdfOptions::default())?;
    let after = document.to_json_string()?;
    if before != after { return Err("print changed the authoritative document".into()); }
    let sheet_id = *document.sheet_state().sheets.keys().next().ok_or("sheet missing")?;
    let original_viewport = document.sheet_state().sheets[&sheet_id].viewports[0].clone();
    let mut moved = original_viewport.clone();
    moved.rect_mm.x_mm += 2.;
    commit(&mut document, "independent-process-move", vec![Command::Sheets(SheetCommand::UpsertViewport { sheet_id, viewport: moved })])?;
    document.undo()?.ok_or("undo unavailable")?;
    if document.sheet_state().sheets[&sheet_id].viewports[0] != original_viewport { return Err("viewport undo changed scale or source".into()); }
    let mut output = OpenOptions::new().write(true).create_new(true).open(pdf_path)?;
    output.write_all(&export.bytes)?;
    output.sync_all()?;
    println!("{}", json!({
        "action":action,"process_id":std::process::id(),"document_uuid":document.document_uuid,
        "opened_revision":serde_json::from_str::<serde_json::Value>(&before)?["document"]["revision"],
        "native_sha256":format!("{:x}",Sha256::digest(fs::read(native_path)?)),
        "pdf_sha256":export.pdf_sha256,"page_count":export.page_count,"status":export.status,
        "sheet_set_fingerprint":export.sheet_set_fingerprint,"source_bindings":export.source_bindings,
        "sheet_count":document.sheet_state().sheets.len(),"drawing_count":document.drawings().len(),
        "model_entity_count":document.drawings().values().map(|drawing|drawing.entities.len()).sum::<usize>(),
        "read_only_export":before==after,"viewport_undo_verified":true,"native_gui_acceptance":"NOT_TESTED",
        "engineering_acceptance":"NOT_TESTED","fixture":"explicit synthetic model-space drafting geometry"
        ,"structural_configurator_link":"NOT_IMPLEMENTED_MANUALLY_AUTHORED_FIXTURE","plan_dimensions_m":[10.0,12.0],
        "section_heights_m":{"a_eave":7.0,"a_ridge":8.5,"b_eave":4.2,"b_ridge":4.8}
    }));
    Ok(())
}
