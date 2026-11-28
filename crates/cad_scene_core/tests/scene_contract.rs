use std::collections::{BTreeMap, BTreeSet};

use ai_revit_core::{
    BUILTIN_WALL_CLASS_ID, Command, Document, ElementKind, GeoFoundationCommand, OpeningSpec,
    Point2, StructuralConfiguratorCommand, WallSpec, geo_foundation_demo_commands,
};
use ai_revit_geometry::GeometryCache;
use cad_scene_core::{
    ClashInclusion, FitTarget, FoundationOrigin, GeoSourceKind, SceneBuildOptions, SceneLimits,
    SceneObjectRole, SourceIdentity, StructuralSourceKind, build_document_scene, build_scene,
    fit_camera,
};
use viewer_core::{ObjectId, Viewport};

fn commit_commands(
    document: &mut Document,
    command_id: &str,
    commands: impl IntoIterator<Item = Command>,
) -> ai_revit_core::CommitReceipt {
    let mut transaction = document.begin_transaction(command_id, document.revision());
    for command in commands {
        transaction.push(command);
    }
    document
        .commit(transaction)
        .expect("fixture transaction commits")
}

fn demo_document() -> Document {
    let mut document = Document::new("CAD Scene Core contract fixture").unwrap();
    commit_commands(
        &mut document,
        "scene-contract-demo",
        geo_foundation_demo_commands().unwrap(),
    );
    document
}

fn demo_document_with_profile_visuals() -> Document {
    let mut document = demo_document();
    let (mut building, foundation_groups) = {
        let state = document.structural_configurator().current().unwrap();
        (
            state.building.clone(),
            state
                .foundation_groups
                .values()
                .cloned()
                .collect::<Vec<_>>(),
        )
    };
    for profile in &mut building.profiles {
        profile.visualization = Some(structural_configurator::ProfileVisual {
            width_m: 0.2,
            depth_m: 0.3,
            web_thickness_m: 0.01,
            flange_thickness_m: 0.02,
        });
    }
    commit_commands(
        &mut document,
        "scene-contract-profile-visuals",
        [Command::StructuralConfigurator(
            StructuralConfiguratorCommand::UpdateBuildingAndRegenerate {
                building,
                foundation_groups,
            },
        )],
    );
    document
}

fn binding_without_visibility(binding: &cad_scene_core::SceneSourceBinding) -> serde_json::Value {
    let mut value = serde_json::to_value(binding).unwrap();
    value
        .as_object_mut()
        .unwrap()
        .remove("visible")
        .expect("visibility is serialized on each source binding");
    value
}

fn assert_same_object_geometry(
    left: &cad_scene_core::BuiltScene,
    right: &cad_scene_core::BuiltScene,
    object_id: ObjectId,
) {
    let left = left.scene.get(object_id).expect("left scene object exists");
    let right = right
        .scene
        .get(object_id)
        .expect("right scene object exists");
    assert_eq!(left.transform, right.transform);
    assert_eq!(left.mesh.triangles(), right.mesh.triangles());
}

fn wall_command(height_m: f64) -> Command {
    Command::CreateElement {
        name: "Contract wall".into(),
        class_id: BUILTIN_WALL_CLASS_ID.into(),
        kind: ElementKind::Wall(WallSpec {
            start: Point2::new(0.0, 0.0),
            end: Point2::new(6.0, 0.0),
            base_elevation_m: 0.0,
            height_m,
            thickness_m: 0.2,
        }),
        properties: BTreeMap::new(),
    }
}

fn build(
    document: &Document,
    cache: &mut GeometryCache,
    options: &SceneBuildOptions,
) -> cad_scene_core::BuiltScene {
    build_scene(document, cache, options).expect("real source fixture builds")
}

fn structural_bindings(
    built: &cad_scene_core::BuiltScene,
) -> BTreeMap<SourceIdentity, (ObjectId, String)> {
    built
        .manifest
        .objects
        .values()
        .filter_map(|binding| {
            matches!(&binding.source, SourceIdentity::Structural { .. }).then(|| {
                (
                    binding.source.clone(),
                    (binding.object_id, binding.mesh_fingerprint.clone()),
                )
            })
        })
        .collect()
}

