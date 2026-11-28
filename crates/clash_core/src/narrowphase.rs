//! Triangle-solid predicates. All coordinates used in predicates are rebased.
//! Distances are distances between triangle features, never AABB distances or
//! a claimed minimum translation/penetration depth. AABB tests only prune work.
use viewer_core::{Aabb, Triangle, Vec3};

use crate::broadphase::{CpuAabbIndex, bounds_distance, expand_bounds};
use crate::model::{
    ClashClassification, ClashResult, PairGeometryResult, PreparedObject, WorkBudget,
};

type Tri = [Vec3; 3];
const METHOD: &str = "rebased_triangle_features_and_solid_angle";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Location {
    Inside,
    Outside,
    Boundary,
    Ambiguous,
}

#[derive(Clone, Copy)]
struct Distance {
    value: f64,
    a: Vec3,
    b: Vec3,
}
impl Distance {
    fn new(a: Vec3, b: Vec3) -> Self {
        Self {
            value: (a - b).length(),
            a,
            b,
        }
    }
    fn consider(&mut self, a: Vec3, b: Vec3) {
        let candidate = Self::new(a, b);
        if candidate.value < self.value {
            *self = candidate;
        }
    }
}

fn local(triangle: &Triangle, origin: Vec3) -> Tri {
    triangle.vertices.map(|p| p - origin)
}
fn edges(t: Tri) -> [(Vec3, Vec3); 3] {
    [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])]
}
fn normal(t: Tri) -> Vec3 {
    let n = (t[1] - t[0]).cross(t[2] - t[0]);
    n / n.length()
}
fn scale_of(t: Tri) -> f64 {
    edges(t)
        .iter()
        .map(|(a, b)| (*b - *a).length())
        .fold(0.0, f64::max)
}
fn numerical_floor(scale: f64) -> f64 {
    scale.max(1.0) * f64::EPSILON * 128.0
}
fn point_segment(p: Vec3, a: Vec3, b: Vec3) -> Vec3 {
    let edge = b - a;
    let l2 = edge.length_squared();
    if l2 == 0.0 {
        a
    } else {
        a + edge * ((p - a).dot(edge) / l2).clamp(0.0, 1.0)
    }
}
fn inside_triangle(p: Vec3, t: Tri, n: Vec3, epsilon: f64) -> bool {
    edges(t)
        .iter()
        .all(|(a, b)| n.dot((*b - *a).cross(p - *a)) >= -epsilon * (*b - *a).length())
}
fn point_triangle(p: Vec3, t: Tri) -> Vec3 {
    let n = normal(t);
    let projected = p - n * (p - t[0]).dot(n);
    if inside_triangle(projected, t, n, 0.0) {
        return projected;
    }
    let mut best = Distance::new(p, t[0]);
    for (a, b) in edges(t) {
        best.consider(p, point_segment(p, a, b));
    }
    best.b
}

// Endpoint/segment features plus the unconstrained interior/interior minimum
// exhaust the segment distance cases. Cross products avoid subtracting the
// nearly equal squared dot products of almost parallel directions.
fn segment_distance(p: Vec3, p1: Vec3, q: Vec3, q1: Vec3) -> Distance {
    let mut best = Distance::new(p, point_segment(p, q, q1));
    best.consider(p1, point_segment(p1, q, q1));
    best.consider(point_segment(q, p, p1), q);
    best.consider(point_segment(q1, p, p1), q1);
    let u = p1 - p;
    let v = q1 - q;
    let cross = u.cross(v);
    let denominator = cross.length_squared();
    if denominator > 0.0 {
        let delta = q - p;
        let s = delta.cross(v).dot(cross) / denominator;
        let t = delta.cross(u).dot(cross) / denominator;
        if (0.0..=1.0).contains(&s) && (0.0..=1.0).contains(&t) {
            best.consider(p + u * s, q + v * t);
        }
    }
    best
}

fn segment_face(a: Vec3, b: Vec3, t: Tri, epsilon: f64) -> Option<Vec3> {
    let n = normal(t);
    let da = (a - t[0]).dot(n);
    let db = (b - t[0]).dot(n);
    if !((da <= 0.0 && db >= 0.0) || (db <= 0.0 && da >= 0.0)) || da == db {
        return None;
    }
    let fraction = da / (da - db);
    let point = a + (b - a) * fraction;
    inside_triangle(point, t, n, epsilon).then_some(point)
}

