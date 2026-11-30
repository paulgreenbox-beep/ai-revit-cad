//! Transient paper-space editors; the existing Document owns sheets and history.

use super::*;
use std::collections::BTreeSet;
use std::sync::mpsc::{Receiver, TryRecvError, sync_channel};
use cad_interop::acadsharp::{CadSpace, CadSpaceKind};
use cad_interop::acadsharp_anchor::{
    AnchorDwgEdit, AnchorDwgTarget, AnchorDwgValues, anchor_edit_target,
};
use cad_interop::acadsharp_model_frame::SourceModelFrame;
use cad_interop::acadsharp_projection::DwgModelRegion;
use cad_interop::acadsharp_table::parse_table;
use cad_interop::dynamic_visibility::{
    AnchorControlTarget, AnchorNominalWidth, AnchorSizePreview, AnchorView, DynamicVisibilityRequest,
    anchor_control_target, edit_anchor_options_preview, edit_visibility,
};
use cad_interop::acadsharp_viewport::{
    CadViewportAnnotation, CadViewportAnnotationKind, CadViewportComposition,
    CadViewportDimensionText, CadViewportStatus, compose_layout_viewports, compose_model_region_preview,
};
use serde_json::{json, Value};
use drawing_sheets::FontSet;
use drawing_sheets::*;
use drafting_core::{Camera2D, Point2 as SheetPoint};
use crate::drafting_canvas::{CanvasAction, CanvasFrame, CanvasInput, PointerButton, PointerPhase};
use crate::cad_2d::dwg::dwg_frame_format::{self, DwgFrameFormat, FrameSheet, SignatureSlot};
use crate::drawing_sheets_render::{
    PAPER_FONTS, PreviewFrame, SheetCanvasTransform,
};

#[path = "cad_2d/dwg/drawing_sheets_anchor.rs"]
mod native_anchor;
#[path = "cad_2d/dwg/sheets_controller.rs"]
mod dwg_controller;

