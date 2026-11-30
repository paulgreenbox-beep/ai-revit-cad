//! Isolated, byte-in/byte-out bridge to an explicitly configured DWG/DXF converter.
//!
//! This adapter does not read the original drawing path. The caller owns source
//! admission and supplies a bounded byte snapshot. The only files written here
//! are the snapshot and converter output inside a newly created job directory
//! beneath the caller-supplied temporary root.

mod discovery;
mod dwg;
pub use discovery::discover_converter_candidates;
pub use dwg::{
    acadsharp, acadsharp_anchor, acadsharp_font, acadsharp_model_frame, acadsharp_projection,
    acadsharp_table, acadsharp_viewport, dynamic_visibility, electrical_fastener,
};
mod writer_process;
pub use writer_process::run_native_dwg_writer;

use drafting_interop::{ImportOptions, LossReport, import_preview};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const MAX_SOURCE_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_CONVERTED_BYTES: usize = 8 * 1024 * 1024;
pub const CONVERTER_DEADLINE: Duration = Duration::from_secs(30);
const PROCESS_CLEANUP_WAIT: Duration = Duration::from_secs(2);
pub const FIDELITY_WARNING: &str = "Whole-file DWG fidelity is not verified. This experimental format conversion does not establish complete entity, metadata, layout, font, xref, or signature preservation, nor engineering or release acceptance.";

const PROFILE_NAME: &str = "ExperimentalUnqualifiedOdaPositionalV1";
const EXPECTED_SOURCE_DWG: &str = "source.dwg";
const EXPECTED_SOURCE_DXF: &str = "source.dxf";
static WORKSPACE_SERIAL: AtomicU64 = AtomicU64::new(0);

/// Candidate ODA File Converter CLI configuration.
///
/// No output version is assumed. The positional argument profile is explicitly
/// unqualified until verified against the exact converter build in use.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConverterConfig {
    pub executable: PathBuf,
    pub executable_sha256: String,
    pub cli_profile: CliProfile,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CliProfile {
    ExperimentalUnqualifiedOdaPositionalV1 { output_version: String },
}

impl CliProfile {
    pub fn output_version(&self) -> &str {
        match self {
            Self::ExperimentalUnqualifiedOdaPositionalV1 { output_version } => output_version,
        }
    }

    pub fn name(&self) -> &'static str {
        PROFILE_NAME
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConversionDirection {
    DwgToDxf,
    DxfToDwg,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AdapterErrorKind {
    InvalidDisplayName,
    EmptySource,
    SourceTooLarge,
    InvalidDwgSignature,
    InvalidConfiguration,
    ConverterMissing,
    ConverterNotRegular,
    ConverterReparsePoint,
    ConverterHashMismatch,
    TempRootInvalid,
    WorkspaceCreationFailed,
    StagingFailed,
    DxfPreflightFailed,
    ProcessContainmentUnavailable,
    ProcessSpawnFailed,
    ProcessMonitorFailed,
    Timeout,
    OutputTooLarge,
    UnexpectedOutput,
    InvalidOutput,
    ConverterFailed,
}

#[derive(Clone, Debug, Serialize)]
pub struct AdapterError {
    pub kind: AdapterErrorKind,
    pub message: String,
    pub workspace_path: Option<PathBuf>,
    pub process: Option<ProcessReceipt>,
}

impl AdapterError {
    fn new(kind: AdapterErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            workspace_path: None,
            process: None,
        }
    }

    fn in_workspace(mut self, path: &Path) -> Self {
        self.workspace_path = Some(path.to_owned());
        self
    }

    fn with_process(mut self, process: ProcessReceipt) -> Self {
        self.process = Some(process);
        self
    }
}

impl std::fmt::Display for AdapterError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{:?}: {}", self.kind, self.message)
    }
}

