//! Shared Explorer v1 protocol for the isolated AI CAD pilot.
use crate::{App, file_guard};
use makepad_widgets::*;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const FOLDER_ID: &str = "cad-owned-artifacts";
const FILE_TYPE: &str = "ai-revit-project";
const SUFFIX: &str = ".ai-cad.json";
const DIALOG_FILE_LIMIT: u64 = 128 * 1024;

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Mode {
    Open,
    Save,
}

#[derive(Default)]
pub(super) struct Picker {
    sequence: u64,
    pending: Option<Pending>,
    last_status: Option<&'static str>,
}

struct Pending {
    mode: Mode,
    generation: u64,
    revision: u64,
    dwg: bool,
    dwg_stamp: Option<DwgSaveStamp>,
    root: PathBuf,
    folder: PathBuf,
    request: PathBuf,
    response: PathBuf,
    remote_dir: PathBuf,
    child: Child,
    started: Instant,
}

enum DwgSaveStamp {
    Table { epoch: u64, revision: u64 },
    Anchor { generation: u64, output_sha256: String },
}

impl Drop for Pending {
    fn drop(&mut self) {
        if matches!(self.child.try_wait(), Ok(None)) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

impl Picker {
    pub(super) fn pending_status(&self) -> Value {
        self.pending.as_ref().map_or(Value::Null, |job| json!({
            "mode":job.mode,"request_path":job.request,"response_path":job.response,
            "remote_dir":job.remote_dir,"pid":job.child.id(),
            "discovery_path":job.remote_dir.join(format!("makepad-remote-{}.json",job.child.id())),
            "stdout_path":job.remote_dir.with_file_name("explorer.stdout.log"),
        }))
    }

    pub(super) fn last_status(&self) -> Option<&'static str> {
        self.last_status
    }

    pub(super) fn operation_pending(&self) -> bool {
        self.pending.is_some() || matches!(self.last_status, Some("opening" | "saving"))
    }

    pub(super) fn complete_dwg_save(&mut self, ok: bool) {
        self.last_status = Some(if ok { "saved" } else { "refused" });
    }

    pub(super) fn complete_dwg_open(&mut self, ok: bool) {
        self.last_status = Some(if ok { "opened" } else { "refused" });
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Response {
    version: u8,
    status: String,
    path: Option<PathBuf>,
    folder_id: Option<String>,
    filename: Option<String>,
}

fn env_path(name: &str) -> Result<PathBuf, String> {
    let path = std::env::var_os(name)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| format!("Не задан {name}"))?;
    let path = PathBuf::from(path);
    if !path.is_absolute() {
        return Err(format!("{name} должен содержать абсолютный путь"));
    }
    Ok(path)
}

fn canonical_local(path: &Path) -> Result<PathBuf, String> {
    crate::cad_2d::dwg::cad_interop_ui::reject_reparse_chain(path)?;
    path.canonicalize().map_err(|e| e.to_string())
}

fn is_native_filename(name: &str) -> bool {
    let lowercase = name.to_ascii_lowercase();
    let accepted = lowercase == "ai-revit.json"
        || [SUFFIX, ".airevit.json", ".ai-revit.json"]
            .iter()
            .any(|suffix| lowercase.len() > suffix.len() && lowercase.ends_with(*suffix));
    accepted
        && name.len() <= 240
        && !name
            .chars()
            .any(|ch| ch.is_control() || "/\\:*?\"<>|".contains(ch))
        && !name.starts_with(['.', ' '])
        && !name.ends_with(['.', ' '])
}

fn is_dwg_filename(name: &str) -> bool {
    name.len() > 4 && name.len() <= 240 && name.to_ascii_lowercase().ends_with(".dwg")
        && !name.starts_with(['.', ' ']) && !name.ends_with(['.', ' '])
        && !name.chars().any(|ch| ch.is_control() || "/\\:*?\"<>|".contains(ch))
}

fn input_path_allowed(path: &Path, dwg: bool) -> bool {
    path.is_absolute()
        && path
            .file_name()
            .and_then(OsStr::to_str)
            .is_some_and(if dwg { is_dwg_filename } else { is_native_filename })
}

fn save_folder(root: &Path, current: &str, dwg: bool) -> PathBuf {
    let path = Path::new(current);
    if input_path_allowed(path, dwg) {
        if let Some(parent) = path
            .parent()
            .and_then(|parent| canonical_local(parent).ok())
        {
            if parent.is_dir() && parent.starts_with(root) {
                return parent;
            }
        }
    }
    root.to_path_buf()
}

fn folder_entry(directory: &Path, dwg: bool) -> Result<Value, String> {
    let mut files = Vec::new();
    for item in fs::read_dir(directory).map_err(|e| e.to_string())? {
        let item = item.map_err(|e| e.to_string())?;
        let Ok(name) = item.file_name().into_string() else {
            continue;
        };
        if !(if dwg { is_dwg_filename(&name) } else { is_native_filename(&name) })
            || !item.file_type().map_err(|e| e.to_string())?.is_file() {
            continue;
        }
        if canonical_local(&item.path()).is_err() {
            continue;
        }
        if files.len() >= 256 {
            return Err("Каталог содержит более 256 проектов".into());
        }
        files.push((name, item.metadata().map_err(|e| e.to_string())?.len()));
    }
    files.sort_by(|first, second| first.0.cmp(&second.0));
    let files = files
        .into_iter()
        .map(|(filename, size)| json!({"filename":filename,"size_bytes":size}))
        .collect::<Vec<_>>();
    let label = directory
        .file_name()
        .and_then(OsStr::to_str)
        .unwrap_or("AI CAD");
    Ok(json!({"id":FOLDER_ID,"label":label,"files":files}))
}

fn read_response(path: &Path) -> Result<Response, String> {
    // Explorer v1 exits normally without creating a response on Cancel.
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Response {
                version: 1,
                status: "cancelled".into(),
                path: None,
                folder_id: None,
                filename: None,
            });
        }
        Err(error) => return Err(error.to_string()),
        Ok(_) => {}
    }
    let path = canonical_local(path)?;
    let file = File::open(&path).map_err(|e| e.to_string())?;
    if !file.metadata().map_err(|e| e.to_string())?.is_file() {
        return Err("Нет ответа MSS Explorer".into());
    }
    let mut bytes = Vec::new();
    file.take(DIALOG_FILE_LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > DIALOG_FILE_LIMIT {
        return Err("Слишком большой ответ MSS Explorer".into());
    }
    let response: Response = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    if response.version != 1 {
        return Err("Неподдерживаемая версия MSS Explorer".into());
    }
    Ok(response)
}

