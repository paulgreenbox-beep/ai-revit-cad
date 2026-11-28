pub mod file_io;
pub mod joint_plan;
pub mod km_audit;
pub mod km_authoring;
pub mod km_templates;
pub mod plan;
pub mod render_dispatch;
pub mod request;
pub mod sample;

use ai_revit_core::Document;
use ai_revit_geometry::GeometryCache;
use cad_command_core::{apply_batches, document_fingerprint};
use cad_render_core::{RenderOptions, RenderedImage};
use cad_scene_core::{ClashInclusion, SceneObjectRole, SceneSourceBinding, SourceIdentity};
use clash_core::{ClashOptions, ExplicitJoint, GeometryRepresentation, ObjectEvidence};
use request::ProjectInput;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use viewer_core::{Mesh, ObjectId, Scene, SceneObject};

pub fn sha256(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
pub fn json_bytes(value: &impl serde::Serialize) -> Result<Vec<u8>, String> {
    let bytes = serde_json::to_vec_pretty(value).map_err(|e| e.to_string())?;
    if bytes.len() > file_io::MAX_ARTIFACT_BYTES {
        return Err("JSON artifact exceeds byte budget".into());
    }
    Ok(bytes)
}

pub fn compiled_manifest() -> Result<String, String> {
    let value = option_env!("AI_REVIT_DIRECT_COMPILED_SOURCE_MANIFEST_SHA256").ok_or(
        "source binding absent: build with AI_REVIT_DIRECT_COMPILED_SOURCE_MANIFEST_SHA256",
    )?;
    validate_sha(value)?;
    Ok(value.to_owned())
}
pub fn validate_sha(value: &str) -> Result<(), String> {
    if value.len() != 64
        || !value.bytes().all(|b| b.is_ascii_hexdigit())
        || value.bytes().all(|b| b == b'0')
    {
        return Err("expected a nonzero 64-hex SHA-256".into());
    }
    Ok(())
}

struct OpenedProject {
    document: Document,
    source: Option<(PathBuf, String)>,
}
fn open_project(input: &ProjectInput) -> Result<OpenedProject, String> {
    match input {
        ProjectInput::New { name } => {
            if name.trim().is_empty() || name.len() > 1024 {
                return Err("invalid new project name".into());
            }
            Ok(OpenedProject {
                document: Document::new(name).map_err(|e| e.to_string())?,
                source: None,
            })
        }
        ProjectInput::Open {
            path,
            sha256: expected,
            document_uuid,
            revision,
            document_fingerprint: expected_fp,
        } => {
            validate_sha(expected)?;
            validate_sha(expected_fp)?;
            let (canonical, bytes) = file_io::read_bounded(path, file_io::MAX_PROJECT_BYTES)?;
            if sha256(&bytes) != expected.to_ascii_lowercase() {
                return Err("input project byte hash mismatch".into());
            }
            let text = std::str::from_utf8(&bytes).map_err(|_| "project is not UTF-8")?;
            let document = Document::from_json_str(text).map_err(|e| e.to_string())?;
            if document.document_uuid.to_string() != *document_uuid
                || document.revision() != *revision
                || document_fingerprint(&document).map_err(|e| e.to_string())?
                    != expected_fp.to_ascii_lowercase()
            {
                return Err("input project UUID/revision/fingerprint binding mismatch".into());
            }
            Ok(OpenedProject {
                document,
                source: Some((canonical, expected.to_ascii_lowercase())),
            })
        }
    }
}

pub fn inspect_project(path: &Path) -> Result<Value, String> {
    let (_, bytes) = file_io::read_bounded(path, file_io::MAX_PROJECT_BYTES)?;
    let document =
        Document::from_json_str(std::str::from_utf8(&bytes).map_err(|_| "project is not UTF-8")?)
            .map_err(|e| e.to_string())?;
    Ok(
        json!({"schema_version":1,"document_uuid":document.document_uuid.to_string(),
        "revision":document.revision(),"sha256":sha256(&bytes),
        "document_fingerprint":document_fingerprint(&document).map_err(|e|e.to_string())?,
        "bim_element_count":document.elements().count(),"solver_invoked":false,
        "configured_building":document.structural_configurator().current()}),
    )
}

fn copy_object(object: &SceneObject) -> SceneObject {
    let mut copied = SceneObject::new(
        object.object_id,
        object.name.clone(),
        Mesh::new(object.mesh.triangles().to_vec()),
    );
    copied.transform = object.transform;
    copied.visible = object.visible;
    copied.selected = object.selected;
    copied.highlighted = object.highlighted;
    copied.color = object.color;
    copied.exact_geometry = object.exact_geometry.clone();
    copied.render_texture = object.render_texture.clone();
    copied
}

fn source_index(
    objects: &BTreeMap<ObjectId, SceneSourceBinding>,
) -> BTreeMap<SourceIdentity, BTreeSet<ObjectId>> {
    let mut index = BTreeMap::<SourceIdentity, BTreeSet<ObjectId>>::new();
    for (id, binding) in objects {
        for source in std::iter::once(&binding.source).chain(binding.related_sources.iter()) {
            index.entry(source.clone()).or_default().insert(*id);
        }
    }
    index
}
fn matching_ids(
    index: &BTreeMap<SourceIdentity, BTreeSet<ObjectId>>,
    source: &SourceIdentity,
) -> Vec<ObjectId> {
    index
        .get(source)
        .map(|ids| ids.iter().copied().collect())
        .unwrap_or_default()
}

fn image_ids(image: &RenderedImage) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(image.object_ids.len() * 8);
    for id in &image.object_ids {
        bytes.extend_from_slice(&id.to_le_bytes());
    }
    bytes
}

