//! UI-only DWG conversion staging. No new remote mutation routes are registered.
//! FilePolicy owns application paths; only a private staged copy is given to ODA.
use crate::{App, file_guard::FilePolicy};
use ai_revit_core::{Command, DraftCommand, DrawingId};
use cad_interop::{CliProfile, ConversionReceipt, ConverterConfig};
use drafting_interop::{DxfMetadata, ImportOptions, ImportPreview, ExportOptions};
use makepad_widgets::Cx;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{fs::File, io::Read, path::{Path, PathBuf}};

const MAX_SOURCE_BYTES: u64 = 8 * 1024 * 1024;
const MAX_CONVERTER_BYTES: u64 = 512 * 1024 * 1024;

#[derive(Default)]
pub(crate) struct CadInteropWorkspace { pub preview: Option<CadDwgPreview>, export_plan: Option<CadDwgExportPlan> }
impl CadInteropWorkspace {
    pub fn invalidate(&mut self) { self.preview=None; self.export_plan=None; }
}
#[derive(Clone)]
struct CadDwgExportPlan {
    output: PathBuf, converter: ConverterConfig, dxf: Vec<u8>, dxf_loss_report: Value,
    source_fingerprint: String, revision: u64, document_uuid: String, runtime: String,
    epoch: u64, drawing: DrawingId, completed: Option<Value>,
}
pub(crate) struct CadDwgPreview {
    pub dxf: ImportPreview,
    pub metadata: DxfMetadata,
    pub receipt: ConversionReceipt,
    original: PathBuf,
    original_sha256: String,
    document_uuid: Option<String>,
    runtime_instance: Option<String>,
    expected_revision: Option<u64>,
    document_epoch: u64,
    drawing: Option<DrawingId>,
    command_id: String,
    committed: Option<Value>,
}

impl App {
    pub(crate) fn cad_dwg_preview(&mut self, _cx: &mut Cx, source_path: &Path, converter_path: &Path, unit_override: Option<String>) -> Result<Value,String> {
        // A failed new preview cannot leave an old drawing ready for Import.
        self.cad_interop.preview = None;
        reject_reparse_chain(source_path)?;
        let policy = FilePolicy::from_environment()?;
        let (original, bytes) = policy.read(source_path, MAX_SOURCE_BYTES)?;
        let original_sha256 = hex_sha(&bytes);
        let config = explicit_converter(converter_path)?;
        let jobs = conversion_root(&policy)?;
        let name = original.file_name().and_then(|n|n.to_str()).ok_or("DWG display name is not Unicode")?;
        let converted = cad_interop::convert_dwg_to_dxf(&bytes, name, &jobs, &config).map_err(|e|e.to_string())?;
        // A concurrent external edit must not become an apparently unchanged source.
        let (_, after) = policy.read(&original, MAX_SOURCE_BYTES)?;
        if hex_sha(&after) != original_sha256 { return Err("DWG source changed during preview; preview again".into()); }
        let options = ImportOptions { source_name:name.into(), unit_override, accept_critical_losses:true };
        let metadata = drafting_interop::metadata_preview(&converted.bytes, &options)?;
        let mut dxf = drafting_interop::import_preview(&converted.bytes, &options)?;
        if let Some(source) = &mut dxf.source {
            source.sha256 = original_sha256.clone();
            source.report = json!({"original_dwg_sha256":original_sha256,"converted_dxf_sha256":dxf.source_hash,
                "converter":converted.receipt,"dxf_loss_report":dxf.report,
                "full_dwg_fidelity":"NOT_VERIFIED","paper_space_export":"NOT_SUPPORTED"});
        }
        let document = self.document.as_ref();
        let drawing = self.drafting_current_drawing_id();
        let reply=json!({"preview_only":true,"document_changed":false,"metadata":metadata,"converter":converted.receipt,
            "loss_report":dxf.report,"unit_decision_required":dxf.decision_required,
            "converted_entities":dxf.entities.len(),"target_drawing":drawing,
            "dwg_fidelity":"NOT_VERIFIED","converter_profile":"EXPERIMENTAL_UNQUALIFIED",
            "import_requires_explicit_loss_acceptance":true});
        self.cad_interop.preview=Some(CadDwgPreview {
            dxf, metadata, receipt:converted.receipt, original, original_sha256,
            document_uuid:document.map(|d|d.document_uuid.to_string()),runtime_instance:document.map(|d|d.runtime_instance_id()),
            expected_revision:document.map(|d|d.revision()),document_epoch:self.api_document_generation,drawing,
            command_id:format!("dwg-ui-{}-{}",std::process::id(),uuid_like()),committed:None,
        });
        Ok(reply)
    }

