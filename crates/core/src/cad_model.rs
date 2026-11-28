//! Parametric CAD records in the existing Document authority and history.
//! Analytic drawings remain in DraftingDomain. Dimension measurements and
//! solid meshes are derived from source records and are never persisted here.
use crate::*;

pub const CAD_MODEL_NATIVE_FORMAT_VERSION: u16 = 10;
pub const CAD_MODEL_FEATURE: &str = "cad_model_v1";
pub const MAX_CAD_MODEL_DOMAIN_BYTES: usize = 4 << 20;
pub const MAX_CAD_MODEL_NATIVE_BYTES: usize = 64 << 20;

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct LinearDimensionId(#[serde(with = "crate::drafting::decimal_id")] u64);
impl LinearDimensionId {
    pub const fn new(value: u64) -> Self {
        Self(value)
    }
    pub const fn get(self) -> u64 {
        self.0
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LinearDimensionRecord {
    pub id: LinearDimensionId,
    pub name: String,
    pub drawing_id: DrawingId,
    pub dimension: drafting_core::LinearDimension,
    pub created_by: OperationId,
    pub updated_by: OperationId,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CadModelDomain {
    dimensions: BTreeMap<LinearDimensionId, LinearDimensionRecord>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(super) features: BTreeMap<SolidFeatureId, SolidFeatureRecord>,
}
impl CadModelDomain {
    pub fn is_empty(&self) -> bool {
        self == &Self::default()
    }
    pub fn dimensions(&self) -> &BTreeMap<LinearDimensionId, LinearDimensionRecord> {
        &self.dimensions
    }
    pub(super) fn high_water(&self) -> u64 {
        self.dimensions
            .values()
            .flat_map(|r| [r.id.get(), r.created_by.get(), r.updated_by.get()])
            .chain(
                self.features
                    .values()
                    .flat_map(|r| [r.id.get(), r.created_by.get(), r.updated_by.get()]),
            )
            .max()
            .unwrap_or(0)
    }
    pub(super) fn validate(&self, _uuid: Uuid) -> Result<(), CoreError> {
        if self.dimensions.len() > 2048 {
            return Err(cad_error("dimension count exceeds 2048"));
        }
        for (id, record) in &self.dimensions {
            validate_name(&record.name, "linear dimension")?;
            if id != &record.id
                || id.get() == 0
                || id.get() != record.created_by.get()
                || record.updated_by.get() < record.created_by.get()
                || record.drawing_id.get() == 0
            {
                return Err(cad_error(
                    "invalid dimension identity, source or operation lineage",
                ));
            }
            record.dimension.validate().map_err(cad_error)?;
            if [&record.dimension.first, &record.dimension.second]
                .iter()
                .any(|anchor| {
                    matches!(
                        anchor,
                        drafting_core::DimensionAnchor::Entity {
                            location: drafting_core::DimensionLocation::Vertex { .. },
                            ..
                        }
                    )
                })
            {
                return Err(cad_error(
                    "unsupported_positional_vertex_anchor: persistent dimensions require stable entity endpoints or centers; positional vertices have no durable topology identity",
                ));
            }
        }
        crate::cad_solids::validate_solid_features(&self.features)?;
        circular_archive::bounded_serialized_size(self, MAX_CAD_MODEL_DOMAIN_BYTES)?;
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum CadCommand {
    CreateSolidFeature {
        name: String,
        definition: SolidFeatureDefinition,
    },
    UpdateSolidFeature {
        id: SolidFeatureId,
        definition: SolidFeatureDefinition,
    },
    DeleteSolidFeature {
        id: SolidFeatureId,
    },
    CreateDimension {
        name: String,
        drawing_id: DrawingId,
        dimension: drafting_core::LinearDimension,
    },
    UpdateDimension {
        id: LinearDimensionId,
        dimension: drafting_core::LinearDimension,
    },
    DeleteDimension {
        id: LinearDimensionId,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CadModelDelta {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub created_features: Vec<SolidFeatureId>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub updated_features: Vec<SolidFeatureId>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub removed_features: Vec<SolidFeatureId>,
    pub created_dimensions: Vec<LinearDimensionId>,
    pub updated_dimensions: Vec<LinearDimensionId>,
    pub removed_dimensions: Vec<LinearDimensionId>,
    /// Includes dimensions whose referenced analytic source changed.
    pub affected_objects: Vec<ProjectObjectRef>,
}
impl CadModelDelta {
    pub fn is_empty(&self) -> bool {
        self.created_features.is_empty()
            && self.updated_features.is_empty()
            && self.removed_features.is_empty()
            && self.created_dimensions.is_empty()
            && self.updated_dimensions.is_empty()
            && self.removed_dimensions.is_empty()
            && self.affected_objects.is_empty()
    }
}

fn cad_error(error: impl fmt::Display) -> CoreError {
    CoreError::InvalidDocument(format!("CAD model: {error}"))
}

fn transition(
    before: &CadModelDomain,
    command: &CadCommand,
    operation: OperationId,
) -> Result<CadModelDomain, CoreError> {
    let mut after = before.clone();
    match command {
        CadCommand::CreateSolidFeature { .. }
        | CadCommand::UpdateSolidFeature { .. }
        | CadCommand::DeleteSolidFeature { .. } => {
            crate::cad_solids::apply_solid_transition(&mut after.features, command, operation)?
        }
        CadCommand::CreateDimension {
            name,
            drawing_id,
            dimension,
        } => {
            let id = LinearDimensionId::new(operation.get());
            if operation.get() == 0 || after.dimensions.contains_key(&id) {
                return Err(cad_error("dimension ID already exists or is zero"));
            }
            after.dimensions.insert(
                id,
                LinearDimensionRecord {
                    id,
                    name: name.clone(),
                    drawing_id: *drawing_id,
                    dimension: dimension.clone(),
                    created_by: operation,
                    updated_by: operation,
                },
            );
        }
        CadCommand::UpdateDimension { id, dimension } => {
            let record = after
                .dimensions
                .get_mut(id)
                .ok_or_else(|| cad_error("dimension is absent"))?;
            record.dimension = dimension.clone();
            record.updated_by = operation;
        }
        CadCommand::DeleteDimension { id } => {
            after
                .dimensions
                .remove(id)
                .ok_or_else(|| cad_error("dimension is absent"))?;
        }
    }
    after.validate(Uuid::nil())?;
    Ok(after)
}

pub(super) fn cad_model_effects_match(
    command: &CadCommand,
    changes: &[Change],
    operation: &OperationRecord,
) -> bool {
    let [Change::CadModel { before, after }] = changes else {
        return false;
    };
    let parent = match command {
        CadCommand::UpdateDimension { id, .. } | CadCommand::DeleteDimension { id } => {
            before.dimensions.get(id).map(|r| r.updated_by)
        }
        CadCommand::UpdateSolidFeature { id, .. } | CadCommand::DeleteSolidFeature { id } => {
            before.features.get(id).map(|r| r.updated_by)
        }
        _ => None,
    };
    operation.parent == parent
        && operation.inputs.is_empty()
        && operation.outputs.is_empty()
        && transition(before, command, operation.id).is_ok_and(|expected| expected == *after)
}
pub(super) fn cad_model_projection(
    domain: &CadModelDomain,
    changes: Option<&[Change]>,
) -> Option<CadModelDomain> {
    if changes.is_some_and(|items| !items.iter().any(|c| matches!(c, Change::CadModel { .. }))) {
        return None;
    }
    if changes.is_none() && domain.is_empty() {
        None
    } else {
        Some(domain.clone())
    }
}
fn domain_diff(before: &CadModelDomain, after: &CadModelDomain) -> CadModelDelta {
    let mut delta = CadModelDelta::default();
    for id in before
        .dimensions
        .keys()
        .chain(after.dimensions.keys())
        .copied()
        .collect::<BTreeSet<_>>()
    {
        match (before.dimensions.get(&id), after.dimensions.get(&id)) {
            (None, Some(_)) => delta.created_dimensions.push(id),
            (Some(_), None) => delta.removed_dimensions.push(id),
            (Some(a), Some(b)) if a != b => delta.updated_dimensions.push(id),
            _ => continue,
        }
        delta
            .affected_objects
            .push(ProjectObjectRef::LinearDimension { dimension_id: id });
    }
    for id in before
        .features
        .keys()
        .chain(after.features.keys())
        .copied()
        .collect::<BTreeSet<_>>()
    {
        match (before.features.get(&id), after.features.get(&id)) {
            (None, Some(_)) => delta.created_features.push(id),
            (Some(_), None) => delta.removed_features.push(id),
            (Some(a), Some(b)) if a != b => delta.updated_features.push(id),
            _ => continue,
        }
        delta
            .affected_objects
            .push(ProjectObjectRef::SolidFeature { feature_id: id });
    }
    delta
}
pub(super) fn summarize_cad_model(domain: &CadModelDomain, changes: &[Change]) -> CadModelDelta {
    let mut transitions = changes.iter().filter_map(|c| match c {
        Change::CadModel { before, after } => Some((before, after)),
        _ => None,
    });
    let mut delta = if let Some((before, mut last)) = transitions.next() {
        for (_, after) in transitions {
            last = after;
        }
        domain_diff(before, last)
    } else {
        CadModelDelta::default()
    };
    let drafting = summarize_drafting(changes);
    let changed_drawings: BTreeSet<_> = drafting.affected_drawings.iter().copied().collect();
    crate::cad_solids::mark_solid_dependents(domain, &changed_drawings, &mut delta);
    for record in domain.dimensions.values() {
        let changed = drafting.affected_objects.iter().any(|object| match object {
            ProjectObjectRef::Drawing { drawing_id }
            | ProjectObjectRef::Drafting { drawing_id, .. }
            | ProjectObjectRef::DraftLayer { drawing_id, .. } => *drawing_id == record.drawing_id,
            _ => false,
        });
        if changed {
            delta
                .affected_objects
                .push(ProjectObjectRef::LinearDimension {
                    dimension_id: record.id,
                });
        }
    }
    delta.affected_objects.sort();
    delta.affected_objects.dedup();
    delta
}

impl Document {
    pub fn cad_model(&self) -> &CadModelDomain {
        &self.cad_model
    }
    pub fn linear_dimensions(&self) -> &BTreeMap<LinearDimensionId, LinearDimensionRecord> {
        &self.cad_model.dimensions
    }
    pub fn linear_dimension(&self, id: LinearDimensionId) -> Option<&LinearDimensionRecord> {
        self.cad_model.dimensions.get(&id)
    }
    pub fn next_linear_dimension_id(&self) -> LinearDimensionId {
        LinearDimensionId::new(self.next_operation_id)
    }
    /// Resolve against this document head. A missing source has no cached value.
    pub fn resolved_linear_dimension(
        &self,
        id: LinearDimensionId,
    ) -> Result<drafting_core::ResolvedLinearDimension, CoreError> {
        let record = self
            .linear_dimension(id)
            .ok_or_else(|| cad_error("dimension is absent"))?;
        if self.drawing(record.drawing_id).is_none() {
            let mut missing_entity_ids = [&record.dimension.first, &record.dimension.second]
                .iter()
                .filter_map(|anchor| match anchor {
                    drafting_core::DimensionAnchor::Entity { entity_id, .. } => Some(*entity_id),
                    _ => None,
                })
                .collect::<Vec<_>>();
            missing_entity_ids.sort();
            missing_entity_ids.dedup();
            return Ok(drafting_core::ResolvedLinearDimension {
                status: drafting_core::DimensionStatus::Orphaned,
                value_m: None,
                label: "[missing drawing]".into(),
                segments: vec![],
                label_position: None,
                missing_entity_ids,
                visible: false,
            });
        }
        let snapshot = self.drafting_snapshot(record.drawing_id)?;
        drafting_core::resolve_linear_dimension(&snapshot, &record.dimension).map_err(cad_error)
    }
    pub(super) fn apply_cad_command(
        &mut self,
        command: CadCommand,
        operation: OperationId,
    ) -> Result<bim::Applied, CoreError> {
        let before = self.cad_model.clone();
        let parent = match &command {
            CadCommand::UpdateDimension { id, .. } | CadCommand::DeleteDimension { id } => {
                before.dimensions.get(id).map(|r| r.updated_by)
            }
            CadCommand::UpdateSolidFeature { id, .. } | CadCommand::DeleteSolidFeature { id } => {
                before.features.get(id).map(|r| r.updated_by)
            }
            _ => None,
        };
        let after = transition(&before, &command, operation)?;
        self.cad_model = after.clone();
        Ok((
            OperationKind::CadModelChanged { command },
            parent,
            vec![],
            vec![],
            "CAD model".into(),
            vec![Change::CadModel { before, after }],
            vec![],
        ))
    }
    pub(super) fn has_cad_model_history(&self) -> bool {
        let change = |c: &Change| {
            matches!(c, Change::CadModel { .. })
                || matches!(c, Change::Operation { before, after, .. } if before.iter().chain(after).any(|op| matches!(op.kind, OperationKind::CadModelChanged { .. })))
        };
        !self.cad_model.is_empty()
            || self
                .operations
                .values()
                .any(|op| matches!(op.kind, OperationKind::CadModelChanged { .. }))
            || self.revision_states.values().any(|s| {
                s.cad_model.is_some()
                    || s.delta
                        .as_ref()
                        .is_some_and(|d| d.changes.iter().any(&change))
                    || s.history_stack_anchor.as_ref().is_some_and(|a| {
                        a.undo
                            .iter()
                            .chain(&a.redo)
                            .any(|e| e.changes.iter().any(&change))
                    })
            })
            || self
                .undo_stack
                .iter()
                .chain(&self.redo_stack)
                .any(|e| e.changes.iter().any(&change))
            || self.command_receipts.values().any(|r| {
                r.recorded_commands
                    .as_ref()
                    .is_some_and(|cs| cs.iter().any(|c| matches!(c, Command::Cad(_))))
            })
    }
    pub(super) fn validate_cad_model(&self) -> Result<(), CoreError> {
        self.cad_model.validate(self.document_uuid)?;
        self.validate_solid_feature_owners()?;
        if self.next_operation_id <= self.cad_model.high_water() {
            return Err(cad_error("operation allocator loses CAD high-water mark"));
        }
        for record in self.cad_model.dimensions.values() {
            let created = self
                .operations
                .get(&record.created_by)
                .ok_or_else(|| cad_error("dimension creation operation is absent"))?;
            let updated = self
                .operations
                .get(&record.updated_by)
                .ok_or_else(|| cad_error("dimension update operation is absent"))?;
            if !matches!(&created.kind, OperationKind::CadModelChanged { command: CadCommand::CreateDimension { name, drawing_id, .. } } if name == &record.name && drawing_id == &record.drawing_id)
                || !match &updated.kind {
                    OperationKind::CadModelChanged {
                        command: CadCommand::CreateDimension { dimension, .. },
                    } => record.created_by == record.updated_by && dimension == &record.dimension,
                    OperationKind::CadModelChanged {
                        command: CadCommand::UpdateDimension { id, dimension },
                    } => id == &record.id && dimension == &record.dimension,
                    _ => false,
                }
            {
                return Err(cad_error(
                    "dimension source operation disagrees with record",
                ));
            }
        }
        Ok(())
    }
    pub(super) fn validate_local_cad_model(&self, changes: &[Change]) -> Result<(), CoreError> {
        if !changes.iter().any(|c| matches!(c, Change::CadModel { .. })) {
            return Ok(());
        }
        self.validate_cad_model()?;
        self.validate_new_solid_sources(changes)?;
        // Newly authored or changed references must resolve in the complete
        // atomic successor. Later source deletion keeps an orphaned annotation.
        for change in changes {
            if let Change::Operation {
                before: None,
                after: Some(op),
                ..
            } = change
            {
                if op.revision != self.revision {
                    continue;
                }
                let id = match &op.kind {
                    OperationKind::CadModelChanged {
                        command: CadCommand::CreateDimension { .. },
                    } => LinearDimensionId::new(op.id.get()),
                    OperationKind::CadModelChanged {
                        command: CadCommand::UpdateDimension { id, .. },
                    } => *id,
                    _ => continue,
                };
                // A later command may intentionally remove the new dimension.
                if let Some(record) = self.linear_dimension(id) {
                    for anchor in [&record.dimension.first, &record.dimension.second] {
                        if let drafting_core::DimensionAnchor::Entity {
                            entity_id,
                            location:
                                drafting_core::DimensionLocation::Start
                                | drafting_core::DimensionLocation::End,
                        } = anchor
                        {
                            if self
                                .draft_entity(record.drawing_id, *entity_id)
                                .is_some_and(|entity| {
                                    matches!(
                                        entity.geometry,
                                        DraftGeometry::Polyline { closed: true, .. }
                                    )
                                })
                            {
                                return Err(cad_error(
                                    "unsupported_closed_polyline_endpoint_anchor: a closed ring has no stable start or end corner",
                                ));
                            }
                        }
                    }
                    if self.resolved_linear_dimension(id)?.status
                        != drafting_core::DimensionStatus::Valid
                    {
                        return Err(cad_error(
                            "new dimension has missing or unsupported source anchors",
                        ));
                    }
                }
            }
        }
        Ok(())
    }
    pub(super) fn cad_model_diff(&self, from: u64, to: u64) -> Result<CadModelDelta, CoreError> {
        let before_state = self.reconstruct_revision_state(from)?;
        let after_state = self.reconstruct_revision_state(to)?;
        let before = before_state.cad_model.unwrap_or_default();
        let after = after_state.cad_model.unwrap_or_default();
        let mut delta = domain_diff(&before, &after);
        let mut changed_drawings = BTreeSet::new();
        for feature in after.features.values() {
            if let SolidFeatureDefinition::SketchExtrusion { drawing_id, .. } = &feature.definition
            {
                let old = before_state
                    .drafting
                    .as_ref()
                    .and_then(|d| d.drawings.get(drawing_id));
                let new = after_state
                    .drafting
                    .as_ref()
                    .and_then(|d| d.drawings.get(drawing_id));
                if old != new {
                    changed_drawings.insert(*drawing_id);
                }
            }
        }
        crate::cad_solids::mark_solid_dependents(&after, &changed_drawings, &mut delta);
        for record in after.dimensions.values() {
            let old = before_state
                .drafting
                .as_ref()
                .and_then(|d| d.drawings.get(&record.drawing_id));
            let new = after_state
                .drafting
                .as_ref()
                .and_then(|d| d.drawings.get(&record.drawing_id));
            if old != new {
                delta
                    .affected_objects
                    .push(ProjectObjectRef::LinearDimension {
                        dimension_id: record.id,
                    });
            }
        }
        delta.affected_objects.sort();
        delta.affected_objects.dedup();
        Ok(delta)
    }
    pub(super) fn check_cad_model_pending(
        &self,
        changes: &[Change],
        commands: Option<&[Command]>,
        payload_bytes: usize,
    ) -> Result<(), CoreError> {
        if !self.has_cad_model_history()
            && !changes.iter().any(|c| matches!(c, Change::CadModel { .. }))
        {
            return Ok(());
        }
        let mut bytes =
            circular_archive::bounded_serialized_size(self, MAX_CAD_MODEL_NATIVE_BYTES)?;
        bytes = bytes
            .checked_add(circular_archive::bounded_serialized_size(
                changes,
                MAX_CAD_MODEL_NATIVE_BYTES,
            )?)
            .and_then(|n| payload_bytes.checked_mul(2).and_then(|p| n.checked_add(p)))
            .ok_or_else(|| cad_error("retained CAD byte reservation overflow"))?;
        if let Some(commands) = commands {
            bytes = bytes
                .checked_add(
                    circular_archive::bounded_serialized_size(
                        commands,
                        MAX_CAD_MODEL_NATIVE_BYTES,
                    )?
                    .checked_mul(4)
                    .ok_or_else(|| cad_error("CAD receipt reservation overflow"))?,
                )
                .ok_or_else(|| cad_error("retained CAD byte reservation overflow"))?;
        }
        if bytes > MAX_CAD_MODEL_NATIVE_BYTES - 65536 {
            return Err(cad_error(
                "retained native10 exceeds its 64 MiB bounded schema",
            ));
        }
        Ok(())
    }
    pub(super) fn audit_cad_model_retention(&self) -> Result<(), CoreError> {
        if self.has_cad_model_history() {
            circular_archive::bounded_serialized_size(self, MAX_CAD_MODEL_NATIVE_BYTES - 4096)?;
        }
        Ok(())
    }
}
