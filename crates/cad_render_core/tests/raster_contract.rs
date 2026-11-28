use cad_render_core::{
    HARD_MAX_PIXEL_TESTS, RenderError, RenderOptions, RenderStats, RenderedImage, render,
    render_orthographic,
};
use viewer_core::{Camera, Mesh, Quat, Scene, SceneObject, Triangle, Vec3};

fn camera() -> Camera {
    Camera {
        position: Vec3::ZERO,
        target: Vec3::Z,
        pivot: Vec3::ZERO,
        up: Vec3::Y,
        vertical_fov_degrees: 90.0,
        near: 1.0,
        far: 100.0,
        ..Camera::default()
    }
}

fn options() -> RenderOptions {
    RenderOptions {
        width: 10,
        height: 10,
        ..RenderOptions::default()
    }
}

fn object(id: u64, vertices: [Vec3; 3]) -> SceneObject {
    SceneObject::new(
        id,
        format!("source-{id}"),
        Mesh::new(vec![Triangle::new(
            0,
            vertices[0],
            vertices[1],
            vertices[2],
        )]),
    )
}

// Camera forward is +Z and its right basis is -X.
fn camera_point(x: f64, y: f64, z: f64) -> Vec3 {
    Vec3::new(-x, y, z)
}

fn screen_triangle(depths: [f64; 3], perspective: bool) -> [Vec3; 3] {
    let screen = [(1.5, 1.5), (9.5, 1.5), (5.5, 9.5)];
    std::array::from_fn(|i| {
        let (x, y) = screen[i];
        let scale = if perspective { depths[i] } else { 1.0 };
        camera_point((x / 5.0 - 1.0) * scale, (1.0 - y / 5.0) * scale, depths[i])
    })
}

fn covered(image: &RenderedImage) -> usize {
    image.object_ids.iter().filter(|id| **id != 0).count()
}

#[test]
fn empty_scene_has_background_ids_infinite_depth_and_valid_png() {
    let mut options = options();
    options.background = [3, 5, 7, 11];
    let image = render(&Scene::new(), &camera(), &options).unwrap();
    assert_eq!(image.rgba, [3, 5, 7, 11].repeat(100));
    assert!(image.object_ids.iter().all(|id| *id == 0));
    assert!(image.depth.iter().all(|z| *z == f64::INFINITY));
    assert_eq!(image.stats.depth_min, None);
    assert_eq!(image.stats.depth_max, None);
    assert_eq!(image.stats.projection, "perspective");
    assert_eq!(image.stats.orthographic_vertical_span_m, None);
    assert_eq!(&image.png[..8], b"\x89PNG\r\n\x1a\n");
    let decoder = png::Decoder::new(std::io::Cursor::new(&image.png));
    let mut reader = decoder.read_info().unwrap();
    let mut decoded = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut decoded).unwrap();
    assert_eq!(&decoded[..info.buffer_size()], image.rgba.as_slice());
    let stats = serde_json::to_value(&image.stats).unwrap();
    assert!(stats["depth_min"].is_null());
}

#[test]
fn perspective_depth_uses_reciprocal_interpolation_and_correct_occluder() {
    let mut scene = Scene::new();
    scene.insert(object(17, screen_triangle([2.0, 4.0, 8.0], true)));
    scene.insert(object(29, screen_triangle([4.5; 3], true)));
    let image = render(&scene, &camera(), &options()).unwrap();
    // At pixel center (5.5,5.5), barycentrics are (1/4,1/4,1/2).
    // 1/(1/8+1/16+1/16) = 4, whereas affine interpolation gives 5.5.
    let index = 5 * 10 + 5;
    assert_eq!(image.object_ids[index], 17);
    assert!((image.depth[index] - 4.0).abs() < 1.0e-10);
    assert!(image.stats.visible_ids.contains(&17));
    assert!(image.stats.visible_ids.contains(&29));
    assert_eq!(image.stats.non_background_pixels as usize, covered(&image));
}

#[test]
fn orthographic_depth_is_affine_and_selects_the_other_occluder() {
    let mut scene = Scene::new();
    scene.insert(object(17, screen_triangle([2.0, 4.0, 8.0], false)));
    let slanted = render_orthographic(&scene, &camera(), 2.0, &options()).unwrap();
    assert_eq!(slanted.stats.projection, "orthographic");
    assert_eq!(slanted.stats.orthographic_vertical_span_m, Some(2.0));
    let index = 5 * 10 + 5;
    assert!((slanted.depth[index] - 5.5).abs() < 1.0e-10);
    scene.insert(object(29, screen_triangle([4.5; 3], false)));
    let image = render_orthographic(&scene, &camera(), 2.0, &options()).unwrap();
    assert_eq!(image.object_ids[index], 29);
    assert!((image.depth[index] - 4.5).abs() < 1.0e-10);
}

