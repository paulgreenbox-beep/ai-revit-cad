use serde::Deserialize;
use serde_json::Value;

pub(super) const UNSUPPORTED_LEADER_GEOMETRY: &str = "UNSUPPORTED_LEADER_GEOMETRY";
pub(super) const UNSUPPORTED_LEADER_ARROW: &str = "UNSUPPORTED_LEADER_ARROW";
pub(super) const UNSUPPORTED_LEADER_CONTENT: &str = "UNSUPPORTED_LEADER_CONTENT";
const MAX_LEADER_ITEMS: usize = 4_096;
type Point = [f64; 3];
type Segment = [Point; 2];

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Leader {
    vertices: Vec<Point>,
    path_type: u8,
    normal: Point,
    arrow: Arrow,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MultiLeader {
    roots: Vec<Root>,
    enable_landing: bool,
    enable_dogleg: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Root {
    connection_point: Point,
    direction: Point,
    landing_distance: f64,
    attachment_direction: u8,
    content_valid: bool,
    breaks: Vec<BreakPair>,
    lines: Vec<LeaderLine>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LeaderLine {
    path_type: u8,
    points: Vec<Point>,
    breaks: Vec<LineBreak>,
    arrow: Arrow,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LineBreak {
    segment_index: usize,
    points: Vec<BreakPair>,
}

#[derive(Deserialize)]
struct BreakPair {
    start: Point,
    end: Point,
}

#[derive(Deserialize)]
struct Arrow {
    kind: ArrowKind,
    size: Option<f64>,
}

#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum ArrowKind {
    None,
    ClosedFilled,
    Block,
}

fn valid_point(point: Point) -> bool {
    point
        .into_iter()
        .all(|component| component.is_finite() && component.abs() <= 1.0e12)
}

fn difference(a: Point, b: Point) -> Point {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn advance(origin: Point, vector: Point, factor: f64) -> Point {
    std::array::from_fn(|axis| origin[axis] + vector[axis] * factor)
}

fn dot(a: Point, b: Point) -> f64 {
    a.into_iter().zip(b).map(|(a, b)| a * b).sum()
}

fn checked_points(points: &[Point]) -> Result<(), &'static str> {
    if points.len() > MAX_LEADER_ITEMS || !points.iter().copied().all(valid_point) {
        return Err(UNSUPPORTED_LEADER_GEOMETRY);
    }
    Ok(())
}

fn append_segment(
    segments: &mut Vec<Segment>,
    start: Point,
    end: Point,
) -> Result<(), &'static str> {
    if segments.len() == MAX_LEADER_ITEMS || !valid_point(start) || !valid_point(end) {
        return Err(UNSUPPORTED_LEADER_GEOMETRY);
    }
    let delta = difference(end, start);
    if dot(delta, delta) > 1.0e-20 {
        segments.push([start, end]);
    }
    Ok(())
}

fn append_broken_segment<'a>(
    segments: &mut Vec<Segment>,
    start: Point,
    end: Point,
    breaks: impl Iterator<Item = &'a BreakPair>,
) -> Result<(), &'static str> {
    let delta = difference(end, start);
    let length_squared = dot(delta, delta);
    if length_squared <= 1.0e-20 {
        return Ok(());
    }
    let parameter = |point: Point| {
        let fraction = dot(difference(point, start), delta) / length_squared;
        let error = difference(point, advance(start, delta, fraction));
        (valid_point(point)
            && dot(error, error) <= 1.0e-10 * length_squared.max(1.0)
            && (-1.0e-7..=1.0 + 1.0e-7).contains(&fraction))
        .then_some(fraction.clamp(0.0, 1.0))
    };
    let mut gaps = Vec::new();
    for gap in breaks {
        if gaps.len() >= MAX_LEADER_ITEMS {
            return Err(UNSUPPORTED_LEADER_GEOMETRY);
        }
        let (Some(a), Some(b)) = (parameter(gap.start), parameter(gap.end)) else {
            return Err(UNSUPPORTED_LEADER_GEOMETRY);
        };
        gaps.push((a.min(b), a.max(b)));
    }
    gaps.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
    let mut cursor = 0.0_f64;
    for (a, b) in gaps {
        if a > cursor {
            append_segment(
                segments,
                advance(start, delta, cursor),
                advance(start, delta, a),
            )?;
        }
        cursor = cursor.max(b);
    }
    append_segment(segments, advance(start, delta, cursor), end)
}

fn landing_end(root: &Root, enabled: bool) -> Result<Option<Point>, &'static str> {
    if !enabled || root.attachment_direction == 1 || root.landing_distance == 0.0 {
        return Ok(None);
    }
    let length = dot(root.direction, root.direction).sqrt();
    if !valid_point(root.direction)
        || length <= 1.0e-10
        || root.landing_distance < 0.0
        || root.attachment_direction != 0
    {
        return Err(UNSUPPORTED_LEADER_GEOMETRY);
    }
    let point = advance(
        root.connection_point,
        root.direction,
        root.landing_distance / length,
    );
    valid_point(point)
        .then_some(Some(point))
        .ok_or(UNSUPPORTED_LEADER_GEOMETRY)
}

