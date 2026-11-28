//! Milestone A native editing, snaps and associative dimension overlays.
//! Only transient plans are held here; Core owns every durable mutation.
use super::*;
use crate::drafting_canvas::{AnalysisCanvasLayer, ScreenLabel, ScreenLabelPlacement};
use crate::drafting_controller::EditIntent;
use drafting_core::{
    DimensionAnchor, DimensionLocation, DraftEdit, DraftOperation, DraftSnapshot, LinearDimension,
    SnapCandidate, SnapKind, SnapQuery,
};

pub(super) struct UpgradeState {
    pub snap_enabled: bool,
    pub ortho_enabled: bool,
    pub multi_select: bool,
    pub tolerance_px: f64,
    pub snap: Option<SnapCandidate>,
    pub dimension_anchors: DimensionPointCapture,
    snapshot: Option<(CacheSourceKey, DraftSnapshot)>,
    annotations: Arc<AnalysisCanvasLayer>,
}
impl Default for UpgradeState {
    fn default() -> Self {
        Self {
            snap_enabled: true,
            ortho_enabled: false,
            multi_select: false,
            tolerance_px: 8.0,
            snap: None,
            dimension_anchors: Default::default(),
            snapshot: None,
            annotations: Arc::new(AnalysisCanvasLayer::default()),
        }
    }
}

#[derive(Default)]
pub(super) struct DimensionPointCapture {
    anchors: [Option<DimensionAnchor>; 2],
    points: [Option<DraftPoint>; 2],
}
impl DimensionPointCapture {
    fn capture(
        &mut self,
        snapshot: &DraftSnapshot,
        points: &[DraftPoint],
        associate: bool,
        replace: bool,
    ) -> Result<(), String> {
        if replace {
            *self = Default::default();
        }
        for (index, point) in points.iter().take(2).enumerate() {
            if self.anchors[index].is_none() {
                self.anchors[index] = Some(dimension_anchor(snapshot, *point, associate)?);
                self.points[index] = Some(*point);
            }
        }
        Ok(())
    }
}

impl App {
    pub(super) fn capture_upgrade_dimension_anchors(
        &mut self,
        replace: bool,
    ) -> Result<(), String> {
        if self.drafting_ui.controller.tool != Tool::LinearDimension {
            return Ok(());
        }
        let points = match self.drafting_ui.controller.preview_edit() {
            Some(EditIntent::LinearDimension { first, second, .. }) => vec![first, second],
            _ => self.drafting_ui.controller.points.clone(),
        };
        let associate = self.drafting_ui.upgrade.snap_enabled;
        // Capture immutable anchors when each point is accepted. A later snap
        // toggle or offset entry must not reinterpret an earlier accepted point.
        let mut capture = std::mem::take(&mut self.drafting_ui.upgrade.dimension_anchors);
        let result = self
            .upgrade_snapshot()
            .and_then(|snapshot| capture.capture(snapshot, &points, associate, replace));
        self.drafting_ui.upgrade.dimension_anchors = capture;
        result
    }
    fn upgrade_snapshot(&mut self) -> Result<&DraftSnapshot, String> {
        let drawing = self.drafting_ui.active_drawing.ok_or("Выберите чертёж")?;
        let document = self.document.as_ref().ok_or("Нет документа")?;
        let source = document
            .cache_source_key(drawing, self.api_document_generation)
            .map_err(|e| e.to_string())?;
        if self
            .drafting_ui
            .upgrade
            .snapshot
            .as_ref()
            .is_none_or(|(old, _)| old != &source)
        {
            let snapshot = document.snapshot(drawing).map_err(|e| e.to_string())?;
            self.drafting_ui.upgrade.snapshot = Some((source, snapshot));
        }
        Ok(&self
            .drafting_ui
            .upgrade
            .snapshot
            .as_ref()
            .expect("prepared snapshot")
            .1)
    }