// A positive common chord through the strict interiors of both triangles is a
// transverse crossing of the two manifold surfaces, hence positive volume
// overlap. Contacts at triangle edges are resolved using solid probes instead.
fn transverse(a: Tri, b: Tri, tolerance: f64) -> bool {
    let na = normal(a);
    let nb = normal(b);
    let direction = na.cross(nb);
    if direction.length() <= f64::EPSILON * 128.0 {
        return false;
    }
    let direction = direction / direction.length();
    fn chord(t: Tri, point: Vec3, n: Vec3, direction: Vec3, tol: f64) -> Option<(f64, f64)> {
        let d = t.map(|v| (v - point).dot(n));
        if !d.iter().any(|v| *v > tol) || !d.iter().any(|v| *v < -tol) {
            return None;
        }
        let mut lo = f64::INFINITY;
        let mut hi = f64::NEG_INFINITY;
        for i in 0..3 {
            let j = (i + 1) % 3;
            if (d[i] <= 0.0 && d[j] >= 0.0) || (d[j] <= 0.0 && d[i] >= 0.0) {
                if d[i] == d[j] {
                    continue;
                }
                let p = t[i] + (t[j] - t[i]) * (d[i] / (d[i] - d[j]));
                let projection = p.dot(direction);
                lo = lo.min(projection);
                hi = hi.max(projection);
            }
        }
        (lo <= hi).then_some((lo, hi))
    }
    match (
        chord(a, b[0], nb, direction, tolerance),
        chord(b, a[0], na, direction, tolerance),
    ) {
        (Some((al, ah)), Some((bl, bh))) => ah.min(bh) - al.max(bl) > tolerance,
        _ => false,
    }
}

// All triangle closest-feature cases: six vertex/face, nine edge/edge and
// edge/face intersections. The latter are essential for crossed thin rods.
fn triangle_distance(
    a: Tri,
    b: Tri,
    epsilon: f64,
    near: f64,
    contacts: &mut Vec<Vec3>,
) -> Distance {
    let mut best = Distance::new(a[0], b[0]);
    let mut add = |pa: Vec3, pb: Vec3| {
        let distance = Distance::new(pa, pb);
        if distance.value <= near {
            contacts.push((pa + pb) * 0.5);
        }
        if distance.value < best.value {
            best = distance;
        }
    };
    for p in a {
        add(p, point_triangle(p, b));
    }
    for p in b {
        add(point_triangle(p, a), p);
    }
    for (p, p1) in edges(a) {
        for (q, q1) in edges(b) {
            let d = segment_distance(p, p1, q, q1);
            add(d.a, d.b);
        }
        if let Some(hit) = segment_face(p, p1, b, epsilon) {
            add(hit, hit);
        }
    }
    for (q, q1) in edges(b) {
        if let Some(hit) = segment_face(q, q1, a, epsilon) {
            add(hit, hit);
        }
    }
    best
}

// The signed solid-angle winding number is valid for an audited, consistently
// oriented, connected closed manifold, including concave solids. Boundary
// points and non-integer/ill-conditioned sums never become an outside result.
fn locate(
    point: Vec3,
    triangles: &[Triangle],
    origin: Vec3,
    tolerance: f64,
    work: &mut WorkBudget,
) -> ClashResult<Location> {
    let mut sum = 0.0;
    let mut compensation = 0.0;
    for triangle in triangles {
        work.charge()?;
        let t = local(triangle, origin);
        if (point - point_triangle(point, t)).length() <= tolerance {
            return Ok(Location::Boundary);
        }
        let [a, b, c] = t.map(|v| v - point);
        let la = a.length();
        let lb = b.length();
        let lc = c.length();
        let numerator = a.dot(b.cross(c));
        let denominator = la * lb * lc + a.dot(b) * lc + b.dot(c) * la + c.dot(a) * lb;
        if !numerator.is_finite()
            || !denominator.is_finite()
            || (numerator == 0.0 && denominator == 0.0)
        {
            return Ok(Location::Ambiguous);
        }
        let angle = 2.0 * numerator.atan2(denominator);
        let corrected = angle - compensation;
        let next = sum + corrected;
        compensation = (next - sum) - corrected;
        sum = next;
    }
    let winding = sum.abs() / (4.0 * std::f64::consts::PI);
    let error = (triangles.len() as f64 * f64::EPSILON * 256.0).max(1.0e-7);
    Ok(if winding <= error {
        Location::Outside
    } else if (winding - 1.0).abs() <= error {
        Location::Inside
    } else {
        Location::Ambiguous
    })
}