fn read_multi(geometry: &Value) -> Result<MultiLeader, &'static str> {
    let leader: MultiLeader =
        serde_json::from_value(geometry.clone()).map_err(|_| UNSUPPORTED_LEADER_GEOMETRY)?;
    let mut items = leader.roots.len();
    for root in &leader.roots {
        items = items
            .saturating_add(root.lines.len())
            .saturating_add(root.breaks.len());
        for line in &root.lines {
            items = items
                .saturating_add(line.points.len())
                .saturating_add(line.breaks.len());
            for gap in &line.breaks {
                items = items.saturating_add(gap.points.len());
            }
        }
        if items > MAX_LEADER_ITEMS || !valid_point(root.connection_point) {
            return Err(UNSUPPORTED_LEADER_GEOMETRY);
        }
    }
    Ok(leader)
}

pub(super) fn leader_segments(kind: &str, geometry: &Value) -> Result<Vec<Segment>, &'static str> {
    let mut segments = Vec::new();
    if kind == "LEADER" {
        let leader: Leader =
            serde_json::from_value(geometry.clone()).map_err(|_| UNSUPPORTED_LEADER_GEOMETRY)?;
        if leader.path_type != 0 || leader.vertices.len() < 2 {
            return Err(UNSUPPORTED_LEADER_GEOMETRY);
        }
        checked_points(&leader.vertices)?;
        for vertices in leader.vertices.windows(2) {
            append_segment(&mut segments, vertices[0], vertices[1])?;
        }
        return Ok(segments);
    }

    let leader = read_multi(geometry)?;
    for root in &leader.roots {
        if !root.content_valid {
            continue;
        }
        let mut drawn = false;
        let shelf = landing_end(root, leader.enable_landing).ok().flatten();
        let last = if leader.enable_dogleg {
            root.connection_point
        } else {
            shelf.unwrap_or(root.connection_point)
        };
        for line in &root.lines {
            if line.path_type != 1 || line.points.is_empty() {
                continue;
            }
            checked_points(&line.points)?;
            let points: Vec<_> = line.points.iter().copied().chain([last]).collect();
            for (index, pair) in points.windows(2).enumerate() {
                let gaps = line
                    .breaks
                    .iter()
                    .filter(|gap| gap.segment_index == index)
                    .flat_map(|gap| &gap.points);
                append_broken_segment(&mut segments, pair[0], pair[1], gaps)?;
            }
            drawn = true;
        }
        if let Some(end) = shelf.filter(|_| drawn && leader.enable_dogleg) {
            append_broken_segment(
                &mut segments,
                root.connection_point,
                end,
                root.breaks.iter(),
            )?;
        }
    }
    Ok(segments)
}

pub(super) fn leader_geometry_partial(kind: &str, geometry: &Value) -> bool {
    if kind == "LEADER" {
        return geometry["pathType"].as_u64() != Some(0);
    }
    read_multi(geometry).is_ok_and(|leader| {
        leader.roots.iter().any(|root| {
            !root.content_valid
                || landing_end(root, leader.enable_landing).is_err()
                || root.lines.iter().any(|line| {
                    line.path_type > 1
                        || (line.path_type == 1 && line.points.is_empty())
                        || line
                            .breaks
                            .iter()
                            .any(|gap| gap.segment_index >= line.points.len())
                })
        })
    })
}

pub(super) fn leader_annotation<'a>(kind: &str, geometry: &'a Value) -> Option<&'a Value> {
    let text = &geometry["text"];
    (kind != "LEADER" && text.is_object() && text["text"].as_str().is_some()).then_some(text)
}

pub(super) fn leader_content_unsupported(kind: &str, geometry: &Value) -> bool {
    if kind == "LEADER" {
        return matches!(geometry["creationType"].as_u64(), Some(0..=2))
            && (geometry["annotationHandle"].as_str().is_none()
                || geometry["annotationKind"].as_str() == Some("TOLERANCE"));
    }
    let text = &geometry["text"];
    let has_mask = ["backgroundMask", "backgroundFill"]
        .into_iter()
        .any(|key| text[key].as_bool() == Some(true));
    let text_rule = text.is_object()
        && [
            "textLeftAttachment",
            "textRightAttachment",
            "textTopAttachment",
            "textBottomAttachment",
        ]
        .into_iter()
        .any(|key| matches!(geometry[key].as_u64(), Some(5..=8 | 10)));
    geometry["textFrame"].as_bool() == Some(true)
        || has_mask
        || text_rule
        || text["columnType"].as_u64().unwrap_or(0) != 0
        || match geometry["contentType"].as_u64() {
            Some(0) => false,
            Some(2) => leader_annotation(kind, geometry).is_none(),
            _ => true,
        }
}

