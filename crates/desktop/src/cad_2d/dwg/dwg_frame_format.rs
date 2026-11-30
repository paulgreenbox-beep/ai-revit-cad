//! A source-bound writer for the supported dynamic-frame DWG profile.

use crate::file_guard::{FilePolicy, MAX_DXF_BYTES};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum DwgFrameFormat {
    A3,
    A4,
    A4Portrait,
}

impl DwgFrameFormat {
    pub(crate) fn from_lookup(value: &str) -> Option<Self> {
        match value {
            "A3-G" => Some(Self::A3),
            "A4xG" => Some(Self::A4),
            "A4-V" => Some(Self::A4Portrait),
            _ => None,
        }
    }

    pub(crate) const fn name(self) -> &'static str {
        match self { Self::A3 => "A3", Self::A4 => "A4", Self::A4Portrait => "A4-V" }
    }

    pub(crate) const fn dimensions(self) -> [f64; 2] {
        match self {
            Self::A3 => [420., 297.],
            Self::A4 => [297., 210.],
            Self::A4Portrait => [210., 297.],
        }
    }

    pub(crate) const fn alternate(self) -> Option<(Self, usize)> {
        match self {
            Self::A3 => Some((Self::A4, 1)),
            Self::A4 => Some((Self::A3, 0)),
            Self::A4Portrait => None,
        }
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
    if format == sheet.format || sheet.format.alternate().is_none() || format.alternate().is_none() {
        return Err("Выберите другой формат рамки.".into());
    }
    let files = FilePolicy::from_environment()?;
    let input = read_sheet(&files, &sheet)?;
    let output = new_output(&files, &output)?;
    run_writer("AI_CAD_DWG_FRAME_WRITER", &sheet, &input, |child| {
        child.arg("--format").arg(format.name()).arg("--output").arg(&output);
    })?;
    verify_written(&files, output)
}

pub(crate) fn signature_slots(sheet: FrameSheet) -> Result<Vec<SignatureSlot>, String> {
    if sheet.format.alternate().is_none() {
        return Err("Редактирование подписей книжного А4 в этом профиле недоступно.".into());
    }
    let files = FilePolicy::from_environment()?;
    let input = read_sheet(&files, &sheet)?;
    let completed = run_writer("AI_CAD_DWG_BLOCK_WRITER", &sheet, &input, |child| { child.arg("--list"); })?;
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
    if sheet.format.alternate().is_none() {
        return Err("Редактирование подписей книжного А4 в этом профиле недоступно.".into());
    }
    if !signature_id(&slot) || !signature_text(&surname) {
        return Err("Некорректная позиция или фамилия в штампе.".into());
    }
    let files = FilePolicy::from_environment()?;
    let input = read_sheet(&files, &sheet)?;
    let output = new_output(&files, &output)?;
    run_writer("AI_CAD_DWG_BLOCK_WRITER", &sheet, &input, |child| {
        child.arg("--slot").arg(slot).arg("--surname").arg(surname).arg("--output").arg(&output);
    })?;
    verify_written(&files, output)
}

pub(crate) fn restore_signatures(sheet: FrameSheet, output: PathBuf) -> Result<PathBuf, String> {
    if sheet.format.alternate().is_none() {
        return Err("Редактирование подписей книжного А4 в этом профиле недоступно.".into());
    }
    let files = FilePolicy::from_environment()?;
    let input = read_sheet(&files, &sheet)?;
    let output = new_output(&files, &output)?;
    run_writer("AI_CAD_DWG_BLOCK_WRITER", &sheet, &input, |child| {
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

fn native_table_writer(sheet: &FrameSheet, table: &str, cells: &[Vec<String>]) -> Option<&'static str> {
    let (writer, columns) = match (sheet.format, sheet.space_handle.as_str(), table) {
        (DwgFrameFormat::A3 | DwgFrameFormat::A4, "1576", "15EA")
        | (DwgFrameFormat::A3 | DwgFrameFormat::A4, "15AD", "161E") => ("MSS_DWG_TABLE_WRITER", 4),
        (DwgFrameFormat::A4Portrait, "1491", "1890" | "1894") => ("AI_CAD_DWG_PORTRAIT_WRITER", 5),
        _ => return None,
    };
    (cells.len() == 7 && cells.iter().all(|row| row.len() == columns)).then_some(writer)
}

pub(crate) fn native_table_pilot_supported(sheet: &FrameSheet, table: &str, cells: &[Vec<String>]) -> bool {
    native_table_writer(sheet, table, cells).is_some()
}

pub(crate) struct VerifiedTableCopy {
    pub path: PathBuf,
    pub sha256: String,
}

struct TableSaveStage {
    dir: PathBuf,
    dwg: PathBuf,
}

impl TableSaveStage {
    fn create(parent: &Path) -> Result<Self, String> {
        static SERIAL: AtomicU64 = AtomicU64::new(0);
        for _ in 0..16 {
            let serial = SERIAL.fetch_add(1, Ordering::Relaxed);
            let dir = parent.join(format!(".ai-cad-table-{}-{serial}", std::process::id()));
            match fs::create_dir(&dir) {
                Ok(()) => return Ok(Self { dwg: dir.join("validated-copy.dwg"), dir }),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(format!("Каталог временной копии DWG: {error}")),
            }
        }
        Err("Не удалось выделить отдельный каталог временной копии DWG.".into())
    }
}

impl Drop for TableSaveStage {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.dwg);
        let _ = fs::remove_dir(&self.dir);
    }
}

