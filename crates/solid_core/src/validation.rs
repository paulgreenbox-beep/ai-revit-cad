use crate::error::{SolidError, SolidResult};
use crate::recipe::{PlanarProfile, SolidRecipe};

/// Minimum accepted positive length in metres, matching the planned kernel precision.
pub const MIN_LENGTH_M: f64 = 1.0e-7;
/// Tolerance used for planar orientation, contact, and basis checks.
pub const GEOMETRY_TOLERANCE_M: f64 = 1.0e-10;
pub const MAX_RECIPE_NODES: usize = 128;
pub const MAX_RECIPE_DEPTH: usize = 32;
pub const MAX_PROFILE_VERTICES: usize = 4096;
pub const MAX_PROFILE_HOLES: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PointLocation {
    Outside,
    Inside,
    Boundary,
}

/// Validate a recipe using an iterative, bounded walk. This function performs no kernel work.
pub fn validate_recipe(recipe: &SolidRecipe) -> SolidResult<()> {
    let mut pending = vec![(recipe, 1usize)];
    let mut node_count = 0usize;
    let mut vertex_count = 0usize;
    let mut hole_count = 0usize;

    while let Some((node, depth)) = pending.pop() {
        if depth > MAX_RECIPE_DEPTH {
            return Err(complexity("recipe_depth", MAX_RECIPE_DEPTH));
        }
        node_count = node_count
            .checked_add(1)
            .ok_or_else(|| complexity("recipe_nodes", MAX_RECIPE_NODES))?;
        if node_count > MAX_RECIPE_NODES {
            return Err(complexity("recipe_nodes", MAX_RECIPE_NODES));
        }

        match node {
            SolidRecipe::Box { origin_m, size_m } => validate_box(origin_m, size_m)?,
            SolidRecipe::Sphere { center_m, radius_m } => validate_sphere(center_m, *radius_m)?,
            SolidRecipe::Cylinder {
                base_m,
                axis,
                radius_m,
                height_m,
            } => validate_cylinder(base_m, axis, *radius_m, *height_m)?,
            SolidRecipe::Extrusion {
                profile,
                direction_m,
            } => {
                account_profile_complexity(profile, &mut vertex_count, &mut hole_count)?;
                validate_extrusion(profile, direction_m)?;
            }
            SolidRecipe::Difference { base, tool } => {
                pending.push((tool.as_ref(), depth + 1));
                pending.push((base.as_ref(), depth + 1));
            }
        }
    }
    Ok(())
}

fn complexity(kind: &str, limit: usize) -> SolidError {
    SolidError::ComplexityLimit {
        kind: kind.to_owned(),
        limit,
    }
}

fn invalid(field: &str, reason: &str) -> SolidError {
    SolidError::InvalidInput {
        field: field.to_owned(),
        reason: reason.to_owned(),
    }
}

fn validate_box(origin: &[f64; 3], size: &[f64; 3]) -> SolidResult<()> {
    finite3(origin, "origin_m")?;
    finite3(size, "size_m")?;
    for index in 0..3 {
        if size[index] <= MIN_LENGTH_M {
            return Err(invalid(
                "size_m",
                "each box dimension must be greater than 1e-7 m",
            ));
        }
        let maximum = origin[index] + size[index];
        if !maximum.is_finite() || maximum <= origin[index] {
            return Err(invalid(
                "origin_m/size_m",
                "box maximum corner must be finite and distinct from its origin",
            ));
        }
    }
    Ok(())
}

fn validate_sphere(center: &[f64; 3], radius: f64) -> SolidResult<()> {
    finite3(center, "center_m")?;
    positive_length(radius, "radius_m")?;
    for coordinate in center {
        validate_symmetric_world_extent(
            *coordinate,
            radius,
            "center_m/radius_m",
            "sphere bounds must remain finite and distinct from the center",
        )?;
    }
    Ok(())
}

fn validate_cylinder(
    base: &[f64; 3],
    axis: &[f64; 3],
    radius: f64,
    height: f64,
) -> SolidResult<()> {
    finite3(base, "base_m")?;
    finite3(axis, "axis")?;
    positive_length(radius, "radius_m")?;
    positive_length(height, "height_m")?;

    let axis_length = norm3(axis);
    if !axis_length.is_finite() || (axis_length - 1.0).abs() > GEOMETRY_TOLERANCE_M {
        return Err(invalid(
            "axis",
            "cylinder axis must be a unit vector within 1e-10",
        ));
    }

    let unit_axis = [
        axis[0] / axis_length,
        axis[1] / axis_length,
        axis[2] / axis_length,
    ];
    let mut height_vector = [0.0; 3];
    for index in 0..3 {
        height_vector[index] = unit_axis[index] * height;
        if !height_vector[index].is_finite() {
            return Err(invalid(
                "base_m/height_m/axis",
                "cylinder height displacement must remain finite",
            ));
        }
    }
    let top = translated_world_point(
        base,
        &height_vector,
        "base_m/height_m/axis",
        "cylinder end center must remain finite and representably distinct from its base",
    )?;

    for index in 0..3 {
        let radial = axis[(index + 1) % 3].hypot(axis[(index + 2) % 3]) / axis_length * radius;
        for center in [base[index], top[index]] {
            validate_symmetric_world_extent(
                center,
                radial,
                "base_m/radius_m/height_m/axis",
                "cylinder radial bounds must remain finite and representable",
            )?;
        }
    }
    Ok(())
}

