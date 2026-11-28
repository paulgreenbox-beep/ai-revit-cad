//! A source-bound writer for the supported dynamic-frame DWG profile.

use crate::file_guard::{FilePolicy, MAX_DXF_BYTES};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum DwgFrameFormat {
    A3,
    A4,
}

impl DwgFrameFormat {
    pub(crate) fn from_lookup(value: &str) -> Option<Self> {
        match value {
            "A3-G" => Some(Self::A3),
            "A4xG" => Some(Self::A4),
            _ => None,
        }
    }

    pub(crate) const fn name(self) -> &'static str {
        match self { Self::A3 => "A3", Self::A4 => "A4" }
    }

    pub(crate) const fn dimensions(self) -> [f64; 2] {
        match self { Self::A3 => [420., 297.], Self::A4 => [297., 210.] }
    }

    pub(crate) const fn index(self) -> usize {
        match self { Self::A3 => 0, Self::A4 => 1 }
    }

    pub(crate) const fn alternate(self) -> Self {
        match self { Self::A3 => Self::A4, Self::A4 => Self::A3 }
    }
}

#[derive(Clone)]
pub(crate) struct FrameSheet {
    pub(crate) source: String,
    pub(crate) sha256: String,
    pub(crate) space_handle: String,
    pub(crate) format: DwgFrameFormat,
}

#[derive(Deserialize)]
pub(crate) struct SignatureVariant {
    pub(crate) surname: String,
    pub(crate) signature_available: bool,
}

#[derive(Deserialize)]
pub(crate) struct SignatureSlot {
    pub(crate) id: String,
    pub(crate) label: String,
    pub(crate) surname: String,
    pub(crate) variants: Vec<SignatureVariant>,
}

#[derive(Deserialize)]
struct SignatureCatalog {
    layout_space_handle: String,
    source_sha256: String,
    slots: Vec<SignatureSlot>,
}

pub(crate) fn save_as(
    sheet: FrameSheet,
    format: DwgFrameFormat,
    output: PathBuf,
) -> Result<PathBuf, String> {
    if format == sheet.format {
        return Err("Выберите другой формат рамки.".into());
    }
    let files = FilePolicy::from_environment()?;
    let input = read_sheet(&files, &sheet)?;
    let output = new_output(&files, &output)?;
    run_writer("AI_REVIT_DWG_FRAME_WRITER", &sheet, &input, |child| {
        child.arg("--format").arg(format.name()).arg("--output").arg(&output);
    })?;
    verify_written(&files, output)
}

pub(crate) fn signature_slots(sheet: FrameSheet) -> Result<Vec<SignatureSlot>, String> {
    let files = FilePolicy::from_environment()?;
    let input = read_sheet(&files, &sheet)?;
    let completed = run_writer("AI_REVIT_DWG_BLOCK_WRITER", &sheet, &input, |child| { child.arg("--list"); })?;
    if completed.stdout.len() > 512 * 1024 {
        return Err("Список вариантов подписей превышает допустимый размер.".into());
    }
    let inventory: SignatureCatalog = serde_json::from_slice(&completed.stdout)
        .map_err(|e| format!("Не удалось прочитать список подписей блока. {e}"))?;
    if inventory.layout_space_handle != sheet.space_handle || inventory.source_sha256 != sheet.sha256
        || inventory.slots.is_empty() || inventory.slots.len() > 16 {
        return Err("Список подписей относится к другому макету или исходному файлу.".into());
    }
    for slot in &inventory.slots {
        if !signature_id(&slot.id) || !signature_text(&slot.label) || !signature_text(&slot.surname)
            || slot.variants.len() > 128 || slot.variants.iter().any(|v| !signature_text(&v.surname)) {
            return Err("Элементы списка подписей блока не прошли проверку.".into());
        }
    }
    Ok(inventory.slots)
}

