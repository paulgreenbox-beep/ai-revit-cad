//! Bounded preview of native DWG splines and planar solid hatch boundaries.

use drafting_core::{Point2, bulge_curve};
use serde_json::Value;
use std::f64::consts::TAU;

const MAX_POINT: f64 = 1e12;
const MAX_KNOTS: usize = 2_048;
const MAX_DEGREE: usize = 7;
const MAX_HATCH_EDGES: usize = 16_384;
const MAX_HATCH_STRIPS: usize = 780;
const MAX_HATCH_ROWS: usize = 160;
const CURVE_ERROR_ON_PAPER: f64 = 0.018;

type Point = [f64; 3];
type Edge = [Point; 2];

#[derive(Debug, PartialEq, Eq)]
pub(super) enum CurveError {
    Invalid,
    Unsupported,
    Budget,
}

fn numbers(values: &Value, limit: usize) -> Option<Vec<f64>> {
    let values = values.as_array()?;
    if values.len() > limit {
        return None;
    }
    values.iter().map(number).collect()
}

fn number(value: &Value) -> Option<f64> {
    value.as_f64().filter(|v| v.abs() <= MAX_POINT)
}

fn point(value: &Value) -> Option<Point> {
    match value.as_array()?.as_slice() {
        [x, y] => Some([number(x)?, number(y)?, 0.]),
        [x, y, z] => Some([number(x)?, number(y)?, number(z)?]),
        _ => None,
    }
}

pub(super) fn spline_segments(geometry: &Value, scale: f64) -> Result<Vec<Edge>, CurveError> {
    Ok(spline_points(geometry, scale)?.windows(2).filter(|p| p[0] != p[1])
        .map(|p| [p[0], p[1]]).collect())
}

fn spline_points(geometry: &Value, scale: f64) -> Result<Vec<Point>, CurveError> {
    let degree = geometry["degree"].as_u64().filter(|v| (1..=MAX_DEGREE as u64).contains(v))
        .ok_or(CurveError::Unsupported)? as usize;
    let controls = geometry["controlPoints"].as_array().ok_or(CurveError::Invalid)?;
    let count = controls.len();
    if count > MAX_KNOTS || count <= degree {
        return Err(CurveError::Unsupported);
    }
    let knots = numbers(&geometry["knots"], MAX_KNOTS).ok_or(CurveError::Invalid)?;
    if knots.len() != count + degree + 1 || knots.windows(2).any(|k| k[0] > k[1]) || knots[degree] >= knots[count] {
        return Err(CurveError::Invalid);
    }
    let weights = if geometry["rational"].as_bool()==Some(false) {
        // Non-rational HATCH edges carry default zero slots in the DWG reader.
        Vec::new()
    } else {
        numbers(&geometry["weights"], MAX_KNOTS).ok_or(CurveError::Invalid)?
    };
    if !weights.is_empty() && (weights.len() != count || weights.iter().any(|w| *w <= 0.0)) {
        return Err(CurveError::Invalid);
    }
    let controls = controls.iter().enumerate().map(|(i, value)| {
        let [x, y, z] = point(value)?;
        let w = weights.get(i).copied().unwrap_or(1.0);
        Some([x * w, y * w, z * w, w])
    }).collect::<Option<Vec<_>>>().ok_or(CurveError::Invalid)?;
    let curve = |span: usize, t: f64| -> Result<Point, CurveError> {
        let mut work = [[0.0; 4]; MAX_DEGREE + 1];
        work[..=degree].copy_from_slice(&controls[span-degree..=span]);
        for row in 1..=degree {
            for column in (row..=degree).rev() {
                let i = span - degree + column;
                let length = knots[i+degree-row+1]-knots[i];
                if length <= 0.0 {
                    return Err(CurveError::Invalid);
                }
                let alpha = ((t-knots[i])/length).clamp(0.0, 1.0);
                for axis in 0..4 {
                    work[column][axis] = (work[column][axis]-work[column-1][axis])
                        .mul_add(alpha, work[column-1][axis]);
                }
            }
        }
        let [x, y, z, w] = work[degree];
        let result = [x/w,y/w,z/w];
        result.into_iter().all(|v| v.abs() <= MAX_POINT).then_some(result).ok_or(CurveError::Invalid)
    };
    let mut path = Vec::new();
    for span in degree..count {
        let a = knots[span];
        let b = knots[span+1];
        if a == b { continue; }
        let start = curve(span,a)?;
        let end = curve(span,b)?;
        if let Some(&last) = path.last() {
            if !near(last,start) { return Err(CurveError::Unsupported); }
        } else {
            path.push(start);
        }
        let mut queue = vec![(a,b,start,end,0)];
        while let Some((u,v,first,last,depth)) = queue.pop() {
            if path.len() >= MAX_HATCH_EDGES { return Err(CurveError::Budget); }
            let middle = u+(v-u)*0.5;
            let q2 = curve(span,middle)?;
            let deviation = |p:Point, ratio:f64| -> f64 {
                (0..3).map(|axis| (p[axis]-(last[axis]-first[axis]).mul_add(ratio,first[axis])).powi(2)).sum::<f64>().sqrt()
            };
            let error = deviation(q2,0.5)
                .max(deviation(curve(span,u+(v-u)*0.25)?,0.25))
                .max(deviation(curve(span,u+(v-u)*0.75)?,0.75));
            if depth < 5 && error*scale > CURVE_ERROR_ON_PAPER {
                queue.push((middle,v,q2,last,depth+1));
                queue.push((u,middle,first,q2,depth+1));
            } else {
                path.push(last);
            }
        }
    }
    Ok(path)
}