    pub(crate) fn cad_dwg_commit(&mut self, cx:&mut Cx, allow_critical_losses:bool)->Result<Value,String> {
        let preview=self.cad_interop.preview.as_ref().ok_or("Preview a DWG before importing")?;
        if let Some(receipt)=&preview.committed {
            return Ok(json!({"status":"HISTORICAL_ALREADY_IMPORTED","committed_now":false,"replayed":true,
                "original_receipt":receipt,"document_changed_now":false,"message":"This preview was imported earlier; create a new preview for a new import."}));
        }
        // The externally installed converter profile itself is not yet qualified.
        if !allow_critical_losses { return Err("Explicit acceptance of reported DXF losses and unverified DWG fidelity is required".into()); }
        let document=self.document.as_ref().ok_or("Open a project and preview again before Import")?;
        if preview.document_uuid.as_deref()!=Some(&document.document_uuid.to_string())
            || preview.runtime_instance.as_deref()!=Some(&document.runtime_instance_id())
            || preview.expected_revision!=Some(document.revision())
            || preview.document_epoch!=self.api_document_generation
            || preview.drawing!=self.drafting_current_drawing_id() {
            return Err("DWG preview is stale or belongs to another Document; preview again".into());
        }
        reject_reparse_chain(&preview.original)?;
        let policy=FilePolicy::from_environment()?;
        let (_,current)=policy.read(&preview.original,MAX_SOURCE_BYTES)?;
        if hex_sha(&current)!=preview.original_sha256 { return Err("Original DWG changed; preview again".into()); }
        let drawing=preview.drawing.ok_or("Create a drawing and preview again before Import")?;
        let batch=preview.dxf.to_batch(drawing)?;
        let id=preview.command_id.clone();
        let revision=document.revision();
        let receipt=self.apply_unified_commands(cx,&id,revision,vec![Command::Draft(DraftCommand::ImportDraftingEntities{batch})])?;
        let result=json!({"committed":true,"receipt":receipt,"dwg_fidelity":"NOT_VERIFIED"});
        if let Some(preview)=&mut self.cad_interop.preview { preview.committed=Some(result.clone()); }
        Ok(result)
    }

    pub(crate) fn cad_dwg_export_preview(&mut self,_cx:&mut Cx,output_path:&Path,converter_path:&Path)->Result<Value,String> {
        self.cad_interop.export_plan=None;
        if output_path.extension().and_then(|s|s.to_str()).is_none_or(|s|!s.eq_ignore_ascii_case("dwg")) { return Err("DWG output must have a .dwg extension".into()); }
        let document=self.document.as_ref().ok_or("No Document is open")?;
        let drawing=self.drafting_current_drawing_id().ok_or("No active drawing")?;
        let snapshot=document.drafting_snapshot(drawing).map_err(|e|e.to_string())?;
        let dxf=drafting_interop::export_dxf(&snapshot,&ExportOptions{unit:"metre".into(),accept_critical_losses:true})?;
        let policy=FilePolicy::from_environment()?;
        let output=policy.output(output_path)?;
        reject_reparse_chain(output.parent().ok_or("DWG output has no parent")?)?;
        if output.exists() { return Err("Choose a new DWG output path; existing files are preserved".into()); }
        let converter=explicit_converter(converter_path)?;
        let dxf_loss_report=json!({"analytic_dxf":dxf.report,"limitations":[
            {"code":"drawing_sheets_not_exported","severity":"critical","message":"Paper Space and Drawing Sheets are not included in this model-only export."},
            {"code":"bim_underlays_not_exported","severity":"critical","message":"Linked BIM underlay geometry is not included in this analytic model export."},
            {"code":"external_converter_profile_unqualified","severity":"critical","message":"The converter CLI profile and full DWG fidelity have not been independently qualified."}]});
        let reply=json!({"preview_only":true,"file_created":false,"document_changed":false,"output":output,
            "loss_report":dxf_loss_report,"source_fingerprint":snapshot.source_fingerprint,
            "source_revision":snapshot.document_revision,"converter_sha256":converter.executable_sha256,
            "confirmation_required":true,"status":"PARTIAL"});
        self.cad_interop.export_plan=Some(CadDwgExportPlan{output,converter,dxf:dxf.bytes,dxf_loss_report,
            source_fingerprint:snapshot.source_fingerprint,revision:snapshot.document_revision,
            document_uuid:document.document_uuid.to_string(),runtime:document.runtime_instance_id(),
            epoch:self.api_document_generation,drawing,completed:None});
        Ok(reply)
    }