fn launch_picker(
    mode: Mode,
    next: u64,
    current: &str,
    generation: u64,
    revision: u64,
    dwg: bool,
    dwg_stamp: Option<DwgSaveStamp>,
) -> Result<Pending, String> {
    let explorer = canonical_local(&env_path("MSS_EXPLORER_EXE")?)?;
    let expected = std::env::var("MSS_EXPLORER_SHA256").map_err(|e| e.to_string())?;
    if expected.len() != 64
        || !expected.bytes().all(|b| b.is_ascii_hexdigit())
        || !explorer.is_file()
        || explorer.metadata().map_err(|e| e.to_string())?.len() > 128 * 1024 * 1024
    {
        return Err("MSS Explorer не привязан к допустимому EXE".into());
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(1);
    }
    let mut exe = options.open(&explorer).map_err(|e| e.to_string())?;
    let mut hasher = Sha256::new();
    std::io::copy(&mut exe, &mut hasher).map_err(|e| e.to_string())?;
    if !format!("{:x}", hasher.finalize()).eq_ignore_ascii_case(&expected) {
        return Err("SHA-256 MSS Explorer не совпадает".into());
    }
    let root = canonical_local(&env_path("MSS_DOCUMENT_OUTPUT_DIR")?)?;
    let dialog_root = canonical_local(&env_path("MSS_EXPLORER_DIALOG_DIR")?)?;
    if !root.is_dir() || !dialog_root.is_dir() {
        return Err("Каталоги пилота недоступны".into());
    }
    let work = dialog_root.join(format!("cad-{}-{next:06}", std::process::id()));
    fs::create_dir(&work).map_err(|e| e.to_string())?;
    let request = work.join("request.json");
    let response = work.join("response.json");
    let remote_dir = work.join("remote");
    fs::create_dir(&remote_dir).map_err(|e| e.to_string())?;
    let folder = save_folder(&root, current, dwg);
    let file_type = if dwg { "dwg" } else { FILE_TYPE };
    let suggested = if matches!(&dwg_stamp, Some(DwgSaveStamp::Anchor { .. })) {
        "Анкер-копия.dwg"
    } else if dwg {
        "NX-W-L-300-MSS-copy.dwg"
    } else {
        "Проект.ai-cad.json"
    };
    let payload = match mode {
        Mode::Open => json!({"version":1,"mode":"open","file_type":file_type,"folders":[]}),
        Mode::Save => {
            json!({"version":1,"mode":"save","file_type":file_type,"folders":[folder_entry(&folder, dwg)?],
            "selected_folder_id":FOLDER_ID,"suggested_filename":suggested})
        }
    };
    OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&request)
        .and_then(|mut file| {
            file.write_all(payload.to_string().as_bytes())
                .and_then(|()| file.sync_all())
        })
        .map_err(|e| e.to_string())?;
    let mut command = Command::new(explorer);
    let stdout = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(work.join("explorer.stdout.log"))
        .map_err(|e| e.to_string())?;
    let stderr = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(work.join("explorer.stderr.log"))
        .map_err(|e| e.to_string())?;
    command
        .arg("--remote")
        .arg("--request")
        .arg(&request)
        .arg("--response")
        .arg(&response)
        .current_dir(&work)
        .env("TEMP", &remote_dir)
        .env("TMP", &remote_dir)
        .env("MAKEPAD_WINDOW", "1920x1080@1")
        .stdin(Stdio::null())
        .stdout(stdout)
        .stderr(stderr);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    let child = command.spawn().map_err(|e| e.to_string())?;
    Ok(Pending {
        mode,
        generation,
        revision,
        dwg,
        dwg_stamp,
        root,
        folder,
        request,
        response,
        remote_dir,
        child,
        started: Instant::now(),
    })
}