#[test]
fn real_three_domain_scene_is_read_only_bound_and_uses_the_authored_z_datum() {
    let document = demo_document();
    let document_before = document.to_json_string().unwrap();
    let mut cache = GeometryCache::new();
    let built = build(&document, &mut cache, &SceneBuildOptions::default());

    assert_eq!(document.to_json_string().unwrap(), document_before);
    assert_eq!(
        built.manifest.document_uuid,
        document.document_uuid.to_string()
    );
    assert_eq!(built.manifest.document_revision, document.revision());
    assert_eq!(
        built.manifest.coordinate_system,
        "metre_right_handed_xyz_z_up"
    );
    assert!(!built.manifest.objects.is_empty());

    let structural = built
        .manifest
        .objects
        .values()
        .find(|binding| {
            matches!(
                &binding.source,
                SourceIdentity::Structural {
                    kind: StructuralSourceKind::Member,
                    ..
                }
            )
        })
        .expect("demo contains a high-namespace structural member");
    assert!(structural.object_id > (1_u64 << 53));
    let manifest_json = serde_json::to_value(&built.manifest).unwrap();
    let object_key = structural.object_id.to_string();
    let structural_json = manifest_json["objects"].get(object_key.as_str()).unwrap();
    assert_eq!(
        structural_json["object_id"].as_str(),
        Some(object_key.as_str()),
        "large object IDs serialize as exact canonical decimal strings"
    );
    let operation_id = structural.source_operation_id.unwrap().to_string();
    assert_eq!(
        structural_json["source_operation_id"].as_str(),
        Some(operation_id.as_str()),
        "operation IDs serialize as canonical decimal strings too"
    );

    let alias = build_document_scene(
        &document,
        &mut GeometryCache::new(),
        &SceneBuildOptions::default(),
    )
    .unwrap();
    assert_eq!(
        alias.manifest.scene_fingerprint,
        built.manifest.scene_fingerprint
    );

    let mut ids = BTreeSet::new();
    for (id, binding) in &built.manifest.objects {
        assert_ne!(*id, 0);
        assert!(ids.insert(*id), "duplicate scene object ID {id}");
        assert_eq!(binding.object_id, *id);
        assert_eq!(binding.document_uuid, document.document_uuid.to_string());
        assert_eq!(binding.document_revision, document.revision());
        assert!(binding.triangle_count > 0);
        assert_eq!(binding.mesh_fingerprint.len(), 64);
        assert!(
            binding
                .mesh_fingerprint
                .chars()
                .all(|ch| ch.is_ascii_hexdigit())
        );
        assert!(!binding.world_bounds.is_empty());
        assert!(binding.world_bounds.min.is_finite());
        assert!(binding.world_bounds.max.is_finite());

        let object = built
            .scene
            .get(*id)
            .expect("every binding has a scene object");
        assert_eq!(object.mesh.triangles().len() as u64, binding.triangle_count);
        assert_eq!(object.visible, binding.visible);
    }
    assert_eq!(
        built.scene.object_ids().count(),
        built.manifest.objects.len()
    );

    let foundation_bounds = built
        .manifest
        .foundation_bounds
        .get("1")
        .expect("demo raft has an authored foundation bound");
    assert!((foundation_bounds.min.z - 99.5).abs() < 1.0e-9);
    assert!((foundation_bounds.max.z - 99.8).abs() < 1.0e-9);
    assert!(
        foundation_bounds.min.z > 0.0,
        "foundation must not be rebased to zero"
    );

    let state = document.structural_configurator().current().unwrap();
    let group = state
        .foundation_groups
        .values()
        .find(|group| group.foundation_id.to_string() == "1")
        .expect("demo contains the configured group sharing raft 1");
    let foundation_bindings: Vec<_> = built
        .manifest
        .objects
        .values()
        .filter(|binding| {
            let is_id_one = |source: &SourceIdentity| {
                matches!(source, SourceIdentity::Foundation { foundation_id, .. } if foundation_id.as_str() == "1")
            };
            is_id_one(&binding.source) || binding.related_sources.iter().any(is_id_one)
        })
        .collect();
    assert_eq!(
        foundation_bindings.len(),
        1,
        "layout and configured group deduplicate"
    );
    let binding = foundation_bindings[0];
    let layout_source = SourceIdentity::Foundation {
        foundation_id: "1".into(),
        origin: FoundationOrigin::GeoLayout {
            layout_id: "synthetic-layout-1".into(),
            tier_id: None,
        },
    };
    let group_source = SourceIdentity::Foundation {
        foundation_id: group.foundation_id.to_string(),
        origin: FoundationOrigin::ConfiguredGroup {
            building_id: state.generated.id.clone(),
        },
    };
    let all_sources: Vec<_> = std::iter::once(&binding.source)
        .chain(binding.related_sources.iter())
        .collect();
    assert!(all_sources.contains(&&layout_source));
    assert!(all_sources.contains(&&group_source));
    assert_eq!(binding.sections, group.member_section_ids);
}

