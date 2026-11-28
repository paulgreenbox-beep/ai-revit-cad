//! Editing contract for the qualified DWG fastener families.

use crate::acadsharp::{AcadSharpConfig, CadDrawing, CadSourceFormat, CadSpaceKind};
use crate::{AdapterError, AdapterErrorKind, ProcessReceipt};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;

pub const ANCHOR_BLOCK_NAME: &str = "EM_ANCHOR_DKC_M5_007";
const MAX_ANCHOR_DWG_BYTES: usize = 1024 * 1024;
const MAX_RECEIPT_BYTES: usize = 16 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FastenerDwgFamily {
    Anchor,
    Screw,
    Nut,
    Washer,
    Stud,
    Bolt,
    Console,
    Clamp,
    MountingClamp,
    ChannelClamp,
    RivetNut,
}

impl FastenerDwgFamily {
    pub fn from_block_name(name: &str) -> Option<Self> {
        match name {
            ANCHOR_BLOCK_NAME => Some(Self::Anchor),
            "AI_CAD_SCREW_009" => Some(Self::Screw),
            "AI_CAD_NUT_009" => Some(Self::Nut),
            "AI_CAD_WASHER_009" => Some(Self::Washer),
            "AI_CAD_STUD_010" => Some(Self::Stud),
            "AI_CAD_BOLT_011" => Some(Self::Bolt),
            "AI_CAD_CONSOLE_012" => Some(Self::Console),
            "AI_CAD_CLAMP_012" => Some(Self::Clamp),
            "AI_CAD_MOUNTING_CLAMP_012" => Some(Self::MountingClamp),
            "AI_CAD_CHANNEL_CLAMP_012" => Some(Self::ChannelClamp),
            "AI_CAD_STEEL_RIVET_NUT_014" => Some(Self::RivetNut),
            _ => None,
        }
    }