#[test]
fn near_crossing_matches_an_explicitly_clipped_quad() {
    let a = camera_point(-0.6, -0.6, 0.5);
    let b = camera_point(0.6, -0.6, 2.0);
    let c = camera_point(0.0, 0.6, 2.0);
    let mut scene = Scene::new();
    scene.insert(object(43, [a, b, c]));
    let actual = render(&scene, &camera(), &options()).unwrap();
    assert_eq!(actual.stats.clipped_triangles, 1);
    assert!(
        covered(&actual) > 0,
        "crossing triangle must not be dropped"
    );
    assert!(
        actual
            .depth
            .iter()
            .filter(|z| z.is_finite())
            .all(|z| *z >= 1.0)
    );
    let ca = a * (2.0 / 3.0) + c * (1.0 / 3.0);
    let ab = a * (2.0 / 3.0) + b * (1.0 / 3.0);
    let mut expected_scene = Scene::new();
    expected_scene.insert(SceneObject::new(
        43,
        "clipped",
        Mesh::new(vec![
            Triangle::new(0, ca, ab, b),
            Triangle::new(1, ca, b, c),
        ]),
    ));
    let expected = render(&expected_scene, &camera(), &options()).unwrap();
    assert_eq!(actual.object_ids, expected.object_ids);
    for (&actual, &expected) in actual.depth.iter().zip(&expected.depth) {
        assert!(actual == expected || (actual - expected).abs() < 1.0e-10);
    }
}

#[test]
fn crossing_the_eye_plane_retains_visible_geometry_and_clamps_all_sides() {
    let mut scene = Scene::new();
    scene.insert(object(
        71,
        [
            camera_point(-0.5, -0.5, -1.0),
            camera_point(2.0, -0.5, 4.0),
            camera_point(0.0, 2.0, 4.0),
        ],
    ));
    let image = render(&scene, &camera(), &options()).unwrap();
    assert!(covered(&image) > 0);
    assert_eq!(image.stats.clipped_triangles, 1);
    assert!(
        image
            .depth
            .iter()
            .filter(|z| z.is_finite())
            .all(|z| (1.0..=100.0).contains(z))
    );
}

#[test]
fn side_clipping_handles_a_triangle_that_covers_the_whole_viewport() {
    let mut scene = Scene::new();
    scene.insert(object(
        89,
        [
            camera_point(-100.0, -100.0, 2.0),
            camera_point(100.0, -100.0, 2.0),
            camera_point(0.0, 100.0, 2.0),
        ],
    ));
    let image = render(&scene, &camera(), &options()).unwrap();
    assert_eq!(covered(&image), 100);
    assert!(image.object_ids.iter().all(|id| *id == 89));
    assert_eq!(image.stats.clipped_triangles, 1);
    assert!(image.stats.pixel_tests <= 400);
}

#[test]
fn far_and_near_rejections_produce_no_false_coverage() {
    let mut scene = Scene::new();
    scene.insert(object(1, screen_triangle([0.5; 3], true)));
    scene.insert(object(2, screen_triangle([101.0; 3], true)));
    let image = render(&scene, &camera(), &options()).unwrap();
    assert_eq!(covered(&image), 0);
    assert_eq!(image.stats.clipped_triangles, 2);
    assert_eq!(
        image.stats.skipped_geometry["frustum_rejected_triangles"],
        2
    );
}

#[test]
fn stable_scene_registry_depth_ties_are_independent_of_insert_order() {
    let make = |first, second| {
        let mut scene = Scene::new();
        scene.insert(object(first, screen_triangle([3.0; 3], true)));
        scene.insert(object(second, screen_triangle([3.0; 3], true)));
        render(&scene, &camera(), &options()).unwrap()
    };
    let a = make(900, 7);
    let b = make(7, 900);
    assert_eq!(a, b);
    assert!(a.object_ids.iter().all(|id| *id == 0 || *id == 7));
    assert_eq!(a.stats.visible_ids.into_iter().collect::<Vec<_>>(), vec![7]);
}

