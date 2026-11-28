use viewer_core::{Aabb, Vec3};

use crate::model::{ClashError, ClashResult};

const LEAF_SIZE: usize = 8;

#[derive(Clone, Debug)]
pub(crate) struct CpuAabbIndex {
    entries: Vec<IndexEntry>,
    nodes: Vec<Node>,
}

#[derive(Clone, Copy, Debug)]
struct IndexEntry {
    bounds: Aabb,
    original_index: usize,
}

#[derive(Clone, Copy, Debug)]
struct Node {
    bounds: Aabb,
    kind: NodeKind,
}

#[derive(Clone, Copy, Debug)]
enum NodeKind {
    Leaf { start: usize, end: usize },
    Branch { left: usize, right: usize },
}

impl CpuAabbIndex {
    pub(crate) fn build(bounds: &[Aabb]) -> ClashResult<Self> {
        let mut entries = Vec::new();
        for (original_index, &item_bounds) in bounds.iter().enumerate() {
            if !valid_bounds(item_bounds) {
                return Err(ClashError::InvalidInput {
                    path: format!("bounds[{original_index}]"),
                    message: "AABB coordinates must be finite and minimum must not exceed maximum"
                        .into(),
                });
            }
            entries.push(IndexEntry {
                bounds: item_bounds,
                original_index,
            });
        }

        let mut nodes = Vec::new();
        if !entries.is_empty() {
            let end = entries.len();
            build_subtree(&mut entries, &mut nodes, 0, end);
        }
        Ok(Self { entries, nodes })
    }

    /// Returns original input indices in ascending order. Invalid query bounds
    /// have no finite intersection and therefore return an empty result.
    pub(crate) fn query(&self, bounds: Aabb, visits: &mut usize) -> Vec<usize> {
        self.query_inner(bounds, visits, false).unwrap_or_default()
    }

    pub(crate) fn candidate_pairs(
        &self,
        bounds: &[Aabb],
        padding_m: f64,
        max_pairs: usize,
        visits: &mut usize,
    ) -> ClashResult<Vec<(usize, usize)>> {
        if !padding_m.is_finite() || padding_m < 0.0 {
            return Err(ClashError::InvalidInput {
                path: "padding_m".into(),
                message: "padding must be finite and non-negative".into(),
            });
        }
        if bounds.len() != self.entries.len() {
            return Err(ClashError::InvalidInput {
                path: "bounds".into(),
                message: "candidate bounds must match the indexed bounds".into(),
            });
        }

        for (index, &candidate_bounds) in bounds.iter().enumerate() {
            if !valid_bounds(candidate_bounds) {
                return Err(ClashError::InvalidInput {
                    path: format!("bounds[{index}]"),
                    message: "AABB coordinates must be finite and minimum must not exceed maximum"
                        .into(),
                });
            }
        }
        for entry in &self.entries {
            let original_index = entry.original_index;
            let candidate_bounds = bounds[original_index];
            if !same_bounds(candidate_bounds, entry.bounds) {
                return Err(ClashError::InvalidInput {
                    path: format!("bounds[{original_index}]"),
                    message: "candidate bounds differ from the bounds used to build the index"
                        .into(),
                });
            }
        }

        let mut pairs = Vec::new();
        for (i, &item_bounds) in bounds.iter().enumerate() {
            let query_bounds = expand_bounds(item_bounds, padding_m);
            let hits = self.query_inner(query_bounds, visits, true)?;
            for j in hits {
                if j <= i {
                    continue;
                }
                if pairs.len() >= max_pairs {
                    return Err(ClashError::ResourceLimit {
                        message: format!("AABB candidate pair limit ({max_pairs}) exceeded"),
                    });
                }
                pairs.push((i, j));
            }
        }

        pairs.sort_unstable();
        pairs.dedup();
        Ok(pairs)
    }

