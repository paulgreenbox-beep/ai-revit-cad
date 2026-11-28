//! Derived 3D display for Core-owned solid features. No mesh is persisted here.
use super::*;
use ai_revit_core::{ElementId, SolidFeatureDefinition, SolidFeatureId};
use solid_core::{OcctBackend, SolidGeometryBackend, TessellationOptions, TriangleMesh};
use std::collections::{BTreeMap, BTreeSet};
use viewer_core::{Mesh, ObjectId, Scene, SceneObject, SceneOwnerToken, Triangle};

#[derive(Clone, Debug, PartialEq, Eq)]
struct SceneSource {
    document_uuid: String,
    runtime_instance_id: String,
    document_epoch: u64,
    revision: u64,
}

impl SceneSource {
    fn capture(document: &Document, epoch: u64) -> Self {
        Self {
            document_uuid: document.document_uuid.to_string(),
            runtime_instance_id: document.runtime_instance_id(),
            document_epoch: epoch,
            revision: document.revision(),
        }
    }
}

#[derive(Default)]
pub(super) struct SolidScene {
    object_to_feature: BTreeMap<ObjectId, SolidFeatureId>,
    feature_to_object: BTreeMap<SolidFeatureId, ObjectId>,
    // Runtime ownership survives harmless mesh replacement but distinguishes a
    // foreign object that reuses one of this overlay's numeric scene IDs.
    owned_owner_tokens: BTreeMap<ObjectId, SceneOwnerToken>,
    preferred_ids: BTreeMap<SolidFeatureId, ObjectId>,
    source: Option<SceneSource>,
    pub(super) errors: BTreeMap<SolidFeatureId, String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CadSceneObject {
    Solid(SolidFeatureId),
    Bim(ElementId),
    Other,
}

struct SolidSceneCandidate {
    feature_id: SolidFeatureId,
    name: String,
    definition: SolidFeatureDefinition,
    mesh: Option<Mesh>,
}

/// A successfully rebuilt Difference consumes its displayed operands even if
/// the valid result is empty and therefore has no mesh to insert.
fn visible_candidate_ids(candidates: &[SolidSceneCandidate]) -> BTreeSet<SolidFeatureId> {
    let candidate_ids: BTreeSet<_> = candidates
        .iter()
        .map(|candidate| candidate.feature_id)
        .collect();
    let mut consumed = BTreeSet::new();
    for candidate in candidates {
        if let SolidFeatureDefinition::Difference { base_id, tool_id } = &candidate.definition {
            consumed.insert(*base_id);
            consumed.insert(*tool_id);
        }
    }
    candidates
        .iter()
        .filter(|candidate| candidate.mesh.is_some() && !consumed.contains(&candidate.feature_id))
        .map(|candidate| candidate.feature_id)
        .collect()
}

impl SolidScene {
    fn is_current(&self, document: &Document, epoch: u64) -> bool {
        self.source.as_ref() == Some(&SceneSource::capture(document, epoch))
    }

    fn owns_object(&self, scene: &Scene, object_id: ObjectId) -> bool {
        self.owned_owner_tokens.get(&object_id).is_some_and(|owner| {
            scene
                .get(object_id)
                .and_then(|object| object.runtime_owner.as_ref())
                == Some(owner)
        })
    }

    pub(super) fn feature_for_object(
        &self,
        document: &Document,
        epoch: u64,
        scene: &Scene,
        object_id: ObjectId,
    ) -> Option<SolidFeatureId> {
        (self.is_current(document, epoch) && self.owns_object(scene, object_id))
            .then(|| self.object_to_feature.get(&object_id).copied())
            .flatten()
            .filter(|id| document.solid_feature(*id).is_some())
    }

    pub(super) fn object_for_feature(
        &self,
        document: &Document,
        epoch: u64,
        scene: &Scene,
        feature_id: SolidFeatureId,
    ) -> Option<ObjectId> {
        self.is_current(document, epoch)
            .then(|| self.feature_to_object.get(&feature_id).copied())
            .flatten()
            .filter(|object_id| self.owns_object(scene, *object_id))
    }