fn validate_symmetric_world_extent(
    center: f64,
    half_extent: f64,
    field: &str,
    reason: &str,
) -> SolidResult<()> {
    let minimum = center - half_extent;
    let maximum = center + half_extent;
    if !minimum.is_finite() || !maximum.is_finite() {
        return Err(invalid(field, reason));
    }
    if half_extent > 0.0 && !(minimum < center && maximum > center) {
        return Err(invalid(field, reason));
    }
    Ok(())
}

fn ensure_world_edge(
    start: &[f64; 3],
    end: &[f64; 3],
    field: &str,
    reason: &str,
) -> SolidResult<()> {
    let difference = [end[0] - start[0], end[1] - start[1], end[2] - start[2]];
    let length = norm3(&difference);
    if difference.iter().any(|value| !value.is_finite())
        || !length.is_finite()
        || length <= MIN_LENGTH_M
    {
        return Err(invalid(field, reason));
    }
    Ok(())
}

fn translated_world_point(
    point: &[f64; 3],
    displacement: &[f64; 3],
    field: &str,
    reason: &str,
) -> SolidResult<[f64; 3]> {
    let mut translated = [0.0; 3];
    for index in 0..3 {
        translated[index] = point[index] + displacement[index];
        if !translated[index].is_finite()
            || (displacement[index] != 0.0 && translated[index] == point[index])
        {
            return Err(invalid(field, reason));
        }
    }
    ensure_world_edge(point, &translated, field, reason)?;
    Ok(translated)
}

fn positive_length(value: f64, field: &str) -> SolidResult<()> {
    if !value.is_finite() || value <= MIN_LENGTH_M {
        return Err(invalid(
            field,
            "length must be finite and greater than 1e-7 m",
        ));
    }
    Ok(())
}

fn finite3(values: &[f64; 3], field: &str) -> SolidResult<()> {
    if values.iter().any(|value| !value.is_finite()) {
        return Err(invalid(field, "all coordinates must be finite"));
    }
    Ok(())
}

fn norm3(vector: &[f64; 3]) -> f64 {
    vector[0].hypot(vector[1]).hypot(vector[2])
}