    fn query_inner(
        &self,
        bounds: Aabb,
        visits: &mut usize,
        fail_on_visit_overflow: bool,
    ) -> ClashResult<Vec<usize>> {
        let mut matches = Vec::new();
        if self.nodes.is_empty() || !valid_bounds(bounds) {
            return Ok(matches);
        }

        let mut stack = Vec::new();
        stack.push(0usize);
        while let Some(node_index) = stack.pop() {
            match visits.checked_add(1) {
                Some(next) => *visits = next,
                None if fail_on_visit_overflow => {
                    return Err(ClashError::ResourceLimit {
                        message: "AABB broad-phase node visit counter overflowed".into(),
                    });
                }
                None => *visits = usize::MAX,
            }
            let node = self.nodes[node_index];
            if !intersects_inclusive(node.bounds, bounds) {
                continue;
            }

            match node.kind {
                NodeKind::Leaf { start, end } => {
                    for entry in &self.entries[start..end] {
                        if intersects_inclusive(entry.bounds, bounds) {
                            matches.push(entry.original_index);
                        }
                    }
                }
                NodeKind::Branch { left, right } => {
                    stack.push(right);
                    stack.push(left);
                }
            }
        }

        matches.sort_unstable();
        Ok(matches)
    }
}

pub(crate) fn bounds_distance(a: Aabb, b: Aabb) -> f64 {
    let gap_x = interval_gap(a.min.x, a.max.x, b.min.x, b.max.x);
    let gap_y = interval_gap(a.min.y, a.max.y, b.min.y, b.max.y);
    let gap_z = interval_gap(a.min.z, a.max.z, b.min.z, b.max.z);
    gap_x.hypot(gap_y).hypot(gap_z)
}

pub(crate) fn expand_bounds(bounds: Aabb, padding_m: f64) -> Aabb {
    Aabb {
        min: Vec3::new(
            saturating_sub(bounds.min.x, padding_m),
            saturating_sub(bounds.min.y, padding_m),
            saturating_sub(bounds.min.z, padding_m),
        ),
        max: Vec3::new(
            saturating_add(bounds.max.x, padding_m),
            saturating_add(bounds.max.y, padding_m),
            saturating_add(bounds.max.z, padding_m),
        ),
    }
}

fn build_subtree(
    entries: &mut [IndexEntry],
    nodes: &mut Vec<Node>,
    start: usize,
    end: usize,
) -> usize {
    let mut bounds = entries[start].bounds;
    for entry in &entries[start + 1..end] {
        bounds = bounds.union(entry.bounds);
    }

    let node_index = nodes.len();
    nodes.push(Node {
        bounds,
        kind: NodeKind::Leaf { start, end },
    });
    if end - start <= LEAF_SIZE {
        return node_index;
    }

    let axis = largest_centroid_span(entries, start, end);
    entries[start..end].sort_unstable_by(|left, right| {
        centroid(left.bounds, axis)
            .total_cmp(&centroid(right.bounds, axis))
            .then_with(|| left.original_index.cmp(&right.original_index))
    });
    let middle = start + (end - start) / 2;
    let left = build_subtree(entries, nodes, start, middle);
    let right = build_subtree(entries, nodes, middle, end);
    nodes[node_index].kind = NodeKind::Branch { left, right };
    node_index
}

fn largest_centroid_span(entries: &[IndexEntry], start: usize, end: usize) -> usize {
    let mut minimum = [f64::INFINITY; 3];
    let mut maximum = [f64::NEG_INFINITY; 3];
    for entry in &entries[start..end] {
        let center = centroid_components(entry.bounds);
        for axis in 0..3 {
            minimum[axis] = minimum[axis].min(center[axis]);
            maximum[axis] = maximum[axis].max(center[axis]);
        }
    }
    let spans = [
        maximum[0] - minimum[0],
        maximum[1] - minimum[1],
        maximum[2] - minimum[2],
    ];
    let mut axis = 0;
    for candidate in 1..3 {
        if spans[candidate].total_cmp(&spans[axis]).is_gt() {
            axis = candidate;
        }
    }
    axis
}