    /// Called before the ordinary BIM cache can replace scene objects. The
    /// current Document's element IDs are protected even if an older mapping
    /// became stale after a document replacement.
    fn remove_owned(&mut self, protected_bim_ids: &BTreeSet<ObjectId>, scene: &mut Scene) {
        self.preferred_ids = self.feature_to_object.clone();
        for object_id in self.object_to_feature.keys().copied() {
            if protected_bim_ids.contains(&object_id) {
                continue;
            }
            let inserted_owner = self.owned_owner_tokens.get(&object_id);
            let current_owner = scene
                .get(object_id)
                .and_then(|object| object.runtime_owner.as_ref());
            if inserted_owner.is_some() && inserted_owner == current_owner {
                scene.remove(object_id);
            }
        }
        self.object_to_feature.clear();
        self.feature_to_object.clear();
        self.owned_owner_tokens.clear();
        self.source = None;
        self.errors.clear();
    }

    fn allocate_id(
        &self,
        feature_id: SolidFeatureId,
        occupied: &BTreeSet<ObjectId>,
    ) -> Result<ObjectId, String> {
        if let Some(id) = self.preferred_ids.get(&feature_id).copied() {
            if id != 0 && !occupied.contains(&id) {
                return Ok(id);
            }
        }
        let mut candidate = 1_u64;
        while occupied.contains(&candidate) {
            candidate = candidate
                .checked_add(1)
                .ok_or("SOLID_SCENE_OBJECT_IDS_EXHAUSTED")?;
        }
        Ok(candidate)
    }

