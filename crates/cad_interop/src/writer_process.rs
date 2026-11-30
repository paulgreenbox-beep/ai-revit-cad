//! Process ownership for native sheet writers which can start ODA and .NET children.
use crate::{AdapterError, AdapterErrorKind};
use std::{ffi::OsString, path::Path, process::Output};

pub fn run_native_dwg_writer(
    executable: &Path,
    executable_sha256: &str,
    args: &[OsString],
    temp_root: &Path,
) -> Result<Output, AdapterError> {
    #[cfg(windows)]
    {
        let verified = crate::verify_pinned_file(executable, executable_sha256)?;
        let mut command = std::process::Command::new(&verified.canonical_path);
        command.args(args);
        bounded_run(command, verified, temp_root, std::time::Duration::from_secs(180))
    }
    #[cfg(not(windows))]
    {
        let _ = (executable, executable_sha256, args, temp_root);
        Err(AdapterError::new(
            AdapterErrorKind::ProcessContainmentUnavailable,
            "the native DWG writer requires Windows Job Object containment",
        ))
    }
}

#[cfg(windows)]
use crate::{
    PROCESS_CLEANUP_WAIT, ProcessReceipt, VerifiedExecutable, create_workspace, unix_time_millis,
    wait_child_bounded, windows_process::KillOnCloseJob,
};
#[cfg(windows)]
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek, SeekFrom},
    os::windows::process::CommandExt,
    path::PathBuf,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

#[cfg(windows)]
const MAX_LOG_BYTES: u64 = 512 * 1024;

#[cfg(windows)]
struct WriterLogs(PathBuf);

#[cfg(windows)]
impl Drop for WriterLogs {
    fn drop(&mut self) {
        for name in ["stdout.log", "stderr.log"] {
            let _ = fs::remove_file(self.0.join("out").join(name));
        }
        let _ = fs::remove_dir(self.0.join("out"));
        let _ = fs::remove_dir(self.0.join("input"));
        let _ = fs::remove_dir(&self.0);
    }
}

#[cfg(windows)]
fn bounded_run(
    mut command: Command,
    executable: VerifiedExecutable,
    temp_root: &Path,
    timeout: Duration,
) -> Result<Output, AdapterError> {
    let logs = WriterLogs(create_workspace(temp_root)?);
    let monitor_error = |error: io::Error| AdapterError::new(AdapterErrorKind::ProcessMonitorFailed, error.to_string());
    let open_log = |name| OpenOptions::new().read(true).write(true).create_new(true)
        .open(logs.0.join("out").join(name)).map_err(monitor_error);
    let mut stdout = open_log("stdout.log")?;
    let mut stderr = open_log("stderr.log")?;
    let containment_error = |message: String| AdapterError::new(AdapterErrorKind::ProcessContainmentUnavailable, message);
    let job = KillOnCloseJob::new(None).map_err(containment_error)?;
    const CREATE_SUSPENDED: u32 = 0x0000_0004;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    command.stdin(Stdio::null())
        .stdout(stdout.try_clone().map_err(monitor_error)?)
        .stderr(stderr.try_clone().map_err(monitor_error)?)
        .creation_flags(CREATE_SUSPENDED | CREATE_NO_WINDOW);
    let start = Instant::now();
    let started_unix_ms = unix_time_millis();
    let mut child = command.spawn().map_err(|error| {
        AdapterError::new(AdapterErrorKind::ProcessSpawnFailed, error.to_string())
    })?;
    drop(command);
    let pid = child.id();
    let identity = match job.assign_and_resume(pid, &executable.canonical_path) {
        Ok(identity) => identity,
        Err(error) => {
            let _ = child.kill();
            let _ = wait_child_bounded(&mut child, PROCESS_CLEANUP_WAIT);
            return Err(containment_error(error));
        }
    };
    drop(executable);

    let response = (|| {
        loop {
            if stdout.metadata().map_err(monitor_error)?.len() > MAX_LOG_BYTES
                || stderr.metadata().map_err(monitor_error)?.len() > MAX_LOG_BYTES
            {
                return Err(AdapterError::new(AdapterErrorKind::UnexpectedOutput,
                    "native DWG writer exceeded its diagnostic output limit"));
            }
            let status = child.try_wait().map_err(monitor_error)?;
            if let Some(status) = status {
                if job.active_process_count().map_err(containment_error)? == 0 {
                    return Ok(Output {
                        status, stdout: read_log(&mut stdout).map_err(monitor_error)?,
                        stderr: read_log(&mut stderr).map_err(monitor_error)?,
                    });
                }
            }
            if start.elapsed() >= timeout {
                return Err(AdapterError::new(AdapterErrorKind::Timeout,
                    "native DWG writer exceeded its deadline; select a new output path before retrying"));
            }
            thread::sleep(Duration::from_millis(20));
        }
    })();
    response.map_err(|error| {
        job.terminate();
        let (status, owned_process_stopped) = wait_child_bounded(&mut child, PROCESS_CLEANUP_WAIT);
        let process_tree_stopped = job.wait_until_empty(PROCESS_CLEANUP_WAIT);
        let receipt = ProcessReceipt {
            pid, parent_pid: std::process::id(),
            creation_time_filetime_100ns: identity.creation_time_filetime_100ns,
            started_unix_ms, elapsed_ms: start.elapsed().as_millis(),
            exit_code: status.and_then(|status| status.code()),
            timed_out: error.kind == AdapterErrorKind::Timeout,
            owned_process_stopped, process_tree_contained: identity.process_tree_contained,
            process_tree_stopped,
        };
        error.with_process(receipt)
    })
}

#[cfg(windows)]
fn read_log(file: &mut File) -> io::Result<Vec<u8>> {
    file.seek(SeekFrom::Start(0))?;
    let mut result = Vec::new();
    file.take(MAX_LOG_BYTES + 1).read_to_end(&mut result)?;
    if result.len() as u64 > MAX_LOG_BYTES {
        return Err(io::Error::other("native DWG writer exceeded its diagnostic output limit"));
    }
    Ok(result)
}

#[cfg(all(windows, test))]
mod tests {
    use super::*;

    #[test]
    fn child_process_fixture() {
        match std::env::var("AI_CAD_TEST_DWG_WRITER_CHILD").as_deref() {
            Ok("parent") => {
                let _child = Command::new(std::env::current_exe().unwrap())
                    .args(["--exact", "writer_process::tests::child_process_fixture"])
                    .env("AI_CAD_TEST_DWG_WRITER_CHILD", "descendant")
                    .spawn().unwrap();
            }
            Ok("descendant") => thread::sleep(Duration::from_secs(15)),
            _ => {}
        }
    }

    #[test]
    fn writer_times_out_and_stops_its_descendant_after_the_parent_exits() {
        let path = std::env::current_exe().unwrap();
        let sha256 = crate::hash_reader(&mut File::open(&path).unwrap()).unwrap();
        let executable = crate::verify_pinned_file(&path, &sha256).unwrap();
        let mut command = Command::new(&path);
        command.args(["--exact", "writer_process::tests::child_process_fixture"])
            .env("AI_CAD_TEST_DWG_WRITER_CHILD", "parent");
        let error = bounded_run(command, executable, &std::env::temp_dir(), Duration::from_secs(2))
            .unwrap_err();
        assert_eq!(error.kind, AdapterErrorKind::Timeout);
        let receipt = error.process.unwrap();
        assert_eq!(receipt.exit_code, Some(0));
        assert!(receipt.timed_out && receipt.process_tree_contained && receipt.process_tree_stopped);
    }
}
