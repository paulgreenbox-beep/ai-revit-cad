//! Document-owned joint recipes and their operation provenance.
//!
//! Meshes are deliberately not stored here; geometry is derived from the
//! validated current configurator source and these recipes.
use crate::*;
use sha2::{Digest, Sha256};

pub use km_joint_core::{JointCommand, JointEditSource, JointId, JointSet, JointGeometryOptions, JointGeometrySnapshot};

pub const JOINTS_NATIVE_FORMAT_VERSION: u16 = 9;
pub const JOINTS_FEATURE: &str = "km_joint_v1";
pub const MAX_JOINTS_DOMAIN_BYTES: usize = 4 << 20;
pub const MAX_JOINTS_NATIVE_BYTES: usize = 64 << 20;

/// Status of the existing analytical quantity scope, not a physical mass
/// calculation. Joint/cut mass is never inferred from visual geometry.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum PhysicalMassBindingStatus {
    AnalyticalFrameOnly,
    NotVerifiedForPhysicalAssembly,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JointsSourceRevision {
    pub document_uuid: Uuid,
    #[serde(with = "crate::engineering::operation_source_id")]
    pub operation_id: OperationId,
    pub document_revision: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JointsDomain {
    state: JointSet,
    source_revision: Option<JointsSourceRevision>,
    content_fingerprint: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JointPreviewBinding {
    document_uuid: Uuid,
    document_revision: u64,
    operation_id: u64,
    command_fingerprint: String,
    candidate_fingerprint: String,
    source_fingerprint: String,
    snapshot_fingerprint: String,
}

#[derive(Clone, Debug)]
pub struct JointPreview {
    pub binding: JointPreviewBinding,
    pub snapshot: JointGeometrySnapshot,
}

#[derive(Clone, Debug)]
pub struct JointInspection {
    pub joint: km_joint_core::JointInstance,
    pub snapshot: JointGeometrySnapshot,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JointDelta {
    pub created: Vec<JointId>,
    pub updated: Vec<JointId>,
    pub removed: Vec<JointId>,
}
impl JointDelta {
    pub fn is_empty(&self) -> bool { self.created.is_empty() && self.updated.is_empty() && self.removed.is_empty() }
}
fn joint_diff(before: &JointsDomain, after: &JointsDomain) -> JointDelta {
    let ids: BTreeSet<_> = before.state.joints.keys().chain(after.state.joints.keys()).copied().collect();
    let mut delta = JointDelta::default();
    for id in ids {
        match (before.state.joints.get(&id), after.state.joints.get(&id)) {
            (None, Some(_)) => delta.created.push(id),
            (Some(_), None) => delta.removed.push(id),
            (Some(a), Some(b)) if a != b => delta.updated.push(id),
            _ => {}
        }
    }
    delta
}
pub(super) fn summarize_joints(changes: &[Change]) -> JointDelta {
    let mut transitions = changes.iter().filter_map(|change| match change { Change::Joints { before, after } => Some((before, after)), _ => None });
    let Some((before, mut after)) = transitions.next() else { return JointDelta::default(); };
    for (_, next) in transitions { after = next; }
    joint_diff(before, after)
}

fn joints_error(error: impl fmt::Display) -> CoreError {
    CoreError::InvalidDocument(format!("joint recipes: {error}"))
}

fn joints_fingerprint(value: &impl Serialize) -> Result<String, CoreError> {
    let bytes = serde_json::to_vec(value)?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

impl JointsDomain {
    pub fn state(&self) -> &JointSet { &self.state }
    pub fn source_revision(&self) -> Option<&JointsSourceRevision> { self.source_revision.as_ref() }
    pub fn content_fingerprint(&self) -> &str { &self.content_fingerprint }
    pub fn is_empty(&self) -> bool { self == &Self::default() }
    pub(super) fn high_water(&self) -> u64 {
        self.state.joints.keys().map(|id| id.as_u64())
            .chain(self.source_revision.iter().map(|source| source.operation_id.get()))
            .max().unwrap_or(0)
    }
    pub(super) fn validate(&self, uuid: Uuid) -> Result<(), CoreError> {
        km_joint_core::validate_joint_set(&self.state).map_err(joints_error)?;
        if self.is_empty() { return Ok(()); }
        let source = self.source_revision.as_ref().ok_or_else(|| joints_error("missing source operation"))?;
        if uuid.is_nil() || source.document_uuid != uuid || source.operation_id.get() == 0
            || source.document_revision == 0 || self.state.revision != source.document_revision
            || self.high_water() > source.operation_id.get()
            || self.content_fingerprint != joints_fingerprint(&(&self.state, source))?
        {
            return Err(joints_error("invalid source identity, revision, allocator or fingerprint"));
        }
        for (id, joint) in &self.state.joints {
            if joint.id != *id || joint.created_source.operation_id != id.as_u64()
                || joint.created_source.document_uuid != uuid.to_string()
                || joint.updated_source.document_uuid != uuid.to_string()
                || joint.created_source.operation_id > joint.updated_source.operation_id
                || joint.updated_source.operation_id > source.operation_id.get()
                || joint.created_source.revision > joint.updated_source.revision
                || joint.updated_source.revision > source.document_revision
            {
                return Err(joints_error("joint provenance or allocation is inconsistent"));
            }
        }
        circular_archive::bounded_serialized_size(self, MAX_JOINTS_DOMAIN_BYTES)?;
        Ok(())
    }
}

fn joints_transition(before: &JointsDomain, command: &JointCommand, source: JointsSourceRevision) -> Result<JointsDomain, CoreError> {
    let edit_source = JointEditSource {
        operation_id: source.operation_id.get(),
        document_uuid: source.document_uuid.to_string(),
        revision: source.document_revision,
    };
    let state = km_joint_core::apply_joint_command(&before.state, command, &edit_source).map_err(joints_error)?;
    circular_archive::bounded_serialized_size(&state, MAX_JOINTS_DOMAIN_BYTES - 1024)?;
    let old_ids: BTreeSet<_> = before.state.joints.keys().copied().collect();
    if state.joints.keys().any(|id| !old_ids.contains(id) && id.as_u64() != source.operation_id.get()) {
        return Err(joints_error("created joint ID does not equal its operation ID"));
    }
    let content_fingerprint = joints_fingerprint(&(&state, &source))?;
    let after = JointsDomain { state, source_revision: Some(source.clone()), content_fingerprint };
    after.validate(source.document_uuid)?;
    Ok(after)
}

pub(super) fn joints_effects_match(command: &JointCommand, binding: &JointPreviewBinding, changes: &[Change], operation: &OperationRecord) -> bool {
    let [Change::Joints { before, after }] = changes else { return false; };
    let Some(source) = &after.source_revision else { return false; };
    source.operation_id == operation.id && source.document_revision == operation.revision
        && binding.document_uuid == source.document_uuid
        && binding.document_revision.checked_add(1) == Some(operation.revision)
        && binding.operation_id == operation.id.get()
        && joints_fingerprint(command).is_ok_and(|fingerprint| fingerprint == binding.command_fingerprint)
        && binding.candidate_fingerprint == after.content_fingerprint
        && joints_transition(before, command, source.clone()).is_ok_and(|expected| expected == *after)
}

pub(super) fn joints_projection(domain: &JointsDomain, changes: Option<&[Change]>) -> Option<JointsDomain> {
    if changes.is_some_and(|changes| !changes.iter().any(|change| matches!(change, Change::Joints { .. }))) { return None; }
    if changes.is_none() && domain.is_empty() { None } else { Some(domain.clone()) }
}

impl Document {
    pub(super) fn validate_retained_joint_preview_source(&self, binding: &JointPreviewBinding) -> Result<(), CoreError> {
        let state = self.reconstruct_revision_state(binding.document_revision)?;
        let source = state.structural_configurator.as_ref().and_then(|domain| domain.current())
            .ok_or_else(|| joints_error("preview has no retained configured source"))?;
        let is_digest = |value: &str| value.len() == 64 && value.bytes().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase());
        if binding.document_uuid != self.document_uuid || binding.source_fingerprint != joints_fingerprint(source)?
            || !is_digest(&binding.command_fingerprint) || !is_digest(&binding.candidate_fingerprint)
            || !is_digest(&binding.snapshot_fingerprint)
        {
            return Err(joints_error("retained preview does not bind its historical configured source"));
        }
        Ok(())
    }
}

impl Document {
    pub fn joints(&self) -> &JointsDomain { &self.joints }
    pub fn next_joint_id(&self) -> Result<JointId, CoreError> { JointId::new(self.next_operation_id).map_err(joints_error) }

    pub fn physical_mass_binding_status(&self) -> PhysicalMassBindingStatus {
        if self.has_joints_history() || self.has_physical_admission_history() {
            PhysicalMassBindingStatus::NotVerifiedForPhysicalAssembly
        } else {
            PhysicalMassBindingStatus::AnalyticalFrameOnly
        }
    }

    fn compile_joints(&self, state: &JointSet, document_revision: u64, options: &JointGeometryOptions) -> Result<JointGeometrySnapshot, CoreError> {
        let configured = self.structural_configurator.current().ok_or_else(|| joints_error("current configured building is missing"))?;
        configured.validate()?;
        if configured.source_revision.document_uuid != self.document_uuid { return Err(joints_error("configured source belongs to another document")); }
        let operation = self.operations.get(&configured.source_revision.operation_id).ok_or_else(|| joints_error("configured source operation is missing"))?;
        if !matches!(operation.kind, OperationKind::StructuralConfiguratorChanged { .. }) { return Err(joints_error("configured source operation has the wrong kind")); }
        let foundations = configured.foundation_groups.values().map(|group| Ok(km_joint_core::ResolvedFoundationSource {
            foundation_id: group.foundation_id.to_string(), fingerprint: joints_fingerprint(group)?,
        })).collect::<Result<Vec<_>, CoreError>>()?;
        let stamp = km_joint_core::JointSnapshotSource {
            document_uuid: self.document_uuid.to_string(), document_revision,
            configurator_operation_id: configured.source_revision.operation_id.get(),
            configurator_revision: operation.revision,
            building_id: configured.generated.id.clone(),
            config_fingerprint: configured.generated.config_fingerprint.clone(),
            input_fingerprint: configured.input_fingerprint.clone(),
            graph_fingerprint: configured.generated.graph_fingerprint.clone(),
        };
        let source = km_joint_core::JointSource { stamp, building: &configured.building, generated: &configured.generated, foundations: &foundations };
        km_joint_core::compile_joint_geometry(&source, state, options).map_err(joints_error)
    }

    pub fn joint_geometry_snapshot(&self, options: &JointGeometryOptions) -> Result<JointGeometrySnapshot, CoreError> {
        self.validate_joints()?;
        self.compile_joints(&self.joints.state, self.revision, options)
    }

    fn build_joint_preview(&self, command: &JointCommand, operation_id: OperationId, options: &JointGeometryOptions) -> Result<JointPreview, CoreError> {
        let target_revision = self.revision.checked_add(1).ok_or(CoreError::RevisionExhausted)?;
        let source = JointsSourceRevision { document_uuid: self.document_uuid, operation_id, document_revision: target_revision };
        let candidate = joints_transition(&self.joints, command, source)?;
        let snapshot = self.compile_joints(&candidate.state, target_revision, options)?;
        let configured = self.structural_configurator.current().ok_or_else(|| joints_error("current configured building is missing"))?;
        let binding = JointPreviewBinding {
            document_uuid: self.document_uuid, document_revision: self.revision,
            operation_id: operation_id.get(), command_fingerprint: joints_fingerprint(command)?,
            candidate_fingerprint: candidate.content_fingerprint,
            source_fingerprint: joints_fingerprint(configured)?,
            snapshot_fingerprint: snapshot.snapshot_fingerprint.clone(),
        };
        Ok(JointPreview { binding, snapshot })
    }

    pub fn preview_joint_command(&self, command: &JointCommand, expected_revision: u64, options: &JointGeometryOptions) -> Result<JointPreview, CoreError> {
        if expected_revision != self.revision { return Err(CoreError::RevisionConflict { expected: expected_revision, actual: self.revision }); }
        self.build_joint_preview(command, OperationId(self.next_operation_id), options)
    }

    pub(super) fn validate_joint_preview_binding(&self, command: &JointCommand, binding: &JointPreviewBinding, operation_id: OperationId) -> Result<(), CoreError> {
        let current = self.build_joint_preview(command, operation_id, &JointGeometryOptions::default())?;
        if &current.binding != binding { return Err(joints_error("preview binding is stale or does not match the command")); }
        Ok(())
    }

    pub fn inspect_joint(&self, id: JointId, options: &JointGeometryOptions) -> Result<JointInspection, CoreError> {
        let joint = self.joints.state.joints.get(&id).cloned().ok_or_else(|| joints_error("joint is missing"))?;
        Ok(JointInspection { joint, snapshot: self.joint_geometry_snapshot(options)? })
    }

    pub(super) fn apply_joints_command(&mut self, command: JointCommand, preview_binding: JointPreviewBinding, operation_id: OperationId) -> Result<bim::Applied, CoreError> {
        let before = self.joints.clone();
        let revision = self.revision.checked_add(1).ok_or(CoreError::RevisionExhausted)?;
        let after = joints_transition(&before, &command, JointsSourceRevision {
            document_uuid: self.document_uuid, operation_id, document_revision: revision,
        })?;
        self.joints = after.clone();
        Ok((OperationKind::JointsChanged { command, preview_binding }, None, vec![], vec![], "Joint recipes".into(), vec![Change::Joints { before, after }], vec![]))
    }

    pub(super) fn has_joints_history(&self) -> bool {
        let change = |change: &Change| matches!(change, Change::Joints { .. })
            || matches!(change, Change::Operation { before, after, .. } if before.iter().chain(after).any(|operation| matches!(operation.kind, OperationKind::JointsChanged { .. })));
        !self.joints.is_empty()
            || self.operations.values().any(|operation| matches!(operation.kind, OperationKind::JointsChanged { .. }))
            || self.revision_states.values().any(|state| state.joints.is_some() || state.delta.as_ref().is_some_and(|delta| delta.changes.iter().any(&change)))
            || self.undo_stack.iter().chain(&self.redo_stack).any(|entry| entry.changes.iter().any(&change))
            || self.command_receipts.values().any(|receipt| receipt.recorded_commands.as_ref().is_some_and(|commands| commands.iter().any(|command| matches!(command, Command::Joints { .. }))))
    }

    /// Profile admission can survive in configurator states, commands and
    /// history even after it is removed from the current building. Inspect only
    /// those typed authority paths, never arbitrary document/property JSON.
    pub(super) fn has_physical_admission_history(&self) -> bool {
        fn profiles_have_admission(profiles: &[structural_configurator::MemberProfile]) -> bool {
            profiles.iter().any(|profile| profile.physical_admission.is_some())
        }
        fn source_has_admission(source: &ConfiguredBuildingState) -> bool {
            // A valid generated binding mirrors the authored profiles. Check
            // both to fail closed on an invalid or forged retained copy.
            profiles_have_admission(&source.building.profiles)
                || profiles_have_admission(&source.generated.profiles)
        }
        fn domain_has_admission(domain: &StructuralConfiguratorDomain) -> bool {
            domain.current().is_some_and(source_has_admission)
                || domain.snapshots().any(|(_, snapshot)| source_has_admission(&snapshot.source))
        }
        fn configurator_command_has_admission(command: &StructuralConfiguratorCommand) -> bool {
            match command {
                StructuralConfiguratorCommand::UpdateBuildingAndRegenerate { building, .. } => {
                    profiles_have_admission(&building.profiles)
                }
                StructuralConfiguratorCommand::SaveAnalysisSnapshot { snapshot } => {
                    source_has_admission(&snapshot.source)
                }
            }
        }
        fn command_has_admission(command: &Command) -> bool {
            matches!(command, Command::StructuralConfigurator(command) if configurator_command_has_admission(command))
        }
        fn operation_has_admission(operation: &OperationRecord) -> bool {
            matches!(&operation.kind, OperationKind::StructuralConfiguratorChanged { command } if configurator_command_has_admission(command))
        }
        fn change_has_admission(change: &Change) -> bool {
            match change {
                Change::StructuralConfigurator { before, after } => {
                    domain_has_admission(before) || domain_has_admission(after)
                }
                Change::Operation { before, after, .. } => {
                    before.iter().chain(after).any(operation_has_admission)
                }
                _ => false,
            }
        }
        fn entry_has_admission(entry: &HistoryEntry) -> bool {
            entry.changes.iter().any(change_has_admission)
        }

        // Decode only the external command tag in legacy receipt entries.
        // IgnoredAny traverses irrelevant payloads without materializing them;
        // inspecting each map entry also avoids losing duplicate command tags.
        struct LegacyCommandProbe(bool);
        impl<'de> Deserialize<'de> for LegacyCommandProbe {
            fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                struct Visitor;
                impl<'de> serde::de::Visitor<'de> for Visitor {
                    type Value = LegacyCommandProbe;
                    fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
                        formatter.write_str("an externally tagged command")
                    }
                    fn visit_map<M: serde::de::MapAccess<'de>>(self, mut map: M) -> Result<Self::Value, M::Error> {
                        let mut admitted = false;
                        while let Some(key) = map.next_key::<String>()? {
                            if key == "structural_configurator" {
                                let command: StructuralConfiguratorCommand = map.next_value()?;
                                admitted |= configurator_command_has_admission(&command);
                            } else {
                                map.next_value::<serde::de::IgnoredAny>()?;
                            }
                        }
                        Ok(LegacyCommandProbe(admitted))
                    }
                }
                deserializer.deserialize_map(Visitor)
            }
        }
        fn legacy_payload_has_admission(payload: &str) -> bool {
            // JSON keys can be escaped (including every character), so any
            // backslash must take the typed path as well as a literal tag.
            if !payload.contains("structural_configurator") && !payload.as_bytes().contains(&b'\\') {
                return false;
            }
            let entries: Vec<&serde_json::value::RawValue> = match serde_json::from_str(payload) {
                Ok(entries) => entries,
                // An undecodable candidate may contain a configurator command.
                Err(_) => return true,
            };
            for entry in entries {
                match serde_json::from_str::<LegacyCommandProbe>(entry.get()) {
                    Ok(LegacyCommandProbe(true)) | Err(_) => return true,
                    Ok(LegacyCommandProbe(false)) => {}
                }
            }
            false
        }

        if domain_has_admission(&self.structural_configurator)
            || self.operations.values().any(operation_has_admission)
            || self.undo_stack.iter().chain(&self.redo_stack).any(entry_has_admission)
        {
            return true;
        }
        for state in self.revision_states.values() {
            if state.structural_configurator.as_ref().is_some_and(domain_has_admission)
                || state.operations.as_ref().is_some_and(|operations| operations.values().any(operation_has_admission))
                || state.delta.as_ref().is_some_and(|delta| delta.changes.iter().any(change_has_admission))
                || state.history_stack_anchor.as_ref().is_some_and(|anchor| anchor.undo.iter().chain(&anchor.redo).any(entry_has_admission))
            {
                return true;
            }
        }
        self.command_receipts.values().any(|receipt| match &receipt.recorded_commands {
            Some(commands) => commands.iter().any(command_has_admission),
            None => legacy_payload_has_admission(&receipt.payload_json),
        })
    }

    pub(super) fn validate_joints(&self) -> Result<(), CoreError> {
        self.joints.validate(self.document_uuid)?;
        if self.next_operation_id <= self.joints.high_water() { return Err(joints_error("operation allocator loses joint high-water mark")); }
        if let Some(source) = &self.joints.source_revision {
            if source.document_revision > self.revision { return Err(joints_error("source revision is from the future")); }
            let operation = self.operations.get(&source.operation_id).ok_or_else(|| joints_error("missing joint source operation"))?;
            if operation.revision != source.document_revision || !matches!(operation.kind, OperationKind::JointsChanged { .. }) {
                return Err(joints_error("source references another domain or revision"));
            }
        }
        for (id, joint) in &self.joints.state.joints {
            let created = self.operations.get(&OperationId(joint.created_source.operation_id)).ok_or_else(|| joints_error("missing joint creation operation"))?;
            if created.revision != joint.created_source.revision || !matches!(created.kind, OperationKind::JointsChanged { command: JointCommand::Generate { .. }, .. }) {
                return Err(joints_error("joint creation provenance is invalid"));
            }
            let updated = self.operations.get(&OperationId(joint.updated_source.operation_id)).ok_or_else(|| joints_error("missing joint update operation"))?;
            let matches_joint = match &updated.kind {
                OperationKind::JointsChanged { command: JointCommand::Generate { .. }, .. } => updated.id.get() == id.as_u64(),
                OperationKind::JointsChanged { command: JointCommand::UpdateParameters { id: target, .. } | JointCommand::PrepareMemberEnd { id: target, .. }, .. } => target == id,
                _ => false,
            };
            if updated.revision != joint.updated_source.revision || !matches_joint { return Err(joints_error("joint update provenance is invalid")); }
        }
        Ok(())
    }

    pub(super) fn validate_local_joints(&self, changes: &[Change]) -> Result<(), CoreError> {
        if !changes.iter().any(|change| matches!(change, Change::Joints { .. })) { return Ok(()); }
        for change in changes {
            if let Change::Joints { before, after } = change {
                before.validate(self.document_uuid)?;
                after.validate(self.document_uuid)?;
            }
        }
        self.validate_joints()
    }

    pub(super) fn check_joints_pending(&self, changes: &[Change], commands: Option<&[Command]>, payload_bytes: usize) -> Result<(), CoreError> {
        if !self.has_joints_history() && !changes.iter().any(|change| matches!(change, Change::Joints { .. })) && !self.has_physical_admission_history() { return Ok(()); }
        let mut bytes = circular_archive::bounded_serialized_size(self, MAX_JOINTS_NATIVE_BYTES)?;
        bytes = bytes.checked_add(circular_archive::bounded_serialized_size(changes, MAX_JOINTS_NATIVE_BYTES)?)
            .and_then(|n| n.checked_add(payload_bytes))
            .ok_or_else(|| joints_error("retained joint byte reservation overflow"))?;
        if let Some(commands) = commands {
            bytes = bytes.checked_add(circular_archive::bounded_serialized_size(commands, MAX_JOINTS_NATIVE_BYTES)?.checked_mul(4).ok_or_else(|| joints_error("joint receipt reservation overflow"))?)
                .ok_or_else(|| joints_error("retained joint byte reservation overflow"))?;
        }
        if bytes > MAX_JOINTS_NATIVE_BYTES - 65536 { return Err(joints_error("retained Native9 exceeds its bounded schema")); }
        Ok(())
    }

    pub(super) fn audit_joints_retention(&self) -> Result<(), CoreError> {
        if self.has_joints_history() || self.has_physical_admission_history() {
            circular_archive::bounded_serialized_size(self, MAX_JOINTS_NATIVE_BYTES - 4096)?;
        }
        Ok(())
    }

    pub(super) fn joints_diff(&self, from: u64, to: u64) -> Result<JointDelta, CoreError> {
        let before = self.reconstruct_revision_state(from)?.joints.unwrap_or_default();
        let after = self.reconstruct_revision_state(to)?.joints.unwrap_or_default();
        Ok(joint_diff(&before, &after))
    }
}