script_mod! {
    use mod.prelude.widgets.*
    use mod.widgets.*

    mod.widgets.DrawingSheetsTabs = ScrollXView{
        width: Fill height: 38 flow: Right spacing: 5
        align: Align{y: 0.5}
        padding: Inset{left: 8 right: 8}
        draw_bg.color: #x202a34
        ss_model_tab := Button{text: "Модель"}
        ss_dwg_tab := Button{text: "DWG"}
        ss_tab_prev := Button{text: "‹"}
        ss_tab_0 := Button{text: "Лист 1" visible: false}
        ss_tab_1 := Button{text: "Лист 2" visible: false}
        ss_tab_2 := Button{text: "Лист 3" visible: false}
        ss_tab_next := Button{text: "›"}
        ss_new_sheet := Button{text: "+ Лист"}
    }

    mod.widgets.DrawingSheetsWorkspace = SolidView{
        width: Fill height: Fill flow: Right visible: false
        draw_bg.color: #x111922

        ss_sheet_controls := ScrollYView{
            width: 300 height: Fill flow: Down spacing: 6 padding: 10
            draw_bg.color: #x17212b
            H3{width: Fill text: "Параметры листа" draw_text.color: #xe5edf6}
            View{width: Fill height: 32 flow: Right spacing: 5
                ss_sheet_selector := DropDown{width: Fill labels: ["Нет листов"]}
                ss_reload := Button{text: "Обновить"}
            }

            Label{width: Fill text: "Таблицы листа · Excel TSV" draw_text.color: #xb6c8d8}
            ss_table_selector := DropDown{width: Fill labels: ["Новая таблица"]}
            ss_table_tsv := TextInput{width: Fill height: 78 is_multiline: true empty_text: "Вставьте диапазон Excel или измените ячейки"}
            View{width: Fill height: 30 flow: Right spacing: 5
                ss_table_x := TextInput{width: Fill height: 30 text: "25" empty_text: "X, мм"}
                ss_table_y := TextInput{width: Fill height: 30 text: "160" empty_text: "Верх Y, мм"}
                ss_table_width := TextInput{width: Fill height: 30 text: "120" empty_text: "Ширина, мм"}
            }
            View{width: Fill height: 32 flow: Right spacing: 5
                ss_table_apply := Button{text: "Применить TSV"}
                ss_table_copy := Button{text: "Копировать TSV"}
            }
            ss_table_status := Label{width: Fill height: Fit text: "" draw_text.color: #xb6c8d8}
            Hr{}

            Label{width: Fill text: "Основные данные" draw_text.color: #xb6c8d8}
            ss_sheet_number := TextInput{width: Fill height: 30 empty_text: "Номер листа"}
            ss_sheet_title := TextInput{width: Fill height: 30 empty_text: "Название листа"}
            ss_sheet_project := TextInput{width: Fill height: 30 empty_text: "Проект"}
            View{width: Fill height: 30 flow: Right spacing: 5
                ss_sheet_date := TextInput{width: Fill height: 30 empty_text: "Дата"}
                ss_sheet_revision := TextInput{width: Fill height: 30 empty_text: "Ревизия"}
            }

            Label{width: Fill text: "Формат и поля · мм" draw_text.color: #xb6c8d8}
            ss_paper_format := DropDown{width: Fill labels: ["A4", "A3", "A2", "A1", "A0", "Пользовательский"]}
            ss_orientation := DropDown{width: Fill labels: ["Книжная", "Альбомная"]}
            View{width: Fill height: 30 flow: Right spacing: 5
                ss_custom_width := TextInput{width: Fill height: 30 empty_text: "Ширина, мм"}
                ss_custom_height := TextInput{width: Fill height: 30 empty_text: "Высота, мм"}
            }
            ss_border_mm := TextInput{width: Fill height: 30 empty_text: "Отступ рамки, мм"}
            ss_sheet_decoration := DropDown{width: Fill labels: ["Исходная рамка DWG", "Рамка AI CAD", "Без рамки"]}
            ss_sheet_apply := Button{width: Fill text: "Применить параметры листа"}

            Hr{}
            Label{width: Fill text: "Видовые экраны" draw_text.color: #xb6c8d8}
            ss_source_selector := DropDown{width: Fill labels: ["Выберите источник модели"]}
            View{width: Fill height: 32 flow: Right spacing: 5
                ss_add_viewport := Button{width: Fill text: "Добавить вид"}
            }
            ss_add_pair := Button{width: Fill text: "Добавить виды двух источников"}
            ss_add_same_pair := Button{width: Fill text: "Два вида одной модели · 1:1 и 2:1"}
            ss_replace_source := Button{width: Fill text: "Заменить источник выбранного вида"}
            ss_viewport_selector := DropDown{width: Fill labels: ["Нет видовых экранов"]}
            ss_viewport_name := TextInput{width: Fill height: 30 empty_text: "Название вида"}
            ss_viewport_caption := TextInput{width: Fill height: 30 empty_text: "Подпись вида"}
            Label{width: Fill text: "Положение и размер вида · мм" draw_text.color: #xb6c8d8}
            View{width: Fill height: 30 flow: Right spacing: 5
                ss_viewport_x := TextInput{width: Fill height: 30 empty_text: "X, мм"}
                ss_viewport_y := TextInput{width: Fill height: 30 empty_text: "Y, мм"}
            }
            View{width: Fill height: 30 flow: Right spacing: 5
                ss_viewport_width := TextInput{width: Fill height: 30 empty_text: "Ширина, мм"}
                ss_viewport_height := TextInput{width: Fill height: 30 empty_text: "Высота, мм"}
            }
            Label{width: Fill text: "Параметры модели внутри вида" draw_text.color: #xb6c8d8}
            View{width: Fill height: 30 flow: Right spacing: 5
                ss_scale_denominator := TextInput{width: Fill height: 30 text: "1:50" empty_text: "Масштаб, напр. 2:1"}
                ss_rotation := TextInput{width: Fill height: 30 empty_text: "Поворот, °"}
            }
            View{width: Fill height: 30 flow: Right spacing: 5
                ss_center_x := TextInput{width: Fill height: 30 empty_text: "Центр X, м"}
                ss_center_y := TextInput{width: Fill height: 30 empty_text: "Центр Y, м"}
            }
            ss_scale_locked := CheckBox{width: Fill text: "Зафиксировать масштаб" active: false}
            ss_viewport_apply := Button{width: Fill text: "Применить параметры вида"}
            ss_fit_model := Button{width: Fill text: "Вписать модель в выбранный экран"}
            ss_source_info := Label{width: Fill height: Fit text: "Источник вида не выбран" draw_text.color: #x9badbe}
            ss_visible_layers := TextInput{width: Fill height: 30 empty_text: "Скрытые ID слоёв через запятую · пусто — все видимы"}

            Hr{}
            Label{width: Fill text: "Надписи на листе" draw_text.color: #xb6c8d8}
            ss_paper_text_selector := DropDown{width: Fill labels: ["Новая надпись"]}
            ss_paper_text := TextInput{width: Fill height: 84 is_multiline: true submit_on_enter: false
                empty_text: "Текст надписи · Enter добавляет строку"}
            View{width: Fill height: 30 flow: Right spacing: 5
                ss_paper_text_x := TextInput{width: Fill height: 30 text: "15" empty_text: "X, мм"}
                ss_paper_text_y := TextInput{width: Fill height: 30 text: "55" empty_text: "Y, мм"}
                ss_paper_text_height := TextInput{width: Fill height: 30 text: "4" empty_text: "Высота, мм"}
            }
            ss_paper_text_angle := TextInput{width: Fill height: 30 text: "0" empty_text: "Поворот, °"}
            View{width: Fill height: 32 flow: Right spacing: 5
                ss_add_paper_text := Button{width: Fill text: "Добавить надпись"}
                ss_apply_paper_text := Button{width: Fill text: "Применить правку"}
            }
            ss_paper_text_status := Label{width: Fill height: Fit text: "" draw_text.color: #x9badbe}
            Hr{}
            Label{width: Fill text: "Печать и PDF" draw_text.color: #xb6c8d8}
            ss_pdf_path := TextInput{width: Fill height: 30 text: "drawing-sheets.pdf" empty_text: "Путь к PDF"}
            View{width: Fill height: 32 flow: Right spacing: 5
                ss_print_preview := Button{width: Fill text: "Предпросмотр"}
                ss_export_pdf := Button{width: Fill text: "PDF текущего листа"}
            }
            ss_allow_lossy_pdf := CheckBox{width: Fill text: "Разрешить PDF с потерями (Partial)" active: false}
            ss_pdf_pages := TextInput{width: Fill height: 30 empty_text: "Позиции листов через запятую, напр. 1,3"}
            ss_export_selected_pdf := Button{width: Fill text: "PDF выбранных листов"}
            ss_export_all_pdf := Button{width: Fill text: "Экспорт всех листов"}
            ss_loss_report := TextInput{width: Fill height: 140 is_multiline: true is_read_only: true text: "Отчёт о потерях не сформирован."}
            ss_status := Label{width: Fill height: Fit text: "Лист не выбран" draw_text.color: #xb6c8d8}
        }

        ss_dwg_controls := ScrollYView{
            width: 380 height: Fill flow: Down spacing: 8 padding: 12 visible: false
            draw_bg.color: #x17212b
            H3{width: Fill text: "Прямой импорт DWG/DXF" draw_text.color: #xe5edf6}
            ss_dwg_source := TextInput{width: Fill height: 34 empty_text: "Путь к DWG или DXF"}
            ss_acad_search := TextInput{width: Fill height: 34 empty_text: "Поиск Model Space, макета DWG или блока"}
            ss_acad_matches := DropDown{width: Fill labels: ["Сначала откройте DWG/DXF"]}
            ss_acad_space := TextInput{width: Fill height: 34 empty_text: "Идентификатор пространства или блока"}
            ss_acad_model_region := TextInput{width: Fill height: 34 empty_text: "Область модели: Xmin; Ymin; Xmax; Ymax"}
            ss_acad_dynamic_input := TextInput{width: Fill height: 34 empty_text: "Видимость блока: INSERT; ID; вариант"}
            ss_acad_dynamic_readback := Label{width: Fill height: Fit text: "" draw_text.color: #xb6c8d8}
            ss_acad_anchor_panel := View{width: Fill height: Fit flow: Down spacing: 6 visible: false
                ss_acad_anchor_insert := TextInput{visible: false}
                View{width: Fill height: Fit flow: Right spacing: 6
                    View{width: Fill height: Fit flow: Down spacing: 4
                        ss_acad_anchor_axial_label := Label{width: Fill height: Fit text: "Длина, мм" draw_text.color: #xb6c8d8}
                        ss_acad_anchor_length := TextInput{width: Fill height: 34 empty_text: "По исходнику"}
                    }
                    View{width: Fill height: Fit flow: Down spacing: 4
                        ss_acad_anchor_width_label := Label{width: Fill height: Fit text: "Ширина" draw_text.color: #xb6c8d8}
                        ss_acad_anchor_width := DropDown{width: Fill labels: ["М8", "М10", "М12"]}
                    }
                }
                Label{width: Fill height: Fit text: "Вид" draw_text.color: #xb6c8d8}
                ss_acad_anchor_display := DropDown{width: Fill labels: ["Сбоку без маски", "Сбоку с маской", "Сверху без маски", "Сверху с маской"]}
                ss_acad_anchor_length_readback := Label{width: Fill height: Fit text: "" draw_text.color: #xb6c8d8}
            }
            ss_dwg_format_panel := View{width: Fill height: Fit flow: Down spacing: 5 visible: false
                ss_dwg_frame_current := Label{width: Fill height: Fit text: "" draw_text.color: #xb6c8d8}
                ss_dwg_block_open := Button{width: Fill text: "Редактор блока рамки"}
                ss_dwg_block_panel := View{width: Fill height: Fit flow: Down spacing: 5 visible: false
                    ss_dwg_block_role := DropDown{width: Fill labels: ["Строка штампа"]}
                    ss_dwg_block_surname := DropDown{width: Fill labels: ["Фамилия"]}
                    ss_dwg_block_state := Label{width: Fill height: Fit text: "" draw_text.color: #xb6c8d8}
                    ss_dwg_block_output := TextInput{width: Fill height: 30 empty_text: "Имя новой копии DWG"}
                    ss_dwg_block_restore := Button{width: Fill text: "Восстановить и сохранить подписи"}
                    ss_dwg_block_save := Button{width: Fill text: "Сохранить выбранную подпись"}
                }
                ss_dwg_frame_target := DropDown{width: Fill labels: ["A3 (420 × 297)", "A4 (297 × 210)"]}
                ss_dwg_frame_output := TextInput{width: Fill height: 30 empty_text: "Имя новой копии DWG"}
                ss_dwg_frame_save := Button{width: Fill text: "Сохранить DWG с форматом"}
            }
            ss_acad_units := TextInput{width: Fill height: 34 empty_text: "Единицы · пусто для авто · mm, cm, m, in, ft"}
            ss_acad_allow_losses := Button{width: Fill text: "Разрешить потери проекции: нет"}
            ss_acad_preview := Button{width: Fill text: "Просмотреть DWG/DXF"}
            ss_acad_import := Button{width: Fill text: "Импортировать прямой предпросмотр"}
            ss_dwg_table_selector := DropDown{width: Fill labels: ["В пространстве нет таблиц"]}
            ss_dwg_table_copy := Button{width: Fill text: "Копировать ячейки DWG в TSV"}
            ss_dwg_table_discard := Button{width: Fill visible: false text: "Отбросить черновик таблицы DWG"}
            ss_dwg_table_tsv := TextInput{width: Fill height: 66 is_multiline: true is_read_only: true empty_text: "Данные выбранной таблицы DWG"}
            ss_frame_print := View{width: Fill height: Fit flow: Down spacing: 6 visible: false
                ss_frame_format := DropDown{width: Fill labels: ["По исходному штампу", "A4", "A3", "A2", "A1", "A0"]}
                ss_print_model_frame := Button{width: Fill text: "Печать исходной рамки"}
                ss_frame_status := Label{width: Fill height: Fit text: ""}
            }
            ss_acad_viewport_controls := View{width: Fill height: Fit flow: Down spacing: 6 visible: false
                ss_acad_viewports := DropDown{width: Fill labels: ["Весь лист"]}
                ss_acad_zoom_view := Button{width: Fill text: "Приблизить видовой экран"}
                View{width: Fill height: Fit flow: Right spacing: 6
                    ss_acad_zoom_in := Button{width: Fill text: "Приблизить ×2"}
                    ss_acad_zoom_out := Button{width: Fill text: "Отдалить ÷2"}
                }
            ss_acad_fit_layout := Button{width: Fill text: "Вписать макет DWG"}
                ss_acad_show_report := Button{width: Fill text: "Показать данные и размеры"}
                ss_acad_viewport_status := Label{width: Fill height: Fit text: ""}
            }

            Hr{}
            Label{width: Fill text: "Обмен через ODA File Converter" draw_text.color: #xb6c8d8}
            ss_dwg_converter := TextInput{width: Fill height: 30 empty_text: "Путь к ODA File Converter"}
            ss_dwg_detect := Button{width: Fill text: "Найти установленный конвертер"}
            ss_dwg_units := DropDown{width: Fill labels: ["Единицы из файла", "Миллиметры", "Метры", "Сантиметры", "Дюймы", "Футы"]}
            ss_dwg_preview := Button{width: Fill text: "Просмотр DWG без импорта"}
            ss_dwg_allow_losses := CheckBox{width: Fill text: "Разрешить импорт / экспорт с потерями" active: false}
            ss_dwg_import := Button{width: Fill text: "Импортировать предпросмотр"}
            ss_dwg_output := TextInput{width: Fill height: 30 text: "output.dwg" empty_text: "Выходной DWG"}
            ss_dwg_export_preview := Button{width: Fill text: "Проверить экспорт DWG"}
            ss_dwg_export := Button{width: Fill text: "Экспорт DWG активного чертежа"}
            ss_dwg_report := TextInput{width: Fill height: 140 is_multiline: true is_read_only: true text: "Отчёт DWG не сформирован."}
        }

        View{width: Fill height: Fill flow: Down
            ss_sheet_hint_host := SolidView{width: Fill height: 38 flow: Right align: Align{y: 0.5} padding: Inset{left: 8 right: 8} draw_bg.color: #x202a34
                ss_preview_hint := Label{width: Fill text: "Лист в мм · центр вида в м · средняя кнопка: панорама" draw_text.color: #xb6c8d8}
                ss_paper_pan_mode := DropDown{width: 145 labels: ["Панорама листа", "Панорама модели"]}
                ss_sheet_zoom_in := Button{text: "×2"}
                ss_sheet_zoom_out := Button{text: "÷2"}
                ss_sheet_fit := Button{text: "Весь лист"}
                ss_sheet_focus_view := Button{text: "К виду"}
            }
            ss_dwg_report_host := SolidView{
                width: Fill height: Fill flow: Down spacing: 8 padding: 12 visible: false
                draw_bg.color: #x111922
                ss_acad_drawing_info := Label{width: Fill height: Fit text: "Выберите чертёж для импорта." draw_text.color: #xe5edf6}
                ss_acad_readback := Label{width: Fill height: Fit text: "Укажите исходный файл." draw_text.color: #xb6c8d8}
                ss_dwg_status := Label{width: Fill height: Fit text: "" draw_text.color: #xb6c8d8}
                ss_acad_report := TextInput{width: Fill height: Fill is_multiline: true is_read_only: true text: "Прямой CAD-предпросмотр не сформирован."}
                ss_acad_layout_host := View{width: Fill height: Fill flow: Down visible: false
                    ss_acad_layout_hint := Label{width: Fill height: Fit text: "Колесо: масштаб · средняя кнопка: панорама · надписи: упрощённый предпросмотр" draw_text.color: #xb6c8d8}
                    ss_acad_layout_canvas := mod.widgets.DraftingCanvas{width: Fill height: Fill draw_bg.color: #x161e28}
                }
            }
            ss_dwg_view_host := View{width: Fill height: 300 flow: Down visible: false
                ss_dwg_canvas := mod.widgets.DraftingCanvas{width: Fill height: Fill draw_bg.color: #x59616a}
            }
            ss_canvas_host := SolidView{width: Fill height: Fill padding: 14 draw_bg.color: #x6a717a
                ss_canvas := mod.widgets.DraftingCanvas{width: Fill height: Fill draw_bg.color: #x59616a}
            }
        }
        ss_acad_annotations_host := SolidView{width: 360 height: Fill flow: Down spacing: 9 padding: 12 visible: false
            draw_bg.color: #x17212b
            H3{width: Fill text: "Надписи и размеры" draw_text.color: #xe5edf6}
            ss_acad_annotation_search := TextInput{width: Fill height: 34 empty_text: "Текст, размер или handle"}
            ss_acad_annotations := DropDown{width: Fill labels: ["Выберите запись"]}
            ss_acad_focus_annotation := Button{width: Fill text: "Приблизить запись"}
            ss_acad_annotation_count := Label{width: Fill height: Fit text: "" draw_text.color: #xb6c8d8}
            ss_acad_annotation_title := Label{width: Fill height: Fit text: "" draw_text.color: #xe5edf6}
            ss_acad_annotation_detail := TextInput{width: Fill height: Fill is_multiline: true is_read_only: true text: ""}
        }
    }
}

fn acadsharp_command_id() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    format!(
        "acadsharp-ui-{}-{:x}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    )
}

fn acadsharp_readback(value: &Value) -> String {
    if value["committed"].as_bool() == Some(true) {
        let handle = value["source"]["options"]["space_handle"].as_str().unwrap_or("—");
        let count = value["receipt"]["created_draft_entities"]
            .as_array()
            .map_or(0, Vec::len);
        return format!("Импорт выполнен · пространство: {handle} · добавлено объектов: {count}");
    }
    if let Some(preview) = value.get("preview") {
        let space = &preview["selected_space"];
        let handle = space["handle"].as_str().unwrap_or("—");
        let name = space["name"].as_str().unwrap_or("—");
        let count = preview["entity_count"].as_u64().unwrap_or_default();
        let can_apply = if preview["can_apply"].as_bool() == Some(true) { "да" } else { "нет" };
        return format!("Предпросмотр · {name} · пространство: {handle} · объектов: {count} · импорт разрешён: {can_apply}");
    }
    if let (Some(count), Some(version), Some(sha)) = (
        value["spaces_total"].as_u64(),
        value["cad_version"].as_str(),
        value["source_sha256"].as_str(),
    ) {
        return format!("Исходный файл открыт · {version} · пространств: {count} · SHA-256 {sha}");
    }
    "Отчёт сформирован.".into()
}

const ACADSHARP_MATCH_LIMIT: usize = 24;

struct AcadSharpSpaceChoice {
    handle: String,
    label: String,
    search_text: String,
}

struct AcadSharpAnnotationChoice {
    space: usize,
    handle: String,
    label: String,
    search_text: String,
}

#[derive(Default)]
struct AcadSharpSearchIndex {
    spaces: Vec<AcadSharpSpaceChoice>,
    annotations: Vec<AcadSharpAnnotationChoice>,
    annotations_truncated: bool,
}

impl AcadSharpSearchIndex {
    fn from_drawing(drawing: &cad_interop::acadsharp::CadDrawing) -> Self {
        const MAX_ANNOTATIONS: usize = 20_000;
        let mut index = Self {
            spaces: drawing.spaces.iter().map(AcadSharpSpaceChoice::from).collect(),
            ..Self::default()
        };
        for (space, source) in drawing.spaces.iter().enumerate() {
            for entity in &source.entities {
                let kind = match entity.kind.as_str() {
                    "TEXT" | "MTEXT" => "Текст",
                    "DIMENSION" => "Размер",
                    "ATTDEF" | "ATTRIB" => "Атрибут",
                    _ => continue,
                };
                if index.annotations.len() == MAX_ANNOTATIONS {
                    index.annotations_truncated = true;
                    return index;
                }
                let text = entity.geometry.as_ref().and_then(|geometry| {
                    geometry["plainText"].as_str().filter(|text| !text.is_empty())
                        .or_else(|| geometry["text"].as_str())
                }).unwrap_or_default();
                let measurement = entity.geometry.as_ref().and_then(|geometry| geometry["measurement"].as_f64())
                    .map(|value| value.to_string()).unwrap_or_default();
                let snippet: String = text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(38).collect();
                let label = if snippet.is_empty() { &measurement } else { &snippet };
                index.annotations.push(AcadSharpAnnotationChoice {
                    space, handle: entity.handle.clone(), label: format!("{kind} · {label} · {}", entity.handle),
                    search_text: format!("{kind} {} {} {measurement}", text.chars().take(512).collect::<String>(), entity.handle).to_lowercase(),
                });
            }
        }
        index
    }
}

impl From<&CadSpace> for AcadSharpSpaceChoice {
    fn from(space: &CadSpace) -> Self {
        let kind = match space.kind {
            CadSpaceKind::Model => "Модель DWG",
            CadSpaceKind::Layout => "Макет DWG",
            CadSpaceKind::Block => "Блок",
        };
        let name: String = space.name.chars().take(64).collect();
        Self {
            handle: space.handle.clone(),
            label: format!("{kind} · {name} · {}", space.handle),
            search_text: format!("{kind} {} {}", space.name, space.handle).to_lowercase(),
        }
    }
}

fn acadsharp_space_matches(index: &[AcadSharpSpaceChoice], query: &str) -> (usize, Vec<usize>) {
    let query = query.trim().to_lowercase();
    let terms: Vec<_> = query.split_whitespace().collect();
    let mut total = 0;
    let mut results = Vec::new();
    for (position, space) in index.iter().enumerate() {
        if terms.iter().all(|term| space.search_text.contains(term)) {
            total += 1;
            if space.handle.eq_ignore_ascii_case(&query) {
                results.insert(0, position);
                results.truncate(ACADSHARP_MATCH_LIMIT);
            } else if results.len() < ACADSHARP_MATCH_LIMIT {
                results.push(position);
            }
        }
    }
    (total, results)
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct SheetUiBinding {
    document_uuid: String,
    runtime_id: String,
    generation: u64,
    revision: u64,
}

struct PaperTextEdit {
    binding: SheetUiBinding,
    sheet_id: SheetId,
    annotation_id: PaperAnnotationId,
}

#[derive(Clone)]
struct ViewportDrag {
    binding: SheetUiBinding,
    sheet_id: SheetId,
    original: SheetViewport,
    origin_mm: SheetPoint,
    transform: SheetCanvasTransform,
    resize: bool,
}

#[derive(Clone)]
struct PaperPan {
    origin_px: SheetPoint,
    transform: SheetCanvasTransform,
    center_mm: SheetPoint,
    viewport: Option<(SheetUiBinding, SheetId, SheetViewport)>,
}

#[derive(Clone, Copy)]
enum ViewportAdd {
    Single,
    DistinctPair,
    SameSourcePair,
}

#[derive(Clone, Copy)]
enum SheetPdfPages {
    Current,
    Selected,
    All,
}

pub(super) fn bundled_sheet_fonts() -> Result<&'static FontSet, String> {
    static FONT: std::sync::OnceLock<Result<FontSet, String>> = std::sync::OnceLock::new();
    FONT.get_or_init(|| {
        let inputs = PAPER_FONTS.iter().map(|(id, sha256, bytes)| FontFaceInput {
            id: (*id).to_owned(),
            bytes: bytes.to_vec(),
            face_index: 0,
            expected_sha256: (*sha256).to_owned(),
        }).collect();
        FontSet::new(inputs).map_err(|error| error.to_string())
    }).as_ref().map_err(Clone::clone)
}

#[derive(Clone)]
struct AcadSharpUiPreview {
    token: String,
    expected_revision: u64,
    command_id: String,
}

#[derive(Clone, Copy)]
enum AcadSharpUiOperation {
    Preview,
    Import,
}

impl AcadSharpUiOperation {
    fn method(self) -> &'static str {
        match self {
            Self::Preview => "drawing.import.acadsharp.preview",
            Self::Import => "drawing.import.acadsharp.commit",
        }
    }
}

struct AcadSharpUiPending {
    open_source: Option<(PathBuf, bool)>,
    operation: AcadSharpUiOperation,
    parameters: Value,
    binding: SheetUiBinding,
    drawing_id: Option<ai_cad_core::DrawingId>,
    generation: u64,
    native_anchor: bool,
    result: Receiver<Result<AcadSharpUiRead, String>>,
}

struct AcadSharpUiRead {
    source: cad_interop::acadsharp::CadReadResult,
    layout: Option<Result<CadViewportComposition, String>>,
    anchor_size: Option<AnchorSizePreview>,
    anchor_target: Option<AnchorControlTarget>,
    native_anchor_target: Option<AnchorDwgTarget>,
    native_anchor_result: Option<(AnchorDwgValues, Option<std::sync::Arc<AnchorDwgEdit>>)>,
    search: Option<AcadSharpSearchIndex>,
    tables: Vec<DwgTableClipboard>,
}

struct DwgTableClipboard {
    handle: String,
    cells: Result<Vec<Vec<String>>, &'static str>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DwgSaveKind {
    Sheet,
    Table,
    Fastener,
}

struct DwgFrameSave {
    table_stamp: Option<(u64, u64)>,
    generation: u64,
    space_handle: String,
    kind: DwgSaveKind,
    description: String,
    result: Receiver<Result<DwgSavedCopy, String>>,
}

struct DwgSavedCopy {
    path: PathBuf,
    sha256: Option<String>,
}

impl From<PathBuf> for DwgSavedCopy {
    fn from(path: PathBuf) -> Self { Self { path, sha256: None } }
}

impl From<dwg_frame_format::VerifiedTableCopy> for DwgSavedCopy {
    fn from(copy: dwg_frame_format::VerifiedTableCopy) -> Self {
        Self { path: copy.path, sha256: Some(copy.sha256) }
    }
}

#[derive(Default)]
struct DwgBlockEditor {
    generation: u64,
    pending: Option<Receiver<Result<Vec<SignatureSlot>, String>>>,
    slots: Vec<SignatureSlot>,
    role: usize,
    variant: Option<usize>,
}

struct AcadSharpLayoutView {
    composition: CadViewportComposition,
    camera: Option<Camera2D>,
    selected: Option<usize>,
    drag: Option<SheetPoint>,
    show_report: bool,
    annotation_matches: Vec<usize>,
    selected_annotation: Option<usize>,
}

fn dwg_annotation_kind(annotation: &CadViewportAnnotation) -> &'static str {
    match annotation.kind {
        CadViewportAnnotationKind::Leader => "Выноска",
        CadViewportAnnotationKind::Text | CadViewportAnnotationKind::MText => "Текст",
        CadViewportAnnotationKind::Dimension => "Размер",
        CadViewportAnnotationKind::Attribute | CadViewportAnnotationKind::AttributeDefinition => "Атрибут",
        CadViewportAnnotationKind::TableCell => "Ячейка",
    }
}

fn dwg_annotation_caption(annotation: &CadViewportAnnotation) -> String {
    let text = annotation.display_text.as_deref().filter(|text| !text.contains('\u{fffd}'));
    let snippet = text.and_then(|text| text.lines().find(|line| !line.trim().is_empty()))
        .map(|line| line.trim().chars().take(36).collect());
    snippet.or_else(|| crate::drawing_sheets_render::dwg_annotation_measurement(annotation)).unwrap_or_default()
}

const DWG_LAYOUT_ZOOM_STEP: f64 = 2.0;

fn zoom_dwg_layout_center(camera: &mut Camera2D, factor: f64) -> bool {
    let anchor = SheetPoint::new(camera.viewport_width * 0.5, camera.viewport_height * 0.5);
    camera.zoom_at(anchor, factor).is_ok()
}

fn frame_for_preview(params: &Value, preview: &Value, layout: &CadViewportComposition) -> Option<FrameSheet> {
    let source = params["path"].as_str()?;
    if !Path::new(source).extension().and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("dwg")) || layout.model_region.is_some()
        || !params["options"]["dynamic_visibility"].is_null() {
        return None;
    }
    let properties = preview["dynamic_insert_properties"].as_array()?;
    let mut matching = properties.iter().filter(|item| item["canonical_block_handle"] == "4BD");
    let frame = matching.next()?;
    if matching.next().is_some() || !matches!(frame["insert_handle"].as_str(), Some("67A" | "12F7")) {
        return None;
    }
    let format = DwgFrameFormat::from_lookup(frame["properties"]["22"].as_str()?)?;
    let page = layout.page?;
    let [width, height] = format.dimensions();
    if (page.width_mm - width).abs() > 0.01 || (page.height_mm - height).abs() > 0.01 {
        return None;
    }
    Some(FrameSheet {
        source: source.to_owned(), sha256: layout.source_sha256.clone(),
        space_handle: layout.layout_space_handle.clone(), format,
    })
}

/// Only selections, source-bound edit drafts and derived display data live here.
#[derive(Default)]
pub(super) struct DrawingSheetsUi {
    pub active: bool,
    dwg_active: bool,
    sheet_ids: Vec<SheetId>,
    pub(super) selected_sheet: Option<SheetId>,
    viewport_ids: Vec<SheetViewportId>,
    selected_viewport: Option<SheetViewportId>,
    sources: Vec<(String, ViewSourceRef)>,
    selected_source: usize,
    paper_text_ids: Vec<PaperAnnotationId>,
    paper_text_edit: Option<PaperTextEdit>,
    paper_tables: Vec<PaperAnnotationId>,
    pub(super) selected_table: Option<PaperAnnotationId>,
    dwg_tables: Vec<DwgTableClipboard>,
    selected_dwg_table: usize,
    pub(super) mss_dwg_grid: Option<crate::cad_2d::dwg::mss_dwg_grid::DwgGrid>,
    mss_dwg_draft: Option<crate::cad_2d::dwg::mss_dwg_grid::DwgGrid>,
    mss_dwg_epoch: u64,
    pub(super) mss_dwg_source: Option<PathBuf>,
    mss_dwg_source_sha256: Option<String>,
    page: usize,
    binding: Option<SheetUiBinding>,
    sheet_dirty: bool,
    border_dirty: bool,
    viewport_dirty: bool,
    paper_index: usize,
    orientation_index: usize,
    decoration_index: usize,
    frame_format_index: usize,
    frame_import: Option<(SheetUiBinding, ai_cad_core::DrawingId, drafting_core::ImportAssetId)>,
    sheet_draft: Option<Sheet>,
    viewport_draft: Option<SheetViewport>,
    compiled: Option<CompiledSheetSet>,
    compiled_binding: Option<SheetUiBinding>,
    render_key: Option<String>,
    transform: Option<SheetCanvasTransform>,
    dimensions: [f64; 2],
    render_generation: u64,
    drag: Option<ViewportDrag>,
    paper_camera: Option<(SheetPoint, f64)>,
    paper_pan: Option<PaperPan>,
    pan_model: bool,
    dwg_units_index: usize,
    dwg_dimensions: [f64;2],
    dwg_render_key: Option<String>,
    hint_dirty: Option<bool>,
    cad_binding: Option<(SheetUiBinding,Option<ai_cad_core::DrawingId>)>,
    dwg_report_kind: u8,
    acadsharp_allow_losses: bool,
    acadsharp_preview: Option<AcadSharpUiPreview>,
    acadsharp_generation: u64,
    acadsharp_pending: Option<AcadSharpUiPending>,
    anchor_refresh_queued: bool,
    native_anchor: native_anchor::NativeAnchorUi,
    acadsharp_index: AcadSharpSearchIndex,
    acadsharp_matches: Vec<(usize, Option<usize>)>,
    acadsharp_layout: Option<AcadSharpLayoutView>,
    acadsharp_layout_size: [f64; 2],
    dwg_frame: Option<FrameSheet>,
    dwg_frame_target: Option<DwgFrameFormat>,
    dwg_frame_save: Option<DwgFrameSave>,
    dwg_block_editor: Option<DwgBlockEditor>,
    status: String,
}

impl App {
    fn sheets_binding(&self) -> Option<SheetUiBinding> {
        let document = self.document.as_ref()?;
        Some(SheetUiBinding {
            document_uuid: document.document_uuid.to_string(),
            runtime_id: document.runtime_instance_id(),
            generation: self.api_document_generation,
            revision: document.revision(),
        })
    }

    fn sheets_require_editor(&self) -> Result<(), String> {
        if self.drawing_sheets_ui.binding.is_none()
            || self.drawing_sheets_ui.binding != self.sheets_binding()
        {
            return Err("Document изменён. Обновите редактор; введённый текст сохранён до обновления.".into());
        }
        Ok(())
    }

    fn sheets_status(&mut self, cx: &mut Cx, text: impl Into<String>) {
        let text=text.into();
        if self.drawing_sheets_ui.status==text{return}
        self.drawing_sheets_ui.status = text;
        self.ui.label(cx, ids!(ss_status)).set_text(cx, &self.drawing_sheets_ui.status);
        self.ui.label(cx, ids!(ss_dwg_status)).set_text(cx, &self.drawing_sheets_ui.status);
    }

    pub(super) fn drawing_sheets_set_active(&mut self, cx: &mut Cx, active: bool) {
        if active {
            // Release the existing presentation owner through its normal boundary.
            let _ = self.set_workspace(cx, "3d");
        }
        self.drawing_sheets_ui.active = active;
        self.drawing_sheets_ui.dwg_active = false;
        self.sheets_detach_mss_dwg_grid(cx);
        self.sheets_invalidate_acadsharp_request();
        self.drawing_sheets_ui.acadsharp_layout = None;
        self.drawing_sheets_ui.drag = None;
        cx.revert_key_focus();
        if active {
            if !self.drawing_sheets_ui.sheet_dirty&&!self.drawing_sheets_ui.viewport_dirty {self.sheets_reload(cx);}
            else{self.sheets_refresh_preview(cx);}
        } else {
            self.ui.widget(cx, ids!(sheets_workspace)).set_visible(cx, false);
            // Paper space hides these ordinary panes; restore the shared shell.
            self.ui.widget(cx, ids!(history_panel)).set_visible(cx, true);
            self.ui.widget(cx, ids!(viewport_panel)).set_visible(cx, true);
            self.ui.widget(cx, ids!(inspector_panel)).set_visible(cx, true);
            // The current engineering owner applies its own visibility last.
            self.refresh_workspace_visibility(cx);
        }
        self.drawing_sheets_apply_visibility(cx);
    }

    pub(super) fn drawing_sheets_apply_visibility(&self, cx: &mut Cx) {
        let active = self.drawing_sheets_ui.active;
        let dwg_active = active && self.drawing_sheets_ui.dwg_active;
        self.ui.widget(cx, ids!(sheets_workspace)).set_visible(cx, active);
        self.ui.button(cx, ids!(ss_model_tab)).set_text(cx, if active { "Модель" } else { "● Модель" });
        self.ui.button(cx, ids!(ss_dwg_tab)).set_text(cx, if dwg_active { "● DWG" } else { "DWG" });
        for (path, visible) in [
            (ids!(ss_sheet_controls), active && !dwg_active),
            (ids!(ss_sheet_hint_host), active && !dwg_active),
            (ids!(ss_canvas_host), active && !dwg_active),
            (ids!(ss_dwg_controls), dwg_active),
            (ids!(ss_frame_print), dwg_active && self.drawing_sheets_ui.frame_import.as_ref()
                .is_some_and(|(binding,_,_)| Some(binding) == self.sheets_binding().as_ref())),
            (ids!(ss_dwg_report_host), dwg_active),
            (ids!(ss_dwg_view_host), dwg_active && self.cad_interop.preview.is_some()
                && self.drawing_sheets_ui.acadsharp_layout.is_none()),
            (ids!(ss_acad_report), self.drawing_sheets_ui.acadsharp_layout.as_ref().is_none_or(|layout| layout.show_report)),
            (ids!(ss_acad_layout_host), dwg_active && self.drawing_sheets_ui.acadsharp_layout.as_ref().is_some_and(|layout| !layout.show_report)),
            (ids!(ss_acad_viewport_controls), dwg_active && self.drawing_sheets_ui.acadsharp_layout.is_some()),
            (ids!(ss_acad_annotations_host), dwg_active && self.drawing_sheets_ui.acadsharp_layout.as_ref().is_some_and(|layout| !layout.show_report)),
        ] {
            self.ui.widget(cx, path).set_visible(cx, visible);
        }
        if active {
            for id in [ids!(model_toolbar), ids!(drafting_toolbar), ids!(drafting_command_panel), ids!(cad_solid_panel),
                ids!(history_panel), ids!(viewport_panel), ids!(inspector_panel),
                ids!(geotech_parameters), ids!(geotech_results), ids!(geotech_actions),
                ids!(circular_parameters_host), ids!(circular_results), ids!(circular_actions)]
            {
                self.ui.widget(cx, id).set_visible(cx, false);
            }
        }
    }

    fn sheets_refresh_tabs(&mut self, cx: &mut Cx) {
        self.drawing_sheets_ui.sheet_ids = self.document.as_ref()
            .map(|d| d.sheet_state().sheets.keys().copied().collect()).unwrap_or_default();
        let count = self.drawing_sheets_ui.sheet_ids.len();
        self.drawing_sheets_ui.page = self.drawing_sheets_ui.page.min(count.saturating_sub(1) / 3);
        for (slot, path) in [ids!(ss_tab_0), ids!(ss_tab_1), ids!(ss_tab_2)].into_iter().enumerate() {
            let id = self.drawing_sheets_ui.sheet_ids.get(self.drawing_sheets_ui.page * 3 + slot).copied();
            let sheet = id.and_then(|id| self.document.as_ref()?.sheet_state().sheets.get(&id));
            self.ui.widget(cx, path).set_visible(cx, sheet.is_some());
            if let Some(sheet) = sheet {
                let marker = if self.drawing_sheets_ui.active && Some(sheet.id) == self.drawing_sheets_ui.selected_sheet { "● " } else { "" };
                self.ui.button(cx, path).set_text(cx, &format!("{marker}Лист {}", sheet.title_block.sheet_number));
            }
        }
        self.ui.button(cx, ids!(ss_tab_prev)).set_enabled(cx, self.drawing_sheets_ui.page > 0);
        self.ui.button(cx, ids!(ss_tab_next)).set_enabled(cx, (self.drawing_sheets_ui.page + 1) * 3 < count);
        self.ui.button(cx, ids!(ss_new_sheet)).set_enabled(cx, self.document.is_some());
    }

    fn sheets_reload(&mut self, cx: &mut Cx) {
        self.drawing_sheets_ui.drag = None;
        self.drawing_sheets_ui.paper_pan = None;
        self.drawing_sheets_ui.sheet_dirty = false;
        self.drawing_sheets_ui.border_dirty = false;
        self.drawing_sheets_ui.viewport_dirty = false;
        self.drawing_sheets_ui.binding = self.sheets_binding();
        self.sheets_refresh_tabs(cx);
        if !self.drawing_sheets_ui.sheet_ids.contains(&self.drawing_sheets_ui.selected_sheet.unwrap_or(SheetId::new(0))) {
            self.drawing_sheets_ui.selected_sheet = self.drawing_sheets_ui.sheet_ids.first().copied();
        }
        let labels: Vec<String> = self.drawing_sheets_ui.sheet_ids.iter().filter_map(|id| {
            let sheet = self.document.as_ref()?.sheet_state().sheets.get(id)?;
            Some(format!("{} · {}", sheet.title_block.sheet_number, sheet.name))
        }).collect();
        self.ui.drop_down(cx, ids!(ss_sheet_selector)).set_labels(cx,
            if labels.is_empty() { vec!["Нет листов".into()] } else { labels });
        if let Some(index) = self.drawing_sheets_ui.sheet_ids.iter().position(|id| Some(*id) == self.drawing_sheets_ui.selected_sheet) {
            self.ui.drop_down(cx, ids!(ss_sheet_selector)).set_selected_item(cx, index);
        }
        self.drawing_sheets_ui.sources = self.document.as_ref().map(|document| {
            let mut sources = document.drawings().values().map(|d| (
                format!("Модель {} · {}", d.id, d.name), ViewSourceRef::DraftDrawing { drawing_id: d.id }
            )).collect::<Vec<_>>();
            sources.extend(document.view_definitions().values().map(|v| (
                format!("View {} · {}", v.id, v.name),
                ViewSourceRef::DraftViewDefinition { drawing_id: v.drawing_id, view_definition_id: v.id.get() }
            )));
            sources
        }).unwrap_or_default();
        self.drawing_sheets_ui.selected_source = self.drawing_sheets_ui.selected_source.min(self.drawing_sheets_ui.sources.len().saturating_sub(1));
        let labels: Vec<String> = self.drawing_sheets_ui.sources.iter().map(|(name,_)| name.clone()).collect();
        self.ui.drop_down(cx, ids!(ss_source_selector)).set_labels(cx,
            if labels.is_empty() { vec!["Создайте чертёж в модели".into()] } else { labels });
        self.ui.drop_down(cx, ids!(ss_source_selector)).set_selected_item(cx, self.drawing_sheets_ui.selected_source);
        let sheet = self.drawing_sheets_ui.selected_sheet.and_then(|id| self.document.as_ref()?.sheet_state().sheets.get(&id)).cloned();
        if self.drawing_sheets_ui.sheet_draft.as_ref().map(|s| (&s.id, &s.paper))
            != sheet.as_ref().map(|s| (&s.id, &s.paper))
        {
            self.drawing_sheets_ui.paper_camera = None;
            self.drawing_sheets_ui.selected_table = None;
        }
        self.drawing_sheets_ui.sheet_draft = sheet.clone();
        self.sheets_refresh_paper_text(cx);
        self.sheets_refresh_tables(cx);
        if let Some(sheet) = sheet {
            for (path,text) in [
                (ids!(ss_sheet_number), sheet.title_block.sheet_number.clone()),
                (ids!(ss_sheet_title), sheet.title_block.sheet_title.clone()),
                (ids!(ss_sheet_project), sheet.title_block.project_name.clone()),
                (ids!(ss_sheet_date), sheet.title_block.date.clone()),
                (ids!(ss_sheet_revision), sheet.title_block.revision.clone()),
            ] { self.ui.text_input(cx, path).set_text(cx, &text); }
            let (index, orientation, width, height) = paper_editor(&sheet.paper);
            self.drawing_sheets_ui.paper_index = index;
            self.drawing_sheets_ui.orientation_index = orientation;
            self.ui.drop_down(cx, ids!(ss_paper_format)).set_selected_item(cx,index);
            self.ui.drop_down(cx, ids!(ss_orientation)).set_selected_item(cx,orientation);
            let decoration = match sheet.decoration { SheetDecoration::UseSourceDrawingFrame => 0,
                SheetDecoration::GenerateAiRevitFrame => 1, SheetDecoration::NoFrame => 2 };
            self.drawing_sheets_ui.decoration_index = decoration;
            self.ui.drop_down(cx, ids!(ss_sheet_decoration)).set_selected_item(cx, decoration);
            self.ui.text_input(cx, ids!(ss_custom_width)).set_text(cx,&width.to_string());
            self.ui.text_input(cx, ids!(ss_custom_height)).set_text(cx,&height.to_string());
            let border = sheet.template_id.and_then(|id| self.document.as_ref()?.sheet_state().templates.get(&id))
                .and_then(|t| t.border.as_ref()).map_or(10.0, |b| b.margins.left_mm);
            self.ui.text_input(cx,ids!(ss_border_mm)).set_text(cx,&border.to_string());
            self.drawing_sheets_ui.viewport_ids = sheet.viewports.iter().map(|v| v.id).collect();
            if !self.drawing_sheets_ui.viewport_ids.contains(&self.drawing_sheets_ui.selected_viewport.unwrap_or(SheetViewportId::new(0))) {
                self.drawing_sheets_ui.selected_viewport = sheet.viewports.first().map(|v|v.id);
            }
            let labels: Vec<String> = sheet.viewports.iter().map(|v|format!("{} · {}",v.name,scale_label(v.scale_denominator))).collect();
            self.ui.drop_down(cx,ids!(ss_viewport_selector)).set_labels(cx,if labels.is_empty(){vec!["Нет видов".into()]}else{labels});
            self.sheets_load_viewport(cx);
            self.sheets_status(cx,"Лист загружен · изменения через общий Undo/Redo");
        } else {
            self.drawing_sheets_ui.viewport_ids.clear();
            self.drawing_sheets_ui.selected_viewport = None;
            self.drawing_sheets_ui.viewport_draft = None;
            for path in [ids!(ss_sheet_number),ids!(ss_sheet_title),ids!(ss_sheet_project),ids!(ss_sheet_date),ids!(ss_sheet_revision),
                ids!(ss_viewport_name),ids!(ss_viewport_caption),ids!(ss_viewport_x),ids!(ss_viewport_y),ids!(ss_viewport_width),ids!(ss_viewport_height),
                ids!(ss_center_x),ids!(ss_center_y),ids!(ss_rotation),ids!(ss_visible_layers)]{
                self.ui.text_input(cx,path).set_text(cx,"");
            }
            self.ui.drop_down(cx,ids!(ss_viewport_selector)).set_labels(cx,vec!["Нет видов".into()]);
            self.ui.label(cx,ids!(ss_source_info)).set_text(cx,"Источник вида не выбран");
            self.sheets_status(cx,"Создайте новый A3 лист");
        }
        self.drawing_sheets_ui.render_key = None;
        self.sheets_refresh_preview(cx);
    }

    fn sheets_load_viewport(&mut self, cx: &mut Cx) {
        let viewport = self.drawing_sheets_ui.sheet_draft.as_ref().and_then(|s| s.viewports.iter()
            .find(|v|Some(v.id)==self.drawing_sheets_ui.selected_viewport)).cloned();
        self.drawing_sheets_ui.viewport_draft = viewport.clone();
        self.drawing_sheets_ui.viewport_dirty = false;
        if let Some(v) = viewport {
            for (path,text) in [
                (ids!(ss_viewport_name),v.name), (ids!(ss_viewport_caption),v.caption),
                (ids!(ss_viewport_x),v.rect_mm.x_mm.to_string()), (ids!(ss_viewport_y),v.rect_mm.y_mm.to_string()),
                (ids!(ss_viewport_width),v.rect_mm.width_mm.to_string()), (ids!(ss_viewport_height),v.rect_mm.height_mm.to_string()),
                (ids!(ss_scale_denominator),scale_label(v.scale_denominator)),
                (ids!(ss_center_x),v.model_center_m.x.to_string()), (ids!(ss_center_y),v.model_center_m.y.to_string()),
                (ids!(ss_rotation),v.rotation_rad.to_degrees().to_string()),
                (ids!(ss_visible_layers),v.hidden_layer_ids.iter().map(ToString::to_string).collect::<Vec<_>>().join(",")),
            ] { self.ui.text_input(cx,path).set_text(cx,&text); }
            self.ui.check_box(cx,ids!(ss_scale_locked)).set_active(cx,v.scale_locked,Animate::No);
            let source = self.document.as_ref().and_then(|d| d.sheet_state().saved_views.get(&v.saved_view_id));
            self.ui.label(cx,ids!(ss_source_info)).set_text(cx,&source.map(|s|format!("Ссылка: {} · {:?}",s.name,s.source)).unwrap_or_else(||"Источник отсутствует".into()));
            if let Some(index)=source.and_then(|source|self.drawing_sheets_ui.sources.iter().position(|(_,value)|value==&source.source)){
                self.drawing_sheets_ui.selected_source=index;
                self.ui.drop_down(cx,ids!(ss_source_selector)).set_selected_item(cx,index);
            }
            self.ui.text_input(cx,ids!(ss_scale_denominator)).set_is_read_only(cx,v.scale_locked);
            if let Some(index)=self.drawing_sheets_ui.viewport_ids.iter().position(|id|Some(*id)==self.drawing_sheets_ui.selected_viewport) {
                self.ui.drop_down(cx,ids!(ss_viewport_selector)).set_selected_item(cx,index);
            }
        }
    }

    fn sheets_commit(&mut self, cx: &mut Cx, commands: Vec<SheetCommand>) -> Result<(),String> {
        self.sheets_require_editor()?;
        let command_id=self.next_command_id("drawing-sheets");
        let document=self.document.as_mut().ok_or("Нет Document")?;
        let mut transaction=document.begin_transaction(command_id,document.revision());
        for command in commands { transaction.push(Command::Sheets(command)); }
        document.commit(transaction).map_err(|e|e.to_string())?;
        self.drawing_sheets_ui.compiled_binding=None;
        self.refresh_unified_after_commit(cx,false);
        self.sheets_reload(cx);
        Ok(())
    }

    fn sheets_new(&mut self, cx:&mut Cx)->Result<(),String> {
        self.drawing_sheets_set_active(cx,true);
        self.sheets_require_editor()?;
        let document=self.document.as_ref().ok_or("Нет Document")?;
        let base=document.next_sheet_template_id().get();
        let sheet_id=SheetId::new(base.checked_add(1).ok_or("ID overflow")?);
        let number=format!("{:02}",document.sheet_state().sheets.len()+1);
        let template=default_template(SheetTemplateId::new(base),420.,297.,10.);
        let sheet=Sheet{id:sheet_id,name:format!("Sheet {number}"),paper:PaperFormat::Iso{size:IsoPaperSize::A3,orientation:PaperOrientation::Landscape},
            template_id:Some(template.id),title_block:TitleBlockFields{sheet_number:number,sheet_title:"Drawing sheet".into(),..Default::default()},
            decoration:SheetDecoration::GenerateAiRevitFrame,viewports:Vec::new(),annotations:Vec::new(),revision:0};
        self.sheets_commit(cx,vec![SheetCommand::UpsertTemplate{template},SheetCommand::UpsertSheet{sheet}])?;
        self.drawing_sheets_ui.selected_sheet=Some(sheet_id);
        self.drawing_sheets_ui.page=self.drawing_sheets_ui.sheet_ids.iter().position(|id|*id==sheet_id).unwrap_or(0)/3;
        self.sheets_reload(cx);
        Ok(())
    }

    fn sheets_add_views(&mut self,cx:&mut Cx,mode:ViewportAdd)->Result<(),String> {
        self.sheets_require_editor()?;
        let sheet=self.drawing_sheets_ui.sheet_draft.as_ref().ok_or("Выберите лист")?;
        let sheet_id=sheet.id;
        let (width,height)=paper_dimensions(&sheet.paper);
        let index=self.drawing_sheets_ui.selected_source;
        let first=self.drawing_sheets_ui.sources.get(index).cloned().ok_or("Сначала создайте чертёж в модели")?;
        let mut sources=vec![first];
        if matches!(mode, ViewportAdd::DistinctPair) {
            let second=self.drawing_sheets_ui.sources.iter().cycle().skip(index+1).take(self.drawing_sheets_ui.sources.len())
                .find(|(_,source)| *source!=sources[0].1).cloned().ok_or("Для пары нужны два различных источника вида")?;
            sources.push(second);
        }
        if matches!(mode, ViewportAdd::SameSourcePair) {
            sources.push(sources[0].clone());
        }
        let pair = sources.len() == 2;
        let document=self.document.as_ref().ok_or("Нет Document")?;
        let base=document.next_saved_view_id().get();
        let mut commands=Vec::new();
        let mut selected=None;
        for (index,(name,source)) in sources.into_iter().enumerate() {
            let view_id=SavedViewId::new(base.checked_add((index*2)as u64).ok_or("ID overflow")?);
            let viewport_id=SheetViewportId::new(view_id.get().checked_add(1).ok_or("ID overflow")?);
            let center=SheetSourceResolver::resolve(document,&source).ok().and_then(|resolved|resolved.snapshot.bounds(true).ok().flatten())
                .map(|b|SheetPoint::new((b.min.x+b.max.x)*0.5,(b.min.y+b.max.y)*0.5)).unwrap_or_default();
            let rect=if pair {PaperRect{x_mm:15.+index as f64*(width-35.)*0.5,y_mm:65.,width_mm:(width-45.)*0.5,height_mm:height-85.}}
                else {PaperRect{x_mm:15.,y_mm:65.,width_mm:width-30.,height_mm:height-85.}};
            let scale_denominator = match (mode, index) {
                (ViewportAdd::SameSourcePair, 0) => 1.0,
                (ViewportAdd::SameSourcePair, _) => 0.5,
                (_, 0) => 50.0,
                _ => 100.0,
            };
            let caption = match (mode, index) {
                (ViewportAdd::SameSourcePair, 0) => "Общий вид".into(),
                (ViewportAdd::SameSourcePair, _) => "Увеличенный вид".into(),
                _ => name.clone(),
            };
            let viewport=SheetViewport{id:viewport_id,name:format!("Вид {}",sheet.viewports.len()+index+1),caption,saved_view_id:view_id,
                rect_mm:rect,model_center_m:center,scale_denominator,rotation_rad:0.,hidden_layer_ids:Vec::new(),scale_locked:false,print_style:black_print_style()};
            commands.push(SheetCommand::UpsertSavedView{view:SavedView{id:view_id,name,source,revision:0}});
            commands.push(SheetCommand::UpsertViewport{sheet_id,viewport});
            selected=Some(viewport_id);
        }
        self.sheets_commit(cx,commands)?;
        self.drawing_sheets_ui.selected_viewport=selected;
        self.sheets_load_viewport(cx);
        Ok(())
    }

    fn sheets_replace_source(&mut self,cx:&mut Cx)->Result<(),String>{
        self.sheets_require_editor()?;
        let (name,source)=self.drawing_sheets_ui.sources.get(self.drawing_sheets_ui.selected_source).cloned().ok_or("Выберите источник")?;
        let mut viewport=self.drawing_sheets_ui.viewport_draft.clone().ok_or("Выберите вид")?;
        let sheet_id=self.drawing_sheets_ui.selected_sheet.ok_or("Выберите лист")?;
        let id=self.document.as_ref().ok_or("Нет Document")?.next_saved_view_id();
        viewport.saved_view_id=id;
        self.sheets_commit(cx,vec![SheetCommand::UpsertSavedView{view:SavedView{id,name,source,revision:0}},SheetCommand::UpsertViewport{sheet_id,viewport}])
    }

    fn sheets_apply_sheet(&mut self,cx:&mut Cx)->Result<(),String> {
        self.sheets_require_editor()?;
        let mut sheet=self.drawing_sheets_ui.sheet_draft.clone().ok_or("Выберите лист")?;
        sheet.decoration=match self.drawing_sheets_ui.decoration_index {0=>SheetDecoration::UseSourceDrawingFrame,
            2=>SheetDecoration::NoFrame,_=>SheetDecoration::GenerateAiRevitFrame};
        sheet.title_block.sheet_number=self.ui.text_input(cx,ids!(ss_sheet_number)).text();
        sheet.title_block.sheet_title=self.ui.text_input(cx,ids!(ss_sheet_title)).text();
        sheet.name=sheet.title_block.sheet_title.clone();
        sheet.title_block.project_name=self.ui.text_input(cx,ids!(ss_sheet_project)).text();
        sheet.title_block.date=self.ui.text_input(cx,ids!(ss_sheet_date)).text();
        sheet.title_block.revision=self.ui.text_input(cx,ids!(ss_sheet_revision)).text();
        if self.drawing_sheets_ui.viewport_dirty{
            let viewport=self.sheets_viewport_value(cx)?;
            let stored=sheet.viewports.iter_mut().find(|v|v.id==viewport.id).ok_or("Вид отсутствует в выбранном листе")?;
            *stored=viewport;
        }
        sheet.paper=if self.drawing_sheets_ui.paper_index==5 {
            PaperFormat::Custom{width_mm:self.sheets_number(cx,ids!(ss_custom_width))?,height_mm:self.sheets_number(cx,ids!(ss_custom_height))?}
        }else{
            PaperFormat::Iso{size:match self.drawing_sheets_ui.paper_index {0=>IsoPaperSize::A4,1=>IsoPaperSize::A3,2=>IsoPaperSize::A2,3=>IsoPaperSize::A1,_=>IsoPaperSize::A0},
                orientation:if self.drawing_sheets_ui.orientation_index==0{PaperOrientation::Portrait}else{PaperOrientation::Landscape}}
        };
        let (width,height)=paper_dimensions(&sheet.paper);
        let border_edit=if self.drawing_sheets_ui.border_dirty{Some(self.sheets_number(cx,ids!(ss_border_mm))?)}else{None};
        if border_edit.is_some_and(|border|border<0.||width<=2.*border||height<=2.*border){return Err("Поля рамки должны оставлять положительную область листа".into())}
        let document=self.document.as_ref().ok_or("Нет Document")?;
        let existing=sheet.template_id.and_then(|id|document.sheet_state().templates.get(&id));
        let mut commands=Vec::new();
        let paper_changed=self.drawing_sheets_ui.sheet_draft.as_ref().is_some_and(|old|old.paper!=sheet.paper);
        if sheet.decoration==SheetDecoration::GenerateAiRevitFrame && (border_edit.is_some()||paper_changed||existing.is_none()) {
            let id=document.next_sheet_template_id();
            let mut template=existing.cloned().unwrap_or_else(||default_template(id,width,height,border_edit.unwrap_or(10.)));
            template.id=id; // New template preserves other sheets and historical templates.
            if let Some(border)=border_edit{
                let style=template.border.as_ref().map_or_else(black_print_style,|b|b.style);
                template.border=Some(SheetBorder{margins:PaperMargins{left_mm:border,right_mm:border,top_mm:border,bottom_mm:border},style});
            }
            let margins=template.border.as_ref().map(|b|b.margins).unwrap_or(PaperMargins{left_mm:0.,right_mm:0.,top_mm:0.,bottom_mm:0.});
            if width<=margins.left_mm+margins.right_mm||height<=margins.bottom_mm+margins.top_mm{return Err("Рамка не помещается в выбранный формат".into())}
            if let Some(rect)=&mut template.title_block_rect_mm{
                rect.width_mm=rect.width_mm.min(width-margins.left_mm-margins.right_mm);
                rect.height_mm=rect.height_mm.min(height-margins.bottom_mm-margins.top_mm);
                rect.x_mm=rect.x_mm.clamp(margins.left_mm,(width-margins.right_mm-rect.width_mm).max(margins.left_mm));
                rect.y_mm=rect.y_mm.clamp(margins.bottom_mm,(height-margins.top_mm-rect.height_mm).max(margins.bottom_mm));
            }
            sheet.template_id=Some(id);
            commands.push(SheetCommand::UpsertTemplate{template});
        } else if paper_changed {
            sheet.template_id=None;
        }
        commands.push(SheetCommand::UpsertSheet{sheet});
        self.sheets_commit(cx,commands)
    }

    fn sheets_number(&self,cx:&mut Cx,path:&[LiveId])->Result<f64,String> {
        let text=self.ui.text_input(cx,path).text();
        let value=text.trim().replace(',',".").parse::<f64>().map_err(|_|format!("Некорректное число: {text}"))?;
        if !value.is_finite(){return Err("Число должно быть конечным".into())}
        Ok(value)
    }

    fn sheets_viewport_value(&self,cx:&mut Cx)->Result<SheetViewport,String> {
        self.sheets_require_editor()?;
        let mut viewport=self.drawing_sheets_ui.viewport_draft.clone().ok_or("Выберите вид")?;
        viewport.name=self.ui.text_input(cx,ids!(ss_viewport_name)).text();
        viewport.caption=self.ui.text_input(cx,ids!(ss_viewport_caption)).text();
        viewport.rect_mm=PaperRect{x_mm:self.sheets_number(cx,ids!(ss_viewport_x))?,y_mm:self.sheets_number(cx,ids!(ss_viewport_y))?,
            width_mm:self.sheets_number(cx,ids!(ss_viewport_width))?,height_mm:self.sheets_number(cx,ids!(ss_viewport_height))?};
        viewport.scale_denominator = parse_sheet_scale(&self.ui.text_input(cx, ids!(ss_scale_denominator)).text())?;
        viewport.model_center_m=SheetPoint::new(self.sheets_number(cx,ids!(ss_center_x))?,self.sheets_number(cx,ids!(ss_center_y))?);
        viewport.rotation_rad=self.sheets_number(cx,ids!(ss_rotation))?.to_radians();
        viewport.scale_locked=self.ui.check_box(cx,ids!(ss_scale_locked)).active(cx);
        let layers=self.ui.text_input(cx,ids!(ss_visible_layers)).text();
        viewport.hidden_layer_ids=layers.split(',').map(str::trim).filter(|s|!s.is_empty()).map(|s|{
            let raw=s.parse::<u64>().map_err(|_|"Нужны десятичные ID слоёв через запятую")?;
            if raw==0{return Err("ID слоя должен быть ненулевым")}
            Ok(drafting_core::LayerId::new(raw))
        }).collect::<Result<Vec<_>,_>>()?;
        viewport.hidden_layer_ids.sort();viewport.hidden_layer_ids.dedup();
        Ok(viewport)
    }

    fn sheets_apply_viewport(&mut self,cx:&mut Cx)->Result<(),String>{
        if self.drawing_sheets_ui.sheet_dirty{return self.sheets_apply_sheet(cx)}
        let viewport=self.sheets_viewport_value(cx)?;
        let sheet_id=self.drawing_sheets_ui.selected_sheet.ok_or("Выберите лист")?;
        self.sheets_commit(cx,vec![SheetCommand::UpsertViewport{sheet_id,viewport}])
    }

    fn sheets_refresh_paper_text(&mut self, cx: &mut Cx) {
        let mut labels = vec!["Новая надпись".to_string()];
        self.drawing_sheets_ui.paper_text_ids.clear();
        if let Some(sheet) = &self.drawing_sheets_ui.sheet_draft {
            for annotation in &sheet.annotations {
                if let PaperAnnotation::Text { id, text, .. } = annotation {
                    let first_line = text.lines().map(str::trim).find(|line| !line.is_empty())
                        .unwrap_or("пустая надпись");
                    let caption: String = first_line.chars().take(32).collect();
                    self.drawing_sheets_ui.paper_text_ids.push(*id);
                    labels.push(format!("Надпись {id} · {caption}"));
                }
            }
        }
        self.ui.drop_down(cx, ids!(ss_paper_text_selector)).set_labels(cx, labels);
        let _ = self.sheets_load_paper_text(cx, 0);
    }

    fn sheets_load_paper_text(&mut self, cx: &mut Cx, index: usize) -> Result<(), String> {
        let (edit, text, values, status) = if let Some(position) = index.checked_sub(1) {
            self.sheets_require_editor()?;
            let binding = self.sheets_binding().ok_or("Нет Document")?;
            let sheet_id = self.drawing_sheets_ui.selected_sheet.ok_or("Выберите лист")?;
            let annotation_id = *self.drawing_sheets_ui.paper_text_ids.get(position)
                .ok_or("Выберите надпись на текущем листе")?;
            let sheet = self.document.as_ref().and_then(|document| document.sheet_state().sheets.get(&sheet_id))
                .ok_or("Выберите лист")?;
            let Some(PaperAnnotation::Text { origin_mm, text, height_mm, rotation_rad, .. }) =
                sheet.annotations.iter().find(|annotation| annotation.id() == annotation_id)
            else {
                return Err("Надпись отсутствует на текущем листе. Обновите список.".into());
            };
            let edit = PaperTextEdit { binding, sheet_id, annotation_id };
            (Some(edit), text.clone(), [origin_mm.x, origin_mm.y, *height_mm, rotation_rad.to_degrees()],
                format!("Выбрана надпись {annotation_id}"))
        } else {
            (None, String::new(), [15.0, 55.0, 4.0, 0.0], String::new())
        };
        let editing = edit.is_some();
        self.drawing_sheets_ui.paper_text_edit = edit;
        self.ui.drop_down(cx, ids!(ss_paper_text_selector)).set_selected_item(cx, index);
        self.ui.text_input(cx, ids!(ss_paper_text)).set_text(cx, &text);
        for (path, value) in [ids!(ss_paper_text_x), ids!(ss_paper_text_y),
            ids!(ss_paper_text_height), ids!(ss_paper_text_angle)].into_iter().zip(values)
        {
            self.ui.text_input(cx, path).set_text(cx, &value.to_string());
        }
        self.ui.button(cx, ids!(ss_add_paper_text))
            .set_enabled(cx, !editing && self.drawing_sheets_ui.selected_sheet.is_some());
        self.ui.button(cx, ids!(ss_apply_paper_text)).set_enabled(cx, editing);
        self.ui.label(cx, ids!(ss_paper_text_status)).set_text(cx, &status);
        Ok(())
    }

    fn sheets_save_paper_text(&mut self, cx: &mut Cx, editing: bool) -> Result<String, String> {
        self.sheets_require_editor()?;
        if self.drawing_sheets_ui.sheet_dirty || self.drawing_sheets_ui.viewport_dirty {
            return Err("Сначала примените параметры листа и вида".into());
        }
        let sheet_id = self.drawing_sheets_ui.selected_sheet.ok_or("Выберите лист")?;
        let document = self.document.as_ref().ok_or("Нет Document")?;
        let (id, color_rgb) = if editing {
            let edit = self.drawing_sheets_ui.paper_text_edit.as_ref().ok_or("Выберите надпись для правки")?;
            if edit.sheet_id != sheet_id || self.sheets_binding().as_ref() != Some(&edit.binding) {
                return Err("Лист или Document изменился. Выберите надпись заново.".into());
            }
            let current = document.sheet_state().sheets.get(&sheet_id).and_then(|sheet|
                sheet.annotations.iter().find(|annotation| annotation.id() == edit.annotation_id));
            let Some(PaperAnnotation::Text { id, color_rgb, .. }) = current else {
                return Err("Надпись отсутствует на текущем листе. Обновите список.".into());
            };
            (*id, *color_rgb)
        } else {
            if self.drawing_sheets_ui.paper_text_edit.is_some() {
                return Err("Выберите «Новая надпись», чтобы добавить текст.".into());
            }
            (document.next_paper_annotation_id(), [0.0; 3])
        };
        let text = self.ui.text_input(cx, ids!(ss_paper_text)).text();
        if text.trim().is_empty() {
            return Err("Введите текст надписи".into());
        }
        let annotation = PaperAnnotation::Text {
            id,
            origin_mm: SheetPoint::new(self.sheets_number(cx, ids!(ss_paper_text_x))?,
                self.sheets_number(cx, ids!(ss_paper_text_y))?),
            text,
            height_mm: self.sheets_number(cx, ids!(ss_paper_text_height))?,
            rotation_rad: self.sheets_number(cx, ids!(ss_paper_text_angle))?.to_radians(),
            color_rgb,
        };
        self.sheets_commit(cx, vec![SheetCommand::UpsertAnnotation { sheet_id, annotation }])?;
        if editing {
            if let Some(position) = self.drawing_sheets_ui.paper_text_ids.iter().position(|value| *value == id) {
                let _ = self.sheets_load_paper_text(cx, position + 1);
            }
            Ok(format!("Надпись {id} обновлена"))
        } else {
            Ok(format!("Надпись {id} добавлена на лист"))
        }
    }

    fn sheets_refresh_tables(&mut self, cx: &mut Cx) {
        let mut labels = vec!["Новая таблица".to_string()];
        self.drawing_sheets_ui.paper_tables.clear();
        if let Some(sheet) = &self.drawing_sheets_ui.sheet_draft {
            for row in &sheet.annotations {
                if let PaperAnnotation::Table { id, cells, .. } = row {
                    self.drawing_sheets_ui.paper_tables.push(*id);
                    labels.push(format!("Таблица {id} · {}×{}", cells.len(), cells[0].len()));
                }
            }
        }
        let index = self.drawing_sheets_ui.paper_tables.iter()
            .position(|id| Some(*id)==self.drawing_sheets_ui.selected_table).map_or(0, |n| n+1);
        let choices = self.ui.drop_down(cx, ids!(ss_table_selector));
        choices.set_labels(cx,labels);
        choices.set_selected_item(cx,index);
        self.sheets_load_table(cx,index);
    }

    fn sheets_load_table(&mut self, cx: &mut Cx, index: usize) {
        self.drawing_sheets_ui.selected_table = index.checked_sub(1)
            .and_then(|i| self.drawing_sheets_ui.paper_tables.get(i)).copied();
        let table = self.drawing_sheets_ui.sheet_draft.as_ref().and_then(|sheet| sheet.annotations.iter()
            .find(|item| Some(item.id()) == self.drawing_sheets_ui.selected_table));
        if let Some(PaperAnnotation::Table { origin_mm, column_widths_mm, cells, .. }) = table {
            self.ui.text_input(cx,ids!(ss_table_tsv)).set_text(cx,&to_excel_tsv(cells).unwrap_or_default());
            self.ui.text_input(cx,ids!(ss_table_x)).set_text(cx,&origin_mm.x.to_string());
            self.ui.text_input(cx,ids!(ss_table_y)).set_text(cx,&origin_mm.y.to_string());
            self.ui.text_input(cx,ids!(ss_table_width)).set_text(cx,&column_widths_mm.iter().sum::<f64>().to_string());
        } else {
            self.ui.text_input(cx,ids!(ss_table_tsv)).set_text(cx,"");
        }
        self.ui.label(cx,ids!(ss_table_status)).set_text(cx,"");
    }

    fn sheets_apply_table(&mut self, cx: &mut Cx) -> Result<String,String> {
        self.sheets_require_editor()?;
        let sheet=self.drawing_sheets_ui.sheet_draft.as_ref().ok_or("Выберите лист")?;
        let document=self.document.as_ref().ok_or("Нет Document")?;
        let cells=parse_excel_tsv(&self.ui.text_input(cx,ids!(ss_table_tsv)).text())?;
        let origin_mm=SheetPoint::new(self.sheets_number(cx,ids!(ss_table_x))?, self.sheets_number(cx,ids!(ss_table_y))?);
        let width=self.sheets_number(cx,ids!(ss_table_width))?;
        if !width.is_finite() || width <= 0.0 { return Err("Ширина таблицы должна быть положительной".into()) }
        let columns=cells[0].len();
        let current=sheet.annotations.iter().find(|item| Some(item.id()) == self.drawing_sheets_ui.selected_table);
        let text_height_mm=match current { Some(PaperAnnotation::Table {text_height_mm,..})=>*text_height_mm, _=>2.5 };
        let row_heights_mm=cells.iter().map(|row| {
            let lines=row.iter().map(|value|value.split('\n').count()).max().unwrap_or(1);
            (2.0 + lines as f64 * text_height_mm * 1.3).max(7.0)
        }).collect::<Vec<_>>();
        let (id,column_widths_mm,row_heights_mm,style)=match current {
            Some(PaperAnnotation::Table {id,column_widths_mm,row_heights_mm:previous,style,..}) => {
                let old_width=column_widths_mm.iter().sum::<f64>();
                let widths=if columns==column_widths_mm.len() { column_widths_mm.iter().map(|v|v*width/old_width).collect() }
                    else {vec![width/columns as f64;columns]};
                let heights=if previous.len()==row_heights_mm.len() { previous.iter().zip(&row_heights_mm).map(|(a,b)|a.max(*b)).collect() }
                    else { row_heights_mm };
                (*id,widths,heights,*style)
            }
            _ => (document.next_paper_annotation_id(),vec![width/columns as f64;columns],row_heights_mm,black_print_style()),
        };
        let rows=cells.len();
        let annotation=PaperAnnotation::Table {id,origin_mm,column_widths_mm,row_heights_mm,cells,text_height_mm,style};
        let sheet_id=sheet.id;
        self.sheets_commit(cx,vec![SheetCommand::UpsertAnnotation {sheet_id,annotation}])?;
        self.drawing_sheets_ui.selected_table=Some(id);
        self.sheets_refresh_tables(cx);
        Ok(format!("Таблица {id} сохранена · {rows}×{columns}"))
    }

    fn sheets_copy_table(&self, cx: &mut Cx) -> Result<String,String> {
        let table=self.drawing_sheets_ui.sheet_draft.as_ref().and_then(|s| s.annotations.iter()
            .find(|a| Some(a.id()) == self.drawing_sheets_ui.selected_table));
        let Some(PaperAnnotation::Table {cells,..})=table else {return Err("Выберите сохранённую таблицу".into())};
        write_table_clipboard(cx,self.ui.text_input(cx,ids!(ss_table_tsv)),cells)?;
        Ok(format!("TSV готов · {}×{}",cells.len(),cells[0].len()))
    }

    fn sheets_fit_model(&mut self, cx: &mut Cx) -> Result<(), String> {
        if self.drawing_sheets_ui.sheet_dirty || self.drawing_sheets_ui.viewport_dirty {
            return Err("Сначала примените параметры листа и вида".into());
        }
        let sheet_id = self.drawing_sheets_ui.selected_sheet.ok_or("Выберите лист")?;
        let mut viewport = self.drawing_sheets_ui.viewport_draft.clone().ok_or("Выберите вид")?;
        let document = self.document.as_ref().ok_or("Нет Document")?;
        let source = &document.sheet_state().saved_views.get(&viewport.saved_view_id)
            .ok_or("Источник вида отсутствует")?.source;
        let resolved = SheetSourceResolver::resolve(document, source).map_err(|e| e.to_string())?;
        let bounds = resolved.snapshot.bounds(true).map_err(|e| e.to_string())?
            .ok_or("В источнике нет видимой геометрии")?;
        viewport.model_center_m = SheetPoint::new(
            (bounds.min.x + bounds.max.x) * 0.5, (bounds.min.y + bounds.max.y) * 0.5);
        if !viewport.scale_locked {
            let (sin, cos) = viewport.rotation_rad.sin_cos();
            let width = bounds.max.x - bounds.min.x;
            let height = bounds.max.y - bounds.min.y;
            let projected_width = width * cos.abs() + height * sin.abs();
            let projected_height = width * sin.abs() + height * cos.abs();
            viewport.scale_denominator = (1000.0 * projected_width / (viewport.rect_mm.width_mm * 0.9))
                .max(1000.0 * projected_height / (viewport.rect_mm.height_mm * 0.9))
                .max(1.0e-6);
        }
        self.sheets_commit(cx, vec![SheetCommand::UpsertViewport { sheet_id, viewport }])
    }

    fn sheets_refresh_preview(&mut self,cx:&mut Cx) {
        let binding=self.sheets_binding();
        if binding!=self.drawing_sheets_ui.compiled_binding {
            let result=self.document.as_ref().map(|document| {
                bundled_sheet_fonts().and_then(|fonts| {
                    compile_sheets_with_fonts(document.sheet_state(), document, fonts)
                        .map(|compiled| compiled.compiled).map_err(|error| error.to_string())
                })
            });
            self.drawing_sheets_ui.compiled=None;
            self.drawing_sheets_ui.compiled_binding=binding.clone();
            match result {
                Some(Ok(compiled))=>self.drawing_sheets_ui.compiled=Some(compiled),
                Some(Err(error))=>{
                    self.ui.text_input(cx,ids!(ss_loss_report)).set_text(cx,&format!("Компиляция текущего Document не выполнена:\n{error}"));
                    self.sheets_status(cx,error.to_string());
                }
                None=>{self.ui.text_input(cx,ids!(ss_loss_report)).set_text(cx,"Нет Document; отчёт о потерях недоступен.");},
            }
            self.drawing_sheets_ui.render_key=None;
        }
        let id=self.drawing_sheets_ui.selected_sheet;
        let dimensions=self.drawing_sheets_ui.dimensions;
        let key=format!("{binding:?}:{id:?}:{:?}:{dimensions:?}:{:?}",self.drawing_sheets_ui.selected_viewport,
            self.drawing_sheets_ui.paper_camera);
        if self.drawing_sheets_ui.render_key.as_ref()==Some(&key){return}
        self.drawing_sheets_ui.render_key=Some(key);
        let page=self.drawing_sheets_ui.compiled.as_ref().and_then(|c|c.pages.iter().find(|p|Some(p.sheet_id)==id));
        let selected=if self.drawing_sheets_ui.drag.is_some(){self.drawing_sheets_ui.viewport_draft.as_ref()}else{
            self.document.as_ref().and_then(|d|id.and_then(|id|d.sheet_state().sheets.get(&id)))
                .and_then(|s|s.viewports.iter().find(|v|Some(v.id)==self.drawing_sheets_ui.selected_viewport))
        };
        self.drawing_sheets_ui.render_generation=self.drawing_sheets_ui.render_generation.saturating_add(1);
        let preview=page.map(|page|crate::drawing_sheets_render::preview_frame_with_camera(page,selected,dimensions[0],dimensions[1],
            binding.as_ref().map_or(0,|b|b.revision),self.drawing_sheets_ui.render_generation,
            self.drawing_sheets_ui.paper_camera));
        match preview {
            Some(Ok(PreviewFrame{frame,transform,limitations}))=>{
                self.drawing_sheets_ui.transform=Some(transform);
                if let Some(mut canvas)=self.ui.drafting_canvas(cx,ids!(ss_canvas)).borrow_mut(){canvas.set_frame(cx,frame)}
                let losses=self.drawing_sheets_ui.compiled.as_ref().map(|c|c.losses.as_slice()).unwrap_or(&[]);
                let mut text=loss_report_text(losses);
                if !limitations.is_empty(){text.push_str("\nПредпросмотр:\n");text.push_str(&limitations.join("\n"));}
                self.ui.text_input(cx,ids!(ss_loss_report)).set_text(cx,&text);
            }
            Some(Err(error))=>{
                let losses=self.drawing_sheets_ui.compiled.as_ref().map(|c|c.losses.as_slice()).unwrap_or(&[]);
                self.ui.text_input(cx,ids!(ss_loss_report)).set_text(cx,&format!("{}\nПредпросмотр недоступен: {error}",loss_report_text(losses)));
                self.sheets_status(cx,error);self.sheets_clear_canvas(cx);
            }
            None=>{
                if self.drawing_sheets_ui.compiled.is_some(){self.ui.text_input(cx,ids!(ss_loss_report)).set_text(cx,"Лист отсутствует в текущем Document; отчёт о потерях для него недоступен.");}
                self.sheets_clear_canvas(cx);
            }
        }
    }

    fn sheets_clear_canvas(&mut self,cx:&mut Cx){
        self.drawing_sheets_ui.transform=None;
        if let Some(mut canvas)=self.ui.drafting_canvas(cx,ids!(ss_canvas)).borrow_mut(){
            if !canvas.frame.snapshot_token.is_empty()||!canvas.frame.analysis.triangles.is_empty()||!canvas.frame.analysis.segments.is_empty()||!canvas.frame.analysis.labels.is_empty(){canvas.set_frame(cx,CanvasFrame::default())}
        }
    }

    fn sheets_export_pdf(&mut self,cx:&mut Cx,mode:SheetPdfPages)->Result<(),String>{
        if self.drawing_sheets_ui.sheet_dirty||self.drawing_sheets_ui.viewport_dirty{return Err("Сначала примените изменения или обновите редактор".into())}
        let path=self.ui.text_input(cx,ids!(ss_pdf_path)).text();
        if !Path::new(&path).extension().is_some_and(|e|e.eq_ignore_ascii_case("pdf")){return Err("Путь должен оканчиваться .pdf".into())}
        let allow_lossy=self.ui.check_box(cx,ids!(ss_allow_lossy_pdf)).active(cx);
        let document=self.document.as_ref().ok_or("Нет Document")?;
        // Subsets clone paper records only; geometry still resolves from this Document.
        let subset = match mode {
            SheetPdfPages::All => None,
            SheetPdfPages::Current => Some(BTreeSet::from([self.drawing_sheets_ui.selected_sheet.ok_or("Выберите лист")?])),
            SheetPdfPages::Selected => {
                let positions = self.ui.text_input(cx, ids!(ss_pdf_pages)).text();
                let ids = positions.split(',').map(|value| {
                    let position = value.trim().parse::<usize>().ok().and_then(|number| number.checked_sub(1))
                        .ok_or("Укажите позиции листов через запятую, начиная с 1")?;
                    self.drawing_sheets_ui.sheet_ids.get(position).copied().ok_or("Позиция листа вне списка")
                }).collect::<Result<BTreeSet<_>, _>>()?;
                Some(ids)
            }
        };
        let selected = subset.map(|ids| {
            let mut state=document.sheet_state().clone();
            state.sheets.retain(|key,_|ids.contains(key));
            state
        });
        let state = selected.as_ref().unwrap_or_else(|| document.sheet_state());
        let result = export_pdf_with_fonts(state, document, &PdfOptions { allow_lossy }, bundled_sheet_fonts()?);
        match result {
            Ok(result)=>{
                let export = result.export;
                let output=crate::file_guard::FilePolicy::from_environment()?.write_new(Path::new(&path),&export.bytes)?;
                self.ui.text_input(cx,ids!(ss_loss_report)).set_text(cx,&loss_report_text(&export.losses));
                self.sheets_status(cx,format!("PDF {:?} · {} стр. · {} · SHA-256 {} · привязка {}",export.status,
                    export.page_count,output.display(),export.pdf_sha256,result.receipt_sha256));
                Ok(())
            }
            Err(SheetsError::LossRefused{losses})=>{
                self.ui.text_input(cx,ids!(ss_loss_report)).set_text(cx,&loss_report_text(&losses));
                Err("PDF не записан: есть потери. Изучите отчёт; частичный выпуск разрешается отдельно.".into())
            }
            Err(error)=>Err(error.to_string()),
        }
    }

    pub(super) fn handle_drawing_sheets_actions(&mut self,cx:&mut Cx,actions:&Actions){
        if self.ui.button(cx,ids!(ss_dwg_tab)).clicked(actions){
            self.drawing_sheets_set_active(cx,true);
            self.drawing_sheets_ui.dwg_active = true;
            self.drawing_sheets_apply_visibility(cx);
            self.sheets_refresh_acadsharp_drawing(cx);
            if !self.sheets_resume_mss_dwg_draft(cx) {
                self.sheets_status(cx,"Просмотр DWG работает с временными данными; Document изменится только после импорта.");
            }
            return;
        }
        if self.ui.button(cx,ids!(ss_model_tab)).clicked(actions){self.drawing_sheets_set_active(cx,false);return}
        if self.ui.button(cx,ids!(ss_new_sheet)).clicked(actions){
            if self.drawing_sheets_ui.sheet_dirty||self.drawing_sheets_ui.viewport_dirty {
                self.sheets_status(cx,"Сначала примените изменения или обновите редактор");return;
            }
            if let Err(error)=self.sheets_new(cx){self.sheets_status(cx,error)}return;
        }
        for (slot,path) in [ids!(ss_tab_0),ids!(ss_tab_1),ids!(ss_tab_2)].into_iter().enumerate(){
            if self.ui.button(cx,path).clicked(actions){
                let chosen=self.drawing_sheets_ui.sheet_ids.get(self.drawing_sheets_ui.page*3+slot).copied();
                if (self.drawing_sheets_ui.sheet_dirty||self.drawing_sheets_ui.viewport_dirty)&&chosen!=self.drawing_sheets_ui.selected_sheet{self.sheets_status(cx,"Примените текущий черновик перед сменой листа");return}
                if let Some(id)=chosen{
                    if self.drawing_sheets_ui.selected_sheet!=Some(id){self.drawing_sheets_ui.selected_viewport=None;}
                    self.drawing_sheets_ui.selected_sheet=Some(id);
                    self.drawing_sheets_set_active(cx,true);
                }return;
            }
        }
        for (path,next) in [(ids!(ss_tab_prev),false),(ids!(ss_tab_next),true)]{
            if self.ui.button(cx,path).clicked(actions){
                if next{self.drawing_sheets_ui.page=self.drawing_sheets_ui.page.saturating_add(1)}else{self.drawing_sheets_ui.page=self.drawing_sheets_ui.page.saturating_sub(1)}
                self.sheets_refresh_tabs(cx);return;
            }
        }
        if !self.drawing_sheets_ui.active{return}
        if [ids!(workspace_3d),ids!(workspace_2d),ids!(workspace_engineering),ids!(workspace_circular),
            ids!(workspace_foundation_structural),ids!(workspace_structural_configurator),ids!(workspace_geo_foundation)]
            .into_iter().any(|path|self.ui.button(cx,path).clicked(actions)){
            self.drawing_sheets_set_active(cx,false);return;
        }
        if self.drawing_sheets_ui.dwg_active {
            self.sheets_dwg_workspace_actions(cx, actions);
            return;
        }
        if self.ui.button(cx,ids!(ss_reload)).clicked(actions){self.sheets_reload(cx);return}
        if let Some(index) = self.ui.drop_down(cx, ids!(ss_paper_pan_mode)).selected(actions) {
            self.drawing_sheets_ui.pan_model = index == 1;
            self.drawing_sheets_ui.paper_pan = None;
        }
        if self.ui.button(cx, ids!(ss_sheet_fit)).clicked(actions) {
            self.drawing_sheets_ui.paper_camera = None;
            self.sheets_refresh_preview(cx);
            return;
        }
        if self.ui.button(cx, ids!(ss_sheet_focus_view)).clicked(actions) {
            if let (Some(viewport), Some(sheet)) = (&self.drawing_sheets_ui.viewport_draft, &self.drawing_sheets_ui.sheet_draft) {
                let (w, h) = paper_dimensions(&sheet.paper);
                let scale = (w / viewport.rect_mm.width_mm).min(h / viewport.rect_mm.height_mm) * 0.86;
                self.drawing_sheets_ui.paper_camera = Some((viewport.rect_mm.center(), scale.clamp(1.0, 16.0)));
                self.sheets_refresh_preview(cx);
            }
            return;
        }
        let zoom_in = self.ui.button(cx, ids!(ss_sheet_zoom_in)).clicked(actions);
        let zoom_out = self.ui.button(cx, ids!(ss_sheet_zoom_out)).clicked(actions);
        if zoom_in || zoom_out {
            self.sheets_zoom_paper(cx, if zoom_in { 2.0 } else { 0.5 }, None);
            return;
        }
        let sheet_changed=[ids!(ss_sheet_number),ids!(ss_sheet_title),ids!(ss_sheet_project),ids!(ss_sheet_date),ids!(ss_sheet_revision),
            ids!(ss_custom_width),ids!(ss_custom_height),ids!(ss_border_mm)].into_iter().any(|path|self.ui.text_input(cx,path).changed(actions).is_some());
        self.drawing_sheets_ui.sheet_dirty|=sheet_changed;
        self.drawing_sheets_ui.border_dirty|=self.ui.text_input(cx,ids!(ss_border_mm)).changed(actions).is_some();
        let viewport_changed=[ids!(ss_viewport_name),ids!(ss_viewport_caption),ids!(ss_viewport_x),ids!(ss_viewport_y),ids!(ss_viewport_width),ids!(ss_viewport_height),
            ids!(ss_scale_denominator),ids!(ss_center_x),ids!(ss_center_y),ids!(ss_rotation),ids!(ss_visible_layers)]
            .into_iter().any(|path|self.ui.text_input(cx,path).changed(actions).is_some())
            ||self.ui.check_box(cx,ids!(ss_scale_locked)).changed(actions).is_some();
        self.drawing_sheets_ui.viewport_dirty|=viewport_changed;
        if let Some(index)=self.ui.drop_down(cx,ids!(ss_paper_format)).selected(actions){self.drawing_sheets_ui.paper_index=index;self.drawing_sheets_ui.sheet_dirty=true}
        if let Some(index)=self.ui.drop_down(cx,ids!(ss_sheet_decoration)).selected(actions){self.drawing_sheets_ui.decoration_index=index;self.drawing_sheets_ui.sheet_dirty=true}
        if let Some(index)=self.ui.drop_down(cx,ids!(ss_orientation)).selected(actions){self.drawing_sheets_ui.orientation_index=index;self.drawing_sheets_ui.sheet_dirty=true}
        if let Some(index)=self.ui.drop_down(cx,ids!(ss_source_selector)).selected(actions){self.drawing_sheets_ui.selected_source=index}
        if let Some(index)=self.ui.drop_down(cx,ids!(ss_sheet_selector)).selected(actions){
            if self.drawing_sheets_ui.sheet_dirty||self.drawing_sheets_ui.viewport_dirty {
                self.sheets_status(cx,"Примените черновик перед сменой листа");
                if let Some(old)=self.drawing_sheets_ui.sheet_ids.iter().position(|id|Some(*id)==self.drawing_sheets_ui.selected_sheet){self.ui.drop_down(cx,ids!(ss_sheet_selector)).set_selected_item(cx,old)}
            }else if let Some(id)=self.drawing_sheets_ui.sheet_ids.get(index).copied(){self.drawing_sheets_ui.selected_sheet=Some(id);self.drawing_sheets_ui.selected_viewport=None;self.sheets_reload(cx)}return;
        }
        if let Some(index)=self.ui.drop_down(cx,ids!(ss_viewport_selector)).selected(actions){
            if self.drawing_sheets_ui.viewport_dirty {
                self.sheets_status(cx,"Примените черновик вида перед сменой выбора");
                if let Some(old)=self.drawing_sheets_ui.viewport_ids.iter().position(|id|Some(*id)==self.drawing_sheets_ui.selected_viewport){self.ui.drop_down(cx,ids!(ss_viewport_selector)).set_selected_item(cx,old)}
            }else if let Some(id)=self.drawing_sheets_ui.viewport_ids.get(index).copied(){self.drawing_sheets_ui.selected_viewport=Some(id);self.sheets_load_viewport(cx);self.drawing_sheets_ui.render_key=None;self.sheets_refresh_preview(cx)}return;
        }
        if let Some(index)=self.ui.drop_down(cx,ids!(ss_table_selector)).selected(actions) {
            self.sheets_load_table(cx,index);
            return;
        }
        if let Some(index) = self.ui.drop_down(cx, ids!(ss_paper_text_selector)).selected(actions) {
            if let Err(error) = self.sheets_load_paper_text(cx, index) {
                let _ = self.sheets_load_paper_text(cx, 0);
                self.ui.label(cx, ids!(ss_paper_text_status)).set_text(cx, &error);
            }
            return;
        }
        let paper_text_save = if self.ui.button(cx, ids!(ss_add_paper_text)).clicked(actions) {
            Some(false)
        } else if self.ui.button(cx, ids!(ss_apply_paper_text)).clicked(actions) {
            Some(true)
        } else {
            None
        };
        if let Some(editing) = paper_text_save {
            let status = self.sheets_save_paper_text(cx, editing).unwrap_or_else(|error| error);
            self.ui.label(cx, ids!(ss_paper_text_status)).set_text(cx, &status);
            self.sheets_status(cx, status);
            return;
        }
        let table_result=if self.ui.button(cx,ids!(ss_table_apply)).clicked(actions) {
            Some(self.sheets_apply_table(cx))
        } else if self.ui.button(cx,ids!(ss_table_copy)).clicked(actions) {
            Some(self.sheets_copy_table(cx))
        } else {None};
        if let Some(result)=table_result {
            self.ui.label(cx,ids!(ss_table_status)).set_text(cx,&result.unwrap_or_else(|e|e));
            return;
        }
        let add_mode = if self.ui.button(cx, ids!(ss_add_same_pair)).clicked(actions) {
            Some(ViewportAdd::SameSourcePair)
        } else if self.ui.button(cx, ids!(ss_add_pair)).clicked(actions) {
            Some(ViewportAdd::DistinctPair)
        } else if self.ui.button(cx, ids!(ss_add_viewport)).clicked(actions) {
            Some(ViewportAdd::Single)
        } else { None };
        let result=if self.ui.button(cx,ids!(ss_sheet_apply)).clicked(actions){
            Some(self.sheets_apply_sheet(cx))
        }else if self.ui.button(cx,ids!(ss_viewport_apply)).clicked(actions){
            Some(self.sheets_apply_viewport(cx))
        }else if let Some(mode) = add_mode {
            if self.drawing_sheets_ui.sheet_dirty||self.drawing_sheets_ui.viewport_dirty{Some(Err("Сначала примените текущий черновик".into()))}
            else{Some(self.sheets_add_views(cx,mode))}
        }else if self.ui.button(cx,ids!(ss_fit_model)).clicked(actions){
            Some(self.sheets_fit_model(cx))
        }else if self.ui.button(cx,ids!(ss_replace_source)).clicked(actions){
            if self.drawing_sheets_ui.sheet_dirty||self.drawing_sheets_ui.viewport_dirty{Some(Err("Сначала примените текущий черновик".into()))}
            else{Some(self.sheets_replace_source(cx))}
        }else if self.ui.button(cx,ids!(ss_print_preview)).clicked(actions){
            if self.drawing_sheets_ui.sheet_dirty||self.drawing_sheets_ui.viewport_dirty{Some(Err("Показан применённый Document. Сначала примените черновик для нового предпросмотра.".into()))}
            else{self.drawing_sheets_ui.compiled_binding=None;self.sheets_refresh_preview(cx);Some(Ok(()))}
        }else if self.ui.button(cx,ids!(ss_export_pdf)).clicked(actions){Some(self.sheets_export_pdf(cx,SheetPdfPages::Current))}
        else if self.ui.button(cx,ids!(ss_export_selected_pdf)).clicked(actions){Some(self.sheets_export_pdf(cx,SheetPdfPages::Selected))}
        else if self.ui.button(cx,ids!(ss_export_all_pdf)).clicked(actions){Some(self.sheets_export_pdf(cx,SheetPdfPages::All))}
        else{None};
        if let Some(result)=result{if let Err(error)=result{self.sheets_status(cx,error)}return}
        for action in self.ui.drafting_canvas(cx,ids!(ss_canvas)).actions(actions){self.sheets_canvas_action(cx,action)}
    }

    fn sheets_zoom_paper(&mut self, cx: &mut Cx, factor: f64, anchor: Option<SheetPoint>) {
        let Some(transform) = self.drawing_sheets_ui.transform else { return };
        let size = transform.canvas_size_px();
        let screen_center = SheetPoint::new(size.x * 0.5, size.y * 0.5);
        let Ok(center) = transform.from_screen(screen_center) else { return };
        let anchor = anchor.and_then(|point| transform.from_screen(point).ok()).unwrap_or(center);
        let old_scale = self.drawing_sheets_ui.paper_camera.map_or(1.0, |camera| camera.1);
        let scale = (old_scale * factor).clamp(0.25, 16.0);
        let ratio = old_scale / scale;
        let center = SheetPoint::new(anchor.x + (center.x - anchor.x) * ratio,
            anchor.y + (center.y - anchor.y) * ratio);
        self.drawing_sheets_ui.paper_camera = Some((center, scale));
        self.sheets_refresh_preview(cx);
    }

    fn sheets_pan(&mut self, cx: &mut Cx, phase: PointerPhase, screen: SheetPoint) {
        if phase == PointerPhase::Down {
            let Some(transform) = self.drawing_sheets_ui.transform else { return };
            let size = transform.canvas_size_px();
            let Ok(center_mm) = transform.from_screen(SheetPoint::new(size.x * 0.5, size.y * 0.5)) else { return };
            let viewport = if self.drawing_sheets_ui.pan_model {
                if self.drawing_sheets_ui.sheet_dirty || self.drawing_sheets_ui.viewport_dirty {
                    self.sheets_status(cx, "Сначала примените параметры листа и вида");
                    return;
                }
                let Some(sheet) = &self.drawing_sheets_ui.sheet_draft else { return };
                let Some(viewport) = &self.drawing_sheets_ui.viewport_draft else { return };
                let rect = viewport.rect_mm;
                if !transform.hit_viewport_rect([rect.x_mm, rect.y_mm, rect.width_mm, rect.height_mm], screen) {
                    self.sheets_status(cx, "Начните панораму внутри выбранного видового экрана");
                    return;
                }
                let Some(binding) = self.sheets_binding() else { return };
                Some((binding, sheet.id, viewport.clone()))
            } else {
                None
            };
            self.drawing_sheets_ui.paper_pan = Some(PaperPan { origin_px: screen, transform, center_mm, viewport });
            return;
        }
        if !matches!(phase, PointerPhase::Move | PointerPhase::Up) { return }
        let Some(pan) = self.drawing_sheets_ui.paper_pan.clone() else { return };
        let (Ok(from), Ok(to)) = (pan.transform.from_screen(pan.origin_px), pan.transform.from_screen(screen)) else { return };
        if phase == PointerPhase::Up {
            self.drawing_sheets_ui.paper_pan = None;
        }
        if let Some((binding, sheet_id, mut viewport)) = pan.viewport {
            if phase != PointerPhase::Up || from == to { return }
            if Some(binding) != self.sheets_binding() {
                self.sheets_status(cx, "Document изменился во время панорамы");
                return;
            }
            let (Ok(old_model), Ok(new_model)) = (transform::paper_to_model(&viewport, from),
                transform::paper_to_model(&viewport, to)) else { return };
            viewport.model_center_m.x += old_model.x - new_model.x;
            viewport.model_center_m.y += old_model.y - new_model.y;
            if let Err(error) = self.sheets_commit(cx, vec![SheetCommand::UpsertViewport { sheet_id, viewport }]) {
                self.sheets_status(cx, error);
            }
        } else {
            let scale = self.drawing_sheets_ui.paper_camera.map_or(1.0, |camera| camera.1);
            let center = SheetPoint::new(pan.center_mm.x + from.x - to.x, pan.center_mm.y + from.y - to.y);
            self.drawing_sheets_ui.paper_camera = Some((center, scale));
            self.sheets_refresh_preview(cx);
        }
    }

    fn sheets_canvas_action(&mut self,cx:&mut Cx,action:CanvasAction){
        match action{
            CanvasAction::Resize{width,height,..}=>{
                self.drawing_sheets_ui.dimensions=[width,height];self.drawing_sheets_ui.drag=None;
                self.drawing_sheets_ui.paper_pan=None;
                self.drawing_sheets_ui.render_key=None;self.sheets_refresh_preview(cx);
            }
            CanvasAction::Input(CanvasInput::Cancel)=>{self.drawing_sheets_ui.drag=None;self.drawing_sheets_ui.paper_pan=None;self.sheets_load_viewport(cx);self.drawing_sheets_ui.render_key=None;self.sheets_refresh_preview(cx)}
            CanvasAction::Input(CanvasInput::Scroll { screen, delta_y }) => {
                self.sheets_zoom_paper(cx, (-delta_y * 0.002).clamp(-0.5, 0.5).exp(), Some(screen));
            }
            CanvasAction::Input(CanvasInput::Pointer { phase, button: PointerButton::Middle, screen }) => {
                self.sheets_pan(cx, phase, screen);
            }
            CanvasAction::Input(CanvasInput::Pointer{phase,button:PointerButton::Left,screen})=>{
                match phase{
                    PointerPhase::Down=>{
                        if self.drawing_sheets_ui.sheet_dirty||self.drawing_sheets_ui.viewport_dirty{self.sheets_status(cx,"Примените поля перед перетаскиванием рамки");return}
                        if let Err(error)=self.sheets_require_editor(){self.sheets_status(cx,error);return}
                        let Some(transform)=self.drawing_sheets_ui.transform else{return};
                        let Some(sheet)=self.drawing_sheets_ui.sheet_draft.as_ref() else{return};
                        let hit=crate::drawing_sheets_render::hit_test_viewports(&transform,&sheet.viewports,screen);
                        let Some(hit)=hit else{return};
                        use crate::drawing_sheets_render::SheetViewportHit;
                        let (id,resize)=match hit{SheetViewportHit::Viewport(id)=>(id,false),SheetViewportHit::Resize(id)=>(id,true)};
                        let Some(original)=sheet.viewports.iter().find(|v|v.id==id).cloned() else{return};
                        let Ok(origin_mm)=transform.from_screen(screen)else{return};
                        self.drawing_sheets_ui.selected_viewport=Some(id);
                        self.drawing_sheets_ui.drag=Some(ViewportDrag{binding:self.sheets_binding().unwrap(),sheet_id:sheet.id,original,origin_mm,transform,resize});
                        self.sheets_load_viewport(cx);self.drawing_sheets_ui.render_key=None;self.sheets_refresh_preview(cx);
                    }
                    PointerPhase::Move|PointerPhase::Up=>{
                        let Some(drag)=self.drawing_sheets_ui.drag.clone()else{return};
                        if Some(drag.binding.clone())!=self.sheets_binding(){
                            self.drawing_sheets_ui.drag=None;self.sheets_status(cx,"Document изменён во время перетаскивания; действие отменено");return;
                        }
                        let Some(sheet)=self.drawing_sheets_ui.sheet_draft.as_ref()else{return};
                        let (w,h)=paper_dimensions(&sheet.paper);
                        let Ok(current)=drag.transform.from_screen(screen)else{return};
                        let candidate=drag_viewport(&drag.original,drag.origin_mm,current,drag.resize,w,h);
                        if phase==PointerPhase::Up{
                            self.drawing_sheets_ui.drag=None;
                            if candidate.rect_mm!=drag.original.rect_mm{
                                if let Err(error)=self.sheets_commit(cx,vec![SheetCommand::UpsertViewport{sheet_id:drag.sheet_id,viewport:candidate}]){
                                    self.sheets_load_viewport(cx);self.sheets_status(cx,error);
                                }
                            }else{self.sheets_load_viewport(cx)}
                        }else{
                            self.drawing_sheets_ui.viewport_draft=Some(candidate);
                            self.sheets_status(cx,"Предварительный контур рамки · отпускание — одна операция Undo · Esc — отмена");
                        }
                        self.drawing_sheets_ui.render_key=None;self.sheets_refresh_preview(cx);
                    }
                    _=>{}
                }
            }
            _=>{}
        }
    }

    pub(super) fn drawing_sheets_after_event(&mut self,cx:&mut Cx,event:&Event){
        let cad_binding=self.sheets_binding().map(|binding|(binding,self.drafting_current_drawing_id()));
        if self.drawing_sheets_ui.cad_binding!=cad_binding{
            self.sheets_invalidate_dwg(cx,"Document или активный чертёж изменён. Сформируйте новый отчёт DWG.");
            self.drawing_sheets_ui.cad_binding=cad_binding;
            self.sheets_refresh_acadsharp_drawing(cx);
        }
        self.sheets_poll_acadsharp(cx);
        self.sheets_poll_frame_save(cx);
        self.sheets_poll_signature_slots(cx);
        if matches!(event,Event::Startup|Event::Actions(_)|Event::Timer(_)){
            let ids:Vec<SheetId>=self.document.as_ref().map(|d|d.sheet_state().sheets.keys().copied().collect()).unwrap_or_default();
            if ids!=self.drawing_sheets_ui.sheet_ids{self.sheets_refresh_tabs(cx)}
        }
        if !self.drawing_sheets_ui.active{return}
        let dirty=self.drawing_sheets_ui.sheet_dirty||self.drawing_sheets_ui.viewport_dirty;
        if self.drawing_sheets_ui.hint_dirty!=Some(dirty){
            self.drawing_sheets_ui.hint_dirty=Some(dirty);
            self.ui.label(cx,ids!(ss_preview_hint)).set_text(cx,if dirty{
                "Есть неприменённый черновик · на холсте прежние применённые данные Document"
            }else{"Лист в мм · центр вида в м · средняя кнопка: панорама"});
        }
        if self.geo_foundation_ui.active||self.structural_configurator_ui.active||self.foundation_structural_ui.active
            ||self.circular_ui.panel.active||self.geotech_ui.active||self.drafting_ui.active_2d{
            self.drawing_sheets_set_active(cx,false);return;
        }
        if self.sheets_binding()!=self.drawing_sheets_ui.binding{
            self.drawing_sheets_ui.drag=None;
            if self.drawing_sheets_ui.sheet_dirty||self.drawing_sheets_ui.viewport_dirty{
                self.sheets_status(cx,"Document изменён. Черновик сохранён; Apply заблокирован до обновления.");
            }else{self.sheets_reload(cx)}
        }
        if matches!(event,Event::Draw(_)|Event::Actions(_)|Event::Timer(_)) {
            if self.drawing_sheets_ui.dwg_active {
                self.sheets_refresh_dwg_preview(cx);
            } else {
                self.sheets_refresh_preview(cx);
            }
            self.drawing_sheets_apply_visibility(cx);
        }
    }


}

fn drag_viewport(original:&SheetViewport,origin:SheetPoint,current:SheetPoint,resize:bool,page_w:f64,page_h:f64)->SheetViewport{
    let mut result=original.clone();
    let dx=current.x-origin.x;let dy=current.y-origin.y;
    if resize{
        let top=original.rect_mm.y_mm+original.rect_mm.height_mm;
        result.rect_mm.width_mm=(original.rect_mm.width_mm+dx).clamp(1.,(page_w-original.rect_mm.x_mm).max(1.));
        result.rect_mm.y_mm=(original.rect_mm.y_mm+dy).clamp(0.,(top-1.).max(0.));
        result.rect_mm.height_mm=top-result.rect_mm.y_mm;
    }else{
        result.rect_mm.x_mm=(original.rect_mm.x_mm+dx).clamp(0.,(page_w-original.rect_mm.width_mm).max(0.));
        result.rect_mm.y_mm=(original.rect_mm.y_mm+dy).clamp(0.,(page_h-original.rect_mm.height_mm).max(0.));
    }
    result
}

fn black_print_style()->PrintStyle{PrintStyle{color_rgb:[0.,0.,0.],line_width_mm:0.25}}
fn write_table_clipboard(cx:&mut Cx, field:TextInputRef, cells:&[Vec<String>])->Result<(),String> {
    let tsv=to_excel_tsv(cells)?;
    field.set_text(cx,&tsv);
    if std::env::var_os("MAKEPAD_HIDE_WINDOWS").is_none()
        && std::env::var_os("MAKEPAD_REMOTE_SESSION_DIR").is_none()
    {
        // Send formula-looking strings as literals to an interactive spreadsheet.
        // The private MSS transfer field keeps their original characters.
        let safe=cells.iter().map(|row|row.iter().map(|cell|{
            let content=cell.trim_start();
            let protected=content.starts_with(['=','@','\''])
                || (content.starts_with(['+','-']) && content.trim().replace(',', ".").parse::<f64>().is_err())
                || (content.starts_with('0') && content.len()>1 && content.bytes().all(|ch|ch.is_ascii_digit()));
            if protected {format!("'{cell}")} else {cell.clone()}
        }).collect::<Vec<_>>()).collect::<Vec<_>>();
        cx.copy_to_clipboard(&to_excel_tsv(&safe)?);
    }
    Ok(())
}

fn parse_sheet_scale(input: &str) -> Result<f64, String> {
    let invalid = || "Введите положительный масштаб, например 1:50 или 2:1".to_owned();
    let parse = |part: &str| {
        part.trim().replace(',', ".").parse::<f64>().ok()
            .filter(|value| value.is_finite() && *value > 0.0).ok_or_else(invalid)
    };
    let denominator = match input.split_once(':') {
        Some((paper, model)) => parse(model)? / parse(paper)?,
        None => parse(input)?,
    };
    if !(1.0e-6..=MAX_SCALE_DENOMINATOR).contains(&denominator) {
        return Err(invalid());
    }
    Ok(denominator)
}
fn parse_dwg_model_region(input: &str) -> Result<Option<DwgModelRegion>, String> {
    if input.trim().is_empty() {
        return Ok(None);
    }
    let values = input.split(';').map(|part| part.trim().replace(',', ".").parse::<f64>())
        .collect::<Result<Vec<_>, _>>().map_err(|_| "Введите четыре координаты области модели через точку с запятой")?;
    let [xmin, ymin, xmax, ymax] = values.as_slice() else {
        return Err("Введите Xmin; Ymin; Xmax; Ymax в единицах DWG".into());
    };
    DwgModelRegion { min: [*xmin, *ymin], max: [*xmax, *ymax] }.validate().map(Some)
}
fn default_template(id:SheetTemplateId,width:f64,height:f64,border:f64)->SheetTemplate{
    let block_width=150.0_f64.min(width-2.*border);
    SheetTemplate{id,name:"Simple frame (no standards certification)".into(),border:Some(SheetBorder{
        margins:PaperMargins{left_mm:border,right_mm:border,top_mm:border,bottom_mm:border},style:black_print_style()}),
        title_block_rect_mm:Some(PaperRect{x_mm:(width-border-block_width).max(border),y_mm:border,width_mm:block_width,height_mm:40.0_f64.min(height-2.*border)}),revision:0}
}
fn paper_dimensions(paper:&PaperFormat)->(f64,f64){
    let [w,h]=paper.dimensions_mm();(w,h)
}
fn paper_editor(paper:&PaperFormat)->(usize,usize,f64,f64){
    let (w,h)=paper_dimensions(paper);
    match paper{PaperFormat::Custom{..}=>(5,0,w,h),PaperFormat::Iso{size,orientation}=>(
        match size{IsoPaperSize::A4=>0,IsoPaperSize::A3=>1,IsoPaperSize::A2=>2,IsoPaperSize::A1=>3,IsoPaperSize::A0=>4},
        usize::from(matches!(orientation,PaperOrientation::Landscape)),w,h)}
}
fn loss_report_text(losses:&[SheetLoss])->String{
    if losses.is_empty(){"LOSS_REPORT: потерь компиляции не обнаружено. Нативная и нормативная приёмка не выполнена.".into()}
    else{losses.iter().map(|loss|format!("{} · sheet {:?} · viewport {:?}\n{}",loss.code,loss.sheet_id,loss.viewport_id,loss.message)).collect::<Vec<_>>().join("\n\n")}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn print_scale_ratio_keeps_paper_and_model_in_the_correct_order() {
        for (caption, denominator) in [("1:50", 50.0), ("2:1", 0.5), ("5:1", 0.2), ("1:1", 1.0)] {
            assert_eq!(parse_sheet_scale(caption).unwrap(), denominator);
            assert_eq!(scale_label(denominator), caption);
        }
        assert_eq!(parse_sheet_scale("0,5").unwrap(), 0.5);
        for invalid in ["0:1", "1:0", "2:1:2", "NaN", "-2", "1:1e20"] {
            assert!(parse_sheet_scale(invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn dwg_zoom_steps_keep_the_view_center_and_restore_the_scale() {
        let mut camera = Camera2D::new(901.0, 513.0);
        camera.center = SheetPoint::new(145.25, -203.75);
        camera.pixels_per_metre = 3.125;
        let initial = camera.clone();
        assert!(zoom_dwg_layout_center(&mut camera, DWG_LAYOUT_ZOOM_STEP));
        assert_eq!(camera.pixels_per_metre, 6.25);
        assert_eq!(camera.center, initial.center);
        assert!(zoom_dwg_layout_center(&mut camera, 1.0 / DWG_LAYOUT_ZOOM_STEP));
        assert_eq!(camera.pixels_per_metre, initial.pixels_per_metre);
        assert_eq!(camera.world_bounds(), initial.world_bounds());
        assert_eq!(camera.revision, initial.revision + 2);
    }

    #[test]
    fn acadsharp_search_reaches_late_blocks_and_prioritizes_exact_handles() {
        let choice = |handle: String, name: &str| {
            AcadSharpSpaceChoice::from(&CadSpace {
                handle,
                name: name.to_owned(),
                kind: CadSpaceKind::Block,
                layout_handle: None,
                base_point: None,
                entities: Vec::new(),
                metadata: Default::default(),
            })
        };
        let mut spaces: Vec<_> = (0..140)
            .map(|index| choice(format!("ABC{index:X}"), "Ссылка на 10B768"))
            .collect();
        spaces.push(choice("10B768".into(), "F5 Пластина для подвеса на шпильке"));
        spaces.push(choice("10B07C".into(), "F5 Лоток"));
        assert_eq!(acadsharp_space_matches(&spaces, "  F5 ПЛАСТИНА  "), (1, vec![140]));
        assert_eq!(acadsharp_space_matches(&spaces, "блок f5"), (2, vec![140, 141]));
        let (total, found) = acadsharp_space_matches(&spaces, "10b768");
        assert_eq!(total, 141);
        assert_eq!(found.len(), ACADSHARP_MATCH_LIMIT);
        assert_eq!(found[0], 140);
        assert_eq!(acadsharp_space_matches(&spaces, "missing"), (0, vec![]));
    }

    fn viewport()->SheetViewport{
        SheetViewport{id:SheetViewportId::new(4),name:"Detail".into(),caption:"Source reference".into(),saved_view_id:SavedViewId::new(3),
            rect_mm:PaperRect{x_mm:20.,y_mm:30.,width_mm:100.,height_mm:80.},
            model_center_m:SheetPoint::new(12.,-8.),scale_denominator:50.,rotation_rad:0.3,
            hidden_layer_ids:vec![drafting_core::LayerId::new(2)],scale_locked:true,print_style:black_print_style()}
    }

    #[test]
    fn paper_drag_preserves_locked_model_scale_source_and_center(){
        let source=viewport();
        let moved=drag_viewport(&source,SheetPoint::new(25.,40.),SheetPoint::new(40.,60.),false,420.,297.);
        assert_eq!(moved.rect_mm,PaperRect{x_mm:35.,y_mm:50.,width_mm:100.,height_mm:80.});
        let mut expected=source.clone();expected.rect_mm=moved.rect_mm;
        assert_eq!(moved,expected);
        // A one metre source interval still prints as 20 mm at 1:50.
        let a=drawing_sheets::transform::model_to_paper(&source,source.model_center_m).unwrap();
        let b=drawing_sheets::transform::model_to_paper(&moved,SheetPoint::new(source.model_center_m.x+1.,source.model_center_m.y)).unwrap();
        let moved_origin=drawing_sheets::transform::model_to_paper(&moved,source.model_center_m).unwrap();
        assert!(((b.x-moved_origin.x).hypot(b.y-moved_origin.y)-20.).abs()<1e-10);
        assert!((moved_origin.x-a.x-15.).abs()<1e-10);
        assert!((moved_origin.y-a.y-20.).abs()<1e-10);
    }

    #[test]
    fn lower_right_resize_keeps_top_edge_and_model_view_unchanged(){
        let source=viewport();
        let resized=drag_viewport(&source,SheetPoint::new(120.,30.),SheetPoint::new(150.,10.),true,420.,297.);
        assert_eq!(resized.rect_mm,PaperRect{x_mm:20.,y_mm:10.,width_mm:130.,height_mm:100.});
        assert_eq!(resized.rect_mm.y_mm+resized.rect_mm.height_mm,source.rect_mm.y_mm+source.rect_mm.height_mm);
        let mut expected=source;expected.rect_mm=resized.rect_mm;
        assert_eq!(resized,expected);
    }

    #[test]
    fn simple_title_block_fits_portrait_a4_and_small_custom_page(){
        for (w,h) in [(210.,297.),(100.,80.)]{
            let template=default_template(SheetTemplateId::new(1),w,h,10.);
            let rect=template.title_block_rect_mm.unwrap();
            assert!(rect.width_mm>0.&&rect.height_mm>0.);
            assert!(rect.x_mm>=10.&&rect.y_mm>=10.);
            assert!(rect.x_mm+rect.width_mm<=w-10.&&rect.y_mm+rect.height_mm<=h-10.);
        }
    }
}