    fn rebuild(&mut self, document: &Document, epoch: u64, scene: &mut Scene) {
        let backend = OcctBackend;
        let capabilities = backend.capabilities();
        let mut occupied: BTreeSet<ObjectId> = scene.object_ids().collect();
        let mut candidates = Vec::with_capacity(document.solid_features().len());
        // Reserve all authoritative BIM IDs, including elements whose geometry
        // failed and therefore have no current SceneObject.
        occupied.extend(
            document
                .elements()
                .map(|element| ai_revit_geometry::object_id_for(element.id)),
        );
        for (feature_id, feature) in document.solid_features() {
            let built = (|| -> Result<Option<Mesh>, String> {
                if !capabilities.exact_brep || !capabilities.tessellation {
                    return Err("SOLID_KERNEL_UNAVAILABLE".into());
                }
                let recipe = document
                    .solid_recipe(*feature_id)
                    .map_err(|e| e.to_string())?;
                let solid = backend.rebuild(&recipe).map_err(|e| e.to_string())?;
                let observation = backend.observe(&solid).map_err(|e| e.to_string())?;
                if !observation.valid {
                    return Err("SOLID_BREP_INVALID".into());
                }
                if observation.is_empty {
                    return Ok(None);
                }
                let tessellation = backend
                    .tessellate(&solid, TessellationOptions::default())
                    .map_err(|e| e.to_string())?;
                Ok(Some(viewer_mesh(tessellation)?))
            })();
            let mesh = match built {
                Ok(Some(mesh)) => Some(mesh),
                Ok(None) => {
                    self.errors.insert(*feature_id, "SOLID_EMPTY_RESULT".into());
                    None
                }
                Err(error) => {
                    self.errors.insert(*feature_id, error);
                    continue;
                }
            };
            candidates.push(SolidSceneCandidate {
                feature_id: *feature_id,
                name: feature.name.clone(),
                definition: feature.definition.clone(),
                mesh,
            });
        }

        let visible_ids = visible_candidate_ids(&candidates);
        for candidate in candidates {
            let feature_id = candidate.feature_id;
            if !visible_ids.contains(&feature_id) {
                continue;
            }
            let Some(mesh) = candidate.mesh else {
                continue;
            };
            let object_id = match self.allocate_id(feature_id, &occupied) {
                Ok(id) => id,
                Err(error) => {
                    self.errors.insert(feature_id, error);
                    continue;
                }
            };
            if scene.get(object_id).is_some() || occupied.contains(&object_id) {
                self.errors
                    .insert(feature_id, "SOLID_SCENE_OBJECT_ID_COLLISION".into());
                continue;
            }
            let owner = SceneOwnerToken::new();
            let mut object = SceneObject::new(object_id, candidate.name, mesh);
            object.runtime_owner = Some(owner.clone());
            object.color = [0.34, 0.68, 0.88, 1.0];
            if let Some(previous) = scene.insert(object) {
                // Preserve an unexpected foreign object even if a caller added
                // it after the explicit occupancy check above.
                scene.insert(previous);
                self.errors
                    .insert(feature_id, "SOLID_SCENE_INSERT_COLLISION".into());
                continue;
            }
            occupied.insert(object_id);
            self.owned_owner_tokens.insert(object_id, owner);
            self.object_to_feature.insert(object_id, feature_id);
            self.feature_to_object.insert(feature_id, object_id);
        }
        self.preferred_ids = self.feature_to_object.clone();
        self.source = Some(SceneSource::capture(document, epoch));
    }
}

fn viewer_mesh(source: TriangleMesh) -> Result<Mesh, String> {
    if source.triangles.is_empty()
        || source.triangles.len() > TessellationOptions::default().max_triangles
    {
        return Err("SOLID_TESSELLATION_EMPTY_OR_OVER_CAP".into());
    }
    let mut triangles = Vec::with_capacity(source.triangles.len());
    for (index, face) in source.triangles.iter().enumerate() {
        let point = |vertex_index: u32| -> Result<Vec3, String> {
            let p = source
                .vertices_m
                .get(vertex_index as usize)
                .ok_or("SOLID_TESSELLATION_INDEX_INVALID")?;
            if !p.iter().all(|v| v.is_finite()) {
                return Err("SOLID_TESSELLATION_NONFINITE".into());
            }
            Ok(Vec3::new(p[0], p[1], p[2]))
        };
        triangles.push(Triangle::new(
            index as u32,
            point(face[0])?,
            point(face[1])?,
            point(face[2])?,
        ));
    }
    Ok(Mesh::new(triangles))
}

impl App {
    pub(super) fn cad_solid_classify_object(&self, cx: &Cx, object_id: ObjectId) -> CadSceneObject {
        let Some(document) = self.document.as_ref() else {
            return CadSceneObject::Other;
        };
        let widget = self.viewport_widget(cx);
        let Some(viewport) = widget.borrow::<CadViewport>() else {
            return CadSceneObject::Other;
        };
        if let Some(feature) = self.solid_ui.scene.feature_for_object(
            document,
            self.api_document_generation,
            viewport.viewer().scene(),
            object_id,
        ) {
            return CadSceneObject::Solid(feature);
        }
        // A stale owned ID must not fall through to a numerically equal BIM ID.
        if self
            .solid_ui
            .scene
            .object_to_feature
            .contains_key(&object_id)
        {
            return CadSceneObject::Other;
        }
        self.geometry_cache
            .projected_elements()
            .find(|projected| projected.object_id == object_id)
            .map(|projected| projected.element_id)
            .filter(|element_id| document.element(*element_id).is_some())
            .map(CadSceneObject::Bim)
            .unwrap_or(CadSceneObject::Other)
    }

    pub(super) fn cad_solid_before_base_scene_refresh(&mut self, cx: &mut Cx) {
        let mut protected_bim_ids: BTreeSet<ObjectId> = self
            .geometry_cache
            .projected_elements()
            .map(|projected| projected.object_id)
            .collect();
        if let Some(document) = self.document.as_ref() {
            protected_bim_ids.extend(
                document
                    .elements()
                    .map(|element| ai_revit_geometry::object_id_for(element.id)),
            );
        }
        let widget = self.viewport_widget(cx);
        if let Some(mut viewport) = widget.borrow_mut::<CadViewport>() {
            self.solid_ui
                .scene
                .remove_owned(&protected_bim_ids, viewport.viewer_mut().scene_mut());
        }
    }