pub(crate) fn find_interior_witness(
    triangles: &[Triangle],
    tolerance: f64,
    work: &mut WorkBudget,
) -> ClashResult<Option<Vec3>> {
    if triangles.is_empty() {
        return Ok(None);
    }
    let bounds = triangles
        .iter()
        .map(|t| t.bounds())
        .reduce(Aabb::union)
        .unwrap();
    let origin = bounds.center();
    if locate(Vec3::ZERO, triangles, origin, tolerance, work)? == Location::Inside {
        return Ok(Some(origin));
    }
    // A concave prism (for example an I profile) need not contain its AABB
    // center. Probe both sides of well-spaced triangle interiors; winding, not
    // the assumed normal orientation, certifies the retained witness.
    for sample in 0..triangles.len().min(24) {
        let t = local(
            &triangles[sample * triangles.len() / triangles.len().min(24)],
            origin,
        );
        let centroid = (t[0] + t[1] + t[2]) / 3.0;
        let n = normal(t);
        let shortest = edges(t)
            .iter()
            .map(|(a, b)| (*b - *a).length())
            .fold(f64::INFINITY, f64::min);
        for step in [tolerance * 16.0, shortest * 1.0e-5, shortest * 0.01] {
            if step <= tolerance * 2.0 {
                continue;
            }
            for sign in [-1.0, 1.0] {
                let point = centroid + n * (step * sign);
                if locate(point, triangles, origin, tolerance, work)? == Location::Inside {
                    return Ok(Some(point + origin));
                }
            }
        }
    }
    Ok(None)
}

pub(crate) fn audit_self_intersections(
    triangles: &[Triangle],
    tolerance: f64,
    work: &mut WorkBudget,
) -> ClashResult<Option<String>> {
    if triangles.is_empty() {
        return Ok(Some("empty mesh".into()));
    }
    let bounds: Vec<_> = triangles.iter().map(|t| t.bounds()).collect();
    let index = CpuAabbIndex::build(&bounds)?;
    let origin = bounds.iter().copied().reduce(Aabb::union).unwrap().center();
    let mut visits = 0;
    for (i, triangle) in triangles.iter().enumerate() {
        let a = local(triangle, origin);
        for j in index.query(expand_bounds(bounds[i], tolerance), &mut visits) {
            if j <= i {
                continue;
            }
            work.charge()?;
            let b = local(&triangles[j], origin);
            let shared: Vec<_> = a.iter().copied().filter(|p| b.contains(p)).collect();
            if shared.len() == 3 {
                return Ok(Some(format!("duplicate/coincident triangles {i} and {j}")));
            }
            if shared.len() == 2 {
                // Noncoplanar triangles sharing an edge can meet only there.
                // Coplanar adjacent triangles must occupy opposite halfplanes.
                let other_a = *a.iter().find(|p| !shared.contains(p)).unwrap();
                let other_b = *b.iter().find(|p| !shared.contains(p)).unwrap();
                if (other_b - a[0]).dot(normal(a)).abs() <= tolerance {
                    let edge = shared[1] - shared[0];
                    let side_a = edge.cross(other_a - shared[0]);
                    let side_b = edge.cross(other_b - shared[0]);
                    if side_a.dot(side_b) >= 0.0 {
                        return Ok(Some(format!(
                            "overlapping or ambiguous adjacent triangles {i} and {j}"
                        )));
                    }
                }
                continue;
            }
            let mut contacts = Vec::new();
            let epsilon = numerical_floor(scale_of(a).max(scale_of(b)));
            let distance = triangle_distance(a, b, epsilon, tolerance, &mut contacts);
            if shared.is_empty() && distance.value <= tolerance {
                return Ok(Some(format!(
                    "self-intersection or unresolved nonadjacent contact between triangles {i} and {j}"
                )));
            }
            if shared.len() == 1
                && contacts
                    .iter()
                    .any(|p| (*p - shared[0]).length() > tolerance * 2.0)
            {
                return Ok(Some(format!(
                    "triangles {i} and {j} cross beyond their shared vertex"
                )));
            }
        }
    }
    Ok(None)
}

