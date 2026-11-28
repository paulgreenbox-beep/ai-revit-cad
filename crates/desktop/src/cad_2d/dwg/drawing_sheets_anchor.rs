//! DWG-backed anchor tuning, tied to a checked Model Space insertion.
use super::*;
use cad_interop::acadsharp::{AcadSharpConfig, CadDrawing};
use cad_interop::acadsharp_anchor::{
    AnchorDwgEdit, AnchorDwgRequest, AnchorDwgTarget, AnchorDwgValues,
    FastenerDwgFamily, edit_anchor_dwg,
};
use sha2::{Digest, Sha256};
use std::sync::Arc;

#[derive(Default)]
pub(super) struct NativeAnchorUi {
    pub target: Option<AnchorDwgTarget>,
    pub completed: Option<Arc<AnchorDwgEdit>>,
    pub error: Option<String>,
}

pub(super) fn equal_values(left: &AnchorDwgValues, right: &AnchorDwgValues) -> bool {
    (left.length_mm - right.length_mm).abs() <= 1e-8
        && left.width_mm == right.width_mm && left.view == right.view
}

fn source_bytes(path: &Path, target: &AnchorDwgTarget) -> Result<Vec<u8>, String> {
    let (_, bytes) = crate::file_guard::FilePolicy::from_environment()?
        .read(path, cad_interop::acadsharp::MAX_CAD_SOURCE_BYTES as u64)?;
    if bytes.len() as u64 != target.source_bytes
        || !format!("{:x}", Sha256::digest(&bytes)).eq_ignore_ascii_case(&target.source_sha256)
    {
        return Err("Исходный DWG изменился. Откройте файл заново.".into());
    }
    Ok(bytes)
}

pub(super) fn compose(
    path: &Path,
    source: &CadDrawing,
    anchor: AnchorDwgTarget,
    values: AnchorDwgValues,
    prior: Option<Arc<AnchorDwgEdit>>,
    region: DwgModelRegion,
) -> Result<(Result<CadViewportComposition, String>, Option<Arc<AnchorDwgEdit>>), String> {
    if source.source_bytes as u64 != anchor.source_bytes
        || !source.source_sha256.eq_ignore_ascii_case(&anchor.source_sha256)
    {
        return Err("Исходный DWG изменился. Откройте файл заново.".into());
    }
    if equal_values(&anchor.values, &values) {
        return Ok((compose_model_region_preview(source, region), None));
    }
    let edited = match prior.filter(|prior| {
        prior.receipt.source_sha256.eq_ignore_ascii_case(&anchor.source_sha256)
            && prior.receipt.space_handle.eq_ignore_ascii_case(&anchor.space_handle)
            && prior.receipt.insert_handle.eq_ignore_ascii_case(&anchor.insert_handle)
            && equal_values(&prior.receipt.after, &values)
    }) {
        Some(prior) => prior,
        None => {
            let bytes = source_bytes(path, &anchor)?;
            let config = AcadSharpConfig::from_env().map_err(|error| error.to_string())?;
            let request: AnchorDwgRequest = anchor.request(values);
            let root = std::env::temp_dir();
            #[cfg(windows)]
            let root = {
                use std::os::windows::ffi::OsStrExt;
                if root.canonicalize().ok().is_none_or(|path| {
                    path.as_os_str().encode_wide().count() + 48 >= 260
                }) {
                    crate::cad_2d::dwg::cad_interop_ui::conversion_root(
                        &crate::file_guard::FilePolicy::from_environment()?,
                    )?
                } else {
                    root
                }
            };
            Arc::new(edit_anchor_dwg(&config, &root, &bytes, &request).map_err(|error| error.to_string())?)
        }
    };
    Ok((compose_model_region_preview(&edited.drawing, region), Some(edited)))
}

fn json_values(values: &AnchorDwgValues) -> Value {
    json!({"length_mm": values.length_mm, "width_mm": values.width_mm, "view": values.view.label()})
}

