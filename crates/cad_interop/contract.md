# `cad_interop` public contract

```rust
pub struct ConverterConfig {
    pub executable: PathBuf,
    pub executable_sha256: String,
    pub cli_profile: CliProfile,
}

pub enum CliProfile {
    ExperimentalUnqualifiedOdaPositionalV1 { output_version: String },
}

pub fn convert_dwg_to_dxf(
    original_bytes: &[u8],
    original_display_name: &str,
    allowed_temp_root: &Path,
    config: &ConverterConfig,
) -> Result<ConversionResult, AdapterError>;

pub fn convert_dxf_to_dwg(
    original_bytes: &[u8],
    original_display_name: &str,
    allowed_temp_root: &Path,
    config: &ConverterConfig,
) -> Result<ConversionResult, AdapterError>;

pub struct ConversionResult {
    pub bytes: Vec<u8>,
    pub receipt: ConversionReceipt,
}

pub struct ConversionReceipt {
    pub direction: ConversionDirection,
    pub source_display_name: String,
    pub source_sha256: String,
    pub converted_sha256: String,
    pub source_bytes: usize,
    pub converted_bytes: usize,
    pub source_dwg_signature_version: Option<String>,
    pub converted_dwg_signature_version: Option<String>,
    pub dwg_validation: DwgValidationLevel,
    pub dxf_preflight: DxfPreflightSummary,
    pub executable_path: PathBuf,
    pub executable_sha256: String,
    pub cli_profile: String,
    pub output_version: String,
    pub argv: Vec<String>,
    pub workspace_path: PathBuf,
    pub process: ProcessReceipt,
    pub fidelity_warning: &'static str,
}

pub struct ProcessReceipt {
    pub pid: u32,
    pub parent_pid: u32,
    pub creation_time_filetime_100ns: Option<u64>,
    pub started_unix_ms: u128,
    pub elapsed_ms: u128,
    pub exit_code: Option<i32>,
    pub timed_out: bool,
    pub owned_process_stopped: bool,
    pub process_tree_contained: bool,
    pub process_tree_stopped: bool,
}

pub enum DwgValidationLevel { SignatureOnly }

pub struct DxfPreflightSummary {
    pub dxf_sha256: String,
    pub loss_report: drafting_interop::LossReport,
    pub decision_required: bool,
    pub can_apply: bool,
}

pub struct AdapterError {
    pub kind: AdapterErrorKind,
    pub message: String,
    pub workspace_path: Option<PathBuf>,
    pub process: Option<ProcessReceipt>,
}
```

`original_display_name` must be a basename with `.dwg` or `.dxf` matching the
direction. The adapter receives no original file path and cannot read or write
the source directory. Both directions invoke the configured executable. The
caller supplies an existing absolute temp root; the adapter creates and retains
a unique `cad-interop-<pid>-<time>-<serial>` workspace with exactly one staged
`input/source.dwg` or `input/source.dxf`, plus a separate empty `out/` folder.

Source path admission is caller-owned. The caller must reject reparse points in
the original path, obtain the original volume/file ID from the open handle, hash
the bytes read from that handle, and bind path + file ID + hash across preview
and commit. This crate can attest only the supplied byte snapshot and digest.

`ConverterConfig.executable` is required to be an absolute regular file without
reparse components. `executable_sha256` must be 64 hexadecimal digits and must
match a hash read from the held executable file. The adapter does not discover
an executable, use `PATH`, download it, or bundle it. `output_version` is a
required explicit `ACAD` plus digits token; `ACAD2018` is a candidate only.

## Candidate argv

The candidate profile constructs exactly seven non-executable argv elements:

| Position | DWG → DXF | DXF → DWG |
|---|---|---|
| 1 | input directory | input directory |
| 2 | separate output directory | separate output directory |
| 3 | configured output version | configured output version |
| 4 | `DXF` | `DWG` |
| 5 | `0` (no recursion) | `0` (no recursion) |
| 6 | `0` (audit/repair off) | `0` (audit/repair off) |
| 7 | `*.dwg` | `*.dxf` |

Every element is passed with `Command::args`; the shell is not involved. The
exact positional order remains **EXPERIMENTAL / UNQUALIFIED**: ODA's [public
page](https://www.opendesign.com/guestfiles/oda_file_converter?language=en)
documents the accepted inputs and recursion/audit effects, but it does not
state argv ordering. The initial source audit preceded installation. A later
coordinator-run ODA 27.9 synthetic analytic subset exercised this argv with
`ACAD2018`; see `docs/CAD_DWG_SHEETS.md`. That bounded observation does not
qualify arbitrary files or converter builds. ODA's [FAQ](https://www.opendesign.com/faq/question/what-are-oda-viewer-and-oda-file-converter)
states non-members may use the example project only for non-commercial
applications and that ODA does not distribute File Converter as a product.

## Bounds and evidence

- Original and converted streams: 1–8 MiB each.
- DXF side: run through `drafting_interop::import_preview`, including its ASCII,
  tag, entity, unit-resolution, and loss-report behavior. Missing or unitless
  units remain unresolved; critical-loss policy remains the caller's decision.
- Process wall deadline: 30 seconds. Output-directory growth is monitored and
  conversion is stopped if it exceeds 8 MiB or if an unexpected/reparse output
  appears.
- Windows: create suspended, verify image path/process identity, assign to a
  kill-on-close Job Object, then resume the initial thread. A failure to assign
  is a pre-resume error. Other platforms can kill only the direct child and
  report that process-tree containment is unavailable.
- Receipt: original/converted SHA-256 and byte sizes, optional source/output
  DWG signatures, executable path/hash, explicit profile/version and argv,
  workspace path, PID/parent PID/process birth time where available, elapsed
  time, exit status, deadline result, process containment/stopped status, and a
  DXF preflight loss/unit/apply-decision summary.
- DWG checking recognizes the six-byte `ACdddd` signature only. It is not a
  structural DWG validation. A successful format conversion and accepted DXF
  syntax do not prove complete drawing fidelity or applicability.
- Process cleanup uses bounded polling; the direct child and process-tree
  stopped booleans report what was observed. If termination or reaping exceeds
  that bound, the error receipt says so rather than waiting indefinitely.
- Workspaces are retained; the caller owns any later cleanup decision.
- Every success carries a warning that whole-file DWG fidelity, engineering
  acceptance, and release qualification are unverified.
