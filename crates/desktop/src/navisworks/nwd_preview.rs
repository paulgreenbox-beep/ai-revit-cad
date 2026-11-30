//! Navigation of a local NWD and editable document geometry on its calibrated XY plan.
use crate::App;
use crate::nwd_overlay::NwdOverlayWidgetRefExt;
use crate::nwd_view_cube::{FaceDirection, ViewCubeAction, ViewCubeWidgetRefExt};
use ai_cad_core::{
    Command as DocumentCommand, Document, DraftCommand, DrawingId, ImportBatch, ImportEntity,
    ImportLayer, ImportSourceSpec, UnitResolution,
};
use drafting_core::{DraftStyle, DrawingPlane, Geometry, Point2};
use makepad_widgets::*;
use serde::Deserialize;
use std::path::Path;

#[path = "nwd_navigation.rs"]
mod navigation;
use navigation::{Navigation, SectionBounds};
use navisworks_bridge::{Availability, WorkerRun};

const MAX_FRAME: u64 = 8 * 1024 * 1024;
const FRAME_WIDTH: u32 = 1280;
const FRAME_HEIGHT: u32 = 720;
const MARKUP_FORMAT: &str = "nwd_xy_markup_v1";
const MARKUP_LAYER: &str = "NWD XY";

#[derive(Default)]
pub(crate) struct NwdPreview {
    prior_visibility: Option<[bool; 8]>,
    job: Option<RenderJob>,
    frame: Option<FrameData>,
    tool: NwdTool,
    start_point: Option<([f64; 2], u64, u64)>,
    pick_marker: Option<[f64; 2]>,
    navigation: Navigation,
    section: Option<SectionBounds>,
    section_anchor: Option<[f64; 2]>,
    isolated: Vec<Vec<i32>>,
    source_sha256: Option<String>,
    model_bounds: Option<SectionBounds>,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum NwdTool {
    #[default]
    View,
    Pick,
    Line,
    SectionXy,
}

#[derive(Deserialize)]
struct FrameData {
    input_sha256: String,
    camera: String,
    filter: String,
    plan: Option<PlanCalibration>,
    pick: Option<ModelHit>,
    section_m: Option<SectionBounds>,
    section_readback: Option<SectionReadback>,
    section_segments_uv: Option<Vec<[[f64; 2]; 2]>>,
    isolated_paths: Vec<Vec<i32>>,
    document_bounds_m: Option<SectionBounds>,
}

#[derive(Deserialize)]
struct SectionReadback {
    enabled: bool,
    verified_native_readback: bool,
    #[serde(default)]
    box_face_count: u8,
}

#[derive(Deserialize)]
struct ModelHit {
    layer: Option<String>,
    display_name: Option<String>,
    class_name: Option<String>,
    index_path: Vec<i32>,
    point_m: [f64; 3],
    method: Option<String>,
    normal_world: Option<[f64; 3]>,
}

impl ModelHit {
    fn is_section_surface(
        &self,
        section: SectionBounds,
        xy_m: [f64; 2],
        isolated: &[Vec<i32>],
    ) -> bool {
        self.method.as_deref() == Some("top-com-section-triangle")
            && section.contains_surface_point(self.point_m)
            && xy_m
                .into_iter()
                .zip(self.point_m)
                .all(|(expected, actual)| (expected - actual).abs() <= 1e-7)
            && !self.index_path.is_empty()
            && self.index_path.iter().all(|segment| *segment >= 0)
            && (isolated.is_empty()
                || isolated
                    .iter()
                    .any(|ancestor| self.index_path.starts_with(ancestor)))
            && self.normal_world.is_some_and(|normal| {
                (normal.into_iter().map(|n| n * n).sum::<f64>() - 1.0).abs() <= 1e-6
            })
    }
}

#[derive(Clone, Copy, Deserialize)]
struct PlanCalibration {
    origin_m: [f64; 2],
    origin_px: [f64; 2],
    x_px: [f64; 2],
    y_px: [f64; 2],
    step_m: f64,
    projection_error_px: f64,
}

impl PlanCalibration {
    fn world_at(self, uv: [f64; 2]) -> Option<[f64; 2]> {
        let [ax, ay] = self.x_px;
        let [bx, by] = self.y_px;
        let det = ax * by - ay * bx;
        if !det.is_finite()
            || det.abs() < 64.0
            || !self.step_m.is_finite()
            || self.step_m <= 0.0
            || !self.projection_error_px.is_finite()
            || !(0.0..=6.0).contains(&self.projection_error_px)
        {
            return None;
        }
        let px = uv[0] * f64::from(FRAME_WIDTH) - self.origin_px[0];
        let py = uv[1] * f64::from(FRAME_HEIGHT) - self.origin_px[1];
        let out = [
            self.origin_m[0] + (px * by - py * bx) / det * self.step_m,
            self.origin_m[1] + (ax * py - ay * px) / det * self.step_m,
        ];
        out.iter()
            .all(|n| n.is_finite() && n.abs() <= 1e12)
            .then_some(out)
    }

