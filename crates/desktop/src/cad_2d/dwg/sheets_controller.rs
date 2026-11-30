//! DWG-only sheet actions and adapters to the shared drawing-sheet workspace.

use super::*;

fn dwg_presentation_accepts(started: u64, current: u64, nwd_visible: bool) -> bool {
    started == current && !nwd_visible
}

#[cfg(test)]
mod presentation_tests {
    use super::dwg_presentation_accepts;

    #[test]
    fn delayed_dwg_open_and_save_reopen_cannot_claim_nwd_or_returned_workspace() {
        assert!(dwg_presentation_accepts(7, 7, false));
        assert!(!dwg_presentation_accepts(7, 8, true));
        assert!(!dwg_presentation_accepts(7, 9, false));
        assert!(!dwg_presentation_accepts(8, 8, true));
        assert!(dwg_presentation_accepts(9, 9, false));
    }
}

impl App {
    pub(super) fn sheets_print_model_frame(&mut self, cx: &mut Cx) -> Result<(), String> {
        self.sheets_require_editor()?;
        let (binding, drawing_id, import_asset_id) = self.drawing_sheets_ui.frame_import.as_ref()
            .ok_or("Сначала импортируйте выбранную область исходной рамки")?;
        if Some(binding) != self.sheets_binding().as_ref() {
            return Err("Document изменён после импорта. Повторите выбор рамки.".into());
        }
        let (drawing_id, import_asset_id) = (*drawing_id, *import_asset_id);
        let document = self.document.as_ref().ok_or("Нет Document")?;
        let asset = document.drawing(drawing_id).and_then(|d|d.import_sources.get(&import_asset_id))
            .ok_or("Исходная область отсутствует в Document")?;
        let frame: SourceModelFrame = serde_json::from_value(asset.source.report["source_model_frame_v1"].clone())
            .map_err(|_| "Границы исходной рамки не подтверждены")?;
        let [min, max] = frame.bounds_m;
        let span = [max[0]-min[0], max[1]-min[1]];
        if span.iter().any(|n| !n.is_finite() || *n <= 0.0) {
            return Err("Геометрия исходной рамки недопустима".into());
        }
        let orientation = if span[0] >= span[1] {PaperOrientation::Landscape} else {PaperOrientation::Portrait};
        let (paper, scale, confirmed) = if self.drawing_sheets_ui.frame_format_index == 0 {
            let measured = frame.paper_mm.ok_or("Формат штампа и размеры рамки не подтверждены. Выберите формат листа явно.")?;
            let size = [IsoPaperSize::A4,IsoPaperSize::A3,IsoPaperSize::A2,IsoPaperSize::A1,IsoPaperSize::A0]
                .into_iter().find(|size| PaperFormat::Iso{size:*size,orientation}.dimensions_mm()==measured)
                .ok_or("Формат исходного штампа не поддерживается. Выберите формат листа явно.")?;
            (PaperFormat::Iso{size,orientation},frame.scale_denominator.ok_or("Масштаб исходного контура не подтверждён")?,true)
        } else {
            let size = match self.drawing_sheets_ui.frame_format_index {1=>IsoPaperSize::A4,2=>IsoPaperSize::A3,
                3=>IsoPaperSize::A2,4=>IsoPaperSize::A1,_=>IsoPaperSize::A0};
            let paper = PaperFormat::Iso{size,orientation};
            let [width, height] = paper.dimensions_mm();
            (paper, (1000.0*span[0]/width).max(1000.0*span[1]/height), false)
        };
        let [width,height] = paper.dimensions_mm();
        // Reserve half the physical outside contour stroke against paper clipping.
        let outer_path = format!("{}/{}", frame.insert_handle, frame.contour_handle);
        let stroke_mm = frame.lineweights.iter().find(|w|w.source_path==outer_path).map_or(0.25,|w|w.width_mm);
        let reserve = (stroke_mm*0.5 + 1e-4).clamp(0.0, 2.0);
        let scale = scale.max((1000.0*span[0]/(width-2.0*reserve)).max(1000.0*span[1]/(height-2.0*reserve)));
        let number = format!("{:02}", document.sheet_state().sheets.len()+1);
        let name = format!("Рамка DWG {}",frame.insert_handle);
        let base = document.next_sheet_operation_id();
        let saved_view_id = SavedViewId::new(base);
        let sheet_id = SheetId::new(base.checked_add(1).ok_or("ID overflow")?);
        let viewport_id = SheetViewportId::new(base.checked_add(2).ok_or("ID overflow")?);
        let source = ViewSourceRef::DraftImportFrame { drawing_id, import_asset_id };
        let view = SavedView {id:saved_view_id,name:name.clone(),source,revision:0};
        let sheet = Sheet {id:sheet_id,name:name.clone(),paper,template_id:None,
            title_block:TitleBlockFields{sheet_number:number,sheet_title:name.clone(),..Default::default()},
            decoration:SheetDecoration::UseSourceDrawingFrame,revision:0,annotations:Vec::new(),viewports:Vec::new()};
        let viewport=SheetViewport{id:viewport_id,name,caption:String::new(),saved_view_id,
            rect_mm:PaperRect{x_mm:0.0,y_mm:0.0,width_mm:width,height_mm:height},
            model_center_m:SheetPoint::new((min[0]+max[0])*0.5,(min[1]+max[1])*0.5),scale_denominator:scale,
            rotation_rad:0.0,hidden_layer_ids:Vec::new(),scale_locked:true,print_style:black_print_style()};
        self.sheets_commit(cx,vec![SheetCommand::UpsertSavedView{view},SheetCommand::UpsertSheet{sheet},
            SheetCommand::UpsertViewport{sheet_id,viewport}])?;
        self.drawing_sheets_ui.selected_sheet=Some(sheet_id);
        self.drawing_sheets_ui.selected_viewport=Some(viewport_id);
        self.drawing_sheets_set_active(cx,true);
        let qualification = if confirmed {"Формат подтверждён штампом и контуром"} else {"Формат выбран вручную · соответствие исходному штампу не подтверждено"};
        self.sheets_status(cx,format!("{qualification} · {width}×{height} мм · единый масштаб 1:{scale:.6}"));
        Ok(())
    }

    pub(super) fn sheets_dwg_workspace_actions(&mut self, cx: &mut Cx, actions: &Actions) {
        if self.ui.button(cx, ids!(ss_dwg_table_discard)).clicked(actions) {
            if self.drawing_sheets_ui.dwg_frame_save.is_none()
                && self.drawing_sheets_ui.acadsharp_pending.is_none()
                && !self.mss_picker.operation_pending()
                && self.drawing_sheets_ui.mss_dwg_draft.take().is_some()
            {
                self.sheets_refresh_dwg_draft_control(cx);
                self.sheets_status(cx, "Несохранённый черновик таблицы DWG отброшен.");
            }
            return;
        }
        if self.ui.button(cx, ids!(ss_dwg_block_open)).clicked(actions) {
            if let Err(error) = self.sheets_toggle_block_editor(cx) {
                self.sheets_status(cx, error);
            }
            return;
        }
        if let Some(index) = self.ui.drop_down(cx, ids!(ss_dwg_block_role)).selected(actions) {
            self.sheets_select_signature_role(cx, index);
        }
        if let Some(index) = self.ui.drop_down(cx, ids!(ss_dwg_block_surname)).selected(actions) {
            if let Some(editor) = self.drawing_sheets_ui.dwg_block_editor.as_mut() {
                editor.variant = index.checked_sub(1);
            }
            self.sheets_refresh_signature_actions(cx);
        }
        let restore_clicked = self.ui.button(cx, ids!(ss_dwg_block_restore)).clicked(actions);
        if restore_clicked || self.ui.button(cx, ids!(ss_dwg_block_save)).clicked(actions) {
            if let Err(error) = self.sheets_start_signature_save(cx, restore_clicked) {
                self.sheets_status(cx, error);
            }
            return;
        }
        if let Some(index) = self.ui.drop_down(cx, ids!(ss_dwg_frame_target)).selected(actions) {
            let target = if index == 0 { DwgFrameFormat::A3 } else { DwgFrameFormat::A4 };
            self.sheets_set_frame_target(cx, target);
        }
        if self.ui.button(cx, ids!(ss_dwg_frame_save)).clicked(actions) {
            if let Err(error) = self.sheets_start_frame_save(cx) {
                self.sheets_status(cx, error);
            }
            return;
        }
        if let Some(index)=self.ui.drop_down(cx,ids!(ss_dwg_table_selector)).selected(actions) {
            self.drawing_sheets_ui.selected_dwg_table=index;
            self.ui.text_input(cx,ids!(ss_dwg_table_tsv)).set_text(cx,"");
            return;
        }
        if self.ui.button(cx,ids!(ss_dwg_table_copy)).clicked(actions) && !self.mss_dwg_picker() {
            let result=self.drawing_sheets_ui.dwg_tables.get(self.drawing_sheets_ui.selected_dwg_table)
                .ok_or("Сначала откройте пространство DWG с таблицей").and_then(|item| {
                    let cells=item.cells.as_ref().map_err(|code|*code)?;
                    write_table_clipboard(cx,self.ui.text_input(cx,ids!(ss_dwg_table_tsv)),cells)
                        .map(|_|format!("Таблица DWG {} · TSV {}×{}",item.handle,cells.len(),cells[0].len()))
                        .map_err(|_|"Таблица превышает пределы TSV")
                });
            self.sheets_status(cx,result.unwrap_or_else(str::to_owned));
            return;
        }
        if let Some(index)=self.ui.drop_down(cx,ids!(ss_frame_format)).selected(actions) {
            self.drawing_sheets_ui.frame_format_index=index;
        }
        if self.ui.button(cx,ids!(ss_print_model_frame)).clicked(actions) {
            if let Err(error)=self.sheets_print_model_frame(cx) {
                self.ui.label(cx,ids!(ss_frame_status)).set_text(cx,&error);
                self.sheets_status(cx,error);
            }
            return;
        }
        let unit_change = self.ui.drop_down(cx, ids!(ss_dwg_units)).selected(actions);
        if let Some(index) = unit_change {
            self.drawing_sheets_ui.dwg_units_index = index;
        }
        let source_changed = self.ui.text_input(cx, ids!(ss_dwg_source)).changed(actions).is_some();
        if source_changed {
            self.ui.text_input(cx, ids!(ss_acad_space)).set_text(cx, "");
            self.sheets_clear_acadsharp_spaces(cx);
            self.sheets_set_anchor_target(cx, None);
        }
        let changed_path = source_changed || [ids!(ss_dwg_converter), ids!(ss_dwg_output)]
            .into_iter()
            .any(|id| self.ui.text_input(cx, id).changed(actions).is_some());
        if unit_change.is_some() || changed_path {
            self.sheets_invalidate_dwg(cx, "Параметры DWG изменены. Сформируйте новый отчёт.");
            self.sheets_refresh_dwg_preview(cx);
        }
        for action in self.ui.drafting_canvas(cx, ids!(ss_dwg_canvas)).actions(actions) {
            if let CanvasAction::Resize { width, height, .. } = action {
                self.drawing_sheets_ui.dwg_dimensions = [width, height];
                self.drawing_sheets_ui.dwg_render_key = None;
                self.sheets_refresh_dwg_preview(cx);
            }
        }
        self.sheets_dwg_actions(cx, actions);
        self.sheets_acadsharp_actions(cx, actions);
        self.sheets_acadsharp_layout_actions(cx, actions);
    }