#[test]
fn visible_ids_json_preserves_large_source_ids_as_canonical_decimal_strings() {
    let mut scene = Scene::new();
    let large_id = 9_007_199_254_740_993_u64;
    scene.insert(object(large_id, screen_triangle([2.0; 3], true)));
    let image = render(&scene, &camera(), &options()).unwrap();
    let value = serde_json::to_value(&image.stats).unwrap();
    assert_eq!(
        value["visible_ids"],
        serde_json::json!(["9007199254740993"])
    );
    let decoded: RenderStats = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(decoded, image.stats);
    for invalid in [
        serde_json::json!(["09007199254740993"]),
        serde_json::json!(["9007199254740993", "9007199254740993"]),
        serde_json::json!(["+1"]),
        serde_json::json!([" 1"]),
        serde_json::json!(["0"]),
        serde_json::json!([1]),
        serde_json::json!(["18446744073709551616"]),
    ] {
        let mut changed = value.clone();
        changed["visible_ids"] = invalid;
        assert!(serde_json::from_value::<RenderStats>(changed).is_err());
    }
}

#[test]
fn far_crossing_matches_an_explicitly_clipped_quad_in_both_projections() {
    for perspective in [true, false] {
        let vertices = screen_triangle([120.0, 80.0, 80.0], perspective);
        let [a, b, c] = vertices;
        let ca = a * 0.5 + c * 0.5;
        let ab = a * 0.5 + b * 0.5;
        let mut scene = Scene::new();
        scene.insert(object(53, vertices));
        let mut clipped = Scene::new();
        clipped.insert(SceneObject::new(
            53,
            "far-clipped",
            Mesh::new(vec![
                Triangle::new(0, ca, ab, b),
                Triangle::new(1, ca, b, c),
            ]),
        ));
        let render_view = |scene: &Scene| {
            if perspective {
                render(scene, &camera(), &options()).unwrap()
            } else {
                render_orthographic(scene, &camera(), 2.0, &options()).unwrap()
            }
        };
        let actual = render_view(&scene);
        let expected = render_view(&clipped);
        assert!(covered(&actual) > 0);
        assert_eq!(actual.stats.clipped_triangles, 1);
        assert_eq!(actual.object_ids, expected.object_ids);
        for (&actual, &expected) in actual.depth.iter().zip(&expected.depth) {
            assert!(actual == expected || (actual - expected).abs() < 1.0e-9);
        }
    }
}

#[test]
fn visibility_is_scene_owned_and_does_not_change_for_selected_hidden_objects() {
    let mut scene = Scene::new();
    let mut hidden = object(3, screen_triangle([2.0; 3], true));
    hidden.visible = false;
    scene.insert(hidden);
    scene.insert(object(4, screen_triangle([3.0; 3], true)));
    let mut options = options();
    options.selected_ids.insert(3);
    let image = render(&scene, &camera(), &options).unwrap();
    assert_eq!(image.object_ids[55], 4);
    assert_eq!(image.stats.total_objects, 2);
    assert_eq!(image.stats.visible_objects, 1);
    assert_eq!(image.stats.skipped_objects, 1);
    assert_eq!(image.stats.input_triangles, 2);
    assert_eq!(image.stats.skipped_geometry["hidden_objects"], 1);
}

#[test]
fn highlight_overrides_selection_and_zero_alpha_is_explicitly_opaque() {
    let mut scene = Scene::new();
    let mut surface = object(5, screen_triangle([2.0; 3], true));
    surface.color = [0.0, 1.0, 0.0, 0.0];
    surface.selected = true;
    surface.highlighted = true;
    scene.insert(surface);
    let mut options = options();
    options.highlighted_colors.insert(5, [1.0, 0.0, 0.0, 0.0]);
    let image = render(&scene, &camera(), &options).unwrap();
    assert_eq!(image.object_ids[55], 5);
    let pixel = &image.rgba[55 * 4..55 * 4 + 4];
    assert!(pixel[0] > 0);
    assert_eq!(&pixel[1..], &[0, 0, 255]);
    assert!(
        image
            .stats
            .limitations
            .iter()
            .any(|text| text.contains("alpha, including zero"))
    );
}

#[test]
fn transform_changes_world_placement_before_projection() {
    let mut scene = Scene::new();
    let mut surface = object(8, screen_triangle([2.0; 3], true));
    surface.transform.translation = Vec3::new(200.0, 0.0, 0.0);
    scene.insert(surface);
    let image = render(&scene, &camera(), &options()).unwrap();
    assert_eq!(covered(&image), 0);
    assert_eq!(image.stats.clipped_triangles, 1);
}

