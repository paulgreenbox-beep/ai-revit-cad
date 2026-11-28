#![cfg(feature = "occt")]

use solid_core::{
    OcctBackend, PlanarProfile, SolidError, SolidGeometryBackend, SolidObservation, SolidRecipe,
    TessellationOptions, TriangleMesh,
};

const REL_TOL: f64 = 1.0e-8;
const BOUNDS_TOL_M: f64 = 1.0e-7;

#[test]
fn tiny_profile_with_large_local_shift_uses_real_small_world_solid() {
    let shift = 1.0e9;
    let recipe = SolidRecipe::Extrusion {
        profile: PlanarProfile {
            origin_m: [-shift, -shift, 0.0],
            x_axis: [1.0, 0.0, 0.0],
            y_axis: [0.0, 1.0, 0.0],
            outer: vec![
                [shift, shift],
                [shift, shift + 0.125],
                [shift + 0.125, shift + 0.125],
                [shift + 0.125, shift],
            ],
            holes: vec![],
        },
        direction_m: [0.0, 0.0, 0.25],
    };
    let backend = OcctBackend;
    let solid = backend.rebuild(&recipe).unwrap();
    let observed = backend.observe(&solid).unwrap();
    assert_nonempty_result(
        &observed,
        1,
        0.00390625,
        [0.0, 0.0, 0.0],
        [0.125, 0.125, 0.25],
    );
}

fn assert_relative(label: &str, actual: f64, expected: f64) {
    assert!(actual.is_finite(), "{label} is not finite: {actual}");
    let tolerance = expected.abs() * REL_TOL;
    assert!(
        (actual - expected).abs() <= tolerance,
        "{label}: expected {expected:.15}, got {actual:.15}; tolerance {tolerance:.3e}"
    );
}

fn assert_bounds(
    actual: Option<solid_core::Bounds3>,
    expected_min: [f64; 3],
    expected_max: [f64; 3],
) {
    let actual = actual.expect("nonempty BRep must report bounds");
    for axis in 0..3 {
        assert!(
            (actual.min[axis] - expected_min[axis]).abs() <= BOUNDS_TOL_M,
            "min[{axis}]: expected {}, got {}",
            expected_min[axis],
            actual.min[axis]
        );
        assert!(
            (actual.max[axis] - expected_max[axis]).abs() <= BOUNDS_TOL_M,
            "max[{axis}]: expected {}, got {}",
            expected_max[axis],
            actual.max[axis]
        );
    }
}

fn assert_nonempty_result(
    observation: &SolidObservation,
    solid_count: u32,
    volume_m3: f64,
    min: [f64; 3],
    max: [f64; 3],
) {
    assert!(observation.valid, "BRep validity check failed");
    assert!(!observation.is_empty, "unexpected empty BRep");
    assert_eq!(observation.solid_count, solid_count);
    assert_relative("volume_m3", observation.volume_m3, volume_m3);
    assert!(observation.surface_area_m2.is_finite());
    assert_bounds(observation.bounds_m, min, max);
}

fn assert_mesh_is_bounded_and_finite(mesh: &TriangleMesh) {
    assert!(!mesh.vertices_m.is_empty(), "tessellation has no vertices");
    assert!(!mesh.triangles.is_empty(), "tessellation has no triangles");
    for (vertex_index, vertex) in mesh.vertices_m.iter().enumerate() {
        assert!(
            vertex.iter().all(|coordinate| coordinate.is_finite()),
            "vertex {vertex_index} contains a non-finite coordinate: {vertex:?}"
        );
    }
    let vertex_count =
        u32::try_from(mesh.vertices_m.len()).expect("test mesh vertex count fits u32");
    for (triangle_index, triangle) in mesh.triangles.iter().enumerate() {
        assert!(
            triangle.iter().all(|index| *index < vertex_count),
            "triangle {triangle_index} contains an out-of-range index: {triangle:?}"
        );
        assert!(
            triangle[0] != triangle[1] && triangle[1] != triangle[2] && triangle[0] != triangle[2],
            "triangle {triangle_index} repeats a vertex index: {triangle:?}"
        );
    }
}