pub(crate) fn save_signature(sheet: FrameSheet, slot: String, surname: String, output: PathBuf) -> Result<PathBuf, String> {
    if !signature_id(&slot) || !signature_text(&surname) {
        return Err("Некорректная позиция или фамилия в штампе.".into());
    }
    let files = FilePolicy::from_environment()?;
    let input = read_sheet(&files, &sheet)?;
    let output = new_output(&files, &output)?;
    run_writer("AI_REVIT_DWG_BLOCK_WRITER", &sheet, &input, |child| {
        child.arg("--slot").arg(slot).arg("--surname").arg(surname).arg("--output").arg(&output);
    })?;
    verify_written(&files, output)
}

pub(crate) fn restore_signatures(sheet: FrameSheet, output: PathBuf) -> Result<PathBuf, String> {
    let files = FilePolicy::from_environment()?;
    let input = read_sheet(&files, &sheet)?;
    let output = new_output(&files, &output)?;
    run_writer("AI_REVIT_DWG_BLOCK_WRITER", &sheet, &input, |child| {
        child.arg("--restore").arg("--output").arg(&output);
    })?;
    verify_written(&files, output)
}

#[derive(Deserialize)]
struct TableWriteReceipt {
    status: String,
    input_sha256: String,
    output_sha256: String,
    space_handle: String,
    table_handle: String,
    cells: Vec<Vec<String>>,
}

pub(crate) fn save_table_grid(root: PathBuf, sheet: FrameSheet, table: String, cells: Vec<Vec<String>>,
    payload: PathBuf, output: PathBuf) -> Result<PathBuf, String> {
    if table.is_empty() || table.len() > 16 || !table.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("Неверная ручка спецификации DWG.".into());
    }
    let files = FilePolicy::isolated_root(root)?;
    let input = read_sheet(&files, &sheet)?;
    let output = new_output(&files, &output)?;
    let encoded = serde_json::to_vec(&cells).map_err(|error| error.to_string())?;
    crate::cad_2d::dwg::cad_interop_ui::reject_reparse_chain(payload.parent().ok_or("Нет каталога операции")?)?;
    let mut file = OpenOptions::new().create_new(true).write(true).open(&payload).map_err(|error| error.to_string())?;
    file.write_all(&encoded).and_then(|()| file.sync_all()).map_err(|error| error.to_string())?;
    drop(file);
    let completed = run_writer("MSS_DWG_TABLE_WRITER", &sheet, &input, |child| {
        child.arg("--output").arg(&output).arg("--table").arg(&table).arg("--cells").arg(&payload);
    })?;
    if completed.stdout.len() > 128 * 1024 { return Err("Слишком большой отчёт записи спецификации.".into()); }
    let receipt: TableWriteReceipt = serde_json::from_slice(&completed.stdout).map_err(|error| error.to_string())?;
    let (verified, bytes) = files.read(&output, MAX_DXF_BYTES)?;
    if verified != output || !bytes.starts_with(b"AC1032") || receipt.status != "verified"
        || !receipt.input_sha256.eq_ignore_ascii_case(&sheet.sha256)
        || !receipt.output_sha256.eq_ignore_ascii_case(&format!("{:x}", Sha256::digest(&bytes)))
        || receipt.space_handle != sheet.space_handle || receipt.table_handle != table || receipt.cells != cells {
        return Err("Копия DWG не прошла проверку формата, хеша или ячеек.".into());
    }
    let mut report = OpenOptions::new().create_new(true).write(true).open(payload.with_file_name("table-write-receipt.json"))
        .map_err(|error| error.to_string())?;
    report.write_all(&completed.stdout).and_then(|()| report.sync_all()).map_err(|error| error.to_string())?;
    Ok(output)
}

fn signature_id(value: &str) -> bool {
    !value.is_empty() && value.len() <= 32 && value.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
}

fn signature_text(value: &str) -> bool {
    value.len() <= 128 && !value.chars().any(char::is_control)
}

