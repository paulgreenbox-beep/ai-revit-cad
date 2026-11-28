//! Narrow Document -> joint geometry -> Scene adapter. Geometry is constructed
//! by km_joint_core through Core; this module never authors fabrication data.
use super::*;
use km_joint_core::{JointGeometryOptions, JointGeometrySnapshot, JointId, PhysicalBody};
use viewer_core::{Transform3, Triangle};

pub(super) struct JointSceneGeometry {
    snapshot: Option<JointGeometrySnapshot>,
}

impl JointSceneGeometry {
    pub(super) fn is_present(&self) -> bool { self.snapshot.is_some() }
    pub(super) fn from_document(document: &Document) -> Result<Self, SceneError> {
        if document.joints().state().joints.is_empty() {
            return Ok(Self { snapshot: None });
        }
        let snapshot = document
            .joint_geometry_snapshot(&JointGeometryOptions::default())
            .map_err(|e| error("joint_geometry", e.to_string()))?;
        if snapshot.source.document_uuid != document.document_uuid.to_string()
            || snapshot.source.document_revision != document.revision()
        {
            return Err(error("joint_source_stale", "Joint snapshot is not from the current Document"));
        }
        Ok(Self { snapshot: Some(snapshot) })
    }

    pub(super) fn prepared_member(&self, member_id: &SemanticId) -> Option<&PhysicalBody> {
        self.snapshot.as_ref()?.prepared_members.iter()
            .find(|body| &body.member.member_id == member_id)
            .map(|body| &body.body)
    }

    pub(super) fn related_sources(
        &self,
        body: &PhysicalBody,
    ) -> Result<Vec<SourceIdentity>, SceneError> {
        let snapshot = self.snapshot.as_ref()
            .ok_or_else(|| error("joint_snapshot_missing", "Prepared body has no source snapshot"))?;
        Ok(body.provenance.joint_ids.iter().map(|id| SourceIdentity::Joint {
            building_id: snapshot.source.building_id.clone(),
            joint_id: *id,
        }).collect())
    }

    pub(super) fn append_components(&self, composer: &mut Composer<'_>) -> Result<(), SceneError> {
        let Some(snapshot) = &self.snapshot else { return Ok(()); };
        let document = composer.document;
        let state = document.structural_configurator().current()
            .ok_or_else(|| error("joint_building_missing", "Current joint building is absent"))?;
        if snapshot.source.building_id != state.generated.id {
            return Err(error("joint_building_mismatch", "Joint snapshot belongs to another building"));
        }
        composer.issue("joint_geometry_scope", None,
            "Current Document joint bodies are constructive triangle geometry; declared contact/weld scope does not establish weld volume, capacity or exact BRep.")?;
        composer.issue("physical_mass_binding_not_verified", None,
            "The existing analytical area-times-axis-length ledger does not account for prepared ends, physical overruns or joint component mass.")?;
        for issue in &snapshot.issues {
            composer.issue(&issue.code, Some(SourceIdentity::Joint {
                building_id: snapshot.source.building_id.clone(),
                joint_id: issue.joint_id,
            }), issue.message.clone())?;
        }
        for (component_id, body) in &snapshot.components {
            let joint_id = component_id.joint_id();
            let instance = document.joints().state().joints.get(&joint_id)
                .ok_or_else(|| error("joint_component_parent", "Component parent joint is absent"))?;
            let mut sections = BTreeSet::new();
            for member_ref in &instance.definition.members {
                if member_ref.building_id != state.generated.id {
                    return Err(error("joint_member_building", "Component references a member of another building"));
                }
                let member = state.generated.members.get(&member_ref.member_id)
                    .ok_or_else(|| error("joint_member_missing", "Component member is absent"))?;
                sections.extend(member.owners.iter().cloned());
            }
            let source = SourceIdentity::JointComponent {
                building_id: state.generated.id.clone(),
                component_id: component_id.clone(),
            };
            let fingerprint = source_hash(&(
                &snapshot.source, component_id, &body.geometry_fingerprint, &body.provenance,
            ))?;
            let mut binding = composer.binding(
                source, Some(instance.updated_source.operation_id), fingerprint,
                sections.clone(), SceneObjectRole::ModelGeometry, ClashInclusion::Included,
            );
            binding.related_sources = self.related_sources(body)?;
            let mut object = SceneObject::new(
                0,
                format!("Joint {} component {}", joint_id.as_u64(), component_id.key().as_str()),
                body_mesh(body)?,
            );
            object.color = [0.92, 0.65, 0.20, 1.0];
            include_physical_bounds(composer, &object, &sections)?;
            composer.insert(object, binding, false)?;
        }
        Ok(())
    }
}

/// Indexed snapshot vertices are already in world metres. Keeping identity
/// transform avoids applying the analytical member frame a second time.
pub(super) fn replace_member_body(object: &mut SceneObject, body: &PhysicalBody) -> Result<(), SceneError> {
    object.mesh = body_mesh(body)?;
    object.transform = Transform3::IDENTITY;
    object.exact_geometry = None;
    Ok(())
}