#[test]
fn hidden_geo_source_changes_visibility_without_changing_clash_policy() {
    let document = demo_document();
    let mut options = SceneBuildOptions {
        geo_in_clash: true,
        ..SceneBuildOptions::default()
    };
    let mut cache = GeometryCache::new();
    let visible = build(&document, &mut cache, &options);
    let (object_id, source) = visible
        .manifest
        .objects
        .iter()
        .find_map(|(id, binding)| {
            matches!(
                &binding.source,
                SourceIdentity::Geo {
                    kind: GeoSourceKind::LayerVolume,
                    ..
                }
            )
            .then(|| (*id, binding.source.clone()))
        })
        .expect("demo source contains explicit closed layer-volume prisms");
    let visible_binding = &visible.manifest.objects[&object_id];
    assert!(visible_binding.visible);
    assert_eq!(visible_binding.clash, ClashInclusion::Included);

    options.hidden_sources.insert(source.clone());
    let hidden = build(&document, &mut cache, &options);
    let hidden_binding = &hidden.manifest.objects[&object_id];
    assert_eq!(hidden_binding.source, source);
    assert!(!hidden_binding.visible);
    assert!(!hidden.scene.get(object_id).unwrap().visible);
    assert_eq!(hidden_binding.clash, visible_binding.clash);
    assert_eq!(
        hidden_binding.mesh_fingerprint,
        visible_binding.mesh_fingerprint
    );

    let (terrain_id, terrain_source) = visible
        .manifest
        .objects
        .iter()
        .find_map(|(id, binding)| {
            matches!(
                &binding.source,
                SourceIdentity::Geo {
                    kind: GeoSourceKind::TerrainTriangle,
                    ..
                }
            )
            .then(|| (*id, binding.source.clone()))
        })
        .expect("demo source contains explicit terrain triangles");
    let visible_terrain = &visible.manifest.objects[&terrain_id];
    let ClashInclusion::Excluded { reason } = &visible_terrain.clash else {
        panic!("open terrain is not a closed clash volume");
    };
    assert!(reason.contains("Open GEO surface"));
    options.hidden_sources.insert(terrain_source.clone());
    let hidden_both = build(&document, &mut cache, &options);
    let hidden_terrain = &hidden_both.manifest.objects[&terrain_id];
    assert_eq!(hidden_terrain.source, terrain_source);
    assert!(!hidden_terrain.visible);
    assert_eq!(hidden_terrain.clash, visible_terrain.clash);
}

#[test]
fn absent_profile_visual_is_explicitly_unverified_and_excluded_from_clashes() {
    let mut document = demo_document();
    let state = document.structural_configurator().current().unwrap();
    let mut building = state.building.clone();
    let profile_id = building.profiles[0].id.clone();
    building
        .profiles
        .iter_mut()
        .find(|profile| profile.id == profile_id)
        .unwrap()
        .visualization = None;
    let foundation_groups = state.foundation_groups.values().cloned().collect();
    commit_commands(
        &mut document,
        "scene-contract-remove-profile-visual",
        [Command::StructuralConfigurator(
            StructuralConfiguratorCommand::UpdateBuildingAndRegenerate {
                building,
                foundation_groups,
            },
        )],
    );

    let current = document.structural_configurator().current().unwrap();
    let member_id = current
        .generated
        .members
        .values()
        .find(|member| member.profile_id == profile_id)
        .unwrap()
        .id
        .clone();
    let mut cache = GeometryCache::new();
    let built = build(&document, &mut cache, &SceneBuildOptions::default());
    let binding = built
        .manifest
        .objects
        .values()
        .find(|binding| {
            matches!(
                &binding.source,
                SourceIdentity::Structural {
                    kind: StructuralSourceKind::Member,
                    semantic_id,
                    ..
                } if semantic_id == &member_id
            )
        })
        .expect("profile member remains explicitly represented");

    assert_eq!(binding.role, SceneObjectRole::UnverifiedGeometry);
    let ClashInclusion::Excluded { reason } = &binding.clash else {
        panic!("an illustrative axis without profile dimensions is not clash geometry");
    };
    assert!(reason.contains("Profile visualization absent"));
}

#[test]
fn real_bim_changes_keep_structural_ids_and_meshes_stable() {
    let mut document = demo_document();
    let mut cache = GeometryCache::new();
    let before_bim = build(&document, &mut cache, &SceneBuildOptions::default());
    let structural_before = structural_bindings(&before_bim);
    assert!(!structural_before.is_empty());

    let wall_receipt = commit_commands(
        &mut document,
        "scene-contract-create-wall",
        [wall_command(3.0)],
    );
    let wall_id = wall_receipt.created_elements[0];
    let after_create = build(&document, &mut cache, &SceneBuildOptions::default());
    assert_eq!(structural_bindings(&after_create), structural_before);
    let wall_source = SourceIdentity::Bim {
        element_id: wall_id,
    };
    let wall_before = after_create
        .manifest
        .objects
        .values()
        .find(|binding| binding.source == wall_source)
        .expect("created wall has a source binding");
    let old_wall_id = wall_before.object_id;
    let old_wall_mesh = wall_before.mesh_fingerprint.clone();

    commit_commands(
        &mut document,
        "scene-contract-update-wall",
        [Command::UpdateElement {
            element_id: wall_id,
            kind: ElementKind::Wall(WallSpec {
                start: Point2::new(0.0, 0.0),
                end: Point2::new(6.0, 0.0),
                base_elevation_m: 0.0,
                height_m: 4.0,
                thickness_m: 0.2,
            }),
        }],
    );
    let after_update = build(&document, &mut cache, &SceneBuildOptions::default());
    assert_eq!(structural_bindings(&after_update), structural_before);
    let wall_after = after_update
        .manifest
        .objects
        .values()
        .find(|binding| binding.source == wall_source)
        .expect("updated wall retains its source identity");
    assert_eq!(wall_after.object_id, old_wall_id);
    assert_ne!(wall_after.mesh_fingerprint, old_wall_mesh);
}

