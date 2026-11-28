use crate::acadsharp::CadSpace;
use crate::acadsharp_projection::is_external;
use serde_json::Value;
use std::collections::BTreeMap;

const MAX_PICTURE_ENTITIES: usize = 64;

pub(super) fn dimension_picture<'a>(
    blocks: &BTreeMap<String, &'a CadSpace>,
    geometry: &Value,
) -> Option<&'a CadSpace> {
    let normal = point(&geometry["normal"])?;
    let [x, y, z] = normal;
    if z <= 0.0 || x.hypot(y) > 1e-10 * z {
        return None;
    }
    let handle = geometry["blockHandle"].as_str()?;
    let block = *blocks.get(&handle.to_ascii_uppercase())?;
    (block
        .name
        .get(..2)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("*D"))
        && block.base_point == Some([0.0; 3])
        && !is_external(block)
        && block.metadata.get("dynamic").and_then(Value::as_bool) != Some(true)
        && block.entities.len() <= MAX_PICTURE_ENTITIES)
        .then_some(block)
}

pub(super) fn dimension_picture_non_geometry(kind: &str, layer: &str) -> bool {
    matches!(kind, "TEXT" | "MTEXT") || (kind == "POINT" && layer.eq_ignore_ascii_case("Defpoints"))
}

pub(super) fn solid_polygon(geometry: &Value) -> Option<Vec<[f64; 3]>> {
    let [x, y, z] = point(&geometry["normal"])?;
    if z <= 0.0 || x.hypot(y) > 1e-10 * z || geometry["thickness"].as_f64()? != 0.0 {
        return None;
    }
    let [a, b, c, d] = geometry["vertices"].as_array()?.as_slice() else {
        return None;
    };
    // DXF SOLID stores the last two corners in the opposite order from the boundary.
    let [a, b, c, d] = [point(a)?, point(b)?, point(c)?, point(d)?];
    let polygon = if c == d {
        vec![a, b, c]
    } else {
        vec![a, b, d, c]
    };
    let mut direction = None;
    for index in 0..polygon.len() {
        let [a, b, c] = [0, 1, 2].map(|offset| polygon[(index + offset) % polygon.len()]);
        let cross = (b[0] - a[0]) * (c[1] - b[1]) - (b[1] - a[1]) * (c[0] - b[0]);
        if !cross.is_finite()
            || cross == 0.0
            || direction.is_some_and(|sign| sign != cross.signum())
        {
            return None;
        }
        direction = Some(cross.signum());
    }
    Some(polygon)
}

fn point(value: &Value) -> Option<[f64; 3]> {
    let [x, y, z] = value.as_array()?.as_slice() else {
        return None;
    };
    let point = [x.as_f64()?, y.as_f64()?, z.as_f64()?];
    point
        .iter()
        .all(|v| v.is_finite() && v.abs() <= 1e12)
        .then_some(point)
}
