# DRAWING_SHEETS Stage A public contract v1

Integration root: the repository root on branch `feature/cad-dwg-sheets-001`. Root owns workspace Cargo/lock, Core Document/history/Native8. This crate owns no Document, journal or solver. MIT; dependencies only serde, serde_json, sha2, drafting_core.

## Durable DTOs

All five IDs are distinct u64 newtypes, canonical decimal strings in JSON, with const `new(u64)` and `get()`: `SheetId`, `SheetViewportId`, `SheetTemplateId`, `SavedViewId`, `PaperAnnotationId`. Validator refuses zero IDs. Revision fields are u64 decimal strings. All tagged enums/structs deny unknown fields; maps reject duplicate keys.

`SheetSet { revision, sheets: BTreeMap<SheetId,Sheet>, templates: BTreeMap<SheetTemplateId,SheetTemplate>, saved_views: BTreeMap<SavedViewId,SavedView> }`; Default is empty. Core embeds this value in its existing Document.

`ViewSourceRef` tagged `kind`, snake_case:
- `DraftDrawing { drawing_id: drafting_core::DrawingId }`
- `DraftViewDefinition { drawing_id: DrawingId, view_definition_id: u64 }` (the latter is a canonical decimal JSON string, exact Core ViewDefinitionId.get(); a reference carrier only, no copied source element IDs/geometry).

`SavedView { id, name, source: ViewSourceRef, revision }`.

`PaperFormat` tagged `kind`: `Iso { size: IsoPaperSize::{A4,A3,A2,A1,A0}, orientation: PaperOrientation::{Portrait,Landscape} }` or `Custom { width_mm, height_mm }`. `PaperRect { x_mm,y_mm,width_mm,height_mm }` uses bottom-left page origin, X right/Y up. `PaperMargins { left_mm,right_mm,top_mm,bottom_mm }`.

`PrintStyle { color_rgb:[f64;3], line_width_mm:f64 }`: explicit uniform viewport/paper print style, no conversion from logical screen pixels.

`SheetTemplate { id,name,border:Option<SheetBorder>,title_block_rect_mm:Option<PaperRect>,revision }`; `SheetBorder { margins:PaperMargins, style:PrintStyle }`.

`TitleBlockFields { project_name,sheet_number,sheet_title,date,revision,drawn_by }` strings; Default empty. Scales are derived from actual viewports and printed per-view caption/title block.

`SheetViewport { id,name,caption,saved_view_id,rect_mm:PaperRect,model_center_m:drafting_core::Point2,scale_denominator:f64,rotation_rad:f64,hidden_layer_ids:Vec<drafting_core::LayerId>,scale_locked:bool,print_style:PrintStyle }`. Scale 1:N is independent of rect size: paper_mm = rect_center_mm + rotate(model_m-center_m)*(1000/N). Resize/move never modifies center or N automatically. Locked scale must be explicitly unlocked in a prior command before a scale change.

`PaperAnnotation` tagged `kind`: `Line { id,start_mm:Point2,end_mm:Point2,style:PrintStyle }`; `Text { id,origin_mm:Point2,text,height_mm,rotation_rad,color_rgb:[f64;3] }`.

`Sheet { id,name,paper:PaperFormat,template_id:Option<SheetTemplateId>,title_block:TitleBlockFields,viewports:Vec<SheetViewport>,annotations:Vec<PaperAnnotation>,revision }`.

## Commands (Core wraps Command::Sheets)

`SheetCommand` tagged `command`, snake_case:
`UpsertTemplate { template }`, `UpsertSavedView { view }`, `UpsertSheet { sheet }`, `UpsertViewport { sheet_id,viewport }`, `RemoveViewport { sheet_id,viewport_id }`, `UpsertAnnotation { sheet_id,annotation }`, `RemoveAnnotation { sheet_id,annotation_id }`, `RemoveSheet { sheet_id }`, `RemoveSavedView { saved_view_id }`, `RemoveTemplate { template_id }`.

`validate_sheet_set(&SheetSet)->SheetsResult<()>`.
`apply_sheet_command(&SheetSet,&SheetCommand,revision:u64)->SheetsResult<SheetSet>` clones/publishes atomically only after preflight and validation, overwrites modified record revision and set revision; revision is nonzero and must not move backwards. Multiple commands in one Core transaction may share its document revision; Core operation IDs disambiguate them. IDs are supplied by Core allocation (Root will bind creations to operation ID). This leaf does not allocate Core operations or maintain undo/redo. Referenced source documents are not resolved by state validation.