    pub(crate) fn cad_dwg_export(&mut self,_cx:&mut Cx,output_path:&Path,converter_path:&Path,allow_critical_losses:bool)->Result<Value,String> {
        if !allow_critical_losses { return Err("Review the DWG export preview and explicitly accept its displayed loss report".into()); }
        let plan=self.cad_interop.export_plan.as_ref().ok_or("Preview the export loss report before writing a DWG")?.clone();
        if let Some(receipt)=plan.completed { return Ok(json!({"status":"HISTORICAL_ALREADY_EXPORTED","file_created_now":false,"original_receipt":receipt})); }
        let document=self.document.as_ref().ok_or("No Document is open")?;
        let policy=FilePolicy::from_environment()?;
        let output=policy.output(output_path)?;
        let converter=explicit_converter(converter_path)?;
        if plan.document_uuid!=document.document_uuid.to_string() || plan.runtime!=document.runtime_instance_id()
            || plan.revision!=document.revision() || plan.epoch!=self.api_document_generation
            || Some(plan.drawing)!=self.drafting_current_drawing_id() || plan.output!=output || plan.converter!=converter {
            self.cad_interop.export_plan=None;
            return Err("Export source, destination or converter changed; preview its loss report again".into());
        }
        reject_reparse_chain(output.parent().ok_or("DWG output has no parent")?)?;
        if output.exists() { return Err("Choose a new DWG output path; existing files are preserved".into()); }
        let jobs=conversion_root(&policy)?;
        let converted=cad_interop::convert_dxf_to_dwg(&plan.dxf,"model.dxf",&jobs,&plan.converter).map_err(|e|e.to_string())?;
        // create_new is the final no-overwrite decision, even if a file appears
        // between the pre-conversion check and publication.
        let destination=policy.write_new(&output,&converted.bytes)?;
        let result=json!({"path":destination,"document_changed":false,"model_source_fingerprint":plan.source_fingerprint,
            "source_revision":plan.revision,"loss_report":plan.dxf_loss_report,"conversion":converted.receipt,
            "status":"PARTIAL","paper_space":"NOT_EXPORTED","bim_underlays":"NOT_EXPORTED",
            "full_dwg_fidelity":"NOT_VERIFIED","warning":"Only the active analytic Model Space drawing is exported; sheets and linked BIM geometry are not included."});
        if let Some(plan)=&mut self.cad_interop.export_plan { plan.completed=Some(result.clone()); }
        Ok(result)
    }
}

fn explicit_converter(path:&Path)->Result<ConverterConfig,String> {
    reject_reparse_chain(path)?;
    if !path.is_file() { return Err("ODA converter executable is unavailable; configure an installed converter explicitly".into()); }
    let metadata=path.metadata().map_err(|e|e.to_string())?;
    if metadata.len()>MAX_CONVERTER_BYTES { return Err("Converter executable exceeds size limit".into()); }
    let file=File::open(path).map_err(|e|e.to_string())?;
    let mut reader=file.take(MAX_CONVERTER_BYTES+1);
    let mut hash=Sha256::new(); let mut buffer=[0u8;65536]; let mut count=0u64;
    loop { let n=reader.read(&mut buffer).map_err(|e|e.to_string())?;if n==0 {break;}count+=n as u64;if count>MAX_CONVERTER_BYTES{return Err("Converter grew beyond limit".into());} hash.update(&buffer[..n]); }
    Ok(ConverterConfig{executable:path.canonicalize().map_err(|e|e.to_string())?,executable_sha256:format!("{:x}",hash.finalize()),
        cli_profile:CliProfile::ExperimentalUnqualifiedOdaPositionalV1{output_version:"ACAD2018".into()}})
}
pub(crate) fn conversion_root(policy:&FilePolicy)->Result<PathBuf,String> {
    let marker=policy.output(Path::new(".cad-interop/jobs/receipt.json"))?;
    let root=marker.parent().ok_or("Conversion root is unavailable")?.to_owned();
    reject_reparse_chain(&root)?; Ok(root)
}
pub(crate) fn reject_reparse_chain(path:&Path)->Result<(),String> {
    if !path.is_absolute() { return Err("Use an explicit absolute source/converter path".into()); }
    for component in path.ancestors() {
        let metadata=std::fs::symlink_metadata(component).map_err(|e|format!("Path unavailable: {e}"))?;
        #[cfg(windows)] {use std::os::windows::fs::MetadataExt; if metadata.file_attributes()&0x400!=0 {return Err("Reparse paths are not accepted for DWG conversion".into());}}
        if metadata.file_type().is_symlink() {return Err("Symbolic link paths are not accepted for DWG conversion".into());}
    }
    Ok(())
}
fn hex_sha(bytes:&[u8])->String {format!("{:x}",Sha256::digest(bytes))}
fn uuid_like()->String {use std::time::{SystemTime,UNIX_EPOCH};format!("{:x}",SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos())}
