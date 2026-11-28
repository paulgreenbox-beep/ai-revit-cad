//! Source-bound, atomic staging for typed joint command plans.
//!
//! This module owns no persistence or file I/O. `Preview` uses the real Core
//! preview and command paths against an isolated candidate chain, then returns
//! the unchanged input document with previews labelled `CandidateOnly`.
//! `Commit` returns the staged native document and Core's actual receipts only
//! after the complete plan succeeds. Neither mode computes forces or analysis.

use ai_revit_core::{
    Command, Document, JointGeometryOptions, JointGeometrySnapshot, JointPreviewBinding,
};
use cad_command_core::{AppliedBatch, COMMAND_BATCH_VERSION, CommandBatch, document_fingerprint};
use km_joint_core::JointCommand;
use serde::{Deserialize, Serialize};

/// A bounded, source-bound sequence of joint edits.
///
/// The fingerprint is mandatory in both modes. Each operation receives its
/// own deterministic Core command ID derived from `command_id` and its
/// zero-based sequence position.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JointPlanRequest {
    pub command_id: String,
    pub expected_revision: u64,
    pub expected_fingerprint: String,
    pub mode: JointPlanMode,
    pub operations: Vec<JointCommand>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JointPlanMode {
    Preview,
    Commit,
}

/// Describes whether a returned geometry snapshot is only a candidate or is
/// represented by a committed Core receipt in the returned document.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JointPreviewDisposition {
    CandidateOnly,
    Committed,
}

/// One actual Core preview made against the sequential candidate state.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct JointPlanPreview {
    /// Zero-based operation index in the submitted request.
    pub step_index: usize,
    pub command_id: String,
    pub disposition: JointPreviewDisposition,
    pub source_revision: u64,
    pub source_fingerprint: String,
    pub candidate_revision: u64,
    pub candidate_fingerprint: String,
    pub binding: JointPreviewBinding,
    pub snapshot: JointGeometrySnapshot,
}

/// An all-or-nothing result. Preview runs have the unchanged input document
/// and an empty `records` list; commit runs contain all Core receipts.
#[derive(Clone, Debug, Serialize)]
pub struct JointPlanRun {
    pub mode: JointPlanMode,
    pub document: Document,
    pub previews: Vec<JointPlanPreview>,
    pub records: Vec<AppliedBatch>,
}

const MAX_PLAN_ID_BYTES: usize = 80;
const MAX_PLAN_OPERATIONS: usize = 128;
const FINGERPRINT_HEX_LENGTH: usize = 64;