    pub(super) fn sheets_dwg_actions(&mut self,cx:&mut Cx,actions:&Actions){
        if self.ui.button(cx,ids!(ss_dwg_detect)).clicked(actions) {
            self.sheets_invalidate_dwg(cx,"Изменена настройка конвертера. Сформируйте новый отчёт.");
            let candidates=cad_interop::discover_converter_candidates();
            if candidates.len()==1 {
                self.ui.text_input(cx,ids!(ss_dwg_converter)).set_text(cx,&candidates[0].to_string_lossy());
                self.sheets_status(cx,"Найден кандидат; версия и совместимость требуют проверки при настройке.");
            } else if candidates.is_empty() {
                self.sheets_status(cx,"В ограниченном поиске конвертер не найден. Укажите полный путь к отдельно установленной программе.");
            } else {
                self.ui.text_input(cx,ids!(ss_dwg_report)).set_text(cx,&format!("Найдено несколько кандидатов. Укажите выбранный путь явно:\n{}",candidates.iter().map(|p|p.to_string_lossy().into_owned()).collect::<Vec<_>>().join("\n")));
            }
            return;
        }
        let source=self.ui.text_input(cx,ids!(ss_dwg_source)).text();
        let converter=self.ui.text_input(cx,ids!(ss_dwg_converter)).text();
        let output=self.ui.text_input(cx,ids!(ss_dwg_output)).text();
        let allow=self.ui.check_box(cx,ids!(ss_dwg_allow_losses)).active(cx);
        let is_import_preview=self.ui.button(cx,ids!(ss_dwg_preview)).clicked(actions);
        let is_export_preview=self.ui.button(cx,ids!(ss_dwg_export_preview)).clicked(actions);
        if is_import_preview||is_export_preview{
            self.sheets_clear_acadsharp_layout(cx);
            self.drawing_sheets_ui.dwg_report_kind=0;
            self.ui.check_box(cx,ids!(ss_dwg_allow_losses)).set_active(cx,false,Animate::No);
        }
        let result=if is_import_preview{
            let unit=match self.drawing_sheets_ui.dwg_units_index{1=>Some("millimetre"),2=>Some("metre"),3=>Some("centimetre"),4=>Some("inch"),5=>Some("foot"),_=>None}.map(str::to_owned);
            self.drawing_sheets_ui.dwg_render_key=None;
            Some(self.cad_dwg_preview(cx,Path::new(&source),Path::new(&converter),unit))
        }else if is_export_preview{Some(self.cad_dwg_export_preview(cx,Path::new(&output),Path::new(&converter)))}
        else if self.ui.button(cx,ids!(ss_dwg_import)).clicked(actions){
            Some(if self.drawing_sheets_ui.dwg_report_kind==1{self.cad_dwg_commit(cx,allow)}else{Err("Сначала покажите отчёт просмотра DWG для импорта".into())})
        }
        else if self.ui.button(cx,ids!(ss_dwg_export)).clicked(actions){
            Some(if self.drawing_sheets_ui.dwg_report_kind==2{self.cad_dwg_export(cx,Path::new(&output),Path::new(&converter),allow)}else{Err("Сначала нажмите «Проверить экспорт DWG» и изучите отчёт".into())})
        }
        else{None};
        if let Some(result)=result{
            match result{
                Ok(value)=>{
                    if is_import_preview{self.drawing_sheets_ui.dwg_report_kind=1}
                    if is_export_preview{self.drawing_sheets_ui.dwg_report_kind=2}
                    self.ui.text_input(cx,ids!(ss_dwg_report)).set_text(cx,&serde_json::to_string_pretty(&value).unwrap_or_else(|e|e.to_string()));
                    self.sheets_status(cx,"Результат DWG операции — в отчёте; область совместимости ограничена");
                }
                Err(error)=>{
                    // An error replaces the reviewed loss report. Require a
                    // fresh report before either modifying operation.
                    self.drawing_sheets_ui.dwg_report_kind=0;
                    self.cad_interop.invalidate();self.drawing_sheets_ui.dwg_render_key=None;
                    self.ui.text_input(cx,ids!(ss_dwg_report)).set_text(cx,&error);self.sheets_status(cx,error)
                }
            }
            self.ui.check_box(cx,ids!(ss_dwg_allow_losses)).set_active(cx,false,Animate::No);
            self.sheets_refresh_dwg_preview(cx);
        }
    }

    pub(super) fn sheets_acadsharp_actions(&mut self, cx: &mut Cx, actions: &Actions) {
        let selected = self.ui.drop_down(cx, ids!(ss_acad_matches)).selected(actions)
            .and_then(|item| item.checked_sub(1))
            .and_then(|item| self.drawing_sheets_ui.acadsharp_matches.get(item))
            .map(|&(space, annotation)| (self.drawing_sheets_ui.acadsharp_index.spaces[space].handle.clone(),
                annotation.map(|index| self.drawing_sheets_ui.acadsharp_index.annotations[index].handle.clone())));
        if let Some((handle, _)) = &selected {
            self.ui.text_input(cx, ids!(ss_acad_space)).set_text(cx, handle);
        }
        if self.ui.text_input(cx, ids!(ss_acad_search)).changed(actions).is_some() {
            self.sheets_refresh_acadsharp_spaces(cx);
        }
        let anchor_changed = self.ui.drop_down(cx, ids!(ss_acad_anchor_display)).selected(actions).is_some()
            || self.ui.drop_down(cx, ids!(ss_acad_anchor_width)).selected(actions).is_some()
            || self.ui.text_input(cx, ids!(ss_acad_anchor_length)).returned(actions).is_some();
        let options_changed = anchor_changed || selected.is_some() || [ids!(ss_acad_space), ids!(ss_acad_units), ids!(ss_acad_model_region), ids!(ss_acad_dynamic_input), ids!(ss_acad_anchor_insert), ids!(ss_acad_anchor_length)]
            .into_iter()
            .any(|id| self.ui.text_input(cx, id).changed(actions).is_some());
        let loss_choice_changed = self.ui.button(cx, ids!(ss_acad_allow_losses)).clicked(actions);
        if loss_choice_changed {
            self.sheets_set_acadsharp_loss_choice(cx, !self.drawing_sheets_ui.acadsharp_allow_losses);
        }
        if options_changed || loss_choice_changed {
            self.sheets_invalidate_acadsharp_request();
            self.sheets_clear_acadsharp_layout(cx);
            self.drawing_sheets_ui.native_anchor.error = None;
            self.ui.label(cx, ids!(ss_acad_anchor_length_readback)).set_text(cx, "");
            self.ui.label(cx, ids!(ss_acad_readback)).set_text(cx, "Параметры изменены. Повторите просмотр DWG/DXF.");
            self.ui.text_input(cx, ids!(ss_acad_report)).set_text(
                cx,
                "Параметры прямого импорта изменены. Просмотрите CAD и сформируйте новый предпросмотр.",
            );
            if let Some((space, Some(entity))) = &selected {
                self.sheets_status(cx, format!("Найдена запись {entity} в пространстве {space}. Откройте предпросмотр для просмотра данных."));
            }
        }

        let preview_clicked = anchor_changed || self.ui.button(cx, ids!(ss_acad_preview)).clicked(actions);
        let import_clicked = self.ui.button(cx, ids!(ss_acad_import)).clicked(actions);
        if self.drawing_sheets_ui.acadsharp_pending.is_some() {
            self.drawing_sheets_ui.anchor_refresh_queued |= anchor_changed;
            return;
        }
        if !preview_clicked && !import_clicked {
            return;
        }
        self.sheets_start_acadsharp(cx, preview_clicked, false);
    }

