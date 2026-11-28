//! Sheet authority uses the existing Document transaction, inverse journal and
//! revision timeline. Export snapshots are derived on demand; no solver runs.
use crate::*;
use sha2::{Digest, Sha256};
pub use drawing_sheets::{
    ExportStatus, IsoPaperSize, PaperAnnotationId, PaperFormat,
    PaperMargins, PaperOrientation, PaperRect, PdfExport, PdfOptions, PrintStyle,
    SavedView, SavedViewId, Sheet, SheetBorder, SheetCommand, SheetId, SheetLoss,
    SheetSet, SheetSourceResolver, SheetTemplate, SheetTemplateId, SheetViewport,
    SheetViewportId, TitleBlockFields, ViewSourceRef,
};

pub const SHEETS_NATIVE_FORMAT_VERSION: u16 = 8;
pub const SHEETS_FEATURE: &str = "drawing_sheets_v1";
pub const MAX_SHEETS_DOMAIN_BYTES: usize = 4 << 20;
pub const MAX_SHEETS_NATIVE_BYTES: usize = 64 << 20;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SheetsSourceRevision {
    pub document_uuid: Uuid,
    #[serde(with = "crate::engineering::operation_source_id")]
    pub operation_id: OperationId,
    pub document_revision: u64,
}

/// Only view IDs and paper-space records are durable. There is no persistent
/// copied drawing or second source-reference registry in this domain.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SheetsDomain {
    state: SheetSet,
    source_revision: Option<SheetsSourceRevision>,
    content_fingerprint: String,
}
impl SheetsDomain {
    pub fn state(&self) -> &SheetSet { &self.state }
    pub fn source_revision(&self) -> Option<&SheetsSourceRevision> { self.source_revision.as_ref() }
    pub fn content_fingerprint(&self) -> &str { &self.content_fingerprint }
    pub fn is_empty(&self) -> bool { self == &Self::default() }
    pub(super) fn high_water(&self) -> u64 {
        sheet_ids(&self.state).into_iter().map(|(_, id)| id)
            .chain(self.source_revision.iter().map(|source| source.operation_id.get()))
            .max().unwrap_or(0)
    }
    pub(super) fn validate(&self, uuid: Uuid) -> Result<(), CoreError> {
        drawing_sheets::validate_sheet_set(&self.state).map_err(sheets_error)?;
        if self.is_empty() { return Ok(()); }
        let source = self.source_revision.as_ref().ok_or_else(|| sheets_error("sheet state has no source operation"))?;
        if source.document_uuid != uuid || uuid.is_nil() || source.operation_id.get() == 0
            || source.document_revision == 0 || self.state.revision != source.document_revision
            || self.high_water() > source.operation_id.get()
            || self.content_fingerprint != sheet_fingerprint(&(&self.state, source))?
        {
            return Err(sheets_error("invalid sheet source identity, revision, allocation or fingerprint"));
        }
        circular_archive::bounded_serialized_size(self, MAX_SHEETS_DOMAIN_BYTES)?;
        Ok(())
    }
}
impl std::ops::Deref for SheetsDomain {
    type Target = SheetSet;
    fn deref(&self) -> &SheetSet { &self.state }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SheetDelta {
    pub created_sheets: Vec<SheetId>,
    pub removed_sheets: Vec<SheetId>,
    pub affected_objects: Vec<ProjectObjectRef>,
}
impl SheetDelta {
    pub fn is_empty(&self) -> bool {
        self.created_sheets.is_empty() && self.removed_sheets.is_empty() && self.affected_objects.is_empty()
    }
}

fn sheets_error(error: impl fmt::Display) -> CoreError {
    CoreError::InvalidDocument(format!("drawing sheets: {error}"))
}
fn sheet_fingerprint(value: &impl Serialize) -> Result<String, CoreError> {
    struct HashWriter(Sha256);
    impl std::io::Write for HashWriter {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> { self.0.update(bytes); Ok(bytes.len()) }
        fn flush(&mut self) -> std::io::Result<()> { Ok(()) }
    }
    let mut writer = HashWriter(Sha256::new());
    serde_json::to_writer(&mut writer, value)?;
    Ok(format!("{:x}", writer.0.finalize()))
}
// The tag prevents accidental conflation between the five typed ID spaces.
fn sheet_ids(state: &SheetSet) -> BTreeSet<(u8, u64)> {
    state.sheets.keys().map(|id| (0, id.get()))
        .chain(state.templates.keys().map(|id| (1, id.get())))
        .chain(state.saved_views.keys().map(|id| (2, id.get())))
        .chain(state.sheets.values().flat_map(|sheet| sheet.viewports.iter().map(|view| (3, view.id.get()))))
        .chain(state.sheets.values().flat_map(|sheet| sheet.annotations.iter().map(|item| (4, item.id().get()))))
        .collect()
}

fn sheets_transition(before: &SheetsDomain, command: &SheetCommand, source: SheetsSourceRevision) -> Result<SheetsDomain, CoreError> {
    let state = drawing_sheets::apply_sheet_command(&before.state, command, source.document_revision).map_err(sheets_error)?;
    circular_archive::bounded_serialized_size(&state, MAX_SHEETS_DOMAIN_BYTES - 1024)?;
    let old_ids = sheet_ids(&before.state);
    if sheet_ids(&state).difference(&old_ids).any(|(_, id)| *id != source.operation_id.get()) {
        return Err(sheets_error("new sheet object IDs must equal their actual Document creation operation ID"));
    }
    let content_fingerprint = sheet_fingerprint(&(&state, &source))?;
    let after = SheetsDomain { state, source_revision: Some(source.clone()), content_fingerprint };
    after.validate(source.document_uuid)?;
    Ok(after)
}

pub(super) fn sheets_effects_match(command: &SheetCommand, changes: &[Change], operation: &OperationRecord) -> bool {
    let [Change::Sheets { before, after }] = changes else { return false; };
    let Some(source) = &after.source_revision else { return false; };
    source.operation_id == operation.id && source.document_revision == operation.revision
        && sheets_transition(before, command, source.clone()).is_ok_and(|expected| expected == *after)
}
pub(super) fn sheets_projection(domain: &SheetsDomain, changes: Option<&[Change]>) -> Option<SheetsDomain> {
    if changes.is_some_and(|changes| !changes.iter().any(|change| matches!(change, Change::Sheets { .. }))) { return None; }
    if changes.is_none() && domain.is_empty() { None } else { Some(domain.clone()) }
}

fn sheets_domain_diff(before: &SheetsDomain, after: &SheetsDomain) -> SheetDelta {
    let a = &before.state;
    let b = &after.state;
    let mut objects = BTreeSet::new();
    for id in a.sheets.keys().chain(b.sheets.keys()) {
        let old = a.sheets.get(id);
        let new = b.sheets.get(id);
        if old != new {
            objects.insert(ProjectObjectRef::Sheet { sheet_id: *id });
            // Changes to a paper frame or source selector affect the entire
            // sheet; report every contained viewport and annotation exactly.
            for sheet in old.into_iter().chain(new) {
                objects.extend(sheet.viewports.iter().map(|view| ProjectObjectRef::SheetViewport { viewport_id: view.id }));
                objects.extend(sheet.annotations.iter().map(|item| ProjectObjectRef::PaperAnnotation { annotation_id: item.id() }));
            }
        }
    }
    for id in a.saved_views.keys().chain(b.saved_views.keys()) {
        if a.saved_views.get(id) != b.saved_views.get(id) {
            objects.insert(ProjectObjectRef::SavedView { saved_view_id: *id });
            for sheet in b.sheets.values() {
                for view in sheet.viewports.iter().filter(|view| view.saved_view_id == *id) {
                    objects.insert(ProjectObjectRef::Sheet { sheet_id: sheet.id });
                    objects.insert(ProjectObjectRef::SheetViewport { viewport_id: view.id });
                }
            }
        }
    }
    for id in a.templates.keys().chain(b.templates.keys()) {
        if a.templates.get(id) != b.templates.get(id) {
            objects.insert(ProjectObjectRef::SheetTemplate { template_id: *id });
            objects.extend(b.sheets.values().filter(|sheet| sheet.template_id == Some(*id)).map(|sheet| ProjectObjectRef::Sheet { sheet_id: sheet.id }));
        }
    }
    SheetDelta {
        created_sheets: b.sheets.keys().filter(|id| !a.sheets.contains_key(id)).copied().collect(),
        removed_sheets: a.sheets.keys().filter(|id| !b.sheets.contains_key(id)).copied().collect(),
        affected_objects: objects.into_iter().collect(),
    }
}
pub(super) fn summarize_sheets(changes: &[Change]) -> SheetDelta {
    let mut transitions = changes.iter().filter_map(|change| match change { Change::Sheets { before, after } => Some((before, after)), _ => None });
    let Some((first, mut last)) = transitions.next() else { return SheetDelta::default(); };
    for (_, after) in transitions { last = after; }
    sheets_domain_diff(first, last)
}

impl Document {
    pub fn sheets(&self) -> &SheetsDomain { &self.sheets }
    pub fn sheet_state(&self) -> &SheetSet { self.sheets.state() }
    /// One-command transactions can use the corresponding typed accessor.
    /// For a batch, each new object's ID is this value plus its command index.
    pub fn next_sheet_operation_id(&self) -> u64 { self.next_operation_id }
    pub fn next_sheet_id(&self) -> SheetId { SheetId::new(self.next_operation_id) }
    pub fn next_saved_view_id(&self) -> SavedViewId { SavedViewId::new(self.next_operation_id) }
    pub fn next_sheet_viewport_id(&self) -> SheetViewportId { SheetViewportId::new(self.next_operation_id) }
    pub fn next_sheet_template_id(&self) -> SheetTemplateId { SheetTemplateId::new(self.next_operation_id) }
    pub fn next_paper_annotation_id(&self) -> PaperAnnotationId { PaperAnnotationId::new(self.next_operation_id) }