fn centroid(bounds: Aabb, axis: usize) -> f64 {
    centroid_components(bounds)[axis]
}

fn centroid_components(bounds: Aabb) -> [f64; 3] {
    [
        bounds.min.x * 0.5 + bounds.max.x * 0.5,
        bounds.min.y * 0.5 + bounds.max.y * 0.5,
        bounds.min.z * 0.5 + bounds.max.z * 0.5,
    ]
}

fn valid_bounds(bounds: Aabb) -> bool {
    bounds.min.x.is_finite()
        && bounds.min.y.is_finite()
        && bounds.min.z.is_finite()
        && bounds.max.x.is_finite()
        && bounds.max.y.is_finite()
        && bounds.max.z.is_finite()
        && bounds.min.x <= bounds.max.x
        && bounds.min.y <= bounds.max.y
        && bounds.min.z <= bounds.max.z
}

fn same_bounds(a: Aabb, b: Aabb) -> bool {
    a.min.x == b.min.x
        && a.min.y == b.min.y
        && a.min.z == b.min.z
        && a.max.x == b.max.x
        && a.max.y == b.max.y
        && a.max.z == b.max.z
}

fn intersects_inclusive(a: Aabb, b: Aabb) -> bool {
    a.min.x <= b.max.x
        && a.max.x >= b.min.x
        && a.min.y <= b.max.y
        && a.max.y >= b.min.y
        && a.min.z <= b.max.z
        && a.max.z >= b.min.z
}

fn interval_gap(a_min: f64, a_max: f64, b_min: f64, b_max: f64) -> f64 {
    if a_max < b_min {
        b_min - a_max
    } else if b_max < a_min {
        a_min - b_max
    } else {
        0.0
    }
}

fn saturating_sub(value: f64, amount: f64) -> f64 {
    let expanded = value - amount;
    if expanded.is_finite() {
        expanded
    } else {
        -f64::MAX
    }
}