    pub(super) fn sheets_start_acadsharp(&mut self, cx: &mut Cx, preview_clicked: bool, refresh_spaces: bool) {
        let source = self.ui.text_input(cx, ids!(ss_dwg_source)).text();
        let expected_source = self.drawing_sheets_ui.mss_dwg_source.as_deref()
            .filter(|path| *path == Path::new(&source))
            .and(self.drawing_sheets_ui.mss_dwg_source_sha256.clone());
        let space_handle = self.ui.text_input(cx, ids!(ss_acad_space)).text();
        let units = self.ui.text_input(cx, ids!(ss_acad_units)).text();
        let model_region = match parse_dwg_model_region(&self.ui.text_input(cx, ids!(ss_acad_model_region)).text()) {
            Ok(region) => region,
            Err(error) => {
                self.sheets_acadsharp_error(cx, &error);
                return;
            }
        };
        let unit_override = if units.trim().is_empty() {
            None
        } else {
            match drafting_interop::DxfUnitChoice::parse_name(units.trim()) {
                Ok(choice) => Some(choice.name()),
                Err(error) => {
                    self.sheets_acadsharp_error(cx, &error);
                    return;
                }
            }
        };
        let mut options = json!({
            "space_handle": if space_handle.trim().is_empty() { Value::Null } else { json!(space_handle.trim()) },
            "unit_override": unit_override,
            "accept_critical_losses": self.drawing_sheets_ui.acadsharp_allow_losses,
        });
        if let Some(region) = model_region {
            options["model_region"] = json!(region);
        }
        let dynamic_text = self.ui.text_input(cx, ids!(ss_acad_dynamic_input)).text();
        if !dynamic_text.trim().is_empty() {
            let parts = dynamic_text.splitn(3, ';').map(str::trim).collect::<Vec<_>>();
            let [insert, property, state] = parts.as_slice() else {
                self.sheets_acadsharp_error(cx, "Введите ручку INSERT, ID свойства и название варианта через точку с запятой.");
                return;
            };
            let request = DynamicVisibilityRequest { insert_handle: (*insert).into(), property_id: (*property).into(), state: (*state).into() };
            if let Err(error) = request.validate() {
                self.sheets_acadsharp_error(cx, &error);
                return;
            }
            options["dynamic_visibility"] = json!(request);
        }
        let insert = self.ui.text_input(cx, ids!(ss_acad_anchor_insert)).text();
        let anchor_request = if insert.trim().is_empty() {
            None
        } else {
            if !preview_clicked || model_region.is_none() || space_handle.trim().is_empty() {
                self.sheets_acadsharp_error(cx, "Настройки анкера доступны в предпросмотре области Model Space.");
                return;
            }
            let text = self.ui.text_input(cx, ids!(ss_acad_anchor_length)).text();
            let length = if text.trim().is_empty() {
                None
            } else {
                let Ok(length) = text.trim().replace(',', ".").parse::<f64>() else {
                    self.sheets_acadsharp_error(cx, "Длина анкера должна быть числом в мм.");
                    return;
                };
                Some(length)
            };
            let width = match self.ui.drop_down(cx, ids!(ss_acad_anchor_width)).selected_item() {
                0 => Some(AnchorNominalWidth::M8),
                1 => Some(AnchorNominalWidth::M10),
                2 => Some(AnchorNominalWidth::M12),
                _ => None,
            };
            let (view, mask) = match self.ui.drop_down(cx, ids!(ss_acad_anchor_display)).selected_item() {
                1 => (AnchorView::Side, true),
                2 => (AnchorView::Top, false),
                3 => (AnchorView::Top, true),
                _ => (AnchorView::Side, false),
            };
            Some((insert.trim().to_owned(), view, mask, length, width))
        };
        let native_anchor_job = if let Some(target) = self.drawing_sheets_ui.native_anchor.target.clone() {
            let Some(mut region) = model_region else {
                self.sheets_acadsharp_error(cx, "Укажите область Model Space для детали DWG.");
                return;
            };
            if !preview_clicked || !space_handle.trim().eq_ignore_ascii_case(&target.space_handle) {
                self.sheets_acadsharp_error(cx, "Вернитесь в Model Space детали DWG.");
                return;
            }
            let values = match self.sheets_native_anchor_values(cx) {
                Ok(values) => values,
                Err(error) => {
                    self.drawing_sheets_ui.native_anchor.error = Some(error.clone());
                    self.sheets_acadsharp_error(cx, &error);
                    return;
                }
            };
            if matches!(values.view, cad_interop::acadsharp_anchor::AnchorDwgView::SideOff
                | cad_interop::acadsharp_anchor::AnchorDwgView::SideOn)
            {
                let margin = if target.family.mounting() { 45.0 } else { 16.0 };
                region.max[0] = region.max[0].max(target.origin[0] + values.length_mm + margin);
            }
            options["model_region"] = json!(region);
            self.drawing_sheets_ui.native_anchor.error = None;
            Some((target, values, self.drawing_sheets_ui.native_anchor.completed.clone(), region))
        } else {
            None
        };
        let mut params = json!({"path":source,"options":options});

        let operation = if preview_clicked {
            self.drawing_sheets_ui.acadsharp_preview = None;
            self.sheets_clear_acadsharp_layout(cx);
            if space_handle.trim().is_empty() {
                self.sheets_clear_acadsharp_spaces(cx);
            }
            AcadSharpUiOperation::Preview
        } else if let Some(preview) = self.drawing_sheets_ui.acadsharp_preview.clone() {
            params["preview_token"] = json!(preview.token);
            params["expected_revision"] = json!(preview.expected_revision);
            params["command_id"] = json!(preview.command_id);
            AcadSharpUiOperation::Import
        } else {
            self.sheets_acadsharp_error(cx, "Сначала выберите пространство и сформируйте прямой CAD-предпросмотр.");
            return;
        };
        let Some(binding) = self.sheets_binding() else {
            self.sheets_acadsharp_error(cx, "Документ не открыт.");
            return;
        };
        let (sender, result) = sync_channel(1);
        let background_params = params.clone();
        let is_native_anchor = native_anchor_job.is_some();
        let started = std::thread::Builder::new().name("acadsharp-ui-read".into()).spawn(move || {
            let read = App::drawing_acadsharp_ui_read(&background_params).and_then(|source| {
                if expected_source.as_ref().is_some_and(|hash| *hash != source.drawing.source_sha256) {
                    return Err("Исходный DWG изменился. Откройте файл заново.".into());
                }
                let handle = background_params["options"]["space_handle"].as_str();
                let mut anchor_size = None;
                let mut native_anchor_result = None;
                let layout = if let Some((target, values, prior, region)) = native_anchor_job {
                    let path = background_params["path"].as_str().ok_or("Исходный путь DWG отсутствует.")?;
                    let (layout, completed) = native_anchor::compose(Path::new(path), &source.drawing, target, values, prior, region)?;
                    native_anchor_result = Some((values, completed));
                    Some(Ok(layout?))
                } else if matches!(operation, AcadSharpUiOperation::Preview) {
                    let mut edited = DynamicVisibilityRequest::optional(&background_params["options"])?
                        .map(|request| {
                            let handle = handle.ok_or("Выберите исходное пространство DWG для изменения видимости блока")?;
                            let mut drawing = source.drawing.clone();
                            edit_visibility(&mut drawing, handle, &request)?;
                            Ok::<_, String>(drawing)
                        }).transpose()?;
                    if let Some((insert, view, mask, length, width)) = anchor_request {
                        let handle = handle.ok_or("Выберите Model Space для настройки анкера.")?;
                        let drawing = edited.get_or_insert_with(|| source.drawing.clone());
                        anchor_size = Some(edit_anchor_options_preview(drawing, handle, &insert, view, mask, length, width)?);
                    }
                    let drawing = edited.as_ref().unwrap_or(&source.drawing);
                    handle.and_then(|handle| drawing.spaces.iter().find(|space| {
                        space.handle.eq_ignore_ascii_case(handle)
                    })).and_then(|space| match space.kind {
                        CadSpaceKind::Layout => Some(compose_layout_viewports(drawing, &space.handle).map(|mut composition| {
                            if let Some(path) = background_params["path"].as_str() {
                                crate::cad_2d::dwg::dwg_raster_preview::load_linked_paper_images(std::path::Path::new(path), &mut composition);
                            }
                            composition
                        })),
                        CadSpaceKind::Model => model_region.map(|region| compose_model_region_preview(drawing, region)),
                        CadSpaceKind::Block => None,
                    })
                } else {
                    None
                };
                let search = (handle.is_none() || refresh_spaces).then(|| AcadSharpSearchIndex::from_drawing(&source.drawing));
                let anchor_target = search.as_ref().and_then(|_| anchor_control_target(&source.drawing));
                let native_anchor_target = search.as_ref().and_then(|_| anchor_edit_target(&source.drawing));
                let tables=handle.and_then(|handle|source.drawing.spaces.iter().find(|s|s.handle.eq_ignore_ascii_case(handle)))
                    .filter(|_|matches!(operation,AcadSharpUiOperation::Preview)).map(|space|space.entities.iter()
                    .filter(|item|matches!(item.kind.as_str(),"ACAD_TABLE"|"TABLE")).take(64).map(|item|DwgTableClipboard{
                        handle:item.handle.clone(),
                        cells:parse_table(item.geometry.as_ref().unwrap_or(&Value::Null)).and_then(|table|table.plain_cells()),
                    }).collect()).unwrap_or_default();
                Ok(AcadSharpUiRead {
                    source, layout, anchor_size, anchor_target, native_anchor_target,
                    native_anchor_result, search, tables,
                })
            });
            if sender.send(read).is_ok() {
                SignalToUI::set_ui_signal();
            }
        });
        if let Err(error) = started {
            self.sheets_acadsharp_error(cx, &format!("Не удалось начать чтение DWG/DXF. {error}"));
            return;
        }
        self.drawing_sheets_ui.acadsharp_pending = Some(AcadSharpUiPending {
            open_source: None,
            operation,
            parameters: params,
            binding,
            drawing_id: self.drafting_current_drawing_id(),
            generation: self.drawing_sheets_ui.acadsharp_generation,
            native_anchor: is_native_anchor,
            result,
        });
        self.sheets_refresh_dwg_draft_control(cx);
        self.sheets_acadsharp_enable_requests(cx, false);
        self.ui.label(cx, ids!(ss_acad_readback)).set_text(cx,
            if is_native_anchor { "Проверка параметров анкера в DWG…" } else { "Чтение исходного файла DWG/DXF…" });
    }

    pub(super) fn sheets_poll_acadsharp(&mut self, cx: &mut Cx) {
        let Some(pending) = &self.drawing_sheets_ui.acadsharp_pending else {
            return;
        };
        let read = match pending.result.try_recv() {
            Ok(read) => read,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err("Фоновое чтение DWG/DXF завершилось без результата.".into()),
        };
        let Some(pending) = self.drawing_sheets_ui.acadsharp_pending.take() else {
            return;
        };
        self.sheets_refresh_dwg_draft_control(cx);
        self.sheets_acadsharp_enable_requests(cx, true);
        let refresh_anchor = std::mem::take(&mut self.drawing_sheets_ui.anchor_refresh_queued);
        let nwd_visible = self.nwd_preview_is_visible();
        let same_drawing = !nwd_visible
            && (self.drawing_sheets_ui.dwg_active || pending.open_source.is_some())
            && self.sheets_binding().as_ref() == Some(&pending.binding)
            && self.drafting_current_drawing_id() == pending.drawing_id;
        if !same_drawing || !dwg_presentation_accepts(
            pending.generation, self.drawing_sheets_ui.acadsharp_generation, nwd_visible,
        ) {
            if let Some((_, report_picker)) = pending.open_source {
                if report_picker { self.mss_picker.complete_dwg_open(false); }
                self.set_status(cx, "Контекст изменился. Повторите открытие DWG.");
                return;
            }
            if same_drawing && refresh_anchor {
                self.sheets_start_acadsharp(cx, true, false);
                return;
            }
            if self.drawing_sheets_ui.dwg_active {
                self.ui.label(cx, ids!(ss_acad_readback)).set_text(cx, "Контекст изменился. Повторите просмотр исходного файла.");
            }
            return;
        }
        let result = read.and_then(|AcadSharpUiRead {
            source, layout, anchor_size, anchor_target, native_anchor_target,
            native_anchor_result, search, tables,
        }| {
            let source_hash = source.drawing.source_sha256.clone();
            if pending.open_source.is_some() {
                let ui = &self.drawing_sheets_ui;
                let draft = ui.mss_dwg_draft.as_ref().or_else(|| ui.mss_dwg_grid.as_ref().filter(|grid| grid.edited()));
                if draft.is_some_and(|draft| draft.sheet.sha256 != source_hash) {
                    return Err("Исходный DWG черновика изменился. Сверьте исходный файл или отбросьте черновик.".into());
                }
            }
            let result = self.drawing_acadsharp_ui_request(cx, pending.operation.method(), &pending.parameters, source)?;
            if let Some((path, report_picker)) = &pending.open_source {
                self.sheets_activate_mss_dwg(cx, path, source_hash);
                if *report_picker { self.mss_picker.complete_dwg_open(true); }
            }
            if let Some(search) = search {
                self.drawing_sheets_ui.acadsharp_index = search;
                self.sheets_refresh_acadsharp_spaces(cx);
            }
            Ok((result, layout, anchor_size, anchor_target, native_anchor_target, native_anchor_result, tables))
        });
        match result {
            Ok((value, layout, anchor_size, anchor_target, native_anchor_target, native_anchor_result, tables)) => {
                let preview = &value["preview"];
                let frame = layout.as_ref().filter(|_| anchor_size.is_none() && native_anchor_result.is_none()).and_then(|item| item.as_ref().ok())
                    .and_then(|layout| frame_for_preview(&pending.parameters, preview, layout));
                let dynamic_text = if let (Some(id), Some(state)) = (preview["dynamic_visibility_edit"]["insert_handle"].as_str(),
                    preview["dynamic_visibility_edit"]["state"].as_str()) {
                    format!("Блок {id} · видимость: {state}")
                } else if let Some(first) = preview["dynamic_insert_properties"].as_array().and_then(|items| items.first()) {
                    let mut fields = Vec::new();
                    if let Some(labels) = first["labels"].as_object() {
                        for (id, label) in labels.iter().filter(|(_, label)| label.as_str().is_some_and(|name| {
                            let name=name.to_lowercase();
                            name.contains("видимость") || name.contains("visibility")
                        })).take(2) {
                            if let Some(state) = first["properties"][id].as_str() {
                                fields.push(format!("{id} {} = {state}", label.as_str().unwrap_or_default()));
                            }
                        }
                    }
                    if fields.is_empty() { String::new() } else {
                        format!("INSERT {} · {}", first["insert_handle"].as_str().unwrap_or_default(), fields.join(" · "))
                    }
                } else { String::new() };
                self.ui.label(cx, ids!(ss_acad_dynamic_readback)).set_text(cx, &dynamic_text);
                self.sheets_acadsharp_apply(cx, pending.operation, Ok(value));
                let size_readback = if let Some((values, edit)) = native_anchor_result {
                    self.drawing_sheets_ui.acadsharp_preview = None;
                    self.ui.button(cx, ids!(ss_acad_import)).set_enabled(cx, false);
                    let status = if edit.is_some() { "Копия DWG готова к Save As" } else { "Сохранено в открытом DWG" };
                    self.drawing_sheets_ui.native_anchor.completed = edit;
                    format!("{} мм · М{} · {} · {status}", values.length_mm, values.width_mm, values.view.label())
                } else if let Some(size) = anchor_size {
                    self.drawing_sheets_ui.acadsharp_preview = None;
                    self.ui.button(cx, ids!(ss_acad_import)).set_enabled(cx, false);
                    let view = if size.is_top { "сверху" } else { "сбоку" };
                    let mask = if size.masked { "маска вкл." } else { "маска выкл." };
                    let insert = self.ui.text_input(cx, ids!(ss_acad_anchor_insert)).text();
                    format!("Анкер {insert} · {} мм · М{} · {} · {} · предпросмотр", size.length_mm, size.width_mm, view, mask)
                } else { String::new() };
                self.ui.label(cx, ids!(ss_acad_anchor_length_readback)).set_text(cx, &size_readback);
                match layout {
                    Some(Ok(layout)) => self.sheets_show_acadsharp_layout(cx, layout),
                    Some(Err(error)) => self.sheets_status(cx, format!("Предпросмотр DWG недоступен: {error}")),
                    None => {}
                }
                self.sheets_set_dwg_tables(cx,tables);
                self.sheets_set_frame_editor(cx, frame);
                self.sheets_bind_mss_dwg_grid(cx);
                if let Some(target) = native_anchor_target {
                    self.sheets_set_native_anchor_target(cx, target);
                    self.sheets_start_acadsharp(cx, true, false);
                } else if let Some(target) = anchor_target {
                    self.sheets_set_anchor_target(cx, Some(target));
                    self.sheets_start_acadsharp(cx, true, false);
                }
            }
            Err(error) => {
                if let Some((_, report_picker)) = pending.open_source {
                    if report_picker { self.mss_picker.complete_dwg_open(false); }
                    self.set_status(cx, &format!("DWG не открыт: {error}"));
                    return;
                }
                if pending.native_anchor {
                    self.drawing_sheets_ui.native_anchor.error = Some(error.clone());
                    self.ui.label(cx, ids!(ss_acad_anchor_length_readback)).set_text(cx, &error);
                }
                self.sheets_acadsharp_apply(cx, pending.operation, Err(error));
            }
        }
    }

