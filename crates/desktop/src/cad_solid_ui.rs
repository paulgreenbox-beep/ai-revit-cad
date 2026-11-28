//! Native controls for Core-owned parametric solids. The App keeps one Document;
//! this module retains only source-bound drafts, selection and derived scene state.
use super::*;
use crate::cad_solid_scene::{CadSceneObject, SolidScene};
use ai_revit_core::{CadCommand, DraftEntityId, DrawingId, SolidFeatureDefinition, SolidFeatureId};
use drafting_core::EntityGeometry;
use solid_core::{
    OcctBackend, PlanarProfile, SolidGeometryBackend, SolidRecipe, TessellationOptions,
};
use viewer_core::ObjectId;

script_mod! {
    use mod.prelude.widgets.*
    use mod.widgets.*

    mod.widgets.CadSolidPanel = SolidView{
        width: 326 height: Fill flow: Down visible: false
        draw_bg.color: #x17212b
        ScrollYView{
            width: Fill height: Fill flow: Down spacing: 7 padding: 10
            H3{width: Fill text: "3D solids" draw_text.color: #xe5edf6}
            Label{width: Fill text: "Parametric features in this Document · metres" draw_text.color: #x9badbe}
            solid_feature_selector := DropDown{width: Fill labels: ["No solid features"]}
            solid_selected_list := TextInput{width: Fill height: 76 is_multiline: true is_read_only: true text: "Selected feature IDs: none"}
            View{width: Fill height: 31 flow: Right spacing: 5
                solid_edit := Button{width: Fill text: "Edit selected"}
                solid_cancel := Button{width: Fill text: "Cancel draft"}
            }
            Hr{}
            Label{width: Fill text: "New feature / selected feature parameters" draw_text.color: #xb6c8d8}
            View{width: Fill height: 31 flow: Right spacing: 5
                solid_mode_box := Button{width: Fill text: "Box"}
                solid_mode_sphere := Button{width: Fill text: "Sphere"}
                solid_mode_cylinder := Button{width: Fill text: "Cylinder"}
            }
            View{width: Fill height: 31 flow: Right spacing: 5
                solid_mode_extrude := Button{width: Fill text: "Sketch extrude"}
                solid_mode_subtract := Button{width: Fill text: "Subtract"}
            }
            solid_mode_label := Label{width: Fill height: Fit text: "Box · origin and size" draw_text.color: #xe5edf6}
            solid_name := TextInput{width: Fill height: 30 text: "Solid 1" empty_text: "Feature name"}
            Label{width: Fill text: "Origin / centre / cylinder base · X Y Z, m" draw_text.color: #xaebdcb}
            View{width: Fill height: 30 flow: Right spacing: 5
                solid_x := TextInput{width: Fill height: 30 text: "0" empty_text: "X"}
                solid_y := TextInput{width: Fill height: 30 text: "0" empty_text: "Y"}
                solid_z := TextInput{width: Fill height: 30 text: "0" empty_text: "Z"}
            }
            Label{width: Fill text: "Box size · X Y Z, m" draw_text.color: #xaebdcb}
            View{width: Fill height: 30 flow: Right spacing: 5
                solid_sx := TextInput{width: Fill height: 30 text: "2" empty_text: "Size X"}
                solid_sy := TextInput{width: Fill height: 30 text: "2" empty_text: "Size Y"}
                solid_sz := TextInput{width: Fill height: 30 text: "2" empty_text: "Size Z"}
            }
            Label{width: Fill text: "Sphere / cylinder radius; cylinder axis is +Z" draw_text.color: #xaebdcb}
            View{width: Fill height: 30 flow: Right spacing: 5
                solid_radius := TextInput{width: Fill height: 30 text: "1" empty_text: "Radius, m"}
                solid_height := TextInput{width: Fill height: 30 text: "2" empty_text: "Height, m"}
            }
            Hr{}
            Label{width: Fill text: "Extrude the one selected straight closed 2D polyline" draw_text.color: #xb6c8d8}
            solid_capture_sketch := Button{width: Fill text: "Capture active sketch source"}
            solid_sketch_source := Label{width: Fill height: Fit text: "No captured drawing/entity" draw_text.color: #x9badbe}
            solid_extrude_height := TextInput{width: Fill height: 30 text: "2" empty_text: "Signed height along drawing normal, m"}
            Hr{}
            Label{width: Fill text: "Subtract · explicit base and tool feature IDs" draw_text.color: #xb6c8d8}
            View{width: Fill height: 30 flow: Right spacing: 5
                solid_base_id := TextInput{width: Fill height: 30 empty_text: "Base ID"}
                solid_tool_id := TextInput{width: Fill height: 30 empty_text: "Tool ID"}
            }
            solid_use_selected_pair := Button{width: Fill text: "Use selected order: base → tool"}
            View{width: Fill height: 33 flow: Right spacing: 5
                solid_create := Button{width: Fill text: "Create feature"}
                solid_apply := Button{width: Fill text: "Apply edit"}
            }
            solid_status := Label{width: Fill height: Fit text: "Choose a shape. Kernel availability is checked before commit." draw_text.color: #xe4b77a}
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum SolidForm {
    #[default]
    Box,
    Sphere,
    Cylinder,
    SketchExtrusion,
    Difference,
}
impl SolidForm {
    fn label(self) -> &'static str {
        match self {
            Self::Box => "Box · origin and positive X/Y/Z size",
            Self::Sphere => "Sphere · centre and positive radius",
            Self::Cylinder => "Cylinder · base, +Z axis, radius and height",
            Self::SketchExtrusion => "Sketch extrusion · captured source and signed height",
            Self::Difference => "Difference · base minus tool",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct DocumentSource {
    uuid: String,
    runtime: String,
    epoch: u64,
    revision: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct SelectionSource {
    uuid: String,
    runtime: String,
    epoch: u64,
}
impl SelectionSource {
    fn capture(document: &Document, epoch: u64) -> Self {
        Self {
            uuid: document.document_uuid.to_string(),
            runtime: document.runtime_instance_id(),
            epoch,
        }
    }
}
impl DocumentSource {
    fn capture(document: &Document, epoch: u64) -> Self {
        Self {
            uuid: document.document_uuid.to_string(),
            runtime: document.runtime_instance_id(),
            epoch,
            revision: document.revision(),
        }
    }
    fn require_current(&self, document: &Document, epoch: u64) -> Result<(), String> {
        if *self == Self::capture(document, epoch) {
            Ok(())
        } else {
            Err("SOLID_STALE_DOCUMENT_OR_REVISION: select the source again".into())
        }
    }
}

#[derive(Clone, Debug)]
struct SketchCapture {
    source: DocumentSource,
    drawing_id: DrawingId,
    entity_id: DraftEntityId,
    drawing_revision: u64,
    entity_revision: u64,
}
impl SketchCapture {
    fn require_current(&self, document: &Document, epoch: u64) -> Result<(), String> {
        self.source.require_current(document, epoch)?;
        let drawing = document
            .drawing(self.drawing_id)
            .ok_or("SOLID_SKETCH_DRAWING_REMOVED")?;
        let entity = document
            .draft_entity(self.drawing_id, self.entity_id)
            .ok_or("SOLID_SKETCH_ENTITY_REMOVED")?;
        if drawing.revision != self.drawing_revision || entity.revision != self.entity_revision {
            return Err("SOLID_SKETCH_SOURCE_CHANGED: capture the sketch again".into());
        }
        straight_closed_polyline(&entity.geometry)?;
        Ok(())
    }
}

#[derive(Clone, Debug)]
struct SolidEditBinding {
    source: DocumentSource,
    feature_id: SolidFeatureId,
    definition: SolidFeatureDefinition,
}
impl SolidEditBinding {
    fn require_selected(&self, selected: Option<SolidFeatureId>) -> Result<(), String> {
        if selected == Some(self.feature_id) {
            Ok(())
        } else {
            Err(format!(
                "SOLID_EDIT_TARGET_CHANGED: select feature #{} again or cancel the draft",
                self.feature_id.get()
            ))
        }
    }

    fn require_current(&self, document: &Document, epoch: u64) -> Result<(), String> {
        self.source.require_current(document, epoch)?;
        let record = document
            .solid_feature(self.feature_id)
            .ok_or("SOLID_EDIT_FEATURE_REMOVED")?;
        if record.definition != self.definition {
            return Err("SOLID_EDIT_FEATURE_CHANGED: select it again".into());
        }
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct SolidUi {
    pub(super) active: bool,
    pub(super) scene: SolidScene,
    mode: SolidForm,
    creation_source: Option<DocumentSource>,
    editor: Option<SolidEditBinding>,
    sketch: Option<SketchCapture>,
    selected_feature: Option<SolidFeatureId>,
    selected_order: Vec<SolidFeatureId>,
    selection_source: Option<SelectionSource>,
    list_ids: Vec<SolidFeatureId>,
    draft_dirty: bool,
    status: String,
}

fn number(text: &str, label: &str) -> Result<f64, String> {
    let value: f64 = text
        .trim()
        .replace(',', ".")
        .parse()
        .map_err(|_| format!("{label}: enter a number in metres"))?;
    if !value.is_finite() {
        return Err(format!("{label}: value must be finite"));
    }
    Ok(value)
}
fn positive(text: &str, label: &str) -> Result<f64, String> {
    let value = number(text, label)?;
    if value <= 0.0 {
        return Err(format!("{label}: value must be positive"));
    }
    Ok(value)
}
fn feature_id(text: &str, label: &str) -> Result<SolidFeatureId, String> {
    let raw = text
        .trim()
        .parse::<u64>()
        .map_err(|_| format!("{label}: enter a feature ID"))?;
    if raw == 0 {
        return Err(format!("{label}: ID must be nonzero"));
    }
    Ok(SolidFeatureId::new(raw))
}
fn straight_closed_polyline(geometry: &EntityGeometry) -> Result<Vec<[f64; 2]>, String> {
    match geometry {
        EntityGeometry::Polyline {
            vertices,
            closed: true,
        } if vertices.len() >= 3 && vertices.iter().all(|vertex| vertex.bulge == 0.0) => {
            Ok(vertices
                .iter()
                .map(|vertex| [vertex.point.x, vertex.point.y])
                .collect())
        }
        _ => Err("SOLID_SKETCH_UNSUPPORTED: select one closed, straight-edge polyline".into()),
    }
}
fn drawing_normal(document: &Document, drawing_id: DrawingId) -> Result<[f64; 3], String> {
    let plane = &document
        .drawing(drawing_id)
        .ok_or("SOLID_SKETCH_DRAWING_REMOVED")?
        .plane;
    plane.validate().map_err(|error| error.to_string())?;
    let u = [plane.u_axis.x, plane.u_axis.y, plane.u_axis.z];
    let v = [plane.v_axis.x, plane.v_axis.y, plane.v_axis.z];
    Ok([
        u[1] * v[2] - u[2] * v[1],
        u[2] * v[0] - u[0] * v[2],
        u[0] * v[1] - u[1] * v[0],
    ])
}
fn sketch_recipe(
    document: &Document,
    drawing_id: DrawingId,
    entity_id: DraftEntityId,
    direction_m: [f64; 3],
) -> Result<SolidRecipe, String> {
    let drawing = document
        .drawing(drawing_id)
        .ok_or("SOLID_SKETCH_DRAWING_REMOVED")?;
    let entity = document
        .draft_entity(drawing_id, entity_id)
        .ok_or("SOLID_SKETCH_ENTITY_REMOVED")?;
    let outer = straight_closed_polyline(&entity.geometry)?;
    let plane = &drawing.plane;
    let recipe = SolidRecipe::Extrusion {
        profile: PlanarProfile {
            origin_m: [plane.origin.x, plane.origin.y, plane.origin.z],
            x_axis: [plane.u_axis.x, plane.u_axis.y, plane.u_axis.z],
            y_axis: [plane.v_axis.x, plane.v_axis.y, plane.v_axis.z],
            outer,
            holes: Vec::new(),
        },
        direction_m,
    };
    recipe.validate().map_err(|error| error.to_string())?;
    Ok(recipe)
}

fn preflight(document: &Document, definition: &SolidFeatureDefinition) -> Result<(), String> {
    let backend = OcctBackend;
    let capabilities = backend.capabilities();
    if !capabilities.exact_brep || !capabilities.tessellation {
        return Err("SOLID_KERNEL_UNAVAILABLE: exact OCCT modelling is not enabled".into());
    }
    let recipe = match definition {
        SolidFeatureDefinition::Primitive { recipe } => {
            if !capabilities.analytic_primitives {
                return Err("SOLID_PRIMITIVES_UNAVAILABLE".into());
            }
            recipe.clone()
        }
        SolidFeatureDefinition::SketchExtrusion {
            drawing_id,
            entity_id,
            direction_m,
        } => {
            if !capabilities.polygon_extrusion {
                return Err("SOLID_EXTRUSION_UNAVAILABLE".into());
            }
            sketch_recipe(document, *drawing_id, *entity_id, *direction_m)?
        }
        SolidFeatureDefinition::Difference { base_id, tool_id } => {
            if !capabilities.boolean_difference {
                return Err("SOLID_DIFFERENCE_UNAVAILABLE".into());
            }
            if base_id == tool_id {
                return Err("SOLID_DIFFERENCE_SAME_FEATURE".into());
            }
            SolidRecipe::Difference {
                base: Box::new(document.solid_recipe(*base_id).map_err(|e| e.to_string())?),
                tool: Box::new(document.solid_recipe(*tool_id).map_err(|e| e.to_string())?),
            }
        }
    };
    recipe.validate().map_err(|e| e.to_string())?;
    let solid = backend.rebuild(&recipe).map_err(|e| e.to_string())?;
    let observation = backend.observe(&solid).map_err(|e| e.to_string())?;
    if !observation.valid {
        return Err("SOLID_BREP_INVALID".into());
    }
    if !observation.is_empty {
        let mesh = backend
            .tessellate(&solid, TessellationOptions::default())
            .map_err(|e| e.to_string())?;
        if mesh.triangles.is_empty() {
            return Err("SOLID_TESSELLATION_EMPTY".into());
        }
    }
    Ok(())
}

/// The viewport's selected IDs are authoritative. An empty selection clears
/// the editor target even when no ObjectPicked event accompanies the change.
fn observed_solid_selection(
    previous_order: &[SolidFeatureId],
    previous_target: Option<SolidFeatureId>,
    current: &[SolidFeatureId],
    picked: Option<SolidFeatureId>,
) -> (Vec<SolidFeatureId>, Option<SolidFeatureId>) {
    let mut order: Vec<_> = previous_order
        .iter()
        .copied()
        .filter(|id| current.contains(id))
        .collect();
    if let Some(id) = picked.filter(|id| current.contains(id)) {
        if !order.contains(&id) {
            order.push(id);
        }
    }
    for id in current {
        if !order.contains(id) {
            order.push(*id);
        }
    }
    let target = picked
        .filter(|id| current.contains(id))
        .or_else(|| previous_target.filter(|id| order.contains(id)))
        .or_else(|| order.first().copied());
    (order, target)
}

#[cfg(test)]
mod selection_tests {
    use super::*;

    fn create_box_feature(
        document: &mut Document,
    ) -> (SolidFeatureId, SolidFeatureDefinition) {
        let definition = SolidFeatureDefinition::Primitive {
            recipe: solid_core::SolidRecipe::Box {
                origin_m: [0.0; 3],
                size_m: [2.0; 3],
            },
        };
        let transaction = document
            .begin_transaction("solid-ui-source-test", document.revision())
            .with(Command::Cad(CadCommand::CreateSolidFeature {
                name: "Source box".into(),
                definition: definition.clone(),
            }));
        let receipt = document.commit(transaction).unwrap();
        (receipt.delta.cad_model.created_features[0], definition)
    }

    #[test]
    fn empty_viewport_selection_clears_solid_edit_target_without_pick_event() {
        let id = SolidFeatureId::new(17);
        let (order, target) = observed_solid_selection(&[id], Some(id), &[], None);
        assert!(order.is_empty());
        assert_eq!(target, None);
    }

    #[test]
    fn replacement_selection_does_not_keep_previous_target() {
        let old = SolidFeatureId::new(17);
        let new = SolidFeatureId::new(18);
        let (order, target) = observed_solid_selection(&[old], Some(old), &[new], None);
        assert_eq!(order, vec![new]);
        assert_eq!(target, Some(new));
    }

    #[test]
    fn document_source_rejects_reopened_runtime_and_changed_open_epoch() {
        let document = Document::new("Solid source identity").unwrap();
        let epoch = 7;
        let source = DocumentSource::capture(&document, epoch);
        assert!(source.require_current(&document, epoch).is_ok());

        let reopened = Document::from_json_str(&document.to_json_string().unwrap()).unwrap();
        assert_eq!(reopened.document_uuid, document.document_uuid);
        assert_eq!(reopened.revision(), document.revision());
        assert_ne!(reopened.runtime_instance_id(), document.runtime_instance_id());
        assert!(source.require_current(&reopened, epoch).is_err());
        assert!(source.require_current(&document, epoch + 1).is_err());
    }

    #[test]
    fn document_source_rejects_a_new_core_revision() {
        let mut document = Document::new("Solid source revision").unwrap();
        let source = DocumentSource::capture(&document, 3);
        create_box_feature(&mut document);

        assert!(document.revision() > source.revision);
        assert!(source.require_current(&document, 3).is_err());
    }

    #[test]
    fn solid_edit_binding_rejects_reopened_document_with_same_feature() {
        let mut document = Document::new("Solid edit binding").unwrap();
        let (feature_id, definition) = create_box_feature(&mut document);
        let binding = SolidEditBinding {
            source: DocumentSource::capture(&document, 5),
            feature_id,
            definition: definition.clone(),
        };
        assert!(binding.require_current(&document, 5).is_ok());

        let reopened = Document::from_json_str(&document.to_json_string().unwrap()).unwrap();
        assert_eq!(reopened.document_uuid, document.document_uuid);
        assert_eq!(reopened.revision(), document.revision());
        assert_ne!(reopened.runtime_instance_id(), document.runtime_instance_id());
        assert_eq!(
            &reopened.solid_feature(feature_id).unwrap().definition,
            &definition
        );
        assert!(binding
            .require_current(&reopened, 5)
            .unwrap_err()
            .starts_with("SOLID_STALE_DOCUMENT_OR_REVISION"));
    }

    #[test]
    fn edit_binding_cannot_apply_to_a_different_or_cleared_selection() {
        let mut document = Document::new("Solid edit target").unwrap();
        let (feature_id, definition) = create_box_feature(&mut document);
        let other = document.next_solid_feature_id();
        let transaction = document
            .begin_transaction("solid-ui-other-feature", document.revision())
            .with(Command::Cad(CadCommand::CreateSolidFeature {
                name: "Other box".into(),
                definition: definition.clone(),
            }));
        document.commit(transaction).unwrap();
        assert!(document.solid_feature(other).is_some());
        let binding = SolidEditBinding {
            source: DocumentSource::capture(&document, 5),
            feature_id,
            definition,
        };
        assert!(binding.require_selected(Some(feature_id)).is_ok());
        assert!(binding.require_selected(Some(other)).unwrap_err().starts_with("SOLID_EDIT_TARGET_CHANGED"));
        assert!(binding.require_selected(None).unwrap_err().starts_with("SOLID_EDIT_TARGET_CHANGED"));
        assert!(binding.require_current(&document, 5).is_ok());
    }
}

impl App {
    fn cad_solid_guard_selection_source(&mut self) {
        let current = self
            .document
            .as_ref()
            .map(|document| SelectionSource::capture(document, self.api_document_generation));
        if self.solid_ui.selection_source != current {
            self.solid_ui.selected_feature = None;
            self.solid_ui.selected_order.clear();
            self.solid_ui.selection_source = current;
        }
    }

    fn cad_solid_status(&mut self, cx: &mut Cx, value: impl Into<String>) {
        self.solid_ui.status = value.into();
        self.ui
            .label(cx, ids!(solid_status))
            .set_text(cx, &self.solid_ui.status);
    }

    pub(super) fn cad_solid_set_active(&mut self, cx: &mut Cx, active: bool) {
        self.solid_ui.active = active;
        self.ui
            .widget(cx, ids!(cad_solid_panel))
            .set_visible(cx, active);
        if active && self.solid_ui.creation_source.is_none() && !self.solid_ui.draft_dirty {
            self.solid_ui.creation_source = self
                .document
                .as_ref()
                .map(|document| DocumentSource::capture(document, self.api_document_generation));
        }
        self.cad_solid_refresh(cx);
    }

    /// The caller observes the actual viewport selection after its widget
    /// action. IDs are resolved through the source-qualified solid map first;
    /// a numerically equal feature ID is never treated as an ElementId.
    pub(super) fn cad_solid_observe_viewport_selection(
        &mut self,
        cx: &mut Cx,
        selected_object_ids: &[ObjectId],
        picked: Option<ObjectId>,
    ) {
        self.cad_solid_guard_selection_source();
        let current: Vec<SolidFeatureId> = selected_object_ids
            .iter()
            .filter_map(
                |object_id| match self.cad_solid_classify_object(cx, *object_id) {
                    CadSceneObject::Solid(id) => Some(id),
                    _ => None,
                },
            )
            .collect();
        let picked_solid = picked.and_then(|object_id| {
            if let CadSceneObject::Solid(id) = self.cad_solid_classify_object(cx, object_id) {
                Some(id)
            } else {
                None
            }
        });
        let (order, target) = observed_solid_selection(
            &self.solid_ui.selected_order,
            self.solid_ui.selected_feature,
            &current,
            picked_solid,
        );
        self.solid_ui.selected_order = order;
        self.solid_ui.selected_feature = target;
        if self.solid_ui.selected_feature.is_some() {
            self.selected_element = None;
            self.semantic_selection = None;
            self.selected_operation = None;
            self.refresh_inspector(cx);
        }
        self.cad_solid_refresh(cx);
    }

    pub(super) fn cad_solid_select_feature(
        &mut self,
        cx: &mut Cx,
        feature_id: SolidFeatureId,
    ) -> Result<(), String> {
        self.cad_solid_guard_selection_source();
        let document = self.document.as_ref().ok_or("SOLID_NO_DOCUMENT")?;
        if document.solid_feature(feature_id).is_none() {
            return Err("SOLID_FEATURE_REMOVED".into());
        }
        self.solid_ui.selected_feature = Some(feature_id);
        self.solid_ui.selected_order = vec![feature_id];
        self.selected_element = None;
        self.semantic_selection = None;
        self.selected_operation = None;
        if let Some(mut viewport) = self.viewport_widget(cx).borrow_mut::<CadViewport>() {
            let object_id = self.solid_ui.scene.object_for_feature(
                document,
                self.api_document_generation,
                viewport.viewer().scene(),
                feature_id,
            );
            if let Some(object_id) = object_id {
                let _ = viewport.viewer_mut().select(Some(object_id), false);
                cx.redraw_all();
            }
        }
        self.refresh_inspector(cx);
        self.cad_solid_refresh(cx);
        Ok(())
    }

    pub(super) fn cad_solid_refresh(&mut self, cx: &mut Cx) {
        self.cad_solid_guard_selection_source();
        let Some(document) = self.document.as_ref() else {
            self.solid_ui.list_ids.clear();
            self.ui
                .drop_down(cx, ids!(solid_feature_selector))
                .set_labels(cx, vec!["No Document".into()]);
            self.ui
                .button(cx, ids!(solid_create))
                .set_enabled(cx, false);
            self.ui.button(cx, ids!(solid_apply)).set_enabled(cx, false);
            self.ui.button(cx, ids!(solid_edit)).set_enabled(cx, false);
            self.cad_solid_status(cx, "Open a Document to create a solid feature");
            return;
        };
        self.solid_ui.list_ids = document.solid_features().keys().copied().collect();
        let labels: Vec<String> = if self.solid_ui.list_ids.is_empty() {
            vec!["No solid features".into()]
        } else {
            self.solid_ui
                .list_ids
                .iter()
                .filter_map(|id| {
                    document
                        .solid_feature(*id)
                        .map(|record| format!("#{} · {}", id.get(), record.name))
                })
                .collect()
        };
        let selected_index = self
            .solid_ui
            .selected_feature
            .and_then(|id| {
                self.solid_ui
                    .list_ids
                    .iter()
                    .position(|candidate| *candidate == id)
            })
            .unwrap_or(0);
        let selector = self.ui.drop_down(cx, ids!(solid_feature_selector));
        selector.set_labels(cx, labels);
        selector.set_selected_item(cx, selected_index);
        let selected = if self.solid_ui.selected_order.is_empty() {
            "none".into()
        } else {
            self.solid_ui
                .selected_order
                .iter()
                .map(|id| format!("#{}", id.get()))
                .collect::<Vec<_>>()
                .join(" → ")
        };
        self.ui.text_input(cx, ids!(solid_selected_list)).set_text(
            cx,
            &format!("Selected feature IDs: {selected}\nSubtract uses base → tool."),
        );
        self.ui
            .label(cx, ids!(solid_mode_label))
            .set_text(cx, self.solid_ui.mode.label());
        self.ui.label(cx, ids!(solid_sketch_source)).set_text(
            cx,
            &self
                .solid_ui
                .sketch
                .as_ref()
                .map(|source| {
                    format!(
                        "Captured drawing #{} / polyline #{} · rev {}",
                        source.drawing_id.get(),
                        source.entity_id.get(),
                        source.source.revision
                    )
                })
                .unwrap_or_else(|| "No captured drawing/entity".into()),
        );
        let editing_target_matches = self.solid_ui.editor.as_ref().is_some_and(|binding| {
            binding.require_selected(self.solid_ui.selected_feature).is_ok()
        });
        let editing_current = editing_target_matches && self.solid_ui.editor.as_ref().is_some_and(|binding| {
            binding.require_current(document, self.api_document_generation).is_ok()
        });
        let creation_current = self
            .solid_ui
            .creation_source
            .as_ref()
            .is_some_and(|source| {
                source
                    .require_current(document, self.api_document_generation)
                    .is_ok()
            });
        self.ui
            .button(cx, ids!(solid_create))
            .set_enabled(cx, creation_current && self.solid_ui.editor.is_none());
        self.ui
            .button(cx, ids!(solid_apply))
            .set_enabled(cx, editing_current);
        self.ui.button(cx, ids!(solid_edit)).set_enabled(
            cx,
            self.solid_ui
                .selected_feature
                .is_some_and(|id| document.solid_feature(id).is_some()),
        );
        if self.solid_ui.editor.is_some() && !editing_target_matches {
            let bound_id = self.solid_ui.editor.as_ref().expect("editor checked").feature_id;
            self.cad_solid_status(cx, format!(
                "SOLID_EDIT_TARGET_CHANGED: draft for feature #{} preserved; select it to apply or cancel",
                bound_id.get()
            ));
        } else if self.solid_ui.editor.is_some() && !editing_current {
            self.cad_solid_status(
                cx,
                "SOLID_STALE_EDIT: select the feature again; draft preserved",
            );
        } else if editing_current
            && self.solid_ui.status.starts_with("SOLID_EDIT_TARGET_CHANGED")
        {
            let bound_id = self.solid_ui.editor.as_ref().expect("editor checked").feature_id;
            self.cad_solid_status(
                cx,
                format!("Editing feature #{} · draft restored", bound_id.get()),
            );
        } else if self.solid_ui.editor.is_none() && self.solid_ui.draft_dirty && !creation_current {
            self.cad_solid_status(
                cx,
                "SOLID_STALE_DRAFT: select the mode again; draft preserved",
            );
        } else if let Some(error) = self
            .solid_ui
            .selected_feature
            .and_then(|id| self.solid_ui.scene.errors.get(&id))
            .cloned()
        {
            self.cad_solid_status(cx, format!("Solid display unavailable: {error}"));
        } else if !self.solid_ui.status.is_empty() {
            self.ui
                .label(cx, ids!(solid_status))
                .set_text(cx, &self.solid_ui.status);
        }
    }

    fn cad_solid_begin_mode(&mut self, cx: &mut Cx, mode: SolidForm) {
        self.solid_ui.mode = mode;
        self.solid_ui.editor = None;
        self.solid_ui.creation_source = self
            .document
            .as_ref()
            .map(|document| DocumentSource::capture(document, self.api_document_generation));
        self.solid_ui.draft_dirty = false;
        self.cad_solid_status(cx, format!("{} · new feature", mode.label()));
        self.cad_solid_refresh(cx);
    }

    fn cad_solid_capture_sketch(&mut self, cx: &mut Cx) -> Result<(), String> {
        let document = self.document.as_ref().ok_or("SOLID_NO_DOCUMENT")?;
        let drawing_id = self
            .drafting_ui
            .active_drawing
            .ok_or("SOLID_NO_ACTIVE_DRAWING")?;
        let [entity_id] = self.drafting_ui.selected_ids.as_slice() else {
            return Err("SOLID_SKETCH_SELECT_EXACTLY_ONE_ENTITY".into());
        };
        let drawing = document
            .drawing(drawing_id)
            .ok_or("SOLID_SKETCH_DRAWING_REMOVED")?;
        drawing.plane.validate().map_err(|e| e.to_string())?;
        let entity = document
            .draft_entity(drawing_id, *entity_id)
            .ok_or("SOLID_SKETCH_ENTITY_REMOVED")?;
        straight_closed_polyline(&entity.geometry)?;
        let capture = SketchCapture {
            source: DocumentSource::capture(document, self.api_document_generation),
            drawing_id,
            entity_id: *entity_id,
            drawing_revision: drawing.revision,
            entity_revision: entity.revision,
        };
        self.solid_ui.sketch = Some(capture);
        self.solid_ui.creation_source = self
            .document
            .as_ref()
            .map(|document| DocumentSource::capture(document, self.api_document_generation));
        self.cad_solid_status(
            cx,
            "Analytic closed polyline captured from the active drawing",
        );
        self.cad_solid_refresh(cx);
        Ok(())
    }

    fn cad_solid_use_selected_pair(&mut self, cx: &mut Cx) -> Result<(), String> {
        let [base, tool] = self.solid_ui.selected_order.as_slice() else {
            return Err("SOLID_SUBTRACT_SELECT_EXACTLY_TWO_FEATURES".into());
        };
        self.ui
            .text_input(cx, ids!(solid_base_id))
            .set_text(cx, &base.get().to_string());
        self.ui
            .text_input(cx, ids!(solid_tool_id))
            .set_text(cx, &tool.get().to_string());
        self.solid_ui.draft_dirty = true;
        self.cad_solid_status(
            cx,
            format!("Difference #{} minus #{}", base.get(), tool.get()),
        );
        Ok(())
    }

    fn cad_solid_recipe_from_form(&self, cx: &Cx) -> Result<SolidRecipe, String> {
        let field = |id: &[LiveId]| self.ui.text_input(cx, id).text();
        let xyz = [
            number(&field(ids!(solid_x)), "X")?,
            number(&field(ids!(solid_y)), "Y")?,
            number(&field(ids!(solid_z)), "Z")?,
        ];
        let recipe = match self.solid_ui.mode {
            SolidForm::Box => SolidRecipe::Box {
                origin_m: xyz,
                size_m: [
                    positive(&field(ids!(solid_sx)), "Size X")?,
                    positive(&field(ids!(solid_sy)), "Size Y")?,
                    positive(&field(ids!(solid_sz)), "Size Z")?,
                ],
            },
            SolidForm::Sphere => SolidRecipe::Sphere {
                center_m: xyz,
                radius_m: positive(&field(ids!(solid_radius)), "Radius")?,
            },
            SolidForm::Cylinder => SolidRecipe::Cylinder {
                base_m: xyz,
                axis: [0.0, 0.0, 1.0],
                radius_m: positive(&field(ids!(solid_radius)), "Radius")?,
                height_m: positive(&field(ids!(solid_height)), "Height")?,
            },
            _ => return Err("SOLID_PRIMITIVE_MODE_REQUIRED".into()),
        };
        recipe.validate().map_err(|error| error.to_string())?;
        Ok(recipe)
    }

    fn cad_solid_definition_from_form(
        &self,
        cx: &Cx,
        document: &Document,
    ) -> Result<SolidFeatureDefinition, String> {
        let field = |id: &[LiveId]| self.ui.text_input(cx, id).text();
        match self.solid_ui.mode {
            SolidForm::Box | SolidForm::Sphere | SolidForm::Cylinder => {
                Ok(SolidFeatureDefinition::Primitive {
                    recipe: self.cad_solid_recipe_from_form(cx)?,
                })
            }
            SolidForm::SketchExtrusion => {
                let capture = self
                    .solid_ui
                    .sketch
                    .as_ref()
                    .ok_or("SOLID_SKETCH_CAPTURE_REQUIRED")?;
                capture.require_current(document, self.api_document_generation)?;
                let height = number(&field(ids!(solid_extrude_height)), "Extrusion height")?;
                if height.abs() <= 1.0e-9 {
                    return Err("SOLID_EXTRUSION_HEIGHT_ZERO".into());
                }
                let normal = drawing_normal(document, capture.drawing_id)?;
                Ok(SolidFeatureDefinition::SketchExtrusion {
                    drawing_id: capture.drawing_id,
                    entity_id: capture.entity_id,
                    direction_m: normal.map(|coordinate| coordinate * height),
                })
            }
            SolidForm::Difference => {
                let base_id = feature_id(&field(ids!(solid_base_id)), "Base")?;
                let tool_id = feature_id(&field(ids!(solid_tool_id)), "Tool")?;
                if base_id == tool_id {
                    return Err("SOLID_DIFFERENCE_SAME_FEATURE".into());
                }
                if document.solid_feature(base_id).is_none()
                    || document.solid_feature(tool_id).is_none()
                {
                    return Err("SOLID_DIFFERENCE_SOURCE_FEATURE_REMOVED".into());
                }
                Ok(SolidFeatureDefinition::Difference { base_id, tool_id })
            }
        }
    }

    fn cad_solid_begin_edit(&mut self, cx: &mut Cx) -> Result<(), String> {
        let document = self.document.as_ref().ok_or("SOLID_NO_DOCUMENT")?;
        let id = self
            .solid_ui
            .selected_feature
            .ok_or("SOLID_SELECT_FEATURE_TO_EDIT")?;
        if self.solid_ui.draft_dirty && self.solid_ui.editor.as_ref().is_some_and(|editor| editor.feature_id != id) {
            return Err("SOLID_EDIT_DRAFT_DIRTY: apply the previous feature or cancel its draft before editing another".into());
        }
        let record = document
            .solid_feature(id)
            .ok_or("SOLID_EDIT_FEATURE_REMOVED")?;
        let definition = record.definition.clone();
        let source = DocumentSource::capture(document, self.api_document_generation);
        self.ui
            .text_input(cx, ids!(solid_name))
            .set_text(cx, &record.name);
        match &definition {
            SolidFeatureDefinition::Primitive {
                recipe: SolidRecipe::Box { origin_m, size_m },
            } => {
                self.solid_ui.mode = SolidForm::Box;
                self.cad_solid_set_xyz(cx, *origin_m);
                for (id, value) in [
                    (ids!(solid_sx), size_m[0]),
                    (ids!(solid_sy), size_m[1]),
                    (ids!(solid_sz), size_m[2]),
                ] {
                    self.ui.text_input(cx, id).set_text(cx, &value.to_string());
                }
            }
            SolidFeatureDefinition::Primitive {
                recipe: SolidRecipe::Sphere { center_m, radius_m },
            } => {
                self.solid_ui.mode = SolidForm::Sphere;
                self.cad_solid_set_xyz(cx, *center_m);
                self.ui
                    .text_input(cx, ids!(solid_radius))
                    .set_text(cx, &radius_m.to_string());
            }
            SolidFeatureDefinition::Primitive {
                recipe:
                    SolidRecipe::Cylinder {
                        base_m,
                        axis,
                        radius_m,
                        height_m,
                    },
            } => {
                if *axis != [0.0, 0.0, 1.0] {
                    return Err(
                        "SOLID_EDIT_AXIS_UNSUPPORTED: this form edits +Z cylinders only".into(),
                    );
                }
                self.solid_ui.mode = SolidForm::Cylinder;
                self.cad_solid_set_xyz(cx, *base_m);
                self.ui
                    .text_input(cx, ids!(solid_radius))
                    .set_text(cx, &radius_m.to_string());
                self.ui
                    .text_input(cx, ids!(solid_height))
                    .set_text(cx, &height_m.to_string());
            }
            SolidFeatureDefinition::Primitive { .. } => {
                return Err("SOLID_EDIT_RECIPE_UNSUPPORTED_IN_THIS_FORM".into());
            }
            SolidFeatureDefinition::SketchExtrusion {
                drawing_id,
                entity_id,
                direction_m,
            } => {
                let drawing = document
                    .drawing(*drawing_id)
                    .ok_or("SOLID_SKETCH_DRAWING_REMOVED")?;
                let entity = document
                    .draft_entity(*drawing_id, *entity_id)
                    .ok_or("SOLID_SKETCH_ENTITY_REMOVED")?;
                straight_closed_polyline(&entity.geometry)?;
                let normal = drawing_normal(document, *drawing_id)?;
                let height: f64 = normal
                    .iter()
                    .zip(direction_m)
                    .map(|(axis, value)| *axis * *value)
                    .sum();
                if height.abs() <= 1.0e-9
                    || normal.iter().zip(direction_m).any(|(axis, value)| {
                        (*axis * height - *value).abs() > 1.0e-8 * height.abs().max(1.0)
                    })
                {
                    return Err("SOLID_EDIT_DIRECTION_UNSUPPORTED: direction is not along the drawing normal".into());
                }
                self.solid_ui.mode = SolidForm::SketchExtrusion;
                self.solid_ui.sketch = Some(SketchCapture {
                    source: source.clone(),
                    drawing_id: *drawing_id,
                    entity_id: *entity_id,
                    drawing_revision: drawing.revision,
                    entity_revision: entity.revision,
                });
                self.ui
                    .text_input(cx, ids!(solid_extrude_height))
                    .set_text(cx, &height.to_string());
            }
            SolidFeatureDefinition::Difference { base_id, tool_id } => {
                self.solid_ui.mode = SolidForm::Difference;
                self.ui
                    .text_input(cx, ids!(solid_base_id))
                    .set_text(cx, &base_id.get().to_string());
                self.ui
                    .text_input(cx, ids!(solid_tool_id))
                    .set_text(cx, &tool_id.get().to_string());
            }
        }
        self.solid_ui.editor = Some(SolidEditBinding {
            source,
            feature_id: id,
            definition,
        });
        self.solid_ui.draft_dirty = false;
        self.cad_solid_status(
            cx,
            format!(
                "Editing feature #{} · apply checks exact Document revision",
                id.get()
            ),
        );
        self.cad_solid_refresh(cx);
        Ok(())
    }

    fn cad_solid_set_xyz(&self, cx: &mut Cx, xyz: [f64; 3]) {
        for (id, value) in [
            (ids!(solid_x), xyz[0]),
            (ids!(solid_y), xyz[1]),
            (ids!(solid_z), xyz[2]),
        ] {
            self.ui.text_input(cx, id).set_text(cx, &value.to_string());
        }
    }

    fn cad_solid_commit(&mut self, cx: &mut Cx, edit: bool) -> Result<(), String> {
        let document = self.document.as_ref().ok_or("SOLID_NO_DOCUMENT")?;
        let binding = if edit {
            let editor = self
                .solid_ui
                .editor
                .as_ref()
                .ok_or("SOLID_EDIT_NOT_STARTED")?;
            editor.require_selected(self.solid_ui.selected_feature)?;
            editor.require_current(document, self.api_document_generation)?;
            editor.source.clone()
        } else {
            if self.solid_ui.editor.is_some() {
                return Err("SOLID_CANCEL_EDIT_BEFORE_CREATE".into());
            }
            let source = self
                .solid_ui
                .creation_source
                .as_ref()
                .ok_or("SOLID_CREATE_SOURCE_NOT_CAPTURED")?;
            source.require_current(document, self.api_document_generation)?;
            source.clone()
        };
        let definition = self.cad_solid_definition_from_form(cx, document)?;
        preflight(document, &definition)?;
        let name = self
            .ui
            .text_input(cx, ids!(solid_name))
            .text()
            .trim()
            .to_owned();
        if name.is_empty() {
            return Err("SOLID_FEATURE_NAME_REQUIRED".into());
        }
        if edit
            && document
                .solid_feature(
                    self.solid_ui
                        .editor
                        .as_ref()
                        .ok_or("SOLID_EDIT_NOT_STARTED")?
                        .feature_id,
                )
                .is_some_and(|record| record.name != name)
        {
            return Err("SOLID_RENAME_UNSUPPORTED: restore the stored name before Apply".into());
        }
        let selected_id = if edit {
            self.solid_ui
                .editor
                .as_ref()
                .ok_or("SOLID_EDIT_NOT_STARTED")?
                .feature_id
        } else {
            document.next_solid_feature_id()
        };
        let command = if edit {
            CadCommand::UpdateSolidFeature {
                id: selected_id,
                definition,
            }
        } else {
            CadCommand::CreateSolidFeature { name, definition }
        };
        let command_id = self.next_command_id(if edit { "solid-update" } else { "solid-create" });
        {
            let document = self.document.as_mut().ok_or("SOLID_NO_DOCUMENT")?;
            let mut transaction = document.begin_transaction(command_id, binding.revision);
            transaction.push(Command::Cad(command));
            document
                .commit(transaction)
                .map_err(|error| error.to_string())?;
        }
        self.solid_ui.editor = None;
        self.solid_ui.draft_dirty = false;
        self.solid_ui.creation_source = self
            .document
            .as_ref()
            .map(|document| DocumentSource::capture(document, self.api_document_generation));
        self.solid_ui.selected_feature = Some(selected_id);
        self.solid_ui.selected_order = vec![selected_id];
        self.select_latest_operation();
        self.refresh_unified_after_commit(cx, false);
        // CadModel changes can have no BIM dirty IDs, so the ordinary refresh
        // may legitimately skip its scene rebuild.
        self.cad_solid_refresh_overlay(cx);
        self.cad_solid_status(
            cx,
            format!(
                "Feature #{} committed to the current Document",
                selected_id.get()
            ),
        );
        self.cad_solid_select_feature(cx, selected_id)?;
        Ok(())
    }

    fn cad_solid_cancel(&mut self, cx: &mut Cx) {
        self.solid_ui.editor = None;
        self.solid_ui.draft_dirty = false;
        self.solid_ui.creation_source = self
            .document
            .as_ref()
            .map(|document| DocumentSource::capture(document, self.api_document_generation));
        self.cad_solid_status(cx, "Draft cancelled; Document unchanged");
        self.cad_solid_refresh(cx);
    }

    pub(super) fn cad_solid_handle_actions(&mut self, cx: &mut Cx, actions: &Actions) {
        if !self.solid_ui.active {
            return;
        }
        if let Some(index) = self
            .ui
            .drop_down(cx, ids!(solid_feature_selector))
            .selected(actions)
        {
            if let Some(id) = self.solid_ui.list_ids.get(index).copied() {
                if let Err(error) = self.cad_solid_select_feature(cx, id) {
                    self.cad_solid_status(cx, error);
                }
            }
        }
        for (path, mode) in [
            (ids!(solid_mode_box), SolidForm::Box),
            (ids!(solid_mode_sphere), SolidForm::Sphere),
            (ids!(solid_mode_cylinder), SolidForm::Cylinder),
            (ids!(solid_mode_extrude), SolidForm::SketchExtrusion),
            (ids!(solid_mode_subtract), SolidForm::Difference),
        ] {
            if self.ui.button(cx, path).clicked(actions) {
                self.cad_solid_begin_mode(cx, mode);
            }
        }
        if [
            ids!(solid_name),
            ids!(solid_x),
            ids!(solid_y),
            ids!(solid_z),
            ids!(solid_sx),
            ids!(solid_sy),
            ids!(solid_sz),
            ids!(solid_radius),
            ids!(solid_height),
            ids!(solid_extrude_height),
            ids!(solid_base_id),
            ids!(solid_tool_id),
        ]
        .into_iter()
        .any(|path| self.ui.text_input(cx, path).changed(actions).is_some())
        {
            self.solid_ui.draft_dirty = true;
        }
        if self
            .ui
            .button(cx, ids!(solid_capture_sketch))
            .clicked(actions)
        {
            if let Err(error) = self.cad_solid_capture_sketch(cx) {
                self.cad_solid_status(cx, error);
            }
        }
        if self
            .ui
            .button(cx, ids!(solid_use_selected_pair))
            .clicked(actions)
        {
            if let Err(error) = self.cad_solid_use_selected_pair(cx) {
                self.cad_solid_status(cx, error);
            }
        }
        if self.ui.button(cx, ids!(solid_edit)).clicked(actions) {
            if let Err(error) = self.cad_solid_begin_edit(cx) {
                self.cad_solid_status(cx, error);
            }
        }
        if self.ui.button(cx, ids!(solid_cancel)).clicked(actions) {
            self.cad_solid_cancel(cx);
        }
        if self.ui.button(cx, ids!(solid_create)).clicked(actions) {
            if let Err(error) = self.cad_solid_commit(cx, false) {
                self.cad_solid_status(cx, error);
            }
        }
        if self.ui.button(cx, ids!(solid_apply)).clicked(actions) {
            if let Err(error) = self.cad_solid_commit(cx, true) {
                self.cad_solid_status(cx, error);
            }
        }
        self.cad_solid_refresh(cx);
    }
}