fn dot3(a: &[f64; 3], b: &[f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross3(a: &[f64; 3], b: &[f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn validate_extrusion(profile: &PlanarProfile, direction: &[f64; 3]) -> SolidResult<()> {
    validate_profile(profile)?;
    finite3(direction, "direction_m")?;

    let normal = cross3(&profile.x_axis, &profile.y_axis);
    let normal_distance = dot3(direction, &normal);
    if !normal_distance.is_finite() {
        return Err(invalid(
            "direction_m",
            "extrusion displacement must be finite in the profile frame",
        ));
    }
    let direction_length = norm3(direction);
    if !direction_length.is_finite() {
        return Err(invalid(
            "direction_m",
            "extrusion displacement magnitude must be finite",
        ));
    }
    if direction_length <= MIN_LENGTH_M || normal_distance.abs() <= MIN_LENGTH_M {
        return Err(invalid(
            "direction_m",
            "extrusion must have length and a non-coplanar component greater than 1e-7 m",
        ));
    }

    let mut far_rings = Vec::with_capacity(profile.holes.len() + 1);
    for ring in std::iter::once(&profile.outer).chain(profile.holes.iter()) {
        let mut far_ring = Vec::with_capacity(ring.len());
        for point in ring {
            let world = profile_point_world(profile, point)?;
            let far = translated_world_point(
                &world,
                direction,
                "profile/direction_m",
                "extrusion endpoints must remain finite and representable",
            )?;
            let rounded_displacement = std::array::from_fn(|index| far[index] - world[index]);
            let rounded_normal_distance = dot3(&rounded_displacement, &normal) / norm3(&normal);
            if !rounded_normal_distance.is_finite()
                || rounded_normal_distance.abs() <= MIN_LENGTH_M
                || rounded_normal_distance.is_sign_positive() != normal_distance.is_sign_positive()
            {
                return Err(invalid(
                    "profile/direction_m",
                    "rounded world extrusion must retain its signed normal thickness greater than 1e-7 m",
                ));
            }
            far_ring.push(far);
        }
        validate_world_ring_edges(
            profile,
            ring,
            &far_ring,
            "profile/direction_m",
            "extruded profile edges must remain representable in world space",
        )?;
        far_rings.push(far_ring);
    }
    validate_rounded_world_profile(profile, &far_rings, "profile/direction_m")?;
    Ok(())
}

fn validate_profile(profile: &PlanarProfile) -> SolidResult<()> {
    finite3(&profile.origin_m, "profile.origin_m")?;
    finite3(&profile.x_axis, "profile.x_axis")?;
    finite3(&profile.y_axis, "profile.y_axis")?;

    let x_length = norm3(&profile.x_axis);
    let y_length = norm3(&profile.y_axis);
    let basis_dot = dot3(&profile.x_axis, &profile.y_axis);
    let normal = cross3(&profile.x_axis, &profile.y_axis);
    let normal_length = norm3(&normal);
    if !x_length.is_finite()
        || !y_length.is_finite()
        || !basis_dot.is_finite()
        || !normal_length.is_finite()
        || (x_length - 1.0).abs() > GEOMETRY_TOLERANCE_M
        || (y_length - 1.0).abs() > GEOMETRY_TOLERANCE_M
        || basis_dot.abs() > GEOMETRY_TOLERANCE_M
        || (normal_length - 1.0).abs() > GEOMETRY_TOLERANCE_M
    {
        return Err(invalid(
            "profile.x_axis/profile.y_axis",
            "profile basis must be finite, orthonormal, and unit right-handed by x_axis cross y_axis",
        ));
    }

    validate_profile_rings(&profile.outer, &profile.holes)?;

    let mut world_rings = Vec::with_capacity(profile.holes.len() + 1);
    for ring in std::iter::once(&profile.outer).chain(profile.holes.iter()) {
        let mut world_ring = Vec::with_capacity(ring.len());
        for point in ring {
            world_ring.push(profile_point_world(profile, point)?);
        }
        validate_world_ring_edges(
            profile,
            ring,
            &world_ring,
            "profile.origin_m/profile rings",
            "profile edges must remain representable in world space",
        )?;
        world_rings.push(world_ring);
    }
    validate_rounded_world_profile(profile, &world_rings, "profile.origin_m/profile rings")?;
    Ok(())
}

fn validate_profile_rings(outer: &[[f64; 2]], holes: &[Vec<[f64; 2]>]) -> SolidResult<()> {
    validate_ring(outer, "profile.outer")?;
    for (index, hole) in holes.iter().enumerate() {
        validate_ring(hole, "profile.holes")
            .map_err(|err| with_index(err, "profile.holes", index))?;
        ensure_rings_disjoint(outer, hole, "profile.outer/profile.holes")?;
        match point_location(hole[0], outer)? {
            PointLocation::Inside => {}
            PointLocation::Outside => {
                return Err(invalid(
                    "profile.holes",
                    "each hole must lie strictly inside the outer ring",
                ));
            }
            PointLocation::Boundary => {
                return Err(invalid(
                    "profile.holes",
                    "holes must not touch the outer ring",
                ));
            }
        }
    }

    for first in 0..holes.len() {
        for second in (first + 1)..holes.len() {
            let a = &holes[first];
            let b = &holes[second];
            ensure_rings_disjoint(a, b, "profile.holes")?;
            if point_location(a[0], b)? != PointLocation::Outside
                || point_location(b[0], a)? != PointLocation::Outside
            {
                return Err(invalid(
                    "profile.holes",
                    "holes must be disjoint and must not contain one another",
                ));
            }
        }
    }

    Ok(())
}

/// Check the geometry actually representable by the rounded native coordinates.
/// Projection uses one shared rounded anchor, so large absolute offsets cannot
/// conceal a lost area, reversed ring, touching hole or lost normal thickness.
fn validate_rounded_world_profile(
    profile: &PlanarProfile,
    world_rings: &[Vec<[f64; 3]>],
    field: &str,
) -> SolidResult<()> {
    let anchor = world_rings[0][0]; // Local rings were already validated nonempty.
    let normal = cross3(&profile.x_axis, &profile.y_axis);
    let normal_length = norm3(&normal);
    // Use actual rounded coordinate pairs without extra projection products.
    // The cyclic pairs (Y,Z), (Z,X), (X,Y) have orientation normal[dropped].
    let dropped = (0..3)
        .max_by(|&a, &b| normal[a].abs().total_cmp(&normal[b].abs()))
        .unwrap();
    let mut projected = Vec::with_capacity(world_rings.len());
    for (local_ring, world_ring) in std::iter::once(&profile.outer)
        .chain(profile.holes.iter())
        .zip(world_rings)
    {
        let mut ring = Vec::with_capacity(world_ring.len());
        for world in world_ring {
            let relative = std::array::from_fn(|index| world[index] - anchor[index]);
            finite3(&relative, field)?;
            let plane_error = dot3(&relative, &normal) / normal_length;
            if !plane_error.is_finite() || plane_error.abs() > MIN_LENGTH_M {
                return Err(invalid(
                    field,
                    "rounded world profile must retain its authored plane within 1e-7 m",
                ));
            }
            let point = [relative[(dropped + 1) % 3], relative[(dropped + 2) % 3]];
            if !point.iter().all(|coordinate| coordinate.is_finite()) {
                return Err(invalid(
                    field,
                    "rounded world profile projection must remain finite",
                ));
            }
            ring.push(point);
        }
        let (authored_area, _) = normalized_signed_area(local_ring, field)?;
        let (world_area, _) = normalized_signed_area(&ring, field)?;
        let expected_positive =
            authored_area.is_sign_positive() == normal[dropped].is_sign_positive();
        if world_area == 0.0 || expected_positive != world_area.is_sign_positive() {
            return Err(invalid(
                field,
                "rounded world profile must retain nonzero area and authored ring orientation",
            ));
        }
        projected.push(ring);
    }
    // Revalidate rounded area, edge order and hole relations, rather than
    // relying on the corresponding checks of the unrounded local profile.
    validate_profile_rings(&projected[0], &projected[1..]).map_err(|error| match error {
        SolidError::InvalidInput { reason, .. } => {
            invalid(field, &format!("rounded world profile: {reason}"))
        }
        other => other,
    })
}

fn validate_world_ring_edges(
    profile: &PlanarProfile,
    local_ring: &[[f64; 2]],
    world_ring: &[[f64; 3]],
    field: &str,
    reason: &str,
) -> SolidResult<()> {
    if local_ring.is_empty() || local_ring.len() != world_ring.len() {
        return Err(invalid(field, reason));
    }

    for index in 0..local_ring.len() {
        let next = (index + 1) % local_ring.len();
        ensure_world_edge(&world_ring[index], &world_ring[next], field, reason)?;

        let local_dx = local_ring[next][0] - local_ring[index][0];
        let local_dy = local_ring[next][1] - local_ring[index][1];
        for world_axis in 0..3 {
            let authored_displacement =
                profile.x_axis[world_axis] * local_dx + profile.y_axis[world_axis] * local_dy;
            if !authored_displacement.is_finite()
                || (authored_displacement != 0.0
                    && world_ring[next][world_axis] == world_ring[index][world_axis])
            {
                return Err(invalid(field, reason));
            }
        }
    }
    Ok(())
}

fn with_index(error: SolidError, field: &str, index: usize) -> SolidError {
    match error {
        SolidError::InvalidInput { reason, .. } => {
            invalid(field, &format!("ring {index}: {reason}"))
        }
        other => other,
    }
}

fn account_profile_complexity(
    profile: &PlanarProfile,
    vertex_count: &mut usize,
    hole_count: &mut usize,
) -> SolidResult<()> {
    *hole_count = hole_count
        .checked_add(profile.holes.len())
        .ok_or_else(|| complexity("profile_holes", MAX_PROFILE_HOLES))?;
    if *hole_count > MAX_PROFILE_HOLES {
        return Err(complexity("profile_holes", MAX_PROFILE_HOLES));
    }

    let mut added_vertices = profile.outer.len();
    for ring in &profile.holes {
        added_vertices = added_vertices
            .checked_add(ring.len())
            .ok_or_else(|| complexity("profile_vertices", MAX_PROFILE_VERTICES))?;
    }
    *vertex_count = vertex_count
        .checked_add(added_vertices)
        .ok_or_else(|| complexity("profile_vertices", MAX_PROFILE_VERTICES))?;
    if *vertex_count > MAX_PROFILE_VERTICES {
        return Err(complexity("profile_vertices", MAX_PROFILE_VERTICES));
    }
    Ok(())
}

fn validate_ring(ring: &[[f64; 2]], field: &str) -> SolidResult<()> {
    if ring.len() < 3 {
        return Err(invalid(field, "ring must contain at least three vertices"));
    }
    for point in ring {
        if point.iter().any(|coordinate| !coordinate.is_finite()) {
            return Err(invalid(field, "ring coordinates must be finite"));
        }
    }

    for index in 0..ring.len() {
        let a = ring[index];
        let b = ring[(index + 1) % ring.len()];
        let dx = b[0] - a[0];
        let dy = b[1] - a[1];
        let length = dx.hypot(dy);
        if !dx.is_finite() || !dy.is_finite() || !length.is_finite() {
            return Err(invalid(field, "ring edge differences must remain finite"));
        }
        if length <= MIN_LENGTH_M {
            return Err(invalid(
                field,
                "ring edges must be longer than 1e-7 m; repeated consecutive vertices are invalid",
            ));
        }
    }

    if points_close(ring[0], ring[ring.len() - 1], GEOMETRY_TOLERANCE_M)? {
        return Err(invalid(
            field,
            "ring must not repeat its first vertex as a closing vertex",
        ));
    }

    ensure_nonzero_area(ring, field)?;
    ensure_simple_ring(ring, field)
}

fn points_close(a: [f64; 2], b: [f64; 2], tolerance: f64) -> SolidResult<bool> {
    let dx = a[0] - b[0];
    let dy = a[1] - b[1];
    if !dx.is_finite() || !dy.is_finite() {
        return Err(invalid(
            "profile ring",
            "point differences must remain finite",
        ));
    }
    Ok(dx.hypot(dy) <= tolerance)
}

fn normalized_signed_area(ring: &[[f64; 2]], field: &str) -> SolidResult<(f64, f64)> {
    let anchor = *ring
        .first()
        .ok_or_else(|| invalid(field, "ring must not be empty"))?;
    let mut scale: f64 = 0.0;
    for point in ring.iter().skip(1) {
        let dx = point[0] - anchor[0];
        let dy = point[1] - anchor[1];
        if !dx.is_finite() || !dy.is_finite() {
            return Err(invalid(field, "ring span must remain finite"));
        }
        scale = scale.max(dx.abs()).max(dy.abs());
    }
    if scale == 0.0 {
        return Err(invalid(field, "ring area must be nonzero"));
    }

    let mut sum = 0.0;
    let mut correction = 0.0;
    for index in 0..ring.len() {
        let a = ring[index];
        let b = ring[(index + 1) % ring.len()];
        let ax = (a[0] - anchor[0]) / scale;
        let ay = (a[1] - anchor[1]) / scale;
        let bx = (b[0] - anchor[0]) / scale;
        let by = (b[1] - anchor[1]) / scale;
        let term = ax * by - ay * bx;
        let adjusted = term - correction;
        let next = sum + adjusted;
        correction = (next - sum) - adjusted;
        sum = next;
    }
    Ok((sum, scale))
}

fn ensure_nonzero_area(ring: &[[f64; 2]], field: &str) -> SolidResult<()> {
    let (sum, scale) = normalized_signed_area(ring, field)?;
    let normalized_area = (sum * 0.5).abs();
    let normalized_tolerance = (MIN_LENGTH_M / scale).powi(2);
    if !normalized_area.is_finite() || normalized_area <= normalized_tolerance {
        return Err(invalid(
            field,
            "ring must enclose area greater than the kernel precision threshold",
        ));
    }
    Ok(())
}

#[cfg(feature = "occt")]
pub(crate) fn ring_is_ccw(ring: &[[f64; 2]]) -> SolidResult<bool> {
    let (sum, _) = normalized_signed_area(ring, "profile ring winding")?;
    if !sum.is_finite() || sum == 0.0 {
        return Err(invalid(
            "profile ring winding",
            "orientation is indeterminate",
        ));
    }
    Ok(sum > 0.0)
}

fn ensure_simple_ring(ring: &[[f64; 2]], field: &str) -> SolidResult<()> {
    let count = ring.len();
    for index in 0..count {
        let previous = ring[(index + count - 1) % count];
        let current = ring[index];
        let next = ring[(index + 1) % count];
        if point_on_segment(previous, current, next)? || point_on_segment(next, previous, current)?
        {
            return Err(invalid(
                field,
                "adjacent ring edges must not overlap or reverse through a shared vertex",
            ));
        }
    }
    for first in 0..count {
        let first_next = (first + 1) % count;
        for second in (first + 1)..count {
            let second_next = (second + 1) % count;
            if first == second || first_next == second || second_next == first {
                continue;
            }
            if segments_intersect(
                ring[first],
                ring[first_next],
                ring[second],
                ring[second_next],
            )? {
                return Err(invalid(
                    field,
                    "ring edges must not self-intersect or touch",
                ));
            }
        }
    }
    Ok(())
}

fn ensure_rings_disjoint(a: &[[f64; 2]], b: &[[f64; 2]], field: &str) -> SolidResult<()> {
    for index_a in 0..a.len() {
        for index_b in 0..b.len() {
            if segments_intersect(
                a[index_a],
                a[(index_a + 1) % a.len()],
                b[index_b],
                b[(index_b + 1) % b.len()],
            )? {
                return Err(invalid(field, "profile rings must not intersect or touch"));
            }
        }
    }
    Ok(())
}

fn segments_intersect(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> SolidResult<bool> {
    let o1 = orientation_tolerant(a, b, c)?;
    let o2 = orientation_tolerant(a, b, d)?;
    let o3 = orientation_tolerant(c, d, a)?;
    let o4 = orientation_tolerant(c, d, b)?;

    if o1 != 0 && o2 != 0 && o3 != 0 && o4 != 0 && o1 != o2 && o3 != o4 {
        return Ok(true);
    }
    if (o1 == 0 && point_on_segment(c, a, b)?)
        || (o2 == 0 && point_on_segment(d, a, b)?)
        || (o3 == 0 && point_on_segment(a, c, d)?)
        || (o4 == 0 && point_on_segment(b, c, d)?)
    {
        return Ok(true);
    }
    Ok(false)
}

fn orientation_tolerant(a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> SolidResult<i8> {
    let (determinant, scale, edge_length) = scaled_orientation(a, b, c)?;
    if scale == 0.0 || edge_length == 0.0 {
        return Ok(0);
    }
    let normalized_tolerance = GEOMETRY_TOLERANCE_M / scale * edge_length;
    if determinant.abs() <= normalized_tolerance {
        Ok(0)
    } else {
        Ok(if determinant > 0.0 { 1 } else { -1 })
    }
}

fn orientation_raw(a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> SolidResult<i8> {
    let (determinant, _, _) = scaled_orientation(a, b, c)?;
    Ok(if determinant > 0.0 {
        1
    } else if determinant < 0.0 {
        -1
    } else {
        0
    })
}

fn scaled_orientation(a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> SolidResult<(f64, f64, f64)> {
    let abx = b[0] - a[0];
    let aby = b[1] - a[1];
    let acx = c[0] - a[0];
    let acy = c[1] - a[1];
    if [abx, aby, acx, acy].iter().any(|value| !value.is_finite()) {
        return Err(invalid(
            "profile ring",
            "orientation differences must remain finite",
        ));
    }
    let scale = abx.abs().max(aby.abs()).max(acx.abs()).max(acy.abs());
    if scale == 0.0 {
        return Ok((0.0, 0.0, 0.0));
    }
    let nx = abx / scale;
    let ny = aby / scale;
    let mx = acx / scale;
    let my = acy / scale;
    Ok((nx * my - ny * mx, scale, nx.hypot(ny)))
}

fn point_on_segment(point: [f64; 2], a: [f64; 2], b: [f64; 2]) -> SolidResult<bool> {
    let abx = b[0] - a[0];
    let aby = b[1] - a[1];
    let apx = point[0] - a[0];
    let apy = point[1] - a[1];
    if [abx, aby, apx, apy].iter().any(|value| !value.is_finite()) {
        return Err(invalid(
            "profile ring",
            "segment differences must remain finite",
        ));
    }
    let scale = abx.abs().max(aby.abs()).max(apx.abs()).max(apy.abs());
    if scale == 0.0 {
        return Ok(true);
    }
    let dx = abx / scale;
    let dy = aby / scale;
    let px = apx / scale;
    let py = apy / scale;
    let length = dx.hypot(dy);
    if length == 0.0 {
        return points_close(point, a, GEOMETRY_TOLERANCE_M);
    }
    let distance_within_tolerance =
        (dx * py - dy * px).abs() <= (GEOMETRY_TOLERANCE_M / scale) * length;
    if !distance_within_tolerance {
        return Ok(false);
    }
    let length_squared = dx * dx + dy * dy;
    let parameter = (px * dx + py * dy) / length_squared;
    let endpoint_tolerance = (GEOMETRY_TOLERANCE_M / scale) / length;
    Ok(parameter >= -endpoint_tolerance && parameter <= 1.0 + endpoint_tolerance)
}

fn point_location(point: [f64; 2], ring: &[[f64; 2]]) -> SolidResult<PointLocation> {
    let mut inside = false;
    for index in 0..ring.len() {
        let a = ring[index];
        let b = ring[(index + 1) % ring.len()];
        if point_on_segment(point, a, b)? {
            return Ok(PointLocation::Boundary);
        }

        if (a[1] > point[1]) != (b[1] > point[1]) {
            let orientation = orientation_raw(a, b, point)?;
            let crossing_is_right = if b[1] > a[1] {
                orientation > 0
            } else {
                orientation < 0
            };
            if crossing_is_right {
                inside = !inside;
            }
        }
    }
    Ok(if inside {
        PointLocation::Inside
    } else {
        PointLocation::Outside
    })
}

fn profile_point_world(profile: &PlanarProfile, point: &[f64; 2]) -> SolidResult<[f64; 3]> {
    let mut world = [0.0; 3];
    for index in 0..3 {
        world[index] = profile.origin_m[index]
            + profile.x_axis[index] * point[0]
            + profile.y_axis[index] * point[1];
        if !world[index].is_finite() {
            return Err(invalid(
                "profile.origin_m/profile rings",
                "world-space profile coordinates must remain finite",
            ));
        }
    }
    Ok(world)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rectangle(x0: f64, y0: f64, x1: f64, y1: f64) -> Vec<[f64; 2]> {
        vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]]
    }

    fn valid_box() -> SolidRecipe {
        SolidRecipe::Box {
            origin_m: [0.0, 0.0, 0.0],
            size_m: [2.0, 3.0, 4.0],
        }
    }

    #[test]
    fn rejects_nonzero_local_triangle_with_zero_rounded_world_area() {
        let recipe = SolidRecipe::Extrusion {
            profile: PlanarProfile {
                origin_m: [1.0e20, 1.0e20, 0.0],
                x_axis: [1.0, 0.0, 0.0],
                y_axis: [0.0, 1.0, 0.0],
                outer: vec![[0.0, 0.0], [65536.0, 65537.0], [131072.0, 131072.0]],
                holes: vec![],
            },
            direction_m: [0.0, 0.0, 1.0],
        };
        assert!(matches!(
            recipe.validate(),
            Err(SolidError::InvalidInput { .. })
        ));
    }

    #[test]
    fn rejects_rounded_extrusion_that_loses_its_normal_thickness() {
        let q = std::f64::consts::FRAC_1_SQRT_2;
        let recipe = SolidRecipe::Extrusion {
            profile: PlanarProfile {
                origin_m: [1.0e20, 1.0e20, 0.0],
                x_axis: [q, q, 0.0],
                y_axis: [0.0, 0.0, 1.0],
                outer: vec![[0.0, 0.0], [65536.0, 0.0], [65536.0, 1.0], [0.0, 1.0]],
                holes: vec![],
            },
            direction_m: [32768.0, 32769.0, 0.0],
        };
        assert!(matches!(
            recipe.validate(),
            Err(SolidError::InvalidInput { .. })
        ));
        // The dominant-coordinate projection must also retain valid bases
        // whose dominant normal component is negative.
        let reversed_plane = SolidRecipe::Extrusion {
            profile: PlanarProfile {
                origin_m: [0.0; 3],
                x_axis: [0.0, -1.0, 0.0],
                y_axis: [0.0, 0.0, 1.0],
                outer: rectangle(0.0, 0.0, 2.0, 3.0),
                holes: vec![],
            },
            direction_m: [-4.0, 0.0, 0.0],
        };
        assert!(reversed_plane.validate().is_ok());
    }

    #[test]
    fn accepts_primitive_and_xy_extrusion_recipes() {
        assert!(valid_box().validate().is_ok());
        assert!(
            SolidRecipe::Sphere {
                center_m: [0.0, 0.0, 0.0],
                radius_m: 0.5,
            }
            .validate()
            .is_ok()
        );
        assert!(
            SolidRecipe::Cylinder {
                base_m: [0.0, 0.0, 0.0],
                axis: [0.0, 0.0, 1.0],
                radius_m: 0.25,
                height_m: 2.0,
            }
            .validate()
            .is_ok()
        );
        assert!(
            SolidRecipe::Cylinder {
                base_m: [0.0, 0.0, 0.0],
                axis: [1.0, 0.0, 0.0],
                radius_m: 0.25,
                height_m: 2.0,
            }
            .validate()
            .is_ok()
        );
        let extrusion = SolidRecipe::Extrusion {
            profile: PlanarProfile::xy(rectangle(0.0, 0.0, 2.0, 1.0), vec![]),
            direction_m: [0.0, 0.0, 3.0],
        };
        assert!(extrusion.validate().is_ok());
    }

    #[test]
    fn rejects_world_collapsed_sphere_cylinder_and_profile_edges() {
        let collapsed_sphere = SolidRecipe::Sphere {
            center_m: [1.0e20; 3],
            radius_m: 1.0,
        };
        assert!(matches!(
            collapsed_sphere.validate(),
            Err(SolidError::InvalidInput { field, .. }) if field == "center_m/radius_m"
        ));

        let collapsed_cylinder = SolidRecipe::Cylinder {
            base_m: [1.0e20, 0.0, 0.0],
            axis: [0.0, 0.0, 1.0],
            radius_m: 1.0,
            height_m: 2.0,
        };
        assert!(matches!(
            collapsed_cylinder.validate(),
            Err(SolidError::InvalidInput { field, .. })
                if field == "base_m/radius_m/height_m/axis"
        ));

        let collapsed_near_axis_radial_extent = SolidRecipe::Cylinder {
            base_m: [1.0e20, 0.0, 0.0],
            axis: [1.0, 1.0e-6, 0.0],
            radius_m: 1.0,
            height_m: 32_768.0,
        };
        assert!(matches!(
            collapsed_near_axis_radial_extent.validate(),
            Err(SolidError::InvalidInput { field, .. })
                if field == "base_m/radius_m/height_m/axis"
        ));

        let mut collapsed_profile = PlanarProfile::xy(rectangle(0.0, 0.0, 1.0, 1.0), vec![]);
        collapsed_profile.origin_m = [1.0e20, 0.0, 0.0];
        let collapsed_profile = SolidRecipe::Extrusion {
            profile: collapsed_profile,
            direction_m: [0.0, 0.0, 1.0],
        };
        assert!(matches!(
            collapsed_profile.validate(),
            Err(SolidError::InvalidInput { field, .. })
                if field == "profile.origin_m/profile rings"
        ));

        let collapsed_diagonal_component = SolidRecipe::Extrusion {
            profile: PlanarProfile {
                origin_m: [1.0e20, 0.0, 0.0],
                x_axis: [1.0, 0.0, 0.0],
                y_axis: [0.0, 1.0, 0.0],
                outer: vec![[0.0, 0.0], [1.0, 1.0], [2.0, 0.0], [1.0, -1.0]],
                holes: vec![],
            },
            direction_m: [0.0, 0.0, 1.0],
        };
        assert!(matches!(
            collapsed_diagonal_component.validate(),
            Err(SolidError::InvalidInput { .. })
        ));

        let collapsed_top_edge = SolidRecipe::Extrusion {
            profile: PlanarProfile {
                origin_m: [0.0; 3],
                x_axis: [1.0, 0.0, 0.0],
                y_axis: [0.0, 0.0, 1.0],
                outer: rectangle(0.0, 0.0, 1.0, 1.0),
                holes: vec![],
            },
            direction_m: [1.0e20, 1.0, 0.0],
        };
        assert!(matches!(
            collapsed_top_edge.validate(),
            Err(SolidError::InvalidInput { field, .. }) if field == "profile/direction_m"
        ));
    }

    #[test]
    fn accepts_representable_high_offset_compensated_and_tilted_profiles() {
        const HIGH_OFFSET: f64 = 134_217_728.0;
        let high_offset = SolidRecipe::Extrusion {
            profile: PlanarProfile {
                origin_m: [HIGH_OFFSET, -HIGH_OFFSET, HIGH_OFFSET],
                x_axis: [1.0, 0.0, 0.0],
                y_axis: [0.0, 1.0, 0.0],
                outer: rectangle(0.0, 0.0, 8.0, 8.0),
                holes: vec![rectangle(3.0, 3.0, 4.0, 4.0)],
            },
            direction_m: [0.0, 0.0, 8.0],
        };
        assert!(high_offset.validate().is_ok());

        let compensated_local_coordinates = SolidRecipe::Extrusion {
            profile: PlanarProfile {
                origin_m: [-1.0e9, -1.0e9, 0.0],
                x_axis: [1.0, 0.0, 0.0],
                y_axis: [0.0, 1.0, 0.0],
                outer: rectangle(1.0e9, 1.0e9, 1.0e9 + 0.125, 1.0e9 + 0.125),
                holes: vec![],
            },
            direction_m: [0.0, 0.0, 1.0],
        };
        assert!(compensated_local_coordinates.validate().is_ok());

        let diagonal = std::f64::consts::FRAC_1_SQRT_2;
        let tilted = SolidRecipe::Extrusion {
            profile: PlanarProfile {
                origin_m: [0.0; 3],
                x_axis: [diagonal, diagonal, 0.0],
                y_axis: [0.0, 0.0, 1.0],
                outer: rectangle(0.0, 0.0, 2.0, 2.0),
                holes: vec![],
            },
            direction_m: [diagonal, -diagonal, 0.0],
        };
        assert!(tilted.validate().is_ok());
    }

    #[test]
    fn accepts_difference_and_strictly_contained_hole() {
        let profile = PlanarProfile::xy(
            rectangle(0.0, 0.0, 4.0, 4.0),
            vec![rectangle(1.0, 1.0, 2.0, 2.0)],
        );
        assert!(
            SolidRecipe::Extrusion {
                profile,
                direction_m: [0.0, 0.0, 1.0],
            }
            .validate()
            .is_ok()
        );
        assert!(
            SolidRecipe::Difference {
                base: Box::new(valid_box()),
                tool: Box::new(SolidRecipe::Sphere {
                    center_m: [1.0, 1.0, 1.0],
                    radius_m: 0.25,
                }),
            }
            .validate()
            .is_ok()
        );
    }

    #[test]
    fn rejects_nonfinite_and_kernel_precision_dimensions() {
        let too_small = SolidRecipe::Box {
            origin_m: [0.0; 3],
            size_m: [MIN_LENGTH_M, 1.0, 1.0],
        };
        assert!(matches!(
            too_small.validate(),
            Err(SolidError::InvalidInput { .. })
        ));
        let infinite = SolidRecipe::Sphere {
            center_m: [0.0, f64::INFINITY, 0.0],
            radius_m: 1.0,
        };
        assert!(matches!(
            infinite.validate(),
            Err(SolidError::InvalidInput { .. })
        ));
    }

    #[test]
    fn rejects_nonunit_cylinder_axis() {
        let cylinder = SolidRecipe::Cylinder {
            base_m: [0.0; 3],
            axis: [0.0, 0.0, 0.999],
            radius_m: 1.0,
            height_m: 1.0,
        };
        assert!(
            matches!(cylinder.validate(), Err(SolidError::InvalidInput { field, .. }) if field == "axis")
        );
    }

    #[test]
    fn rejects_invalid_profile_basis_and_coplanar_extrusion() {
        let mut profile = PlanarProfile::xy(rectangle(0.0, 0.0, 2.0, 2.0), vec![]);
        profile.y_axis = [1.0, 0.0, 0.0];
        let invalid_basis = SolidRecipe::Extrusion {
            profile,
            direction_m: [0.0, 0.0, 1.0],
        };
        assert!(matches!(
            invalid_basis.validate(),
            Err(SolidError::InvalidInput { .. })
        ));

        let coplanar = SolidRecipe::Extrusion {
            profile: PlanarProfile::xy(rectangle(0.0, 0.0, 2.0, 2.0), vec![]),
            direction_m: [1.0, 0.0, 0.0],
        };
        assert!(
            matches!(coplanar.validate(), Err(SolidError::InvalidInput { field, .. }) if field == "direction_m")
        );
    }

    #[test]
    fn rejects_closed_self_intersecting_and_touching_rings() {
        let closed = vec![[0.0, 0.0], [2.0, 0.0], [2.0, 2.0], [0.0, 2.0], [0.0, 0.0]];
        assert!(matches!(
            validate_ring(&closed, "ring"),
            Err(SolidError::InvalidInput { .. })
        ));

        let bow_tie = vec![[0.0, 0.0], [2.0, 2.0], [0.0, 2.0], [2.0, 0.0]];
        assert!(matches!(
            validate_ring(&bow_tie, "ring"),
            Err(SolidError::InvalidInput { .. })
        ));

        let touching = vec![[0.0, 0.0], [2.0, 0.0], [1.0, 0.0], [1.0, 2.0]];
        assert!(matches!(
            validate_ring(&touching, "ring"),
            Err(SolidError::InvalidInput { .. })
        ));
    }

    #[test]
    fn rejects_outside_touching_and_nested_holes() {
        for holes in [
            vec![rectangle(5.0, 5.0, 6.0, 6.0)],
            vec![rectangle(0.0, 1.0, 1.0, 2.0)],
            vec![rectangle(1.0, 1.0, 4.0, 4.0), rectangle(2.0, 2.0, 3.0, 3.0)],
        ] {
            let recipe = SolidRecipe::Extrusion {
                profile: PlanarProfile::xy(rectangle(0.0, 0.0, 5.0, 5.0), holes),
                direction_m: [0.0, 0.0, 1.0],
            };
            assert!(matches!(
                recipe.validate(),
                Err(SolidError::InvalidInput { .. })
            ));
        }
    }

    fn nested_difference(levels: usize) -> SolidRecipe {
        let mut recipe = valid_box();
        for _ in 0..levels {
            recipe = SolidRecipe::Difference {
                base: Box::new(recipe),
                tool: Box::new(valid_box()),
            };
        }
        recipe
    }

    fn full_tree(levels: usize) -> SolidRecipe {
        if levels == 0 {
            valid_box()
        } else {
            SolidRecipe::Difference {
                base: Box::new(full_tree(levels - 1)),
                tool: Box::new(full_tree(levels - 1)),
            }
        }
    }

    #[test]
    fn enforces_recipe_depth_and_node_limits_iteratively() {
        let too_deep = nested_difference(MAX_RECIPE_DEPTH);
        assert!(
            matches!(too_deep.validate(), Err(SolidError::ComplexityLimit { kind, .. }) if kind == "recipe_depth")
        );

        let too_many_nodes = full_tree(7);
        assert!(
            matches!(too_many_nodes.validate(), Err(SolidError::ComplexityLimit { kind, .. }) if kind == "recipe_nodes")
        );
    }

    #[test]
    fn enforces_profile_vertex_and_hole_limits_before_ring_walk() {
        let too_many_vertices = SolidRecipe::Extrusion {
            profile: PlanarProfile::xy(vec![[0.0, 0.0]; MAX_PROFILE_VERTICES + 1], vec![]),
            direction_m: [0.0, 0.0, 1.0],
        };
        assert!(
            matches!(too_many_vertices.validate(), Err(SolidError::ComplexityLimit { kind, .. }) if kind == "profile_vertices")
        );

        let holes = (0..(MAX_PROFILE_HOLES + 1))
            .map(|_| rectangle(0.0, 0.0, 1.0, 1.0))
            .collect();
        let too_many_holes = SolidRecipe::Extrusion {
            profile: PlanarProfile::xy(rectangle(0.0, 0.0, 4.0, 4.0), holes),
            direction_m: [0.0, 0.0, 1.0],
        };
        assert!(
            matches!(too_many_holes.validate(), Err(SolidError::ComplexityLimit { kind, .. }) if kind == "profile_holes")
        );
    }
}