    pub(super) fn upgrade_pointer(&mut self, raw: DraftPoint) -> Result<DraftPoint, String> {
        let mut point = raw;
        let base = self.drafting_ui.controller.points.last().copied();
        let ortho = self.drafting_ui.upgrade.ortho_enabled;
        let horizontal = base.map(|base| (raw.x - base.x).abs() >= (raw.y - base.y).abs());
        if ortho {
            if let (Some(base), Some(horizontal)) = (base, horizontal) {
                point = if horizontal {
                    DraftPoint::new(raw.x, base.y)
                } else {
                    DraftPoint::new(base.x, raw.y)
                };
            }
        }
        self.drafting_ui.upgrade.snap = None;
        if !self.drafting_ui.upgrade.snap_enabled {
            return Ok(point);
        }
        let tolerance =
            self.drafting_ui.upgrade.tolerance_px / self.drafting_ui.camera.pixels_per_metre;
        let query = SnapQuery::new(point, tolerance);
        let candidate = drafting_core::snap_point(self.upgrade_snapshot()?, &query)
            .map_err(|e| e.to_string())?;
        if let Some(candidate) = candidate {
            let on_axis = !ortho
                || base.is_none_or(|base| match horizontal {
                    Some(true) => (candidate.point.y - base.y).abs() <= 1e-9,
                    _ => (candidate.point.x - base.x).abs() <= 1e-9,
                });
            if on_axis {
                point = candidate.point;
                self.drafting_ui.upgrade.snap = Some(candidate);
            }
        }
        Ok(point)
    }

    pub(super) fn upgrade_plan(
        &mut self,
        edit: &EditIntent,
    ) -> Result<Vec<DraftOperation>, String> {
        self.drafting_intent_current()?;
        let ids = self.drafting_ui.intent_selection.clone();
        if ids.is_empty() || ids.len() > MAX_PREVIEW_ENTITIES {
            return Err("Выберите от 1 до 256 ручных CAD-объектов; для TRIM/EXTEND сначала цель, затем границы".into());
        }
        let snapshot = self.upgrade_snapshot()?;
        let planned = match edit {
            EditIntent::Copy { delta } => {
                drafting_core::plan_draft_edit(snapshot, &ids, DraftEdit::Copy { delta: *delta })
            }
            EditIntent::Rotate { pivot, angle_rad } => drafting_core::plan_draft_edit(
                snapshot,
                &ids,
                DraftEdit::Rotate {
                    pivot: *pivot,
                    angle_radians: *angle_rad,
                },
            ),
            EditIntent::Mirror { axis } => drafting_core::plan_draft_edit(
                snapshot,
                &ids,
                DraftEdit::Mirror {
                    axis_start: axis[0],
                    axis_end: axis[1],
                    copy: false,
                },
            ),
            EditIntent::Offset { distance_m } => drafting_core::plan_draft_edit(
                snapshot,
                &ids,
                DraftEdit::Offset {
                    distance: *distance_m,
                },
            ),
            EditIntent::Trim { pick } => {
                drafting_core::plan_trim(snapshot, ids[0], &ids[1..], *pick)
            }
            EditIntent::Extend { pick } => {
                drafting_core::plan_extend(snapshot, ids[0], &ids[1..], *pick)
            }
            EditIntent::LinearDimension { .. } => return Ok(Vec::new()),
        };
        planned.map_err(|e| e.to_string())
    }

