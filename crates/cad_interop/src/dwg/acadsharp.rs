//! Versioned, read-only ACadSharp process protocol.

use crate::{AdapterError, AdapterErrorKind, ProcessReceipt};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::env;
use std::path::{Path, PathBuf};

pub const PROTOCOL_VERSION: u16 = 1;
pub const BACKEND_VERSION: &str = "3.8.35";
pub const BACKEND_LIBRARY_SHA256: &str =
    "3bc9666cb70c0ae974dee18fc3a0273756e60700e8aba9d59607cce28f1b004a";
pub const MAX_CAD_SOURCE_BYTES: usize = 96 * 1024 * 1024;
pub const MAX_CAD_OUTPUT_BYTES: usize = 128 * 1024 * 1024;
const MAX_ENTITIES: usize = 1_000_000;
const MAX_TABLE_ROWS: usize = 65_536;
const MAX_LOSS_SAMPLES: usize = 4_096;

#[derive(Clone, Debug)]
pub struct AcadSharpConfig {
    pub runtime: PathBuf,
    pub runtime_sha256: String,
    pub worker: PathBuf,
    pub worker_sha256: String,
}

impl AcadSharpConfig {
    pub fn from_env() -> Result<Self, AdapterError> {
        fn path(key: &str) -> Result<PathBuf, AdapterError> {
            env::var_os(key).map(PathBuf::from).ok_or_else(|| {
                AdapterError::new(
                    AdapterErrorKind::InvalidConfiguration,
                    format!("{key} is required"),
                )
            })
        }

        fn sha256(key: &str) -> Result<String, AdapterError> {
            env::var(key).map_err(|_| {
                AdapterError::new(
                    AdapterErrorKind::InvalidConfiguration,
                    format!("{key} is required"),
                )
            })
        }

        Ok(Self {
            runtime: path("AI_REVIT_ACADSHARP_DOTNET")?,
            runtime_sha256: sha256("AI_REVIT_ACADSHARP_DOTNET_SHA256")?,
            worker: path("AI_REVIT_ACADSHARP_WORKER")?,
            worker_sha256: sha256("AI_REVIT_ACADSHARP_WORKER_SHA256")?,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CadSourceFormat {
    Dwg,
    Dxf,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CadSpaceKind {
    Model,
    Layout,
    Block,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CadDrawing {
    pub protocol: u16,
    pub backend: String,
    pub backend_version: String,
    pub source_sha256: String,
    pub source_bytes: usize,
    pub format: CadSourceFormat,
    pub version: String,
    pub units: u16,
    pub layers: Vec<CadLayer>,
    pub spaces: Vec<CadSpace>,
    pub losses: Vec<CadLoss>,
    pub loss_count: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CadLayer {
    pub handle: String,
    pub name: String,
    #[serde(flatten)]
    pub metadata: Map<String, Value>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CadSpace {
    pub handle: String,
    pub name: String,
    pub kind: CadSpaceKind,
    pub layout_handle: Option<String>,
    pub base_point: Option<[f64; 3]>,
    pub entities: Vec<CadEntity>,
    #[serde(flatten)]
    pub metadata: Map<String, Value>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CadEntity {
    pub handle: String,
    pub kind: String,
    pub layer: String,
    pub geometry: Option<Value>,
    #[serde(flatten)]
    pub metadata: Map<String, Value>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CadLoss {
    pub code: String,
    pub message: String,
    pub handle: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CadReadResult {
    pub drawing: CadDrawing,
    pub process: ProcessReceipt,
    pub runtime_sha256: String,
    pub worker_sha256: String,
    pub backend_library_sha256: String,
}

#[cfg(windows)]
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CadReadRequest<'a> {
    protocol: u16,
    format: CadSourceFormat,
    source_sha256: &'a str,
    source_bytes: usize,
}

/// Reads a byte snapshot. The child receives no path to the original file.
#[cfg(windows)]
pub fn read_cad(
    config: &AcadSharpConfig,
    temp_root: &Path,
    format: CadSourceFormat,
    source: &[u8],
) -> Result<CadReadResult, AdapterError> {
    use crate::{
        ProcessLimits, create_workspace, parse_dwg_signature, read_bounded_output, run_converter,
        sha256_hex, stage_source, verify_pinned_file, verify_staged_source,
    };
    use std::time::Duration;

    if source.is_empty() || source.len() > MAX_CAD_SOURCE_BYTES {
        let kind = if source.is_empty() {
            AdapterErrorKind::EmptySource
        } else {
            AdapterErrorKind::SourceTooLarge
        };
        return Err(AdapterError::new(
            kind,
            "drawing must be between 1 byte and 96 MiB",
        ));
    }
    let signature = match format {
        CadSourceFormat::Dwg => Some(parse_dwg_signature(source)?),
        CadSourceFormat::Dxf => None,
    };
    let runtime = verify_pinned_file(&config.runtime, &config.runtime_sha256)?;
    let worker = verify_pinned_file(&config.worker, &config.worker_sha256)?;
    let library_path = worker.canonical_path.with_file_name("ACadSharp.dll");
    let backend_library = verify_pinned_file(&library_path, BACKEND_LIBRARY_SHA256)?;
    let argv = [worker.canonical_path.as_os_str().to_owned()];
    let workspace = create_workspace(temp_root)?;
    let input_dir = workspace.join("input");
    let output_dir = workspace.join("out");
    let input_name = match format {
        CadSourceFormat::Dwg => "source.dwg",
        CadSourceFormat::Dxf => "source.dxf",
    };
    let output_name = "result.json";
    let staged_path = input_dir.join(input_name);
    let source_sha256 = sha256_hex(source);
    let mut request = serde_json::to_vec(&CadReadRequest {
        protocol: PROTOCOL_VERSION,
        format,
        source_sha256: &source_sha256,
        source_bytes: source.len(),
    })
    .map_err(|error| {
        AdapterError::new(AdapterErrorKind::InvalidConfiguration, error.to_string())
    })?;
    request.push(b'\n');
    stage_source(source, &staged_path).map_err(|error| {
        AdapterError::new(AdapterErrorKind::StagingFailed, error.to_string())
            .in_workspace(&workspace)
    })?;
    let process = run_converter(
        &runtime.canonical_path,
        &runtime.file,
        &argv,
        &workspace,
        &input_dir,
        &output_dir,
        input_name,
        source.len(),
        output_name,
        ProcessLimits {
            deadline: Duration::from_secs(90),
            output_bytes: MAX_CAD_OUTPUT_BYTES,
            secondary_output: None,
            input_request: Some(&request),
            worker_memory_bytes: Some(2 * 1024 * 1024 * 1024),
        },
    )
    .map_err(|error| error.in_workspace(&workspace))?;
    let invalid_output = |message| {
        AdapterError::new(AdapterErrorKind::InvalidOutput, message)
            .in_workspace(&workspace)
            .with_process(process.clone())
    };
    verify_staged_source(&staged_path, source.len(), &source_sha256).map_err(&invalid_output)?;
    let bytes = read_bounded_output(&output_dir.join(output_name), MAX_CAD_OUTPUT_BYTES)
        .map_err(|error| invalid_output(error.to_string()))?;
    let drawing = decode_drawing(
        &bytes,
        format,
        &source_sha256,
        source.len(),
        signature.as_deref(),
    )
    .map_err(invalid_output)?;
    // Only these paths were created for this owned, stopped process. Failures
    // retain the workspace with its receipt for diagnosis.
    let _ = std::fs::remove_file(output_dir.join(output_name));
    let _ = std::fs::remove_file(&staged_path);
    let _ = std::fs::remove_dir(&output_dir);
    let _ = std::fs::remove_dir(&input_dir);
    let _ = std::fs::remove_dir(&workspace);
    Ok(CadReadResult {
        drawing,
        process,
        runtime_sha256: runtime.sha256,
        worker_sha256: worker.sha256,
        backend_library_sha256: backend_library.sha256,
    })
}

#[cfg(not(windows))]
pub fn read_cad(
    _config: &AcadSharpConfig,
    _temp_root: &Path,
    _format: CadSourceFormat,
    _source: &[u8],
) -> Result<CadReadResult, AdapterError> {
    Err(AdapterError::new(
        AdapterErrorKind::ProcessContainmentUnavailable,
        "the ACadSharp worker requires the Windows Job Object integration",
    ))
}

#[cfg(any(windows, test))]
fn decode_drawing(
    bytes: &[u8],
    format: CadSourceFormat,
    sha256: &str,
    source_bytes: usize,
    dwg_signature: Option<&str>,
) -> Result<CadDrawing, String> {
    let drawing: CadDrawing = serde_json::from_slice(bytes).map_err(|error| error.to_string())?;
    if drawing.protocol != PROTOCOL_VERSION
        || drawing.backend != "acadsharp"
        || drawing.backend_version != BACKEND_VERSION
        || !drawing.source_sha256.eq_ignore_ascii_case(sha256)
        || drawing.source_bytes != source_bytes
        || drawing.format != format
        || dwg_signature.is_some_and(|signature| drawing.version != signature)
    {
        return Err("worker response does not match the request or pinned protocol".into());
    }
    if drawing.layers.len() > MAX_TABLE_ROWS
        || drawing.spaces.len() > MAX_TABLE_ROWS
        || drawing.losses.len() > MAX_LOSS_SAMPLES
        || drawing.loss_count < drawing.losses.len()
        || drawing
            .spaces
            .iter()
            .map(|space| space.entities.len())
            .sum::<usize>()
            > MAX_ENTITIES
    {
        return Err("worker response exceeds protocol record limits".into());
    }
    Ok(drawing)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn response_is_bound_to_format_bytes_digest_version_and_backend() {
        let digest = "a".repeat(64);
        let mut response = json!({
            "protocol": 1, "backend": "acadsharp", "backendVersion": BACKEND_VERSION,
            "sourceSha256": digest, "sourceBytes": 100, "format": "dwg",
            "version": "AC1032", "units": 4, "layers": [], "spaces": [],
            "losses": [], "lossCount": 0
        });
        let check = |payload: &Value, format, hash: &str, length, version: Option<&str>| {
            decode_drawing(
                &serde_json::to_vec(payload).unwrap(),
                format,
                hash,
                length,
                version,
            )
        };
        assert!(
            check(
                &response,
                CadSourceFormat::Dwg,
                &digest,
                100,
                Some("AC1032")
            )
            .is_ok()
        );
        assert!(
            check(
                &response,
                CadSourceFormat::Dwg,
                &digest,
                100,
                Some("AC1018")
            )
            .is_err()
        );
        assert!(check(&response, CadSourceFormat::Dxf, &digest, 100, None).is_err());
        assert!(check(&response, CadSourceFormat::Dwg, &digest, 101, None).is_err());
        assert!(check(&response, CadSourceFormat::Dwg, &"b".repeat(64), 100, None).is_err());
        response["backendVersion"] = json!("unexpected");
        assert!(check(&response, CadSourceFormat::Dwg, &digest, 100, None).is_err());
    }
}
