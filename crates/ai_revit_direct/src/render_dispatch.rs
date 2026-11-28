//! Presentation uses the same complete scene; focus never changes clash input.
use crate::request::{Projection, RenderFocus, RenderRequest, ViewPreset};
use ai_revit_core::Document;
use cad_render_core::{
    CadEdgeMode, CadProjection, CadStyle, CadViewPreset, RenderOptions, RenderedImage,
};
use cad_scene_core::{SceneManifest, SourceIdentity, StructuralSourceKind};
use std::collections::BTreeSet;
use viewer_core::{Aabb, Camera, ObjectId, Scene, Vec3};

pub fn source_geometry_quality(document: &Document, source: &SourceIdentity) -> serde_json::Value {
    match source {
        SourceIdentity::Structural {
            building_id,
            kind: StructuralSourceKind::Member,
            semantic_id,
        } => {
            let profile = document
                .structural_configurator()
                .current()
                .filter(|s| s.building.id == *building_id)
                .and_then(|s| {
                    s.generated
                        .members
                        .get(semantic_id)
                        .and_then(|m| s.generated.profiles.iter().find(|p| p.id == m.profile_id))
                });
            let admitted = profile.is_some_and(|p| {
                p.physical_admission.is_some()
                    && structural_configurator::validate_physical_profile_admission(p).is_ok()
            });
            serde_json::json!({"representation":"idealized_profile_triangle_mesh_not_brep",
                "physical_steel_profile_admission":if admitted {"EXPLICIT_GEOMETRY_ONLY_ADMISSION"} else {"NOT_ADMITTED_DISPLAY_DIMENSIONS"},
                "profile_id":profile.map(|p|&p.id),"admission":profile.and_then(|p|p.physical_admission.as_ref()),
                "engineering_capacity":"NOT_VERIFIED","exact_source_solid_equivalence":false})
        }
        SourceIdentity::JointComponent { .. } => serde_json::json!({
            "representation":"constructed_joint_prism_triangle_mesh_not_brep",
            "physical_steel_profile_admission":"NOT_APPLICABLE_COMPONENT_RECIPE",
            "engineering_capacity":"NOT_VERIFIED","exact_source_solid_equivalence":false}),
        _ => serde_json::json!({"representation":"diagnostic_display_triangle_mesh_not_brep",
            "physical_steel_profile_admission":"NOT_APPLICABLE_NON_MEMBER",
            "engineering_capacity":"NOT_VERIFIED","exact_source_solid_equivalence":false}),
    }
}

/// A caller-supplied collision label must identify this exact typed pair in
/// either the current measured report or the hash-checked historical ledger.
pub fn validate_collision_focus(
    document: &Document,
    manifest: &SceneManifest,
    report: &clash_core::ClashReport,
    request: &RenderRequest,
    baseline: Option<&serde_json::Value>,
) -> Result<(), String> {
    let Some(RenderFocus::SourcePair {
        source_a,
        source_b,
        collision_id: Some(id),
    }) = &request.focus
    else {
        return Ok(());
    };
    let pair = crate::km_audit::source_pair_key(source_a, source_b)?;
    let current_id = crate::km_audit::baseline_id(
        &document.document_uuid.to_string(),
        document.revision(),
        &pair,
    );
    let measured = report.findings.iter().any(|f| {
        let (Some(a), Some(b)) = (
            manifest.objects.get(&f.object_a),
            manifest.objects.get(&f.object_b),
        ) else {
            return false;
        };
        crate::km_audit::source_pair_key(&a.source, &b.source).is_ok_and(|p| p == pair)
    });
    if measured && *id == current_id {
        return Ok(());
    }
    let historical = baseline.is_some_and(|ledger| {
        ledger["source_document_uuid"].as_str() == Some(document.document_uuid.to_string().as_str())
            && ["rows", "conditional_joint_inventory"].iter().any(|key| {
                ledger
                    .get(key)
                    .and_then(|v| v.as_array())
                    .is_some_and(|rows| {
                        rows.iter().any(|r| {
                            r.get("collision_id").and_then(|v| v.as_str()) == Some(id.as_str())
                                && r.get("source_pair_key").and_then(|v| v.as_str())
                                    == Some(pair.as_str())
                        })
                    })
            })
    });
    if historical {
        Ok(())
    } else {
        Err("collision focus ID does not bind the supplied measured source pair".into())
    }
}

pub struct RenderSetup {
    pub camera: Camera,
    pub vertical_span_m: f64,
    pub focus_ids: Option<BTreeSet<ObjectId>>,
    pub metadata: serde_json::Value,
}
pub struct RenderProduct {
    pub image: RenderedImage,
    pub flags: Vec<u8>,
    pub quality: serde_json::Value,
}