impl App {
    pub(super) fn sheets_native_anchor_values(&self, cx: &Cx) -> Result<AnchorDwgValues, String> {
        let family = self.drawing_sheets_ui.native_anchor.target.as_ref()
            .ok_or("Откройте библиотечный DWG детали.")?.family;
        let text = self.ui.text_input(cx, ids!(ss_acad_anchor_length)).text();
        let length_mm = text.trim().replace(',', ".").parse::<f64>()
            .ok().filter(|value| value.is_finite()).ok_or("Введите значение в мм.")?;
        let width_mm = family.width_choices()
            .get(self.ui.drop_down(cx, ids!(ss_acad_anchor_width)).selected_item())
            .copied().ok_or("Выберите номинал детали.")?;
        let view = family.view_choices().get(self.ui.drop_down(cx, ids!(ss_acad_anchor_display)).selected_item())
            .copied().ok_or("Выберите один из четырёх видов детали.")?;
        let values = AnchorDwgValues { length_mm, width_mm, view };
        if !values.valid(family) {
            let (min, max) = family.axial_range();
            let step = family.axial_increment().to_string().replace('.', ",");
            return Err(format!("{} — от {min} до {max} мм с шагом {step} мм.", family.axial_label()));
        }
        Ok(values)
    }

    pub(super) fn sheets_set_native_anchor_target(&mut self, cx: &mut Cx, target: AnchorDwgTarget) {
        self.sheets_set_anchor_target(cx, None);
        let values = &target.values;
        self.ui.widget(cx, ids!(ss_acad_anchor_panel)).set_visible(cx, true);
        self.ui.widget(cx, ids!(ss_acad_dynamic_input)).set_visible(cx, false);
        self.ui.widget(cx, ids!(ss_acad_dynamic_readback)).set_visible(cx, false);
        self.ui.label(cx, ids!(ss_acad_anchor_axial_label)).set_text(cx, &format!("{}, мм", target.family.axial_label()));
        let width_label = if target.family == FastenerDwgFamily::RivetNut { "Номинал резьбы" }
            else if target.family.mounting() { "Номинал крепежа" }
            else if target.family == FastenerDwgFamily::Anchor { "Ширина" }
            else { "Номинал" };
        self.ui.label(cx, ids!(ss_acad_anchor_width_label)).set_text(cx, width_label);
        self.ui.text_input(cx, ids!(ss_acad_anchor_length)).set_text(cx, &values.length_mm.to_string());
        let widths = target.family.width_choices();
        let width_picker = self.ui.drop_down(cx, ids!(ss_acad_anchor_width));
        width_picker.set_labels(cx, widths.iter().map(|width| format!("М{width}")).collect());
        width_picker.set_selected_item(cx, widths.iter().position(|width| *width == values.width_mm).unwrap_or(0));
        let choices = target.family.view_choices();
        let view_picker = self.ui.drop_down(cx, ids!(ss_acad_anchor_display));
        view_picker.set_labels(cx, choices.iter().map(|view| view.label().to_owned()).collect());
        view_picker.set_selected_item(cx, choices.iter().position(|view| *view == values.view).unwrap_or(0));
        self.ui.text_input(cx, ids!(ss_acad_space)).set_text(cx, &target.space_handle);
        let [x, y, _] = target.origin;
        let (left, cross, right) = if target.family.mounting() { (40.0, 75.0, 45.0) } else { (16.0, 22.0, 16.0) };
        self.ui.text_input(cx, ids!(ss_acad_model_region)).set_text(cx,
            &format!("{};{};{};{}", x - left, y - cross, x + values.length_mm.max(target.family.preview_end()) + right, y + cross));
        self.drawing_sheets_ui.native_anchor.target = Some(target);
    }