fn result(
    classification: ClashClassification,
    separation: f64,
    boundary: f64,
    witnesses: Vec<Vec3>,
    reason: &str,
) -> PairGeometryResult {
    PairGeometryResult {
        classification,
        separation_m: Some(separation),
        boundary_distance_m: Some(boundary),
        method: METHOD.into(),
        reasons: vec![reason.into()],
        witnesses,
    }
}
fn unverified(reason: &str) -> PairGeometryResult {
    PairGeometryResult {
        classification: ClashClassification::Unverified,
        separation_m: None,
        boundary_distance_m: None,
        method: METHOD.into(),
        reasons: vec![reason.into()],
        witnesses: Vec::new(),
    }
}

// A support plane separating every vertex separates the entire triangular
// surfaces and their bounded interiors, including nonconvex solids. It is a
// sufficient touching proof, never a replacement for feature distance.
fn support_separates(
    a: &[Triangle],
    b: &[Triangle],
    origin: Vec3,
    axis: Vec3,
    tolerance: f64,
    work: &mut WorkBudget,
) -> ClashResult<bool> {
    let length = axis.length();
    if length <= f64::EPSILON * 128.0 {
        return Ok(false);
    }
    let axis = axis / length;
    fn interval(
        ts: &[Triangle],
        origin: Vec3,
        axis: Vec3,
        work: &mut WorkBudget,
    ) -> ClashResult<(f64, f64)> {
        let mut lo = f64::INFINITY;
        let mut hi = f64::NEG_INFINITY;
        for t in ts {
            work.charge()?;
            for p in t.vertices {
                let d = (p - origin).dot(axis);
                lo = lo.min(d);
                hi = hi.max(d);
            }
        }
        Ok((lo, hi))
    }
    let (al, ah) = interval(a, origin, axis, work)?;
    let (bl, bh) = interval(b, origin, axis, work)?;
    Ok(ah <= bl + tolerance || bh <= al + tolerance)
}

// Aligned partially overlapping solids can intersect solely along shared face
// planes and triangulation edges. The first nearest contacts may consequently
// all be on corners, where normal-only offsets stay on another boundary. A
// triangle interior strictly inside the other solid supplies a better probe.
// Each accepted result still contains an explicit point certified in BOTH
// interiors; a failed bounded search is not a disjointness proof.
fn face_interior_overlap(
    a: &[Triangle],
    b: &[Triangle],
    origin: Vec3,
    tolerance: f64,
    work: &mut WorkBudget,
) -> ClashResult<Option<Vec3>> {
    let samples = a.len().min(24);
    for sample in 0..samples {
        let t = local(&a[sample * a.len() / samples], origin);
        let centroid = (t[0] + t[1] + t[2]) / 3.0;
        if locate(centroid, b, origin, tolerance, work)? != Location::Inside {
            continue;
        }
        let n = normal(t);
        for step in [tolerance * 16.0, scale_of(t) * 1.0e-5] {
            if step <= tolerance * 2.0 {
                continue;
            }
            for sign in [-1.0, 1.0] {
                let probe = centroid + n * (step * sign);
                if locate(probe, a, origin, tolerance, work)? == Location::Inside
                    && locate(probe, b, origin, tolerance, work)? == Location::Inside
                {
                    return Ok(Some(probe + origin));
                }
            }
        }
    }
    Ok(None)
}