fn body_mesh(body: &PhysicalBody) -> Result<Mesh, SceneError> {
    if body.vertices_m.is_empty() || body.triangles.is_empty()
        || body.triangles.len() > MAX_TRIANGLES as usize
        || body.vertices_m.len() > 3 * MAX_TRIANGLES as usize
    {
        return Err(error("joint_mesh_limit", "Joint body is empty or exceeds Scene geometry limits"));
    }
    let mut triangles = Vec::with_capacity(body.triangles.len());
    for (id, indices) in body.triangles.iter().enumerate() {
        let mut vertices = [Vec3::ZERO; 3];
        for (target, index) in vertices.iter_mut().zip(indices) {
            let p = body.vertices_m.get(*index as usize)
                .ok_or_else(|| error("joint_mesh_index", "Joint body triangle has an invalid vertex index"))?;
            *target = Vec3::new(p[0], p[1], p[2]);
            if !target.is_finite() {
                return Err(error("joint_mesh_nonfinite", "Joint body contains a non-finite coordinate"));
            }
        }
        let triangle_id = u32::try_from(id)
            .map_err(|_| error("joint_triangle_id", "Joint triangle identity exceeds u32"))?;
        triangles.push(Triangle { triangle_id, vertices });
    }
    Ok(Mesh::new(triangles))
}

pub(super) fn include_physical_bounds(
    composer: &mut Composer<'_>, object: &SceneObject, sections: &BTreeSet<SemanticId>,
) -> Result<(), SceneError> {
    let bounds = object.world_bounds()
        .ok_or_else(|| error("joint_physical_bounds", "Current physical geometry has no bounds"))?;
    include_bounds(&mut composer.output.manifest.building_bounds, bounds);
    for section in sections {
        composer.output.manifest.section_bounds.entry(section.clone())
            .and_modify(|existing| { existing.include_point(bounds.min); existing.include_point(bounds.max); })
            .or_insert(bounds);
    }
    Ok(())
}

/// Source selection for a joint includes every prepared member and component.
/// Visibility is presentation only; callers still clash-check the full Scene.
pub fn sources_for_joint(manifest: &SceneManifest, joint_id: JointId) -> BTreeSet<SourceIdentity> {
    manifest.objects.values().filter(|binding| {
        matches!(&binding.source, SourceIdentity::JointComponent { component_id, .. }
            if component_id.joint_id() == joint_id)
            || binding.related_sources.iter().any(|source|
                matches!(source, SourceIdentity::Joint { joint_id: id, .. } if *id == joint_id))
    }).map(|binding| binding.source.clone()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use km_joint_core::{BodyGeometryStatus, BodyProvenance, Bounds3, ComponentKey, JointComponentId};

    fn tetrahedron() -> PhysicalBody {
        PhysicalBody {
            vertices_m: vec![[2.0, 3.0, 4.0], [3.0, 3.0, 4.0], [2.0, 4.0, 4.0], [2.0, 3.0, 5.0]],
            triangles: vec![[0, 2, 1], [0, 1, 3], [0, 3, 2], [1, 2, 3]],
            bounds_m: Bounds3 { min: [2.0, 3.0, 4.0], max: [3.0, 4.0, 5.0] },
            geometry_fingerprint: "adapter-unit-fixture".into(),
            provenance: BodyProvenance { joint_ids: BTreeSet::new(), description: "adapter-only tetrahedron".into() },
            geometry_status: BodyGeometryStatus::ConstructedTriangleMesh,
        }
    }

    #[test]
    fn prepared_body_keeps_world_coordinates_and_clears_old_transform() {
        let mut object = SceneObject::new(7, "member", Mesh::cuboid(Vec3::new(1.0, 1.0, 1.0)));
        object.transform.translation = Vec3::new(90.0, 80.0, 70.0);
        replace_member_body(&mut object, &tetrahedron()).unwrap();
        assert_eq!(object.object_id, 7);
        assert_eq!(object.transform, Transform3::IDENTITY);
        let bounds = object.world_bounds().unwrap();
        assert_eq!(bounds.min, Vec3::new(2.0, 3.0, 4.0));
        assert_eq!(bounds.max, Vec3::new(3.0, 4.0, 5.0));
    }

    #[test]
    fn invalid_snapshot_index_is_refused_without_constructing_a_partial_mesh() {
        let mut body = tetrahedron();
        body.triangles[3][2] = 99;
        assert_eq!(body_mesh(&body).unwrap_err().code, "joint_mesh_index");
    }

    #[test]
    fn component_source_roundtrips_and_has_its_own_stable_namespace() {
        let joint = JointId::new(21).unwrap();
        let building_id = SemanticId::new("fixture-building").unwrap();
        let source = SourceIdentity::JointComponent {
            building_id: building_id.clone(),
            component_id: JointComponentId::new(joint, ComponentKey::new("gusset").unwrap()),
        };
        let restored: SourceIdentity = serde_json::from_str(&serde_json::to_string(&source).unwrap()).unwrap();
        assert_eq!(source, restored);
        let id = object_id_for_source(&source).unwrap();
        assert_eq!(id >> 56, 0xe4);
        assert_eq!(id, object_id_for_source(&restored).unwrap());
        let assembly = SourceIdentity::Joint { building_id, joint_id: joint };
        assert_ne!(id, object_id_for_source(&assembly).unwrap());
    }
}