    fn project(self, point: Point2) -> [f64; 2] {
        let x = (point.x - self.origin_m[0]) / self.step_m;
        let y = (point.y - self.origin_m[1]) / self.step_m;
        [
            (self.origin_px[0] + x * self.x_px[0] + y * self.y_px[0]) / f64::from(FRAME_WIDTH),
            (self.origin_px[1] + x * self.x_px[1] + y * self.y_px[1]) / f64::from(FRAME_HEIGHT),
        ]
    }

    fn verify_section_ray(self, uv: [f64; 2]) -> Option<[f64; 2]> {
        if self.projection_error_px > 2.0 {
            return None;
        }
        let [x, y] = pick_pixel(uv);
        self.world_at([
            (f64::from(x) + 0.5) / f64::from(FRAME_WIDTH),
            (f64::from(y) + 0.5) / f64::from(FRAME_HEIGHT),
        ])
    }
}

fn pick_pixel([x, y]: [f64; 2]) -> [u32; 2] {
    [
        ((x * f64::from(FRAME_WIDTH)) as u32).min(FRAME_WIDTH - 1),
        ((y * f64::from(FRAME_HEIGHT)) as u32).min(FRAME_HEIGHT - 1),
    ]
}

fn drawing_name(hash: &str) -> String {
    format!("NWD XY {hash}")
}

#[derive(Clone, Copy)]
enum MarkupDrawing {
    Bound(DrawingId),
    Legacy(DrawingId),
}

impl MarkupDrawing {
    fn id(self) -> DrawingId {
        match self {
            Self::Bound(id) | Self::Legacy(id) => id,
        }
    }
}

fn find_markup_drawing(document: &Document, hash: &str) -> Result<Option<MarkupDrawing>, String> {
    let mut bound = None;
    let mut legacy = None;
    let legacy_name = drawing_name(hash);
    for drawing in document.drawings().values().filter(|drawing| drawing.plane == DrawingPlane::default()) {
        let mut bindings = drawing.import_sources.values().filter(|asset| {
            asset.source.report.get("format").and_then(|format| format.as_str()) == Some(MARKUP_FORMAT)
        }).peekable();
        if bindings.peek().is_some() {
            if bindings.any(|asset| asset.source.sha256.eq_ignore_ascii_case(hash))
                && bound.replace(MarkupDrawing::Bound(drawing.id)).is_some()
            {
                return Err("Несколько чертежей привязаны к этой модели NWD.".into());
            }
        } else if drawing.name == legacy_name {
            legacy.get_or_insert(MarkupDrawing::Legacy(drawing.id));
        }
    }
    Ok(bound.or(legacy))
}

fn markup_batch(drawing_id: DrawingId, hash: &str, geometry: Geometry) -> ImportBatch {
    ImportBatch {
        drawing_id,
        source: ImportSourceSpec {
            name: "Navisworks NWD XY".into(),
            sha256: hash.to_ascii_lowercase(),
            unit_resolution: UnitResolution {
                declared_unit: None,
                resolved_unit: "metre".into(),
                scale_to_m: 1.0,
                decision_source: "verified_nwd_plan_calibration".into(),
            },
            report: serde_json::json!({
                "format": MARKUP_FORMAT,
                "coordinate_system": "world_xy",
                "geometry_origin": "user_authored_markup"
            }),
        },
        layers: vec![ImportLayer {
            name: MARKUP_LAYER.into(),
            visible: true,
            locked: false,
            style: DraftStyle::default(),
        }],
        entities: vec![ImportEntity {
            geometry,
            layer_name: MARKUP_LAYER.into(),
            style: DraftStyle::default(),
            source_handle: None,
        }],
    }
}

fn tray_name(key: &str) -> &str {
    match key {
        "control" => "Cable Tray Control",
        "power" => "Cable Tray Power",
        "both" => "Оба слоя",
        _ => "Вся модель",
    }
}

fn cube_view(face: FaceDirection) -> &'static str {
    match face {
        FaceDirection::Front => "front",
        FaceDirection::Back => "back",
        FaceDirection::Left => "left",
        FaceDirection::Right => "right",
        FaceDirection::Top => "top",
        FaceDirection::Bottom => "bottom",
        FaceDirection::FrontLeftTop => "front-left-top",
        FaceDirection::FrontRightTop => "front-right-top",
        FaceDirection::BackLeftTop => "back-left-top",
        FaceDirection::BackRightTop => "back-right-top",
        FaceDirection::FrontLeftBottom => "front-left-bottom",
        FaceDirection::FrontRightBottom => "front-right-bottom",
        FaceDirection::BackLeftBottom => "back-left-bottom",
        FaceDirection::BackRightBottom => "back-right-bottom",
    }
}

impl NwdPreview {
    pub(crate) fn cancel(&mut self) {
        self.job = None;
        self.navigation.cancel();
    }
}

struct RenderJob {
    worker: WorkerRun,
    pick: Option<[f64; 2]>,
    camera: String,
    filter: String,
    section: Option<SectionBounds>,
    isolated: Vec<Vec<i32>>,
}