fn xy_profile(outer: Vec<[f64; 2]>, holes: Vec<Vec<[f64; 2]>>) -> PlanarProfile {
    PlanarProfile {
        origin_m: [0.0, 0.0, 0.0],
        x_axis: [1.0, 0.0, 0.0],
        y_axis: [0.0, 1.0, 0.0],
        outer,
        holes,
    }
}

fn box_recipe(origin_m: [f64; 3], size_m: [f64; 3]) -> SolidRecipe {
    SolidRecipe::Box { origin_m, size_m }
}

fn assert_same_observation(before: &SolidObservation, after: &SolidObservation) {
    assert_eq!(
        before, after,
        "BRep observation changed between measurements"
    );
}

#[test]
fn occt_backend_reports_exact_brep_capabilities() {
    let backend = OcctBackend::default();
    let capabilities = backend.capabilities();

    assert!(capabilities.exact_brep);
    assert!(capabilities.boolean_difference);
    assert!(capabilities.volume_from_brep);
    assert!(capabilities.brep_validation);
}

#[test]
fn analytic_primitives_match_independent_formulae() {
    let backend = OcctBackend::default();

    let box_shape = backend
        .rebuild(&box_recipe([1.0, 2.0, 3.0], [2.0, 3.0, 4.0]))
        .unwrap();
    let box_observation = backend.observe(&box_shape).unwrap();
    assert_nonempty_result(&box_observation, 1, 24.0, [1.0, 2.0, 3.0], [3.0, 5.0, 7.0]);
    assert_relative("box surface_area_m2", box_observation.surface_area_m2, 52.0);

    let sphere_recipe = SolidRecipe::Sphere {
        center_m: [-1.0, 3.0, 5.0],
        radius_m: 2.0,
    };
    let sphere_shape = backend.rebuild(&sphere_recipe).unwrap();
    let sphere_observation = backend.observe(&sphere_shape).unwrap();
    assert_nonempty_result(
        &sphere_observation,
        1,
        32.0 * std::f64::consts::PI / 3.0,
        [-3.0, 1.0, 3.0],
        [1.0, 5.0, 7.0],
    );
    assert_relative(
        "sphere surface_area_m2",
        sphere_observation.surface_area_m2,
        16.0 * std::f64::consts::PI,
    );

    let cylinder_recipe = SolidRecipe::Cylinder {
        base_m: [0.0, 0.0, 0.0],
        axis: [0.0, 0.0, 1.0],
        radius_m: 2.0,
        height_m: 3.0,
    };
    let cylinder_shape = backend.rebuild(&cylinder_recipe).unwrap();
    let cylinder_observation = backend.observe(&cylinder_shape).unwrap();
    assert_nonempty_result(
        &cylinder_observation,
        1,
        12.0 * std::f64::consts::PI,
        [-2.0, -2.0, 0.0],
        [2.0, 2.0, 3.0],
    );
    assert_relative(
        "cylinder surface_area_m2",
        cylinder_observation.surface_area_m2,
        20.0 * std::f64::consts::PI,
    );
}