    pub(super) fn sheets_set_anchor_target(&mut self, cx: &mut Cx, target: Option<AnchorControlTarget>) {
        self.drawing_sheets_ui.native_anchor = native_anchor::NativeAnchorUi::default();
        let show = target.is_some();
        self.ui.widget(cx, ids!(ss_acad_anchor_panel)).set_visible(cx, show);
        self.ui.label(cx, ids!(ss_acad_anchor_axial_label)).set_text(cx, "Длина, мм");
        self.ui.label(cx, ids!(ss_acad_anchor_width_label)).set_text(cx, "Ширина");
        self.ui.drop_down(cx, ids!(ss_acad_anchor_width)).set_labels(cx,
            cad_interop::acadsharp_anchor::FastenerDwgFamily::Anchor.width_choices().iter()
                .map(|width| format!("М{width}")).collect());
        self.ui.drop_down(cx, ids!(ss_acad_anchor_display)).set_labels(cx,
            cad_interop::acadsharp_anchor::FastenerDwgFamily::Anchor.view_choices().iter()
                .map(|view| view.label().to_owned()).collect());
        self.ui.widget(cx, ids!(ss_acad_dynamic_input)).set_visible(cx, !show);
        self.ui.widget(cx, ids!(ss_acad_dynamic_readback)).set_visible(cx, !show);
        self.ui.text_input(cx, ids!(ss_acad_anchor_length)).set_text(cx, "");
        self.ui.drop_down(cx, ids!(ss_acad_anchor_width)).set_selected_item(cx, 0);
        self.ui.drop_down(cx, ids!(ss_acad_anchor_display)).set_selected_item(cx, 0);
        self.ui.label(cx, ids!(ss_acad_anchor_length_readback)).set_text(cx, "");
        self.drawing_sheets_ui.anchor_refresh_queued = false;
        if let Some(target) = target {
            let [x, y] = target.origin_xy;
            self.ui.text_input(cx, ids!(ss_acad_anchor_length)).set_text(cx, &target.nominal_length_mm.to_string());
            let width_index = match target.nominal_width {
                AnchorNominalWidth::M8 => 0,
                AnchorNominalWidth::M10 => 1,
                AnchorNominalWidth::M12 => 2,
            };
            self.ui.drop_down(cx, ids!(ss_acad_anchor_width)).set_selected_item(cx, width_index);
            self.ui.text_input(cx, ids!(ss_acad_anchor_insert)).set_text(cx, &target.insert_handle);
            self.ui.text_input(cx, ids!(ss_acad_space)).set_text(cx, &target.space_handle);
            self.ui.text_input(cx, ids!(ss_acad_model_region)).set_text(cx,
                &format!("{};{};{};{}", x - 16.0, y - 22.0, x + 128.0, y + 22.0));
            self.ui.text_input(cx, ids!(ss_acad_dynamic_input)).set_text(cx, "");
        } else {
            self.ui.text_input(cx, ids!(ss_acad_anchor_insert)).set_text(cx, "");
        }
    }

    pub(super) fn sheets_acadsharp_apply(&mut self, cx: &mut Cx, operation: AcadSharpUiOperation, result: Result<Value, String>) {
        match result {
            Ok(value) => {
                if matches!(operation, AcadSharpUiOperation::Preview) {
                    let token = value
                        .get("preview_token")
                        .and_then(Value::as_str)
                        .map(str::to_owned);
                    let expected_revision = value
                        .get("expected_revision")
                        .and_then(Value::as_u64);
                    self.drawing_sheets_ui.acadsharp_preview = token
                        .zip(expected_revision)
                        .map(|(token, expected_revision)| AcadSharpUiPreview {
                            token,
                            expected_revision,
                            command_id: acadsharp_command_id(),
                        });
                    self.ui.button(cx, ids!(ss_acad_import))
                        .set_enabled(cx, self.drawing_sheets_ui.acadsharp_preview.is_some());
                }
                if matches!(operation, AcadSharpUiOperation::Import) && value.get("committed").and_then(Value::as_bool) == Some(true) {
                    self.sheets_invalidate_dwg(cx, "Чертёж изменён после импорта.");
                    self.sheets_reload(cx);
                    self.sheets_refresh_acadsharp_drawing(cx);
                    self.drawing_sheets_ui.cad_binding = self
                        .sheets_binding()
                        .map(|binding| (binding, self.drafting_current_drawing_id()));
                    self.drawing_sheets_ui.frame_import = self.sheets_binding().and_then(|binding| {
                        let drawing_id=self.drafting_current_drawing_id()?;
                        let drawing=self.document.as_ref()?.drawing(drawing_id)?;
                        let sha=value["source"]["file_sha256"].as_str()?;
                        let selected=&value["source"]["options"]["model_region"];
                        let (id, asset)=drawing.import_sources.iter().rev().find(|(_,asset)| {
                            asset.source.sha256.eq_ignore_ascii_case(sha)
                                && &asset.source.report["model_region"]==selected
                                && asset.source.report["source_model_frame_v1"].is_object()
                        })?;
                        let label=asset.source.report["source_model_frame_v1"]["format_text"].as_str().unwrap_or("?");
                        self.ui.label(cx,ids!(ss_frame_status)).set_text(cx,&format!("Обозначение формата DWG · {label}"));
                        Some((binding,drawing_id,*id))
                    });
                    self.drawing_sheets_ui.frame_format_index=0;
                    self.ui.drop_down(cx,ids!(ss_frame_format)).set_selected_item(cx,0);
                    self.drawing_sheets_apply_visibility(cx);
                }
                self.ui.label(cx, ids!(ss_acad_readback)).set_text(cx, &acadsharp_readback(&value));
                self.ui.text_input(cx, ids!(ss_acad_report)).set_text(
                    cx,
                    &serde_json::to_string_pretty(&value).unwrap_or_else(|error| error.to_string()),
                );
                self.sheets_status(cx, if matches!(operation, AcadSharpUiOperation::Import) {
                    "Прямой импорт записан в текущий Document; результат и потери показаны в отчёте"
                } else {
                    "Прямой CAD-предпросмотр сформирован без изменения Document"
                });
            }
            Err(error) => {
                self.sheets_acadsharp_error(cx, &error);
            }
        }
    }

    pub(super) fn sheets_acadsharp_enable_requests(&self, cx: &mut Cx, enabled: bool) {
        self.ui.button(cx, ids!(ss_acad_preview)).set_enabled(cx, enabled);
        self.ui.button(cx, ids!(ss_acad_import))
            .set_enabled(cx, enabled && self.drawing_sheets_ui.acadsharp_preview.is_some());
    }

    pub(super) fn sheets_set_frame_editor(&mut self, cx: &mut Cx, frame: Option<FrameSheet>) {
        let editor = frame.as_ref().and_then(|sheet| {
            sheet.format.alternate().map(|(target, index)| (sheet.format.name(), target, index))
        });
        self.ui.widget(cx, ids!(ss_dwg_format_panel)).set_visible(cx, editor.is_some());
        self.drawing_sheets_ui.dwg_frame = frame;
        let Some((format, target, index)) = editor else {
            self.drawing_sheets_ui.dwg_frame_target = None;
            self.drawing_sheets_ui.dwg_block_editor = None;
            self.ui.widget(cx, ids!(ss_dwg_block_panel)).set_visible(cx, false);
            return;
        };
        self.ui.label(cx, ids!(ss_dwg_frame_current)).set_text(cx, &format!("Формат рамки {format}"));
        self.ui.drop_down(cx, ids!(ss_dwg_frame_target)).set_selected_item(cx, index);
        self.sheets_set_frame_target(cx, target);
    }

    pub(super) fn sheets_set_frame_target(&mut self, cx: &mut Cx, target: DwgFrameFormat) {
        let Some(frame) = &self.drawing_sheets_ui.dwg_frame else { return };
        if frame.format.alternate().is_none() || target.alternate().is_none() { return; }
        self.drawing_sheets_ui.dwg_frame_target = Some(target);
        let stem = Path::new(&frame.source).file_stem().and_then(|name| name.to_str()).unwrap_or("Лист");
        self.ui.text_input(cx, ids!(ss_dwg_frame_output)).set_text(cx, &format!("{stem}-{}.dwg", target.name()));
        self.ui.button(cx, ids!(ss_dwg_frame_save)).set_enabled(cx,
            target != frame.format && self.drawing_sheets_ui.dwg_frame_save.is_none());
    }

    pub(super) fn sheets_start_frame_save(&mut self, cx: &mut Cx) -> Result<(), String> {
        let sheet = self.drawing_sheets_ui.dwg_frame.clone().ok_or("Откройте поддерживаемый макет DWG с динамической рамкой.")?;
        let format = self.drawing_sheets_ui.dwg_frame_target.ok_or("Выберите формат рамки.")?;
        let output = PathBuf::from(self.ui.text_input(cx, ids!(ss_dwg_frame_output)).text().trim());
        self.sheets_begin_dwg_save(cx, sheet.space_handle.clone(), DwgSaveKind::Sheet, format!("с форматом {}", format.name()),
            move || dwg_frame_format::save_as(sheet, format, output))
    }

    pub(super) fn sheets_begin_dwg_save<T: Into<DwgSavedCopy>>(
        &mut self, cx: &mut Cx, space_handle: String, kind: DwgSaveKind, description: String,
        save: impl FnOnce() -> Result<T, String> + Send + 'static,
    ) -> Result<(), String> {
        if self.nwd_preview_is_visible() || self.drawing_sheets_ui.dwg_frame_save.is_some()
            || self.drawing_sheets_ui.acadsharp_pending.is_some()
        {
            return Err("Дождитесь окончания записи или чтения DWG.".into());
        }
        let (sender, result) = sync_channel(1);
        std::thread::Builder::new().name("dwg-frame-save".into()).spawn(move || {
            if sender.send(save().map(Into::into)).is_ok() {
                SignalToUI::set_ui_signal();
            }
        }).map_err(|error| error.to_string())?;
        self.sheets_status(cx, format!("Запись копии DWG {description}…"));
        self.drawing_sheets_ui.dwg_frame_save = Some(DwgFrameSave {
            generation: self.drawing_sheets_ui.acadsharp_generation,
            table_stamp: (kind == DwgSaveKind::Table).then(|| self.drawing_sheets_ui.mss_dwg_grid
                .as_ref().map(|grid| (grid.epoch, grid.revision))).flatten(),
            space_handle, kind, description, result,
        });
        self.sheets_refresh_dwg_draft_control(cx);
        self.ui.button(cx, ids!(ss_dwg_frame_save)).set_enabled(cx, false);
        self.sheets_acadsharp_enable_requests(cx, false);
        self.sheets_refresh_signature_actions(cx);
        Ok(())
    }

