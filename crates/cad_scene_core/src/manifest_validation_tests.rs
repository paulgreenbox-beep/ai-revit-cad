use super::*;

fn fixture() -> BuiltScene {
    let uuid = "00000000-0000-0000-0000-000000000001".to_owned();
    let object = SceneObject::new(1, "fixture", Mesh::cuboid(Vec3::new(2.0, 2.0, 2.0)));
    let bounds = object.world_bounds().unwrap();
    let binding = SceneSourceBinding {
        object_id: 1,
        source: SourceIdentity::Bim { element_id: ElementId::new(1) },
        related_sources: Vec::new(),
        document_uuid: uuid.clone(),
        document_revision: 3,
        source_operation_id: None,
        source_fingerprint: "fnv1a64:123456789abcdef0".into(),
        mesh_fingerprint: checked_mesh_fingerprint(&object).unwrap(),
        triangle_count: object.mesh.triangles().len() as u64,
        world_bounds: bounds,
        visible: true,
        sections: BTreeSet::new(),
        role: SceneObjectRole::ModelGeometry,
        clash: ClashInclusion::Included,
    };
    let mut scene = Scene::new();
    scene.insert(object);
    let mut manifest = SceneManifest {
        schema_version: 1,
        document_uuid: uuid,
        document_revision: 3,
        coordinate_system: "metre_right_handed_xyz_z_up".into(),
        objects: BTreeMap::from([(1, binding)]),
        building_bounds: None,
        overall_bounds: Some(bounds),
        section_bounds: BTreeMap::new(),
        foundation_bounds: BTreeMap::new(),
        issues: Vec::new(),
        scene_fingerprint: String::new(),
    };
    manifest.scene_fingerprint = compute_scene_fingerprint(&scene, &manifest).unwrap();
    BuiltScene { scene, manifest }
}

fn refresh_digest(built: &mut BuiltScene) {
    built.manifest.scene_fingerprint =
        compute_scene_fingerprint(&built.scene, &built.manifest).unwrap();
}

#[test]
fn recomputed_scene_digest_does_not_hide_binding_inconsistencies() {
    let mut built = fixture();
    validate_scene_manifest(&built.scene, &built.manifest).unwrap();
    built.manifest.objects.get_mut(&1).unwrap().triangle_count += 1;
    refresh_digest(&mut built);
    assert_eq!(validate_scene_manifest(&built.scene, &built.manifest).unwrap_err().code,
        "manifest_triangle_count");

    let mut built = fixture();
    built.manifest.objects.get_mut(&1).unwrap().document_revision += 1;
    refresh_digest(&mut built);
    assert_eq!(validate_scene_manifest(&built.scene, &built.manifest).unwrap_err().code,
        "manifest_source_revision");

    let mut built = fixture();
    built.manifest.objects.get_mut(&1).unwrap().visible = false;
    refresh_digest(&mut built);
    assert_eq!(validate_scene_manifest(&built.scene, &built.manifest).unwrap_err().code,
        "manifest_visibility");

    let mut built = fixture();
    built.manifest.objects.get_mut(&1).unwrap().source =
        SourceIdentity::Bim { element_id: ElementId::new(2) };
    refresh_digest(&mut built);
    assert_eq!(validate_scene_manifest(&built.scene, &built.manifest).unwrap_err().code,
        "manifest_object_identity");
}

#[test]
fn recomputed_scene_digest_does_not_hide_changed_mesh_with_same_bounds() {
    let mut built = fixture();
    let object = built.scene.get_mut(1).unwrap();
    let original_bounds = object.world_bounds().unwrap();
    let mut triangles = object.mesh.triangles().to_vec();
    triangles[0].vertices[0].x -= 0.001;
    object.mesh = Mesh::new(triangles);
    assert_eq!(object.world_bounds(), Some(original_bounds));
    refresh_digest(&mut built);
    assert_eq!(validate_scene_manifest(&built.scene, &built.manifest).unwrap_err().code,
        "manifest_mesh_fingerprint");
}