#[test]
fn reused_geometry_cache_refreshes_between_divergent_same_revision_documents() {
    let base = demo_document();
    let mut first_document = base.clone();
    let mut second_document = base;
    let first_wall = commit_commands(
        &mut first_document,
        "same-revision-wall",
        [wall_command(3.0)],
    )
    .created_elements[0];
    let second_wall = commit_commands(
        &mut second_document,
        "same-revision-wall",
        [wall_command(4.0)],
    )
    .created_elements[0];
    assert_eq!(first_document.document_uuid, second_document.document_uuid);
    assert_eq!(first_document.revision(), second_document.revision());
    assert_eq!(first_wall, second_wall);
    assert_ne!(
        first_document.to_json_string().unwrap(),
        second_document.to_json_string().unwrap(),
        "same-identity documents must have different authored wall geometry"
    );

    let first_before = first_document.to_json_string().unwrap();
    let second_before = second_document.to_json_string().unwrap();
    let mut cache = GeometryCache::new();
    let first = build(&first_document, &mut cache, &SceneBuildOptions::default());
    let source = SourceIdentity::Bim {
        element_id: first_wall,
    };
    let first_mesh = first
        .manifest
        .objects
        .values()
        .find(|binding| binding.source == source)
        .unwrap()
        .mesh_fingerprint
        .clone();

    let second = build(&second_document, &mut cache, &SceneBuildOptions::default());
    let second_binding = second
        .manifest
        .objects
        .values()
        .find(|binding| binding.source == source)
        .unwrap();
    assert_ne!(second_binding.mesh_fingerprint, first_mesh);
    assert_eq!(first_document.to_json_string().unwrap(), first_before);
    assert_eq!(second_document.to_json_string().unwrap(), second_before);
}

#[test]
fn orthographic_fit_contains_all_eight_corners_at_the_requested_aspect() {
    let document = demo_document();
    let mut cache = GeometryCache::new();
    let built = build(&document, &mut cache, &SceneBuildOptions::default());

    for (width, height) in [(1280, 720), (640, 960)] {
        let fitted = cad_scene_core::fit_orthographic_camera(
            &built.manifest,
            &FitTarget::All,
            width,
            height,
        )
        .unwrap();
        let aspect = f64::from(width) / f64::from(height);
        let center = fitted.bounds.center();
        let half_vertical = fitted.vertical_span_m * 0.5;
        let half_horizontal = half_vertical * aspect;
        let mut required_half_span = 0.0_f64;

        for index in 0..8 {
            let relative = fitted.bounds.corner(index) - center;
            let vertical = relative.dot(fitted.camera.camera_up()).abs();
            let horizontal = relative.dot(fitted.camera.right()).abs();
            required_half_span = required_half_span.max(vertical).max(horizontal / aspect);
            assert!(vertical <= half_vertical + 1.0e-9);
            assert!(horizontal <= half_horizontal + 1.0e-9);
        }
        assert!(fitted.vertical_span_m + 1.0e-9 >= required_half_span * 2.0);
        assert!((fitted.vertical_span_m - required_half_span * 2.0 * 1.12).abs() < 1.0e-9);
    }
}

#[test]
fn extreme_portrait_fit_contains_all_corners_with_valid_depth_and_clip_range() {
    let document = demo_document();
    let mut cache = GeometryCache::new();
    let built = build(&document, &mut cache, &SceneBuildOptions::default());
    let camera = fit_camera(&built.manifest, &FitTarget::All, 1, 4096).unwrap();
    let viewport = Viewport::new(1.0, 4096.0);
    let bounds = built.manifest.overall_bounds.unwrap();

    for index in 0..8 {
        let projected = camera
            .project_point(bounds.corner(index), viewport)
            .unwrap()
            .expect("all fitted target corners are in front of the camera");
        assert!(projected.depth >= camera.near);
        assert!(projected.depth <= camera.far);
        assert!(projected.screen.x >= -1.0e-8);
        assert!(projected.screen.x <= viewport.width + 1.0e-8);
        assert!(projected.screen.y >= -1.0e-8);
        assert!(projected.screen.y <= viewport.height + 1.0e-8);
    }
}

#[test]
fn scene_limit_failure_does_not_mutate_the_document() {
    let document = demo_document();
    let before = document.to_json_string().unwrap();
    let mut cache = GeometryCache::new();
    let mut options = SceneBuildOptions::default();
    options.limits = SceneLimits {
        max_objects: 1,
        max_triangles: 1,
    };

    assert!(build_scene(&document, &mut cache, &options).is_err());
    assert_eq!(document.to_json_string().unwrap(), before);
}