impl RenderJob {
    fn spawn(
        source: &Path,
        camera: &str,
        filter: &str,
        pick: Option<[f64; 2]>,
        section: Option<SectionBounds>,
        isolated: &[Vec<i32>],
    ) -> Result<Self, String> {
        if !source.is_absolute()
            || !source
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("nwd"))
            || !source.is_file()
        {
            return Err("Укажите полный путь к существующему файлу .nwd.".into());
        }
        let worker = WorkerRun::spawn("frame.png", |command, output| {
            command
                .arg(source)
                .arg(output)
                .args(["hidden-view", camera, filter]);
            if let Some(uv) = pick {
                let [x, y] = pick_pixel(uv);
                command.arg(x.to_string()).arg(y.to_string());
            }
            if let Some(section) = section {
                command.args(["--section", &section.argument()]);
            }
            if !isolated.is_empty() {
                let arguments = isolated
                    .iter()
                    .map(|path| navigation::path_argument(path))
                    .collect::<Vec<_>>()
                    .join(",");
                command.args(["--isolate", &arguments]);
            }
        })?;
        eprintln!("NWD_RENDER_START pid={}", worker.pid());
        Ok(Self {
            worker,
            pick,
            camera: camera.to_string(),
            filter: filter.to_string(),
            section,
            isolated: isolated.to_vec(),
        })
    }

    fn poll(&mut self) -> Result<Option<(Vec<u8>, FrameData)>, String> {
        let unavailable = Availability::ApiUnavailable;
        match self
            .worker
            .poll("Превышено время ожидания кадра Navisworks.")?
        {
            Some(status) if status.success() => {
                self.worker
                    .log_success("NWD_RENDER_COMPLETE")
                    .map_err(|error| unavailable.message(error))?;
                let png = self
                    .worker
                    .read_bounded("frame.png", MAX_FRAME)
                    .map_err(|error| unavailable.message(error))?;
                if png.get(..24).is_none_or(|head| {
                    head[..8] != *b"\x89PNG\r\n\x1a\n"
                        || head[12..16] != *b"IHDR"
                        || head[16..20] != FRAME_WIDTH.to_be_bytes()
                        || head[20..24] != FRAME_HEIGHT.to_be_bytes()
                }) {
                    return Err(unavailable.message("Модуль Navisworks вернул неверный PNG."));
                }
                let metadata = self
                    .worker
                    .read_bounded("frame.json", MAX_FRAME)
                    .map_err(|error| unavailable.message(error))?;
                let frame: FrameData = serde_json::from_slice(&metadata).map_err(|error| {
                    unavailable.message(format_args!("Данные кадра NWD повреждены: {error}"))
                })?;
                if frame.camera != self.camera
                    || frame.filter != self.filter
                    || frame.isolated_paths != self.isolated
                    || !SectionBounds::same_request(self.section, frame.section_m)
                    || !frame.section_readback.as_ref().is_some_and(|state| {
                        state.verified_native_readback
                            && state.enabled == self.section.is_some()
                            && (!state.enabled || state.box_face_count == 6)
                    })
                    || frame.input_sha256.len() != 64
                    || !frame
                        .input_sha256
                        .bytes()
                        .all(|byte| byte.is_ascii_hexdigit())
                {
                    return Err(unavailable.message("Кадр NWD не соответствует запрошенному виду."));
                }
                if let (Some(section), Some(uv)) = (self.section, self.pick) {
                    let xy_m = frame
                        .plan
                        .and_then(|plan| plan.verify_section_ray(uv))
                        .ok_or_else(|| {
                            unavailable.message("Привязка секущего вида не подтверждена.")
                        })?;
                    if frame
                        .pick
                        .as_ref()
                        .is_some_and(|hit| !hit.is_section_surface(section, xy_m, &self.isolated))
                    {
                        return Err(unavailable
                            .message("Координаты или нормаль грани NWD не подтверждены."));
                    }
                }
                Ok(Some((png, frame)))
            }
            Some(status) => {
                Err(self
                    .worker
                    .failure("NWD_RENDER_FAILED", status, "Navisworks не вернул кадр."))
            }
            None => Ok(None),
        }
    }
}

impl App {
    pub(crate) fn nwd_preview_is_visible(&self) -> bool {
        self.nwd_preview.prior_visibility.is_some()
    }

    pub(crate) fn close_nwd_preview(&mut self, cx: &mut Cx) {
        if self.nwd_preview_is_visible() {
            self.set_nwd_preview_visible(cx, false);
        }
    }

    pub(crate) fn nwd_preview_startup(&mut self, cx: &mut Cx) {
        let path = std::env::args_os()
            .skip_while(|arg| arg != "--nwd-preview")
            .nth(1);
        if let Some(path) = path {
            self.set_nwd_preview_visible(cx, true);
            self.ui
                .text_input(cx, ids!(nwd_path))
                .set_text(cx, &path.to_string_lossy());
            self.start_nwd_preview(cx, "fit");
        }
    }

