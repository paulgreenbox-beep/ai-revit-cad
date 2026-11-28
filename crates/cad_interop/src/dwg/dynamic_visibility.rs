//! Edits one DWG INSERT using an already materialized visibility variant from
//! the same source file. No AutoCAD evaluation graph is executed here.
use crate::acadsharp::{CadDrawing, CadEntity, CadSpace, CadSpaceKind};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct DynamicVisibilityRequest {
    pub insert_handle: String,
    pub property_id: String,
    pub state: String,
}

impl DynamicVisibilityRequest {
    pub fn optional(options: &Value) -> Result<Option<Self>, String> {
        options
            .get("dynamic_visibility")
            .filter(|value| !value.is_null())
            .map(|value| {
                let request: Self =
                    serde_json::from_value(value.clone()).map_err(|error| error.to_string())?;
                request.validate()?;
                Ok(request)
            })
            .transpose()
    }

    pub fn validate(&self) -> Result<(), String> {
        if !handle(&self.insert_handle)
            || self.property_id.is_empty()
            || self.property_id.len() > 10
            || !self.property_id.bytes().all(|byte| byte.is_ascii_digit())
            || self.state.trim().is_empty()
            || self.state.len() > 256
            || self.state.chars().any(char::is_control)
        {
            return Err("Некорректная ручка, ID свойства или состояние видимости DWG".into());
        }
        Ok(())
    }
}

#[derive(Debug, Serialize)]
pub struct DynamicVisibilityEdit {
    pub insert_handle: String,
    pub source_sha256: String,
    pub canonical_block_handle: String,
    pub former_block_handle: String,
    pub target_block_handle: String,
    pub property_id: String,
    pub property_label: String,
    pub previous_state: String,
    pub state: String,
}

fn handle(value: &str) -> bool {
    !value.is_empty() && value.len() <= 16 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

fn data(entity: &CadEntity) -> Option<&Map<String, Value>> {
    entity.kind.eq_ignore_ascii_case("INSERT").then_some(())?;
    entity.geometry.as_ref()?.as_object()
}

fn block<'a>(drawing: &'a CadDrawing, record: &Map<String, Value>) -> Option<&'a CadSpace> {
    let wanted = record.get("blockHandle")?.as_str()?;
    drawing
        .spaces
        .iter()
        .find(|space| space.handle.eq_ignore_ascii_case(wanted))
}

fn family(space: &CadSpace) -> Option<&str> {
    if space.kind != CadSpaceKind::Block
        || space.metadata.get("isAnonymous") != Some(&Value::Bool(true))
        || space
            .metadata
            .get("externalReference")
            .is_some_and(|v| v == true)
    {
        return None;
    }
    space
        .metadata
        .get("dynamicSourceHandle")?
        .as_str()
        .filter(|value| handle(value))
}

fn position(value: Option<&Value>) -> Option<[f64; 3]> {
    let vec = value?.as_array()?;
    if vec.len() != 3 {
        return None;
    }
    let point = [vec[0].as_f64()?, vec[1].as_f64()?, vec[2].as_f64()?];
    point
        .into_iter()
        .all(|v| v.is_finite() && v.abs() <= 1e12)
        .then_some(point)
}

fn relative_attribute_geometry(attribute: &mut Value, delta: [f64; 3]) -> Result<(), String> {
    for key in ["position", "alignmentPoint"] {
        if attribute.get(key).is_none_or(Value::is_null) {
            continue;
        }
        let source = position(attribute.get(key)).ok_or("Некорректная точка атрибута DWG")?;
        let target = std::array::from_fn::<_, 3, _>(|i| source[i] + delta[i]);
        if target.iter().any(|v| !v.is_finite() || v.abs() > 1e12) {
            return Err("Точка атрибута DWG выходит за пределы диапазона".into());
        }
        attribute[key] = serde_json::json!(target);
    }
    Ok(())
}

fn rebind_attributes(current: &Value, candidate: &Value, delta: [f64; 3]) -> Result<Value, String> {
    let original = current.as_array().ok_or("У блока нет массива атрибутов")?;
    let other = candidate
        .as_array()
        .ok_or("У варианта нет массива атрибутов")?;
    if original.len() > 512 || other.len() != original.len() {
        return Err("Наборы атрибутов вариантов DWG различаются".into());
    }
    let mut by_tag = BTreeMap::new();
    for item in other {
        let tag = item["geometry"]["tag"]
            .as_str()
            .ok_or("У атрибута варианта нет тега")?;
        if by_tag.insert(tag.to_uppercase(), item).is_some() {
            return Err("Дублирующийся тег атрибута варианта DWG".into());
        }
    }
    let mut out = Vec::with_capacity(original.len());
    for item in original {
        let tag = item["geometry"]["tag"]
            .as_str()
            .ok_or("У исходного атрибута нет тега")?;
        let alternate = by_tag
            .remove(&tag.to_uppercase())
            .ok_or("Различие тегов атрибутов DWG")?;
        let mut output = item.clone();
        output["invisible"] = alternate["invisible"].clone();
        for key in [
            "position",
            "alignmentPoint",
            "normal",
            "height",
            "rotation",
            "widthFactor",
            "obliqueAngle",
            "horizontalAlignment",
            "verticalAlignment",
            "mirror",
            "flags",
        ] {
            if alternate["geometry"].get(key).is_some() {
                output["geometry"][key] = alternate["geometry"][key].clone();
            }
        }
        relative_attribute_geometry(&mut output["geometry"], delta)?;
        if !output["geometry"]["multiline"].is_null() {
            let source_text = output["geometry"]["multiline"]["text"].clone();
            let source_plain = output["geometry"]["multiline"]["plainText"].clone();
            if !alternate["geometry"]["multiline"].is_object() {
                return Err("Формат многострочного атрибута изменён между вариантами DWG".into());
            }
            output["geometry"]["multiline"] = alternate["geometry"]["multiline"].clone();
            output["geometry"]["multiline"]["text"] = source_text;
            output["geometry"]["multiline"]["plainText"] = source_plain;
            relative_attribute_geometry(&mut output["geometry"]["multiline"], delta)?;
        }
        out.push(output);
    }
    Ok(Value::Array(out))
}

pub fn is_materialized_dynamic_variant(space: &CadSpace) -> bool {
    family(space).is_some()
}

/// Lists raw instance property values without claiming eligibility to change them.
pub fn visibility_inventory(drawing: &CadDrawing, selected: &str) -> Vec<Value> {
    drawing
        .spaces
        .iter()
        .filter(|space| space.handle.eq_ignore_ascii_case(selected))
        .flat_map(|space| space.entities.iter())
        .take(25_000)
        .filter_map(|entity| {
            let insert = data(entity)?;
            let resolved = block(drawing, insert)?;
            let canonical = family(resolved)?;
            let properties = insert.get("dynamicProperties")?.as_object()?;
            let labels = insert.get("dynamicPropertyLabels")?.as_object()?;
            Some(
                serde_json::json!({"insert_handle":entity.handle,"canonical_block_handle":canonical,
                "block_handle":resolved.handle,"properties":properties,"labels":labels}),
            )
        })
        .take(30)
        .collect()
}

