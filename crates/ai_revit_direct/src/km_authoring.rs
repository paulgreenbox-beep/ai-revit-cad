//! Typed request authoring for the isolated synthetic KM fixture. No input write.
use crate::request::{DirectRequest, ProjectInput};
use ai_revit_core::{Command, Document, StructuralConfiguratorCommand};
use cad_command_core::{CommandBatch, document_fingerprint};
use std::path::Path;
use structural_configurator::{
    PhysicalProfileAdmission, PhysicalProfileAdmissionScope, PhysicalProfileDimensionSource,
    PhysicalProfileShape, Provenance,
};

fn fixture_next_eave(base_m: f64, eave_m: f64) -> Result<f64, String> {
    if !base_m.is_finite() || !eave_m.is_finite() || (eave_m - base_m - 7.0).abs() > 1e-6 {
        return Err("KM_FIXTURE_HEIGHT_TRANSITION_NOT_SUPPORTED: retained synthetic joint sizing is checked only for 7 m to 8 m; another height needs regenerated and independently checked joint parameters".into());
    }
    Ok(eave_m + 1.0)
}

pub fn emit(project_path: &Path, action: &str) -> Result<DirectRequest, String> {
    let (path, bytes) =
        crate::file_io::read_bounded(project_path, crate::file_io::MAX_PROJECT_BYTES)?;
    let document = Document::from_json_str(
        std::str::from_utf8(&bytes).map_err(|_| "native project is not UTF8")?,
    )
    .map_err(|e| e.to_string())?;
    let current = document
        .structural_configurator()
        .current()
        .ok_or("no configured building")?;
    // Authoring presets are deliberately confined to synthetic data. Generic
    // manual typed commands remain a separate, explicitly reviewed API path.
    if current
        .building
        .profiles
        .iter()
        .any(|p| !matches!(p.provenance, Provenance::Synthetic { .. }))
    {
        return Err("KM example authoring requires exclusively synthetic profiles".into());
    }
    let fp = document_fingerprint(&document).map_err(|e| e.to_string())?;
    let mut request = DirectRequest {
        schema_version: 1,
        project: ProjectInput::Open {
            path,
            sha256: crate::sha256(&bytes),
            document_uuid: document.document_uuid.to_string(),
            revision: document.revision(),
            document_fingerprint: fp.clone(),
        },
        batches: Vec::new(),
        collision_baseline: None,
        joint_plan: None,
        history_action: None,
        scene: cad_scene_core::SceneBuildOptions {
            structural_frame_only: true,
            show_geo_terrain: false,
            ..Default::default()
        },
        render: Default::default(),
        clashes: Default::default(),
    };
    request.clashes.geometry_scope =
        crate::request::ClashGeometryScope::DiagnosticClosedTriangleMeshes;
    request.clashes.explicit_joints = crate::sample::legacy_joint_assumptions(current);
    request.render.cad_quality = Some(Default::default());
    request.render.width = 1000;
    request.render.height = 750;
    match action {
        "admit" | "height" => {
            let mut building = current.building.clone();
            if action == "admit" {
                for profile in &mut building.profiles {
                    let visual = profile
                        .visualization
                        .as_ref()
                        .ok_or("missing existing dimensions")?;
                    profile.physical_admission = Some(PhysicalProfileAdmission {
                        shape: PhysicalProfileShape::IdealizedIWithoutFillets,
                        dimension_source: PhysicalProfileDimensionSource::ExistingVisualization,
                        dimensions_fingerprint:
                            structural_configurator::physical_profile_dimensions_fingerprint(visual),
                        provenance: profile.provenance.clone(),
                        scope: PhysicalProfileAdmissionScope::GeometryOnly,
                    });
                }
            } else {
                let section = building
                    .sections
                    .iter()
                    .find(|s| s.id.as_str() == "A")
                    .ok_or("section A absent")?;
                let eave = fixture_next_eave(section.roof.base_abs_m, section.roof.eave_abs_m)?;
                structural_configurator::set_section_eave(
                    &mut building,
                    "A",
                    eave,
                    structural_configurator::RoofHeightUpdate::PreserveRise,
                )
                .map_err(|e| e.to_string())?;
            }
            request.batches.push(CommandBatch {
                version: 1,
                command_id: format!("synthetic-km-{action}-revision-{}", document.revision()),
                expected_revision: document.revision(),
                expected_fingerprint: Some(fp),
                commands: vec![Command::StructuralConfigurator(
                    StructuralConfiguratorCommand::UpdateBuildingAndRegenerate {
                        building,
                        foundation_groups: current.foundation_groups.values().cloned().collect(),
                    },
                )],
            });
            // Height edits move the old hypothetical contact regions too.
            if action == "height" {
                let staged = cad_command_core::apply_batches(&document, &request.batches, true)
                    .map_err(|e| e.to_string())?;
                request.clashes.explicit_joints = crate::sample::legacy_joint_assumptions(
                    staged.document.structural_configurator().current().unwrap(),
                );
            }
        }
        "joints" | "preview" => {
            let definitions = crate::km_templates::template_definitions(&document)?;
            request.joint_plan = Some(crate::joint_plan::JointPlanRequest {
                command_id: format!("synthetic-three-km-revision-{}", document.revision()),
                expected_revision: document.revision(),
                expected_fingerprint: fp,
                mode: if action == "preview" {
                    crate::joint_plan::JointPlanMode::Preview
                } else {
                    crate::joint_plan::JointPlanMode::Commit
                },
                operations: definitions
                    .into_iter()
                    .map(|definition| km_joint_core::JointCommand::Generate { definition })
                    .collect(),
            });
        }
        "inspect" => {}
        "undo" => request.history_action = Some(crate::request::HistoryAction::Undo),
        "redo" => request.history_action = Some(crate::request::HistoryAction::Redo),
        _ => {
            return Err(
                "KM authoring action must be admit, joints, preview, height or inspect".into(),
            );
        }
    }
    crate::request::decode_request(&serde_json::to_vec(&request).map_err(|e| e.to_string())?)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn convenience_height_edit_refuses_repeated_or_unverified_transitions() {
        assert!((fixture_next_eave(99.8, 106.8).unwrap() - 107.8).abs() < 1e-9);
        for (base, eave) in [
            (99.8, 107.8),
            (99.8, 108.8),
            (0.0, 10.0),
            (f64::NAN, 7.0),
            (0.0, f64::INFINITY),
        ] {
            assert!(
                fixture_next_eave(base, eave)
                    .unwrap_err()
                    .contains("KM_FIXTURE_HEIGHT_TRANSITION_NOT_SUPPORTED")
            );
        }
    }
}