    pub(crate) fn nwd_preview_actions(&mut self, cx: &mut Cx, actions: &Actions) -> bool {
        if self.nwd_preview.prior_visibility.is_none() {
            if self
                .ui
                .button(cx, ids!(nwd_preview_toggle))
                .clicked(actions)
            {
                self.set_nwd_preview_visible(cx, true);
                return true;
            }
            return false;
        }
        if self.ui.button(cx, ids!(nwd_back)).clicked(actions) {
            self.close_nwd_preview(cx);
            return true;
        }
        if self
            .ui
            .text_input(cx, ids!(nwd_path))
            .changed(actions)
            .is_some()
        {
            self.nwd_preview.cancel();
            self.nwd_preview.tool = NwdTool::View;
            self.reset_nwd_navigation(cx);
            self.clear_nwd_frame(cx);
            self.ui
                .label(cx, ids!(nwd_status))
                .set_text(cx, "Внешняя модель NWD · просмотр");
            self.ui.redraw(cx);
        }
        if self.nwd_preview.job.is_some() || self.nwd_preview.navigation.busy() {
            return true;
        }
        let camera = self
            .nwd_preview
            .frame
            .as_ref()
            .map_or_else(|| "fit".to_string(), |frame| frame.camera.clone());
        let filter = self
            .nwd_preview
            .frame
            .as_ref()
            .map_or_else(|| "all".to_string(), |frame| frame.filter.clone());
        if self.nwd_navigation_actions(cx, actions, &camera) {
            return true;
        }
        if let Some(face) = self
            .ui
            .view_cube(cx, ids!(nwd_cube))
            .actions(actions)
            .into_iter()
            .find_map(|action| match action {
                ViewCubeAction::FaceSelected(face) => Some(face),
                _ => None,
            })
        {
            self.start_nwd_request(cx, cube_view(face), &filter, None);
            return true;
        }
        for (button, view) in [
            (ids!(nwd_fit), "fit"),
            (ids!(nwd_saved_view), "default"),
            (ids!(nwd_top), "top"),
            (ids!(nwd_bottom), "bottom"),
            (ids!(nwd_front), "front"),
            (ids!(nwd_back_view), "back"),
            (ids!(nwd_left), "left"),
            (ids!(nwd_right), "right"),
        ] {
            if self.ui.button(cx, button).clicked(actions) {
                let view = if view == "default"
                    && (self.nwd_preview.section.is_some() || !self.nwd_preview.isolated.is_empty())
                {
                    "fit"
                } else {
                    view
                };
                self.start_nwd_request(cx, view, &filter, None);
                return true;
            }
        }
        if self.ui.button(cx, ids!(nwd_line_tool)).clicked(actions) {
            if self.nwd_preview.section.is_some() {
                self.set_nwd_item(cx, "Для линии XY отключите секущий бокс.");
                return true;
            }
            self.nwd_preview.tool = NwdTool::Line;
            self.nwd_preview.start_point = None;
            self.nwd_preview.pick_marker = None;
            self.sync_nwd_overlay(cx);
            if camera != "top" {
                self.start_nwd_request(cx, "top", &filter, None);
            } else {
                self.set_nwd_item(cx, "Линия в плоскости XY. Укажите первую точку.");
            }
        } else if self.ui.button(cx, ids!(nwd_pick_tool)).clicked(actions) {
            self.nwd_preview.tool = NwdTool::Pick;
            self.nwd_preview.start_point = None;
            self.nwd_preview.pick_marker = None;
            self.sync_nwd_overlay(cx);
            if camera != "top" {
                self.start_nwd_request(cx, "top", &filter, None);
            } else {
                self.set_nwd_item(cx, self.nwd_pick_instruction());
            }
        } else if self.ui.button(cx, ids!(nwd_open_markup)).clicked(actions) {
            let drawing = self
                .nwd_preview
                .frame
                .as_ref()
                .map_or(Ok(None), |frame| self.nwd_drawing(&frame.input_sha256));
            match drawing {
                Ok(Some(id)) => {
                    if let Err(error) = self.activate_drawing(cx, id) {
                        self.set_status(cx, &error);
                    }
                }
                Ok(None) => self.set_nwd_item(cx, "Сначала постройте линию XY."),
                Err(error) => self.set_nwd_item(cx, &error),
            }
        } else if let Some(uv) = self
            .ui
            .nwd_overlay(cx, ids!(nwd_overlay_view))
            .clicked(actions)
        {
            match self.nwd_preview.tool {
                NwdTool::View => {}
                NwdTool::Line => self.draw_nwd_line(cx, uv),
                NwdTool::SectionXy => self.nwd_section_xy_click(cx, uv),
                NwdTool::Pick
                    if camera == "top"
                        && self
                            .nwd_preview
                            .frame
                            .as_ref()
                            .is_some_and(|frame| frame.plan.is_some()) =>
                {
                    self.start_nwd_request(cx, &camera, &filter, Some(uv));
                }
                NwdTool::Pick => self.set_nwd_item(
                    cx,
                    "Для выбора с полотна нужен откалиброванный вид сверху. Можно выбрать объект в дереве.",
                ),
            }
        }
        true
    }