#[test]
fn mandatory_literal_analytic_fixtures_match_native_brep_measurements() {
    let backend = OcctBackend::default();
    let pi = std::f64::consts::PI;

    let cylinder_recipe = SolidRecipe::Cylinder {
        base_m: [0.0, 0.0, 0.0],
        axis: [0.0, 0.0, 1.0],
        radius_m: 1.0,
        height_m: 3.0,
    };
    let cylinder = backend.rebuild(&cylinder_recipe).unwrap();
    let cylinder_observation = backend.observe(&cylinder).unwrap();
    assert_nonempty_result(
        &cylinder_observation,
        1,
        3.0 * pi,
        [-1.0, -1.0, 0.0],
        [1.0, 1.0, 3.0],
    );
    assert_relative(
        "cylinder surface_area_m2",
        cylinder_observation.surface_area_m2,
        8.0 * pi,
    );
    let cylinder_bounds = cylinder_observation
        .bounds_m
        .expect("cylinder BRep must report bounds");
    println!(
        "CAD_MANDATORY_OBSERVATION:{}",
        serde_json::json!({
            "case": "cylinder_r1_h3",
            "actual_valid": cylinder_observation.valid,
            "actual_is_empty": cylinder_observation.is_empty,
            "actual_solid_count": cylinder_observation.solid_count,
            "actual_volume_m3": cylinder_observation.volume_m3,
            "actual_surface_area_m2": cylinder_observation.surface_area_m2,
            "actual_bounds_min_m": cylinder_bounds.min,
            "actual_bounds_max_m": cylinder_bounds.max,
            "expected_solid_count": 1,
            "expected_volume_m3": 3.0 * pi,
            "expected_surface_area_m2": 8.0 * pi,
            "expected_bounds_min_m": [-1.0, -1.0, 0.0],
            "expected_bounds_max_m": [1.0, 1.0, 3.0],
        })
    );

    let extrusion_recipe = SolidRecipe::Extrusion {
        profile: PlanarProfile {
            origin_m: [0.0, 0.0, 0.0],
            x_axis: [1.0, 0.0, 0.0],
            y_axis: [0.0, 1.0, 0.0],
            outer: vec![[0.0, 0.0], [3.0, 0.0], [3.0, 4.0], [0.0, 4.0]],
            holes: vec![],
        },
        direction_m: [0.0, 0.0, 5.0],
    };
    let extrusion = backend.rebuild(&extrusion_recipe).unwrap();
    let extrusion_observation = backend.observe(&extrusion).unwrap();
    assert_nonempty_result(
        &extrusion_observation,
        1,
        60.0,
        [0.0, 0.0, 0.0],
        [3.0, 4.0, 5.0],
    );
    assert_relative(
        "extrusion surface_area_m2",
        extrusion_observation.surface_area_m2,
        94.0,
    );
    let extrusion_bounds = extrusion_observation
        .bounds_m
        .expect("extrusion BRep must report bounds");
    println!(
        "CAD_MANDATORY_OBSERVATION:{}",
        serde_json::json!({
            "case": "xy_rectangle_3x4_h5",
            "actual_valid": extrusion_observation.valid,
            "actual_is_empty": extrusion_observation.is_empty,
            "actual_solid_count": extrusion_observation.solid_count,
            "actual_volume_m3": extrusion_observation.volume_m3,
            "actual_surface_area_m2": extrusion_observation.surface_area_m2,
            "actual_bounds_min_m": extrusion_bounds.min,
            "actual_bounds_max_m": extrusion_bounds.max,
            "expected_solid_count": 1,
            "expected_volume_m3": 60.0,
            "expected_surface_area_m2": 94.0,
            "expected_bounds_min_m": [0.0, 0.0, 0.0],
            "expected_bounds_max_m": [3.0, 4.0, 5.0],
        })
    );

    let through_cut_recipe = SolidRecipe::Difference {
        base: Box::new(SolidRecipe::Box {
            origin_m: [0.0, 0.0, 0.0],
            size_m: [4.0, 4.0, 2.0],
        }),
        tool: Box::new(SolidRecipe::Cylinder {
            base_m: [2.0, 2.0, -1.0],
            axis: [0.0, 0.0, 1.0],
            radius_m: 0.5,
            height_m: 4.0,
        }),
    };
    let through_cut = backend.rebuild(&through_cut_recipe).unwrap();
    let through_cut_observation = backend.observe(&through_cut).unwrap();
    assert_nonempty_result(
        &through_cut_observation,
        1,
        32.0 - pi / 2.0,
        [0.0, 0.0, 0.0],
        [4.0, 4.0, 2.0],
    );
    assert_relative(
        "through_cut surface_area_m2",
        through_cut_observation.surface_area_m2,
        64.0 + 3.0 * pi / 2.0,
    );
    let through_cut_bounds = through_cut_observation
        .bounds_m
        .expect("through-cut BRep must report bounds");
    println!(
        "CAD_MANDATORY_OBSERVATION:{}",
        serde_json::json!({
            "case": "box_4x4x2_through_cylinder_r0_5",
            "actual_valid": through_cut_observation.valid,
            "actual_is_empty": through_cut_observation.is_empty,
            "actual_solid_count": through_cut_observation.solid_count,
            "actual_volume_m3": through_cut_observation.volume_m3,
            "actual_surface_area_m2": through_cut_observation.surface_area_m2,
            "actual_bounds_min_m": through_cut_bounds.min,
            "actual_bounds_max_m": through_cut_bounds.max,
            "expected_solid_count": 1,
            "expected_volume_m3": 32.0 - pi / 2.0,
            "expected_surface_area_m2": 64.0 + 3.0 * pi / 2.0,
            "expected_bounds_min_m": [0.0, 0.0, 0.0],
            "expected_bounds_max_m": [4.0, 4.0, 2.0],
        })
    );
}

