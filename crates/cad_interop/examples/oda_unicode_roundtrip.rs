//! Bounded real ODA Unicode TEXT round-trip harness.
//!
//! This only claims a small analytic geometry + one-line BMP TEXT subset. It
//! does not claim whole-DWG fidelity, rendering, or document applicability.

use cad_interop::{CliProfile, ConverterConfig, convert_dwg_to_dxf, convert_dxf_to_dwg};
use drafting_core::{
    DraftEntity, DraftEntityId, DraftLayer, DraftSnapshot, DraftStyle, DrawingId, DrawingPlane,
    EntityGeometry, LayerId, Point2,
};
use drafting_interop::{
    DxfText, ExportOptions, ImportOptions, export_dxf_preview_with_texts, import_preview,
    metadata_preview,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::error::Error;
use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const OUTPUT_VERSION: &str = "ACAD2018";
const WARNING: &str = "TEXT_SUBSET_ONLY. Whole-file DWG fidelity is NOT_VERIFIED; geometry/text checks do not establish engineering or release acceptance.";

#[derive(Debug)]
struct Args {
    converter: PathBuf,
    converter_sha256: String,
    converter_file_version: String,
    output_parent: PathBuf,
}

#[derive(Clone, Copy, serde::Serialize)]
struct ExpectedText {
    text: &'static str,
    insertion_m: [f64; 2],
    height_m: f64,
    rotation_radians: f64,
}

const EXPECTED_TEXTS: [ExpectedText; 7] = [
    ExpectedText {
        text: "КМ",
        insertion_m: [0.0, 5.0],
        height_m: 0.20,
        rotation_radians: 0.0,
    },
    ExpectedText {
        text: "УЗЕЛ-01",
        insertion_m: [2.0, 5.0],
        height_m: 0.25,
        rotation_radians: 15.0_f64.to_radians(),
    },
    ExpectedText {
        text: "СЕТЬ",
        insertion_m: [4.0, 5.0],
        height_m: 0.30,
        rotation_radians: (-30.0_f64).to_radians(),
    },
    ExpectedText {
        text: "ТРУБА",
        insertion_m: [6.0, 5.0],
        height_m: 0.18,
        rotation_radians: 45.0_f64.to_radians(),
    },
    ExpectedText {
        text: "ОТМЕТКА +3.250",
        insertion_m: [8.0, 5.0],
        height_m: 0.20,
        rotation_radians: 90.0_f64.to_radians(),
    },
    ExpectedText {
        text: "Ø100",
        insertion_m: [10.0, 5.0],
        height_m: 0.22,
        rotation_radians: 180.0_f64.to_radians(),
    },
    ExpectedText {
        text: "ВХОД",
        insertion_m: [12.0, 5.0],
        height_m: 0.25,
        rotation_radians: (-90.0_f64).to_radians(),
    },
];

fn main() -> Result<(), Box<dyn Error>> {
    let args = parse_args(std::env::args_os().skip(1))?;
    let output_root = create_owned_output_root(&args.output_parent)?;
    println!("output_root={}", output_root.display());
    std::io::stdout().flush()?;

    let result = run(&args, &output_root);
    if let Err(error) = &result {
        let failure = json!({
            "status": "FAILED",
            "message": error.to_string(),
            "output_root": output_root,
            "fidelity": "NOT_VERIFIED",
            "native_dwg_viewer_acceptance": "NOT_TESTED",
        });
        write_json_new(&output_root.join("run-failure.json"), &failure)?;
    }
    result.map(|_| ())
}

fn run(args: &Args, output_root: &Path) -> Result<(), Box<dyn Error>> {
    let texts: Vec<_> = EXPECTED_TEXTS
        .iter()
        .map(|case| DxfText {
            text: case.text.into(),
            insertion: Point2::new(case.insertion_m[0], case.insertion_m[1]),
            height_m: case.height_m,
            rotation_radians: case.rotation_radians,
            layer_name: "0".into(),
            style_name: "STANDARD".into(),
            source_handle: None,
        })
        .collect();
    let exported = export_dxf_preview_with_texts(
        &manual_geometry_snapshot(),
        &texts,
        &ExportOptions {
            unit: "millimetre".into(),
            accept_critical_losses: true,
        },
    )
    .map_err(|message| format!("fixture DXF export failed: {message}"))?;
    let input_dxf = exported.bytes;
    let input_dxf_sha256 = sha256_hex(&input_dxf);
    let input_dxf_path = output_root.join("input.dxf");
    write_new(&input_dxf_path, &input_dxf)?;

    let import_options = ImportOptions::default();
    let input_metadata = metadata_preview(&input_dxf, &import_options)
        .map_err(|message| format!("input DXF metadata preflight failed: {message}"))?;
    let input_insunits_count = count_ascii_token(&input_dxf, "$INSUNITS");

    let config = ConverterConfig {
        executable: args.converter.clone(),
        executable_sha256: args.converter_sha256.to_ascii_lowercase(),
        cli_profile: CliProfile::ExperimentalUnqualifiedOdaPositionalV1 {
            output_version: OUTPUT_VERSION.into(),
        },
    };
    let dxf_to_dwg = match convert_dxf_to_dwg(&input_dxf, "input.dxf", output_root, &config) {
        Ok(converted) => converted,
        Err(error) => {
            write_json_new(
                &output_root.join("dxf-to-dwg-failure.json"),
                &json!({
                    "adapter_error": error,
                    "source_sha256": input_dxf_sha256,
                    "fidelity": "NOT_VERIFIED",
                }),
            )?;
            return Err(format!("DXF-to-DWG failed: {error}").into());
        }
    };
    write_json_new(
        &output_root.join("dxf-to-dwg-receipt.json"),
        &dxf_to_dwg.receipt,
    )?;
    let dwg_bytes = dxf_to_dwg.bytes;
    let dwg_sha256 = sha256_hex(&dwg_bytes);
    if dxf_to_dwg.receipt.source_sha256 != input_dxf_sha256
        || dxf_to_dwg.receipt.converted_sha256 != dwg_sha256
    {
        return Err("DXF-to-DWG receipt hash does not match saved input/output bytes".into());
    }
    let dwg_path = output_root.join("roundtrip.dwg");
    write_new(&dwg_path, &dwg_bytes)?;

    let dwg_to_dxf = match convert_dwg_to_dxf(&dwg_bytes, "roundtrip.dwg", output_root, &config) {
        Ok(converted) => converted,
        Err(error) => {
            write_json_new(
                &output_root.join("dwg-to-dxf-failure.json"),
                &json!({
                    "adapter_error": error,
                    "source_sha256": dwg_sha256,
                    "prior_dxf_to_dwg_receipt": dxf_to_dwg.receipt,
                    "fidelity": "NOT_VERIFIED",
                }),
            )?;
            return Err(format!("DWG-to-DXF failed: {error}").into());
        }
    };
    write_json_new(
        &output_root.join("dwg-to-dxf-receipt.json"),
        &dwg_to_dxf.receipt,
    )?;
    let returned_dxf = dwg_to_dxf.bytes;
    let returned_dxf_sha256 = sha256_hex(&returned_dxf);
    if dwg_to_dxf.receipt.source_sha256 != dwg_sha256
        || dwg_to_dxf.receipt.converted_sha256 != returned_dxf_sha256
    {
        return Err("DWG-to-DXF receipt hash does not match saved input/output bytes".into());
    }
    let returned_dxf_path = output_root.join("returned.dxf");
    write_new(&returned_dxf_path, &returned_dxf)?;
    let preserved_input_dxf = fs::read(&input_dxf_path)?;
    let preserved_dwg = fs::read(&dwg_path)?;
    let preserved_input_hash = sha256_hex(&preserved_input_dxf);
    let preserved_dwg_hash = sha256_hex(&preserved_dwg);

    let preview = import_preview(
        &returned_dxf,
        &ImportOptions {
            source_name: "returned.dxf".into(),
            unit_override: None,
            accept_critical_losses: false,
        },
    )
    .map_err(|message| format!("returned DXF preview failed: {message}"))?;
    write_json_new(
        &output_root.join("limited-import-preview.json"),
        &json!({
            "preview_only": true,
            "applied_to_document": false,
            "accept_critical_losses": false,
            "can_apply": preview.can_apply,
            "decision_required": preview.decision_required,
            "loss_report": &preview.report,
            "entities": &preview.entities,
            "texts": &preview.texts,
        }),
    )?;
    let returned_metadata = metadata_preview(
        &returned_dxf,
        &ImportOptions {
            source_name: "returned.dxf".into(),
            unit_override: None,
            accept_critical_losses: false,
        },
    )
    .map_err(|message| format!("returned DXF metadata preflight failed: {message}"))?;
    let returned_insunits_count = count_ascii_token(&returned_dxf, "$INSUNITS");
    let unit = preview
        .source
        .as_ref()
        .map(|source| &source.unit_resolution);
    let mut mismatches = Vec::new();
    if input_metadata.declared_insunits != Some(4) || input_insunits_count != 1 {
        mismatches.push(
            "exported fixture did not declare exactly one $INSUNITS=4 (millimetre)".to_owned(),
        );
    }
    if returned_metadata.declared_insunits != Some(4) || returned_insunits_count != 1 {
        mismatches
            .push("returned DXF did not retain exactly one $INSUNITS=4 (millimetre)".to_owned());
    }
    match unit {
        Some(unit)
            if unit.resolved_unit == "millimetre" && (unit.scale_to_m - 0.001).abs() < 1e-15 => {}
        Some(unit) => mismatches.push(format!(
            "unexpected returned unit resolution: {} scale {}",
            unit.resolved_unit, unit.scale_to_m
        )),
        None => mismatches.push("returned DXF has no resolved unit metadata".into()),
    }
    if preview.decision_required {
        mismatches.push("returned DXF still requires a unit decision".into());
    }
    if preview.can_apply {
        mismatches.push(
            "strict preview unexpectedly became applicable despite TEXT/scaffold losses".into(),
        );
    }
    compare_geometry(&preview, &mut mismatches);
    compare_texts(&preview.texts, &mut mismatches);

    let source_bytes_preserved =
        preserved_input_hash == input_dxf_sha256 && preserved_input_dxf == input_dxf;
    let dwg_bytes_preserved = preserved_dwg_hash == dwg_sha256 && preserved_dwg == dwg_bytes;
    if !source_bytes_preserved {
        mismatches.push("original exported DXF bytes changed".into());
    }
    if !dwg_bytes_preserved {
        mismatches.push("intermediate DWG bytes changed during reverse conversion".into());
    }

    let driver_executable = std::env::current_exe()?;
    if fs::metadata(&driver_executable)?.len() > 256 << 20 {
        return Err("driver executable exceeds bounded hash admission".into());
    }
    let driver_sha256 = sha256_hex(&fs::read(&driver_executable)?);
    let source_manifest = option_env!("AI_REVIT_DIRECT_COMPILED_SOURCE_MANIFEST_SHA256");
    let status = if mismatches.is_empty() {
        "TEXT_SUBSET_ONLY"
    } else {
        "TEXT_SUBSET_FAILED"
    };
    let report: Value = json!({
        "evidence_scope": "REAL_ODA_UNICODE_TEXT_AND_ANALYTIC_GEOMETRY_ROUNDTRIP",
        "status": status,
        "driver_identity":{"executable":driver_executable,"sha256":driver_sha256,
            "compiled_source_manifest_sha256":source_manifest,
            "scope":"declared compiler source binding and actual binary bytes; no compiler or OS input trace"},
        "warning": WARNING,
        "fidelity": "NOT_VERIFIED",
        "native_dwg_viewer_acceptance": "NOT_TESTED",
        "font_visual_acceptance": "NOT_TESTED",
        "excluded_claims": ["MTEXT", "dimensions", "layouts", "blocks", "XREFs", "native DWG rendering", "whole-file fidelity"],
        "converter": {
            "path": args.converter,
            "sha256_pin": config.executable_sha256,
            "file_version": args.converter_file_version,
            "file_version_source": "caller-supplied observation; this driver does not query Windows version resources",
            "cli_profile": config.cli_profile.name(),
            "profile_status": "EXPERIMENTAL_UNQUALIFIED",
            "output_version": OUTPUT_VERSION,
        },
        "output_root": output_root,
        "input_dxf": {
            "path": input_dxf_path,
            "bytes": input_dxf.len(),
            "sha256": input_dxf_sha256,
            "preserved_after_roundtrip": source_bytes_preserved,
            "insunits_occurrences": input_insunits_count,
            "metadata": input_metadata,
            "production_export_loss_report": exported.report,
        },
        "dxf_to_dwg_receipt": dxf_to_dwg.receipt,
        "intermediate_dwg": {
            "path": dwg_path,
            "bytes": dwg_bytes.len(),
            "sha256": dwg_sha256,
            "preserved_after_reverse_conversion": dwg_bytes_preserved,
        },
        "dwg_to_dxf_receipt": dwg_to_dxf.receipt,
        "returned_dxf": {
            "path": returned_dxf_path,
            "bytes": returned_dxf.len(),
            "sha256": returned_dxf_sha256,
            "insunits_occurrences": returned_insunits_count,
            "metadata": returned_metadata,
        },
        "limited_import_preview": {
            "preview_only": true,
            "applied_to_document": false,
            "accept_critical_losses": false,
            "can_apply": preview.can_apply,
            "decision_required": preview.decision_required,
            "loss_report": &preview.report,
            "entities": &preview.entities,
            "texts": &preview.texts,
        },
        "comparison": {
            "canonical_coordinate_unit": "metre",
            "geometry_cases": ["10 metre LINE", "1 metre radius CIRCLE"],
            "text_cases": EXPECTED_TEXTS,
            "rotation_tolerance_radians": 1e-6,
            "position_and_height_tolerance_metres": 1e-6,
            "mismatches": &mismatches,
        },
    });
    write_json_new(&output_root.join("roundtrip-report.json"), &report)?;
    if !mismatches.is_empty() {
        return Err(format!("TEXT subset comparison failed: {}", mismatches.join("; ")).into());
    }
    println!("status=TEXT_SUBSET_ONLY");
    println!("whole_file_dwg_fidelity=NOT_VERIFIED");
    Ok(())
}

fn compare_geometry(preview: &drafting_interop::ImportPreview, mismatches: &mut Vec<String>) {
    if preview.entities.len() != 2 {
        mismatches.push(format!(
            "expected 2 geometry entities, found {}",
            preview.entities.len()
        ));
        return;
    }
    let mut line_seen = false;
    let mut circle_seen = false;
    for entity in &preview.entities {
        match &entity.geometry {
            EntityGeometry::Line { start, end } => {
                line_seen = true;
                if !point_near(*start, [0.0, 0.0]) || !point_near(*end, [10.0, 0.0]) {
                    mismatches.push("10 metre LINE endpoints changed".into());
                }
            }
            EntityGeometry::Circle { center, radius } => {
                circle_seen = true;
                if !point_near(*center, [5.0, 2.0]) || (*radius - 1.0).abs() > 1e-6 {
                    mismatches.push("1 metre radius CIRCLE geometry changed".into());
                }
            }
            _ => mismatches.push("unexpected geometry type returned".into()),
        }
    }
    if !line_seen {
        mismatches.push("10 metre LINE was not returned".into());
    }
    if !circle_seen {
        mismatches.push("CIRCLE was not returned".into());
    }
}

fn compare_texts(actual: &[DxfText], mismatches: &mut Vec<String>) {
    if actual.len() != EXPECTED_TEXTS.len() {
        mismatches.push(format!("expected 7 TEXT records, found {}", actual.len()));
    }
    for expected in EXPECTED_TEXTS {
        let matches: Vec<_> = actual
            .iter()
            .filter(|text| text.text == expected.text)
            .collect();
        if matches.len() != 1 {
            mismatches.push(format!(
                "TEXT {:?} occurs {} times",
                expected.text,
                matches.len()
            ));
            continue;
        }
        let text = matches[0];
        if !point_near(text.insertion, expected.insertion_m) {
            mismatches.push(format!("TEXT {:?} insertion changed", expected.text));
        }
        if (text.height_m - expected.height_m).abs() > 1e-6 {
            mismatches.push(format!("TEXT {:?} height changed", expected.text));
        }
        if angular_difference(text.rotation_radians, expected.rotation_radians) > 1e-6 {
            mismatches.push(format!("TEXT {:?} rotation changed", expected.text));
        }
        if text.layer_name != "0" || !text.style_name.eq_ignore_ascii_case("STANDARD") {
            mismatches.push(format!("TEXT {:?} layer/style changed", expected.text));
        }
    }
}

fn point_near(point: Point2, expected: [f64; 2]) -> bool {
    (point.x - expected[0]).abs() <= 1e-6 && (point.y - expected[1]).abs() <= 1e-6
}

fn angular_difference(actual: f64, expected: f64) -> f64 {
    let difference = (actual - expected).rem_euclid(std::f64::consts::TAU);
    let signed = if difference > std::f64::consts::PI {
        difference - std::f64::consts::TAU
    } else {
        difference
    };
    signed.abs()
}

fn manual_geometry_snapshot() -> DraftSnapshot {
    let layer_id = LayerId::new(1);
    let style = DraftStyle::default();
    let layer = DraftLayer {
        id: layer_id,
        name: "0".into(),
        visible: true,
        locked: false,
        style: style.clone(),
    };
    let geometries = [
        (
            DraftEntityId::new(1),
            EntityGeometry::Line {
                start: Point2::new(0.0, 0.0),
                end: Point2::new(10.0, 0.0),
            },
        ),
        (
            DraftEntityId::new(2),
            EntityGeometry::Circle {
                center: Point2::new(5.0, 2.0),
                radius: 1.0,
            },
        ),
    ];
    let entities = geometries
        .into_iter()
        .map(|(id, geometry)| {
            (
                id,
                DraftEntity {
                    id,
                    layer_id,
                    geometry,
                    style: style.clone(),
                    revision: 0,
                    source: None,
                },
            )
        })
        .collect();
    DraftSnapshot {
        document_id: "oda-unicode-text-manual-fixture".into(),
        document_revision: 0,
        drawing_id: DrawingId::new(1),
        name: "ODA Unicode TEXT subset fixture".into(),
        revision: 0,
        plane: DrawingPlane::default(),
        entities,
        layers: BTreeMap::from([(layer_id, layer)]),
        import_sources: BTreeMap::new(),
        source_fingerprint: "hand-authored-metre-line-circle-and-unicode-text-vectors".into(),
    }
}

fn parse_args(args: impl Iterator<Item = OsString>) -> Result<Args, Box<dyn Error>> {
    let mut converter = None;
    let mut converter_sha256 = None;
    let mut converter_file_version = None;
    let mut output_parent = None;
    let mut args = args;
    while let Some(arg) = args.next() {
        match arg.to_string_lossy().as_ref() {
            "--converter" => converter = Some(PathBuf::from(args.next().ok_or("missing --converter value")?)),
            "--converter-sha256" => converter_sha256 = Some(args.next().ok_or("missing --converter-sha256 value")?.to_string_lossy().into_owned()),
            "--converter-file-version" => converter_file_version = Some(args.next().ok_or("missing --converter-file-version value")?.to_string_lossy().into_owned()),
            "--output-parent" => output_parent = Some(PathBuf::from(args.next().ok_or("missing --output-parent value")?)),
            "--help" | "-h" => return Err("Usage: oda_unicode_roundtrip --converter <absolute-path> --converter-sha256 <sha256> --converter-file-version <observed-version> --output-parent <existing-absolute-dir>".into()),
            other => return Err(format!("unknown argument {other:?}; use --help").into()),
        }
    }
    let converter = converter.ok_or("--converter is required")?;
    let converter_sha256 = converter_sha256.ok_or("--converter-sha256 is required")?;
    let converter_file_version =
        converter_file_version.ok_or("--converter-file-version is required")?;
    let output_parent = output_parent.ok_or("--output-parent is required")?;
    if !converter.is_absolute() || !output_parent.is_absolute() {
        return Err("converter and output-parent paths must be absolute".into());
    }
    if converter_sha256.len() != 64
        || !converter_sha256
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit())
    {
        return Err("converter-sha256 must contain exactly 64 hexadecimal characters".into());
    }
    if converter_file_version.trim().is_empty() || converter_file_version.len() > 64 {
        return Err(
            "converter-file-version must be a nonempty observed version string of at most 64 bytes"
                .into(),
        );
    }
    Ok(Args {
        converter,
        converter_sha256,
        converter_file_version,
        output_parent,
    })
}