    fn set_nwd_preview_visible(&mut self, cx: &mut Cx, visible: bool) {
        if visible != self.nwd_preview_is_visible() {
            self.sheets_fence_nwd_presentation(cx);
        }
        let main = [
            ids!(file_toolbar),
            ids!(model_toolbar),
            ids!(drafting_toolbar),
            ids!(sheets_tabs),
            ids!(workspace),
            ids!(geotech_actions),
            ids!(circular_actions),
            ids!(drafting_command_panel),
        ];
        if visible {
            self.nwd_preview.prior_visibility = Some(main.map(|id| {
                let widget = self.ui.widget(cx, id);
                let was_visible = widget.visible();
                widget.set_visible(cx, false);
                was_visible
            }));
        } else if let Some(previous) = self.nwd_preview.prior_visibility.take() {
            self.nwd_preview.cancel();
            self.nwd_preview.tool = NwdTool::View;
            self.reset_nwd_navigation(cx);
            for (id, was_visible) in main.into_iter().zip(previous) {
                self.ui.widget(cx, id).set_visible(cx, was_visible);
            }
            self.clear_nwd_frame(cx);
            self.ui
                .label(cx, ids!(nwd_status))
                .set_text(cx, "Внешняя модель NWD · просмотр");
            self.refresh_history(cx);
        }
        self.ui
            .widget(cx, ids!(nwd_workspace))
            .set_visible(cx, visible);
        self.ui.redraw(cx);
    }

    fn start_nwd_preview(&mut self, cx: &mut Cx, camera: &str) {
        self.start_nwd_request(cx, camera, "all", None);
    }

    fn start_nwd_request(
        &mut self,
        cx: &mut Cx,
        camera: &str,
        filter: &str,
        pick: Option<[f64; 2]>,
    ) {
        let path = self.ui.text_input(cx, ids!(nwd_path)).text();
        if pick.is_none() {
            self.clear_nwd_frame(cx);
        }
        let status = self.ui.label(cx, ids!(nwd_status));
        match RenderJob::spawn(
            Path::new(path.trim()),
            camera,
            filter,
            pick,
            self.nwd_preview.section,
            &self.nwd_preview.isolated,
        ) {
            Ok(job) => {
                self.nwd_preview.job = Some(job);
                self.ui
                    .nwd_overlay(cx, ids!(nwd_overlay_view))
                    .set_input_enabled(cx, false);
                status.set_text(
                    cx,
                    if pick.is_some() {
                        "Navisworks определяет выбранный элемент…"
                    } else {
                        "Navisworks строит кадр…"
                    },
                );
            }
            Err(error) => status.set_text(cx, &error),
        }
        self.ui.redraw(cx);
    }

    fn clear_nwd_frame(&mut self, cx: &mut Cx) {
        self.ui.image(cx, ids!(nwd_frame)).set_texture(cx, None);
        self.ui.widget(cx, ids!(nwd_frame)).set_visible(cx, false);
        self.nwd_preview.frame = None;
        self.nwd_preview.start_point = None;
        self.nwd_preview.pick_marker = None;
        let overlay = self.ui.nwd_overlay(cx, ids!(nwd_overlay_view));
        overlay.set_input_enabled(cx, false);
        overlay.set_segments(cx, Vec::new());
        overlay.set_box_segments(cx, Vec::new());
        self.ui.widget(cx, ids!(nwd_cube)).set_visible(cx, false);
        self.set_nwd_item(cx, "");
    }