pub fn edit_visibility(
    drawing: &mut CadDrawing,
    space_handle: &str,
    request: &DynamicVisibilityRequest,
) -> Result<DynamicVisibilityEdit, String> {
    request.validate()?;
    let space_index = drawing
        .spaces
        .iter()
        .position(|item| item.handle.eq_ignore_ascii_case(space_handle))
        .ok_or("Исходное пространство DWG отсутствует")?;
    let entity_index = drawing.spaces[space_index]
        .entities
        .iter()
        .position(|item| item.handle.eq_ignore_ascii_case(&request.insert_handle))
        .ok_or("INSERT отсутствует в выбранном пространстве DWG")?;
    let target = data(&drawing.spaces[space_index].entities[entity_index])
        .ok_or("Требуется верхнеуровневый INSERT DWG")?;
    let current_block =
        block(drawing, target).ok_or("Нет материализованной геометрии блока DWG")?;
    let canonical = family(current_block)
        .ok_or("Нет подтверждённой связи динамического блока с исходным определением")?;
    let property = &request.property_id;
    let properties = target
        .get("dynamicProperties")
        .and_then(Value::as_object)
        .ok_or("Параметры динамического блока отсутствуют")?;
    let label = target
        .get("dynamicPropertyLabels")
        .and_then(|v| v.get(property))
        .and_then(Value::as_str)
        .ok_or("У свойства отсутствует подтверждённое имя")?;
    if !target
        .get("dynamicVisibilityPropertyIds")
        .and_then(Value::as_array)
        .is_some_and(|ids| ids.iter().any(|id| id.as_str() == Some(property)))
    {
        return Err("Пока поддерживается только подтверждённое свойство видимости".into());
    }
    let before = properties
        .get(property)
        .and_then(Value::as_str)
        .ok_or("Нет подтверждённого состояния видимости")?;
    let mut receipt = DynamicVisibilityEdit {
        insert_handle: request.insert_handle.to_ascii_uppercase(),
        source_sha256: drawing.source_sha256.clone(),
        canonical_block_handle: canonical.into(),
        former_block_handle: current_block.handle.clone(),
        target_block_handle: current_block.handle.clone(),
        property_id: property.clone(),
        property_label: label.into(),
        previous_state: before.into(),
        state: request.state.clone(),
    };
    if before == request.state {
        return Ok(receipt);
    }
    let context = target
        .get("dynamicVisibilityContextHashes")
        .and_then(|v| v.get(property))
        .and_then(Value::as_str)
        .filter(|value| value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .ok_or("Другие параметры динамического блока не подтверждены источником")?;
    let mut expected = properties.clone();
    expected.insert(property.clone(), Value::String(request.state.clone()));
    let placement_keys = [
        "normal",
        "scales",
        "rotation",
        "rows",
        "columns",
        "rowSpacing",
        "columnSpacing",
        "hasSpatialFilter",
    ];
    if target["hasSpatialFilter"] == true
        || target["rows"].as_u64() != Some(1)
        || target["columns"].as_u64() != Some(1)
    {
        return Err(
            "Массив и подрезанный INSERT пока не поддерживаются для изменения видимости".into(),
        );
    }
    let origin = position(target.get("position")).ok_or("Некорректная точка вставки DWG")?;
    let mut matched = BTreeSet::new();
    let mut updated = None;
    let initial_anchor = anchor_preview_source(drawing).then(|| {
        drawing.spaces[space_index].entities[entity_index].metadata.get(ANCHOR_PREVIEW_INITIAL)
            .and_then(Value::as_object)
    }).flatten();
    for record in drawing
        .spaces
        .iter()
        .filter(|space| space.kind != CadSpaceKind::Block)
        .flat_map(|space| space.entities.iter())
        .take(250_000)
        .filter_map(data)
        .chain(initial_anchor)
    {
        if record.get("dynamicProperties").and_then(Value::as_object) != Some(&expected)
            || record
                .get("dynamicVisibilityContextHashes")
                .and_then(|v| v.get(property))
                .and_then(Value::as_str)
                != Some(context)
            || placement_keys
                .iter()
                .any(|key| record.get(*key) != target.get(*key))
        {
            continue;
        }
        let Some(candidate) = block(drawing, record) else {
            continue;
        };
        if family(candidate) != Some(canonical)
            || candidate.base_point != current_block.base_point
            || candidate.handle == current_block.handle
            || candidate.metadata.contains_key(ANCHOR_PREVIEW_OWNER)
            || !matched.insert(candidate.handle.clone())
        {
            continue;
        }
        let variant_origin = position(record.get("position"))
            .ok_or("Некорректная точка записанного варианта DWG")?;
        let delta = std::array::from_fn(|i| origin[i] - variant_origin[i]);
        let attrs = rebind_attributes(&target["attributes"], &record["attributes"], delta)?;
        if updated.is_some() {
            return Err("Несколько различных геометрий подходят для нового состояния DWG".into());
        }
        let mut geometry = target.clone();
        geometry.insert(
            "blockHandle".into(),
            Value::String(candidate.handle.clone()),
        );
        geometry.insert("blockName".into(), Value::String(candidate.name.clone()));
        geometry.insert("attributes".into(), attrs);
        geometry.insert("dynamicProperties".into(), Value::Object(expected.clone()));
        receipt.target_block_handle = candidate.handle.clone();
        updated = Some(geometry);
    }
    let geometry = updated
        .ok_or("Для этого параметра нет подтверждённого сохранённого варианта геометрии DWG")?;
    drawing.spaces[space_index].entities[entity_index].geometry = Some(Value::Object(geometry));
    Ok(receipt)
}

const ANCHOR_MASK_DEMO_SOURCE: &str = "b999311975068e1ad175414f15c7984bf61b0628345624fea8ab8db00657d056";
const ANCHOR_FOUR_VIEW_SOURCE: &str = "af845e0883eccb8ec485307c2837c51c12f469bb53bdfda67705fae60b6458be";
const ANCHOR_MASK_SOURCES: [&str; 4] = [
    "0358138df694467cba632a349d1c863143fd610f9565c5f29f7c4aedc6b296a3",
    ANCHOR_MASK_DEMO_SOURCE,
    "96ed2f4ed08d9e39e21811eb87596ccc19d8101ede259ec18de1a26e279f8f04",
    ANCHOR_FOUR_VIEW_SOURCE,
];
const ANCHOR_PREVIEW_OWNER: &str = "anchorLengthPreviewInsertHandle";
const ANCHOR_PREVIEW_BASE: &str = "anchorLengthPreviewBaseBlockHandle";
const ANCHOR_PREVIEW_LENGTH: &str = "anchorPreviewLengthMm";
const ANCHOR_PREVIEW_WIDTH: &str = "anchorPreviewWidthMm";
const ANCHOR_PREVIEW_INITIAL: &str = "anchorPreviewInitialInsert";
const MAX_ANCHOR_PREVIEW_MM: f64 = 1_000.0;
const ANCHOR_POINT_EPS_MM: f64 = 1e-8;

#[derive(Clone, Copy, Debug, Serialize)]
pub struct AnchorLengthPreview {
    pub nominal_mm: f64,
    pub length_mm: f64,
    pub is_top: bool,
    pub masked: bool,
}

#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AnchorNominalWidth {
    M8 = 8,
    M10 = 10,
    M12 = 12,
}