fn safe_json_ids(mut value: Value) -> Value {
    fn walk(value: &mut Value) {
        match value {
            Value::Object(map) => {
                for (key, item) in map {
                    if matches!(
                        key.as_str(),
                        "object_id" | "element_id" | "source_operation_id"
                    ) {
                        if let Some(id) = item.as_u64() {
                            *item = Value::String(id.to_string());
                        }
                    }
                    if matches!(key.as_str(), "visible_ids" | "selected_ids") {
                        if let Value::Array(ids) = item {
                            for id in ids {
                                if let Some(v) = id.as_u64() {
                                    *id = Value::String(v.to_string());
                                }
                            }
                        }
                    } else {
                        walk(item);
                    }
                }
            }
            Value::Array(items) => {
                for item in items {
                    walk(item);
                }
            }
            _ => {}
        }
    }
    walk(&mut value);
    value
}

/// All computation precedes output publication. Input projects are only read.
pub fn execute_request(
    request_path: &Path,
    output_path: &Path,
    manifest_path: Option<&Path>,
) -> Result<Value, String> {
    let source_manifest = compiled_manifest()?;
    if let Some(path) = manifest_path {
        let (_, bytes) = file_io::read_bounded(path, 16 << 20)?;
        if sha256(&bytes) != source_manifest {
            return Err("compiled/runtime source manifest mismatch".into());
        }
    }
    let output = file_io::admit_new_directory(output_path)?;
    let (_, request_bytes) = file_io::read_bounded(request_path, file_io::MAX_REQUEST_BYTES)?;
    let request = request::decode_request(&request_bytes)?;
    if request
        .joint_plan
        .as_ref()
        .is_some_and(|p| p.mode == joint_plan::JointPlanMode::Preview)
        && !request.batches.is_empty()
    {
        return Err(
            "joint preview requires an unchanged input project and no command batches".into(),
        );
    }
    let checked_baseline = request
        .collision_baseline
        .as_ref()
        .map(km_audit::read_baseline)
        .transpose()?;
    let opened = open_project(&request.project)?;
    let original_fingerprint = document_fingerprint(&opened.document).map_err(|e| e.to_string())?;
    let (mut document, mut command_records, mut chain_mode) = if request.batches.is_empty() {
        (opened.document.clone(), Vec::new(), "read_only")
    } else {
        let run = apply_batches(&opened.document, &request.batches, opened.source.is_some())
            .map_err(|e| e.to_string())?;
        (
            run.document,
            run.records,
            match run.run_mode {
                cad_command_core::RunMode::BoundChain => "bound_chain",
                cad_command_core::RunMode::FreshRunChain => "fresh_run_chain",
            },
        )
    };
    let history_receipt = if let Some(action) = request.history_action {
        chain_mode = "explicit_bound_history_action";
        Some(
            match action {
                request::HistoryAction::Undo => document.undo(),
                request::HistoryAction::Redo => document.redo(),
            }
            .map_err(|e| e.to_string())?
            .ok_or("requested history stack is empty")?,
        )
    } else {
        None
    };
    let joint_plan_result = if let Some(plan) = &request.joint_plan {
        let applied = joint_plan::apply_joint_plan(&document, plan)?;
        document = applied.document.clone();
        command_records.extend(applied.records.iter().cloned());
        chain_mode = match applied.mode {
            joint_plan::JointPlanMode::Preview => "joint_plan_preview_original_unchanged",
            joint_plan::JointPlanMode::Commit => "joint_plan_explicit_bound_commit",
        };
        Some(applied)
    } else {
        None
    };
    if original_fingerprint != document_fingerprint(&opened.document).map_err(|e| e.to_string())? {
        return Err("command runner mutated its original project".into());
    }
    let document_fp = document_fingerprint(&document).map_err(|e| e.to_string())?;
    let mut cache = GeometryCache::new();
    let built = cad_scene_core::build_document_scene(&document, &mut cache, &request.scene)
        .map_err(|e| e.to_string())?;
    if built.scene.objects().next().is_none() {
        return Err("document produces no scene geometry".into());
    }
    let triangle_count: usize = built
        .scene
        .objects()
        .map(|o| o.mesh.triangles().len())
        .sum();
    if triangle_count > 200_000 {
        return Err("scene manifest triangle budget exceeded".into());
    }
    let scene_fp = built.manifest.scene_fingerprint.clone();
    let sources = source_index(&built.manifest.objects);

    let mut clash_scene = Scene::new();
    let mut clash_options = ClashOptions {
        clearance_m: request.clashes.clearance_m,
        tolerance_m: request.clashes.tolerance_m,
        source_fingerprint: scene_fp.clone(),
        ..Default::default()
    };
    let mut included_ids = BTreeSet::new();
    for (id, binding) in &built.manifest.objects {
        if matches!(binding.clash, ClashInclusion::Included) {
            let object = built
                .scene
                .get(*id)
                .ok_or("manifest object missing from Scene")?;
            included_ids.insert(*id);
            clash_options.object_evidence.push(ObjectEvidence {
                object_id: *id,
                geometry_fingerprint: clash_core::geometry_fingerprint(object)
                    .map_err(|e| e.to_string())?,
                source_fingerprint: scene_fp.clone(),
                representation: if binding.role == SceneObjectRole::ModelGeometry
                    && request.clashes.geometry_scope
                        == request::ClashGeometryScope::DiagnosticClosedTriangleMeshes
                {
                    GeometryRepresentation::ClosedTriangleMesh
                } else {
                    GeometryRepresentation::ApproximateRenderMesh
                },
            });
            clash_scene.insert(copy_object(object));
        }
    }
    let mut joints = Vec::new();
    for joint in &request.clashes.explicit_joints {
        if let Some(node_id) = &joint.source_node_id {
            let state = document
                .structural_configurator()
                .current()
                .ok_or("joint node refers to absent building")?;
            let node = state
                .generated
                .nodes
                .get(node_id)
                .ok_or("joint source node is absent")?;
            for source in [&joint.source_a, &joint.source_b] {
                let SourceIdentity::Structural {
                    building_id,
                    kind: cad_scene_core::StructuralSourceKind::Member,
                    semantic_id,
                } = source
                else {
                    return Err("node-bound joint must identify structural members".into());
                };
                if *building_id != state.building.id {
                    return Err("joint building identity mismatch".into());
                }
                let member = state
                    .generated
                    .members
                    .get(semantic_id)
                    .ok_or("joint member is absent")?;
                if member.start != *node_id && member.end != *node_id {
                    return Err("joint node is not an endpoint of both members".into());
                }
            }
            let region = joint
                .allowed_contact_region
                .ok_or("node-bound joint requires an explicit contact region")?;
            let p = node.position_m;
            if p[0] < region.min.x
                || p[0] > region.max.x
                || p[1] < region.min.y
                || p[1] > region.max.y
                || p[2] < region.min.z
                || p[2] > region.max.z
            {
                return Err("joint region does not contain the bound source node".into());
            }
        }
        let a = matching_ids(&sources, &joint.source_a);
        let b = matching_ids(&sources, &joint.source_b);
        if a.len() != 1
            || b.len() != 1
            || a == b
            || !included_ids.contains(&a[0])
            || !included_ids.contains(&b[0])
        {
            return Err("explicit joint must bind two unique included source objects".into());
        }
        joints.push(ExplicitJoint {
            object_a: a[0],
            object_b: b[0],
            connection_id: joint.connection_id.clone(),
            source_fingerprint: scene_fp.clone(),
            geometry_fingerprint_a: clash_core::geometry_fingerprint(
                clash_scene.get(a[0]).unwrap(),
            )
            .map_err(|e| e.to_string())?,
            geometry_fingerprint_b: clash_core::geometry_fingerprint(
                clash_scene.get(b[0]).unwrap(),
            )
            .map_err(|e| e.to_string())?,
            allowed_contact_region: joint.allowed_contact_region,
        });
    }
    let clashes = clash_core::analyze_scene(&clash_scene, &clash_options, &joints)
        .map_err(|e| e.to_string())?;
    render_dispatch::validate_collision_focus(
        &document,
        &built.manifest,
        &clashes,
        &request.render,
        checked_baseline.as_ref().map(|b| &b.audit),
    )?;
    let clash_scope_complete = clashes.complete && !included_ids.is_empty();
    let mut finding_records = Vec::new();
    let mut colors = BTreeMap::new();
    let mut classification_counts = BTreeMap::<String, usize>::new();
    for finding in &clashes.findings {
        *classification_counts
            .entry(format!("{:?}", finding.classification).to_ascii_lowercase())
            .or_default() += 1;
        let color = match km_audit::physical_class(finding) {
            km_audit::PhysicalGeometry::Penetration => Some([1.0, 0.12, 0.08, 1.0]),
            km_audit::PhysicalGeometry::Unverified
            | km_audit::PhysicalGeometry::SelfIntersection => Some([0.85, 0.25, 0.9, 1.0]),
            km_audit::PhysicalGeometry::Clearance => Some([1.0, 0.65, 0.1, 1.0]),
            km_audit::PhysicalGeometry::Touching => Some([0.95, 0.9, 0.25, 1.0]),
            km_audit::PhysicalGeometry::Separated => None,
        };
        if let Some(color) = color {
            for id in [finding.object_a, finding.object_b] {
                colors.entry(id).or_insert(color);
            }
        }
        finding_records.push(
            json!({"source_a":&built.manifest.objects[&finding.object_a],
            "source_b":&built.manifest.objects[&finding.object_b],"result":finding}),
        );
    }
    // Penetration is always the strongest overlay, regardless of finding order.
    for finding in &clashes.findings {
        if km_audit::physical_class(finding) == km_audit::PhysicalGeometry::Penetration {
            for id in [finding.object_a, finding.object_b] {
                colors.insert(id, [1.0, 0.12, 0.08, 1.0]);
            }
        }
    }
    let mut render_options = RenderOptions {
        width: request.render.width,
        height: request.render.height,
        ..Default::default()
    };
    for source in &request.render.selected_sources {
        let matches = matching_ids(&sources, source);
        if matches.is_empty() {
            return Err("selected source is absent from this scene".into());
        }
        render_options.selected_ids.extend(matches);
    }
    let setup = render_dispatch::setup(&document, &built.manifest, &request.render)?;
    let normal_scene = render_dispatch::display_scene(&built.scene, &setup, &request.render);
    let render_dispatch::RenderProduct {
        image: normal,
        flags: normal_flags,
        quality: normal_quality,
    } = render_dispatch::render(&normal_scene, &setup, &request.render, &render_options)?;
    let camera = &setup.camera;
    if normal.stats.non_background_pixels < 16 || normal.stats.visible_ids.is_empty() {
        return Err("empty or degenerate normal image".into());
    }
    let mut clash_display = Scene::new();
    for object in normal_scene.objects() {
        let mut copied = copy_object(object);
        if request.render.reveal_hidden_conflicts
            && colors.contains_key(&object.object_id)
            && (!request.render.isolate_focus
                || setup
                    .focus_ids
                    .as_ref()
                    .is_some_and(|ids| ids.contains(&object.object_id)))
        {
            copied.visible = true;
        }
        clash_display.insert(copied);
    }
    let mut clash_render_options = render_options.clone();
    clash_render_options.highlighted_colors = colors;
    let render_dispatch::RenderProduct {
        image: marked,
        flags: marked_flags,
        quality: marked_quality,
    } = render_dispatch::render(
        &clash_display,
        &setup,
        &request.render,
        &clash_render_options,
    )?;
    if marked.stats.non_background_pixels < 16 {
        return Err("empty clash image".into());
    }
    let plan = plan::project_plan_svg(
        &built.scene,
        &included_ids,
        &document.document_uuid.to_string(),
        document.revision(),
        &scene_fp,
        request.render.width,
        request.render.height,
    )?;

    let geometry:Vec<_> = built.scene.objects().map(|o|json!({"object_id":o.object_id.to_string(),
        "source_representation_quality":"diagnostic_display_triangles_not_exact_brep",
        "source_geometry_admission":render_dispatch::source_geometry_quality(&document,&built.manifest.objects[&o.object_id].source),
        "transform":o.transform,"world_bounds":o.world_bounds(),"triangle_count":o.mesh.triangles().len(),
        "local_triangles":o.mesh.triangles().iter().map(|t|t.vertices).collect::<Vec<_>>()})).collect();
    let model_observation = json!({"bim_elements":document.elements().collect::<Vec<_>>(),
        "configured_building":document.structural_configurator().current(),
        "foundation_layout":document.geo_foundation().layout()});
    let scene_manifest = safe_json_ids(
        json!({"schema_version":1,"document_fingerprint":document_fp,
        "source":built.manifest,"geometry":geometry,"model_observation":model_observation,
        "camera":{"pose":camera.state(),"actual_projection":normal.stats.projection,
            "orthographic_vertical_span_m":normal.stats.orthographic_vertical_span_m,"fit":request.render.fit,
            "focus_and_preset":setup.metadata},
        "image_quality":{"scene":normal_quality,"clashes":marked_quality},
        "render_request":request.render,
        "camera_identity_sha256":sha256(&json_bytes(&json!({"pose":camera.state(),"projection":normal.stats.projection,
            "span_m":normal.stats.orthographic_vertical_span_m,"width":request.render.width,"height":request.render.height}))?),
        "clash_overlay_policy":"RAW_PHYSICAL_GEOMETRY_LEGACY_CONDITIONAL_JOINTS_NOT_KM_APPROVAL",
        "normal_image":normal.stats,"clash_image":marked.stats,"render_options":render_options,"scene_options":request.scene,
        "clash_geometry_scope":request.clashes.geometry_scope,
        "clash_render_options":clash_render_options,"reveal_hidden_conflicts":request.render.reveal_hidden_conflicts,
        "pixel_maps":{"scene":{"file":"scene-object-ids.bin","encoding":"u64_le_row_major_top_left","background_id":"0"},
            "clashes":{"file":"clashes-object-ids.bin","encoding":"u64_le_row_major_top_left","background_id":"0"}},
        "pixel_flags":if normal_flags.is_empty(){Value::Null}else{json!({"scene":"scene-pixel-flags.bin","clashes":"clashes-pixel-flags.bin",
            "encoding":"u8_row_major_top_left","bit0":"mixed_AA_ownership_including_background","bit1":"edge_coverage"})},
        "plan_entity_to_object":plan.entity_owners.iter().map(|(entity,id)|(entity.to_string(),id.to_string())).collect::<BTreeMap<_,_>>(),
        "diagnostic_plan_quality":{"generated_segments":plan.generated_segment_count,
            "omitted_degenerate_edge_occurrences":plan.omitted_degenerate_edge_occurrences,
            "linear_tolerance_m":drafting_core::GeometryLimits::default().linear_tolerance_m,"source_clash_scene_unchanged":true},
        "representation":"diagnostic_triangle_meshes_not_brep_or_engineering_approval"}),
    );
    let clashes_json = safe_json_ids(
        json!({"schema_version":1,"document_uuid":document.document_uuid.to_string(),
        "document_revision":document.revision(),"document_fingerprint":document_fp,"scene_fingerprint":scene_fp,
        "scope":"closed_triangle_mesh_geometry_only","geometry_scope_choice":request.clashes.geometry_scope,
        "source_representation_quality":"diagnostic_display_triangles_not_exact_brep",
        "source_geometry_admissions":built.manifest.objects.iter().map(|(id,b)|(id.to_string(),render_dispatch::source_geometry_quality(&document,&b.source))).collect::<BTreeMap<_,_>>(),
        "bim_brep_equivalence_verified":false,"engineering_approval":false,
        "report":clashes,"findings_with_sources":finding_records,"classification_counts":classification_counts,
        "clash_input_object_count":included_ids.len(),"empty_clash_scope":included_ids.is_empty(),
        "excluded_objects":built.manifest.objects.values().filter(|b|!matches!(b.clash,ClashInclusion::Included)).collect::<Vec<_>>(),
        "scene_issues":built.manifest.issues,"explicit_joints":joints,"declared_joint_inputs":request.clashes.explicit_joints}),
    );

    let mut collision_audit = safe_json_ids(km_audit::build_audit(
        &document,
        &document_fp,
        &built.manifest,
        &clashes,
        &request.clashes.explicit_joints,
    )?);
    km_audit::stringify_audit_revisions(&mut collision_audit);
    let collision_disposition = checked_baseline
        .as_ref()
        .map(|baseline| {
            km_audit::compare_baseline(
                &baseline.audit,
                &collision_audit,
                &built.manifest,
                &clashes,
                request.clashes.clearance_m,
                request.clashes.tolerance_m,
            )
        })
        .transpose()?;
    let native = document
        .to_json_string()
        .map_err(|e| e.to_string())?
        .into_bytes();
    if sha256(&native) != document_fp {
        return Err("render changed the authoritative Document".into());
    }
    if let Some((path, hash)) = &opened.source {
        if sha256(&file_io::read_bounded(path, file_io::MAX_PROJECT_BYTES)?.1) != *hash {
            return Err("input project changed during isolated execution".into());
        }
    }
    let executable = std::env::current_exe().map_err(|e| e.to_string())?;
    let executable_hash = sha256(&file_io::read_bounded(&executable, 256 << 20)?.1);
    let normal_ids = image_ids(&normal);
    let marked_ids = image_ids(&marked);
    let mut artifacts = BTreeMap::<String, Vec<u8>>::from([
        ("scene.png".into(), normal.png),
        ("clashes.png".into(), marked.png),
        ("plan.svg".into(), plan.svg.into_bytes()),
        ("scene-object-ids.bin".into(), normal_ids),
        ("clashes-object-ids.bin".into(), marked_ids),
        ("clashes.json".into(), json_bytes(&clashes_json)?),
        ("collision-audit.json".into(), json_bytes(&collision_audit)?),
        ("scene-manifest.json".into(), json_bytes(&scene_manifest)?),
        ("project.native.json".into(), native),
    ]);
    if !normal_flags.is_empty() {
        artifacts.insert("scene-pixel-flags.bin".into(), normal_flags);
    }
    if !marked_flags.is_empty() {
        artifacts.insert("clashes-pixel-flags.bin".into(), marked_flags);
    }
    if let Some(plan) = &joint_plan_result {
        artifacts.insert("joint-plan.json".into(),json_bytes(&safe_json_ids(json!({"schema_version":1,
            "mode":plan.mode,"document_uuid":document.document_uuid.to_string(),"document_revision":document.revision(),
            "result_document_fingerprint":document_fp,"previews":plan.previews,"committed_receipt_count":plan.records.len(),
            "candidate_staging_isolated":true,"physical_analysis_invoked":false,"engineering_approval":false})))?);
    }
    let joint_snapshot = if document.structural_configurator().current().is_some() {
        Some(
            document
                .joint_geometry_snapshot(&ai_revit_core::JointGeometryOptions::default())
                .map_err(|e| e.to_string())?,
        )
    } else {
        None
    };
    artifacts.insert("joint-index.json".into(),json_bytes(&safe_json_ids(json!({"schema_version":1,
        "document_uuid":document.document_uuid.to_string(),"document_revision":document.revision(),
        "document_fingerprint":document_fp,"joint_domain":document.joints(),"derived_geometry_snapshot":joint_snapshot,
        "physical_mass_binding_status":document.physical_mass_binding_status(),"engineering_approval":false})))?);
    if let Some(disposition) = &collision_disposition {
        artifacts.insert(
            "collision-disposition.json".into(),
            json_bytes(&safe_json_ids(disposition.clone()))?,
        );
    }
    if artifacts
        .values()
        .any(|v| v.len() > file_io::MAX_ARTIFACT_BYTES)
        || artifacts.values().map(Vec::len).sum::<usize>() > 256 << 20
    {
        return Err("output bundle byte budget exceeded".into());
    }
    let hashes: BTreeMap<_, _> = artifacts
        .iter()
        .map(|(name, data)| {
            (
                name.clone(),
                json!({"bytes":data.len(),"sha256":sha256(data)}),
            )
        })
        .collect();
    let receipt = json!({"schema_version":1,"execution_status":"completed","request_sha256":sha256(&request_bytes),
        "pipeline_version":"ai-revit-direct/1","package_version":env!("CARGO_PKG_VERSION"),
        "invocation":std::env::args_os().map(|s|s.to_string_lossy().into_owned()).collect::<Vec<_>>(),
        "document_uuid":document.document_uuid.to_string(),"document_revision":document.revision(),"document_fingerprint":document_fp,
        "scene_fingerprint":scene_fp,"process_id":std::process::id(),"executable_sha256":executable_hash,
        "compiled_source_manifest_sha256":source_manifest,"runtime_manifest_supplied":manifest_path.is_some(),
        "command_chain_mode":chain_mode,"commands":command_records,"input_document_fingerprint":original_fingerprint,
        "history_action":request.history_action,"history_receipt":history_receipt,
        "input_project":opened.source.as_ref().map(|(path,hash)|json!({"path":path,"sha256":hash,"bytes_preserved":true})),
        "outputs":hashes,"receipt_hash_policy":"bind this receipt externally; its outputs table deliberately excludes itself",
        "renderer":"bounded_cpu","gui_launched":false,"gpu_required":false,"llm_required":false,
        "clash_geometry_scope":request.clashes.geometry_scope,
        "collision_baseline_input":checked_baseline.as_ref().map(|b|&b.evidence),
        "clash_scope_complete":clash_scope_complete,"geometry_check_status":if clash_scope_complete { "verified_diagnostic_closed_triangle_meshes" } else { "partial_unverified_objects_or_pairs" },
        "structural_solver_invoked":false,"engineering_approval":false,"source_binding_scope":"declared compiled manifest plus actual executable bytes; no full compiler/OS input tracing"});
    let receipt_bytes = json_bytes(&receipt)?;
    if artifacts.values().map(Vec::len).sum::<usize>() + receipt_bytes.len() > 256 << 20 {
        return Err("output bundle including receipt exceeds byte budget".into());
    }
    let project_bytes = artifacts
        .remove("project.native.json")
        .ok_or("project output was not staged")?;
    std::fs::create_dir(&output).map_err(|e| format!("cannot claim new output directory: {e}"))?;
    for (name, bytes) in &artifacts {
        file_io::write_new(&output.join(name), bytes)?;
    }
    file_io::write_new(&output.join("project.native.json"), &project_bytes)?;
    // A success receipt is the final publication marker, never a promise that
    // later writes will succeed. Partial attempts have no success receipt.
    file_io::write_new(&output.join("execution-receipt.json"), &receipt_bytes)?;
    Ok(
        json!({"status":"completed","output":output,"document_revision":document.revision(),
        "document_fingerprint":document_fp,"scene_fingerprint":scene_fp,"files":artifacts.len()+2,"clash_scope_complete":clash_scope_complete,
        "visible_objects":normal.stats.visible_ids.len(),"non_background_pixels":normal.stats.non_background_pixels,
        "classification_counts":classification_counts,"geometry_only":true,"engineering_approval":false}),
    )
}
