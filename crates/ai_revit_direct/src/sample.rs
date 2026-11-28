//! Deterministic synthetic request construction, not a renderer or golden oracle.
use crate::request::{DirectRequest, JointRequest, ProjectInput};
use ai_revit_core::{
    ClassDef, Command, Document, ElementCategory, ElementKind, Point2,
    StructuralConfiguratorCommand, WallSpec,
};
use cad_command_core::{CommandBatch, apply_batches};
use cad_scene_core::{SourceIdentity, StructuralSourceKind};
use std::collections::BTreeMap;

fn batch(id: &str, revision: u64, commands: Vec<Command>) -> CommandBatch {
    CommandBatch {
        version: 1,
        command_id: id.into(),
        expected_revision: revision,
        expected_fingerprint: None,
        commands,
    }
}

pub fn obstruction(y: f64) -> WallSpec {
    WallSpec {
        start: Point2::new(2.0, y),
        end: Point2::new(4.0, y),
        base_elevation_m: 107.2,
        height_m: 1.5,
        thickness_m: 0.25,
    }
}

pub fn demo_request(variant: &str) -> Result<DirectRequest, String> {
    if !matches!(variant, "before" | "after" | "height") {
        return Err("demo variant is before, after or height".into());
    }
    let mut bootstrap = ai_revit_core::geo_foundation_demo_commands().map_err(|e| e.to_string())?;
    for command in &mut bootstrap {
        if let Command::StructuralConfigurator(
            StructuralConfiguratorCommand::UpdateBuildingAndRegenerate { building, .. },
        ) = command
        {
            for profile in &mut building.profiles {
                let (b, h, tw, tf): (f64, f64, f64, f64) = (0.2, 0.3, 0.012, 0.02);
                profile.visualization = Some(structural_configurator::ProfileVisual {
                    width_m: b,
                    depth_m: h,
                    web_thickness_m: tw,
                    flange_thickness_m: tf,
                });
                profile.area_m2 = 2.0 * b * tf + (h - 2.0 * tf) * tw;
                profile.iy_m4 = (b * h.powi(3) - (b - tw) * (h - 2.0 * tf).powi(3)) / 12.0;
                profile.iz_m4 = 2.0 * tf * b.powi(3) / 12.0 + (h - 2.0 * tf) * tw.powi(3) / 12.0;
                profile.torsional_constant_m4 =
                    (2.0 * b * tf.powi(3) + (h - 2.0 * tf) * tw.powi(3)) / 3.0;
                profile.name = "SYNTHETIC manual I200x300 diagnostic profile".into();
                profile.provenance = structural_configurator::Provenance::Synthetic {
                    note:"Explicit geometry and elementary synthetic section properties for rendering/clash diagnostics; no catalogue, strength, buckling or design approval".into() };
            }
        }
    }
    let mut batches = vec![
        batch("synthetic-geo-foundation-steel", 0, bootstrap),
        batch(
            "synthetic-deliberate-obstruction",
            1,
            vec![
                Command::DefineClass(ClassDef::new(
                    "direct.synthetic.wall",
                    "Synthetic obstruction",
                    ElementCategory::Wall,
                )),
                Command::CreateElement {
                    name: "DIRECT deliberate obstruction".into(),
                    class_id: "direct.synthetic.wall".into(),
                    kind: ElementKind::Wall(obstruction(0.0)),
                    properties: BTreeMap::new(),
                },
            ],
        ),
    ];
    if variant != "before" {
        let base = Document::new("SYNTHETIC direct diagnostic").map_err(|e| e.to_string())?;
        let staged = apply_batches(&base, &batches, false).map_err(|e| e.to_string())?;
        let element_id = staged
            .document
            .elements()
            .find(|e| e.name == "DIRECT deliberate obstruction")
            .ok_or("synthetic obstruction was not created by the core")?
            .id;
        batches.push(batch(
            "correct-obstruction-without-deleting-members",
            2,
            vec![Command::UpdateElement {
                element_id,
                kind: ElementKind::Wall(obstruction(-3.0)),
            }],
        ));
        if variant == "height" {
            let current = staged
                .document
                .structural_configurator()
                .current()
                .ok_or("configured source missing")?;
            let mut building = current.building.clone();
            let section_a = building
                .sections
                .iter()
                .find(|s| s.id.as_str() == "A")
                .ok_or("section A missing")?;
            let eave = section_a.roof.eave_abs_m + 1.0;
            structural_configurator::set_section_eave(
                &mut building,
                "A",
                eave,
                structural_configurator::RoofHeightUpdate::PreserveRise,
            )
            .map_err(|e| e.to_string())?;
            batches.push(batch(
                "section-a-height-7-to-8",
                3,
                vec![Command::StructuralConfigurator(
                    StructuralConfiguratorCommand::UpdateBuildingAndRegenerate {
                        building,
                        foundation_groups: current.foundation_groups.values().cloned().collect(),
                    },
                )],
            ));
        }
    }
    let base = Document::new("SYNTHETIC direct diagnostic").map_err(|e| e.to_string())?;
    let staged = apply_batches(&base, &batches, false).map_err(|e| e.to_string())?;
    let current = staged
        .document
        .structural_configurator()
        .current()
        .ok_or("generated fixture is absent")?;
    let declared = legacy_joint_assumptions(current);
    let mut clashes = crate::request::ClashRequest::default();
    clashes.geometry_scope = crate::request::ClashGeometryScope::DiagnosticClosedTriangleMeshes;
    clashes.explicit_joints = declared;
    Ok(DirectRequest {
        collision_baseline: None,
        joint_plan: None,
        history_action: None,
        schema_version: 1,
        project: ProjectInput::New {
            name: "SYNTHETIC direct diagnostic".into(),
        },
        batches,
        scene: cad_scene_core::SceneBuildOptions {
            structural_frame_only: true,
            show_geo_terrain: false,
            ..Default::default()
        },
        render: Default::default(),
        clashes,
    })
}