fn read_sheet(files: &FilePolicy, sheet: &FrameSheet) -> Result<PathBuf, String> {
    if sheet.space_handle.is_empty() || sheet.space_handle.len() > 16
        || !sheet.space_handle.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("Неверная ручка макета DWG.".into());
    }
    if !is_dwg(Path::new(&sheet.source)) {
        return Err("Укажите исходный файл DWG.".into());
    }
    let (input, bytes) = files.read(Path::new(&sheet.source), MAX_DXF_BYTES)?;
    if format!("{:x}", Sha256::digest(&bytes)) != sheet.sha256 {
        return Err("Исходный DWG изменился. Повторите просмотр макета.".into());
    }
    Ok(input)
}

fn is_dwg(path: &Path) -> bool {
    path.extension().and_then(|ext| ext.to_str()).is_some_and(|ext| ext.eq_ignore_ascii_case("dwg"))
}

fn new_output(files: &FilePolicy, output: &Path) -> Result<PathBuf, String> {
    if !is_dwg(output) {
        return Err("Укажите имя новой копии DWG.".into());
    }
    let output = files.output(output)?;
    if output.symlink_metadata().is_ok() {
        return Err("Выходной DWG уже существует. Укажите новое имя.".into());
    }

    Ok(output)
}

fn run_writer(variable: &str, sheet: &FrameSheet, input: &Path, args: impl FnOnce(&mut Command)) -> Result<Output, String> {
    let python = pinned_file("AI_REVIT_DWG_FRAME_PYTHON", 64 * 1024 * 1024)?;
    let script = pinned_file(variable, 1024 * 1024)?;
    let mut child = Command::new(python);
    child.args(["-E", "-s", "-X", "utf8"]).arg(script)
        .arg("--input").arg(input)
        .arg("--layout").arg(&sheet.space_handle)
        .arg("--source-sha256").arg(&sheet.sha256)
        .stdin(Stdio::null());
    args(&mut child);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        child.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let completed = child.output().map_err(|e| format!("Запуск редактора рамки DWG. {e}"))?;
    if !completed.status.success() {
        let error = String::from_utf8_lossy(&completed.stderr);
        let message: String = error.lines().rev().find(|line| !line.trim().is_empty())
            .unwrap_or("Нет диагностического сообщения").chars().take(300).collect();
        return Err(format!("Редактор блока DWG. {message}"));
    }
    Ok(completed)
}

fn verify_written(files: &FilePolicy, output: PathBuf) -> Result<PathBuf, String> {
    let (verified, bytes) = files.read(&output, MAX_DXF_BYTES)?;
    if verified != output || !bytes.starts_with(b"AC1032") {
        return Err("Результат не прошёл проверку пути и формата DWG.".into());
    }
    Ok(output)
}

fn pinned_file(variable: &str, size_limit: u64) -> Result<PathBuf, String> {
    let missing = || "Редактор блока DWG не настроен для этой сборки.".to_owned();
    let path = PathBuf::from(std::env::var_os(variable).ok_or_else(&missing)?);
    let expected = std::env::var(format!("{variable}_SHA256")).map_err(|_| missing())?;
    if !path.is_absolute() || expected.len() != 64 || !expected.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(missing());
    }
    let path = path.canonicalize().map_err(|_| missing())?;
    let file = File::open(&path).map_err(|_| missing())?;
    if !file.metadata().is_ok_and(|metadata| metadata.is_file() && metadata.len() <= size_limit) {
        return Err(missing());
    }
    let mut bytes = Vec::new();
    file.take(size_limit + 1).read_to_end(&mut bytes).map_err(|_| missing())?;
    if bytes.len() as u64 > size_limit || !format!("{:x}", Sha256::digest(&bytes)).eq_ignore_ascii_case(&expected) {
        return Err("Привязка редактора блока DWG изменилась.".into());
    }
    Ok(path)
}