    pub(super) fn apply_sheets_command(&mut self, command: SheetCommand, operation_id: OperationId) -> Result<bim::Applied, CoreError> {
        let before = self.sheets.clone();
        let revision = self.revision.checked_add(1).ok_or(CoreError::RevisionExhausted)?;
        let after = sheets_transition(&before, &command, SheetsSourceRevision { document_uuid: self.document_uuid, operation_id, document_revision: revision })?;
        self.validate_new_sheet_links(&before, &after)?;
        self.sheets = after.clone();
        Ok((OperationKind::SheetsChanged { command }, None, vec![], vec![], "Drawing sheets".into(), vec![Change::Sheets { before, after }], vec![]))
    }
    pub(super) fn has_sheets_history(&self) -> bool {
        let change = |change: &Change| matches!(change, Change::Sheets { .. })
            || matches!(change, Change::Operation { before, after, .. } if before.iter().chain(after).any(|operation| matches!(operation.kind, OperationKind::SheetsChanged { .. })));
        !self.sheets.is_empty()
            || self.operations.values().any(|operation| matches!(operation.kind, OperationKind::SheetsChanged { .. }))
            || self.revision_states.values().any(|state| state.sheets.is_some() || state.delta.as_ref().is_some_and(|delta| delta.changes.iter().any(&change)))
            || self.undo_stack.iter().chain(&self.redo_stack).any(|entry| entry.changes.iter().any(&change))
            || self.command_receipts.values().any(|receipt| receipt.recorded_commands.as_ref().is_some_and(|commands| commands.iter().any(|command| matches!(command, Command::Sheets(_)))))
    }
    pub(super) fn validate_sheets(&self) -> Result<(), CoreError> {
        self.sheets.validate(self.document_uuid)?;
        if self.next_operation_id <= self.sheets.high_water() { return Err(sheets_error("operation allocator loses sheet high-water mark")); }
        if let Some(source) = &self.sheets.source_revision {
            if source.document_revision > self.revision { return Err(sheets_error("sheet source revision is from the future")); }
            let operation = self.operations.get(&source.operation_id).ok_or_else(|| sheets_error("missing sheet head source operation"))?;
            if operation.revision != source.document_revision || !matches!(operation.kind, OperationKind::SheetsChanged { .. }) {
                return Err(sheets_error("sheet source references another domain or revision"));
            }
        }
        Ok(())
    }
    pub(super) fn validate_local_sheets(&self, changes: &[Change]) -> Result<(), CoreError> {
        if !changes.iter().any(|change| matches!(change, Change::Sheets { .. })) { return Ok(()); }
        for change in changes {
            if let Change::Sheets { before, after } = change { before.validate(self.document_uuid)?; after.validate(self.document_uuid)?; }
        }
        self.validate_sheets()?;
        // Undo/redo restores its original reference records. A new sheet edit
        // must resolve against the entire final atomic successor instead.
        if changes.iter().any(|change| matches!(change, Change::Operation { before: None, after: Some(operation), .. } if operation.revision == self.revision && matches!(operation.kind, OperationKind::SheetsChanged { .. }))) {
            if let Some(before) = changes.iter().find_map(|change| match change { Change::Sheets { before, .. } => Some(before), _ => None }) {
                self.validate_new_sheet_links(before, &self.sheets)?;
            }
        }
        Ok(())
    }
    fn validate_sheet_source(&self, source: &ViewSourceRef) -> Result<DrawingId, CoreError> {
        let drawing_id = match source {
            ViewSourceRef::DraftDrawing { drawing_id } => *drawing_id,
            ViewSourceRef::DraftImportFrame { drawing_id, import_asset_id } => {
                let asset = self.drawing(*drawing_id).and_then(|d|d.import_sources.get(import_asset_id))
                    .ok_or_else(||sheets_error("sheet references a missing DWG frame import"))?;
                if !asset.source.report["source_model_frame_v1"].is_object() {
                    return Err(sheets_error("sheet source import has no identified DWG frame"));
                }
                *drawing_id
            }
            ViewSourceRef::DraftViewDefinition { drawing_id, view_definition_id } => {
                let view = self.view_definition(ViewDefinitionId::new(*view_definition_id)).ok_or_else(|| sheets_error("referenced DraftViewDefinition is absent"))?;
                if view.drawing_id != *drawing_id { return Err(sheets_error("DraftViewDefinition belongs to another drawing")); }
                if view.source.element_ids.iter().any(|id| !self.elements.contains_key(id)) { return Err(sheets_error("referenced model view has missing BIM sources")); }
                *drawing_id
            }
        };
        if !self.drawings().contains_key(&drawing_id) { return Err(sheets_error("sheet references a missing drawing")); }
        Ok(drawing_id)
    }
    fn validate_new_sheet_links(&self, before: &SheetsDomain, after: &SheetsDomain) -> Result<(), CoreError> {
        for (id, view) in &after.state.saved_views {
            if before.state.saved_views.get(id) != Some(view) { self.validate_sheet_source(&view.source)?; }
        }
        for (id, sheet) in &after.state.sheets {
            let changed_sheet = before.state.sheets.get(id) != Some(sheet);
            for viewport in &sheet.viewports {
                let view = after.state.saved_views.get(&viewport.saved_view_id).ok_or_else(|| sheets_error("viewport saved view is absent"))?;
                if changed_sheet || before.state.saved_views.get(&view.id) != Some(view) {
                    let drawing_id = self.validate_sheet_source(&view.source)?;
                    let drawing = self.drawing(drawing_id).ok_or_else(|| sheets_error("source drawing is absent"))?;
                    if viewport.hidden_layer_ids.iter().any(|id| !drawing.layers.contains_key(id)) { return Err(sheets_error("viewport visibility references a layer outside its source drawing")); }
                }
            }
        }
        Ok(())
    }
    pub(super) fn check_sheets_pending(&self, changes: &[Change], commands: Option<&[Command]>, payload_bytes: usize) -> Result<(), CoreError> {
        if !self.has_sheets_history() && !changes.iter().any(|change| matches!(change, Change::Sheets { .. })) { return Ok(()); }
        let mut bytes = circular_archive::bounded_serialized_size(self, MAX_SHEETS_NATIVE_BYTES)?;
        bytes = bytes.checked_add(circular_archive::bounded_serialized_size(changes, MAX_SHEETS_NATIVE_BYTES)?)
            .and_then(|n| payload_bytes.checked_mul(2).and_then(|payload| n.checked_add(payload)))
            .ok_or_else(|| sheets_error("retained sheet byte reservation overflow"))?;
        if let Some(commands) = commands {
            bytes = bytes.checked_add(circular_archive::bounded_serialized_size(commands, MAX_SHEETS_NATIVE_BYTES)?.checked_mul(4).ok_or_else(|| sheets_error("sheet receipt reservation overflow"))?)
                .ok_or_else(|| sheets_error("retained sheet byte reservation overflow"))?;
        }
        if bytes > MAX_SHEETS_NATIVE_BYTES - 65536 { return Err(sheets_error("retained Native8 exceeds its 64 MiB bounded schema")); }
        Ok(())
    }
    pub(super) fn sheets_diff(&self, from: u64, to: u64) -> Result<SheetDelta, CoreError> {
        let before = self.reconstruct_revision_state(from)?.sheets.unwrap_or_default();
        let after = self.reconstruct_revision_state(to)?.sheets.unwrap_or_default();
        Ok(sheets_domain_diff(&before, &after))
    }
    /// Explicit open/save audit only. Local transactions use their bounded
    /// pending reservation and never run an additional retained-history pass.
    pub(super) fn audit_sheets_retention(&self) -> Result<(), CoreError> {
        if self.has_sheets_history() {
            circular_archive::bounded_serialized_size(self, MAX_SHEETS_NATIVE_BYTES - 4096)?;
        }
        Ok(())
    }
    /// Read-only paper display list; data is resolved from this immutable head.
    pub fn compile_sheets(&self) -> drawing_sheets::SheetsResult<drawing_sheets::CompiledSheetSet> {
        drawing_sheets::compile_sheets(self.sheet_state(), self)
    }
    pub fn export_sheets_pdf(&self, options: &PdfOptions) -> drawing_sheets::SheetsResult<PdfExport> {
        drawing_sheets::export_pdf(self.sheet_state(), self, options)
    }
}

impl SheetSourceResolver for Document {
    fn resolve(&self, source: &ViewSourceRef) -> drawing_sheets::SheetsResult<drawing_sheets::ResolvedSheetView> {
        let missing = |entity: &str, id: u64| drawing_sheets::SheetsError::MissingReference { entity: entity.into(), id: id.to_string() };
        let drawing_id = source.drawing_id();
        let mut snapshot = drafting_core::DrawingSource::snapshot(self, drawing_id).map_err(|_| missing("drawing", drawing_id.get()))?;
        let mut losses = Vec::new();
        if let ViewSourceRef::DraftImportFrame { import_asset_id, .. } = source {
            let asset = snapshot.import_sources.get(import_asset_id).ok_or_else(|| missing("DWG frame import",import_asset_id.get()))?;
            if !asset.source.report["source_model_frame_v1"].is_object() {
                return Err(missing("DWG frame in import",import_asset_id.get()));
            }
            snapshot.import_sources.retain(|id, _| id == import_asset_id);
            snapshot.entities.retain(|_, entity| entity.source.as_ref().is_some_and(|s| s.import_asset_id == *import_asset_id));
            snapshot.source_fingerprint = sheet_fingerprint(&(&snapshot.source_fingerprint, source))
                .map_err(|error| drawing_sheets::SheetsError::Serialization { message: error.to_string() })?;
        }
        if let ViewSourceRef::DraftViewDefinition { view_definition_id, .. } = source {
            let view = self.view_definition(ViewDefinitionId::new(*view_definition_id)).ok_or_else(|| missing("DraftViewDefinition", *view_definition_id))?;
            if view.drawing_id != drawing_id { return Err(drawing_sheets::SheetsError::SourceMismatch { message: "view belongs to another drawing".into() }); }
            if view.source.model_view.is_some() {
                return Err(drawing_sheets::SheetsError::LossRefused { losses: vec![SheetLoss {
                    code: "bim_model_view_projection_unavailable".into(),
                    message: "The saved model view requires a source-bound projection adapter; no XY drafting substitute is exported".into(),
                    sheet_id: None,
                    viewport_id: None,
                }] });
            }
            let mut records = Vec::with_capacity(view.source.element_ids.len());
            for id in &view.source.element_ids {
                let element = if self.elements.contains_key(id) {
                    Some(self.effective_element(*id).map_err(|error| drawing_sheets::SheetsError::SourceMismatch { message: error.to_string() })?)
                } else { None };
                losses.push(SheetLoss {
                    code: if element.is_some() { "bim_projection_unavailable" } else { "missing_bim_source" }.into(),
                    message: if element.is_some() { format!("BIM element {id} requires the explicit mesh-section adapter; the paper export contains only authoritative analytic drafting geometry") } else { format!("BIM source ElementId {id} is absent; its reference is retained") },
                    sheet_id: None, viewport_id: None,
                });
                records.push((*id, element));
            }
            snapshot.source_fingerprint = sheet_fingerprint(&(&snapshot.source_fingerprint, view, &records))
                .map_err(|error| drawing_sheets::SheetsError::Serialization { message: error.to_string() })?;
            snapshot.name = view.name.clone();
            // The projected source can change in a BIM-only revision even if
            // no analytic entity or drawing metadata changed.
            snapshot.revision = self.revision;
        }
        Ok(drawing_sheets::ResolvedSheetView { source: source.clone(), snapshot, losses })
    }
}