pub fn setup(
    document: &Document,
    manifest: &SceneManifest,
    request: &RenderRequest,
) -> Result<RenderSetup, String> {
    let mut ids = BTreeSet::new();
    let mut bounds: Option<Aabb> = None;
    if let Some(focus) = &request.focus {
        let index = crate::source_index(&manifest.objects);
        match focus {
            RenderFocus::Joint {
                joint_id,
                context_radius_m,
            } => {
                let inspection = document
                    .inspect_joint(*joint_id, &ai_revit_core::JointGeometryOptions::default())
                    .map_err(|e| e.to_string())?;
                for member in &inspection.joint.definition.members {
                    let matched = crate::matching_ids(
                        &index,
                        &SourceIdentity::Structural {
                            building_id: member.building_id.clone(),
                            kind: StructuralSourceKind::Member,
                            semantic_id: member.member_id.clone(),
                        },
                    );
                    if matched.len() != 1 {
                        return Err(format!(
                            "joint focus requires exactly one current object for connected member {}",
                            member.member_id
                        ));
                    }
                    ids.extend(matched);
                }
                for (id, binding) in &manifest.objects {
                    if let SourceIdentity::JointComponent { component_id, .. } = &binding.source {
                        if component_id.joint_id() == *joint_id {
                            ids.insert(*id);
                            bounds =
                                Some(bounds.map_or(binding.world_bounds, |b| {
                                    b.union(binding.world_bounds)
                                }));
                        }
                    }
                }
                let b = bounds.ok_or("joint focus has no actual component geometry")?;
                let r = *context_radius_m;
                bounds = Some(Aabb {
                    min: b.min - Vec3::new(r, r, r),
                    max: b.max + Vec3::new(r, r, r),
                });
            }
            RenderFocus::SourcePair {
                source_a, source_b, ..
            } => {
                for source in [source_a, source_b] {
                    let matched = crate::matching_ids(&index, source);
                    if matched.len() != 1 {
                        return Err("collision focus requires two unique actual sources".into());
                    }
                    let id = matched[0];
                    ids.insert(id);
                    let b = manifest.objects[&id].world_bounds;
                    bounds = Some(bounds.map_or(b, |prior| prior.union(b)));
                }
            }
        }
    }
    if request.focus.is_some() && ids.is_empty() {
        return Err("focus selects no actual geometry".into());
    }
    let fitted = cad_scene_core::fit_orthographic_camera(
        manifest,
        &request.fit,
        request.width,
        request.height,
    )
    .map_err(|e| e.to_string())?;
    let target_bounds = bounds.unwrap_or(fitted.bounds);
    let (camera, span) = if request.focus.is_some() || request.preset.is_some() {
        if matches!(request.projection, Projection::PerspectiveIsometric) {
            return Err("custom focus/preset perspective fit is not verified; use orthographic or the existing perspective Building fit".into());
        }
        let preset = match request.preset.unwrap_or(ViewPreset::Isometric) {
            ViewPreset::Front => CadViewPreset::Front,
            ViewPreset::Side => CadViewPreset::Side,
            ViewPreset::Plan => CadViewPreset::Plan,
            ViewPreset::Isometric => CadViewPreset::Isometric,
        };
        let fitted = cad_render_core::fit_cad_camera(
            target_bounds,
            preset,
            request.width,
            request.height,
            1.12,
        )
        .map_err(|e| e.to_string())?;
        (fitted.camera, fitted.vertical_span_m)
    } else {
        match request.projection {
            Projection::OrthographicIsometric => (fitted.camera, fitted.vertical_span_m),
            Projection::PerspectiveIsometric => (
                cad_scene_core::fit_camera(manifest, &request.fit, request.width, request.height)
                    .map_err(|e| e.to_string())?,
                fitted.vertical_span_m,
            ),
        }
    };
    let span = request.vertical_span_m.unwrap_or(span);
    let metadata = serde_json::json!({"focus":request.focus,"preset":request.preset,"focus_bounds_m":target_bounds,
        "isolate_focus":request.isolate_focus,"clash_scope_unchanged":true,
        "joint_crop":"actual component bounds plus explicit metre context; connected members remain actual unclipped model bodies",
        "collision_crop":"whole actual pair bounds; no fabricated penetration witness"});
    Ok(RenderSetup {
        camera,
        vertical_span_m: span,
        focus_ids: request.focus.as_ref().map(|_| ids),
        metadata,
    })
}