fn near(a: Point,b: Point) -> bool {
    a.into_iter().zip(b).all(|(a,b)| (a-b).abs() <= 1e-6+1e-11*a.abs().max(b.abs()))
}

fn arc_steps(radius: f64, sweep: f64, scale: f64) -> usize {
    let step = 4.0*(CURVE_ERROR_ON_PAPER/(2.0*radius*scale)).sqrt().min(1.0).asin();
    ((sweep.abs()/step).ceil() as usize).clamp(1,128)
}

fn hatch_edge(edge: &Value, scale: f64) -> Result<Vec<Point>, CurveError> {
    match edge["kind"].as_str() {
        Some("LINE") => Ok(vec![point(&edge["start"]).ok_or(CurveError::Invalid)?,point(&edge["end"]).ok_or(CurveError::Invalid)?]),
        Some("ARC") => {
            let [x,y,z] = point(&edge["center"]).ok_or(CurveError::Invalid)?;
            let radius = number(&edge["radius"]).filter(|v| *v>0.0).ok_or(CurveError::Invalid)?;
            let a = number(&edge["startAngle"]).ok_or(CurveError::Invalid)?;
            let b = number(&edge["endAngle"]).ok_or(CurveError::Invalid)?;
            let ccw = edge["counterClockwise"].as_bool().ok_or(CurveError::Invalid)?;
            let sweep = if (b-a).abs() >= TAU-1e-10 { TAU } else { (b-a).rem_euclid(TAU) };
            let steps = arc_steps(radius,sweep,scale);
            Ok((0..=steps).map(|index| {
                let raw_angle = a+sweep*index as f64/steps as f64;
                let angle = if ccw { raw_angle } else { -raw_angle };
                let (sin,cos) = angle.sin_cos();
                [radius.mul_add(cos,x),radius.mul_add(sin,y),z]
            }).collect())
        }
        Some("SPLINE") => spline_points(edge,scale),
        Some("POLYLINE") => {
            let vertices = edge["vertices"].as_array().filter(|points| (2..=MAX_HATCH_EDGES).contains(&points.len()))
                .ok_or(CurveError::Invalid)?.iter().map(point).collect::<Option<Vec<_>>>().ok_or(CurveError::Invalid)?;
            let bulges = numbers(&edge["bulges"],MAX_HATCH_EDGES).ok_or(CurveError::Invalid)?;
            if !bulges.is_empty() && bulges.len()!=vertices.len() { return Err(CurveError::Invalid); }
            let closed = edge["closed"].as_bool().ok_or(CurveError::Invalid)?;
            let mut path = vec![vertices[0]];
            for i in 0..vertices.len()-usize::from(!closed) {
                let a = vertices[i];
                let b = vertices[(i+1)%vertices.len()];
                let bulge = bulges.get(i).copied().unwrap_or(0.);
                if bulge != 0.0 {
                    let arc = bulge_curve(Point2::new(a[0],a[1]),Point2::new(b[0],b[1]),bulge)
                        .map_err(|_| CurveError::Invalid)?.ok_or(CurveError::Invalid)?;
                    let steps = arc_steps(arc.radius,arc.sweep_angle,scale);
                    for i in 1..steps {
                        let v = arc.point(i as f64/steps as f64);
                        path.push([v.x,v.y,a[2]]);
                    }
                }
                path.push(b);
                if path.len()>MAX_HATCH_EDGES { return Err(CurveError::Budget); }
            }
            Ok(path)
        }
        _ => Err(CurveError::Unsupported),
    }
}