impl App {
    pub(super) fn mss_picker_enabled(&self) -> bool {
        std::env::var_os("MSS_EXPLORER_MANAGED").as_deref() == Some(OsStr::new("1"))
    }

    pub(super) fn mss_dwg_picker(&self) -> bool {
        self.mss_picker_enabled() && std::env::var_os("MSS_DWG_TABLE_PILOT").as_deref() == Some(OsStr::new("1"))
            && std::env::var_os("MAKEPAD_HIDE_WINDOWS").as_deref() == Some(OsStr::new("1"))
    }

    pub(super) fn start_mss_file_picker(&mut self, cx: &mut Cx, mode: Mode) {
        if self.mss_picker.operation_pending() {
            return;
        }
        let Some(document) = &self.document else {
            return;
        };
        let dwg = self.mss_dwg_picker();
        let grid = self.drawing_sheets_ui.mss_dwg_grid.as_ref()
            .filter(|_| self.sheets_mss_dwg_grid_ready());
        let stamp = if dwg && matches!(mode, Mode::Save) {
            if self.sheets_native_anchor_open() {
                let Some((generation, output_sha256)) = self.sheets_native_anchor_stamp(cx) else {
                    self.set_status(cx, "Примените параметры детали и дождитесь проверенной копии DWG.");
                    return;
                };
                Some(DwgSaveStamp::Anchor { generation, output_sha256 })
            } else {
                let Some(grid) = grid.filter(|grid| grid.edited()) else {
                    self.set_status(cx, "Для Save As измените спецификацию макета DWG.");
                    return;
                };
                Some(DwgSaveStamp::Table { epoch: grid.epoch, revision: grid.revision })
            }
        } else {
            None
        };
        let current = if dwg { self.ui.text_input(cx, ids!(ss_dwg_source)).text() } else { self.path_text(cx) };
        self.mss_picker.sequence += 1;
        let result = launch_picker(
            mode,
            self.mss_picker.sequence,
            &current,
            self.api_document_generation,
            document.revision(),
            dwg,
            stamp,
        );
        match result {
            Ok(pending) => {
                self.mss_picker.pending = Some(pending);
                self.mss_picker.last_status = Some("pending");
            }
            Err(error) => {
                self.mss_picker.last_status = Some("refused");
                self.set_status(cx, &error);
            }
        }
    }

    pub(super) fn poll_mss_file_picker(&mut self, cx: &mut Cx) {
        let Some(job) = self.mss_picker.pending.as_mut() else {
            return;
        };
        let result = match job.child.try_wait() {
            Ok(None) if job.started.elapsed() < Duration::from_secs(300) => return,
            Ok(None) => Err("Время ожидания MSS Explorer истекло".to_string()),
            Ok(Some(status)) if status.success() => read_response(&job.response),
            Ok(Some(status)) => Err(format!("MSS Explorer завершился с ошибкой {status}")),
            Err(error) => Err(error.to_string()),
        };
        let job = self
            .mss_picker
            .pending
            .take()
            .expect("picker still pending");
        let result = result.and_then(|response| self.apply_mss_file_selection(cx, &job, response));
        match result {
            Ok(status) => self.mss_picker.last_status = Some(status),
            Err(error) => {
                self.mss_picker.last_status = Some("refused");
                self.set_status(cx, &error);
            }
        }
    }