#[cfg(windows)]
fn publish_table_copy(stage: &Path, output: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn MoveFileExW(source: *const u16, target: *const u16, flags: u32) -> i32;
    }
    const MOVEFILE_WRITE_THROUGH: u32 = 0x0000_0008;
    let source = stage.as_os_str().encode_wide().chain([0]).collect::<Vec<_>>();
    let target = output.as_os_str().encode_wide().chain([0]).collect::<Vec<_>>();
    // The sibling directory keeps the operation on one volume. Omit both
    // MOVEFILE_REPLACE_EXISTING and MOVEFILE_COPY_ALLOWED.
    if unsafe { MoveFileExW(source.as_ptr(), target.as_ptr(), MOVEFILE_WRITE_THROUGH) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(windows))]
fn publish_table_copy(_: &Path, _: &Path) -> std::io::Result<()> {
    Err(std::io::Error::new(std::io::ErrorKind::Unsupported,
        "native DWG publishing requires Windows"))
}

pub(crate) fn save_table_grid(root: PathBuf, sheet: FrameSheet, table: String, cells: Vec<Vec<String>>,
    payload: PathBuf, output: PathBuf) -> Result<VerifiedTableCopy, String> {
    let writer = native_table_writer(&sheet, &table, &cells)
        .ok_or("Обработчик записи DWG поддерживает только проверенные макеты NX и сетки 7 × 4 / 7 × 5.")?;
    let files = FilePolicy::isolated_root(root)?;
    let input = read_sheet(&files, &sheet)?;
    let output = new_output(&files, &output)?;
    let output_parent = output.parent().ok_or("Нет каталога назначения DWG.")?;
    if sheet.format == DwgFrameFormat::A4Portrait && input.parent() != Some(output_parent) {
        return Err("Сохраните копию книжного А4 рядом с исходным DWG и папкой подписей.".into());
    }
    crate::cad_2d::dwg::cad_interop_ui::reject_reparse_chain(output_parent)?;
    let stage = TableSaveStage::create(output_parent)?;
    let encoded = serde_json::to_vec(&cells).map_err(|error| error.to_string())?;
    crate::cad_2d::dwg::cad_interop_ui::reject_reparse_chain(payload.parent().ok_or("Нет каталога операции")?)?;
    let mut file = OpenOptions::new().create_new(true).write(true).open(&payload).map_err(|error| error.to_string())?;
    file.write_all(&encoded).and_then(|()| file.sync_all()).map_err(|error| error.to_string())?;
    drop(file);
    let completed = run_writer(writer, &sheet, &input, |child| {
        child.arg("--output").arg(&stage.dwg).arg("--table").arg(&table).arg("--cells").arg(&payload);
    })?;
    if completed.stdout.len() > 128 * 1024 { return Err("Слишком большой отчёт записи спецификации.".into()); }
    let receipt: TableWriteReceipt = serde_json::from_slice(&completed.stdout).map_err(|error| error.to_string())?;
    crate::cad_2d::dwg::cad_interop_ui::reject_reparse_chain(&stage.dwg)?;
    let (verified, bytes) = files.read(&stage.dwg, MAX_DXF_BYTES)?;
    let sha256 = format!("{:x}", Sha256::digest(&bytes));
    if verified != stage.dwg || !bytes.starts_with(b"AC1032") || receipt.status != "verified"
        || !receipt.input_sha256.eq_ignore_ascii_case(&sheet.sha256)
        || !receipt.output_sha256.eq_ignore_ascii_case(&sha256)
        || receipt.space_handle != sheet.space_handle || receipt.table_handle != table || receipt.cells != cells {
        return Err("Копия DWG не прошла проверку формата, хеша или ячеек.".into());
    }
    OpenOptions::new().write(true).open(&stage.dwg)
        .and_then(|file| file.sync_all()).map_err(|error| error.to_string())?;
    read_sheet(&files, &sheet)?;
    let mut report = OpenOptions::new().create_new(true).write(true).open(payload.with_file_name("table-write-receipt.json"))
        .map_err(|error| error.to_string())?;
    report.write_all(&completed.stdout).and_then(|()| report.sync_all()).map_err(|error| error.to_string())?;
    // The external writer can only create the staged file. Recheck the
    // destination policy, then publish atomically without replacing any file.
    if new_output(&files, &output)? != output {
        return Err("Путь назначения DWG изменился во время записи.".into());
    }
    publish_table_copy(&stage.dwg, &output)
        .map_err(|error| format!("Не удалось поместить подтверждённую копию DWG по выбранному пути: {error}"))?;
    Ok(VerifiedTableCopy { path: output, sha256 })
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
    let python = pinned_file("AI_CAD_DWG_FRAME_PYTHON", 64 * 1024 * 1024)?;
    let runtime_sha256 = std::env::var("AI_CAD_DWG_FRAME_PYTHON_SHA256")
        .map_err(|_| "Контрольная сумма Python для редактора DWG не настроена.")?;
    let script = pinned_file(variable, 1024 * 1024)?;
    let mut child = Command::new(&python);
    child.args(["-E", "-s", "-X", "utf8"]).arg(script)
        .arg("--input").arg(input)
        .arg("--layout").arg(&sheet.space_handle)
        .arg("--source-sha256").arg(&sheet.sha256);
    args(&mut child);
    let arguments = child.get_args().map(|arg| arg.to_owned()).collect::<Vec<_>>();
    let completed = cad_interop::run_native_dwg_writer(&python, &runtime_sha256, &arguments, &std::env::temp_dir())
        .map_err(|error| format!("Запуск редактора рамки DWG. {error}"))?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_table_writer_gate_requires_the_qualified_handle_pair_and_dimensions() {
        let sheet = FrameSheet { source: "in.dwg".into(), sha256: "hash".into(),
            space_handle: "1576".into(), format: DwgFrameFormat::A3 };
        let cells = vec![vec![String::new(); 4]; 7];
        assert!(native_table_pilot_supported(&sheet, "15EA", &cells));
        assert!(!native_table_pilot_supported(&sheet, "161E", &cells));
        assert!(!native_table_pilot_supported(&sheet, "15EA", &cells[..6]));
        let other = FrameSheet { space_handle: "16AF".into(), ..sheet };
        assert!(!native_table_pilot_supported(&other, "15EA", &cells));
        assert!(DwgFrameFormat::from_lookup("A4xV").is_none());
    }

    #[test]
    fn native_portrait_table_is_bound_to_its_layout_and_writer() {
        let format = DwgFrameFormat::from_lookup("A4-V").unwrap();
        assert_eq!(format.dimensions(), [210., 297.]);
        assert!(format.alternate().is_none());
        let sheet = FrameSheet { source: "in.dwg".into(), sha256: "hash".into(),
            space_handle: "1491".into(), format };
        let cells = vec![vec![String::new(); 5]; 7];
        for table in ["1890", "1894"] {
            assert_eq!(native_table_writer(&sheet, table, &cells), Some("AI_CAD_DWG_PORTRAIT_WRITER"));
        }
        assert_eq!(native_table_writer(&sheet, "15EA", &cells), None);
        assert_eq!(native_table_writer(&sheet, "1890", &cells[..6]), None);
        let short = vec![vec![String::new(); 4]; 7];
        assert_eq!(native_table_writer(&sheet, "1890", &short), None);
        let wrong_page = FrameSheet { format: DwgFrameFormat::A4, ..sheet };
        assert_eq!(native_table_writer(&wrong_page, "1890", &cells), None);
    }

    #[cfg(windows)]
    #[test]
    fn table_publish_never_replaces_an_existing_destination() {
        let parent = TableSaveStage::create(&std::env::temp_dir()).unwrap();
        let stage = TableSaveStage::create(&parent.dir).unwrap();
        fs::write(&stage.dwg, b"verified staged DWG").unwrap();
        fs::write(&parent.dwg, b"concurrent destination").unwrap();

        assert!(publish_table_copy(&stage.dwg, &parent.dwg).is_err());
        assert_eq!(fs::read(&parent.dwg).unwrap(), b"concurrent destination");
        assert_eq!(fs::read(&stage.dwg).unwrap(), b"verified staged DWG");

        fs::remove_file(&parent.dwg).unwrap();
        publish_table_copy(&stage.dwg, &parent.dwg).unwrap();
        assert_eq!(fs::read(&parent.dwg).unwrap(), b"verified staged DWG");
        assert!(!stage.dwg.exists());
    }
}