    pub(super) fn apply_upgrade_edit(
        &mut self,
        cx: &mut Cx,
        edit: EditIntent,
    ) -> Result<Value, String> {
        self.drafting_intent_current()?;
        if let EditIntent::LinearDimension {
            first,
            second,
            offset_m,
        } = edit
        {
            return self.commit_upgrade_dimension(cx, first, second, offset_m);
        }
        let operations = self.upgrade_plan(&edit)?;
        if operations.is_empty() || operations.len() > MAX_PREVIEW_ENTITIES * 2 {
            return Err("Пустой или слишком большой план редактирования".into());
        }
        let source = self
            .drafting_ui
            .intent
            .clone()
            .ok_or("Нет захваченного источника")?;
        let drawing = self.drafting_ui.active_drawing.ok_or("Нет чертежа")?;
        let commands = operations
            .into_iter()
            .map(operation_command)
            .collect::<Result<Vec<_>, _>>()?;
        let command_id = self.next_command_id("draft-edit");
        let receipt = {
            let document = self.document.as_mut().ok_or("Нет документа")?;
            require_ui_intent(&source, document, drawing, self.api_document_generation)?;
            let mut transaction = document.begin_transaction(command_id, source.document_revision);
            for command in commands {
                transaction.push(Command::Draft(command));
            }
            document.commit(transaction).map_err(|e| e.to_string())?
        };
        self.drafting_ui.selected_ids.retain(|id| {
            self.document
                .as_ref()
                .and_then(|d| d.draft_entity(drawing, *id))
                .is_some()
        });
        if !receipt.created_draft_entities.is_empty() {
            self.drafting_ui.selected_ids = receipt.created_draft_entities.clone();
        }
        self.finish_upgrade_commit(cx);
        serde_json::to_value(receipt).map_err(|e| e.to_string())
    }

    fn commit_upgrade_dimension(
        &mut self,
        cx: &mut Cx,
        first: DraftPoint,
        second: DraftPoint,
        offset_m: f64,
    ) -> Result<Value, String> {
        if self.drafting_ui.upgrade.dimension_anchors.points != [Some(first), Some(second)] {
            return Err("Точки размера изменились: выберите их повторно".into());
        }
        let [first_anchor, second_anchor] =
            self.drafting_ui.upgrade.dimension_anchors.anchors.clone();
        let snapshot = self.upgrade_snapshot()?;
        let dimension = LinearDimension {
            first: first_anchor.ok_or("Первая точка размера не захвачена")?,
            second: second_anchor.ok_or("Вторая точка размера не захвачена")?,
            offset_m,
            precision: 3,
        };
        dimension.validate().map_err(|e| e.to_string())?;
        let resolved = drafting_core::resolve_linear_dimension(snapshot, &dimension)
            .map_err(|e| e.to_string())?;
        if resolved.value_m.is_none() {
            return Err("Размер не имеет текущего измерения".into());
        }
        let source = self
            .drafting_ui
            .intent
            .clone()
            .ok_or("Нет захваченного источника")?;
        let drawing = self.drafting_ui.active_drawing.ok_or("Нет чертежа")?;
        let command_id = self.next_command_id("draft-dimension");
        let receipt = {
            let document = self.document.as_mut().ok_or("Нет документа")?;
            require_ui_intent(&source, document, drawing, self.api_document_generation)?;
            let mut transaction = document.begin_transaction(command_id, source.document_revision);
            transaction.push(Command::Cad(ai_revit_core::CadCommand::CreateDimension {
                name: "Линейный размер".into(),
                drawing_id: drawing,
                dimension,
            }));
            document.commit(transaction).map_err(|e| e.to_string())?
        };
        self.finish_upgrade_commit(cx);
        serde_json::to_value(receipt).map_err(|e| e.to_string())
    }

    fn finish_upgrade_commit(&mut self, cx: &mut Cx) {
        self.drafting_ui.intent = None;
        self.drafting_ui.intent_selection.clear();
        self.drafting_ui.controller.cancel();
        self.drafting_ui.upgrade.snap = None;
        self.drafting_ui.upgrade.dimension_anchors = Default::default();
        self.drafting_ui.generation = self.drafting_ui.generation.saturating_add(1);
        self.capture_selection_intent();
        self.select_latest_operation();
        self.refresh_unified_after_commit(cx, false);
    }

    pub(super) fn upgrade_preview_geometry(&mut self) -> Vec<Geometry> {
        let Some(edit) = self.drafting_ui.controller.preview_edit() else {
            return Vec::new();
        };
        if matches!(edit, EditIntent::LinearDimension { .. }) {
            return Vec::new();
        }
        match self.upgrade_plan(&edit) {
            Ok(operations) => operations
                .into_iter()
                .filter_map(|operation| match operation {
                    DraftOperation::Create { geometry, .. }
                    | DraftOperation::Edit { geometry, .. } => Some(geometry),
                    _ => None,
                })
                .collect(),
            Err(error) => {
                self.drafting_ui.status = error;
                Vec::new()
            }
        }
    }

