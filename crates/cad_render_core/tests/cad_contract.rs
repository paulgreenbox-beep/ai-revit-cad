use cad_render_core::{fit_cad_camera, render, render_cad, CadAlphaMode, CadEdgeMode,
    CadProjection, CadStyle, CadViewPreset, RenderError, RenderOptions, CAD_PIXEL_EDGE,
    CAD_PIXEL_MIXED_OWNERSHIP};
use viewer_core::{Aabb, Camera, Mesh, Scene, SceneObject, Triangle, Vec3};

fn camera() -> Camera {
    Camera { position: Vec3::ZERO, target: Vec3::Z, up: Vec3::Y,
        near: 0.1, far: 20.0, vertical_fov_degrees: 90.0, ..Camera::default() }
}
fn options() -> RenderOptions { RenderOptions { width: 32, height: 32, ..RenderOptions::default() } }
fn square() -> Scene {
    let (a,b,c,d) = (Vec3::new(-0.95,-0.95,2.0), Vec3::new(0.95,-0.95,2.0),
        Vec3::new(0.95,0.95,2.0), Vec3::new(-0.95,0.95,2.0));
    let mut s=Scene::new();
    s.insert(SceneObject::new(7,"plate",Mesh::new(vec![Triangle::new(1,a,b,c),Triangle::new(2,a,c,d)])));
    s
}
#[test]
fn coplanar_weld_removes_diagonal_and_does_not_change_centre_geometry() {
    let scene=square(); let opt=options(); let cam=camera();
    let base=render(&scene,&cam,&opt).unwrap();
    let frame=render_cad(&scene,&cam,&opt,&CadStyle::default()).unwrap();
    assert_eq!(frame.edge_candidates,4);
    assert_eq!(frame.image.object_ids,base.object_ids);
    assert_eq!(frame.image.depth,base.depth);
    assert!(frame.pixel_flags.iter().any(|f| f & CAD_PIXEL_EDGE != 0));
}
#[test]
fn aa_keeps_independent_centre_ids_and_charges_both_passes() {
    let scene=square(); let opt=options(); let cam=camera();
    let base=render(&scene,&cam,&opt).unwrap();
    let style=CadStyle { aa_grid:2, edge_mode:CadEdgeMode::Off, ..CadStyle::default() };
    let frame=render_cad(&scene,&cam,&opt,&style).unwrap();
    assert_eq!(frame.image.object_ids,base.object_ids);
    assert_eq!(frame.image.depth,base.depth);
    assert!(frame.aggregate_pixel_tests > base.stats.pixel_tests);
    assert!(frame.pixel_flags.iter().any(|f| f & CAD_PIXEL_MIXED_OWNERSHIP != 0));
    let mut limited=opt.clone(); limited.limits.max_pixel_tests=base.stats.pixel_tests;
    assert!(matches!(render_cad(&scene,&cam,&limited,&style),Err(RenderError::LimitExceeded { .. })));
}
#[test]
fn unsupported_features_fail_explicitly_including_zero_alpha() {
    let mut scene=square(); scene.get_mut(7).unwrap().color[3]=0.0;
    assert!(matches!(render_cad(&scene,&camera(),&options(),&CadStyle::default()),Err(RenderError::Unsupported(_))));
    let style=CadStyle { alpha_mode:CadAlphaMode::BoundedLayers { max_layers_per_sample: 0 }, ..CadStyle::default() };
    assert!(matches!(render_cad(&Scene::new(),&camera(),&options(),&style),Err(RenderError::InvalidOptions(_))));
    let style=CadStyle { labels_requested:true, ..CadStyle::default() };
    assert!(matches!(render_cad(&Scene::new(),&camera(),&options(),&style),Err(RenderError::Unsupported(_))));
}
#[test]
fn orthographic_presets_fit_every_corner_and_have_real_span() {
    let bounds=Aabb::new(Vec3::new(-3.0,-2.0,98.0),Vec3::new(5.0,4.0,103.0));
    for preset in [CadViewPreset::Front,CadViewPreset::Side,CadViewPreset::Plan,CadViewPreset::Isometric] {
        let fit=fit_cad_camera(bounds,preset,800,300,1.1).unwrap();
        let forward=(fit.camera.target-fit.camera.position).normalized();
        let right=forward.cross(fit.camera.up).normalized(); let up=right.cross(forward).normalized();
        for x in [bounds.min.x,bounds.max.x] { for y in [bounds.min.y,bounds.max.y] { for z in [bounds.min.z,bounds.max.z] {
            let d=Vec3::new(x,y,z)-fit.camera.position;
            assert!(d.dot(right).abs() <= fit.vertical_span_m*0.5*800.0/300.0+1e-9);
            assert!(d.dot(up).abs() <= fit.vertical_span_m*0.5+1e-9);
            assert!(d.dot(forward) >= fit.camera.near && d.dot(forward) <= fit.camera.far);
        }}}
        let style=CadStyle { projection:CadProjection::Orthographic { vertical_span_m:fit.vertical_span_m }, ..CadStyle::default() };
        let frame=render_cad(&Scene::new(),&fit.camera,&options(),&style).unwrap();
        assert_eq!(frame.image.stats.projection,"orthographic");
    }
}

#[test]
fn rear_feature_edges_do_not_show_through_nearer_opaque_face() {
    let mut both=square();
    let (a,b,c,d) = (Vec3::new(-0.95,-0.95,4.0),Vec3::new(0.95,-0.95,4.0),
        Vec3::new(0.95,0.95,4.0),Vec3::new(-0.95,0.95,4.0));
    both.insert(SceneObject::new(11,"behind",Mesh::new(vec![Triangle::new(3,a,b,c),Triangle::new(4,a,c,d)])));
    let front=render_cad(&square(),&camera(),&options(),&CadStyle::default()).unwrap();
    let with_back=render_cad(&both,&camera(),&options(),&CadStyle::default()).unwrap();
    assert_eq!(with_back.edge_candidates,8);
    assert_eq!(front.image.rgba,with_back.image.rgba);
    assert_eq!(front.image.object_ids,with_back.image.object_ids);
    assert_eq!(front.pixel_flags,with_back.pixel_flags);
}

#[test]
fn centre_only_triangle_marks_disagreement_with_aa_samples() {
    let p=|x:f64,y:f64| Vec3::new(-(x/16.0-1.0)*2.0,(1.0-y/16.0)*2.0,2.0);
    let mut scene=Scene::new();
    scene.insert(SceneObject::new(47,"tiny",Mesh::new(vec![Triangle::new(0,
        p(16.35,16.35),p(16.65,16.35),p(16.5,16.7))])));
    let style=CadStyle { aa_grid:2, edge_mode:CadEdgeMode::Off, ..CadStyle::default() };
    let frame=render_cad(&scene,&camera(),&options(),&style).unwrap();
    let i=16*32+16;
    assert_eq!(frame.image.object_ids[i],47);
    assert_ne!(frame.pixel_flags[i] & CAD_PIXEL_MIXED_OWNERSHIP,0);
    assert_eq!(&frame.image.rgba[i*4..i*4+4],&options().background);
}