#[test]
fn polygonal_extrusions_match_independent_area_volume_and_bounds() {
    let backend = OcctBackend::default();

    // L area = 3*1 + 1*1 = 4 m^2; a 2 m extrusion has volume 8 m^3.
    let l_shape = SolidRecipe::Extrusion {
        profile: xy_profile(
            vec![
                [0.0, 0.0],
                [3.0, 0.0],
                [3.0, 1.0],
                [1.0, 1.0],
                [1.0, 2.0],
                [0.0, 2.0],
            ],
            vec![],
        ),
        direction_m: [0.0, 0.0, 2.0],
    };
    let l_shape_solid = backend.rebuild(&l_shape).unwrap();
    let l_shape_observation = backend.observe(&l_shape_solid).unwrap();
    assert_nonempty_result(
        &l_shape_observation,
        1,
        8.0,
        [0.0, 0.0, 0.0],
        [3.0, 2.0, 2.0],
    );

    // Outer area 12 m^2 minus the 1 m^2 through-hole, extruded 2 m.
    let profile_with_hole = SolidRecipe::Extrusion {
        profile: xy_profile(
            vec![[0.0, 0.0], [4.0, 0.0], [4.0, 3.0], [0.0, 3.0]],
            vec![vec![[1.0, 1.0], [2.0, 1.0], [2.0, 2.0], [1.0, 2.0]]],
        ),
        direction_m: [0.0, 0.0, 2.0],
    };
    let holed_solid = backend.rebuild(&profile_with_hole).unwrap();
    let holed_observation = backend.observe(&holed_solid).unwrap();
    assert_nonempty_result(
        &holed_observation,
        1,
        22.0,
        [0.0, 0.0, 0.0],
        [4.0, 3.0, 2.0],
    );
}