    pub(super) fn sheets_poll_frame_save(&mut self, cx: &mut Cx) {
        let Some(pending) = &self.drawing_sheets_ui.dwg_frame_save else { return };
        let saved = match pending.result.try_recv() {
            Ok(saved) => saved,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err("Запись формата DWG завершилась без результата.".into()),
        };
        let pending = self.drawing_sheets_ui.dwg_frame_save.take().unwrap();
        self.sheets_acadsharp_enable_requests(cx, true);
        let format_ready = self.drawing_sheets_ui.dwg_frame.as_ref().is_some_and(|sheet| {
            self.drawing_sheets_ui.dwg_frame_target.is_some_and(|target| target != sheet.format)
        });
        self.ui.button(cx, ids!(ss_dwg_frame_save)).set_enabled(cx, format_ready);
        self.sheets_refresh_signature_actions(cx);
        let anchor_save = pending.kind == DwgSaveKind::Fastener;
        let table_save = pending.kind == DwgSaveKind::Table;
        let DwgSavedCopy { path, sha256 } = match saved {
            Ok(copy) => copy,
            Err(error) => {
                self.sheets_status(cx, error);
                if anchor_save || table_save {
                    self.mss_picker.complete_dwg_save(false);
                }
                self.sheets_refresh_dwg_draft_control(cx);
                return;
            }
        };
        self.sheets_status(cx, format!("Копия DWG {} сохранена. {}", pending.description, path.display()));
        if anchor_save || table_save {
            self.mss_picker.complete_dwg_save(true);
        }
        if let Some(stamp) = pending.table_stamp {
            let saved_grid = |grid: &crate::cad_2d::dwg::mss_dwg_grid::DwgGrid| (grid.epoch, grid.revision) == stamp;
            let ui = &mut self.drawing_sheets_ui;
            if ui.mss_dwg_grid.as_ref().is_some_and(saved_grid) { ui.mss_dwg_grid = None; }
            if ui.mss_dwg_draft.as_ref().is_some_and(saved_grid) { ui.mss_dwg_draft = None; }
        }
        self.sheets_refresh_dwg_draft_control(cx);
        if self.drawing_sheets_ui.dwg_active && dwg_presentation_accepts(
            pending.generation, self.drawing_sheets_ui.acadsharp_generation, self.nwd_preview_is_visible(),
        ) {
            if anchor_save {
                let opened = crate::file_guard::FilePolicy::from_environment()
                    .and_then(|policy| policy.read(&path, cad_interop::acadsharp::MAX_CAD_SOURCE_BYTES as u64))
                    .and_then(|(path, bytes)| self.sheets_open_mss_dwg(cx, path, bytes, false));
                if let Err(error) = opened {
                    self.sheets_status(cx, format!("Копия DWG сохранена. Повторное открытие: {error}"));
                }
                return;
            }
            if table_save {
                self.drawing_sheets_ui.mss_dwg_source = Some(path.clone());
                self.drawing_sheets_ui.mss_dwg_source_sha256 = sha256;
            }
            self.ui.text_input(cx, ids!(ss_dwg_source)).set_text(cx, &path.to_string_lossy());
            self.ui.text_input(cx, ids!(ss_acad_space)).set_text(cx, &pending.space_handle);
            self.sheets_clear_acadsharp_spaces(cx);
            self.sheets_start_acadsharp(cx, true, true);
        }
    }

    pub(super) fn sheets_toggle_block_editor(&mut self, cx: &mut Cx) -> Result<(), String> {
        if self.drawing_sheets_ui.dwg_block_editor.take().is_some() {
            self.ui.widget(cx, ids!(ss_dwg_block_panel)).set_visible(cx, false);
            return Ok(());
        }
        let sheet = self.drawing_sheets_ui.dwg_frame.clone().ok_or("Откройте макет с динамической рамкой.")?;
        let name = Path::new(&sheet.source).file_stem().and_then(|stem| stem.to_str()).unwrap_or("Лист");
        self.ui.text_input(cx, ids!(ss_dwg_block_output)).set_text(cx, &format!("{name}-подписи.dwg"));
        let (sender, pending) = sync_channel(1);
        std::thread::Builder::new().name("dwg-signature-list".into()).spawn(move || {
            if sender.send(dwg_frame_format::signature_slots(sheet)).is_ok() {
                SignalToUI::set_ui_signal();
            }
        }).map_err(|error| error.to_string())?;
        self.drawing_sheets_ui.dwg_block_editor = Some(DwgBlockEditor {
            generation: self.drawing_sheets_ui.acadsharp_generation, pending: Some(pending), ..DwgBlockEditor::default()
        });
        self.ui.widget(cx, ids!(ss_dwg_block_panel)).set_visible(cx, true);
        self.ui.drop_down(cx, ids!(ss_dwg_block_role)).set_labels(cx, vec!["Строка штампа".into()]);
        self.ui.drop_down(cx, ids!(ss_dwg_block_surname)).set_labels(cx, vec!["Фамилия".into()]);
        self.ui.label(cx, ids!(ss_dwg_block_state)).set_text(cx, "Чтение строк и подложек штампа…");
        self.sheets_refresh_signature_actions(cx);
        Ok(())
    }