#[test]
fn opening_display_volume_is_only_manifested_as_a_proxy_when_symbols_are_enabled() {
    let mut document = Document::new("Opening proxy fixture").unwrap();
    let wall_id = commit_commands(&mut document, "opening-proxy-wall", [wall_command(3.0)])
        .created_elements[0];
    let opening_id = commit_commands(
        &mut document,
        "opening-proxy-opening",
        [Command::CreateOpening {
            name: "Hosted void".into(),
            spec: OpeningSpec {
                center: Point2::new(2.0, 0.0),
                elevation_m: 0.8,
                width_m: 1.2,
                height_m: 1.2,
                depth_m: 0.4,
                rotation_rad: 0.0,
            },
            properties: BTreeMap::new(),
            host_id: wall_id,
            type_id: None,
        }],
    )
    .created_elements[0];

    let mut cache = GeometryCache::new();
    let mut options = SceneBuildOptions::default();
    let without_symbols = build(&document, &mut cache, &options);
    let opening_source = SourceIdentity::Bim {
        element_id: opening_id,
    };
    assert!(
        !without_symbols
            .manifest
            .objects
            .values()
            .any(|binding| binding.source == opening_source)
    );

    options.include_symbols = true;
    let with_symbols = build(&document, &mut cache, &options);
    let opening = with_symbols
        .manifest
        .objects
        .values()
        .find(|binding| binding.source == opening_source)
        .expect("requested opening volume is retained as a display proxy");
    assert_eq!(opening.role, SceneObjectRole::DisplayProxy);
    let ClashInclusion::Excluded { reason } = &opening.clash else {
        panic!("a void display proxy is not a physical obstacle");
    };
    assert!(reason.contains("Opening void display volume"));

    options.include_symbols = false;
    let hidden_again = build(&document, &mut cache, &options);
    assert!(
        !hidden_again
            .manifest
            .objects
            .values()
            .any(|binding| binding.source == opening_source)
    );
}

#[test]
fn multiple_scenarios_for_one_geo_model_are_rejected_before_composition() {
    let mut document = demo_document();
    let existing = document
        .geo_state()
        .records
        .scenarios
        .values()
        .next()
        .unwrap()
        .clone();
    let second_scenario_id = geo_core::GroundScenarioId::new("SECOND-SCENARIO-SAME-MODEL").unwrap();
    let mut second = existing.clone();
    second.id = second_scenario_id.clone();
    second.name = "Second explicit synthetic scenario".into();
    commit_commands(
        &mut document,
        "scene-contract-second-scenario",
        [Command::GeoFoundation(GeoFoundationCommand::EditGeo {
            command: geo_core::GeoCommand::UpsertScenario { record: second },
        })],
    );

    let linked = document
        .geo_foundation()
        .layout()
        .unwrap()
        .input
        .ground_links["1"]
        .clone();
    let second_selection = geo_core::GeoSnapshotSelection {
        model_id: existing.model_id,
        scenario_id: Some(second_scenario_id),
    };
    let mut options = SceneBuildOptions::default();
    options.geo_selections = vec![linked, second_selection];
    let document_before = document.to_json_string().unwrap();

    let error = build_scene(&document, &mut GeometryCache::new(), &options)
        .expect_err("one scenario per model is admitted");
    assert!(error.code.contains("geo") || error.message.to_lowercase().contains("scenario"));
    assert_eq!(document.to_json_string().unwrap(), document_before);
}

#[test]
fn conflicting_authored_foundation_sources_are_reported_as_unverified() {
    let mut document = demo_document();
    let mut layout = document.geo_foundation().layout().unwrap().input.clone();
    let foundation_core::FoundationPlacement::Raft { length_x_m, .. } =
        &mut layout.layout.elements[0]
    else {
        panic!("demo foundation layout is a raft");
    };
    *length_x_m += 1.0;
    commit_commands(
        &mut document,
        "scene-contract-conflicting-foundation",
        [Command::GeoFoundation(
            GeoFoundationCommand::ReplaceFoundationLayout { input: layout },
        )],
    );

    let built = build(
        &document,
        &mut GeometryCache::new(),
        &SceneBuildOptions::default(),
    );
    assert!(built.manifest.issues.iter().any(|issue| {
        issue.code == "foundation_definition_conflict"
            && issue
                .message
                .contains("Contradictory authored foundation shapes are retained separately")
    }));

    let foundation_bindings: Vec<_> = built
        .manifest
        .objects
        .values()
        .filter(|binding| {
            let is_id_one = |source: &SourceIdentity| {
                matches!(source, SourceIdentity::Foundation { foundation_id, .. } if foundation_id.as_str() == "1")
            };
            is_id_one(&binding.source) || binding.related_sources.iter().any(is_id_one)
        })
        .collect();
    assert_eq!(
        foundation_bindings.len(),
        2,
        "both contradictory source shapes remain present"
    );
    let mesh_fingerprints: BTreeSet<_> = foundation_bindings
        .iter()
        .map(|binding| binding.mesh_fingerprint.as_str())
        .collect();
    assert_eq!(
        mesh_fingerprints.len(),
        2,
        "conflicting physical geometry is not merged"
    );
    assert!(foundation_bindings.iter().all(|binding| {
        binding.role == SceneObjectRole::UnverifiedGeometry
            && matches!(&binding.clash, ClashInclusion::Excluded { .. })
    }));
}

