//! Recognize a bounded, explicitly annotated Model Space frame from its INSERT.
use crate::acadsharp::{CadDrawing, CadEntity, CadSpace, CadSpaceKind};
use crate::acadsharp_projection::{DwgModelRegion, Transform, is_external};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SourceModelFrame {
    pub insert_handle: String,
    pub block_handle: String,
    pub contour_handle: String,
    pub bounds_m: [[f64; 2]; 2],
    pub format_handle: String,
    pub format_text: String,
    pub paper_mm: Option<[f64; 2]>,
    pub scale_denominator: Option<f64>,
    pub lineweights: Vec<FrameLineweight>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct FrameLineweight {
    pub source_path: String,
    pub width_mm: f64,
}

fn visible(entity: &CadEntity, layer: &str, drawing: &CadDrawing) -> bool {
    entity.metadata.get("invisible").and_then(serde_json::Value::as_bool) != Some(true)
        && layer_visible(layer,drawing)
}

fn layer_visible(layer:&str,drawing:&CadDrawing)->bool {
    !drawing.layers.iter().find(|item|item.name.eq_ignore_ascii_case(layer)).is_some_and(|item| {
        item.metadata.get("isOn").and_then(serde_json::Value::as_bool)==Some(false)
            ||item.metadata.get("flags").and_then(serde_json::Value::as_u64).is_some_and(|flags|flags&1!=0)
    })
}

pub(crate) fn find_model_frame(drawing: &CadDrawing, model: &CadSpace, region: DwgModelRegion, metres: f64) -> Option<SourceModelFrame> {
    if model.kind != CadSpaceKind::Model || !metres.is_finite() || metres <= 0.0 {
        return None;
    }
    let mut frames = model.entities.iter().filter_map(|insert| {
        if insert.kind != "INSERT" || !visible(insert, &insert.layer, drawing) { return None; }
        let geometry = insert.geometry.as_ref()?;
        if geometry["hasSpatialFilter"].as_bool() == Some(true) { return None; }
        let attributes = geometry["attributes"].as_array()?;
        let format = attributes.iter().find(|a| {
            let attr = &a["geometry"];
            let layer = a["layer"].as_str().filter(|layer| *layer != "0").unwrap_or(&insert.layer);
            matches!(attr["tag"].as_str(), Some("FORMAT" | "ФОРМАТ"))
                && a["invisible"].as_bool() != Some(true)
                && !attr["flags"].as_u64().is_some_and(|flags| flags & 1 != 0)
                && layer_visible(layer,drawing)
        })?;
        let format_geometry = &format["geometry"];
        let format_text = format_geometry["multiline"]["text"].as_str()
            .or_else(|| format_geometry["text"].as_str())?.trim();
        if format_text.is_empty() || format_text.len() > 128 { return None; }
        let block_handle = geometry["blockHandle"].as_str()?;
        let block = drawing.spaces.iter().find(|s| s.handle == block_handle && s.kind == CadSpaceKind::Block)?;
        if is_external(block) { return None; }
        let transform = Transform::insert(geometry, block.base_point)?;
        let effective_layer = |entity: &CadEntity| if entity.layer == "0" { insert.layer.clone() } else { entity.layer.clone() };
        let mut contours = block.entities.iter().filter_map(|entity| {
            if !visible(entity, &effective_layer(entity), drawing) { return None; }
            let bounds = rectangle_bounds(entity, transform)?;
            let span = [region.max[0] - region.min[0], region.max[1] - region.min[1]];
            let tolerance = span[0].max(span[1]) * 0.015;
            if (0..2).any(|axis| bounds[0][axis] < region.min[axis] - tolerance
                || bounds[1][axis] > region.max[axis] + tolerance
                || bounds[1][axis] - bounds[0][axis] < span[axis] * 0.85) { return None; }
            let area = (bounds[1][0] - bounds[0][0]) * (bounds[1][1] - bounds[0][1]);
            Some((entity, bounds, area))
        });
        let (contour, bounds, _) = contours.by_ref().max_by(|a, b| a.2.total_cmp(&b.2))?;
        let bounds_m = bounds.map(|point| point.map(|coordinate| coordinate * metres));
        let span_mm = [0, 1].map(|axis| (bounds_m[1][axis] - bounds_m[0][axis]) * 1000.0);
        let paper_and_scale = paper_size(format_text, span_mm);
        let lineweights = block.entities.iter().filter_map(|entity| {
            if !matches!(entity.kind.as_str(), "LINE" | "LWPOLYLINE" | "POLYLINE" | "ARC" | "CIRCLE") {
                return None;
            }
            let layer = drawing.layers.iter().find(|layer| layer.name.eq_ignore_ascii_case(&effective_layer(entity)));
            let value = entity.metadata.get("lineWeight")?.as_i64()?;
            let weight = match value {
                -1 => layer.and_then(|l| l.metadata.get("lineWeight")?.as_i64())?,
                -2 => insert.metadata.get("lineWeight")?.as_i64()?,
                n => n,
            };
            (1..=211).contains(&weight).then(|| FrameLineweight {
                source_path: format!("{}/{}", insert.handle, entity.handle),
                width_mm: weight as f64 / 100.0,
            })
        }).take(256).collect();
        Some(SourceModelFrame { insert_handle:insert.handle.clone(), block_handle:block_handle.into(),
            contour_handle:contour.handle.clone(), bounds_m, format_handle:format["handle"].as_str()?.into(),
            format_text:format_text.into(), paper_mm:paper_and_scale.map(|(paper, _)| paper),
            scale_denominator:paper_and_scale.map(|(_, scale)| scale), lineweights })
    });
    let frame = frames.next()?;
    // A broad or ambiguous selection must be narrowed by the user.
    frames.next().is_none().then_some(frame)
}

fn rectangle_bounds(entity: &CadEntity, transform: Transform) -> Option<[[f64; 2]; 2]> {
    if !matches!(entity.kind.as_str(), "LWPOLYLINE" | "POLYLINE") { return None; }
    let g = entity.geometry.as_ref()?;
    if g["closed"].as_bool() != Some(true) || g["bulges"].as_array().is_some_and(|bulges| {
        bulges.iter().any(|bulge| bulge.as_f64() != Some(0.0))
    }) { return None; }
    let vertices = g["vertices"].as_array()?;
    if !(4..=5).contains(&vertices.len()) { return None; }
    let points = vertices.iter().map(|p| Some(transform.point([p[0].as_f64()?, p[1].as_f64()?, p[2].as_f64()?])))
        .collect::<Option<Vec<_>>>()?;
    if points.iter().flatten().any(|v| !v.is_finite()) || points.iter().any(|p| p[2].abs() > 1e-6) { return None; }
    let min = [0, 1].map(|i| points.iter().map(|p| p[i]).fold(f64::INFINITY, f64::min));
    let max = [0, 1].map(|i| points.iter().map(|p| p[i]).fold(f64::NEG_INFINITY, f64::max));
    let tolerance = (max[0] - min[0]).max(max[1] - min[1]) * 1e-8;
    if (0..2).any(|i| max[i] - min[i] <= tolerance) { return None; }
    let corner = |p: &[f64; 3]| -> Option<usize> {
        let side = |i: usize| if (p[i] - min[i]).abs() <= tolerance { Some(0) }
            else if (p[i] - max[i]).abs() <= tolerance { Some(1) } else { None };
        Some(side(0)? + 2 * side(1)?)
    };
    let corners = points.iter().map(corner).collect::<Option<Vec<_>>>()?;
    if corners.len() == 5 && corners[0] != corners[4] { return None; }
    let corners = &corners[..4];
    if (0..4).any(|i| !matches!(corners[i] ^ corners[(i+1)%4], 1 | 2))
        || corners.iter().fold(0, |mask, n| mask | 1 << n) != 15 { return None; }
    Some([min, max])
}

fn paper_size(format: &str, measured_mm: [f64; 2]) -> Option<([f64; 2], f64)> {
    let plain = format.trim().to_uppercase();
    let separator=plain.char_indices().nth(2).map_or(plain.len(),|(idx,_)|idx);
    let (code, suffix) = plain.split_at(separator);
    let [short, long] = match code {
        "A0" | "А0" => [841.0, 1189.0], "A1" | "А1" => [594.0, 841.0], "A2" | "А2" => [420.0, 594.0],
        "A3" | "А3" => [297.0, 420.0], "A4" | "А4" => [210.0, 297.0], _ => return None,
    };
    let suffix = suffix.trim();
    if !suffix.is_empty() {
        let mut stated = suffix.trim_matches(['(', ')']).split(['X', 'Х', '×']).map(|s| s.trim().parse::<f64>().ok());
        let a = stated.next()??;
        let b = stated.next()??;
        if stated.next().is_some() || a.min(b) != short || a.max(b) != long { return None; }
    }
    let paper = if measured_mm[0] > measured_mm[1] { [long, short] } else { [short, long] };
    let ratios = [measured_mm[0] / paper[0], measured_mm[1] / paper[1]];
    let scale = (ratios[0] + ratios[1]) * 0.5;
    if !scale.is_finite() || !(0.001..=10_000.0).contains(&scale)
        || ((ratios[0] - ratios[1]) / scale).abs() > 1e-5 { return None; }
    // Use the same isotropic scale on both axes and keep the entire source contour.
    Some((paper, ratios[0].max(ratios[1])))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signed_format_and_bounds_agree_before_automatic_sheet() {
        assert_eq!(paper_size("A3 (297x420)", [4200.0, 2970.0]), Some(([420.0, 297.0], 10.0)));
        assert_eq!(paper_size("A3 (297x420)", [2970.0, 4200.0]), Some(([297.0, 420.0], 10.0)));
        assert!(paper_size("A3 (210x297)", [4200.0, 2970.0]).is_none());
        assert!(paper_size("A3", [4200.0, 2700.0]).is_none());
        assert!(paper_size("", [4200.0, 2970.0]).is_none());
    }
}
