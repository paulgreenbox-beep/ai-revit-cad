//! Bounded DXF adapter for Drafting Lab, with an ASCII/Unicode-escape output
//! path and a narrow modern UTF-8 model-space TEXT import subset.
//!
//! CADCraft is used only as a pinned DXF tag parser/writer. It does not own the
//! Lab document, entity identity, commands, or history.
#![forbid(unsafe_code)]

mod ascii;
mod export;
mod import;
mod loss;
mod metadata;
mod text;
mod units;

pub use export::{
    ExportOptions, ExportResult, export_dxf, export_dxf_preview,
    export_dxf_preview_with_texts, export_dxf_with_texts,
};
pub use import::{ImportOptions, ImportPreview, import_preview};
pub use loss::{LossItem, LossPolicy, LossReport, LossSeverity};
pub use metadata::{DxfMetadata, DxfLayoutMetadata, DxfXrefMetadata, metadata_preview};
pub use text::DxfText;
pub use units::{DxfUnitChoice, OutputUnit};