## Read-only source and export

`pub trait SheetSourceResolver { fn resolve(&self,source:&ViewSourceRef)->SheetsResult<ResolvedSheetView>; }`

`ResolvedSheetView { source:ViewSourceRef, snapshot:drafting_core::DraftSnapshot, losses:Vec<SheetLoss> }` is transient export data only. Core resolves DraftDrawing from its existing DrawingSource; DraftViewDefinition is resolved through its existing ID and source references. No second LabDocument, durable geometry cache or source-authority registry. `snapshot` coordinates are already metres; do not reapply import unit scale. Multiple viewports resolve from the same immutable existing Document and retain source fingerprints/revisions; missing sources become explicit losses, never invented geometry.

`compile_sheets(&SheetSet,&impl SheetSourceResolver)->SheetsResult<CompiledSheetSet>` returns ephemeral paper primitives, clips, source bindings and losses for print preview. `CompiledSheetSet { pages:Vec<CompiledSheet>, source_bindings:Vec<ViewportSourceBinding>, losses:Vec<SheetLoss>, sheet_set_fingerprint:String }`. `CompiledSheet { sheet_id,paper_width_mm,paper_height_mm,primitives:Vec<PaperPrimitive> }`.

`PaperPrimitive { geometry:PaperPrimitiveGeometry, style:PrintStyle, clip_mm:Option<PaperRect> }`; geometry tagged `kind`: `Line { start_mm:Point2,end_mm:Point2 }`, `Arc { center_mm:Point2,radius_mm,start_angle_rad,sweep_angle_rad }`, `Text { origin_mm:Point2,text,height_mm,rotation_rad }`. Paper XY is bottom-left mm. Root/Design can consume this display list; it is derived, not persistent authority.

`ViewportSourceBinding { sheet_id,viewport_id,source:ViewSourceRef,document_id:String,document_revision:u64,source_revision:u64,source_fingerprint:String }`.

`SheetLoss { code:String,message:String,sheet_id:Option<SheetId>,viewport_id:Option<SheetViewportId> }`. `ExportStatus::{Complete,Partial}`. `PdfOptions { allow_lossy:bool }` defaults false. `PdfExport { bytes:Vec<u8>,status:ExportStatus,losses:Vec<SheetLoss>,source_bindings:Vec<ViewportSourceBinding>,sheet_set_fingerprint:String,pdf_sha256:String,page_count:usize }`.

`export_pdf(&SheetSet,&impl SheetSourceResolver,&PdfOptions)->SheetsResult<PdfExport>` internally compiles fresh immutable source data and writes deterministic multipage PDF, page sizes mm*72/25.4, physical print widths and per-viewport clipping. First backend uses standard Helvetica ASCII; unsupported Unicode/Cyrillic creates a loss and visibly marked omitted-text placeholder, never byte substitution. Default strict export refuses any losses with `SheetsError::LossRefused { losses }`; explicit allow_lossy produces Partial with the report. ASCII acceptance fixture can be Complete. No embedded third-party font or new dependency is introduced. Arc paths are vector cubic approximations with documented bounded subdivisions; curve approximation is recorded, not claimed analytically exact.

`SheetsError` tagged `code`: `InvalidInput { path,message }`, `MissingReference { entity,id }`, `ResourceLimit { message }`, `SourceMismatch { message }`, `LossRefused { losses:Vec<SheetLoss> }`, `Serialization { message }`; Display/Error. `type SheetsResult<T>=Result<T,SheetsError>`.

Limits: 64 sheets, 64 viewports per sheet, 256 saved views/templates, 1024 annotations/sheet, 20000 source entities/view, 100000 derived primitives/export, 64 MiB PDF bytes, bounded strings, finite/metre/paper dimensions. Preflight count limits before clones/derived allocations. Pure transformations and clipping helpers are public in `transform` module.

Root alone runs Cargo/tests/exports/rendering. Tech source readiness does not establish PDF visual, native, GUI, DWG or engineering acceptance. Stage A first; DWG/ODA and richer CAD entity support remain Root/other owners.

Rectangular paper outlines preserve their square joins using overlapping
strokes. Multisegment model polyline joins are not preserved by the primitive
backend: compilation records `polyline_joins_not_preserved`; strict PDF refuses
that loss and explicit lossy export remains Partial. A single segment or
proven exactly straight, same-direction open chain does not need a join.
These are print-backend limits, not source-geometry edits.