impl std::error::Error for AdapterError {}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct ProcessReceipt {
    pub pid: u32,
    pub parent_pid: u32,
    /// Windows process creation FILETIME, when the platform API supplied it.
    pub creation_time_filetime_100ns: Option<u64>,
    pub started_unix_ms: u128,
    pub elapsed_ms: u128,
    pub exit_code: Option<i32>,
    pub timed_out: bool,
    /// True when the adapter observed the converter's direct process exit.
    pub owned_process_stopped: bool,
    /// True only when the child was assigned to a Windows Job Object before its
    /// initial thread was resumed. Other platforms report false.
    pub process_tree_contained: bool,
    /// Whether the contained process tree had exited before the receipt returned.
    pub process_tree_stopped: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct ConversionReceipt {
    pub direction: ConversionDirection,
    pub source_display_name: String,
    pub source_sha256: String,
    pub converted_sha256: String,
    pub source_bytes: usize,
    pub converted_bytes: usize,
    pub source_dwg_signature_version: Option<String>,
    pub converted_dwg_signature_version: Option<String>,
    /// The DWG check recognizes only the six-byte file signature; it is not a
    /// structural DWG validation.
    pub dwg_validation: DwgValidationLevel,
    /// Parse/loss/unit summary for whichever side of the conversion is DXF.
    /// Success means the bounded DXF parser accepted the file, not that the
    /// resulting entities are applicable to a drawing.
    pub dxf_preflight: DxfPreflightSummary,
    pub executable_path: PathBuf,
    pub executable_sha256: String,
    pub cli_profile: String,
    pub output_version: String,
    /// Exact non-executable argv supplied to `Command`; no shell quoting is used.
    pub argv: Vec<String>,
    pub workspace_path: PathBuf,
    pub process: ProcessReceipt,
    pub fidelity_warning: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DwgValidationLevel {
    SignatureOnly,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DxfPreflightSummary {
    pub dxf_sha256: String,
    pub loss_report: LossReport,
    pub decision_required: bool,
    pub can_apply: bool,
}

#[derive(Clone, Debug)]
pub struct ConversionResult {
    pub bytes: Vec<u8>,
    pub receipt: ConversionReceipt,
}

/// Convert one bounded DWG byte snapshot to a bounded ASCII DXF.
pub fn convert_dwg_to_dxf(
    original_bytes: &[u8],
    original_display_name: &str,
    allowed_temp_root: &Path,
    config: &ConverterConfig,
) -> Result<ConversionResult, AdapterError> {
    convert(
        original_bytes,
        original_display_name,
        allowed_temp_root,
        config,
        ConversionDirection::DwgToDxf,
    )
}

/// Convert one bounded ASCII DXF byte snapshot to a bounded DWG.
pub fn convert_dxf_to_dwg(
    original_bytes: &[u8],
    original_display_name: &str,
    allowed_temp_root: &Path,
    config: &ConverterConfig,
) -> Result<ConversionResult, AdapterError> {
    convert(
        original_bytes,
        original_display_name,
        allowed_temp_root,
        config,
        ConversionDirection::DxfToDwg,
    )
}

fn convert(
    original_bytes: &[u8],
    original_display_name: &str,
    allowed_temp_root: &Path,
    config: &ConverterConfig,
    direction: ConversionDirection,
) -> Result<ConversionResult, AdapterError> {
    validate_display_name(original_display_name, direction)?;
    validate_source_size(original_bytes)?;
    let source_sha256 = sha256_hex(original_bytes);
    let (source_dwg_signature_version, source_dxf_preflight) = match direction {
        ConversionDirection::DwgToDxf => (Some(parse_dwg_signature(original_bytes)?), None),
        ConversionDirection::DxfToDwg => (None, Some(preflight_dxf(original_bytes)?)),
    };
    validate_profile(&config.cli_profile)?;
    let verified_executable = verify_executable(config)?;
    let workspace = create_workspace(allowed_temp_root)?;
    let (input_name, output_name, output_type, filter) = match direction {
        ConversionDirection::DwgToDxf => (
            EXPECTED_SOURCE_DWG,
            EXPECTED_SOURCE_DXF,
            "DXF",
            "*.dwg",
        ),
        ConversionDirection::DxfToDwg => (
            EXPECTED_SOURCE_DXF,
            EXPECTED_SOURCE_DWG,
            "DWG",
            "*.dxf",
        ),
    };
    let input_path = workspace.join("input").join(input_name);
    let output_path = workspace.join("out").join(output_name);
    stage_source(original_bytes, &input_path).map_err(|error| {
        AdapterError::new(AdapterErrorKind::StagingFailed, error.to_string())
            .in_workspace(&workspace)
    })?;
    verify_staged_source(&input_path, original_bytes.len(), &source_sha256).map_err(|message| {
        AdapterError::new(AdapterErrorKind::StagingFailed, message).in_workspace(&workspace)
    })?;

    let argv = candidate_arguments(
        &workspace.join("input"),
        &workspace.join("out"),
        config.cli_profile.output_version(),
        output_type,
        filter,
    )?;
    let argv_receipt = argv
        .iter()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    let process = run_converter(
        &verified_executable.canonical_path,
        &verified_executable.file,
        &argv,
        &workspace,
        &workspace.join("input"),
        &workspace.join("out"),
        input_name,
        original_bytes.len(),
        output_name,
        ProcessLimits {
            deadline: CONVERTER_DEADLINE,
            output_bytes: MAX_CONVERTED_BYTES,
            secondary_output: None,
            input_request: None,
            worker_memory_bytes: None,
        },
    )
    .map_err(|mut error| {
        error.workspace_path = Some(workspace.clone());
        error
    })?;
    verify_staged_source(&input_path, original_bytes.len(), &source_sha256).map_err(|message| {
        AdapterError::new(
            AdapterErrorKind::InvalidOutput,
            format!("converter changed the staged source copy: {message}"),
        )
        .in_workspace(&workspace)
        .with_process(process.clone())
    })?;
    let converted_bytes = read_converted_output(&output_path).map_err(|error| {
        AdapterError::new(AdapterErrorKind::InvalidOutput, error.to_string())
            .in_workspace(&workspace)
            .with_process(process.clone())
    })?;
    let (converted_dwg_signature_version, dxf_preflight) = match direction {
        ConversionDirection::DwgToDxf => {
            let preflight = preflight_dxf(&converted_bytes).map_err(|mut error| {
                error.message = format!(
                    "converted DXF failed the bounded ASCII import preflight: {}",
                    error.message
                );
                error.in_workspace(&workspace).with_process(process.clone())
            })?;
            (None, preflight)
        }
        ConversionDirection::DxfToDwg => {
            let signature = parse_dwg_signature(&converted_bytes).map_err(|error| {
                AdapterError::new(
                    AdapterErrorKind::InvalidOutput,
                    format!("converted file has no supported DWG signature: {error}"),
                )
                .in_workspace(&workspace)
                .with_process(process.clone())
            })?;
            let preflight = source_dxf_preflight.ok_or_else(|| {
                AdapterError::new(
                    AdapterErrorKind::ProcessMonitorFailed,
                    "internal conversion direction lost its source DXF preflight",
                )
            })?;
            (Some(signature), preflight)
        }
    };
    let converted_sha256 = sha256_hex(&converted_bytes);
    let receipt = ConversionReceipt {
        direction,
        source_display_name: original_display_name.to_owned(),
        source_sha256,
        converted_sha256,
        source_bytes: original_bytes.len(),
        converted_bytes: converted_bytes.len(),
        source_dwg_signature_version,
        converted_dwg_signature_version,
        dwg_validation: DwgValidationLevel::SignatureOnly,
        dxf_preflight,
        executable_path: verified_executable.canonical_path,
        executable_sha256: verified_executable.sha256,
        cli_profile: config.cli_profile.name().to_owned(),
        output_version: config.cli_profile.output_version().to_owned(),
        argv: argv_receipt,
        workspace_path: workspace,
        process,
        fidelity_warning: FIDELITY_WARNING,
    };
    Ok(ConversionResult {
        bytes: converted_bytes,
        receipt,
    })
}

fn validate_display_name(
    display_name: &str,
    direction: ConversionDirection,
) -> Result<(), AdapterError> {
    let extension = match direction {
        ConversionDirection::DwgToDxf => "dwg",
        ConversionDirection::DxfToDwg => "dxf",
    };
    let path = Path::new(display_name);
    let safe_filename = path.components().count() == 1
        && matches!(path.components().next(), Some(Component::Normal(_)))
        && path.file_name().is_some()
        && path
            .extension()
            .and_then(|value| value.to_str())
            .is_some_and(|value| value.eq_ignore_ascii_case(extension));
    if !safe_filename
        || display_name.trim().is_empty()
        || display_name.len() > 256
        || display_name.contains('\0')
        || display_name.contains('/')
        || display_name.contains('\\')
    {
        return Err(AdapterError::new(
            AdapterErrorKind::InvalidDisplayName,
            format!("display name must be a filename ending in .{extension}"),
        ));
    }
    Ok(())
}

fn validate_profile(profile: &CliProfile) -> Result<(), AdapterError> {
    let version = profile.output_version();
    let digits = version.strip_prefix("ACAD").unwrap_or_default();
    if digits.is_empty()
        || digits.len() > 4
        || !digits.bytes().all(|byte| byte.is_ascii_digit())
    {
        return Err(AdapterError::new(
            AdapterErrorKind::InvalidConfiguration,
            "candidate output_version must be an explicit ACAD version token such as ACAD2018",
        ));
    }
    Ok(())
}

fn validate_source_size(bytes: &[u8]) -> Result<(), AdapterError> {
    if bytes.is_empty() {
        return Err(AdapterError::new(
            AdapterErrorKind::EmptySource,
            "source bytes are empty",
        ));
    }
    if bytes.len() > MAX_SOURCE_BYTES {
        return Err(AdapterError::new(
            AdapterErrorKind::SourceTooLarge,
            format!(
                "source exceeds the {MAX_SOURCE_BYTES}-byte adapter limit: {}",
                bytes.len()
            ),
        ));
    }
    Ok(())
}

fn parse_dwg_signature(bytes: &[u8]) -> Result<String, AdapterError> {
    let signature = bytes.get(..6).ok_or_else(|| {
        AdapterError::new(
            AdapterErrorKind::InvalidDwgSignature,
            "DWG is shorter than its six-byte signature",
        )
    })?;
    if signature.len() != 6
        || &signature[..2] != b"AC"
        || !signature[2..].iter().all(u8::is_ascii_digit)
    {
        return Err(AdapterError::new(
            AdapterErrorKind::InvalidDwgSignature,
            "DWG signature must be six ASCII bytes in the ACdddd form",
        ));
    }
    Ok(String::from_utf8_lossy(signature).into_owned())
}

fn preflight_dxf(bytes: &[u8]) -> Result<DxfPreflightSummary, AdapterError> {
    if bytes.len() > MAX_CONVERTED_BYTES {
        return Err(AdapterError::new(
            AdapterErrorKind::OutputTooLarge,
            format!("DXF exceeds the {MAX_CONVERTED_BYTES}-byte adapter limit"),
        ));
    }
    let preview = import_preview(
        bytes,
        &ImportOptions {
            source_name: "source.dxf".into(),
            unit_override: None,
            accept_critical_losses: false,
        },
    )
    .map_err(|message| {
        AdapterError::new(
            AdapterErrorKind::DxfPreflightFailed,
            format!("bounded ASCII DXF preflight failed: {message}"),
        )
    })?;
    if preview.source_hash != sha256_hex(bytes) {
        return Err(AdapterError::new(
            AdapterErrorKind::DxfPreflightFailed,
            "DXF preflight digest disagrees with the supplied bytes",
        ));
    }
    Ok(DxfPreflightSummary {
        dxf_sha256: preview.source_hash,
        loss_report: preview.report,
        decision_required: preview.decision_required,
        can_apply: preview.can_apply,
    })
}

fn candidate_arguments(
    input_dir: &Path,
    output_dir: &Path,
    output_version: &str,
    output_type: &str,
    input_filter: &str,
) -> Result<Vec<OsString>, AdapterError> {
    if output_version.is_empty()
        || output_version.contains('\0')
        || output_type.contains('\0')
        || input_filter.contains('\0')
    {
        return Err(AdapterError::new(
            AdapterErrorKind::InvalidConfiguration,
            "candidate CLI argument contains an invalid NUL byte",
        ));
    }
    Ok(vec![
        input_dir.as_os_str().to_owned(),
        output_dir.as_os_str().to_owned(),
        OsString::from(output_version),
        OsString::from(output_type),
        OsString::from("0"), // recursion disabled
        OsString::from("0"), // audit/repair disabled
        OsString::from(input_filter),
    ])
}

#[derive(Debug)]
struct VerifiedExecutable {
    canonical_path: PathBuf,
    sha256: String,
    /// Held open through process creation to narrow replacement races.
    file: File,
}

fn verify_executable(config: &ConverterConfig) -> Result<VerifiedExecutable, AdapterError> {
    validate_profile(&config.cli_profile)?;
    verify_pinned_file(&config.executable, &config.executable_sha256)
}

fn verify_pinned_file(path: &Path, expected_sha256: &str) -> Result<VerifiedExecutable, AdapterError> {
    if !path.is_absolute()
        || path
            .components()
            .any(|part| matches!(part, Component::ParentDir))
        || !is_sha256_hex(expected_sha256)
    {
        return Err(AdapterError::new(
            AdapterErrorKind::InvalidConfiguration,
            "converter config requires an absolute path without parent traversal and a 64-digit SHA-256",
        ));
    }
    if !path.exists() {
        return Err(AdapterError::new(
            AdapterErrorKind::ConverterMissing,
            format!(
                "configured converter does not exist: {}",
                path.display()
            ),
        ));
    }
    reject_reparse_components(path).map_err(|message| {
        AdapterError::new(AdapterErrorKind::ConverterReparsePoint, message)
    })?;
    let canonical_path = path.canonicalize().map_err(|error| {
        let kind = if error.kind() == std::io::ErrorKind::NotFound {
            AdapterErrorKind::ConverterMissing
        } else {
            AdapterErrorKind::InvalidConfiguration
        };
        AdapterError::new(kind, format!("converter executable path: {error}"))
    })?;
    reject_reparse_components(&canonical_path)
        .map_err(|message| AdapterError::new(AdapterErrorKind::ConverterReparsePoint, message))?;

    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // Permit another read-only image open; deny writes and delete/rename
        // while the validated executable is held through process creation.
        options.share_mode(0x0000_0001);
    }
    let mut file = options.open(&canonical_path).map_err(|error| {
        AdapterError::new(
            AdapterErrorKind::ConverterMissing,
            format!("cannot open configured converter executable: {error}"),
        )
    })?;
    let before = file.metadata().map_err(|error| {
        AdapterError::new(AdapterErrorKind::InvalidConfiguration, error.to_string())
    })?;
    if !before.is_file() {
        return Err(AdapterError::new(
            AdapterErrorKind::ConverterNotRegular,
            "configured converter is not a regular file",
        ));
    }
    let actual_sha = hash_reader(&mut file).map_err(|error| {
        AdapterError::new(AdapterErrorKind::InvalidConfiguration, error.to_string())
    })?;
    let after = file.metadata().map_err(|error| {
        AdapterError::new(AdapterErrorKind::InvalidConfiguration, error.to_string())
    })?;
    if before.len() != after.len() || !actual_sha.eq_ignore_ascii_case(expected_sha256) {
        return Err(AdapterError::new(
            AdapterErrorKind::ConverterHashMismatch,
            "configured converter SHA-256 or stable file size does not match",
        ));
    }
    Ok(VerifiedExecutable {
        canonical_path,
        sha256: actual_sha,
        file,
    })
}

fn hash_reader(file: &mut File) -> std::io::Result<String> {
    file.seek(SeekFrom::Start(0))?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

fn create_workspace(allowed_temp_root: &Path) -> Result<PathBuf, AdapterError> {
    if !allowed_temp_root.is_absolute()
        || allowed_temp_root
            .components()
            .any(|part| matches!(part, Component::ParentDir))
    {
        return Err(AdapterError::new(
            AdapterErrorKind::TempRootInvalid,
            "allowed temp root must be an absolute path without parent traversal",
        ));
    }
    reject_reparse_components(allowed_temp_root).map_err(|message| {
        AdapterError::new(AdapterErrorKind::TempRootInvalid, message)
    })?;
    let root = allowed_temp_root.canonicalize().map_err(|error| {
        AdapterError::new(
            AdapterErrorKind::TempRootInvalid,
            format!("cannot resolve allowed temp root: {error}"),
        )
    })?;
    let metadata = fs::symlink_metadata(&root).map_err(|error| {
        AdapterError::new(AdapterErrorKind::TempRootInvalid, error.to_string())
    })?;
    if !metadata.is_dir() {
        return Err(AdapterError::new(
            AdapterErrorKind::TempRootInvalid,
            "allowed temp root must be an existing directory",
        ));
    }

    for _ in 0..64 {
        let serial = WORKSPACE_SERIAL.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let workspace = root.join(format!(
            "cad-interop-{}-{nanos}-{serial}",
            std::process::id()
        ));
        match fs::create_dir(&workspace) {
            Ok(()) => {
                let setup = (|| -> std::io::Result<()> {
                    fs::create_dir(workspace.join("input"))?;
                    fs::create_dir(workspace.join("out"))?;
                    Ok(())
                })();
                if let Err(error) = setup {
                    return Err(AdapterError::new(
                        AdapterErrorKind::WorkspaceCreationFailed,
                        format!("could not create fresh input/out directories: {error}"),
                    )
                    .in_workspace(&workspace));
                }
                reject_reparse_components(&workspace).map_err(|message| {
                    AdapterError::new(AdapterErrorKind::WorkspaceCreationFailed, message)
                        .in_workspace(&workspace)
                })?;
                let input_meta = fs::symlink_metadata(workspace.join("input")).map_err(|error| {
                    AdapterError::new(AdapterErrorKind::WorkspaceCreationFailed, error.to_string())
                        .in_workspace(&workspace)
                })?;
                let output_meta = fs::symlink_metadata(workspace.join("out")).map_err(|error| {
                    AdapterError::new(AdapterErrorKind::WorkspaceCreationFailed, error.to_string())
                        .in_workspace(&workspace)
                })?;
                if !input_meta.is_dir() || !output_meta.is_dir() {
                    return Err(AdapterError::new(
                        AdapterErrorKind::WorkspaceCreationFailed,
                        "new input/out paths are not directories",
                    )
                    .in_workspace(&workspace));
                }
                return Ok(workspace);
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => {
                return Err(AdapterError::new(
                    AdapterErrorKind::WorkspaceCreationFailed,
                    format!("cannot create a fresh workspace: {error}"),
                ));
            }
        }
    }
    Err(AdapterError::new(
        AdapterErrorKind::WorkspaceCreationFailed,
        "could not allocate a unique workspace after 64 attempts",
    ))
}

fn stage_source(bytes: &[u8], path: &Path) -> std::io::Result<()> {
    let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    reject_reparse_components(path).map_err(io_error)?;
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_file() || metadata.len() != bytes.len() as u64 {
        return Err(io_error("staged source has unexpected type or size"));
    }
    Ok(())
}

fn read_converted_output(path: &Path) -> std::io::Result<Vec<u8>> {
    read_bounded_output(path, MAX_CONVERTED_BYTES)
}

fn read_bounded_output(path: &Path, max_bytes: usize) -> std::io::Result<Vec<u8>> {
    reject_reparse_components(path).map_err(io_error)?;
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_file() {
        return Err(io_error("converter output is not a regular file"));
    }
    if metadata.len() == 0 || metadata.len() > max_bytes as u64 {
        return Err(io_error(format!(
            "converter output size is outside 1..={max_bytes} bytes"
        )));
    }
    let file = File::open(path)?;
    let opened = file.metadata()?;
    if !opened.is_file() || opened.len() != metadata.len() {
        return Err(io_error(
            "converter output changed type or size before opening",
        ));
    }
    let mut bytes = Vec::with_capacity(opened.len() as usize);
    file.take(max_bytes as u64 + 1)
        .read_to_end(&mut bytes)?;
    let after_read = fs::metadata(path)?;
    if bytes.is_empty()
        || bytes.len() > max_bytes
        || bytes.len() as u64 != opened.len()
        || after_read.len() != opened.len()
    {
        return Err(io_error(
            "converter output changed or exceeded its byte budget while being read",
        ));
    }
    Ok(bytes)
}

fn verify_staged_source(path: &Path, expected_bytes: usize, expected_sha256: &str) -> Result<(), String> {
    inspect_staged_input(path, expected_bytes)?;
    let mut file = File::open(path).map_err(|error| error.to_string())?;
    let mut hasher = Sha256::new();
    let read = std::io::copy(
        &mut (&mut file).take(expected_bytes as u64 + 1),
        &mut DigestSink(&mut hasher),
    )
    .map_err(|error| error.to_string())?;
    if read != expected_bytes as u64 || format!("{:x}", hasher.finalize()) != expected_sha256 {
        return Err("staged source digest changed".into());
    }
    Ok(())
}

struct DigestSink<'a>(&'a mut Sha256);

impl Write for DigestSink<'_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.update(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn inspect_staged_input(path: &Path, expected_bytes: usize) -> Result<(), String> {
    reject_reparse_components(path)?;
    let metadata = fs::symlink_metadata(path).map_err(|error| error.to_string())?;
    if !metadata.is_file() || metadata.len() != expected_bytes as u64 {
        return Err("staged source type or byte size changed".into());
    }
    let mut entries = fs::read_dir(path.parent().ok_or("staged source has no parent")?)
        .map_err(|error| error.to_string())?;
    let first = entries
        .next()
        .ok_or("staged input directory is empty")?
        .map_err(|error| error.to_string())?;
    if first.file_name().as_os_str() != path.file_name().ok_or("staged source has no filename")? {
        return Err("staged input directory contains an unexpected entry".into());
    }
    if entries.next().is_some() {
        return Err("staged input directory contains more than one entry".into());
    }
    Ok(())
}

fn inspect_workspace_root(workspace: &Path) -> Result<(), AdapterError> {
    let entries = fs::read_dir(workspace).map_err(|error| {
        AdapterError::new(
            AdapterErrorKind::ProcessMonitorFailed,
            format!("cannot inspect converter workspace: {error}"),
        )
    })?;
    let mut names = entries
        .map(|entry| {
            entry
                .map(|value| value.file_name())
                .map_err(|error| {
                    AdapterError::new(AdapterErrorKind::ProcessMonitorFailed, error.to_string())
                })
        })
        .collect::<Result<Vec<_>, _>>()?;
    names.sort();
    if names != vec![std::ffi::OsString::from("input"), std::ffi::OsString::from("out")] {
        return Err(AdapterError::new(
            AdapterErrorKind::UnexpectedOutput,
            "converter workspace must contain only the input and out directories",
        ));
    }
    Ok(())
}

#[derive(Clone, Copy)]
struct OutputSnapshot {
    present: bool,
    bytes: u64,
}

fn inspect_output_dir(
    output_dir: &Path,
    expected_name: &str,
    output_limit: usize,
    secondary: Option<(&str, usize)>,
) -> Result<OutputSnapshot, AdapterError> {
    reject_reparse_components(output_dir).map_err(|message| {
        AdapterError::new(AdapterErrorKind::UnexpectedOutput, message)
    })?;
    let mut bytes = None;
    for entry in fs::read_dir(output_dir).map_err(|error| {
        AdapterError::new(
            AdapterErrorKind::ProcessMonitorFailed,
            format!("cannot inspect converter output directory: {error}"),
        )
    })? {
        let entry = entry.map_err(|error| {
            AdapterError::new(AdapterErrorKind::ProcessMonitorFailed, error.to_string())
        })?;
        let name = entry.file_name();
        let primary = name == std::ffi::OsStr::new(expected_name);
        let limit = if primary {
            output_limit
        } else if let Some((_, limit)) = secondary.filter(|(other, _)| name == std::ffi::OsStr::new(other)) {
            limit
        } else {
            return Err(AdapterError::new(
                AdapterErrorKind::UnexpectedOutput,
                format!("converter created an unexpected output entry {name:?}"),
            ));
        };
        reject_reparse_components(&entry.path()).map_err(|message| {
            AdapterError::new(AdapterErrorKind::UnexpectedOutput, message)
        })?;
        let metadata = fs::symlink_metadata(entry.path()).map_err(|error| {
            AdapterError::new(AdapterErrorKind::ProcessMonitorFailed, error.to_string())
        })?;
        if !metadata.is_file() {
            return Err(AdapterError::new(
                AdapterErrorKind::UnexpectedOutput,
                "converter output entry is not a regular file",
            ));
        }
        if metadata.len() > limit as u64 {
            return Err(AdapterError::new(
                AdapterErrorKind::OutputTooLarge,
                format!("converter output {name:?} exceeds the {limit}-byte limit"),
            ));
        }
        if primary {
            bytes = Some(metadata.len());
        }
    }
    Ok(OutputSnapshot {
        present: bytes.is_some(),
        bytes: bytes.unwrap_or(0),
    })
}

struct ProcessLimits<'a> {
    deadline: Duration,
    output_bytes: usize,
    secondary_output: Option<(&'a str, usize)>,
    input_request: Option<&'a [u8]>,
    worker_memory_bytes: Option<usize>,
}

fn run_converter(
    executable: &Path,
    _held_executable: &File,
    argv: &[OsString],
    workspace: &Path,
    input_dir: &Path,
    output_dir: &Path,
    expected_input_name: &str,
    expected_input_bytes: usize,
    expected_output_name: &str,
    limits: ProcessLimits<'_>,
) -> Result<ProcessReceipt, AdapterError> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        if workspace.as_os_str().encode_wide().count() >= 260 {
            return Err(AdapterError::new(
                AdapterErrorKind::TempRootInvalid,
                "worker job exceeds the Windows current-directory limit; use a shorter job root",
            ));
        }
    }
    let mut command = Command::new(executable);
    command
        .args(argv)
        .current_dir(workspace)
        .stdin(if limits.input_request.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if limits.input_request.is_some() {
        for key in [
            "DOTNET_STARTUP_HOOKS",
            "DOTNET_ADDITIONAL_DEPS",
            "DOTNET_SHARED_STORE",
            "DOTNET_SERVICING",
            "DOTNET_ENABLE_PROFILING",
            "CORECLR_ENABLE_PROFILING",
        ] {
            command.env_remove(key);
        }
    }

    #[cfg(windows)]
    let job = windows_process::KillOnCloseJob::new(limits.worker_memory_bytes).map_err(|message| {
        AdapterError::new(
            AdapterErrorKind::ProcessContainmentUnavailable,
            format!("cannot prepare owned converter Job Object: {message}"),
        )
    })?;

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_SUSPENDED: u32 = 0x0000_0004;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command
            .creation_flags(CREATE_SUSPENDED | CREATE_NO_WINDOW);
    }