#[test]
fn high_offset_holed_extrusion_preserves_small_geometry_for_all_ring_windings() {
    let backend = OcctBackend::default();
    let n = 134_217_728.0;
    let outer_ccw = vec![[n, n], [n + 8.0, n], [n + 8.0, n + 8.0], [n, n + 8.0]];
    let hole_ccw = vec![
        [n + 2.0, n + 2.0],
        [n + 3.0, n + 2.0],
        [n + 3.0, n + 3.0],
        [n + 2.0, n + 3.0],
    ];

    // Cover both requested source variants and each independent ring reversal.
    for (reverse_outer, reverse_hole) in
        [(false, false), (true, true), (false, true), (true, false)]
    {
        let mut outer = outer_ccw.clone();
        let mut hole = hole_ccw.clone();
        if reverse_outer {
            outer.reverse();
        }
        if reverse_hole {
            hole.reverse();
        }

        let recipe = SolidRecipe::Extrusion {
            profile: xy_profile(outer, vec![hole]),
            direction_m: [0.0, 0.0, 2.0],
        };
        let solid = backend.rebuild(&recipe).unwrap_or_else(|error| {
            panic!(
                "rebuild failed for reverse_outer={reverse_outer}, reverse_hole={reverse_hole}: {error}"
            )
        });
        let observation = backend.observe(&solid).unwrap();
        assert_nonempty_result(&observation, 1, 126.0, [n, n, 0.0], [n + 8.0, n + 8.0, 2.0]);
        assert_relative("surface_area_m2", observation.surface_area_m2, 198.0);
    }
}

#[test]
fn native_rebuild_returns_typed_invalid_input_for_collapsed_high_offset_geometry() {
    let backend = OcctBackend::default();

    let collapsed_sphere = SolidRecipe::Sphere {
        center_m: [1.0e20; 3],
        radius_m: 1.0,
    };
    assert!(matches!(
        backend.rebuild(&collapsed_sphere),
        Err(SolidError::InvalidInput { .. })
    ));

    let collapsed_profile = SolidRecipe::Extrusion {
        profile: PlanarProfile {
            origin_m: [1.0e20, 0.0, 0.0],
            x_axis: [1.0, 0.0, 0.0],
            y_axis: [0.0, 1.0, 0.0],
            outer: vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]],
            holes: vec![],
        },
        direction_m: [0.0, 0.0, 1.0],
    };
    assert!(matches!(
        backend.rebuild(&collapsed_profile),
        Err(SolidError::InvalidInput { .. })
    ));
}

#[test]
fn native_rebuild_rejects_case_a_zero_rounded_world_area() {
    let backend = OcctBackend::default();
    let recipe = SolidRecipe::Extrusion {
        profile: PlanarProfile {
            origin_m: [1.0e20, 1.0e20, 0.0],
            x_axis: [1.0, 0.0, 0.0],
            y_axis: [0.0, 1.0, 0.0],
            outer: vec![[0.0, 0.0], [65_536.0, 65_537.0], [131_072.0, 131_072.0]],
            holes: vec![],
        },
        direction_m: [0.0, 0.0, 1.0],
    };

    assert!(matches!(
        backend.rebuild(&recipe),
        Err(SolidError::InvalidInput { .. })
    ));
}

#[test]
fn native_rebuild_rejects_case_b_lost_rounded_extrusion_thickness() {
    let backend = OcctBackend::default();
    let q = std::f64::consts::FRAC_1_SQRT_2;
    let recipe = SolidRecipe::Extrusion {
        profile: PlanarProfile {
            origin_m: [1.0e20, 1.0e20, 0.0],
            x_axis: [q, q, 0.0],
            y_axis: [0.0, 0.0, 1.0],
            outer: vec![[0.0, 0.0], [65_536.0, 0.0], [65_536.0, 1.0], [0.0, 1.0]],
            holes: vec![],
        },
        direction_m: [32_768.0, 32_769.0, 0.0],
    };

    assert!(matches!(
        backend.rebuild(&recipe),
        Err(SolidError::InvalidInput { .. })
    ));
}