impl AnchorNominalWidth {
    pub const fn mm(self) -> f64 {
        self as u8 as f64
    }
}

impl TryFrom<u8> for AnchorNominalWidth {
    type Error = String;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            8 => Ok(Self::M8),
            10 => Ok(Self::M10),
            12 => Ok(Self::M12),
            _ => Err("Графическая ширина анкера должна быть 8, 10 или 12 мм".into()),
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct AnchorSizePreview {
    pub nominal_mm: f64,
    pub length_mm: f64,
    pub nominal_width_mm: f64,
    pub width_mm: f64,
    pub is_top: bool,
    pub masked: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AnchorView {
    Side,
    Top,
}

const ANCHOR_FOUR_VIEW_LABELS: [&str; 4] = [
    "Сбоку без маски",
    "Сбоку с маской",
    "Сверху без маски",
    "Сверху с маской",
];

struct AnchorProfile<'a> {
    catalog: Option<&'a str>,
    nominal_width: AnchorNominalWidth,
    nominal_length_mm: f64,
    is_top: bool,
    masked: bool,
}

impl AnchorProfile<'_> {
    fn state_label(&self, view: AnchorView, masked: bool) -> String {
        if let Some(catalog) = self.catalog {
            let view = match view {
                AnchorView::Side => "Сбоку",
                AnchorView::Top => "Сверху",
            };
            let mask = if masked { "Маска вкл." } else { "Маска выкл." };
            format!("{catalog} / {view} / {mask}")
        } else {
            let index = 2 * usize::from(view == AnchorView::Top) + usize::from(masked);
            ANCHOR_FOUR_VIEW_LABELS[index].into()
        }
    }
}

#[derive(Clone, Debug)]
pub struct AnchorControlTarget {
    pub space_handle: String,
    pub insert_handle: String,
    pub origin_xy: [f64; 2],
    pub nominal_length_mm: f64,
    pub nominal_width: AnchorNominalWidth,
}

fn anchor_preview_source(drawing: &CadDrawing) -> bool {
    drawing.units == 4 && ANCHOR_MASK_SOURCES.iter().any(|sha| drawing.source_sha256.eq_ignore_ascii_case(sha))
}

fn anchor_placement_supported(record: &Map<String, Value>) -> bool {
    record.get("rows").and_then(Value::as_u64) == Some(1)
        && record.get("columns").and_then(Value::as_u64) == Some(1)
        && record.get("hasSpatialFilter").and_then(Value::as_bool) == Some(false)
        && position(record.get("scales")) == Some([1.0; 3])
}

fn anchor_definition<'a>(drawing: &'a CadDrawing, record: &Map<String, Value>) -> Option<&'a CadSpace> {
    let active = block(drawing, record)?;
    let canonical = family(active)?;
    (record.get("dynamicSourceHandle").and_then(Value::as_str) == Some(canonical)
        && drawing.spaces.iter().any(|space| {
            space.handle == canonical && space.kind == CadSpaceKind::Block
                && space.name == "EM_ANCHOR_DKC_M5" && space.metadata.get("dynamic") == Some(&Value::Bool(true))
        })).then_some(active)
}

fn anchor_state(record: &Map<String, Value>) -> Option<&str> {
    record.get("dynamicProperties")?.get("1")?.as_str()
}

/// Pick a sole admitted model-space anchor or the first anchor of the qualified demo.
pub fn anchor_control_target(drawing: &CadDrawing) -> Option<AnchorControlTarget> {
    if !anchor_preview_source(drawing) {
        return None;
    }
    let mut candidates = drawing.spaces.iter().filter(|space| space.kind == CadSpaceKind::Model)
        .flat_map(|space| space.entities.iter().map(move |entity| (space, entity)))
        .filter_map(|(space, entity)| {
            let record = data(entity)?;
            if !handle(&entity.handle) || !anchor_placement_supported(record) {
                return None;
            }
            anchor_definition(drawing, record)?;
            let profile = anchor_profile(drawing, anchor_state(record)?).ok()?;
            let [x, y, _] = position(record.get("position"))?;
            Some(AnchorControlTarget {
                space_handle: space.handle.clone(), insert_handle: entity.handle.clone(), origin_xy: [x, y],
                nominal_length_mm: profile.nominal_length_mm,
                nominal_width: profile.nominal_width,
            })
        });
    let first = candidates.next()?;
    if drawing.source_sha256.eq_ignore_ascii_case(ANCHOR_MASK_DEMO_SOURCE) || candidates.next().is_none() {
        Some(first)
    } else {
        None
    }
}

/// Apply an AI CAD graphical override to one verified M5 anchor in Model Space.
/// The override does not create a catalog SKU or evaluate/export an AutoCAD action graph.
pub fn edit_anchor_length_preview(
    drawing: &mut CadDrawing,
    space_handle: &str,
    insert_handle: &str,
    length_mm: f64,
) -> Result<AnchorLengthPreview, String> {
    let size = apply_anchor_size_preview(drawing, space_handle, insert_handle, Some(length_mm), None, false)?;
    Ok(AnchorLengthPreview {
        nominal_mm: size.nominal_mm,
        length_mm: size.length_mm,
        is_top: size.is_top,
        masked: size.masked,
    })
}

/// Edit independent graphical dimensions while retaining the chosen catalog state.
pub fn edit_anchor_size_preview(
    drawing: &mut CadDrawing,
    space_handle: &str,
    insert_handle: &str,
    length_mm: Option<f64>,
    width: Option<AnchorNominalWidth>,
) -> Result<AnchorSizePreview, String> {
    apply_anchor_size_preview(drawing, space_handle, insert_handle, length_mm, width, true)
}