    pub(crate) fn poll_nwd_preview(&mut self, cx: &mut Cx) {
        if !self.nwd_preview_is_visible() {
            return;
        }
        self.poll_nwd_navigation(cx);
        let Some(job) = self.nwd_preview.job.as_mut() else {
            return;
        };
        let pick = job.pick;
        let is_pick = pick.is_some();
        let result = match job.poll() {
            Ok(None) => return,
            Ok(Some((png, frame))) => {
                let image = self.ui.image(cx, ids!(nwd_frame));
                if self
                    .nwd_preview
                    .source_sha256
                    .as_ref()
                    .is_some_and(|hash| hash != &frame.input_sha256)
                {
                    self.clear_nwd_frame(cx);
                    self.reset_nwd_navigation(cx);
                    Err("Исходная модель NWD изменилась. Откройте её снова.".to_string())
                } else if image.borrow().is_some() {
                    image
                        .load_image_from_data(cx, &png)
                        .map(|_| frame)
                        .map_err(|error| {
                            Availability::ApiUnavailable
                                .message(format_args!("Не удалось показать PNG: {error:?}"))
                        })
                } else {
                    Err(Availability::ApiUnavailable
                        .message("В AI CAD недоступна панель кадра NWD."))
                }
            }
            Err(error) => Err(error),
        };
        self.nwd_preview.job = None;
        let text = match result {
            Ok(frame) => {
                self.ui.widget(cx, ids!(nwd_frame)).set_visible(cx, true);
                let new_source = self.nwd_preview.source_sha256.is_none();
                self.nwd_preview.source_sha256 = Some(frame.input_sha256.clone());
                if new_source {
                    self.open_nwd_navigation(cx, frame.document_bounds_m);
                }
                let text = match frame.isolated_paths.len() {
                    0 => "Модель NWD".to_string(),
                    1 => "Ветвь дерева".to_string(),
                    count => format!("Изолировано ветвей: {count}"),
                };
                let text = format!("{text} · {}", navigation::camera_label(&frame.camera));
                self.ui.label(cx, ids!(nwd_section_status)).set_text(
                    cx,
                    if frame.section_m.is_some() {
                        "Активны все 6 граней"
                    } else {
                        "Выключен"
                    },
                );
                if is_pick {
                    if let Some(item) = &frame.pick {
                        self.nwd_preview.pick_marker = pick;
                        let name = item
                            .display_name
                            .as_deref()
                            .filter(|name| !name.is_empty())
                            .or(item.class_name.as_deref())
                            .unwrap_or("Элемент NWD");
                        let layer = item
                            .layer
                            .as_deref()
                            .map(tray_name)
                            .unwrap_or("Другой слой");
                        let [x, y, z] = item.point_m;
                        let mut text = format!(
                            "{layer} · {name} · X {x:.3}  Y {y:.3}  Z {z:.3} м · {:?}",
                            item.index_path
                        );
                        if let Some([nx, ny, nz]) = item.normal_world {
                            text.push_str(&format!(" · Нормаль [{nx:.3}, {ny:.3}, {nz:.3}]"));
                        }
                        self.set_nwd_item(cx, &text);
                    } else {
                        self.nwd_preview.pick_marker = None;
                        self.set_nwd_item(
                            cx,
                            if self.nwd_preview.section.is_some() {
                                "На луче в пределах сечения нет грани в проверенных ветвях."
                            } else {
                                "Под курсором нет элемента."
                            },
                        );
                    }
                } else if self.nwd_preview.tool == NwdTool::Line && frame.plan.is_some() {
                    self.set_nwd_item(cx, "Линия в плоскости XY. Укажите первую точку.");
                } else if self.nwd_preview.tool == NwdTool::Line {
                    self.set_nwd_item(cx, "Для черчения выберите откалиброванный вид сверху.");
                } else if self.nwd_preview.tool == NwdTool::SectionXy {
                    let instruction = if frame.plan.is_some() {
                        "Укажите первый угол объёма на плане."
                    } else {
                        "Для этого кадра привязка XY недоступна. Введите границы или выберите объект в дереве."
                    };
                    self.set_nwd_item(cx, instruction);
                } else if self.nwd_preview.tool == NwdTool::Pick && frame.plan.is_some() {
                    self.set_nwd_item(cx, self.nwd_pick_instruction());
                }
                self.nwd_preview.frame = Some(frame);
                Availability::Connected.message(text)
            }
            Err(error) => error,
        };
        self.sync_nwd_overlay(cx);
        self.sync_nwd_cube(cx);
        self.ui.label(cx, ids!(nwd_status)).set_text(cx, &text);
        self.ui.redraw(cx);
    }

    fn set_nwd_item(&self, cx: &mut Cx, text: &str) {
        self.ui.label(cx, ids!(nwd_item)).set_text(cx, text);
    }