#[test]
fn curved_boolean_difference_rebuilds_recipes_and_preserves_unrelated_handles() {
    let backend = OcctBackend::default();
    let base_recipe = box_recipe([0.0, 0.0, 0.0], [4.0, 3.0, 2.0]);
    let tool_recipe = SolidRecipe::Cylinder {
        base_m: [2.0, 1.5, -1.0],
        axis: [0.0, 0.0, 1.0],
        radius_m: 0.5,
        height_m: 4.0,
    };
    let base_recipe_before = base_recipe.clone();
    let tool_recipe_before = tool_recipe.clone();
    let base = backend.rebuild(&base_recipe).unwrap();
    let tool = backend.rebuild(&tool_recipe).unwrap();
    let base_before = backend.observe(&base).unwrap();
    let tool_before = backend.observe(&tool).unwrap();

    // The cut below is rebuilt from recipe clones. These observations cover
    // recipe values and the separate base/tool handles, not mutation behavior
    // for exact operands passed directly into a kernel cut.
    // The through-cut removes pi*(0.5^2)*2 = pi/2 m^3 from the 24 m^3 box.
    let difference = SolidRecipe::Difference {
        base: Box::new(base_recipe.clone()),
        tool: Box::new(tool_recipe.clone()),
    };
    let cut = backend.rebuild(&difference).unwrap();
    let cut_observation = backend.observe(&cut).unwrap();
    assert_nonempty_result(
        &cut_observation,
        1,
        24.0 - std::f64::consts::PI / 2.0,
        [0.0, 0.0, 0.0],
        [4.0, 3.0, 2.0],
    );

    assert_eq!(base_recipe, base_recipe_before);
    assert_eq!(tool_recipe, tool_recipe_before);
    assert_same_observation(&base_before, &backend.observe(&base).unwrap());
    assert_same_observation(&tool_before, &backend.observe(&tool).unwrap());
}

#[test]
fn boolean_difference_reports_disconnected_and_empty_topology() {
    let backend = OcctBackend::default();
    let base = box_recipe([0.0, 0.0, 0.0], [4.0, 3.0, 2.0]);

    // Removing a full-height x-slab leaves widths 1 m and 2 m: volumes 6+12,
    // with two solids and the same overall bounds as the original box.
    let disconnected = SolidRecipe::Difference {
        base: Box::new(base.clone()),
        tool: Box::new(box_recipe([1.0, -1.0, -1.0], [1.0, 5.0, 4.0])),
    };
    let disconnected_shape = backend.rebuild(&disconnected).unwrap();
    let disconnected_observation = backend.observe(&disconnected_shape).unwrap();
    assert_nonempty_result(
        &disconnected_observation,
        2,
        18.0,
        [0.0, 0.0, 0.0],
        [4.0, 3.0, 2.0],
    );

    let fully_covered = SolidRecipe::Difference {
        base: Box::new(base),
        tool: Box::new(box_recipe([-1.0, -1.0, -1.0], [6.0, 5.0, 4.0])),
    };
    let empty_shape = backend.rebuild(&fully_covered).unwrap();
    let empty_observation = backend.observe(&empty_shape).unwrap();
    assert!(empty_observation.is_empty);
    assert_eq!(empty_observation.solid_count, 0);
    assert_eq!(empty_observation.volume_m3, 0.0);
    assert!(empty_observation.bounds_m.is_none());
}

#[test]
fn disjoint_boolean_tool_leaves_base_measurements_unchanged() {
    let backend = OcctBackend::default();
    let base = box_recipe([0.0, 0.0, 0.0], [4.0, 3.0, 2.0]);
    let disjoint = SolidRecipe::Difference {
        base: Box::new(base),
        tool: Box::new(box_recipe([5.0, 0.0, 0.0], [1.0, 1.0, 1.0])),
    };
    let shape = backend.rebuild(&disjoint).unwrap();
    let observation = backend.observe(&shape).unwrap();
    assert_nonempty_result(&observation, 1, 24.0, [0.0, 0.0, 0.0], [4.0, 3.0, 2.0]);
}