/// Change independent options of a single anchor without editing its catalog identity.
pub fn edit_anchor_options_preview(
    drawing: &mut CadDrawing,
    space_handle: &str,
    insert_handle: &str,
    view: AnchorView,
    mask_enabled: bool,
    length_mm: Option<f64>,
    width: Option<AnchorNominalWidth>,
) -> Result<AnchorSizePreview, String> {
    if !anchor_preview_source(drawing) {
        return Err("Параметры анкера доступны для проверенного DWG ДКС M5 в миллиметрах".into());
    }
    let mut preview = drawing.clone();
    let current = edit_anchor_size_preview(&mut preview, space_handle, insert_handle, None, None)?;
    let space_index = preview.spaces.iter().position(|space| space.kind == CadSpaceKind::Model
        && space.handle.eq_ignore_ascii_case(space_handle)).ok_or("Исходное пространство анкера отсутствует")?;
    let insert_index = preview.spaces[space_index].entities.iter().position(|entity| {
        entity.handle.eq_ignore_ascii_case(insert_handle)
    }).ok_or("Исходная вставка анкера отсутствует")?;
    let entity = &preview.spaces[space_index].entities[insert_index];
    let selected = data(entity).ok_or("Исходная вставка анкера отсутствует")?;
    let state = anchor_state(selected).ok_or("Состояние анкера не подтверждено")?;
    let request = DynamicVisibilityRequest {
        insert_handle: insert_handle.into(),
        property_id: "1".into(),
        state: anchor_profile(&preview, state)?.state_label(view, mask_enabled),
    };
    if !entity.metadata.contains_key(ANCHOR_PREVIEW_INITIAL) {
        // In a one-insert library the initial state has no duplicate reference.
        // Keep its source record for restoration after this INSERT changes state.
        let mut initial = selected.clone();
        if let Some(base_handle) = block(&preview, selected)
            .and_then(|active| active.metadata.get(ANCHOR_PREVIEW_BASE)).and_then(Value::as_str)
        {
            let base = preview.spaces.iter().find(|space| space.handle == base_handle)
                .ok_or("Исходный профиль анкера отсутствует")?;
            initial.insert("blockHandle".into(), Value::String(base.handle.clone()));
            initial.insert("blockName".into(), Value::String(base.name.clone()));
        }
        preview.spaces[space_index].entities[insert_index].metadata.insert(ANCHOR_PREVIEW_INITIAL.into(), Value::Object(initial));
    }
    let keep_width = AnchorNominalWidth::try_from(current.width_mm as u8)?;
    edit_visibility(&mut preview, space_handle, &request)?;
    let receipt = edit_anchor_size_preview(&mut preview, space_handle, insert_handle,
        Some(length_mm.unwrap_or(current.length_mm)), Some(width.unwrap_or(keep_width)))?;
    *drawing = preview;
    Ok(receipt)
}

fn apply_anchor_size_preview(
    drawing: &mut CadDrawing,
    space_handle: &str,
    insert_handle: &str,
    requested_length_mm: Option<f64>,
    requested_width: Option<AnchorNominalWidth>,
    retain_top_length: bool,
) -> Result<AnchorSizePreview, String> {
    if !anchor_preview_source(drawing) {
        return Err("Изменение длины доступно для проверенного библиотечного DWG анкера ДКС M5 в миллиметрах".into());
    }
    if !handle(insert_handle) || requested_length_mm.is_some_and(|length| !length.is_finite()) {
        return Err("Укажите ручку INSERT и конечную длину в миллиметрах".into());
    }
    let space_index = drawing.spaces.iter().position(|space| {
        space.kind == CadSpaceKind::Model && space.handle.eq_ignore_ascii_case(space_handle)
    }).ok_or("Изменение длины доступно в Model Space")?;
    let insert_index = drawing.spaces[space_index].entities.iter().position(|entity| {
        entity.handle.eq_ignore_ascii_case(insert_handle)
    }).ok_or("INSERT анкера отсутствует в выбранном пространстве")?;
    let instance = &drawing.spaces[space_index].entities[insert_index];
    let record = data(instance).ok_or("Для изменения длины нужен верхнеуровневый INSERT")?;
    if !anchor_placement_supported(record) {
        return Err("Массив, подрезка или масштаб вставки не поддерживаются для этой правки".into());
    }
    let active = anchor_definition(drawing, record).ok_or("Выбранная вставка не относится к проверенному семейству ДКС M5")?;
    let canonical = family(active).ok_or("Нет подтверждённой связи с блоком анкера")?;
    let state = anchor_state(record).ok_or("Состояние анкера не подтверждено")?;
    let AnchorProfile { nominal_width, nominal_length_mm: nominal_mm, is_top, masked, .. } =
        anchor_profile(drawing, state)?;
    let existing_preview = active.metadata.get(ANCHOR_PREVIEW_OWNER).and_then(Value::as_str);
    if existing_preview.is_some_and(|owner| owner != instance.handle) {
        return Err("Геометрия предпросмотра принадлежит другой вставке".into());
    }
    let previous_length = existing_preview.and_then(|_| active.metadata.get(ANCHOR_PREVIEW_LENGTH))
        .and_then(Value::as_f64);
    let previous_width = existing_preview.and_then(|_| active.metadata.get(ANCHOR_PREVIEW_WIDTH))
        .map(|value| value.as_u64().and_then(|mm| u8::try_from(mm).ok())
            .ok_or_else(|| "Сохранённая ширина предпросмотра недопустима".to_owned())
            .and_then(AnchorNominalWidth::try_from)).transpose()?;
    let length_mm = requested_length_mm.or(previous_length).unwrap_or(nominal_mm);
    let width = requested_width.or(previous_width).unwrap_or(nominal_width);
    let minimum_mm = 4.0 * nominal_width.mm();
    if !(minimum_mm..=MAX_ANCHOR_PREVIEW_MM).contains(&length_mm) {
        return Err(format!("Допустимая графическая длина для этого вида анкера — от {minimum_mm} до {MAX_ANCHOR_PREVIEW_MM} мм"));
    }
    let receipt = AnchorSizePreview {
        nominal_mm, length_mm, nominal_width_mm: nominal_width.mm(), width_mm: width.mm(), is_top, masked,
    };
    if (requested_length_mm.is_none() && requested_width.is_none())
        || (is_top && existing_preview.is_none() && width == nominal_width && !retain_top_length)
    {
        return Ok(receipt);
    }
    let base = if existing_preview.is_some() {
        let original = active.metadata.get(ANCHOR_PREVIEW_BASE).and_then(Value::as_str)
            .ok_or("Исходная геометрия предпросмотра отсутствует")?;
        drawing.spaces.iter().find(|space| space.handle == original && family(space) == Some(canonical))
            .ok_or("Не найдена подтверждённая номинальная геометрия анкера")?
    } else {
        active
    };
    if base.base_point != Some([0.0; 3]) {
        return Err("Исходная точка блока не совпадает с началом графического профиля".into());
    }
    let slot = if existing_preview.is_some() {
        Some(active)
    } else {
        drawing.spaces.iter().find(|space| {
            space.metadata.get(ANCHOR_PREVIEW_OWNER).and_then(Value::as_str) == Some(instance.handle.as_str())
        })
    };
    let preview_handle = match slot {
        Some(space) => space.handle.clone(),
        None => anchor_preview_handle(drawing)?,
    };
    let mut preview = base.clone();
    if !is_top {
        stretch_anchor_profile(&mut preview, nominal_width.mm(), &AnchorLengthPreview { nominal_mm, length_mm, is_top, masked })?;
    }
    if width != nominal_width {
        scale_anchor_profile_width(&mut preview, &receipt)?;
    }
    preview.handle.clone_from(&preview_handle);
    preview.metadata.insert(ANCHOR_PREVIEW_OWNER.into(), Value::String(instance.handle.clone()));
    preview.metadata.insert(ANCHOR_PREVIEW_BASE.into(), Value::String(base.handle.clone()));
    preview.metadata.insert(ANCHOR_PREVIEW_LENGTH.into(), Value::from(length_mm));
    preview.metadata.insert(ANCHOR_PREVIEW_WIDTH.into(), Value::from(width as u8));
    let mut updated_insert = record.clone();
    updated_insert.insert("blockHandle".into(), Value::String(preview_handle.clone()));
    let replace_preview = slot.is_some();
    if replace_preview {
        let slot = drawing.spaces.iter_mut().find(|space| space.handle == preview_handle)
            .ok_or("Потеряна рабочая геометрия предпросмотра")?;
        *slot = preview;
    } else {
        drawing.spaces.push(preview);
    }
    drawing.spaces[space_index].entities[insert_index].geometry = Some(Value::Object(updated_insert));
    Ok(receipt)
}