#[test]
fn work_budget_fails_instead_of_returning_partial_pixels() {
    let mut scene = Scene::new();
    scene.insert(object(8, screen_triangle([2.0; 3], true)));
    let mut options = options();
    options.limits.max_pixel_tests = 1;
    assert!(matches!(render(&scene, &camera(), &options),
        Err(RenderError::LimitExceeded { resource, .. }) if resource == "pixel_tests"));
    options.limits.max_pixel_tests = HARD_MAX_PIXEL_TESTS + 1;
    assert!(matches!(
        render(&scene, &camera(), &options),
        Err(RenderError::InvalidOptions(_))
    ));
}

#[test]
fn hard_limits_include_hidden_input_and_reject_dimensions_without_allocation() {
    let mut scene = Scene::new();
    for id in [1, 2] {
        let mut surface = object(id, screen_triangle([2.0; 3], true));
        surface.visible = false;
        scene.insert(surface);
    }
    let mut options = options();
    options.limits.max_input_triangles = 1;
    assert!(matches!(render(&scene, &camera(), &options),
        Err(RenderError::LimitExceeded { resource, .. }) if resource == "input_triangles"));
    options.limits.max_input_triangles = 2;
    options.limits.max_objects = 1;
    assert!(matches!(render(&scene, &camera(), &options),
        Err(RenderError::LimitExceeded { resource, .. }) if resource == "objects"));
    options.width = 4097;
    assert!(matches!(
        render(&scene, &camera(), &options),
        Err(RenderError::LimitExceeded { .. })
    ));
    options.width = 0;
    assert!(matches!(
        render(&scene, &camera(), &options),
        Err(RenderError::InvalidOptions(_))
    ));
}

#[test]
fn zero_and_mutated_source_ids_are_rejected() {
    let mut scene = Scene::new();
    scene.insert(object(0, screen_triangle([2.0; 3], true)));
    assert!(matches!(
        render(&scene, &camera(), &options()),
        Err(RenderError::InvalidScene(_))
    ));
    let mut scene = Scene::new();
    scene.insert(object(1, screen_triangle([2.0; 3], true)));
    scene.get_mut(1).unwrap().object_id = 2;
    assert!(matches!(
        render(&scene, &camera(), &options()),
        Err(RenderError::InvalidScene(_))
    ));
}

#[test]
fn nonfinite_colors_geometry_camera_and_rotation_fail_closed() {
    let mut scene = Scene::new();
    scene.insert(object(1, screen_triangle([2.0; 3], true)));
    scene.get_mut(1).unwrap().color[0] = f32::NAN;
    assert!(matches!(
        render(&scene, &camera(), &options()),
        Err(RenderError::InvalidScene(_))
    ));
    scene.get_mut(1).unwrap().color[0] = 0.5;
    scene.get_mut(1).unwrap().transform.rotation = Quat {
        w: f64::NAN,
        x: 0.0,
        y: 0.0,
        z: 0.0,
    };
    assert!(matches!(
        render(&scene, &camera(), &options()),
        Err(RenderError::InvalidScene(_))
    ));
    let mut invalid_camera = camera();
    invalid_camera.near = f64::NAN;
    assert!(matches!(
        render(&Scene::new(), &invalid_camera, &options()),
        Err(RenderError::InvalidCamera(_))
    ));
    let mut scene = Scene::new();
    scene.insert(object(
        2,
        [Vec3::new(f64::NAN, 0.0, 1.0), Vec3::ZERO, Vec3::Y],
    ));
    assert!(matches!(
        render(&scene, &camera(), &options()),
        Err(RenderError::InvalidScene(_))
    ));
}

#[test]
fn degenerate_triangles_are_reported_and_unknown_option_ids_rejected() {
    let mut scene = Scene::new();
    scene.insert(object(1, [Vec3::new(0.0, 0.0, 2.0); 3]));
    let image = render(&scene, &camera(), &options()).unwrap();
    assert_eq!(covered(&image), 0);
    assert_eq!(image.stats.degenerate_triangles, 1);
    assert_eq!(
        image.stats.skipped_geometry["degenerate_world_triangles"],
        1
    );
    let mut options = options();
    options.selected_ids.insert(900);
    assert!(matches!(
        render(&scene, &camera(), &options),
        Err(RenderError::InvalidOptions(_))
    ));
    assert!(render_orthographic(&scene, &camera(), f64::INFINITY, &options).is_err());
    assert!(render_orthographic(&scene, &camera(), 0.0, &options).is_err());
}
