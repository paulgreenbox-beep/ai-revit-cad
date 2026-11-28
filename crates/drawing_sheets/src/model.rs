use drafting_core::{DrawingId, DraftSnapshot, LayerId, Point2};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

fn strict_point2<'de,D:serde::Deserializer<'de>>(deserializer:D)->Result<Point2,D::Error>{
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Point{x:f64,y:f64}
    let point=Point::deserialize(deserializer)?;
    Ok(Point2::new(point.x,point.y))
}

pub const MAX_SHEETS: usize = 64;
pub const MAX_VIEWPORTS_PER_SHEET: usize = 64;
pub const MAX_SAVED_VIEWS: usize = 256;
pub const MAX_TEMPLATES: usize = 256;
pub const MAX_ANNOTATIONS_PER_SHEET: usize = 1024;
pub const MAX_SOURCE_ENTITIES: usize = 20_000;
pub const MAX_PRIMITIVES: usize = 100_000;
pub const MAX_PDF_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_TEXT_BYTES: usize = 4096;
pub const MAX_PAPER_DIMENSION_MM: f64 = 5000.0;
pub const MAX_MODEL_COORDINATE_M: f64 = 1.0e12;
pub const MAX_SCALE_DENOMINATOR: f64 = 1.0e9;
pub const MM_TO_PDF_POINT: f64 = 72.0 / 25.4;

/// The stored value is model length divided by paper length. Display an
/// enlargement with the larger term on the paper side of the ratio.
pub fn scale_label(denominator: f64) -> String {
    if denominator > 0.0 && denominator < 1.0 {
        format!("{}:1", 1.0 / denominator)
    } else {
        format!("1:{denominator}")
    }
}

