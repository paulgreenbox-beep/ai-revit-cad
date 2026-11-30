//! Session-local literal table exchange through Makepad's native app port.
use crate::{App, Cx, Event};
use ai_cad_core::{Command, Document};
use drawing_sheets::{PaperAnnotation, PaperAnnotationId, SheetCommand, SheetId, to_excel_tsv};
use makepad_ai_services::port::{AiServicePort, PortEvent};
use makepad_ai_services::wire::{Risk, ServiceManifest, ToolDef, ToolResult};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::ffi::OsStr;

const MAX_REQUEST_BYTES: usize = 128 * 1024;
const FORMAT: &str = "table-grid";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Cell {
    Text { text: String },
    Empty,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Grid {
    format: String,
    version: u8,
    rows: usize,
    cols: usize,
    cells: Vec<Vec<Cell>>,
}

impl Grid {
    fn from_model(cells: &[Vec<String>]) -> Result<Self, &'static str> {
        to_excel_tsv(cells).map_err(|_| "GRID_LIMIT_OR_INVALID_TEXT")?;
        Ok(Self {
            format: FORMAT.into(),
            version: 1,
            rows: cells.len(),
            cols: cells.first().ok_or("EMPTY_GRID")?.len(),
            cells: cells
                .iter()
                .map(|row| {
                    row.iter()
                        .map(|cell| {
                            if cell.is_empty() {
                                Cell::Empty
                            } else {
                                Cell::Text { text: cell.clone() }
                            }
                        })
                        .collect()
                })
                .collect(),
        })
    }

    fn into_model(self) -> Result<Vec<Vec<String>>, &'static str> {
        if self.format != FORMAT
            || self.version != 1
            || self.rows != self.cells.len()
            || self.cells.iter().any(|row| row.len() != self.cols)
        {
            return Err("INVALID_GRID_SHAPE_OR_VERSION");
        }
        let cells = self
            .cells
            .into_iter()
            .map(|row| {
                row.into_iter()
                    .map(|cell| match cell {
                        Cell::Text { text } if !text.is_empty() && !text.contains('\0') => Ok(text),
                        Cell::Text { .. } => Err("INVALID_TEXT_CELL"),
                        Cell::Empty => Ok(String::new()),
                    })
                    .collect::<Result<Vec<_>, _>>()
            })
            .collect::<Result<Vec<_>, _>>()?;
        to_excel_tsv(&cells).map_err(|_| "GRID_LIMIT_OR_INVALID_TEXT")?;
        Ok(cells)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct TableBinding {
    document_uuid: String,
    document_generation: u64,
    revision: u64,
    sheet_id: u64,
    table_id: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TableSelection {
    sheet_id: u64,
    table_id: u64,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Source {
    Bound(TableBinding),
    Selection(TableSelection),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadRequest {
    source: Option<Source>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PasteRequest {
    fragment: Grid,
    target: TableBinding,
    operation_id: String,
}

fn annotation(document: &Document, sheet: u64, table: u64) -> Option<&PaperAnnotation> {
    document.sheet_state().sheets.get(&SheetId::new(sheet))?.annotations.iter().find(|item| {
        matches!(item, PaperAnnotation::Table { id, .. } if *id == PaperAnnotationId::new(table))
    })
}

fn table_cells(table: &PaperAnnotation) -> &[Vec<String>] {
    match table {
        PaperAnnotation::Table { cells, .. } => cells,
        _ => unreachable!("table lookup accepts only table annotations"),
    }
}

fn manifest() -> ServiceManifest {
    let read = r#"{"type":"object","properties":{"source":{"type":"object"}},"additionalProperties":false}"#;
    ServiceManifest::new("cad", "AI CAD", "Read or write literal cells of an owned drawing sheet table.")
        .with_tool(ToolDef::new("table_grid_binding", "Read the actual native table grid and its current Document binding.", read, Risk::Read))
        .with_tool(ToolDef::new("export_table_grid", "Export one bound native table as a literal tabular fragment.", read, Risk::Read))
        .with_tool(ToolDef::new("paste_table_grid", "Replace the literal cells of one explicitly bound native table.",
            r#"{"type":"object","required":["fragment","target","operation_id"],"properties":{"fragment":{"type":"object"},"target":{"type":"object"},"operation_id":{"type":"string"}},"additionalProperties":false}"#,
            Risk::Act))
}

impl App {
    pub(super) fn open_mss_table_grid(&mut self, cx: &mut Cx) {
        if self.mss_picker_enabled()
            && std::env::var_os("MSS_TABLE_GRID_PILOT").as_deref() == Some(OsStr::new("1"))
            && std::env::var_os("MAKEPAD_HIDE_WINDOWS").as_deref() == Some(OsStr::new("1"))
        {
            self.mss_table_grid_port = AiServicePort::open(cx, manifest());
        }
    }

    pub(super) fn drain_mss_table_grid(&mut self, cx: &mut Cx, event: &Event) {
        let Some(port) = self.mss_table_grid_port.as_mut() else {
            return;
        };
        let events = port.handle_event(cx, event);
        for event in events {
            let PortEvent::Call(call) = event else {
                continue;
            };
            let result = if call.args.len() > MAX_REQUEST_BYTES {
                Err("REQUEST_TOO_LARGE")
            } else {
                match call.tool.as_str() {
                    "table_grid_binding" => self.read_mss_table_grid(cx, &call.args, true),
                    "export_table_grid" => self.read_mss_table_grid(cx, &call.args, false),
                    "paste_table_grid" => self.paste_mss_table_grid(cx, &call.args),
                    _ => Err("INVALID_TRANSFER_CALL"),
                }
            };
            let payload = result.unwrap_or_else(|code| json!({"status":"refused","code":code}));
            if let Some(port) = &self.mss_table_grid_port {
                port.reply(ToolResult::ok(call.call_id, payload.to_string(), ""));
            }
        }
    }

    fn mss_binding(&self, document: &Document, sheet_id: u64, table_id: u64) -> TableBinding {
        TableBinding {
            document_uuid: document.document_uuid.to_string(),
            document_generation: self.api_document_generation,
            revision: document.revision(),
            sheet_id,
            table_id,
        }
    }

    fn mss_dwg_binding(&self) -> Option<TableBinding> {
        if !self.sheets_mss_dwg_grid_ready() { return None; }
        let grid = self.drawing_sheets_ui.mss_dwg_grid.as_ref()?;
        let (sheet_id, table_id) = grid.ids()?;
        let document_uuid = self.document.as_ref()?.document_uuid.to_string();
        Some(TableBinding { document_uuid, document_generation: grid.epoch, revision: grid.revision, sheet_id, table_id })
    }

    fn choose_mss_table(&self, document: &Document) -> Option<(u64, u64)> {
        let ui = &self.drawing_sheets_ui;
        if let (Some(sheet), Some(table)) = (ui.selected_sheet, ui.selected_table) {
            if annotation(document, sheet.get(), table.get()).is_some() {
                return Some((sheet.get(), table.get()));
            }
        }
        let mut tables = document.sheet_state().sheets.values().flat_map(|sheet| {
            sheet.annotations.iter().filter_map(move |item| match item {
                PaperAnnotation::Table { id, .. } => Some((sheet.id.get(), id.get())),
                _ => None,
            })
        });
        let first = tables.next()?;
        tables.next().is_none().then_some(first)
    }

    fn read_mss_table_grid(
        &self,
        cx: &Cx,
        input: &str,
        read_state: bool,
    ) -> Result<Value, &'static str> {
        let request: ReadRequest =
            serde_json::from_str(input).map_err(|_| "INVALID_TRANSFER_CALL")?;
        let document = self.document.as_ref().ok_or("NO_DOCUMENT")?;
        if self.mss_dwg_picker() {
            if !read_state && !matches!(request.source.as_ref(), Some(Source::Bound(_))) {
                return Err("EXACT_DWG_SOURCE_BINDING_REQUIRED");
            }
            let binding = self.mss_dwg_binding();
            let grid = binding.as_ref().and(self.drawing_sheets_ui.mss_dwg_grid.as_ref());
            if let Some(ref source) = request.source {
                let bound = binding.as_ref().ok_or("SELECT_NATIVE_DWG_TABLE")?;
                let matches = match source {
                    Source::Bound(value) => value == bound,
                    Source::Selection(value) => value.sheet_id == bound.sheet_id && value.table_id == bound.table_id,
                };
                if !matches { return Err("STALE_BINDING"); }
            }
            let fragment = grid.map(|grid| Grid::from_model(&grid.cells)).transpose()?;
            if read_state {
                let mut state = json!({"status":"ready","binding":binding,"fragment":fragment,
                    "open_path":self.drawing_sheets_ui.mss_dwg_source.as_ref().map(|path| path.to_string_lossy()),
                    "source_sha256":grid.map(|grid| grid.sheet.sha256.as_str()),
                    "space_handle":grid.map(|grid| grid.sheet.space_handle.as_str()),"table_handle":grid.map(|grid| grid.table.as_str()),
                    "pending_dialog":self.mss_picker.pending_status(),"last_dialog_status":self.mss_picker.last_status()});
                if self.sheets_native_anchor_open() {
                    state["anchor_dwg"] = self.sheets_native_anchor_readback(cx);
                }
                return Ok(state);
            }
            return Ok(json!({"status":"exported","source":binding.ok_or("SELECT_NATIVE_DWG_TABLE")?,"fragment":fragment}));
        }
        let selection = match request.source {
            Some(Source::Bound(bound)) => {
                if bound != self.mss_binding(document, bound.sheet_id, bound.table_id) {
                    return Err("STALE_BINDING");
                }
                Some((bound.sheet_id, bound.table_id))
            }
            Some(Source::Selection(selection)) => Some((selection.sheet_id, selection.table_id)),
            None => self.choose_mss_table(document),
        };
        let Some((sheet, table)) = selection else {
            if !read_state {
                return Err("SELECT_NATIVE_TABLE");
            }
            return Ok(
                json!({"status":"ready","binding":null,"fragment":null,"open_path":self.path_text(cx),
                "document_uuid":document.document_uuid.to_string(),"revision":document.revision(),
                "document_generation":self.api_document_generation,
                "pending_dialog":self.mss_picker.pending_status(),"last_dialog_status":self.mss_picker.last_status()}),
            );
        };
        let model = annotation(document, sheet, table).ok_or("TABLE_NOT_FOUND")?;
        let fragment = Grid::from_model(table_cells(model))?;
        let binding = self.mss_binding(document, sheet, table);
        if read_state {
            Ok(
                json!({"status":"ready","binding":binding,"fragment":fragment,"open_path":self.path_text(cx),
                "document_uuid":document.document_uuid.to_string(),"revision":document.revision(),
                "document_generation":self.api_document_generation,
                "pending_dialog":self.mss_picker.pending_status(),"last_dialog_status":self.mss_picker.last_status()}),
            )
        } else {
            Ok(json!({"status":"exported","fragment":fragment,"source":binding}))
        }
    }

    fn paste_mss_table_grid(&mut self, cx: &mut Cx, input: &str) -> Result<Value, &'static str> {
        let PasteRequest {
            fragment,
            target,
            operation_id,
        } = serde_json::from_str(input).map_err(|_| "INVALID_TRANSFER_CALL")?;
        if operation_id.is_empty()
            || operation_id.len() > 128
            || !operation_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        {
            return Err("INVALID_OPERATION_ID");
        }
        let cells = fragment.into_model()?;
        if self.mss_dwg_picker() {
            if self.mss_dwg_binding().as_ref() != Some(&target) { return Err("STALE_BINDING"); }
            if self.mss_picker.operation_pending() { return Err("DWG_OPERATION_PENDING"); }
            let grid = self.drawing_sheets_ui.mss_dwg_grid.as_mut().ok_or("SELECT_NATIVE_DWG_TABLE")?;
            let (rows, cols) = (cells.len(), cells.first().ok_or("EMPTY_GRID")?.len());
            grid.replace(cells, operation_id)?;
            let revision = grid.revision;
            self.sheets_refresh_mss_dwg_cells(cx);
            return Ok(json!({"status":"applied","model_match":true,"rows":rows,"cols":cols,"revision":revision}));
        }
        let document = self.document.as_ref().ok_or("NO_DOCUMENT")?;
        if target != self.mss_binding(document, target.sheet_id, target.table_id) {
            return Err("STALE_BINDING");
        }
        let old =
            annotation(document, target.sheet_id, target.table_id).ok_or("TABLE_NOT_FOUND")?;
        let PaperAnnotation::Table {
            id,
            origin_mm,
            column_widths_mm,
            row_heights_mm,
            text_height_mm,
            style,
            ..
        } = old
        else {
            return Err("TABLE_NOT_FOUND");
        };
        if cells.len() != row_heights_mm.len() || cells[0].len() != column_widths_mm.len() {
            return Err("TARGET_SHAPE_MISMATCH");
        }
        let replacement = PaperAnnotation::Table {
            id: *id,
            origin_mm: *origin_mm,
            column_widths_mm: column_widths_mm.clone(),
            row_heights_mm: row_heights_mm.clone(),
            text_height_mm: *text_height_mm,
            style: *style,
            cells: cells.clone(),
        };
        let document = self.document.as_mut().ok_or("NO_DOCUMENT")?;
        let mut transaction =
            document.begin_transaction(format!("mss-table-grid/{operation_id}"), target.revision);
        transaction.push(Command::Sheets(SheetCommand::UpsertAnnotation {
            sheet_id: SheetId::new(target.sheet_id),
            annotation: replacement,
        }));
        match document.commit(transaction) {
            Ok(receipt) if receipt.replayed => return Err("OPERATION_ID_ALREADY_APPLIED"),
            Ok(_) => {}
            Err(error) => {
                eprintln!("CAD table-grid commit refused: {error}");
                return Err("DOCUMENT_REFUSED_TABLE_UPDATE");
            }
        }
        let revision = document.revision();
        let model_match = revision > target.revision
            && annotation(document, target.sheet_id, target.table_id)
                .is_some_and(|table| table_cells(table) == cells);
        self.refresh_unified_after_commit(cx, false);
        Ok(
            json!({"status":"applied","model_match":model_match,"rows":cells.len(),"cols":cells[0].len(),"revision":revision}),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mss_table_grid_preserves_literal_and_empty_cells() {
        let source = vec![
            vec!["0012".into(), "Кириллица".into(), "=1+2".into()],
            vec!["".into(), "002".into(), "".into()],
        ];
        let grid = Grid::from_model(&source).unwrap();
        let wire = serde_json::to_value(grid).unwrap();
        assert_eq!(wire["cells"][1][0], json!({"kind":"empty"}));
        assert_eq!(
            serde_json::from_value::<Grid>(wire)
                .unwrap()
                .into_model()
                .unwrap(),
            source
        );
    }
}