    let started_unix_ms = unix_time_millis();
    let started = Instant::now();
    let mut child = command.spawn().map_err(|error| {
        AdapterError::new(
            AdapterErrorKind::ProcessSpawnFailed,
            format!("could not start the configured converter: {error}"),
        )
    })?;
    let pid = child.id();

    #[cfg(windows)]
    let process_start = match job.assign_and_resume(pid, executable) {
        Ok(identity) => identity,
        Err(message) => {
            let _ = child.kill();
            let (status, owned_process_stopped) =
                wait_child_bounded(&mut child, PROCESS_CLEANUP_WAIT);
            let receipt = ProcessReceipt {
                pid,
                parent_pid: std::process::id(),
                creation_time_filetime_100ns: None,
                started_unix_ms,
                elapsed_ms: started.elapsed().as_millis(),
                exit_code: status.and_then(|value| value.code()),
                timed_out: false,
                owned_process_stopped,
                process_tree_contained: false,
                process_tree_stopped: false,
            };
            return Err(AdapterError::new(
                AdapterErrorKind::ProcessContainmentUnavailable,
                format!(
                    "converter was not resumed because job ownership failed: {message}; direct process stopped: {owned_process_stopped}"
                ),
            )
            .with_process(receipt));
        }
    };

    #[cfg(not(windows))]
    let process_start = ProcessStartIdentity {
        creation_time_filetime_100ns: None,
        process_tree_contained: false,
    };