fn anchor_profile<'a>(drawing: &CadDrawing, state: &'a str) -> Result<AnchorProfile<'a>, String> {
    if drawing.source_sha256.eq_ignore_ascii_case(ANCHOR_FOUR_VIEW_SOURCE) {
        let index = ANCHOR_FOUR_VIEW_LABELS.iter().position(|label| *label == state)
            .ok_or("Вид анкера не подтверждён исходным четырёхпозиционным DWG")?;
        // This drawing contains one measured M10 × 80 A2 profile, with view-only states.
        return Ok(AnchorProfile {
            catalog: None,
            nominal_width: AnchorNominalWidth::M10,
            nominal_length_mm: 80.0,
            is_top: index >= 2,
            masked: index % 2 == 1,
        });
    }

    let mut parts = state.split(" / ");
    let catalog = parts.next().ok_or("Исходный типоразмер анкера не подтверждён")?;
    let (nominal_width, nominal_length_mm) = match catalog {
        "M8×60 A4" => (AnchorNominalWidth::M8, 60.0),
        "M10×80 A2" => (AnchorNominalWidth::M10, 80.0),
        "M12×100 A4" => (AnchorNominalWidth::M12, 100.0),
        _ => return Err("Исходный типоразмер анкера не подтверждён".into()),
    };
    let is_top = match parts.next() {
        Some("Сверху") => true,
        Some("Сбоку") => false,
        _ => return Err("Вид анкера не подтверждён".into()),
    };
    let masked = match parts.next() {
        Some("Маска вкл.") => true,
        Some("Маска выкл.") => false,
        _ => return Err("Состояние маски анкера не подтверждено".into()),
    };
    if parts.next().is_some() {
        return Err("Формат состояния анкера не подтверждён".into());
    }
    Ok(AnchorProfile {
        catalog: Some(catalog),
        nominal_width,
        nominal_length_mm,
        is_top,
        masked,
    })
}

fn anchor_preview_handle(drawing: &CadDrawing) -> Result<String, String> {
    let occupied: BTreeSet<_> = drawing.spaces.iter().flat_map(|space| {
        std::iter::once(space.handle.as_str()).chain(space.entities.iter().map(|e| e.handle.as_str()))
    }).chain(drawing.layers.iter().map(|layer| layer.handle.as_str()))
        .filter_map(|value| u64::from_str_radix(value, 16).ok()).collect();
    (0..=occupied.len() as u64).map(|offset| u64::MAX - offset)
        .find(|candidate| !occupied.contains(candidate))
        .map(|candidate| format!("{candidate:X}"))
        .ok_or_else(|| "Не удалось назначить ручку геометрии предпросмотра".into())
}

fn stretch_anchor_profile(
    preview: &mut CadSpace,
    diameter: f64,
    receipt: &AnchorLengthPreview,
) -> Result<(), String> {
    // The three qualified profiles have an open shaft interval at half the
    // nominal length. Points across this cut form the movable tip assembly.
    let cut_x = receipt.nominal_mm * 0.5;
    let delta = receipt.length_mm - receipt.nominal_mm;
    let mut fixed_max = f64::NEG_INFINITY;
    let mut moved_min = f64::INFINITY;
    let mut tip_station = false;
    let mut masked = false;
    let mut stroke_count = 0;
    let mut move_point = |value: &mut Value, line: bool| -> Result<f64, String> {
        let [x, y, z] = position(Some(value)).ok_or("В геометрии анкера есть недопустимая точка")?;
        if z.abs() > ANCHOR_POINT_EPS_MM || (x - cut_x).abs() <= ANCHOR_POINT_EPS_MM {
            return Err("Граница растяжения проходит через вершину или вне плоскости анкера".into());
        }
        if x > cut_x {
            let is_tip = (x - receipt.nominal_mm).abs() <= ANCHOR_POINT_EPS_MM;
            tip_station |= line && is_tip;
            let new_x = if is_tip { receipt.length_mm } else { x + delta };
            moved_min = moved_min.min(new_x);
            if delta != 0.0 {
                *value = serde_json::json!([new_x, y, z]);
            }
        } else {
            fixed_max = fixed_max.max(x);
        }
        Ok(x)
    };

    for entity in &mut preview.entities {
        let geometry = entity.geometry.as_mut().and_then(Value::as_object_mut)
            .ok_or("В профиле анкера нет подтверждённой геометрии")?;
        match entity.kind.as_str() {
            "LINE" => {
                for endpoint in ["start", "end"] {
                    move_point(geometry.get_mut(endpoint).ok_or("У линии анкера нет конца")?, true)?;
                }
                stroke_count += 1;
            }
            "WIPEOUT" if !masked && geometry.get("enabled") == Some(&Value::Bool(true)) => {
                let boundary = geometry.get_mut("boundary").and_then(Value::as_array_mut)
                    .filter(|points| (3..=128).contains(&points.len())).ok_or("Граница маски анкера повреждена")?;
                let mut original_tip = f64::NEG_INFINITY;
                for point in boundary {
                    original_tip = original_tip.max(move_point(point, false)?);
                }
                if (original_tip - receipt.nominal_mm).abs() > ANCHOR_POINT_EPS_MM {
                    return Err("Маска не совпадает с торцом номинального профиля".into());
                }
                masked = true;
            }
            _ => return Err("Продольный вид анкера содержит неподтверждённый объект".into()),
        }
    }
    if stroke_count != 37 || masked != receipt.masked || !tip_station || moved_min - fixed_max < 0.5 * diameter {
        return Err("Номинальный профиль или свободный участок стержня не прошёл проверку".into());
    }
    Ok(())
}

