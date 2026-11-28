use cad_interop::acadsharp::{
    AcadSharpConfig, CadDrawing, CadSourceFormat, MAX_CAD_OUTPUT_BYTES, MAX_CAD_SOURCE_BYTES,
    read_cad,
};
use cad_interop::acadsharp_projection::extract_detail;
use cad_interop::acadsharp_viewport::compose_layout_viewports;
use cad_interop::electrical_fastener::extract_fastener;
use serde::{Deserialize, Serialize};
use std::error::Error;
use std::fs::{File, OpenOptions};
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};

fn main() {
    if let Err(error) = run() {
        eprintln!("{error}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), Box<dyn Error>> {
    let args: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    if let [option, packet, space, entity, destination] = args.as_slice()
        && option.as_os_str() == "--detail"
    {
        return detail(packet, space, entity, destination);
    }
    if let [option, packet, layout, destination] = args.as_slice()
        && option.as_os_str() == "--layout"
    {
        let drawing = read_packet(packet)?;
        let handle = layout.to_str().ok_or("invalid layout handle")?;
        return write_new_json(destination, &compose_layout_viewports(&drawing, handle)?);
    }
    if let [option, packet, block, units, destination] = args.as_slice()
        && option.as_os_str() == "--fastener"
    {
        let drawing = read_packet(packet)?;
        let handle = block.to_str().ok_or("invalid block handle")?;
        let units = units.to_str().ok_or("invalid unit override")?;
        let result = extract_fastener(&drawing, handle, (units != "-").then_some(units))?;
        return write_new_json(destination, &result);
    }
    let [source, temp_root, destination] = args.as_slice() else {
        return Err(
            "usage: acadsharp_inspect SOURCE.{dwg,dxf} EXISTING_TEMP_DIR NEW_RESULT.json".into(),
        );
    };
    let format = match source
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("dwg") => CadSourceFormat::Dwg,
        Some("dxf") => CadSourceFormat::Dxf,
        _ => return Err("expected a .dwg or .dxf source".into()),
    };
    if destination.exists() {
        return Err("result file already exists".into());
    }
    let mut bytes = Vec::new();
    File::open(source)?
        .take(MAX_CAD_SOURCE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    let result = match read_cad(&AcadSharpConfig::from_env()?, temp_root, format, &bytes) {
        Ok(result) => result,
        Err(error) => {
            eprintln!("{}", serde_json::to_string(&error)?);
            return Err(error.into());
        }
    };
    write_new_json(destination, &result)
}

fn detail(
    packet: &Path,
    space: &Path,
    entity: &Path,
    destination: &Path,
) -> Result<(), Box<dyn Error>> {
    let drawing = read_packet(packet)?;
    let space = space.to_str().ok_or("invalid space handle")?;
    let entity = entity.to_str().ok_or("invalid entity handle")?;
    let data = extract_detail(&drawing, space, (entity != "-").then_some(entity))?;
    write_new_json(destination, &data)
}

fn read_packet(packet: &Path) -> Result<CadDrawing, Box<dyn Error>> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Packet {
        Rust { drawing: CadDrawing },
        Worker(CadDrawing),
    }
    let file = File::open(packet)?;
    let packet_limit = (MAX_CAD_OUTPUT_BYTES + 4096) as u64;
    if file.metadata()?.len() > packet_limit {
        return Err("source packet exceeds its byte budget".into());
    }
    let packet: Packet = serde_json::from_reader(BufReader::new(file).take(packet_limit))?;
    Ok(match packet {
        Packet::Rust { drawing } | Packet::Worker(drawing) => drawing,
    })
}

fn write_new_json(destination: &Path, data: &impl Serialize) -> Result<(), Box<dyn Error>> {
    let file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(destination)?;
    let mut output = BufWriter::new(file);
    serde_json::to_writer(&mut output, data)?;
    output.flush()?;
    Ok(())
}