    let deadline = started + limits.deadline;
    let mut exit_status: Option<ExitStatus> = None;
    let mut failure: Option<(AdapterErrorKind, String, bool)> = None;
    if let Some(request) = limits.input_request {
        let result = child.stdin.take().ok_or_else(|| io_error("worker stdin unavailable"))
            .and_then(|mut stdin| stdin.write_all(request));
        if let Err(error) = result {
            failure = Some((AdapterErrorKind::ProcessMonitorFailed, format!("could not submit worker request: {error}"), false));
        }
    }
    while failure.is_none() {
        if let Err(error) = inspect_workspace_root(workspace) {
            failure = Some((error.kind, error.message, false));
            break;
        }
        if let Err(message) = inspect_staged_input(
            &input_dir.join(expected_input_name),
            expected_input_bytes,
        ) {
            failure = Some((
                AdapterErrorKind::UnexpectedOutput,
                format!("staged input changed during conversion: {message}"),
                false,
            ));
            break;
        }
        if let Err(error) = inspect_output_dir(output_dir, expected_output_name, limits.output_bytes, limits.secondary_output) {
            failure = Some((error.kind, error.message, false));
            break;
        }
        if exit_status.is_none() {
            match child.try_wait() {
                Ok(status) => exit_status = status,
                Err(error) => {
                    failure = Some((
                        AdapterErrorKind::ProcessMonitorFailed,
                        format!("could not query converter exit status: {error}"),
                        false,
                    ));
                    break;
                }
            }
        }
        #[cfg(windows)]
        let tree_empty = match job.active_process_count() {
            Ok(count) => count == 0,
            Err(error) => {
                failure = Some((
                    AdapterErrorKind::ProcessMonitorFailed,
                    format!("could not inspect converter Job Object: {error}"),
                    false,
                ));
                break;
            }
        };
        #[cfg(not(windows))]
        let tree_empty = exit_status.is_some();

        if exit_status.is_some() && tree_empty {
            break;
        }
        if Instant::now() >= deadline {
            failure = Some((
                AdapterErrorKind::Timeout,
                format!("converter exceeded the {} second deadline", limits.deadline.as_secs()),
                true,
            ));
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }

    if let Some((kind, message, timed_out)) = failure {
        #[cfg(windows)]
        job.terminate();
        let _ = child.kill();
        let (waited_status, owned_process_stopped) = match exit_status {
            Some(status) => (Some(status), true),
            None => wait_child_bounded(&mut child, PROCESS_CLEANUP_WAIT),
        };
        #[cfg(windows)]
        let process_tree_stopped = process_start.process_tree_contained
            && owned_process_stopped
            && job.wait_until_empty(PROCESS_CLEANUP_WAIT);
        #[cfg(not(windows))]
        let process_tree_stopped = false;
        let receipt = ProcessReceipt {
            pid,
            parent_pid: std::process::id(),
            creation_time_filetime_100ns: process_start.creation_time_filetime_100ns,
            started_unix_ms,
            elapsed_ms: started.elapsed().as_millis(),
            exit_code: waited_status.and_then(|status| status.code()),
            timed_out,
            owned_process_stopped,
            process_tree_contained: process_start.process_tree_contained,
            process_tree_stopped,
        };
        return Err(AdapterError::new(
            kind,
            format!(
                "{message}; direct process stopped: {owned_process_stopped}; process tree stopped: {process_tree_stopped}"
            ),
        )
        .with_process(receipt));
    }

    let status = match exit_status {
        Some(status) => status,
        None => {
            #[cfg(windows)]
            job.terminate();
            let (status, owned_process_stopped) =
                wait_child_bounded(&mut child, PROCESS_CLEANUP_WAIT);
            #[cfg(windows)]
            let process_tree_stopped = process_start.process_tree_contained
                && owned_process_stopped
                && job.wait_until_empty(PROCESS_CLEANUP_WAIT);
            #[cfg(not(windows))]
            let process_tree_stopped = false;
            let receipt = ProcessReceipt {
                pid,
                parent_pid: std::process::id(),
                creation_time_filetime_100ns: process_start.creation_time_filetime_100ns,
                started_unix_ms,
                elapsed_ms: started.elapsed().as_millis(),
                exit_code: status.and_then(|value| value.code()),
                timed_out: false,
                owned_process_stopped,
                process_tree_contained: process_start.process_tree_contained,
                process_tree_stopped,
            };
            return Err(AdapterError::new(
                AdapterErrorKind::ProcessMonitorFailed,
                "converter exit was not observed before bounded cleanup; stopped flags report the observed state",
            )
            .with_process(receipt));
        }
    };
    #[cfg(windows)]
    let process_tree_stopped = job.active_process_count().is_ok_and(|count| count == 0);
    #[cfg(not(windows))]
    let process_tree_stopped = false;
    let mut receipt = ProcessReceipt {
        pid,
        parent_pid: std::process::id(),
        creation_time_filetime_100ns: process_start.creation_time_filetime_100ns,
        started_unix_ms,
        elapsed_ms: started.elapsed().as_millis(),
        exit_code: status.code(),
        timed_out: false,
        owned_process_stopped: true,
        process_tree_contained: process_start.process_tree_contained,
        process_tree_stopped,
    };
    if process_start.process_tree_contained && !process_tree_stopped {
        #[cfg(windows)]
        {
            job.terminate();
            receipt.process_tree_stopped = job.wait_until_empty(PROCESS_CLEANUP_WAIT);
        }
        return Err(AdapterError::new(
            AdapterErrorKind::ProcessMonitorFailed,
            format!(
                "converter's owned process tree did not stop within bounded cleanup; process tree stopped: {}",
                receipt.process_tree_stopped
            ),
        )
        .with_process(receipt));
    }
    if !status.success() {
        return Err(AdapterError::new(
            AdapterErrorKind::ConverterFailed,
            format!("converter exited with status {status}"),
        )
        .with_process(receipt));
    }
    let final_snapshot = inspect_output_dir(output_dir, expected_output_name, limits.output_bytes, limits.secondary_output)
        .map_err(|mut error| {
            error.process = Some(receipt.clone());
            error
        })?;
    if !final_snapshot.present || final_snapshot.bytes == 0 {
        return Err(AdapterError::new(
            AdapterErrorKind::InvalidOutput,
            "converter exited successfully but did not create the expected output file",
        )
        .with_process(receipt));
    }
    Ok(receipt)
}

#[derive(Clone, Copy)]
struct ProcessStartIdentity {
    creation_time_filetime_100ns: Option<u64>,
    process_tree_contained: bool,
}

fn wait_child_bounded(
    child: &mut Child,
    timeout: Duration,
) -> (Option<ExitStatus>, bool) {
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return (Some(status), true),
            Ok(None) => {}
            Err(_) => return (None, false),
        }
        if Instant::now() >= deadline {
            return (None, false);
        }
        thread::sleep(Duration::from_millis(20));
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

#[derive(Debug)]
struct AdapterIoError(String);

impl std::fmt::Display for AdapterIoError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for AdapterIoError {}

fn io_error(message: impl Into<String>) -> std::io::Error {
    std::io::Error::other(AdapterIoError(message.into()))
}

fn is_sha256_hex(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn unix_time_millis() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
}

fn reject_reparse_components(path: &Path) -> Result<(), String> {
    if !path.is_absolute() {
        return Err(format!("path is not absolute: {}", path.display()));
    }
    for ancestor in path.ancestors().filter(|part| part.is_absolute()) {
        let metadata = fs::symlink_metadata(ancestor)
            .map_err(|error| format!("cannot inspect path component {}: {error}", ancestor.display()))?;
        if platform_is_reparse_point(ancestor, &metadata)? {
            return Err(format!("reparse point is not allowed: {}", ancestor.display()));
        }
    }
    Ok(())
}

#[cfg(not(windows))]
fn platform_is_reparse_point(_path: &Path, metadata: &fs::Metadata) -> Result<bool, String> {
    Ok(metadata.file_type().is_symlink())
}

#[cfg(windows)]
fn platform_is_reparse_point(path: &Path, _metadata: &fs::Metadata) -> Result<bool, String> {
    windows_process::is_reparse_point(path)
}

#[cfg(windows)]
mod windows_process {
    use super::{Path, ProcessStartIdentity};
    use std::ffi::{OsStr, OsString, c_void};
    use std::mem::{size_of, zeroed};
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::path::PathBuf;
    use std::ptr::{null, null_mut};
    use std::thread;
    use std::time::{Duration, Instant};

