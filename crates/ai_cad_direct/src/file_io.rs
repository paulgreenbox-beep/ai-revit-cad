use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};

pub const MAX_REQUEST_BYTES: u64 = 16 << 20;
pub const MAX_PROJECT_BYTES: u64 = 64 << 20;
pub const MAX_ARTIFACT_BYTES: usize = 64 << 20;

pub fn absolute(path: &Path) -> Result<PathBuf, String> {
    if path.as_os_str().is_empty() || path.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err("paths must be nonempty and contain no parent traversal".into());
    }
    if !path.is_absolute() && path.components().any(|c| matches!(c, Component::Prefix(_))) {
        return Err("drive-relative paths are unsupported".into());
    }
    if path.is_absolute() {
        Ok(path.to_path_buf())
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(path))
            .map_err(|e| e.to_string())
    }
}

pub fn reject_reparse(path: &Path) -> Result<(), String> {
    let path = absolute(path)?;
    for ancestor in path.ancestors().filter(|p| p.is_absolute()) {
        let meta = fs::symlink_metadata(ancestor).map_err(|e| format!("path metadata: {e}"))?;
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if meta.file_attributes() & 0x400 != 0 {
                return Err("reparse path refused".into());
            }
        }
        if meta.file_type().is_symlink() {
            return Err("symbolic-link path refused".into());
        }
    }
    Ok(())
}

pub fn read_bounded(path: &Path, limit: u64) -> Result<(PathBuf, Vec<u8>), String> {
    let path = absolute(path)?;
    reject_reparse(&path)?;
    let canonical = path.canonicalize().map_err(|e| e.to_string())?;
    if !fs::symlink_metadata(&canonical)
        .map_err(|e| e.to_string())?
        .is_file()
    {
        return Err("input is not a regular file".into());
    }
    let file = File::open(&canonical).map_err(|e| format!("cannot open input: {e}"))?;
    let metadata = file.metadata().map_err(|e| e.to_string())?;
    if !metadata.is_file() || metadata.len() > limit {
        return Err("input is not a bounded regular file".into());
    }
    let mut bytes = Vec::new();
    file.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > limit {
        return Err("input grew past its byte limit".into());
    }
    reject_reparse(&canonical)?;
    Ok((canonical, bytes))
}

/// No existing output is ever replaced. Checks precede any model/scene work.
pub fn admit_new_directory(path: &Path) -> Result<PathBuf, String> {
    let path = absolute(path)?;
    if path.exists() || fs::symlink_metadata(&path).is_ok() {
        return Err("output directory already exists; choose a new owned attempt".into());
    }
    let parent = path.parent().ok_or("output directory has no parent")?;
    reject_reparse(parent)?;
    if !parent.is_dir() {
        return Err("output parent must already exist".into());
    }
    let parent = parent.canonicalize().map_err(|e| e.to_string())?;
    Ok(parent.join(path.file_name().ok_or("output directory name is absent")?))
}

pub fn write_new(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if bytes.len() > MAX_ARTIFACT_BYTES {
        return Err("artifact byte budget exceeded".into());
    }
    let parent = path.parent().ok_or("output has no parent")?;
    reject_reparse(parent)?;
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|e| format!("cannot create new output: {e}"))?;
    file.write_all(bytes)
        .and_then(|_| file.sync_all())
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn input_and_output_policies_refuse_traversal_and_preserve_existing_bytes() {
        assert!(absolute(Path::new("../outside")).is_err());
        let root = std::env::temp_dir().join(format!(
            "direct-io-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        let original = root.join("original.json");
        write_new(&original, b"preserve").unwrap();
        assert!(write_new(&original, b"replace").is_err());
        assert_eq!(read_bounded(&original, 8).unwrap().1, b"preserve");
        assert!(read_bounded(&original, 3).is_err());
        assert!(admit_new_directory(&root).is_err());
        assert!(admit_new_directory(&root.join("fresh")).is_ok());
        assert_eq!(fs::read(original).unwrap(), b"preserve");
    }
}