fn scale_anchor_profile_width(preview: &mut CadSpace, receipt: &AnchorSizePreview) -> Result<(), String> {
    let scale = receipt.width_mm / receipt.nominal_width_mm;
    let scale_point = |value: &mut Value| -> Result<(), String> {
        let source = position(Some(value)).ok_or("В профиле ширины анкера есть недопустимая точка")?;
        if source[2].abs() > ANCHOR_POINT_EPS_MM {
            return Err("Правка ширины поддерживает плоский профиль анкера".into());
        }
        let coordinates = value.as_array_mut().expect("position validates the coordinate array");
        for axis in if receipt.is_top { 0..2 } else { 1..2 } {
            let updated = source[axis] * scale;
            if updated.abs() > 1e12 {
                return Err("После правки ширины координата выходит за пределы предпросмотра".into());
            }
            if updated != source[axis] {
                coordinates[axis] = Value::from(updated);
            }
        }
        Ok(())
    };

    let (mut lines, mut circles, mut masks) = (0, 0, 0);
    for entity in &mut preview.entities {
        let geometry = entity.geometry.as_mut().and_then(Value::as_object_mut)
            .ok_or("В профиле ширины нет подтверждённой геометрии")?;
        match entity.kind.as_str() {
            "LINE" => {
                for endpoint in ["start", "end"] {
                    scale_point(geometry.get_mut(endpoint).ok_or("У штриха анкера нет конца")?)?;
                }
                lines += 1;
            }
            "CIRCLE" if receipt.is_top => {
                scale_point(geometry.get_mut("center").ok_or("У окружности анкера нет центра")?)?;
                let radius = geometry.get_mut("radius").ok_or("У окружности анкера нет радиуса")?;
                let updated = radius.as_f64().map(|radius| radius * scale)
                    .filter(|radius| radius.is_finite() && *radius > 0.0 && *radius <= 1e12)
                    .ok_or("Недопустимый радиус окружности анкера")?;
                *radius = Value::from(updated);
                circles += 1;
            }
            "WIPEOUT" if masks == 0 && geometry.get("enabled") == Some(&Value::Bool(true)) => {
                let boundary = geometry.get_mut("boundary").and_then(Value::as_array_mut)
                    .filter(|points| (3..=128).contains(&points.len())).ok_or("Граница маски анкера повреждена")?;
                for point in boundary {
                    scale_point(point)?;
                }
                masks += 1;
            }
            _ => return Err("Профиль ширины анкера содержит неподтверждённый объект".into()),
        }
    }

    let expected = if receipt.is_top { (8, 2) } else { (37, 0) };
    if (lines, circles) != expected || masks != u8::from(receipt.masked) {
        return Err("Профиль ширины или состав маски анкера не прошёл проверку".into());
    }
    Ok(())
}

#[cfg(test)]
mod anchor_length_tests {
    use super::*;
    use serde_json::json;

    fn anchor_model(state: &str) -> CadDrawing {
        let label = if state.contains(" / ") { "Состояние" } else { "Вид" };
        let insert = |id| json!({"handle":id,"kind":"INSERT","layer":"0","geometry":{
            "blockHandle":"30","dynamicSourceHandle":"20","dynamicProperties":{"1":state},
            "dynamicVisibilityPropertyIds":["1"],"dynamicPropertyLabels":{"1":label},
            "dynamicVisibilityContextHashes":{"1":"a".repeat(64)},"attributes":[],
            "rows":1,"columns":1,"hasSpatialFilter":false,"scales":[1,1,1],
            "position":[10.,-2.,0.],"normal":[0.,0.,1.],"rotation":0.,"rowSpacing":0.,"columnSpacing":0.
        }});
        let make_line = |id, start, end| json!({"handle":id,"kind":"LINE","layer":"0","geometry":{
            "start":start,"end":end
        }});
        let mut entities = Vec::new();
        let top = state.contains("Сверху");
        if state.ends_with("Маска вкл.") || state.ends_with("с маской") {
            let boundary = if top {
                [[-10.,-10.,0.],[10.,-10.,0.],[10.,10.,0.],[-10.,10.,0.]]
            } else {
                [[0.,-4.,0.],[80.,-4.,0.],[80.,4.,0.],[0.,4.,0.]]
            };
            entities.push(json!({"handle":"31","kind":"WIPEOUT","layer":"0","geometry":{
                "enabled":true,"boundary":boundary
            }}));
        }
        if top {
            for (handle, radius) in [("32",5.0),("33",9.0)] {
                entities.push(json!({"handle":handle,"kind":"CIRCLE","layer":"0","geometry":{
                    "center":[0.,0.,0.],"radius":radius,"normal":[0.,0.,1.]
                }}));
            }
            for index in 0..8 {
                let y = f64::from(index) - 3.0;
                entities.push(make_line(format!("{:X}", 0x34 + index), [-9.,y,0.], [9.,y,0.]));
            }
        } else {
            entities.push(make_line("32".into(), [80., -4., 0.], [80., 4., 0.]));
            for index in 0..36 {
                let y = f64::from(index) * 0.1;
                entities.push(make_line(format!("{:X}", 0x33 + index), [0., y, 0.], [73., y, 0.]));
            }
        }
        serde_json::from_value(json!({"protocol":1,"backend":"acadsharp","backendVersion":"3.8.35",
            "sourceSha256":ANCHOR_MASK_SOURCES[0],"sourceBytes":1,"format":"dwg","version":"AC1032",
            "units":4,"layers":[],"spaces":[
                {"handle":"10","name":"Model","kind":"model","entities":[insert("11"),insert("12")]},
                {"handle":"20","name":"EM_ANCHOR_DKC_M5","kind":"block","dynamic":true,"entities":[]},
                {"handle":"30","name":"*U1","kind":"block","dynamicSourceHandle":"20","isAnonymous":true,
                 "basePoint":[0.,0.,0.],"entities":entities}
            ],"losses":[],"lossCount":0})).unwrap()
    }

    #[test]
    fn anchor_length_preview_moves_tip_and_mask_for_only_the_selected_insert() {
        let mut drawing = anchor_model("M10×80 A2 / Сбоку / Маска вкл.");
        let canonical = serde_json::to_value(&drawing.spaces[2]).unwrap();
        let other = serde_json::to_value(&drawing.spaces[0].entities[1]).unwrap();
        let receipt = edit_anchor_length_preview(&mut drawing, "10", "11", 97.5).unwrap();
        assert_eq!(receipt.nominal_mm, 80.0);
        assert_eq!(receipt.length_mm, 97.5);
        assert!(!receipt.is_top && receipt.masked);
        assert_eq!(serde_json::to_value(&drawing.spaces[2]).unwrap(), canonical);
        assert_eq!(serde_json::to_value(&drawing.spaces[0].entities[1]).unwrap(), other);
        let updated = data(&drawing.spaces[0].entities[0]).unwrap();
        assert_eq!(updated["blockHandle"], drawing.spaces[3].handle);
        assert_eq!(updated["dynamicProperties"]["1"], "M10×80 A2 / Сбоку / Маска вкл.");
        let edited = &drawing.spaces[3].entities;
        assert_eq!(edited[0].geometry.as_ref().unwrap()["boundary"][1], json!([97.5,-4.,0.]));
        assert_eq!(edited[1].geometry.as_ref().unwrap()["start"], json!([97.5,-4.,0.]));
        assert_eq!(edited[2].geometry.as_ref().unwrap()["start"], json!([0.,0.,0.]));
        assert_eq!(edited[2].geometry.as_ref().unwrap()["end"], json!([90.5,0.,0.]));

        edit_anchor_length_preview(&mut drawing, "10", "11", 80.0).unwrap();
        assert_eq!(drawing.spaces.len(), 4);
        assert_eq!(serde_json::to_value(&drawing.spaces[3]).unwrap()["entities"], canonical["entities"]);
    }