    type Handle = *mut c_void;
    const INVALID_HANDLE_VALUE: Handle = -1isize as Handle;
    const FILE_READ_ATTRIBUTES: u32 = 0x0080;
    const FILE_SHARE_READ: u32 = 0x0001;
    const FILE_SHARE_WRITE: u32 = 0x0002;
    const FILE_SHARE_DELETE: u32 = 0x0004;
    const OPEN_EXISTING: u32 = 3;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
    const FILE_ATTRIBUTE_TAG_INFO_CLASS: i32 = 9;
    const JOBOBJECT_EXTENDED_LIMIT_INFORMATION_CLASS: i32 = 9;
    const JOBOBJECT_BASIC_ACCOUNTING_INFORMATION_CLASS: i32 = 1;
    const JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE: u32 = 0x0000_2000;
    const JOB_OBJECT_LIMIT_ACTIVE_PROCESS: u32 = 0x0000_0008;
    const JOB_OBJECT_LIMIT_PROCESS_MEMORY: u32 = 0x0000_0100;
    const TH32CS_SNAPTHREAD: u32 = 0x0000_0004;
    const THREAD_SUSPEND_RESUME: u32 = 0x0002;
    const PROCESS_SET_QUOTA: u32 = 0x0100;
    const PROCESS_TERMINATE: u32 = 0x0001;
    const PROCESS_QUERY_INFORMATION: u32 = 0x0400;
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;