pub(crate) mod decimal_u64 {
    use serde::{Deserialize, Deserializer, Serializer, de::Error};
    pub fn serialize<S: Serializer>(value: &u64, serializer: S) -> Result<S::Ok,S::Error> {
        serializer.serialize_str(&value.to_string())
    }
    pub fn deserialize<'de,D:Deserializer<'de>>(deserializer:D)->Result<u64,D::Error> {
        let text=String::deserialize(deserializer)?;
        let value=text.parse::<u64>().map_err(D::Error::custom)?;
        if text != value.to_string() { return Err(D::Error::custom("noncanonical decimal identifier/revision")); }
        Ok(value)
    }
}
macro_rules! sheet_id {
    ($name:ident) => {
        #[derive(Clone,Copy,Debug,Default,PartialEq,Eq,PartialOrd,Ord,Hash,Serialize,Deserialize)]
        #[serde(transparent)]
        pub struct $name(#[serde(with="decimal_u64")] u64);
        impl $name {
            pub const fn new(value:u64)->Self{Self(value)}
            pub const fn get(self)->u64{self.0}
        }
        impl std::fmt::Display for $name {
            fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result{std::fmt::Display::fmt(&self.0,f)}
        }
    };
}
sheet_id!(SheetId);sheet_id!(SheetViewportId);sheet_id!(SheetTemplateId);
sheet_id!(SavedViewId);sheet_id!(PaperAnnotationId);

#[derive(Clone,Debug,PartialEq,Eq,PartialOrd,Ord,Serialize,Deserialize)]
#[serde(tag="kind",rename_all="snake_case",deny_unknown_fields)]
pub enum ViewSourceRef {
    DraftDrawing{drawing_id:DrawingId},
    DraftViewDefinition{drawing_id:DrawingId,#[serde(with="decimal_u64")]view_definition_id:u64},
    DraftImportFrame{drawing_id:DrawingId,import_asset_id:drafting_core::ImportAssetId},
}
impl ViewSourceRef {
    pub fn drawing_id(&self)->DrawingId{match self{Self::DraftDrawing{drawing_id}|Self::DraftViewDefinition{drawing_id,..}|Self::DraftImportFrame{drawing_id,..}=>*drawing_id}}
}
#[derive(Clone,Debug,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SavedView {
    pub id:SavedViewId,pub name:String,pub source:ViewSourceRef,
    #[serde(with="decimal_u64")]pub revision:u64,
}
#[derive(Clone,Copy,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(rename_all="snake_case")]
pub enum IsoPaperSize{A4,A3,A2,A1,A0}
#[derive(Clone,Copy,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(rename_all="snake_case")]
pub enum PaperOrientation{Portrait,Landscape}
#[derive(Clone,Debug,PartialEq,Serialize,Deserialize)]
#[serde(tag="kind",rename_all="snake_case",deny_unknown_fields)]
pub enum PaperFormat {
    Iso{size:IsoPaperSize,orientation:PaperOrientation},
    Custom{width_mm:f64,height_mm:f64},
}
impl Default for PaperFormat {
    fn default()->Self{Self::Iso{size:IsoPaperSize::A3,orientation:PaperOrientation::Landscape}}
}
impl PaperFormat {
    pub fn dimensions_mm(&self)->[f64;2]{match self{
        Self::Custom{width_mm,height_mm}=>[*width_mm,*height_mm],
        Self::Iso{size,orientation}=>{
            let [short,long]=match size{IsoPaperSize::A4=>[210.0,297.0],IsoPaperSize::A3=>[297.0,420.0],IsoPaperSize::A2=>[420.0,594.0],IsoPaperSize::A1=>[594.0,841.0],IsoPaperSize::A0=>[841.0,1189.0]};
            match orientation{PaperOrientation::Portrait=>[short,long],PaperOrientation::Landscape=>[long,short]}
        }
    }}
}
#[derive(Clone,Copy,Debug,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PaperRect{pub x_mm:f64,pub y_mm:f64,pub width_mm:f64,pub height_mm:f64}
impl PaperRect {
    pub fn center(&self)->Point2{Point2::new(self.x_mm+self.width_mm/2.0,self.y_mm+self.height_mm/2.0)}
}
#[derive(Clone,Copy,Debug,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PaperMargins{pub left_mm:f64,pub right_mm:f64,pub top_mm:f64,pub bottom_mm:f64}
impl Default for PaperMargins{fn default()->Self{Self{left_mm:20.0,right_mm:5.0,top_mm:5.0,bottom_mm:5.0}}}
#[derive(Clone,Copy,Debug,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PrintStyle{pub color_rgb:[f64;3],pub line_width_mm:f64}
impl Default for PrintStyle{fn default()->Self{Self{color_rgb:[0.0;3],line_width_mm:0.35}}}
#[derive(Clone,Debug,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SheetBorder{pub margins:PaperMargins,pub style:PrintStyle}
#[derive(Clone,Debug,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SheetTemplate {
    pub id:SheetTemplateId,pub name:String,pub border:Option<SheetBorder>,pub title_block_rect_mm:Option<PaperRect>,
    #[serde(with="decimal_u64")]pub revision:u64,
}
#[derive(Clone,Debug,Default,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TitleBlockFields {
    pub project_name:String,pub sheet_number:String,pub sheet_title:String,pub date:String,pub revision:String,pub drawn_by:String,
}
#[derive(Clone,Debug,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SheetViewport {
    pub id:SheetViewportId,pub name:String,pub caption:String,pub saved_view_id:SavedViewId,
    pub rect_mm:PaperRect,#[serde(deserialize_with="strict_point2")]pub model_center_m:Point2,pub scale_denominator:f64,pub rotation_rad:f64,
    pub hidden_layer_ids:Vec<LayerId>,pub scale_locked:bool,pub print_style:PrintStyle,
}
#[derive(Clone,Debug,PartialEq,Serialize,Deserialize)]
#[serde(tag="kind",rename_all="snake_case",deny_unknown_fields)]
pub enum PaperAnnotation {
    Line{id:PaperAnnotationId,#[serde(deserialize_with="strict_point2")]start_mm:Point2,#[serde(deserialize_with="strict_point2")]end_mm:Point2,style:PrintStyle},
    Text{id:PaperAnnotationId,#[serde(deserialize_with="strict_point2")]origin_mm:Point2,text:String,height_mm:f64,rotation_rad:f64,color_rgb:[f64;3]},
    /// Paper-space top-left anchor. Rows advance toward decreasing paper Y.
    Table {
        id: PaperAnnotationId,
        #[serde(deserialize_with = "strict_point2")]
        origin_mm: Point2,
        column_widths_mm: Vec<f64>,
        row_heights_mm: Vec<f64>,
        cells: Vec<Vec<String>>,
        text_height_mm: f64,
        style: PrintStyle,
    },
}
impl PaperAnnotation {
    pub fn id(&self) -> PaperAnnotationId {
        match self {
            Self::Line { id, .. } | Self::Text { id, .. } | Self::Table { id, .. } => *id,
        }
    }
}
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SheetDecoration {
    UseSourceDrawingFrame,
    #[default]
    GenerateAiRevitFrame,
    NoFrame,
}
impl SheetDecoration {
    fn is_default(value: &Self) -> bool { *value == Self::GenerateAiRevitFrame }
}
#[derive(Clone,Debug,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sheet {
    pub id:SheetId,pub name:String,pub paper:PaperFormat,pub template_id:Option<SheetTemplateId>,pub title_block:TitleBlockFields,
    #[serde(default, skip_serializing_if="SheetDecoration::is_default")]
    pub decoration:SheetDecoration,
    pub viewports:Vec<SheetViewport>,pub annotations:Vec<PaperAnnotation>,
    #[serde(with="decimal_u64")]pub revision:u64,
}
#[derive(Clone,Debug,Default,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SheetSet {
    #[serde(with="decimal_u64")]pub revision:u64,
    #[serde(deserialize_with="crate::unique_map::deserialize")]pub sheets:BTreeMap<SheetId,Sheet>,
    #[serde(deserialize_with="crate::unique_map::deserialize")]pub templates:BTreeMap<SheetTemplateId,SheetTemplate>,
    #[serde(deserialize_with="crate::unique_map::deserialize")]pub saved_views:BTreeMap<SavedViewId,SavedView>,
}
impl SheetSet{pub fn validate(&self)->SheetsResult<()>{crate::validate_sheet_set(self)}}
#[derive(Clone,Debug,PartialEq,Serialize,Deserialize)]
#[serde(tag="command",rename_all="snake_case",deny_unknown_fields)]
pub enum SheetCommand {
    UpsertTemplate{template:SheetTemplate},UpsertSavedView{view:SavedView},UpsertSheet{sheet:Sheet},
    UpsertViewport{sheet_id:SheetId,viewport:SheetViewport},RemoveViewport{sheet_id:SheetId,viewport_id:SheetViewportId},
    UpsertAnnotation{sheet_id:SheetId,annotation:PaperAnnotation},RemoveAnnotation{sheet_id:SheetId,annotation_id:PaperAnnotationId},
    RemoveSheet{sheet_id:SheetId},RemoveSavedView{saved_view_id:SavedViewId},RemoveTemplate{template_id:SheetTemplateId},
}