fn saturating_add(value: f64, amount: f64) -> f64 {
    let expanded = value + amount;
    if expanded.is_finite() {
        expanded
    } else {
        f64::MAX
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bounds(min: [f64; 3], max: [f64; 3]) -> Aabb {
        Aabb {
            min: Vec3::new(min[0], min[1], min[2]),
            max: Vec3::new(max[0], max[1], max[2]),
        }
    }

    fn shuffled_bounds() -> Vec<Aabb> {
        let spatial_order = [8, 0, 16, 4, 12, 2, 14, 6, 10, 1, 15, 3, 13, 5, 11, 7, 9];
        let mut indexed = vec![bounds([50.0, 50.0, 50.0], [51.0, 51.0, 51.0]); 17];
        for (rank, &original_index) in spatial_order.iter().enumerate() {
            let y = rank as f64 * 4.0;
            indexed[original_index] = bounds([0.0, y, 0.0], [1.0, y + 1.0, 1.0]);
        }
        indexed[0] = bounds([0.0, 0.0, 0.0], [1.0, 1.0, 1.0]);
        indexed[10] = bounds([0.5, 0.5, 0.5], [1.5, 1.5, 1.5]);
        indexed[3] = bounds([20.0, 30.0, 0.0], [21.0, 31.0, 1.0]);
        indexed[14] = bounds([20.5, 30.5, 0.5], [21.5, 31.5, 1.5]);
        indexed
    }

    fn brute_force_pairs(bounds: &[Aabb], padding_m: f64) -> Vec<(usize, usize)> {
        let interval_overlaps = |a_min: f64, a_max: f64, b_min: f64, b_max: f64| {
            a_min - padding_m <= b_max && a_max + padding_m >= b_min
        };
        let mut pairs = Vec::new();
        for i in 0..bounds.len() {
            for j in i + 1..bounds.len() {
                let a = bounds[i];
                let b = bounds[j];
                if interval_overlaps(a.min.x, a.max.x, b.min.x, b.max.x)
                    && interval_overlaps(a.min.y, a.max.y, b.min.y, b.max.y)
                    && interval_overlaps(a.min.z, a.max.z, b.min.z, b.max.z)
                {
                    pairs.push((i, j));
                }
            }
        }
        pairs
    }

    #[test]
    fn query_is_inclusive_deterministic_and_accepts_zero_extents() {
        let indexed = [
            bounds([0.0, 0.0, 0.0], [1.0, 1.0, 1.0]),
            bounds([1.0, 0.25, 0.25], [1.0, 0.75, 0.75]),
            bounds([1.01, 0.0, 0.0], [2.0, 1.0, 1.0]),
        ];
        let index = CpuAabbIndex::build(&indexed).unwrap();
        let query = bounds([1.0, 0.5, 0.5], [1.0, 0.5, 0.5]);
        let mut visits = 0;

        assert_eq!(index.query(query, &mut visits), vec![0, 1]);
        assert_eq!(index.query(query, &mut visits), vec![0, 1]);
        assert!(visits > 0);

        let mut saturated_visits = usize::MAX;
        assert_eq!(index.query(query, &mut saturated_visits), vec![0, 1]);
        assert_eq!(saturated_visits, usize::MAX);
    }

    #[test]
    fn candidate_pairs_are_sorted_unique_and_include_padding_boundaries() {
        let indexed = [
            bounds([0.0, 0.0, 0.0], [1.0, 1.0, 1.0]),
            bounds([1.0, 0.0, 0.0], [2.0, 1.0, 1.0]),
            bounds([2.25, 0.0, 0.0], [3.25, 1.0, 1.0]),
            bounds([10.0, 0.0, 0.0], [10.0, 0.0, 0.0]),
        ];
        let index = CpuAabbIndex::build(&indexed).unwrap();
        let mut visits = 0;

        assert_eq!(
            index
                .candidate_pairs(&indexed, 0.25, 8, &mut visits)
                .unwrap(),
            vec![(0, 1), (1, 2)]
        );
    }

    #[test]
    fn candidate_pairs_match_brute_force_for_shuffled_spatial_order_and_reject_mutation() {
        let indexed = shuffled_bounds();
        let expected = brute_force_pairs(&indexed, 0.0);
        assert_eq!(expected, vec![(0, 8), (0, 10), (3, 14), (8, 10)]);

        let index = CpuAabbIndex::build(&indexed).unwrap();
        let mut visits = 0;
        assert_eq!(
            index
                .candidate_pairs(&indexed, 0.0, 128, &mut visits)
                .unwrap(),
            expected
        );

        let mut changed = indexed.clone();
        changed[7].min.x = 0.25;
        match index.candidate_pairs(&changed, 0.0, 128, &mut visits) {
            Err(ClashError::InvalidInput { path, .. }) => assert_eq!(path, "bounds[7]"),
            other => panic!("expected an original-index bounds mismatch error, got {other:?}"),
        }
    }

    #[test]
    fn query_returns_original_indices_after_spatial_sort() {
        let indexed = shuffled_bounds();
        let index = CpuAabbIndex::build(&indexed).unwrap();
        let mut visits = 0;

        assert_eq!(index.query(indexed[10], &mut visits), vec![0, 8, 10]);
    }

    #[test]
    fn sparse_ten_thousand_boxes_with_coincident_x_axis_avoid_pairwise_visits() {
        let indexed: Vec<_> = (0..10_000)
            .map(|i| {
                let y = (i as f64) * 2.0;
                bounds([0.0, y, 0.0], [1.0, y + 1.0, 1.0])
            })
            .collect();
        let index = CpuAabbIndex::build(&indexed).unwrap();
        let mut visits = 0;

        assert!(
            index
                .candidate_pairs(&indexed, 0.0, indexed.len(), &mut visits)
                .unwrap()
                .is_empty()
        );
        assert!(visits < indexed.len() * indexed.len() / 100);
    }

    #[test]
    fn candidate_pair_limit_is_checked_before_an_extra_pair_is_pushed() {
        let indexed = [
            bounds([0.0, 0.0, 0.0], [1.0, 1.0, 1.0]),
            bounds([0.5, 0.5, 0.5], [2.0, 2.0, 2.0]),
        ];
        let index = CpuAabbIndex::build(&indexed).unwrap();
        let mut visits = 0;

        assert!(matches!(
            index.candidate_pairs(&indexed, 0.0, 0, &mut visits),
            Err(ClashError::ResourceLimit { .. })
        ));
    }

    #[test]
    fn candidate_pair_visit_counter_overflow_is_a_typed_limit() {
        let indexed = [
            bounds([0.0, 0.0, 0.0], [1.0, 1.0, 1.0]),
            bounds([0.5, 0.5, 0.5], [2.0, 2.0, 2.0]),
        ];
        let index = CpuAabbIndex::build(&indexed).unwrap();
        let mut visits = usize::MAX;

        assert!(matches!(
            index.candidate_pairs(&indexed, 0.0, 1, &mut visits),
            Err(ClashError::ResourceLimit { .. })
        ));
        assert_eq!(visits, usize::MAX);
    }

    #[test]
    fn build_rejects_non_finite_or_reversed_bounds_but_keeps_zero_extents() {
        let valid_point = [bounds([1.0, 2.0, 3.0], [1.0, 2.0, 3.0])];
        assert!(CpuAabbIndex::build(&valid_point).is_ok());

        let reversed = [bounds([1.0, 0.0, 0.0], [0.0, 1.0, 1.0])];
        assert!(matches!(
            CpuAabbIndex::build(&reversed),
            Err(ClashError::InvalidInput { .. })
        ));
        let non_finite = [bounds([f64::NAN, 0.0, 0.0], [1.0, 1.0, 1.0])];
        assert!(matches!(
            CpuAabbIndex::build(&non_finite),
            Err(ClashError::InvalidInput { .. })
        ));
    }

    #[test]
    fn padding_must_be_finite_and_non_negative() {
        let indexed = [bounds([0.0, 0.0, 0.0], [1.0, 1.0, 1.0])];
        let index = CpuAabbIndex::build(&indexed).unwrap();
        let mut visits = 0;

        assert!(matches!(
            index.candidate_pairs(&indexed, -1.0, 1, &mut visits),
            Err(ClashError::InvalidInput { .. })
        ));
        assert!(matches!(
            index.candidate_pairs(&indexed, f64::INFINITY, 1, &mut visits),
            Err(ClashError::InvalidInput { .. })
        ));
    }

    #[test]
    fn aabb_distance_is_the_euclidean_lower_bound() {
        let a = bounds([0.0, 0.0, 0.0], [1.0, 1.0, 1.0]);
        let b = bounds([4.0, 5.0, 13.0], [5.0, 6.0, 14.0]);
        assert_eq!(bounds_distance(a, b), 13.0);
        assert_eq!(
            bounds_distance(a, bounds([1.0, 0.0, 0.0], [2.0, 1.0, 1.0])),
            0.0
        );
    }

    #[test]
    fn expanded_bounds_saturate_at_finite_coordinate_limits() {
        let original = bounds(
            [f64::MIN, f64::MIN, f64::MIN],
            [f64::MAX, f64::MAX, f64::MAX],
        );
        let expanded = expand_bounds(original, f64::MAX);
        assert!(valid_bounds(expanded));
        assert_eq!(expanded.min.x, f64::MIN);
        assert_eq!(expanded.max.x, f64::MAX);
    }
}