    #[repr(C)]
    struct FileAttributeTagInfo {
        file_attributes: u32,
        reparse_tag: u32,
    }

    #[repr(C)]
    struct JobBasicLimitInformation {
        per_process_user_time_limit: i64,
        per_job_user_time_limit: i64,
        limit_flags: u32,
        minimum_working_set_size: usize,
        maximum_working_set_size: usize,
        active_process_limit: u32,
        affinity: usize,
        priority_class: u32,
        scheduling_class: u32,
    }

    #[repr(C)]
    struct IoCounters {
        read_operation_count: u64,
        write_operation_count: u64,
        other_operation_count: u64,
        read_transfer_count: u64,
        write_transfer_count: u64,
        other_transfer_count: u64,
    }

    #[repr(C)]
    struct JobExtendedLimitInformation {
        basic_limit_information: JobBasicLimitInformation,
        io_info: IoCounters,
        process_memory_limit: usize,
        job_memory_limit: usize,
        peak_process_memory_used: usize,
        peak_job_memory_used: usize,
    }

    #[repr(C)]
    struct JobBasicAccountingInformation {
        total_user_time: i64,
        total_kernel_time: i64,
        this_period_total_user_time: i64,
        this_period_total_kernel_time: i64,
        total_page_fault_count: u32,
        total_processes: u32,
        active_processes: u32,
        total_terminated_processes: u32,
    }

    #[repr(C)]
    struct ThreadEntry32 {
        size: u32,
        usage: u32,
        thread_id: u32,
        owner_process_id: u32,
        base_priority: i32,
        delta_priority: i32,
        flags: u32,
    }