/// Read-only export adapter on the existing authoritative Core document.
/// Returned snapshots are transient metre-space geometry, never a second model.
pub trait SheetSourceResolver {
    fn resolve(&self,source:&ViewSourceRef)->SheetsResult<ResolvedSheetView>;

    /// Resolve the same authoritative source together with optional, transient
    /// provenance for derived projection geometry. Existing implementations
    /// retain their behavior through this default adapter.
    fn resolve_with_provenance(&self, source: &ViewSourceRef) -> SheetsResult<ResolvedSheetViewWithProvenance> {
        self.resolve(source).map(|view| ResolvedSheetViewWithProvenance { view, provenance: None })
    }
}
#[derive(Clone,Debug,PartialEq)]
pub struct ResolvedSheetView{pub source:ViewSourceRef,pub snapshot:DraftSnapshot,pub losses:Vec<SheetLoss>}
#[derive(Clone,Debug,PartialEq)]
pub struct ResolvedSheetViewWithProvenance {
    pub view: ResolvedSheetView,
    pub provenance: Option<ProjectionProvenance>,
}

/// Type-neutral source map for ephemeral scene geometry. Identity JSON is the
/// canonical serialization supplied by the scene adapter; this leaf does not
/// depend on Core or the scene crate.
#[derive(Clone,Debug,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectionProvenance {
    pub method: String,
    pub algorithm_version: String,
    pub projection_view: String,
    pub coordinate_system: String,
    pub units: String,
    pub right_axis_m: [f64; 3],
    pub up_axis_m: [f64; 3],
    pub plane_origin_m: [f64; 3],
    pub elevation_m: Option<f64>,
    pub quality: String,
    #[serde(with = "decimal_u64")]
    pub source_revision: u64,
    pub scene_fingerprint: String,
    pub input_snapshot_fingerprint: String,
    pub output_snapshot_fingerprint: String,
    /// Independently recomputable bounded digest of the actual returned snapshot content.
    pub output_snapshot_content_fingerprint: String,
    pub sources: Vec<ProjectionSource>,
    #[serde(deserialize_with = "crate::unique_map::deserialize")]
    pub entity_sources: BTreeMap<drafting_core::DraftEntityId, ProjectionEntitySource>,
}
#[derive(Clone,Debug,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectionSource {
    /// Canonical decimal serialization of the scene object's numeric ID.
    pub scene_object_id: String,
    /// Canonical JSON serialization of the typed source identity.
    pub source_identity_json: String,
    /// Canonical JSON serializations of sorted related source identities.
    pub related_source_identity_jsons: Vec<String>,
    pub source_fingerprint: String,
    pub mesh_fingerprint: String,
    /// Optional canonical decimal serialization of the source operation ID.
    pub source_operation_id: Option<String>,
    #[serde(with = "decimal_u64")]
    pub document_revision: u64,
    pub status: String,
    pub loss_code: Option<String>,
    pub loss_message: Option<String>,
}
#[derive(Clone,Debug,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectionEntitySource {
    /// Canonical decimal serialization of the scene object's numeric ID.
    pub scene_object_id: String,
    /// Canonical JSON serialization of the typed source identity.
    pub source_identity_json: String,
    /// Canonical JSON serializations of sorted related source identities.
    pub related_source_identity_jsons: Vec<String>,
}
#[derive(Clone,Debug,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectionSourceMapEntry {
    pub source: ViewSourceRef,
    pub provenance: ProjectionProvenance,
    pub output_snapshot_content_fingerprint: String,
    pub provenance_fingerprint: String,
}
/// Independently recomputed content digest for one unique resolved per-view snapshot.
/// This binds returned view content; it does not prove arbitrary resolver outputs share one Document.
#[derive(Clone,Debug,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResolvedSnapshotContentBinding {
    pub source: ViewSourceRef,
    pub snapshot_content_fingerprint: String,
}
#[derive(Clone,Debug,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ViewportProjectionBinding {
    pub binding: ViewportSourceBinding,
    pub provenance_fingerprint: String,
    pub quality: String,
}
#[derive(Clone,Debug,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
/// Deterministic compile plus per-view returned-content and projection bindings.
/// Per-view digests do not by themselves attest that an untrusted resolver used one Document.
pub struct CompiledSheetSetWithMetadata {
    pub compiled: CompiledSheetSet,
    pub resolved_snapshot_bindings: Vec<ResolvedSnapshotContentBinding>,
    pub projection_sources: Vec<ProjectionSourceMapEntry>,
    pub projection_bindings: Vec<ViewportProjectionBinding>,
    pub source_map_fingerprint: String,
    pub compiled_fingerprint: String,
    pub font_set_fingerprint: Option<String>,
    pub font_manifest: Vec<crate::FontFaceManifest>,
}
#[derive(Clone,Debug,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ViewportSourceBinding {
    pub sheet_id:SheetId,pub viewport_id:SheetViewportId,pub source:ViewSourceRef,pub document_id:String,
    #[serde(with="decimal_u64")]pub document_revision:u64,
    #[serde(with="decimal_u64")]pub source_revision:u64,
    pub source_fingerprint:String,
}
#[derive(Clone,Debug,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SheetLoss{pub code:String,pub message:String,pub sheet_id:Option<SheetId>,pub viewport_id:Option<SheetViewportId>}
#[derive(Clone,Copy,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(rename_all="snake_case")]
pub enum ExportStatus{Complete,Partial}
#[derive(Clone,Debug,PartialEq,Serialize,Deserialize)]
#[serde(tag="kind",rename_all="snake_case",deny_unknown_fields)]
pub enum PaperPrimitiveGeometry {
    Line{#[serde(deserialize_with="strict_point2")]start_mm:Point2,#[serde(deserialize_with="strict_point2")]end_mm:Point2},
    Fill{points_mm:Vec<Point2>},
    Arc{#[serde(deserialize_with="strict_point2")]center_mm:Point2,radius_mm:f64,start_angle_rad:f64,sweep_angle_rad:f64},
    Text{#[serde(deserialize_with="strict_point2")]origin_mm:Point2,text:String,height_mm:f64,rotation_rad:f64},
}
#[derive(Clone,Debug,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PaperPrimitive{pub geometry:PaperPrimitiveGeometry,pub style:PrintStyle,pub clip_mm:Option<PaperRect>}
#[derive(Clone,Debug,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompiledSheet{pub sheet_id:SheetId,pub paper_width_mm:f64,pub paper_height_mm:f64,pub primitives:Vec<PaperPrimitive>}
#[derive(Clone,Debug,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompiledSheetSet{pub pages:Vec<CompiledSheet>,pub source_bindings:Vec<ViewportSourceBinding>,pub losses:Vec<SheetLoss>,pub sheet_set_fingerprint:String}
#[derive(Clone,Debug,Default,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PdfOptions{pub allow_lossy:bool}
#[derive(Clone,Debug,PartialEq)]
pub struct PdfExport {
    pub bytes:Vec<u8>,pub status:ExportStatus,pub losses:Vec<SheetLoss>,pub source_bindings:Vec<ViewportSourceBinding>,
    pub sheet_set_fingerprint:String,pub pdf_sha256:String,pub page_count:usize,
}
#[derive(Clone,Debug,PartialEq)]
/// PDF bytes and receipt bound to the per-view content and projection maps.
/// A single-document guarantee remains the authoritative adapter's responsibility.
pub struct PdfExportWithMetadata {
    pub export: PdfExport,
    pub resolved_snapshot_bindings: Vec<ResolvedSnapshotContentBinding>,
    pub projection_sources: Vec<ProjectionSourceMapEntry>,
    pub projection_bindings: Vec<ViewportProjectionBinding>,
    pub source_map_fingerprint: String,
    pub compiled_fingerprint: String,
    pub font_set_fingerprint: String,
    pub font_manifest: Vec<crate::FontFaceManifest>,
    /// SHA-256 of the PDF and its exact compiled/source/font bindings.
    pub receipt_sha256: String,
}
#[derive(Clone,Debug,PartialEq,Serialize,Deserialize)]
#[serde(tag="code",rename_all="snake_case",deny_unknown_fields)]
pub enum SheetsError {
    InvalidInput{path:String,message:String},MissingReference{entity:String,id:String},ResourceLimit{message:String},
    SourceMismatch{message:String},LossRefused{losses:Vec<SheetLoss>},Serialization{message:String},
}
impl std::fmt::Display for SheetsError{fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result{write!(f,"{self:?}")}}
impl std::error::Error for SheetsError{}
pub type SheetsResult<T>=Result<T,SheetsError>;