fn push_arrow(
    polygons: &mut Vec<Vec<Point>>,
    arrow: &Arrow,
    tip: Point,
    next: Point,
    normal: Point,
) -> Result<(), &'static str> {
    if arrow.kind == ArrowKind::None || arrow.size == Some(0.0) {
        return Ok(());
    }
    if arrow.kind != ArrowKind::ClosedFilled
        || !valid_point(tip)
        || !valid_point(next)
        || !valid_point(normal)
        || normal[0].abs() > 1.0e-9
        || normal[1].abs() > 1.0e-9
        || (normal[2].abs() - 1.0).abs() > 1.0e-9
    {
        return Err(UNSUPPORTED_LEADER_ARROW);
    }
    let size = arrow
        .size
        .filter(|size| size.is_finite() && *size > 0.0 && *size <= 1.0e9)
        .ok_or(UNSUPPORTED_LEADER_ARROW)?;
    let delta = difference(next, tip);
    let length = delta[0].hypot(delta[1]);
    if length <= 1.0e-10 || delta[2].abs() > 1.0e-9 * length.max(1.0) {
        return Err(UNSUPPORTED_LEADER_ARROW);
    }
    let base = advance(tip, delta, size / length);
    let across = [-delta[1] / length, delta[0] / length, 0.0];
    let points = [
        tip,
        advance(base, across, size / 6.0),
        advance(base, across, -size / 6.0),
    ];
    if !points.into_iter().all(valid_point) || polygons.len() == MAX_LEADER_ITEMS {
        return Err(UNSUPPORTED_LEADER_ARROW);
    }
    polygons.push(points.into());
    Ok(())
}

pub(super) fn leader_arrow_polygons(
    kind: &str,
    geometry: &Value,
) -> Result<Vec<Vec<Point>>, &'static str> {
    let mut polygons = Vec::new();
    if kind == "LEADER" {
        let leader: Leader =
            serde_json::from_value(geometry.clone()).map_err(|_| UNSUPPORTED_LEADER_ARROW)?;
        if leader.arrow.kind != ArrowKind::None {
            let [tip, next, ..] = leader.vertices.as_slice() else {
                return Err(UNSUPPORTED_LEADER_ARROW);
            };
            if leader.path_type != 0 {
                return Err(UNSUPPORTED_LEADER_ARROW);
            }
            push_arrow(&mut polygons, &leader.arrow, *tip, *next, leader.normal)?;
        }
        return Ok(polygons);
    }
    let leader = read_multi(geometry).map_err(|_| UNSUPPORTED_LEADER_ARROW)?;
    for root in &leader.roots {
        for line in &root.lines {
            if !root.content_valid || line.path_type == 0 || line.arrow.kind == ArrowKind::None {
                continue;
            }
            let [tip, ..] = line.points.as_slice() else {
                return Err(UNSUPPORTED_LEADER_ARROW);
            };
            if line.path_type != 1 {
                return Err(UNSUPPORTED_LEADER_ARROW);
            }
            let next = line.points.get(1).copied().unwrap_or(root.connection_point);
            push_arrow(&mut polygons, &line.arrow, *tip, next, [0.0, 0.0, 1.0])?;
        }
    }
    Ok(polygons)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn multileader_one_point_has_line_and_landing_but_no_none_arrow() {
        let geometry = json!({"enableLanding":true,"enableDogleg":true,"roots":[{
            "connectionPoint":[8,3,0],"direction":[2,0,0],"landingDistance":2,
            "attachmentDirection":0,"contentValid":true,"breaks":[],"lines":[{
                "pathType":1,"points":[[0,0,0]],"breaks":[],"arrow":{"kind":"none","size":4}}]}]});
        assert_eq!(
            leader_segments("MULTILEADER", &geometry).unwrap(),
            vec![
                [[0.0, 0.0, 0.0], [8.0, 3.0, 0.0]],
                [[8.0, 3.0, 0.0], [10.0, 3.0, 0.0]]
            ]
        );
        assert!(
            leader_arrow_polygons("MULTILEADER", &geometry)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn classic_leader_closed_filled_arrow_points_toward_first_vertex() {
        let geometry = json!({"pathType":0,"normal":[0,0,1],"vertices":[[0,0,0],[5,0,0]],
            "arrow":{"kind":"closed_filled","size":3}});
        assert_eq!(
            leader_arrow_polygons("LEADER", &geometry).unwrap(),
            vec![vec![[0.0, 0.0, 0.0], [3.0, 0.5, 0.0], [3.0, -0.5, 0.0]]]
        );
    }

    #[test]
    fn straight_break_uses_stored_points() {
        let geometry = json!({"enableLanding":false,"enableDogleg":false,"roots":[{
            "connectionPoint":[10,0,0],"direction":[1,0,0],"landingDistance":0,
            "attachmentDirection":0,"contentValid":true,"breaks":[],"lines":[{
                "pathType":1,"points":[[0,0,0]],"breaks":[{"segmentIndex":0,"points":[{"start":[4,0,0],"end":[6,0,0]}]}],
                "arrow":{"kind":"none"}}]}]});
        assert_eq!(
            leader_segments("MLEADER", &geometry).unwrap(),
            vec![
                [[0.0, 0.0, 0.0], [4.0, 0.0, 0.0]],
                [[6.0, 0.0, 0.0], [10.0, 0.0, 0.0]]
            ]
        );
    }
}
