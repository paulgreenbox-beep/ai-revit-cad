//! Pure reference-only paper-space sheet domain and deterministic vector export.
//! Core owns the sole Document, allocation, transactions, history and persistence.
//! CHEAPEST_VERIFICATION_PATH: Root serialized cargo test -p drawing_sheets -j1,
//! then focused Core/desktop integration and independently rendered PDF checks.
mod model;
mod font;
mod unique_map;
mod validation;
mod table_clipboard;
mod state;
mod compile;
mod pdf;
pub mod transform;
pub use model::*;
pub use font::*;
pub use validation::validate_sheet_set;
pub use state::apply_sheet_command;
pub use table_clipboard::{
    MAX_TABLE_CELLS, MAX_TABLE_COLUMNS, MAX_TABLE_ROWS, MAX_TABLE_TEXT_BYTES,
    parse_excel_tsv, to_excel_tsv,
};
pub use compile::{compile_sheets, compile_sheets_with_fonts, snapshot_binding_fingerprint};

pub fn export_pdf<S:SheetSourceResolver + ?Sized>(set:&SheetSet,source:&S,options:&PdfOptions)->SheetsResult<PdfExport>{
    let compiled=compile_sheets(set,source)?;
    pdf::export_compiled_pdf(&compiled,options)
}

/// Additive Unicode-aware PDF export from the same authoritative sheet source.
/// Caller admission is responsible for font licensing; this API validates exact
/// bytes, technical embedding flags, coverage, and PDF embedding structure.
/// Per-view content hashes bind the resolved snapshots returned by the adapter;
/// they do not independently prove arbitrary resolvers shared one Document.
pub fn export_pdf_with_fonts<S: SheetSourceResolver + ?Sized>(
    set: &SheetSet,
    source: &S,
    options: &PdfOptions,
    fonts: &FontSet,
) -> SheetsResult<PdfExportWithMetadata> {
    let compiled = compile_sheets_with_fonts(set, source, fonts)?;
    if compiled.font_set_fingerprint.as_deref() != Some(fonts.fingerprint())
        || compiled.font_manifest.as_slice() != fonts.manifest()
    {
        return Err(SheetsError::SourceMismatch {
            message: "compiled font binding differs from the supplied FontSet".to_owned(),
        });
    }
    let export = pdf::export_compiled_pdf_with_fonts(&compiled.compiled, fonts, options)?;
    if !lower_sha256(&export.pdf_sha256) {
        return Err(SheetsError::SourceMismatch {
            message: "PDF writer returned an invalid SHA-256 digest".to_owned(),
        });
    }
    let receipt_material = (
        "drawing-sheets-pdf-export-receipt-v1",
        compiled.source_map_fingerprint.as_str(),
        compiled.compiled_fingerprint.as_str(),
        &compiled.resolved_snapshot_bindings,
        fonts.fingerprint(),
        fonts.manifest(),
        export.pdf_sha256.as_str(),
        export.status,
        export.page_count,
        &export.losses,
        &export.source_bindings,
    );
    let (_, receipt_sha256) = compile::fingerprint_serialized(
        &receipt_material,
        MAX_PDF_BYTES,
    )?;
    Ok(PdfExportWithMetadata {
        export,
        resolved_snapshot_bindings: compiled.resolved_snapshot_bindings,
        projection_sources: compiled.projection_sources,
        projection_bindings: compiled.projection_bindings,
        source_map_fingerprint: compiled.source_map_fingerprint,
        compiled_fingerprint: compiled.compiled_fingerprint,
        font_set_fingerprint: fonts.fingerprint().to_owned(),
        font_manifest: compiled.font_manifest,
        receipt_sha256,
    })
}

fn lower_sha256(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}