    fn nwd_pick_instruction(&self) -> &'static str {
        if self.nwd_preview.section.is_none() {
            "Укажите лоток на виде сверху."
        } else if self.nwd_preview.isolated.is_empty() {
            "Укажите грань лотка сверху. Для других объектов сначала изолируйте ветвь в дереве."
        } else {
            "Укажите грань в изолированных ветвях на виде сверху."
        }
    }

    fn nwd_drawing(&self, hash: &str) -> Result<Option<DrawingId>, String> {
        let Some(document) = &self.document else {
            return Ok(None);
        };
        Ok(find_markup_drawing(document, hash)?.map(MarkupDrawing::id))
    }

    fn draw_nwd_line(&mut self, cx: &mut Cx, uv: [f64; 2]) {
        let Some(frame) = self.nwd_preview.frame.as_ref() else {
            return;
        };
        let Some(point) = frame.plan.and_then(|map| map.world_at(uv)) else {
            self.set_nwd_item(cx, "Рисовать можно в плоскости XY на виде сверху.");
            return;
        };
        let Some(revision) = self.document.as_ref().map(|document| document.revision()) else {
            self.set_nwd_item(cx, "Сначала откройте или создайте проект AI CAD.");
            return;
        };
        let Some((start, previous_generation, previous_revision)) =
            self.nwd_preview.start_point.take()
        else {
            self.nwd_preview.start_point = Some((point, self.api_document_generation, revision));
            self.sync_nwd_overlay(cx);
            self.set_nwd_item(cx, "Укажите вторую точку линии.");
            return;
        };
        self.sync_nwd_overlay(cx);
        if previous_generation != self.api_document_generation || previous_revision != revision {
            self.set_nwd_item(cx, "Проект изменился. Задайте первую точку заново.");
            return;
        }
        if (point[0] - start[0]).hypot(point[1] - start[1]) <= 1e-8 {
            self.set_nwd_item(cx, "Точки совпадают. Задайте первую точку.");
            return;
        }
        let hash = frame.input_sha256.clone();
        match self.commit_nwd_line(&hash, start, point) {
            Ok(()) => {
                self.sync_nwd_overlay(cx);
                self.set_nwd_item(
                    cx,
                    "Линия сохранена в чертеже проекта. Укажите первую точку следующей линии.",
                );
            }
            Err(error) => self.set_nwd_item(cx, &error),
        }
        self.ui.redraw(cx);
    }

    fn commit_nwd_line(
        &mut self,
        hash: &str,
        start: [f64; 2],
        end: [f64; 2],
    ) -> Result<(), String> {
        let line_id = self.next_command_id("nwd-xy-line");
        let document = self.document.as_mut().ok_or("Нет открытого проекта.")?;
        let geometry = Geometry::Line {
            start: Point2::new(start[0], start[1]),
            end: Point2::new(end[0], end[1]),
        };
        let Some(existing) = find_markup_drawing(document, hash)? else {
            return document.commit_import_as_new_drawing(
                line_id,
                drawing_name(hash),
                DrawingPlane::default(),
                |drawing_id| markup_batch(drawing_id, hash, geometry),
            ).map(|_| ()).map_err(|error| error.to_string());
        };
        let drawing_id = existing.id();
        let layer_id = document
            .drawing(drawing_id)
            .and_then(|drawing| {
                drawing
                    .layers
                    .values()
                    .filter(|layer| layer.visible && !layer.locked)
                    .min_by_key(|layer| layer.name != MARKUP_LAYER)
            })
            .map(|layer| layer.id)
            .ok_or("В чертеже NWD нет доступного слоя.")?;
        let operation = match existing {
            MarkupDrawing::Legacy(_) => DraftCommand::ImportDraftingEntities {
                batch: markup_batch(drawing_id, hash, geometry),
            },
            MarkupDrawing::Bound(_) => DraftCommand::CreateDraftEntity {
                drawing_id,
                layer_id,
                geometry,
                style: DraftStyle::default(),
            },
        };
        let mut transaction = document.begin_transaction(line_id, document.revision());
        transaction.push(DocumentCommand::Draft(operation));
        document
            .commit(transaction)
            .map_err(|error| error.to_string())?;
        Ok(())
    }

    pub(crate) fn refresh_nwd_markup_after_document_change(&mut self, cx: &mut Cx) {
        if !self.nwd_preview_is_visible() || self.nwd_preview.frame.is_none() {
            return;
        }
        self.nwd_preview.start_point = None;
        self.sync_nwd_overlay(cx);
    }

    fn sync_nwd_overlay(&self, cx: &mut Cx) {
        let overlay = self.ui.nwd_overlay(cx, ids!(nwd_overlay_view));
        let frame = self.nwd_preview.frame.as_ref();
        let mut segments = Vec::new();
        let mut box_segments = Vec::new();
        if let Some(frame) = frame {
            if let Some(edges) = &frame.section_segments_uv {
                box_segments.extend(edges.iter().take(12).copied());
            }
            if let Some(plan) = frame.plan {
                if let Some(drawing) = self
                    .nwd_drawing(&frame.input_sha256)
                    .ok()
                    .flatten()
                    .and_then(|id| self.document.as_ref()?.drawing(id))
                {
                    for entity in drawing.entities.values() {
                        if !drawing
                            .layers
                            .get(&entity.layer_id)
                            .is_some_and(|layer| layer.visible)
                        {
                            continue;
                        }
                        if let Geometry::Line { start, end } = entity.geometry {
                            segments.push([plan.project(start), plan.project(end)]);
                        }
                    }
                }
                if let Some((point, _, _)) = self.nwd_preview.start_point {
                    add_crosshair(&mut segments, plan.project(Point2::new(point[0], point[1])));
                }
                if let Some(point) = self.nwd_preview.section_anchor {
                    add_crosshair(
                        &mut box_segments,
                        plan.project(Point2::new(point[0], point[1])),
                    );
                }
            }
            if let Some(point) = self.nwd_preview.pick_marker {
                add_crosshair(&mut segments, point);
            }
        }
        overlay.set_segments(cx, segments);
        overlay.set_box_segments(cx, box_segments);
        overlay.set_input_enabled(
            cx,
            frame.is_some()
                && self.nwd_preview.job.is_none()
                && self.nwd_preview.tool != NwdTool::View,
        );
    }

    fn sync_nwd_cube(&self, cx: &mut Cx) {
        let camera = self
            .nwd_preview
            .frame
            .as_ref()
            .map(|frame| frame.camera.as_str());
        let face = camera.and_then(|camera| {
            FaceDirection::ALL
                .into_iter()
                .find(|face| cube_view(*face) == camera)
        });
        self.ui
            .widget(cx, ids!(nwd_cube))
            .set_visible(cx, face.is_some() || camera == Some("fit"));
        let (offset, up) = match face {
            Some(face) => (face.camera_offset(), face.camera_up()),
            None if camera == Some("fit") => ((1.0, 0.8, 1.0), (0.0, 1.0, 0.0)),
            None => return,
        };
        let origin = viewer_core::Vec3::new(0.0, 0.0, 0.0);
        let state = viewer_core::CameraState {
            position: viewer_core::Vec3::new(offset.0, offset.1, offset.2),
            target: origin,
            pivot: origin,
            up: viewer_core::Vec3::new(up.0, up.1, up.2),
            projection: viewer_core::CameraProjection::default(),
            vertical_fov_degrees: 45.0,
            near: 0.01,
            far: 100.0,
        };
        self.ui.view_cube(cx, ids!(nwd_cube)).set_camera(cx, state);
    }
}

