//! Reference-based parametric solid features. Native BRep handles and display
//! triangles are derived through solid_core and never become Document records.
use crate::*;

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct SolidFeatureId(#[serde(with = "crate::drafting::decimal_id")] u64);
impl SolidFeatureId {
    pub const fn new(value: u64) -> Self {
        Self(value)
    }
    pub const fn get(self) -> u64 {
        self.0
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum SolidFeatureDefinition {
    Primitive {
        recipe: solid_core::SolidRecipe,
    },
    /// The explicit orthonormal sketch plane lives in the source drawing.
    /// Only the stable source reference and extrusion parameter persist here.
    SketchExtrusion {
        drawing_id: DrawingId,
        entity_id: DraftEntityId,
        direction_m: [f64; 3],
    },
    Difference {
        base_id: SolidFeatureId,
        tool_id: SolidFeatureId,
    },
}
impl SolidFeatureDefinition {
    pub(super) fn validate(&self) -> Result<(), CoreError> {
        match self {
            Self::Primitive { recipe } => recipe.validate().map_err(solid_error),
            Self::SketchExtrusion {
                drawing_id,
                entity_id,
                direction_m,
            } => {
                let length = direction_m.iter().map(|v| v * v).sum::<f64>().sqrt();
                if drawing_id.get() == 0
                    || entity_id.get() == 0
                    || direction_m.iter().any(|v| !v.is_finite() || v.abs() > 1e9)
                    || length <= 1e-9
                {
                    return Err(solid_error(
                        "sketch reference or extrusion direction is invalid",
                    ));
                }
                Ok(())
            }
            Self::Difference { base_id, tool_id } => {
                if base_id.get() == 0 || tool_id.get() == 0 || base_id == tool_id {
                    return Err(solid_error(
                        "difference requires two distinct nonzero feature references",
                    ));
                }
                Ok(())
            }
        }
    }
    pub(super) fn inputs(&self) -> Vec<SolidFeatureId> {
        match self {
            Self::Difference { base_id, tool_id } => vec![*base_id, *tool_id],
            _ => vec![],
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SolidFeatureRecord {
    pub id: SolidFeatureId,
    pub name: String,
    pub definition: SolidFeatureDefinition,
    pub created_by: OperationId,
    pub updated_by: OperationId,
}

fn solid_error(error: impl fmt::Display) -> CoreError {
    CoreError::InvalidDocument(format!("CAD solid: {error}"))
}

pub(super) fn mark_solid_dependents(
    domain: &CadModelDomain,
    changed_drawings: &BTreeSet<DrawingId>,
    delta: &mut CadModelDelta,
) {
    let mut affected: BTreeSet<_> = delta
        .created_features
        .iter()
        .chain(&delta.updated_features)
        .chain(&delta.removed_features)
        .copied()
        .collect();
    for feature in domain.features.values() {
        if matches!(&feature.definition, SolidFeatureDefinition::SketchExtrusion { drawing_id, .. } if changed_drawings.contains(drawing_id))
        {
            affected.insert(feature.id);
        }
    }
    loop {
        let previous = affected.len();
        for feature in domain.features.values() {
            if feature
                .definition
                .inputs()
                .iter()
                .any(|id| affected.contains(id))
            {
                affected.insert(feature.id);
            }
        }
        if previous == affected.len() {
            break;
        }
    }
    delta.affected_objects.extend(
        affected
            .into_iter()
            .map(|feature_id| ProjectObjectRef::SolidFeature { feature_id }),
    );
}

pub(super) fn validate_solid_features(
    features: &BTreeMap<SolidFeatureId, SolidFeatureRecord>,
) -> Result<(), CoreError> {
    if features.len() > 1024 {
        return Err(solid_error("feature count exceeds 1024"));
    }
    for (id, record) in features {
        validate_name(&record.name, "solid feature")?;
        if id != &record.id
            || id.get() == 0
            || id.get() != record.created_by.get()
            || record.updated_by.get() < record.created_by.get()
        {
            return Err(solid_error(
                "feature identity or operation lineage is invalid",
            ));
        }
        record.definition.validate()?;
        let mut stack = BTreeSet::new();
        let mut nodes = 0;
        fn visit(
            features: &BTreeMap<SolidFeatureId, SolidFeatureRecord>,
            id: SolidFeatureId,
            depth: usize,
            nodes: &mut usize,
            stack: &mut BTreeSet<SolidFeatureId>,
        ) -> Result<(), CoreError> {
            *nodes += 1;
            if depth > 24 || *nodes > 256 || !stack.insert(id) {
                return Err(solid_error("cyclic or oversized feature dependency graph"));
            }
            let record = features
                .get(&id)
                .ok_or_else(|| solid_error("feature dependency is absent"))?;
            for input in record.definition.inputs() {
                visit(features, input, depth + 1, nodes, stack)?;
            }
            stack.remove(&id);
            Ok(())
        }
        visit(features, *id, 0, &mut nodes, &mut stack)?;
    }
    Ok(())
}

pub(super) fn apply_solid_transition(
    features: &mut BTreeMap<SolidFeatureId, SolidFeatureRecord>,
    command: &CadCommand,
    operation: OperationId,
) -> Result<(), CoreError> {
    match command {
        CadCommand::CreateSolidFeature { name, definition } => {
            let id = SolidFeatureId::new(operation.get());
            if id.get() == 0 || features.contains_key(&id) {
                return Err(solid_error("feature ID already exists or is zero"));
            }
            features.insert(
                id,
                SolidFeatureRecord {
                    id,
                    name: name.clone(),
                    definition: definition.clone(),
                    created_by: operation,
                    updated_by: operation,
                },
            );
        }
        CadCommand::UpdateSolidFeature { id, definition } => {
            let record = features
                .get_mut(id)
                .ok_or_else(|| solid_error("feature is absent"))?;
            record.definition = definition.clone();
            record.updated_by = operation;
        }
        CadCommand::DeleteSolidFeature { id } => {
            features
                .remove(id)
                .ok_or_else(|| solid_error("feature is absent"))?;
        }
        _ => return Err(solid_error("not a solid feature command")),
    }
    validate_solid_features(features)
}

impl Document {
    pub fn solid_features(&self) -> &BTreeMap<SolidFeatureId, SolidFeatureRecord> {
        &self.cad_model.features
    }
    pub fn solid_feature(&self, id: SolidFeatureId) -> Option<&SolidFeatureRecord> {
        self.cad_model.features.get(&id)
    }
    pub fn next_solid_feature_id(&self) -> SolidFeatureId {
        SolidFeatureId::new(self.next_operation_id)
    }
    /// Resolves current source geometry and expands a bounded dependency graph.
    /// Curved/open sketches are an explicit capability error, never sampled.
    pub fn solid_recipe(&self, id: SolidFeatureId) -> Result<solid_core::SolidRecipe, CoreError> {
        fn expand(
            document: &Document,
            id: SolidFeatureId,
            depth: usize,
            nodes: &mut usize,
            stack: &mut BTreeSet<SolidFeatureId>,
        ) -> Result<solid_core::SolidRecipe, CoreError> {
            *nodes += 1;
            if depth > 24 || *nodes > 256 || !stack.insert(id) {
                return Err(solid_error("cyclic or oversized feature dependency graph"));
            }
            let feature = document
                .solid_feature(id)
                .ok_or_else(|| solid_error("feature is absent"))?;
            let recipe = match &feature.definition {
                SolidFeatureDefinition::Primitive { recipe } => recipe.clone(),
                SolidFeatureDefinition::Difference { base_id, tool_id } => {
                    solid_core::SolidRecipe::Difference {
                        base: Box::new(expand(document, *base_id, depth + 1, nodes, stack)?),
                        tool: Box::new(expand(document, *tool_id, depth + 1, nodes, stack)?),
                    }
                }
                SolidFeatureDefinition::SketchExtrusion {
                    drawing_id,
                    entity_id,
                    direction_m,
                } => {
                    let drawing = document
                        .drawing(*drawing_id)
                        .ok_or_else(|| solid_error("extrusion source drawing is absent"))?;
                    let entity = drawing
                        .entities
                        .get(entity_id)
                        .ok_or_else(|| solid_error("extrusion source entity is absent"))?;
                    let outer = match &entity.geometry {
                        DraftGeometry::Polyline {
                            vertices,
                            closed: true,
                        } if vertices.iter().all(|v| v.bulge == 0.) => {
                            vertices.iter().map(|v| [v.point.x, v.point.y]).collect()
                        }
                        _ => {
                            return Err(solid_error(
                                "extrusion requires a closed straight-edge polyline; curved/open sketches are unsupported",
                            ));
                        }
                    };
                    let p = &drawing.plane;
                    solid_core::SolidRecipe::Extrusion {
                        profile: solid_core::PlanarProfile {
                            origin_m: [p.origin.x, p.origin.y, p.origin.z],
                            x_axis: [p.u_axis.x, p.u_axis.y, p.u_axis.z],
                            y_axis: [p.v_axis.x, p.v_axis.y, p.v_axis.z],
                            outer,
                            holes: vec![],
                        },
                        direction_m: *direction_m,
                    }
                }
            };
            stack.remove(&id);
            recipe.validate().map_err(solid_error)?;
            Ok(recipe)
        }
        let mut nodes = 0;
        expand(self, id, 0, &mut nodes, &mut BTreeSet::new())
    }
    pub fn rebuild_solid<B: solid_core::SolidGeometryBackend>(
        &self,
        id: SolidFeatureId,
        backend: &B,
    ) -> Result<B::Solid, CoreError> {
        let recipe = self.solid_recipe(id)?;
        backend.rebuild(&recipe).map_err(solid_error)
    }
    pub(super) fn validate_solid_feature_owners(&self) -> Result<(), CoreError> {
        for record in self.solid_features().values() {
            let created = self
                .operations
                .get(&record.created_by)
                .ok_or_else(|| solid_error("creation operation is absent"))?;
            let updated = self
                .operations
                .get(&record.updated_by)
                .ok_or_else(|| solid_error("update operation is absent"))?;
            if !matches!(&created.kind, OperationKind::CadModelChanged { command: CadCommand::CreateSolidFeature { name, .. } } if name == &record.name)
                || !match &updated.kind {
                    OperationKind::CadModelChanged {
                        command: CadCommand::CreateSolidFeature { definition, .. },
                    } => record.created_by == record.updated_by && definition == &record.definition,
                    OperationKind::CadModelChanged {
                        command: CadCommand::UpdateSolidFeature { id, definition },
                    } => id == &record.id && definition == &record.definition,
                    _ => false,
                }
            {
                return Err(solid_error(
                    "feature source operation disagrees with record",
                ));
            }
        }
        Ok(())
    }
    pub(super) fn validate_new_solid_sources(&self, changes: &[Change]) -> Result<(), CoreError> {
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
                        command: CadCommand::CreateSolidFeature { .. },
                    } => SolidFeatureId::new(op.id.get()),
                    OperationKind::CadModelChanged {
                        command: CadCommand::UpdateSolidFeature { id, .. },
                    } => *id,
                    _ => continue,
                };
                if self.solid_feature(id).is_some() {
                    self.solid_recipe(id)?;
                }
            }
        }
        Ok(())
    }
}