pub(crate) fn analyze_pair(
    a: &PreparedObject,
    b: &PreparedObject,
    tolerance: f64,
    work: &mut WorkBudget,
) -> ClashResult<PairGeometryResult> {
    if !a.verified || !b.verified || a.triangles.is_empty() || b.triangles.is_empty() {
        return Ok(unverified(
            "both objects require independently audited closed triangle solids and matching provenance",
        ));
    }
    let (Some(ab), Some(bb), Some(aw), Some(bw)) =
        (a.bounds, b.bounds, a.interior_witness, b.interior_witness)
    else {
        return Ok(unverified(
            "missing closed-solid bounds or certified interior witness",
        ));
    };
    let origin = ab.union(bb).center();
    let floor = numerical_floor(ab.union(bb).extent().length());
    if floor > tolerance * 0.25 {
        return Ok(unverified(
            "requested tolerance is below the guarded floating-point resolution of this pair",
        ));
    }
    let b_bounds: Vec<_> = b.triangles.iter().map(|t| t.bounds()).collect();
    let temporary_index;
    let index = if let Some(index) = b.triangle_index.as_ref() {
        index
    } else {
        temporary_index = CpuAabbIndex::build(&b_bounds)?;
        &temporary_index
    };
    work.charge()?;
    let mut scratch = Vec::new();
    let mut nearest = triangle_distance(
        local(&a.triangles[0], origin),
        local(&b.triangles[0], origin),
        floor,
        tolerance,
        &mut scratch,
    );
    let mut contact_frames: Vec<(Tri, Tri, Vec3)> = Vec::new();
    let mut visits = 0;
    for ta in &a.triangles {
        let a_bounds = ta.bounds();
        let la = local(ta, origin);
        let mut candidates = index.query(
            expand_bounds(a_bounds, nearest.value + tolerance + floor),
            &mut visits,
        );
        candidates.sort_unstable_by(|i, j| {
            bounds_distance(a_bounds, b_bounds[*i])
                .total_cmp(&bounds_distance(a_bounds, b_bounds[*j]))
                .then_with(|| i.cmp(j))
        });
        for j in candidates {
            if bounds_distance(a_bounds, b_bounds[j]) > nearest.value + tolerance + floor {
                continue;
            }
            work.charge()?;
            let lb = local(&b.triangles[j], origin);
            if transverse(la, lb, tolerance) {
                return Ok(result(
                    ClashClassification::Penetration,
                    0.0,
                    0.0,
                    vec![],
                    "transverse triangle-surface crossing proves positive solid overlap; separation is not penetration depth",
                ));
            }
            scratch.clear();
            let d = triangle_distance(la, lb, floor, tolerance, &mut scratch);
            if d.value < nearest.value {
                nearest = d;
            }
            if d.value <= tolerance && contact_frames.len() < 8 {
                contact_frames.push((la, lb, (d.a + d.b) * 0.5));
            }
        }
    }
    if !nearest.value.is_finite() {
        return Ok(unverified(
            "triangle feature distance was numerically indeterminate",
        ));
    }
    let a_in_b = locate(aw - origin, &b.triangles, origin, tolerance, work)?;
    let b_in_a = locate(bw - origin, &a.triangles, origin, tolerance, work)?;
    if a_in_b == Location::Inside || b_in_a == Location::Inside {
        let witness = if a_in_b == Location::Inside { aw } else { bw };
        return Ok(result(
            ClashClassification::Penetration,
            0.0,
            nearest.value,
            vec![witness],
            "certified point lies in both solid interiors; positive boundary distance under containment is not penetration depth",
        ));
    }
    if nearest.value > tolerance {
        // For connected closed surfaces with no crossing, interior witnesses
        // outside both solids exclude containment (Jordan separation).
        if a_in_b != Location::Outside || b_in_a != Location::Outside {
            return Ok(unverified(
                "containment could not be excluded by certified interior point locations",
            ));
        }
        return Ok(result(
            ClashClassification::Separated,
            nearest.value,
            nearest.value,
            vec![nearest.a + origin, nearest.b + origin],
            "minimum Euclidean triangle-feature distance between disjoint closed solids",
        ));
    }
    let mut overlap = face_interior_overlap(&a.triangles, &b.triangles, origin, tolerance, work)?;
    if overlap.is_none() {
        overlap = face_interior_overlap(&b.triangles, &a.triangles, origin, tolerance, work)?;
    }
    if let Some(witness) = overlap {
        return Ok(result(
            ClashClassification::Penetration,
            0.0,
            nearest.value,
            vec![witness],
            "a probe from a triangle interior is certified inside both closed solids",
        ));
    }
    // Coincident meshes and crossings exactly on triangulation edges require
    // local solid probes. A successful probe is positive evidence; unsuccessful
    // probes are never treated as proof of disjointness.
    for &(ta, tb, p) in &contact_frames {
        let na = normal(ta);
        let nb = normal(tb);
        for direction in [na, nb, na + nb, na - nb] {
            if direction.length() <= f64::EPSILON * 128.0 {
                continue;
            }
            let direction = direction / direction.length();
            for step in [tolerance * 16.0, scale_of(ta).min(scale_of(tb)) * 1.0e-5] {
                if step <= tolerance * 2.0 {
                    continue;
                }
                for sign in [-1.0, 1.0] {
                    let probe = p + direction * (sign * step);
                    if locate(probe, &a.triangles, origin, tolerance, work)? == Location::Inside
                        && locate(probe, &b.triangles, origin, tolerance, work)? == Location::Inside
                    {
                        return Ok(result(
                            ClashClassification::Penetration,
                            0.0,
                            nearest.value,
                            vec![probe + origin],
                            "a local probe is certified inside both closed solids",
                        ));
                    }
                }
            }
        }
    }
    for &(ta, tb, _) in &contact_frames {
        let na = normal(ta);
        let nb = normal(tb);
        for axis in [na, nb, na + nb, na - nb] {
            if support_separates(&a.triangles, &b.triangles, origin, axis, tolerance, work)? {
                return Ok(result(
                    ClashClassification::Touching,
                    0.0,
                    nearest.value,
                    vec![nearest.a + origin, nearest.b + origin],
                    "boundary features meet within tolerance and a support plane excludes interior overlap beyond tolerance",
                ));
            }
        }
        for (ap, aq) in edges(ta) {
            for (bp, bq) in edges(tb) {
                if support_separates(
                    &a.triangles,
                    &b.triangles,
                    origin,
                    (aq - ap).cross(bq - bp),
                    tolerance,
                    work,
                )? {
                    return Ok(result(
                        ClashClassification::Touching,
                        0.0,
                        nearest.value,
                        vec![nearest.a + origin, nearest.b + origin],
                        "edge support plane and triangle-feature distance certify contact within tolerance",
                    ));
                }
            }
        }
    }
    Ok(unverified(
        "surface contact has no certified common interior point or separating support plane; ambiguous nonconvex contact",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn budget() -> WorkBudget {
        WorkBudget {
            triangle_tests: 0,
            limit: 20_000_000,
        }
    }
    // Fixture winding/triangulation is explicit and independent of Mesh::cuboid.
    fn cuboid(min: Vec3, max: Vec3) -> Vec<Triangle> {
        let v = [
            Vec3::new(min.x, min.y, min.z),
            Vec3::new(max.x, min.y, min.z),
            Vec3::new(max.x, max.y, min.z),
            Vec3::new(min.x, max.y, min.z),
            Vec3::new(min.x, min.y, max.z),
            Vec3::new(max.x, min.y, max.z),
            Vec3::new(max.x, max.y, max.z),
            Vec3::new(min.x, max.y, max.z),
        ];
        [
            [0, 2, 1],
            [0, 3, 2],
            [4, 5, 6],
            [4, 6, 7],
            [0, 1, 5],
            [0, 5, 4],
            [1, 2, 6],
            [1, 6, 5],
            [2, 3, 7],
            [2, 7, 6],
            [3, 0, 4],
            [3, 4, 7],
        ]
        .iter()
        .enumerate()
        .map(|(i, f)| Triangle::new(i as u32, v[f[0]], v[f[1]], v[f[2]]))
        .collect()
    }
    fn prepared(triangles: Vec<Triangle>) -> PreparedObject {
        let bounds = triangles.iter().map(|t| t.bounds()).reduce(Aabb::union);
        let interior_witness = find_interior_witness(&triangles, 1e-8, &mut budget()).unwrap();
        assert!(interior_witness.is_some());
        let index =
            CpuAabbIndex::build(&triangles.iter().map(|t| t.bounds()).collect::<Vec<_>>()).unwrap();
        PreparedObject {
            object_id: 0,
            triangles,
            bounds,
            geometry_fingerprint: String::new(),
            issues: vec![],
            verified: true,
            interior_witness,
            triangle_index: Some(index),
        }
    }
    fn solve(a: &PreparedObject, b: &PreparedObject) -> PairGeometryResult {
        analyze_pair(a, b, 1e-8, &mut budget()).unwrap()
    }
    fn i_profile() -> Vec<Triangle> {
        let polygon = [
            (-0.1, -0.15),
            (0.1, -0.15),
            (0.1, -0.13),
            (0.006, -0.13),
            (0.006, 0.13),
            (0.1, 0.13),
            (0.1, 0.15),
            (-0.1, 0.15),
            (-0.1, 0.13),
            (-0.006, 0.13),
            (-0.006, -0.13),
            (-0.1, -0.13),
        ];
        // Ten cap triangles tiled from the bottom flange, web and top flange;
        // no fan across the concave side voids.
        let caps = [
            [0, 1, 2],
            [0, 2, 3],
            [0, 3, 10],
            [0, 10, 11],
            [3, 4, 9],
            [3, 9, 10],
            [6, 7, 8],
            [6, 8, 9],
            [6, 9, 4],
            [6, 4, 5],
        ];
        let point = |i: usize, z: f64| Vec3::new(polygon[i].0, polygon[i].1, z);
        let mut out = Vec::new();
        for f in caps {
            out.push(Triangle::new(
                out.len() as u32,
                point(f[2], 0.),
                point(f[1], 0.),
                point(f[0], 0.),
            ));
            out.push(Triangle::new(
                out.len() as u32,
                point(f[0], 1.),
                point(f[1], 1.),
                point(f[2], 1.),
            ));
        }
        for i in 0..12 {
            let j = (i + 1) % 12;
            out.push(Triangle::new(
                out.len() as u32,
                point(i, 0.),
                point(j, 0.),
                point(j, 1.),
            ));
            out.push(Triangle::new(
                out.len() as u32,
                point(i, 0.),
                point(j, 1.),
                point(i, 1.),
            ));
        }
        out
    }
    #[test]
    fn concave_i_profile_void_containment_and_web_crossing() {
        let triangles = i_profile();
        assert!(
            audit_self_intersections(&triangles, 1e-8, &mut budget())
                .unwrap()
                .is_none()
        );
        let profile = prepared(triangles);
        let in_void = prepared(cuboid(
            Vec3::new(0.03, -0.01, 0.4),
            Vec3::new(0.05, 0.01, 0.6),
        ));
        assert_eq!(
            bounds_distance(profile.bounds.unwrap(), in_void.bounds.unwrap()),
            0.0
        );
        let separated = solve(&profile, &in_void);
        assert_eq!(separated.classification, ClashClassification::Separated);
        assert!((separated.separation_m.unwrap() - 0.024).abs() < 1e-10);
        let inside_web = prepared(cuboid(
            Vec3::new(-0.002, -0.002, 0.2),
            Vec3::new(0.002, 0.002, 0.3),
        ));
        let contained = solve(&profile, &inside_web);
        assert_eq!(contained.classification, ClashClassification::Penetration);
        assert!((contained.boundary_distance_m.unwrap() - 0.004).abs() < 1e-10);
        let crossing = prepared(cuboid(
            Vec3::new(-0.03, -0.003, 0.4),
            Vec3::new(0.03, 0.003, 0.6),
        ));
        assert_eq!(
            solve(&profile, &crossing).classification,
            ClashClassification::Penetration
        );
    }
    #[test]
    fn nested_and_coincident_boxes_are_volume_overlap() {
        let outer = prepared(cuboid(Vec3::new(-2., -2., -2.), Vec3::new(2., 2., 2.)));
        let inner = prepared(cuboid(Vec3::new(-1., -1., -1.), Vec3::new(1., 1., 1.)));
        let nested = solve(&outer, &inner);
        assert_eq!(nested.classification, ClashClassification::Penetration);
        assert_eq!(nested.separation_m, Some(0.0));
        assert!((nested.boundary_distance_m.unwrap() - 1.0).abs() < 1e-10);
        assert_eq!(
            solve(&inner, &inner).classification,
            ClashClassification::Penetration
        );
    }
    #[test]
    fn viewer_cuboid_triangulation_partial_overlap_touch_and_gap() {
        let mesh = viewer_core::Mesh::cuboid(Vec3::new(1., 1., 1.));
        let a = prepared(mesh.triangles().to_vec());
        for (offset, expected, gap) in [
            (0.8, ClashClassification::Penetration, 0.0),
            (1.0, ClashClassification::Touching, 0.0),
            (1.03, ClashClassification::Separated, 0.03),
        ] {
            let triangles = mesh
                .triangles()
                .iter()
                .map(|t| Triangle {
                    triangle_id: t.triangle_id,
                    vertices: t.vertices.map(|p| p + Vec3::new(offset, 0., 0.)),
                })
                .collect();
            let b = prepared(triangles);
            let r = solve(&a, &b);
            assert_eq!(
                r.classification, expected,
                "offset={offset}, reasons={:?}",
                r.reasons
            );
            assert!((r.separation_m.unwrap() - gap).abs() < 1e-10);
            assert_eq!(solve(&b, &a).classification, expected);
        }
    }
    #[test]
    fn box_faces_edges_and_vertices_touch_without_overlap() {
        let a = prepared(cuboid(Vec3::ZERO, Vec3::new(1., 1., 1.)));
        for shift in [
            Vec3::new(1., 0., 0.),
            Vec3::new(1., 1., 0.),
            Vec3::new(1., 1., 1.),
        ] {
            let b = prepared(cuboid(shift, shift + Vec3::new(1., 1., 1.)));
            assert_eq!(solve(&a, &b).classification, ClashClassification::Touching);
        }
    }
    #[test]
    fn gap_is_euclidean_and_not_largest_axis_or_aabb_overlap() {
        let a = prepared(cuboid(Vec3::ZERO, Vec3::new(1., 1., 1.)));
        let b = prepared(cuboid(
            Vec3::new(1.018, 1.024, 0.),
            Vec3::new(2.018, 2.024, 1.),
        ));
        let result = solve(&a, &b);
        assert_eq!(result.classification, ClashClassification::Separated);
        assert!((result.separation_m.unwrap() - 0.03).abs() < 1e-12);
    }
    #[test]
    fn crossed_rods_with_all_vertices_outside_still_penetrate() {
        let a = prepared(cuboid(Vec3::new(-3., -0.1, -0.1), Vec3::new(3., 0.1, 0.1)));
        let b = prepared(cuboid(Vec3::new(-0.1, -3., -0.1), Vec3::new(0.1, 3., 0.1)));
        for t in &a.triangles {
            for p in t.vertices {
                assert_ne!(
                    locate(p, &b.triangles, Vec3::ZERO, 1e-8, &mut budget()).unwrap(),
                    Location::Inside
                );
            }
        }
        assert_eq!(
            solve(&a, &b).classification,
            ClashClassification::Penetration
        );
    }
    #[test]
    fn rotated_parallel_rods_have_overlapping_aabbs_but_positive_distance() {
        let rotate = |p: Vec3| Vec3::new((p.x - p.y) / 2f64.sqrt(), (p.x + p.y) / 2f64.sqrt(), p.z);
        let transform = |mut ts: Vec<Triangle>, offset: Vec3| {
            for t in &mut ts {
                t.vertices = t.vertices.map(|p| rotate(p) + offset);
            }
            ts
        };
        let base = cuboid(Vec3::new(-2., -0.05, -0.05), Vec3::new(2., 0.05, 0.05));
        let a = prepared(transform(base.clone(), Vec3::ZERO));
        let b = prepared(transform(base, rotate(Vec3::new(0., 0.2, 0.))));
        assert_eq!(bounds_distance(a.bounds.unwrap(), b.bounds.unwrap()), 0.0);
        let r = solve(&a, &b);
        assert_eq!(r.classification, ClashClassification::Separated);
        assert!((r.separation_m.unwrap() - 0.1).abs() < 1e-10);
    }
    #[test]
    fn coplanar_triangle_features_and_shared_vertex_crossing_are_checked() {
        let a = [Vec3::ZERO, Vec3::new(2., 0., 0.), Vec3::new(0., 2., 0.)];
        let b = [
            Vec3::new(0.5, 0.5, 0.),
            Vec3::new(2.5, 0.5, 0.),
            Vec3::new(0.5, 2.5, 0.),
        ];
        assert_eq!(triangle_distance(a, b, 1e-14, 1e-8, &mut vec![]).value, 0.0);
        let first = Triangle::new(0, a[0], a[1], a[2]);
        let crossing = Triangle::new(1, a[0], Vec3::new(1., 1., -1.), Vec3::new(1., 1., 1.));
        assert!(
            audit_self_intersections(&[first, crossing], 1e-8, &mut budget())
                .unwrap()
                .is_some()
        );
        assert!(
            audit_self_intersections(
                &cuboid(Vec3::ZERO, Vec3::new(1., 1., 1.)),
                1e-8,
                &mut budget()
            )
            .unwrap()
            .is_none()
        );
    }
    #[test]
    fn unverified_has_no_invented_distance_and_budget_is_charged_first() {
        let mut a = prepared(cuboid(Vec3::ZERO, Vec3::new(1., 1., 1.)));
        let b = a.clone();
        a.verified = false;
        let r = solve(&a, &b);
        assert_eq!(r.classification, ClashClassification::Unverified);
        assert_eq!(r.separation_m, None);
        a.verified = true;
        let mut work = WorkBudget {
            triangle_tests: 0,
            limit: 0,
        };
        assert!(analyze_pair(&a, &b, 1e-8, &mut work).is_err());
        assert_eq!(work.triangle_tests, 0);
    }
    #[test]
    fn distant_world_origin_preserves_the_analytic_gap() {
        let base = Vec3::new(900_000., -800_000., 700_000.);
        let a = prepared(cuboid(base, base + Vec3::new(1., 1., 1.)));
        let b = prepared(cuboid(
            base + Vec3::new(1.03, 0., 0.),
            base + Vec3::new(2.03, 1., 1.),
        ));
        assert!((solve(&a, &b).separation_m.unwrap() - 0.03).abs() < 1e-9);
    }
}
