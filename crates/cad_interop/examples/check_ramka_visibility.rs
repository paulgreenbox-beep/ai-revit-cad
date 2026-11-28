//! Real-template verification, using a captured DWG worker result supplied by the caller.
use cad_interop::acadsharp::CadDrawing;
use cad_interop::acadsharp_projection::{DwgModelRegion, project_space_region};
use cad_interop::acadsharp_viewport::compose_model_region_preview;
use cad_interop::dynamic_visibility::{DynamicVisibilityRequest, edit_visibility};
use serde_json::{Value, json};

fn geometry<'a>(drawing: &'a CadDrawing, space: &str, entity: &str) -> &'a Value {
    drawing
        .spaces
        .iter()
        .find(|s| s.handle == space)
        .unwrap()
        .entities
        .iter()
        .find(|e| e.handle == entity)
        .unwrap()
        .geometry
        .as_ref()
        .unwrap()
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args_os()
        .nth(1)
        .ok_or("DWG worker result JSON required")?;
    let mut drawing: CadDrawing = serde_json::from_slice(&std::fs::read(path)?)?;
    let space = drawing
        .spaces
        .iter()
        .find(|s| s.entities.iter().any(|e| e.handle == "67A"))
        .ok_or("Model-space INSERT 67A missing")?
        .handle
        .clone();
    let original = geometry(&drawing, &space, "67A").clone();
    let region = DwgModelRegion {
        min: [50., 0.],
        max: [670., 470.],
    };
    let before = compose_model_region_preview(&drawing, region)?;
    let mut rejected = DynamicVisibilityRequest {
        insert_handle: "67A".into(),
        property_id: "22".into(),
        state: "A3-G".into(),
    };
    assert!(edit_visibility(&mut drawing, &space, &rejected).is_err());
    rejected.property_id = "18".into();
    assert!(edit_visibility(&mut drawing, &space, &rejected).is_err());
    assert_eq!(&original, geometry(&drawing, &space, "67A"));
    let request = DynamicVisibilityRequest {
        insert_handle: "67A".into(),
        property_id: "18".into(),
        state: "Малый штамп".into(),
    };
    let edit = edit_visibility(&mut drawing, &space, &request)?;
    assert_eq!(edit.former_block_handle, "E09");
    assert_eq!(edit.target_block_handle, "132C");
    assert_eq!(edit.canonical_block_handle, "4BD");
    let changed = geometry(&drawing, &space, "67A");
    assert_eq!(changed["position"], original["position"]);
    assert_eq!(changed["dynamicProperties"]["22"], json!("A2-G"));
    for (before, after) in original["attributes"]
        .as_array()
        .unwrap()
        .iter()
        .zip(changed["attributes"].as_array().unwrap())
    {
        for property in ["tag", "text"] {
            assert_eq!(before["geometry"][property], after["geometry"][property]);
        }
        assert_eq!(before["handle"], after["handle"]);
    }
    let after = compose_model_region_preview(&drawing, region)?;
    let projected = project_space_region(&drawing, &space, "Рамка.dwg", None, Some(region))?;
    assert!(!projected.entities.is_empty());
    let before = serde_json::to_vec(&before)?;
    let after = serde_json::to_vec(&after)?;
    assert_ne!(before, after);
    let mut reverse: CadDrawing =
        serde_json::from_slice(&std::fs::read(std::env::args_os().nth(1).unwrap())?)?;
    let layout = reverse
        .spaces
        .iter()
        .find(|s| s.entities.iter().any(|e| e.handle == "12F7"))
        .unwrap()
        .handle
        .clone();
    let request = DynamicVisibilityRequest {
        insert_handle: "12F7".into(),
        property_id: "18".into(),
        state: "Большой штамп".into(),
    };
    let reverse_edit = edit_visibility(&mut reverse, &layout, &request)?;
    assert_eq!(reverse_edit.target_block_handle, "E09");
    println!(
        "{}",
        serde_json::to_string_pretty(
            &json!({"status":"PASS","edit":edit,"reverse_edit":reverse_edit,
        "preview_bytes_before":before.len(),"preview_bytes_after":after.len(),"projected_entities":projected.entities.len()})
        )?
    );
    Ok(())
}
