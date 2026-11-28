//! Local process and bounded file transport for the optional Navisworks adapter.

use std::fmt;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::PathBuf;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

const TIMEOUT: Duration = Duration::from_secs(120);
const MAX_LOG: u64 = 16 * 1024;
static NEXT_DIR: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Availability {
    NotInstalled,
    LicenseUnavailable,
    ApiUnavailable,
    UnsupportedVersion,
    Connected,
}

impl Availability {
    fn from_stderr(stderr: &str) -> Self {
        let status = stderr
            .lines()
            .next()
            .and_then(|line| line.strip_prefix("NWD_STATUS="));
        match status {
            Some("NOT_INSTALLED") => Self::NotInstalled,
            Some("LICENSE_UNAVAILABLE") => Self::LicenseUnavailable,
            Some("UNSUPPORTED_VERSION") => Self::UnsupportedVersion,
            // The sealed 002 worker emitted the SDK exception without a status line.
            None if stderr
                .to_ascii_lowercase()
                .contains("navisworks api not licensed") =>
            {
                Self::LicenseUnavailable
            }
            _ => Self::ApiUnavailable,
        }
    }

    pub fn message(self, detail: impl fmt::Display) -> String {
        format!("{self} · {detail}")
    }
}

impl fmt::Display for Availability {
    fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
        output.write_str(match self {
            Self::NotInstalled => "NOT_INSTALLED",
            Self::LicenseUnavailable => "LICENSE_UNAVAILABLE",
            Self::ApiUnavailable => "API_UNAVAILABLE",
            Self::UnsupportedVersion => "UNSUPPORTED_VERSION",
            Self::Connected => "CONNECTED",
        })
    }
}

struct RunFiles {
    directory: PathBuf,
}

impl RunFiles {
    fn new() -> io::Result<Self> {
        let temp = std::env::temp_dir();
        loop {
            let sequence = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
            let directory = temp.join(format!("ai-revit-nwd-{}-{sequence}", std::process::id()));
            match fs::create_dir(&directory) {
                Ok(()) => return Ok(Self { directory }),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.directory.join(name)
    }

    fn read_bounded(&self, name: &str, max: u64) -> io::Result<Vec<u8>> {
        let mut bytes = Vec::new();
        File::open(self.path(name))?
            .take(max + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 > max {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Navisworks response exceeds its size limit",
            ));
        }
        Ok(bytes)
    }
}

impl Drop for RunFiles {
    fn drop(&mut self) {
        for name in ["frame.png", "frame.json", "stdout.txt", "stderr.txt"] {
            let _ = fs::remove_file(self.path(name));
        }
        let _ = fs::remove_dir(&self.directory);
    }
}

pub struct WorkerRun {
    child: Child,
    files: RunFiles,
    started: Instant,
}

impl WorkerRun {
    pub fn spawn(
        output: &str,
        configure: impl FnOnce(&mut Command, PathBuf),
    ) -> Result<Self, String> {
        let unavailable = Availability::ApiUnavailable;
        if !cfg!(windows) {
            return Err(unavailable.message("Просмотр NWD через Navisworks доступен в Windows."));
        }
        let worker = std::env::current_exe()
            .map_err(|error| unavailable.message(error))?
            .with_file_name("NwdRender.exe");
        if !worker.is_file() {
            return Err(unavailable.message("Локальный модуль NwdRender.exe отсутствует."));
        }
        let files = RunFiles::new().map_err(|error| unavailable.message(error))?;
        let stdout = File::create_new(files.path("stdout.txt"))
            .map_err(|error| unavailable.message(error))?;
        let stderr = File::create_new(files.path("stderr.txt"))
            .map_err(|error| unavailable.message(error))?;
        let mut command = Command::new(worker);
        configure(&mut command, files.path(output));
        command
            .current_dir(&files.directory)
            .stdin(Stdio::null())
            .stdout(stdout)
            .stderr(stderr);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        let child = command
            .spawn()
            .map_err(|error| unavailable.message(error))?;
        Ok(Self {
            child,
            files,
            started: Instant::now(),
        })
    }

    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    pub fn poll(&mut self, timeout_detail: &str) -> Result<Option<ExitStatus>, String> {
        match self.child.try_wait() {
            Ok(None) if self.started.elapsed() >= TIMEOUT => {
                Err(Availability::ApiUnavailable.message(timeout_detail))
            }
            Ok(status) => Ok(status),
            Err(error) => Err(Availability::ApiUnavailable.message(error)),
        }
    }

    pub fn read_bounded(&self, name: &str, max: u64) -> io::Result<Vec<u8>> {
        self.files.read_bounded(name, max)
    }

    pub fn log_success(&self, event: &str) -> io::Result<()> {
        let output = self.read_bounded("stdout.txt", MAX_LOG)?;
        eprintln!(
            "{event} pid={}\n{}",
            self.pid(),
            String::from_utf8_lossy(&output)
        );
        Ok(())
    }

    pub fn failure(&self, event: &str, status: ExitStatus, description: &str) -> String {
        let log = self.read_bounded("stderr.txt", MAX_LOG).unwrap_or_default();
        let detail = String::from_utf8_lossy(&log);
        eprintln!("{event} pid={} {status}\n{detail}", self.pid());
        let reason = detail
            .lines()
            .find(|line| !line.starts_with("NWD_STATUS="))
            .unwrap_or("Состояние неизвестно.");
        Availability::from_stderr(&detail).message(format_args!("{description} {reason}"))
    }
}

impl Drop for WorkerRun {
    fn drop(&mut self) {
        if matches!(self.child.try_wait(), Ok(None)) && self.child.kill().is_ok() {
            let _ = self.child.wait();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Availability;

    #[test]
    fn distinguishes_missing_license_in_old_and_current_worker() {
        assert_eq!(
            Availability::from_stderr("System.Exception: Navisworks Api not licensed"),
            Availability::LicenseUnavailable
        );
        assert_eq!(
            Availability::from_stderr("NWD_STATUS=LICENSE_UNAVAILABLE\nSDK detail"),
            Availability::LicenseUnavailable
        );
    }

    #[test]
    fn maps_evidence_only_and_never_accepts_connected_as_an_error_status() {
        assert_eq!(
            Availability::from_stderr("NWD_STATUS=NOT_INSTALLED"),
            Availability::NotInstalled
        );
        assert_eq!(
            Availability::from_stderr("NWD_STATUS=UNSUPPORTED_VERSION"),
            Availability::UnsupportedVersion
        );
        for stderr in ["", "unknown license error", "NWD_STATUS=CONNECTED"] {
            assert_eq!(
                Availability::from_stderr(stderr),
                Availability::ApiUnavailable
            );
        }
    }
}