    pub(super) fn cad_solid_after_base_scene_refresh(&mut self, cx: &mut Cx) {
        let Some(document) = self.document.as_ref() else {
            return;
        };
        let widget = self.viewport_widget(cx);
        if let Some(mut viewport) = widget.borrow_mut::<CadViewport>() {
            self.solid_ui.scene.rebuild(
                document,
                self.api_document_generation,
                viewport.viewer_mut().scene_mut(),
            );
            cx.redraw_all();
        }
    }

    /// Use when a Core CAD transaction changes no BIM elements and the ordinary
    /// refresh path consequently skips `refresh_scene_incremental`.
    pub(super) fn cad_solid_refresh_overlay(&mut self, cx: &mut Cx) {
        if self.document.as_ref().is_some_and(|document| {
            self.solid_ui
                .scene
                .is_current(document, self.api_document_generation)
        }) {
            return;
        }
        self.cad_solid_before_base_scene_refresh(cx);
        self.cad_solid_after_base_scene_refresh(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn primitive_definition() -> SolidFeatureDefinition {
        SolidFeatureDefinition::Primitive {
            recipe: solid_core::SolidRecipe::Box {
                origin_m: [0.0; 3],
                size_m: [2.0; 3],
            },
        }
    }

    fn candidate(
        feature_id: SolidFeatureId,
        definition: SolidFeatureDefinition,
        mesh: Option<Mesh>,
    ) -> SolidSceneCandidate {
        SolidSceneCandidate {
            feature_id,
            name: format!("Feature {}", feature_id.get()),
            definition,
            mesh,
        }
    }

    fn triangle_mesh(x_offset: f64) -> Mesh {
        Mesh::new(vec![Triangle::new(
            0,
            Vec3::new(x_offset, 0.0, 0.0),
            Vec3::new(x_offset + 1.0, 0.0, 0.0),
            Vec3::new(x_offset, 1.0, 0.0),
        )])
    }

    fn track_owned_object(
        overlay: &mut SolidScene,
        scene: &mut Scene,
        object_id: ObjectId,
        feature_id: SolidFeatureId,
        name: &str,
        mesh: Mesh,
    ) {
        let owner = SceneOwnerToken::new();
        let mut object = SceneObject::new(object_id, name, mesh);
        object.runtime_owner = Some(owner.clone());
        assert!(scene.insert(object).is_none());
        overlay.object_to_feature.insert(object_id, feature_id);
        overlay.feature_to_object.insert(feature_id, object_id);
        overlay.owned_owner_tokens.insert(object_id, owner);
    }

    fn create_core_box_feature(document: &mut Document) -> SolidFeatureId {
        let definition = ai_revit_core::SolidFeatureDefinition::Primitive {
            recipe: solid_core::SolidRecipe::Box {
                origin_m: [0.0; 3],
                size_m: [2.0; 3],
            },
        };
        let transaction = document
            .begin_transaction("solid-scene-source-test", document.revision())
            .with(Command::Cad(ai_revit_core::CadCommand::CreateSolidFeature {
                name: "Scene source box".into(),
                definition,
            }));
        document.commit(transaction).unwrap().delta.cad_model.created_features[0]
    }

    #[test]
    fn remove_owned_preserves_foreign_object_reusing_id_with_same_mesh() {
        let object_id = 41;
        let feature_id = SolidFeatureId::new(17);
        let mut overlay = SolidScene::default();
        let mut scene = Scene::new();
        track_owned_object(
            &mut overlay,
            &mut scene,
            object_id,
            feature_id,
            "Owned solid",
            triangle_mesh(0.0),
        );
        let owned_triangles = scene
            .get(object_id)
            .unwrap()
            .mesh
            .triangles()
            .to_vec();

        let foreign = SceneObject::new(object_id, "Foreign BIM object", triangle_mesh(0.0));
        assert_eq!(foreign.mesh.triangles(), owned_triangles.as_slice());
        assert!(foreign.runtime_owner.is_none());
        drop(scene.insert(foreign).unwrap());

        overlay.remove_owned(&BTreeSet::new(), &mut scene);

        let remaining = scene.get(object_id).expect("foreign object must remain");
        assert_eq!(remaining.name, "Foreign BIM object");
        assert_eq!(remaining.mesh.triangles(), owned_triangles.as_slice());
        assert!(remaining.runtime_owner.is_none());
        assert!(overlay.object_to_feature.is_empty());
    }

    #[test]
    fn remove_owned_removes_exact_mesh_and_protects_current_bim_id() {
        let bim_id = ai_revit_geometry::object_id_for(ElementId::new(700));
        let owned_id = if bim_id == 1 { 2 } else { 1 };
        let mut overlay = SolidScene::default();
        let mut scene = Scene::new();
        track_owned_object(
            &mut overlay,
            &mut scene,
            owned_id,
            SolidFeatureId::new(17),
            "Owned solid",
            triangle_mesh(0.0),
        );
        track_owned_object(
            &mut overlay,
            &mut scene,
            bim_id,
            SolidFeatureId::new(18),
            "Current BIM object",
            triangle_mesh(10.0),
        );

        overlay.remove_owned(&BTreeSet::from([bim_id]), &mut scene);

        assert!(scene.get(owned_id).is_none());
        assert_eq!(
            scene.get(bim_id).map(|object| object.name.as_str()),
            Some("Current BIM object")
        );
        assert!(overlay.object_to_feature.is_empty());
        assert!(overlay.feature_to_object.is_empty());
    }

    #[test]
    fn feature_mapping_rejects_a_different_epoch_or_reopened_runtime() {
        let mut document = Document::new("Solid scene source").unwrap();
        let feature_id = create_core_box_feature(&mut document);
        let epoch = 4;
        let object_id = 81;
        let mut overlay = SolidScene::default();
        let mut scene = Scene::new();
        overlay.source = Some(SceneSource::capture(&document, epoch));
        track_owned_object(
            &mut overlay,
            &mut scene,
            object_id,
            feature_id,
            "Owned solid",
            triangle_mesh(0.0),
        );

        assert_eq!(
            overlay.feature_for_object(&document, epoch, &scene, object_id),
            Some(feature_id)
        );
        assert_eq!(
            overlay.object_for_feature(&document, epoch, &scene, feature_id),
            Some(object_id)
        );
        assert_eq!(
            overlay.feature_for_object(&document, epoch + 1, &scene, object_id),
            None
        );
        assert_eq!(
            overlay.object_for_feature(&document, epoch + 1, &scene, feature_id),
            None
        );

        let reopened = Document::from_json_str(&document.to_json_string().unwrap()).unwrap();
        assert_eq!(reopened.document_uuid, document.document_uuid);
        assert_eq!(reopened.revision(), document.revision());
        assert_ne!(reopened.runtime_instance_id(), document.runtime_instance_id());
        assert_eq!(
            overlay.feature_for_object(&reopened, epoch, &scene, object_id),
            None
        );
        assert_eq!(
            overlay.object_for_feature(&reopened, epoch, &scene, feature_id),
            None
        );
    }

    #[test]
    fn same_source_foreign_replacement_has_no_solid_mapping() {
        let mut document = Document::new("Solid scene replacement").unwrap();
        let feature_id = create_core_box_feature(&mut document);
        let epoch = 8;
        let object_id = 81;
        let mut overlay = SolidScene::default();
        let mut scene = Scene::new();
        overlay.source = Some(SceneSource::capture(&document, epoch));
        track_owned_object(
            &mut overlay,
            &mut scene,
            object_id,
            feature_id,
            "Owned solid",
            triangle_mesh(0.0),
        );
        assert_eq!(overlay.feature_for_object(&document, epoch, &scene, object_id), Some(feature_id));
        assert_eq!(overlay.object_for_feature(&document, epoch, &scene, feature_id), Some(object_id));

        let foreign = SceneObject::new(object_id, "Foreign object", triangle_mesh(1.0));
        assert!(scene.insert(foreign).is_some());
        assert_eq!(overlay.feature_for_object(&document, epoch, &scene, object_id), None);
        assert_eq!(overlay.object_for_feature(&document, epoch, &scene, feature_id), None);
    }

    #[test]
    fn successful_difference_hides_its_base_and_tool_candidates() {
        let base = SolidFeatureId::new(101);
        let tool = SolidFeatureId::new(102);
        let difference = SolidFeatureId::new(103);
        let base_definition = primitive_definition();
        let tool_definition = primitive_definition();
        let difference_definition = SolidFeatureDefinition::Difference {
            base_id: base,
            tool_id: tool,
        };

        let visible = visible_candidate_ids(&[
            candidate(base, base_definition, Some(triangle_mesh(0.0))),
            candidate(tool, tool_definition, Some(triangle_mesh(2.0))),
            candidate(
                difference,
                difference_definition,
                Some(triangle_mesh(4.0)),
            ),
        ]);

        assert_eq!(visible, BTreeSet::from([difference]));
    }

    #[test]
    fn failed_difference_leaves_its_successful_operands_visible() {
        let base = SolidFeatureId::new(201);
        let tool = SolidFeatureId::new(202);
        let base_definition = primitive_definition();
        let tool_definition = primitive_definition();

        // A failed or unsupported Boolean is absent from the successful mesh
        // candidates, so it cannot consume either operand.
        let visible = visible_candidate_ids(&[
            candidate(base, base_definition, Some(triangle_mesh(0.0))),
            candidate(tool, tool_definition, Some(triangle_mesh(2.0))),
        ]);

        assert_eq!(visible, BTreeSet::from([base, tool]));
    }

    #[test]
    fn successful_difference_chain_hides_intermediate_result() {
        let base = SolidFeatureId::new(301);
        let tool = SolidFeatureId::new(302);
        let first_difference = SolidFeatureId::new(303);
        let next_tool = SolidFeatureId::new(304);
        let final_difference = SolidFeatureId::new(305);
        let base_definition = primitive_definition();
        let tool_definition = primitive_definition();
        let first_definition = SolidFeatureDefinition::Difference {
            base_id: base,
            tool_id: tool,
        };
        let next_tool_definition = primitive_definition();
        let final_definition = SolidFeatureDefinition::Difference {
            base_id: first_difference,
            tool_id: next_tool,
        };

        let visible = visible_candidate_ids(&[
            candidate(base, base_definition, Some(triangle_mesh(0.0))),
            candidate(tool, tool_definition, Some(triangle_mesh(2.0))),
            candidate(
                first_difference,
                first_definition,
                Some(triangle_mesh(4.0)),
            ),
            candidate(next_tool, next_tool_definition, Some(triangle_mesh(6.0))),
            candidate(
                final_difference,
                final_definition,
                Some(triangle_mesh(8.0)),
            ),
        ]);

        assert_eq!(visible, BTreeSet::from([final_difference]));
    }

    #[test]
    fn empty_successful_difference_hides_operands_without_a_scene_mesh() {
        let base = SolidFeatureId::new(401);
        let tool = SolidFeatureId::new(402);
        let difference = SolidFeatureId::new(403);

        let visible = visible_candidate_ids(&[
            candidate(base, primitive_definition(), Some(triangle_mesh(0.0))),
            candidate(tool, primitive_definition(), Some(triangle_mesh(2.0))),
            candidate(
                difference,
                SolidFeatureDefinition::Difference {
                    base_id: base,
                    tool_id: tool,
                },
                None,
            ),
        ]);

        assert!(visible.is_empty());
    }
}