fn add_crosshair(segments: &mut Vec<[[f64; 2]; 2]>, [x, y]: [f64; 2]) {
    let dx = 6.0 / f64::from(FRAME_WIDTH);
    let dy = 6.0 / f64::from(FRAME_HEIGHT);
    segments.extend([[[x - dx, y], [x + dx, y]], [[x, y - dy], [x, y + dy]]]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn section_pick_requires_a_scoped_triangle_on_the_requested_ray() {
        let box_bounds: SectionBounds = serde_json::from_value(serde_json::json!([
            100690.0, 103712.0, 18.0, 100696.0, 103717.0, 19.0
        ]))
        .unwrap();
        let calibration = PlanCalibration {
            origin_m: [100693.0, 103714.5],
            origin_px: [640.0, 360.0],
            x_px: [36.0, 0.0],
            y_px: [0.0, -36.0],
            step_m: 0.36,
            projection_error_px: 0.5,
        };
        let ray = calibration.verify_section_ray([0.5, 0.5]).unwrap();
        assert!((ray[0] - 100693.005).abs() < 1e-9);
        assert!((ray[1] - 103714.495).abs() < 1e-9);
        let mut hit: ModelHit = serde_json::from_value(serde_json::json!({
            "index_path": [10, 0, 0, 279, 0],
            "method": "top-com-section-triangle",
            "normal_world": [0.0, 0.0, 1.0],
            "point_m": [ray[0], ray[1], 18.86]
        }))
        .unwrap();
        let selected = [vec![10, 0, 0, 279]];
        assert!(hit.is_section_surface(box_bounds, ray, &selected));
        assert!(!hit.is_section_surface(box_bounds, ray, &[vec![10, 0, 0, 278]]));
        assert!(!hit.is_section_surface(box_bounds, [ray[0] + 0.01, ray[1]], &selected));
        hit.point_m[2] = 19.01;
        assert!(!hit.is_section_surface(box_bounds, ray, &selected));
        hit.point_m[2] = 18.86;
        hit.normal_world = Some([0.0, 0.0, 0.0]);
        assert!(!hit.is_section_surface(box_bounds, ray, &selected));
        hit.normal_world = Some([0.0, 0.0, 1.0]);
        hit.method = Some("top-com-triangle-edge-tolerance".into());
        assert!(!hit.is_section_surface(box_bounds, ray, &selected));
        let unverified = PlanCalibration {
            projection_error_px: 3.0,
            ..calibration
        };
        assert!(unverified.verify_section_ray([0.5, 0.5]).is_none());
    }

    #[test]
    fn nwd_markup_binding_survives_rename_and_reopen() {
        let mut document = Document::new("NWD markup binding test").unwrap();
        let hash = "f".repeat(64);
        let geometry = Geometry::Line {
            start: Point2::new(0.0, 0.0),
            end: Point2::new(1.0, 2.0),
        };
        let drawing_id = document.commit_import_as_new_drawing(
            "nwd/create",
            drawing_name(&hash),
            DrawingPlane::default(),
            |id| markup_batch(id, &hash, geometry),
        ).unwrap().created_drawings[0];
        let mut rename = document.begin_transaction("nwd/rename", document.revision());
        rename.push(DocumentCommand::Draft(DraftCommand::RenameDrawing {
            drawing_id,
            name: "Renamed annotation".into(),
        }));
        document.commit(rename).unwrap();
        let reopened = Document::from_json_str(&document.to_json_string().unwrap()).unwrap();
        assert!(matches!(find_markup_drawing(&reopened, &hash).unwrap(), Some(MarkupDrawing::Bound(id)) if id == drawing_id));
        assert!(find_markup_drawing(&reopened, &"a".repeat(64)).unwrap().is_none());
    }

    #[test]
    fn nwd_markup_legacy_title_is_only_the_fallback_without_binding() {
        let mut document = Document::new("NWD legacy markup test").unwrap();
        let hash = "f".repeat(64);
        let mut create = document.begin_transaction("nwd/create-legacy", document.revision());
        create.push(DocumentCommand::Draft(DraftCommand::CreateDrawing {
            name: drawing_name(&hash),
            plane: DrawingPlane::default(),
        }));
        let drawing_id = document.commit(create).unwrap().created_drawings[0];
        assert!(matches!(find_markup_drawing(&document, &hash).unwrap(), Some(MarkupDrawing::Legacy(id)) if id == drawing_id));

        let mut append = document.begin_transaction("nwd/add-legacy-binding", document.revision());
        append.push(DocumentCommand::Draft(DraftCommand::ImportDraftingEntities {
            batch: markup_batch(drawing_id, &hash, Geometry::Line {
                start: Point2::new(0.0, 0.0),
                end: Point2::new(1.0, 0.0),
            }),
        }));
        document.commit(append).unwrap();
        assert!(matches!(find_markup_drawing(&document, &hash).unwrap(), Some(MarkupDrawing::Bound(id)) if id == drawing_id));
    }
}