    pub(super) fn sheets_poll_signature_slots(&mut self, cx: &mut Cx) {
        let Some(editor) = self.drawing_sheets_ui.dwg_block_editor.as_mut() else { return };
        let Some(pending) = &editor.pending else { return };
        let result = match pending.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err("Чтение списка подписей завершилось без результата.".into()),
        };
        editor.pending = None;
        if editor.generation != self.drawing_sheets_ui.acadsharp_generation { return; }
        match result {
            Ok(slots) => {
                let roles = slots.iter().map(|slot| slot.label.clone()).collect();
                editor.slots = slots;
                let role = self.ui.drop_down(cx, ids!(ss_dwg_block_role));
                role.set_labels(cx, roles);
                role.set_selected_item(cx, 0);
                self.sheets_select_signature_role(cx, 0);
            }
            Err(error) => self.ui.label(cx, ids!(ss_dwg_block_state)).set_text(cx, &error),
        }
    }

    pub(super) fn sheets_select_signature_role(&mut self, cx: &mut Cx, index: usize) {
        let Some(editor) = self.drawing_sheets_ui.dwg_block_editor.as_mut() else { return };
        let Some(slot) = editor.slots.get(index) else { return };
        editor.role = index;
        editor.variant = None;
        let labels = std::iter::once("Выберите фамилию".to_owned()).chain(slot.variants.iter().map(|item| {
            match (item.surname.is_empty(), item.signature_available) {
                (true, _) => "Очистить строку".to_owned(),
                (false, true) => item.surname.clone(),
                (false, false) => format!("{} · подпись отсутствует", item.surname),
            }
        })).collect();
        let dropdown = self.ui.drop_down(cx, ids!(ss_dwg_block_surname));
        dropdown.set_labels(cx, labels);
        dropdown.set_selected_item(cx, 0);
        let current = if slot.surname.is_empty() { "пусто" } else { &slot.surname };
        self.ui.label(cx, ids!(ss_dwg_block_state)).set_text(cx, &format!("{} · сохранено {current}", slot.label));
        self.sheets_refresh_signature_actions(cx);
    }

    pub(super) fn sheets_refresh_signature_actions(&self, cx: &mut Cx) {
        let idle = self.drawing_sheets_ui.dwg_frame_save.is_none() && self.drawing_sheets_ui.acadsharp_pending.is_none();
        let slot = self.drawing_sheets_ui.dwg_block_editor.as_ref()
            .and_then(|editor| editor.slots.get(editor.role).map(|slot| (editor, slot)));
        self.ui.button(cx, ids!(ss_dwg_block_restore)).set_enabled(cx, idle && slot.is_some());
        let available = slot.and_then(|(editor, slot)| editor.variant.and_then(|index| slot.variants.get(index)))
            .is_some_and(|variant| variant.signature_available || variant.surname.is_empty());
        self.ui.button(cx, ids!(ss_dwg_block_save)).set_enabled(cx, idle && available);
    }

    pub(super) fn sheets_start_signature_save(&mut self, cx: &mut Cx, restore: bool) -> Result<(), String> {
        let sheet = self.drawing_sheets_ui.dwg_frame.clone().ok_or("Откройте макет с динамической рамкой.")?;
        let output = PathBuf::from(self.ui.text_input(cx, ids!(ss_dwg_block_output)).text().trim());
        let selection = if restore {
            None
        } else {
            let editor = self.drawing_sheets_ui.dwg_block_editor.as_ref().ok_or("Откройте редактор блока.")?;
            let slot = editor.slots.get(editor.role).ok_or("Выберите строку штампа.")?;
            let variant = editor.variant.and_then(|index| slot.variants.get(index)).ok_or("Выберите фамилию.")?;
            if !variant.signature_available && !variant.surname.is_empty() {
                return Err("Для выбранной фамилии отсутствует чертёж подписи.".into());
            }
            Some((slot.id.clone(), variant.surname.clone()))
        };
        self.sheets_begin_dwg_save(cx, sheet.space_handle.clone(), DwgSaveKind::Sheet, "с подписями".into(), move || {
            match selection {
                Some((slot, surname)) => dwg_frame_format::save_signature(sheet, slot, surname, output),
                None => dwg_frame_format::restore_signatures(sheet, output),
            }
        })
    }

    pub(super) fn sheets_clear_acadsharp_layout(&mut self, cx: &mut Cx) {
        self.sheets_detach_mss_dwg_grid(cx);
        self.sheets_set_dwg_tables(cx,Vec::new());
        self.sheets_set_frame_editor(cx, None);
        if self.drawing_sheets_ui.acadsharp_layout.take().is_some() {
            self.drawing_sheets_apply_visibility(cx);
        }
    }

    fn sheets_refresh_dwg_draft_control(&self, cx: &mut Cx) {
        let ui = &self.drawing_sheets_ui;
        self.ui.widget(cx, ids!(ss_dwg_table_discard)).set_visible(cx, ui.mss_dwg_draft.is_some());
        self.ui.button(cx, ids!(ss_dwg_table_discard))
            .set_enabled(cx, ui.dwg_frame_save.is_none() && ui.acadsharp_pending.is_none());
    }

    pub(super) fn sheets_detach_mss_dwg_grid(&mut self, cx: &mut Cx) {
        let ui = &mut self.drawing_sheets_ui;
        if let Some(grid) = ui.mss_dwg_grid.take().filter(|grid| grid.edited()) {
            // Binding admission requires the retained draft to be reattached first.
            debug_assert!(ui.mss_dwg_draft.is_none());
            ui.mss_dwg_draft = Some(grid);
        }
        self.sheets_refresh_dwg_draft_control(cx);
    }

    pub(crate) fn sheets_mss_dwg_grid_ready(&self) -> bool {
        let ui = &self.drawing_sheets_ui;
        ui.active && ui.dwg_active && !self.nwd_preview_is_visible()
            && ui.cad_binding.as_ref().is_some_and(|(binding, drawing)| {
                self.sheets_binding().as_ref() == Some(binding) && self.drafting_current_drawing_id() == *drawing
            })
    }

    pub(super) fn sheets_resume_mss_dwg_draft(&mut self, cx: &mut Cx) -> bool {
        let ui = &self.drawing_sheets_ui;
        let Some(draft) = &ui.mss_dwg_draft else { return false; };
        if ui.acadsharp_pending.is_some() || ui.dwg_frame_save.is_some() {
            self.sheets_status(cx, "Черновик таблицы сохранён в сеансе. Дождитесь завершения операции DWG.");
            return true;
        }
        let sheet = draft.sheet.clone();
        self.drawing_sheets_ui.mss_dwg_source = Some(PathBuf::from(&sheet.source));
        self.drawing_sheets_ui.mss_dwg_source_sha256 = Some(sheet.sha256);
        self.ui.text_input(cx, ids!(ss_dwg_source)).set_text(cx, &sheet.source);
        self.ui.text_input(cx, ids!(ss_acad_space)).set_text(cx, &sheet.space_handle);
        self.sheets_set_anchor_target(cx, None);
        for field in [ids!(ss_acad_units), ids!(ss_acad_model_region), ids!(ss_acad_dynamic_input)] {
            self.ui.text_input(cx, field).set_text(cx, "");
        }
        self.sheets_start_acadsharp(cx, true, true);
        true
    }

    pub(super) fn sheets_set_dwg_tables(&mut self, cx: &mut Cx, tables: Vec<DwgTableClipboard>) {
        let labels=tables.iter().map(|table| match &table.cells {
            Ok(cells)=>format!("TABLE {} · {}×{}",table.handle,cells.len(),cells[0].len()),
            Err(_)=>format!("TABLE {} · сложные ячейки",table.handle),
        }).collect::<Vec<_>>();
        self.drawing_sheets_ui.dwg_tables=tables;
        self.drawing_sheets_ui.selected_dwg_table=0;
        let choices=self.ui.drop_down(cx,ids!(ss_dwg_table_selector));
        choices.set_labels(cx,if labels.is_empty(){vec!["В пространстве нет таблиц".into()]}else{labels});
        choices.set_selected_item(cx,0);
        self.ui.text_input(cx,ids!(ss_dwg_table_tsv)).set_text(cx,"");
    }

    pub(super) fn sheets_bind_mss_dwg_grid(&mut self, cx: &mut Cx) {
        if !self.mss_dwg_picker() { return; }
        let ui = &mut self.drawing_sheets_ui;
        let (Some(sheet), [table]) = (&ui.dwg_frame, ui.dwg_tables.as_slice()) else { return; };
        if !ui.dwg_active || ui.mss_dwg_source.as_deref() != Some(Path::new(&sheet.source)) { return; }
        let (Ok(cells), Some(epoch)) = (&table.cells, ui.mss_dwg_epoch.checked_add(1)) else { return; };
        if !dwg_frame_format::native_table_pilot_supported(sheet, &table.handle, cells) {
            self.sheets_status(cx, "Таблица открыта для просмотра. Запись требует проверенного макета NX и таблицы 7 × 4 или 7 × 5.");
            return;
        }
        let mut grid = match &ui.mss_dwg_draft {
            Some(draft) if !draft.matches_source(sheet, &table.handle, cells) => {
                self.sheets_status(cx, "Черновик таблицы сохранён в сеансе. Откройте исходный DWG и макет или отбросьте черновик.");
                return;
            }
            _ => ui.mss_dwg_draft.take()
                .unwrap_or_else(|| crate::cad_2d::dwg::mss_dwg_grid::DwgGrid::new(
                    sheet.clone(), table.handle.clone(), epoch, cells.clone(),
                )),
        };
        // Every new visual attachment invalidates bindings issued by an earlier view.
        grid.epoch = epoch;
        ui.mss_dwg_epoch = epoch;
        ui.mss_dwg_grid = Some(grid);
        self.sheets_refresh_dwg_draft_control(cx);
        self.sheets_refresh_mss_dwg_cells(cx);
    }

    pub(crate) fn sheets_refresh_mss_dwg_cells(&mut self, cx: &mut Cx) {
        let ui = &mut self.drawing_sheets_ui;
        let (Some(grid), Some(view)) = (&ui.mss_dwg_grid, &mut ui.acadsharp_layout) else { return; };
        for label in &mut view.composition.annotations {
            if label.source_handle != grid.table || label.kind != CadViewportAnnotationKind::TableCell { continue; }
            if let (Some(row), Some(col)) = (label.table_row, label.table_column) {
                if let Some(text) = grid.cells.get(row as usize).and_then(|row| row.get(col as usize)) {
                    label.raw_text = Some(text.clone());
                    label.display_text = Some(text.clone());
                }
            }
        }
        if let Ok(tsv) = to_excel_tsv(&grid.cells) {
            self.ui.text_input(cx, ids!(ss_dwg_table_tsv)).set_text(cx, &tsv);
        }
        self.sheets_refresh_dwg_annotations(cx);
        self.sheets_refresh_dwg_annotation_detail(cx);
        self.sheets_refresh_acadsharp_layout_frame(cx);
    }

    pub(crate) fn mss_dwg_grid_history(&mut self, cx: &mut Cx, redo: bool) -> bool {
        let ui = &self.drawing_sheets_ui;
        if !self.mss_dwg_picker() || self.nwd_preview_is_visible() || !ui.active || !ui.dwg_active
            || (ui.mss_dwg_grid.is_none() && ui.mss_dwg_draft.is_none()
                && ui.acadsharp_pending.is_none() && ui.dwg_frame_save.is_none())
        {
            return false;
        }
        if self.mss_picker.operation_pending() || ui.acadsharp_pending.is_some()
            || ui.dwg_frame_save.is_some() || !self.sheets_mss_dwg_grid_ready() || ui.mss_dwg_grid.is_none()
        {
            self.sheets_status(cx, "История таблицы DWG недоступна до завершения операции и открытия исходного макета.");
            return true;
        }
        if self.drawing_sheets_ui.mss_dwg_grid.as_mut().is_some_and(|grid| grid.step(redo)) {
            self.sheets_refresh_mss_dwg_cells(cx);
        }
        true
    }

    pub(crate) fn sheets_open_mss_dwg(
        &mut self, cx: &mut Cx, source: PathBuf, bytes: Vec<u8>, report_picker: bool,
    ) -> Result<(), String> {
        if self.nwd_preview_is_visible() {
            return Err("Вернитесь из NWD, чтобы открыть DWG.".into());
        }
        if self.drawing_sheets_ui.acadsharp_pending.is_some() || self.drawing_sheets_ui.dwg_frame_save.is_some() {
            return Err("Дождитесь окончания операции DWG.".into());
        }
        let ui = &self.drawing_sheets_ui;
        let draft = ui.mss_dwg_draft.as_ref().or_else(|| ui.mss_dwg_grid.as_ref().filter(|grid| grid.edited()));
        if draft.is_some_and(|draft| Path::new(&draft.sheet.source) != source.as_path()) {
            return Err("Есть черновик таблицы другого DWG. Вернитесь в DWG, сохраните или отбросьте его.".into());
        }
        let binding = self.sheets_binding().ok_or("Документ не открыт.")?;
        let parameters = json!({"path":source.to_string_lossy(),"options":{}});
        let worker_parameters = parameters.clone();
        let worker_source = source.clone();
        let (sender, result) = sync_channel(1);
        std::thread::Builder::new().name("mss-dwg-open".into()).spawn(move || {
            let read = App::drawing_acadsharp_ui_read_selected(&worker_parameters, &worker_source, &bytes)
                .map(|source| AcadSharpUiRead {
                    search: Some(AcadSharpSearchIndex::from_drawing(&source.drawing)),
                    anchor_target: anchor_control_target(&source.drawing),
                    native_anchor_target: anchor_edit_target(&source.drawing),
                    source, layout: None, anchor_size: None, native_anchor_result: None, tables: Vec::new(),
                });
            if sender.send(read).is_ok() { SignalToUI::set_ui_signal(); }
        }).map_err(|error| error.to_string())?;
        self.drawing_sheets_ui.acadsharp_pending = Some(AcadSharpUiPending {
            open_source: Some((source, report_picker)), operation: AcadSharpUiOperation::Preview,
            parameters, binding, drawing_id: self.drafting_current_drawing_id(),
            generation: self.drawing_sheets_ui.acadsharp_generation, native_anchor: false, result,
        });
        self.sheets_refresh_dwg_draft_control(cx);
        self.set_status(cx, "Проверяется выбранный DWG…");
        Ok(())
    }

    fn sheets_activate_mss_dwg(&mut self, cx: &mut Cx, source: &Path, source_hash: String) {
        self.drawing_sheets_set_active(cx, true);
        self.drawing_sheets_ui.dwg_active = true;
        self.drawing_sheets_apply_visibility(cx);
        self.ui.widget(cx, ids!(ss_dwg_table_copy)).set_visible(cx, false);
        self.sheets_invalidate_acadsharp_request();
        self.drawing_sheets_ui.cad_binding = self.sheets_binding()
            .map(|binding| (binding, self.drafting_current_drawing_id()));
        self.sheets_refresh_acadsharp_drawing(cx);
        self.sheets_clear_acadsharp_spaces(cx);
        self.drawing_sheets_ui.mss_dwg_source = Some(source.to_path_buf());
        self.drawing_sheets_ui.mss_dwg_source_sha256 = Some(source_hash);
        self.ui.text_input(cx, ids!(ss_dwg_source)).set_text(cx, &source.to_string_lossy());
        self.sheets_set_anchor_target(cx, None);
        for field in [ids!(ss_acad_space), ids!(ss_acad_units), ids!(ss_acad_model_region), ids!(ss_acad_dynamic_input)] {
            self.ui.text_input(cx, field).set_text(cx, "");
        }
    }

    pub(crate) fn sheets_save_mss_dwg(&mut self, cx: &mut Cx, root: PathBuf, path: PathBuf, payload: PathBuf) -> Result<(), String> {
        if !self.sheets_mss_dwg_grid_ready() {
            return Err("Откройте макет со спецификацией DWG.".into());
        }
        let grid = self.drawing_sheets_ui.mss_dwg_grid.as_ref().ok_or("Откройте макет со спецификацией DWG.")?;
        if !grid.edited() { return Err("Нет изменений спецификации для записи.".into()); }
        let (sheet, table, cells) = (grid.sheet.clone(), grid.table.clone(), grid.cells.clone());
        self.sheets_begin_dwg_save(cx, sheet.space_handle.clone(), DwgSaveKind::Table, "со спецификацией MSS".into(),
            move || dwg_frame_format::save_table_grid(root, sheet, table, cells, payload, path))
    }

    pub(super) fn sheets_show_acadsharp_layout(&mut self, cx: &mut Cx, composition: CadViewportComposition) {
        let model_region = composition.model_region.is_some();
        let mut labels = vec![if model_region {"Область модели"} else {"Весь макет DWG"}.to_owned()];
        labels.extend(composition.viewports.iter().filter(|view| view.status != CadViewportStatus::System)
            .map(|view| format!("Видовой экран {}", view.handle)));
        let viewport_control = self.ui.drop_down(cx, ids!(ss_acad_viewports));
        viewport_control.set_labels(cx, labels);
        viewport_control.set_selected_item(cx, 0);
        let page = composition.page.as_ref().map(|page| format!(" · {:.2} × {:.2} мм", page.width_mm, page.height_mm))
            .unwrap_or_default();
        if !model_region {
            let png_count = composition.paper_rasters.iter().filter(|raster| composition.linked_paper_images.iter()
                .any(|image| image.source_handle == raster.source_handle)).count();
            let png = if png_count == 0 { String::new() } else { format!(" · PNG-подложек: {png_count}") };
            let mesh = if composition.mesh_fills.is_empty() {
                String::new()
            } else {
                format!(" · 3D-граней: {}", composition.mesh_fills.len())
            };
            self.ui.label(cx, ids!(ss_acad_readback)).set_text(cx, &format!(
                "Макет DWG {}{page} · видовых экранов: {} · геометрия Paper Space: {} сегм. · проекция Model Space: {} сегм.{mesh}{png} · предупреждений: {}",
                composition.layout_space_handle, composition.viewports.iter().filter(|v| v.status != CadViewportStatus::System).count(),
                composition.paper_segments.len(), composition.segments.len(), composition.warning_count));
        }
        let warnings = composition.warnings.iter().take(3).map(|warning| warning.code).collect::<Vec<_>>().join(", ");
        self.sheets_status(cx, if model_region {
            format!("Область Model Space · {} надписей · {} предупреждений {warnings}", composition.annotations.len(), composition.warning_count)
        } else if warnings.is_empty() {
            "Предпросмотр макета DWG · Document не изменён".to_owned()
        } else {
            format!("Частичный просмотр макета DWG · {warnings}")
        });
        self.ui.button(cx, ids!(ss_acad_zoom_view)).set_enabled(cx, false);
        self.ui.button(cx, ids!(ss_acad_fit_layout)).set_text(cx, if model_region {"Вписать область модели"} else {"Вписать макет DWG"});
        for button in [ids!(ss_acad_zoom_in), ids!(ss_acad_zoom_out)] {
            self.ui.button(cx, button).set_enabled(cx, false);
        }
        self.ui.button(cx, ids!(ss_acad_show_report)).set_text(cx, "Показать данные и размеры");
        self.ui.text_input(cx, ids!(ss_acad_annotation_search)).set_text(cx, "");
        self.drawing_sheets_ui.acadsharp_layout = Some(AcadSharpLayoutView {
            composition, camera: None, selected: None, drag: None, show_report: false,
            annotation_matches: Vec::new(), selected_annotation: None,
        });
        self.sheets_refresh_dwg_annotations(cx);
        self.sheets_refresh_dwg_annotation_detail(cx);
        self.drawing_sheets_apply_visibility(cx);
        self.sheets_refresh_acadsharp_layout_frame(cx);
    }

    pub(super) fn sheets_acadsharp_layout_actions(&mut self, cx: &mut Cx, actions: &Actions) {
        let fitted = self.ui.button(cx, ids!(ss_acad_fit_layout)).clicked(actions);
        let zoom_view = self.ui.button(cx, ids!(ss_acad_zoom_view)).clicked(actions);
        let zoom_step = if self.ui.button(cx, ids!(ss_acad_zoom_in)).clicked(actions) {
            Some(DWG_LAYOUT_ZOOM_STEP)
        } else if self.ui.button(cx, ids!(ss_acad_zoom_out)).clicked(actions) {
            Some(1.0 / DWG_LAYOUT_ZOOM_STEP)
        } else {
            None
        };
        let toggle_report = self.ui.button(cx, ids!(ss_acad_show_report)).clicked(actions);
        let selection = self.ui.drop_down(cx, ids!(ss_acad_viewports)).selected(actions);
        let annotation_query_changed = self.ui.text_input(cx, ids!(ss_acad_annotation_search)).changed(actions).is_some();
        let annotation_choice = self.ui.drop_down(cx, ids!(ss_acad_annotations)).selected(actions);
        let focus_annotation = self.ui.button(cx, ids!(ss_acad_focus_annotation)).clicked(actions);
        let mut changed = fitted || selection.is_some();
        for action in self.ui.drafting_canvas(cx, ids!(ss_acad_layout_canvas)).actions(actions) {
            if let CanvasAction::Resize { width, height, .. } = action {
                self.drawing_sheets_ui.acadsharp_layout_size = [width, height];
                changed = true;
            }
            let Some(layout) = self.drawing_sheets_ui.acadsharp_layout.as_mut() else { continue };
            let Some(camera) = layout.camera.as_mut() else { continue };
            match action {
                CanvasAction::Input(CanvasInput::Scroll { screen, delta_y }) => {
                    changed |= camera.zoom_at(screen, (-delta_y * 0.008).clamp(-1.0, 1.0).exp()).is_ok();
                }
                CanvasAction::Input(CanvasInput::Pointer { phase, button: PointerButton::Middle, screen }) => {
                    match phase {
                        PointerPhase::Down => layout.drag = Some(screen),
                        PointerPhase::Move => if let Some(previous) = layout.drag.replace(screen) {
                            changed |= camera.pan_pixels(screen.x - previous.x, screen.y - previous.y).is_ok();
                        },
                        PointerPhase::Up | PointerPhase::Leave => layout.drag = None,
                        PointerPhase::Hover => {}
                    }
                }
                CanvasAction::Input(CanvasInput::Cancel) => layout.drag = None,
                _ => {}
            }
        }
        let Some(layout) = self.drawing_sheets_ui.acadsharp_layout.as_mut() else { return };
        if fitted { layout.camera = None; }
        if let Some(selection) = selection {
            layout.selected = selection.checked_sub(1).and_then(|index| layout.composition.viewports.iter().enumerate()
                .filter(|(_, view)| view.status != CadViewportStatus::System).nth(index).map(|(index, _)| index));
            layout.selected_annotation = None;
        } else if let Some(choice) = annotation_choice {
            layout.selected_annotation = choice.checked_sub(1).and_then(|index| layout.annotation_matches.get(index)).copied();
            changed = true;
        }
        if focus_annotation && let (Some(index), Some(camera)) = (layout.selected_annotation, layout.camera.as_mut()) {
            let annotation = &layout.composition.annotations[index];
            use cad_interop::acadsharp_viewport::CadViewportAnnotationHorizontalAlignment as Horizontal;
            let height = annotation.paper_height.unwrap_or(0.18).max(1.0e-6);
            let advance = annotation.display_text.as_deref().and_then(|text| {
                let fonts = bundled_sheet_fonts().ok()?;
                text.lines().filter_map(|line| fonts.measure_text(line).map(|m| m.advance)).reduce(f64::max)
            }).unwrap_or(8.0);
            let rows = annotation.display_text.as_deref().map_or(1, |text| text.lines().count()).max(1);
            let width = height * advance;
            let (sin, cos) = annotation.paper_rotation_radians.unwrap_or(0.0).sin_cos();
            let shift = width * match annotation.alignment.horizontal {
                Horizontal::Left => 0.5, Horizontal::Center => 0.0, Horizontal::Right => -0.5,
            };
            let center = SheetPoint::new(annotation.paper_anchor[0] + shift * cos, annotation.paper_anchor[1] + shift * sin);
            let half = (height * 12.0).max((width + height * rows as f64) * 0.75);
            let mut bounds = drafting_core::Bounds2::from_points(
                SheetPoint::new(center.x - half, center.y - half * 0.7),
                SheetPoint::new(center.x + half, center.y + half * 0.7),
            );
            if matches!(annotation.kind,CadViewportAnnotationKind::Dimension|CadViewportAnnotationKind::Leader) {
                let prefix=format!("{}/",annotation.source_path);
                let owns=|path:&str|path.starts_with(&prefix)||path==annotation.source_path;
                let strokes=layout.composition.segments.iter().filter(|s|owns(&s.source_path)).map(|s|[s.start,s.end])
                    .chain(layout.composition.paper_segments.iter().filter(|s|owns(&s.source_path)).map(|s|[s.start,s.end]));
                for [a,b] in strokes {
                    bounds=bounds.union(drafting_core::Bounds2::from_points(SheetPoint::new(a[0],a[1]),SheetPoint::new(b[0],b[1])));
                }
                for [x,y] in layout.composition.fills.iter().filter(|s|owns(&s.source_path)).flat_map(|s|s.paper_points.iter().copied()) {
                    let point=SheetPoint::new(x,y);
                    bounds=bounds.union(drafting_core::Bounds2::from_points(point,point));
                }
            }
            changed |= camera.fit_bounds(bounds, crate::drawing_sheets_render::SHEET_CANVAS_MARGIN_PX).is_ok();
        }
        let selected_bounds = layout.selected.and_then(|index| layout.composition.viewports.get(index)).and_then(|view| view.bounds);
        self.ui.button(cx, ids!(ss_acad_zoom_view)).set_enabled(cx, selected_bounds.is_some());
        if zoom_view && let (Some(rect), Some(camera)) = (selected_bounds, layout.camera.as_mut()) {
            let bounds = drafting_core::Bounds2::from_points(SheetPoint::new(rect.min[0], rect.min[1]),
                SheetPoint::new(rect.max[0], rect.max[1]));
            changed |= camera.fit_bounds(bounds, crate::drawing_sheets_render::SHEET_CANVAS_MARGIN_PX).is_ok();
            changed |= zoom_dwg_layout_center(camera, 1.35);
        }
        if let (Some(factor), Some(camera)) = (zoom_step, layout.camera.as_mut()) {
            changed |= zoom_dwg_layout_center(camera, factor);
        }
        if toggle_report {
            layout.show_report = !layout.show_report;
            self.ui.button(cx, ids!(ss_acad_show_report)).set_text(cx, if layout.show_report {
                "Вернуться к листу"
            } else {
                "Показать данные и размеры"
            });
            self.drawing_sheets_apply_visibility(cx);
            changed = true;
        }
        if annotation_query_changed || selection.is_some() {
            self.sheets_refresh_dwg_annotations(cx);
        }
        if selection.is_some() || annotation_choice.is_some() {
            self.sheets_refresh_dwg_annotation_detail(cx);
        }
        if changed { self.sheets_refresh_acadsharp_layout_frame(cx); }
    }

    pub(super) fn sheets_refresh_acadsharp_layout_frame(&mut self, cx: &mut Cx) {
        let [width, height] = self.drawing_sheets_ui.acadsharp_layout_size;
        if width <= 48.0 || height <= 48.0 { return; }
        let Some(layout) = self.drawing_sheets_ui.acadsharp_layout.as_mut() else { return };
        let resized = layout.camera.as_ref().is_none_or(|camera| camera.viewport_width != width || camera.viewport_height != height);
        if resized {
            match crate::drawing_sheets_render::fit_dwg_layout(&layout.composition, width, height) {
                Ok(camera) => layout.camera = Some(camera),
                Err(error) => {
                    self.ui.label(cx, ids!(ss_acad_viewport_status)).set_text(cx, &error);
                    for button in [ids!(ss_acad_zoom_in), ids!(ss_acad_zoom_out)] {
                        self.ui.button(cx, button).set_enabled(cx, false);
                    }
                    if let Some(mut canvas) = self.ui.drafting_canvas(cx, ids!(ss_acad_layout_canvas)).borrow_mut() {
                        canvas.set_frame(cx, CanvasFrame::default());
                    }
                    return;
                }
            }
        }
        let camera = layout.camera.as_ref().unwrap();
        for button in [ids!(ss_acad_zoom_in), ids!(ss_acad_zoom_out)] {
            self.ui.button(cx, button).set_enabled(cx, !layout.show_report);
        }
        let detail = layout.selected.and_then(|index| layout.composition.viewports.get(index))
            .map(|view| {
                let scale = view.transform.as_ref().map(|transform| {
                    format!(" · масштаб {:.6} ед. листа/ед. модели", transform.paper_units_per_model_unit)
                }).unwrap_or_default();
                format!("{} · {:?} · {} сегм.{scale}", view.handle, view.status, view.segment_count)
            })
            .unwrap_or_else(|| if layout.composition.model_region.is_some() {"Область модели"} else {"Весь макет DWG"}.into());
        self.ui.label(cx, ids!(ss_acad_viewport_status)).set_text(cx, &format!(
            "{detail} · {:.6} px/ед. · центр ({:.3}, {:.3})",
            camera.pixels_per_metre, camera.center.x, camera.center.y));
        let frame = crate::drawing_sheets_render::dwg_layout_frame(&layout.composition, camera, layout.selected, layout.selected_annotation,
            self.drawing_sheets_ui.acadsharp_generation);
        if let Some(mut canvas) = self.ui.drafting_canvas(cx, ids!(ss_acad_layout_canvas)).borrow_mut() {
            canvas.set_frame(cx, frame);
        }
    }

    pub(super) fn sheets_refresh_dwg_annotations(&mut self, cx: &mut Cx) {
        const PAGE_SIZE: usize = 40;
        let query = self.ui.text_input(cx, ids!(ss_acad_annotation_search)).text().trim().to_lowercase();
        let terms: Vec<_> = query.split_whitespace().collect();
        let Some(layout) = self.drawing_sheets_ui.acadsharp_layout.as_mut() else { return };
        let selected_view = layout.selected.map(|index| layout.composition.viewports[index].handle.as_str());
        let mut total = 0;
        let mut matches = Vec::new();
        for (index, annotation) in layout.composition.annotations.iter().enumerate() {
            if selected_view.is_some() && annotation.viewport_handle.as_deref().is_some_and(|handle| Some(handle) != selected_view) {
                continue;
            }
            if query.is_empty() && annotation.display_text.as_deref().is_some_and(|text| text.contains('\u{fffd}')) {
                continue;
            }
            let caption = dwg_annotation_caption(annotation);
            let searchable = format!("{} {} {} {} {} {}", dwg_annotation_kind(annotation), annotation.source_path,
                annotation.raw_text.as_deref().unwrap_or_default(), caption,
                crate::drawing_sheets_render::dwg_annotation_measurement(annotation).unwrap_or_default(),
                annotation.attribute_tag.as_deref().unwrap_or_default()).to_lowercase();
            if !terms.iter().all(|term| searchable.contains(term)) { continue; }
            total += 1;
            if annotation.source_handle.eq_ignore_ascii_case(&query) || annotation.source_path.eq_ignore_ascii_case(&query) {
                matches.insert(0, index);
                matches.truncate(PAGE_SIZE);
            } else if matches.len() < PAGE_SIZE {
                matches.push(index);
            }
        }
        let labels = std::iter::once(if total == 0 { "Совпадений нет".to_owned() } else { "Выберите запись".to_owned() })
            .chain(matches.iter().map(|&index| {
                let annotation = &layout.composition.annotations[index];
                let mut label = format!("{} · {} · {}", dwg_annotation_kind(annotation), annotation.source_handle,
                    dwg_annotation_caption(annotation));
                if annotation.source_path != annotation.source_handle {
                    label.push_str(&format!(" · {}", annotation.source_path));
                }
                if selected_view.is_none() && let Some(viewport) = &annotation.viewport_handle {
                    label.push_str(&format!(" · {viewport}"));
                }
                label
            })).collect();
        let selected = matches.iter().position(|&index| Some(index) == layout.selected_annotation).map_or(0, |index| index + 1);
        layout.annotation_matches = matches;
        let dropdown = self.ui.drop_down(cx, ids!(ss_acad_annotations));
        dropdown.set_labels(cx, labels);
        dropdown.set_selected_item(cx, selected);
        self.ui.label(cx, ids!(ss_acad_annotation_count)).set_text(cx, &format!("Показано {} из {total}", layout.annotation_matches.len()));
    }

    pub(super) fn sheets_refresh_dwg_annotation_detail(&self, cx: &mut Cx) {
        let selected = self.drawing_sheets_ui.acadsharp_layout.as_ref().and_then(|layout|
            layout.selected_annotation.map(|index| &layout.composition.annotations[index]));
        let title = self.ui.label(cx, ids!(ss_acad_annotation_title));
        let detail = self.ui.text_input(cx, ids!(ss_acad_annotation_detail));
        self.ui.button(cx, ids!(ss_acad_focus_annotation)).set_enabled(cx, selected.is_some());
        let Some(annotation) = selected else {
            title.set_text(cx, "Выберите надпись или размер");
            detail.set_text(cx, "Поиск работает по исходному тексту, измерению и идентификатору записи.");
            return;
        };
        title.set_text(cx, &format!("{} · {}", dwg_annotation_kind(annotation), annotation.source_handle));
        let mut lines = Vec::new();
        if let Some(text) = &annotation.display_text { lines.push(format!("Надпись DWG\n{text}")); }
        if let Some(measured) = crate::drawing_sheets_render::dwg_annotation_measurement(annotation) {
            lines.push(format!("Измерение DWG: {measured}"));
        }
        if let Some(mode) = annotation.dimension_text {
            lines.push(match mode {
                CadViewportDimensionText::LiteralOverride => "Размерная надпись задана вручную.".into(),
                CadViewportDimensionText::Generated => "Автоматическая размерная надпись.".into(),
                CadViewportDimensionText::Suppressed => "Размерная надпись скрыта в DWG.".into(),
                CadViewportDimensionText::TemplatedOverride => "Размерная надпись использует шаблон DWG.".into(),
            });
        }
        if let Some(raw) = &annotation.raw_text && annotation.display_text.as_ref() != Some(raw) && !raw.is_empty() {
            lines.push(format!("Исходный текст\n{raw}"));
        }
        if let Some(legacy) = &annotation.attribute_legacy_text
            && annotation.raw_text.as_ref() != Some(legacy) && !legacy.is_empty() {
            lines.push(format!("Сопутствующее поле ATTRIB\n{legacy}"));
        }
        if annotation.raw_text.as_deref().is_some_and(|text| text.contains('\u{fffd}')) {
            lines.push("В исходном чтении есть нечитаемые символы.".into());
        }
        lines.push(format!("Источник: {} · слой {}", annotation.source_path, annotation.source_layer));
        if let Some(tag) = &annotation.attribute_tag { lines.push(format!("Тег атрибута: {tag}")); }
        if let (Some(row), Some(column)) = (annotation.table_row, annotation.table_column) {
            lines.push(format!("Строка {} · столбец {}", row + 1, column + 1));
        }
        if let Some(handle) = &annotation.display_text_source_handle {
            lines.push(format!("Надпись из блока размера: {handle}"));
        }
        let font = cad_interop::acadsharp_font::diagnose_font(annotation.font.font.as_deref());
        lines.push(format!("Стиль: {} · шрифт DWG: {} · {} → {} ({})",
            annotation.font.style.as_deref().unwrap_or("—"), font.source_name.as_deref().unwrap_or("—"),
            font.source_status.name(), font.render_status.name(), font.rendered_family));
        if let Some(big) = annotation.font.big_font.as_deref().filter(|value| !value.is_empty()) {
            let diagnostic = cad_interop::acadsharp_font::diagnose_font(Some(big));
            lines.push(format!("Big Font: {big} · {} · UNSUPPORTED для рендеринга", diagnostic.source_status.name()));
        }
        detail.set_text(cx, &lines.join("\n\n"));
    }

    pub(super) fn sheets_clear_acadsharp_spaces(&mut self, cx: &mut Cx) {
        self.drawing_sheets_ui.acadsharp_index = AcadSharpSearchIndex::default();
        self.sheets_refresh_acadsharp_spaces(cx);
    }

    pub(super) fn sheets_refresh_acadsharp_spaces(&mut self, cx: &mut Cx) {
        let query = self.ui.text_input(cx, ids!(ss_acad_search)).text();
        let index = &self.drawing_sheets_ui.acadsharp_index;
        let (mut total, spaces) = acadsharp_space_matches(&index.spaces, &query);
        let mut matches: Vec<_> = spaces.into_iter().map(|position| (position, None)).collect();
        let query = query.trim().to_lowercase();
        if !query.is_empty() {
            let terms: Vec<_> = query.split_whitespace().collect();
            for (position, annotation) in index.annotations.iter().enumerate() {
                if terms.iter().all(|term| annotation.search_text.contains(term)) {
                    total += 1;
                    let entry = (annotation.space, Some(position));
                    if annotation.handle.eq_ignore_ascii_case(&query) {
                        matches.insert(0, entry);
                        matches.truncate(ACADSHARP_MATCH_LIMIT);
                    } else if matches.len() < ACADSHARP_MATCH_LIMIT {
                        matches.push(entry);
                    }
                }
            }
        }
        let mut prompt = match (index.spaces.is_empty(), total) {
            (true, _) => "Сначала откройте DWG/DXF".into(),
            (false, 0) => "Совпадений нет".into(),
            (false, total) => format!("Выберите из {} · найдено {total}", matches.len()),
        };
        if index.annotations_truncated && !query.is_empty() {
            prompt.push_str(" · надписи: лимит");
        }
        let labels = std::iter::once(prompt)
            .chain(matches.iter().map(|&(space, annotation)| match annotation {
                Some(position) => index.annotations[position].label.clone(),
                None => index.spaces[space].label.clone(),
            }))
            .collect();
        self.drawing_sheets_ui.acadsharp_matches = matches;
        let dropdown = self.ui.drop_down(cx, ids!(ss_acad_matches));
        dropdown.set_labels(cx, labels);
        dropdown.set_selected_item(cx, 0);
    }

    pub(super) fn sheets_invalidate_acadsharp_request(&mut self) {
        self.drawing_sheets_ui.acadsharp_preview = None;
        self.drawing_sheets_ui.acadsharp_generation =
            self.drawing_sheets_ui.acadsharp_generation.wrapping_add(1);
    }

    pub(crate) fn sheets_fence_nwd_presentation(&mut self, cx: &mut Cx) {
        self.sheets_invalidate_acadsharp_request();
        self.drawing_sheets_ui.anchor_refresh_queued = false;
        let idle = self.drawing_sheets_ui.acadsharp_pending.is_none()
            && self.drawing_sheets_ui.dwg_frame_save.is_none();
        self.sheets_acadsharp_enable_requests(cx, idle);
    }

    pub(super) fn sheets_acadsharp_error(&mut self, cx: &mut Cx, error: &str) {
        self.drawing_sheets_ui.acadsharp_preview = None;
        self.ui.label(cx, ids!(ss_acad_readback)).set_text(cx, "Операция DWG/DXF не выполнена.");
        self.ui.text_input(cx, ids!(ss_acad_report)).set_text(cx, error);
        self.sheets_status(cx, error);
    }

    pub(super) fn sheets_set_acadsharp_loss_choice(&mut self, cx: &mut Cx, allow: bool) {
        self.drawing_sheets_ui.acadsharp_allow_losses = allow;
        self.ui.button(cx, ids!(ss_acad_allow_losses)).set_text(cx, if allow {
            "Разрешить потери проекции: да"
        } else {
            "Разрешить потери проекции: нет"
        });
    }

    pub(super) fn sheets_refresh_acadsharp_drawing(&self, cx: &mut Cx) {
        let drawing = self.drafting_current_drawing_id()
            .and_then(|id| self.document.as_ref()?.drawing(id));
        let message = drawing.map_or_else(
            || "Создайте чертёж в рабочей области 2D.".to_owned(),
            |drawing| format!(
                "Чертёж {} · объектов: {} · источников импорта: {}",
                drawing.name,
                drawing.entities.len(),
                drawing.import_sources.len()
            ),
        );
        self.ui.label(cx, ids!(ss_acad_drawing_info)).set_text(cx, &message);
    }

    pub(super) fn sheets_invalidate_dwg(&mut self,cx:&mut Cx,reason:&str){
        let historical=if self.drawing_sheets_ui.dwg_report_kind!=0{Some(self.ui.text_input(cx,ids!(ss_dwg_report)).text())}else{None};
        self.cad_interop.invalidate();
        self.drawing_sheets_ui.dwg_render_key=None;
        self.drawing_sheets_ui.dwg_report_kind=0;
        self.ui.check_box(cx,ids!(ss_dwg_allow_losses)).set_active(cx,false,Animate::No);
        self.ui.text_input(cx,ids!(ss_dwg_report)).set_text(cx,&historical.map(|text|format!("{reason}\nИСТОРИЧЕСКИЙ ОТЧЁТ — не разрешает новых действий:\n{text}")).unwrap_or_else(||reason.into()));
        self.sheets_invalidate_acadsharp_request();
        self.drawing_sheets_ui.native_anchor.completed = None;
        self.drawing_sheets_ui.native_anchor.error = None;
        self.sheets_clear_acadsharp_layout(cx);
        self.sheets_set_acadsharp_loss_choice(cx, false);
        self.ui.label(cx, ids!(ss_acad_readback)).set_text(cx, "Повторите просмотр исходного файла.");
        self.ui.text_input(cx,ids!(ss_acad_report)).set_text(cx,&format!("{reason}\nСформируйте новый прямой CAD-предпросмотр."));
        self.ui.widget(cx,ids!(ss_dwg_view_host)).set_visible(cx,false);
    }

    pub(super) fn sheets_refresh_dwg_preview(&mut self,cx:&mut Cx){
        let preview=self.cad_interop.preview.as_ref().map(|p|&p.dxf);
        self.ui.widget(cx,ids!(ss_dwg_view_host)).set_visible(cx,preview.is_some() && self.drawing_sheets_ui.acadsharp_layout.is_none());
        let dimensions=self.drawing_sheets_ui.dwg_dimensions;
        let key=format!("{:?}:{dimensions:?}",preview.map(|p|(&p.source_hash,p.source.as_ref().map(|s|s.unit_resolution.scale_to_m.to_bits()),p.decision_required)));
        if self.drawing_sheets_ui.dwg_render_key.as_ref()==Some(&key){return}
        self.drawing_sheets_ui.dwg_render_key=Some(key);
        let result=preview.map(|p|crate::drawing_sheets_render::dwg_preview_frame(p,dimensions[0],dimensions[1],self.drawing_sheets_ui.render_generation));
        match result{
            Some(Ok(frame))=>{if let Some(mut canvas)=self.ui.drafting_canvas(cx,ids!(ss_dwg_canvas)).borrow_mut(){canvas.set_frame(cx,frame)}}
            Some(Err(error))=>{
                self.sheets_status(cx,format!("Предпросмотр DWG: {error}"));
                if let Some(mut canvas)=self.ui.drafting_canvas(cx,ids!(ss_dwg_canvas)).borrow_mut(){canvas.set_frame(cx,CanvasFrame::default())}
            }
            None=>{}
        }
    }
}