fn create_owned_output_root(parent: &Path) -> Result<PathBuf, Box<dyn Error>> {
    if !parent.is_absolute() || !fs::metadata(parent)?.is_dir() {
        return Err("output-parent must be an existing absolute directory".into());
    }
    reject_reparse_chain(parent)?;
    let parent = parent.canonicalize()?;
    for _ in 0..64 {
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        let root = parent.join(format!(
            "cad-oda-unicode-text-{}-{stamp}",
            std::process::id()
        ));
        match fs::create_dir(&root) {
            Ok(()) => {
                reject_reparse_chain(&root)?;
                return Ok(root.canonicalize()?);
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error.into()),
        }
    }
    Err("could not allocate a unique run directory".into())
}

fn write_new(path: &Path, bytes: &[u8]) -> Result<(), Box<dyn Error>> {
    let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}

fn write_json_new(path: &Path, value: &impl serde::Serialize) -> Result<(), Box<dyn Error>> {
    write_new(path, &serde_json::to_vec_pretty(value)?)
}

fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn count_ascii_token(bytes: &[u8], token: &str) -> usize {
    let token = token.as_bytes();
    bytes
        .windows(token.len())
        .filter(|window| window.eq_ignore_ascii_case(token))
        .count()
}

fn reject_reparse_chain(path: &Path) -> Result<(), Box<dyn Error>> {
    if !path.is_absolute()
        || path
            .components()
            .any(|component| matches!(component, Component::ParentDir))
    {
        return Err("path must be absolute and contain no parent traversal".into());
    }
    for component in path.ancestors().filter(|component| component.is_absolute()) {
        let metadata = fs::symlink_metadata(component)?;
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if metadata.file_attributes() & 0x400 != 0 {
                return Err(
                    format!("reparse point is not accepted: {}", component.display()).into(),
                );
            }
        }
        if metadata.file_type().is_symlink() {
            return Err(format!("symlink is not accepted: {}", component.display()).into());
        }
    }
    Ok(())
}