    fn apply_mss_file_selection(
        &mut self,
        cx: &mut Cx,
        job: &Pending,
        response: Response,
    ) -> Result<&'static str, String> {
        if response.status == "cancelled"
            && response.path.is_none()
            && response.folder_id.is_none()
            && response.filename.is_none()
        {
            return Ok("cancelled");
        }
        if response.status != "selected" {
            return Err("Неожиданный ответ MSS Explorer".into());
        }
        if job.generation != self.api_document_generation
            || self
                .document
                .as_ref()
                .is_none_or(|d| d.revision() != job.revision)
        {
            return Err("Проект изменился, пока был открыт MSS Explorer".into());
        }
        let policy = file_guard::FilePolicy::isolated_root(job.root.clone())?;
        match job.mode {
            Mode::Open => {
                if response.folder_id.is_some() || response.filename.is_some() {
                    return Err("Неверный результат Open".into());
                }
                let path = response
                    .path
                    .filter(|path| input_path_allowed(path, job.dwg))
                    .ok_or("Выберите файл разрешённого формата")?;
                let path = canonical_local(&path)?;
                if job.dwg {
                    let (path, bytes) = policy.read(&path, file_guard::MAX_DXF_BYTES)?;
                    if !bytes.starts_with(b"AC1032") { return Err("Пилот рассчитан на исходный DWG AC1032.".into()); }
                    self.sheets_open_mss_dwg(cx, path, bytes, true)?;
                    return Ok("opening");
                }
                let (_, bytes) = policy.read(&path, file_guard::MAX_PROJECT_BYTES)?;
                let text = std::str::from_utf8(&bytes).map_err(|e| e.to_string())?;
                self.open_document_text(cx, &path.to_string_lossy(), text)?;
                Ok("opened")
            }
            Mode::Save => {
                if response.path.is_some() || response.folder_id.as_deref() != Some(FOLDER_ID) {
                    return Err("Неверный каталог Save As".into());
                }
                let file = response
                    .filename
                    .filter(|name| {
                        if job.dwg { is_dwg_filename(name) }
                        else { is_native_filename(name) && name.to_ascii_lowercase().ends_with(SUFFIX) }
                    })
                    .ok_or("Укажите новое имя файла")?;
                if canonical_local(&job.folder)? != job.folder || !job.folder.starts_with(&job.root)
                {
                    return Err("Каталог Save As изменился".into());
                }
                if job.dwg {
                    let path = job.folder.join(file);
                    match &job.dwg_stamp {
                        Some(DwgSaveStamp::Anchor { generation, output_sha256 }) => {
                            if self.sheets_native_anchor_stamp(cx).is_none_or(|(current, hash)| {
                                current != *generation || hash != *output_sha256
                            }) {
                                return Err("Параметры анкера изменились во время Save As.".into());
                            }
                            self.sheets_save_mss_native_anchor(cx, job.root.clone(), path)?;
                        }
                        Some(DwgSaveStamp::Table { epoch, revision }) => {
                            let grid = self.drawing_sheets_ui.mss_dwg_grid.as_ref().ok_or("Макет DWG больше не открыт.")?;
                            if (grid.epoch, grid.revision) != (*epoch, *revision) {
                                return Err("Спецификация изменилась во время Save As.".into());
                            }
                            self.sheets_save_mss_dwg(cx, job.root.clone(), path, job.request.with_file_name("table-cells.json"))?;
                        }
                        None => return Err("Нет подтверждённой копии DWG.".into()),
                    }
                    return Ok("saving");
                }
                let bytes = self
                    .document
                    .as_ref()
                    .ok_or("Нет проекта")?
                    .to_json_string()
                    .map_err(|e| e.to_string())?;
                let path = policy.write_new(&job.folder.join(file), bytes.as_bytes())?;
                self.ui
                    .widget(cx, ids!(path_input))
                    .set_text(cx, &path.to_string_lossy());
                self.set_status(cx, &format!("Файл сохранён: {}", path.display()));
                Ok("saved")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mss_picker_accepts_native_project_suffix_only() {
        assert!(is_native_filename("Начало проекта.airevit.json"));
        assert!(is_native_filename("Начало проекта.ai-revit.json"));
        assert!(is_native_filename("Начало проекта.ai-cad.json"));
        assert!(is_native_filename("ai-revit.json"));
        assert!(!is_native_filename("проект.json"));
        assert!(!is_native_filename("слой.dwg"));
        assert!(!is_native_filename("../слой.airevit.json"));
        assert!(!is_native_filename("слой.airevit.json:alternate"));
        assert!(is_dwg_filename("Пилот.DWG"));
        assert!(!is_dwg_filename("../Пилот.dwg"));
        assert!(!is_dwg_filename("Пилот.dwg:alternate"));
    }
}