#[test]
fn structural_frame_only_changes_visibility_without_changing_source_geometry() {
    let document = demo_document_with_profile_visuals();
    let document_before = document.to_json_string().unwrap();
    let architectural_options = SceneBuildOptions::default();
    assert!(!architectural_options.structural_frame_only);
    let mut frame_options = architectural_options.clone();
    frame_options.structural_frame_only = true;

    let mut cache = GeometryCache::new();
    let architectural = build(&document, &mut cache, &architectural_options);
    let frame_only = build(&document, &mut cache, &frame_options);
    assert_eq!(document.to_json_string().unwrap(), document_before);
    assert_ne!(
        architectural.manifest.scene_fingerprint,
        frame_only.manifest.scene_fingerprint
    );
    assert_eq!(
        architectural
            .manifest
            .objects
            .keys()
            .collect::<BTreeSet<_>>(),
        frame_only.manifest.objects.keys().collect::<BTreeSet<_>>(),
        "frame-only is a presentation mode and retains every source identity"
    );

    let mut member_count = 0;
    let mut surface_count = 0;
    for (object_id, architectural_binding) in &architectural.manifest.objects {
        let frame_binding = &frame_only.manifest.objects[object_id];
        assert_eq!(
            binding_without_visibility(architectural_binding),
            binding_without_visibility(frame_binding),
            "frame-only must preserve source identity, fingerprints, clash scope, and metadata for {object_id}"
        );
        assert_same_object_geometry(&architectural, &frame_only, *object_id);

        match &architectural_binding.source {
            SourceIdentity::Structural {
                kind: StructuralSourceKind::Member,
                ..
            } => {
                member_count += 1;
                assert_eq!(architectural_binding.role, SceneObjectRole::ModelGeometry);
                assert_eq!(architectural_binding.clash, ClashInclusion::Included);
                assert!(architectural_binding.visible);
                assert!(
                    frame_binding.visible,
                    "authored-profile members remain visible"
                );
            }
            SourceIdentity::Structural {
                kind: StructuralSourceKind::Surface,
                ..
            } => {
                surface_count += 1;
                assert!(architectural_binding.visible);
                assert!(!frame_binding.visible, "frame-only hides cladding surfaces");
            }
            _ => assert_eq!(
                architectural_binding.visible, frame_binding.visible,
                "structural display mode must not alter other source visibility"
            ),
        }
        assert_eq!(
            architectural.scene.get(*object_id).unwrap().visible,
            architectural_binding.visible
        );
        assert_eq!(
            frame_only.scene.get(*object_id).unwrap().visible,
            frame_binding.visible
        );
    }
    assert!(member_count > 0, "fixture contains real generated members");
    assert!(
        surface_count > 0,
        "fixture contains generated cladding surfaces"
    );
}

#[test]
fn hiding_geo_terrain_preserves_layer_soil_and_foundation_sources() {
    let document = demo_document();
    let document_before = document.to_json_string().unwrap();
    let mut visible_options = SceneBuildOptions::default();
    assert!(visible_options.show_geo_terrain);
    visible_options.geo_in_clash = true;
    let mut hidden_options = visible_options.clone();
    hidden_options.show_geo_terrain = false;

    let mut cache = GeometryCache::new();
    let visible = build(&document, &mut cache, &visible_options);
    let hidden = build(&document, &mut cache, &hidden_options);
    assert_eq!(document.to_json_string().unwrap(), document_before);
    assert_ne!(
        visible.manifest.scene_fingerprint,
        hidden.manifest.scene_fingerprint
    );
    assert_eq!(
        visible.manifest.objects.keys().collect::<BTreeSet<_>>(),
        hidden.manifest.objects.keys().collect::<BTreeSet<_>>(),
        "terrain visibility must not remove canonical scene objects"
    );
    assert_eq!(
        serde_json::to_value(&visible.manifest.foundation_bounds).unwrap(),
        serde_json::to_value(&hidden.manifest.foundation_bounds).unwrap(),
        "authored foundation bounds are independent of terrain display"
    );

    let geo_state = document.geo_state();
    let mut terrain_count = 0;
    let mut layer_count = 0;
    let mut foundation_count = 0;
    let mut layer_soil_sources = BTreeMap::new();
    for (object_id, visible_binding) in &visible.manifest.objects {
        let hidden_binding = &hidden.manifest.objects[object_id];
        assert_eq!(
            binding_without_visibility(visible_binding),
            binding_without_visibility(hidden_binding),
            "terrain display must preserve typed source metadata and clash policy for {object_id}"
        );
        assert_same_object_geometry(&visible, &hidden, *object_id);

        match &visible_binding.source {
            SourceIdentity::Geo {
                kind: GeoSourceKind::TerrainTriangle,
                ..
            } => {
                terrain_count += 1;
                assert!(visible_binding.visible);
                assert!(!hidden_binding.visible);
                assert!(matches!(
                    &visible_binding.clash,
                    ClashInclusion::Excluded { .. }
                ));
            }
            SourceIdentity::Geo {
                kind: GeoSourceKind::LayerVolume,
                record_ids,
                ..
            } => {
                layer_count += 1;
                assert!(visible_binding.visible);
                assert!(hidden_binding.visible);
                let ige_id = record_ids
                    .get("ige_id")
                    .expect("layer source binds its authored IGE");
                let ige = geo_state
                    .records
                    .iges
                    .values()
                    .find(|ige| ige.id.to_string() == ige_id.as_str())
                    .expect("layer source resolves to an actual authored IGE record");
                let soil = geo_state
                    .records
                    .soils
                    .get(&ige.soil_id)
                    .expect("authored IGE resolves to its actual soil record");
                layer_soil_sources.insert(
                    *object_id,
                    (
                        ige.id.to_string(),
                        ige.soil_id.to_string(),
                        soil.name.clone(),
                    ),
                );
                assert_eq!(visible_binding.clash, ClashInclusion::Included);
                assert_eq!(hidden_binding.clash, visible_binding.clash);
            }
            SourceIdentity::Foundation { .. } => {
                foundation_count += 1;
                assert_eq!(hidden_binding.visible, visible_binding.visible);
            }
            _ => assert_eq!(hidden_binding.visible, visible_binding.visible),
        }
        assert_eq!(
            visible.scene.get(*object_id).unwrap().visible,
            visible_binding.visible
        );
        assert_eq!(
            hidden.scene.get(*object_id).unwrap().visible,
            hidden_binding.visible
        );
    }
    assert!(
        terrain_count > 0,
        "fixture contains authored terrain triangles"
    );
    assert!(layer_count > 0, "fixture contains authored layer volumes");
    assert_eq!(layer_soil_sources.len(), layer_count);
    assert!(
        foundation_count > 0,
        "fixture contains authored foundations"
    );
}