pub(super) fn solid_hatch(geometry: &Value, scale: f64) -> Result<Vec<Vec<Point>>,CurveError> {
    if geometry["solid"].as_bool()!=Some(true) || point(&geometry["normal"])!=Some([0.,0.,1.]) {
        return Err(CurveError::Unsupported);
    }
    let elevation = number(&geometry["elevation"]).ok_or(CurveError::Invalid)?;
    let style = geometry["style"].as_u64().filter(|v| *v<=2).ok_or(CurveError::Unsupported)?;
    let paths = geometry["paths"].as_array().filter(|items| (1..=120).contains(&items.len())).ok_or(CurveError::Budget)?;
    let mut edges = Vec::new();
    for item in paths {
        let flags = item["flags"].as_u64().ok_or(CurveError::Invalid)?;
        let keep_mask = if style==1 { 1|16 } else { 1 };
        if style!=0 && flags&keep_mask==0 { continue; }
        let mut contour = Vec::new();
        for edge in item["edges"].as_array().filter(|items| items.len()<=MAX_HATCH_EDGES).ok_or(CurveError::Budget)? {
            let mut part = hatch_edge(edge,scale)?;
            let first = *part.first().ok_or(CurveError::Invalid)?;
            let skip = usize::from(!contour.is_empty());
            if let Some(&previous) = contour.last() && !near(first,previous) {
                if !part.last().is_some_and(|&end| near(end,previous)) { return Err(CurveError::Invalid); }
                part.reverse();
            }
            contour.extend(part.into_iter().skip(skip));
            if edges.len()+contour.len()>MAX_HATCH_EDGES { return Err(CurveError::Budget); }
        }
        if contour.len()<4 || !near(contour[0],*contour.last().ok_or(CurveError::Invalid)?) {
            return Err(CurveError::Invalid);
        }
        let first = contour[0];
        *contour.last_mut().unwrap() = first;
        for w in contour.windows(2) {
            let [a,b] = [w[0],w[1]];
            if a[1]!=b[1] { edges.push(if a[1]<b[1] { [a,b] } else { [b,a] }); }
        }
    }
    hatch_strips(edges,elevation,scale)
}

fn hatch_strips(mut edges:Vec<Edge>, z:f64, scale:f64) -> Result<Vec<Vec<Point>>,CurveError> {
    edges.sort_unstable_by(|a,b| a[0][1].total_cmp(&b[0][1]));
    let range = edges.first().map(|a| a[0][1]).ok_or(CurveError::Invalid)?;
    let top = edges.iter().map(|edge| edge[1][1]).fold(range,f64::max);
    let mut rows = (((top-range)*scale/0.035).ceil() as usize).clamp(12,MAX_HATCH_ROWS);
    // Horizontal bands approximate the original filled contours at paper scale.
    // Evaluate edges by containment parity so holes do not receive fill.
    loop {
        let dy = (top-range)/rows as f64;
        let mut strips = Vec::new();
        let mut intersections = Vec::new();
        let mut active = Vec::<&Edge>::new();
        let mut next = 0usize;
        for row in 0..rows {
            let y = dy.mul_add(row as f64,range);
            let scan_y = y+dy*0.5;
            while next<edges.len() && edges[next][0][1]<=scan_y {
                active.push(&edges[next]);
                next += 1;
            }
            active.retain(|edge| scan_y<edge[1][1]);
            intersections.clear();
            intersections.extend(active.iter().map(|[a,b]| {
                (b[0]-a[0]).mul_add((scan_y-a[1])/(b[1]-a[1]),a[0])
            }));
            intersections.sort_unstable_by(f64::total_cmp);
            if intersections.len()%2!=0 { return Err(CurveError::Invalid); }
            for span in intersections.chunks_exact(2) {
                let [left,right] = [span[0],span[1]];
                if right>left {
                    strips.push(vec![[left,y,z],[right,y,z],[right,y+dy,z],[left,y+dy,z]]);
                }
            }
            if strips.len()>MAX_HATCH_STRIPS { break; }
        }
        if strips.len()<=MAX_HATCH_STRIPS {
            return Ok(strips);
        }
        if rows<=12 { return Err(CurveError::Budget); }
        rows = (rows/2).max(12);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn bezier_spline_uses_native_control_points_and_knots() {
        let geometry = json!({"degree":2,"controlPoints":[[0,0,0],[1,2,0],[2,0,0]],
            "knots":[0,0,0,1,1,1],"weights":[]});
        let path = spline_points(&geometry,1.).unwrap();
        assert_eq!(path.first(),Some(&[0.,0.,0.]));
        assert_eq!(path.last(),Some(&[2.,0.,0.]));
        assert!(path.contains(&[1.,1.,0.]));
    }

    #[test]
    fn hatch_keeps_a_hole_open_and_checks_closure() {
        let outer = json!({"flags":3,"edges":[{"kind":"POLYLINE","closed":true,
            "vertices":[[0,0],[6,0],[6,6],[0,6]],"bulges":[]}]});
        let hole = json!({"flags":18,"edges":[{"kind":"POLYLINE","closed":true,
            "vertices":[[2,2],[4,2],[4,4],[2,4]],"bulges":[]}]});
        let mut geometry = json!({"normal":[0,0,1],"solid":true,"elevation":0,"style":0,"paths":[outer,hole]});
        let fills = solid_hatch(&geometry,1.).unwrap();
        let area: f64 = fills.iter().map(|strip| (strip[2][0]-strip[0][0])*(strip[2][1]-strip[0][1])).sum();
        assert!((area-32.0).abs()<0.1);
        assert!(!fills.iter().any(|s| s[0][0]<3. && s[2][0]>3. && s[0][1]<3. && s[2][1]>3.));
        geometry["paths"][0]["edges"][0]["closed"] = json!(false);
        assert_eq!(solid_hatch(&geometry,1.),Err(CurveError::Invalid));
    }
}