/// Validates and stages a joint plan on a private document clone.
///
/// Both source revision and canonical native-document SHA-256 must match the
/// request before cloning. Every operation is previewed on the current staged
/// state and then submitted through `cad_command_core::apply_batches`, which
/// validates the preview binding and commits the typed native command. Any
/// failure drops the whole candidate chain and returns no partial document or
/// receipt.
pub fn apply_joint_plan(
    original: &Document,
    request: &JointPlanRequest,
) -> Result<JointPlanRun, String> {
    validate_request(request)?;

    if original.revision() != request.expected_revision {
        return Err(format!(
            "joint plan source revision mismatch: expected {}, actual {}",
            request.expected_revision,
            original.revision()
        ));
    }
    let original_fingerprint =
        document_fingerprint(original).map_err(|error| format!("source fingerprint: {error}"))?;
    if original_fingerprint != request.expected_fingerprint {
        return Err("joint plan source fingerprint mismatch".into());
    }

    let mut staged = original.clone();
    let mut previews = Vec::with_capacity(request.operations.len());
    let mut records = Vec::with_capacity(request.operations.len());
    let mut preview_byte_budget = 64usize << 20;

    for (step_index, operation) in request.operations.iter().enumerate() {
        let step_number = step_index + 1;
        let command_id = format!("{}-joint-step-{:03}", request.command_id, step_number);
        let source_revision = staged.revision();
        let source_fingerprint = document_fingerprint(&staged).map_err(|error| {
            format!("joint plan step {step_number} source fingerprint: {error}")
        })?;

        let preview = staged
            .preview_joint_command(operation, source_revision, &JointGeometryOptions::default())
            .map_err(|error| format!("joint plan step {step_number} preview failed: {error}"))?;
        // Count serialization without allocating another snapshot-sized buffer.
        // This bounds retained cumulative preview evidence across the plan.
        struct BudgetWriter<'a>(&'a mut usize);
        impl std::io::Write for BudgetWriter<'_> {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                if bytes.len() > *self.0 {
                    return Err(std::io::Error::other(
                        "cumulative joint preview byte budget exceeded",
                    ));
                }
                *self.0 -= bytes.len();
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        serde_json::to_writer(BudgetWriter(&mut preview_byte_budget), &preview.snapshot)
            .map_err(|e| format!("joint plan preview evidence limit: {e}"))?;

        let batch = CommandBatch {
            version: COMMAND_BATCH_VERSION,
            command_id: command_id.clone(),
            expected_revision: source_revision,
            expected_fingerprint: Some(source_fingerprint.clone()),
            commands: vec![Command::Joints {
                command: operation.clone(),
                preview_binding: preview.binding.clone(),
            }],
        };
        let run = cad_command_core::apply_batches(&staged, &[batch], true).map_err(|error| {
            format!("joint plan step {step_number} Core commit failed: {error}")
        })?;
        let applied = run
            .records
            .into_iter()
            .next()
            .ok_or_else(|| format!("joint plan step {step_number} produced no Core receipt"))?;
        if applied.receipt.replayed {
            return Err(format!(
                "joint plan step {step_number} was rejected as a replayed Core command; no new candidate commit was made"
            ));
        }

        previews.push(JointPlanPreview {
            step_index,
            command_id,
            disposition: match request.mode {
                JointPlanMode::Preview => JointPreviewDisposition::CandidateOnly,
                JointPlanMode::Commit => JointPreviewDisposition::Committed,
            },
            source_revision: applied.revision_before,
            source_fingerprint: applied.fingerprint_before.clone(),
            candidate_revision: applied.revision_after,
            candidate_fingerprint: applied.fingerprint_after.clone(),
            binding: preview.binding,
            snapshot: preview.snapshot,
        });
        records.push(applied);
        staged = run.document;
    }

    let (document, records) = match request.mode {
        JointPlanMode::Preview => (original.clone(), Vec::new()),
        JointPlanMode::Commit => (staged, records),
    };

    Ok(JointPlanRun {
        mode: request.mode,
        document,
        previews,
        records,
    })
}

fn validate_request(request: &JointPlanRequest) -> Result<(), String> {
    if request.command_id.trim().is_empty()
        || request.command_id.len() > MAX_PLAN_ID_BYTES
        || !request.command_id.is_ascii()
    {
        return Err(format!(
            "joint plan command ID must be nonblank ASCII and at most {MAX_PLAN_ID_BYTES} bytes"
        ));
    }
    if !valid_fingerprint(&request.expected_fingerprint) {
        return Err(format!(
            "joint plan source fingerprint must be exactly {FINGERPRINT_HEX_LENGTH} lowercase hexadecimal characters"
        ));
    }
    if request.operations.is_empty() || request.operations.len() > MAX_PLAN_OPERATIONS {
        return Err(format!(
            "joint plan operation count must be in 1..={MAX_PLAN_OPERATIONS}"
        ));
    }
    Ok(())
}