    #[test]
    fn anchor_length_preview_keeps_top_geometry_and_rejects_unbound_or_short_length() {
        let mut drawing = anchor_model("M10×80 A2 / Сверху / Маска выкл.");
        let before = serde_json::to_value(&drawing).unwrap();
        let receipt = edit_anchor_length_preview(&mut drawing, "10", "11", 97.5).unwrap();
        assert!(receipt.is_top && !receipt.masked);
        assert_eq!(serde_json::to_value(&drawing).unwrap(), before);
        assert!(edit_anchor_length_preview(&mut drawing, "10", "11", 39.9).is_err());
        assert_eq!(serde_json::to_value(&drawing).unwrap(), before);
        drawing.source_sha256 = "f".repeat(64);
        assert!(edit_anchor_length_preview(&mut drawing, "10", "11", 97.5).is_err());
    }

    #[test]
    fn anchor_width_side_keeps_length_and_unwinds_without_changing_another_insert() {
        let mut drawing = anchor_model("M10×80 A2 / Сбоку / Маска вкл.");
        let original = serde_json::to_value(&drawing.spaces[2]).unwrap();
        let other = serde_json::to_value(&drawing.spaces[0].entities[1]).unwrap();
        let width_only = edit_anchor_size_preview(&mut drawing, "10", "11", None, Some(AnchorNominalWidth::M8)).unwrap();
        assert_eq!((width_only.length_mm, width_only.nominal_mm, width_only.width_mm), (80.,80.,8.));
        assert_eq!(drawing.spaces[3].entities[1].geometry.as_ref().unwrap()["start"], json!([80., -3.2, 0.]));

        let length_only = edit_anchor_length_preview(&mut drawing, "10", "11", 97.5).unwrap();
        assert_eq!(length_only.length_mm, 97.5);
        assert_eq!(drawing.spaces[3].entities[1].geometry.as_ref().unwrap()["start"], json!([97.5, -3.2, 0.]));
        let wider = edit_anchor_size_preview(&mut drawing, "10", "11", None, Some(AnchorNominalWidth::M12)).unwrap();
        assert_eq!((wider.length_mm, wider.width_mm, wider.nominal_width_mm), (97.5,12.,10.));
        let edited = &drawing.spaces[3].entities;
        assert_eq!(edited[0].geometry.as_ref().unwrap()["boundary"][1], json!([97.5,-4.8,0.]));
        assert_eq!(edited[1].geometry.as_ref().unwrap()["start"], json!([97.5,-4.8,0.]));
        assert_eq!(edited[1].geometry.as_ref().unwrap()["end"], json!([97.5,4.8,0.]));
        assert_eq!(edited[2].geometry.as_ref().unwrap()["end"], json!([90.5,0.,0.]));
        let instance = data(&drawing.spaces[0].entities[0]).unwrap();
        assert_eq!(instance["dynamicProperties"]["1"], "M10×80 A2 / Сбоку / Маска вкл.");
        assert_eq!(serde_json::to_value(&drawing.spaces[0].entities[1]).unwrap(), other);

        edit_anchor_size_preview(&mut drawing, "10", "11", Some(80.0), Some(AnchorNominalWidth::M10)).unwrap();
        assert_eq!(drawing.spaces.len(), 4);
        assert_eq!(serde_json::to_value(&drawing.spaces[3]).unwrap()["entities"], original["entities"]);
    }

    #[test]
    fn anchor_width_top_preserves_analytic_circles_center_and_mask() {
        let mut drawing = anchor_model("M10×80 A2 / Сверху / Маска вкл.");
        let original = serde_json::to_value(&drawing.spaces[2]).unwrap()["entities"].clone();
        edit_anchor_size_preview(&mut drawing, "10", "11", Some(97.5), None).unwrap();
        assert_eq!(serde_json::to_value(&drawing.spaces[3]).unwrap()["entities"], original);

        let wider = edit_anchor_size_preview(&mut drawing, "10", "11", None, Some(AnchorNominalWidth::M12)).unwrap();
        assert!(wider.is_top && wider.masked);
        assert_eq!((wider.length_mm, wider.width_mm), (97.5,12.));
        let edited = &drawing.spaces[3].entities;
        let boundary = &edited[0].geometry.as_ref().unwrap()["boundary"];
        assert_eq!(boundary[0], json!([-12.,-12.,0.]));
        assert_eq!(boundary[2], json!([12.,12.,0.]));
        assert_eq!(edited[1].kind, "CIRCLE");
        let circle = edited[1].geometry.as_ref().unwrap();
        assert_eq!(circle["center"], json!([0.,0.,0.]));
        assert_eq!(circle["radius"], 6.0);

        edit_anchor_size_preview(&mut drawing, "10", "11", None, Some(AnchorNominalWidth::M10)).unwrap();
        assert_eq!(serde_json::to_value(&drawing.spaces[3]).unwrap()["entities"], original);
        let before_invalid = serde_json::to_value(&drawing).unwrap();
        assert!(AnchorNominalWidth::try_from(9).is_err());
        assert!(edit_anchor_size_preview(&mut drawing, "10", "11", Some(f64::NAN), Some(AnchorNominalWidth::M8)).is_err());
        assert_eq!(serde_json::to_value(&drawing).unwrap(), before_invalid);
    }

    fn single_anchor_library() -> CadDrawing {
        single_anchor_library_with_states(ANCHOR_MASK_SOURCES[2], [
            "M10×80 A2 / Сбоку / Маска выкл.",
            "M10×80 A2 / Сбоку / Маска вкл.",
            "M10×80 A2 / Сверху / Маска выкл.",
            "M10×80 A2 / Сверху / Маска вкл.",
        ])
    }

    fn single_anchor_library_with_states(source_sha256: &str, states: [&str; 4]) -> CadDrawing {
        let [default, ..] = states;
        let mut drawing = anchor_model(default);
        drawing.source_sha256 = source_sha256.into();
        drawing.spaces[0].entities.truncate(1);
        let mut cached_inserts = Vec::new();
        for (index, state) in states.into_iter().skip(1).enumerate() {
            let other = anchor_model(state);
            let mut cached_space = other.spaces[2].clone();
            cached_space.handle = format!("{:X}", 0x200 + index);
            let mut cached_insert = other.spaces[0].entities[0].clone();
            cached_insert.handle = format!("{:X}", 0x100 + index);
            let geometry = cached_insert.geometry.as_mut().unwrap();
            geometry["blockHandle"] = json!(cached_space.handle);
            geometry["position"] = json!([50.,-25.,0.]);
            cached_inserts.push(cached_insert);
            drawing.spaces.push(cached_space);
        }
        drawing.spaces.push(CadSpace {
            handle: "40".into(), name: "AICAD_ANCHOR_STATE_CACHE".into(), kind: CadSpaceKind::Layout,
            layout_handle: None, base_point: None, entities: cached_inserts, metadata: Map::new(),
        });
        drawing
    }