    pub(super) fn upgrade_annotations(&mut self) -> Arc<AnalysisCanvasLayer> {
        let mut layer = AnalysisCanvasLayer::default();
        let drawing = match self.drafting_ui.active_drawing {
            Some(id) => id,
            None => return Arc::new(layer),
        };
        let dimensions = self
            .document
            .as_ref()
            .map(|document| {
                document
                    .linear_dimensions()
                    .values()
                    .filter(|record| record.drawing_id == drawing)
                    .map(|record| (record.id, record.dimension.clone()))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let camera = self.drafting_ui.camera.clone();
        if let Ok(snapshot) = self.upgrade_snapshot() {
            for (id, dimension) in dimensions.iter().take(2048) {
                add_saved_dimension_overlay(&mut layer, &camera, snapshot, *id, dimension);
            }
        }
        if self.drafting_intent_current().is_ok() {
            if let Some(EditIntent::LinearDimension {
                first,
                second,
                offset_m,
            }) = self.drafting_ui.controller.preview_edit()
            {
                let dimension = LinearDimension {
                    first: DimensionAnchor::Fixed { point: first },
                    second: DimensionAnchor::Fixed { point: second },
                    offset_m,
                    precision: 3,
                };
                if let Ok(snapshot) = self.upgrade_snapshot() {
                    if let Ok(resolved) =
                        drafting_core::resolve_linear_dimension(snapshot, &dimension)
                    {
                        add_dimension_overlay(&mut layer, &camera, &resolved, [0.3, 1.0, 0.9, 1.0]);
                    }
                }
            }
        }
        if let Some(snap) = self.drafting_ui.upgrade.snap.as_ref() {
            let p = camera.world_to_screen(snap.point);
            for (a, b) in [
                (DraftPoint::new(-5., -5.), DraftPoint::new(5., -5.)),
                (DraftPoint::new(5., -5.), DraftPoint::new(5., 5.)),
                (DraftPoint::new(5., 5.), DraftPoint::new(-5., 5.)),
                (DraftPoint::new(-5., 5.), DraftPoint::new(-5., -5.)),
            ] {
                layer.segments.push(ScreenSegment {
                    start: p.offset(a),
                    end: p.offset(b),
                    color: [0.2, 1.0, 0.55, 1.0],
                    width: 1.5,
                });
            }
            layer.labels.push(ScreenLabel {
                position: p.offset(DraftPoint::new(9., -12.)),
                text: format!("{:?} #{}", snap.kind, snap.entity_id),
                color: [0.2, 1.0, 0.55, 1.0],
                placement: ScreenLabelPlacement::Absolute,
            });
        }
        let old = &self.drafting_ui.upgrade.annotations;
        if old.segments != layer.segments
            || old.labels != layer.labels
            || old.triangles != layer.triangles
        {
            self.drafting_ui.upgrade.annotations = Arc::new(layer);
        }
        Arc::clone(&self.drafting_ui.upgrade.annotations)
    }

    pub(super) fn handle_drafting_upgrade_actions(&mut self, cx: &mut Cx, actions: &Actions) {
        let mut changed = false;
        if self.ui.button(cx, ids!(draft_snap_toggle)).clicked(actions) {
            changed = true;
            self.drafting_ui.upgrade.snap_enabled = !self.drafting_ui.upgrade.snap_enabled;
            self.drafting_ui.upgrade.snap = None;
        }
        if self
            .ui
            .button(cx, ids!(draft_ortho_toggle))
            .clicked(actions)
        {
            changed = true;
            self.drafting_ui.upgrade.ortho_enabled = !self.drafting_ui.upgrade.ortho_enabled;
        }
        if self
            .ui
            .button(cx, ids!(draft_multi_toggle))
            .clicked(actions)
        {
            changed = true;
            self.drafting_ui.upgrade.multi_select = !self.drafting_ui.upgrade.multi_select;
        }
        if let Some((text, _)) = self
            .ui
            .text_input(cx, ids!(draft_snap_tolerance))
            .returned(actions)
        {
            changed = true;
            match text.trim().parse::<f64>() {
                Ok(value) if value.is_finite() && (1.0..=64.0).contains(&value) => {
                    self.drafting_ui.upgrade.tolerance_px = value
                }
                _ => self.drafting_ui.status = "Допуск привязки: от 1 до 64 логических px".into(),
            }
        }
        self.ui.button(cx, ids!(draft_snap_toggle)).set_text(
            cx,
            if self.drafting_ui.upgrade.snap_enabled {
                "Привязки: вкл"
            } else {
                "Привязки: выкл"
            },
        );
        self.ui.button(cx, ids!(draft_ortho_toggle)).set_text(
            cx,
            if self.drafting_ui.upgrade.ortho_enabled {
                "Ortho: вкл"
            } else {
                "Ortho: выкл"
            },
        );
        self.ui.button(cx, ids!(draft_multi_toggle)).set_text(
            cx,
            if self.drafting_ui.upgrade.multi_select {
                "Выбор: набор · цель первой"
            } else {
                "Выбор: один"
            },
        );
        if changed {
            self.refresh_drafting(cx, true);
        }
    }
}

fn operation_command(operation: DraftOperation) -> Result<DraftCommand, String> {
    Ok(match operation {
        DraftOperation::Create {
            drawing_id,
            layer_id,
            geometry,
            style,
        } => DraftCommand::CreateDraftEntity {
            drawing_id,
            layer_id,
            geometry,
            style,
        },
        DraftOperation::Edit {
            drawing_id,
            id,
            geometry,
        } => DraftCommand::UpdateDraftEntity {
            drawing_id,
            entity_id: id,
            geometry,
        },
        DraftOperation::Delete { drawing_id, ids } => DraftCommand::DeleteDraftEntity {
            drawing_id,
            entity_ids: ids,
        },
        DraftOperation::Move {
            drawing_id,
            ids,
            delta,
        } => DraftCommand::MoveDraftEntity {
            drawing_id,
            entity_ids: ids,
            delta,
        },
        _ => return Err("План содержит недопустимую операцию редактирования".into()),
    })
}

fn dimension_anchor(
    snapshot: &DraftSnapshot,
    point: DraftPoint,
    associate: bool,
) -> Result<DimensionAnchor, String> {
    if !associate {
        return Ok(DimensionAnchor::Fixed { point });
    }
    let mut query = SnapQuery::new(point, 1e-8);
    query.modes.midpoint = false;
    query.modes.intersection = false;
    let candidate = drafting_core::snap_point(snapshot, &query).map_err(|e| e.to_string())?;
    if let Some(candidate) = candidate {
        let entity = snapshot
            .entities
            .get(&candidate.entity_id)
            .ok_or("Источник привязки исчез")?;
        let location = match (&entity.geometry, candidate.kind) {
            (Geometry::Line { .. } | Geometry::Arc { .. }, SnapKind::Endpoint) => {
                Some(if candidate.sub_index == 0 {
                    DimensionLocation::Start
                } else {
                    DimensionLocation::End
                })
            }
            // Core intentionally refuses positional polyline-vertex references:
            // a topology edit could silently rebind the same index. Such a
            // snapped point remains an explicitly fixed anchor for now.
            (Geometry::Polyline { .. }, SnapKind::Endpoint) => None,
            (Geometry::Circle { .. } | Geometry::Arc { .. }, SnapKind::Center) => {
                Some(DimensionLocation::Center)
            }
            _ => None,
        };
        if let Some(location) = location {
            return Ok(DimensionAnchor::Entity {
                entity_id: candidate.entity_id,
                location,
            });
        }
    }
    Ok(DimensionAnchor::Fixed { point })
}

fn add_saved_dimension_overlay(
    layer: &mut AnalysisCanvasLayer,
    camera: &Camera2D,
    snapshot: &DraftSnapshot,
    id: ai_revit_core::LinearDimensionId,
    dimension: &LinearDimension,
) {
    match drafting_core::resolve_linear_dimension(snapshot, dimension) {
        Ok(mut resolved) => {
            if matches!(dimension.first, DimensionAnchor::Fixed { .. })
                || matches!(dimension.second, DimensionAnchor::Fixed { .. })
            {
                resolved.label.push_str(" · фикс. точка");
            }
            add_dimension_overlay(layer, camera, &resolved, [1.0, 0.83, 0.35, 1.0]);
        }
        Err(error) => layer.labels.push(ScreenLabel {
            position: DraftPoint::new(14., 20. + layer.labels.len() as f64 * 15.),
            text: format!("Размер #{}: {}", id.get(), error),
            color: [1.0, 0.5, 0.3, 1.0],
            placement: ScreenLabelPlacement::Hud,
        }),
    }
}

fn add_dimension_overlay(
    layer: &mut AnalysisCanvasLayer,
    camera: &Camera2D,
    resolved: &drafting_core::ResolvedLinearDimension,
    color: [f32; 4],
) {
    if !resolved.visible {
        if resolved.value_m.is_none() {
            layer.labels.push(ScreenLabel {
                position: DraftPoint::new(14., 20. + layer.labels.len() as f64 * 15.),
                text: resolved.label.clone(),
                color: [1.0, 0.5, 0.3, 1.0],
                placement: ScreenLabelPlacement::Hud,
            });
        }
        return;
    }
    for [start, end] in &resolved.segments {
        layer.segments.push(ScreenSegment {
            start: camera.world_to_screen(*start),
            end: camera.world_to_screen(*end),
            color,
            width: 1.5,
        });
    }
    let position = resolved
        .label_position
        .map(|point| camera.world_to_screen(point))
        .unwrap_or_else(|| DraftPoint::new(14., 20. + layer.labels.len() as f64 * 15.));
    layer.labels.push(ScreenLabel {
        position,
        text: resolved.label.clone(),
        color,
        placement: if resolved.value_m.is_some() {
            ScreenLabelPlacement::Absolute
        } else {
            ScreenLabelPlacement::Hud
        },
    });
}

#[cfg(test)]
mod upgrade_regressions {
    use super::*;

    fn commit(
        document: &mut Document,
        name: &str,
        commands: Vec<Command>,
    ) -> ai_revit_core::CommitReceipt {
        let mut transaction = document.begin_transaction(name, document.revision());
        for command in commands {
            transaction.push(command);
        }
        document.commit(transaction).unwrap()
    }

    fn fixture(geometry: Geometry) -> (Document, DrawingId, DraftEntityId) {
        let mut document = Document::new("CAD upgrade UI boundary").unwrap();
        let drawing = commit(
            &mut document,
            "drawing",
            vec![Command::Draft(DraftCommand::CreateDrawing {
                name: "Plan".into(),
                plane: DrawingPlane::default(),
            })],
        )
        .created_drawings[0];
        let layer = *document
            .drawing(drawing)
            .unwrap()
            .layers
            .keys()
            .next()
            .unwrap();
        let entity = commit(
            &mut document,
            "geometry",
            vec![Command::Draft(DraftCommand::CreateDraftEntity {
                drawing_id: drawing,
                layer_id: layer,
                geometry,
                style: DraftStyle::default(),
            })],
        )
        .created_draft_entities[0];
        (document, drawing, entity)
    }

    #[test]
    fn copied_plan_maps_to_one_document_history_step_and_roundtrips() {
        let (mut document, drawing, entity) = fixture(Geometry::Line {
            start: DraftPoint::new(0., 0.),
            end: DraftPoint::new(2., 0.),
        });
        let operations = drafting_core::plan_draft_edit(
            &document.snapshot(drawing).unwrap(),
            &[entity],
            DraftEdit::Copy {
                delta: DraftPoint::new(3., 4.),
            },
        )
        .unwrap();
        let commands = operations
            .into_iter()
            .map(operation_command)
            .map(|c| Command::Draft(c.unwrap()))
            .collect();
        let receipt = commit(&mut document, "copy", commands);
        let copied = receipt.created_draft_entities[0];
        let expected = Geometry::Line {
            start: DraftPoint::new(3., 4.),
            end: DraftPoint::new(5., 4.),
        };
        assert_eq!(
            document.draft_entity(drawing, copied).unwrap().geometry,
            expected
        );
        document.undo().unwrap();
        assert!(document.draft_entity(drawing, copied).is_none());
        assert!(document.draft_entity(drawing, entity).is_some());
        document.redo().unwrap();
        let reopened = Document::from_json_str(&document.to_json_string().unwrap()).unwrap();
        assert_eq!(
            reopened.draft_entity(drawing, copied).unwrap().geometry,
            expected
        );
    }

    #[test]
    fn endpoint_dimension_remains_associative_after_reload_and_orphan_is_visible_in_hud() {
        let (mut document, drawing, entity) = fixture(Geometry::Line {
            start: DraftPoint::new(0., 0.),
            end: DraftPoint::new(2., 0.),
        });
        let snapshot = document.snapshot(drawing).unwrap();
        let dimension = LinearDimension {
            first: dimension_anchor(&snapshot, DraftPoint::new(0., 0.), true).unwrap(),
            second: dimension_anchor(&snapshot, DraftPoint::new(2., 0.), true).unwrap(),
            offset_m: 1.,
            precision: 3,
        };
        assert!(
            matches!(dimension.second, DimensionAnchor::Entity { entity_id, location: DimensionLocation::End } if entity_id == entity)
        );
        commit(
            &mut document,
            "dimension",
            vec![Command::Cad(ai_revit_core::CadCommand::CreateDimension {
                name: "Length".into(),
                drawing_id: drawing,
                dimension,
            })],
        );
        let id = *document.linear_dimensions().keys().next().unwrap();
        commit(
            &mut document,
            "lengthen",
            vec![Command::Draft(DraftCommand::UpdateDraftEntity {
                drawing_id: drawing,
                entity_id: entity,
                geometry: Geometry::Line {
                    start: DraftPoint::new(0., 0.),
                    end: DraftPoint::new(5., 0.),
                },
            })],
        );
        let mut reopened = Document::from_json_str(&document.to_json_string().unwrap()).unwrap();
        assert_eq!(
            reopened.resolved_linear_dimension(id).unwrap().value_m,
            Some(5.)
        );
        commit(
            &mut reopened,
            "remove-source",
            vec![Command::Draft(DraftCommand::DeleteDraftEntity {
                drawing_id: drawing,
                entity_ids: vec![entity],
            })],
        );
        let resolved = reopened.resolved_linear_dimension(id).unwrap();
        assert!(resolved.value_m.is_none());
        let mut layer = AnalysisCanvasLayer::default();
        add_dimension_overlay(&mut layer, &Camera2D::default(), &resolved, [1.; 4]);
        assert!(layer.segments.is_empty());
        assert_eq!(layer.labels.len(), 1);
        assert!(matches!(
            layer.labels[0].placement,
            ScreenLabelPlacement::Hud
        ));
    }

    #[test]
    fn positional_polyline_vertex_is_explicitly_fixed_for_persistence() {
        let point = DraftPoint::new(2., 0.);
        let (document, drawing, _) = fixture(Geometry::Polyline {
            vertices: vec![DraftPoint::new(0., 0.), point, DraftPoint::new(2., 2.)]
                .into_iter()
                .map(|point| drafting_core::PolylineVertex::new(point, 0.))
                .collect(),
            closed: false,
        });
        assert_eq!(
            dimension_anchor(&document.snapshot(drawing).unwrap(), point, true).unwrap(),
            DimensionAnchor::Fixed { point }
        );
    }

    #[test]
    fn snaps_off_keeps_exact_endpoint_coordinates_fixed() {
        let point = DraftPoint::new(2., 0.);
        let (document, drawing, _) = fixture(Geometry::Line {
            start: DraftPoint::new(0., 0.),
            end: point,
        });
        assert_eq!(
            dimension_anchor(&document.snapshot(drawing).unwrap(), point, false).unwrap(),
            DimensionAnchor::Fixed { point }
        );
    }

    #[test]
    fn each_dimension_point_retains_association_when_snap_mode_changes() {
        let (document, drawing, _) = fixture(Geometry::Line {
            start: DraftPoint::new(0., 0.),
            end: DraftPoint::new(2., 0.),
        });
        let snapshot = document.snapshot(drawing).unwrap();
        let mut controller = Controller::default();
        let mut capture = DimensionPointCapture::default();
        controller.begin(Tool::LinearDimension);
        controller.click(DraftPoint::new(0., 0.)).unwrap();
        capture
            .capture(&snapshot, &controller.points, true, false)
            .unwrap();
        controller.click(DraftPoint::new(2., 0.)).unwrap();
        capture
            .capture(&snapshot, &controller.points, false, false)
            .unwrap();
        controller.numeric("1").unwrap();
        // Switching back on while placing the offset cannot relink point two.
        capture
            .capture(&snapshot, &controller.points, true, false)
            .unwrap();
        controller.confirm().unwrap();
        assert!(matches!(
            capture.anchors[0],
            Some(DimensionAnchor::Entity { .. })
        ));
        assert_eq!(
            capture.anchors[1],
            Some(DimensionAnchor::Fixed {
                point: DraftPoint::new(2., 0.)
            })
        );
    }

    #[test]
    fn complete_numeric_dimension_recaptures_both_anchors_at_input_time() {
        let (document, drawing, _) = fixture(Geometry::Line {
            start: DraftPoint::new(0., 0.),
            end: DraftPoint::new(2., 0.),
        });
        let snapshot = document.snapshot(drawing).unwrap();
        let mut controller = Controller::default();
        let mut capture = DimensionPointCapture::default();
        controller.begin(Tool::LinearDimension);
        controller.numeric("0 0").unwrap();
        capture
            .capture(&snapshot, &controller.points, false, false)
            .unwrap();
        controller.numeric("0 0 2 0 1").unwrap();
        let Some(EditIntent::LinearDimension { first, second, .. }) = controller.preview_edit()
        else {
            panic!("dimension preview")
        };
        capture
            .capture(&snapshot, &[first, second], true, true)
            .unwrap();
        assert!(capture
            .anchors
            .iter()
            .all(|anchor| matches!(anchor, Some(DimensionAnchor::Entity { .. }))));
    }

    #[test]
    fn dimension_that_becomes_degenerate_reports_its_id_in_hud() {
        let (mut document, drawing, entity) = fixture(Geometry::Line {
            start: DraftPoint::new(0., 0.),
            end: DraftPoint::new(2., 0.),
        });
        let dimension = LinearDimension {
            first: DimensionAnchor::Entity {
                entity_id: entity,
                location: DimensionLocation::Start,
            },
            second: DimensionAnchor::Fixed {
                point: DraftPoint::new(2., 0.),
            },
            offset_m: 1.,
            precision: 3,
        };
        assert!(drafting_core::resolve_linear_dimension(
            &document.snapshot(drawing).unwrap(),
            &dimension
        )
        .is_ok());
        commit(
            &mut document,
            "coincident-anchor",
            vec![Command::Draft(DraftCommand::MoveDraftEntity {
                drawing_id: drawing,
                entity_ids: vec![entity],
                delta: DraftPoint::new(2., 0.),
            })],
        );
        let mut layer = AnalysisCanvasLayer::default();
        add_saved_dimension_overlay(
            &mut layer,
            &Camera2D::default(),
            &document.snapshot(drawing).unwrap(),
            ai_revit_core::LinearDimensionId::new(17),
            &dimension,
        );
        assert!(layer.segments.is_empty());
        assert_eq!(layer.labels.len(), 1);
        assert!(layer.labels[0].text.contains("#17"));
        assert!(layer.labels[0].text.contains("degenerate_dimension"));
        assert!(matches!(
            layer.labels[0].placement,
            ScreenLabelPlacement::Hud
        ));
    }
}