fn valid_fingerprint(value: &str) -> bool {
    value.len() == FINGERPRINT_HEX_LENGTH
        && value
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ai_revit_core::StructuralConfiguratorCommand;
    use km_joint_core::{
        ComponentKey, ConnectedMemberRef, ContactEndpoint, DeclaredContact,
        JointComponentDefinition, JointDefinition, JointFamily, JointFrameBinding,
        JointGeometryScope, JointId, JointParameters, MemberEnd, MemberEndRef, MemberPreparation,
        PlaneRecipe, PlatePrism,
    };
    use std::collections::{BTreeMap, BTreeSet};
    use structural_configurator::{
        PhysicalProfileAdmission, PhysicalProfileAdmissionScope, PhysicalProfileDimensionSource,
        PhysicalProfileShape, ProfileVisual, Provenance,
    };

    fn source_document() -> Document {
        let mut commands = ai_revit_core::geo_foundation_demo_commands().unwrap();
        for command in &mut commands {
            if let Command::StructuralConfigurator(
                StructuralConfiguratorCommand::UpdateBuildingAndRegenerate { building, .. },
            ) = command
            {
                for profile in &mut building.profiles {
                    let visualization = ProfileVisual {
                        width_m: 0.2,
                        depth_m: 0.3,
                        web_thickness_m: 0.012,
                        flange_thickness_m: 0.02,
                    };
                    profile.visualization = Some(visualization.clone());
                    profile.physical_admission = Some(PhysicalProfileAdmission {
                        shape: PhysicalProfileShape::IdealizedIWithoutFillets,
                        dimension_source: PhysicalProfileDimensionSource::ExistingVisualization,
                        dimensions_fingerprint:
                            structural_configurator::physical_profile_dimensions_fingerprint(
                                &visualization,
                            ),
                        provenance: profile.provenance.clone(),
                        scope: PhysicalProfileAdmissionScope::GeometryOnly,
                    });
                }
            }
        }
        let original = Document::new("joint plan source-bound test").unwrap();
        let batch = CommandBatch {
            version: COMMAND_BATCH_VERSION,
            command_id: "joint-plan-test-source".into(),
            expected_revision: original.revision(),
            expected_fingerprint: None,
            commands,
        };
        cad_command_core::apply_batches(&original, &[batch], false)
            .unwrap()
            .document
    }

    fn generate_command(document: &Document) -> JointCommand {
        let current = document
            .structural_configurator()
            .current()
            .expect("configured source fixture");
        let member = current
            .generated
            .members
            .values()
            .next()
            .expect("generated member fixture");
        let connected = ConnectedMemberRef {
            building_id: current.building.id.clone(),
            member_id: member.id.clone(),
        };
        let anchor = MemberEndRef {
            member: connected.clone(),
            end: MemberEnd::Start,
        };
        let frame = JointFrameBinding {
            anchor: anchor.clone(),
        };
        let provenance = Provenance::Synthetic {
            note: "geometry-only joint-plan unit fixture".into(),
        };
        let key = ComponentKey::new("base_plate").unwrap();
        let prism = PlatePrism {
            frame: frame.clone(),
            axes_local: [[0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]],
            origin_mm: [0.0, 0.0, 0.0],
            polygon_mm: vec![
                [-100.0, -50.0],
                [100.0, -50.0],
                [100.0, 50.0],
                [-100.0, 50.0],
            ],
            thickness_mm: 10.0,
            material_id: member.material_id.clone(),
            provenance: provenance.clone(),
        };
        let mut components = BTreeMap::new();
        components.insert(key.clone(), JointComponentDefinition::Plate { prism });
        JointCommand::Generate {
            definition: JointDefinition {
                family: JointFamily::Km01,
                scope: JointGeometryScope::Km01PlateContactPartial,
                members: BTreeSet::from([connected.clone()]),
                parameters: JointParameters { components },
                preparations: vec![MemberPreparation {
                    target: anchor.clone(),
                    plane: PlaneRecipe {
                        frame,
                        point_mm: [0.0, 0.0, 0.0],
                        normal: [0.0, 0.0, 1.0],
                    },
                    clearance_mm: 0.0,
                    overrun_mm: 0.0,
                    provenance: provenance.clone(),
                }],
                contacts: vec![DeclaredContact {
                    from: ContactEndpoint::Member {
                        member: connected.clone(),
                    },
                    to: ContactEndpoint::Component { key },
                }],
                provenance,
            },
        }
    }

    fn request(
        document: &Document,
        mode: JointPlanMode,
        operations: Vec<JointCommand>,
    ) -> JointPlanRequest {
        JointPlanRequest {
            command_id: "joint-plan-test".into(),
            expected_revision: document.revision(),
            expected_fingerprint: document_fingerprint(document).unwrap(),
            mode,
            operations,
        }
    }

    #[test]
    fn source_revision_and_fingerprint_mismatch_fail_before_staging() {
        let original = Document::new("source mismatch").unwrap();
        let before = original.to_json_string().unwrap();
        let mut revision_mismatch = request(
            &original,
            JointPlanMode::Preview,
            vec![JointCommand::Remove {
                id: JointId::new(1).unwrap(),
            }],
        );
        revision_mismatch.expected_revision += 1;
        assert!(apply_joint_plan(&original, &revision_mismatch).is_err());

        let mut fingerprint_mismatch = request(
            &original,
            JointPlanMode::Preview,
            vec![JointCommand::Remove {
                id: JointId::new(1).unwrap(),
            }],
        );
        fingerprint_mismatch.expected_fingerprint = "f".repeat(64);
        assert!(apply_joint_plan(&original, &fingerprint_mismatch).is_err());
        assert_eq!(original.to_json_string().unwrap(), before);
    }

    #[test]
    fn preview_returns_candidate_geometry_without_mutating_native_document() {
        let original = source_document();
        let before = original.to_json_string().unwrap();
        let command = generate_command(&original);
        let run = apply_joint_plan(
            &original,
            &request(&original, JointPlanMode::Preview, vec![command]),
        )
        .unwrap();

        assert_eq!(run.mode, JointPlanMode::Preview);
        assert!(run.records.is_empty());
        assert_eq!(run.previews.len(), 1);
        assert_eq!(
            run.previews[0].disposition,
            JointPreviewDisposition::CandidateOnly
        );
        assert_eq!(run.document.to_json_string().unwrap(), before);
        assert_eq!(original.to_json_string().unwrap(), before);
    }

    #[test]
    fn failed_last_step_does_not_return_a_partial_commit_or_mutate_source() {
        let original = source_document();
        let before = original.to_json_string().unwrap();
        let first = generate_command(&original);
        let missing_joint = JointCommand::Remove {
            id: JointId::new(u64::MAX).unwrap(),
        };
        assert!(
            apply_joint_plan(
                &original,
                &request(&original, JointPlanMode::Commit, vec![first, missing_joint]),
            )
            .is_err()
        );
        assert_eq!(original.to_json_string().unwrap(), before);
    }

    #[test]
    fn commit_returns_native_joint_history_and_actual_receipt() {
        let original = source_document();
        let command = generate_command(&original);
        let run = apply_joint_plan(
            &original,
            &request(&original, JointPlanMode::Commit, vec![command]),
        )
        .unwrap();

        assert_eq!(run.mode, JointPlanMode::Commit);
        assert_eq!(run.records.len(), 1);
        assert!(!run.records[0].receipt.replayed);
        assert_eq!(run.records[0].revision_after, run.document.revision());
        assert_eq!(
            run.previews[0].disposition,
            JointPreviewDisposition::Committed
        );
        assert_eq!(run.document.joints().state().joints.len(), 1);
        let reopened = Document::from_json_str(&run.document.to_json_string().unwrap()).unwrap();
        assert_eq!(reopened.joints().state().joints.len(), 1);
    }

    #[test]
    fn request_decoder_contract_is_strict_and_plan_ids_use_core_replay_guard() {
        let original = source_document();
        let command = generate_command(&original);
        let initial = request(&original, JointPlanMode::Commit, vec![command.clone()]);
        let mut value = serde_json::to_value(&initial).unwrap();
        value["unexpected"] = serde_json::json!(true);
        assert!(serde_json::from_value::<JointPlanRequest>(value).is_err());

        let mut nested_value = serde_json::to_value(&initial).unwrap();
        nested_value["operations"][0]["unexpected"] = serde_json::json!(true);
        assert!(serde_json::from_value::<JointPlanRequest>(nested_value).is_err());

        let first = apply_joint_plan(&original, &initial).unwrap();
        let existing_joint = *first
            .document
            .joints()
            .state()
            .joints
            .keys()
            .next()
            .expect("committed joint");
        let mut replay = request(
            &first.document,
            JointPlanMode::Commit,
            vec![JointCommand::Remove { id: existing_joint }],
        );
        replay.command_id = initial.command_id;
        let error = apply_joint_plan(&first.document, &replay).unwrap_err();
        assert!(error.contains("Core commit failed"));
    }
}