    pub fn block_name(self) -> &'static str {
        match self {
            Self::Anchor => ANCHOR_BLOCK_NAME,
            Self::Screw => "AI_CAD_SCREW_009",
            Self::Nut => "AI_CAD_NUT_009",
            Self::Washer => "AI_CAD_WASHER_009",
            Self::Stud => "AI_CAD_STUD_010",
            Self::Bolt => "AI_CAD_BOLT_011",
            Self::Console => "AI_CAD_CONSOLE_012",
            Self::Clamp => "AI_CAD_CLAMP_012",
            Self::MountingClamp => "AI_CAD_MOUNTING_CLAMP_012",
            Self::ChannelClamp => "AI_CAD_CHANNEL_CLAMP_012",
            Self::RivetNut => "AI_CAD_STEEL_RIVET_NUT_014",
        }
    }

    pub fn axial_label(self) -> &'static str {
        match self {
            Self::Anchor | Self::Screw | Self::Stud | Self::Bolt | Self::RivetNut => "Длина",
            Self::Nut => "Высота",
            Self::Washer => "Толщина",
            Self::Console => "Вылет",
            Self::Clamp | Self::MountingClamp => "Раствор",
            Self::ChannelClamp => "Ширина захвата",
        }
    }

    pub fn axial_range(self) -> (f64, f64) {
        match self {
            Self::Anchor => (50.0, 300.0),
            Self::Screw => (12.0, 100.0),
            Self::Nut => (3.0, 30.0),
            Self::Washer => (1.0, 12.0),
            Self::Stud | Self::Bolt => (12.0, 150.0),
            Self::Console => (70.0, 300.0),
            Self::Clamp => (16.0, 110.0),
            Self::MountingClamp => (8.0, 36.0),
            Self::ChannelClamp => (24.0, 90.0),
            Self::RivetNut => (8.0, 50.0),
        }
    }

    pub fn axial_increment(self) -> f64 {
        if self == Self::RivetNut { 0.05 } else { 0.1 }
    }

    pub fn width_choices(self) -> &'static [u8] {
        if self == Self::RivetNut {
            &[4, 5, 6, 8, 10, 12]
        } else {
            &[8, 10, 12]
        }
    }

    pub fn preview_end(self) -> f64 {
        match self {
            Self::Anchor => 112.0,
            Self::Screw => 46.0,
            Self::Nut | Self::Washer => 14.0,
            Self::Stud => 76.0,
            Self::Bolt => 62.0,
            Self::Console => 145.0,
            Self::Clamp => 65.0,
            Self::MountingClamp => 40.0,
            Self::ChannelClamp => 65.0,
            Self::RivetNut => 24.0,
        }
    }

    pub fn mounting(self) -> bool {
        matches!(
            self,
            Self::Console | Self::Clamp | Self::MountingClamp | Self::ChannelClamp
        )
    }

    pub fn view_choices(self) -> [AnchorDwgView; 4] {
        if self.mounting() {
            [
                AnchorDwgView::SideOff,
                AnchorDwgView::SideOn,
                AnchorDwgView::EndOff,
                AnchorDwgView::EndOn,
            ]
        } else {
            [
                AnchorDwgView::SideOff,
                AnchorDwgView::SideOn,
                AnchorDwgView::TopOff,
                AnchorDwgView::TopOn,
            ]
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum AnchorDwgView {
    #[serde(rename = "Сбоку без маски")]
    SideOff,
    #[serde(rename = "Сбоку с маской")]
    SideOn,
    #[serde(rename = "Сверху без маски")]
    TopOff,
    #[serde(rename = "Сверху с маской")]
    TopOn,
    #[serde(rename = "С торца без маски")]
    EndOff,
    #[serde(rename = "С торца с маской")]
    EndOn,
}

impl AnchorDwgView {
    pub const ALL: [Self; 6] = [
        Self::SideOff,
        Self::SideOn,
        Self::TopOff,
        Self::TopOn,
        Self::EndOff,
        Self::EndOn,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::SideOff => "Сбоку без маски",
            Self::SideOn => "Сбоку с маской",
            Self::TopOff => "Сверху без маски",
            Self::TopOn => "Сверху с маской",
            Self::EndOff => "С торца без маски",
            Self::EndOn => "С торца с маской",
        }
    }

    pub fn from_label(label: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|view| view.label() == label)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnchorDwgValues {
    pub length_mm: f64,
    pub width_mm: u8,
    pub view: AnchorDwgView,
}

impl AnchorDwgValues {
    pub fn valid(self, family: FastenerDwgFamily) -> bool {
        let steps = self.length_mm / family.axial_increment();
        let (min, max) = family.axial_range();
        (min..=max).contains(&self.length_mm)
            && (steps - steps.round()).abs() <= 1e-7
            && family.width_choices().contains(&self.width_mm)
            && family.view_choices().contains(&self.view)
    }

    fn matches(self, other: Self) -> bool {
        (self.length_mm - other.length_mm).abs() <= 1e-8
            && self.width_mm == other.width_mm
            && self.view == other.view
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct AnchorDwgTarget {
    pub family: FastenerDwgFamily,
    pub source_sha256: String,
    pub source_bytes: u64,
    pub space_handle: String,
    pub insert_handle: String,
    pub canonical_block_handle: String,
    pub effective_block_handle: String,
    pub origin: [f64; 3],
    pub values: AnchorDwgValues,
}

impl AnchorDwgTarget {
    pub fn request(&self, values: AnchorDwgValues) -> AnchorDwgRequest {
        AnchorDwgRequest {
            family: self.family,
            source_sha256: self.source_sha256.clone(),
            source_bytes: self.source_bytes,
            space_handle: self.space_handle.clone(),
            insert_handle: self.insert_handle.clone(),
            values,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AnchorDwgRequest {
    #[serde(skip_serializing)]
    pub family: FastenerDwgFamily,
    pub source_sha256: String,
    pub source_bytes: u64,
    pub space_handle: String,
    pub insert_handle: String,
    #[serde(flatten)]
    pub values: AnchorDwgValues,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnchorDwgReceipt {
    pub protocol: u16,
    pub status: String,
    pub source_sha256: String,
    pub source_bytes: u64,
    pub output_sha256: String,
    pub output_bytes: u64,
    pub space_handle: String,
    pub insert_handle: String,
    pub canonical_block_name: String,
    pub canonical_block_handle: String,
    pub effective_block_handle: String,
    pub origin: [f64; 3],
    pub before: AnchorDwgValues,
    pub after: AnchorDwgValues,
}

#[derive(Debug)]
pub struct AnchorDwgEdit {
    pub bytes: Vec<u8>,
    pub receipt: AnchorDwgReceipt,
    pub drawing: CadDrawing,
    pub process: ProcessReceipt,
    pub readback_process: ProcessReceipt,
}

fn valid_handle(handle: &str) -> bool {
    !handle.is_empty() && handle.len() <= 16 && handle.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn point(value: &Value) -> Option<[f64; 3]> {
    let [x, y, z] = value.as_array()?.as_slice() else {
        return None;
    };
    Some([x.as_f64()?, y.as_f64()?, z.as_f64()?]).filter(|p| p.iter().all(|n| n.is_finite()))
}

/// Find one editable instance in the drawing's Model Space. The worker also
/// validates the canonical topology, actions and representation before writing.
pub fn anchor_edit_target(drawing: &CadDrawing) -> Option<AnchorDwgTarget> {
    if drawing.format != CadSourceFormat::Dwg
        || drawing.version != "AC1032"
        || drawing.units != 4
        || drawing.source_bytes > MAX_ANCHOR_DWG_BYTES
    {
        return None;
    }
    let mut definitions = drawing.spaces.iter().filter(|space| {
        space.kind == CadSpaceKind::Block
            && FastenerDwgFamily::from_block_name(&space.name).is_some()
            && space.metadata.get("dynamic").and_then(Value::as_bool) == Some(true)
    });
    let canonical = definitions.next()?;
    let family = FastenerDwgFamily::from_block_name(&canonical.name)?;
    if definitions.next().is_some() || !valid_handle(&canonical.handle) {
        return None;
    }
    let graph = canonical.metadata.get("dynamicGraphNodes")?.as_array()?;
    let width_label = if family == FastenerDwgFamily::RivetNut {
        "Резьба"
    } else {
        "Ширина"
    };
    for (id, label, kind) in [
        (1, "Вид", "BLOCKVISIBILITYPARAMETER"),
        (5, "Длина", "BLOCKLINEARPARAMETER"),
        (12, width_label, "BLOCKLINEARPARAMETER"),
    ] {
        let mut candidates = graph.iter().filter(|node| node["id"].as_u64() == Some(id));
        let node = candidates.next()?;
        if candidates.next().is_some()
            || node["label"].as_str() != Some(label)
            || node["kind"].as_str() != Some(kind)
        {
            return None;
        }
    }
    let mut instances = drawing
        .spaces
        .iter()
        .filter(|space| space.kind == CadSpaceKind::Model)
        .flat_map(|space| space.entities.iter().map(move |entity| (space, entity)))
        .filter_map(|(space, entity)| {
            let geometry = entity.geometry.as_ref()?;
            (entity.kind == "INSERT"
                && geometry["dynamicSourceHandle"].as_str() == Some(&canonical.handle))
            .then_some((space, entity, geometry))
        });
    let (space, entity, geometry) = instances.next()?;
    if instances.next().is_some()
        || !valid_handle(&space.handle)
        || !valid_handle(&entity.handle)
        || point(&geometry["normal"]) != Some([0.0, 0.0, 1.0])
        || point(&geometry["scales"]) != Some([1.0; 3])
        || geometry["rotation"].as_f64() != Some(0.0)
        || geometry["rows"].as_u64() != Some(1)
        || geometry["columns"].as_u64() != Some(1)
        || geometry["hasSpatialFilter"].as_bool() != Some(false)
    {
        return None;
    }
    let effective = geometry["blockHandle"].as_str()?.to_owned();
    let effective_block = drawing
        .spaces
        .iter()
        .find(|block| block.handle == effective)?;
    if !valid_handle(&effective)
        || effective_block.kind != CadSpaceKind::Block
        || effective_block
            .metadata
            .get("dynamicSourceHandle")
            .and_then(Value::as_str)
            != Some(&canonical.handle)
    {
        return None;
    }
    let props = &geometry["dynamicProperties"];
    let raw_width = props["12"].as_f64()?;
    let width_mm = family
        .width_choices()
        .iter()
        .copied()
        .find(|width| (f64::from(*width) - raw_width).abs() <= 1e-8)?;
    let values = AnchorDwgValues {
        length_mm: (props["5"].as_f64()? * 100.0).round() / 100.0,
        width_mm,
        view: AnchorDwgView::from_label(props["1"].as_str()?)?,
    };
    if !values.valid(family) || (values.length_mm - props["5"].as_f64()?).abs() > 1e-8 {
        return None;
    }
    Some(AnchorDwgTarget {
        family,
        source_sha256: drawing.source_sha256.clone(),
        source_bytes: drawing.source_bytes as u64,
        space_handle: space.handle.clone(),
        insert_handle: entity.handle.clone(),
        canonical_block_handle: canonical.handle.clone(),
        effective_block_handle: effective,
        origin: point(&geometry["position"])?,
        values,
    })
}

/// The original path is never presented to the worker. A successful result
/// must bind to the staged source and pass a second, separate DWG read.
#[cfg(windows)]
pub fn edit_anchor_dwg(
    config: &AcadSharpConfig,
    temp_root: &Path,
    source: &[u8],
    request: &AnchorDwgRequest,
) -> Result<AnchorDwgEdit, AdapterError> {
    use crate::acadsharp::{BACKEND_LIBRARY_SHA256, PROTOCOL_VERSION, read_cad};
    use crate::{
        ProcessLimits, create_workspace, parse_dwg_signature, read_bounded_output, run_converter,
        sha256_hex, stage_source, verify_pinned_file, verify_staged_source,
    };
    use std::time::Duration;

    if source.len() > MAX_ANCHOR_DWG_BYTES
        || parse_dwg_signature(source)? != "AC1032"
        || request.source_bytes != source.len() as u64
        || request.source_sha256 != sha256_hex(source)
        || !valid_handle(&request.space_handle)
        || !valid_handle(&request.insert_handle)
        || !request.values.valid(request.family)
    {
        return Err(AdapterError::new(
            AdapterErrorKind::InvalidConfiguration,
            "invalid or stale anchor DWG request",
        ));
    }
    #[derive(Serialize)]
    struct WorkerRequest<'a> {
        protocol: u16,
        format: &'static str,
        #[serde(flatten)]
        anchor: &'a AnchorDwgRequest,
    }
    let mut payload = serde_json::to_vec(&WorkerRequest {
        protocol: PROTOCOL_VERSION,
        format: "dwg",
        anchor: request,
    })
    .map_err(|error| {
        AdapterError::new(AdapterErrorKind::InvalidConfiguration, error.to_string())
    })?;
    payload.push(b'\n');
    let runtime = verify_pinned_file(&config.runtime, &config.runtime_sha256)?;
    let worker = verify_pinned_file(&config.worker, &config.worker_sha256)?;
    let _library = verify_pinned_file(
        &worker.canonical_path.with_file_name("ACadSharp.dll"),
        BACKEND_LIBRARY_SHA256,
    )?;
    let argv = [
        worker.canonical_path.as_os_str().to_owned(),
        "edit-anchor".into(),
    ];
    let workspace = create_workspace(temp_root)?;
    let input = workspace.join("input");
    let output = workspace.join("out");
    let staged = input.join("source.dwg");
    let output_dwg = output.join("result.dwg");
    let output_receipt = output.join("edit-receipt.json");
    stage_source(source, &staged).map_err(|error| {
        AdapterError::new(AdapterErrorKind::StagingFailed, error.to_string())
            .in_workspace(&workspace)
    })?;
    let process = run_converter(
        &runtime.canonical_path,
        &runtime.file,
        &argv,
        &workspace,
        &input,
        &output,
        "source.dwg",
        source.len(),
        "result.dwg",
        ProcessLimits {
            deadline: Duration::from_secs(30),
            output_bytes: MAX_ANCHOR_DWG_BYTES,
            secondary_output: Some(("edit-receipt.json", MAX_RECEIPT_BYTES)),
            input_request: Some(&payload),
            worker_memory_bytes: Some(512 * 1024 * 1024),
        },
    )
    .map_err(|error| error.in_workspace(&workspace))?;
    let invalid = |message| {
        AdapterError::new(AdapterErrorKind::InvalidOutput, message)
            .in_workspace(&workspace)
            .with_process(process.clone())
    };
    verify_staged_source(&staged, source.len(), &request.source_sha256).map_err(&invalid)?;
    let bytes = read_bounded_output(&output_dwg, MAX_ANCHOR_DWG_BYTES)
        .map_err(|error| invalid(error.to_string()))?;
    let receipt: AnchorDwgReceipt = serde_json::from_slice(
        &read_bounded_output(&output_receipt, MAX_RECEIPT_BYTES)
            .map_err(|error| invalid(error.to_string()))?,
    )
    .map_err(|error| invalid(error.to_string()))?;
    if receipt.protocol != PROTOCOL_VERSION
        || receipt.status != "verified"
        || receipt.source_sha256 != request.source_sha256
        || receipt.source_bytes != request.source_bytes
        || receipt.space_handle != request.space_handle
        || receipt.insert_handle != request.insert_handle
        || receipt.canonical_block_name != request.family.block_name()
        || receipt.output_bytes != bytes.len() as u64
        || receipt.output_sha256 != sha256_hex(&bytes)
        || !receipt.before.valid(request.family)
        || !receipt.after.matches(request.values)
    {
        return Err(invalid(
            "anchor editor output does not match the source-bound request".into(),
        ));
    }
    let readback = read_cad(config, temp_root, CadSourceFormat::Dwg, &bytes)?;
    let target = anchor_edit_target(&readback.drawing)
        .ok_or_else(|| invalid("saved anchor could not be identified in DWG readback".into()))?;
    if target.family != request.family
        || !target.values.matches(request.values)
        || target.origin != receipt.origin
        || target.source_sha256 != receipt.output_sha256
        || target.source_bytes != receipt.output_bytes
        || target.space_handle != receipt.space_handle
        || target.insert_handle != receipt.insert_handle
        || target.canonical_block_handle != receipt.canonical_block_handle
        || target.effective_block_handle != receipt.effective_block_handle
    {
        return Err(invalid(
            "saved anchor parameters or instance identity differ on DWG readback".into(),
        ));
    }
    for file in [&output_dwg, &output_receipt, &staged] {
        let _ = std::fs::remove_file(file);
    }
    for directory in [&output, &input, &workspace] {
        let _ = std::fs::remove_dir(directory);
    }
    Ok(AnchorDwgEdit {
        bytes,
        receipt,
        drawing: readback.drawing,
        process,
        readback_process: readback.process,
    })
}

#[cfg(not(windows))]
pub fn edit_anchor_dwg(
    _config: &AcadSharpConfig,
    _temp_root: &Path,
    _source: &[u8],
    _request: &AnchorDwgRequest,
) -> Result<AnchorDwgEdit, AdapterError> {
    Err(AdapterError::new(
        AdapterErrorKind::ProcessContainmentUnavailable,
        "the anchor DWG worker requires the Windows job-object adapter",
    ))
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use crate::acadsharp::read_cad;

    #[test]
    #[ignore = "requires the pinned DWG worker and AICAD_RIVET_NUT_FIXTURE"]
    fn real_rivet_nut_preserves_independent_parameters_and_insert() {
        let config = AcadSharpConfig::from_env().unwrap();
        let fixture = std::env::var_os("AICAD_RIVET_NUT_FIXTURE").unwrap();
        let original = std::fs::read(&fixture).unwrap();
        let root = std::env::temp_dir();
        let drawing = read_cad(&config, &root, CadSourceFormat::Dwg, &original).unwrap();
        let mut target = anchor_edit_target(&drawing.drawing).unwrap();
        assert_eq!(target.family, FastenerDwgFamily::RivetNut);
        assert_eq!(target.values.length_mm, 16.0);
        assert_eq!(target.values.width_mm, 8);
        assert_eq!(target.values.view, AnchorDwgView::SideOff);
        let insert = target.insert_handle.clone();
        let mut data = original.clone();
        use AnchorDwgView::{SideOff, SideOn, TopOff, TopOn};
        for (length_mm, width_mm, view) in [
            (21.25, 8, SideOff),
            (21.25, 5, SideOff),
            (21.25, 5, SideOn),
            (21.25, 5, TopOff),
            (21.25, 5, TopOn),
            (21.25, 10, TopOn),
        ] {
            let values = AnchorDwgValues {
                length_mm,
                width_mm,
                view,
            };
            let changed = edit_anchor_dwg(&config, &root, &data, &target.request(values)).unwrap();
            assert!(changed.receipt.before.matches(target.values));
            assert!(changed.receipt.after.matches(values));
            target = anchor_edit_target(&changed.drawing).unwrap();
            assert_eq!(target.insert_handle, insert);
            assert!(target.values.matches(values));
            data = changed.bytes;
        }
        assert_eq!(std::fs::read(fixture).unwrap(), original);
    }

    #[test]
    #[ignore = "requires the pinned DWG worker and AICAD_ANCHOR_TEST_FIXTURE"]
    fn real_anchor_dwg_rereads_each_saved_parameter() {
        let config = AcadSharpConfig::from_env().unwrap();
        let fixture = std::env::var_os("AICAD_ANCHOR_TEST_FIXTURE").unwrap();
        let mut bytes = std::fs::read(fixture).unwrap();
        let root = std::env::temp_dir();
        let first = read_cad(&config, &root, CadSourceFormat::Dwg, &bytes).unwrap();
        let target = anchor_edit_target(&first.drawing).unwrap();
        assert_eq!(
            target.values,
            AnchorDwgValues {
                length_mm: 80.0,
                width_mm: 10,
                view: AnchorDwgView::SideOff,
            }
        );
        let mut expected = target.values;
        let mut next = target;
        for values in [
            AnchorDwgValues {
                length_mm: 97.5,
                width_mm: 10,
                view: AnchorDwgView::SideOff,
            },
            AnchorDwgValues {
                length_mm: 97.5,
                width_mm: 12,
                view: AnchorDwgView::SideOff,
            },
            AnchorDwgValues {
                length_mm: 97.5,
                width_mm: 12,
                view: AnchorDwgView::TopOn,
            },
            AnchorDwgValues {
                length_mm: 91.3,
                width_mm: 12,
                view: AnchorDwgView::TopOn,
            },
        ] {
            let edited = edit_anchor_dwg(&config, &root, &bytes, &next.request(values)).unwrap();
            assert!(edited.receipt.before.matches(expected));
            assert!(edited.receipt.after.matches(values));
            assert!(
                edited.process.process_tree_stopped && edited.readback_process.process_tree_stopped
            );
            assert_ne!(edited.bytes, bytes);
            next = anchor_edit_target(&edited.drawing).unwrap();
            assert!(next.values.matches(values));
            bytes = edited.bytes;
            expected = values;
        }
    }

    #[test]
    #[ignore = "requires the pinned DWG worker and AICAD_FASTENER_FIXTURE_ROOT"]
    fn real_fastener_dwgs_reread_independent_edits() {
        let config = AcadSharpConfig::from_env().unwrap();
        let fixtures =
            std::path::PathBuf::from(std::env::var_os("AICAD_FASTENER_FIXTURE_ROOT").unwrap());
        let root = std::env::temp_dir();
        let specimens = [
            (FastenerDwgFamily::Screw, 30.0, 37.5),
            (FastenerDwgFamily::Nut, 8.0, 9.5),
            (FastenerDwgFamily::Washer, 2.5, 3.5),
            (FastenerDwgFamily::Stud, 60.0, 72.5),
            (FastenerDwgFamily::Bolt, 40.0, 52.5),
            (FastenerDwgFamily::Console, 120.0, 152.5),
            (FastenerDwgFamily::Clamp, 36.0, 48.5),
            (FastenerDwgFamily::MountingClamp, 18.0, 24.5),
            (FastenerDwgFamily::ChannelClamp, 41.0, 49.5),
        ];
        for (family, nominal, changed) in specimens {
            let path = fixtures.join(format!("{}.dwg", family.block_name()));
            let original = std::fs::read(&path).unwrap();
            let opened = read_cad(&config, &root, CadSourceFormat::Dwg, &original).unwrap();
            let mut next = anchor_edit_target(&opened.drawing).unwrap();
            assert_eq!(next.family, family);
            assert_eq!(
                next.values,
                AnchorDwgValues {
                    length_mm: nominal,
                    width_mm: 10,
                    view: AnchorDwgView::SideOff,
                }
            );
            let mut data = original.clone();
            let [side_off, side_on, end_off, end_on] = family.view_choices();
            for (length_mm, width_mm, view) in [
                (changed, 10, side_off),
                (changed, 12, side_off),
                (changed, 12, side_on),
                (changed, 12, end_off),
                (changed, 12, end_on),
                (changed, 8, end_on),
            ] {
                let values = AnchorDwgValues {
                    length_mm,
                    width_mm,
                    view,
                };
                let edited = edit_anchor_dwg(&config, &root, &data, &next.request(values))
                    .unwrap_or_else(|error| panic!("{family:?} {values:?}: {error:?}"));
                assert!(edited.receipt.before.matches(next.values));
                assert!(edited.receipt.after.matches(values));
                assert!(
                    edited.process.process_tree_stopped
                        && edited.readback_process.process_tree_stopped
                );
                let prior_handle = next.insert_handle.clone();
                next = anchor_edit_target(&edited.drawing).unwrap();
                assert_eq!(next.family, family);
                assert_eq!(next.insert_handle, prior_handle);
                assert!(next.values.matches(values));
                data = edited.bytes;
            }
            assert_eq!(std::fs::read(&path).unwrap(), original);
        }
    }
}