#[test]
fn coarse_and_fine_tessellations_are_valid_derivatives_not_volume_authority() {
    let backend = OcctBackend::default();
    let recipe = SolidRecipe::Sphere {
        center_m: [0.0, 0.0, 0.0],
        radius_m: 1.0,
    };
    let shape = backend.rebuild(&recipe).unwrap();
    let before = backend.observe(&shape).unwrap();

    let coarse_options = TessellationOptions {
        linear_deflection_m: 0.1,
        angular_deflection_rad: 0.5,
        ..TessellationOptions::default()
    };
    let fine_options = TessellationOptions {
        linear_deflection_m: 0.01,
        angular_deflection_rad: 0.1,
        ..TessellationOptions::default()
    };
    let coarse = backend.tessellate(&shape, coarse_options).unwrap();
    let fine = backend.tessellate(&shape, fine_options).unwrap();
    assert_mesh_is_bounded_and_finite(&coarse);
    assert_mesh_is_bounded_and_finite(&fine);

    // Do not derive or compare analytic volume from either approximate mesh.
    // Tessellation must leave the exact BRep observation unchanged.
    assert_same_observation(&before, &backend.observe(&shape).unwrap());
}

#[test]
fn nested_boolean_differences_preserve_empty_base_and_tool_identities() {
    let backend = OcctBackend::default();
    let source_box = box_recipe([0.0, 0.0, 0.0], [4.0, 3.0, 2.0]);
    let covering_box = box_recipe([-1.0, -1.0, -1.0], [6.0, 5.0, 4.0]);

    // Build a genuine empty BRep as a nested recipe, then use it as the base
    // of another cut. Empty minus any valid solid remains empty.
    let empty_recipe = SolidRecipe::Difference {
        base: Box::new(source_box.clone()),
        tool: Box::new(covering_box),
    };
    let nested_empty_base = SolidRecipe::Difference {
        base: Box::new(empty_recipe.clone()),
        tool: Box::new(box_recipe([0.0, 0.0, 0.0], [1.0, 1.0, 1.0])),
    };
    let nested_empty_shape = backend.rebuild(&nested_empty_base).unwrap();
    let nested_empty = backend.observe(&nested_empty_shape).unwrap();
    assert!(nested_empty.is_empty);
    assert_eq!(nested_empty.solid_count, 0);
    assert_eq!(nested_empty.volume_m3, 0.0);
    assert!(nested_empty.bounds_m.is_none());

    // A nested empty tool is the identity for subtraction. The result matches
    // the base, while an independently observed base remains unchanged.
    let base = backend.rebuild(&source_box).unwrap();
    let base_before = backend.observe(&base).unwrap();
    let empty_tool_difference = SolidRecipe::Difference {
        base: Box::new(source_box.clone()),
        tool: Box::new(empty_recipe.clone()),
    };
    let identity_shape = backend.rebuild(&empty_tool_difference).unwrap();
    let identity = backend.observe(&identity_shape).unwrap();
    assert_nonempty_result(&identity, 1, 24.0, [0.0, 0.0, 0.0], [4.0, 3.0, 2.0]);
    assert_same_observation(&base_before, &identity);
    assert_same_observation(&base_before, &backend.observe(&base).unwrap());
}

#[test]
fn tilted_plane_l_profile_extrusion_matches_world_volume_and_bounds() {
    let backend = OcctBackend::default();
    let recipe = SolidRecipe::Extrusion {
        profile: PlanarProfile {
            origin_m: [10.0, 0.0, 5.0],
            x_axis: [0.0, 1.0, 0.0],
            y_axis: [0.0, 0.0, 1.0],
            outer: vec![
                [0.0, 0.0],
                [3.0, 0.0],
                [3.0, 1.0],
                [1.0, 1.0],
                [1.0, 2.0],
                [0.0, 2.0],
            ],
            holes: vec![],
        },
        direction_m: [2.0, 0.0, 0.0],
    };
    let shape = backend.rebuild(&recipe).unwrap();
    let observation = backend.observe(&shape).unwrap();
    assert_nonempty_result(&observation, 1, 8.0, [10.0, 0.0, 5.0], [12.0, 3.0, 7.0]);
}