pub fn display_scene(scene: &Scene, setup: &RenderSetup, request: &RenderRequest) -> Scene {
    let mut result = Scene::new();
    for object in scene.objects() {
        let mut copied = crate::copy_object(object);
        if request.isolate_focus {
            copied.visible &= setup
                .focus_ids
                .as_ref()
                .is_some_and(|ids| ids.contains(&object.object_id));
        }
        if request
            .cad_quality
            .as_ref()
            .is_some_and(|quality| quality.force_opaque)
        {
            copied.color[3] = 1.0;
        }
        result.insert(copied);
    }
    result
}

pub fn render(
    scene: &Scene,
    setup: &RenderSetup,
    request: &RenderRequest,
    options: &RenderOptions,
) -> Result<RenderProduct, String> {
    if let Some(quality) = &request.cad_quality {
        let style = CadStyle {
            projection: match request.projection {
                Projection::OrthographicIsometric => CadProjection::Orthographic {
                    vertical_span_m: setup.vertical_span_m,
                },
                Projection::PerspectiveIsometric => CadProjection::Perspective,
            },
            aa_grid: quality.aa_grid,
            edge_mode: if quality.edges {
                CadEdgeMode::Feature
            } else {
                CadEdgeMode::Off
            },
            edge_width_px: quality.edge_width_px,
            ..Default::default()
        };
        let frame = cad_render_core::render_cad(scene, &setup.camera, options, &style)
            .map_err(|e| e.to_string())?;
        let metadata = serde_json::json!({"mode":"cad_opaque_feature_edges","aa_grid":frame.aa_grid,
            "aggregate_pixel_tests":frame.aggregate_pixel_tests,"edge_candidates":frame.edge_candidates,
            "nonmanifold_edges":frame.nonmanifold_edges,"pixel_id_policy":"independently_sampled_center_ray_not_unique_blended_pixel_owner",
            "flags_encoding":"u8 bit0 mixed AA ownership incl background; bit1 edge coverage",
            "labels":"NOT_IMPLEMENTED","transparency":"UNSUPPORTED_IN_THIS_INCREMENT"});
        Ok(RenderProduct {
            image: frame.image,
            flags: frame.pixel_flags,
            quality: metadata,
        })
    } else {
        let image = match request.projection {
            Projection::OrthographicIsometric => cad_render_core::render_orthographic(
                scene,
                &setup.camera,
                setup.vertical_span_m,
                options,
            ),
            Projection::PerspectiveIsometric => {
                cad_render_core::render(scene, &setup.camera, options)
            }
        }
        .map_err(|e| e.to_string())?;
        Ok(RenderProduct {
            image,
            flags: Vec::new(),
            quality: serde_json::json!({"mode":"legacy_opaque_diagnostic","pixel_id_policy":"nearest_geometry_pixel_owner"}),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn collision_label_requires_exact_pair_and_same_document_ledger() {
        let document = Document::new("synthetic focus binding").unwrap();
        let mut cache = ai_revit_geometry::GeometryCache::new();
        let built =
            cad_scene_core::build_document_scene(&document, &mut cache, &Default::default())
                .unwrap();
        let report = clash_core::analyze_scene(&Scene::new(), &Default::default(), &[]).unwrap();
        let a = SourceIdentity::Bim {
            element_id: ai_revit_core::ElementId::new(1),
        };
        let b = SourceIdentity::Bim {
            element_id: ai_revit_core::ElementId::new(2),
        };
        let pair = crate::km_audit::source_pair_key(&a, &b).unwrap();
        let mut request = RenderRequest::default();
        request.focus = Some(RenderFocus::SourcePair {
            source_a: a,
            source_b: b,
            collision_id: Some("retained-baseline-id".into()),
        });
        assert!(
            validate_collision_focus(&document, &built.manifest, &report, &request, None).is_err()
        );
        let mut ledger = serde_json::json!({"source_document_uuid":document.document_uuid.to_string(),
            "rows":[{"collision_id":"retained-baseline-id","source_pair_key":pair}]});
        assert!(
            validate_collision_focus(&document, &built.manifest, &report, &request, Some(&ledger))
                .is_ok()
        );
        let mut conditional = ledger.clone();
        conditional["conditional_joint_inventory"] = conditional["rows"].take();
        conditional["rows"] = serde_json::json!([]);
        assert!(
            validate_collision_focus(
                &document,
                &built.manifest,
                &report,
                &request,
                Some(&conditional)
            )
            .is_ok()
        );
        ledger["rows"][0]["source_pair_key"] = serde_json::json!("different");
        assert!(
            validate_collision_focus(&document, &built.manifest, &report, &request, Some(&ledger))
                .is_err()
        );
        ledger["rows"][0]["source_pair_key"] = serde_json::json!(pair);
        ledger["source_document_uuid"] = serde_json::json!("foreign-document");
        assert!(
            validate_collision_focus(&document, &built.manifest, &report, &request, Some(&ledger))
                .is_err()
        );
    }
}