/// Historical explicit synthetic assumptions; never actual Document KM joints.
pub fn legacy_joint_assumptions(
    current: &ai_revit_core::ConfiguredBuildingState,
) -> Vec<JointRequest> {
    let mut declared = Vec::new();
    // These are explicit SYNTHETIC input assumptions in the emitted request,
    // not a general automatic suppression rule in the clash engine. Underlying
    // intersections remain in each finding, and overlap outside this small
    // declared node region is not exempted.
    for node in current.generated.nodes.values() {
        let incident: Vec<_> = current
            .generated
            .members
            .values()
            .filter(|m| m.start == node.id || m.end == node.id)
            .collect();
        for i in 0..incident.len() {
            for j in i + 1..incident.len() {
                let source = |member: &structural_configurator::GeneratedMember| {
                    SourceIdentity::Structural {
                        building_id: current.building.id.clone(),
                        kind: StructuralSourceKind::Member,
                        semantic_id: member.id.clone(),
                    }
                };
                let p = node.position_m;
                let r = 0.35;
                declared.push(JointRequest { source_a:source(incident[i]),source_b:source(incident[j]),
                connection_id:format!("SYNTHETIC_DECLARED_NODE_JOINT_{:04}",declared.len()+1),
                allowed_contact_region:Some(viewer_core::Aabb { min:viewer_core::Vec3::new(p[0]-r,p[1]-r,p[2]-r),max:viewer_core::Vec3::new(p[0]+r,p[1]+r,p[2]+r) }),
                source_node_id:Some(node.id.clone()),
                assumption:Some("SYNTHETIC_ASSUMPTION: declared fabrication contact at this exact shared source node, confined to a 0.35 m half-extent region; no connection capacity, weld, bolt or structural safety verification".into()) });
            }
        }
    }
    declared
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn demo_uses_real_document_commands_and_explicit_profile_geometry() {
        let request = demo_request("height").unwrap();
        let doc = Document::new("SYNTHETIC direct diagnostic").unwrap();
        let run = apply_batches(&doc, &request.batches, false).unwrap();
        let source = run.document.structural_configurator().current().unwrap();
        let a = source
            .building
            .sections
            .iter()
            .find(|s| s.id.as_str() == "A")
            .unwrap();
        let b = source
            .building
            .sections
            .iter()
            .find(|s| s.id.as_str() == "B")
            .unwrap();
        assert!((a.roof.eave_abs_m - a.roof.base_abs_m - 8.0).abs() < 1e-10);
        assert!((b.roof.eave_abs_m - b.roof.base_abs_m - 4.2).abs() < 1e-10);
        assert!(
            source
                .building
                .profiles
                .iter()
                .all(|p| p.visualization.is_some())
        );
        assert_eq!(run.document.elements().count(), 1);
        let wall = run.document.elements().next().unwrap();
        assert!(matches!(&wall.kind,ElementKind::Wall(w) if w.start.y == -3.0));
        assert!(run.document.geo_foundation().layout().is_some());
    }
}