    #[test]
    fn four_view_anchor_keeps_independent_dimensions_and_rejects_unbound_labels() {
        let labels = [
            "Сбоку без маски",
            "Сбоку с маской",
            "Сверху без маски",
            "Сверху с маской",
        ];
        let mut drawing = single_anchor_library_with_states(ANCHOR_FOUR_VIEW_SOURCE, labels);
        let target = anchor_control_target(&drawing).unwrap();
        assert_eq!(target.nominal_length_mm, 80.0);
        assert_eq!(target.nominal_width, AnchorNominalWidth::M10);
        let space_count = drawing.spaces.len();
        let native_sources = serde_json::to_value(&drawing.spaces[1..]).unwrap();

        for (index, view, masked, length, width, expected) in [
            (1, AnchorView::Side, true, Some(97.5), None, (97.5, 10.0)),
            (3, AnchorView::Top, true, None, Some(AnchorNominalWidth::M12), (97.5, 12.0)),
            (2, AnchorView::Top, false, None, None, (97.5, 12.0)),
            (0, AnchorView::Side, false, None, None, (97.5, 12.0)),
        ] {
            let receipt = edit_anchor_options_preview(&mut drawing, &target.space_handle,
                &target.insert_handle, view, masked, length, width).unwrap();
            assert_eq!((receipt.is_top, receipt.masked), (view == AnchorView::Top, masked));
            assert_eq!((receipt.length_mm, receipt.width_mm), expected);
            assert_eq!((receipt.nominal_mm, receipt.nominal_width_mm), (80.0, 10.0));
            assert_eq!(anchor_state(data(&drawing.spaces[0].entities[0]).unwrap()), Some(labels[index]));
            assert_eq!(drawing.spaces[space_count].entities.iter().any(|entity| entity.kind == "WIPEOUT"), masked);
        }

        assert_eq!(drawing.spaces[0].entities.len(), 1);
        assert_eq!(serde_json::to_value(&drawing.spaces[1..space_count]).unwrap(), native_sources);
        drawing.source_sha256 = ANCHOR_MASK_SOURCES[2].into();
        assert!(anchor_control_target(&drawing).is_none());
        let before = serde_json::to_value(&drawing).unwrap();
        assert!(edit_anchor_options_preview(&mut drawing, &target.space_handle,
            &target.insert_handle, AnchorView::Side, true, None, None).is_err());
        assert_eq!(serde_json::to_value(&drawing).unwrap(), before);
    }

    #[test]
    fn anchor_options_keep_catalog_length_and_width_across_qualified_view_and_mask_switches() {
        let mut drawing = single_anchor_library();
        let count = drawing.spaces.len();
        let nominal = serde_json::to_value(&drawing.spaces[2]).unwrap()["entities"].clone();
        let native_sources = serde_json::to_value(&drawing.spaces[1..]).unwrap();
        let top = edit_anchor_options_preview(&mut drawing, "10", "11", AnchorView::Top, true,
            Some(97.5), Some(AnchorNominalWidth::M12)).unwrap();
        assert!(top.is_top && top.masked);
        assert_eq!((top.nominal_mm, top.nominal_width_mm, top.length_mm, top.width_mm), (80.,10.,97.5,12.));
        let snapshot_handle = data(&drawing.spaces[0].entities[0]).unwrap()["blockHandle"].clone();
        let top_shape = &drawing.spaces[count].entities;
        assert_eq!(top_shape[1].geometry.as_ref().unwrap()["radius"], 6.0);

        let side = edit_anchor_options_preview(&mut drawing, "10", "11", AnchorView::Side, true, None, None).unwrap();
        assert!(!side.is_top && side.masked);
        assert_eq!((side.length_mm, side.width_mm), (97.5,12.));
        assert_eq!(drawing.spaces[count].entities[0].geometry.as_ref().unwrap()["boundary"][1], json!([97.5,-4.8,0.]));

        let top = edit_anchor_options_preview(&mut drawing, "10", "11", AnchorView::Top, false,
            None, Some(AnchorNominalWidth::M8)).unwrap();
        assert!(top.is_top && !top.masked);
        assert_eq!((top.length_mm, top.width_mm), (97.5,8.));
        assert!(drawing.spaces[count].entities.iter().all(|entity| entity.kind != "WIPEOUT"));

        let restored = edit_anchor_options_preview(&mut drawing, "10", "11", AnchorView::Side, false,
            Some(80.0), Some(AnchorNominalWidth::M10)).unwrap();
        assert!(!restored.is_top && !restored.masked);
        assert_eq!(serde_json::to_value(&drawing.spaces[count]).unwrap()["entities"], nominal);
        assert_eq!(serde_json::to_value(&drawing.spaces[1..count]).unwrap(), native_sources);
        assert_eq!(drawing.spaces[0].entities.len(), 1);
        assert_eq!(drawing.spaces.len(), count + 1);
        let record = data(&drawing.spaces[0].entities[0]).unwrap();
        assert_eq!(record["blockHandle"], snapshot_handle);
        assert_eq!(record["position"], json!([10.,-2.,0.]));
        assert_eq!(anchor_state(record), Some("M10×80 A2 / Сбоку / Маска выкл."));
    }

    #[test]
    fn anchor_options_and_auto_target_are_bound_to_verified_sources() {
        let mut drawing = single_anchor_library();
        let target = anchor_control_target(&drawing).unwrap();
        assert_eq!(target.space_handle, "10");
        assert_eq!(target.insert_handle, "11");
        assert_eq!(target.origin_xy, [10., -2.]);
        let original = serde_json::to_value(&drawing).unwrap();
        assert!(edit_anchor_options_preview(&mut drawing, "10", "11", AnchorView::Top, true,
            Some(f64::NAN), Some(AnchorNominalWidth::M12)).is_err());
        assert!(edit_anchor_options_preview(&mut drawing, "40", "100", AnchorView::Top, true,
            None, None).is_err());
        assert_eq!(serde_json::to_value(&drawing).unwrap(), original);

        let mut multiple = anchor_model("M10×80 A2 / Сбоку / Маска выкл.");
        assert!(anchor_control_target(&multiple).is_none());
        multiple.source_sha256 = ANCHOR_MASK_DEMO_SOURCE.into();
        assert_eq!(anchor_control_target(&multiple).unwrap().insert_handle, "11");
        drawing.source_sha256 = "a".repeat(64);
        assert!(anchor_control_target(&drawing).is_none());
    }
}