#[test]
fn scene_presentation_options_default_when_new_fields_are_missing() {
    let options = SceneBuildOptions::default();
    let mut value = serde_json::to_value(options).unwrap();
    let object = value.as_object_mut().unwrap();
    object.remove("structural_frame_only");
    object.remove("show_geo_terrain");

    let restored: SceneBuildOptions = serde_json::from_value(value).unwrap();
    assert!(!restored.structural_frame_only);
    assert!(restored.show_geo_terrain);
}

fn generated_profile_scene() -> cad_scene_core::BuiltScene {
    let document = demo_document_with_profile_visuals();
    build(
        &document,
        &mut GeometryCache::new(),
        &SceneBuildOptions::default(),
    )
}

fn assert_scene_mutation_rejected(
    mutate: impl FnOnce(&mut cad_scene_core::BuiltScene),
) {
    let mut built = generated_profile_scene();
    assert!(
        cad_scene_core::validate_scene_manifest(&built.scene, &built.manifest).is_ok(),
        "the generated fixture must pass before it is tampered with"
    );
    mutate(&mut built);
    assert!(
        cad_scene_core::validate_scene_manifest(&built.scene, &built.manifest).is_err(),
        "the independently tampered scene or manifest must be rejected"
    );
}

#[test]
fn scene_manifest_validation_accepts_the_generated_profile_scene() {
    let built = generated_profile_scene();

    assert!(
        cad_scene_core::validate_scene_manifest(&built.scene, &built.manifest).is_ok(),
        "a scene and manifest returned by the canonical builder should validate"
    );
}

fn perturb_mesh_vertex_without_changing_world_bounds(
    built: &mut cad_scene_core::BuiltScene,
) -> Option<ObjectId> {
    let object_ids = built
        .manifest
        .objects
        .values()
        .filter(|binding| binding.triangle_count > 1)
        .map(|binding| binding.object_id)
        .collect::<Vec<_>>();

    for object_id in object_ids {
        let Some(object) = built.scene.get(object_id) else {
            continue;
        };
        let Some(original_world_bounds) = object.world_bounds() else {
            continue;
        };
        let transform = object.transform;
        let original_triangles = object.mesh.triangles().to_vec();
        if original_triangles.len() < 2 {
            continue;
        }

        for triangle_index in 0..original_triangles.len() {
            for vertex_index in 0..3 {
                for axis in 0..3 {
                    for delta in [-1.0e-6, 1.0e-6] {
                        let mut triangles = original_triangles.clone();
                        let point = &mut triangles[triangle_index].vertices[vertex_index];
                        match axis {
                            0 => point.x += delta,
                            1 => point.y += delta,
                            _ => point.z += delta,
                        }
                        if triangles == original_triangles {
                            continue;
                        }

                        let candidate_mesh = viewer_core::Mesh::new(triangles);
                        let Some(local_bounds) = candidate_mesh.bounds() else {
                            continue;
                        };
                        if transform.transform_bounds(local_bounds) == Some(original_world_bounds) {
                            built
                                .scene
                                .get_mut(object_id)
                                .expect("candidate object remains registered")
                                .mesh = candidate_mesh;
                            return Some(object_id);
                        }
                    }
                }
            }
        }
    }

    None
}

#[test]
fn scene_manifest_validation_detects_interior_mesh_change_with_identical_bounds() {
    let mut built = generated_profile_scene();
    assert!(
        cad_scene_core::validate_scene_manifest(&built.scene, &built.manifest).is_ok(),
        "the generated fixture must pass before its mesh is changed"
    );

    let object_id = perturb_mesh_vertex_without_changing_world_bounds(&mut built)
        .expect("fixture has a multi-triangle mesh with a movable non-bound vertex");
    assert_eq!(
        built.scene.get(object_id).unwrap().world_bounds(),
        Some(built.manifest.objects[&object_id].world_bounds),
        "the altered interior vertex must leave the recorded world bounds unchanged"
    );
    assert!(
        cad_scene_core::validate_scene_manifest(&built.scene, &built.manifest).is_err(),
        "mesh validation must detect geometry changes that bounds cannot detect"
    );
}