    #[repr(C)]
    struct FileTime {
        low_date_time: u32,
        high_date_time: u32,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateFileW(
            file_name: *const u16,
            desired_access: u32,
            share_mode: u32,
            security_attributes: *const c_void,
            creation_disposition: u32,
            flags_and_attributes: u32,
            template_file: Handle,
        ) -> Handle;
        fn GetFileInformationByHandleEx(
            file: Handle,
            information_class: i32,
            information: *mut c_void,
            buffer_size: u32,
        ) -> i32;
        fn CreateJobObjectW(attributes: *const c_void, name: *const u16) -> Handle;
        fn SetInformationJobObject(
            job: Handle,
            information_class: i32,
            information: *const c_void,
            information_length: u32,
        ) -> i32;
        fn QueryInformationJobObject(
            job: Handle,
            information_class: i32,
            information: *mut c_void,
            information_length: u32,
            return_length: *mut u32,
        ) -> i32;
        fn TerminateJobObject(job: Handle, exit_code: u32) -> i32;
        fn AssignProcessToJobObject(job: Handle, process: Handle) -> i32;
        fn OpenProcess(desired_access: u32, inherit_handle: i32, process_id: u32) -> Handle;
        fn QueryFullProcessImageNameW(
            process: Handle,
            flags: u32,
            image_name: *mut u16,
            size: *mut u32,
        ) -> i32;
        fn GetProcessTimes(
            process: Handle,
            creation_time: *mut FileTime,
            exit_time: *mut FileTime,
            kernel_time: *mut FileTime,
            user_time: *mut FileTime,
        ) -> i32;
        fn CreateToolhelp32Snapshot(flags: u32, process_id: u32) -> Handle;
        fn Thread32First(snapshot: Handle, entry: *mut ThreadEntry32) -> i32;
        fn Thread32Next(snapshot: Handle, entry: *mut ThreadEntry32) -> i32;
        fn OpenThread(desired_access: u32, inherit_handle: i32, thread_id: u32) -> Handle;
        fn ResumeThread(thread: Handle) -> u32;
        fn CloseHandle(handle: Handle) -> i32;
    }

    pub(super) fn is_reparse_point(path: &Path) -> Result<bool, String> {
        let wide = wide_path(path.as_os_str());
        let handle = unsafe {
            CreateFileW(
                wide.as_ptr(),
                FILE_READ_ATTRIBUTES,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                null(),
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
                null_mut(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            return Err(format!(
                "cannot inspect reparse attributes for {}: {}",
                path.display(),
                std::io::Error::last_os_error()
            ));
        }
        let mut info = FileAttributeTagInfo {
            file_attributes: 0,
            reparse_tag: 0,
        };
        let ok = unsafe {
            GetFileInformationByHandleEx(
                handle,
                FILE_ATTRIBUTE_TAG_INFO_CLASS,
                (&mut info as *mut FileAttributeTagInfo).cast(),
                size_of::<FileAttributeTagInfo>() as u32,
            )
        };
        unsafe {
            CloseHandle(handle);
        }
        if ok == 0 {
            return Err(format!(
                "cannot read reparse attributes for {}: {}",
                path.display(),
                std::io::Error::last_os_error()
            ));
        }
        Ok(info.file_attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0)
    }

    pub(super) struct KillOnCloseJob {
        handle: Handle,
    }

    impl KillOnCloseJob {
        pub(super) fn new(worker_memory_bytes: Option<usize>) -> Result<Self, String> {
            let handle = unsafe { CreateJobObjectW(null(), null()) };
            if handle.is_null() || handle == INVALID_HANDLE_VALUE {
                return Err(std::io::Error::last_os_error().to_string());
            }
            let mut info: JobExtendedLimitInformation = unsafe { zeroed() };
            info.basic_limit_information.limit_flags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            if let Some(bytes) = worker_memory_bytes {
                info.basic_limit_information.limit_flags |=
                    JOB_OBJECT_LIMIT_ACTIVE_PROCESS | JOB_OBJECT_LIMIT_PROCESS_MEMORY;
                info.basic_limit_information.active_process_limit = 1;
                info.process_memory_limit = bytes;
            }
            let ok = unsafe {
                SetInformationJobObject(
                    handle,
                    JOBOBJECT_EXTENDED_LIMIT_INFORMATION_CLASS,
                    (&info as *const JobExtendedLimitInformation).cast(),
                    size_of::<JobExtendedLimitInformation>() as u32,
                )
            };
            if ok == 0 {
                let error = std::io::Error::last_os_error();
                unsafe { CloseHandle(handle) };
                return Err(error.to_string());
            }
            Ok(Self { handle })
        }

        pub(super) fn assign_and_resume(
            &self,
            pid: u32,
            expected_image: &Path,
        ) -> Result<ProcessStartIdentity, String> {
            let process = unsafe {
                OpenProcess(
                    PROCESS_SET_QUOTA
                        | PROCESS_TERMINATE
                        | PROCESS_QUERY_INFORMATION
                        | PROCESS_QUERY_LIMITED_INFORMATION,
                    0,
                    pid,
                )
            };
            if process.is_null() {
                return Err(std::io::Error::last_os_error().to_string());
            }
            let identity = (|| {
                let actual_image = query_image_path(process)?;
                let actual_canonical = actual_image.canonicalize().map_err(|error| error.to_string())?;
                let expected_canonical = expected_image
                    .canonicalize()
                    .map_err(|error| error.to_string())?;
                if !windows_path_eq(&actual_canonical, &expected_canonical) {
                    return Err(format!(
                        "child image path does not match configured executable: {}",
                        actual_canonical.display()
                    ));
                }
                let creation_time = query_creation_time(process)?;
                if unsafe { AssignProcessToJobObject(self.handle, process) } == 0 {
                    return Err(format!(
                        "cannot assign child to owned Job Object: {}",
                        std::io::Error::last_os_error()
                    ));
                }
                resume_initial_thread(pid)?;
                Ok(ProcessStartIdentity {
                    creation_time_filetime_100ns: Some(creation_time),
                    process_tree_contained: true,
                })
            })();
            unsafe {
                CloseHandle(process);
            }
            identity
        }

        pub(super) fn active_process_count(&self) -> Result<u32, String> {
            let mut info: JobBasicAccountingInformation = unsafe { zeroed() };
            let ok = unsafe {
                QueryInformationJobObject(
                    self.handle,
                    JOBOBJECT_BASIC_ACCOUNTING_INFORMATION_CLASS,
                    (&mut info as *mut JobBasicAccountingInformation).cast(),
                    size_of::<JobBasicAccountingInformation>() as u32,
                    null_mut(),
                )
            };
            if ok == 0 {
                Err(std::io::Error::last_os_error().to_string())
            } else {
                Ok(info.active_processes)
            }
        }

        pub(super) fn terminate(&self) {
            unsafe {
                TerminateJobObject(self.handle, 0xE000_0001);
            }
        }

        pub(super) fn wait_until_empty(&self, timeout: Duration) -> bool {
            let deadline = Instant::now() + timeout;
            loop {
                if self.active_process_count().is_ok_and(|count| count == 0) {
                    return true;
                }
                if Instant::now() >= deadline {
                    return false;
                }
                thread::sleep(Duration::from_millis(20));
            }
        }
    }

    impl Drop for KillOnCloseJob {
        fn drop(&mut self) {
            if !self.handle.is_null() && self.handle != INVALID_HANDLE_VALUE {
                unsafe {
                    CloseHandle(self.handle);
                }
            }
        }
    }

    fn query_image_path(process: Handle) -> Result<PathBuf, String> {
        let mut buffer = vec![0u16; 32_768];
        let mut length = buffer.len() as u32;
        let ok = unsafe {
            QueryFullProcessImageNameW(process, 0, buffer.as_mut_ptr(), &mut length)
        };
        if ok == 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
        Ok(PathBuf::from(OsString::from_wide(&buffer[..length as usize])))
    }

    fn query_creation_time(process: Handle) -> Result<u64, String> {
        let mut creation: FileTime = unsafe { zeroed() };
        let mut exit: FileTime = unsafe { zeroed() };
        let mut kernel: FileTime = unsafe { zeroed() };
        let mut user: FileTime = unsafe { zeroed() };
        let ok = unsafe { GetProcessTimes(process, &mut creation, &mut exit, &mut kernel, &mut user) };
        if ok == 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
        Ok(((creation.high_date_time as u64) << 32) | creation.low_date_time as u64)
    }

    fn resume_initial_thread(pid: u32) -> Result<(), String> {
        let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) };
        if snapshot == INVALID_HANDLE_VALUE {
            return Err(std::io::Error::last_os_error().to_string());
        }
        let result = (|| {
            let mut entry: ThreadEntry32 = unsafe { zeroed() };
            entry.size = size_of::<ThreadEntry32>() as u32;
            let mut thread_ids = Vec::new();
            let mut found = unsafe { Thread32First(snapshot, &mut entry) } != 0;
            while found {
                if entry.owner_process_id == pid {
                    thread_ids.push(entry.thread_id);
                }
                entry.size = size_of::<ThreadEntry32>() as u32;
                found = unsafe { Thread32Next(snapshot, &mut entry) } != 0;
            }
            if thread_ids.len() != 1 {
                return Err(format!(
                    "expected one suspended initial thread for child {pid}; found {}",
                    thread_ids.len()
                ));
            }
            let thread_handle = unsafe { OpenThread(THREAD_SUSPEND_RESUME, 0, thread_ids[0]) };
            if thread_handle.is_null() {
                return Err(std::io::Error::last_os_error().to_string());
            }
            let previous_count = unsafe { ResumeThread(thread_handle) };
            unsafe {
                CloseHandle(thread_handle);
            }
            if previous_count != 1 {
                return Err(if previous_count == u32::MAX {
                    std::io::Error::last_os_error().to_string()
                } else {
                    format!("unexpected initial thread suspend count {previous_count}")
                });
            }
            Ok(())
        })();
        unsafe {
            CloseHandle(snapshot);
        }
        result
    }