    fn sheets_native_anchor_ready(&self, cx: &Cx) -> Option<&AnchorDwgEdit> {
        let ui = &self.drawing_sheets_ui;
        let anchor = ui.native_anchor.target.as_ref()?;
        let edit = ui.native_anchor.completed.as_deref()?;
        let space = self.ui.text_input(cx, ids!(ss_acad_space)).text();
        let source = self.ui.text_input(cx, ids!(ss_dwg_source)).text();
        (ui.dwg_active && ui.acadsharp_pending.is_none() && ui.native_anchor.error.is_none()
            && space.trim().eq_ignore_ascii_case(&anchor.space_handle)
            && ui.mss_dwg_source.as_deref() == Some(Path::new(source.trim()))
            && edit.receipt.source_sha256.eq_ignore_ascii_case(&anchor.source_sha256)
            && equal_values(&edit.receipt.after, &self.sheets_native_anchor_values(cx).ok()?))
            .then_some(edit)
    }

    pub(crate) fn sheets_native_anchor_stamp(&self, cx: &Cx) -> Option<(u64, String)> {
        let edit = self.sheets_native_anchor_ready(cx)?;
        Some((self.drawing_sheets_ui.acadsharp_generation, edit.receipt.output_sha256.clone()))
    }

    pub(crate) fn sheets_native_anchor_open(&self) -> bool {
        self.drawing_sheets_ui.dwg_active && self.drawing_sheets_ui.native_anchor.target.is_some()
    }

    pub(crate) fn sheets_native_anchor_readback(&self, cx: &Cx) -> Value {
        let ui = &self.drawing_sheets_ui;
        let state = &ui.native_anchor;
        let current = self.sheets_native_anchor_ready(cx);
        let requested = self.sheets_native_anchor_values(cx).ok();
        let modified = state.target.as_ref().zip(requested.as_ref())
            .is_some_and(|(target, values)| !equal_values(&target.values, values));
        json!({
            "status": if state.error.is_some() { "failed" } else if ui.acadsharp_pending.is_some() {
                "pending"
            } else if current.is_some() { "ready" } else if modified { "edited" }
            else if state.target.is_some() { "opened" } else { "idle" },
            "open_path": ui.mss_dwg_source,
            "source_sha256": state.target.as_ref().map(|target| &target.source_sha256),
            "space_handle": state.target.as_ref().map(|target| &target.space_handle),
            "insert_handle": state.target.as_ref().map(|target| &target.insert_handle),
            "family": state.target.as_ref().map(|target| target.family.block_name()),
            "source": state.target.as_ref().map(|target| json_values(&target.values)),
            "requested": requested.as_ref().map(json_values),
            "current": current.map(|edit| json_values(&edit.receipt.after))
                .or_else(|| state.target.as_ref().map(|target| json_values(&target.values))),
            "output_sha256": current.map(|edit| &edit.receipt.output_sha256),
            "error": state.error,
            "pending_dialog": self.mss_picker.pending_status(),
            "last_dialog_status": self.mss_picker.last_status(),
        })
    }

    pub(crate) fn sheets_save_mss_native_anchor(
        &mut self, cx: &mut Cx, root: PathBuf, path: PathBuf,
    ) -> Result<(), String> {
        self.sheets_native_anchor_ready(cx)
            .ok_or("Дождитесь формирования проверенной копии DWG для текущих параметров.")?;
        let ui = &self.drawing_sheets_ui;
        let anchor = ui.native_anchor.target.clone().ok_or("Библиотечный DWG закрыт.")?;
        let edit = ui.native_anchor.completed.clone().ok_or("Проверенная копия DWG отсутствует.")?;
        let source = ui.mss_dwg_source.clone().ok_or("Откройте DWG через MSS Explorer.")?;
        self.sheets_begin_dwg_save(cx, anchor.space_handle.clone(), DwgSaveKind::Fastener, "с параметрами детали MSS".into(), move || {
            source_bytes(&source, &anchor)?;
            let policy = crate::file_guard::FilePolicy::isolated_root(root)?;
            policy.write_new(&path, &edit.bytes)
        })
    }
}