#[test]
fn scene_manifest_validation_rejects_transform_mutation() {
    assert_scene_mutation_rejected(|built| {
        let object_id = *built.manifest.objects.keys().next().unwrap();
        built
            .scene
            .get_mut(object_id)
            .unwrap()
            .transform
            .translation
            .x += 0.01;
    });
}

#[test]
fn scene_manifest_validation_rejects_visibility_mutation() {
    assert_scene_mutation_rejected(|built| {
        let object_id = *built.manifest.objects.keys().next().unwrap();
        let object = built.scene.get_mut(object_id).unwrap();
        object.visible = !object.visible;
    });
}

#[test]
fn scene_manifest_validation_rejects_source_binding_mutation() {
    assert_scene_mutation_rejected(|built| {
        let object_id = *built.manifest.objects.keys().next().unwrap();
        built
            .manifest
            .objects
            .get_mut(&object_id)
            .unwrap()
            .source_fingerprint
            .push('x');
    });
}

#[test]
fn scene_manifest_validation_rejects_scene_fingerprint_mutation() {
    assert_scene_mutation_rejected(|built| built.manifest.scene_fingerprint.push('x'));
}

#[test]
fn scene_manifest_validation_rejects_triangle_count_mismatch() {
    assert_scene_mutation_rejected(|built| {
        let object_id = *built.manifest.objects.keys().next().unwrap();
        built
            .manifest
            .objects
            .get_mut(&object_id)
            .unwrap()
            .triangle_count += 1;
    });
}

#[test]
fn scene_manifest_validation_rejects_source_binding_object_id_mismatch() {
    assert_scene_mutation_rejected(|built| {
        let object_id = *built.manifest.objects.keys().next().unwrap();
        built
            .manifest
            .objects
            .get_mut(&object_id)
            .unwrap()
            .object_id += 1;
    });
}

#[test]
fn scene_manifest_validation_rejects_scene_object_id_mutation_under_existing_map_key() {
    assert_scene_mutation_rejected(|built| {
        let object_id = *built.manifest.objects.keys().next().unwrap();
        built.scene.get_mut(object_id).unwrap().object_id += 1;
    });
}

#[test]
fn scene_manifest_validation_rejects_binding_document_revision_mismatch() {
    assert_scene_mutation_rejected(|built| {
        let object_id = *built.manifest.objects.keys().next().unwrap();
        built
            .manifest
            .objects
            .get_mut(&object_id)
            .unwrap()
            .document_revision += 1;
    });
}

#[test]
fn scene_manifest_validation_rejects_non_finite_quaternion() {
    assert_scene_mutation_rejected(|built| {
        let object_id = *built.manifest.objects.keys().next().unwrap();
        built
            .scene
            .get_mut(object_id)
            .unwrap()
            .transform
            .rotation
            .w = f64::NAN;
    });
}

#[test]
fn scene_manifest_validation_rejects_zero_quaternion() {
    assert_scene_mutation_rejected(|built| {
        let object_id = *built.manifest.objects.keys().next().unwrap();
        built
            .scene
            .get_mut(object_id)
            .unwrap()
            .transform
            .rotation = viewer_core::Quat {
            w: 0.0,
            x: 0.0,
            y: 0.0,
            z: 0.0,
        };
    });
}

#[test]
fn scene_manifest_validation_accepts_empty_revision_zero_scene() {
    let document = Document::new("Empty scene validation fixture").unwrap();
    assert_eq!(document.revision(), 0);
    let mut options = SceneBuildOptions::default();
    options.include_bim = false;
    options.include_structural = false;
    options.include_foundations = false;
    options.include_geo_context = false;
    let built = build(&document, &mut GeometryCache::new(), &options);

    assert!(built.manifest.objects.is_empty());
    assert!(built.scene.object_ids().next().is_none());
    assert_eq!(built.manifest.document_revision, 0);
    assert!(
        cad_scene_core::validate_scene_manifest(&built.scene, &built.manifest).is_ok(),
        "a valid empty scene at revision zero should pass validation"
    );
}

#[test]
fn scene_manifest_validation_rejects_non_finite_aggregate_bounds_before_fingerprint_check() {
    let mut built = generated_profile_scene();
    assert!(
        cad_scene_core::validate_scene_manifest(&built.scene, &built.manifest).is_ok(),
        "the generated fixture must pass before aggregate bounds are changed"
    );
    let bounds = built
        .manifest
        .overall_bounds
        .expect("the generated profile scene has aggregate bounds");
    built.manifest.overall_bounds = Some(viewer_core::Aabb {
        min: viewer_core::Vec3::new(f64::NAN, bounds.min.y, bounds.min.z),
        max: bounds.max,
    });

    let error = cad_scene_core::validate_scene_manifest(&built.scene, &built.manifest)
        .expect_err("non-finite aggregate bounds must be rejected");
    assert_eq!(
        error.code, "manifest_bounds",
        "reject on the bounds invariant before checking the stale scene fingerprint"
    );
}