    fn wide_path(value: &OsStr) -> Vec<u16> {
        value.encode_wide().chain(std::iter::once(0)).collect()
    }

    fn windows_path_eq(left: &Path, right: &Path) -> bool {
        left.to_string_lossy()
            .eq_ignore_ascii_case(&right.to_string_lossy())
    }

}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> ConverterConfig {
        ConverterConfig {
            executable: PathBuf::from("unconfigured-oda-converter.exe"),
            executable_sha256: "a".repeat(64),
            cli_profile: CliProfile::ExperimentalUnqualifiedOdaPositionalV1 {
                output_version: "ACAD2018".into(),
            },
        }
    }

    #[test]
    fn command_arguments_are_fixed_and_shell_free_for_both_directions() {
        let cfg = config();
        let input = PathBuf::from(r"C:\temp\job\input");
        let output = PathBuf::from(r"C:\temp\job\out");
        let dwg = candidate_arguments(&input, &output, cfg.cli_profile.output_version(), "DXF", "*.dwg")
            .expect("candidate argv");
        let dxf = candidate_arguments(&input, &output, cfg.cli_profile.output_version(), "DWG", "*.dxf")
            .expect("candidate argv");
        let render = |args: Vec<OsString>| {
            args.into_iter()
                .map(|arg| arg.to_string_lossy().into_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            render(dwg),
            vec![
                r"C:\temp\job\input".to_owned(),
                r"C:\temp\job\out".to_owned(),
                "ACAD2018".to_owned(),
                "DXF".to_owned(),
                "0".to_owned(),
                "0".to_owned(),
                "*.dwg".to_owned()
            ]
        );
        assert_eq!(
            render(dxf),
            vec![
                r"C:\temp\job\input".to_owned(),
                r"C:\temp\job\out".to_owned(),
                "ACAD2018".to_owned(),
                "DWG".to_owned(),
                "0".to_owned(),
                "0".to_owned(),
                "*.dxf".to_owned()
            ]
        );
        assert_eq!(cfg.cli_profile.name(), "ExperimentalUnqualifiedOdaPositionalV1");
    }

    #[test]
    fn source_name_is_only_a_filename_with_expected_extension() {
        assert!(validate_display_name("assembly.dwg", ConversionDirection::DwgToDxf).is_ok());
        assert!(validate_display_name("assembly.dxf", ConversionDirection::DxfToDwg).is_ok());
        assert!(validate_display_name("../assembly.dwg", ConversionDirection::DwgToDxf).is_err());
        assert!(validate_display_name("assembly.dxf", ConversionDirection::DwgToDxf).is_err());
    }

    #[test]
    fn source_and_dwg_signature_limits_fail_closed() {
        let oversized = vec![0u8; MAX_SOURCE_BYTES + 1];
        assert_eq!(
            validate_source_size(&oversized)
                .expect_err("oversized source")
                .kind,
            AdapterErrorKind::SourceTooLarge
        );
        assert_eq!(
            validate_source_size(&[]).expect_err("empty source").kind,
            AdapterErrorKind::EmptySource
        );
        assert_eq!(
            parse_dwg_signature(b"AC1032payload").expect("valid signature"),
            "AC1032"
        );
        assert!(parse_dwg_signature(b"AC10x2payload").is_err());
        assert!(parse_dwg_signature(b"short").is_err());
        assert_eq!(CONVERTER_DEADLINE, Duration::from_secs(30));
        assert_eq!(MAX_CONVERTED_BYTES, 8 * 1024 * 1024);
    }

    #[test]
    fn dxf_preflight_records_loss_and_unresolved_unit_decisions() {
        let dxf = b"0\nSECTION\n2\nHEADER\n0\nENDSEC\n0\nSECTION\n2\nENTITIES\n0\nENDSEC\n0\nEOF\n";
        let preview = preflight_dxf(dxf).expect("synthetic bounded ASCII DXF");
        assert_eq!(preview.dxf_sha256, sha256_hex(dxf));
        assert!(preview.decision_required);
        assert!(!preview.can_apply);
        assert!(preview.loss_report.has_critical());
    }

    #[test]
    fn output_version_is_explicit_and_constrained_to_acad_digits() {
        validate_profile(&config().cli_profile).expect("explicit version");
        assert!(validate_profile(&CliProfile::ExperimentalUnqualifiedOdaPositionalV1 {
            output_version: String::new(),
        })
        .is_err());
        assert!(validate_profile(&CliProfile::ExperimentalUnqualifiedOdaPositionalV1 {
            output_version: "ACAD2018;whoami".into(),
        })
        .is_err());
    }

    #[test]
    fn absent_converter_is_reported_without_path_search_or_process_launch() {
        let mut cfg = config();
        cfg.executable = std::env::temp_dir().join("cad-interop-definitely-not-installed.exe");
        let error = verify_executable(&cfg).expect_err("missing converter");
        assert_eq!(error.kind, AdapterErrorKind::ConverterMissing);
    }

    #[test]
    fn converter_path_and_digest_configuration_are_explicit() {
        let mut cfg = config();
        cfg.executable = PathBuf::from("relative-oda-converter.exe");
        assert_eq!(
            verify_executable(&cfg)
                .expect_err("relative executable path")
                .kind,
            AdapterErrorKind::InvalidConfiguration
        );
        cfg = config();
        cfg.executable_sha256 = "not-a-sha256".into();
        assert_eq!(
            verify_executable(&cfg)
                .expect_err("invalid executable digest")
                .kind,
            AdapterErrorKind::InvalidConfiguration
        );
    }
}
